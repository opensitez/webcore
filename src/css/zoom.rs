//! CSS `zoom` (css-viewport-1 §5; Chrome's standardized zoom since M128).
//!
//! Model (WPT `css/css-viewport/zoom`, which agrees with Chrome): an element's
//! *effective zoom* is its `zoom` times its parent's effective zoom, kept in
//! `TextGroup::effective_zoom` (an inherited group, so descendants share it
//! and `ComputedStyle` does not grow). The computed `zoom` lives in
//! `RareStyle::zoom` only when it is not 1.
//!
//! Lengths are stored PRE-MULTIPLIED by the effective zoom, so layout and
//! paint read them as they are. The ONE place that multiplies is
//! [`apply_effective_zoom`], run once at the end of each style computation.
//! Its order, which `cascade::apply_cascade_node` keeps:
//!   1. the element is cascaded in UNZOOMED space: the font basis is the
//!      parent's font ÷ the parent's zoom (root ÷ root zoom), so every em, rem
//!      and viewport value the `finalize_*` steps resolve into px is unzoomed;
//!   2. `font-size` alone is zoomed where it is computed (it is the em basis
//!      of everything after it, and an inherited size must stay pointer-equal
//!      to the parent's), and this step skips it;
//!   3. this step multiplies local and initial values by z and values taken
//!      from the parent (implicit inheritance, `inherit`/`unset` on reset
//!      properties) by z ÷ parent z, which the parent already applied;
//!   4. `snap_line_widths` (device-pixel snapping) runs after it.
//! Per component: px and viewport units ×z; rem and the root font units ×(z ÷
//! root z), since the root's font carries the root's zoom; em, ex, ch, lh,
//! container units and percentages unchanged (their bases are already zoomed
//! or are used sizes); numbers never.
//!
//! getComputedStyle divides back (`unzoom_serialized`); getBoundingClientRect
//! reports the zoomed layout; offset*/client*/scroll* divide by the zoom.
//! Device pixel ratio and browser page zoom are raster scales and stay apart.
use super::properties::PropertyId;
use super::property_defs::PropertyDef;
use crate::types::{CalcNode, ComputedStyle, CssLength};
use crate::types::length::FontRelativeUnit;

/// `normal | <number [0,∞]> | <percentage [0,∞]>`; 0 and 0% compute to 1
/// (WPT `zoom/parsing/zoom-computed`).
pub(crate) fn parse(value: &str) -> Option<f32> {
    let value = value.trim();
    if super::syntax::keyword_eq(value, "normal") { return Some(1.0); }
    let (number, percentage) = super::calc::parse_math_number_or_percentage(value)?;
    let number = if percentage { number / 100.0 } else { number };
    if !(number >= 0.0) || !number.is_finite() { return None; }
    Some(if number == 0.0 { 1.0 } else { number })
}

/// The computed `zoom`.
pub(crate) fn specified(style: &ComputedStyle) -> f32 {
    style.rare.as_deref().and_then(|rare| rare.zoom).unwrap_or(1.0)
}

/// The effective zoom (`Element.currentCSSZoom`).
pub(crate) fn effective(style: &ComputedStyle) -> f32 {
    style.text.effective_zoom
}

/// The one rule for image natural sizes (css-viewport-1 §5): an image's
/// natural width and height in `style`'s CSS pixels are its unzoomed ones
/// times this. Layout (`LayoutEngine::intrinsic_dimensions`) multiplies by it;
/// paint paths that carry a density divide the density by it.
pub(crate) fn natural_size_scale(style: &ComputedStyle) -> f32 {
    effective(style)
}

fn set_specified(style: &mut ComputedStyle, zoom: f32) {
    let zoom = (zoom != 1.0).then_some(zoom);
    // `zoom: 1` (the clearfix idiom) never allocates rare storage.
    if style.rare.is_some() || zoom.is_some() {
        if style.rare().zoom != zoom { style.rare_mut().zoom = zoom; }
    }
}

pub(crate) fn property_id(name: &str) -> Option<PropertyId> {
    (name == "zoom").then_some(PropertyId::Zoom)
}

pub(crate) fn property_def(id: PropertyId) -> Option<&'static PropertyDef> {
    (id == PropertyId::Zoom).then_some(&PropertyDef {
        id: PropertyId::Zoom,
        name: "zoom",
        inherited: false,
        apply: |style, value| if let Some(zoom) = parse(value) { set_specified(style, zoom) },
        copy: |dst, src| set_specified(dst, specified(src)),
        longhands: &[],
    })
}

/// The computed value for getComputedStyle.
pub(crate) fn serialize(style: &ComputedStyle) -> String {
    crate::types::animation_helpers::format_css_number(specified(style))
}

