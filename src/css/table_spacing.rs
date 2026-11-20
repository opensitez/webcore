//! Computed table spacing retains the declaring owner until measured units can
//! be resolved. Inheritance copies this context, never the receiving box's font.

use crate::layout::inline_layout::{FontCacheScope, FontRelativeSelection};
use crate::types::{CalcNode, ComputedStyle, CssLength, FontRelativeMetrics, FontRelativeRatios,
    FontRelativeUnit, QueryContainerSizes, ViewportAxes};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub(crate) struct TableSpacingOwner {
    source: [CssLength; 2],
    font: FontRelativeSelection,
    font_px: f32,
    root_font_px: f32,
    viewport: [f32; 2],
    query: [Option<f32>; 4],
    fallback_vertical: bool,
    axes: ViewportAxes,
    resolved: Mutex<Option<ResolvedSpacing>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ResolvedSpacing {
    scope: FontCacheScope,
    root: [Option<u32>; 4],
    viewport: [f32; 2],
    // None records unavailable metrics for this exact resource/context key,
    // never a guessed computed value.
    values: Option<[f32; 2]>,
}

impl PartialEq for TableSpacingOwner {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.font == other.font && self.font_px == other.font_px
            && self.root_font_px == other.root_font_px && self.viewport == other.viewport
            && self.query == other.query && self.fallback_vertical == other.fallback_vertical
            && self.axes == other.axes
    }
}

pub(crate) fn set(style: &mut ComputedStyle, [horizontal, vertical]: [CssLength; 2]) {
    if style.rare().table_spacing_owner.is_some() { style.rare_mut().table_spacing_owner = None; }
    style.border_spacing_h = horizontal;
    style.border_spacing_v = vertical;
}

pub(crate) fn copy(style: &mut ComputedStyle, parent: &ComputedStyle) {
    let owner = parent.rare().table_spacing_owner.clone();
    if owner.is_some() || style.rare().table_spacing_owner.is_some() {
        style.rare_mut().table_spacing_owner = owner;
    }
    style.border_spacing_h = parent.border_spacing_h.clone();
    style.border_spacing_v = parent.border_spacing_v.clone();
}

fn absolute(value: &CssLength) -> bool {
    matches!(value, CssLength::Zero)
        || matches!(value, CssLength::Px(number) if number.is_finite() && *number >= 0.0)
}

fn computed_nonnegative(value: f32) -> f32 {
    // Resolve exceptional math only at the complete property boundary: NaN
    // becomes zero; infinities saturate to the representable nonnegative range.
    value.max(0.0).min(f32::MAX)
}

pub(crate) fn needs_binding(style: &ComputedStyle) -> bool {
    style.rare().table_spacing_owner.is_none()
        && (!absolute(&style.border_spacing_h) || !absolute(&style.border_spacing_v))
}

pub(crate) fn bind_owner_context(style: &mut ComputedStyle, font_px: f32, root_font_px: f32,
    viewport: [f32; 2], query: QueryContainerSizes) {
    if !needs_binding(style) {
        // Px endpoints can still be negative when produced by a math function.
        for value in [&mut style.border_spacing_h, &mut style.border_spacing_v] {
            if let CssLength::Px(number) = value { *number = computed_nonnegative(*number); }
        }
        return;
    }
    let source = [style.border_spacing_h.clone(), style.border_spacing_v.clone()];
    let axes = ViewportAxes::from(style.text.writing_mode);
    if !source.iter().any(CssLength::has_font_relative) {
        let values = source.map(|value| {
            if absolute(&value) { value } else {
                CssLength::Px(computed_nonnegative(value.resolve_query_vp_in(font_px, 0.0, root_font_px,
                    viewport[0], viewport[1], query, axes)))
            }
        });
        set(style, values);
        return;
    }
    style.rare_mut().table_spacing_owner = Some(Arc::new(TableSpacingOwner {
        source, font: FontRelativeSelection::capture(style), font_px, root_font_px, viewport,
        query: [query.width, query.height, query.inline, query.block],
        fallback_vertical: query.fallback_vertical, axes, resolved: Mutex::new(None),
    }));
}

