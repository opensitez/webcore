//! The `display` grammar (css-display-3 §2).
//!
//! `display` takes a single keyword (`block`, `inline-flex`, `table-row`,
//! `contents`, ...) or the multi-keyword form
//! `<display-outside> || <display-inside>` and
//! `<display-outside>? && [flow | flow-root]? && list-item`, written in any
//! order. Each multi-keyword value that has a `Display` variant parses to it,
//! and the specified value serializes as the shortest equivalent keyword
//! (css-display-3 §2.7; WPT `css-display/parsing/display-valid.html`):
//! `inline flow-root` reads back `inline-block`, `block flex` reads `flex`.
//!
//! A list item whose principal box is not a block (`inline list-item`,
//! `flow-root list-item`, `inline flow-root list-item`) keeps its box type in
//! `Display` (`Inline`, `FlowRoot`, `InlineBlock`) and carries the
//! `list-item` keyword in `BoxGroup::list_item`; `block ruby` is `Block`
//! with `BoxGroup::block_ruby`. Layout code that matches `Display` therefore
//! sees the box it lays out, and marker/counter code asks
//! `ComputedStyle::is_list_item`.
//!
//! The css-ruby-1 internal types `ruby-base`, `ruby-base-container` and
//! `ruby-text-container` are `Inline` with `BoxGroup::ruby_part`.
//!
//! Valid values with no box type here are rejected, so `@supports` stays
//! truthful: `run-in` (and every `run-in` combination).

use crate::types::{Display, RubyPart};

/// A parsed `display` value: the box type plus the keywords `Display` has no
/// variant for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplayValue {
    pub(crate) display: Display,
    /// `list-item` with an inline or `flow-root` principal box.
    pub(crate) list_item: bool,
    /// `block ruby`: a block box around a ruby container (css-ruby-1 §2.1).
    pub(crate) block_ruby: bool,
    /// `ruby-base`, `ruby-base-container` or `ruby-text-container`
    /// (`display` is `Inline`).
    pub(crate) ruby_part: RubyPart,
    /// css-grid-3 §2.2 `grid-lanes` / `inline-grid-lanes`: `Grid` or
    /// `InlineGrid` with this set, so every grid-container path applies.
    pub(crate) grid_lanes: bool,
    /// css-layout-api-1 §3.1 `layout(<ident>)`: the interned name
    /// (`css::layout_function`), with `display` `FlowRoot` or `InlineBlock`;
    /// 0 when the value has no `layout()`.
    pub(crate) layout_name: u32,
}

impl DisplayValue {
    const fn plain(display: Display) -> Self {
        Self { display, list_item: false, block_ruby: false, ruby_part: RubyPart::None, grid_lanes: false,
            layout_name: 0 }
    }
}

/// css-ruby-1 §2.1: the internal ruby keywords laid out as inline boxes.
fn ruby_part_keyword(keyword: &str) -> Option<RubyPart> {
    [("ruby-base", RubyPart::Base), ("ruby-base-container", RubyPart::BaseContainer),
        ("ruby-text-container", RubyPart::TextContainer)]
        .into_iter().find(|(name, _)| keyword.eq_ignore_ascii_case(name)).map(|(_, part)| part)
}

fn ruby_part_name(part: RubyPart) -> Option<&'static str> {
    match part {
        RubyPart::None => None,
        RubyPart::Base => Some("ruby-base"),
        RubyPart::BaseContainer => Some("ruby-base-container"),
        RubyPart::TextContainer => Some("ruby-text-container"),
    }
}

/// Parse a `display` value that `Display` represents alone, ASCII
/// case-insensitively. Values that also need `BoxGroup::list_item` or
/// `block_ruby` return `None`; `parse_display_value` accepts them.
pub(crate) fn parse_display(value: &str) -> Option<Display> {
    parse_display_value(value).filter(|value| !value.list_item && !value.block_ruby && !value.grid_lanes
        && value.ruby_part == RubyPart::None && value.layout_name == 0)
        .map(|value| value.display)
}

