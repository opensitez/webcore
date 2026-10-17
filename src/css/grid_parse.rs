//! Grid track-list parsing.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── Grid Track Parsers ───────────────────────────────────────────────────────

/// Compatibility helper; declaration consumers must use the checked entry point.
pub fn parse_single_track(v: &str) -> GridTrackSize {
    parse_single_track_checked(v).unwrap_or_else(GridTrackSize::auto)
}

fn length_track(value: &str) -> Option<GridTrackSize> {
    let length = super::value_parse::parse_box_length(value,
        super::value_parse::BoxLengthGrammar::Padding)?;
    if super::calc::is_math_function(value) {
        return Some(GridTrackSize { kind: GridTrackKind::Calc,
            calc_length: Some(length), ..Default::default() });
    }
    Some(match length {
        CssLength::Zero => GridTrackSize::fixed(0.0),
        CssLength::Px(value) => GridTrackSize::fixed(value),
        CssLength::Percent(value) => GridTrackSize::percent(value),
        length => GridTrackSize { kind: GridTrackKind::Calc,
            calc_length: Some(length), ..Default::default() },
    })
}

fn track_breadth(value: &str) -> Option<GridTrackSize> {
    if let Some((number, unit, end)) = super::syntax::numeric_token(value) {
        if end != value.len() || !number.is_finite() || number < 0.0 { return None; }
        if unit.is_empty() { return (number == 0.0).then(|| GridTrackSize::fixed(0.0)); }
        if unit.eq_ignore_ascii_case("fr") { return Some(GridTrackSize::fr(number)); }
        if unit.eq_ignore_ascii_case("px") { return Some(GridTrackSize::fixed(number)); }
        if unit == "%" { return Some(GridTrackSize::percent(number)); }
        return length_track(value);
    }
    if let Some(name) = super::syntax::keyword_token(value) {
        let kind = if name.eq_ignore_ascii_case("auto") { GridTrackKind::Auto }
            else if name.eq_ignore_ascii_case("min-content") { GridTrackKind::MinContent }
            else if name.eq_ignore_ascii_case("max-content") { GridTrackKind::MaxContent }
            else { return None; };
        return Some(GridTrackSize { kind, ..Default::default() });
    }
    super::calc::is_math_function(value).then(|| length_track(value)).flatten()
}

fn function_body<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    let (actual, start, function) = super::syntax::name_token(source)?;
    if !function || !actual.eq_ignore_ascii_case(name) { return None; }
    let (body, end) = super::syntax::function_body(source, start)?;
    (end == source.len()).then_some(body)
}

