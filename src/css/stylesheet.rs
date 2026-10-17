//! The `Stylesheet` type and its rule index.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use super::rule::SharedCssPreparation;

#[derive(Clone, Debug)]
struct PreparedIndexIdentity {
    by_id: std::sync::Weak<HashMap<String, Vec<usize>>>,
    by_class: std::sync::Weak<HashMap<String, Vec<usize>>>,
    by_tag: std::sync::Weak<HashMap<String, Vec<usize>>>,
    universal: std::sync::Weak<Vec<usize>>,
    flags: std::sync::Weak<Vec<u8>>,
    native: std::sync::Weak<[Vec<usize>; 4]>,
    aggregate: [bool; 4],
}

const MAX_ROOT_VARIABLE_RULES: usize = 1024;
const MAX_ROOT_VARIABLE_DECLARATIONS: usize = 8192;
const MAX_ROOT_VARIABLE_BYTES: usize = 256 * 1024;

// These values are resolved during the cascade, rather than against a live
// viewport during layout/paint. Custom properties can feed any such value.
pub(super) fn viewport_computed_property(name: &str) -> bool {
    use properties::PropertyId::*;
    let id = properties::resolve(name);
    name.starts_with("--") || super::fill_stroke::is_property(id)
        || matches!(id,
        Font | FontSize | Order | ZIndex | Opacity | TabSize | TextUnderlineOffset
        | StrokeWidth | StrokeDasharray | StrokeDashoffset | Filter | BoxShadow | TextShadow
        | BorderSpacing)
}

pub(super) fn viewport_value_axes(value: &str) -> u8 {
    // Avoid token collection for the overwhelmingly common viewport-free value.
    if !value.bytes().any(|byte| byte.eq_ignore_ascii_case(&b'v')
        || byte.eq_ignore_ascii_case(&b'c') || byte == b'\\') { return 0; }
    syntax::numeric_components(value).iter().fold(0, |axes, token| {
        let unit = token.unit.as_ref();
        let width = ["vw", "svw", "lvw", "dvw", "cqw"].iter()
            .any(|candidate| unit.eq_ignore_ascii_case(candidate));
        let height = ["vh", "svh", "lvh", "dvh", "cqh"].iter()
            .any(|candidate| unit.eq_ignore_ascii_case(candidate));
        let both = ["vmin", "vmax", "svmin", "svmax", "lvmin", "lvmax", "dvmin", "dvmax",
            "vi", "vb", "svi", "svb", "lvi", "lvb", "dvi", "dvb",
            "cqi", "cqb", "cqmin", "cqmax"].iter()
            .any(|candidate| unit.eq_ignore_ascii_case(candidate));
        let logical = ["vi", "vb", "svi", "svb", "lvi", "lvb", "dvi", "dvb"].iter()
            .any(|candidate| unit.eq_ignore_ascii_case(candidate));
        axes | u8::from(width || both) | (u8::from(height || both) << 1) | (u8::from(logical) << 2)
    })
}

pub(super) fn viewport_declaration_axes<'a>(
    declarations: impl Iterator<Item = (&'a String, &'a String)>,
) -> u8 {
    declarations.fold(0, |axes, (name, value)| {
        let value_axes = viewport_value_axes(value);
        axes | if viewport_computed_property(name.strip_prefix("hover-").unwrap_or(name)) {
            value_axes
        } else { value_axes & 4 }
    })
}

pub(super) fn viewport_length_axes(value: &CssLength) -> u8 {
    match value {
        CssLength::Vw(_) | CssLength::Cqw(_) => 1,
        CssLength::Vh(_) | CssLength::Cqh(_) => 2,
        CssLength::LogicalViewport(_, _) => 7,
        CssLength::Vmin(_) | CssLength::Vmax(_) | CssLength::Cqi(_)
        | CssLength::Cqb(_) | CssLength::Cqmin(_) | CssLength::Cqmax(_) => 3,
        CssLength::Calc(terms) => u8::from(terms[4] != 0.0 || terms[4].is_sign_negative())
            | (u8::from(terms[5] != 0.0 || terms[5].is_sign_negative()) << 1),
        CssLength::CalcExpr(node) => viewport_calculation_axes(node),
        CssLength::Min(values) | CssLength::Max(values) => values.iter()
            .fold(0, |axes, value| axes | viewport_length_axes(value)),
        CssLength::Clamp(values) => values.iter()
            .fold(0, |axes, value| axes | viewport_length_axes(value)),
        _ => 0,
    }
}

pub(super) fn viewport_calculation_axes(node: &CalcNode) -> u8 {
    match node {
        CalcNode::Value(value) => viewport_length_axes(value),
        CalcNode::Scalar(_, _) => 0,
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => viewport_calculation_axes(a) | viewport_calculation_axes(b),
        CalcNode::Mul(value, _) | CalcNode::Div(value, _) => viewport_calculation_axes(value),
        CalcNode::Function(_, values) => values.iter()
            .fold(0, |axes, value| axes | viewport_calculation_axes(value)),
    }
}

fn viewport_compiled_axes(id: properties::PropertyId, value: &CssValue) -> u8 {
    let axes = match value {
        CssValue::Length(value) => viewport_length_axes(value),
        CssValue::IntegerCalculation(node) => viewport_calculation_axes(node),
        CssValue::OpacityCalculation(node, _) => viewport_calculation_axes(node),
        CssValue::LengthList(values) => values.iter()
            .fold(0, |axes, value| axes | viewport_length_axes(value)),
        CssValue::LengthPair(values) => values.iter()
            .fold(0, |axes, value| axes | viewport_length_axes(value)),
        CssValue::Raw(value) => viewport_value_axes(value),
        CssValue::PreparedPaint(value) => value.viewport_axes(),
        CssValue::PreparedGridTemplate(value) => viewport_value_axes(value.source()),
        CssValue::TextDecoration(value) => viewport_length_axes(&value.thickness),
        // Programmatic typed-only shadow declarations expose no raw source or
        // public component accessor. Conservatively retain both axes.
        CssValue::Shadows(_) => 3,
        _ => 0,
    };
    if viewport_computed_property(property_defs::get(id).name) { axes } else { axes & 4 }
}

#[cfg(test)]
#[test]
fn table_spacing_owner_viewport_dependencies_survive_preparation() {
    use properties::PropertyId;
    for (source, expected) in [("2vw 3vh", 3), ("2vi 3vb", 7), ("2px", 0)] {
        let value = super::rule::pre_parse_value(PropertyId::BorderSpacing, source);
        assert!(matches!(&value, CssValue::LengthPair(_)));
        assert_eq!(viewport_compiled_axes(PropertyId::BorderSpacing, &value), expected);
        let declaration = ("border-spacing".to_owned(), source.to_owned());
        assert_eq!(viewport_declaration_axes(std::iter::once((&declaration.0, &declaration.1))), expected);
    }
}

