//! `CssLength` and the calc node.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Length ──────────────────────────────────────────────────────────────

thread_local! {
    static VIEWPORT_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn note_viewport_read() { VIEWPORT_READ.with(|read| read.set(true)); }

/// Records a viewport read made by layout itself rather than by a length
/// (e.g. the ICB height fallback of an orthogonal flow).
pub(crate) fn note_layout_viewport_read() { note_viewport_read(); }

/// Starts recording viewport reads for one box; returns the enclosing box's
/// record, which `finish_viewport_reads` restores.
pub(crate) fn begin_viewport_reads() -> bool { VIEWPORT_READ.with(|read| read.replace(false)) }

/// Ends a box's record and returns whether its lengths read the viewport.
pub(crate) fn finish_viewport_reads(enclosing: bool) -> bool { VIEWPORT_READ.with(|read| read.replace(enclosing)) }

#[derive(Clone, Debug, PartialEq)]
pub enum CssLength {
    Px(f32),
    Em(f32),
    Rem(f32),
    FontRelative(f32, FontRelativeUnit),
    Percent(f32),
    /// Viewport-width percentage (1vw = 1% of viewport width).
    Vw(f32),
    /// Viewport-height percentage (1vh = 1% of viewport height).
    Vh(f32),
    /// Logical viewport units keep their authored axis and viewport family.
    LogicalViewport(f32, LogicalViewportUnit),
    /// `vmin` — 1% of the SMALLER viewport axis (CSS Values 4 §6.1.2).
    ///
    /// ⛔ Its own variant because it is not expressible as `Vw` or `Vh`: which
    /// axis it follows depends on the viewport's shape at resolve time. Both
    /// `vmin` and `vmax` used to parse to `Vw`, commented "approx" — which is
    /// simply the wrong axis on any landscape viewport, the common case.
    Vmin(f32),
    /// `vmax` — 1% of the LARGER viewport axis.
    Vmax(f32),
    /// Query-container units retain their axis until layout selects an eligible ancestor.
    Cqw(f32),
    Cqh(f32),
    Cqi(f32),
    Cqb(f32),
    Cqmin(f32),
    Cqmax(f32),
    // ── The four rare variants below are BOXED, and the reason is size ──
    // `CssLength` appears 53 times in `ComputedStyle`, so its width dominates:
    // an inline `Calc([f32; 6])` (24 bytes) or a three-Box `Clamp` (24 bytes)
    // made every length 32 bytes and `ComputedStyle` 3352. Every element owns
    // one, so a 100k-node page carried ~335 MB of style — and the cascade
    // recurses with several of them live per frame, which is what limited
    // nesting depth. Boxing the rare shapes costs one allocation on the few
    // lengths that use them and takes the common ones to 16 bytes.
    /// `calc()` — linear combination [percent, px, em, rem, vw, vh].
    /// Positive zero relative slots are absent; authored zero relative terms
    /// that need a basis remain in a `CalcExpr` instead.
    Calc(Box<[f32; 6]>),
    /// `calc()` with non-linear parts (min/max nested inside calc).
    CalcExpr(Box<CalcNode>),
    /// `min()` — resolves to the smallest value.
    Min(Box<Vec<CssLength>>),
    /// `max()` — resolves to the largest value.
    Max(Box<Vec<CssLength>>),
    /// `clamp(min, val, max)` — resolves to val clamped between min and max.
    Clamp(Box<[CssLength; 3]>),
    Auto,
    Zero,
    /// `content` — size from the content, ignoring any specified size. Legal on
    /// `flex-basis` only (Flexbox §7.2.3); it is not a length and resolves to
    /// nothing, so the consumer has to branch on it.
    Content,
    /// The intrinsic sizing keywords (CSS Sizing §5). Like `content` they are
    /// not lengths — a consumer that cannot measure content treats them as
    /// `auto`, which is what `is_auto` reports, and one that CAN measure
    /// matches the variant first.
    MinContent,
    MaxContent,
    FitContent,
    /// CSS Sizing 4 `stretch`: the margin box fills the containing block.
    Stretch,
    /// `fit-content(<length-percentage>)` — the FUNCTION form, css-sizing-3
    /// §6.1, which is `max(min-content, min(max-content, <argument>))`. It
    /// carries an argument, so it cannot share the `FitContent` keyword's
    /// variant; like the keywords it is not a length, and a consumer that
    /// cannot measure content falls back to `auto`.
    FitContentArg(Box<CssLength>),
    /// A value containing `anchor()` or `anchor-size()` (css-anchor-position-1
    /// §3–4), kept as source text. The functions resolve against laid-out
    /// anchor boxes, so the value is substituted when its positioned box is
    /// placed (`layout::anchor`). Until then, and when no acceptable anchor
    /// exists and there is no fallback, it behaves as `auto`.
    Anchor(Box<AnchorLength>),
    /// css-values-5 §6.2 `calc-size(<basis>, <calculation>)`. Like the
    /// sizing keywords it is not a length unless its basis is `any`; a
    /// consumer that cannot size from the basis treats it as `auto`.
    CalcSize(Box<CalcSize>),
    None,
}

/// The basis of a `calc-size()` in canonical form (css-values-5 §6.2.1): a
/// nested `calc-size()` or a length basis is substituted into the
/// calculation, which leaves a sizing keyword or `any`. The specified form
/// is kept beside it for serialization (`CalcSize::specified`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// `Content` is `flex-basis` only (css-values-5 §6.2: a basis keyword is
/// valid where the property accepts it).
pub enum CalcSizeBasis { Any, Auto, MinContent, MaxContent, FitContent, Stretch, Content }

impl CalcSizeBasis {
    pub fn as_css_str(self) -> &'static str {
        match self {
            Self::Any => "any", Self::Auto => "auto", Self::MinContent => "min-content",
            Self::MaxContent => "max-content", Self::FitContent => "fit-content", Self::Stretch => "stretch",
            Self::Content => "content",
        }
    }
    /// The sizing keyword the basis names (`None` for `any`).
    pub fn keyword(self) -> Option<CssLength> {
        Some(match self {
            Self::Any => return None,
            Self::Auto => CssLength::Auto,
            Self::MinContent => CssLength::MinContent,
            Self::MaxContent => CssLength::MaxContent,
            Self::FitContent => CssLength::FitContent,
            Self::Stretch => CssLength::Stretch,
            Self::Content => CssLength::Content,
        })
    }
}

/// `calc-size()` (css-values-5 §6.2): `size` in the calculation is
/// `CalcNode::Scalar(k, CalcScalarUnit::Size)`, k times the basis' size.
#[derive(Clone, Debug, PartialEq)]
pub struct CalcSize {
    pub basis: CalcSizeBasis,
    pub calculation: CalcNode,
    /// The value as specified when its basis is a length or a nested
    /// `calc-size()`, which serializes as written (Chrome 155 keeps both in
    /// the specified and the computed value; WPT `calc-size-parsing`).
    /// `basis`/`calculation` hold the canonical form layout and
    /// interpolation use. `None` for a keyword or `any` basis.
    pub specified: Option<Box<CalcSizeSpecified>>,
}

/// A `calc-size()` as written: its basis and its own calculation.
#[derive(Clone, Debug, PartialEq)]
pub struct CalcSizeSpecified {
    pub basis: CalcSizeSpecifiedBasis,
    pub calculation: CalcNode,
}

/// A non-keyword `calc-size()` basis as written.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcSizeSpecifiedBasis {
    Length(CalcNode),
    Nested(CalcSize),
}

impl CalcSize {
    /// The value with `size` replaced by the basis' used size in pixels,
    /// resolved like any calculation (percentages against the containing
    /// block).
    pub fn with_size(&self, size: f32) -> CssLength {
        CssLength::CalcExpr(Box::new(self.calculation.substitute_size(&CalcNode::Value(CssLength::Px(size)))))
    }
    /// The basis when it is an intrinsic sizing keyword.
    pub fn intrinsic_basis(&self) -> Option<CssLength> {
        matches!(self.basis, CalcSizeBasis::MinContent | CalcSizeBasis::MaxContent | CalcSizeBasis::FitContent)
            .then(|| self.basis.keyword()).flatten()
    }
}

