//! The CSS parser — tokenizing a stylesheet into rules.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
pub(crate) use super::selector::namespace::{NamespaceBindings, NamespaceState};
#[cfg(test)]
#[path = "namespace_tests.rs"]
mod namespace_tests;

// ─── Rule source order ───────────────────────────────────────────────────────

/// Where the rules of one sheet parse sit in its source, so the CSSOM rule
/// list can interleave style rules with the at-rules kept in per-kind lists
/// (cssom-1 §6.4.5 `cssRules`). Offsets are bytes into the parsed text.
#[derive(Debug, Default)]
pub(crate) struct RuleOrderRecorder {
    base: usize,
    len: usize,
    /// The offset of each emitted style rule, in emission (= source) order.
    pub(crate) style_offsets: Vec<usize>,
    /// Non-style rules by kind and offset, in the order each walk met them.
    pub(crate) rules: Vec<(super::cssom_rules::CssomRuleKind, usize)>,
    /// Top-level statement at-rules with their offsets (`CssomRuleKind::Statement`).
    pub(crate) statements: Vec<(usize, super::cssom_rules::StatementRule)>,
    /// Grouping rules (`@media`, `@supports`, `@layer` blocks, …) with the
    /// byte span from their `@` to past their `}`, in source order.
    pub(crate) groups: Vec<RecordedGroup>,
}

/// One grouping rule a parse met, for the CSSOM tree (`CssomGroup`).
#[derive(Debug)]
pub(crate) struct RecordedGroup {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: super::cssom_rules::GroupingKind,
    pub(crate) prelude: String,
    pub(crate) context: GroupRule,
    /// A false `@supports` block's contents, which the cascade never parses;
    /// the CSSOM lists them from this text (`CssomGroup::inert_source`).
    pub(crate) inert: Option<String>,
    /// A style rule's block when it holds nested rules (`GroupingKind::Style`).
    pub(crate) nested_block: Option<String>,
}

/// Record a grouping rule whose text (from `@` to past its block) is `text`.
fn note_group(text: &str, kind: super::cssom_rules::GroupingKind, prelude: &str, context: &GroupRule,
    inert: Option<&str>) {
    let len = text.len();
    with_rule_order(text, |recorder, offset| {
        let prelude = if kind == super::cssom_rules::GroupingKind::Container {
            super::container_text::serialize_container_prelude(prelude)
        } else {
            prelude.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
        };
        recorder.groups.push(RecordedGroup { start: offset, end: offset + len, kind, prelude, context: context.clone(),
            inert: inert.filter(|block| !block.trim().is_empty()).map(str::to_string), nested_block: None });
    });
}

/// Record a style rule (from its selector to past its block, `text`) that
/// holds nested rules: the CSSOM lists it as one `CSSStyleRule` whose
/// `cssRules` are the nested ones (css-nesting-1 §2; cssom-1 §6.4.3). The
/// cascade keeps its expanded flat rules.
fn note_style_group(text: &str, selector: &str, block: &str) {
    let len = text.len();
    with_rule_order(text, |recorder, offset| {
        recorder.groups.push(RecordedGroup { start: offset, end: offset + len,
            kind: super::cssom_rules::GroupingKind::Style,
            prelude: selector.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
            // Not an insertion context: `insert_rule_in` edits a style
            // rule's block (`Stylesheet::edit_nested_style_rule`).
            context: GroupRule::Media(String::new()), inert: None, nested_block: Some(block.to_string()) });
    });
}

/// A style rule block's items in order: `(None, declarations)` runs and
/// `(Some(prelude), body)` nested rules, split as `split_nested_style_rules`
/// splits them.
fn nested_block_items(block: &str) -> Vec<(Option<&str>, &str)> {
    let mut items = Vec::new();
    let mut cursor = 0usize;
    let mut run_start = 0usize;
    while let Some(relative_brace) = find_next_top_level_open_brace(&block[cursor..]) {
        let brace = cursor + relative_brace;
        let before = &block[cursor..brace];
        let selector_start = cursor + super::syntax::top_level_delimiters(before, b';').last().map_or(0, |end| end + 1);
        let selector = block[selector_start..brace].trim();
        let (body, after) = consume_block(&block[brace..]);
        let after_idx = block.len() - after.len();
        if declaration_parts(selector).is_some_and(|(name, value)| name.starts_with("--") || value.trim().is_empty()) {
            cursor = after_idx;
            continue;
        }
        items.push((None, &block[run_start..selector_start]));
        if !selector.is_empty() { items.push((Some(selector), body)); }
        cursor = after_idx;
        run_start = after_idx;
    }
    items.push((None, &block[run_start..]));
    items
}

fn nested_declarations_text(text: &str) -> String {
    let (normal, important) = parse_declarations_important(text);
    super::cssom_rules::declarations_css_text(&normal, &important)
}

/// cssom-1 §6.4.3 `cssText` and `cssRules` of a style rule with nested
/// rules, from its source, in Chrome 155's form: `p {\n  color: red;\n
/// & span { color: blue; }\n}`. A nested selector without `&` is relative
/// (`& span`); declarations after a nested rule are a
/// `CSSNestedDeclarations` (`color: blue;`); a nested group rule lists
/// its declarations the same way.
pub(crate) fn nested_style_rule_text(selector: &str, block: &str) -> (String, Vec<String>) {
    let mut own = String::new();
    let mut children = Vec::new();
    for (prelude, body) in nested_block_items(block) {
        match prelude {
            None => {
                let text = nested_declarations_text(body);
                if text.is_empty() { continue; }
                if children.is_empty() {
                    if !own.is_empty() { own.push(' '); }
                    own.push_str(&text);
                } else { children.push(text); }
            }
            Some(prelude) => children.push(nested_child_text(prelude, body)),
        }
    }
    let text = if children.is_empty() {
        if own.is_empty() { format!("{selector} {{ }}") } else { format!("{selector} {{ {own} }}") }
    } else {
        let mut text = format!("{selector} {{\n");
        if !own.is_empty() { text.push_str(&format!("  {own}\n")); }
        for child in &children { text.push_str(&format!("  {child}\n")); }
        text.push('}');
        text
    };
    (text, children)
}

/// css-nesting-1 §3 / cssom-1 §6.4.3 `CSSStyleRule.insertRule`/`deleteRule`
/// on a style rule's own `cssRules` (the children of `nested_style_rule_text`):
/// the rule's block with child `index` removed (`insert: None`), or with
/// `insert` (one nested style or group rule, or declarations, which make a
/// `CSSNestedDeclarations`) placed before child `index`. The rule's own
/// leading declarations stay first. Errors are the DOMException names.
pub(crate) fn edit_nested_block(block: &str, index: usize, insert: Option<&str>) -> Result<String, &'static str> {
    fn declarations(body: &str) -> Option<String> {
        if nested_declarations_text(body).is_empty() { return None; }
        let raw = body.trim();
        Some(if raw.ends_with(';') { raw.to_string() } else { format!("{raw};") })
    }
    let mut own = String::new();
    let mut children: Vec<String> = Vec::new();
    for (prelude, body) in nested_block_items(block) {
        match prelude {
            None => {
                let Some(text) = declarations(body) else { continue };
                if children.is_empty() { own.push_str(&text); own.push(' '); } else { children.push(text); }
            }
            Some(prelude) => children.push(format!("{prelude} {{{body}}}")),
        }
    }
    match insert {
        None => {
            if index >= children.len() { return Err("IndexSizeError"); }
            children.remove(index);
        }
        Some(text) => {
            if index > children.len() { return Err("IndexSizeError"); }
            let cleaned = strip_css_comments(text);
            let items: Vec<_> = nested_block_items(&cleaned).into_iter()
                .filter(|(prelude, body)| prelude.is_some() || declarations(body).is_some()).collect();
            const NESTED_GROUPS: [&str; 6] = ["media", "supports", "layer", "container", "scope", "starting-style"];
            let child = match items.as_slice() {
                [(Some(prelude), body)] => {
                    if super::syntax::has_cssom_rule_tail(&cleaned) { return Err("SyntaxError"); }
                    if let Some((name, _)) = super::syntax::at_keyword(prelude)
                        && !NESTED_GROUPS.iter().any(|group| name.eq_ignore_ascii_case(group))
                    {
                        return Err("SyntaxError");
                    }
                    format!("{prelude} {{{body}}}")
                }
                [(None, body)] => declarations(body).ok_or("SyntaxError")?,
                _ => return Err("SyntaxError"),
            };
            children.insert(index, child);
        }
    }
    let mut out = own;
    for child in children { out.push_str(&child); out.push(' '); }
    Ok(out)
}

/// Whether the style rule `text` holds nested rules (css-nesting-1 §2), so
/// it parses to one `CSSStyleRule` over several flat rules.
pub(crate) fn style_rule_text_nests(text: &str) -> bool {
    let cleaned = strip_css_comments(text);
    let Some(brace) = find_next_top_level_open_brace(&cleaned) else { return false; };
    let (body, _) = consume_block(&cleaned[brace..]);
    nested_block_items(body).iter().any(|(prelude, _)| prelude.is_some())
}

fn nested_child_text(prelude: &str, body: &str) -> String {
    if prelude.starts_with('@') {
        let head = prelude.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        let mut text = format!("{head} {{\n");
        for (inner, inner_body) in nested_block_items(body) {
            let child = match inner {
                None => nested_declarations_text(inner_body),
                Some(inner) => nested_child_text(inner, inner_body),
            };
            if !child.is_empty() { text.push_str(&format!("  {child}\n")); }
        }
        text.push('}');
        return text;
    }
    let relative = split_selectors(prelude).into_iter().map(str::trim).filter(|selector| !selector.is_empty())
        .map(|selector| if selector.contains('&') { selector.to_string() } else { format!("& {selector}") })
        .collect::<Vec<_>>().join(", ");
    nested_style_rule_text(&relative, body).0
}

thread_local! {
    static RULE_ORDER: std::cell::RefCell<Option<RuleOrderRecorder>> = const { std::cell::RefCell::new(None) };
}

/// Run `parse` over `source` while recording rule positions. Only text that
/// is a slice of `source` is recorded; nested rules rebuilt with `format!`
/// are attributed to their parent rule.
pub(crate) fn record_rule_order<T>(source: &str, parse: impl FnOnce() -> T) -> (T, RuleOrderRecorder) {
    struct Restore(Option<Option<RuleOrderRecorder>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(previous) = self.0.take() { RULE_ORDER.with(|slot| *slot.borrow_mut() = previous); }
        }
    }
    let previous = RULE_ORDER.with(|slot| slot.replace(Some(RuleOrderRecorder {
        base: source.as_ptr() as usize, len: source.len(), ..RuleOrderRecorder::default()
    })));
    let mut restore = Restore(Some(previous));
    let result = parse();
    let previous = restore.0.take().unwrap_or_default();
    let recorded = RULE_ORDER.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), previous));
    (result, recorded.unwrap_or_default())
}

fn with_rule_order(text: &str, record: impl FnOnce(&mut RuleOrderRecorder, usize)) {
    RULE_ORDER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(recorder) = slot.as_mut() else { return; };
        let pointer = text.as_ptr() as usize;
        if pointer >= recorder.base && pointer < recorder.base + recorder.len {
            let offset = pointer - recorder.base;
            record(recorder, offset);
        }
    });
}

fn note_style_rules(text: &str, count: usize) {
    if count == 0 { return; }
    with_rule_order(text, |recorder, offset| recorder.style_offsets.extend(std::iter::repeat_n(offset, count)));
}

fn note_rule(kind: super::cssom_rules::CssomRuleKind, text: &str) {
    with_rule_order(text, |recorder, offset| recorder.rules.push((kind, offset)));
}

thread_local! {
    /// How many grouping rules `parse_stylesheet_inner` is inside.
    static GROUP_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A top-level `@import`/`@namespace`/`@layer` statement, for the CSSOM
/// list. Statements nested in a grouping rule are not listed (grouping rules
/// list their style rules flat). `@import` counts only before any other
/// rule but `@layer` statements, `@namespace` only before style and block
/// rules, as their validity rules say (css-cascade-5 §2, css-namespaces-3 §2).
fn note_statement(text: &str) {
    let Some(rule) = super::cssom_rules::StatementRule::parse(text) else { return; };
    use super::cssom_rules::{CssomRuleKind, StatementKind};
    // A `@layer a;` statement inside a grouping rule is listed in that
    // group's `cssRules` (a `CSSLayerStatementRule`); `@import` and
    // `@namespace` are invalid there.
    if GROUP_DEPTH.with(std::cell::Cell::get) != 0 {
        if rule.kind == StatementKind::Layer {
            with_rule_order(text, |recorder, offset| {
                recorder.rules.push((CssomRuleKind::Statement, offset));
                recorder.statements.push((offset, rule));
            });
        }
        return;
    }
    with_rule_order(text, |recorder, offset| {
        let earlier: Vec<StatementKind> = recorder.statements.iter().map(|(_, rule)| rule.kind).collect();
        let only_statements = recorder.style_offsets.is_empty()
            && recorder.rules.iter().all(|(kind, _)| *kind == CssomRuleKind::Statement);
        let valid = match rule.kind {
            StatementKind::Layer => true,
            StatementKind::Import => only_statements
                && earlier.iter().all(|kind| matches!(kind, StatementKind::Import | StatementKind::Layer)),
            StatementKind::Namespace => only_statements,
        };
        if valid {
            recorder.rules.push((CssomRuleKind::Statement, offset));
            recorder.statements.push((offset, rule));
        }
    });
}

/// Whether every query in `media` is media types and keywords only (`print`,
/// `not all`, `screen, print`), so it evaluates the same at every viewport.
fn media_is_feature_free(media: &MediaConditions) -> bool {
    match media {
        MediaConditions::Any => true,
        MediaConditions::Query(query) => !query.contains('('),
        MediaConditions::All(queries) => queries.iter().all(|query| !query.contains('(')),
    }
}

/// A fresh `CssRule::selector_list` id for the rules of one selector list.
fn next_selector_list_id() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).max(1)
}

// ─── CSS Parser ──────────────────────────────────────────────────────────────

/// Parse a full stylesheet text into rules.
pub fn parse_stylesheet(css: &str) -> Option<Vec<CssRule>> {
    let cleaned = strip_css_comments(css);
    parse_stylesheet_cleaned(&cleaned)
}

pub(crate) fn parse_stylesheet_cleaned(css: &str) -> Option<Vec<CssRule>> {
    parse_stylesheet_with_counter_styles_cleaned(css).0
}

pub(crate) fn parse_stylesheet_with_counter_styles_cleaned(
    css: &str,
) -> (Option<Vec<CssRule>>, Vec<CounterStyleRule>) {
    let mut counter_styles = Vec::new();
    let rules = parse_stylesheet_inner(
        css,
        &MediaConditions::default(),
        "",
        &mut counter_styles,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut NamespaceState::default(),
    );
    (rules, counter_styles)
}

pub(crate) fn parse_stylesheet_definitions_with_namespaces_cleaned(
    css: &str, groups: &[GroupRule], namespaces: &mut NamespaceState,
) -> (
    Option<Vec<CssRule>>, Vec<CounterStyleRule>,
    Vec<super::keyframes::KeyframeRule>, Vec<super::PropertyRegistration>,
) {
    let mut counters = Vec::new();
    let mut keyframes = Vec::new();
    let mut registrations = Vec::new();
    if !groups.is_empty() { namespaces.close(); }
    if groups.iter().any(|group| !group.enabled()) {
        return (Some(Vec::new()), counters, keyframes, registrations);
    }
    let media = groups.iter().fold(MediaConditions::default(), |media, group| group.media(&media));
    let layer = groups.iter().fold("", |layer, group| group.layer(layer));
    let mut nested;
    let context = if groups.is_empty() { namespaces } else {
        namespaces.close();
        nested = namespaces.nested();
        &mut nested
    };
    // A streamed unit inside grouping rules is nested for statement listing.
    GROUP_DEPTH.with(|depth| depth.set(depth.get() + groups.len()));
    let mut rules = parse_stylesheet_inner(
        css,
        &media,
        layer,
        &mut counters,
        &mut keyframes,
        &mut registrations,
        context,
    );
    GROUP_DEPTH.with(|depth| depth.set(depth.get() - groups.len()));
    if let Some(rules) = &mut rules {
        for group in groups.iter().rev() { group.apply_rules(rules); }
    }
    (rules, counters, keyframes, registrations)
}

#[cfg(test)]
pub(crate) fn extract_page_rules_cleaned(css: &str) -> Vec<PageRule> {
    let mut rules = Vec::new();
    for rule in global_rule_blocks(css) {
        append_global_page_rule(&rule, &mut rules);
    }
    rules
}

fn append_global_page_rule(rule: &RuleBlock<'_>, rules: &mut Vec<PageRule>) {
    if !rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("page")) { return; }
    // An invalid <page-selector-list> drops the whole rule (css-page-3 §3).
    let Some((selectors, selector)) = super::page::parse_page_selector_list_with_text(rule.prelude) else { return; };
    let (declarations, important_declarations, margin_rules) = parse_page_block(rule.body);
    // An empty `@page { }` is still a rule (a `CSSPageRule` in `cssRules`,
    // as in Chrome 155); it matches pages and declares nothing.
    rules.push(PageRule {
        selector, selectors, declarations, important_declarations, margin_rules, layer: String::new(),
    });
}

#[cfg(test)]
pub(crate) fn extract_font_and_page_rules_cleaned(
    css: &str, faces: &mut Vec<FontFaceDecl>, pages: &mut Vec<PageRule>,
) {
    extract_font_and_page_rules_with_namespaces_cleaned(css, faces, &mut Vec::new(), &mut Vec::new(), &mut Vec::new(),
        &mut Vec::new(), &mut Vec::new(), pages,
        &NamespaceState::default(), &MediaConditions::default());
}

pub(crate) fn extract_font_and_page_rules_with_namespaces_cleaned(
    css: &str, faces: &mut Vec<FontFaceDecl>, inert_faces: &mut Vec<FontFaceDecl>,
    feature_values: &mut Vec<super::font_feature_values::FontFeatureValuesRule>,
    palette_values: &mut Vec<super::font_palette::FontPaletteValuesRule>,
    position_try: &mut Vec<super::anchor::PositionTryRule>,
    view_transitions: &mut Vec<super::view_transition::ViewTransitionRule>,
    pages: &mut Vec<PageRule>, namespaces: &NamespaceState, outer_media: &MediaConditions,
) {
    #[cfg(test)]
    if GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.get()) {
        super::animation::extract_font_faces_cleaned(css, faces);
        // A walk of its own for the pages, with the cascade layer each
        // `@page` sits in (css-cascade-5 §6.4; css-page-3 §7), as the
        // fused walk records it.
        let bindings = super::selector::namespace::bindings_for_source(css, namespaces);
        for (rule, layer, _) in global_rule_blocks_with_layers(css, bindings) {
            let before = pages.len();
            append_global_page_rule(&rule, pages);
            for page in &mut pages[before..] { page.layer = layer.to_string(); }
        }
        return;
    }
    let bindings = super::selector::namespace::bindings_for_source(css, namespaces);
    use super::cssom_rules::CssomRuleKind;
    for (rule, layer, media) in global_rule_blocks_with_layers(css, bindings) {
        let before = faces.len();
        super::animation::append_global_font_face(&rule, faces);
        if faces.len() != before {
            // css-conditional-3 §3: an `@font-face` inside `@media` applies
            // only while the query matches (WPT `at-media-content-002`). A face
            // carries no media condition, so a feature-free query (media
            // types, `not all`) is decided here; a query with features keeps
            // the face whatever the viewport.
            // It stays listed by the CSSOM (cssom-1 §6.4.7), inert.
            // The enclosing groups of an inserted or streamed unit count too.
            let media = if outer_media.is_empty() { std::borrow::Cow::Borrowed(&media) }
                else { std::borrow::Cow::Owned(outer_media.and(&media)) };
            if media_is_feature_free(&media) && !media.matches(0.0, 0.0) {
                inert_faces.extend(faces.drain(before..));
                note_rule(CssomRuleKind::InertFontFace, rule.prelude);
            } else {
                note_rule(CssomRuleKind::FontFace, rule.prelude);
            }
        }
        // css-view-transitions-2 §3.1: the cross-document opt-in, with its
        // layer and media like `@font-palette-values`.
        if rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("view-transition"))
            && let Some(mut parsed) = super::view_transition::parse_view_transition_rule(rule.prelude, rule.body) {
            parsed.layer = layer.to_string();
            parsed.media_condition = media.clone();
            view_transitions.push(parsed);
            note_rule(CssomRuleKind::ViewTransition, rule.prelude);
        }
        if rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("font-palette-values")) {
            let before = palette_values.len();
            palette_values.extend(super::font_palette::parse_font_palette_values(rule.prelude, rule.body)
                .map(|mut parsed| {
                    parsed.layer = layer.to_string();
                    parsed.media_condition = media.clone();
                    parsed
                }));
            if palette_values.len() != before { note_rule(CssomRuleKind::FontPaletteValues, rule.prelude); }
        }
        if rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("font-feature-values")) {
            let before = feature_values.len();
            feature_values.extend(super::font_feature_values::parse_font_feature_values(rule.prelude, rule.body)
                .map(|mut parsed| {
                    parsed.layer = layer.to_string();
                    parsed.media_condition = media;
                    parsed
                }));
            if feature_values.len() != before { note_rule(CssomRuleKind::FontFeatureValues, rule.prelude); }
        }
        if rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("position-try")) {
            let before = position_try.len();
            position_try.extend(super::anchor::parse_position_try_rule(rule.prelude, rule.body));
            if position_try.len() != before { note_rule(CssomRuleKind::PositionTry, rule.prelude); }
        }
        let before = pages.len();
        append_global_page_rule(&rule, pages);
        if pages.len() != before {
            for page in &mut pages[before..] { page.layer = layer.to_string(); }
            note_rule(CssomRuleKind::Page, rule.prelude);
        }
    }
}

