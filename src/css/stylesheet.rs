//! The `Stylesheet` type and its rule index.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use super::rule::SharedCssPreparation;

/// Rule indices by selector key (id, class, tag or attribute name). Lookups
/// compare the full key, so the index uses the fixed-key hasher.
pub(crate) type RuleIndex = HashMap<String, Vec<usize>, crate::layout::fast_hash::FastBuildHasher>;

#[derive(Clone, Debug)]
struct PreparedIndexIdentity {
    by_id: std::sync::Weak<RuleIndex>,
    by_class: std::sync::Weak<RuleIndex>,
    by_tag: std::sync::Weak<RuleIndex>,
    by_attribute: std::sync::Weak<RuleIndex>,
    universal: std::sync::Weak<Vec<usize>>,
    flags: std::sync::Weak<Vec<u8>>,
    root_variables: std::sync::Weak<Vec<usize>>,
    native: std::sync::Weak<[Vec<usize>; 4]>,
    aggregate: [bool; 5],
}

const MAX_ROOT_VARIABLE_RULES: usize = 1024;
const MAX_ROOT_VARIABLE_DECLARATIONS: usize = 8192;
const MAX_ROOT_VARIABLE_BYTES: usize = 256 * 1024;

// These values are resolved during the cascade, or retained as used geometry
// behind layout reuse guards. Custom properties can feed any such value.
pub(super) fn viewport_computed_property(name: &str) -> bool {
    use properties::PropertyId::*;
    let id = properties::resolve(name);
    name.starts_with("--") || super::fill_stroke::is_property(id)
        || matches!(id,
        Font | FontSize | Order | ZIndex | Opacity | TabSize | TextUnderlineOffset
        | ColumnRule | ColumnRuleWidth | RowRule | RowRuleWidth
        // Line widths snap to device pixels at computed-value time.
        | Border | BorderTop | BorderRight | BorderBottom | BorderLeft | BorderWidth
        | BorderTopWidth | BorderRightWidth | BorderBottomWidth | BorderLeftWidth
        | BorderBlock | BorderBlockStart | BorderBlockEnd | BorderBlockWidth
        | BorderBlockStartWidth | BorderBlockEndWidth | BorderInline | BorderInlineStart
        | BorderInlineEnd | BorderInlineWidth | BorderInlineStartWidth | BorderInlineEndWidth
        | Outline | OutlineWidth
        | StrokeWidth | StrokeDasharray | StrokeDashoffset | SvgPathLength | Filter | BoxShadow | TextShadow
        | BorderSpacing | GridRowStart | GridRowEnd | GridColumnStart | GridColumnEnd | GridRow | GridColumn | GridArea)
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
    let mut axes = 0;
    for (name, value) in declarations {
        #[cfg(test)]
        viewport_declaration_axes_tests::record_work(0);
        // css-values-5 §8: an `if(media(…))` value depends on the viewport
        // in any property, custom ones included (WPT if-media-invalidation).
        axes |= super::arbitrary_substitution::if_media_axes(value);
        let value_axes = viewport_value_axes(value);
        if value_axes == 0 { continue; }
        #[cfg(test)]
        viewport_declaration_axes_tests::record_work(1);
        axes |= if viewport_computed_property(name.strip_prefix("hover-").unwrap_or(name)) {
            value_axes
        } else { value_axes & 4 };
        // viewport_value_axes emits only width, height and logical-axis bits.
        if axes == 7 { break; }
    }
    axes
}

#[cfg(test)]
mod viewport_declaration_axes_tests {
    use super::*;

