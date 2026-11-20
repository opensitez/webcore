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
    /// Line names inside the `auto-fill`/`auto-fit` pattern, by position in
    /// the pattern (`0..=auto_repeat.len()`). Layout expands them with the
    /// repetition count (css-grid-1 §7.2.3.2).
    pub auto_repeat_names: HashMap<String, Vec<usize>>,
}

pub(crate) fn fixed_size(track: &GridTrackSize) -> bool {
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
        // css-grid-2 §9: `subgrid <line-name-list>?`, where the list takes
        // `<line-names>`, `repeat(<integer>, <line-names>+)` and one
        // `repeat(auto-fill, <line-names>+)`. Integer repeats expand here.
        // The auto-fill pattern keeps its names by pattern position in
        // `auto_repeat_names`, and `auto_repeat` holds one `Subgrid`
        // placeholder per pattern line whose `value` is the line where the
        // pattern goes; layout expands it once the span is known.
        let mut position = 0usize;
        let mut auto_fill = false;
        for token in &tokens[1..] {
            if token.starts_with('[') {
                line_names::<BUILD>(token, position, &mut parsed.line_names)?;
                position = position.checked_add(1)?;
                continue;
            }
            let body = function_body(token, "repeat")?;
            let parts = super::value_parse::split_top_level_commas(body);
            if parts.len() != 2 { return None; }
            let pattern = super::syntax::split_component_tokens(parts[1].trim());
            if pattern.is_empty() || pattern.iter().any(|name| !name.starts_with('[')) { return None; }
            let count = parts[0].trim();
            if super::syntax::keyword_eq(count, "auto-fill") {
                if auto_fill { return None; }
                auto_fill = true;
                for (index, names) in pattern.iter().enumerate() {
                    line_names::<BUILD>(names, index, &mut parsed.auto_repeat_names)?;
                }
                if BUILD {
                    parsed.auto_repeat = vec![GridTrackSize { value: position as f32, ..GridTrackSize::subgrid() };
                        pattern.len()];
                }
            } else {
                let count = super::calc::parse_positive_integer(count)? as usize;
                if count.checked_mul(pattern.len())? > 10_000 { return None; }
                for _ in 0..count {
                    for names in &pattern {
                        line_names::<BUILD>(names, position, &mut parsed.line_names)?;
                        position += 1;
                    }
                }
            }
        }
        if BUILD {
            // `min_value` keeps the number of fixed name sets around the pattern.
            for placeholder in &mut parsed.auto_repeat { placeholder.min_value = position as f32; }
            parsed.tracks.push(GridTrackSize::subgrid());
        }
        return Some((parsed, false));
    }
    let mut has_track = false;
    let mut all_fixed = true;
    // css-grid-3 §3.1.1: an auto-repeat pattern may hold intrinsic sizes
    // (`<intrinsic-or-fixed-size>`); the tracks around it stay fixed.
    let mut outer_fixed = true;
    let mut pattern_ok = true;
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
                if auto_repeat { return None; }
                pattern_ok = pattern_fixed || intrinsic_or_fixed_pattern(parts[1].trim());
                auto_repeat = true;
                parsed.auto_fit = super::syntax::keyword_eq(count, "auto-fit");
                if BUILD {
                    parsed.auto_repeat = pattern.tracks;
                    parsed.auto_repeat_names = pattern.line_names;
                    // Layout already recognizes this position-preserving placeholder.
                    parsed.tracks.push(GridTrackSize { value: -1.0, ..GridTrackSize::auto() });
                }
            } else {
                outer_fixed &= pattern_fixed;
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
            outer_fixed &= fixed_size(&track);
            if BUILD { parsed.tracks.push(track); }
        }
    }
    (has_track && (!auto_repeat || outer_fixed && pattern_ok)).then_some((parsed, all_fixed))
}

