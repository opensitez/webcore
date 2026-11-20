//! Unprefixed CSS Fill and Stroke values, separate from WebKit text paint.
//!
//! Based on wcdoc/csswg-drafts/fill-stroke-3/Overview.bs. Declaration parsing
//! does not mutate styles, resolve resources, or select compatibility paint.
//! CSS-wide keywords and variables belong to the shared cascade machinery.

use crate::types::{BackgroundRepeat, BackgroundSize, Color, CssLength, CssValue};
use std::sync::Arc;
use super::properties::PropertyId;
use crate::types::ComputedStyle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target { Fill, Stroke }

impl Target {
    #[cfg(test)]
    pub(crate) fn initial_color(self) -> PaintColor {
        match self {
            Self::Fill => PaintColor::CurrentColor,
            Self::Stroke => PaintColor::Color(Color::TRANSPARENT),
        }
    }

    pub(crate) fn shorthand_origin(self) -> Origin {
        match self { Self::Fill => Origin::FillBox, Self::Stroke => Origin::StrokeBox }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PaintColor {
    CurrentColor,
    Color(Color),
    /// An SVG paint shorthand's explicit `none`. Its color longhand
    /// still resolves to transparent for ordinary CSS color consumers.
    None,
}

impl PaintColor {
    pub(crate) fn resolve(self, current: Color) -> Color {
        match self {
            Self::CurrentColor => current,
            Self::Color(color) => color,
            Self::None => Color::TRANSPARENT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PaintSource {
    None,
    /// Ambiguous image/paint-server URL; resource resolution must keep its base.
    Url(String),
    /// Validated by the existing image grammar, not an allocated raster.
    Image(Arc<str>),
    LastChild,
    Child(u32),
}

macro_rules! keywords {
    ($name:ident { $($variant:ident => $keyword:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum $name { $($variant),+ }
        impl $name {
            pub(crate) fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $keyword),+ }
            }
            pub(crate) fn parse(value: &str) -> Option<Self> {
                $(if super::syntax::keyword_eq(value, $keyword) {
                    return Some(Self::$variant);
                })+
                None
            }
        }
    };
}

keywords!(Origin {
    MatchParent => "match-parent", FillBox => "fill-box", StrokeBox => "stroke-box",
    ContentBox => "content-box", PaddingBox => "padding-box", BorderBox => "border-box",
});
keywords!(FillRule { Nonzero => "nonzero", Evenodd => "evenodd" });
keywords!(PaintBreak { BoundingBox => "bounding-box", Slice => "slice", Clone => "clone" });
keywords!(StrokeAlign { Center => "center", Inset => "inset", Outset => "outset" });
keywords!(LineCap { Butt => "butt", Round => "round", Square => "square" });
keywords!(JoinShape { Crop => "crop", Arcs => "arcs", Miter => "miter" });
keywords!(JoinFallback { Bevel => "bevel", Round => "round", Fallback => "fallback" });
keywords!(DashAdjustment { Stretch => "stretch", Compress => "compress" });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LineJoin {
    pub shape: Option<JoinShape>,
    pub fallback: Option<JoinFallback>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DashJustify {
    None,
    /// Omitted components stay omitted: the draft leaves the target default open.
    Adjust { adjustment: Option<DashAdjustment>, dashes: bool, gaps: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintSize {
    pub mode: BackgroundSize,
    pub width: CssLength,
    pub height: CssLength,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintLayer {
    pub source: PaintSource,
    pub color: PaintColor,
    pub position: (CssLength, CssLength),
    pub size: PaintSize,
    pub repeat: BackgroundRepeat,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintShorthand {
    /// First entry is topmost. Fill color is only meaningful on the last entry.
    pub layers: Arc<[PaintLayer]>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PaintOpacity {
    Number(f32),
    Calculation(Arc<crate::types::CalcNode>, bool),
}

impl PaintOpacity {
    fn parse(value: &str) -> Option<Self> {
        match super::calc::parse_paint_opacity_value(value)? {
            CssValue::Number(value) => Some(Self::Number(super::calc::calculated_opacity(value as f64, false))),
            CssValue::OpacityCalculation(node, percentage) => Some(Self::Calculation(node, percentage)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Declaration {
    Colors(Target, Arc<[PaintColor]>),
    Images(Target, Arc<[PaintSource]>),
    Origin(Target, Origin),
    Positions(Target, Arc<[(CssLength, CssLength)]>),
    Sizes(Target, Arc<[PaintSize]>),
    Repeats(Target, Arc<[BackgroundRepeat]>),
    Opacity(Target, PaintOpacity),
    Shorthand(Target, PaintShorthand),
    FillRule(FillRule),
    Break(Target, PaintBreak),
    StrokeWidths(Arc<[CssLength]>),
    StrokeAlign(StrokeAlign),
    LineCap(LineCap),
    LineJoin(LineJoin),
    MiterLimit(f32),
    DashArray(Arc<[CssLength]>),
    DashOffset(CssLength),
    DashCorner(Option<CssLength>),
    DashJustify(DashJustify),
}

pub(crate) fn property_def(id: PropertyId) -> Option<&'static super::property_defs::PropertyDef> {
    use PropertyId::*;
    use super::property_defs::PropertyDef;
    Some(match id {
        Fill => &PropertyDef { id: PropertyId::Fill, name: "fill", inherited: true,
            apply: |style, value| { apply(style, PropertyId::Fill, value); },
            copy: |dst, src| copy(dst, src, PropertyId::Fill), longhands: &[FillColor, FillImage, FillOrigin, FillPosition, FillSize, FillRepeat] },
        Stroke => &PropertyDef { id: PropertyId::Stroke, name: "stroke", inherited: true,
            apply: |style, value| { apply(style, PropertyId::Stroke, value); },
            copy: |dst, src| copy(dst, src, PropertyId::Stroke), longhands: &[StrokeColor, StrokeImage, StrokeOrigin, StrokePosition, StrokeSize, StrokeRepeat] },
        StrokeWidth => &PropertyDef { id: PropertyId::StrokeWidth, name: "stroke-width", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeWidth, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeWidth), longhands: &[] },
        StrokeDasharray => &PropertyDef { id: PropertyId::StrokeDasharray, name: "stroke-dasharray", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeDasharray, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeDasharray), longhands: &[] },
        StrokeDashoffset => &PropertyDef { id: PropertyId::StrokeDashoffset, name: "stroke-dashoffset", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeDashoffset, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeDashoffset), longhands: &[] },
        FillColor => &PropertyDef { id: PropertyId::FillColor, name: "fill-color", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillColor, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillColor), longhands: &[] },
        FillImage => &PropertyDef { id: PropertyId::FillImage, name: "fill-image", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillImage, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillImage), longhands: &[] },
        FillOrigin => &PropertyDef { id: PropertyId::FillOrigin, name: "fill-origin", inherited: false,
            apply: |style, value| { apply(style, PropertyId::FillOrigin, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillOrigin), longhands: &[] },
        FillPosition => &PropertyDef { id: PropertyId::FillPosition, name: "fill-position", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillPosition, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillPosition), longhands: &[] },
        FillSize => &PropertyDef { id: PropertyId::FillSize, name: "fill-size", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillSize, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillSize), longhands: &[] },
        FillRepeat => &PropertyDef { id: PropertyId::FillRepeat, name: "fill-repeat", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillRepeat, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillRepeat), longhands: &[] },
        FillOpacity => &PropertyDef { id: PropertyId::FillOpacity, name: "fill-opacity", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillOpacity, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillOpacity), longhands: &[] },
        FillRule => &PropertyDef { id: PropertyId::FillRule, name: "fill-rule", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillRule, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillRule), longhands: &[] },
        FillBreak => &PropertyDef { id: PropertyId::FillBreak, name: "fill-break", inherited: true,
            apply: |style, value| { apply(style, PropertyId::FillBreak, value); },
            copy: |dst, src| copy(dst, src, PropertyId::FillBreak), longhands: &[] },
        StrokeColor => &PropertyDef { id: PropertyId::StrokeColor, name: "stroke-color", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeColor, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeColor), longhands: &[] },
        StrokeImage => &PropertyDef { id: PropertyId::StrokeImage, name: "stroke-image", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeImage, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeImage), longhands: &[] },
        StrokeOrigin => &PropertyDef { id: PropertyId::StrokeOrigin, name: "stroke-origin", inherited: false,
            apply: |style, value| { apply(style, PropertyId::StrokeOrigin, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeOrigin), longhands: &[] },
        StrokePosition => &PropertyDef { id: PropertyId::StrokePosition, name: "stroke-position", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokePosition, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokePosition), longhands: &[] },
        StrokeSize => &PropertyDef { id: PropertyId::StrokeSize, name: "stroke-size", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeSize, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeSize), longhands: &[] },
        StrokeRepeat => &PropertyDef { id: PropertyId::StrokeRepeat, name: "stroke-repeat", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeRepeat, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeRepeat), longhands: &[] },
        StrokeOpacity => &PropertyDef { id: PropertyId::StrokeOpacity, name: "stroke-opacity", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeOpacity, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeOpacity), longhands: &[] },
        StrokeAlign => &PropertyDef { id: PropertyId::StrokeAlign, name: "stroke-align", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeAlign, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeAlign), longhands: &[] },
        StrokeLinecap => &PropertyDef { id: PropertyId::StrokeLinecap, name: "stroke-linecap", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeLinecap, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeLinecap), longhands: &[] },
        StrokeLinejoin => &PropertyDef { id: PropertyId::StrokeLinejoin, name: "stroke-linejoin", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeLinejoin, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeLinejoin), longhands: &[] },
        StrokeMiterlimit => &PropertyDef { id: PropertyId::StrokeMiterlimit, name: "stroke-miterlimit", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeMiterlimit, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeMiterlimit), longhands: &[] },
        StrokeBreak => &PropertyDef { id: PropertyId::StrokeBreak, name: "stroke-break", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeBreak, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeBreak), longhands: &[] },
        StrokeDashCorner => &PropertyDef { id: PropertyId::StrokeDashCorner, name: "stroke-dash-corner", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeDashCorner, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeDashCorner), longhands: &[] },
        StrokeDashJustify => &PropertyDef { id: PropertyId::StrokeDashJustify, name: "stroke-dash-justify", inherited: true,
            apply: |style, value| { apply(style, PropertyId::StrokeDashJustify, value); },
            copy: |dst, src| copy(dst, src, PropertyId::StrokeDashJustify), longhands: &[] },
        _ => return None,
    })
}

pub(crate) fn is_property(id: PropertyId) -> bool { property_def(id).is_some() }

const FILL_COLOR_SOURCE: u8 = 1 << 0;
const FILL_IMAGE_SOURCE: u8 = 1 << 1;
const STROKE_COLOR_SOURCE: u8 = 1 << 2;
const STROKE_IMAGE_SOURCE: u8 = 1 << 3;
const FILL_CHANNEL_SOURCES: u8 = FILL_COLOR_SOURCE | FILL_IMAGE_SOURCE;
const STROKE_CHANNEL_SOURCES: u8 = STROKE_COLOR_SOURCE | STROKE_IMAGE_SOURCE;
const ALL_PAINT_SOURCES: u8 = FILL_CHANNEL_SOURCES | STROKE_CHANNEL_SOURCES;

pub(crate) fn channel_selected(style: &ComputedStyle, target: Target) -> bool {
    let mask = match target {
        Target::Fill => FILL_CHANNEL_SOURCES,
        Target::Stroke => STROKE_CHANNEL_SOURCES,
    };
    style.rare().fill_stroke_provenance & mask != 0
}

/// Effective source provenance, including inherited explicit initial values.
pub(crate) fn source_selected(style: &ComputedStyle, id: PropertyId) -> bool {
    style.rare().fill_stroke_provenance & provenance_mask(id) != 0
}

fn provenance_mask(id: PropertyId) -> u8 {
    match id {
        PropertyId::FillColor => FILL_COLOR_SOURCE,
        PropertyId::FillImage => FILL_IMAGE_SOURCE,
        PropertyId::StrokeColor => STROKE_COLOR_SOURCE,
        PropertyId::StrokeImage => STROKE_IMAGE_SOURCE,
        PropertyId::Fill => FILL_CHANNEL_SOURCES,
        PropertyId::Stroke => STROKE_CHANNEL_SOURCES,
        PropertyId::All => ALL_PAINT_SOURCES,
        _ => 0,
    }
}

fn replace_provenance(style: &mut ComputedStyle, mask: u8, bits: u8) {
    let old = style.rare().fill_stroke_provenance;
    let next = (old & !mask) | (bits & mask);
    if next != old { style.rare_mut().fill_stroke_provenance = next; }
}

/// Explicit default/transparent source declarations still select their channel.
pub(crate) fn mark_explicit(style: &mut ComputedStyle, id: PropertyId) {
    let mask = provenance_mask(id);
    replace_provenance(style, mask, mask);
}

pub(crate) fn clear_provenance(style: &mut ComputedStyle, id: PropertyId) {
    replace_provenance(style, provenance_mask(id), 0);
}

