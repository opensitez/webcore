//! `@page` selectors and page-context descriptors (css-page-3 §3, §5, §7).
//!
//! Page rules are parsed into validated selector lists; a rule whose prelude
//! is not a `<page-selector-list>` is dropped like any invalid at-rule.
//! [`Stylesheet::resolve_page`] cascades the matching rules for one page by
//! page-selector specificity and resolves the page box size, orientation and
//! margins. Pagination itself (fragmenting the document across pages and
//! laying out page-margin boxes) is not implemented.

use super::rule::PageRule;
use super::stylesheet::Stylesheet;

/// One `<page-selector>`: an optional page name and its page pseudo-classes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageSelector {
    pub name: Option<String>,
    pub first: u8,
    pub blank: u8,
    pub left: u8,
    pub right: u8,
}

impl PageSelector {
    /// css-page-3 §3.3 specificity: (named, `:first`/`:blank` count,
    /// `:left`/`:right` count), compared lexicographically.
    pub fn specificity(&self) -> (u32, u32, u32) {
        (
            self.name.is_some() as u32,
            u32::from(self.first) + u32::from(self.blank),
            u32::from(self.left) + u32::from(self.right),
        )
    }

    pub fn matches(&self, page: &PageInfo<'_>) -> bool {
        self.name.as_deref().is_none_or(|name| page.name == Some(name))
            && (self.first == 0 || page.index == 0)
            && (self.blank == 0 || page.blank)
            && (self.left == 0 || page.left)
            && (self.right == 0 || !page.left)
    }

    pub fn serialize(&self) -> String {
        let mut text = self.name.as_deref().map(super::syntax::serialize_identifier).unwrap_or_default();
        for (count, pseudo) in [(self.first, ":first"), (self.blank, ":blank"),
            (self.left, ":left"), (self.right, ":right")]
        {
            for _ in 0..count {
                text.push_str(pseudo);
            }
        }
        text
    }
}

/// `<page-selector-list>`; an empty prelude is an empty list that matches
/// every page. Returns `None` for an invalid prelude.
///
/// Follows the css-page-3 grammar, which allows selector lists and several
/// pseudo-classes per selector (`foo:first:left`). Chrome drops those rules
/// and accepts only `<ident>? <pseudo-page>?`.
pub fn parse_page_selector_list(prelude: &str) -> Option<Vec<PageSelector>> {
    parse_page_selector_list_with_text(prelude).map(|(selectors, _)| selectors)
}

/// Preserve the authored order of validated pseudo-classes in CSSOM text.
pub(super) fn parse_page_selector_list_with_text(prelude: &str) -> Option<(Vec<PageSelector>, String)> {
    let prelude = prelude.trim_matches(|c: char| c.is_ascii_whitespace());
    let mut selectors = Vec::new();
    let mut serialized = String::with_capacity(prelude.len());
    if prelude.is_empty() {
        return Some((selectors, serialized));
    }
    for (index, text) in prelude.split(',').enumerate() {
        if index != 0 {
            serialized.push_str(", ");
        }
        selectors.push(parse_page_selector(text, &mut serialized)?);
    }
    Some((selectors, serialized))
}

fn parse_page_selector(text: &str, serialized: &mut String) -> Option<PageSelector> {
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let mut selector = PageSelector::default();
    let mut rest = text;
    if !rest.starts_with(':') {
        let (name, end) = super::syntax::consume_identifier(rest)?;
        serialized.push_str(&super::syntax::serialize_identifier(&name));
        selector.name = Some(name);
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        // Components of one page selector are not separated by whitespace.
        let after_colon = rest.strip_prefix(':')?;
        let (pseudo, end) = super::syntax::consume_identifier(after_colon)?;
        let pseudo = pseudo.to_ascii_lowercase();
        let count = match pseudo.as_str() {
            "first" => &mut selector.first,
            "blank" => &mut selector.blank,
            "left" => &mut selector.left,
            "right" => &mut selector.right,
            _ => return None,
        };
        *count = count.saturating_add(1);
        serialized.push(':');
        serialized.push_str(&pseudo);
        rest = &after_colon[end..];
    }
    (selector.name.is_some() || selector.specificity() != (0, 0, 0)).then_some(selector)
}