/// Sets the effective zoom from the parent's (for a pseudo-element, its
/// originating element's) and returns it. Run after the declarations, before
/// the font basis is taken.
pub(crate) fn begin(style: &mut ComputedStyle, parent_zoom: f32) -> f32 {
    let zoom = parent_zoom * specified(style);
    crate::set_if_changed!(style.text.effective_zoom, zoom);
    zoom
}

/// Reset properties the element being cascaded took from its parent by
/// `inherit`: their stored lengths already carry the parent's zoom. Sixteen
/// inline slots, spilling to the heap only past them.
#[derive(Default)]
struct InheritedResets { inline: [Option<PropertyId>; 16], len: usize, spill: Vec<PropertyId> }

impl InheritedResets {
    fn push(&mut self, id: PropertyId) {
        if self.len < self.inline.len() { self.inline[self.len] = Some(id); self.len += 1; } else { self.spill.push(id); }
    }
    fn contains(&self, id: PropertyId) -> bool {
        self.inline[..self.len].contains(&Some(id)) || self.spill.contains(&id)
    }
}

thread_local! {
    /// One entry per open [`ResetScope`]; nested cascades (a recursive child,
    /// work stolen while a parallel join waits) push and pop their own.
    static INHERITED_RESETS: std::cell::RefCell<Vec<InheritedResets>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Scopes the inherited-reset record to one element's cascade: opened when
/// `cascade::apply_cascade_node` starts, popped when it returns, so nothing
/// recorded for one element can reach another.
pub(crate) struct ResetScope(());

impl ResetScope {
    pub(crate) fn open() -> Self {
        INHERITED_RESETS.with(|stack| stack.borrow_mut().push(InheritedResets::default()));
        Self(())
    }
}

impl Drop for ResetScope {
    fn drop(&mut self) {
        INHERITED_RESETS.with(|stack| { stack.borrow_mut().pop(); });
    }
}

/// `cascade::apply_inherit_at_cascade_position` on a reset property. Outside
/// a cascade (CSSOM sampling) there is no scope and nothing is recorded.
pub(crate) fn note_inherited_reset(id: PropertyId) {
    INHERITED_RESETS.with(|stack| if let Some(top) = stack.borrow_mut().last_mut() { top.push(id) });
}

/// Ends the element's record once its own and its state variants' zoom step
/// ran; its pseudo-elements' declarations record afresh.
pub(crate) fn clear_inherited_resets() {
    INHERITED_RESETS.with(|stack| if let Some(top) = stack.borrow_mut().last_mut() { *top = InheritedResets::default() });
}

fn inherited_reset(id: PropertyId) -> bool {
    INHERITED_RESETS.with(|stack| stack.borrow().last().is_some_and(|top| top.contains(id)))
}

#[cfg(test)]
pub(crate) mod step_entries {
    thread_local! { pub(super) static COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    /// Styles that entered the zoom step past its early return on this thread.
    pub(crate) fn take() -> usize { COUNT.with(|count| count.replace(0)) }
}

/// Length and rem factors for values set on the element and for values its
/// parent handed down.
#[derive(Clone, Copy, PartialEq)]
struct Factors {
    local: (f32, f32),
    inherited: (f32, f32),
    local_inherited: crate::types::InheritedPropertyMask,
}

impl Factors {
    fn of(&self, id: PropertyId) -> (f32, f32) {
        let mask = super::property_defs::inherited_property_mask(id);
        let from_parent = if mask != 0 {
            self.local_inherited & mask == 0
        } else {
            self.inherited != self.local && inherited_reset(id)
        };
        if from_parent { self.inherited } else { self.local }
    }
}

fn root_unit(unit: FontRelativeUnit) -> bool {
    matches!(unit, FontRelativeUnit::Rex | FontRelativeUnit::Rch | FontRelativeUnit::Ric
        | FontRelativeUnit::Rcap | FontRelativeUnit::Rlh)
}

/// Whether scaling by (f, rem) changes `length`.
fn length_scales(length: &CssLength) -> bool {
    match length {
        CssLength::Px(v) | CssLength::Vw(v) | CssLength::Vh(v) | CssLength::Vmin(v) | CssLength::Vmax(v)
        | CssLength::LogicalViewport(v, _) | CssLength::Rem(v) => *v != 0.0,
        CssLength::FontRelative(v, unit) => root_unit(*unit) && *v != 0.0,
        CssLength::Calc(terms) => terms[1] != 0.0 || terms[3] != 0.0 || terms[4] != 0.0 || terms[5] != 0.0,
        CssLength::CalcExpr(_) | CssLength::Min(_) | CssLength::Max(_) | CssLength::Clamp(_)
        | CssLength::FitContentArg(_) | CssLength::CalcSize(_) => true,
        _ => false,
    }
}

/// Multiplies the absolute and viewport components of `length` by `f` and
/// its root-font components by `rem`.
pub(crate) fn scale_length(length: &mut CssLength, f: f32, rem: f32) {
    match length {
        CssLength::Px(v) | CssLength::Vw(v) | CssLength::Vh(v) | CssLength::Vmin(v) | CssLength::Vmax(v)
        | CssLength::LogicalViewport(v, _) => *v *= f,
        CssLength::Rem(v) => *v *= rem,
        CssLength::FontRelative(v, unit) if root_unit(*unit) => *v *= rem,
        CssLength::Calc(terms) => {
            terms[1] *= f;
            terms[3] *= rem;
            terms[4] *= f;
            terms[5] *= f;
        }
        CssLength::CalcExpr(node) => scale_node(node, f, rem),
        CssLength::Min(args) | CssLength::Max(args) => {
            for arg in args.iter_mut() { scale_length(arg, f, rem); }
        }
        CssLength::Clamp(args) => for arg in args.iter_mut() { scale_length(arg, f, rem) },
        CssLength::FitContentArg(arg) => scale_length(arg, f, rem),
        CssLength::CalcSize(size) => {
            scale_node(&mut size.calculation, f, rem);
            if let Some(written) = size.specified.as_mut() {
                scale_node(&mut written.calculation, f, rem);
                match &mut written.basis {
                    crate::types::CalcSizeSpecifiedBasis::Length(sum) => scale_node(sum, f, rem),
                    crate::types::CalcSizeSpecifiedBasis::Nested(inner) => {
                        let mut nested = CssLength::CalcSize(Box::new(std::mem::replace(inner,
                            crate::types::CalcSize { basis: crate::types::CalcSizeBasis::Any,
                                calculation: CalcNode::Scalar(0.0, crate::types::CalcScalarUnit::Number),
                                specified: None })));
                        scale_length(&mut nested, f, rem);
                        if let CssLength::CalcSize(scaled) = nested { *inner = *scaled; }
                    }
                }
            }
        }
        // em, ex, ch, lh, ic, cap resolve against the zoomed font; container
        // units and percentages against used (zoomed) sizes. `anchor()`
        // resolves against laid-out (zoomed) anchors.
        _ => {}
    }
}

/// Every leaf length scales: sums, products with numbers and quotients of
/// lengths (`calc(10px / 1px)`) keep their meaning, and the comparison and
/// stepped functions (`sign`, `round`, `mod`, `hypot`) commute with scaling.
fn scale_node(node: &mut CalcNode, f: f32, rem: f32) {
    match node {
        CalcNode::Value(length) => scale_length(length, f, rem),
        CalcNode::Scalar(..) => {}
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b) | CalcNode::Quotient(a, b) => {
            scale_node(a, f, rem);
            scale_node(b, f, rem);
        }
        CalcNode::Mul(inner, _) | CalcNode::Div(inner, _) => scale_node(inner, f, rem),
        CalcNode::Function(_, args) => for arg in args { scale_node(arg, f, rem) },
    }
}

/// Scales the dimensions of a computed source string (border-image widths,
/// mask geometry, filter text, perspective, shapes).
fn scale_source(source: &mut String, f: f32, rem: f32) {
    if let std::borrow::Cow::Owned(scaled) = scale_text(source, f, rem, None) { *source = scaled; }
}

fn scale_text(source: &str, f: f32, rem: f32, matrix: Option<f32>) -> std::borrow::Cow<'_, str> {
    super::syntax::scale_dimensions(source, |unit| {
        let unit = unit.to_ascii_lowercase();
        match unit.as_str() {
            "px" | "cm" | "mm" | "q" | "in" | "pt" | "pc" | "vw" | "vh" | "vi" | "vb" | "vmin" | "vmax"
            | "svw" | "svh" | "svi" | "svb" | "svmin" | "svmax" | "lvw" | "lvh" | "lvi" | "lvb" | "lvmin"
            | "lvmax" | "dvw" | "dvh" | "dvi" | "dvb" | "dvmin" | "dvmax" => Some(f),
            "rem" | "rex" | "rch" | "ric" | "rcap" | "rlh" => Some(rem),
            _ => None,
        }
    }, matrix)
}

