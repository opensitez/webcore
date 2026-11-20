//! Inheritance: which properties inherit, copying them from a parent, and
//! the animation overrides layered on top.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use std::collections::{HashMap, HashSet};

const MAX_INHERITED_STYLE_PARENTS: usize = 256;

struct InheritedStyleEntry {
    // Retention prevents address reuse and forces subsequent parent edits to COW.
    parent: std::sync::Arc<ComputedStyle>,
    /// Boxed so map growth moves a pointer, not a whole style.
    initial: Option<Box<ComputedStyle>>,
}

#[derive(Default)]
pub(super) struct InheritedStyleCache {
    parents: HashMap<usize, InheritedStyleEntry>,
    order: std::collections::VecDeque<usize>,
}

#[cfg(test)]
thread_local! {
    static INHERITED_STYLE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static INHERITED_STYLE_FIFO_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static INHERITED_STYLE_INITIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn uncached_initial_style(parent: Option<&ComputedStyle>) -> ComputedStyle {
    let mut style = ComputedStyle::default();
    if let Some(parent) = parent {
        #[cfg(test)]
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(count.get() + 1));
        style.inherit_from(parent);
        style.relative_font_weight_base = Some(parent.font.font_weight);
    }
    style
}

impl InheritedStyleCache {
    pub(super) fn register_parent(&mut self, parent: &std::sync::Arc<ComputedStyle>) {
        #[cfg(test)]
        if inherited_style_fifo_disabled() {
            if self.parents.len() < MAX_INHERITED_STYLE_PARENTS {
                self.parents.entry(std::sync::Arc::as_ptr(parent) as usize)
                    .or_insert_with(|| InheritedStyleEntry { parent: parent.clone(), initial: None });
            }
            return;
        }
        let identity = std::sync::Arc::as_ptr(parent) as usize;
        if self.parents.contains_key(&identity) { return; }
        if self.parents.len() == MAX_INHERITED_STYLE_PARENTS {
            let oldest = self.order.pop_front().expect("retained inherited parent has FIFO entry");
            self.parents.remove(&oldest);
        }
        self.parents.insert(identity, InheritedStyleEntry { parent: parent.clone(), initial: None });
        self.order.push_back(identity);
    }

    /// The retained `Arc` of a registered parent, found by its address.
    pub(super) fn registered_parent(&self, parent: &ComputedStyle) -> Option<&std::sync::Arc<ComputedStyle>> {
        self.parents.get(&(parent as *const ComputedStyle as usize))
            .map(|entry| &entry.parent).filter(|retained| std::ptr::eq(retained.as_ref(), parent))
    }

    pub(super) fn initial_style(&mut self, parent: Option<&ComputedStyle>) -> ComputedStyle {
        #[cfg(test)]
        if INHERITED_STYLE_REUSE_DISABLED.with(|disabled| disabled.get()) {
            return uncached_initial_style(parent);
        }
        let Some(parent) = parent else { return uncached_initial_style(None); };
        let identity = parent as *const ComputedStyle as usize;
        let Some(entry) = self.parents.get_mut(&identity) else {
            // Borrowed external parents cannot authenticate retained identity.
            return uncached_initial_style(Some(parent));
        };
        debug_assert!(std::ptr::eq(parent, entry.parent.as_ref()));
        entry.initial.get_or_insert_with(|| Box::new(uncached_initial_style(Some(parent)))).as_ref().clone()
    }
}

#[cfg(test)]
pub(super) fn inherited_style_fifo_disabled() -> bool {
    INHERITED_STYLE_FIFO_DISABLED.with(|flag| flag.get())
}

#[cfg(test)]
mod inherited_style_preparation_tests {
    use super::*;
    use std::sync::Arc;

    struct ReuseMode(bool);
    impl ReuseMode {
        fn new(disabled: bool) -> Self {
            Self(INHERITED_STYLE_REUSE_DISABLED.with(|flag| flag.replace(disabled)))
        }
    }
    impl Drop for ReuseMode {
        fn drop(&mut self) {
            INHERITED_STYLE_REUSE_DISABLED.with(|flag| flag.set(self.0));
        }
    }