/// The source of an anchor-dependent value, and whether it acts as `auto`
/// until resolved: insets and sizes do, margins (initial value 0) do not.
///
/// Live values are counted so layout can skip the anchor walks whenever no
/// stylesheet or style in the process holds one (`anchor_lengths_live`).
#[derive(Debug, PartialEq)]
pub struct AnchorLength {
    source: String,
    auto: bool,
    /// The tree scope of the declaration that set the value, for its
    /// tree-scoped references (css-scoping-1 §3.5): `css::tree_scope`'s raw
    /// encoding, 0 until the cascade stamps it (read as the document). Part
    /// of equality, so equal sources from two trees never compare equal.
    scope: u32,
}

static LIVE_ANCHOR_LENGTHS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn anchor_lengths_live() -> bool {
    LIVE_ANCHOR_LENGTHS.load(std::sync::atomic::Ordering::Relaxed) != 0
}

impl AnchorLength {
    pub fn new(source: String, auto: bool) -> Self {
        LIVE_ANCHOR_LENGTHS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { source, auto, scope: 0 }
    }
    pub fn source(&self) -> &str { &self.source }
    pub fn auto(&self) -> bool { self.auto }
    /// The declaring tree scope (0 = the document).
    pub(crate) fn tree_scope(&self) -> u32 { crate::css::tree_scope::decode(self.scope) }
    pub(crate) fn raw_scope(&self) -> u32 { self.scope }
    pub(crate) fn set_raw_scope(&mut self, raw: u32) { self.scope = raw; }
}

impl Clone for AnchorLength {
    fn clone(&self) -> Self {
        let mut copy = Self::new(self.source.clone(), self.auto);
        copy.scope = self.scope;
        copy
    }
}

impl Drop for AnchorLength {
    fn drop(&mut self) {
        LIVE_ANCHOR_LENGTHS.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A computed anchor-positioning keyword value (`position-area`,
/// `position-try-fallbacks`) in canonical serialization, counted with the
/// anchor lengths because it too needs the anchor placement walk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorText(Option<Box<AnchorLength>>);

/// `position-try-order` (css-anchor-position-1 §5.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PositionTryOrder { #[default] Normal, MostWidth, MostHeight, MostBlockSize, MostInlineSize }

impl PositionTryOrder {
    pub fn parse(value: &str) -> Option<Self> {
        let keyword = crate::css::syntax::keyword_token(value)?;
        [Self::Normal, Self::MostWidth, Self::MostHeight, Self::MostBlockSize, Self::MostInlineSize]
            .into_iter().find(|order| keyword.eq_ignore_ascii_case(order.as_css_str()))
    }
    pub fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal", Self::MostWidth => "most-width", Self::MostHeight => "most-height",
            Self::MostBlockSize => "most-block-size", Self::MostInlineSize => "most-inline-size",
        }
    }
}

impl AnchorText {
    pub const NONE: Self = Self(None);
    pub fn new(serialized: String) -> Self {
        Self(Some(Box::new(AnchorLength::new(serialized, true))))
    }
    pub fn is_none(&self) -> bool { self.0.is_none() }
    /// The computed value; `none` when unset.
    pub fn as_str(&self) -> &str { self.0.as_ref().map_or("none", |value| value.source()) }
    /// The declaring tree scope (0 = the document), see `AnchorLength`.
    pub(crate) fn tree_scope(&self) -> u32 { self.0.as_ref().map_or(0, |value| value.tree_scope()) }
    pub(crate) fn value_mut(&mut self) -> Option<&mut AnchorLength> { self.0.as_deref_mut() }
    pub(crate) fn value(&self) -> Option<&AnchorLength> { self.0.as_deref() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontRelativeUnit {
    Ex, Ch, Ic, Cap, Rex, Rch, Ric, Rcap,
    /// `lh`/`rlh` (css-values-4 §6.1.1): the element's (root's) computed
    /// `line-height`, with `normal` taken from the first available font.
    Lh, Rlh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalViewportUnit { Vi, Vb, Svi, Svb, Lvi, Lvb, Dvi, Dvb }

impl LogicalViewportUnit {
    pub(crate) fn from_css_str(unit: &str) -> Option<Self> {
        [Self::Vi, Self::Vb, Self::Svi, Self::Svb, Self::Lvi, Self::Lvb, Self::Dvi, Self::Dvb]
            .into_iter().find(|candidate| unit.eq_ignore_ascii_case(candidate.as_css_str()))
    }
    pub(crate) fn physical_unit(self, axes: ViewportAxes) -> &'static str {
        if self.width(axes) { "vw" } else { "vh" }
    }
    pub fn as_css_str(self) -> &'static str {
        match self {
            Self::Vi => "vi", Self::Vb => "vb", Self::Svi => "svi", Self::Svb => "svb",
            Self::Lvi => "lvi", Self::Lvb => "lvb", Self::Dvi => "dvi", Self::Dvb => "dvb",
        }
    }
    fn inline(self) -> bool { matches!(self, Self::Vi | Self::Svi | Self::Lvi | Self::Dvi) }
    fn width(self, axes: ViewportAxes) -> bool { self.inline() != (axes == ViewportAxes::Vertical) }
}

/// The styled box's axes, independent of query-container fallback axes.
/// No-element callers use the initial horizontal-tb writing mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewportAxes { #[default] Horizontal, Vertical }

impl From<WritingMode> for ViewportAxes {
    fn from(mode: WritingMode) -> Self {
        if mode == WritingMode::HorizontalTB { Self::Horizontal } else { Self::Vertical }
    }
}

impl FontRelativeUnit {
    pub fn as_css_str(self) -> &'static str {
        match self {
            Self::Ex => "ex", Self::Ch => "ch", Self::Ic => "ic", Self::Cap => "cap",
            Self::Rex => "rex", Self::Rch => "rch", Self::Ric => "ric", Self::Rcap => "rcap",
            Self::Lh => "lh", Self::Rlh => "rlh",
        }
    }
}

/// Ratios to the em of the first available font, before font-size scaling.
#[derive(Clone, Copy, Debug, Default)]
pub struct FontRelativeRatios {
    pub ex: Option<f32>,
    pub ch: Option<f32>,
    pub ic: Option<f32>,
    pub cap: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FontRelativeMetrics {
    pub current: FontRelativeRatios,
    pub root: FontRelativeRatios,
    /// The element's computed `line-height` for `lh`; `None` uses the
    /// fontless `normal` fallback.
    pub line_height: Option<LineHeightBasis>,
    /// The root element's computed `line-height` for `rlh`.
    pub root_line_height: Option<LineHeightBasis>,
}

/// A computed `line-height` as `per_em × font-size + px`: numbers, `em`,
/// percentages and `normal` scale with the font size, absolute lengths do not.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineHeightBasis {
    pub per_em: f32,
    pub px: f32,
}

impl LineHeightBasis {
    /// The basis of a computed `line-height` that needs no font metrics.
    /// `lh` inside `line-height` (and anything context-dependent) has none.
    pub fn of_computed(line_height: &CssLength) -> Option<Self> {
        match line_height {
            CssLength::Em(n) => Some(Self { per_em: *n, px: 0.0 }),
            CssLength::Percent(p) => Some(Self { per_em: p / 100.0, px: 0.0 }),
            CssLength::Px(px) => Some(Self { per_em: 0.0, px: *px }),
            CssLength::Zero => Some(Self::default()),
            CssLength::Calc(terms) if terms[3] == 0.0 && terms[4] == 0.0 && terms[5] == 0.0 =>
                Some(Self { per_em: terms[0] / 100.0 + terms[2], px: terms[1] }),
            _ => None,
        }
    }