fn scale_track(track: &mut crate::types::GridTrackSize, f: f32, rem: f32) {
    use crate::types::GridTrackKind::{Fixed, FitContent};
    // `fit-content(<length>)` keeps its limit in `value` and `max_value`.
    if track.kind == Fixed || track.kind == FitContent && track.max_kind == Fixed { track.value *= f; }
    if track.min_kind == Fixed { track.min_value *= f; }
    if track.max_kind == Fixed { track.max_value *= f; }
    for length in [&mut track.calc_length, &mut track.min_calc_length, &mut track.max_calc_length]
        .into_iter().flatten() {
        scale_length(length, f, rem);
    }
}

fn scale_transform(transform: &mut crate::types::CssTransform, f: f32, rem: f32) {
    use crate::types::TransformOp;
    for op in &mut transform.ops {
        match op {
            TransformOp::Translate(x, y) => { scale_length(x, f, rem); scale_length(y, f, rem); }
            TransformOp::TranslateX(v) | TransformOp::TranslateY(v) | TransformOp::TranslateZ(v)
            | TransformOp::Perspective(v) => scale_length(v, f, rem),
            TransformOp::Matrix(_, _, _, _, e, ff) => { *e *= f; *ff *= f; }
            // Conjugated by the zoom: translations are lengths, the
            // perspective terms (m14, m24, m34; `perspective()` parses to
            // m34 = -1/d) are per length (WPT `zoom/transform-perspective`).
            TransformOp::Matrix3d(m) => {
                for index in 12..15 { m[index] *= f }
                for index in [3, 7, 11] { m[index] /= f }
            }
            _ => {}
        }
    }
}