    #[test]
    fn inherited_style_preparation_reuses_identity_and_isolates_parent_and_result_cow() {
        let _mode = ReuseMode::new(false);
        let mut parent = Arc::new(ComputedStyle::default());
        apply_property(Arc::make_mut(&mut parent), "font-size", "24px");
        apply_property(Arc::make_mut(&mut parent), "font-family", "serif");
        apply_property(Arc::make_mut(&mut parent), "quotes", "'A' 'B'");
        let mut cache = InheritedStyleCache::default();
        cache.register_parent(&parent);
        let expected = uncached_initial_style(Some(&parent));
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        for _ in 0..1024 {
            assert_eq!(cache.initial_style(Some(&parent)), expected);
        }
        assert_eq!(INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()), 1);
        let retained = parent.clone();
        let mut child = cache.initial_style(Some(&parent));
        apply_property(&mut child, "quotes", "'C' 'D'");
        apply_property(&mut child, "font-size", "10px");
        assert_ne!(child, expected);
        assert_eq!(cache.initial_style(Some(&parent)), expected);
        apply_property(Arc::make_mut(&mut parent), "font-size", "32px");
        apply_property(Arc::make_mut(&mut parent), "color", "red");
        assert!(!Arc::ptr_eq(&parent, &retained));
        cache.register_parent(&parent);
        assert_eq!(cache.initial_style(Some(&parent)), uncached_initial_style(Some(&parent)));
        assert_eq!(cache.initial_style(Some(&retained)), expected);
        let equal_distinct = Arc::new((*retained).clone());
        cache.register_parent(&equal_distinct);
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        assert_eq!(cache.initial_style(Some(&equal_distinct)), expected);
        assert_eq!(INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()), 1,
            "equal contents in a distinct allocation require their own identity preparation");
    }

    #[test]
    fn inherited_style_preparation_bounds_retention_and_keeps_borrowed_fallback() {
        let _mode = ReuseMode::new(false);
        let mut cache = InheritedStyleCache::default();
        let parents: Vec<_> = (0..MAX_INHERITED_STYLE_PARENTS + 8)
            .map(|_| Arc::new(ComputedStyle::default())).collect();
        for parent in &parents {
            cache.register_parent(parent);
            assert_eq!(cache.initial_style(Some(parent)), uncached_initial_style(Some(parent)));
        }
        assert_eq!(cache.parents.len(), MAX_INHERITED_STYLE_PARENTS);
        let borrowed = ComputedStyle::default();
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        for _ in 0..4 {
            assert_eq!(cache.initial_style(Some(&borrowed)), uncached_initial_style(Some(&borrowed)));
        }
        assert_eq!(INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()), 8);
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        for _ in 0..4 { cache.initial_style(Some(parents.last().unwrap())); }
        assert_eq!(INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()), 0);
        assert_eq!(cache.order.len(), MAX_INHERITED_STYLE_PARENTS);
        assert_eq!(cache.initial_style(None), ComputedStyle::default());
    }

    fn assert_styles(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}", actual.tag, actual.attributes.get("id"));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles(actual, expected);
        }
    }

    struct FifoMode(bool);
    impl FifoMode {
        fn new(legacy: bool) -> Self {
            Self(INHERITED_STYLE_FIFO_DISABLED.with(|flag| flag.replace(legacy)))
        }
    }
    impl Drop for FifoMode {
        fn drop(&mut self) {
            INHERITED_STYLE_FIFO_DISABLED.with(|flag| flag.set(self.0));
        }
    }

    #[test]
    fn inherited_style_fifo_late_groups_have_exact_initialization_reduction() {
        let parents: Vec<_> = (0..512).map(|_| Arc::new(ComputedStyle::default())).collect();
        let run = |legacy| {
            let _mode = FifoMode::new(legacy);
            let mut cache = InheritedStyleCache::default();
            INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
            for parent in &parents {
                for _ in 0..32 {
                    cache.register_parent(parent);
                    cache.initial_style(Some(parent));
                }
            }
            assert_eq!(cache.parents.len(), MAX_INHERITED_STYLE_PARENTS);
            INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get())
        };
        assert_eq!(run(true), 256 + 256 * 32);
        assert_eq!(run(false), 512);
    }

    #[test]
    fn inherited_style_fifo_eviction_revisit_cow_and_borrowed_fallback_are_exact() {
        let _mode = FifoMode::new(false);
        let mut cache = InheritedStyleCache::default();
        let mut parent = Arc::new(ComputedStyle::default());
        apply_property(Arc::make_mut(&mut parent), "font-size", "24px");
        cache.register_parent(&parent);
        let expected = uncached_initial_style(Some(&parent));
        assert_eq!(cache.initial_style(Some(&parent)), expected);
        let others: Vec<_> = (0..256).map(|_| Arc::new(ComputedStyle::default())).collect();
        for other in &others { cache.register_parent(other); cache.initial_style(Some(other)); }
        assert!(!cache.parents.contains_key(&(Arc::as_ptr(&parent) as usize)));
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        assert_eq!(cache.initial_style(Some(&parent)), expected);
        assert_eq!(INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()), 1,
            "an evicted borrowed identity cannot silently re-admit itself");
        cache.register_parent(&parent);
        assert_eq!(cache.initial_style(Some(&parent)), expected);
        let order = cache.order.clone();
        for _ in 0..8 { cache.register_parent(&parent); }
        assert_eq!(cache.order, order, "hits neither enqueue duplicates nor evict");
        let retained = parent.clone();
        apply_property(Arc::make_mut(&mut parent), "color", "red");
        assert!(!Arc::ptr_eq(&parent, &retained));
        cache.register_parent(&parent);
        assert_eq!(cache.initial_style(Some(&parent)), uncached_initial_style(Some(&parent)));
        assert_eq!(cache.initial_style(Some(&retained)), expected);
        let borrowed = ComputedStyle::default();
        let size = cache.parents.len();
        for _ in 0..4 {
            assert_eq!(cache.initial_style(Some(&borrowed)), uncached_initial_style(Some(&borrowed)));
        }
        assert_eq!(cache.parents.len(), size);
        assert_eq!(cache.order.len(), size);
    }

    #[test]
    fn inherited_style_fifo_serial_and_cursor_late_groups_match_first256_oracle() {
        let mut html = String::from("<style>main{font-size:19px;color:green}.leaf{font-weight:bolder}.leaf:nth-child(odd){color:inherit}</style><main>");
        for group in 0..320 {
            html.push_str(&format!("<section id=group-{group}>"));
            for child in 0..8 {
                html.push_str(&format!("<span id=leaf-{group}-{child} class=leaf>Text</span>"));
            }
            html.push_str("</section>");
        }
        html.push_str("</main>");
        let input = crate::html::parse_html_with_hooks_defer_cascade(&html, "", |_, _| {});
        for cursor in [false, true] {
            let (expected, old_count) = {
                let _mode = FifoMode::new(true);
                run(&input, 420.0, false, cursor)
            };
            let (actual, count) = {
                let _mode = FifoMode::new(false);
                run(&input, 420.0, false, cursor)
            };
            assert_styles(&actual.root, &expected.root);
            assert!(count < old_count, "cursor={cursor} inherited initializations {old_count}->{count}");
        }
    }

    #[test]
    fn inherited_style_fifo_deep_eviction_restores_serial_parent_before_later_siblings() {
        let mut html = String::from("<main id=outer><section id=deep>");
        for index in 0..280 {
            html.push_str(&format!("<div id=nested-{index}><span>Deep</span></div>"));
        }
        html.push_str("</section>");
        for index in 0..16 { html.push_str(&format!("<span id=late-{index}>Late</span>")); }
        html.push_str("</main>");
        let input = crate::html::parse_html_with_hooks_defer_cascade(&html, "", |_, _| {});
        let outer = input.get_node(input.get_element_by_id("outer").unwrap()).unwrap();
        assert_eq!(outer.children.len(), 17);
        let intervening = &outer.children[0];
        assert_eq!(intervening.attributes.get("id").map(String::as_str), Some("deep"));
        assert_eq!(intervening.children.len(), 280);
        let mut parents = HashSet::new();
        for parent in &intervening.children {
            assert_eq!(parent.tag, "div");
            assert!(parent.node_id != 0 && parents.insert(parent.node_id));
            assert_eq!(parent.children.len(), 1);
            assert_eq!(parent.children[0].tag, "span");
        }
        assert!(parents.len() > MAX_INHERITED_STYLE_PARENTS);
        let mut pending = vec![(&input.root, 0usize)];
        while let Some((node, depth)) = pending.pop() {
            assert!(depth <= 8, "eviction fixture must stay shallow: {} depth={depth}", node.tag);
            pending.extend(node.children.iter().map(|child| (child, depth + 1)));
        }
        for cursor in [false, true] {
            let expected = {
                let _mode = FifoMode::new(true);
                run(&input, 420.0, false, cursor).0
            };
            let actual = {
                let _mode = FifoMode::new(false);
                run(&input, 420.0, false, cursor).0
            };
            assert_styles(&actual.root, &expected.root);
        }
    }

    #[test]
    fn inherited_style_fifo_geometry_pixels_and_mutations_match_first256() {
        fn geometry(a: &WebCore, b: &WebCore) {
            assert_eq!(a.tag, b.tag);
            assert_eq!(a.text, b.text);
            assert_eq!(a.style, b.style);
            assert_eq!(a.cascade_dirty, b.cascade_dirty);
            assert_eq!(a.has_dirty_descendant, b.has_dirty_descendant);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.layout.baseline, b.layout.baseline);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                assert_eq!(a.char_x, b.char_x);
            }
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { geometry(a, b); }
        }
        let mut html = String::from("<style>html{scrollbar-width:none}body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}@property --ink{syntax:'<color>';inherits:true;initial-value:green}main{--ink:purple;counter-reset:n}section{counter-increment:n}.leaf{color:var(--ink);font-weight:bolder}.leaf::before{content:counter(n);color:green}@layer base,theme;@layer base{.leaf{margin-left:2px}}@layer theme{.leaf{margin-left:revert-layer}}</style><main>");
        for group in 0..272 {
            html.push_str(&format!("<section id=group-{group}><span id=leaf-{group} class=leaf dir=rtl>ABC 123</span><input id=control-{group} value=Ready></section>"));
        }
        html.push_str("</main>");
        for scale in [1.0, 2.0] {
            for cursor in [false, true] {
                for tiled in [false, true] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    // Document clones intentionally omit the DOM arena. Mutations
                    // below use the live DOM API, so start from a parsed owner.
                    let mut input = crate::html::parse_html_with_hooks_defer_cascade(
                        &html, "", |_, _| {});
                    input.device_pixel_ratio = scale;
                    for (stage, width) in [(0, 420.0), (1, 260.0), (2, 460.0)] {
                        if stage == 1 {
                            let id = input.get_element_by_id("leaf-270").unwrap();
                            input.set_text_content(id, "Changed text 456");
                        }
                        if stage == 2 {
                            input.stylesheet.parse_and_add_author("main{font-size:19px;--ink:blue}");
                        }
                        let mut paint = |legacy| {
                            let _mode = FifoMode::new(legacy);
                            let mut doc = run(&input, width, false, cursor).0;
                            let mut engine = crate::layout::LayoutEngine::new();
                            engine.viewport_h = 480.0;
                            engine.scale = scale;
                            engine.font_system = Some(&mut renderer.font_system);
                            engine.layout_no_cascade(&mut doc, width);
                            drop(engine);
                            renderer.invalidate_display_list();
                            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (480.0 * scale) as u32).unwrap();
                            renderer.render(&mut doc, &mut pixels, scale);
                            (doc, pixels.data().to_vec())
                        };
                        let expected = paint(true);
                        let actual = paint(false);
                        geometry(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "DPR={scale} cursor={cursor} tiled={tiled} stage={stage}");
                    }
                }
            }
        }
    }

    #[test]
    fn inherited_style_fifo_cursor_cancellation_never_publishes_partial_styles() {
        use std::sync::atomic::AtomicBool;
        let html = format!("<main>{}</main>", "<section><span>Text</span></section>".repeat(320));
        let input = crate::html::parse_html_with_hooks_defer_cascade(&html, "", |_, _| {});
        for legacy in [false, true] {
            let _mode = FifoMode::new(legacy);
            let cancelled = AtomicBool::new(true);
            assert!(crate::css::CascadeCursor::new_cancellable(input.clone(), &cancelled).is_err());
            let mut cursor = crate::css::CascadeCursor::new(input.clone());
            cursor.step(8, std::time::Duration::ZERO);
            assert!(!cursor.is_complete());
            assert!(cursor.into_document().is_none());
        }
    }

    fn run(input: &Document, width: f32, disabled: bool, cursor: bool) -> (Document, usize) {
        let _mode = ReuseMode::new(disabled);
        let mut doc = input.clone();
        doc.viewport_w = width;
        doc.viewport_h = 480.0;
        doc.stylesheet.set_media_environment(width, 480.0, doc.device_pixel_ratio);
        doc.stylesheet.resolve_variables_for_viewport(width, 480.0);
        doc.stylesheet.rebuild_index();
        INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        if cursor {
            let mut work = crate::css::CascadeCursor::new(doc);
            assert!(!work.uses_whole_pass_fallback());
            while !work.is_complete() { work.step(7, std::time::Duration::ZERO); }
            doc = work.into_document().unwrap();
        } else {
            crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                16.0, width, 480.0, 0, false);
        }
        (doc, INHERITED_STYLE_INITIALIZATIONS.with(|count| count.get()))
    }

    #[test]
    fn inherited_style_preparation_matches_uncached_generic_pages_and_cursor() {
        for css in [
            "html{font-size:18px}main{font:italic 20px/1.4 serif;color:#123456;quotes:'A' 'B'}\n\
             .item{font-weight:bolder;font-size:1.2em}.item:nth-child(odd){color:inherit}\n\
             .item:nth-child(3n){font-size:initial}.item:nth-child(5n){font-weight:unset}\n\
             @media(min-width:600px){main{font-size:28px;writing-mode:vertical-rl}}",
            "@property --gap{syntax:'<length>';inherits:false;initial-value:3px}\n\
             @property --ink{syntax:'<color>';inherits:true;initial-value:green}\n\
             main{--gap:7px;--ink:red;--space:2em;font-size:21px}\n\
             .item{padding:var(--gap);color:var(--ink);margin-left:var(--space)}\n\
             .item:nth-child(odd){--ink:blue}.item:nth-child(3n){--gap:initial}\n\
             @media(min-width:600px){main{--space:3rem;--ink:purple}}",
            "@layer base,theme;@layer base{main{font-size:22px;color:green}.item{color:red}}\n\
             @layer theme{.item{color:revert-layer;font-size:inherit}}\n\
             .item:nth-child(odd){color:unset}.item:nth-child(3n){font-size:revert}\n\
             .item:nth-child(5n){font-family:initial}.item:nth-child(7n){line-height:inherit}",
        ] {
            let children = (0..256).map(|index| format!(
                "<p id=item-{index} class=item>Text<span id=nested-{index}-a>Nested</span><em id=nested-{index}-b>Detail</em></p>"
            )).collect::<String>();
            let mut input = crate::parse_html(&format!("<style>{css}</style><main>{children}</main>"));
            for width in [320.0, 900.0] {
                let (expected, uncached) = run(&input, width, true, false);
                let (actual, cached) = run(&input, width, false, false);
                assert_styles(&actual.root, &expected.root);
                assert!(cached * 2 < uncached, "inherited setups cached={cached} uncached={uncached}; {css}");
                let (resumed, resumed_count) = run(&input, width, false, true);
                assert_styles(&resumed.root, &expected.root);
                assert!(resumed_count * 2 < uncached, "cursor inherited setups={resumed_count} uncached={uncached}");
            }
            // A newly streamed font/style source and changed registration inputs
            // get a fresh pass-local cache; no prior computed result is reused.
            input.stylesheet.parse_and_add_author("main{font-size:31px;font-family:monospace;--ink:orange;--space:4em}");
            input.stylesheet.rebuild_index();
            let (expected, _) = run(&input, 900.0, true, false);
            let (actual, _) = run(&input, 900.0, false, false);
            assert_styles(&actual.root, &expected.root);
        }
    }
}

