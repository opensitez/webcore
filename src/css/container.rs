//! Container queries — evaluation and the container cascade pass.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
thread_local! {
    static FILTER_CONTAINER_CANDIDATES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static CONTAINER_SORTED_INDICES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTAINER_SORT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CACHE_CONTAINER_SORTED_VARIANTS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static PRUNE_NORMAL_SUBJECTS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static LEGACY_FONT_RULE_MEMBERSHIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FONT_RULE_INDEX_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CACHE_CONTAINER_CANDIDATES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static CONTAINER_CANDIDATE_COLLECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EFFECTIVE_CONTAINER_IDS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static CONTAINER_CANDIDATE_FORCE_COLLISION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LINEAR_CONTAINER_SIBLINGS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Row entries, indexed lookups, binary-search comparisons, and linear
    // comparisons on nontrivial (len > 1) rows. Tiny comparisons are counted separately.
    static CONTAINER_SIBLING_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    static CONTAINER_SIBLING_TINY_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Actual capacity growth of ID map, tag map, tag vectors; tag-row builds.
    static CONTAINER_SIBLING_STORAGE: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    static CONTAINER_ROW_CONDITIONS_ORIGINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTAINER_ROW_CONDITION_COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    // Condition-group calls and ancestor entries inspected for container selection.
    static CONTAINER_ROW_CONDITION_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
fn count_container_sibling_storage(slot: usize, growth: usize) {
    CONTAINER_SIBLING_STORAGE.with(|storage| {
        let mut counts = storage.get();
        counts[slot] += growth;
        storage.set(counts);
    });
}

#[cfg(test)]
fn count_container_sibling_work(slot: usize) {
    CONTAINER_SIBLING_WORK.with(|work| {
        let mut counts = work.get();
        counts[slot] += 1;
        work.set(counts);
    });
}

struct ContainerSiblingIndex<'a> {
    first_ids: HashMap<u32, usize>,
    tags: Option<HashMap<(Namespace, std::borrow::Cow<'a, str>), Vec<usize>>>,
}

impl<'a> ContainerSiblingIndex<'a> {
    fn new(row: &'a [SiblingInfo], wrapper_types: bool) -> Option<Self> {
        #[cfg(test)]
        if LINEAR_CONTAINER_SIBLINGS.with(|flag| flag.get()) { return None; }
        if row.len() <= 1 { return None; }
        let mut index = Self { first_ids: HashMap::new(), tags: wrapper_types.then(HashMap::new) };
        #[cfg(test)]
        if wrapper_types { count_container_sibling_storage(3, 1); }
        for (position, sibling) in row.iter().enumerate() {
            #[cfg(test)]
            count_container_sibling_work(0);
            #[cfg(test)]
            let before_ids = index.first_ids.capacity();
            // Match the old first-ID search, including duplicate and zero IDs.
            index.first_ids.entry(sibling.node_id).or_insert(position);
            #[cfg(test)]
            count_container_sibling_storage(0, index.first_ids.capacity() - before_ids);
            if let Some(tags) = &mut index.tags {
                #[cfg(test)]
                let before_tags = tags.capacity();
                let positions = tags.entry(super::matching::expanded_name_key(
                    &sibling.namespaces, &sibling.tag)).or_default();
                #[cfg(test)]
                let before_positions = positions.capacity();
                positions.push(position);
                #[cfg(test)]
                count_container_sibling_storage(2, positions.capacity() - before_positions);
                #[cfg(test)]
                count_container_sibling_storage(1, tags.capacity() - before_tags);
            }
        }
        Some(index)
    }
}

fn container_sibling_position(row: &[SiblingInfo], index: Option<&ContainerSiblingIndex<'_>>,
    id: u32, fallback: usize,
) -> usize {
    if let Some(index) = index {
        #[cfg(test)]
        count_container_sibling_work(1);
        return index.first_ids.get(&id).copied().unwrap_or(fallback);
    }
    row.iter().position(|sibling| {
        #[cfg(test)]
        if row.len() > 1 { count_container_sibling_work(3); }
        else { CONTAINER_SIBLING_TINY_COMPARISONS.with(|count| count.set(count.get() + 1)); }
        sibling.node_id == id
    }).unwrap_or(fallback)
}

fn container_sibling_type_positions_in_namespace(row: &[SiblingInfo], index: Option<&ContainerSiblingIndex<'_>>,
    namespaces: &NamespaceMetadata, tag: &str, position: usize,
) -> (usize, usize) {
    if let Some(tags) = index.and_then(|index| index.tags.as_ref()) {
        #[cfg(test)]
        count_container_sibling_work(1);
        let key = super::matching::expanded_name_key(namespaces, tag);
        let Some(positions) = tags.get(&key) else { return (0, 0); };
        let prefix = positions.partition_point(|&entry| {
            #[cfg(test)]
            count_container_sibling_work(2);
            entry < position
        });
        return (prefix, positions.len());
    }
    let matches = |sibling: &SiblingInfo| {
        #[cfg(test)]
        if row.len() > 1 { count_container_sibling_work(3); }
        else { CONTAINER_SIBLING_TINY_COMPARISONS.with(|count| count.set(count.get() + 1)); }
        namespaces.same_expanded_name(tag, &sibling.namespaces, &sibling.tag)
    };
    (row[..position.min(row.len())].iter().filter(|sibling| matches(sibling)).count(),
        row.iter().filter(|sibling| matches(sibling)).count())
}

#[cfg(test)]
fn container_sibling_type_positions(row: &[SiblingInfo], index: Option<&ContainerSiblingIndex<'_>>,
    tag: &str, position: usize) -> (usize, usize) {
    let default = NamespaceMetadata::default();
    let namespaces = row.get(position).map_or(&default, |node| node.namespaces.as_ref());
    container_sibling_type_positions_in_namespace(row, index, namespaces, tag, position)
}

fn necessary_container_subjects(rule: &CssRule) -> Option<Vec<CssSelector>> {
    if rule.container_condition.is_empty() || rule.is_slotted || !rule.scopes.is_empty()
        || rule.selectors.is_empty() {
        return None;
    }
    let mut subjects = Vec::new();
    for selector in &rule.selectors {
        if !selector.valid || selector.parts.iter().any(|part|
            matches!(part, SelectorPart::Combinator(Combinator::Column))) {
            return None;
        }
        let start = selector.parts.iter().rposition(|part|
            matches!(part, SelectorPart::Combinator(_))).map_or(0, |index| index + 1);
        let parts: Vec<_> = selector.parts[start..].iter().filter(|part| matches!(part,
            SelectorPart::Tag(_) | SelectorPart::Id(_) | SelectorPart::Class(_)
                | SelectorPart::Attribute { .. })).cloned().collect();
        if parts.is_empty() { return None; }
        // Outer compound terms are conjunctive even alongside functions. Never
        // extract terms from function arguments or the ancestor compound.
        subjects.push(CssSelector::new(parts));
    }
    Some(subjects)
}

fn sort_container_candidates(candidates: &mut Vec<usize>, stylesheet: &Stylesheet, font_candidates_needed: bool) {
    let filter = !font_candidates_needed;
    #[cfg(test)]
    let filter = filter && FILTER_CONTAINER_CANDIDATES.with(|enabled| enabled.get());
    // Font resolution below reuses normal candidates. Otherwise only the
    // existing container-rule subset is consumed by this sorted traversal.
    if filter {
        candidates.retain(|index| !stylesheet.rules[*index].container_condition.is_empty());
    }
    #[cfg(test)]
    CONTAINER_SORTED_INDICES.with(|count| count.set(count.get() + candidates.len()));
    #[cfg(test)]
    CONTAINER_SORT_CALLS.with(|count| count.set(count.get() + 1));
    candidates.sort_unstable();
}

// ─── Container Cascade Pass ───────────────────────────────────────────────────

/// An entry on the container ancestor stack built during `apply_container_cascade_tree`.
#[derive(Clone)]
pub struct ContainerEntry {
    /// css-conditional-5 scroll-state snapshot (`scroll_state::snapshot`).
    pub scroll_state: Option<super::scroll_state::Snapshot>,
    pub width: f32,
    pub height: f32,
    pub container_type: crate::types::ContainerType,
    pub name: String,
    pub style: std::sync::Arc<crate::types::ComputedStyle>,
    /// The container element's attributes: `attr()` in a `style()` query
    /// value reads the query container (css-values-5 §7.7).
    pub attrs: crate::dom::attrs::AttrMap,
}

pub(crate) struct AppliedContainerStyle {
    rules: Vec<usize>,
    font_basis: Option<[u32; 14]>,
    font_value: Option<CssLength>,
    font_scope: Option<std::sync::Arc<crate::types::var_map::VarMap>>,
    font_rules: Vec<usize>,
}

impl AppliedContainerStyle {
    fn new() -> Self {
        Self {
            rules: Vec::new(),
            font_basis: None,
            font_value: None,
            font_scope: None,
            font_rules: Vec::new(),
        }
    }
}

pub(crate) fn length_has_container_units(length: &CssLength) -> bool {
    match length {
        CssLength::Cqw(_)
        | CssLength::Cqh(_)
        | CssLength::Cqi(_)
        | CssLength::Cqb(_)
        | CssLength::Cqmin(_)
        | CssLength::Cqmax(_) => true,
        CssLength::CalcExpr(node) => calc_has_container_units(node),
        CssLength::Min(values) | CssLength::Max(values) => {
            values.iter().any(length_has_container_units)
        }
        CssLength::Clamp(values) => values.iter().any(length_has_container_units),
        CssLength::FitContentArg(value) => length_has_container_units(value),
        CssLength::CalcSize(value) => calc_has_container_units(&value.calculation),
        _ => false,
    }
}

fn calc_has_container_units(node: &CalcNode) -> bool {
    match node {
        CalcNode::Value(value) => length_has_container_units(value),
        CalcNode::Add(a, b)
        | CalcNode::Sub(a, b)
        | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => calc_has_container_units(a) || calc_has_container_units(b),
        CalcNode::Mul(value, _) | CalcNode::Div(value, _) => calc_has_container_units(value),
        CalcNode::Function(_, values) => values.iter().any(calc_has_container_units),
        CalcNode::Scalar(_, _) => false,
    }
}

fn raw_has_container_units(value: &str) -> bool {
    let possible = value.as_bytes().windows(3).any(|part| {
        part[0].eq_ignore_ascii_case(&b'c')
            && part[1].eq_ignore_ascii_case(&b'q')
            && matches!(
                part[2].to_ascii_lowercase(),
                b'w' | b'h' | b'i' | b'b' | b'm'
            )
    });
    if !possible && !value.contains('\\') {
        return false;
    }
    // Strings, URLs and identifiers containing "cq" are not dimensions. Keep
    // the no-unit path allocation-free, then reuse the CSS numeric tokenizer.
    super::syntax::numeric_components(value)
        .iter()
        .any(|component| {
            ["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"]
                .iter()
                .any(|unit| component.unit.eq_ignore_ascii_case(unit))
        })
}

fn context_computed_property(id: properties::PropertyId) -> bool {
    super::fill_stroke::is_property(id) || super::grid_parse::placement_indices(id).is_some()
        || matches!(id, properties::PropertyId::Font | properties::PropertyId::FontSize
        | properties::PropertyId::Order | properties::PropertyId::ZIndex | properties::PropertyId::Opacity)
        || matches!(id, properties::PropertyId::TextDecoration | properties::PropertyId::TextDecorationThickness)
}

fn context_computed_property_name(name: &str) -> bool {
    context_computed_property(properties::resolve(name))
}

fn font_value_has_container_units(id: properties::PropertyId, value: &CssValue) -> bool {
    if !context_computed_property(id) {
        return false;
    }
    match value {
        CssValue::Length(value) => length_has_container_units(value),
        CssValue::TextDecoration(value) => length_has_container_units(&value.thickness),
        CssValue::IntegerCalculation(node) => calc_has_container_units(node),
        CssValue::OpacityCalculation(node, _) => calc_has_container_units(node),
        CssValue::PreparedPaint(value) => value.has_container_units(),
        CssValue::PreparedGridPlacement(value) => raw_has_container_units(&value.source),
        CssValue::Raw(value) => raw_has_container_units(value),
        _ => false,
    }
}

fn rule_has_container_font(rule: &CssRule) -> bool {
    rule.compiled_decls
        .iter()
        .chain(&rule.compiled_important)
        .any(|(id, value)| font_value_has_container_units(*id, value))
        || rule
            .declarations
            .iter()
            .chain(rule.important_declarations.iter())
            .any(|(name, value)| {
                context_computed_property_name(name) && raw_has_container_units(value)
            })
}

#[cfg(test)]
#[test]
fn decoration_owner_units_compiled_shorthand_preserves_container_dependency() {
    for declaration in ["text-decoration:underline 10cqi", "text-decoration-thickness:10cqi"] {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(&format!("#owner{{{declaration}}}"));
        let rule = sheet.rules.last_mut().unwrap();
        rule.compile_declarations();
        assert!(!rule.compiled_decls.is_empty());
        rule.declarations = Default::default();
        rule.important_declarations = Default::default();
        assert!(rule_has_container_font(rule), "compiled discovery: {declaration}");
        assert!(rule_resolves_container_font(rule,&crate::types::var_map::VarMap::new()), "compiled resolution: {declaration}");
    }
}

fn rule_has_variable_font(rule: &CssRule) -> bool {
    rule.declarations
        .iter()
        .chain(rule.important_declarations.iter())
        .any(|(name, value)| {
            context_computed_property_name(name) && contains_var_function(value)
        })
        || rule
            .compiled_decls
            .iter()
            .chain(&rule.compiled_important)
            .any(|(id, value)| {
                context_computed_property(*id)
                    && matches!(value, CssValue::Raw(value) if contains_var_function(value))
            })
}

/// Also detects inline and custom-property sources: @container rules are not
/// required for query-container font units to depend on laid-out dimensions.
pub(crate) fn has_container_font_units(root: &WebCore, stylesheet: &Stylesheet) -> bool {
    has_live_container_font_units(root, FontDependencyFlags::from_stylesheet(stylesheet))
}

/// One rule's container-query font-unit dependencies, derived once when its
/// declarations compile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContainerFontUnits {
    direct: bool,
    variable_font: bool,
    custom_units: bool,
}

impl ContainerFontUnits {
    pub(crate) fn of(rule: &CssRule) -> Self {
        Self {
            direct: rule_has_container_font(rule),
            variable_font: rule_has_variable_font(rule),
            custom_units: rule.declarations.iter().chain(rule.important_declarations.iter())
                .any(|(name, value)| name.starts_with("--") && raw_has_container_units(value)),
        }
    }
}

#[derive(Clone, Copy)]
struct FontDependencyFlags {
    direct: bool,
    variable_font: bool,
    variable_units: bool,
}

impl FontDependencyFlags {
    fn from_stylesheet(stylesheet: &Stylesheet) -> Self {
        let direct = stylesheet.rules.iter().any(|rule| rule.container_font_units.direct);
        if direct {
            return Self {
                direct,
                variable_font: false,
                variable_units: false,
            };
        }
        Self {
            direct,
            variable_font: stylesheet.rules.iter().any(|rule| rule.container_font_units.variable_font),
            variable_units: stylesheet
                .variables
                .values()
                .any(|value| raw_has_container_units(value))
                || stylesheet.rules.iter().any(|rule| rule.container_font_units.custom_units),
        }
    }
}

fn has_live_container_font_units(root: &WebCore, flags: FontDependencyFlags) -> bool {
    if flags.direct {
        return true;
    }
    let mut variable_font = flags.variable_font;
    let mut variable_units = flags.variable_units;
    if variable_font && variable_units {
        return true;
    }
    let mut stack = vec![(root, None)];
    let mut scopes = HashSet::new();
    while let Some((node, nearest_boundary)) = stack.pop() {
        if super::cascade::accepts_svg_presentational_hints(node, nearest_boundary)
            && let Some(value) = node.attributes.get("font-size")
        {
            if raw_has_container_units(value) { return true; }
            variable_font |= contains_var_function(value);
            if variable_font && variable_units { return true; }
        }
        if let Some(inline) = node
            .attributes
            .get("style")
            .filter(|inline| raw_has_container_units(inline) || contains_var_function(inline))
        {
            let (normal, important) = parse_declarations_important(inline);
            if normal.iter().chain(important.iter()).any(|(name, value)| {
                context_computed_property_name(name) && raw_has_container_units(value)
            }) {
                return true;
            }
            variable_font |= normal.iter().chain(important.iter()).any(|(name, value)| {
                context_computed_property_name(name) && contains_var_function(value)
            });
            variable_units |= normal
                .iter()
                .chain(important.iter())
                .any(|(name, value)| name.starts_with("--") && raw_has_container_units(value));
            if variable_font && variable_units {
                return true;
            }
        }
        if variable_font
            && scopes.insert(std::sync::Arc::as_ptr(&node.style.custom_props) as usize)
            && node
                .style
                .custom_props
                .values()
                .any(|value| raw_has_container_units(value))
        {
            return true;
        }
        let boundary = if super::cascade::svg_hint_integration_boundary(&node.tag) {
            Some(node.tag.as_str())
        } else { nearest_boundary };
        stack.extend(node.effective_children().iter().map(|child| (child, boundary)));
    }
    false
}

#[cfg(test)]
mod svg_hint_font_discovery_tests {
    use super::*;

    #[test]
    fn svg_hint_font_discovery_direct_units_and_variables_reach_settlement() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        for unit in ["cqw", "cqh", "cqi", "cqb"] {
            for source in [format!("<svg font-size='2{unit}'></svg>"),
                format!("<svg><g font-size='2{unit}'><text>Text</text></g></svg>"),
                format!("<style>:root{{--size:2{unit}}}</style><svg font-size='var(--size)'></svg>")] {
                let doc = renderer.load_html_vp(&source, 640.0, 320.0);
                assert!(has_container_font_units(&doc.root, &doc.stylesheet), "{source}");
            }
        }
    }

    #[test]
    fn svg_hint_font_discovery_uses_nearest_axis_eligible_ancestor_not_self() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        for (unit, horizontal, vertical) in [("cqw", 400.0, 800.0),
            ("cqh", 200.0, 80.0), ("cqi", 400.0, 80.0),
            ("cqb", 200.0, 800.0)] {
            for (mode, basis) in [("horizontal-tb", horizontal), ("vertical-rl", vertical)] {
                let expected = CssLength::Px(CssLength::Percent(2.0).resolve(16.0, basis, 16.0));
                let source = format!("<!doctype html><style>body{{margin:0}}#outer{{container-type:size;width:80%;height:200px;writing-mode:{mode}}}#near{{container-type:inline-size;width:50%;height:80px}}svg{{container-type:size}}</style><div id=outer><div id=near><svg id=probe width=180 height=90 font-size='2{unit}'><text id=child>Inherited</text></svg></div></div>");
                let doc = renderer.load_html_vp(&source, 1000.0, 400.0);
                for id in ["probe", "child"] {
                    let node = doc.get_element_by_id(id).unwrap();
                    assert_eq!(doc.get_box_by_id(node).unwrap().style.font.font_size, expected,
                        "{unit}/{mode}/{id}");
                }
            }
        }
    }

    #[test]
    fn svg_hint_font_discovery_preserves_html_boundaries_and_nested_svg_readmission() {
        for source in ["<div font-size='2cqw'>HTML</div>",
            "<svg><foreignObject><div font-size='2cqh'>HTML</div></foreignObject></svg>",
            "<svg><desc><div font-size='2cqi'>HTML</div></desc></svg>",
            "<svg><title><span font-size='2cqb'>HTML</span></title></svg>"] {
            let doc = crate::parse_html(source);
            assert!(!has_container_font_units(&doc.root, &doc.stylesheet), "{source}");
        }
        let doc = crate::parse_html("<svg><foreignObject><div font-size='2cqh'><svg font-size='2cqw'><text>SVG</text></svg></div></foreignObject></svg>");
        assert!(has_container_font_units(&doc.root, &doc.stylesheet));
    }
}

pub(crate) fn font_query_sizes<'a>(
    entries: impl Iterator<Item = &'a ContainerEntry>,
    writing_mode: WritingMode,
) -> QueryContainerSizes {
    let mut query = QueryContainerSizes {
        fallback_vertical: writing_mode != WritingMode::HorizontalTB,
        ..Default::default()
    };
    for entry in entries {
        let vertical = entry.style.text.writing_mode != WritingMode::HorizontalTB;
        // Not a size container (`query_entry_size`): units skip it.
        if entry.width.is_nan() { continue; }
        match entry.container_type {
            ContainerType::Normal => {}
            ContainerType::InlineSize => {
                if vertical {
                    query.height.get_or_insert(entry.height);
                } else {
                    query.width.get_or_insert(entry.width);
                }
                query
                    .inline
                    .get_or_insert(if vertical { entry.height } else { entry.width });
            }
            ContainerType::Size => {
                query.width.get_or_insert(entry.width);
                query.height.get_or_insert(entry.height);
                query
                    .inline
                    .get_or_insert(if vertical { entry.height } else { entry.width });
                query
                    .block
                    .get_or_insert(if vertical { entry.width } else { entry.height });
            }
        }
    }
    query
}

fn rule_resolves_container_font(rule: &CssRule, vars: &crate::types::var_map::VarMap) -> bool {
    let resolves = |value: &str| {
        if contains_var_function(value) {
            raw_has_container_units(&resolve_var_references(value, vars))
        } else {
            raw_has_container_units(value)
        }
    };
    rule.compiled_decls
        .iter()
        .chain(&rule.compiled_important)
        .any(|(id, value)| {
            context_computed_property(*id) && match value {
                CssValue::Length(value) => length_has_container_units(value),
                CssValue::TextDecoration(value) => length_has_container_units(&value.thickness),
                CssValue::IntegerCalculation(node) => calc_has_container_units(node),
                CssValue::OpacityCalculation(node, _) => calc_has_container_units(node),
                CssValue::PreparedPaint(value) => value.has_container_units(),
                CssValue::PreparedGridPlacement(value) => raw_has_container_units(&value.source),
                CssValue::Raw(value) => resolves(value),
                _ => false,
            }
        })
        || rule
            .declarations
            .iter()
            .chain(rule.important_declarations.iter())
            .any(|(name, value)| context_computed_property_name(name) && resolves(value))
}

struct FontRuleMembership {
    indexed: Vec<bool>,
    #[cfg(test)]
    legacy: HashSet<usize>,
}

impl FontRuleMembership {
    fn new(rule_count: usize, indices: impl IntoIterator<Item = usize>) -> Self {
        let mut indexed = vec![false; rule_count];
        for index in indices { indexed[index] = true; }
        Self {
            #[cfg(test)]
            legacy: indexed.iter().enumerate().filter_map(|(index, member)| member.then_some(index)).collect(),
            indexed,
        }
    }

    fn contains(&self, index: &usize) -> bool {
        #[cfg(test)]
        {
            if LEGACY_FONT_RULE_MEMBERSHIP.with(|legacy| legacy.get()) {
                return self.legacy.contains(index);
            }
            FONT_RULE_INDEX_LOOKUPS.with(|count| count.set(count.get() + 1));
        }
        self.indexed.get(*index).copied().unwrap_or(false)
    }
}

struct FontDependencies {
    rules: FontRuleMembership,
    resolved: HashMap<(usize, usize), (std::sync::Arc<crate::types::var_map::VarMap>, bool)>,
    /// Per rule: the custom properties its font-relevant values can read, and
    /// verdicts already decided for particular values of them.
    by_variables: HashMap<usize, FontRuleVariables>,
}

struct FontRuleVariables {
    names: Vec<String>,
    verdicts: Vec<(Vec<Option<String>>, bool)>,
}

const FONT_RULE_VARIABLE_VERDICTS: usize = 64;

/// Every custom property name a rule's font-relevant raw values mention.
/// A superset of what `var()` resolution reads, so equal values for these
/// names give equal resolutions.
fn font_rule_variable_names(rule: &CssRule) -> Vec<String> {
    let mut names = Vec::new();
    let raw = rule.compiled_decls.iter().chain(&rule.compiled_important)
        .filter(|(id, _)| context_computed_property(*id))
        .filter_map(|(_, value)| match value { CssValue::Raw(value) => Some(value.as_str()), _ => None })
        .chain(rule.declarations.iter().chain(rule.important_declarations.iter())
            .filter(|(name, _)| context_computed_property_name(name))
            .map(|(_, value)| value.as_str()));
    for value in raw {
        let bytes = value.as_bytes();
        let mut index = 0;
        while let Some(found) = value[index..].find("--") {
            let start = index + found;
            let mut end = start + 2;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric()
                || matches!(bytes[end], b'-' | b'_') || bytes[end] >= 0x80) { end += 1; }
            while !value.is_char_boundary(end) { end += 1; }
            let name = &value[start..end];
            if !names.iter().any(|known| known == name) { names.push(name.to_string()); }
            index = end.max(start + 2);
        }
    }
    names
}

struct ContainerCandidateEntry {
    tag: String,
    id: Option<String>,
    classes: String,
    indices: Vec<usize>,
    sorted: [Option<Vec<usize>>; 2],
}

#[derive(Default)]
struct ContainerCandidateCache {
    buckets: HashMap<u64, Vec<ContainerCandidateEntry>>,
    entries: usize,
    indices: usize,
    key_bytes: usize,
    /// The pass's rule `@media` truth ([`Stylesheet::rule_media_matches`]),
    /// for the stylesheet and viewport it was built for.
    media: Option<(ContainerMediaKey, std::rc::Rc<[bool]>)>,
}

/// Stylesheet address and rule count, viewport and device pixel ratio bits.
type ContainerMediaKey = (usize, usize, u32, u32, u32);

impl ContainerCandidateCache {
    /// Each rule's `@media` truth by index, built once per stylesheet and
    /// viewport rather than parsed from the condition text per element.
    fn media_table(&mut self, sheet: &Stylesheet, vw: f32, vh: f32) -> std::rc::Rc<[bool]> {
        let key = (sheet as *const Stylesheet as usize, sheet.rules.len(), vw.to_bits(), vh.to_bits(),
            sheet.device_pixel_ratio().to_bits());
        if let Some((known, table)) = &self.media && *known == key { return table.clone(); }
        #[cfg(test)]
        media_table_tests::record_build();
        let table: std::rc::Rc<[bool]> = sheet.rule_media_matches(vw, vh).into();
        self.media = Some((key, table.clone()));
        table
    }

    const MAX_ENTRIES: usize = 4096;
    const MAX_INDICES: usize = 262144;
    const MAX_KEY_BYTES: usize = 262144;

    fn fill(&mut self, node: &WebCore, sheet: &Stylesheet, out: &mut Vec<usize>,
    ) {
        self.fill_variant(node, sheet, out, None);
    }

    fn fill_sorted(&mut self, node: &WebCore, sheet: &Stylesheet,
        out: &mut Vec<usize>, font_candidates_needed: bool,
    ) {
        #[cfg(test)]
        if !CACHE_CONTAINER_SORTED_VARIANTS.with(|flag| flag.get()) {
            self.fill(node, sheet, out);
            sort_container_candidates(out, sheet, font_candidates_needed);
            return;
        }
        self.fill_variant(node, sheet, out, Some(font_candidates_needed));
    }

    fn fill_variant(&mut self, node: &WebCore, sheet: &Stylesheet,
        out: &mut Vec<usize>, sorted: Option<bool>,
    ) {
        use std::hash::{Hash, Hasher};
        let raw_id = node.attributes.get("id").map(String::as_str);
        #[cfg(not(test))]
        let id = sheet.candidate_index_id(raw_id);
        #[cfg(test)]
        let id = if EFFECTIVE_CONTAINER_IDS.with(|flag| flag.get()) {
            sheet.candidate_index_id(raw_id)
        } else { raw_id };
        let classes = node.attributes.get("class").map_or("", String::as_str);
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (node.tag.as_str(), id, classes).hash(&mut hash);
        let key = hash.finish();
        #[cfg(test)]
        let key = if CONTAINER_CANDIDATE_FORCE_COLLISION.with(|flag| flag.get()) { 0 } else { key };
        #[cfg(test)]
        let enabled = CACHE_CONTAINER_CANDIDATES.with(|flag| flag.get())
            && FILTER_CONTAINER_CANDIDATES.with(|flag| flag.get());
        #[cfg(not(test))]
        let enabled = true;
        if enabled && let Some(entry) = self.buckets.get_mut(&key).and_then(|bucket|
            bucket.iter_mut().find(|entry| entry.tag == node.tag && entry.id.as_deref() == id
                && entry.classes == classes))
        {
            out.clear();
            if let Some(font) = sorted
                && let Some(indices) = &entry.sorted[usize::from(font)] {
                out.extend_from_slice(indices);
                return;
            }
            out.extend_from_slice(&entry.indices);
            if let Some(font) = sorted {
                sort_container_candidates(out, sheet, font);
                if out.len() <= Self::MAX_INDICES - self.indices {
                    self.indices += out.len();
                    entry.sorted[usize::from(font)] = Some(out.clone());
                }
            }
            return;
        }
        #[cfg(test)]
        CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.set(count.get() + 1));
        sheet.candidate_rules(&node.tag, raw_id, classes.split_ascii_whitespace(), out);
        let key_bytes = node.tag.len() + id.map_or(0, str::len) + classes.len();
        if !enabled || self.entries >= Self::MAX_ENTRIES
            || out.len() > Self::MAX_INDICES - self.indices
            || key_bytes > Self::MAX_KEY_BYTES - self.key_bytes {
            if let Some(font) = sorted { sort_container_candidates(out, sheet, font); }
            return;
        }
        let mut entry = ContainerCandidateEntry {
            tag: node.tag.clone(), id: id.map(str::to_owned), classes: classes.to_owned(), indices: out.clone(),
            sorted: [None, None],
        };
        self.entries += 1;
        self.indices += out.len();
        self.key_bytes += key_bytes;
        if let Some(font) = sorted {
            sort_container_candidates(out, sheet, font);
            if out.len() <= Self::MAX_INDICES - self.indices {
                self.indices += out.len();
                entry.sorted[usize::from(font)] = Some(out.clone());
            }
        }
        self.buckets.entry(key).or_default().push(entry);
    }
}

impl FontDependencies {
    fn resolves(
        &mut self,
        index: usize,
        rule: &CssRule,
        scope: &std::sync::Arc<crate::types::var_map::VarMap>,
    ) -> bool {
        let key = (index, std::sync::Arc::as_ptr(scope) as usize);
        if let Some((retained, verdict)) = self.resolved.get(&key) {
            if std::sync::Arc::ptr_eq(retained, scope) {
                return *verdict;
            }
        }
        // Resolution reads the scope only through the names the rule mentions;
        // values that themselves reference variables keep the identity cache.
        let variables = self.by_variables.entry(index).or_insert_with(|| FontRuleVariables {
            names: font_rule_variable_names(rule), verdicts: Vec::new(),
        });
        let values: Option<Vec<Option<&String>>> = variables.names.iter()
            .map(|name| match scope.get(name) {
                Some(value) if value.contains("--") => None,
                value => Some(value),
            })
            .collect();
        if let Some(values) = &values
            && let Some((_, verdict)) = variables.verdicts.iter().find(|(known, _)|
                known.len() == values.len()
                    && known.iter().zip(values).all(|(known, value)| known.as_ref() == *value))
        {
            return *verdict;
        }
        let verdict = rule_resolves_container_font(rule, scope);
        if let Some(values) = values
            && variables.verdicts.len() < FONT_RULE_VARIABLE_VERDICTS
        {
            variables.verdicts.push((values.into_iter().map(|value| value.cloned()).collect(), verdict));
        }
        // Retain provenance for both positive and negative results. This cache
        // lives only for this postpass, with bounded ownership of variable maps.
        if self.resolved.len() < 4096 {
            self.resolved.insert(key, (scope.clone(), verdict));
        }
        verdict
    }
}

fn inline_has_query_font(node: &WebCore) -> bool {
    node.attributes
        .get("style")
        .filter(|inline| raw_has_container_units(inline) || contains_var_function(inline))
        .is_some_and(|inline| {
            let (normal, important) = parse_declarations_important(inline);
            normal.iter().chain(important.iter()).any(|(name, value)| {
                context_computed_property_name(name)
                    && raw_has_container_units(&resolve_var_references(
                        value,
                        &node.style.custom_props,
                    ))
            })
        })
}

fn svg_hint_has_query_font(node: &WebCore, ancestors: &[AncestorInfo]) -> bool {
    if !super::cascade::accepts_svg_presentational_hints(node, None) { return false; }
    let Some(value) = node.attributes.get("font-size") else { return false; };
    if !raw_has_container_units(value) && !contains_var_function(value) { return false; }
    let boundary = ancestors.iter().rev().map(|ancestor| ancestor.tag.as_str())
        .find(|tag| super::cascade::svg_hint_integration_boundary(tag));
    super::cascade::accepts_svg_presentational_hints(node, boundary)
        && if contains_var_function(value) {
            raw_has_container_units(&resolve_var_references(value, &node.style.custom_props))
        } else { raw_has_container_units(value) }
}

fn copy_container_font_result(node: &mut WebCore, candidate: &ComputedStyle) -> bool {
    let state_opacity_changed = |old: &ComputedStyle, new: &ComputedStyle| {
        [(&old.hover_style, &new.hover_style), (&old.active_style, &new.active_style),
            (&old.visited_style, &new.visited_style)].into_iter().any(|(old, new)| {
                matches!((old, new), (Some(old), Some(new)) if old.effects.opacity != new.effects.opacity
                    || old.rare().fill_stroke != new.rare().fill_stroke
                    || !super::decoration_thickness::same(old,new))
            })
    };
    let copy_context_values = |old: &mut ComputedStyle, new: &ComputedStyle| {
        let changed = old.font.font_size != new.font.font_size || old.font.line_height != new.font.line_height
            || old.layout.order != new.layout.order
            || old.box_.z_index != new.box_.z_index || old.box_.z_index_is_auto != new.box_.z_index_is_auto
            || old.effects.opacity != new.effects.opacity || old.rare().fill_stroke != new.rare().fill_stroke
            || !super::decoration_thickness::same(old,new)
            || state_opacity_changed(old, new);
        old.font.font_size = new.font.font_size.clone();
        old.font.font_size_keyword = new.font.font_size_keyword;
        // Relative line heights inherit as px of this font size.
        if old.font.line_height != new.font.line_height {
            old.font.line_height = new.font.line_height.clone();
        }
        old.layout.order = new.layout.order;
        old.box_.z_index = new.box_.z_index;
        old.box_.z_index_is_auto = new.box_.z_index_is_auto;
        old.effects.opacity = new.effects.opacity;
        if !super::decoration_thickness::same(old,new) { super::decoration_thickness::copy_result(old,new); }
        if old.rare().fill_stroke != new.rare().fill_stroke {
            old.rare_mut().fill_stroke = new.rare().fill_stroke.clone();
        }
        for (old, new) in [(&mut old.hover_style, &new.hover_style),
            (&mut old.active_style, &new.active_style), (&mut old.visited_style, &new.visited_style)] {
            if let (Some(old), Some(new)) = (old, new) {
                old.effects.opacity = new.effects.opacity;
                if !super::decoration_thickness::same(old,new) { super::decoration_thickness::copy_result(old,new); }
                if old.rare().fill_stroke != new.rare().fill_stroke {
                    old.rare_mut().fill_stroke = new.rare().fill_stroke.clone();
                }
            }
        }
        changed
    };
    let mut changed = node.style.font.font_size != candidate.font.font_size
        || node.style.font.line_height != candidate.font.line_height
        || node.style.layout.order != candidate.layout.order || node.style.box_.z_index != candidate.box_.z_index
        || node.style.box_.z_index_is_auto != candidate.box_.z_index_is_auto || node.style.effects.opacity != candidate.effects.opacity
        || node.style.rare().fill_stroke != candidate.rare().fill_stroke
        || !super::decoration_thickness::same(&node.style,candidate)
        || state_opacity_changed(&node.style, candidate);
    macro_rules! copy_pseudo_fonts {
        ($($field:ident),+ $(,)?) => {{
            $(if let (Some(old), Some(new)) = (&node.style.$field, &candidate.$field) {
                if old.font.font_size != new.font.font_size || old.font.line_height != new.font.line_height
                    || old.layout.order != new.layout.order
                    || old.box_.z_index != new.box_.z_index || old.box_.z_index_is_auto != new.box_.z_index_is_auto
                    || old.effects.opacity != new.effects.opacity || old.rare().fill_stroke != new.rare().fill_stroke
                    || !super::decoration_thickness::same(old,new)
                    || state_opacity_changed(old, new) {
                    changed |= copy_context_values(
                        std::sync::Arc::make_mut(std::sync::Arc::make_mut(&mut node.style).$field.as_mut().unwrap()), new);
                }
            })+
        }};
    }
    if changed {
        copy_context_values(std::sync::Arc::make_mut(&mut node.style), candidate);
    }
    copy_pseudo_fonts!(
        before_style,
        after_style,
        selection_style,
        placeholder_style,
        marker_style,
        backdrop_style,
        file_selector_button_style,
        details_content_style,
        spelling_error_style,
        grammar_error_style,
        first_line_style,
        first_letter_style
    );
    if changed {
        node.layout.layout_dirty = true;
    }
    changed
}

