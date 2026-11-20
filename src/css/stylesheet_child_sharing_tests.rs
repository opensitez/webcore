use super::*;

thread_local! {
    static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn record_visit() { VISITS.with(|visits| visits.set(visits.get() + 1)); }

fn original<const COUNT: bool>(sheet: &Stylesheet, candidates: &[usize]) -> bool {
    !(sheet.has_sibling_sensitive_rules && candidates.iter().any(|&index| {
        if COUNT { record_visit(); }
        sheet.idx_rule_flags.get(index).is_some_and(|flags| flags & 1 != 0)
    })) && !candidates.iter().any(|&index| {
        if COUNT { record_visit(); }
        sheet.idx_rule_flags.get(index).is_some_and(|flags| flags & 2 != 0)
    })
}

fn measured(run: impl FnOnce() -> bool) -> (bool, usize) {
    struct Guard(usize);
    impl Drop for Guard {
        fn drop(&mut self) { VISITS.with(|visits| visits.set(self.0)); }
    }
    let _guard = Guard(VISITS.with(|visits| visits.replace(0)));
    let result = run();
    (result, VISITS.with(std::cell::Cell::get))
}

fn compare(sheet: &Stylesheet, candidates: &[usize]) -> (bool, usize, usize) {
    let (expected, old) = measured(|| original::<true>(sheet, candidates));
    let (actual, new) = measured(|| sheet.child_sharing_candidates_impl::<true>(candidates));
    assert_eq!(actual, expected, "flags={:?} global={} candidates={candidates:?}",
        sheet.idx_rule_flags, sheet.has_sibling_sensitive_rules);
    assert_eq!(measured(|| sheet.candidate_rules_allow_child_sharing(candidates)), (actual, 0));
    assert_eq!(measured(|| super::super::cascade::candidate_rules_allow_child_sharing(sheet, candidates)),
        (actual, 0), "production sharing wrapper delegates without counter probes");
    assert_eq!(measured(|| original::<false>(sheet, candidates)), (expected, 0));
    assert_eq!(expected, !(sheet.has_sibling_sensitive_rules
        && sheet.candidate_rules_are_sibling_sensitive(candidates))
        && !sheet.candidate_rules_need_selector_context(candidates));
    (actual, new, old)
}

#[test]
fn child_sharing_single_scan_frozen_oracle_all_bits_and_conservative_global_guard() {
    for global in [false, true] {
        let mut sheet = Stylesheet::default();
        sheet.has_sibling_sensitive_rules = global;
        assert_eq!(compare(&sheet, &[]), (true, 0, 0));
        for bits in 0..=u8::MAX {
            sheet.idx_rule_flags = vec![bits].into();
            compare(&sheet, &[0]);
            compare(&sheet, &[usize::MAX, 0, 0, 1]);
        }
        // Include independently inconsistent flag combinations: do not assume
        // the context bit implies sibling sensitivity, or the reverse.
        for first in 0..4 {
            for second in 0..4 {
                for third in 0..4 {
                    sheet.idx_rule_flags = vec![first | 0xf0, second | 0x1c, third].into();
                    for a in [0, 1, 2, usize::MAX] {
                        for b in [0, 1, 2, usize::MAX] {
                            for c in [0, 1, 2, usize::MAX] { compare(&sheet, &[a, b, c]); }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn child_sharing_single_scan_exact_visits_safe_missing_and_early_rejection() {
    let mut sheet = Stylesheet::default();
    sheet.has_sibling_sensitive_rules = true;
    sheet.idx_rule_flags = vec![4; 64].into();
    let candidates: Vec<_> = (0..64).collect();
    assert_eq!(compare(&sheet, &candidates), (true, 64, 128));
    assert_eq!(compare(&sheet, &[usize::MAX; 64]), (true, 64, 128));
    sheet.has_sibling_sensitive_rules = false;
    assert_eq!(compare(&sheet, &candidates), (true, 64, 64));
    sheet.idx_rule_flags[0] = 1;
    assert_eq!(compare(&sheet, &candidates), (true, 64, 64), "global guard must still ignore bit 1");
    sheet.has_sibling_sensitive_rules = true;
    assert_eq!(compare(&sheet, &candidates), (false, 1, 1));
    sheet.idx_rule_flags[0] = 2;
    sheet.idx_rule_flags[63] = 1;
    assert_eq!(compare(&sheet, &candidates), (false, 1, 64));
    sheet.idx_rule_flags[63] = 4;
    assert_eq!(compare(&sheet, &candidates), (false, 1, 65));
}

#[test]
fn child_sharing_single_scan_real_index_append_insert_delete_and_source_mutation() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(".leaf{color:red}.leaf[data-x]:not(.other){color:blue}
        .outside + .sibling{color:green}.leaf:has(.inner){color:black}");
    sheet.rebuild_index();
    for step in 0..5 {
        match step {
            0 => {},
            1 => {
                let mut fragment = Stylesheet::default();
                fragment.parse_and_add_author(".leaf:first-child{opacity:.5}");
                sheet.append_fragment(fragment);
            },
            2 => {
                let mut fragment = Stylesheet::default();
                fragment.parse_and_add_author(".safe{width:10px}");
                sheet.insert_plain_rules_fragment(1, fragment);
            },
            3 => { sheet.delete_rule(0).unwrap(); },
            _ => { sheet.rules[0].scopes.push(super::super::rule::ScopeFrame { root: None, limit: None, implicit_root: None }); },
        }
        sheet.rebuild_index();
        let mut candidates = Vec::new();
        sheet.candidate_rules("div", None, ["leaf"], &mut candidates);
        compare(&sheet, &candidates);
        compare(&sheet, &(0..sheet.rules.len()).collect::<Vec<_>>());
    }
}
