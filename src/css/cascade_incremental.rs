//! The incremental cascade — the `:hover` fast path and dirty-subtree walks.

#![allow(unused_imports)]
use super::*;
use super::view_transition::{INACTIVE_SELECTOR_STATE, ViewTransitionSelectorState};
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

pub(crate) enum NativeStateChange {
    Unaffected,
    FullCascade,
    Matched {
        sheet: Stylesheet,
        before: crate::css::cascade::MatchMap,
        local_subjects: Option<(NativeSelectorState, HashSet<u32>, HashSet<usize>)>,
        before_limited: bool,
    },
}

pub(crate) enum DetailsOpenChange {
    FullCascade,
    Matched(crate::css::cascade::MatchMap),
}

/// Mark only authored sources of viewport-dependent computed values. A dirty
/// source recascades its subtree through the canonical incremental walk, which
/// also updates font/custom-property inheritance and originating pseudos.
/// Existing DOM/hover dirty flags are preserved; no document-wide flag is set.
pub(crate) fn mark_viewport_style_subjects(
    root: &mut WebCore, previous: (f32, f32), current: (f32, f32),
) -> bool {
    let axes = u8::from(previous.0 != current.0) | (u8::from(previous.1 != current.1) << 1);
    if axes == 0 { return false; }
    // Every subject is marked: the refresh restyles clean descendants only
    // when a restyled ancestor passes them different values.
    fn mark(node: &mut WebCore, axes: u8) -> bool {
        let subject = node.style.rare().viewport_style_axes & axes != 0;
        if subject {
            node.cascade_dirty = true;
            node.layout.layout_dirty = true;
        }
        let mut descendants = false;
        for child in &mut node.children { descendants |= mark(child, axes); }
        if let Some(shadow) = &mut node.shadow_root {
            let mut shadow_changed = false;
            for child in &mut shadow.children { shadow_changed |= mark(child, axes); }
            if shadow_changed {
                // The canonical shadow cascade enters through the host.
                node.cascade_dirty = true;
                node.layout.layout_dirty = true;
                descendants = true;
            }
        }
        node.has_dirty_descendant |= descendants;
        node.has_dirty_layout_descendant |= descendants;
        subject || descendants
    }
    mark(root, axes)
}

pub(crate) fn capture_details_open_change(doc: &Document) -> DetailsOpenChange {
    // Attribute changes can affect ancestors and siblings through :has(),
    // filtered nth selectors, and combinators. Probe the complete document,
    // not just the details subtree. Scoped matching keeps its established path.
    let mut shadow = false;
    Document::walk_all(&doc.root, &mut |node| shadow |= node.shadow_root.is_some());
    if doc.style_dirty || doc.viewport_w <= 0.0 || shadow
        || doc.stylesheet.rules.iter().any(|rule|
            rule.scope_selector.is_some() || rule.scope_limit_selector.is_some()
                || !rule.scopes.is_empty() || rule.is_slotted
                || !rule.container_condition.is_empty()
                || !rule.nested_container_conditions.is_empty())
    {
        DetailsOpenChange::FullCascade
    } else {
        DetailsOpenChange::Matched(state_matches(doc, &doc.stylesheet))
    }
}

pub(crate) fn finish_details_open_change(doc: &mut Document, id: u32, change: DetailsOpenChange) {
    match change {
        DetailsOpenChange::FullCascade => doc.style_dirty = true,
        DetailsOpenChange::Matched(mut before) => {
            if doc.style_dirty { return; }
            let mut after = state_matches(doc, &doc.stylesheet);
            // Stable selectors can still read attr(open) in generated content.
            // Always recascade the originating element as well as match changes.
            before.remove(&id);
            after.entry(id).or_default();
            if mark_changed_match_subjects(&mut doc.root, &before, &after) {
                doc.native_state_dirty = true;
                doc.native_state_geometry_reusable = false;
            }
        }
    }
}

fn state_matches(doc: &Document, sheet: &Stylesheet) -> crate::css::cascade::MatchMap {
    let hover = build_hover_chain(&doc.root, doc.hovered_box);
    let focus = build_hover_chain(&doc.root, doc.focused_box);
    let active = build_hover_chain(&doc.root, doc.active_box);
    match_normalized_tree_with_view_transition(
        &doc.root, sheet, doc.viewport_w, doc.viewport_h,
        doc.focused_box, doc.keyboard_focus, &hover, &focus, &active,
        doc.fragment_target_id(), &doc.base_url, None, true,
        &doc.active_view_transition_selector_state(),
    )
}

/// Added ordinary rules can restyle their destinations through the existing
/// incremental cascade; global/scoped dependencies keep the full path.
pub(crate) fn mark_added_stylesheet_subjects(
    doc: &mut Document,
    range: std::ops::Range<usize>,
) -> Option<bool> {
    let rules = doc.stylesheet.rules.get(range)?.to_vec();
    if doc.stylesheet.rules.iter().any(|rule|
        !rule.container_condition.is_empty() || !rule.nested_container_conditions.is_empty())
    { return None; }
    mark_rule_subjects(doc, rules, false)
}

/// Rules whose media outcome flips on a viewport change restyle only the
/// elements their selectors match, in either direction: each is probed with
/// its media condition removed. Container settlement still runs after the
/// incremental cascade, as for viewport-dependent subjects. `false` keeps the
/// full cascade.
/// How a resize's flipped media rules can be restyled incrementally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaFlipMarking {
    /// Their subjects are marked; restyle them and their subtrees.
    Subjects,
    /// They also changed custom properties: elements that use or declare an
    /// affected variable are marked, and every other element below a restyled
    /// one only takes its parent's new variables.
    SubjectsWithVariables,
}

pub(crate) fn mark_media_flip_subjects(
    doc: &mut Document, previous: (f32, f32), current: (f32, f32),
) -> Option<MediaFlipMarking> {
    let indices = doc.stylesheet.flipped_media_rules(previous, current)?;
    let mut rules: Vec<_> = indices.iter().map(|&index| {
        let mut rule = doc.stylesheet.rules[index].clone();
        rule.media_condition = Default::default();
        rule
    }).collect();
    if rules.is_empty() { return None; }
    let declares = |rule: &CssRule| rule.declarations.keys().chain(rule.important_declarations.keys())
        .any(|name| name.starts_with("--"));
    if !rules.iter().any(declares) {
        // Counters reach elements beyond the rules' subjects.
        if rules.iter().any(|rule| rule.declarations.keys().chain(rule.important_declarations.keys())
            .any(|name| name.starts_with("counter-")))
        {
            return None;
        }
        originating_element_probes(&mut rules);
        return mark_rule_subjects(doc, rules, false).map(|_| MediaFlipMarking::Subjects);
    }
    let sheet = &doc.stylesheet;
    // Style queries read custom properties outside element declarations: keep
    // the full cascade.
    if crate::css::has_container_style_queries(sheet) {
        return None;
    }
    // Keyframes that read variables are sampled against the animated element's
    // scope: restyle every element that declares an animation.
    let keyframes_read_variables = sheet.keyframes.values().any(|stops| stops.iter().any(|stop|
        stop.properties.iter().any(|(_, value)| value.contains("--"))));
    // Every custom property a flipped rule declares, closed over declarations
    // that reference one of them.
    let mut affected: HashSet<String> = rules.iter().flat_map(|rule|
        rule.declarations.keys().chain(rule.important_declarations.keys()))
        .filter(|name| name.starts_with("--")).cloned().collect();
    let mentions = |value: &str, names: &HashSet<String>| value.contains("--")
        && names.iter().any(|name| value.contains(name.as_str()));
    loop {
        let before = affected.len();
        for rule in &sheet.rules {
            for (name, value) in rule.declarations.iter().chain(rule.important_declarations.iter()) {
                if name.starts_with("--") && !affected.contains(name) && mentions(value, &affected) {
                    affected.insert(name.clone());
                }
            }
        }
        if affected.len() == before { break; }
    }
    // Rules that read an affected variable or declare any custom property
    // (their scope is rebuilt over the new inherited one).
    let flipped: HashSet<usize> = indices.iter().copied().collect();
    rules.extend(sheet.rules.iter().enumerate()
        .filter(|(index, rule)| !flipped.contains(index) && (declares(rule)
            || rule.declarations.values().chain(rule.important_declarations.values())
                .any(|value| mentions(value, &affected))
            || keyframes_read_variables && rule.declarations.keys().chain(rule.important_declarations.keys())
                .any(|name| name.starts_with("animation"))))
        .map(|(_, rule)| rule.clone()));
    originating_element_probes(&mut rules);
    let mut inline = HashSet::new();
    Document::walk_all(&doc.root, &mut |node| {
        if node.attributes.get("style").is_some_and(|style| style.contains("--")) {
            inline.insert(node.node_id);
        }
    });
    mark_rule_subjects(doc, rules, true)?;
    mark_changed_subject_ids(&mut doc.root, &inline);
    Some(MediaFlipMarking::SubjectsWithVariables)
}

/// These rules only select elements to restyle, and restyling more is exact:
/// match each one's originating elements regardless of its pseudo-element or
/// container condition, with no declarations.
fn originating_element_probes(rules: &mut [CssRule]) {
    for rule in rules {
        rule.pseudo_element = PseudoElement::None;
        rule.container_condition = Default::default();
        rule.nested_container_conditions = Default::default();
        rule.declarations = Default::default();
        rule.important_declarations = Default::default();
    }
}

/// Why a resize flipping custom properties between `previous` and `current`
/// cannot take the incremental variable path, decided from the stylesheet
/// alone (no matching); `None` admits it.
pub(crate) fn media_flip_variables_refusal(doc: &Document, previous: (f32, f32), current: (f32, f32))
    -> Option<&'static str>
{
    let sheet = &doc.stylesheet;
    let Some(indices) = sheet.flipped_media_rules(previous, current) else { return Some("flips-outside-rules"); };
    let declares = |rule: &CssRule| rule.declarations.keys().chain(rule.important_declarations.keys())
        .any(|name| name.starts_with("--"));
    if indices.is_empty() { return Some("no-flipped-rules"); }
    if !indices.iter().any(|&index| declares(&sheet.rules[index])) { return Some("no-flipped-variables"); }
    let mut shadow = false;
    Document::walk_all(&doc.root, &mut |node| shadow |= node.shadow_root.is_some());
    if shadow { return Some("shadow-root"); }
    if !sheet.counter_styles.is_empty() { return Some("counter-style"); }
    if crate::css::has_container_style_queries(sheet) { return Some("style-query"); }
    if !sheet.rules.iter().all(|rule| rule.scope_selector.is_none() && rule.scope_limit_selector.is_none()
        && rule.scopes.is_empty() && !rule.is_slotted && rule.slotted_slot_selector.is_none())
    { return Some("scoped-or-slotted-rule"); }
    None
}

fn mark_rule_subjects(doc: &mut Document, rules: Vec<CssRule>, allow_custom_properties: bool) -> Option<bool> {
    if rules.is_empty() || !doc.stylesheet.counter_styles.is_empty()
        || rules.iter().any(|rule| !subject_probe_rule_scope_safe(rule)
            || (!allow_custom_properties && rule.declarations.keys().chain(rule.important_declarations.keys())
                .any(|name| name.starts_with("--"))))
    {
        return None;
    }
    let mut shadow = false;
    Document::walk_all(&doc.root, &mut |node| shadow |= node.shadow_root.is_some());
    if shadow { return None; }
    let mut sheet = Stylesheet::default();
    sheet.rules = rules;
    sheet.set_media_environment(doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio);
    sheet.rebuild_index();
    let mut destinations = state_matches(doc, &sheet);
    destinations.retain(|_, sets| [
        &sets.matched, &sets.hover_matched, &sets.active_matched, &sets.visited_matched,
        &sets.before_matched, &sets.after_matched, &sets.selection_matched,
        &sets.placeholder_matched, &sets.marker_matched, &sets.backdrop_matched,
        &sets.file_selector_button_matched, &sets.details_content_matched,
        &sets.spelling_error_matched, &sets.grammar_error_matched,
        &sets.first_line_matched, &sets.first_letter_matched,
    ].iter().any(|bucket| !bucket.is_empty()));
    let changed = mark_changed_match_subjects(
        &mut doc.root, &crate::css::cascade::MatchMap::new(), &destinations);
    Some(changed)
}

fn state_matches_on_subjects(
    doc: &Document,
    sheet: &Stylesheet,
    rules: &HashSet<usize>,
    affected: &HashSet<u32>,
) -> crate::css::cascade::MatchMap {
    let hover = build_hover_chain(&doc.root, doc.hovered_box);
    let focus = build_hover_chain(&doc.root, doc.focused_box);
    let active = build_hover_chain(&doc.root, doc.active_box);
    let normalized = normalized_match_tree(&doc.root, sheet, true);
    let filter = crate::css::cascade_parallel::ProbeSubjectFilter {
        local_rules: rules, affected_nodes: affected,
        ancestor_hover: None,
        context_free: context_free_probe_sheet(sheet),
    };
    let matches = crate::css::cascade_parallel::prepare_cascade_probe(
        normalized.as_ref().unwrap_or(&doc.root), sheet,
        doc.viewport_w, doc.viewport_h, None, true, Some(&filter))
        .with_view_transition_state(&doc.active_view_transition_selector_state())
        .matches(doc.focused_box, doc.keyboard_focus, &hover, &focus, &active,
            doc.fragment_target_id(), &doc.base_url);
    drop_normalized_match_tree(normalized, true);
    matches
}

fn is_layout_fragment(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "anonymous-block" | "anonymous-table"
        | "anonymous-table-row" | "anonymous-table-cell")
}

fn has_layout_fragments(root: &WebCore) -> bool {
    is_layout_fragment(root) || root.children.iter().any(has_layout_fragments)
}

fn subject_probe_rule_scope_safe(rule: &CssRule) -> bool {
    subject_probe_rule_scope_safe_impl(rule, false)
}

fn hover_subject_probe_rule_scope_safe(rule: &CssRule) -> bool {
    subject_probe_rule_scope_safe_impl(rule, true)
}

fn subject_probe_rule_scope_safe_impl(rule: &CssRule, hover: bool) -> bool {
    rule.scope_selector.is_none() && rule.scope_limit_selector.is_none()
        && rule.scopes.is_empty() && rule.container_condition.is_empty()
        && rule.nested_container_conditions.is_empty()
        && !rule.is_slotted && rule.slotted_slot_selector.is_none()
        && (matches!(rule.pseudo_element, PseudoElement::None)
            || hover && matches!(rule.pseudo_element, PseudoElement::Before | PseudoElement::After))
        && !rule.selectors.is_empty()
        && rule.declarations.keys().chain(rule.important_declarations.keys())
            .all(|name| !name.starts_with("counter-") && name != "content")
}

fn context_free_probe_rule(rule: &CssRule) -> bool {
    context_free_probe_rule_impl(rule, false)
}

fn context_free_probe_rule_impl(rule: &CssRule, hover: bool) -> bool {
    fn local_selector(selector: &CssSelector) -> bool {
        selector.valid && selector.parts.iter().all(|part| match part {
            SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                | SelectorPart::Universal | SelectorPart::Attribute { .. } => true,
            SelectorPart::Not(inner) => local_selector(inner),
            SelectorPart::Is(branches) | SelectorPart::Where(branches) =>
                !branches.is_empty() && branches.iter().all(local_selector),
            SelectorPart::PseudoClass(name) => matches!(name.as_str(),
                "focus" | "focus-visible" | "checked" | "placeholder-shown"
                | "blank" | "indeterminate" | "autofill"
                | "required" | "optional" | "link" | "any-link" | "visited"
                | "hover" | "active"),
            _ => false,
        })
    }
    subject_probe_rule_scope_safe_impl(rule, hover) && rule.selectors.iter().all(local_selector)
}

fn context_free_probe_sheet(sheet: &Stylesheet) -> bool {
    sheet.counter_styles.is_empty() && sheet.rules.iter().all(context_free_probe_rule)
}

struct HoverProbeClassification {
    local: HashSet<usize>,
    ancestors: HashSet<usize>,
    forward_siblings: bool,
    context_free: bool,
}

thread_local! {
    // Retain the authenticated immutable subset, not live DOM match results.
    static HOVER_PROBE_CLASSIFICATION: std::cell::RefCell<Option<(
        std::sync::Arc<Stylesheet>, std::sync::Arc<HoverProbeClassification>,
    )>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static HOVER_PROBE_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LOCAL_STATE_PROBE_SUBJECTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LOCAL_STATE_PROBE_MATCHER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EMPTY_HOVER_FORCE_CANONICAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMPTY_HOVER_MATCH_INVOCATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EMPTY_HOVER_LOCAL_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HOVER_PROBE_TARGET_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static HOVER_CHAIN_WALK_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn hover_probe_classification(sheet: &std::sync::Arc<Stylesheet>) -> std::sync::Arc<HoverProbeClassification> {
    if let Some(classification) = HOVER_PROBE_CLASSIFICATION.with_borrow(|cache| {
        cache.as_ref().filter(|(previous, _)| std::sync::Arc::ptr_eq(previous, sheet))
            .map(|(_, classification)| classification.clone())
    }) {
        profile_hover_classification(sheet, &classification);
        return classification;
    }
    #[cfg(test)]
    HOVER_PROBE_CLASSIFICATIONS.with(|count| count.set(count.get() + 1));
    let forward = forward_sibling_hover_probe_rules(sheet);
    let mut ancestors = ancestor_hover_probe_rules(sheet);
    ancestors.extend(forward.iter().copied());
    let classification = std::sync::Arc::new(HoverProbeClassification {
        local: local_state_probe_rules(sheet, "hover"),
        ancestors,
        forward_siblings: !forward.is_empty(),
        context_free: sheet.counter_styles.is_empty()
            && sheet.rules.iter().all(|rule| context_free_probe_rule_impl(rule, true)),
    });
    // Match the existing subset retention bound; oversized sheets are not retained.
    HOVER_PROBE_CLASSIFICATION.with_borrow_mut(|cache| {
        *cache = (sheet.rules.len() <= 8192).then(|| (sheet.clone(), classification.clone()));
    });
    profile_hover_classification(sheet, &classification);
    classification
}

const HOVER_UNCOVERED_CATEGORIES: [&str; 13] = [
    "counter-styles", "scope", "normal-container-skip", "nested-only-container", "slotted", "pseudo-slot", "generated-content",
    "invalid-selector", "changing-has", "positional", "sibling", "other-pseudo", "other-context",
];

fn uncovered_hover_rule_category(sheet: &Stylesheet, rule: &CssRule) -> usize {
    // This exact field, unlike nested-only conditions, is skipped by the
    // normal matcher. Report it even when another guard also rejects the rule.
    if !rule.container_condition.is_empty() { return 2; }
    if !rule.nested_container_conditions.is_empty() { return 3; }
    if !sheet.counter_styles.is_empty() { return 0; }
    if rule.scope_selector.is_some() || rule.scope_limit_selector.is_some() || !rule.scopes.is_empty() { return 1; }
    if rule.is_slotted || rule.slotted_slot_selector.is_some() { return 4; }
    if !matches!(rule.pseudo_element, PseudoElement::None | PseudoElement::Before | PseudoElement::After) { return 5; }
    if rule.declarations.keys().chain(rule.important_declarations.keys())
        .any(|name| name.starts_with("counter-") || name == "content") { return 6; }
    if rule.selectors.is_empty() || rule.selectors.iter().any(|selector| !selector.valid) { return 7; }
    fn parts(selector: &CssSelector, flags: &mut [bool; 4]) {
        for part in &selector.parts {
            match part {
                SelectorPart::Has(branches) => {
                    flags[0] |= branches.iter().any(|branch| selector_has_state(branch, "hover"));
                    for branch in branches { parts(branch, flags); }
                }
                SelectorPart::Nth { .. } => flags[1] = true,
                SelectorPart::NthFiltered { selectors, .. } => {
                    flags[1] = true;
                    for branch in selectors { parts(branch, flags); }
                }
                SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling | Combinator::Column) => flags[2] = true,
                SelectorPart::PseudoClass(name) => {
                    flags[1] |= matches!(name.as_str(), "first-child" | "last-child" | "only-child"
                        | "first-of-type" | "last-of-type" | "only-of-type");
                    flags[3] |= name != "hover" && !hover_probe_unchanged_pseudo(name);
                }
                SelectorPart::Not(inner) => parts(inner, flags),
                SelectorPart::Is(branches) | SelectorPart::Where(branches) => {
                    for branch in branches { parts(branch, flags); }
                }
                _ => {}
            }
        }
    }
    let mut flags = [false; 4];
    for selector in &rule.selectors { parts(selector, &mut flags); }
    flags.iter().position(|flag| *flag).map_or(12, |index| 8 + index)
}

fn hover_diagnostic_selector_label(index: usize, rule: &CssRule) -> String {
    let selector: String = rule.original_selector.chars().take(192)
        .map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("rule:{index} selectors:{} {selector}", rule.selectors.len())
}

fn profile_hover_classification(sheet: &std::sync::Arc<Stylesheet>, classification: &HoverProbeClassification) {
    if !crate::profile::is_enabled() { return; }
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var("WEBCORE_TRACE_HOVER_CLASSIFICATION").as_deref() == Ok("1")) { return; }
    thread_local! {
        // Diagnostics only: weak ownership does not retain stylesheet payloads.
        static REPORTED: std::cell::RefCell<std::collections::VecDeque<(u64, std::sync::Weak<Stylesheet>)>>
            = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    }
    let epoch = crate::profile::epoch();
    if REPORTED.with_borrow_mut(|reported| {
        reported.retain(|(previous_epoch, previous)| *previous_epoch == epoch && previous.strong_count() != 0);
        if reported.iter().any(|(_, previous)| previous.ptr_eq(&std::sync::Arc::downgrade(sheet))) { return true; }
        if reported.len() == 4 { reported.pop_front(); }
        reported.push_back((epoch, std::sync::Arc::downgrade(sheet)));
        false
    }) { return; }
    let started = std::time::Instant::now();
    let mut counts = [0usize; HOVER_UNCOVERED_CATEGORIES.len()];
    let mut uncovered = 0;
    let mut selectors = 0;
    for (index, rule) in sheet.rules.iter().enumerate() {
        if classification.local.contains(&index) || classification.ancestors.contains(&index) { continue; }
        uncovered += 1;
        selectors += rule.selectors.len();
        let category = uncovered_hover_rule_category(sheet, rule);
        counts[category] += 1;
        if uncovered <= 8 {
            crate::profile::record_resource_for(epoch, "hover-rule-uncovered",
                &hover_diagnostic_selector_label(index, rule), HOVER_UNCOVERED_CATEGORIES[category],
                0, started.elapsed());
        }
    }
    let categories = HOVER_UNCOVERED_CATEGORIES.iter().zip(counts)
        .map(|(name, count)| format!("{name}:{count}")).collect::<Vec<_>>().join(" ");
    let label = format!("rules:{} local:{} bounded:{} uncovered:{uncovered} uncovered-selectors:{selectors} {categories}",
        sheet.rules.len(), classification.local.len(), classification.ancestors.len());
    crate::profile::record_resource_for(epoch, "hover-rule-coverage", &label, "subset",
        0, started.elapsed());
}

/// The existing context-free proof permits precisely the empty DOM contexts
/// used by flatten_local_probe. Match bounded subjects through the same matcher
/// without flattening/traversing their unrelated descendants.
fn local_state_matches(
    doc: &Document, sheet: &Stylesheet, affected: &HashSet<u32>,
    hover: &HashSet<u32>, focus: &HashSet<u32>, active: &HashSet<u32>,
) -> Option<crate::css::cascade::MatchMap> {
    if affected.len() > 64 { return None; }
    let mut matches = crate::css::cascade::MatchMap::new();
    let mut candidates = Vec::new();
    let siblings = std::sync::Arc::new(Vec::new());
    let view_transition_state = doc.active_view_transition_selector_state();
    // Each rule's `@media` truth, built once for the probe (not parsed per
    // subject and candidate rule).
    let mut media: Option<Vec<bool>> = None;
    for id in affected {
        let node = doc.get_node(*id)?;
        if node.node_id != *id { return None; }
        if node.node_id == 0 || !node.is_element()
            || is_layout_fragment(node)
            || matches!(node.tag.as_str(), "::before" | "::after") { continue; }
        #[cfg(test)]
        LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(count.get() + 1));
        sheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
            node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(),
            &mut candidates);
        if candidates.is_empty() {
            // Preserve the canonical subject domain without invoking the matcher.
            matches.insert(*id, crate::css::cascade::MatchSets::default());
            continue;
        }
        #[cfg(test)]
        LOCAL_STATE_PROBE_MATCHER_CALLS.with(|count| count.set(count.get() + 1));
        let sets = crate::css::cascade::match_rules_for_document(
            node, sheet, &[], &[], 0, 1, 0, 1, doc.viewport_w, doc.viewport_h,
            doc.focused_box, doc.keyboard_focus, hover, focus, active,
            doc.fragment_target_id(), &doc.base_url, &[], &siblings, &[], &[],
            &mut candidates,
            Some(media.get_or_insert_with(|| sheet.rule_media_matches(doc.viewport_w, doc.viewport_h)).as_slice()),
            &view_transition_state,
        );
        matches.insert(*id, sets);
    }
    Some(matches)
}

fn hover_probe_unchanged_pseudo(name: &str) -> bool {
    // Both hover samples share one immutable active chain. This dependency
    // proof is not used for a changing active-state probe or empty contexts.
    !matches!(name, "modal" | "popover-open" | "fullscreen" | "-webcore-in-top-layer" | "-webcore-modal-in-top-layer")
        && borrowed_node_state_pseudo_supported(name)
}

fn borrowed_node_state_pseudo_supported(name: &str) -> bool {
    // Top-layer pseudos read the same copied scalar as native control state;
    // they do not inspect layout or change the borrowed tree interpretation.
    matches!(name, "link" | "any-link" | "visited" | "focus" | "focus-visible"
        | "focus-within" | "active" | "disabled" | "enabled"
        | "checked" | "indeterminate" | "placeholder-shown" | "blank"
        | "autofill" | "required" | "optional" | "modal" | "popover-open" | "fullscreen"
        | "-webcore-in-top-layer" | "-webcore-modal-in-top-layer")
}

fn local_state_probe_rules(sheet: &Stylesheet, state: &str) -> HashSet<usize> {
    fn state_only(selector: &CssSelector, state: &str, allow_subject_state: bool) -> bool {
        let subject_start = selector.parts.iter().rposition(|part|
            matches!(part, SelectorPart::Combinator(_))).map_or(0, |index| index + 1);
        selector.valid && selector.parts.iter().enumerate().all(|(index, part)| {
            let subject = allow_subject_state && index >= subject_start;
            match part {
                SelectorPart::PseudoClass(name) => (state == "hover" && hover_probe_unchanged_pseudo(name))
                    || subject && (name == state
                    || state == "focus" && name == "focus-visible"
                    || state == "value" && matches!(name.as_str(), "placeholder-shown" | "blank")),
                SelectorPart::Not(inner) => state_only(inner, state, subject),
                SelectorPart::Is(branches) | SelectorPart::Where(branches) =>
                    !branches.is_empty() && branches.iter().all(|branch| state_only(branch, state, subject)),
                // A hover-free relational condition reads the same immutable
                // tree in both probes; it cannot expand the hover footprint.
                SelectorPart::Has(branches) => state == "hover"
                    && branches.iter().all(|branch| !selector_has_state(branch, "hover")),
                SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                    | SelectorPart::Universal | SelectorPart::Attribute { .. }
                    | SelectorPart::Combinator(_) => true,
                _ => false,
            }
        })
    }
    if !sheet.counter_styles.is_empty() { return HashSet::new(); }
    sheet.rules.iter().enumerate().filter_map(|(index, rule)| {
        ((if state == "hover" { hover_subject_probe_rule_scope_safe(rule) }
            else { subject_probe_rule_scope_safe(rule) })
            && rule.selectors.iter().all(|selector| state_only(selector, state, true)))
            .then_some(index)
    }).collect()
}

fn ancestor_hover_probe_rules(sheet: &Stylesheet) -> HashSet<usize> {
    fn compound_part(part: &SelectorPart, ancestor: bool) -> bool {
        match part {
            SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                | SelectorPart::Universal | SelectorPart::Attribute { .. } => true,
            SelectorPart::PseudoClass(name) => hover_probe_unchanged_pseudo(name)
                || ancestor && name == "hover",
            SelectorPart::Not(inner) => inner.valid
                && inner.parts.iter().all(|part| compound_part(part, ancestor)),
            SelectorPart::Is(branches) | SelectorPart::Where(branches) => !branches.is_empty()
                && branches.iter().all(|branch| branch.valid
                    && branch.parts.iter().all(|part| compound_part(part, ancestor))),
            SelectorPart::Has(branches) => branches.iter()
                .all(|branch| !selector_has_state(branch, "hover")),
            _ => false,
        }
    }
    if !sheet.counter_styles.is_empty() { return HashSet::new(); }
    sheet.rules.iter().enumerate().filter_map(|(index, rule)| {
        let bounded = hover_subject_probe_rule_scope_safe(rule) && rule.selectors.iter().all(|selector| {
            if !selector.valid { return false; }
            // Non-hover alternatives remain identical during this probe.
            if !selector_has_state(selector, "hover") { return true; }
            let subject_start = selector.parts.iter().rposition(|part|
                matches!(part, SelectorPart::Combinator(_))).map_or(0, |index| index + 1);
            selector.parts[..subject_start].iter().any(|part|
                super::selector::selector_part_has_state(part, "hover"))
                && selector.parts.iter().enumerate().all(|(position, part)| match part {
                    SelectorPart::Combinator(Combinator::Child | Combinator::Descendant) => true,
                    _ => compound_part(part, position < subject_start),
                })
        });
        bounded.then_some(index)
    }).collect()
}

fn hover_descendant_subjects(root: &WebCore, anchors: &HashSet<u32>) -> HashSet<u32> {
    hover_descendant_subjects_in_view(root, anchors, super::matching::SelectorTreeView::Raw)
}

fn hover_descendant_subjects_in_view(root: &WebCore, anchors: &HashSet<u32>,
    view: super::matching::SelectorTreeView) -> HashSet<u32> {
    fn walk(node: &WebCore, anchors: &HashSet<u32>, inside: bool, subjects: &mut HashSet<u32>,
        view: super::matching::SelectorTreeView) {
        if inside && node.node_id != 0 { subjects.insert(node.node_id); }
        let inside = inside || anchors.contains(&node.node_id);
        for child in view.child_row(node).iter() { walk(child, anchors, inside, subjects, view); }
    }
    let mut subjects = HashSet::new();
    walk(root, anchors, false, &mut subjects, view);
    subjects
}

fn bounded_hover_anchors(root: &WebCore, sheet: &Stylesheet,
    rules: &HashSet<usize>, anchors: &HashSet<u32>) -> HashSet<u32> {
    bounded_hover_anchors_in_view(root, sheet, rules, anchors, super::matching::SelectorTreeView::Raw)
}

fn bounded_hover_anchors_in_view(root: &WebCore, sheet: &Stylesheet,
    rules: &HashSet<usize>, anchors: &HashSet<u32>, view: super::matching::SelectorTreeView) -> HashSet<u32> {
    // Only positive simple constraints are necessary conditions. Dropping
    // functional/native-state parts widens this test; the canonical matcher
    // still decides complete selectors with their real contexts.
    let compounds: Vec<_> = rules.iter().flat_map(|index| &sheet.rules[*index].selectors)
        .flat_map(|selector| selector.parts.split(|part|
            matches!(part, SelectorPart::Combinator(_))))
        .filter(|parts| selector_parts_have_state(parts, "hover"))
        .map(|parts| CssSelector::new(parts.iter().filter(|part| matches!(part,
            SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                | SelectorPart::Universal | SelectorPart::Attribute { .. })).cloned().collect()))
        .collect();
    fn walk(node: &WebCore, anchors: &HashSet<u32>, compounds: &[CssSelector],
        result: &mut HashSet<u32>, view: super::matching::SelectorTreeView) {
        if anchors.contains(&node.node_id) && compounds.iter().any(|selector|
            selector.parts.is_empty() || selector.matches_box(node)) {
            result.insert(node.node_id);
        }
        for child in view.child_row(node).iter() { walk(child, anchors, compounds, result, view); }
    }
    let mut result = HashSet::new();
    walk(root, anchors, &compounds, &mut result, view);
    result
}

fn forward_sibling_hover_probe_rules(sheet: &Stylesheet) -> HashSet<usize> {
    if !sheet.counter_styles.is_empty() { return HashSet::new(); }
    sheet.rules.iter().enumerate().filter_map(|(index, rule)| {
        let mut sibling = false;
        let bounded = hover_subject_probe_rule_scope_safe(rule) && rule.selectors.iter().all(|selector| {
            if !selector.valid { return false; }
            let subject_start = selector.parts.iter().rposition(|part|
                matches!(part, SelectorPart::Combinator(_))).map_or(0, |index| index + 1);
            // Keep functional/positional/relational alternatives on the old
            // path. Every changing hover must be on an earlier compound.
            let mut changing_anchor = false;
            selector.parts.iter().enumerate().all(|(position, part)| match part {
                SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                    | SelectorPart::Universal | SelectorPart::Attribute { .. } => true,
                SelectorPart::PseudoClass(name) => {
                    if name == "hover" && position < subject_start {
                        changing_anchor = true;
                        true
                    } else { hover_probe_unchanged_pseudo(name) }
                }
                SelectorPart::Combinator(Combinator::Child | Combinator::Descendant) => true,
                SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling) => {
                    // A hover-free alternative, or a sibling relation before
                    // the changing anchor, cannot expand its forward reach.
                    sibling |= changing_anchor;
                    true
                }
                _ => false,
            })
        });
        (bounded && sibling).then_some(index)
    }).collect()
}

fn hover_forward_subjects(root: &WebCore, anchors: &HashSet<u32>) -> HashSet<u32> {
    hover_forward_subjects_in_view(root, anchors, super::matching::SelectorTreeView::Raw)
}

fn hover_forward_subjects_in_view(root: &WebCore, anchors: &HashSet<u32>,
    view: super::matching::SelectorTreeView) -> HashSet<u32> {
    fn walk(node: &WebCore, anchors: &HashSet<u32>, inside: bool, subjects: &mut HashSet<u32>,
        view: super::matching::SelectorTreeView) {
        if inside && node.node_id != 0 { subjects.insert(node.node_id); }
        let inside = inside || anchors.contains(&node.node_id);
        let mut following = false;
        for child in view.child_row(node).iter() {
            walk(child, anchors, inside || following, subjects, view);
            // All following siblings are required even for chained `+`.
            following |= child.is_element() && anchors.contains(&child.node_id);
        }
    }
    let mut subjects = HashSet::new();
    walk(root, anchors, false, &mut subjects, view);
    subjects
}

fn native_local_subjects(doc: &Document, state: NativeSelectorState) -> HashSet<u32> {
    match state {
        NativeSelectorState::Focus => [doc.focused_box].into_iter().filter(|id| *id != 0).collect(),
        NativeSelectorState::Active => build_hover_chain(&doc.root, doc.active_box),
        _ => HashSet::new(),
    }
}

fn live_probe_depth_safe(node: &WebCore, depth: usize) -> bool {
    // Extra anonymous ancestors must not push a real subject past the
    // matcher's depth limit when normalization would have removed them.
    depth < MAX_CASCADE_DEPTH && node.children.iter()
        .all(|child| live_probe_depth_safe(child, depth + 1))
}

#[derive(Default)]
struct SnapshotPayloadCounts {
    nodes: usize,
    fragments: usize,
    shadow_roots: usize,
    svg_documents: usize,
    tag_bytes: usize,
    attribute_bytes: usize,
    text_bytes: usize,
    value_bytes: usize,
    data_bytes: usize,
    resolved_src_bytes: usize,
}

impl SnapshotPayloadCounts {
    fn observe(&mut self, node: &WebCore) {
        self.nodes += 1;
        self.fragments += usize::from(is_layout_fragment(node));
        self.shadow_roots += usize::from(node.shadow_root.is_some());
        self.svg_documents += usize::from(node.svg_document.is_some());
        self.tag_bytes += node.tag.len();
        self.attribute_bytes += node.attributes.iter().map(|(key, value)| key.len() + value.len()).sum::<usize>();
        self.text_bytes += node.text.len();
        self.value_bytes += node.value_state.as_ref().map_or(0, String::len);
        self.data_bytes += node.data.iter().map(|(key, value)| key.len() + value.len()).sum::<usize>();
        self.resolved_src_bytes += node.resolved_src.len();
    }

    // Excludes vector/map storage, SVG internals, inspector records and shared
    // Arc payloads (including copy-on-write attributes); these are copied
    // string lengths, not retained heap capacity. attribute_bytes remains a
    // logical payload count in the diagnostic label, not newly copied storage.
    fn string_bytes_lower_bound(&self) -> usize {
        self.tag_bytes + self.text_bytes + self.value_bytes
            + self.data_bytes + self.resolved_src_bytes
    }

    fn label(&self, root: u32) -> String {
        format!(
            "node:{root} nodes:{} fragments:{} shadows:{} source_svg_documents:{} tag_bytes:{} attribute_bytes:{} text_bytes:{} value_bytes:{} data_bytes:{} resolved_src_bytes:{}",
            self.nodes, self.fragments, self.shadow_roots, self.svg_documents,
            self.tag_bytes, self.attribute_bytes, self.text_bytes, self.value_bytes,
            self.data_bytes, self.resolved_src_bytes,
        )
    }
}

fn snapshot_diagnostics_enabled() -> bool {
    crate::profile::is_enabled()
        && std::env::var_os("WEBCORE_PROFILE_MATCH_SNAPSHOT").is_some()
}

#[cfg(test)]
thread_local! {
    static MATCHING_SNAPSHOT_NODE_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FORCE_OWNED_NORMAL_MATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn matching_snapshot_node_copies() -> usize {
    MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get())
}

fn matching_tree_snapshot(node: &WebCore) -> WebCore {
    matching_tree_snapshot_counted(node, &mut None, retain_snapshot_render_payloads())
}

fn retain_snapshot_render_payloads() -> bool {
    static RETAIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RETAIN.get_or_init(|| std::env::var_os("WEBCORE_RETAIN_MATCH_SNAPSHOT_PAYLOADS").is_some())
}

fn matching_tree_snapshot_counted(node: &WebCore, payload: &mut Option<SnapshotPayloadCounts>, retain_render: bool) -> WebCore {
    matching_tree_snapshot_node(node, payload, retain_render, false)
}

fn matching_tree_snapshot_node(
    node: &WebCore,
    payload: &mut Option<SnapshotPayloadCounts>,
    retain_render: bool,
    raw_text_child: bool,
) -> WebCore {
    struct Frame<'a> {
        source: &'a WebCore,
        snapshot: WebCore,
        next_child: usize,
        next_shadow_child: usize,
        shadow_child: bool,
    }
    fn frame<'a>(source: &'a WebCore, payload: &mut Option<SnapshotPayloadCounts>,
        retain_render: bool, raw_text_child: bool, shadow_child: bool) -> Frame<'a> {
        Frame { source,
            snapshot: matching_snapshot_fields(source, payload, retain_render, raw_text_child),
            next_child: 0, next_shadow_child: 0, shadow_child }
    }
    let mut stack = vec![frame(node, payload, retain_render, raw_text_child, false)];
    loop {
        let current = stack.last_mut().expect("snapshot traversal retains its root");
        let source = current.source;
        if let Some(child) = source.children.get(current.next_child) {
            current.next_child += 1;
            let raw_text_child = matches!(source.tag.as_str(), "script" | "style");
            stack.push(frame(child, payload, retain_render, raw_text_child, false));
            continue;
        }
        if let Some(child) = source.shadow_root.as_ref()
            .and_then(|shadow| shadow.children.get(current.next_shadow_child)) {
            current.next_shadow_child += 1;
            stack.push(frame(child, payload, retain_render, false, true));
            continue;
        }
        let completed = stack.pop().unwrap();
        let Some(parent) = stack.last_mut() else { return completed.snapshot; };
        if completed.shadow_child {
            parent.snapshot.shadow_root.as_mut().unwrap().children.push(completed.snapshot);
        } else {
            parent.snapshot.children.push(completed.snapshot);
        }
    }
}

fn matching_snapshot_fields(
    node: &WebCore,
    payload: &mut Option<SnapshotPayloadCounts>,
    retain_render: bool,
    raw_text_child: bool,
) -> WebCore {
    #[cfg(test)]
    MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.set(copies.get().saturating_add(1)));
    let raw_text_parent = matches!(node.tag.as_str(), "script" | "style");
    // Selectors only inspect raw-source text for :empty; :dir skips these
    // elements. Preserve that distinction without cloning stylesheet/script bytes.
    let snapshot_text = if !retain_render && raw_text_parent {
        String::new()
    } else if !retain_render && raw_text_child && node.is_text_node() {
        if node.text.is_empty() { String::new() } else { "x".into() }
    } else {
        node.text.clone()
    };
    if let Some(payload) = payload.as_mut() {
        payload.observe(node);
        payload.text_bytes -= node.text.len();
        payload.text_bytes += snapshot_text.len();
    }
    // Keep exhaustive field coverage, but do not copy render/inspector payloads
    // into this selector-only view. State and DOM data retain Clone semantics.
    macro_rules! snapshot_fields {
        ($($field:ident),+; omit $($omitted:ident),+ $(,)?) => {{
            let WebCore { children, shadow_root, layout: _, text: _, paint_state_flags, $($field),+, $($omitted),+ } = node;
            WebCore {
                children: Vec::with_capacity(children.len()),
                shadow_root: shadow_root.as_ref().map(|shadow|
                    Box::new(matching_shadow_snapshot_fields(shadow))),
                layout: LayoutBox::default(),
                text: snapshot_text,
                paint_state_flags: *paint_state_flags & !(WebCore::SCOPED_VIEW_TRANSITION_INTRINSIC_HOLD
                    | if retain_render { 0 } else { WebCore::EMBEDDED_SVG_REFERENCE_FILTER_ALLOWED }),
                $($field: $field.clone()),+
                , $($omitted: if retain_render { $omitted.clone() } else { Default::default() }),+
            }
        }};
    }
    snapshot_fields!(
        tag, node_id, style, attributes, namespaces, component_width, component_height,
        resolved_src, native_image_requests, content_image, image_is_fallback, image_load_failed, counter_symbol_image, generated_content_image, image_data_width, image_data_height,
        image_width, image_height, image_source_density, selected_source_dimensions,
        animated_image_frame, animated_image_last_tick,
        media_current_time, media_duration, media_paused, media_ended, media_seeking,
        media_muted, media_buffering, external_video_overlay, bg_image_width,
        bg_image_height, bg_image_ratio_only, bg_image_resolution,
        svg_tree_path, svg_animation_overrides,
        svg_animation_controls, svg_animation_start_time, svg_viewbox_w, svg_viewbox_h,
        checkedness, dirty_checked, selectedness, dirty_selectedness, value_state,
        dirty_value, autofilled, input_cursor, input_sel_anchor, input_sel_direction,
        top_layer_kind, data, hover_applied, cascade_dirty,
        has_dirty_descendant, has_dirty_layout_descendant, parser_suppressed,
        custom_element_upgraded;
        omit svg_document, matched_rules, animated_image, image_data,
        bg_image_data, additional_bg_images, svg_background_sources, mask_images,
    )
}

fn matching_shadow_snapshot_fields(shadow: &ShadowRoot) -> ShadowRoot {
    let ShadowRoot {
        children, stylesheet, document_stylesheets, style_scope_roots, mode, node_id, delegates_focus,
        slot_assignment, clonable, serializable, adopted_stylesheets, slot_own_children, manual_slots,
    } = shadow;
    ShadowRoot {
        children: Vec::with_capacity(children.len()),
        stylesheet: stylesheet.clone(),
        document_stylesheets: document_stylesheets.clone(),
        style_scope_roots: style_scope_roots.clone(),
        mode: *mode,
        node_id: *node_id,
        delegates_focus: *delegates_focus,
        slot_assignment: *slot_assignment,
        clonable: *clonable,
        serializable: *serializable,
        adopted_stylesheets: adopted_stylesheets.clone(),
        slot_own_children: slot_own_children.clone(),
        manual_slots: manual_slots.clone(),
    }
}

fn normalized_match_tree(root: &WebCore, sheet: &Stylesheet, candidates_only: bool) -> Option<WebCore> {
    // Layout fragments must not become selector ancestors or nth siblings.
    // Normalize a private view so probing a no-op interaction cannot destroy
    // the live tree's geometry or inline caches.
    let normalize_profile = candidates_only.then(||
        crate::profile::span(crate::profile::Phase::CascadeProbeNormalize));
    let normalized = if has_layout_fragments(root)
        && !(candidates_only && context_free_probe_sheet(sheet) && live_probe_depth_safe(root, 0))
    {
        if snapshot_diagnostics_enabled() {
            let epoch = crate::profile::epoch();
            let mut payload = Some(SnapshotPayloadCounts::default());
            let copy_started = std::time::Instant::now();
            let mut normalized = matching_tree_snapshot_counted(root, &mut payload, retain_snapshot_render_payloads());
            let copy_elapsed = copy_started.elapsed();
            let unwrap_started = std::time::Instant::now();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut normalized);
            let unwrap_elapsed = unwrap_started.elapsed();
            let payload = payload.unwrap();
            let label = payload.label(root.node_id);
            crate::profile::record_resource_for(
                epoch, "matching-snapshot", &label,
                if candidates_only { "probe-copy" } else { "apply-copy" },
                payload.string_bytes_lower_bound(), copy_elapsed,
            );
            crate::profile::record_resource_for(
                epoch, "matching-snapshot", &label,
                if candidates_only { "probe-unwrap" } else { "apply-unwrap" },
                0, unwrap_elapsed,
            );
            Some(normalized)
        } else {
            let mut normalized = matching_tree_snapshot(root);
            crate::layout::block::unwrap_all_anonymous_blocks(&mut normalized);
            Some(normalized)
        }
    } else { None };
    drop(normalize_profile);
    normalized
}

fn drop_normalized_match_tree(normalized: Option<WebCore>, candidates_only: bool) {
    let _normalize_drop = candidates_only.then(||
        crate::profile::span(crate::profile::Phase::CascadeProbeNormalizeDrop));
    if snapshot_diagnostics_enabled() {
        let Some(tree) = normalized else { return; };
        let epoch = crate::profile::epoch();
        let root = tree.node_id;
        let started = std::time::Instant::now();
        drop(tree);
        let elapsed = started.elapsed();
        crate::profile::record_resource_for(
            epoch, "matching-snapshot", &format!("node:{root}"),
            if candidates_only { "probe-drop" } else { "apply-drop" },
            0, elapsed,
        );
    } else {
        drop(normalized);
    }
}

pub(super) fn match_normalized_tree(root: &WebCore, sheet: &Stylesheet, vw: f32, vh: f32,
    focused: u32, keyboard: bool, hover: &HashSet<u32>, focus: &HashSet<u32>,
    active: &HashSet<u32>, target: u32, url: &str, selected: Option<&HashSet<u32>>,
    candidates_only: bool,
) -> crate::css::cascade::MatchMap {
    match_normalized_tree_with_view_transition(root, sheet, vw, vh, focused, keyboard,
        hover, focus, active, target, url, selected, candidates_only, &INACTIVE_SELECTOR_STATE)
}

pub(super) fn match_normalized_tree_with_view_transition(root: &WebCore, sheet: &Stylesheet, vw: f32, vh: f32,
    focused: u32, keyboard: bool, hover: &HashSet<u32>, focus: &HashSet<u32>,
    active: &HashSet<u32>, target: u32, url: &str, selected: Option<&HashSet<u32>>,
    candidates_only: bool, view_transition_state: &ViewTransitionSelectorState,
) -> crate::css::cascade::MatchMap {
    #[cfg(test)]
    let borrowed_enabled = !FORCE_OWNED_NORMAL_MATCH.with(|flag| flag.get());
    #[cfg(not(test))]
    let borrowed_enabled = true;
    if borrowed_enabled && has_layout_fragments(root) && borrowed_normal_probe_supported(root, sheet) {
        let prepared = crate::css::cascade_parallel::prepare_cascade_probe_in_view(
            root, sheet, vw, vh, selected, candidates_only, None,
            super::matching::SelectorTreeView::NormalizedFormatting);
        return prepared.with_view_transition_state(view_transition_state).matches(focused, keyboard, hover, focus, active, target, url);
    }
    let normalized = normalized_match_tree(root, sheet, candidates_only);
    let matches = crate::css::cascade_parallel::prepare_cascade_match(
        normalized.as_ref().unwrap_or(root), sheet, vw, vh, selected, candidates_only)
        .with_view_transition_state(view_transition_state)
        .matches(focused, keyboard, hover, focus, active, target, url);
    drop_normalized_match_tree(normalized, candidates_only);
    matches
}

fn normalize_dirty_ancestors(node: &mut WebCore) {
    if node.cascade_dirty || !node.has_dirty_descendant { return; }
    // Clean fragments own cached inline geometry. Only flatten a fragment
    // when the dirty traversal needs to enter it; matching uses the normalized
    // DOM view separately, including clean siblings and their DOM positions.
    let dirty_fragment = |child: &WebCore| {
        is_layout_fragment(child) && (child.cascade_dirty || child.has_dirty_descendant)
    };
    while node.children.iter().any(dirty_fragment) {
        let children = std::mem::take(&mut node.children);
        for child in children {
            if dirty_fragment(&child) { node.children.extend(child.children); }
            else { node.children.push(child); }
        }
        node.layout.layout_dirty = true;
    }
    for child in &mut node.children { normalize_dirty_ancestors(child); }
}

fn shadow_state_requires_full_cascade(root: &WebCore, targets: &HashSet<u32>) -> bool {
    fn state_dependent(selector: &CssSelector) -> bool {
        selector_has_state(selector, "hover")
            || NativeSelectorState::ALL.iter().any(|state| state.affects(selector))
    }
    fn has_combinator(selector: &CssSelector) -> bool {
        selector.parts.iter().any(|part| match part {
            SelectorPart::Combinator(_) => true,
            SelectorPart::Not(inner) => has_combinator(inner),
            SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) | SelectorPart::NthFiltered { selectors: list, .. } =>
                list.iter().any(has_combinator),
            _ => false,
        })
    }
    fn host_dependent(selector: &CssSelector) -> bool {
        selector.parts.iter().any(|part| match part {
            // Functional forms can contain scope/state selectors (including
            // nth `of S`). Keep these unproven scoped cases on the old path.
            // `:lang()`/`:dir()` read language and direction, never host or
            // interaction state; every shadow sheet carries the UA's
            // `rt:lang(zh)` (css-ruby-1 Appendix A).
            SelectorPart::PseudoClass(name) => name == "host" || (name.contains('(')
                && !["lang(", "dir("].iter().any(|head| name.get(..head.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(head)))),
            SelectorPart::Nth { .. } => true,
            SelectorPart::NthFiltered { .. } => true,
            SelectorPart::Not(inner) => host_dependent(inner),
            SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
                list.iter().any(host_dependent),
            _ => false,
        })
    }
    fn walk(node: &WebCore, targets: &HashSet<u32>, in_shadow: bool) -> bool {
        // Projected light nodes and scoped state targets need the existing
        // scoped cascade. An unrelated, slot-free extension root does not.
        if in_shadow && (node.tag == "slot" || targets.contains(&node.node_id)) {
            return true;
        }
        if let Some(shadow) = &node.shadow_root {
            if targets.contains(&shadow.node_id)
                || shadow.stylesheet.rules.iter().any(|rule|
                rule.selectors.iter().any(|selector| host_dependent(selector)
                    || (state_dependent(selector) && has_combinator(selector)))
                    || rule.scope_selector.iter().chain(rule.scope_limit_selector.iter())
                        .chain(rule.scopes.iter().flat_map(|scope|
                            scope.root.iter().chain(scope.limit.iter())))
                        .any(|selector| host_dependent(selector) || state_dependent(selector)))
                || shadow.children.iter().any(|child| walk(child, targets, true)) {
                return true;
            }
        }
        node.children.iter().any(|child| walk(child, targets, in_shadow))
    }
    walk(root, targets, false)
}

fn native_shadow_state_requires_full_cascade(doc: &Document) -> bool {
    shadow_state_requires_full_cascade(&doc.root,
        &[doc.focused_box, doc.active_box, doc.hovered_box].into_iter()
            .filter(|id| *id != 0).collect())
}

/// Active assignment has no intervening callbacks: both states share one DOM view.
pub(crate) fn change_active_target(doc: &mut Document, target: u32) -> bool {
    if doc.active_box == target { return false; }
    let _profile = crate::profile::span(crate::profile::Phase::CascadeMarkDirty);
    {
        let _index = crate::profile::span(crate::profile::Phase::CascadeProbeIndex);
        doc.stylesheet.rebuild_index();
    }
    let guarded_targets = [doc.focused_box, doc.active_box, doc.hovered_box, target]
        .into_iter().filter(|id| *id != 0).collect();
    if shadow_state_requires_full_cascade(&doc.root, &guarded_targets) {
        doc.active_box = target;
        doc.style_dirty = true;
        return true;
    }
    if doc.stylesheet.native_state_rules[NativeSelectorState::Active.index()].is_empty() {
        doc.active_box = target;
        return true;
    }
    if doc.style_dirty || doc.viewport_w <= 0.0 {
        doc.active_box = target;
        doc.style_dirty = true;
        return true;
    }
    let sheet = {
        let _subset = crate::profile::span(crate::profile::Phase::CascadeProbeSubset);
        doc.stylesheet.native_state_subset(NativeSelectorState::Active)
    };
    let old = build_hover_chain(&doc.root, doc.active_box);
    let new = build_hover_chain(&doc.root, target);
    let hover = build_hover_chain(&doc.root, doc.hovered_box);
    let focus = build_hover_chain(&doc.root, doc.focused_box);
    let local_rules = local_state_probe_rules(&sheet, "active");
    let affected_nodes = old.symmetric_difference(&new).copied().collect();
    let filter = crate::css::cascade_parallel::ProbeSubjectFilter {
        local_rules: &local_rules, affected_nodes: &affected_nodes,
        ancestor_hover: None, context_free: context_free_probe_sheet(&sheet),
    };
    // With no synthetic ID-zero wrappers, these unique document chains also
    // prove the same depth bound as the normal local flattening path.
    let local = (filter.context_free && local_rules.len() == sheet.rules.len()
        && !old.contains(&0) && !new.contains(&0)
        && old.len().max(new.len()) < MAX_CASCADE_DEPTH).then(|| {
        local_state_matches(doc, &sheet, &affected_nodes, &hover, &focus, &old)
            .zip(local_state_matches(doc, &sheet, &affected_nodes, &hover, &focus, &new))
    }).flatten();
    let (before, after) = if let Some(matches) = local { matches } else {
        let normalized = normalized_match_tree(&doc.root, &sheet, true);
        let prepared = crate::css::cascade_parallel::prepare_cascade_probe(
            normalized.as_ref().unwrap_or(&doc.root), &sheet,
            doc.viewport_w, doc.viewport_h, None, true, Some(&filter))
        .with_view_transition_state(&doc.active_view_transition_selector_state());
        let matches = |active: &HashSet<u32>| prepared.matches(
            doc.focused_box, doc.keyboard_focus, &hover, &focus, active,
            doc.fragment_target_id(), &doc.base_url);
        let matches = (matches(&old), matches(&new));
        drop(prepared);
        drop_normalized_match_tree(normalized, true);
        matches
    };
    doc.active_box = target;
    finish_native_match_changes(doc, &before, &after, true);
    true
}

pub(crate) fn capture_native_state_change(doc: &mut Document, state: NativeSelectorState) -> NativeStateChange {
    capture_native_state_change_impl(doc, state, None)
}

/// Focus supplies old/new targets; a bounded value edit supplies its one control.
/// Unknown footprints and other native state changes keep the existing full probe.
pub(crate) fn capture_native_state_change_with_targets(
    doc: &mut Document,
    state: NativeSelectorState,
    targets: &[u32],
) -> NativeStateChange {
    capture_native_state_change_impl(doc, state, Some(targets))
}

fn capture_native_state_change_impl(
    doc: &mut Document,
    state: NativeSelectorState,
    targets: Option<&[u32]>,
) -> NativeStateChange {
    let _profile = crate::profile::span(crate::profile::Phase::CascadeMarkDirty);
    {
        let _index = crate::profile::span(crate::profile::Phase::CascadeProbeIndex);
        doc.stylesheet.rebuild_index();
    }
    let mut guarded_targets: HashSet<_> = [doc.focused_box, doc.active_box, doc.hovered_box]
        .into_iter().filter(|id| *id != 0).collect();
    if let Some(targets) = targets {
        guarded_targets.extend(targets.iter().copied().filter(|id| *id != 0));
    }
    if shadow_state_requires_full_cascade(&doc.root, &guarded_targets) {
        return NativeStateChange::FullCascade;
    }
    if doc.stylesheet.native_state_rules[state.index()].is_empty() {
        return NativeStateChange::Unaffected;
    }
    if doc.style_dirty || doc.viewport_w <= 0.0 {
        return NativeStateChange::FullCascade;
    }
    let sheet = {
        let _subset = crate::profile::span(crate::profile::Phase::CascadeProbeSubset);
        doc.stylesheet.native_state_subset(state)
    };
    let footprint = targets.filter(|targets| match state {
        NativeSelectorState::Focus => !targets.is_empty()
            && (doc.focused_box == 0 || targets.contains(&doc.focused_box))
            && targets.iter().all(|id| *id == 0 || doc.get_node(*id).is_some()),
        NativeSelectorState::Value => targets.len() == 1 && doc.get_node(targets[0])
            .is_some_and(|node| matches!(node.tag.as_str(), "input" | "textarea")),
        _ => false,
    });
    let local_subjects = match state {
        NativeSelectorState::Focus | NativeSelectorState::Active => {
            let name = if state == NativeSelectorState::Focus { "focus" } else { "active" };
            let rules = local_state_probe_rules(&sheet, name);
            (!rules.is_empty()).then(|| {
                let mut subjects = native_local_subjects(doc, state);
                if let Some(targets) = footprint {
                    subjects.extend(targets.iter().copied().filter(|id| *id != 0));
                }
                (state, subjects, rules)
            })
        }
        NativeSelectorState::Value if footprint.is_some() => {
            let rules = local_state_probe_rules(&sheet, "value");
            (!rules.is_empty()).then(|| (state,
                footprint.unwrap().iter().copied().collect(), rules))
        }
        _ => None,
    };
    let before_limited = footprint.is_some() && local_subjects.is_some();
    let before = if before_limited {
        let (_, subjects, rules) = local_subjects.as_ref().unwrap();
        state_matches_on_subjects(doc, &sheet, rules, subjects)
    } else {
        state_matches(doc, &sheet)
    };
    NativeStateChange::Matched { sheet, before, local_subjects, before_limited }
}

pub(crate) fn finish_native_state_change(doc: &mut Document, change: NativeStateChange) {
    let _profile = crate::profile::span(crate::profile::Phase::CascadeMarkDirty);
    // Focus/active may have moved INTO a scoped tree since capture, including
    // when the document sheet has no corresponding native-state rules.
    if native_shadow_state_requires_full_cascade(doc) {
        doc.style_dirty = true;
        return;
    }
    match change {
        NativeStateChange::Unaffected => {},
        NativeStateChange::FullCascade => doc.style_dirty = true,
        NativeStateChange::Matched { sheet, mut before, local_subjects, before_limited } => {
            // Script/CSSOM mutation owns its independent full invalidation.
            if doc.style_dirty { return; }
            let after = if let Some((state, mut affected, rules)) = local_subjects {
                if before_limited && state == NativeSelectorState::Focus
                    && doc.focused_box != 0 && !affected.contains(&doc.focused_box)
                {
                    // Focus events can redirect focus beyond the supplied footprint.
                    doc.style_dirty = true;
                    return;
                }
                affected.extend(native_local_subjects(doc, state));
                let after = state_matches_on_subjects(doc, &sheet, &rules, &affected);
                // Capture may have used the unrestricted domain. Project its
                // rule pairs through the same final footprint as the after probe.
                for (id, sets) in &mut before {
                    if affected.contains(id) { continue; }
                    for bucket in [
                        &mut sets.matched, &mut sets.hover_matched,
                        &mut sets.active_matched, &mut sets.visited_matched,
                        &mut sets.before_matched, &mut sets.after_matched,
                        &mut sets.selection_matched, &mut sets.placeholder_matched,
                        &mut sets.marker_matched, &mut sets.backdrop_matched,
                        &mut sets.file_selector_button_matched, &mut sets.details_content_matched,
                        &mut sets.spelling_error_matched, &mut sets.grammar_error_matched,
                        &mut sets.first_line_matched, &mut sets.first_letter_matched,
                    ] {
                        bucket.retain(|(_, index, _)| !rules.contains(index));
                    }
                }
                // Unprobed local subjects cannot change for this state transition.
                // Compare identical subject domains so their missing after entries
                // are not mistaken for selector changes.
                before.retain(|id, matches| affected.contains(id) || after.contains_key(id)
                    || matches_nonlocal_probe_rule(matches, &rules));
                after
            } else {
                state_matches(doc, &sheet)
            };
            // Capture/finish can cross arbitrary host callbacks with raw tree access.
            // Keep its original walk; endpoint-valid paths cannot prove no new duplicates.
            finish_native_match_changes(doc, &before, &after, false);
        }
    }
}

pub(crate) fn match_sets_equal(a: &crate::css::cascade::MatchSets, b: &crate::css::cascade::MatchSets) -> bool {
    a.matched == b.matched && a.hover_matched == b.hover_matched
        && a.active_matched == b.active_matched && a.visited_matched == b.visited_matched
        && a.before_matched == b.before_matched && a.after_matched == b.after_matched
        && a.selection_matched == b.selection_matched && a.placeholder_matched == b.placeholder_matched
        && a.marker_matched == b.marker_matched && a.backdrop_matched == b.backdrop_matched
        && a.file_selector_button_matched == b.file_selector_button_matched
        && a.details_content_matched == b.details_content_matched
        && a.spelling_error_matched == b.spelling_error_matched
        && a.grammar_error_matched == b.grammar_error_matched
        && a.first_line_matched == b.first_line_matched && a.first_letter_matched == b.first_letter_matched
}

fn matches_nonlocal_probe_rule(sets: &crate::css::cascade::MatchSets, local: &HashSet<usize>) -> bool {
    [&sets.matched, &sets.hover_matched, &sets.active_matched, &sets.visited_matched,
        &sets.before_matched, &sets.after_matched, &sets.selection_matched,
        &sets.placeholder_matched, &sets.marker_matched, &sets.backdrop_matched,
        &sets.file_selector_button_matched, &sets.details_content_matched,
        &sets.spelling_error_matched, &sets.grammar_error_matched,
        &sets.first_line_matched, &sets.first_letter_matched]
        .into_iter().flatten().any(|(_, index, _)| !local.contains(index))
}

fn changed_match_subject_ids(before: &crate::css::cascade::MatchMap,
    after: &crate::css::cascade::MatchMap) -> HashSet<u32> {
    before.iter().filter_map(|(id, previous)| {
        after.get(id).is_none_or(|current| !match_sets_equal(previous, current)).then_some(*id)
    }).chain(after.keys().filter(|id| !before.contains_key(*id)).copied()).collect()
}

fn mark_changed_match_subjects(root: &mut WebCore, before: &crate::css::cascade::MatchMap,
    after: &crate::css::cascade::MatchMap) -> bool {
    let _mark = crate::profile::span(crate::profile::Phase::CascadeProbeMarkSubjects);
    mark_changed_subject_ids(root, &changed_match_subject_ids(before, after))
}

fn mark_changed_subject_ids(root: &mut WebCore, changed: &HashSet<u32>) -> bool {
    if changed.is_empty() { return false; }
    fn walk(node: &mut WebCore, changed: &HashSet<u32>) -> bool {
        #[cfg(test)]
        HOVER_DIRTY_WALK_VISITS.with(|count| count.set(count.get() + 1));
        let own = changed.contains(&node.node_id);
        if own {
            node.cascade_dirty = true;
            node.layout.layout_dirty = true;
        }
        let mut descendants = false;
        for child in &mut node.children { descendants |= walk(child, changed); }
        node.has_dirty_descendant |= descendants;
        node.has_dirty_layout_descendant |= descendants;
        own || descendants
    }
    walk(root, changed)
}

fn finish_native_match_changes(doc: &mut Document, before: &crate::css::cascade::MatchMap,
    after: &crate::css::cascade::MatchMap, allow_indexed: bool) -> bool {
    // Indexed delivery inherits the current-index contract, not a global
    // uniqueness proof. Capture/finish callers cannot retain it across callbacks.
    let changed = changed_match_subject_ids(before, after);
    #[cfg(test)]
    let baseline = NATIVE_DIRTY_FORCE_BASELINE.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let baseline = false;
    if changed.is_empty() && !baseline { return false; }
    let geometry_clean = !doc.native_state_dirty && {
        #[cfg(test)]
        NATIVE_DIRTY_GEOMETRY_CHECKS.with(|count| count.set(count.get() + 1));
        !doc.has_dirty_layout()
    };
    let _mark = crate::profile::span(crate::profile::Phase::CascadeProbeMarkSubjects);
    let marked = if baseline {
        mark_changed_subject_ids(&mut doc.root, &changed)
    } else if allow_indexed && let Some(paths) = indexed_hover_dirty_paths(doc, &changed, &HashSet::new()) {
        apply_indexed_dirty_paths(&mut doc.root, &paths)
    } else {
        #[cfg(test)]
        NATIVE_DIRTY_FALLBACKS.with(|count| count.set(count.get() + 1));
        // Native changes have no inline-hover pass: keep the original one-walk fallback.
        mark_changed_subject_ids(&mut doc.root, &changed)
    };
    if marked {
        doc.native_state_geometry_reusable = geometry_clean;
        doc.native_state_dirty = true;
    }
    marked
}

fn mark_inline_hover_dirty(node: &mut WebCore, toggled: &HashSet<u32>) -> bool {
    #[cfg(test)]
    HOVER_DIRTY_WALK_VISITS.with(|count| count.set(count.get() + 1));
    let own = toggled.contains(&node.node_id)
        && (node.style.hover_style.is_some() || node.attributes.get("style")
            .is_some_and(|style| style.contains("hover-")));
    if own { node.cascade_dirty = true; node.layout.layout_dirty = true; }
    let mut descendants = false;
    for child in &mut node.children { descendants |= mark_inline_hover_dirty(child, toggled); }
    node.has_dirty_descendant |= descendants;
    node.has_dirty_layout_descendant |= descendants;
    own || descendants
}

#[derive(Default)]
struct HoverDirtyPath {
    own: bool,
    children: std::collections::BTreeMap<u32, HoverDirtyPath>,
}

fn indexed_hover_dirty_paths(doc: &Document, changed: &HashSet<u32>, toggled: &HashSet<u32>)
    -> Option<HoverDirtyPath> {
    #[cfg(test)]
    if HOVER_DIRTY_FORCE_WALK.with(std::cell::Cell::get) { return None; }
    // Large or synthetic footprints keep the established all-node oracle.
    if changed.len() + toggled.len() > 64 { return None; }
    let mut result = HoverDirtyPath::default();
    for id in changed.union(toggled) {
        if *id == 0 { return None; }
        let steps = doc.node_index.get(id)?;
        if steps.len() >= MAX_CASCADE_DEPTH { return None; }
        let mut node = &doc.root;
        for step in steps {
            #[cfg(test)]
            HOVER_DIRTY_INDEX_VISITS.with(|count| count.set(count.get() + 1));
            if node.shadow_root.is_some() || crate::types::is_projected_slot_subtree(node) {
                return None;
            }
            node = node.children.get(*step as usize)?;
        }
        #[cfg(test)]
        HOVER_DIRTY_INDEX_VISITS.with(|count| count.set(count.get() + 1));
        if node.node_id != *id || node.shadow_root.is_some()
            || crate::types::is_projected_slot_subtree(node) { return None; }
        let own = changed.contains(id) || toggled.contains(id)
            && (node.style.hover_style.is_some() || node.attributes.get("style")
                .is_some_and(|style| style.contains("hover-")));
        if !own { continue; }
        let mut path = &mut result;
        for step in steps { path = path.children.entry(*step).or_default(); }
        path.own = true;
    }
    Some(result)
}

fn apply_indexed_dirty_paths(node: &mut WebCore, path: &HoverDirtyPath) -> bool {
    #[cfg(test)]
    HOVER_DIRTY_INDEX_VISITS.with(|count| count.set(count.get() + 1));
    if path.own { node.cascade_dirty = true; node.layout.layout_dirty = true; }
    let mut descendants = false;
    for (step, child) in &path.children {
        descendants |= apply_indexed_dirty_paths(&mut node.children[*step as usize], child);
    }
    node.has_dirty_descendant |= descendants;
    node.has_dirty_layout_descendant |= descendants;
    path.own || descendants
}

fn mark_hover_probe_subjects(doc: &mut Document, changed: &HashSet<u32>, toggled: &HashSet<u32>) -> bool {
    let _mark = crate::profile::span(crate::profile::Phase::CascadeProbeMarkSubjects);
    if let Some(paths) = indexed_hover_dirty_paths(doc, changed, toggled) {
        // All paths were authenticated before any flags were changed. No
        // normalization, callbacks or structural writes intervene here.
        return if paths.own || !paths.children.is_empty() { apply_indexed_dirty_paths(&mut doc.root, &paths) } else { false };
    }
    #[cfg(test)]
    HOVER_DIRTY_INDEX_FALLBACKS.with(|count| count.set(count.get() + 1));
    let changed = mark_changed_subject_ids(&mut doc.root, changed);
    let inline = mark_inline_hover_dirty(&mut doc.root, toggled);
    changed || inline
}

#[cfg(test)]
thread_local! {
    static HOVER_DIRTY_WALK_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HOVER_DIRTY_INDEX_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HOVER_DIRTY_INDEX_FALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HOVER_DIRTY_FORCE_WALK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NATIVE_DIRTY_FORCE_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NATIVE_DIRTY_GEOMETRY_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static NATIVE_DIRTY_FALLBACKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) struct PreparedHoverMatch {
    changed: bool,
    normalized: Option<WebCore>,
}

impl PreparedHoverMatch {
    pub(crate) fn changed(&self) -> bool { self.changed }

    /// Consume immediately in the same layout turn. Between prepare and apply,
    /// only dirty flags and anonymous formatting wrappers may change; no guest
    /// callbacks or DOM/native-state/stylesheet writes may intervene.
    pub(crate) fn apply(self, doc: &mut Document, root_font_px: f32,
        vw: f32, vh: f32, hover_chain: &HashSet<u32>) {
        let target_id = doc.fragment_target_id();
        let view_transition_state = doc.active_view_transition_selector_state();
        apply_cascade_incremental_context_impl(&mut doc.root, &doc.stylesheet, None,
            root_font_px, vw, vh, doc.focused_box, doc.keyboard_focus, hover_chain,
            doc.active_box, target_id, &doc.base_url, true, self.normalized.as_ref(),
            &view_transition_state);
    }
}

impl Drop for PreparedHoverMatch {
    fn drop(&mut self) {
        if self.normalized.is_some() {
            drop_normalized_match_tree(self.normalized.take(), true);
        }
    }
}

/// Returns whether hover requires style work; scoped fallbacks stay conservative.
#[cfg(test)]
pub(crate) fn mark_hover_match_changes(doc: &mut Document, old: &HashSet<u32>, new: &HashSet<u32>) -> bool {
    prepare_hover_match_changes(doc, old, new).changed()
}

fn borrowed_selector_supported(selector: &CssSelector) -> bool {
        selector.valid && selector.parts.iter().all(|part| match part {
            SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                | SelectorPart::Universal | SelectorPart::Attribute { .. } | SelectorPart::Nth { .. }
                | SelectorPart::Namespace(_) => true,
            SelectorPart::Combinator(combinator) => !matches!(combinator, Combinator::Column),
            SelectorPart::Not(inner) => borrowed_selector_supported(inner),
            SelectorPart::Is(branches) | SelectorPart::Where(branches) | SelectorPart::Has(branches)
                | SelectorPart::NthFiltered { selectors: branches, .. } =>
                !branches.is_empty() && branches.iter().all(borrowed_selector_supported),
            SelectorPart::PseudoClass(name) => borrowed_node_state_pseudo_supported(name)
                || matches!(name.as_str(), "hover" | "active" | "scope" | "empty"
                    | "first-child" | "last-child" | "only-child" | "first-of-type"
                    | "last-of-type" | "only-of-type" | "root" | "target" | "target-within"
                    | "read-only" | "read-write" | "valid" | "invalid" | "in-range" | "out-of-range")
                || name.starts_with("lang(") || name.starts_with("dir("),
            _ => false,
        })
}

fn borrowed_normal_probe_supported(root: &WebCore, sheet: &Stylesheet) -> bool {
    fn tree_supported(node: &WebCore) -> bool {
        node.shadow_root.is_none() && !crate::types::is_projected_slot_subtree(node)
            && node.children.iter().all(tree_supported)
    }
    !is_layout_fragment(root) && tree_supported(root) && sheet.rules.iter().all(|rule| {
        // The canonical normal matcher skips these rules before selector/scope reads.
        if !rule.container_condition.is_empty() { return true; }
        rule.scope_selector.is_none() && rule.scope_limit_selector.is_none()
            && rule.scopes.is_empty() && rule.nested_container_conditions.is_empty()
            && !rule.is_slotted && rule.slotted_slot_selector.is_none()
            && !rule.selectors.is_empty()
            && rule.selectors.iter().all(borrowed_selector_supported)
    })
}

fn borrowed_hover_probe_supported(root: &WebCore, sheet: &Stylesheet) -> bool {
    fn unprojected(node: &WebCore) -> bool {
        // Called only after shadow_state_requires_full_cascade. The outer
        // canonical matcher reads light children, not an unrelated shadow
        // root's children; projected rows still require the scoped path.
        !crate::types::is_projected_slot_subtree(node)
            && node.children.iter().all(unprojected)
    }
    sheet.rules.iter().all(|rule| {
        // match_rules_with_diagnostics_in_view skips this exact condition
        // before scope/selector matching. Keep the rule in the sheet for the
        // separate post-layout container cascade, including its original index.
        if !rule.container_condition.is_empty() { return true; }
        rule.scope_selector.is_none() && rule.scope_limit_selector.is_none()
        && rule.scopes.is_empty() && rule.container_condition.is_empty()
        && rule.nested_container_conditions.is_empty() && !rule.is_slotted
        && rule.slotted_slot_selector.is_none()
        && matches!(rule.pseudo_element, PseudoElement::None | PseudoElement::Before | PseudoElement::After)
        && !rule.selectors.is_empty() && rule.selectors.iter().all(borrowed_selector_supported)
    })
        && unprojected(root)
}

/// A missing indexed local candidate is a necessary-condition proof only.
/// Inspect every physical copy; a first-ID lookup cannot authenticate duplicates.
fn affected_hover_has_local_candidate(
    root: &WebCore, sheet: &Stylesheet, local_rules: &HashSet<usize>,
    affected: &HashSet<u32>,
) -> bool {
    const MAX_AFFECTED: usize = MAX_CASCADE_DEPTH * 2;
    if affected.contains(&0) || affected.len() > MAX_AFFECTED { return true; }
    let mut seen = [false; MAX_AFFECTED];
    let mut candidates = Vec::new();
    fn walk(
        node: &WebCore, depth: usize, sheet: &Stylesheet, local_rules: &HashSet<usize>,
        affected: &HashSet<u32>, seen: &mut [bool], candidates: &mut Vec<usize>,
    ) -> bool {
        if depth >= MAX_CASCADE_DEPTH { return true; }
        if affected.contains(&node.node_id) {
            if !node.is_element() || is_layout_fragment(node) || node.tag.starts_with("::") {
                return true;
            }
            let Some(index) = affected.iter().position(|id| *id == node.node_id)
                else { return true; };
            seen[index] = true;
            #[cfg(test)]
            EMPTY_HOVER_LOCAL_LOOKUPS.with(|count| count.set(count.get() + 1));
            sheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
                node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(),
                candidates);
            if candidates.iter().any(|index| local_rules.contains(index)) { return true; }
        }
        // Physical light and shadow copies may share an ID. Extra conservative
        // candidates are harmless; never stop after the first matching copy.
        if let Some(shadow) = &node.shadow_root {
            for child in &shadow.children {
                if walk(child, depth + 1, sheet, local_rules, affected, seen, candidates) { return true; }
            }
        }
        node.children.iter().any(|child|
            walk(child, depth + 1, sheet, local_rules, affected, seen, candidates))
    }
    walk(root, 0, sheet, local_rules, affected, &mut seen[..affected.len()], &mut candidates)
        || seen[..affected.len()].iter().any(|found| !found)
}

/// Own the immutable normalized view through the immediately following apply.
pub(crate) fn prepare_hover_match_changes(doc: &mut Document,
    old: &HashSet<u32>, new: &HashSet<u32>) -> PreparedHoverMatch {
    let mut preparation = PreparedHoverMatch { changed: false, normalized: None };
    // Coalesced enter/leave can return to the applied chain before the frame.
    // Independent DOM, stylesheet and native-state dirty flags still belong
    // to their own update paths; there is no hover delta to probe here.
    if old == new { return preparation; }
    if shadow_state_requires_full_cascade(&doc.root, &old.union(new).copied().collect()) {
        mark_hover_dirty(&mut doc.root, &doc.stylesheet, old, new,
            doc.stylesheet.has_hover_descendant_rules, &doc.hover_sensitive_nodes);
        preparation.changed = true;
        return preparation;
    }
    let sheet = {
        let _subset = crate::profile::span(crate::profile::Phase::CascadeProbeSubset);
        doc.stylesheet.cached_hover_state_subset()
    };
    let mut changed = HashSet::new();
    if !sheet.rules.is_empty() {
        let focus = build_hover_chain(&doc.root, doc.focused_box);
        let active = build_hover_chain(&doc.root, doc.active_box);
        // The borrowed view lives only through these two immutable samples.
        // Unproved contexts keep the owned normalized fallback for application.
        let classification = hover_probe_classification(&sheet);
        let local_rules = &classification.local;
        let affected_nodes = old.symmetric_difference(new).copied().collect();
        let ancestor_rules = &classification.ancestors;
        // Synthetic formatting wrappers collapse to ID zero in a chain, so
        // those paths keep normalization and its established depth guards.
        let local = (classification.context_free && local_rules.len() == sheet.rules.len()
            && !old.contains(&0) && !new.contains(&0)
            && old.len().max(new.len()) < MAX_CASCADE_DEPTH).then(|| {
            local_state_matches(doc, &sheet, &affected_nodes, old, &focus, &active)
                .zip(local_state_matches(doc, &sheet, &affected_nodes, new, &focus, &active))
        }).flatten();
        let borrow_normalized = local.is_none() && borrowed_hover_probe_supported(&doc.root, &sheet);
        let view = if borrow_normalized { super::matching::SelectorTreeView::NormalizedFormatting }
            else { super::matching::SelectorTreeView::Raw };
        let normalized = if local.is_some() || borrow_normalized { None } else {
            normalized_match_tree(&doc.root, &sheet, true)
        };
        let descendants = if ancestor_rules.is_empty() { HashSet::new() } else {
            let root = normalized.as_ref().unwrap_or(&doc.root);
            let anchors = bounded_hover_anchors_in_view(root, &sheet, ancestor_rules, &affected_nodes, view);
            if anchors.is_empty() { HashSet::new() }
            else if classification.forward_siblings {
                hover_forward_subjects_in_view(root, &anchors, view)
            } else {
                hover_descendant_subjects_in_view(root, &anchors, view)
            }
        };
        let subjects_filter = crate::css::cascade_parallel::ProbeSubjectFilter {
            local_rules, affected_nodes: &affected_nodes,
            ancestor_hover: Some((ancestor_rules, &descendants)),
            context_free: classification.context_free,
        };
        // Ancestor dependencies have no affected subjects. Local dependencies
        // can also be unchanged, but only if no physical affected copy has any
        // indexed local candidate. Keep unknown/uncovered cases canonical.
        let complete_coverage = local_rules.union(ancestor_rules).count() == sheet.rules.len();
        let empty_footprint = local.is_none() && !ancestor_rules.is_empty()
            && descendants.is_empty() && complete_coverage
            && !affected_hover_has_local_candidate(
                normalized.as_ref().unwrap_or(&doc.root), &sheet, local_rules, &affected_nodes);
        #[cfg(test)]
        let empty_footprint = empty_footprint
            && !EMPTY_HOVER_FORCE_CANONICAL.with(std::cell::Cell::get);
        if !empty_footprint {
            let (before, after) = if let Some(matches) = local { matches } else {
                let prepared = crate::css::cascade_parallel::prepare_cascade_probe_in_view(
                    normalized.as_ref().unwrap_or(&doc.root), &sheet,
                    doc.viewport_w, doc.viewport_h, None, true, Some(&subjects_filter), view)
                .with_view_transition_state(&doc.active_view_transition_selector_state());
                #[cfg(test)]
                HOVER_PROBE_TARGET_RESOLUTIONS.with(|count| count.set(count.get() + 1));
                let target_id = doc.fragment_target_id();
                let matches = |hover: &HashSet<u32>| {
                    #[cfg(test)]
                    EMPTY_HOVER_MATCH_INVOCATIONS.with(|count| count.set(count.get() + 1));
                    prepared.matches(
                    doc.focused_box, doc.keyboard_focus, hover, &focus, &active,
                    target_id, &doc.base_url)
                };
                (matches(old), matches(new))
            };
            changed = changed_match_subject_ids(&before, &after);
        }
        preparation.normalized = normalized;
    }
    // Inline hover-* declarations and host-authored variants are not indexed.
    preparation.changed = mark_hover_probe_subjects(doc, &changed,
        &old.symmetric_difference(new).copied().collect());
    preparation
}

// ─── Incremental Hover Cascade ──────────────────────────────────────────────

/// Mark nodes affected by a hover change by walking the tree.
/// Sets `cascade_dirty` on nodes whose hover state toggled (symmetric difference),
/// and `has_dirty_descendant` on their ancestors (the hover chain path).
pub fn mark_hover_dirty(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    old_chain: &std::collections::HashSet<u32>,
    new_chain: &std::collections::HashSet<u32>,
    has_hover_descendant_rules: bool,
    hover_sensitive: &std::collections::HashSet<u32>,
) {
    // Nodes whose hover state actually changed (in one chain but not both)
    let toggled: std::collections::HashSet<u32> =
        old_chain.symmetric_difference(new_chain).copied().collect();
    // All nodes on the path (for has_dirty_descendant traversal)
    let path: std::collections::HashSet<u32> = old_chain.union(new_chain).copied().collect();

    // Legacy callers mark before the context-aware apply pass. Normalize only
    // their ancestor paths first, so synthetic table/block fragments cannot
    // make a real DOM child-combinator anchor appear unmatched.
    fn prepare_path(node: &mut WebCore, path: &HashSet<u32>) -> bool {
        let mut descendants = false;
        for child in &mut node.children { descendants |= prepare_path(child, path); }
        node.has_dirty_descendant |= descendants;
        descendants || (node.node_id != 0 && path.contains(&node.node_id))
    }
    prepare_path(root, &path);
    normalize_dirty_ancestors(root);

    fn walk(
        node: &mut crate::types::WebCore,
        stylesheet: &Stylesheet,
        toggled: &std::collections::HashSet<u32>,
        path: &std::collections::HashSet<u32>,
        has_hover_desc: bool,
        sensitive: &std::collections::HashSet<u32>,
        ancestors: &mut Vec<AncestorInfo>,
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
    ) -> bool {
        let mut any_dirty = false;
        // Only mark cascade_dirty if this node is hover-sensitive — it has
        // hover rules of its own.
        //
        // ⛔ …unless the sheet has hover rules whose SUBJECT is a descendant.
        // `li:hover div` gives the `<li>` no hover style at all, so it is not
        // in the sensitive set, so its toggle was skipped and the panel inside
        // it never re-cascaded. The set is an optimisation; it cannot be
        // trusted once a hover somewhere can restyle a subtree.
        let descendant_hover_anchor = has_hover_desc
            && toggled.contains(&node.node_id)
            && hover_descendant_anchor_matches(
                node,
                stylesheet,
                ancestors,
                child_index,
                sibling_count,
                type_child_index,
                type_sibling_count,
                false,
                false,
            );
        let considered = descendant_hover_anchor
            || sensitive.contains(&node.node_id)
            || (sensitive.is_empty()
                && toggled.contains(&node.node_id)
                && hover_descendant_anchor_matches(
                    node, stylesheet, ancestors, child_index, sibling_count,
                    type_child_index, type_sibling_count, true, false,
                ));
        if toggled.contains(&node.node_id) && considered {
            node.cascade_dirty = true;
            // ⛔ Geometry too, not only style. A hover rule routinely changes
            // the BOX — `max-height` on a dropdown panel is how nearly every
            // menu opens — and the incremental path never marked layout dirty,
            // so the new style was computed and the old geometry kept. A menu
            // that toggles `display` appeared to work because that rebuilds the
            // box anyway; one that animates `max-height` stayed shut.
            node.layout.layout_dirty = true;
            any_dirty = true;
            if descendant_hover_anchor {
                mark_children_cascade_dirty(node);
            }
        }
        if path.contains(&node.node_id) {
            node.has_dirty_descendant = true;
            any_dirty = true;
        }
        let anc = AncestorInfo { shadow_host: false, focus_host: false,
            tag: node.tag.clone(),
            namespaces: node.namespaces.clone(),
            attributes: std::sync::Arc::new(node.attributes.clone()),
            auto_direction: super::matching::auto_direction(node),
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            node_id: node.node_id,
            siblings: Default::default(),
            prev_siblings: std::sync::Arc::new(Vec::new()),
        };
        ancestors.push(anc);

        let child_count = node.children.len();
        let type_positions = super::matching::expanded_name_positions(node.children.iter());
        for i in 0..child_count {
            let child = &node.children[i];
            let (t_idx, t_count) = type_positions[i];
            if !path.contains(&child.node_id) {
                continue;
            }
            if toggled.contains(&child.node_id)
                && hover_descendant_anchor_matches(
                    child, stylesheet, ancestors, i, child_count, t_idx, t_count,
                    true, true,
                )
            {
                // Re-enter the shared cascade at the sibling container: the
                // incremental leaf walk has no previous/next sibling context.
                node.cascade_dirty = true;
                node.layout.layout_dirty = true;
                any_dirty = true;
            }
            let child = &mut node.children[i];
            if walk(
                child,
                stylesheet,
                toggled,
                path,
                has_hover_desc,
                sensitive,
                ancestors,
                i,
                child_count,
                t_idx,
                t_count,
            ) {
                node.has_dirty_descendant = true;
                any_dirty = true;
            }
        }
        ancestors.pop();
        any_dirty
    }

    let mut ancestors = Vec::new();
    walk(
        root,
        stylesheet,
        &toggled,
        &path,
        has_hover_descendant_rules,
        hover_sensitive,
        &mut ancestors,
        0,
        1,
        0,
        1,
    );
    propagate_layout_along_dirty_path(root);
}

/// Lays `has_dirty_layout_descendant` to every node an incremental cascade
/// walk marked `layout_dirty`. Visits only the style-dirty path
/// (`has_dirty_descendant`) and its children, not the whole tree.
fn propagate_layout_along_dirty_path(node: &mut WebCore) -> bool {
    let mut below = false;
    for child in &mut node.children {
        if child.has_dirty_descendant { propagate_layout_along_dirty_path(child); }
        below |= child.layout.layout_dirty || child.has_dirty_layout_descendant;
    }
    if below { node.has_dirty_layout_descendant = true; }
    node.layout.layout_dirty || node.has_dirty_layout_descendant
}

pub fn hover_change_requires_style(
    root: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    old_hovered: u32,
    new_hovered: u32,
    hover_sensitive: &std::collections::HashSet<u32>,
) -> bool {
    let _profile = crate::profile::span(crate::profile::Phase::InputHoverStyle);
    if old_hovered == new_hovered {
        return false;
    }

    let old_chain = build_hover_chain(root, old_hovered);
    let new_chain = build_hover_chain(root, new_hovered);
    let toggled: std::collections::HashSet<u32> = old_chain
        .symmetric_difference(&new_chain)
        .copied()
        .collect();
    if toggled.is_empty() {
        return false;
    }

    if toggled.iter().any(|id| hover_sensitive.contains(id)) {
        return true;
    }

    // Relational selectors need sibling/descendant context unavailable in the
    // ancestor-prefix probe below. Keep their conservative invalidation.
    fn needs_relational_context(parts: &[SelectorPart]) -> bool {
        fn nested_needs_context(selector: &CssSelector) -> bool {
            (selector.has_hover && selector.parts.iter()
                .any(|part| matches!(part, SelectorPart::Combinator(_))))
                || needs_relational_context(&selector.parts)
        }
        parts.iter().any(|part| match part {
            SelectorPart::Has(_) => true,
            SelectorPart::Combinator(Combinator::AdjacentSibling
                | Combinator::GeneralSibling | Combinator::Column) => true,
            SelectorPart::Not(selector) => nested_needs_context(selector),
            SelectorPart::Is(selectors) | SelectorPart::Where(selectors)
                | SelectorPart::NthFiltered { selectors, .. } => selectors
                .iter().any(nested_needs_context),
            _ => false,
        })
    }
    if stylesheet.rules.iter().any(|rule| rule.is_hover && rule.selectors.iter()
        .any(|selector| needs_relational_context(&selector.parts))) {
        return true;
    }

    if !stylesheet.rules.iter().any(|rule| rule.is_hover) {
        return false;
    }

    fn walk(
        node: &crate::types::WebCore,
        stylesheet: &Stylesheet,
        toggled: &std::collections::HashSet<u32>,
        path: &std::collections::HashSet<u32>,
        ancestors: &mut Vec<AncestorInfo>,
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
    ) -> bool {
        if toggled.contains(&node.node_id)
            && hover_descendant_anchor_matches(
                node,
                stylesheet,
                ancestors,
                child_index,
                sibling_count,
                type_child_index,
                type_sibling_count,
                true,
                false,
            )
        {
            return true;
        }

        let anc = AncestorInfo { shadow_host: false, focus_host: false,
            tag: node.tag.clone(),
            namespaces: node.namespaces.clone(),
            attributes: std::sync::Arc::new(node.attributes.clone()),
            auto_direction: super::matching::auto_direction(node),
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            node_id: node.node_id,
            siblings: Default::default(),
            prev_siblings: std::sync::Arc::new(Vec::new()),
        };
        ancestors.push(anc);

        let child_count = node.children.len();
        let type_positions = super::matching::expanded_name_positions(node.children.iter());
        for i in 0..child_count {
            let child = &node.children[i];
            let (index, count) = type_positions[i];
            if !path.contains(&child.node_id) {
                continue;
            }
            if walk(
                child,
                stylesheet,
                toggled,
                path,
                ancestors,
                i,
                child_count,
                index,
                count,
            ) {
                ancestors.pop();
                return true;
            }
        }

        ancestors.pop();
        false
    }

    let mut ancestors = Vec::new();
    let path = old_chain.union(&new_chain).copied().collect();
    walk(root, stylesheet, &toggled, &path, &mut ancestors, 0, 1, 0, 1)
}

fn hover_descendant_anchor_matches(
    node: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    include_subject: bool,
    sibling_scope: bool,
) -> bool {
    let empty_hover = std::collections::HashSet::new();
    let empty_focus = std::collections::HashSet::new();
    let ctx = MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index,
        type_sibling_count,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain: &empty_hover,
        focus_within_chain: &empty_focus,
        active_chain: &empty_focus,
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url: "",
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };

    for rule in &stylesheet.rules {
        if !rule.is_hover || (!include_subject && !matches!(rule.pseudo_element, PseudoElement::None)) {
            continue;
        }
        for sel in &rule.selectors {
            if sibling_scope && !selector_has_hover_sibling_combinator(&sel.parts) {
                continue;
            }
            // Match each state-bearing compound, not the parent of the final
            // subject: an earlier ancestor can restyle several sibling branches.
            let mut start = 0;
            for end in 0..=sel.parts.len() {
                if end < sel.parts.len() && !matches!(sel.parts[end], SelectorPart::Combinator(_)) {
                    continue;
                }
                if selector_parts_have_state(&sel.parts[start..end], "hover")
                    && (include_subject || end < sel.parts.len() || sel.has_negated_hover)
                {
                    // The sibling invalidation probe lacks sibling context.
                    // Match the anchor compound conservatively, then let the
                    // common cascade check the complete selector with context.
                    let anchor_start = if sibling_scope { start } else { 0 };
                    let stripped = strip_state_pseudos_from_parts(&sel.parts[anchor_start..end]);
                    if stripped.is_empty()
                        || matches_selector_with_ancestors(
                            &stripped,
                            &node.tag,
                            &node.attributes,
                            child_index,
                            sibling_count,
                            ancestors,
                            &ctx,
                        )
                    {
                        return true;
                    }
                }
                start = end + 1;
            }
        }
    }
    false
}

fn selector_has_hover_sibling_combinator(parts: &[SelectorPart]) -> bool {
    parts.iter().any(|part| match part {
        SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling) => true,
        SelectorPart::Not(inner) => selector_has_hover_sibling_combinator(&inner.parts),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) | SelectorPart::NthFiltered { selectors: list, .. } => {
            list.iter().any(|inner| selector_has_hover_sibling_combinator(&inner.parts))
        }
        _ => false,
    })
}

fn mark_children_cascade_dirty(node: &mut crate::types::WebCore) {
    for child in &mut node.children {
        child.cascade_dirty = true;
        child.layout.layout_dirty = true;
        mark_children_cascade_dirty(child);
    }
}

/// Clear cascade_dirty and has_dirty_descendant flags after incremental cascade.
/// Clear cascade_dirty flags after cascade. Preserves has_dirty_descendant
/// for the layout pass (propagate_dirty uses it to skip clean subtrees).
pub fn clear_cascade_dirty(node: &mut crate::types::WebCore) {
    if !node.cascade_dirty && !node.has_dirty_descendant {
        return;
    }
    node.cascade_dirty = false;
    // Note: has_dirty_descendant is intentionally NOT cleared here — layout needs it.
    // It gets cleared after layout in clear_layout_dirty().
    for child in &mut node.children {
        clear_cascade_dirty(child);
    }
}

/// Clear has_dirty_descendant flags after layout completes.
pub fn clear_descendant_dirty(node: &mut crate::types::WebCore) {
    if !node.has_dirty_descendant {
        return;
    }
    node.has_dirty_descendant = false;
    for child in &mut node.children {
        clear_descendant_dirty(child);
    }
}

/// Incremental hover cascade: single tree walk that skips clean subtrees.
/// Only re-cascades nodes with `cascade_dirty` flag set. Nodes with only
/// `has_dirty_descendant` are traversed but not re-cascaded.
/// Call `mark_hover_dirty()` before and `clear_cascade_dirty()` after.
pub fn apply_cascade_incremental(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
) {
    apply_cascade_incremental_with_active(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        0,
    );
}

pub fn apply_cascade_incremental_with_active(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    active_box: u32,
) {
    apply_cascade_incremental_context_impl(root, stylesheet, parent_style, root_font_px,
        vw, vh, focused_box, keyboard_focus, hover_chain, active_box, 0, "", false, None, &INACTIVE_SELECTOR_STATE);
}

thread_local! {
    static VARIABLE_REFRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static VIEWPORT_REFRESH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The incremental cascade after `mark_media_flip_subjects` reported flipped
/// custom properties: unmarked elements below a restyled one only take the
/// new variables (see `ShareCache::variable_refresh`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_cascade_incremental_with_variable_refresh(
    root: &mut crate::types::WebCore, stylesheet: &Stylesheet, parent_style: Option<&ComputedStyle>,
    root_font_px: f32, vw: f32, vh: f32, focused_box: u32, keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>, active_box: u32, target_id: u32, document_url: &str,
    view_transition_state: &ViewTransitionSelectorState,
) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { VARIABLE_REFRESH.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(VARIABLE_REFRESH.with(|flag| flag.replace(true)));
    apply_cascade_incremental_context_impl(root, stylesheet, parent_style, root_font_px,
        vw, vh, focused_box, keyboard_focus, hover_chain, active_box, target_id, document_url, true, None, view_transition_state);
}

/// The incremental cascade after `mark_viewport_style_subjects`: unmarked
/// elements below a restyled subject restyle only when it passes them
/// different values.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_cascade_incremental_with_viewport_refresh(
    root: &mut crate::types::WebCore, stylesheet: &Stylesheet, parent_style: Option<&ComputedStyle>,
    root_font_px: f32, vw: f32, vh: f32, focused_box: u32, keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>, active_box: u32, target_id: u32, document_url: &str,
    view_transition_state: &ViewTransitionSelectorState,
) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { VIEWPORT_REFRESH.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(VIEWPORT_REFRESH.with(|flag| flag.replace(true)));
    apply_cascade_incremental_context_impl(root, stylesheet, parent_style, root_font_px,
        vw, vh, focused_box, keyboard_focus, hover_chain, active_box, target_id, document_url, true, None, view_transition_state);
}

pub(crate) fn apply_cascade_incremental_with_context(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    active_box: u32,
    target_id: u32,
    document_url: &str,
    view_transition_state: &ViewTransitionSelectorState,
) {
    apply_cascade_incremental_context_impl(root, stylesheet, parent_style, root_font_px,
        vw, vh, focused_box, keyboard_focus, hover_chain, active_box, target_id, document_url, true, None, view_transition_state);
}

fn apply_cascade_incremental_context_impl(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    active_box: u32,
    target_id: u32,
    document_url: &str,
    complete_context: bool,
    normalized_match_root: Option<&WebCore>,
    view_transition_state: &ViewTransitionSelectorState,
) {
    if !has_incremental_match_nodes(root) { return; }
    let mut retained_fragments = retain_dirty_inline_fragments(root);
    normalize_dirty_ancestors(root);
    let mut ancestors: Vec<AncestorInfo> = Vec::new();
    let mut candidates_buf: Vec<usize> = Vec::new();
    let mut counters = crate::css::cascade::CounterState::default();
    let focus_within_chain = build_hover_chain(root, focused_box);
    let active_chain = build_hover_chain(root, active_box);
    // Reuse the normal matching pass's real sibling/ancestor DOM contexts.
    // A dirty subtree entered directly has no preceding sibling references.
    let mut precomputed = if complete_context || stylesheet.has_ancestor_has_rules || stylesheet.has_sibling_sensitive_rules {
        let match_nodes = incremental_match_node_ids(root);
        // Conservative hover invalidation may mark only the ancestor path.
        // No node will be recascaded, so avoid flattening solely for matching.
        // The normal walk and document counter/content resolution still run.
        if match_nodes.is_empty() {
            None
        } else {
            Some(if let Some(matching_root) = normalized_match_root {
                crate::css::cascade_parallel::prepare_cascade_match(
                    matching_root, stylesheet, vw, vh, Some(&match_nodes), false)
                    .with_view_transition_state(view_transition_state)
                    .matches(focused_box, keyboard_focus, hover_chain, &focus_within_chain,
                        &active_chain, target_id, document_url)
            } else { match_normalized_tree_with_view_transition(
                root,
                stylesheet,
                vw,
                vh,
                focused_box,
                keyboard_focus,
                hover_chain,
                &focus_within_chain,
                &active_chain,
                target_id,
                document_url,
                Some(&match_nodes),
                false,
                view_transition_state,
            ) })
        }
    } else {
        None
    };
    let apply_started = crate::profile::is_enabled().then(std::time::Instant::now);
    apply_cascade_incremental_walk(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        &mut ancestors,
        0,
        1,
        0,
        1,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        target_id,
        document_url,
        &stylesheet.variables,
        &mut candidates_buf,
        &mut counters,
        hover_chain,
        &focus_within_chain,
        &active_chain,
        precomputed.as_mut(),
        // One cache for the pass, as in a full cascade: separately restyled
        // subtrees share rule plans, parsed inline declarations and styles.
        &mut {
            let mut cache = crate::css::cascade::ShareCache::new();
            cache.view_transition_state = view_transition_state.clone();
            cache.viewport_refresh = VIEWPORT_REFRESH.with(std::cell::Cell::get);
            cache.variable_refresh = cache.viewport_refresh || VARIABLE_REFRESH.with(std::cell::Cell::get);
            cache
        },
        None,
    );
    if let Some(started) = apply_started {
        crate::profile::record(crate::profile::Phase::CascadeApply, started.elapsed());
    }
    crate::css::cascade::resolve_document_generated_content(root, stylesheet);
    restore_inline_fragments(root, &mut retained_fragments);
}

fn has_incremental_match_nodes(root: &WebCore) -> bool {
    if root.cascade_dirty { return true; }
    if !root.has_dirty_descendant { return false; }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.cascade_dirty { return true; }
        if node.has_dirty_descendant {
            pending.extend(node.children.iter()
                .filter(|child| child.cascade_dirty || child.has_dirty_descendant));
        }
    }
    false
}

fn incremental_match_node_ids(root: &crate::types::WebCore) -> HashSet<u32> {
    let mut ids = HashSet::new();
    let mut pending = vec![(root, false)];
    while let Some((node, recascading)) = pending.pop() {
        let recascading = recascading || node.cascade_dirty;
        if recascading {
            ids.insert(node.node_id);
        }
        if recascading || node.has_dirty_descendant {
            for child in &node.children {
                if recascading || child.cascade_dirty || child.has_dirty_descendant {
                    pending.push((child, recascading));
                }
            }
        }
    }
    ids
}

#[cfg(test)]
mod empty_hover_match_tests {
    use super::*;

    fn empty_footprint_mode<R>(canonical: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) {
            EMPTY_HOVER_FORCE_CANONICAL.with(|flag| flag.set(self.0));
        } }
        let _restore = Restore(EMPTY_HOVER_FORCE_CANONICAL.with(|flag| flag.replace(canonical)));
        run()
    }

    fn empty_footprint_fixture(rows: usize, extra_css: &str) -> Document {
        empty_footprint_fixture_with_controls(rows, extra_css, false)
    }

    fn empty_footprint_fixture_with_controls(rows: usize, extra_css: &str, ua_buttons: bool) -> Document {
        let cards = (0..rows).map(|index| format!("<article class=plain id=card-{index}><span>Neutral card</span></article>"))
            .collect::<String>();
        let tag = if ua_buttons { "button" } else { "div" };
        let mut doc = crate::parse_html(&format!("<style>body{{margin:0}}main{{width:240px}}#plain-a,#plain-b{{display:block;width:100px;height:24px}}.switch{{display:block;width:20px;height:20px}}.label{{display:block;height:24px}}.caption{{color:black}}.switch:hover~.label .caption{{color:red}}{extra_css}</style><main id=owner><{tag} id=plain-a class=plain>A</{tag}><{tag} id=plain-b class=plain>B</{tag}><input id=switch class=switch type=checkbox checked><label class=label><span id=caption class=caption>Caption</span></label><section>{cards}</section></main>"));
        doc.viewport_w = 320.0; doc.viewport_h = 180.0;
        clear_probe_dirty_state(&mut doc.root);
        doc.style_dirty = false;
        doc.rebuild_node_index();
        doc
    }

    fn empty_footprint_work() -> [usize; 2] {
        [crate::css::cascade_parallel::PROBE_PLANNER_CANDIDATE_LOOKUPS.with(std::cell::Cell::get),
            EMPTY_HOVER_MATCH_INVOCATIONS.with(std::cell::Cell::get)]
    }

    fn reset_empty_footprint_work() {
        crate::css::cascade_parallel::PROBE_PLANNER_CANDIDATE_LOOKUPS.with(|count| count.set(0));
        EMPTY_HOVER_MATCH_INVOCATIONS.with(|count| count.set(0));
        EMPTY_HOVER_LOCAL_LOOKUPS.with(|count| count.set(0));
        HOVER_PROBE_TARGET_RESOLUTIONS.with(|count| count.set(0));
    }

    #[test]
    fn hover_nonempty_probe_resolves_fragment_once_for_both_samples() {
        let mut doc = empty_footprint_fixture_with_controls(32, "", true);
        let old = build_hover_chain(&doc.root, doc.get_element_by_id("plain-a").unwrap());
        let new = build_hover_chain(&doc.root, doc.get_element_by_id("plain-b").unwrap());
        reset_empty_footprint_work();
        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
        assert!(prepared.changed());
        assert_eq!(EMPTY_HOVER_MATCH_INVOCATIONS.with(std::cell::Cell::get), 2);
        assert_eq!(HOVER_PROBE_TARGET_RESOLUTIONS.with(std::cell::Cell::get), 1);
    }

    #[test]
    fn hover_empty_footprint_zero_planner_lookups_and_exact_dirty_ids() {
        let mut base = empty_footprint_fixture(10000, "");
        let owner = base.get_element_by_id("owner").unwrap();
        let parent = base.find_webcore_mut(owner).unwrap();
        let index = parent.children.iter().position(|child| child.tag == "section").unwrap();
        let child = parent.children.remove(index);
        let mut wrapper = WebCore::new("anonymous-block"); wrapper.node_id = 0;
        wrapper.children.push(child); parent.children.insert(index, wrapper);
        base.rebuild_node_index();
        let subset = base.stylesheet.cached_hover_state_subset();
        let classification = hover_probe_classification(&subset);
        assert!(!classification.local.is_empty(), "retain real UA local hover rules");
        assert!(subset.rules.iter().any(|rule| rule.selectors.iter().any(|selector|
            selector.has_hover && selector.parts.iter().any(|part|
                matches!(part, SelectorPart::Tag(tag) if tag == "button")))));
        assert_eq!(classification.local.union(&classification.ancestors).count(), subset.rules.len());
        let old = build_hover_chain(&base.root, base.get_element_by_id("plain-a").unwrap());
        let new = build_hover_chain(&base.root, base.get_element_by_id("plain-b").unwrap());
        assert_ne!(old, new);
        let run = |canonical| empty_footprint_mode(canonical, || {
            let mut doc = base.clone(); doc.rebuild_node_index();
            reset_empty_footprint_work();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            let result = (prepared.changed(), probe_dirty_state(&doc.root), empty_footprint_work(),
                EMPTY_HOVER_LOCAL_LOOKUPS.with(std::cell::Cell::get));
            drop(prepared); result
        });
        let old = run(true); let actual = run(false);
        assert_eq!((actual.0, &actual.1), (old.0, &old.1));
        assert!(!actual.0);
        assert!(old.2[0] >= 10000, "old planner must actually traverse unrelated cards");
        assert_eq!(old.2[1], 2);
        assert_eq!(actual.2, [0, 0]);
        assert_eq!(actual.3, 2, "authenticate both affected physical article nodes");
    }

    #[test]
    fn hover_empty_footprint_mixed_unsupported_and_real_anchor_keep_canonical_probes() {
        for extra in [".plain:hover{color:blue}", "main:has(.plain:hover) .caption{color:green}",
            "@scope(main){.plain:hover{color:purple}}"] {
            let base = empty_footprint_fixture(16, extra);
            let old = build_hover_chain(&base.root, base.get_element_by_id("plain-a").unwrap());
            let new = build_hover_chain(&base.root, base.get_element_by_id("plain-b").unwrap());
            let run = |canonical| empty_footprint_mode(canonical, || {
                let mut doc = base.clone(); doc.rebuild_node_index(); reset_empty_footprint_work();
                let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
                let changed = prepared.changed(); let dirty = probe_dirty_state(&doc.root);
                let work = empty_footprint_work();
                prepared.apply(&mut doc, 16.0, 320.0, 180.0, &new);
                (doc, changed, dirty, work)
            });
            let (actual, changed, dirty, work) = run(false);
            let (expected, old_changed, old_dirty, old_work) = run(true);
            assert_eq!((changed, dirty), (old_changed, old_dirty));
            assert_eq!(work, old_work); assert!(work[0] > 0); assert_eq!(work[1], 2);
            empty_footprint_exact_tree(&actual.root, &expected.root);
        }
        let mut doc = empty_footprint_fixture(16, "");
        let old = build_hover_chain(&doc.root, doc.get_element_by_id("plain-a").unwrap());
        let new = build_hover_chain(&doc.root, doc.get_element_by_id("switch").unwrap());
        reset_empty_footprint_work();
        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
        assert!(prepared.changed()); assert_eq!(empty_footprint_work()[1], 2);
    }

    #[test]
    fn hover_empty_footprint_preserves_inline_and_host_hover_variants() {
        for host in [false, true] {
            let mut base = empty_footprint_fixture(16, "");
            let target = base.get_element_by_id("plain-b").unwrap();
            if host {
                let mut variant = Box::new(ComputedStyle::default()); variant.text.color = Color::rgb(0, 0, 255);
                std::sync::Arc::make_mut(&mut base.find_webcore_mut(target).unwrap().style).hover_style = Some(variant);
            } else {
                base.find_webcore_mut(target).unwrap().attributes.insert("style", "hover-color:blue");
            }
            let old = build_hover_chain(&base.root, base.get_element_by_id("plain-a").unwrap());
            let new = build_hover_chain(&base.root, target);
            let run = |canonical| empty_footprint_mode(canonical, || {
                let mut doc = base.clone(); doc.rebuild_node_index(); reset_empty_footprint_work();
                let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
                let changed = prepared.changed(); let dirty = probe_dirty_state(&doc.root);
                let work = empty_footprint_work();
                assert!(doc.find_webcore(target).unwrap().cascade_dirty);
                prepared.apply(&mut doc, 16.0, 320.0, 180.0, &new);
                (doc, changed, dirty, work)
            });
            let (actual, changed, dirty, work) = run(false);
            let (expected, old_changed, old_dirty, _) = run(true);
            assert!(changed); assert_eq!((changed, dirty), (old_changed, old_dirty));
            assert_eq!(work, [0, 0]);
            empty_footprint_exact_tree(&actual.root, &expected.root);
        }
    }

    #[test]
    fn hover_empty_footprint_real_ua_buttons_keep_canonical_probes() {
        let base = empty_footprint_fixture_with_controls(16, "", true);
        let a = base.get_element_by_id("plain-a").unwrap();
        let b = base.get_element_by_id("plain-b").unwrap();
        let subset = base.stylesheet.cached_hover_state_subset();
        assert!(!hover_probe_classification(&subset).local.is_empty());
        let old = build_hover_chain(&base.root, a);
        let new = build_hover_chain(&base.root, b);
        let run = |canonical| empty_footprint_mode(canonical, || {
            let mut doc = base.clone(); doc.rebuild_node_index();
            reset_empty_footprint_work();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            let changed = prepared.changed();
            let dirty = probe_dirty_state(&doc.root);
            let work = empty_footprint_work();
            assert!(doc.find_webcore(a).unwrap().cascade_dirty);
            assert!(doc.find_webcore(b).unwrap().cascade_dirty);
            prepared.apply(&mut doc, ComputedStyle::INITIAL_FONT_SIZE_PX, 320.0, 180.0, &new);
            (doc, changed, dirty, work)
        });
        let (actual, changed, dirty, work) = run(false);
        let (expected, old_changed, old_dirty, old_work) = run(true);
        assert!(changed);
        assert_eq!((changed, dirty), (old_changed, old_dirty));
        assert_eq!(work, old_work);
        assert!(work[0] > 0);
        assert_eq!(work[1], 2);
        empty_footprint_exact_tree(&actual.root, &expected.root);
    }

    fn empty_footprint_exact_tree(a: &WebCore, b: &WebCore) {
        assert_eq!((&a.tag, &a.text, &a.attributes), (&b.tag, &b.text, &b.attributes));
        assert_eq!(a.style.as_ref(), b.style.as_ref(), "node={} tag={}", a.node_id, a.tag);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { empty_footprint_exact_tree(a, b); }
    }

    #[test]
    fn hover_empty_footprint_mutation_enter_leave_exact_geometry_and_pixels() {
        for scale in [1.0, 2.0] {
            let base = empty_footprint_fixture(16, "");
            let mut actual = base.clone(); let mut expected = base.clone();
            let mut a_renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            let mut b_renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            a_renderer.use_tiles = false; b_renderer.use_tiles = false;
            let render = |doc: &mut Document, renderer: &mut crate::Renderer| {
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 180.0; engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout_no_cascade(doc, 320.0); drop(engine);
                renderer.invalidate_display_list();
                let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                renderer.render(doc, &mut pixels, scale); pixels.data().to_vec()
            };
            let mut previous = 0;
            for (turn, target) in [Some("plain-a"), Some("plain-b"), Some("switch"), Some("plain-b"), None].into_iter().enumerate() {
                clear_probe_dirty_state(&mut actual.root); clear_probe_dirty_state(&mut expected.root);
                let id = target.map_or(0, |name| actual.get_element_by_id(name).unwrap());
                if turn == 3 {
                    // DOM/class mutation requires its independent canonical
                    // cascade; do not mis-model it as a hover-only invalidation.
                    for doc in [&mut actual, &mut expected] {
                        let switch = doc.get_element_by_id("switch").unwrap();
                        doc.find_webcore_mut(switch).unwrap().checkedness = false;
                        doc.find_webcore_mut(switch).unwrap().attributes.insert("class", "other");
                        let hover = build_hover_chain(&doc.root, previous);
                        crate::layout::block::unwrap_all_anonymous_blocks(&mut doc.root);
                        let sheet = doc.stylesheet.clone(); let none = HashSet::new();
                        crate::css::cascade_parallel::apply_cascade_parallel_with_active(&mut doc.root, &sheet,
                            None, 16.0, 320.0, 180.0, 0, false, &hover, &none, &none, 0, &doc.base_url);
                        assert!(doc.find_webcore(switch).unwrap().layout.layout_dirty,
                            "display mutation must retain independent geometry invalidation");
                    }
                }
                actual.rebuild_node_index(); expected.rebuild_node_index();
                let old = build_hover_chain(&actual.root, previous); let new = build_hover_chain(&actual.root, id);
                let prepared = prepare_hover_match_changes(&mut actual, &old, &new);
                let changed = prepared.changed(); let dirty = probe_dirty_state(&actual.root);
                let oracle = empty_footprint_mode(true, || prepare_hover_match_changes(&mut expected, &old, &new));
                assert_eq!(changed, oracle.changed()); assert_eq!(dirty, probe_dirty_state(&expected.root));
                prepared.apply(&mut actual, 16.0, 320.0, 180.0, &new);
                oracle.apply(&mut expected, 16.0, 320.0, 180.0, &new);
                actual.hovered_box = id; expected.hovered_box = id;
                // Canonical full cascade is independent of the dirty/probe route.
                let mut full = empty_footprint_fixture(16, "");
                if turn >= 3 {
                    let switch = full.get_element_by_id("switch").unwrap();
                    full.find_webcore_mut(switch).unwrap().checkedness = false;
                    full.find_webcore_mut(switch).unwrap().attributes.insert("class", "other");
                }
                full.hovered_box = id;
                let sheet = full.stylesheet.clone(); let none = HashSet::new();
                crate::css::cascade_parallel::apply_cascade_parallel_with_active(&mut full.root, &sheet,
                    None, 16.0, 320.0, 180.0, 0, false, &new, &none, &none, 0, &full.base_url);
                crate::css::cascade::mark_layout_subtree_dirty(&mut full.root);
                let a_pixels = render(&mut actual, &mut a_renderer);
                let b_pixels = render(&mut expected, &mut b_renderer);
                empty_footprint_exact_tree(&actual.root, &expected.root);
                let mut a_geometry = Vec::new(); let mut b_geometry = Vec::new();
                Document::walk_all(&actual.root, &mut |n| a_geometry.push((n.layout.content_rect, n.layout.border_rect, n.layout.baseline)));
                Document::walk_all(&expected.root, &mut |n| b_geometry.push((n.layout.content_rect, n.layout.border_rect, n.layout.baseline)));
                assert_eq!(a_geometry, b_geometry); assert_eq!(a_pixels, b_pixels, "turn={turn} scale={scale}");
                let mut full_renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                full_renderer.use_tiles = false;
                let full_pixels = render(&mut full, &mut full_renderer);
                empty_footprint_exact_tree(&actual.root, &full.root);
                assert_eq!(a_pixels, full_pixels, "cold canonical turn={turn} scale={scale}");
                previous = id;
            }
        }
    }

    #[test]
    fn hover_empty_footprint_real_local_ua_duplicate_and_unknown_targets_cannot_skip() {
        // A real UA button candidate must retain both canonical probes.
        let mut button = empty_footprint_fixture(8, "");
        let b = button.get_element_by_id("plain-b").unwrap();
        button.find_webcore_mut(b).unwrap().tag = "button".into();
        let old = build_hover_chain(&button.root, button.get_element_by_id("plain-a").unwrap());
        let new = build_hover_chain(&button.root, b);
        let sheet = button.stylesheet.clone(); let none = HashSet::new();
        crate::css::cascade_parallel::apply_cascade_parallel_with_active(&mut button.root, &sheet,
            None, 16.0, 320.0, 180.0, 0, false, &old, &none, &none, 0, &button.base_url);
        clear_probe_dirty_state(&mut button.root); button.rebuild_node_index();
        reset_empty_footprint_work();
        let prepared = prepare_hover_match_changes(&mut button, &old, &new);
        assert_eq!(empty_footprint_work()[1], 2);
        assert!(empty_footprint_work()[0] > 0);
        assert!(prepared.changed(), "real button hover must still invalidate");
        drop(prepared);

        // The first physical copy is a plain article. A later alias with the
        // same ID has a local candidate; get_node(id) alone cannot prove absence.
        let mut duplicate = empty_footprint_fixture(8, ".special:hover{color:blue}");
        let b = duplicate.get_element_by_id("plain-b").unwrap();
        let mut alias = duplicate.find_webcore(b).unwrap().clone();
        alias.attributes.insert("class", "special");
        duplicate.root.children.push(alias); duplicate.rebuild_node_index();
        assert_eq!(duplicate.find_webcore(b).unwrap().attributes.get("class").map(String::as_str), Some("plain"),
            "first-copy lookup must not expose the later local-candidate alias");
        let mut copies = 0;
        Document::walk_all(&duplicate.root, &mut |node| copies += usize::from(node.node_id == b));
        assert_eq!(copies, 2);
        let old = build_hover_chain(&duplicate.root, duplicate.get_element_by_id("plain-a").unwrap());
        let new = build_hover_chain(&duplicate.root, b);
        let run = |canonical| empty_footprint_mode(canonical, || {
            let mut doc = duplicate.clone(); doc.rebuild_node_index(); reset_empty_footprint_work();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            let result = (prepared.changed(), probe_dirty_state(&doc.root), empty_footprint_work());
            drop(prepared); result
        });
        let actual = run(false); let expected = run(true);
        assert_eq!(actual, expected); assert_eq!(actual.2[1], 2);
        assert!(actual.2[0] > 0);

        for kind in 0..3 {
            let mut doc = empty_footprint_fixture(8, "");
            let unknown = match kind {
                0 => 0,
                1 => u32::MAX,
                _ => {
                    let mut generated = WebCore::new("::before");
                    generated.node_id = crate::dom::arena::next_shadow_node_id();
                    let id = generated.node_id; doc.root.children.push(generated); id
                }
            };
            let old = build_hover_chain(&doc.root, doc.get_element_by_id("plain-a").unwrap());
            let mut new = old.clone();
            if !new.insert(unknown) { new.remove(&unknown); }
            assert_ne!(old, new);
            reset_empty_footprint_work();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            assert_eq!(empty_footprint_work()[1], 2, "kind={kind} retains old probe");
            drop(prepared);
        }
    }

    #[test]
    fn hover_empty_footprint_event_logs_and_listener_mutation_match_old_route() {
        for mutate in [false, true] {
            let run = |canonical| empty_footprint_mode(canonical, || {
                // Document clones intentionally omit the DOM arena. Pointer
                // motion requires connected DOM targets, so use a parsed DOM
                // for each route rather than testing detached clone targets.
                let mut doc = empty_footprint_fixture(8, "");
                doc.rebuild_node_index();
                let a = doc.get_element_by_id("plain-a").unwrap();
                let b = doc.get_element_by_id("plain-b").unwrap();
                let owner = doc.get_element_by_id("owner").unwrap();
                assert!(doc.is_connected(a));
                assert!(doc.is_connected(b));
                let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                for target in [owner, a, b] {
                    for name in ["pointerover", "pointerenter", "pointerout", "pointerleave",
                        "mouseover", "mouseenter", "mouseout", "mouseleave", "pointermove", "mousemove"] {
                        let log = log.clone();
                        doc.add_event_listener(target, name, Box::new(move |event, doc| {
                            log.lock().unwrap().push((name, event.target, event.current_target));
                            if mutate && name == "pointermove" && event.target == b && event.current_target == b {
                                doc.set_attribute(b, "class", "switch");
                            }
                        }), crate::dom::events::ListenerOptions::capture(false));
                    }
                }
                let mut engine = crate::layout::LayoutEngine::new(); engine.viewport_h = 180.0;
                engine.layout(&mut doc, 320.0);
                for target in [a, b, a] {
                    doc.process_pointer_motion_with_hit((5.0, 5.0), Some(target));
                    if mutate && target == b { assert!(doc.style_dirty, "listener mutation keeps independent dirty work"); }
                    engine.layout(&mut doc, 320.0);
                }
                doc.leave_pointer(); engine.layout(&mut doc, 320.0);
                let events = log.lock().unwrap().clone(); assert!(!events.is_empty());
                assert!(events.iter().any(|(name, _, _)| *name == "pointermove"));
                assert!(events.iter().any(|(name, _, _)| *name == "mousemove"));
                (doc, events)
            });
            let (actual, events) = run(false); let (expected, old_events) = run(true);
            assert_eq!(events, old_events);
            empty_footprint_exact_tree(&actual.root, &expected.root);
        }
    }

    fn hover_dirty_fixture() -> Document {
        let mut html = String::from("<main id=owner><section id=branch><span id=inline style='hover-color:red'>Text</span><div id=leaf></div></section>");
        for row in 0..256 { html.push_str(&format!("<div id=row{row}><span>Unchanged</span></div>")); }
        html.push_str("</main>");
        let mut doc = crate::parse_html(&html);
        clear_probe_dirty_state(&mut doc.root);
        doc.rebuild_node_index();
        doc
    }

    fn reset_hover_dirty_work() {
        HOVER_DIRTY_WALK_VISITS.with(|count| count.set(0));
        HOVER_DIRTY_INDEX_VISITS.with(|count| count.set(0));
        HOVER_DIRTY_INDEX_FALLBACKS.with(|count| count.set(0));
    }

    fn native_dirty_mode<R>(baseline: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { NATIVE_DIRTY_FORCE_BASELINE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(NATIVE_DIRTY_FORCE_BASELINE.with(|flag| flag.replace(baseline)));
        run()
    }

    #[test]
    fn native_dirty_delivery_exact_flags_returns_and_bounded_visits() {
        for mask in 0..64 {
            let mut doc = hover_dirty_fixture();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let owner = doc.get_element_by_id("owner").unwrap();
            let untouched = doc.get_element_by_id("row255").unwrap();
            let node = doc.find_webcore_mut(untouched).unwrap();
            node.cascade_dirty = mask & 1 != 0;
            node.layout.layout_dirty = mask & 2 != 0;
            node.has_dirty_descendant = mask & 4 != 0;
            node.has_dirty_layout_descendant = mask & 8 != 0;
            if mask & 10 != 0 { doc.propagate_dirty_layout(untouched); }
            doc.native_state_dirty = mask & 16 != 0;
            doc.native_state_geometry_reusable = mask & 32 != 0;
            for ids in [vec![leaf], vec![owner, leaf], vec![doc.root.node_id]] {
                let mut actual = doc.clone();
                // Clones intentionally drop pointer/path indexes. Authenticate
                // the indexed fixture before measuring the indexed path.
                actual.rebuild_node_index();
                let mut expected = doc.clone();
                let before = crate::css::cascade::MatchMap::new();
                let after = ids.into_iter().map(|id| (id, crate::css::cascade::MatchSets::default())).collect();
                reset_hover_dirty_work();
                let old = native_dirty_mode(true, || finish_native_match_changes(&mut expected, &before, &after, true));
                let visits = HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get);
                reset_hover_dirty_work();
                let new = finish_native_match_changes(&mut actual, &before, &after, true);
                assert_eq!(new, old); assert!(new);
                assert_eq!(probe_dirty_state(&actual.root), probe_dirty_state(&expected.root));
                assert_eq!((actual.native_state_dirty, actual.native_state_geometry_reusable),
                    (expected.native_state_dirty, expected.native_state_geometry_reusable));
                assert_eq!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get), 0);
                let indexed = HOVER_DIRTY_INDEX_VISITS.with(std::cell::Cell::get);
                assert!(indexed > 0 && indexed * 16 < visits, "indexed={indexed} full={visits}");
            }
        }
    }

    #[test]
    fn native_dirty_delivery_empty_delta_preserves_pending_flags_without_geometry_scan() {
        for mask in 0..128 {
            let mut actual = hover_dirty_fixture();
            let leaf = actual.get_element_by_id("leaf").unwrap();
            let node = actual.find_webcore_mut(leaf).unwrap();
            node.cascade_dirty = mask & 1 != 0;
            node.layout.layout_dirty = mask & 2 != 0;
            node.has_dirty_descendant = mask & 4 != 0;
            node.has_dirty_layout_descendant = mask & 8 != 0;
            if mask & 10 != 0 { actual.propagate_dirty_layout(leaf); }
            actual.native_state_dirty = mask & 16 != 0;
            actual.native_state_geometry_reusable = mask & 32 != 0;
            actual.style_dirty = mask & 64 != 0;
            let mut expected = actual.clone();
            let matches = [(leaf, crate::css::cascade::MatchSets::default())].into_iter().collect();
            NATIVE_DIRTY_GEOMETRY_CHECKS.with(|count| count.set(0));
            assert!(!native_dirty_mode(true, || finish_native_match_changes(&mut expected, &matches, &matches, true)));
            assert_eq!(NATIVE_DIRTY_GEOMETRY_CHECKS.with(std::cell::Cell::get), usize::from(!actual.native_state_dirty));
            reset_hover_dirty_work();
            NATIVE_DIRTY_GEOMETRY_CHECKS.with(|count| count.set(0));
            assert!(!finish_native_match_changes(&mut actual, &matches, &matches, true));
            assert_eq!(NATIVE_DIRTY_GEOMETRY_CHECKS.with(std::cell::Cell::get), 0);
            assert_eq!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get), 0);
            assert_eq!(HOVER_DIRTY_INDEX_VISITS.with(std::cell::Cell::get), 0);
            assert_eq!(probe_dirty_state(&actual.root), probe_dirty_state(&expected.root));
            assert_eq!((actual.style_dirty, actual.native_state_dirty, actual.native_state_geometry_reusable),
                (expected.style_dirty, expected.native_state_dirty, expected.native_state_geometry_reusable));
        }
    }

    #[test]
    fn native_dirty_delivery_uncertain_paths_keep_exact_single_walk_fallback() {
        for case in 0..10 {
            let mut doc = hover_dirty_fixture();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let inline = doc.get_element_by_id("inline").unwrap();
            let mut changed = HashSet::from([leaf]);
            match case {
                0 => { doc.node_index.remove(&leaf); }
                1 => { doc.node_index.insert(leaf, doc.node_index[&inline].clone()); }
                2 => { doc.node_index.insert(leaf, vec![u32::MAX]); }
                3 => { changed.insert(0); }
                4 => { doc.find_webcore_mut(leaf).unwrap().data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                5 => { doc.find_webcore_for_layout_mut(leaf).unwrap().attach_shadow(ShadowMode::Closed, "<span>Scoped</span>"); }
                6 => { for row in 0..65 { changed.insert(doc.get_element_by_id(&format!("row{row}")).unwrap()); } }
                7 => {
                    let duplicate = doc.find_webcore(leaf).unwrap().clone();
                    doc.root.children.push(duplicate);
                    doc.rebuild_node_index();
                }
                8 => { changed = HashSet::from([u32::MAX]); }
                _ => {
                    // The length guard authenticates metadata before walking.
                    // Keep the source shallow so clone/legacy recursion is not
                    // accidentally the subject of this rejection test.
                    doc.node_index.insert(leaf, vec![0; MAX_CASCADE_DEPTH]);
                }
            }
            let before = crate::css::cascade::MatchMap::new();
            let after = changed.into_iter().map(|id| (id, crate::css::cascade::MatchSets::default())).collect();
            let mut expected = doc.clone();
            reset_hover_dirty_work();
            let old = native_dirty_mode(true, || finish_native_match_changes(&mut expected, &before, &after, true));
            let visits = HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get);
            reset_hover_dirty_work();
            NATIVE_DIRTY_FALLBACKS.with(|count| count.set(0));
            assert_eq!(finish_native_match_changes(&mut doc, &before, &after, true), old, "case={case}");
            assert_eq!(NATIVE_DIRTY_FALLBACKS.with(std::cell::Cell::get), 1, "case={case}");
            assert_eq!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get), visits, "exactly the old single walk: case={case}");
            if case == 9 {
                assert_eq!(HOVER_DIRTY_INDEX_VISITS.with(std::cell::Cell::get), 0,
                    "boundary-length path must reject before following any source node");
            }
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected.root), "case={case}");
            assert_eq!((doc.native_state_dirty, doc.native_state_geometry_reusable),
                (expected.native_state_dirty, expected.native_state_geometry_reusable));
        }
    }

    #[test]
    fn native_dirty_delivery_anonymous_ancestors_preserve_exact_flags() {
        let mut doc = hover_dirty_fixture();
        let branch = doc.get_element_by_id("branch").unwrap();
        let leaf = doc.get_element_by_id("leaf").unwrap();
        let owner = doc.find_webcore_mut(branch).unwrap();
        let mut fragment = WebCore::new("anonymous-block");
        fragment.node_id = 0;
        fragment.children = std::mem::take(&mut owner.children);
        owner.children.push(fragment);
        doc.rebuild_node_index();
        let before = crate::css::cascade::MatchMap::new();
        let after = [(leaf, crate::css::cascade::MatchSets::default())].into_iter().collect();
        let mut expected = doc.clone();
        let old = native_dirty_mode(true, || finish_native_match_changes(&mut expected, &before, &after, true));
        reset_hover_dirty_work();
        NATIVE_DIRTY_FALLBACKS.with(|count| count.set(0));
        assert_eq!(finish_native_match_changes(&mut doc, &before, &after, true), old);
        assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected.root));
        assert_eq!(NATIVE_DIRTY_FALLBACKS.with(std::cell::Cell::get), 0);
        assert_eq!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn native_dirty_delivery_focus_callbacks_keep_redirect_and_mutation_guards() {
        for action in 0..4 {
            let run = |baseline| native_dirty_mode(baseline, || {
                let mut doc = crate::parse_html("<style>input:focus-visible{color:red}.changed{padding:7px}</style><section id=row><input id=first><input id=second><input id=third></section>");
                let mut engine = crate::layout::LayoutEngine::new();
                engine.layout(&mut doc, 400.0);
                let row = doc.get_element_by_id("row").unwrap();
                let first = doc.get_element_by_id("first").unwrap();
                let second = doc.get_element_by_id("second").unwrap();
                let third = doc.get_element_by_id("third").unwrap();
                doc.set_focus_target(first, true);
                engine.layout(&mut doc, 400.0);
                let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let observed = calls.clone();
                doc.add_event_listener(second, "focus", Box::new(move |_, doc| {
                    observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    match action {
                        0 => { doc.set_focus_target(third, true); }
                        1 => { doc.set_attribute(row, "class", "changed"); }
                        2 => { doc.find_webcore_mut(row).unwrap().children.swap(0, 2); }
                        _ => {
                            // The original path stays valid: no automatic stale-path
                            // rejection or duplicate sentinel protects this raw mutation.
                            let duplicate = doc.find_webcore(second).unwrap().clone();
                            doc.root.children.push(duplicate);
                        }
                    }
                }), crate::dom::events::ListenerOptions::capture(false));
                assert!(doc.set_focus_target(second, true));
                assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
                if action < 2 {
                    assert!(doc.style_dirty, "callback mutation or redirected limited footprint keeps full invalidation");
                } else {
                    assert!(!doc.style_dirty, "raw mutation is not automatically a full-cascade guard");
                }
                assert_eq!(doc.focused_box, if action == 0 { third } else { second });
                if action == 2 {
                    assert!(indexed_hover_dirty_paths(&doc, &HashSet::from([first, second]), &HashSet::new()).is_none());
                } else if action == 3 {
                    assert!(indexed_hover_dirty_paths(&doc, &HashSet::from([second]), &HashSet::new()).is_some(),
                        "endpoint authentication alone cannot detect a distant post-index duplicate");
                    let mut duplicates = 0;
                    Document::walk_all(&doc.root, &mut |node| {
                        if node.node_id == second {
                            duplicates += 1;
                            assert!(node.cascade_dirty && node.layout.layout_dirty);
                        }
                    });
                    assert_eq!(duplicates, 2, "callback-safe native walk must mark both identities");
                }
                (probe_dirty_state(&doc.root), doc.focused_box, doc.style_dirty,
                    doc.native_state_dirty, doc.native_state_geometry_reusable)
            });
            assert_eq!(run(false), run(true), "callback action={action}");
        }
    }

    #[test]
    fn native_dirty_delivery_relational_states_styles_geometry_pixels_dpr_1_2() {
        fn snapshot(root: &WebCore) -> (Vec<(u32, std::sync::Arc<ComputedStyle>)>, Vec<String>) {
            let mut styles = Vec::new();
            let mut geometry = Vec::new();
            Document::walk_all(root, &mut |node| {
                styles.push((node.node_id, node.style.clone()));
                geometry.push(format!("{:?}", (node.node_id, &node.tag, &node.text,
                    node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect,
                    node.layout.margin_rect, node.layout.baseline.to_bits(),
                    node.layout.scroll_width, node.layout.scroll_height, &node.layout.box_fragments)));
                for line in &node.layout.line_cache {
                    geometry.push(format!("{:?}", (line.text_start, line.text_length,
                        [line.x, line.y, line.width, line.height, line.ascent, line.descent].map(f32::to_bits))));
                }
            });
            (styles, geometry)
        }
        for scale in [1.0, 2.0] {
            for (state, css) in [
                (NativeSelectorState::Focus, "#first:focus-visible{outline:2px solid green}.row:focus-within>.result{background:red}.row:has(#first:focus)>.result{padding:3px}#first:focus~.result{color:blue}"),
                (NativeSelectorState::Active, "#first:active{background:green}.row:has(#first:active)>.result{padding:3px}#first:active~.result{color:blue}"),
                (NativeSelectorState::Value, "#first:placeholder-shown{background:green}.row:has(#first:placeholder-shown)>.result{padding:3px}#first:placeholder-shown~.result{color:blue}"),
                (NativeSelectorState::Checked, "#toggle:checked{outline:2px solid green}.row:has(#toggle:checked)>.result{padding:3px}#toggle:checked+.result{color:blue}"),
            ] {
                let source = format!("<style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}{css}</style><section class=row><input id=first placeholder=Search><input id=toggle type=checkbox><span class=result>Result</span></section><aside>Unrelated tail</aside>");
                let run = |baseline, canonical| native_dirty_mode(baseline, || {
                    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                    let mut doc = crate::parse_html(&source);
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 200.0;
                    engine.layout(&mut doc, 400.0);
                    let first = doc.get_element_by_id("first").unwrap();
                    let toggle = doc.get_element_by_id("toggle").unwrap();
                    let mut snapshots = Vec::new();
                    for enabled in [true, true, false] {
                        match state {
                            NativeSelectorState::Focus => { doc.set_focus_target(if enabled { first } else { 0 }, true); }
                            NativeSelectorState::Active => { change_active_target(&mut doc, if enabled { first } else { 0 }); }
                            NativeSelectorState::Value => {
                                let change = capture_native_state_change_with_targets(&mut doc, state, &[first]);
                                doc.find_webcore_mut(first).unwrap().value_state = Some(if enabled { "typed" } else { "" }.into());
                                finish_native_state_change(&mut doc, change);
                            }
                            NativeSelectorState::Checked => {
                                let change = capture_native_state_change(&mut doc, state);
                                doc.find_webcore_mut(toggle).unwrap().checkedness = enabled;
                                finish_native_state_change(&mut doc, change);
                            }
                        }
                        if canonical { doc.style_dirty = true; }
                        engine.layout(&mut doc, 400.0);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240));
                        let (styles, geometry) = snapshot(&doc.root);
                        snapshots.push((styles, geometry, pixels.data().to_vec()));
                    }
                    assert!(snapshots[0].2 != snapshots[2].2, "state={state:?} must affect actual pixels");
                    snapshots
                });
                let actual = run(false, false);
                for expected in [run(true, false), run(true, true)] {
                    for (phase, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                        assert_eq!(actual.0.len(), expected.0.len());
                        for (actual, expected) in actual.0.iter().zip(&expected.0) {
                            assert_eq!(actual.0, expected.0);
                            assert!(actual.1 == expected.1, "DPR={scale} state={state:?} phase={phase} style node={}", actual.0);
                        }
                        assert_eq!(actual.1, expected.1, "DPR={scale} state={state:?} phase={phase}");
                        assert!(actual.2 == expected.2, "DPR={scale} state={state:?} phase={phase} first differing byte={:?}",
                            actual.2.iter().zip(&expected.2).position(|(a, b)| a != b));
                    }
                }
            }
        }
    }

    #[test]
    fn indexed_hover_dirty_marking_exact_flags_and_strict_visit_reduction() {
        for mask in 0..16 {
            for case in 0..5 {
                let mut doc = hover_dirty_fixture();
                let owner = doc.get_element_by_id("owner").unwrap();
                let branch = doc.get_element_by_id("branch").unwrap();
                let leaf = doc.get_element_by_id("leaf").unwrap();
                let inline = doc.get_element_by_id("inline").unwrap();
                let untouched = doc.get_element_by_id("row255").unwrap();
                let node = doc.find_webcore_mut(untouched).unwrap();
                node.cascade_dirty = mask & 1 != 0;
                node.layout.layout_dirty = mask & 2 != 0;
                node.has_dirty_descendant = mask & 4 != 0;
                node.has_dirty_layout_descendant = mask & 8 != 0;
                let changed = match case {
                    0 => HashSet::new(),
                    1 => HashSet::from([leaf]),
                    2 => HashSet::from([owner, branch, leaf]),
                    3 => HashSet::from([doc.root.node_id]),
                    _ => HashSet::from([inline, leaf]),
                };
                let toggled = HashSet::from([inline, branch]);
                let mut expected = doc.root.clone();
                reset_hover_dirty_work();
                let old_changed = mark_changed_subject_ids(&mut expected, &changed);
                let old_inline = mark_inline_hover_dirty(&mut expected, &toggled);
                let old_visits = HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get);
                reset_hover_dirty_work();
                assert_eq!(mark_hover_probe_subjects(&mut doc, &changed, &toggled), old_changed || old_inline);
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected), "case={case} mask={mask}");
                assert_eq!(HOVER_DIRTY_INDEX_FALLBACKS.with(std::cell::Cell::get), 0);
                assert_eq!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get), 0);
                let visits = HOVER_DIRTY_INDEX_VISITS.with(std::cell::Cell::get);
                assert!(visits > 0 && visits * 16 < old_visits,
                    "validation plus application visits={visits}, legacy={old_visits}");
            }
        }
    }

    #[test]
    fn indexed_hover_dirty_marking_uncertain_paths_fallback_before_mutation() {
        for case in 0..8 {
            let mut doc = hover_dirty_fixture();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let inline = doc.get_element_by_id("inline").unwrap();
            let mut changed = HashSet::from([leaf]);
            let toggled = HashSet::from([inline]);
            match case {
                0 => { doc.node_index.remove(&inline); }
                1 => { doc.node_index.insert(inline, doc.node_index[&leaf].clone()); }
                2 => { doc.node_index.insert(leaf, vec![u32::MAX]); }
                3 => { changed.insert(0); }
                4 => { doc.find_webcore_mut(inline).unwrap().data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                5 => { doc.find_webcore_mut(inline).unwrap().attach_shadow(crate::types::ShadowMode::Closed, "<span>Shadow</span>"); }
                6 => {
                    for row in 0..65 { changed.insert(doc.get_element_by_id(&format!("row{row}")).unwrap()); }
                }
                _ => {
                    let duplicate = doc.get_node(leaf).unwrap().clone();
                    doc.root.children.push(duplicate);
                    doc.rebuild_node_index();
                }
            }
            let untouched = doc.root.clone();
            assert!(indexed_hover_dirty_paths(&doc, &changed, &toggled).is_none(), "case={case}");
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&untouched), "validation is read-only");
            let mut expected = untouched;
            let a = mark_changed_subject_ids(&mut expected, &changed);
            let b = mark_inline_hover_dirty(&mut expected, &toggled);
            reset_hover_dirty_work();
            assert_eq!(mark_hover_probe_subjects(&mut doc, &changed, &toggled), a || b, "case={case}");
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected), "case={case}");
            assert_eq!(HOVER_DIRTY_INDEX_FALLBACKS.with(std::cell::Cell::get), 1);
            assert!(HOVER_DIRTY_WALK_VISITS.with(std::cell::Cell::get) > 0);
        }
    }

    #[test]
    fn indexed_hover_dirty_marking_anonymous_ancestor_preserves_flags() {
        let mut doc = hover_dirty_fixture();
        let branch = doc.get_element_by_id("branch").unwrap();
        let leaf = doc.get_element_by_id("leaf").unwrap();
        let node = doc.find_webcore_mut(branch).unwrap();
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.node_id = 0;
        wrapper.children = std::mem::take(&mut node.children);
        node.children.push(wrapper);
        doc.rebuild_node_index();
        let changed = HashSet::from([leaf]);
        let mut expected = doc.root.clone();
        assert!(mark_changed_subject_ids(&mut expected, &changed));
        reset_hover_dirty_work();
        assert!(mark_hover_probe_subjects(&mut doc, &changed, &HashSet::new()));
        assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected));
        assert_eq!(HOVER_DIRTY_INDEX_FALLBACKS.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn incremental_match_existence_preserves_dirty_path_and_anonymous_ids() {
        for mask in 0..256u32 {
            let mut root = WebCore::new("main");
            let mut branch = WebCore::new("anonymous-block");
            let mut leaf = WebCore::new("a");
            leaf.node_id = 7;
            root.cascade_dirty = mask & 1 != 0;
            root.has_dirty_descendant = mask & 2 != 0;
            branch.cascade_dirty = mask & 4 != 0;
            branch.has_dirty_descendant = mask & 8 != 0;
            leaf.cascade_dirty = mask & 16 != 0;
            leaf.has_dirty_descendant = mask & 32 != 0;
            branch.children.push(leaf);
            let mut sibling = WebCore::new("aside");
            sibling.node_id = 8;
            sibling.cascade_dirty = mask & 64 != 0;
            sibling.has_dirty_descendant = mask & 128 != 0;
            root.children.extend([branch, sibling]);
            assert_eq!(has_incremental_match_nodes(&root),
                !incremental_match_node_ids(&root).is_empty(), "mask={mask}");
        }
    }

    #[test]
    fn incremental_match_existence_preserves_four_wrappers_and_normalization_removal() {
        for tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            for wrapper_id in [0, 8] {
                for leaf_dirty in [false, true] {
                    let mut root = WebCore::new("main");
                    root.node_id = 1;
                    root.has_dirty_descendant = true;
                    let mut wrapper = WebCore::new(tag);
                    wrapper.node_id = wrapper_id;
                    wrapper.cascade_dirty = true;
                    let mut leaf = WebCore::new("span");
                    leaf.node_id = 7;
                    leaf.cascade_dirty = leaf_dirty;
                    wrapper.children.push(leaf);
                    root.children.push(wrapper);
                    let before = incremental_match_node_ids(&root);
                    assert_eq!(before, HashSet::from([wrapper_id, 7]), "{tag} id={wrapper_id} leaf_dirty={leaf_dirty}");
                    assert!(has_incremental_match_nodes(&root));
                    assert_eq!(has_incremental_match_nodes(&root), !before.is_empty());

                    normalize_dirty_ancestors(&mut root);
                    assert_eq!(root.children.len(), 1);
                    assert_eq!(root.children[0].tag, "span");
                    assert_eq!(root.children[0].node_id, 7);
                    assert_eq!(root.children[0].cascade_dirty, leaf_dirty);
                    assert!(!root.cascade_dirty);
                    assert!(root.has_dirty_descendant && root.layout.layout_dirty);
                    let after = incremental_match_node_ids(&root);
                    assert_eq!(after, if leaf_dirty { HashSet::from([7]) } else { HashSet::new() });
                    assert_eq!(has_incremental_match_nodes(&root), !after.is_empty());
                    assert_eq!(has_incremental_match_nodes(&root), leaf_dirty,
                        "normalization may remove the only dirty identity: {tag} id={wrapper_id}");
                }
            }
        }
    }

    #[test]
    fn incremental_match_existence_excludes_shadow_only_dirtiness() {
        let mut root = WebCore::new("main");
        root.node_id = 10;
        root.has_dirty_descendant = true;
        root.has_dirty_layout_descendant = true;
        root.attach_shadow(ShadowMode::Closed, "<div><span>Scoped</span></div>");
        let shadow = root.shadow_root.as_mut().unwrap();
        shadow.children[0].cascade_dirty = true;
        shadow.children[0].has_dirty_descendant = true;
        assert!(incremental_match_node_ids(&root).is_empty());
        assert!(!has_incremental_match_nodes(&root), "the collector visits light children, not effective shadow children");

        let mut light = WebCore::new("span");
        light.node_id = 11;
        light.cascade_dirty = true;
        root.children.push(light);
        assert_eq!(incremental_match_node_ids(&root), HashSet::from([11]));
        assert!(has_incremental_match_nodes(&root));
        root.cascade_dirty = true;
        assert_eq!(incremental_match_node_ids(&root), HashSet::from([10, 11]));
        assert!(has_incremental_match_nodes(&root));
    }

    #[test]
    fn incremental_match_existence_preserves_deep_flagged_path_without_depth_cutoff() {
        let mut root = WebCore::new("span");
        root.node_id = 7;
        root.cascade_dirty = false;
        root.has_dirty_descendant = false;
        for _ in 0..(MAX_CASCADE_DEPTH * 4 + 7) {
            let mut parent = WebCore::new("anonymous-block");
            parent.node_id = 0;
            parent.cascade_dirty = false;
            parent.has_dirty_descendant = true;
            parent.children.push(root);
            root = parent;
        }
        root.node_id = 1;
        assert!(incremental_match_node_ids(&root).is_empty());
        assert!(!has_incremental_match_nodes(&root));
        let mut leaf = &mut root;
        while !leaf.children.is_empty() { leaf = &mut leaf.children[0]; }
        leaf.cascade_dirty = true;
        assert_eq!(incremental_match_node_ids(&root), HashSet::from([7]));
        assert!(has_incremental_match_nodes(&root));
        root.children[0].has_dirty_descendant = false;
        assert!(incremental_match_node_ids(&root).is_empty());
        assert!(!has_incremental_match_nodes(&root), "unreachable dirtiness stays excluded");
        root.children[0].has_dirty_descendant = true;
        assert_eq!(has_incremental_match_nodes(&root), !incremental_match_node_ids(&root).is_empty());
        root.cascade_dirty = true;
        assert_eq!(incremental_match_node_ids(&root), HashSet::from([0, 1, 7]));
        assert!(has_incremental_match_nodes(&root));
        // Keep fixture destruction iterative too; depth is the behavior under test.
        let mut pending = vec![root];
        while let Some(mut node) = pending.pop() { pending.append(&mut node.children); }
    }

    #[test]
    fn changed_match_subjects_preserve_all_slots_and_missing_empty_entries() {
        use crate::css::cascade::{MatchMap, MatchSets};
        for slot in 0..16 {
            let mut root = WebCore::new("main");
            root.node_id = 10;
            for id in 1..=4 {
                let mut child = WebCore::new("div");
                child.node_id = id;
                root.children.push(child);
            }
            clear_probe_dirty_state(&mut root);
            let before: MatchMap = (1..=3).map(|id| (id, MatchSets::default())).collect();
            let mut after = before.clone();
            after.remove(&2);
            after.insert(4, MatchSets::default());
            let changed = after.get_mut(&3).unwrap();
            let fields = [&mut changed.matched, &mut changed.hover_matched,
                &mut changed.active_matched, &mut changed.visited_matched,
                &mut changed.before_matched, &mut changed.after_matched,
                &mut changed.selection_matched, &mut changed.placeholder_matched,
                &mut changed.marker_matched, &mut changed.backdrop_matched,
                &mut changed.file_selector_button_matched, &mut changed.details_content_matched,
                &mut changed.spelling_error_matched, &mut changed.grammar_error_matched,
                &mut changed.first_line_matched, &mut changed.first_letter_matched];
            fields[slot].push((1, 3, None));
            assert!(mark_changed_match_subjects(&mut root, &before, &after));
            assert_eq!(root.children.iter().filter(|node| node.cascade_dirty)
                .map(|node| node.node_id).collect::<Vec<_>>(), [2, 3, 4], "slot={slot}");
            assert!(root.has_dirty_descendant && root.has_dirty_layout_descendant);
            assert!(!root.cascade_dirty);
            clear_probe_dirty_state(&mut root);
            assert!(!mark_changed_match_subjects(&mut root, &after, &after));
            assert!(root.children.iter().all(|node| !node.cascade_dirty && !node.layout.layout_dirty));
            assert!(!root.has_dirty_descendant && !root.has_dirty_layout_descendant);
        }
    }

    #[test]
    fn hover_classification_reuses_authenticated_subset_and_observes_public_edits() {
        HOVER_PROBE_CLASSIFICATION.with_borrow_mut(|cache| *cache = None);
        HOVER_PROBE_CLASSIFICATIONS.with(|count| count.set(0));
        let mut source = Stylesheet::default();
        source.parse_and_add_author(".item:hover{background:red}.owner:hover .item{outline-color:blue}");
        source.rebuild_index();
        let subset = source.cached_hover_state_subset();
        let first = hover_probe_classification(&subset);
        for _ in 0..32 {
            let current = source.cached_hover_state_subset();
            assert!(std::sync::Arc::ptr_eq(&first, &hover_probe_classification(&current)));
        }
        assert_eq!(HOVER_PROBE_CLASSIFICATIONS.with(|count| count.get()), 1);
        let retained = source.clone();
        source.rules[0].selectors = vec![parse_selector(".item:has(:hover)")];
        // Deliberately do not rebuild: the existing subset guard must inspect
        // same-count public selector edits before our identity reuse.
        let changed = source.cached_hover_state_subset();
        let next = hover_probe_classification(&changed);
        assert!(!std::sync::Arc::ptr_eq(&first, &next));
        assert_eq!(next.local, local_state_probe_rules(&changed, "hover"));
        let mut expected_ancestors = ancestor_hover_probe_rules(&changed);
        let forward = forward_sibling_hover_probe_rules(&changed);
        expected_ancestors.extend(forward.iter().copied());
        assert_eq!(next.ancestors, expected_ancestors);
        assert_eq!(next.forward_siblings, !forward.is_empty());
        assert_eq!(next.context_free, context_free_probe_sheet(&changed));
        assert!(!next.local.contains(&0), "relational hover must retain complete context");
        assert_eq!(HOVER_PROBE_CLASSIFICATIONS.with(|count| count.get()), 2);
        let original = retained.cached_hover_state_subset();
        assert_eq!(hover_probe_classification(&original).local, first.local);
        assert_eq!(subset.rules[0].original_selector, ".item:hover");
        let mut detached = original.clone();
        std::sync::Arc::make_mut(&mut detached).rules[0].scope_selector = Some(parse_selector(".owner"));
        assert!(!hover_probe_classification(&detached).context_free);
        assert_eq!(first.local, local_state_probe_rules(&subset, "hover"), "COW must preserve the retained classification");
        let equal_distinct = std::sync::Arc::new((*original).clone());
        let distinct = hover_probe_classification(&equal_distinct);
        assert_eq!(distinct.local, first.local);
        assert_eq!(distinct.ancestors, first.ancestors);
        assert_eq!(distinct.context_free, first.context_free);
    }

    #[test]
    fn bounded_local_state_probes_match_full_maps_without_document_preparation() {
        for (state, css) in [
            ("hover", ".item:hover{background:red}.item:not(:hover){outline-color:blue}"),
            ("hover", ":is(.item:hover,.other:hover){opacity:.5}@media(min-width:300px){.item:hover{background:green}}"),
            ("active", ".item:active{background:red}.item:not(:active){outline-color:blue}"),
            ("active", ":where(.item:active){opacity:.5}.item[checked]:active{background:green}"),
        ] {
            let mut doc = crate::parse_html("<section id=owner><input id=a class=item checked><input id=b class=item></section><aside id=tail></aside>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            doc.viewport_w = 400.0;
            doc.viewport_h = 300.0;
            doc.style_dirty = false;
            let a = doc.get_element_by_id("a").unwrap();
            let b = doc.get_element_by_id("b").unwrap();
            let tail = doc.get_element_by_id("tail").unwrap();
            let mut next_id = 10000;
            for _ in 0..2048 {
                let mut node = WebCore::new("div");
                node.node_id = next_id;
                next_id += 1;
                doc.find_webcore_mut(tail).unwrap().children.push(node);
            }
            doc.rebuild_node_index();
            let sheet = if state == "hover" { doc.stylesheet.hover_state_subset() } else {
                doc.stylesheet.native_state_subset(NativeSelectorState::Active)
            };
            assert!(context_free_probe_sheet(&sheet), "{css}");
            assert_eq!(local_state_probe_rules(&sheet, state).len(), sheet.rules.len());
            for (from, to) in [(0, a), (a, b), (b, b), (b, 0)] {
                let old = build_hover_chain(&doc.root, from);
                let new = build_hover_chain(&doc.root, to);
                let affected: HashSet<_> = old.symmetric_difference(&new).copied().collect();
                let empty = HashSet::new();
                let full = |chain: &HashSet<u32>| match_normalized_tree(
                    &doc.root, &sheet, 400.0, 300.0, 0, false,
                    if state == "hover" { chain } else { &empty }, &empty,
                    if state == "active" { chain } else { &empty },
                    doc.fragment_target_id(), &doc.base_url, None, true,
                );
                let before = full(&old);
                let after = full(&new);
                LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(0));
                MATCHING_SNAPSHOT_NODE_COPIES.with(|count| count.set(0));
                let local = |chain: &HashSet<u32>| local_state_matches(
                    &doc, &sheet, &affected,
                    if state == "hover" { chain } else { &empty }, &empty,
                    if state == "active" { chain } else { &empty },
                ).unwrap();
                let local_before = local(&old);
                let local_after = local(&new);
                assert_eq!(LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.get()), affected.len() * 2);
                assert_eq!(MATCHING_SNAPSHOT_NODE_COPIES.with(|count| count.get()), 0);
                for id in &affected {
                    let default = crate::css::cascade::MatchSets::default();
                    assert!(match_sets_equal(&local_before[id], before.get(id).unwrap_or(&default)), "{css} before {id}");
                    assert!(match_sets_equal(&local_after[id], after.get(id).unwrap_or(&default)), "{css} after {id}");
                }
                let mut expected = doc.root.clone();
                let mut actual = doc.root.clone();
                clear_probe_dirty_state(&mut expected);
                clear_probe_dirty_state(&mut actual);
                assert_eq!(mark_changed_match_subjects(&mut actual, &local_before, &local_after),
                    mark_changed_match_subjects(&mut expected, &before, &after), "{css} {from}->{to}");
                assert_eq!(probe_dirty_state(&actual), probe_dirty_state(&expected), "{css} {from}->{to}");
                clear_probe_dirty_state(&mut doc.root);
                doc.native_state_dirty = false;
                LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(0));
                if state == "hover" {
                    doc.hovered_box = to;
                    assert_eq!(prepare_hover_match_changes(&mut doc, &old, &new).changed(),
                        mark_changed_match_subjects(&mut actual, &local_before, &local_after));
                } else {
                    doc.active_box = from;
                    assert_eq!(change_active_target(&mut doc, to), from != to);
                }
                assert_eq!(LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.get()), affected.len() * 2,
                    "production path must remain footprint-bounded: {css} {from}->{to}");
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected), "production {css} {from}->{to}");
            }
        }
    }

    #[test]
    fn bounded_state_probes_keep_relational_structural_scoped_and_fragment_fallbacks() {
        for (state, css) in [
            ("hover", ".row:hover .item{background:red}"),
            ("hover", ".row:has(.item:hover){background:red}"),
            ("hover", ".item:hover + .result{background:red}"),
            ("hover", ".item:nth-child(2):hover{background:red}"),
            ("hover", "@scope (.row){.item:hover{background:red}}"),
            ("active", ".row:active .item{background:red}"),
            ("active", ".row:has(.item:active){background:red}"),
            ("active", ".item:active + .result{background:red}"),
        ] {
            let mut doc = crate::parse_html("<section class=row><input id=a class=item><input id=b class=item><span class=result>Result</span></section>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            doc.viewport_w = 400.0;
            doc.viewport_h = 300.0;
            doc.style_dirty = false;
            let a = doc.get_element_by_id("a").unwrap();
            let b = doc.get_element_by_id("b").unwrap();
            let sheet = if state == "hover" { doc.stylesheet.hover_state_subset() } else {
                doc.stylesheet.native_state_subset(NativeSelectorState::Active)
            };
            let old = build_hover_chain(&doc.root, a);
            let new = build_hover_chain(&doc.root, b);
            if state == "hover" { doc.hovered_box = a; } else { doc.active_box = a; }
            let before = state_matches(&doc, &sheet);
            if state == "hover" { doc.hovered_box = b; } else { doc.active_box = b; }
            let after = state_matches(&doc, &sheet);
            let mut expected = doc.root.clone();
            clear_probe_dirty_state(&mut expected);
            clear_probe_dirty_state(&mut doc.root);
            mark_changed_match_subjects(&mut expected, &before, &after);
            LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(0));
            if state == "hover" {
                prepare_hover_match_changes(&mut doc, &old, &new);
            } else {
                doc.active_box = a;
                change_active_target(&mut doc, b);
            }
            assert_eq!(LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.get()), 0, "{css}");
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected), "{css}");
        }
        let mut doc = crate::parse_html("<section id=row><input id=a class=item><input id=b class=item></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".item:hover{background:red}.item:active{background:blue}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 400.0;
        doc.viewport_h = 300.0;
        doc.style_dirty = false;
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let row = doc.get_element_by_id("row").unwrap();
        let node = doc.find_webcore_mut(row).unwrap();
        let mut fragment = WebCore::new("anonymous-block");
        fragment.node_id = 0;
        fragment.children = std::mem::take(&mut node.children);
        node.children.push(fragment);
        doc.rebuild_node_index();
        let old = build_hover_chain(&doc.root, a);
        let new = build_hover_chain(&doc.root, b);
        assert!(old.contains(&0));
        LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(0));
        prepare_hover_match_changes(&mut doc, &old, &new);
        doc.active_box = a;
        change_active_target(&mut doc, b);
        assert_eq!(LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.get()), 0);
        let missing = HashSet::from([u32::MAX]);
        let empty = HashSet::new();
        assert!(local_state_matches(&doc, &doc.stylesheet, &missing, &empty, &empty, &empty).is_none());
        let oversized: HashSet<_> = (10000..10065).collect();
        assert!(local_state_matches(&doc, &doc.stylesheet, &oversized, &empty, &empty, &empty).is_none());
    }

    #[test]
    fn snapshot_payload_accounting_preserves_copy_and_counts_owned_strings() {
        let mut root = WebCore::new("div");
        root.node_id = 7;
        root.attributes.insert("id", "r");
        root.text = "root".into();
        root.resolved_src = "asset".into();
        root.data.insert("key".into(), "value".into());
        let mut input = WebCore::new("input");
        input.node_id = 8;
        input.attributes.insert("type", "text");
        input.value_state = Some("value".into());
        let mut text = WebCore::new("#text");
        text.node_id = 9;
        text.text = "payload".into();
        let mut fragment = WebCore::new("anonymous-block");
        fragment.children = vec![input, text];
        root.children.push(fragment);
        root.attach_shadow(ShadowMode::Closed, "");
        let mut shadow_child = WebCore::new("span");
        shadow_child.node_id = 10;
        shadow_child.text = "shadow".into();
        root.shadow_root.as_mut().unwrap().children = vec![shadow_child];
        let before = format!("{root:?}");
        let mut payload = Some(SnapshotPayloadCounts::default());
        let counted = matching_tree_snapshot_counted(&root, &mut payload, false);
        let reference = matching_tree_snapshot(&root);
        assert_eq!(format!("{counted:?}"), format!("{reference:?}"));
        assert_eq!(format!("{root:?}"), before);
        let payload = payload.unwrap();
        assert_eq!(payload.nodes, 5);
        assert_eq!(payload.fragments, 1);
        assert_eq!(payload.shadow_roots, 1);
        assert_eq!(payload.svg_documents, 0);
        assert_eq!(payload.tag_bytes, 32);
        assert_eq!(payload.attribute_bytes, 11);
        assert_eq!(payload.text_bytes, 17);
        assert_eq!(payload.value_bytes, 5);
        assert_eq!(payload.data_bytes, 8);
        assert_eq!(payload.resolved_src_bytes, 5);
        assert_eq!(payload.string_bytes_lower_bound(), 67);
    }

    #[test]
    fn matching_only_probe_subsets_preserve_compiled_probe_maps_and_fallback_guards() {
        let doc = crate::parse_html(
            "<section class=owner id=owner><input id=edit><span class=target id=target>Text</span><span class=limit></span></section>",
        );
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        for css in [
            ".owner .target:hover{color:var(--ink);background:blue!important}",
            "@layer first,second;@layer first{input:focus{color:var(--ink)}}@layer second{.target:hover{color:red!important}}",
            "@media (min-width:300px){.target:hover{color:red}input:focus{color:blue}}@media (max-width:299px){.target:hover{color:green}}",
            "@scope (.owner:hover) to (.limit){.target{color:red}}@scope (.owner:focus-within){input:focus{color:blue}}",
            ".owner:has(input:is(:hover,:focus)) .target{color:red}.target:nth-child(2):hover{color:blue}",
            ".target:hover{counter-increment:item!important}input:focus{content:'Badge'}",
            ".target:hover::before{content:counter(item)}input:focus{counter-reset:item!important}",
            "input:placeholder-shown{color:var(--ink)}input:checked{color:red!important}",
        ] {
            let mut source = Stylesheet::default();
            source.parse_and_add("input:hover{color:black}input:focus{color:gray}");
            source.parse_and_add_author(css);
            source.rebuild_index();
            let mut probes = vec![source.hover_state_subset()];
            probes.extend(NativeSelectorState::ALL.into_iter().map(|state|
                source.native_state_subset(state)));
            for probe in probes {
                if probe.rules.is_empty() { continue; }
                let mut compiled = probe.clone();
                for rule in &mut compiled.rules { rule.compile_declarations(); }
                assert_eq!(context_free_probe_sheet(&probe), context_free_probe_sheet(&compiled), "{css}");
                assert_eq!(ancestor_hover_probe_rules(&probe), ancestor_hover_probe_rules(&compiled), "{css}");
                for state in ["hover", "focus", "active", "value"] {
                    assert_eq!(local_state_probe_rules(&probe, state),
                        local_state_probe_rules(&compiled, state), "{css} state={state}");
                }
                for vw in [200.0, 400.0] {
                    for id in [0, edit, target] {
                        let chain = build_hover_chain(&doc.root, id);
                        let matches = |sheet: &Stylesheet| match_normalized_tree(
                            &doc.root, sheet, vw, 300.0, id, true, &chain, &chain, &chain,
                            target, "https://example.test/", None, true,
                        );
                        let actual = matches(&probe);
                        let expected = matches(&compiled);
                        assert_eq!(actual.len(), expected.len(), "{css}");
                        for (node, sets) in &expected {
                            assert!(match_sets_equal(sets, &actual[node]),
                                "{css} viewport={vw} state={id} subject={node}");
                        }
                    }
                }
            }
        }
    }

    fn assert_ancestor_hover_probe_parity(root: &WebCore, sheet: &Stylesheet,
        old: &HashSet<u32>, new: &HashSet<u32>) -> (usize, usize) {
        assert_ancestor_hover_probe_parity_with_focus(root, sheet, old, new, 0)
    }

    fn assert_ancestor_hover_probe_parity_with_focus(root: &WebCore, sheet: &Stylesheet,
        old: &HashSet<u32>, new: &HashSet<u32>, focused: u32) -> (usize, usize) {
        assert_hover_footprint_parity(root, sheet, old, new, focused)
    }

    fn assert_hover_footprint_parity(root: &WebCore, sheet: &Stylesheet,
        old: &HashSet<u32>, new: &HashSet<u32>, focused: u32) -> (usize, usize) {
        // Independent full normalization is the oracle, including anonymous
        // fragments. Both probes retain complete ancestor/sibling contexts.
        let mut canonical = matching_tree_snapshot(root);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut canonical);
        let local = local_state_probe_rules(sheet, "hover");
        let mut bounded = ancestor_hover_probe_rules(sheet);
        let forward = forward_sibling_hover_probe_rules(sheet);
        let has_forward = !forward.is_empty();
        bounded.extend(forward);
        let anchors = old.symmetric_difference(new).copied().collect();
        let bounded_anchors = bounded_hover_anchors(&canonical, sheet, &bounded, &anchors);
        let descendants = if has_forward { hover_forward_subjects(&canonical, &bounded_anchors) }
            else { hover_descendant_subjects(&canonical, &bounded_anchors) };
        let filter = crate::css::cascade_parallel::ProbeSubjectFilter {
            local_rules: &local, affected_nodes: &anchors,
            ancestor_hover: Some((&bounded, &descendants)), context_free: false,
        };
        let full = crate::css::cascade_parallel::prepare_cascade_match(
            &canonical, sheet, 800.0, 600.0, None, true);
        let pruned = crate::css::cascade_parallel::prepare_cascade_probe(
            &canonical, sheet, 800.0, 600.0, None, true, Some(&filter));
        let none = HashSet::new();
        let focus = build_hover_chain(&canonical, focused);
        let matches = |plan: &crate::css::cascade_parallel::PreparedCascadeMatch<'_>, hover| {
            plan.matches(focused, true, hover, &focus, &none, 0, "")
        };
        let before = matches(&full, old);
        let after = matches(&full, new);
        let actual_before = matches(&pruned, old);
        let actual_after = matches(&pruned, new);
        assert_eq!(actual_before.len(), actual_after.len());
        for (id, expected_before) in &before {
            let expected_after = &after[id];
            if let Some(actual) = actual_before.get(id) {
                // Probe maps omit rule/node pairs proven unchanged. Their
                // contract is the dirty-subject delta, not full cascade input.
                assert_eq!(
                    !match_sets_equal(expected_before, expected_after),
                    !match_sets_equal(actual, &actual_after[id]),
                    "changing subject={id}",
                );
            } else {
                assert!(match_sets_equal(expected_before, expected_after), "pruned changing subject={id}");
            }
        }
        (before.len(), actual_before.len())
    }

    #[test]
    fn forward_sibling_hover_bounds_preserve_dirty_and_final_styles_with_less_matching() {
        let mut html = String::from("<main>");
        for row in 0..256 {
            html.push_str(&format!("<section id=r{row}><div class=input id=a{row}>Input</div><div class=bridge id=b{row}>Bridge</div><div class=label id=l{row}><span class=child id=c{row}>Child<b>Inherited</b></span></div><div class=label><span class=child>Later</span></div></section>"));
        }
        html.push_str("</main>");
        for css in [
            ".input:hover + .bridge + .label > .child{color:red;font-size:23px}",
            ".input:hover ~ .label .child{color:red;font-size:23px}",
            ".input:hover + .bridge:hover + .label .child{color:red;font-size:23px}",
            ".input:hover ~ .label .child,.bridge:hover + .label > .child{color:red;font-size:23px}",
        ] {
            for (from, to) in [(None, Some("a0")), (Some("a0"), None),
                (Some("a0"), Some("a1")), (Some("a0"), Some("b0")),
                (Some("c0"), Some("both"))] {
                let mut doc = crate::parse_html(&html);
                let row = doc.get_element_by_id("r0").unwrap();
                let node = doc.find_webcore_mut(row).unwrap();
                let mut anonymous = WebCore::new("anonymous-block");
                anonymous.children = std::mem::take(&mut node.children);
                node.children.push(anonymous);
                doc.rebuild_node_index();
                doc.stylesheet = Stylesheet::default();
                doc.stylesheet.parse_and_add_author(css);
                doc.stylesheet.rebuild_index();
                doc.viewport_w = 800.0;
                doc.viewport_h = 600.0;
                let chain = |id: Option<&str>| id.map(|id|
                    build_hover_chain(&doc.root, doc.get_element_by_id(id).unwrap()))
                    .unwrap_or_default();
                let old = chain(from);
                let new = if to == Some("both") {
                    chain(Some("a0")).union(&chain(Some("b0"))).copied().collect()
                } else { chain(to) };
                assert_eq!(forward_sibling_hover_probe_rules(&doc.stylesheet).len(),
                    doc.stylesheet.rules.len(), "{css}");
                let (full, bounded) = assert_hover_footprint_parity(
                    &doc.root, &doc.stylesheet, &old, &new, 0);
                assert!(full >= 512, "{css}: full={full}");
                // Entry/exit toggles root ancestry; moving between rows also
                // toggles their section anchors. The conservative footprint
                // can then cover the document or all later rows. Only these
                // same-row transitions prove a strictly bounded reduction.
                if matches!((from, to), (Some("a0"), Some("b0"))
                    | (Some("c0"), Some("both"))) {
                    assert!(bounded <= 16 && bounded * 16 < full,
                        "{css} {from:?}->{to:?}: full={full} bounded={bounded}");
                }
                crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
                    &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                    0, false, &old, 0, "", 0);
                clear_probe_dirty_state(&mut doc.root);
                let none = HashSet::new();
                let before = match_normalized_tree(&doc.root, &doc.stylesheet,
                    800.0, 600.0, 0, false, &old, &none, &none, 0, "", None, true);
                let after = match_normalized_tree(&doc.root, &doc.stylesheet,
                    800.0, 600.0, 0, false, &new, &none, &none, 0, "", None, true);
                let mut expected_dirty = doc.root.clone();
                let changed = mark_changed_match_subjects(&mut expected_dirty, &before, &after);
                let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
                assert_eq!(prepared.changed(), changed, "{css} {from:?}->{to:?}");
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected_dirty));
                let mut expected = doc.root.clone();
                crate::layout::block::unwrap_all_anonymous_blocks(&mut expected);
                crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
                    &mut expected, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                    0, false, &new, 0, "", 0);
                prepared.apply(&mut doc, 16.0, 800.0, 600.0, &new);
                let mut actual = doc.root.clone();
                crate::layout::block::unwrap_all_anonymous_blocks(&mut actual);
                let styles = |root: &WebCore| {
                    let mut result = Vec::new();
                    Document::walk_all(root, &mut |node| {
                        if !is_layout_fragment(node) {
                            result.push((node.node_id, node.tag.clone(), node.style.clone()));
                        }
                    });
                    result
                };
                let actual_styles = styles(&actual);
                let expected_styles = styles(&expected);
                assert_eq!(actual_styles.len(), expected_styles.len(),
                    "canonical node count {css} {from:?}->{to:?}");
                for ((actual_id, actual_tag, actual_style), (expected_id, expected_tag, expected_style))
                    in actual_styles.iter().zip(&expected_styles) {
                    assert_eq!((actual_id, actual_tag), (expected_id, expected_tag),
                        "canonical node order {css} {from:?}->{to:?}");
                    assert_eq!(actual_style.as_ref(), expected_style.as_ref(),
                        "first differing style node={actual_id} tag={actual_tag} {css} {from:?}->{to:?}");
                }
            }
        }
    }

    #[test]
    fn stable_native_hover_pseudos_match_canonical_styles_after_mutation_with_bounded_work() {
        let mut html = String::from("<main>");
        for row in 0..128 {
            html.push_str(&format!("<section><input class=input id=a{row} placeholder=Search><label class=label id=l{row}><b>Inherited</b></label></section>"));
        }
        html.push_str("</main>");
        for pseudo in ["checked", "indeterminate", "placeholder-shown", "blank",
            "autofill", "required", "optional"] {
            for relation in ["", " + .label", " ~ .label"] {
                let css = format!(".input:{pseudo}:hover{relation}{{color:red;font-size:23px}}");
                let mut doc = crate::parse_html(&html);
                doc.stylesheet = Stylesheet::default();
                doc.stylesheet.parse_and_add_author(&css);
                doc.stylesheet.rebuild_index();
                doc.viewport_w = 800.0;
                doc.viewport_h = 600.0;
                let input = doc.get_element_by_id("a0").unwrap();
                let label = doc.get_element_by_id("l0").unwrap();
                let subset = doc.stylesheet.cached_hover_state_subset();
                let classification = hover_probe_classification(&subset);
                if relation.is_empty() {
                    assert_eq!(classification.local.len(), subset.rules.len(), "{css}");
                } else {
                    assert!(classification.forward_siblings, "{css}");
                }
                // Native-state updates have their own canonical style turn.
                // Keep the same document and prepared sheet across mutations;
                // only the subsequent hover probe is allowed to skip work.
                for enabled in [false, true, false] {
                    let node = doc.find_webcore_mut(input).unwrap();
                    match pseudo {
                        "checked" => {
                            node.attributes.insert("type", "checkbox");
                            node.attributes.insert("checked", String::new());
                            node.checkedness = enabled;
                        }
                        "indeterminate" => {
                            node.attributes.insert("type", "checkbox");
                            node.data.insert("indeterminate".into(), enabled.to_string());
                        }
                        "placeholder-shown" | "blank" => {
                            node.attributes.insert("value", "markup-value");
                            node.value_state = Some(if enabled { String::new() } else { "live-value".into() });
                        }
                        "autofill" => node.autofilled = enabled,
                        "required" | "optional" => {
                            if enabled == (pseudo == "required") {
                                node.attributes.insert("required", String::new());
                            } else { node.attributes.remove("required"); }
                        }
                        _ => unreachable!(),
                    }
                    assert!(std::sync::Arc::ptr_eq(&classification,
                        &hover_probe_classification(&doc.stylesheet.cached_hover_state_subset())));
                    for (from, to) in [(label, input), (input, label)] {
                        let old = build_hover_chain(&doc.root, from);
                        let new = build_hover_chain(&doc.root, to);
                        // The full-tree oracle must retain live sibling state:
                        // serial sibling records do not carry autofilled/value state.
                        let none = HashSet::new();
                        crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                            &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                            0, false, &old, &none, &none, 0, "");
                        clear_probe_dirty_state(&mut doc.root);
                        let (full, bounded) = assert_hover_footprint_parity(
                            &doc.root, &doc.stylesheet, &old, &new, 0);
                        assert!(full >= 128 && bounded <= 2 && bounded * 32 < full,
                            "{css} enabled={enabled}: full={full} bounded={bounded}");
                        let before = match_normalized_tree(&doc.root, &doc.stylesheet,
                            800.0, 600.0, 0, false, &old, &none, &none, 0, "", None, true);
                        let after = match_normalized_tree(&doc.root, &doc.stylesheet,
                            800.0, 600.0, 0, false, &new, &none, &none, 0, "", None, true);
                        let mut expected_dirty = doc.root.clone();
                        let changed = mark_changed_match_subjects(&mut expected_dirty, &before, &after);
                        assert_eq!(changed, enabled, "canonical native state {css} enabled={enabled}");
                        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
                        assert_eq!(prepared.changed(), changed, "{css} enabled={enabled}");
                        assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected_dirty));
                        let mut expected = doc.root.clone();
                        crate::layout::block::unwrap_all_anonymous_blocks(&mut expected);
                        crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                            &mut expected, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                            0, false, &new, &none, &none, 0, "");
                        let subject = if relation.is_empty() { input } else { label };
                        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
                            if node.node_id == id { return Some(node); }
                            node.children.iter().find_map(|child| find(child, id))
                        }
                        let expected_subject = find(&expected, subject).unwrap();
                        let rule_applied = enabled && to == input;
                        assert_eq!(expected_subject.style.text.color,
                            if rule_applied { Color::rgb(255, 0, 0) } else { Color::BLACK },
                            "canonical color {css} enabled={enabled} to={to}");
                        assert_eq!(expected_subject.style.font.font_size, CssLength::Px(
                            if rule_applied { 23.0 } else { 16.0 }),
                            "canonical font {css} enabled={enabled} to={to}");
                        prepared.apply(&mut doc, 16.0, 800.0, 600.0, &new);
                        let mut actual = doc.root.clone();
                        crate::layout::block::unwrap_all_anonymous_blocks(&mut actual);
                        fn assert_styles(actual: &WebCore, expected: &WebCore, css: &str, enabled: bool) {
                            assert_eq!((actual.node_id, &actual.tag), (expected.node_id, &expected.tag));
                            if actual.style.as_ref() != expected.style.as_ref() {
                                let actual_debug = format!("{:#?}", actual.style);
                                let expected_debug = format!("{:#?}", expected.style);
                                let actual_lines: Vec<_> = actual_debug.lines().collect();
                                let expected_lines: Vec<_> = expected_debug.lines().collect();
                                let differences: Vec<_> = (0..actual_lines.len().max(expected_lines.len()))
                                    .filter(|&i| actual_lines.get(i) != expected_lines.get(i))
                                    .take(12).map(|i| (i, actual_lines.get(i.saturating_sub(1)),
                                        actual_lines.get(i), expected_lines.get(i))).collect();
                                panic!("exact style mismatch node={} tag={} {css} enabled={enabled}: {differences:?}",
                                    actual.node_id, actual.tag);
                            }
                            assert_eq!(actual.children.len(), expected.children.len());
                            for (actual, expected) in actual.children.iter().zip(&expected.children) {
                                assert_styles(actual, expected, css, enabled);
                            }
                        }
                        assert_styles(&actual, &expected, &css, enabled);
                    }
                }
            }
        }
    }

    #[test]
    fn bounded_hover_pseudo_slots_preserve_generated_boxes_and_skip_normalization() {
        let mut html = String::from("<main>");
        for row in 0..128 {
            html.push_str(&format!("<div class=owner id=a{row} data-label=Badge{row}><span>Child</span></div>"));
        }
        html.push_str("</main>");
        let mut doc = crate::parse_html(&html);
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".owner{font-size:16px;color:black}.owner::before{content:attr(data-label);display:none}.owner::after{content:'After';display:none}.owner:hover::before{display:inline-block;color:red;font-size:23px}.owner:hover::after{display:inline-block;color:blue}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        let none = HashSet::new();
        crate::css::cascade_parallel::apply_cascade_parallel_with_active(
            &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
            0, false, &none, &none, &none, 0, "");
        let a = doc.get_element_by_id("a0").unwrap();
        let b = doc.get_element_by_id("a1").unwrap();
        // A formatting wrapper outside either owner's hover chain proves that
        // direct probing skips a normalization that the old classifier needed.
        let owner = doc.find_webcore_mut(a).unwrap();
        let child = owner.children.iter_mut().find(|child| child.tag == "span").unwrap();
        let mut fragment = WebCore::new("anonymous-block");
        fragment.children = std::mem::take(&mut child.children);
        child.children.push(fragment);
        doc.rebuild_node_index();
        assert!(has_layout_fragments(&doc.root));
        let sheet = doc.stylesheet.cached_hover_state_subset();
        assert!(!context_free_probe_sheet(&sheet), "native-state classification remains unchanged");
        assert!(normalized_match_tree(&doc.root, &sheet, true).is_some(),
            "the old non-pseudo proof requires normalization for this formatting wrapper");
        let classification = hover_probe_classification(&sheet);
        assert!(classification.context_free);
        assert_eq!(classification.local.len(), sheet.rules.len());
        fn exact_tree(actual: &WebCore, expected: &WebCore) {
            // Independent canonical creation allocates distinct synthetic IDs.
            // Authored identities and all generated content/topology stay exact.
            if matches!(actual.tag.as_str(), "::before" | "::after") {
                assert_ne!(actual.node_id, 0);
                assert_ne!(expected.node_id, 0);
            } else { assert_eq!(actual.node_id, expected.node_id); }
            assert_eq!((&actual.tag, &actual.text, &actual.attributes),
                (&expected.tag, &expected.text, &expected.attributes));
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "node={} tag={}", actual.node_id, actual.tag);
            assert_eq!(actual.children.len(), expected.children.len(), "node={}", actual.node_id);
            for (actual, expected) in actual.children.iter().zip(&expected.children) {
                exact_tree(actual, expected);
            }
        }
        let mut previous = 0;
        for target in [a, b, 0, a, 0] {
            let old = build_hover_chain(&doc.root, previous);
            let new = build_hover_chain(&doc.root, target);
            let affected: HashSet<_> = old.symmetric_difference(&new).copied().collect();
            clear_probe_dirty_state(&mut doc.root);
            let before = match_normalized_tree(&doc.root, &sheet, 800.0, 600.0,
                0, false, &old, &none, &none, 0, "", None, false);
            let after = match_normalized_tree(&doc.root, &sheet, 800.0, 600.0,
                0, false, &new, &none, &none, 0, "", None, false);
            for (hover, oracle) in [(&old, &before), (&new, &after)] {
                LOCAL_STATE_PROBE_MATCHER_CALLS.with(|count| count.set(0));
                let bounded = local_state_matches(&doc, &sheet, &affected, hover, &none, &none).unwrap();
                let matcher_calls = LOCAL_STATE_PROBE_MATCHER_CALLS.with(|count| count.get());
                assert!(oracle.len() >= 128 && bounded.len() <= affected.len()
                    && matcher_calls > 0 && matcher_calls <= 2 && matcher_calls * 32 < oracle.len(),
                    "full={} entries={} matcher_calls={matcher_calls} affected={}",
                    oracle.len(), bounded.len(), affected.len());
                for (id, sets) in &bounded {
                    assert!(match_sets_equal(sets, &oracle[id]), "exact pseudo slots node={id}");
                }
            }
            for (id, sets) in &before {
                if !affected.contains(id) { assert!(match_sets_equal(sets, &after[id])); }
            }
            let mut dirty_oracle = doc.root.clone();
            let changed = mark_changed_match_subjects(&mut dirty_oracle, &before, &after);
            LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.set(0));
            LOCAL_STATE_PROBE_MATCHER_CALLS.with(|count| count.set(0));
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            assert_eq!(prepared.changed(), changed);
            assert!(prepared.normalized.is_none(), "eligible local pseudo rules must not normalize");
            let subjects = LOCAL_STATE_PROBE_SUBJECTS.with(|count| count.get());
            assert!(subjects > 0 && subjects <= affected.len() * 2 && subjects <= 16);
            let matcher_calls = LOCAL_STATE_PROBE_MATCHER_CALLS.with(|count| count.get());
            assert!(matcher_calls > 0 && matcher_calls <= 4
                && matcher_calls * 32 < before.len() + after.len());
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&dirty_oracle));
            let mut expected = doc.root.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut expected);
            crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                &mut expected, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                0, false, &new, &none, &none, 0, "");
            prepared.apply(&mut doc, 16.0, 800.0, 600.0, &new);
            doc.rebuild_node_index();
            let mut actual = doc.root.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut actual);
            exact_tree(&actual, &expected);
            for id in [a, b] {
                let owner = doc.get_node(id).unwrap();
                for tag in ["::before", "::after"] {
                    assert_eq!(owner.children.iter().any(|child| child.tag == tag), id == target,
                        "generated {tag} owner={id} target={target}");
                }
            }
            previous = target;
        }
    }

    #[test]
    fn bounded_hover_pseudo_slots_preserve_contextual_subject_deltas() {
        let mut html = String::from("<main>");
        for row in 0..128 {
            html.push_str(&format!("<section><div class=owner id=a{row}><span class=child>Child</span></div><div class=next>Next</div></section>"));
        }
        html.push_str("</main>");
        let doc = crate::parse_html(&html);
        let a = doc.get_element_by_id("a0").unwrap();
        let b = doc.get_element_by_id("a1").unwrap();
        for css in [".owner:hover > .child::before{color:red}",
            ".owner:hover + .next::after{color:blue}",
            ".owner:hover ~ .next::before{color:red}"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert!(!ancestor_hover_probe_rules(&sheet).is_empty()
                || !forward_sibling_hover_probe_rules(&sheet).is_empty());
            for (from, to) in [(0, a), (a, b), (b, 0)] {
                let old = build_hover_chain(&doc.root, from);
                let new = build_hover_chain(&doc.root, to);
                let (full, bounded) = assert_hover_footprint_parity(&doc.root, &sheet, &old, &new, 0);
                assert!(full >= 128 && bounded <= 4 && bounded * 32 < full,
                    "{css} full={full} bounded={bounded}");
            }
        }
    }

    #[test]
    fn bounded_hover_pseudo_slots_keep_native_content_counter_and_context_fallbacks() {
        for css in [
            ".owner:hover::before{content:'New'}",
            ".owner:hover::after{counter-increment:item!important}",
            ".owner:hover::before{counter-reset:item}",
            ".owner:hover::after{counter-set:item 2}",
            ".owner:hover::marker{color:red}",
            ".owner:nth-child(2):hover::before{color:red}",
            ".owner:has(.child:hover)::after{color:red}",
            "@scope (main){.owner:hover::before{color:red}}",
            "@container (min-width:100px){.owner:hover::after{color:red}}",
            "slot:hover::slotted(.owner){color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(local_state_probe_rules(&sheet, "hover").is_empty(), "{css}");
            assert!(ancestor_hover_probe_rules(&sheet).is_empty(), "{css}");
            assert!(forward_sibling_hover_probe_rules(&sheet).is_empty(), "{css}");
            assert!(!hover_probe_classification(&std::sync::Arc::new(sheet)).context_free, "{css}");
        }
        for (state, css) in [
            ("focus", ".owner:focus::before{color:red}"),
            ("active", ".owner:active::after{color:red}"),
            ("value", ".owner:placeholder-shown::before{color:red}"),
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(local_state_probe_rules(&sheet, state).is_empty());
            assert!(!context_free_probe_sheet(&sheet));
        }
    }

    #[test]
    fn stable_native_hover_pseudos_keep_contextual_and_relational_fallbacks() {
        for css in [
            ".input:checked:hover ~ .label:nth-child(2){color:red}",
            ".input:checked:hover ~ .label:has(.child:hover){color:red}",
            ":is(.input:checked:hover + .label) .child{color:red}",
            "@scope (main){.input:checked:hover ~ .label{color:red}}",
            "@container (min-width:100px){.input:checked:hover ~ .label{color:red}}",
            ".input:valid:hover ~ .label{color:red}",
            ".input:default:hover ~ .label{color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(forward_sibling_hover_probe_rules(&sheet).is_empty(), "{css}");
            assert!(!context_free_probe_sheet(&sheet), "{css}");
        }
        assert!(!hover_probe_unchanged_pseudo("valid"));
        assert!(!hover_probe_unchanged_pseudo("default"));
    }

    #[test]
    fn forward_sibling_hover_bounds_keep_unsupported_rules_and_descendant_only_footprint() {
        for css in [
            ".input:hover ~ .label:has(.child:hover){color:red}",
            ".input:hover ~ .label:nth-child(2){color:red}",
            ":is(.input:hover + .label) .child{color:red}",
            ".input:hover || .label{color:red}",
            "@scope (main){.input:hover ~ .label{color:red}}",
            "@container (min-width:100px){.input:hover ~ .label{color:red}}",
            ".input:hover ~ .label::marker{color:red}",
            ".input:hover ~ .label{content:'x'}",
            ".input:hover ~ .label{counter-increment:x}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(forward_sibling_hover_probe_rules(&sheet).is_empty(), "{css}");
        }
        let mut mixed = Stylesheet::default();
        mixed.parse_and_add_author(".input:hover ~ .label,.input:hover ~ .label:nth-child(2){color:red}");
        let classified = forward_sibling_hover_probe_rules(&mixed);
        let has_positional = |selector: &CssSelector| selector.parts.iter().any(|part| match part {
            SelectorPart::Nth { .. } | SelectorPart::NthFiltered { .. } => true,
            SelectorPart::PseudoClass(name) => name.starts_with("nth-"),
            _ => false,
        });
        assert!(mixed.rules.iter().any(|rule| rule.selectors.iter().any(has_positional)),
            "parsed mixed fixture must retain the unsafe positional branch");
        for (index, rule) in mixed.rules.iter().enumerate() {
            assert_eq!(classified.contains(&index), !rule.selectors.iter().any(has_positional),
                "parsed mixed list must never admit its unsafe branch");
        }
        mixed.rules[0].selectors = vec![parse_selector(".input:hover ~ .label"),
            parse_selector(".input:hover ~ .label:nth-child(2)")];
        assert!(!forward_sibling_hover_probe_rules(&mixed).contains(&0),
            "one rule with an unsupported alternative must stay unbounded");
        for css in [
            ".row.selected + .row .action{color:red}",
            ".row + .row:hover .action{color:red}",
            ".row:hover .action,.row.selected + .row .action{color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(forward_sibling_hover_probe_rules(&sheet).is_empty(), "{css}");
            let classification = hover_probe_classification(&std::sync::Arc::new(sheet));
            assert!(!classification.forward_siblings, "{css}");
        }
        let mut doc = crate::parse_html("<main><div class=owner id=a><b id=child></b></div><div id=following><b id=later></b></div></main>");
        doc.stylesheet.parse_and_add_author(".owner:hover b{color:red}");
        let classification = hover_probe_classification(&doc.stylesheet.cached_hover_state_subset());
        assert!(!classification.forward_siblings);
        let anchors = [doc.get_element_by_id("a").unwrap()].into_iter().collect();
        let descendants = hover_descendant_subjects(&doc.root, &anchors);
        assert!(descendants.contains(&doc.get_element_by_id("child").unwrap()));
        assert!(!descendants.contains(&doc.get_element_by_id("following").unwrap()));
        assert!(!descendants.contains(&doc.get_element_by_id("later").unwrap()));
    }

    #[test]
    fn ancestor_hover_bounds_match_full_normalization_for_nested_and_unchanged_owners() {
        let mut html = "<main><section class=owner id=left><i class=item id=outeritem></i><div class=nested id=nested><i class=item id=a></i><i class=item id=b></i></div></section><section class=owner id=right><i class=item id=c></i></section>".to_string();
        for _ in 0..512 { html.push_str("<section class=owner><i class=item>Unrelated</i></section>"); }
        html.push_str("</main>");
        let mut doc = crate::parse_html(&html);
        let nested = doc.get_element_by_id("nested").unwrap();
        let node = doc.get_box_by_id_mut(nested).unwrap();
        let mut anonymous = WebCore::new("anonymous-block");
        anonymous.children = std::mem::take(&mut node.children);
        node.children.push(anonymous);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".owner:hover .item{color:red}.owner:hover > .item{background:blue}.owner:hover .nested:hover > .item{font-weight:700}");
        sheet.rebuild_index();
        assert_eq!(ancestor_hover_probe_rules(&sheet).len(), 3);
        for (old, new, unchanged) in [("a", "c", false), ("outeritem", "a", false), ("a", "b", true)] {
            let old = build_hover_chain(&doc.root, doc.get_element_by_id(old).unwrap());
            let new = build_hover_chain(&doc.root, doc.get_element_by_id(new).unwrap());
            let (full, bounded) = assert_ancestor_hover_probe_parity(&doc.root, &sheet, &old, &new);
            assert!(full > 512 && bounded < 8, "full={full} bounded={bounded}");
            if unchanged { assert_eq!(bounded, 0, "unchanged owner hover cannot change descendants"); }
        }
    }

    #[test]
    fn ancestor_hover_bounds_keep_sibling_relational_functional_and_scoped_fallbacks() {
        let doc = crate::parse_html("<main><section class=owner><i class=item id=a></i><i class=item id=b></i></section><section class=owner><i class=item id=c></i></section></main>");
        let old = build_hover_chain(&doc.root, doc.get_element_by_id("a").unwrap());
        let new = build_hover_chain(&doc.root, doc.get_element_by_id("c").unwrap());
        for css in [
            ".owner:has(.item:hover) .item{color:red}",
            ":is(.owner:hover + .owner) .item{color:red}",
            ".owner:hover .item:hover{color:red}",
            ".owner:hover .item:nth-child(2){color:red}",
            "@scope (main){.owner:hover .item{color:red}}",
            "@container (min-width:100px){.owner:hover .item{color:red}}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(ancestor_hover_probe_rules(&sheet).is_empty(), "{css}");
            let (full, bounded) = assert_ancestor_hover_probe_parity(&doc.root, &sheet, &old, &new);
            assert_eq!(full, bounded, "{css}");
        }
    }

    #[test]
    fn compound_ancestor_hover_bounds_match_full_universal_subject_probes() {
        let mut html = String::from("<main>");
        for row in 0..256 {
            html.push_str(&format!("<section class=owner><a id=a{row} href='/item'><b id=b{row}>Item</b></a></section>"));
        }
        html.push_str("</main>");
        let doc = crate::parse_html(&html);
        for css in [
            ".owner a:any-link:hover *{color:red}",
            ".owner:is(:hover,:focus-within) *{color:red}",
            ".owner:where(:hover,:focus-within) *{color:red}",
            ".owner:not(:not(:hover)) *{color:red}",
            ".owner:is(:hover,:focus-within) a:not(:disabled) *{color:red}",
            ".owner:has(a):is(:hover,:focus-within) *{color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert_eq!(ancestor_hover_probe_rules(&sheet).len(), 1, "{css}");
            for (from, to) in [("b0", "b1"), ("a0", "b0"), ("b1", "b0")] {
                let old = build_hover_chain(&doc.root, doc.get_element_by_id(from).unwrap());
                let new = build_hover_chain(&doc.root, doc.get_element_by_id(to).unwrap());
                for focused in [0, doc.get_element_by_id("a0").unwrap(), doc.get_element_by_id("a2").unwrap()] {
                    let (full, bounded) = assert_ancestor_hover_probe_parity_with_focus(
                        &doc.root, &sheet, &old, &new, focused);
                    assert!(full > 256 && bounded < 8, "{css}: full={full} bounded={bounded}");
                }
            }
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("a:hover:not(:disabled){color:red}");
        assert_eq!(local_state_probe_rules(&sheet, "hover").len(), 1);
        assert!(local_state_probe_rules(&sheet, "value").is_empty());
    }

    #[test]
    fn static_has_hover_bounds_prune_rows_with_full_match_delta_parity() {
        let mut html = "<main>".to_string();
        for row in 0..256 {
            html.push_str(&format!("<section class='row selected' id=r{row}><i class=badge></i><span class=action id=a{row}><b class=label id=l{row}>Action</b></span></section>"));
        }
        html.push_str("</main>");
        let mut doc = crate::parse_html(&html);
        let row = doc.get_element_by_id("r0").unwrap();
        let node = doc.find_webcore_mut(row).unwrap();
        let mut fragment = WebCore::new("anonymous-block");
        fragment.children = std::mem::take(&mut node.children);
        node.children.push(fragment);
        doc.rebuild_node_index();
        for css in [
            ".row:hover:has(.badge) > .action{color:red}",
            ".row:has(> .badge):hover .action{color:red}",
            ".row.selected:has(.badge) > .action,.row:hover:has(.badge) > .action{color:red}",
            ".row:hover .action:has(.label){color:red}",
            ".row:hover:has(.badge) .action,.row.selected + .row .action{color:red}",
            ".row:has(.badge):hover{background:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            let rule_count = sheet.rules.len();
            assert!(rule_count > 0, "{css}");
            let local = local_state_probe_rules(&sheet, "hover");
            let ancestor = ancestor_hover_probe_rules(&sheet);
            assert_eq!(local.union(&ancestor).count(), rule_count,
                "every parsed rule must retain a proven hover bound: {css}");
            assert!(!context_free_probe_sheet(&sheet), "static :has still needs the real tree");
            for (from, to) in [("a0", "a1"), ("a0", "l0")] {
                let old = build_hover_chain(&doc.root, doc.get_element_by_id(from).unwrap());
                let new = build_hover_chain(&doc.root, doc.get_element_by_id(to).unwrap());
                let (full, bounded) = assert_ancestor_hover_probe_parity(&doc.root, &sheet, &old, &new);
                assert!(full >= 256 && bounded < 8, "{css}: full={full} bounded={bounded}");
                doc.stylesheet = sheet.clone();
                doc.viewport_w = 800.0;
                doc.viewport_h = 600.0;
                clear_probe_dirty_state(&mut doc.root);
                let (before, after) = {
                    let mut canonical = matching_tree_snapshot(&doc.root);
                    crate::layout::block::unwrap_all_anonymous_blocks(&mut canonical);
                    let reference = crate::css::cascade_parallel::prepare_cascade_match(
                        &canonical, &sheet, 800.0, 600.0, None, true);
                    let none = HashSet::new();
                    (reference.matches(0, false, &old, &none, &none, 0, ""),
                        reference.matches(0, false, &new, &none, &none, 0, ""))
                };
                let mut expected = doc.root.clone();
                let expected_changed = mark_changed_match_subjects(&mut expected, &before, &after);
                assert_eq!(mark_hover_match_changes(&mut doc, &old, &new), expected_changed, "{css}");
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected), "{css}");
            }
        }
    }

    #[test]
    fn hover_dependent_has_keeps_unbounded_relational_probe() {
        for css in [
            ".row:has(.badge:hover) > .action{color:red}",
            ".row:hover:has(:not(.badge:hover)) > .action{color:red}",
            ".row:hover:has(:is(.badge:hover,.label)) > .action{color:red}",
            ".row:hover:has(.badge) + .row .action{color:red}",
            "@scope (main){.row:hover:has(.badge) > .action{color:red}}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(local_state_probe_rules(&sheet, "hover").is_empty(), "{css}");
            assert!(ancestor_hover_probe_rules(&sheet).is_empty(), "{css}");
        }
    }

    #[test]
    fn ancestor_hover_bounds_preserve_dirty_subjects_and_inherited_recascade() {
        let mut doc = crate::parse_html("<main><section class=owner><div class=item id=a><b id=inherit_a>Inherited</b></div></section><section class=owner><div class=item id=b><b id=inherit_b>Inherited</b></div></section></main>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".owner:hover .item{color:red;font-size:23px}");
        doc.stylesheet.rebuild_index();
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let old = build_hover_chain(&doc.root, a);
        let new = build_hover_chain(&doc.root, b);
        crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
            &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
            0, false, &old, 0, "", 0);
        clear_probe_dirty_state(&mut doc.root);
        let none = HashSet::new();
        let before = match_normalized_tree(&doc.root, &doc.stylesheet, 800.0, 600.0,
            0, false, &old, &none, &none, 0, "", None, true);
        let after = match_normalized_tree(&doc.root, &doc.stylesheet, 800.0, 600.0,
            0, false, &new, &none, &none, 0, "", None, true);
        let mut expected_dirty = doc.root.clone();
        mark_changed_match_subjects(&mut expected_dirty, &before, &after);
        mark_hover_match_changes(&mut doc, &old, &new);
        assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected_dirty));
        let mut expected = doc.root.clone();
        crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
            &mut expected, &doc.stylesheet, None, 16.0, 800.0, 600.0,
            0, false, &new, 0, "", 0);
        apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
            None, 16.0, 800.0, 600.0, 0, false, &new, 0, 0, "", &INACTIVE_SELECTOR_STATE);
        let styles = |root: &WebCore| {
            let mut result = Vec::new();
            Document::walk_all(root, &mut |node| result.push((node.node_id, format!("{:?}", node.style))));
            result
        };
        assert_eq!(styles(&doc.root), styles(&expected));
    }

    fn matching_snapshot_fixture() -> Document {
        let mut doc = crate::parse_html("<section id=row class=row><label id=label>Label</label><input id=edit required placeholder=Search><span class=result>Result</span><div id=host><span slot=content>Slotted</span></div><svg viewBox='0 0 20 10'><text x=1 y=8>SVG</text></svg></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".row > input:nth-child(2):focus{color:red}label:has(+ input:checked){color:blue}.row:has(input:invalid) > .result{background:red}input:not(:placeholder-shown) ~ .result{color:green}input:focus::before{content:'focus'}@scope (.row){input:focus{border-color:blue}}");
        doc.stylesheet.rebuild_index();
        let host = doc.get_element_by_id("host").unwrap();
        let host = doc.find_webcore_mut(host).unwrap();
        host.attach_shadow(ShadowMode::Closed, "<div class=shadow><slot name=content></slot></div>");
        let shadow = host.shadow_root.as_mut().unwrap();
        shadow.delegates_focus = true;
        shadow.clonable = true;
        shadow.serializable = true;
        shadow.adopted_stylesheets.push(3);
        host.resolve_slots(400.0, 300.0);
        let row = doc.get_element_by_id("row").unwrap();
        let row = doc.find_webcore_mut(row).unwrap();
        let mut fragment = WebCore::new("anonymous-table-cell");
        fragment.node_id = 0;
        fragment.children = std::mem::take(&mut row.children);
        let mut outer = WebCore::new("anonymous-block");
        outer.node_id = 0;
        outer.children.push(fragment);
        row.children.push(outer);
        Document::walk_all_mut(&mut doc.root, &mut |node| {
            node.layout.line_cache.push(LayoutLine {
                width: 42.0, height: 19.0, char_x: vec![0.0, 21.0, 42.0],
                char_x_key: 1357, ..LayoutLine::default()
            });
            node.layout.inline_runs.push(InlineRun {
                text_offset: 0, length: 2, style: node.style.as_ref().clone(),
                path: vec![0, 1], metrics: Some(InlineRunMetrics {
                    font_size: 16.0, ascent: 14.0, line_height: 19.0,
                    letter_spacing: 0.0, word_spacing: 0.0,
                }),
            });
            node.layout.box_fragments.push(Rect::new(1.0, 2.0, 3.0, 4.0));
            node.layout.cached_intrinsic_w.set(123.0);
            node.media_current_time = 3.5;
            node.media_muted = true;
            node.component_width = 77.0;
            node.data.insert("snapshot-test".into(), "retained".into());
        });
        doc.rebuild_node_index();
        let pixels = std::sync::Arc::new(vec![255, 128, 64, 255]);
        doc.root.image_data = Some(pixels.clone());
        doc.root.bg_image_data = Some(pixels.clone());
        doc.root.additional_bg_images.push(Some(crate::types::DecodedBackgroundImage {
            data: pixels.clone(), width: 1, height: 1, ratio_only: false, resolution: 1.0,
        }));
        let mut masks = crate::types::DecodedMaskImages::default();
        masks.set(0, crate::types::DecodedMaskImage {
            data: pixels.clone(), width: 1, height: 1, resolution: 1.0,
        });
        doc.root.mask_images = Some(std::sync::Arc::new(masks));
        doc.root.animated_image = Some(crate::html::AnimatedImage {
            intrinsic_width: 1, intrinsic_height: 1, width: 1, height: 1,
            frames: vec![crate::html::AnimatedImageFrame { pixels, duration_ms: 40 }],
            source_bytes: Some(std::sync::Arc::new(vec![1, 2, 3])),
            fully_decoded: true, pending_decode: None, _live: Default::default(),
        });
        doc.root.matched_rules.push(crate::types::MatchedRule {
            selector: ".row:has(input:focus)".into(),
            declarations: vec![("color".into(), "red".into())],
            specificity: 20, source: "fixture".into(), layer: String::new(), layer_rank: 0,
        });
        doc
    }

    #[test]
    fn matching_snapshot_preserves_selector_state_and_live_render_payloads() {
        let doc = matching_snapshot_fixture();
        let live_before = format!("{:?}", doc.root);
        let mut pointers = Vec::new();
        Document::walk_all(&doc.root, &mut |node| pointers.push((
            node.layout.line_cache.as_ptr(), node.layout.inline_runs.as_ptr(),
            node.layout.line_cache[0].char_x.as_ptr(), node.layout.box_fragments.as_ptr(),
        )));
        let snapshot = matching_tree_snapshot_counted(&doc.root, &mut None, false);
        let mut reference = doc.root.clone();
        Document::walk_all_mut(&mut reference, &mut |node| {
            node.layout = LayoutBox::default();
            node.svg_document = None;
            node.matched_rules.clear();
            node.animated_image = None;
            node.image_data = None;
            node.bg_image_data = None;
            node.additional_bg_images.clear();
            node.mask_images = None;
        });
        assert!(format!("{snapshot:?}") == format!("{reference:?}"),
            "matching snapshot must differ only in layout and the explicit render omission set");
        Document::walk_all(&snapshot, &mut |node| {
            assert!(node.layout.line_cache.is_empty());
            assert!(node.layout.inline_runs.is_empty());
            assert!(node.layout.box_fragments.is_empty());
        });
        let mut after = Vec::new();
        Document::walk_all(&doc.root, &mut |node| after.push((
            node.layout.line_cache.as_ptr(), node.layout.inline_runs.as_ptr(),
            node.layout.line_cache[0].char_x.as_ptr(), node.layout.box_fragments.as_ptr(),
        )));
        assert_eq!(pointers, after);
        assert!(live_before == format!("{:?}", doc.root), "live tree/cache contents changed");
    }

    fn borrowed_hover_probe_fixture() -> Document {
        borrowed_hover_probe_fixture_with_extension(false)
    }

    fn borrowed_hover_probe_fixture_with_extension(extension: bool) -> Document {
        borrowed_hover_probe_fixture_with_alias(extension, false)
    }

    fn borrowed_hover_probe_fixture_with_alias(extension: bool, alias: bool) -> Document {
        let mut html = String::from("<main id=main>");
        for row in 0..8 {
            html.push_str(&format!("<div class=owner id=o{row}><input id=i{row} type=checkbox checked><!--comment--><span class=child id=c{row}></span><textarea id=t{row} dir=auto required>\u{0627}</textarea><span class=blank><!--only comment--></span><span class=text> </span>"));
            if alias {
                html.push_str(&format!("<a class=CfR4cc id=link{row} href='#c0'></a><span class=CfR4cc id=plain{row}></span>"));
            }
            html.push_str("</div>");
        }
        if extension {
            html.push_str("<div id=extension data-lastpass-root style='position:absolute;top:0;left:0;height:0;width:0;display:initial'><template shadowrootmode=closed><div style='position:absolute;height:100vh;width:100vw;max-height:0;max-width:280px'><iframe data-lastpass-infield=true src='chrome-extension://example/webclient-infield.html'></iframe></div></template></div>");
        }
        html.push_str("</main>");
        let mut doc = crate::parse_html(&html);
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author("body{margin:0}main{display:block}.owner{display:block;position:relative;width:160px;height:32px;background:white}.child{display:block;width:36px;height:12px;background:black}input,textarea,.blank,.text{display:none}.owner::before{content:'';display:none}.owner:nth-child(2n+1):hover>.child:nth-child(2){background:red}.owner:has(>input:checked):hover>.child:nth-child(2 of :is(input,.child,textarea)){background:blue!important}.owner:hover+.owner>.child{background:green}.owner:hover~.owner>.child{border:1px solid purple}.owner:hover::before{display:block;position:absolute;left:60px;top:0;width:9px;height:9px;background:orange}.owner:focus-within:hover>.child{outline:1px solid yellow}.owner:target-within:hover>.child{opacity:.8}.owner:hover textarea:dir(rtl){color:red}.owner:hover>.blank:empty{color:blue}.owner:hover>.text:empty{color:green}.owner:hover:has(>textarea:invalid){border-color:red}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 240.0;
        doc.viewport_h = 180.0;
        doc.base_url = "https://example.test/#c0".into();
        doc.stylesheet.parse_and_add_author(".owner input:enabled:not(:checked):hover{color:orange}.owner input:disabled:hover{color:purple}.owner input:focus:hover{background:yellow}.owner input:focus-visible:hover{border-color:red}.owner:has(>input:enabled:not(:checked)):hover>.child{outline-color:pink}");
        if alias {
            doc.stylesheet.parse_and_add_author(".CfR4cc{display:block;width:18px;height:6px;background:black}.CfR4cc:is(:-webkit-any-link,:visited,:hover,:active){text-decoration:none;color:inherit}.CfR4cc:any-link:hover{background:blue}.CfR4cc:not(:-webkit-any-link):hover{background:purple}.owner:hover>.CfR4cc{opacity:.8}.CfR4cc:is(:-webkit-any-link,:visited,:hover,:active)::before{content:'';position:absolute;left:100px;top:0;width:3px;height:3px;background:orange}.CfR4cc:hover::-webkit-scrollbar-thumb{background:yellow}.CfR4cc::-webkit-scrollbar-track:hover{background:yellow}.CfR4cc:hover::-webkit-scrollbar{display:none}");
            assert!(doc.stylesheet.rules.iter().all(|rule| !rule.original_selector.contains("-webkit-scrollbar-thumb")
                && !rule.original_selector.contains("-webkit-scrollbar-track")), "invalid scrollbar rules must remain discarded");
        }
        doc.stylesheet.rebuild_index();
        doc.focused_box = doc.get_element_by_id("i0").unwrap();
        doc.find_webcore_mut(doc.focused_box).unwrap().checkedness = false;
        let disabled = doc.get_element_by_id("i1").unwrap();
        doc.find_webcore_mut(disabled).unwrap().attributes.insert("disabled", "");
        let none = HashSet::new();
        let focus = build_hover_chain(&doc.root, doc.focused_box);
        let target = doc.fragment_target_id();
        crate::css::cascade_parallel::apply_cascade_parallel_with_active(
            &mut doc.root, &doc.stylesheet, None, 16.0, 240.0, 180.0,
            doc.focused_box, false, &none, &focus, &none, target, &doc.base_url);
        let tags = ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"];
        let main = doc.get_element_by_id("main").unwrap();
        let main = doc.find_webcore_mut(main).unwrap();
        for (row, mut owner) in std::mem::take(&mut main.children).into_iter().enumerate() {
            for (index, child) in std::mem::take(&mut owner.children).into_iter().enumerate() {
                let mut wrapper = WebCore::new(tags[index % 4]);
                wrapper.node_id = if index % 2 == 0 { crate::dom::arena::next_shadow_node_id() } else { 0 };
                wrapper.attributes.insert("dir", "ltr");
                wrapper.children.push(child);
                owner.children.push(wrapper);
            }
            let mut wrapper = WebCore::new(tags[row % 4]);
            wrapper.node_id = if row % 2 == 0 { crate::dom::arena::next_shadow_node_id() } else { 0 };
            wrapper.children.push(owner);
            main.children.push(wrapper);
        }
        doc.rebuild_node_index();
        doc.style_dirty = false;
        clear_probe_dirty_state(&mut doc.root);
        doc
    }

    #[test]
    fn borrowed_hover_probe_matches_copy_unwrap_all_slots_and_footprints() {
        borrowed_hover_probe_map_oracle(false, false);
    }

    fn with_owned_normal_match<T>(owned: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FORCE_OWNED_NORMAL_MATCH.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FORCE_OWNED_NORMAL_MATCH.with(|flag| flag.replace(owned)));
        run()
    }

    fn full_normal_fixture() -> Document {
        // The alias rows add `a[href]` links: `:visited` only collects on links.
        let mut doc = borrowed_hover_probe_fixture_with_alias(false, true);
        for pseudo in ["before", "after", "selection", "placeholder", "marker", "backdrop",
            "file-selector-button", "details-content", "spelling-error", "grammar-error",
            "first-line", "first-letter"] {
            doc.stylesheet.parse_and_add_author(&format!(".child::{pseudo}{{color:purple}}"));
        }
        doc.stylesheet.parse_and_add_author(".child:active{color:red}.child:visited{color:blue}.CfR4cc:visited{color:blue}.child:hover{color:green}textarea:placeholder-shown{color:orange}textarea:blank{color:yellow}");
        doc.stylesheet.rebuild_index();
        assert!(borrowed_normal_probe_supported(&doc.root, &doc.stylesheet));
        doc
    }

    fn full_normal_maps(doc: &Document, selected: Option<&HashSet<u32>>, candidates: bool)
        -> crate::css::cascade::MatchMap
    {
        let hovered = doc.get_element_by_id("o0").unwrap();
        let active = doc.get_element_by_id("c0").unwrap();
        match_normalized_tree(&doc.root, &doc.stylesheet, 240.0, 180.0,
            doc.focused_box, true, &build_hover_chain(&doc.root, hovered),
            &build_hover_chain(&doc.root, doc.focused_box), &build_hover_chain(&doc.root, active),
            doc.fragment_target_id(), &doc.base_url, selected, candidates)
    }

    fn full_normal_ua_fixture() -> Document {
        let mut doc = full_normal_fixture();
        let ua = super::super::ua_stylesheet();
        for rule in &ua.rules {
            assert!(rule.selectors.iter().all(borrowed_selector_supported),
                "remaining UA selector blocker: {}", rule.original_selector);
        }
        let mut sheet = ua.clone();
        sheet.append_fragment(std::mem::take(&mut doc.stylesheet));
        sheet.rebuild_index();
        assert!(sheet.rules.len() > ua.rules.len());
        for (actual, expected) in sheet.rules.iter().zip(&ua.rules) {
            assert_eq!(actual.original_selector, expected.original_selector);
            assert_eq!(actual.specificity, expected.specificity);
        }
        doc.stylesheet = sheet;
        let main = doc.get_element_by_id("main").unwrap();
        for (tag, id) in [("dialog", "dialog-state"), ("div", "popover-state")] {
            let mut node = WebCore::new(tag);
            node.node_id = crate::dom::arena::next_shadow_node_id();
            node.attributes.insert("id", id);
            if tag == "dialog" { node.attributes.insert("open", ""); }
            else { node.attributes.insert("popover", "auto"); }
            let mut wrapper = WebCore::new("anonymous-table-cell");
            wrapper.children.push(node);
            doc.find_webcore_mut(main).unwrap().children.push(wrapper);
        }
        doc.rebuild_node_index();
        assert!(borrowed_normal_probe_supported(&doc.root, &doc.stylesheet),
            "the complete real UA stylesheet must qualify");
        doc
    }

    #[test]
    fn borrowed_normal_real_ua_top_layer_forms_all_slots_and_zero_copies() {
        let mut doc = full_normal_ua_fixture();
        for open in [false, true, false] {
            for (id, kind) in [("dialog-state", TopLayerKind::ModalDialog),
                ("popover-state", TopLayerKind::Popover)] {
                let id = doc.get_element_by_id(id).unwrap();
                doc.find_webcore_mut(id).unwrap().top_layer_kind = open.then_some(kind);
            }
            let id = doc.get_element_by_id("i0").unwrap();
            doc.find_webcore_mut(id).unwrap().checkedness = open;
            let id = doc.get_element_by_id("t0").unwrap();
            doc.find_webcore_mut(id).unwrap().value_state = Some(if open { "live value" } else { "" }.into());
            let copies = matching_snapshot_node_copies();
            let actual = full_normal_maps(&doc, None, true);
            assert_eq!(matching_snapshot_node_copies(), copies);
            let expected = with_owned_normal_match(true, || full_normal_maps(&doc, None, true));
            assert!(matching_snapshot_node_copies() > copies);
            assert_eq!(actual.len(), expected.len());
            for (id, sets) in &expected {
                assert!(match_sets_equal(&actual[id], sets), "real UA all ordered slots open={open} node={id}");
            }
            for (id, selector, matches) in [("dialog-state", "dialog:-webcore-modal-in-top-layer", open),
                ("popover-state", "[popover]:not(:popover-open)", !open)] {
                let index = doc.stylesheet.rules.iter().position(|rule| rule.original_selector == selector).unwrap();
                let node = doc.get_element_by_id(id).unwrap();
                assert_eq!(actual[&node].matched.iter().any(|(_, rule, _)| *rule == index), matches);
            }
        }
    }

    #[test]
    fn borrowed_normal_real_ua_cq_styles_geometry_pixels_dpr_1_2() {
        fn exact_tree(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text, &a.attributes), (&b.tag, &b.text, &b.attributes));
            assert_eq!(a.style, b.style);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { exact_tree(a, b); }
        }
        let mut source = full_normal_ua_fixture();
        source.stylesheet.parse_and_add_author("#main{container-type:inline-size}.child{background:var(--ink,black)}@container(min-width:300px){.owner{--ink:red}.child{width:54px}}");
        source.stylesheet.rebuild_index();
        assert!(borrowed_normal_probe_supported(&source.root, &source.stylesheet));
        for scale in [1.0, 2.0] {
            let run = |owned| with_owned_normal_match(owned, || {
                let mut doc = source.clone();
                let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = false;
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 180.0;
                engine.font_system = Some(&mut renderer.font_system);
                let mut prepared = super::super::PreparedContainerCascade::new(&doc.stylesheet);
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let copies = matching_snapshot_node_copies();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 180.0, doc.focused_box, true, &empty, &empty, &applied);
                let copied = matching_snapshot_node_copies() - copies;
                assert!(normal.is_some(), "CQ inherited-variable fixture must prepare normal matches");
                let mut frames = Vec::new();
                for width in [180.0, 480.0, 180.0] {
                    let main = doc.get_element_by_id("main").unwrap();
                    let node = doc.find_webcore_mut(main).unwrap();
                    std::sync::Arc::make_mut(&mut node.style).container_type = ContainerType::InlineSize;
                    std::sync::Arc::make_mut(&mut node.style).box_.width = CssLength::Px(width);
                    engine.layout_no_cascade(&mut doc, 600.0);
                    for _ in 0..4 {
                        let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                            &[], &[], 0, 1, 0, 1, 16.0, 600.0, 180.0, doc.focused_box,
                            true, &mut applied, &empty, &empty, normal.as_ref());
                        if !changed { break; }
                        engine.layout_no_cascade(&mut doc, 600.0);
                    }
                    doc.style_dirty = false;
                    renderer.invalidate_display_list();
                    let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    frames.push((doc.root.clone(), pixels));
                }
                (frames, copied)
            });
            let (actual, copies) = run(false);
            let (expected, oracle_copies) = run(true);
            assert_eq!(copies, 0);
            assert!(oracle_copies > 0);
            for ((actual, pixels), (expected, oracle)) in actual.iter().zip(&expected) {
                exact_tree(actual, expected);
                assert_eq!(pixels.data(), oracle.data(), "real UA CQ DPR={scale}");
            }
        }
    }

    #[test]
    fn borrowed_normal_match_all_slots_selected_live_controls_and_zero_copies() {
        let mut doc = full_normal_fixture();
        let selected: HashSet<_> = [0, doc.get_element_by_id("c0").unwrap(),
            doc.get_element_by_id("t0").unwrap(), doc.get_element_by_id("link0").unwrap()].into_iter().collect();
        for turn in 0..3 {
            let input = doc.get_element_by_id("i0").unwrap();
            let node = doc.find_webcore_mut(input).unwrap();
            node.checkedness = turn == 1;
            node.dirty_checked = true;
            let textarea = doc.get_element_by_id("t0").unwrap();
            let node = doc.find_webcore_mut(textarea).unwrap();
            node.value_state = Some(if turn == 1 { "live value" } else { "" }.into());
            node.dirty_value = true;
            for selected in [None, Some(&selected)] {
                for candidates in [false, true] {
                    let copies = matching_snapshot_node_copies();
                    let actual = full_normal_maps(&doc, selected, candidates);
                    assert_eq!(matching_snapshot_node_copies(), copies, "admitted normal probe copies zero nodes");
                    let expected = with_owned_normal_match(true, || full_normal_maps(&doc, selected, candidates));
                    assert!(matching_snapshot_node_copies() > copies, "oracle must take the original copy/unwrap path");
                    assert_eq!(actual.len(), expected.len());
                    assert!(!actual.contains_key(&0));
                    for (id, sets) in &expected {
                        assert!(match_sets_equal(&actual[id], sets), "all ordered slots turn={turn} node={id}");
                    }
                    let child = &actual[&doc.get_element_by_id("c0").unwrap()];
                    // Selectors 4: `:visited` never matches a non-link.
                    assert!(child.visited_matched.is_empty(), "non-link child has no visited entries");
                    let link = &actual[&doc.get_element_by_id("link0").unwrap()];
                    for (slot, entries) in [
                        &child.matched, &child.hover_matched, &child.active_matched, &link.visited_matched,
                        &child.before_matched, &child.after_matched, &child.selection_matched,
                        &child.placeholder_matched, &child.marker_matched, &child.backdrop_matched,
                        &child.file_selector_button_matched, &child.details_content_matched,
                        &child.spelling_error_matched, &child.grammar_error_matched,
                        &child.first_line_matched, &child.first_letter_matched,
                    ].into_iter().enumerate() {
                        assert!(!entries.is_empty(), "fixture exercises slot={slot}");
                    }
                }
            }
        }
    }

    #[test]
    fn borrowed_normal_match_scoped_shadow_projected_and_unknown_keep_owned_fallback() {
        for case in 0..4 {
            let mut doc = full_normal_fixture();
            match case {
                0 => doc.stylesheet.parse_and_add_author("@scope (main) to (.blank){.child{color:red}}"),
                1 => { doc.root.attach_shadow(ShadowMode::Closed, "<slot></slot>"); }
                2 => { doc.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); }
                _ => doc.stylesheet.parse_and_add_author(".child:default{color:red}"),
            }
            doc.stylesheet.rebuild_index();
            assert!(!borrowed_normal_probe_supported(&doc.root, &doc.stylesheet), "case={case}");
            let copies = matching_snapshot_node_copies();
            let actual = full_normal_maps(&doc, None, false);
            assert!(matching_snapshot_node_copies() > copies, "case={case} must keep original snapshot");
            let expected = with_owned_normal_match(true, || full_normal_maps(&doc, None, false));
            assert_eq!(actual.len(), expected.len());
            for (id, sets) in &expected { assert!(match_sets_equal(&actual[id], sets), "case={case} node={id}"); }
        }
    }

    #[test]
    fn borrowed_normal_match_logical_depth_and_zero_id_fallback_match_owned() {
        let mut doc = full_normal_fixture();
        let mut tail = WebCore::new("div");
        tail.node_id = crate::dom::arena::next_shadow_node_id();
        tail.attributes.insert("class", "child");
        for depth in 0..MAX_CASCADE_DEPTH + 4 {
            let mut parent = WebCore::new("div");
            parent.node_id = if depth == 2 { 0 } else { crate::dom::arena::next_shadow_node_id() };
            parent.attributes.insert("class", "child");
            parent.children.push(tail);
            let mut wrapper = WebCore::new("anonymous-block");
            wrapper.children.push(parent);
            tail = wrapper;
        }
        doc.root.children.push(tail);
        assert!(borrowed_normal_probe_supported(&doc.root, &doc.stylesheet));
        let copies = matching_snapshot_node_copies();
        let actual = full_normal_maps(&doc, None, false);
        assert_eq!(matching_snapshot_node_copies(), copies);
        let expected = with_owned_normal_match(true, || full_normal_maps(&doc, None, false));
        assert!(matching_snapshot_node_copies() > copies);
        assert!(!actual.contains_key(&0));
        assert_eq!(actual.len(), expected.len());
        for (id, sets) in &expected { assert!(match_sets_equal(&actual[id], sets), "depth-boundary node={id}"); }
    }

    #[test]
    fn borrowed_normal_match_canonical_styles_geometry_pixels_dpr_1_2() {
        fn exact_tree(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text, &a.attributes), (&b.tag, &b.text, &b.attributes));
            assert_eq!(a.style, b.style);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { exact_tree(a, b); }
        }
        for scale in [1.0, 2.0] {
            let source = full_normal_fixture();
            let run = |owned| with_owned_normal_match(owned, || {
                let mut doc = source.clone();
                let hover = build_hover_chain(&doc.root, doc.get_element_by_id("o0").unwrap());
                let active = doc.get_element_by_id("c0").unwrap();
                let target = doc.fragment_target_id();
                doc.root.cascade_dirty = true;
                let copies = matching_snapshot_node_copies();
                apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet, None,
                    16.0, 240.0, 180.0, doc.focused_box, true, &hover, active, target, &doc.base_url, &INACTIVE_SELECTOR_STATE);
                let copied = matching_snapshot_node_copies() - copies;
                doc.style_dirty = false;
                doc.hovered_box = doc.get_element_by_id("o0").unwrap();
                doc.active_box = active;
                let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = false;
                renderer.layout_engine().viewport_h = 180.0;
                renderer.layout_engine().layout_no_cascade(&mut doc, 240.0);
                let mut pixels = tiny_skia::Pixmap::new((240.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (doc, pixels, copied)
            });
            let (actual, pixels, copies) = run(false);
            let (expected, oracle, oracle_copies) = run(true);
            assert_eq!(copies, 0);
            assert!(oracle_copies > 0);
            exact_tree(&actual.root, &expected.root);
            assert_eq!(pixels.data(), oracle.data(), "DPR={scale}");
        }
    }

    #[test]
    fn borrowed_hover_probe_gmail_extension_matches_copy_unwrap_all_slots() {
        borrowed_hover_probe_map_oracle(true, false);
    }

    #[test]
    fn borrowed_hover_probe_webkit_any_link_alias_matches_copy_unwrap_all_slots() {
        borrowed_hover_probe_map_oracle(true, true);
    }

    fn borrowed_hover_probe_map_oracle(extension: bool, alias: bool) {
        let doc = borrowed_hover_probe_fixture_with_alias(extension, alias);
        assert!(!shadow_state_requires_full_cascade(&doc.root, &HashSet::new()));
        if extension {
            let host = doc.get_node(doc.get_element_by_id("extension").unwrap()).unwrap();
            assert!(host.shadow_root.is_some());
            let shadow_target = host.shadow_root.as_ref().unwrap().children[0].node_id;
            assert!(shadow_state_requires_full_cascade(&doc.root, &[shadow_target].into_iter().collect()),
                "entering the extension must retain the scoped fallback");
        }
        let sheet = doc.stylesheet.cached_hover_state_subset();
        assert!(borrowed_hover_probe_supported(&doc.root, &sheet));
        let before_copy = matching_snapshot_node_copies();
        let mut oracle = matching_tree_snapshot(&doc.root);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle);
        assert!(matching_snapshot_node_copies() > before_copy);
        let no_copies = matching_snapshot_node_copies();
        let view = super::matching::SelectorTreeView::NormalizedFormatting;
        let borrowed = crate::css::cascade_parallel::prepare_cascade_probe_in_view(
            &doc.root, &sheet, 240.0, 180.0, None, false, None, view);
        let owned = crate::css::cascade_parallel::prepare_cascade_match(
            &oracle, &sheet, 240.0, 180.0, None, false);
        let focus = build_hover_chain(&doc.root, doc.focused_box);
        let none = HashSet::new();
        let mut previous = 0;
        let targets = if alias { [Some("o0"), Some("link0"), Some("plain0"), Some("o1"), None] }
            else { [Some("o0"), Some("o1"), Some("i0"), Some("i1"), None] };
        for name in targets {
            let id = name.map_or(0, |name| doc.get_element_by_id(name).unwrap());
            let old = build_hover_chain(&doc.root, previous);
            let new = build_hover_chain(&doc.root, id);
            assert!(!shadow_state_requires_full_cascade(&doc.root, &old.union(&new).copied().collect()));
            for hover in [&old, &new] {
                for keyboard in [false, true] {
                    let expected = owned.matches(doc.focused_box, keyboard, hover, &focus, &none,
                        doc.fragment_target_id(), &doc.base_url);
                    let actual = borrowed.matches(doc.focused_box, keyboard, hover, &focus, &none,
                        doc.fragment_target_id(), &doc.base_url);
                    assert_eq!(actual.len(), expected.len());
                    for (id, sets) in &expected {
                        assert!(match_sets_equal(&actual[id], sets), "all slots node={id} target={name:?}");
                    }
                }
            }
            let anchors = old.symmetric_difference(&new).copied().collect();
            assert_eq!(hover_descendant_subjects_in_view(&doc.root, &anchors, view),
                hover_descendant_subjects(&oracle, &anchors));
            assert_eq!(hover_forward_subjects_in_view(&doc.root, &anchors, view),
                hover_forward_subjects(&oracle, &anchors));
            let rules = ancestor_hover_probe_rules(&sheet);
            assert_eq!(bounded_hover_anchors_in_view(&doc.root, &sheet, &rules, &anchors, view),
                bounded_hover_anchors(&oracle, &sheet, &rules, &anchors));
            previous = id;
        }
        assert_eq!(matching_snapshot_node_copies(), no_copies, "borrowed maps/footprints must copy zero nodes");
    }

    #[test]
    fn borrowed_hover_probe_dirty_styles_and_pixels_match_owned_oracle_without_probe_copies() {
        borrowed_hover_probe_pixel_oracle(false, false);
    }

    #[test]
    fn borrowed_hover_probe_gmail_extension_dirty_styles_and_pixels_match_owned_oracle() {
        borrowed_hover_probe_pixel_oracle(true, false);
    }

    #[test]
    fn borrowed_hover_probe_webkit_any_link_alias_dirty_styles_and_pixels_are_exact() {
        borrowed_hover_probe_pixel_oracle(true, true);
    }

    fn borrowed_hover_probe_pixel_oracle(extension: bool, alias: bool) {
        let mut doc = borrowed_hover_probe_fixture_with_alias(extension, alias);
        let mut actual_renderer = crate::Renderer::from_font_system(cosmic_text::FontSystem::new());
        let mut expected_renderer = crate::Renderer::from_font_system(cosmic_text::FontSystem::new());
        actual_renderer.use_tiles = false;
        expected_renderer.use_tiles = false;
        fn exact_tree(actual: &WebCore, expected: &WebCore) {
            if !matches!(actual.tag.as_str(), "::before" | "::after") { assert_eq!(actual.node_id, expected.node_id); }
            else { assert_ne!(actual.node_id, 0); assert_ne!(expected.node_id, 0); }
            assert_eq!((&actual.tag, &actual.text, &actual.attributes), (&expected.tag, &expected.text, &expected.attributes));
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "node={} tag={}", actual.node_id, actual.tag);
            assert_eq!(actual.children.len(), expected.children.len());
            for (actual, expected) in actual.children.iter().zip(&expected.children) { exact_tree(actual, expected); }
            match (&actual.shadow_root, &expected.shadow_root) {
                (Some(actual), Some(expected)) => {
                    assert_eq!(actual.children.len(), expected.children.len());
                    for (actual, expected) in actual.children.iter().zip(&expected.children) { exact_tree(actual, expected); }
                }
                (None, None) => {}
                _ => panic!("shadow topology changed"),
            }
        }
        let mut previous = 0;
        let targets = if alias { vec![Some("o0"), Some("link0"), Some("plain0"), Some("o1"), None] }
            else { vec![Some("o0"), Some("o1"), None] };
        for name in targets {
            let id = name.map_or(0, |name| doc.get_element_by_id(name).unwrap());
            let old = build_hover_chain(&doc.root, previous);
            let new = build_hover_chain(&doc.root, id);
            clear_probe_dirty_state(&mut doc.root);
            let sheet = doc.stylesheet.cached_hover_state_subset();
            let focus = build_hover_chain(&doc.root, doc.focused_box);
            let none = HashSet::new();
            let before = match_normalized_tree(&doc.root, &sheet, 240.0, 180.0,
                doc.focused_box, false, &old, &focus, &none, doc.fragment_target_id(), &doc.base_url, None, true);
            let after = match_normalized_tree(&doc.root, &sheet, 240.0, 180.0,
                doc.focused_box, false, &new, &focus, &none, doc.fragment_target_id(), &doc.base_url, None, true);
            let mut dirty = doc.root.clone();
            let changed = mark_changed_match_subjects(&mut dirty, &before, &after);
            let copies = matching_snapshot_node_copies();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            assert_eq!(matching_snapshot_node_copies(), copies, "production probe target={name:?}");
            assert!(prepared.normalized.is_none());
            assert_eq!(prepared.changed(), changed);
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&dirty));
            let mut expected = doc.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut expected.root);
            let target = doc.fragment_target_id();
            crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                &mut expected.root, &expected.stylesheet, None, 16.0, 240.0, 180.0,
                doc.focused_box, false, &new, &focus, &none, target, &doc.base_url);
            prepared.apply(&mut doc, 16.0, 240.0, 180.0, &new);
            doc.rebuild_node_index();
            let mut actual = doc.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut actual.root);
            exact_tree(&actual.root, &expected.root);
            for (page, renderer) in [(&mut actual, &mut actual_renderer), (&mut expected, &mut expected_renderer)] {
                page.hovered_box = id;
                page.style_dirty = false;
                renderer.layout_engine().viewport_h = 180.0;
                renderer.layout_engine().layout_no_cascade(page, 240.0);
                page.scroll_y = 20.0;
                renderer.invalidate_display_list();
            }
            let mut actual_pixels = tiny_skia::Pixmap::new(360, 270).unwrap();
            let mut expected_pixels = tiny_skia::Pixmap::new(360, 270).unwrap();
            actual_renderer.render(&mut actual, &mut actual_pixels, 1.5);
            expected_renderer.render(&mut expected, &mut expected_pixels, 1.5);
            assert!(actual_pixels.data() == expected_pixels.data(), "exact pixels target={name:?} first_difference={:?}",
                actual_pixels.data().iter().zip(expected_pixels.data()).position(|(actual, expected)| actual != expected));
            if alias {
                let link = actual.get_node(actual.get_element_by_id("link0").unwrap()).unwrap();
                let plain = actual.get_node(actual.get_element_by_id("plain0").unwrap()).unwrap();
                assert_eq!(link.style.background.background_color, if name == Some("link0") { Color::rgb(0, 0, 255) }
                    else { Color::rgb(0, 0, 0) });
                assert_eq!(plain.style.background.background_color, if name == Some("plain0") { Color::rgb(128, 0, 128) }
                    else { Color::rgb(0, 0, 0) });
            }
            previous = id;
        }
    }

    #[test]
    fn borrowed_hover_probe_retains_scoped_shadow_and_unknown_fallbacks() {
        for css in ["@scope (main){.owner:hover>.child{color:red}}",
            ".owner:default:hover>.child{color:red}", ".owner:hover::selection{color:red}"] {
            let mut doc = borrowed_hover_probe_fixture();
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            let sheet = doc.stylesheet.cached_hover_state_subset();
            assert!(!sheet.rules.is_empty());
            assert!(!borrowed_hover_probe_supported(&doc.root, &sheet), "{css}");
            let old = HashSet::new();
            let new = build_hover_chain(&doc.root, doc.get_element_by_id("o0").unwrap());
            let copies = matching_snapshot_node_copies();
            let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
            assert!(prepared.normalized.is_some(), "{css}");
            assert!(matching_snapshot_node_copies() > copies, "{css} keeps old snapshot");
        }
        let mut doc = borrowed_hover_probe_fixture();
        let sheet = doc.stylesheet.cached_hover_state_subset();
        doc.root.attach_shadow(ShadowMode::Closed, "<slot></slot>");
        assert!(shadow_state_requires_full_cascade(&doc.root, &HashSet::new()));
        let old = HashSet::new();
        let new = build_hover_chain(&doc.root, doc.get_element_by_id("o0").unwrap());
        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
        assert!(prepared.changed(), "slot-dependent shadow keeps full scoped invalidation");
        doc.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
        assert!(!borrowed_hover_probe_supported(&doc.root, &sheet));
    }

    #[test]
    fn borrowed_hover_probe_container_skip_requires_the_exact_canonical_condition() {
        let mut doc = borrowed_hover_probe_fixture();
        doc.stylesheet.parse_and_add_author("@container (max-width:200px){.owner:hover::selection{color:red}}");
        doc.stylesheet.rebuild_index();
        let sheet = doc.stylesheet.cached_hover_state_subset();
        assert!(borrowed_hover_probe_supported(&doc.root, &sheet),
            "canonical matching never reaches this container rule's pseudo-element");
        let mut nested_only = sheet.as_ref().clone();
        let rule = nested_only.rules.iter_mut().find(|rule| !rule.container_condition.is_empty()).unwrap();
        rule.nested_container_conditions.push(std::mem::take(&mut rule.container_condition));
        assert!(!borrowed_hover_probe_supported(&doc.root, &nested_only),
            "a nested-only public rule edit is not the canonical skip condition");
    }

    #[test]
    fn borrowed_hover_probe_container_resize_hover_maps_styles_and_pixels_are_exact() {
        let mut actual = crate::parse_html("<style>body{margin:0}#panel{container-type:inline-size;width:100%}.owner{height:40px;width:100%}.child{width:36px;height:12px;background:black;margin-left:0}.owner:hover>.child{background:red}.owner:hover+.owner>.child{opacity:.75}@container (max-width:200px){.owner:hover>.child{margin-left:17px;background:blue}@container (min-width:100px){.owner:hover>.child{padding-left:3px}}}</style><main id=panel><div class=owner id=a><div class=child id=ca></div></div><div class=owner id=b><div class=child id=cb></div></div></main>");
        let mut expected = actual.clone();
        let mut actual_renderer = crate::Renderer::from_font_system(cosmic_text::FontSystem::new());
        let mut expected_renderer = crate::Renderer::from_font_system(cosmic_text::FontSystem::new());
        actual_renderer.use_tiles = false;
        expected_renderer.use_tiles = false;
        let order: Vec<_> = actual.stylesheet.rules.iter().map(|rule| rule.original_selector.clone()).collect();
        let none = HashSet::new();
        let mut previous = 0;
        let mut previous_width = 0.0;
        fn exact_tree(actual: &WebCore, expected: &WebCore) {
            assert_eq!(actual.node_id, expected.node_id);
            assert_eq!((&actual.tag, &actual.text, &actual.attributes), (&expected.tag, &expected.text, &expected.attributes));
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "node={}", actual.node_id);
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "node={}", actual.node_id);
            assert_eq!(actual.layout.content_rect, expected.layout.content_rect, "node={}", actual.node_id);
            assert_eq!(actual.children.len(), expected.children.len());
            for (actual, expected) in actual.children.iter().zip(&expected.children) { exact_tree(actual, expected); }
        }
        for (width, target) in [(240.0, Some("a")), (160.0, Some("a")),
            (200.0, Some("b")), (80.0, Some("b")), (160.0, None), (240.0, Some("b")),
            (160.0, Some("a")), (240.0, None)] {
            if width != previous_width {
                for (page, renderer) in [(&mut actual, &mut actual_renderer), (&mut expected, &mut expected_renderer)] {
                    crate::layout::block::unwrap_all_anonymous_blocks(&mut page.root);
                    page.style_dirty = true;
                    renderer.layout_engine().viewport_h = 120.0;
                    renderer.layout_engine().layout(page, width);
                }
            }
            // Force the same cold formatting rows in both paths, including
            // nonzero synthetic identities, without changing authored nodes.
            for owner in ["a", "b"] {
                let id = actual.get_element_by_id(owner).unwrap();
                let wrapper_id = crate::dom::arena::next_shadow_node_id();
                for page in [&mut actual, &mut expected] {
                    let owner = page.find_webcore_mut(id).unwrap();
                    let mut wrapper = WebCore::new("anonymous-block");
                    wrapper.node_id = wrapper_id;
                    wrapper.children = std::mem::take(&mut owner.children);
                    owner.children.push(wrapper);
                    page.rebuild_node_index();
                    clear_probe_dirty_state(&mut page.root);
                }
            }
            let id = target.map_or(0, |target| actual.get_element_by_id(target).unwrap());
            let old = build_hover_chain(&actual.root, previous);
            let new = build_hover_chain(&actual.root, id);
            let sheet = actual.stylesheet.cached_hover_state_subset();
            assert!(sheet.rules.iter().any(|rule| !rule.container_condition.is_empty()));
            assert!(borrowed_hover_probe_supported(&actual.root, &sheet));
            let mut owned_root = matching_tree_snapshot(&actual.root);
            crate::layout::block::unwrap_all_anonymous_blocks(&mut owned_root);
            let (before, after) = {
                let owned = crate::css::cascade_parallel::prepare_cascade_match(
                    &owned_root, &sheet, width, 120.0, None, false);
                let borrowed = crate::css::cascade_parallel::prepare_cascade_probe_in_view(
                    &actual.root, &sheet, width, 120.0, None, false, None,
                    super::matching::SelectorTreeView::NormalizedFormatting);
                let before = owned.matches(0, false, &old, &none, &none, 0, "");
                let after = owned.matches(0, false, &new, &none, &none, 0, "");
                for (chain, oracle) in [(&old, &before), (&new, &after)] {
                    let live = borrowed.matches(0, false, chain, &none, &none, 0, "");
                    assert_eq!(live.len(), oracle.len());
                    for (id, sets) in oracle {
                        assert!(match_sets_equal(&live[id], sets), "width={width} target={target:?} node={id}");
                    }
                }
                (before, after)
            };
            let changed = mark_changed_match_subjects(&mut expected.root, &before, &after);
            let copies = matching_snapshot_node_copies();
            let prepared = prepare_hover_match_changes(&mut actual, &old, &new);
            assert_eq!(matching_snapshot_node_copies(), copies, "production probe width={width} target={target:?}");
            assert!(prepared.normalized.is_none());
            assert_eq!(prepared.changed(), changed);
            assert_eq!(probe_dirty_state(&actual.root), probe_dirty_state(&expected.root));
            let oracle = PreparedHoverMatch { changed, normalized: Some(owned_root) };
            prepared.apply(&mut actual, 16.0, width, 120.0, &new);
            oracle.apply(&mut expected, 16.0, width, 120.0, &new);
            for (page, renderer) in [(&mut actual, &mut actual_renderer), (&mut expected, &mut expected_renderer)] {
                page.rebuild_node_index();
                page.hovered_box = id;
                page.hover_changed = false;
                page.style_dirty = false;
                page.root.layout.layout_dirty = true;
                renderer.layout_engine().viewport_h = 120.0;
                renderer.layout_engine().layout(page, width);
                renderer.invalidate_display_list();
            }
            exact_tree(&actual.root, &expected.root);
            for (owner, child) in [("a", "ca"), ("b", "cb")] {
                let hovered = target == Some(owner);
                let active = width <= 200.0 && hovered;
                let child = actual.get_node(actual.get_element_by_id(child).unwrap()).unwrap();
                assert_eq!(child.layout.content_rect.w, 36.0);
                assert_eq!(child.layout.content_rect.h, 12.0);
                assert_eq!(child.style.spacing.margin_left, if active { CssLength::Px(17.0) } else { CssLength::Zero });
                assert_eq!(child.style.spacing.padding_left, if active && width >= 100.0 { CssLength::Px(3.0) } else { CssLength::Zero });
                assert_eq!(child.style.background.background_color, if active { Color::rgb(0, 0, 255) }
                    else if hovered { Color::rgb(255, 0, 0) } else { Color::rgb(0, 0, 0) });
            }
            let mut actual_pixels = tiny_skia::Pixmap::new((width * 1.5) as u32, 180).unwrap();
            let mut expected_pixels = tiny_skia::Pixmap::new((width * 1.5) as u32, 180).unwrap();
            actual_renderer.render(&mut actual, &mut actual_pixels, 1.5);
            expected_renderer.render(&mut expected, &mut expected_pixels, 1.5);
            assert!(actual_pixels.data() == expected_pixels.data(), "width={width} target={target:?} first_difference={:?}",
                actual_pixels.data().iter().zip(expected_pixels.data()).position(|(actual, expected)| actual != expected));
            assert_eq!(actual.stylesheet.rules.iter().map(|rule| rule.original_selector.clone()).collect::<Vec<_>>(), order);
            previous = id;
            previous_width = width;
        }
    }

    fn scoped_hover_reuse_fixture() -> Document {
        let mut doc = crate::parse_html("<main><section id=left class=row><span id=a class=item>A</span><span id=a2 class=item>A2</span><span id=a3 class=item>A3</span></section><section id=right class=row><span id=b class=item>B</span><span id=b2 class=item>B2</span><span id=b3 class=item>B3</span></section><section id=cold><span>Retained text</span></section><input id=check type=checkbox checked></main>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".row:hover > .item:nth-child(2){color:red}.row:has(.item:hover) > .item + .item{background:blue}.row > .item:hover ~ .item::before{content:'hovered'}.row:hover > .item:nth-child(3 of .item){border-color:green}input:checked{color:purple}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        doc.hovered_box = doc.get_element_by_id("a").unwrap();
        let old = build_hover_chain(&doc.root, doc.hovered_box);
        crate::css::cascade::apply_cascade_vp_hover_target_url_with_active(
            &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
            0, false, &old, 0, "", 0);
        for name in ["left", "right", "cold"] {
            let id = doc.get_element_by_id(name).unwrap();
            let node = doc.find_webcore_mut(id).unwrap();
            let mut fragment = WebCore::new("anonymous-block");
            fragment.children = std::mem::take(&mut node.children);
            fragment.layout.line_cache.push(LayoutLine { width: 42.0,
                char_x: vec![0.0, 12.0, 42.0], ..Default::default() });
            node.children.push(fragment);
        }
        doc.rebuild_node_index();
        clear_probe_dirty_state(&mut doc.root);
        doc.style_dirty = false;
        doc
    }

    #[test]
    fn scoped_hover_snapshot_reuse_matches_fresh_apply_and_avoids_second_copy() {
        let mut doc = scoped_hover_reuse_fixture();
        let mut reference = doc.clone();
        let old = build_hover_chain(&doc.root, doc.hovered_box);
        let b = doc.get_element_by_id("b").unwrap();
        let new = build_hover_chain(&doc.root, b);
        doc.hovered_box = b;
        reference.hovered_box = b;
        with_owned_normal_match(true, || {
            assert!(mark_hover_match_changes(&mut reference, &old, &new));
            let target = reference.fragment_target_id();
            apply_cascade_incremental_with_context(&mut reference.root, &reference.stylesheet,
                None, 16.0, 800.0, 600.0, 0, false, &new, 0, target, "", &INACTIVE_SELECTOR_STATE);
        });
        let cold = doc.get_element_by_id("cold").unwrap();
        let lines = doc.get_node(cold).unwrap().children[0].layout.line_cache.as_ptr();
        let before = MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get());
        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
        assert!(borrowed_hover_probe_supported(&doc.root, &doc.stylesheet.cached_hover_state_subset()));
        assert!(prepared.changed() && prepared.normalized.is_none());
        let after_prepare = MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get());
        assert_eq!(after_prepare, before, "relational probe must borrow instead of copying");
        let selected = incremental_match_node_ids(&doc.root);
        let fresh = normalized_match_tree(&doc.root, &doc.stylesheet, false).unwrap();
        let oracle_copy_nodes = MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get()) - after_prepare;
        assert!(oracle_copy_nodes > 0, "the independent canonical oracle must copy");
        let none = HashSet::new();
        let matches = |root: &WebCore| {
            crate::css::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
                root, &doc.stylesheet, 800.0, 600.0, 0, false, &new, &none, &none,
                0, "", Some(&selected), false)
        };
        let expected = matches(&fresh);
        let actual = crate::css::cascade_parallel::prepare_cascade_probe_in_view(
            &doc.root, &doc.stylesheet, 800.0, 600.0, Some(&selected), false, None,
            super::matching::SelectorTreeView::NormalizedFormatting)
            .matches(0, false, &new, &none, &none, 0, "");
        assert_eq!(actual.len(), expected.len());
        for (id, expected) in &expected {
            assert!(match_sets_equal(&actual[id], expected), "all matching buckets for node {id}");
        }
        drop(fresh);
        assert!(borrowed_normal_probe_supported(&doc.root, &doc.stylesheet),
            "this fixture must exercise the borrowed application path");
        let before_apply = MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get());
        prepared.apply(&mut doc, 16.0, 800.0, 600.0, &new);
        let apply_copy_nodes = MATCHING_SNAPSHOT_NODE_COPIES.with(|copies| copies.get()) - before_apply;
        assert_eq!(apply_copy_nodes, 0,
            "eligible application must borrow; owned oracle copied {oracle_copy_nodes} nodes");
        for name in ["a", "a2", "a3", "b", "b2", "b3", "cold", "check"] {
            let actual = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
            let expected = reference.get_node(reference.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name}");
            assert_eq!(format!("{:?}", actual.matched_rules), format!("{:?}", expected.matched_rules), "{name}");
        }
        assert_eq!(doc.get_node(cold).unwrap().children[0].layout.line_cache.as_ptr(), lines);
        assert_eq!(doc.get_node(cold).unwrap().children[0].layout.line_cache[0].width, 42.0);
    }

    #[test]
    fn scoped_hover_snapshot_next_turn_observes_raw_dom_stylesheet_and_native_writes() {
        let mut doc = scoped_hover_reuse_fixture();
        let old = build_hover_chain(&doc.root, doc.hovered_box);
        let b = doc.get_element_by_id("b").unwrap();
        let new = build_hover_chain(&doc.root, b);
        doc.hovered_box = b;
        prepare_hover_match_changes(&mut doc, &old, &new).apply(&mut doc, 16.0, 800.0, 600.0, &new);
        clear_probe_dirty_state(&mut doc.root);
        // Raw host writes deliberately do not go through a mutation-generation key.
        let a2 = doc.get_element_by_id("a2").unwrap();
        doc.find_webcore_mut(a2).unwrap().attributes.insert("class", "item changed");
        let check = doc.get_element_by_id("check").unwrap();
        doc.find_webcore_mut(check).unwrap().checkedness = false;
        doc.focused_box = a2;
        doc.keyboard_focus = true;
        doc.stylesheet.parse_and_add_author(".row:hover > .changed:focus-visible{color:orange}input:not(:checked){background:green}");
        doc.stylesheet.rebuild_index();
        doc.find_webcore_mut(check).unwrap().cascade_dirty = true;
        doc.find_webcore_mut(check).unwrap().layout.layout_dirty = true;
        doc.root.has_dirty_descendant = true;
        doc.root.has_dirty_layout_descendant = true;
        let mut reference = doc.clone();
        let after = build_hover_chain(&doc.root, a2);
        doc.hovered_box = a2;
        reference.hovered_box = a2;
        mark_hover_match_changes(&mut reference, &new, &after);
        let target = reference.fragment_target_id();
        apply_cascade_incremental_with_context(&mut reference.root, &reference.stylesheet,
            None, 16.0, 800.0, 600.0, a2, true, &after, 0, target, "", &INACTIVE_SELECTOR_STATE);
        let prepared = prepare_hover_match_changes(&mut doc, &new, &after);
        prepared.apply(&mut doc, 16.0, 800.0, 600.0, &after);
        for name in ["a2", "a3", "b2", "b3", "check"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                reference.get_node(reference.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name}");
        }
        assert_eq!(doc.get_node(a2).unwrap().style.text.color, Color::rgb(255, 165, 0));
        assert_eq!(doc.get_node(check).unwrap().style.background.background_color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn matching_snapshot_raw_source_preserves_selector_maps_and_live_text() {
        let mut doc = crate::parse_html("<section id=owner dir=auto><style id=empty></style><style id=space> </style><script id=source>/* Hebrew: \u{05d0} */</script><span id=visible>Visible text</span><textarea id=edit>Unchanged value</textarea><div id=host></div></section>");
        let host = doc.get_element_by_id("host").unwrap();
        doc.find_webcore_mut(host).unwrap().attach_shadow(ShadowMode::Closed,
            "<section dir=auto><style></style><script>\u{05d0}</script><span>Shadow text</span></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author("style:empty{color:red}style:not(:empty){color:blue}script:not(:empty){color:green}section:has(> style:empty){background:red}style:nth-child(2 of :not(:empty)){background:blue}section:dir(ltr) span{color:orange}textarea:dir(ltr){color:purple}");
        doc.stylesheet.rebuild_index();
        let owner = doc.get_element_by_id("owner").unwrap();
        let row = doc.find_webcore_mut(owner).unwrap();
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.children = std::mem::take(&mut row.children);
        row.children.push(wrapper);
        let live_before = format!("{:?}", doc.root);
        let mut full = doc.root.clone();
        let mut compact = matching_tree_snapshot_counted(&doc.root, &mut None, false);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut full);
        crate::layout::block::unwrap_all_anonymous_blocks(&mut compact);
        let empty_chain = HashSet::new();
        let compare = |full: &WebCore, compact: &WebCore| {
            let probe = |root| crate::css::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
                root, &doc.stylesheet, 400.0, 300.0, 0, false,
                &empty_chain, &empty_chain, &empty_chain, 0, "", None, true);
            let expected = probe(full);
            let actual = probe(compact);
            assert_eq!(expected.len(), actual.len());
            for (id, sets) in expected {
                assert!(actual.get(&id).is_some_and(|actual| match_sets_equal(&sets, actual)), "node {id}");
            }
        };
        compare(&full, &compact);
        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id { return Some(node); }
            node.children.iter().find_map(|child| find(child, id))
        }
        compare(&find(&full, host).unwrap().shadow_root.as_ref().unwrap().children[0],
            &find(&compact, host).unwrap().shadow_root.as_ref().unwrap().children[0]);
        for id in ["empty", "space", "source"] {
            let node = find(&compact, doc.get_element_by_id(id).unwrap()).unwrap();
            assert!(node.text.is_empty());
            assert!(node.children.iter().filter(|node| node.is_text_node()).all(|node| node.text.len() <= 1));
        }
        for id in ["visible", "edit"] {
            let id = doc.get_element_by_id(id).unwrap();
            assert_eq!(find(&full, id).unwrap().text, find(&compact, id).unwrap().text);
        }
        assert_eq!(crate::layout::text::html_auto_direction(find(&compact, owner).unwrap()), Direction::LTR);
        assert_eq!(live_before, format!("{:?}", doc.root));
    }

    #[test]
    fn matching_snapshot_iterative_deep_wrappers_preserve_shadow_text_and_counts() {
        let mut leaf = WebCore::new("style");
        leaf.text = "/* source */".into();
        for text in ["", " "] {
            let mut child = WebCore::new("#text");
            child.text = text.into();
            leaf.children.push(child);
        }
        let depth = (MAX_CASCADE_DEPTH + 4) * 2;
        let mut tail = leaf;
        for index in 0..depth {
            let mut parent = WebCore::new(if index % 2 == 0 { "anonymous-block" } else { "div" });
            parent.node_id = index as u32;
            parent.children.push(tail);
            tail = parent;
        }
        let mut root = WebCore::new("section");
        root.children.push(tail);
        root.attach_shadow(ShadowMode::Closed, "<span>shadow first</span><span>shadow second</span>");
        for retain in [false, true] {
            let before = matching_snapshot_node_copies();
            let mut counts = Some(SnapshotPayloadCounts::default());
            let snapshot = matching_tree_snapshot_counted(&root, &mut counts, retain);
            let mut work = vec![(&root, &snapshot, false)];
            let mut nodes = 0;
            let mut text_bytes = 0;
            while let Some((source, copied, raw_text_child)) = work.pop() {
                nodes += 1;
                assert_eq!((&source.tag, source.node_id, &source.attributes),
                    (&copied.tag, copied.node_id, &copied.attributes));
                assert_eq!(source.style, copied.style);
                assert_eq!(source.children.len(), copied.children.len());
                let raw_text_parent = matches!(source.tag.as_str(), "script" | "style");
                let expected = if !retain && raw_text_parent { "" }
                    else if !retain && raw_text_child && source.is_text_node() {
                        if source.text.is_empty() { "" } else { "x" }
                    } else { source.text.as_str() };
                assert_eq!(copied.text, expected);
                text_bytes += copied.text.len();
                work.extend(source.children.iter().zip(&copied.children)
                    .map(|(source, copied)| (source, copied, raw_text_parent)));
                match (&source.shadow_root, &copied.shadow_root) {
                    (Some(source), Some(copied)) => {
                        assert_eq!(source.mode, copied.mode);
                        assert_eq!(source.node_id, copied.node_id);
                        assert_eq!(source.children.len(), copied.children.len());
                        work.extend(source.children.iter().zip(&copied.children)
                            .map(|(source, copied)| (source, copied, false)));
                    }
                    (None, None) => {}
                    _ => panic!("snapshot changed shadow ownership"),
                }
            }
            let counts = counts.unwrap();
            assert_eq!(counts.nodes, nodes);
            assert_eq!(counts.text_bytes, text_bytes);
            assert_eq!(counts.shadow_roots, 1);
            assert_eq!(matching_snapshot_node_copies() - before, nodes);
            assert!(nodes > depth);
        }
    }

    #[test]
    fn matching_snapshot_raw_source_counts_retained_bytes_and_preserves_empty_children() {
        for source in ["", " ", "/* source */"] {
            let mut root = WebCore::new("style");
            root.text = source.into();
            let mut child = WebCore::new("#text");
            child.text = source.into();
            root.children.push(child);
            let mut counts = Some(SnapshotPayloadCounts::default());
            let compact = matching_tree_snapshot_counted(&root, &mut counts, false);
            assert_eq!(compact.children[0].text.is_empty(), source.is_empty());
            assert_eq!(counts.unwrap().text_bytes, usize::from(!source.is_empty()));
            let retained = matching_tree_snapshot_counted(&root, &mut None, true);
            assert_eq!(retained.text, source);
            assert_eq!(retained.children[0].text, source);
        }
    }

    #[test]
    #[ignore = "release-only alternating raw-source snapshot benchmark"]
    fn matching_snapshot_raw_source_release_benchmark() {
        use std::hint::black_box;
        let mut root = WebCore::new("section");
        let mut style = WebCore::new("style");
        style.text = "/* source */".repeat(400_000);
        let mut text = WebCore::new("#text");
        text.text = style.text.clone();
        style.children.push(text);
        root.children.push(style);
        let source_bytes = root.children[0].text.len() * 2;
        let mut full_times = Vec::new();
        let mut compact_times = Vec::new();
        for trial in 0..10 {
            for compact in if trial % 2 == 0 { [false, true] } else { [true, false] } {
                let started = std::time::Instant::now();
                for _ in 0..4 {
                    let snapshot = matching_tree_snapshot_counted(black_box(&root), &mut None, !compact);
                    black_box(&snapshot);
                    drop(snapshot);
                }
                if trial >= 2 {
                    let times = if compact { &mut compact_times } else { &mut full_times };
                    times.push(started.elapsed().as_secs_f64() * 1000.0 / 4.0);
                }
            }
        }
        full_times.sort_by(f64::total_cmp);
        compact_times.sort_by(f64::total_cmp);
        let full = (full_times[3] + full_times[4]) / 2.0;
        let compact = (compact_times[3] + compact_times[4]) / 2.0;
        eprintln!("raw-source snapshot copy+drop: full_ms={full:.4} compact_ms={compact:.4} source_bytes={source_bytes}");
    }

    #[test]
    fn matching_snapshot_preserves_content_image_state_without_copying_pixels() {
        let mut node = WebCore::new("img");
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "content", "url(replacement.png)");
        assert!(crate::types::content_image::reconcile_content_image(
            &mut node, "https://example.test/"));
        for status in 0..3 {
            let state = node.content_image.as_mut().unwrap();
            if status == 1 {
                state.set_decoded(crate::html::DecodedImage::Raster(
                    std::sync::Arc::new(vec![255; 24]), 3, 2));
            } else if status == 2 {
                state.fail();
            }
            let expected = state.input_key();
            for retain_render in [false, true] {
                let snapshot = matching_tree_snapshot_counted(&node, &mut None, retain_render);
                let actual = snapshot.content_image.as_ref().unwrap();
                assert_eq!(actual.input_key(), expected);
                let original = node.content_image.as_ref().unwrap();
                if let Some(pixels) = original.image_data.as_ref() {
                    assert!(std::sync::Arc::ptr_eq(pixels, actual.image_data.as_ref().unwrap()));
                }
            }
        }
    }

    #[test]
    fn matching_snapshot_preserves_native_image_request_state() {
        use crate::types::image_request::ImageRequestAvailability;
        let mut node = WebCore::new("img");
        node.resolved_src = "https://example.test/old.png".into();
        node.image_data = Some(std::sync::Arc::new(vec![255; 24]));
        let candidate = "https://example.test/new.png";
        assert!(node.begin_native_image_request(candidate));
        node.resolved_src = candidate.into();
        assert!(node.stage_native_image_preview(candidate,
            &crate::html::DecodedImage::Raster(std::sync::Arc::new(Vec::new()), 200, 100)));
        for retain_render in [false, true] {
            let snapshot = matching_tree_snapshot_counted(&node, &mut None, retain_render);
            let original = node.native_image_requests.as_ref().unwrap();
            let actual = snapshot.native_image_requests.as_ref().unwrap();
            assert!(std::sync::Arc::ptr_eq(&original.current.url, &actual.current.url));
            assert_eq!(actual.current.state, ImageRequestAvailability::Complete);
            let pending = actual.pending.as_ref().unwrap();
            assert_eq!(pending.metadata.url.as_ref(), node.resolved_src);
            assert_eq!(pending.metadata.state, ImageRequestAvailability::Partial);
            assert_eq!(pending.dimensions, Some((200, 100)));
            assert_eq!(snapshot.image_data.is_some(), retain_render);
            if retain_render {
                assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(),
                    snapshot.image_data.as_ref().unwrap()));
            }
        }
    }

    #[test]
    fn matching_snapshot_normalization_matches_full_clone_maps_for_live_and_shadow_states() {
        let mut doc = matching_snapshot_fixture();
        let edit = doc.get_element_by_id("edit").unwrap();
        let host = doc.get_element_by_id("host").unwrap();
        for changed in [false, true, false] {
            let node = doc.find_webcore_mut(edit).unwrap();
            node.checkedness = changed;
            node.dirty_checked = changed;
            node.value_state = Some(if changed { "Entered" } else { "" }.into());
            node.dirty_value = changed;
            node.autofilled = changed;
            node.input_cursor = if changed { 1 } else { 0 };
            node.input_sel_anchor = 0;
            doc.focused_box = if changed { edit } else { 0 };
            doc.keyboard_focus = changed;
            let live_before = format!("{:?}", doc.root);
            let mut full = doc.root.clone();
            crate::layout::block::unwrap_all_anonymous_blocks(&mut full);
            let mut snapshot = matching_tree_snapshot_counted(&doc.root, &mut None, false);
            crate::layout::block::unwrap_all_anonymous_blocks(&mut snapshot);
            let hover = build_hover_chain(&doc.root, edit);
            let focus = build_hover_chain(&doc.root, doc.focused_box);
            let active = build_hover_chain(&doc.root, doc.focused_box);
            let compare = |full: &WebCore, snapshot: &WebCore| {
                let probe = |root| crate::css::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
                    root, &doc.stylesheet, 400.0, 300.0, doc.focused_box,
                    doc.keyboard_focus, &hover, &focus, &active, edit, "https://example.test/#edit", None, true);
                let expected = probe(full);
                let actual = probe(snapshot);
                assert_eq!(expected.len(), actual.len());
                for (id, sets) in &expected {
                    assert!(actual.get(id).is_some_and(|actual| match_sets_equal(sets, actual)),
                        "changed={changed} node={id}");
                }
            };
            compare(&full, &snapshot);
            fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
                if node.node_id == id { return Some(node); }
                node.children.iter().find_map(|child| find(child, id))
            }
            compare(&find(&full, host).unwrap().shadow_root.as_ref().unwrap().children[0],
                &find(&snapshot, host).unwrap().shadow_root.as_ref().unwrap().children[0]);
            assert!(live_before == format!("{:?}", doc.root), "normalization mutated live caches");
        }
    }

    #[test]
    #[ignore = "release-only alternating matching snapshot normalization benchmark"]
    fn matching_snapshot_normalization_release_benchmark() {
        use std::hint::black_box;
        let mut root = WebCore::new("div");
        let mut payload = 0usize;
        for id in 1..=2048 {
            let mut child = WebCore::new("span");
            child.node_id = id;
            child.text = "Retained text and geometry".into();
            for _ in 0..4 {
                child.layout.line_cache.push(LayoutLine {
                    char_x: (0..256).map(|x| x as f32).collect(),
                    char_x_key: 9876, ..LayoutLine::default()
                });
            }
            child.layout.inline_runs.push(InlineRun {
                text_offset: 0, length: child.text.len(), style: child.style.as_ref().clone(),
                path: vec![0, 1, 2], metrics: None,
            });
            payload += child.layout.line_cache.len() * std::mem::size_of::<LayoutLine>()
                + 4 * 256 * std::mem::size_of::<f32>()
                + std::mem::size_of::<InlineRun>() + 3 * std::mem::size_of::<usize>();
            let mut fragment = WebCore::new("anonymous-block");
            fragment.node_id = 0;
            fragment.children.push(child);
            root.children.push(fragment);
        }
        let mut full_times = Vec::new();
        let mut snapshot_times = Vec::new();
        for trial in 0..10 {
            for snapshot in if trial % 2 == 0 { [false, true] } else { [true, false] } {
                let started = std::time::Instant::now();
                for _ in 0..4 {
                    let mut tree = if snapshot { matching_tree_snapshot(black_box(&root)) }
                        else { black_box(&root).clone() };
                    crate::layout::block::unwrap_all_anonymous_blocks(&mut tree);
                    black_box(&tree);
                    drop(tree);
                }
                if trial >= 2 {
                    let times = if snapshot { &mut snapshot_times } else { &mut full_times };
                    times.push(started.elapsed().as_secs_f64() * 1000.0 / 4.0);
                }
            }
        }
        full_times.sort_by(f64::total_cmp);
        snapshot_times.sort_by(f64::total_cmp);
        let full = (full_times[3] + full_times[4]) / 2.0;
        let snapshot = (snapshot_times[3] + snapshot_times[4]) / 2.0;
        eprintln!("matching snapshot normalize+drop: full_ms={full:.3} snapshot_ms={snapshot:.3} ratio={:.3} layout_payload_lower_bound_bytes={payload}", full / snapshot);
    }

    #[test]
    fn targeted_state_dependency_classifier_distinguishes_subjects_from_context() {
        for state in ["focus", "hover"] {
            for selector in [
                format!(".header input:{state}"),
                format!(".prefix + input:{state}"),
                format!(".prefix ~ input:not(:{state})"),
                format!(":is(.header input:{state},.other input:{state})"),
                format!(":where(.header input:not(:{state}))"),
            ] {
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
                assert_eq!(sheet.rules.len(), 1, "{selector}");
                assert_eq!(local_state_probe_rules(&sheet, state), HashSet::from([0]), "{selector}");
                assert!(!context_free_probe_sheet(&sheet), "{selector} still needs real DOM context");
            }
            for selector in [
                format!(".header:{state} input"),
                format!("input:{state} + label"),
                format!(":is(.header input:{state},.header:{state} input)"),
                format!("input:not(.header:{state} input)"),
                format!("input:nth-child(2):{state}"),
                format!("input:nth-child(2 of :{state})"),
            ] {
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
                assert_eq!(sheet.rules.len(), 1, "{selector}");
                assert!(local_state_probe_rules(&sheet, state).is_empty(), "{selector}");
            }
            let mut static_has = Stylesheet::default();
            static_has.parse_and_add_author(&format!(".header:has(input) input:{state}{{color:red}}"));
            assert_eq!(local_state_probe_rules(&static_has, state),
                if state == "hover" { HashSet::from([0]) } else { HashSet::new() });
            for css in [
                format!("@scope (.header){{input:{state}{{color:red}}}}"),
                format!("@container (min-width:100px){{input:{state}{{color:red}}}}"),
                format!("input:{state}{{counter-increment:item}}"),
            ] {
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&css);
                assert!(!sheet.rules.is_empty(), "{css}");
                assert!(local_state_probe_rules(&sheet, state).is_empty(), "{css}");
            }
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("input:focus-within{color:red}");
        assert!(local_state_probe_rules(&sheet, "focus").is_empty());
    }

    #[test]
    fn fixed_active_hover_coverage_keeps_changing_active_and_context_exclusions() {
        for selector in [
            ".owner:active .child:is(:hover,:active)",
            ".owner:not(:active) .child:not(:is(:hover,:active))",
            ":is(.owner:active .child:hover,.owner:not(:active) .child:not(:hover))",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
            assert_eq!(sheet.rules.len(), 1, "{selector}");
            assert_eq!(local_state_probe_rules(&sheet, "hover"), HashSet::from([0]), "{selector}");
            assert!(local_state_probe_rules(&sheet, "active").is_empty(), "changing ancestor active: {selector}");
            assert!(!context_free_probe_rule_impl(&sheet.rules[0], true), "real ancestry remains required: {selector}");
        }
        for selector in [
            ".owner:is(:hover,:active)>.child:not(:active)",
            ".owner:not(:is(:hover,:active))>.child:active",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
            assert_eq!(sheet.rules.len(), 1);
            assert_eq!(ancestor_hover_probe_rules(&sheet), HashSet::from([0]), "{selector}");
            assert!(local_state_probe_rules(&sheet, "active").is_empty(), "{selector}");
            assert!(!context_free_probe_rule_impl(&sheet.rules[0], true));
        }
        for css in [
            ".owner:has(.child:is(:hover,:active)) .child{color:red}",
            ".owner:active .child:hover:nth-child(2){color:red}",
            "@scope (.owner){.child:is(:hover,:active){color:red}}",
            ".child:is(:hover,:active)::before{content:'New'}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.rules.is_empty());
            assert!(local_state_probe_rules(&sheet, "hover").is_empty(), "{css}");
            assert!(ancestor_hover_probe_rules(&sheet).is_empty(), "{css}");
            assert!(!context_free_probe_sheet(&sheet), "{css}");
        }
    }

    #[test]
    fn fixed_active_hover_coverage_matches_full_context_dirty_flags_and_styles() {
        for css in [
            ".owner:active .child:is(:hover,:active){color:red}",
            ".owner:not(:active) .child:not(:is(:hover,:active)){color:blue}",
            ":is(.owner:active .child:hover,.owner:not(:active) .child:not(:hover)){color:red}",
            ".owner:is(:hover,:active)>.child:not(:active){color:red}",
            ".owner:not(:is(:hover,:active))>.child:active{color:blue}",
        ] {
            let mut fixture = crate::parse_html("<main><section class=owner id=a><span class=child id=ca>Alpha</span></section><section class=owner id=b><span class=child id=cb>Beta</span></section></main>");
            fixture.stylesheet = Stylesheet::default();
            fixture.stylesheet.parse_and_add_author(css);
            fixture.stylesheet.rebuild_index();
            fixture.viewport_w = 800.0;
            fixture.viewport_h = 600.0;
            fixture.rebuild_node_index();
            let a = fixture.get_element_by_id("ca").unwrap();
            let b = fixture.get_element_by_id("cb").unwrap();
            for active_id in [0, a, b] {
                for (from, to) in [(0, a), (a, b), (b, 0)] {
                    let mut doc = fixture.clone();
                    clear_probe_dirty_state(&mut doc.root);
                    doc.active_box = active_id;
                    doc.hovered_box = to;
                    let old = build_hover_chain(&doc.root, from);
                    let new = build_hover_chain(&doc.root, to);
                    let active = build_hover_chain(&doc.root, active_id);
                    let none = HashSet::new();
                    crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                        &mut doc.root, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                        0, false, &old, &none, &active, 0, "");
                    clear_probe_dirty_state(&mut doc.root);
                    doc.rebuild_node_index();
                    let sheet = doc.stylesheet.cached_hover_state_subset();
                    let (before, after) = {
                        let full = crate::css::cascade_parallel::prepare_cascade_match(
                            &doc.root, &sheet, 800.0, 600.0, None, true);
                        (full.matches(0, false, &old, &none, &active, 0, ""),
                            full.matches(0, false, &new, &none, &active, 0, ""))
                    };
                    let mut dirty_oracle = doc.root.clone();
                    let match_changed = mark_changed_match_subjects(&mut dirty_oracle, &before, &after);
                    // Canonical base_parts also capture stored hover variants.
                    // Their enter/leave swaps are deliberately marked by the
                    // legacy inline path even when full match sets are stable.
                    let inline_changed = mark_inline_hover_dirty(&mut dirty_oracle,
                        &old.symmetric_difference(&new).copied().collect());
                    if css == ".owner:active .child:is(:hover,:active){color:red}"
                        && active_id == 0 && from == 0 {
                        assert!(!match_changed, "the inactive ancestor blocks the full selector");
                        assert!(inline_changed, "the stored hover variant still requires the canonical swap path");
                    }
                    let changed = match_changed || inline_changed;
                    let mut expected = doc.root.clone();
                    crate::css::cascade_parallel::apply_cascade_parallel_with_active(
                        &mut expected, &doc.stylesheet, None, 16.0, 800.0, 600.0,
                        0, false, &new, &none, &active, 0, "");
                    let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
                    assert_eq!(prepared.changed(), changed, "{css} active={active_id} {from}->{to}");
                    assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&dirty_oracle), "{css}");
                    prepared.apply(&mut doc, 16.0, 800.0, 600.0, &new);
                    let styles = |root: &WebCore| {
                        let mut result = Vec::new();
                        Document::walk_all(root, &mut |node| result.push((node.node_id, node.style.clone())));
                        result
                    };
                    assert_eq!(styles(&doc.root), styles(&expected), "{css} active={active_id} {from}->{to}");
                }
            }
        }
    }

    fn probe_dirty_state(root: &WebCore) -> Vec<(u32, bool, bool, bool, bool)> {
        let mut out = Vec::new();
        Document::walk_all(root, &mut |node| out.push((node.node_id,
            node.cascade_dirty, node.has_dirty_descendant,
            node.layout.layout_dirty, node.has_dirty_layout_descendant)));
        out
    }

    fn clear_probe_dirty_state(root: &mut WebCore) {
        Document::walk_all_mut(root, &mut |node| {
            node.cascade_dirty = false;
            node.has_dirty_descendant = false;
            node.layout.layout_dirty = false;
            node.has_dirty_layout_descendant = false;
        });
    }

    #[test]
    fn active_target_shared_preparation_matches_full_state_probes() {
        for css in [
            ":active{color:red}input:not(:active){color:blue}",
            ".row:active .result{color:red}input:active + .result{color:blue}",
            ".row:has(input:active) .result{color:red}.row:nth-child(1):active{opacity:.5}",
            "input:active::before{content:'pressed'}input:active{width:20px}",
        ] {
            let mut doc = crate::parse_html("<section class=row id=row><input id=first><span class=result>Result</span><input id=second></section><p>Unrelated</p>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            doc.viewport_w = 400.0;
            doc.viewport_h = 300.0;
            doc.style_dirty = false;
            let first = doc.get_element_by_id("first").unwrap();
            let second = doc.get_element_by_id("second").unwrap();
            let row = doc.get_element_by_id("row").unwrap();
            let node = doc.find_webcore_mut(row).unwrap();
            let mut fragment = WebCore::new("anonymous-block");
            fragment.children = std::mem::take(&mut node.children);
            node.children.push(fragment);
            doc.rebuild_node_index();
            for target in [first, second, second, 0] {
                clear_probe_dirty_state(&mut doc.root);
                doc.native_state_dirty = false;
                let old = doc.active_box;
                let sheet = doc.stylesheet.native_state_subset(NativeSelectorState::Active);
                let before = state_matches(&doc, &sheet);
                doc.active_box = target;
                let after = state_matches(&doc, &sheet);
                doc.active_box = old;
                let mut oracle = doc.root.clone();
                let changed = mark_changed_match_subjects(&mut oracle, &before, &after);
                assert_eq!(doc.set_active_target(target), old != target);
                assert_eq!(doc.active_box, target);
                assert!(!doc.style_dirty, "{css}");
                assert_eq!(doc.native_state_dirty, changed, "{css}: {old}->{target}");
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle), "{css}: {old}->{target}");
            }
        }
    }

    #[test]
    fn local_state_probes_exclude_nonzero_formatting_fragment_subjects() {
        for tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            let mut doc = crate::parse_html("<section id=row><input id=target></section>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(":active{color:red}input:not(:active){color:blue}");
            doc.stylesheet.rebuild_index();
            doc.viewport_w = 400.0;
            doc.viewport_h = 300.0;
            doc.style_dirty = false;
            let target = doc.get_element_by_id("target").unwrap();
            let row = doc.get_element_by_id("row").unwrap();
            let parent = doc.find_webcore_mut(row).unwrap();
            let mut fragment = WebCore::new(tag);
            let fragment_id = fragment.node_id;
            assert_ne!(fragment_id, 0);
            fragment.children = std::mem::take(&mut parent.children);
            parent.children.push(fragment);
            doc.rebuild_node_index();
            let sheet = doc.stylesheet.native_state_subset(NativeSelectorState::Active);
            for (from, to) in [(0, target), (target, 0)] {
                clear_probe_dirty_state(&mut doc.root);
                doc.active_box = from;
                let full_before = state_matches(&doc, &sheet);
                doc.active_box = to;
                let full_after = state_matches(&doc, &sheet);
                doc.active_box = from;
                let old = build_hover_chain(&doc.root, from);
                let new = build_hover_chain(&doc.root, to);
                let affected = old.symmetric_difference(&new).copied().collect();
                let empty = HashSet::new();
                let before = local_state_matches(&doc, &sheet, &affected, &empty, &empty, &old).unwrap();
                let after = local_state_matches(&doc, &sheet, &affected, &empty, &empty, &new).unwrap();
                assert!(!before.contains_key(&fragment_id) && !after.contains_key(&fragment_id), "{tag}");
                let mut expected = doc.root.clone();
                let mut actual = doc.root.clone();
                assert_eq!(mark_changed_match_subjects(&mut actual, &before, &after),
                    mark_changed_match_subjects(&mut expected, &full_before, &full_after), "{tag}");
                assert_eq!(probe_dirty_state(&actual), probe_dirty_state(&expected), "{tag} {from}->{to}");
                let flags = probe_dirty_state(&actual).into_iter()
                    .find(|flags| flags.0 == fragment_id).unwrap();
                assert_eq!(flags, (fragment_id, false, true, false, true), "{tag}");
            }
        }
    }

    #[test]
    fn active_target_preserves_scoped_and_pending_fallbacks() {
        let mut doc = crate::parse_html("<div id=host></div><input id=target>");
        doc.viewport_w = 400.0;
        doc.stylesheet.parse_and_add_author(":active{color:red}");
        let target = doc.get_element_by_id("target").unwrap();
        doc.style_dirty = true;
        assert!(doc.set_active_target(target));
        assert!(doc.style_dirty);
        assert!(!doc.set_active_target(target));
        assert!(doc.style_dirty);
        doc.style_dirty = false;
        let host = doc.get_element_by_id("host").unwrap();
        doc.find_webcore_mut(host).unwrap().attach_shadow(ShadowMode::Closed, "<slot></slot>");
        assert!(doc.set_active_target(host));
        assert!(doc.style_dirty);
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn active_target_preparation_benchmark() {
        let html = format!("<style>button:active{{color:red}}section:has(button:active) .result{{color:blue}}</style><section><button id=target>Press</button><span class=result>Result</span>{}</section>", "<div><span>Unrelated content</span></div>".repeat(2000));
        let mut doc = crate::parse_html(&html);
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        doc.style_dirty = false;
        doc.stylesheet.rebuild_index();
        let target = doc.get_element_by_id("target").unwrap();
        let mut legacy = Vec::new();
        let mut shared = Vec::new();
        for trial in 0..8 {
            for optimized in if trial % 2 == 0 { [false, true] } else { [true, false] } {
                let started = std::time::Instant::now();
                for next in [target, 0].into_iter().cycle().take(12) {
                    if optimized { doc.set_active_target(next); }
                    else {
                        let change = capture_native_state_change(&mut doc, NativeSelectorState::Active);
                        doc.active_box = next;
                        finish_native_state_change(&mut doc, change);
                    }
                    clear_probe_dirty_state(&mut doc.root);
                    doc.native_state_dirty = false;
                }
                if trial >= 2 {
                    let times = if optimized { &mut shared } else { &mut legacy };
                    times.push(started.elapsed().as_secs_f64() * 1000.0 / 12.0);
                }
            }
        }
        legacy.sort_by(f64::total_cmp);
        shared.sort_by(f64::total_cmp);
        let legacy = (legacy[2] + legacy[3]) / 2.0;
        let shared = (shared[2] + shared[3]) / 2.0;
        eprintln!("active transition legacy_ms={legacy:.3} shared_ms={shared:.3} speedup={:.3}", legacy / shared);
    }

    #[test]
    fn unchanged_hover_chain_preserves_pending_content_and_native_invalidations() {
        for shadow in [false, true] {
            let extension = if shadow {
                "<aside><template shadowrootmode=closed><slot></slot></template></aside>"
            } else { "" };
            let mut doc = crate::parse_html(&format!(
                "<style>.box:hover{{color:red}}</style><div class=box id=target style='hover-color:blue'>Text</div>{extension}"
            ));
            doc.viewport_w = 400.0;
            let target = doc.get_element_by_id("target").unwrap();
            let chain = build_hover_chain(&doc.root, target);
            for pending in [false, true] {
                clear_probe_dirty_state(&mut doc.root);
                doc.style_dirty = pending;
                doc.native_state_dirty = pending;
                doc.native_state_geometry_reusable = pending;
                if pending {
                    let node = doc.find_webcore_mut(target).unwrap();
                    node.cascade_dirty = true;
                    node.layout.layout_dirty = true;
                }
                let before = format!("{:?}", doc.root);
                for _ in 0..12 { assert!(!mark_hover_match_changes(&mut doc, &chain, &chain)); }
                assert_eq!(format!("{:?}", doc.root), before, "shadow={shadow} pending={pending}");
                assert_eq!(doc.style_dirty, pending);
                assert_eq!(doc.native_state_dirty, pending);
                assert_eq!(doc.native_state_geometry_reusable, pending);
            }
        }
    }

    #[test]
    fn nested_hover_targets_report_no_style_delta_until_matching_state_changes() {
        let mut doc = crate::parse_html("<style>.row:hover > td{background:red}</style><table><tr id=row class=row><td id=cell><span id=a>A</span><span id=b>B</span></td></tr></table>");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let cell = doc.get_element_by_id("cell").unwrap();
        let old = build_hover_chain(&doc.root, a);
        for target in [b, cell] {
            let new = build_hover_chain(&doc.root, target);
            assert_ne!(old, new, "raw target/chain must really change");
            clear_probe_dirty_state(&mut doc.root);
            assert!(!mark_hover_match_changes(&mut doc, &old, &new));
            assert!(!doc.root.cascade_dirty && !doc.root.has_dirty_descendant);
            assert!(!doc.has_dirty_layout());
        }
        doc.stylesheet.parse_and_add_author("span:hover{color:blue}");
        let new = build_hover_chain(&doc.root, b);
        assert!(mark_hover_match_changes(&mut doc, &old, &new),
            "an actual leaf hover match must still request style work");
        clear_probe_dirty_state(&mut doc.root);
        doc.stylesheet = Stylesheet::default();
        doc.find_webcore_mut(b).unwrap().attributes.insert("style", "hover-color:green");
        assert!(mark_hover_match_changes(&mut doc, &old, &new),
            "inline hover declarations must contribute to the returned delta");
    }

    #[test]
    fn manual_hover_variants_mark_only_toggled_subjects_without_sheet_delta() {
        let mut doc = crate::parse_html("<div id=a>A</div><div id=b>B</div><aside id=other>Other</aside>");
        doc.stylesheet = Stylesheet::default();
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let other = doc.get_element_by_id("other").unwrap();
        let old = build_hover_chain(&doc.root, a);
        let new = build_hover_chain(&doc.root, b);
        let variant = Box::new(ComputedStyle::default());
        std::sync::Arc::make_mut(&mut doc.find_webcore_mut(other).unwrap().style)
            .hover_style = Some(variant.clone());
        let style = std::sync::Arc::make_mut(&mut doc.find_webcore_mut(a).unwrap().style);
        style.active_style = Some(variant.clone());
        style.visited_style = Some(variant.clone());
        clear_probe_dirty_state(&mut doc.root);
        assert!(!mark_hover_match_changes(&mut doc, &old, &new),
            "unrelated hover and toggled active/visited variants must not defeat no-op");
        assert!(!doc.has_dirty_layout());
        std::sync::Arc::make_mut(&mut doc.find_webcore_mut(b).unwrap().style)
            .hover_style = Some(variant);
        assert!(mark_hover_match_changes(&mut doc, &old, &new));
        assert!(doc.get_node(b).unwrap().cascade_dirty);
        assert!(doc.get_node(b).unwrap().layout.layout_dirty);
        assert!(!doc.get_node(a).unwrap().cascade_dirty);
        assert!(!doc.get_node(other).unwrap().cascade_dirty);
        clear_probe_dirty_state(&mut doc.root);
        assert!(!mark_hover_match_changes(&mut doc, &new, &new));
        assert!(mark_hover_match_changes(&mut doc, &new, &old),
            "leaving a host-authored hover variant must also invalidate");
    }

    #[test]
    fn changed_hover_after_noop_uses_current_stylesheet_tree_and_native_state() {
        let mut doc = crate::parse_html("<style>.box:hover{color:red}.box:focus:hover{background:blue}</style><div id=a class=box tabindex=0>A</div><div id=b class=box tabindex=0>B</div>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".box:hover{color:red}.box:focus:hover{background:blue}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 400.0;
        doc.viewport_h = 300.0;
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let old = build_hover_chain(&doc.root, a);
        mark_hover_match_changes(&mut doc, &old, &old);
        doc.set_attribute(b, "class", "changed");
        // Even a direct edit retaining the rule count must not reuse stale matches.
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".changed:hover{color:green}.changed:focus:hover{background:blue}");
        assert_eq!(sheet.rules.len(), doc.stylesheet.rules.len());
        // Direct cascade entry points require the selector/declaration index;
        // LayoutEngine normally prepares it before hover probe/apply.
        sheet.rebuild_index();
        doc.stylesheet = sheet;
        doc.focused_box = b;
        doc.keyboard_focus = true;
        doc.layout_generation += 1;
        mark_hover_match_changes(&mut doc, &old, &old);
        assert!(doc.style_dirty, "same-chain no-op must preserve DOM invalidation");
        clear_probe_dirty_state(&mut doc.root);
        doc.style_dirty = false;
        let new = build_hover_chain(&doc.root, b);
        let node = doc.get_node(b).unwrap();
        assert_eq!(node.attributes.get("class").map(String::as_str), Some("changed"));
        let mut candidates = Vec::new();
        doc.stylesheet.candidate_rules(&node.tag,
            node.attributes.get("id").map(String::as_str),
            node.attributes.get("class").unwrap().split_ascii_whitespace(), &mut candidates);
        assert_eq!(candidates.len(), doc.stylesheet.rules.len(),
            "both replacement rules must be indexed for the live changed class");
        assert!(!candidates.is_empty());
        assert!(doc.stylesheet.rules.iter().all(|rule| !rule.compiled_decls.is_empty()),
            "apply needs compiled declarations, not a matching-only probe sheet");
        let sheet = doc.stylesheet.hover_state_subset();
        doc.hovered_box = a;
        let before = state_matches(&doc, &sheet);
        doc.hovered_box = b;
        let after = state_matches(&doc, &sheet);
        let mut full_reference = doc.clone();
        let mut expected = doc.root.clone();
        mark_changed_match_subjects(&mut expected, &before, &after);
        // parse_html cached the original sheet's hover variants. Replacing the
        // sheet does not erase them: leaving one still requires a recascade,
        // independently of the current sheet's match-map delta.
        assert!(doc.get_node(a).unwrap().style.hover_style.is_some());
        let variant_subjects: HashSet<u32> = old.symmetric_difference(&new)
            .copied().filter(|id| doc.get_node(*id).unwrap().style.hover_style.is_some())
            .collect();
        let variant_ancestors: HashSet<u32> = variant_subjects.iter()
            .flat_map(|id| build_hover_chain(&doc.root, *id).into_iter()
                .filter(move |ancestor| ancestor != id)).collect();
        Document::walk_all_mut(&mut expected, &mut |node| {
            if variant_subjects.contains(&node.node_id) {
                node.cascade_dirty = true;
                node.layout.layout_dirty = true;
            }
            if variant_ancestors.contains(&node.node_id) {
                node.has_dirty_descendant = true;
                node.has_dirty_layout_descendant = true;
            }
        });
        let prepared = prepare_hover_match_changes(&mut doc, &old, &new);
        assert!(prepared.changed());
        assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&expected));
        assert!(doc.get_node(a).unwrap().cascade_dirty,
            "leaving the previous sheet's cached hover variant must invalidate");
        assert!(doc.get_node(b).unwrap().cascade_dirty);
        prepared.apply(&mut doc, 16.0, 400.0, 300.0, &new);
        let target = full_reference.fragment_target_id();
        apply_cascade_vp_hover_target_url(&mut full_reference.root,
            &full_reference.stylesheet, None, 16.0, 400.0, 300.0,
            b, true, &new, target, &full_reference.base_url);
        for id in [a, b] {
            assert_eq!(doc.get_node(id).unwrap().style.as_ref(),
                full_reference.get_node(id).unwrap().style.as_ref(),
                "scoped apply must agree with current full cascade for node {id}");
        }
        assert!(doc.get_node(a).unwrap().style.hover_style.is_none(),
            "the previous sheet's hover variant must not survive apply");
        assert_eq!(doc.get_node(b).unwrap().style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(doc.get_node(b).unwrap().style.background.background_color, Color::rgb(0, 0, 255));
    }

    #[test]
    #[ignore = "global profiler assertions: run this test alone"]
    fn unchanged_hover_chain_skips_probe_normalization_and_matching() {
        let mut doc = crate::parse_html("<style>.box:hover{color:red}</style><div id=target class=box><span>Text</span><p>Block</p></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        let chain = build_hover_chain(&doc.root, doc.get_element_by_id("target").unwrap());
        crate::profile::enable();
        let before = crate::profile::snapshot();
        for _ in 0..12 { mark_hover_match_changes(&mut doc, &chain, &chain); }
        let after = crate::profile::snapshot();
        for phase in [crate::profile::Phase::CascadeProbeSubset,
            crate::profile::Phase::CascadeProbeNormalize,
            crate::profile::Phase::CascadeProbeNormalizeDrop,
            crate::profile::Phase::CascadeFlatten, crate::profile::Phase::CascadeMatch,
            crate::profile::Phase::CascadeProbeSubjects] {
            assert_eq!(before.timings[phase as usize].count, after.timings[phase as usize].count,
                "unchanged hover must skip {phase:?}");
        }
    }

    #[test]
    fn targeted_hover_subjects_preserve_complex_scoped_structural_and_shadow_fallbacks() {
        for css in [
            ".row input:hover{background:red}input + .result:hover{color:blue}",
            ":is(.row input:hover,.other input:hover){background:red}input ~ .result:hover{color:blue}",
            ":hover{background:red}.row:has(input:hover) > .result{color:blue}",
            ":hover{background:red}input:hover + .result{color:blue}",
            ":hover{background:red}input:nth-child(1):hover{color:blue}",
            ":hover{background:red}@scope (.row){.result:hover{color:blue}}",
            ":where(:not(:hover)){background:red}input:hover{counter-increment:item}",
        ] {
            let mut doc = crate::parse_html("<section id=row class=row><input id=edit><span id=result class=result>Result</span><aside id=extension></aside></section><p>Unrelated</p>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            let row = doc.get_element_by_id("row").unwrap();
            let edit = doc.get_element_by_id("edit").unwrap();
            let result = doc.get_element_by_id("result").unwrap();
            let extension = doc.get_element_by_id("extension").unwrap();
            doc.find_webcore_mut(extension).unwrap()
                .attach_shadow(ShadowMode::Closed, "<span>Unrelated</span>");
            let node = doc.find_webcore_mut(row).unwrap();
            let mut fragment = WebCore::new("anonymous-block");
            fragment.node_id = 0;
            fragment.children = std::mem::take(&mut node.children);
            node.children.push(fragment);
            doc.rebuild_node_index();
            for (from, to) in [(row, edit), (edit, result), (result, 0)] {
                clear_probe_dirty_state(&mut doc.root);
                let old = build_hover_chain(&doc.root, from);
                let new = build_hover_chain(&doc.root, to);
                let sheet = doc.stylesheet.hover_state_subset();
                let none = HashSet::new();
                let probe = |hover: &HashSet<u32>| match_normalized_tree(
                    &doc.root, &sheet, doc.viewport_w, doc.viewport_h,
                    0, false, hover, &none, &none, 0, &doc.base_url, None, true);
                let before = probe(&old);
                let after = probe(&new);
                let mut oracle = doc.root.clone();
                mark_changed_match_subjects(&mut oracle, &before, &after);
                mark_hover_match_changes(&mut doc, &old, &new);
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle), "{css} {from}->{to}");
            }
        }
    }

    #[test]
    fn targeted_native_focus_and_active_subjects_match_full_before_after_probes() {
        for (state, css) in [
            (NativeSelectorState::Focus, ".row input:focus{color:red}.result + input:focus{background:blue}.result ~ input:focus-visible{border-color:green}"),
            (NativeSelectorState::Focus, ":is(.row input:focus,.other input:focus){color:red}.row input:not(:focus){background:blue}"),
            (NativeSelectorState::Active, ".row input:active{color:red}.result + input:active{background:blue}"),
            (NativeSelectorState::Focus, ":focus-visible{color:red}:not(:focus){background:blue}.row:focus-within > .result{color:green}input:focus + .result{color:orange}"),
            (NativeSelectorState::Active, ":active{color:red}:not(:active){background:blue}.row:has(input:active) > .result{color:green}"),
        ] {
            let mut doc = crate::parse_html("<section id=row class=row><input id=first><span class=result>Result</span><input id=second><aside id=extension></aside></section><p>Unrelated</p>");
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author(css);
            doc.stylesheet.rebuild_index();
            doc.viewport_w = 400.0;
            doc.viewport_h = 300.0;
            doc.style_dirty = false;
            let first = doc.get_element_by_id("first").unwrap();
            let second = doc.get_element_by_id("second").unwrap();
            let extension = doc.get_element_by_id("extension").unwrap();
            doc.find_webcore_mut(extension).unwrap()
                .attach_shadow(ShadowMode::Closed, "<span>Unrelated</span>");
            let row = doc.get_element_by_id("row").unwrap();
            let row = doc.find_webcore_mut(row).unwrap();
            let mut fragment = WebCore::new("anonymous-block");
            fragment.node_id = 0;
            fragment.children = std::mem::take(&mut row.children);
            row.children.push(fragment);
            doc.rebuild_node_index();
            for (from, to, keyboard_before, keyboard_after) in [
                (0, first, false, false), (first, second, false, true),
                (second, second, false, true), (second, 0, true, false),
            ] {
                clear_probe_dirty_state(&mut doc.root);
                doc.native_state_dirty = false;
                doc.focused_box = if state == NativeSelectorState::Focus { from } else { 0 };
                doc.active_box = if state == NativeSelectorState::Active { from } else { 0 };
                doc.keyboard_focus = keyboard_before;
                let sheet = doc.stylesheet.native_state_subset(state);
                let before = state_matches(&doc, &sheet);
                let change = if state == NativeSelectorState::Focus {
                    capture_native_state_change_with_targets(&mut doc, state, &[from, to])
                } else {
                    capture_native_state_change(&mut doc, state)
                };
                assert!(matches!(&change, NativeStateChange::Matched { local_subjects: Some(_), .. }));
                if state == NativeSelectorState::Focus { doc.focused_box = to; }
                else { doc.active_box = to; }
                doc.keyboard_focus = keyboard_after;
                let after = state_matches(&doc, &sheet);
                let mut oracle = doc.root.clone();
                let changed = mark_changed_match_subjects(&mut oracle, &before, &after);
                finish_native_state_change(&mut doc, change);
                assert_eq!(doc.native_state_dirty, changed, "{state:?} {from}->{to}");
                assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle), "{state:?} {from}->{to}");
            }
        }
    }

    fn assert_untargeted_native_projection_delta(state: NativeSelectorState, name: &str) {
        let mut doc = crate::parse_html("<section><input id=prefix><input id=first><input id=second><input id=spacer><input id=retained></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(&format!(
            "input:not(:{name}){{color:red}}input:has(+ input:{name}){{background:blue}}input:{name} + input::before{{content:'state'}}"));
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 400.0;
        doc.viewport_h = 300.0;
        doc.style_dirty = false;
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        let retained = doc.get_element_by_id("retained").unwrap();
        for (from, to) in [(0, first), (first, second), (second, second), (second, 0)] {
            clear_probe_dirty_state(&mut doc.root);
            doc.native_state_dirty = false;
            if state == NativeSelectorState::Focus { doc.focused_box = from; }
            else { doc.active_box = from; }
            let sheet = doc.stylesheet.native_state_subset(state);
            let before = state_matches(&doc, &sheet);
            let change = capture_native_state_change(&mut doc, state);
            let NativeStateChange::Matched { before: captured, before_limited, local_subjects, .. } = &change else {
                panic!("expected untargeted native probe");
            };
            assert!(!before_limited);
            let (_, _, rules) = local_subjects.as_ref().expect("negative subject-state rule is local");
            assert!(captured[&retained].matched.iter().any(|(_, index, _)| rules.contains(index)),
                "unrestricted capture must include the unchanged local pair");
            if state == NativeSelectorState::Focus { doc.focused_box = to; }
            else { doc.active_box = to; }
            let after = state_matches(&doc, &sheet);
            let mut oracle = doc.root.clone();
            let changed = mark_changed_match_subjects(&mut oracle, &before, &after);
            finish_native_state_change(&mut doc, change);
            assert!(!doc.style_dirty, "projection must not require full cascade");
            assert_eq!(doc.native_state_dirty, changed, "{state:?} {from}->{to}");
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle), "{state:?} {from}->{to}");
            assert!(!doc.find_webcore(retained).unwrap().cascade_dirty,
                "fallback-retained unchanged subject must not become dirty");
        }
    }

    #[test]
    fn untargeted_focus_projection_preserves_full_probe_dirty_delta() {
        assert_untargeted_native_projection_delta(NativeSelectorState::Focus, "focus");
    }

    #[test]
    fn untargeted_active_projection_preserves_full_probe_dirty_delta() {
        assert_untargeted_native_projection_delta(NativeSelectorState::Active, "active");
    }

    #[test]
    fn value_and_checked_probes_never_use_target_limited_native_domains() {
        let mut doc = crate::parse_html("<input id=edit placeholder=Search><input type=radio name=group checked><input type=radio name=group>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(":checked{color:red}:placeholder-shown{color:blue}");
        doc.viewport_w = 400.0;
        doc.style_dirty = false;
        for state in [NativeSelectorState::Value, NativeSelectorState::Checked] {
            let change = capture_native_state_change(&mut doc, state);
            assert!(matches!(change, NativeStateChange::Matched { local_subjects: None, .. }));
        }
    }

    #[test]
    fn footprint_focus_limits_both_maps_and_preserves_modality_and_relational_changes() {
        let mut doc = crate::parse_html("<section class=row><input id=first><input id=second type=button><span class=result>Result</span><input><input><input></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(":focus-visible{color:red}:not(:focus){background:blue}.row:focus-within > .result{color:green}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 400.0;
        doc.viewport_h = 300.0;
        doc.style_dirty = false;
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        for (from, to, old_keyboard, new_keyboard) in [
            (0, first, false, false), (first, second, false, true),
            (second, second, false, true), (second, 0, true, false),
        ] {
            clear_probe_dirty_state(&mut doc.root);
            doc.native_state_dirty = false;
            doc.focused_box = from;
            doc.keyboard_focus = old_keyboard;
            let sheet = doc.stylesheet.native_state_subset(NativeSelectorState::Focus);
            let full_before = state_matches(&doc, &sheet);
            let change = capture_native_state_change_with_targets(
                &mut doc, NativeSelectorState::Focus, &[from, to]);
            let NativeStateChange::Matched { before, before_limited, local_subjects, .. } = &change else {
                panic!("expected footprint-aware focus probe");
            };
            assert!(*before_limited);
            assert!(before.len() < full_before.len());
            let (_, subjects, rules) = local_subjects.as_ref().unwrap();
            for (id, sets) in before {
                let expected = projected_native_probe_sets(&full_before[id], *id, rules, subjects);
                assert!(match_sets_equal(sets, &expected), "before subject={id}");
            }
            doc.focused_box = to;
            doc.keyboard_focus = new_keyboard;
            let full_after = state_matches(&doc, &sheet);
            let mut oracle = doc.root.clone();
            let changed = mark_changed_match_subjects(&mut oracle, &full_before, &full_after);
            finish_native_state_change(&mut doc, change);
            assert_eq!(doc.native_state_dirty, changed);
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle));
        }
    }

    #[test]
    fn footprint_value_type_delete_preserves_validity_and_relational_probe_parity() {
        let mut doc = crate::parse_html("<div id=host><input id=edit required placeholder=Search><span class=result>Result</span></div><input><input><input>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(":placeholder-shown{color:red}:not(:placeholder-shown){color:blue}:blank{background:orange}#host:has(input:invalid){background:red}#host:has(input:valid){background:blue}input:valid + .result{color:green}");
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 400.0;
        doc.viewport_h = 300.0;
        doc.style_dirty = false;
        let edit = doc.get_element_by_id("edit").unwrap();
        doc.focused_box = edit;
        for value in ["A", "", "B", ""] {
            clear_probe_dirty_state(&mut doc.root);
            doc.native_state_dirty = false;
            let sheet = doc.stylesheet.native_state_subset(NativeSelectorState::Value);
            let full_before = state_matches(&doc, &sheet);
            let change = capture_native_state_change_with_targets(
                &mut doc, NativeSelectorState::Value, &[edit]);
            let NativeStateChange::Matched { before, before_limited, local_subjects, .. } = &change else {
                panic!("expected footprint-aware value probe");
            };
            assert!(*before_limited);
            assert!(before.len() < full_before.len());
            let (_, subjects, rules) = local_subjects.as_ref().unwrap();
            assert_eq!(subjects, &HashSet::from([edit]));
            for index in rules {
                assert!(!["valid", "invalid", "user-valid", "user-invalid", "in-range", "out-of-range"]
                        .iter().any(|state| sheet.rules[*index].selectors.iter()
                            .any(|selector| selector_has_state(selector, state))));
            }
            for (id, sets) in before {
                let expected = projected_native_probe_sets(&full_before[id], *id, rules, subjects);
                assert!(match_sets_equal(sets, &expected), "before subject={id}");
            }
            let input = doc.find_webcore_mut(edit).unwrap();
            input.value_state = Some(value.into());
            input.dirty_value = true;
            let full_after = state_matches(&doc, &sheet);
            let mut oracle = doc.root.clone();
            let changed = mark_changed_match_subjects(&mut oracle, &full_before, &full_after);
            finish_native_state_change(&mut doc, change);
            assert_eq!(doc.native_state_dirty, changed);
            assert_eq!(probe_dirty_state(&doc.root), probe_dirty_state(&oracle));
        }
    }

    fn projected_native_probe_sets(sets: &crate::css::cascade::MatchSets, id: u32,
        local_rules: &HashSet<usize>, subjects: &HashSet<u32>) -> crate::css::cascade::MatchSets {
        let mut expected = sets.clone();
        for bucket in [
            &mut expected.matched, &mut expected.hover_matched,
            &mut expected.active_matched, &mut expected.visited_matched,
            &mut expected.before_matched, &mut expected.after_matched,
            &mut expected.selection_matched, &mut expected.placeholder_matched,
            &mut expected.marker_matched, &mut expected.backdrop_matched,
            &mut expected.file_selector_button_matched, &mut expected.details_content_matched,
            &mut expected.spelling_error_matched, &mut expected.grammar_error_matched,
            &mut expected.first_line_matched, &mut expected.first_letter_matched,
        ] {
            bucket.retain(|(_, index, _)| !local_rules.contains(index) || subjects.contains(&id));
        }
        expected
    }

    #[test]
    fn footprint_capture_unknown_groups_and_redirected_focus_keep_full_fallback() {
        let mut doc = crate::parse_html("<input id=first placeholder=Search><input id=second><input id=third>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(":focus-visible{color:red}:checked{color:green}:placeholder-shown{color:blue}");
        doc.viewport_w = 400.0;
        doc.style_dirty = false;
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        let third = doc.get_element_by_id("third").unwrap();
        for (state, targets) in [
            (NativeSelectorState::Value, vec![]),
            (NativeSelectorState::Value, vec![first, second]),
            (NativeSelectorState::Value, vec![u32::MAX]),
            (NativeSelectorState::Checked, vec![first]),
        ] {
            let change = capture_native_state_change_with_targets(&mut doc, state, &targets);
            assert!(matches!(change, NativeStateChange::Matched {
                before_limited: false, local_subjects: None, ..
            }));
        }
        doc.focused_box = first;
        let change = capture_native_state_change_with_targets(
            &mut doc, NativeSelectorState::Focus, &[first, second]);
        doc.focused_box = third;
        finish_native_state_change(&mut doc, change);
        assert!(doc.style_dirty, "focus redirection beyond a limited before-domain needs full cascade");
    }

    #[test]
    fn footprint_focus_entering_shadow_keeps_scoped_full_cascade() {
        let mut doc = crate::parse_html("<input id=old><div id=host></div>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(":focus-visible{color:red}");
        doc.viewport_w = 400.0;
        doc.style_dirty = false;
        let old = doc.get_element_by_id("old").unwrap();
        let host = doc.get_element_by_id("host").unwrap();
        doc.find_webcore_mut(host).unwrap().attach_shadow(ShadowMode::Closed, "<input>");
        let shadow_input = doc.get_node(host).unwrap().shadow_root.as_ref().unwrap().children[0].node_id;
        doc.focused_box = old;
        let change = capture_native_state_change_with_targets(
            &mut doc, NativeSelectorState::Focus, &[old, shadow_input]);
        assert!(matches!(change, NativeStateChange::FullCascade));
    }

    #[test]
    fn context_free_native_probes_match_forced_normalization_before_and_after_mutation() {
        for fragment_tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            let mut doc = crate::parse_html("<section id=row><input id=edit type=checkbox placeholder=Search><span class=other>Other</span><aside id=extension></aside></section>");
            // Native probes receive a state subset, not the full UA stylesheet.
            doc.stylesheet = Stylesheet::default();
            doc.stylesheet.parse_and_add_author("input:focus{color:red}input:focus-visible{outline-color:blue}:where(input:not(:checked)):placeholder-shown{background:red}:is(input:checked,input:blank){border-color:green}");
            doc.stylesheet.rebuild_index();
            assert!(context_free_probe_sheet(&doc.stylesheet));
            let row_id = doc.get_element_by_id("row").unwrap();
            let edit_id = doc.get_element_by_id("edit").unwrap();
            let extension_id = doc.get_element_by_id("extension").unwrap();
            doc.find_webcore_mut(extension_id).unwrap()
                .attach_shadow(ShadowMode::Closed, "<span>Unrelated extension</span>");
            let row = doc.find_webcore_mut(row_id).unwrap();
            let mut fragment = WebCore::new(fragment_tag);
            fragment.node_id = 0;
            fragment.children = std::mem::take(&mut row.children);
            fragment.layout.line_cache.push(LayoutLine { width: 42.0,
                char_x: vec![0.0, 21.0, 42.0], char_x_key: 2468,
                ..LayoutLine::default() });
            row.children.push(fragment);
            doc.rebuild_node_index();
            let fragment = &doc.get_node(row_id).unwrap().children[0];
            let lines = format!("{:?}", fragment.layout.line_cache);
            let line_ptr = fragment.layout.line_cache.as_ptr();
            for changed in [false, true, false] {
                doc.focused_box = if changed { edit_id } else { 0 };
                doc.keyboard_focus = changed;
                let edit = doc.find_webcore_mut(edit_id).unwrap();
                edit.checkedness = changed;
                edit.value_state = Some(if changed { "Arabic \u{0627}\u{0644}\u{0639}\u{0631}\u{0628}\u{064a}\u{0629}" } else { "" }.into());
                assert!(has_layout_fragments(&doc.root));
                assert!(normalized_match_tree(&doc.root, &doc.stylesheet, true).is_none());
                let actual = state_matches(&doc, &doc.stylesheet);
                let mut normalized = doc.root.clone();
                crate::layout::block::unwrap_all_anonymous_blocks(&mut normalized);
                let hover = build_hover_chain(&doc.root, doc.hovered_box);
                let focus = build_hover_chain(&doc.root, doc.focused_box);
                let active = build_hover_chain(&doc.root, doc.active_box);
                let expected = crate::css::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
                    &normalized, &doc.stylesheet, doc.viewport_w, doc.viewport_h,
                    doc.focused_box, doc.keyboard_focus, &hover, &focus, &active,
                    doc.fragment_target_id(), &doc.base_url, None, true);
                assert_eq!(actual.len(), expected.len());
                for (id, matches) in &expected {
                    assert!(actual.get(id).is_some_and(|actual| match_sets_equal(actual, matches)),
                        "{fragment_tag} changed={changed} node={id}");
                }
                let fragment = &doc.get_node(row_id).unwrap().children[0];
                assert_eq!(fragment.layout.line_cache.as_ptr(), line_ptr);
                assert_eq!(format!("{:?}", fragment.layout.line_cache), lines);
            }
        }
    }

    #[test]
    fn context_free_probe_rejects_structural_ancestor_scoped_and_counter_rules() {
        for css in [
            "input:focus + span{color:red}", "section input:focus{color:red}",
            ":has(input:focus){color:red}", ":where(input:nth-child(2):focus){color:red}",
            "input:focus-within{color:red}", "input:enabled:focus{color:red}",
            "input:valid{color:red}", "input:lang(en):focus{color:red}",
            ".item:read-write:hover{color:red}", ".item:read-only:focus{color:red}",
            "@scope (section){input:focus{color:red}}",
            "@container (min-width:100px){input:focus{color:red}}",
            "input:focus{counter-increment:item}", "input:focus{counter-reset:item}",
            "input:focus{counter-set:item 2!important}", "input:focus::before{content:'x'}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.rules.is_empty(), "{css}");
            assert!(!context_free_probe_sheet(&sheet), "{css}");
            let mut root = WebCore::new("div");
            root.children.push(WebCore::new("anonymous-block"));
            assert!(normalized_match_tree(&root, &sheet, true).is_some(), "{css}");
        }
    }

    #[test]
    fn context_free_probe_keeps_normalization_at_live_matcher_depth_limit() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("input:focus{color:red}");
        let mut root = WebCore::new("input");
        for _ in 0..MAX_CASCADE_DEPTH {
            let mut fragment = WebCore::new("anonymous-block");
            fragment.node_id = 0;
            fragment.children.push(root);
            root = fragment;
        }
        assert!(!live_probe_depth_safe(&root, 0));
        assert!(normalized_match_tree(&root, &sheet, true).is_some());
    }

    #[test]
    fn shared_hover_probe_normalization_matches_independent_probes_without_live_mutation() {
        for fragment_tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
            let mut doc = crate::parse_html("<section id=row><span>Prefix</span><input><label id=target>Target</label><aside id=extension></aside></section>");
            doc.stylesheet.parse_and_add_author(
                "#row > label:nth-child(3):hover{color:red}#row > input + label:hover{background:blue}#row:has(label:hover) > span{color:green}");
            doc.stylesheet.rebuild_index();
            let row_id = doc.get_element_by_id("row").unwrap();
            let target_id = doc.get_element_by_id("target").unwrap();
            let extension_id = doc.get_element_by_id("extension").unwrap();
            doc.find_webcore_mut(extension_id).unwrap()
                .attach_shadow(ShadowMode::Closed, "<span>Unrelated extension</span>");
            let row = doc.find_webcore_mut(row_id).unwrap();
            let mut fragment = WebCore::new(fragment_tag);
            fragment.node_id = 0;
            fragment.style = row.style.clone();
            fragment.children = std::mem::take(&mut row.children);
            fragment.layout.line_cache.push(LayoutLine {
                text_length: 6, width: 40.0, height: 19.0, ascent: 14.0,
                char_x: vec![0.0, 7.0, 14.0, 21.0, 28.0, 35.0, 40.0],
                char_x_key: 98765, ..LayoutLine::default()
            });
            row.children.push(fragment);
            doc.rebuild_node_index();
            let fragment = &doc.get_node(row_id).unwrap().children[0];
            let line_ptr = fragment.layout.line_cache.as_ptr();
            let lines = format!("{:?}", fragment.layout.line_cache);
            let style = fragment.style.clone();
            let old = HashSet::new();
            let new = build_hover_chain(&doc.root, target_id);
            assert!(!shadow_state_requires_full_cascade(&doc.root, &new));
            let sheet = doc.stylesheet.hover_state_subset();
            let focus = HashSet::new();
            let active = HashSet::new();
            let independent = |hover: &HashSet<u32>| match_normalized_tree(
                &doc.root, &sheet, doc.viewport_w, doc.viewport_h,
                0, false, hover, &focus, &active, 0, &doc.base_url, None, true);
            let before = independent(&old);
            let after = independent(&new);
            let normalized = normalized_match_tree(&doc.root, &sheet, true).unwrap();
            let prepared = crate::css::cascade_parallel::prepare_cascade_match(
                &normalized, &sheet, doc.viewport_w, doc.viewport_h, None, true);
            for (hover, expected) in [(&old, &before), (&new, &after)] {
                let shared = prepared.matches(
                    0, false, hover, &focus, &active, 0, &doc.base_url);
                assert_eq!(shared.len(), expected.len(), "{fragment_tag}");
                for (id, matches) in expected {
                    assert!(shared.get(id).is_some_and(|actual| match_sets_equal(actual, matches)),
                        "{fragment_tag} node={id}");
                }
            }
            let mut oracle = doc.root.clone();
            assert!(mark_changed_match_subjects(&mut oracle, &before, &after));
            mark_hover_match_changes(&mut doc, &old, &new);
            fn states(root: &WebCore) -> Vec<(u32, bool, bool, bool, bool)> {
                let mut out = Vec::new();
                Document::walk_all(root, &mut |node| out.push((node.node_id,
                    node.cascade_dirty, node.has_dirty_descendant,
                    node.layout.layout_dirty, node.has_dirty_layout_descendant)));
                out
            }
            assert_eq!(states(&doc.root), states(&oracle), "{fragment_tag}");
            let fragment = &doc.get_node(row_id).unwrap().children[0];
            assert_eq!(fragment.tag, fragment_tag);
            assert!(std::sync::Arc::ptr_eq(&style, &fragment.style));
            assert_eq!(fragment.layout.line_cache.as_ptr(), line_ptr);
            assert_eq!(format!("{:?}", fragment.layout.line_cache), lines);
        }
    }

    #[test]
    fn incremental_dirty_leaf_preserves_clean_anonymous_sibling_inline_cache() {
        let mut doc = crate::parse_html("<section id=row class=row><span id=clean>Clean</span><input id=edit><label id=target>Target</label></section>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".row > span:nth-child(1){color:#135}.row > label:nth-child(3):hover{color:red}.row > input + label:hover{background:blue}.row > span ~ label:nth-of-type(1):hover{border-left-color:green}.row:has(input) > label:nth-child(3 of :is(span,input,label)):hover{outline-color:orange}");
        doc.stylesheet.rebuild_index();
        apply_cascade_vp_hover_target_url_with_active(&mut doc.root, &doc.stylesheet,
            None, 16.0, 400.0, 300.0, 0, false, &HashSet::new(), 0, "", 0);
        clear_cascade_dirty(&mut doc.root);
        let row_id = doc.get_element_by_id("row").unwrap();
        let clean_id = doc.get_element_by_id("clean").unwrap();
        let edit_id = doc.get_element_by_id("edit").unwrap();
        let target_id = doc.get_element_by_id("target").unwrap();
        let row = doc.find_webcore_mut(row_id).unwrap();
        let clean = row.children.remove(0);
        let mut fragment = WebCore::new("anonymous-block");
        fragment.node_id = 0;
        fragment.style = row.style.clone();
        fragment.layout.layout_dirty = false;
        // Retained inline state must survive, not merely an empty cache.
        fragment.layout.line_cache.push(LayoutLine {
            text_length: 5, width: 37.0, height: 19.0, ascent: 14.0,
            char_x: vec![0.0, 7.0, 14.0, 22.0, 30.0, 37.0], char_x_key: 12345,
            ..LayoutLine::default()
        });
        fragment.layout.inline_runs.push(InlineRun {
            text_offset: 0, length: 5, style: clean.style.as_ref().clone(), path: vec![0],
            metrics: Some(InlineRunMetrics { font_size: 16.0, ascent: 14.0, line_height: 19.0,
                letter_spacing: 0.0, word_spacing: 0.0 }),
        });
        fragment.children.push(clean);
        row.children.insert(0, fragment);
        let target = row.children.pop().unwrap();
        let mut dirty_fragment = WebCore::new("anonymous-table-cell");
        dirty_fragment.node_id = 0;
        dirty_fragment.style = row.style.clone();
        dirty_fragment.children.push(target);
        row.children.push(dirty_fragment);
        doc.rebuild_node_index();

        let clean_fragment = &doc.get_node(row_id).unwrap().children[0];
        let fragment_style = clean_fragment.style.clone();
        let clean_style = clean_fragment.children[0].style.clone();
        let line_ptr = clean_fragment.layout.line_cache.as_ptr();
        let run_ptr = clean_fragment.layout.inline_runs.as_ptr();
        let lines = format!("{:?}", clean_fragment.layout.line_cache);
        let runs = format!("{:?}", clean_fragment.layout.inline_runs);
        let hovered = build_hover_chain(&doc.root, target_id);
        let mut oracle = doc.root.clone();
        crate::layout::block::unwrap_all_anonymous_blocks(&mut oracle);
        apply_cascade_vp_hover_target_url_with_active(&mut oracle, &doc.stylesheet,
            None, 16.0, 400.0, 300.0, 0, false, &hovered, 0, "", 0);

        assert!(mark_subject(&mut doc.root, target_id));
        normalize_dirty_ancestors(&mut doc.root);
        doc.rebuild_node_index();
        assert_eq!(doc.get_node(row_id).unwrap().children[0].tag, "anonymous-block");
        assert_eq!(doc.get_node(row_id).unwrap().children[2].node_id, target_id,
            "only the dirty wrapper should be removed");
        apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
            None, 16.0, 400.0, 300.0, 0, false, &hovered, 0, 0, "", &INACTIVE_SELECTOR_STATE);
        doc.rebuild_node_index();
        let mut logical = doc.root.clone();
        crate::layout::block::unwrap_all_anonymous_blocks(&mut logical);
        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id { return Some(node); }
            node.children.iter().find_map(|child| find(child, id))
        }
        assert_eq!(find(&logical, row_id).unwrap().children.iter().map(|node| node.node_id)
            .collect::<Vec<_>>(), vec![clean_id, edit_id, target_id]);
        for id in [row_id, clean_id, edit_id, target_id] {
            assert_eq!(find(&logical, id).unwrap().style.as_ref(),
                find(&oracle, id).unwrap().style.as_ref(), "full cascade parity node={id}");
        }
        let target = doc.get_node(target_id).unwrap();
        assert_eq!(target.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(target.style.background.background_color, Color::rgb(0, 0, 255));
        assert_eq!(target.style.border.border_left_color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.border.outline_color, Color::rgb(255, 165, 0));
        let clean_fragment = &doc.get_node(row_id).unwrap().children[0];
        assert_eq!(clean_fragment.tag, "anonymous-block");
        assert!(std::sync::Arc::ptr_eq(&fragment_style, &clean_fragment.style));
        assert!(std::sync::Arc::ptr_eq(&clean_style, &clean_fragment.children[0].style));
        assert_eq!(clean_fragment.layout.line_cache.as_ptr(), line_ptr);
        assert_eq!(clean_fragment.layout.inline_runs.as_ptr(), run_ptr);
        assert_eq!(format!("{:?}", clean_fragment.layout.line_cache), lines);
        assert_eq!(format!("{:?}", clean_fragment.layout.inline_runs), runs);
        assert!(!clean_fragment.layout.layout_dirty);
    }

    #[test]
    fn fragment_preservation_keeps_dom_sibling_and_child_selector_context() {
        for html in [
            "<style>body>div:nth-child(2):hover{background:blue}body>div:hover + div{outline:3px solid red}</style><span>Prefix</span><div id=target>Target</div><div id=next>Next</div>Footer<div>End</div>",
            "<style>body>span:nth-child(2):hover{background:blue}body>span:hover + span{outline:3px solid red}</style><span>Prefix</span><span id=target>Target</span><span id=next>Next</span><div>End</div>",
        ] {
            let mut doc = crate::parse_html(html);
            let mut oracle = crate::parse_html(html);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut full = crate::layout::LayoutEngine::new();
            engine.layout(&mut doc, 400.0);
            full.layout(&mut oracle, 400.0);
            assert!(has_layout_fragments(&doc.root));
            for hovered in [true, false, true, false] {
                doc.hovered_box = if hovered { doc.get_element_by_id("target").unwrap() } else { 0 };
                doc.hover_changed = true;
                engine.layout(&mut doc, 400.0);
                oracle.hovered_box = if hovered { oracle.get_element_by_id("target").unwrap() } else { 0 };
                oracle.style_dirty = true;
                full.layout(&mut oracle, 400.0);
                for name in ["target", "next"] {
                    let actual = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
                    let expected = oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap();
                    assert_eq!(actual.style, expected.style, "{name} hovered={hovered}");
                    assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
                }
                let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
                assert_eq!(target.style.background.background_color, if hovered { Color::rgb(0, 0, 255) } else { Color::TRANSPARENT });
            }
        }
    }

    #[test]
    fn native_outline_offset_reuses_geometry_without_hiding_box_changes() {
        let old = ComputedStyle::default();
        let mut focused = old.clone();
        focused.border.outline_offset = crate::types::CssLength::Px(2.0);
        assert_ne!(focused, old, "paint state must remain observable");
        assert!(focused.reuses_geometry_from(&old));
        assert!(old.reuses_geometry_from(&focused));
        focused.spacing.padding_left = CssLength::Px(1.0);
        assert!(!focused.reuses_geometry_from(&old), "actual box changes still require layout");
    }

    #[test]
    fn gmail_extension_shadow_reproducer_is_unrelated_to_search_state() {
        // Reduced from the saved Gmail extension template; no external fixture.
        let html = "<input id=gs_taif50 placeholder=Search><div data-lastpass-root style='position:absolute;top:0;left:0;height:0;width:0;display:initial'><template shadowrootmode=closed><div style='position:absolute;height:100vh;width:100vw;max-height:0;max-width:280px'><iframe data-lastpass-infield=true src='chrome-extension://example/webclient-infield.html'></iframe></div></template></div>";
        let doc = crate::parse_html(html);
        fn extension_host(node: &WebCore) -> Option<&WebCore> {
            if node.attributes.contains_key("data-lastpass-root") { return Some(node); }
            node.children.iter().find_map(extension_host)
        }
        assert!(extension_host(&doc.root).unwrap().shadow_root.is_some(),
            "the extension template must produce a real scoped tree");
        let search = doc.get_element_by_id("gs_taif50").unwrap();
        assert!(!shadow_state_requires_full_cascade(&doc.root, &[search].into_iter().collect()));
    }

    #[test]
    fn unrelated_extension_shadow_preserves_incremental_focus_value_and_hover() {
        let html = "<style>input:focus + label{color:blue}input:placeholder-shown + label{background:red}label:hover{color:green}.Ss7qXc.Iryyw :hover~.vA3Shd{color:orange}</style><input id=edit placeholder=Search><label id=status>Status</label><div id=extension data-lastpass-root><template shadowrootmode=closed><div><iframe data-lastpass-infield></iframe></div></template></div><div id=other>Other</div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let extension = doc.get_element_by_id("extension").unwrap();
        let shadow_style = doc.get_node(extension).unwrap().shadow_root.as_ref()
            .unwrap().children[0].style.clone();
        let other = doc.get_element_by_id("other").unwrap();
        let untouched = doc.get_node(other).unwrap().style.clone();
        let edit = doc.get_element_by_id("edit").unwrap();
        for phase in 0..3 {
            match phase {
                0 => { assert!(doc.set_focus_target(edit, false));
                    oracle.focused_box = oracle.get_element_by_id("edit").unwrap(); }
                1 => {
                    assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                        97, Some('a'), false, false, false, false));
                    assert!(oracle.process_key_event(crate::dom::HtmlEventType::KeyDown,
                        97, Some('a'), false, false, false, false));
                }
                _ => {
                    doc.prev_hovered_box = doc.hovered_box;
                    doc.hovered_box = doc.get_element_by_id("status").unwrap();
                    doc.hover_changed = true;
                    oracle.hovered_box = oracle.get_element_by_id("status").unwrap();
                    let old = build_hover_chain(&doc.root, doc.prev_hovered_box);
                    let new = build_hover_chain(&doc.root, doc.hovered_box);
                    mark_hover_match_changes(&mut doc, &old, &new);
                    fn broad_dirty(node: &WebCore) -> bool {
                        (matches!(node.tag.as_str(), "html" | "body") && node.cascade_dirty)
                            || node.children.iter().any(broad_dirty)
                    }
                    assert!(!doc.root.cascade_dirty && !broad_dirty(&doc.root),
                        "unrelated bare-hover sibling anchor must not dirty a page ancestor");
                }
            }
            assert!(!doc.style_dirty, "phase={phase}: unrelated shadow must not force full cascade");
            engine.layout(&mut doc, 400.0);
            oracle.style_dirty = true;
            full.layout(&mut oracle, 400.0);
            for name in ["edit", "status", "extension", "other"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                    oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                    "phase={phase} subject={name}");
            }
            let shadow = doc.get_node(extension).unwrap().shadow_root.as_ref().unwrap();
            let expected = oracle.get_node(oracle.get_element_by_id("extension").unwrap()).unwrap()
                .shadow_root.as_ref().unwrap();
            assert_eq!(shadow.children[0].style.as_ref(), expected.children[0].style.as_ref());
            assert!(std::sync::Arc::ptr_eq(&shadow_style, &shadow.children[0].style));
            assert!(std::sync::Arc::ptr_eq(&untouched, &doc.get_node(other).unwrap().style));
        }
    }

    #[test]
    fn shadow_state_targets_slots_and_host_dependencies_keep_scoped_fallback() {
        for content in ["<slot></slot>",
            "<style>:host-context(:focus-within){color:red}</style><span>Scoped</span>",
            "<style>.ancestor:focus-within span{color:red}</style><span>Scoped</span>",
            "<style>:is(:host(:focus), span){color:red}</style><span>Scoped</span>"] {
            let html = format!("<input id=edit><div id=host><template shadowrootmode=closed>{content}</template></div>");
            let doc = crate::parse_html(&html);
            assert!(shadow_state_requires_full_cascade(&doc.root, &HashSet::new()), "{content}");
        }
        let mut doc = crate::parse_html("<input id=edit><div id=host><template shadowrootmode=closed><input></template></div>");
        doc.viewport_w = 400.0;
        doc.style_dirty = false;
        doc.stylesheet = Stylesheet::default();
        let host = doc.get_element_by_id("host").unwrap();
        let target = doc.get_node(host).unwrap().shadow_root.as_ref().unwrap().children[0].node_id;
        assert!(!native_shadow_state_requires_full_cascade(&doc));
        let change = capture_native_state_change(&mut doc, NativeSelectorState::Focus);
        assert!(matches!(&change, NativeStateChange::Unaffected));
        doc.focused_box = target;
        finish_native_state_change(&mut doc, change);
        assert!(doc.style_dirty, "moving into shadow must retain scoped invalidation even after capture");
        assert!(shadow_state_requires_full_cascade(&doc.root, &[target].into_iter().collect()));
    }

    #[test]
    fn native_focus_changed_subjects_match_full_cascade_without_unrelated_subtree() {
        let html = "<style>.host:focus-within > label{background:red}input:focus + label{color:blue}input:focus-visible{outline:2px solid green}</style><div class=host><input id=edit type=checkbox><label id=status>Status</label></div><div id=unrelated><p>Unrelated</p></div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let unrelated = doc.get_element_by_id("unrelated").unwrap();
        let unchanged = doc.get_node(unrelated).unwrap().style.clone();
        let input = doc.get_element_by_id("edit").unwrap();
        for (focus, keyboard) in [(input, false), (input, true), (0, true)] {
            assert!(doc.set_focus_target(focus, keyboard));
            assert!(!doc.style_dirty, "native focus must not request full cascade");
            assert!(doc.native_state_dirty, "focus={focus} keyboard={keyboard}");
            engine.layout(&mut doc, 400.0);
            oracle.focused_box = if focus == 0 { 0 } else { oracle.get_element_by_id("edit").unwrap() };
            oracle.keyboard_focus = keyboard;
            oracle.style_dirty = true;
            full.layout(&mut oracle, 400.0);
            for name in ["edit", "status", "unrelated"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                    oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name} focus={focus} keyboard={keyboard}");
            }
            assert!(std::sync::Arc::ptr_eq(&unchanged, &doc.get_node(unrelated).unwrap().style));
        }
    }

    #[test]
    fn native_text_focus_modality_preserves_matching_focus_visible_without_restyle() {
        let html = "<style>input:focus-visible{outline:2px solid green}</style><input id=edit><div id=other>Other</div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let input = doc.get_element_by_id("edit").unwrap();
        assert!(doc.set_focus_target(input, false));
        engine.layout(&mut doc, 400.0);
        let style = doc.get_node(input).unwrap().style.clone();
        assert_eq!(style.border.outline_width, crate::types::CssLength::Px(2.0));
        assert!(doc.set_focus_target(input, true));
        assert!(!doc.style_dirty && !doc.native_state_dirty && !doc.has_dirty_layout());
        assert!(std::sync::Arc::ptr_eq(&style, &doc.get_node(input).unwrap().style));
        oracle.focused_box = oracle.get_element_by_id("edit").unwrap();
        oracle.keyboard_focus = true;
        oracle.style_dirty = true;
        full.layout(&mut oracle, 400.0);
        for name in ["edit", "other"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name}");
        }
    }

    #[test]
    fn native_value_first_edit_matches_full_cascade_and_preserves_dom_dirty() {
        let html = "<style>input:placeholder-shown + label{background:red}.host:has(input:valid) label{color:blue}input:user-valid{border-color:green}</style><div class=host><input id=edit required placeholder=Search><label id=status>Status</label></div><div id=unrelated>Unrelated</div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        doc.focused_box = doc.get_element_by_id("edit").unwrap();
        oracle.focused_box = oracle.get_element_by_id("edit").unwrap();
        let unrelated = doc.get_element_by_id("unrelated").unwrap();
        let unchanged = doc.get_node(unrelated).unwrap().style.clone();
        for ch in ['a', 'b'] {
            assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown, ch as u32, Some(ch), false, false, false, false));
            assert!(oracle.process_key_event(crate::dom::HtmlEventType::KeyDown, ch as u32, Some(ch), false, false, false, false));
            assert!(!doc.style_dirty);
            assert_eq!(doc.native_state_dirty, ch == 'a');
            if doc.native_state_dirty { engine.layout(&mut doc, 400.0); }
            oracle.style_dirty = true;
            full.layout(&mut oracle, 400.0);
            for name in ["edit", "status"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                    oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name} ch={ch}");
            }
            assert!(std::sync::Arc::ptr_eq(&unchanged, &doc.get_node(unrelated).unwrap().style));
        }
        doc.style_dirty = true;
        doc.process_key_event(crate::dom::HtmlEventType::KeyDown, 99, Some('c'), false, false, false, false);
        assert!(doc.style_dirty, "native state must never clear DOM/CSSOM invalidation");
    }

    #[test]
    fn native_focus_without_matching_rules_skips_state_cascade() {
        let mut doc = crate::parse_html("<input id=edit>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".absent:focus{color:red}");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let id = doc.get_element_by_id("edit").unwrap();
        assert!(doc.set_focus_target(id, false));
        assert!(!doc.style_dirty && !doc.native_state_dirty && !doc.has_dirty_layout());
    }

    #[test]
    fn native_focus_through_anonymous_wrapper_preserves_dom_child_selectors() {
        let html = "<style>.host > input:focus + label{color:red}.host > label:nth-child(2){background:blue}</style><div class=host><input id=edit><label id=status>Status</label><div id=other>Block sibling</div></div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        assert!(has_layout_fragments(&doc.root), "fixture must exercise the real layout wrapper");
        let other = doc.get_element_by_id("other").unwrap();
        let untouched = doc.get_node(other).unwrap().style.clone();
        let input = doc.get_element_by_id("edit").unwrap();
        assert!(doc.set_focus_target(input, false));
        assert!(!doc.style_dirty && doc.native_state_dirty);
        engine.layout(&mut doc, 400.0);
        oracle.focused_box = oracle.get_element_by_id("edit").unwrap();
        oracle.style_dirty = true;
        full.layout(&mut oracle, 400.0);
        for name in ["edit", "status", "other"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name}");
        }
        assert!(std::sync::Arc::ptr_eq(&untouched, &doc.get_node(other).unwrap().style));
        assert_eq!(doc.get_node(doc.get_element_by_id("status").unwrap()).unwrap().style.text.color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn native_checked_match_delta_preserves_radio_siblings_and_relational_styles() {
        let html = "<style>input:checked + label{color:red}.host:has(input:checked) .status{background:blue}</style><div class=host><input id=a type=radio name=g checked><label id=la>A</label><input id=b type=radio name=g><label id=lb>B</label><span class=status id=status>Status</span></div><div id=other>Unrelated</div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let target = doc.get_element_by_id("b").unwrap();
        assert!(doc.activate_control_click(target));
        for (name, checked) in [("a", false), ("b", true)] {
            let id = doc.get_element_by_id(name).unwrap();
            assert_eq!(doc.get_node(id).unwrap().checkedness, checked);
            let id = oracle.get_element_by_id(name).unwrap();
            oracle.find_webcore_mut(id).unwrap().checkedness = checked;
        }
        assert!(!doc.style_dirty && doc.native_state_dirty);
        let other = doc.get_element_by_id("other").unwrap();
        let untouched = doc.get_node(other).unwrap().style.clone();
        engine.layout(&mut doc, 400.0);
        oracle.style_dirty = true;
        full.layout(&mut oracle, 400.0);
        for name in ["a", "b", "la", "lb", "status"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(), "{name}");
        }
        assert!(std::sync::Arc::ptr_eq(&untouched, &doc.get_node(other).unwrap().style));
    }

    #[test]
    fn hover_changed_subjects_preserve_sibling_container_and_unrelated_styles() {
        let html = "<style>.card:hover ~ .card{background:red}.card:hover{color:blue}</style><div id=strip><div class=card id=a>A</div><div class=card id=b>B</div><div class=card id=c>C</div></div><div id=unrelated>Other</div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        full.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        full.layout(&mut oracle, 400.0);
        let strip = doc.get_element_by_id("strip").unwrap();
        let unrelated = doc.get_element_by_id("unrelated").unwrap();
        let strip_style = doc.get_node(strip).unwrap().style.clone();
        let unrelated_style = doc.get_node(unrelated).unwrap().style.clone();
        for name in [Some("a"), Some("b"), None] {
            doc.hovered_box = name.map(|name| doc.get_element_by_id(name).unwrap()).unwrap_or(0);
            doc.hover_changed = true;
            engine.layout(&mut doc, 400.0);
            oracle.hovered_box = name.map(|name| oracle.get_element_by_id(name).unwrap()).unwrap_or(0);
            oracle.style_dirty = true;
            full.layout(&mut oracle, 400.0);
            for subject in ["a", "b", "c"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(subject).unwrap()).unwrap().style.as_ref(),
                    oracle.get_node(oracle.get_element_by_id(subject).unwrap()).unwrap().style.as_ref(), "{subject} hover={name:?}");
            }
            assert!(std::sync::Arc::ptr_eq(&strip_style, &doc.get_node(strip).unwrap().style));
            assert!(std::sync::Arc::ptr_eq(&unrelated_style, &doc.get_node(unrelated).unwrap().style));
        }
    }

    fn mark_subject(node: &mut WebCore, id: u32) -> bool {
        if node.node_id == id {
            node.cascade_dirty = true;
            return true;
        }
        let found = node.children.iter_mut().fold(false, |found, child|
            mark_subject(child, id) || found);
        node.has_dirty_descendant |= found;
        found
    }

    #[test]
    fn incremental_dirty_subject_matches_full_sibling_relational_focus_and_url_context() {
        let html = "<style>.host{--ink:#135724}#status{color:var(--ink);background:white}input:checked + #status{color:red}.host:has(input:checked) #status{background:blue}.host:focus-within #status{border-color:green}#status:target{outline:2px solid purple}a:local-link{color:orange}a:nth-last-child(1 of .link){background:yellow}</style><div class=host><input id=check type=checkbox><label id=status>Status</label><a id=link class=link href='https://example.test/page#status'>Link</a><span>Other</span></div>";
        let mut doc = crate::parse_html(html);
        let mut oracle = crate::parse_html(html);
        doc.base_url = "https://example.test/page#status".into();
        oracle.base_url = doc.base_url.clone();
        let mut engine = crate::layout::LayoutEngine::new();
        let mut oracle_engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        oracle_engine.layout(&mut oracle, 400.0);
        let input = doc.get_element_by_id("check").unwrap();
        let oracle_input = oracle.get_element_by_id("check").unwrap();
        let target = doc.get_element_by_id("status").unwrap();
        let link = doc.get_element_by_id("link").unwrap();
        for checked in [true, false, true] {
            doc.find_webcore_mut(input).unwrap().checkedness = checked;
            oracle.find_webcore_mut(oracle_input).unwrap().checkedness = checked;
            doc.focused_box = if checked { input } else { 0 };
            oracle.focused_box = if checked { oracle_input } else { 0 };
            assert!(mark_subject(&mut doc.root, target));
            assert!(mark_subject(&mut doc.root, link));
            let root_font = doc.root_font_px();
            let focus = doc.focused_box;
            apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
                None, root_font, 400.0, doc.viewport_h, focus, false,
                &HashSet::new(), 0, target, &doc.base_url, &INACTIVE_SELECTOR_STATE);
            clear_cascade_dirty(&mut doc.root);
            oracle.style_dirty = true;
            oracle_engine.layout(&mut oracle, 400.0);
            for name in ["status", "link"] {
                let actual = doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap();
                let expected = oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap();
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "exact full cascade parity checked={checked} subject={name}");
            }
            assert_eq!(doc.get_node(target).unwrap().style.text.color,
                if checked { Color::rgb(255, 0, 0) } else { Color::rgb(19, 87, 36) });
            assert_eq!(doc.get_node(target).unwrap().style.border.outline_width, oracle.get_node(
                oracle.get_element_by_id("status").unwrap()).unwrap().style.border.outline_width);
            assert_eq!(doc.get_node(link).unwrap().style.text.color, Color::rgb(255, 165, 0));
        }
    }

    #[test]
    fn incremental_context_preserves_target_within_without_relational_sheet_flags() {
        let mut doc = crate::parse_html("<div class=host><span id=status>Status</span></div>");
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(".host:target-within #status{color:red}");
        doc.stylesheet.rebuild_index();
        assert!(!doc.stylesheet.has_ancestor_has_rules && !doc.stylesheet.has_sibling_sensitive_rules);
        let id = doc.get_element_by_id("status").unwrap();
        let url = "https://example.test/page#status";
        apply_cascade_vp_hover_target_url_with_active(&mut doc.root, &doc.stylesheet,
            None, 16.0, 400.0, 300.0, 0, false, &HashSet::new(), id, url, 0);
        let expected = doc.get_node(id).unwrap().style.clone();
        assert_eq!(expected.text.color, Color::rgb(255, 0, 0));
        std::sync::Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).text.color = Color::rgb(0, 0, 0);
        assert!(mark_subject(&mut doc.root, id));
        apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
            None, 16.0, 400.0, 300.0, 0, false, &HashSet::new(), 0, id, url, &INACTIVE_SELECTOR_STATE);
        assert_eq!(doc.get_node(id).unwrap().style.as_ref(), expected.as_ref());
    }

    #[test]
    fn sibling_hover_cards_match_full_cascade_on_enter_move_and_leave() {
        for combinator in ["~", "+"] {
            let html = format!(
                "<style>.mini-card{{display:block;width:60px;height:40px;color:black;background:white}}.mini-card:hover{{color:red}}.mini-card:hover {combinator} .mini-card{{transform:translateX(20px);background:blue}}</style><div id=strip><div class=mini-card id=a>A</div><div class=mini-card id=b>B</div><div class=mini-card id=c>C</div></div><div id=unrelated>Other</div>"
            );
            let mut doc = crate::html::parse_html(&html);
            let mut oracle = crate::html::parse_html(&html);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut oracle_engine = crate::layout::LayoutEngine::new();
            engine.layout(&mut doc, 400.0);
            oracle_engine.layout(&mut oracle, 400.0);
            let base: Vec<_> = ["a", "b", "c"].iter().map(|name| {
                doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.clone()
            }).collect();
            for target in [Some("a"), Some("b"), None] {
                doc.prev_hovered_box = doc.hovered_box;
                doc.hovered_box = target.map_or(0, |name| doc.get_element_by_id(name).unwrap());
                doc.hover_changed = true;
                assert!(!doc.style_dirty);
                engine.layout(&mut doc, 400.0);
                assert!(!doc.style_dirty);
                oracle.hovered_box = target.map_or(0, |name| oracle.get_element_by_id(name).unwrap());
                oracle.style_dirty = true;
                oracle_engine.layout(&mut oracle, 400.0);
                for (index, name) in ["a", "b", "c"].iter().enumerate() {
                    let actual = &doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style;
                    let expected = &oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style;
                    assert_eq!(actual.as_ref(), expected.as_ref(), "{combinator} {target:?} {name}");
                    let shifted = match target {
                        Some("a") => index == 1 || (combinator == "~" && index == 2),
                        Some("b") => index == 2,
                        _ => false,
                    };
                    assert_eq!(!actual.effects.css_transform.ops.is_empty(), shifted, "{combinator} {target:?} {name}");
                    if target.is_none() {
                        assert_eq!(actual.as_ref(), base[index].as_ref(), "reset {name}");
                    }
                }
            }
        }
    }

    #[test]
    fn unrelated_sibling_hover_selector_does_not_dirty_card_container() {
        let mut doc = crate::html::parse_html(
            "<style>.elsewhere:hover ~ .elsewhere{color:red}</style><div id=strip><div class=mini-card id=a>A</div><div class=mini-card>B</div></div><div class=elsewhere>Other</div>",
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        let id = doc.get_element_by_id("a").unwrap();
        let chain = build_hover_chain(&doc.root, id);
        mark_hover_dirty(&mut doc.root, &doc.stylesheet, &HashSet::new(), &chain,
            doc.stylesheet.has_hover_descendant_rules, &doc.hover_sensitive_nodes);
        let strip = doc.get_node(doc.get_element_by_id("strip").unwrap()).unwrap();
        assert!(!strip.cascade_dirty);
        assert!(!doc.root.cascade_dirty);
    }

    #[test]
    fn path_only_hover_selects_no_nodes_and_preserves_generated_content() {
        let mut doc = crate::html::parse_html(
            "<style>.host:has(.child) .target{color:red}.target::before{content:'prefix'}</style><div class=host><span class=child></span><div class=target id=target>Text</div></div>",
        );
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        assert!(doc.stylesheet.has_ancestor_has_rules);
        let id = doc.get_element_by_id("target").unwrap();
        let before = doc.get_node(id).unwrap().clone();
        doc.root.has_dirty_descendant = true;
        assert!(incremental_match_node_ids(&doc.root).is_empty());
        apply_cascade_incremental_with_active(
            &mut doc.root,
            &doc.stylesheet,
            None,
            16.0,
            400.0,
            300.0,
            0,
            false,
            &HashSet::new(),
            0,
        );
        let after = doc.get_node(id).unwrap();
        assert_eq!(after.style, before.style);
        assert_eq!(after.children.len(), before.children.len());
        for (after, before) in after.children.iter().zip(&before.children) {
            assert_eq!(after.tag, before.tag);
            assert_eq!(after.text, before.text);
        }
    }

    #[test]
    fn dirty_subtree_still_selects_descendants_for_relational_matching() {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        root.cascade_dirty = true;
        let mut child = WebCore::new("span");
        child.node_id = 2;
        root.children.push(child);
        assert_eq!(incremental_match_node_ids(&root), HashSet::from([1, 2]));
    }
}

struct RetainedInlineFragments {
    fragments: Vec<(usize, usize, WebCore)>,
    nodes: Vec<(u32, String, String, usize, usize, usize, std::sync::Arc<ComputedStyle>)>,
}

fn retain_dirty_inline_fragments(root: &mut WebCore) -> HashMap<u32, RetainedInlineFragments> {
    fn walk(node: &mut WebCore, recascading: bool, retained: &mut HashMap<u32, RetainedInlineFragments>) {
        let recascading = recascading || node.cascade_dirty;
        if !recascading && !node.has_dirty_descendant { return; }
        // Child-first capture leaves a logical tree for the parent's proof.
        for child in &mut node.children { walk(child, recascading, retained); }
        if node.node_id != 0 && let Some(fragments) = RetainedInlineFragments::take(node, recascading) {
            retained.insert(node.node_id, fragments);
        }
    }
    let mut retained = HashMap::new();
    walk(root, false, &mut retained);
    retained
}

fn restore_inline_fragments(root: &mut WebCore, retained: &mut HashMap<u32, RetainedInlineFragments>) {
    if retained.is_empty() { return; }
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        // Parent-first restoration validates against still-normalized children.
        if let Some(fragments) = retained.remove(&node.node_id) { fragments.restore(node); }
        if retained.is_empty() { break; }
        pending.extend(node.children.iter_mut().rev());
    }
}

impl RetainedInlineFragments {
    fn take(root: &mut WebCore, recascading: bool) -> Option<Self> {
        let selected = |child: &WebCore| child.tag == "anonymous-block"
            && (recascading || child.cascade_dirty || child.has_dirty_descendant);
        if !root.children.iter().any(selected) {
            return None;
        }
        let profile = std::env::var_os("WEBCORE_PROFILE_HOVER_REUSE").is_some();
        let mut nodes = Vec::new();
        let mut pending = vec![(root as &WebCore, true, false)];
        while let Some((node, parent, transparent)) = pending.pop() {
            if node.shadow_root.is_some()
                || node.style.before_style.is_some() || node.style.after_style.is_some()
                || node.style.first_line_style.is_some() || node.style.first_letter_style.is_some()
                || !node.style.counter_reset.is_empty() || !node.style.counter_increment.is_empty()
                || !node.style.counter_set.is_empty() || node.style.is_list_item()
                || node.layout.inline_runs.iter().any(|run|
                    run.style.box_.text_decoration.has_lines())
            {
                if profile { eprintln!("[webcore fragment-reuse] capture-rejected owner={} node={} tag={} decorated={}",
                    root.node_id, node.node_id, node.tag, node.layout.inline_runs.iter().any(|run|
                        run.style.box_.text_decoration.has_lines())); }
                return None;
            }
            if is_layout_fragment(node) {
                if node.tag != "anonymous-block" { return None; }
                // Retained text must resolve its paint through the live children,
                // not an unrefreshable synthetic run style.
                if node.layout.inline_runs.iter().any(|run| run.path.is_empty()
                    || run.metrics.is_none()
                    || run.path.iter().try_fold(node, |source, &index| source.children.get(index)).is_none())
                {
                    if profile { eprintln!("[webcore fragment-reuse] capture-rejected owner={} reason=run-source", root.node_id); }
                    return None;
                }
            }
            if !transparent {
                let child_count = if parent {
                    node.children.iter().map(|child| if selected(child) {
                        child.children.len()
                    } else { 1 }).sum()
                } else { node.children.len() };
                nodes.push((node.node_id, node.tag.clone(), node.text.clone(), child_count,
                    node.layout.line_cache.len(), node.layout.inline_runs.len(), node.style.clone()));
            }
            for child in node.children.iter().rev() {
                if is_layout_fragment(child) && (!parent || child.tag != "anonymous-block") {
                    if profile { eprintln!("[webcore fragment-reuse] capture-rejected owner={} reason=nested-fragment", root.node_id); }
                    return None;
                }
                pending.push((child, false, parent && selected(child)));
            }
        }
        let mut fragments = Vec::new();
        for mut child in std::mem::take(&mut root.children) {
            if selected(&child) {
                let start = root.children.len();
                let count = child.children.len();
                root.children.append(&mut child.children);
                fragments.push((start, count, child));
            } else { root.children.push(child); }
        }
        root.layout.layout_dirty = true;
        Some(Self { fragments, nodes })
    }

    fn restore(self, root: &mut WebCore) {
        let profile = std::env::var_os("WEBCORE_PROFILE_HOVER_REUSE").is_some();
        let mut expected = self.nodes.iter();
        let mut pending = vec![root as &WebCore];
        while let Some(node) = pending.pop() {
            let Some((id, tag, text, children, lines, runs, style)) = expected.next() else { return; };
            if node.node_id != *id || node.tag != *tag || node.text != *text
                || node.children.len() != *children
                || node.layout.line_cache.len() != *lines || node.layout.inline_runs.len() != *runs
                || !node.style.reuses_geometry_from_with_paint_color(style)
            {
                if profile { eprintln!("[webcore fragment-reuse] restore-rejected owner={} node={} tag={} children={}->{} lines={}->{} runs={}->{} style-compatible={}",
                    root.node_id, node.node_id, node.tag, children, node.children.len(), lines,
                    node.layout.line_cache.len(), runs, node.layout.inline_runs.len(),
                    node.style.reuses_geometry_from_with_paint_color(style));
                    if !node.style.reuses_geometry_from_with_paint_color(style) {
                        let mut comparable = node.style.as_ref().clone();
                        comparable.text.color = style.text.color;
                        eprintln!("[webcore fragment-reuse] {}", crate::layout::hover_reuse_style_difference(style, &comparable));
                    }
                }
                return;
            }
            pending.extend(node.children.iter().rev());
        }
        if expected.next().is_some() { return; }
        let mut style = ComputedStyle::default();
        style.inherit_from(&root.style);
        style.box_.display = Display::Block;
        if self.fragments.iter().any(|(_, _, fragment)|
            !style.reuses_geometry_from_with_paint_color(&fragment.style))
        {
            if profile { eprintln!("[webcore fragment-reuse] restore-rejected owner={} reason=fragment-style", root.node_id); }
            return;
        }
        // Reverse insertion keeps the recorded logical sibling offsets valid.
        for (start, count, mut fragment) in self.fragments.into_iter().rev() {
            fragment.children.extend(root.children.drain(start..start + count));
            if style != *fragment.style {
                fragment.style = std::sync::Arc::new(style.clone());
            }
            fragment.layout.paint_dirty = true;
            root.children.insert(start, fragment);
        }
    }
}

fn apply_cascade_incremental_walk(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    ancestors: &mut Vec<AncestorInfo>,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    target_id: u32,
    document_url: &str,
    inherited_vars: &crate::types::var_map::VarMap,
    candidates_buf: &mut Vec<usize>,
    counters: &mut crate::css::cascade::CounterState,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    mut precomputed: Option<&mut crate::css::cascade::MatchMap>,
    share_cache: &mut crate::css::cascade::ShareCache,
    // A host's slotted light child: its slot's `::slotted()` rules.
    slotted: Option<&super::details_slot::SlottedFor<'_>>,
) {
    // SKIP: neither this node nor any descendant needs work
    if !node.cascade_dirty && !node.has_dirty_descendant {
        return;
    }

    if node.cascade_dirty {
        // Only this subtree will be recascaded. Unwrapping unrelated layout
        // fragments makes every hover invalidate the rest of the document.
        crate::layout::block::unwrap_all_anonymous_blocks(node);
        // Full re-cascade of this node (delegates to the existing cascade logic)
        // apply_cascade_inner handles this node AND recurses into all children,
        // which is correct because when a parent's hover state changes,
        // children may inherit different values or match descendant selectors differently.
        let cascade_root_font_px = if node.tag.eq_ignore_ascii_case("html") {
            ComputedStyle::INITIAL_FONT_SIZE_PX
        } else {
            root_font_px
        };
        apply_cascade_inner(
            node,
            stylesheet,
            parent_style,
            cascade_root_font_px,
            ancestors,
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            target_id,
            document_url,
            inherited_vars,
            candidates_buf,
            counters,
            hover_chain,
            focus_within_chain,
            active_chain,
            &[],
            &Default::default(),
            &[],
            &[],
            share_cache,
            precomputed.as_deref_mut(), slotted,
        );
        return;
    }

    // has_dirty_descendant only — don't re-cascade this node, just recurse into children
    let anc = AncestorInfo { shadow_host: false,
        focus_host: super::matching::is_focus_host(node, focused_box, focus_within_chain),
        tag: node.tag.clone(),
        namespaces: node.namespaces.clone(),
        attributes: std::sync::Arc::new(node.attributes.clone()),
        auto_direction: super::matching::auto_direction(node),
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        node_id: node.node_id,
        siblings: Default::default(),
        prev_siblings: std::sync::Arc::new(Vec::new()),
    };
    ancestors.push(anc);

    let parent_s = node.style.clone();
    let child_count = node.children.len();
    let dirty_children = {
        let positions = super::matching::expanded_name_positions(node.children.iter());
        node.children
            .iter()
            .enumerate()
            .filter_map(|(i, child)| {
                (child.cascade_dirty || child.has_dirty_descendant).then_some((
                    i,
                    positions[i].0,
                    positions[i].1,
                ))
            })
            .collect::<Vec<_>>()
    };
    // css-scoping-1 §3.1: a host's slotted light child inherits from its
    // slot, whose style is current (a shadow-tree change recascades the
    // host); HTML §15.3.8: a details' from `::details-content`.
    let details_slot = super::details_slot::FlatTreeParents::of(node);
    let host_info = node.shadow_root.is_some().then(|| crate::css::cascade::projected_ancestor_info(node));
    let slotted_scope = node.shadow_root.as_deref().zip(host_info).and_then(|(shadow, host)|
        super::details_slot::SlottedScope::of(shadow, &node.children, host));
    for (i, t_idx, t_count) in dirty_children {
        let slotted = slotted_scope.as_ref().and_then(|scope| scope.for_child(i));
        let child = &mut node.children[i];
        let parent_style = super::details_slot::FlatTreeParents::parent_style(details_slot.as_ref(), &parent_s, i, child);
        apply_cascade_incremental_walk(
            child,
            stylesheet,
            Some(parent_style.as_ref()),
            root_font_px,
            ancestors,
            i,
            child_count,
            t_idx,
            t_count,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            target_id,
            document_url,
            &parent_style.custom_props,
            candidates_buf,
            counters,
            hover_chain,
            focus_within_chain,
            active_chain,
            precomputed.as_deref_mut(),
            share_cache,
            slotted.as_ref(),
        );
    }

    ancestors.pop();
}

/// Build the set of element pointers from root to the hovered element (hover chain).
/// Returns empty set if target is null or not found in the tree.
pub fn build_hover_chain(
    root: &crate::types::WebCore,
    target: u32,
) -> std::collections::HashSet<u32> {
    if target == 0 {
        return std::collections::HashSet::new();
    }
    fn walk(node: &crate::types::WebCore, target: u32, path: &mut Vec<u32>) -> bool {
        #[cfg(test)]
        HOVER_CHAIN_WALK_VISITS.with(|count| count.set(count.get() + 1));
        path.push(node.node_id);
        if node.node_id != 0 && node.node_id == target {
            return true;
        }
        for child in node.effective_children() {
            if walk(child, target, path) {
                return true;
            }
        }
        // A shadow host renders its effective children, but its light DOM is
        // still part of the document and may hold the original node ids for
        // slotted content. Hit testing and layout use effective children; this
        // fallback keeps :hover state aligned with document identity too.
        if let Some(shadow) = node.shadow_root.as_deref() {
            for child in &node.children {
                if walk(child, target, path) {
                    // Before layout projects it (or after a mutation
                    // unprojected it), a slotted node sits in the light tree
                    // only. In the flat tree its parent is its assigned slot
                    // (selectors-4 §9.4 `:focus-within`, §9.5 `:hover`), so
                    // the slot and its shadow ancestors join the chain
                    // (`types::slots::assigned_slot`, the rule projection
                    // uses). After projection the walk above already found
                    // the projected copy under the slot.
                    if let Some(slot) = crate::types::slots::assigned_slot(shadow, child) {
                        let mut slot_path = Vec::new();
                        for shadow_child in &shadow.children {
                            if walk(shadow_child, slot.node_id, &mut slot_path) {
                                break;
                            }
                        }
                        path.extend(slot_path);
                    }
                    return true;
                }
            }
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    walk(root, target, &mut path);
    path.into_iter().collect()
}

/// Fast hover style swap — avoids full re-cascade on hover-only changes.
///
/// Walks the tree and swaps `style` ↔ `hover_style` for elements whose hover
/// state has changed.  Also creates/removes positioned `::before`/`::after`
/// pseudo-element children as needed.
///
/// Returns `true` if any style was changed (caller should re-layout).
pub fn swap_hover_state(
    root: &mut crate::types::WebCore,
    hover_chain: &std::collections::HashSet<u32>,
) -> bool {
    swap_hover_inner(root, hover_chain, false)
}

fn swap_hover_inner(
    node: &mut crate::types::WebCore,
    hover_chain: &std::collections::HashSet<u32>,
    ancestor_in_chain: bool,
) -> bool {
    // Skip synthetic pseudo-element children — their style is set by their parent
    if node.tag == "::before" || node.tag == "::after" || node.tag == "::first-letter" {
        return false;
    }

    let self_in_chain = node.node_id != 0 && hover_chain.contains(&node.node_id);
    let in_hover = ancestor_in_chain || self_in_chain;
    let mut changed = false;

    // Swap style ↔ hover_style when the hover state differs from the current applied state
    if node.style.hover_style.is_some() {
        let should_hover = in_hover;
        if should_hover != node.hover_applied {
            // Swap: style becomes the other variant, hover_style stores the current
            let other = std::sync::Arc::make_mut(&mut node.style)
                .hover_style
                .take()
                .unwrap();
            // Preserve hover_style/active_style/visited_style from the base side
            let _hs_backup = std::sync::Arc::make_mut(&mut node.style).hover_style.take(); // already None after take above
            let as_backup = std::sync::Arc::make_mut(&mut node.style)
                .active_style
                .take();
            let vs_backup = std::sync::Arc::make_mut(&mut node.style)
                .visited_style
                .take();
            // Preserve before/after pseudo styles from the incoming variant
            // (the other style may have different before_style/before_content)
            let cur_before_style = std::sync::Arc::make_mut(&mut node.style)
                .before_style
                .take();
            let cur_before_content =
                std::mem::take(&mut std::sync::Arc::make_mut(&mut node.style).before_content);
            let cur_after_style = std::sync::Arc::make_mut(&mut node.style).after_style.take();
            let cur_after_content =
                std::mem::take(&mut std::sync::Arc::make_mut(&mut node.style).after_content);
            let cur_selection_style = std::sync::Arc::make_mut(&mut node.style)
                .selection_style
                .take();
            let cur_marker_style = std::sync::Arc::make_mut(&mut node.style)
                .marker_style
                .take();
            let cur_marker_content =
                std::mem::take(&mut std::sync::Arc::make_mut(&mut node.style).marker_content);
            let cur_placeholder_style = std::sync::Arc::make_mut(&mut node.style)
                .placeholder_style
                .take();
            let cur_backdrop_style = std::sync::Arc::make_mut(&mut node.style)
                .backdrop_style
                .take();
            let cur_details_content_style = std::sync::Arc::make_mut(&mut node.style)
                .details_content_style
                .take();
            let cur_spelling_error_style = std::sync::Arc::make_mut(&mut node.style)
                .spelling_error_style
                .take();
            let cur_grammar_error_style = std::sync::Arc::make_mut(&mut node.style)
                .grammar_error_style
                .take();
            let cur_first_line_style = std::sync::Arc::make_mut(&mut node.style)
                .first_line_style
                .take();
            let cur_first_letter_style = std::sync::Arc::make_mut(&mut node.style)
                .first_letter_style
                .take();

            let cur_style = std::mem::replace(&mut node.style, std::sync::Arc::new(*other));
            // Store the old style as the new hover_style (for swapping back)
            // ⛔ `cur_style` is an `Arc` now. Take the value OUT of it when
            // this node is its only owner — which is the common case here,
            // since a hovered element is excluded from sharing — and fall back
            // to a clone only when it really is shared.
            let mut stored =
                Box::new(std::sync::Arc::try_unwrap(cur_style).unwrap_or_else(|a| (*a).clone()));
            stored.hover_style = None;
            stored.active_style = None;
            stored.visited_style = None;
            // Preserve the old before/after in the stored style
            stored.before_style = cur_before_style;
            stored.before_content = cur_before_content;
            stored.after_style = cur_after_style;
            stored.after_content = cur_after_content;
            stored.selection_style = cur_selection_style;
            stored.marker_style = cur_marker_style;
            stored.marker_content = cur_marker_content;
            stored.placeholder_style = cur_placeholder_style;
            stored.backdrop_style = cur_backdrop_style;
            stored.details_content_style = cur_details_content_style;
            stored.spelling_error_style = cur_spelling_error_style;
            stored.grammar_error_style = cur_grammar_error_style;
            stored.first_line_style = cur_first_line_style;
            stored.first_letter_style = cur_first_letter_style;
            let old_inherited_style = (*stored).clone();

            std::sync::Arc::make_mut(&mut node.style).hover_style = Some(stored);
            std::sync::Arc::make_mut(&mut node.style).active_style = as_backup;
            std::sync::Arc::make_mut(&mut node.style).visited_style = vs_backup;
            let new_inherited_style = node.style.clone();
            crate::css::inherit::sync_inherited_children_after_style_swap(
                node,
                &old_inherited_style,
                &new_inherited_style,
            );
            node.hover_applied = should_hover;
            changed = true;

            // The same builder the full cascade uses: a hover swap that
            // decided differently left the two passes with different boxes.
            crate::css::cascade::build_pseudo_element_boxes(node);
        }
    }

    for child in &mut node.children {
        changed |= swap_hover_inner(child, hover_chain, in_hover);
        // A swapped shadow host is left for the cascade
        // (`sync_inherited_children_after_style_swap`): the incremental walk
        // reaches it through this path.
        node.has_dirty_descendant |= child.cascade_dirty || child.has_dirty_descendant;
    }

    changed
}

#[allow(clippy::too_many_arguments)]
/// The DOM depth past which the cascade stops descending: the limit every
/// pass shares, `layout::stack_guard::MAX_TREE_DEPTH` (600), a fixed
/// hostile-input limit above the HTML parser's DOM cap of 513. Runtime
/// checks go through `stack_guard::cascade_depth_allows`/`max_tree_depth`.
pub(crate) const MAX_CASCADE_DEPTH: usize = crate::layout::stack_guard::MAX_TREE_DEPTH;

#[cfg(test)]
mod viewport_style_invalidation_tests {
    use super::*;

    fn style<'a>(doc: &'a Document, id: &str) -> &'a std::sync::Arc<ComputedStyle> {
        &doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style
    }

    fn full(doc: &mut Document, viewport: (f32, f32)) {
        doc.stylesheet.rebuild_index();
        apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
            ComputedStyle::INITIAL_FONT_SIZE_PX, viewport.0, viewport.1, 0, false);
        clear_cascade_dirty(&mut doc.root);
        clear_descendant_dirty(&mut doc.root);
    }

    fn incremental(doc: &mut Document, viewport: (f32, f32)) {
        let root_font = doc.root_font_px();
        apply_cascade_incremental_with_context(&mut doc.root, &doc.stylesheet,
            None, root_font, viewport.0, viewport.1, 0, false,
            &HashSet::new(), 0, 0, "", &INACTIVE_SELECTOR_STATE);
        clear_cascade_dirty(&mut doc.root);
        clear_descendant_dirty(&mut doc.root);
    }

    fn parity(doc: &Document, oracle: &Document, ids: &[&str]) {
        for id in ids { assert_eq!(style(doc, id).as_ref(), style(oracle, id).as_ref(), "{id}"); }
    }

    fn refresh(doc: &mut Document, viewport: (f32, f32)) {
        let root_font = doc.root_font_px();
        apply_cascade_incremental_with_viewport_refresh(&mut doc.root, &doc.stylesheet,
            None, root_font, viewport.0, viewport.1, 0, false, &HashSet::new(), 0, 0, "", &INACTIVE_SELECTOR_STATE);
        clear_cascade_dirty(&mut doc.root);
        clear_descendant_dirty(&mut doc.root);
    }

    #[test]
    fn viewport_refresh_restyles_only_descendants_given_different_values() {
        let cases = [
            // Only the subject changes; its descendants keep their styles.
            ("<style>html{min-height:calc(100vh - 0px);order:calc(1vh / 1px)}#leaf{order:2}</style><div id=a><p id=b><b id=leaf>x</b></p></div>",
                &["a", "b", "leaf"][..], &["a", "b", "leaf"][..]),
            // Explicit inheritance of a non-inherited value follows the subject.
            ("<style>#p{z-index:calc(1vh / 1px)}#c{z-index:inherit}</style><div id=p><div id=c><i id=g>x</i></div></div>",
                &["p", "c", "g"][..], &["g"][..]),
            // Inherited values pass to the whole subtree.
            ("<style>#p{font-size:calc(2vh)}#c{order:calc(1em / 1px)}</style><div id=p><div id=c><i id=g>x</i></div></div>",
                &["p", "c", "g"][..], &[][..]),
            // A subject's registered variable reaches its unmarked users.
            ("<style>@property --h{syntax:'<length>';inherits:true;initial-value:0px}#p{--h:calc(1vh)}#c{order:calc(var(--h) / 1px)}</style><div id=p><div id=c><i id=g>x</i></div></div>",
                &["p", "c", "g"][..], &[][..]),
        ];
        for (html, ids, kept) in cases {
            let mut doc = crate::parse_html(html);
            let mut old = (800.0, 600.0);
            full(&mut doc, old);
            for next in [(800.0, 400.0), (1200.0, 700.0)] {
                let retained: Vec<_> = kept.iter().map(|id| style(&doc, id).clone()).collect();
                mark_viewport_style_subjects(&mut doc.root, old, next);
                refresh(&mut doc, next);
                let mut oracle = crate::parse_html(html);
                full(&mut oracle, next);
                parity(&doc, &oracle, ids);
                for (id, before) in kept.iter().zip(&retained) {
                    assert!(std::sync::Arc::ptr_eq(before, style(&doc, id)), "{id} restyled: {html}");
                }
                old = next;
            }
        }
    }

    #[test]
    fn same_viewport_and_irrelevant_axis_do_not_dirty_or_parse() {
        let mut doc = crate::parse_html("<style>#width{order:calc(1vw / 1px)}#live{width:10vw}</style><div id=width></div><div id=live></div><div id=stable></div>");
        full(&mut doc, (800.0, 600.0));
        let retained = style(&doc, "width").clone();
        super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
        assert!(!mark_viewport_style_subjects(&mut doc.root, (800.0, 600.0), (800.0, 600.0)));
        assert!(!mark_viewport_style_subjects(&mut doc.root, (800.0, 600.0), (800.0, 400.0)));
        assert!(!doc.root.cascade_dirty && !doc.root.has_dirty_descendant);
        assert!(std::sync::Arc::ptr_eq(&retained, style(&doc, "width")));
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
        assert_eq!(style(&doc, "live").rare().viewport_style_axes, 0,
            "live layout lengths do not need a computed-style recascade");
    }

    #[test]
    fn width_height_inline_variables_and_independent_dirty_branches_match_cold() {
        let html = "<style>#source{--n:calc(1vw / 1px)}#variable{order:var(--n)}#height{z-index:calc(1vh / 1px)}#dirty{order:3}</style><section id=source><div id=variable></div></section><div id=height></div><div id=inline style='order:calc(1vw / 1px)'></div><div id=dirty></div><div id=stable></div>";
        let mut doc = crate::parse_html(html);
        let mut old = (800.0, 600.0);
        full(&mut doc, old);
        for next in [(1200.0, 600.0), (1200.0, 400.0), (800.0, 600.0)] {
            let stable = style(&doc, "stable").clone();
            let id = doc.get_element_by_id("dirty").unwrap();
            doc.find_webcore_mut(id).unwrap().cascade_dirty = true;
            doc.root.has_dirty_descendant = true;
            assert!(mark_viewport_style_subjects(&mut doc.root, old, next));
            assert!(doc.get_node(id).unwrap().cascade_dirty, "independent dirty work must survive");
            incremental(&mut doc, next);
            let mut oracle = crate::parse_html(html);
            full(&mut oracle, next);
            parity(&doc, &oracle, &["source", "variable", "height", "inline", "dirty", "stable"]);
            assert!(std::sync::Arc::ptr_eq(&stable, style(&doc, "stable")));
            assert_eq!(style(&doc, "variable").layout.order, (next.0 / 100.0) as i32);
            assert_eq!(style(&doc, "height").box_.z_index, (next.1 / 100.0) as i32);
            old = next;
        }
    }

    #[test]
    fn font_root_font_and_explicit_integer_inheritance_use_initial_root_context() {
        let html = "<style>html{font-size:calc(1rem + 1vw)}#font{font-size:calc(1em + 1vh);order:calc(1em / 1px);z-index:calc(1rem / 1px)}#child{font-size:2px;order:inherit;z-index:inherit}</style><div id=font><div id=child></div></div>";
        let mut doc = crate::parse_html(html);
        let mut old = (800.0, 600.0);
        full(&mut doc, old);
        for next in [(1200.0, 400.0), (800.0, 600.0)] {
            assert!(mark_viewport_style_subjects(&mut doc.root, old, next));
            assert!(doc.root.cascade_dirty, "root font changes need the root's initial rem context");
            incremental(&mut doc, next);
            let mut oracle = crate::parse_html(html);
            full(&mut oracle, next);
            parity(&doc, &oracle, &["font", "child"]);
            let root_font = ComputedStyle::INITIAL_FONT_SIZE_PX + next.0 / 100.0;
            assert_eq!(style(&doc, "font").layout.order, (root_font + next.1 / 100.0) as i32);
            assert_eq!(style(&doc, "child").box_.z_index, root_font as i32);
            old = next;
        }
    }

    #[test]
    fn frozen_values_and_originating_pseudos_match_cold_after_both_axis_changes() {
        let html = "<style>#value{tab-size:1vw;filter:blur(1vh);box-shadow:1vw 1vh 0 red;text-shadow:1vh 1vw red;stroke-width:1vw;stroke-dasharray:1vw 1vh;stroke-dashoffset:1vh}#value::before{content:'x';order:calc(1vh / 1px);tab-size:1vh;filter:blur(1vw);box-shadow:1vh 1vw 0 blue}#pseudo::after{content:'y';order:calc(1vw / 1px);text-shadow:1vh 1vw red}</style><div id=value></div><div id=pseudo></div><div id=stable></div>";
        let mut doc = crate::parse_html(html);
        full(&mut doc, (800.0, 600.0));
        let stable = style(&doc, "stable").clone();
        assert!(mark_viewport_style_subjects(&mut doc.root, (800.0, 600.0), (1200.0, 400.0)));
        incremental(&mut doc, (1200.0, 400.0));
        let mut oracle = crate::parse_html(html);
        full(&mut oracle, (1200.0, 400.0));
        parity(&doc, &oracle, &["value", "pseudo", "stable"]);
        assert_eq!(style(&doc, "value").effects.box_shadow[0].offset_x, 12.0);
        assert_eq!(style(&doc, "value").text_shadow[0].offset_x, 4.0);
        assert_eq!(style(&doc, "value").before_style.as_ref().unwrap().layout.order, 4);
        assert_eq!(style(&doc, "pseudo").after_style.as_ref().unwrap().layout.order, 12);
        assert!(std::sync::Arc::ptr_eq(&stable, style(&doc, "stable")));
    }

    #[test]
    fn streamed_and_same_count_edited_rule_summaries_follow_source_identity() {
        let mut doc = crate::parse_html("<div id=width></div><div id=height></div><div id=stable></div>");
        doc.stylesheet.parse_and_add_author("#width{order:calc(1vw / 1px)}");
        full(&mut doc, (800.0, 600.0));
        doc.stylesheet.parse_and_add_author("#height{order:calc(1vh / 1px)}");
        full(&mut doc, (800.0, 600.0));
        let stable = style(&doc, "stable").clone();
        assert!(mark_viewport_style_subjects(&mut doc.root, (800.0, 600.0), (800.0, 400.0)));
        incremental(&mut doc, (800.0, 400.0));
        assert_eq!(style(&doc, "width").layout.order, 8);
        assert_eq!(style(&doc, "height").layout.order, 4);
        let rule = doc.stylesheet.rules.iter_mut().find(|rule|
            rule.original_selector == "#width").unwrap();
        rule.declarations.insert("order".into(), "calc(1vh / 1px)".into());
        full(&mut doc, (800.0, 400.0));
        assert!(mark_viewport_style_subjects(&mut doc.root, (800.0, 400.0), (800.0, 600.0)));
        incremental(&mut doc, (800.0, 600.0));
        assert_eq!(style(&doc, "width").layout.order, 6);
        // The explicit full source update above may replace stable's owner;
        // the resize itself still preserves the post-update independent owner.
        assert_eq!(stable.as_ref(), style(&doc, "stable").as_ref());
    }

    #[test]
    fn escaped_units_and_registered_initial_variable_sources_are_not_missed() {
        let html = r"<style>@property --size{syntax:'<length>';inherits:false;initial-value:1vw}#value{order:calc(var(--size) / 1px)}#escaped{z-index:calc(1\76 w / 1px)}</style><div id=value></div><div id=escaped></div>";
        let mut doc = crate::parse_html(html);
        full(&mut doc, (800.0, 600.0));
        assert!(mark_viewport_style_subjects(&mut doc.root, (800.0, 600.0), (1200.0, 600.0)));
        incremental(&mut doc, (1200.0, 600.0));
        let mut oracle = crate::parse_html(html);
        full(&mut oracle, (1200.0, 600.0));
        parity(&doc, &oracle, &["value", "escaped"]);
        assert_eq!(doc.stylesheet.registered_properties["--size"].computed_initial(
            super::super::registered_properties::RegisteredValueContext {
                width:1200.0, height:600.0, ..Default::default()
            }).as_deref(), Some("12px"));
        assert_eq!(style(&doc, "value").custom_props.get("--size").map(String::as_str), Some("12px"),
            "actual scope: {:?}", style(&doc, "value").custom_props);
        assert_eq!(style(&doc, "value").layout.order, 12);
        assert_eq!(style(&doc, "escaped").box_.z_index, 12);
    }

    #[test]
    fn registered_initial_defaults_resets_inheritance_and_pseudos_follow_actual_viewport() {
        let html = "<style>@property --size{syntax:'<length>';inherits:false;initial-value:1vw}@property --inherited{syntax:'<length>';inherits:true;initial-value:1vh}#source{--size:3vw;--inherited:2vh}#initial{--size:initial}#invalid{--size:invalid}#inherit{--size:inherit;font-size:2px}.value{order:calc(var(--size) / 1px);z-index:calc(var(--inherited) / 1px)}#pseudo::before{content:'x';order:calc(var(--size) / 1px);z-index:calc(var(--inherited) / 1px)}</style><section id=source><div id=initial class=value></div><div id=invalid class=value></div><div id=inherit class=value></div><div id=pseudo></div></section>";
        let mut doc = crate::parse_html(html);
        let mut previous = (800.0, 600.0);
        full(&mut doc, previous);
        for current in [(1200.0, 400.0), (800.0, 600.0)] {
            assert!(mark_viewport_style_subjects(&mut doc.root, previous, current));
            incremental(&mut doc, current);
            let mut oracle = crate::parse_html(html);
            full(&mut oracle, current);
            parity(&doc, &oracle, &["source", "initial", "invalid", "inherit", "pseudo"]);
            for id in ["initial", "invalid"] {
                assert_eq!(style(&doc, id).layout.order, (current.0 / 100.0) as i32, "{id}");
                assert_eq!(style(&doc, id).box_.z_index, (current.1 / 50.0) as i32, "{id}");
            }
            assert_eq!(style(&doc, "inherit").layout.order, (current.0 * 3.0 / 100.0) as i32);
            let pseudo = style(&doc, "pseudo").before_style.as_ref().unwrap();
            assert_eq!(pseudo.layout.order, (current.0 / 100.0) as i32);
            assert_eq!(pseudo.box_.z_index, (current.1 / 50.0) as i32);
            previous = current;
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Shared pseudo-element helpers — used by both sequential and parallel cascade
// ═══════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod local_probe_media_tests {
    use super::*;

    /// A hover restyle's bounded probe reads each rule's `@media` truth from
    /// one table per probe, not by parsing condition text per subject and
    /// candidate rule.
    #[test]
    fn local_state_probe_evaluates_media_conditions_once_per_probe() {
        let (items, conditions) = (40, 30);
        let mut css = String::from(".item:hover{color:red}");
        for index in 0..conditions {
            css.push_str(&format!("@media (min-width: {}px){{.item{{--m{index}:1}}}}", 10 + index));
        }
        let mut html = String::new();
        for index in 0..items { html.push_str(&format!("<div id=i{index} class=item>item</div>")); }
        let mut doc = crate::parse_html(&html);
        doc.stylesheet = Stylesheet::default();
        doc.stylesheet.parse_and_add_author(&css);
        doc.stylesheet.rebuild_index();
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        let affected: HashSet<u32> = (0..items)
            .map(|index| doc.get_element_by_id(&format!("i{index}")).unwrap()).collect();
        let hover = HashSet::from([*affected.iter().next().unwrap()]);
        let empty = HashSet::new();
        crate::css::media_query::evaluation_counts::take();
        let matches = local_state_matches(&doc, &doc.stylesheet, &affected, &hover, &empty, &empty)
            .expect("a bounded probe");
        let evaluated = crate::css::media_query::evaluation_counts::take();
        assert_eq!(matches.len(), items);
        // One table: each distinct condition once (per subject it was
        // `items * conditions`, 1200).
        assert!(evaluated <= conditions,
            "{evaluated} media evaluations for {items} hover subjects x {conditions} conditions");
    }
}