pub(crate) fn copy_property_from_style(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    prop: &str,
) {
    // Cascade rollback snapshots can still contain deferred logical writes.
    // Resolve those only on this uncommon path; computed parents need no copy.
    if !parent.rare().logical_declarations.is_empty() {
        let mut resolved = parent.clone();
        super::apply::finalize_logical(&mut resolved);
        copy_property_from_style(style, &resolved, prop);
        return;
    }
    use properties::PropertyId::*;
    let id = properties::resolve(prop);
    let longhands = property_defs::get(id).longhands;
    if matches!(id, Fill | Stroke) { super::fill_stroke::copy_legacy(style, parent, id); }
    if !longhands.is_empty() {
        for &longhand in longhands {
            copy_property_from_style(style, parent, property_defs::get(longhand).name);
        }
        return;
    }
    super::forced_colors::copy_system_color(style, parent, id);
    let mask = property_defs::inherited_property_mask(id);
    if !mask.is_empty() {
        let current = style.local_inherited_properties;
        let updated = (current & !mask) | (parent.local_inherited_properties & mask);
        if current != updated {
            style.local_inherited_properties = updated;
        }
    }
    if let Some((slot, aspect)) = super::apply::logical_border_property(id) {
        let value = super::apply::logical_border_from_style(parent, slot, aspect);
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Border(value));
        return;
    }
    let (writing_mode, direction) = parent.logical_property_axes();
    let size = match id {
        InlineSize => Some((LogicalSlot::InlineSize, &parent.box_.width, &parent.box_.height)),
        BlockSize => Some((LogicalSlot::BlockSize, &parent.box_.height, &parent.box_.width)),
        MinInlineSize => Some((
            LogicalSlot::MinInlineSize,
            &parent.box_.min_width,
            &parent.box_.min_height,
        )),
        MinBlockSize => Some((
            LogicalSlot::MinBlockSize,
            &parent.box_.min_height,
            &parent.box_.min_width,
        )),
        MaxInlineSize => Some((
            LogicalSlot::MaxInlineSize,
            &parent.box_.max_width,
            &parent.box_.max_height,
        )),
        MaxBlockSize => Some((
            LogicalSlot::MaxBlockSize,
            &parent.box_.max_height,
            &parent.box_.max_width,
        )),
        _ => None,
    };
    if let Some((slot, horizontal, vertical)) = size {
        let value = if inline_axis_is_horizontal(writing_mode) {
            horizontal
        } else {
            vertical
        };
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Length(slot, value.clone()));
        return;
    }
    let corner = match id {
        BorderStartStartRadius => Some(LogicalCornerSlot::StartStart),
        BorderStartEndRadius => Some(LogicalCornerSlot::StartEnd),
        BorderEndStartRadius => Some(LogicalCornerSlot::EndStart),
        BorderEndEndRadius => Some(LogicalCornerSlot::EndEnd),
        _ => None,
    };
    if let Some(slot) = corner {
        let (x, y) = match physical_corner(slot, writing_mode, direction) {
            LogicalCornerSlot::TopLeft => (
                &parent.border.border_top_left_radius,
                &parent.border.border_top_left_radius_y,
            ),
            LogicalCornerSlot::TopRight => (
                &parent.border.border_top_right_radius,
                &parent.border.border_top_right_radius_y,
            ),
            LogicalCornerSlot::BottomLeft => (
                &parent.border.border_bottom_left_radius,
                &parent.border.border_bottom_left_radius_y,
            ),
            LogicalCornerSlot::BottomRight => (
                &parent.border.border_bottom_right_radius,
                &parent.border.border_bottom_right_radius_y,
            ),
            _ => unreachable!("resolved corner must be physical"),
        };
        style
            .rare_mut()
            .logical_declarations
            .push(LogicalDeclaration::Corner(slot, x.clone(), y.clone()));
        return;
    }
    if let Some(slot) = super::overflow_clip::logical_clip_margin_slot(id) {
        let value = super::overflow_clip::clip_margin_longhand_value(parent, id).unwrap_or("0px").to_owned();
        style.rare_mut().logical_declarations.push(LogicalDeclaration::OverflowClipMargin(slot, value));
        return;
    }
    let (slot, side) = match id {
        ScrollPaddingBlockStart => (
            LogicalSlot::ScrollPaddingBlockStart,
            block_start_side(writing_mode),
        ),
        ScrollPaddingBlockEnd => (
            LogicalSlot::ScrollPaddingBlockEnd,
            opposite(block_start_side(writing_mode)),
        ),
        ScrollPaddingInlineStart => (
            LogicalSlot::ScrollPaddingInlineStart,
            inline_start_side(writing_mode, direction),
        ),
        ScrollPaddingInlineEnd => (
            LogicalSlot::ScrollPaddingInlineEnd,
            opposite(inline_start_side(writing_mode, direction)),
        ),
        ScrollMarginBlockStart => (
            LogicalSlot::ScrollMarginBlockStart,
            block_start_side(writing_mode),
        ),
        ScrollMarginBlockEnd => (
            LogicalSlot::ScrollMarginBlockEnd,
            opposite(block_start_side(writing_mode)),
        ),
        ScrollMarginInlineStart => (
            LogicalSlot::ScrollMarginInlineStart,
            inline_start_side(writing_mode, direction),
        ),
        ScrollMarginInlineEnd => (
            LogicalSlot::ScrollMarginInlineEnd,
            opposite(inline_start_side(writing_mode, direction)),
        ),
        MarginInlineStart => (
            LogicalSlot::MarginInlineStart,
            inline_start_side(writing_mode, direction),
        ),
        MarginInlineEnd => (
            LogicalSlot::MarginInlineEnd,
            opposite(inline_start_side(writing_mode, direction)),
        ),
        MarginBlockStart => (
            LogicalSlot::MarginBlockStart,
            block_start_side(writing_mode),
        ),
        MarginBlockEnd => (
            LogicalSlot::MarginBlockEnd,
            opposite(block_start_side(writing_mode)),
        ),
        PaddingInlineStart => (
            LogicalSlot::PaddingInlineStart,
            inline_start_side(writing_mode, direction),
        ),
        PaddingInlineEnd => (
            LogicalSlot::PaddingInlineEnd,
            opposite(inline_start_side(writing_mode, direction)),
        ),
        PaddingBlockStart => (
            LogicalSlot::PaddingBlockStart,
            block_start_side(writing_mode),
        ),
        PaddingBlockEnd => (
            LogicalSlot::PaddingBlockEnd,
            opposite(block_start_side(writing_mode)),
        ),
        InsetInlineStart => (
            LogicalSlot::InsetInlineStart,
            inline_start_side(writing_mode, direction),
        ),
        InsetInlineEnd => (
            LogicalSlot::InsetInlineEnd,
            opposite(inline_start_side(writing_mode, direction)),
        ),
        InsetBlockStart => (
            LogicalSlot::InsetBlockStart,
            block_start_side(writing_mode),
        ),
        InsetBlockEnd => (
            LogicalSlot::InsetBlockEnd,
            opposite(block_start_side(writing_mode)),
        ),
        _ => return copy_non_logical_property_from_style(style, parent, prop),
    };
    let value = match slot {
        LogicalSlot::ScrollPaddingInlineStart | LogicalSlot::ScrollPaddingInlineEnd
        | LogicalSlot::ScrollPaddingBlockStart | LogicalSlot::ScrollPaddingBlockEnd =>
            super::scroll_spacing::get(parent, true, side),
        LogicalSlot::ScrollMarginInlineStart | LogicalSlot::ScrollMarginInlineEnd
        | LogicalSlot::ScrollMarginBlockStart | LogicalSlot::ScrollMarginBlockEnd =>
            super::scroll_spacing::get(parent, false, side),
        LogicalSlot::MarginInlineStart
        | LogicalSlot::MarginInlineEnd
        | LogicalSlot::MarginBlockStart
        | LogicalSlot::MarginBlockEnd => match side {
            PhysicalSide::Top => &parent.spacing.margin_top,
            PhysicalSide::Right => &parent.spacing.margin_right,
            PhysicalSide::Bottom => &parent.spacing.margin_bottom,
            PhysicalSide::Left => &parent.spacing.margin_left,
        },
        LogicalSlot::PaddingInlineStart
        | LogicalSlot::PaddingInlineEnd
        | LogicalSlot::PaddingBlockStart
        | LogicalSlot::PaddingBlockEnd => match side {
            PhysicalSide::Top => &parent.spacing.padding_top,
            PhysicalSide::Right => &parent.spacing.padding_right,
            PhysicalSide::Bottom => &parent.spacing.padding_bottom,
            PhysicalSide::Left => &parent.spacing.padding_left,
        },
        _ => match side {
            PhysicalSide::Top => &parent.box_.top,
            PhysicalSide::Right => &parent.box_.right,
            PhysicalSide::Bottom => &parent.box_.bottom,
            PhysicalSide::Left => &parent.box_.left,
        },
    };
    style
        .rare_mut()
        .logical_declarations
        .push(LogicalDeclaration::Length(slot, value.clone()));
}

