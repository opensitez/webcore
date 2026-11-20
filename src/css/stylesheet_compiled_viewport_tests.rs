use super::*;
use properties::PropertyId;

thread_local! {
    static ORIGINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Compiled entries visited, contribution evaluations, actual raw-name comparisons.
    static WORK: std::cell::Cell<Option<[usize; 3]>> = const { std::cell::Cell::new(None) };
}

pub(super) fn original_enabled() -> bool { ORIGINAL.with(std::cell::Cell::get) }

pub(super) fn record_work(index: usize) {
    WORK.with(|work| {
        if let Some(mut counts) = work.get() {
            counts[index] += 1;
            work.set(Some(counts));
        }
    });
}

fn original_axes(id: PropertyId, value: &CssValue) -> u8 {
    let axes = match value {
        CssValue::Length(value) => viewport_length_axes(value),
        CssValue::IntegerCalculation(node) => viewport_calculation_axes(node),
        CssValue::OpacityCalculation(node, _) => viewport_calculation_axes(node),
        CssValue::LengthList(values) => values.iter().fold(0, |axes, value| axes | viewport_length_axes(value)),
        CssValue::LengthPair(values) => values.iter().fold(0, |axes, value| axes | viewport_length_axes(value)),
        CssValue::Raw(value) => viewport_value_axes(value),
        CssValue::PreparedPaint(value) => value.viewport_axes(),
        CssValue::PreparedGridTemplate(value) => viewport_value_axes(value.source()),
        CssValue::PreparedGridPlacement(value) => viewport_value_axes(&value.source),
        CssValue::TextDecoration(value) => viewport_length_axes(&value.thickness),
        CssValue::Shadows(_) => 3,
        _ => 0,
    };
    if viewport_computed_property(property_defs::get(id).name) { axes } else { axes & 4 }
}

#[inline]
pub(super) fn original_loop<const COUNT: bool>(rule: &CssRule) -> u8 {
    let mut axes = viewport_declaration_axes(rule.declarations.iter()
        .chain(rule.important_declarations.iter()).map(|(name, value)| (name, value)));
    for (id, value) in rule.compiled_decls.iter().chain(rule.compiled_important.iter()) {
        if COUNT { record_work(0); }
        let name = property_defs::get(*id).name;
        let contains = |declarations: &Declarations| declarations.iter().any(|(candidate, _)| {
            if COUNT { record_work(2); }
            candidate == name
        });
        if !contains(&rule.declarations) && !contains(&rule.important_declarations) {
            if COUNT { record_work(1); }
            axes |= original_axes(*id, value);
        }
    }
    axes
}

fn original_mode<T>(original: bool, run: impl FnOnce() -> T) -> T {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) { ORIGINAL.with(|flag| flag.set(self.0)); }
    }
    let _guard = Guard(ORIGINAL.with(|flag| flag.replace(original)));
    run()
}

fn counted(run: impl FnOnce() -> u8) -> (u8, [usize; 3]) {
    struct Guard(Option<[usize; 3]>);
    impl Drop for Guard {
        fn drop(&mut self) { WORK.with(|work| work.set(self.0)); }
    }
    let _guard = Guard(WORK.with(|work| work.replace(Some([0; 3]))));
    let axes = run();
    (axes, WORK.with(|work| work.get().unwrap()))
}

fn compare(rule: &CssRule) -> (u8, [usize; 3], [usize; 3]) {
    let (expected, old) = counted(|| original_loop::<true>(rule));
    let (actual, new) = counted(|| rule_viewport_axes_impl::<true>(rule));
    assert_eq!(counted(|| rule_viewport_axes_impl::<false>(rule)), (actual, [0; 3]),
        "uncounted optimized loop must not record even with counters enabled");
    assert_eq!(counted(|| original_loop::<false>(rule)), (expected, [0; 3]),
        "uncounted frozen loop must not record even with counters enabled");
    assert_eq!(actual, expected, "{rule:?}");
    (actual, new, old)
}

