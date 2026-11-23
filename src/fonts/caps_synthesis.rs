//! `font-variant-caps` per-face decisions and small-caps synthesis
//! (css-fonts-4 §6.7, §2.8 `font-synthesis-small-caps`).
//!
//! The variant request travels in the compiled feature list as a private
//! marker tag, because shaping only receives cosmic-text `Attrs`. For each
//! resolved face, a request the face supports natively keeps its OpenType
//! features. Otherwise the face synthesizes, or renders plain text when
//! synthesis is disabled, as Blink's `OpenTypeCapsSupport` does. Synthesized
//! small capitals are uppercase glyphs at 70% of the font size (Chrome: a
//! synthesized Arial 'b' is 0.7 of 'B'). Only characters whose uppercase
//! form is one character of the same UTF-8 length are replaced, so every
//! byte offset, and so every glyph cluster, still indexes the source text.
//!
//! `font-variant-position` synthesis (css-fonts-4 §6.5, §2.8
//! `font-synthesis-position`) shares this pass: when the face lacks a `subs`/
//! `sups` variant for any character of the run, the whole run drops the
//! feature and is shaped at the face's OS/2 subscript/superscript size, and
//! paint shifts its baseline by the OS/2 offset (`position_shift`). Chrome 155
//! does not synthesize; WPT `font-variant-position-04/05` require it.

use std::ops::Range;

use cosmic_text::{AttrsOwned, FeatureTag, FontSystem, Metrics};

use crate::layout::inline_layout::ResolvedCssFontSpan;

/// Private marker; shapers ignore tags a face does not define.
pub(crate) const CAPS_MARKER: FeatureTag = FeatureTag::new(b"Wcap");

/// Synthesized small capitals are scaled to this fraction of the font size.
const SMALL_CAPS_SCALE: f32 = 0.7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum CapsRequest {
    SmallCaps = 1,
    AllSmallCaps = 2,
    PetiteCaps = 3,
    AllPetiteCaps = 4,
    Unicase = 5,
}

