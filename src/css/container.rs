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
    tags: Option<HashMap<&'a str, Vec<usize>>>,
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
                let positions = tags.entry(sibling.tag.as_str()).or_default();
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

fn container_sibling_type_positions(row: &[SiblingInfo], index: Option<&ContainerSiblingIndex<'_>>,
    tag: &str, position: usize,
) -> (usize, usize) {
    if let Some(tags) = index.and_then(|index| index.tags.as_ref()) {
        #[cfg(test)]
        count_container_sibling_work(1);
        let Some(positions) = tags.get(tag) else { return (0, 0); };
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
        sibling.tag == tag
    };
    (row[..position.min(row.len())].iter().filter(|sibling| matches(sibling)).count(),
        row.iter().filter(|sibling| matches(sibling)).count())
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
    pub width: f32,
    pub height: f32,
    pub container_type: crate::types::ContainerType,
    pub name: String,
    pub style: std::sync::Arc<crate::types::ComputedStyle>,
}

pub(crate) struct AppliedContainerStyle {
    rules: Vec<usize>,
    font_basis: Option<[u32; 14]>,
    font_value: Option<CssLength>,
    font_scope: Option<std::sync::Arc<HashMap<String, String>>>,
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
    super::fill_stroke::is_property(id) || matches!(id, properties::PropertyId::Font | properties::PropertyId::FontSize
        | properties::PropertyId::Order | properties::PropertyId::ZIndex | properties::PropertyId::Opacity)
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
        CssValue::IntegerCalculation(node) => calc_has_container_units(node),
        CssValue::OpacityCalculation(node, _) => calc_has_container_units(node),
        CssValue::PreparedPaint(value) => value.has_container_units(),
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

#[derive(Clone, Copy)]
struct FontDependencyFlags {
    direct: bool,
    variable_font: bool,
    variable_units: bool,
}

impl FontDependencyFlags {
    fn from_stylesheet(stylesheet: &Stylesheet) -> Self {
        let direct = stylesheet.rules.iter().any(rule_has_container_font);
        if direct {
            return Self {
                direct,
                variable_font: false,
                variable_units: false,
            };
        }
        Self {
            direct,
            variable_font: stylesheet.rules.iter().any(rule_has_variable_font),
            variable_units: stylesheet
                .variables
                .values()
                .any(|value| raw_has_container_units(value))
                || stylesheet.rules.iter().any(|rule| {
                    rule.declarations
                        .iter()
                        .chain(rule.important_declarations.iter())
                        .any(|(name, value)| {
                            name.starts_with("--") && raw_has_container_units(value)
                        })
                }),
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
                    assert_eq!(doc.get_box_by_id(node).unwrap().style.font_size, expected,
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
        let vertical = entry.style.writing_mode != WritingMode::HorizontalTB;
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

fn rule_resolves_container_font(rule: &CssRule, vars: &HashMap<String, String>) -> bool {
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
                CssValue::IntegerCalculation(node) => calc_has_container_units(node),
                CssValue::OpacityCalculation(node, _) => calc_has_container_units(node),
                CssValue::PreparedPaint(value) => value.has_container_units(),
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
    resolved: HashMap<(usize, usize), (std::sync::Arc<HashMap<String, String>>, bool)>,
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
}

impl ContainerCandidateCache {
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
        scope: &std::sync::Arc<HashMap<String, String>>,
    ) -> bool {
        let key = (index, std::sync::Arc::as_ptr(scope) as usize);
        if let Some((retained, verdict)) = self.resolved.get(&key) {
            if std::sync::Arc::ptr_eq(retained, scope) {
                return *verdict;
            }
        }
        let verdict = rule_resolves_container_font(rule, scope);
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
                matches!((old, new), (Some(old), Some(new)) if old.opacity != new.opacity
                    || old.rare().fill_stroke != new.rare().fill_stroke)
            })
    };
    let copy_context_values = |old: &mut ComputedStyle, new: &ComputedStyle| {
        let changed = old.font_size != new.font_size || old.order != new.order
            || old.z_index != new.z_index || old.z_index_is_auto != new.z_index_is_auto
            || old.opacity != new.opacity || old.rare().fill_stroke != new.rare().fill_stroke
            || state_opacity_changed(old, new);
        old.font_size = new.font_size.clone();
        old.order = new.order;
        old.z_index = new.z_index;
        old.z_index_is_auto = new.z_index_is_auto;
        old.opacity = new.opacity;
        if old.rare().fill_stroke != new.rare().fill_stroke {
            old.rare_mut().fill_stroke = new.rare().fill_stroke.clone();
        }
        for (old, new) in [(&mut old.hover_style, &new.hover_style),
            (&mut old.active_style, &new.active_style), (&mut old.visited_style, &new.visited_style)] {
            if let (Some(old), Some(new)) = (old, new) {
                old.opacity = new.opacity;
                if old.rare().fill_stroke != new.rare().fill_stroke {
                    old.rare_mut().fill_stroke = new.rare().fill_stroke.clone();
                }
            }
        }
        changed
    };
    let mut changed = node.style.font_size != candidate.font_size
        || node.style.order != candidate.order || node.style.z_index != candidate.z_index
        || node.style.z_index_is_auto != candidate.z_index_is_auto || node.style.opacity != candidate.opacity
        || node.style.rare().fill_stroke != candidate.rare().fill_stroke
        || state_opacity_changed(&node.style, candidate);
    macro_rules! copy_pseudo_fonts {
        ($($field:ident),+ $(,)?) => {{
            $(if let (Some(old), Some(new)) = (&node.style.$field, &candidate.$field) {
                if old.font_size != new.font_size || old.order != new.order
                    || old.z_index != new.z_index || old.z_index_is_auto != new.z_index_is_auto
                    || old.opacity != new.opacity || old.rare().fill_stroke != new.rare().fill_stroke
                    || state_opacity_changed(old, new) {
                    changed |= copy_context_values(
                        std::sync::Arc::make_mut(&mut node.style).$field.as_mut().unwrap(), new);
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
    required_type: Option<crate::types::ContainerType>,
}

#[derive(Default)]
struct ContainerQueryMatches {
    // Retain each immutable style snapshot so its address cannot be reused
    // after a cascade changes an ancestor during this traversal.
    results: HashMap<(usize, [u32; 6]), ContainerQueryContext>,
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
        viewport_width: f32,
        viewport_height: f32,
        root_font_px: f32,
    ) -> bool {
        let key = (
            std::sync::Arc::as_ptr(&container.style) as usize,
            [container.width.to_bits(), container.height.to_bits(),
                container.container_type as u32, viewport_width.to_bits(),
                viewport_height.to_bits(), root_font_px.to_bits()],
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
        let matches = evaluate_container_with_context(
            condition, container.width, container.height, container.container_type,
            Some(&container.style), viewport_width, viewport_height, Some(root_font_px),
        );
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

fn query_container_type(condition: &str) -> Option<crate::types::ContainerType> {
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
    if ["height", "block-size", "aspect-ratio", "orientation"]
        .iter()
        .any(|feature| outside_style.contains(feature))
    {
        Some(crate::types::ContainerType::Size)
    } else if ["width", "inline-size"]
        .iter()
        .any(|feature| outside_style.contains(feature))
    {
        Some(crate::types::ContainerType::InlineSize)
    } else {
        None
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
    branches.iter().any(|branch| {
        let container = containers.iter().rev().find(|container| {
            (branch.name.is_empty() || container.name == branch.name)
                && match branch.required_type {
                    Some(crate::types::ContainerType::Size) => {
                        container.container_type == crate::types::ContainerType::Size
                    }
                    Some(crate::types::ContainerType::InlineSize) => {
                        container.container_type != crate::types::ContainerType::Normal
                    }
                    _ => true,
                }
        });
        container.is_some_and(|container| {
            query_matches.matches(
                &branch.condition,
                container,
                viewport_width,
                viewport_height,
                root_font_px,
            )
        })
    })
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
    normal_subjects: Vec<Option<Vec<CssSelector>>>,
    candidate_cache: std::cell::RefCell<ContainerCandidateCache>,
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

fn has_generated_content_inputs(node: &WebCore) -> bool {
    let style = &node.style;
    node.shadow_root.is_some()
        || style.before_style.is_some() || style.after_style.is_some()
        || style.marker_style.is_some() || style.display == Display::ListItem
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

impl PreparedContainerCascade {
    pub(crate) fn new(stylesheet: &Stylesheet) -> Self {
        let font_rules = FontRuleMembership::new(stylesheet.rules.len(), stylesheet.rules.iter()
            .enumerate().filter_map(|(index, rule)|
                (rule_has_container_font(rule) || rule_has_variable_font(rule)).then_some(index)));
        let candidate_cache = std::cell::RefCell::new(ContainerCandidateCache::default());
        let conditions = stylesheet
            .rules
            .iter()
            .map(|rule| {
                std::iter::once(&rule.container_condition)
                    .chain(&rule.nested_container_conditions)
                    .filter(|header| !header.is_empty())
                    .map(|header| {
                        crate::css::value_parse::split_top_level_commas(header)
                            .into_iter()
                            .map(|branch| {
                                let (name, condition) = parse_container_branch_header(branch);
                                ContainerConditionBranch {
                                    name: name.to_owned(),
                                    condition: condition.to_owned(),
                                    required_type: query_container_type(condition),
                                }
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Self {
            conditions,
            font_flags: FontDependencyFlags::from_stylesheet(stylesheet),
            font_dependencies: FontDependencies {
                rules: font_rules,
                resolved: HashMap::new(),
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
            query_matches: ContainerQueryMatches::default(),
            sharing: super::cascade::ShareCache::new(),
            fresh_base_cascade: false,
            normal_subjects: stylesheet.rules.iter().map(necessary_container_subjects).collect(),
            candidate_cache,
        }
    }

    /// Call only on creation, immediately after the canonical full base cascade.
    /// Geometry-only and incremental entry points must retain restoration.
    pub(crate) fn mark_fresh_base_cascade(&mut self) {
        self.fresh_base_cascade = true;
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
            let mut pending = vec![(node, false, super::matching::AncestorBloom::new())];
            while let Some((node, inherited_scope, mut ancestor_bloom)) = pending.pop() {
                // Text inherits from its owner; generated pseudos consume their
                // owner's computed pseudo style. Neither is a selector subject.
                if !node.is_element() || is_matching_fragment(node) {
                    pending.extend(node.children.iter().map(|child|
                        (child, inherited_scope, ancestor_bloom.clone())));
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
                // Layout fragments do not enter the canonical DOM ancestry.
                // Carry real ancestor keys even when that ancestor is not a
                // selected subject; bloom collisions only broaden admission.
                if prune && node.is_element() && !is_matching_fragment(node)
                    && !node.tag.starts_with("::") {
                    if let Some(classes) = node.attributes.get("class") {
                        for class in classes.split_ascii_whitespace() { ancestor_bloom.add(class); }
                    }
                    if let Some(id) = node.attributes.get("id") { ancestor_bloom.add(id); }
                }
                pending.extend(node.children.iter().map(|child| (child, inherited_scope, ancestor_bloom.clone())));
            }
            super::cascade_incremental::match_normalized_tree(
                node, stylesheet, vw, vh, focused_box, keyboard_focus,
                hover_chain, &focus, active_chain, 0, "", Some(&subjects), true,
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
            &mut self.candidates,
            &self.candidate_cache,
            needs_type_position,
            hover_chain,
            active_chain,
            font_units.then_some(&mut self.font_dependencies),
            false,
            false,
            normal_matches,
            &mut self.sharing,
            self.fresh_base_cascade,
            &mut change_diagnostics,
        );
        if let Some(diagnostics) = change_diagnostics { diagnostics.flush(); }
        self.geometry_changed = changes.geometry;
        self.generated_content = changes.generated_content;
        changes.style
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
    candidates: &mut Vec<usize>,
    candidate_cache: &std::cell::RefCell<ContainerCandidateCache>,
    needs_type_position: bool,
    hover_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    mut font_dependencies: Option<&mut FontDependencies>,
    parent_font_changed: bool,
    parent_style_changed: bool,
    normal_matches: Option<&super::cascade::MatchMap>,
    sharing: &mut super::cascade::ShareCache,
    fresh_base_cascade: bool,
    change_diagnostics: &mut Option<ContainerChangeDiagnostics>,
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
            let (type_position, type_total) = container_sibling_type_positions(siblings, sibling_index, &child.tag, position);
            let current = apply_container_cascade_inner(
                child, stylesheet, container_stack, ancestors, position, sibling_count,
                siblings, sibling_index, type_position, type_total, root_font_px, vw, vh,
                focused_box, keyboard_focus, applied_rules, conditions, query_matches, candidates, candidate_cache,
                needs_type_position, hover_chain, active_chain,
                font_dependencies.as_deref_mut(), parent_font_changed, parent_style_changed,
                normal_matches,
                sharing,
                fresh_base_cascade,
                change_diagnostics,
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
    let prior_font = node.style.font_size.clone();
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
        let empty_focus = std::collections::HashSet::new();
        let match_ctx = MatchContext {
            focused_box,
            keyboard_focus,
            type_child_index,
            type_sibling_count,
            html_box: Some(node),
            ancestor_nodes: &[],
            hover_chain,
            focus_within_chain: &empty_focus,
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
            if !stylesheet.media_matches(&rule.media_condition, vw, vh) {
                continue;
            }
            if !conditions[rule_index]
                .iter()
                .all(|branches| container_condition_matches(branches, container_stack, vw, vh, root_font_px, query_matches))
            {
                continue;
            }
            for sel in &rule.selectors {
                if sel.matches_with_ancestors_ctx(
                    node,
                    child_index,
                    sibling_count,
                    ancestors,
                    &match_ctx,
                ) {
                    if rule.pseudo_element == PseudoElement::None {
                        cont_matched.push((rule_index, rule.specificity));
                    }
                    break;
                }
            }
        }
        cont_matched.sort_by_key(|(_, specificity)| *specificity);
        let matched_rules = cont_matched
            .iter()
            .map(|(index, _)| *index)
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
                let empty = HashSet::new();
                let mut sets = normal_matches.and_then(|matches| matches.get(&node.node_id))
                    .cloned().unwrap_or_else(|| super::cascade::match_rules(
                    node, stylesheet, ancestors, &[], child_index, sibling_count,
                    type_child_index, type_sibling_count, vw, vh, focused_box,
                    keyboard_focus, hover_chain, &empty, active_chain, 0, "",
                    siblings.get(..child_index).unwrap_or(&[]), siblings,
                    siblings.get(child_index + 1..).unwrap_or(&[]), &[], candidates, None,
                ));
                sets.matched.extend(matched_container_rules.iter().copied());
                let parent = container_stack.last().map(|entry| &entry.style);
                let query = font_query_sizes(container_stack.iter().rev(), node.style.writing_mode);
                let origin = ContainerEntry {
                    width: node.layout.content_rect.w,
                    height: node.layout.content_rect.h,
                    container_type: node.style.container_type,
                    name: String::new(),
                    style: node.style.clone(),
                };
                let pseudo_query = font_query_sizes(
                    std::iter::once(&origin).chain(container_stack.iter().rev()),
                    node.style.writing_mode,
                );
                let candidate = super::cascade::container_cascade_candidate(
                    node, stylesheet, sets, parent, ancestors, query, pseudo_query,
                    root_font_px, vw, vh, sharing,
                );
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
                    node.style = candidate;
                    node.layout.paint_dirty = true;
                    changed = true;
                }
            }
        }
    }

    if let Some(dependencies) = font_dependencies.as_deref_mut() {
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
                if node.style.font_size != pseudo.font_size {
                    std::sync::Arc::make_mut(&mut node.style).font_size = pseudo.font_size.clone();
                    changed = true;
                    geometry_changed = true;
                }
            }
        } else if !node.is_element() {
            if let Some(parent) = parent {
                if node.style.font_size != parent.font_size {
                    std::sync::Arc::make_mut(&mut node.style).font_size = parent.font_size.clone();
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
                        && stylesheet.media_matches(&stylesheet.rules[*index].media_condition, vw, vh)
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
                let query = font_query_sizes(container_stack.iter().rev(), node.style.writing_mode);
                // A generated pseudo's ancestor chain includes its originating
                // element; the element's own font must still exclude itself.
                let origin = ContainerEntry {
                    width: node.layout.content_rect.w,
                    height: node.layout.content_rect.h,
                    container_type: node.style.container_type,
                    name: String::new(),
                    style: node.style.clone(),
                };
                let pseudo_query = font_query_sizes(
                    std::iter::once(&origin).chain(container_stack.iter().rev()),
                    node.style.writing_mode,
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
                    node.style.writing_mode as u32,
                    pseudo_query.width.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.height.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.inline.unwrap_or(f32::NAN).to_bits(),
                    pseudo_query.block.unwrap_or(f32::NAN).to_bits(),
                ];
                let container_rule_ids: Vec<_> = matched_container_rules
                    .iter()
                    .map(|(_, index, _)| *index)
                    .collect();
                let cached = applied_rules.get(&node.node_id).is_some_and(|entry| {
                    entry.font_basis == Some(basis)
                        && entry.font_value.as_ref() == Some(&node.style.font_size)
                        && entry.font_rules == container_rule_ids
                        && entry.font_scope.as_ref().is_some_and(|scope| {
                            std::sync::Arc::ptr_eq(scope, &node.style.custom_props)
                        })
                });
                if !cached {
                    let empty = HashSet::new();
                    let mut sets = super::cascade::match_rules(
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
                        &empty,
                        active_chain,
                        0,
                        "",
                        &[],
                        &Default::default(),
                        &[],
                        &[],
                        candidates,
                        None,
                    );
                    sets.matched.extend(matched_container_rules.iter().copied());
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
                                if old.rare().fill_stroke != new.rare().fill_stroke)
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
                        entry.font_value = Some(node.style.font_size.clone());
                        entry.font_scope = Some(node.style.custom_props.clone());
                        entry.font_rules = container_rule_ids;
                    }
                }
            }
        }
    }
    let font_changed = prior_font != node.style.font_size;
    generated_content |= has_generated_content_inputs(node);
    // A queried custom property can feed any descendant declaration, not only
    // container-relative fonts. Reuse normal cascading down the affected scope;
    // local declarations and registered-property inheritance remain authoritative.
    let style_changed_for_children = prior_style.custom_props != node.style.custom_props
        || prior_style.order != node.style.order || prior_style.z_index != node.style.z_index
        || prior_style.z_index_is_auto != node.style.z_index_is_auto
        || prior_style.opacity != node.style.opacity
        || (parent_style_changed && prior_style.as_ref() != node.style.as_ref())
        || sharing.inherited_values_changed(&prior_style, &node.style);
    if geometry_changed {
        node.layout.layout_dirty = true;
    }
    if changed {
        node.layout.paint_dirty = true;
    }

    // Update container stack: if this element is a container, push it
    // Push this element as a container ancestor (if it qualifies), recurse, pop.
    let n_children = node.children.len();
    let leaf = n_children == 0;
    #[cfg(test)]
    let leaf = leaf && !discarded_work_tests::reference_enabled();
    if leaf {
        let generated_geometry = finish_container_candidate_pseudos(node, candidate_pseudos_pending);
        if generated_geometry { record_container_generated_change(change_diagnostics, node); }
        geometry_changed |= generated_geometry;
        return ContainerCascadeChanges { style: changed, geometry: geometry_changed, generated_content };
    }
    let pushed_container = !node.tag.starts_with('#');
    if pushed_container {
        #[cfg(test)]
        {
            discarded_work_tests::record(0);
            if n_children == 0 { discarded_work_tests::record(1); }
        }
        container_stack.push(ContainerEntry {
            width: node.layout.content_rect.w,
            height: node.layout.content_rect.h,
            container_type: node.style.container_type,
            name: node.style.container_name.clone(),
            style: node.style.clone(),
        });
    }

    if n_children == 0 {
        if pushed_container {
            container_stack.pop();
        }
        let generated_geometry = finish_container_candidate_pseudos(node, candidate_pseudos_pending);
        if generated_geometry { record_container_generated_change(change_diagnostics, node); }
        geometry_changed |= generated_geometry;
        return ContainerCascadeChanges {style: changed, geometry: geometry_changed, generated_content};
    }

    // Push this element as an ancestor for children (mirrors apply_cascade_inner).
    ancestors.push(AncestorInfo {
        tag: node.tag.clone(),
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
            .map(|c| container_child_type_tag(&c.tag))
            .collect();
        let mut type_running: HashMap<&str, usize> = HashMap::new();
        let type_counts: Vec<usize> = child_tags
            .iter()
            .map(|tag| {
                let slot = type_running.entry(tag.as_ref()).or_insert(0);
                let idx = *slot;
                *slot += 1;
                idx
            })
            .collect();
        let type_totals: Vec<usize> = child_tags
            .iter()
            .map(|tag| *type_running.get(tag.as_ref()).unwrap_or(&0))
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
    let mut element_index = 0;
    for (i, child) in node.children.iter_mut().enumerate() {
        let position = container_sibling_position(&child_siblings, child_row_index.as_ref(), child.node_id, element_index);
        if child.is_element() { element_index += 1; }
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
            candidates,
            candidate_cache,
            needs_type_position,
            hover_chain,
            active_chain,
            font_dependencies.as_deref_mut(),
            font_changed,
            style_changed_for_children,
            normal_matches,
            sharing,
            fresh_base_cascade,
            change_diagnostics,
        );
        changed |= c.style;
        geometry_changed |= c.geometry;
        generated_content |= c.generated_content;
    }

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

    ancestors.pop();
    if pushed_container {
        container_stack.pop();
    }
    ContainerCascadeChanges {style: changed, geometry: geometry_changed, generated_content}
}

#[cfg(test)]
mod container_element_subject_tests {
    use super::*;

    fn enclosing_container() -> ContainerEntry {
        let mut style = ComputedStyle::default();
        style.container_type = ContainerType::InlineSize;
        ContainerEntry { width: 200.0, height: 100.0,
            container_type: ContainerType::InlineSize, name: String::new(),
            style: std::sync::Arc::new(style) }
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
        assert_eq!(owner.style.color, Color::rgb(255, 0, 0));
        assert_eq!(after.color, Color::rgb(255, 0, 0));
        assert_eq!(after.custom_props.get("--tone").map(String::as_str), Some("red"));
        assert_eq!(after.display, before.display);
        assert_eq!(after.padding_left, before.padding_left);
        assert_eq!(after.border_left_width, before.border_left_width);
        assert_eq!(after.border_left_color, before.border_left_color);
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
        assert_eq!(pseudo.style.display, computed.display);
        assert_eq!(pseudo.style.padding_left, CssLength::Px(4.0));
        assert_eq!(pseudo.style.font_size, CssLength::Px(4.0));
        assert!(!applied.contains_key(&pseudo.node_id));
        // Re-enter nonfresh settlement: the universal query must not recascade
        // this generated box as though it were an ordinary DOM element.
        let mut next = PreparedContainerCascade::new(&sheet);
        let mut next_applied = HashMap::new();
        next.apply_with_interaction(&mut owner, &sheet, &[enclosing_container()],
            &[], 0, 1, 0, 1, 16.0, 800.0, 600.0, 0, false, &mut next_applied, &empty, &empty);
        let pseudo = owner.children.iter().find(|child| child.tag == "::before").unwrap();
        assert_eq!(pseudo.style.display, Display::Block);
        assert_eq!(pseudo.style.padding_left, CssLength::Px(4.0));
        assert_eq!(pseudo.style.font_size, CssLength::Px(4.0));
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
                        line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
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
            <div style='display:contents'><div class=item>Contents</div></div><span>Text inheritance</span></section></div>";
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
                                for tag in ["SPAN", "span", "missing"] {
                                    assert_eq!(container_sibling_type_positions(row, index.as_ref(), tag, actual),
                                        (row[..actual.min(row.len())].iter().filter(|node| node.tag == tag).count(),
                                            row.iter().filter(|node| node.tag == tag).count()));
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
                    assert_eq!(first.style.padding_left, CssLength::Px(if active { 4.0 } else { 1.0 }),
                        "custom-property query transition active={active} linear={linear} DPR={scale}");
                    assert_eq!(second.style.padding_left, CssLength::Px(if active { 7.0 } else { 1.0 }),
                        "nth-child query transition active={active} linear={linear} DPR={scale}");
                    assert_eq!(second_div.style.background_color,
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
                assert_ne!(doc.find_webcore(first).unwrap().style.color,
                    doc.find_webcore(second).unwrap().style.color,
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
                    assert_eq!(crate::dom::query_selector(&doc.root, "[data-owner=yes] .child").unwrap().style.width,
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
                    assert_eq!(doc.find_webcore(subject).unwrap().style.align_self,
                        if width >= 300.0 { AlignSelf::FlexEnd } else { AlignSelf::Auto });
                    assert_eq!(crate::dom::query_selector(&doc.root, ".caption").unwrap().style.padding_left,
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
            assert_eq!(style.width, CssLength::Px(expected));
            assert_eq!(style.height, CssLength::Px(expected));
            assert_eq!(style.padding_top, CssLength::Px(3.0));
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
                assert_eq!(filtered.find_webcore(second).unwrap().style.width, CssLength::Px(9.0));
                assert_eq!(filtered.find_webcore(second).unwrap().style.height, CssLength::Px(9.0));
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
            assert_eq!(filtered.find_webcore(second).unwrap().style.font_size, CssLength::Px(width / 10.0));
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
            assert_eq!((style.flex_grow, style.flex_shrink), (2.0, 3.0), "{value}");
            assert_eq!(style.flex_basis, CssLength::Px(40.0));
        }
        for value in ["row column", "nowrap wrap"] {
            apply_property(&mut style, "flex-flow", value);
            assert_eq!(style.flex_direction, FlexDirection::Column);
            assert_eq!(style.flex_wrap, FlexWrap::Wrap);
        }
        apply_property(&mut style, "flex", "30% 2");
        assert_eq!((style.flex_grow, style.flex_shrink), (2.0, 1.0));
        assert_eq!(style.flex_basis, CssLength::Percent(30.0));
        apply_property(&mut style, "flex", "3");
        assert_eq!((style.flex_grow, style.flex_shrink), (3.0, 1.0));
        assert_eq!(style.flex_basis, CssLength::Zero);
        apply_property(&mut style, "flex", "0");
        assert_eq!((style.flex_grow, style.flex_shrink), (0.0, 1.0));
        assert_eq!(style.flex_basis, CssLength::Zero);
        apply_property(&mut style, "flex", "0 0 0");
        assert_eq!((style.flex_grow, style.flex_shrink), (0.0, 0.0));
        assert_eq!(style.flex_basis, CssLength::Zero);
        apply_property(&mut style, "flex-flow", "wrap-reverse");
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.flex_wrap, FlexWrap::WrapReverse);
        apply_property(&mut style, "flex-flow", "COLUMN");
        assert_eq!(style.flex_direction, FlexDirection::Column);
        assert_eq!(style.flex_wrap, FlexWrap::Nowrap);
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
        assert_eq!(target.style.color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.background_color, Color::rgb(0, 128, 0));
        let mut style = ComputedStyle::default();
        style.font_size = CssLength::Px(24.0);
        let query = |style: &ComputedStyle, condition| evaluate_container_with_context(
            condition, 100.0, 80.0, ContainerType::Normal, Some(style), 800.0, 400.0, Some(20.0));
        assert!(query(&style, "style(flex: initial)"));
        assert!(query(&style, "style(flex-flow: initial)"));
        apply_property(&mut style, "flex", "1");
        assert!(query(&style, "style(flex: 1 1 0px)"));
        assert!(!query(&style, "style(flex: 1 1 0%)"));
        apply_property(&mut style, "flex", "0");
        assert!(query(&style, "style(flex: 0 1 0px)"));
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
            assert_eq!(get("label").style.font_size, CssLength::Px(size));
            assert_eq!(get("slide").style.padding_top, CssLength::Px(7.0));
            assert_eq!(get("second").style.padding_bottom, CssLength::Px(3.0));
            assert_eq!(get("second").style.border_top_width, CssLength::Px(2.0));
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
            assert_eq!(style.width, CssLength::Px(expected), "container width={width}");
            assert_eq!(style.height, CssLength::Px(4.0), "non-inherited registered property");
            assert!(!prepared.apply_with_interaction(&mut doc.root, &doc.stylesheet,
                &[], &[], 0, 1, 0, 1, 16.0, 1170.0, 600.0, 0, false,
                &mut applied, &HashSet::new(), &HashSet::new()), "settled width={width}");
        }
    }

    fn container() -> ContainerEntry {
        let mut style = ComputedStyle::default();
        style.font_size = CssLength::Px(24.0);
        apply_property(&mut style, "margin", "24px 40px");
        ContainerEntry {
            width: 100.0, height: 80.0, container_type: ContainerType::Size,
            name: "panel".into(), style: Arc::new(style),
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
                required_type: query_container_type(condition),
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
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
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
                assert_eq!(active.style.padding_left, CssLength::Px(4.0));
                let ordinary = crate::dom::query_selector(&doc.root, ".item").unwrap();
                assert_eq!(ordinary.style.padding_left, CssLength::Px(2.0));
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
                assert_eq!(crate::dom::query_selector(&fresh.root, selector).unwrap().style.padding_left,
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
            assert_eq!(doc.find_webcore(item).unwrap().style.padding_left, CssLength::Px(8.0));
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
            assert_eq!(doc.find_webcore(item).unwrap().style.padding_left,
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
                    Arc::make_mut(&mut doc.find_webcore_mut(scope).unwrap().style).color = Color::rgb(1, 2, 3);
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
                assert_eq!(item.style.padding_left, CssLength::Px(gap), "registered variable turn {turn}");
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
                4 => { Arc::make_mut(&mut panel.style).font_size = CssLength::Px(48.0); }
                5 => { panel.height = 20.0; }
                6 => { panel.container_type = ContainerType::Normal; }
                7 => { panel = container(); panel.style = original.clone(); }
                _ => {}
            }
            for query in queries {
                let expected = uncached(query, &panel, vw, vh, root);
                let before = cache.evaluations;
                assert_eq!(cache.matches(query, &panel, vw, vh, root), expected);
                assert_eq!(cache.evaluations, before + usize::from(stage != 7));
                assert_eq!(cache.matches(query, &panel, vw, vh, root), expected);
                assert_eq!(cache.evaluations, before + usize::from(stage != 7));
            }
        }
        assert_eq!(cache.evaluations, 21);
        assert_eq!(original.font_size, CssLength::Px(24.0), "retained pre-COW snapshot stays exact");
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
                assert_eq!(cache.matches(query, &container, 800.0, 400.0, 20.0), expected);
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
        assert!(cache.matches(condition, &container, 800.0, 400.0, 20.0));
        assert!(!cache.matches(condition, &container, 800.0, 400.0, 25.0));
        assert!(!cache.matches(condition, &container, 800.0, 400.0, 25.0));
        assert_eq!(cache.evaluations, 2, "negative results must also be cached");
        assert!(Arc::strong_count(&container.style) > 1);
        let previous = container.style.clone();
        Arc::make_mut(&mut container.style).font_size = CssLength::Px(48.0);
        assert!(!cache.matches(condition, &container, 800.0, 400.0, 20.0));
        container.style = previous;
        assert!(cache.matches(condition, &container, 800.0, 400.0, 20.0));
        assert!(!cache.matches("style(margin: 0px)", &container, 800.0, 400.0, 20.0));
        assert!(cache.matches("(width > 5vw)", &container, 800.0, 400.0, 20.0));
        assert!(!cache.matches("(width > 5vw)", &container, 3000.0, 400.0, 20.0));
        assert!(cache.matches("(height > 10vh)", &container, 800.0, 400.0, 20.0));
        assert!(!cache.matches("(height > 10vh)", &container, 800.0, 1000.0, 20.0));
        container.width = 25.0;
        assert!(!cache.matches("(width > 5vw)", &container, 800.0, 400.0, 20.0));
        container.width = 100.0;
        container.height = 20.0;
        assert!(!cache.matches("(height > 10vh)", &container, 800.0, 400.0, 20.0));
        container.container_type = ContainerType::Normal;
        assert!(!cache.matches("(width > 5vw)", &container, 800.0, 400.0, 20.0));
        assert!(cache.matches(condition, &container, 800.0, 400.0, 20.0));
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
                assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.color, expected, "{stage}: {id}");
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
            assert_eq!(by_id(&doc.root, "target").style.color, expected,
                "root font {root_font}, viewport {width} x {height}");
            assert_eq!(by_id(&doc.root, "other").style.color, Color::rgb(255, 0, 0));
            let background = if root_font == 20 { Color::rgb(0, 128, 0) } else { Color::rgb(255, 0, 0) };
            assert_eq!(by_id(&doc.root, "target").style.background_color, background);
        }
    }

    #[test]
    fn container_style_relative_range_operands_remain_typed_and_boolean() {
        let mut style = ComputedStyle::default();
        style.font_size = CssLength::Px(24.0);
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
            "style(0<--size<=56px)",
            "style(not (--size = 56%))",
            "style((--size = 56px) and ((1rem = 20px) or (1em = 1s)))",
        ] {
            assert!(matches(condition), "{condition}");
        }
        for condition in [
            "style(--size = 56%)", "style(--size = 56)",
            "style(--size = calc(1em + 1%))", "style(--size = 1s)",
            "style(calc(1cqw + 1em) > 0)", "style(1ex > 0)", "style(1vi > 0)",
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
}