    thread_local! {
        static WORK: std::cell::Cell<Option<[usize; 2]>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn record_work(index: usize) {
        WORK.with(|work| {
            if let Some(mut counts) = work.get() {
                counts[index] += 1;
                work.set(Some(counts));
            }
        });
    }

    fn original(declarations: &[(String, String)]) -> (u8, [usize; 2]) {
        let mut work = [0; 2];
        let axes = declarations.iter().fold(0, |axes, (name, value)| {
            work[0] += 1;
            let value_axes = viewport_value_axes(value);
            work[1] += 1;
            axes | if viewport_computed_property(name.strip_prefix("hover-").unwrap_or(name)) {
                value_axes
            } else { value_axes & 4 }
        });
        (axes, work)
    }

    fn compare(declarations: &[(String, String)]) -> (u8, [usize; 2], [usize; 2]) {
        struct Guard(Option<[usize; 2]>);
        impl Drop for Guard {
            fn drop(&mut self) { WORK.with(|work| work.set(self.0)); }
        }
        let (expected, original_work) = original(declarations);
        let _guard = Guard(WORK.with(|work| work.replace(Some([0; 2]))));
        let actual = viewport_declaration_axes(declarations.iter().map(|(name, value)| (name, value)));
        assert_eq!(actual, expected, "{declarations:?}");
        assert_eq!(actual & !7, 0);
        (actual, WORK.with(|work| work.get().unwrap()), original_work)
    }

    #[test]
    fn viewport_declaration_axes_frozen_oracle_preserves_all_bits_and_sources() {
        let names = ["font-size", "width", "--custom", "hover-font-size", "hover-width",
            "hover---custom", "unknown-property", "fill-size", "grid-template"];
        let values = ["red", "12px", "var(--size)", "calc(1px + 2px)", "1vw", "1vh",
            "1vmin", "1vmax", "1svw", "1lvh", "1dvw", "1cqw", "1cqh",
            "1cqi", "1cqb", "1cqmin", "1cqmax", "1vi", "1vb", "1svi", "1svb",
            "1lvi", "1lvb", "1dvi", "1dvb", "1VW", r"1v\77", r"1\76 i",
            "calc(1vw + 2vh)", "min(1vi, 2px)", "\"1vi\"", "url(icon.svg)"];
        assert_eq!(compare(&[]), (0, [0, 0], [0, 0]));
        for name in names {
            for value in values {
                assert_eq!(viewport_value_axes(value) & !7, 0, "{value}");
                let declaration = (name.to_owned(), value.to_owned());
                compare(std::slice::from_ref(&declaration));
                for prefix in ["1vw", "1vh", "1vi"] {
                    compare(&[("--prefix".into(), prefix.into()), declaration.clone(),
                        ("font-size".into(), "1vb".into())]);
                }
            }
        }
        for (value, expected) in [("1vw", 1), ("1vh", 2), ("1vmin", 3), ("1vi", 7)] {
            assert_eq!(compare(&[("--custom".into(), value.into())]).0, expected);
            assert_eq!(compare(&[("hover-font-size".into(), value.into())]).0, expected);
            assert_eq!(compare(&[("width".into(), value.into())]).0, expected & 4);
        }
    }

    #[test]
    fn viewport_declaration_axes_zero_values_skip_property_resolution_exactly() {
        let declarations = [("font-size", "12px"), ("--custom", "red"),
            ("hover-width", "calc(1px + 2px)"), ("opacity", "var(--size)")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(compare(&declarations), (0, [4, 0], [4, 4]));
    }

    #[test]
    fn viewport_declaration_axes_saturates_only_at_all_three_bits() {
        let mut declarations = vec![("width".into(), "1vi".into()),
            ("font-size".into(), "1vw".into()), ("font-size".into(), "1vh".into())];
        declarations.extend((0..128).map(|_| ("--tail".into(), "1vb".into())));
        assert_eq!(compare(&declarations), (7, [3, 3], [131, 131]));
        let declarations = [("font-size", "1vw"), ("font-size", "1vh"),
            ("color", "red"), ("width", "1vw"), ("--tail", "12px")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(compare(&declarations), (3, [5, 3], [5, 5]));
    }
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
        CssValue::PreparedGridPlacement(value) => viewport_value_axes(&value.source),
        CssValue::TextDecoration(value) => viewport_length_axes(&value.thickness),
        // Programmatic typed-only shadow declarations expose no raw source or
        // public component accessor. Conservatively retain both axes.
        CssValue::Shadows(_) => 3,
        _ => 0,
    };
    if axes == 0 { return 0; }
    if viewport_computed_property(property_defs::get(id).name) { axes } else { axes & 4 }
}

#[cfg(test)]
#[path = "stylesheet_compiled_viewport_tests.rs"]
mod compiled_viewport_tests;

#[cfg(test)]
#[path = "stylesheet_child_sharing_tests.rs"]
mod child_sharing_admission_tests;

#[inline]
fn rule_viewport_axes(rule: &CssRule) -> u8 {
    #[cfg(test)]
    if compiled_viewport_tests::original_enabled() {
        return compiled_viewport_tests::original_loop::<false>(rule);
    }
    rule_viewport_axes_impl::<false>(rule)
}

#[inline]
fn rule_viewport_axes_impl<const COUNT: bool>(rule: &CssRule) -> u8 {
    let mut axes = viewport_declaration_axes(rule.declarations.iter()
        .chain(rule.important_declarations.iter()).map(|(name, value)| (name, value)));
    for (id, value) in rule.compiled_decls.iter().chain(rule.compiled_important.iter()) {
        if axes == 7 { break; }
        #[cfg(test)]
        if COUNT { compiled_viewport_tests::record_work(0); }
        // Source-backed strings and recursive payloads retain membership-first
        // ordering. Only bounded typed contributions are worth testing early.
        let cheap = match value {
            CssValue::Length(length) => !matches!(length,
                CssLength::CalcExpr(_) | CssLength::Min(_) | CssLength::Max(_) | CssLength::Clamp(_)),
            CssValue::Raw(_) | CssValue::PreparedGridTemplate(_) | CssValue::PreparedGridPlacement(_)
                | CssValue::IntegerCalculation(_) | CssValue::OpacityCalculation(_, _)
                | CssValue::LengthList(_) | CssValue::LengthPair(_) | CssValue::TextDecoration(_)
                | CssValue::PreparedPaint(_) | CssValue::Shadows(_) => false,
            _ => true,
        };
        let contribution = cheap.then(|| {
            #[cfg(test)]
            if COUNT { compiled_viewport_tests::record_work(1); }
            viewport_compiled_axes(*id, value)
        });
        if contribution.is_some_and(|bits| bits & !axes == 0) { continue; }
        let name = property_defs::get(*id).name;
        let contains = |declarations: &Declarations| declarations.iter().any(|(candidate, _)| {
            #[cfg(test)]
            if COUNT { compiled_viewport_tests::record_work(2); }
            candidate == name
        });
        if !contains(&rule.declarations) && !contains(&rule.important_declarations) {
            axes |= contribution.unwrap_or_else(|| {
                #[cfg(test)]
                if COUNT { compiled_viewport_tests::record_work(1); }
                viewport_compiled_axes(*id, value)
            });
        }
    }
    axes
}

#[cfg(test)]
#[test]
fn retained_multicol_rule_viewport_metadata_survives_raw_and_prepared_declarations() {
    use properties::PropertyId;
    for (id, source, expected) in [
        (PropertyId::ColumnRuleWidth, "2vw", 1),
        (PropertyId::ColumnRuleWidth, "calc(1vw + 2vh)", 3),
        (PropertyId::ColumnRuleWidth, "2cqw", 1),
        (PropertyId::ColumnRuleWidth, "3px", 0),
        (PropertyId::ColumnRule, "2vw solid currentcolor", 1),
        (PropertyId::ColumnRule, "2vh dotted red", 2),
        (PropertyId::ColumnRule, "2vi solid blue", 7),
    ] {
        let prepared = super::rule::pre_parse_value(id, source);
        if id == PropertyId::ColumnRuleWidth {
            assert!(matches!(&prepared, CssValue::Length(_)), "{source}");
        }
        assert_eq!(viewport_compiled_axes(id, &prepared), expected, "prepared {source}");
        assert_eq!(viewport_compiled_axes(id, &CssValue::Raw(source.into())), expected, "raw {source}");
        let declaration = (property_defs::get(id).name.to_owned(), source.to_owned());
        assert_eq!(viewport_declaration_axes(std::iter::once((&declaration.0, &declaration.1))), expected);
    }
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
    output: crate::types::var_map::VarMap,
}

impl RootVariablePreparation {
    fn matches(&self, rules: &[CssRule], matched: &[(u32, usize, Option<u32>)],
        output: &crate::types::var_map::VarMap) -> bool {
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
    static ROOT_VARIABLE_INDEX_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ROOT_VARIABLE_FULL_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ROOT_VARIABLE_COUNT_ELIGIBILITY: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static REGISTRATION_FINALIZATION_ORIGINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REGISTRATION_FINALIZATION_CALLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static SNAPSHOT_REPLACEMENT_ORIGINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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

/// Where a CSSOM tree insertion lands: the list's group (`None`: the
/// sheet) and the group the new rule goes before, when the target child is one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupPlace {
    parent: Option<usize>,
    first_after: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<CssRule>,
    /// A quirks-mode document's sheet: rules admitted to it take the
    /// unitless length quirk (`css::quirks`). Inherited from the quirks UA sheet.
    pub(crate) quirks_unitless_lengths: bool,
    pub variables: crate::types::var_map::VarMap, // CSS custom properties from :root
    root_variable_preparation: Option<Arc<RootVariablePreparation>>,
    pub font_faces: Vec<FontFaceDecl>,
    /// `@font-face` rules inside a feature-free `@media` that does not
    /// match: listed by the CSSOM, never loaded (`CssomRuleKind::InertFontFace`).
    pub(crate) inert_font_faces: Vec<FontFaceDecl>,
    /// Parsed `@font-feature-values` rules, in source order.
    pub font_feature_values: Vec<super::font_feature_values::FontFeatureValuesRule>,
    /// Parsed `@font-palette-values` rules, in source order.
    pub font_palette_values: Vec<super::font_palette::FontPaletteValuesRule>,
    /// Parsed `@position-try` rules, in source order.
    pub position_try: Vec<super::anchor::PositionTryRule>,
    /// Parsed `@view-transition` rules, in source order
    /// (css-view-transitions-2 §3.1; `resolve_view_transition`).
    pub view_transition_rules: Vec<super::view_transition::ViewTransitionRule>,
    /// Parsed `@page` rules. Screen layout ignores them; print/pagination can
    /// consume the preserved descriptors without reparsing raw CSS.
    pub page_rules: Vec<PageRule>,
    /// Parsed `@counter-style` rules, preserved for custom list marker support.
    pub counter_styles: Vec<CounterStyleRule>,
    /// A shadow tree's sheet: the enclosing tree scopes' `@counter-style`
    /// rules, innermost scope first (css-scoping-1 §3.5, a name resolves in
    /// its declaration's scope and then outward). Each scope holds the rules
    /// matching its media, in sheet order. Empty for a document sheet; set
    /// by the cascade when it enters the shadow tree.
    pub(crate) enclosing_counter_styles: Vec<Arc<Vec<CounterStyleRule>>>,
    /// The tree scope this sheet styles (css-scoping-1 §3.5): its shadow
    /// host's node id, 0 for the document. Set where the cascade enters the
    /// shadow tree and where a shadow sheet is rebuilt; the applicators stamp
    /// it on the tree-scoped values they set (`css::tree_scope::settle`).
    pub(crate) tree_scope: u32,
    /// Where the page, counter-style, position-try, font-feature-values and
    /// keyframes rules sit among the style rules, for the CSSOM rule list.
    pub(crate) cssom_order: Vec<super::cssom_rules::CssomSlot>,
    /// Top-level `@import`/`@namespace`/`@layer` statements, for the CSSOM
    /// rule list only.
    pub statement_rules: Vec<super::cssom_rules::StatementRule>,
    /// The grouping rules (`@media`, `@supports`, `@layer`, `@container`,
    /// `@scope`, `@starting-style` blocks) as ranges over the flat CSSOM
    /// list, for the CSSOM tree (`cssom_children`). Empty, with no
    /// allocation, for a sheet without groups.
    pub cssom_groups: Vec<super::cssom_rules::CssomGroup>,
    /// While a stylesheet streams: the CSSOM groups (indices into
    /// `cssom_groups`) of the grouping rules that are open, outermost first
    /// (`open_streamed_cssom_group`). Units parsed inside them join them.
    /// `None` is a level opened before this sheet's first unit (an earlier
    /// stream batch): `append_fragment` resolves it against the receiving
    /// sheet's open groups, using `streamed_outer_ends` (each such level's
    /// flat end here) and `streamed_adopt` (groups whose parent is such a
    /// level: group index, level).
    streamed_cssom_open: Vec<Option<usize>>,
    streamed_outer_ends: Vec<Option<usize>>,
    streamed_adopt: Vec<(usize, usize)>,
    pub property_registrations: Vec<super::PropertyRegistration>,
    pub(crate) registered_properties: Arc<super::PropertyRegistrations>,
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
    idx_by_id: SharedCssPreparation<RuleIndex>,
    idx_by_class: SharedCssPreparation<RuleIndex>,
    idx_by_tag: SharedCssPreparation<RuleIndex>,
    /// Rules whose subject is keyed only by an attribute's presence, by the
    /// attribute's lowercase name.
    idx_by_attribute: SharedCssPreparation<RuleIndex>,
    idx_universal: SharedCssPreparation<Vec<usize>>, // rules with * or no specific key selector
    idx_rule_flags: SharedCssPreparation<Vec<u8>>,   // length is the indexed prefix; cleared when indices shift
    // Static eligibility only. Media truth is evaluated at each resolution.
    idx_root_variable_rules: SharedCssPreparation<Vec<usize>>,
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
    /// Preferred paper dimensions for this document's print media queries.
    print_media_size: Option<(f32, f32)>,
    indexed_layer_order: Vec<String>,
    /// When true, the cascade stores matched CSS rules on each WebCore
    /// for inspector display. Off by default to avoid memory overhead.
    pub inspect_mode: bool,
    /// When true, every element with a matching `::backdrop` rule gets its
    /// backdrop style. Otherwise only top-layer elements do (css-position-4
    /// §3.2: only they have one); a `getComputedStyle` read of another
    /// element's `::backdrop` sets this and restyles.
    pub eager_backdrops: bool,
    /// When true, every element builds its own `::selection` style. Otherwise
    /// elements whose selection inputs are equal share one, which is exact
    /// for what paint reads (`highlight::SharedSelectionKey`); a
    /// `getComputedStyle` read of a shared selection sets this and restyles.
    pub unshared_selections: bool,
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
    /// compact tag/attribute snapshot, during rule matching. So do column
    /// combinators (`col || td`), which read the table's columns and rows.
    pub has_ancestor_has_rules: bool,
    /// True if any rule has :hover on a non-subject selector part (descendant hover rules).
    /// When true, descendants of hover-changed nodes must also be re-cascaded.
    pub has_hover_descendant_rules: bool,
    /// Any selector may depend on a control's live value or user-input state.
    /// Updated by `rebuild_index`; includes nested and relational selectors.
    pub has_value_state_rules: bool,
    /// Any declaration holds `attr()` or `if()` (css-values-5 §7–8), so the
    /// cascade installs the element scope they read
    /// (`arbitrary_substitution::enter`). Updated by `rebuild_index`.
    pub(crate) has_arbitrary_substitution: bool,
    /// A rule uses css-values-5 `sibling-index()`/`sibling-count()`.
    pub(crate) has_tree_counting: bool,
    /// Rule indices potentially affected by native control state changes.
    /// Append-only indexing follows the existing selector index lifetime.
    pub(crate) native_state_rules: SharedCssPreparation<[Vec<usize>; 4]>,
    /// Tracks source-only sheet updates without retaining another copy of CSS text.
    pub(crate) source_count: usize,
    /// The root element's computed `line-height`, for `rlh` in the
    /// `font-size`/`line-height` of other elements during cascade.
    pub(crate) root_line_height: RootLineHeight,
    /// The root element's effective zoom (`css::zoom`), the basis of `rem`
    /// under zoom. Each stylesheet (each document) owns its own.
    pub(crate) root_zoom: RootZoom,
    /// Measured `line-height: normal` heights for `lh`/`rlh` in `font-size`
    /// and `line-height`, filled from layout's font system.
    pub(crate) normal_line_heights: NormalLineHeights,
    /// Changes whenever the selector index is rebuilt over changed rules
    /// (`rebuild_selector_index` authenticates every rule against its
    /// indexed snapshot, so any insert, delete, edit or sheet toggle that
    /// reaches the cascade moves it). Drawn from one process-wide counter,
    /// so two sheets never share a value; 0 = never indexed. Keys caches
    /// of styles computed outside the document tree (SVG `<use>` instance
    /// trees, `svg::instance`).
    pub(crate) generation: u64,
}

/// The fields of a style that pick and size its first available font, for
/// `line-height: normal` (css-values-4 §6.1.1: `lh`/`rlh` take the font's
/// line spacing). Two styles with equal keys measure the same.
#[derive(Clone, Debug, PartialEq)]
struct NormalLineFont {
    family: String,
    weight: u16,
    style: crate::types::FontStyle,
    stretch: u32,
    size_adjust: Option<super::font_adjust::FontSizeAdjust>,
    px: u32,
}

impl NormalLineFont {
    fn of(style: &ComputedStyle, font_px: f32) -> Self {
        Self {
            family: style.font.font_family.clone(),
            weight: style.font.font_weight.with_weight_axis(&style.rare().font_variation_settings).value(),
            style: style.font.font_style,
            stretch: style.font.font_stretch.to_bits(),
            size_adjust: style.rare().font_size_adjust.clone(),
            px: font_px.to_bits(),
        }
    }
}

/// A font's measured `line-height: normal` (px at its size) and its
/// `ex`/`ch`/`ic`/`cap` ratios.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MeasuredFont {
    pub(crate) normal_line_height: f32,
    pub(crate) ratios: crate::types::FontRelativeRatios,
}

impl MeasuredFont {
    fn bits(&self) -> [Option<u32>; 5] {
        [Some(self.normal_line_height), self.ratios.ex, self.ratios.ch, self.ratios.ic, self.ratios.cap]
            .map(|value| value.map(f32::to_bits))
    }
}

#[derive(Debug, Default)]
struct NormalLineHeightTable {
    /// Each font with its style (for re-measuring), its measurement, and
    /// whether a cascade consumed it (only those make a change recascade).
    measured: Vec<(NormalLineFont, Arc<ComputedStyle>, MeasuredFont, bool)>,
    /// Fonts the cascade needed but could not measure (no font system on
    /// its thread); layout measures them and cascades again.
    missed: Vec<(NormalLineFont, Arc<ComputedStyle>)>,
    /// The root's `normal` font, so a descendant consuming `rlh` marks it
    /// consumed, or records it as missed when it was not measured.
    /// The root's font, and whether its line height is `normal`, so a
    /// descendant consuming `rlh` marks it consumed (or missed) and root
    /// font units (`rex`…) in `line-height` can be measured.
    root: Option<(NormalLineFont, Arc<ComputedStyle>, bool)>,
}

/// A document's measured fonts: `line-height: normal` heights (per first
/// available font and size) and font-relative ratios, for `lh`/`rlh` in
/// `font-size`/`line-height` and `ex`/`ch`/`ic`/`cap` in `line-height`. The
/// cascade has no font system: layout installs one for the thread it
/// cascades on (`css::CascadeFontMeasure`), and lookups on other threads (or
/// outside layout) only read fonts measured before. A miss takes the
/// fontless fallback and is recorded, so layout can measure it and cascade
/// once more (`LayoutEngine::measure_cascade_normal_line_heights`).
/// Clones share it, as they share the cascade.
#[derive(Clone, Debug, Default)]
pub(crate) struct NormalLineHeights(Arc<std::sync::Mutex<NormalLineHeightTable>>);

const MAX_NORMAL_LINE_HEIGHTS: usize = 256;

impl NormalLineHeights {
    fn table(&self) -> std::sync::MutexGuard<'_, NormalLineHeightTable> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The measurement of `style`'s font at `font_px`, measuring it with the
    /// installed measurer when this thread has one. `None` (and, with
    /// `record`, a recorded miss) when it cannot be measured here.
    pub(crate) fn measure(&self, style: &ComputedStyle, font_px: f32, record: bool) -> Option<MeasuredFont> {
        let key = NormalLineFont::of(style, font_px);
        if let Some(entry) = self.table().measured.iter_mut().find(|entry| entry.0 == key) {
            entry.3 |= record;
            return Some(entry.2);
        }
        let Some(measured) = super::measure_cascade_font(style, font_px) else {
            if record {
                let mut table = self.table();
                if !table.missed.iter().any(|(font, _)| *font == key) {
                    table.missed.push((key, Arc::new(style.clone())));
                }
            }
            return None;
        };
        let mut table = self.table();
        if table.measured.len() >= MAX_NORMAL_LINE_HEIGHTS { table.measured.clear(); }
        if let Some(entry) = table.measured.iter_mut().find(|entry| entry.0 == key) {
            entry.3 |= record;
        } else {
            table.measured.push((key, Arc::new(style.clone()), measured, record));
        }
        Some(measured)
    }

    /// The normal line height of `style`'s font at `font_px` (see `measure`).
    pub(crate) fn lookup(&self, style: &ComputedStyle, font_px: f32, record: bool) -> Option<f32> {
        self.measure(style, font_px, record).map(|measured| measured.normal_line_height)
    }

    /// The root's `normal` line height for `rlh`, without recording a miss:
    /// every root publishes its basis, and only a consumer of `rlh` should
    /// make layout measure it (`record_root_consumer`).
    pub(crate) fn lookup_root(&self, style: &ComputedStyle, font_px: f32) -> Option<f32> {
        let normal = style.font.line_height.is_auto();
        self.table().root = Some((NormalLineFont::of(style, font_px), Arc::new(style.clone()), normal));
        if normal { self.lookup(style, font_px, false) } else { None }
    }

    /// The root font's `ex`/`ch`/`ic`/`cap` ratios for root font units in
    /// `line-height`, measured like `measure` (a miss is recorded).
    pub(crate) fn root_ratios(&self) -> Option<crate::types::FontRelativeRatios> {
        let (key, style, _) = self.table().root.clone()?;
        self.measure(&style, f32::from_bits(key.px), true).map(|measured| measured.ratios)
    }

    /// An `rlh` consumer read the root's basis: mark a `normal` root's font
    /// consumed, or missed when it was not measured.
    pub(crate) fn record_root_consumer(&self) {
        let mut table = self.table();
        let Some((key, style, true)) = table.root.clone() else { return; };
        if let Some(entry) = table.measured.iter_mut().find(|entry| entry.0 == key) {
            entry.3 = true;
        } else if !table.missed.iter().any(|(font, _)| *font == key) {
            table.missed.push((key, style));
        }
    }

    pub(crate) fn has_misses(&self) -> bool { !self.table().missed.is_empty() }

    #[cfg(test)]
    pub(crate) fn measured_len(&self) -> usize { self.table().measured.len() }

    /// Measures every missed font (and, with `refresh`, re-measures every
    /// measured one, e.g. after a font load). True when a cascade must run
    /// again: something was missed, or a measurement changed.
    pub(crate) fn measure_pending(&self, refresh: bool,
        measure: &mut dyn FnMut(&ComputedStyle, f32) -> MeasuredFont) -> bool {
        let (missed, measured) = {
            let mut table = self.table();
            let missed = std::mem::take(&mut table.missed);
            if missed.is_empty() && (!refresh || !table.measured.iter().any(|entry| entry.3)) { return false; }
            // Only consumed measurements can change a computed value.
            let measured = if refresh {
                table.measured.iter().filter(|entry| entry.3).cloned().collect()
            } else { Vec::new() };
            (missed, measured)
        };
        let mut changed = !missed.is_empty();
        let mut updates = Vec::new();
        for (key, style, before, consumed) in measured {
            let now = measure(&style, f32::from_bits(key.px));
            if consumed && now.bits() != before.bits() { changed = true; }
            updates.push((key, style, now, consumed));
        }
        for (key, style) in missed {
            let now = measure(&style, f32::from_bits(key.px));
            updates.push((key, style, now, true));
        }
        let mut table = self.table();
        for (key, style, now, consumed) in updates {
            if let Some(entry) = table.measured.iter_mut().find(|entry| entry.0 == key) {
                entry.2 = now;
                entry.3 |= consumed;
            } else {
                if table.measured.len() >= MAX_NORMAL_LINE_HEIGHTS { table.measured.clear(); }
                table.measured.push((key, style, now, consumed));
            }
        }
        changed
    }
}

/// The root element's computed `line-height` basis, published when the root
/// is cascaded (before its descendants, on any worker) and read for `rlh`
/// (css-values-4 §6.1.1). Clones share it, as they share the cascade.
#[derive(Clone, Debug)]
pub(crate) struct RootLineHeight(Arc<std::sync::atomic::AtomicU64>);

/// `Stylesheet::root_zoom`. Not shared by clones: a cloned stylesheet (a
/// nested document's) starts from the value and keeps its own.
#[derive(Debug)]
pub(crate) struct RootZoom(std::sync::atomic::AtomicU32);

impl Default for RootZoom {
    fn default() -> Self { Self(std::sync::atomic::AtomicU32::new(1.0f32.to_bits())) }
}

impl Clone for RootZoom {
    fn clone(&self) -> Self { Self(std::sync::atomic::AtomicU32::new(self.0.load(std::sync::atomic::Ordering::Relaxed))) }
}

impl RootZoom {
    pub(crate) fn set(&self, zoom: f32) {
        self.0.store(zoom.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> f32 {
        f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

impl Default for RootLineHeight {
    fn default() -> Self { Self(Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX))) }
}

impl RootLineHeight {
    pub(crate) fn set(&self, basis: Option<crate::types::LineHeightBasis>) {
        let bits = basis.map_or(u64::MAX, |basis|
            (u64::from(basis.per_em.to_bits()) << 32) | u64::from(basis.px.to_bits()));
        self.0.store(bits, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn get(&self) -> Option<crate::types::LineHeightBasis> {
        let bits = self.0.load(std::sync::atomic::Ordering::Relaxed);
        (bits != u64::MAX).then(|| crate::types::LineHeightBasis {
            per_em: f32::from_bits((bits >> 32) as u32), px: f32::from_bits(bits as u32),
        })
    }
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
mod indexed_snapshot_retention_tests {
    use super::*;

    fn original_mode<T>(original: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { SNAPSHOT_REPLACEMENT_ORIGINAL.set(self.0); }
        }
        let _restore = Restore(SNAPSHOT_REPLACEMENT_ORIGINAL.replace(original));
        run()
    }

    fn prefix() -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".prefix{display:block;color:black}");
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        sheet
    }

    fn fragment(count: usize) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        let mut css: String = (0..count).map(|i| format!(
            ".shell .r-{i}:hover::before{{content:'{i}';color:red;width:12px;height:14px!important}}"
        )).collect();
        css.push_str(":root{--tone:blue}.item{color:var(--tone);width:17px}\
            @media(min-width:600px){.item{height:19px}}\
            @scope (.owner) to (.stop){.item{opacity:.5}}\
            @container card (min-width:100px){.item{padding-left:3px}}\
            .host:has(.child) input:checked{border-left-width:2px}\
            @property --edge{syntax:'<length>';inherits:false;initial-value:3px}\
            @keyframes pulse{to{opacity:.4}}");
        sheet.parse_and_add_author(&css);
        sheet.set_media_environment(640.0, 480.0, 1.0);
        sheet.rebuild_index();
        sheet
    }

    fn snapshot_addresses(sheet: &Stylesheet) -> Vec<usize> {
        sheet.indexed_source_rules.iter().map(|rule| rule.original_selector.as_ptr() as usize).collect()
    }

    fn assert_same(actual: &Stylesheet, expected: &Stylesheet) {
        assert_eq!(format!("{:?}", actual.rules), format!("{:?}", expected.rules));
        assert_eq!(format!("{:?}", actual.indexed_source_rules), format!("{:?}", expected.indexed_source_rules));
        assert_eq!(actual.idx_by_id, expected.idx_by_id);
        assert_eq!(actual.idx_by_class, expected.idx_by_class);
        assert_eq!(actual.idx_by_tag, expected.idx_by_tag);
        assert_eq!(actual.idx_universal, expected.idx_universal);
        assert_eq!(actual.idx_rule_flags, expected.idx_rule_flags);
        assert_eq!(actual.idx_root_variable_rules, expected.idx_root_variable_rules);
        assert_eq!(actual.native_state_rules, expected.native_state_rules);
        assert_eq!(actual.aggregate_index_flags(), expected.aggregate_index_flags());
        assert_eq!(actual.registered_properties, expected.registered_properties);
        assert_eq!(actual.variables, expected.variables);
        assert_eq!(format!("{:?}", actual.keyframes), format!("{:?}", expected.keyframes));
        assert_eq!(actual.active_layer_order(), expected.active_layer_order());
        assert_eq!(actual.cascade_preparation_is_current(), expected.cascade_preparation_is_current());
        for class in ["prefix", "item", "r-0"] {
            let mut node = WebCore::new("input");
            node.attributes.insert("class", class);
            node.checkedness = true;
            let mut oracle = node.clone();
            apply_cascade_vp(&mut node, actual, None, 16.0, 640.0, 480.0, 0, false);
            apply_cascade_vp(&mut oracle, expected, None, 16.0, 640.0, 480.0, 0, false);
            assert_eq!(node.style.as_ref(), oracle.style.as_ref(), "class={class}");
        }
    }

    #[test]
    fn indexed_snapshot_retention_prepared_append_preserves_storage_and_exact_output() {
        let mut prepared = prefix();
        prepared.append_fragment(fragment(1024));
        let before = snapshot_addresses(&prepared);
        let mut actual = prepared.clone();
        let mut expected = prepared.clone();
        super::super::rule::DECLARATION_COMPILATIONS.set(0);
        actual.rebuild_index();
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.get(), 0);
        assert_eq!(snapshot_addresses(&actual), before);
        assert!(actual.indexed_source_rules.shares_preparation(&prepared.indexed_source_rules),
            "retention must avoid detaching the shared snapshot vector too");
        super::super::rule::DECLARATION_COMPILATIONS.set(0);
        original_mode(true, || expected.rebuild_index());
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.get(), 0);
        assert!(!expected.indexed_source_rules.shares_preparation(&prepared.indexed_source_rules));
        assert_eq!(snapshot_addresses(&expected).iter().zip(&before)
            .filter(|(after, before)| after != before).count(), before.len(),
            "the old suffix write detaches and deep-copies the entire shared vector");
        assert_same(&actual, &expected);
        assert!(actual.cascade_preparation_is_current());
        actual.resolve_variables_for_viewport(640.0, 480.0);
        original_mode(true, || expected.resolve_variables_for_viewport(640.0, 480.0));
        assert_same(&actual, &expected);
    }

    #[test]
    fn indexed_snapshot_retention_suffix_mutations_refresh_exact_sources() {
        let mut prepared = prefix();
        prepared.append_fragment(fragment(1));
        let mutations: [(&str, fn(&mut Stylesheet)); 22] = [
            ("declaration", |s| s.rules[1].declarations.insert("width".into(), "21px".into())),
            ("important", |s| s.rules[1].important_declarations.insert("height".into(), "23px".into())),
            ("compiled", |s| s.rules[1].compiled_decls[0].1 = CssValue::Raw("bad".into())),
            ("compiled important", |s| s.rules[1].compiled_important.clear()),
            ("selector", |s| s.rules[1].selectors[0].parts[0] = SelectorPart::Class("changed".into())),
            ("original selector", |s| s.rules[1].original_selector = ".changed".into()),
            ("specificity", |s| s.rules[1].specificity += 1),
            ("layer", |s| s.rules[1].layer = "changed".into()),
            ("media", |s| s.rules[1].media_condition = MediaConditions::Query("print".into())),
            ("container", |s| s.rules[1].container_condition = "(min-width:5px)".into()),
            ("nested container", |s| s.rules[1].nested_container_conditions.push("(max-width:20px)".into())),
            ("container name", |s| s.rules[1].container_name = "changed".into()),
            ("scope", |s| s.rules[1].scopes = s.rules.iter()
                .find(|rule| !rule.scopes.is_empty()).unwrap().scopes.clone()),
            ("hover", |s| s.rules[1].is_hover = false),
            ("pseudo element", |s| s.rules[1].pseudo_element = PseudoElement::After),
            ("slotted", |s| s.rules[1].is_slotted = true),
            ("slot selector", |s| s.rules[1].slotted_slot_selector = Some(s.rules[0].selectors[0].clone())),
            ("custom property flag", |s| s.rules[1].has_custom_properties = true),
            ("revert flag", |s| s.rules[1].has_revert_value = true),
            ("source selector", |s| s.indexed_source_rules[1].original_selector = ".poison".into()),
            ("source compiled", |s| s.indexed_source_rules[1].compiled_decls.clear()),
            ("source flag", |s| s.indexed_source_rules[1].has_var_refs = true),
        ];
        for (name, mutate) in mutations {
            let mut actual = prepared.clone();
            mutate(&mut actual);
            let mut expected = actual.clone();
            let old = snapshot_addresses(&actual)[1];
            actual.rebuild_index();
            original_mode(true, || expected.rebuild_index());
            assert_same(&actual, &expected);
            assert_ne!(snapshot_addresses(&actual)[1], old, "stale snapshot retained: {name}");
            assert!(Stylesheet::indexed_source_fields_match(&actual.rules[1], &actual.indexed_source_rules[1]), "{name}");
        }
    }

    #[test]
    fn indexed_snapshot_retention_preserves_unprepared_insert_layer_and_full_rebuild_paths() {
        for case in 0..5 {
            let mut actual = prefix();
            match case {
                0 => {
                    let mut raw = Stylesheet::default();
                    raw.parse_and_add_author(".item{width:13px}");
                    actual.append_fragment(raw);
                }
                1 => {
                    let mut plain = Stylesheet::default();
                    plain.parse_and_add_author(".item{height:13px}.other{opacity:.3}");
                    plain.rebuild_index();
                    actual.insert_plain_rules_fragment(0, plain);
                }
                2 => {
                    let mut layered = Stylesheet::default();
                    layered.parse_and_add_author("@media(min-width:600px){@layer early,late;}\
                        @media(max-width:599px){@layer late,early;}\
                        @layer early{.item{color:red}}@layer late{.item{color:blue}}");
                    layered.set_media_environment(640.0, 480.0, 1.0);
                    layered.rebuild_index();
                    actual.append_fragment(layered);
                    actual.set_media_environment(320.0, 480.0, 2.0);
                }
                3 => {
                    actual.append_fragment(fragment(2));
                    actual.idx_by_class.get_mut("prefix").unwrap()[0] = usize::MAX;
                }
                _ => {
                    actual.append_fragment(fragment(2));
                    actual.rules[0].declarations.insert("color".into(), "green".into());
                }
            }
            let mut expected = actual.clone();
            actual.rebuild_index();
            original_mode(true, || expected.rebuild_index());
            assert_same(&actual, &expected);
            assert!(actual.cascade_preparation_is_current(), "case={case}");
            if case == 2 {
                let mut item = WebCore::new("div");
                item.attributes.insert("class", "item");
                apply_cascade_vp(&mut item, &actual, None, 16.0, 320.0, 480.0, 0, false);
                assert_eq!(item.style.text.color, Color::rgb(255, 0, 0));
            }
            actual.set_media_environment(960.0, 720.0, 1.0);
            expected.set_media_environment(960.0, 720.0, 1.0);
            actual.resolve_variables_for_viewport(960.0, 720.0);
            original_mode(true, || expected.resolve_variables_for_viewport(960.0, 720.0));
            assert_same(&actual, &expected);
            if case == 2 {
                let mut item = WebCore::new("div");
                item.attributes.insert("class", "item");
                apply_cascade_vp(&mut item, &actual, None, 16.0, 960.0, 720.0, 0, false);
                assert_eq!(item.style.text.color, Color::rgb(0, 0, 255));
            }
        }
    }

    #[test]
    fn indexed_snapshot_retention_typed_only_suffix_matches_original() {
        let mut typed = Stylesheet::default();
        typed.parse_and_add_author(".item{width:17px;height:23px!important}");
        typed.rebuild_index();
        typed.rules[0].declarations = Declarations::new();
        typed.rules[0].important_declarations = Declarations::new();
        typed.indexed_source_rules[0] = typed.rules[0].clone();
        assert!(typed.cascade_preparation_is_current());
        let mut prepared = prefix();
        prepared.append_fragment(typed);
        let before = snapshot_addresses(&prepared);
        let mut actual = prepared.clone();
        let mut expected = prepared.clone();
        actual.rebuild_index();
        original_mode(true, || expected.rebuild_index());
        assert_same(&actual, &expected);
        assert_eq!(snapshot_addresses(&actual), before);
        assert!(!actual.rules[1].compiled_decls.is_empty());
        assert!(!actual.rules[1].compiled_important.is_empty());
        actual.rules[1].compiled_decls[0].1 = CssValue::Length(CssLength::Px(99.0));
        expected.rules[1].compiled_decls[0].1 = CssValue::Length(CssLength::Px(99.0));
        actual.rebuild_index();
        original_mode(true, || expected.rebuild_index());
        assert_same(&actual, &expected);
        assert!(actual.rules[1].compiled_decls.is_empty());
        assert!(actual.rules[1].compiled_important.is_empty());
    }

    #[test]
    fn indexed_snapshot_retention_equal_content_new_source_recompiles() {
        let mut actual = prefix();
        actual.append_fragment(fragment(1));
        let old_compiled = actual.rules[1].compiled_decls.clone();
        let mut replacement = Declarations::new();
        for (name, value) in &actual.rules[1].declarations {
            replacement.append_source(name.clone(), value.clone());
        }
        assert_eq!(replacement, actual.rules[1].declarations);
        assert!(!replacement.shares_source(&actual.rules[1].declarations));
        actual.rules[1].declarations = replacement;
        let mut expected = actual.clone();
        super::super::rule::DECLARATION_COMPILATIONS.set(0);
        actual.rebuild_index();
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.get(), 1);
        super::super::rule::DECLARATION_COMPILATIONS.set(0);
        original_mode(true, || expected.rebuild_index());
        assert_eq!(super::super::rule::DECLARATION_COMPILATIONS.get(), 1);
        assert!(!actual.rules[1].compiled_decls.shares_preparation(&old_compiled));
        assert_same(&actual, &expected);
    }

