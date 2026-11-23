//! Further CSS value types.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

static EMPTY_CUSTOM_PROPS: std::sync::LazyLock<std::sync::Arc<crate::types::var_map::VarMap>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(crate::types::var_map::VarMap::new()));

// ─── New CSS types ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnFill {
    Auto,
    #[default]
    Balance,
    BalanceAll,
}

impl ColumnFill {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match crate::css::syntax::keyword_token(value)?.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "balance" => Some(Self::Balance),
            "balance-all" => Some(Self::BalanceAll),
            _ => None,
        }
    }

    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Balance => "balance",
            Self::BalanceAll => "balance-all",
        }
    }
}

/// `column-wrap` (css-multicol-2 §4.2): whether overflow columns continue
/// in a new row of columns below (`wrap`) or beside the last (`nowrap`).
/// `auto` wraps exactly when `column-height` is not `auto`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnWrap {
    #[default]
    Auto,
    Nowrap,
    Wrap,
}

impl ColumnWrap {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match crate::css::syntax::keyword_token(value)?.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "nowrap" => Some(Self::Nowrap),
            "wrap" => Some(Self::Wrap),
            _ => None,
        }
    }

    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Nowrap => "nowrap",
            Self::Wrap => "wrap",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CssQuotes {
    #[default]
    Auto,
    None,
    MatchParent,
    Pairs(std::sync::Arc<[String]>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CssContentImage {
    /// The URL, or the gradient's source text when `gradient` is set.
    pub url: std::sync::Arc<str>,
    pub gradient: bool,
    /// The chosen `image-set()` option's resolution in dppx, as `f32` bits
    /// (1.0 for a plain URL): css-images-4 §5.1 divides the image's natural
    /// dimensions by it.
    pub resolution_bits: u32,
}

impl CssContentImage {
    pub fn resolution(&self) -> f32 {
        let resolution = f32::from_bits(self.resolution_bits);
        if resolution.is_finite() && resolution > 0.0 { resolution } else { 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CssContentValue {
    pub source: std::sync::Arc<str>,
    pub image: Option<CssContentImage>,
}

// Preserve the footprint of the previous optional owned-pair representation.
const _: () = assert!(std::mem::size_of::<CssQuotes>()
    <= std::mem::size_of::<Option<Vec<String>>>());

impl CssQuotes {
    pub(crate) fn is_auto(&self) -> bool { matches!(self, Self::Auto) }

    pub(crate) fn pairs(&self) -> Option<&[String]> {
        match self {
            Self::Auto | Self::MatchParent => None,
            Self::None => Some(&[]),
            Self::Pairs(pairs) => Some(pairs),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliderOrientation {
    #[default]
    Auto,
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
}

impl SliderOrientation {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "left-to-right" => Some(Self::LeftToRight),
            "right-to-left" => Some(Self::RightToLeft),
            "top-to-bottom" => Some(Self::TopToBottom),
            "bottom-to-top" => Some(Self::BottomToTop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::LeftToRight => "left-to-right",
            Self::RightToLeft => "right-to-left",
            Self::TopToBottom => "top-to-bottom",
            Self::BottomToTop => "bottom-to-top",
        }
    }

    /// Returns (vertical, reversed), shared by native paint and pointer input.
    pub fn axes(self, vertical_writing: bool, direction: Direction) -> (bool, bool) {
        match self {
            Self::Auto => (vertical_writing, direction == Direction::RTL),
            Self::LeftToRight => (false, false),
            Self::RightToLeft => (false, true),
            Self::TopToBottom => (true, false),
            Self::BottomToTop => (true, true),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UserSelect {
    Auto,
    None,
    Text,
    All,
    Contain,
}
impl Default for UserSelect {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    None,
    Both,
    Horizontal,
    Vertical,
    Block,
    Inline,
}
impl Resize {
    /// The grip square in the bottom corner beside the block-axis
    /// scrollbar: bottom-left only for a horizontal `rtl` box
    /// (`ComputedStyle::vertical_scrollbar_on_left`); Chrome 155 keeps it
    /// bottom-right in every vertical writing mode, either direction.
    pub(crate) fn grip_rect(self, rect: Rect, on_left: bool) -> Rect {
        let size = CSS_RESIZE_GRIP_PX.min(rect.w).min(rect.h).max(0.0);
        let x = if on_left {
            rect.x
        } else {
            rect.x + rect.w - size
        };
        Rect::new(x, rect.y + rect.h - size, size, size)
    }

    pub fn axes(self, writing_mode: WritingMode) -> (bool, bool) {
        let vertical_writing = writing_mode != WritingMode::HorizontalTB;
        match self {
            Self::None => (false, false),
            Self::Both => (true, true),
            Self::Horizontal => (true, false),
            Self::Vertical => (false, true),
            Self::Block => (vertical_writing, !vertical_writing),
            Self::Inline => (!vertical_writing, vertical_writing),
        }
    }
}
impl Default for Resize {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundClip {
    BorderBox,
    PaddingBox,
    ContentBox,
    Text,
    /// css-backgrounds-4 `background-clip: border-area`: the area the
    /// border paints (the border box minus the padding box).
    BorderArea,
    /// `border-area text` (css-backgrounds-4 `[border-area || text]`): the
    /// union of the border area and the text.
    BorderAreaText,
}
impl Default for BackgroundClip {
    fn default() -> Self {
        Self::BorderBox
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundAttachment {
    Scroll,
    Fixed,
    Local,
}
impl Default for BackgroundAttachment {
    fn default() -> Self {
        Self::Scroll
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollBehavior {
    Auto,
    Smooth,
}
impl Default for ScrollBehavior {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextDecorationStyle {
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}
impl Default for TextDecorationStyle {
    fn default() -> Self {
        Self::Solid
    }
}

/// Scroll-container axis for `scroll-snap-type`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ScrollSnapAxis {
    #[default]
    None,
    X,
    Y,
    Both,
    Block,
    Inline,
}

/// Combined snap-type carrying both axis and strictness.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct ScrollSnapType {
    pub axis: ScrollSnapAxis,
    /// `true` = mandatory (always snap), `false` = proximity (snap only when close).
    pub mandatory: bool,
}

impl ScrollSnapType {
    pub fn none() -> Self {
        Self {
            axis: ScrollSnapAxis::None,
            mandatory: false,
        }
    }
    pub fn snaps_y(self, writing_mode: WritingMode) -> bool {
        let vertical = !matches!(writing_mode, WritingMode::HorizontalTB);
        matches!(self.axis, ScrollSnapAxis::Y | ScrollSnapAxis::Both)
            || matches!(self.axis, ScrollSnapAxis::Block) && !vertical
            || matches!(self.axis, ScrollSnapAxis::Inline) && vertical
    }
    pub fn snaps_x(self, writing_mode: WritingMode) -> bool {
        let vertical = !matches!(writing_mode, WritingMode::HorizontalTB);
        matches!(self.axis, ScrollSnapAxis::X | ScrollSnapAxis::Both)
            || matches!(self.axis, ScrollSnapAxis::Block) && vertical
            || matches!(self.axis, ScrollSnapAxis::Inline) && !vertical
    }
    pub fn is_enabled(self) -> bool {
        self.axis != ScrollSnapAxis::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ScrollSnapAlign(u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScrollSnapAlignValue {
    None,
    Start,
    End,
    Center,
}

#[allow(non_upper_case_globals)]
impl ScrollSnapAlign {
    pub const None: Self = Self::two(ScrollSnapAlignValue::None, ScrollSnapAlignValue::None);
    pub const Start: Self = Self::two(ScrollSnapAlignValue::Start, ScrollSnapAlignValue::Start);
    pub const End: Self = Self::two(ScrollSnapAlignValue::End, ScrollSnapAlignValue::End);
    pub const Center: Self = Self::two(ScrollSnapAlignValue::Center, ScrollSnapAlignValue::Center);

    pub const fn two(block: ScrollSnapAlignValue, inline: ScrollSnapAlignValue) -> Self {
        Self((block as u8) | ((inline as u8) << 2))
    }

    fn value(bits: u8) -> ScrollSnapAlignValue {
        match bits & 3 {
            1 => ScrollSnapAlignValue::Start,
            2 => ScrollSnapAlignValue::End,
            3 => ScrollSnapAlignValue::Center,
            _ => ScrollSnapAlignValue::None,
        }
    }

    pub fn block(self) -> ScrollSnapAlignValue {
        Self::value(self.0)
    }

    pub fn inline(self) -> ScrollSnapAlignValue {
        Self::value(self.0 >> 2)
    }
}

/// Controls scroll chaining when a scroll container reaches its boundary.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum OverscrollBehavior {
    /// Default: propagate scroll to the parent scroll container.
    #[default]
    Auto,
    /// Don't chain — swallow the scroll delta at the boundary.
    Contain,
    /// Same as Contain for chaining (no bounce effects either).
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// compositing-2 `plus-lighter`: premultiplied add, clamped at 1
    /// (Porter-Duff `plus`).
    PlusLighter,
}
impl Default for MixBlendMode {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnicodeBidi {
    Normal,
    Embed,
    Override,
    Isolate,
    IsolateOverride,
    Plaintext,
}
impl Default for UnicodeBidi {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CSSCursor {
    Auto,
    Default,
    Pointer,
    Text,
    Move,
    Crosshair,
    Wait,
    Help,
    NotAllowed,
    Grab,
    Grabbing,
    Copy,
    Cell,
    ContextMenu,
    AllScroll,
    ZoomIn,
    ZoomOut,
    ColResize,
    RowResize,
    NResize,
    EResize,
    SResize,
    WResize,
    NEResize,
    NWResize,
    SEResize,
    SWResize,
    None,
}
impl Default for CSSCursor {
    fn default() -> Self {
        Self::Auto
    }
}

/// The kind of fragmentation context a flow breaks into (css-break-3 §2):
/// multicol columns, or pages of paged media.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FragmentKind {
    #[default]
    Column,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// `break-before`/`break-after` — css-break-3 §3.
///
/// `Column` is its own value, NOT a synonym for `Always`: `always` breaks at
/// the nearest fragmentation boundary of any kind, while `column` breaks only
/// a column. Both force a column break inside a multicol container, which is
/// the only fragmentation this engine performs.
pub enum BreakValue {
    Auto,
    Always,
    Avoid,
    Left,
    Right,
    Column,
    Page,
    All,
    Recto,
    Verso,
    AvoidPage,
    AvoidColumn,
    Region,
    AvoidRegion,
}
impl BreakValue {
    pub(crate) fn forces_column(self) -> bool {
        matches!(self, Self::Column | Self::Always | Self::All)
    }

    /// `avoid` and `avoid-column` (css-break-3 §3.1) inside a multicol.
    pub(crate) fn avoids_column(self) -> bool {
        matches!(self, Self::Avoid | Self::AvoidColumn)
    }

    /// Whether this value forces a break in a fragmentation context of
    /// `kind` (css-break-3 §3.1): `always` and `all` break any innermost
    /// context; `page`, `left`, `right`, `recto` and `verso` break pages.
    pub(crate) fn forces(self, kind: FragmentKind) -> bool {
        match kind {
            FragmentKind::Column => self.forces_column(),
            FragmentKind::Page => matches!(self, Self::Always | Self::All | Self::Page | Self::Left
                | Self::Right | Self::Recto | Self::Verso),
        }
    }

    /// Physical side requested by a forced page break (CSS Break 3 §3.1).
    pub(crate) fn required_page_left(self, right_to_left: bool) -> Option<bool> {
        match self {
            Self::Left => Some(true),
            Self::Right => Some(false),
            Self::Recto => Some(right_to_left),
            Self::Verso => Some(!right_to_left),
            _ => None,
        }
    }

    /// Whether this value avoids a break in a context of `kind`.
    pub(crate) fn avoids(self, kind: FragmentKind) -> bool {
        match kind {
            FragmentKind::Column => self.avoids_column(),
            FragmentKind::Page => matches!(self, Self::Avoid | Self::AvoidPage),
        }
    }

    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto", Self::Always => "always", Self::Avoid => "avoid",
            Self::Left => "left", Self::Right => "right", Self::Column => "column",
            Self::Page => "page", Self::All => "all", Self::Recto => "recto",
            Self::Verso => "verso", Self::AvoidPage => "avoid-page",
            Self::AvoidColumn => "avoid-column", Self::Region => "region",
            Self::AvoidRegion => "avoid-region",
        }
    }

    pub(crate) fn as_legacy_css_str(self) -> &'static str {
        match self {
            Self::Page => "always",
            Self::Auto | Self::Avoid | Self::Left | Self::Right => self.as_css_str(),
            _ => "",
        }
    }
}
impl Default for BreakValue {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BreakInside {
    Auto,
    Avoid,
    AvoidPage,
    AvoidColumn,
    AvoidRegion,
}
impl BreakInside {
    pub(crate) fn avoids_column(self) -> bool {
        matches!(self, Self::Avoid | Self::AvoidColumn)
    }

    /// Whether this value avoids breaks inside the box in a context of `kind`.
    pub(crate) fn avoids(self, kind: FragmentKind) -> bool {
        match kind {
            FragmentKind::Column => self.avoids_column(),
            FragmentKind::Page => matches!(self, Self::Avoid | Self::AvoidPage),
        }
    }

    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto", Self::Avoid => "avoid", Self::AvoidPage => "avoid-page",
            Self::AvoidColumn => "avoid-column", Self::AvoidRegion => "avoid-region",
        }
    }

    pub(crate) fn as_legacy_css_str(self) -> &'static str {
        match self { Self::Auto | Self::Avoid => self.as_css_str(), _ => "" }
    }
}
impl Default for BreakInside {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WritingMode {
    HorizontalTB,
    VerticalRL,
    VerticalLR,
    SidewaysRL,
    SidewaysLR,
}
impl Default for WritingMode {
    fn default() -> Self {
        Self::HorizontalTB
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextOrientation {
    Mixed,
    Upright,
    Sideways,
}
impl Default for TextOrientation {
    fn default() -> Self {
        Self::Mixed
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CaptionSide {
    Top,
    Bottom,
}
impl CaptionSide {
    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }
}
impl Default for CaptionSide {
    fn default() -> Self {
        Self::Top
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hyphens {
    None,
    Manual,
    Auto,
}
impl Default for Hyphens {
    fn default() -> Self {
        Self::Manual
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvents {
    Auto,
    None,
    VisiblePainted,
    VisibleFill,
    VisibleStroke,
    Visible,
    Painted,
    Fill,
    Stroke,
    All,
    BoundingBox,
}
impl PointerEvents {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let keyword = crate::css::syntax::keyword_token(value)?;
        [Self::Auto, Self::None, Self::VisiblePainted, Self::VisibleFill, Self::VisibleStroke,
            Self::Visible, Self::Painted, Self::Fill, Self::Stroke, Self::All, Self::BoundingBox]
            .into_iter().find(|value| keyword.eq_ignore_ascii_case(value.css_keyword()))
    }

    pub(crate) fn css_keyword(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::VisiblePainted => "visiblepainted",
            Self::VisibleFill => "visiblefill",
            Self::VisibleStroke => "visiblestroke",
            Self::Visible => "visible",
            Self::Painted => "painted",
            Self::Fill => "fill",
            Self::Stroke => "stroke",
            Self::All => "all",
            Self::BoundingBox => "bounding-box",
        }
    }
}

impl Default for PointerEvents {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContainerType {
    Normal,
    Size,
    InlineSize,
}
impl Default for ContainerType {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipPath {
    pub kind: ClipPathKind,
    pub reference_box: ClipPathBox,
    // inset(top right bottom left)
    pub inset_top: CssLength,
    pub inset_right: CssLength,
    pub inset_bottom: CssLength,
    pub inset_left: CssLength,
    // circle(r at cx cy) / ellipse(rx ry at cx cy)
    pub circle_radius: ShapeRadius,
    pub ellipse_rx: ShapeRadius,
    pub ellipse_ry: ShapeRadius,
    pub center_x: CssLength,
    pub center_y: CssLength,
    // polygon points
    pub points: Vec<(CssLength, CssLength)>,
    pub polygon_even_odd: bool,
    pub polygon_round: Option<CssLength>,
    /// css-shapes-2 `shape()` commands, starting with the `from` move. A
    /// non-empty list replaces `points`; the outline flattens it per box.
    pub shape: Vec<ShapeCommand>,
    /// The authored declaration, which the paint geometry cannot round-trip
    /// (omitted `at`, geometry-box keyword, `path()` letters); serialized by
    /// `css::clip_path_value`. `None` for `none`.
    pub source: Option<std::sync::Arc<str>>,
}

/// What a `shape()` relative control point is measured from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeAnchor {
    Start,
    End,
    Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeControl {
    pub x: CssLength,
    pub y: CssLength,
    pub anchor: ShapeAnchor,
}

/// One css-shapes-2 `<shape-command>`; `by` marks an end point relative to
/// the current point instead of the reference box origin.
#[derive(Clone, Debug, PartialEq)]
pub enum ShapeCommand {
    Move { by: bool, x: CssLength, y: CssLength },
    Line { by: bool, x: CssLength, y: CssLength },
    HLine { by: bool, x: CssLength },
    VLine { by: bool, y: CssLength },
    Curve { by: bool, x: CssLength, y: CssLength, c1: ShapeControl, c2: Option<ShapeControl> },
    Smooth { by: bool, x: CssLength, y: CssLength, c: Option<ShapeControl> },
    Arc {
        by: bool,
        x: CssLength,
        y: CssLength,
        rx: CssLength,
        ry: Option<CssLength>,
        cw: bool,
        large: bool,
        rotate_deg: f32,
    },
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ShapeRadius {
    #[default]
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    Length(CssLength),
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ClipPathBox {
    Margin,
    #[default]
    Border,
    Padding,
    Content,
}

/// Flattens css-shapes-2 `shape()` commands into one polygon. Later subpaths
/// close and bridge out of and back to the first subpath's start, so the
/// bridge edges cancel under both fill rules.
thread_local! {
    static SHAPE_VIEWPORT: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0.0, 0.0)) };
    static SHAPE_FONTS: std::cell::Cell<FontRelativeMetrics> = std::cell::Cell::new(FontRelativeMetrics::default());
}

/// The viewport that `vw`/`vh` in basic shapes (`clip-path`) resolve
/// against; painters set it before resolving shapes (WPT `clip-path-polygon-013`).
pub(crate) fn set_shape_viewport(width: f32, height: f32) {
    SHAPE_VIEWPORT.with(|viewport| viewport.set((width, height)));
}

/// The font metrics `ex`/`ch`/`cap`/`ic`/`lh` in the next shapes resolve
/// against (the clipped element's first available font).
pub(crate) fn set_shape_fonts(metrics: FontRelativeMetrics) {
    SHAPE_FONTS.with(|fonts| fonts.set(metrics));
}

fn shape_viewport() -> (f32, f32) { SHAPE_VIEWPORT.with(std::cell::Cell::get) }

/// A shape length resolved with the painter's viewport and font metrics.
fn shape_length(length: &CssLength, font_px: f32, basis: f32, root_font_px: f32) -> f32 {
    let (width, height) = shape_viewport();
    let fonts = SHAPE_FONTS.with(std::cell::Cell::get);
    length.resolve_font_query_vp(font_px, basis, root_font_px, width, height,
        QueryContainerSizes::default(), &fonts)
}

/// One resolved `shape()` segment, in px relative to the reference box.
#[derive(Clone, Copy)]
enum ShapeSegment {
    Move((f32, f32)),
    Line((f32, f32)),
    Quad((f32, f32), (f32, f32)),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
    /// An SVG-style arc from the current point: radii, x-axis rotation in
    /// degrees, large-arc and clockwise (positive-angle) flags, end point.
    Arc { rx: f32, ry: f32, rotate_deg: f32, large: bool, cw: bool, end: (f32, f32) },
    Close,
}

/// Resolves css-shapes-2 `shape()` commands (end points, anchored control
/// points, `smooth` reflections, arc radii) into segments for `emit`. The
/// polygon ([`shape_outline`]) and the curve path ([`shape_path`]) both read
/// this walk, so they cannot disagree on where a command goes.
fn walk_shape(
    commands: &[ShapeCommand],
    reference: Rect,
    font_px: f32,
    root_font_px: f32,
    emit: &mut dyn FnMut(ShapeSegment),
) {
    let (w, h) = (reference.w, reference.h);
    let x_of = |length: &CssLength| shape_length(&length, font_px, w, root_font_px);
    let y_of = |length: &CssLength| shape_length(&length, font_px, h, root_font_px);
    let end_point = |by: bool, x: &CssLength, y: &CssLength, current: (f32, f32)| {
        let point = (x_of(x), y_of(y));
        if by { (current.0 + point.0, current.1 + point.1) } else { point }
    };
    let control = |c: &ShapeControl, start: (f32, f32), end: (f32, f32)| {
        let base = match c.anchor {
            ShapeAnchor::Start => start,
            ShapeAnchor::End => end,
            ShapeAnchor::Origin => (0.0, 0.0),
        };
        (base.0 + x_of(&c.x), base.1 + y_of(&c.y))
    };
    let mut current = (0.0f32, 0.0f32);
    let mut subpath_start = current;
    let mut last_control: Option<(f32, f32)> = None;
    for command in commands {
        let mut next_control = None;
        match command {
            ShapeCommand::Move { by, x, y } => {
                current = end_point(*by, x, y, current);
                subpath_start = current;
                emit(ShapeSegment::Move(current));
            }
            ShapeCommand::Line { by, x, y } => {
                current = end_point(*by, x, y, current);
                emit(ShapeSegment::Line(current));
            }
            ShapeCommand::HLine { by, x } => {
                current.0 = if *by { current.0 + x_of(x) } else { x_of(x) };
                emit(ShapeSegment::Line(current));
            }
            ShapeCommand::VLine { by, y } => {
                current.1 = if *by { current.1 + y_of(y) } else { y_of(y) };
                emit(ShapeSegment::Line(current));
            }
            ShapeCommand::Curve { by, x, y, c2, .. } | ShapeCommand::Smooth { by, x, y, c: c2 } => {
                let end = end_point(*by, x, y, current);
                // Smooth reflects the previous curve's last control point.
                let first = match command {
                    ShapeCommand::Curve { c1, .. } => control(c1, current, end),
                    _ => last_control
                        .map_or(current, |c| (2.0 * current.0 - c.0, 2.0 * current.1 - c.1)),
                };
                let second = c2.as_ref().map(|c| control(c, current, end));
                emit(match second {
                    Some(second) => ShapeSegment::Cubic(first, second, end),
                    None => ShapeSegment::Quad(first, end),
                });
                next_control = Some(second.unwrap_or(first));
                current = end;
            }
            ShapeCommand::Arc { by, x, y, rx, ry, cw, large, rotate_deg } => {
                let end = end_point(*by, x, y, current);
                // One radius resolves against the normalized diagonal.
                let (rx, ry) = match ry {
                    Some(ry) => (x_of(rx).abs(), y_of(ry).abs()),
                    None => {
                        let r = shape_length(&rx, font_px, ((w * w + h * h) * 0.5).sqrt(), root_font_px).abs();
                        (r, r)
                    }
                };
                let start = current;
                current = end;
                if rx <= f32::EPSILON || ry <= f32::EPSILON || start == end
                    || !rx.is_finite() || !ry.is_finite() {
                    emit(ShapeSegment::Line(end));
                } else {
                    emit(ShapeSegment::Arc { rx, ry, rotate_deg: *rotate_deg, large: *large, cw: *cw, end });
                }
            }
            ShapeCommand::Close => {
                current = subpath_start;
                emit(ShapeSegment::Close);
            }
        }
        last_control = next_control;
    }
}

fn shape_outline(
    commands: &[ShapeCommand],
    reference: Rect,
    font_px: f32,
    root_font_px: f32,
) -> Vec<(f32, f32)> {
    // Chords cut inside curves; a quarter pixel visibly thinned antialiased
    // edges against the same curve drawn as a path (WPT `clip-path-shape-00x`).
    const MAX_CHORD_ERROR_PX: f32 = 0.05;
    let curve_steps = |points: &[(f32, f32)]| {
        let length: f32 = points.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).sum();
        (length / (8.0 * MAX_CHORD_ERROR_PX)).sqrt().ceil().clamp(1.0, 256.0) as usize
    };
    let mut out = Vec::new();
    let mut current = (0.0f32, 0.0f32);
    let mut subpath_start = current;
    let mut first_start = None;
    let mut subpaths = 0usize;
    walk_shape(commands, reference, font_px, root_font_px, &mut |segment| match segment {
        ShapeSegment::Move(point) => {
            if let Some(first) = first_start {
                out.push(subpath_start);
                if subpath_start != first {
                    out.push(first);
                }
            }
            out.push(point);
            first_start.get_or_insert(point);
            subpaths += 1;
            subpath_start = point;
            current = point;
        }
        ShapeSegment::Line(point) => {
            current = point;
            out.push(point);
        }
        ShapeSegment::Quad(first, end) | ShapeSegment::Cubic(first, _, end) => {
            let second = match segment { ShapeSegment::Cubic(_, second, _) => Some(second), _ => None };
            let points: Vec<_> = match second {
                Some(second) => vec![current, first, second, end],
                None => vec![current, first, end],
            };
            let steps = curve_steps(&points);
            for step in 1..=steps {
                let t = step as f32 / steps as f32;
                let u = 1.0 - t;
                out.push(if step == steps {
                    end
                } else if let Some(second) = second {
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    (a * current.0 + b * first.0 + c * second.0 + d * end.0,
                        a * current.1 + b * first.1 + c * second.1 + d * end.1)
                } else {
                    let (a, b, c) = (u * u, 2.0 * u * t, t * t);
                    (a * current.0 + b * first.0 + c * end.0, a * current.1 + b * first.1 + c * end.1)
                });
            }
            current = end;
        }
        ShapeSegment::Arc { rx, ry, rotate_deg, large, cw, end } => {
            let (mut rx, mut ry) = (rx, ry);
            let start = current;
            current = end;
            // SVG 2 Appendix B.2.4 endpoint-to-center conversion.
            let (sin, cos) = rotate_deg.to_radians().sin_cos();
            let (dx, dy) = ((start.0 - end.0) * 0.5, (start.1 - end.1) * 0.5);
            let x1 = cos * dx + sin * dy;
            let y1 = -sin * dx + cos * dy;
            let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
            if lambda > 1.0 {
                rx *= lambda.sqrt();
                ry *= lambda.sqrt();
            }
            let numerator = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
            let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1;
            let sign = if large == cw { -1.0 } else { 1.0 };
            let coefficient = sign * (numerator / denominator).sqrt();
            let (cxp, cyp) = (coefficient * rx * y1 / ry, -coefficient * ry * x1 / rx);
            let cx = cos * cxp - sin * cyp + (start.0 + end.0) * 0.5;
            let cy = sin * cxp + cos * cyp + (start.1 + end.1) * 0.5;
            let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
            let (ux, uy) = ((x1 - cxp) / rx, (y1 - cyp) / ry);
            let theta = angle(1.0, 0.0, ux, uy);
            let mut delta = angle(ux, uy, (-x1 - cxp) / rx, (-y1 - cyp) / ry);
            if !cw && delta > 0.0 {
                delta -= std::f32::consts::TAU;
            } else if cw && delta < 0.0 {
                delta += std::f32::consts::TAU;
            }
            let radius = rx.max(ry);
            let step = 2.0 * (1.0 - (MAX_CHORD_ERROR_PX / radius).min(1.0)).acos();
            let steps = (delta.abs() / step.max(1e-3)).ceil().clamp(1.0, 256.0) as usize;
            for index in 1..=steps {
                if index == steps {
                    out.push(end);
                    break;
                }
                let (st, ct) = (theta + delta * index as f32 / steps as f32).sin_cos();
                out.push((cx + rx * cos * ct - ry * sin * st, cy + rx * sin * ct + ry * cos * st));
            }
        }
        ShapeSegment::Close => {
            current = subpath_start;
            out.push(current);
        }
    });
    if subpaths > 1 {
        out.push(subpath_start);
    }
    out.into_iter().map(|(x, y)| (reference.x + x, reference.y + y)).collect()
}

/// `shape()` as a path that keeps its curves: quadratic and cubic segments
/// as they are and arcs through the SVG path parser's arc conversion (the
/// one an SVG `<path>` with the same `A` command uses), so a stroke along it
/// joins where true curves meet rather than where chords do
/// (css-borders-4 `border-shape`; WPT `border-shape-shape-arc-miter-limit`).
pub(crate) fn shape_path(
    commands: &[ShapeCommand],
    reference: Rect,
    font_px: f32,
    root_font_px: f32,
) -> Option<tiny_skia::Path> {
    use std::fmt::Write;
    let (ox, oy) = (reference.x, reference.y);
    let mut data = String::new();
    walk_shape(commands, reference, font_px, root_font_px, &mut |segment| {
        let _ = match segment {
            ShapeSegment::Move(p) => write!(data, "M{} {} ", p.0 + ox, p.1 + oy),
            ShapeSegment::Line(p) => write!(data, "L{} {} ", p.0 + ox, p.1 + oy),
            ShapeSegment::Quad(c, p) => write!(data, "Q{} {} {} {} ", c.0 + ox, c.1 + oy, p.0 + ox, p.1 + oy),
            ShapeSegment::Cubic(a, b, p) => write!(data, "C{} {} {} {} {} {} ", a.0 + ox, a.1 + oy,
                b.0 + ox, b.1 + oy, p.0 + ox, p.1 + oy),
            ShapeSegment::Arc { rx, ry, rotate_deg, large, cw, end } => write!(data, "A{rx} {ry} {rotate_deg} {} {} {} {} ",
                u8::from(large), u8::from(cw), end.0 + ox, end.1 + oy),
            ShapeSegment::Close => write!(data, "Z "),
        };
    });
    crate::svg::path::parse_path_data(data.trim_end())
}

impl ClipPath {
    /// Any `clip-path` other than `none`. A `url()` reference keeps `kind`
    /// at `None` and only its `source`, so testing `kind` alone misses it
    /// (css-masking-1 §5.1: every value but `none` makes a stacking context).
    pub fn is_set(&self) -> bool {
        self.kind != ClipPathKind::None || self.source.is_some()
    }

    pub fn polygon_outline(
        &self,
        reference: Rect,
        font_px: f32,
        root_font_px: f32,
    ) -> Vec<(f32, f32)> {
        if !self.shape.is_empty() {
            return shape_outline(&self.shape, reference, font_px, root_font_px);
        }
        let vertices: Vec<_> = self
            .points
            .iter()
            .map(|(x, y)| {
                (
                    reference.x + shape_length(&x, font_px, reference.w, root_font_px),
                    reference.y + shape_length(&y, font_px, reference.h, root_font_px),
                )
            })
            .collect();
        let Some(radius) = self.polygon_round.as_ref() else {
            return vertices;
        };
        let radius = shape_length(&radius, font_px, reference.w, root_font_px);
        if vertices.len() < 3 || !radius.is_finite() || radius <= 0.0 {
            return vertices;
        }

        // A bounded chord error keeps the same contour in paint and hit testing.
        // The chords sit inside the arc; at 0.25px edge pixels lost a quarter
        // of their coverage against a `border-radius` curve (WPT
        // `clip-path-polygon-014`), so the bound is a twentieth of a pixel.
        const MAX_CHORD_ERROR_PX: f32 = 0.05;
        const MAX_ARC_STEPS: usize = 128;
        let mut outline = Vec::with_capacity(vertices.len() * 8);
        for index in 0..vertices.len() {
            let previous = vertices[(index + vertices.len() - 1) % vertices.len()];
            let vertex = vertices[index];
            let next = vertices[(index + 1) % vertices.len()];
            let incoming = (previous.0 - vertex.0, previous.1 - vertex.1);
            let outgoing = (next.0 - vertex.0, next.1 - vertex.1);
            let incoming_len = incoming.0.hypot(incoming.1);
            let outgoing_len = outgoing.0.hypot(outgoing.1);
            if incoming_len <= f32::EPSILON || outgoing_len <= f32::EPSILON {
                outline.push(vertex);
                continue;
            }
            let a = (incoming.0 / incoming_len, incoming.1 / incoming_len);
            let b = (outgoing.0 / outgoing_len, outgoing.1 / outgoing_len);
            let angle = (a.0 * b.0 + a.1 * b.1).clamp(-1.0, 1.0).acos();
            if angle <= 1e-4 || std::f32::consts::PI - angle <= 1e-4 {
                outline.push(vertex);
                continue;
            }
            let half_tangent = (angle * 0.5).tan();
            let distance = (radius / half_tangent).min(incoming_len.min(outgoing_len) * 0.5);
            let effective_radius = distance * half_tangent;
            let turn = std::f32::consts::PI - angle;
            let handle = (4.0 / 3.0) * effective_radius * (turn * 0.25).tan();
            let start = (vertex.0 + a.0 * distance, vertex.1 + a.1 * distance);
            let end = (vertex.0 + b.0 * distance, vertex.1 + b.1 * distance);
            let control_a = (start.0 - a.0 * handle, start.1 - a.1 * handle);
            let control_b = (end.0 - b.0 * handle, end.1 - b.1 * handle);
            let step_angle = 2.0
                * (1.0 - MAX_CHORD_ERROR_PX / effective_radius)
                    .clamp(-1.0, 1.0)
                    .acos();
            let steps = if step_angle > 0.0 {
                (turn / step_angle).ceil() as usize
            } else {
                MAX_ARC_STEPS
            }
            .clamp(1, MAX_ARC_STEPS);
            outline.push(start);
            for step in 1..=steps {
                let t = step as f32 / steps as f32;
                let inv = 1.0 - t;
                outline.push((
                    inv.powi(3) * start.0
                        + 3.0 * inv.powi(2) * t * control_a.0
                        + 3.0 * inv * t * t * control_b.0
                        + t.powi(3) * end.0,
                    inv.powi(3) * start.1
                        + 3.0 * inv.powi(2) * t * control_a.1
                        + 3.0 * inv * t * t * control_b.1
                        + t.powi(3) * end.1,
                ));
            }
        }
        outline
    }

    pub fn circle_rect(&self, reference: Rect, font_px: f32, root_font_px: f32) -> Rect {
        let cx = shape_length(&self.center_x, font_px, reference.w, root_font_px);
        let cy = shape_length(&self.center_y, font_px, reference.h, root_font_px);
        let near_x = cx.abs().min((reference.w - cx).abs());
        let far_x = cx.abs().max((reference.w - cx).abs());
        let near_y = cy.abs().min((reference.h - cy).abs());
        let far_y = cy.abs().max((reference.h - cy).abs());
        let r = match &self.circle_radius {
            ShapeRadius::ClosestSide => near_x.min(near_y),
            ShapeRadius::FarthestSide => far_x.max(far_y),
            ShapeRadius::ClosestCorner => near_x.hypot(near_y),
            ShapeRadius::FarthestCorner => far_x.hypot(far_y),
            ShapeRadius::Length(length) => shape_length(&length, font_px, reference.w.hypot(reference.h) / std::f32::consts::SQRT_2, root_font_px),
        }
        .max(0.0);
        Rect::new(reference.x + cx - r, reference.y + cy - r, 2.0 * r, 2.0 * r)
    }

    pub fn ellipse_rect(&self, reference: Rect, font_px: f32, root_font_px: f32) -> Rect {
        let cx = shape_length(&self.center_x, font_px, reference.w, root_font_px);
        let cy = shape_length(&self.center_y, font_px, reference.h, root_font_px);
        let near_x = cx.abs().min((reference.w - cx).abs());
        let far_x = cx.abs().max((reference.w - cx).abs());
        let near_y = cy.abs().min((reference.h - cy).abs());
        let far_y = cy.abs().max((reference.h - cy).abs());
        let (rx, ry) = match (&self.ellipse_rx, &self.ellipse_ry) {
            (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide) => (near_x, near_y),
            (ShapeRadius::FarthestSide, ShapeRadius::FarthestSide) => (far_x, far_y),
            // Each axis resolves on its own, so `ellipse(10px farthest-side)`
            // mixes a length and a side. A corner keyword on an axis is the
            // Euclidean distance to that corner (csswg#14010; WPT
            // `clip-path-ellipse-closest-farthest-corner`,
            // `border-shape-ellipse-corner-keywords`).
            (rx, ry) => {
                let closest_corner = near_x.hypot(near_y);
                let farthest_corner = far_x.hypot(far_y);
                let axis = |radius: &ShapeRadius, near: f32, far: f32, basis: f32| match radius {
                    ShapeRadius::ClosestSide => near,
                    ShapeRadius::FarthestSide => far,
                    ShapeRadius::ClosestCorner => closest_corner,
                    ShapeRadius::FarthestCorner => farthest_corner,
                    ShapeRadius::Length(length) => {
                        shape_length(&length, font_px, basis, root_font_px).max(0.0)
                    }
                };
                (axis(rx, near_x, far_x, reference.w), axis(ry, near_y, far_y, reference.h))
            }
        };
        Rect::new(
            reference.x + cx - rx,
            reference.y + cy - ry,
            2.0 * rx,
            2.0 * ry,
        )
    }

    pub fn inset_rect(&self, reference: Rect, font_px: f32, root_font_px: f32) -> Rect {
        let mut top = shape_length(&self.inset_top, font_px, reference.h, root_font_px);
        let mut right = shape_length(&self.inset_right, font_px, reference.w, root_font_px);
        let mut bottom = shape_length(&self.inset_bottom, font_px, reference.h, root_font_px);
        let mut left = shape_length(&self.inset_left, font_px, reference.w, root_font_px);
        if top + bottom > reference.h && top + bottom > 0.0 {
            let scale = reference.h.max(0.0) / (top + bottom);
            top *= scale;
            bottom *= scale;
        }
        if left + right > reference.w && left + right > 0.0 {
            let scale = reference.w.max(0.0) / (left + right);
            left *= scale;
            right *= scale;
        }
        Rect::new(
            reference.x + left,
            reference.y + top,
            (reference.w - left - right).max(0.0),
            (reference.h - top - bottom).max(0.0),
        )
    }

    pub fn inset_round_radii(
        &self,
        style: &ComputedStyle,
        rect: Rect,
        reference: Rect,
        font_px: f32,
        root_font_px: f32,
    ) -> ([f32; 4], [f32; 4]) {
        let Some((horizontal, vertical)) = style
            .rare
            .as_ref()
            .and_then(|rare| rare.clip_path_inset_round.as_ref())
        else {
            return ([0.0; 4], [0.0; 4]);
        };
        // css-shapes-1 §inset(): radius percentages resolve against the
        // reference box (like `border-radius` on it); the overlap reduction
        // uses the inset rectangle.
        reduce_shape_box_radii(
            rect.w,
            rect.h,
            horizontal
                .clone()
                .map(|length| shape_length(&length, font_px, reference.w, root_font_px)),
            vertical
                .clone()
                .map(|length| shape_length(&length, font_px, reference.h, root_font_px)),
        )
    }

    pub fn reference_rect(&self, layout: &LayoutBox) -> Rect {
        match self.reference_box {
            ClipPathBox::Margin => layout.margin_rect,
            ClipPathBox::Border => layout.border_rect,
            ClipPathBox::Padding => layout.padding_rect,
            ClipPathBox::Content => layout.content_rect,
        }
    }

    pub fn reference_box_radii(
        &self,
        style: &ComputedStyle,
        layout: &LayoutBox,
        root_font_px: f32,
    ) -> ([f32; 4], [f32; 4]) {
        shape_box_radii(style, layout, self.reference_rect(layout), root_font_px)
    }

    /// `node`'s reference box. A non-atomic inline split over several line
    /// boxes uses its first box fragment's boxes, so the shape clips the
    /// later fragments away: WPT css-masking `clip-path-inline-001..003`
    /// and `clip-path-reference-box-004` expect this, and Chrome 156 paints
    /// it (a full-size `polygon()` shows only the first line). Documented
    /// difference: css-masking-1 §5.1 has `box-decoration-break: slice`
    /// (the initial value) slice the reference box together with the
    /// decorations, a box stitched from every fragment, which would keep the
    /// later lines; WPT and Chrome agree on the first fragment, so it is
    /// followed (agent rule: WPT over spec where WPT agrees with Chrome).
    pub fn node_reference_rect(&self, node: &crate::types::WebCore) -> Rect {
        match first_fragment_boxes(node) {
            Some([margin, border, padding, content]) => match self.reference_box {
                ClipPathBox::Margin => margin,
                ClipPathBox::Border => border,
                ClipPathBox::Padding => padding,
                ClipPathBox::Content => content,
            },
            None => self.reference_rect(&node.layout),
        }
    }

    /// [`Self::reference_box_radii`] for [`Self::node_reference_rect`].
    pub fn node_reference_box_radii(&self, node: &crate::types::WebCore, root_font_px: f32) -> ([f32; 4], [f32; 4]) {
        shape_box_radii(&node.style, &node.layout, self.node_reference_rect(node), root_font_px)
    }
}

/// The first box fragment's [margin, border, padding, content] boxes of a
/// non-atomic inline split over several line boxes.
fn first_fragment_boxes(node: &crate::types::WebCore) -> Option<[Rect; 4]> {
    if node.layout.box_fragments.len() < 2 || node.used_display() != crate::types::Display::Inline
        || node.is_atomic_inline_replaced() || node.is_text_node()
    {
        return None;
    }
    node.layout.first_inline_fragment_boxes(node.style.text.direction == crate::types::Direction::RTL)
}

pub(crate) fn shape_box_radii(
    style: &ComputedStyle,
    layout: &LayoutBox,
    target: Rect,
    root_font_px: f32,
) -> ([f32; 4], [f32; 4]) {
    let border = layout.border_rect;
    let font_px = style.font_size_px(root_font_px, root_font_px);
    let mut rx = [
        style
            .border.border_top_left_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border.border_top_right_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border.border_bottom_right_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border.border_bottom_left_radius
            .resolve(font_px, border.w, root_font_px),
    ];
    let mut ry = [
        style
            .border.border_top_left_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border.border_top_right_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border.border_bottom_right_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border.border_bottom_left_radius_y
            .resolve(font_px, border.h, root_font_px),
    ];
    (rx, ry) = reduce_shape_box_radii(border.w, border.h, rx, ry);
    let left = border.x - target.x;
    let right = target.x + target.w - border.x - border.w;
    let top = border.y - target.y;
    let bottom = target.y + target.h - border.y - border.h;
    for (corner, dx, dy) in [
        (0, left, top),
        (1, right, top),
        (2, right, bottom),
        (3, left, bottom),
    ] {
        let coverage = 2.0 * (rx[corner] / border.w.max(1.0)).min(ry[corner] / border.h.max(1.0));
        rx[corner] = adjusted_shape_box_radius(rx[corner], dx, coverage);
        ry[corner] = adjusted_shape_box_radius(ry[corner], dy, coverage);
    }
    reduce_shape_box_radii(target.w, target.h, rx, ry)
}

/// The radii of an overflow clip edge at `target` (css-overflow-4
/// `overflow-clip-margin`): the padding edge's inner radii (border radii less
/// the border widths), then moved out to `target` by the box-shadow spread
/// rule with its coverage refinement over the padding box, or shrunk inward. This is how WPT
/// `overflow-clip-margin-010`, `-border-radius-002` and
/// `-visual-box-and-value-with-border-radius` shape the edge (a `15px`
/// corner over a `10px` border, clipped `border-box 5px`, is 15.55px; a
/// 25px corner of a 50px box moved out 100px is 125px, like the same box's
/// spread shadow in `overflow-clip-margin-border-radius`).
pub(crate) fn overflow_clip_box_radii(
    style: &ComputedStyle,
    layout: &LayoutBox,
    target: Rect,
    root_font_px: f32,
) -> ([f32; 4], [f32; 4]) {
    let border = layout.border_rect;
    let padding = layout.padding_rect;
    let font_px = style.font_size_px(root_font_px, root_font_px);
    let b = &style.border;
    let rx = [&b.border_top_left_radius, &b.border_top_right_radius,
        &b.border_bottom_right_radius, &b.border_bottom_left_radius]
        .map(|radius| radius.resolve(font_px, border.w, root_font_px));
    let ry = [&b.border_top_left_radius_y, &b.border_top_right_radius_y,
        &b.border_bottom_right_radius_y, &b.border_bottom_left_radius_y]
        .map(|radius| radius.resolve(font_px, border.h, root_font_px));
    let (mut rx, mut ry) = reduce_shape_box_radii(border.w, border.h, rx, ry);
    let widths = (padding.x - border.x, border.right() - padding.right(),
        padding.y - border.y, border.bottom() - padding.bottom());
    let outsets = (padding.x - target.x, target.right() - padding.right(),
        padding.y - target.y, target.bottom() - padding.bottom());
    for (corner, (wx, ox), (wy, oy)) in [
        (0, (widths.0, outsets.0), (widths.2, outsets.2)),
        (1, (widths.1, outsets.1), (widths.2, outsets.2)),
        (2, (widths.1, outsets.1), (widths.3, outsets.3)),
        (3, (widths.0, outsets.0), (widths.3, outsets.3)),
    ] {
        let (inner_x, inner_y) = ((rx[corner] - wx).max(0.0), (ry[corner] - wy).max(0.0));
        // css-backgrounds-4 spread coverage, measured on the padding box.
        let coverage = 2.0 * (inner_x / padding.w.max(1.0)).min(inner_y / padding.h.max(1.0));
        rx[corner] = adjusted_shape_box_radius(inner_x, ox, coverage);
        ry[corner] = adjusted_shape_box_radius(inner_y, oy, coverage);
    }
    reduce_shape_box_radii(target.w, target.h, rx, ry)
}

fn adjusted_shape_box_radius(radius: f32, outset: f32, coverage: f32) -> f32 {
    if outset <= 0.0 || radius >= outset || coverage >= 1.0 {
        return (radius + outset).max(0.0);
    }
    let ratio = radius / outset;
    (radius + outset * (1.0 - (1.0 - ratio).powi(3) * (1.0 - coverage.powi(3)))).max(0.0)
}

pub(crate) fn reduce_shape_box_radii(
    width: f32,
    height: f32,
    rx: [f32; 4],
    ry: [f32; 4],
) -> ([f32; 4], [f32; 4]) {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return ([0.0; 4], [0.0; 4]);
    }
    // CSS math can resolve an infinite radius to f32::MAX. Summing adjacent
    // radii in f32 would overflow and collapse the common scale to zero.
    let rx = rx.map(|radius| f64::from(radius.max(0.0).min(f32::MAX)));
    let ry = ry.map(|radius| f64::from(radius.max(0.0).min(f32::MAX)));
    let mut scale = 1.0_f64;
    for (sum, side) in [
        (rx[0] + rx[1], f64::from(width)),
        (rx[3] + rx[2], f64::from(width)),
        (ry[0] + ry[3], f64::from(height)),
        (ry[1] + ry[2], f64::from(height)),
    ] {
        if sum > side {
            scale = scale.min(side / sum);
        }
    }
    (rx.map(|radius| (radius * scale) as f32),
        ry.map(|radius| (radius * scale) as f32))
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ClipPathKind {
    #[default]
    None,
    Box,
    Inset,
    Circle,
    Ellipse,
    Polygon,
    Path,
}

impl ComputedStyle {
    pub(crate) fn has_containment(&self) -> bool {
        self.box_.contain_layout || self.box_.contain_paint || self.box_.contain_size
            || self.box_.contain_inline_size || self.box_.contain_style
    }

    pub(crate) fn has_resize_grip(&self) -> bool {
        self.resize != Resize::None
            && [self.box_.overflow_x, self.box_.overflow_y]
                .into_iter()
                .any(|overflow| {
                    matches!(overflow, Overflow::Auto | Overflow::Scroll | Overflow::Hidden)
                })
    }

    pub const INITIAL_FONT_SIZE_PX: f32 = 16.0;
    pub const INITIAL_BORDER_WIDTH_PX: f32 = 3.0;
    pub const INITIAL_FONT_STRETCH_PERCENT: f32 = 100.0;
    pub const INITIAL_OVERFLOW_CLIP_MARGIN: &'static str = "0px";
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self {
            rare: None,
            local_inherited_properties: crate::types::InheritedPropertyMask::EMPTY,
            box_: BoxGroup::initial(),
            box_parent_writing_mode: WritingMode::HorizontalTB,
            border: BorderGroup::initial(),
            is_flex_or_grid_item: false,
            appearance_devolved: false,

            // `auto`, which is the CSS initial value. It computes to 0 in
            // normal flow, but on a flex item it means the content-based
            // minimum (Flexbox §4.5) — defaulting to `Zero` made that branch
            // dead, so a flex item would shrink to nothing.

            spacing: SpacingStyle::initial(),

            // ⛔ `medium`, which CSS Backgrounds 3 §4.3 pins at exactly 3px —
            // not 0. Safe because the USED width is zeroed whenever the
            // matching `border-*-style` is `none` (`layout/mod.rs`), which is
            // itself the initial value, so an element with no border declared
            // still occupies no border space.
            //
            // It matters for `border-style: solid` with no width given, and
            // for anything that resets a width to its initial value.





            text: TextGroup::initial(),
            background: BackgroundGroup::initial(),
            svg_fill: Some(Color::BLACK),
            svg_stroke: None,
            font: FontGroup::initial(),
            relative_font_weight_base: None,

            list_index: 0,

            layout: LayoutGroup::initial(),
            // `normal` uses the parent gutter in a row subgrid, zero elsewhere.
            // ⛔ `normal`, not zero. `column-gap`'s initial value is `normal`,
            // which in a MULTI-COLUMN container computes to 1em
            // (css-multicol-1 §4.2); in flex and grid it resolves to 0, which
            // is what `res_len` gives for `Auto`. Storing `Zero` made an unset
            // gap indistinguishable from an author's `column-gap: 0`, so every
            // multicol block rendered with its columns touching.


            effects: EffectsGroup::initial(),




            text_shadow: empty_text_shadows(),


            before_content: String::new(),
            after_content: String::new(),
            marker_content: String::new(),
            before_style: None,
            after_style: None,
            selection_style: None,
            placeholder_style: None,
            marker_style: None,
            backdrop_style: None,
            file_selector_button_style: None,
            details_content_style: None,
            spelling_error_style: None,
            grammar_error_style: None,
            first_line_style: None,
            first_letter_style: None,

            scrollbar_thumb_color: None,
            scrollbar_track_color: None,

            border_spacing_h: CssLength::Zero,
            border_spacing_v: CssLength::Zero,
            table_layout_fixed: false,
            cell_padding: CssLength::Auto,





            break_before: BreakValue::Auto,
            break_after: BreakValue::Auto,
            break_inside: BreakInside::Auto,




            container_name: String::new(),
            container_type: ContainerType::Normal,

            hover_style: None,
            active_style: None,
            visited_style: None,




            overflow_anchor: String::from("auto"),
            overflow_clip_margin: String::from(Self::INITIAL_OVERFLOW_CLIP_MARGIN),
            anchor_name: String::from("none"),
            position_anchor: String::from("normal"),
            view_transition_name: String::from("none"),
            animation_timeline: String::from("auto"),
            scroll_timeline: String::from("none"),
            offset_path: String::from("none"),
            scrollbar_width: String::from("auto"),
            scrollbar_gutter: String::from("auto"),
            appearance: String::from("none"),
            field_sizing: String::from("fixed"),
            margin_trim: String::from("none"),

            scroll_snap_type: ScrollSnapType::none(),
            scroll_snap_align: ScrollSnapAlign::None,
            scroll_snap_stop: String::from("normal"),
            overscroll_behavior_x: OverscrollBehavior::Auto,
            overscroll_behavior_y: OverscrollBehavior::Auto,



            scroll_padding_top: CssLength::Auto,
            scroll_padding_right: CssLength::Auto,
            scroll_padding_bottom: CssLength::Auto,
            scroll_padding_left: CssLength::Auto,
            scroll_margin_top: CssLength::Zero,
            scroll_margin_right: CssLength::Zero,
            scroll_margin_bottom: CssLength::Zero,
            scroll_margin_left: CssLength::Zero,

            user_select: UserSelect::Auto,
            resize: Resize::None,

            shape_outside: String::from("none"),
            shape_margin: CssLength::Zero,
            shape_image_threshold: 0.0,




            transform_style_3d: String::from("flat"),



            scroll_behavior: ScrollBehavior::Auto,

            counter_reset: Vec::new(),
            counter_increment: Vec::new(),
            counter_set: Vec::new(),


            custom_props: EMPTY_CUSTOM_PROPS.clone(),

            href: String::new(),
        }
    }
}

impl ComputedStyle {
    /// Inherit inheritable properties from a parent style.
    /// Copy inherited properties from parent using the property table.
    pub fn inherit_from(&mut self, parent: &ComputedStyle) {
        self.local_inherited_properties = crate::types::InheritedPropertyMask::EMPTY;
        if self.rare.as_deref().is_some_and(|rare| rare.system_color_keywords.iter().any(|&keyword| keyword != 0))
            || parent.rare.as_deref().is_some_and(|rare| rare.system_color_keywords.iter().any(|&keyword| keyword != 0))
        {
            crate::css::forced_colors::inherit_system_colors(self, parent);
        }
        self.box_parent_writing_mode = parent.child_box_writing_mode();
        self.font = parent.font.clone();
        // A length/percentage line-height inherits as its absolute value.
        if let CssLength::Px(font_px) = parent.font.font_size
            && let Some(line_height) = parent.font.line_height.inherited_line_height(font_px)
        {
            self.font.line_height = line_height;
        }
        self.text = parent.text.clone();
        // css-anchor-position-1 §6: `position-visibility` hides a box at used
        // time, so a descendant restyled meanwhile inherits its cascaded
        // `visibility`, not the hidden used value.
        if parent.rare().position_visibility_hidden && !self.text.visibility {
            self.text.visibility = true;
        }
        // css-writing-modes-4 §8: the root's style holds the body's writing
        // mode as used values; descendants inherit its computed ones.
        if let Some((mode, direction)) = parent.rare().root_own_writing {
            self.text.writing_mode = mode;
            self.text.direction = direction;
        }
        for &id in crate::css::property_defs::inherited_ids_outside_groups() {
            let def = crate::css::property_defs::get(id);
            (def.copy)(self, parent);
        }
        // `cursor` inherits with the text group; its images live in rare.
        if self.rare().cursor_images != parent.rare().cursor_images {
            self.rare_mut().cursor_images = parent.rare().cursor_images.clone();
        }
        // css-text-4 §6.5 `hyphenate-limit-chars` inherits; it lives in rare.
        if self.rare().hyphenate_limit_chars != parent.rare().hyphenate_limit_chars {
            self.rare_mut().hyphenate_limit_chars = parent.rare().hyphenate_limit_chars;
        }
        if self.rare().compiled_variant_features.is_some() || parent.rare().compiled_variant_features.is_some() {
            self.rare_mut().compiled_variant_features = parent.rare().compiled_variant_features.clone();
        }
        // Highlight pseudo styles reach text nodes and anonymous boxes laid
        // out as their own boxes (a bare flex/grid item, a table's anonymous
        // cell), whose lines paint the highlights; the element cascade
        // recomputes them for elements (WPT css-highlight-api
        // `custom-highlight-painting-display-types`).
        if self.rare().highlight_styles.is_some() || parent.rare().highlight_styles.is_some() {
            self.rare_mut().highlight_styles = parent.rare().highlight_styles.clone();
        }
        if self.selection_style.is_some() || parent.selection_style.is_some() {
            self.selection_style = parent.selection_style.clone();
        }
    }

    pub(crate) fn child_box_writing_mode(&self) -> WritingMode {
        if self.box_.display == Display::Contents { self.box_parent_writing_mode }
        else { self.text.writing_mode }
    }

    /// Whether the box is a list item (css-lists-3 §2): `display: list-item`
    /// or a `list-item` keyword on an inline or `flow-root` principal box.
    pub(crate) fn is_list_item(&self) -> bool {
        self.box_.display == Display::ListItem
            || (self.box_.list_item
                && matches!(self.box_.display, Display::Inline | Display::InlineBlock | Display::FlowRoot | Display::Block))
    }

    /// The marker position used for layout: css-lists-3 §3.5 makes
    /// `outside` equivalent to `inside` when the list item is an inline box.
    pub(crate) fn used_list_style_position(&self) -> crate::types::ListStylePosition {
        if self.box_.list_item && self.box_.display == Display::Inline {
            crate::types::ListStylePosition::Inside
        } else {
            self.text.list_style_position
        }
    }

    /// Whether this is a `display: block ruby` box, which pairs its contents
    /// as a ruby container does.
    pub(crate) fn is_block_ruby(&self) -> bool {
        self.box_.block_ruby && self.box_.display == Display::Block
    }

    /// The internal ruby box type of an inline box (`display: ruby-base`,
    /// `ruby-base-container` or `ruby-text-container`); blockified or
    /// otherwise retyped boxes have none.
    pub(crate) fn ruby_part(&self) -> crate::types::RubyPart {
        if self.box_.display == Display::Inline { self.box_.ruby_part } else { crate::types::RubyPart::None }
    }

    pub fn is_block_level(&self) -> bool {
        matches!(
            self.box_.display,
            Display::Block
                | Display::Flex
                | Display::Grid
                | Display::Table
                | Display::ListItem
                | Display::FlowRoot
        )
    }

    pub fn is_inline_level(&self) -> bool {
        matches!(
            self.box_.display,
            Display::Inline
                | Display::InlineBlock
                | Display::InlineFlex
                | Display::InlineGrid
                | Display::InlineTable
                | Display::Ruby
                | Display::RubyText
        )
    }

    pub fn is_positioned(&self) -> bool {
        !matches!(self.box_.position, Position::Static)
    }

    pub fn establishes_bfc(&self) -> bool {
        crate::layout::block::establishes_bfc(self)
    }

    /// Resolved font size in px (needs parent px for em/%, root px for rem).
    pub fn font_size_px(&self, parent_px: f32, root_px: f32) -> f32 {
        // For font-size, `%` is relative to the parent font size, not the containing block width.
        // Pass parent_px as both the em base and the percentage base.
        self.font.font_size
            .resolve(parent_px, parent_px, root_px)
            .max(0.0)
    }
}