/// Whether every track of an auto-repeat pattern is a `<fixed-size>` or an
/// `<intrinsic-size>`: no flexible breadth outside a fixed `minmax()`.
fn intrinsic_or_fixed_pattern(source: &str) -> bool {
    super::syntax::split_component_tokens(source).into_iter().filter(|token| !token.starts_with('['))
        .all(|token| parse_single_track_checked(token).is_some_and(|track| fixed_size(&track)
            || track.kind != GridTrackKind::Fractional && track.max_kind != GridTrackKind::Fractional
                && track.min_kind != GridTrackKind::Fractional))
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
#[cfg(test)]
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

pub(crate) fn length_heap_bytes(value: &CssLength) -> usize {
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
        match value {
            CssValue::PreparedGridTemplate(value) if seen.insert(std::sync::Arc::as_ptr(value) as usize) =>
                bytes.saturating_add(value.heap_bytes()),
            CssValue::PreparedGridPlacement(value) if seen.insert(std::sync::Arc::as_ptr(value) as usize) => {
                let mut payload = std::mem::size_of::<PreparedGridPlacement>() + value.source.capacity()
                    + value.lines.capacity() * std::mem::size_of::<(usize, std::sync::Arc<ParsedGridLine>)>()
                    + value.projections.capacity() * std::mem::size_of::<GridLineProjection>()
                    + value.projections.iter().map(|projection| projection.name.capacity()).sum::<usize>();
                for (_, line) in &value.lines {
                    if seen.insert(std::sync::Arc::as_ptr(line) as usize) { payload += line.heap_bytes(); }
                }
                bytes.saturating_add(payload)
            }
            _ => bytes,
        }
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

const GRID_SPAN_ENCODING_OFFSET: i32 = 10_000;
const LEGACY_GRID_LINE_LIMIT: i32 = GRID_SPAN_ENCODING_OFFSET - 1;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedGridLine {
    pub span: bool,
    pub number: Option<i32>,
    pub calculation: Option<std::sync::Arc<CalcNode>>,
    pub name: String,
    /// After finalization: the integer math that read `ex`/`ch`/`ic`/`cap`/
    /// `lh` (or their root forms), kept so layout can redo it with measured font metrics (the cascade
    /// has no font system and used default ratios for `number`).
    pub metric_calculation: Option<std::sync::Arc<CalcNode>>,
}

impl ParsedGridLine {
    fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.name.capacity()
            + self.calculation.as_ref().map_or(0, |node| calculation_heap_bytes(node))
    }
    fn bare_name(&self) -> bool {
        !self.span && self.number.is_none() && self.calculation.is_none() && !self.name.is_empty()
    }
    pub(crate) fn css(&self) -> String {
        let mut parts = Vec::new();
        if self.span { parts.push("span".to_owned()); }
        if let Some(node) = &self.calculation {
            parts.push(format!("calc({})", super::calc::serialize_calculation(node,
                &crate::html::serializer::serialize_length)));
        } else if let Some(number) = self.number {
            if number == 0 && !self.span { return "auto".into(); }
            parts.push(number.to_string());
        }
        if !self.name.is_empty() { parts.push(super::syntax::serialize_identifier(&self.name)); }
        if parts.is_empty() { "auto".into() } else { parts.join(" ") }
    }
    fn legacy(&self) -> (i32, String) {
        let number = self.number.unwrap_or(if self.span { 1 } else { 0 });
        if self.span {
            let encoded = -(number.clamp(1, LEGACY_GRID_LINE_LIMIT) + GRID_SPAN_ENCODING_OFFSET);
            return (encoded, if self.name.is_empty() { String::new() } else { self.css() });
        }
        if !self.name.is_empty() {
            return (0, self.number.map_or_else(|| self.name.clone(), |n| format!("{n} {}", self.name)));
        }
        // The old layout representation reserves large negatives for spans.
        // Bound only that projection; the typed computed value is retained.
        (number.clamp(-LEGACY_GRID_LINE_LIMIT, LEGACY_GRID_LINE_LIMIT), String::new())
    }
    fn needs_metadata(&self) -> bool {
        self.calculation.is_some() || self.metric_calculation.is_some()
            || self.number.is_some_and(|n| n > LEGACY_GRID_LINE_LIMIT || n < -LEGACY_GRID_LINE_LIMIT)
            || (!self.name.is_empty() && super::syntax::keyword_token(&self.name).is_none())
    }
}

pub(crate) fn parse_grid_line_checked(source: &str) -> Option<ParsedGridLine> {
    let parts = super::syntax::split_component_tokens(source);
    if parts.len() == 1 && super::syntax::keyword_eq(parts[0], "auto") { return Some(Default::default()); }
    if parts.is_empty() || parts.len() > 3 { return None; }
    // `span && [<integer> || <custom-ident>]`: the bracketed pair is one
    // component, so `span` cannot sit between them (WPT `grid-row-invalid`:
    // `2 span first`).
    if parts.len() == 3 && super::syntax::keyword_eq(parts[1], "span") { return None; }
    let mut line = ParsedGridLine::default();
    let mut numeric_is_math = false;
    for part in parts {
        if super::syntax::keyword_eq(part, "span") {
            if line.span { return None; }
            line.span = true;
        } else if let Some(integer) = super::calc::parse_grid_integer_value(part) {
            if line.number.is_some() || line.calculation.is_some() { return None; }
            numeric_is_math = super::calc::is_math_function(part);
            match integer {
                CssValue::Integer(number) => line.number = Some(number),
                CssValue::IntegerCalculation(node) => line.calculation = Some(node),
                _ => unreachable!("integer parser returns only typed integers"),
            }
        } else {
            let name = super::syntax::keyword_token(part)?;
            if !line.name.is_empty() || ["auto", "default", "initial", "inherit", "unset", "revert", "revert-layer"]
                .iter().any(|keyword| name.eq_ignore_ascii_case(keyword)) { return None; }
            line.name = name.into_owned();
        }
    }
    if line.span && line.number.is_none() && line.calculation.is_none() && line.name.is_empty() { return None; }
    if let Some(number) = &mut line.number {
        if (!line.span && *number == 0) || (line.span && !numeric_is_math && *number < 1) { return None; }
        if line.span && numeric_is_math { *number = (*number).max(1); }
    }
    Some(line)
}

#[derive(Clone, Debug)]
pub struct PreparedGridPlacement {
    pub(crate) source: String,
    pub(crate) lines: Vec<(usize, std::sync::Arc<ParsedGridLine>)>,
    projections: Vec<GridLineProjection>,
}

#[derive(Clone, Debug)]
struct GridLineProjection {
    number: i32,
    name: String,
    metadata: bool,
}

impl GridLineProjection {
    fn new(line: &ParsedGridLine) -> Self {
        #[cfg(test)]
        GRID_LINE_PROJECTIONS.with(|count| count.set(count.get() + 1));
        let (number, name) = line.legacy();
        Self { number, name, metadata: line.needs_metadata() }
    }
}

#[cfg(test)]
thread_local! {
    static GRID_LINE_PROJECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) const GRID_PLACEMENT_LONGHANDS: &[&str] = &[
    "grid-row-start", "grid-column-start", "grid-row-end", "grid-column-end",
];

pub(crate) fn placement_shorthand_longhands(property: &str) -> Option<&'static [&'static str]> {
    Some(match property {
        "grid-row" => &["grid-row-start", "grid-row-end"],
        "grid-column" => &["grid-column-start", "grid-column-end"],
        "grid-area" => GRID_PLACEMENT_LONGHANDS,
        _ => return None,
    })
}