/// Walk the box tree and apply animation overrides on the computed styles.
pub fn apply_animation_overrides(
    node: &mut WebCore,
    overrides: &HashMap<u32, Vec<(String, String)>>,
) {
    let _ = apply_animation_overrides_scoped(node, overrides);
}

pub type AnimationStyleRestore = Vec<(u32, std::sync::Arc<ComputedStyle>)>;

fn apply_animation_property(style: &mut ComputedStyle, prop: &str, value: &str) {
    // css-position-4 §3.4: only a transition sample sets `overlay`; the
    // cascade's `apply_overlay` ignores declarations.
    if prop == "overlay" {
        let auto = value.trim().eq_ignore_ascii_case("auto");
        if style.effects.overlay_sample != Some(auto) { style.effects.overlay_sample = Some(auto); }
        return;
    }
    let ownership = style.local_inherited_properties;
    apply_property(style, prop, value);
    style.local_inherited_properties = ownership;
}

/// Applies animation samples to a style as the scoped overrides do (the
/// ownership bits stay with declarations). The SVG painter applies an
/// instance element's own samples with it.
pub(crate) fn apply_animation_samples(style: &mut ComputedStyle, samples: &[(String, String)]) {
    for (prop, value) in samples { apply_animation_property(style, prop, value); }
}

/// The paint-time scoped overrides: [`apply_animation_overrides_scoped_with_context`]
/// plus each SVG `<use>` element's instance samples and styled shadow tree
/// (`RareStyle::use_instance`, `svg::instance`), saved into the same
/// restore list.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_paint_animation_overrides(
    node: &mut WebCore,
    overrides: &HashMap<u32, Vec<(String, String)>>,
    instance_samples: &HashMap<u32, std::sync::Arc<Vec<(u32, Vec<(String, String)>)>>>,
    instance_trees: &HashMap<u32, std::sync::Arc<crate::svg::instance::InstanceTree>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    viewport: [f32; 2],
    root_font_px: f32,
) -> AnimationStyleRestore {
    let mut restore = if overrides.is_empty() { AnimationStyleRestore::new() }
        else { apply_animation_overrides_scoped_with_context(node, overrides, fonts, viewport, root_font_px) };
    if instance_samples.is_empty() && instance_trees.is_empty() { return restore; }
    type Samples = HashMap<u32, std::sync::Arc<Vec<(u32, Vec<(String, String)>)>>>;
    type Trees = HashMap<u32, std::sync::Arc<crate::svg::instance::InstanceTree>>;
    // One walk for every `<use>`.
    fn attach(node: &mut WebCore, samples: &Samples, trees: &Trees,
        saved: &HashSet<u32>, restore: &mut AnimationStyleRestore, left: &mut usize)
    {
        let own_samples = samples.get(&node.node_id);
        let own_tree = trees.get(&node.node_id);
        if own_samples.is_some() || own_tree.is_some() {
            if !saved.contains(&node.node_id) { restore.push((node.node_id, node.style.clone())); }
            std::sync::Arc::make_mut(&mut node.style).rare_mut().use_instance =
                Some(std::sync::Arc::new(crate::svg::instance::UseInstancePaint {
                    samples: own_samples.cloned(), tree: own_tree.cloned() }));
            *left -= 1;
        }
        for child in &mut node.children {
            if *left == 0 { return; }
            attach(child, samples, trees, saved, restore, left);
        }
    }
    let saved: HashSet<u32> = restore.iter().map(|(id, _)| *id).collect();
    let mut left = instance_trees.len() + instance_samples.keys().filter(|id| !instance_trees.contains_key(id)).count();
    attach(node, instance_samples, instance_trees, &saved, &mut restore, &mut left);
    restore
}