impl CapsRequest {
    fn from_marker(value: u32) -> Option<Self> {
        Some(match value {
            1 => Self::SmallCaps,
            2 => Self::AllSmallCaps,
            3 => Self::PetiteCaps,
            4 => Self::AllPetiteCaps,
            5 => Self::Unicase,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Native,
    /// Petite capitals fall back to the face's small capitals.
    PetiteAsSmall,
    Synthesize { lower: bool, upper: bool },
    Plain,
}

/// The request and whether synthesis is permitted by the element's style.
fn caps_request(features: &cosmic_text::FontFeatures) -> Option<(CapsRequest, bool)> {
    features.features.iter().rev().find(|feature| feature.tag == CAPS_MARKER)
        .and_then(|feature| Some((CapsRequest::from_marker(feature.value & 7)?, feature.value & 8 == 0)))
}

/// AAT `feat` (type, selector) pairs for an OpenType caps tag, as Blink's
/// `SupportsAatFeature` maps them. Small capitals also accept the legacy
/// letter-case selector, which Hoefler Text uses; capitals-to-small-capitals
/// has no legacy form.
fn aat_selectors(tag: &[u8; 4]) -> &'static [(u16, u16)] {
    match tag {
        b"smcp" => &[(37, 1), (3, 3)],
        b"c2sc" => &[(38, 1)],
        b"pcap" => &[(37, 2)],
        b"c2pc" => &[(38, 2)],
        b"unic" => &[(3, 4)],
        // Vertical position (type 10): superiors 1, inferiors 2.
        b"sups" => &[(10, 1)],
        b"subs" => &[(10, 2)],
        _ => &[],
    }
}

fn aat_supports(feat: &[u8], tag: &[u8; 4]) -> bool {
    let read = |at: usize| feat.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let read32 = |at: usize| feat.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let count = read(4).unwrap_or(0) as usize;
    (0..count).any(|i| {
        let record = 12 + i * 12;
        let (Some(kind), Some(settings), Some(offset)) = (read(record), read(record + 2), read32(record + 4))
            else { return false; };
        (0..settings as usize).any(|j| read(offset as usize + j * 4).is_some_and(|selector|
            aat_selectors(tag).contains(&(kind, selector))))
    })
}

fn face_supports(fonts: &FontSystem, id: cosmic_text::fontdb::ID, tags: &[&[u8; 4]]) -> bool {
    fonts.db().with_face_data(id, |data, index| {
        let Some(font) = swash::FontRef::from_index(data, index as usize) else { return false; };
        // A `morx` face shapes through AAT; its capabilities are in `feat`.
        if font.table(swash::tag_from_bytes(b"morx")).is_some() {
            let feat = font.table(swash::tag_from_bytes(b"feat")).unwrap_or(&[]);
            return tags.iter().all(|tag| aat_supports(feat, tag));
        }
        tags.iter().all(|tag| {
            let tag = swash::tag_from_bytes(tag);
            font.features().any(|feature| feature.tag() == tag)
        })
    }).unwrap_or(false)
}

fn plan(fonts: &FontSystem, span: &ResolvedCssFontSpan<'_>, request: CapsRequest, synthesis: bool) -> Plan {
    let supports = |tags: &[&[u8; 4]]| span.resolved.as_ref()
        .is_some_and(|face| face_supports(fonts, face.physical_face_id, tags));
    let (native, fallback, lower, upper) = match request {
        CapsRequest::SmallCaps => (supports(&[b"smcp"]), false, true, false),
        CapsRequest::AllSmallCaps => (supports(&[b"smcp", b"c2sc"]), false, true, true),
        CapsRequest::PetiteCaps => (supports(&[b"pcap"]), supports(&[b"smcp"]), true, false),
        CapsRequest::AllPetiteCaps => (supports(&[b"pcap", b"c2pc"]), supports(&[b"smcp", b"c2sc"]), true, true),
        CapsRequest::Unicase => (supports(&[b"unic"]), false, false, true),
    };
    if native { Plan::Native }
    else if fallback { Plan::PetiteAsSmall }
    else if synthesis { Plan::Synthesize { lower, upper } }
    else { Plan::Plain }
}

fn edit_features(attrs: &mut AttrsOwned, plan: Plan) {
    const CAPS: [&[u8; 4]; 5] = [b"smcp", b"c2sc", b"pcap", b"c2pc", b"unic"];
    let features = &mut attrs.font_features.features;
    match plan {
        Plan::Native => {}
        Plan::PetiteAsSmall => for feature in features.iter_mut().filter(|feature| feature.value != 0) {
            if feature.tag.as_bytes() == b"pcap" { feature.tag = FeatureTag::new(b"smcp"); }
            if feature.tag.as_bytes() == b"c2pc" { feature.tag = FeatureTag::new(b"c2sc"); }
        },
        Plan::Synthesize { .. } | Plan::Plain => features.retain(|feature|
            feature.value == 0 || !CAPS.contains(&feature.tag.as_bytes())),
    }
}

/// The uppercase form of `ch` by Unicode's full case mapping (`ß` is `SS`,
/// `ﬁ` is `FI`), or `None` when it is `ch` itself.
fn upper_form(ch: char) -> Option<std::char::ToUppercase> {
    let upper = ch.to_uppercase();
    (upper.len() != 1 || upper.clone().next() != Some(ch)).then_some(upper)
}

/// Where shaped text differs in length from its source: each character
/// whose uppercase form is several characters or another byte length, as
/// (shaped range, source range), in order. Glyphs shaped from the shaped
/// text map back through it, so both `S` of a synthesized `ß` take the
/// `ß` cluster (css-fonts-4 §6.7 with `SpecialCasing.txt`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SourceOffsets {
    expansions: Vec<(Range<usize>, Range<usize>)>,
}

impl SourceOffsets {
    pub(crate) fn is_identity(&self) -> bool { self.expansions.is_empty() }

    /// The source byte offset of shaped offset `at`; inside an expansion,
    /// the start of its source character, or its end when `end`.
    pub(crate) fn to_source(&self, at: usize, end: bool) -> usize {
        let mut delta = 0isize;
        for (shaped, source) in &self.expansions {
            if at >= shaped.end {
                delta = source.end as isize - shaped.end as isize;
                continue;
            }
            if at <= shaped.start { break; }
            return if end { source.end } else { source.start };
        }
        (at as isize + delta) as usize
    }