    fn resolve(self, em: f32) -> f32 { self.per_em * em + self.px }
}

impl FontRelativeMetrics {
    // CSS Values fallback measures when no usable font metric is supplied.
    const FALLBACK_X_HEIGHT: f32 = 0.5;
    const FALLBACK_ZERO_ADVANCE: f32 = 0.5;
    const FALLBACK_IDEOGRAPH_ADVANCE: f32 = 1.0;
    // Fontless compatibility callers have no ascent metric either.
    const FONTLESS_CAP_HEIGHT: f32 = 1.0;
    // `line-height: normal` without a measured font (CSS 2 §10.8.1 suggests
    // 1.0–1.2).
    const FONTLESS_NORMAL_LINE_HEIGHT: f32 = 1.2;

    fn resolve(&self, unit: FontRelativeUnit, font_px: f32, root_px: f32) -> f32 {
        use FontRelativeUnit::*;
        let (ratios, em) = match unit {
            Rex | Rch | Ric | Rcap => (&self.root, root_px),
            Lh => return self.line_height.map_or(Self::FONTLESS_NORMAL_LINE_HEIGHT * font_px,
                |basis| basis.resolve(font_px)),
            Rlh => return self.root_line_height.map_or(Self::FONTLESS_NORMAL_LINE_HEIGHT * root_px,
                |basis| basis.resolve(root_px)),
            _ => (&self.current, font_px),
        };
        let ratio = match unit {
            Ex | Rex => ratios.ex.unwrap_or(Self::FALLBACK_X_HEIGHT),
            Ch | Rch => ratios.ch.unwrap_or(Self::FALLBACK_ZERO_ADVANCE),
            Ic | Ric => ratios.ic.unwrap_or(Self::FALLBACK_IDEOGRAPH_ADVANCE),
            Cap | Rcap => ratios.cap.unwrap_or(Self::FONTLESS_CAP_HEIGHT),
            Lh | Rlh => unreachable!("line-height units return above"),
        };
        ratio * em
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QueryContainerSizes {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub inline: Option<f32>,
    pub block: Option<f32>,
    pub fallback_vertical: bool,
}

impl QueryContainerSizes {
    /// `cqi`'s basis. css-conditional-5: container units use the axes of the
    /// element they are used on (WPT `container-units-selection.html`), so a
    /// vertical element's `cqi` is the nearest height-accepting container's
    /// height. `width`/`height` are only recorded by containers that accept
    /// queries on that physical axis; `inline` is a fallback for contexts that
    /// supply only logical sizes.
    pub(crate) fn element_inline(&self, viewport_w: f32, viewport_h: f32) -> f32 {
        if self.fallback_vertical { self.height.or(self.inline).unwrap_or(viewport_h) }
        else { self.width.or(self.inline).unwrap_or(viewport_w) }
    }

    /// `cqb`'s basis: the physical axis across the element's inline axis.
    pub(crate) fn element_block(&self, viewport_w: f32, viewport_h: f32) -> f32 {
        if self.fallback_vertical { self.width.or(self.block).unwrap_or(viewport_w) }
        else { self.height.or(self.block).unwrap_or(viewport_h) }
    }
}

/// Expression node for calc() with nested min/max/clamp.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcNode {
    Value(CssLength),
    Scalar(f32, CalcScalarUnit),
    Add(Box<CalcNode>, Box<CalcNode>),
    Sub(Box<CalcNode>, Box<CalcNode>),
    Mul(Box<CalcNode>, f32),
    Div(Box<CalcNode>, f32),
    Product(Box<CalcNode>, Box<CalcNode>),
    Quotient(Box<CalcNode>, Box<CalcNode>),
    Function(CssMathFunction, Vec<CalcNode>),
}

/// Canonical units for non-length calculation literals; evaluation uses their
/// canonical numeric values, while serialization retains their CSS types.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalcScalarUnit {
    Number,
    Radians,
    Seconds,
    Hertz,
    Dppx,
    Percent,
    /// `size` in a `calc-size()` calculation, a length (css-values-5 §6.2);
    /// `Scalar(k, Size)` is k times the basis' size.
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CssRoundingStrategy {
    Nearest,
    Up,
    Down,
    ToZero,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CssMathFunction {
    Min,
    Max,
    Clamp,
    Round(CssRoundingStrategy),
    Mod,
    Rem,
    Abs,
    Sign,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Pow,
    Sqrt,
    Hypot,
    Log,
    Exp,
}

fn math_min(a: f64, b: f64) -> f64 {
    if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() || b.is_sign_negative() { -0.0 } else { 0.0 }
    } else {
        a.min(b)
    }
}

fn math_max(a: f64, b: f64) -> f64 {
    if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() && b.is_sign_negative() { -0.0 } else { 0.0 }
    } else {
        a.max(b)
    }
}

// Construct once at the public f32 boundary; recursive math never narrows its
// arguments or re-resolves them to recover an overflowing intermediate.
struct CalculationContext<'a> {
    font: f64,
    containing: f64,
    root_font: f64,
    viewport_w: f64,
    viewport_h: f64,
    query: QueryContainerSizes,
    fonts: &'a FontRelativeMetrics,
    viewport_axes: ViewportAxes,
}

impl<'a> CalculationContext<'a> {
    fn new(font: f32, containing: f32, root_font: f32, viewport_w: f32,
        viewport_h: f32, query: QueryContainerSizes, fonts: &'a FontRelativeMetrics,
    ) -> Self {
        Self { font: f64::from(font), containing: f64::from(containing),
            root_font: f64::from(root_font), viewport_w: f64::from(viewport_w),
            viewport_h: f64::from(viewport_h), query, fonts, viewport_axes: ViewportAxes::Horizontal }
    }

    fn inline(&self) -> f64 {
        f64::from(self.query.element_inline(self.viewport_w as f32, self.viewport_h as f32))
    }

    fn block(&self) -> f64 {
        f64::from(self.query.element_block(self.viewport_w as f32, self.viewport_h as f32))
    }
}

fn sum_calculation_terms(terms: [f64; 6]) -> f64 {
    let mut sum = terms[0];
    let mut correction = 0.0;
    for value in terms.into_iter().skip(1) {
        let next = sum + value;
        if sum.is_finite() && value.is_finite() && next.is_finite() {
            // Neumaier accumulation retains small terms across cancellation.
            correction += if sum.abs() >= value.abs() {
                (sum - next) + value
            } else {
                (value - next) + sum
            };
        } else {
            // Special values follow IEEE arithmetic, not compensated algebra.
            correction = 0.0;
        }
        sum = next;
    }
    if correction == 0.0 { sum } else { sum + correction }
}

fn compact_relative_term(coefficient: f32, basis: f64, scale: f64) -> f64 {
    if coefficient == 0.0 && !coefficient.is_sign_negative() {
        0.0
    } else {
        f64::from(coefficient) / scale * basis
    }
}

impl CssMathFunction {
    fn evaluate_variadic(self, values: impl Iterator<Item = f64>) -> f64 {
        let initial = match self {
            Self::Min => f64::INFINITY,
            Self::Max => f64::NEG_INFINITY,
            Self::Hypot => 0.0,
            _ => unreachable!("only variadic functions use the folded evaluator"),
        };
        values.fold(initial, |result, value| {
            if result.is_nan() || value.is_nan() { return f64::NAN; }
            match self {
                Self::Min => math_min(result, value),
                Self::Max => math_max(result, value),
                _ => result.hypot(value),
            }
        })
    }

    fn evaluate_nodes(self, nodes: &[CalcNode], resolve: impl Fn(&CalcNode) -> f64) -> f64 {
        if matches!(self, Self::Min | Self::Max | Self::Hypot) {
            return self.evaluate_variadic(nodes.iter().map(resolve));
        }
        // Clamp has the largest fixed arity. Even public oversized trees retain
        // NaN propagation from extra arguments without allocating or resolving twice.
        const MAX_FIXED_ARITY: usize = 3;
        let mut values = [0.0; MAX_FIXED_ARITY];
        let mut has_nan = false;
        for (index, node) in nodes.iter().enumerate() {
            let value = resolve(node);
            has_nan |= value.is_nan();
            if let Some(slot) = values.get_mut(index) { *slot = value; }
        }
        if has_nan { f64::NAN }
        else { self.evaluate(&values[..nodes.len().min(MAX_FIXED_ARITY)]) }
    }