/// web-animations-1 §side-effects: an element whose in-effect animation
/// effect (running, paused or filling) targets a property acts as if its
/// `will-change` named it. Done for the properties that make a backdrop
/// root (filter-effects-2 §backdrop-root), so an opacity animation at 1 still
/// bounds what its descendants' `backdrop-filter` samples (WPT
/// `backdrop-filter-backdrop-root-animation-in-effect`). CSS Animations 1
/// §2 also implies transform behavior even before a CSS effect starts.
fn imply_will_change_for_animated_roots(style: &mut ComputedStyle, props: &[(String, String)]) {
    const ROOT_PROPERTIES: [&str; 8] = ["opacity", "filter", "backdrop-filter", "mix-blend-mode",
        "clip-path", "mask", "mask-image", "mask-border"];
    let mut names: Vec<&str> = Vec::new();
    for (prop, _) in props {
        let hint: &str = if prop == crate::types::animation_runtime::DELAYED_TRANSFORM_HINT {
            "transform"
        } else if ROOT_PROPERTIES.iter().any(|root| prop.eq_ignore_ascii_case(root)) {
            prop
        } else {
            continue;
        };
        if !names.iter().any(|name| name.eq_ignore_ascii_case(hint)) {
            names.push(hint);
        }
    }
    if names.is_empty() { return; }
    let existing = style.effects.will_change.trim();
    let mut all_named = true;
    for name in &names {
        let mut named = false;
        property_defs::for_each_will_change_name(existing, |hint| named |= hint.eq_ignore_ascii_case(name));
        all_named &= named;
    }
    if all_named { return; }
    let mut value = if existing.is_empty() || existing.eq_ignore_ascii_case("auto") {
        String::new()
    } else {
        existing.to_string()
    };
    for name in names {
        if !value.is_empty() { value.push_str(", "); }
        value.push_str(name);
    }
    apply_animation_property(style, "will-change", &value);
}

/// Temporarily apply animation samples on top of computed style.
///
/// CSS animations are not part of the canonical cascade result: the renderer
/// samples them for one frame, then the next frame samples again from the same
/// base style. Permanently writing samples into `node.style` makes animations
/// drift and can make repeating animations appear to stop after a couple of
/// iterations.
pub fn apply_animation_overrides_scoped(
    node: &mut WebCore,
    overrides: &HashMap<u32, Vec<(String, String)>>,
) -> AnimationStyleRestore {
    apply_animation_overrides_scoped_impl(node, overrides, None)
}

struct AnimationPaintPreparation<'a> {
    fonts: super::fill_stroke::PaintFontFinalization<'a>,
    viewport: [f32; 2],
    root_font_px: f32,
    containers: Vec<super::container::ContainerEntry>,
}

pub(crate) fn animation_overrides_use_font_context(
    overrides: &HashMap<u32, Vec<(String, String)>>,
) -> bool {
    overrides.values().flatten().any(|(name, _)| {
        let id = properties::resolve(name);
        super::fill_stroke::is_property(id) || matches!(id, properties::PropertyId::BorderSpacing
            | properties::PropertyId::TextDecorationThickness | properties::PropertyId::TextDecoration)
    })
}

/// A sampled `list-style-type` formats its markers through the counter
/// styles in scope, as a cascaded one does (css-lists-3 §3,
/// css-counter-styles-3 §1; WPT css-shadow `scoped-reference-animation-001/
/// 002`). The cascade published the base style's markers, so after the
/// samples are applied (layout and paint) they are republished. Every node
/// whose marker can change took the sample (directly or inherited) and is
/// in that application's restore list.
pub(crate) fn republish_sampled_markers(root: &mut WebCore, stylesheet: &super::Stylesheet,
    overrides: &HashMap<u32, Vec<(String, String)>>)
{
    if overrides.values().flatten()
        .any(|(property, _)| matches!(property.as_str(), "list-style-type" | "list-style"))
    {
        super::resolve_document_generated_content(root, stylesheet);
    }
}

pub(crate) fn apply_animation_overrides_scoped_with_context(
    node: &mut WebCore,
    overrides: &HashMap<u32, Vec<(String, String)>>,
    fonts: Option<&mut cosmic_text::FontSystem>,
    viewport: [f32; 2],
    root_font_px: f32,
) -> AnimationStyleRestore {
    let contextual_paint = animation_overrides_use_font_context(overrides);
    if !contextual_paint { return apply_animation_overrides_scoped(node, overrides); }
    let Some(fonts) = fonts else { return apply_animation_overrides_scoped(node, overrides); };
    let root_style = if node.tag == "html" { node.style.clone() } else {
        node.children.iter().find(|child| child.tag == "html")
            .map_or(&node.style, |child| &child.style).clone()
    };
    let mut context = AnimationPaintPreparation {
        fonts: super::fill_stroke::PaintFontFinalization::new(fonts, root_style)
            .with_table_spacing_viewport(viewport),
        viewport, root_font_px, containers: Vec::new(),
    };
    apply_animation_overrides_scoped_impl(node, overrides, Some(&mut context))
}