/// The page being styled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageInfo<'a> {
    /// Zero-based page index; page 0 matches `:first`.
    pub index: usize,
    /// The page's used page name (from the `page` property), if any.
    pub name: Option<&'a str>,
    /// The page is a blank page inserted by a forced break.
    pub blank: bool,
    /// Left page (`:left`); otherwise a right page.
    pub left: bool,
}

impl<'a> PageInfo<'a> {
    /// Physical page sides alternate from the first printed sheet.
    pub fn nth(index: usize, first_left: bool) -> Self {
        Self { index, name: None, blank: false, left: (index % 2 == 1) != first_left }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageOrientation {
    #[default]
    Upright,
    RotateLeft,
    RotateRight,
}

/// A cascaded page context.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPage {
    /// Page box size in CSS px.
    pub width: f32,
    pub height: f32,
    /// `page-orientation`, applied when the page is presented.
    pub orientation: PageOrientation,
    /// Page margins in px: top, right, bottom, left.
    pub margin: [f32; 4],
    /// The winning value of every page-context declaration, by name.
    pub declarations: Vec<(String, String)>,
    /// Per page-margin box (`top-left`, … lowercase at-rule names without
    /// `@`), the winning value of each of its declarations, by name; boxes
    /// in first-declared order (css-page-3 §4).
    pub margin_boxes: Vec<(String, Vec<(String, String)>)>,
    /// The margins declared `auto` (top, right, bottom, left), which share
    /// what a `width`/`height`-sized page area leaves (`paged::page_geometry`).
    pub auto_margin: [bool; 4],
    /// What viewport units in the page context refer to: the default page
    /// box (the print settings' size; WPT css-page `page-size-015-print`).
    pub viewport: (f32, f32),
    /// The printer's safe printable inset (top, right, bottom, left), which
    /// `page-margin-safety` adds or clamps to (margin boxes too).
    pub inset: [f32; 4],
}

/// `size: auto` uses the UA default sheet size: US Letter portrait, as Chrome
/// does for an en-US locale without a printer.
pub const DEFAULT_PAGE_SIZE: (f32, f32) = (816.0, 1056.0);

const PX_PER_MM: f32 = 96.0 / 25.4;

/// css-page-3 §7.1 `<page-size>` keywords, portrait width × height in px.
fn page_size_keyword(name: &str) -> Option<(f32, f32)> {
    let mm = |w: f32, h: f32| Some((w * PX_PER_MM, h * PX_PER_MM));
    match name.to_ascii_lowercase().as_str() {
        "a5" => mm(148.0, 210.0),
        "a4" => mm(210.0, 297.0),
        "a3" => mm(297.0, 420.0),
        "b5" => mm(176.0, 250.0),
        "b4" => mm(250.0, 353.0),
        "jis-b5" => mm(182.0, 257.0),
        "jis-b4" => mm(257.0, 364.0),
        "letter" => Some((816.0, 1056.0)),
        "legal" => Some((816.0, 1344.0)),
        "ledger" => Some((1056.0, 1632.0)),
        _ => None,
    }
}

/// Parses `size: <length [0,∞]>{1,2} | auto | [ <page-size> || [ portrait | landscape ] ]`
/// into a page box size. Relative lengths resolve against the 16px initial
/// font of the page context. Returns `None` for an invalid value.
pub fn parse_page_size(value: &str) -> Option<(f32, f32)> {
    parse_page_size_with(value, DEFAULT_PAGE_SIZE)
}

/// `parse_page_size` where `auto` (and an orientation without a size
/// keyword) means `default`, the size the print settings choose.
fn parse_page_size_with(value: &str, default: (f32, f32)) -> Option<(f32, f32)> {
    parse_page_size_in(value, default, (0.0, 0.0))
}

/// `parse_page_size_with` with viewport units against `viewport`.
fn parse_page_size_in(value: &str, default: (f32, f32), viewport: (f32, f32)) -> Option<(f32, f32)> {
    let tokens: Vec<&str> = super::syntax::split_component_values(value);
    let length = |token: &str| {
        let length = super::value_parse::parse_length_checked(token)?;
        if matches!(length, crate::types::CssLength::Auto | crate::types::CssLength::Percent(_)) {
            return None;
        }
        let px = length.resolve_vp(16.0, 0.0, 16.0, viewport.0, viewport.1);
        (px.is_finite() && px >= 0.0).then_some(px)
    };
    match tokens.as_slice() {
        [single] if single.eq_ignore_ascii_case("auto") => Some(default),
        [single] if length(single).is_some() => length(single).map(|px| (px, px)),
        [width, height] if length(width).is_some() && length(height).is_some() => {
            Some((length(width)?, length(height)?))
        }
        tokens if (1..=2).contains(&tokens.len()) => {
            let mut size = None;
            let mut orientation = None;
            for token in tokens {
                if let Some(keyword) = page_size_keyword(token) {
                    if size.replace(keyword).is_some() {
                        return None;
                    }
                } else if token.eq_ignore_ascii_case("portrait") || token.eq_ignore_ascii_case("landscape") {
                    if orientation.replace(token.eq_ignore_ascii_case("landscape")).is_some() {
                        return None;
                    }
                } else {
                    return None;
                }
            }
            let (width, height) = size.unwrap_or(default);
            let (short, long) = (width.min(height), width.max(height));
            Some(match orientation {
                Some(true) => (long, short),
                Some(false) => (short, long),
                None => (width, height),
            })
        }
        _ => None,
    }
}

pub(crate) fn parse_page_orientation(value: &str) -> Option<PageOrientation> {
    match value.trim().to_ascii_lowercase().as_str() {
        "upright" => Some(PageOrientation::Upright),
        "rotate-left" => Some(PageOrientation::RotateLeft),
        "rotate-right" => Some(PageOrientation::RotateRight),
        _ => None,
    }
}

/// A page margin: `auto` is zero; percentages refer to the page box width
/// for horizontal margins and its height for vertical ones (css-page-3 §5.3).
fn parse_page_margin(value: &str, basis: f32, viewport: (f32, f32)) -> Option<f32> {
    let length = super::value_parse::parse_length_checked(value)?;
    if matches!(length, crate::types::CssLength::Auto) {
        return Some(0.0);
    }
    let px = length.resolve_vp(16.0, basis, 16.0, viewport.0, viewport.1);
    px.is_finite().then_some(px)
}

impl PageRule {
    /// The highest specificity among this rule's selectors that match
    /// `page`, or `None` when the rule does not apply to it.
    pub fn match_specificity(&self, page: &PageInfo<'_>) -> Option<(u32, u32, u32)> {
        if self.selectors.is_empty() {
            return Some((0, 0, 0));
        }
        self.selectors.iter().filter(|selector| selector.matches(page))
            .map(PageSelector::specificity).max()
    }
}

impl Stylesheet {
    /// Cascades the page rules that match `page` and resolves its page box.
    /// Normal declarations sort by specificity then source order, and
    /// `!important` declarations override them in the same order.
    pub fn resolve_page(&self, page: &PageInfo<'_>) -> ResolvedPage {
        self.resolve_page_with(page, DEFAULT_PAGE_SIZE, [0.0; 4])
    }