#[cfg(test)]
#[test]
fn css_grid_template_viewport_dependencies_survive_preparation() {
    use properties::PropertyId;
    for (id, source, expected) in [
        (PropertyId::GridTemplate, r#""a" 2vi / 1fr"#, 4),
        (PropertyId::GridTemplate, r#""a" 2vh / 1fr"#, 0),
        (PropertyId::GridTemplateAreas, r#""vi vh""#, 0),
    ] {
        let value = super::rule::pre_parse_value(id, source);
        assert!(matches!(&value, CssValue::PreparedGridTemplate(_)));
        assert_eq!(viewport_compiled_axes(id, &value), expected, "{source}");
        assert_eq!(viewport_compiled_axes(id, &value),
            viewport_compiled_axes(id, &CssValue::Raw(source.into())), "{source}");
    }
}

#[cfg(test)]
#[test]
fn css_fill_stroke_viewport_dependencies_survive_typed_only_payloads() {
    use properties::PropertyId;
    for (id, source, expected) in [
        (PropertyId::StrokeWidth, "2vw", 1),
        (PropertyId::FillPosition, "1vh 20%", 2),
        (PropertyId::FillSize, "1vi 2vb", 7),
        (PropertyId::StrokeDasharray, "1vmin 2vmax", 3),
        (PropertyId::FillOpacity, "calc(1vi / 100px)", 7),
        (PropertyId::StrokeWidth, "2px", 0),
    ] {
        let prepared = super::fill_stroke::prepare(id, source).unwrap();
        let payload = CssValue::PreparedPaint(prepared.clone());
        assert_eq!(viewport_compiled_axes(id, &payload), expected, "{id:?}: {source}");
        let name = property_defs::get(id).name;
        let declaration = (name.to_owned(), source.to_owned());
        assert_eq!(viewport_declaration_axes(std::iter::once((&declaration.0, &declaration.1))), expected, "{name}");
        let mut style = crate::types::ComputedStyle::default();
        super::fill_stroke::apply_prepared(&mut style, &prepared);
        assert_eq!(style.rare().viewport_style_axes & 7, expected, "{name}");
    }
}

#[derive(Debug)]
struct RootVariableRule {
    index: usize,
    specificity: u32,
    layer_rank: u32,
    normal: Declarations,
    important: Declarations,
}

#[derive(Debug)]
struct RootVariablePreparation {
    rules: Vec<RootVariableRule>,
    output: HashMap<String, String>,
}

impl RootVariablePreparation {
    fn matches(&self, rules: &[CssRule], matched: &[(u32, usize, Option<u32>)],
        output: &HashMap<String, String>) -> bool {
        self.rules.len() == matched.len()
            && self.rules.iter().zip(matched).all(|(previous, &(specificity, index, _))| {
                let rule = &rules[index];
                previous.index == index && previous.specificity == specificity
                    && previous.layer_rank == rule.layer_rank
                    && previous.normal.shares_source(&rule.declarations)
                    && previous.important.shares_source(&rule.important_declarations)
            })
            && &self.output == output
    }

    fn capture_rules(rules: &[CssRule], matched: &[(u32, usize, Option<u32>)])
        -> Option<(Vec<RootVariableRule>, usize)> {
        if matched.len() > MAX_ROOT_VARIABLE_RULES { return None; }
        let mut bytes = matched.len() * std::mem::size_of::<RootVariableRule>();
        let mut entries = 0usize;
        for &(_, index, _) in matched {
            let rule = &rules[index];
            for declarations in [&rule.declarations, &rule.important_declarations] {
                entries = entries.saturating_add(declarations.len());
                bytes = bytes.saturating_add(declarations.len()
                    * std::mem::size_of::<(String, String)>());
                if entries > MAX_ROOT_VARIABLE_DECLARATIONS || bytes > MAX_ROOT_VARIABLE_BYTES {
                    return None;
                }
                for (name, value) in declarations {
                    bytes = bytes.saturating_add(name.capacity()).saturating_add(value.capacity());
                    if bytes > MAX_ROOT_VARIABLE_BYTES { return None; }
                }
            }
        }
        Some((matched.iter().map(|&(specificity, index, _)| {
            let rule = &rules[index];
            RootVariableRule { index, specificity, layer_rank: rule.layer_rank,
                normal: rule.declarations.clone(), important: rule.important_declarations.clone() }
        }).collect(), bytes))
    }
}

thread_local! {
    static CANDIDATE_SEEN: RefCell<(Vec<u32>, u32)> = const { RefCell::new((Vec::new(), 0)) };
    static HOVER_SUBSET: RefCell<Vec<(Vec<usize>, Arc<Stylesheet>)>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    static SIBLING_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static INDEX_SOURCE_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ROOT_VARIABLE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Actual sort calls and canonical resolver calls.
    static ROOT_VARIABLE_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static ROOT_VARIABLE_ELIGIBILITY_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn is_root_variable_selector(selector: &str) -> bool {
    let selector = selector.trim();
    selector == "*"
        || selector.eq_ignore_ascii_case(":root")
        || selector.eq_ignore_ascii_case("html")
}

fn effective_layer_ranks(order: &[String]) -> HashMap<String, u32> {
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen = HashSet::new();
    for name in order {
        let mut parent = String::new();
        for segment in name.split('.') {
            if segment.is_empty() {
                continue;
            }
            let qualified = if parent.is_empty() {
                segment.to_string()
            } else {
                format!("{parent}.{segment}")
            };
            if seen.insert(qualified.clone()) {
                children
                    .entry(parent.clone())
                    .or_default()
                    .push(qualified.clone());
            }
            parent = qualified;
        }
    }

    // Postorder places each parent's own declarations after all its sublayers.
    let mut ranks = HashMap::with_capacity(seen.len());
    let mut stack = Vec::new();
    if let Some(roots) = children.get("") {
        stack.extend(roots.iter().rev().map(|name| (name.clone(), false)));
    }
    while let Some((name, visited)) = stack.pop() {
        if visited {
            ranks.insert(name, ranks.len() as u32);
        } else {
            stack.push((name.clone(), true));
            if let Some(nested) = children.get(&name) {
                stack.extend(nested.iter().rev().map(|child| (child.clone(), false)));
            }
        }
    }
    ranks
}

// ─── Stylesheet ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<CssRule>,
    pub variables: HashMap<String, String>, // CSS custom properties from :root
    root_variable_preparation: Option<Arc<RootVariablePreparation>>,
    pub font_faces: Vec<FontFaceDecl>,
    /// Parsed `@page` rules. Screen layout ignores them; print/pagination can
    /// consume the preserved descriptors without reparsing raw CSS.
    pub page_rules: Vec<PageRule>,
    /// Parsed `@counter-style` rules, preserved for custom list marker support.
    pub counter_styles: Vec<CounterStyleRule>,
    pub property_registrations: Vec<super::PropertyRegistration>,
    pub(crate) registered_properties: Arc<HashMap<String, super::PropertyRegistration>>,
    pub(crate) counter_style_viewport: (f32, f32),
    /// Parsed `@keyframes` blocks, keyed by animation name.
    pub keyframes: HashMap<String, Arc<Vec<KeyframeStop>>>,
    pub(crate) keyframe_rules: Vec<super::keyframes::KeyframeRule>,
    keyframe_selection_dirty: bool,
    keyframe_conditions: Vec<bool>,
    keyframe_layer_conditions: Vec<bool>,
    keyframe_layer_names: Vec<String>,
    /// Selector index: rule indices bucketed by the key selector's id/class/tag.
    /// Built lazily before cascade; avoids O(rules) scan per element.
    idx_by_id: SharedCssPreparation<HashMap<String, Vec<usize>>>,
    idx_by_class: SharedCssPreparation<HashMap<String, Vec<usize>>>,
    idx_by_tag: SharedCssPreparation<HashMap<String, Vec<usize>>>,
    idx_universal: SharedCssPreparation<Vec<usize>>, // rules with * or no specific key selector
    idx_rule_flags: SharedCssPreparation<Vec<u8>>,   // length is the indexed prefix; cleared when indices shift
    indexed_source_rules: SharedCssPreparation<Vec<CssRule>>,
    prepared_index_identity: Option<PreparedIndexIdentity>,
    idx_dirty: bool,
    /// `@layer` names in declaration order. See `layer_rank`.
    pub layer_order: Vec<String>,
    /// Every declaration, including duplicates: the first matching one fixes
    /// order at the current viewport.
    pub(crate) layer_declarations: Vec<(String, MediaConditions)>,
    layer_viewport: (f32, f32),
    /// Evaluation environment belongs to this sheet instance, never parsed caches.
    media_device_pixel_ratio: Option<f32>,
    indexed_layer_order: Vec<String>,
    /// When true, the cascade stores matched CSS rules on each WebCore
    /// for inspector display. Off by default to avoid memory overhead.
    pub inspect_mode: bool,
    /// True if any selector can tell two same-`(tag, class)` siblings apart —
    /// a sibling combinator (`+`, `~`) or a positional pseudo-class
    /// (`:nth-child`, `:first-child`, …).
    ///
    /// ⛔ This is the CORRECTNESS BOUNDARY for style sharing. The share key is
    /// `(tag, class)`, which says nothing about WHERE among its siblings an
    /// element sits — so with `i + i { color: red }` the second `<i>` was
    /// handed the first one's style and the rule was silently dropped. Sharing
    /// is off for a sheet that can make the distinction.
    pub has_sibling_sensitive_rules: bool,
    /// Ancestor `:has()` selectors need the ancestor's subtree, not only its
    /// compact tag/attribute snapshot, during rule matching.
    pub has_ancestor_has_rules: bool,
    /// True if any rule has :hover on a non-subject selector part (descendant hover rules).
    /// When true, descendants of hover-changed nodes must also be re-cascaded.
    pub has_hover_descendant_rules: bool,
    /// Any selector may depend on a control's live value or user-input state.
    /// Updated by `rebuild_index`; includes nested and relational selectors.
    pub has_value_state_rules: bool,
    /// Rule indices potentially affected by native control state changes.
    /// Append-only indexing follows the existing selector index lifetime.
    pub(crate) native_state_rules: SharedCssPreparation<[Vec<usize>; 4]>,
    /// Tracks source-only sheet updates without retaining another copy of CSS text.
    pub(crate) source_count: usize,
}

#[cfg(test)]
mod media_outcome_tests {
    use super::*;

    #[test]
    fn source_merge_index_preparation_installs_registered_initial_programs() {
        let mut author = Stylesheet::default();
        author.parse_and_add("@property --size{syntax:'<length>';inherits:false;initial-value:1vw}#value{order:calc(var(--size) / 1px)}");
        let mut combined = Stylesheet::default();
        combined.push_author_rules(author.rules);
        combined.property_registrations.extend(author.property_registrations);
        assert!(combined.registered_properties.is_empty());
        combined.rebuild_index();
        let registration = &combined.registered_properties["--size"];
        assert_eq!(registration.computed_initial(super::super::registered_properties::RegisteredValueContext {
            width:1200.0, height:600.0, ..Default::default()
        }).as_deref(), Some("12px"));
        let retained = combined.registered_properties.clone();
        combined.rebuild_index();
        assert!(Arc::ptr_eq(&retained, &combined.registered_properties));
    }

    #[test]
    fn ordinary_conditions_compare_truth_not_viewport_identity() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".always{color:black}@media(min-width:700px){.wide{color:red}}@media(min-height:500px){.tall{color:blue}}");
        assert!(!sheet.media_outcomes_changed((800.0, 600.0), (800.0, 600.0)));
        assert!(!sheet.media_outcomes_changed((800.0, 600.0), (900.0, 700.0)));
        assert!(sheet.media_outcomes_changed((800.0, 600.0), (600.0, 600.0)));
        assert!(sheet.media_outcomes_changed((800.0, 600.0), (800.0, 400.0)));
        assert!(sheet.media_outcomes_changed((600.0, 400.0), (800.0, 600.0)));
    }

    #[test]
    fn conditional_global_at_rules_are_visible_without_ordinary_media_rules() {
        for source in [
            "@counter-style marker{system:cyclic;symbols:'a'}",
            "@property --step{syntax:'<length>';inherits:false;initial-value:1px}",
            "@layer late,early;",
            "@keyframes pulse{to{opacity:.5}}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("@media(min-width:700px){{{source}}}"));
            assert!(sheet.rules.iter().all(|rule| rule.media_condition.is_empty()), "{source}");
            assert!(sheet.media_outcomes_changed((600.0, 500.0), (800.0, 500.0)), "{source}");
            assert!(sheet.media_outcomes_changed((800.0, 500.0), (600.0, 500.0)), "{source}");
            assert!(!sheet.media_outcomes_changed((800.0, 500.0), (900.0, 600.0)), "{source}");
            assert!(!sheet.media_outcomes_changed((500.0, 400.0), (600.0, 500.0)), "{source}");
        }
    }

    #[test]
    fn empty_and_unconditional_sources_are_noops_without_mutating_selection() {
        let mut sheet = Stylesheet::default();
        assert!(!sheet.media_outcomes_changed((600.0, 400.0), (800.0, 600.0)));
        sheet.parse_and_add_author(".a{color:red}@counter-style marker{system:cyclic;symbols:'a'}@property --step{syntax:'<length>';inherits:false;initial-value:1px}@layer base,theme;@keyframes pulse{to{opacity:.5}}");
        sheet.set_media_environment(600.0, 400.0, 2.0);
        let registrations = sheet.registered_properties.clone();
        let frames = sheet.keyframes["pulse"].clone();
        let environment = sheet.layer_viewport;
        assert!(!sheet.media_outcomes_changed((600.0, 400.0), (800.0, 600.0)));
        assert!(Arc::ptr_eq(&registrations, &sheet.registered_properties));
        assert!(Arc::ptr_eq(&frames, &sheet.keyframes["pulse"]));
        assert_eq!(sheet.layer_viewport, environment);
    }

    #[test]
    fn linked_and_nested_media_conditions_keep_the_full_conjunction() {
        let mut sheet = Stylesheet::default();
        let condition = MediaConditions::default().with_query("(min-height:500px)");
        sheet.parse_and_add_with_base_media_conditions(
            "@media(min-width:700px){@layer wide;@keyframes pulse{to{opacity:.5}}}",
            "https://example.test/style.css", &condition);
        assert!(!sheet.media_outcomes_changed((600.0, 400.0), (800.0, 400.0)));
        assert!(sheet.media_outcomes_changed((800.0, 400.0), (800.0, 600.0)));
        assert!(!sheet.media_outcomes_changed((800.0, 600.0), (900.0, 700.0)));
    }
}

#[cfg(test)]
mod cascade_source_snapshot_tests {
    use super::*;

    #[test]
    fn source_snapshot_avoids_discarded_compilation_and_index_copies() {
        let mut sheet = Stylesheet::default();
        let css: String = (0..1024).map(|index| format!(
            ".rule-{index}{{color:red;width:12px;height:14px;opacity:.5;padding-left:3px;\
                margin-left:2px;border-top-width:1px;display:block;width:17px!important;height:18px!important}}"
        )).collect();
        sheet.parse_and_add_author(&css);
        sheet.rebuild_index();
        let compiled: usize = sheet.rules.iter().map(|rule|
            rule.compiled_decls.len() + rule.compiled_important.len()).sum();
        assert_eq!(compiled, 10 * 1024);
        assert_eq!(sheet.idx_by_class.len(), 1024);
        let source = sheet.clone_for_cascade_source();
        let fragment = source.clone();
        for lean in [&source, &fragment] {
            assert!(lean.rules.iter().all(|rule|
                rule.compiled_decls.is_empty() && rule.compiled_important.is_empty()));
            assert!(lean.idx_by_id.is_empty() && lean.idx_by_class.is_empty()
                && lean.idx_by_tag.is_empty() && lean.idx_universal.is_empty()
                && lean.idx_rule_flags.is_empty());
            assert_eq!(lean.rules.len(), sheet.rules.len());
            for (rule, original) in lean.rules.iter().zip(&sheet.rules) {
                assert_eq!(rule.selectors, original.selectors);
                assert!(rule.declarations.shares_source(&original.declarations));
                assert!(rule.important_declarations.shares_source(&original.important_declarations));
            }
        }
        // Both old clones copied every typed entry and class bucket only to
        // discard them. The new copies retain zero of either derived structure.
        assert_eq!(2 * compiled, 20_480);
        let mut rebuilt = fragment;
        rebuilt.rebuild_index();
        assert_eq!(rebuilt.idx_by_class, sheet.idx_by_class);
        assert_eq!(rebuilt.idx_rule_flags, sheet.idx_rule_flags);
        for (rule, original) in rebuilt.rules.iter().zip(&sheet.rules) {
            assert_eq!(format!("{:?}", rule.compiled_decls), format!("{:?}", original.compiled_decls));
            assert_eq!(format!("{:?}", rule.compiled_important), format!("{:?}", original.compiled_important));
        }
    }
}

#[cfg(test)]
mod cascade_prepared_reuse_tests {
    use super::*;

    fn fixture() -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@layer base,theme;@layer base{.a{color:red;width:12px;height:14px!important}}@layer theme{.b:hover::before{content:'B';color:blue}}.host:has(.child) input:checked{opacity:.5}");
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        assert!(sheet.cascade_preparation_is_current());
        sheet
    }

    #[test]
    fn prepared_worker_clones_share_payloads_and_compile_zero_rules() {
        let mut sheet = Stylesheet::default();
        let css: String = (0..1024).map(|i| format!(
            ".r-{i}{{color:red;width:12px;height:14px;opacity:.5;width:17px!important}}"
        )).collect();
        sheet.parse_and_add_author(&css);
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
        let captured = sheet.clone_for_cascade_worker();
        let mut worker = captured.clone();
        worker.set_media_environment(640.0, 480.0, 1.0);
        worker.resolve_variables_for_viewport(640.0, 480.0);
        worker.rebuild_index();
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
        assert!(worker.cascade_preparation_is_current());
        assert!(sheet.idx_by_class.shares_preparation(&worker.idx_by_class));
        assert!(sheet.idx_rule_flags.shares_preparation(&worker.idx_rule_flags));
        assert!(sheet.native_state_rules.shares_preparation(&worker.native_state_rules));
        let mut entries = 0;
        for (original, reused) in sheet.rules.iter().zip(&worker.rules) {
            assert!(original.compiled_decls.shares_preparation(&reused.compiled_decls));
            assert!(original.compiled_important.shares_preparation(&reused.compiled_important));
            entries += original.compiled_decls.len() + original.compiled_important.len();
        }
        assert_eq!(entries, 5120);
        let mut forced = sheet.clone_for_cascade_source();
        forced.rebuild_index();
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 1024);
        assert_eq!(worker.idx_by_class, forced.idx_by_class);
        assert_eq!(worker.idx_rule_flags, forced.idx_rule_flags);
    }

    #[test]
    fn exact_source_context_and_payload_mutations_reject_reuse() {
        let original = fixture();
        let mutations: [(&str, fn(&mut Stylesheet)); 12] = [
            ("declaration value", |s| { s.rules[0].declarations.insert("color".into(), "green".into()); }),
            ("declaration order", |s| { s.rules[0].declarations.insert("color".into(), "red".into()); }),
            ("important value", |s| { s.rules[0].important_declarations.insert("height".into(), "18px".into()); }),
            ("selector AST", |s| {
                let mut other = Stylesheet::default(); other.parse_and_add_author(".different > .a{color:red}");
                s.rules[0].selectors = other.rules[0].selectors.clone();
            }),
            ("scope", |s| {
                let mut other = Stylesheet::default(); other.parse_and_add_author("@scope (.owner) to (.stop){.a{color:red}}");
                s.rules[0].scopes = other.rules[0].scopes.clone();
            }),
            ("container", |s| { s.rules[0].container_condition = "(min-width:100px)".into(); }),
            ("rule order", |s| { s.rules.swap(0, 1); }),
            ("compiled value", |s| { s.rules[0].compiled_decls[0].1 = CssValue::Raw("green".into()); }),
            ("compiled important", |s| { s.rules[0].compiled_important.clear(); }),
            ("class index", |s| { s.idx_by_class.clear(); }),
            ("native index", |s| { s.native_state_rules[0].clear(); }),
            ("aggregate flags", |s| { s.has_sibling_sensitive_rules = !s.has_sibling_sensitive_rules; }),
        ];
        for (name, mutate) in mutations {
            let mut changed = original.clone();
            mutate(&mut changed);
            assert!(!changed.cascade_preparation_is_current(), "{name}");
            let mut rebuilt = changed.clone_for_cascade_worker();
            assert!(!rebuilt.cascade_preparation_is_current(), "{name}");
            assert!(rebuilt.rules.iter().all(|rule| rule.compiled_decls.is_empty()
                && rule.compiled_important.is_empty()), "{name}");
            rebuilt.rebuild_index();
            assert!(rebuilt.cascade_preparation_is_current(), "{name}");
            let mut oracle = changed.clone_for_cascade_source();
            oracle.rebuild_index();
            assert_eq!(rebuilt.idx_by_class, oracle.idx_by_class, "{name}");
            assert_eq!(rebuilt.idx_rule_flags, oracle.idx_rule_flags, "{name}");
            for (rule, expected) in rebuilt.rules.iter().zip(&oracle.rules) {
                assert_eq!(format!("{:?}", rule.compiled_decls), format!("{:?}", expected.compiled_decls), "{name}");
                assert_eq!(format!("{:?}", rule.compiled_important), format!("{:?}", expected.compiled_important), "{name}");
            }
            assert!(original.cascade_preparation_is_current(), "COW mutation leaked: {name}");
        }
    }

    #[test]
    fn direct_rebuild_index_rejects_same_count_public_source_and_index_mutations() {
        let mut original = fixture();
        original.parse_and_add_author("*{margin-left:1px}#target{height:7px}");
        original.rebuild_index();
        let mutations: [(&str, fn(&mut Stylesheet)); 12] = [
            ("selector AST", |sheet| sheet.rules[0].selectors[0].parts[0] = SelectorPart::Class("changed".into())),
            ("rule order", |sheet| sheet.rules.swap(0, 1)),
            ("declaration", |sheet| sheet.rules[0].declarations.insert("width".into(), "21px".into())),
            ("compiled payload", |sheet| sheet.rules[0].compiled_decls[0].1 = CssValue::Raw("broken".into())),
            ("id bucket", |sheet| sheet.idx_by_id.get_mut("target").unwrap()[0] = usize::MAX),
            ("class bucket", |sheet| sheet.idx_by_class.get_mut("a").unwrap()[0] = usize::MAX),
            ("tag bucket", |sheet| sheet.idx_by_tag.get_mut("input").unwrap()[0] = usize::MAX),
            ("universal bucket", |sheet| sheet.idx_universal[0] = usize::MAX),
            ("rule flags", |sheet| sheet.idx_rule_flags[0] ^= 1),
            ("native bucket", |sheet| sheet.native_state_rules.iter_mut()
                .find(|bucket| !bucket.is_empty()).unwrap()[0] = usize::MAX),
            ("sibling aggregate", |sheet| sheet.has_sibling_sensitive_rules = !sheet.has_sibling_sensitive_rules),
            ("ancestor aggregate", |sheet| sheet.has_ancestor_has_rules = !sheet.has_ancestor_has_rules),
        ];
        for (name, mutate) in mutations {
            let mut actual = original.clone();
            let lengths = (actual.rules.len(), actual.idx_by_id.len(), actual.idx_by_class.len(),
                actual.idx_by_tag.len(), actual.idx_universal.len(), actual.idx_rule_flags.len());
            mutate(&mut actual);
            assert_eq!((actual.rules.len(), actual.idx_by_id.len(), actual.idx_by_class.len(),
                actual.idx_by_tag.len(), actual.idx_universal.len(), actual.idx_rule_flags.len()), lengths, "{name}");
            assert!(!actual.cascade_preparation_is_current(), "mutation must invalidate proof: {name}");
            let mut oracle = actual.clone_for_cascade_source();
            oracle.rebuild_index();
            // Exercise the public method directly, without worker-clone sanitization.
            actual.rebuild_index();
            assert!(actual.cascade_preparation_is_current(), "{name}");
            assert_eq!(actual.idx_by_id, oracle.idx_by_id, "{name}");
            assert_eq!(actual.idx_by_class, oracle.idx_by_class, "{name}");
            assert_eq!(actual.idx_by_tag, oracle.idx_by_tag, "{name}");
            assert_eq!(actual.idx_universal, oracle.idx_universal, "{name}");
            assert_eq!(actual.idx_rule_flags, oracle.idx_rule_flags, "{name}");
            assert_eq!(actual.native_state_rules, oracle.native_state_rules, "{name}");
            assert_eq!(actual.aggregate_index_flags(), oracle.aggregate_index_flags(), "{name}");
            for (rule, expected) in actual.rules.iter().zip(&oracle.rules) {
                assert_eq!(format!("{:?}", rule.compiled_decls), format!("{:?}", expected.compiled_decls), "{name}");
                assert_eq!(format!("{:?}", rule.compiled_important), format!("{:?}", expected.compiled_important), "{name}");
            }
            let mut node = WebCore::new("input");
            node.attributes.insert("id", "target");
            node.attributes.insert("class", "a");
            node.checkedness = true;
            let mut expected = node.clone();
            apply_cascade_vp(&mut node, &actual, None, 16.0, 640.0, 480.0, 0, false);
            apply_cascade_vp(&mut expected, &oracle, None, 16.0, 640.0, 480.0, 0, false);
            assert_eq!(node.style.as_ref(), expected.style.as_ref(), "{name}");
            assert!(original.cascade_preparation_is_current(), "COW mutation leaked: {name}");
        }
    }

    #[test]
    fn direct_rebuild_index_after_capacity_only_edit_preserves_semantics() {
        let mut sheet = fixture();
        let mut oracle = sheet.clone_for_cascade_source();
        oracle.rebuild_index();
        sheet.idx_by_class.get_mut("a").unwrap().reserve(32);
        assert_eq!(sheet.idx_by_class, oracle.idx_by_class, "reserve changes storage, not bucket contents");
        assert!(!sheet.cascade_preparation_is_current(), "detached storage needs fresh authentication");
        sheet.rebuild_index();
        assert!(sheet.cascade_preparation_is_current());
        assert_eq!(sheet.idx_by_class, oracle.idx_by_class);
        assert_eq!(sheet.idx_rule_flags, oracle.idx_rule_flags);
        assert_eq!(sheet.native_state_rules, oracle.native_state_rules);
        assert_eq!(sheet.aggregate_index_flags(), oracle.aggregate_index_flags());
    }

    #[test]
    fn owned_prepared_index_environment_guard_preserves_layer_and_storage_fallbacks() {
        let mut sheet = fixture();
        sheet.parse_and_add_author("@media(min-width:600px){@layer early,late;}@media(max-width:599px){@layer late,early;}@layer early{.a{color:green}}@layer late{.a{color:purple}}");
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.resolve_variables_for_viewport(640.0, 480.0);
        assert!(sheet.prepared_index_environment_is_current());
        sheet.set_media_environment(320.0, 480.0, 2.0);
        assert!(!sheet.prepared_index_environment_is_current(), "conditional layer order changed");
        sheet.rebuild_index();
        assert!(sheet.prepared_index_environment_is_current());
        let mut changed = sheet.clone();
        changed.idx_by_class.get_mut("a").unwrap()[0] = usize::MAX;
        assert!(!changed.prepared_index_environment_is_current(), "same-count index storage edit");
        changed.rebuild_index();
        assert!(changed.prepared_index_environment_is_current());
        assert_eq!(changed.idx_by_class, sheet.idx_by_class);
        changed.has_sibling_sensitive_rules = !changed.has_sibling_sensitive_rules;
        assert!(!changed.prepared_index_environment_is_current(), "aggregate flags changed");
        changed.rebuild_index();
        assert!(changed.prepared_index_environment_is_current());
    }

    #[test]
    fn environment_changes_reevaluate_layers_variables_and_keyframes_without_compilation() {
        let mut sheet = fixture();
        sheet.parse_and_add_author("@media(min-width:600px){@layer early,late;:root{--tone:red}}@media(max-width:599px){@layer late,early;:root{--tone:blue}}@layer early{.a{color:green}@keyframes pulse{to{opacity:.2}}}@layer late{.a{color:purple}@keyframes pulse{to{opacity:.8}}}@property --edge{syntax:'<length>';inherits:false;initial-value:3px}");
        sheet.resolve_variables_for_viewport(640.0, 480.0);
        for (width, height, dpr) in [(320.0, 480.0, 2.0), (960.0, 720.0, 1.0)] {
            let mut reused = sheet.clone_for_cascade_worker();
            assert!(reused.cascade_preparation_is_current());
            super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
            reused.set_media_environment(width, height, dpr);
            reused.resolve_variables_for_viewport(width, height);
            assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 0);
            let mut oracle = sheet.clone_for_cascade_source();
            oracle.set_media_environment(width, height, dpr);
            oracle.resolve_variables_for_viewport(width, height);
            assert_eq!(reused.variables, oracle.variables);
            assert_eq!(reused.registered_properties, oracle.registered_properties);
            assert_eq!(reused.active_layer_order(), oracle.active_layer_order());
            assert_eq!(reused.rules.iter().map(|r| r.layer_rank).collect::<Vec<_>>(),
                oracle.rules.iter().map(|r| r.layer_rank).collect::<Vec<_>>());
            assert_eq!(format!("{:?}", reused.keyframes), format!("{:?}", oracle.keyframes));
            assert_eq!(reused.idx_by_class, oracle.idx_by_class);
        }
    }
}