/// Style queries can react to paint-only changes even when container geometry is stable.
pub(crate) fn has_container_style_queries(stylesheet: &Stylesheet) -> bool {
    stylesheet.rules.iter().any(|rule| {
        std::iter::once(&rule.container_condition)
            .chain(&rule.nested_container_conditions)
            .any(|condition| super::syntax::find_function(condition, "style").is_some())
    })
}

pub(crate) fn container_rules_require_color_replay(stylesheet: &Stylesheet) -> bool {
    use super::properties::{includes_longhand, resolve, PropertyId};
    use PropertyId::*;
    let masked = [
        Color, BackgroundColor, BackgroundImage, BackgroundSize, BackgroundRepeat,
        BackgroundPositionX, BackgroundPositionY, BackgroundAttachment,
        BackgroundOrigin, BackgroundClip, BackgroundBlendMode, BoxShadow,
        ZIndex, Opacity, Cursor, BorderTopColor, BorderRightColor, BorderBottomColor,
        BorderLeftColor, BorderInlineStartColor, BorderInlineEndColor,
        BorderBlockStartColor, BorderBlockEndColor, OutlineWidth, OutlineStyle,
        BorderRadius, BorderTopLeftRadius, BorderTopRightRadius,
        BorderBottomLeftRadius, BorderBottomRightRadius, BorderStartStartRadius,
        BorderStartEndRadius, BorderEndStartRadius, BorderEndEndRadius,
        OutlineColor, OutlineOffset, Fill, Stroke, TextDecorationColor, AccentColor,
    ];
    let masks_geometry = |property| masked.iter().any(|&target| includes_longhand(property, target));
    stylesheet.rules.iter().any(|rule| {
        if rule.container_condition.is_empty() && rule.nested_container_conditions.is_empty() {
            return false;
        }
        // Normal cascade omits query rules. Geometry comparison must not hide
        // a paint declaration that needs restoring, including shorthand resets.
        rule.declarations.keys().chain(rule.important_declarations.keys())
            .any(|name| name.eq_ignore_ascii_case("all") || masks_geometry(resolve(name)))
            || rule.compiled_decls.iter().chain(&rule.compiled_important)
                .any(|(property, _)| masks_geometry(*property))
            || rule.pseudo_element != PseudoElement::None
            || rule.is_slotted
            || !rule.scopes.is_empty()
            || rule.scope_selector.is_some()
            || rule.scope_limit_selector.is_some()
            || rule.selectors.iter().any(|selector| selector.has_hover)
            || super::selector::NativeSelectorState::ALL.iter()
                .any(|state| state.affects_rule(rule))
    })
}

struct ContainerConditionBranch {
    name: String,
    condition: String,
    required_axes: QueryAxes,
    /// A `scroll-state()` query selects only scroll-state containers.
    scroll_state: bool,
    /// An `anchored()` query selects only anchored containers.
    anchored: bool,
}

#[derive(Default)]
struct ContainerQueryMatches {
    // Retain each immutable style snapshot so its address cannot be reused
    // after a cascade changes an ancestor during this traversal.
    results: HashMap<(usize, [u32; 8]), ContainerQueryContext>,
    /// The cascade's root line height, for `rlh` in `style()` queries. It is
    /// published when the root is cascaded, before any query container.
    root_line_height: Option<super::stylesheet::RootLineHeight>,
    /// `@property` registrations: `style()` compares typed custom
    /// properties by computed value.
    registrations: Option<std::sync::Arc<super::PropertyRegistrations>>,
    /// The root's effective zoom: queries compare unzoomed CSS pixels
    /// (css-viewport-1 §5), so `rem` takes the root font ÷ it.
    root_zoom: Option<f32>,
    #[cfg(test)]
    evaluations: usize,
}

struct ContainerQueryContext {
    _style: std::sync::Arc<ComputedStyle>,
    conditions: HashMap<String, bool>,
}

impl ContainerQueryMatches {
    fn matches(
        &mut self,
        condition: &str,
        container: &ContainerEntry,
        ancestors: &[ContainerEntry],
        viewport_width: f32,
        viewport_height: f32,
        root_font_px: f32,
    ) -> bool {
        let root_font_px = root_font_px / self.root_zoom.filter(|zoom| *zoom > 0.0).unwrap_or(1.0);
        // A `style()` query whose value is `inherit`/`unset` or holds
        // container units reads the container's parent and its ancestors'
        // sizes, which the style-keyed cache below does not see.
        // `attr()` in a `style()` value reads the container's attributes,
        // which the style-keyed cache below does not see either.
        let reads_attrs = super::arbitrary_substitution::contains_attr_function(condition);
        if reads_attrs || super::style_query_needs_scope(condition) {
            #[cfg(test)]
            { self.evaluations += 1; }
            let _attrs = reads_attrs.then(|| super::arbitrary_substitution::enter_for_query_container(&container.attrs));
            let scope = super::StyleQueryScope {
                parent: ancestors.last().map(|entry| entry.style.clone()),
                query: font_query_sizes(ancestors.iter().rev(), container.style.text.writing_mode),
            };
            let root_line_height = self.root_line_height.as_ref().and_then(|root| root.get());
            let registrations = self.registrations.clone().filter(|registrations| !registrations.is_empty());
            return super::with_style_query_scope(Some(scope), || {
                super::with_style_query_root_line_height(root_line_height, || {
                    super::with_style_query_registrations(registrations, ||
                    super::scroll_state::with_container(container.scroll_state, || evaluate_container_with_context(
                        condition, container.width, container.height, container.container_type,
                        Some(&container.style), viewport_width, viewport_height, Some(root_font_px),
                    )))
                })
            });
        }
        let key = (
            std::sync::Arc::as_ptr(&container.style) as usize,
            [container.width.to_bits(), container.height.to_bits(),
                container.container_type as u32, viewport_width.to_bits(),
                viewport_height.to_bits(), root_font_px.to_bits(),
                container.scroll_state.map_or(u32::MAX, |snapshot| snapshot.key()),
                container.scroll_state.map_or(0, |snapshot| snapshot.state.fallback)],
        );
        let context = self.results.entry(key).or_insert_with(|| ContainerQueryContext {
            _style: container.style.clone(),
            conditions: HashMap::new(),
        });
        if let Some(matches) = context.conditions.get(condition) {
            return *matches;
        }
        #[cfg(test)]
        { self.evaluations += 1; }
        let root_line_height = self.root_line_height.as_ref().and_then(|root| root.get());
        let registrations = self.registrations.clone().filter(|registrations| !registrations.is_empty());
        let matches = super::with_style_query_root_line_height(root_line_height, || {
            super::with_style_query_registrations(registrations, ||
            super::scroll_state::with_container(container.scroll_state, || evaluate_container_with_context(
                condition, container.width, container.height, container.container_type,
                Some(&container.style), viewport_width, viewport_height, Some(root_font_px),
            )))
        });
        context.conditions.insert(condition.to_owned(), matches);
        matches
    }
}

fn selector_needs_type_position(selector: &CssSelector) -> bool {
    selector.parts.iter().any(|part| match part {
        SelectorPart::Nth { of_type, .. } => *of_type,
        SelectorPart::PseudoClass(name) => matches!(
            name.split('(').next().unwrap_or(name),
            "first-of-type"
                | "last-of-type"
                | "only-of-type"
                | "nth-of-type"
                | "nth-last-of-type"
                | "valid"
                | "invalid"
                | "in-range"
                | "out-of-range"
                | "user-valid"
                | "user-invalid"
        ),
        SelectorPart::Not(inner) => selector_needs_type_position(inner),
        SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) | SelectorPart::NthFiltered { selectors: list, .. } => {
            list.iter().any(selector_needs_type_position)
        }
        _ => false,
    })
}

fn sheet_has_container_rules(sheet: &Stylesheet) -> bool {
    sheet.rules.iter().any(|rule|
        !rule.container_condition.is_empty() || !rule.nested_container_conditions.is_empty())
}

/// The document's sheet, then every shadow tree's (css-conditional-5 §2.2:
/// a shadow tree's `@container` rules query its flat-tree ancestors, so its
/// sheet takes part in container settlement). Pages without shadow roots
/// never walk the tree.
fn container_rule_sheets<'a>(doc: &'a crate::types::Document, mut visit: impl FnMut(&'a Stylesheet) -> bool) -> bool {
    if visit(&doc.stylesheet) { return true; }
    if !doc.arena.has_shadow_roots() { return false; }
    let mut pending = vec![&doc.root];
    while let Some(node) = pending.pop() {
        if let Some(shadow) = &node.shadow_root {
            if visit(&shadow.stylesheet) { return true; }
            pending.extend(shadow.children.iter());
        }
        pending.extend(node.children.iter());
    }
    false
}

/// Whether the document or any of its shadow trees has an `@container`
/// rule: the one test every settlement gate and layout fast path reads.
pub(crate) fn doc_has_container_rules(doc: &crate::types::Document) -> bool {
    container_rule_sheets(doc, sheet_has_container_rules)
}

/// Whether any container rule can match in this document. A branch that
/// queries a size feature needs a size container, so rules made only of such
/// branches are inert while no element establishes one; style and bare-name
/// branches accept every container. Shadow trees' rules count too
/// (`container_rule_sheets`).
pub(crate) fn container_rules_can_match(doc: &crate::types::Document) -> bool {
    let mut size_only = true;
    let any_condition = container_rule_sheets(doc, |sheet| {
        for header in sheet.rules.iter().flat_map(|rule|
            std::iter::once(&rule.container_condition).chain(&rule.nested_container_conditions))
        {
            if header.is_empty() { continue; }
            if crate::css::value_parse::split_top_level_commas(header).into_iter().any(|branch|
                query_container_type(parse_container_branch_header(branch).1) == QueryAxes::default())
            {
                return true;
            }
            size_only = false;
        }
        false
    });
    any_condition || (!size_only && has_size_container(&doc.root))
}

fn has_size_container(root: &WebCore) -> bool {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.style.container_type != crate::types::ContainerType::Normal {
            return true;
        }
        if let Some(shadow) = &node.shadow_root {
            pending.extend(shadow.children.iter());
        }
        pending.extend(node.children.iter());
    }
    false
}

pub(crate) fn parse_container_branch_header(header: &str) -> (&str, &str) {
    let header = header.trim();
    if header.starts_with('(') {
        return ("", header);
    }
    let end = header
        .char_indices()
        .find(|(_, ch)| ch.is_whitespace() || *ch == '(')
        .map(|(index, _)| index)
        .unwrap_or(header.len());
    let first = &header[..end];
    if first.eq_ignore_ascii_case("style")
        || first.eq_ignore_ascii_case("scroll-state")
        || first.eq_ignore_ascii_case("anchored")
        || first.eq_ignore_ascii_case("not")
        || first.eq_ignore_ascii_case("and")
        || first.eq_ignore_ascii_case("or")
    {
        return ("", header);
    }
    let condition = header[end..].trim();
    if condition.is_empty() {
        (first, "")
    } else {
        (first, condition)
    }
}

/// The axes a container condition's size features query (outside
/// `style()`): physical `width`/`height` and the logical axes; aspect-ratio
/// and orientation read both, so they count as `block`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct QueryAxes { width: bool, height: bool, inline: bool, block: bool }

impl QueryAxes {
    /// css-conditional-5 §container-type: `size` answers every axis,
    /// `inline-size` only its own inline axis (the physical height of a
    /// vertical container), `normal` none; a condition without size
    /// features selects any container.
    pub(crate) fn supported_by(self, kind: crate::types::ContainerType, vertical: bool) -> bool {
        use crate::types::ContainerType;
        match kind {
            ContainerType::Size => true,
            ContainerType::InlineSize => !self.block && !(if vertical { self.width } else { self.height }),
            _ => self == Self::default(),
        }
    }
}

fn query_container_type(condition: &str) -> QueryAxes {
    let lower = condition.to_ascii_lowercase();
    let mut outside_style = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(start) = rest.find("style(") {
        outside_style.push_str(&rest[..start]);
        let body = &rest[start + "style(".len()..];
        let mut depth = 1usize;
        let mut end = body.len();
        for (index, ch) in body.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = index + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        rest = &body[end..];
    }
    outside_style.push_str(rest);
    let has = |feature: &str| outside_style.contains(feature);
    QueryAxes {
        width: has("width"),
        height: has("height"),
        inline: has("inline-size"),
        block: has("block-size") || has("aspect-ratio") || has("orientation"),
    }
}

fn container_condition_matches<'a>(
    branches: &'a [ContainerConditionBranch],
    containers: &[ContainerEntry],
    viewport_width: f32,
    viewport_height: f32,
    root_font_px: f32,
    query_matches: &mut ContainerQueryMatches,
) -> bool {
    #[cfg(test)]
    let count_work = CONTAINER_ROW_CONDITION_COUNTING.get();
    #[cfg(test)]
    if count_work { CONTAINER_ROW_CONDITION_WORK.with(|work| {
        let mut counts = work.get(); counts[0] += 1; work.set(counts);
    }); }
    branches.iter().any(|branch| {
        let container = containers.iter().rposition(|container| {
            #[cfg(test)]
            if count_work { CONTAINER_ROW_CONDITION_WORK.with(|work| {
                let mut counts = work.get(); counts[1] += 1; work.set(counts);
            }); }
            (branch.name.is_empty() || container.name == branch.name)
                && branch.required_axes.supported_by(container.container_type,
                    container.style.text.writing_mode != crate::types::WritingMode::HorizontalTB)
                && (!branch.scroll_state || container.scroll_state.is_some_and(|snapshot| snapshot.scroll))
                && (!branch.anchored || container.scroll_state.is_some_and(|snapshot| snapshot.anchored))
        });
        container.is_some_and(|index| {
            query_matches.matches(
                &branch.condition,
                &containers[index],
                &containers[..index],
                viewport_width,
                viewport_height,
                root_font_px,
            )
        })
    })
}

/// Shared only by subjects on one sibling row, including transparent wrappers.
/// The enclosing ancestor stack and query environment are identical throughout
/// that row; recursion gets a fresh instance and restores the stack on return.
struct ContainerRowConditions {
    results: HashMap<usize, bool>,
    enabled: bool,
}

impl ContainerRowConditions {
    const MAX_ENTRIES: usize = 256;

    fn new(enabled: bool) -> Self {
        #[cfg(test)]
        let enabled = enabled && !CONTAINER_ROW_CONDITIONS_ORIGINAL.get();
        Self { results: HashMap::new(), enabled }
    }

    fn matches(&mut self, index: usize, conditions: &[Vec<ContainerConditionBranch>],
        containers: &[ContainerEntry], vw: f32, vh: f32, root_font_px: f32,
        query_matches: &mut ContainerQueryMatches,
    ) -> bool {
        if self.enabled && let Some(result) = self.results.get(&index) { return *result; }
        let result = conditions.iter().all(|branches|
            container_condition_matches(branches, containers, vw, vh, root_font_px, query_matches));
        if self.enabled && self.results.len() < Self::MAX_ENTRIES {
            self.results.insert(index, result);
        }
        result
    }
}

/// Walk `node` and all its descendants applying any `@container` rules whose
/// condition matches the nearest container ancestor in `container_stack`.
///
/// This is called as a post-layout pass (after box sizes are known) so that
/// container dimensions are available for condition evaluation.
///
/// Returns `true` if any styles were changed (used to decide whether a
/// second layout pass is needed).
pub fn apply_container_cascade_tree(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    container_stack: &[ContainerEntry],
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
) -> bool {
    let mut applied_rules = HashMap::new();
    apply_container_cascade_tree_with_state(
        node,
        stylesheet,
        container_stack,
        ancestors,
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        &mut applied_rules,
    )
}

pub(crate) fn apply_container_cascade_tree_with_state(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    container_stack: &[ContainerEntry],
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
) -> bool {
    apply_container_cascade_tree_with_interaction(
        node,
        stylesheet,
        container_stack,
        ancestors,
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        applied_rules,
        &HashSet::new(),
        &HashSet::new(),
    )
}

pub(crate) fn apply_container_cascade_tree_with_interaction(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    container_stack: &[ContainerEntry],
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
    hover_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
) -> bool {
    PreparedContainerCascade::new(stylesheet).apply_with_interaction(
        node,
        stylesheet,
        container_stack,
        ancestors,
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        applied_rules,
        hover_chain,
        active_chain,
    )
}

/// Preparation for one layout convergence loop, not a cross-layout cache.
/// The stylesheet's rules/variables must remain unchanged for this lifetime;
/// live DOM styles, geometry and interaction state are read on every apply.
pub(crate) struct PreparedContainerCascade {
    conditions: Vec<Vec<Vec<ContainerConditionBranch>>>,
    font_flags: FontDependencyFlags,
    font_dependencies: FontDependencies,
    container_type_positions: bool,
    font_type_positions: bool,
    inherited_variables: bool,
    candidates: Vec<usize>,
    geometry_changed: bool,
    generated_content: bool,
    query_matches: ContainerQueryMatches,
    sharing: super::cascade::ShareCache,
    fresh_base_cascade: bool,
    /// Only elements inside a size container can match a query: an
    /// interleaved resolution prepares no normal matches outside them.
    container_scoped: bool,
    normal_subjects: Vec<Option<Vec<CssSelector>>>,
    candidate_cache: std::cell::RefCell<ContainerCandidateCache>,
    /// Some `@container` rule targets a pseudo-element, which queries its
    /// originating element: a size container's own pseudo-elements must be
    /// re-resolved once layout gives it a size.
    pseudo_container_rules: bool,
}

#[derive(Default)]
struct ContainerCascadeChanges {
    style: bool,
    geometry: bool,
    generated_content: bool,
}

const CONTAINER_CHANGE_GEOMETRY_SAMPLES: usize = 4;
const CONTAINER_CHANGE_STYLE_SAMPLES: usize = 1;
const CONTAINER_CHANGE_CLASS_CHARS: usize = 160;
const CONTAINER_CHANGE_DETAIL_CHARS: usize = 4096;

struct ContainerChangeSample {
    geometry: bool,
    source: &'static str,
    detail: String,
}

struct ContainerChangeDiagnostics {
    epoch: u64,
    started: std::time::Instant,
    geometry_samples: usize,
    style_samples: usize,
    samples: Vec<ContainerChangeSample>,
}

impl ContainerChangeDiagnostics {
    fn new(enabled: bool) -> Option<Self> {
        enabled.then(|| Self {
            epoch: crate::profile::epoch(),
            started: std::time::Instant::now(),
            geometry_samples: 0,
            style_samples: 0,
            samples: Vec::new(),
        })
    }

    fn wants_sample(&self, geometry: bool) -> bool {
        if geometry { self.geometry_samples < CONTAINER_CHANGE_GEOMETRY_SAMPLES }
        else { self.style_samples < CONTAINER_CHANGE_STYLE_SAMPLES }
    }

    fn push(&mut self, node: &WebCore, geometry: bool, source: &'static str,
        reason: &'static str, difference: &str) {
        if geometry { self.geometry_samples += 1; } else { self.style_samples += 1; }
        let classes: String = node.attributes.get("class").map_or("", String::as_str)
            .chars().take(CONTAINER_CHANGE_CLASS_CHARS).collect();
        let tag: String = node.tag.chars().take(CONTAINER_CHANGE_CLASS_CHARS).collect();
        let difference: String = difference.chars().take(CONTAINER_CHANGE_DETAIL_CHARS).collect();
        self.samples.push(ContainerChangeSample { geometry, source,
            detail: format!("node:{} tag:{tag} class:{classes:?} reason:{reason} {difference}", node.node_id) });
    }

    fn flush(self) {
        // Resource duration is time from pass entry to completion, not a cost
        // attributed to the changed property. No per-node timers or locks.
        let elapsed = self.started.elapsed();
        for sample in self.samples {
            crate::profile::record_resource_for(self.epoch,
                if sample.geometry { "container-geometry-change" } else { "container-style-change" },
                &sample.detail, sample.source, 0, elapsed);
        }
    }
}

fn record_container_style_change(diagnostics: &mut Option<ContainerChangeDiagnostics>,
    node: &WebCore, old: &ComputedStyle, new: &ComputedStyle, geometry: bool,
    source: &'static str, reason: &'static str) {
    let Some(diagnostics) = diagnostics.as_mut().filter(|diagnostics| diagnostics.wants_sample(geometry)) else { return; };
    #[cfg(test)]
    container_change_diagnostic_tests::record_detail_work();
    // The existing diagnostic normalizes permitted paint differences and shows
    // the first remaining field. Its clones/formatting occur only for samples.
    let difference = if geometry { crate::layout::hover_reuse_style_difference(old, new) }
        else { "geometry-reused".to_owned() };
    diagnostics.push(node, geometry, source, reason, &difference);
}

fn record_container_generated_change(diagnostics: &mut Option<ContainerChangeDiagnostics>, node: &WebCore) {
    if let Some(diagnostics) = diagnostics.as_mut().filter(|diagnostics| diagnostics.wants_sample(true)) {
        diagnostics.push(node, true, "generated-content", "pseudo-reconciliation", "geometry-cause:generated-content");
    }
}

#[cfg(test)]
mod container_change_diagnostic_tests {
    use super::*;

    thread_local! {
        static DETAIL_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn record_detail_work() { DETAIL_WORK.with(|work| work.set(work.get() + 1)); }

    fn fixture() -> (WebCore, ComputedStyle, ComputedStyle) {
        let mut node = WebCore::new("section");
        node.node_id = 42;
        node.attributes.insert("class", "query-owner panel");
        let mut old = ComputedStyle::default();
        super::super::apply_property(&mut old, "width", "20px");
        let mut new = old.clone();
        super::super::apply_property(&mut new, "width", "35px");
        (node, old, new)
    }

    #[test]
    fn container_change_diagnostics_disabled_does_not_prepare_details() {
        let (node, old, new) = fixture();
        let mut diagnostics = ContainerChangeDiagnostics::new(false);
        DETAIL_WORK.with(|work| work.set(0));
        for _ in 0..16 {
            record_container_style_change(&mut diagnostics, &node, &old, &new,
                true, "candidate", "nonfresh-restoration");
            record_container_generated_change(&mut diagnostics, &node);
        }
        assert!(diagnostics.is_none(), "disabled path constructs no timed/allocated batch");
        assert_eq!(DETAIL_WORK.with(|work| work.get()), 0);
    }

    #[test]
    fn container_change_diagnostics_reports_first_field_and_preserves_inputs() {
        let (node, old, mut new) = fixture();
        super::super::apply_property(&mut new, "background-color", "red");
        let before_old = old.clone();
        let before_new = new.clone();
        let before_node = node.style.clone();
        let mut diagnostics = ContainerChangeDiagnostics::new(true);
        record_container_style_change(&mut diagnostics, &node, &old, &new,
            true, "candidate", "nonfresh-restoration");
        let samples = &diagnostics.as_ref().unwrap().samples;
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].source, "candidate");
        assert!(samples[0].geometry);
        for expected in ["node:42", "tag:section", "query-owner panel", "nonfresh-restoration", "width:", "20.0", "35.0"] {
            assert!(samples[0].detail.contains(expected), "{expected}: {}", samples[0].detail);
        }
        assert!(!samples[0].detail.contains("background_color"), "paint normalization must not obscure width");
        assert_eq!(old, before_old);
        assert_eq!(new, before_new);
        assert!(std::sync::Arc::ptr_eq(&node.style, &before_node));
    }

    #[test]
    fn container_change_diagnostics_bounds_work_and_reserves_geometry_samples() {
        let (mut node, old, new) = fixture();
        node.attributes.insert("class", "x".repeat(CONTAINER_CHANGE_CLASS_CHARS * 2));
        let mut diagnostics = ContainerChangeDiagnostics::new(true);
        DETAIL_WORK.with(|work| work.set(0));
        for _ in 0..16 {
            record_container_style_change(&mut diagnostics, &node, &old, &new,
                false, "candidate", "query-rules-changed");
        }
        for _ in 0..16 {
            record_container_style_change(&mut diagnostics, &node, &old, &new,
                true, "inherited", "parent-style-changed");
        }
        let diagnostics = diagnostics.unwrap();
        assert_eq!(diagnostics.samples.len(), CONTAINER_CHANGE_STYLE_SAMPLES + CONTAINER_CHANGE_GEOMETRY_SAMPLES);
        assert_eq!(DETAIL_WORK.with(|work| work.get()), diagnostics.samples.len());
        assert_eq!(diagnostics.samples.iter().filter(|sample| sample.geometry).count(), CONTAINER_CHANGE_GEOMETRY_SAMPLES);
        for sample in diagnostics.samples {
            assert!(sample.detail.contains(&"x".repeat(CONTAINER_CHANGE_CLASS_CHARS)));
            assert!(!sample.detail.contains(&"x".repeat(CONTAINER_CHANGE_CLASS_CHARS + 1)));
        }
    }

    #[test]
    fn container_change_diagnostics_names_generated_geometry_separately() {
        let (node, _, _) = fixture();
        let mut diagnostics = ContainerChangeDiagnostics::new(true);
        record_container_generated_change(&mut diagnostics, &node);
        let diagnostics = diagnostics.unwrap();
        assert_eq!(diagnostics.samples[0].source, "generated-content");
        assert!(diagnostics.samples[0].detail.contains("geometry-cause:generated-content"));
    }
}

/// Layout fragments do not enter the canonical DOM ancestry. Carry real
/// ancestor keys even when that ancestor is not a selected subject; bloom
/// collisions only broaden admission.
fn add_ancestor_keys(bloom: &mut super::matching::AncestorBloom, node: &WebCore) {
    if !node.is_element() || is_matching_fragment(node) || node.tag.starts_with("::") { return; }
    if let Some(classes) = node.attributes.get("class") {
        for class in classes.split_ascii_whitespace() { bloom.add(class); }
    }
    if let Some(id) = node.attributes.get("id") { bloom.add(id); }
}

fn has_generated_content_inputs(node: &WebCore) -> bool {
    let style = &node.style;
    node.shadow_root.is_some()
        || style.before_style.is_some() || style.after_style.is_some()
        || style.marker_style.is_some() || style.is_list_item()
        || !style.counter_reset.is_empty() || !style.counter_increment.is_empty()
        || !style.counter_set.is_empty() || !style.rare().content_template.is_empty()
}

fn finish_container_candidate_pseudos(node: &mut WebCore, pending: bool) -> bool {
    if !pending { return false; }
    // The normal builder consumes staged owner strings and retains existing
    // pseudo IDs/resources. Expose only this owner's anonymous inline children.
    crate::layout::block::unwrap_anonymous_children(node);
    super::cascade::build_pseudo_element_boxes(node);
    node.layout.layout_dirty
}

/// A rule's `@container` conditions (its own and enclosing ones), each a
/// list of comma-separated branches.
/// css-conditional-5 §2.2 for a `::before`/`::after` that generates no box,
/// read by getComputedStyle (`css::pseudo_on_demand`): the `@container`
/// rules of `stylesheet` for `pseudo` whose queries hold, the originating
/// element `node` being the first container candidate and then its
/// flat-tree ancestors `flat_ancestors` (outermost first), and whose
/// selectors `selects`. Not on the cascade path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn holding_pseudo_container_rules(
    stylesheet: &Stylesheet,
    node: &WebCore,
    flat_ancestors: &[&WebCore],
    pseudo: PseudoElement,
    selects: &mut dyn FnMut(&CssRule) -> bool,
    vw: f32,
    vh: f32,
    root_font_px: f32,
) -> Vec<(u32, usize, Option<u32>)> {
    let entry = |node: &WebCore| {
        let (width, height) = query_content_size(node);
        ContainerEntry { scroll_state: super::scroll_state::snapshot(node), width, height,
            container_type: node.style.container_type, name: node.style.container_name.clone(),
            style: node.style.clone(), attrs: node.attributes.clone() }
    };
    let mut stack: Vec<ContainerEntry> = flat_ancestors.iter()
        .filter(|ancestor| !ancestor.tag.starts_with('#')).map(|ancestor| entry(ancestor)).collect();
    stack.push(entry(node));
    let mut query_matches = ContainerQueryMatches {
        root_line_height: Some(stylesheet.root_line_height.clone()),
        registrations: Some(stylesheet.registered_properties.clone()),
        root_zoom: Some(stylesheet.root_zoom.get()),
        ..Default::default()
    };
    let mut holding = Vec::new();
    for (index, rule) in stylesheet.rules.iter().enumerate() {
        if rule.pseudo_element != pseudo || rule.container_condition.is_empty()
            || !stylesheet.media_matches(&rule.media_condition, vw, vh)
        {
            continue;
        }
        let holds = rule_condition_branches(rule).iter().all(|branches|
            container_condition_matches(branches, &stack, vw, vh, root_font_px, &mut query_matches));
        if holds && selects(rule) {
            holding.push((rule.specificity, index, None));
        }
    }
    holding
}

fn rule_condition_branches(rule: &CssRule) -> Vec<Vec<ContainerConditionBranch>> {
    header_condition_branches(std::iter::once(&rule.container_condition).chain(&rule.nested_container_conditions))
}

/// [`rule_condition_branches`] from the `@container` headers themselves.
fn header_condition_branches<'a>(headers: impl Iterator<Item = &'a String>) -> Vec<Vec<ContainerConditionBranch>> {
    headers
        .filter(|header| !header.is_empty())
        .map(|header| {
            crate::css::value_parse::split_top_level_commas(header)
                .into_iter()
                .map(|branch| {
                    let (name, condition) = parse_container_branch_header(branch);
                    ContainerConditionBranch {
                        name: name.to_owned(),
                        condition: condition.to_owned(),
                        required_axes: query_container_type(condition),
                        scroll_state: condition.to_ascii_lowercase().contains("scroll-state("),
                        anchored: condition.to_ascii_lowercase().contains("anchored("),
                    }
                })
                .collect()
        })
        .collect()
}

/// `apply_container_cascade_inner` keys foreign rules in
/// `AppliedContainerStyle::rules` apart from the document sheet's indices.
const FOREIGN_SLOTTED: usize = 1 << 40;
const FOREIGN_HOST: usize = 1 << 41;
/// `::part()` rules of the active part context, by context position
/// (`shadow_parts::holding_part_rules`).
const FOREIGN_PART: usize = 1 << 42;

/// Whether `branches` hold for `node`: queried against `container_stack`,
/// its flat-tree ancestors, and for a pseudo-element rule (`pseudo`) `node`
/// itself too (css-conditional-5 §2.2).
fn foreign_conditions_hold(branches: &[Vec<ContainerConditionBranch>], pseudo: bool, node: &WebCore,
    container_stack: &mut Vec<ContainerEntry>, vw: f32, vh: f32, root_font_px: f32,
    query_matches: &mut ContainerQueryMatches) -> bool
{
    if pseudo {
        let (width, height) = query_content_size(node);
        container_stack.push(ContainerEntry { scroll_state: super::scroll_state::snapshot(node), width, height,
            container_type: node.style.container_type, name: node.style.container_name.clone(),
            style: node.style.clone(), attrs: node.attributes.clone() });
    }
    let holds = branches.iter().all(|branches|
        container_condition_matches(branches, container_stack, vw, vh, root_font_px, query_matches));
    if pseudo { container_stack.pop(); }
    holds
}

/// The `@container` rules of another tree's `sheet` (`::slotted()` ones, or
/// the rest: `:host` and its pseudo-elements) whose conditions hold for
/// `node` (css-conditional-5 §2.2): queried against `container_stack`, its
/// flat-tree ancestors, and for a pseudo-element rule `node` itself too.
/// Selectors are not checked; the applicator matches them.
fn foreign_container_rules(sheet: &Stylesheet, slotted: bool, node: &WebCore,
    container_stack: &mut Vec<ContainerEntry>, vw: f32, vh: f32, root_font_px: f32,
    query_matches: &mut ContainerQueryMatches) -> Vec<usize>
{
    let mut holding = Vec::new();
    for (index, rule) in sheet.rules.iter().enumerate() {
        // `::part()` rules are the part context's (`FOREIGN_PART`).
        if rule.container_condition.is_empty() || rule.is_slotted != slotted || rule.part_names.is_some() { continue; }
        if foreign_conditions_hold(&rule_condition_branches(rule), rule.pseudo_element != PseudoElement::None,
            node, container_stack, vw, vh, root_font_px, query_matches) { holding.push(index); }
    }
    holding
}