fn transform_scales(transform: &crate::types::CssTransform) -> bool {
    use crate::types::TransformOp;
    transform.ops.iter().any(|op| matches!(op, TransformOp::Translate(..) | TransformOp::TranslateX(_)
        | TransformOp::TranslateY(_) | TransformOp::TranslateZ(_) | TransformOp::Perspective(_)
        | TransformOp::Matrix(..) | TransformOp::Matrix3d(_)))
}

fn scale_clip_path(clip: &mut crate::types::ClipPath, f: f32, rem: f32) {
    use crate::types::ShapeRadius;
    for length in [&mut clip.inset_top, &mut clip.inset_right, &mut clip.inset_bottom, &mut clip.inset_left,
        &mut clip.center_x, &mut clip.center_y] {
        scale_length(length, f, rem);
    }
    for radius in [&mut clip.circle_radius, &mut clip.ellipse_rx, &mut clip.ellipse_ry] {
        if let ShapeRadius::Length(length) = radius { scale_length(length, f, rem); }
    }
    for (x, y) in &mut clip.points { scale_length(x, f, rem); scale_length(y, f, rem); }
    if let Some(round) = &mut clip.polygon_round { scale_length(round, f, rem); }
    // css-shapes-2 `shape()`: every length of every command (WPT
    // css-masking `clip-path-shape-transition-with-zoom`).
    use crate::types::ShapeCommand;
    for command in &mut clip.shape {
        match command {
            ShapeCommand::Move { x, y, .. } | ShapeCommand::Line { x, y, .. } => {
                scale_length(x, f, rem);
                scale_length(y, f, rem);
            }
            ShapeCommand::HLine { x, .. } => scale_length(x, f, rem),
            ShapeCommand::VLine { y, .. } => scale_length(y, f, rem),
            ShapeCommand::Curve { x, y, c1, c2, .. } => {
                scale_length(x, f, rem);
                scale_length(y, f, rem);
                for control in std::iter::once(c1).chain(c2.as_mut()) {
                    scale_length(&mut control.x, f, rem);
                    scale_length(&mut control.y, f, rem);
                }
            }
            ShapeCommand::Smooth { x, y, c, .. } => {
                scale_length(x, f, rem);
                scale_length(y, f, rem);
                if let Some(control) = c {
                    scale_length(&mut control.x, f, rem);
                    scale_length(&mut control.y, f, rem);
                }
            }
            ShapeCommand::Arc { x, y, rx, ry, .. } => {
                for length in [x, y, rx].into_iter().chain(ry.as_mut()) { scale_length(length, f, rem); }
            }
            ShapeCommand::Close => {}
        }
    }
}

/// `path()` data is in CSS pixels, so it zooms with the box (WPT css-masking
/// `clip-path-path-with-zoom`: `zoom: 2` doubles the path).
fn scale_clip_path_data(style: &mut ComputedStyle, f: f32) {
    if f == 1.0 || !f.is_finite() { return; }
    let Some((path, _)) = style.rare.as_ref().and_then(|rare| rare.clip_path_data.as_ref()) else { return };
    let Some(scaled) = path.as_ref().clone().transform(tiny_skia::Transform::from_scale(f, f)) else { return };
    if let Some((path, _)) = style.rare_mut().clip_path_data.as_mut() {
        *path = std::sync::Arc::new(scaled);
    }
}

/// The zoom step (see the module comment for its place in the cascade).
/// `parent_zoom` is the parent's effective zoom (for a pseudo-element or a
/// state variant, its originating element's parent's), `root_zoom` the root
/// element's. A style whose zoom and parent zoom are both 1 returns at once.
#[inline(never)]
pub(crate) fn apply_effective_zoom(style: &mut ComputedStyle, parent_zoom: f32, root_zoom: f32) {
    let zoom = style.text.effective_zoom;
    if zoom == 1.0 && parent_zoom == 1.0 { return; }
    #[cfg(test)]
    step_entries::COUNT.with(|count| count.set(count.get() + 1));
    let ratio = zoom / parent_zoom;
    scale_style(style, Factors {
        local: (zoom, zoom / root_zoom),
        inherited: (ratio, ratio),
        local_inherited: style.local_inherited_properties,
    });
}