fn apply_animation_overrides_scoped_impl(
    node: &mut WebCore,
    overrides: &HashMap<u32, Vec<(String, String)>>,
    mut context: Option<&mut AnimationPaintPreparation<'_>>,
) -> AnimationStyleRestore {
    if overrides.is_empty() { return Vec::new(); }
    fn remember(node: &WebCore, saved: &mut AnimationStyleRestore, seen: &mut HashSet<u32>) {
        if seen.insert(node.node_id) {
            saved.push((node.node_id, node.style.clone()));
        }
    }

    fn propagate_pseudo_paint(node: &mut WebCore, props: &[(&str, &str)]) {
        if [&node.style.before_style, &node.style.after_style, &node.style.marker_style,
            &node.style.placeholder_style, &node.style.first_line_style, &node.style.first_letter_style,
            &node.style.file_selector_button_style].into_iter().all(Option::is_none) { return; }
        let paint: Vec<_> = props.iter().filter_map(|&(name, _)| {
            let id = properties::resolve(name);
            (super::fill_stroke::is_property(id)
                || matches!(id, properties::PropertyId::Color | properties::PropertyId::BorderSpacing)).then_some((name,
                property_defs::inherited_property_mask(id)))
        }).collect();
        if paint.is_empty() { return; }
        let parent = node.style.clone();
        let has_inheriting_pseudo = [&parent.before_style, &parent.after_style, &parent.marker_style,
            &parent.placeholder_style, &parent.first_line_style, &parent.first_letter_style,
            &parent.file_selector_button_style].into_iter().flatten().any(|pseudo|
                paint.iter().any(|(_, mask)| pseudo.local_inherited_properties & *mask == 0));
        if !has_inheriting_pseudo { return; }
        let style = std::sync::Arc::make_mut(&mut node.style);
        for pseudo in [&mut style.before_style, &mut style.after_style, &mut style.marker_style,
            &mut style.placeholder_style, &mut style.first_line_style, &mut style.first_letter_style,
            &mut style.file_selector_button_style].into_iter().flatten()
        {
            let pseudo = std::sync::Arc::make_mut(pseudo);
            for &(property, mask) in &paint {
                if pseudo.local_inherited_properties & mask == 0 {
                    copy_property_from_parent(pseudo, &parent, property);
                }
            }
            super::apply::finalize_current_color(pseudo);
        }
    }

    fn propagate_scoped(
        children: &mut Vec<WebCore>,
        parent: &ComputedStyle,
        props: &[(&str, &str)],
        saved: &mut AnimationStyleRestore,
        seen: &mut HashSet<u32>,
    ) {
        for child in children {
            let inherits = |(prop, _): &(&str, &str)| {
                let mask = property_defs::inherited_property_mask(properties::resolve(prop));
                // DOM text has no declarations of its own, even when its
                // shared style carries the parent's local ownership bits.
                child.tag.starts_with('#') || child.style.local_inherited_properties & mask == 0
            };
            let inherited = if props.iter().all(inherits) {
                std::borrow::Cow::Borrowed(props)
            } else {
                std::borrow::Cow::Owned(props.iter().copied().filter(inherits).collect::<Vec<_>>())
            };
            if !inherited.is_empty() {
                remember(child, saved, seen);
                for &(prop, val) in inherited.iter() {
                    let style = std::sync::Arc::make_mut(&mut child.style);
                    let id = properties::resolve(prop);
                    if super::fill_stroke::is_property(id) || id == properties::PropertyId::BorderSpacing {
                        // Inherit the sampled computed value and its declaring
                        // owner, never reinterpret raw em/ch/cq units in a child.
                        copy_property_from_parent(style, parent, prop);
                    } else { apply_animation_property(style, prop, val); }
                }
                // An animated font size changes the px a relative line-height
                // inherits (CSS 2 §10.8.1).
                let line_mask = property_defs::inherited_property_mask(properties::PropertyId::LineHeight);
                if child.style.local_inherited_properties & line_mask == 0
                    && inherited.iter().any(|(prop, _)| matches!(*prop, "font-size" | "font"))
                    && parent.font.line_height.inherited_line_height(1.0).is_some()
                {
                    copy_property_from_parent(std::sync::Arc::make_mut(&mut child.style), parent, "line-height");
                }
                super::apply::finalize_current_color(std::sync::Arc::make_mut(&mut child.style));
                propagate_pseudo_paint(child, &inherited);
                propagate_scoped(&mut child.children, &child.style, &inherited, saved, seen);
            }
        }
    }

    fn walk(
        node: &mut WebCore,
        overrides: &HashMap<u32, Vec<(String, String)>>,
        saved: &mut AnimationStyleRestore,
        seen: &mut HashSet<u32>,
        context: &mut Option<&mut AnimationPaintPreparation<'_>>,
    ) {
        // A slot's projected copy of a light child shares its original's id;
        // the original (walked as a light child) takes the sample. Saving
        // the copy's style first restored it onto the original.
        if crate::types::is_projected_slot_subtree(node) { return; }
        if let Some(props) = overrides.get(&node.node_id) {
            remember(node, saved, seen);
            // Names in keyframe values (`position-try-fallbacks`, anchors)
            // belong to the keyframes' tree (css-scoping-1 §3.5; WPT
            // css-animations `keyframes-tree-scoped-property-with-var`),
            // taken as the tree that declared `animation-name`: the
            // element's unstamped values are the document's, then the
            // samples take that tree. (When the keyframes were found in an
            // outer tree, their names still resolve from the inner tree
            // outward.) Nothing is stamped for document animations.
            let keyframes_scope = super::tree_scope::of(&node.style, super::tree_scope::ANIMATION_NAME);
            if keyframes_scope != 0 {
                super::tree_scope::settle(&mut node.style, 0);
            }
            for (prop, val) in props {
                if prop != crate::types::animation_runtime::DELAYED_TRANSFORM_HINT {
                    apply_animation_property(std::sync::Arc::make_mut(&mut node.style), prop, val);
                }
            }
            if keyframes_scope != 0 {
                super::tree_scope::settle(&mut node.style, keyframes_scope);
            }
            imply_will_change_for_animated_roots(std::sync::Arc::make_mut(&mut node.style), props);
            super::apply::finalize_current_color(std::sync::Arc::make_mut(&mut node.style));
            // A visited link paints its colours from its visited variant
            // (selectors-4 §9.1), which the animation reaches too, below the
            // variant's own `!important` declarations (css-cascade-5 §6.1;
            // WPT css-animations `animation-important-002`).
            if node.style.visited_style.is_some() {
                let style = std::sync::Arc::make_mut(&mut node.style);
                if let Some(visited) = style.visited_style.as_deref_mut() {
                    for (prop, val) in props {
                        if super::cascade::VISITED_SAFE_PROPERTIES.contains(&prop.as_str())
                            && !visited.rare().important_properties.contains(&properties::resolve(prop))
                        {
                            apply_animation_property(visited, prop, val);
                        }
                    }
                    super::apply::finalize_current_color(visited);
                }
            }
            if let Some(context) = context.as_deref_mut() {
                let query = super::container::font_query_sizes(context.containers.iter().rev(),
                    node.style.text.writing_mode);
                let font_px = node.style.font_size_px(context.root_font_px, context.root_font_px);
                super::fill_stroke::bind_owner_context(std::sync::Arc::make_mut(&mut node.style),
                    font_px, context.root_font_px, context.viewport, query);
                super::table_spacing::bind_owner_context(std::sync::Arc::make_mut(&mut node.style),
                    font_px, context.root_font_px, context.viewport, query);
                super::decoration_thickness::bind_owner_context(std::sync::Arc::make_mut(&mut node.style),
                    font_px, context.root_font_px, context.viewport, query);
                context.fonts.finalize_node(node);
            }
            let mut inherited = Vec::new();
            for (property, value) in props {
                let id = properties::resolve(property);
                if let Some(def) = super::fill_stroke::property_def(id)
                    && !def.longhands.is_empty()
                {
                    for &longhand in def.longhands {
                        let def = property_defs::get(longhand);
                        if def.inherited { inherited.push((def.name, value.as_str())); }
                    }
                } else if is_inherited_css_prop(property) {
                    inherited.push((property.as_str(), value.as_str()));
                }
            }
            if !inherited.is_empty() {
                propagate_pseudo_paint(node, &inherited);
                propagate_scoped(&mut node.children, &node.style, &inherited, saved, seen);
            }
        }
        let pushed = if let Some(context) = context.as_deref_mut()
            && node.style.container_type != ContainerType::Normal
        {
            context.containers.push(super::container::ContainerEntry {
                scroll_state: None,
                width: if super::container::size_container_eligible(node) { node.layout.content_rect.w } else { f32::NAN },
                height: node.layout.content_rect.h,
                container_type: node.style.container_type, name: String::new(), style: node.style.clone(), attrs: node.attributes.clone(),
            });
            true
        } else { false };
        // A shadow tree's elements paint their samples too (css-scoping-1
        // §3.5 tree-scoped animations).
        if let Some(shadow) = node.shadow_root.as_deref_mut() {
            for child in &mut shadow.children {
                walk(child, overrides, saved, seen, context);
            }
        }
        for child in &mut node.children {
            walk(child, overrides, saved, seen, context);
        }
        if pushed { context.as_deref_mut().unwrap().containers.pop(); }
    }

    let mut saved = Vec::new();
    let mut seen = HashSet::new();
    walk(node, overrides, &mut saved, &mut seen, &mut context);
    saved
}

pub fn restore_animation_overrides(node: &mut WebCore, restore: AnimationStyleRestore) {
    if restore.is_empty() {
        return;
    }
    let styles: HashMap<u32, std::sync::Arc<ComputedStyle>> = restore.into_iter().collect();
    fn walk(node: &mut WebCore, styles: &HashMap<u32, std::sync::Arc<ComputedStyle>>) {
        if crate::types::is_projected_slot_subtree(node) { return; }
        if let Some(style) = styles.get(&node.node_id) {
            node.style = style.clone();
        }
        if let Some(shadow) = node.shadow_root.as_deref_mut() {
            for child in &mut shadow.children {
                walk(child, styles);
            }
        }
        for child in &mut node.children {
            walk(child, styles);
        }
    }
    walk(node, &styles);
}

#[cfg(test)]
#[path = "../tests/test_fill_stroke_animation_application.rs"]
mod fill_stroke_animation_application_tests;

/// CSS properties that are inherited and must be propagated to text-node descendants.
fn is_inherited_css_prop(prop: &str) -> bool {
    properties::is_inherited(properties::resolve(prop))
}

pub(crate) fn sync_inherited_descendants_after_parent_style_swap(
    children: &mut [WebCore],
    old_parent: &ComputedStyle,
    new_parent: &ComputedStyle,
) {
    let writing_context_changed = old_parent.text.writing_mode != new_parent.text.writing_mode
        || old_parent.child_box_writing_mode() != new_parent.child_box_writing_mode();
    for child in children {
        let old_child = (*child.style).clone();
        sync_inherited_style(std::sync::Arc::make_mut(&mut child.style), &old_child, old_parent, new_parent,
            writing_context_changed, child.tag != "#text" && child.tag != "#comment");
        let new_child = child.style.clone();
        if writing_context_changed && (new_child.text.writing_mode != old_child.text.writing_mode
            || new_child.box_parent_writing_mode != old_child.box_parent_writing_mode
            || new_child.box_.display != old_child.box_.display)
        {
            child.layout.layout_dirty = true;
            child.layout.intrinsic_dirty = true;
        }
        sync_inherited_children_after_style_swap(child, &old_child, &new_child);
    }
}

/// [`sync_inherited_descendants_after_parent_style_swap`] for the children
/// of `node`, whose style swapped from `old` to `new`.
///
/// HTML §15.3.8: a details' slotted children inherit from its
/// `::details-content` style, so they follow that style's swap. A hover swap
/// keeps the pseudo styles it had; the slot style is then carried along like
/// a child of the details.
///
/// A shadow host's light children inherit from their slots (css-scoping-1
/// §3.1), and a swap never visits the shadow tree those slots are in, so the
/// host is left cascade-dirty instead: the cascade restyles its shadow tree
/// and then each light child under its slot (`FlatTreeParents`). Its light
/// children never take the host's swapped values directly.
pub(crate) fn sync_inherited_children_after_style_swap(node: &mut WebCore, old: &ComputedStyle, new: &ComputedStyle) {
    if node.shadow_root.is_some() {
        node.cascade_dirty = true;
        return;
    }
    let slot = (node.tag == "details").then(|| old.details_content_style.clone()
        .zip(super::details_slot::FlatTreeParents::of_details(new, &node.children))).flatten();
    let Some((old_slot, new_slot)) = slot else {
        sync_inherited_descendants_after_parent_style_swap(&mut node.children, old, new);
        return;
    };
    let writing_context_changed = old.text.writing_mode != new.text.writing_mode
        || old.child_box_writing_mode() != new.child_box_writing_mode();
    let super::details_slot::FlatTreeParents::Details { style: new_slot_base, .. } = &new_slot else { return };
    let carried = std::sync::Arc::ptr_eq(&old_slot, new_slot_base).then(|| {
        let mut carried = (*old_slot).clone();
        sync_inherited_style(&mut carried, &old_slot, old, new, writing_context_changed, true);
        carried
    });
    let new_slot_style = carried.as_ref().unwrap_or(new_slot_base);
    for (index, child) in node.children.iter_mut().enumerate() {
        let (old, new) = if new_slot.slot_style(index, child).is_some() { (&*old_slot, new_slot_style) } else { (old, new) };
        sync_inherited_descendants_after_parent_style_swap(std::slice::from_mut(child), old, new);
    }
}