/// Sparse COW longhands; no storage for untouched elements or shorthands.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct ComputedPaint {
    entries: Vec<(PropertyId, Declaration)>,
    owners: Vec<(PropertyId, Arc<OwnerPaint>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintOwner {
    font: crate::layout::inline_layout::FontRelativeSelection,
    font_px: f32,
    root_font_px: f32,
    viewport: [f32; 2],
    query: [Option<f32>; 4],
    fallback_vertical: bool,
    axes: crate::types::ViewportAxes,
}

impl PaintOwner {
    pub(crate) fn capture(style: &ComputedStyle, font_px: f32, root_font_px: f32,
        viewport: [f32; 2], query: crate::types::QueryContainerSizes) -> Self {
        Self { font: crate::layout::inline_layout::FontRelativeSelection::capture(style),
            font_px, root_font_px, viewport,
            query: [query.width, query.height, query.inline, query.block],
            fallback_vertical: query.fallback_vertical,
            axes: crate::types::ViewportAxes::from(style.text.writing_mode) }
    }

    pub(crate) fn viewport(&self) -> [f32; 2] { self.viewport }

    pub(crate) fn retained_heap_bytes(&self, seen: &mut std::collections::HashSet<usize>) -> usize {
        self.font.retained_heap_bytes(seen)
    }

    pub(crate) fn computed_length(&self, source: &CssLength, fonts: Option<&mut cosmic_text::FontSystem>,
        root: crate::types::FontRelativeRatios, viewport: [f32; 2], allow_fallback: bool) -> Option<CssLength> {
        let metrics = match fonts {
            Some(fonts) if source.has_font_relative() => self.font.metrics(fonts, root),
            _ => crate::types::FontRelativeMetrics { root, ..Default::default() },
        };
        if !allow_fallback && check_metric(source, &metrics).is_err() { return None; }
        let query = crate::types::QueryContainerSizes {
            width: self.query[0], height: self.query[1], inline: self.query[2], block: self.query[3],
            fallback_vertical: self.fallback_vertical,
        };
        let mut computed = source.clone();
        super::calc::compute_owner_length_percentage(&mut computed, &|length|
            length.resolve_font_query_vp_in(self.font_px, 0.0, self.root_font_px,
                viewport[0], viewport[1], query, &metrics, self.axes));
        Some(computed)
    }
}

#[derive(Debug)]
struct OwnerPaint {
    source: Declaration,
    owner: Arc<PaintOwner>,
    resolved: std::sync::Mutex<Option<(crate::layout::inline_layout::FontCacheScope,
        [Option<u32>; 4], Declaration)>>,
}

impl PartialEq for OwnerPaint {
    fn eq(&self, other: &Self) -> bool { self.source == other.source && self.owner == other.owner }
}

fn initial_declaration(id: PropertyId) -> Option<Declaration> {
    use PropertyId::*;
    let source = match id {
        FillColor => "currentcolor",
        StrokeColor => "transparent",
        FillImage | StrokeImage | StrokeDasharray | StrokeDashCorner | StrokeDashJustify => "none",
        FillOrigin | StrokeOrigin => "match-parent",
        FillPosition | StrokePosition => "0% 0%",
        FillSize | StrokeSize => "auto",
        FillRepeat | StrokeRepeat => "repeat",
        FillOpacity | StrokeOpacity => "1",
        FillRule => "nonzero",
        FillBreak | StrokeBreak => "bounding-box",
        StrokeWidth => "1px",
        StrokeAlign => "center",
        StrokeLinecap => "butt",
        StrokeLinejoin => "miter",
        StrokeMiterlimit => "4",
        StrokeDashoffset => "0",
        _ => return None,
    };
    parse(property_def(id)?.name, source)
}

pub(crate) fn initial(id: PropertyId) -> Option<&'static Declaration> {
    static INITIALS: std::sync::LazyLock<Vec<Option<Declaration>>> = std::sync::LazyLock::new(|| {
        super::properties::PROPERTY_IDS.iter().copied().map(initial_declaration).collect()
    });
    INITIALS.get(id as usize)?.as_ref()
}

pub(crate) fn value(style: &ComputedStyle, id: PropertyId) -> Option<std::borrow::Cow<'_, Declaration>> {
    if let Some((_, value)) = style.rare().fill_stroke.as_ref()
        .and_then(|paint| paint.entries.iter().find(|(key, _)| *key == id))
    {
        Some(std::borrow::Cow::Borrowed(value))
    } else { initial(id).map(std::borrow::Cow::Borrowed) }
}

fn store(style: &mut ComputedStyle, id: PropertyId, value: Declaration) {
    let initial = initial(id);
    let exists = style.rare().fill_stroke.as_ref()
        .is_some_and(|paint| paint.entries.iter().any(|(key, _)| *key == id)
            || paint.owners.iter().any(|(key, _)| *key == id));
    if initial == Some(&value) && !exists { return; }
    let paint = style.rare_mut().fill_stroke.get_or_insert_with(Default::default);
    let paint = Arc::make_mut(paint);
    paint.owners.retain(|(key, _)| *key != id);
    let entries = &mut paint.entries;
    if let Some(index) = entries.iter().position(|(key, _)| *key == id) { entries.remove(index); }
    if initial != Some(&value) {
        entries.push((id, value));
        entries.sort_by_key(|(key, _)| *key as usize);
    }
    if entries.is_empty() && paint.owners.is_empty() { style.rare_mut().fill_stroke = None; }
}

/// Existing SVG syntax remains accepted independently of the CSS text grammar.
pub(crate) fn legacy_value_valid(id: PropertyId, source: &str) -> bool {
    use PropertyId::*;
    match id {
        Fill | Stroke => {
            let tokens = super::syntax::split_component_tokens(source);
            match tokens.as_slice() {
                [one] => parse_color(one).is_some() || matches!(parse_source(one),
                    Some(PaintSource::None | PaintSource::Url(_)))
                    // SVG 2 §13.4; `svg/paint.rs` resolves them.
                    || super::syntax::keyword_eq(one, "context-fill")
                    || super::syntax::keyword_eq(one, "context-stroke"),
                // SVG 2 §13.2 `<paint>`: `<url> [none | <color>]?`; a `none`
                // fallback paints nothing when the reference is invalid
                // (WPT svg/pservers `fill-fallback-none-2`/`-3`).
                [image, fallback] => matches!(parse_source(image), Some(PaintSource::Url(_)))
                    && (parse_color(fallback).is_some() || super::syntax::keyword_eq(fallback, "none")),
                _ => false,
            }
        }
        StrokeWidth => super::svg_stroke::parse_distance(source, true).is_some(),
        StrokeDasharray => super::svg_stroke::parse_dasharray(source).is_some(),
        StrokeDashoffset => super::svg_stroke::parse_distance(source, false).is_some(),
        _ => false,
    }
}

pub(crate) fn declaration_valid(id: PropertyId, source: &str) -> bool {
    property_def(id).is_some_and(|def| parse(def.name, source).is_some())
        || legacy_value_valid(id, source)
}

pub(crate) fn copy_legacy(dst: &mut ComputedStyle, src: &ComputedStyle, id: PropertyId) {
    use PropertyId::*;
    match id {
        Fill => super::property_defs::copy_svg_fill(dst, src),
        Stroke => super::property_defs::copy_svg_stroke(dst, src),
        StrokeWidth => super::property_defs::copy_svg_stroke_width(dst, src),
        StrokeDasharray => super::property_defs::copy_svg_dasharray(dst, src),
        StrokeDashoffset => super::property_defs::copy_svg_dashoffset(dst, src),
        _ => {}
    }
}

fn copy(dst: &mut ComputedStyle, src: &ComputedStyle, id: PropertyId) {
    copy_legacy(dst, src, id);
    replace_provenance(dst, provenance_mask(id), src.rare().fill_stroke_provenance);
    // Implicit inheritance visits longhands separately; origins are not inherited.
    let entry = |style: &ComputedStyle| style.rare().fill_stroke.as_ref()
        .is_some_and(|paint| paint.entries.iter().any(|(key, _)| *key == id)
            || paint.owners.iter().any(|(key, _)| *key == id));
    if !entry(src) && !entry(dst) { return; }
    if let Some(value) = value(src, id) { store(dst, id, value.into_owned()); }
    if let Some(owner) = src.rare().fill_stroke.as_ref()
        .and_then(|paint| paint.owners.iter().find(|(key, _)| *key == id))
    {
        let paint = dst.rare_mut().fill_stroke.get_or_insert_with(Default::default);
        Arc::make_mut(paint).owners.push((id, owner.1.clone()));
    }
}

#[derive(Clone, Debug)]
pub struct PreparedPaint {
    id: PropertyId,
    assignments: Arc<[(PropertyId, Declaration)]>,
    legacy_source: Option<Arc<str>>,
    viewport_axes: u8,
}

impl PreparedPaint {
    pub(crate) fn viewport_axes(&self) -> u8 { self.viewport_axes }

    pub(crate) fn has_container_units(&self) -> bool {
        self.assignments.iter().any(|(_, value)| {
            let mut needs = false;
            visit_lengths(value, &mut |value| needs |= super::length_needs_container_context(value));
            if let Declaration::Opacity(_, PaintOpacity::Calculation(node, _)) = value {
                visit_calculation(node, &mut |value| needs |= super::length_needs_container_context(value));
            }
            needs
        })
    }
}

pub(crate) fn prepare(id: PropertyId, source: &str) -> Option<Arc<PreparedPaint>> {
    let def = property_def(id)?;
    let parsed = parse(def.name, source);
    let legacy = legacy_value_valid(id, source);
    if parsed.is_none() && !legacy { return None; }
    let mut assignments = Vec::new();
    if let Some(Declaration::Shorthand(target, paint)) = parsed {
        let ids = def.longhands;
        let colors = match target {
            _ if super::syntax::keyword_eq(source, "none") => Arc::from([PaintColor::None]),
            Target::Fill => Arc::from([paint.layers.last().unwrap().color]),
            Target::Stroke => paint.layers.iter().map(|layer| layer.color).collect::<Vec<_>>().into(),
        };
        assignments.push((ids[0], Declaration::Colors(target, colors)));
        assignments.push((ids[1], Declaration::Images(target,
            paint.layers.iter().map(|layer| layer.source.clone()).collect::<Vec<_>>().into())));
        assignments.push((ids[2], Declaration::Origin(target, paint.origin)));
        assignments.push((ids[3], Declaration::Positions(target,
            paint.layers.iter().map(|layer| layer.position.clone()).collect::<Vec<_>>().into())));
        assignments.push((ids[4], Declaration::Sizes(target,
            paint.layers.iter().map(|layer| layer.size.clone()).collect::<Vec<_>>().into())));
        assignments.push((ids[5], Declaration::Repeats(target,
            paint.layers.iter().map(|layer| layer.repeat).collect::<Vec<_>>().into())));
    } else if let Some(parsed) = parsed { assignments.push((id, parsed)); }
    Some(Arc::new(PreparedPaint { id, assignments: assignments.into(),
        legacy_source: legacy.then(|| Arc::from(source)),
        viewport_axes: super::stylesheet::viewport_value_axes(source) }))
}

pub(crate) fn apply_prepared(style: &mut ComputedStyle, prepared: &PreparedPaint) {
    let id = prepared.id;
    if prepared.viewport_axes != 0 { style.rare_mut().viewport_style_axes |= prepared.viewport_axes; }
    super::apply::note_local_inherited_property(style, id, true);
    if let Some(source) = &prepared.legacy_source {
        super::apply::note_current_color(style, id, source);
        super::apply::note_specified_svg_paint(style, id);
        match id {
            PropertyId::Fill => super::property_defs::apply_svg_fill(style, source),
            PropertyId::Stroke => super::property_defs::apply_svg_stroke(style, source),
            PropertyId::StrokeWidth => super::property_defs::apply_svg_stroke_width(style, source),
            PropertyId::StrokeDasharray => super::property_defs::apply_svg_dasharray(style, source),
            PropertyId::StrokeDashoffset => super::property_defs::apply_svg_dashoffset(style, source),
            _ => {}
        }
    }
    // A `fill`/`stroke` only the legacy SVG grammar accepts (`url(#x) none`)
    // is still this element's paint: an inherited typed channel (a parent's
    // `fill: red`) must not resupply its color as the server's fallback
    // (WPT svg/pservers `fill-fallback-none-2`).
    if prepared.legacy_source.is_some() && prepared.assignments.is_empty()
        && matches!(id, PropertyId::Fill | PropertyId::Stroke)
    {
        clear_provenance(style, id);
    }
    for (id, value) in prepared.assignments.iter() {
        store(style, *id, value.clone());
        mark_explicit(style, *id);
    }
}

pub(crate) fn apply(style: &mut ComputedStyle, id: PropertyId, source: &str) -> bool {
    if !is_property(id) { return false; }
    if let Some(prepared) = prepare(id, source) { apply_prepared(style, &prepared); }
    true
}