/// Parse one complete <track-size>, retaining deferred length calculations.
pub fn parse_single_track_checked(value: &str) -> Option<GridTrackSize> {
    let value = value.trim();
    if let Some(body) = function_body(value, "minmax") {
        let parts = super::value_parse::split_top_level_commas(body);
        if parts.len() != 2 { return None; }
        let min = track_breadth(parts[0].trim())?;
        if min.kind == GridTrackKind::Fractional { return None; }
        let max = track_breadth(parts[1].trim())?;
        return Some(GridTrackSize {
            kind: GridTrackKind::MinMax,
            min_kind: min.kind, min_value: min.value, min_calc_length: min.calc_length,
            max_kind: max.kind, max_value: max.value, max_calc_length: max.calc_length,
            ..Default::default()
        });
    }
    if let Some(body) = function_body(value, "fit-content") {
        let track = length_track(body.trim())?;
        return Some(GridTrackSize { kind: GridTrackKind::FitContent,
            value: track.value, max_kind: track.kind, max_value: track.value,
            max_calc_length: track.calc_length, ..Default::default() });
    }
    track_breadth(value)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedTrackList {
    pub tracks: Vec<GridTrackSize>,
    pub auto_repeat: Vec<GridTrackSize>,
    pub line_names: HashMap<String, Vec<usize>>,
    pub auto_fit: bool,
}

fn fixed_size(track: &GridTrackSize) -> bool {
    let fixed = |kind| matches!(kind, GridTrackKind::Fixed | GridTrackKind::Percent | GridTrackKind::Calc);
    fixed(track.kind) || track.kind == GridTrackKind::MinMax
        && (fixed(track.min_kind) || fixed(track.max_kind))
}

fn line_names<const BUILD: bool>(source: &str, position: usize,
    names: &mut HashMap<String, Vec<usize>>) -> Option<()> {
    let inner = source.strip_prefix('[')?.strip_suffix(']')?;
    for part in super::syntax::split_component_tokens(inner) {
        let name = super::syntax::keyword_token(part)?;
        if ["auto", "span", "default", "inherit", "initial", "unset", "revert", "revert-layer"]
            .iter().any(|keyword| name.eq_ignore_ascii_case(keyword)) { return None; }
        if BUILD {
            let positions = names.entry(name.into_owned()).or_default();
            if positions.last() != Some(&position) { positions.push(position); }
        }
    }
    Some(())
}

/// One grammar for publication and feature queries. Validation never expands a repeat.
fn track_list<const BUILD: bool>(source: &str, repeats: bool, special: bool)
    -> Option<(ParsedTrackList, bool)>
{
    let tokens = super::syntax::split_component_tokens(source.trim());
    if tokens.is_empty() { return None; }
    let mut parsed = ParsedTrackList::default();
    if special && tokens.len() == 1 && super::syntax::keyword_eq(tokens[0], "none") {
        return Some((parsed, true));
    }
    if special && super::syntax::keyword_eq(tokens[0], "subgrid") {
        for (position, token) in tokens[1..].iter().enumerate() {
            line_names::<BUILD>(token, position, &mut parsed.line_names)?;
        }
        if BUILD { parsed.tracks.push(GridTrackSize::subgrid()); }
        return Some((parsed, false));
    }
    let mut has_track = false;
    let mut all_fixed = true;
    let mut auto_repeat = false;
    let mut previous_names = false;
    for token in tokens {
        if token.starts_with('[') {
            if previous_names { return None; }
            line_names::<BUILD>(token, parsed.tracks.len(), &mut parsed.line_names)?;
            previous_names = true;
            continue;
        }
        previous_names = false;
        has_track = true;
        if let Some(body) = function_body(token, "repeat") {
            if !repeats { return None; }
            let parts = super::value_parse::split_top_level_commas(body);
            if parts.len() != 2 { return None; }
            let count = parts[0].trim();
            let (pattern, pattern_fixed) = track_list::<BUILD>(parts[1].trim(), false, false)?;
            all_fixed &= pattern_fixed;
            if super::syntax::keyword_eq(count, "auto-fill") || super::syntax::keyword_eq(count, "auto-fit") {
                if auto_repeat || !pattern_fixed { return None; }
                auto_repeat = true;
                parsed.auto_fit = super::syntax::keyword_eq(count, "auto-fit");
                if BUILD {
                    parsed.auto_repeat = pattern.tracks;
                    // Layout already recognizes this position-preserving placeholder.
                    parsed.tracks.push(GridTrackSize { value: -1.0, ..GridTrackSize::auto() });
                }
            } else {
                let count = super::calc::parse_positive_integer(count)? as usize;
                if BUILD {
                    let additional = pattern.tracks.len().checked_mul(count)?;
                    parsed.tracks.try_reserve(additional).ok()?;
                    for _ in 0..count {
                        let offset = parsed.tracks.len();
                        for (name, positions) in &pattern.line_names {
                            let output = parsed.line_names.entry(name.clone()).or_default();
                            for position in positions {
                                let position = offset.checked_add(*position)?;
                                if output.last() != Some(&position) { output.push(position); }
                            }
                        }
                        parsed.tracks.extend(pattern.tracks.iter().cloned());
                    }
                }
            }
        } else {
            let track = parse_single_track_checked(token)?;
            all_fixed &= fixed_size(&track);
            if BUILD { parsed.tracks.push(track); }
        }
    }
    (has_track && (!auto_repeat || all_fixed)).then_some((parsed, all_fixed))
}

pub fn parse_track_list_checked(value: &str) -> Option<ParsedTrackList> {
    track_list::<true>(value, true, true).map(|(parsed, _)| parsed)
}

pub fn validate_track_list(value: &str) -> bool {
    track_list::<false>(value, true, true).is_some()
}

/// Parse a grid-template-columns/rows value into Vec<GridTrackSize>.
/// Also extracts named grid lines into line_names: name → Vec<line_index> (0-based).
/// Handles repeat(), minmax(), fr, px, %, auto, min-content, max-content.
/// auto_repeat_cols receives any auto-fill/auto-fit tracks.
pub fn parse_track_list(v: &str, auto_repeat_cols: &mut Vec<GridTrackSize>) -> Vec<GridTrackSize> {
    let mut line_names = std::collections::HashMap::new();
    let mut auto_fit = false;
    parse_track_list_with_names(v, auto_repeat_cols, &mut line_names, &mut auto_fit)
}

/// Like parse_track_list but also populates a name→line-number map.
/// Invalid input leaves every output argument untouched; declaration callers
/// must use parse_track_list_checked to distinguish failure from valid `none`.
pub fn parse_track_list_with_names(
    v: &str,
    auto_repeat_cols: &mut Vec<GridTrackSize>,
    line_names: &mut std::collections::HashMap<String, Vec<usize>>,
    auto_fit: &mut bool,
) -> Vec<GridTrackSize> {
    let Some(parsed) = parse_track_list_checked(v) else { return Vec::new(); };
    if !parsed.auto_repeat.is_empty() { *auto_fit = parsed.auto_fit; }
    auto_repeat_cols.extend(parsed.auto_repeat);
    for (name, positions) in parsed.line_names {
        line_names.entry(name).or_default().extend(positions);
    }
    parsed.tracks
}

/// Tokenize a track list, keeping repeat(...) and [...] as single tokens.
pub(super) fn tokenize_track_list(v: &str) -> Vec<String> {
    super::syntax::split_component_tokens(v)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn area_row(source: &str) -> Option<Vec<String>> {
    let (text, end) = super::syntax::string_token(source)?;
    if end != source.len() { return None; }
    let mut cells = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c') { continue; }
        if ch == '.' {
            while chars.peek() == Some(&'.') { chars.next(); }
            cells.push(".".to_owned());
        } else if super::syntax::ident_code_point(ch) {
            let mut name = String::from(ch);
            while chars.peek().is_some_and(|ch| super::syntax::ident_code_point(*ch)) {
                name.push(chars.next().unwrap());
            }
            cells.push(name);
        } else { return None; }
    }
    (!cells.is_empty()).then_some(cells)
}

fn rectangular_areas(rows: &[Vec<String>]) -> bool {
    let Some(first) = rows.first() else { return false; };
    if first.is_empty() || rows.iter().any(|row| row.len() != first.len()) { return false; }
    // A bounding rectangle is filled iff its area equals the number of cells
    // carrying that name; no second grid scan is needed for each named area.
    let mut bounds: HashMap<&str, (usize, usize, usize, usize, usize)> = HashMap::new();
    for (y, row) in rows.iter().enumerate() {
        for (x, name) in row.iter().enumerate() {
            if name == "." { continue; }
            let rect = bounds.entry(name).or_insert((x, x, y, y, 0));
            rect.0 = rect.0.min(x); rect.1 = rect.1.max(x);
            rect.2 = rect.2.min(y); rect.3 = rect.3.max(y);
            rect.4 += 1;
        }
    }
    bounds.values().all(|&(left, right, top, bottom, cells)|
        (right - left + 1).checked_mul(bottom - top + 1) == Some(cells))
}

pub fn parse_grid_template_areas_checked(source: &str) -> Option<Vec<Vec<String>>> {
    if super::syntax::keyword_eq(source, "none") { return Some(Vec::new()); }
    let rows = super::syntax::split_component_tokens(source).into_iter()
        .map(area_row).collect::<Option<Vec<_>>>()?;
    rectangular_areas(&rows).then_some(rows)
}

/// Compatibility entry point; declarations use the checked parser atomically.
pub fn parse_grid_template_areas(source: &str) -> Vec<Vec<String>> {
    parse_grid_template_areas_checked(source).unwrap_or_default()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedGridTemplate {
    pub rows: ParsedTrackList,
    pub columns: ParsedTrackList,
    pub areas: Vec<Vec<String>>,
}

fn grid_template<const BUILD: bool>(source: &str) -> Option<ParsedGridTemplate> {
    if super::syntax::keyword_eq(source, "none") { return Some(Default::default()); }
    let mut slashes = super::syntax::top_level_delimiters(source, b'/');
    let slash = slashes.next();
    if slashes.next().is_some() { return None; }
    let (rows_source, columns_source) = slash.map_or((source, None), |slash|
        (&source[..slash], Some(source[slash + 1..].trim())));
    let tokens = super::syntax::split_component_tokens(rows_source);
    let area_form = tokens.iter().any(|token| matches!(token.as_bytes().first(), Some(b'\'' | b'"')));
    if !area_form {
        return Some(ParsedGridTemplate {
            rows: track_list::<BUILD>(rows_source, true, true)?.0,
            columns: track_list::<BUILD>(columns_source?, true, true)?.0,
            areas: Vec::new(),
        });
    }
    let columns = if let Some(columns) = columns_source {
        // The ASCII form uses <explicit-track-list>, not <track-list>:
        // repeat(), none, and subgrid are not part of this grammar.
        track_list::<BUILD>(columns, false, false)?.0
    } else { Default::default() };
    let mut rows = ParsedTrackList::default();
    let mut areas = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        if tokens[index].starts_with('[') {
            line_names::<BUILD>(tokens[index], rows.tracks.len(), &mut rows.line_names)?;
            index += 1;
        }
        areas.push(area_row(*tokens.get(index)?)?);
        index += 1;
        let track = if let Some(token) = tokens.get(index)
            && !token.starts_with('[')
            && !matches!(token.as_bytes().first(), Some(b'\'' | b'"'))
        {
            index += 1;
            parse_single_track_checked(token)?
        } else { GridTrackSize::auto() };
        rows.tracks.push(track);
        if let Some(token) = tokens.get(index) && token.starts_with('[') {
            line_names::<BUILD>(token, rows.tracks.len(), &mut rows.line_names)?;
            index += 1;
        }
    }
    rectangular_areas(&areas).then_some(ParsedGridTemplate { rows, columns, areas })
}

pub fn parse_grid_template_checked(source: &str) -> Option<ParsedGridTemplate> {
    grid_template::<true>(source)
}

pub fn validate_grid_template(source: &str) -> bool {
    grid_template::<false>(source).is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedGrid {
    pub template: ParsedGridTemplate,
    // Empty lists denote the initial single `auto` track without allocating.
    pub auto_rows: Vec<GridTrackSize>,
    pub auto_columns: Vec<GridTrackSize>,
    pub flow: GridAutoFlow,
}

fn auto_flow_tracks<const BUILD: bool>(tokens: &[&str]) -> Option<(bool, Vec<GridTrackSize>)> {
    let mut flow = false;
    let mut dense = false;
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        if super::syntax::keyword_eq(token, "auto-flow") && !flow { flow = true; }
        else if super::syntax::keyword_eq(token, "dense") && !dense { dense = true; }
        else { break; }
        index += 1;
    }
    if !flow { return None; }
    let mut tracks = Vec::new();
    for token in &tokens[index..] {
        let track = parse_single_track_checked(token)?;
        if BUILD { tracks.push(track); }
    }
    Some((dense, tracks))
}

fn grid<const BUILD: bool>(source: &str) -> Option<ParsedGrid> {
    let mut slashes = super::syntax::top_level_delimiters(source, b'/');
    let slash = slashes.next();
    if slashes.next().is_some() { return None; }
    let (left, right) = slash.map_or((source, ""), |slash| (&source[..slash], &source[slash + 1..]));
    let left_tokens = super::syntax::split_component_tokens(left);
    let right_tokens = super::syntax::split_component_tokens(right);
    let has_flow = |tokens: &[&str]| tokens.iter().any(|token| super::syntax::keyword_eq(token, "auto-flow"));
    let left_flow = has_flow(&left_tokens);
    let right_flow = has_flow(&right_tokens);
    if !left_flow && !right_flow {
        return Some(ParsedGrid { template: grid_template::<BUILD>(source)?,
            auto_rows: Vec::new(), auto_columns: Vec::new(), flow: GridAutoFlow::Row });
    }
    if slash.is_none() || left_flow && right_flow { return None; }
    let mut template = ParsedGridTemplate::default();
    let (dense, auto_rows, auto_columns) = if left_flow {
        template.columns = track_list::<BUILD>(right, true, true)?.0;
        let (dense, tracks) = auto_flow_tracks::<BUILD>(&left_tokens)?;
        (dense, tracks, Vec::new())
    } else {
        template.rows = track_list::<BUILD>(left, true, true)?.0;
        let (dense, tracks) = auto_flow_tracks::<BUILD>(&right_tokens)?;
        (dense, Vec::new(), tracks)
    };
    let flow = match (left_flow, dense) {
        (true, false) => GridAutoFlow::Row,
        (true, true) => GridAutoFlow::RowDense,
        (false, false) => GridAutoFlow::Column,
        (false, true) => GridAutoFlow::ColumnDense,
    };
    Some(ParsedGrid { template, auto_rows, auto_columns, flow })
}

pub fn parse_grid_checked(source: &str) -> Option<ParsedGrid> { grid::<true>(source) }

pub fn validate_grid(source: &str) -> bool { grid::<false>(source).is_some() }

#[derive(Clone, Debug)]
pub(crate) enum PreparedGridTemplateValue {
    Invalid,
    Areas(Vec<Vec<String>>),
    Template(ParsedGridTemplate),
    Grid(ParsedGrid),
}

#[derive(Clone, Debug)]
pub struct PreparedGridTemplate {
    source: String,
    pub(crate) value: PreparedGridTemplateValue,
}

impl PreparedGridTemplate {
    pub fn source(&self) -> &str { &self.source }

    pub(crate) fn heap_bytes(&self) -> usize {
        let payload = match &self.value {
            PreparedGridTemplateValue::Invalid => 0,
            PreparedGridTemplateValue::Areas(areas) => area_heap_bytes(areas),
            PreparedGridTemplateValue::Template(template) => track_list_heap_bytes(&template.rows)
                .saturating_add(track_list_heap_bytes(&template.columns))
                .saturating_add(area_heap_bytes(&template.areas)),
            PreparedGridTemplateValue::Grid(grid) => track_list_heap_bytes(&grid.template.rows)
                .saturating_add(track_list_heap_bytes(&grid.template.columns))
                .saturating_add(area_heap_bytes(&grid.template.areas))
                .saturating_add(track_vector_heap_bytes(&grid.auto_rows))
                .saturating_add(track_vector_heap_bytes(&grid.auto_columns)),
        };
        std::mem::size_of::<Self>().saturating_add(self.source.capacity()).saturating_add(payload)
    }
}

fn length_heap_bytes(value: &CssLength) -> usize {
    match value {
        CssLength::Calc(values) => std::mem::size_of_val(values.as_ref()),
        CssLength::CalcExpr(node) => std::mem::size_of::<CalcNode>()
            .saturating_add(calculation_heap_bytes(node)),
        CssLength::Min(values) | CssLength::Max(values) => std::mem::size_of::<Vec<CssLength>>()
            .saturating_add(length_list_heap_bytes(values)),
        CssLength::Clamp(values) => values.iter().fold(std::mem::size_of_val(values.as_ref()),
            |bytes, value| bytes.saturating_add(length_heap_bytes(value))),
        CssLength::FitContentArg(value) => std::mem::size_of::<CssLength>()
            .saturating_add(length_heap_bytes(value)),
        _ => 0,
    }
}

fn length_list_heap_bytes(values: &Vec<CssLength>) -> usize {
    values.iter().fold(values.capacity().saturating_mul(std::mem::size_of::<CssLength>()),
        |bytes, value| bytes.saturating_add(length_heap_bytes(value)))
}

fn calculation_heap_bytes(node: &CalcNode) -> usize {
    let boxed = |node: &CalcNode| std::mem::size_of::<CalcNode>()
        .saturating_add(calculation_heap_bytes(node));
    match node {
        CalcNode::Value(value) => length_heap_bytes(value),
        CalcNode::Scalar(_, _) => 0,
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b) | CalcNode::Quotient(a, b) =>
            boxed(a).saturating_add(boxed(b)),
        CalcNode::Mul(value, _) | CalcNode::Div(value, _) => boxed(value),
        CalcNode::Function(_, values) => values.iter()
            .fold(values.capacity().saturating_mul(std::mem::size_of::<CalcNode>()),
                |bytes, value| bytes.saturating_add(calculation_heap_bytes(value))),
    }
}