    /// Rewrites glyph clusters from shaped to source byte offsets.
    pub(crate) fn map_glyphs(&self, glyphs: &mut [cosmic_text::LayoutGlyph]) {
        if self.is_identity() { return; }
        for glyph in glyphs {
            let (start, end) = (self.to_source(glyph.start, false), self.to_source(glyph.end, true));
            glyph.start = start;
            glyph.end = end.max(start);
        }
    }
}

/// css-text-3 §7.3: cursive joining continues across a shaping-run
/// boundary — a face change (font fallback, `unicode-range`) or an
/// attribute change. The shaper sees no context across runs, so each side
/// of a joining boundary gets a U+200D (shaped in its own run's face, as the
/// WPT references spell it); `offsets` maps the joiners' glyphs back onto
/// the letters they join (WPT `shaping-join-003`, `shaping-tatweel-002`).
/// `shaping` is the plan `caps_shaping` made, if any; one that changes
/// offsets is returned as it is.
pub(crate) fn cursive_span_joins(text: &str, shaping: Option<CapsShaping>, spans: &[ResolvedCssFontSpan<'_>])
    -> Option<CapsShaping> {
    if shaping.as_ref().is_some_and(|shaping| !shaping.offsets.is_identity()) { return shaping; }
    let ranges: Vec<(Range<usize>, cosmic_text::AttrsOwned)> = match &shaping {
        Some(shaping) => shaping.spans.clone(),
        None => {
            if spans.len() < 2 { return None; }
            let base = text.as_ptr() as usize;
            spans.iter().map(|span| {
                let start = span.text.as_ptr() as usize - base;
                (start..start + span.text.len(), span.attrs.clone())
            }).collect()
        }
    };
    if ranges.len() < 2 || !text.chars().any(|ch| matches!(ch as u32, 0x0600..=0x08ff | 0x1800..=0x18af | 0x1e900..=0x1e95f)) {
        return shaping;
    }
    let joins: Vec<bool> = ranges.windows(2).map(|pair| pair[0].0.end == pair[1].0.start
        && text.get(pair[0].0.clone()).zip(text.get(pair[1].0.clone())).is_some_and(|(a, b)|
            crate::layout::text::cursive_join_sides(a, "", b).1)).collect();
    if !joins.contains(&true) { return shaping; }
    let mut shaped = String::with_capacity(text.len() + 6 * joins.len());
    let mut spans_out = Vec::with_capacity(ranges.len());
    let mut expansions = Vec::new();
    let mut copied = 0;
    for (index, (range, attrs)) in ranges.into_iter().enumerate() {
        // Text between spans (none, in practice) is copied as it is.
        shaped.push_str(&text[copied..range.start]);
        let lead = index > 0 && joins[index - 1];
        let trail = joins.get(index).copied().unwrap_or(false);
        let piece = &text[range.clone()];
        let first_end = range.start + piece.chars().next().map_or(0, char::len_utf8);
        let last_start = range.end - piece.chars().next_back().map_or(0, char::len_utf8);
        let span_start = shaped.len();
        if lead {
            shaped.push('\u{200d}');
            if !(trail && first_end == range.end) {
                expansions.push((span_start..span_start + 3 + (first_end - range.start), range.start..first_end));
            }
        }
        shaped.push_str(piece);
        if trail {
            let last_shaped = shaped.len() - (range.end - last_start);
            shaped.push('\u{200d}');
            if lead && first_end == range.end {
                expansions.push((span_start..shaped.len(), range.clone()));
            } else {
                expansions.push((last_shaped..shaped.len(), last_start..range.end));
            }
        }
        spans_out.push((span_start..shaped.len(), attrs));
        copied = range.end;
    }
    shaped.push_str(&text[copied..]);
    Some(CapsShaping { text: shaped, spans: spans_out, offsets: SourceOffsets { expansions } })
}

/// Text and spans to shape in place of `spans` (slices of `text`), or `None`
/// when no span requests `font-variant-caps`. `text` may differ in length
/// from the source; `offsets` maps it back.
pub(crate) struct CapsShaping {
    pub text: String,
    pub spans: Vec<(Range<usize>, AttrsOwned)>,
    pub offsets: SourceOffsets,
}

impl CapsShaping {
    pub(crate) fn rich_text(&self) -> impl Iterator<Item = (&str, cosmic_text::Attrs<'_>)> {
        self.spans.iter().map(|(range, attrs)| (&self.text[range.clone()], attrs.as_attrs()))
    }
}

/// Whether `features` carry a `font-variant-caps` request (no font lookup).
pub(crate) fn has_caps_request(features: &cosmic_text::FontFeatures) -> bool {
    caps_request(features).is_some()
}

/// The typographic character units synthesized small caps add to `text`,
/// as `(byte offset of the source character, extra letters)`: one per extra
/// letter of an expanded uppercase form (`ß` → `SS` adds one, `ﬃ` → `FFI`
/// two), only where the run's face synthesizes lowercase small capitals.
/// Paint gives every shaped glyph its letter-spacing; layout counts source
/// characters, so both of its readers (the line items' advance and the
/// caret/fragment positions) add these units' spacing from here (WPT
/// `small-caps-letter-spacing-001/002`). Empty without a caps request or an
/// expanding character, which is checked first and costs no font lookup.
pub(crate) fn synthesized_caps_expansions(fs: &mut FontSystem, text: &str, family: &str,
    attrs: &cosmic_text::Attrs<'_>, synthesis: webcanvas::fonts::FontSynthesis) -> Vec<(usize, usize)> {
    let extra = |ch: char| if ch.is_lowercase() { upper_form(ch).map_or(0, |upper| upper.len().saturating_sub(1)) } else { 0 };
    if caps_request(&attrs.font_features).is_none() || !text.chars().any(|ch| extra(ch) > 0) { return Vec::new(); }
    let spans = crate::layout::inline_layout::resolved_css_font_spans(fs, text, family, attrs, synthesis);
    let fonts = &*fs;
    let base = text.as_ptr() as usize;
    spans.iter().filter(|span| caps_request(&span.attrs.font_features).is_some_and(|(request, permitted)|
        matches!(plan(fonts, span, request, permitted && synthesis.small_caps), Plan::Synthesize { lower: true, .. })))
        .flat_map(|span| {
            let start = (span.text.as_ptr() as usize).wrapping_sub(base);
            span.text.char_indices().map(move |(at, ch)| (start + at, extra(ch)))
        })
        .filter(|&(_, units)| units > 0).collect()
}

/// The total of [`synthesized_caps_expansions`].
pub(crate) fn synthesized_caps_extra_units(fs: &mut FontSystem, text: &str, family: &str,
    attrs: &cosmic_text::Attrs<'_>, synthesis: webcanvas::fonts::FontSynthesis) -> usize {
    synthesized_caps_expansions(fs, text, family, attrs, synthesis).iter().map(|&(_, units)| units).sum()
}

/// Private marker for a `font-variant-position` request: 1 sub, 2 super,
/// plus 4 when `font-synthesis-position: none` (text measurement shapes
/// without the element's synthesis policy, so the request carries it).
/// Explicit `font-feature-settings` never set it, so they never synthesize.
pub(crate) const POSITION_MARKER: FeatureTag = FeatureTag::new(b"Wpos");

/// Synthesized sub/superscript geometry, in ems of the run's font size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PositionSynthesis {
    /// Glyph size as a fraction of the font size.
    pub scale: f32,
    /// Baseline shift, positive downwards.
    pub shift: f32,
}

fn position_request(features: &cosmic_text::FontFeatures) -> Option<bool> {
    features.features.iter().rev().find(|feature| feature.tag == POSITION_MARKER)
        .and_then(|feature| match feature.value { 1 => Some(false), 2 => Some(true), _ => None })
}

/// Whether the request forbids synthesis (`font-synthesis-position: none`).
fn position_synthesis_denied(features: &cosmic_text::FontFeatures) -> bool {
    features.features.iter().rev().find(|feature| feature.tag == POSITION_MARKER)
        .is_some_and(|feature| feature.value & 4 != 0)
}

/// Whether the face substitutes a `subs`/`sups` glyph for every non-space
/// character of `text` (§6.5: one missing variant synthesizes the whole run).
fn face_has_position_variants(fonts: &FontSystem, id: cosmic_text::fontdb::ID, text: &str, superscript: bool) -> bool {
    let tag = if superscript { *b"sups" } else { *b"subs" };
    fonts.db().with_face_data(id, |data, index| {
        let Some(font) = swash::FontRef::from_index(data, index as usize) else { return false; };
        // A `morx` face shapes through AAT, as for caps: its `feat` table
        // says whether it has the variant (per face, not per glyph).
        if font.table(swash::tag_from_bytes(b"morx")).is_some() {
            return aat_supports(font.table(swash::tag_from_bytes(b"feat")).unwrap_or(&[]), &tag);
        }
        let mut context = swash::shape::ShapeContext::new();
        let mut shape = |features: &[([u8; 4], u16)]| {
            let mut clusters = Vec::new();
            let mut shaper = context.builder(font).features(features).build();
            shaper.add_str(text);
            shaper.shape_with(|cluster| clusters.push((cluster.source.start as usize,
                cluster.glyphs.iter().map(|glyph| glyph.id).collect::<Vec<_>>())));
            clusters
        };
        let plain = shape(&[]);
        let variant = shape(&[(tag, 1)]);
        plain.len() == variant.len() && plain.iter().zip(&variant).all(|((start, plain), (_, variant))|
            text.get(*start..).and_then(|rest| rest.chars().next()).is_none_or(char::is_whitespace)
                || plain != variant)
    }).unwrap_or(false)
}

/// The face's OS/2 sub/superscript size and offset, else Gecko's defaults.
fn position_metrics(fonts: &FontSystem, id: cosmic_text::fontdb::ID, superscript: bool) -> PositionSynthesis {
    let fallback = PositionSynthesis { scale: 2.0 / 3.0, shift: if superscript { -0.34 } else { 0.2 } };
    fonts.db().with_face_data(id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize)?;
        let head = font.table(swash::tag_from_bytes(b"head"))?;
        let os2 = font.table(swash::tag_from_bytes(b"OS/2"))?;
        let units = f32::from(u16::from_be_bytes([*head.get(18)?, *head.get(19)?]));
        let read = |at: usize| Some(f32::from(i16::from_be_bytes([*os2.get(at)?, *os2.get(at + 1)?])) / units);
        // ySubscriptYOffset is a distance below the baseline, but fonts
        // disagree on its sign (Vera: -0.22em), so its magnitude is used.
        let (size, offset) = if superscript { (read(20)?, read(24)?) } else { (read(12)?, read(16)?.abs()) };
        ((0.3..=0.9).contains(&size) && (0.0..=0.8).contains(&offset) && units > 0.0)
            .then_some(PositionSynthesis { scale: size, shift: if superscript { -offset } else { offset } })
    }).flatten().unwrap_or(fallback)
}