fn root_key(root: FontRelativeRatios) -> [Option<u32>; 4] {
    [root.ex, root.ch, root.ic, root.cap].map(|value| value.map(f32::to_bits))
}

fn metrics_available(value: &CssLength, metrics: &FontRelativeMetrics) -> bool {
    fn calculation(node: &CalcNode, metrics: &FontRelativeMetrics) -> bool {
        match node {
            CalcNode::Value(value) => metrics_available(value, metrics),
            CalcNode::Scalar(_, _) => true,
            CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
            | CalcNode::Quotient(a, b) => calculation(a, metrics) && calculation(b, metrics),
            CalcNode::Mul(value, _) | CalcNode::Div(value, _) => calculation(value, metrics),
            CalcNode::Function(_, values) => values.iter().all(|value| calculation(value, metrics)),
        }
    }
    match value {
        CssLength::FontRelative(_, unit) => {
            let ratio = match unit {
                FontRelativeUnit::Ex => metrics.current.ex, FontRelativeUnit::Ch => metrics.current.ch,
                FontRelativeUnit::Ic => metrics.current.ic, FontRelativeUnit::Cap => metrics.current.cap,
                FontRelativeUnit::Rex => metrics.root.ex, FontRelativeUnit::Rch => metrics.root.ch,
                FontRelativeUnit::Ric => metrics.root.ic, FontRelativeUnit::Rcap => metrics.root.cap,
                // Line-height units have a fontless fallback.
                FontRelativeUnit::Lh | FontRelativeUnit::Rlh => Some(1.0),
            };
            ratio.is_some_and(|ratio| ratio.is_finite() && ratio >= 0.0)
        }
        CssLength::CalcExpr(node) => calculation(node, metrics),
        CssLength::Min(values) | CssLength::Max(values) => values.iter().all(|value| metrics_available(value, metrics)),
        CssLength::Clamp(values) => values.iter().all(|value| metrics_available(value, metrics)),
        CssLength::FitContentArg(value) => metrics_available(value, metrics),
        _ => true,
    }
}

impl TableSpacingOwner {
    fn uses_root_metrics(&self) -> bool {
        self.source.iter().any(CssLength::has_root_font_relative)
    }

    fn cache_root_key(&self, root: FontRelativeRatios) -> [Option<u32>; 4] {
        if self.uses_root_metrics() { root_key(root) } else { [None; 4] }
    }

    fn evaluate(&self, metrics: &FontRelativeMetrics, viewport: [f32; 2]) -> [f32; 2] {
        let query = QueryContainerSizes { width: self.query[0], height: self.query[1],
            inline: self.query[2], block: self.query[3], fallback_vertical: self.fallback_vertical };
        std::array::from_fn(|index| computed_nonnegative(self.source[index].resolve_font_query_vp_in(self.font_px, 0.0,
            self.root_font_px, viewport[0], viewport[1], query, metrics, self.axes)))
    }

    fn resolve(&self, fonts: &mut cosmic_text::FontSystem, root: FontRelativeRatios,
        viewport: [f32; 2]) -> Option<[f32; 2]> {
        let scope = crate::layout::inline_layout::font_paint_cache_scope(fonts);
        let key = self.cache_root_key(root);
        let mut cached = self.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = &*cached
            && cached.scope == scope && cached.root == key && cached.viewport == viewport {
            return cached.values;
        }
        let metrics = self.font.metrics(fonts, root);
        let values = self.source.iter().all(|value| metrics_available(value, &metrics))
            .then(|| self.evaluate(&metrics, viewport));
        *cached = Some(ResolvedSpacing {
            scope: crate::layout::inline_layout::font_paint_cache_scope(fonts), root: key, viewport, values,
        });
        values
    }
}

pub(crate) fn has_owner(style: &ComputedStyle) -> bool { style.rare().table_spacing_owner.is_some() }