impl Stylesheet {
    fn aggregate_index_flags(&self) -> [bool; 4] {
        [self.has_sibling_sensitive_rules, self.has_ancestor_has_rules,
            self.has_hover_descendant_rules, self.has_value_state_rules]
    }

    fn indexed_source_matches(rule: &CssRule, source: &CssRule) -> bool {
        #[cfg(test)]
        INDEX_SOURCE_COMPARISONS.with(|count| count.set(count.get() + 1));
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => { true $(&& rule.$field == source.$field)+ };
        }
        fields!(selectors, declarations, important_declarations, specificity,
            layer, layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes,
            original_selector, is_hover, is_slotted, slotted_slot_selector,
            pseudo_element, has_var_refs, has_custom_properties, has_revert_value)
            && rule.compiled_decls.shares_preparation(&source.compiled_decls)
            && rule.compiled_important.shares_preparation(&source.compiled_important)
    }

    fn compilation_source_matches(rule: &CssRule, source: &CssRule) -> bool {
        rule.declarations.shares_source(&source.declarations)
            && rule.important_declarations.shares_source(&source.important_declarations)
            && rule.compiled_decls.shares_preparation(&source.compiled_decls)
            && rule.compiled_important.shares_preparation(&source.compiled_important)
            && rule.has_var_refs == source.has_var_refs
            && rule.has_custom_properties == source.has_custom_properties
            && rule.has_revert_value == source.has_revert_value
    }

    fn indexed_prefix_is_current(&self) -> bool {
        self.indexed_storage_is_current()
            && self.rules[..self.idx_rule_flags.len()].iter().zip(self.indexed_source_rules.iter())
                .all(|(rule, source)| Self::indexed_source_matches(rule, source))
    }

    fn indexed_storage_is_current(&self) -> bool {
        let Some(identity) = &self.prepared_index_identity else { return false; };
        let prefix = self.idx_rule_flags.len();
        prefix <= self.indexed_source_rules.len() && self.indexed_source_rules.len() <= self.rules.len()
            && self.idx_by_id.has_preparation_identity(&identity.by_id)
            && self.idx_by_class.has_preparation_identity(&identity.by_class)
            && self.idx_by_tag.has_preparation_identity(&identity.by_tag)
            && self.idx_universal.has_preparation_identity(&identity.universal)
            && self.idx_rule_flags.has_preparation_identity(&identity.flags)
            && self.native_state_rules.has_preparation_identity(&identity.native)
            && identity.aggregate == self.aggregate_index_flags()
    }

    pub(crate) fn cascade_preparation_is_current(&self) -> bool {
        !self.idx_dirty && self.indexed_source_rules.len() == self.rules.len()
            && self.idx_rule_flags.len() == self.rules.len()
            && self.indexed_prefix_is_current()
    }

    // This is only an environment/storage check, not a source certificate.
    // The owned prepared-snapshot handoff authenticates unchanged rule sources.
    pub(super) fn prepared_index_environment_is_current(&self) -> bool {
        !self.idx_dirty && self.idx_rule_flags.len() == self.rules.len()
            && self.indexed_storage_is_current()
            && self.indexed_layer_order == self.active_layer_order()
    }

    pub(crate) fn clone_for_cascade_worker(&self) -> Self {
        self.clone_for_cascade_worker_with_preparation().0
    }

    pub(crate) fn clone_for_cascade_worker_with_preparation(&self) -> (Self, bool) {
        let prepared = self.cascade_preparation_is_current();
        let sheet = if prepared { self.clone() } else { self.clone_for_cascade_source() };
        (sheet, prepared)
    }

    /// Exact ordered source for worker validation/reassembly, without copying
    /// selector indexes or typed declarations that reassembly will discard.
    pub(crate) fn clone_for_cascade_source(&self) -> Self {
        Self {
            rules: self.rules.iter().map(Self::probe_rule).collect(),
            variables: self.variables.clone(),
            root_variable_preparation: self.root_variable_preparation.clone(),
            font_faces: self.font_faces.clone(),
            page_rules: self.page_rules.clone(),
            counter_styles: self.counter_styles.clone(),
            property_registrations: self.property_registrations.clone(),
            registered_properties: self.registered_properties.clone(),
            counter_style_viewport: self.counter_style_viewport,
            keyframes: self.keyframes.clone(),
            keyframe_rules: self.keyframe_rules.clone(),
            layer_order: self.layer_order.clone(),
            layer_declarations: self.layer_declarations.clone(),
            layer_viewport: self.layer_viewport,
            media_device_pixel_ratio: self.media_device_pixel_ratio,
            inspect_mode: self.inspect_mode,
            source_count: self.source_count,
            idx_dirty: true,
            keyframe_selection_dirty: true,
            ..Self::default()
        }
    }

    // State subsets and source snapshots retain raw declarations for guards,
    // but do not clone typed values that would be discarded and recompiled.
    fn probe_rule(rule: &CssRule) -> CssRule {
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => {{
                let CssRule { compiled_decls: _, compiled_important: _, $($field),+ } = rule;
                CssRule {
                    compiled_decls: Default::default(),
                    compiled_important: Default::default(),
                    $($field: $field.clone()),+
                }
            }};
        }
        fields!(
            selectors, declarations, important_declarations, specificity, layer,
            layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes, original_selector,
            is_hover, has_var_refs, has_custom_properties, has_revert_value, pseudo_element,
            is_slotted, slotted_slot_selector,
        )
    }

    fn state_subset(&self, indices: impl Iterator<Item = usize>) -> Self {
        let mut sheet = Self::default();
        sheet.layer_order = self.layer_order.clone();
        sheet.layer_declarations = self.layer_declarations.clone();
        sheet.layer_viewport = self.layer_viewport;
        sheet.media_device_pixel_ratio = self.media_device_pixel_ratio;
        for index in indices { sheet.add_rule(Self::probe_rule(&self.rules[index])); }
        sheet.rebuild_selector_index(false);
        sheet
    }

    fn probe_rule_matches(rule: &CssRule, probe: &CssRule) -> bool {
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => {{
                let CssRule { compiled_decls: _, compiled_important: _, $($field),+ } = rule;
                true $(&& $field == &probe.$field)+
            }};
        }
        fields!(
            selectors, declarations, important_declarations, specificity, layer,
            layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes, original_selector,
            is_hover, has_var_refs, has_custom_properties, has_revert_value, pseudo_element,
            is_slotted, slotted_slot_selector,
        )
    }

    fn hover_rule_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rules.iter().enumerate().filter_map(|(i, rule)|
            rule.selectors.iter().chain(rule.scope_selector.iter()).chain(rule.scope_limit_selector.iter())
                .chain(rule.scopes.iter().flat_map(|scope| scope.root.iter().chain(scope.limit.iter())))
                .any(|selector| selector_has_state(selector, "hover")).then_some(i))
    }

    /// Reuse immutable matching preparation, never DOM-dependent match results.
    pub(crate) fn cached_hover_state_subset(&self) -> Arc<Self> {
        let indices: Vec<_> = self.hover_rule_indices().collect();
        HOVER_SUBSET.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(position) = cache.iter().rposition(|(previous_indices, sheet)|
                *previous_indices == indices
                && sheet.layer_order == self.layer_order
                && sheet.layer_declarations == self.layer_declarations
                && sheet.layer_viewport == self.layer_viewport
                && sheet.media_device_pixel_ratio == self.media_device_pixel_ratio
                && indices.iter().zip(&sheet.rules).all(|(index, probe)|
                    Self::probe_rule_matches(&self.rules[*index], probe)))
            {
                let entry = cache.remove(position);
                let sheet = entry.1.clone();
                cache.push(entry);
                return sheet;
            }
            let sheet = Arc::new(self.state_subset(indices.iter().copied()));
            // Keep parent/child preparation warm without retaining DOM results.
            if indices.len() <= 8192 {
                cache.push((indices, sheet.clone()));
                while cache.len() > 4 || cache.iter().map(|entry| entry.0.len()).sum::<usize>() > 8192 {
                    cache.remove(0);
                }
            }
            sheet
        })
    }

    /// Matching-only snapshot; compiled declarations are intentionally omitted.
    pub(crate) fn native_state_subset(&self, state: NativeSelectorState) -> Self {
        self.state_subset(self.native_state_rules[state.index()].iter().copied())
    }

    /// Matching-only snapshot. Scan live selectors: public `rules` permits
    /// same-count edits that do not invalidate the persistent selector index.
    #[cfg(test)]
    pub(crate) fn hover_state_subset(&self) -> Self {
        self.state_subset(self.hover_rule_indices())
    }

    pub fn add_rule(&mut self, rule: CssRule) {
        self.rules.push(rule);
        self.idx_dirty = true;
    }

    /// CSSOM-like `CSSStyleSheet.insertRule()`: parse exactly one rule and
    /// insert it at the requested rule-list index.
    pub fn insert_rule(&mut self, css_text: &str, index: usize) -> Result<usize, String> {
        self.insert_rule_with_origin(css_text, index, false)
    }

    /// CSSOM-like `CSSStyleSheet.insertRule()` for author-origin document sheets.
    pub fn insert_author_rule(&mut self, css_text: &str, index: usize) -> Result<usize, String> {
        self.insert_rule_with_origin(css_text, index, true)
    }

    fn insert_rule_with_origin(
        &mut self,
        css_text: &str,
        index: usize,
        author_origin: bool,
    ) -> Result<usize, String> {
        if index > self.rules.len() {
            return Err("IndexSizeError".to_string());
        }

        let cleaned = strip_css_comments(css_text);
        let Some(mut parsed) = parse_stylesheet_cleaned(&cleaned) else {
            return Err("SyntaxError".to_string());
        };
        if parsed.len() != 1 {
            return Err("SyntaxError".to_string());
        }

        let mut rule = parsed.remove(0);
        if author_origin {
            rule.specificity = rule.specificity.saturating_add(AUTHOR_ORIGIN_BOOST);
        }
        self.rules.insert(index, rule);
        self.source_count += 1;
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
        Ok(index)
    }

    /// CSSOM-like `CSSStyleSheet.deleteRule()`.
    pub fn delete_rule(&mut self, index: usize) -> Result<(), String> {
        if index >= self.rules.len() {
            return Err("IndexSizeError".to_string());
        }

        self.rules.remove(index);
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
        Ok(())
    }

    /// CSSOM-like `cssRules`, serialized as `CSSRule.cssText`.
    pub fn css_rules(&self) -> Vec<String> {
        self.rules
            .iter()
            .map(crate::html::serialize_rule)
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// Parse a CSS string and append its rules. Also extracts CSS variables from `:root`.
    /// `css_base_url` is the URL of the CSS file itself, used to resolve relative url()
    /// references (e.g. `url('../image.jpg')` in an external stylesheet).
    /// Parse `css` as **author-origin** CSS and append it.
    ///
    /// The difference from `parse_and_add` is the origin: rules added this way
    /// carry [`AUTHOR_ORIGIN_BOOST`], so they outrank the UA sheet the way an
    /// author sheet must. `parse_and_add` builds the UA sheet itself and any
    /// caller that seeds a stylesheet with `ua_stylesheet()` and then adds page
    /// CSS wants THIS — otherwise a shadow root's own `<style>` loses to
    /// `input { width: 200px }` on specificity alone.
    pub fn parse_and_add_author(&mut self, css: &str) {
        self.parse_and_add_author_in_context(css, &[]);
    }

    fn parse_and_add_author_in_context(&mut self, css: &str, groups: &[super::parser::GroupRule]) {
        let before = self.rules.len();
        let before_counters = self.counter_styles.len();
        let before_keyframes = self.keyframe_rules.len();
        self.parse_and_add_in_context(css, groups);
        for rule in &mut self.rules[before..] {
            rule.specificity = rule.specificity.saturating_add(AUTHOR_ORIGIN_BOOST);
        }
        for rule in &mut self.counter_styles[before_counters..] {
            rule.author_origin = true;
        }
        for rule in &mut self.keyframe_rules[before_keyframes..] {
            rule.author_origin = true;
        }
        self.keyframe_selection_dirty |= before_keyframes != self.keyframe_rules.len();
        self.resolve_keyframes();
    }

    /// Append already-parsed rules as author-origin.
    pub fn push_author_rules(&mut self, rules: impl IntoIterator<Item = CssRule>) {
        let before = self.rules.len();
        for mut rule in rules {
            rule.specificity = rule.specificity.saturating_add(AUTHOR_ORIGIN_BOOST);
            self.rules.push(rule);
        }
        if self.rules.len() != before {
            self.idx_dirty = true;
        }
    }

    /// Append an already-parsed stylesheet fragment. Resource workers use this
    /// to hand the document a parsed CSS handle instead of forcing the UI frame
    /// to parse a full external stylesheet synchronously.
    pub fn append_fragment(&mut self, mut fragment: Stylesheet) {
        let before = self.rules.len();
        self.retain_fragment_compilation_sources(before, &fragment);
        self.keyframe_selection_dirty |= !fragment.keyframes.is_empty()
            || !fragment.keyframe_rules.is_empty();
        self.variables.extend(fragment.variables);
        self.source_count += fragment.source_count;
        self.font_faces.append(&mut fragment.font_faces);
        self.page_rules.append(&mut fragment.page_rules);
        self.counter_styles.append(&mut fragment.counter_styles);
        self.property_registrations.append(&mut fragment.property_registrations);
        self.keyframes.extend(fragment.keyframes);
        self.keyframe_rules.append(&mut fragment.keyframe_rules);
        self.layer_declarations
            .append(&mut fragment.layer_declarations);
        for name in fragment.layer_order {
            if !self.layer_order.iter().any(|n| *n == name) {
                self.layer_order.push(name);
            }
        }
        self.rules.append(&mut fragment.rules);
        self.resolve_keyframes();
        self.resolve_property_registrations();
        if self.rules.len() != before {
            self.idx_dirty = true;
        }
    }

    pub(crate) fn is_plain_rules_fragment(&self) -> bool {
        self.variables.is_empty()
            && self.font_faces.is_empty()
            && self.page_rules.is_empty()
            && self.counter_styles.is_empty()
            && self.property_registrations.is_empty()
            && self.keyframes.is_empty()
            && self.keyframe_rules.is_empty()
            && self.layer_order.is_empty()
            && self.layer_declarations.is_empty()
            && self.rules.iter().all(|rule| rule.layer.is_empty())
    }

    pub(crate) fn insert_plain_rules_fragment(&mut self, at: usize, mut fragment: Stylesheet) {
        debug_assert!(fragment.is_plain_rules_fragment());
        self.source_count += fragment.source_count;
        if !fragment.rules.is_empty() {
            self.retain_fragment_compilation_sources(at, &fragment);
            self.rules.splice(at..at, fragment.rules.drain(..));
            self.idx_dirty = true;
            self.idx_rule_flags.clear();
        }
    }

    fn retain_fragment_compilation_sources(&mut self, at: usize, fragment: &Self) {
        if fragment.rules.is_empty() { return; }
        if self.indexed_source_rules.len() > self.rules.len() {
            self.indexed_source_rules = Default::default();
        }
        if self.indexed_source_rules.is_empty() && fragment.indexed_source_rules.is_empty() { return; }
        // Compilation authentication can cover an unindexed suffix. Default
        // gaps are deliberately unauthenticated; payload/source COW edits
        // still fail compilation_source_matches when the index is rebuilt.
        self.indexed_source_rules.resize_with(self.rules.len(), CssRule::default);
        self.indexed_source_rules.splice(at..at, (0..fragment.rules.len()).map(|index|
            fragment.indexed_source_rules.get(index).cloned().unwrap_or_default()));
    }

    /// Parse an EXTERNAL stylesheet — a `<link rel=stylesheet>`.
    ///
    /// ⛔ Author origin, like every other author sheet. This routed to
    /// `parse_and_add`, the same entry the UA sheet uses, so a linked sheet's
    /// rules kept their raw specificity while an inline `<style>` got
    /// `AUTHOR_ORIGIN_BOOST` on the way into the document. A `<style>` rule
    /// therefore beat a more specific rule from a linked sheet, and a UA rule
    /// could beat one outright — on a site whose CSS is mostly external, which
    /// is most sites, the cascade came out wrong.
    pub fn parse_and_add_with_base(&mut self, css: &str, css_base_url: &str) {
        let resolved = resolve_css_urls(css, css_base_url);
        self.parse_and_add_author(&resolved);
    }

    /// Parse a CSS string from an external `<link>` with a `media` attribute.
    /// When `link_media` is non-empty (e.g. "print"), all parsed rules inherit
    /// that media condition so they're only applied in the matching context.
    pub fn parse_and_add_with_base_media(
        &mut self,
        css: &str,
        css_base_url: &str,
        link_media: &str,
    ) {
        self.parse_and_add_with_base_media_conditions(
            css,
            css_base_url,
            &super::media_query::MediaConditions::default().with_query(link_media),
        );
    }

    pub(crate) fn parse_and_add_with_base_media_conditions(
        &mut self,
        css: &str,
        css_base_url: &str,
        media: &super::media_query::MediaConditions,
    ) {
        self.parse_and_add_streamed_group(css, css_base_url, media, &[]);
    }

    pub(crate) fn parse_and_add_streamed_group(
        &mut self,
        css: &str,
        css_base_url: &str,
        media: &super::media_query::MediaConditions,
        groups: &[super::parser::GroupRule],
    ) {
        if media.is_empty() {
            let resolved = resolve_css_urls(css, css_base_url);
            self.parse_and_add_author_in_context(&resolved, groups);
        } else {
            let before = self.rules.len();
            let before_counters = self.counter_styles.len();
            let before_layers = self.layer_declarations.len();
            let before_keyframes = self.keyframe_rules.len();
            let before_registrations = self.property_registrations.len();
            let resolved = resolve_css_urls(css, css_base_url);
            self.parse_and_add_author_in_context(&resolved, groups);
            for rule in &mut self.rules[before..] {
                rule.media_condition = rule.media_condition.and(media);
            }
            for rule in &mut self.counter_styles[before_counters..] {
                rule.media_condition = rule.media_condition.and(media);
            }
            for (_, condition) in &mut self.layer_declarations[before_layers..] {
                *condition = condition.and(media);
            }
            for rule in &mut self.keyframe_rules[before_keyframes..] {
                rule.media_condition = rule.media_condition.and(media);
            }
            for registration in &mut self.property_registrations[before_registrations..] {
                registration.media_condition = registration.media_condition.and(media);
            }
            self.resolve_property_registrations();
            self.keyframe_selection_dirty |= before_keyframes != self.keyframe_rules.len();
            self.resolve_keyframes();
        }
    }

    /// Parse a CSS string and append its rules. Also extracts CSS variables from `:root`.
    /// Where a rule's layer sorts. Later layers beat earlier ones, and an
    /// UNLAYERED normal declaration beats every layered one — CSS Cascade 5
    /// §6.4.4 — so unlayered takes the maximum rank.
    pub fn layer_rank(&self, layer: &str) -> u32 {
        if layer.is_empty() {
            return u32::MAX;
        }
        effective_layer_ranks(&self.active_layer_order())
            .get(layer)
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn set_layer_viewport(&mut self, vw: f32, vh: f32) {
        self.layer_viewport = (vw, vh);
        self.counter_style_viewport = (vw, vh);
        self.resolve_property_registrations();
        self.resolve_keyframes();
    }

    pub(crate) fn device_pixel_ratio(&self) -> f32 {
        self.media_device_pixel_ratio.unwrap_or(1.0)
    }

    pub(crate) fn set_media_environment(&mut self, vw: f32, vh: f32, dpr: f32) {
        if dpr.is_finite() && dpr > 0.0 {
            self.media_device_pixel_ratio = Some(dpr);
        }
        self.set_layer_viewport(vw, vh);
    }

    pub(crate) fn media_matches(&self, condition: &MediaConditions, vw: f32, vh: f32) -> bool {
        condition.matches_for_device_pixel_ratio(vw, vh, self.device_pixel_ratio())
    }

    /// Compare media truth at a fixed device environment, including global
    /// at-rules that can change computed styles without an ordinary rule match.
    /// Source changes and device-pixel-ratio changes have separate invalidation.
    pub(crate) fn media_outcomes_changed(
        &self, previous: (f32, f32), current: (f32, f32),
    ) -> bool {
        if previous == current { return false; }
        self.rules.iter().map(|rule| &rule.media_condition)
            .chain(self.counter_styles.iter().map(|rule| &rule.media_condition))
            .chain(self.property_registrations.iter().map(|registration| &registration.media_condition))
            .chain(self.layer_declarations.iter().map(|(_, condition)| condition))
            .chain(self.keyframe_rules.iter().map(|rule| &rule.media_condition))
            .any(|condition| !condition.is_empty()
                && self.media_matches(condition, previous.0, previous.1)
                    != self.media_matches(condition, current.0, current.1))
    }

    fn resolve_property_registrations(&mut self) {
        let mut active = HashMap::new();
        for registration in &self.property_registrations {
            if self.layer_viewport.0 <= 0.0
                || self.media_matches(&registration.media_condition, self.layer_viewport.0, self.layer_viewport.1)
            {
                active.insert(registration.name.as_str(), registration);
            }
        }
        // Compare canonical winners, including public same-count source edits.
        if active.len() == self.registered_properties.len()
            && active.iter().all(|(name, registration)| {
                self.registered_properties.get(*name) == Some(*registration)
            })
        {
            return;
        }
        self.registered_properties = Arc::new(active.into_iter()
            .map(|(name, registration)| (name.to_owned(), registration.clone()))
            .collect());
    }

    pub(crate) fn resolve_keyframes(&mut self) {
        if self.keyframe_rules.is_empty() {
            return;
        }
        let (vw, vh) = self.layer_viewport;
        let dpr = self.device_pixel_ratio();
        let matches = |condition: &MediaConditions| {
            condition.matches_for_device_pixel_ratio(vw, vh, dpr)
        };
        if !self.keyframe_selection_dirty
            && self.keyframe_conditions.len() == self.keyframe_rules.len()
            && self.keyframe_layer_conditions.len() == self.layer_declarations.len()
            && self.keyframe_layer_names == self.layer_order
            && self
                .keyframe_rules
                .iter()
                .zip(&self.keyframe_conditions)
                .all(|(rule, previous)| matches(&rule.media_condition) == *previous)
            && self
                .layer_declarations
                .iter()
                .zip(&self.keyframe_layer_conditions)
                .all(|((_, condition), previous)| matches(condition) == *previous)
        {
            return;
        }
        self.keyframe_conditions = self
            .keyframe_rules
            .iter()
            .map(|rule| matches(&rule.media_condition))
            .collect();
        self.keyframe_layer_conditions = self
            .layer_declarations
            .iter()
            .map(|(_, condition)| matches(condition))
            .collect();
        self.keyframe_layer_names.clone_from(&self.layer_order);
        self.keyframe_selection_dirty = false;
        let ranks = effective_layer_ranks(&self.active_layer_order());
        let mut winners: HashMap<&str, (bool, u32, usize)> = HashMap::new();
        for (index, rule) in self.keyframe_rules.iter().enumerate() {
            if !self.keyframe_conditions[index] {
                continue;
            }
            let rank = if rule.layer.is_empty() {
                u32::MAX
            } else {
                ranks.get(&rule.layer).copied().unwrap_or(0)
            };
            let priority = (rule.author_origin, rank, index);
            let winner = winners.entry(&rule.name).or_insert(priority);
            if priority > *winner {
                *winner = priority;
            }
        }
        self.keyframes.retain(|name, stops| {
            winners
                .get(name.as_str())
                .is_some_and(|(_, _, index)| Arc::ptr_eq(stops, &self.keyframe_rules[*index].stops))
        });
        for (name, (_, _, index)) in winners {
            if !self.keyframes.contains_key(name) {
                self.keyframes.insert(
                    name.to_string(),
                    Arc::clone(&self.keyframe_rules[index].stops),
                );
            }
        }
    }

    pub(crate) fn keyframes_heap_bytes(&self) -> usize {
        let mut bytes = self.keyframe_rules.capacity()
            * std::mem::size_of::<super::keyframes::KeyframeRule>()
            + self.keyframe_conditions.capacity()
            + self.keyframe_layer_conditions.capacity()
            + self.keyframe_layer_names.capacity() * std::mem::size_of::<String>();
        let mut seen = HashSet::new();
        for name in &self.keyframe_layer_names {
            bytes += name.capacity();
        }
        for rule in &self.keyframe_rules {
            bytes +=
                rule.name.capacity() + rule.layer.capacity() + rule.media_condition.heap_bytes();
        }
        for stops in self
            .keyframe_rules
            .iter()
            .map(|rule| &rule.stops)
            .chain(self.keyframes.values())
        {
            if !seen.insert(Arc::as_ptr(stops)) {
                continue;
            }
            bytes += stops.capacity() * std::mem::size_of::<KeyframeStop>();
            for stop in stops.iter() {
                bytes += stop.properties.capacity() * std::mem::size_of::<(String, String)>();
                for (name, value) in &stop.properties {
                    bytes += name.capacity() + value.capacity();
                }
            }
        }
        bytes + self.keyframes.keys().map(String::capacity).sum::<usize>()
    }

    fn active_layer_order(&self) -> Vec<String> {
        if self.layer_declarations.is_empty() {
            return self.layer_order.clone();
        }
        let mut order = Vec::new();
        let mut seen = HashSet::new();
        let mut declared = HashSet::new();
        for (name, condition) in &self.layer_declarations {
            declared.insert(name.as_str());
            if self.media_matches(condition, self.layer_viewport.0, self.layer_viewport.1)
                && seen.insert(name.as_str())
            {
                order.push(name.clone());
            }
        }
        for name in &self.layer_order {
            if !declared.contains(name.as_str()) && seen.insert(name.as_str()) {
                order.push(name.clone());
            }
        }
        order
    }

    pub fn parse_and_add(&mut self, css: &str) {
        self.parse_and_add_in_context(css, &[]);
    }

    fn parse_and_add_in_context(&mut self, css: &str, groups: &[super::parser::GroupRule]) {
        if groups.iter().any(|group| !group.enabled()) { return; }
        let _profile_css = crate::profile::span(crate::profile::Phase::CssParse);
        // Strip comments once, share the cleaned string across all extractors.
        let cleaned = strip_css_comments(css);
        let cleaned = cleaned.as_str();
        // Extract :root CSS variables. Cross-file resolution is deferred to
        // resolve_variables_for_viewport() which runs after all CSS is loaded.
        extract_root_variables_cleaned(cleaned, &mut self.variables);
        self.source_count += 1;
        crate::css::parser::extract_font_and_page_rules_cleaned(
            cleaned, &mut self.font_faces, &mut self.page_rules);
        crate::css::parser::reset_declared_layers();
        let (parsed, counter_styles, keyframes, registrations) =
            crate::css::parser::parse_stylesheet_definitions_in_context_cleaned(cleaned, groups);
        self.counter_styles.extend(counter_styles);
        self.property_registrations.extend(registrations);
        self.keyframe_rules.extend(keyframes);
        self.keyframe_selection_dirty = true;
        if let Some(rules) = parsed {
            // Pick up the layer order this sheet declared, appending any name
            // we have not seen — a later sheet may add layers but cannot
            // reorder the ones already fixed.
            for name in crate::css::parser::declared_layers() {
                if !self.layer_order.iter().any(|n| *n == name) {
                    self.layer_order.push(name);
                }
            }
            self.layer_declarations
                .extend(crate::css::parser::declared_layer_events());
            for r in rules {
                self.rules.push(r);
            }
            self.idx_dirty = true;
        }
        self.resolve_keyframes();
        self.resolve_property_registrations();
    }

    /// Resolve root custom properties from the parsed cascade. The stylesheet
    /// parser has already evaluated @supports and retained media conditions.
    pub fn resolve_variables_for_viewport(&mut self, vw: f32, vh: f32) {
        self.counter_style_viewport = (vw, vh);
        self.layer_viewport = (vw, vh);
        self.resolve_property_registrations();
        self.resolve_keyframes();
        self.rebuild_index();
        let mut matched: Vec<_> = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| {
                #[cfg(test)]
                ROOT_VARIABLE_ELIGIBILITY_VISITS.with(|visits| visits.set(visits.get() + 1));
                matches!(rule.pseudo_element, super::rule::PseudoElement::None)
                    && rule.container_condition.is_empty()
                    && rule.scopes.is_empty()
                    && is_root_variable_selector(&rule.original_selector)
                    && (vw <= 0.0 || self.media_matches(&rule.media_condition, vw, vh))
            })
            .map(|(index, rule)| (rule.specificity, index, None))
            .collect();
        #[cfg(not(test))]
        let reuse = true;
        #[cfg(test)]
        let reuse = !ROOT_VARIABLE_REUSE_DISABLED.with(|disabled| disabled.get());
        if reuse && self.root_variable_preparation.as_ref().is_some_and(|previous|
            previous.matches(&self.rules, &matched, &self.variables))
        {
            return;
        }
        // Capture source order before the canonical sorts; no second eligibility scan.
        let preparation = reuse.then(|| RootVariablePreparation::capture_rules(&self.rules, &matched)).flatten();
        self.root_variable_preparation = None;
        self.variables.clear();
        #[cfg(test)]
        ROOT_VARIABLE_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
        matched.sort_by(|&a, &b| super::cascade::normal_cascade_cmp(&self.rules, a, b));
        let mut declarations = Vec::new();
        for &(specificity, index, _) in &matched {
            let rule = &self.rules[index];
            for (name, value) in &rule.declarations {
                if name.starts_with("--") {
                    declarations.push(super::cascade::CustomDeclaration::rule(
                        name,
                        value,
                        rule,
                        specificity,
                        false,
                    ));
                }
            }
        }
        #[cfg(test)]
        ROOT_VARIABLE_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
        matched.sort_by(|&a, &b| super::cascade::important_cascade_cmp(&self.rules, a, b));
        for author_pass in [true, false] {
            for &(specificity, index, _) in &matched {
                if is_author_origin(specificity) != author_pass {
                    continue;
                }
                let rule = &self.rules[index];
                for (name, value) in &rule.important_declarations {
                    if name.starts_with("--") {
                        declarations.push(super::cascade::CustomDeclaration::rule(
                            name,
                            value,
                            rule,
                            specificity,
                            true,
                        ));
                    }
                }
            }
        }
        #[cfg(test)]
        ROOT_VARIABLE_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
        super::cascade::resolve_cascaded_custom_properties(
            &declarations,
            &HashMap::new(),
            &mut self.variables,
        );
        if let Some((rules, mut bytes)) = preparation {
            bytes = bytes.saturating_add(self.variables.capacity()
                * (std::mem::size_of::<(String, String)>() + 1));
            for (name, value) in &self.variables {
                bytes = bytes.saturating_add(name.capacity()).saturating_add(value.capacity());
            }
            if bytes <= MAX_ROOT_VARIABLE_BYTES {
                self.root_variable_preparation = Some(Arc::new(RootVariablePreparation {
                    rules, output: self.variables.clone(),
                }));
            }
        }
    }

    pub(crate) fn may_change_root_variables(&self) -> bool {
        !self.variables.is_empty()
            || self.rules.iter().any(|rule| {
                matches!(rule.pseudo_element, super::rule::PseudoElement::None)
                    && rule.container_condition.is_empty()
                    && rule.scopes.is_empty()
                    && is_root_variable_selector(&rule.original_selector)
                    && rule
                        .declarations
                        .iter()
                        .chain(rule.important_declarations.iter())
                        .any(|(name, _)| name.starts_with("--"))
            })
    }

    /// Update the selector index before each cascade pass. Appended rule indices
    /// are stable; insertions and deletions clear the indexed prefix above.
    pub fn rebuild_index(&mut self) {
        // Source assembly can append registrations separately from selector
        // rules (notably the HTML UA/author merge). Install their active table
        // before the first cascade; unchanged indexes keep the existing fast path.
        if self.idx_dirty { self.resolve_property_registrations(); }
        self.rebuild_selector_index(true);
    }

    fn rebuild_selector_index(&mut self, compile_declarations: bool) {
        let active_layer_order = self.active_layer_order();
        let layer_order_changed = self.indexed_layer_order != active_layer_order;
        let prefix_current = self.indexed_prefix_is_current();
        if prefix_current && !self.idx_dirty && self.idx_rule_flags.len() == self.rules.len() && !layer_order_changed
        {
            return;
        }
        let layer_ranks = effective_layer_ranks(&active_layer_order);
        if layer_order_changed {
            for rule in &mut self.rules {
                rule.layer_rank = if rule.layer.is_empty() {
                    u32::MAX
                } else {
                    layer_ranks.get(&rule.layer).copied().unwrap_or(0)
                };
            }
            for (source, rule) in self.indexed_source_rules.iter_mut().zip(&self.rules) {
                source.layer_rank = rule.layer_rank;
            }
            self.indexed_layer_order = active_layer_order;
        }
        let first = if !prefix_current || self.idx_rule_flags.len() > self.rules.len() {
            0
        } else {
            self.idx_rule_flags.len()
        };
        let previous_sources = if first == 0 && compile_declarations {
            std::mem::take(&mut self.indexed_source_rules)
        } else {
            Default::default()
        };
        if first == 0 {
            self.prepared_index_identity = None;
            self.idx_by_id = Default::default();
            self.idx_by_class = Default::default();
            self.idx_by_tag = Default::default();
            self.idx_universal = Default::default();
            self.idx_rule_flags = Default::default();
            self.indexed_source_rules = Default::default();
            self.has_sibling_sensitive_rules = false;
            self.has_ancestor_has_rules = false;
            self.has_hover_descendant_rules = false;
            self.has_value_state_rules = false;
            self.native_state_rules = Default::default();
        }
        for i in first..self.rules.len() {
            let rule = &self.rules[i];
            let mut viewport_axes = viewport_declaration_axes(rule.declarations.iter()
                .chain(rule.important_declarations.iter()).map(|(name, value)| (name, value)));
            for (id, value) in rule.compiled_decls.iter().chain(rule.compiled_important.iter()) {
                // Ordinary authored declarations already have an exact token
                // summary. Also support programmatic typed-only rules.
                let name = property_defs::get(*id).name;
                if !rule.declarations.contains_key(name) && !rule.important_declarations.contains_key(name) {
                    viewport_axes |= viewport_compiled_axes(*id, value);
                }
            }
            let flags = u8::from(rule.selectors.iter().any(selector_is_sibling_sensitive))
                | (u8::from(!rule.scopes.is_empty()
                    || !rule.container_condition.is_empty()
                    || rule.is_slotted
                    || rule.selectors.iter().any(selector_needs_sharing_context)) << 1)
                | (viewport_axes << 2);
            // Reuse the per-rule classification instead of walking selectors again.
            self.has_sibling_sensitive_rules |= flags & 1 != 0;
            self.idx_rule_flags.push(flags);
            let keys = rule_key_selectors(rule);
            if keys.is_empty() {
                self.idx_universal.push(i);
            } else {
                for key in keys {
                    match key {
                        SelectorKey::Id(s) => self.idx_by_id.entry(s).or_default().push(i),
                        SelectorKey::Class(s) => self.idx_by_class.entry(s).or_default().push(i),
                        SelectorKey::Tag(s) => self.idx_by_tag.entry(s).or_default().push(i),
                        SelectorKey::Universal => self.idx_universal.push(i),
                    }
                }
            }
            let rank = if self.rules[i].layer.is_empty() {
                u32::MAX
            } else {
                layer_ranks.get(&self.rules[i].layer).copied().unwrap_or(0)
            };
            self.rules[i].layer_rank = rank;
            if compile_declarations {
                // Index shifts do not change declaration compilation. Retained
                // COW sources also authenticate public same-count/payload edits.
                let source = if first == 0 { previous_sources.get(i) }
                    else { self.indexed_source_rules.get(i) };
                if !source.is_some_and(|source|
                    Self::compilation_source_matches(&self.rules[i], source))
                {
                    self.rules[i].compile_declarations();
                }
                if i < self.indexed_source_rules.len() {
                    self.indexed_source_rules[i] = self.rules[i].clone();
                } else { self.indexed_source_rules.push(self.rules[i].clone()); }
            }
        }
        let appended = &self.rules[first..];
        for state in NativeSelectorState::ALL {
            self.native_state_rules[state.index()].extend(appended.iter().enumerate()
                .filter_map(|(offset, rule)| state.affects_rule(rule)
                    .then_some(first + offset)));
        }
        self.has_value_state_rules |= appended
            .iter()
            .any(|rule| rule.selectors.iter().any(selector_has_value_state));
        self.has_ancestor_has_rules |= appended.iter().any(|rule| {
            rule.selectors.iter().any(|selector| {
                selector
                    .parts
                    .iter()
                    .rposition(|part| matches!(part, SelectorPart::Combinator(_)))
                    .is_some_and(|end| selector.parts[..end].iter().any(selector_part_contains_has))
            })
        });

        for rule in appended {
            if !rule.is_hover {
                continue;
            }
            if !matches!(rule.pseudo_element, PseudoElement::None) {
                self.has_hover_descendant_rules = true;
                break;
            }
            for sel in &rule.selectors {
                if sel.has_negated_hover {
                    self.has_hover_descendant_rules = true;
                }
                // Find the last combinator — everything before it is ancestor context
                let last_comb = sel
                    .parts
                    .iter()
                    .rposition(|p| matches!(p, SelectorPart::Combinator(_)));
                if let Some(pos) = last_comb {
                    // Check if :hover appears in the ancestor part (before the combinator)
                    for part in &sel.parts[..pos] {
                        if selector_part_has_state(part, "hover") {
                            self.has_hover_descendant_rules = true;
                            break;
                        }
                    }
                }
            }
            if self.has_hover_descendant_rules {
                break;
            }
        }
        self.idx_dirty = false;
        if compile_declarations {
            self.prepared_index_identity = Some(PreparedIndexIdentity {
                by_id: self.idx_by_id.preparation_identity(), by_class: self.idx_by_class.preparation_identity(),
                by_tag: self.idx_by_tag.preparation_identity(), universal: self.idx_universal.preparation_identity(),
                flags: self.idx_rule_flags.preparation_identity(), native: self.native_state_rules.preparation_identity(),
                aggregate: self.aggregate_index_flags(),
            });
        }
    }

    /// Candidate-cache identity only: absent/empty ID buckets contribute no
    /// indices. Selector matching must still observe the element's actual ID.
    pub(crate) fn candidate_index_id<'a>(&self, id: Option<&'a str>) -> Option<&'a str> {
        id.filter(|id| self.idx_by_id.get(*id).is_some_and(|indices| !indices.is_empty()))
    }

    /// Get candidate rule indices for an element with given tag, id, and classes.
    /// Writes into a reusable buffer to avoid per-element allocation.
    pub fn candidate_rules<I, C>(
        &self,
        tag: &str,
        id: Option<&str>,
        classes: I,
        out: &mut Vec<usize>,
    ) where
        I: IntoIterator<Item = C>,
        C: AsRef<str>,
    {
        out.clear();
        // Add universal rules (always candidates)
        out.extend_from_slice(&self.idx_universal);
        // Add tag-matched rules
        // HTML tags are already lowercase from the parser; this handles edge cases.
        let mut tag_buf = [0u8; 32];
        let tag_key: &str = if tag.len() <= 32 && tag.bytes().any(|b| b.is_ascii_uppercase()) {
            let len = tag.len().min(32);
            tag_buf[..len].copy_from_slice(&tag.as_bytes()[..len]);
            tag_buf[..len].make_ascii_lowercase();
            std::str::from_utf8(&tag_buf[..len]).unwrap_or(tag)
        } else {
            tag // already lowercase or too long (rare)
        };
        if let Some(indices) = self.idx_by_tag.get(tag_key) {
            out.extend_from_slice(indices);
        }
        // Add id-matched rules
        if let Some(id) = id {
            if let Some(indices) = self.idx_by_id.get(id) {
                out.extend_from_slice(indices);
            }
        }
        // Add class-matched rules
        for cls in classes {
            if let Some(indices) = self.idx_by_class.get(cls.as_ref()) {
                out.extend_from_slice(indices);
            }
        }
        // Reuse a generation-stamped scratch table. Large stylesheets otherwise
        // allocate and clear a fresh bitset for every element in every cascade.
        if out.len() > 1 {
            let max_idx = out.iter().copied().max().unwrap_or(0);
            if max_idx < 1_000_000 {
                CANDIDATE_SEEN.with_borrow_mut(|(seen, generation)| {
                    if seen.len() <= max_idx {
                        seen.resize(max_idx + 1, 0);
                    }
                    *generation = generation.wrapping_add(1);
                    if *generation == 0 {
                        seen.fill(0);
                        *generation = 1;
                    }
                    let mut write = 0;
                    for read in 0..out.len() {
                        let idx = out[read];
                        if seen[idx] != *generation {
                            seen[idx] = *generation;
                            out[write] = idx;
                            write += 1;
                        }
                    }
                    out.truncate(write);
                });
            } else {
                out.sort_unstable();
                out.dedup();
            }
        }
    }

    pub(crate) fn candidate_rules_are_sibling_sensitive(&self, candidates: &[usize]) -> bool {
        candidates.iter().any(|&rule_idx| {
            self.idx_rule_flags
                .get(rule_idx)
                .is_some_and(|flags| flags & 1 != 0)
        })
    }

    pub(crate) fn candidate_rules_need_selector_context(&self, candidates: &[usize]) -> bool {
        candidates.iter().any(|&rule_idx| {
            self.idx_rule_flags
                .get(rule_idx)
                .is_some_and(|flags| flags & 2 != 0)
        })
    }

    pub(super) fn rule_viewport_axes(&self, index: usize) -> u8 {
        self.idx_rule_flags.get(index).map_or(0, |flags| (flags >> 2) & 7)
    }
}