fn track_vector_heap_bytes(values: &Vec<GridTrackSize>) -> usize {
    values.iter()
        .fold(values.capacity().saturating_mul(std::mem::size_of::<GridTrackSize>()), |bytes, track|
            [&track.calc_length, &track.min_calc_length, &track.max_calc_length].into_iter().flatten()
                .fold(bytes, |bytes, value| bytes.saturating_add(length_heap_bytes(value))))
}

fn track_list_heap_bytes(parsed: &ParsedTrackList) -> usize {
    // Hash table entries/control bytes are estimates; keys and position Vecs
    // own additional capacity, while their headers are already in the slots.
    let names = parsed.line_names.iter().fold(parsed.line_names.capacity().saturating_mul(
        std::mem::size_of::<(String, Vec<usize>)>().saturating_add(1)), |bytes, (name, positions)|
            bytes.saturating_add(name.capacity())
                .saturating_add(positions.capacity().saturating_mul(std::mem::size_of::<usize>())));
    track_vector_heap_bytes(&parsed.tracks).saturating_add(track_vector_heap_bytes(&parsed.auto_repeat)).saturating_add(names)
}

fn area_heap_bytes(areas: &Vec<Vec<String>>) -> usize {
    areas.iter().fold(areas.capacity().saturating_mul(std::mem::size_of::<Vec<String>>()), |bytes, row|
        row.iter().fold(bytes.saturating_add(row.capacity().saturating_mul(std::mem::size_of::<String>())),
            |bytes, name| bytes.saturating_add(name.capacity())))
}