/// A highlight style an element takes whole from its parent's highlight
/// (css-pseudo-4 §3.5: every property of a highlight inherits from the
/// parent highlight, reset ones included) already carries the parent's
/// zoom. Across a zoom boundary the same step moves all of it, font size
/// too, by this element's zoom ÷ the parent's; `style` comes back as it is
/// when the zooms agree.
pub(crate) fn rezoomed(style: std::sync::Arc<ComputedStyle>, zoom: f32) -> std::sync::Arc<ComputedStyle> {
    let from = effective(&style);
    if from == zoom || !(from > 0.0) { return style; }
    let ratio = zoom / from;
    let mut style = (*style).clone();
    style.text.effective_zoom = zoom;
    if let CssLength::Px(size) = &mut style.font.font_size { *size *= ratio; }
    scale_style(&mut style, Factors { local: (ratio, ratio), inherited: (ratio, ratio),
        local_inherited: crate::types::InheritedPropertyMask::EMPTY });
    std::sync::Arc::new(style)
}

/// [`rezoomed`] over an element's inherited custom highlight list; the list
/// is shared unchanged when every style already has `zoom`.
pub(crate) fn rezoomed_highlights(list: Option<std::sync::Arc<[(u32, std::sync::Arc<ComputedStyle>)]>>, zoom: f32)
    -> Option<std::sync::Arc<[(u32, std::sync::Arc<ComputedStyle>)]>> {
    let list = list?;
    if list.iter().all(|(_, style)| effective(style) == zoom) { return Some(list); }
    Some(list.iter().map(|(name, style)| (*name, rezoomed(style.clone(), zoom))).collect())
}