pub(crate) fn placement_indices(id: properties::PropertyId) -> Option<&'static [usize]> {
    use properties::PropertyId::*;
    Some(match id { GridRowStart => &[0], GridColumnStart => &[1], GridRowEnd => &[2], GridColumnEnd => &[3],
        GridRow => &[0, 2], GridColumn => &[1, 3], GridArea => &[0, 1, 2, 3], _ => return None })
}

fn placement_parts(source: &str, limit: usize) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0;
    for slash in super::syntax::top_level_delimiters(source, b'/') {
        if parts.len() + 1 >= limit { return None; }
        parts.push(&source[start..slash]); start = slash + 1;
    }
    parts.push(&source[start..]);
    Some(parts)
}

pub(crate) fn placement_inline_expansion(property: &str, source: &str) -> Option<Vec<(&'static str, String)>> {
    let names = placement_shorthand_longhands(property)?;
    if let Some(keyword) = super::css_wide_keyword(source) {
        return Some(names.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    if super::apply::value_needs_substitution(source) { return None; }
    let parts = placement_parts(source, names.len())?;
    // Validate the complete declaration before exposing any component.
    let prepared = prepare_grid_placement(properties::resolve(property), source)?;
    let mut values = parts.iter().map(|part| {
        let parsed = parse_grid_line_checked(part)?;
        // Keep math at specified-value time: in particular span calc(-2)
        // must not be rewritten to its computed, range-clamped span 1.
        if !super::syntax::split_component_tokens(part).iter().any(|part| super::calc::is_math_function(part)) {
            return Some(parsed.css());
        }
        let mut values = Vec::new();
        if parsed.span { values.push("span".to_owned()); }
        for token in super::syntax::split_component_tokens(part) {
            if super::calc::parse_grid_integer_value(token).is_some() { values.push(token.trim().to_owned()); }
        }
        if !parsed.name.is_empty() { values.push(super::syntax::serialize_identifier(&parsed.name)); }
        Some(values.join(" "))
    }).collect::<Option<Vec<_>>>()?;
    for (_, line) in prepared.lines.iter().skip(values.len()) { values.push(line.css()); }
    Some(names.iter().copied().zip(values).collect())
}

pub(crate) fn placement_shorthand_css(property: &str, values: &[String]) -> String {
    let Some(names) = placement_shorthand_longhands(property) else { return String::new(); };
    if values.len() != names.len() || values.iter().any(String::is_empty) { return String::new(); }
    if let Some(keyword) = super::css_wide_keyword(&values[0]) {
        return if values.iter().all(|value| super::css_wide_keyword(value) == Some(keyword)) {
            keyword.into()
        } else { String::new() };
    }
    if values.iter().any(|value| super::css_wide_keyword(value).is_some()) { return String::new(); }
    let Some(parsed) = values.iter().map(|value| parse_grid_line_checked(value)).collect::<Option<Vec<_>>>()
        else { return String::new(); };
    let omitted = |source: usize, target: usize| if parsed[source].bare_name() {
        parsed[source] == parsed[target]
    } else { parsed[target] == ParsedGridLine::default() };
    let mut count = values.len();
    if count == 4 {
        if omitted(1, 3) { count -= 1; }
        if count == 3 && omitted(0, 2) { count -= 1; }
        if count == 2 && omitted(0, 1) { count -= 1; }
    } else if omitted(0, 1) { count -= 1; }
    values[..count].join(" / ")
}

pub(crate) fn prepare_grid_placement(id: properties::PropertyId, source: &str) -> Option<std::sync::Arc<PreparedGridPlacement>> {
    let indices = placement_indices(id)?;
    let parts = placement_parts(source, indices.len())?;
    let mut values = parts.into_iter().map(parse_grid_line_checked).collect::<Option<Vec<_>>>()?;
    let omitted = |line: &ParsedGridLine| if line.bare_name() { line.clone() } else { ParsedGridLine::default() };
    if indices.len() == 2 && values.len() == 1 { values.push(omitted(&values[0])); }
    if indices.len() == 4 {
        if values.len() == 1 { values.push(omitted(&values[0])); }
        if values.len() == 2 { values.push(omitted(&values[0])); }
        if values.len() == 3 { values.push(omitted(&values[1])); }
    }
    let projections = values.iter().map(GridLineProjection::new).collect();
    Some(std::sync::Arc::new(PreparedGridPlacement { source: source.into(), projections,
        lines: indices.iter().copied().zip(values.into_iter().map(std::sync::Arc::new)).collect() }))
}

pub(crate) fn set_grid_line(style: &mut ComputedStyle, index: usize, line: std::sync::Arc<ParsedGridLine>) {
    let projection = GridLineProjection::new(&line);
    set_projected_grid_line(style, index, &line, &projection);
}

fn set_projected_grid_line(style: &mut ComputedStyle, index: usize, line: &std::sync::Arc<ParsedGridLine>,
    projection: &GridLineProjection) {
    let number = projection.number;
    let name = projection.name.clone();
    style.layout.grid_area.clear();
    match index {
        0 => { style.layout.grid_row_start = number; style.layout.grid_row_start_name = name; }
        1 => { style.layout.grid_column_start = number; style.layout.grid_column_start_name = name; }
        2 => { style.layout.grid_row_end = number; style.layout.grid_row_end_name = name; }
        3 => { style.layout.grid_column_end = number; style.layout.grid_column_end_name = name; }
        _ => unreachable!(),
    }
    let retained = projection.metadata.then(|| line.clone());
    if retained.is_some() || style.rare().grid_placement.is_some() {
        let slots = &mut style.rare_mut().grid_placement;
        if retained.is_some() && slots.is_none() { *slots = Some(Box::new(Default::default())); }
        if let Some(slots) = slots { slots[index] = retained; }
        if slots.as_ref().is_some_and(|slots| slots.iter().all(Option::is_none)) { *slots = None; }
    }
}

pub(crate) fn computed_grid_line(style: &ComputedStyle, index: usize) -> std::sync::Arc<ParsedGridLine> {
    if let Some(line) = style.rare().grid_placement.as_ref().and_then(|slots| slots[index].as_ref()) { return line.clone(); }
    let (number, name) = match index {
        0 => (style.layout.grid_row_start, &style.layout.grid_row_start_name), 1 => (style.layout.grid_column_start, &style.layout.grid_column_start_name),
        2 => (style.layout.grid_row_end, &style.layout.grid_row_end_name), 3 => (style.layout.grid_column_end, &style.layout.grid_column_end_name), _ => unreachable!(),
    };
    if !name.is_empty() && let Some(line) = parse_grid_line_checked(name) { return std::sync::Arc::new(line); }
    std::sync::Arc::new(if number <= -GRID_SPAN_ENCODING_OFFSET {
        ParsedGridLine { span: true, number: Some(-(number + GRID_SPAN_ENCODING_OFFSET)), ..Default::default() }
    } else { ParsedGridLine { number: (number != 0).then_some(number), ..Default::default() } })
}

/// Borrow computed placement without allocating an Arc or reparsing CSS math.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GridPlacementLine<'a> {
    pub span: bool,
    pub number: Option<i32>,
    pub name: &'a str,
}

pub(crate) fn grid_placement_line(style: &ComputedStyle, index: usize) -> GridPlacementLine<'_> {
    if let Some(line) = style.rare().grid_placement.as_ref().and_then(|slots| slots[index].as_ref()) {
        return GridPlacementLine { span: line.span, number: line.number, name: &line.name };
    }
    let (number, name) = match index {
        0 => (style.layout.grid_row_start, &style.layout.grid_row_start_name), 1 => (style.layout.grid_column_start, &style.layout.grid_column_start_name),
        2 => (style.layout.grid_row_end, &style.layout.grid_row_end_name), 3 => (style.layout.grid_column_end, &style.layout.grid_column_end_name), _ => unreachable!(),
    };
    grid_placement_line_from_legacy(number, name)
}