#[test]
fn compiled_viewport_membership_zero_subset_new_bits_and_saturation_exact_work() {
    let mut rule = CssRule::default();
    rule.declarations.append_source("color".into(), "red".into());
    rule.important_declarations.append_source("display".into(), "block".into());
    rule.compiled_decls.push((PropertyId::FontSize, CssValue::Length(CssLength::Px(12.0))));
    rule.compiled_decls.push((PropertyId::Opacity, CssValue::Number(0.5)));
    assert_eq!(compare(&rule), (0, [2, 2, 0], [2, 2, 4]));
    rule.declarations.append_source("--base".into(), "1vw".into());
    rule.compiled_decls = vec![
        (PropertyId::FontSize, CssValue::Length(CssLength::Vw(2.0))),
        (PropertyId::FontSize, CssValue::Length(CssLength::Vh(2.0))),
        (PropertyId::Width, CssValue::Length(CssLength::LogicalViewport(1.0,
            crate::types::LogicalViewportUnit::Vi))),
        (PropertyId::Opacity, CssValue::Number(0.5)),
    ].into();
    assert_eq!(compare(&rule), (7, [3, 3, 6], [4, 4, 12]));
    rule.compiled_decls.truncate(2);
    assert_eq!(compare(&rule), (3, [2, 2, 3], [2, 2, 6]));
}

#[test]
fn compiled_viewport_membership_normal_important_cross_membership_and_duplicates() {
    let mut rule = CssRule::default();
    rule.declarations.append_source("color".into(), "red".into());
    rule.declarations.append_source("font-size".into(), "12px".into());
    rule.declarations.append_source("font-size".into(), "13px".into());
    rule.important_declarations.append_source("opacity".into(), "0.5".into());
    rule.compiled_decls.push((PropertyId::Opacity, CssValue::Raw("1vi".into())));
    rule.compiled_important.push((PropertyId::FontSize, CssValue::Length(CssLength::Vh(1.0))));
    assert_eq!(compare(&rule), (0, [2, 1, 6], [2, 0, 6]));
}

#[test]
fn compiled_viewport_membership_alias_shorthand_and_typed_only_exact_work() {
    assert_eq!(properties::resolve("grid-gap"), PropertyId::Gap);
    assert_ne!(property_defs::get(PropertyId::Gap).name, "grid-gap");
    let mut rule = CssRule::default();
    rule.declarations.append_source("grid-gap".into(), "12px".into());
    rule.declarations.append_source("font".into(), "12px serif".into());
    rule.compiled_decls = vec![
        (PropertyId::Gap, CssValue::Length(CssLength::LogicalViewport(1.0,
            crate::types::LogicalViewportUnit::Vi))),
        (PropertyId::FontSize, CssValue::Length(CssLength::Vh(2.0))),
        (PropertyId::FontSize, CssValue::Length(CssLength::Vw(2.0))),
    ].into();
    // Neither aliases nor shorthand names become canonical-name membership.
    assert_eq!(compare(&rule), (7, [3, 3, 6], [3, 3, 6]));
    rule.declarations = Declarations::new();
    assert_eq!(compare(&rule), (7, [3, 3, 0], [3, 3, 0]));
}

#[test]
fn compiled_viewport_membership_backed_shadows_keep_exact_old_ordering() {
    let mut rule = CssRule::default();
    rule.declarations.append_source("color".into(), "red".into());
    rule.declarations.append_source("box-shadow".into(), "2px 3px 4px black".into());
    let payload = super::super::rule::pre_parse_value(PropertyId::BoxShadow, "2px 3px 4px black");
    assert!(matches!(&payload, CssValue::Shadows(_)));
    rule.compiled_decls.push((PropertyId::BoxShadow, payload));
    assert_eq!(compare(&rule), (0, [1, 0, 2], [1, 0, 2]));
}