fn selector_has_value_state(sel: &CssSelector) -> bool {
    const STATES: [&str; 8] = [
        "placeholder-shown", "blank", "valid", "invalid", "in-range",
        "out-of-range", "user-valid", "user-invalid",
    ];
    if STATES.iter().any(|state| selector_has_state(sel, state)) {
        return true;
    }
    // Keep the conservative value-state path for positional functions.
    sel.parts.iter().any(|part| match part {
        SelectorPart::Nth { of_type: false, .. } => true,
        SelectorPart::NthFiltered { .. } => true,
        SelectorPart::PseudoClass(name) => {
            name.starts_with("nth-child(") || name.starts_with("nth-last-child(")
        }
        SelectorPart::Not(inner) => selector_has_value_state(inner),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) => {
            list.iter().any(selector_has_value_state)
        }
        _ => false,
    })
}

fn selector_is_sibling_sensitive(sel: &CssSelector) -> bool {
    #[cfg(test)]
    SIBLING_CLASSIFICATIONS.with(|count| count.set(count.get() + 1));
    parts_are_sibling_sensitive(&sel.parts)
}

// Sharing keys contain the complete attributes and native selector state of
// childless nodes. Logical combinations of those inputs need no tree context.
fn selector_needs_sharing_context(selector: &CssSelector) -> bool {
    selector.parts.iter().any(|part| match part {
        SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
        | SelectorPart::Universal | SelectorPart::Attribute { .. } => false,
        SelectorPart::Not(inner) => selector_needs_sharing_context(inner),
        SelectorPart::Is(list) | SelectorPart::Where(list) =>
            list.iter().any(selector_needs_sharing_context),
        SelectorPart::PseudoClass(name) => !matches!(name.as_str(),
            "empty" | "visited" | "modal" | "popover-open"
            | "checked" | "indeterminate" | "autofill" | "focus" | "focus-visible"),
        _ => true,
    })
}

