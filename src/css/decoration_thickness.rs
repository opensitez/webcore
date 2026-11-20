//! Declaring-context lengths survive inheritance; only percentages belong to
//! the eventual decorating box. Paint fallbacks never become computed values.

use crate::layout::inline_layout::FontCacheScope;
use crate::types::{ComputedStyle, CssLength, FontRelativeRatios, QueryContainerSizes};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub(crate) struct DecorationThicknessOwner {
    source: CssLength,
    context: super::fill_stroke::PaintOwner,
    resolved: Mutex<Option<ResolvedThickness>>,
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedThickness {
    scope: FontCacheScope,
    root: [Option<u32>; 4],
    viewport: [f32; 2],
    value: Option<CssLength>,
}

impl PartialEq for DecorationThicknessOwner {
    fn eq(&self, other: &Self) -> bool { self.source == other.source && self.context == other.context }
}

pub(crate) fn has_owner(style: &ComputedStyle) -> bool {
    style.rare().decoration_thickness_owner.is_some()
}

pub(crate) fn retained_heap_bytes(style: &ComputedStyle, seen: &mut std::collections::HashSet<usize>) -> usize {
    let Some(owner) = &style.rare().decoration_thickness_owner else { return 0; };
    if !seen.insert(Arc::as_ptr(owner) as usize) { return 0; }
    let cached = owner.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::size_of::<DecorationThicknessOwner>() + 2 * std::mem::size_of::<usize>()
        + owner.context.retained_heap_bytes(seen)
        + super::grid_parse::length_heap_bytes(&owner.source)
        + cached.as_ref().and_then(|cached| cached.value.as_ref())
            .map_or(0, super::grid_parse::length_heap_bytes)
}

pub(crate) fn clear(style: &mut ComputedStyle) {
    if has_owner(style) { style.rare_mut().decoration_thickness_owner = None; }
}

pub(crate) fn copy(style: &mut ComputedStyle, parent: &ComputedStyle) {
    let owner = parent.rare().decoration_thickness_owner.clone();
    if owner.is_some() || has_owner(style) { style.rare_mut().decoration_thickness_owner = owner; }
}

pub(crate) fn same(a: &ComputedStyle, b: &ComputedStyle) -> bool {
    a.box_.text_decoration_thickness == b.box_.text_decoration_thickness
        && a.rare().text_decoration_from_font == b.rare().text_decoration_from_font
        && a.rare().decoration_thickness_owner == b.rare().decoration_thickness_owner
}

pub(crate) fn copy_result(style: &mut ComputedStyle, source: &ComputedStyle) {
    crate::set_if_changed!(style.box_.text_decoration_thickness, source.box_.text_decoration_thickness.clone());
    copy(style, source);
    if style.rare().text_decoration_from_font != source.rare().text_decoration_from_font {
        style.rare_mut().text_decoration_from_font = source.rare().text_decoration_from_font;
    }
}

pub(crate) fn needs_binding(style: &ComputedStyle) -> bool {
    !has_owner(style) && (style.box_.text_decoration_thickness.has_font_relative()
        || super::length_needs_container_context(&style.box_.text_decoration_thickness))
}

pub(crate) fn bind_owner_context(style: &mut ComputedStyle, font_px: f32, root_font_px: f32,
    viewport: [f32; 2], query: QueryContainerSizes) {
    if !needs_binding(style) { return; }
    let owner = DecorationThicknessOwner { source: style.box_.text_decoration_thickness.clone(),
        context: super::fill_stroke::PaintOwner::capture(style, font_px, root_font_px, viewport, query),
        resolved: Mutex::new(None) };
    style.rare_mut().decoration_thickness_owner = Some(Arc::new(owner));
}

impl DecorationThicknessOwner {
    fn root_key(&self, root: FontRelativeRatios) -> [Option<u32>; 4] {
        if self.source.has_root_font_relative() {
            [root.ex,root.ch,root.ic,root.cap].map(|value| value.map(f32::to_bits))
        } else { [None; 4] }
    }

    fn resolve(&self, fonts: &mut cosmic_text::FontSystem, root: FontRelativeRatios,
        viewport: [f32; 2]) -> Option<CssLength> {
        let scope = crate::layout::inline_layout::font_paint_cache_scope(fonts);
        let key = self.root_key(root);
        let mut cache = self.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = &*cache
            && cached.scope == scope && cached.root == key && cached.viewport == viewport {
            return cached.value.clone();
        }
        let value = self.context.computed_length(&self.source, Some(&mut *fonts), root, viewport, false);
        *cache = Some(ResolvedThickness {
            scope: crate::layout::inline_layout::font_paint_cache_scope(fonts),
            root: key, viewport, value: value.clone(),
        });
        value
    }
}

pub(crate) fn needs_update(style: &ComputedStyle, scope: FontCacheScope, root: FontRelativeRatios,
    viewport: Option<[f32; 2]>) -> bool {
    let Some(owner) = &style.rare().decoration_thickness_owner else { return false; };
    let viewport = viewport.unwrap_or(owner.context.viewport());
    let cache = owner.resolved.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    !cache.as_ref().is_some_and(|cached| cached.scope == scope && cached.root == owner.root_key(root)
        && cached.viewport == viewport
        && cached.value.as_ref().is_none_or(|value| value == &style.box_.text_decoration_thickness))
}

pub(crate) fn finalize(style: &mut ComputedStyle, fonts: &mut cosmic_text::FontSystem,
    root: FontRelativeRatios, viewport: Option<[f32; 2]>) {
    let Some(owner) = style.rare().decoration_thickness_owner.clone() else { return; };
    if let Some(value) = owner.resolve(fonts, root, viewport.unwrap_or(owner.context.viewport())) {
        style.box_.text_decoration_thickness = value;
    }
}

/// Layout must see the declaring context before its paint copy freezes the
/// percentage at a receiving IFC. Missing fonts use only a transient fallback.
pub(crate) fn used_length(style: &ComputedStyle, engine: &crate::layout::LayoutEngine) -> Option<CssLength> {
    let owner = style.rare().decoration_thickness_owner.as_ref()?;
    let root = if owner.source.has_root_font_relative() { engine.length_font_metrics(style).root }
        else { FontRelativeRatios::default() };
    let viewport = [engine.viewport_w, engine.viewport_h];
    let mut fonts = engine.font_system.map(|fonts| unsafe { &mut *fonts });
    if let Some(fonts) = fonts.as_deref_mut()
        && let Some(value) = owner.resolve(fonts, root, viewport) { return Some(value); }
    owner.context.computed_length(&owner.source, fonts, root, viewport, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::inline_layout::{cache_test_font_system, font_relative_ratios,
        font_paint_cache_scope};

    fn assign(style: &mut ComputedStyle, value: &str) {
        crate::css::apply_property(style, "text-decoration-thickness", value);
    }

    fn owner(value: &str) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        style.font.font_family = "'Rune Cache Fixture'".into();
        style.font.font_size = CssLength::Px(20.0);
        assign(&mut style, value);
        bind_owner_context(&mut style, 20.0, 12.0, [800.0,600.0], QueryContainerSizes {
            width:Some(300.0), height:Some(200.0), inline:Some(300.0), block:Some(200.0),
            fallback_vertical:false,
        });
        style
    }

    #[test]
    fn decoration_owner_units_common_values_do_not_allocate_metadata() {
        for value in ["auto", "0", "2px", "10%"] {
            let mut style = ComputedStyle::default();
            assign(&mut style,value);
            bind_owner_context(&mut style,20.0,12.0,[800.0,600.0],Default::default());
            assert!(!has_owner(&style), "{value}");
            assert!(style.rare.is_none(), "{value}");
        }
    }

    #[test]
    fn decoration_owner_units_memory_accounts_shared_source_and_cached_math_once() {
        let mut style = owner("calc(10% + 1ch)");
        let mut seen = std::collections::HashSet::new();
        let pending = retained_heap_bytes(&style,&mut seen);
        assert!(pending > std::mem::size_of::<DecorationThicknessOwner>());
        let mut child = ComputedStyle::default();
        copy_result(&mut child,&style);
        assert_eq!(retained_heap_bytes(&child,&mut seen),0);
        let mut fonts = cache_test_font_system(false);
        finalize(&mut style,&mut fonts,Default::default(),None);
        let resolved = retained_heap_bytes(&style,&mut Default::default());
        assert!(resolved > pending, "the cached boxed expression is a separate allocation");
        assign(&mut style,"2px");
        assert_eq!(retained_heap_bytes(&style,&mut Default::default()),0);
        assert_eq!(retained_heap_bytes(&child,&mut Default::default()),resolved);
    }

    #[test]
    fn decoration_owner_units_inheritance_shares_context_and_preserves_percentages() {
        let mut fonts = cache_test_font_system(false);
        let parent = owner("calc(10% + 1ch + 1rch + 10cqi)");
        let root = font_relative_ratios(&mut fonts,&parent);
        let mut child = ComputedStyle::default();
        copy_result(&mut child,&parent);
        child.font.font_size = CssLength::Px(80.0);
        child.font.font_family = "monospace".into();
        bind_owner_context(&mut child,80.0,30.0,[400.0,900.0],Default::default());
        assert!(Arc::ptr_eq(parent.rare().decoration_thickness_owner.as_ref().unwrap(),
            child.rare().decoration_thickness_owner.as_ref().unwrap()));
        finalize(&mut child,&mut fonts,root,None);
        let expected = 8.0 + root.ch.unwrap()*32.0 + 30.0;
        assert!((child.box_.text_decoration_thickness.resolve(80.0,80.0,30.0)-expected).abs()<0.001);
        assert!(child.box_.text_decoration_thickness.has_percentage());
        assert!(!needs_update(&child,font_paint_cache_scope(&fonts),root,None));
        assign(&mut child,"4px");
        assert!(!has_owner(&child));
        copy_result(&mut child,&ComputedStyle::default());
        assert!(!has_owner(&child));
    }

    #[test]
    fn decoration_owner_units_unavailable_metrics_cached_without_publishing_guesses() {
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(),
            cosmic_text::fontdb::Database::new());
        let mut style = owner("calc(10% + 1ch)");
        let source = style.box_.text_decoration_thickness.clone();
        finalize(&mut style,&mut fonts,Default::default(),None);
        assert_eq!(style.box_.text_decoration_thickness,source);
        assert!(style.rare().decoration_thickness_owner.as_ref().unwrap().resolved.lock()
            .unwrap().as_ref().is_some_and(|cached| cached.value.is_none()));
        assert!(!needs_update(&style,font_paint_cache_scope(&fonts),Default::default(),None));
        let mut fonts = cache_test_font_system(false);
        let root = font_relative_ratios(&mut fonts,&style);
        assert!(needs_update(&style,font_paint_cache_scope(&fonts),root,None));
        finalize(&mut style,&mut fonts,root,None);
        assert!(!style.box_.text_decoration_thickness.has_font_relative());
        assert!((style.box_.text_decoration_thickness.resolve(80.0,80.0,30.0)
            -(8.0+20.0*root.ch.unwrap())).abs()<0.001);
    }

    #[test]
    fn decoration_owner_units_resource_revision_updates_shared_computed_length() {
        use crate::layout::inline_layout::{capture_font_metric_environment,
            set_font_metric_override,FontMetricOverride};
        let _restore = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        let mut style = owner("1ch");
        let root = font_relative_ratios(&mut fonts,&style);
        finalize(&mut style,&mut fonts,root,None);
        let first = style.box_.text_decoration_thickness.clone();
        let identity = style.rare().decoration_thickness_owner.clone().unwrap();
        set_font_metric_override("Rune Cache Fixture",FontMetricOverride {
            size_adjust:Some(1.25),..Default::default()
        });
        let root = font_relative_ratios(&mut fonts,&style);
        assert!(needs_update(&style,font_paint_cache_scope(&fonts),root,None));
        finalize(&mut style,&mut fonts,root,None);
        assert_ne!(style.box_.text_decoration_thickness,first);
        assert!(Arc::ptr_eq(&identity,style.rare().decoration_thickness_owner.as_ref().unwrap()));
        assert!((style.box_.text_decoration_thickness.resolve(80.0,80.0,30.0)-20.0*root.ch.unwrap()).abs()<0.001);
    }
}