#[cfg(test)]
thread_local! {
    static GLOBAL_DEFINITIONS_LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Global walks and yielded definition/style blocks.
    static GLOBAL_DEFINITIONS_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
mod global_definitions_fused_tests {
    use super::*;

    fn run<T>(legacy: bool, action: impl FnOnce() -> T) -> (T, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.set(self.0));
                GLOBAL_DEFINITIONS_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.replace(legacy)),
            GLOBAL_DEFINITIONS_WORK.with(|work| work.replace([0; 2])));
        let result = action();
        (result, GLOBAL_DEFINITIONS_WORK.with(|work| work.get()))
    }

    const SOURCE: &str = r#"@FONT-FACE{font-family:First;src:url(file:///nonexistent-first.woff2);font-weight:400}
        @page :first{size:A4;margin:1cm;@top-left{content:'Page';color:red!important}}
        @media (min-width:300px){@layer theme{@scope (.owner){@container missing (width > 9999px){
            @font-face{font-family:Second;src:url(file:///nonexistent-second.woff2)}@page :left{margin:2cm}
        }}}}
        @supports (unknown-property:no){@font-face{font-family:Absent;src:url(absent.woff2)}@page{margin:99cm}}
        @f\6f nt-face{font-family:Third;src:url(file:///nonexistent-third.woff2)}@p\61 ge :right{margin:3cm}
        @font-face invalid{font-family:Invalid;src:url(invalid.woff2)}@font-face{}@page{}
        .item{color:green;padding:4px}.item::before{content:'Badge ';color:blue}"#;

    fn definitions(source: &str, legacy: bool) -> ((Vec<FontFaceDecl>, Vec<PageRule>), [usize; 2]) {
        run(legacy, || {
            let mut faces = Vec::new();
            let mut pages = Vec::new();
            extract_font_and_page_rules_cleaned(source, &mut faces, &mut pages);
            (faces, pages)
        })
    }

    #[test]
    fn global_definitions_fused_halves_walks_with_exact_qualifiers_and_order() {
        let mut source = String::from(SOURCE);
        for index in 0..512 { source.push_str(&format!(".item-{index}{{color:red;width:17px}}")); }
        let (expected, old_work) = definitions(&source, true);
        let (actual, work) = definitions(&source, false);
        assert_eq!(actual, expected);
        assert_eq!(old_work[0], 2);
        assert_eq!(work[0], 1);
        assert_eq!(old_work[1], work[1] * 2);
        assert!(work[1] > 512);
        assert_eq!(actual.0.iter().map(|face| face.family.as_str()).collect::<Vec<_>>(),
            ["First", "Second", "Third"]);
        assert_eq!(actual.1.iter().map(|page| page.selector.as_str()).collect::<Vec<_>>(),
            [":first", ":left", ":right", ""], "the empty `@page{{}}` is kept as a rule");
        assert_eq!(actual.1[0].margin_rules.len(), 1);
    }

    #[test]
    fn global_definitions_fused_malformed_unicode_and_opaque_blocks_match_two_walks() {
        for source in [
            "", ".item{content:'@font-face{} @page{}'}",
            "@supports(display:grid){@font-face{font-family:Unicode;src:url('caf\u{e9}.woff2')}@page{margin:1cm}}",
            "@media screen{@layer{@page :first{@bottom-right{content:'x;y'}}}}",
            "@font-face bad{font-family:Invalid;src:url(x)}@page{}",
            "@font-face{font-family:Broken;src:url('unterminated",
            "@page{margin:1cm;@top-left{content:'unterminated",
            "@supports(unknown-property:no){@page{margin:9cm}@font-face{src:url(x)}}",
            "@container unknown(width>1px){@scope (.missing){@page{margin:1cm}}}",
        ] {
            assert_eq!(definitions(source, false).0, definitions(source, true).0, "{source:?}");
        }
    }

    fn signature(sheet: &Stylesheet) -> Vec<String> {
        sheet.rules.iter().map(|rule| format!("{:?}", (
            &rule.selectors, &rule.declarations, &rule.important_declarations,
            rule.specificity, &rule.media_condition, &rule.layer, &rule.scopes,
            &rule.container_condition, &rule.nested_container_conditions, &rule.pseudo_element,
        ))).collect()
    }

    fn sheet(legacy: bool, split: Option<usize>) -> Stylesheet {
        run(legacy, || {
            let mut result = Stylesheet::default();
            if let Some(split) = split {
                let mut buffer = crate::CssStreamBuffer::default();
                for (text, eof) in [(&SOURCE[..split], false), (&SOURCE[split..], true)] {
                    result.append_fragment(buffer.push_batch(text, eof).parse(
                        "https://stream.test/main.css", &MediaConditions::default()));
                }
            } else { result.parse_and_add_with_base(SOURCE, "https://stream.test/main.css"); }
            result
        }).0
    }

    #[test]
    fn global_definitions_fused_streamed_metadata_matches_two_walks_every_split() {
        let whole = sheet(true, None);
        for split in SOURCE.char_indices().map(|(i, _)| i).chain([SOURCE.len()]) {
            let actual = sheet(false, Some(split));
            let expected = sheet(true, Some(split));
            assert_eq!(actual.font_faces, expected.font_faces, "split={split}");
            assert_eq!(actual.page_rules, expected.page_rules, "split={split}");
            assert_eq!(actual.font_faces, whole.font_faces, "split={split}");
            assert_eq!(actual.page_rules, whole.page_rules, "split={split}");
            assert_eq!(signature(&actual), signature(&expected), "split={split}");
            assert_eq!(actual.variables, expected.variables);
            assert_eq!(actual.layer_declarations, expected.layer_declarations);
            assert_eq!(actual.source_count, expected.source_count);
        }
    }

    #[test]
    fn global_definitions_fused_styles_geometry_pixels_match_two_walks_dpr_1_2() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text), (&b.tag, &b.text));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for width in [240.0, 420.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut paint = |legacy, split| run(legacy, || {
                        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
                            "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}</style><body><main class=owner><p class=item>Ready text</p><a class=item href='/next'>Next</a></main>",
                            "about:fused-definitions", |_, _| {});
                        doc.stylesheet.append_fragment(sheet(legacy, split));
                        doc.device_pixel_ratio = scale;
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    }).0;
                    let expected = paint(true, None);
                    for split in [None, Some(1), Some(SOURCE.len() / 2), Some(SOURCE.len())] {
                        let actual = paint(false, split);
                        compare(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "width={width} DPR={scale} tiled={tiled} split={split:?}");
                    }
                }
            }
        }
    }
}

fn parse_page_block(block: &str) -> (Declarations, Declarations, Vec<PageMarginRule>) {
    let (declarations_css, nested) = split_nested_style_rules(block);
    let mut margin_rules = Vec::new();
    for (header, body) in nested {
        margin_rules.extend(page_margin_rule(header, body));
    }

    let (declarations, important_declarations) = parse_declarations_important(&declarations_css);
    (declarations, important_declarations, margin_rules)
}

fn page_margin_rule(header: &str, body: &str) -> Option<PageMarginRule> {
    let (name, end) = super::syntax::at_keyword(header)?;
    if !header[end..].trim().is_empty() || !is_page_margin_at_rule(&name) {
        return None;
    }
    let (declarations, important_declarations) = parse_declarations_important(body);
    Some(PageMarginRule { name: name.to_ascii_lowercase(), declarations, important_declarations })
}

/// Parse the one rule admitted by CSSPageRule's CSSGroupingRule list.
pub(crate) fn parse_page_margin_rule_for_insert(css: &str) -> Result<PageMarginRule, &'static str> {
    let cleaned = strip_css_comments(css);
    let css = cleaned.trim();
    let (open, delimiter) = super::syntax::rule_prelude_end(css).ok_or("SyntaxError")?;
    if delimiter != b'{' { return Err("HierarchyRequestError"); }
    let (body, tail) = consume_block(&css[open..]);
    if !tail.trim().is_empty() { return Err("SyntaxError"); }
    page_margin_rule(css[..open].trim_end(), body).ok_or("HierarchyRequestError")
}

fn is_page_margin_at_rule(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "top-left-corner"
            | "top-left"
            | "top-center"
            | "top-right"
            | "top-right-corner"
            | "bottom-left-corner"
            | "bottom-left"
            | "bottom-center"
            | "bottom-right"
            | "bottom-right-corner"
            | "left-top"
            | "left-middle"
            | "left-bottom"
            | "right-top"
            | "right-middle"
            | "right-bottom"
    )
}

pub(crate) fn supports_condition_matches(condition: &str) -> bool {
    supports_condition_matches_with_namespaces(condition, &NamespaceBindings::default())
}

pub(crate) fn supports_condition_matches_with_namespaces(condition: &str, namespaces: &NamespaceBindings) -> bool {
    let stripped = strip_css_comments(condition);
    parse_and_eval_supports_condition(stripped.trim(), namespaces).unwrap_or(false)
}

enum SupportsLogicalOp<'a> {
    None,
    And(Vec<&'a str>),
    Or(Vec<&'a str>),
}

fn parse_and_eval_supports_condition(cond: &str, namespaces: &NamespaceBindings) -> Option<bool> {
    let cond = cond.trim();
    if cond.is_empty() {
        return None;
    }

    if let Some(end) = keyword_token_end(cond, "not") {
        let rest = cond[end..].trim_start();
        // Mixing 'not' with top-level 'and' or 'or' without parens is invalid syntax
        if matches!(
            scan_supports_operators_outside_parens(rest),
            Ok(SupportsLogicalOp::And(_)) | Ok(SupportsLogicalOp::Or(_))
        ) {
            return None;
        }
        let inner_val = parse_and_eval_supports_in_parens(rest, namespaces)?;
        return Some(!inner_val);
    }

    match scan_supports_operators_outside_parens(cond) {
        Err(_) => None, // Mixed 'and' and 'or' without parens is a syntax error
        Ok(SupportsLogicalOp::And(parts)) => {
            let mut result = true;
            for part in parts {
                let part_val = parse_and_eval_supports_in_parens(part.trim(), namespaces)?;
                result = result && part_val;
            }
            Some(result)
        }
        Ok(SupportsLogicalOp::Or(parts)) => {
            let mut result = false;
            for part in parts {
                let part_val = parse_and_eval_supports_in_parens(part.trim(), namespaces)?;
                result = result || part_val;
            }
            Some(result)
        }
        Ok(SupportsLogicalOp::None) => parse_and_eval_supports_in_parens(cond, namespaces),
    }
}

fn parse_and_eval_supports_in_parens(s: &str, namespaces: &NamespaceBindings) -> Option<bool> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    if s.starts_with('(') && s.ends_with(')') && outer_parens_enclose(s) {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            // General enclosed empty parentheses: valid syntax, does not match
            return Some(false);
        }

        // Check if inner is a nested condition
        if keyword_token_end(inner, "not").is_some()
            || matches!(
                scan_supports_operators_outside_parens(inner),
                Ok(SupportsLogicalOp::And(_)) | Ok(SupportsLogicalOp::Or(_))
            )
            || (inner.starts_with('(') && inner.ends_with(')') && outer_parens_enclose(inner))
        {
            return parse_and_eval_supports_condition(inner, namespaces);
        }

        // css-conditional-5 §2: `( <supports-condition-name> )` names an
        // `@supports-condition` rule of this stylesheet.
        if let Some(name) = super::syntax::keyword_token(inner).filter(|name| is_extension_name(name)) {
            return Some(namespaces.supports_condition(&name));
        }

        // Check for function token inside parens, e.g. (selector(p))
        if let Some((ident, args)) = parse_functional_token(inner) {
            return Some(eval_functional_token(&ident, args, namespaces));
        }

        // Check for declaration inside parens: (prop: value)
        if let Some((prop, raw_val)) = declaration_parts(inner) {
            if let Some((clean_val, _important)) = strip_important_flag(raw_val) {
                let Some(clean_val) = resolve_attr_namespaces(clean_val, namespaces) else { return Some(false); };
                return Some(supports_declaration_matches(&prop, &declaration_value_text(&prop, &clean_val)));
            } else {
                // Invalid exclamation flag like !bad
                return Some(false);
            }
        }

        // Any other parenthesized content is <general-enclosed>
        return Some(false);
    }

    // Top-level functional token, e.g. selector(...), font-format(...), font-tech(...)
    if let Some((ident, args)) = parse_functional_token(s) {
        return Some(eval_functional_token(&ident, args, namespaces));
    }

    // Neither enclosed in parens nor a valid functional token -> syntax error
    None
}

fn eval_functional_token(ident: &str, args: &str, namespaces: &NamespaceBindings) -> bool {
    let ident_lower = ident.to_ascii_lowercase();
    match ident_lower.as_str() {
        "selector" => {
            let selector = args.trim();
            if selector.is_empty() {
                return false;
            }
            let selectors = split_selectors(selector);
            if selectors.len() != 1 {
                return false;
            }
            // `::part()` is parsed apart from ordinary selectors; supported
            // exactly when a style rule with it would be active.
            if let Some(part) = super::shadow_parts::split_part_selector(selector) {
                // A pseudo-element never precedes `::part()` (css-shadow-parts-1
                // §4.2; WPT CSS-supports-details-content-pseudo-parsing:
                // `::details-content::part(a)` is unsupported).
                let host_valid = part.host.is_empty() || {
                    let host = parse_selector_impl(part.host, true, false, false, namespaces, false);
                    host.valid && !host.parts.iter().any(|piece| matches!(piece, SelectorPart::PseudoElement(_)))
                };
                let (state, pseudo) = split_part_state(part.state, namespaces);
                let state_valid = state.is_empty()
                    || parse_selector_impl(&format!("*{state}"), true, false, false, namespaces, false).valid;
                return host_valid && state_valid && pseudo != PseudoElement::Ignored;
            }
            if !parse_selector_impl(selector, true, false, false, namespaces, false).valid {
                return false;
            }
            let (base, pseudo, _, _) = strip_pseudo_element_with_namespaces(selectors[0].trim(), namespaces);
            pseudo != PseudoElement::Ignored && parse_selector_impl(&base, true, false, false, namespaces, false).valid
        }
        "font-format" => feature_keyword(args).is_some_and(|format| {
            matches!(format.to_ascii_lowercase().as_str(),
                "collection" | "embedded-opentype" | "opentype" | "svg"
                    | "truetype" | "woff" | "woff2")
                && super::font_face::supports_font_format(&format)
        }),
        "font-tech" => feature_keyword(args).is_some_and(|tech| {
            matches!(tech.to_ascii_lowercase().as_str(),
                "features-opentype" | "features-aat" | "features-graphite"
                    | "color-colrv0" | "color-colrv1" | "color-svg" | "color-sbix"
                    | "color-cbdt" | "variations" | "palettes" | "incremental")
                && super::font_face::supports_font_tech(&tech)
        }),
        // css-conditional-5 §3.1: one <at-keyword-token> the UA would accept
        // in any context (`@charset` is not an at-rule).
        "at-rule" => {
            let argument = args.trim();
            super::syntax::at_keyword(argument)
                .filter(|(_, end)| *end == argument.len())
                .is_some_and(|(name, _)| supported_at_rule(&name))
        }
        // No named feature is supported: the engine has neither feature.
        "named-feature" => false,
        // A supported environment variable, given as one identifier.
        "env" => super::syntax::keyword_token(args.trim())
            .is_some_and(|name| super::value_parse::is_known_environment_variable(&name)),
        _ => false, // <general-enclosed> unknown function: valid syntax, returns false
    }
}

/// `<extension-name>`: a dashed ident other than `--` alone.
fn is_extension_name(name: &str) -> bool {
    name.len() > 2 && name.starts_with("--")
}

/// `@supports-condition <supports-condition-name> { <block-contents> }`
/// (css-conditional-5 §8): the name and whether the UA supports everything
/// the block uses. `None` when the prelude is not one `<extension-name>`
/// (the rule is invalid and defines nothing).
pub(crate) fn supports_condition_rule(prelude: &str, body: &str, namespaces: &NamespaceBindings)
    -> Option<(String, bool)> {
    let prelude = strip_css_comments(prelude);
    let name = super::syntax::keyword_token(prelude.trim()).filter(|name| is_extension_name(name))?;
    let body = strip_css_comments(body);
    Some((name.into_owned(), supports_condition_block(&body, namespaces)))
}

/// `supports_condition_rule` for one whole rule's text; `None` unless it is
/// an `@supports-condition` block rule.
pub(crate) fn supports_condition_unit(unit: &str, namespaces: &NamespaceBindings) -> Option<(String, bool)> {
    let cleaned = strip_css_comments(unit);
    let unit = cleaned.trim();
    let (name, name_end) = super::syntax::at_keyword(unit)?;
    if !name.eq_ignore_ascii_case("supports-condition") { return None; }
    let Some((end, b'{')) = super::syntax::rule_prelude_end(unit) else { return None; };
    let (body, _) = consume_block(&unit[end..]);
    supports_condition_rule(&unit[name_end..end], body, namespaces)
}

/// Every item of a `@supports-condition` block (or a style rule nested in
/// it) must be supported: a declaration as `@supports (decl)` tests it, a
/// style rule by its selector list and its own contents, an at-rule by its
/// name (`@supports` also by its condition). An empty block uses nothing,
/// so it is supported.
fn supports_condition_block(body: &str, namespaces: &NamespaceBindings) -> bool {
    let mut source = body;
    loop {
        source = source.trim_start();
        while let Some(rest) = source.strip_prefix(';') { source = rest.trim_start(); }
        if source.is_empty() { return true; }
        let at = super::syntax::at_keyword(source);
        let (item, block, rest) = match super::syntax::rule_prelude_end(source) {
            Some((end, b'{')) => {
                let (block, rest) = consume_block(&source[end..]);
                (&source[..end], Some(block), rest)
            }
            Some((end, _)) => (&source[..end], None, &source[end + 1..]),
            None => (source, None, ""),
        };
        let supported = match (at, block) {
            (Some((name, name_end)), _) => supported_at_rule(&name)
                && (!name.eq_ignore_ascii_case("supports")
                    || supports_condition_matches_with_namespaces(&item[name_end..], namespaces)),
            (None, Some(block)) => {
                let selectors = split_selectors(item.trim());
                !selectors.is_empty()
                    && selectors.iter().all(|selector| eval_functional_token("selector", selector, namespaces))
                    && supports_condition_block(block, namespaces)
            }
            (None, None) => declaration_parts(item.trim()).is_some_and(|(prop, raw)| {
                strip_important_flag(raw).is_some_and(|(value, _)| {
                    resolve_attr_namespaces(value, namespaces).is_some_and(|value|
                        supports_declaration_matches(&prop, &declaration_value_text(&prop, &value)))
                })
            }),
        };
        if !supported { return false; }
        source = rest;
    }
}

/// The at-rules this parser accepts somewhere: top-level, grouping, nested
/// `@page` margin boxes and `@font-feature-values` feature blocks.
fn supported_at_rule(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(),
        "import" | "namespace" | "media" | "supports" | "container" | "scope" | "layer" | "starting-style"
            | "property" | "keyframes" | "-webkit-keyframes" | "counter-style" | "font-face"
            | "font-feature-values" | "position-try" | "page" | "view-transition"
            | "stylistic" | "historical-forms" | "styleset" | "character-variant" | "swash"
            | "ornaments" | "annotation")
        || is_page_margin_at_rule(&name)
}

fn strip_important_flag(val: &str) -> Option<(&str, bool)> {
    if let Some(idx) = super::syntax::declaration_priority(val)? {
        let flag = val[idx + 1..].trim();
        let mut chars = flag.chars().peekable();
        if starts_css_ident(&chars)
            && read_ident(&mut chars).eq_ignore_ascii_case("important")
            && chars.next().is_none()
        {
            Some((val[..idx].trim(), true))
        } else {
            None // invalid exclamation flag
        }
    } else {
        Some((val.trim(), false))
    }
}

fn scan_supports_operators_outside_parens(s: &str) -> Result<SupportsLogicalOp<'_>, ()> {
    let mut has_and = false;
    let mut has_or = false;
    let mut parts = Vec::new();
    let mut prev_end = 0;
    super::syntax::visit_top_level_idents(s, |start, end, name| {
        let and = name.eq_ignore_ascii_case("and");
        let or = name.eq_ignore_ascii_case("or");
        if and || or {
            has_and |= and;
            has_or |= or;
            parts.push(&s[prev_end..start]);
            prev_end = end;
        }
    })
    .ok_or(())?;

    if has_and && has_or {
        return Err(());
    }

    if parts.is_empty() {
        return Ok(SupportsLogicalOp::None);
    }
    parts.push(&s[prev_end..]);

    if has_and {
        Ok(SupportsLogicalOp::And(parts))
    } else {
        Ok(SupportsLogicalOp::Or(parts))
    }
}

fn parse_functional_token(s: &str) -> Option<(std::borrow::Cow<'_, str>, &str)> {
    let s = s.trim();
    let (ident, body_start, function) = super::syntax::name_token(s)?;
    if !function {
        return None;
    }
    let (body, end) = super::syntax::function_body(s, body_start)?;
    if end != s.len() {
        return None;
    }
    Some((ident, body))
}