pub(super) fn parts_are_sibling_sensitive(parts: &[SelectorPart]) -> bool {
    parts.iter().any(|part| match part {
        SelectorPart::Nth { .. } => true,
        SelectorPart::NthFiltered { .. } => true,
        SelectorPart::Not(inner) => selector_is_sibling_sensitive(inner),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
            list.iter().any(selector_is_sibling_sensitive),
        SelectorPart::Combinator(c) => {
            matches!(c, Combinator::AdjacentSibling | Combinator::GeneralSibling)
        }
        SelectorPart::PseudoClass(pc) => {
            let name = pc.split('(').next().unwrap_or(pc);
            matches!(
                name,
                "first-child"
                    | "default"
                    | "last-child"
                    | "only-child"
                    | "first-of-type"
                    | "last-of-type"
                    | "only-of-type"
                    | "nth-child"
                    | "nth-last-child"
                    | "nth-of-type"
                    | "nth-last-of-type"
            )
        }
        _ => false,
    })
}

pub(crate) fn selector_part_contains_has(part: &SelectorPart) -> bool {
    match part {
        SelectorPart::Has(_) => true,
        SelectorPart::Not(selector) => selector.parts.iter().any(selector_part_contains_has),
        SelectorPart::Is(selectors) | SelectorPart::Where(selectors)
            | SelectorPart::NthFiltered { selectors, .. } => selectors
            .iter()
            .any(|selector| selector.parts.iter().any(selector_part_contains_has)),
        _ => false,
    }
}

/// Key extracted from the rightmost simple selector of a rule.
enum SelectorKey {
    Id(String),
    Class(String),
    Tag(String),
    Universal,
}

/// Extract key selectors from ALL selectors in a rule (handles comma-separated selectors).
/// Positive functional alternatives may produce several necessary subject keys.
fn rule_key_selectors(rule: &CssRule) -> Vec<SelectorKey> {
    rule.selectors.iter().flat_map(subject_selector_keys).collect()
}

fn subject_selector_keys(sel: &CssSelector) -> Vec<SelectorKey> {
    // Stop at the rightmost combinator: ancestor keys do not constrain the subject.
    let mut best_id = None;
    let mut best_class = None;
    let mut best_tag = None;
    for part in sel.parts.iter().rev() {
        match part {
            SelectorPart::Combinator(_) => break,
            SelectorPart::Id(s) => {
                best_id = Some(s.clone());
                break;
            }
            SelectorPart::Class(s) => {
                if best_class.is_none() {
                    best_class = Some(s.clone());
                }
            }
            SelectorPart::Tag(t) if t != "*" => {
                if best_tag.is_none() {
                    best_tag = Some(t.to_ascii_lowercase());
                }
            }
            _ => {}
        }
    }
    if let Some(id) = best_id {
        return vec![SelectorKey::Id(id)];
    } else if let Some(cls) = best_class {
        return vec![SelectorKey::Class(cls)];
    } else if let Some(tag) = best_tag {
        return vec![SelectorKey::Tag(tag)];
    }

    // A positive function constrains this subject only if every alternative
    // has a necessary key. Negation and relational descendants do not.
    for part in sel.parts.iter().rev() {
        match part {
            SelectorPart::Combinator(_) => break,
            SelectorPart::Is(branches) | SelectorPart::Where(branches) => {
                let mut alternatives = Vec::new();
                for branch in branches {
                    let keys = subject_selector_keys(branch);
                    if keys.iter().any(|key| matches!(key, SelectorKey::Universal)) {
                        alternatives.clear();
                        break;
                    }
                    alternatives.extend(keys);
                }
                if !alternatives.is_empty() {
                    return alternatives;
                }
            }
            _ => {}
        }
    }
    vec![SelectorKey::Universal]
}

#[cfg(test)]
mod root_variable_preparation_tests {
    use super::*;

    struct ReuseGuard(bool);
    impl Drop for ReuseGuard {
        fn drop(&mut self) { ROOT_VARIABLE_REUSE_DISABLED.with(|flag| flag.set(self.0)); }
    }