    fn evaluate(self, args: &[f64]) -> f64 {
        use CssMathFunction::*;
        if args.iter().any(|v| v.is_nan()) {
            return f64::NAN;
        }
        let a = args[0];
        let b = args.get(1).copied().unwrap_or(1.0);
        match self {
            Min => args.iter().copied().fold(f64::INFINITY, math_min),
            Max => args.iter().copied().fold(f64::NEG_INFINITY, math_max),
            Clamp => math_max(a, math_min(b, args[2])),
            Abs => a.abs(),
            Sign => {
                if a == 0.0 {
                    a
                } else {
                    a.signum()
                }
            }
            Sin => a.sin(),
            Cos => a.cos(),
            Tan => a.tan(),
            Asin => a.asin(),
            Acos => a.acos(),
            Atan => a.atan(),
            Atan2 => a.atan2(b),
            Pow => {
                // CSS Values 4 differs from the platform pow for unit bases
                // with infinite exponents. NaN arguments were handled above.
                if a.abs() == 1.0 && b.is_infinite() {
                    f64::NAN
                } else {
                    a.powf(b)
                }
            }
            Sqrt => a.sqrt(),
            Hypot => args.iter().copied().fold(0.0, f64::hypot),
            Log => {
                // Special argument results are specified independently of the
                // base; ln(A) / ln(B) reverses their signs for bases below 1.
                if (args.len() > 1 && (b == 1.0 || b < 0.0)) || a < 0.0 {
                    f64::NAN
                } else if a == 0.0 {
                    f64::NEG_INFINITY
                } else if a == 1.0 {
                    0.0
                } else if a.is_infinite() {
                    f64::INFINITY
                } else if args.len() == 1 {
                    a.ln()
                } else {
                    a.log(b)
                }
            }
            Exp => a.exp(),
            Round(strategy) => {
                let step = b.abs();
                if step == 0.0 || (a.is_infinite() && step.is_infinite()) {
                    return f64::NAN;
                }
                if a.is_infinite() {
                    return a;
                }
                if step.is_infinite() {
                    return match strategy {
                        CssRoundingStrategy::Up if a > 0.0 => f64::INFINITY,
                        CssRoundingStrategy::Down if a < 0.0 => f64::NEG_INFINITY,
                        _ => 0.0f64.copysign(a),
                    };
                }
                if a % step == 0.0 {
                    return a;
                }
                let quotient = a / step;
                let rounded = match strategy {
                    CssRoundingStrategy::Nearest => (quotient + 0.5).floor(),
                    CssRoundingStrategy::Up => quotient.ceil(),
                    CssRoundingStrategy::Down => quotient.floor(),
                    CssRoundingStrategy::ToZero => quotient.trunc(),
                };
                if rounded == 0.0 {
                    0.0f64.copysign(a)
                } else {
                    rounded * step
                }
            }
            Mod | Rem => {
                if b == 0.0 || a.is_infinite() {
                    return f64::NAN;
                }
                if b.is_infinite() {
                    return if self == Mod && a.is_sign_negative() != b.is_sign_negative() {
                        f64::NAN
                    } else {
                        a
                    };
                }
                let remainder = a % b;
                if self == Rem {
                    remainder
                } else if remainder == 0.0 {
                    0.0f64.copysign(b)
                } else if remainder.is_sign_negative() != b.is_sign_negative() {
                    remainder + b
                } else {
                    remainder
                }
            }
        }
    }
}

#[cfg(test)]
mod math_edge_tests {
    use super::*;

    #[test]
    fn math_function_node_evaluation_matches_slice_reference_once_per_argument() {
        use CssMathFunction::*;
        let fonts = FontRelativeMetrics::default();
        let context = CalculationContext::new(0.0, 0.0, 0.0, 0.0, 0.0,
            QueryContainerSizes::default(), &fonts);
        for function in [Min, Max, Clamp, Round(CssRoundingStrategy::Nearest),
            Round(CssRoundingStrategy::Up), Round(CssRoundingStrategy::Down),
            Round(CssRoundingStrategy::ToZero), Mod, Rem, Abs, Sign, Sin, Cos,
            Tan, Asin, Acos, Atan, Atan2, Pow, Sqrt, Hypot, Log, Exp] {
            for values in [[-0.0, 0.0, 1.0], [2.0, 3.0, 4.0],
                [f64::INFINITY, f64::NAN, 0.0], [-2.0, 0.5, f64::NEG_INFINITY]] {
                let nodes: Vec<_> = values.iter().map(|value|
                    CalcNode::Scalar(*value as f32, CalcScalarUnit::Number)).collect();
                let visits = std::cell::Cell::new(0);
                let actual = function.evaluate_nodes(&nodes, |node| {
                    visits.set(visits.get() + 1);
                    node.evaluate(&context)
                });
                let reference = function.evaluate(&values);
                assert!(actual.to_bits() == reference.to_bits()
                    || (actual.is_nan() && reference.is_nan()), "{function:?}: {values:?}");
                assert_eq!(visits.get(), nodes.len());
            }
        }
        let values: Vec<_> = (1..=256).map(|value| value as f64).collect();
        let nodes: Vec<_> = values.iter().map(|value|
            CalcNode::Scalar(*value as f32, CalcScalarUnit::Number)).collect();
        for function in [Min, Max, Hypot] {
            assert_eq!(function.evaluate_nodes(&nodes, |node| node.evaluate(&context)),
                function.evaluate(&values));
        }
    }

    #[test]
    fn widened_math_arguments_are_evaluated_once_even_after_nan() {
        let fonts = FontRelativeMetrics::default();
        for font in [16.0, 24.0, 16.0] {
            let context = CalculationContext::new(font, 200.0, font, 800.0, 600.0,
                QueryContainerSizes::default(), &fonts);
            for special in [0.0, f32::NAN] {
                let nodes = [
                    CalcNode::Mul(Box::new(CalcNode::Value(CssLength::Em(1e38))), 10.0),
                    CalcNode::Scalar(special, CalcScalarUnit::Number),
                    CalcNode::Mul(Box::new(CalcNode::Value(CssLength::Percent(1e38))), 10.0),
                ];
                let values = nodes.each_ref().map(|node| node.evaluate(&context));
                assert!(values[0].is_finite() && values[0] > f64::from(f32::MAX));
                for function in [CssMathFunction::Min, CssMathFunction::Max,
                    CssMathFunction::Hypot, CssMathFunction::Clamp, CssMathFunction::Log]
                {
                    let visits = std::cell::Cell::new(0);
                    let actual = function.evaluate_nodes(&nodes, |node| {
                        visits.set(visits.get() + 1);
                        node.evaluate(&context)
                    });
                    let expected = function.evaluate(&values);
                    assert!(actual.to_bits() == expected.to_bits()
                        || (actual.is_nan() && expected.is_nan()));
                    assert_eq!(visits.get(), nodes.len());
                }
            }
        }
    }

    #[test]
    fn widened_compact_sums_keep_ieee_special_values_and_signed_zero() {
        assert!(sum_calculation_terms([-0.0; 6]).is_sign_negative());
        assert_eq!(sum_calculation_terms([1e39, 20.0, -1e39, 0.0, 0.0, 0.0]), 20.0);
        assert!(sum_calculation_terms([f64::INFINITY, 0.0, f64::NEG_INFINITY,
            0.0, 0.0, 0.0]).is_nan());
        assert!(sum_calculation_terms([f64::NAN, 0.0, 0.0, 0.0, 0.0, 0.0]).is_nan());
        assert_eq!(sum_calculation_terms([f64::INFINITY, 20.0, 0.0, 0.0, 0.0, 0.0]),
            f64::INFINITY);
        let division = CalcNode::Div(Box::new(CalcNode::Scalar(1.0, CalcScalarUnit::Number)), -0.0);
        assert_eq!(division.resolve_vp(0.0, 0.0, 0.0, 0.0, 0.0), f32::NEG_INFINITY);
    }