/// Charge shared payloads once across both declaration tiers and all rules.
pub(crate) fn prepared_grid_template_heap_bytes<'a>(values: impl IntoIterator<Item = &'a CssValue>) -> usize {
    let mut seen = HashSet::new();
    values.into_iter().fold(0usize, |bytes, value| {
        let CssValue::PreparedGridTemplate(value) = value else { return bytes; };
        if seen.insert(std::sync::Arc::as_ptr(value) as usize) {
            bytes.saturating_add(value.heap_bytes())
        } else { bytes }
    })
}

pub(crate) fn prepare_grid_template(id: super::properties::PropertyId, source: &str)
    -> std::sync::Arc<PreparedGridTemplate> {
    use super::properties::PropertyId;
    let value = match id {
        PropertyId::GridTemplate => parse_grid_template_checked(source).map(PreparedGridTemplateValue::Template),
        PropertyId::GridTemplateAreas => parse_grid_template_areas_checked(source).map(PreparedGridTemplateValue::Areas),
        PropertyId::Grid => parse_grid_checked(source).map(PreparedGridTemplateValue::Grid),
        _ => None,
    }.unwrap_or(PreparedGridTemplateValue::Invalid);
    std::sync::Arc::new(PreparedGridTemplate { source: source.to_owned(), value })
}