    fn with_reuse<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        let _guard = ReuseGuard(ROOT_VARIABLE_REUSE_DISABLED.with(|flag| flag.replace(!enabled)));
        run()
    }

    fn resolve_exact(sheet: &mut Stylesheet, width: f32, expected_work: [usize; 2]) {
        let mut oracle = sheet.clone_for_cascade_source();
        with_reuse(false, || oracle.resolve_variables_for_viewport(width, 400.0));
        ROOT_VARIABLE_WORK.with(|work| work.set([0; 2]));
        ROOT_VARIABLE_ELIGIBILITY_VISITS.with(|visits| visits.set(0));
        sheet.resolve_variables_for_viewport(width, 400.0);
        assert_eq!(sheet.variables, oracle.variables);
        assert_eq!(ROOT_VARIABLE_WORK.with(|work| work.get()), expected_work);
        assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.with(|visits| visits.get()), sheet.rules.len(),
            "exactly one eligibility scan, including cold and rejected preparations");
    }

    #[test]
    fn root_variable_preparation_repeated_setup_and_worker_sources_skip_work() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(":root{--base:12px;--size:var(--base);--label:neutral}.item{padding:var(--size)}");
        resolve_exact(&mut sheet, 400.0, [2, 1]);
        let preparation = sheet.root_variable_preparation.clone().unwrap();
        for width in [450.0, 600.0, 400.0] { resolve_exact(&mut sheet, width, [0, 0]); }
        for mut worker in [sheet.clone(), sheet.clone_for_cascade_source(), sheet.clone_for_cascade_worker()] {
            assert!(Arc::ptr_eq(&preparation, worker.root_variable_preparation.as_ref().unwrap()));
            resolve_exact(&mut worker, 500.0, [0, 0]);
        }
        assert!(Arc::ptr_eq(&preparation, sheet.root_variable_preparation.as_ref().unwrap()));
    }

    #[test]
    fn root_variable_preparation_source_cow_order_and_eligibility_are_authenticated() {
        let mut base = Stylesheet::default();
        base.parse_and_add(":root{--value:first}:root{--value:last}.item{--value:excluded}");
        resolve_exact(&mut base, 400.0, [2, 1]);
        let edits: &[fn(&mut Stylesheet)] = &[
            |sheet| { sheet.rules[0].declarations.insert("--value".into(), "changed".into()); },
            |sheet| { sheet.rules[0].important_declarations.insert("--value".into(), "important".into()); },
            |sheet| { sheet.rules[0].specificity += 1; },
            |sheet| { sheet.rules.swap(0, 1); },
            |sheet| { sheet.rules[0].original_selector = ".excluded".into(); },
            |sheet| { sheet.rules[2].original_selector = ":root".into(); },
            |sheet| { sheet.rules.remove(0); },
        ];
        for edit in edits {
            let mut changed = base.clone();
            edit(&mut changed);
            resolve_exact(&mut changed, 400.0, [2, 1]);
            resolve_exact(&mut changed, 400.0, [0, 0]);
            assert_eq!(base.variables["--value"], "last", "COW edit must not mutate original output");
        }
    }

    #[test]
    fn root_variable_preparation_media_and_conditional_layers_match_canonical() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@media(min-width:700px){@layer b,a;} @layer a,b;
            @layer a{:root{--value:one}} @layer b{:root{--value:two}}
            @media(min-width:700px){:root{--wide:yes}}");
        resolve_exact(&mut sheet, 400.0, [2, 1]);
        let narrow = sheet.variables.clone();
        resolve_exact(&mut sheet, 500.0, [0, 0]);
        resolve_exact(&mut sheet, 800.0, [2, 1]);
        assert_ne!(sheet.variables["--value"], narrow["--value"], "layer ordering must actually change");
        assert_eq!(sheet.variables["--wide"], "yes");
        resolve_exact(&mut sheet, 900.0, [0, 0]);
        resolve_exact(&mut sheet, 400.0, [2, 1]);
        assert_eq!(sheet.variables, narrow);

        let mut layers = Stylesheet::default();
        layers.parse_and_add("@media(min-width:700px){@layer b,a;} @layer a,b;
            @layer a{:root{--value:one}} @layer b{:root{--value:two}}");
        resolve_exact(&mut layers, 400.0, [2, 1]);
        let narrow = layers.variables.clone();
        resolve_exact(&mut layers, 800.0, [2, 1]);
        assert_ne!(layers.variables, narrow, "same eligible rules, changed conditional layer ranks");

        let mut resolution = Stylesheet::default();
        resolution.parse_and_add(":root{--value:one}@media(min-resolution:2dppx){:root{--value:two}}");
        resolution.set_media_environment(400.0, 400.0, 1.0);
        resolve_exact(&mut resolution, 400.0, [2, 1]);
        assert_eq!(resolution.variables["--value"], "one");
        resolution.set_media_environment(400.0, 400.0, 2.0);
        resolve_exact(&mut resolution, 400.0, [2, 1]);
        assert_eq!(resolution.variables["--value"], "two");
        resolve_exact(&mut resolution, 500.0, [0, 0]);

        let mut unknown = Stylesheet::default();
        unknown.parse_and_add("@media(min-width:700px){:root{--wide:yes}}");
        resolve_exact(&mut unknown, 400.0, [2, 1]);
        assert!(unknown.variables.is_empty());
        resolve_exact(&mut unknown, 0.0, [2, 1]);
        assert_eq!(unknown.variables["--wide"], "yes");
        resolve_exact(&mut unknown, -1.0, [0, 0]);
    }

    #[test]
    fn root_variable_preparation_output_tampering_cycles_and_origin_match_canonical() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(":root{--origin:ua!important;--rollback:ua}");
        sheet.parse_and_add_author("@layer a,b;@layer a{:root{--rollback:base}}
            @layer b{:root{--rollback:revert-layer}}
            :root{--origin:author!important;--a:var(--b);--b:var(--a);--fallback:var(--a,safe)}");
        resolve_exact(&mut sheet, 400.0, [2, 1]);
        assert_eq!(sheet.variables["--origin"], "ua");
        assert_eq!(sheet.variables["--rollback"], "base");
        assert_eq!(sheet.variables["--fallback"], "safe");
        assert!(!sheet.variables.contains_key("--a"));
        let canonical = sheet.variables.clone();
        for tamper in 0..3 {
            match tamper {
                0 => { sheet.variables.insert("--extra".into(), "injected".into()); }
                1 => { sheet.variables.insert("--origin".into(), "wrong".into()); }
                _ => { sheet.variables.remove("--origin"); }
            }
            resolve_exact(&mut sheet, 400.0, [2, 1]);
            assert_eq!(sheet.variables, canonical);
            resolve_exact(&mut sheet, 400.0, [0, 0]);
        }
        sheet.rules[0].declarations.insert("--rollback".into(), "initial".into());
        resolve_exact(&mut sheet, 400.0, [2, 1]);
    }

    #[test]
    fn root_variable_preparation_oversize_keeps_canonical_fallback() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(":root{--value:neutral}");
        for _ in 0..MAX_ROOT_VARIABLE_RULES { sheet.rules.push(sheet.rules[0].clone()); }
        for _ in 0..2 {
            resolve_exact(&mut sheet, 400.0, [2, 1]);
            assert!(sheet.root_variable_preparation.is_none());
        }
        let mut large = Stylesheet::default();
        large.parse_and_add(":root{--value:neutral}");
        large.rules[0].declarations.insert("--value".into(), "x".repeat(MAX_ROOT_VARIABLE_BYTES + 1));
        resolve_exact(&mut large, 400.0, [2, 1]);
        assert!(large.root_variable_preparation.is_none());
        let mut many = Stylesheet::default();
        many.parse_and_add(":root{--value:neutral}");
        for _ in 0..MAX_ROOT_VARIABLE_DECLARATIONS {
            many.rules[0].declarations.append_source("color".into(), "red".into());
        }
        resolve_exact(&mut many, 400.0, [2, 1]);
        assert!(many.root_variable_preparation.is_none());
    }

    #[test]
    fn root_variable_preparation_styles_geometry_pixels_dpr_1_2_exact() {
        fn exact_nodes(actual: &WebCore, expected: &WebCore) {
            assert_eq!(actual.node_id, expected.node_id);
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "style node={}", actual.node_id);
            let geometry = |node: &WebCore| {
                let a = node.layout.border_rect;
                let b = node.layout.content_rect;
                let c = node.layout.padding_rect;
                let d = node.layout.margin_rect;
                [a.x, a.y, a.w, a.h, b.x, b.y, b.w, b.h,
                    c.x, c.y, c.w, c.h, d.x, d.y, d.w, d.h].map(f32::to_bits)
            };
            assert_eq!(geometry(actual), geometry(expected), "geometry node={}", actual.node_id);
            assert_eq!(actual.layout.box_fragments.len(), expected.layout.box_fragments.len());
            for (a, b) in actual.layout.box_fragments.iter().zip(&expected.layout.box_fragments) {
                assert_eq!([a.x, a.y, a.w, a.h].map(f32::to_bits), [b.x, b.y, b.w, b.h].map(f32::to_bits));
            }
            assert_eq!(actual.layout.line_cache.len(), expected.layout.line_cache.len());
            for (a, b) in actual.layout.line_cache.iter().zip(&expected.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
                assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                    a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                    [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                    b.extra_space_per_word, b.text_x_offset].map(f32::to_bits));
                assert_eq!(a.char_x.len(), b.char_x.len());
                for (a, b) in a.char_x.iter().zip(&b.char_x) { assert_eq!(a.to_bits(), b.to_bits()); }
            }
            assert_eq!(actual.children.len(), expected.children.len());
            for (a, b) in actual.children.iter().zip(&expected.children) { exact_nodes(a, b); }
        }
        let source = crate::parse_html(r#"<style>
            @media(min-width:700px){@layer b,a;} @layer a,b;
            @layer a{:root{--ink:red;--gap:3px}} @layer b{:root{--ink:blue;--gap:7px}}
            :root{--size:var(--gap);--a:var(--b);--b:var(--a)}
            body{margin:0;background:white} main{width:100px;height:30px;padding:var(--size);background:var(--ink)}
            main::before{content:'neutral';color:var(--ink)}
            </style><main id=probe></main>"#);
        for scale in [1.0, 2.0] {
            let run = |enabled| with_reuse(enabled, || {
                let mut doc = source.clone();
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 200.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                let mut results = Vec::new();
                for width in [400.0, 500.0, 800.0, 400.0] {
                    doc.stylesheet.set_media_environment(width, 200.0, scale);
                    doc.stylesheet.resolve_variables_for_viewport(width, 200.0);
                    doc.style_dirty = true;
                    engine.layout(&mut doc, width);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    results.push((doc.root.clone(), pixels.data().to_vec()));
                }
                results
            });
            let actual = run(true);
            let expected = run(false);
            for ((root, pixels), (oracle, oracle_pixels)) in actual.iter().zip(&expected) {
                exact_nodes(root, oracle);
                assert_eq!(pixels.len(), oracle_pixels.len());
                assert!(pixels == oracle_pixels, "pixel firstdiff={:?} DPR={scale}",
                    pixels.iter().zip(oracle_pixels).position(|(a, b)| a != b));
            }
            let probe = source.get_element_by_id("probe").unwrap();
            fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
                if node.node_id == id { return Some(node); }
                node.children.iter().find_map(|child| find(child, id))
            }
            assert_ne!(find(&actual[0].0, probe).unwrap().style.background_color,
                find(&actual[2].0, probe).unwrap().style.background_color,
                "media/layer transition must affect actual styles");
            assert!(actual[0].1 == actual[3].1, "return to original viewport must restore exact pixels");
        }
    }
}

#[cfg(test)]
mod index_tests {
    use super::{CANDIDATE_SEEN, SIBLING_CLASSIFICATIONS, Stylesheet, selector_is_sibling_sensitive};
    use crate::css::{apply_cascade, apply_cascade_vp};
    use crate::types::{Color, CssLength, CssValue, WebCore};
    use super::super::selector::SelectorPart;
    use std::sync::Arc;

    #[test]
    fn media_resolution_parallel_snapshots_follow_each_sheet_environment() {
        let doc = crate::parse_html("<!doctype html><div class=target>x</div>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@media (min-resolution:2dppx){.target{color:red}.target:hover{color:green}}");
        sheet.rebuild_index();
        let empty = std::collections::HashSet::new();
        for dpr in [1.0, 2.0, 1.0] {
            sheet.set_media_environment(320.0, 240.0, dpr);
            let prepared = crate::css::prepare_cascade_match(&doc.root, &sheet, 320.0, 240.0, None, false);
            let matches = prepared.matches(0, false, &empty, &empty, &empty, 0, "");
            assert_eq!(matches.values().map(|sets| sets.matched.len()).sum::<usize>(),
                if dpr == 2.0 { 1 } else { 0 });
            let probe = sheet.hover_state_subset();
            assert_eq!(probe.device_pixel_ratio(), dpr);
            assert_eq!(probe.media_matches(&probe.rules[0].media_condition, 320.0, 240.0), dpr == 2.0);
        }
    }

    fn assert_probe_matches_compiled_reference(probe: &Stylesheet) {
        let mut reference = Stylesheet::default();
        reference.layer_order = probe.layer_order.clone();
        reference.layer_declarations = probe.layer_declarations.clone();
        reference.layer_viewport = probe.layer_viewport;
        for rule in &probe.rules {
            assert!(rule.compiled_decls.is_empty() && rule.compiled_important.is_empty());
            reference.add_rule(rule.clone());
        }
        reference.rebuild_index();
        let doc = crate::parse_html(
            "<section class=owner id=owner><input id=edit><span class=target id=target>Text</span></section>",
        );
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        for id in [0, edit, target] {
            let chain = crate::css::build_hover_chain(&doc.root, id);
            let matches = |sheet: &Stylesheet| {
                crate::css::cascade_parallel::prepare_cascade_match(
                    &doc.root, sheet, 400.0, 300.0, None, false,
                ).matches(id, true, &chain, &chain, &chain, target, "https://example.test/")
            };
            let actual = matches(probe);
            let expected = matches(&reference);
            assert_eq!(actual.len(), expected.len());
            for (node, sets) in &expected {
                assert!(crate::css::cascade_incremental::match_sets_equal(sets, &actual[node]));
            }
        }
        assert!(reference.rules.iter().any(|rule|
            !rule.compiled_decls.is_empty() || !rule.compiled_important.is_empty()));
    }