    #[test]
    #[ignore = "paired complete prepared append/index benchmark; run optimized with --ignored --nocapture"]
    fn indexed_snapshot_retention_complete_operation_benchmark() {
        use std::hint::black_box;
        for (rules, iterations) in [(8, 128), (1024, 8), (8192, 2)] {
            let base = prefix();
            let source = fragment(rules);
            let mut observations = [Vec::new(), Vec::new()];
            for pair in 0..5 {
                for original in if pair % 2 == 0 { [true, false] } else { [false, true] } {
                    let elapsed = original_mode(original, || {
                        let start = std::time::Instant::now();
                        for _ in 0..iterations {
                            let mut output = base.clone();
                            output.append_fragment(source.clone());
                            output.rebuild_index();
                            black_box(output);
                        }
                        start.elapsed().as_nanos() as f64 / iterations as f64
                    });
                    observations[usize::from(original)].push(elapsed);
                }
            }
            for values in &mut observations { values.sort_by(f64::total_cmp); }
            println!("rules={rules} original_ns={:.0} retained_ns={:.0}", observations[1][2], observations[0][2]);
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
    fn aggregate_index_flags(&self) -> [bool; 5] {
        [self.has_sibling_sensitive_rules, self.has_ancestor_has_rules,
            self.has_hover_descendant_rules, self.has_value_state_rules, self.has_arbitrary_substitution]
    }

    fn indexed_source_matches(rule: &CssRule, source: &CssRule) -> bool {
        #[cfg(test)]
        INDEX_SOURCE_COMPARISONS.with(|count| count.set(count.get() + 1));
        Self::indexed_source_fields_match(rule, source)
    }

    fn indexed_source_fields_match(rule: &CssRule, source: &CssRule) -> bool {
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => { true $(&& rule.$field == source.$field)+ };
        }
        fields!(selectors, declarations, important_declarations, specificity,
            layer, layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes,
            original_selector, is_hover, is_slotted, slotted_slot_selector,
            pseudo_element, has_var_refs, has_custom_properties, has_revert_value, starting_style)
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
            && rule.container_font_units == source.container_font_units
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
            && self.idx_by_attribute.has_preparation_identity(&identity.by_attribute)
            && self.idx_universal.has_preparation_identity(&identity.universal)
            && self.idx_rule_flags.has_preparation_identity(&identity.flags)
            && self.idx_root_variable_rules.has_preparation_identity(&identity.root_variables)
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

    #[cfg(test)]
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
            inert_font_faces: self.inert_font_faces.clone(),
            font_feature_values: self.font_feature_values.clone(),
            font_palette_values: self.font_palette_values.clone(),
            position_try: self.position_try.clone(),
            view_transition_rules: self.view_transition_rules.clone(),
            page_rules: self.page_rules.clone(),
            counter_styles: self.counter_styles.clone(),
            cssom_order: self.cssom_order.clone(),
            statement_rules: self.statement_rules.clone(),
            cssom_groups: self.cssom_groups.clone(),
            property_registrations: self.property_registrations.clone(),
            registered_properties: self.registered_properties.clone(),
            counter_style_viewport: self.counter_style_viewport,
            keyframes: self.keyframes.clone(),
            keyframe_rules: self.keyframe_rules.clone(),
            layer_order: self.layer_order.clone(),
            layer_declarations: self.layer_declarations.clone(),
            layer_viewport: self.layer_viewport,
            media_device_pixel_ratio: self.media_device_pixel_ratio,
            print_media_size: self.print_media_size,
            inspect_mode: self.inspect_mode,
            eager_backdrops: self.eager_backdrops,
            unshared_selections: self.unshared_selections,
            source_count: self.source_count,
            quirks_unitless_lengths: self.quirks_unitless_lengths,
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
                let CssRule { compiled_decls: _, compiled_important: _, container_font_units: _, $($field),+ } = rule;
                CssRule {
                    compiled_decls: Default::default(),
                    compiled_important: Default::default(),
                    container_font_units: Default::default(),
                    $($field: $field.clone()),+
                }
            }};
        }
        fields!(
            selectors, declarations, important_declarations, specificity, layer,
            layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes, original_selector,
            is_hover, has_var_refs, has_custom_properties, has_revert_value, pseudo_element,
            is_slotted, slotted_slot_selector, part_names, part_state, part_pseudo, nested_marker, details_content_pseudo, selector_list,
            starting_style,
        )
    }

    fn state_subset(&self, indices: impl Iterator<Item = usize>) -> Self {
        let mut sheet = Self::default();
        sheet.layer_order = self.layer_order.clone();
        sheet.layer_declarations = self.layer_declarations.clone();
        sheet.layer_viewport = self.layer_viewport;
        sheet.media_device_pixel_ratio = self.media_device_pixel_ratio;
        sheet.print_media_size = self.print_media_size;
        for index in indices { sheet.add_rule(Self::probe_rule(&self.rules[index])); }
        sheet.rebuild_selector_index(false);
        sheet
    }

    fn probe_rule_matches(rule: &CssRule, probe: &CssRule) -> bool {
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => {{
                // `selector_list` is CSSOM bookkeeping with a per-parse id, not cascade payload.
                let CssRule { compiled_decls: _, compiled_important: _, container_font_units: _, selector_list: _,
                    $($field),+ } = rule;
                true $(&& $field == &probe.$field)+
            }};
        }
        fields!(
            selectors, declarations, important_declarations, specificity, layer,
            layer_rank, media_condition, container_condition, nested_container_conditions,
            container_name, scope_selector, scope_limit_selector, scopes, original_selector,
            is_hover, has_var_refs, has_custom_properties, has_revert_value, pseudo_element,
            is_slotted, slotted_slot_selector, part_names, part_state, part_pseudo, nested_marker, details_content_pseudo, starting_style,
        )
    }

    fn hover_rule_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rules.iter().enumerate().filter_map(|(i, rule)|
            rule.selectors.iter().chain(rule.scope_selector.iter()).chain(rule.scope_limit_selector.iter())
                .chain(rule.scopes.iter().flat_map(|scope| scope.root.iter().chain(scope.limit.iter())))
                .any(|selector| selector_has_state(selector, "hover")).then_some(i))
    }

    pub(crate) fn has_hover_selectors(&self) -> bool {
        self.hover_rule_indices().next().is_some()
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
                && sheet.print_media_size == self.print_media_size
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

    pub fn add_rule(&mut self, mut rule: CssRule) {
        self.admit_rule(&mut rule);
        self.rules.push(rule);
        self.idx_dirty = true;
    }

    /// Apply this sheet's document-mode parsing quirks to a rule entering it.
    fn admit_rule(&self, rule: &mut CssRule) {
        if !self.quirks_unitless_lengths { return; }
        let normal = super::quirks::apply_unitless_lengths(&mut rule.declarations);
        let important = super::quirks::apply_unitless_lengths(&mut rule.important_declarations);
        if normal || important { rule.compile_declarations(); }
    }

    /// CSSOM-like `CSSStyleSheet.insertRule()`: parse exactly one rule and
    /// insert it at the requested rule-list index.
    pub fn insert_rule(&mut self, css_text: &str, index: usize) -> Result<usize, String> {
        self.insert_rule_with_origin(css_text, index, false, None)
    }

    /// CSSOM-like `CSSStyleSheet.insertRule()` for author-origin document sheets.
    pub fn insert_author_rule(&mut self, css_text: &str, index: usize) -> Result<usize, String> {
        self.insert_rule_with_origin(css_text, index, true, None)
    }

    fn has_import_or_namespace(&self, rules: &[super::cssom_rules::CssomRuleRef]) -> bool {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef, StatementKind};
        rules.iter().any(|rule| matches!(rule,
            CssomRuleRef::Other(CssomRuleKind::Statement, i)
                if matches!(self.statement_rules[*i].kind, StatementKind::Import | StatementKind::Namespace)))
    }

    fn insert_rule_with_origin(
        &mut self,
        css_text: &str,
        index: usize,
        author_origin: bool,
        place: Option<GroupPlace>,
    ) -> Result<usize, String> {
        use super::cssom_rules::CssomRuleRef;
        let mut order = self.cssom_rule_refs();
        if index > order.len() {
            return Err("IndexSizeError".to_string());
        }
        let cleaned = strip_css_comments(css_text);
        if super::syntax::has_cssom_rule_tail(&cleaned) {
            return Err("SyntaxError".to_string());
        }
        if let Some(kind) = super::cssom_rules::CssomRuleKind::of_rule_text(&cleaned) {
            return self.insert_other_rule(kind, css_text, index, author_origin, order, place);
        }

        let Some(mut parsed) = parse_stylesheet_cleaned(&cleaned) else {
            return Err("SyntaxError".to_string());
        };
        // Exactly one style rule: a selector list parses to one rule per
        // selector, all sharing a list id.
        let one_rule = parsed.len() == 1
            || (parsed.len() > 1 && parsed[0].selector_list.0 != 0
                && parsed.iter().all(|rule| rule.selector_list == parsed[0].selector_list));
        if !one_rule {
            return Err("SyntaxError".to_string());
        }
        // CSSOM rule insertion keeps imports and namespaces ahead of
        // style rules in this source sheet. Flat aggregate edits have
        // already validated the source and may span several sheets.
        if place.is_some_and(|place| place.parent.is_none()) && self.has_import_or_namespace(&order[index..]) {
            return Err("HierarchyRequestError".to_string());
        }

        let count = parsed.len();
        for rule in &mut parsed {
            if author_origin {
                rule.specificity = rule.specificity.saturating_add(AUTHOR_ORIGIN_BOOST);
            }
            self.admit_rule(rule);
        }
        // Before the next listed style rule at or after `index`.
        let position = order[index..].iter().find_map(|entry| match entry {
            CssomRuleRef::Style(position) => Some(*position),
            CssomRuleRef::Other(..) => None,
        }).unwrap_or(self.rules.len());
        for (offset, rule) in parsed.into_iter().enumerate() {
            self.rules.insert(position + offset, rule);
        }
        for entry in &mut order {
            if let CssomRuleRef::Style(existing) = entry && *existing >= position { *existing += count; }
        }
        order.insert(index, CssomRuleRef::Style(position));
        self.set_cssom_order(&order);
        self.shift_groups_for_insert(index, 1, place);
        self.source_count += 1;
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
        Ok(index)
    }

    /// `insertRule()` of a page, counter-style, position-try,
    /// font-feature-values or keyframes rule: parsed alone through the
    /// ordinary sheet path, which must yield exactly that one rule.
    fn insert_other_rule(&mut self, kind: super::cssom_rules::CssomRuleKind, css_text: &str, index: usize,
        author_origin: bool, mut order: Vec<super::cssom_rules::CssomRuleRef>, place: Option<GroupPlace>)
        -> Result<usize, String> {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef};
        let mut scratch = Stylesheet { quirks_unitless_lengths: self.quirks_unitless_lengths, ..Stylesheet::default() };
        if author_origin { scratch.parse_and_add_author(css_text); } else { scratch.parse_and_add(css_text); }
        let parsed = CssomRuleKind::ALL.map(|kind| scratch.cssom_list_len(kind));
        if !scratch.rules.is_empty() || parsed.iter().sum::<usize>() != 1 || scratch.cssom_list_len(kind) != 1 {
            return Err("SyntaxError".to_string());
        }
        // Before the next rule of the same kind at or after `index`.
        let position = order[index..].iter().find_map(|entry| match entry {
            CssomRuleRef::Other(other, position) if *other == kind => Some(*position),
            _ => None,
        }).unwrap_or(self.cssom_list_len(kind));
        match kind {
            CssomRuleKind::Page => self.page_rules.insert(position, scratch.page_rules.remove(0)),
            CssomRuleKind::CounterStyle => self.counter_styles.insert(position, scratch.counter_styles.remove(0)),
            CssomRuleKind::PositionTry => self.position_try.insert(position, scratch.position_try.remove(0)),
            CssomRuleKind::ViewTransition =>
                self.view_transition_rules.insert(position, scratch.view_transition_rules.remove(0)),
            CssomRuleKind::FontFeatureValues =>
                self.font_feature_values.insert(position, scratch.font_feature_values.remove(0)),
            CssomRuleKind::FontPaletteValues =>
                self.font_palette_values.insert(position, scratch.font_palette_values.remove(0)),
            CssomRuleKind::Keyframes => {
                self.keyframe_rules.insert(position, scratch.keyframe_rules.remove(0));
                self.keyframe_selection_dirty = true;
                self.resolve_keyframes();
            }
            // The face is listed; its font loads with the next document font pass.
            CssomRuleKind::FontFace => self.font_faces.insert(position, scratch.font_faces.remove(0)),
            CssomRuleKind::InertFontFace =>
                self.inert_font_faces.insert(position, scratch.inert_font_faces.remove(0)),
            CssomRuleKind::Property => {
                self.property_registrations.insert(position, scratch.property_registrations.remove(0));
                self.resolve_property_registrations();
            }
            CssomRuleKind::Statement => {
                use super::cssom_rules::StatementKind;
                let rule = scratch.statement_rules.remove(0);
                // cssom-1 §6.4.5 "insert a CSS rule" step 5: `@import`
                // only among leading imports and layer statements, any
                // statement only before style and block rules when it is an
                // `@import`/`@namespace`.
                let before = &order[..index];
                let after = &order[index..];
                let statement = |entry: &CssomRuleRef, kinds: &[StatementKind]| matches!(entry,
                    CssomRuleRef::Other(CssomRuleKind::Statement, i) if kinds.contains(&self.statement_rules[*i].kind));
                match rule.kind {
                    StatementKind::Import => {
                        if !before.iter().all(|entry| statement(entry, &[StatementKind::Import, StatementKind::Layer])) {
                            return Err("HierarchyRequestError".to_string());
                        }
                    }
                    StatementKind::Namespace => {
                        if order.iter().any(|entry| !statement(entry, &[StatementKind::Import, StatementKind::Namespace])) {
                            return Err("InvalidStateError".to_string());
                        }
                        if after.iter().any(|entry| statement(entry, &[StatementKind::Import])) {
                            return Err("HierarchyRequestError".to_string());
                        }
                    }
                    StatementKind::Layer => {
                        if after.iter().any(|entry| statement(entry, &[StatementKind::Import, StatementKind::Namespace]))
                            && before.iter().any(|entry| !statement(entry, &[StatementKind::Layer]))
                        {
                            return Err("HierarchyRequestError".to_string());
                        }
                        // The names join the layer order when new; an
                        // inserted statement does not reorder known layers.
                        for name in &rule.names {
                            if !self.layer_order.iter().any(|known| known == name) {
                                self.layer_order.push(name.clone());
                            }
                        }
                        self.layer_declarations.append(&mut scratch.layer_declarations);
                        self.idx_dirty = true;
                    }
                }
                self.statement_rules.insert(position, rule);
            }
        }
        for entry in &mut order {
            if let CssomRuleRef::Other(other, existing) = entry && *other == kind && *existing >= position {
                *existing += 1;
            }
        }
        order.insert(index, CssomRuleRef::Other(kind, position));
        self.set_cssom_order(&order);
        self.shift_groups_for_insert(index, 1, place);
        self.source_count += 1;
        Ok(index)
    }

    /// CSSOM-like `CSSStyleSheet.deleteRule()`.
    pub fn delete_rule(&mut self, index: usize) -> Result<(), String> {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef};
        let mut order = self.cssom_rule_refs();
        if index >= order.len() {
            return Err("IndexSizeError".to_string());
        }
        let removed = order.remove(index);
        let mut removed_rules = 1;
        match removed {
            CssomRuleRef::Style(position) => {
                // Every rule of the selector list.
                let end = self.style_rule_group_end(position);
                removed_rules = end - position;
                self.rules.drain(position..end);
                self.idx_dirty = true;
                self.idx_rule_flags.clear();
            }
            CssomRuleRef::Other(kind, position) => match kind {
                CssomRuleKind::Page => { self.page_rules.remove(position); }
                CssomRuleKind::CounterStyle => { self.counter_styles.remove(position); }
                CssomRuleKind::PositionTry => { self.position_try.remove(position); }
                CssomRuleKind::ViewTransition => { self.view_transition_rules.remove(position); }
                CssomRuleKind::FontFeatureValues => { self.font_feature_values.remove(position); }
                CssomRuleKind::FontPaletteValues => { self.font_palette_values.remove(position); }
                CssomRuleKind::Keyframes => {
                    self.keyframe_rules.remove(position);
                    self.keyframe_selection_dirty = true;
                    if self.keyframe_rules.is_empty() { self.keyframes.clear(); }
                    self.resolve_keyframes();
                }
                CssomRuleKind::FontFace => { self.font_faces.remove(position); }
                CssomRuleKind::InertFontFace => { self.inert_font_faces.remove(position); }
                CssomRuleKind::Property => {
                    self.property_registrations.remove(position);
                    self.resolve_property_registrations();
                }
                // The CSSOM entry goes; a removed layer statement does not
                // reorder layers already in `layer_order`.
                CssomRuleKind::Statement => { self.statement_rules.remove(position); }
            },
        }
        for entry in &mut order {
            match (entry, removed) {
                (CssomRuleRef::Style(existing), CssomRuleRef::Style(position)) if *existing > position =>
                    *existing -= removed_rules,
                (CssomRuleRef::Other(other, existing), CssomRuleRef::Other(kind, position))
                    if *other == kind && *existing > position => *existing -= 1,
                _ => {}
            }
        }
        self.set_cssom_order(&order);
        self.shift_groups_for_delete(index, 1);
        Ok(())
    }

    // ── The CSSOM tree: grouping rules (cssom-1 §6.4.7 CSSGroupingRule) ──

    /// Groups strictly inside `parent` (`None`: every group).
    fn group_within(&self, group: usize, parent: Option<usize>) -> bool {
        let Some(parent) = parent else { return true; };
        let mut at = self.cssom_groups[group].parent;
        while let Some(index) = at {
            if index == parent { return true; }
            at = self.cssom_groups[index].parent;
        }
        false
    }

    /// `group` and its ancestors.
    /// The resolved contexts of `group` and its ancestors, outermost first,
    /// with a false `@supports` turned into `not all` so rules parsed in it
    /// are kept, inert.
    fn inert_context_chain(&self, group: Option<usize>) -> Vec<super::parser::GroupRule> {
        self.group_ancestors(group).into_iter().rev().map(|group| {
            let context = self.cssom_groups[group].context.clone();
            if context.enabled() { context } else { super::parser::GroupRule::Media("not all".to_string()) }
        }).collect()
    }

    /// The `cssText`s of a false `@supports` group's rules, parsed from its
    /// kept text (`CssomGroup::inert_source`); `None` for other groups.
    fn inert_group_css_rules(&self, group: usize) -> Option<Vec<String>> {
        if let Some(block) = self.cssom_groups.get(group)?.nested_block.as_deref() {
            return Some(super::parser::nested_style_rule_text(&self.cssom_groups[group].prelude, block).1);
        }
        let source = self.cssom_groups.get(group)?.inert_source.as_deref()?;
        let mut scratch = Stylesheet { quirks_unitless_lengths: self.quirks_unitless_lengths, ..Stylesheet::default() };
        scratch.parse_and_add_author_in_context(source, &self.inert_context_chain(Some(group)));
        scratch.grouped_css_rules(&[])
    }

    /// Before an edit at `path`, splice the rules of every false `@supports`
    /// group on it into the flat lists (inert under `not all`), so indices
    /// inside the group name real rules. Only scripts that edit such a group
    /// pay for the inert rules.
    fn materialize_inert_groups(&mut self, path: &[usize]) {
        for depth in 1..=path.len() {
            let Some(super::cssom_rules::CssomEntry::Group(group)) = self.cssom_entry_at(&path[..depth]) else { return };
            let Some(source) = self.cssom_groups[group].inert_source.take() else { continue };
            let chain = self.inert_context_chain(Some(group));
            let mut scratch = Stylesheet { quirks_unitless_lengths: self.quirks_unitless_lengths, ..Stylesheet::default() };
            scratch.parse_and_add_author_in_context(&source, &chain);
            if scratch.cssom_rule_refs().is_empty() && scratch.cssom_groups.is_empty() { continue; }
            let end = self.cssom_groups[group].end;
            self.splice_cssom_fragment(scratch, end, GroupPlace { parent: Some(group), first_after: None });
        }
    }

    fn group_ancestors(&self, group: Option<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = group;
        while let Some(index) = at {
            out.push(index);
            at = self.cssom_groups[index].parent;
        }
        out
    }

    /// Keep the group ranges in step with `n` flat leaves inserted at flat
    /// index `p`. With a `place` (a tree insertion) the groups enclosing the
    /// target list grow and the groups after the insertion point move; a
    /// flat insertion grows the groups that strictly contain `p` and moves
    /// those starting at or after it. Returns where groups added at that
    /// point go in the preorder list.
    fn shift_groups_for_insert(&mut self, p: usize, n: usize, place: Option<GroupPlace>) -> usize {
        if self.cssom_groups.is_empty() { return 0; }
        let ancestors = place.map(|place| self.group_ancestors(place.parent)).unwrap_or_default();
        let mut first_shifted = None;
        for index in 0..self.cssom_groups.len() {
            let (start, end) = (self.cssom_groups[index].start, self.cssom_groups[index].end);
            let (grow, shift) = match place {
                None => (start < p && p < end, start >= p),
                Some(_) if ancestors.contains(&index) => (true, false),
                Some(_) if start != p => (false, start > p),
                // An empty group at `p` before the target child stays put.
                Some(place) => (false, match place.first_after {
                    Some(first) => index >= first,
                    None => !self.group_within(index, place.parent),
                }),
            };
            let group = &mut self.cssom_groups[index];
            if shift {
                group.start += n;
                group.end += n;
                first_shifted.get_or_insert(index);
            } else if grow {
                group.end += n;
            }
        }
        first_shifted.unwrap_or(self.cssom_groups.len())
    }

    /// Keep the group ranges in step with the flat leaves `f..f + n` removed.
    fn shift_groups_for_delete(&mut self, f: usize, n: usize) {
        let shift = |bound: &mut usize| {
            if *bound >= f + n { *bound -= n; } else if *bound > f { *bound = f; }
        };
        for group in &mut self.cssom_groups {
            shift(&mut group.start);
            shift(&mut group.end);
        }
    }

    /// Whether the groups nest properly inside the flat list (tests).
    pub fn cssom_groups_well_formed(&self) -> bool {
        let len = self.cssom_rule_refs().len();
        self.cssom_groups.iter().enumerate().all(|(index, group)| {
            group.start <= group.end && group.end <= len && match group.parent {
                None => true,
                Some(parent) => parent < index && {
                    let outer = &self.cssom_groups[parent];
                    outer.start <= group.start && group.end <= outer.end
                },
            }
        })
    }

    /// The entries of one CSSOM rule list in the tree view: the sheet's
    /// `cssRules` (`None`) or a grouping rule's.
    pub fn cssom_children(&self, parent: Option<usize>) -> Vec<super::cssom_rules::CssomEntry> {
        self.cssom_children_in(&self.cssom_rule_refs(), parent)
    }

    fn cssom_children_in(&self, refs: &[super::cssom_rules::CssomRuleRef], parent: Option<usize>)
        -> Vec<super::cssom_rules::CssomEntry> {
        use super::cssom_rules::CssomEntry;
        let (low, high) = match parent {
            // A style rule's own flat rule leads its range; its children follow.
            Some(group) if self.cssom_groups[group].nested_block.is_some() =>
                ((self.cssom_groups[group].start + 1).min(self.cssom_groups[group].end), self.cssom_groups[group].end.min(refs.len())),
            Some(group) => (self.cssom_groups[group].start, self.cssom_groups[group].end.min(refs.len())),
            None => (0, refs.len()),
        };
        let mut groups = self.cssom_groups.iter().enumerate()
            .filter(|(_, group)| group.parent == parent)
            .map(|(index, group)| (index, group.start, group.end)).peekable();
        let mut out = Vec::new();
        let mut at = low;
        loop {
            if let Some(&(index, start, end)) = groups.peek() && start <= at {
                out.push(CssomEntry::Group(index));
                at = at.max(end);
                groups.next();
                continue;
            }
            if at >= high { break; }
            out.push(CssomEntry::Rule { flat: at, rule: refs[at] });
            at += 1;
        }
        out.extend(groups.map(|(index, ..)| CssomEntry::Group(index)));
        out
    }

    /// The entry at a tree `path` (child indices from the sheet down).
    pub fn cssom_entry_at(&self, path: &[usize]) -> Option<super::cssom_rules::CssomEntry> {
        use super::cssom_rules::CssomEntry;
        let refs = self.cssom_rule_refs();
        let mut parent = None;
        for (depth, index) in path.iter().enumerate() {
            let entry = *self.cssom_children_in(&refs, parent).get(*index)?;
            if depth + 1 == path.len() { return Some(entry); }
            let CssomEntry::Group(group) = entry else { return None; };
            parent = Some(group);
        }
        None
    }

    /// The grouping rule at `path`, if that entry is one.
    pub fn cssom_group_at(&self, path: &[usize]) -> Option<&super::cssom_rules::CssomGroup> {
        match self.cssom_entry_at(path)? {
            super::cssom_rules::CssomEntry::Group(group) => self.cssom_groups.get(group),
            super::cssom_rules::CssomEntry::Rule { .. } => None,
        }
    }

    /// The flat CSSOM index (`cssom_rule_refs`) of the rule at `path`, so
    /// the flat style-rule helpers can edit a rule inside a group.
    pub fn cssom_flat_index_at(&self, path: &[usize]) -> Option<usize> {
        match self.cssom_entry_at(path)? {
            super::cssom_rules::CssomEntry::Rule { flat, .. } => Some(flat),
            // A style rule with nested rules: its own flat rule leads its range.
            super::cssom_rules::CssomEntry::Group(group) if self.cssom_groups[group].nested_block.is_some() =>
                Some(self.cssom_groups[group].start),
            super::cssom_rules::CssomEntry::Group(_) => None,
        }
    }

    /// The list a tree path names: the sheet (empty path) or a group.
    fn cssom_list_at(&self, path: &[usize]) -> Result<Option<usize>, String> {
        if path.is_empty() { return Ok(None); }
        match self.cssom_entry_at(path) {
            Some(super::cssom_rules::CssomEntry::Group(group)) => Ok(Some(group)),
            Some(_) => Err("HierarchyRequestError".to_string()),
            None => Err("IndexSizeError".to_string()),
        }
    }

    fn cssom_entry_text_in(&self, refs: &[super::cssom_rules::CssomRuleRef],
        entry: super::cssom_rules::CssomEntry) -> String {
        use super::cssom_rules::CssomEntry;
        match entry {
            CssomEntry::Rule { rule, .. } => self.cssom_ref_text(rule),
            CssomEntry::Group(group) if self.cssom_groups[group].nested_block.is_some() =>
                super::parser::nested_style_rule_text(&self.cssom_groups[group].prelude,
                    self.cssom_groups[group].nested_block.as_deref().unwrap_or_default()).0,
            // Chrome 155: `@media x {\n  child\n  child\n}`, children not re-indented.
            CssomEntry::Group(group) => {
                let mut text = self.cssom_groups[group].css_text_head();
                text.push('\n');
                let children = self.inert_group_css_rules(group).unwrap_or_else(|| self.cssom_children_in(refs, Some(group))
                    .into_iter().map(|child| self.cssom_entry_text_in(refs, child)).collect());
                for child in children {
                    text.push_str("  ");
                    text.push_str(&child);
                    text.push('\n');
                }
                text.push('}');
                text
            }
        }
    }

    pub(crate) fn cssom_page_rule_index_at(&self, path: &[usize]) -> Option<usize> {
        use super::cssom_rules::{CssomEntry, CssomRuleKind, CssomRuleRef};
        if path.is_empty() { return None; }
        match self.cssom_entry_at(path)? {
            CssomEntry::Rule {
                rule: CssomRuleRef::Other(CssomRuleKind::Page, index),
                ..
            } => Some(index),
            _ => None,
        }
    }

    pub(crate) fn cssom_page_rule_at(&self, path: &[usize]) -> Option<&super::rule::PageRule> {
        self.page_rules.get(self.cssom_page_rule_index_at(path)?)
    }

    pub(crate) fn cssom_view_transition_rule_at(&self, path: &[usize])
        -> Option<&super::view_transition::ViewTransitionRule>
    {
        use super::cssom_rules::{CssomEntry, CssomRuleKind, CssomRuleRef};
        match self.cssom_entry_at(path)? {
            CssomEntry::Rule {
                rule: CssomRuleRef::Other(CssomRuleKind::ViewTransition, index), ..
            } => self.view_transition_rules.get(index),
            _ => None,
        }
    }

    /// `cssText` of the entry at `path`.
    pub fn cssom_text_at(&self, path: &[usize]) -> Option<String> {
        if let Some((&index, parent)) = path.split_last()
            && let Some(page) = self.cssom_page_rule_at(parent)
        {
            return page.css_rules().get(index).map(super::rule::PageMarginRule::css_text);
        }
        let entry = self.cssom_entry_at(path)?;
        Some(self.cssom_entry_text_in(&self.cssom_rule_refs(), entry))
    }

    /// `cssRules` in the tree view, serialized: the sheet's (empty path),
    /// where a grouping rule is one entry, or the grouping rule's at `path`.
    pub fn grouped_css_rules(&self, path: &[usize]) -> Option<Vec<String>> {
        if let Some(page) = self.cssom_page_rule_at(path) {
            return Some(page.css_rules().iter().map(super::rule::PageMarginRule::css_text).collect());
        }
        let parent = self.cssom_list_at(path).ok()?;
        if let Some(texts) = parent.and_then(|group| self.inert_group_css_rules(group)) { return Some(texts); }
        let refs = self.cssom_rule_refs();
        Some(self.cssom_children_in(&refs, parent).into_iter()
            .map(|entry| self.cssom_entry_text_in(&refs, entry)).collect())
    }

    /// `insertRule(text, index)` on the sheet (empty `path`) or on the
    /// grouping rule at `path` (cssom-1 §6.4.7, "insert a CSS rule"). A
    /// rule inserted into a group takes the group's context (media, layer,
    /// container, scope, starting style), parsed with the groups' resolved
    /// rules, so an anonymous layer keeps its name. `@import` and
    /// `@namespace` cannot go into a group.
    pub fn insert_rule_in(&mut self, path: &[usize], css_text: &str, index: usize, author_origin: bool)
        -> Result<usize, String> {
        use super::cssom_rules::CssomEntry;
        use super::parser::GroupRule;
        if let Some(page) = self.cssom_page_rule_index_at(path) {
            let rules = &mut self.page_rules[page].margin_rules;
            if index > rules.len() {
                return Err("IndexSizeError".into());
            }
            let rule = super::parser::parse_page_margin_rule_for_insert(css_text).map_err(str::to_string)?;
            rules.insert(index, rule);
            return Ok(index);
        }
        self.materialize_inert_groups(path);
        if let Some(source) = self.style_rule_source_at(path) {
            let (prelude, block) = source?;
            return self.edit_nested_style_rule(path, &prelude, &block, index, Some(css_text), author_origin)
                .map(|_| index);
        }
        let parent = self.cssom_list_at(path)?;
        let refs = self.cssom_rule_refs();
        let children = self.cssom_children_in(&refs, parent);
        if index > children.len() { return Err("IndexSizeError".to_string()); }
        let p = match children.get(index) {
            Some(CssomEntry::Rule { flat, .. }) => *flat,
            Some(CssomEntry::Group(group)) => self.cssom_groups[*group].start,
            None => parent.map_or(refs.len(), |group| self.cssom_groups[group].end),
        };
        let first_after = match children.get(index) { Some(CssomEntry::Group(group)) => Some(*group), _ => None };
        let place = GroupPlace { parent, first_after };
        let cleaned = strip_css_comments(css_text);
        let keyword = super::syntax::at_keyword(cleaned.trim_start()).map(|(name, _)| name.to_ascii_lowercase());
        let grouping = Self::is_grouping_rule_text(css_text);
        // A style rule with nested rules is one CSSOM rule over several flat
        // rules: it takes the fragment path, which records its group.
        let nests = keyword.is_none() && super::parser::style_rule_text_nests(css_text);
        if parent.is_none() && !grouping && !nests {
            return self.insert_rule_with_origin(css_text, p, author_origin, Some(place)).map(|_| index);
        }
        if super::syntax::has_cssom_rule_tail(&cleaned) {
            return Err("SyntaxError".to_string());
        }
        if parent.is_some() && matches!(keyword.as_deref(), Some("import" | "namespace")) {
            return Err("HierarchyRequestError".to_string());
        }
        // A false `@supports` keeps its inserted rules, inert.
        let mut chain: Vec<GroupRule> = self.group_ancestors(parent).into_iter().rev()
            .map(|group| self.cssom_groups[group].context.clone()).collect();
        for group in &mut chain {
            if !group.enabled() { *group = GroupRule::Media("not all".to_string()); }
        }
        let mut scratch = Stylesheet { quirks_unitless_lengths: self.quirks_unitless_lengths, ..Stylesheet::default() };
        if author_origin { scratch.parse_and_add_author_in_context(css_text, &chain); }
        else { scratch.parse_and_add_in_context(css_text, &chain); }
        let parsed = scratch.cssom_children(None);
        let is_group = matches!(parsed.as_slice(), [CssomEntry::Group(_)]);
        let nested_style = matches!(parsed.as_slice(), [CssomEntry::Group(group)]
            if scratch.cssom_groups[*group].nested_block.is_some());
        if parsed.len() != 1 || (grouping != is_group && !(nests && nested_style)) {
            return Err("SyntaxError".to_string());
        }
        if parent.is_none() && self.has_import_or_namespace(&refs[p..]) {
            return Err("HierarchyRequestError".to_string());
        }
        self.splice_cssom_fragment(scratch, p, place);
        Ok(index)
    }

    /// css-nesting-1 §3 `CSSStyleRule.insertRule`/`deleteRule` on the style
    /// rule at `path` (the group `group`, with nested rules): its block is
    /// edited in source (`parser::edit_nested_block`) and the rule is
    /// re-parsed in place, so the cascade's flat rules, the CSSOM tree and
    /// the rule's `cssText` all follow. A child that does not survive the
    /// re-parse (an invalid selector) is a `SyntaxError` and leaves the rule
    /// as it was.
    fn edit_nested_style_rule(&mut self, path: &[usize], prelude: &str, block: &str, index: usize,
        insert: Option<&str>, author_origin: bool) -> Result<(), String>
    {
        let before = super::parser::nested_style_rule_text(&prelude, &block).1.len();
        let edited = super::parser::edit_nested_block(block, index, insert).map_err(str::to_string)?;
        let expected = if insert.is_some() { before + 1 } else { before - 1 };
        let (outer, at) = path.split_at(path.len() - 1);
        let replace = |sheet: &mut Self, block: &str| -> Result<(), String> {
            sheet.delete_rule_in(outer, at[0])?;
            sheet.insert_rule_in(outer, &format!("{prelude} {{{block}}}"), at[0], author_origin).map(|_| ())
        };
        replace(self, &edited)?;
        let after = match self.cssom_entry_at(path) {
            Some(super::cssom_rules::CssomEntry::Group(group)) => self.cssom_groups[group].nested_block.as_deref()
                .map(|block| super::parser::nested_style_rule_text(prelude, block).1.len()),
            _ => Some(0),
        };
        if after != Some(expected) {
            replace(self, block)?;
            return Err("SyntaxError".to_string());
        }
        Ok(())
    }

    /// The selector and block source of the style rule at `path`, whose own
    /// `cssRules` an edit there changes: a rule with nested rules keeps its
    /// block (`CssomGroup::nested_block`); a plain one has only declarations,
    /// taken from its `cssText`. `None` for every other entry.
    ///
    /// Below a style rule with nested rules, the tree lists that rule's
    /// expanded flat rules, which are not its source children, so an edit
    /// there is `NotSupportedError` (only the outermost style rule's
    /// `cssRules` are editable).
    /// Whether an edit of the list at `path` edits a style rule's block
    /// (`style_rule_source_at`), which no flat edit mirrors.
    pub(crate) fn edits_style_rule_block(&self, path: &[usize]) -> bool {
        self.style_rule_source_at(path).is_some()
    }

    fn style_rule_source_at(&self, path: &[usize]) -> Option<Result<(String, String), String>> {
        use super::cssom_rules::{CssomEntry, CssomRuleRef};
        if path.is_empty() { return None; }
        for depth in 1..path.len() {
            if let Some(CssomEntry::Group(group)) = self.cssom_entry_at(&path[..depth])
                && self.cssom_groups[group].nested_block.is_some()
            {
                return Some(Err("NotSupportedError".to_string()));
            }
        }
        match self.cssom_entry_at(path)? {
            CssomEntry::Group(group) => {
                let group = &self.cssom_groups[group];
                Some(Ok((group.prelude.clone(), group.nested_block.as_deref()?.to_string())))
            }
            CssomEntry::Rule { rule: rule @ CssomRuleRef::Style(_), .. } => {
                let text = self.cssom_ref_text(rule);
                let (prelude, rest) = text.split_once('{')?;
                Some(Ok((prelude.trim().to_string(), rest.trim_end().strip_suffix('}')?.to_string())))
            }
            CssomEntry::Rule { .. } => None,
        }
    }

    /// Whether `css_text` starts a grouping rule (`@media … {`, not a
    /// `@layer a;` statement).
    pub(crate) fn is_grouping_rule_text(css_text: &str) -> bool {
        use super::cssom_rules::{CssomRuleKind, GroupingKind};
        let cleaned = strip_css_comments(css_text);
        super::syntax::at_keyword(cleaned.trim_start()).is_some_and(|(name, _)| GroupingKind::of_name(&name).is_some())
            && CssomRuleKind::of_rule_text(&cleaned) != Some(CssomRuleKind::Statement)
    }

    /// `deleteRule(index)` on the sheet (empty `path`) or the grouping rule
    /// at `path`. Deleting a grouping rule removes every rule inside it.
    pub fn delete_rule_in(&mut self, path: &[usize], index: usize) -> Result<(), String> {
        use super::cssom_rules::CssomEntry;
        if let Some(page) = self.cssom_page_rule_index_at(path) {
            let rules = &mut self.page_rules[page].margin_rules;
            if index >= rules.len() {
                return Err("IndexSizeError".into());
            }
            rules.remove(index);
            return Ok(());
        }
        self.materialize_inert_groups(path);
        if let Some(source) = self.style_rule_source_at(path) {
            let (prelude, block) = source?;
            return self.edit_nested_style_rule(path, &prelude, &block, index, None, true);
        }
        let parent = self.cssom_list_at(path)?;
        let Some(entry) = self.cssom_children(parent).get(index).copied() else {
            return Err("IndexSizeError".to_string());
        };
        match entry {
            CssomEntry::Rule { flat, .. } => self.delete_rule(flat),
            CssomEntry::Group(group) => {
                let (start, end) = (self.cssom_groups[group].start, self.cssom_groups[group].end);
                let count = 1 + (group + 1..self.cssom_groups.len())
                    .take_while(|&other| self.group_within(other, Some(group))).count();
                self.cssom_groups.drain(group..group + count);
                for other in &mut self.cssom_groups {
                    if let Some(parent) = other.parent.as_mut() && *parent > group { *parent -= count; }
                }
                for flat in (start..end).rev() { self.delete_rule(flat)?; }
                self.source_count += 1;
                Ok(())
            }
        }
    }

    /// Splice a parsed one-rule sheet into this one at flat CSSOM index `p`:
    /// its rules join each list before the next rule of that list at or
    /// after `p`, and its groups join the tree at `place`.
    fn splice_cssom_fragment(&mut self, mut scratch: Stylesheet, p: usize, place: GroupPlace) {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef};
        let order = self.cssom_rule_refs();
        let scratch_order = scratch.cssom_rule_refs();
        let slot = |kind: CssomRuleKind| CssomRuleKind::ALL.iter().position(|other| *other == kind).unwrap_or(0);
        let style_at = order[p..].iter().find_map(|entry| match entry {
            CssomRuleRef::Style(index) => Some(*index),
            CssomRuleRef::Other(..) => None,
        }).unwrap_or(self.rules.len());
        let kind_at = CssomRuleKind::ALL.map(|kind| order[p..].iter().find_map(|entry| match entry {
            CssomRuleRef::Other(other, index) if *other == kind => Some(*index),
            _ => None,
        }).unwrap_or(self.cssom_list_len(kind)));
        let added_style = scratch.rules.len();
        let added = CssomRuleKind::ALL.map(|kind| scratch.cssom_list_len(kind));
        fn splice<T>(list: &mut Vec<T>, at: usize, items: &mut Vec<T>) { list.splice(at..at, items.drain(..)); }
        splice(&mut self.rules, style_at, &mut scratch.rules);
        splice(&mut self.page_rules, kind_at[slot(CssomRuleKind::Page)], &mut scratch.page_rules);
        splice(&mut self.counter_styles, kind_at[slot(CssomRuleKind::CounterStyle)], &mut scratch.counter_styles);
        splice(&mut self.position_try, kind_at[slot(CssomRuleKind::PositionTry)], &mut scratch.position_try);
        splice(&mut self.view_transition_rules, kind_at[slot(CssomRuleKind::ViewTransition)],
            &mut scratch.view_transition_rules);
        splice(&mut self.font_feature_values, kind_at[slot(CssomRuleKind::FontFeatureValues)],
            &mut scratch.font_feature_values);
        splice(&mut self.font_palette_values, kind_at[slot(CssomRuleKind::FontPaletteValues)],
            &mut scratch.font_palette_values);
        splice(&mut self.keyframe_rules, kind_at[slot(CssomRuleKind::Keyframes)], &mut scratch.keyframe_rules);
        splice(&mut self.font_faces, kind_at[slot(CssomRuleKind::FontFace)], &mut scratch.font_faces);
        splice(&mut self.inert_font_faces, kind_at[slot(CssomRuleKind::InertFontFace)], &mut scratch.inert_font_faces);
        splice(&mut self.property_registrations, kind_at[slot(CssomRuleKind::Property)],
            &mut scratch.property_registrations);
        splice(&mut self.statement_rules, kind_at[slot(CssomRuleKind::Statement)], &mut scratch.statement_rules);
        for name in std::mem::take(&mut scratch.layer_order) {
            if !self.layer_order.iter().any(|known| *known == name) { self.layer_order.push(name); }
        }
        self.layer_declarations.append(&mut scratch.layer_declarations);
        let shift = |entry: CssomRuleRef| match entry {
            CssomRuleRef::Style(index) if index >= style_at => CssomRuleRef::Style(index + added_style),
            CssomRuleRef::Other(kind, index) if index >= kind_at[slot(kind)] =>
                CssomRuleRef::Other(kind, index + added[slot(kind)]),
            entry => entry,
        };
        let mut new_order: Vec<CssomRuleRef> = order[..p].iter().map(|entry| shift(*entry)).collect();
        new_order.extend(scratch_order.iter().map(|entry| match *entry {
            CssomRuleRef::Style(index) => CssomRuleRef::Style(style_at + index),
            CssomRuleRef::Other(kind, index) => CssomRuleRef::Other(kind, kind_at[slot(kind)] + index),
        }));
        new_order.extend(order[p..].iter().map(|entry| shift(*entry)));
        self.set_cssom_order(&new_order);
        let at = self.shift_groups_for_insert(p, scratch_order.len(), Some(place));
        let groups: Vec<_> = std::mem::take(&mut scratch.cssom_groups).into_iter().map(|mut group| {
            group.start += p;
            group.end += p;
            group.parent = match group.parent { None => place.parent, Some(inner) => Some(inner + at) };
            group
        }).collect();
        let count = groups.len();
        for group in &mut self.cssom_groups {
            if let Some(parent) = group.parent.as_mut() && *parent >= at { *parent += count; }
        }
        self.cssom_groups.splice(at..at, groups);
        if added[slot(CssomRuleKind::Keyframes)] != 0 {
            self.keyframe_selection_dirty = true;
            self.resolve_keyframes();
        }
        if added[slot(CssomRuleKind::Property)] != 0 { self.resolve_property_registrations(); }
        self.source_count += 1;
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
    }

    /// The FLAT CSSOM leaf list (grouping rules list their rules inline;
    /// the tree-shaped `cssRules` is `grouped_css_rules`), serialized as
    /// `CSSRule.cssText`, with the page, counter-style, position-try, font-feature-values and keyframes
    /// rules at their source positions among the style rules.
    pub fn css_rules(&self) -> Vec<String> {
        self.cssom_rule_refs().into_iter().map(|entry| self.cssom_ref_text(entry)).collect()
    }

    /// `cssText` of one flat CSSOM leaf.
    pub(crate) fn cssom_ref_text(&self, entry: super::cssom_rules::CssomRuleRef) -> String {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef};
        match entry {
            // Namespaced `attr()` names serialize as written (`p|x`).
            CssomRuleRef::Style(index) =>
                super::arbitrary_substitution::unmark_attr_namespaces(&self.style_rule_group_text(index)).into_owned(),
            CssomRuleRef::Other(CssomRuleKind::Page, index) => self.page_rules[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::CounterStyle, index) => self.counter_styles[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::PositionTry, index) => self.position_try[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::ViewTransition, index) => self.view_transition_rules[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::FontFeatureValues, index) => self.font_feature_values[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::FontPaletteValues, index) => self.font_palette_values[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::Keyframes, index) => self.keyframe_rules[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::FontFace, index) => self.font_faces[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::InertFontFace, index) => self.inert_font_faces[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::Property, index) => self.property_registrations[index].css_text(),
            CssomRuleRef::Other(CssomRuleKind::Statement, index) => self.statement_rules[index].css_text(),
        }
    }

    /// CSSOM-like `CSSStyleRule.selectorText` setter for the style rule (or
    /// selector list) at rule-list `index` (cssom-1 §6.4.3): the new list
    /// replaces the old one and keeps the declarations and the rule's
    /// grouping context (media, layer, container, scope). An invalid list,
    /// or an index that is not a style rule, changes nothing (`false`).
    pub fn set_style_rule_selector_text(&mut self, index: usize, text: &str) -> bool {
        use super::cssom_rules::CssomRuleRef;
        let mut order = self.cssom_rule_refs();
        let Some(CssomRuleRef::Style(position)) = order.get(index).copied() else { return false; };
        let end = self.style_rule_group_end(position);
        let Some(parsed) = parse_stylesheet_cleaned(&format!("{} {{ }}", strip_css_comments(text))) else {
            return false;
        };
        let one_list = parsed.len() == 1
            || (parsed.len() > 1 && parsed[0].selector_list.0 != 0
                && parsed.iter().all(|rule| rule.selector_list == parsed[0].selector_list));
        if !one_list { return false; }
        let template = self.rules[position].clone();
        let boost = if template.specificity >= AUTHOR_ORIGIN_BOOST { AUTHOR_ORIGIN_BOOST } else { 0 };
        let replacements: Vec<CssRule> = parsed.into_iter().map(|mut rule| {
            rule.declarations = template.declarations.clone();
            rule.important_declarations = template.important_declarations.clone();
            rule.specificity = rule.specificity.saturating_add(boost);
            rule.layer = template.layer.clone();
            rule.layer_rank = template.layer_rank;
            rule.media_condition = template.media_condition.clone();
            rule.container_condition = template.container_condition.clone();
            rule.nested_container_conditions = template.nested_container_conditions.clone();
            rule.container_name = template.container_name.clone();
            rule.scope_selector = template.scope_selector.clone();
            rule.scope_limit_selector = template.scope_limit_selector.clone();
            rule.scopes = template.scopes.clone();
            rule.has_var_refs = template.has_var_refs;
            rule.has_custom_properties = template.has_custom_properties;
            rule.has_revert_value = template.has_revert_value;
            rule.starting_style = template.starting_style;
            rule
        }).collect();
        let added = replacements.len();
        let removed = end - position;
        self.rules.splice(position..end, replacements);
        for entry in &mut order {
            if let CssomRuleRef::Style(existing) = entry && *existing > position {
                *existing = *existing + added - removed;
            }
        }
        self.set_cssom_order(&order);
        self.source_count += 1;
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
        true
    }

    /// The rule-list position of style rule `index`, if it is one.
    fn style_rule_position(&self, index: usize) -> Option<usize> {
        match self.cssom_rule_refs().get(index).copied() {
            Some(super::cssom_rules::CssomRuleRef::Style(position)) => Some(position),
            _ => None,
        }
    }

    /// The CSSOM property name: custom properties keep their case.
    fn cssom_property_name(name: &str) -> String {
        let name = name.trim();
        if name.starts_with("--") { name.to_string() } else { name.to_ascii_lowercase() }
    }

    /// CSSOM-like `CSSStyleRule.style.getPropertyValue()`/`getPropertyPriority()`
    /// for the style rule at rule-list `index`: the declared value of `name`
    /// and whether it is `!important`. Shorthands are not assembled from
    /// longhands.
    pub fn style_rule_property(&self, index: usize, name: &str) -> Option<(String, bool)> {
        let rule = &self.rules[self.style_rule_position(index)?];
        let name = Self::cssom_property_name(name);
        let unmark = |value: &String| super::arbitrary_substitution::unmark_attr_namespaces(value).into_owned();
        if let Some(value) = rule.important_declarations.get(&name) { return Some((unmark(value), true)); }
        rule.declarations.get(&name).map(|value| (unmark(value), false))
    }

    /// CSSOM-like `CSSStyleRule.style.setProperty()` on the style rule (or
    /// selector list) at rule-list `index` (cssom-1 §6.7.1): a valid value
    /// replaces the declaration in place (or appends one) and sets its
    /// priority; an empty value removes it. An invalid value or priority, or
    /// an index that is not a style rule, changes nothing (`false`).
    pub fn set_style_rule_property(&mut self, index: usize, name: &str, value: &str, priority: &str) -> bool {
        let Some(position) = self.style_rule_position(index) else { return false; };
        let name = Self::cssom_property_name(name);
        let value = value.trim();
        if value.is_empty() { return self.remove_style_rule_property(index, &name).is_some(); }
        let important = match priority.trim() {
            "" => false,
            priority if priority.eq_ignore_ascii_case("important") => true,
            _ => return false,
        };
        if !super::parser::supports_declaration_matches(&name, value) { return false; }
        let value = super::parser::declaration_value_text(&name, value);
        let end = self.style_rule_group_end(position);
        for rule in &mut self.rules[position..end] {
            let (target, other) = if important {
                (&mut rule.important_declarations, &mut rule.declarations)
            } else {
                (&mut rule.declarations, &mut rule.important_declarations)
            };
            other.retain_declarations(|property, _| property != name);
            if !target.rewrite_values(|property, _| (property == name).then(|| value.clone())) {
                target.append_source(name.clone(), value.clone());
            }
            rule.compile_declarations();
        }
        self.note_style_rules_changed();
        true
    }

    /// CSSOM-like `CSSStyleRule.style.removeProperty()`: the removed
    /// declaration's value, or `None` when the rule had none.
    pub fn remove_style_rule_property(&mut self, index: usize, name: &str) -> Option<String> {
        let (old, _) = self.style_rule_property(index, name)?;
        let position = self.style_rule_position(index)?;
        let name = Self::cssom_property_name(name);
        let end = self.style_rule_group_end(position);
        for rule in &mut self.rules[position..end] {
            rule.declarations.retain_declarations(|property, _| property != name);
            rule.important_declarations.retain_declarations(|property, _| property != name);
            rule.compile_declarations();
        }
        self.note_style_rules_changed();
        Some(old)
    }

    fn note_style_rules_changed(&mut self) {
        self.source_count += 1;
        self.idx_dirty = true;
        self.idx_rule_flags.clear();
    }

    /// Mutate one `CSSKeyframesRule` (`appendRule`/`deleteRule`), then
    /// re-resolve the keyframes animations use. `None` for an out-of-range index.
    pub(crate) fn with_keyframes_rule<R>(&mut self, index: usize,
        edit: impl FnOnce(&mut super::keyframes::KeyframeRule) -> R) -> Option<R> {
        let rule = self.keyframe_rules.get_mut(index)?;
        let result = edit(rule);
        self.keyframe_selection_dirty = true;
        self.resolve_keyframes();
        Some(result)
    }

    /// One past the last rule of the selector list that starts at `index`.
    fn style_rule_group_end(&self, index: usize) -> usize {
        let list = self.rules[index].selector_list;
        let mut end = index + 1;
        if list.0 != 0 {
            while end < self.rules.len() && self.rules[end].selector_list == list { end += 1; }
        }
        end
    }

    /// `CSSStyleRule.cssText` of the rule (or selector list) at `index`:
    /// the selectors joined with `, ` and the shared declarations.
    fn style_rule_group_text(&self, index: usize) -> String {
        let end = self.style_rule_group_end(index);
        if end == index + 1 { return crate::html::serialize_rule(&self.rules[index]); }
        let mut first = Self::probe_rule(&self.rules[index]);
        first.original_selector = self.rules[index..end].iter()
            .map(|rule| rule.original_selector.as_str()).collect::<Vec<_>>().join(", ");
        crate::html::serialize_rule(&first)
    }

    pub(crate) fn cssom_list_len(&self, kind: super::cssom_rules::CssomRuleKind) -> usize {
        use super::cssom_rules::CssomRuleKind;
        match kind {
            CssomRuleKind::Page => self.page_rules.len(),
            CssomRuleKind::CounterStyle => self.counter_styles.len(),
            CssomRuleKind::PositionTry => self.position_try.len(),
            CssomRuleKind::ViewTransition => self.view_transition_rules.len(),
            CssomRuleKind::FontFeatureValues => self.font_feature_values.len(),
            CssomRuleKind::FontPaletteValues => self.font_palette_values.len(),
            CssomRuleKind::Keyframes => self.keyframe_rules.len(),
            CssomRuleKind::FontFace => self.font_faces.len(),
            CssomRuleKind::InertFontFace => self.inert_font_faces.len(),
            CssomRuleKind::Property => self.property_registrations.len(),
            CssomRuleKind::Statement => self.statement_rules.len(),
        }
    }

    /// The CSSOM rule list (`cssRules`): style rules with a selector, and the
    /// per-kind at-rules at their recorded positions. An at-rule with no
    /// recorded position (added to its list directly) comes last.
    pub fn cssom_rule_refs(&self) -> Vec<super::cssom_rules::CssomRuleRef> {
        use super::cssom_rules::{CssomRuleKind, CssomRuleRef};
        let mut seen: Vec<Vec<bool>> = CssomRuleKind::ALL.iter().map(|kind| vec![false; self.cssom_list_len(*kind)]).collect();
        let kind_slot = |kind: CssomRuleKind| CssomRuleKind::ALL.iter().position(|other| *other == kind).unwrap_or(0);
        let mut slots = self.cssom_order.clone();
        slots.sort_by_key(|slot| slot.anchor);
        let mut out = Vec::with_capacity(self.rules.len() + slots.len());
        let mut push_slot = |out: &mut Vec<CssomRuleRef>, slot: &super::cssom_rules::CssomSlot| {
            if let Some(flag) = seen[kind_slot(slot.kind)].get_mut(slot.index) && !*flag {
                *flag = true;
                out.push(CssomRuleRef::Other(slot.kind, slot.index));
            }
        };
        let mut next = 0;
        for (index, rule) in self.rules.iter().enumerate() {
            while next < slots.len() && slots[next].anchor <= index {
                push_slot(&mut out, &slots[next]);
                next += 1;
            }
            // The rules of one selector list are one entry.
            let continues_list = rule.selector_list.0 != 0 && index > 0
                && self.rules[index - 1].selector_list == rule.selector_list;
            if !continues_list && crate::html::serializer::rule_has_selector_text(rule) {
                out.push(CssomRuleRef::Style(index));
            }
        }
        for slot in &slots[next..] { push_slot(&mut out, slot); }
        for (kind, flags) in CssomRuleKind::ALL.iter().zip(&seen) {
            for (index, flag) in flags.iter().enumerate() {
                if !*flag { out.push(CssomRuleRef::Other(*kind, index)); }
            }
        }
        out
    }

    /// Record `order` (a complete rule list) as the at-rules' positions.
    fn set_cssom_order(&mut self, order: &[super::cssom_rules::CssomRuleRef]) {
        use super::cssom_rules::{CssomRuleRef, CssomSlot};
        let mut next_style = self.rules.len();
        let mut slots = Vec::new();
        for entry in order.iter().rev() {
            match *entry {
                CssomRuleRef::Style(index) => next_style = index,
                CssomRuleRef::Other(kind, index) => slots.push(CssomSlot { kind, index, anchor: next_style }),
            }
        }
        slots.reverse();
        self.cssom_order = slots;
    }

    /// Append the positions one parse recorded: `rules_before` style rules
    /// and `lists_before` at-rules of each kind preceded it.
    fn push_recorded_cssom_order(&mut self, recorded: super::parser::RuleOrderRecorder, rules_before: usize,
        lists_before: [usize; super::cssom_rules::CssomRuleKind::ALL.len()]) {
        use super::cssom_rules::{CssomRuleKind, CssomSlot};
        let mut statements = recorded.statements;
        statements.sort_by_key(|(offset, _)| *offset);
        self.statement_rules.extend(statements.into_iter().map(|(_, rule)| rule));
        let mut recorded_rules = recorded.rules;
        recorded_rules.sort_by_key(|(_, offset)| *offset);
        let mut counts = lists_before;
        for (kind, offset) in &recorded_rules {
            let slot = CssomRuleKind::ALL.iter().position(|other| other == kind).unwrap_or(0);
            let anchor = rules_before + recorded.style_offsets.partition_point(|style| style < offset);
            self.cssom_order.push(CssomSlot { kind: *kind, index: counts[slot], anchor: anchor.min(self.rules.len()) });
            counts[slot] += 1;
        }
        if !recorded.groups.is_empty() {
            self.push_recorded_groups(recorded.groups, &recorded.style_offsets, &recorded_rules, rules_before, lists_before);
        }
    }

    /// Turn the grouping rules one parse recorded (byte spans) into ranges
    /// over the flat CSSOM list, from the source offsets of the leaves the
    /// same parse added.
    fn push_recorded_groups(&mut self, mut recorded: Vec<super::parser::RecordedGroup>, style_offsets: &[usize],
        recorded_rules: &[(super::cssom_rules::CssomRuleKind, usize)], rules_before: usize, lists_before: [usize; super::cssom_rules::CssomRuleKind::ALL.len()]) {
        use super::cssom_rules::{CssomGroup, CssomRuleKind, CssomRuleRef};
        let slot = |kind: CssomRuleKind| CssomRuleKind::ALL.iter().position(|other| *other == kind).unwrap_or(0);
        let mut kind_offsets: [Vec<usize>; CssomRuleKind::ALL.len()] = Default::default();
        for (kind, offset) in recorded_rules { kind_offsets[slot(*kind)].push(*offset); }
        // The source offset of each flat leaf this parse added, in list order.
        let refs = self.cssom_rule_refs();
        let mut base = None;
        let mut offsets = Vec::new();
        for (flat, entry) in refs.iter().enumerate() {
            let offset = match *entry {
                CssomRuleRef::Style(index) if index >= rules_before => style_offsets.get(index - rules_before).copied(),
                CssomRuleRef::Other(kind, index) if index >= lists_before[slot(kind)] =>
                    kind_offsets[slot(kind)].get(index - lists_before[slot(kind)]).copied(),
                _ => None,
            };
            if let Some(offset) = offset {
                base.get_or_insert(flat);
                offsets.push(offset);
            } else if base.is_some() {
                break;
            }
        }
        let base = base.unwrap_or(refs.len());
        recorded.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        let mut open: Vec<(usize, usize)> = Vec::new();
        for group in recorded {
            while open.last().is_some_and(|(_, end)| *end <= group.start) { open.pop(); }
            let index = self.cssom_groups.len();
            self.cssom_groups.push(CssomGroup {
                kind: group.kind,
                prelude: group.prelude,
                context: group.context,
                parent: open.last().map(|(parent, _)| *parent),
                start: base + offsets.iter().filter(|offset| **offset < group.start).count(),
                end: base + offsets.iter().filter(|offset| **offset < group.end).count(),
                inert_source: group.inert.map(String::into_boxed_str),
                nested_block: group.nested_block.map(String::into_boxed_str),
            });
            open.push((index, group.end));
        }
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
        self.parse_and_add_author_with_namespaces(css, groups, &mut super::parser::NamespaceState::default());
    }

    fn parse_and_add_author_with_namespaces(&mut self, css: &str, groups: &[super::parser::GroupRule],
        namespaces: &mut super::parser::NamespaceState) {
        let before = self.rules.len();
        let before_counters = self.counter_styles.len();
        let before_keyframes = self.keyframe_rules.len();
        let before_statements = self.statement_rules.len();
        self.parse_and_add_with_namespaces(css, groups, namespaces);
        for rule in &mut self.statement_rules[before_statements..] { rule.author_origin = true; }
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

    /// Merge the HTML parser's author sheet (its inline `<style>`s) into this
    /// UA sheet. The destructuring names every field, so a field added to
    /// `Stylesheet` fails to compile here until the merge decides about it:
    /// the field-by-field copy this replaces dropped `@position-try`,
    /// `@font-feature-values` and `@font-palette-values`, which markup-built
    /// shadow trees (`attachShadow()` + `innerHTML`) then never had.
    pub(crate) fn absorb_parsed_author(&mut self, parsed: Stylesheet) {
        let Stylesheet {
            rules, variables, source_count, keyframes, keyframe_rules, font_faces, inert_font_faces,
            font_feature_values, font_palette_values, position_try, view_transition_rules, page_rules, statement_rules,
            counter_styles, property_registrations, layer_declarations, layer_order,
            // Derived from the rules or the environment, rebuilt by this sheet.
            quirks_unitless_lengths: _, root_variable_preparation: _, enclosing_counter_styles: _,
            tree_scope: _, cssom_order: _, cssom_groups: _, streamed_cssom_open: _, streamed_outer_ends: _,
            streamed_adopt: _, registered_properties: _, counter_style_viewport: _,
            keyframe_selection_dirty: _, keyframe_conditions: _, keyframe_layer_conditions: _,
            keyframe_layer_names: _, idx_by_id: _, idx_by_class: _, idx_by_tag: _, idx_by_attribute: _,
            idx_universal: _, idx_rule_flags: _, idx_root_variable_rules: _, indexed_source_rules: _,
            prepared_index_identity: _, idx_dirty: _, layer_viewport: _, media_device_pixel_ratio: _,
            print_media_size: _,
            indexed_layer_order: _, inspect_mode: _, eager_backdrops: _, unshared_selections: _,
            has_sibling_sensitive_rules: _, has_ancestor_has_rules: _, has_hover_descendant_rules: _,
            has_value_state_rules: _, has_arbitrary_substitution: _, has_tree_counting: _,
            native_state_rules: _, root_line_height: _, root_zoom: _, normal_line_heights: _, generation: _,
        } = parsed;
        // Author rules must always win over UA rules regardless of selector
        // specificity — see `css::AUTHOR_ORIGIN_BOOST`.
        self.push_author_rules(rules);
        for (name, value) in variables { self.variables.insert(name, value); }
        self.source_count += source_count;
        self.keyframes.extend(keyframes);
        self.keyframe_rules.extend(keyframe_rules.into_iter().map(|mut rule| { rule.author_origin = true; rule }));
        self.font_faces.extend(font_faces);
        self.inert_font_faces.extend(inert_font_faces);
        self.font_feature_values.extend(font_feature_values);
        self.font_palette_values.extend(font_palette_values);
        self.position_try.extend(position_try);
        self.view_transition_rules.extend(view_transition_rules);
        self.page_rules.extend(page_rules);
        // `@import`/`@namespace`/`@layer` statements for the CSSOM rule list.
        self.statement_rules.extend(statement_rules.into_iter().map(|mut rule| { rule.author_origin = true; rule }));
        self.counter_styles.extend(counter_styles);
        self.property_registrations.extend(property_registrations);
        self.layer_declarations.extend(layer_declarations);
        for name in layer_order {
            if !self.layer_order.contains(&name) { self.layer_order.push(name); }
        }
        self.resolve_keyframes();
    }

    /// Append already-parsed rules as author-origin.
    pub fn push_author_rules(&mut self, rules: impl IntoIterator<Item = CssRule>) {
        let before = self.rules.len();
        for mut rule in rules {
            rule.specificity = rule.specificity.saturating_add(AUTHOR_ORIGIN_BOOST);
            self.admit_rule(&mut rule);
            self.rules.push(rule);
        }
        if self.rules.len() != before {
            self.idx_dirty = true;
        }
    }

    /// Append an already-parsed stylesheet fragment. Resource workers use this
    /// to hand the document a parsed CSS handle instead of forcing the UI frame
    /// to parse a full external stylesheet synchronously.
    /// Whether the sheet holds a prelude-less `@scope` block (`@scope {…}`
    /// or `@scope to (…) {…}`): one pass over the rules' (almost always
    /// empty) scope frames, no allocation.
    pub(crate) fn has_implicit_scopes(&self) -> bool {
        self.rules.iter().any(|rule| rule.scopes.iter().any(|frame| frame.root.is_none()))
    }

    /// Give the prelude-less `@scope` frames of `rules[first..]` their
    /// scoping root `root`: the owning `<style>`'s parent element, or the
    /// shadow host for a `<style>` directly in a shadow root (css-cascade-6
    /// §2.2.1). Call it on the owner's own copy: parsed sheets are shared by
    /// text between owners.
    pub(crate) fn scope_implicit_roots_from(&mut self, first: usize, root: u32) {
        if root == 0 || !self.has_implicit_scopes() {
            return;
        }
        for rule in self.rules.iter_mut().skip(first) {
            for frame in &mut rule.scopes {
                if frame.root.is_none() && frame.implicit_root.is_none() {
                    frame.implicit_root = Some(root);
                }
            }
        }
    }

    pub fn append_fragment(&mut self, mut fragment: Stylesheet) {
        let before = self.rules.len();
        self.retain_fragment_compilation_sources(before, &fragment);
        let lists_before = super::cssom_rules::CssomRuleKind::ALL.map(|kind| self.cssom_list_len(kind));
        let streamed = !fragment.streamed_cssom_open.is_empty() || !self.streamed_cssom_open.is_empty()
            || !fragment.streamed_outer_ends.is_empty();
        if !fragment.cssom_groups.is_empty() || streamed {
            let flat_before = self.cssom_rule_refs().len();
            let groups_before = self.cssom_groups.len();
            self.cssom_groups.extend(std::mem::take(&mut fragment.cssom_groups).into_iter().map(|mut group| {
                group.start += flat_before;
                group.end += flat_before;
                group.parent = group.parent.map(|parent| parent + groups_before);
                group
            }));
            if streamed { self.join_streamed_fragment(&fragment, flat_before, groups_before); }
        }
        for mut slot in std::mem::take(&mut fragment.cssom_order) {
            let kind = super::cssom_rules::CssomRuleKind::ALL.iter().position(|other| *other == slot.kind).unwrap_or(0);
            slot.index += lists_before[kind];
            slot.anchor += before;
            self.cssom_order.push(slot);
        }
        // Every field is named (no `..`): a field added to `Stylesheet`
        // fails to compile here until this merge decides about it.
        let Stylesheet {
            mut rules, variables, source_count, keyframes, keyframe_rules, font_faces, inert_font_faces,
            font_feature_values, font_palette_values, position_try, view_transition_rules, page_rules, statement_rules,
            counter_styles, property_registrations, layer_declarations, layer_order,
            // Moved above (CSSOM bookkeeping), or derived and rebuilt here.
            cssom_order: _, cssom_groups: _, streamed_cssom_open: _, streamed_outer_ends: _, streamed_adopt: _,
            quirks_unitless_lengths: _, root_variable_preparation: _, enclosing_counter_styles: _,
            tree_scope: _, registered_properties: _, counter_style_viewport: _,
            keyframe_selection_dirty: _, keyframe_conditions: _, keyframe_layer_conditions: _,
            keyframe_layer_names: _, idx_by_id: _, idx_by_class: _, idx_by_tag: _, idx_by_attribute: _,
            idx_universal: _, idx_rule_flags: _, idx_root_variable_rules: _, indexed_source_rules: _,
            prepared_index_identity: _, idx_dirty: _, layer_viewport: _, media_device_pixel_ratio: _,
            print_media_size: _,
            indexed_layer_order: _, inspect_mode: _, eager_backdrops: _, unshared_selections: _,
            has_sibling_sensitive_rules: _, has_ancestor_has_rules: _, has_hover_descendant_rules: _,
            has_value_state_rules: _, has_arbitrary_substitution: _, has_tree_counting: _,
            native_state_rules: _, root_line_height: _, root_zoom: _, normal_line_heights: _, generation: _,
        } = fragment;
        self.keyframe_selection_dirty |= !keyframes.is_empty() || !keyframe_rules.is_empty();
        self.variables.extend(variables);
        self.source_count += source_count;
        self.font_faces.extend(font_faces);
        self.inert_font_faces.extend(inert_font_faces);
        self.font_feature_values.extend(font_feature_values);
        self.font_palette_values.extend(font_palette_values);
        self.position_try.extend(position_try);
        self.view_transition_rules.extend(view_transition_rules);
        self.page_rules.extend(page_rules);
        self.statement_rules.extend(statement_rules);
        self.counter_styles.extend(counter_styles);
        self.property_registrations.extend(property_registrations);
        self.keyframes.extend(keyframes);
        self.keyframe_rules.extend(keyframe_rules);
        self.layer_declarations.extend(layer_declarations);
        for name in layer_order {
            if !self.layer_order.contains(&name) { self.layer_order.push(name); }
        }
        for rule in &mut rules { self.admit_rule(rule); }
        self.rules.append(&mut rules);
        self.resolve_keyframes();
        self.resolve_property_registrations();
        if self.rules.len() != before {
            self.idx_dirty = true;
        }
    }

    pub(crate) fn is_plain_rules_fragment(&self) -> bool {
        self.variables.is_empty()
            && self.font_faces.is_empty()
            && self.inert_font_faces.is_empty()
            && self.font_feature_values.is_empty()
            && self.font_palette_values.is_empty()
            && self.position_try.is_empty()
            && self.view_transition_rules.is_empty()
            && self.page_rules.is_empty()
            && self.statement_rules.is_empty()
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
            let count = fragment.rules.len();
            // The fragment's leaves enter the flat CSSOM list before the
            // first listed rule at or after `at`.
            let groups = (!self.cssom_groups.is_empty() || !fragment.cssom_groups.is_empty()).then(|| {
                let refs = self.cssom_rule_refs();
                let p = refs.iter().position(|entry| match entry {
                    super::cssom_rules::CssomRuleRef::Style(index) => *index >= at,
                    super::cssom_rules::CssomRuleRef::Other(_, _) => false,
                }).unwrap_or(refs.len());
                (p, fragment.cssom_rule_refs().len(), std::mem::take(&mut fragment.cssom_groups))
            });
            for slot in &mut self.cssom_order {
                if slot.anchor > at { slot.anchor += count; }
            }
            self.rules.splice(at..at, fragment.rules.drain(..));
            if let Some((p, added, groups)) = groups {
                let place = self.shift_groups_for_insert(p, added, None);
                let total = groups.len();
                for group in &mut self.cssom_groups {
                    if let Some(parent) = group.parent.as_mut() && *parent >= place { *parent += total; }
                }
                self.cssom_groups.splice(place..place, groups.into_iter().map(|mut group| {
                    group.start += p;
                    group.end += p;
                    group.parent = group.parent.map(|parent| parent + place);
                    group
                }));
            }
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
        let resolved = super::selector::namespace::resolve_urls(css, css_base_url);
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
        self.parse_and_add_streamed_group_with_namespaces(css, css_base_url, media, groups,
            &mut super::parser::NamespaceState::default());
    }

    /// A streamed grouping rule opened (`CssStreamUnit::Open`): `chain` is
    /// the open groups, this one last, `header` its text before `{`. It gets
    /// an empty CSSOM group inside the enclosing open one; the units parsed
    /// in it grow it (`parse_and_add_streamed_group_with_namespaces`), so a
    /// streamed sheet lists the tree a whole parse would.
    pub(crate) fn open_streamed_cssom_group(&mut self, chain: &[super::parser::GroupRule], header: &str) {
        use super::cssom_rules::{CssomGroup, GroupingKind};
        use super::parser::GroupRule;
        let Some(context) = chain.last() else { return };
        self.begin_streamed_unit(chain.len() - 1);
        let header = header.trim();
        let (name, prelude) = super::syntax::at_keyword(header)
            .map_or((String::new(), header), |(name, end)| (name.into_owned(), &header[end..]));
        let kind = GroupingKind::of_name(&name).unwrap_or(match context {
            GroupRule::Media(_) => GroupingKind::Media,
            GroupRule::Supports(_) => GroupingKind::Supports,
            GroupRule::Container { .. } => GroupingKind::Container,
            GroupRule::Scope(_) => GroupingKind::Scope,
            GroupRule::Layer(_) => GroupingKind::Layer,
            GroupRule::StartingStyle => GroupingKind::StartingStyle,
        });
        let at = self.cssom_rule_refs().len();
        let parent = self.streamed_cssom_open.last().copied().flatten();
        let prelude = if kind == GroupingKind::Container {
            super::container_text::serialize_container_prelude(prelude)
        } else {
            prelude.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
        };
        self.cssom_groups.push(CssomGroup { kind, prelude,
            context: context.clone(), parent, start: at, end: at, inert_source: None, nested_block: None });
        let group = self.cssom_groups.len() - 1;
        if let Some(None) = self.streamed_cssom_open.last() {
            self.streamed_adopt.push((group, self.streamed_cssom_open.len() - 1));
        }
        self.streamed_cssom_open.push(Some(group));
    }

    pub(crate) fn parse_and_add_streamed_group_with_namespaces(
        &mut self, css: &str, css_base_url: &str,
        media: &super::media_query::MediaConditions, groups: &[super::parser::GroupRule],
        namespaces: &mut super::parser::NamespaceState,
    ) {
        let groups_before = self.begin_streamed_unit(groups.len());
        self.parse_and_add_streamed_unit(css, css_base_url, media, groups, namespaces);
        self.end_streamed_unit(groups_before);
    }

    /// Before a streamed unit inside `depth` open groups: groups deeper than
    /// that have closed. Returns the group count for `end_streamed_unit`.
    /// `append_fragment` of a stream batch: groups the batch left open at
    /// levels an earlier batch opened grow over its leaves and adopt its
    /// groups, and the batch's open chain becomes this sheet's.
    fn join_streamed_fragment(&mut self, fragment: &Stylesheet, flat_before: usize, groups_before: usize) {
        let open = std::mem::take(&mut self.streamed_cssom_open);
        let resolve = |level: usize| open.get(level).copied().flatten();
        for (level, end) in fragment.streamed_outer_ends.iter().enumerate() {
            if let (Some(group), Some(end)) = (resolve(level), end) {
                self.cssom_groups[group].end = self.cssom_groups[group].end.max(flat_before + end);
            }
        }
        for &(group, level) in &fragment.streamed_adopt {
            if let Some(parent) = resolve(level) { self.cssom_groups[groups_before + group].parent = Some(parent); }
        }
        self.streamed_cssom_open = fragment.streamed_cssom_open.iter().enumerate()
            .map(|(level, group)| match group {
                Some(group) => Some(group + groups_before),
                None => resolve(level),
            }).collect();
    }

    fn begin_streamed_unit(&mut self, depth: usize) -> usize {
        self.streamed_cssom_open.truncate(depth);
        // Levels this sheet never saw open were opened by an earlier batch.
        while self.streamed_cssom_open.len() < depth { self.streamed_cssom_open.push(None); }
        self.cssom_groups.len()
    }

    /// After a streamed unit: its leaves and its own top-level groups join
    /// the innermost open group, and every open group grows over them.
    fn end_streamed_unit(&mut self, groups_before: usize) {
        let Some(&innermost) = self.streamed_cssom_open.last() else { return };
        let end = self.cssom_rule_refs().len();
        let level = self.streamed_cssom_open.len() - 1;
        for group in groups_before..self.cssom_groups.len() {
            if self.cssom_groups[group].parent.is_some() { continue; }
            match innermost {
                Some(innermost) => self.cssom_groups[group].parent = Some(innermost),
                None => self.streamed_adopt.push((group, level)),
            }
        }
        for (level, open) in self.streamed_cssom_open.iter().enumerate() {
            match open {
                Some(open) => self.cssom_groups[*open].end = end,
                None => {
                    if self.streamed_outer_ends.len() <= level { self.streamed_outer_ends.resize(level + 1, None); }
                    self.streamed_outer_ends[level] = Some(end);
                }
            }
        }
    }

    fn parse_and_add_streamed_unit(
        &mut self, css: &str, css_base_url: &str,
        media: &super::media_query::MediaConditions, groups: &[super::parser::GroupRule],
        namespaces: &mut super::parser::NamespaceState,
    ) {
        if media.is_empty() {
            let resolved = super::selector::namespace::resolve_urls(css, css_base_url);
            self.parse_and_add_author_with_namespaces(&resolved, groups, namespaces);
        } else {
            let before = self.rules.len();
            let before_counters = self.counter_styles.len();
            let before_layers = self.layer_declarations.len();
            let before_keyframes = self.keyframe_rules.len();
            let before_registrations = self.property_registrations.len();
            let before_feature_values = self.font_feature_values.len();
            let before_palette_values = self.font_palette_values.len();
            let before_view_transitions = self.view_transition_rules.len();
            let resolved = super::selector::namespace::resolve_urls(css, css_base_url);
            self.parse_and_add_author_with_namespaces(&resolved, groups, namespaces);
            for rule in &mut self.rules[before..] {
                rule.media_condition = rule.media_condition.and(media);
            }
            for rule in &mut self.font_feature_values[before_feature_values..] {
                rule.media_condition = media.and(&rule.media_condition);
            }
            for rule in &mut self.font_palette_values[before_palette_values..] {
                rule.media_condition = media.and(&rule.media_condition);
            }
            for rule in &mut self.view_transition_rules[before_view_transitions..] {
                rule.media_condition = media.and(&rule.media_condition);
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

    /// `@font-feature-values` rules in cascade order: by layer, unlayered
    /// last, then in source order, so later definitions win when merged.
    /// Rules whose `@media` (or link media) does not match the current
    /// viewport are left out; before any viewport is known all take part.
    pub(crate) fn font_feature_values_in_cascade_order(&self)
        -> std::borrow::Cow<'_, [super::font_feature_values::FontFeatureValuesRule]> {
        let (vw, vh) = self.layer_viewport;
        let active = |rule: &super::font_feature_values::FontFeatureValuesRule|
            vw <= 0.0 || self.media_matches(&rule.media_condition, vw, vh);
        let all_active = self.font_feature_values.iter().all(|rule| active(rule));
        if all_active && self.font_feature_values.iter().all(|rule| rule.layer.is_empty()) {
            return std::borrow::Cow::Borrowed(&self.font_feature_values);
        }
        let ranks = effective_layer_ranks(&self.active_layer_order());
        let mut rules: Vec<_> = self.font_feature_values.iter().filter(|rule| active(rule)).cloned().collect();
        rules.sort_by_key(|rule| if rule.layer.is_empty() { u32::MAX }
            else { ranks.get(rule.layer.as_str()).copied().unwrap_or(0) });
        std::borrow::Cow::Owned(rules)
    }

    /// `@font-palette-values` rules in cascade order (layers, unlayered last,
    /// then source order; later definitions win), without those whose
    /// `@media` does not match the current viewport.
    pub(crate) fn font_palette_values_in_cascade_order(&self)
        -> std::borrow::Cow<'_, [super::font_palette::FontPaletteValuesRule]> {
        let (vw, vh) = self.layer_viewport;
        let active = |rule: &super::font_palette::FontPaletteValuesRule|
            vw <= 0.0 || self.media_matches(&rule.media_condition, vw, vh);
        if self.font_palette_values.iter().all(|rule| active(rule) && rule.layer.is_empty()) {
            return std::borrow::Cow::Borrowed(&self.font_palette_values);
        }
        let ranks = effective_layer_ranks(&self.active_layer_order());
        let mut rules: Vec<_> = self.font_palette_values.iter().filter(|rule| active(rule)).cloned().collect();
        rules.sort_by_key(|rule| if rule.layer.is_empty() { u32::MAX }
            else { ranks.get(rule.layer.as_str()).copied().unwrap_or(0) });
        std::borrow::Cow::Owned(rules)
    }

    /// "Resolve @view-transition rule" (css-view-transitions-2 §7.1): the
    /// last `@view-transition` rule in cascade order (layers, unlayered last,
    /// then source order) whose media match the `vw`×`vh` viewport decides
    /// alone, its descriptors do not cascade from earlier rules: `Some` of
    /// its types for `navigation: auto`, `None` (skip) otherwise.
    pub(crate) fn resolve_view_transition(&self, vw: f32, vh: f32) -> Option<Vec<String>> {
        if self.view_transition_rules.is_empty() { return None; }
        let ranks = effective_layer_ranks(&self.active_layer_order());
        let rank = |rule: &super::view_transition::ViewTransitionRule| if rule.layer.is_empty() { u32::MAX }
            else { ranks.get(rule.layer.as_str()).copied().unwrap_or(0) };
        let mut last: Option<&super::view_transition::ViewTransitionRule> = None;
        for rule in self.view_transition_rules.iter().filter(|rule| self.media_matches(&rule.media_condition, vw, vh)) {
            if last.is_none_or(|best| rank(rule) >= rank(best)) { last = Some(rule); }
        }
        let rule = last?;
        (rule.navigation == Some(true)).then(|| rule.active_types())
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

    pub(crate) fn print_media_size(&self) -> Option<(f32, f32)> {
        self.print_media_size
    }

    pub(crate) fn set_print_media_size(&mut self, size: Option<(f32, f32)>) -> bool {
        std::mem::replace(&mut self.print_media_size, size) != size
    }

    pub(crate) fn media_dimensions(&self, vw: f32, vh: f32) -> (f32, f32) {
        self.print_media_size.unwrap_or((vw, vh))
    }

    pub(crate) fn media_matches(&self, condition: &MediaConditions, vw: f32, vh: f32) -> bool {
        let (width, height) = self.media_dimensions(vw, vh);
        condition.matches_for_device_pixel_ratio(width, height, self.device_pixel_ratio())
    }

    /// Whether each rule's `@media` condition holds in this viewport, by rule
    /// index: the per-pass table matching reads instead of parsing condition
    /// text per element.
    pub(crate) fn rule_media_matches(&self, vw: f32, vh: f32) -> Vec<bool> {
        let mut media = RuleMediaMatches::new(self, vw, vh);
        self.rules.iter().map(|rule| media.rule(rule)).collect()
    }
}

/// Builds a [`Stylesheet::rule_media_matches`] table one rule at a time,
/// evaluating each distinct condition once (rules in one `@media` block
/// repeat it).
pub(crate) struct RuleMediaMatches<'a> {
    sheet: &'a Stylesheet,
    vw: f32,
    vh: f32,
    seen: HashMap<&'a MediaConditions, bool>,
}

impl<'a> RuleMediaMatches<'a> {
    pub(crate) fn new(sheet: &'a Stylesheet, vw: f32, vh: f32) -> Self {
        Self { sheet, vw, vh, seen: HashMap::new() }
    }

    pub(crate) fn rule(&mut self, rule: &'a CssRule) -> bool {
        let condition = &rule.media_condition;
        let (sheet, vw, vh) = (self.sheet, self.vw, self.vh);
        condition.is_empty()
            || *self.seen.entry(condition).or_insert_with(|| sheet.media_matches(condition, vw, vh))
    }
}

impl Stylesheet {

    /// Compare media truth at a fixed device environment, including global
    /// at-rules that can change computed styles without an ordinary rule match.
    /// Source changes and device-pixel-ratio changes have separate invalidation.
    pub(crate) fn media_outcomes_changed(
        &self, previous: (f32, f32), current: (f32, f32),
    ) -> bool {
        if previous == current { return false; }
        let mut flips = self.media_flips(previous, current);
        self.rules.iter().map(|rule| &rule.media_condition)
            .chain(self.counter_styles.iter().map(|rule| &rule.media_condition))
            .chain(self.property_registrations.iter().map(|registration| &registration.media_condition))
            .chain(self.layer_declarations.iter().map(|(_, condition)| condition))
            .chain(self.keyframe_rules.iter().map(|rule| &rule.media_condition))
            .chain(self.font_feature_values.iter().map(|rule| &rule.media_condition))
            .chain(self.font_palette_values.iter().map(|rule| &rule.media_condition))
            .chain(self.view_transition_rules.iter().map(|rule| &rule.media_condition))
            .any(|condition| flips(condition))
    }

    /// Whether a condition's outcome differs between the two viewports. Rules
    /// in one `@media` block repeat its condition, so each distinct condition
    /// is evaluated once.
    fn media_flips<'a>(&'a self, previous: (f32, f32), current: (f32, f32))
        -> impl FnMut(&'a super::media_query::MediaConditions) -> bool {
        let mut outcomes = HashMap::new();
        move |condition| !condition.is_empty() && *outcomes.entry(condition).or_insert_with(||
            self.media_matches(condition, previous.0, previous.1)
                != self.media_matches(condition, current.0, current.1))
    }

    /// Style rules whose media outcome differs between the two viewports, or
    /// `None` when a counter style, property registration, layer declaration
    /// or keyframes rule flips: those change styles beyond rule subjects.
    pub(crate) fn flipped_media_rules(
        &self, previous: (f32, f32), current: (f32, f32),
    ) -> Option<Vec<usize>> {
        let mut flips = self.media_flips(previous, current);
        // Keyframes are read when animations sync and sample, after any cascade,
        // so a flipped @keyframes changes no computed style.
        if self.counter_styles.iter().any(|rule| flips(&rule.media_condition))
            || self.property_registrations.iter().any(|registration| flips(&registration.media_condition))
            || self.layer_declarations.iter().any(|(_, condition)| flips(condition))
        { return None; }
        Some(self.rules.iter().enumerate()
            .filter(|(_, rule)| flips(&rule.media_condition)).map(|(index, _)| index).collect())
    }

    fn resolve_property_registrations(&mut self) {
        #[cfg(test)]
        REGISTRATION_FINALIZATION_CALLS.with(|calls| {
            if let Some(count) = calls.get() { calls.set(Some(count + 1)); }
        });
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
        let (vw, vh) = self.media_dimensions(self.layer_viewport.0, self.layer_viewport.1);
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
        self.parse_and_add_with_namespaces(css, groups, &mut super::parser::NamespaceState::default());
    }

    fn parse_and_add_with_namespaces(&mut self, css: &str, groups: &[super::parser::GroupRule],
        namespaces: &mut super::parser::NamespaceState) {
        if !groups.is_empty() { namespaces.close(); }
        if groups.iter().any(|group| !group.enabled()) { return; }
        let _profile_css = crate::profile::span(crate::profile::Phase::CssParse);
        // Strip comments once, share the cleaned string across all extractors.
        let cleaned = strip_css_comments(css);
        let cleaned = cleaned.as_str();
        // Extract :root CSS variables. Cross-file resolution is deferred to
        // resolve_variables_for_viewport() which runs after all CSS is loaded.
        extract_root_variables_cleaned(cleaned, &mut self.variables);
        self.source_count += 1;
        let rules_before = self.rules.len();
        let feature_values_before = self.font_feature_values.len();
        let palette_values_before = self.font_palette_values.len();
        let view_transitions_before = self.view_transition_rules.len();
        let lists_before = super::cssom_rules::CssomRuleKind::ALL.map(|kind| self.cssom_list_len(kind));
        let pages_before = self.page_rules.len();
        let ((parsed, counter_styles, keyframes, registrations), recorded) =
            crate::css::parser::record_rule_order(cleaned, || {
                crate::css::parser::extract_font_and_page_rules_with_namespaces_cleaned(
                    cleaned, &mut self.font_faces, &mut self.inert_font_faces, &mut self.font_feature_values,
                    &mut self.font_palette_values,
                    &mut self.position_try,
                    &mut self.view_transition_rules,
                    &mut self.page_rules, namespaces,
                    &groups.iter().fold(super::media_query::MediaConditions::default(), |media, group| group.media(&media)));
                crate::css::parser::reset_declared_layers();
                crate::css::parser::parse_stylesheet_definitions_with_namespaces_cleaned(cleaned, groups, namespaces)
            });
        // A unit inside `@layer` groups (a streamed or inserted rule): its
        // `@page` rules sit in the enclosing layer, as when the whole sheet
        // is walked at once (css-cascade-5 §6.4; css-page-3 §7).
        let outer_layer = groups.iter().fold("", |layer, group| group.layer(layer));
        if !outer_layer.is_empty() {
            for page in &mut self.page_rules[pages_before..] {
                page.layer = super::parser::qualify_layer_name(outer_layer, &page.layer);
                if page.layer.is_empty() { page.layer = outer_layer.to_string(); }
            }
            for rule in &mut self.view_transition_rules[view_transitions_before..] {
                rule.layer = super::parser::qualify_layer_name(outer_layer, &rule.layer);
                if rule.layer.is_empty() { rule.layer = outer_layer.to_string(); }
            }
        }
        if groups.iter().any(|group| matches!(group, super::parser::GroupRule::Media(_))) {
            let media = groups.iter().fold(super::media_query::MediaConditions::default(),
                |media, group| group.media(&media));
            for rule in &mut self.font_feature_values[feature_values_before..] {
                rule.media_condition = media.and(&rule.media_condition);
            }
            for rule in &mut self.font_palette_values[palette_values_before..] {
                rule.media_condition = media.and(&rule.media_condition);
            }
            for rule in &mut self.view_transition_rules[view_transitions_before..] {
                rule.media_condition = media.and(&rule.media_condition);
            }
        }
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
            for mut r in rules {
                self.admit_rule(&mut r);
                self.rules.push(r);
            }
            self.idx_dirty = true;
        }
        self.push_recorded_cssom_order(recorded, rules_before, lists_before);
        self.resolve_keyframes();
        self.resolve_property_registrations();
    }

    /// Resolve root custom properties from the parsed cascade. The stylesheet
    /// parser has already evaluated @supports and retained media conditions.
    pub fn resolve_variables_for_viewport(&mut self, vw: f32, vh: f32) {
        self.counter_style_viewport = (vw, vh);
        self.layer_viewport = (vw, vh);
        {
            let _definitions = crate::profile::span(crate::profile::Phase::CssFinalizeDefinitions);
            self.resolve_property_registrations();
            self.resolve_keyframes();
        }
        // Registration inputs have not changed since the finalization above.
        #[cfg(not(test))]
        self.rebuild_selector_index(true);
        #[cfg(test)]
        if REGISTRATION_FINALIZATION_ORIGINAL.get() {
            self.rebuild_index();
        } else {
            self.rebuild_selector_index(true);
        }
        let root_match = crate::profile::span(crate::profile::Phase::CssRootVariableMatch);
        let mut matched = self.root_variable_matches(vw, vh);
        #[cfg(not(test))]
        let reuse = true;
        #[cfg(test)]
        let reuse = !ROOT_VARIABLE_REUSE_DISABLED.with(|disabled| disabled.get());
        if reuse && self.root_variable_preparation.as_ref().is_some_and(|previous|
            previous.matches(&self.rules, &matched, &self.variables))
        {
            return;
        }
        drop(root_match);
        // Capture source order before the canonical sorts; no second eligibility scan.
        let root_capture = crate::profile::span(crate::profile::Phase::CssRootVariableCapture);
        let preparation = reuse.then(|| RootVariablePreparation::capture_rules(&self.rules, &matched)).flatten();
        self.root_variable_preparation = None;
        self.variables.clear();
        drop(root_capture);
        let _root_resolve = crate::profile::span(crate::profile::Phase::CssRootVariableResolve);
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
            &crate::types::var_map::VarMap::new(),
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

    // Called only after rebuild_index has authenticated the complete ordered
    // rule source, including public same-count eligibility/source edits.
    fn root_variable_matches(&self, vw: f32, vh: f32) -> Vec<(u32, usize, Option<u32>)> {
        #[cfg(test)]
        if ROOT_VARIABLE_FULL_SCAN.get() {
            return root_variable_eligibility_tests::original_full_scan(self, vw, vh);
        }
        self.idx_root_variable_rules.iter().filter_map(|&index| {
            #[cfg(test)]
            if ROOT_VARIABLE_COUNT_ELIGIBILITY.get() {
                ROOT_VARIABLE_ELIGIBILITY_VISITS.set(ROOT_VARIABLE_ELIGIBILITY_VISITS.get() + 1);
            }
            let rule = &self.rules[index];
            (vw <= 0.0 || self.media_matches(&rule.media_condition, vw, vh))
                .then_some((rule.specificity, index, None))
        }).collect()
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
        #[cfg(test)]
        let retain_snapshots = !SNAPSHOT_REPLACEMENT_ORIGINAL.get();
        #[cfg(not(test))]
        let retain_snapshots = true;
        let (active_layer_order, layer_order_changed, prefix_current) = {
            let _authenticate = crate::profile::span(crate::profile::Phase::CssIndexAuthenticate);
            let active_layer_order = self.active_layer_order();
            let layer_order_changed = self.indexed_layer_order != active_layer_order;
            let prefix_current = self.indexed_prefix_is_current();
            (active_layer_order, layer_order_changed, prefix_current)
        };
        if prefix_current && !self.idx_dirty && self.idx_rule_flags.len() == self.rules.len() && !layer_order_changed
        {
            return;
        }
        let _rebuild = crate::profile::span(crate::profile::Phase::CssIndexRebuild);
        static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.generation = NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
            self.idx_by_attribute = Default::default();
            self.idx_universal = Default::default();
            self.idx_rule_flags = Default::default();
            self.idx_root_variable_rules = Default::default();
            self.indexed_source_rules = Default::default();
            self.has_sibling_sensitive_rules = false;
            self.has_ancestor_has_rules = false;
            self.has_hover_descendant_rules = false;
            self.has_value_state_rules = false;
            self.has_arbitrary_substitution = false;
            self.has_tree_counting = false;
            self.native_state_rules = Default::default();
        }
        for i in first..self.rules.len() {
            let rule = &self.rules[i];
            #[cfg(test)]
            if ROOT_VARIABLE_COUNT_ELIGIBILITY.get() {
                ROOT_VARIABLE_INDEX_CLASSIFICATIONS.set(ROOT_VARIABLE_INDEX_CLASSIFICATIONS.get() + 1);
            }
            if matches!(rule.pseudo_element, super::rule::PseudoElement::None)
                && rule.container_condition.is_empty() && rule.scopes.is_empty()
                && !rule.starting_style
                && is_root_variable_selector(&rule.original_selector)
            { self.idx_root_variable_rules.push(i); }
            let viewport_axes = rule_viewport_axes(rule);
            // css-values-5 §9: a rule using `sibling-index()`/`sibling-count()`
            // computes differently for each sibling, so it is sibling-sensitive
            // like `:nth-child()`: no style sharing between siblings, and a
            // sibling insertion or removal restyles them.
            let tree_counting = rule_uses_tree_counting(rule);
            self.has_tree_counting |= tree_counting;
            let flags = u8::from(rule.selectors.iter().any(selector_is_sibling_sensitive) || tree_counting)
                | (u8::from(tree_counting) << 5)
                | (u8::from(!rule.scopes.is_empty()
                    || !rule.container_condition.is_empty()
                    || rule.is_slotted
                    || rule.selectors.iter().any(selector_needs_sharing_context)) << 1)
                | (viewport_axes << 2);
            // Reuse the per-rule classification instead of walking selectors again.
            self.has_sibling_sensitive_rules |= flags & 1 != 0;
            self.idx_rule_flags.push(flags);
            let keys = rule_key_selectors(rule);
            // Empty rules (`a { }`) are indexed too: subject probes clear their
            // declarations, and a CSSOM `style.setProperty` can fill them.
            // A `@starting-style` rule is never a cascade candidate
            // (css-transitions-2 §4): `Document::starting_style_values` reads
            // it when an element's first style update starts transitions.
            // View transition pseudo-element rules style the transition's
            // pseudo tree only (`css::view_transition`), never an element.
            if rule.starting_style || matches!(rule.pseudo_element, super::rule::PseudoElement::ViewTransition(_)) {
            } else if keys.is_empty() {
                self.idx_universal.push(i);
            } else {
                for key in keys {
                    match key {
                        SelectorKey::Id(s) => self.idx_by_id.entry(s).or_default().push(i),
                        SelectorKey::Class(s) => self.idx_by_class.entry(s).or_default().push(i),
                        SelectorKey::Tag(s) => self.idx_by_tag.entry(s).or_default().push(i),
                        SelectorKey::Attribute(s) => self.idx_by_attribute.entry(s).or_default().push(i),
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
                // Prepared appends already supplied complete source snapshots.
                // Check after compilation/rank updates; neither declaration-only
                // equality nor the indexed prefix authenticates this suffix.
                let retained = retain_snapshots && first != 0
                    && self.indexed_source_rules.get(i).is_some_and(|source|
                        Self::indexed_source_fields_match(&self.rules[i], source));
                if !retained {
                    if i < self.indexed_source_rules.len() {
                        self.indexed_source_rules[i] = self.rules[i].clone();
                    } else { self.indexed_source_rules.push(self.rules[i].clone()); }
                }
            }
        }
        // css-values-5 §9: a custom property holding a tree-counting function
        // carries it into every `var()` that substitutes it, so with one in
        // the sheet, rules reading variables are tree-position-sensitive too
        // (no sharing between siblings; sibling changes restyle). Sheets
        // without tree counting skip this pass.
        if self.has_tree_counting && self.rules.iter().any(|rule| (&rule.declarations).into_iter()
            .chain(&rule.important_declarations)
            .any(|(prop, value)| prop.starts_with("--") && super::arbitrary_substitution::contains_tree_counting(value)))
        {
            for (index, rule) in self.rules.iter().enumerate() {
                if (&rule.declarations).into_iter().chain(&rule.important_declarations)
                    .any(|(prop, value)| !prop.starts_with("--") && value.contains("var("))
                    && let Some(flags) = self.idx_rule_flags.get_mut(index)
                {
                    *flags |= 1 | 32;
                    self.has_sibling_sensitive_rules = true;
                }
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
        self.has_arbitrary_substitution |= appended.iter().any(|rule| (&rule.declarations).into_iter()
            .chain(&rule.important_declarations)
            .any(|(prop, value)| super::arbitrary_substitution::needs_element_scope(prop, value)));
        self.has_ancestor_has_rules |= appended.iter().any(|rule| {
            rule.selectors.iter().any(|selector| {
                selector
                    .parts
                    .iter()
                    .rposition(|part| matches!(part, SelectorPart::Combinator(_)))
                    .is_some_and(|end| selector.parts[..end].iter().any(selector_part_contains_has))
                    || selector.parts.iter().any(|part| matches!(part, SelectorPart::Combinator(Combinator::Column)))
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
                by_tag: self.idx_by_tag.preparation_identity(), by_attribute: self.idx_by_attribute.preparation_identity(),
                universal: self.idx_universal.preparation_identity(),
                flags: self.idx_rule_flags.preparation_identity(), native: self.native_state_rules.preparation_identity(),
                root_variables: self.idx_root_variable_rules.preparation_identity(),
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
        // Without the element's attributes every attribute-keyed rule stays a
        // candidate.
        for indices in self.idx_by_attribute.values() {
            out.extend_from_slice(indices);
        }
        Self::dedup_candidates(out);
    }

    /// [`Self::candidate_rules`] that admits attribute-keyed rules only for
    /// attributes the element carries.
    /// Rules every element takes as candidates (no tag, id, class or
    /// attribute key).
    #[cfg(test)]
    pub(crate) fn universal_candidates(&self) -> &[usize] { &self.idx_universal }

    pub(crate) fn candidate_rules_with_attributes<'a>(
        &self,
        tag: &str,
        id: Option<&str>,
        classes: impl IntoIterator<Item = &'a str>,
        attributes: impl IntoIterator<Item = &'a String>,
        out: &mut Vec<usize>,
    ) {
        out.clear();
        out.extend_from_slice(&self.idx_universal);
        let mut tag_buf = [0u8; 32];
        if let Some(indices) = self.idx_by_tag.get(&*lowercase_key(tag, &mut tag_buf)) {
            out.extend_from_slice(indices);
        }
        if let Some(indices) = id.and_then(|id| self.idx_by_id.get(id)) {
            out.extend_from_slice(indices);
        }
        for class in classes {
            if let Some(indices) = self.idx_by_class.get(class) {
                out.extend_from_slice(indices);
            }
        }
        if !self.idx_by_attribute.is_empty() {
            let mut name_buf = [0u8; 32];
            for name in attributes {
                if let Some(indices) = self.idx_by_attribute.get(&*lowercase_key(name, &mut name_buf)) {
                    out.extend_from_slice(indices);
                }
            }
        }
        Self::dedup_candidates(out);
    }

    fn dedup_candidates(out: &mut Vec<usize>) {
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

    #[cfg(test)]
    pub(crate) fn candidate_rules_are_sibling_sensitive(&self, candidates: &[usize]) -> bool {
        candidates.iter().any(|&rule_idx| {
            self.idx_rule_flags
                .get(rule_idx)
                .is_some_and(|flags| flags & 1 != 0)
        })
    }

    #[cfg(test)]
    pub(crate) fn candidate_rules_need_selector_context(&self, candidates: &[usize]) -> bool {
        candidates.iter().any(|&rule_idx| {
            self.idx_rule_flags
                .get(rule_idx)
                .is_some_and(|flags| flags & 2 != 0)
        })
    }

    pub(crate) fn candidate_rules_allow_child_sharing(&self, candidates: &[usize]) -> bool {
        self.child_sharing_candidates_impl::<false>(candidates)
    }

    fn child_sharing_candidates_impl<const COUNT: bool>(&self, candidates: &[usize]) -> bool {
        let rejected = 2 | u8::from(self.has_sibling_sensitive_rules);
        !candidates.iter().any(|&rule_idx| {
            #[cfg(test)]
            if COUNT { child_sharing_admission_tests::record_visit(); }
            self.idx_rule_flags.get(rule_idx).is_some_and(|flags| flags & rejected != 0)
        })
    }

    /// Whether the rule at `index` uses `sibling-index()`/`sibling-count()`,
    /// so its result differs between siblings with equal inputs.
    pub(crate) fn rule_uses_tree_counting(&self, index: usize) -> bool {
        self.idx_rule_flags.get(index).is_some_and(|flags| flags & 32 != 0)
    }

    pub(super) fn rule_viewport_axes(&self, index: usize) -> u8 {
        self.idx_rule_flags.get(index).map_or(0, |flags| (flags >> 2) & 7)
    }
}

/// Whether a declaration of `rule` names a tree-counting function.
fn rule_uses_tree_counting(rule: &CssRule) -> bool {
    (&rule.declarations).into_iter().chain(&rule.important_declarations)
        .any(|(_, value)| super::arbitrary_substitution::contains_tree_counting(value))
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
        | SelectorPart::Universal | SelectorPart::Attribute { .. }
        // The share key carries the element's and attributes' expanded names.
        | SelectorPart::Namespace(_) => false,
        SelectorPart::Not(inner) => selector_needs_sharing_context(inner),
        SelectorPart::Is(list) | SelectorPart::Where(list) =>
            list.iter().any(selector_needs_sharing_context),
        SelectorPart::PseudoClass(name) => !matches!(name.as_str(),
            "empty" | "visited" | "modal" | "popover-open" | "fullscreen"
            | "-webcore-in-top-layer" | "-webcore-modal-in-top-layer"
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
        // A cell's column depends on the cells before it and above it.
        SelectorPart::Combinator(c) => {
            matches!(c, Combinator::AdjacentSibling | Combinator::GeneralSibling | Combinator::Column)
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

/// `name` in ASCII lowercase, on the stack when it fits.
fn lowercase_key<'a>(name: &'a str, buf: &'a mut [u8; 32]) -> std::borrow::Cow<'a, str> {
    if !name.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return std::borrow::Cow::Borrowed(name);
    }
    let Some(lowered) = buf.get_mut(..name.len()) else {
        return std::borrow::Cow::Owned(name.to_ascii_lowercase());
    };
    lowered.copy_from_slice(name.as_bytes());
    lowered.make_ascii_lowercase();
    std::borrow::Cow::Borrowed(std::str::from_utf8(lowered).unwrap_or(name))
}

/// Key extracted from the rightmost simple selector of a rule.
enum SelectorKey {
    Id(String),
    Class(String),
    Tag(String),
    /// A no-namespace attribute the subject must carry, lowercased.
    Attribute(String),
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
    let mut best_attribute = None;
    for part in sel.parts.iter().rev() {
        match part {
            SelectorPart::Combinator(_) => break,
            SelectorPart::Id(s) => {
                best_id = Some(s.clone());
                break;
            }
            SelectorPart::Class(s) => {
                if best_class.is_none() {
                    best_class = Some(String::clone(s));
                }
            }
            SelectorPart::Tag(t) if t != "*" => {
                if best_tag.is_none() {
                    best_tag = Some(t.to_ascii_lowercase());
                }
            }
            SelectorPart::Attribute { namespace: super::selector::NamespaceConstraint::None, name, .. } => {
                if best_attribute.is_none() {
                    best_attribute = Some(name.to_ascii_lowercase());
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
    } else if let Some(attribute) = best_attribute {
        return vec![SelectorKey::Attribute(attribute)];
    }
    // `:root` matches only an element whose tag is `html`, in any case.
    if sel.parts.iter().rev().take_while(|part| !matches!(part, SelectorPart::Combinator(_)))
        .any(|part| matches!(part, SelectorPart::PseudoClass(name) if name == "root"))
    {
        return vec![SelectorKey::Tag("html".into())];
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
mod registration_finalization_tests {
    use super::*;

    fn mode<R>(original: bool, count: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool, Option<usize>);
        impl Drop for Restore {
            fn drop(&mut self) {
                REGISTRATION_FINALIZATION_ORIGINAL.set(self.0);
                REGISTRATION_FINALIZATION_CALLS.set(self.1);
            }
        }
        let _restore = Restore(REGISTRATION_FINALIZATION_ORIGINAL.replace(original),
            REGISTRATION_FINALIZATION_CALLS.replace(count.then_some(0)));
        let result = run();
        (result, REGISTRATION_FINALIZATION_CALLS.get().unwrap_or(0))
    }

    fn check(input: &Stylesheet, width: f32, dpr: f32) -> Stylesheet {
        let mut actual = input.clone();
        let mut expected = input.clone();
        // Set DPR without pre-finalizing registrations: the operation under test
        // must observe descriptor/map/media changes itself.
        actual.media_device_pixel_ratio = Some(dpr);
        expected.media_device_pixel_ratio = Some(dpr);
        let (_, original_calls) = mode(true, true, ||
            expected.resolve_variables_for_viewport(width, 400.0));
        let (_, actual_calls) = mode(false, true, ||
            actual.resolve_variables_for_viewport(width, 400.0));
        assert_eq!(original_calls, if input.idx_dirty { 2 } else { 1 });
        assert_eq!(actual_calls, 1);
        assert_eq!(actual.source_count, input.source_count);
        assert_eq!(actual.source_count, expected.source_count);
        assert_eq!(actual.idx_dirty, expected.idx_dirty);
        assert!(!actual.idx_dirty);
        assert_eq!(actual.registered_properties, expected.registered_properties);
        assert_eq!(actual.variables, expected.variables);
        assert_eq!(actual.idx_root_variable_rules.as_slice(), expected.idx_root_variable_rules.as_slice());
        let candidates = root_variable_eligibility_tests::original_full_scan(&actual, -1.0, 400.0)
            .into_iter().map(|(_, index, _)| index).collect::<Vec<_>>();
        assert_eq!(actual.idx_root_variable_rules.as_slice(), candidates.as_slice());
        assert_eq!(actual.root_variable_matches(width, 400.0),
            root_variable_eligibility_tests::original_full_scan(&actual, width, 400.0));
        assert!(actual.cascade_preparation_is_current());
        actual
    }

    fn fixture(registration_only: bool) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @property --edge {syntax:"*";inherits:false;initial-value:base}
            @media(min-width:600px) {
                @property --edge {syntax:"*";inherits:true;initial-value:wide}}
            @media(min-resolution:2dppx) {
                @property --edge {syntax:"*";inherits:false;initial-value:double}}
        "#);
        if !registration_only {
            sheet.parse_and_add_author(":root{--value:base}.ordinary{color:red}\
                @media(min-width:600px){html{--value:wide}}\
                @media(min-resolution:2dppx){:root{--resolution:double}}");
        }
        sheet
    }

    #[test]
    fn registration_finalization_dirty_clean_and_registration_only_counts() {
        for registration_only in [false, true] {
            let mut sheet = fixture(registration_only);
            assert!(sheet.source_count > 0);
            assert_eq!(sheet.rules.is_empty(), registration_only);
            sheet.idx_dirty = true;
            let clean = check(&sheet, 800.0, 1.0);
            let repeated = check(&clean, 800.0, 1.0);
            assert!(Arc::ptr_eq(&clean.registered_properties, &repeated.registered_properties));
            assert_eq!(repeated.variables.get("--value").map(String::as_str),
                if registration_only { None } else { Some("base") });
        }
        let mut empty = Stylesheet::default();
        empty.idx_dirty = true;
        let clean = check(&empty, 800.0, 1.0);
        check(&clean, 800.0, 1.0);
    }

    #[test]
    fn registration_finalization_media_dpr_descriptor_and_map_mutations() {
        for registration_only in [false, true] {
            let mut sheet = check(&fixture(registration_only), 800.0, 1.0);
            for (width, dpr, winner) in [
                (320.0, 1.0, "base"), (800.0, 1.0, "wide"),
                (800.0, 2.0, "double"), (320.0, 2.0, "double"),
                (320.0, 1.0, "base"),
            ] {
                for dirty in [false, true] {
                    sheet.idx_dirty = dirty;
                    sheet = check(&sheet, width, dpr);
                    assert_eq!(sheet.registered_properties["--edge"].initial_value.as_deref(), Some(winner));
                }
            }
            for dirty in [false, true] {
                let mut edited = sheet.clone();
                let count = edited.property_registrations.len();
                edited.property_registrations[0].initial_value = Some("edited".into());
                edited.property_registrations[0].inherits = true;
                edited.idx_dirty = dirty;
                let repaired = check(&edited, 320.0, 1.0);
                assert_eq!(repaired.property_registrations.len(), count);
                assert_eq!(repaired.registered_properties["--edge"], edited.property_registrations[0]);
                for tamper in 0..3 {
                    let mut edited = repaired.clone();
                    let map = Arc::make_mut(&mut edited.registered_properties);
                    match tamper {
                        0 => map.get_mut("--edge").unwrap().initial_value = Some("tampered".into()),
                        1 => map.clear(),
                        _ => {
                            let mut extra = map["--edge"].clone();
                            extra.name = "--extra".into();
                            map.insert(extra.name.clone(), extra);
                        }
                    }
                    edited.idx_dirty = dirty;
                    assert_eq!(check(&edited, 320.0, 1.0).registered_properties,
                        repaired.registered_properties);
                }
            }
        }
        let mut edited = check(&fixture(false), 800.0, 1.0);
        // Public same-count source edits must still reauthenticate candidates.
        edited.rules[1].original_selector = ":root".into();
        edited.rules[0].declarations.insert("--value".into(), "edited".into());
        assert!(!edited.idx_dirty);
        check(&edited, 800.0, 1.0);
    }

    #[test]
    #[ignore = "paired complete registration-finalization benchmark; run optimized with --ignored --nocapture"]
    fn registration_finalization_complete_operation_benchmark() {
        use std::{hint::black_box, time::Instant};
        for (name, ordinary, registrations) in [
            ("empty", 0, 0), ("single", 0, 1),
            ("registration-only", 0, 128), ("sparse", 4096, 8),
        ] {
            let mut source = (0..ordinary).map(|i| format!(".item-{i}{{color:red}}"))
                .collect::<String>();
            for i in 0..registrations {
                source.push_str(&format!("@property --r-{i}{{syntax:'*';inherits:false;initial-value:base}}"));
            }
            if ordinary > 0 { source.push_str(":root{--value:base}"); }
            let mut base = Stylesheet::default();
            base.parse_and_add_author(&source);
            base.resolve_variables_for_viewport(800.0, 400.0);
            for dirty in [false, true] {
                let mut elapsed = [Vec::new(), Vec::new()];
                for sample in 0..9 {
                    for original in [sample % 2 == 0, sample % 2 != 0] {
                        let mut sheets = (0..16).map(|_| {
                            let mut sheet = base.clone();
                            sheet.idx_dirty = dirty;
                            sheet
                        }).collect::<Vec<_>>();
                        let (duration, _) = mode(original, false, || {
                            let start = Instant::now();
                            for sheet in &mut sheets {
                                sheet.resolve_variables_for_viewport(black_box(800.0), 400.0);
                                black_box(&sheet.variables);
                                black_box(&sheet.registered_properties);
                            }
                            start.elapsed()
                        });
                        for sheet in &sheets {
                            assert_eq!(sheet.source_count, base.source_count);
                            assert!(!sheet.idx_dirty);
                            assert_eq!(sheet.variables, base.variables);
                            assert_eq!(sheet.registered_properties, base.registered_properties);
                            assert_eq!(sheet.idx_root_variable_rules.as_slice(), base.idx_root_variable_rules.as_slice());
                        }
                        if sample >= 2 { elapsed[usize::from(original)].push(duration); }
                    }
                }
                elapsed.iter_mut().for_each(|samples| samples.sort_unstable());
                let optimized = elapsed[0][3] / 16;
                let original = elapsed[1][3] / 16;
                eprintln!("registration-finalization {name}/dirty={dirty}: original={original:?}/op optimized={optimized:?}/op ratio={:.3}",
                    optimized.as_secs_f64() / original.as_secs_f64());
            }
        }
    }
}

#[cfg(test)]
mod root_variable_eligibility_tests {
    use super::*;

    // Frozen original full-scan collection. Keep the literal/case/whitespace
    // test here independent of the new index builder's helper.
    pub(super) fn original_full_scan(sheet: &Stylesheet, vw: f32, vh: f32)
        -> Vec<(u32, usize, Option<u32>)>
    {
        sheet.rules.iter().enumerate().filter(|(_, rule)| {
            if ROOT_VARIABLE_COUNT_ELIGIBILITY.get() {
                ROOT_VARIABLE_ELIGIBILITY_VISITS.set(ROOT_VARIABLE_ELIGIBILITY_VISITS.get() + 1);
            }
            let selector = rule.original_selector.trim();
            matches!(rule.pseudo_element, PseudoElement::None)
                && rule.container_condition.is_empty() && rule.scopes.is_empty()
                && (selector == "*" || selector.eq_ignore_ascii_case(":root")
                    || selector.eq_ignore_ascii_case("html"))
                && (vw <= 0.0 || sheet.media_matches(&rule.media_condition, vw, vh))
        }).map(|(index, rule)| (rule.specificity, index, None)).collect()
    }

    fn full_scan_mode<R>(original: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) { ROOT_VARIABLE_FULL_SCAN.set(self.0); } }
        let _restore = Restore(ROOT_VARIABLE_FULL_SCAN.replace(original));
        run()
    }

    fn check(sheet: &mut Stylesheet, width: f32, dpr: f32) {
        let mut expected = sheet.clone();
        expected.set_media_environment(width, 400.0, dpr);
        full_scan_mode(true, || expected.resolve_variables_for_viewport(width, 400.0));
        sheet.set_media_environment(width, 400.0, dpr);
        full_scan_mode(false, || sheet.resolve_variables_for_viewport(width, 400.0));
        assert_eq!(sheet.variables, expected.variables);
        assert_eq!(sheet.registered_properties, expected.registered_properties);
        assert_eq!(sheet.active_layer_order(), expected.active_layer_order());
        assert_eq!(sheet.rules.iter().map(|r| r.layer_rank).collect::<Vec<_>>(),
            expected.rules.iter().map(|r| r.layer_rank).collect::<Vec<_>>());
        assert_eq!(sheet.root_variable_matches(width, 400.0), original_full_scan(sheet, width, 400.0));
        let ordered = original_full_scan(sheet, -1.0, 400.0).into_iter()
            .map(|(_, index, _)| index).collect::<Vec<_>>();
        assert_eq!(sheet.idx_root_variable_rules.as_slice(), ordered.as_slice());
        assert!(sheet.cascade_preparation_is_current());
    }

    fn fixture() -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @layer first,second;
            @layer first{:root{--value:first;--important:first!important}}
            @layer second{html{--value:second;--important:second!important}}
            *{--universal:yes}:ROOT{--case:yes}HTML{--type:yes}
            html,:root{--list:excluded}.outside{--outside:excluded}
            :root::before{--pseudo:excluded}
            @container(min-width:1px){:root{--container:excluded}}
            @scope(.host){:root{--scoped:excluded}}
            @media(min-width:600px){:root{--media:wide}}
            @media(max-width:599px){:root{--media:narrow}}
            @media(min-resolution:2dppx){:root{--resolution:double}}
            @property --registered{syntax:'<length>';inherits:false;initial-value:3px}
            @media(min-width:600px){@property --registered{syntax:'<length>';inherits:true;initial-value:7px}}
        "#);
        sheet
    }

    #[test]
    fn root_variable_eligibility_frozen_scan_media_case_order_and_registrations() {
        let mut sheet = fixture();
        for (width, dpr) in [(800.0, 1.0), (320.0, 2.0), (0.0, 1.0), (800.0, 2.0)] {
            check(&mut sheet, width, dpr);
        }
        assert_eq!(sheet.variables.get("--media").map(String::as_str), Some("wide"));
        assert!(!sheet.variables.contains_key("--container"));
        assert!(!sheet.variables.contains_key("--scoped"));
        let root = sheet.idx_root_variable_rules[0];
        sheet.rules[root].original_selector = " \t:RoOt\n".into();
        check(&mut sheet, 640.0, 1.0);
    }

    #[test]
    fn root_variable_eligibility_append_reorder_replace_and_raw_same_count_edits() {
        let mut base = fixture();
        check(&mut base, 800.0, 1.0);
        let root = base.idx_root_variable_rules[0];
        let outside = base.rules.iter().position(|r| r.original_selector == ".outside").unwrap();
        for mutation in ["append", "raw-append", "insert", "delete", "reorder", "replace",
            "become-root", "lose-root", "pseudo", "container", "scope", "media", "declaration",
            "important-order", "candidate-storage"]
        {
            let mut sheet = base.clone();
            match mutation {
                "append" => {
                    let mut fragment = Stylesheet::default();
                    fragment.parse_and_add_author(":root{--value:appended}");
                    fragment.rebuild_index();
                    sheet.append_fragment(fragment);
                }
                "raw-append" => { sheet.rules.push(sheet.rules[root].clone()); }
                "insert" => { sheet.insert_author_rule(":root{--value:inserted}", 0).unwrap(); }
                // `deleteRule` takes a CSSOM index; statements may precede the rule.
                "delete" => {
                    let index = sheet.cssom_rule_refs().iter()
                        .position(|entry| *entry == crate::css::cssom_rules::CssomRuleRef::Style(root)).unwrap();
                    sheet.delete_rule(index).unwrap();
                }
                "reorder" => { sheet.rules.swap(root, outside); }
                "replace" => { sheet.rules[root] = sheet.rules[outside].clone(); }
                "become-root" => { sheet.rules[outside].original_selector = "HTML".into(); }
                "lose-root" => { sheet.rules[root].original_selector = ".lost".into(); }
                "pseudo" => { sheet.rules[root].pseudo_element = PseudoElement::Before; }
                "container" => { sheet.rules[root].container_condition = "(width>1px)".into(); }
                "scope" => {
                    let scoped = sheet.rules.iter().find(|r| !r.scopes.is_empty()).unwrap().scopes.clone();
                    sheet.rules[root].scopes = scoped;
                }
                "media" => { sheet.rules[root].media_condition = MediaConditions::Query("(width>9999px)".into()); }
                "declaration" => { sheet.rules[root].declarations.insert("--value".into(), "raw".into()); }
                "important-order" => {
                    sheet.rules[root].important_declarations.insert("--important".into(), "raw".into());
                    sheet.rules[root].specificity += 10;
                }
                "candidate-storage" => { sheet.idx_root_variable_rules.clear(); }
                _ => unreachable!(),
            }
            assert!(!sheet.cascade_preparation_is_current(), "must reject stale preparation: {mutation}");
            check(&mut sheet, 800.0, 1.0);
            check(&mut sheet, 320.0, 2.0);
            assert!(base.cascade_preparation_is_current(), "COW isolation: {mutation}");
        }
    }

    #[test]
    fn root_variable_eligibility_strict_scan_work_and_authenticated_append_prefix() {
        let mut sheet = Stylesheet::default();
        let mut source = (0..4096).map(|i| format!(".item-{i}{{color:red}}")).collect::<String>();
        source.push_str(":root{--base:one}@media(min-width:600px){html{--base:two}}");
        sheet.parse_and_add_author(&source);
        let rules = sheet.rules.len();
        ROOT_VARIABLE_INDEX_CLASSIFICATIONS.set(0); ROOT_VARIABLE_ELIGIBILITY_VISITS.set(0);
        sheet.resolve_variables_for_viewport(800.0, 400.0);
        assert_eq!(ROOT_VARIABLE_INDEX_CLASSIFICATIONS.get(), rules, "cold classification is not hidden");
        assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.get(), 2);
        for width in [320.0, 800.0, 800.0] {
            ROOT_VARIABLE_INDEX_CLASSIFICATIONS.set(0); ROOT_VARIABLE_ELIGIBILITY_VISITS.set(0);
            INDEX_SOURCE_COMPARISONS.set(0);
            sheet.resolve_variables_for_viewport(width, 400.0);
            assert_eq!(INDEX_SOURCE_COMPARISONS.get(), rules, "retain exact full source authentication");
            assert_eq!(ROOT_VARIABLE_INDEX_CLASSIFICATIONS.get(), 0);
            assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.get(), 2);
            ROOT_VARIABLE_ELIGIBILITY_VISITS.set(0);
            original_full_scan(&sheet, width, 400.0);
            assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.get(), rules);
        }
        let mut fragment = Stylesheet::default();
        fragment.parse_and_add_author("*{--suffix:yes}");
        sheet.append_fragment(fragment);
        ROOT_VARIABLE_INDEX_CLASSIFICATIONS.set(0); ROOT_VARIABLE_ELIGIBILITY_VISITS.set(0);
        sheet.resolve_variables_for_viewport(800.0, 400.0);
        assert_eq!(ROOT_VARIABLE_INDEX_CLASSIFICATIONS.get(), 1, "classify only authenticated append suffix");
        assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.get(), 3);
        let root = sheet.idx_root_variable_rules[0];
        sheet.rules[root].original_selector = ".removed".into();
        ROOT_VARIABLE_INDEX_CLASSIFICATIONS.set(0); ROOT_VARIABLE_ELIGIBILITY_VISITS.set(0);
        sheet.resolve_variables_for_viewport(800.0, 400.0);
        assert_eq!(ROOT_VARIABLE_INDEX_CLASSIFICATIONS.get(), rules + 1, "same-count edit rebuilds eligibility");
        assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.get(), 2);
    }

    #[test]
    #[ignore = "paired complete root-variable resolution benchmark; run optimized with --ignored --nocapture"]
    fn root_variable_eligibility_complete_operation_benchmark() {
        use std::{hint::black_box, time::{Duration, Instant}};

        struct RestoreCounters(bool);
        impl Drop for RestoreCounters {
            fn drop(&mut self) { ROOT_VARIABLE_COUNT_ELIGIBILITY.set(self.0); }
        }
        let _restore = RestoreCounters(ROOT_VARIABLE_COUNT_ELIGIBILITY.replace(false));
        // Both modes retain canonical index preparation and exact source authentication.
        // This isolates indexed consumption, not a pre-change binary baseline. Existing
        // source-authentication/result-reuse test counters remain identical in both modes.
        for (name, ordinary, roots) in [
            ("single", 0, 1), ("small", 8, 2), ("sparse", 4096, 2),
            ("navigation", 40_000, 2), ("dense", 0, 128),
        ] {
            let mut source = (0..ordinary).map(|i| format!(".item-{i}{{color:red}}"))
                .collect::<String>();
            for i in 0..roots {
                source.push_str(&format!(":root{{--value-{i}:{i}}}"));
            }
            source.push_str("@media(min-width:600px){html{--media:wide}}\
                @media(max-width:599px){html{--media:narrow}}\
                @property --registered{syntax:'<length>';inherits:false;initial-value:3px}");
            let mut cold = Stylesheet::default();
            cold.parse_and_add_author(&source);
            let mut warm = cold.clone();
            check(&mut warm, 800.0, 1.0);
            check(&mut warm, 320.0, 1.0);
            for operation in ["cold", "unchanged", "media-transition"] {
                let batch = if operation == "cold" { 1 } else {
                    (8192 / warm.rules.len().max(1)).clamp(1, 64)
                };
                let mut elapsed = [Vec::new(), Vec::new()];
                // Alternating paired order limits systematic warm-cache/order bias.
                for sample in 0..9 {
                    for mode in [sample % 2, 1 - sample % 2] {
                        let mut sheet = if operation == "cold" { cold.clone() } else { warm.clone() };
                        let duration = full_scan_mode(mode == 0, || {
                            let start = Instant::now();
                            for iteration in 0..batch {
                                let width = if operation == "media-transition" && iteration % 2 == 0 {
                                    800.0
                                } else { 320.0 };
                                sheet.set_media_environment(width, 400.0, 1.0);
                                sheet.resolve_variables_for_viewport(black_box(width), 400.0);
                                black_box(&sheet.variables);
                            }
                            start.elapsed()
                        });
                        if sample >= 2 { elapsed[mode].push(duration); }
                        assert_eq!(sheet.variables.get("--media").map(String::as_str),
                            Some(if operation == "media-transition" && (batch - 1) % 2 == 0 {
                                "wide"
                            } else { "narrow" }));
                    }
                }
                let mut median = |mode: usize| -> Duration {
                    elapsed[mode].sort_unstable();
                    elapsed[mode][elapsed[mode].len() / 2] / batch as u32
                };
                let original = median(0);
                let indexed = median(1);
                eprintln!("root-eligibility {name}/{operation}: rules={} candidates={} full-scan={original:?}/op indexed={indexed:?}/op ratio={:.3}",
                    warm.rules.len(), warm.idx_root_variable_rules.len(),
                    indexed.as_secs_f64() / original.as_secs_f64());
            }
        }
    }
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
        assert_eq!(ROOT_VARIABLE_ELIGIBILITY_VISITS.with(|visits| visits.get()), sheet.idx_root_variable_rules.len(),
            "visit only authenticated root candidates, including cold and rejected preparations");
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
            assert_ne!(find(&actual[0].0, probe).unwrap().style.background.background_color,
                find(&actual[2].0, probe).unwrap().style.background.background_color,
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
            reference.idx_by_attribute.clear();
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
        assert_eq!(actual.style.text.color, Color::rgb(0, 0, 255));
        assert_eq!(actual.style.box_.width, CssLength::Px(17.0));
        assert_eq!(actual.style.box_.height, CssLength::Px(19.0));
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

#[cfg(test)]
mod candidate_bucket_survey {
    use std::collections::HashMap;

    /// Where each element's candidate rules come from, and why the rules every
    /// element receives have no subject key.
    #[test]
    #[ignore = "requires saved pages; diagnostic"]
    fn candidate_buckets() {
        for name in ["apnews.htm", "yahoofinance.html"] {
            let Some(html) = crate::layout::viewport_first_survey::inline_site(name) else { continue; };
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 1200.0, 816.0);
            frame.engine.font_system = Some(&mut renderer.font_system);
            frame.update_frame();
            frame.engine.font_system = None;
            let sheet = &frame.doc.stylesheet;
            let (mut elements, mut sums) = (0usize, [0usize; 4]);
            let (mut by_tag, mut by_class) = (HashMap::<String, usize>::new(), HashMap::<String, usize>::new());
            crate::Document::walk_all(&frame.doc.root, &mut |node| if node.is_element() {
                elements += 1;
                sums[0] += sheet.idx_universal.len();
                if let Some(rules) = sheet.idx_by_tag.get(node.tag.as_str()) {
                    sums[1] += rules.len();
                    *by_tag.entry(node.tag.clone()).or_default() += rules.len();
                }
                if let Some(rules) = node.attributes.get("id").and_then(|id| sheet.idx_by_id.get(id.as_str())) {
                    sums[2] += rules.len();
                }
                for class in node.attributes.get("class").map(|c| c.as_str()).unwrap_or("").split_ascii_whitespace() {
                    if let Some(rules) = sheet.idx_by_class.get(class) {
                        sums[3] += rules.len();
                        *by_class.entry(class.to_string()).or_default() += rules.len();
                    }
                }
            });
            let per = |total: usize| total as f64 / elements as f64;
            println!("{name}: {elements} elements; candidates per element: universal {:.1}, tag {:.1}, id {:.1}, class {:.1}",
                per(sums[0]), per(sums[1]), per(sums[2]), per(sums[3]));
            let top = |map: HashMap<String, usize>| {
                let mut entries: Vec<_> = map.into_iter().collect();
                entries.sort_by(|a, b| b.1.cmp(&a.1));
                entries.into_iter().take(8).map(|(key, total)| format!("{key} {:.1}", per(total))).collect::<Vec<_>>()
            };
            println!("{name}: top tag buckets per element {:?}", top(by_tag));
            println!("{name}: top class buckets per element {:?}", top(by_class));
            let mut kinds = HashMap::<&str, usize>::new();
            let mut samples = HashMap::<&str, Vec<&str>>::new();
            for &index in sheet.idx_universal.iter() {
                let rule = &sheet.rules[index];
                let subject: Vec<_> = rule.selectors.iter().flat_map(|selector| selector.parts.iter().rev()
                    .take_while(|part| !matches!(part, super::SelectorPart::Combinator(_)))).collect();
                let kind = if subject.iter().any(|part| matches!(part, super::SelectorPart::Attribute { .. })) { "attribute" }
                    else if subject.iter().any(|part| matches!(part, super::SelectorPart::Not(_))) { "not" }
                    else if subject.iter().any(|part| matches!(part, super::SelectorPart::Is(_) | super::SelectorPart::Where(_))) { "is/where" }
                    else if subject.iter().any(|part| matches!(part, super::SelectorPart::PseudoClass(_))) { "pseudo-class" }
                    else if !matches!(rule.pseudo_element, super::super::rule::PseudoElement::None) { "pseudo-element" }
                    else { "universal" };
                *kinds.entry(kind).or_default() += 1;
                let list = samples.entry(kind).or_default();
                if list.len() < 4 { list.push(rule.original_selector.as_str()); }
            }
            println!("{name}: {} universal rules by subject kind {kinds:?}", sheet.idx_universal.len());
            println!("{name}: universal samples {samples:?}");
        }
    }

    /// Ceiling for sharing match results between equivalent elements: an
    /// element is equivalent to an earlier one when its parent is equivalent,
    /// its tag and the attributes selectors can read are equal, and none of its
    /// candidate rules reads position, siblings, descendants or other state.
    #[test]
    #[ignore = "requires saved pages; diagnostic"]
    fn match_equivalence_ceiling() {
        use super::{Combinator, CssSelector, SelectorPart};
        fn selector_sensitive(selector: &CssSelector) -> bool { selector.parts.iter().any(part_sensitive) }
        fn part_sensitive(part: &SelectorPart) -> bool {
            match part {
                SelectorPart::Tag(_) | SelectorPart::Universal | SelectorPart::Namespace(_) | SelectorPart::Id(_)
                    | SelectorPart::Class(_) | SelectorPart::Attribute { .. } | SelectorPart::PseudoElement(_) => false,
                SelectorPart::Combinator(combinator) => !matches!(combinator, Combinator::Descendant | Combinator::Child),
                SelectorPart::Not(selector) => selector_sensitive(selector),
                SelectorPart::Is(list) | SelectorPart::Where(list) => list.iter().any(selector_sensitive),
                SelectorPart::PseudoClass(name) => !matches!(name.as_str(), "hover" | "active" | "visited" | "link"
                    | "any-link" | "root" | "focus" | "focus-visible" | "focus-within" | "modal" | "popover-open" | "fullscreen"
                    | "-webcore-in-top-layer" | "-webcore-modal-in-top-layer"
                    | "open" | "closed"),
                _ => true,
            }
        }
        fn attribute_names(part: &SelectorPart, names: &mut HashSet<String>) {
            match part {
                SelectorPart::Attribute { name, .. } => { names.insert(name.to_ascii_lowercase()); }
                SelectorPart::Not(selector) => selector.parts.iter().for_each(|part| attribute_names(part, names)),
                SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) =>
                    list.iter().for_each(|selector| selector.parts.iter().for_each(|part| attribute_names(part, names))),
                _ => {}
            }
        }
        use std::collections::HashSet;
        for name in ["apnews.htm", "yahoofinance.html"] {
            let Some(html) = crate::layout::viewport_first_survey::inline_site(name) else { continue; };
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 1200.0, 816.0);
            frame.engine.font_system = Some(&mut renderer.font_system);
            frame.update_frame();
            frame.engine.font_system = None;
            let sheet = &frame.doc.stylesheet;
            let sensitive_rules: Vec<bool> = sheet.rules.iter().map(|rule| rule.is_slotted || !rule.scopes.is_empty()
                || rule.scope_selector.is_some() || rule.selectors.iter().any(selector_sensitive)).collect();
            let mut read = HashSet::from(["id".to_string(), "class".to_string(), "href".to_string(), "open".to_string()]);
            for rule in &sheet.rules {
                for selector in &rule.selectors { selector.parts.iter().for_each(|part| attribute_names(part, &mut read)); }
            }
            struct Walk<'a> {
                sheet: &'a super::Stylesheet, sensitive_rules: &'a [bool], read: &'a HashSet<String>,
                classes: HashMap<(u32, String, Vec<(String, String)>), u32>,
                sensitive_keys: HashMap<(String, Vec<(String, String)>), bool>,
                elements: usize, shared: usize, sensitive: usize, next: u32, buf: Vec<usize>,
                // Elements per sensitive candidate rule.
                blame: HashMap<usize, usize>,
            }
            fn walk(node: &crate::types::WebCore, parent: u32, state: &mut Walk<'_>) {
                let mut class = parent;
                if node.is_element() {
                    state.elements += 1;
                    let mut attributes: Vec<(String, String)> = node.attributes.iter()
                        .filter(|(name, _)| state.read.contains(&name.to_ascii_lowercase()))
                        .map(|(name, value)| (name.to_string(), value.to_string())).collect();
                    attributes.sort();
                    let local = (node.tag.clone(), attributes);
                    let sensitive = if let Some(&known) = state.sensitive_keys.get(&local) { known } else {
                        let class_attr = node.attributes.get("class").map(String::as_str).unwrap_or("");
                        state.sheet.candidate_rules_with_attributes(&node.tag, node.attributes.get("id").map(String::as_str),
                            class_attr.split_ascii_whitespace(), node.attributes.keys(), &mut state.buf);
                        let known = state.buf.iter().any(|&rule| state.sensitive_rules[rule]);
                        state.sensitive_keys.insert(local.clone(), known);
                        known
                    };
                    if sensitive {
                        let class_attr = node.attributes.get("class").map(String::as_str).unwrap_or("");
                        state.sheet.candidate_rules_with_attributes(&node.tag, node.attributes.get("id").map(String::as_str),
                            class_attr.split_ascii_whitespace(), node.attributes.keys(), &mut state.buf);
                        for &rule in state.buf.iter().filter(|&&rule| state.sensitive_rules[rule]) {
                            *state.blame.entry(rule).or_default() += 1;
                        }
                    }
                    if sensitive || node.namespaces.has_namespaced_attributes() || node.top_layer_kind.is_some() {
                        state.sensitive += 1;
                        state.next += 1;
                        class = state.next;
                    } else {
                        let key = (parent, local.0, local.1);
                        if let Some(&existing) = state.classes.get(&key) {
                            state.shared += 1;
                            class = existing;
                        } else {
                            state.next += 1;
                            class = state.next;
                            state.classes.insert(key, class);
                        }
                    }
                }
                for child in &node.children { walk(child, class, state); }
            }
            let mut state = Walk { sheet, sensitive_rules: &sensitive_rules, read: &read, classes: HashMap::new(),
                sensitive_keys: HashMap::new(), elements: 0, shared: 0, sensitive: 0, next: 0, buf: Vec::new(),
                blame: HashMap::new() };
            walk(&frame.doc.root, 0, &mut state);
            let mut blame: Vec<(usize, usize)> = state.blame.iter().map(|(&rule, &count)| (count, rule)).collect();
            blame.sort_unstable_by(|a, b| b.cmp(a));
            for (count, rule) in blame.iter().take(25) {
                println!("{name}: sensitive rule on {count} elements: {}",
                    sheet.rules[*rule].original_selector.chars().take(100).collect::<String>());
            }
            println!("{name}: {} elements, {} equivalent to an earlier one ({:.0}%), {} sensitive, {} sensitive rules of {}, \
                attributes read by selectors {}", state.elements, state.shared, state.shared as f64 * 100.0 / state.elements as f64,
                state.sensitive, sensitive_rules.iter().filter(|&&s| s).count(), sheet.rules.len(), read.len());
        }
    }
}