/// Published Px lengths still depend on the retained declaring font. The
/// existing font-scope invalidation walk must see them before geometry reuse.
pub(crate) fn has_font_dependency(style: &ComputedStyle) -> bool { has_owner(style) }

pub(crate) fn needs_update(style: &ComputedStyle, scope: FontCacheScope, root: FontRelativeRatios,
    viewport: Option<[f32; 2]>) -> bool {
    let Some(owner) = &style.rare().table_spacing_owner else { return false; };
    let viewport = viewport.unwrap_or(owner.viewport);
    let cached = owner.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    !cached.as_ref().is_some_and(|cached| cached.scope == scope && cached.root == owner.cache_root_key(root)
        && cached.viewport == viewport
        && cached.values.is_none_or(|values|
            style.border_spacing_h == CssLength::Px(values[0])
                && style.border_spacing_v == CssLength::Px(values[1])))
}

pub(crate) fn finalize(style: &mut ComputedStyle, fonts: &mut cosmic_text::FontSystem,
    root: FontRelativeRatios, viewport: Option<[f32; 2]>) {
    let Some(owner) = style.rare().table_spacing_owner.clone() else { return; };
    if let Some([horizontal, vertical]) = owner.resolve(fonts, root, viewport.unwrap_or(owner.viewport)) {
        style.border_spacing_h = CssLength::Px(horizontal);
        style.border_spacing_v = CssLength::Px(vertical);
    }
}

/// Tables need spacing during intrinsic queries, before post-layout publication.
/// Missing metrics may use a transient fallback in the declaring context, but
/// never cache/publish guessed computed values or reinterpret units in a child.
pub(crate) fn used_pair(style: &ComputedStyle, fonts: Option<&mut cosmic_text::FontSystem>,
    root: FontRelativeRatios, viewport: [f32; 2]) -> Option<[f32; 2]> {
    let owner = style.rare().table_spacing_owner.as_ref()?;
    let metrics = if let Some(fonts) = fonts {
        if let Some(values) = owner.resolve(fonts, root, viewport) { return Some(values); }
        owner.font.metrics(fonts, root)
    } else { FontRelativeMetrics { current: FontRelativeRatios::default(), root, ..Default::default() } };
    Some(owner.evaluate(&metrics, viewport))
}