/// The synthesis a run needs: `None` when no span requests a position, the
/// element disables synthesis, or every span's face has every variant.
pub(crate) fn position_synthesis(fonts: &FontSystem, spans: &[ResolvedCssFontSpan<'_>],
    synthesis: webcanvas::fonts::FontSynthesis) -> Option<PositionSynthesis> {
    if !synthesis.position { return None; }
    let mut requested = None;
    for span in spans {
        if position_synthesis_denied(&span.attrs.font_features) { return None; }
        let Some(superscript) = position_request(&span.attrs.font_features) else { continue };
        let face = span.resolved.as_ref().map(|face| face.physical_face_id);
        requested.get_or_insert((superscript, face));
        if face.is_none_or(|id| !face_has_position_variants(fonts, id, span.text, superscript)) {
            let (superscript, face) = requested.unwrap();
            return Some(face.map_or(PositionSynthesis { scale: 2.0 / 3.0, shift: if superscript { -0.34 } else { 0.2 } },
                |id| position_metrics(fonts, id, superscript)));
        }
    }
    None
}

/// The paint baseline shift (px, positive downwards) for a run of `style`'s
/// text whose sub/superscript is synthesized, matching `caps_shaping`.
pub(crate) fn position_shift(fonts: &mut FontSystem, style: &crate::types::ComputedStyle, text: &str,
    font_px: f32) -> Option<f32> {
    if style.font.font_variant_position == "normal" { return None; }
    let features = style.shaping_font_features()?;
    position_request(&features)?;
    let synthesis = style.font_synthesis();
    let resolved = crate::layout::inline_layout::resolve_css_family(fonts, &style.font.font_family);
    let font_style = match style.font.font_style {
        crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
        crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
        crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
    };
    let attrs = cosmic_text::Attrs::new().family(resolved.as_family())
        .weight(cosmic_text::Weight(style.used_font_weight().value())).style(font_style)
        .stretch(crate::layout::inline_layout::stretch_from_percent(style.font.font_stretch))
        .font_features((*features).clone());
    let spans = crate::layout::inline_layout::resolved_css_font_spans(fonts, text, &style.font.font_family,
        &attrs, synthesis);
    position_synthesis(fonts, &spans, synthesis).map(|position| position.shift * font_px)
}

fn drop_position_features(attrs: &mut AttrsOwned) {
    attrs.font_features.features.retain(|feature| feature.tag != POSITION_MARKER
        && !(feature.value != 0 && matches!(feature.tag.as_bytes(), b"subs" | b"sups")));
}

/// css-fonts-4 §4.7 `size-adjust` is a per-face descriptor: `metrics` carry
/// the family-level scale (`font_size_adjust_scale`, from the family's
/// first available font), so a span whose face has another `size-adjust`,
/// or no face of the family at all (a fallback font), is resized to its own
/// (WPT `size-adjust-01`/`-03`, `size-adjust-unicode-range-system-fallback`).
/// `None` when every span already has the right size.
fn face_sized_spans<'a>(spans: &[ResolvedCssFontSpan<'a>], metrics: Metrics, family: &str,
    fonts: &FontSystem, size_adjust: Option<webcanvas::fonts::SizeAdjustMetric>) -> Option<Vec<ResolvedCssFontSpan<'a>>> {
    // css-fonts-5 §4.7 / WPT `size-adjust-02`: `font-size-adjust` overrides
    // the descriptor, each face being normalized to the requested metric.
    if let Some(metric) = size_adjust {
        return metric_sized_spans(spans, metrics, family, fonts, metric);
    }
    if !super::css_faces_have_size_adjust() { return None; }
    let family_adjust = crate::layout::inline_layout::font_size_adjust_scale(fonts, family);
    if !(family_adjust > 0.0) { return None; }
    let ratio = |span: &ResolvedCssFontSpan<'_>| span.resolved.as_ref()
        .and_then(|face| super::css_face_size_adjust(face.physical_face_id)).unwrap_or(1.0) / family_adjust;
    if spans.iter().all(|span| (ratio(span) - 1.0).abs() < 1e-6) { return None; }
    Some(spans.iter().map(|span| {
        let mut span = span.clone();
        let scale = ratio(&span);
        if (scale - 1.0).abs() >= 1e-6 {
            let base = span.attrs.metrics_opt.map_or(metrics, Metrics::from);
            span.attrs.metrics_opt = Some(Metrics::new(base.font_size * scale, base.line_height).into());
            if let Some(spacing) = span.attrs.letter_spacing_opt.as_mut() { spacing.0 /= scale; }
        }
        span
    }).collect())
}