    #[test]
    fn matching_only_state_subsets_keep_scopes_nested_states_and_rule_tiers() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            "@layer states{.owner .target:hover{color:red;background:blue!important}}\
             .owner:has(input:is(:hover,:focus)) .target{outline:2px solid green}\
             @scope (.owner:hover) to (.limit:hover){.target{color:purple}}\
             @scope (.owner:focus-within){input:focus::before{content:'Badge'}}\
             input:checked{color:green!important}.unrelated{color:black}",
        );
        sheet.rebuild_index();
        let hover = sheet.hover_state_subset();
        assert_eq!(hover.rules.len(), 3);
        assert_probe_matches_compiled_reference(&hover);
        for state in super::NativeSelectorState::ALL {
            let probe = sheet.native_state_subset(state);
            if !probe.rules.is_empty() {
                assert_probe_matches_compiled_reference(&probe);
            }
        }
        assert!(sheet.rules.iter().any(|rule| !rule.compiled_decls.is_empty()));
    }

    #[test]
    fn cached_hover_subset_reuses_preparation_and_observes_live_rule_edits() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:hover{color:red}.unrelated{color:black}");
        sheet.rebuild_index();
        let first = sheet.cached_hover_state_subset();
        let second = sheet.cached_hover_state_subset();
        assert!(Arc::ptr_eq(&first, &second));
        assert_probe_matches_compiled_reference(&second);
        sheet.rules[0].declarations.insert("color".into(), "blue".into());
        let changed = sheet.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_eq!(changed.rules[0].declarations.get("color").map(String::as_str), Some("blue"));
        assert_probe_matches_compiled_reference(&changed);
        let mut replacement = Stylesheet::default();
        replacement.parse_and_add_author(".plain{color:red}@scope (.owner:hover){.child{color:green}}");
        sheet.rules[0] = replacement.rules.remove(0);
        sheet.rules[1] = replacement.rules.remove(0);
        let scoped = sheet.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&changed, &scoped));
        assert_probe_matches_compiled_reference(&scoped);
        assert!(Arc::ptr_eq(&scoped, &sheet.cached_hover_state_subset()));
    }

    #[test]
    fn cached_hover_subset_observes_layer_media_and_cross_document_inputs() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@layer controls{.target:hover{color:red!important}}");
        sheet.set_media_environment(400.0, 300.0, 1.0);
        sheet.rebuild_index();
        let first = sheet.cached_hover_state_subset();
        sheet.set_media_environment(800.0, 600.0, 2.0);
        let changed = sheet.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_probe_matches_compiled_reference(&changed);
        let mut other = Stylesheet::default();
        other.parse_and_add_author(".target:hover{color:purple}");
        other.rebuild_index();
        let different = other.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&changed, &different));
        assert_probe_matches_compiled_reference(&different);
        let original = sheet.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&different, &original));
        assert_probe_matches_compiled_reference(&original);
    }

    #[test]
    fn cached_hover_subset_keeps_parent_child_working_set_and_bounds_retention() {
        super::HOVER_SUBSET.with(|cache| cache.borrow_mut().clear());
        let sheet = |name: &str| {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(".{name}:hover{{color:red}}"));
            sheet.rebuild_index();
            sheet
        };
        let mut parent = sheet("parent");
        let child = sheet("child");
        let original = parent.cached_hover_state_subset();
        let nested = child.cached_hover_state_subset();
        for _ in 0..8 {
            assert!(Arc::ptr_eq(&original, &parent.cached_hover_state_subset()));
            assert!(Arc::ptr_eq(&nested, &child.cached_hover_state_subset()));
        }
        parent.rules[0].declarations.insert("color".into(), "blue".into());
        let updated = parent.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&original, &updated));
        assert_eq!(updated.rules[0].declarations.get("color").map(String::as_str), Some("blue"));
        assert_probe_matches_compiled_reference(&updated);
        for index in 0..10 { sheet(&format!("other{index}")).cached_hover_state_subset(); }
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 4);
            assert!(cache.iter().map(|entry| entry.0.len()).sum::<usize>() <= 8192);
        });
        assert!(!Arc::ptr_eq(&original, &parent.cached_hover_state_subset()));
    }

    #[test]
    fn cached_hover_subset_ignores_compiled_only_changes() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:hover{color:red!important}");
        sheet.rebuild_index();
        let first = sheet.cached_hover_state_subset();
        sheet.rules[0].compiled_decls.clear();
        sheet.rules[0].compiled_important.clear();
        assert!(Arc::ptr_eq(&first, &sheet.cached_hover_state_subset()));
    }

    fn hover_lru_sheet(color: &str, rules: usize) -> Stylesheet {
        let mut prototype = Stylesheet::default();
        prototype.parse_and_add_author(&format!(
            ".owner > .target:nth-child(2):hover{{color:{color}}}"));
        let rule = prototype.rules.remove(0);
        let mut sheet = Stylesheet::default();
        for _ in 0..rules { sheet.add_rule(rule.clone()); }
        sheet.set_media_environment(400.0, 300.0, 1.0);
        sheet.rebuild_index();
        sheet
    }

    fn assert_hover_lru_fresh_subset(source: &Stylesheet, cached: &Stylesheet) {
        let fresh = source.hover_state_subset();
        assert_eq!(cached.rules.len(), fresh.rules.len());
        assert_eq!(cached.layer_order, fresh.layer_order);
        assert_eq!(cached.layer_declarations, fresh.layer_declarations);
        assert_eq!(cached.layer_viewport, fresh.layer_viewport);
        assert_eq!(cached.media_device_pixel_ratio, fresh.media_device_pixel_ratio);
        for (actual, expected) in cached.rules.iter().zip(&fresh.rules) {
            assert!(Stylesheet::probe_rule_matches(actual, expected));
            assert!(actual.compiled_decls.is_empty() && actual.compiled_important.is_empty());
        }
        let doc = crate::parse_html(
            "<section class=owner><input id=edit><span id=target class=target></span></section>");
        let edit = doc.get_element_by_id("edit").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        for id in [0, edit, target] {
            let chain = crate::css::build_hover_chain(&doc.root, id);
            let matches = |sheet: &Stylesheet| {
                crate::css::cascade_parallel::prepare_cascade_match(
                    &doc.root, sheet, 400.0, 300.0, None, false,
                ).matches(id, true, &chain, &chain, &chain, target, "https://example.test/")
            };
            let actual = matches(cached);
            let expected = matches(&fresh);
            assert_eq!(actual.len(), expected.len());
            for (node, sets) in expected {
                assert!(crate::css::cascade_incremental::match_sets_equal(&sets, &actual[&node]));
            }
        }
    }

    #[test]
    fn cached_hover_subset_lru_four_documents_have_zero_rebuilds_after_warmup() {
        super::HOVER_SUBSET.with(|cache| cache.borrow_mut().clear());
        let sheets = ["red", "blue", "green", "purple"].map(|color| hover_lru_sheet(color, 2));
        let retained: Vec<_> = sheets.iter().map(Stylesheet::cached_hover_state_subset).collect();
        let mut lookups = 0;
        let mut rebuilds = 0;
        for _ in 0..16 {
            for (source, original) in sheets.iter().zip(&retained) {
                let cached = source.cached_hover_state_subset();
                lookups += 1;
                // Every rebuild allocates a fresh Arc; retaining the original
                // prevents allocation-address reuse from hiding a miss.
                rebuilds += usize::from(!Arc::ptr_eq(original, &cached));
                assert_hover_lru_fresh_subset(source, &cached);
            }
        }
        assert_eq!(lookups, 64);
        assert_eq!(rebuilds, 0);
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 4);
            assert_eq!(cache.iter().map(|entry| entry.0.len()).sum::<usize>(), 8);
        });
    }

    #[test]
    fn cached_hover_subset_lru_fifth_document_evicts_least_recent_not_parent() {
        super::HOVER_SUBSET.with(|cache| cache.borrow_mut().clear());
        let sheets = ["red", "blue", "green", "purple", "orange"]
            .map(|color| hover_lru_sheet(color, 1));
        let retained: Vec<_> = sheets[..4].iter().map(Stylesheet::cached_hover_state_subset).collect();
        assert!(Arc::ptr_eq(&retained[0], &sheets[0].cached_hover_state_subset()));
        let fifth = sheets[4].cached_hover_state_subset();
        assert_hover_lru_fresh_subset(&sheets[4], &fifth);
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 4);
            for index in [0, 2, 3] {
                assert!(cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &retained[index])));
            }
            assert!(!cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &retained[1])));
        });
        for index in [0, 2, 3] {
            let cached = sheets[index].cached_hover_state_subset();
            assert!(Arc::ptr_eq(&retained[index], &cached));
            assert_hover_lru_fresh_subset(&sheets[index], &cached);
        }
        let rebuilt = sheets[1].cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&retained[1], &rebuilt));
        assert_hover_lru_fresh_subset(&sheets[1], &rebuilt);
    }

    #[test]
    fn cached_hover_subset_lru_total_rule_budget_and_oversized_miss_are_exact() {
        super::HOVER_SUBSET.with(|cache| cache.borrow_mut().clear());
        let sheets = ["red", "blue", "green", "purple"]
            .map(|color| hover_lru_sheet(color, 2048));
        let retained: Vec<_> = sheets.iter().map(Stylesheet::cached_hover_state_subset).collect();
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 4);
            assert_eq!(cache.iter().map(|entry| entry.0.len()).sum::<usize>(), 8192);
        });
        assert!(Arc::ptr_eq(&retained[0], &sheets[0].cached_hover_state_subset()));
        let extra = hover_lru_sheet("orange", 1);
        let extra_cached = extra.cached_hover_state_subset();
        assert_hover_lru_fresh_subset(&extra, &extra_cached);
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 4);
            assert_eq!(cache.iter().map(|entry| entry.0.len()).sum::<usize>(), 6145);
            assert!(!cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &retained[1])));
        });
        // Exceed only the rule budget, not the four-entry limit.
        super::HOVER_SUBSET.with(|cache| cache.borrow_mut().clear());
        let pair = ["navy", "teal"].map(|color| hover_lru_sheet(color, 4096));
        let pair_cached: Vec<_> = pair.iter().map(Stylesheet::cached_hover_state_subset).collect();
        let extra_cached = extra.cached_hover_state_subset();
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 2);
            assert_eq!(cache.iter().map(|entry| entry.0.len()).sum::<usize>(), 4097);
            assert!(!cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &pair_cached[0])));
            assert!(cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &pair_cached[1])));
            assert!(cache.iter().any(|entry| Arc::ptr_eq(&entry.1, &extra_cached)));
        });
        assert_hover_lru_fresh_subset(&pair[1], &pair_cached[1]);
        let fills_budget = hover_lru_sheet("black", 8192);
        let full = fills_budget.cached_hover_state_subset();
        assert_hover_lru_fresh_subset(&fills_budget, &full);
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 1);
            assert_eq!(cache[0].0.len(), 8192);
            assert!(Arc::ptr_eq(&cache[0].1, &full));
        });
        let oversized = hover_lru_sheet("pink", 8193);
        let first = oversized.cached_hover_state_subset();
        let second = oversized.cached_hover_state_subset();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_hover_lru_fresh_subset(&oversized, &second);
        super::HOVER_SUBSET.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.len(), 1);
            assert_eq!(cache[0].0.len(), 8192);
            assert!(Arc::ptr_eq(&cache[0].1, &full));
        });
        assert!(Arc::ptr_eq(&full, &fills_budget.cached_hover_state_subset()));
    }

    #[test]
    #[ignore = "manual preparation-cache performance comparison"]
    fn cached_hover_subset_preparation_benchmark() {
        let mut sheet = Stylesheet::default();
        let mut css = String::new();
        for index in 0..3500 {
            use std::fmt::Write;
            let state = if index % 4 == 0 { ":hover" } else { "" };
            writeln!(css, ".item-{index}{state}{{color:red;background-color:blue;padding:2px;border-radius:4px}}").unwrap();
        }
        sheet.parse_and_add_author(&css);
        sheet.rebuild_index();
        let expected = sheet.cached_hover_state_subset();
        let iterations = 100;
        for round in 0..3 {
            let start = std::time::Instant::now();
            for _ in 0..iterations {
                std::hint::black_box(sheet.hover_state_subset());
            }
            let uncached = start.elapsed();
            let start = std::time::Instant::now();
            for _ in 0..iterations {
                let cached = sheet.cached_hover_state_subset();
                assert!(Arc::ptr_eq(&expected, &cached));
                std::hint::black_box(cached);
            }
            eprintln!("hover preparation round {round}: uncached={uncached:?}, cached={:?}", start.elapsed());
        }
    }

    #[test]
    fn hover_probe_subset_reads_direct_same_count_mutations_without_index_invalidation() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:hover{color:red}.unrelated{color:black}");
        sheet.rebuild_index();
        assert_eq!(sheet.hover_state_subset().rules.len(), 1);
        let mut replacement = Stylesheet::default();
        replacement.parse_and_add_author(
            "@scope (.owner:hover){input{color:blue!important}}.target{color:green}",
        );
        sheet.rules[0] = replacement.rules.remove(0);
        sheet.rules[1] = replacement.rules.remove(0);
        let probe = sheet.hover_state_subset();
        assert_eq!(probe.rules.len(), 1);
        assert!(probe.rules[0].scope_selector.is_some() || !probe.rules[0].scopes.is_empty());
        assert_probe_matches_compiled_reference(&probe);
        sheet.rules[0].scope_selector = None;
        sheet.rules[0].scope_limit_selector = None;
        sheet.rules[0].scopes.clear();
        assert!(sheet.hover_state_subset().rules.is_empty());
        let mut replacement = Stylesheet::default();
        replacement.parse_and_add_author(".target:hover{color:purple}");
        sheet.rules[1] = replacement.rules.remove(0);
        let probe = sheet.hover_state_subset();
        assert_eq!(probe.rules.len(), 1);
        assert_eq!(probe.rules[0].original_selector, ".target:hover");
        assert_probe_matches_compiled_reference(&probe);
    }

    #[test]
    fn hover_probe_subset_tracks_cssom_delete_insert_at_equal_rule_count() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".target:hover{color:red}.unrelated{color:black}");
        sheet.rebuild_index();
        sheet.delete_rule(0).unwrap();
        sheet.insert_author_rule(".owner:hover > input{color:blue!important}", 1).unwrap();
        let probe = sheet.hover_state_subset();
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(probe.rules.len(), 1);
        assert_eq!(probe.rules[0].original_selector, ".owner:hover > input");
        assert_probe_matches_compiled_reference(&probe);
    }

    #[test]
    fn positive_function_subject_keys_union_nested_branches_without_ancestor_keys() {
        for selector in [
            ":is(.one,#two):hover",
            ":where(:is(.one,#two):not(.excluded):hover)",
            ":is(.owner > .one,#two):hover",
            ":where(*):is(.one,#two):hover",
            ".unused:hover,:where(.one,#two):hover",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
            sheet.rebuild_index();
            assert_eq!(sheet.rules.len(), crate::css::parser::split_selectors(selector).len(), "{selector}");
            let mut candidates = Vec::new();
            for (id, classes, expected) in [
                (None, "one", true), (Some("two"), "", true),
                (None, "owner", false), (None, "unrelated", false),
            ] {
                sheet.candidate_rules("span", id, classes.split_ascii_whitespace(), &mut candidates);
                assert_eq!(!candidates.is_empty(), expected, "{selector} id={id:?} class={classes}");
            }
        }
    }

    #[test]
    fn unkeyed_function_branches_negation_and_relational_keys_remain_universal() {
        for selector in [
            ":is(.one,*):hover", ":where(.one,:hover)",
            ":is(:where(.one,*),#two):hover",
            ":is(.owner > *,#two):hover",
            ":not(.one):hover", ":has(.one:hover)",
            ":is(.owner) *:hover", ".one:hover,*:hover",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector}{{color:red}}"));
            sheet.rebuild_index();
            assert_eq!(sheet.rules.len(), crate::css::parser::split_selectors(selector).len(), "{selector}");
            let mut candidates = Vec::new();
            sheet.candidate_rules("span", None, "unrelated".split_whitespace(), &mut candidates);
            let expected = if selector == ".one:hover,*:hover" { vec![1] } else { vec![0] };
            assert_eq!(candidates, expected, "{selector}");
        }
    }

    #[test]
    fn function_subject_index_matches_universal_reference_in_all_match_buckets() {
        let doc = crate::parse_html("<section class=owner><input id=edit><span class=one id=first>One</span><span id=two>Two</span><span class=unrelated>Other</span></section><p>Outside</p>");
        let first = doc.get_element_by_id("first").unwrap();
        let two = doc.get_element_by_id("two").unwrap();
        for css in [
            ":where(.one,#two):hover{color:red}",
            ":is(:where(.one,#two)):hover::before{content:'hover'}",
            ":is(.owner > .one,#two):hover{color:red}",
            ":where(.one:not(.excluded):hover){color:red}",
            ":is(.one,#two):has(+ .unrelated):hover{color:red}",
            "@scope (.owner){:where(.one,#two):hover{color:red}}",
            ".one:hover,:where(#two):hover{color:red}",
            ":where(.one,*):hover{color:red}",
            ":is(.owner > *,#two):hover{color:red}",
            ":not(.one):hover{color:red}", ":has(.one:hover){color:red}",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            let mut reference = sheet.clone();
            reference.idx_by_id.clear();
            reference.idx_by_class.clear();
            reference.idx_by_tag.clear();
            reference.idx_universal = (0..reference.rules.len()).collect();
            for hovered in [0, first, two] {
                let hover = crate::css::build_hover_chain(&doc.root, hovered);
                let none = std::collections::HashSet::new();
                let probe = |sheet: &Stylesheet, prune| {
                    crate::css::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
                        &doc.root, sheet, 400.0, 300.0, 0, false,
                        &hover, &none, &none, 0, "", None, prune)
                };
                let expected = probe(&reference, false);
                let actual = probe(&sheet, true);
                let empty = crate::css::cascade::MatchSets::default();
                for id in expected.keys().chain(actual.keys()) {
                    assert!(crate::css::cascade_incremental::match_sets_equal(
                        expected.get(id).unwrap_or(&empty), actual.get(id).unwrap_or(&empty)),
                        "{css} hover={hovered} node={id}");
                }
            }
        }
    }

    #[test]
    fn value_state_index_covers_each_state_and_nested_relational_selectors() {
        for state in ["placeholder-shown", "blank", "valid", "invalid", "in-range",
            "out-of-range", "user-valid", "user-invalid"] {
            for selector in [format!("input:{state}"), format!("input:not(:{state})"),
                format!(".form:has(input:{state})"),
                format!("input:{state} + .message"),
                format!(".host:is(:where(:not(:has(input:{state})))) .message")] {
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&format!("{selector} {{ color: red; }}"));
                assert!(!sheet.rules.is_empty(), "{selector}");
                sheet.rebuild_index();
                assert!(sheet.has_value_state_rules, "{selector}");
            }
        }
    }

    #[test]
    fn value_state_index_conservatively_covers_nested_nth_functions() {
        for selector in ["input:nth-child(2)", "input:nth-last-child(2 of :valid)",
            ".host:not(:nth-child(2 of :invalid))",
            ".host:has(input:is(:nth-last-child(1)))",
            ".host:where(:not(:has(input:nth-child(2 of :blank))))"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("{selector} {{ color: red; }}"));
            assert!(!sheet.rules.is_empty(), "{selector}");
            sheet.rebuild_index();
            assert!(sheet.has_value_state_rules, "{selector}");
        }
    }

    #[test]
    fn value_state_index_ignores_unrelated_rules_but_keeps_conditional_dependencies() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            "input[value] { color: red; } input::placeholder { color: gray; } \
             input:hover { color: blue; } input:checked { color: green; } \
             .host:has(input:focus) { color: black; }",
        );
        sheet.rebuild_index();
        assert!(!sheet.has_value_state_rules);
        sheet.parse_and_add_author(
            "@media (min-width: 99999px) { input:invalid { color: red; } }",
        );
        sheet.rebuild_index();
        assert!(sheet.has_value_state_rules);
    }

    #[test]
    fn value_state_index_updates_for_append_insert_delete_and_clone() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("input { color: red; }");
        sheet.rebuild_index();
        assert!(!sheet.has_value_state_rules);
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(".form:has(input:invalid) { color: blue; }");
        sheet.append_fragment(fragment);
        sheet.rebuild_index();
        assert!(sheet.has_value_state_rules);
        assert!(sheet.clone().has_value_state_rules);
        sheet.rebuild_index();
        assert!(sheet.has_value_state_rules);
        sheet.delete_rule(1).unwrap();
        sheet.rebuild_index();
        assert!(!sheet.has_value_state_rules);
        sheet.insert_author_rule("input:placeholder-shown { color: blue; }", 0).unwrap();
        sheet.rebuild_index();
        assert!(sheet.has_value_state_rules);
        sheet.delete_rule(0).unwrap();
        sheet.delete_rule(0).unwrap();
        sheet.rebuild_index();
        assert!(!sheet.has_value_state_rules);
    }

    #[test]
    fn candidate_scratch_retains_high_water_mark_and_handles_generation_wrap() {
        CANDIDATE_SEEN.with_borrow_mut(|scratch| *scratch = (Vec::new(), 0));
        let mut sheet = Stylesheet::default();
        sheet.idx_by_class.insert("high".into(), vec![40000, 40000]);
        sheet.idx_by_class.insert("low".into(), vec![1, 1]);
        let mut candidates = Vec::new();
        sheet.candidate_rules("div", None, ["high"], &mut candidates);
        assert_eq!(candidates, [40000]);
        CANDIDATE_SEEN.with_borrow(|(seen, _)| assert_eq!(seen.len(), 40001));
        for _ in 0..16 {
            sheet.candidate_rules("div", None, ["low"], &mut candidates);
            assert_eq!(candidates, [1]);
            CANDIDATE_SEEN.with_borrow(|(seen, _)| assert_eq!(seen.len(), 40001));
            sheet.candidate_rules("div", None, ["high"], &mut candidates);
            assert_eq!(candidates, [40000]);
        }
        CANDIDATE_SEEN.with_borrow_mut(|(_, generation)| *generation = u32::MAX);
        sheet.candidate_rules("div", None, ["high", "low"], &mut candidates);
        assert_eq!(candidates, [40000, 1]);
    }

    #[test]
    fn class_token_iterator_matches_slice_candidates() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            "div { color: red; } .one { color: blue; } .two { color: green; } \
             #target { color: black; } div.one { color: white; }",
        );
        sheet.rebuild_index();

        let mut from_slice = Vec::new();
        let mut from_iterator = Vec::new();
        sheet.candidate_rules(
            "div",
            Some("target"),
            &["one", "two", "one"],
            &mut from_slice,
        );
        sheet.candidate_rules(
            "div",
            Some("target"),
            "one two one".split_whitespace(),
            &mut from_iterator,
        );
        assert_eq!(from_iterator, from_slice);
    }

    #[test]
    fn sibling_index_aggregate_reuses_each_rule_classification() {
        fn check(sheet: &mut Stylesheet, first: usize, compile: bool) {
            let expected: Vec<_> = sheet.rules.iter().map(|rule|
                rule.selectors.iter().any(selector_is_sibling_sensitive)).collect();
            SIBLING_CLASSIFICATIONS.with(|count| count.set(0));
            for rule in &sheet.rules[first..] {
                let _ = rule.selectors.iter().any(selector_is_sibling_sensitive);
            }
            let once = SIBLING_CLASSIFICATIONS.with(|count| count.replace(0));
            sheet.rebuild_selector_index(compile);
            assert_eq!(SIBLING_CLASSIFICATIONS.with(|count| count.get()), once,
                "aggregate must not classify selectors a second time");
            assert_eq!(sheet.has_sibling_sensitive_rules, expected.iter().any(|&flag| flag));
            for (index, &flag) in expected.iter().enumerate() {
                assert_eq!(sheet.candidate_rules_are_sibling_sensitive(&[index]), flag);
            }
        }

        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            ".a:is(.b, :where(.c:not(.d))) { color: red; } .plain { color: blue; }",
        );
        check(&mut sheet, 0, true);
        assert!(!sheet.has_sibling_sensitive_rules);
        let prefix = sheet.rules.len();
        check(&mut sheet, prefix, true);

        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(
            ".tail:not(.local) { color: green; } \
             .item:is(.local, :where(.item + .item)) { color: red; }",
        );
        sheet.append_fragment(fragment);
        check(&mut sheet, prefix, true);
        assert!(sheet.has_sibling_sensitive_rules);

        let mut probe = sheet.clone_for_cascade_source();
        check(&mut probe, 0, false);
        assert_eq!(probe.idx_rule_flags, sheet.idx_rule_flags);

        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(".last { color: black; }");
        let prefix = sheet.rules.len();
        sheet.append_fragment(fragment);
        check(&mut sheet, prefix, true);
        assert!(sheet.has_sibling_sensitive_rules, "append must retain prefix sensitivity");

        sheet.delete_rule(3).unwrap();
        check(&mut sheet, 0, true);
        assert!(!sheet.has_sibling_sensitive_rules, "deletion must reset the aggregate");
    }

    #[test]
    fn inserted_plain_fragments_recompile_only_new_rules_and_preserve_order() {
        let mut sheet = Stylesheet::default();
        let css: String = (0..1024).map(|index|
            format!(".unused-{index}{{color:red;width:12px;height:14px!important}}"))
            .collect();
        sheet.parse_and_add_author(&css);
        sheet.parse_and_add_author(".item{color:blue;width:17px;height:19px!important}");
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        let original = sheet.rules.clone();
        for (at, css) in [(0, ".item{color:red;width:11px;height:13px!important}"),
            (1, ".item{color:green;width:12px;height:14px!important}")]
        {
            let mut fragment = Stylesheet::default();
            fragment.parse_and_add_author(css);
            sheet.insert_plain_rules_fragment(at, fragment);
        }
        super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
        sheet.rebuild_index();
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()), 2);
        for (rule, original) in sheet.rules[2..].iter().zip(&original) {
            assert!(rule.compiled_decls.shares_preparation(&original.compiled_decls));
            assert!(rule.compiled_important.shares_preparation(&original.compiled_important));
        }
        let mut oracle = sheet.clone_for_cascade_source();
        oracle.rebuild_index();
        assert_eq!(sheet.idx_by_class, oracle.idx_by_class);
        assert_eq!(sheet.idx_universal, oracle.idx_universal);
        assert_eq!(sheet.idx_rule_flags, oracle.idx_rule_flags);
        assert!(sheet.cascade_preparation_is_current());
        let mut actual = WebCore::new("p");
        actual.attributes.insert("class", "item");
        let mut expected = actual.clone();
        apply_cascade(&mut actual, &sheet, None, 16.0);
        apply_cascade(&mut expected, &oracle, None, 16.0);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref());
        assert_eq!(actual.style.color, Color::rgb(0, 0, 255));
        assert_eq!(actual.style.width, CssLength::Px(17.0));
        assert_eq!(actual.style.height, CssLength::Px(19.0));
    }

    #[test]
    fn inserted_plain_fragment_compilation_reuse_rejects_public_cow_and_payload_edits() {
        for mutation in 0..7 {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(".item{width:17px;height:19px!important;color:blue}");
            sheet.rebuild_index();
            let original = sheet.clone();
            let mut fragment = Stylesheet::default();
            fragment.parse_and_add_author(".item{width:3px}");
            sheet.insert_plain_rules_fragment(0, fragment);
            match mutation {
                0 => sheet.rules[1].declarations.insert("width".into(), "21px".into()),
                1 => sheet.rules[1].important_declarations.insert("height".into(), "23px".into()),
                2 => sheet.rules[1].compiled_decls[0].1 = CssValue::Raw("999px".into()),
                3 => sheet.rules[1].compiled_important.clear(),
                4 => sheet.rules[1].has_var_refs = true,
                5 => sheet.rules[1].declarations.insert("width".into(), "17px".into()),
                _ => sheet.rules[1].selectors[0].parts[0] = SelectorPart::Class("changed".into()),
            }
            super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
            sheet.rebuild_index();
            assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()),
                if mutation == 6 { 1 } else { 2 }, "{mutation}");
            assert!(original.cascade_preparation_is_current(), "COW edit leaked: {mutation}");
            let mut oracle = sheet.clone_for_cascade_source();
            oracle.rebuild_index();
            for (actual, expected) in sheet.rules.iter().zip(&oracle.rules) {
                assert_eq!(format!("{:?}", actual.compiled_decls), format!("{:?}", expected.compiled_decls), "{mutation}");
                assert_eq!(format!("{:?}", actual.compiled_important), format!("{:?}", expected.compiled_important), "{mutation}");
                assert_eq!(actual.has_var_refs, expected.has_var_refs, "{mutation}");
            }
            assert_eq!(sheet.idx_by_class, oracle.idx_by_class);
            assert!(sheet.cascade_preparation_is_current());
        }
    }

    #[test]
    fn inserted_plain_fragment_compilation_reuse_preserves_environment_layer_ranks() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@media(min-width:600px){@layer early,late;}@media(max-width:599px){@layer late,early;}@layer early{.item{color:red}}@layer late{.item{color:blue}}@media(min-resolution:2dppx){.item{width:23px}}");
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(".item{height:11px}");
        sheet.insert_plain_rules_fragment(0, fragment);
        for (pass, (width, dpr)) in [(320.0, 2.0), (960.0, 1.0)].into_iter().enumerate() {
            sheet.set_media_environment(width, 480.0, dpr);
            super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.set(0));
            sheet.rebuild_index();
            assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.with(|count| count.get()),
                usize::from(pass == 0));
            let mut oracle = sheet.clone_for_cascade_source();
            oracle.rebuild_index();
            assert_eq!(sheet.rules.iter().map(|rule| rule.layer_rank).collect::<Vec<_>>(),
                oracle.rules.iter().map(|rule| rule.layer_rank).collect::<Vec<_>>());
            let mut actual = WebCore::new("p");
            actual.attributes.insert("class", "item");
            let mut expected = actual.clone();
            apply_cascade_vp(&mut actual, &sheet, None, 16.0, width, 480.0, 0, false);
            apply_cascade_vp(&mut expected, &oracle, None, 16.0, width, 480.0, 0, false);
            assert_eq!(actual.style.as_ref(), expected.style.as_ref());
            assert!(sheet.cascade_preparation_is_current());
        }
    }

    #[test]
    fn streamed_append_indexes_only_new_rules_and_updates_selector_flags() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".base { color: red; }");
        sheet.rebuild_index();
        // Leave the authenticated bucket untouched before exercising append reuse.
        let old_capacity = sheet.idx_by_class["base"].capacity();

        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(
            ".new { color: blue; } .item + .item { color: green; } \
             .host:has(.child) .target { color: purple; } \
             .menu:hover::before { content: 'x'; }",
        );
        sheet.append_fragment(fragment);
        sheet.rebuild_index();

        assert_eq!(sheet.idx_by_class["base"].capacity(), old_capacity);
        assert_eq!(sheet.idx_rule_flags.len(), sheet.rules.len());
        assert!(sheet.has_sibling_sensitive_rules);
        assert!(sheet.has_ancestor_has_rules);
        assert!(sheet.has_hover_descendant_rules);
        let mut candidates = Vec::new();
        sheet.candidate_rules("div", None, &["base"], &mut candidates);
        assert_eq!(candidates.len(), 1);
        sheet.candidate_rules("div", None, &["new"], &mut candidates);
        assert_eq!(candidates.len(), 1);
    }

    #[test]
    fn sharing_context_flags_distinguish_local_inputs_from_tree_dependencies() {
        let local = [
            "[hidden]:not([hidden=until-found i]):not(embed)",
            "[popover]:not(:popover-open)",
            ":is([data-mode=one], .two):where(:not(:checked))",
            ":empty", ":visited", ":modal", ":indeterminate", ":autofill",
            ":focus", ":focus-visible",
        ];
        let contextual = [
            "main i", "i + i", "summary:first-of-type", ":has(span)",
            ":not(main i)", ":is(.two, :has(span))", ":disabled",
            ":read-write", ":dir(rtl)", ":scope", ":focus-within", ":playing",
        ];
        for (selectors, expected) in [(local.as_slice(), false), (contextual.as_slice(), true)] {
            for selector in selectors {
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add_author(&format!("{selector} {{ color: red; }}"));
                sheet.rebuild_index();
                assert_eq!(sheet.rules.len(), 1, "{selector}");
                assert_eq!(sheet.candidate_rules_need_selector_context(&[0]), expected,
                    "{selector}");
            }
        }
        for css in [
            "@scope (.host) { i { color: red; } }",
            "@container (width > 100px) { i { color: red; } }",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(css);
            sheet.rebuild_index();
            assert_eq!(sheet.rules.len(), 1, "{css}");
            assert!(sheet.candidate_rules_need_selector_context(&[0]), "{css}");
        }
    }

    #[test]
    fn streamed_plain_fragments_reuse_keyframe_selection() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@keyframes pulse{to{opacity:.5}}");
        sheet.set_media_environment(800.0, 600.0, 1.0);
        let conditions = sheet.keyframe_conditions.as_ptr();
        let winner = Arc::clone(&sheet.keyframes["pulse"]);
        for css in [".one{color:red}", ".two{width:20px}", ".three{animation:pulse 1s}"] {
            let mut fragment = Stylesheet::default();
            fragment.parse_and_add_author(css);
            sheet.append_fragment(fragment);
            assert_eq!(sheet.keyframe_conditions.as_ptr(), conditions,
                "ordinary fragments must not rebuild keyframe selection");
            assert!(Arc::ptr_eq(&sheet.keyframes["pulse"], &winner));
        }
    }

    #[test]
    fn streamed_keyframe_cache_observes_media_layers_and_new_definitions() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@media(min-width:600px){@layer first,second;@keyframes wide{to{opacity:.8}}}@layer second{@keyframes pulse{to{opacity:.2}}}@layer first{@keyframes pulse{to{opacity:.1}}}");
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert!(!sheet.keyframes.contains_key("wide"));
        let first = Arc::clone(&sheet.keyframe_rules[2].stops);
        let second = Arc::clone(&sheet.keyframe_rules[1].stops);
        assert!(Arc::ptr_eq(&sheet.keyframes["pulse"], &first));
        let mut plain = Stylesheet::default();
        plain.parse_and_add_author(".card{color:red}");
        sheet.append_fragment(plain.clone());
        assert!(Arc::ptr_eq(&sheet.keyframes["pulse"], &first));
        sheet.set_media_environment(800.0, 600.0, 1.0);
        sheet.append_fragment(plain);
        assert!(sheet.keyframes.contains_key("wide"));
        assert!(Arc::ptr_eq(&sheet.keyframes["pulse"], &second));
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author("@keyframes pulse{to{opacity:.9}}");
        let replacement = Arc::clone(&fragment.keyframes["pulse"]);
        sheet.append_fragment(fragment);
        assert!(Arc::ptr_eq(&sheet.keyframes["pulse"], &replacement));
    }

    #[test]
    #[ignore = "manual release benchmark"]
    fn streamed_keyframe_selection_benchmark() {
        let css: String = (0..1000).map(|i|
            format!("@keyframes animation{i}{{from{{opacity:0}}to{{opacity:1}}}}"))
            .collect();
        let mut base = Stylesheet::default();
        base.parse_and_add_author(&css);
        base.set_media_environment(800.0, 600.0, 1.0);
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author(".card{color:red}");
        let mut forced = Vec::new();
        let mut cached = Vec::new();
        for trial in 0..10 {
            for reuse in if trial % 2 == 0 { [false, true] } else { [true, false] } {
                let mut sheet = base.clone();
                let started = std::time::Instant::now();
                for _ in 0..64 {
                    if !reuse { sheet.keyframe_selection_dirty = true; }
                    sheet.append_fragment(std::hint::black_box(fragment.clone()));
                }
                std::hint::black_box(&sheet);
                if trial >= 2 {
                    let samples = if reuse { &mut cached } else { &mut forced };
                    samples.push(started.elapsed().as_secs_f64() * 1000.0 / 64.0);
                }
            }
        }
        forced.sort_by(f64::total_cmp);
        cached.sort_by(f64::total_cmp);
        let forced = (forced[3] + forced[4]) / 2.0;
        let cached = (cached[3] + cached[4]) / 2.0;
        eprintln!("streamed fragment keyframes forced_ms={forced:.4} cached_ms={cached:.4} speedup={:.3}", forced / cached);
    }

    #[test]
    fn registration_outcome_equal_viewports_preserve_arc() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:false;initial-value:solid}
            @media (min-width:700px) {@property --wide {syntax:"*";inherits:true;initial-value:wide}}"#);
        sheet.set_media_environment(400.0, 600.0, 1.0);
        let original = sheet.registered_properties.clone();
        for (width, height, dpr) in [(450.0, 800.0, 1.0), (600.0, 900.0, 2.0)] {
            sheet.set_media_environment(width, height, dpr);
            sheet.resolve_variables_for_viewport(width, height);
            assert!(Arc::ptr_eq(&original, &sheet.registered_properties));
            assert_eq!(sheet.registered_properties.len(), 1);
        }
    }

    #[test]
    fn registration_outcome_active_media_changes_map() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@media (min-width:700px) {
            @property --edge {syntax:"*";inherits:false;initial-value:solid}}"#);
        sheet.set_media_environment(400.0, 600.0, 1.0);
        let empty = sheet.registered_properties.clone();
        assert!(empty.is_empty());
        sheet.set_media_environment(800.0, 600.0, 1.0);
        let active = sheet.registered_properties.clone();
        assert!(!Arc::ptr_eq(&empty, &active));
        assert_eq!(active["--edge"].initial_value.as_deref(), Some("solid"));
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert!(!Arc::ptr_eq(&active, &sheet.registered_properties));
        assert!(sheet.registered_properties.is_empty());
    }

    #[test]
    fn registration_outcome_duplicate_last_active_wins() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:false;initial-value:first}
            @property --edge {syntax:"*";inherits:true;initial-value:last}
            @media (min-width:700px) {
                @property --edge {syntax:"*";inherits:false;initial-value:wide}}"#);
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert_eq!(sheet.registered_properties.len(), 1);
        assert_eq!(sheet.registered_properties["--edge"].initial_value.as_deref(), Some("last"));
        assert!(sheet.registered_properties["--edge"].inherits);
        let last = sheet.registered_properties.clone();
        sheet.property_registrations[0].initial_value = Some("changed loser".into());
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert!(Arc::ptr_eq(&last, &sheet.registered_properties));
        sheet.set_media_environment(800.0, 600.0, 1.0);
        assert_eq!(sheet.registered_properties["--edge"].initial_value.as_deref(), Some("wide"));
        assert!(!sheet.registered_properties["--edge"].inherits);
    }

    #[test]
    fn registration_outcome_same_count_descriptor_edits_are_observed() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:false;initial-value:solid}"#);
        sheet.set_media_environment(400.0, 600.0, 1.0);
        let untouched = sheet.clone();
        let original = sheet.registered_properties.clone();
        sheet.property_registrations[0].initial_value = Some("dashed".into());
        sheet.property_registrations[0].inherits = true;
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert_eq!(sheet.property_registrations.len(), 1);
        assert!(!Arc::ptr_eq(&original, &sheet.registered_properties));
        assert_eq!(sheet.registered_properties["--edge"], sheet.property_registrations[0]);
        assert_eq!(untouched.registered_properties["--edge"].initial_value.as_deref(), Some("solid"));
        assert!(Arc::ptr_eq(&original, &untouched.registered_properties));
        sheet.property_registrations[0].name = "--renamed".into();
        sheet.resolve_property_registrations();
        assert!(!sheet.registered_properties.contains_key("--edge"));
        assert_eq!(sheet.registered_properties["--renamed"], sheet.property_registrations[0]);
    }

    #[test]
    fn registration_outcome_resolved_map_tampering_is_repaired() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:false;initial-value:solid}"#);
        sheet.set_media_environment(400.0, 600.0, 1.0);
        let original = sheet.registered_properties.clone();
        Arc::make_mut(&mut sheet.registered_properties).get_mut("--edge").unwrap()
            .initial_value = Some("tampered".into());
        let tampered = sheet.registered_properties.clone();
        sheet.set_media_environment(400.0, 600.0, 1.0);
        assert!(!Arc::ptr_eq(&tampered, &sheet.registered_properties));
        assert_eq!(sheet.registered_properties.as_ref(), original.as_ref());
        let mut extra = sheet.property_registrations[0].clone();
        extra.name = "--extra".into();
        Arc::make_mut(&mut sheet.registered_properties).insert(extra.name.clone(), extra);
        sheet.resolve_property_registrations();
        assert_eq!(sheet.registered_properties.as_ref(), original.as_ref());
        Arc::make_mut(&mut sheet.registered_properties).clear();
        sheet.resolve_property_registrations();
        assert_eq!(sheet.registered_properties.as_ref(), original.as_ref());
    }

    #[test]
    fn registered_properties_survive_fragments_and_linked_media_changes() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:false;initial-value:solid}"#);
        let mut fragment = Stylesheet::default();
        let media = crate::css::MediaConditions::default().with_query("(min-width: 700px)");
        fragment.parse_and_add_with_base_media_conditions(
            r#"@property --edge {syntax:"*";inherits:false;initial-value:dashed}"#,
            "https://example.test/style.css", &media,
        );
        assert!(!fragment.is_plain_rules_fragment());
        sheet.append_fragment(fragment);
        for (width, expected) in [(400.0, "solid"), (900.0, "dashed"), (400.0, "solid")] {
            sheet.set_layer_viewport(width, 800.0);
            assert_eq!(sheet.registered_properties["--edge"].initial_value.as_deref(), Some(expected));
        }
        sheet.parse_and_add(r#"@property --edge {syntax:"*";inherits:bogus;initial-value:dotted}"#);
        assert_eq!(sheet.property_registrations.len(), 2);
    }

    #[test]
    fn cssom_insertion_and_deletion_rebuild_shifted_rule_indices() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            ".old { color: red; } .tail { color: blue; } .item + .item { color: green; }",
        );
        sheet.rebuild_index();
        assert!(sheet.has_sibling_sensitive_rules);
        sheet.delete_rule(2).unwrap();
        sheet.delete_rule(0).unwrap();
        sheet
            .insert_author_rule(".head { color: green; }", 0)
            .unwrap();
        sheet.rebuild_index();
        assert!(!sheet.has_sibling_sensitive_rules);

        let mut candidates = Vec::new();
        sheet.candidate_rules("div", None, &["old"], &mut candidates);
        assert!(candidates.is_empty());
        sheet.candidate_rules("div", None, &["head"], &mut candidates);
        assert_eq!(candidates, [0]);
        sheet.candidate_rules("div", None, &["tail"], &mut candidates);
        assert_eq!(candidates, [1]);
    }

    #[test]
    fn streamed_sublayer_declaration_reranks_existing_parent_rule() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@layer parent { #target { color: blue; } }");
        sheet.rebuild_index();
        assert_eq!(sheet.rules[0].layer_rank, 0);

        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author("@layer parent.child;");
        assert!(fragment.rules.is_empty());
        sheet.append_fragment(fragment);
        sheet.rebuild_index();

        assert_eq!(sheet.layer_rank("parent.child"), 0);
        assert_eq!(sheet.rules[0].layer_rank, 1);
    }

    #[test]
    fn linked_media_condition_controls_streamed_layer_order() {
        let mut sheet = Stylesheet::default();
        let mut linked = Stylesheet::default();
        let media = crate::css::MediaConditions::default().with_query("(min-width: 700px)");
        linked.parse_and_add_with_base_media_conditions(
            "@layer layout;",
            "https://example.test/layout.css",
            &media,
        );
        sheet.append_fragment(linked);
        sheet.parse_and_add_author("@layer theme, layout;");

        for (width, first) in [(600.0, "theme"), (800.0, "layout"), (600.0, "theme")] {
            sheet.set_layer_viewport(width, 600.0);
            sheet.rebuild_index();
            assert_eq!(sheet.layer_rank(first), 0, "{width}");
        }
    }
}