pub(crate) fn grid_placement_line_from_legacy(raw: i32, name: &str) -> GridPlacementLine<'_> {
    let span = raw <= -GRID_SPAN_ENCODING_OFFSET;
    let mut number = if span { Some(-(raw + GRID_SPAN_ENCODING_OFFSET)) } else { (raw != 0).then_some(raw) };
    let mut name = name;
    if span { name = name.strip_prefix("span ").unwrap_or(name); }
    if !name.is_empty() && let Some((first, rest)) = name.split_once(' ')
        && let Ok(n) = first.parse::<i32>() {
        number = Some(n);
        name = rest;
    }
    GridPlacementLine { span, number, name }
}

pub(crate) fn copy_grid_line_metadata(style: &mut ComputedStyle, source: &ComputedStyle, index: usize) {
    style.layout.grid_area.clear();
    let value = source.rare().grid_placement.as_ref().and_then(|slots| slots[index].clone());
    if value.is_some() || style.rare().grid_placement.is_some() {
        let slots = &mut style.rare_mut().grid_placement;
        if value.is_some() && slots.is_none() { *slots = Some(Box::new(Default::default())); }
        if let Some(slots) = slots { slots[index] = value; }
        if slots.as_ref().is_some_and(|slots| slots.iter().all(Option::is_none)) { *slots = None; }
    }
}