/// Parse any supported `display` value, ASCII case-insensitively.
pub(crate) fn parse_display_value(value: &str) -> Option<DisplayValue> {
    let value = value.trim();
    if let Some(layout) = parse_layout_display(value) {
        return layout;
    }
    let mut tokens = value.split_ascii_whitespace();
    let first = tokens.next()?;
    let rest: Vec<&str> = tokens.collect();
    if rest.is_empty()
        && let Some(display) = single_keyword(first)
    {
        return Some(DisplayValue::plain(display));
    }
    if rest.is_empty() && first.eq_ignore_ascii_case("inline-grid-lanes") {
        return Some(DisplayValue { grid_lanes: true, ..DisplayValue::plain(Display::InlineGrid) });
    }
    if rest.is_empty()
        && let Some(ruby_part) = ruby_part_keyword(first)
    {
        return Some(DisplayValue { ruby_part, ..DisplayValue::plain(Display::Inline) });
    }
    if rest.len() > 2 {
        return None;
    }
    let mut outside: Option<bool> = None; // Some(true) = inline
    let mut inside: Option<Inside> = None;
    let mut list_item = false;
    for token in std::iter::once(first).chain(rest.iter().copied()) {
        let lower = token.to_ascii_lowercase();
        match lower.as_str() {
            "block" | "inline" => {
                if outside.is_some() {
                    return None;
                }
                outside = Some(lower == "inline");
            }
            "flow" | "flow-root" | "flex" | "grid" | "grid-lanes" | "table" | "ruby" => {
                if inside.is_some() {
                    return None;
                }
                inside = Some(match lower.as_str() {
                    "flow" => Inside::Flow,
                    "flow-root" => Inside::FlowRoot,
                    "flex" => Inside::Flex,
                    "grid" => Inside::Grid,
                    "grid-lanes" => Inside::GridLanes,
                    "table" => Inside::Table,
                    _ => Inside::Ruby,
                });
            }
            "list-item" => {
                if list_item {
                    return None;
                }
                list_item = true;
            }
            _ => return None,
        }
    }
    if list_item {
        // Only `flow` and `flow-root` may accompany `list-item`.
        let display = match (outside.unwrap_or(false), inside.unwrap_or(Inside::Flow)) {
            (false, Inside::Flow) => return Some(DisplayValue::plain(Display::ListItem)),
            (false, Inside::FlowRoot) => Display::FlowRoot,
            (true, Inside::Flow) => Display::Inline,
            (true, Inside::FlowRoot) => Display::InlineBlock,
            _ => return None,
        };
        return Some(DisplayValue { list_item: true, ..DisplayValue::plain(display) });
    }
    let inside = inside.unwrap_or(Inside::Flow);
    // A missing outside keyword is `block`, except for `ruby` (§2.1).
    let inline = outside.unwrap_or(inside == Inside::Ruby);
    if inside == Inside::GridLanes {
        let display = if inline { Display::InlineGrid } else { Display::Grid };
        return Some(DisplayValue { grid_lanes: true, ..DisplayValue::plain(display) });
    }
    Some(DisplayValue::plain(match (inline, inside) {
        (false, Inside::Flow) => Display::Block,
        (false, Inside::FlowRoot) => Display::FlowRoot,
        (false, Inside::Flex) => Display::Flex,
        (false, Inside::Grid) => Display::Grid,
        (false, Inside::Table) => Display::Table,
        (false, Inside::Ruby) => return Some(DisplayValue { block_ruby: true, ..DisplayValue::plain(Display::Block) }),
        (true, Inside::Flow) => Display::Inline,
        (true, Inside::FlowRoot) => Display::InlineBlock,
        (true, Inside::Flex) => Display::InlineFlex,
        (true, Inside::Grid) => Display::InlineGrid,
        (true, Inside::Table) => Display::InlineTable,
        (true, Inside::Ruby) => Display::Ruby,
        (_, Inside::GridLanes) => unreachable!(),
    }))
}