/// css-fonts-5 §3.3: `font-size-adjust` applies to each used font, so a
/// span that falls back to another face is sized to that face's own metric.
/// The run's size was already adjusted for the first available font
/// (`font_size_adjust_factor`), so a face whose metric is `m′` against the
/// first font's `m` is scaled by `m / m′` (WPT `font-size-adjust-012`/`-013`:
/// an `A` missing from the 0.5-aspect face falls to the 0.25-aspect one and
/// is drawn twice as large; `-014` with `from-font`, which leaves the first
/// font as it is but still normalizes the fallback). `None` when every span
/// uses a face with the first font's metric.
fn metric_sized_spans<'a>(spans: &[ResolvedCssFontSpan<'a>], metrics: Metrics, family: &str,
    fonts: &FontSystem, metric: webcanvas::fonts::SizeAdjustMetric) -> Option<Vec<ResolvedCssFontSpan<'a>>> {
    let first = spans.first()?;
    let family_id = crate::layout::inline_layout::resolve_css_family(fonts, family);
    let primary = fonts.db().query(&cosmic_text::fontdb::Query {
        families: &[family_id.as_family()], weight: first.attrs.weight, style: first.attrs.style,
        stretch: first.attrs.stretch,
    })?;
    let primary_metric = face_metric(fonts, primary, first.attrs.weight, metric)?;
    let ratio = |span: &ResolvedCssFontSpan<'_>| span.resolved.as_ref()
        .filter(|face| face.physical_face_id != primary)
        .and_then(|face| face_metric(fonts, face.physical_face_id, span.attrs.weight, metric))
        .map_or(1.0, |own| primary_metric / own);
    if spans.iter().all(|span| (ratio(span) - 1.0).abs() < 1e-6) { return None; }
    Some(spans.iter().map(|span| {
        let mut span = span.clone();
        let scale = ratio(&span);
        if (scale - 1.0).abs() >= 1e-6 {
            let base = span.attrs.metrics_opt.map_or(metrics, Metrics::from);
            span.attrs.metrics_opt = Some(Metrics::new(base.font_size * scale, base.line_height).into());
            if let Some(spacing) = span.attrs.letter_spacing_opt.as_mut() { spacing.0 /= scale; }
        }
        span
    }).collect())
}