/// The body of the zoom step: every length scaled by `factors`.
fn scale_style(style: &mut ComputedStyle, factors: Factors) {
    let of = |id: PropertyId| factors.of(id);
    let moves = |(f, rem): (f32, f32)| f != 1.0 || rem != 1.0;

    // One CssLength field per entry. A group is copied only when one of its
    // fields changes, so inherited groups stay shared below a zoom boundary.
    macro_rules! lengths {
        ($group:expr, [$(($id:ident, $field:ident)),* $(,)?]) => {
            if false $(|| (moves(of(PropertyId::$id)) && length_scales(&$group.$field)))* {
                let group = &mut *$group;
                $( { let (f, rem) = of(PropertyId::$id); scale_length(&mut group.$field, f, rem); } )*
            }
        };
    }
    lengths!(style.box_, [(Width, width), (Height, height), (MinWidth, min_width), (MaxWidth, max_width),
        (MinHeight, min_height), (MaxHeight, max_height), (Top, top), (Right, right), (Bottom, bottom),
        (Left, left), (ContainIntrinsicWidth, contain_intrinsic_width),
        (ContainIntrinsicHeight, contain_intrinsic_height), (ObjectPosition, object_position_x),
        (ObjectPosition, object_position_y), (TextDecorationThickness, text_decoration_thickness)]);
    {
        let (f, rem) = of(PropertyId::VerticalAlign);
        if moves((f, rem)) && matches!(&style.box_.vertical_align,
            crate::types::VerticalAlign::Length(length) if length_scales(length)) {
            if let crate::types::VerticalAlign::Length(length) = &mut style.box_.vertical_align {
                scale_length(length, f, rem);
            }
        }
        let (f, _) = of(PropertyId::Clip);
        if f != 1.0 && let Some(rect) = style.box_.clip_rect {
            style.box_.clip_rect = Some(rect.map(|side| if side == f32::MAX { side } else { side * f }));
        }
    }
    lengths!(style.spacing, [(MarginTop, margin_top), (MarginRight, margin_right),
        (MarginBottom, margin_bottom), (MarginLeft, margin_left), (PaddingTop, padding_top),
        (PaddingRight, padding_right), (PaddingBottom, padding_bottom), (PaddingLeft, padding_left)]);
    lengths!(style.border, [(BorderTopWidth, border_top_width), (BorderRightWidth, border_right_width),
        (BorderBottomWidth, border_bottom_width), (BorderLeftWidth, border_left_width),
        (BorderTopLeftRadius, border_radius), (BorderTopLeftRadius, border_top_left_radius),
        (BorderTopRightRadius, border_top_right_radius), (BorderBottomLeftRadius, border_bottom_left_radius),
        (BorderBottomRightRadius, border_bottom_right_radius), (BorderTopLeftRadius, border_top_left_radius_y),
        (BorderTopRightRadius, border_top_right_radius_y),
        (BorderBottomRightRadius, border_bottom_right_radius_y),
        (BorderBottomLeftRadius, border_bottom_left_radius_y), (OutlineWidth, outline_width),
        (OutlineOffset, outline_offset)]);
    for (id, which) in [(PropertyId::BorderImageWidth, 0), (PropertyId::BorderImageOutset, 1)] {
        let (f, rem) = of(id);
        if !moves((f, rem)) { continue; }
        let source = if which == 0 { &style.border.border_image_width } else { &style.border.border_image_outset };
        if let std::borrow::Cow::Owned(scaled) = scale_text(source, f, rem, None) {
            if which == 0 { style.border.border_image_width = scaled; } else { style.border.border_image_outset = scaled; }
        }
    }
    lengths!(style.text, [(TextIndent, text_indent), (TextUnderlineOffset, text_underline_offset)]);
    {
        let (f, rem) = of(PropertyId::TabSize);
        if moves((f, rem)) && matches!(&style.text.tab_size,
            crate::types::TabSize::Length(length) if length_scales(length)) {
            if let crate::types::TabSize::Length(length) = &mut style.text.tab_size { scale_length(length, f, rem); }
        }
    }
    // `font_size` is zoomed where it is computed (module comment, step 2).
    lengths!(style.font, [(LineHeight, line_height), (LetterSpacing, letter_spacing),
        (WordSpacing, word_spacing)]);
    lengths!(style.background, [(BackgroundSize, background_size_w), (BackgroundSize, background_size_h),
        (BackgroundPositionX, background_position_x), (BackgroundPositionY, background_position_y),
        (BackgroundImage, gradient_radial_radius_x), (BackgroundImage, gradient_radial_radius_y),
        (BackgroundImage, gradient_radial_position_x), (BackgroundImage, gradient_radial_position_y)]);
    lengths!(style.layout, [(FlexBasis, flex_basis), (RowGap, gap), (RowGap, row_gap), (ColumnGap, column_gap),
        (ColumnWidth, column_width), (ColumnRuleWidth, column_rule_width), (RowRuleWidth, row_rule_width),
        (ColumnHeight, column_height)]);
    for (id, columns) in [(PropertyId::GridAutoColumns, true), (PropertyId::GridAutoRows, false)] {
        let (f, rem) = of(id);
        if moves((f, rem)) {
            let track = if columns { &mut style.layout.grid_auto_columns } else { &mut style.layout.grid_auto_rows };
            scale_track(track, f, rem);
        }
    }
    {
        let (f, rem) = of(PropertyId::BoxShadow);
        if moves((f, rem)) && !style.effects.box_shadow.is_empty() {
            for shadow in &mut style.effects.box_shadow {
                shadow.offset_x *= f; shadow.offset_y *= f; shadow.blur *= f; shadow.spread *= f;
            }
        }
        let (f, rem) = of(PropertyId::Transform);
        if moves((f, rem)) && transform_scales(&style.effects.css_transform) {
            scale_transform(&mut style.effects.css_transform, f, rem);
            style.effects.transform = style.effects.css_transform.computed_source();
        }
        let (f, rem) = of(PropertyId::Translate);
        if moves((f, rem)) && transform_scales(&style.effects.css_translate) {
            scale_transform(&mut style.effects.css_translate, f, rem);
        }
        let (f, rem) = of(PropertyId::Perspective);
        if moves((f, rem)) {
            if let std::borrow::Cow::Owned(scaled) = scale_text(&style.effects.perspective, f, rem, None) {
                style.effects.perspective = scaled;
            }
        }
        let (f, _) = of(PropertyId::Filter);
        if f != 1.0 && style.effects.css_filter.ops.iter().any(|op|
            matches!(op, crate::types::FilterOp::Blur(_) | crate::types::FilterOp::DropShadow { .. })) {
            for op in &mut style.effects.css_filter.ops {
                match op {
                    crate::types::FilterOp::Blur(radius) => *radius *= f,
                    crate::types::FilterOp::DropShadow { dx, dy, blur, .. } => { *dx *= f; *dy *= f; *blur *= f; }
                    _ => {}
                }
            }
        }
        let (f, rem) = of(PropertyId::ClipPath);
        if moves((f, rem)) && style.effects.clip_path.source.is_some() {
            scale_clip_path(&mut style.effects.clip_path, f, rem);
            scale_clip_path_data(style, f);
        }
    }
    {
        let (f, _) = of(PropertyId::TextShadow);
        if f != 1.0 && !style.text_shadow.is_empty() {
            let mut shadows = style.text_shadow.to_vec();
            for shadow in &mut shadows { shadow.offset_x *= f; shadow.offset_y *= f; shadow.blur *= f; }
            style.text_shadow = shadows.into();
        }
    }
    {
        let (f, rem) = of(PropertyId::BorderSpacing);
        scale_length(&mut style.border_spacing_h, f, rem);
        scale_length(&mut style.border_spacing_v, f, rem);
        for (id, length) in [(PropertyId::ScrollPaddingTop, &mut style.scroll_padding_top),
            (PropertyId::ScrollPaddingRight, &mut style.scroll_padding_right),
            (PropertyId::ScrollPaddingBottom, &mut style.scroll_padding_bottom),
            (PropertyId::ScrollPaddingLeft, &mut style.scroll_padding_left),
            (PropertyId::ScrollMarginTop, &mut style.scroll_margin_top),
            (PropertyId::ScrollMarginRight, &mut style.scroll_margin_right),
            (PropertyId::ScrollMarginBottom, &mut style.scroll_margin_bottom),
            (PropertyId::ScrollMarginLeft, &mut style.scroll_margin_left),
            (PropertyId::ShapeMargin, &mut style.shape_margin)] {
            let (f, rem) = of(id);
            scale_length(length, f, rem);
        }
        for (id, source) in [(PropertyId::ShapeOutside, &mut style.shape_outside),
            (PropertyId::OffsetPath, &mut style.offset_path),
            (PropertyId::OverflowClipMargin, &mut style.overflow_clip_margin)] {
            let (f, rem) = of(id);
            if moves((f, rem)) { scale_source(source, f, rem); }
        }
    }
    // Rare storage is scaled only where it exists; a style without it has
    // none of these values set.
    if style.rare.is_none() { return; }
    let rare = style.rare_mut();
    {
        let (f, rem) = of(PropertyId::WebkitTextStrokeWidth);
        scale_length(&mut rare.text_stroke_width, f, rem);
        let (f, rem) = of(PropertyId::StrokeWidth);
        if let Some(width) = &mut rare.svg_stroke_width { scale_length(width, f, rem); }
        let (f, rem) = of(PropertyId::StrokeDashoffset);
        if let Some(offset) = &mut rare.svg_stroke_dashoffset { scale_length(offset, f, rem); }
        let (f, rem) = of(PropertyId::StrokeDasharray);
        if let Some(values) = &mut rare.svg_stroke_dasharray {
            for value in std::sync::Arc::make_mut(values) { scale_length(value, f, rem); }
        }
        let (f, rem) = of(PropertyId::TransformOrigin);
        if let Some(origin) = &mut rare.transform_origin {
            let origin = std::sync::Arc::make_mut(origin);
            for length in [&mut origin.x, &mut origin.y, &mut origin.z] { scale_length(length, f, rem); }
        }
        let (f, rem) = of(PropertyId::PerspectiveOrigin);
        if let Some(values) = &mut rare.perspective_origin {
            for value in std::sync::Arc::make_mut(values) { scale_length(value, f, rem); }
        }
        let (f, rem) = of(PropertyId::ClipPath);
        if let Some((x, y)) = &mut rare.clip_path_inset_round {
            for value in x.iter_mut().chain(y.iter_mut()) { scale_length(value, f, rem); }
        }
        let (f, rem) = of(PropertyId::Filter);
        if moves((f, rem)) { scale_source(&mut rare.filter, f, rem); }
        let (f, rem) = of(PropertyId::BackdropFilter);
        if moves((f, rem)) { scale_source(&mut rare.backdrop_filter, f, rem); }
        let (f, rem) = of(PropertyId::MaskPosition);
        if moves((f, rem)) { scale_source(&mut rare.mask_position, f, rem); }
        let (f, rem) = of(PropertyId::MaskSize);
        if moves((f, rem)) { scale_source(&mut rare.mask_size, f, rem); }
        for (id, tracks) in [(PropertyId::GridAutoColumns, &mut rare.grid_auto_columns_tail),
            (PropertyId::GridAutoRows, &mut rare.grid_auto_rows_tail),
            (PropertyId::GridTemplateColumns, &mut rare.grid_template_columns),
            (PropertyId::GridTemplateRows, &mut rare.grid_template_rows),
            (PropertyId::GridTemplateColumns, &mut rare.auto_repeat_columns),
            (PropertyId::GridTemplateRows, &mut rare.auto_repeat_rows)] {
            let (f, rem) = of(id);
            if moves((f, rem)) { for track in tracks { scale_track(track, f, rem); } }
        }
        let path_length = of(PropertyId::SvgPathLength);
        if moves(path_length)
            && let Some(path) = &mut rare.svg_path
            && path.path_length.is_some()
        {
            if let Some(length) = &mut std::sync::Arc::make_mut(path).path_length {
                scale_length(length, path_length.0, path_length.1);
            }
        }
        let svg = of(PropertyId::SvgX);
        if moves(svg) {
            for source in rare.svg_geometry.iter_mut().flatten() {
                if let std::borrow::Cow::Owned(scaled) = scale_text(source, svg.0, svg.1, None) {
                    *source = scaled.into_boxed_str();
                }
            }
        }
        let (f, rem) = of(PropertyId::TextDecorationInset);
        if let Some(inset) = &mut rare.text_decoration_inset
            && let crate::types::TextDecorationInset::Lengths(..) = &**inset {
            if let crate::types::TextDecorationInset::Lengths(start, end) = std::sync::Arc::make_mut(inset) {
                scale_length(start, f, rem);
                scale_length(end, f, rem);
            }
        }
        let (f, rem) = of(PropertyId::FlowTolerance);
        if let crate::types::FlowTolerance::Length(length) = &mut rare.flow_tolerance { scale_length(length, f, rem); }
        let (f, rem) = of(PropertyId::BlockStepSize);
        if let Some(step) = &mut rare.block_step_size { scale_length(step, f, rem); }
        if let Some(motion) = &mut rare.motion {
            let (f, rem) = of(PropertyId::OffsetDistance);
            scale_length(&mut motion.distance, f, rem);
            let (f, rem) = of(PropertyId::OffsetAnchor);
            if let Some((x, y)) = &mut motion.anchor { scale_length(x, f, rem); scale_length(y, f, rem); }
            let (f, rem) = of(PropertyId::OffsetPosition);
            if let crate::types::OffsetPosition::At(x, y) = &mut motion.position {
                scale_length(x, f, rem);
                scale_length(y, f, rem);
            }
            let (f, rem) = of(PropertyId::OffsetPath);
            match &mut motion.path {
                crate::types::OffsetPath::Ray { at: Some((x, y)), .. } => {
                    scale_length(x, f, rem);
                    scale_length(y, f, rem);
                }
                crate::types::OffsetPath::Shape(clip) => scale_clip_path(clip, f, rem),
                _ => {}
            }
        }
        let (f, rem) = of(PropertyId::OverflowClipMarginTop);
        if moves((f, rem)) && let Some(sides) = &mut rare.overflow_clip_margin_sides {
            for side in sides.iter_mut() { scale_source(side, f, rem); }
        }
        let (f, rem) = of(PropertyId::AnimationRangeStart);
        if moves((f, rem)) && let Some(range) = &mut rare.animation_range {
            scale_source(&mut range.0, f, rem);
            scale_source(&mut range.1, f, rem);
        }
        let (f, rem) = of(PropertyId::ViewTimelineInset);
        if moves((f, rem)) && let Some(timeline) = &mut rare.view_timeline
            && let std::borrow::Cow::Owned(scaled) = scale_text(timeline, f, rem, None) {
            *timeline = scaled.into_boxed_str();
        }
        let (f, rem) = of(PropertyId::BackgroundPosition);
        if moves((f, rem)) {
            for layer in &mut rare.additional_background_layers {
                for length in [&mut layer.position_x, &mut layer.position_y, &mut layer.size_w, &mut layer.size_h,
                    &mut layer.gradient_radial_radius_x, &mut layer.gradient_radial_radius_y,
                    &mut layer.gradient_radial_position_x, &mut layer.gradient_radial_position_y] {
                    scale_length(length, f, rem);
                }
            }
        }
    }
    super::fill_stroke::zoom_lengths(style, &of);
}