fn outer_parens_enclose(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        match quote {
            Some(q) => {
                if bytes[i] == q {
                    quote = None;
                }
            }
            None => match bytes[i] {
                b'"' | b'\'' => quote = Some(bytes[i]),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && i != bytes.len() - 1 {
                        return false;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    depth == 0 && quote.is_none()
}

pub(crate) fn supports_declaration_matches(prop: &str, value: &str) -> bool {
    if prop.starts_with("--") {
        return var_function_validity(value.trim()).is_ok();
    }
    let id = crate::css::properties::resolve(prop);
    if super::fill_stroke::is_property(id) {
        // Storing a value is not evidence of paint support.
        if super::rule::css_wide_keyword(value).is_some() {
            return matches!(id, super::properties::PropertyId::Fill | super::properties::PropertyId::Stroke
                | super::properties::PropertyId::StrokeWidth | super::properties::PropertyId::StrokeDasharray
                | super::properties::PropertyId::StrokeDashoffset);
        }
        return super::fill_stroke::legacy_value_valid(id, value);
    }
    declaration_is_valid(prop, value)
}

/// Storage validation is independent of whether paint support is advertised.
pub(crate) fn declaration_is_valid(prop: &str, value: &str) -> bool {
    // css-variables-2 §2: an empty custom property value is valid.
    if prop.starts_with("--") {
        return true;
    }
    if value.is_empty() {
        return false;
    }

    let id = crate::css::properties::resolve(prop);
    if matches!(id, crate::css::properties::PropertyId::Unknown) {
        return false;
    }

    let value = value.trim();
    if super::rule::css_wide_keyword(value).is_some() {
        return true;
    }
    match contains_valid_var_function(value) {
        Ok(true) => return true,
        Err(()) => return false,
        Ok(false) => {}
    }
    // css-values-5 §9: `sibling-index()`/`sibling-count()` are `<integer>`s
    // resolved per element; the declaration is valid where an integer is.
    if super::arbitrary_substitution::contains_tree_counting(value) {
        return super::arbitrary_substitution::tree_counting_parse_placeholder(value)
            .is_some_and(|placeholder| declaration_is_valid(prop, &placeholder));
    }
    // css-values-5 §7–8: `attr()` and `if()` substitute at computed-value
    // time; content's untyped `attr()` keeps content's own grammar.
    if !(matches!(id, crate::css::properties::PropertyId::Content)
        && super::arbitrary_substitution::legacy_content_attr_only(value))
        && let Some(valid) = super::arbitrary_substitution::parse_time_validity(value) {
        return valid;
    }
    if let Some(well_formed) = super::value_parse::env_functions_well_formed(value) {
        return well_formed;
    }

    if matches!(id, crate::css::properties::PropertyId::Content) {
        return supports_content_value(value);
    }

    super::supports::declaration_grammar(id, value)
}

fn contains_valid_var_function(value: &str) -> Result<bool, ()> {
    var_function_validity(value)
}

/// `Err` when a `var()` in `value` is malformed: an empty name argument, or
/// a name or fallback that breaks the `<declaration-value>` grammar (a
/// top-level `!` or `;`, a bad string; `variable-supports-41/42`:
/// `(--a: var(--b,!))` fails, as in Chrome 156). Whether the name is a
/// `<custom-property-name>` is decided at computed-value time
/// (css-variables-2 "replace a var() function"; WPT `variable-supports-30/64`:
/// `(color: var(1px))` and `(--a: var(1px))` hold; `variable-declaration-29`:
/// `var(--, green)` takes its fallback). Chrome 156 drops `var(1px)` at parse
/// time, a documented spec-over-Chrome difference.
fn var_function_validity(value: &str) -> Result<bool, ()> {
    if super::syntax::find_function(value, "var").is_none() { return Ok(false); }
    let value = if let Some(priority) = super::syntax::declaration_priority(value).ok_or(())? {
        if !super::syntax::keyword_eq(&value[priority + 1..], "important") { return Err(()); }
        value[..priority].trim()
    } else { value };
    let mut pending = vec![(value, true)];
    let mut found = false;
    while let Some((source, declaration_value)) = pending.pop() {
        // Enclosing declaration validation already checks nested lexical errors.
        // Ordinary block/function bodies allow punctuation forbidden at declaration level.
        if declaration_value && super::syntax::declaration_priority(source) != Some(None) {
            return Err(());
        }
        for component in super::syntax::split_component_tokens(source) {
            if let Some((name, body_start, true)) = super::syntax::name_token(component) {
                // CSS Syntax closes otherwise valid component blocks at EOF.
                let body = super::syntax::function_body(component, body_start)
                    .map_or(&component[body_start..], |(body, _)| body);
                if name.eq_ignore_ascii_case("var") {
                    let (name, fallback) = super::apply::split_top_level_comma(body)
                        .map_or((body, None), |(name, fallback)| (name, Some(fallback)));
                    // The name argument is a non-empty `<declaration-value>`
                    // at parse time (`var()` and `var(,x)` are malformed). A
                    // nested `var()` may supply it (this engine's documented
                    // extension, `var(var(--name))`); its own arguments are
                    // checked like any other function body.
                    if super::syntax::trivia_prefix(name).0 == name.len() { return Err(()); }
                    pending.push((name, true));
                    found = true;
                    if let Some(fallback) = fallback { pending.push((fallback, true)); }
                } else {
                    pending.push((body, false));
                }
            } else if matches!(component.as_bytes().first(), Some(b'(' | b'[' | b'{')) {
                let closed = super::syntax::visit_top_level_idents(component, |_, _, _| {}).is_some();
                let end = component.len() - usize::from(closed);
                pending.push((&component[1..end], false));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "../tests/test_supports_var_grammar.rs"]
mod supports_var_grammar_tests;

fn feature_keyword(value: &str) -> Option<std::borrow::Cow<'_, str>> {
    let value = value.trim();
    let (name, end, function) = super::syntax::name_token(value)?;
    (!function && end == value.len()).then_some(name)
}

fn supports_content_value(value: &str) -> bool {
    super::content_value_for_source(value).is_some()
}

/// css-values-5 §8.6 and css-namespaces-3 §4: `attr()` names a
/// `<q-name>`; a declared prefix is valid and names the attribute by
/// namespace URI and local name (`arbitrary_substitution::namespace_marker`;
/// such an `attr()` takes the arbitrary-substitution path, in `content`
/// too), `|name` is the null namespace, and an undeclared
/// prefix or `*|` makes the declaration invalid (`None`). WPT
/// `at-supports-namespace-001`.
fn resolve_attr_namespaces<'a>(value: &'a str, namespaces: &NamespaceBindings)
    -> Option<std::borrow::Cow<'a, str>> {
    // `@supports` only asks for validity: the local name stands in.
    resolve_attr_namespaces_in(value, namespaces, false, false)
}

/// `resolve_attr_namespaces`; with `lenient` (an arbitrary-substitution
/// `attr()` outside `content`, css-values-5 §7.7), an undeclared prefix or
/// `*|` names no attribute instead of invalidating the declaration, so the
/// fallback applies at computed-value time (WPT attr-namespace-non-existing).
/// The name becomes `\20 <local>`, which no attribute name can match.
///
/// With `mark`, a declared prefix becomes the namespace marker
/// (`arbitrary_substitution::namespace_marker`). A name the author wrote
/// with U+0001 (escaped) could imitate that marker, so it names no
/// attribute (lenient) or invalidates the declaration: only this pass makes
/// markers. No attribute name holds U+0001 (XML names exclude it and
/// `setAttribute` rejects it), so nothing real is lost.
fn resolve_attr_namespaces_in<'a>(value: &'a str, namespaces: &NamespaceBindings, lenient: bool, mark: bool)
    -> Option<std::borrow::Cow<'a, str>> {
    if !(value.contains('|') || value.contains('\\')) || super::syntax::find_function(value, "attr").is_none() {
        return Some(std::borrow::Cow::Borrowed(value));
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some((_, body_start)) = super::syntax::find_function(rest, "attr") {
        out.push_str(&rest[..body_start]);
        let body = &rest[body_start..];
        let (leading, _) = super::syntax::trivia_prefix(body);
        if let Some((decoded, consumed, false)) = super::syntax::name_token(&body[leading..])
            && decoded.contains('\u{1}') {
            if !lenient { return None; }
            out.push_str(&body[..leading]);
            out.push_str("\\20 forged");
            rest = &body[leading + consumed..];
            continue;
        }
        let name_end = body[leading..].find(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ')'))
            .map_or(body.len(), |index| leading + index);
        let name = &body[leading..name_end];
        out.push_str(&body[..leading]);
        if let Some(bar) = name.find('|') {
            let prefix = &name[..bar];
            let resolved = (!prefix.is_empty() && prefix != "*").then(|| namespaces.resolve(prefix)).flatten();
            if prefix == "*" || (!prefix.is_empty() && resolved.is_none()) {
                if !lenient { return None; }
                out.push_str("\\20 ");
            }
            // A declared prefix names (namespace, local name): the URI rides
            // in the name as an escaped marker that no attribute name can
            // hold, read back by `arbitrary_substitution::attribute`.
            if mark && let Some(super::namespace::NamespaceConstraint::Uri(uri)) = &resolved {
                out.push_str(&super::arbitrary_substitution::namespace_marker(uri, prefix));
            }
            out.push_str(&name[bar + 1..]);
        } else {
            out.push_str(name);
        }
        rest = &body[name_end..];
    }
    out.push_str(rest);
    Some(std::borrow::Cow::Owned(out))
}

/// Apply [`resolve_attr_namespaces`] to a parsed block: declarations with an
/// undeclared prefix drop, declared prefixes are resolved in place.
fn resolve_declaration_attr_namespaces(declarations: &mut Declarations, namespaces: &NamespaceBindings) {
    if !declarations.iter().any(|(_, value)| value.contains('|') || value.contains('\\')) { return; }
    let lenient = |prop: &str| !prop.eq_ignore_ascii_case("content");
    declarations.retain_declarations(|prop, value|
        resolve_attr_namespaces_in(value, namespaces, lenient(prop), true).is_some());
    declarations.rewrite_values(|prop, value| match resolve_attr_namespaces_in(value, namespaces, lenient(prop), true) {
        Some(std::borrow::Cow::Owned(resolved)) if resolved != value => Some(resolved),
        _ => None,
    });
}

/// The namespace pass for a `style` attribute, which declares no prefixes:
/// `attr(p|x)` names no attribute (dropped in `content`), and an
/// author-written U+0001 name cannot imitate the namespace marker. Values
/// without `|` or `\\` cost one byte scan.
pub(crate) fn neutralize_inline_attr_names(declarations: &mut Declarations) {
    resolve_declaration_attr_namespaces(declarations, &NamespaceBindings::default());
}

fn keyword_token_end(s: &str, keyword: &str) -> Option<usize> {
    let (name, end, function) = super::syntax::name_token(s)?;
    (!function && name.eq_ignore_ascii_case(keyword)).then_some(end)
}

#[derive(Clone, Debug)]
pub(crate) enum GroupRule {
    Media(String),
    Supports(bool),
    Container { condition: String, name: String },
    Scope(crate::css::rule::ScopeFrame),
    Layer(String),
    /// `@starting-style { … }` (css-transitions-2 §4): its style rules only
    /// define elements' starting styles. The prelude must be empty.
    StartingStyle,
}

impl GroupRule {
    pub(crate) fn parse(header: &str, parent_layer: &str) -> Option<Self> {
        Self::parse_with_namespaces(header, parent_layer, &NamespaceBindings::default())
    }

    pub(crate) fn parse_with_namespaces(header: &str, parent_layer: &str,
        namespaces: &NamespaceBindings) -> Option<Self> {
        let cleaned = strip_css_comments(header);
        let header = cleaned.trim();
        let (name, end) = super::syntax::at_keyword(header)?;
        let argument = header[end..].trim();
        if name.eq_ignore_ascii_case("media") {
            Some(Self::Media(argument.to_owned()))
        } else if name.eq_ignore_ascii_case("supports") {
            Some(Self::Supports(supports_condition_matches_with_namespaces(argument, namespaces)))
        } else if name.eq_ignore_ascii_case("container") {
            let first = crate::css::value_parse::split_top_level_commas(argument)
                .into_iter().next().unwrap_or(argument);
            let (name, _) = crate::css::container::parse_container_branch_header(first);
            Some(Self::Container { condition: argument.to_owned(), name: name.to_owned() })
        } else if name.eq_ignore_ascii_case("scope") {
            let Some((root, limit)) = extract_scope_selectors(argument, namespaces) else {
                return Some(Self::Supports(false));
            };
            Some(Self::Scope(crate::css::rule::ScopeFrame { root, limit, implicit_root: None }))
        } else if name.eq_ignore_ascii_case("layer") {
            Some(Self::Layer(if argument.is_empty() { next_anonymous_layer_name() }
                else { qualify_layer_name(parent_layer, argument) }))
        } else if name.eq_ignore_ascii_case("starting-style") {
            // A prelude makes the rule invalid (css-syntax-3 §9.1); the
            // disabled sentinel drops its block.
            Some(if argument.is_empty() { Self::StartingStyle } else { Self::Supports(false) })
        } else { None }
    }

    pub(crate) fn media(&self, parent: &MediaConditions) -> MediaConditions {
        if let Self::Media(condition) = self { parent.with_query(condition) }
        else { parent.clone() }
    }

    pub(crate) fn layer<'a>(&'a self, parent: &'a str) -> &'a str {
        if let Self::Layer(name) = self { name } else { parent }
    }

    pub(crate) fn enabled(&self) -> bool { !matches!(self, Self::Supports(false)) }

    pub(crate) fn apply_rules(&self, rules: &mut [CssRule]) {
        for rule in rules {
            match self {
                Self::Container { condition, name } => {
                    let inner = std::mem::replace(&mut rule.container_condition, condition.clone());
                    if !inner.is_empty() { rule.nested_container_conditions.insert(0, inner); }
                    rule.container_name = name.clone();
                }
                Self::Scope(frame) => {
                    rule.scopes.insert(0, frame.clone());
                    if rule.scope_selector.is_none() { rule.scope_selector = frame.root.clone(); }
                    if rule.scope_limit_selector.is_none() { rule.scope_limit_selector = frame.limit.clone(); }
                }
                Self::Layer(name) if rule.layer.is_empty() => rule.layer = name.clone(),
                Self::StartingStyle => rule.starting_style = true,
                _ => {}
            }
        }
    }
}

fn parse_stylesheet_inner(
    css: &str,
    parent_media: &MediaConditions,
    parent_layer: &str,
    counter_styles: &mut Vec<CounterStyleRule>,
    keyframes: &mut Vec<super::keyframes::KeyframeRule>,
    registrations: &mut Vec<super::PropertyRegistration>,
    namespaces: &mut NamespaceState,
) -> Option<Vec<CssRule>> {
    let mut rules = Vec::new();
    let mut s = css.trim_start();

    while !s.is_empty() {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        if let Some(rest) = s.strip_prefix("<!--").or_else(|| s.strip_prefix("-->")) {
            s = rest;
            continue;
        }

        // @rules
        if s.starts_with('@')
            && let Some((at_name, name_end)) = super::syntax::at_keyword(s)
        {
            let (end, delimiter) = super::syntax::rule_prelude_end(s).unwrap_or((s.len(), b';'));
            // EOF terminates statement at-rules; punctuation inside components does not.
            if delimiter == b';' {
                let statement_end = end + usize::from(end < s.len());
                namespaces.statement(&at_name, s[name_end..end].trim(), &s[..statement_end]);
                note_statement(&s[..statement_end]);
                if at_name.eq_ignore_ascii_case("layer") {
                    for name in s[name_end..end].split(',') {
                        let n = name.trim();
                        if !n.is_empty() {
                            let qualified = qualify_layer_name(parent_layer, n);
                            declare_layer(&qualified, parent_media);
                        }
                    }
                }
                s = &s[(end + usize::from(end < s.len()))..];
                continue;
            }
            let brace = end;
            if super::selector::namespace::block_closes_declarations(&at_name) { namespaces.close(); }
            let at_header = s[..brace].trim();
            let rest_from_brace = &s[brace..];
            let (inner_block, after_block) = consume_block(rest_from_brace);

            let group = GroupRule::parse_with_namespaces(at_header, parent_layer, &namespaces.bindings);
            if let Some(group) = group {
                // An invalid `@scope`/`@starting-style` prelude drops the rule
                // (the disabled sentinel); a false `@supports` is still a rule.
                if let Some(kind) = super::cssom_rules::GroupingKind::of_name(&at_name)
                    && (group.enabled() || kind == super::cssom_rules::GroupingKind::Supports)
                {
                    let span = s.len() - after_block.len();
                    note_group(&s[..span], kind, &at_header[name_end..], &group,
                        (!group.enabled()).then_some(inner_block));
                }
                if group.enabled() {
                    let media = group.media(parent_media);
                    let layer = group.layer(parent_layer);
                    if let GroupRule::Layer(name) = &group { declare_layer(name, parent_media); }
                    GROUP_DEPTH.with(|depth| depth.set(depth.get() + 1));
                    let inner = parse_stylesheet_inner(inner_block, &media, layer,
                        counter_styles, keyframes, registrations, &mut namespaces.nested());
                    GROUP_DEPTH.with(|depth| depth.set(depth.get() - 1));
                    if let Some(mut inner_rules) = inner {
                        group.apply_rules(&mut inner_rules);
                        rules.extend(inner_rules);
                    }
                }
            } else if at_name.eq_ignore_ascii_case("supports-condition") {
                // Defines a name for later conditions; its block never applies.
                if let Some((name, supported)) =
                    supports_condition_rule(&at_header[name_end..], inner_block, &namespaces.bindings)
                {
                    namespaces.bindings.define_supports_condition(name, supported);
                }
            } else if at_name.eq_ignore_ascii_case("property") {
                if let Some(registration) = super::registered_properties::parse_universal_registration(
                    at_header[name_end..].trim(), inner_block, parent_media,
                ) {
                    registrations.push(registration);
                    note_rule(super::cssom_rules::CssomRuleKind::Property, at_header);
                }
            } else if at_name.eq_ignore_ascii_case("keyframes")
                || at_name.eq_ignore_ascii_case("-webkit-keyframes")
            {
                if let Some(name) = super::keyframes::keyframes_name(at_header[name_end..].trim()) {
                    note_rule(super::cssom_rules::CssomRuleKind::Keyframes, s);
                    keyframes.push(super::keyframes::KeyframeRule {
                        name,
                        stops: std::sync::Arc::new(super::keyframes::parse_keyframe_stops(
                            inner_block,
                        )),
                        blocks: std::sync::Arc::new(super::keyframes::parse_keyframe_blocks(inner_block)),
                        media_condition: parent_media.clone(),
                        layer: parent_layer.to_string(),
                        author_origin: false,
                    });
                }
            } else if at_name.eq_ignore_ascii_case("counter-style") {
                // css-counter-styles-3 §3: the prelude is one <counter-style-name>,
                // a <custom-ident> other than `none`.
                let name = super::syntax::keyword_token(at_header[name_end..].trim())
                    .filter(|name| !["none", "initial", "inherit", "unset", "revert", "revert-layer", "default"]
                        .iter().any(|keyword| name.eq_ignore_ascii_case(keyword)))
                    .map(|name| name.into_owned());
                let (declarations, important_declarations) =
                    parse_declarations_important(inner_block);
                if let Some(name) = name
                    && (!declarations.is_empty() || !important_declarations.is_empty())
                {
                    let declarations = valid_counter_style_descriptors(inner_block, &declarations);
                    let mut rule = CounterStyleRule {
                        name,
                        declarations,
                        important_declarations,
                        media_condition: parent_media.clone(),
                        layer: parent_layer.to_string(),
                        author_origin: false,
                        ..CounterStyleRule::default()
                    };
                    compile_counter_style_descriptors(&mut rule);
                    // §3.1.7: an `extends` rule with `symbols` or
                    // `additive-symbols` is invalid.
                    let extends = rule.declarations.get("system").is_some_and(|system| system.trim()
                        .get(..7).is_some_and(|head| head.eq_ignore_ascii_case("extends")));
                    if !(extends && (rule.symbols.is_some() || rule.additive_symbols.is_some())) {
                        note_rule(super::cssom_rules::CssomRuleKind::CounterStyle, s);
                        counter_styles.push(rule);
                    }
                }
            }
            // else: @keyframes, @font-face, etc. — skip the block

            s = after_block;
            continue;
        }

        // Selector(s) { declarations }
        namespaces.close();
        let rule_source = s;
        let rules_before = rules.len();
        let brace_pos = match find_next_top_level_open_brace(s) {
            Some(p) => p,
            None => break,
        };

        let selector_text = s[..brace_pos].trim();
        let (decl_block, rest) = consume_block(&s[brace_pos..]);
        s = rest;

        let (decl_text, nested_rules) = split_nested_style_rules(decl_block);
        let (mut declarations, mut important_declarations) = parse_declarations_important(&decl_text);
        resolve_declaration_attr_namespaces(&mut declarations, &namespaces.bindings);
        resolve_declaration_attr_namespaces(&mut important_declarations, &namespaces.bindings);

        // A rule's selector list is NOT forgiving (Selectors §3.1): if any one
        // selector in it is invalid, the entire rule is dropped — `div,
        // p:bogus { color: red }` leaves `div` unstyled too. Checked over the
        // whole list before a single rule is built, because the loop below
        // emits one `CssRule` per comma-separated selector and would otherwise
        // keep the good half.
        let mut selectors = Vec::new();
        let mut list_is_valid = true;
        for sel_str in split_selectors(selector_text) {
            let sel_str = sel_str.trim();
            if sel_str.is_empty() {
                continue;
            }
            let (sel_for_match, pseudo_elem, is_slotted, slotted_slot_selector) =
                strip_pseudo_element_with_namespaces(sel_str, &namespaces.bindings);
            let original = parse_selector_with_namespaces(sel_str, &namespaces.bindings);
            if !original.valid {
                list_is_valid = false;
                break;
            }
            let slotted_specificity = is_slotted.then(|| original.specificity());
            let sel = if sel_for_match == sel_str { original } else { parse_selector_with_namespaces(&sel_for_match, &namespaces.bindings) };
            if !sel.valid {
                list_is_valid = false;
                break;
            }
            let specificity = slotted_specificity.unwrap_or_else(|| sel.specificity())
                + if let PseudoElement::ViewTransition(code) = pseudo_elem {
                    super::view_transition::specificity(code) } else { 0 };
            selectors.push((sel_str, sel, pseudo_elem, is_slotted, slotted_slot_selector, specificity));
        }
        if !list_is_valid {
            continue;
        }

        // cssom-1 §6.4.3: `a, b { … }` is one `CSSStyleRule`; the cascade
        // keeps one rule per selector, so they share a list id. A rule with
        // no declarations is kept for the CSSOM (`a { }` is listed) but not
        // indexed for matching.
        let selector_list = super::rule::SelectorListId(if selectors.len() > 1 { next_selector_list_id() } else { 0 });
        {
            for (sel_str, sel, pseudo_elem, is_slotted, slotted_slot_selector, sp) in selectors {
                let original_selector = sel_str.to_string();

                let is_hover = sel.has_hover;

                let mut rule = CssRule::default();
                rule.selectors = vec![sel];
                const SCROLLBAR_SUFFIX: &str = "::-webkit-scrollbar";
                if sel_str
                    .get(sel_str.len().saturating_sub(SCROLLBAR_SUFFIX.len())..)
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(SCROLLBAR_SUFFIX))
                {
                    if declarations.get("display").map(String::as_str) == Some("none") {
                        rule.declarations
                            .insert("scrollbar-width".into(), "none".into());
                    }
                    if important_declarations.get("display").map(String::as_str) == Some("none") {
                        rule.important_declarations
                            .insert("scrollbar-width".into(), "none".into());
                    }
                } else {
                    rule.declarations = declarations.clone();
                    rule.important_declarations = important_declarations.clone();
                }
                rule.specificity = sp;
                rule.media_condition = parent_media.clone();
                rule.original_selector = original_selector;
                rule.is_hover = is_hover;
                rule.pseudo_element = pseudo_elem;
                rule.nested_marker = nested_selector_marker(sel_str, pseudo_elem);
                rule.details_content_pseudo = nested_details_content_pseudo(sel_str, pseudo_elem);
                rule.selector_list = selector_list;
                rule.is_slotted = is_slotted;
                rule.slotted_slot_selector = slotted_slot_selector;
                if let Some(part) = super::shadow_parts::split_part_selector(sel_str) {
                    // A part rule never styles the host itself, even with a
                    // trailing pseudo-element; it stays inert unless valid.
                    rule.pseudo_element = PseudoElement::Ignored;
                    let host = parse_selector_with_namespaces(if part.host.is_empty() { "*" } else { part.host },
                        &namespaces.bindings);
                    // A trailing pseudo-element styles the part's own one
                    // (`::part(label)::before`); `::part()` cannot follow.
                    let (state_text, part_pseudo) = split_part_state(part.state, &namespaces.bindings);
                    let state = (!state_text.is_empty())
                        .then(|| parse_selector_with_namespaces(&format!("*{state_text}"), &namespaces.bindings));
                    if host.valid && state.as_ref().is_none_or(|state| state.valid)
                        && part_pseudo != PseudoElement::Ignored {
                        // `::part()` counts as a pseudo-element; its state as classes.
                        rule.specificity = host.specificity() + 1 + state.as_ref().map_or(0, CssSelector::specificity)
                            + u32::from(part_pseudo != PseudoElement::None);
                        rule.selectors = vec![host];
                        rule.part_names = Some(part.names);
                        rule.part_state = state;
                        rule.part_pseudo = part_pseudo;
                    }
                }
                rules.push(rule);
            }
        }

        if !nested_rules.is_empty() {
            note_style_group(&rule_source[..rule_source.len() - s.len()], selector_text, decl_block);
        }
        for (nested_selector, nested_block) in nested_rules {
            let nested_css = if nested_selector.trim_start().starts_with('@') {
                format!(
                    "{} {{ {} {{{}}} }}",
                    nested_selector, selector_text, nested_block
                )
            } else {
                let expanded = expand_nested_selectors(selector_text, &nested_selector);
                if expanded.trim().is_empty() {
                    continue;
                }
                format!("{} {{{}}}", expanded, nested_block)
            };
            if let Some(inner_rules) = parse_stylesheet_inner(
                &nested_css,
                parent_media,
                parent_layer,
                &mut Vec::new(),
                &mut Vec::new(),
                &mut Vec::new(),
                &mut namespaces.nested(),
            ) {
                rules.extend(inner_rules);
            }
        }
        note_style_rules(rule_source, rules.len() - rules_before);
    }

    Some(rules)
}