/// A face's `font-size-adjust` metric as a fraction of its em (the values
/// the relative-metric cache reads for a first available font),
/// cached per font environment (`font_cache_scope`, as the text measure
/// cache keys it) and face id. A database pointer alone is not enough: a
/// later document's database reuses the address and the ids for other faces
/// (a stale metric failed WPT `size-adjust-02` in a full css-fonts run,
/// never alone), and PostScript names do not tell WPT's AhemEx faces apart.
fn face_metric(fonts: &FontSystem, id: cosmic_text::fontdb::ID, weight: cosmic_text::Weight,
    metric: webcanvas::fonts::SizeAdjustMetric) -> Option<f32>
{
    use webcanvas::fonts::SizeAdjustMetric as M;
    type Key = (crate::layout::inline_layout::FontCacheScope, cosmic_text::fontdb::ID, M, Option<u16>);
    thread_local! {
        static METRICS: std::cell::RefCell<std::collections::HashMap<Key, Option<f32>>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let key = (crate::layout::inline_layout::font_cache_scope(fonts), id, metric,
        (metric == M::IcHeight).then_some(weight.0));
    if let Some(hit) = METRICS.with(|cache| cache.borrow().get(&key).copied()) { return hit; }
    let value = fonts.db().with_face_data(id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize)?;
        let font_metrics = font.metrics(&[]);
        let units = f32::from(font_metrics.units_per_em);
        if units <= 0.0 { return None; }
        let usable = |value: f32| (value.is_finite() && value > 0.0).then_some(value / units);
        let advance = |ch: char| {
            let glyph = font.charmap().map(ch);
            (glyph != 0).then(|| usable(font.glyph_metrics(&[]).advance_width(glyph))).flatten()
        };
        match metric {
            M::ExHeight => usable(font_metrics.x_height),
            M::CapHeight => usable(font_metrics.cap_height).or_else(|| usable(font_metrics.ascent)),
            M::ChWidth => advance('0'),
            // A face without 水 measures `ic` as 1em (css-values-4 `ic`).
            M::IcWidth => advance('\u{6c34}').or(Some(1.0)),
            M::IcHeight => crate::layout::inline_layout::canonical_vertical_advance(
                font, font.charmap().map('\u{6c34}'), weight, 1.0)
                .filter(|advance| *advance > 0.0).or(Some(1.0)),
        }
    }).flatten();
    METRICS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 256 { cache.clear(); }
        cache.insert(key, value);
    });
    value
}