    /// `resolve_page` with the print settings' page size and margins
    /// (top, right, bottom, left) for `size: auto` and for each margin no
    /// rule declares.
    pub fn resolve_page_with(&self, page: &PageInfo<'_>, default_size: (f32, f32),
        default_margin: [f32; 4]) -> ResolvedPage {
        self.resolve_page_with_inset(page, default_size, default_margin, default_margin)
    }

    /// `resolve_page_with` where the printer's safe printable inset (top,
    /// right, bottom, left) is `inset` (`page-margin-safety`).
    pub fn resolve_page_with_inset(&self, page: &PageInfo<'_>, default_size: (f32, f32),
        default_margin: [f32; 4], inset: [f32; 4]) -> ResolvedPage {
        self.resolve_page_with_inset_and_writing_mode(page, default_size, default_margin, inset,
            crate::types::WritingMode::HorizontalTB, crate::types::Direction::LTR)
    }

    /// The page context inherits its axes from the root flow. Resolve its
    /// own axis declarations before cascading logical margin and padding
    /// together with their physical counterparts (css-logical-1 §4).
    pub fn resolve_page_with_inset_and_writing_mode(&self, page: &PageInfo<'_>, default_size: (f32, f32),
        default_margin: [f32; 4], inset: [f32; 4], writing_mode: crate::types::WritingMode,
        direction: crate::types::Direction) -> ResolvedPage {
        // Cascade order: layer (later layers and then unlayered rules win
        // for normal declarations; the reverse for `!important` ones,
        // css-cascade-5 §6.4.4), then specificity, then source order.
        let mut matched: Vec<(u32, (u32, u32, u32), usize)> = self.page_rules.iter().enumerate()
            .filter_map(|(index, rule)| rule.match_specificity(page)
                .map(|spec| (self.layer_rank(&rule.layer), spec, index)))
            .collect();
        matched.sort();
        let mut matched_important = matched.clone();
        matched_important.sort_by_key(|&(rank, spec, index)| (std::cmp::Reverse(rank), spec, index));
        let ordered = [(false, &matched), (true, &matched_important)].into_iter()
            .flat_map(|(important, rules)| rules.iter().map(move |&(rank, _, index)| {
                let rule = &self.page_rules[index];
                let block = if important { &rule.important_declarations } else { &rule.declarations };
                (rank, block)
            }));
        let writing_mode = page_axis(ordered.clone(), "writing-mode", writing_mode,
            crate::types::WritingMode::HorizontalTB, super::property_defs::parse_writing_mode);
        let direction = page_axis(ordered.clone(), "direction", direction,
            crate::types::Direction::LTR, super::property_defs::parse_direction);
        let mut declarations: Vec<(String, String)> = Vec::new();
        let mut set = |name: &str, value: &str| {
            let name = name.to_ascii_lowercase();
            match declarations.iter_mut().find(|(existing, _)| *existing == name) {
                Some(entry) => entry.1 = value.to_owned(),
                None => declarations.push((name, value.to_owned())),
            }
        };
        for (_, block) in ordered {
            for (name, value) in block.iter() {
                expand_page_declaration(name, value, writing_mode, direction, &mut set);
            }
        }
        // Margin rules cascade like their page rules: by the page rule's
        // specificity and order, `!important` last (css-page-3 §4).
        let mut margin_boxes: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for important in [false, true] {
            for &(_, _, index) in if important { &matched_important } else { &matched } {
                for rule in &self.page_rules[index].margin_rules {
                    let name = rule.name.trim_start_matches('@').to_ascii_lowercase();
                    let entry = match margin_boxes.iter().position(|(existing, _)| *existing == name) {
                        Some(at) => at,
                        None => { margin_boxes.push((name, Vec::new())); margin_boxes.len() - 1 }
                    };
                    let block = if important { &rule.important_declarations } else { &rule.declarations };
                    let target = &mut margin_boxes[entry].1;
                    for (property, value) in block.iter() {
                        let property = property.to_ascii_lowercase();
                        match target.iter_mut().find(|(existing, _)| *existing == property) {
                            Some(slot) => slot.1 = value.to_owned(),
                            None => target.push((property, value.to_owned())),
                        }
                    }
                }
            }
        }
        let get = |name: &str| declarations.iter().find(|(key, _)| key == name).map(|(_, v)| v.as_str());
        // Viewport units refer to the default page box (Chrome; WPT css-page
        // `page-size-015/016/017-print.tentative`; csswg-drafts #5437).
        let viewport = default_size;
        let (width, height) = get("size").and_then(|value| parse_page_size_in(value, default_size, viewport))
            .unwrap_or(default_size);
        let orientation = get("page-orientation").and_then(parse_page_orientation).unwrap_or_default();
        let margin = [("margin-top", height), ("margin-right", width),
            ("margin-bottom", height), ("margin-left", width)]
            .map(|(name, basis)| get(name).and_then(|value| parse_page_margin(value, basis, viewport)));
        let auto_margin = ["margin-top", "margin-right", "margin-bottom", "margin-left"]
            .map(|name| get(name).is_some_and(|value| value.trim().eq_ignore_ascii_case("auto")));
        let mut margin = [0, 1, 2, 3].map(|side| margin[side].unwrap_or(default_margin[side]));
        // `page-margin-safety` (csswg-drafts PR 13190, tentative; Chrome):
        // the printer's safe printable inset, taken as the host's default
        // page margin (0.5in in WPT print), is added to each margin (`add`)
        // or is each margin's minimum (`clamp`) (WPT css-page
        // `tentative/safe-printable-inset-001/002`).
        let declared = margin;
        match get("page-margin-safety").map(|value| value.trim().to_ascii_lowercase()).as_deref() {
            Some("add") => for side in 0..4 { margin[side] += inset[side]; },
            Some("clamp") => for side in 0..4 { margin[side] = margin[side].max(inset[side]); },
            _ => {}
        }
        // An inset that leaves no page area on an axis is not applied there:
        // a page must hold content (WPT css-page
        // `tentative/safe-printable-inset-large-crash-print`, 100cm).
        for (start, end, size) in [(0, 2, height), (3, 1, width)] {
            if margin[start] + margin[end] >= size && declared[start] + declared[end] < size {
                (margin[start], margin[end]) = (declared[start], declared[end]);
            }
        }
        ResolvedPage { width, height, orientation, margin, declarations, margin_boxes, auto_margin, viewport, inset }
    }
}

/// Resolve an inherited page axis property in cascade order. Axis values
/// are computed before logical and physical edge declarations are paired.
fn page_axis<'a, T: Copy>(
    ordered: impl DoubleEndedIterator<Item = (u32, &'a super::rule::Declarations)>,
    property: &str,
    inherited: T,
    initial: T,
    parse: fn(&str) -> Option<T>,
) -> T {
    let mut reverted_layers = Vec::new();
    for (rank, block) in ordered.rev() {
        if reverted_layers.contains(&rank) { continue; }
        for (name, value) in block.iter().rev() {
            if !name.eq_ignore_ascii_case(property) { continue; }
            match super::rule::css_wide_keyword(value) {
                Some("initial") => return initial,
                Some("inherit" | "unset" | "revert") => return inherited,
                Some("revert-layer") => {
                    reverted_layers.push(rank);
                    break;
                }
                Some("revert-rule") => break,
                _ => if let Some(value) = parse(value) { return value; },
            }
        }
    }
    inherited
}

/// Record one page-context declaration. Edge shorthands expand before
/// winning longhands are picked, so physical and logical sides can override
/// each other in cascade order.
fn expand_page_declaration(name: &str, value: &str, writing_mode: crate::types::WritingMode,
    direction: crate::types::Direction, set: &mut impl FnMut(&str, &str)) {
    use crate::types::{PhysicalSide, block_start_side, inline_start_side, opposite};
    let lower = name.to_ascii_lowercase();
    let edge_names = [
        ("margin", ["margin-top", "margin-right", "margin-bottom", "margin-left"]),
        ("padding", ["padding-top", "padding-right", "padding-bottom", "padding-left"]),
    ];
    for (group, physical) in edge_names {
        let suffix = if lower == group { "" } else if let Some(suffix) =
            lower.strip_prefix(group).and_then(|rest| rest.strip_prefix('-'))
        {
            suffix
        } else {
            continue;
        };
        let inline_start = inline_start_side(writing_mode, direction);
        let block_start = block_start_side(writing_mode);
        let side_index = |side| match side {
            PhysicalSide::Top => 0,
            PhysicalSide::Right => 1,
            PhysicalSide::Bottom => 2,
            PhysicalSide::Left => 3,
        };
        let inline = [inline_start, opposite(inline_start)].map(side_index);
        let block = [block_start, opposite(block_start)].map(side_index);
        let sides: &[usize] = match suffix {
            "" => &[0, 1, 2, 3],
            "top" => &[0],
            "right" => &[1],
            "bottom" => &[2],
            "left" => &[3],
            "inline" => &inline,
            "block" => &block,
            "inline-start" => &inline[..1],
            "inline-end" => &inline[1..],
            "block-start" => &block[..1],
            "block-end" => &block[1..],
            _ => return,
        };
        if is_css_wide_keyword(value) {
            for &side in sides { set(physical[side], value.trim()); }
            return;
        }
        let parts = super::syntax::split_component_values(value);
        let valid = |part: &str| {
            use super::value_parse::{BoxLengthGrammar, parse_box_length, parse_length_checked};
            if group == "margin" {
                parse_length_checked(part).is_some()
            } else {
                parse_box_length(part, BoxLengthGrammar::Padding).is_some()
            }
        };
        if parts.is_empty() || parts.len() > sides.len()
            || parts.iter().any(|part| !valid(part)) { return; }
        for (index, &side) in sides.iter().enumerate() {
            let value_index = match (parts.len(), index) {
                (1, _) | (2, 2) => 0,
                (2 | 3, 3) => 1,
                (_, index) => index,
            };
            set(physical[side], parts[value_index]);
        }
        return;
    }
    match lower.as_str() {
        "size" => {
            if parse_page_size(value).is_some() {
                set("size", value);
            }
        }
        "page-orientation" => {
            if parse_page_orientation(value).is_some() {
                set("page-orientation", value);
            }
        }
        _ => set(&lower, value),
    }
}

fn is_css_wide_keyword(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(),
        "inherit" | "initial" | "unset" | "revert" | "revert-layer")
}