    #[test]
    fn math_function_node_evaluation_reuses_tree_with_changed_layout_basis() {
        let node = CalcNode::Function(CssMathFunction::Min, vec![
            CalcNode::Value(CssLength::Percent(25.0)),
            CalcNode::Value(CssLength::Em(2.0)),
        ]);
        for (font, containing, expected) in [(20.0, 100.0, 25.0),
            (20.0, 400.0, 40.0), (10.0, 100.0, 20.0), (20.0, 100.0, 25.0)] {
            assert_eq!(node.resolve_vp(font, containing, font, 0.0, 0.0), expected);
        }
    }

    #[test]
    fn compact_length_comparisons_keep_nan_from_resolved_arguments() {
        let args = Box::new(vec![CssLength::Percent(0.0), CssLength::Px(10.0)]);
        for value in [CssLength::Min(args.clone()), CssLength::Max(args)] {
            assert!(value.resolve(20.0, f32::INFINITY, 20.0).is_nan());
            assert_eq!(value.resolve(20.0, 100.0, 20.0),
                if matches!(value, CssLength::Min(_)) { 0.0 } else { 10.0 });
        }
    }

    #[test]
    fn exponential_functions_follow_css_special_argument_rules() {
        for base in [-1.0, 1.0] {
            for exponent in [f64::NEG_INFINITY, f64::INFINITY] {
                assert!(CssMathFunction::Pow.evaluate(&[base, exponent]).is_nan());
            }
        }
        for base in [-2.0f64, -0.5, 0.5, 2.0] {
            let grows = base.abs() > 1.0;
            for exponent in [f64::NEG_INFINITY, f64::INFINITY] {
                let expected = if grows == exponent.is_sign_positive() {
                    f64::INFINITY
                } else {
                    0.0
                };
                assert_eq!(CssMathFunction::Pow.evaluate(&[base, exponent]), expected);
            }
        }
        for base in [0.0, 0.5, 2.0, f64::INFINITY] {
            for zero in [-0.0, 0.0] {
                assert_eq!(CssMathFunction::Log.evaluate(&[zero, base]), f64::NEG_INFINITY);
            }
            let one = CssMathFunction::Log.evaluate(&[1.0, base]);
            assert_eq!(one, 0.0);
            assert!(!one.is_sign_negative());
            assert_eq!(CssMathFunction::Log.evaluate(&[f64::INFINITY, base]), f64::INFINITY);
        }
        for base in [-2.0, -0.5, 1.0] {
            for value in [0.0, 1.0, 2.0, f64::INFINITY] {
                assert!(CssMathFunction::Log.evaluate(&[value, base]).is_nan());
            }
        }
        assert!(CssMathFunction::Log.evaluate(&[-1.0, 2.0]).is_nan());
        assert!(CssMathFunction::Log.evaluate(&[f64::NAN, 2.0]).is_nan());
        assert!(CssMathFunction::Pow.evaluate(&[f64::NAN, 0.0]).is_nan());
        assert_eq!(CssMathFunction::Log.evaluate(&[8.0, 2.0]), 3.0);
        assert_eq!(CssMathFunction::Log.evaluate(&[8.0, 0.5]), -3.0);
    }

    #[test]
    fn comparisons_preserve_css_signed_zero_order() {
        for args in [[0.0, -0.0], [-0.0, 0.0]] {
            assert!(CssMathFunction::Min.evaluate(&args).is_sign_negative());
            assert!(!CssMathFunction::Max.evaluate(&args).is_sign_negative());
        }
        assert!(
            !CssMathFunction::Clamp
                .evaluate(&[0.0, -0.0, 1.0])
                .is_sign_negative()
        );
        assert!(
            CssMathFunction::Clamp
                .evaluate(&[-1.0, 0.0, -0.0])
                .is_sign_negative()
        );
    }

    #[test]
    fn rounding_finite_values_does_not_overflow_intermediate_quotients() {
        for strategy in [
            CssRoundingStrategy::Nearest,
            CssRoundingStrategy::Up,
            CssRoundingStrategy::Down,
            CssRoundingStrategy::ToZero,
        ] {
            for value in [1.0, -1.0] {
                assert_eq!(
                    CssMathFunction::Round(strategy).evaluate(&[value, f64::from(3.0e-40f32)]) as f32,
                    value as f32
                );
            }
        }
    }
}

impl CalcNode {
    /// This calculation with every `calc-size()` `size` leaf replaced by
    /// `size` (css-values-5 §6.2).
    pub fn substitute_size(&self, size: &CalcNode) -> CalcNode {
        let child = |node: &CalcNode| Box::new(node.substitute_size(size));
        match self {
            Self::Scalar(k, CalcScalarUnit::Size) => if *k == 1.0 { size.clone() } else { Self::Mul(Box::new(size.clone()), *k) },
            Self::Scalar(_, _) | Self::Value(_) => self.clone(),
            Self::Add(a, b) => Self::Add(child(a), child(b)),
            Self::Sub(a, b) => Self::Sub(child(a), child(b)),
            Self::Product(a, b) => Self::Product(child(a), child(b)),
            Self::Quotient(a, b) => Self::Quotient(child(a), child(b)),
            Self::Mul(a, k) => Self::Mul(child(a), *k),
            Self::Div(a, k) => Self::Div(child(a), *k),
            Self::Function(function, args) => Self::Function(*function, args.iter().map(|arg| arg.substitute_size(size)).collect()),
        }
    }