#[cfg(test)]
#[path = "../tests/test_grid_template_grammar.rs"]
mod template_grammar_tests;

/// Parse a CSS grid line value.
/// Returns: (numeric_value, named_reference)
/// numeric: positive = explicit 1-based line, 0 = auto,
/// negative > -10000 = negative line number, <= -10000 = span (encoded).
/// named: non-empty if referencing a named line like "content-start" or area "content".
pub fn parse_grid_line_named(v: &str) -> (i32, String) {
    let v = v.trim();
    if v == "auto" || v.is_empty() {
        return (0, String::new());
    }
    if v.starts_with("span ") {
        let rest = v[5..].trim();
        let n: i32 = rest.parse().unwrap_or(1);
        return (-(n + 10000), String::new());
    }
    if let Ok(n) = v.parse::<i32>() {
        return (n, String::new());
    }
    // Named line reference (e.g. "content", "content-start", "title-end")
    (0, v.to_string())
}

/// Convenience wrapper for parse_grid_line_named that discards the name.
pub fn parse_grid_line(v: &str) -> i32 {
    parse_grid_line_named(v).0
}

#[cfg(test)]
mod track_token_boundary_tests {
    use super::{parse_track_list, tokenize_track_list};
    use std::collections::HashMap;

    #[test]
    fn grid_tracks_preserve_comments_between_substituted_dimensions() {
        let variables = HashMap::from([
            ("--first".to_owned(), "120px".to_owned()),
            ("--second".to_owned(), "59px".to_owned()),
        ]);
        let value = super::super::resolve_var_references("var(--first)var(--second)", &variables);
        let tracks = parse_track_list(&value, &mut Vec::new());
        assert_eq!(tracks.len(), 2, "{value}");
        assert_eq!(tracks[0].value, 120.0);
        assert_eq!(tracks[1].value, 59.0);
    }