pub(crate) fn retained_grid_placement_heap_bytes(style: &ComputedStyle, seen: &mut HashSet<usize>) -> usize {
    let Some(slots) = &style.rare().grid_placement else { return 0; };
    slots.iter().flatten().fold(std::mem::size_of_val(slots.as_ref()), |bytes, line| {
        if seen.insert(std::sync::Arc::as_ptr(line) as usize) { bytes.saturating_add(line.heap_bytes()) } else { bytes }
    })
}

pub(crate) fn apply_prepared_grid_placement(style: &mut ComputedStyle, value: &PreparedGridPlacement) {
    for ((index, line), projection) in value.lines.iter().zip(&value.projections) {
        set_projected_grid_line(style, *index, line, projection);
    }
}

pub(crate) fn finalize_grid_placement(style: &mut ComputedStyle, resolve: &impl Fn(&CalcNode) -> f64) {
    for index in 0..4 {
        let line = style.rare().grid_placement.as_ref().and_then(|slots| slots[index].clone());
        if let Some(line) = line.filter(|line| line.calculation.is_some()) {
            let mut line = line.as_ref().clone();
            let calculation = line.calculation.take().unwrap();
            let value = super::calc::calculated_integer(resolve(&calculation));
            line.number = Some(if line.span { value.max(1) } else { value });
            // `lh` too: the cascade takes `line-height: normal` as 1.2, while
            // layout measures the font's own normal line height.
            line.metric_calculation = calculation.has_font_relative().then_some(calculation);
            set_grid_line(style, index, std::sync::Arc::new(line));
        }
    }
}