/// The `page` property (css-page-3 §5.1): `auto | <custom-ident>`.
/// `Some(None)` is `auto`; a name keeps its case (Chrome 155 reads back
/// `Foo`) and identifier escapes decode. `default` and CSS-wide keywords
/// are not `<custom-ident>`s.
pub fn parse_page_property(value: &str) -> Option<Option<String>> {
    let name = super::syntax::keyword_token(value)?;
    if name.eq_ignore_ascii_case("auto") {
        return Some(None);
    }
    if ["default", "inherit", "initial", "unset", "revert", "revert-layer"]
        .iter().any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(Some(name.into_owned()))
}

/// The named pages of a document's root flow (css-page-3 §5.1.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamedPageFlow {
    /// The first page's name: the root's start page value (`None` is the
    /// empty, unnamed page).
    pub first: Option<String>,
    /// Each forced page break that a page-name change introduces: the node
    /// id of the box after the break and the name of the page it starts.
    pub breaks: Vec<(u32, Option<String>)>,
}

/// Propagates `page` through the root's block flow. A box's used page value
/// is its own name, or its parent's used value when `auto`. Its start (end)
/// page value is its first (last) in-flow block-level child's, or its used
/// value when it has none. A class A break point between two in-flow
/// block-level siblings whose end and start page values differ is forced.
/// Only block containers are descended: flex, grid and table contents carry
/// no class A break points between their children here. A `display:
/// contents` child contributes its own children in its place (css-display-3
/// §2.5).
pub fn named_page_flow(root: &crate::types::WebCore) -> NamedPageFlow {
    let mut breaks = Vec::new();
    let (first, _) = page_values(root, None, true, &mut breaks);
    NamedPageFlow { first, breaks }
}