/// A container-query candidate (`cascade::container_cascade_candidate`, the
/// element's own tree's rules) completed with what other trees' rules add
/// in the base cascade: its own tree's scope stamp, its slot's `::slotted()`
/// rules, for a part element the active part context's `::part()` rules
/// (`parts`: the holding `@container` ones and the element state) and, for a
/// host, its shadow tree's `:host` rules, each with the `@container` rules
/// of that tree that hold (`slotted_true`, `host_true`).
#[allow(clippy::too_many_arguments)]
fn finish_candidate(node: &mut WebCore, mut candidate: std::sync::Arc<ComputedStyle>, stylesheet: &Stylesheet,
    slotted: Option<&super::details_slot::SlottedFor<'_>>, slotted_true: &[usize], host_true: &[usize],
    parts: Option<(&[usize], super::shadow_parts::ElementState<'_>)>,
    parent: Option<&ComputedStyle>, ancestors: &[AncestorInfo], child_index: usize, sibling_count: usize,
    vw: f32, vh: f32) -> std::sync::Arc<ComputedStyle>
{
    if stylesheet.tree_scope != 0 { super::tree_scope::settle(&mut candidate, stylesheet.tree_scope); }
    if slotted.is_none() && node.shadow_root.is_none() && parts.is_none() { return candidate; }
    let prior = std::mem::replace(&mut node.style, candidate);
    // The applicators mark the element for layout as the base cascade
    // needs; here the container pass compares the finished candidate and
    // records the change itself (an unrecorded dirty bit trips the
    // document's dirty-layout summary).
    let layout_dirty = node.layout.layout_dirty;
    let mut buffer = Vec::new();
    if let Some(slotted) = slotted {
        super::cascade::apply_slotted_rules_to_light(node, slotted, stylesheet, parent, ancestors, child_index,
            sibling_count, vw, vh, &mut buffer, &|index| slotted_true.contains(&index));
    }
    // A part element in the container pass's shadow tree: the base cascade
    // applied the host tree's `::part()` rules after its own (css-cascade-5
    // context order); the recomputed candidate needs them again.
    if let Some((holding, state)) = parts {
        let vars = node.style.custom_props.clone();
        super::shadow_parts::apply_part_rules(node, &vars, stylesheet, ancestors, vw, vh, state, holding);
    }
    if let Some(shadow) = node.shadow_root.take() {
        let vars = node.style.custom_props.clone();
        super::ua_sheet::apply_host_rules(node, &shadow.stylesheet, stylesheet, &vars, ancestors, child_index,
            sibling_count, vw, vh, &|index| host_true.contains(&index));
        node.shadow_root = Some(shadow);
    }
    node.layout.layout_dirty = layout_dirty;
    std::mem::replace(&mut node.style, prior)
}

impl PreparedContainerCascade {
    pub(crate) fn new(stylesheet: &Stylesheet) -> Self {
        let font_rules = FontRuleMembership::new(stylesheet.rules.len(), stylesheet.rules.iter()
            .enumerate().filter_map(|(index, rule)|
                (rule_has_container_font(rule) || rule_has_variable_font(rule)).then_some(index)));
        let candidate_cache = std::cell::RefCell::new(ContainerCandidateCache::default());
        let conditions = stylesheet.rules.iter().map(rule_condition_branches).collect();
        Self {
            conditions,
            font_flags: FontDependencyFlags::from_stylesheet(stylesheet),
            font_dependencies: FontDependencies {
                rules: font_rules,
                resolved: HashMap::new(),
                by_variables: HashMap::new(),
            },
            container_type_positions: stylesheet.rules.iter().any(|rule| {
                !rule.container_condition.is_empty()
                    && rule.selectors.iter().any(selector_needs_type_position)
            }),
            font_type_positions: stylesheet
                .rules
                .iter()
                .any(|rule| rule.selectors.iter().any(selector_needs_type_position)),
            inherited_variables: stylesheet.rules.iter().any(|rule|
                (!rule.container_condition.is_empty() || !rule.nested_container_conditions.is_empty())
                    && rule.declarations.keys().chain(rule.important_declarations.keys())
                        .any(|name| name.starts_with("--"))),
            candidates: Vec::new(),
            geometry_changed: false,
            generated_content: false,
            query_matches: ContainerQueryMatches {
                root_line_height: Some(stylesheet.root_line_height.clone()),
                registrations: Some(stylesheet.registered_properties.clone()),
                root_zoom: Some(stylesheet.root_zoom.get()),
                ..Default::default()
            },
            sharing: super::cascade::ShareCache::new(),
            fresh_base_cascade: false,
            container_scoped: false,
            pseudo_container_rules: stylesheet.rules.iter().any(|rule|
                !rule.container_condition.is_empty() && rule.pseudo_element != PseudoElement::None),
            normal_subjects: stylesheet.rules.iter().map(necessary_container_subjects).collect(),
            candidate_cache,
        }
    }

    pub(crate) fn with_view_transition_state(mut self, state: &super::view_transition::ViewTransitionSelectorState) -> Self {
        self.sharing.view_transition_state = state.clone();
        self
    }

    /// Call only on creation, immediately after the canonical full base cascade.
    /// Geometry-only and incremental entry points must retain restoration.
    pub(crate) fn mark_fresh_base_cascade(&mut self) {
        self.fresh_base_cascade = true;
    }

    fn mark_container_scoped(&mut self) {
        self.container_scoped = true;
    }

    pub(crate) fn geometry_changed(&self) -> bool {
        self.geometry_changed
    }

    pub(crate) fn has_generated_content(&self) -> bool {
        self.generated_content
    }

    pub(crate) fn prepare_normal_matches(
        &self, node: &WebCore, stylesheet: &Stylesheet, vw: f32, vh: f32,
        focused_box: u32, keyboard_focus: bool,
        hover_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
        applied_rules: &HashMap<u32, AppliedContainerStyle>,
    ) -> Option<super::cascade::MatchMap> {
        self.inherited_variables.then(|| {
            let prune = self.fresh_base_cascade;
            #[cfg(test)]
            let prune = prune && PRUNE_NORMAL_SUBJECTS.with(|flag| flag.get());
            let focus = build_hover_chain(node, focused_box);
            let mut subjects = HashSet::new();
            let mut candidates = Vec::new();
            let scoped = prune && self.container_scoped;
            let mut pending = vec![(node, false, super::matching::AncestorBloom::new(), !scoped)];
            while let Some((node, inherited_scope, mut ancestor_bloom, in_container)) = pending.pop() {
                // Text inherits from its owner; generated pseudos consume their
                // owner's computed pseudo style. Neither is a selector subject.
                if !node.is_element() || is_matching_fragment(node) {
                    pending.extend(node.children.iter().map(|child|
                        (child, inherited_scope, ancestor_bloom.clone(), in_container)));
                    continue;
                }
                let children_in_container = in_container
                    || (node.style.container_type != ContainerType::Normal && node.node_id != 0);
                if !in_container {
                    add_ancestor_keys(&mut ancestor_bloom, node);
                    pending.extend(node.children.iter().map(|child|
                        (child, false, ancestor_bloom.clone(), children_in_container)));
                    continue;
                }
                self.candidate_cache.borrow_mut().fill(node, stylesheet, &mut candidates);
                let mut query_target = false;
                let mut variable_owner = false;
                let mut font_target = false;
                for &index in &candidates {
                    let rule = &stylesheet.rules[index];
                    font_target |= prune && self.font_dependencies.rules.contains(&index);
                    if !rule.container_condition.is_empty() {
                        if prune && rule.scopes.is_empty() && !rule.is_slotted
                            && !rule.selectors.is_empty()
                            && !rule.selectors.iter().any(|selector| !selector.valid
                                || ancestor_bloom.contains_filter(&selector.required_ancestors)) {
                            continue;
                        }
                        if prune && self.normal_subjects[index].as_ref().is_some_and(|subjects|
                            !subjects.iter().any(|subject| subject.matches_box(node))) {
                            continue;
                        }
                        query_target = true;
                        variable_owner |= rule.has_custom_properties;
                    }
                }
                // Include inactive queries too: they may have left values to
                // restore. A variable owner can change every descendant's
                // inherited scope, but unrelated branches need no match map.
                let inherited_scope = inherited_scope || variable_owner
                    || applied_rules.contains_key(&node.node_id);
                if node.node_id != 0 && (query_target || inherited_scope || font_target
                    || (prune && inline_has_query_font(node))) {
                    subjects.insert(node.node_id);
                }
                if prune { add_ancestor_keys(&mut ancestor_bloom, node); }
                pending.extend(node.children.iter().map(|child|
                    (child, inherited_scope, ancestor_bloom.clone(), children_in_container)));
            }
            super::cascade_incremental::match_normalized_tree_with_view_transition(
                node, stylesheet, vw, vh, focused_box, keyboard_focus,
                hover_chain, &focus, active_chain, 0, "", Some(&subjects), true,
                &self.sharing.view_transition_state,
            )
        })
    }

    pub(crate) fn apply_with_interaction(
        &mut self,
        node: &mut WebCore,
        stylesheet: &Stylesheet,
        container_stack: &[ContainerEntry],
        ancestors: &[AncestorInfo],
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
        root_font_px: f32,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
        hover_chain: &HashSet<u32>,
        active_chain: &HashSet<u32>,
    ) -> bool {
        let normal_matches = self.prepare_normal_matches(node, stylesheet, vw, vh,
            focused_box, keyboard_focus, hover_chain, active_chain, applied_rules);
        self.apply_with_normal_matches(node, stylesheet, container_stack, ancestors,
            child_index, sibling_count, type_child_index, type_sibling_count,
            root_font_px, vw, vh, focused_box, keyboard_focus, applied_rules,
            hover_chain, active_chain, normal_matches.as_ref())
    }

    // Only share normal matches inside a synchronous convergence loop: logical
    // DOM, stylesheet, viewport and native selector state must remain unchanged.
    pub(crate) fn apply_with_normal_matches(
        &mut self,
        node: &mut WebCore,
        stylesheet: &Stylesheet,
        container_stack: &[ContainerEntry],
        ancestors: &[AncestorInfo],
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
        root_font_px: f32,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
        hover_chain: &HashSet<u32>,
        active_chain: &HashSet<u32>,
        normal_matches: Option<&super::cascade::MatchMap>,
    ) -> bool {
        let mut change_diagnostics = ContainerChangeDiagnostics::new(crate::profile::is_enabled());
        let font_units = has_live_container_font_units(node, self.font_flags);
        let needs_type_position =
            self.container_type_positions || ((font_units || self.inherited_variables) && self.font_type_positions);
        let mut cs = container_stack.to_vec();
        let mut anc = ancestors.to_vec();
        // `:focus-within` reads the flat-tree focus chain, as in the cascade.
        let focus_chain = build_hover_chain(node, focused_box);
        #[cfg(test)]
        discarded_work_tests::record(4);
        let changes = apply_container_cascade_inner(
            node,
            stylesheet,
            &mut cs,
            &mut anc,
            child_index,
            sibling_count,
            &Default::default(),
            None,
            type_child_index,
            type_sibling_count,
            root_font_px,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            applied_rules,
            &self.conditions,
            &mut self.query_matches,
            &mut ContainerRowConditions::new(false),
            &mut self.candidates,
            &self.candidate_cache,
            needs_type_position,
            hover_chain,
            &focus_chain,
            active_chain,
            font_units.then_some(&mut self.font_dependencies),
            false,
            false,
            normal_matches,
            &mut self.sharing,
            self.fresh_base_cascade,
            &mut change_diagnostics,
            None,
            None,
        );
        if let Some(diagnostics) = change_diagnostics { diagnostics.flush(); }
        self.geometry_changed = changes.geometry;
        self.generated_content = changes.generated_content;
        changes.style
    }
}

/// The cascade context of a size container whose descendants wait for its
/// layout size, keyed by node id.
#[derive(Default)]
pub(crate) struct PendingContainers {
    entries: HashMap<u32, PendingContainer>,
    /// A shadow tree with `@container` rules holds a size container. Its
    /// sheet's pass is not deferred per container, so it saw no layout size
    /// yet: the resolution ends unsettled and the settlement loop answers it.
    shadow_size_containers: bool,
    /// The shadow sheets of deferred slotted containers' slots, each copied
    /// once per resolution (layout mutates the tree that holds them).
    slot_sheets: Vec<(*const Stylesheet, std::rc::Rc<Stylesheet>)>,
}

/// The slot a deferred slotted container takes `::slotted()` rules from
/// (`details_slot::SlottedFor`, owned): layout re-resolves the container
/// (its projected copy) without its host.
#[derive(Clone)]
struct PendingSlot {
    sheet: std::rc::Rc<Stylesheet>,
    slot: WebCore,
    slot_ancestors: Vec<AncestorInfo>,
    /// The sheet has `::slotted()::pseudo` rules in `@container`, which
    /// query the container itself.
    pseudo_container_rules: bool,
}

impl PendingSlot {
    fn slotted_for(&self) -> super::details_slot::SlottedFor<'_> {
        super::details_slot::SlottedFor { sheet: &self.sheet, slot: &self.slot, slot_ancestors: &self.slot_ancestors }
    }
}

struct PendingContainer {
    container_stack: Vec<ContainerEntry>,
    ancestors: Vec<AncestorInfo>,
    positions: [usize; 4],
    siblings: std::sync::Arc<Vec<super::SiblingInfo>>,
    font_changed: bool,
    style_changed_for_children: bool,
    resolved: Option<(f32, f32)>,
    /// The container's last layout gave it a size other than `resolved`.
    mismatched: bool,
    /// A slotted container's slot.
    slot: Option<PendingSlot>,
}

impl PendingContainers {
    fn defer(&mut self, node: &WebCore, container_stack: &[ContainerEntry], ancestors: &[AncestorInfo],
        positions: [usize; 4], siblings: &std::sync::Arc<Vec<super::SiblingInfo>>,
        font_changed: bool, style_changed_for_children: bool,
        slotted: Option<&super::details_slot::SlottedFor<'_>>) {
        let slot = slotted.map(|slotted| {
            let key = slotted.sheet as *const Stylesheet;
            let sheet = match self.slot_sheets.iter().find(|(sheet, _)| *sheet == key) {
                Some((_, sheet)) => sheet.clone(),
                None => {
                    let sheet = std::rc::Rc::new(slotted.sheet.clone());
                    self.slot_sheets.push((key, sheet.clone()));
                    sheet
                }
            };
            let mut slot = WebCore::new(&slotted.slot.tag);
            slot.node_id = slotted.slot.node_id;
            slot.attributes = slotted.slot.attributes.clone();
            slot.namespaces = slotted.slot.namespaces.clone();
            slot.style = slotted.slot.style.clone();
            let pseudo_container_rules = sheet.rules.iter().any(|rule| rule.is_slotted
                && !rule.container_condition.is_empty() && rule.pseudo_element != PseudoElement::None);
            PendingSlot { sheet, slot, slot_ancestors: slotted.slot_ancestors.to_vec(), pseudo_container_rules }
        });
        self.entries.insert(node.node_id, PendingContainer {
            container_stack: container_stack.to_vec(),
            ancestors: ancestors.to_vec(),
            positions,
            siblings: siblings.clone(),
            font_changed,
            style_changed_for_children,
            resolved: None,
            mismatched: false,
            slot,
        });
    }
}

/// Container queries answered during layout. A size container's content box
/// does not depend on its descendants, so layout resolves the descendants'
/// queries when it reaches the container, before laying them out. One root
/// walk before layout styles everything outside size containers.
pub(crate) struct InterleavedContainerResolution {
    cascade: PreparedContainerCascade,
    pending: PendingContainers,
    applied_rules: HashMap<u32, AppliedContainerStyle>,
    hover_chain: HashSet<u32>,
    /// The focused element and its flat-tree ancestors (`:focus-within`).
    focus_chain: HashSet<u32>,
    active_chain: HashSet<u32>,
    normal_matches: Option<super::cascade::MatchMap>,
    stylesheet: *const Stylesheet,
    root_font_px: f32,
    viewport: (f32, f32),
    focus: (u32, bool),
    generated_content: bool,
    samples: Option<AnimationSamples>,
    /// Containers resolved during layout and the time spent, when profiling.
    resolved: (usize, std::time::Duration),
    /// The styles of the elements under a slot's projected copy that layout
    /// resolved (a slotted size container is laid out as its copy), by node
    /// id, for their light-tree originals (`sync_projected_originals`).
    projected: HashMap<u32, std::sync::Arc<ComputedStyle>>,
    /// The content sizes layout gave those projected containers.
    projected_sizes: HashMap<u32, (f32, f32)>,
}

/// Animation samples held over the styles queries resolve against. Layout
/// sees the samples; queries see the base styles kept in `base`.
struct AnimationSamples {
    overrides: HashMap<u32, Vec<(String, String)>>,
    base: HashMap<u32, std::sync::Arc<ComputedStyle>>,
}

impl AnimationSamples {
    fn restore_below(&self, node: &mut WebCore) {
        for child in &mut node.children {
            if let Some(style) = self.base.get(&child.node_id) { child.style = style.clone(); }
            self.restore_below(child);
        }
    }

    fn apply_below(&mut self, node: &mut WebCore) {
        for child in &mut node.children {
            self.base.extend(super::inherit::apply_animation_overrides_scoped(child, &self.overrides));
        }
    }
}

/// What an interleaved resolution leaves for the settlement loop.
pub(crate) enum InterleavedContainerOutcome {
    /// Every laid-out container was resolved at its final size.
    Settled { generated_content: bool },
    /// A container's size differed from the one its queries saw, or a
    /// laid-out container was never resolved. Applied styles stay in the tree.
    Unsettled { generated_content: bool },
}

/// Whether a shadow tree holds another shadow host (outside projected copies).
fn has_nested_host(nodes: &[WebCore]) -> bool {
    nodes.iter().any(|node| !crate::types::slots::is_projected_slot_subtree(node)
        && (node.shadow_root.is_some() || has_nested_host(&node.children)))
}

impl InterleavedContainerResolution {
    /// The stylesheet must outlive the resolution; layout holds both.
    pub(crate) fn begin(root: &mut WebCore, stylesheet: &Stylesheet, root_font_px: f32,
        viewport: (f32, f32), focused_box: u32, keyboard_focus: bool,
        hovered_box: u32, active_box: u32, view_transition_state: &super::view_transition::ViewTransitionSelectorState) -> Self {
        let mut cascade = PreparedContainerCascade::new(stylesheet)
            .with_view_transition_state(view_transition_state);
        cascade.mark_fresh_base_cascade();
        cascade.mark_container_scoped();
        let hover_chain = build_hover_chain(root, hovered_box);
        let active_chain = build_hover_chain(root, active_box);
        let focus_chain = build_hover_chain(root, focused_box);
        let applied_rules = HashMap::new();
        let normal_matches = cascade.prepare_normal_matches(root, stylesheet, viewport.0, viewport.1,
            focused_box, keyboard_focus, &hover_chain, &active_chain, &applied_rules);
        let mut resolution = Self {
            cascade, pending: PendingContainers::default(), applied_rules, hover_chain, focus_chain, active_chain,
            normal_matches, stylesheet, root_font_px, viewport, focus: (focused_box, keyboard_focus),
            generated_content: false, samples: None, resolved: Default::default(), projected: HashMap::new(),
            projected_sizes: HashMap::new(),
        };
        let changes = resolution.walk(root, None);
        resolution.generated_content |= changes.generated_content;
        resolution
    }

    /// Applies animation samples over the root walk's styles and keeps them
    /// applied through every container resolved during layout.
    pub(crate) fn hold_animation_samples(&mut self, root: &mut WebCore,
        overrides: &HashMap<u32, Vec<(String, String)>>) {
        if overrides.is_empty() { return; }
        let base = super::inherit::apply_animation_overrides_scoped(root, overrides).into_iter().collect();
        self.samples = Some(AnimationSamples { overrides: overrides.clone(), base });
    }

    /// The base styles of every sampled element, for the caller to restore.
    pub(crate) fn take_animation_restore(&mut self) -> AnimationStyleRestore {
        self.samples.take().map_or_else(Vec::new, |samples| samples.base.into_iter().collect())
    }

    fn walk(&mut self, node: &mut WebCore, size: Option<(f32, f32)>) -> ContainerCascadeChanges {
        // SAFETY: `begin`'s caller keeps the stylesheet alive and unchanged
        // for the resolution's lifetime.
        let stylesheet = unsafe { &*self.stylesheet };
        let needs_type_position = self.cascade.container_type_positions
            || (self.cascade.inherited_variables && self.cascade.font_type_positions);
        let (vw, vh) = self.viewport;
        let mut change_diagnostics = None;
        let changes = match size {
            None => apply_container_cascade_inner(
                node, stylesheet, &mut Vec::new(), &mut Vec::new(), 0, 1, &Default::default(), None,
                0, 1, self.root_font_px, vw, vh, self.focus.0, self.focus.1, &mut self.applied_rules,
                &self.cascade.conditions, &mut self.cascade.query_matches,
                &mut ContainerRowConditions::new(false), &mut self.cascade.candidates,
                &self.cascade.candidate_cache, needs_type_position, &self.hover_chain,
                &self.focus_chain, &self.active_chain, None, false, false, self.normal_matches.as_ref(),
                &mut self.cascade.sharing, true, &mut change_diagnostics, Some(&mut self.pending), None,
            ),
            Some(size) => {
                let Some(context) = self.pending.entries.get_mut(&node.node_id) else {
                    return ContainerCascadeChanges::default();
                };
                if context.resolved == Some(size) { return ContainerCascadeChanges::default(); }
                context.resolved = Some(size);
                let mut container_stack = context.container_stack.clone();
                let mut ancestors = context.ancestors.clone();
                let (positions, siblings) = (context.positions, context.siblings.clone());
                let (font_changed, style_changed) = (context.font_changed, context.style_changed_for_children);
                // A slotted container keeps its slot's `::slotted()` rules
                // when it is recomputed here.
                let slot = context.slot.clone();
                let mut own = ContainerCascadeChanges::default();
                // A slot's projected copy (a slotted container) always: the
                // root walk measured its light original, which layout never
                // lays out.
                if (self.cascade.pseudo_container_rules || slot.as_ref().is_some_and(|slot| slot.pseudo_container_rules))
                    && ((node.layout.content_rect.w, node.layout.content_rect.h) != size
                        || crate::types::slots::is_projected_slot_subtree(node))
                {
                    // Re-resolve the container's own pseudo-element rules at
                    // its laid-out size (WPT `pseudo-elements-002`). The walk
                    // defers the container again; its descendants follow below.
                    let saved = node.layout.content_rect;
                    (node.layout.content_rect.w, node.layout.content_rect.h) = size;
                    own = apply_container_cascade_inner(
                        node, stylesheet, &mut container_stack.clone(), &mut ancestors.clone(),
                        positions[0], positions[1], &siblings, None, positions[2], positions[3],
                        self.root_font_px, vw, vh, self.focus.0, self.focus.1, &mut self.applied_rules,
                        &self.cascade.conditions, &mut self.cascade.query_matches,
                        &mut ContainerRowConditions::new(false), &mut self.cascade.candidates,
                        &self.cascade.candidate_cache, needs_type_position, &self.hover_chain,
                        &self.focus_chain, &self.active_chain, None, false, false, self.normal_matches.as_ref(),
                        &mut self.cascade.sharing, true, &mut change_diagnostics, Some(&mut self.pending),
                        slot.as_ref().map(PendingSlot::slotted_for).as_ref(),
                    );
                    node.layout.content_rect = saved;
                    if let Some(context) = self.pending.entries.get_mut(&node.node_id) {
                        context.resolved = Some(size);
                    }
                }
                // Layout hands over the raw content box; queries measure it
                // without the always-present scrollbars.
                let query_size = query_entry_size(node, size);
                let mut children = container_cascade_children(
                    node, stylesheet, &mut container_stack, &mut ancestors, positions, &siblings, query_size,
                    self.root_font_px, vw, vh, self.focus.0, self.focus.1, &mut self.applied_rules,
                    &self.cascade.conditions, &mut self.cascade.query_matches,
                    &mut self.cascade.candidates, &self.cascade.candidate_cache, needs_type_position,
                    &self.hover_chain, &self.focus_chain, &self.active_chain, None, font_changed, style_changed,
                    self.normal_matches.as_ref(), &mut self.cascade.sharing, true,
                    &mut change_diagnostics, Some(&mut self.pending),
                );
                children.style |= own.style;
                children.geometry |= own.geometry;
                children.generated_content |= own.generated_content;
                children
            }
        };
        self.cascade.geometry_changed |= changes.geometry;
        changes
    }

    /// Resolves a size container's descendants at the content size layout
    /// is about to give it. Unknown and already-resolved sizes do nothing.
    pub(crate) fn resolve(&mut self, node: &mut WebCore, size: (f32, f32)) {
        if !self.pending.entries.get(&node.node_id).is_some_and(|context| context.resolved != Some(size)) {
            return;
        }
        let started = crate::profile::is_enabled().then(std::time::Instant::now);
        if let Some(samples) = &self.samples { samples.restore_below(node); }
        let changes = self.walk(node, Some(size));
        self.generated_content |= changes.generated_content;
        // A shadow host lays out its shadow tree, whose slots hold copies of
        // the light children this walk just restyled: project them again
        // before layout reaches them (css-scoping-1 §3.1; WPT
        // container-name-tree-scoped t1/t4). Only when no light child is a
        // slot and the shadow tree has no nested host: re-projection levels
        // need the enclosing trees' sheets, which only `resolve_all_slots`
        // has (those keep the copies of the slot pass, refreshed at the next
        // layout).
        if changes.style && !crate::types::slots::is_projected_slot_subtree(node)
            && node.shadow_root.as_deref().is_some_and(|shadow| !has_nested_host(&shadow.children))
            && !node.children.iter().any(|child| child.tag == "slot")
        {
            node.resolve_slots_in(self.viewport.0, self.viewport.1, &[]);
        }
        if crate::types::slots::is_projected_slot_subtree(node) {
            fn record(node: &WebCore, out: &mut HashMap<u32, std::sync::Arc<ComputedStyle>>) {
                if node.is_element() && node.node_id != 0 { out.insert(node.node_id, node.style.clone()); }
                for child in &node.children { record(child, out); }
            }
            record(node, &mut self.projected);
            self.projected_sizes.insert(node.node_id, size);
        }
        if let Some(samples) = &mut self.samples { samples.apply_below(node); }
        if let Some(started) = started {
            self.resolved.0 += 1;
            self.resolved.1 += started.elapsed();
        }
    }

    /// Records whether layout gave a resolved container the size its
    /// descendants' queries saw. Only the container's last layout counts.
    pub(crate) fn confirm(&mut self, node: &WebCore) {
        let Some(context) = self.pending.entries.get_mut(&node.node_id) else { return; };
        let Some((width, height)) = context.resolved else { return; };
        let content = node.layout.content_rect;
        let vertical = node.style.text.writing_mode != crate::types::WritingMode::HorizontalTB;
        let size = node.style.container_type == crate::types::ContainerType::Size;
        context.mismatched = ((size || !vertical) && content.w != width)
            || ((size || vertical) && content.h != height);
    }

    /// Whether a container was not laid out in this pass, such as one that
    /// a viewport-first pass left waiting.
    pub(crate) fn has_waiting_containers(&self) -> bool {
        self.pending.entries.values().any(|context| context.resolved.is_none())
    }

    /// Starts another layout pass over the same styles, as viewport-first
    /// passes do for the boxes the previous pass deferred.
    pub(crate) fn continue_pass(&mut self) {
        self.generated_content = false;
        self.resolved = Default::default();
    }

    /// A slotted size container is laid out as its projected copy, so layout
    /// resolved the copy's subtree: its light-tree originals, the elements'
    /// computed styles (css-scoping-1 §3.1: one element, laid out in the flat
    /// tree), take the same styles (WPT `container-name-tree-scoped` t2).
    /// The container's light original also takes the copy's content size,
    /// which every later container pass measures (`query_content_size`),
    /// the settlement loop's included. Projected subtrees are not walked;
    /// without such a container this is a no-op.
    pub(crate) fn sync_projected_originals(&mut self, root: &mut WebCore) {
        if self.projected.is_empty() { return; }
        fn sync(node: &mut WebCore, styles: &HashMap<u32, std::sync::Arc<ComputedStyle>>,
            sizes: &HashMap<u32, (f32, f32)>) {
            if crate::types::slots::is_projected_slot_subtree(node) { return; }
            if let Some(&(width, height)) = sizes.get(&node.node_id) {
                (node.layout.content_rect.w, node.layout.content_rect.h) = (width, height);
            }
            if node.is_element() && let Some(style) = styles.get(&node.node_id)
                && !std::sync::Arc::ptr_eq(style, &node.style) && style.as_ref() != node.style.as_ref() {
                node.style = style.clone();
                node.layout.paint_dirty = true;
            }
            if let Some(shadow) = node.shadow_root.as_deref_mut() {
                for child in &mut shadow.children { sync(child, styles, sizes); }
            }
            for child in &mut node.children { sync(child, styles, sizes); }
        }
        let styles = std::mem::take(&mut self.projected);
        let sizes = std::mem::take(&mut self.projected_sizes);
        sync(root, &styles, &sizes);
    }

    pub(crate) fn finish(&self, root: &WebCore, deferred: &HashSet<usize>) -> InterleavedContainerOutcome {
        if crate::profile::is_enabled() {
            crate::profile::record_resource_for(crate::profile::epoch(), "container-interleaved-resolves",
                &format!("containers:{}", self.resolved.0), "settlement", 0, self.resolved.1);
        }
        // A viewport-first placeholder's subtree was not laid out in this
        // pass; its containers wait for the pass that lays it out.
        fn laid_out_unresolved(node: &WebCore, pending: &PendingContainers, deferred: &HashSet<usize>) -> Option<u32> {
            if node.style.box_.display == crate::types::Display::None
                || deferred.contains(&(node as *const WebCore as usize)) { return None; }
            if pending.entries.get(&node.node_id).is_some_and(|context| context.resolved.is_none()) {
                return Some(node.node_id);
            }
            node.children.iter().find_map(|child| laid_out_unresolved(child, pending, deferred))
        }
        if self.pending.shadow_size_containers {
            return InterleavedContainerOutcome::Unsettled { generated_content: self.generated_content };
        }
        let mismatched = self.pending.entries.iter().find(|(_, context)| context.mismatched).map(|(id, _)| *id);
        // Resolved subtrees with counters or `content` are replayed by the
        // caller; only a replay that changes text needs another layout.
        let reason = if let Some(id) = mismatched { Some(format!("size-changed node:{id}")) }
            else if let Some(id) = laid_out_unresolved(root, &self.pending, deferred) { Some(format!("never-resolved node:{id}")) }
            else { None };
        if let Some(reason) = reason {
            if crate::profile::is_enabled() {
                crate::profile::record_resource_for(crate::profile::epoch(), "container-interleaved-unsettled",
                    &reason, "settlement", 0, std::time::Duration::ZERO);
            }
            return InterleavedContainerOutcome::Unsettled { generated_content: self.generated_content };
        }
        InterleavedContainerOutcome::Settled { generated_content: self.generated_content }
    }
}

fn container_child_type_tag(tag: &str) -> std::borrow::Cow<'_, str> {
    #[cfg(test)]
    if discarded_work_tests::reference_enabled() {
        let tag = tag.to_ascii_lowercase();
        if !tag.is_empty() { discarded_work_tests::record(2); }
        return std::borrow::Cow::Owned(tag);
    }
    let tag = super::cascade_parallel::sibling_type_tag(tag);
    #[cfg(test)]
    if matches!(&tag, std::borrow::Cow::Owned(value) if !value.is_empty()) {
        discarded_work_tests::record(2);
    }
    tag
}

fn is_matching_fragment(node: &crate::types::WebCore) -> bool {
    matches!(node.tag.as_str(), "anonymous-block" | "anonymous-table" | "anonymous-table-row" | "anonymous-table-cell")
}

fn collect_matching_children(node: &crate::types::WebCore, row: &mut Vec<super::SiblingInfo>) {
    for child in &node.children {
        if is_matching_fragment(child) {
            collect_matching_children(child, row);
        } else if child.is_element() {
            row.push(super::SiblingInfo::from_node(child));
        }
    }
}