fn split_nested_style_rules(block: &str) -> (std::borrow::Cow<'_, str>, Vec<(&str, &str)>) {
    let mut declarations: Option<String> = None;
    let mut nested = Vec::new();
    let mut cursor = 0usize;
    while let Some(relative_brace) = find_next_top_level_open_brace(&block[cursor..]) {
        let brace = cursor + relative_brace;
        let before = &block[cursor..brace];
        let selector_start = cursor
            + super::syntax::top_level_delimiters(before, b';')
                .last()
                .map_or(0, |end| end + 1);

        let selector = block[selector_start..brace].trim();
        let (nested_block, after) = consume_block(&block[brace..]);
        let after_idx = block.len() - after.len();
        let declarations = declarations.get_or_insert_with(String::new);
        // css-syntax-3 §5.4.4: `name:` followed by a `{}` block as the entire
        // value is a declaration (`color: { [ var(--a) ] }`, WPT
        // `variable-reference-18`), as is any custom property; `a:hover { }`
        // (a value before the block) is a nested rule.
        if declaration_parts(selector)
            .is_some_and(|(name, value)| name.starts_with("--") || value.trim().is_empty())
        {
            declarations.push_str(&block[cursor..after_idx]);
            cursor = after_idx;
            continue;
        }
        declarations.push_str(&block[cursor..selector_start]);
        if !selector.is_empty() {
            nested.push((selector, nested_block));
        }
        cursor = after_idx;
    }
    let declarations = match declarations {
        Some(mut declarations) => {
            declarations.push_str(&block[cursor..]);
            std::borrow::Cow::Owned(declarations)
        }
        None => std::borrow::Cow::Borrowed(block),
    };
    (declarations, nested)
}

fn find_next_top_level_open_brace(s: &str) -> Option<usize> {
    super::syntax::top_level_delimiters(s, b'{').next()
}

fn expand_nested_selectors(parent: &str, nested: &str) -> String {
    let mut out = Vec::new();
    for parent_sel in split_selectors(parent) {
        let parent_sel = parent_sel.trim();
        if parent_sel.is_empty() {
            continue;
        }
        for nested_sel in split_selectors(nested) {
            let nested_sel = nested_sel.trim();
            if nested_sel.is_empty() {
                continue;
            }
            if nested_sel.contains('&') {
                out.push(nested_sel.replace('&', parent_sel));
            } else {
                out.push(format!("{} {}", parent_sel, nested_sel));
            }
        }
    }
    out.join(", ")
}

pub(crate) fn strip_css_comments(css: &str) -> String {
    super::syntax::normalize_comments(css)
}

#[cfg(test)]
mod counter_style_metadata_tests {
    use super::*;

    #[test]
    fn counter_style_symbol_metadata_validates_full_tokens_and_shares_decoded_storage() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style badge {
                system:numeric; symbols:A "B"; symbols:"x" "y" 12;
                negative:open close; negative:"<" ">" "!";
                pad:"0" calc(1 + 2); pad:4 "x" "y";
                prefix:"["; prefix:inherit; suffix:close; suffix:12;
            }
            @counter-style additive { system:additive; additive-symbols:5 V, I 1, 0 ""; additive-symbols:1 X, 2 Y }
        "#);
        let rule = &rules[0];
        let symbols = rule.symbols.as_ref().unwrap();
        assert_eq!(symbols.iter().map(|symbol| symbol.as_text().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        let negative = rule.negative.as_ref().unwrap();
        assert_eq!(negative.before.as_text(), Some("open"));
        assert_eq!(negative.after.as_text(), Some("close"));
        let pad = rule.pad.as_ref().unwrap();
        assert_eq!(pad.width, 3);
        assert_eq!(pad.symbol.as_text(), Some("0"));
        assert_eq!(rule.prefix.as_ref().and_then(|symbol| symbol.as_text()), Some("["));
        assert_eq!(rule.suffix.as_ref().and_then(|symbol| symbol.as_text()), Some("close"));
        let clone = rule.clone();
        assert!(std::sync::Arc::ptr_eq(symbols, clone.symbols.as_ref().unwrap()));
        assert!(std::sync::Arc::ptr_eq(&negative.before, &clone.negative.as_ref().unwrap().before));
        assert!(std::sync::Arc::ptr_eq(&negative.after, &clone.negative.as_ref().unwrap().after));
        assert!(std::sync::Arc::ptr_eq(&pad.symbol, &clone.pad.as_ref().unwrap().symbol));
        assert!(std::sync::Arc::ptr_eq(rule.prefix.as_ref().unwrap(), clone.prefix.as_ref().unwrap()));
        assert!(std::sync::Arc::ptr_eq(rule.suffix.as_ref().unwrap(), clone.suffix.as_ref().unwrap()));
        let additive = rules[1].additive_symbols.as_ref().unwrap();
        assert_eq!(additive.iter().map(|(weight, symbol)| (*weight, symbol.as_text().unwrap())).collect::<Vec<_>>(),
            [(5, "V"), (1, "I"), (0, "")]);
        assert!(std::sync::Arc::ptr_eq(additive, rules[1].clone().additive_symbols.as_ref().unwrap()));
    }

    #[test]
    fn counter_style_symbol_metadata_keeps_empty_values_distinct_from_missing() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style empty { system:extends base; prefix:""; suffix:""; negative:"" ""; pad:0 "" }
            @counter-style missing { system:extends base; prefix:initial; suffix:12; negative:12; pad:-1 "x" }
            @counter-style escaped { system:cyclic; symbols:\41  \42 ; prefix:"\5b "; suffix:"\5d " }
            @counter-style math-zero { system:extends base; pad:calc(-1) X }
        "#);
        assert_eq!(rules[0].prefix.as_ref().and_then(|symbol| symbol.as_text()), Some(""));
        assert_eq!(rules[0].suffix.as_ref().and_then(|symbol| symbol.as_text()), Some(""));
        assert_eq!(rules[0].negative.as_ref().unwrap().before.as_text(), Some(""));
        assert_eq!(rules[0].negative.as_ref().unwrap().after.as_text(), Some(""));
        assert_eq!(rules[0].pad.as_ref().unwrap().width, 0);
        assert_eq!(rules[0].pad.as_ref().unwrap().symbol.as_text(), Some(""));
        assert!(rules[1].prefix.is_none() && rules[1].suffix.is_none()
            && rules[1].negative.is_none() && rules[1].pad.is_none());
        assert_eq!(rules[2].symbols.as_ref().unwrap().iter().map(|symbol| symbol.as_text().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(rules[2].prefix.as_ref().and_then(|symbol| symbol.as_text()), Some("["));
        assert_eq!(rules[2].suffix.as_ref().and_then(|symbol| symbol.as_text()), Some("]"));
        assert_eq!(rules[3].pad.as_ref().unwrap().width, 0);
        assert_eq!(rules[3].pad.as_ref().unwrap().symbol.as_text(), Some("X"));
        assert_eq!(parse_counter_style_symbol(" /* leading */ \"X\" /* trailing */ ").as_ref().and_then(|symbol| symbol.as_text()), Some("X"));
        assert!(parse_counter_style_symbol("\"X\" /* trailing */ \"Y\"").is_none());
    }

    #[test]
    fn counter_style_ranges_compile_last_valid_descriptor_in_source_order() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style retained { system:cyclic; symbols:"A"; range:1 2; range:4 5; range:3 1 }
            @counter-style own-auto { system:extends retained; range:1 2; range:auto; range:3 1 }
            @counter-style missing { system:extends retained; range:3 1 }
            @counter-style inherited { system:extends retained }
            @counter-style important { system:extends retained; range:4 5; range:auto !important }
        "#);
        assert_eq!(rules.len(), 5);
        let Some(CounterStyleRange::Bounds(bounds)) = &rules[0].range else {
            panic!("last valid range should be compiled");
        };
        assert_eq!(&**bounds, &[(4, 5)]);
        assert_eq!(rules[1].range, Some(CounterStyleRange::Auto));
        assert_eq!(rules[2].range, None);
        assert_eq!(rules[3].range, None);
        assert_eq!(rules[4].range, rules[0].range);
        let cloned = rules[0].clone();
        let Some(CounterStyleRange::Bounds(cloned_bounds)) = &cloned.range else {
            panic!("cloned metadata should retain bounds");
        };
        assert!(std::sync::Arc::ptr_eq(bounds, cloned_bounds));
    }
}

#[cfg(test)]
mod parse_reuse_tests {
    use super::*;

    #[test]
    fn flat_declaration_blocks_borrow_raw_source() {
        for block in [
            "",
            "color:red; font:20px/30px sans-serif",
            r#"content:"Unicode \00e9 {;} /*literal*/";--label:'café';background:url("data:image/svg+xml,{x}")"#,
            r"--escaped: \{; color:blue;",
            "/* {ignored} */ color:red;",
            r#"content:"unterminated { ;"#,
        ] {
            let (declarations, nested) = split_nested_style_rules(block);
            assert!(matches!(declarations, std::borrow::Cow::Borrowed(_)), "{block:?}");
            assert_eq!(declarations.as_ref(), block);
            assert!(nested.is_empty(), "{block:?}");
        }
    }

    #[test]
    fn borrowed_nested_rules_preserve_custom_blocks_at_rules_and_recovery() {
        let block = r#"color:red;--payload:{label:"café;{}"}; & .child {content:"raw;{}"} @media (min-width:1px) {&:hover {color:blue}} opacity:1;"#;
        let (declarations, nested) = split_nested_style_rules(block);
        assert_eq!(declarations.as_ref(), r#"color:red;--payload:{label:"café;{}"}; opacity:1;"#);
        assert_eq!(nested, vec![
            ("& .child", r#"content:"raw;{}""#),
            ("@media (min-width:1px)", "&:hover {color:blue}"),
        ]);
        for (selector, body) in &nested {
            let source = block.as_ptr() as usize..block.as_ptr() as usize + block.len();
            assert!(source.contains(&(selector.as_ptr() as usize)));
            assert!(source.contains(&(body.as_ptr() as usize)));
        }
        let (declarations, nested) = split_nested_style_rules("color:red;& .tail {color:blue");
        assert_eq!(declarations.as_ref(), "color:red;");
        assert_eq!(nested, vec![("& .tail", "color:blue")]);
    }

    #[test]
    fn allocation_free_scrollbar_suffix_preserves_ascii_case_and_unicode() {
        let rules = parse_stylesheet(
            ".café::-WEBKIT-scrollbar{display:none!important}\
             .café{content:'/*literal*/ {;}';color:red}\
             .bad:unknown-pseudo{color:blue}\
             @media (min-width:1px){.tail{color:green}}"
        ).unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].original_selector, ".café::-WEBKIT-scrollbar");
        assert_eq!(rules[0].important_declarations.get("scrollbar-width").map(String::as_str), Some("none"));
        assert_eq!(rules[1].declarations.get("content").map(String::as_str), Some("'/*literal*/ {;}'"));
        assert_eq!(rules[2].original_selector, ".tail");
    }

    #[test]
    #[ignore = "manual CSS parser timing; optionally set WEBCORE_CSS_PARSE_FIXTURE to extracted Gmail CSS"]
    fn benchmark_gmail_sized_css_parser() {
        let css = match std::env::var("WEBCORE_CSS_PARSE_FIXTURE") {
            Ok(path) => std::fs::read_to_string(path).expect("read UTF-8 CSS fixture"),
            Err(std::env::VarError::NotPresent) => {
                let mut css = String::with_capacity(8 * 1024 * 1024);
                for index in 0..35_000 {
                    use std::fmt::Write;
                    writeln!(css,
                        ".gmail-{index}[data-state=\"active\"]:hover{{color:var(--mail-foreground,#202124);\
                         padding:4px 8px;display:flex;font:14px/20px sans-serif;\
                         content:\"café {{;}} /*literal*/\";background:url(\"data:image/svg+xml,{{icon}}\");}}"
                    ).unwrap();
                }
                css
            }
            Err(error) => panic!("CSS fixture environment: {error}"),
        };
        let started = std::time::Instant::now();
        let mut count = 0;
        for _ in 0..10 {
            let rules = parse_stylesheet(std::hint::black_box(&css)).unwrap();
            count = rules.len();
            assert!(count > 0, "fixture must contain style rules");
            std::hint::black_box(rules);
        }
        eprintln!("CSS bytes={}, rules={}, ten parses={:?}", css.len(), count, started.elapsed());
    }

    #[test]
    fn parsed_selector_list_preserves_pseudo_elements_and_source_order() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@layer first, second; @layer second { :root { --tone: red } .x, .x:hover, .x::before { color: var(--tone) } } .last { color: blue }");
        assert_eq!(sheet.layer_order, vec!["first", "second"]);
        assert_eq!(sheet.variables["--tone"], "red");
        let selectors: Vec<_> = sheet.rules.iter().map(|rule| rule.original_selector.as_str()).collect();
        assert_eq!(selectors, vec![":root", ".x", ".x:hover", ".x::before", ".last"]);
        assert!(sheet.rules[2].is_hover);
        assert_eq!(sheet.rules[3].pseudo_element, PseudoElement::Before);
        assert_eq!(sheet.rules[3].layer, "second");
        assert!(sheet.rules[4].layer.is_empty());
    }

    #[test]
    fn invalid_selector_rejects_whole_list_after_valid_selector() {
        let rules = parse_stylesheet(".good, .bad:unknown-pseudo { color: red } .last { color: blue }").unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].original_selector, ".last");
    }

    #[test]
    fn structural_page_walk_preserves_mixed_case_and_utf8_offsets() {
        let rules = extract_page_rules_cleaned(".x { content: '\u{20ac}' } @PaGe :first { margin: 1px } @PAGE :left { size: A4 }");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].selector, ":first");
        assert_eq!(rules[0].declarations.get("margin").map(String::as_str), Some("1px"));
        assert_eq!(rules[1].selector, ":left");
    }
}

/// Case-insensitive substring search without allocating a lowercased copy.
pub fn find_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let needle_bytes = needle.as_bytes();
    let nlen = needle_bytes.len();
    if nlen == 0 {
        return Some(0);
    }
    let hbytes = haystack.as_bytes();
    if hbytes.len() < nlen {
        return None;
    }
    let mut start = 0;
    if needle_bytes[0].is_ascii_punctuation() {
        let last_start = hbytes.len() - nlen;
        let mut previous = 0;
        let mut dense_candidates = 0;
        let mut dense_start = None;
        for (i, _) in haystack.match_indices(char::from(needle_bytes[0])) {
            if i > last_start {
                break;
            }
            // Dense punctuation favors the byte loop over repeated candidate searches.
            dense_candidates = if i - previous < 8 {
                dense_candidates + 1
            } else {
                0
            };
            previous = i;
            if dense_candidates == 4 {
                dense_start = Some(i);
                break;
            }
            if hbytes[i..i + nlen].eq_ignore_ascii_case(needle_bytes) {
                return Some(i);
            }
        }
        match dense_start {
            Some(i) => start = i,
            None => return None,
        }
    }
    'outer: for i in start..=(hbytes.len() - nlen) {
        for j in 0..nlen {
            if hbytes[i + j].to_ascii_lowercase() != needle_bytes[j].to_ascii_lowercase() {
                continue 'outer;
            }
        }
        return Some(i);
    }
    None
}

#[cfg(test)]
mod case_insensitive_search_tests {
    use super::find_case_insensitive;

    fn naive(haystack: &str, needle: &str) -> Option<usize> {
        let needle = needle.as_bytes();
        if needle.is_empty() {
            return Some(0);
        }
        haystack
            .as_bytes()
            .windows(needle.len())
            .position(|window| {
                window
                    .iter()
                    .zip(needle)
                    .all(|(a, b)| a.to_ascii_lowercase() == b.to_ascii_lowercase())
            })
    }

    #[test]
    fn candidate_search_matches_naive_byte_windows() {
        let atoms = ["a", "A", "<", "/", "\u{130}", "\u{20ac}"];
        let needles = [
            "",
            "a",
            "A",
            "<a",
            "/A",
            "</script>",
            "\u{130}",
            "\u{20ac}",
            "<\u{130}",
            "<\u{20ac}",
            "0a",
            "\n",
            "\0",
        ];
        for length in 0..=4 {
            for mut code in 0..atoms.len().pow(length) {
                let mut haystack = String::new();
                for _ in 0..length {
                    haystack.push_str(atoms[code % atoms.len()]);
                    code /= atoms.len();
                }
                for needle in needles {
                    assert_eq!(
                        find_case_insensitive(&haystack, needle),
                        naive(&haystack, needle),
                        "{haystack:?} / {needle:?}"
                    );
                }
            }
        }
        for byte in 0u8..=127 {
            if !byte.is_ascii_punctuation() {
                continue;
            }
            let needle = format!("{}Ab\u{130}", char::from(byte));
            let haystack = format!(
                "\u{20ac}\u{130}{}wrong{}",
                char::from(byte),
                needle.to_ascii_uppercase()
            );
            assert_eq!(
                find_case_insensitive(&haystack, &needle),
                naive(&haystack, &needle)
            );
        }
    }

    #[test]
    fn dense_candidate_fallback_preserves_first_match_and_offsets() {
        for prefix in ["", "\u{130}\u{20ac}", "long candidate-free prefix"] {
            for unit in ["<", "<x", "<abcdef", "<abcdefghijklmno"] {
                let haystack = format!("{prefix}{}\u{130}</ScRiPt></script>", unit.repeat(100));
                assert_eq!(
                    find_case_insensitive(&haystack, "</script>"),
                    naive(&haystack, "</script>")
                );
                assert_eq!(find_case_insensitive(&haystack, "</style>"), None);
                assert_eq!(find_case_insensitive(&haystack, "<"), naive(&haystack, "<"));
            }
        }
    }
}

/// Detect and strip pseudo-elements from a selector string.
/// Returns (cleaned_selector, PseudoElement, is_slotted, slotted_slot_selector).
fn pseudo_name_matches(source: &str, name: &str) -> bool {
    source
        .strip_prefix(name)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(':'))
}