/// Carry a parent's inherited-property swap into one child style.
fn sync_inherited_style(style: &mut ComputedStyle, old_child: &ComputedStyle, old_parent: &ComputedStyle,
    new_parent: &ComputedStyle, writing_context_changed: bool, element: bool) {
    for prop in ["color", "font-size", "math-depth", "math-style", "font-weight", "font-style", "font-family", "line-height",
        "letter-spacing", "word-spacing", "text-indent", "text-transform", "visibility", "cursor"] {
        sync_inherited_property(style, old_child, old_parent, new_parent, prop);
    }
    if writing_context_changed {
        sync_inherited_property(style, old_child, old_parent, new_parent, "writing-mode");
        if element {
            super::cascade::finalize_box_display(style, Some(new_parent));
        }
    }
    if style.text.color != old_child.text.color {
        super::finalize_current_color(style);
    }
}

fn sync_inherited_property(
    style: &mut ComputedStyle,
    old_child: &ComputedStyle,
    old_parent: &ComputedStyle,
    new_parent: &ComputedStyle,
    prop: &str,
) {
    if inherited_property_same(old_parent, new_parent, prop)
        || old_child.local_inherited_properties
            & property_defs::inherited_property_mask(properties::resolve(prop))
            != 0
    {
        return;
    }
    copy_property_from_parent(style, new_parent, prop);
}

fn inherited_property_same(a: &ComputedStyle, b: &ComputedStyle, prop: &str) -> bool {
    match prop {
        "color" => a.text.color == b.text.color,
        "font-size" => a.font.font_size == b.font.font_size,
        "math-depth" => a.font.math_depth == b.font.math_depth,
        "math-style" => a.font.math_style == b.font.math_style,
        "font-weight" => a.font.font_weight == b.font.font_weight,
        "font-style" => a.font.font_style == b.font.font_style,
        "font-family" => a.font.font_family == b.font.font_family,
        // A relative length inherits as px of the owner's font size.
        "line-height" => a.font.line_height == b.font.line_height
            && (a.font.font_size == b.font.font_size || a.font.line_height.inherited_line_height(1.0).is_none()),
        "letter-spacing" => a.font.letter_spacing == b.font.letter_spacing,
        "word-spacing" => a.font.word_spacing == b.font.word_spacing,
        "text-indent" => a.text.text_indent == b.text.text_indent
            && a.text.text_indent_flags == b.text.text_indent_flags,
        "text-transform" => a.text.text_transform == b.text.text_transform
            && a.text.text_transform_extra == b.text.text_transform_extra,
        "visibility" => a.text.visibility == b.text.visibility
            && a.text.visibility_collapse == b.text.visibility_collapse,
        "cursor" => a.text.cursor == b.text.cursor,
        "writing-mode" => a.text.writing_mode == b.text.writing_mode,
        _ => false,
    }
}

/// Apply a single CSS property/value pair to a ComputedStyle.
/// Copy a single CSS property from parent's computed style into `style`.
/// Used when a rule declares `property: inherit` and must override a lower-specificity
/// concrete value that already changed the inherited default.
pub(crate) fn copy_property_from_parent(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    prop: &str,
) {
    copy_property_from_style(style, parent, prop);
    super::tree_scope::keep_inherited_scope(style, properties::resolve(prop));
    // css-writing-modes-4 §8: the root's style holds the body's writing mode
    // as used values; `inherit` takes its computed ones.
    if let Some((mode, direction)) = parent.rare().root_own_writing {
        match prop {
            "writing-mode" => crate::set_if_changed!(style.text.writing_mode, mode),
            "direction" => crate::set_if_changed!(style.text.direction, direction),
            _ => {}
        }
    }
    super::apply::note_local_inherited_property(style, properties::resolve(prop), false);
}