/// css-layout-api-1 §3.1: `[block | inline]? && layout(<ident>)`.
/// `None` when the value has no `layout(` function; `Some(None)` when it
/// has one but the value is invalid.
fn parse_layout_display(value: &str) -> Option<Option<DisplayValue>> {
    let (function, rest) = super::layout_function::split(value)?;
    let Some(name) = super::layout_function::parse(function) else { return Some(None) };
    let mut inline = None;
    for token in rest.split_ascii_whitespace() {
        let is_inline = if token.eq_ignore_ascii_case("inline") { true }
            else if token.eq_ignore_ascii_case("block") { false }
            else { return Some(None) };
        if inline.replace(is_inline).is_some() { return Some(None); }
    }
    let display = if inline.unwrap_or(false) { Display::InlineBlock } else { Display::FlowRoot };
    Some(Some(DisplayValue { layout_name: super::layout_function::intern(&name), ..DisplayValue::plain(display) }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inside { Flow, FlowRoot, Flex, Grid, GridLanes, Table, Ruby }

/// Keywords that only stand alone: internal, box and legacy values, plus the
/// `-webkit-` aliases (Compat §5).
fn single_keyword(keyword: &str) -> Option<Display> {
    const KEYWORDS: &[(&str, Display)] = &[
        ("none", Display::None),
        ("contents", Display::Contents),
        ("inline-block", Display::InlineBlock),
        ("inline-flex", Display::InlineFlex),
        ("inline-grid", Display::InlineGrid),
        ("inline-table", Display::InlineTable),
        ("table-row", Display::TableRow),
        ("table-cell", Display::TableCell),
        ("table-caption", Display::TableCaption),
        ("table-column", Display::TableColumn),
        ("table-column-group", Display::TableColumnGroup),
        ("table-header-group", Display::TableHeaderGroup),
        ("table-footer-group", Display::TableFooterGroup),
        ("table-row-group", Display::TableRowGroup),
        ("ruby-text", Display::RubyText),
        ("-webkit-box", Display::Block),
        ("-webkit-inline-box", Display::InlineBlock),
        ("-webkit-flex", Display::Flex),
        ("-webkit-inline-flex", Display::InlineFlex),
    ];
    KEYWORDS.iter().find(|(name, _)| keyword.eq_ignore_ascii_case(name)).map(|(_, display)| *display)
}

/// The shortest keyword that serializes `display` (CSSOM §6.7.2 with
/// css-display-3 §2.7).
pub(crate) fn display_keyword(display: Display) -> &'static str {
    match display {
        Display::None => "none",
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::TableRow => "table-row",
        Display::TableCell | Display::TableHeaderCell => "table-cell",
        Display::TableRowGroup => "table-row-group",
        Display::TableHeaderGroup => "table-header-group",
        Display::TableFooterGroup => "table-footer-group",
        Display::TableColumnGroup => "table-column-group",
        Display::TableColumn => "table-column",
        Display::TableCaption => "table-caption",
        Display::ListItem => "list-item",
        Display::Ruby => "ruby",
        Display::RubyText => "ruby-text",
        Display::FlowRoot => "flow-root",
        Display::Contents => "contents",
    }
}

/// The shortest keyword sequence for a display value with its extra keywords
/// (css-display-3 §2.7; WPT `display-valid.html`/`display-computed.html`).
pub(crate) fn display_value_keyword(display: Display, list_item: bool, block_ruby: bool) -> &'static str {
    display_value_keyword_lanes(display, list_item, block_ruby, false)
}

/// `display_value_keyword` with the css-grid-3 `grid-lanes` flag.
pub(crate) fn display_value_keyword_lanes(display: Display, list_item: bool, block_ruby: bool, grid_lanes: bool)
    -> &'static str {
    if grid_lanes {
        match display {
            Display::Grid => return "grid-lanes",
            Display::InlineGrid => return "inline-grid-lanes",
            _ => {}
        }
    }
    if list_item {
        match display {
            Display::Inline => return "inline list-item",
            Display::FlowRoot => return "flow-root list-item",
            Display::InlineBlock => return "inline flow-root list-item",
            Display::Block => return "list-item",
            _ => {}
        }
    }
    if block_ruby && display == Display::Block { return "block ruby" }
    display_keyword(display)
}

/// The computed `display` of a box group.
pub(crate) fn computed_display_keyword(box_: &crate::types::BoxGroup) -> &'static str {
    // A `-webkit-box` that a legacy line clamp did not turn into `flow-root`
    // keeps its keyword (Chrome 155: `-webkit-box`, `-webkit-inline-box`).
    if box_.webkit_box && !box_.webkit_legacy_clamp && !box_.list_item {
        match box_.display {
            Display::Block | Display::Flex => return "-webkit-box",
            Display::InlineBlock | Display::InlineFlex => return "-webkit-inline-box",
            _ => {}
        }
    }
    if box_.display == Display::Inline && let Some(name) = ruby_part_name(box_.ruby_part) { return name }
    display_value_keyword_lanes(box_.display, box_.list_item, box_.block_ruby, box_.grid_lanes)
}