fn page_values(node: &crate::types::WebCore, parent_used: Option<&str>, root: bool,
    breaks: &mut Vec<(u32, Option<String>)>) -> (Option<String>, Option<String>) {
    use crate::types::Display;
    let used = node.style.rare().page_name.as_deref().or(parent_used);
    // The document node and the root element hold the root flow. Besides
    // block containers, the containers whose children sit at class A break
    // points (css-break-4 §3.1) are visited: grid items, table row groups
    // and rows (their items' `page` values propagate like block-level
    // siblings'; grid rows are not grouped).
    let display = node.used_display();
    let block_container = root || node.tag == "html"
        || matches!(display, Display::Block | Display::FlowRoot | Display::ListItem)
        || node.style.is_list_item();
    let item_container = matches!(display, Display::Grid | Display::Table
        | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup);
    // Flex items, in either direction, neither propagate their `page`
    // values to the container nor break between them (WPT
    // `page-name-flex-001`..`004`, with Chrome); breaks inside an item's
    // block flow still apply.
    if matches!(display, Display::Flex) {
        let mut items = Vec::new();
        in_flow_items(node, &mut items);
        for item in items { page_values(item, used, false, breaks); }
    }
    let mut start = None;
    let mut end: Option<Option<String>> = None;
    if block_container || item_container {
        let mut children = Vec::new();
        if item_container {
            let mut items = Vec::new();
            in_flow_items(node, &mut items);
            children.extend(items.into_iter().map(FlowChild::Box));
        } else { in_flow_block_children(node, &mut children); }
        for child in children {
            // A break at `child` precedes the breaks inside it (document order).
            let inner = breaks.len();
            // An anonymous block (or the inline run that will become one)
            // has no `page` value of its own: its used value is the
            // container's (css-page-3 §5.1). It holds no class A breaks.
            let (child_start, child_end) = match child {
                FlowChild::Box(child) => page_values(child, used, false, breaks),
                FlowChild::Anonymous(_) => (used.map(str::to_owned), used.map(str::to_owned)),
            };
            let child_id = match child { FlowChild::Box(child) | FlowChild::Anonymous(child) => child.node_id };
            if let Some(previous) = &end
                && *previous != child_start
            {
                breaks.insert(inner, (child_id, child_start.clone()));
            }
            if start.is_none() { start = Some(child_start); }
            end = Some(child_end);
        }
    }
    let own = used.map(str::to_owned);
    (start.unwrap_or_else(|| own.clone()), end.unwrap_or(own))
}