fn simple_pseudo_element(source: &str) -> Option<(usize, PseudoElement)> {
    for (name, kind) in [
        ("before", PseudoElement::Before),
        ("after", PseudoElement::After),
        ("selection", PseudoElement::Selection),
        ("marker", PseudoElement::Marker),
        ("first-line", PseudoElement::FirstLine),
        ("first-letter", PseudoElement::FirstLetter),
        ("placeholder", PseudoElement::Placeholder),
        ("file-selector-button", PseudoElement::FileSelectorButton),
        ("details-content", PseudoElement::DetailsContent),
        ("spelling-error", PseudoElement::SpellingError),
        ("grammar-error", PseudoElement::GrammarError),
        ("backdrop", PseudoElement::Backdrop),
    ] {
        if pseudo_name_matches(source, name) {
            return Some((name.len(), kind));
        }
    }
    None
}

fn part_arguments_valid(source: &str) -> bool {
    let names = super::syntax::split_component_tokens(source);
    !names.is_empty() && names.iter().all(|name| super::syntax::keyword_token(name).is_some())
}

/// Split what follows `::part(...)` into its pseudo-classes and a trailing
/// pseudo-element (`None` when absent, `Ignored` when unsupported).
fn split_part_state(state: &str, namespaces: &NamespaceBindings) -> (String, PseudoElement) {
    if !state.contains("::") { return (state.to_owned(), PseudoElement::None); }
    let (base, pseudo, _, _) = strip_pseudo_element_with_namespaces(&format!("*{state}"), namespaces);
    let base = base.trim().strip_prefix('*').unwrap_or(base.trim()).to_owned();
    // A second `::` left over (`::part(a)::part(b)`) is unsupported.
    if base.contains("::") || pseudo == PseudoElement::None { return (base, PseudoElement::Ignored); }
    (base, pseudo)
}

fn strip_pseudo_element_with_namespaces(sel: &str, namespaces: &NamespaceBindings)
    -> (String, PseudoElement, bool, Option<CssSelector>) {
    // Only top-level colon tokens can introduce a rule's pseudo-element.
    // Attribute strings and nested functional lists are opaque here.
    for pos in super::syntax::top_level_delimiters(sel, b':') {
        let double = sel[pos..].starts_with("::");
        let start = pos + if double { 2 } else { 1 };
        let Some((name, consumed, function)) = super::syntax::name_token(&sel[start..]) else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        if !double && !matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter") {
            continue;
        }
        if function {
            let Some((inner, end)) = super::syntax::function_body(&sel[start..], consumed) else {
                return (String::new(), PseudoElement::Ignored, false, None);
            };
            if name == "part" && part_arguments_valid(inner) {
                // A trailing pseudo-element belongs to the part, not the host.
                let (state, pseudo) = split_part_state(&sel[start + end..], namespaces);
                if pseudo == PseudoElement::Ignored {
                    return (String::new(), PseudoElement::Ignored, false, None);
                }
                let clean = format!("{}{}", &sel[..pos], state);
                let clean = if clean.trim().is_empty() { "*".into() } else { clean };
                return (clean, PseudoElement::Ignored, false, None);
            }
            // CSS Custom Highlight API §3.1: `::highlight(<custom-ident>)`,
            // last in the selector (no pseudo-classes may follow it).
            if name == "highlight" && double {
                let rest = &sel[start + end..];
                // `::highlight(*)` is the universal base (tentative).
                let ident = if inner.trim() == "*" { Some("*".to_string()) } else { super::syntax::keyword_token(inner).map(|k| k.into_owned()) };
                let Some(ident) = ident.filter(|_| rest.trim().is_empty())
                else { return (String::new(), PseudoElement::Ignored, false, None); };
                let prefix = &sel[..pos];
                let implied = prefix.trim_end().ends_with(['>', '+', '~'])
                    || (prefix.ends_with(char::is_whitespace) && !prefix.trim().is_empty());
                let clean = format!("{}{}", prefix, if implied { "*" } else { "" }).trim().to_string();
                let clean = if clean.is_empty() { "*".to_string() } else { clean };
                return (clean, PseudoElement::Highlight(super::cascade::highlight::intern(&ident)), false, None);
            }
            // css-view-transitions-1 §3.2: the named view transition
            // pseudo-elements, last in the selector (`:only-child` may follow).
            if double && let Some(kind) = super::view_transition::functional_kind(&name) {
                let Some(code) = super::view_transition::encode(kind, Some(inner), &sel[start + end..])
                else { return (String::new(), PseudoElement::Ignored, false, None); };
                let prefix = &sel[..pos];
                let implied = prefix.trim_end().ends_with(['>', '+', '~'])
                    || (prefix.ends_with(char::is_whitespace) && !prefix.trim().is_empty());
                let clean = format!("{}{}", prefix, if implied { "*" } else { "" }).trim().to_string();
                let clean = if clean.is_empty() { "*".to_string() } else { clean };
                return (clean, PseudoElement::ViewTransition(code), false, None);
            }
            if name != "slotted" {
                return (String::new(), PseudoElement::Ignored, false, None);
            }
            // css-scoping-1 §3.2.2: only a tree-abiding pseudo-element may
            // follow `::slotted()`; it styles that part of the slotted node.
            let mut rest = &sel[start + end..];
            let mut slotted_pseudo = PseudoElement::None;
            if let Some(name) = rest.strip_prefix("::") {
                let lower = name.to_ascii_lowercase();
                match simple_pseudo_element(&lower) {
                    Some((len, pe @ (PseudoElement::Before | PseudoElement::After | PseudoElement::Marker
                        | PseudoElement::Placeholder | PseudoElement::FileSelectorButton
                        | PseudoElement::DetailsContent)))
                        if len == name.len() => {
                        slotted_pseudo = pe;
                        rest = "";
                    }
                    _ => return (String::new(), PseudoElement::Ignored, false, None),
                }
            }
            let clean = format!("{}{}", inner.trim(), rest);
            let prefix = sel[..pos].trim();
            let slot_selector = if prefix.is_empty() {
                None
            } else {
                // The slot is the subject of what precedes `::slotted()`: after
                // a trailing combinator (`:host ::slotted(x)`, `.wrap >
                // ::slotted(x)`) it is the implied `*` compound.
                let trailing = sel[..pos].ends_with(char::is_whitespace)
                    || prefix.ends_with(['>', '+', '~']);
                let source = if trailing { format!("{prefix} *") } else { prefix.to_string() };
                let parsed = parse_selector_with_namespaces(&source, namespaces);
                if parsed.valid { Some(parsed) } else { None }
            };
            return (clean, slotted_pseudo, true, slot_selector);
        }
        let pe = if let Some((_, pe)) = simple_pseudo_element(&name) {
            pe
        } else if name == "target-text" && double {
            // css-pseudo-4 §3.1: a highlight pseudo, cascaded and painted
            // with the custom highlights under a reserved name.
            PseudoElement::Highlight(super::cascade::highlight::intern(super::cascade::highlight::TARGET_TEXT))
        } else if name == "-webkit-scrollbar" {
            PseudoElement::None
        } else if name == "view-transition" && double {
            let Some(code) = super::view_transition::encode(super::view_transition::VtPseudo::Root, None,
                &sel[start + consumed..])
            else { return (String::new(), PseudoElement::Ignored, false, None); };
            let prefix = &sel[..pos];
            let implied = prefix.trim_end().ends_with(['>', '+', '~'])
                || (prefix.ends_with(char::is_whitespace) && !prefix.trim().is_empty());
            let clean = format!("{}{}", prefix, if implied { "*" } else { "" }).trim().to_string();
            let clean = if clean.is_empty() { "*".to_string() } else { clean };
            return (clean, PseudoElement::ViewTransition(code), false, None);
        } else {
            return (String::new(), PseudoElement::Ignored, false, None);
        };
        // A pseudo-element right after a combinator (`.a > ::before`,
        // `.a :before`) belongs to an implied `*`, not to the left compound.
        let prefix = &sel[..pos];
        let implied = prefix.trim_end().ends_with(['>', '+', '~'])
            || (prefix.ends_with(char::is_whitespace) && !prefix.trim().is_empty());
        let rest = &sel[start + consumed..];
        // `::before::marker` / `::after::marker` keep the outer pseudo; the
        // rule records the nested marker (`nested_selector_marker`).
        let rest = if matches!(pe, PseudoElement::Before | PseudoElement::After)
            && rest.eq_ignore_ascii_case("::marker") { "" } else { rest };
        // `::details-content::before` (and `::after`, `::first-letter`,
        // `::first-line`) keep `::details-content` as the rule's pseudo; the
        // rule records the nested one (`nested_details_content_pseudo`).
        let rest = if pe == PseudoElement::DetailsContent
            && rest.strip_prefix("::").and_then(nested_details_content_pseudo_name).is_some() { "" } else { rest };
        let clean = format!("{}{}{}", prefix, if implied { "*" } else { "" }, rest)
            .trim()
            .to_string();
        let clean = if clean.is_empty() {
            "*".to_string()
        } else {
            clean
        };
        return (clean, pe, false, None);
    }
    (sel.to_string(), PseudoElement::None, false, None)
}

/// The pseudo-element a `::details-content` may carry of its own box
/// (css-pseudo-4 §11), by name.
fn nested_details_content_pseudo_name(name: &str) -> Option<super::rule::DetailsContentPseudo> {
    use super::rule::DetailsContentPseudo as Nested;
    [("before", Nested::Before), ("after", Nested::After),
        ("first-letter", Nested::FirstLetter), ("first-line", Nested::FirstLine)]
        .into_iter().find(|(known, _)| name.eq_ignore_ascii_case(known)).map(|(_, pseudo)| pseudo)
}

/// The pseudo-element a `::details-content` rule's selector ends in
/// (`details::details-content::before` styles the slot box's `::before`),
/// or `None` for a rule that styles the slot box itself.
fn nested_details_content_pseudo(selector: &str, pseudo: PseudoElement) -> super::rule::DetailsContentPseudo {
    if pseudo != PseudoElement::DetailsContent { return super::rule::DetailsContentPseudo::None; }
    let lower = selector.to_ascii_lowercase();
    lower.rfind("::details-content::")
        .and_then(|at| nested_details_content_pseudo_name(&lower[at + "::details-content::".len()..]))
        .unwrap_or_default()
}

/// Whether a `::before`/`::after` rule's selector ends in `::marker`, i.e.
/// it styles the marker of that pseudo-element (css-pseudo-4 §4; WPT
/// css-lists/nested-marker-styling).
fn nested_selector_marker(selector: &str, pseudo: PseudoElement) -> bool {
    const SUFFIX: &str = "::marker";
    matches!(pseudo, PseudoElement::Before | PseudoElement::After)
        && selector.len() > SUFFIX.len()
        && selector.get(selector.len() - SUFFIX.len()..).is_some_and(|tail| tail.eq_ignore_ascii_case(SUFFIX))
}

pub(crate) fn consume_block(s: &str) -> (&str, &str) {
    if let Some(contents) = s.strip_prefix('{') {
        if let Some(end) = super::syntax::top_level_delimiters(contents, b'}').next() {
            return (&contents[..end], &contents[end + 1..]);
        }
        return (contents, "");
    }
    (s, "")
}

pub(crate) struct RuleBlock<'a> {
    pub name: Option<std::borrow::Cow<'a, str>>,
    pub prelude: &'a str,
    pub body: &'a str,
}

pub(crate) fn rule_blocks(mut source: &str) -> impl Iterator<Item = RuleBlock<'_>> {
    std::iter::from_fn(move || {
        loop {
            source = source.trim_start();
            if source.is_empty() {
                return None;
            }
            let at = super::syntax::at_keyword(source);
            let (end, delimiter) = if at.is_some() {
                super::syntax::rule_prelude_end(source)?
            } else {
                (find_next_top_level_open_brace(source)?, b'{')
            };
            if delimiter == b';' {
                source = &source[end + 1..];
                continue;
            }
            let (name, prelude_start) = match at {
                Some((name, consumed)) => (Some(name), consumed),
                None => (None, 0),
            };
            let prelude = source[prelude_start..end].trim();
            let (body, remaining) = consume_block(&source[end..]);
            source = remaining;
            return Some(RuleBlock {
                name,
                prelude,
                body,
            });
        }
    })
}

/// Walk global definitions in supported grouping rules without copying bodies
/// or recursively entering ordinary style rules and opaque token contents.
pub(crate) fn global_rule_blocks(css: &str) -> impl Iterator<Item = RuleBlock<'_>> {
    let bindings = super::selector::namespace::bindings_for_source(css, &NamespaceState::default());
    global_rule_blocks_with_namespaces(css, bindings)
}

fn global_rule_blocks_with_namespaces(css: &str, namespaces: NamespaceBindings)
    -> impl Iterator<Item = RuleBlock<'_>> {
    global_rule_blocks_with_layers(css, namespaces).map(|(rule, _, _)| rule)
}