/// Copy a single CSS property from another computed style into `style`.
/// Used by `inherit` and cascade rollback keywords such as `revert`.
fn copy_non_logical_property_from_style(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    prop: &str,
) {
    match prop {
        "font-size" => {
            crate::set_if_changed!(style.font.font_size, parent.font.font_size.clone());
            crate::set_if_changed!(style.font.font_size_keyword, parent.font.font_size_keyword);
            style.font.font_size_math = false;
        }
        "math-depth" => {
            style.font.math_depth = parent.font.math_depth;
            style.font.math_depth_specified = None;
        }
        "math-style" => crate::set_if_changed!(style.font.math_style, parent.font.math_style),
        "font-weight" => crate::set_if_changed!(style.font.font_weight, parent.font.font_weight),
        "font-family" => {
            crate::set_if_changed!(style.font.font_family, parent.font.font_family.clone());
            if style.font.content_locale != parent.font.content_locale { style.font.sync_family_locale(); }
        }
        "font-style" => crate::set_if_changed!(style.font.font_style, parent.font.font_style),
        "color" => crate::set_if_changed!(style.text.color, parent.text.color),
        "line-height" => {
            let inherited = match parent.font.font_size {
                CssLength::Px(font_px) => parent.font.line_height.inherited_line_height(font_px),
                _ => None,
            };
            crate::set_if_changed!(style.font.line_height,
                inherited.unwrap_or_else(|| parent.font.line_height.clone()));
        }
        "text-align" => {
            crate::set_if_changed!(style.text.text_align, parent.text.text_align);
            crate::set_if_changed!(style.text.text_align_legacy, parent.text.text_align_legacy);
        }
        "text-align-last" => (super::property_defs::get(super::properties::PropertyId::TextAlignLast).copy)(style, parent),
        "text-decoration-skip-spaces" => (super::property_defs::get(super::properties::PropertyId::TextDecorationSkipSpaces).copy)(style, parent),
        "text-decoration" => (super::property_defs::get(super::properties::PropertyId::TextDecoration).copy)(style, parent),
        "letter-spacing" => crate::set_if_changed!(style.font.letter_spacing, parent.font.letter_spacing.clone()),
        "word-spacing" => crate::set_if_changed!(style.font.word_spacing, parent.font.word_spacing.clone()),
        "white-space" => crate::set_if_changed!(style.text.white_space, parent.text.white_space),
        "text-transform" => {
            crate::set_if_changed!(style.text.text_transform, parent.text.text_transform);
            crate::set_if_changed!(style.text.text_transform_extra, parent.text.text_transform_extra)
        }
        "direction" => crate::set_if_changed!(style.text.direction, parent.text.direction),
        "visibility" => {
            // A `position-visibility`-hidden parent passes on its cascaded value.
            crate::set_if_changed!(style.text.visibility,
                parent.text.visibility || parent.rare().position_visibility_hidden);
            crate::set_if_changed!(style.text.visibility_collapse, parent.text.visibility_collapse);
        }
        "cursor" => crate::set_if_changed!(style.text.cursor, parent.text.cursor),
        "display" => {
            crate::set_if_changed!(style.box_.display, parent.box_.display);
            crate::set_if_changed!(style.box_.list_item, parent.box_.list_item);
            crate::set_if_changed!(style.box_.block_ruby, parent.box_.block_ruby);
            crate::set_if_changed!(style.box_.grid_lanes, parent.box_.grid_lanes);
            crate::set_if_changed!(style.box_.ruby_part, parent.box_.ruby_part);
            crate::css::property_defs::set_layout_name(style, parent.rare.as_deref().map_or(0, |rare| rare.layout_name));
            style.box_.normal_flow_display = None;
        }
        "width" => crate::set_if_changed!(style.box_.width, parent.box_.width.clone()),
        "height" => crate::set_if_changed!(style.box_.height, parent.box_.height.clone()),
        "margin-top" => crate::set_if_changed!(style.spacing.margin_top, parent.spacing.margin_top.clone()),
        "margin-right" => crate::set_if_changed!(style.spacing.margin_right, parent.spacing.margin_right.clone()),
        "margin-bottom" => crate::set_if_changed!(style.spacing.margin_bottom, parent.spacing.margin_bottom.clone()),
        "margin-left" => crate::set_if_changed!(style.spacing.margin_left, parent.spacing.margin_left.clone()),
        "padding-top" => crate::set_if_changed!(style.spacing.padding_top, parent.spacing.padding_top.clone()),
        "padding-right" => crate::set_if_changed!(style.spacing.padding_right, parent.spacing.padding_right.clone()),
        "padding-bottom" => crate::set_if_changed!(style.spacing.padding_bottom, parent.spacing.padding_bottom.clone()),
        "padding-left" => crate::set_if_changed!(style.spacing.padding_left, parent.spacing.padding_left.clone()),
        "border-top-width" => crate::set_if_changed!(style.border.border_top_width, parent.border.border_top_width.clone()),
        "border-right-width" => crate::set_if_changed!(style.border.border_right_width, parent.border.border_right_width.clone()),
        "border-bottom-width" => crate::set_if_changed!(style.border.border_bottom_width, parent.border.border_bottom_width.clone()),
        "border-left-width" => crate::set_if_changed!(style.border.border_left_width, parent.border.border_left_width.clone()),
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            let id = properties::resolve(prop);
            (property_defs::get(id).copy)(style, parent);
            super::apply::record_physical_box_declaration(style, id);
        }
        "border" => {
            crate::set_if_changed!(style.border.border_top_width, parent.border.border_top_width.clone());
            crate::set_if_changed!(style.border.border_right_width, parent.border.border_right_width.clone());
            crate::set_if_changed!(style.border.border_bottom_width, parent.border.border_bottom_width.clone());
            crate::set_if_changed!(style.border.border_left_width, parent.border.border_left_width.clone());
            crate::set_if_changed!(style.border.border_top_color, parent.border.border_top_color);
            crate::set_if_changed!(style.border.border_right_color, parent.border.border_right_color);
            crate::set_if_changed!(style.border.border_bottom_color, parent.border.border_bottom_color);
            crate::set_if_changed!(style.border.border_left_color, parent.border.border_left_color);
            crate::set_if_changed!(style.border.border_top_style, parent.border.border_top_style);
            crate::set_if_changed!(style.border.border_right_style, parent.border.border_right_style);
            crate::set_if_changed!(style.border.border_bottom_style, parent.border.border_bottom_style);
            crate::set_if_changed!(style.border.border_left_style, parent.border.border_left_style);
        }
        "margin" => {
            crate::set_if_changed!(style.spacing.margin_top, parent.spacing.margin_top.clone());
            crate::set_if_changed!(style.spacing.margin_right, parent.spacing.margin_right.clone());
            crate::set_if_changed!(style.spacing.margin_bottom, parent.spacing.margin_bottom.clone());
            crate::set_if_changed!(style.spacing.margin_left, parent.spacing.margin_left.clone());
        }
        "padding" => {
            crate::set_if_changed!(style.spacing.padding_top, parent.spacing.padding_top.clone());
            crate::set_if_changed!(style.spacing.padding_right, parent.spacing.padding_right.clone());
            crate::set_if_changed!(style.spacing.padding_bottom, parent.spacing.padding_bottom.clone());
            crate::set_if_changed!(style.spacing.padding_left, parent.spacing.padding_left.clone());
        }
        "background-color" => crate::set_if_changed!(style.background.background_color, parent.background.background_color),
        "background" => crate::set_if_changed!(style.background.background_color, parent.background.background_color),
        "opacity" => (property_defs::get(super::properties::PropertyId::Opacity).copy)(style, parent),
        "overflow" => {
            crate::set_if_changed!(style.box_.overflow_x, parent.box_.overflow_x);
            crate::set_if_changed!(style.box_.overflow_y, parent.box_.overflow_y);
        }
        "flex" => {
            crate::set_if_changed!(style.layout.flex_grow, parent.layout.flex_grow);
            crate::set_if_changed!(style.layout.flex_shrink, parent.layout.flex_shrink);
            crate::set_if_changed!(style.layout.flex_basis, parent.layout.flex_basis.clone());
        }
        "flex-flow" => {
            crate::set_if_changed!(style.layout.flex_direction, parent.layout.flex_direction);
            crate::set_if_changed!(style.layout.flex_wrap, parent.layout.flex_wrap);
        }
        "overflow-x" => crate::set_if_changed!(style.box_.overflow_x, parent.box_.overflow_x),
        "overflow-y" => crate::set_if_changed!(style.box_.overflow_y, parent.box_.overflow_y),
        "position" => crate::set_if_changed!(style.box_.position, parent.box_.position),
        "float" => crate::set_if_changed!(style.box_.float, parent.box_.float),
        "box-sizing" => crate::set_if_changed!(style.box_.box_sizing, parent.box_.box_sizing),
        "text-indent" => {
            crate::set_if_changed!(style.text.text_indent, parent.text.text_indent.clone());
            crate::set_if_changed!(style.text.text_indent_flags, parent.text.text_indent_flags);
        }
        "list-style-type" => {
            crate::set_if_changed!(style.text.list_style_type, parent.text.list_style_type);
            crate::set_if_changed!(style.text.custom_list_style_type, parent.text.custom_list_style_type.clone());
            crate::set_if_changed!(style.text.counter_style_scope, parent.text.counter_style_scope);
        }
        "vertical-align" => crate::set_if_changed!(style.box_.vertical_align, parent.box_.vertical_align.clone()),
        "text-overflow" => {
            crate::set_if_changed!(style.box_.text_overflow, parent.box_.text_overflow.clone());
        }
        "word-break" => crate::set_if_changed!(style.text.word_break, parent.text.word_break),
        "overflow-wrap" => crate::set_if_changed!(style.text.overflow_wrap, parent.text.overflow_wrap),
        "font-stretch" => crate::set_if_changed!(style.font.font_stretch, parent.font.font_stretch),
        "font-variant-alternates" => {
            style.font.font_variant_alternates = parent.font.font_variant_alternates.clone()
        }
        "font-variant-caps" => {
            crate::set_if_changed!(style.font.small_caps, parent.font.small_caps);
            crate::set_if_changed!(style.font.font_variant_caps, parent.font.font_variant_caps.clone());
        }
        "font-variant-east-asian" => {
            style.font.font_variant_east_asian = parent.font.font_variant_east_asian.clone()
        }
        "font-variant-emoji" => crate::set_if_changed!(style.font.font_variant_emoji, parent.font.font_variant_emoji.clone()),
        "font-variant-ligatures" => {
            style.font.font_variant_ligatures = parent.font.font_variant_ligatures.clone()
        }
        "font-kerning" => crate::set_if_changed!(style.font.font_kerning, parent.font.font_kerning),
        "font-variant-numeric" => crate::set_if_changed!(style.font.font_variant_numeric, parent.font.font_variant_numeric.clone()),
        "font-variant-position" => {
            style.font.font_variant_position = parent.font.font_variant_position.clone()
        }
        "font-synthesis-weight" => crate::set_if_changed!(style.font.font_synthesis_weight, parent.font.font_synthesis_weight),
        "font-synthesis-style" => crate::set_if_changed!(style.font.font_synthesis_style, parent.font.font_synthesis_style),
        "font-synthesis-small-caps" => {
            style.font.font_synthesis_small_caps = parent.font.font_synthesis_small_caps
        }
        "font-synthesis-position" => crate::set_if_changed!(style.font.font_synthesis_position, parent.font.font_synthesis_position),
        "text-shadow" => {
            style.text_shadow = parent.text_shadow.clone();
            if style.rare.is_some() || parent.rare().text_shadow_values.is_some() {
                style.rare_mut().text_shadow_values = parent.rare().text_shadow_values.clone();
            }
        }
        "color-scheme" => crate::set_if_changed!(style.text.color_scheme, parent.text.color_scheme.clone()),
        "forced-color-adjust" => crate::set_if_changed!(style.text.forced_color_adjust, parent.text.forced_color_adjust.clone()),
        "text-orientation" => crate::set_if_changed!(style.text.text_orientation, parent.text.text_orientation),
        _ => {
            let def = property_defs::get(properties::resolve(prop));
            for &longhand in def.longhands {
                copy_property_from_style(style, parent, property_defs::get(longhand).name);
            }
            if def.longhands.is_empty() {
                (def.copy)(style, parent);
            }
        }
    }
    super::apply::record_physical_box_declaration(style, properties::resolve(prop));
}