/// A side request at the start of the root's block flow. A first in-flow
/// child can propagate a break to its container (CSS Break 3 §3.1.1).
pub(crate) fn leading_page_side(root: &crate::types::WebCore, right_to_left: bool) -> Option<bool> {
    use crate::types::Display;
    let mut side = None;
    let mut current = root;
    loop {
        if current.used_display() == Display::None { break; }
        side = current.style.break_before.required_page_left(right_to_left).or(side);
        if current.skips_contents() || !std::ptr::eq(current, root)
            && !matches!(current.used_display(), Display::Block | Display::FlowRoot | Display::ListItem)
        {
            break;
        }
        let mut flow = Vec::new();
        in_flow_block_children(current, &mut flow);
        let Some(FlowChild::Box(first)) = flow.first() else { break };
        current = first;
    }
    side
}

/// A child box of a block container's flow: a block-level box, or an
/// anonymous block keyed by the node that opens it (an existing
/// `anonymous-block`'s first child, or the first node of an inline run).
#[derive(Clone, Copy)]
enum FlowChild<'a> {
    Box(&'a crate::types::WebCore),
    Anonymous(&'a crate::types::WebCore),
}

/// The in-flow block-level children of a box and the anonymous blocks
/// between them (CSS 2.1 §9.2.1.1, as `wrap_mixed_children_in_anonymous_blocks`
/// forms them), with the children of a `display: contents` element in its
/// place. A box with no block-level child has no anonymous blocks.
fn in_flow_block_children<'a>(node: &'a crate::types::WebCore, out: &mut Vec<FlowChild<'a>>) {
    let mut flat = Vec::new();
    flatten_contents(node, &mut flat);
    if !flat.iter().any(|child| crate::layout::block::is_in_flow_block(child)) { return; }
    let mut in_run = false;
    for child in flat {
        if child.tag == "anonymous-block" {
            if let Some(first) = child.children.first() { out.push(FlowChild::Anonymous(first)); }
            in_run = false;
        } else if crate::layout::block::is_in_flow_block(child) {
            in_run = false;
            if in_flow_block_level(child) { out.push(FlowChild::Box(child)); }
        } else if !in_run && crate::layout::block::opens_anonymous_block(child) {
            in_run = true;
            out.push(FlowChild::Anonymous(child));
        }
    }
}