fn visit_lengths(value: &Declaration, visit: &mut impl FnMut(&CssLength)) {
    match value {
        Declaration::Positions(_, values) => for (x, y) in values.iter() { visit(x); visit(y); },
        Declaration::Sizes(_, values) => for size in values.iter() { visit(&size.width); visit(&size.height); },
        Declaration::StrokeWidths(values) | Declaration::DashArray(values) =>
            for value in values.iter() { visit(value); },
        Declaration::DashOffset(value) | Declaration::DashCorner(Some(value)) => visit(value),
        _ => {}
    }
}

fn map_lengths(value: &mut Declaration, needs: &impl Fn(&CssLength) -> bool,
    map: &impl Fn(&mut CssLength))
{
    let mut any = false;
    visit_lengths(value, &mut |value| any |= needs(value));
    if !any { return; }
    let apply = |value: &mut CssLength| { if needs(value) { map(value); } };
    match value {
        Declaration::Positions(_, values) => for (x, y) in Arc::make_mut(values) { apply(x); apply(y); },
        Declaration::Sizes(_, values) => for size in Arc::make_mut(values) {
            apply(&mut size.width); apply(&mut size.height);
        },
        Declaration::StrokeWidths(values) | Declaration::DashArray(values) =>
            for value in Arc::make_mut(values) { apply(value); },
        Declaration::DashOffset(value) | Declaration::DashCorner(Some(value)) => apply(value),
        _ => {}
    }
}

/// CSS `zoom` (`css::zoom`): multiplies the stored paint lengths by each
/// property's (length, rem) factors.
pub(crate) fn zoom_lengths(style: &mut ComputedStyle, factors: &dyn Fn(PropertyId) -> (f32, f32)) {
    let Some(paint) = style.rare().fill_stroke.as_ref() else { return; };
    if !paint.entries.iter().any(|(id, _)| factors(*id) != (1.0, 1.0)) { return; }
    let paint = style.rare_mut().fill_stroke.as_mut().unwrap();
    for (id, value) in &mut Arc::make_mut(paint).entries {
        let (f, rem) = factors(*id);
        if (f, rem) == (1.0, 1.0) { continue; }
        map_lengths(value, &|_| true, &|length| super::zoom::scale_length(length, f, rem));
    }
}

fn declaration_viewport_axes(value: &Declaration) -> u8 {
    let mut axes = 0;
    visit_lengths(value, &mut |value| axes |= super::stylesheet::viewport_length_axes(value));
    if let Declaration::Opacity(_, PaintOpacity::Calculation(node, _)) = value {
        axes |= super::stylesheet::viewport_calculation_axes(node);
    }
    axes
}

pub(crate) fn bind_viewport_axes(style: &mut ComputedStyle, axes: crate::types::ViewportAxes) {
    let logical = |value: &CssLength| super::stylesheet::viewport_length_axes(value) & 4 != 0;
    if !style.rare().fill_stroke.as_ref().is_some_and(|paint|
        paint.entries.iter().any(|(_, value)| declaration_viewport_axes(value) & 4 != 0))
    { return; }
    let paint = style.rare_mut().fill_stroke.as_mut().unwrap();
    for (_, value) in &mut Arc::make_mut(paint).entries {
        map_lengths(value, &logical, &|value| value.bind_viewport_axes(axes));
        if let Declaration::Opacity(_, PaintOpacity::Calculation(node, _)) = value
            && super::stylesheet::viewport_calculation_axes(node) & 4 != 0
        { Arc::make_mut(node).bind_viewport_axes(axes); }
    }
}

fn needs_computation(value: &CssLength) -> bool {
    match value {
        CssLength::Em(_) | CssLength::Rem(_) | CssLength::FontRelative(_, _)
        | CssLength::Vw(_) | CssLength::Vh(_) | CssLength::Vmin(_) | CssLength::Vmax(_)
        | CssLength::LogicalViewport(_, _) | CssLength::Cqw(_) | CssLength::Cqh(_)
        | CssLength::Cqi(_) | CssLength::Cqb(_) | CssLength::Cqmin(_) | CssLength::Cqmax(_) => true,
        CssLength::Calc(terms) => terms[2..].iter().any(|term| *term != 0.0 || term.is_sign_negative()),
        CssLength::CalcExpr(node) => {
            let mut needs = false;
            visit_calculation(node, &mut |value| needs |= needs_computation(value));
            needs
        }
        CssLength::Min(values) | CssLength::Max(values) => values.iter().any(needs_computation),
        CssLength::Clamp(values) => values.iter().any(needs_computation),
        CssLength::FitContentArg(value) => needs_computation(value),
        _ => false,
    }
}

fn requires_owner(value: &CssLength) -> bool {
    value.has_font_relative() || super::length_needs_container_context(value)
}

#[cfg(test)]
pub(crate) fn needs_owner_context(style: &ComputedStyle) -> bool {
    style.rare().fill_stroke.as_ref().is_some_and(|paint| paint.entries.iter().any(|(_, value)| {
        let mut owner = matches!(value, Declaration::Opacity(_, PaintOpacity::Calculation(_, _)));
        visit_lengths(value, &mut |value| owner |= requires_owner(value));
        owner
    }))
}

/// Cascade can precede font availability. Bind unresolved values before they
/// cross an inheritance boundary, rather than resolving them in a child's font.
pub(crate) fn bind_owner_context(style: &mut ComputedStyle, font_px: f32,
    root_font_px: f32, viewport: [f32; 2], query: crate::types::QueryContainerSizes)
{
    let Some(paint) = &style.rare().fill_stroke else { return; };
    let pending: Vec<_> = paint.entries.iter().filter(|(id, value)| {
        !paint.owners.iter().any(|(key, _)| key == id) && {
            let mut needs = matches!(value, Declaration::Opacity(_, PaintOpacity::Calculation(_, _)));
            visit_lengths(value, &mut |value| needs |= requires_owner(value));
            needs
        }
    }).cloned().collect();
    if pending.is_empty() { return; }
    let owner = Arc::new(PaintOwner::capture(style, font_px, root_font_px, viewport, query));
    let paint = Arc::make_mut(style.rare_mut().fill_stroke.as_mut().unwrap());
    for (id, source) in pending {
        paint.owners.push((id, Arc::new(OwnerPaint {
            source, owner: owner.clone(), resolved: std::sync::Mutex::new(None),
        })));
    }
}

/// Geometry runs under the live or captured worker FontMetricEnvironment.
/// The source/owner survive computed inheritance and font-resource replacement.
pub(crate) struct PaintFontFinalization<'a> {
    fonts: &'a mut cosmic_text::FontSystem,
    root_style: Arc<ComputedStyle>,
    root_metrics: Option<crate::types::FontRelativeRatios>,
    table_spacing_viewport: Option<[f32; 2]>,
}

impl<'a> PaintFontFinalization<'a> {
pub(crate) fn new(fonts: &'a mut cosmic_text::FontSystem, root_style: Arc<ComputedStyle>) -> Self {
    Self { fonts, root_style, root_metrics: None, table_spacing_viewport: None }
}

pub(crate) fn with_table_spacing_viewport(mut self, viewport: [f32; 2]) -> Self {
    self.table_spacing_viewport = Some(viewport);
    self
}

/// Called by the existing geometry finalization visit, not a separate tree walk.
pub(crate) fn finalize_node(&mut self, node: &mut crate::types::WebCore) {
    fn has_bound_style(style: &ComputedStyle) -> bool {
        super::decoration_thickness::has_owner(style) || super::table_spacing::has_owner(style)
            || style.rare().fill_stroke.as_ref().is_some_and(|paint| !paint.owners.is_empty())
            || [style.hover_style.as_deref(), style.active_style.as_deref(), style.visited_style.as_deref(),
                style.before_style.as_deref(), style.after_style.as_deref(), style.marker_style.as_deref(),
                style.placeholder_style.as_deref(), style.selection_style.as_deref(), style.first_line_style.as_deref(),
                style.first_letter_style.as_deref(), style.backdrop_style.as_deref(),
                style.file_selector_button_style.as_deref(), style.details_content_style.as_deref(),
                style.spelling_error_style.as_deref(), style.grammar_error_style.as_deref()].into_iter().flatten()
                .any(|style| has_bound_style(style))
    }
    if !has_bound_style(&node.style)
        && !node.layout.inline_runs.iter().any(|run| has_bound_style(&run.style)) { return; }
    let fonts = &mut *self.fonts;
    let root_metrics = *self.root_metrics.get_or_insert_with(||
        crate::layout::inline_layout::font_relative_ratios(fonts, &self.root_style));
    let root_key = [root_metrics.ex, root_metrics.ch, root_metrics.ic, root_metrics.cap]
        .map(|value| value.map(f32::to_bits));
    fn needs_update(style: &ComputedStyle, scope: crate::layout::inline_layout::FontCacheScope,
        root_key: [Option<u32>; 4], root_metrics: crate::types::FontRelativeRatios,
        viewport: Option<[f32; 2]>) -> bool
    {
        super::decoration_thickness::needs_update(style, scope, root_metrics, viewport)
            || super::table_spacing::needs_update(style, scope, root_metrics, viewport)
            || style.rare().fill_stroke.as_ref().is_some_and(|paint| paint.owners.iter().any(|(id, bound)| {
            let cache = bound.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            !cache.as_ref().is_some_and(|(cached_scope, cached_root, computed)|
                *cached_scope == scope && *cached_root == root_key
                    && value(style, *id).as_deref() == Some(computed))
        })) || [style.hover_style.as_deref(), style.active_style.as_deref(), style.visited_style.as_deref(),
            style.before_style.as_deref(), style.after_style.as_deref(), style.marker_style.as_deref(),
            style.placeholder_style.as_deref(), style.selection_style.as_deref(), style.first_line_style.as_deref(),
            style.first_letter_style.as_deref(), style.backdrop_style.as_deref(),
            style.file_selector_button_style.as_deref(), style.details_content_style.as_deref(),
            style.spelling_error_style.as_deref(), style.grammar_error_style.as_deref()].into_iter().flatten()
            .any(|style| needs_update(style, scope, root_key, root_metrics, viewport))
    }
    fn style(style: &mut ComputedStyle, fonts: &mut cosmic_text::FontSystem,
        root_metrics: crate::types::FontRelativeRatios, root_key: [Option<u32>; 4],
        viewport: Option<[f32; 2]>)
    {
        super::table_spacing::finalize(style, fonts, root_metrics, viewport);
        super::decoration_thickness::finalize(style, fonts, root_metrics, viewport);
        let owners = style.rare().fill_stroke.as_ref().map(|paint| paint.owners.clone()).unwrap_or_default();
        for (id, bound) in owners {
            let scope = crate::layout::inline_layout::font_paint_cache_scope(fonts);
            let mut cache = bound.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let computed = if let Some((cached_scope, cached_root, value)) = &*cache
                && *cached_scope == scope && *cached_root == root_key
            { value.clone() } else {
                let owner = &bound.owner;
                let metrics = owner.font.metrics(fonts, root_metrics);
                let context = PaintLengthContext {
                    font_px: owner.font_px, root_font_px: owner.root_font_px, viewport: owner.viewport,
                    query: crate::types::QueryContainerSizes {
                        width: owner.query[0], height: owner.query[1], inline: owner.query[2], block: owner.query[3],
                        fallback_vertical: owner.fallback_vertical,
                    }, fonts: &metrics, axes: owner.axes,
                };
                let mut temporary = ComputedStyle::default();
                store(&mut temporary, id, bound.source.clone());
                // Missing metrics retain the bound source; never freeze a fallback.
                if finalize_with_context(&mut temporary, &context).is_err() { continue; }
                let value = value(&temporary, id).unwrap().into_owned();
                *cache = Some((crate::layout::inline_layout::font_paint_cache_scope(fonts), root_key, value.clone()));
                value
            };
            if value(style, id).as_deref() != Some(&computed) {
                let paint = Arc::make_mut(style.rare_mut().fill_stroke.as_mut().unwrap());
                if let Some((_, value)) = paint.entries.iter_mut().find(|(key, _)| *key == id) {
                    *value = computed;
                } else { paint.entries.push((id, computed)); }
            }
        }
    }
        fn visit_style(value: &mut ComputedStyle, fonts: &mut cosmic_text::FontSystem,
            metrics: crate::types::FontRelativeRatios, key: [Option<u32>; 4], viewport: Option<[f32; 2]>)
        {
            style(value, fonts, metrics, key, viewport);
            for nested in [value.hover_style.as_deref_mut(), value.active_style.as_deref_mut(), value.visited_style.as_deref_mut(),
                value.before_style.as_mut().map(Arc::make_mut), value.after_style.as_mut().map(Arc::make_mut), value.marker_style.as_mut().map(Arc::make_mut),
                value.placeholder_style.as_mut().map(Arc::make_mut), value.selection_style.as_mut().map(Arc::make_mut), value.first_line_style.as_mut().map(Arc::make_mut),
                value.first_letter_style.as_mut().map(Arc::make_mut), value.backdrop_style.as_mut().map(Arc::make_mut),
                value.file_selector_button_style.as_mut().map(Arc::make_mut), value.details_content_style.as_mut().map(Arc::make_mut),
                value.spelling_error_style.as_mut().map(Arc::make_mut), value.grammar_error_style.as_mut().map(Arc::make_mut)].into_iter().flatten()
            { visit_style(nested, fonts, metrics, key, viewport); }
        }
        let scope = crate::layout::inline_layout::font_paint_cache_scope(fonts);
        if needs_update(&node.style, scope, root_key, root_metrics, self.table_spacing_viewport) {
            visit_style(Arc::make_mut(&mut node.style), fonts, root_metrics, root_key, self.table_spacing_viewport);
        }
        for run in &mut node.layout.inline_runs {
            if needs_update(&run.style, scope, root_key, root_metrics, self.table_spacing_viewport) {
                visit_style(&mut run.style, fonts, root_metrics, root_key, self.table_spacing_viewport);
            }
        }
}
}