/// Binds spans to their face variants (`face_variants`: language system,
/// variation axes, optical size at the span's used size in CSS pixels).
/// `None` when no span changes.
fn variant_spans<'a>(fonts: &mut FontSystem, spans: &[ResolvedCssFontSpan<'a>], metrics: Metrics,
    device_scale: f32) -> Option<Vec<ResolvedCssFontSpan<'a>>> {
    let mut out: Option<Vec<ResolvedCssFontSpan<'a>>> = None;
    for (index, span) in spans.iter().enumerate() {
        let Some(resolved) = span.resolved.as_ref() else { continue };
        let size = span.attrs.metrics_opt.map_or(metrics.font_size, |m| Metrics::from(m).font_size)
            / if device_scale > 0.0 { device_scale } else { 1.0 };
        let Some((id, name)) = super::face_variants::bind_variant(fonts, resolved.physical_face_id, &span.attrs, size)
            else { continue };
        let list = out.get_or_insert_with(|| spans.to_vec());
        list[index].attrs.family_owned = cosmic_text::FamilyOwned::Name(name.into());
        if let Some(resolved) = list[index].resolved.as_mut() { resolved.shaping_face_id = id; }
    }
    out
}

/// `device_scale` is the shaping size per CSS pixel (1 in layout; the
/// display scale at paint), for the optical size of face variants.
pub(crate) fn caps_shaping(
    fonts: &mut FontSystem,
    text: &str,
    spans: &[ResolvedCssFontSpan<'_>],
    metrics: Metrics,
    synthesis: webcanvas::fonts::FontSynthesis,
    family: &str,
    device_scale: f32,
) -> Option<CapsShaping> {
    let sized = face_sized_spans(spans, metrics, family, fonts, synthesis.size_adjust);
    let spans = sized.as_deref().unwrap_or(spans);
    let bound = variant_spans(fonts, spans, metrics, device_scale);
    let changed = sized.is_some() || bound.is_some();
    let spans = bound.as_deref().unwrap_or(spans);
    let fonts = &*fonts;
    let position = spans.iter().any(|span| position_request(&span.attrs.font_features).is_some())
        .then(|| position_synthesis(fonts, spans, synthesis)).flatten();
    if position.is_none() && !spans.iter().any(|span| caps_request(&span.attrs.font_features).is_some()) {
        if !changed { return None; }
        let base = text.as_ptr() as usize;
        return Some(CapsShaping { text: text.to_owned(), spans: spans.iter().map(|span| {
            let start = span.text.as_ptr() as usize - base;
            (start..start + span.text.len(), span.attrs.clone())
        }).collect(), offsets: SourceOffsets::default() });
    }
    let mut shaping = caps_spans(fonts, text, spans, metrics, synthesis);
    if let Some(position) = position {
        for (_, attrs) in &mut shaping.spans {
            if position_request(&attrs.font_features).is_none() { continue; }
            drop_position_features(attrs);
            let font_size = attrs.metrics_opt.map_or(metrics.font_size, |m| Metrics::from(m).font_size);
            let line_height = attrs.metrics_opt.map_or(metrics.line_height, |m| Metrics::from(m).line_height);
            attrs.metrics_opt = Some(Metrics::new(font_size * position.scale, line_height).into());
            if let Some(spacing) = attrs.letter_spacing_opt.as_mut() { spacing.0 /= position.scale; }
        }
    }
    Some(shaping)
}

fn caps_spans(
    fonts: &FontSystem,
    text: &str,
    spans: &[ResolvedCssFontSpan<'_>],
    metrics: Metrics,
    synthesis: webcanvas::fonts::FontSynthesis,
) -> CapsShaping {
    let base = text.as_ptr() as usize;
    let mut shaped = String::with_capacity(text.len() + 4);
    let mut expansions = Vec::new();
    let mut out = Vec::with_capacity(spans.len());
    let mut copied = 0;
    for span in spans {
        let start = span.text.as_ptr() as usize - base;
        if start > copied { shaped.push_str(&text[copied..start]); }
        copied = start + span.text.len();
        let shaped_start = shaped.len();
        let Some((request, permitted)) = caps_request(&span.attrs.font_features) else {
            shaped.push_str(span.text);
            out.push((shaped_start..shaped.len(), span.attrs.clone()));
            continue;
        };
        let plan = plan(fonts, span, request, permitted && synthesis.small_caps);
        let mut attrs = span.attrs.clone();
        edit_features(&mut attrs, plan);
        let Plan::Synthesize { lower, upper } = plan else {
            shaped.push_str(span.text);
            out.push((shaped_start..shaped.len(), attrs));
            continue;
        };
        let font_size = attrs.metrics_opt.map_or(metrics.font_size, |m| Metrics::from(m).font_size);
        let line_height = attrs.metrics_opt.map_or(metrics.line_height, |m| Metrics::from(m).line_height);
        let mut small = attrs.clone();
        small.metrics_opt = Some(Metrics::new(font_size * SMALL_CAPS_SCALE, line_height).into());
        // Letter spacing is in ems of each span's own size; keep it absolute.
        if let Some(spacing) = small.letter_spacing_opt.as_mut() { spacing.0 /= SMALL_CAPS_SCALE; }
        // Shaped offsets: a replacement may be longer or shorter than its
        // source character (`ß` → `SS`, `ﬁ` → `FI`).
        let mut run: Option<(usize, bool)> = None;
        for (offset, ch) in span.text.char_indices() {
            let at = shaped.len();
            let replacement = if lower && ch.is_lowercase() { upper_form(ch) } else { None };
            let scaled = replacement.is_some() || (upper && ch.is_uppercase());
            match run {
                Some((run_start, run_scaled)) if run_scaled != scaled => {
                    out.push((run_start..at, if run_scaled { small.clone() } else { attrs.clone() }));
                    run = Some((at, scaled));
                }
                None => run = Some((at, scaled)),
                _ => {}
            }
            match replacement {
                Some(upper_chars) => {
                    let several = upper_chars.len() > 1;
                    shaped.extend(upper_chars);
                    if several || shaped.len() - at != ch.len_utf8() {
                        let source = start + offset;
                        expansions.push((at..shaped.len(), source..source + ch.len_utf8()));
                    }
                }
                None => shaped.push(ch),
            }
        }
        if let Some((run_start, run_scaled)) = run {
            out.push((run_start..shaped.len(), if run_scaled { small } else { attrs }));
        }
    }
    if copied < text.len() { shaped.push_str(&text[copied..]); }
    CapsShaping { text: shaped, spans: out, offsets: SourceOffsets { expansions } }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unicode full uppercase forms and the extra typographic units they add
    /// where the face synthesizes small capitals (Lato has no `smcp`):
    /// `ß` one, `ﬁ` one, `ﬃ` two; none without a caps request.
    #[test]
    fn expanded_capitals_count_their_extra_letters() {
        assert_eq!(upper_form('ß').map(|upper| upper.collect::<String>()).as_deref(), Some("SS"));
        assert_eq!(upper_form('\u{fb03}').map(|upper| upper.len()), Some(3));
        assert!(upper_form('S').is_none());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Lato-Medium.ttf");
        let data = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let mut database = cosmic_text::fontdb::Database::new();
        database.load_font_data(data);
        let family = database.faces().next().unwrap().families[0].0.clone();
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
        let mut features = cosmic_text::FontFeatures::new();
        features.set(CAPS_MARKER, CapsRequest::SmallCaps as u32);
        let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family)).font_features(features);
        let synthesis = webcanvas::fonts::FontSynthesis::default();
        let count = |fonts: &mut FontSystem, text: &str| synthesized_caps_extra_units(fonts, text, &family, &attrs, synthesis);
        for (text, expected) in [("Stra\u{df}e", 1), ("\u{fb01}les", 1), ("O\u{fb03}ce", 2), ("Office", 0)] {
            assert_eq!(count(&mut fonts, text), expected, "{text}");
        }
        assert_eq!(synthesized_caps_expansions(&mut fonts, "O\u{fb03}ce \u{fb01}", &family, &attrs, synthesis),
            vec![(1, 2), (7, 1)], "per source character, at its byte offset");
        let plain = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family));
        assert_eq!(synthesized_caps_extra_units(&mut fonts, "Stra\u{df}e", &family, &plain, synthesis), 0);
    }
}