/// Global rule blocks with the cascade layer each sits in (qualified, `""`
/// when unlayered; an anonymous layer gets a name no layer order lists).
/// Global rule blocks with the cascade layer and the `@media` conditions
/// around each (`@supports` is evaluated here; `@container`/`@scope` do not
/// apply to global definitions).
fn global_rule_blocks_with_layers(css: &str, namespaces: NamespaceBindings)
    -> impl Iterator<Item = (RuleBlock<'_>, std::rc::Rc<str>, MediaConditions)> {
    #[cfg(test)]
    GLOBAL_DEFINITIONS_WORK.with(|work| {
        let mut value = work.get(); value[0] += 1; work.set(value);
    });
    let mut stack: Vec<(_, std::rc::Rc<str>, MediaConditions)> =
        vec![(rule_blocks(css), std::rc::Rc::from(""), MediaConditions::default())];
    let mut namespaces = namespaces;
    std::iter::from_fn(move || {
        loop {
            let Some(rule) = stack.last_mut()?.0.next() else {
                stack.pop();
                continue;
            };
            let layer = stack.last()?.1.clone();
            let media = stack.last()?.2.clone();
            if let Some(name) = &rule.name {
                // css-conditional-5 §8: a named condition is defined from
                // its rule on; a top-level definition, as in the sequential
                // and streamed parses.
                if name.eq_ignore_ascii_case("supports-condition") {
                    if stack.len() == 1
                        && let Some((name, supported)) =
                            supports_condition_rule(rule.prelude, rule.body, &namespaces)
                    {
                        namespaces.define_supports_condition(name, supported);
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("supports") {
                    if supports_condition_matches_with_namespaces(rule.prelude, &namespaces) {
                        stack.push((rule_blocks(rule.body), layer, media));
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("media") {
                    let inner = media.with_query(rule.prelude);
                    stack.push((rule_blocks(rule.body), layer, inner));
                    continue;
                }
                if name.eq_ignore_ascii_case("layer") {
                    let inner: std::rc::Rc<str> = if rule.prelude.trim().is_empty() {
                        std::rc::Rc::from(format!("{layer}\u{0}anonymous").as_str())
                    } else {
                        std::rc::Rc::from(qualify_layer_name(&layer, rule.prelude).as_str())
                    };
                    stack.push((rule_blocks(rule.body), inner, media));
                    continue;
                }
                // Name-defining rules in `@starting-style` apply as usual
                // (css-transitions-2 §4; WPT `starting-style-name-defining-rules`).
                if name.eq_ignore_ascii_case("container")
                    || name.eq_ignore_ascii_case("scope")
                    || (name.eq_ignore_ascii_case("starting-style") && rule.prelude.trim().is_empty())
                {
                    stack.push((rule_blocks(rule.body), layer, media));
                    continue;
                }
            }
            #[cfg(test)]
            GLOBAL_DEFINITIONS_WORK.with(|work| {
                let mut value = work.get(); value[1] += 1; work.set(value);
            });
            return Some((rule, layer, media));
        }
    })
}

fn extract_scope_selectors(prelude: &str, namespaces: &NamespaceBindings)
    -> Option<(Option<CssSelector>, Option<CssSelector>)> {
    let mut rest = prelude.trim();
    let root = if rest.starts_with('(') {
        let close = matching_paren(rest, 0)?;
        let selector = parse_scope_selector(&rest[1..close], namespaces)?;
        rest = rest[close + 1..].trim_start();
        Some(selector)
    } else { None };
    let limit = if rest.is_empty() { None } else {
        let end = keyword_token_end(rest, "to")?;
        rest = rest[end..].trim_start();
        if !rest.starts_with('(') { return None; }
        let close = matching_paren(rest, 0)?;
        let selector = parse_scope_selector(&rest[1..close], namespaces)?;
        rest = rest[close + 1..].trim();
        Some(selector)
    };
    rest.is_empty().then_some((root, limit))
}

/// A `:host()`/`:host-context()` argument as the matcher reparses it, which
/// it does without the sheet's `@namespace` bindings. A shadow host is always
/// an HTML element (DOM `attachShadow`, declarative shadow roots), so a
/// namespace constraint naming the HTML namespace holds (`*|`) and any other
/// never does (`:not(*)`; WPT css-shadow `css-scoping-shadow-host-namespace`).
/// For `:host-context()` the same reading applies to the host's ancestors:
/// an SVG ancestor of a `<foreignObject>` host is not matched by a namespaced
/// argument, and an HTML-namespace type also matches a same-named non-HTML
/// ancestor.
fn host_argument_text(selector: &CssSelector) -> String {
    let mut selector = selector.clone();
    for part in &mut selector.parts {
        if let SelectorPart::Namespace(NamespaceConstraint::Uri(uri)) = part {
            if uri.as_str() != "http://www.w3.org/1999/xhtml" {
                return ":not(*)".into();
            }
            *part = SelectorPart::Namespace(NamespaceConstraint::Any);
        }
    }
    crate::html::serializer::serialize_selector(&selector)
}

fn parse_scope_selector(selector: &str, namespaces: &NamespaceBindings) -> Option<CssSelector> {
    let selector = selector.trim();
    if selector.is_empty() {
        return None;
    }
    let parsed = parse_selector_with_namespaces(selector, namespaces);
    parsed.valid.then_some(parsed)
}

fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = open;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Split a declaration block on the semicolons that actually terminate a
/// declaration — those at the top level, outside any string or bracket.
///
/// ⛔ A `;` inside a string or `url(…)` is ordinary content (css-syntax-3
/// §5.4.4, and the custom-property "preserve the original text" rule). Splitting
/// on every `;` truncated `--sep: ";"` to a stray quote and cut
/// `url(http://x/img;v=2.png)` in half.
pub(crate) fn split_declarations(block: &str) -> Vec<&str> {
    let plain = !block.bytes().any(|byte| !byte.is_ascii()
        || matches!(byte, b'\\' | b'\'' | b'"' | b'/' | b'(' | b')'
            | b'[' | b']' | b'{' | b'}' | b'\r' | 0x0c | 0));
    #[cfg(test)]
    let plain = plain && !PLAIN_DECLARATION_SPLIT_DISABLED.with(|disabled| disabled.get());
    if plain {
        #[cfg(test)]
        PLAIN_DECLARATION_SPLIT_WORK.with(|work| {
            let mut value = work.get(); value[0] += 1; work.set(value);
        });
        return block.split(';').collect();
    }
    split_declarations_canonical(block)
}

fn split_declarations_canonical(block: &str) -> Vec<&str> {
    #[cfg(test)]
    PLAIN_DECLARATION_SPLIT_WORK.with(|work| {
        let mut value = work.get(); value[1] += 1; value[2] += block.len(); work.set(value);
    });
    let mut out = Vec::new();
    let mut start = 0;
    for end in super::syntax::top_level_delimiters(block, b';') {
        out.push(&block[start..end]);
        start = end + 1;
    }
    out.push(&block[start..]);
    out
}

#[cfg(test)]
mod plain_declaration_split_tests {
    use super::*;

    fn run<T>(disabled: bool, work: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool, [usize; 3]);
        impl Drop for Restore {
            fn drop(&mut self) {
                PLAIN_DECLARATION_SPLIT_DISABLED.with(|flag| flag.set(self.0));
                PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(
            PLAIN_DECLARATION_SPLIT_DISABLED.with(|flag| flag.replace(disabled)),
            PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.replace([0; 3])));
        let result = work();
        (result, PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.get()))
    }

    #[test]
    fn plain_declaration_split_removes_tokenizer_passes_and_preserves_order() {
        let block = "COLOR:red;color:blue!important;--Case: 17px;--Case: 19px!important;padding-top:4px;opacity:.5;color:invalid;width:40%;border-top-width:2px;";
        let parse = || (0..1024).map(|_| parse_declarations_important(block)).collect::<Vec<_>>();
        let (expected, old_work) = run(true, parse);
        let (actual, work) = run(false, parse);
        assert_eq!(actual, expected);
        assert_eq!(old_work, [0, 1024, block.len() * 1024]);
        assert_eq!(work, [1024, 0, 0]);
        assert_eq!(actual[0].0.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["color", "--Case", "padding-top", "opacity", "color", "width", "border-top-width"]);
        let source = block.as_ptr() as usize..=block.as_ptr() as usize + block.len();
        for part in split_declarations(block) {
            assert!(source.contains(&(part.as_ptr() as usize)), "split must borrow original source");
        }
    }

    #[test]
    fn plain_declaration_split_complex_and_malformed_sources_keep_canonical_fallback() {
        for source in [
            "--label:caf\u{e9};color:red", "--\u{05d0}:value;color:blue",
            "c\\6flor:red;--escaped:a\\;b", "color:red/*;*/;width:1px",
            "content:'a;b';color:red", "content:\"unterminated;\ncolor:red",
            "background:url(data:image/png;a);color:red", "width:calc(1px + 2%);color:red",
            "--payload:{x:y;a:b};color:red", "--tokens:[a;b];color:red",
            "--bad:(a;b;color:red", "color:red);width:1px", "color:red};width:1px",
            "--slash:a/b;color:red", "color:red;\r\nwidth:1px", "color:red;\x0cwidth:1px",
            "color:red;\0width:1px", "--newline:a\\\n;color:blue",
        ] {
            let (actual, work) = run(false, || split_declarations(source));
            let (expected, _) = run(true, || split_declarations(source));
            assert_eq!(actual, expected, "{source:?}");
            assert_eq!(work, [0, 1, source.len()], "{source:?}");
            assert_eq!(run(false, || parse_declarations_important(source)).0,
                run(true, || parse_declarations_important(source)).0, "{source:?}");
            assert_eq!(run(false, || parse_declarations(source)).0,
                run(true, || parse_declarations(source)).0, "{source:?}");
        }
        for source in ["", ";", "color:red;;", "broken;COLOR:blue!important;", "--x:;color:red"] {
            assert_eq!(run(false, || parse_declarations_important(source)).0,
                run(true, || parse_declarations_important(source)).0);
            assert_eq!(run(false, || split_declarations(source)).0,
                run(true, || split_declarations(source)).0);
        }
    }

    const SOURCE: &str = "@layer base,theme;body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}@layer base{.item{color:red;padding:3px;--ink:blue}}@media (min-width:300px){@layer theme{.item{color:var(--ink);border-top:2px solid green}}}.item::before{content:'Badge; ';color:blue}.item{width:70%;min-height:20px;color:purple!important;color:invalid}";

    fn sheet(disabled: bool, split: Option<usize>) -> Stylesheet {
        run(disabled, || {
            let mut sheet = Stylesheet::default();
            if let Some(split) = split {
                let mut buffer = crate::CssStreamBuffer::default();
                for (text, eof) in [(&SOURCE[..split], false), (&SOURCE[split..], true)] {
                    sheet.append_fragment(buffer.push_batch(text, eof)
                        .parse("about:plain-declarations", &MediaConditions::default()));
                }
            } else { sheet.parse_and_add_author(SOURCE); }
            sheet
        }).0
    }

    fn signature(sheet: &Stylesheet) -> Vec<String> {
        sheet.rules.iter().map(|rule| format!("{:?}", (
            &rule.selectors, &rule.declarations, &rule.important_declarations,
            rule.specificity, &rule.media_condition, &rule.layer, &rule.pseudo_element,
        ))).collect()
    }

    #[test]
    fn plain_declaration_split_streamed_and_whole_rule_sources_match_every_split() {
        let whole = sheet(true, None);
        assert_eq!(signature(&sheet(false, None)), signature(&whole));
        for split in 0..=SOURCE.len() {
            let actual = sheet(false, Some(split));
            let expected = sheet(true, Some(split));
            assert_eq!(signature(&actual), signature(&expected), "split={split}");
            assert_eq!(signature(&actual), signature(&whole), "split={split}");
            assert_eq!(actual.layer_declarations, expected.layer_declarations);
            assert_eq!(actual.layer_order, expected.layer_order);
            assert_eq!(actual.source_count, expected.source_count);
        }
    }

    #[test]
    fn plain_declaration_split_styles_geometry_pixels_match_canonical_dpr_1_2() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text), (&b.tag, &b.text));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for width in [240.0, 420.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut paint = |disabled, split| run(disabled, || {
                        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
                            "<!doctype html><body><main><p class=item>Ready text</p><a class=item href='/next'>Next</a><svg width=20 height=20><rect width='12' height='12' fill='red'/></svg></main>",
                            "about:plain-declarations", |_, _| {});
                        doc.stylesheet.append_fragment(sheet(disabled, split));
                        doc.device_pixel_ratio = scale;
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    }).0;
                    let expected = paint(true, None);
                    for split in [None, Some(1), Some(SOURCE.len() / 2), Some(SOURCE.len())] {
                        let actual = paint(false, split);
                        compare(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "width={width} DPR={scale} tiled={tiled} split={split:?}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static PLAIN_DECLARATION_SPLIT_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Plain splits, canonical tokenizer passes, source bytes sent to that tokenizer.
    static PLAIN_DECLARATION_SPLIT_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
}

fn declaration_parts(declaration: &str) -> Option<(String, &str)> {
    let mut escaped = false;
    let colon = declaration.char_indices().find_map(|(index, ch)| {
        if escaped {
            escaped = false;
            return None;
        }
        if ch == '\\' {
            escaped = true;
            return None;
        }
        (ch == ':').then_some(index)
    })?;
    let mut chars = declaration[..colon].trim().chars().peekable();
    if !starts_css_ident(&chars) {
        return None;
    }
    let mut name = read_ident(&mut chars);
    if name == "--" || chars.next().is_some() {
        return None;
    }
    if !name.starts_with("--") {
        name.make_ascii_lowercase();
    }
    // Trimming before tokenization can turn a bad newline-terminated string
    // into a valid EOF-terminated string.
    Some((name, &declaration[colon + 1..]))
}

/// A declaration's stored value text. Ordinary properties decode identifier
/// escapes; custom properties keep their tokens verbatim.
pub(crate) fn declaration_value_text(prop: &str, value: &str) -> String {
    if prop.starts_with("--") { return value.to_string(); }
    let decoded = super::syntax::decode_value_escapes(value);
    // A multi-keyword `display` keeps its shortest keyword (css-display-3 §2.7).
    if prop == "display"
        && let Some(keyword) = super::display_value::canonical_specified_display(&decoded)
    {
        return keyword.to_string();
    }
    if prop.eq_ignore_ascii_case("text-indent")
        && let Some(canonical) = super::property_defs::canonical_text_indent(&decoded)
    {
        return canonical;
    }
    if matches!(prop, "translate" | "rotate" | "scale")
        && let Some(canonical) = super::transform_parse::canonical_individual_transform(prop, &decoded)
    {
        return canonical;
    }
    // Gradient preludes keep Chrome's shortest specified form (css-images-4 §3.2).
    if matches!(prop, "background" | "background-image" | "mask" | "mask-image" | "-webkit-mask"
        | "-webkit-mask-image" | "border-image" | "border-image-source" | "list-style" | "list-style-image")
        && let Some(canonical) = super::gradient_specified::canonical_radial_gradients(&decoded)
    {
        return canonical;
    }
    decoded.into_owned()
}

/// Parse "prop: value; prop: value; ..." into a map.
/// Strips `!important` from values.
pub fn parse_declarations(block: &str) -> HashMap<String, String> {
    let cleaned = super::syntax::normalize_input(block);
    let block = cleaned.as_ref();
    let mut map = HashMap::new();
    for decl in split_declarations(block) {
        let decl = decl.trim_start();
        if decl.is_empty() {
            continue;
        }
        if let Some((prop, raw_value)) = declaration_parts(decl) {
            let Some((value, _)) = strip_important_flag(raw_value) else {
                continue;
            };
            if tree_counting_declaration_invalid(&prop, value) {
                continue;
            }
            if !prop.is_empty() && (!value.is_empty() || prop.starts_with("--")) {
                let value = declaration_value_text(&prop, value);
                map.insert(prop, value);
            }
        }
    }
    map
}

/// A declaration holding a tree-counting function that the property's
/// grammar rejects with an `<integer>` in its place (css-values-5 §9).
/// Custom properties keep the function as tokens.
fn tree_counting_declaration_invalid(prop: &str, value: &str) -> bool {
    !prop.starts_with("--") && super::arbitrary_substitution::contains_tree_counting(value)
        && !declaration_is_valid(prop, value)
}

/// Parse declarations, splitting into (normal, important) maps.
/// Properties with `!important` go into the second map.
pub fn parse_declarations_important(block: &str) -> (Declarations, Declarations) {
    let cleaned = super::syntax::normalize_input(block);
    let block = cleaned.as_ref();
    let mut normal = Declarations::new();
    let mut important = Declarations::new();
    let declarations = split_declarations(block);
    let last = declarations.len().saturating_sub(1);
    for (index, decl) in declarations.into_iter().enumerate() {
        let decl = decl.trim_start();
        if decl.is_empty() {
            continue;
        }
        // css-syntax-3 §5.4: a sheet that ends inside a string, function or
        // block closes it at EOF, so the last declaration keeps its value
        // (WPT `variable-reference-25…29/33/35`: `color: var(--a` at the end
        // of a `<style>` is `var(--a)`).
        let closed;
        let decl = if index == last
            && decl.bytes().any(|byte| matches!(byte, b'(' | b'[' | b'{' | b'"' | b'\''))
            && let Some(value) = super::syntax::close_at_eof(decl)
        {
            closed = value;
            closed.as_str()
        } else { decl };
        // css-syntax-3 §4.3.5/§4.3.6: a string broken by a newline or a
        // `url(` broken by a quote or newline is a bad-string/bad-url token,
        // and a declaration holding one is invalid (the value is trimmed
        // below, which would otherwise turn `"⏎` at the end of a sheet into
        // a string closed at EOF; WPT `variable-reference-32/34`).
        if (decl.contains('\n') || decl.as_bytes().windows(4).any(|part| part.eq_ignore_ascii_case(b"url(")))
            && super::syntax::has_bad_token(decl)
        {
            continue;
        }
        if let Some((prop, raw_value)) = declaration_parts(decl) {
            let Some((value, is_important)) = strip_important_flag(raw_value) else {
                continue;
            };
            // css-variables-2 §2.3: a `var()` whose name is empty or whose
            // name or fallback breaks the `<declaration-value>` grammar (a
            // top-level `;` or `!`) makes the declaration invalid at parse
            // time, so it drops instead of replacing an earlier value (WPT
            // `variable-reference-07/08`, `variable-declaration-11…13`); the
            // name itself is checked at computed-value time.
            if super::syntax::find_function(value, "var").is_some()
                && var_function_validity(value).is_err()
            {
                continue;
            }
            // css-values-5 §9: `sibling-index()`/`sibling-count()` are
            // `<integer>`s, typed at parse time like any other value
            // (`width: sibling-index()` drops as `width: 3` does).
            if tree_counting_declaration_invalid(&prop, value) {
                continue;
            }
            if !prop.is_empty() && (!value.is_empty() || prop.starts_with("--")) {
                let value = declaration_value_text(&prop, value);
                if is_important {
                    important.append_source(prop, value);
                } else {
                    normal.append_source(prop, value);
                }
            }
        }
    }
    if block.len() >= 11 && block.as_bytes().windows(11).any(|part| part.eq_ignore_ascii_case(b"revert-rule")) {
        normal.drop_shadowed_by_revert_rule();
        important.drop_shadowed_by_revert_rule();
    }
    (normal, important)
}

/// `@counter-style` descriptors: like a declaration block, but an invalid
/// value is dropped instead of replacing an earlier valid one
/// (css-syntax-3 §5.4.4; WPT `descriptor-fallback-invalid`: `fallback: "*"`
/// leaves the earlier `fallback: decimal-leading-zero`).
pub(super) fn valid_counter_style_descriptors(block: &str, declarations: &Declarations) -> Declarations {
    let cleaned = super::syntax::normalize_input(block);
    let mut valid = Declarations::new();
    for decl in split_declarations(cleaned.as_ref()) {
        let Some((prop, raw_value)) = declaration_parts(decl.trim_start()) else { continue };
        let Some((value, false)) = strip_important_flag(raw_value) else { continue };
        let value = declaration_value_text(&prop, value);
        if super::cssom_rules::counter_style_descriptor_valid(&prop, &value) {
            valid.append_source(prop, value);
        }
    }
    // Descriptors the validator does not know keep their last value.
    for (name, value) in declarations {
        if !super::cssom_rules::COUNTER_STYLE_DESCRIPTORS.contains(&name.as_str()) {
            valid.append_source(name.clone(), value.clone());
        }
    }
    valid
}

pub(super) fn compile_counter_style_descriptors(rule: &mut CounterStyleRule) {
    for (name, value) in &rule.declarations {
        match name.as_str() {
            "range" => {
                if let Some(range) = parse_counter_style_range(value) { rule.range = Some(range); }
            }
            "symbols" => {
                if let Some(symbols) = parse_counter_style_symbols(value) { rule.symbols = Some(symbols); }
            }
            "additive-symbols" => {
                if let Some(symbols) = parse_counter_style_additive_symbols(value) { rule.additive_symbols = Some(symbols); }
            }
            "negative" => {
                if let Some(negative) = parse_counter_style_negative(value) { rule.negative = Some(negative); }
            }
            "pad" => {
                if let Some((width, symbol)) = parse_counter_style_weighted_symbol(value)
                    && let Ok(width) = usize::try_from(width)
                { rule.pad = Some(CounterStylePad { width, symbol }); }
            }
            "prefix" => {
                if let Some(symbol) = parse_counter_style_symbol(value) { rule.prefix = Some(symbol); }
            }
            "suffix" => {
                if let Some(symbol) = parse_counter_style_symbol(value) { rule.suffix = Some(symbol); }
            }
            _ => {}
        }
    }
}

pub(super) fn parse_counter_style_symbol(value: &str) -> Option<std::sync::Arc<CounterSymbol>> {
    let (leading, _) = super::syntax::trivia_prefix(value);
    let value = &value[leading..];
    if let Some((url, end)) = super::apply::parse_url_function(value)
        && end + super::syntax::trivia_prefix(&value[end..]).0 == value.len()
    {
        return Some(std::sync::Arc::new(CounterSymbol::Image(std::sync::Arc::from(url))));
    }
    if let Some((text, end)) = super::syntax::string_token(value)
        && end + super::syntax::trivia_prefix(&value[end..]).0 == value.len()
    {
        return Some(std::sync::Arc::new(CounterSymbol::text(text)));
    }
    let text = super::syntax::keyword_token(value)?;
    if ["initial", "inherit", "unset", "revert", "revert-layer", "default"]
        .iter().any(|keyword| text.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(std::sync::Arc::new(CounterSymbol::text(text)))
}

pub(super) fn parse_counter_style_symbols(value: &str) -> Option<std::sync::Arc<[std::sync::Arc<CounterSymbol>]>> {
    let parts = super::syntax::split_component_tokens(value);
    if parts.is_empty() { return None; }
    let symbols: Option<Vec<_>> = parts.into_iter().map(parse_counter_style_symbol).collect();
    Some(symbols?.into())
}

pub(super) fn parse_counter_style_negative(value: &str) -> Option<CounterStyleNegative> {
    let parts = super::syntax::split_component_tokens(value);
    let (before, after) = match parts.as_slice() {
        [before] => (parse_counter_style_symbol(before)?, std::sync::Arc::new(CounterSymbol::text(""))),
        [before, after] => (parse_counter_style_symbol(before)?, parse_counter_style_symbol(after)?),
        _ => return None,
    };
    Some(CounterStyleNegative { before, after })
}

pub(super) fn parse_counter_style_weighted_symbol(value: &str) -> Option<(i64, std::sync::Arc<CounterSymbol>)> {
    let parts = super::syntax::split_component_tokens(value);
    let [first, second] = parts.as_slice() else { return None };
    let (weight, symbol, integer) = if let Some(weight) = counter_style_integer(first) {
        (weight, parse_counter_style_symbol(second)?, first)
    } else {
        (counter_style_integer(second)?, parse_counter_style_symbol(first)?, second)
    };
    (weight >= 0 || super::calc::is_math_function(integer)).then_some((weight.max(0), symbol))
}

pub(super) fn parse_counter_style_additive_symbols(value: &str) -> Option<std::sync::Arc<[(i64, std::sync::Arc<CounterSymbol>)]>> {
    let mut symbols = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for end in super::syntax::top_level_delimiters(value, b',').into_iter()
        .chain(std::iter::once(value.len()))
    {
        let (weight, symbol) = parse_counter_style_weighted_symbol(&value[start..end])?;
        if previous.is_some_and(|previous| weight >= previous) { return None; }
        previous = Some(weight);
        symbols.push((weight, symbol));
        start = end + 1;
    }
    Some(symbols.into())
}

pub(super) fn parse_counter_style_range(value: &str) -> Option<CounterStyleRange> {
    if super::syntax::keyword_token(value).is_some_and(|name| name.eq_ignore_ascii_case("auto")) {
        return Some(CounterStyleRange::Auto);
    }
    let mut bounds = Vec::new();
    let mut start = 0;
    for end in super::syntax::top_level_delimiters(value, b',').into_iter()
        .chain(std::iter::once(value.len()))
    {
        let parts = super::syntax::split_component_tokens(&value[start..end]);
        let [lower, upper] = parts.as_slice() else { return None };
        let lower = counter_range_bound(lower, true)?;
        let upper = counter_range_bound(upper, false)?;
        if lower > upper {
            return None;
        }
        bounds.push((lower, upper));
        start = end + 1;
    }
    Some(CounterStyleRange::Bounds(bounds.into()))
}

fn counter_range_bound(value: &str, lower: bool) -> Option<i32> {
    if super::syntax::keyword_token(value).is_some_and(|name| name.eq_ignore_ascii_case("infinite")) {
        return Some(if lower { i32::MIN } else { i32::MAX });
    }
    Some(counter_style_integer(value)?.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

fn counter_style_integer(value: &str) -> Option<i64> {
    if let Ok(integer) = value.parse::<i64>() { return Some(integer); }
    if let Some(integer) = super::calc::parse_descriptor_integer(value) { return Some(i64::from(integer)); }
    let digits = value.strip_prefix('+').or_else(|| value.strip_prefix('-')).unwrap_or(value);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(if value.starts_with('-') { i64::MIN } else { i64::MAX })
}

/// Parse a single CSS selector string into a CssSelector.
#[cfg(test)]
mod view_transition_type_selector_tests {
    use super::*;

    #[test]
    fn view_transition_pseudo_selectors_distinguish_user_actions_and_element_states() {
        for pseudo in ["::view-transition", "::view-transition-new(root)",
            "::view-transition-group-children(root)"]
        {
            for state in [":visited", ":enabled", ":disabled", ":checked", ":not(:visited)"] {
                let selector = format!("{pseudo}{state}");
                assert!(!parse_selector(&selector).valid, "{selector}");
                assert!(!parse_selector_for_support(&selector).valid, "{selector}");
            }
            for state in [":hover", ":active", ":focus-visible", ":not(:focus)"] {
                let selector = format!("{pseudo}{state}");
                assert!(parse_selector(&selector).valid, "{selector}");
                assert!(parse_selector_for_support(&selector).valid, "{selector}");
            }
        }
        assert!(parse_selector("::view-transition-old(root):not(:only-child)").valid);
        assert!(!parse_selector("::view-transition:only-child").valid);
        assert!(parse_selector("a:visited").valid);
        assert!(parse_selector("input:enabled").valid);
    }

    #[test]
    fn transition_type_arguments_require_case_sensitive_custom_idents() {
        for selector in [
            ":active-view-transition-type(Foo, Bar)",
            r":active-view-transition-type(/**/Foo, bar\,baz/**/)",
            r":active-view-transition-type(\66 oo, -different)",
        ] {
            assert!(parse_selector(selector).valid, "{selector}");
            assert!(parse_selector_for_support(selector).valid, "{selector}");
        }
        for selector in [
            ":active-view-transition-type",
            ":active-view-transition-type()",
            ":active-view-transition-type(*)",
            ":active-view-transition-type(foo,)",
            ":active-view-transition-type(,foo)",
            ":active-view-transition-type(foo bar)",
            ":active-view-transition-type(foo, NoNe)",
            ":active-view-transition-type(-UA-foo)",
            r":active-view-transition-type(\6e one)",
            r":active-view-transition-type(\2d uA-foo)",
            ":active-view-transition-type(revert-layer)",
            ":active-view-transition-type(default)",
        ] {
            assert!(!parse_selector(selector).valid, "{selector}");
            assert!(!parse_selector_for_support(selector).valid, "{selector}");
        }
        let selector = parse_selector(r":active-view-transition-type(Foo, ba\72 )");
        let serialized = crate::html::serializer::serialize_selector(&selector);
        assert_eq!(serialized, ":active-view-transition-type(Foo, bar)");
        assert_eq!(selector.specificity(), parse_selector(":active-view-transition").specificity());
    }
}

pub fn parse_selector(s: &str) -> CssSelector {
    parse_selector_with_namespaces(s, &NamespaceBindings::default())
}

pub(crate) fn parse_selector_with_namespaces(s: &str, namespaces: &NamespaceBindings) -> CssSelector {
    parse_selector_impl(s, false, false, false, namespaces, false)
}

pub(super) fn parse_selector_for_support(s: &str) -> CssSelector {
    parse_selector_impl(s, true, false, false, &NamespaceBindings::default(), false)
}

fn parse_selector_impl(s: &str, strict_support: bool, inside_has: bool, relative: bool,
    namespaces: &NamespaceBindings, suppress_subject_default: bool) -> CssSelector {
    let normalized = super::syntax::normalize_input(s);
    let s = normalized.trim();
    let mut parts = Vec::new();
    // Selectors §3.1 — an unrecognised simple selector makes the whole complex
    // selector invalid. Recorded rather than acted on here: whether that kills
    // the rule depends on where the selector sits, and only the caller knows.
    let mut valid = !s.trim().is_empty();
    let mut chars = s.chars().peekable();

    while let Some(&ch) = chars.peek() {
        match ch {
            '/' if chars.clone().nth(1) == Some('*') => {
                chars.next();
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            ' ' | '\t' | '\n' => {
                // Consume all leading whitespace
                skip_selector_trivia(&mut chars);
                // Determine combinator based on the next non-whitespace character
                let next_non_ws = chars.peek().copied();
                match next_non_ws {
                    Some('>') => {
                        chars.next();
                        // Skip any whitespace after the '>'
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::Child));
                    }
                    Some('+') => {
                        chars.next();
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::AdjacentSibling));
                    }
                    Some('~') => {
                        chars.next();
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::GeneralSibling));
                    }
                    Some('|') if chars.clone().nth(1) == Some('|') => {
                        chars.next();
                        if chars.peek() == Some(&'|') {
                            chars.next();
                            skip_selector_trivia(&mut chars);
                            parts.push(SelectorPart::Combinator(Combinator::Column));
                            // `:has()` searches have no column matcher.
                            valid &= !(strict_support && inside_has);
                        } else {
                            valid = false;
                        }
                    }
                    Some(_) if !parts.is_empty() => {
                        parts.push(SelectorPart::Combinator(Combinator::Descendant));
                    }
                    _ => {}
                }
            }
            // ⛔ Skip the whitespace AFTER the combinator. Without this the
            // space in `"> em"` reaches the whitespace arm below and pushes a
            // SECOND, descendant combinator — `[Child, Descendant, em]` — which
            // matches nothing. It only bit selectors starting with a
            // combinator, because in `div > em` the whitespace arm sees the
            // `>` first and already skips past it; a RELATIVE selector like a
            // `:has(> em)` argument starts with one.
            '>' | '+' | '~' => {
                let c = match ch {
                    '>' => Combinator::Child,
                    '+' => Combinator::AdjacentSibling,
                    _ => Combinator::GeneralSibling,
                };
                chars.next();
                skip_selector_trivia(&mut chars);
                parts.push(SelectorPart::Combinator(c));
            }
            '|' => {
                chars.next();
                if chars.peek() == Some(&'|') {
                    chars.next();
                    skip_selector_trivia(&mut chars);
                    parts.push(SelectorPart::Combinator(Combinator::Column));
                    valid &= !(strict_support && inside_has);
                } else {
                    valid &= parts.is_empty() || matches!(parts.last(), Some(SelectorPart::Combinator(_)));
                    parts.push(SelectorPart::Namespace(NamespaceConstraint::None));
                    valid &= read_type_local(&mut chars, &mut parts);
                }
            }
            '#' => {
                chars.next();
                valid &= starts_css_ident(&chars);
                let id = read_ident(&mut chars);
                parts.push(SelectorPart::Id(id));
            }
            '.' => {
                chars.next();
                valid &= starts_css_ident(&chars);
                let cls = read_ident(&mut chars);
                parts.push(SelectorPart::Class(cls.into()));
            }
            ':' => {
                chars.next();
                let is_elem = chars.peek() == Some(&':');
                if is_elem {
                    chars.next();
                }
                // No current pseudo-element is allowed in :has() arguments.
                valid &= !(inside_has && is_elem);
                valid &= starts_css_ident(&chars);
                let mut name = read_ident(&mut chars).to_ascii_lowercase();
                if !is_elem && name == "-webkit-any-link" && chars.peek() != Some(&'(') {
                    name = "any-link".into();
                }
                // HTML §4.16.3: `:-webkit-autofill` is a legacy alias of `:autofill`.
                if !is_elem && name == "-webkit-autofill" && chars.peek() != Some(&'(') {
                    name = "autofill".into();
                }
                // consume optional (...)
                if chars.peek() == Some(&'(') {
                    // Collect balanced args (respecting nested parens)
                    chars.next(); // consume '('
                    let args = read_balanced_parens(&mut chars).unwrap_or_else(|| {
                        valid = false;
                        String::new()
                    });
                    if is_elem && !matches!(name.as_str(), "slotted" | "part" | "highlight")
                        && super::view_transition::functional_kind(&name).is_none() {
                        valid = false;
                    }
                    if !is_elem {
                        match name.as_str() {
                            "active-view-transition-type" => {
                                if let Some(types) = super::view_transition::type_selector_arguments(&args) {
                                    let arguments = types.iter().map(|name|
                                        super::syntax::serialize_identifier(name)).collect::<Vec<_>>().join(", ");
                                    parts.push(SelectorPart::PseudoClass(format!("{name}({arguments})")));
                                } else {
                                    valid = false;
                                }
                            }
                            // `:not()` and `:has()` take a NON-forgiving list —
                            // one unrecognised branch invalidates the selector
                            // that contains them.
                            "not" => {
                                // ⛔ TOP-LEVEL commas only. A plain `split(',')`
                                // tears a nested list apart at its inner commas,
                                // so `:not(iframe, canvas, img)` inside a
                                // `:where(...)` — the modern-reset idiom — parsed
                                // as something far weaker than written.
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has, namespaces, true))
                                    .collect();
                                if selectors.is_empty() || selectors.iter().any(|s| !s.valid) {
                                    valid = false;
                                }
                                if selectors.len() == 1 {
                                    parts.push(SelectorPart::Not(Box::new(
                                        selectors.into_iter().next().unwrap(),
                                    )));
                                } else {
                                    // Negate the union while retaining the maximum
                                    // branch specificity, not the sum of branches.
                                    parts.push(SelectorPart::Not(Box::new(CssSelector::new(
                                        vec![SelectorPart::Is(selectors)],
                                    ))));
                                }
                            }
                            // `:is()` and `:where()` take a FORGIVING list
                            // (Selectors §3.5): an unrecognised branch drops
                            // itself and the rest of the list still matches.
                            // That is the whole point of them — `:is(a, :bogus)`
                            // is how a page targets a selector some engines do
                            // not have yet.
                            "is" => {
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has, namespaces, true))
                                    .filter(|s| s.valid || strict_support)
                                    .collect();
                                if strict_support && (selectors.is_empty() || selectors.iter().any(|s| !s.valid))
                                {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Is(selectors));
                            }
                            "where" => {
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has, namespaces, true))
                                    .filter(|s| s.valid || strict_support)
                                    .collect();
                                if strict_support && (selectors.is_empty() || selectors.iter().any(|s| !s.valid))
                                {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Where(selectors));
                            }
                            "has" => {
                                valid &= !inside_has;
                                // ⛔ A LIST, split on top-level commas.
                                // `:has(h1, h2)` is "has an h1 OR an h2"; parsing
                                // the argument as one selector turned the comma
                                // into a descendant combinator, so it read as
                                // "has an h1 that contains an h2".
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_selector_impl(s, strict_support, true, true, namespaces, false))
                                    .collect();
                                if selectors.is_empty() || selectors.iter().any(|s| !s.valid) {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Has(selectors));
                            }
                            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type"
                                if super::matching::split_nth_of(&args).is_none() =>
                            {
                                if let Some((a, b)) = super::syntax::an_plus_b(&args) {
                                    parts.push(SelectorPart::Nth {
                                        a,
                                        b,
                                        from_end: name.starts_with("nth-last-"),
                                        of_type: name.ends_with("of-type"),
                                    });
                                } else {
                                    valid = false;
                                }
                            }
                            "nth-child" | "nth-last-child" => {
                                if let Some((formula, filter)) = super::matching::split_nth_of(&args) {
                                    let selectors: Vec<_> = split_selectors(filter).into_iter()
                                        .map(|source| parse_real_selector(source, strict_support, inside_has, namespaces, false)).collect();
                                    valid &= !selectors.is_empty() && selectors.iter().all(|selector|
                                        selector.valid && !selector.parts.iter().any(|part|
                                            matches!(part, SelectorPart::PseudoElement(_))));
                                    if let Some((a, b)) = super::syntax::an_plus_b(formula) {
                                        parts.push(SelectorPart::NthFiltered {
                                            a, b,
                                            from_end: name == "nth-last-child",
                                            selectors,
                                        });
                                    } else {
                                        valid = false;
                                    }
                                } else {
                                    valid = false;
                                }
                            }
                            _ => {
                                let mut args = args;
                                if matches!(name.as_str(), "host" | "host-context" | "has-slotted") {
                                    let selectors: Vec<_> = split_selectors(&args).into_iter()
                                        .map(|source| parse_real_selector(source, strict_support, inside_has, namespaces, false))
                                        .collect();
                                    // `:has-slotted()` takes a selector list
                                    // (css-scoping-1 §3.3) whose selectors may
                                    // chain light-tree siblings (`div + div`,
                                    // not `div > span`: WPT
                                    // `parse-has-slotted.tentative`); the host
                                    // forms one compound.
                                    let has_slotted = name == "has-slotted";
                                    valid &= (has_slotted || selectors.len() == 1)
                                        && !selectors.is_empty() && selectors.iter().all(|selector|
                                        selector.valid && !selector.parts.iter().any(|part| match part {
                                            SelectorPart::Combinator(Combinator::AdjacentSibling | Combinator::GeneralSibling) => !has_slotted,
                                            SelectorPart::Combinator(_) => true,
                                            _ => false,
                                        }));
                                    // These arguments are reparsed by the matcher; retain the
                                    // forgiving-list pruning performed in the enclosing context.
                                    args = selectors.iter().map(|selector| if has_slotted {
                                        crate::html::serializer::serialize_selector(selector)
                                    } else {
                                        host_argument_text(selector)
                                    }).collect::<Vec<_>>().join(", ");
                                } else if name == "dir" {
                                    if let Some(direction) = super::syntax::keyword_token(&args) {
                                        args = direction.into_owned();
                                        // Other identifiers are valid, with defined never-match
                                        // behavior, rather than an unimplemented selector feature.
                                    } else {
                                        valid = false;
                                    }
                                }
                                if !matches!(name.as_str(), "lang" | "dir" | "host" | "host-context" | "has-slotted")
                                    || (name == "lang" && !super::language::valid_arguments(&args))
                                    || (matches!(name.as_str(), "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type")
                                        && !super::matching::nth_arguments_valid(&name, &args, strict_support))
                                {
                                    valid = false;
                                }
                                let full_name = format!("{}({})", name, args);
                                parts.push(SelectorPart::PseudoClass(full_name));
                            }
                        }
                    } else if name == "highlight" {
                        // `::highlight(<custom-ident>)` (CSS Custom Highlight API §3.1).
                        valid &= !inside_has && (args.trim() == "*" || super::syntax::keyword_token(&args).is_some());
                        parts.push(SelectorPart::PseudoElement(format!("highlight({args})")));
                    } else if super::view_transition::functional_kind(&name).is_some() {
                        valid &= !inside_has && super::view_transition::valid_argument(&args, strict_support);
                        parts.push(SelectorPart::PseudoElement(format!("{name}({args})")));
                    } else if name == "part" {
                        valid &= !strict_support && part_arguments_valid(&args);
                        parts.push(SelectorPart::PseudoElement(format!("part({args})")));
                    } else {
                        let argument = parse_real_selector(&args, strict_support, inside_has, namespaces, false);
                        valid &= name == "slotted" && argument.valid
                            && !argument.parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_)))
                            && split_selectors(&args).len() == 1;
                        let full_name = format!("{}({})", name, args);
                        parts.push(SelectorPart::PseudoElement(full_name));
                    }
                } else if is_elem || matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter") {
                    valid &= !inside_has;
                    if simple_pseudo_element(&name).is_none() && name != "-webkit-scrollbar"
                        && !(is_elem && matches!(name.as_str(), "target-text" | "view-transition")) {
                        valid = false;
                    }
                    parts.push(SelectorPart::PseudoElement(name));
                } else {
                    if !is_known_pseudo_class(&name)
                        || matches!(name.as_str(), "lang" | "dir" | "not" | "is" | "where" | "has"
                            | "host-context" | "state" | "slotted" | "nth-child" | "nth-last-child"
                            | "nth-of-type" | "nth-last-of-type" | "nth-col" | "nth-last-col")
                        || (strict_support && !super::selector::pseudo_class_has_matching_support(&name))
                    {
                        valid = false;
                    }
                    parts.push(SelectorPart::PseudoClass(name));
                }
            }
            '[' => {
                chars.next();
                let mut attr_str = String::new();
                let mut quote = None;
                let mut escaped = false;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if Some(c) == quote {
                        quote = None;
                    } else if quote.is_none() {
                        if c == '/' && chars.peek() == Some(&'*') {
                            attr_str.push_str("/*");
                            chars.next();
                            while let Some(comment) = chars.next() {
                                attr_str.push(comment);
                                if comment == '*' && chars.peek() == Some(&'/') {
                                    attr_str.push('/');
                                    chars.next();
                                    break;
                                }
                            }
                            continue;
                        } else if c == '\'' || c == '"' {
                            quote = Some(c);
                        } else if c == ']' {
                            closed = true;
                            break;
                        }
                    }
                    attr_str.push(c);
                }
                if !closed || quote.is_some() {
                    valid = false;
                }
                if let Some((namespace, name, op, value, case_sensitive)) = parse_attr_selector(&attr_str, namespaces) {
                    parts.push(SelectorPart::Attribute { namespace, name, op, value, case_sensitive });
                } else {
                    valid = false;
                }
            }
            // css-nesting-1 §3.1: a nesting selector that is not inside a
            // style rule (the top level of a sheet, a `selector()` feature
            // query) is equivalent to `:scope`. Nested rules expand `&`
            // textually before their selectors are parsed, so only those
            // reach here.
            '&' => {
                chars.next();
                parts.push(SelectorPart::PseudoClass("scope".to_string()));
            }
            '*' => {
                chars.next();
                valid &=
                    parts.is_empty() || matches!(parts.last(), Some(SelectorPart::Combinator(_)));
                if chars.peek() == Some(&'|') && chars.clone().nth(1) != Some('|') {
                    chars.next();
                    parts.push(SelectorPart::Namespace(NamespaceConstraint::Any));
                    valid &= read_type_local(&mut chars, &mut parts);
                } else {
                    if let Some(namespace) = &namespaces.default {
                        parts.push(SelectorPart::Namespace(namespace.clone()));
                    }
                    parts.push(SelectorPart::Universal);
                }
            }
            _ => {
                valid &= starts_css_ident(&chars);
                let tag = read_ident(&mut chars);
                if !tag.is_empty() {
                    valid &= parts.is_empty()
                        || matches!(parts.last(), Some(SelectorPart::Combinator(_)));
                    if chars.peek() == Some(&'|') && chars.clone().nth(1) != Some('|') {
                        chars.next();
                        if let Some(namespace) = namespaces.resolve(&tag) {
                            parts.push(SelectorPart::Namespace(namespace));
                        } else { valid = false; }
                        valid &= read_type_local(&mut chars, &mut parts);
                    } else {
                        if let Some(namespace) = &namespaces.default {
                            parts.push(SelectorPart::Namespace(namespace.clone()));
                        }
                        parts.push(SelectorPart::Tag(tag));
                    }
                } else {
                    chars.next(); // skip unknown
                }
            }
        }
    }

    valid &= !parts.is_empty()
        && (relative || !matches!(parts.first(), Some(SelectorPart::Combinator(_))))
        && !matches!(parts.last(), Some(SelectorPart::Combinator(_)))
        && !parts.windows(2).any(|pair| pair.iter().all(|part| matches!(part, SelectorPart::Combinator(_))));
    if let Some(index) = parts.iter().position(|part| matches!(part, SelectorPart::PseudoElement(_))) {
        // The current pseudo rule representation cannot match descendants or
        // additional compound selectors following a pseudo-element.
        // `::part()` may be followed by one further pseudo-element of the
        // part's own (css-shadow-parts-1 §4.2), but not another `::part()`.
        let after_part = matches!(&parts[index], SelectorPart::PseudoElement(name) if name.starts_with("part("));
        // css-scoping-1 §3.2.2: `::slotted()` may be followed by one
        // tree-abiding pseudo-element (`::slotted(*)::placeholder`).
        let after_slotted = matches!(&parts[index], SelectorPart::PseudoElement(name) if name.starts_with("slotted("));
        // css-pseudo-4 §4: `::before` and `::after` take a `::marker` of
        // their own (`::before::marker`).
        let before_after = matches!(&parts[index], SelectorPart::PseudoElement(name)
            if matches!(name.as_str(), "before" | "after"));
        // css-pseudo-4 §11 (element-backed pseudo-elements): `::details-content`
        // takes the tree-abiding `::before`/`::after` and the typographic
        // `::first-letter`/`::first-line` of its own box, but not `::part()`
        // (WPT css-conditional/js/CSS-supports-details-content-pseudo-parsing).
        let details_content = matches!(&parts[index], SelectorPart::PseudoElement(name) if name == "details-content");
        let mut trailing = 0;
        // Selectors-4 §3.6.3 / css-shadow-parts-1 §4.2: tree-structural
        // pseudo-classes and the shadow-scoping `:host`, `:host-context()`
        // and `:scope` never follow a pseudo-element (Chrome 155 agrees,
        // including after `::slotted()` and `::part()`). Chrome also rejects
        // user-action pseudo-classes such as `::before:hover`, which the spec
        // allows; those stay valid here.
        use super::view_transition::{VtPseudo, functional_kind};
        let view_transition = match &parts[index] {
            SelectorPart::PseudoElement(name) if name == "view-transition" => Some(VtPseudo::Root),
            SelectorPart::PseudoElement(name) => name.split('(').next().and_then(functional_kind),
            _ => None,
        };
        // Selectors-4 §3.6.3, one rule for what may follow a pseudo-element:
        // pseudo-classes other than the tree-structural and shadow-scoping
        // ones (the named view transition pseudo-elements also take
        // `:only-child`), and the logical combinations `:is()`, `:where()`
        // and `:not()` whose arguments hold only such pseudo-classes (WPT
        // css-shadow `part/interaction-with-nested-pseudo-class`:
        // `::part(x):is(:focus)`).
        fn allowed_after_pseudo_element(part: &SelectorPart, view_transition: Option<VtPseudo>) -> bool {
            let arguments = |selector: &CssSelector| selector.valid && !selector.parts.is_empty()
                && selector.parts.iter().all(|part| allowed_after_pseudo_element(part, view_transition));
            match part {
                // Selectors 4 §3.6.3 permits user-action states on pseudos.
                // View Transitions 2 §5.1 also allows :only-child on descendants.
                SelectorPart::PseudoClass(name) if view_transition.is_some() => {
                    matches!(name.as_str(), "hover" | "active" | "focus" | "focus-visible" | "focus-within")
                        || (view_transition != Some(VtPseudo::Root) && name == "only-child")
                }
                SelectorPart::PseudoClass(name) => !matches!(name.split('(').next().unwrap_or(name),
                    "root" | "empty" | "first-child" | "last-child" | "only-child" | "first-of-type"
                    | "last-of-type" | "only-of-type" | "nth-child" | "nth-last-child" | "nth-of-type"
                    | "nth-last-of-type" | "nth-col" | "nth-last-col" | "host" | "host-context" | "scope"),
                SelectorPart::Is(list) | SelectorPart::Where(list) => !list.is_empty() && list.iter().all(arguments),
                SelectorPart::Not(inner) => arguments(inner),
                _ => false,
            }
        }
        valid &= parts[index + 1..].iter().all(|part| match part {
            SelectorPart::PseudoClass(_) | SelectorPart::Is(_) | SelectorPart::Where(_) | SelectorPart::Not(_) =>
                allowed_after_pseudo_element(part, view_transition),
            SelectorPart::PseudoElement(name) if after_part && !name.starts_with("part(") => {
                trailing += 1;
                trailing == 1
            }
            SelectorPart::PseudoElement(name) if after_slotted && matches!(name.as_str(),
                "before" | "after" | "marker" | "placeholder" | "file-selector-button" | "details-content") => {
                trailing += 1;
                trailing == 1
            }
            SelectorPart::PseudoElement(name) if before_after && name == "marker" => {
                trailing += 1;
                trailing == 1
            }
            SelectorPart::PseudoElement(name) if details_content
                && nested_details_content_pseudo_name(name).is_some() => {
                trailing += 1;
                trailing == 1
            }
            _ => false,
        });
    }
    // A default namespace also constrains an omitted universal, except the
    // subject compound inside :is(), :where() and :not() (Selectors 4).
    if let Some(namespace) = &namespaces.default {
        let mut start = 0;
        let mut insertions = Vec::new();
        for end in 0..=parts.len() {
            if end == parts.len() || matches!(parts[end], SelectorPart::Combinator(_)) {
                if start < end && !(suppress_subject_default && end == parts.len())
                    && !parts[start..end].iter().any(|part| matches!(part,
                        SelectorPart::Namespace(_) | SelectorPart::Tag(_) | SelectorPart::Universal))
                { insertions.push(start); }
                start = end + 1;
            }
        }
        for index in insertions.into_iter().rev() {
            parts.insert(index, SelectorPart::Namespace(namespace.clone()));
        }
    }
    CssSelector::new_checked(parts, valid)
}