    /// Whether the calculation refers to `calc-size()`'s `size`.
    pub fn has_size(&self) -> bool {
        match self {
            Self::Scalar(_, unit) => *unit == CalcScalarUnit::Size,
            Self::Value(_) => false,
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) => a.has_size() || b.has_size(),
            Self::Mul(a, _) | Self::Div(a, _) => a.has_size(),
            Self::Function(_, args) => args.iter().any(Self::has_size),
        }
    }

    pub(crate) fn bind_viewport_axes(&mut self, axes: ViewportAxes) {
        match self {
            Self::Value(value) => value.bind_viewport_axes(axes),
            Self::Scalar(_, _) => {},
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) => {
                a.bind_viewport_axes(axes); b.bind_viewport_axes(axes);
            },
            Self::Mul(value, _) | Self::Div(value, _) => value.bind_viewport_axes(axes),
            Self::Function(_, args) => for arg in args { arg.bind_viewport_axes(axes); },
        }
    }

    /// See [`CssLength::bind_font_metrics`].
    pub(crate) fn bind_font_metrics(&mut self, font_px: f32, root_px: f32, metrics: &FontRelativeMetrics) {
        match self {
            Self::Value(value) => value.bind_font_metrics(font_px, root_px, metrics),
            Self::Scalar(_, _) => {},
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) => {
                a.bind_font_metrics(font_px, root_px, metrics); b.bind_font_metrics(font_px, root_px, metrics);
            },
            Self::Mul(value, _) | Self::Div(value, _) => value.bind_font_metrics(font_px, root_px, metrics),
            Self::Function(_, args) => for arg in args { arg.bind_font_metrics(font_px, root_px, metrics); },
        }
    }

    pub fn resolve_vp(
        &self,
        parent_font_px: f32,
        containing_px: f32,
        root_font_px: f32,
        vw: f32,
        vh: f32,
    ) -> f32 {
        self.resolve_query_vp(
            parent_font_px,
            containing_px,
            root_font_px,
            vw,
            vh,
            QueryContainerSizes::default(),
        )
    }

    pub fn resolve_query_vp(
        &self,
        parent_font_px: f32,
        containing_px: f32,
        root_font_px: f32,
        vw: f32,
        vh: f32,
        query: QueryContainerSizes,
    ) -> f32 {
        self.resolve_font_query_vp(parent_font_px, containing_px, root_font_px, vw, vh,
            query, &FontRelativeMetrics::default())
    }

    pub fn resolve_font_query_vp(
        &self, parent_font_px: f32, containing_px: f32, root_font_px: f32,
        vw: f32, vh: f32, query: QueryContainerSizes, fonts: &FontRelativeMetrics,
    ) -> f32 {
        self.resolve_font_query_vp_wide(parent_font_px, containing_px, root_font_px,
            vw, vh, query, fonts) as f32
    }

    pub(crate) fn resolve_font_query_vp_wide(
        &self, parent_font_px: f32, containing_px: f32, root_font_px: f32,
        vw: f32, vh: f32, query: QueryContainerSizes, fonts: &FontRelativeMetrics,
    ) -> f64 {
        self.resolve_font_query_vp_wide_in(parent_font_px, containing_px, root_font_px,
            vw, vh, query, fonts, ViewportAxes::Horizontal)
    }

    pub(crate) fn resolve_font_query_vp_wide_in(
        &self, font: f32, containing: f32, root: f32, vw: f32, vh: f32,
        query: QueryContainerSizes, fonts: &FontRelativeMetrics, axes: ViewportAxes,
    ) -> f64 {
        let mut context = CalculationContext::new(font, containing, root, vw, vh, query, fonts);
        context.viewport_axes = axes;
        self.evaluate(&context)
    }

    /// For callers that have already validated a context-independent type.
    /// Integer conversion must not first pass through the public f32 result.
    pub(crate) fn resolve_context_free_wide(&self) -> f64 {
        self.evaluate(&CalculationContext::new(0.0, 0.0, 0.0, 0.0, 0.0,
            QueryContainerSizes::default(), &FontRelativeMetrics::default()))
    }

    fn evaluate(&self, context: &CalculationContext<'_>) -> f64 {
        let resolve = |node: &CalcNode| node.evaluate(context);
        match self {
            CalcNode::Scalar(value, _) => f64::from(*value),
            CalcNode::Value(v) => v.evaluate_math(context),
            CalcNode::Add(a, b) => resolve(a) + resolve(b),
            CalcNode::Sub(a, b) => resolve(a) - resolve(b),
            CalcNode::Mul(a, f) => resolve(a) * f64::from(*f),
            CalcNode::Div(a, f) => resolve(a) / f64::from(*f),
            CalcNode::Product(a, b) => resolve(a) * resolve(b),
            CalcNode::Quotient(a, b) => resolve(a) / resolve(b),
            CalcNode::Function(function, args) => function.evaluate_nodes(args, resolve),
        }
    }

    pub fn has_percentage(&self) -> bool {
        match self {
            CalcNode::Scalar(_, _) => false,
            CalcNode::Value(v) => v.has_percentage(),
            CalcNode::Add(a, b) | CalcNode::Sub(a, b) => a.has_percentage() || b.has_percentage(),
            CalcNode::Mul(a, _) | CalcNode::Div(a, _) => a.has_percentage(),
            CalcNode::Product(a, b) | CalcNode::Quotient(a, b) => {
                a.has_percentage() || b.has_percentage()
            }
            CalcNode::Function(_, args) => args.iter().any(CalcNode::has_percentage),
        }
    }

    pub fn has_font_relative(&self) -> bool {
        match self {
            Self::Value(value) => value.has_font_relative(),
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) =>
                a.has_font_relative() || b.has_font_relative(),
            Self::Mul(value, _) | Self::Div(value, _) => value.has_font_relative(),
            Self::Function(_, args) => args.iter().any(Self::has_font_relative),
            Self::Scalar(_, _) => false,
        }
    }

    /// Whether any leaf is in `unit`.
    pub fn has_font_relative_unit(&self, unit: FontRelativeUnit) -> bool {
        match self {
            Self::Value(value) => value.has_font_relative_unit(unit),
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) =>
                a.has_font_relative_unit(unit) || b.has_font_relative_unit(unit),
            Self::Mul(value, _) | Self::Div(value, _) => value.has_font_relative_unit(unit),
            Self::Function(_, args) => args.iter().any(|arg| arg.has_font_relative_unit(unit)),
            Self::Scalar(_, _) => false,
        }
    }

    /// Whether a leaf needs measured font metrics (`ex`, `ch`, `ic`, `cap`
    /// and their root forms); `lh`/`rlh` read computed line heights instead.
    pub fn has_font_metric_relative(&self) -> bool {
        match self {
            Self::Value(value) => value.has_font_metric_relative(),
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) =>
                a.has_font_metric_relative() || b.has_font_metric_relative(),
            Self::Mul(value, _) | Self::Div(value, _) => value.has_font_metric_relative(),
            Self::Function(_, args) => args.iter().any(Self::has_font_metric_relative),
            Self::Scalar(_, _) => false,
        }
    }

    pub fn has_root_font_relative(&self) -> bool {
        match self {
            Self::Value(value) => value.has_root_font_relative(),
            Self::Add(a, b) | Self::Sub(a, b) | Self::Product(a, b) | Self::Quotient(a, b) =>
                a.has_root_font_relative() || b.has_root_font_relative(),
            Self::Mul(value, _) | Self::Div(value, _) => value.has_root_font_relative(),
            Self::Function(_, args) => args.iter().any(Self::has_root_font_relative),
            Self::Scalar(_, _) => false,
        }
    }
}

impl Default for CssLength {
    fn default() -> Self {
        Self::Auto
    }
}

/// The largest used length magnitude, in px: Chrome's layout-unit limit
/// (2^25 − 1/64, nearest f32), above the css-values-4 recommended 2^23 − 1.
pub(crate) const MAX_LENGTH_PX: f32 = 33_554_432.0;

impl CssLength {
    /// The value a child inherits for this computed `line-height`, when it
    /// differs from a plain copy. CSS 2 §10.8.1: a length or percentage
    /// computes to an absolute length, so only numbers (stored as `Em`)
    /// inherit as factors; `em`/`%` parts fold against the owner's computed
    /// `font_px`. Root/viewport terms of linear calc stay symbolic (they mean
    /// the same in the child); other math folds only when it needs neither.
    /// `lh`/`ex`/`ch`-style terms are left to cascade finalization/layout.
    pub fn inherited_line_height(&self, font_px: f32) -> Option<CssLength> {
        match self {
            Self::Percent(percent) => Some(Self::Px(percent * font_px / 100.0)),
            Self::Calc(terms) if terms[0] != 0.0 || terms[2] != 0.0 => {
                let px = terms[1] + terms[0] * font_px / 100.0 + terms[2] * font_px;
                Some(if terms[3] == 0.0 && terms[4] == 0.0 && terms[5] == 0.0 { Self::Px(px) }
                    else { Self::Calc(Box::new([0.0, px, 0.0, terms[3], terms[4], terms[5]])) })
            }
            Self::CalcExpr(_) | Self::Min(_) | Self::Max(_) | Self::Clamp(_) if !self.has_font_relative() => {
                // Fold only context-free math: the same result under two
                // unrelated root sizes and viewports.
                let a = self.resolve_vp(font_px, font_px, 16.0, 800.0, 600.0);
                let b = self.resolve_vp(font_px, font_px, 23.0, 1311.0, 977.0);
                (a.is_finite() && a == b).then(|| Self::Px(a.max(0.0)))
            }
            _ => None,
        }
    }