#[test]
fn compiled_viewport_membership_raw_and_prepared_source_payloads_keep_membership_first() {
    let long = "calc(var(--missing) + 1vw + 2vh)".repeat(256);
    for (id, source) in [(PropertyId::FontSize, long.as_str()),
        (PropertyId::GridTemplate, "\"a\" 2vi / 1fr"),
        (PropertyId::GridColumnStart, "span 2"),
        (PropertyId::ColumnRuleWidth, "2vi")] {
        let mut rule = CssRule::default();
        rule.declarations.append_source(property_defs::get(id).name.into(), "12px".into());
        let payload = if id == PropertyId::FontSize { CssValue::Raw(source.into()) }
            else { super::super::rule::pre_parse_value(id, source) };
        rule.compiled_decls.push((id, payload.clone()));
        let (_, new, old) = compare(&rule);
        assert_eq!(new[2], old[2], "backed source keeps exact membership work {id:?}");
        // Column-rule-width has a bounded typed length; the other payloads
        // must not scan compiled source before discovering raw membership.
        if matches!(payload, CssValue::Raw(_) | CssValue::PreparedGridTemplate(_)
            | CssValue::PreparedGridPlacement(_)) { assert_eq!(new[1], 0); }
        rule.declarations = Declarations::new();
        compare(&rule);
    }
    for value in [CssValue::Raw("var(--x)".into()), CssValue::Number(0.5),
        CssValue::Length(CssLength::Px(2.0)), CssValue::Length(CssLength::Vh(2.0))] {
        for id in [PropertyId::Width, PropertyId::FontSize, PropertyId::Opacity] {
            assert_eq!(viewport_compiled_axes(id, &value), original_axes(id, &value));
        }
    }
}

fn assert_complete_index(actual: &Stylesheet, expected: &Stylesheet) {
    assert_eq!(actual.variables, expected.variables);
    assert_eq!(actual.source_count, expected.source_count);
    assert_eq!(actual.idx_dirty, expected.idx_dirty);
    assert_eq!(actual.idx_by_id, expected.idx_by_id);
    assert_eq!(actual.idx_by_class, expected.idx_by_class);
    assert_eq!(actual.idx_by_tag, expected.idx_by_tag);
    assert_eq!(actual.idx_universal, expected.idx_universal);
    assert_eq!(actual.idx_rule_flags, expected.idx_rule_flags);
    assert_eq!(actual.idx_root_variable_rules, expected.idx_root_variable_rules);
    assert_rule_payloads(&actual.indexed_source_rules, &expected.indexed_source_rules);
    assert_eq!(actual.indexed_layer_order, expected.indexed_layer_order);
    assert_eq!(actual.native_state_rules, expected.native_state_rules);
    assert_eq!(actual.aggregate_index_flags(), expected.aggregate_index_flags());
    assert_rule_payloads(&actual.rules, &expected.rules);
    assert!(actual.cascade_preparation_is_current());
    assert!(expected.cascade_preparation_is_current());
}

fn assert_rule_payloads(actual: &[CssRule], expected: &[CssRule]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        macro_rules! compare_fields {
            ($($field:ident),+ $(,)?) => {
                // Exhaustive ownership keeps new rule fields in this oracle.
                // `selector_list` is a per-parse CSSOM id, not payload.
                let CssRule { compiled_decls: _, compiled_important: _, selector_list: _, $($field: _),+ } = actual;
                $(assert_eq!(actual.$field, expected.$field, stringify!($field));)+
            };
        }
        compare_fields!(selectors, declarations, important_declarations,
            specificity, layer, layer_rank,
            media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes,
            original_selector, is_hover, has_var_refs, has_custom_properties,
            has_revert_value, container_font_units, pseudo_element, is_slotted, slotted_slot_selector, part_names, part_state, part_pseudo, nested_marker, details_content_pseudo, starting_style);
        // CssValue has no equality API. Compare the complete typed payloads in
        // this fixed fixture without adding production equality just for a test.
        assert_eq!(format!("{:?}", actual.compiled_decls), format!("{:?}", expected.compiled_decls));
        assert_eq!(format!("{:?}", actual.compiled_important), format!("{:?}", expected.compiled_important));
    }
}