    #[test]
    fn grid_track_tokens_share_component_boundaries_without_splitting_blocks() {
        assert_eq!(tokenize_track_list("[start]120px/**/minmax(0,calc(20px + 3px))[end]"),
            vec!["[start]", "120px", "minmax(0,calc(20px + 3px))", "[end]"]);
        assert_eq!(tokenize_track_list("120px59px"), vec!["120px59px"]);
    }
}

#[cfg(test)]
mod grid_track_grammar_tests {
    use super::*;

    #[test]
    fn grid_track_grammar_accepts_complete_numeric_and_typed_track_sizes() {
        for (source, kind, value) in [
            ("0", GridTrackKind::Fixed, 0.0), ("-0", GridTrackKind::Fixed, 0.0),
            ("+0e2", GridTrackKind::Fixed, 0.0), ("+1.2e2PX", GridTrackKind::Fixed, 120.0),
            (".5e1fr", GridTrackKind::Fractional, 5.0), ("0fr", GridTrackKind::Fractional, 0.0),
            ("25%", GridTrackKind::Percent, 25.0), (r"120p\78", GridTrackKind::Fixed, 120.0),
            (r"1\66 r", GridTrackKind::Fractional, 1.0),
        ] {
            let track = parse_single_track_checked(source).expect(source);
            assert_eq!((track.kind, track.value), (kind, value), "{source}");
        }
        for source in ["auto", "MIN-content", "max-content", "1em", "1rem",
            "calc(100px + 10%)", "max(100px, 25%)", "clamp(0px, 25vw, 300px)",
            "minmax(0,1fr)", "minmax(auto,100px)", "minmax(max(20px,30px),1fr)",
            "fit-content(calc(100px + 10%))", r"m\69 nmax(0, 1FR)"] {
            assert!(parse_single_track_checked(source).is_some(), "{source}");
            assert!(validate_track_list(source), "{source}");
        }
        let track = parse_single_track_checked("minmax(max(20px,30px),1fr)").unwrap();
        assert_eq!(track.min_kind, GridTrackKind::Calc);
        assert_eq!(track.min_calc_length.unwrap().resolve(16.0, 400.0, 16.0), 30.0);
    }