    pub(crate) fn has_logical_viewport(&self) -> bool {
        fn node(value: &CalcNode) -> bool {
            match value {
                CalcNode::Value(value) => value.has_logical_viewport(),
                CalcNode::Scalar(_, _) => false,
                CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
                | CalcNode::Quotient(a, b) => node(a) || node(b),
                CalcNode::Mul(value, _) | CalcNode::Div(value, _) => node(value),
                CalcNode::Function(_, values) => values.iter().any(node),
            }
        }
        match self {
            Self::LogicalViewport(_, _) => true,
            Self::CalcExpr(value) => node(value),
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_logical_viewport),
            Self::Clamp(values) => values.iter().any(Self::has_logical_viewport),
            Self::FitContentArg(value) => value.has_logical_viewport(),
            Self::CalcSize(value) => node(&value.calculation),
            _ => false,
        }
    }

    /// Freeze only the originating axis, not the live viewport magnitude.
    /// Compiled declarations remain unmodified; this operates on computed copies.
    pub(crate) fn bind_viewport_axes(&mut self, axes: ViewportAxes) {
        match self {
            Self::LogicalViewport(value, unit) => {
                *self = if unit.width(axes) { Self::Vw(*value) } else { Self::Vh(*value) };
            },
            Self::CalcExpr(node) => node.bind_viewport_axes(axes),
            Self::Min(args) | Self::Max(args) => for arg in args.iter_mut() { arg.bind_viewport_axes(axes); },
            Self::Clamp(args) => for arg in args.iter_mut() { arg.bind_viewport_axes(axes); },
            Self::FitContentArg(arg) => arg.bind_viewport_axes(axes),
            Self::CalcSize(value) => value.calculation.bind_viewport_axes(axes),
            _ => {},
        }
    }

    /// Replaces `ex`/`ch`/`ic`/`cap`/`lh` leaves (and their root forms) with
    /// pixels measured from `metrics`, for consumers that resolve lengths
    /// without font metrics (background positions and sizes at paint).
    pub(crate) fn bind_font_metrics(&mut self, font_px: f32, root_px: f32, metrics: &FontRelativeMetrics) {
        match self {
            Self::FontRelative(value, unit) => *self = Self::Px(*value * metrics.resolve(*unit, font_px, root_px)),
            Self::CalcExpr(node) => node.bind_font_metrics(font_px, root_px, metrics),
            Self::Min(args) | Self::Max(args) => for arg in args.iter_mut() { arg.bind_font_metrics(font_px, root_px, metrics); },
            Self::Clamp(args) => for arg in args.iter_mut() { arg.bind_font_metrics(font_px, root_px, metrics); },
            Self::FitContentArg(arg) => arg.bind_font_metrics(font_px, root_px, metrics),
            Self::CalcSize(value) => value.calculation.bind_font_metrics(font_px, root_px, metrics),
            _ => {},
        }
    }

    pub fn resolve(&self, parent_font_px: f32, containing_px: f32, root_font_px: f32) -> f32 {
        self.resolve_vp(parent_font_px, containing_px, root_font_px, 0.0, 0.0)
    }

    /// Resolve with explicit viewport dimensions for `vw`/`vh`.
    pub fn resolve_vp(
        &self,
        parent_font_px: f32,
        containing_px: f32,
        root_font_px: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> f32 {
        self.resolve_query_vp(
            parent_font_px,
            containing_px,
            root_font_px,
            viewport_w,
            viewport_h,
            QueryContainerSizes::default(),
        )
    }

    pub fn resolve_query_vp(
        &self,
        parent_font_px: f32,
        containing_px: f32,
        root_font_px: f32,
        viewport_w: f32,
        viewport_h: f32,
        query: QueryContainerSizes,
    ) -> f32 {
        self.resolve_font_query_vp(parent_font_px, containing_px, root_font_px,
            viewport_w, viewport_h, query, &FontRelativeMetrics::default())
    }

    pub fn resolve_font_query_vp(
        &self, parent_font_px: f32, containing_px: f32, root_font_px: f32,
        viewport_w: f32, viewport_h: f32, query: QueryContainerSizes,
        fonts: &FontRelativeMetrics,
    ) -> f32 {
        self.resolve_font_query_vp_in(parent_font_px, containing_px, root_font_px,
            viewport_w, viewport_h, query, fonts, ViewportAxes::Horizontal)
    }

    pub fn resolve_vp_in(&self, font: f32, containing: f32, root: f32,
        vw: f32, vh: f32, axes: ViewportAxes,
    ) -> f32 {
        self.resolve_font_query_vp_in(font, containing, root, vw, vh,
            QueryContainerSizes::default(), &FontRelativeMetrics::default(), axes)
    }

    pub fn resolve_query_vp_in(&self, font: f32, containing: f32, root: f32,
        vw: f32, vh: f32, query: QueryContainerSizes, axes: ViewportAxes,
    ) -> f32 {
        self.resolve_font_query_vp_in(font, containing, root, vw, vh, query,
            &FontRelativeMetrics::default(), axes)
    }

    pub fn resolve_font_query_vp_in(
        &self, parent_font_px: f32, containing_px: f32, root_font_px: f32,
        viewport_w: f32, viewport_h: f32, query: QueryContainerSizes,
        fonts: &FontRelativeMetrics, axes: ViewportAxes,
    ) -> f32 {
        if self.reads_viewport(query) { note_viewport_read(); }
        match self {
            CssLength::Calc(_) | CssLength::CalcExpr(_) | CssLength::Min(_)
            | CssLength::Max(_) | CssLength::Clamp(_) | CssLength::CalcSize(_) => {
                let mut context = CalculationContext::new(parent_font_px, containing_px, root_font_px,
                    viewport_w, viewport_h, query, fonts);
                context.viewport_axes = axes;
                // css-values-4 §10.12: a top-level calculation whose used value
                // is infinite (`calc(infinity * 1%)`, which stays a tree until
                // its basis is known) clamps to the largest supported length,
                // as absolute ones already do when parsed. Only the infinite
                // case clamps here: a finite dynamic result keeps its value
                // (`widened_math_compact_coefficients_and_cancellation_keep_dynamic_units`).
                let value = self.evaluate_math(&context) as f32;
                if value.is_infinite() { value.signum() * MAX_LENGTH_PX } else { value }
            },
            CssLength::Px(v) => *v,
            CssLength::Em(v) => v * parent_font_px,
            CssLength::Rem(v) => v * root_font_px,
            CssLength::FontRelative(v, unit) => v * fonts.resolve(*unit, parent_font_px, root_font_px),
            CssLength::Percent(v) => v / 100.0 * containing_px,
            CssLength::Vw(v) => v / 100.0 * viewport_w,
            CssLength::Vh(v) => v / 100.0 * viewport_h,
            CssLength::LogicalViewport(v, unit) => v / 100.0
                * if unit.width(axes) { viewport_w } else { viewport_h },
            CssLength::Vmin(v) => v / 100.0 * viewport_w.min(viewport_h),
            CssLength::Vmax(v) => v / 100.0 * viewport_w.max(viewport_h),
            CssLength::Cqw(v) => v / 100.0 * query.width.unwrap_or(viewport_w),
            CssLength::Cqh(v) => v / 100.0 * query.height.unwrap_or(viewport_h),
            CssLength::Cqi(v) => v / 100.0 * query.element_inline(viewport_w, viewport_h),
            CssLength::Cqb(v) => v / 100.0 * query.element_block(viewport_w, viewport_h),
            CssLength::Cqmin(v) => v / 100.0
                * query.element_inline(viewport_w, viewport_h).min(query.element_block(viewport_w, viewport_h)),
            CssLength::Cqmax(v) => v / 100.0
                * query.element_inline(viewport_w, viewport_h).max(query.element_block(viewport_w, viewport_h)),
            CssLength::Auto => 0.0,
            // Not lengths. The flex algorithm reads these before it ever asks
            // for a resolved value.
            CssLength::Content => 0.0,
            CssLength::MinContent
            | CssLength::MaxContent
            | CssLength::FitContent
            | CssLength::Stretch
            | CssLength::FitContentArg(_)
            | CssLength::Anchor(_) => 0.0,
            CssLength::Zero => 0.0,
            CssLength::None => 0.0,
        }
    }

    /// Whether resolving this leaf reads the viewport size, including
    /// container units that fall back to it.
    fn reads_viewport(&self, query: QueryContainerSizes) -> bool {
        match self {
            Self::Vw(_) | Self::Vh(_) | Self::LogicalViewport(_, _) | Self::Vmin(_) | Self::Vmax(_) => true,
            Self::Calc(c) => c[4] != 0.0 || c[5] != 0.0,
            Self::Cqw(_) => query.width.is_none(),
            Self::Cqh(_) => query.height.is_none(),
            Self::Cqi(_) | Self::Cqb(_) | Self::Cqmin(_) | Self::Cqmax(_) =>
                query.width.is_none() || query.height.is_none(),
            _ => false,
        }
    }

    fn evaluate_math(&self, context: &CalculationContext<'_>) -> f64 {
        let resolve = |value: &CssLength| value.evaluate_math(context);
        if self.reads_viewport(context.query) { note_viewport_read(); }
        match self {
            Self::Px(v) => f64::from(*v),
            Self::Em(v) => f64::from(*v) * context.font,
            Self::Rem(v) => f64::from(*v) * context.root_font,
            Self::FontRelative(v, unit @ (FontRelativeUnit::Lh | FontRelativeUnit::Rlh)) => f64::from(*v)
                * f64::from(context.fonts.resolve(*unit, context.font as f32, context.root_font as f32)),
            Self::FontRelative(v, unit) => {
                let font = if matches!(unit, FontRelativeUnit::Rex | FontRelativeUnit::Rch
                    | FontRelativeUnit::Ric | FontRelativeUnit::Rcap) {
                    context.root_font
                } else {
                    context.font
                };
                f64::from(*v) * (f64::from(context.fonts.resolve(*unit, 1.0, 1.0)) * font)
            }
            Self::Percent(v) => f64::from(*v) / 100.0 * context.containing,
            Self::Vw(v) => f64::from(*v) / 100.0 * context.viewport_w,
            Self::Vh(v) => f64::from(*v) / 100.0 * context.viewport_h,
            Self::LogicalViewport(v, unit) => f64::from(*v) / 100.0
                * if unit.width(context.viewport_axes) { context.viewport_w } else { context.viewport_h },
            Self::Vmin(v) => f64::from(*v) / 100.0 * context.viewport_w.min(context.viewport_h),
            Self::Vmax(v) => f64::from(*v) / 100.0 * context.viewport_w.max(context.viewport_h),
            Self::Cqw(v) => f64::from(*v) / 100.0
                * context.query.width.map(f64::from).unwrap_or(context.viewport_w),
            Self::Cqh(v) => f64::from(*v) / 100.0
                * context.query.height.map(f64::from).unwrap_or(context.viewport_h),
            Self::Cqi(v) => f64::from(*v) / 100.0 * context.inline(),
            Self::Cqb(v) => f64::from(*v) / 100.0 * context.block(),
            Self::Cqmin(v) => f64::from(*v) / 100.0 * context.inline().min(context.block()),
            Self::Cqmax(v) => f64::from(*v) / 100.0 * context.inline().max(context.block()),
            Self::Calc(c) => sum_calculation_terms([
                compact_relative_term(c[0], context.containing, 100.0),
                f64::from(c[1]),
                compact_relative_term(c[2], context.font, 1.0),
                compact_relative_term(c[3], context.root_font, 1.0),
                compact_relative_term(c[4], context.viewport_w, 100.0),
                compact_relative_term(c[5], context.viewport_h, 100.0),
            ]),
            Self::CalcExpr(node) => node.evaluate(context),
            Self::Min(vals) => CssMathFunction::Min.evaluate_variadic(vals.iter().map(resolve)),
            Self::Max(vals) => CssMathFunction::Max.evaluate_variadic(vals.iter().map(resolve)),
            Self::Clamp(parts) => CssMathFunction::Clamp.evaluate(&[
                resolve(&parts[0]), resolve(&parts[1]), resolve(&parts[2]),
            ]),
            // A `calc-size(any, …)` is its calculation; any other basis
            // needs layout to size it (`CalcSize::with_size`).
            Self::CalcSize(value) if value.basis == CalcSizeBasis::Any => value.calculation.evaluate(context),
            Self::Auto | Self::Content | Self::MinContent | Self::MaxContent
            | Self::FitContent | Self::Stretch | Self::FitContentArg(_) | Self::Anchor(_)
            | Self::CalcSize(_) | Self::Zero | Self::None => 0.0,
        }
    }

    /// ⛔ Reports `true` for the intrinsic keywords as well. They are not
    /// lengths, and every caller that cannot measure content — block, table and
    /// inline layout — has to fall back to automatic sizing rather than resolve
    /// them to zero. A caller that CAN measure matches the variant before
    /// asking this.
    pub fn is_auto(&self) -> bool {
        matches!(
            self,
            CssLength::Auto
                | CssLength::MinContent
                | CssLength::MaxContent
                | CssLength::FitContent
                | CssLength::FitContentArg(_)
        ) || matches!(self, CssLength::Anchor(anchor) if anchor.auto())
            || matches!(self, CssLength::CalcSize(value) if value.basis != CalcSizeBasis::Any)
    }
    /// The intrinsic sizing keyword this length names, if it is one.
    pub fn intrinsic(&self) -> Option<CssLength> {
        match self {
            CssLength::MinContent
            | CssLength::MaxContent
            | CssLength::FitContent
            | CssLength::FitContentArg(_) => Some(self.clone()),
            CssLength::CalcSize(value) if value.intrinsic_basis().is_some() => Some(self.clone()),
            _ => None,
        }
    }
    pub fn is_none(&self) -> bool {
        matches!(self, CssLength::None)
    }

    /// Reports `true` if this length directly contains or resolves against a percentage of the containing block.
    pub fn has_percentage(&self) -> bool {
        match self {
            CssLength::Percent(_) => true,
            CssLength::Stretch => true,
            CssLength::Calc(c) => c[0] != 0.0,
            CssLength::CalcExpr(node) => node.has_percentage(),
            CssLength::Min(vals) | CssLength::Max(vals) => vals.iter().any(|v| v.has_percentage()),
            CssLength::Clamp(parts) => parts.iter().any(|v| v.has_percentage()),
            CssLength::FitContentArg(arg) => arg.has_percentage(),
            CssLength::CalcSize(value) => value.basis == CalcSizeBasis::Stretch || value.calculation.has_percentage(),
            _ => false,
        }
    }

    pub fn has_font_relative(&self) -> bool {
        match self {
            Self::FontRelative(_, _) => true,
            Self::CalcExpr(node) => node.has_font_relative(),
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_font_relative),
            Self::Clamp(values) => values.iter().any(Self::has_font_relative),
            Self::FitContentArg(value) => value.has_font_relative(),
            Self::CalcSize(value) => value.calculation.has_font_relative(),
            _ => false,
        }
    }

    /// Whether any part of the length is in `unit` (e.g. `lh` or `rlh`).
    pub fn has_font_relative_unit(&self, unit: FontRelativeUnit) -> bool {
        match self {
            Self::FontRelative(_, leaf) => *leaf == unit,
            Self::CalcExpr(node) => node.has_font_relative_unit(unit),
            Self::Min(values) | Self::Max(values) => values.iter().any(|value| value.has_font_relative_unit(unit)),
            Self::Clamp(values) => values.iter().any(|value| value.has_font_relative_unit(unit)),
            Self::FitContentArg(value) => value.has_font_relative_unit(unit),
            Self::CalcSize(value) => value.calculation.has_font_relative_unit(unit),
            _ => false,
        }
    }

    /// See [`CalcNode::has_font_metric_relative`].
    pub fn has_font_metric_relative(&self) -> bool {
        match self {
            Self::FontRelative(_, unit) => !matches!(unit, FontRelativeUnit::Lh | FontRelativeUnit::Rlh),
            Self::CalcExpr(node) => node.has_font_metric_relative(),
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_font_metric_relative),
            Self::Clamp(values) => values.iter().any(Self::has_font_metric_relative),
            Self::FitContentArg(value) => value.has_font_metric_relative(),
            Self::CalcSize(value) => value.calculation.has_font_metric_relative(),
            _ => false,
        }
    }

    pub fn has_root_font_relative(&self) -> bool {
        match self {
            Self::Rem(_) | Self::FontRelative(_, FontRelativeUnit::Rex | FontRelativeUnit::Rch
                | FontRelativeUnit::Ric | FontRelativeUnit::Rcap | FontRelativeUnit::Rlh) => true,
            Self::Calc(values) => values[3] != 0.0,
            Self::CalcExpr(node) => node.has_root_font_relative(),
            Self::Min(values) | Self::Max(values) => values.iter().any(Self::has_root_font_relative),
            Self::Clamp(values) => values.iter().any(Self::has_root_font_relative),
            Self::FitContentArg(value) => value.has_root_font_relative(),
            Self::CalcSize(value) => value.calculation.has_root_font_relative(),
            _ => false,
        }
    }
}