fn read_type_local(chars: &mut std::iter::Peekable<std::str::Chars>, parts: &mut Vec<SelectorPart>) -> bool {
    if chars.peek() == Some(&'*') {
        chars.next();
        parts.push(SelectorPart::Universal);
        true
    } else {
        let valid = starts_css_ident(chars);
        let name = read_ident(chars);
        if !name.is_empty() { parts.push(SelectorPart::Tag(name)); }
        valid
    }
}

fn parse_real_selector(s: &str, strict_support: bool, inside_has: bool,
    namespaces: &NamespaceBindings, suppress_subject_default: bool) -> CssSelector {
    let mut selector = parse_selector_impl(s, strict_support, inside_has, false, namespaces, suppress_subject_default);
    selector.valid &= !selector.parts.iter().any(|part| matches!(part, SelectorPart::PseudoElement(_)));
    selector
}

fn skip_selector_trivia(chars: &mut std::iter::Peekable<std::str::Chars>) {
    loop {
        while chars.peek().is_some_and(|ch| ch.is_ascii_whitespace()) {
            chars.next();
        }
        if chars.peek() != Some(&'/') || chars.clone().nth(1) != Some('*') {
            break;
        }
        chars.next();
        chars.next();
        while let Some(ch) = chars.next() {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                break;
            }
        }
    }
}

pub(super) fn starts_css_ident(chars: &std::iter::Peekable<std::str::Chars>) -> bool {
    let mut chars = chars.clone();
    let name_start = |c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
    let valid_escape = |c: Option<char>| c.is_some_and(|c| !matches!(c, '\n' | '\r' | '\x0c'));
    match chars.next() {
        Some('-') => match chars.next() {
            Some('\\') => valid_escape(chars.next()),
            Some(c) => c == '-' || name_start(c),
            None => false,
        },
        Some('\\') => valid_escape(chars.next()),
        Some(c) => name_start(c),
        None => false,
    }
}

pub(super) fn read_ident(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(&c) = chars.peek() {
        if c == '\\' {
            chars.next(); // consume '\'
            if let Some(escaped) = read_css_ident_escape(chars) {
                s.push(escaped);
            }
        } else if c.is_ascii_alphanumeric() || !c.is_ascii() || c == '-' || c == '_' {
            s.push(c);
            chars.next();
        } else {
            break;
        }
    }
    s
}

