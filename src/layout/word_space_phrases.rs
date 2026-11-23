use super::{InlineContinuationPlan, InlineItem, InlineItemKind, LayoutEngine, WebCore};
use crate::css::text_spacing::{WORD_SPACE_AUTO_PHRASE, word_space_separator};
use crate::layout::auto_phrase::{WordSpaceRun, word_space_run_boundaries};
use std::cell::Cell;

thread_local! {
    static COLLECTING: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Tracks whether this formatting context needs a phrase pass. Nested
/// collectors can use the same mechanism without marking the outer context.
pub(in crate::layout) struct WordSpacePhraseScope(Option<bool>);

impl WordSpacePhraseScope {
    pub(in crate::layout) fn enter() -> Self { Self(COLLECTING.with(|state| state.replace(Some(false)))) }

    pub(in crate::layout) fn finish(self) -> bool { COLLECTING.with(|state| state.get()) == Some(true) }
}

impl Drop for WordSpacePhraseScope {
    fn drop(&mut self) { COLLECTING.with(|state| state.set(self.0)); }
}

pub(super) fn defer_phrase_expansion() -> bool {
    COLLECTING.with(|state| {
        if state.get().is_none() { return false; }
        state.set(Some(true));
        true
    })
}

struct Separator {
    item: usize,
    offset: usize,
    path: Vec<usize>,
    within_item: bool,
}

/// Phrase placement uses the actual flattened source and inline paths of the
/// items. Intrinsic collections prepend an extra path component for the root.
#[inline(never)]
pub(in crate::layout) fn apply_word_space_phrases(
    engine: &LayoutEngine, root: &WebCore, items: &mut Vec<InlineItem>,
    continuations: Option<&mut InlineContinuationPlan>, font_px: f32, root_font_px: f32,
    split_blocks: bool, path_prefix: usize,
) -> String {
    let mut text = String::new();
    if split_blocks {
        super::collect_flat_text_mode::<true>(&engine.component_registry, root, &mut text, true, false);
    } else {
        super::collect_flat_text_mode::<false>(&engine.component_registry, root, &mut text, true, false);
    }
    let mut runs = Vec::new();
    let mut indices = Vec::new();
    let mut separators = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let InlineItemKind::Text { text_start, text_len, path, .. } = &item.kind && *text_len > 0 {
            let path = path.get(path_prefix..).unwrap_or_default();
            if let Some(node) = super::resolve_path(root, path) {
                runs.push(WordSpaceRun { start: *text_start, end: text_start + text_len,
                    language: node.style.font.content_hyphenation, path });
                indices.push(index);
            }
        } else if item.is_forced_break() || matches!(item.kind, InlineItemKind::Atomic { .. } | InlineItemKind::Block { .. })
            || matches!(&item.kind, InlineItemKind::Text { text_len: 0, path, .. }
                if super::resolve_path(root, path.get(path_prefix..).unwrap_or_default()).is_some_and(|node| node.tag == "wbr"))
        {
            collect_separators(root, items, &text, &runs, &indices, &mut separators);
            runs.clear();
            indices.clear();
        }
    }
    collect_separators(root, items, &text, &runs, &indices, &mut separators);
    if separators.is_empty() { return text; }

    let originals = std::mem::take(items);
    items.reserve(originals.len() + separators.len());
    let mut boundaries = continuations.as_ref().map(|_| Vec::with_capacity(originals.len() + 1));
    let mut separators = separators.into_iter().peekable();
    for (index, item) in originals.into_iter().enumerate() {
        let before = items.len();
        while let Some(separator) = separators.next_if(|gap| gap.item == index && !gap.within_item) {
            push_separator(engine, root, items, &separator, font_px, root_font_px, path_prefix);
        }
        if let Some(boundaries) = boundaries.as_mut() { boundaries.push((before, items.len())); }

        if !separators.peek().is_some_and(|gap| gap.item == index) {
            items.push(item);
            continue;
        }
        let InlineItemKind::Text { text_start, text_len, ref path, .. } = item.kind else { unreachable!() };
        let (owner, size) = owner_font(root, path.get(path_prefix..).unwrap_or_default(), font_px, root_font_px);
        let end = text_start + text_len;
        let mut from = text_start;
        while let Some(separator) = separators.next_if(|gap| gap.item == index) {
            let offset = separator.offset;
            let mut piece = item.clone();
            if let InlineItemKind::Text { text_start, text_len, .. } = &mut piece.kind {
                *text_start = from;
                *text_len = offset - from;
            }
            piece.advance = measure(engine, &text[from..offset], owner, size, root_font_px);
            if from != text_start {
                piece.breakable = false;
                piece.emergency_break = super::EmergencyBreak::None;
            }
            piece.break_after = false;
            piece.edge_trim = super::EdgeTrim::None;
            items.push(piece);
            push_separator(engine, root, items, &separator, font_px, root_font_px, path_prefix);
            from = offset;
        }
        let mut rest = item;
        if let InlineItemKind::Text { text_start, text_len, .. } = &mut rest.kind {
            *text_start = from;
            *text_len = end - from;
        }
        rest.advance = measure(engine, &text[from..end], owner, size, root_font_px);
        rest.breakable = false;
        rest.emergency_break = super::EmergencyBreak::None;
        items.push(rest);
    }
    if let (Some(plan), Some(mut boundaries)) = (continuations, boundaries) {
        boundaries.push((items.len(), items.len()));
        for owner in &mut plan.owners {
            owner.end = boundaries[owner.end].0;
            owner.start = boundaries[owner.start].1.min(owner.end);
        }
    }
    text
}