fn apply_container_cascade_inner<'a>(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    container_stack: &mut Vec<ContainerEntry>,
    ancestors: &mut Vec<AncestorInfo>,
    child_index: usize,
    sibling_count: usize,
    siblings: &std::sync::Arc<Vec<super::SiblingInfo>>,
    sibling_index: Option<&ContainerSiblingIndex<'_>>,
    type_child_index: usize,
    type_sibling_count: usize,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
    conditions: &'a [Vec<Vec<ContainerConditionBranch>>],
    query_matches: &mut ContainerQueryMatches,
    row_conditions: &mut ContainerRowConditions,
    candidates: &mut Vec<usize>,
    candidate_cache: &std::cell::RefCell<ContainerCandidateCache>,
    needs_type_position: bool,
    hover_chain: &HashSet<u32>,
    focus_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    mut font_dependencies: Option<&mut FontDependencies>,
    parent_font_changed: bool,
    parent_style_changed: bool,
    normal_matches: Option<&super::cascade::MatchMap>,
    sharing: &mut super::cascade::ShareCache,
    fresh_base_cascade: bool,
    change_diagnostics: &mut Option<ContainerChangeDiagnostics>,
    mut pending: Option<&mut PendingContainers>,
    // A host's light child: the slot it is assigned to, whose `::slotted()`
    // rules complete its recomputed style (`finish_candidate`).
    slotted: Option<&super::details_slot::SlottedFor<'_>>,
) -> ContainerCascadeChanges {
    use crate::types::ContainerType;
    #[cfg(test)]
    discarded_work_tests::record(3);

    // Layout wrappers are not DOM ancestors or siblings. Keep their geometry,
    // but match their descendants against the enclosing DOM parent's row.
    if is_matching_fragment(node) {
        let mut changes = ContainerCascadeChanges::default();
        for child in &mut node.children {
            let position = container_sibling_position(siblings, sibling_index, child.node_id, child_index);
            let (type_position, type_total) = container_sibling_type_positions_in_namespace(
                siblings, sibling_index, &child.namespaces, &child.tag, position);
            let current = apply_container_cascade_inner(
                child, stylesheet, container_stack, ancestors, position, sibling_count,
                siblings, sibling_index, type_position, type_total, root_font_px, vw, vh,
                focused_box, keyboard_focus, applied_rules, conditions, query_matches, row_conditions, candidates, candidate_cache,
                needs_type_position, hover_chain, focus_chain, active_chain,
                font_dependencies.as_deref_mut(), parent_font_changed, parent_style_changed,
                normal_matches,
                sharing,
                fresh_base_cascade,
                change_diagnostics,
                pending.as_deref_mut(),
                None,
            );
            changes.style |= current.style;
            changes.geometry |= current.geometry;
            changes.generated_content |= current.generated_content;
        }
        node.layout.layout_dirty |= changes.geometry;
        node.layout.paint_dirty |= changes.style;
        return changes;
    }

    let mut changed = false;
    let mut geometry_changed = false;
    // Collect both old and new inputs during the existing walk: a lost query
    // or a changed earlier counter can affect otherwise clean later siblings.
    let mut generated_content = has_generated_content_inputs(node);
    let mut candidate_pseudos_pending = false;
    let prior_style = node.style.clone();
    let prior_font = node.style.font.font_size.clone();
    let prior_line_height = node.style.font.line_height.clone();
    let mut matched_container_rules = Vec::new();

    if parent_style_changed {
        if let Some(parent) = container_stack.last().map(|entry| entry.style.as_ref()) {
            let pseudo = match node.tag.as_str() {
                "::before" => parent.before_style.as_deref(),
                "::after" => parent.after_style.as_deref(),
                _ => None,
            };
            if let Some(pseudo) = pseudo {
                node.style = std::sync::Arc::new(pseudo.clone());
            } else if !node.is_element() {
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.inherit_from(parent);
                style.custom_props = parent.custom_props.clone();
            }
            if node.style.as_ref() != prior_style.as_ref() {
                let geometry = !node.style.reuses_geometry_from(&prior_style);
                record_container_style_change(change_diagnostics, node, &prior_style, &node.style,
                    geometry, "inherited", "parent-style-changed");
                geometry_changed |= geometry;
                changed = true;
            }
        }
    }

    // Only DOM elements are selector/restoration subjects. Raw text and
    // generated pseudo boxes retain the inheritance/owner paths above/below.
    if node.is_element() && !container_stack.is_empty() {
        let match_ctx = MatchContext {
            focused_box,
            keyboard_focus,
            type_child_index,
            type_sibling_count,
            html_box: Some(node),
            namespaces: Some(&node.namespaces),
            ancestor_nodes: &[],
            hover_chain,
            focus_within_chain: focus_chain,
            active_chain,
            element_id: node.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: 0,
            document_url: "",
            prev_siblings: siblings.get(..child_index).unwrap_or(&[]),
            siblings,
            next_siblings: siblings.get(child_index + 1..).unwrap_or(&[]),
            next_sibling_nodes: &[],
        };
        let mut cont_matched: Vec<(usize, u32)> = Vec::new();
        candidate_cache.borrow_mut().fill_sorted(node, stylesheet, candidates, font_dependencies.is_some());
        let media = candidate_cache.borrow_mut().media_table(stylesheet, vw, vh);
        let mut potential_container_subject = false;
        for &rule_index in candidates.iter() {
            let rule = &stylesheet.rules[rule_index];
            if rule.container_condition.is_empty() {
                continue;
            }
            // A new convergence loop has no record of prior active queries.
            // Even when every query is now false, restore potential subjects
            // through the base cascade instead of retaining prior query values.
            potential_container_subject = true;
            if !media[rule_index] {
                continue;
            }
            let rule_matches = if rule.pseudo_element == PseudoElement::None {
                row_conditions.matches(rule_index, &conditions[rule_index],
                    container_stack, vw, vh, root_font_px, query_matches)
            } else {
                // A pseudo-element's query containers include its originating
                // element (css-conditional-5 §2.2, WPT pseudo-elements-002),
                // so the row cache, shared by siblings, does not apply.
                let (width, height) = query_content_size(node);
                container_stack.push(ContainerEntry { scroll_state: super::scroll_state::snapshot(node),
                    width,
                    height,
                    container_type: node.style.container_type,
                    name: node.style.container_name.clone(),
                    style: node.style.clone(), attrs: node.attributes.clone(),
                });
                let matches = conditions[rule_index].iter().all(|branches| container_condition_matches(
                    branches, container_stack, vw, vh, root_font_px, query_matches));
                container_stack.pop();
                matches
            };
            if !rule_matches {
                continue;
            }
            for sel in &rule.selectors {
                if super::matching::matches_selector_with_view_transition(
                    &sel.parts, &node.tag, &node.attributes, child_index, sibling_count, ancestors,
                    &match_ctx, super::matching::SelectorTreeView::Raw,
                    &sharing.view_transition_state,
                ) {
                    cont_matched.push((rule_index, rule.specificity));
                    break;
                }
            }
        }
        cont_matched.sort_by_key(|(_, specificity)| *specificity);
        // Other trees' `@container` rules for this element: its slot's
        // `::slotted()` ones and, for a host, its shadow tree's `:host` ones
        // (css-conditional-5 §2.2). Recorded with the document's so a change
        // recomputes the element (`finish_candidate`).
        let slotted_true = slotted.filter(|slotted| sheet_has_container_rules(slotted.sheet))
            .map(|slotted| foreign_container_rules(slotted.sheet, true, node, container_stack, vw, vh,
                root_font_px, query_matches)).unwrap_or_default();
        let host_true = match node.shadow_root.as_deref() {
            Some(shadow) if sheet_has_container_rules(&shadow.stylesheet) => {
                potential_container_subject = true;
                foreign_container_rules(&shadow.stylesheet, false, node, container_stack, vw, vh,
                    root_font_px, query_matches)
            }
            _ => Vec::new(),
        };
        potential_container_subject |= slotted.is_some_and(|slotted| sheet_has_container_rules(slotted.sheet));
        // A part element: the host tree's `::part()` rules in `@container`,
        // queried against the part's flat-tree ancestors (css-conditional-5
        // §2.2; WPT `container-for-shadow-dom` t5, t8, t9, t11, t12). Only
        // the container pass's shadow walk enters a part context with them.
        let part_selector_state = node.attributes.contains_key("part")
            .then(|| sharing.view_transition_state.clone());
        let part_state = part_selector_state.as_ref().map(|view_transition_state|
            super::shadow_parts::ElementState {
                focused_box, keyboard_focus, hover_chain, focus_within_chain: focus_chain, active_chain,
                target_id: 0, document_url: "", view_transition_state });
        let part_true = match part_state {
            Some(state) if super::shadow_parts::context_has_container_rules() => {
                potential_container_subject = true;
                super::shadow_parts::holding_part_rules(node, ancestors, state, &mut |headers, pseudo|
                    foreign_conditions_hold(&header_condition_branches(headers.iter()), pseudo, node,
                        container_stack, vw, vh, root_font_px, query_matches))
            }
            _ => Vec::new(),
        };
        let matched_rules = cont_matched
            .iter()
            .map(|(index, _)| *index)
            .chain(slotted_true.iter().map(|index| index | FOREIGN_SLOTTED))
            .chain(host_true.iter().map(|index| index | FOREIGN_HOST))
            .chain(part_true.iter().map(|index| index | FOREIGN_PART))
            .collect::<Vec<_>>();
        matched_container_rules = cont_matched
            .iter()
            .map(|(index, specificity)| (*specificity, *index, None))
            .collect();
        let inherited_changed = parent_style_changed && node.is_element()
            && !node.tag.starts_with("::");
        let first_scope_pass = !fresh_base_cascade && potential_container_subject
            && !applied_rules.contains_key(&node.node_id);
        if !matched_rules.is_empty() || applied_rules.contains_key(&node.node_id) || inherited_changed
            || first_scope_pass {
            let entry = applied_rules
                .entry(node.node_id)
                .or_insert_with(AppliedContainerStyle::new);
            if entry.rules != matched_rules || inherited_changed || first_scope_pass {
                let mut sets = normal_matches.and_then(|matches| matches.get(&node.node_id))
                    .cloned().unwrap_or_else(|| super::cascade::match_rules_for_document(
                    node, stylesheet, ancestors, &[], child_index, sibling_count,
                    type_child_index, type_sibling_count, vw, vh, focused_box,
                    keyboard_focus, hover_chain, focus_chain, active_chain, 0, "",
                    siblings.get(..child_index).unwrap_or(&[]), siblings,
                    siblings.get(child_index + 1..).unwrap_or(&[]), &[], candidates, Some(&media),
                    &sharing.view_transition_state,
                ));
                sets.extend_container_matches(stylesheet, &matched_container_rules);
                let parent = container_stack.last().map(|entry| &entry.style);
                let query = font_query_sizes(container_stack.iter().rev(), node.style.text.writing_mode);
                let (width, height) = query_content_size(node);
                let origin = ContainerEntry { scroll_state: super::scroll_state::snapshot(node),
                    width,
                    height,
                    container_type: node.style.container_type,
                    name: String::new(),
                    style: node.style.clone(), attrs: node.attributes.clone(),
                };
                let pseudo_query = font_query_sizes(
                    std::iter::once(&origin).chain(container_stack.iter().rev()),
                    node.style.text.writing_mode,
                );
                let candidate = super::cascade::container_cascade_candidate(
                    node, stylesheet, sets, parent, ancestors, query, pseudo_query,
                    root_font_px, vw, vh, sharing,
                );
                let parent = parent.map(|style| style.as_ref());
                let candidate = finish_candidate(node, candidate, stylesheet, slotted, &slotted_true, &host_true,
                    part_state.map(|state| (part_true.as_slice(), state)), parent, ancestors, child_index,
                    sibling_count, vw, vh);
                entry.rules = matched_rules;
                if candidate.as_ref() != node.style.as_ref() {
                    // Inherited color/pseudo changes remain conservative;
                    // paint changes still drive another query evaluation pass.
                    let geometry = !candidate.reuses_geometry_from(&node.style);
                    record_container_style_change(change_diagnostics, node, &node.style, &candidate,
                        geometry, "candidate", if first_scope_pass { "nonfresh-restoration" }
                            else if inherited_changed { "inherited-input" } else { "query-rules-changed" });
                    geometry_changed |= geometry;
                    candidate_pseudos_pending = node.style.before_style.is_some()
                        || node.style.after_style.is_some() || candidate.before_style.is_some()
                        || candidate.after_style.is_some();
                    // A block's `::first-letter`/`::first-line` reach the
                    // first formatted line of a block descendant through
                    // layout (`inline_layout::propagate_first_letter`), so a
                    // descendant whose own layout is clean keeps the old
                    // letter unless it lays out again (WPT
                    // `pseudo-elements-002b`: `#c8::first-letter` turns green
                    // when the outer container widens; its text is in a child).
                    let first_line_pseudos_changed = node.style.first_letter_style != candidate.first_letter_style
                        || node.style.first_line_style != candidate.first_line_style;
                    node.style = candidate;
                    node.layout.paint_dirty = true;
                    changed = true;
                    if first_line_pseudos_changed && !node.children.is_empty() {
                        super::cascade::mark_layout_subtree_dirty(node);
                        geometry_changed = true;
                    }
                }
            }
        }
    }

    if let Some(dependencies) = font_dependencies.as_deref_mut() {
        let media = candidate_cache.borrow_mut().media_table(stylesheet, vw, vh);
        let parent = container_stack.last().map(|entry| entry.style.as_ref());
        if node.tag == "::before" || node.tag == "::after" {
            let pseudo = parent.and_then(|style| {
                if node.tag == "::before" {
                    style.before_style.as_deref()
                } else {
                    style.after_style.as_deref()
                }
            });
            if let Some(pseudo) = pseudo {
                if node.style.font.font_size != pseudo.font.font_size
                    || node.style.font.line_height != pseudo.font.line_height {
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.font.font_size = pseudo.font.font_size.clone();
                    style.font.font_size_keyword = pseudo.font.font_size_keyword;
                    style.font.line_height = pseudo.font.line_height.clone();
                    changed = true;
                    geometry_changed = true;
                }
            }
        } else if !node.is_element() {
            if let Some(parent) = parent {
                // Text inherits a relative line-height as px (`inherit_from`).
                let line_height = match parent.font.font_size {
                    CssLength::Px(font_px) => parent.font.line_height.inherited_line_height(font_px),
                    _ => None,
                }.unwrap_or_else(|| parent.font.line_height.clone());
                if node.style.font.font_size != parent.font.font_size
                    || node.style.font.line_height != line_height {
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.font.font_size = parent.font.font_size.clone();
                    style.font.font_size_keyword = parent.font.font_size_keyword;
                    style.font.line_height = line_height;
                    changed = true;
                    geometry_changed = true;
                }
            }
        } else {
            if container_stack.is_empty() {
                candidate_cache.borrow_mut().fill(node, stylesheet, candidates);
            }
            // Container matching already obtained this element's indexed rule
            // candidates. Reject unrelated fonts before any normal matching,
            // ancestor sizing, cache-key allocation or candidate cascade.
            let hint_query_font = svg_hint_has_query_font(node, ancestors);
            let potential_font = parent_font_changed
                || inline_has_query_font(node)
                || hint_query_font
                || candidates.iter().any(|index| {
                    dependencies.rules.contains(index)
                        && media[*index]
                        && (stylesheet.rules[*index].container_condition.is_empty()
                            || matched_container_rules
                                .iter()
                                .any(|(_, matched, _)| matched == index))
                        && dependencies.resolves(
                            *index,
                            &stylesheet.rules[*index],
                            &node.style.custom_props,
                        )
                });
            if potential_font {
                let query = font_query_sizes(container_stack.iter().rev(), node.style.text.writing_mode);
                // A generated pseudo's ancestor chain includes its originating
                // element; the element's own font must still exclude itself.
                let (width, height) = query_content_size(node);
                let origin = ContainerEntry { scroll_state: super::scroll_state::snapshot(node),
                    width,
                    height,
                    container_type: node.style.container_type,
                    name: String::new(),
                    style: node.style.clone(), attrs: node.attributes.clone(),
                };
                let pseudo_query = font_query_sizes(
                    std::iter::once(&origin).chain(container_stack.iter().rev()),
                    node.style.text.writing_mode,
                );
                let parent_px = parent.map_or(root_font_px, |style| {
                    style.font_size_px(root_font_px, root_font_px)
                });
                let basis = [
                    query.width.unwrap_or(f32::NAN).to_bits(),
                    query.height.unwrap_or(f32::NAN).to_bits(),
                    query.inline.unwrap_or(f32::NAN).to_bits(),
                    query.block.unwrap_or(f32::NAN).to_bits(),
                    u32::from(query.fallback_vertical),
                    parent_px.to_bits(),
                    root_font_px.to_bits(),
                    vw.to_bits(),
                    vh.to_bits(),
                    node.style.text.writing_mode as u32,
                    pseudo_query.width.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.height.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.inline.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.block.unwrap_or(f32::NAN).to_bits(),
                ];
                let container_rule_ids: Vec<_> = matched_container_rules
                    .iter()
                    .map(|(_, index, _)| *index)
                    .collect();
                let cached = !parent_font_changed && applied_rules.get(&node.node_id).is_some_and(|entry| {
                    entry.font_basis == Some(basis)
                        && entry.font_value.as_ref() == Some(&node.style.font.font_size)
                        && entry.font_rules == container_rule_ids
                        && entry.font_scope.as_ref().is_some_and(|scope| {
                            std::sync::Arc::ptr_eq(scope, &node.style.custom_props)
                        })
                });
                if !cached {
                    let mut sets = super::cascade::match_rules_for_document(
                        node,
                        stylesheet,
                        ancestors,
                        &[],
                        child_index,
                        sibling_count,
                        type_child_index,
                        type_sibling_count,
                        vw,
                        vh,
                        focused_box,
                        keyboard_focus,
                        hover_chain,
                        focus_chain,
                        active_chain,
                        0,
                        "",
                        &[],
                        &Default::default(),
                        &[],
                        &[],
                        candidates,
                        Some(&media),
                        &sharing.view_transition_state,
                    );
                    sets.extend_container_matches(stylesheet, &matched_container_rules);
                    let authored_units = [
                        &sets.matched,
                        &sets.hover_matched,
                        &sets.active_matched,
                        &sets.visited_matched,
                        &sets.before_matched,
                        &sets.after_matched,
                        &sets.selection_matched,
                        &sets.placeholder_matched,
                        &sets.marker_matched,
                        &sets.backdrop_matched,
                        &sets.file_selector_button_matched,
                        &sets.details_content_matched,
                        &sets.spelling_error_matched,
                        &sets.grammar_error_matched,
                        &sets.first_line_matched,
                        &sets.first_letter_matched,
                    ]
                    .into_iter()
                    .flatten()
                    .any(|(_, index, _)| {
                        dependencies.rules.contains(index)
                            && dependencies.resolves(
                                *index,
                                &stylesheet.rules[*index],
                                &node.style.custom_props,
                            )
                    }) || inline_has_query_font(node) || hint_query_font;
                    if authored_units || parent_font_changed {
                        let candidate = super::cascade::container_cascade_candidate(
                            node,
                            stylesheet,
                            sets,
                            container_stack.last().map(|entry| &entry.style),
                            ancestors,
                            query,
                            pseudo_query,
                            root_font_px,
                            vw,
                            vh,
                            sharing,
                        );
                        let pseudo_paint_changed = [
                            (&node.style.before_style, &candidate.before_style),
                            (&node.style.after_style, &candidate.after_style),
                        ].into_iter().any(|(old, new)| {
                            matches!((old, new), (Some(old), Some(new))
                                if old.rare().fill_stroke != new.rare().fill_stroke
                                    || !super::decoration_thickness::same(old,new))
                        });
                        let diagnostic_before = change_diagnostics.as_ref()
                            .filter(|diagnostics| diagnostics.wants_sample(true)).map(|_| node.style.clone());
                        let font_changed = copy_container_font_result(node, &candidate);
                        if font_changed && let Some(before) = diagnostic_before {
                            record_container_style_change(change_diagnostics, node, &before, &node.style,
                                true, "font", "query-font-context");
                        }
                        if pseudo_paint_changed {
                            // Reconstruction consumes these strings; the retained
                            // generated boxes already consumed the live copies.
                            let style = std::sync::Arc::make_mut(&mut node.style);
                            style.before_content = candidate.before_content.clone();
                            style.after_content = candidate.after_content.clone();
                        }
                        candidate_pseudos_pending |= pseudo_paint_changed;
                        changed |= font_changed;
                        geometry_changed |= font_changed;
                        let entry = applied_rules
                            .entry(node.node_id)
                            .or_insert_with(AppliedContainerStyle::new);
                        entry.font_basis = Some(basis);
                        entry.font_value = Some(node.style.font.font_size.clone());
                        entry.font_scope = Some(node.style.custom_props.clone());
                        entry.font_rules = container_rule_ids;
                    }
                }
            }
        }
    }
    // Explicit inheritance can carry a corrected declaring-container context
    // without changing the parent's font size. Descendants must consume that
    // publication too, rather than retaining the first-pass viewport fallback.
    let font_changed = prior_font != node.style.font.font_size
        || prior_line_height != node.style.font.line_height
        || !super::decoration_thickness::same(&prior_style,&node.style);
    generated_content |= has_generated_content_inputs(node);
    // A queried custom property can feed any descendant declaration, not only
    // container-relative fonts. Reuse normal cascading down the affected scope;
    // local declarations and registered-property inheritance remain authoritative.
    let style_changed_for_children = prior_style.custom_props != node.style.custom_props
        || prior_style.layout.order != node.style.layout.order || prior_style.box_.z_index != node.style.box_.z_index
        || prior_style.box_.z_index_is_auto != node.style.box_.z_index_is_auto
        || prior_style.effects.opacity != node.style.effects.opacity
        || (parent_style_changed && prior_style.as_ref() != node.style.as_ref())
        || sharing.inherited_values_changed(&prior_style, &node.style);
    if geometry_changed {
        node.layout.layout_dirty = true;
    }
    if changed {
        node.layout.paint_dirty = true;
    }

    let n_children = node.children.len();
    // A shadow host with no light children still has its shadow tree.
    let leaf = n_children == 0 && node.shadow_root.is_none();
    #[cfg(test)]
    let leaf = leaf && !discarded_work_tests::reference_enabled();
    // A leaf size container is deferred too, so layout re-resolves its own
    // pseudo-element rules at its size (`walk`).
    let leaf = leaf && !(pending.is_some() && node.style.container_type != ContainerType::Normal
        && node.node_id != 0);
    if leaf {
        let generated_geometry = finish_container_candidate_pseudos(node, candidate_pseudos_pending);
        if generated_geometry { record_container_generated_change(change_diagnostics, node); }
        geometry_changed |= generated_geometry;
        return ContainerCascadeChanges { style: changed, geometry: geometry_changed, generated_content };
    }
    // A size container's descendants wait until layout gives it a size.
    if let Some(pending) = pending.as_deref_mut()
        && node.style.container_type != ContainerType::Normal && node.node_id != 0
    {
        pending.defer(node, container_stack, ancestors, [child_index, sibling_count,
            type_child_index, type_sibling_count], siblings, font_changed, style_changed_for_children, slotted);
        let generated_geometry = finish_container_candidate_pseudos(node, candidate_pseudos_pending);
        if generated_geometry { record_container_generated_change(change_diagnostics, node); }
        geometry_changed |= generated_geometry;
        return ContainerCascadeChanges { style: changed, geometry: geometry_changed, generated_content };
    }
    let size = query_content_size(node);
    let children = container_cascade_children(
        node, stylesheet, container_stack, ancestors,
        [child_index, sibling_count, type_child_index, type_sibling_count], siblings, size,
        root_font_px, vw, vh, focused_box, keyboard_focus, applied_rules, conditions,
        query_matches, candidates, candidate_cache, needs_type_position, hover_chain,
        focus_chain, active_chain, font_dependencies.as_deref_mut(), font_changed,
        style_changed_for_children, normal_matches, sharing, fresh_base_cascade,
        change_diagnostics, pending,
    );
    changed |= children.style;
    geometry_changed |= children.geometry;
    generated_content |= children.generated_content;

    let generated_geometry = finish_container_candidate_pseudos(node, candidate_pseudos_pending);
    if generated_geometry { record_container_generated_change(change_diagnostics, node); }
    geometry_changed |= generated_geometry;

    // If any descendant changed, mark this node dirty too.
    // This prevents the layout subtree pruning from skipping an ancestor whose
    // content width is unchanged while a child still needs re-layout.
    if geometry_changed {
        node.layout.layout_dirty = true;
    }
    if changed {
        node.layout.paint_dirty = true;
    }

    ContainerCascadeChanges {style: changed, geometry: geometry_changed, generated_content}
}

/// The size a query container's size features and container units measure:
/// its content box less the scrollbars it always shows (css-contain-3 §3.1,
/// css-values-5 §6.4; CSS 2.1 §11.1.1 places a scrollbar between the border
/// and padding edges). Only `overflow: scroll` bars and `scrollbar-gutter`
/// reservations count: an `auto` bar depends on the contents the query
/// decides, so it leaves the size alone (Chrome 156, WPT
/// `scrollbar-container-units-block/-inline`: `100cqh` is 85px under
/// `overflow-x: scroll` and 100px under `overflow-x: auto`).
/// An element that cannot be a size container answers NaN (`query_entry_size`).
pub(crate) fn query_content_size(node: &WebCore) -> (f32, f32) {
    query_entry_size(node, (node.layout.content_rect.w, node.layout.content_rect.h))
}

/// The size a `ContainerEntry` for `node` records: `query_size_from`, or NaN
/// on both axes when `node` cannot be a size container, so its size features
/// evaluate to unknown (css-conditional-5 §size-container: a query container
/// without a principal layout-containment box) and container units skip it
/// (`font_query_sizes`). css-contain-2 §1: containment does not apply to SVG
/// internal elements; a `<foreignObject>` with `container-type: size` stays a
/// named/style container (WPT css-conditional
/// `svg-foreignobject-no-size-container`, Chrome 158). Every SVG-namespace
/// element but `<svg>` counts; a nested `<svg>` (also internal) is not told
/// apart from an outermost one.
pub(crate) fn query_entry_size(node: &WebCore, size: (f32, f32)) -> (f32, f32) {
    if size_container_eligible(node) { query_size_from(node, size) } else { (f32::NAN, f32::NAN) }
}

pub(crate) fn size_container_eligible(node: &WebCore) -> bool {
    !(matches!(node.namespaces.namespace(), Namespace::Svg) && node.tag != "svg")
}

/// `query_content_size` for a content-box size layout hands over directly
/// (the deferred size-container resolution).
pub(crate) fn query_size_from(node: &WebCore, (mut width, mut height): (f32, f32)) -> (f32, f32) {
    if node.tag == "html" || node.layout.overflow_to_viewport
        || matches!(node.used_display(), Display::Inline | Display::Contents | Display::None)
    {
        return (width, height);
    }
    let overflow = node.used_overflow();
    let bar = node.style.scrollbar_width_px();
    if overflow.1 != Overflow::Clip {
        let (left, right) = node.style.scrollbar_gutter_edges(overflow.1 == Overflow::Scroll);
        width -= bar * (left as u8 + right as u8) as f32;
    }
    if overflow.0 == Overflow::Scroll && overflow.1 != Overflow::Clip {
        height -= bar;
    }
    (width.max(0.0), height.max(0.0))
}

/// Cascades an element's children with the element pushed as a container of
/// `size`, recursing through `apply_container_cascade_inner`.
fn container_cascade_children(
    node: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    container_stack: &mut Vec<ContainerEntry>,
    ancestors: &mut Vec<AncestorInfo>,
    [child_index, sibling_count, type_child_index, type_sibling_count]: [usize; 4],
    siblings: &std::sync::Arc<Vec<super::SiblingInfo>>,
    size: (f32, f32),
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
    conditions: &[Vec<Vec<ContainerConditionBranch>>],
    query_matches: &mut ContainerQueryMatches,
    candidates: &mut Vec<usize>,
    candidate_cache: &std::cell::RefCell<ContainerCandidateCache>,
    needs_type_position: bool,
    hover_chain: &HashSet<u32>,
    focus_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    mut font_dependencies: Option<&mut FontDependencies>,
    font_changed: bool,
    style_changed_for_children: bool,
    normal_matches: Option<&super::cascade::MatchMap>,
    sharing: &mut super::cascade::ShareCache,
    fresh_base_cascade: bool,
    change_diagnostics: &mut Option<ContainerChangeDiagnostics>,
    mut pending: Option<&mut PendingContainers>,
) -> ContainerCascadeChanges {
    let n_children = node.children.len();
    let mut changed = false;
    let mut geometry_changed = false;
    let mut generated_content = false;
    let pushed_container = !node.tag.starts_with('#');
    if pushed_container {
        #[cfg(test)]
        {
            discarded_work_tests::record(0);
            if n_children == 0 { discarded_work_tests::record(1); }
        }
        container_stack.push(ContainerEntry { scroll_state: super::scroll_state::snapshot(node),
            width: size.0,
            height: size.1,
            container_type: node.style.container_type,
            name: node.style.container_name.clone(),
            style: node.style.clone(), attrs: node.attributes.clone(),
        });
    }

    // A childless shadow host still walks its shadow tree below.
    if n_children == 0 && node.shadow_root.is_none() {
        if pushed_container {
            container_stack.pop();
        }
        return ContainerCascadeChanges::default();
    }

    // Push this element as an ancestor for children (mirrors apply_cascade_inner).
    ancestors.push(AncestorInfo { shadow_host: false, focus_host: false,
        tag: node.tag.clone(),
        namespaces: node.namespaces.clone(),
        attributes: std::sync::Arc::new(node.attributes.clone()),
        auto_direction: super::matching::auto_direction(node),
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        node_id: node.node_id,
        siblings: siblings.clone(),
        prev_siblings: std::sync::Arc::new(Vec::new()),
    });

    // O(n) type counting (was O(n²) with per-child filter passes).
    let type_positions = needs_type_position.then(|| {
        let child_tags: Vec<_> = node
            .children
            .iter()
            .map(|child| {
                let local = child.namespaces.local_name(&child.tag);
                let local = if child.namespaces.namespace() == &Namespace::Html {
                    container_child_type_tag(local)
                } else { std::borrow::Cow::Borrowed(local) };
                (child.namespaces.namespace().clone(), local)
            })
            .collect();
        let mut type_running = HashMap::new();
        let type_counts: Vec<usize> = child_tags
            .iter()
            .map(|tag| {
                let slot = type_running.entry(tag).or_insert(0);
                let idx = *slot;
                *slot += 1;
                idx
            })
            .collect();
        let type_totals: Vec<usize> = child_tags
            .iter()
            .map(|tag| *type_running.get(tag).unwrap_or(&0))
            .collect();
        (type_counts, type_totals)
    });

    let has_matching_wrappers = node.children.iter().any(is_matching_fragment);
    let needs_matching_row = stylesheet.has_sibling_sensitive_rules || has_matching_wrappers;
    let child_siblings = if needs_matching_row {
        let mut matching_children = Vec::new();
        collect_matching_children(node, &mut matching_children);
        std::sync::Arc::new(matching_children)
    } else {
        Default::default()
    };
    let element_count = if needs_matching_row {
        child_siblings.len()
    } else {
        node.children.iter().filter(|child| child.is_element()).count()
    };
    let child_row_index = ContainerSiblingIndex::new(&child_siblings, has_matching_wrappers);
    // Complete-query benchmarks show little reuse benefit on tiny rows, where
    // allocating the memo can cost more than the repeated condition selection.
    let mut child_row_conditions = ContainerRowConditions::new(element_count >= 8);
    let mut element_index = 0;
    let mut shadow_changed = false;
    // The shadow tree goes first, so its slots have their final styles
    // before the slotted light children below inherit from them.
    // css-conditional-5 §2.2: a shadow tree's query containers are its
    // flat-tree ancestors, this host and the host's own ancestors included,
    // so its sheet's `@container` rules are evaluated here against that stack
    // (WPT `container-for-shadow-dom` "Match container in outer tree").
    //
    // The host tree's `::part()` rules in `@container` (and the shadow
    // sheet's own `:host::part()` ones, and those forwarded through
    // `exportparts`) query the part element's flat-tree ancestors, so they
    // are evaluated in this pass too: it enters the host's part context,
    // which also lets a part element the pass restyles keep its `::part()`
    // styles (`finish_candidate`).
    let shadow_pass = node.shadow_root.as_deref().is_some_and(|shadow| sheet_has_container_rules(&shadow.stylesheet)
        || super::shadow_parts::may_hold_container_rules(node, stylesheet, &shadow.stylesheet));
    if shadow_pass && let Some(mut shadow) = node.shadow_root.take() {
        let host_ancestors = &ancestors[..ancestors.len() - 1];
        let _parts = super::shadow_parts::enter_shadow(node, stylesheet, &shadow.stylesheet, host_ancestors, vw, vh,
            super::shadow_parts::ElementState { focused_box, keyboard_focus, hover_chain,
                focus_within_chain: focus_chain, active_chain, target_id: 0, document_url: "",
                view_transition_state: &sharing.view_transition_state }, true);
        if let Some(pending) = pending.as_deref_mut() && !pending.shadow_size_containers {
            fn has_size_container_in(nodes: &[WebCore]) -> bool {
                nodes.iter().any(|node| node.style.container_type != crate::types::ContainerType::Normal
                    || has_size_container_in(&node.children)
                    || node.shadow_root.as_deref().is_some_and(|shadow| has_size_container_in(&shadow.children)))
            }
            pending.shadow_size_containers = has_size_container_in(&shadow.children);
        }
        let c = container_cascade_shadow_tree(&mut shadow, container_stack, ancestors, root_font_px, vw, vh,
            focused_box, keyboard_focus, applied_rules, hover_chain, active_chain, fresh_base_cascade,
            &sharing.view_transition_state);
        node.shadow_root = Some(shadow);
        changed |= c.style;
        shadow_changed = c.style;
        geometry_changed |= c.geometry;
        generated_content |= c.generated_content;
    }
    // A slotted light child inherits from its slot (css-scoping-1 §3.1), a
    // details' slotted children from its `::details-content` style (HTML
    // §15.3.8): the parent style this walk reads off the top of the stack.
    // A slot the shadow pass restyled passes new values to its children.
    // A host's slotted light child: its flat-tree ancestors run through its
    // slot and the slot's shadow-tree ancestors (css-scoping-1 §3.1), which
    // are its query containers too (css-conditional-5 §2.2; WPT
    // `container-for-shadow-dom` "walking flat tree ancestors"). They go on
    // the stack above the host while it is walked, the slot on top, so it
    // also inherits from the slot (`FlatTreeParents`, the same assignment).
    let slot_chains = if pushed_container && let Some(shadow) = node.shadow_root.as_deref() {
        slot_container_chains(shadow, &node.children)
    } else { Vec::new() };
    if !slot_chains.is_empty() && let Some(pending) = pending.as_deref_mut() && !pending.shadow_size_containers {
        // A slotted child queries a size container inside the shadow tree:
        // its size is the laid-out one, which the settlement loop answers.
        pending.shadow_size_containers = slot_chains.iter().flatten().flat_map(|chain| chain.iter())
            .any(|entry| entry.container_type != ContainerType::Normal);
    }
    let details_slot = super::details_slot::FlatTreeParents::of(node)
        .filter(|parents| pushed_container && matches!(parents, super::details_slot::FlatTreeParents::Details { .. }));
    let style_changed_for_children = style_changed_for_children || (shadow_changed && !slot_chains.is_empty());
    // Each slotted light child's slot, whose `::slotted()` rules complete
    // its recomputed style (`finish_candidate`).
    let slotted_scope = if pushed_container && let Some(shadow) = node.shadow_root.as_deref() {
        super::details_slot::SlottedScope::of(shadow, &node.children, super::cascade::projected_ancestor_info(node))
    } else { None };
    let inside_copy = crate::types::slots::is_projected_slot_subtree(node);
    for (i, child) in node.children.iter_mut().enumerate() {
        // A slot's projected light copies belong to another tree's pass,
        // except below a copy layout resolves itself (a slotted size
        // container: layout lays out its copy, `InterleavedContainerResolution::resolve`).
        if !inside_copy && crate::types::slots::is_projected_slot_subtree(child) {
            if child.is_element() { element_index += 1; }
            continue;
        }
        let position = container_sibling_position(&child_siblings, child_row_index.as_ref(), child.node_id, element_index);
        if child.is_element() { element_index += 1; }
        let swapped = details_slot.as_ref().and_then(|parents| parents.slot_style(i, child)).map(|slot| {
            let top = container_stack.last_mut().expect("pushed details entry");
            std::mem::replace(&mut top.style, slot.clone())
        });
        let host_depth = container_stack.len();
        if let Some(Some(chain)) = slot_chains.get(i) {
            container_stack.extend(chain.iter().cloned());
        }
        let c = apply_container_cascade_inner(
            child,
            stylesheet,
            container_stack,
            ancestors,
            position,
            element_count,
            &child_siblings,
            child_row_index.as_ref(),
            type_positions
                .as_ref()
                .map_or(0, |positions| positions.0[i]),
            type_positions
                .as_ref()
                .map_or(1, |positions| positions.1[i]),
            root_font_px,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            applied_rules,
            conditions,
            query_matches,
            &mut child_row_conditions,
            candidates,
            candidate_cache,
            needs_type_position,
            hover_chain,
            focus_chain,
            active_chain,
            font_dependencies.as_deref_mut(),
            font_changed,
            style_changed_for_children,
            normal_matches,
            sharing,
            fresh_base_cascade,
            change_diagnostics,
            pending.as_deref_mut(),
            slotted_scope.as_ref().and_then(|scope| scope.for_child(i)).as_ref(),
        );
        container_stack.truncate(host_depth);
        if let Some(style) = swapped {
            container_stack.last_mut().expect("pushed details entry").style = style;
        }
        changed |= c.style;
        geometry_changed |= c.geometry;
        generated_content |= c.generated_content;
    }


    ancestors.pop();
    if pushed_container {
        container_stack.pop();
    }
    ContainerCascadeChanges {style: changed, geometry: geometry_changed, generated_content}
}

/// Per light child of a host (by index), the container-stack entries of its
/// flat-tree ancestors inside the shadow tree when it is assigned to a slot
/// (`types/slots.rs` `slot_assignment`, the assignment `FlatTreeParents`
/// inherits through): the slot's element ancestors outermost first, then
/// the slot. `None` for an unassigned child; empty when nothing is assigned.
fn slot_container_chains(shadow: &crate::types::ShadowRoot, light_children: &[WebCore])
    -> Vec<Option<std::rc::Rc<Vec<ContainerEntry>>>>
{
    let assignment = crate::types::slots::slot_assignment(shadow, light_children);
    if assignment.is_empty() { return Vec::new(); }
    fn entry(node: &WebCore) -> ContainerEntry {
        let (width, height) = query_content_size(node);
        ContainerEntry { scroll_state: super::scroll_state::snapshot(node), width, height,
            container_type: node.style.container_type, name: node.style.container_name.clone(),
            style: node.style.clone(), attrs: node.attributes.clone() }
    }
    fn walk(nodes: &[WebCore], chain: &mut Vec<ContainerEntry>, wanted: &[u32],
        out: &mut Vec<(u32, std::rc::Rc<Vec<ContainerEntry>>)>)
    {
        for node in nodes {
            if crate::types::slots::is_projected_slot_subtree(node) || !node.is_element() { continue; }
            let is_slot = node.tag == "slot" && wanted.contains(&node.node_id);
            if !is_slot && node.children.is_empty() { continue; }
            chain.push(entry(node));
            if is_slot { out.push((node.node_id, std::rc::Rc::new(chain.clone()))); }
            walk(&node.children, chain, wanted, out);
            chain.pop();
        }
    }
    let wanted: Vec<u32> = assignment.iter().map(|(slot, _)| *slot).collect();
    let mut found = Vec::new();
    walk(&shadow.children, &mut Vec::new(), &wanted, &mut found);
    let mut chains = vec![None; light_children.len()];
    for (slot, nodes) in assignment {
        let Some((_, chain)) = found.iter().find(|(id, _)| *id == slot) else { continue };
        for index in nodes { chains[index] = Some(chain.clone()); }
    }
    chains
}

/// One shadow tree's `@container` pass with its own sheet. `ancestors` ends
/// with the host, which the tree's selectors see featureless
/// (`AncestorInfo::shadow_host`). Projected light copies in its slots are
/// skipped: their originals are styled by their own tree's pass.
#[allow(clippy::too_many_arguments)]
fn container_cascade_shadow_tree(
    shadow: &mut crate::types::ShadowRoot,
    container_stack: &[ContainerEntry],
    ancestors: &[AncestorInfo],
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    applied_rules: &mut HashMap<u32, AppliedContainerStyle>,
    hover_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    fresh_base_cascade: bool,
    view_transition_state: &super::view_transition::ViewTransitionSelectorState,
) -> ContainerCascadeChanges {
    let crate::types::ShadowRoot { children, stylesheet, .. } = shadow;
    let mut prepared = PreparedContainerCascade::new(stylesheet)
        .with_view_transition_state(view_transition_state);
    if fresh_base_cascade { prepared.mark_fresh_base_cascade(); }
    let mut shadow_ancestors = ancestors.to_vec();
    if let Some(host) = shadow_ancestors.last_mut() { host.shadow_host = true; }
    let mut changes = ContainerCascadeChanges::default();
    let count = children.iter().filter(|child| child.is_element()).count();
    let mut position = 0;
    for child in children.iter_mut() {
        let index = position;
        if child.is_element() { position += 1; }
        changes.style |= prepared.apply_with_interaction(child, stylesheet, container_stack, &shadow_ancestors,
            index, count, 0, 1, root_font_px, vw, vh, focused_box, keyboard_focus, applied_rules,
            hover_chain, active_chain);
        changes.geometry |= prepared.geometry_changed();
        changes.generated_content |= prepared.has_generated_content();
    }
    changes
}

#[cfg(test)]
mod row_condition_reuse_tests {
    use super::*;