    #[test]
    fn grid_track_grammar_rejects_malformed_tokens_and_nested_track_functions() {
        for source in ["1.fr", "1.px", "1.%", "1.e2px", "1", "+2", "-1px",
            "-1fr", "-1%", "NaN", "garbage", "calc(1)", "calc(0)", "calc(1px + 1)",
            "minmax(1fr,2fr)", "minmax(0,minmax(0,1fr))", "minmax(0,fit-content(10px))",
            "minmax(0,1fr,2fr)", "minmax(0,1fr", "fit-content(auto)", "fit-content(1fr)",
            "fit-content(minmax(0,1fr))", "fit-content(10px)junk", "100px59px"] {
            assert!(parse_single_track_checked(source).is_none(), "{source}");
            assert!(!validate_track_list(source), "{source}");
            let list = format!("[start] 120px [middle] {source} [end]");
            assert!(parse_track_list_checked(&list).is_none(), "{list}");
            assert!(!validate_track_list(&list), "{list}");
        }
    }

    #[test]
    fn grid_track_grammar_repeats_preserve_math_and_decoded_line_names() {
        let parsed = parse_track_list_checked(
            r"[start] repeat(calc(1 + 1), [a] minmax(0,1fr) [b]) [end]").unwrap();
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.line_names["start"], vec![0]);
        assert_eq!(parsed.line_names["a"], vec![0, 1]);
        assert_eq!(parsed.line_names["b"], vec![1, 2]);
        assert_eq!(parsed.line_names["end"], vec![2]);
        assert!(parsed.tracks.iter().all(|track| track.kind == GridTrackKind::MinMax));
        let parsed = parse_track_list_checked(r"[\61 ]120px/**/calc(20px + 3px)[end]").unwrap();
        assert_eq!(parsed.line_names["a"], vec![0]);
        assert_eq!(parsed.line_names["end"], vec![2]);
        assert_eq!(parsed.tracks[1].calc_length.as_ref().unwrap().resolve(16.0, 400.0, 16.0), 23.0);
        let subgrid = parse_track_list_checked("SUBGRID [start] [middle] [end]").unwrap();
        assert!(subgrid.tracks[0].is_subgrid());
        assert_eq!(subgrid.line_names["middle"], vec![1]);
        assert_eq!(parse_track_list_checked("none"), Some(ParsedTrackList::default()));
    }

    #[test]
    fn grid_track_grammar_auto_repeat_uses_fixed_sizes_and_keeps_its_position() {
        for mode in ["auto-fill", "auto-fit"] {
            let parsed = parse_track_list_checked(&format!(
                "50px repeat({mode}, minmax(120px,1fr)) 25%")).unwrap();
            assert_eq!(parsed.tracks.len(), 3);
            assert_eq!(parsed.tracks[0], GridTrackSize::fixed(50.0));
            assert_eq!((parsed.tracks[1].kind, parsed.tracks[1].value), (GridTrackKind::Auto, -1.0));
            assert_eq!(parsed.tracks[2], GridTrackSize::percent(25.0));
            assert_eq!(parsed.auto_repeat.len(), 1);
            assert_eq!(parsed.auto_fit, mode == "auto-fit");
        }
        for source in ["repeat(auto-fit,minmax(auto,120px))", "repeat(auto-fill,0)",
            "repeat(2,50px) repeat(auto-fill,100px)", "minmax(auto,50px) repeat(auto-fill,100px)"] {
            assert!(validate_track_list(source), "{source}");
        }
        for source in ["repeat(0,100px)", "repeat(-1,100px)", "repeat(1.,100px)",
            "repeat(2)", "repeat(2,)", "repeat(2,none)", "repeat(2,[only])",
            "repeat(2,repeat(2,100px))", "repeat(auto-fit,1fr)",
            "repeat(auto-fill,minmax(auto,1fr))", "1fr repeat(auto-fill,100px)",
            "repeat(auto-fit,100px) repeat(auto-fill,100px)", "[auto] 100px", "[span] 100px",
            "[initial] 100px", "[only]", "[broken 100px", "subgrid 100px", "none 100px"] {
            assert!(parse_track_list_checked(source).is_none(), "{source}");
            assert!(!validate_track_list(source), "{source}");
        }
    }

    #[test]
    fn grid_track_grammar_failed_list_does_not_publish_partial_metadata() {
        let mut repeat = vec![GridTrackSize::fixed(70.0)];
        let mut names = HashMap::from([("retained".to_owned(), vec![0, 1])]);
        let mut auto_fit = true;
        let before = (repeat.clone(), names.clone(), auto_fit);
        for source in ["[lost] repeat(auto-fill,120px) 1.px", "[lost] repeat(2,1.fr)",
            "[lost] 120px 2", "[lost] minmax(1fr,100px)"] {
            assert!(parse_track_list_with_names(source, &mut repeat, &mut names, &mut auto_fit).is_empty());
            assert_eq!((&repeat, &names, auto_fit), (&before.0, &before.1, before.2), "{source}");
        }
    }

    #[test]
    fn grid_track_grammar_validation_does_not_materialize_repeat_counts() {
        let (parsed, fixed) = track_list::<false>(
            "repeat(2147483647,[a] 1px [b])", true, true).unwrap();
        assert!(fixed);
        assert_eq!(parsed, ParsedTrackList::default());
        for source in ["[a] 120px [b] 1fr [c]", "repeat(2,minmax(0,1fr))",
            "repeat(auto-fit,minmax(120px,1fr))", "subgrid [a] [b]"] {
            assert_eq!(validate_track_list(source), parse_track_list_checked(source).is_some(), "{source}");
        }
    }
}