#[test]
fn compiled_viewport_membership_complete_index_alias_shorthand_and_same_count_mutations() {
    let mut seed = Stylesheet::default();
    seed.parse_and_add_author(":root{--base:1vw}.a{margin:1px 2px;font-size:12px;
        -webkit-transform:translateX(1vw);grid-column:span 2;opacity:.5!important}");
    for mutation in 0..9 {
        let mut source = seed.clone();
        source.rebuild_index();
        match mutation {
            0 => {},
            1 => { source.rules[1].compiled_decls.push((PropertyId::FontSize, CssValue::Length(CssLength::Vh(2.0)))); },
            2 => { source.rules[1].compiled_important.push((PropertyId::StrokeWidth, CssValue::Length(CssLength::Vw(2.0)))); },
            3 => { source.rules[1].declarations.insert("font-size".into(), "2vi".into()); },
            4 => { source.rules[1].original_selector = ":root".into(); },
            5 => { source.rules[1].compiled_decls = vec![(PropertyId::FontSize, CssValue::Raw("1vi".into()))].into(); },
            6 => { source.rules[1].important_declarations.insert("font-size".into(), "2vh".into()); },
            7 => { source.rules[1].compiled_decls[0].1 = CssValue::Raw("1vi".into()); },
            _ => { source.rules[1].compiled_important[0].1 = CssValue::Length(CssLength::Vh(2.0)); },
        }
        let mut expected = source.clone();
        original_mode(true, || expected.resolve_variables_for_viewport(800.0, 600.0));
        source.resolve_variables_for_viewport(800.0, 600.0);
        assert_complete_index(&source, &expected);
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(".b{font-size:2vh;color:blue}");
        source.append_fragment(fragment.clone());
        expected.append_fragment(fragment);
        original_mode(true, || expected.rebuild_index());
        source.rebuild_index();
        assert_complete_index(&source, &expected);
    }
}

#[test]
#[ignore = "optimized complete-operation ABBA diagnostic; run serially"]
fn compiled_viewport_membership_complete_operation_abba_benchmark() {
    use std::hint::black_box;
    for raw_worst_case in [false, true] {
        // Parse and index each mode independently, outside the timed region.
        let make = || {
            let mut sheet = Stylesheet::default();
            let value = if raw_worst_case { format!("var(--missing,{})", "calc(1px + 2px) ".repeat(64)) }
                else { "12px".into() };
            let css: String = (0..512).map(|i| {
                if raw_worst_case { format!(
                    ".r{i}{{font-size:{value};color:var(--color);display:var(--display);width:var(--width);height:var(--height);opacity:var(--opacity)!important}}") }
                else { format!(
                    ".r{i}{{font-size:{value};color:red;display:block;width:12px;height:14px;opacity:.5!important}}") }
            }).collect();
            sheet.parse_and_add_author(&css);
            sheet.set_media_environment(800.0, 600.0, 1.0);
            sheet.rebuild_index();
            sheet
        };
        let old = original_mode(true, make);
        let new = make();
        assert_complete_index(&new, &old);
        if raw_worst_case {
            assert!(new.rules.iter().flat_map(|rule|
                rule.compiled_decls.iter().chain(rule.compiled_important.iter()))
                .all(|(_, value)| matches!(value, CssValue::Raw(_))));
            assert!(!new.rules.is_empty());
        }
        for finalize in [false, true] {
            let mut samples = [Vec::new(), Vec::new()];
            for _ in 0..5 {
                for original in [true, false, false, true] {
                    let seed = if original { &old } else { &new };
                    let elapsed = original_mode(original, || {
                        let start = std::time::Instant::now();
                        for _ in 0..20 {
                            let mut sheet = seed.clone();
                            // Force complete classification rather than a clean-index hit.
                            sheet.idx_rule_flags.clear();
                            if finalize { sheet.resolve_variables_for_viewport(800.0, 600.0); }
                            else { sheet.rebuild_index(); }
                            black_box(sheet);
                        }
                        start.elapsed().as_nanos() as f64 / 20.0
                    });
                    samples[usize::from(original)].push(elapsed);
                }
            }
            for sample in &mut samples { sample.sort_by(f64::total_cmp); }
            println!("compiled viewport raw={raw_worst_case} finalize={finalize} old_ns={} new_ns={}",
                samples[1][samples[1].len()/2], samples[0][samples[0].len()/2]);
        }
    }
}