/// getComputedStyle reports unzoomed values (css-viewport-1 §5; WPT
/// `computedStyle-zoom`): every px dimension of a serialized computed or
/// resolved value, and a matrix's translation, is divided by the effective
/// zoom. Numbers, percentages and custom properties are left alone.
pub(crate) fn unzoom_serialized(property: &str, value: String, zoom: f32) -> String {
    if zoom == 1.0 || property.starts_with("--") || property == "zoom" { return value; }
    let inverse = 1.0 / zoom;
    match scale_text(&value, inverse, inverse, Some(inverse)) {
        std::borrow::Cow::Owned(scaled) => scaled,
        std::borrow::Cow::Borrowed(_) => value,
    }
}

/// Keyframes hold declared values, but every sample lands on a computed
/// style whose lengths already carry the element's effective zoom (and the
/// underlying values that fill implicit keyframes are read from it). Brings
/// one declared keyframe value into that zoomed space, as the cascade's zoom
/// step would: lengths by `zoom`, root-font units by `zoom / root_zoom`, a
/// matrix's translation by `zoom` (WPT `zoom/matrix-zoom-anim`). `None` when
/// nothing changes. Substitution functions must be resolved first.
pub(crate) fn zoom_declared_value(property: &str, value: &str, zoom: f32, root_zoom: f32) -> Option<String> {
    let rem = zoom / root_zoom;
    if zoom == 1.0 && rem == 1.0 || property.starts_with("--") || property.eq_ignore_ascii_case("zoom") {
        return None;
    }
    if property.eq_ignore_ascii_case("clip-path") && zoom != 1.0
        && let Some(scaled) = super::clip_path_value::zoom_path(value, zoom)
    {
        return Some(scaled);
    }
    match scale_text(value, zoom, rem, Some(zoom)) {
        std::borrow::Cow::Owned(scaled) => Some(scaled),
        std::borrow::Cow::Borrowed(_) => None,
    }
}