fn flatten_contents<'a>(node: &'a crate::types::WebCore, out: &mut Vec<&'a crate::types::WebCore>) {
    for child in node.effective_children() {
        if child.used_display() == crate::types::Display::Contents
            && !crate::layout::block::opens_anonymous_block(child)
        {
            flatten_contents(child, out);
        } else {
            out.push(child);
        }
    }
}

/// The in-flow items of a flex, grid or table (row group) container: every
/// element child that generates a box and is not absolutely positioned, with
/// the children of a `display: contents` element in its place. Table rows
/// are visited through their row groups; a row's cells are not break points.
fn in_flow_items<'a>(node: &'a crate::types::WebCore, out: &mut Vec<&'a crate::types::WebCore>) {
    use crate::types::{Display, Position};
    for child in node.effective_children() {
        if child.is_text_node() { continue; }
        match child.used_display() {
            Display::Contents => in_flow_items(child, out),
            Display::None | Display::TableColumn | Display::TableColumnGroup => {}
            _ if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) => {}
            _ => out.push(child),
        }
    }
}

fn in_flow_block_level(node: &crate::types::WebCore) -> bool {
    use crate::types::{Display, Float, Position};
    !matches!(node.used_display(), Display::None | Display::Contents)
        && node.style.is_block_level()
        && node.style.box_.float == Float::None
        && !matches!(node.style.box_.position, Position::Absolute | Position::Fixed)
}