pub(crate) fn used_pair_for_layout(style: &ComputedStyle, engine: &crate::layout::LayoutEngine,
    font_px: f32, root_font_px: f32) -> [f32; 2] {
    if let Some(owner) = &style.rare().table_spacing_owner {
        let root = if owner.uses_root_metrics() { engine.length_font_metrics(style).root }
            else { FontRelativeRatios::default() };
        let fonts = engine.font_system.map(|fonts| unsafe { &mut *fonts });
        return used_pair(style, fonts, root, [engine.viewport_w, engine.viewport_h]).unwrap();
    }
    // Public layout_no_cascade callers may supply unbound typed values. Apply
    // the same final range as the computed path, including exceptional math.
    [&style.border_spacing_h, &style.border_spacing_v].map(|value|
        computed_nonnegative(engine.res_len_for_style(style, value, font_px, 0.0, root_font_px)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::inline_layout::{cache_test_font_system, font_relative_ratios};

    fn assign(style: &mut ComputedStyle, source: &str) {
        set(style, crate::css::value_parse::parse_border_spacing(source).unwrap());
    }

    fn measured_owner(source: &str) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        style.font.font_family = "'Rune Cache Fixture'".into();
        style.font.font_size = CssLength::Px(20.0);
        assign(&mut style, source);
        bind_owner_context(&mut style, 20.0, 12.0, [800.0, 600.0], QueryContainerSizes {
            width: Some(300.0), height: Some(200.0), inline: Some(300.0), block: Some(200.0),
            fallback_vertical: false,
        });
        style
    }

    fn close(actual: [f32; 2], expected: [f32; 2]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
        }
    }

    #[test]
    fn table_spacing_owner_default_absolute_and_em_computation_do_not_allocate_rare() {
        let mut style = ComputedStyle::default();
        bind_owner_context(&mut style, 20.0, 12.0, [800.0, 600.0], QueryContainerSizes::default());
        assert!(style.rare.is_none());
        assign(&mut style, "3px 7px");
        bind_owner_context(&mut style, 20.0, 12.0, [800.0, 600.0], QueryContainerSizes::default());
        assert!(style.rare.is_none());
        assert_eq!(style.border_spacing_h, CssLength::Px(3.0));
        assert_eq!(style.border_spacing_v, CssLength::Px(7.0));
        assign(&mut style, "1em 2em");
        bind_owner_context(&mut style, 20.0, 12.0, [800.0, 600.0], QueryContainerSizes::default());
        let mut child = ComputedStyle::default();
        copy(&mut child, &style);
        child.font.font_size = CssLength::Px(40.0);
        bind_owner_context(&mut child, 40.0, 12.0, [800.0, 600.0], QueryContainerSizes::default());
        assert_eq!(child.border_spacing_h, CssLength::Px(20.0));
        assert_eq!(child.border_spacing_v, CssLength::Px(40.0));
        assert!(style.rare.is_none() && child.rare.is_none());
    }

    #[test]
    fn table_spacing_owner_negative_math_and_unbound_used_values_clamp_without_nan() {
        let mut style = ComputedStyle::default();
        assign(&mut style, "calc(-5px) max(-3em, -2px)");
        bind_owner_context(&mut style, 20.0, 12.0, [800.0, 600.0], QueryContainerSizes::default());
        assert_eq!(style.border_spacing_h, CssLength::Px(0.0));
        assert_eq!(style.border_spacing_v, CssLength::Px(0.0));
        assign(&mut style, "calc(-5px) calc(-2em)");
        let engine = crate::layout::LayoutEngine::new();
        assert_eq!(used_pair_for_layout(&style, &engine, 20.0, 12.0), [0.0; 2]);
        assert!(!has_owner(&style));
        assert_eq!(computed_nonnegative(f32::NAN), 0.0);
        assert_eq!(computed_nonnegative(f32::NEG_INFINITY), 0.0);
        assert_eq!(computed_nonnegative(f32::INFINITY), f32::MAX);
    }

    #[test]
    fn table_spacing_owner_measured_root_container_and_viewport_context_survive_inheritance() {
        let mut fonts = cache_test_font_system(false);
        let mut parent = measured_owner("calc(1ch + 10cqi) calc(1rch + 2vw)");
        let root = font_relative_ratios(&mut fonts, &parent);
        let ratio = root.ch.unwrap();
        let owner = parent.rare().table_spacing_owner.clone().unwrap();
        let mut child = ComputedStyle::default();
        copy(&mut child, &parent);
        child.font.font_size = CssLength::Px(80.0);
        child.font.font_family = "monospace".into();
        bind_owner_context(&mut child, 80.0, 12.0, [800.0, 600.0], QueryContainerSizes {
            width: Some(900.0), inline: Some(900.0), ..Default::default()
        });
        assert!(Arc::ptr_eq(&owner, child.rare().table_spacing_owner.as_ref().unwrap()));
        let expected = [20.0 * ratio + 30.0, 12.0 * ratio + 16.0];
        close(used_pair(&child, Some(&mut fonts), root, [800.0, 600.0]).unwrap(), expected);
        finalize(&mut parent, &mut fonts, root, Some([800.0, 600.0]));
        finalize(&mut child, &mut fonts, root, Some([800.0, 600.0]));
        assert_eq!(parent.border_spacing_h, child.border_spacing_h);
        assert_eq!(parent.border_spacing_v, child.border_spacing_v);
        let scope = crate::layout::inline_layout::font_paint_cache_scope(&fonts);
        assert!(!needs_update(&child, scope, root, Some([800.0, 600.0])));
        let cached = *owner.resolved.lock().unwrap();
        close(used_pair(&child, Some(&mut fonts), root, [800.0, 600.0]).unwrap(), expected);
        assert_eq!(*owner.resolved.lock().unwrap(), cached);
        close(used_pair(&child, Some(&mut fonts), root, [400.0, 600.0]).unwrap(),
            [expected[0], 12.0 * ratio + 8.0]);
        let mut cold = measured_owner("calc(1ch + 10cqi) calc(1rch + 2vw)");
        finalize(&mut cold, &mut fonts, root, Some([400.0, 600.0]));
        finalize(&mut child, &mut fonts, root, Some([400.0, 600.0]));
        assert_eq!(cold.border_spacing_h, child.border_spacing_h);
        assert_eq!(cold.border_spacing_v, child.border_spacing_v);
        assign(&mut child, "4px 8px");
        assert!(!has_owner(&child));
        copy(&mut child, &ComputedStyle::default());
        assert!(!has_owner(&child));
    }

    #[test]
    fn table_spacing_owner_font_resource_revision_recomputes_shared_source() {
        use crate::layout::inline_layout::{capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        let mut style = measured_owner("1ch 2ch");
        let root = font_relative_ratios(&mut fonts, &style);
        finalize(&mut style, &mut fonts, root, None);
        let before = style.border_spacing_h.clone();
        let owner = style.rare().table_spacing_owner.clone().unwrap();
        let cached = *owner.resolved.lock().unwrap();
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        let root = font_relative_ratios(&mut fonts, &style);
        let scope = crate::layout::inline_layout::font_paint_cache_scope(&fonts);
        assert!(needs_update(&style, scope, root, None));
        finalize(&mut style, &mut fonts, root, None);
        assert_ne!(before, style.border_spacing_h);
        assert_ne!(cached, *owner.resolved.lock().unwrap());
        assert!(Arc::ptr_eq(&owner, style.rare().table_spacing_owner.as_ref().unwrap()));
        let expected = 20.0 * root.ch.unwrap();
        assert!((style.border_spacing_h.resolve(80.0, 0.0, 12.0) - expected).abs() < 0.001);
    }

    #[test]
    fn table_spacing_owner_missing_measured_fonts_never_publish_or_cache_guesses() {
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), cosmic_text::fontdb::Database::new());
        let mut style = measured_owner("1ch 2ch");
        let source = [style.border_spacing_h.clone(), style.border_spacing_v.clone()];
        let root = FontRelativeRatios::default();
        finalize(&mut style, &mut fonts, root, None);
        assert_eq!([style.border_spacing_h.clone(), style.border_spacing_v.clone()], source);
        let cache = *style.rare().table_spacing_owner.as_ref().unwrap().resolved.lock().unwrap();
        assert!(cache.is_some_and(|cache| cache.values.is_none()));
        assert!(!needs_update(&style, crate::layout::inline_layout::font_paint_cache_scope(&fonts), root, None));
    }

    #[test]
    fn table_spacing_owner_pending_finalization_preserves_shared_style_identity() {
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), cosmic_text::fontdb::Database::new());
        let mut doc = crate::parse_html("<div></div>");
        doc.root.style = Arc::new(measured_owner("1ch 2ch"));
        {
            let mut context = crate::css::fill_stroke::PaintFontFinalization::new(&mut fonts, doc.root.style.clone())
                .with_table_spacing_viewport([800.0, 600.0]);
            context.finalize_node(&mut doc.root);
        }
        let pending = doc.root.style.clone();
        let source = [pending.border_spacing_h.clone(), pending.border_spacing_v.clone()];
        {
            let mut context = crate::css::fill_stroke::PaintFontFinalization::new(&mut fonts, pending.clone())
                .with_table_spacing_viewport([800.0, 600.0]);
            context.finalize_node(&mut doc.root);
            context.finalize_node(&mut doc.root);
        }
        assert!(Arc::ptr_eq(&pending, &doc.root.style));
        assert_eq!([doc.root.style.border_spacing_h.clone(), doc.root.style.border_spacing_v.clone()], source);
        fonts = cache_test_font_system(false);
        let scope = crate::layout::inline_layout::font_paint_cache_scope(&fonts);
        assert!(needs_update(&doc.root.style, scope, FontRelativeRatios::default(), Some([800.0, 600.0])));
        let mut context = crate::css::fill_stroke::PaintFontFinalization::new(&mut fonts, pending.clone())
            .with_table_spacing_viewport([800.0, 600.0]);
        context.finalize_node(&mut doc.root);
        assert!(matches!(doc.root.style.border_spacing_h, CssLength::Px(value) if value > 0.0));
        assert!(!Arc::ptr_eq(&pending, &doc.root.style));
    }

    #[test]
    fn table_spacing_owner_viewport_resize_matches_cold_geometry() {
        let source = "<!doctype html><style>body{margin:0}#owner{border-spacing:2vw 3vh}\
            #table{display:table;width:max-content}#cell{display:table-cell;width:10px;height:10px}</style>\
            <div id=owner><div id=table><div id=cell></div></div></div>";
        let mut warm = crate::parse_html(source);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut warm, 400.0);
        let table = warm.get_element_by_id("table").unwrap();
        assert_eq!(warm.find_webcore(table).unwrap().style.border_spacing_h, CssLength::Px(8.0));
        engine.viewport_h = 300.0;
        engine.layout(&mut warm, 600.0);
        let mut cold = crate::parse_html(source);
        let mut cold_engine = crate::layout::LayoutEngine::new();
        cold_engine.viewport_h = 300.0;
        cold_engine.layout(&mut cold, 600.0);
        let warm = warm.find_webcore(table).unwrap();
        let cold = cold.find_webcore(cold.get_element_by_id("table").unwrap()).unwrap();
        assert_eq!(warm.style.border_spacing_h, CssLength::Px(12.0));
        assert_eq!(warm.style.border_spacing_v, CssLength::Px(9.0));
        assert_eq!(warm.layout.border_rect, cold.layout.border_rect);
        assert!((warm.layout.border_rect.w - 34.0).abs() < 0.01);
    }

    #[test]
    fn table_spacing_owner_font_arrival_updates_warm_inherited_geometry() {
        use crate::layout::inline_layout::{capture_font_metric_environment,
            set_font_metric_override, FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        let source = "<!doctype html><style>html{font:12px 'Rune Cache Fixture'}body{margin:0}\
            #owner{font-size:20px;border-spacing:1ch 2rch}\
            #table{display:table;width:max-content;font-size:40px}\
            #cell{display:table-cell;width:10px;height:10px}</style>\
            <div id=owner><div id=table><div id=cell></div></div></div>";
        let mut warm = crate::parse_html(source);
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), cosmic_text::fontdb::Database::new());
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        engine.layout(&mut warm, 400.0);
        fonts = cache_test_font_system(false);
        // Font arrival changes the resource scope without a stylesheet mutation.
        engine.layout(&mut warm, 400.0);
        let table_id = warm.get_element_by_id("table").unwrap();
        let published = warm.find_webcore(table_id).unwrap();
        assert!(matches!(published.style.border_spacing_h, CssLength::Px(value) if value > 0.0));
        assert!(matches!(published.style.border_spacing_v, CssLength::Px(value) if value > 0.0));
        let previous_width = published.layout.border_rect.w;
        // Once fields are Px, invalidation must consult retained dependencies.
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        engine.layout(&mut warm, 400.0);
        let mut cold = crate::parse_html(source);
        let mut cold_fonts = cache_test_font_system(false);
        let mut cold_engine = crate::layout::LayoutEngine::new();
        cold_engine.font_system = Some(&mut cold_fonts);
        cold_engine.viewport_h = 200.0;
        cold_engine.layout(&mut cold, 400.0);
        let warm = warm.find_webcore(warm.get_element_by_id("table").unwrap()).unwrap();
        let cold = cold.find_webcore(cold.get_element_by_id("table").unwrap()).unwrap();
        assert!((warm.layout.border_rect.w - previous_width).abs() > 0.01);
        let ratio = font_relative_ratios(&mut fonts, &cold.style).ch.unwrap();
        close([warm.style.border_spacing_h.resolve(40.0, 0.0, 12.0),
            warm.style.border_spacing_v.resolve(40.0, 0.0, 12.0)], [20.0 * ratio, 24.0 * ratio]);
        assert_eq!(warm.layout.border_rect, cold.layout.border_rect);
        assert!((warm.layout.border_rect.w - (10.0 + 40.0 * ratio)).abs() < 0.01);
    }

    #[test]
    fn table_spacing_owner_non_table_ancestor_first_geometry_inherit_and_warm_cold() {
        let source = "<!doctype html><style>html{font:12px 'Rune Cache Fixture'}body{margin:0}\
            #owner{font-size:20px;border-spacing:1ch 2ch}\
            .table{display:table;width:max-content;font-size:40px;border-collapse:separate}\
            .row{display:table-row}.cell{display:table-cell;width:10px;height:10px;padding:0;border:0}\
            #explicit{border-spacing:inherit}\
            </style><div id=owner><div class=table id=natural><div class=row><div class=cell></div></div></div>\
            <table class=table id=explicit><tr><td class=cell></td></tr></table>\
            <table class=table id=ua><tr><td class=cell></td></tr></table></div>";
        let mut doc = crate::parse_html(source);
        let mut fonts = cache_test_font_system(false);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 400.0;
        engine.layout(&mut doc, 400.0);
        let owner_id = doc.get_element_by_id("owner").unwrap();
        let owner = doc.find_webcore(owner_id).unwrap();
        let ratio = font_relative_ratios(&mut fonts, &owner.style).ch.unwrap();
        let h = 20.0 * ratio;
        for name in ["natural", "explicit"] {
            let node = doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap();
            assert!((node.style.border_spacing_h.resolve(40.0, 0.0, 12.0) - h).abs() < 0.001);
            assert!((node.layout.border_rect.w - (10.0 + 2.0 * h)).abs() < 0.01,
                "first geometry must use declaring font: {name}: {:?}", node.layout.border_rect);
        }
        let ua = doc.find_webcore(doc.get_element_by_id("ua").unwrap()).unwrap();
        assert_eq!(ua.style.border_spacing_h, CssLength::Px(2.0));
        assert_eq!(ua.style.border_spacing_v, CssLength::Px(2.0));
        assert!(ua.style.rare().table_spacing_owner.is_none());
        assert!((ua.layout.border_rect.w - 14.0).abs() < 0.01);
        let styles: Vec<_> = ["owner", "natural", "explicit", "ua"].map(|name|
            doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap().style.clone()).into();
        engine.layout(&mut doc, 400.0);
        for (name, style) in ["owner", "natural", "explicit", "ua"].into_iter().zip(styles) {
            assert!(Arc::ptr_eq(&style, &doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap().style), "{name}");
        }
        engine.layout(&mut doc, 640.0);
        let mut cold = crate::parse_html(source);
        let mut cold_fonts = cache_test_font_system(false);
        let mut cold_engine = crate::layout::LayoutEngine::new();
        cold_engine.font_system = Some(&mut cold_fonts);
        cold_engine.viewport_h = 400.0;
        cold_engine.layout(&mut cold, 640.0);
        for name in ["natural", "explicit", "ua"] {
            let warm = doc.find_webcore(doc.get_element_by_id(name).unwrap()).unwrap();
            let cold = cold.find_webcore(cold.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!(warm.layout.border_rect, cold.layout.border_rect);
            assert_eq!(warm.style.border_spacing_h, cold.style.border_spacing_h);
            assert_eq!(warm.style.border_spacing_v, cold.style.border_spacing_v);
        }
    }
}