/// Whether any finalized placement still waits for measured font metrics.
pub(crate) fn has_metric_grid_lines(style: &ComputedStyle) -> bool {
    style.rare().grid_placement.as_ref()
        .is_some_and(|slots| slots.iter().flatten().any(|line| line.metric_calculation.is_some()))
}

/// Redo `ex`/`ch`/`ic`/`cap` placement math with measured metrics
/// (`resolve`), replacing the default-ratio integers finalization computed.
/// Returns whether any line changed.
pub(crate) fn refine_metric_grid_lines(style: &mut ComputedStyle, resolve: &impl Fn(&CalcNode) -> f64) -> bool {
    let mut changed = false;
    for index in 0..4 {
        let Some(line) = style.rare().grid_placement.as_ref().and_then(|slots| slots[index].clone())
            .filter(|line| line.metric_calculation.is_some()) else { continue };
        let value = super::calc::calculated_integer(resolve(line.metric_calculation.as_deref().unwrap()));
        let value = if line.span { value.max(1) } else { value };
        if line.number != Some(value) {
            let mut line = line.as_ref().clone();
            line.number = Some(value);
            set_grid_line(style, index, std::sync::Arc::new(line));
            changed = true;
        }
    }
    changed
}

/// Legacy layout projection; declaration consumers use the checked parser.
pub fn parse_grid_line_named(v: &str) -> (i32, String) {
    parse_grid_line_checked(v).map(|line| line.legacy()).unwrap_or_default()
}

/// Convenience wrapper for parse_grid_line_named that discards the name.
pub fn parse_grid_line(v: &str) -> i32 {
    parse_grid_line_named(v).0
}

#[cfg(test)]
#[path = "../tests/test_grid_line_grammar.rs"]
mod grid_line_grammar_tests;

#[cfg(test)]
mod track_token_boundary_tests {
    use super::{parse_track_list, tokenize_track_list};
    use std::collections::HashMap;

    #[test]
    fn grid_tracks_preserve_comments_between_substituted_dimensions() {
        let variables = crate::types::var_map::VarMap::from([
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
            "repeat(2,50px) repeat(auto-fill,100px)", "minmax(auto,50px) repeat(auto-fill,100px)",
            // css-grid-3 §3.1.1 intrinsic repetitions.
            "repeat(auto-fill,auto)", "1px [a] repeat(auto-fit,[b] min-content max-content) 3px",
            "repeat(auto-fill,minmax(30px,5fr) [two] fit-content(200px))", "repeat(auto-fill,minmax(auto,min-content))"] {
            assert!(validate_track_list(source), "{source}");
        }
        for source in ["repeat(0,100px)", "repeat(-1,100px)", "repeat(1.,100px)",
            "repeat(2)", "repeat(2,)", "repeat(2,none)", "repeat(2,[only])",
            "repeat(2,repeat(2,100px))", "repeat(auto-fit,1fr)",
            "repeat(auto-fill,minmax(auto,1fr))", "1fr repeat(auto-fill,100px)",
            "repeat(auto-fit,100px) repeat(auto-fill,100px)", "auto repeat(auto-fill,auto)",
            "repeat(auto-fill,auto) repeat(5,auto)", "repeat(auto-fill,minmax(fit-content(200px),auto))", "[auto] 100px", "[span] 100px",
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