    fn mode<R>(original: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { CONTAINER_ROW_CONDITIONS_ORIGINAL.set(self.0); }
        }
        let _restore = Restore(CONTAINER_ROW_CONDITIONS_ORIGINAL.replace(original));
        CONTAINER_ROW_CONDITION_WORK.set([0; 2]);
        let result = run();
        (result, CONTAINER_ROW_CONDITION_WORK.get())
    }

    fn exact(a: &WebCore, b: &WebCore) {
        assert_eq!(a.tag, b.tag);
        assert_eq!(a.text, b.text);
        assert_eq!(a.style, b.style, "node {}", a.node_id);
        assert_eq!(a.layout.layout_dirty, b.layout.layout_dirty);
        assert_eq!(a.layout.paint_dirty, b.layout.paint_dirty);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { exact(a, b); }
    }

    fn pass(prepared: &mut PreparedContainerCascade, root: &mut WebCore, sheet: &Stylesheet,
        applied: &mut HashMap<u32, AppliedContainerStyle>, vw: f32, vh: f32, font: f32,
    ) -> (bool, bool, bool) {
        let empty = HashSet::new();
        let changed = prepared.apply_with_interaction(root, sheet, &[], &[],
            0, 1, 0, 1, font, vw, vh, 0, false, applied, &empty, &empty);
        (changed, prepared.geometry_changed(), prepared.has_generated_content())
    }

    #[test]
    fn container_row_conditions_repeated_settlement_exact_styles_and_selection_work() {
        let leaves = "<span class=leaf></span>".repeat(128);
        let source = format!("<style>#root{{container-type:inline-size;container-name:root}}.leaf{{color:black}}@container root (min-width:200px){{.leaf{{color:red}}}}@container absent (min-width:1px){{.leaf{{color:green}}}}</style><main id=root>{}{leaves}{}</main>",
            "<section>".repeat(16), "</section>".repeat(16));
        let mut doc = crate::parse_html(&source);
        super::super::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0,
            800.0, 600.0, 0, false);
        let root = doc.get_element_by_id("root").unwrap();
        doc.find_webcore_mut(root).unwrap().layout.content_rect.w = 300.0;
        for wrapped in [false, true] {
            let mut input = doc.root.clone();
            if wrapped {
                fn wrap(node: &mut WebCore) {
                    if node.children.first().is_some_and(|child| child.tag == "span") {
                        let mut wrapper = WebCore::new("anonymous-block");
                        wrapper.children = std::mem::take(&mut node.children);
                        node.children.push(wrapper);
                    } else { for child in &mut node.children { wrap(child); } }
                }
                wrap(&mut input);
            }
            let run = |original| mode(original, || {
                let mut output = input.clone();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                prepared.mark_fresh_base_cascade();
                let mut applied = HashMap::new();
                let changes = (0..2).map(|_| pass(&mut prepared, &mut output,
                    &doc.stylesheet, &mut applied, 800.0, 600.0, 16.0)).collect::<Vec<_>>();
                (output, changes, prepared.query_matches.evaluations)
            });
            let ((expected, old_changes, old_evaluations), old_work) = run(true);
            let ((actual, changes, evaluations), work) = run(false);
            exact(&actual, &expected);
            assert_eq!(changes, old_changes);
            assert!(changes[0].0);
            assert!(!changes[1].0);
            assert_eq!(evaluations, old_evaluations);
            assert_eq!(evaluations, 1, "the existing evaluator memo remains authoritative");
            assert_eq!(old_work[0], 512);
            assert_eq!(work[0], 4, "two rule conditions, once per sibling row and pass");
            assert_eq!(old_work[1], work[1] * 128, "exact ancestor-selection reduction");
        }
    }

    #[test]
    fn container_row_conditions_nested_scopes_mutations_and_environment_match_original() {
        let mut doc = crate::parse_html(r#"<style>
            #outer{container-type:size;container-name:panel;--tone:red}
            #inner{container-type:inline-size;container-name:panel;--tone:blue}
            .leaf{color:black;width:3px}
            @container panel (min-width:200px){.leaf{color:red}}
            @container panel (min-height:100px){.leaf{width:9px}}
            @container style(--tone:blue){.leaf{background:blue}}
            @container absent (width>0px), panel (width>20rem){.leaf{opacity:.5}}
            @container panel (width>10vw){@container style(--tone:red){.leaf{height:7px}}}
            @container panel (width>100px){.leaf:nth-child(2){--child-tone:green}}
            .leaf{border-color:var(--child-tone,black)}
            </style><main id=outer><span class=leaf></span><section id=inner><span class=leaf></span><span class=leaf></span></section><span class=leaf></span></main>"#);
        super::super::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0,
            800.0, 600.0, 0, false);
        let outer = doc.get_element_by_id("outer").unwrap();
        let inner = doc.get_element_by_id("inner").unwrap();
        let mut actual = doc.clone();
        let mut expected = doc;
        let mut prepared = PreparedContainerCascade::new(&actual.stylesheet);
        let mut reference = PreparedContainerCascade::new(&expected.stylesheet);
        let mut applied = HashMap::new();
        let mut old_applied = HashMap::new();
        for turn in 0..6 {
            let vw = if turn == 4 { 2400.0 } else { 800.0 };
            let font = if turn == 3 { 24.0 } else { 16.0 };
            for doc in [&mut actual, &mut expected] {
                let node = doc.find_webcore_mut(outer).unwrap();
                node.layout.content_rect.w = if turn == 1 { 80.0 } else { 500.0 };
                node.layout.content_rect.h = if turn == 2 { 50.0 } else { 200.0 };
                let node = doc.find_webcore_mut(inner).unwrap();
                node.layout.content_rect.w = if turn == 5 { 80.0 } else { 300.0 };
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.container_name = if turn == 2 { "other" } else { "panel" }.into();
                std::sync::Arc::make_mut(&mut style.custom_props).insert("--tone".into(),
                    if turn == 5 { "red" } else { "blue" }.into());
            }
            let (old_changes, _) = mode(true, || pass(&mut reference, &mut expected.root,
                &expected.stylesheet, &mut old_applied, vw, 600.0, font));
            let (changes, _) = mode(false, || pass(&mut prepared, &mut actual.root,
                &actual.stylesheet, &mut applied, vw, 600.0, font));
            assert_eq!(changes, old_changes, "turn {turn}");
            exact(&actual.root, &expected.root);
        }
    }

    #[test]
    fn container_row_conditions_small_rows_keep_original_selection_path() {
        for count in [1, 2, 7, 8, 16] {
            let mut doc = crate::parse_html(&format!("<style>#scope{{container-type:inline-size;container-name:panel}}@container panel (min-width:100px){{.leaf{{color:red}}}}</style><main id=scope>{}</main>",
                "<span class=leaf></span>".repeat(count)));
            super::super::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                16.0, 800.0, 600.0, 0, false);
            let id = doc.get_element_by_id("scope").unwrap();
            doc.find_webcore_mut(id).unwrap().layout.content_rect.w = 300.0;
            let run = |original| mode(original, || {
                let mut root = doc.root.clone();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                prepared.mark_fresh_base_cascade();
                let changes = pass(&mut prepared, &mut root, &doc.stylesheet,
                    &mut HashMap::new(), 800.0, 600.0, 16.0);
                (root, changes)
            });
            let ((expected, old_changes), old_work) = run(true);
            let ((actual, changes), work) = run(false);
            exact(&actual, &expected);
            assert_eq!(changes, old_changes);
            assert_eq!(old_work[0], count);
            if count < 8 { assert_eq!(work, old_work); }
            else { assert_eq!(work[0], 1); }
        }
    }

    #[test]
    fn container_row_conditions_capacity_and_single_subject_keep_original_fallback() {
        let conditions = vec![vec![ContainerConditionBranch {
            name: "panel".into(), condition: "(min-width:100px)".into(),
            required_axes: query_container_type("(min-width:100px)"), scroll_state: false, anchored: false,
        }]];
        let container = ContainerEntry { scroll_state: None, width: 200.0, height: 100.0,
            container_type: ContainerType::InlineSize, name: "panel".into(),
            style: std::sync::Arc::new(ComputedStyle::default()), attrs: Default::default() };
        for enabled in [false, true] {
            let mut row = ContainerRowConditions::new(enabled);
            let mut query = ContainerQueryMatches::default();
            let (_, work) = mode(false, || {
                for _ in 0..2 {
                    for index in 0..ContainerRowConditions::MAX_ENTRIES + 16 {
                        assert!(row.matches(index, &conditions, std::slice::from_ref(&container),
                            800.0, 600.0, 16.0, &mut query));
                    }
                }
            });
            assert_eq!(row.results.len(), if enabled { 256 } else { 0 });
            assert_eq!(work, if enabled { [288, 288] } else { [544, 544] });
            assert_eq!(query.evaluations, 1);
            if !enabled { assert_eq!(row.results.capacity(), 0); }
        }
    }

    #[test]
    #[ignore = "manual optimized paired full container transactions; cache toggle, not pre-patch baseline"]
    fn container_row_conditions_complete_path_release_benchmark() {
        use std::hint::black_box;
        use std::time::Instant;

        assert!(!cfg!(debug_assertions), "run this ignored benchmark in an optimized test binary");
        struct RestoreCounting(bool);
        impl Drop for RestoreCounting {
            fn drop(&mut self) { CONTAINER_ROW_CONDITION_COUNTING.set(self.0); }
        }
        let _counting = RestoreCounting(CONTAINER_ROW_CONDITION_COUNTING.replace(false));

        fn fixture(siblings: usize, depth: usize, disjoint: bool) -> (WebCore, Stylesheet) {
            let leaves = (0..siblings).map(|index| format!("<span class={}></span>",
                if disjoint { if index == 0 { "leaf-a" } else { "leaf-b" } } else { "leaf" }))
                .collect::<String>();
            let mut doc = crate::parse_html(&format!("<main id=panel>{}{leaves}{}</main>",
                "<section>".repeat(depth), "</section>".repeat(depth)));
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(
                "#panel{{container-type:inline-size;container-name:panel}}.leaf,.leaf-a,.leaf-b{{color:black}}{}",
                if disjoint {
                    "@container panel (min-width:200px){.leaf-a{color:red}.leaf-b{color:green}}"
                } else {
                    "@container panel (min-width:200px){.leaf{color:red}}"
                }));
            sheet.rebuild_index();
            super::super::apply_cascade_vp(&mut doc.root, &sheet, None, 16.0,
                800.0, 600.0, 0, false);
            let id = doc.get_element_by_id("panel").unwrap();
            let mut root = doc.find_webcore(id).unwrap().clone();
            root.layout.content_rect.w = 300.0;
            (root, sheet)
        }

        fn transaction(root: &mut WebCore, sheet: &Stylesheet, threshold: bool)
            -> [(bool, bool, bool); 3]
        {
            let mut prepared = PreparedContainerCascade::new(sheet);
            prepared.mark_fresh_base_cascade();
            let mut applied = HashMap::new();
            let mut changes = [(false, false, false); 3];
            let passes = if threshold { 3 } else { 2 };
            for (index, changed) in changes.iter_mut().enumerate().take(passes) {
                if threshold && index == 1 { root.layout.content_rect.w = 80.0; }
                *changed = pass(&mut prepared, root, sheet, &mut applied, 800.0, 600.0, 16.0);
            }
            black_box(changes)
            // Preparation, row allocation, matching, restoration, all passes and
            // destruction of preparation/applied state are inside the timer.
        }

        fn batch(input: &WebCore, sheet: &Stylesheet, original: bool,
            threshold: bool, iterations: usize,
        ) -> f64 {
            // Identical base trees are reset outside timing. Output-tree drop
            // is outside too; transaction-local scratch drop remains inside.
            let mut roots = (0..iterations).map(|_| input.clone()).collect::<Vec<_>>();
            let (elapsed, work) = mode(original, || {
                let start = Instant::now();
                for root in &mut roots {
                    black_box(transaction(black_box(root), black_box(sheet), threshold));
                }
                start.elapsed().as_secs_f64()
            });
            assert_eq!(work, [0, 0], "query-selection counting must be disabled while timing");
            black_box(&roots);
            elapsed * 1e6 / iterations as f64
        }

        fn median(samples: &mut [f64]) -> f64 {
            samples.sort_by(f64::total_cmp);
            let middle = samples.len() / 2;
            (samples[middle - 1] + samples[middle]) / 2.0
        }

        eprintln!("CQ row benchmark: complete transactions, query-selection counters OFF; current plumbing in BOTH modes. Structural pre-patch overhead UNMEASURED. Residual test counter guards/other instrumentation remain. Times exclude parse/base cascade/tree reset and output-tree drop.");
        for (label, siblings, depth, disjoint) in [
            ("single", 1, 0, false),
            ("two-shared", 2, 0, false),
            ("two-disjoint", 2, 0, true),
            ("wide-shallow", 128, 0, false),
            ("wide-deep", 128, 16, false),
        ] {
            let (input, sheet) = fixture(siblings, depth, disjoint);
            for threshold in [false, true] {
                let mut expected = input.clone();
                let (old_changes, _) = mode(true, || transaction(&mut expected, &sheet, threshold));
                let mut actual = input.clone();
                let (changes, _) = mode(false, || transaction(&mut actual, &sheet, threshold));
                exact(&actual, &expected);
                assert_eq!(changes, old_changes);
                assert!(changes[0].0, "active query must change the base style");
                assert_eq!(changes[1].0, threshold, "second pass restores only after threshold change");
                assert!(!changes[2].0, "final threshold-settling pass must be unchanged");

                let estimate = batch(&input, &sheet, true, threshold, 1);
                let iterations = (2000.0 / estimate.max(1.0)).ceil().clamp(1.0, 64.0) as usize;
                let mut old = Vec::new();
                let mut new = Vec::new();
                let mut ratios = Vec::new();
                for trial in 0..14 {
                    let mut pair = [0.0; 2];
                    for original in if trial % 2 == 0 { [true, false] } else { [false, true] } {
                        pair[usize::from(!original)] = batch(&input, &sheet, original, threshold, iterations);
                    }
                    if trial >= 2 {
                        old.push(pair[0]); new.push(pair[1]); ratios.push(pair[1] / pair[0]);
                    }
                }
                let old_us = median(&mut old);
                let new_us = median(&mut new);
                let ratio = median(&mut ratios);
                eprintln!("CQ row {label} {} n={iterations} pairs=12: disabled={old_us:.3}us enabled={new_us:.3}us delta={:+.3}us paired enabled/disabled={ratio:.4} range={:.4}..{:.4} (>1 slower)",
                    if threshold { "threshold+settle/3passes" } else { "fresh+settle/2passes" },
                    new_us - old_us, ratios[0], ratios[ratios.len() - 1]);
            }
        }
    }
}

#[cfg(test)]
mod container_element_subject_tests {
    use super::*;

    fn enclosing_container() -> ContainerEntry {
        let mut style = ComputedStyle::default();
        style.container_type = ContainerType::InlineSize;
        ContainerEntry { scroll_state: None, width: 200.0, height: 100.0,
            container_type: ContainerType::InlineSize, name: String::new(),
            style: std::sync::Arc::new(style), attrs: Default::default() }
    }

    fn text() -> WebCore {
        let mut text = WebCore::new("#text");
        text.node_id = 2;
        text.text = "Raw text".into();
        let style = std::sync::Arc::make_mut(&mut text.style);
        // Raw text can retain an owner's block display through normal cascade.
        // These non-inherited sentinels must not become query declarations.
        for (name, value) in [("display", "block"), ("padding", "3px"),
            ("border", "5px solid blue"), ("color", "blue")] {
            super::super::apply_property(style, name, value);
        }
        text
    }

    fn sheet(extra: &str) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(&format!(r#"
            .owner {{color:blue}}
            @container (min-width:100px) {{
                * {{display:inline;padding:11px;border:7px solid red;color:red;--tone:red}}
            }} {extra}"#));
        sheet.rebuild_index();
        sheet
    }

    #[test]
    fn container_element_subject_raw_text_has_no_query_or_restoration_candidate() {
        let mut node = text();
        let before = node.style.clone();
        let sheet = sheet("");
        let mut prepared = PreparedContainerCascade::new(&sheet);
        let mut applied = HashMap::new();
        let empty = HashSet::new();
        let normal = prepared.prepare_normal_matches(&node, &sheet, 800.0, 600.0,
            0, false, &empty, &empty, &applied).unwrap();
        assert!(!normal.contains_key(&node.node_id));
        assert!(!prepared.apply_with_normal_matches(&mut node, &sheet,
            &[enclosing_container()], &[], 0, 1, 0, 1, 16.0, 800.0, 600.0,
            0, false, &mut applied, &empty, &empty, Some(&normal)));
        assert!(std::sync::Arc::ptr_eq(&before, &node.style));
        assert!(applied.is_empty());
    }

    #[test]
    fn container_element_subject_text_inherits_color_and_variables_not_box_properties() {
        let mut owner = WebCore::new("div");
        owner.node_id = 1;
        owner.attributes.insert("class", "owner");
        owner.children.push(text());
        let before = owner.children[0].style.clone();
        // Match the normal rule's specificity so the later query really
        // changes the owner's color, rather than losing to .owner {color:blue}.
        let sheet = sheet("@container(min-width:100px){.owner{color:red}}");
        let mut prepared = PreparedContainerCascade::new(&sheet);
        let mut applied = HashMap::new();
        let empty = HashSet::new();
        let normal = prepared.prepare_normal_matches(&owner, &sheet, 800.0, 600.0,
            0, false, &empty, &empty, &applied).unwrap();
        assert!(normal.contains_key(&owner.node_id));
        assert!(!normal.contains_key(&owner.children[0].node_id));
        assert!(prepared.apply_with_normal_matches(&mut owner, &sheet,
            &[enclosing_container()], &[], 0, 1, 0, 1, 16.0, 800.0, 600.0,
            0, false, &mut applied, &empty, &empty, Some(&normal)));
        let after = &owner.children[0].style;
        assert_eq!(owner.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(after.text.color, Color::rgb(255, 0, 0));
        assert_eq!(after.custom_props.get("--tone").map(String::as_str), Some("red"));
        assert_eq!(after.box_.display, before.box_.display);
        assert_eq!(after.spacing.padding_left, before.spacing.padding_left);
        assert_eq!(after.border.border_left_width, before.border.border_left_width);
        assert_eq!(after.border.border_left_color, before.border.border_left_color);
        assert!(!applied.contains_key(&2));
    }

    #[test]
    fn container_element_subject_generated_pseudo_keeps_owner_computed_style_and_font() {
        let mut owner = WebCore::new("div");
        owner.node_id = 1;
        owner.attributes.insert("class", "owner");
        owner.children.push(text());
        let sheet = sheet(".owner::before{content:'Prefix';display:block;padding:4px;font-size:2cqw}");
        let mut prepared = PreparedContainerCascade::new(&sheet);
        let mut applied = HashMap::new();
        let empty = HashSet::new();
        prepared.apply_with_interaction(&mut owner, &sheet, &[enclosing_container()],
            &[], 0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false, &mut applied, &empty, &empty);
        let computed = owner.style.before_style.as_ref().unwrap();
        let pseudo = owner.children.iter().find(|child| child.tag == "::before").unwrap();
        assert_eq!(pseudo.style.box_.display, computed.box_.display);
        assert_eq!(pseudo.style.spacing.padding_left, CssLength::Px(4.0));
        assert_eq!(pseudo.style.font.font_size, CssLength::Px(4.0));
        assert!(!applied.contains_key(&pseudo.node_id));
        // Re-enter nonfresh settlement: the universal query must not recascade
        // this generated box as though it were an ordinary DOM element.
        let mut next = PreparedContainerCascade::new(&sheet);
        let mut next_applied = HashMap::new();
        next.apply_with_interaction(&mut owner, &sheet, &[enclosing_container()],
            &[], 0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false, &mut next_applied, &empty, &empty);
        let pseudo = owner.children.iter().find(|child| child.tag == "::before").unwrap();
        assert_eq!(pseudo.style.box_.display, Display::Block);
        assert_eq!(pseudo.style.spacing.padding_left, CssLength::Px(4.0));
        assert_eq!(pseudo.style.font.font_size, CssLength::Px(4.0));
        assert!(!next_applied.contains_key(&pseudo.node_id));
    }

    #[test]
    fn container_element_subject_nonfresh_hover_matches_cold_styles_and_geometry() {
        let html = r#"<style>
            body{margin:0}#panel{container-type:inline-size;width:240px}
            .owner{display:block}.owner:hover{background-color:red}
            @container(min-width:100px){*{display:block;padding:2px;border:1px solid;color:green;--tone:green}}
            </style><div id=panel><div id=owner class=owner>First<span>Second</span>Third</div></div>"#;
        fn snapshot(node: &WebCore, output: &mut Vec<(String, String, std::sync::Arc<ComputedStyle>, Rect)>) {
            output.push((node.tag.clone(), node.text.clone(), node.style.clone(), node.layout.border_rect));
            for child in &node.children { snapshot(child, output); }
        }
        let mut warm = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut warm, 800.0);
        let owner = warm.get_element_by_id("owner").unwrap();
        for hovered in [true, false, true] {
            warm.hovered_box = if hovered { owner } else { 0 };
            warm.hover_changed = true;
            engine.layout(&mut warm, 800.0);
            let mut cold = crate::parse_html(html);
            cold.hovered_box = if hovered { cold.get_element_by_id("owner").unwrap() } else { 0 };
            crate::layout::LayoutEngine::new().layout(&mut cold, 800.0);
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            snapshot(&warm.root, &mut actual);
            snapshot(&cold.root, &mut expected);
            assert_eq!(actual, expected, "hovered={hovered}");
        }
    }
}

#[cfg(test)]
mod media_table_tests {
    use std::cell::Cell;
    thread_local! { static BUILDS: Cell<usize> = const { Cell::new(0) }; }
    pub(super) fn record_build() { BUILDS.with(|builds| builds.set(builds.get() + 1)); }

    /// The container cascade reads each rule's `@media` truth from one table
    /// per stylesheet and viewport: condition texts are evaluated a bounded
    /// number of times per pass, not once per element and candidate rule
    /// (ynet.co.il spent 4.5 s re-parsing them in container convergence).
    #[test]
    fn container_cascade_evaluates_media_conditions_once_per_pass() {
        let (elements, conditions) = (200, 40);
        // The same page with and without a size container: the difference is
        // what the container cascade evaluated.
        let evaluate = |container: bool| {
            let mut css = String::new();
            if container {
                css.push_str(".box{container-type:inline-size}@container (min-width: 100px){div{outline:1px solid}}");
            }
            for index in 0..conditions {
                css.push_str(&format!("@media (min-width: {}px){{div{{--m{index}:1}}}}", 10 + index));
            }
            let mut html = format!("<style>{css}</style><div class=box>");
            for index in 0..elements { html.push_str(&format!("<div>item {index}</div>")); }
            html.push_str("</div>");
            let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(&html), 800.0, 600.0);
            crate::css::media_query::evaluation_counts::take();
            BUILDS.with(|builds| builds.set(0));
            frame.update_frame();
            frame.update_frame();
            (crate::css::media_query::evaluation_counts::take(), BUILDS.with(Cell::get))
        };
        let (base, _) = evaluate(false);
        let (with_container, builds) = evaluate(true);
        assert!(builds >= 1, "the container cascade ran and built its media table");
        // One table per stylesheet and viewport evaluates each distinct
        // condition once; per element and candidate it was
        // `elements * conditions` (8000).
        let container = with_container.saturating_sub(base);
        eprintln!("media evaluations: {base} without a container, {with_container} with one ({builds} tables)");
        // The document cascade (serial below 1000 rules) reads a table too.
        assert!(base <= conditions * 4, "the document cascade made {base} media evaluations");
        assert!(container <= conditions * 4,
            "the container cascade made {container} media evaluations ({with_container} - {base}) for \
             {elements} elements x {conditions} conditions ({builds} tables)");
    }
}

#[cfg(test)]
mod shadow_media_table_tests {
    /// Shadow trees match against their own scoped sheets; each sheet's
    /// `@media` truth is one table per pass, not a parse per element.
    #[test]
    fn shadow_hosts_evaluate_their_media_conditions_once_per_sheet() {
        let (hosts, children, conditions) = (20, 20, 10);
        let mut rules = String::new();
        for index in 0..conditions {
            rules.push_str(&format!("@media (min-width: {}px){{p{{--m{index}:1}}}}", 10 + index));
        }
        let mut html = String::new();
        for _ in 0..hosts {
            html.push_str(&format!("<div><template shadowrootmode=open><style>{rules}</style>"));
            for index in 0..children { html.push_str(&format!("<p>shadow {index}</p>")); }
            html.push_str("</template></div>");
        }
        let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(&html), 800.0, 600.0);
        crate::css::media_query::evaluation_counts::take();
        frame.update_frame();
        frame.update_frame();
        let evaluated = crate::css::media_query::evaluation_counts::take();
        // One table per scoped sheet per pass (a few passes); per element it
        // would be `hosts * children * conditions` (4000) per pass.
        assert!(evaluated <= hosts * conditions * 4,
            "{evaluated} media evaluations for {hosts} shadow hosts x {children} children x {conditions} conditions");
    }
}

