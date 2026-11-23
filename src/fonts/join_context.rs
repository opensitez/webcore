//! Cursive joining across a font-run cut, shaped with context (css-text-3
//! §7.3: a font change does not break cursive joining; Chrome shapes each
//! font run with HarfBuzz pre/post context).
//!
//! `cursive_span_joins` puts a U+200D on both sides of a joining span
//! boundary. The span before the boundary keeps its trailing joiner and
//! joins. The span after it does not: cosmic-text cuts font runs at
//! extended-grapheme starts, and a ZWJ always extends the grapheme before it
//! (UAX #29 GB9), so the leading joiner is shaped in the previous face's run
//! and the following run starts with no left context (isolated/initial
//! forms; WPT `shaping-tatweel-002`). cosmic keeps its shaped lines private,
//! so the span after the cut is shaped again here with harfrust (cosmic's own
//! shaper, `Font::shaper()`) with the text around it as context, and its
//! glyphs are spliced into the laid-out glyph list. Layout
//! (`cached_inline_shape_with_synthesis`) and paint (`shape_control_text`)
//! both call this, so widths and drawing agree. Runs only on a shape-cache
//! miss of cursive text with a joining font-run cut.

use std::ops::Range;

use cosmic_text::{harfrust, AttrsOwned, FontSystem, LayoutGlyph};

const ZWJ: char = '\u{200d}';

/// Reshapes, with context, each span of `spans` (ranges of `text`, as
/// shaped) that starts with a joiner right after a span cosmic shapes in
/// another font run, and splices the result into `glyphs` (one laid-out
/// line of `text`; visual order either way) and its `width`. Returns whether
/// anything changed. A span whose glyphs are not one contiguous block of one
/// face (font fallback inside it) is left as cosmic shaped it.
pub(crate) fn reshape_join_context(fs: &mut FontSystem, text: &str, spans: &[(Range<usize>, AttrsOwned)],
    glyphs: &mut Vec<LayoutGlyph>, width: &mut f32) -> bool {
    let mut changed = false;
    for pair in spans.windows(2) {
        let ((before, before_attrs), (range, attrs)) = (&pair[0], &pair[1]);
        if before.end != range.start || !text.get(range.clone()).is_some_and(|piece| piece.starts_with(ZWJ))
            || before_attrs.as_attrs().compatible(&attrs.as_attrs()) {
            continue;
        }
        let body = range.start + ZWJ.len_utf8()..range.end;
        if !body.is_empty() {
            changed |= reshape_span(fs, text, body, attrs, glyphs, width);
        }
    }
    changed
}

/// The harfrust script of the first character of `text` with a specific one.
fn specific_script(text: &str) -> Option<harfrust::Script> {
    use unicode_script::{Script, UnicodeScript};
    text.chars().map(|ch| ch.script())
        .find(|script| !matches!(script, Script::Common | Script::Inherited | Script::Unknown))
        .and_then(|script| {
            let name = script.short_name().as_bytes();
            let tag: [u8; 4] = name.try_into().ok()?;
            harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&tag))
        })
}

fn reshape_span(fs: &mut FontSystem, text: &str, body: Range<usize>, attrs: &AttrsOwned,
    glyphs: &mut Vec<LayoutGlyph>, width: &mut f32) -> bool {
    let inside = |glyph: &LayoutGlyph| body.contains(&glyph.start);
    let Some(first) = glyphs.iter().position(inside) else { return false; };
    let count = glyphs[first..].iter().take_while(|glyph| inside(glyph)).count();
    if glyphs[first + count..].iter().any(inside) { return false; }
    let template = glyphs[first].clone();
    let block = &glyphs[first..first + count];
    if block.iter().any(|glyph| glyph.font_id != template.font_id || glyph.level != template.level
        || glyph.font_size != template.font_size) {
        return false;
    }
    // U+0640 alone is Script=Common: the script comes from the span, else
    // from its context, never guessed on the slice (that loses the Arabic
    // shaper).
    let Some(script) = specific_script(&text[body.clone()])
        .or_else(|| specific_script(&text[..body.start]))
        .or_else(|| specific_script(&text[body.end..])) else { return false; };
    let Some(font) = fs.get_font(template.font_id, template.font_weight) else { return false; };
    let rtl = template.level.is_rtl();
    let mut buffer = harfrust::UnicodeBuffer::new();
    buffer.push_str(&text[body.clone()].replace('\t', " "));
    buffer.set_pre_context(&text[..body.start]);
    buffer.set_post_context(&text[body.end..]);
    buffer.set_direction(if rtl { harfrust::Direction::RightToLeft } else { harfrust::Direction::LeftToRight });
    buffer.set_script(script);
    // As cosmic-text's `shape_fallback` passes them.
    let features: Vec<harfrust::Feature> = attrs.font_features.features.iter().map(|feature|
        harfrust::Feature::new(harfrust::Tag::new(feature.tag.as_bytes()), feature.value, 0..usize::MAX))
        .collect();
    let shaped = font.shaper().shape(buffer, &features);
    let upem = font.metrics().units_per_em as f32;
    if !(upem > 0.0) { return false; }
    let spacing = attrs.letter_spacing_opt.map_or(0.0, |spacing| spacing.0);
    let size = template.font_size;
    let mut starts: Vec<usize> = shaped.glyph_infos().iter().map(|info| body.start + info.cluster as usize).collect();
    starts.sort_unstable();
    starts.dedup();
    let cluster_end = |start: usize| starts.iter().copied().find(|&at| at > start).unwrap_or(body.end);
    let old_left = block.iter().map(|glyph| glyph.x).fold(f32::INFINITY, f32::min);
    let old_width: f32 = block.iter().map(|glyph| glyph.w).sum();
    // Glyph lists run left to right, or right to left on rtl lines
    // (cosmic moves the pen leftwards there); keep the list's order.
    let descending = if count > 1 { block[0].x > block[count - 1].x }
        else if first > 0 { glyphs[first - 1].x > template.x }
        else { glyphs.get(first + 1).is_some_and(|next| next.x < template.x) };
    let mut fresh: Vec<LayoutGlyph> = Vec::with_capacity(shaped.glyph_infos().len());
    let mut x = old_left;
    for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        let start = body.start + info.cluster as usize;
        let like = block.iter().find(|glyph| glyph.start == start).unwrap_or(&template);
        let w = (pos.x_advance as f32 / upem + spacing) * size;
        fresh.push(LayoutGlyph {
            start, end: cluster_end(start), font_size: size, font_weight: template.font_weight,
            line_height_opt: like.line_height_opt, font_id: template.font_id,
            glyph_id: u16::try_from(info.glyph_id).unwrap_or(0), x, y: like.y, w, level: template.level,
            x_offset: pos.x_offset as f32 / upem, y_offset: pos.y_offset as f32 / upem,
            color_opt: like.color_opt, metadata: like.metadata, cache_key_flags: like.cache_key_flags,
        });
        x += w;
    }
    let new_width = x - old_left;
    let delta = new_width - old_width;
    let old_right = old_left + old_width;
    if descending { fresh.reverse(); }
    for (index, glyph) in glyphs.iter_mut().enumerate() {
        if (index < first || index >= first + count) && glyph.x >= old_right - 0.001 {
            glyph.x += delta;
        }
    }
    glyphs.splice(first..first + count, fresh);
    *width += delta;
    true
}