pub(crate) fn read_css_ident_escape(
    chars: &mut std::iter::Peekable<std::str::Chars>,
) -> Option<char> {
    let &first = chars.peek()?;
    if first == '\n' || first == '\r' || first == '\x0c' {
        return None;
    }

    if first.is_ascii_hexdigit() {
        let mut hex = String::new();
        while hex.len() < 6 {
            let Some(&c) = chars.peek() else {
                break;
            };
            if !c.is_ascii_hexdigit() {
                break;
            }
            hex.push(c);
            chars.next();
        }

        if matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r' | '\x0c')) {
            if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                chars.next();
            }
        }

        return u32::from_str_radix(&hex, 16)
            .ok()
            .filter(|value| *value != 0)
            .and_then(char::from_u32)
            .or(Some('\u{fffd}'));
    }

    chars.next()
}

/// Split a selector list at commas, respecting parentheses nesting.
/// e.g. "body:not(.a,.b) .c, div" → ["body:not(.a,.b) .c", " div"]
pub(crate) fn split_selectors(s: &str) -> Vec<&str> {
    super::syntax::selector_list(s)
}

/// Consume characters until the matching `)` for an already-consumed `(`.
/// Handles nested parens. Returns the content (without the outer parens).
fn read_balanced_parens(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
    let mut s = String::new();
    let mut depth = 1usize;
    let mut quote = None;
    while let Some(c) = chars.next() {
        if c == '\\' {
            s.push(c);
            s.push(chars.next()?);
            continue;
        }
        if Some(c) == quote {
            quote = None;
        } else if quote.is_none() {
            if c == '\'' || c == '"' {
                quote = Some(c);
            } else if c == '/' && chars.peek() == Some(&'*') {
                s.push_str("/*");
                chars.next();
                loop {
                    let c = chars.next()?;
                    s.push(c);
                    if c == '*' && chars.peek() == Some(&'/') {
                        s.push(chars.next()?);
                        break;
                    }
                }
                continue;
            }
        }
        if quote.is_some() || c == '\'' || c == '"' {
            s.push(c);
            continue;
        }
        match c {
            '(' => {
                depth += 1;
                s.push(c);
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s);
                }
                s.push(c);
            }
            _ => {
                s.push(c);
            }
        }
    }
    None
}

fn parse_attr_selector(source: &str, namespaces: &NamespaceBindings)
    -> Option<(NamespaceConstraint, String, AttrOp, String, Option<bool>)> {
    let skip_trivia = |s: &str| super::syntax::trivia_prefix(s).0;
    let source = &source[skip_trivia(source)..];
    let (namespace, source) = if let Some(source) = source.strip_prefix("*|") {
        (NamespaceConstraint::Any, source)
    } else if let Some(source) = source.strip_prefix('|') {
        (NamespaceConstraint::None, source)
    } else {
        let (prefix, end, function) = super::syntax::name_token(source)?;
        if function { return None; }
        let rest = &source[end..];
        if rest.starts_with('|') && !rest.starts_with("|=") {
            (namespaces.resolve(&prefix)?, &rest[1..])
        } else { (NamespaceConstraint::None, source) }
    };
    let (name, end, function) = super::syntax::name_token(source)?;
    if function { return None; }
    let mut rest = &source[end..];
    rest = &rest[skip_trivia(rest)..];
    if rest.is_empty() {
        return Some((namespace, name.into_owned(), AttrOp::Exists, String::new(), None));
    }
    let op = match rest.as_bytes().first()? {
        b'=' => AttrOp::Eq,
        b'~' => AttrOp::Includes,
        b'|' => AttrOp::DashMatch,
        b'^' => AttrOp::StartsWith,
        b'$' => AttrOp::EndsWith,
        b'*' => AttrOp::Contains,
        _ => return None,
    };
    if !matches!(op, AttrOp::Eq) {
        rest = &rest[1..];
    }
    rest = rest.strip_prefix('=')?;
    rest = &rest[skip_trivia(rest)..];
    let (value, end) = if matches!(rest.as_bytes().first(), Some(b'\'' | b'"')) {
        super::syntax::string_token(rest)?
    } else {
        let (value, end, function) = super::syntax::name_token(rest)?;
        if function { return None; }
        (value, end)
    };
    rest = &rest[end..];
    rest = &rest[skip_trivia(rest)..];
    let case_sensitive = if rest.is_empty() {
        None
    } else {
        let flag = super::syntax::keyword_token(rest)?;
        if flag.eq_ignore_ascii_case("i") { Some(false) }
        else if flag.eq_ignore_ascii_case("s") { Some(true) }
        else { return None; }
    };
    Some((namespace, name.into_owned(), op, value.into_owned(), case_sensitive))
}

thread_local! {
    /// Layer names in DECLARATION order, for the sheet currently being parsed.
    ///
    /// Order comes from whichever appears first: a `@layer a, b;` statement or
    /// the first `@layer a { … }` block. CSS Cascade 5 §6.4.4.
    static LAYER_ORDER: std::cell::RefCell<Vec<String>> =
        std::cell::RefCell::new(Vec::new());
    static LAYER_DECLARATIONS: std::cell::RefCell<Vec<(String, MediaConditions)>> =
        std::cell::RefCell::new(Vec::new());
}

pub(crate) fn reset_declared_layers() {
    LAYER_ORDER.with(|l| l.borrow_mut().clear());
    LAYER_DECLARATIONS.with(|l| l.borrow_mut().clear());
}

fn next_anonymous_layer_name() -> String {
    LAYER_ORDER.with(|l| format!("__webcore_anonymous_layer_{}", l.borrow().len()))
}

pub(crate) fn qualify_layer_name(parent_layer: &str, name: &str) -> String {
    let name = name.trim();
    if parent_layer.is_empty() || name.is_empty() {
        name.to_string()
    } else {
        format!("{parent_layer}.{name}")
    }
}

fn declare_layer(name: &str, media: &MediaConditions) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    LAYER_DECLARATIONS.with(|l| l.borrow_mut().push((name.to_string(), media.clone())));
    LAYER_ORDER.with(|l| {
        let mut l = l.borrow_mut();
        if !l.iter().any(|n| n == name) {
            l.push(name.to_string());
        }
    });
}

/// The layer names declared so far, in order.
pub fn declared_layers() -> Vec<String> {
    LAYER_ORDER.with(|l| l.borrow().clone())
}

pub(crate) fn declared_layer_events() -> Vec<(String, MediaConditions)> {
    LAYER_DECLARATIONS.with(|l| l.borrow().clone())
}

#[cfg(test)]
mod conditional_selector_follow_up_tests {
    use super::*;

    #[test]
    fn conditional_selector_follow_up_namespace_subset() {
        for source in ["*|p", "*|*", "|p", "|*", "[*|href]", "*|p[|data-kind='yes' i]", ":is(*|p, [|title])"] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in ["svg|rect", "[svg|href]", "*|", "*| p", "[| title]"] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        let rules = parse_stylesheet("@namespace s url(http://www.w3.org/2000/svg); @supports selector(s|rect) { .bad { color:red } } @supports selector(*|p) { .good { color:green } }").unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].original_selector, ".bad");
        assert_eq!(rules[1].original_selector, ".good");
    }

    #[test]
    fn conditional_selector_follow_up_namespace_token_boundaries() {
        for source in [
            "*| /**/p", "[| /**/title]", "[* /**/|title]",
            "*|p|q", "*|.probe", "*|#probe", "[|*]", "[|title|other]",
            r"\2a|p", r"[\2a|title]",
        ] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in [
            "*/**/|/**/p", "*/**/|/**/", "[|/**/title]",
            r"*|\70 ", r"[|\74 itle]", r"[\7c title]", r"[|\7c title]",
        ] {
            // A missing local name is still invalid after comments are removed.
            let expected = source != "*/**/|/**/";
            assert_eq!(parse_selector(source).valid, expected, "{source}");
            assert_eq!(supports_condition_matches(&format!("selector({source})")), expected, "{source}");
        }
        // Whitespace before `|` is a descendant combinator: `*` then the no-namespace `|p`.
        let descendant = parse_selector("* /**/|p");
        assert!(descendant.valid);
        assert_eq!(descendant.specificity(), 1);
        assert!(supports_condition_matches("selector(* /**/|p)"));
    }

    #[test]
    fn conditional_selector_follow_up_namespace_forgiving_lists() {
        for unsupported in ["s|p", "[s|title]"] {
            let source = format!(":is(.probe, {unsupported})");
            let selector = parse_selector(&source);
            assert!(selector.valid, "{source}");
            assert!(matches!(selector.parts.as_slice(), [SelectorPart::Is(branches)] if branches.len() == 1));
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
            for function in ["not", "has"] {
                let source = format!(":{function}(.probe, {unsupported})");
                assert!(!parse_selector(&source).valid, "{source}");
                assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
            }
            assert!(parse_stylesheet(&format!(".probe, {unsupported} {{ color:red }}")).unwrap().is_empty());
        }
    }

    #[test]
    fn conditional_selector_follow_up_namespace_tokens_control_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .probe { color:red; background-color:white; }
            @supports selector(*/**/|/**/p[|/**/\74 itle]) {
                */**/|/**/p[|/**/\74 itle] { color:green; }
            }
            @supports selector(*| p) { .probe { color:blue; } }
            @supports selector([missing|title]) { .probe { color:blue; } }
            .probe:is(.probe, s|p) { background-color:yellow; }
            @supports selector(:is(.probe,s|p)) { .probe { color:blue; } }
            </style><p id=probe class=probe title=ok>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(node.style.background.background_color, Color::rgb(255, 255, 0));
        assert_eq!(frame.doc.query_selector_all(r"*/**/|/**/p[|/**/\74 itle]"), vec![id]);
    }

    #[test]
    fn recognized_part_and_column_selectors_preserve_rules_and_claim_support() {
        for source in ["col || td", "col||td", "x-card::part(button)", "::part(button label)"] {
            assert!(parse_selector(source).valid, "{source}");
            // `::part()` and the column combinator are implemented and supported.
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
            let rules = parse_stylesheet(&format!(".plain, {source} {{ color: red }}")).unwrap();
            assert_eq!(rules.len(), 2, "recognized syntax must not invalidate the selector list: {source}");
            if source.contains("::part") {
                assert_eq!(rules[1].pseudo_element, PseudoElement::Ignored);
            } else {
                assert!(rules[1].selectors[0].parts.iter().any(|part|
                    matches!(part, SelectorPart::Combinator(Combinator::Column))));
            }
        }
        for source in ["x-card::part()", "x-card::part(button,label)", "x-card::part(.button)", "x-card::part('button')"] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(parse_stylesheet(&format!(".plain, {source} {{ color: red }}")).unwrap().is_empty());
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("x-card::part(button){color:red}col || td{color:red}");
        sheet.rebuild_index();
        let mut root = WebCore::new("x-card");
        root.children.push(WebCore::new("td"));
        apply_cascade(&mut root, &sheet, None, 16.0);
        assert_ne!(root.style.text.color, Color::rgb(255, 0, 0));
        assert_ne!(root.children[0].style.text.color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn legacy_before_attribute_rules_parse_and_materialize_in_full_cascade() {
        for colons in [":", "::"] {
            for filler in [0, 1100] {
                let mut sheet = Stylesheet::default();
                for index in 0..filler {
                    sheet.parse_and_add_author(&format!(".unused-{index}{{color:red}}"));
                }
                sheet.parse_and_add_author(&format!(r#"
                    [class^="glyph-"]{colons}before, [class*=" glyph-"]{colons}before {{
                        font-family: glyphs; display:inline-block; width:1em;
                    }}
                    .glyph-test{colons}before {{content:"\e87a"}}
                "#));
                assert_eq!(sheet.rules.len(), filler + 3);
                sheet.rebuild_index();
                let content = sheet.rules[filler + 2].declarations.get("content")
                    .expect("generated content declaration retained");
                assert!(super::super::apply::content_value_is_valid(content),
                    "generated content must pass validation: {content:?}");
                let mut root = WebCore::new("span");
                root.node_id = 1;
                let mut icon = WebCore::new("i");
                icon.node_id = 2;
                icon.attributes.insert("class", "glyph-test");
                for rule in &sheet.rules[filler..] {
                    assert_eq!(rule.pseudo_element, PseudoElement::Before);
                    assert!(!rule.selectors[0].parts.iter().any(|part|
                        matches!(part, SelectorPart::PseudoElement(_))));
                }
                assert!(sheet.rules[filler].selectors[0].matches_box(&icon));
                root.children.push(icon);
                apply_cascade(&mut root, &sheet, None, 16.0);
                let icon = &root.children[0];
                let before = icon.style.before_style.as_ref().expect("matched pseudo style");
                assert_eq!(before.box_.display, Display::InlineBlock, "{colons} filler={filler}");
                assert_eq!(before.font.font_family, "glyphs");
                let generated = icon.children.iter().find(|child| child.tag == "::before")
                    .expect("atomic inline pseudo must materialize");
                assert_eq!(generated.text, "\u{e87a}");
                assert_eq!(generated.style.box_.width, CssLength::Em(1.0));
            }
        }
    }

    #[test]
    fn conditional_selector_follow_up_function_arguments() {
        for source in [
            r#":is([title=")"], [title="("])"#,
            r#":not([title="a\")b"])"#,
            r#":lang("en-*")"#,
            r":DIR(\72 tl)",
            ":dir(/* ) */rtl)",
            ":host(:is(.a, .b))", ":host-context(.a)", "slot::slotted(:is(.a,.b))",
            "p:has(> *|span)", "p:has(+ .a)", "p:has(~ .a)",
            "p:nth-child(2n + 1 of *|p, [|title])", "p:before", "p::before:hover",
            r#"p:is([title="::before"], .a)"#, r#"slot::slotted([title=")"] )"#,
            r"p::\62 efore", "p:first-line",
            " /* lead */ p /**/ > /**/ span /**/ ",
        ] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in [
            ":hover(foo)", ":checked()", ":dir()", ":dir(ltr rtl)", ":dir('rtl')",
            ":state(active)", ":nth-col(2n)", ":current(.a)", ":local-link(0)",
            ":host(.a,.b)", ":host(.a > .b)", ":host-context()", ":host-context(.a,.b)",
            "slot::slotted(.a > .b)", "slot::slotted(.a,.b)", "slot::slotted(::before)",
            ":is", ":where", ":not", ":has", ":dir", ":host-context",
            ":not()", ":not(::before)", ":has(:before)", ":is(.a", ":lang('en)",
            "> p", "p >", "p > + span", ":not(> p)", ":nth-child(2 of > p)",
            "p::before > span", "p::before.extra",
        ] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        // Syntax recognition is retained for valid but unimplemented features.
        assert!(supports_condition_matches("selector(:defined)"));
        for source in [":heading", ":-vendor-probe"] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_forgiving_vs_strict() {
        for branch in ["svg|rect", "[unknown|href]", ":hover(foo)", ":state(active)", "::before", "> p"] {
            for function in ["is", "where"] {
                let source = format!(":{function}(.good, {branch})");
                let selector = parse_selector(&source);
                assert!(selector.valid, "{source}");
                let list = match &selector.parts[0] {
                    SelectorPart::Is(list) | SelectorPart::Where(list) => list,
                    _ => panic!("expected forgiving list"),
                };
                assert_eq!(list.len(), 1, "{source}");
                assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
                assert!(!parse_selector(&format!(":not(.good, {branch})")).valid);
            }
        }
        assert!(parse_selector(":is(::before)").valid);
        assert!(!supports_condition_matches("selector(:is(::before))"));
        assert!(!supports_condition_matches("selector(:host(:is(.good, :unknown)))"));
        assert!(!supports_condition_matches("selector(slot::slotted(:is(.good, :unknown)))"));
    }

    #[test]
    fn conditional_selector_follow_up_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .sample { color: red; background-color: white; }
            @supports selector(*|p[|title]) {
                *|p[|title]:DIR(\72 tl):is([title=")"], [title="("]) { color: green; }
            }
            .sample:where(.sample, :hover(foo)) { background-color: yellow; }
            @supports selector(:where(.sample, :hover(foo))) { .sample { color: blue; } }
            @supports selector(col || td) { .sample { color: blue; } }
            @namespace s url(http://www.w3.org/2000/svg);
            @supports selector(s|p) { .sample { color: blue; } }
            .sample:not(.missing,#missing) { border-top-color: green; }
            #sample.sample { border-top-color: red; }
            </style><p id=sample class=sample title=")" dir=rtl>Sample</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("sample").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(node.style.background.background_color, Color::rgb(255, 255, 0));
        assert_eq!(node.style.border.border_top_color, Color::rgb(255, 0, 0));
        assert_eq!(frame.doc.query_selector_all(r#"*|p[|title]:dir(\72 tl):is([title=")"] )"#), vec![id]);
    }

    #[test]
    fn conditional_selector_follow_up_unknown_direction_is_valid_and_never_matches() {
        for source in [":dir(sideways)", r":DIR(\73 ideways)", ":dir(/* unknown */future)"] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
            for direction in ["ltr", "rtl", "auto"] {
                let mut node = WebCore::new("p");
                node.attributes.insert("dir", direction);
                assert!(!selector.matches_box(&node), "{source} must never match {direction}");
            }
        }
        for source in [":is(.probe,:dir(sideways))", ":where(:dir(sideways))", ":not(:dir(sideways))"] {
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_unknown_direction_query_controls_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .probe { color: red; }
            @supports selector(:dir(sideways)) { .probe { color: green; } }
            .probe:dir(sideways) { color: blue; }
            @supports selector(:state(active)) { .probe { color: blue; } }
            </style><p id=probe class=probe dir=rtl>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.find_webcore(id).unwrap().style.text.color, Color::rgb(0, 128, 0));
        assert!(frame.doc.query_selector_all(":dir(sideways)").is_empty());
        assert_eq!(frame.doc.query_selector_all(".probe:not(:dir(sideways))"), vec![id]);
    }

    #[test]
    fn conditional_selector_follow_up_host_argument_specificity_controls_cascade() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            :host-context(#host) { background-color: green; }
            :host(.active) { color: green; background-color: red; }
            :host { color: red; }
        "#);
        let mut host = WebCore::new("x-panel");
        host.attributes.insert("id", "host");
        host.attributes.insert("class", "active");
        super::super::ua_sheet::apply_host_rules(&mut host, &sheet, &Stylesheet::default(),
            &crate::types::var_map::VarMap::new(), &[], 0, 1, 400.0, 300.0, &|_| false);
        assert_eq!(host.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(host.style.background.background_color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn conditional_selector_follow_up_slotted_origin_specificity_controls_cascade() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            #primary::slotted(.active) { color: green; }
            ::slotted(#assigned) { color: red; }
        "#);
        assert_eq!(sheet.rules[0].specificity, AUTHOR_ORIGIN_BOOST + 111);
        assert_eq!(sheet.rules[1].specificity, AUTHOR_ORIGIN_BOOST + 101);
        sheet.rebuild_index();
        let mut slot = WebCore::new("slot");
        slot.attributes.insert("id", "primary");
        let mut assigned = WebCore::new("span");
        assigned.attributes.insert("id", "assigned");
        assigned.attributes.insert("class", "active");
        assigned.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
        super::super::cascade::apply_slotted_rules_to_projected(&mut assigned, Some(&slot), &[],
            &sheet, None, 400.0, 300.0, &mut Vec::new());
        assert_eq!(assigned.style.text.color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn conditional_selector_follow_up_escaped_type_branch_controls_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            @supports selector(:is(\2a, *)) { :is(\2a, *)#probe { color: green; } }
            #probe { color: red; }
            </style><p id=probe>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.find_webcore(id).unwrap().style.text.color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn webkit_any_link_alias_compiles_to_canonical_parts_in_nested_selectors() {
        for source in [":-webkit-any-link", ":-WEBKIT-ANY-LINK", r":-webkit-any-\6c ink",
            ":not(:-webkit-any-link)", ":is(:-webkit-any-link,:visited,:hover,:active)",
            ":where(:-webkit-any-link)", "main:has(>a:-webkit-any-link)",
            "a:nth-child(2 of :-webkit-any-link)"] {
            let canonical_source = source.replace("-WEBKIT-ANY-LINK", "any-link")
                .replace(r"-webkit-any-\6c ink", "any-link").replace("-webkit-any-link", "any-link");
            let alias = parse_selector(source);
            let canonical = parse_selector(&canonical_source);
            assert!(alias.valid && canonical.valid, "{source}");
            assert_eq!(alias.parts, canonical.parts, "{source}");
            assert_eq!(alias.base_parts, canonical.base_parts, "{source}");
            assert_eq!(alias.specificity(), canonical.specificity(), "{source}");
            assert!(parse_selector_for_support(source).valid, "{source}");
        }
        assert!(!parse_selector("::-webkit-any-link").valid);
        assert!(!parse_selector(":-webkit-any-link(a)").valid);
    }

    #[test]
    fn webkit_any_link_alias_matches_links_negation_and_nonlinks() {
        for (tag, href, link) in [("a", Some("/next"), true), ("a", Some(""), true),
            ("area", Some("#fragment"), true), ("a", None, false),
            ("area", None, false), ("span", Some("/next"), false), ("span", None, false)] {
            let mut node = WebCore::new(tag);
            node.node_id = 1;
            if let Some(href) = href { node.attributes.insert("href", href); }
            for (source, expected) in [(":-webkit-any-link", link),
                (":not(:-webkit-any-link)", !link),
                (":is(:-webkit-any-link,:visited,:hover,:active)", link),
                (":not(:is(:-webkit-any-link,:visited,:hover,:active))", !link)] {
                let selector = parse_selector(source);
                assert!(selector.valid);
                assert_eq!(selector.matches_box(&node), expected, "tag={tag} href={href:?} selector={source}");
            }
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("a:-webkit-any-link{color:red}a:hover::-webkit-scrollbar-thumb{color:blue}a::-webkit-scrollbar-track:hover{color:blue}a:-webkit-any-link,a:hover::-webkit-scrollbar-thumb{color:purple}");
        assert_eq!(sheet.rules.len(), 1, "invalid scrollbar selectors still discard their entire rule lists");
        assert_eq!(sheet.rules[0].selectors[0].parts, parse_selector("a:any-link").parts);
    }
}
