//! Further CSS value types.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

static EMPTY_CUSTOM_PROPS: std::sync::LazyLock<std::sync::Arc<HashMap<String, String>>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(HashMap::new()));

// ─── New CSS types ────────────────────────────────────────────────────────────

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
    pub url: std::sync::Arc<str>,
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
    pub(crate) fn grip_rect(self, rect: Rect, direction: Direction) -> Rect {
        let size = CSS_RESIZE_GRIP_PX.min(rect.w).min(rect.h).max(0.0);
        let x = if direction == Direction::RTL {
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
    Left,
    Right,
    BlockStart,
    BlockEnd,
    InlineStart,
    InlineEnd,
}
impl CaptionSide {
    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
            Self::BlockStart => "block-start",
            Self::BlockEnd => "block-end",
            Self::InlineStart => "inline-start",
            Self::InlineEnd => "inline-end",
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

impl ClipPath {
    pub fn polygon_outline(
        &self,
        reference: Rect,
        font_px: f32,
        root_font_px: f32,
    ) -> Vec<(f32, f32)> {
        let vertices: Vec<_> = self
            .points
            .iter()
            .map(|(x, y)| {
                (
                    reference.x + x.resolve(font_px, reference.w, root_font_px),
                    reference.y + y.resolve(font_px, reference.h, root_font_px),
                )
            })
            .collect();
        let Some(radius) = self.polygon_round.as_ref() else {
            return vertices;
        };
        let radius = radius.resolve(font_px, reference.w, root_font_px);
        if vertices.len() < 3 || !radius.is_finite() || radius <= 0.0 {
            return vertices;
        }

        // A bounded chord error keeps the same contour in paint and hit testing.
        const MAX_CHORD_ERROR_PX: f32 = 0.25;
        const MAX_ARC_STEPS: usize = 64;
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
        let cx = self.center_x.resolve(font_px, reference.w, root_font_px);
        let cy = self.center_y.resolve(font_px, reference.h, root_font_px);
        let near_x = cx.abs().min((reference.w - cx).abs());
        let far_x = cx.abs().max((reference.w - cx).abs());
        let near_y = cy.abs().min((reference.h - cy).abs());
        let far_y = cy.abs().max((reference.h - cy).abs());
        let r = match &self.circle_radius {
            ShapeRadius::ClosestSide => near_x.min(near_y),
            ShapeRadius::FarthestSide => far_x.max(far_y),
            ShapeRadius::ClosestCorner => near_x.hypot(near_y),
            ShapeRadius::FarthestCorner => far_x.hypot(far_y),
            ShapeRadius::Length(length) => length.resolve(
                font_px,
                reference.w.hypot(reference.h) / std::f32::consts::SQRT_2,
                root_font_px,
            ),
        }
        .max(0.0);
        Rect::new(reference.x + cx - r, reference.y + cy - r, 2.0 * r, 2.0 * r)
    }

    pub fn ellipse_rect(&self, reference: Rect, font_px: f32, root_font_px: f32) -> Rect {
        let cx = self.center_x.resolve(font_px, reference.w, root_font_px);
        let cy = self.center_y.resolve(font_px, reference.h, root_font_px);
        let near_x = cx.abs().min((reference.w - cx).abs());
        let far_x = cx.abs().max((reference.w - cx).abs());
        let near_y = cy.abs().min((reference.h - cy).abs());
        let far_y = cy.abs().max((reference.h - cy).abs());
        let (rx, ry) = match (&self.ellipse_rx, &self.ellipse_ry) {
            (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide) => (near_x, near_y),
            (ShapeRadius::FarthestSide, ShapeRadius::FarthestSide) => (far_x, far_y),
            (ShapeRadius::ClosestCorner, ShapeRadius::ClosestCorner)
            | (ShapeRadius::FarthestCorner, ShapeRadius::FarthestCorner) => {
                let farthest = matches!(self.ellipse_rx, ShapeRadius::FarthestCorner);
                let (side_x, side_y) = if farthest {
                    (far_x, far_y)
                } else {
                    (near_x, near_y)
                };
                let scale = match (side_x > 0.0, side_y > 0.0) {
                    (true, true) => std::f32::consts::SQRT_2,
                    (false, false) => 0.0,
                    _ => 1.0,
                };
                (side_x * scale, side_y * scale)
            }
            (ShapeRadius::Length(rx), ShapeRadius::Length(ry)) => (
                rx.resolve(font_px, reference.w, root_font_px).max(0.0),
                ry.resolve(font_px, reference.h, root_font_px).max(0.0),
            ),
            _ => (0.0, 0.0),
        };
        Rect::new(
            reference.x + cx - rx,
            reference.y + cy - ry,
            2.0 * rx,
            2.0 * ry,
        )
    }

    pub fn inset_rect(&self, reference: Rect, font_px: f32, root_font_px: f32) -> Rect {
        let mut top = self.inset_top.resolve(font_px, reference.h, root_font_px);
        let mut right = self.inset_right.resolve(font_px, reference.w, root_font_px);
        let mut bottom = self
            .inset_bottom
            .resolve(font_px, reference.h, root_font_px);
        let mut left = self.inset_left.resolve(font_px, reference.w, root_font_px);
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
        reduce_shape_box_radii(
            rect.w,
            rect.h,
            horizontal
                .clone()
                .map(|length| length.resolve(font_px, rect.w, root_font_px)),
            vertical
                .clone()
                .map(|length| length.resolve(font_px, rect.h, root_font_px)),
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
            .border_top_left_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border_top_right_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border_bottom_right_radius
            .resolve(font_px, border.w, root_font_px),
        style
            .border_bottom_left_radius
            .resolve(font_px, border.w, root_font_px),
    ];
    let mut ry = [
        style
            .border_top_left_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border_top_right_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border_bottom_right_radius_y
            .resolve(font_px, border.h, root_font_px),
        style
            .border_bottom_left_radius_y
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
        self.contain_layout || self.contain_paint || self.contain_size
            || self.contain_inline_size || self.contain_style
    }

    pub(crate) fn has_resize_grip(&self) -> bool {
        self.resize != Resize::None
            && [self.overflow_x, self.overflow_y]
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
            local_inherited_properties: 0,
            display: Display::Inline,
            normal_flow_display: None,
            position: Position::Static,
            float: Float::None,
            clear: Clear::None,
            z_index: 0,
            z_index_is_auto: true,
            is_flex_or_grid_item: false,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,

            box_sizing: BoxSizing::ContentBox,
            width: CssLength::Auto,
            height: CssLength::Auto,
            // `auto`, which is the CSS initial value. It computes to 0 in
            // normal flow, but on a flex item it means the content-based
            // minimum (Flexbox §4.5) — defaulting to `Zero` made that branch
            // dead, so a flex item would shrink to nothing.
            min_width: CssLength::Auto,
            max_width: CssLength::None,
            min_height: CssLength::Auto,
            max_height: CssLength::None,

            margin_top: CssLength::Zero,
            margin_right: CssLength::Zero,
            margin_bottom: CssLength::Zero,
            margin_left: CssLength::Zero,

            padding_top: CssLength::Zero,
            padding_right: CssLength::Zero,
            padding_bottom: CssLength::Zero,
            padding_left: CssLength::Zero,

            // ⛔ `medium`, which CSS Backgrounds 3 §4.3 pins at exactly 3px —
            // not 0. Safe because the USED width is zeroed whenever the
            // matching `border-*-style` is `none` (`layout/mod.rs`), which is
            // itself the initial value, so an element with no border declared
            // still occupies no border space.
            //
            // It matters for `border-style: solid` with no width given, and
            // for anything that resets a width to its initial value.
            border_top_width: CssLength::Px(Self::INITIAL_BORDER_WIDTH_PX),
            border_right_width: CssLength::Px(Self::INITIAL_BORDER_WIDTH_PX),
            border_bottom_width: CssLength::Px(Self::INITIAL_BORDER_WIDTH_PX),
            border_left_width: CssLength::Px(Self::INITIAL_BORDER_WIDTH_PX),

            border_top_style: BorderStyle::None,
            border_right_style: BorderStyle::None,
            border_bottom_style: BorderStyle::None,
            border_left_style: BorderStyle::None,

            border_top_color: Color::BLACK,
            border_right_color: Color::BLACK,
            border_bottom_color: Color::BLACK,
            border_left_color: Color::BLACK,

            border_radius: CssLength::Zero,

            top: CssLength::Auto,
            right: CssLength::Auto,
            bottom: CssLength::Auto,
            left: CssLength::Auto,

            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            svg_fill: Some(Color::BLACK),
            svg_stroke: None,
            font_family: String::from("sans-serif"),
            font_size: CssLength::Px(Self::INITIAL_FONT_SIZE_PX),
            font_weight: FontWeight::Normal,
            relative_font_weight_base: None,
            font_style: FontStyle::Normal,
            line_height: CssLength::Auto,
            letter_spacing: CssLength::Zero,
            word_spacing: CssLength::Zero,
            text_align: TextAlign::Start,
            vertical_align: VerticalAlign::Baseline,
            text_decoration: TextDecoration::default(),
            text_indent: CssLength::Zero,
            white_space: WhiteSpace::Normal,
            text_transform: TextTransform::None,
            word_break: WordBreak::Normal,
            overflow_wrap: OverflowWrap::Normal,
            direction: Direction::LTR,

            list_style_type: ListStyleType::None,
            custom_list_style_type: String::new(),
            list_style_position: ListStylePosition::Outside,
            list_index: 0,

            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Nowrap,
            justify_content: JustifyContent::Normal,
            align_items: AlignItems::Stretch,
            align_self: AlignSelf::Auto,
            align_content: AlignContent::Stretch,
            align_safety: 0,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: CssLength::Auto,
            order: 0,
            gap: CssLength::Zero,
            // `normal` uses the parent gutter in a row subgrid, zero elsewhere.
            row_gap: CssLength::Auto,
            // ⛔ `normal`, not zero. `column-gap`'s initial value is `normal`,
            // which in a MULTI-COLUMN container computes to 1em
            // (css-multicol-1 §4.2); in flex and grid it resolves to 0, which
            // is what `res_len` gives for `Auto`. Storing `Zero` made an unset
            // gap indistinguishable from an author's `column-gap: 0`, so every
            // multicol block rendered with its columns touching.
            column_gap: CssLength::Auto,

            grid_auto_columns: GridTrackSize::default(),
            grid_auto_rows: GridTrackSize::default(),
            grid_col_line_names: std::collections::HashMap::new(),
            grid_row_line_names: std::collections::HashMap::new(),
            subgrid_columns: false,
            subgrid_rows: false,
            grid_column_start: 0,
            grid_column_end: 0,
            grid_row_start: 0,
            grid_row_end: 0,
            grid_column_start_name: String::new(),
            grid_column_end_name: String::new(),
            grid_row_start_name: String::new(),
            grid_row_end_name: String::new(),
            grid_area: String::new(),
            grid_auto_flow: GridAutoFlow::Row,
            justify_items: AlignItems::Stretch,
            justify_self: AlignSelf::Auto,

            opacity: 1.0,
            visibility: true,
            box_shadow: Vec::new(),

            gradient_type: GradientType::None,
            gradient_angle: 180.0,
            gradient_direction: GradientDirection::Angle(180.0),
            gradient_radial_shape: GradientRadialShape::Ellipse,
            gradient_radial_size: GradientRadialSize::FarthestCorner,
            gradient_radial_radius_x: CssLength::Auto,
            gradient_radial_radius_y: CssLength::Auto,
            gradient_radial_position_x: CssLength::Percent(50.0),
            gradient_radial_position_y: CssLength::Percent(50.0),

            background_size: BackgroundSize::Auto,
            background_size_w: CssLength::Auto,
            background_size_h: CssLength::Auto,
            background_position_x: CssLength::Zero,
            background_position_y: CssLength::Zero,
            background_repeat: BackgroundRepeat::Repeat,

            outline_width: crate::css::apply::initial_border_width(),
            outline_style: BorderStyle::None,
            outline_color: Color::BLACK,
            outline_offset: CssLength::Zero,

            text_overflow: TextOverflow::Clip,
            text_shadow: empty_text_shadows(),
            small_caps: false,
            font_variant_alternates: String::from("normal"),
            font_variant_caps: String::from("normal"),
            font_variant_east_asian: String::from("normal"),
            font_variant_emoji: String::from("normal"),
            font_variant_ligatures: String::from("normal"),
            font_kerning: webcanvas::canvas::FontKerning::Auto,
            font_variant_numeric: String::from("normal"),
            font_variant_position: String::from("normal"),

            object_fit: ObjectFit::Fill,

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

            caret_color: None,
            scrollbar_thumb_color: None,
            scrollbar_track_color: None,

            border_collapse: false,
            border_spacing_h: CssLength::Zero,
            border_spacing_v: CssLength::Zero,
            border_image_source: String::from("none"),
            border_image_slice: String::from("100%"),
            border_image_width: String::from("1"),
            border_image_outset: String::from("0"),
            border_image_repeat: String::from("stretch"),
            caption_side: CaptionSide::Top,
            empty_cells_hide: false,
            table_layout_fixed: false,
            cell_padding: CssLength::Auto,

            border_top_left_radius: CssLength::Zero,
            border_top_right_radius: CssLength::Zero,
            border_bottom_left_radius: CssLength::Zero,
            border_bottom_right_radius: CssLength::Zero,
            border_top_left_radius_y: CssLength::Zero,
            border_top_right_radius_y: CssLength::Zero,
            border_bottom_right_radius_y: CssLength::Zero,
            border_bottom_left_radius_y: CssLength::Zero,

            background_image_url: String::new(),

            unicode_bidi: UnicodeBidi::Normal,
            writing_mode: WritingMode::HorizontalTB,
            text_orientation: TextOrientation::Mixed,
            text_combine_upright: String::from("none"),

            cursor: CSSCursor::Auto,

            break_before: BreakValue::Auto,
            break_after: BreakValue::Auto,
            break_inside: BreakInside::Auto,

            hyphens: Hyphens::Manual,
            widows: 2,
            orphans: 2,

            clip_path: ClipPath::default(),
            clip_rect: None,

            pointer_events: PointerEvents::Auto,

            container_name: String::new(),
            container_type: ContainerType::Normal,

            hover_style: None,
            active_style: None,
            visited_style: None,

            list_style_image: String::new(),

            object_position_x: CssLength::Percent(50.0),
            object_position_y: CssLength::Percent(50.0),

            aspect_ratio: None,
            aspect_ratio_auto: false,

            text_decoration_color: None,
            text_decoration_style: TextDecorationStyle::Solid,
            text_decoration_thickness: CssLength::Auto,
            text_decoration_skip_ink: String::from("auto"),
            text_emphasis_style: String::from("none"),
            text_emphasis_color: None,
            text_emphasis_position: String::from("over right"),
            text_underline_position: TextUnderlinePosition::Auto,
            text_wrap: String::from("wrap"),
            background_blend_mode: String::from("normal"),
            overflow_anchor: String::from("auto"),
            overflow_clip_margin: String::from(Self::INITIAL_OVERFLOW_CLIP_MARGIN),
            anchor_name: String::from("none"),
            position_anchor: String::from("auto"),
            view_transition_name: String::from("none"),
            animation_timeline: String::from("auto"),
            scroll_timeline: String::from("none"),
            offset_path: String::from("none"),
            scrollbar_width: String::from("auto"),
            scrollbar_gutter: String::from("auto"),
            appearance: String::from("none"),
            field_sizing: String::from("fixed"),
            interpolate_size: String::from("numeric-only"),
            margin_trim: String::from("none"),
            forced_color_adjust: String::from("auto"),

            scroll_snap_type: ScrollSnapType::none(),
            scroll_snap_align: ScrollSnapAlign::None,
            scroll_snap_stop: String::from("normal"),
            overscroll_behavior_x: OverscrollBehavior::Auto,
            overscroll_behavior_y: OverscrollBehavior::Auto,

            contain_layout: false,
            contain_paint: false,
            contain_size: false,
            contain_inline_size: false,
            contain_style: false,
            content_visibility: ContentVisibility::Visible,
            contain_intrinsic_width: CssLength::None,
            contain_intrinsic_height: CssLength::None,

            will_change_transform: false,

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

            background_clip: BackgroundClip::BorderBox,
            background_origin: BackgroundClip::PaddingBox,
            background_attachment: BackgroundAttachment::Scroll,

            column_count: None,
            column_width: CssLength::Auto,
            column_rule_width: CssLength::Px(0.0),
            column_rule_style: BorderStyle::None,
            column_rule_color: Color::BLACK,
            column_fill: true,
            column_span_all: false,
            line_clamp: None,

            transform: String::new(),

            css_translate: CssTransform::default(),
            css_rotate: CssTransform::default(),
            css_scale: CssTransform::default(),
            css_transform: CssTransform::default(),
            transform_box: String::from("border-box"),
            transform_style_3d: String::from("flat"),
            perspective: String::from("none"),
            backface_visibility: String::from("visible"),
            css_filter: CssFilters::default(),

            text_underline_offset: CssLength::Auto,

            will_change: String::new(),

            scroll_behavior: ScrollBehavior::Auto,
            isolation: false,
            mix_blend_mode: MixBlendMode::Normal,
            color_scheme: "normal".to_string(),

            counter_reset: Vec::new(),
            counter_increment: Vec::new(),
            counter_set: Vec::new(),

            font_stretch: Self::INITIAL_FONT_STRETCH_PERCENT,
            font_synthesis_weight: true,
            font_synthesis_style: webcanvas::fonts::FontSynthesisStyle::Auto,
            font_synthesis_small_caps: true,
            font_synthesis_position: true,

            custom_props: EMPTY_CUSTOM_PROPS.clone(),

            href: String::new(),
        }
    }
}

impl ComputedStyle {
    /// Inherit inheritable properties from a parent style.
    /// Copy inherited properties from parent using the property table.
    pub fn inherit_from(&mut self, parent: &ComputedStyle) {
        self.local_inherited_properties = 0;
        for &id in crate::css::property_defs::INHERITED_IDS {
            let def = crate::css::property_defs::get(id);
            (def.copy)(self, parent);
        }
        if self.rare().compiled_variant_features.is_some() || parent.rare().compiled_variant_features.is_some() {
            self.rare_mut().compiled_variant_features = parent.rare().compiled_variant_features.clone();
        }
    }

    pub fn is_block_level(&self) -> bool {
        matches!(
            self.display,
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
            self.display,
            Display::Inline
                | Display::InlineBlock
                | Display::InlineFlex
                | Display::InlineGrid
                | Display::Ruby
                | Display::RubyText
        )
    }

    pub fn is_positioned(&self) -> bool {
        !matches!(self.position, Position::Static)
    }

    pub fn establishes_bfc(&self) -> bool {
        self.is_positioned()
            || !matches!(self.float, Float::None)
            || matches!(
                self.overflow_x,
                Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
            )
            || matches!(
                self.overflow_y,
                Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
            )
            || matches!(
                self.display,
                Display::Flex
                    | Display::Grid
                    | Display::InlineFlex
                    | Display::InlineGrid
                    | Display::InlineBlock
                    | Display::Table
            )
    }

    /// Resolved font size in px (needs parent px for em/%, root px for rem).
    pub fn font_size_px(&self, parent_px: f32, root_px: f32) -> f32 {
        // For font-size, `%` is relative to the parent font size, not the containing block width.
        // Pass parent_px as both the em base and the percentage base.
        self.font_size
            .resolve(parent_px, parent_px, root_px)
            .max(0.0)
    }
}