/// The computed `display` of a style: `computed_display_keyword`, or
/// `layout(name)` (css-layout-api-1 §3.1; WPT
/// `computed-style-layout-function`).
pub(crate) fn computed_display_text(style: &crate::types::ComputedStyle) -> std::borrow::Cow<'static, str> {
    let layout_name = style.rare.as_deref().map_or(0, |rare| rare.layout_name);
    if layout_name != 0 && let Some(text) = super::layout_function::serialize(layout_name,
        style.box_.display == Display::InlineBlock)
    {
        return text.into();
    }
    computed_display_keyword(&style.box_).into()
}

/// `-webkit-box` or `-webkit-inline-box`, ASCII case-insensitively.
pub(crate) fn is_webkit_box_keyword(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("-webkit-box") || value.eq_ignore_ascii_case("-webkit-inline-box")
}

/// The specified value a stored `display` declaration keeps: a valid
/// multi-keyword value (or `flow`) becomes its shortest keyword; everything
/// else (single keywords, CSS-wide keywords, pending substitution, invalid
/// text) is kept as written.
pub(crate) fn canonical_specified_display(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    let multi = trimmed.split_ascii_whitespace().nth(1).is_some();
    // `inline grid-lanes` reads back `inline-grid-lanes` (Chrome 155 with
    // grid lanes enabled); `block grid-lanes` reads `grid-lanes`.
    if !(multi || trimmed.eq_ignore_ascii_case("flow")) {
        return None;
    }
    parse_display_value(trimmed).filter(|value| value.layout_name == 0).map(|value| ruby_part_name(value.ruby_part)
        .unwrap_or_else(|| display_value_keyword_lanes(value.display, value.list_item, value.block_ruby,
            value.grid_lanes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_value_display_parses_to_its_box_type_and_shortest_keyword() {
        // WPT css-display/parsing/display-valid.html, the cases with a box type here.
        for (source, expected) in [
            ("flow", "block"), ("flow list-item", "list-item"), ("list-item flow", "list-item"),
            ("block flow", "block"), ("flow block", "block"), ("flow-root block", "flow-root"),
            ("block flow-root", "flow-root"), ("flex block", "flex"), ("block flex", "flex"),
            ("grid block", "grid"), ("block grid", "grid"), ("table block", "table"),
            ("block table", "table"), ("block list-item", "list-item"),
            ("list-item block", "list-item"), ("flow block list-item", "list-item"),
            ("block flow list-item", "list-item"), ("flow list-item block", "list-item"),
            ("block list-item flow", "list-item"), ("list-item block flow", "list-item"),
            ("list-item flow block", "list-item"), ("inline flow", "inline"),
            ("flow inline", "inline"), ("flow-root inline", "inline-block"),
            ("inline flow-root", "inline-block"), ("flex inline", "inline-flex"),
            ("inline flex", "inline-flex"), ("grid inline", "inline-grid"),
            ("inline grid", "inline-grid"), ("table inline", "inline-table"),
            ("inline table", "inline-table"), ("inline ruby", "ruby"), ("ruby inline", "ruby"),
            ("INLINE  Flow-Root", "inline-block"), ("ruby", "ruby"), ("Block", "block"),
            ("-webkit-flex", "flex"), ("-webkit-inline-flex", "inline-flex"),
        ] {
            assert_eq!(parse_display(source).map(display_keyword), Some(expected), "{source}");
        }
        // Legacy keywords keep their spelling; only multi-keyword values and `flow` rewrite.
        assert_eq!(canonical_specified_display("inline flow-root"), Some("inline-block"));
        assert_eq!(canonical_specified_display("flow"), Some("block"));
        assert_eq!(canonical_specified_display("-webkit-box"), None);
        assert_eq!(canonical_specified_display("var(--d) flex"), None);
    }

    #[test]
    fn list_item_and_block_ruby_combinations_parse_with_their_keywords() {
        // WPT css-display/parsing/display-valid.html.
        let keyword = |source: &str| parse_display_value(source)
            .map(|value| display_value_keyword(value.display, value.list_item, value.block_ruby));
        for (source, expected) in [
            ("flow-root list-item", "flow-root list-item"), ("list-item flow-root", "flow-root list-item"),
            ("block ruby", "block ruby"), ("ruby block", "block ruby"),
            ("flow-root block list-item", "flow-root list-item"),
            ("block flow-root list-item", "flow-root list-item"),
            ("list-item flow-root block", "flow-root list-item"),
            ("inline list-item", "inline list-item"), ("list-item inline", "inline list-item"),
            ("flow inline list-item", "inline list-item"), ("list-item flow inline", "inline list-item"),
            ("flow-root inline list-item", "inline flow-root list-item"),
            ("inline flow-root list-item", "inline flow-root list-item"),
            ("list-item flow-root inline", "inline flow-root list-item"),
            ("LIST-ITEM Inline", "inline list-item"),
        ] {
            assert_eq!(keyword(source), Some(expected), "{source}");
        }
        assert_eq!(parse_display_value("inline list-item"),
            Some(DisplayValue { list_item: true, ..DisplayValue::plain(Display::Inline) }));
        assert_eq!(parse_display_value("inline flow-root list-item"),
            Some(DisplayValue { list_item: true, ..DisplayValue::plain(Display::InlineBlock) }));
        assert_eq!(parse_display_value("block ruby"),
            Some(DisplayValue { block_ruby: true, ..DisplayValue::plain(Display::Block) }));
        assert_eq!(canonical_specified_display("list-item inline flow"), Some("inline list-item"));
        assert_eq!(canonical_specified_display("ruby block"), Some("block ruby"));
    }

    #[test]
    fn invalid_and_unsupported_display_combinations_are_rejected() {
        // WPT css-display/parsing/display-invalid.html.
        for source in [
            "grid inline-grid", "none grid", "none flow", "none ruby", "none flow-root",
            "none list-item", "contents list-item", "list-item contents", "flow flow",
            "block block", "flow flow-root", "flow-root flow-root", "block inline", "flex ruby",
            "ruby flex", "inline inline", "flex flex", "grid flex", "ruby grid", "flex grid",
            "grid table", "table flex", "flex table", "ruby table", "table table",
            "table flow-root", "flow-root ruby", "list-item list-item", "list-item table",
            "flex list-item", "list-item grid", "flow flow list-item", "grid flow list-item",
            "flow list-item flow", "block list-item block", "list-item flow-root flow",
            "list-item block block", "list-item block list-item", "list-item flow-root list-item",
            "list-item flow-root block list-item", "list-item ruby", "ruby list-item",
            "ruby ruby", "ruby flow", "flow ruby", "ruby flow-root", "grid ruby", "table ruby",
            "table-row flow", "flow table-row", "table-row-group flow-root",
            "flex table-row-group", "inline-block", "junk", "",
        ] {
            if source == "inline-block" {
                assert_eq!(parse_display(source), Some(Display::InlineBlock));
                continue;
            }
            assert_eq!(parse_display(source), None, "{source}");
        }
        // Valid CSS without a box type here stays unsupported.
        for source in ["run-in", "run-in flow", "run-in list-item", "inline ruby-base", "ruby-base-container block"] {
            assert_eq!(parse_display_value(source), None, "{source}");
        }
        // css-ruby-1 §2.1 internal ruby boxes are inline boxes with a ruby part.
        for (source, part) in [("ruby-base", RubyPart::Base), ("RUBY-BASE-CONTAINER", RubyPart::BaseContainer),
            ("ruby-text-container", RubyPart::TextContainer)]
        {
            assert_eq!(parse_display_value(source), Some(DisplayValue { ruby_part: part, ..DisplayValue::plain(Display::Inline) }));
            assert_eq!(parse_display(source), None, "{source}");
        }
        // `parse_display` answers only values `Display` holds alone.
        for source in ["block ruby", "inline list-item", "flow-root list-item", "inline flow-root list-item"] {
            assert_eq!(parse_display(source), None, "{source}");
            assert!(parse_display_value(source).is_some(), "{source}");
        }
    }
}