#[cfg(test)]
fn finalize_tree_with_fonts(root: &mut crate::types::WebCore, fonts: &mut cosmic_text::FontSystem) {
    let root_style = if root.tag == "html" { root.style.clone() } else {
        root.children.iter().find(|node| node.tag == "html").map_or(&root.style, |node| &node.style).clone()
    };
    fn visit(node: &mut crate::types::WebCore, context: &mut PaintFontFinalization<'_>) {
        context.finalize_node(node);
        for child in &mut node.children { visit(child, context); }
        if let Some(shadow) = &mut node.shadow_root {
            for child in &mut shadow.children { visit(child, context); }
        }
    }
    visit(root, &mut PaintFontFinalization::new(fonts, root_style));
}

/// Fontless cascade callbacks must not freeze guessed metrics or container bases.
pub(crate) fn finalize(style: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    bind_viewport_axes(style, crate::types::ViewportAxes::from(style.text.writing_mode));
    let ready = |value: &CssLength| needs_computation(value) && !requires_owner(value);
    if !style.rare().fill_stroke.as_ref().is_some_and(|paint| paint.entries.iter().any(|(_, value)| {
        let mut any = false;
        visit_lengths(value, &mut |value| any |= ready(value));
        any
    })) { return; }
    let paint = style.rare_mut().fill_stroke.as_mut().unwrap();
    for (_, value) in &mut Arc::make_mut(paint).entries {
        map_lengths(value, &ready, &|value| super::calc::compute_length_percentage(value, resolve));
    }
}

/// Real declaring-owner inputs; intentionally no Default implementation.
pub(crate) struct PaintLengthContext<'a> {
    pub font_px: f32,
    pub root_font_px: f32,
    pub viewport: [f32; 2],
    pub query: crate::types::QueryContainerSizes,
    pub fonts: &'a crate::types::FontRelativeMetrics,
    pub axes: crate::types::ViewportAxes,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PaintContextError {
    InvalidContext,
    MissingFontMetric(crate::types::FontRelativeUnit),
}

fn visit_calculation(node: &crate::types::CalcNode, visit: &mut impl FnMut(&CssLength)) {
    use crate::types::CalcNode;
    match node {
        CalcNode::Value(value) => visit(value),
        CalcNode::Scalar(_, _) => {}
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => { visit_calculation(a, visit); visit_calculation(b, visit); }
        CalcNode::Mul(value, _) | CalcNode::Div(value, _) => visit_calculation(value, visit),
        CalcNode::Function(_, values) => for value in values { visit_calculation(value, visit); },
    }
}

fn check_metric(value: &CssLength, fonts: &crate::types::FontRelativeMetrics) -> Result<(), PaintContextError> {
    use crate::types::FontRelativeUnit::*;
    match value {
        CssLength::FontRelative(_, unit) => {
            let ratio = match unit {
                Ex => fonts.current.ex, Ch => fonts.current.ch, Ic => fonts.current.ic, Cap => fonts.current.cap,
                Rex => fonts.root.ex, Rch => fonts.root.ch, Ric => fonts.root.ic, Rcap => fonts.root.cap,
                // Line-height units have a fontless fallback.
                Lh | Rlh => Some(1.0),
            };
            if !ratio.is_some_and(|ratio| ratio.is_finite() && ratio >= 0.0) {
                return Err(PaintContextError::MissingFontMetric(*unit));
            }
        }
        CssLength::CalcExpr(node) => {
            let mut result = Ok(());
            visit_calculation(node, &mut |value| { if result.is_ok() { result = check_metric(value, fonts); } });
            return result;
        }
        CssLength::Min(values) | CssLength::Max(values) => for value in values.iter() { check_metric(value, fonts)?; },
        CssLength::Clamp(values) => for value in values.iter() { check_metric(value, fonts)?; },
        CssLength::FitContentArg(value) => check_metric(value, fonts)?,
        _ => {}
    }
    Ok(())
}