#[cfg(test)]
mod discarded_work_tests {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        static REFERENCE: Cell<bool> = const { Cell::new(false) };
        // Entry copies, discarded leaf entry copies, owned normalized tags,
        // canonical inner visits, convergence apply invocations.
        static WORK: Cell<[usize; 5]> = const { Cell::new([0; 5]) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
    pub(super) fn record(index: usize) { WORK.with(|work| { let mut w = work.get(); w[index] += 1; work.set(w); }); }
    struct Scope(bool, [usize; 5]);
    impl Scope {
        fn enter(reference: bool) -> Self {
            Self(REFERENCE.with(|flag| flag.replace(reference)), WORK.with(|work| work.replace([0; 5])))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) { REFERENCE.with(|flag| flag.set(self.0)); WORK.with(|work| work.set(self.1)); }
    }
    fn compare(a: &WebCore, b: &WebCore) {
        assert_eq!((&a.tag, &a.text, &a.style), (&b.tag, &b.text, &b.style));
        if !matches!(a.tag.as_str(), "::before" | "::after" | "::marker") { assert_eq!(a.node_id, b.node_id); }
        let numeric = |node: &WebCore| {
            let l = &node.layout;
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect, l.box_fragments.clone(),
                [l.baseline, l.scroll_width, l.scroll_height, l.scroll_left, l.scroll_top].map(f32::to_bits),
                l.line_cache.iter().map(|line| (line.text_start, line.text_length,
                    [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                        line.extra_space_per_word, line.text_x_offset].map(f32::to_bits), line.word_justify_from,
                    line.char_x.iter().copied().map(f32::to_bits).collect::<Vec<_>>())).collect::<Vec<_>>())
        };
        assert_eq!(numeric(a), numeric(b), "geometry {}", a.tag);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
    }
    #[test]
    fn container_discarded_work_leaf_entries_zero_copies_same_node_visits() {
        let mut seed = WebCore::new("div"); seed.node_id = 1;
        seed.children = (0..128).map(|i| {
            let mut leaf = WebCore::new("div"); leaf.node_id = i + 2;
            std::sync::Arc::make_mut(&mut leaf.style).container_name = "leaf-owner".into(); leaf
        }).collect();
        let run = |reference| {
            let _scope = Scope::enter(reference); let mut root = seed.clone();
            let changed = apply_container_cascade_tree(&mut root, &Stylesheet::default(),
                &[], &[], 0, 1, 0, 1, 16.0, 640.0, 480.0, 0, false);
            (root, changed, WORK.with(Cell::get))
        };
        let old = run(true); let actual = run(false);
        compare(&actual.0, &old.0); assert_eq!(actual.1, old.1);
        assert_eq!(old.2, [129, 128, 0, 129, 1]);
        assert_eq!(actual.2, [1, 0, 0, 129, 1]);
    }
    #[test]
    fn container_discarded_work_type_tag_ownership_and_positions_exact() {
        let tags = ["div", "SPAN", "linearGradient", "é", "ÉA", "#text", "", "div"];
        let run = |reference| {
            let _scope = Scope::enter(reference);
            let tags: Vec<_> = tags.iter().map(|tag| container_child_type_tag(tag)).collect();
            let mut running: HashMap<&str, usize> = HashMap::new();
            let positions: Vec<_> = tags.iter().map(|tag| {
                let n = running.entry(tag.as_ref()).or_default(); let before = *n; *n += 1; before
            }).collect();
            let totals: Vec<_> = tags.iter().map(|tag| running[tag.as_ref()]).collect();
            (tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>(), positions, totals, WORK.with(Cell::get)[2])
        };
        let old = run(true); let actual = run(false);
        assert_eq!((&actual.0, &actual.1, &actual.2), (&old.0, &old.1, &old.2));
        assert_eq!(old.3, 7); assert_eq!(actual.3, 3);
        assert_eq!(actual.1, vec![0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(actual.2, vec![2, 1, 1, 1, 1, 1, 1, 2]);
    }
    #[test]
    fn container_discarded_work_convergence_inheritance_units_resize_styles_pixels() {
        let source = "<!doctype html><style>@property --gap{syntax:'<length>';inherits:true;initial-value:2px}\
            html{scrollbar-width:none;font-size:16px}body{margin:0;background:white;font-family:'Rune Cache Fixture'}\
            #panel{container-type:size;container-name:panel;width:100%;height:260px}\
            #scope{--gap:2px}.item{font-size:3cqw;line-height:1.2;padding:var(--gap);background:#ddeeff}\
            .item::before{content:'Prefix ';font-size:2cqw}.item:nth-of-type(2n){border-left:2px solid}\
            #nested{container-type:inline-size;container-name:nested;width:80%}.vertical{writing-mode:vertical-rl}\
            @container panel (min-width:300px){#scope{--gap:5px}.item{margin-left:1cqw;color:#234}}\
            @container nested (min-width:100px){.item{padding-right:3px}}\
            </style><div id=panel><section id=scope><div class=item>One</div><div class=item>Two</div>\
            <section id=nested><div class=item>Nested</div><div class='item vertical'>Vertical</div></section>\
            <div style='display:contents'><div class=item>Contents</div></div><span>Text inheritance</span><i></i></section></div>";
        let seed = crate::parse_html(source);
        for scale in [1.0, 2.0] { for tiles in [false, true] {
            let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
            renderer.use_tiles = tiles;
            let mut run = |reference| {
                let _scope = Scope::enter(reference); let mut doc = seed.clone();
                crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
                let mut engine = crate::layout::LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
                engine.viewport_h = 400.0; engine.scale = scale;
                let mut results = Vec::new();
                for (pass, width) in [360.0, 240.0, 360.0, 360.0].into_iter().enumerate() {
                    if pass == 3 {
                        let scope = doc.get_element_by_id("scope").unwrap();
                        doc.set_style_property(scope, "--gap", "7px");
                        doc.set_style_property(scope, "font-size", "19px");
                        let nested = doc.get_element_by_id("nested").unwrap(); doc.set_style_property(nested, "width", "90%");
                    }
                    engine.invalidate_cascade(); engine.layout(&mut doc, width);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                    results.push((doc.root.clone(), pixels.data().to_vec()));
                }
                (results, WORK.with(Cell::get))
            };
            let old = run(true); let actual = run(false);
            assert!(old.1[1] > 0); assert_eq!(actual.1[1], 0);
            assert_eq!(old.1[0] - actual.1[0], old.1[1]);
            assert!(old.1[2] > actual.1[2], "normalized sibling tags must avoid owned copies");
            assert_eq!(actual.1[3..], old.1[3..], "all node visits and convergence passes preserved");
            for (pass, (a, b)) in actual.0.iter().zip(&old.0).enumerate() {
                compare(&a.0, &b.0);
                assert!(a.1 == b.1, "exact pixels pass{pass}/DPR{scale}/tiles{tiles} first pixel {:?}",
                    a.1.chunks_exact(4).zip(b.1.chunks_exact(4)).position(|(a, b)| a != b));
            }
        } }
    }
}

#[cfg(test)]
mod flex_style_query_tests {
    use super::*;
    use super::query_match_cache_tests::preparation_snapshot;
    use super::super::properties::PropertyId;

    fn with_linear_container_siblings<T>(linear: bool, run: impl FnOnce() -> T) -> (T, [usize; 4]) {
        struct Restore(bool, [usize; 4]);
        impl Drop for Restore {
            fn drop(&mut self) {
                LINEAR_CONTAINER_SIBLINGS.with(|flag| flag.set(self.0));
                CONTAINER_SIBLING_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(LINEAR_CONTAINER_SIBLINGS.with(|flag| flag.replace(linear)),
            CONTAINER_SIBLING_WORK.with(|work| work.replace([0; 4])));
        let result = run();
        (result, CONTAINER_SIBLING_WORK.with(|work| work.get()))
    }

    fn with_container_sibling_storage<T>(run: impl FnOnce() -> T) -> (T, [usize; 4]) {
        struct Restore([usize; 4]);
        impl Drop for Restore {
            fn drop(&mut self) { CONTAINER_SIBLING_STORAGE.with(|storage| storage.set(self.0)); }
        }
        let _restore = Restore(CONTAINER_SIBLING_STORAGE.with(|storage| storage.replace([0; 4])));
        let result = run();
        (result, CONTAINER_SIBLING_STORAGE.with(|storage| storage.get()))
    }

    #[test]
    fn container_sibling_index_tiny_rows_zero_capacity_growth_and_exact_fallback() {
        let mut node = WebCore::new("SPAN");
        node.node_id = 0;
        let singleton = [SiblingInfo::from_node(&node)];
        let before_comparisons = CONTAINER_SIBLING_TINY_COMPARISONS.with(|count| count.get());
        let (_, storage) = with_container_sibling_storage(|| {
            for row in [&[][..], &singleton[..]] {
                for wrappers in [false, true] {
                    let index = ContainerSiblingIndex::new(row, wrappers);
                    assert!(index.is_none());
                    for _ in 0..32 {
                        for id in [0, 999] {
                            for fallback in [0, 1, 7] {
                                let actual = container_sibling_position(row, index.as_ref(), id, fallback);
                                assert_eq!(actual, row.iter().position(|node| node.node_id == id).unwrap_or(fallback));
                                // HTML expanded names fold ASCII case, as of-type matching does.
                                for tag in ["SPAN", "span", "missing"] {
                                    assert_eq!(container_sibling_type_positions(row, index.as_ref(), tag, actual),
                                        (row[..actual.min(row.len())].iter().filter(|node| node.tag.eq_ignore_ascii_case(tag)).count(),
                                            row.iter().filter(|node| node.tag.eq_ignore_ascii_case(tag)).count()));
                                }
                            }
                        }
                    }
                }
            }
        });
        assert_eq!(storage, [0; 4], "tiny construction and lookup must allocate no index storage");
        let comparisons = CONTAINER_SIBLING_TINY_COMPARISONS.with(|count| count.get()) - before_comparisons;
        assert!(comparisons > 0, "allocation-free singleton fallback still performs actual predicate comparisons");
    }

    #[test]
    fn container_sibling_index_plain_rows_zero_tag_storage_growth() {
        let row: Vec<_> = (0..128).map(|id| {
            let mut node = WebCore::new(if id % 2 == 0 { "div" } else { "span" });
            node.node_id = id;
            SiblingInfo::from_node(&node)
        }).collect();
        let (_, storage) = with_container_sibling_storage(|| {
            let index = ContainerSiblingIndex::new(&row, false).unwrap();
            assert!(index.tags.is_none());
            let constructed = CONTAINER_SIBLING_STORAGE.with(|storage| storage.get());
            for _ in 0..16 {
                for (position, node) in row.iter().enumerate() {
                    assert_eq!(container_sibling_position(&row, Some(&index), node.node_id, 999), position);
                }
            }
            assert_eq!(CONTAINER_SIBLING_STORAGE.with(|storage| storage.get()), constructed,
                "lookups must not grow storage");
        });
        assert!(storage[0] > 0, "wide plain row must actually build the ID map");
        assert_eq!(&storage[1..], &[0, 0, 0], "plain rows must not build tag storage");
    }

    #[test]
    fn container_sibling_index_wrapper_row_builds_tag_storage_once() {
        let mut parent = WebCore::new("div");
        for id in 0..128 {
            let mut child = WebCore::new(if id % 2 == 0 { "div" } else { "span" });
            child.node_id = id;
            for tag in ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"] {
                let mut wrapper = WebCore::new(tag);
                wrapper.children.push(child);
                child = wrapper;
            }
            parent.children.push(child);
        }
        let mut row = Vec::new();
        collect_matching_children(&parent, &mut row);
        assert_eq!(row.len(), 128);
        let (_, storage) = with_container_sibling_storage(|| {
            let index = ContainerSiblingIndex::new(&row, parent.children.iter().any(is_matching_fragment)).unwrap();
            let constructed = CONTAINER_SIBLING_STORAGE.with(|storage| storage.get());
            for _ in 0..16 {
                for (position, node) in row.iter().enumerate() {
                    assert_eq!(container_sibling_position(&row, Some(&index), node.node_id, 999), position);
                    assert_eq!(container_sibling_type_positions(&row, Some(&index), &node.tag, position), (position / 2, 64));
                }
            }
            assert_eq!(CONTAINER_SIBLING_STORAGE.with(|storage| storage.get()), constructed,
                "nested-wrapper lookups must reuse storage without capacity growth");
        });
        assert!(storage[..3].iter().all(|growth| *growth > 0));
        assert_eq!(storage[3], 1, "one tag index per owning row, not per wrapper depth");
    }

    #[test]
    fn container_sibling_index_first_ids_exact_tags_and_missing_fallbacks() {
        let mut row = Vec::new();
        for (id, tag) in [(0, "div"), (7, "SPAN"), (7, "span"), (0, "span"),
            (9, "::before"), (10, "div"), (11, "#text")] {
            let mut node = WebCore::new(tag);
            node.tag = tag.into();
            node.node_id = id;
            row.push(SiblingInfo::from_node(&node));
        }
        let indexed = ContainerSiblingIndex::new(&row, true).unwrap();
        for id in [0, 7, 9, 10, 11, 999] {
            for fallback in [0, 3, row.len(), row.len() + 5] {
                let actual = container_sibling_position(&row, Some(&indexed), id, fallback);
                let expected = container_sibling_position(&row, None, id, fallback);
                assert_eq!(actual, expected, "id={id} fallback={fallback}");
                for tag in ["div", "SPAN", "span", "::before", "#text", "missing"] {
                    assert_eq!(container_sibling_type_positions(&row, Some(&indexed), tag, actual),
                        container_sibling_type_positions(&row, None, tag, expected), "tag={tag}");
                }
            }
        }
        assert!(ContainerSiblingIndex::new(&[], true).is_none());
    }

    #[test]
    fn container_sibling_index_strict_wide_row_work_bound() {
        for size in [64usize, 256, 1024] {
            let row: Vec<_> = (0..size).map(|position| {
                let mut node = WebCore::new(if position % 2 == 0 { "div" } else { "SPAN" });
                node.tag = if position % 2 == 0 { "div" } else { "SPAN" }.into();
                node.node_id = position as u32;
                SiblingInfo::from_node(&node)
            }).collect();
            let run = |linear| with_linear_container_siblings(linear, || {
                let index = ContainerSiblingIndex::new(&row, true);
                row.iter().map(|node| {
                    let position = container_sibling_position(&row, index.as_ref(), node.node_id, size + 1);
                    (position, container_sibling_type_positions(&row, index.as_ref(), &node.tag, position))
                }).collect::<Vec<_>>()
            });
            let (actual, work) = run(false);
            let (expected, linear) = run(true);
            assert_eq!(actual, expected);
            assert_eq!(work[0], size, "one index visit per existing row entry");
            assert_eq!(work[1], size * 2);
            assert!(work[2] <= size * (size.ilog2() as usize + 1));
            assert_eq!(work[3], 0, "indexed lookup must never scan the row");
            assert!(linear[3] >= size * size, "forced old path demonstrates quadratic row work");
        }
    }

    #[test]
    fn container_sibling_index_wrapped_cq_transitions_geometry_pixels_dpr_1_2() {
        fn exact_snapshot(a: &WebCore, b: &WebCore, phase: usize, scale: f32) {
            let id = a.node_id;
            assert_eq!((a.node_id, &a.tag, &a.text, &a.attributes),
                (b.node_id, &b.tag, &b.text, &b.attributes), "identity phase={phase} node={id} DPR={scale}");
            assert!(a.style == b.style, "semantic style mismatch phase={phase} node={id} tag={} DPR={scale}", a.tag);
            let rect = |r: Rect| [r.x, r.y, r.w, r.h].map(f32::to_bits);
            for (field, a, b) in [
                ("content", a.layout.content_rect, b.layout.content_rect),
                ("padding", a.layout.padding_rect, b.layout.padding_rect),
                ("border", a.layout.border_rect, b.layout.border_rect),
                ("margin", a.layout.margin_rect, b.layout.margin_rect),
            ] { assert_eq!(rect(a), rect(b), "{field} phase={phase} node={id} DPR={scale}"); }
            assert_eq!([a.layout.baseline, a.layout.scroll_width, a.layout.scroll_height].map(f32::to_bits),
                [b.layout.baseline, b.layout.scroll_width, b.layout.scroll_height].map(f32::to_bits),
                "metrics phase={phase} node={id} DPR={scale}");
            assert_eq!((a.layout.layout_dirty, a.layout.paint_dirty, a.children.len()),
                (b.layout.layout_dirty, b.layout.paint_dirty, b.children.len()),
                "dirty/topology phase={phase} node={id} DPR={scale}");
            assert_eq!(a.layout.box_fragments.len(), b.layout.box_fragments.len(), "fragments node={id}");
            for (index, (a, b)) in a.layout.box_fragments.iter().zip(&b.layout.box_fragments).enumerate() {
                assert_eq!(rect(*a), rect(*b), "fragment phase={phase} node={id} index={index} DPR={scale}");
            }
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len(), "lines node={id}");
            for (index, (a, b)) in a.layout.line_cache.iter().zip(&b.layout.line_cache).enumerate() {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length), "line text node={id} index={index}");
                assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent, a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                    [b.x, b.y, b.width, b.height, b.ascent, b.descent, b.extra_space_per_word, b.text_x_offset].map(f32::to_bits),
                    "line metrics phase={phase} node={id} index={index} DPR={scale}");
                assert_eq!(a.word_justify_from, b.word_justify_from);
                assert_eq!(a.char_x.len(), b.char_x.len(), "char count node={id} index={index}");
                for (offset, (a, b)) in a.char_x.iter().zip(&b.char_x).enumerate() {
                    assert_eq!(a.to_bits(), b.to_bits(), "char position node={id} line={index} offset={offset}");
                }
                assert_eq!(a.visual_segments.len(), b.visual_segments.len(), "segments node={id} index={index}");
                for (a, b) in a.visual_segments.iter().zip(&b.visual_segments) {
                    assert_eq!((a.logical_start, a.length, a.level, a.x.to_bits(), a.width.to_bits()),
                        (b.logical_start, b.length, b.level, b.x.to_bits(), b.width.to_bits()), "bidi segment node={id} line={index}");
                }
            }
            for (a, b) in a.children.iter().zip(&b.children) { exact_snapshot(a, b, phase, scale); }
        }
        let mut html = String::from("<style>body{margin:0;background:white}#panel{container-type:inline-size;width:240px}.row{display:block;width:30px;height:8px;padding-left:var(--gap,1px);background:blue}.row::before{content:'';display:block;width:3px;height:2px;background:purple}@container(min-width:300px){.row{--gap:4px}.row:nth-child(2n){padding-left:7px}.row:nth-of-type(2n){background:red}.row+.row{border-top:1px solid green}.row::before{width:8px}}</style><section id=panel>");
        for index in 0..64 {
            let tag = if index % 2 == 0 { "div" } else { "span" };
            html.push_str(&format!("<{tag} class=row id=r{index}></{tag}>"));
        }
        html.push_str("</section>");
        for scale in [1.0, 2.0] {
            let mut source = crate::parse_html(&html);
            let panel = source.get_element_by_id("panel").unwrap();
            {
                let owner = source.find_webcore_mut(panel).unwrap();
                let tags = ["anonymous-block", "anonymous-table", "anonymous-table-row", "anonymous-table-cell"];
                for (index, mut child) in std::mem::take(&mut owner.children).into_iter().enumerate() {
                    for depth in 0..2 {
                        let mut wrapper = WebCore::new(tags[(index + depth) % tags.len()]);
                        wrapper.children.push(child);
                        child = wrapper;
                    }
                    owner.children.push(child);
                }
            }
            let run = |linear| with_linear_container_siblings(linear, || {
                let mut doc = source.clone();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 400.0, 0, false, &empty, &empty, &applied);
                let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                let mut turns = Vec::new();
                for width in [240.0, 480.0, 240.0] {
                    doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, normal.as_ref());
                    let active = width >= 300.0;
                    let first = crate::dom::query_selector(&doc.root, "#r0").unwrap();
                    let second = crate::dom::query_selector(&doc.root, "#r1").unwrap();
                    let second_div = crate::dom::query_selector(&doc.root, "#r2").unwrap();
                    assert_eq!(first.style.spacing.padding_left, CssLength::Px(if active { 4.0 } else { 1.0 }),
                        "custom-property query transition active={active} linear={linear} DPR={scale}");
                    assert_eq!(second.style.spacing.padding_left, CssLength::Px(if active { 7.0 } else { 1.0 }),
                        "nth-child query transition active={active} linear={linear} DPR={scale}");
                    assert_eq!(second_div.style.background.background_color,
                        if active { Color::rgb(255, 0, 0) } else { Color::rgb(0, 0, 255) },
                        "nth-of-type query transition active={active} linear={linear} DPR={scale}");
                    let snapshot = doc.root.clone();
                    engine.layout_no_cascade(&mut doc, 600.0);
                    doc.style_dirty = false;
                    renderer.invalidate_display_list();
                    let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    let mut geometry = Vec::new();
                    fn collect(node: &WebCore, out: &mut Vec<(String, Rect, Rect)>) {
                        out.push((node.tag.clone(), node.layout.content_rect, node.layout.border_rect));
                        for child in &node.children { collect(child, out); }
                    }
                    collect(&doc.root, &mut geometry);
                    turns.push((changed, prepared.geometry_changed(), snapshot, geometry, pixels.data().to_vec()));
                }
                assert!(turns[0].4 != turns[1].4,
                    "active query must change actual pixels linear={linear} DPR={scale}");
                assert!(turns[0].4 == turns[2].4,
                    "return to inactive query must restore exact pixels linear={linear} DPR={scale}");
                turns
            });
            let (actual, work) = run(false);
            let (expected, linear) = run(true);
            assert_eq!(actual.len(), expected.len(), "phase count DPR={scale}");
            for (phase, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!((actual.0, actual.1), (expected.0, expected.1),
                    "change flags phase={phase} DPR={scale}");
                exact_snapshot(&actual.2, &expected.2, phase, scale);
                assert_eq!(actual.3.len(), expected.3.len(), "geometry count phase={phase} DPR={scale}");
                for (node, (actual, expected)) in actual.3.iter().zip(&expected.3).enumerate() {
                    assert_eq!(actual, expected, "geometry phase={phase} node={node} DPR={scale}");
                }
                assert_eq!(actual.4.len(), expected.4.len(), "pixel length phase={phase} DPR={scale}");
                let first = actual.4.iter().zip(&expected.4).position(|(a, b)| a != b);
                assert!(first.is_none(), "pixel mismatch phase={phase} DPR={scale} first_byte={first:?} actual={:?} expected={:?}",
                    first.map(|byte| &actual.4[byte / 4 * 4..byte / 4 * 4 + 4]),
                    first.map(|byte| &expected.4[byte / 4 * 4..byte / 4 * 4 + 4]));
            }
            assert!(work[0] >= 64 && work[1] >= 128, "wrapped wide row must exercise index construction and reuse");
            assert_eq!(work[3], 0);
            assert!(linear[3] > 4096, "forced linear traversal must exercise the wide logical row");
        }
    }

    fn with_font_rule_membership<T>(legacy: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { LEGACY_FONT_RULE_MEMBERSHIP.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(LEGACY_FONT_RULE_MEMBERSHIP.with(|flag| flag.replace(legacy)));
        run()
    }

    fn with_container_candidate_cache<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { CACHE_CONTAINER_CANDIDATES.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(CACHE_CONTAINER_CANDIDATES.with(|flag| flag.replace(enabled)));
        run()
    }

    fn with_effective_candidate_ids<T>(enabled: bool, collision: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                EFFECTIVE_CONTAINER_IDS.with(|flag| flag.set(self.0));
                CONTAINER_CANDIDATE_FORCE_COLLISION.with(|flag| flag.set(self.1));
            }
        }
        let _restore = Restore(EFFECTIVE_CONTAINER_IDS.with(|flag| flag.replace(enabled)),
            CONTAINER_CANDIDATE_FORCE_COLLISION.with(|flag| flag.replace(collision)));
        run()
    }

    #[test]
    fn effective_id_candidate_key_strict_collections_index_transitions_and_collisions() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            div[id] { color:red } .a { font-size:var(--size) }
            #indexed { color:blue } #second { color:green }
            :is([id],.other):not(.excluded) { background:white }
            div:has([data-mark]) + div { border:1px solid }
            @container(min-width:200px) { .a { height:12px } #indexed { padding:3px } }
        "#);
        sheet.rebuild_index();
        let mut node = WebCore::new("div");
        node.attributes.insert("class", "a a");
        let mut run = |effective| with_effective_candidate_ids(effective, true, || {
            let mut cache = ContainerCandidateCache::default();
            CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.set(0));
            for index in 0..128 {
                node.attributes.insert("id", format!("unindexed-{index}"));
                assert_eq!(sheet.candidate_index_id(node.attributes.get("id").map(String::as_str)), None);
                let mut expected = Vec::new();
                sheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
                    "a a".split_ascii_whitespace(), &mut expected);
                let mut actual = Vec::new();
                cache.fill(&node, &sheet, &mut actual);
                assert_eq!(actual, expected);
                for font in [false, true] {
                    let mut sorted = expected.clone();
                    sort_container_candidates(&mut sorted, &sheet, font);
                    cache.fill_sorted(&node, &sheet, &mut actual, font);
                    assert_eq!(actual, sorted);
                }
            }
            let initial = CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.get());
            for id in [Some("indexed"), Some("second"), Some("indexed"), None, Some("unindexed-new")] {
                if let Some(id) = id { node.attributes.insert("id", id); }
                else { node.attributes.remove("id"); }
                let mut expected = Vec::new();
                sheet.candidate_rules(&node.tag, id, "a a".split_ascii_whitespace(), &mut expected);
                let mut actual = Vec::new();
                cache.fill(&node, &sheet, &mut actual);
                assert_eq!(actual, expected, "ID transition {id:?}");
            }
            // Same hash, different tag/classes must never authenticate a hit.
            node.tag = "section".into();
            node.attributes.insert("class", "other");
            let mut expected = Vec::new();
            sheet.candidate_rules("section", Some("unindexed-new"), ["other"], &mut expected);
            let mut actual = Vec::new();
            cache.fill(&node, &sheet, &mut actual);
            assert_eq!(actual, expected);
            assert_eq!(cache.buckets.len(), 1);
            let final_count = CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.get());
            node.tag = "div".into();
            node.attributes.insert("class", "a a");
            (initial, final_count, cache.entries)
        });
        let actual = run(true);
        let expected = run(false);
        assert_eq!(actual, (1, 4, 4));
        assert_eq!(expected, (128, 133, 133));
    }

    #[test]
    fn effective_id_candidate_key_fresh_source_rebuild_observes_new_id_bucket() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".row{color:red}");
        sheet.rebuild_index();
        let mut node = WebCore::new("div");
        node.attributes.insert("id", "new-id");
        node.attributes.insert("class", "row");
        assert_eq!(sheet.candidate_index_id(Some("new-id")), None);
        let mut old = ContainerCandidateCache::default();
        let mut previous = Vec::new();
        old.fill(&node, &sheet, &mut previous);
        let unchanged = sheet.clone();
        sheet.parse_and_add_author("#new-id{color:blue}");
        sheet.rebuild_index();
        assert_eq!(sheet.candidate_index_id(Some("new-id")), Some("new-id"));
        assert_eq!(unchanged.candidate_index_id(Some("new-id")), None);
        let fresh = PreparedContainerCascade::new(&sheet);
        let mut actual = Vec::new();
        fresh.candidate_cache.borrow_mut().fill(&node, &sheet, &mut actual);
        let mut expected = Vec::new();
        sheet.candidate_rules("div", Some("new-id"), ["row"], &mut expected);
        assert_eq!(actual, expected);
        assert!(actual.len() > previous.len());
        old.fill(&node, &unchanged, &mut actual);
        assert_eq!(actual, previous, "retained sheet and cache remain unchanged");
    }

    #[test]
    fn effective_id_candidate_key_all_slots_styles_geometry_and_pixels_exact() {
        let mut source = String::from(r#"<style>
            body{margin:0;font:14px/18px sans-serif}
            #panel{container-type:inline-size;width:180px;--size:12px}
            .row{font-size:var(--size)} .row[id]{color:#234}
            .row[id='neutral-0']{color:#753}
            .row:is([id],.never):not(.excluded){border-bottom:1px solid}
            .row:has(.badge) + .row{background:#def}
            .row::before{content:'prefix ';color:inherit}
            .row::after{content:' tail'} .row::selection{background:#abc}
            @container(min-width:300px){.owner{--size:18px}.row[id]{padding-left:5px}
                .row:has(.badge){border-top:2px solid} .row[id='neutral-0']{color:blue}}
            </style><main id=panel><section class=owner>"#);
        for index in 0..128 {
            source.push_str(&format!("<div class=row id=neutral-{index}><span class=badge id=badge-{index}>Neutral text</span></div>"));
        }
        source.push_str("</section></main>");
        for scale in [1.0, 2.0] {
            let run = |effective| with_effective_candidate_ids(effective, false, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 600.0);
                let panel = doc.get_element_by_id("panel").unwrap();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                prepared.mark_fresh_base_cascade();
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.set(0));
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 400.0, 0, false, &empty, &empty, &applied).unwrap();
                let mut turns = Vec::new();
                for width in [180.0, 480.0, 180.0] {
                    doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, Some(&normal));
                    let mut snapshot = Vec::new();
                    preparation_snapshot(&doc.root, &mut snapshot);
                    turns.push((changed, prepared.geometry_changed(), snapshot));
                }
                let collections = CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.get());
                let first = doc.get_element_by_id("neutral-0").unwrap();
                let second = doc.get_element_by_id("neutral-1").unwrap();
                assert_ne!(doc.find_webcore(first).unwrap().style.text.color,
                    doc.find_webcore(second).unwrap().style.text.color,
                    "attribute selectors must still observe each raw ID");
                engine.layout_no_cascade(&mut doc, 600.0);
                let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (normal, turns, collections, pixels.data().to_vec())
            });
            let actual = run(true);
            let expected = run(false);
            assert_eq!(actual.0.len(), expected.0.len());
            for (id, sets) in &actual.0 { assert_normal_buckets_exact(sets, &expected.0[id], *id); }
            assert_eq!(actual.1, expected.1, "exact styles/geometry DPR={scale}");
            assert_eq!(actual.3, expected.3, "exact pixels DPR={scale}");
            assert!(actual.2 <= 16 && expected.2 >= 256 && actual.2 * 16 < expected.2,
                "canonical collections {} -> {}", expected.2, actual.2);
        }
    }

    fn with_sorted_candidate_variants<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { CACHE_CONTAINER_SORTED_VARIANTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(CACHE_CONTAINER_SORTED_VARIANTS.with(|flag| flag.replace(enabled)));
        run()
    }

    #[test]
    fn container_sorted_candidate_variants_preserve_order_duplicates_and_zero_repeat_sorts() {
        let doc = crate::parse_html("<style>.a{color:red}div{font-size:2cqw}@container(min-width:200px){.a{height:12px}}@container(max-width:300px){div{color:blue}}</style><div class=a></div>");
        let node = crate::dom::query_selector(&doc.root, "div").unwrap();
        let mut cache = ContainerCandidateCache::default();
        let mut raw = Vec::new();
        cache.fill(node, &doc.stylesheet, &mut raw);
        // Exercise the cache's ordered multiset contract even if the stylesheet
        // candidate collector happens to deduplicate this particular fixture.
        let entry = cache.buckets.values_mut().next().unwrap().first_mut().unwrap();
        entry.indices.reverse();
        entry.indices.push(entry.indices[0]);
        cache.indices += 1;
        raw = entry.indices.clone();
        for font in [false, true] {
            let mut expected = raw.clone();
            sort_container_candidates(&mut expected, &doc.stylesheet, font);
            CONTAINER_SORT_CALLS.with(|count| count.set(0));
            CONTAINER_SORTED_INDICES.with(|count| count.set(0));
            let mut actual = Vec::new();
            for _ in 0..64 {
                cache.fill_sorted(node, &doc.stylesheet, &mut actual, font);
                assert_eq!(actual, expected, "font candidates={font}");
            }
            assert_eq!(CONTAINER_SORT_CALLS.with(|count| count.get()), 1);
            assert_eq!(CONTAINER_SORTED_INDICES.with(|count| count.get()), expected.len());
            let retained = cache.indices;
            cache.fill(node, &doc.stylesheet, &mut actual);
            assert_eq!(actual, raw, "sorted variants must not overwrite raw candidates");
            assert_eq!(cache.indices, retained);
        }
    }

    #[test]
    fn container_sorted_candidate_variants_limits_keep_exact_direct_fallback() {
        let doc = crate::parse_html("<style>div{font-size:2cqw}@container(min-width:200px){div{height:12px}}</style><div></div>");
        let node = crate::dom::query_selector(&doc.root, "div").unwrap();
        for existing in [false, true] {
            for limit in 0..3 {
                let mut cache = ContainerCandidateCache::default();
                let mut raw = Vec::new();
                cache.fill(node, &doc.stylesheet, &mut raw);
                if !existing { cache = ContainerCandidateCache::default(); }
                match limit {
                    0 => cache.entries = ContainerCandidateCache::MAX_ENTRIES,
                    1 => cache.indices = ContainerCandidateCache::MAX_INDICES,
                    _ => cache.key_bytes = ContainerCandidateCache::MAX_KEY_BYTES,
                }
                for font in [false, true] {
                    let mut expected = raw.clone();
                    sort_container_candidates(&mut expected, &doc.stylesheet, font);
                    let mut actual = Vec::new();
                    CONTAINER_SORT_CALLS.with(|count| count.set(0));
                    for _ in 0..3 {
                        cache.fill_sorted(node, &doc.stylesheet, &mut actual, font);
                        assert_eq!(actual, expected);
                    }
                    if !existing || limit == 1 {
                        assert_eq!(CONTAINER_SORT_CALLS.with(|count| count.get()), 3);
                    }
                    assert!(cache.indices <= ContainerCandidateCache::MAX_INDICES);
                }
            }
        }
    }

    #[test]
    fn container_candidate_cache_exact_keys_full_indices_and_live_attribute_changes() {
        let doc = crate::parse_html("<style>.a{color:red}#one{font-size:var(--size)}section.b{font-size:2cqw}@container(min-width:200px){.a{--size:12px}.b{height:20px}}</style><div id=one class='a a b'></div>");
        let mut node = doc.find_webcore(doc.get_element_by_id("one").unwrap()).unwrap().clone();
        let prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let mut actual = Vec::new();
        for turn in 0..8 {
            if turn == 2 { node.attributes.insert("class", "b\ta"); }
            if turn == 4 { node.attributes.insert("id", "other"); }
            if turn == 6 { node.tag = "SECTION".into(); }
            let mut expected = Vec::new();
            doc.stylesheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
                node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(), &mut expected);
            prepared.candidate_cache.borrow_mut().fill(&node, &doc.stylesheet, &mut actual);
            assert_eq!(actual, expected, "turn={turn}");
            for font in [false, true] {
                let mut sorted_expected = expected.clone();
                sort_container_candidates(&mut sorted_expected, &doc.stylesheet, font);
                prepared.candidate_cache.borrow_mut().fill_sorted(
                    &node, &doc.stylesheet, &mut actual, font);
                assert_eq!(actual, sorted_expected, "turn={turn} font candidates={font}");
            }
        }
        assert_eq!(prepared.candidate_cache.borrow().entries, 4);
    }

    #[test]
    fn container_candidate_cache_bounds_keep_exact_uncached_candidates() {
        let doc = crate::parse_html("<style>div{font-size:var(--size)}@container(min-width:200px){div{height:12px}}</style><div></div>");
        let node = crate::dom::query_selector(&doc.root, "div").unwrap();
        let prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let mut expected = Vec::new();
        prepared.candidate_cache.borrow_mut().fill(node, &doc.stylesheet, &mut expected);
        for limit in 0..3 {
            let mut cache = ContainerCandidateCache::default();
            match limit {
                0 => cache.entries = ContainerCandidateCache::MAX_ENTRIES,
                1 => cache.indices = ContainerCandidateCache::MAX_INDICES,
                _ => cache.key_bytes = ContainerCandidateCache::MAX_KEY_BYTES,
            }
            let mut actual = Vec::new();
            for _ in 0..3 { cache.fill(node, &doc.stylesheet, &mut actual); assert_eq!(actual, expected); }
            assert!(cache.buckets.is_empty(), "limit={limit}");
        }
    }

    #[test]
    fn container_candidate_cache_canonical_threshold_parity_and_strict_collection_reduction() {
        let mut source = String::from("<style>body{margin:0}#panel{container-type:inline-size;width:180px;--size:12px}.row{font-size:var(--size)}.row:nth-child(2n){color:blue}.row::before{content:'prefix'}@container(min-width:300px){.owner{--size:18px}.row{padding-left:5px}}</style><main id=panel><section class=owner>");
        source.push_str(&"<div class=row><span>Neutral text</span></div>".repeat(128));
        source.push_str("</section></main>");
        for scale in [1.0, 2.0] {
        let run = |enabled| with_container_candidate_cache(enabled, || {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = crate::parse_html(&source);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 400.0;
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 600.0);
            let panel = doc.get_element_by_id("panel").unwrap();
            let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
            prepared.mark_fresh_base_cascade();
            let empty = HashSet::new();
            let mut applied = HashMap::new();
            CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.set(0));
            CONTAINER_SORT_CALLS.with(|count| count.set(0));
            let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                600.0, 400.0, 0, false, &empty, &empty, &applied).unwrap();
            let mut turns = Vec::new();
            for width in [180.0, 480.0, 180.0] {
                doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                    &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                    &mut applied, &empty, &empty, Some(&normal));
                let mut snapshot = Vec::new();
                preparation_snapshot(&doc.root, &mut snapshot);
                turns.push((changed, prepared.geometry_changed(), snapshot));
            }
            let collections = CONTAINER_CANDIDATE_COLLECTIONS.with(|count| count.get());
            let sorts = CONTAINER_SORT_CALLS.with(|count| count.get());
            engine.layout_no_cascade(&mut doc, 600.0);
            let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            (normal, turns, collections, pixels.data().to_vec(), sorts)
        });
        let actual = run(true);
        let expected = run(false);
        let old_sorted = with_sorted_candidate_variants(false, || run(true));
        assert_eq!(actual.0.len(), expected.0.len());
        for (id, sets) in &actual.0 { assert_normal_buckets_exact(sets, &expected.0[id], *id); }
        assert_eq!(actual.1, expected.1);
        assert_eq!(actual.3, expected.3, "exact pixels DPR={scale}");
        for (id, sets) in &actual.0 { assert_normal_buckets_exact(sets, &old_sorted.0[id], *id); }
        assert_eq!(actual.1, old_sorted.1, "old-sort styles/geometry DPR={scale}");
        assert_eq!(actual.3, old_sorted.3, "old-sort exact pixels DPR={scale}");
        assert!(actual.4 * 16 < old_sorted.4,
            "canonical sort calls {} -> {}", old_sorted.4, actual.4);
        assert!(actual.2 <= 16 && expected.2 >= 512 && actual.2 * 16 < expected.2,
            "indexed candidate collections {} -> {}", expected.2, actual.2);
        }
    }

    #[test]
    fn container_font_rule_membership_duplicate_empty_and_boundary_parity() {
        for (count, indices) in [(0, vec![]), (1, vec![0, 0]), (12, vec![0, 3, 3, 11, 0])] {
            let oracle: HashSet<_> = indices.iter().copied().collect();
            let membership = FontRuleMembership::new(count, indices);
            for index in (0..count + 2).chain([usize::MAX]) {
                assert_eq!(membership.contains(&index), oracle.contains(&index), "count={count} index={index}");
            }
        }
    }

    #[test]
    fn container_font_rule_membership_one_indexed_lookup_independent_of_rule_count() {
        for rule_count in [1, 4096, 65536] {
            let indices: Vec<_> = (0..rule_count).step_by(3).chain([0, 0]).collect();
            let oracle: HashSet<_> = indices.iter().copied().collect();
            let membership = FontRuleMembership::new(rule_count, indices);
            FONT_RULE_INDEX_LOOKUPS.with(|count| count.set(0));
            let queries = [0, rule_count / 2, rule_count - 1, rule_count, usize::MAX];
            for _ in 0..64 {
                for index in queries {
                    assert_eq!(membership.contains(&index), oracle.contains(&index));
                }
            }
            assert_eq!(FONT_RULE_INDEX_LOOKUPS.with(|count| count.get()), 64 * queries.len(),
                "one indexed read per query, rule_count={rule_count}");
        }
    }

    /// Verdicts reused across scopes by the values of the variables a rule
    /// mentions equal a fresh resolution for every scope, including values
    /// that switch between container and absolute units.
    #[test]
    fn container_font_verdicts_keyed_by_variable_values_match_fresh_resolution() {
        let doc = crate::parse_html("<style>.f{font-size:var(--s, 1px);color:var(--c)}\
            .g{font-size:calc(var(--s) + 1px)}</style><div class=f></div>");
        let rules: Vec<_> = doc.stylesheet.rules.iter().enumerate()
            .filter(|(_, rule)| rule_has_variable_font(rule)).collect();
        assert_eq!(rules.len(), 2);
        let scope = |pairs: &[(&str, &str)]| std::sync::Arc::new(pairs.iter()
            .map(|(name, value)| (name.to_string(), value.to_string())).collect::<crate::types::var_map::VarMap>());
        let scopes = [
            scope(&[("--s", "10px")]), scope(&[("--s", "10cqi")]), scope(&[("--s", "10px"), ("--c", "red")]),
            scope(&[]), scope(&[("--s", "10cqi"), ("--c", "blue")]), scope(&[("--s", "var(--t)"), ("--t", "2cqw")]),
            scope(&[("--s", "var(--t)"), ("--t", "2px")]), scope(&[("--s", "10px")]),
        ];
        let mut dependencies = FontDependencies {
            rules: FontRuleMembership::new(doc.stylesheet.rules.len(), rules.iter().map(|(index, _)| *index)),
            resolved: HashMap::new(), by_variables: HashMap::new(),
        };
        let mut verdicts = Vec::new();
        for _ in 0..2 {
            for scope in &scopes {
                for (index, rule) in &rules {
                    let verdict = dependencies.resolves(*index, rule, scope);
                    assert_eq!(verdict, rule_resolves_container_font(rule, scope), "{scope:?}");
                    verdicts.push(verdict);
                }
            }
        }
        assert!(verdicts.contains(&true) && verdicts.contains(&false));
        assert!(dependencies.by_variables.values().all(|rule| rule.names == ["--s"]
            || rule.names == ["--s", "--c"]));
    }

    #[test]
    fn container_font_rule_membership_candidates_and_threshold_styles_match_hashset_oracle() {
        let source = r#"<style>
            #panel{container-type:inline-size;width:180px;--size:12px}
            .font{font-size:var(--size)}.units{font-size:2cqw}
            .important{font-size:var(--size)!important}
            .plain{color:blue}
            @container(min-width:300px){#owner{--size:18px}.font{font-size:3cqw}}
            </style><main id=panel><section id=owner><div class=font>Font</div>
            <div class=units>Units</div><div class=important>Important</div></section>
            <div class=plain>Unrelated</div></main>"#;
        for fresh in [false, true] {
            let run = |legacy| with_font_rule_membership(legacy, || {
                let mut doc = crate::parse_html(source);
                let panel = doc.get_element_by_id("panel").unwrap();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                if fresh { prepared.mark_fresh_base_cascade(); }
                for (index, rule) in doc.stylesheet.rules.iter().enumerate() {
                    assert_eq!(prepared.font_dependencies.rules.contains(&index),
                        rule_has_container_font(rule) || rule_has_variable_font(rule));
                }
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 400.0, 0, false, &empty, &empty, &applied).unwrap();
                let mut turns = Vec::new();
                for width in [180.0, 480.0, 180.0] {
                    doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, Some(&normal));
                    let mut snapshot = Vec::new();
                    preparation_snapshot(&doc.root, &mut snapshot);
                    turns.push((changed, prepared.geometry_changed(), snapshot));
                }
                (normal, turns)
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0.len(), expected.0.len());
            for (id, matches) in &actual.0 { assert_normal_buckets_exact(matches, &expected.0[id], *id); }
            assert_eq!(actual.1, expected.1, "fresh-base={fresh}");
        }
    }

    fn with_candidate_filter<T>(enabled: bool, run: impl FnOnce() -> T) -> (T, usize) {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                FILTER_CONTAINER_CANDIDATES.with(|flag| flag.set(self.0));
                CONTAINER_SORTED_INDICES.with(|count| count.set(self.1));
            }
        }
        let _restore = Restore(FILTER_CONTAINER_CANDIDATES.with(|flag| flag.replace(enabled)),
            CONTAINER_SORTED_INDICES.with(|count| count.replace(0)));
        let result = run();
        (result, CONTAINER_SORTED_INDICES.with(|count| count.get()))
    }

    fn with_normal_subject_pruning<T>(enabled: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { PRUNE_NORMAL_SUBJECTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(PRUNE_NORMAL_SUBJECTS.with(|flag| flag.replace(enabled)));
        run()
    }

    fn assert_normal_buckets_exact(actual: &super::super::cascade::MatchSets,
        expected: &super::super::cascade::MatchSets, id: u32) {
        macro_rules! buckets {
            ($($field:ident),+) => { $(assert_eq!(actual.$field, expected.$field,
                "normal bucket {} subject {id}", stringify!($field));)+ };
        }
        buckets!(matched, hover_matched, active_matched, visited_matched, before_matched,
            after_matched, selection_matched, placeholder_matched, marker_matched,
            backdrop_matched, file_selector_button_matched, details_content_matched,
            spelling_error_matched, grammar_error_matched, first_line_matched, first_letter_matched);
    }

    #[test]
    fn container_normal_subject_pruning_fresh_threshold_scope_buckets_and_pixels_exact() {
        let unrelated = "<div class=unrelated><span>neutral</span></div>".repeat(128);
        let source = format!(r#"<style>
            body {{ margin:0;background:white;font:16px/20px sans-serif }}
            #panel {{ container-type:inline-size;width:240px }}
            [data-owner=yes] {{ --size:2px }}
            .child {{ width:var(--size);padding:1px;color:#234 }}
            .child::before {{ content:'prefix ';color:#753 }}
            .owner + .owner .child {{ border-left:1px solid }}
            .owner:has(.badge) > .child {{ background:#def }}
            .font {{ font-size:2cqw }}
            @container (min-width:300px) {{
                [data-owner=yes]:not(:is(.absent,.missing)) {{ --size:8px }}
                .functional:has(.badge) {{ --size:6px }}
                .owner + .owner .child {{ padding-left:2px }}
                .font {{ font-size:3cqw }}
            }}
            </style><div id=panel>{unrelated}
            <section class=owner data-owner=yes><span class=badge></span><div class=child>first</div></section>
            <section class=owner data-owner=yes><div class=child>second</div></section>
            <section class=functional><span class=badge></span><div class=child>functional</div></section>
            <div class=font>font consumer</div></div>"#);
        for scale in [1.0, 2.0] {
            let run = |prune| with_normal_subject_pruning(prune, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 600.0);
                super::super::cascade::apply_cascade_vp(&mut doc.root, &doc.stylesheet,
                    None, 16.0, 600.0, 400.0, 0, false);
                let panel = doc.get_element_by_id("panel").unwrap();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                prepared.mark_fresh_base_cascade();
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 400.0, 0, false, &empty, &empty, &applied).unwrap();
                let full = super::super::cascade_incremental::match_normalized_tree(
                    &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false,
                    &empty, &empty, &empty, 0, "", None, true);
                for (id, matches) in &normal { assert_normal_buckets_exact(matches, &full[id], *id); }
                for selector in ["[data-owner=yes]", ".child", ".functional", ".font"] {
                    let id = crate::dom::query_selector(&doc.root, selector).unwrap().node_id;
                    assert!(normal.contains_key(&id), "required subject {selector}");
                }
                let mut turns = Vec::new();
                for width in [240.0, 600.0, 240.0] {
                    doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, Some(&normal));
                    let mut snapshot = Vec::new();
                    super::query_match_cache_tests::preparation_snapshot(&doc.root, &mut snapshot);
                    turns.push((changed, prepared.geometry_changed(), snapshot));
                    assert_eq!(crate::dom::query_selector(&doc.root, "[data-owner=yes] .child").unwrap().style.box_.width,
                        CssLength::Px(if width >= 300.0 { 8.0 } else { 2.0 }));
                }
                engine.layout_no_cascade(&mut doc, 600.0);
                let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (normal.len(), turns, pixels.data().to_vec())
            });
            let actual = run(true);
            let expected = run(false);
            assert!(expected.0 >= 256, "broad oracle must match unrelated subjects: {}", expected.0);
            assert!(actual.0 <= 24, "necessary subjects and inherited scopes only: {}", actual.0);
            assert!(actual.0 * 8 < expected.0, "strict matched-subject reduction {} -> {}", expected.0, actual.0);
            assert_eq!(actual.1, expected.1, "complete styles/geometry/dirty flags across false->true->false DPR={scale}");
            assert_eq!(actual.2, expected.2, "cold pixels DPR={scale}");
        }
    }

    #[test]
    fn container_normal_subject_pruning_ancestor_has_scope_threshold_and_pixels_exact() {
        let unrelated = "<section class=unrelated><div><span>neutral</span></div></section>".repeat(128);
        let source = format!(r#"<style>
            body {{ margin:0;background:white;font:16px/20px sans-serif }}
            #panel {{ container-type:inline-size;width:240px }}
            [data-owner] {{ --size:2px }}
            .caption {{ padding:var(--size);color:#234;background:#def }}
            .caption::before {{ content:'prefix ';color:#753 }}
            .font {{ font-size:2cqw }}
            .RG2Nsc [role=region]>:has(.kBim2c) {{ border:1px solid }}
            @container (min-width:300px) {{
                .RG2Nsc [role=region]>:has(.kBim2c) {{ align-self:flex-end }}
                .p7m3vd [role=region]>:has(.kBim2c) {{ align-self:flex-end }}
                #component [data-owner] {{ --size:8px }}
            }}
            </style><div id=panel>{unrelated}<section class=RG2Nsc id=component>
            <span>inline leading text</span><div role=region><div id=subject>
            <span class=kBim2c>badge</span></div></div><section data-owner>
            <div class=caption>inherited scope</div><span class=font>font consumer</span>
            </section></section></div>"#);
        for scale in [1.0, 2.0] {
            let run = |prune| with_normal_subject_pruning(prune, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 600.0);
                super::super::cascade::apply_cascade_vp(&mut doc.root, &doc.stylesheet,
                    None, 16.0, 600.0, 400.0, 0, false);
                let panel = doc.get_element_by_id("panel").unwrap();
                let subject = doc.get_element_by_id("subject").unwrap();
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                prepared.mark_fresh_base_cascade();
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    600.0, 400.0, 0, false, &empty, &empty, &applied).unwrap();
                let full = super::super::cascade_incremental::match_normalized_tree(
                    &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false,
                    &empty, &empty, &empty, 0, "", None, true);
                for (id, matches) in &normal { assert_normal_buckets_exact(matches, &full[id], *id); }
                for selector in ["#subject", "[data-owner]", ".caption", ".font"] {
                    let id = crate::dom::query_selector(&doc.root, selector).unwrap().node_id;
                    assert!(normal.contains_key(&id), "required relational/inherited/font subject {selector}");
                }
                let mut turns = Vec::new();
                for width in [240.0, 600.0, 240.0] {
                    doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, Some(&normal));
                    assert_eq!(doc.find_webcore(subject).unwrap().style.layout.align_self,
                        if width >= 300.0 { AlignSelf::FlexEnd } else { AlignSelf::Auto });
                    assert_eq!(crate::dom::query_selector(&doc.root, ".caption").unwrap().style.spacing.padding_left,
                        CssLength::Px(if width >= 300.0 { 8.0 } else { 2.0 }));
                    let mut snapshot = Vec::new();
                    preparation_snapshot(&doc.root, &mut snapshot);
                    turns.push((changed, prepared.geometry_changed(), snapshot));
                }
                engine.layout_no_cascade(&mut doc, 600.0);
                let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (normal.len(), turns, pixels.data().to_vec())
            });
            let actual = run(true);
            let expected = run(false);
            assert!(expected.0 >= 384, "unconstrained CQ subject oracle must include unrelated rows: {}", expected.0);
            assert!(actual.0 <= 32, "only real ancestor branches and inherited/font subjects: {}", actual.0);
            assert!(actual.0 * 8 < expected.0, "strict matched-subject reduction {} -> {}", expected.0, actual.0);
            assert_eq!(actual.1, expected.1, "all styles/geometry/dirty flags false->true->false DPR={scale}");
            assert_eq!(actual.2, expected.2, "cold pixels DPR={scale}");
        }
    }

    #[test]
    fn container_normal_subject_pruning_ancestor_or_empty_and_sibling_requirements_stay_broad() {
        for sources in [vec![".missing :has(.badge)", ":has(.badge)"],
            vec![".missing + :has(.badge)"]] {
            let mut doc = crate::parse_html("<main><div><span class=badge>neutral</span></div></main>");
            let mut rule = CssRule::default();
            rule.container_condition = "(min-width:300px)".into();
            rule.selectors = sources.iter().map(|source| super::super::parser::parse_selector(source)).collect();
            rule.declarations.insert("--size".into(), "8px".into());
            rule.compile_declarations();
            doc.stylesheet.rules.push(rule);
            doc.stylesheet.rebuild_index();
            let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
            prepared.mark_fresh_base_cascade();
            let empty = HashSet::new();
            let run = |prune| with_normal_subject_pruning(prune, || prepared.prepare_normal_matches(
                &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false, &empty, &empty, &HashMap::new()).unwrap());
            let actual = run(true);
            let expected = run(false);
            assert!(!actual.is_empty());
            assert_eq!(actual.len(), expected.len(), "empty requirements preserve broad admission {sources:?}");
            for (id, matches) in &actual { assert_normal_buckets_exact(matches, &expected[id], *id); }
        }
    }

    #[test]
    fn container_normal_subject_pruning_outer_positives_implied_by_canonical_functions_and_or() {
        let mut doc = crate::parse_html(r#"<main class=ancestor>
            <div id=first class='foo a' data-role=main><span class='child note'></span></div>
            <section id=second class='foo b'><span class=child></span></section>
            <div id=third class=other><span class=child></span></div>
            </main>"#);
        let cases: &[(&[&str], bool)] = &[
            (&[".ancestor:not(.x) .foo:is(.a,.b)"], true),
            (&[".foo:has(.child:not(.missing))"], true),
            (&["[data-role=main]:where(:is(.foo,.other)):not(:has(.absent))"], true),
            (&[".foo:not(:is(.missing,:where(.absent)))"], true),
            (&[".foo:is(:where(.a),.b:has(.child))"], true),
            (&[".foo:nth-child(2n of :is(.foo,.other))"], true),
            (&[".foo:has(.child)", ".other:not(.missing)"], true),
            (&[".foo:has(.child)", ":is(.other,:where(.a))"], false),
            (&[":has(.child)"], false),
            (&[".ancestor :is(.a,.b)"], false),
        ];
        let mut proofs = Vec::new();
        for &(sources, constrained) in cases {
            let mut rule = CssRule::default();
            rule.selectors = sources.iter().map(|source| super::super::parser::parse_selector(source)).collect();
            assert!(rule.selectors.iter().all(|selector| selector.valid), "valid fixture {sources:?}");
            rule.container_condition = "(min-width:300px)".into();
            let necessary = necessary_container_subjects(&rule);
            assert_eq!(necessary.is_some(), constrained, "outer-positive classification {sources:?}");
            // Query conditions cannot affect the selector implication. Match
            // this exact selector list as a normal rule with the full context.
            rule.container_condition.clear();
            rule.declarations.insert("color".into(), "red".into());
            rule.compile_declarations();
            let index = doc.stylesheet.rules.len();
            doc.stylesheet.rules.push(rule);
            proofs.push((index, necessary));
        }
        doc.stylesheet.rebuild_index();
        let empty = HashSet::new();
        let full = super::super::cascade_incremental::match_normalized_tree(
            &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false,
            &empty, &empty, &empty, 0, "", None, true);
        for ((index, necessary), &(sources, _)) in proofs.iter().zip(cases) {
            let mut matches = 0;
            for (id, sets) in &full {
                if !sets.matched.iter().any(|(_, rule, _)| rule == index) { continue; }
                matches += 1;
                if let Some(subjects) = necessary {
                    let node = doc.find_webcore(*id).unwrap();
                    assert!(subjects.iter().any(|subject| subject.matches_box(node)),
                        "canonical match implies outer positives: {sources:?}, subject={id}");
                }
            }
            assert!(matches > 0, "nonvacuous canonical fixture {sources:?}");
        }
        let mut rule = CssRule::default();
        rule.container_condition = "(min-width:300px)".into();
        rule.selectors = vec![super::super::parser::parse_selector(".foo:has(.child)")];
        let subjects = necessary_container_subjects(&rule).unwrap();
        let other = crate::dom::query_selector(&doc.root, "#third").unwrap();
        assert!(!subjects.iter().any(|subject| subject.matches_box(other)),
            "outer positive still prunes a subject whose relational clause would match");
    }

    #[test]
    fn container_normal_subject_pruning_unsupported_and_nonfresh_stay_broad() {
        for source in [":is(.candidate,.other)", ":where(.candidate,.other)",
            ":not(.present)", ":has(.badge)",
            ":nth-child(2n of .other)", "td || .candidate"] {
            let mut rule = CssRule::default();
            rule.container_condition = "(min-width:300px)".into();
            rule.selectors = vec![super::super::parser::parse_selector(source)];
            assert!(necessary_container_subjects(&rule).is_none(), "unconstrained/unproved fallback {source}");
        }
        let doc = crate::parse_html(r#"<style>
            @container (min-width:300px) { [data-owner=yes] { --size:8px } }
            </style><main><div><span>neutral</span></div></main>"#);
        let prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let empty = HashSet::new();
        let pruned = with_normal_subject_pruning(true, || prepared.prepare_normal_matches(
            &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false, &empty, &empty, &HashMap::new()).unwrap());
        let broad = with_normal_subject_pruning(false, || prepared.prepare_normal_matches(
            &doc.root, &doc.stylesheet, 600.0, 400.0, 0, false, &empty, &empty, &HashMap::new()).unwrap());
        assert!(!pruned.is_empty(), "nonfresh restoration subjects must remain broad");
        assert_eq!(pruned.len(), broad.len());
        for (id, matches) in &pruned { assert_normal_buckets_exact(matches, &broad[id], *id); }
    }

    fn assert_candidate_filter_tree_exact(a: &WebCore, b: &WebCore) {
        assert_eq!(a.node_id, b.node_id);
        assert_eq!(a.style, b.style, "style node {}", a.node_id);
        assert_eq!([a.layout.content_rect, a.layout.padding_rect, a.layout.border_rect, a.layout.margin_rect],
            [b.layout.content_rect, b.layout.padding_rect, b.layout.border_rect, b.layout.margin_rect],
            "geometry node {}", a.node_id);
        assert_eq!(a.layout.layout_dirty, b.layout.layout_dirty);
        assert_eq!(a.layout.paint_dirty, b.layout.paint_dirty);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { assert_candidate_filter_tree_exact(a, b); }
    }

    #[test]
    fn container_candidate_filter_active_inactive_siblings_variables_and_restoration_match_oracle() {
        let irrelevant: String = (0..512).map(|index|
            format!(".target {{ color:rgb({},0,0) }}\n", index % 255)).collect();
        let mut filtered = crate::parse_html(&format!(r#"<style>
            body {{ margin:0 }}
            #panel {{ container-type:inline-size; width:100% }}
            #scope {{ --size:12px }}
            .target {{ width:var(--size,9px); height:7px }}
            .target + .target {{ height:var(--size,9px) }}
            #scope:has(.target) > .target:nth-of-type(2) {{ padding-top:3px }}
            @container (min-width:500px) {{ #scope {{ --size:20px }} .target + .target {{ margin-left:2px }} }}
            {irrelevant}
            </style><div id=panel><div id=scope><div class=target></div><div id=second class=target></div></div></div>"#));
        let mut baseline = filtered.clone();
        let mut filtered_engine = crate::layout::LayoutEngine::new();
        let mut baseline_engine = crate::layout::LayoutEngine::new();
        let mut sorted = [0usize; 2];
        for width in [600.0, 300.0, 600.0] {
            let (_, old_count) = with_candidate_filter(false, || baseline_engine.layout(&mut baseline, width));
            let (_, new_count) = with_candidate_filter(true, || filtered_engine.layout(&mut filtered, width));
            sorted[0] += old_count;
            sorted[1] += new_count;
            assert_candidate_filter_tree_exact(&baseline.root, &filtered.root);
            let second = filtered.get_element_by_id("second").unwrap();
            let style = &filtered.find_webcore(second).unwrap().style;
            let expected = if width >= 500.0 { 20.0 } else { 12.0 };
            assert_eq!(style.box_.width, CssLength::Px(expected));
            assert_eq!(style.box_.height, CssLength::Px(expected));
            assert_eq!(style.spacing.padding_top, CssLength::Px(3.0));
        }
        assert!(sorted[1] * 4 < sorted[0], "sorted indices old={} filtered={}", sorted[0], sorted[1]);

        // Lose an active variable-owner selector without a base cascade. Prior
        // applied state must still restore that owner and its descendants.
        let mut old_prepared = PreparedContainerCascade::new(&baseline.stylesheet);
        let mut new_prepared = PreparedContainerCascade::new(&filtered.stylesheet);
        let mut old_applied = HashMap::new();
        let mut new_applied = HashMap::new();
        let empty = HashSet::new();
        for lose_selector in [false, true] {
            if lose_selector {
                for doc in [&mut baseline, &mut filtered] {
                    let scope = doc.get_element_by_id("scope").unwrap();
                    doc.find_webcore_mut(scope).unwrap().attributes.insert("id", "former-scope");
                }
            }
            let (old_changed, _) = with_candidate_filter(false, || old_prepared.apply_with_interaction(
                &mut baseline.root, &baseline.stylesheet, &[], &[], 0, 1, 0, 1, 16.0,
                600.0, 600.0, 0, false, &mut old_applied, &empty, &empty));
            let (new_changed, _) = with_candidate_filter(true, || new_prepared.apply_with_interaction(
                &mut filtered.root, &filtered.stylesheet, &[], &[], 0, 1, 0, 1, 16.0,
                600.0, 600.0, 0, false, &mut new_applied, &empty, &empty));
            assert_eq!(old_changed, new_changed);
            assert_eq!(old_prepared.geometry_changed(), new_prepared.geometry_changed());
            assert_candidate_filter_tree_exact(&baseline.root, &filtered.root);
            if lose_selector {
                let second = filtered.get_element_by_id("second").unwrap();
                assert_eq!(filtered.find_webcore(second).unwrap().style.box_.width, CssLength::Px(9.0));
                assert_eq!(filtered.find_webcore(second).unwrap().style.box_.height, CssLength::Px(9.0));
            }
        }
    }

    #[test]
    fn container_candidate_filter_preserves_normal_container_font_candidates() {
        // Isolate candidate filtering from the independent sorted-variant cache.
        struct RestoreSortedVariants(bool);
        impl Drop for RestoreSortedVariants {
            fn drop(&mut self) { CACHE_CONTAINER_SORTED_VARIANTS.with(|flag| flag.set(self.0)); }
        }
        let _restore = RestoreSortedVariants(
            CACHE_CONTAINER_SORTED_VARIANTS.with(|flag| flag.replace(false)));
        let mut filtered = crate::parse_html(r#"<style>
            body { margin:0 } #panel { container-type:inline-size; width:100% }
            .target { font-size:10cqw; width:20px; height:20px }
            @container (min-width:500px) { .target + .target { color:red } }
            </style><div id=panel><div class=target></div><div id=second class=target></div></div>"#);
        let mut baseline = filtered.clone();
        let mut old_engine = crate::layout::LayoutEngine::new();
        let mut new_engine = crate::layout::LayoutEngine::new();
        for width in [600.0, 300.0, 600.0] {
            let (_, old_count) = with_candidate_filter(false, || old_engine.layout(&mut baseline, width));
            let (_, new_count) = with_candidate_filter(true, || new_engine.layout(&mut filtered, width));
            assert_eq!(new_count, old_count, "font consumer retains the original full candidate list");
            assert!(new_count > 0);
            assert_candidate_filter_tree_exact(&baseline.root, &filtered.root);
            let second = filtered.get_element_by_id("second").unwrap();
            assert_eq!(filtered.find_webcore(second).unwrap().style.font.font_size, CssLength::Px(width / 10.0));
        }
    }

    #[test]
    fn list_style_queries_compare_all_computed_longhands() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "list-style", "inside disc none");
        let query = |style: &ComputedStyle, condition| evaluate_container_with_context(
            condition, 100.0, 80.0, ContainerType::Normal, Some(style), 800.0, 400.0, Some(16.0));
        assert!(query(&style, "style(list-style: none disc inside)"));
        assert!(query(&style, "style(list-style: INSIDE DISC)"));
        assert!(!query(&style, "style(list-style: disc)"));
        assert!(!query(&style, "style(list-style: inside disc square)"));
        apply_property(&mut style, "list-style-image", "url(icon.png)");
        assert!(!query(&style, "style(list-style: inside disc)"));
        apply_property(&mut style, "list-style", "none");
        assert!(query(&style, "style(list-style: none none outside)"));
        apply_property(&mut style, "list-style", r#""none" inside"#);
        assert!(query(&style, r#"style(list-style: inside "none" none)"#));
        assert!(query(&style, r#"style(list-style-type: "\6e one")"#));
        assert!(!query(&style, "style(list-style-type: none)"));
    }

    #[test]
    fn container_flex_shorthands_share_checked_grammar() {
        for value in ["1", "0", "0 0 0", "0px 0 0", "1 2", "1 2 0", "1 2 30%", "30% 1 2",
            "1 30%", "auto 2", "AUTO", "none", r"n\6f ne", "2 content",
            "fit-content(2rem) 1 2", "2 fit-content(30%)", "calc(-1) 2 0px",
            "calc(1 + 1) calc(2 + 1) calc(10px + 10px)"] {
            assert!(super::super::supports::declaration_value(PropertyId::Flex, value), "{value}");
        }
        for value in ["auto auto", "20px 30px", "1 2 3", "1 20px 2", "none auto",
            "-1 2 auto", "1 -2 auto", "1 2 -3px", "1 2 -3%", "1 2 none", ""] {
            assert!(!super::super::supports::declaration_value(PropertyId::Flex, value), "{value}");
        }
        for value in ["column wrap", "wrap column", "column", "wrap", "ROW WRAP-REVERSE", r"c\6f lumn wrap"] {
            assert!(super::super::supports::declaration_value(PropertyId::FlexFlow, value), "{value}");
        }
        for value in ["column column", "row column", "wrap nowrap", "wrap wrap", "column banana", ""] {
            assert!(!super::super::supports::declaration_value(PropertyId::FlexFlow, value), "{value}");
        }
    }

    #[test]
    fn container_flex_shorthands_reject_before_mutating_and_reset_omissions() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "flex", "2 3 40px");
        apply_property(&mut style, "flex-flow", "column wrap");
        for value in ["1 20px 2", "20px 30px", "1 2 3"] {
            apply_property(&mut style, "flex", value);
            assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (2.0, 3.0), "{value}");
            assert_eq!(style.layout.flex_basis, CssLength::Px(40.0));
        }
        for value in ["row column", "nowrap wrap"] {
            apply_property(&mut style, "flex-flow", value);
            assert_eq!(style.layout.flex_direction, FlexDirection::Column);
            assert_eq!(style.layout.flex_wrap, FlexWrap::Wrap);
        }
        apply_property(&mut style, "flex", "30% 2");
        assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (2.0, 1.0));
        assert_eq!(style.layout.flex_basis, CssLength::Percent(30.0));
        apply_property(&mut style, "flex", "3");
        assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (3.0, 1.0));
        assert_eq!(style.layout.flex_basis, CssLength::Percent(0.0));
        apply_property(&mut style, "flex", "0");
        assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (0.0, 1.0));
        assert_eq!(style.layout.flex_basis, CssLength::Percent(0.0));
        apply_property(&mut style, "flex", "0 0 0");
        assert_eq!((style.layout.flex_grow, style.layout.flex_shrink), (0.0, 0.0));
        assert_eq!(style.layout.flex_basis, CssLength::Zero);
        apply_property(&mut style, "flex-flow", "wrap-reverse");
        assert_eq!(style.layout.flex_direction, FlexDirection::Row);
        assert_eq!(style.layout.flex_wrap, FlexWrap::WrapReverse);
        apply_property(&mut style, "flex-flow", "COLUMN");
        assert_eq!(style.layout.flex_direction, FlexDirection::Column);
        assert_eq!(style.layout.flex_wrap, FlexWrap::Nowrap);
    }

    #[test]
    fn container_flex_shorthand_computed_equivalence_in_document_cascade() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            html { font-size: 20px; }
            .panel { font-size: 24px; flex-grow: 2; flex-shrink: 3; flex-basis: 40px;
                flex-direction: column; flex-wrap: wrap; --flow: wrap column; }
            .target { color: red; background: red; }
            @container style((flex: calc(1 + 1) 3 2rem) and (flex-flow: var(--flow))) {
                .target { color: green; }
            }
            @container style(flex-flow: column) { .target { color: blue; } }
            @container style(flex: 2 2rem 3) { .target { color: blue; } }
            @container style(flex-flow: column row) { .target { color: blue; } }
            @container style(flex: 2 3 5vw) { .target { background: green; } }
            </style><div class=panel><div id=target class=target>x</div></div>"#, 800.0);
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.background.background_color, Color::rgb(0, 128, 0));
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
        let query = |style: &ComputedStyle, condition| evaluate_container_with_context(
            condition, 100.0, 80.0, ContainerType::Normal, Some(style), 800.0, 400.0, Some(20.0));
        assert!(query(&style, "style(flex: initial)"));
        assert!(query(&style, "style(flex-flow: initial)"));
        apply_property(&mut style, "flex", "1");
        assert!(query(&style, "style(flex: 1 1 0%)"));
        assert!(!query(&style, "style(flex: 1 1 0px)"));
        apply_property(&mut style, "flex", "0");
        assert!(query(&style, "style(flex: 0 1 0%)"));
        apply_property(&mut style, "flex", "0 0 0");
        assert!(query(&style, "style(flex: 0 0 0px)"));
        assert!(!query(&style, "style(flex: none)"));
        apply_property(&mut style, "flex", "fit-content(40px) 2 3");
        assert!(query(&style, "style(flex: 2 3 fit-content(2rem))"));
        apply_property(&mut style, "flex-flow", r"c\6f lumn wrap");
        assert!(query(&style, "style(flex-flow: WRAP COLUMN)"));
        apply_property(&mut style, "flex", "auto");
        assert!(query(&style, "style(flex: 1 1 auto)"));
        apply_property(&mut style, "flex", "none");
        assert!(query(&style, "style(flex: 0 0 auto)"));
    }
}

#[cfg(test)]
mod query_match_cache_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn container_custom_properties_replay_inherited_descendant_lengths() {
        let html = r#"<style>
            body { margin: 0; }
            .query { container-type: inline-size; width: 100%; }
            .swiper { --slides: 2; --spacing: 15px; --size: 12px; }
            @container (min-width: 475px) { .swiper { --slides: 3; } }
            @container (min-width: 800px) { .swiper { --slides: 4; } }
            @container (min-width: 1000px) { .swiper { --slides: 5; --size: 20px; } }
            .wrapper { display: flex; }
            .slide { flex-shrink: 0; width: 100%;
                max-width: calc((100% - var(--spacing) * (var(--slides) - 1)) / var(--slides)); }
            .swiper:has(.slide) .slide { padding-top: 7px; }
            .slide + .slide { border-top: 2px solid; }
            .slide:nth-of-type(2) { padding-bottom: 3px; }
            .override { --slides: 3; }
            .label { font-size: var(--size); color: var(--ink, green); }
            </style><div class=query><div id=swiper class=swiper><div id=wrapper class=wrapper>
            <div id=slide class=slide><span id=label class=label>Label</span></div>
            <div id=second class=slide>Second</div></div>
            <div class=override><div id=override class=slide>Override</div></div>
            <div style="--slides:4"><div id=inline class=slide>Inline</div></div>
            </div></div><div id=unrelated>Untouched</div>"#;
        let mut doc = crate::parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        for (width, slides, size) in [(390.0, 2, 12.0), (650.0, 3, 12.0),
            (900.0, 4, 12.0), (1170.0, 5, 20.0), (390.0, 2, 12.0), (1170.0, 5, 20.0)] {
            engine.layout(&mut doc, width);
            let get = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            for id in ["swiper", "wrapper", "slide"] {
                assert_eq!(get(id).style.custom_props.get("--slides").map(String::as_str),
                    Some(slides.to_string().as_str()), "{id} at {width}");
            }
            let expected = (width - 15.0 * (slides as f32 - 1.0)) / slides as f32;
            assert!((get("slide").layout.border_rect.w - expected).abs() < 0.1,
                "width={width} actual={} expected={expected}", get("slide").layout.border_rect.w);
            assert_eq!(get("label").style.font.font_size, CssLength::Px(size));
            assert_eq!(get("slide").style.spacing.padding_top, CssLength::Px(7.0));
            assert_eq!(get("second").style.spacing.padding_bottom, CssLength::Px(3.0));
            assert_eq!(get("second").style.border.border_top_width, CssLength::Px(2.0));
            assert_eq!(get("override").style.custom_props.get("--slides").map(String::as_str), Some("3"));
            assert_eq!(get("inline").style.custom_props.get("--slides").map(String::as_str), Some("4"));
            let unchanged = get("unrelated").style.clone();
            let settled = get("slide").style.clone();
            let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
            assert!(!prepared.apply_with_interaction(&mut doc.root, &doc.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, width, 600.0, 0, false,
                &mut HashMap::new(), &HashSet::new(), &HashSet::new()));
            assert!(Arc::ptr_eq(&settled, &doc.get_node(doc.get_element_by_id("slide").unwrap()).unwrap().style));
            assert!(Arc::ptr_eq(&unchanged, &doc.get_node(doc.get_element_by_id("unrelated").unwrap()).unwrap().style));
        }
    }

    #[test]
    fn container_custom_properties_restore_scopes_without_full_cascade() {
        let mut doc = crate::parse_html(r#"<style>
            @property --local { syntax: "*"; inherits: false; initial-value: 4px; }
            body { margin: 0; }
            #query { container-type: inline-size; }
            #scope { --size: 12px; --local: 8px; }
            @container (min-width: 1000px) { #scope { --size: 20px; --local: 10px; } }
            #child { width: var(--size); height: var(--local); }
            </style><div id=query><div id=scope><div><div id=child>Text</div></div></div></div>"#);
        assert!(doc.stylesheet.property_registrations.iter().any(|registration|
            registration.name == "--local" && !registration.inherits),
            "fixture must register the supported non-inherited universal property");
        crate::layout::LayoutEngine::new().layout(&mut doc, 1170.0);
        assert!(doc.stylesheet.registered_properties.contains_key("--local"),
            "container replay must retain the active registration metadata");
        let query = doc.get_element_by_id("query").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let mut applied = HashMap::new();
        for (width, expected) in [(1170.0, 20.0), (390.0, 12.0), (1170.0, 20.0)] {
            doc.find_webcore_mut(query).unwrap().layout.content_rect.w = width;
            prepared.apply_with_interaction(&mut doc.root, &doc.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 1170.0, 600.0, 0, false,
                &mut applied, &HashSet::new(), &HashSet::new());
            let style = &doc.get_node(child).unwrap().style;
            assert_eq!(style.box_.width, CssLength::Px(expected), "container width={width}");
            assert_eq!(style.box_.height, CssLength::Px(4.0), "non-inherited registered property");
            assert!(!prepared.apply_with_interaction(&mut doc.root, &doc.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 1170.0, 600.0, 0, false,
                &mut applied, &HashSet::new(), &HashSet::new()), "settled width={width}");
        }
    }

    fn container() -> ContainerEntry {
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
        apply_property(&mut style, "margin", "24px 40px");
        ContainerEntry { scroll_state: None,
            width: 100.0, height: 80.0, container_type: ContainerType::Size,
            name: "panel".into(), style: Arc::new(style), attrs: Default::default(),
        }
    }

    #[test]
    fn container_normal_matches_skip_unrelated_branches_with_full_context() {
        let unrelated = "<span class=unrelated>Text</span>".repeat(512);
        let mut doc = crate::parse_html(&format!(r#"<style>
            #panel {{ container-type:inline-size; width:600px }}
            #scope {{ --size:12px }}
            @container (min-width:500px) {{ #scope {{ --size:20px }} .ordinary {{ color:red }} }}
            #panel:has(.target) #scope > .target + .target {{ width:var(--size) }}
            .unrelated {{ color:blue }}
            </style><div id=panel><div id=scope><span class=target></span><span id=target class=target></span></div><span id=ordinary class=ordinary></span></div><aside>{unrelated}</aside>"#));
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let empty = HashSet::new();
        let targeted = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
            800.0, 600.0, 0, false, &empty, &empty, &HashMap::new()).unwrap();
        let full = super::super::cascade_incremental::match_normalized_tree(
            &doc.root, &doc.stylesheet, 800.0, 600.0, 0, false,
            &empty, &empty, &empty, 0, "", None, true);
        for id in ["scope", "target", "ordinary"] {
            let id = doc.get_element_by_id(id).unwrap();
            assert!(targeted.contains_key(&id));
            assert_eq!(targeted[&id].matched, full[&id].matched);
        }
        assert!(targeted.len() < 10, "unrelated nodes must not get normal match work");
        assert!(full.len() > 512);

        let scope = doc.get_element_by_id("scope").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        doc.find_webcore_mut(scope).unwrap().attributes.insert("id", "former-scope");
        let prior = HashMap::from([(scope, AppliedContainerStyle::new())]);
        let restoration = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
            800.0, 600.0, 0, false, &empty, &empty, &prior).unwrap();
        let full = super::super::cascade_incremental::match_normalized_tree(
            &doc.root, &doc.stylesheet, 800.0, 600.0, 0, false,
            &empty, &empty, &empty, 0, "", None, true);
        for id in [scope, target] {
            assert!(restoration.contains_key(&id), "prior scope and descendants must remain eligible after candidate loss");
            assert_eq!(restoration[&id].matched, full[&id].matched);
        }
    }

    #[test]
    fn container_settling_reuses_normal_matches_and_query_results() {
        let mut doc = crate::parse_html(r#"<style>
            #panel { container-type: inline-size; width: 600px; }
            #scope { --size: 12px; }
            @container (min-width: 500px) { #scope { --size: 20px; } }
            #scope:has(.target) .target { width: var(--size); }
            .target + .target { height: var(--size); }
            </style><div id=panel><div id=scope><div class=target></div>
            <div class=target></div></div></div>"#);
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let panel = doc.get_element_by_id("panel").unwrap();
        let mut fresh = doc.root.clone();
        let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
        let empty = HashSet::new();
        let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
            800.0, 600.0, 0, false, &empty, &empty, &HashMap::new());
        assert!(normal.is_some(), "fixture must exercise inherited variable replay");
        let mut reused_rules = HashMap::new();
        let mut fresh_rules = HashMap::new();
        fn set_width(node: &mut WebCore, id: u32, width: f32) {
            if node.node_id == id { node.layout.content_rect.w = width; }
            for child in &mut node.children { set_width(child, id, width); }
        }
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!(a.style, b.style, "node {}", a.node_id);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        for width in [600.0, 300.0, 600.0] {
            set_width(&mut doc.root, panel, width);
            set_width(&mut fresh, panel, width);
            for _ in 0..3 {
                let changed = prepared.apply_with_normal_matches(&mut doc.root,
                    &doc.stylesheet, &[], &[], 0, 1, 0, 1, 16.0, 800.0,
                    600.0, 0, false, &mut reused_rules, &empty, &empty, normal.as_ref());
                let fresh_changed = PreparedContainerCascade::new(&doc.stylesheet)
                    .apply_with_interaction(&mut fresh, &doc.stylesheet, &[], &[],
                        0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false,
                        &mut fresh_rules, &empty, &empty);
                assert_eq!(changed, fresh_changed);
                compare(&doc.root, &fresh);
            }
            let evaluations = prepared.query_matches.evaluations;
            assert!(!prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false,
                &mut reused_rules, &empty, &empty, normal.as_ref()));
            assert_eq!(prepared.query_matches.evaluations, evaluations,
                "unchanged settling pass must not reevaluate query conditions");
        }
    }

    fn size_branches(header: &str) -> Vec<ContainerConditionBranch> {
        crate::css::value_parse::split_top_level_commas(header).into_iter().map(|branch| {
            let (name, condition) = parse_container_branch_header(branch);
            ContainerConditionBranch {
                name: name.to_owned(), condition: condition.to_owned(),
                required_axes: query_container_type(condition),
                scroll_state: condition.to_ascii_lowercase().contains("scroll-state("),
                                    anchored: condition.to_ascii_lowercase().contains("anchored("),
            }
        }).collect()
    }

    pub(super) fn preparation_snapshot(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (node.node_id, &node.tag, &node.text, &node.style,
            (node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect, node.layout.margin_rect),
            (node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height),
            (node.layout.layout_dirty, node.layout.paint_dirty, node.children.len()),
            &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits), line.word_justify_from,
                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                    segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>())));
        }
        for child in &node.children { preparation_snapshot(child, out); }
    }

    fn preparation_source() -> String {
        let items = "<div class=item style='padding:var(--gap);border:1px solid'><span>neutral words</span></div>".repeat(64);
        format!(r#"<style>
            @property --gap {{ syntax:'<length>'; inherits:true; initial-value:2px }}
            html {{ font-size:16px }} body {{ margin:0;background:white }}
            #panel {{ container-type:size;width:100%;height:2200px }}
            #scope {{ --gap:2px }}
            .item {{ font-size:3cqw;line-height:1.2;color:#234;background:#def }}
            .item::before {{ content:'prefix ';font-size:2cqw;color:#753 }}
            @container (min-width:300px) {{
                #scope {{ --gap:calc(2px + 1px) }}
                .item {{ margin-left:1cqw;background:#cde }}
                .item::before {{ color:#357 }}
            }}
            </style><div id=panel><section id=scope>{items}</section></div>"#)
    }

    #[test]
    fn container_fresh_base_universal_false_owners_exact_pixels_and_candidate_reduction() {
        let items = "<div class=item><span>neutral words</span></div>".repeat(128);
        let source = format!(r#"<style>
            @property --size {{ syntax:'<length>';inherits:true;initial-value:2px }}
            body {{ margin:0;background:white;font:16px/20px sans-serif }}
            #panel {{ container-type:inline-size;width:360px }}
            .item {{ padding:var(--size);color:#234;background:#def }}
            @container (min-width:100px) {{ :not(*) {{ --size:8px }} .active {{ --size:4px }} }}
            @container (min-width:1000px) {{ * {{ --size:12px }} }}
            </style><div id=panel>{items}<div class='item active'><span>active scope</span></div></div>"#);
        for scale in [1.0, 2.0] {
            let run = |fresh| {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 360.0);
                // Establish explicit full-base provenance, not merely settled styles.
                super::super::cascade::apply_cascade_vp(&mut doc.root, &doc.stylesheet,
                    None, 16.0, 360.0, 400.0, 0, false);
                let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
                assert!(!prepared.fresh_base_cascade);
                if fresh { prepared.mark_fresh_base_cascade(); }
                let empty = HashSet::new();
                let mut applied = HashMap::new();
                let normal = prepared.prepare_normal_matches(&doc.root, &doc.stylesheet,
                    360.0, 400.0, 0, false, &empty, &empty, &applied);
                assert!(normal.as_ref().unwrap().len() >= 256, "retain broad normal preparation in this patch");
                let ((changed, geometry), work) = super::super::cascade::container_preparation_tests::with_fresh(false, || {
                    let changed = prepared.apply_with_normal_matches(&mut doc.root, &doc.stylesheet,
                        &[], &[], 0, 1, 0, 1, 16.0, 360.0, 400.0, 0, false,
                        &mut applied, &empty, &empty, normal.as_ref());
                    (changed, prepared.geometry_changed())
                });
                assert!(changed && geometry, "actual active variable scope must still apply");
                let active = crate::dom::query_selector(&doc.root, ".active").unwrap();
                assert_eq!(active.style.spacing.padding_left, CssLength::Px(4.0));
                let ordinary = crate::dom::query_selector(&doc.root, ".item").unwrap();
                assert_eq!(ordinary.style.spacing.padding_left, CssLength::Px(2.0));
                engine.layout_no_cascade(&mut doc, 360.0);
                let mut snapshot = Vec::new();
                preparation_snapshot(&doc.root, &mut snapshot);
                let mut pixels = tiny_skia::Pixmap::new((360.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (snapshot, pixels.data().to_vec(), work[2])
            };
            let actual = run(true);
            let expected = run(false);
            assert_eq!(actual.0.len(), expected.0.len());
            for (index, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                assert_eq!(actual, expected, "fresh-base exact style/geometry record={index} DPR={scale}");
            }
            assert_eq!(actual.1, expected.1, "fresh-base cold pixels DPR={scale}");
            assert!(actual.2 >= 2, "active owner and inherited descendant remain canonical");
            assert!(actual.2 <= 4, "only genuinely affected subjects apply: {}", actual.2);
            assert!(expected.2 >= 256, "conservative universal candidates must exercise restoration: {}", expected.2);
            assert!(actual.2 * 32 < expected.2, "strict candidate reduction {} -> {}", expected.2, actual.2);
        }
    }

    #[test]
    fn container_fresh_base_same_transaction_active_false_and_inherited_updates() {
        let mut fresh = crate::parse_html(r#"<style>
            #panel { container-type:inline-size;width:240px }
            #scope { --size:2px }
            .item { padding:var(--size) }
            @container (min-width:300px) { #scope { --size:4px } }
            @container (min-width:500px) { #scope { --size:8px } }
            </style><div id=panel><section id=scope><div class=item><span class=item>neutral</span></div></section></div>"#);
        crate::layout::LayoutEngine::new().layout(&mut fresh, 600.0);
        super::super::cascade::apply_cascade_vp(&mut fresh.root, &fresh.stylesheet,
            None, 16.0, 600.0, 400.0, 0, false);
        let mut conservative = fresh.clone();
        let panel = fresh.get_element_by_id("panel").unwrap();
        let scope = fresh.get_element_by_id("scope").unwrap();
        let mut prepared = PreparedContainerCascade::new(&fresh.stylesheet);
        prepared.mark_fresh_base_cascade();
        let mut reference = PreparedContainerCascade::new(&conservative.stylesheet);
        let mut applied = HashMap::new();
        let mut reference_applied = HashMap::new();
        let empty = HashSet::new();
        let normal = prepared.prepare_normal_matches(&fresh.root, &fresh.stylesheet,
            600.0, 400.0, 0, false, &empty, &empty, &applied);
        let reference_normal = reference.prepare_normal_matches(&conservative.root, &conservative.stylesheet,
            600.0, 400.0, 0, false, &empty, &empty, &reference_applied);
        for (width, size) in [(600.0, 8.0), (400.0, 4.0), (240.0, 2.0), (600.0, 8.0)] {
            fresh.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
            conservative.find_webcore_mut(panel).unwrap().layout.content_rect.w = width;
            let changed = prepared.apply_with_normal_matches(&mut fresh.root, &fresh.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                &mut applied, &empty, &empty, normal.as_ref());
            let reference_changed = reference.apply_with_normal_matches(&mut conservative.root, &conservative.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                &mut reference_applied, &empty, &empty, reference_normal.as_ref());
            assert!(changed, "each turn changes the active inherited scope, width={width}");
            assert_eq!(changed, reference_changed);
            assert_eq!(prepared.geometry_changed(), reference.geometry_changed());
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            preparation_snapshot(&fresh.root, &mut actual);
            preparation_snapshot(&conservative.root, &mut expected);
            assert_eq!(actual, expected);
            assert!(prepared.fresh_base_cascade, "same marked convergence transaction");
            assert!(applied.contains_key(&scope), "prior active owner remains tracked when queries become false");
            for selector in ["div.item", "span.item"] {
                assert_eq!(crate::dom::query_selector(&fresh.root, selector).unwrap().style.spacing.padding_left,
                    CssLength::Px(size), "inherited update width={width} subject={selector}");
            }
            assert!(!prepared.apply_with_normal_matches(&mut fresh.root, &fresh.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 600.0, 400.0, 0, false,
                &mut applied, &empty, &empty, normal.as_ref()), "settled pass width={width}");
        }
    }

    #[test]
    fn container_fresh_base_default_preserves_inactive_and_selector_loss_restoration() {
        for lose_selector in [false, true] {
            let mut doc = crate::parse_html(r#"<style>
                #panel { container-type:inline-size;width:360px }
                #scope { --size:2px }
                .item { padding:var(--size) }
                @container (min-width:300px) { #scope { --size:8px } }
                </style><div id=panel><section id=scope><div class=item>neutral</div></section></div>"#);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.layout(&mut doc, 360.0);
            let panel = doc.get_element_by_id("panel").unwrap();
            let scope = doc.get_element_by_id("scope").unwrap();
            let item = crate::dom::query_selector(&doc.root, ".item").unwrap().node_id;
            assert_eq!(doc.find_webcore(item).unwrap().style.spacing.padding_left, CssLength::Px(8.0));
            let mut prepared = PreparedContainerCascade::new(&doc.stylesheet);
            let mut applied = HashMap::new();
            let empty = HashSet::new();
            prepared.apply_with_interaction(&mut doc.root, &doc.stylesheet, &[], &[],
                0, 1, 0, 1, 16.0, 360.0, 400.0, 0, false, &mut applied, &empty, &empty);
            if lose_selector {
                doc.find_webcore_mut(scope).unwrap().attributes.insert("id", "former-scope");
            } else {
                doc.find_webcore_mut(panel).unwrap().layout.content_rect.w = 240.0;
            }
            // A new transaction has no history; false default must restore old scopes.
            if !lose_selector { applied.clear(); }
            let mut next = PreparedContainerCascade::new(&doc.stylesheet);
            assert!(!next.fresh_base_cascade);
            assert!(next.apply_with_interaction(&mut doc.root, &doc.stylesheet, &[], &[],
                0, 1, 0, 1, 16.0, 360.0, 400.0, 0, false, &mut applied, &empty, &empty));
            assert_eq!(doc.find_webcore(item).unwrap().style.spacing.padding_left,
                if lose_selector { CssLength::Zero } else { CssLength::Px(2.0) },
                "nonfresh restoration after selector loss={lose_selector}");
        }
    }

    #[test]
    fn container_transaction_preparation_cold_exact_pixels_and_strict_work() {
        let source = preparation_source();
        for scale in [1.0, 2.0] {
            let run = |fresh| super::super::cascade::container_preparation_tests::with_fresh(fresh, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 400.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 360.0);
                let mut snapshot = Vec::new();
                preparation_snapshot(&doc.root, &mut snapshot);
                assert!(crate::dom::query_selector(&doc.root, ".item").unwrap().style.before_style.is_some());
                let mut pixels = tiny_skia::Pixmap::new((360.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (snapshot, pixels.data().to_vec())
            });
            let (actual, work) = run(false);
            let (expected, old_work) = run(true);
            assert_eq!(actual.0.len(), expected.0.len());
            for (index, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                assert_eq!(actual, expected, "exact style/geometry record {index}, DPR={scale}");
            }
            assert_eq!(actual.1, expected.1, "cold pixels DPR={scale}");
            assert!(work[2] >= 64, "must actually build canonical query candidates: {work:?}");
            assert_eq!(work[2], old_work[2], "no candidate application shortcut");
            assert!(work[0] * 4 < old_work[0], "rule-plan preparations cached={work:?} fresh={old_work:?}");
            assert!(work[1] * 4 < old_work[1], "inline parses cached={work:?} fresh={old_work:?}");
        }
    }

    #[test]
    fn container_transaction_preparation_thresholds_mutation_and_fonts_exact() {
        let run = |fresh| super::super::cascade::container_preparation_tests::with_fresh(fresh, || {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut doc = crate::parse_html(&preparation_source());
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 400.0;
            let mut results = Vec::new();
            for (turn, width) in [360.0, 240.0, 360.0, 360.0, 360.0].into_iter().enumerate() {
                if turn == 3 {
                    let rule = doc.stylesheet.rules.iter_mut().find(|rule|
                        !rule.container_condition.is_empty() && rule.declarations.contains_key("--gap")).unwrap();
                    let count = rule.declarations.len();
                    rule.declarations.insert("--gap".into(), "calc(2px + 3px)".into());
                    rule.compile_declarations();
                    assert_eq!(rule.declarations.len(), count);
                    let scope = doc.get_element_by_id("scope").unwrap();
                    let previous = doc.find_webcore(scope).unwrap().style.clone();
                    Arc::make_mut(&mut doc.find_webcore_mut(scope).unwrap().style).text.color = Color::rgb(1, 2, 3);
                    assert!(!Arc::ptr_eq(&previous, &doc.find_webcore(scope).unwrap().style));
                }
                if turn == 4 {
                    let rule = doc.stylesheet.rules.iter_mut().find(|rule|
                        rule.original_selector == "html" && rule.declarations.contains_key("font-size")).unwrap();
                    rule.declarations.insert("font-size".into(), "20px".into());
                    rule.compile_declarations();
                    renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
                }
                engine.font_system = Some(&mut renderer.font_system);
                engine.invalidate_cascade();
                engine.layout(&mut doc, width);
                let item = crate::dom::query_selector(&doc.root, ".item").unwrap();
                let gap = if turn >= 3 { 5.0 } else if width >= 300.0 { 3.0 } else { 2.0 };
                assert_eq!(item.style.spacing.padding_left, CssLength::Px(gap), "registered variable turn {turn}");
                let mut snapshot = Vec::new();
                preparation_snapshot(&doc.root, &mut snapshot);
                let mut pixels = tiny_skia::Pixmap::new(width as u32, 400).unwrap();
                renderer.render(&mut doc, &mut pixels, 1.0);
                results.push((snapshot, pixels.data().to_vec()));
            }
            results
        });
        let (actual, work) = run(false);
        let (expected, old_work) = run(true);
        for (turn, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(actual.0.len(), expected.0.len());
            for (index, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                assert_eq!(actual, expected, "exact style/geometry turn={turn} record={index}");
            }
            assert_eq!(actual.1, expected.1, "cold pixels turn={turn}");
        }
        assert_eq!(work[2], old_work[2]);
        assert!(work[0] * 4 < old_work[0], "rule plans cached={work:?} fresh={old_work:?}");
        assert!(work[1] * 4 < old_work[1], "inline parsing cached={work:?} fresh={old_work:?}");
    }

    #[test]
    fn container_size_query_cache_repeated_thresholds_strict_evaluations() {
        let mut panel = container();
        let branches = size_branches("(width >= 100px)");
        let mut cache = ContainerQueryMatches::default();
        let mut canonical_evaluations = 0;
        for width in [99.0, 100.0, 101.0, 99.0] {
            panel.width = width;
            for _ in 0..4 {
                for _ in 0..256 {
                    let expected = uncached(&branches[0].condition, &panel, 800.0, 400.0, 20.0);
                    canonical_evaluations += 1;
                    assert_eq!(expected, width >= 100.0);
                    assert_eq!(container_condition_matches(&branches, std::slice::from_ref(&panel),
                        800.0, 400.0, 20.0, &mut cache), expected);
                }
            }
        }
        assert_eq!(canonical_evaluations, 4096);
        assert_eq!(cache.evaluations, 3, "one evaluation per distinct exact size, including false results");
    }

    #[test]
    fn container_size_query_cache_exact_context_and_style_cow() {
        let mut panel = container();
        let queries = ["(width > 5vw)", "(height > 10vh)", "(width >= 100px)"];
        let mut cache = ContainerQueryMatches::default();
        let original = panel.style.clone();
        for stage in 0..8 {
            let (vw, vh, root) = match stage {
                1 => (3000.0, 400.0, 20.0),
                2 => (800.0, 1000.0, 20.0),
                3 => (800.0, 400.0, 25.0),
                _ => (800.0, 400.0, 20.0),
            };
            match stage {
                4 => { Arc::make_mut(&mut panel.style).font.font_size = CssLength::Px(48.0); }
                5 => { panel.height = 20.0; }
                6 => { panel.container_type = ContainerType::Normal; }
                7 => { panel = container(); panel.style = original.clone(); }
                _ => {}
            }
            for query in queries {
                let expected = uncached(query, &panel, vw, vh, root);
                let before = cache.evaluations;
                assert_eq!(cache.matches(query, &panel, &[], vw, vh, root), expected);
                assert_eq!(cache.evaluations, before + usize::from(stage != 7));
                assert_eq!(cache.matches(query, &panel, &[], vw, vh, root), expected);
                assert_eq!(cache.evaluations, before + usize::from(stage != 7));
            }
        }
        assert_eq!(cache.evaluations, 21);
        assert_eq!(original.font.font_size, CssLength::Px(24.0), "retained pre-COW snapshot stays exact");
    }

    #[test]
    fn container_size_query_cache_nested_nearest_name_and_type_selection() {
        let mut outer = container();
        outer.width = 200.0;
        let mut inner = container();
        inner.width = 50.0;
        inner.name = "inner".into();
        let mut stack = vec![outer, inner];
        let nearest = size_branches("(min-width: 100px)");
        let named = size_branches("panel (min-width: 100px)");
        let height = size_branches("(min-height: 70px)");
        let mut cache = ContainerQueryMatches::default();
        for _ in 0..256 {
            assert!(!container_condition_matches(&nearest, &stack, 800.0, 400.0, 20.0, &mut cache));
            assert!(container_condition_matches(&named, &stack, 800.0, 400.0, 20.0, &mut cache));
            assert!(container_condition_matches(&height, &stack, 800.0, 400.0, 20.0, &mut cache));
        }
        assert_eq!(cache.evaluations, 3);
        // Selection is performed before cache lookup: names are not evaluator inputs.
        stack[1].name = "panel".into();
        assert!(!container_condition_matches(&named, &stack, 800.0, 400.0, 20.0, &mut cache));
        assert_eq!(cache.evaluations, 3, "reuse the already evaluated nearer container");
        stack[1].container_type = ContainerType::InlineSize;
        stack[1].height = 10.0;
        assert!(container_condition_matches(&height, &stack, 800.0, 400.0, 20.0, &mut cache),
            "height query must skip nearer inline-size container");
        assert_eq!(cache.evaluations, 4);
        let alternatives = size_branches("missing (min-width: 1px), panel (min-width: 100px)");
        assert!(!container_condition_matches(&alternatives, &stack, 800.0, 400.0, 20.0, &mut cache));
        stack[1].container_type = ContainerType::Normal;
        assert!(container_condition_matches(&alternatives, &stack, 800.0, 400.0, 20.0, &mut cache));
        assert_eq!(cache.evaluations, 5);
    }

    fn uncached(condition: &str, container: &ContainerEntry, vw: f32, vh: f32, root: f32) -> bool {
        evaluate_container_with_context(condition, container.width, container.height,
            container.container_type, Some(&container.style), vw, vh, Some(root))
    }

    #[test]
    fn container_query_cache_repeated_and_unique_evaluation_counts() {
        let container = container();
        for (label, queries) in [
            ("repeated", vec!["style(margin: 1em 2rem)".to_owned(); 3000]),
            ("unique", (0..1000).map(|i| format!("style(margin: calc(24px + {i}px) 40px)"))
                .collect::<Vec<_>>()),
        ] {
            // Warm the shared declaration caches before comparing evaluation costs.
            let expected: Vec<_> = queries.iter().map(|query| {
                uncached(query, &container, 800.0, 400.0, 20.0)
            }).collect();
            let start = Instant::now();
            for (query, &expected) in queries.iter().zip(&expected) {
                assert_eq!(uncached(query, &container, 800.0, 400.0, 20.0), expected);
            }
            let before = start.elapsed();
            let mut cache = ContainerQueryMatches::default();
            let start = Instant::now();
            for (query, &expected) in queries.iter().zip(&expected) {
                assert_eq!(cache.matches(query, &container, &[], 800.0, 400.0, 20.0), expected);
            }
            let after = start.elapsed();
            let evaluations = cache.evaluations;
            assert_eq!(evaluations, if label == "repeated" { 1 } else { queries.len() });
            eprintln!("container query cache {label}: evaluations {} -> {evaluations}; warm debug {before:?} -> {after:?}", queries.len());
        }
    }

    #[test]
    fn container_query_cache_keys_live_style_geometry_and_context() {
        let mut container = container();
        let mut cache = ContainerQueryMatches::default();
        let condition = "style(margin: 1em 2rem)";
        assert!(cache.matches(condition, &container, &[], 800.0, 400.0, 20.0));
        assert!(!cache.matches(condition, &container, &[], 800.0, 400.0, 25.0));
        assert!(!cache.matches(condition, &container, &[], 800.0, 400.0, 25.0));
        assert_eq!(cache.evaluations, 2, "negative results must also be cached");
        assert!(Arc::strong_count(&container.style) > 1);
        let previous = container.style.clone();
        Arc::make_mut(&mut container.style).font.font_size = CssLength::Px(48.0);
        assert!(!cache.matches(condition, &container, &[], 800.0, 400.0, 20.0));
        container.style = previous;
        assert!(cache.matches(condition, &container, &[], 800.0, 400.0, 20.0));
        assert!(!cache.matches("style(margin: 0px)", &container, &[], 800.0, 400.0, 20.0));
        assert!(cache.matches("(width > 5vw)", &container, &[], 800.0, 400.0, 20.0));
        assert!(!cache.matches("(width > 5vw)", &container, &[], 3000.0, 400.0, 20.0));
        assert!(cache.matches("(height > 10vh)", &container, &[], 800.0, 400.0, 20.0));
        assert!(!cache.matches("(height > 10vh)", &container, &[], 800.0, 1000.0, 20.0));
        container.width = 25.0;
        assert!(!cache.matches("(width > 5vw)", &container, &[], 800.0, 400.0, 20.0));
        container.width = 100.0;
        container.height = 20.0;
        assert!(!cache.matches("(height > 10vh)", &container, &[], 800.0, 400.0, 20.0));
        container.container_type = ContainerType::Normal;
        assert!(!cache.matches("(width > 5vw)", &container, &[], 800.0, 400.0, 20.0));
        assert!(cache.matches(condition, &container, &[], 800.0, 400.0, 20.0));
    }

    #[test]
    fn container_query_cache_does_not_survive_dirty_cascade_or_rule_changes() {
        let mut doc = crate::html::parse_html(r#"<!doctype html><style>
            html { font-size: 20px; }
            #panel { font-size: 24px; margin: 24px 40px; padding: 24px; }
            .target { color: red; }
            @container style((margin: 1em 2rem) and (padding: 3vw)) {
                .target { color: green; }
            }
            </style><div id=panel><div id=one class=target>x</div>
            <div id=two class=target>x</div></div>"#);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 400.0;
        let colors = |doc: &Document, expected, stage| {
            for id in ["#one", "#two"] {
                assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.text.color, expected, "{stage}: {id}");
            }
        };
        engine.layout(&mut doc, 800.0);
        colors(&doc, Color::rgb(0, 128, 0), "initial");
        engine.invalidate_cascade();
        engine.layout(&mut doc, 1000.0);
        colors(&doc, Color::rgb(255, 0, 0), "viewport changed");
        engine.invalidate_cascade();
        engine.layout(&mut doc, 800.0);
        colors(&doc, Color::rgb(0, 128, 0), "viewport restored");
        let index = doc.stylesheet.rules.iter().position(|rule| !rule.container_condition.is_empty()).unwrap();
        let original = doc.stylesheet.rules[index].container_condition.clone();
        doc.stylesheet.rules[index].container_condition = "style(margin: 0px)".into();
        engine.invalidate_cascade();
        engine.layout(&mut doc, 800.0);
        colors(&doc, Color::rgb(255, 0, 0), "rule changed");
        doc.stylesheet.rules[index].container_condition = original;
        let font_rule = doc.stylesheet.rules.iter_mut().find(|rule| rule.declarations.contains_key("font-size")
            && rule.declarations.contains_key("margin")).unwrap();
        font_rule.declarations.insert("font-size".into(), "48px".into());
        font_rule.compile_declarations();
        engine.invalidate_cascade();
        engine.layout(&mut doc, 800.0);
        colors(&doc, Color::rgb(255, 0, 0), "font changed");
        let font_rule = doc.stylesheet.rules.iter_mut().find(|rule| rule.declarations.contains_key("font-size")
            && rule.declarations.contains_key("margin")).unwrap();
        font_rule.declarations.insert("font-size".into(), "24px".into());
        font_rule.compile_declarations();
        engine.invalidate_cascade();
        engine.layout(&mut doc, 800.0);
        colors(&doc, Color::rgb(0, 128, 0), "font restored");
    }
}

#[cfg(test)]
mod style_range_context_tests {
    use super::*;

    fn by_id<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        fn find<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            node.children.iter().find_map(|child| find(child, id))
        }
        find(node, id).unwrap()
    }

    #[test]
    fn container_style_relative_ranges_use_computed_context_in_document_cascade() {
        for (root_font, width, height, expected) in [
            (20, 800.0, 400.0, Color::rgb(0, 128, 0)),
            (30, 800.0, 400.0, Color::rgb(255, 0, 0)),
            (20, 1000.0, 400.0, Color::rgb(255, 0, 0)),
            (20, 800.0, 600.0, Color::rgb(255, 0, 0)),
        ] {
            let html = format!(r#"<html><head><style>
                html {{ font-size: {root_font}px; }}
                .outer {{ container-name: panel; font-size: 24px;
                    width: 100px; height: 80px; --limit: 128px; --em: 24px; }}
                .other {{ font-size: 40px; }}
                .target {{ font-size: 7px; color: red; background-color: red; }}
                @container panel style(calc(2em + 1rem + 5vw + 5vh) = --limit) {{
                    .target {{ color: green; }}
                }}
                @container panel style((0 < --em <= 1em) and (1rem = 20px)) {{
                    .target {{ background-color: green; }}
                }}
                @container panel style((--em = 24%) or (calc(1em + 1%) = --em)) {{
                    .target {{ color: blue; }}
                }}
            </style></head><body>
                <div class="outer"><div id="target" class="target">x</div></div>
                <div class="outer other"><div id="other" class="target">x</div></div>
            </body></html>"#);
            let mut doc = crate::html::parse_html(&html);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = height;
            engine.layout(&mut doc, width);
            assert_eq!(by_id(&doc.root, "target").style.text.color, expected,
                "root font {root_font}, viewport {width} x {height}");
            assert_eq!(by_id(&doc.root, "other").style.text.color, Color::rgb(255, 0, 0));
            let background = if root_font == 20 { Color::rgb(0, 128, 0) } else { Color::rgb(255, 0, 0) };
            assert_eq!(by_id(&doc.root, "target").style.background.background_color, background);
        }
    }

    #[test]
    fn container_style_relative_range_operands_remain_typed_and_boolean() {
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
        std::sync::Arc::make_mut(&mut style.custom_props).insert("--size".into(), "calc(1em + 1rem + 1vw + 1vh)".into());
        let matches = |condition| evaluate_container_with_context(
            condition, 100.0, 80.0, ContainerType::Normal, Some(&style),
            800.0, 400.0, Some(20.0),
        );
        for condition in [
            "style(--size = 56px)",
            "style(0 < --size <= calc(2em + 8px))",
            "style(56px >= --size > 1em)",
            "style(min(10vw, 20vh) = 80px)",
            "style(max(10vmin, 10vmax) = 80px)",
            "style(clamp(1em, 1rem, 100px) = 24px)",
            "style(10svw = 80px)",
            "style(calc(var(--size) + 1em) = 80px)",
            "style(1vi = 8px)",
            "style(0<--size<=56px)",
            "style(not (--size = 56%))",
            "style((--size = 56px) and ((1rem = 20px) or (1em = 1s)))",
        ] {
            assert!(matches(condition), "{condition}");
        }
        for condition in [
            "style(--size = 56%)", "style(--size = 56)",
            "style(--size = calc(1em + 1%))", "style(--size = 1s)",
            "style(calc(1cqw + 1em) > 0)", "style(1ex > 0)",
            "style(1em + 32px = --size)",
            "style(0 < --size > 1em)",
            "style(not (--size = 56px))",
        ] {
            assert!(!matches(condition), "{condition}");
        }
        assert!(!evaluate_container_with_viewport(
            "style(--size = 56px)", 100.0, 80.0, ContainerType::Normal,
            Some(&style), 800.0, 400.0,
        ));
    }

    #[test]
    fn container_style_logical_viewport_ranges_use_query_container_axes() {
        for mode in [WritingMode::HorizontalTB, WritingMode::VerticalRL, WritingMode::VerticalLR,
            WritingMode::SidewaysRL, WritingMode::SidewaysLR]
        {
            let mut style = ComputedStyle::default();
            style.font.font_size = CssLength::Px(24.0);
            style.text.writing_mode = mode;
            std::sync::Arc::make_mut(&mut style.custom_props)
                .insert("--mixed".into(), "calc(10vi + 5vb)".into());
            let vertical = mode != WritingMode::HorizontalTB;
            let (inline, block, mixed) = if vertical { (40, 80, 80) } else { (80, 40, 100) };
            for (unit, expected) in [("vi", inline), ("vb", block),
                ("svi", inline), ("svb", block), ("lvi", inline), ("lvb", block),
                ("dvi", inline), ("dvb", block)]
            {
                for query in [format!("style(10{unit} = {expected}px)"),
                    format!("style(0 < calc(10{unit} + 1px) <= {}px)", expected + 1)]
                {
                    assert!(evaluate_container_with_context(&query, 999.0, 777.0,
                        ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)),
                        "{mode:?}: {query}");
                }
            }
            assert!(evaluate_container_with_context(&format!("style(--mixed = {mixed}px)"),
                999.0, 777.0, ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)));
            assert_eq!(style.custom_props.get("--mixed").unwrap(), "calc(10vi + 5vb)");
        }
    }

    #[test]
    fn container_style_logical_viewport_declarations_use_query_container_axes() {
        for mode in [WritingMode::HorizontalTB, WritingMode::VerticalRL, WritingMode::VerticalLR,
            WritingMode::SidewaysRL, WritingMode::SidewaysLR]
        {
            let mut style = ComputedStyle::default();
            style.font.font_size = CssLength::Px(24.0);
            style.text.writing_mode = mode;
            let (inline, block) = if mode == WritingMode::HorizontalTB { (80, 40) } else { (40, 80) };
            style.spacing.padding_left = CssLength::Px(inline as f32);
            crate::css::apply_property(&mut style, "margin-left", &format!("calc(10% + {inline}px)"));
            for unit in ["vi", "svi", "lvi", "dvi"] {
                for query in [format!("style(padding-left:10{unit})"),
                    format!("style(padding-left:calc(5{unit} * 2))"),
                    format!("style(margin-left:calc(10% + 10{unit}))")]
                {
                    assert!(evaluate_container_with_context(&query, 999.0, 777.0,
                        ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)),
                        "{mode:?}: {query}");
                }
            }
            for unit in ["vb", "svb", "lvb", "dvb"] {
                style.spacing.padding_left = CssLength::Px(block as f32);
                assert!(evaluate_container_with_context(&format!("style(padding-left:10{unit})"),
                    999.0, 777.0, ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)),
                    "{mode:?}: {unit}");
            }
            assert!(!evaluate_container_with_context("style(padding-left:1cqi)",
                999.0, 777.0, ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)));
        }
    }

    #[test]
    fn container_style_logical_viewport_declarations_cover_nested_paint_values() {
        for (property, actual, query) in [
            ("box-shadow", "1px 2px 40px red", "1px 2px 10vi red"),
            ("text-shadow", "1px 2px 80px blue", "1px 2px 10vb blue"),
            ("filter", "blur(40px)", "blur(10vi)"),
            ("gap", "40px 80px", "10vi 10vb"),
            ("width", "80px", "max(10vi, 10vb)"),
        ] {
            let mut style = ComputedStyle::default();
            style.text.writing_mode = WritingMode::VerticalRL;
            crate::css::apply_property(&mut style, property, actual);
            let condition = format!("style({property}:{query})");
            assert!(evaluate_container_with_context(&condition, 999.0, 777.0,
                ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0)),
                "{condition}");
        }
    }

    #[test]
    fn container_style_logical_viewport_shorthands_keep_percentages_and_cache_context() {
        let mut style = ComputedStyle::default();
        style.text.writing_mode = WritingMode::VerticalRL;
        crate::css::apply_property(&mut style, "padding", "40px 80px");
        crate::css::apply_property(&mut style, "border-radius", "calc(10% + 40px) / 80px");
        let mut panel = ContainerEntry { scroll_state: None, width: 100.0, height: 80.0,
            container_type: ContainerType::Normal, name: "panel".into(),
            style: std::sync::Arc::new(style), attrs: Default::default() };
        let query = "style((padding:10vi 10vb) and (border-radius:calc(10% + 10vi) / 10vb))";
        let mut cache = ContainerQueryMatches::default();
        assert!(cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert!(cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 1);
        assert!(!cache.matches(query, &panel, &[], 800.0, 600.0, 20.0));
        assert_eq!(cache.evaluations, 2);
        assert!(cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 2);
        std::sync::Arc::make_mut(&mut panel.style).text.writing_mode = WritingMode::HorizontalTB;
        assert!(!cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 3);
    }

    #[test]
    fn container_style_logical_viewport_declarations_recompute_in_document_cascade() {
        let mut doc = crate::html::parse_html(r#"<!doctype html><style>
            #panel { container-name:panel; writing-mode:vertical-rl;
                width:200px; height:120px; padding-left:40px; margin-left:calc(10% + 40px);
                border-radius:calc(5% + 2vi) / 2vb; }
            .target { color:red; writing-mode:horizontal-tb; font-size:9px; }
            @container panel style((padding-left:10vi) and (margin-left:calc(10% + 10vi))
                and (border-radius:calc(5% + 2vi) / 2vb)) {
                .target { color:green; }
            }
            </style><div id=panel><div id=target class=target>Probe</div></div>"#);
        let mut engine = crate::layout::LayoutEngine::new();
        for (width, height, mode, expected) in [
            (800.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
            (800.0, 600.0, "vertical-rl", Color::rgb(255, 0, 0)),
            (800.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
            (800.0, 400.0, "horizontal-tb", Color::rgb(255, 0, 0)),
            (400.0, 800.0, "horizontal-tb", Color::rgb(0, 128, 0)),
        ] {
            let rule = doc.stylesheet.rules.iter_mut()
                .find(|rule| rule.declarations.contains_key("container-name")).unwrap();
            rule.declarations.insert("writing-mode".into(), mode.into());
            rule.compile_declarations();
            engine.viewport_h = height;
            engine.invalidate_cascade();
            engine.layout(&mut doc, width);
            assert_eq!(by_id(&doc.root, "target").style.text.color, expected,
                "viewport {width}x{height}, mode={mode}");
            let target = by_id(&doc.root, "target");
            let style = target.style.clone();
            let lines = target.layout.line_cache.as_ptr();
            let rect = target.layout.border_rect;
            engine.reset_layout_call_count();
            engine.layout(&mut doc, width);
            assert_eq!(engine.layout_call_count(), 1, "only the root cache check, no descendant layout");
            let target = by_id(&doc.root, "target");
            assert!(std::sync::Arc::ptr_eq(&target.style, &style));
            assert_eq!(target.layout.line_cache.as_ptr(), lines);
            assert_eq!(target.layout.border_rect, rect);
            assert_eq!(target.style.text.color, expected);
        }
    }

    #[test]
    fn container_unknown_conditions_cache_negative_results_without_hiding_valid_alternatives() {
        let mut style = ComputedStyle::default();
        std::sync::Arc::make_mut(&mut style.custom_props).insert("--on".into(), "ready".into());
        let panel = ContainerEntry { scroll_state: None, width:200.0, height:100.0,
            container_type:ContainerType::Normal, name:"panel".into(),
            style:std::sync::Arc::new(style), attrs: Default::default() };
        let mut cache = ContainerQueryMatches::default();
        for _ in 0..100 {
            assert!(!cache.matches("style((--on:ready) or (future-property:red))", &panel, &[], 800.0, 400.0, 20.0));
            assert!(!cache.matches("not style(future-property:red)", &panel, &[], 800.0, 400.0, 20.0));
            assert!(cache.matches("style(future-property:red), style(--on:ready)", &panel, &[],
                800.0, 400.0, 20.0));
        }
        assert_eq!(cache.evaluations, 3, "one evaluation per condition, not per target");
    }

    #[test]
    fn container_style_logical_viewport_cache_tracks_axes_and_viewport() {
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
        let mut panel = ContainerEntry { scroll_state: None, width: 100.0, height: 80.0,
            container_type: ContainerType::Normal, name: "panel".into(),
            style: std::sync::Arc::new(style), attrs: Default::default() };
        let mut cache = ContainerQueryMatches::default();
        let query = "style(10vi = 80px)";
        assert!(cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert!(cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 1);
        std::sync::Arc::make_mut(&mut panel.style).text.writing_mode = WritingMode::VerticalRL;
        assert!(!cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert!(!cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 2);
        assert!(cache.matches(query, &panel, &[], 800.0, 800.0, 20.0));
        assert_eq!(cache.evaluations, 3);
        assert!(!cache.matches(query, &panel, &[], 800.0, 400.0, 20.0));
        assert_eq!(cache.evaluations, 3, "reuse the already evaluated viewport context");
    }

    #[test]
    fn container_style_logical_viewport_ranges_recompute_in_document_cascade() {
        let mut doc = crate::html::parse_html(r#"<!doctype html><style>
            #panel { container-name: panel; width: 200px; height: 120px;
                writing-mode: vertical-rl; --limit: 40px; }
            .target { color: red; writing-mode: horizontal-tb; }
            @container panel style(--limit = 10vi) { .target { color: green; } }
            </style><div id=panel><div id=target class=target>Probe</div></div>"#);
        let mut engine = crate::layout::LayoutEngine::new();
        for (width, height, mode, expected) in [
            (800.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
            (1000.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
            (800.0, 600.0, "vertical-rl", Color::rgb(255, 0, 0)),
            (800.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
            (800.0, 400.0, "horizontal-tb", Color::rgb(255, 0, 0)),
            (800.0, 400.0, "vertical-rl", Color::rgb(0, 128, 0)),
        ] {
            let rule = doc.stylesheet.rules.iter_mut()
                .find(|rule| rule.declarations.contains_key("container-name")).unwrap();
            rule.declarations.insert("writing-mode".into(), mode.into());
            rule.compile_declarations();
            engine.viewport_h = height;
            engine.invalidate_cascade();
            engine.layout(&mut doc, width);
            assert_eq!(by_id(&doc.root, "target").style.text.color, expected,
                "viewport {width}x{height}, mode={mode}");
            assert_eq!(by_id(&doc.root, "target").style.text.writing_mode, WritingMode::HorizontalTB);
        }
    }
}