fn collect_separators(root: &WebCore, items: &[InlineItem], text: &str, runs: &[WordSpaceRun<'_>],
    indices: &[usize], separators: &mut Vec<Separator>)
{
    word_space_run_boundaries(text, runs, |offset, owner, left| {
        let Some(node) = super::resolve_path(root, owner) else { return };
        let flags = node.style.text.word_space_transform;
        if word_space_separator(flags).is_none() { return; }
        let within_item = offset < runs[left].end;
        let item = if within_item {
            if flags & WORD_SPACE_AUTO_PHRASE == 0 { return; }
            indices[left]
        } else {
            let left_flags = super::resolve_path(root, runs[left].path).map_or(0, |n| n.style.text.word_space_transform);
            let right_flags = super::resolve_path(root, runs[left + 1].path).map_or(0, |n| n.style.text.word_space_transform);
            if (flags | left_flags | right_flags) & WORD_SPACE_AUTO_PHRASE == 0 { return; }
            let mut at = indices[left] + 1;
            while at < indices[left + 1] && items[at].inline_box_end { at += 1; }
            at
        };
        separators.push(Separator { item, offset, path: owner.to_vec(), within_item });
    });
}

fn owner_font<'a>(root: &'a WebCore, path: &[usize], mut size: f32, root_font_px: f32) -> (&'a WebCore, f32) {
    let mut owner = root;
    for &child in path {
        owner = &owner.effective_children()[child];
        size = owner.style.font_size_px(size, root_font_px);
    }
    (owner, size)
}

fn measure(engine: &LayoutEngine, text: &str, owner: &WebCore, size: f32, root_font_px: f32) -> f32 {
    let style = &owner.style;
    let _vertical = super::vertical_measurement(style);
    let (letter, word) = super::resolved_spacings(engine, style, size, root_font_px);
    let text = super::inline_measurement_text(text, crate::css::case_mapping::TextTransformSpec::of(style));
    engine.measure_text_cached_with_features(&text, super::used_glyph_font_px(engine, style, size),
        style.used_font_weight(), style.font.font_style, &style.font.font_family, style.font.font_stretch,
        style.shaping_font_features().as_deref(), crate::css::font_adjust::size_adjust_of(style))
        + super::inline_letter_tracking(&text, letter)
        + word * text.chars().filter(|&ch| crate::layout::text::is_word_separator(ch)).count() as f32
}

fn push_separator(engine: &LayoutEngine, root: &WebCore, items: &mut Vec<InlineItem>, gap: &Separator,
    font_px: f32, root_font_px: f32, path_prefix: usize)
{
    let (owner, size) = owner_font(root, &gap.path, font_px, root_font_px);
    let separator = word_space_separator(owner.style.text.word_space_transform).unwrap();
    let width = measure(engine, separator, owner, size, root_font_px);
    let mut path = vec![0; path_prefix];
    path.extend_from_slice(&gap.path);
    super::push_word_space_separator(items, gap.offset, &path, width, owner.style.text.white_space);
}