/// Must run at the declaring owner, before computed paint is inherited.
/// Missing measured metrics leave the complete style untouched.
pub(crate) fn finalize_with_context(style: &mut ComputedStyle, context: &PaintLengthContext<'_>)
    -> Result<(), PaintContextError>
{
    if style.rare().fill_stroke.is_none() { return Ok(()); }
    if [context.font_px, context.root_font_px, context.viewport[0], context.viewport[1]]
        .into_iter().any(|value| !value.is_finite() || value < 0.0)
        || [context.query.width, context.query.height, context.query.inline, context.query.block]
            .into_iter().flatten().any(|value| !value.is_finite() || value < 0.0)
    { return Err(PaintContextError::InvalidContext); }
    for (_, value) in &style.rare().fill_stroke.as_ref().unwrap().entries {
        let mut result = Ok(());
        visit_lengths(value, &mut |value| { if result.is_ok() { result = check_metric(value, context.fonts); } });
        if let Declaration::Opacity(_, PaintOpacity::Calculation(node, _)) = value {
            visit_calculation(node, &mut |value| { if result.is_ok() { result = check_metric(value, context.fonts); } });
        }
        result?;
    }
    bind_viewport_axes(style, context.axes);
    let resolve = |value: &CssLength| value.resolve_font_query_vp_in(
        context.font_px, 0.0, context.root_font_px, context.viewport[0], context.viewport[1],
        context.query, context.fonts, context.axes);
    let needs = style.rare().fill_stroke.as_ref().unwrap().entries.iter().any(|(_, value)| {
        let mut any = matches!(value, Declaration::Opacity(_, PaintOpacity::Calculation(_, _)));
        visit_lengths(value, &mut |value| any |= needs_computation(value));
        any
    });
    if !needs { return Ok(()); }
    let paint = style.rare_mut().fill_stroke.as_mut().unwrap();
    for (_, value) in &mut Arc::make_mut(paint).entries {
        map_lengths(value, &needs_computation,
            &|value| super::calc::compute_owner_length_percentage(value, &resolve));
        if let Declaration::Opacity(_, opacity @ PaintOpacity::Calculation(_, _)) = value {
            let PaintOpacity::Calculation(node, percentage) = opacity else { unreachable!() };
            let number = node.resolve_font_query_vp_wide_in(context.font_px, 0.0, context.root_font_px,
                context.viewport[0], context.viewport[1], context.query, context.fonts, context.axes);
            *opacity = PaintOpacity::Number(super::calc::calculated_opacity(number, *percentage));
        }
    }
    Ok(())
}

fn list<T>(value: &str, parse: impl Fn(&str) -> Option<T>) -> Option<Arc<[T]>> {
    let values = super::value_parse::split_top_level_commas(value);
    if values.is_empty() { return None; }
    values.into_iter().map(parse).collect::<Option<Vec<_>>>().map(Arc::from)
}

fn color_css(color: PaintColor, current: Option<Color>) -> String {
    match color {
        PaintColor::CurrentColor if current.is_none() => "currentcolor".into(),
        color => {
            let color = color.resolve(current.unwrap_or(Color::BLACK));
            if color.a == 255 { format!("rgb({}, {}, {})", color.r, color.g, color.b) }
            else { format!("rgba({}, {}, {}, {})", color.r, color.g, color.b, color.a as f32 / 255.0) }
        }
    }
}

fn source_css(source: &PaintSource, base: Option<&str>) -> String {
    match source {
        PaintSource::None => "none".into(),
        PaintSource::LastChild => "child".into(),
        PaintSource::Child(index) => format!("child({index})"),
        PaintSource::Image(source) => source.to_string(),
        PaintSource::Url(url) => {
            let url = base.filter(|base| !base.is_empty())
                .map(|base| crate::html::resolve_url(url, base)).unwrap_or_else(|| url.clone());
            format!("url({})", crate::dom::computed_style::serialize_css_string(&url))
        }
    }
}

fn repeat_css(repeat: BackgroundRepeat) -> String {
    use crate::types::BackgroundRepeatAxis as A;
    let axis = |axis| match axis {
        A::Repeat => "repeat", A::NoRepeat => "no-repeat", A::Space => "space", A::Round => "round",
    };
    match repeat {
        BackgroundRepeat::Repeat => "repeat".into(), BackgroundRepeat::RepeatX => "repeat-x".into(),
        BackgroundRepeat::RepeatY => "repeat-y".into(), BackgroundRepeat::NoRepeat => "no-repeat".into(),
        BackgroundRepeat::Space => "space".into(), BackgroundRepeat::Round => "round".into(),
        BackgroundRepeat::TwoValue(x, y) => format!("{} {}", axis(x), axis(y)),
    }
}

pub(crate) fn serialize(value: &Declaration, current: Option<Color>,
    length: &impl Fn(&CssLength) -> String, base: Option<&str>) -> String
{
    match value {
        Declaration::Colors(_, colors) => colors.iter().map(|c| color_css(*c, current)).collect::<Vec<_>>().join(", "),
        Declaration::Images(_, images) => images.iter().map(|s| source_css(s, base)).collect::<Vec<_>>().join(", "),
        Declaration::Origin(_, origin) => origin.as_str().into(),
        Declaration::Positions(_, positions) => positions.iter()
            .map(|(x, y)| format!("{} {}", length(x), length(y))).collect::<Vec<_>>().join(", "),
        Declaration::Sizes(_, sizes) => sizes.iter().map(|size| match size.mode {
            BackgroundSize::Cover => "cover".into(), BackgroundSize::Contain => "contain".into(),
            _ => format!("{} {}", length(&size.width), length(&size.height)),
        }).collect::<Vec<_>>().join(", "),
        Declaration::Repeats(_, repeats) => repeats.iter().map(|r| repeat_css(*r)).collect::<Vec<_>>().join(", "),
        Declaration::Opacity(_, PaintOpacity::Number(value)) => value.to_string(),
        Declaration::Opacity(_, PaintOpacity::Calculation(node, _)) =>
            format!("calc({})", super::calc::serialize_calculation(node, length)),
        Declaration::FillRule(rule) => rule.as_str().into(),
        Declaration::Break(_, value) => value.as_str().into(),
        Declaration::StrokeWidths(widths) => widths.iter().map(length).collect::<Vec<_>>().join(", "),
        Declaration::StrokeAlign(align) => align.as_str().into(),
        Declaration::LineCap(cap) => cap.as_str().into(),
        Declaration::LineJoin(join) => join.shape.map(|v| v.as_str()).into_iter()
            .chain(join.fallback.map(|v| v.as_str())).collect::<Vec<_>>().join(" "),
        Declaration::MiterLimit(limit) => limit.to_string(),
        Declaration::DashArray(values) if values.is_empty() => "none".into(),
        Declaration::DashArray(values) => values.iter().map(length).collect::<Vec<_>>().join(", "),
        Declaration::DashOffset(value) | Declaration::DashCorner(Some(value)) => length(value),
        Declaration::DashCorner(None) | Declaration::DashJustify(DashJustify::None) => "none".into(),
        Declaration::DashJustify(DashJustify::Adjust { adjustment, dashes, gaps }) =>
            adjustment.map(|v| v.as_str()).into_iter().chain(dashes.then_some("dashes"))
                .chain(gaps.then_some("gaps")).collect::<Vec<_>>().join(" "),
        Declaration::Shorthand(_, _) => unreachable!("shorthands are expanded before computed storage"),
    }
}

pub(crate) fn computed_css(style: &ComputedStyle, id: PropertyId,
    length: &impl Fn(&CssLength) -> String, base: Option<&str>) -> Option<String>
{
    if !is_property(id) { return None; }
    // Preserve legacy SVG shorthand readback until its renderer is migrated.
    if matches!(id, PropertyId::Fill | PropertyId::Stroke) { return None; }
    if matches!(id, PropertyId::StrokeWidth | PropertyId::StrokeDasharray | PropertyId::StrokeDashoffset)
        && !style.rare().fill_stroke.as_ref()
            .is_some_and(|paint| paint.entries.iter().any(|(key, _)| *key == id)) { return None; }
    let declaration = value(style, id)?;
    Some(serialize(declaration.as_ref(), Some(style.text.color), length, base))
}

pub(crate) fn inline_expansion(id: PropertyId, source: &str) -> Option<Vec<(&'static str, String)>> {
    let def = property_def(id)?;
    if def.longhands.is_empty() { return None; }
    if let Some(keyword) = super::rule::css_wide_keyword(source) {
        return Some(def.longhands.iter().map(|id| (property_def(*id).unwrap().name, keyword.into())).collect());
    }
    let mut style = ComputedStyle::default();
    parse(def.name, source)?;
    apply(&mut style, id, source);
    Some(def.longhands.iter().map(|id| (property_def(*id).unwrap().name,
        serialize(&value(&style, *id).unwrap(), None, &crate::html::serializer::serialize_length, None))).collect())
}

pub(crate) fn parse_color(value: &str) -> Option<PaintColor> {
    if super::syntax::keyword_eq(value, "currentcolor") {
        Some(PaintColor::CurrentColor)
    } else {
        super::value_parse::parse_color(value).map(PaintColor::Color)
    }
}

pub(crate) fn parse_source(value: &str) -> Option<PaintSource> {
    let tokens = super::syntax::split_component_tokens(value);
    let [value] = tokens.as_slice() else { return None; };
    if super::syntax::keyword_eq(value, "none") { return Some(PaintSource::None); }
    if super::syntax::keyword_eq(value, "child") { return Some(PaintSource::LastChild); }
    if let Some((name, start, true)) = super::syntax::name_token(value)
        && name.eq_ignore_ascii_case("child")
    {
        let (body, end) = super::syntax::function_body(value, start)?;
        if end != value.len() { return None; }
        let index = super::calc::parse_css_integer(body)?;
        return (index > 0).then_some(PaintSource::Child(index as u32));
    }
    if let Some((url, end)) = super::apply::parse_url_function(value) {
        return (end == value.len()).then_some(PaintSource::Url(url));
    }
    super::property_defs::background_image_is_valid(value)
        .then(|| PaintSource::Image(Arc::from(*value)))
}

fn distance(value: &str, nonnegative: bool) -> Option<CssLength> {
    // CSS lengths do not accept the nonzero unitless SVG user-unit extension.
    let grammar = if nonnegative { super::value_parse::BoxLengthGrammar::Padding }
        else { super::value_parse::BoxLengthGrammar::Offset };
    let length = super::value_parse::parse_box_length(value, grammar)?;
    (!length.is_auto()).then_some(length)
}

fn width(value: &str) -> Option<CssLength> {
    if ["thin", "medium", "thick"].iter().any(|word| super::syntax::keyword_eq(value, word)) {
        super::value_parse::parse_border_width(value)
    } else { distance(value, true) }
}

fn size(value: &str) -> Option<PaintSize> {
    let (mode, width, height) = super::property_defs::parse_background_size_layer(value)?;
    Some(PaintSize { mode, width, height })
}

pub(crate) fn parse_line_join(value: &str) -> Option<LineJoin> {
    let mut result = LineJoin { shape: None, fallback: None };
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() { return None; }
    for token in tokens {
        if let Some(shape) = JoinShape::parse(token) {
            if result.shape.replace(shape).is_some() { return None; }
        } else {
            let fallback = JoinFallback::parse(token)?;
            if result.fallback.replace(fallback).is_some() { return None; }
        }
    }
    Some(result)
}

pub(crate) fn parse_dash_justify(value: &str) -> Option<DashJustify> {
    if super::syntax::keyword_eq(value, "none") { return Some(DashJustify::None); }
    let mut adjustment = None;
    let mut dashes = false;
    let mut gaps = false;
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() { return None; }
    for token in tokens {
        if let Some(value) = DashAdjustment::parse(token) {
            if adjustment.replace(value).is_some() { return None; }
        } else if super::syntax::keyword_eq(token, "dashes") {
            if std::mem::replace(&mut dashes, true) { return None; }
        } else if super::syntax::keyword_eq(token, "gaps") {
            if std::mem::replace(&mut gaps, true) { return None; }
        } else { return None; }
    }
    Some(DashJustify::Adjust { adjustment, dashes, gaps })
}

fn dash_array(value: &str) -> Option<Arc<[CssLength]>> {
    if super::syntax::keyword_eq(value, "none") { return Some(Arc::from([])); }
    // Keep SVG comma compatibility as one pattern, not guessed stroke layers.
    // The draft explicitly leaves the comma ambiguity unresolved.
    let mut result = Vec::new();
    for group in super::value_parse::split_top_level_commas(value) {
        let tokens = super::syntax::split_component_tokens(group);
        if tokens.is_empty() { return None; }
        for token in tokens { result.push(distance(token, true)?); }
    }
    (!result.is_empty()).then(|| result.into())
}

/// Entire declaration succeeds or fails; no partial style writes.
pub(crate) fn parse(name: &str, value: &str) -> Option<Declaration> {
    let name = super::syntax::keyword_token(name)?;
    let name = name.to_ascii_lowercase();
    let target = if name.starts_with("fill") { Target::Fill } else { Target::Stroke };
    Some(match name.as_str() {
        "fill-color" => Declaration::Colors(target, Arc::from([parse_color(value)?])),
        "stroke-color" => Declaration::Colors(target, list(value, parse_color)?),
        "fill-image" | "stroke-image" => Declaration::Images(target, list(value, parse_source)?),
        "fill-origin" | "stroke-origin" => Declaration::Origin(target, Origin::parse(value)?),
        "fill-position" | "stroke-position" => Declaration::Positions(target,
            list(value, super::property_defs::parse_background_position_pair)?),
        "fill-size" | "stroke-size" => Declaration::Sizes(target, list(value, size)?),
        "fill-repeat" | "stroke-repeat" => Declaration::Repeats(target,
            list(value, super::property_defs::parse_background_repeat_value)?),
        "fill-opacity" | "stroke-opacity" => Declaration::Opacity(target,
            PaintOpacity::parse(value)?),
        "fill" | "stroke" => Declaration::Shorthand(target, parse_shorthand(target, value)?),
        "fill-rule" => Declaration::FillRule(FillRule::parse(value)?),
        "fill-break" | "stroke-break" => Declaration::Break(target, PaintBreak::parse(value)?),
        "stroke-width" => Declaration::StrokeWidths(list(value, width)?),
        "stroke-align" => Declaration::StrokeAlign(StrokeAlign::parse(value)?),
        "stroke-linecap" => Declaration::LineCap(LineCap::parse(value)?),
        "stroke-linejoin" => Declaration::LineJoin(parse_line_join(value)?),
        "stroke-miterlimit" => {
            let number = super::calc::parse_css_number(value)?;
            if !number.is_finite() || number < 1.0 { return None; }
            Declaration::MiterLimit(number)
        }
        "stroke-dasharray" => Declaration::DashArray(dash_array(value)?),
        "stroke-dashoffset" => Declaration::DashOffset(distance(value, false)?),
        "stroke-dash-corner" => Declaration::DashCorner(
            if super::syntax::keyword_eq(value, "none") { None } else {
                let length = distance(value, false)?;
                if length.has_percentage() { return None; }
                Some(length)
            }),
        "stroke-dash-justify" => Declaration::DashJustify(parse_dash_justify(value)?),
        _ => return None,
    })
}

fn empty_layer() -> PaintLayer {
    PaintLayer {
        source: PaintSource::None,
        color: PaintColor::Color(Color::TRANSPARENT),
        position: (CssLength::Percent(0.0), CssLength::Percent(0.0)),
        size: PaintSize { mode: BackgroundSize::Auto, width: CssLength::Auto, height: CssLength::Auto },
        repeat: BackgroundRepeat::Repeat,
    }
}

pub(crate) fn parse_shorthand(target: Target, value: &str) -> Option<PaintShorthand> {
    let groups = super::value_parse::split_top_level_commas(value);
    if groups.is_empty() { return None; }
    let mut layers = Vec::new();
    let mut origin = None;
    for (index, group) in groups.iter().enumerate() {
        let tokens = super::syntax::split_component_tokens(group);
        if tokens.is_empty() { return None; }
        let mut layer = empty_layer();
        let (mut image_seen, mut color_seen, mut repeat_seen, mut position_seen) =
            (false, false, false, false);
        let mut layer_origin = None;
        let mut at = 0;
        while at < tokens.len() {
            let token = tokens[at];
            if let Some(source) = parse_source(token) {
                if image_seen { return None; }
                image_seen = true;
                layer.source = source;
                at += 1;
            } else if let Some(color) = parse_color(token) {
                if color_seen || (target == Target::Fill && index + 1 != groups.len()) {
                    return None;
                }
                color_seen = true;
                layer.color = color;
                at += 1;
            } else if let Some(value) = Origin::parse(token) {
                if layer_origin.replace(value).is_some() { return None; }
                at += 1;
            } else if let Some(repeat) = super::property_defs::parse_background_repeat_value(token) {
                if repeat_seen { return None; }
                repeat_seen = true;
                layer.repeat = repeat;
                at += 1;
                if at < tokens.len()
                    && let Some(pair) = super::property_defs::parse_background_repeat_value(
                        &format!("{token} {}", tokens[at]))
                {
                    layer.repeat = pair;
                    at += 1;
                }
            } else {
                if position_seen { return None; }
                position_seen = true;
                let mut position = None;
                for count in (1..=4.min(tokens.len() - at)).rev() {
                    if let Some(pair) = super::property_defs::parse_background_position_pair(
                        &tokens[at..at + count].join(" "))
                    {
                        position = Some((pair, count));
                        break;
                    }
                }
                let (pair, count) = position?;
                layer.position = pair;
                at += count;
                if tokens.get(at) == Some(&"/") {
                    at += 1;
                    let mut parsed = None;
                    for count in (1..=2.min(tokens.len() - at)).rev() {
                        if let Some(value) = size(&tokens[at..at + count].join(" ")) {
                            parsed = Some((value, count));
                            break;
                        }
                    }
                    let (value, count) = parsed?;
                    layer.size = value;
                    at += count;
                }
            }
        }
        // Origin is not list-valued in this draft. Do not silently lose a
        // different coordinate space on a subsequent layer.
        let layer_origin = layer_origin.unwrap_or(target.shorthand_origin());
        if origin.is_some_and(|previous| previous != layer_origin) { return None; }
        origin = Some(layer_origin);
        layers.push(layer);
    }
    Some(PaintShorthand { layers: layers.into(), origin: origin? })
}

/// Stroke colors/images are end-aligned, not cyclically repeated.
pub(crate) fn stroke_layer<'a>(
    images: &'a [PaintSource], colors: &'a [PaintColor], index: usize,
) -> Option<(Option<&'a PaintSource>, PaintColor)> {
    let count = images.len().max(colors.len());
    if index >= count { return None; }
    let image = index.checked_sub(count - images.len()).and_then(|i| images.get(i));
    let color = index.checked_sub(count - colors.len()).and_then(|i| colors.get(i))
        .copied().unwrap_or(PaintColor::Color(Color::TRANSPARENT));
    Some((image, color))
}

/// A valid final fill image suppresses the fallback color, even if transparent.
#[cfg(test)]
pub(crate) fn fill_uses_color(final_image_is_valid: bool) -> bool { !final_image_is_valid }