/// The generated content of a page-margin box (css-page-3 §4.1, §6): its
/// `content` value through the shared generated-content machinery
/// (`parse_content_parts_checked`, the counter resolution with the
/// document's `@counter-style` rules and the quote
/// rendering `::before`/`::after` use), with the page context's counters
/// `page` (this page's number) and `pages` (the page count) and every other
/// counter at 0. `None` when the box is not generated: `none`, `normal`
/// (the initial value) or an invalid value.
pub fn margin_box_content(content: &str, page: usize, pages: usize, quotes: Option<&[String]>,
    stylesheet: &Stylesheet) -> Option<Vec<crate::types::GeneratedContentPart>> {
    let clamp = |n: usize| n.min(i32::MAX as usize) as i32;
    margin_box_content_with(content, &[("page".to_string(), clamp(page)), ("pages".to_string(), clamp(pages))],
        quotes, stylesheet)
}

/// `margin_box_content` with the margin box's counters (`page`, `pages`
/// and any other the page context and the box carry; css-page-3 §4.6).
/// A counter has one value here: Chrome's page contexts do not nest
/// counter instances (WPT css-page `margin-boxes/content-011`, `-012`
/// show `counters()` as the innermost value only).
pub fn margin_box_content_with(content: &str, counters: &[(String, i32)], quotes: Option<&[String]>,
    stylesheet: &Stylesheet) -> Option<Vec<crate::types::GeneratedContentPart>> {
    let counters = counters.iter().map(|(name, value)| (name.clone(), vec![*value])).collect();
    margin_box_content_with_stacks(content, &counters, quotes, stylesheet)
}

pub(crate) fn margin_box_has_document_counter(content: &str) -> bool {
    super::apply::parse_content_parts_checked(content, None).is_some_and(|parts| {
        parts.iter().any(|part| {
            let crate::types::GeneratedContentPart::Text(text) = part else { return false; };
            text.split('\x01').skip(1).any(|function| {
                let Some(arguments) = function.strip_prefix("counter(")
                    .or_else(|| function.strip_prefix("counters("))
                    .and_then(|s| s.strip_suffix(')'))
                else { return false; };
                super::apply::split_counter_function_args(arguments).first()
                    .and_then(|name| super::syntax::keyword_token(name))
                    .is_some_and(|counter| !matches!(counter.as_ref(), "page" | "pages"))
            })
        })
    })
}

pub(crate) fn margin_box_content_with_stacks(
    content: &str,
    counters: &super::cascade::PageCounterValues,
    quotes: Option<&[String]>,
    stylesheet: &Stylesheet,
) -> Option<Vec<crate::types::GeneratedContentPart>> {
    let value = super::content_value::content_value_for_source(content)?;
    if matches!(value.source.as_ref(), "none" | "normal") { return None; }
    let parts = super::apply::parse_content_parts_checked(content, None)?;
    let mut depth = 0;
    let mut out = Vec::new();
    for part in &parts {
        match part {
            crate::types::GeneratedContentPart::Text(text) => {
                let resolved = super::cascade::resolve_counters_with_counter_styles(text, counters, stylesheet);
                super::apply::append_generated_parts(&mut out, resolved);
            }
            crate::types::GeneratedContentPart::Quote { .. } => {
                let text = super::apply::render_content_parts(std::slice::from_ref(part), quotes, &mut depth);
                super::apply::append_generated_text(&mut out, &text);
            }
            other => out.push(other.clone()),
        }
    }
    Some(out)
}