/// CSS Fill/Stroke's basis, not SVG's legacy normalized diagonal.
pub(crate) fn scaled_viewport_size(width: f32, height: f32) -> Option<f32> {
    if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
        return None;
    }
    Some(((width as f64) * (height as f64)).sqrt() as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured_paint_fonts() -> crate::types::FontRelativeMetrics {
        use crate::types::{FontRelativeMetrics, FontRelativeRatios};
        FontRelativeMetrics {
            current: FontRelativeRatios { ex: Some(0.4), ch: Some(0.7), ic: Some(1.1), cap: Some(0.8) },
            root: FontRelativeRatios { ex: Some(0.3), ch: Some(0.6), ic: Some(1.2), cap: Some(0.9) },
            ..Default::default()
        }
    }

    fn paint_context(fonts: &crate::types::FontRelativeMetrics) -> PaintLengthContext<'_> {
        PaintLengthContext {
            font_px: 20.0, root_font_px: 10.0, viewport: [800.0, 600.0],
            query: crate::types::QueryContainerSizes {
                width: Some(300.0), height: Some(200.0), inline: Some(300.0),
                block: Some(200.0), fallback_vertical: false,
            },
            fonts, axes: crate::types::ViewportAxes::Vertical,
        }
    }

    fn first_paint_width(style: &ComputedStyle) -> CssLength {
        let width = value(style, PropertyId::StrokeWidth).unwrap();
        let Declaration::StrokeWidths(widths) = width.as_ref() else { panic!("expected typed widths") };
        widths[0].clone()
    }

    #[test]
    fn css_fill_stroke_owner_pipeline_measures_declaring_fonts_before_used_paint() {
        use crate::layout::inline_layout::{cache_test_font_system, font_relative_ratios};
        let html = r#"<style>
            html { font:12px 'Rune Cache Fixture' }
            #owner { font-size:20px; stroke-color:blue; fill-color:red;
                stroke-width:calc(10% + 1ch + 1rch); fill-opacity:calc(1ch / 100px) }
            #child, #explicit { font-size:80px }
            #explicit { stroke-width:inherit }
            #owner::before { content:'x'; font-size:40px; stroke-width:2ch }
            </style><div id=owner>owner<span id=child>child</span><span id=explicit>explicit</span></div>"#;
        for parallel in [false, true] {
            let mut doc = crate::parse_html(html);
            if parallel {
                let empty = std::collections::HashSet::new();
                crate::css::apply_cascade_parallel(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false, &empty, &empty, 0, "");
            }
            let owner_id = doc.get_element_by_id("owner").unwrap();
            let child_id = doc.get_element_by_id("child").unwrap();
            let explicit_id = doc.get_element_by_id("explicit").unwrap();
            let bound = |id| doc.get_box_by_id(id).unwrap().style.rare().fill_stroke.as_ref().unwrap()
                .owners.iter().find(|(id, _)| *id == PropertyId::StrokeWidth).unwrap().1.clone();
            assert!(Arc::ptr_eq(&bound(owner_id), &bound(child_id)));
            assert!(Arc::ptr_eq(&bound(owner_id), &bound(explicit_id)));
            let mut fonts = cache_test_font_system(false);
            let owner = &doc.get_box_by_id(owner_id).unwrap().style;
            let current = font_relative_ratios(&mut fonts, owner).ch.unwrap();
            let root = doc.root.children.iter().find(|node| node.tag == "html")
                .map_or(&doc.root.style, |node| &node.style);
            let root_ch = font_relative_ratios(&mut fonts, root).ch.unwrap();
            let mut engine = crate::layout::LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            engine.viewport_h = 600.0;
            engine.layout(&mut doc, 800.0);
            let owner = &doc.get_box_by_id(owner_id).unwrap().style;
            let expected = (f64::from(20.0 * current) + f64::from(12.0 * root_ch) + 10.0) as f32;
            assert_eq!(first_paint_width(owner).resolve(20.0, 100.0, 12.0), expected);
            for id in [child_id, explicit_id] {
                let child = &doc.get_box_by_id(id).unwrap().style;
                assert_eq!(first_paint_width(child), first_paint_width(owner));
                assert_eq!(value(child, PropertyId::FillOpacity), value(owner, PropertyId::FillOpacity));
            }
            let pseudo = owner.before_style.as_ref().unwrap();
            assert_eq!(first_paint_width(pseudo), CssLength::Px(80.0 * current));
            let owner_style = owner.clone();
            engine.layout(&mut doc, 800.0);
            assert!(Arc::ptr_eq(&owner_style, &doc.get_box_by_id(owner_id).unwrap().style),
                "warm geometry must not copy already-computed paint styles");
        }
    }

    #[test]
    fn css_fill_stroke_owner_pipeline_captured_metric_environment_refreshes_shared_source() {
        use crate::layout::inline_layout::{cache_test_font_system, capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        let mut doc = crate::parse_html("<style>html{font-family:'Rune Cache Fixture'}#owner{font-size:20px;stroke-width:1ch}#child{font-size:80px}</style><div id=owner><span id=child>x</span></div>");
        let owner = doc.get_element_by_id("owner").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let mut fonts = cache_test_font_system(false);
        finalize_tree_with_fonts(&mut doc.root, &mut fonts);
        let initial = first_paint_width(&doc.get_box_by_id(owner).unwrap().style);
        let source = doc.get_box_by_id(owner).unwrap().style.rare().fill_stroke.as_ref().unwrap()
            .owners[0].1.clone();
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        let environment = capture_font_metric_environment();
        let database = fonts.db().clone();
        let mut worker = doc.clone_for_geometry();
        std::thread::spawn(move || {
            let _environment = environment.install();
            let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database);
            finalize_tree_with_fonts(&mut worker.root, &mut fonts);
            let actual = first_paint_width(&worker.get_box_by_id(owner).unwrap().style);
            assert_eq!(actual, CssLength::Px(initial.resolve(20.0, 0.0, 16.0) * 1.25));
            assert_eq!(first_paint_width(&worker.get_box_by_id(child).unwrap().style), actual);
            let rebound = &worker.get_box_by_id(owner).unwrap().style.rare().fill_stroke.as_ref().unwrap().owners[0].1;
            assert!(Arc::ptr_eq(&source, rebound), "worker retains the original declaring-owner source");
        }).join().unwrap();
    }

    #[test]
    fn css_fill_stroke_owner_pipeline_generated_pseudos_rebind_without_font_change() {
        let mut doc = crate::parse_html(r#"<style>
            #container { container-type:size; width:50vw; height:100px }
            #owner { font-size:20px }
            #owner::before { display:block; content:'before'; stroke-width:1cqi; fill-opacity:calc(1cqi / 10px) }
            #owner::after { display:block; content:'after'; stroke-width:2cqi; fill-opacity:calc(1cqi / 10px) }
            </style><div id=container><div id=owner>owner</div></div>"#);
        let owner_id = doc.get_element_by_id("owner").unwrap();
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 600.0;
        for viewport in [800.0, 400.0, 800.0] {
            engine.layout(&mut doc, viewport);
            let owner = doc.get_box_by_id(owner_id).unwrap();
            for (tag, pseudo, factor) in [
                ("::before", owner.style.before_style.as_ref().unwrap(), 1.0),
                ("::after", owner.style.after_style.as_ref().unwrap(), 2.0),
            ] {
                fn generated<'a>(node: &'a crate::types::WebCore, tag: &str)
                    -> Option<&'a crate::types::WebCore>
                {
                    node.children.iter().find_map(|child| {
                        if child.tag == tag { Some(child) }
                        else if child.tag == "anonymous-block" { generated(child, tag) }
                        else { None }
                    })
                }
                let actual = generated(owner, tag).expect("generated pseudo retained after reconstruction");
                assert_eq!(actual.text, if tag == "::before" { "before" } else { "after" },
                    "{tag} reconstruction must preserve nonempty generated content");
                assert_eq!(actual.style.font.font_size, CssLength::Px(20.0));
                let expected = CssLength::Px(viewport * 0.005 * factor);
                assert_eq!(first_paint_width(pseudo), expected, "owner {tag}, viewport {viewport}");
                assert_eq!(first_paint_width(&actual.style), expected, "generated {tag}, viewport {viewport}");
                assert_eq!(value(&actual.style, PropertyId::FillOpacity),
                    value(pseudo, PropertyId::FillOpacity), "generated {tag} opacity");
                assert_eq!(value(pseudo, PropertyId::FillOpacity).unwrap().as_ref(),
                    &Declaration::Opacity(Target::Fill, PaintOpacity::Number(viewport / 2000.0)));
                let binding = |style: &ComputedStyle| style.rare().fill_stroke.as_ref().unwrap()
                    .owners.iter().find(|(id, _)| *id == PropertyId::StrokeWidth).unwrap().1.clone();
                assert!(Arc::ptr_eq(&binding(pseudo), &binding(&actual.style)),
                    "{tag} must inherit the refreshed owner binding");
                for run in &actual.layout.inline_runs {
                    assert_eq!(first_paint_width(&run.style), expected, "{tag} retained inline paint");
                }
            }
        }
    }

    #[test]
    fn css_fill_stroke_owner_pipeline_container_settlement_and_viewport_resize() {
        use crate::layout::inline_layout::{cache_test_font_system, font_relative_ratios};
        let mut doc = crate::parse_html(r#"<style>
            html { font-family:'Rune Cache Fixture' }
            #container { container-type:size; width:300px; height:200px }
            #owner { writing-mode:vertical-rl; font-size:20px;
                stroke-width:calc(1cqi + 1ch + 1vi); fill-opacity:calc(1cqi / 10px) }
            #child { writing-mode:horizontal-tb; font-size:80px }
            </style><div id=container><div id=owner><span id=child>x</span></div></div>"#);
        let owner = doc.get_element_by_id("owner").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let mut fonts = cache_test_font_system(false);
        let ch = font_relative_ratios(&mut fonts, &doc.get_box_by_id(owner).unwrap().style).ch.unwrap();
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        for height in [600.0, 400.0] {
            engine.viewport_h = height;
            engine.layout(&mut doc, 800.0);
            let owner_style = &doc.get_box_by_id(owner).unwrap().style;
            let width = first_paint_width(owner_style);
            // The owner is vertical, so `1cqi` is 1% of the container's height
            // (WPT container-units-selection: units follow the element's axes).
            let expected = (2.0 + f64::from(ch * 20.0) + f64::from(height / 100.0)) as f32;
            assert_eq!(width.resolve(20.0, 0.0, 16.0), expected);
            assert_eq!(first_paint_width(&doc.get_box_by_id(child).unwrap().style), width);
            assert_eq!(value(owner_style, PropertyId::FillOpacity).unwrap().as_ref(),
                &Declaration::Opacity(Target::Fill, PaintOpacity::Number(0.2)));
        }
    }

    #[test]
    fn css_fill_stroke_owner_context_freezes_metrics_and_axes_before_inheritance() {
        let fonts = measured_paint_fonts();
        let context = paint_context(&fonts);
        for (source, absolute) in [
            ("calc(10% + 1em + 1rem + 1ch + 1rch + 1cqi + 1vi)", 59.0),
            ("calc(10% + 1ex + 1ch + 1ic + 1cap + 1rex + 1rch + 1ric + 1rcap)", 90.0),
            ("calc(10% + 1cqw + 1cqh + 1cqi + 1cqb + 1cqmin + 1cqmax)", 15.0),
        ] {
            let prepared = prepare(PropertyId::StrokeWidth, source).unwrap();
            let mut owner = ComputedStyle::default();
            owner.text.writing_mode = crate::types::WritingMode::VerticalRL;
            apply_prepared(&mut owner, &prepared);
            assert!(needs_owner_context(&owner), "{source}");
            // The fontless cascade must not invoke guessed metric/container resolution.
            finalize(&mut owner, &|_| panic!("owner context required"));
            finalize_with_context(&mut owner, &context).unwrap();
            assert!(!needs_owner_context(&owner));
            let computed = first_paint_width(&owner);
            assert_eq!(computed.resolve(90.0, 200.0, 30.0), absolute + 20.0, "{source}: {computed:?}");
            let mut child = ComputedStyle::default();
            child.inherit_from(&owner);
            let inherited = child.rare().fill_stroke.clone().unwrap();
            let mut child_context = paint_context(&fonts);
            child_context.font_px = 90.0;
            child_context.root_font_px = 30.0;
            child_context.viewport = [1200.0, 900.0];
            child_context.axes = crate::types::ViewportAxes::Horizontal;
            child_context.query.inline = Some(900.0);
            finalize_with_context(&mut child, &child_context).unwrap();
            assert_eq!(first_paint_width(&child), computed, "{source}");
            assert!(Arc::ptr_eq(&inherited, child.rare().fill_stroke.as_ref().unwrap()));
        }
    }

    #[test]
    fn css_fill_stroke_owner_context_missing_metrics_is_atomic_and_opacity_uses_owner() {
        let prepared = prepare(PropertyId::FillOpacity, "calc((1ch + 1rch + 1cqi) / 100px)").unwrap();
        let mut owner = ComputedStyle::default();
        apply_prepared(&mut owner, &prepared);
        let before = owner.clone();
        finalize(&mut owner, &|_| panic!("opacity requires owner context"));
        assert_eq!(owner, before);
        let missing = crate::types::FontRelativeMetrics::default();
        assert_eq!(finalize_with_context(&mut owner, &paint_context(&missing)),
            Err(PaintContextError::MissingFontMetric(crate::types::FontRelativeUnit::Ch)));
        assert_eq!(owner, before);
        assert!(Arc::ptr_eq(owner.rare().fill_stroke.as_ref().unwrap(),
            before.rare().fill_stroke.as_ref().unwrap()));
        let fonts = measured_paint_fonts();
        finalize_with_context(&mut owner, &paint_context(&fonts)).unwrap();
        assert_eq!(value(&owner, PropertyId::FillOpacity).unwrap().as_ref(),
            &Declaration::Opacity(Target::Fill, PaintOpacity::Number(0.23)));
        let mut child = ComputedStyle::default();
        child.inherit_from(&owner);
        let mut context = paint_context(&fonts);
        context.font_px = 100.0;
        finalize_with_context(&mut child, &context).unwrap();
        assert_eq!(value(&child, PropertyId::FillOpacity), value(&owner, PropertyId::FillOpacity));
    }

    #[test]
    fn css_fill_stroke_owner_context_defaults_and_failed_axis_binding_do_not_allocate() {
        let fonts = measured_paint_fonts();
        let context = paint_context(&fonts);
        let mut default = ComputedStyle::default();
        finalize_with_context(&mut default, &context).unwrap();
        assert!(default.rare.is_none());

        let prepared = prepare(PropertyId::StrokeWidth, "calc(1vi + 1cap)").unwrap();
        let mut style = ComputedStyle::default();
        apply_prepared(&mut style, &prepared);
        let before = style.clone();
        let mut missing = fonts;
        missing.current.cap = None;
        assert_eq!(finalize_with_context(&mut style, &paint_context(&missing)),
            Err(PaintContextError::MissingFontMetric(crate::types::FontRelativeUnit::Cap)));
        assert_eq!(style, before);
        assert!(Arc::ptr_eq(style.rare().fill_stroke.as_ref().unwrap(),
            before.rare().fill_stroke.as_ref().unwrap()));
        let mut invalid = context;
        invalid.query.inline = Some(f32::NAN);
        assert_eq!(finalize_with_context(&mut style, &invalid), Err(PaintContextError::InvalidContext));
        assert_eq!(style, before);
    }

    #[test]
    fn css_fill_stroke_owner_context_resize_reuses_immutable_prepared_source() {
        let mut rules = crate::css::parser::parse_stylesheet(
            ".paint { stroke-width: calc(10% + 1vi + 2vb + 1vmin + 1vmax) }").unwrap();
        rules[0].compile_declarations();
        let cached = rules.clone();
        assert!(rules[0].compiled_decls.shares_preparation(&cached[0].compiled_decls));
        let prepared = rules[0].compiled_decls.iter().find_map(|(id, value)| {
            if *id != PropertyId::StrokeWidth { return None; }
            let CssValue::PreparedPaint(value) = value else { panic!("expected prepared paint") };
            Some(value.clone())
        }).unwrap();
        let assignments = prepared.assignments.clone();
        let authored = assignments.to_vec();
        assert_eq!(prepared.viewport_axes(), 7);
        let fonts = measured_paint_fonts();
        for (viewport, axes, expected) in [
            ([800.0, 600.0], crate::types::ViewportAxes::Vertical, 46.0),
            ([1000.0, 400.0], crate::types::ViewportAxes::Vertical, 48.0),
            ([1000.0, 400.0], crate::types::ViewportAxes::Horizontal, 42.0),
        ] {
            let mut context = paint_context(&fonts);
            context.viewport = viewport;
            context.axes = axes;
            let mut style = ComputedStyle::default();
            apply_prepared(&mut style, &prepared);
            assert_eq!(style.rare().viewport_style_axes & 7, 7);
            finalize_with_context(&mut style, &context).unwrap();
            assert_eq!(first_paint_width(&style).resolve(90.0, 100.0, 30.0), expected);
            let shared = style.rare().fill_stroke.clone().unwrap();
            finalize_with_context(&mut style, &context).unwrap();
            assert!(Arc::ptr_eq(&shared, style.rare().fill_stroke.as_ref().unwrap()));
            assert_eq!(prepared.assignments.as_ref(), authored.as_slice());
            assert!(Arc::ptr_eq(&assignments, &prepared.assignments));
        }
    }

    // These are CSS storage/cascade tests, not evidence of rendered support.
    // Layered glyph/SVG paint, resource resolution, stroke geometry, animation,
    // complete shorthand readback, and unresolved draft semantics remain separate.
    #[test]
    fn css_fill_stroke_integration_defaults_and_inheritance_keep_rare_unallocated() {
        let parent = ComputedStyle::default();
        let mut child = ComputedStyle::default();
        assert!(parent.rare.is_none());
        assert!(child.rare.is_none());
        child.inherit_from(&parent);
        finalize(&mut child, &|_| panic!("default paint needs no length context"));
        assert!(child.rare.is_none());
        assert_eq!(child.svg_fill, parent.svg_fill);
        assert_eq!(child.svg_stroke, parent.svg_stroke);
        assert_eq!(child.rare().text_stroke_width, CssLength::Zero);
        for (id, expected) in [
            (PropertyId::FillColor, "currentcolor"),
            (PropertyId::StrokeColor, "rgba(0, 0, 0, 0)"),
            (PropertyId::StrokeWidth, "1px"),
            (PropertyId::FillOrigin, "match-parent"),
            (PropertyId::StrokeOrigin, "match-parent"),
        ] {
            let first = value(&child, id).unwrap();
            let second = value(&child, id).unwrap();
            assert!(matches!(first, std::borrow::Cow::Borrowed(_)));
            assert!(std::ptr::eq(first.as_ref(), second.as_ref()), "{id:?}");
            assert_eq!(serialize(&first, None, &crate::html::serializer::serialize_length, None), expected);
            assert!(child.rare.is_none(), "{id:?} readback allocated per-style storage");
        }
        for name in ["fill-color", "stroke-color", "fill-image", "stroke-image",
            "fill-origin", "stroke-origin", "fill-opacity", "stroke-opacity"] {
            let mut explicit = ComputedStyle::default();
            crate::css::apply_property(&mut explicit, name, "initial");
            let mask = provenance_mask(crate::css::properties::resolve(name));
            assert_eq!(explicit.rare().fill_stroke_provenance, mask, "{name}");
            assert!(explicit.rare().fill_stroke.is_none(), "defaults need no typed value entries");
            assert_eq!(explicit.rare.is_some(), mask != 0, "{name}");
        }
    }

    #[test]
    fn css_fill_stroke_provenance_defaults_transparency_and_geometry_are_independent() {
        for (name, source, expected) in [
            ("fill-color", "currentcolor", 0b0001), ("fill-image", "none", 0b0010),
            ("stroke-color", "transparent", 0b0100), ("stroke-image", "none", 0b1000),
            ("fill", "none", 0b0011), ("stroke", "none", 0b1100),
        ] {
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                let id = crate::css::properties::resolve(name);
                if compiled {
                    let parsed = crate::css::pre_parse_value(id, source);
                    crate::css::apply::apply_css_value(&mut style, id, &parsed);
                } else { crate::css::apply_property(&mut style, name, source); }
                assert_eq!(style.rare().fill_stroke_provenance, expected, "{name}, compiled={compiled}");
                assert_eq!(style.uses_unprefixed_fill(), expected & 0b0011 != 0);
                assert_eq!(style.uses_unprefixed_stroke(), expected & 0b1100 != 0);
                let mut child = ComputedStyle::default();
                child.inherit_from(&style);
                assert_eq!(child.rare().fill_stroke_provenance, expected, "{name} inherited");
                assert_eq!(child.local_inherited_properties, 0, "effective provenance is not local ownership");
            }
        }
        let mut geometry = ComputedStyle::default();
        for (name, source) in [
            ("fill-origin", "border-box"), ("fill-position", "10% 20%"),
            ("stroke-width", "2px"), ("stroke-align", "inset"), ("stroke-opacity", ".5"),
            ("paint-order", "stroke"), ("-webkit-text-fill-color", "red"),
            ("-webkit-text-stroke", "2px blue"),
        ] {
            crate::css::apply_property(&mut geometry, name, source);
            assert!(!geometry.uses_unprefixed_fill(), "{name}");
            assert!(!geometry.uses_unprefixed_stroke(), "{name}");
        }
        for (name, source) in [("fill-color", "none"), ("stroke-image", "url(#x),")] {
            crate::css::apply_property(&mut geometry, name, source);
            assert_eq!(geometry.rare().fill_stroke_provenance, 0, "{name}");
        }
    }

    #[test]
    fn css_fill_stroke_none_shorthand_keeps_html_transparent_color_readback() {
        let mut doc = crate::parse_html("<p id=t>Text</p>");
        let id = doc.get_element_by_id("t").unwrap();
        let transparent = "rgba(0, 0, 0, 0)";
        doc.set_style_property(id, "stroke", "none");
        assert_eq!(doc.get_style_property(id, "stroke").as_deref(), Some("none"));
        assert_eq!(doc.get_style_property(id, "stroke-color").as_deref(), Some(transparent));
        assert_eq!(doc.computed_style_property(id, "stroke-color"), transparent);
        doc.set_style_property(id, "stroke-color", "transparent");
        assert_eq!(doc.computed_style_property(id, "stroke-color"), transparent);
        doc.set_style_property(id, "fill", "none");
        assert_eq!(doc.get_style_property(id, "fill").as_deref(), Some("none"));
        assert_eq!(doc.get_style_property(id, "fill-color").as_deref(), Some(transparent));
        assert_eq!(doc.computed_style_property(id, "fill-color"), transparent);
        doc.set_style_property(id, "fill-color", "transparent");
        assert_eq!(doc.computed_style_property(id, "fill-color"), transparent);
    }

    #[test]
    fn css_fill_stroke_provenance_explicit_keywords_and_targeted_snapshot_copy() {
        for keyword in ["initial", "inherit", "unset"] {
            for compiled in [false, true] {
                for id in [PropertyId::FillColor, PropertyId::FillImage,
                    PropertyId::StrokeColor, PropertyId::StrokeImage] {
                    let mut style = ComputedStyle::default();
                    if compiled {
                        let value = crate::css::pre_parse_value(id, keyword);
                        crate::css::apply::apply_css_value(&mut style, id, &value);
                    } else { crate::css::apply_property(&mut style, property_def(id).unwrap().name, keyword); }
                    assert_eq!(style.rare().fill_stroke_provenance, provenance_mask(id),
                        "{id:?}: {keyword}, compiled={compiled}");
                }
            }
        }
        let untouched = ComputedStyle::default();
        let mut all_initial = ComputedStyle::default();
        crate::css::apply_property(&mut all_initial, "all", "initial");
        assert_eq!(all_initial.rare().fill_stroke_provenance, 0b1111);
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "fill-color", "currentcolor");
        crate::css::apply_property(&mut style, "fill-image", "none");
        crate::css::apply_property(&mut style, "stroke-color", "transparent");
        let selected = style.clone();
        copy(&mut style, &untouched, PropertyId::FillImage);
        assert_eq!(style.rare().fill_stroke_provenance, 0b0101, "image rollback must not clear color");
        copy(&mut style, &untouched, PropertyId::FillColor);
        assert!(!style.uses_unprefixed_fill());
        assert!(style.uses_unprefixed_stroke());
        copy(&mut style, &selected, PropertyId::FillImage);
        assert_eq!(style.rare().fill_stroke_provenance, 0b0110, "restore explicit none from snapshot");
    }

    #[test]
    fn css_fill_stroke_provenance_cascade_inheritance_layers_and_resets() {
        let html = r#"<style>
            @layer base, top;
            @layer base { #rolled { fill-image:none } }
            @layer top {
                #rolled { fill-color:transparent; fill-image:url(#paint); fill-image:revert-layer }
                #untouched { fill-color:red; fill-color:revert-layer }
            }
            #parent { fill-color:currentcolor; stroke-color:transparent }
            #geometry { stroke-width:3px; fill-origin:border-box }
            #explicit { fill-color:inherit; stroke-image:initial }
            #reset { fill-color:initial; stroke-color:unset }
            #initial { fill-color:red; fill-color:initial }
            #reverted { fill-image:none; fill-image:revert }
            </style><div id=parent><span id=child>x</span><span id=reset>x</span></div>
            <span id=geometry>x</span><span id=explicit>x</span><span id=initial>x</span>
            <span id=rolled>x</span><span id=untouched>x</span><span id=reverted>x</span>"#;
        for parallel in [false, true] {
            let mut doc = crate::parse_html(html);
            if parallel {
                let empty = std::collections::HashSet::new();
                crate::css::apply_cascade_parallel(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false, &empty, &empty, 0, "");
            } else {
                crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false);
            }
            for (id, expected) in [
                ("parent", 0b0101), ("child", 0b0101), ("reset", 0b0101),
                ("geometry", 0), ("explicit", 0b1001), ("initial", 0b0001),
                ("rolled", 0b0011), ("untouched", 0), ("reverted", 0),
            ] {
                let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
                assert_eq!(node.style.rare().fill_stroke_provenance, expected,
                    "{id}, parallel={parallel}");
            }
        }
    }

    #[test]
    fn css_fill_stroke_integration_invalid_overrides_preserve_raw_and_compiled_styles() {
        for compiled in [false, true] {
            let mut style = ComputedStyle::default();
            for (name, source) in [
                ("fill", "red"), ("stroke", "blue"), ("stroke-width", "3px"),
                ("fill-image", "url(#paint), none"), ("fill-origin", "border-box"),
                ("stroke-color", "red, currentcolor"), ("stroke-opacity", ".5"),
                ("-webkit-text-stroke", "2px black"), ("-webkit-text-fill-color", "white"),
            ] { crate::css::apply_property(&mut style, name, source); }
            let before = style.clone();
            for (name, source) in [
                ("fill", "red blue"), ("stroke", "none none"),
                ("fill-image", "url(#paint),"), ("fill-color", "red, blue"),
                ("fill-origin", "fill-box stroke-box"), ("stroke-width", "1px, -2px"),
                ("stroke-opacity", "10.%"), ("stroke-linejoin", "miter arcs"),
            ] {
                let id = crate::css::properties::resolve(name);
                assert!(!crate::css::parser::declaration_is_valid(name, source), "{name}: {source}");
                if compiled {
                    let parsed = crate::css::pre_parse_value(id, source);
                    crate::css::apply::apply_css_value(&mut style, id, &parsed);
                } else { crate::css::apply_property(&mut style, name, source); }
                assert_eq!(style, before, "{name}: {source}, compiled={compiled}");
            }
        }
    }

    #[test]
    fn css_fill_stroke_integration_feature_queries_do_not_advertise_unpainted_values() {
        for (name, source) in [
            ("fill-color", "red"), ("fill-image", "url(#paint)"),
            ("stroke-color", "blue"), ("stroke-align", "inset"),
            ("stroke-linecap", "round"), ("fill-opacity", ".5"),
            ("stroke-width", "1px, 2px"), ("fill", "url(#paint), red"),
        ] {
            let id = crate::css::properties::resolve(name);
            assert!(crate::css::parser::declaration_is_valid(name, source), "{name}: {source}");
            assert!(crate::css::supports::declaration_grammar(id, source), "{name}: {source}");
            assert!(!crate::css::supports::declaration_value(id, source), "{name}: {source}");
            assert!(!crate::css::parser::supports_declaration_matches(name, source), "{name}: {source}");
        }
        for name in ["fill-color", "stroke-image", "stroke-align"] {
            for source in ["initial", "inherit", "unset", "var(--paint)"] {
                assert!(crate::css::parser::declaration_is_valid(name, source), "{name}: {source}");
                assert!(!crate::css::parser::supports_declaration_matches(name, source), "{name}: {source}");
            }
        }
        for (name, source) in [
            ("fill", "red"), ("stroke", "url(#paint) blue"),
            ("stroke-width", "2"), ("stroke-dasharray", "2 3"),
            ("stroke-dashoffset", "-2"), ("-webkit-text-stroke", "2px blue"),
        ] {
            assert!(crate::css::parser::supports_declaration_matches(name, source), "{name}: {source}");
        }
    }

    #[test]
    fn css_fill_stroke_integration_stylesheet_preparation_shares_payloads_and_lists() {
        let mut rules = crate::css::parser::parse_stylesheet(
            ".paint { fill: url(#paint), red; stroke-width: 2px, 3%; }").unwrap();
        for rule in &mut rules { rule.compile_declarations(); }
        let cloned = rules.clone();
        let original = &rules[0].compiled_decls;
        let reused = &cloned[0].compiled_decls;
        assert!(original.shares_preparation(reused));
        let mut left = ComputedStyle::default();
        let mut right = ComputedStyle::default();
        for ((id, first), (other_id, second)) in original.iter().zip(reused.iter()) {
            assert_eq!(id, other_id);
            let (CssValue::PreparedPaint(first), CssValue::PreparedPaint(second)) = (first, second)
                else { panic!("paint declaration must be prepared once: {id:?}"); };
            assert!(Arc::ptr_eq(first, second), "{id:?}");
            assert!(Arc::ptr_eq(&first.assignments, &second.assignments), "{id:?}");
            apply_prepared(&mut left, first);
            apply_prepared(&mut right, second);
        }
        assert_eq!(left, right);
        let left_images = value(&left, PropertyId::FillImage).unwrap();
        let right_images = value(&right, PropertyId::FillImage).unwrap();
        let (Declaration::Images(_, left_images), Declaration::Images(_, right_images)) =
            (left_images.as_ref(), right_images.as_ref()) else { panic!("image lists"); };
        assert!(Arc::ptr_eq(left_images, right_images));
        let left_widths = value(&left, PropertyId::StrokeWidth).unwrap();
        let right_widths = value(&right, PropertyId::StrokeWidth).unwrap();
        let (Declaration::StrokeWidths(left_widths), Declaration::StrokeWidths(right_widths)) =
            (left_widths.as_ref(), right_widths.as_ref()) else { panic!("width lists"); };
        assert!(Arc::ptr_eq(left_widths, right_widths));
        let right_before = right.clone();
        let source_payload = left.rare().fill_stroke.as_ref().unwrap().clone();
        finalize(&mut left, &|_| panic!("absolute/percentage paint should not recompute"));
        assert!(Arc::ptr_eq(&source_payload, left.rare().fill_stroke.as_ref().unwrap()));
        crate::css::apply_property(&mut left, "fill-color", "blue");
        assert_eq!(right, right_before);
        assert_ne!(left.rare().fill_stroke, right.rare().fill_stroke);
    }

    #[test]
    fn css_fill_stroke_integration_cascade_inherits_computed_lengths_but_not_origins() {
        let html = r#"<style>
            #parent { color:red; font-size:20px; fill-color:blue;
                fill-origin:border-box; stroke-width:.1em; stroke-opacity:.5 }
            #child, #explicit, #reset { font-size:40px }
            #explicit { fill-origin:inherit; fill-color:inherit }
            #reset { fill-color:initial; stroke-width:initial; stroke-opacity:initial }
            </style><div id=parent><span id=child>x</span><span id=explicit>x</span>
            <span id=reset>x</span></div>"#;
        for parallel in [false, true] {
            let mut doc = crate::parse_html(html);
            if parallel {
                let empty = std::collections::HashSet::new();
                crate::css::apply_cascade_parallel(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false, &empty, &empty, 0, "");
            } else {
                crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false);
            }
            let node = |id| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
            for id in ["parent", "child", "explicit"] {
                assert_eq!(value(&node(id).style, PropertyId::StrokeWidth).unwrap().as_ref(),
                    &Declaration::StrokeWidths(Arc::from([CssLength::Px(2.0)])), "{id}, parallel={parallel}");
            }
            assert_eq!(value(&node("child").style, PropertyId::FillOrigin).unwrap().as_ref(),
                &Declaration::Origin(Target::Fill, Origin::MatchParent));
            assert_eq!(value(&node("explicit").style, PropertyId::FillOrigin).unwrap().as_ref(),
                &Declaration::Origin(Target::Fill, Origin::BorderBox));
            for id in [PropertyId::FillColor, PropertyId::StrokeWidth, PropertyId::StrokeOpacity] {
                assert_eq!(value(&node("reset").style, id).unwrap().as_ref(), initial(id).unwrap(), "{id:?}");
            }
            assert_eq!(node("child").style.rare().text_stroke_width, CssLength::Zero);
            assert_eq!(node("child").style.rare().text_fill_color, None);
        }
    }

    #[test]
    fn css_fill_stroke_integration_cssom_accepts_staged_longhands_and_preserves_invalid_setters() {
        let mut doc = crate::parse_html("<div id=a style='color:blue'></div>");
        let id = doc.get_element_by_id("a").unwrap();
        for (name, source, expected) in [
            ("fill-color", "red", "rgb(255, 0, 0)"),
            ("stroke-color", "currentcolor", "rgb(0, 0, 255)"),
            ("fill-origin", "border-box", "border-box"),
            ("stroke-opacity", "50%", "0.5"),
        ] {
            doc.set_style_property(id, name, source);
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some(source));
            assert_eq!(doc.computed_style_property(id, name), expected, "{name}");
        }
        for (name, source) in [
            ("fill-color", "red blue"), ("stroke-color", "none"),
            ("fill-origin", "border-box fill-box"), ("stroke-opacity", "10.%"),
        ] {
            let before = doc.get_attribute(id, "style");
            doc.set_style_property(id, name, source);
            assert_eq!(doc.get_attribute(id, "style"), before, "{name}: {source}");
        }
    }

    #[test]
    fn css_fill_stroke_defaults_and_prefixed_grammar_are_distinct() {
        let fill = parse_shorthand(Target::Fill, "red").unwrap();
        let stroke = parse_shorthand(Target::Stroke, "red").unwrap();
        assert_eq!(fill.origin, Origin::FillBox);
        assert_eq!(stroke.origin, Origin::StrokeBox);
        assert_eq!(Origin::parse("match-parent"), Some(Origin::MatchParent));
        assert_eq!(Target::Fill.initial_color(), PaintColor::CurrentColor);
        assert_eq!(Target::Stroke.initial_color(), PaintColor::Color(Color::TRANSPARENT));
        // The length is a paint position here, never a width component.
        let unprefixed = parse_shorthand(Target::Stroke, "2px red").unwrap();
        assert_eq!(unprefixed.layers[0].position.0, CssLength::Px(2.0));
        assert!(super::super::text_stroke::parse_stroke("2px red").is_some());
        assert!(parse("stroke-width", "10%, thin, calc(1px + 2%)").is_some());
        assert!(super::super::text_stroke::parse_width("10%").is_none());
        assert!(parse("fill-color", "none").is_none());
        assert!(parse("fill", "none").is_some());
        assert!(parse("-webkit-text-fill-color", "red").is_none());
        assert_eq!(scaled_viewport_size(100.0, 400.0), Some(200.0));
        assert_eq!(scaled_viewport_size(0.0, 400.0), Some(0.0));
        assert_eq!(scaled_viewport_size(f32::MAX, f32::MAX), Some(f32::MAX));
        assert!(scaled_viewport_size(f32::NAN, 400.0).is_none());
    }

    #[test]
    fn css_fill_stroke_paint_sources_and_fallback_layer_order() {
        assert_eq!(parse_source(r"ch\69 ld(2)"), Some(PaintSource::Child(2)));
        assert_eq!(parse_source("child"), Some(PaintSource::LastChild));
        assert_eq!(parse_source("url('#paint')"), Some(PaintSource::Url("#paint".into())));
        for invalid in ["child(0)", "child(-1)", "child(1.)", "child(2) junk", "url(#a) junk"] {
            assert!(parse_source(invalid).is_none(), "{invalid}");
        }
        let single = parse_shorthand(Target::Fill, "url(#paint) red").unwrap();
        let both = parse_shorthand(Target::Fill, "url(#paint), red").unwrap();
        assert_eq!(single.layers.len(), 1);
        assert_eq!(both.layers.len(), 2);
        assert_eq!(both.layers[1].source, PaintSource::None);
        assert!(!fill_uses_color(true));
        assert!(fill_uses_color(false));
        assert!(parse_shorthand(Target::Fill, "red, url(#paint)").is_none());
        let images = [PaintSource::Url("#top".into()), PaintSource::None];
        let colors = [PaintColor::CurrentColor];
        assert_eq!(stroke_layer(&images, &colors, 0),
            Some((Some(&images[0]), PaintColor::Color(Color::TRANSPARENT))));
        assert_eq!(stroke_layer(&images, &colors, 1),
            Some((Some(&images[1]), PaintColor::CurrentColor)));
        assert!(stroke_layer(&images, &colors, 2).is_none());
        assert_eq!(stroke_layer(&images[..1], &[PaintColor::CurrentColor; 2], 0),
            Some((None, PaintColor::CurrentColor)));
    }

    #[test]
    fn css_fill_stroke_checked_longhands_and_shorthand_are_atomic() {
        for (name, value) in [
            ("stroke-width", "1."), ("stroke-width", "10.%"),
            ("stroke-width", "1px, -2px"), ("stroke-width", "2"),
            ("stroke-miterlimit", ".5"), ("stroke-linejoin", "miter arcs"),
            ("stroke-linejoin", "bevel round"), ("stroke-dasharray", "2px -3px"),
            ("stroke-dash-corner", "10%"), ("stroke-dash-justify", "stretch compress"),
            ("stroke-dash-justify", "dashes dashes"), ("fill-color", "red, blue"),
            ("fill-image", "url(#x),"), ("stroke", "red blue"),
            ("fill", "none none"), ("fill", "left /"), ("fill", "/ cover"),
            ("fill", "left red top"), ("fill", "fixed"), ("fill", "red !important"),
        ] {
            assert!(parse(name, value).is_none(), "{name}: {value}");
        }
        for (name, value) in [
            ("fill-image", "child(2), linear-gradient(red, blue), none"),
            ("fill-origin", r"f\69 ll-box"), ("fill-position", "right 2px bottom 3px"),
            ("fill-size", "cover, 50% auto"), ("stroke-repeat", "repeat-x, round space"),
            ("stroke-width", "1e1px, .5em"), ("stroke-linejoin", "round arcs"),
            ("stroke-dasharray", "2px 3%, 4em"), ("stroke-dashoffset", "-2%"),
            ("stroke-dash-justify", "gaps stretch dashes"), ("fill-opacity", "calc(25% * 2)"),
            ("stroke", "url(#a) red left top / 20px 30px no-repeat stroke-box"),
        ] {
            assert!(parse(name, value).is_some(), "{name}: {value}");
        }
        let Declaration::StrokeWidths(widths) = parse("stroke-width", "10%").unwrap()
            else { panic!("width list"); };
        assert_eq!(widths.as_ref(), [CssLength::Percent(10.0)]);
        let Declaration::Colors(_, colors) = parse("fill-color", "currentColor").unwrap()
            else { panic!("fill color"); };
        assert_eq!(colors.as_ref(), [PaintColor::CurrentColor]);
    }
}
