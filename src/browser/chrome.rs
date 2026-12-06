//! Browser-owned chrome assets and the command menu, separate from page DOMs.

use crate::{Document, Renderer};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

const BRAND: &str = include_str!("assets/webcore.svg");
pub(super) fn brand(motion: bool) -> String {
    BRAND.replace("<!--motion-->", if motion {
        "<animate attributeName='opacity' values='.2;.7;.2' dur='5s' repeatCount='indefinite'/>"
    } else { "" })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Theme { #[default] System, Light, Dark }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Scheme { #[default] Mint, Ocean, Rose, Gold, Graphite }
impl Scheme {
    pub(super) fn name(self) -> &'static str { match self { Self::Mint=>"mint", Self::Ocean=>"ocean", Self::Rose=>"rose", Self::Gold=>"gold", Self::Graphite=>"graphite" } }
    pub(super) fn from_name(name: &str) -> Option<Self> { Some(match name { "mint"=>Self::Mint,"ocean"=>Self::Ocean,"rose"=>Self::Rose,"gold"=>Self::Gold,"graphite"=>Self::Graphite,_=>return None }) }
    pub(super) fn accent(self) -> crate::types::Color { use crate::types::Color; match self { Self::Mint=>Color::rgb(21,155,145), Self::Ocean=>Color::rgb(60,115,209), Self::Rose=>Color::rgb(190,78,109), Self::Gold=>Color::rgb(157,117,37), Self::Graphite=>Color::rgb(109,122,135) } }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Appearance { pub theme: Theme, pub scheme: Scheme, pub page_glow: bool, pub compact: bool, pub motion: bool }
pub(super) struct ChromeMetrics {
    pub tabs: f32,
    pub navigation: f32,
    field: f32,
    tab_item: f32,
}
pub(super) const COMFORTABLE: ChromeMetrics = ChromeMetrics { tabs: 36.0, navigation: 48.0, field: 34.0, tab_item: 30.0 };
const COMPACT: ChromeMetrics = ChromeMetrics { tabs: 30.0, navigation: 40.0, field: 30.0, tab_item: 24.0 };
impl Default for Appearance {
    fn default() -> Self { Self { theme: Theme::System, scheme: Scheme::Mint, page_glow:false, compact: false, motion: true } }
}

fn css_color(color: crate::types::Color) -> String { format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b) }
fn blend(color: crate::types::Color, other: crate::types::Color, fraction: f32) -> crate::types::Color {
    let channel = |a: u8, b: u8| (a as f32 * (1.0-fraction) + b as f32 * fraction).round() as u8;
    crate::types::Color::rgb(channel(color.r,other.r),channel(color.g,other.g),channel(color.b,other.b))
}
fn luminance(color: crate::types::Color) -> f64 {
    let linear = |channel: u8| { let c = channel as f64/255.0; if c <= 0.04045 { c/12.92 } else { ((c+0.055)/1.055).powf(2.4) } };
    0.2126*linear(color.r)+0.7152*linear(color.g)+0.0722*linear(color.b)
}
fn contrast_text(background: crate::types::Color) -> crate::types::Color {
    let light = luminance(background);
    if (light+0.05)/0.05 >= 1.05/(light+0.05) { crate::types::Color::BLACK } else { crate::types::Color::WHITE }
}

impl Appearance {
    pub(super) fn metrics(self) -> &'static ChromeMetrics {
        if self.compact { &COMPACT } else { &COMFORTABLE }
    }
    pub(super) fn is_dark(self, system_dark: bool) -> bool { self.theme == Theme::Dark || (self.theme == Theme::System && system_dark) }
    pub(super) fn scrollbar_colors(self, system_dark: bool) -> (crate::types::Color, crate::types::Color) {
        use crate::types::Color;
        if self.is_dark(system_dark) { (blend(self.scheme.accent(), Color::WHITE, 0.35), Color::rgb(31,43,50)) }
        else { (blend(self.scheme.accent(), Color::rgb(80,96,105), 0.3), Color::rgb(231,238,241)) }
    }
    pub(super) fn css(self, system_dark: bool, page_color: Option<crate::types::Color>) -> String {
        let dark = self.is_dark(system_dark);
        let (surface, strip, field, ink, muted, line, hover) = if dark {
            ("#182126", "#111a20", "#26343c", "#edf5f5", "#a7bdc5", "#3c4e58", "#30434c")
        } else { ("#f5f9f9", "#e8f0f1", "#ffffff", "#24383e", "#617c84", "#ccdce0", "#dbeaec") };
        let accent = css_color(self.scheme.accent());
        let field_ink = ink;
        let base = crate::css::parse_color(surface).unwrap();
        let chrome_color = page_color.filter(|_| self.page_glow)
            .unwrap_or_else(|| blend(base, self.scheme.accent(), if dark {0.12} else {0.10}));
        let glowing = self.page_glow && page_color.is_some();
        let foreground = contrast_text(chrome_color);
        let ink = if glowing { css_color(foreground) } else { ink.to_string() };
        let muted = if glowing { ink.clone() } else { muted.to_string() };
        let surface = css_color(chrome_color);
        let strip = if glowing { surface.clone() } else {
            css_color(blend(crate::css::parse_color(strip).unwrap(), self.scheme.accent(), 0.15))
        };
        let hover = if glowing { css_color(blend(chrome_color, foreground, 0.12)) } else { hover.to_string() };
        let metrics = self.metrics();
        let (tab, nav, field_h, tab_item) = (metrics.tabs, metrics.navigation, metrics.field, metrics.tab_item);
        let duration = if self.motion { ".22s" } else { "0s" };
        let resting_opacity = if self.motion { ".9" } else { "1" };
        format!(r#"
body,#nav-bar{{background:{surface};color:{ink}}}
#tab-bar{{height:{tab}px;background:{strip}}}#nav-bar{{height:{nav}px;border-color:{line}}}
.tab{{height:{tab_item}px;color:{muted};border-radius:7px}}
.tab:hover,.btn:hover,#btn-new-tab:hover{{background:{hover}}}
.tab.active{{background:{field};color:{field_ink};border-color:{line};border-top:2px solid {accent};box-shadow:0 2px 5px #102e3a15}}
.tab-x,.ax,.btn,#btn-new-tab,.window-btn{{color:{muted}}}
.urlbar{{height:{field_h}px;background:{field};border-color:{line};border-radius:8px;box-shadow:0 1px 3px #132a3510}}
.urlbar.focused{{background:{field};border:2px solid {accent};padding:0 11px;box-shadow:none}}
.url-t,.urlbar.focused .url-t{{color:{field_ink}}}.dis,.dis:hover{{color:{muted};opacity:.4;background:transparent}}
#ext-btn{{width:40px;height:36px;border-radius:8px;background:transparent;transition:background {duration},box-shadow {duration}}}
#ext-btn svg{{width:32px;height:32px;opacity:{resting_opacity};transition:opacity {duration};transform:none}}
#ext-btn svg .globe-glint{{opacity:.18;transition:opacity {duration}}}
#ext-btn:hover{{background:{hover};box-shadow:0 0 8px #d9b87322}}
#ext-btn:hover svg{{opacity:1}}
#ext-btn:hover svg .globe-glint{{opacity:.5}}
"#)
    }
}
const MENU_WIDTH: f32 = 264.0;
const MENU_INSET: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuAction {
    Back, Forward, InspectElement(u32),
    NewTab, NewWindow, Reload, Downloads, SavePage, CopyAddress, Inspector, Fullscreen, CloseTab,
    Settings,
}

const ITEMS: &[(MenuAction, &str, &str)] = &[
    (MenuAction::NewTab, "New tab", "⌘T"),
    (MenuAction::NewWindow, "New window", "⌘N"),
    (MenuAction::Reload, "Reload", "⌘R"),
    (MenuAction::Downloads, "Downloads", ""),
    (MenuAction::SavePage, "Save page as…", "⌘S"),
    (MenuAction::CopyAddress, "Copy page address", ""),
    (MenuAction::Inspector, "Developer tools", ""),
    (MenuAction::Fullscreen, "Full screen", ""),
    (MenuAction::Settings, "Settings…", ""),
    (MenuAction::CloseTab, "Close tab", "⌘W"),
];

pub(super) struct BrowserMenu {
    document: Document,
    renderer: Renderer,
    pixels: Option<Pixmap>,
    selected: Option<usize>,
    dirty: bool,
    height: f32,
    items: Vec<(MenuAction, String, String)>,
    context_origin: Option<(f32, f32)>,
}

impl BrowserMenu {
    pub(super) fn context(x: f32, y: f32, target: u32, viewport_height: f32) -> Self {
        let mut menu = Self::with_items("PAGE", vec![
            (MenuAction::Back, "Back".into(), String::new()),
            (MenuAction::Forward, "Forward".into(), String::new()),
            (MenuAction::Reload, "Reload".into(), String::new()),
            (MenuAction::CopyAddress, "Copy page address".into(), String::new()),
            (MenuAction::InspectElement(target), "Inspect".into(), String::new()),
        ]);
        menu.context_origin = Some((x, y.min((viewport_height - menu.height).max(0.0))));
        menu
    }

    pub(super) fn new() -> Self {
        Self::with_items("WEBCORE", ITEMS.iter().map(|(action, label, shortcut)| (*action, label.to_string(), shortcut.to_string())).collect())
    }

    fn with_items(heading: &str, items: Vec<(MenuAction, String, String)>) -> Self {
        let mut rows = String::new();
        for (index, (action, label, shortcut)) in items.iter().enumerate() {
            let shortcut = if cfg!(target_os = "macos") { shortcut.to_string() }
                else { shortcut.replace('⌘', "Ctrl+") };
            if matches!(action, MenuAction::Reload | MenuAction::Inspector | MenuAction::CloseTab) {
                rows.push_str("<div class='separator' role='separator'></div>");
            }
            rows.push_str(&format!("<button type='button' role='menuitem' id='command-{index}'><span>{label}</span><kbd>{shortcut}</kbd></button>"));
        }
        let html = format!(r#"<style>
*{{box-sizing:border-box}}html,body{{margin:0;padding:0;background:transparent;overflow:hidden}}
#menu{{width:{MENU_WIDTH}px;padding:8px;background:#fff;border:1px solid #dce1e6;border-radius:8px;
font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;color:#222b36}}
header{{display:flex;align-items:center;gap:12px;padding:10px 10px 16px;font-size:12px;font-weight:600;color:#4c6972}}
header svg{{width:32px;height:32px;flex-shrink:0}}
button{{display:flex;align-items:center;justify-content:space-between;width:100%;height:34px;padding:0 10px;
margin:0;border:0;border-radius:5px;background:transparent;color:inherit;font:14px -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;text-align:left}}
button:focus{{background:#e6f3f2;color:#096c67;outline:0}}kbd{{font:11px -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;color:#7a8590}}
.separator{{height:1px;background:#e8ebee;margin:6px 8px}}
</style><div id='menu' role='menu'><header>{mark}<span>{heading}</span></header>{rows}</div>"#, mark=brand(false));
        let mut document = crate::parse_html(&html);
        let mut renderer = Renderer::new_streaming_fonts();
        renderer.layout_engine().layout(&mut document, MENU_WIDTH);
        let height = document.get_node(document.get_element_by_id("menu").unwrap())
            .unwrap().layout.border_rect.h;
        let engine = renderer.layout_engine();
        engine.viewport_h = height;
        engine.layout(&mut document, MENU_WIDTH);
        Self { document, renderer, pixels: None, selected: None, dirty: true, height, items, context_origin: None }
    }

    fn origin(&self, width: f32, chrome_height: f32) -> (f32, f32) {
        if let Some((x, y)) = self.context_origin {
            return (x.clamp(0.0, (width - MENU_WIDTH).max(0.0)), y.max(chrome_height));
        }
        ((width - MENU_WIDTH - MENU_INSET).max(0.0), chrome_height + MENU_INSET)
    }

    pub(super) fn hit(&self, x: f32, y: f32, width: f32, chrome_height: f32) -> Option<MenuAction> {
        let (left, top) = self.origin(width, chrome_height);
        self.items.iter().enumerate().find_map(|(index, (action, _, _))| {
            let node = self.document.get_node(self.document.get_element_by_id(&format!("command-{index}"))?)?;
            let rect = node.layout.border_rect;
            (x >= left + rect.x && x < left + rect.x + rect.w
                && y >= top + rect.y && y < top + rect.y + rect.h).then_some(*action)
        })
    }

    pub(super) fn hover(&mut self, action: Option<MenuAction>) -> bool {
        self.select(action.and_then(|action| self.items.iter().position(|item| item.0 == action)))
    }

    fn select(&mut self, index: Option<usize>) -> bool {
        if self.selected == index { return false; }
        self.selected = index;
        if let Some(index) = index {
            let id = self.document.get_element_by_id(&format!("command-{index}")).unwrap();
            self.document.focus(id);
        } else {
            let focused = self.document.focused_box;
            if focused != 0 { self.document.blur(focused); }
        }
        let engine = self.renderer.layout_engine();
        engine.viewport_h = self.height;
        engine.layout(&mut self.document, MENU_WIDTH);
        self.renderer.invalidate_display_list();
        self.dirty = true;
        true
    }

    pub(super) fn move_selection(&mut self, forward: bool) {
        let index = match self.selected {
            Some(index) if forward => (index + 1) % self.items.len(),
            Some(index) => (index + self.items.len() - 1) % self.items.len(),
            None if forward => 0,
            None => self.items.len() - 1,
        };
        self.select(Some(index));
    }

    pub(super) fn selected_action(&self) -> Option<MenuAction> {
        self.selected.map(|index| self.items[index].0)
    }

    pub(super) fn control_point(&self, selector: &str, width: f32, chrome_height: f32) -> Option<(f32, f32)> {
        let node = self.document.get_node(self.document.query_selector(selector)?)?;
        let rect = node.layout.border_rect;
        let (x, y) = self.origin(width, chrome_height);
        Some((x + rect.x + rect.w / 2.0, y + rect.y + rect.h / 2.0))
    }

    pub(super) fn debug_state(&self, width: f32, chrome_height: f32) -> serde_json::Value {
        serde_json::json!({"selected":self.selected,"items":self.items.iter().enumerate().map(|(index, (_, label, _))|
            serde_json::json!({"selector":format!("#command-{index}"),"label":label,
                "point":self.control_point(&format!("#command-{index}"),width,chrome_height)})).collect::<Vec<_>>()})
    }

    pub(super) fn paint(&mut self, target: &mut Pixmap, scale: f32, width: f32, chrome_height: f32) {
        let (x, y) = self.origin(width, chrome_height);
        let dimensions = ((MENU_WIDTH * scale).ceil() as u32, (self.height * scale).ceil() as u32);
        if self.pixels.as_ref().is_none_or(|pixels| (pixels.width(), pixels.height()) != dimensions) {
            self.pixels = Pixmap::new(dimensions.0, dimensions.1);
            self.dirty = true;
        }
        if let Some(pixels) = self.pixels.as_mut() {
            if self.dirty {
                pixels.fill(tiny_skia::Color::TRANSPARENT);
                self.renderer.render(&mut self.document, pixels, scale);
                self.dirty = false;
            }
            target.draw_pixmap((x * scale).round() as i32, (y * scale).round() as i32,
                pixels.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brand_fixture(svg: &str, scale: f32, tiled: bool) -> (Renderer, Document) {
        let html = format!("<style>body{{margin:0;background:#202124}}svg{{width:32px;height:32px}}</style>{svg}");
        let mut document = crate::html::parse_html_with_hooks(&html, "about:chrome-brand", |_, _| {});
        document.device_pixel_ratio = scale;
        let mut renderer = Renderer::new();
        renderer.use_tiles = tiled;
        renderer.set_scale(scale);
        {
            let engine = renderer.layout_engine();
            engine.viewport_h = 48.0;
            engine.layout(&mut document, 128.0);
        }
        renderer.acknowledge_system_font_reflow();
        renderer.invalidate_display_list();
        (renderer, document)
    }

    /// How many pixels differ, their bounds and the largest channel delta.
    fn pixel_diff_summary(actual: &[u8], expected: &[u8], width: usize) -> String {
        let (mut count, mut max, mut bounds) = (0usize, 0u8, None::<(usize, usize, usize, usize)>);
        for (index, (a, e)) in actual.chunks_exact(4).zip(expected.chunks_exact(4)).enumerate() {
            let delta = a.iter().zip(e).map(|(a, e)| a.abs_diff(*e)).max().unwrap_or(0);
            if delta == 0 { continue; }
            count += 1;
            max = max.max(delta);
            let (x, y) = (index % width, index / width);
            bounds = Some(bounds.map_or((x, y, x, y), |(l, t, r, b)| (l.min(x), t.min(y), r.max(x), b.max(y))));
        }
        format!("{count} pixels, max delta {max}, bounds {bounds:?}")
    }

    fn brand_pixels(renderer: &mut Renderer, document: &mut Document, scale: f32) -> Vec<u8> {
        let mut pixels = Pixmap::new((128.0 * scale) as u32, (48.0 * scale) as u32).unwrap();
        pixels.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
        renderer.render(document, &mut pixels, scale);
        pixels.data().to_vec()
    }

    #[test]
    fn actual_static_brand_settles_to_wait_over_stale_flow() {
        use winit::event_loop::ControlFlow;
        for scale in [1.0, 2.0] {
            let (mut renderer, mut document) = brand_fixture(&brand(false), scale, false);
            let expected = brand_pixels(&mut renderer, &mut document, scale);
            assert!(!document.needs_animation_frame);
            assert!(!document.editor.has_focus);
            for mut flow in [ControlFlow::Poll, ControlFlow::WaitUntil(
                std::time::Instant::now() + std::time::Duration::from_secs(60))]
            {
                assert!(!renderer.collect_document_idle_flow(
                    &mut flow, Some(&mut document), 128.0, 48.0));
                assert_eq!(flow, ControlFlow::Wait);
                assert_eq!(brand_pixels(&mut renderer, &mut document, scale), expected);
            }
        }
    }

    #[test]
    fn actual_animated_brand_deterministic_samples_match_static_canonical_pixels() {
        use winit::event_loop::ControlFlow;

        fn reset_svg_epoch(node: &mut crate::WebCore, epoch: std::time::Instant) {
            if node.svg_document.is_some() {
                node.svg_animation_start_time = Some(epoch);
                node.svg_animation_overrides.clear();
            }
            for child in &mut node.children { reset_svg_epoch(child, epoch); }
        }

        assert!(Appearance::default().motion, "preserve the current visual default");
        let epoch = std::time::Instant::now();
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let (mut renderer, mut document) = brand_fixture(&brand(true), scale, tiled);
                assert!(document.needs_animation_frame, "initial layout activates the real logo");
                assert!(!document.editor.has_focus);
                let mut flow = ControlFlow::Poll;
                renderer.collect_document_idle_flow(&mut flow, Some(&mut document), 128.0, 48.0);
                assert!(matches!(flow, ControlFlow::WaitUntil(_)),
                    "the real logo, without input, requires timed animation work");
                reset_svg_epoch(&mut document.root, epoch);
                let mut samples = Vec::new();
                for (millis, opacity) in [(0, ".2"), (1250, ".45"), (2500, ".7"),
                    (5000, ".2"), (6250, ".45")]
                {
                    let (running, damage) = crate::svg::animation::tick_svg_animations_with_damage(
                        &mut document.root, epoch + std::time::Duration::from_millis(millis));
                    assert!(running, "indefinite animation remains active at {millis}ms");
                    assert!(!damage.is_empty(), "visible logo changes at {millis}ms");
                    assert!(renderer.invalidate_paint_rects(damage));
                    renderer.invalidate_paint_only_display_list();
                    let actual = brand_pixels(&mut renderer, &mut document, scale);
                    assert!(!document.style_dirty && !document.has_dirty_layout(),
                        "opacity sampling must remain paint-only");

                    // Independent oracle: the actual asset with no animation and
                    // its highlight's base opacity set to the expected sample.
                    let static_svg = brand(false);
                    let highlight = "stroke=\"#e3f5ff\" stroke-width=\"1\" opacity=\".7\"";
                    assert_eq!(static_svg.matches(highlight).count(), 1);
                    let canonical_svg = static_svg.replace(highlight, &format!(
                        "stroke=\"#e3f5ff\" stroke-width=\"1\" opacity=\"{opacity}\""));
                    let (mut canonical_renderer, mut canonical_document) =
                        brand_fixture(&canonical_svg, scale, tiled);
                    let expected = brand_pixels(&mut canonical_renderer, &mut canonical_document, scale);
                    assert!(actual == expected,
                        "canonical pixels differ: DPR={scale} tiled={tiled} time={millis}ms: {}",
                        pixel_diff_summary(&actual, &expected, (128.0 * scale) as usize));
                    samples.push(actual);
                }
                assert!(samples[0] != samples[1] && samples[1] != samples[2],
                    "the logo must produce real pixel changes, not just scheduler work");
                assert!(samples[0] == samples[3] && samples[1] == samples[4],
                    "the five-second repeat must reproduce canonical pixels");
            }
        }
    }

    #[test]
    fn animated_brand_samples_patch_the_recorded_raster_exactly() {
        use winit::event_loop::ControlFlow;
        let epoch = std::time::Instant::now();
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let (mut renderer, mut document) = brand_fixture(&brand(true), scale, tiled);
                let mut flow = ControlFlow::Poll;
                renderer.collect_document_idle_flow(&mut flow, Some(&mut document), 128.0, 48.0);
                fn reset(node: &mut crate::WebCore, epoch: std::time::Instant) {
                    if node.svg_document.is_some() {
                        node.svg_animation_start_time = Some(epoch);
                        node.svg_animation_overrides.clear();
                    }
                    for child in &mut node.children { reset(child, epoch); }
                }
                reset(&mut document.root, epoch);
                crate::svg::animation::tick_svg_animations_with_damage(&mut document.root, epoch);
                renderer.invalidate_paint_only_display_list();
                brand_pixels(&mut renderer, &mut document, scale);
                for (millis, opacity) in [(1250, ".45"), (2500, ".7"), (5000, ".2")] {
                    let (_, damage) = crate::svg::animation::tick_svg_animations_with_damage(
                        &mut document.root, epoch + std::time::Duration::from_millis(millis));
                    assert_eq!(renderer.patch_animated_svg_pixels(&document, &damage, 128.0, 48.0),
                        Some(true), "sample patched in place: DPR={scale} tiled={tiled} time={millis}ms");
                    let actual = brand_pixels(&mut renderer, &mut document, scale);
                    let canonical_svg = brand(false).replace(
                        "stroke=\"#e3f5ff\" stroke-width=\"1\" opacity=\".7\"",
                        &format!("stroke=\"#e3f5ff\" stroke-width=\"1\" opacity=\"{opacity}\""));
                    let (mut canonical_renderer, mut canonical_document) =
                        brand_fixture(&canonical_svg, scale, tiled);
                    let expected = brand_pixels(&mut canonical_renderer, &mut canonical_document, scale);
                    assert!(actual == expected,
                        "patched pixels differ: DPR={scale} tiled={tiled} time={millis}ms: {}",
                        pixel_diff_summary(&actual, &expected, (128.0 * scale) as usize));
                }
            }
        }
    }

    #[test]
    fn context_menu_has_explicit_inspect_action_and_stays_in_viewport() {
        let mut menu = BrowserMenu::context(790.0, 590.0, 42, 600.0);
        let (x, y) = menu.origin(800.0, 80.0);
        assert!(x >= 0.0 && x + MENU_WIDTH <= 800.0);
        assert!(y >= 80.0 && y + menu.height <= 600.0);
        let point = menu.control_point("#command-4", 800.0, 80.0).unwrap();
        assert_eq!(menu.hit(point.0, point.1, 800.0, 80.0), Some(MenuAction::InspectElement(42)));
        menu.move_selection(false);
        assert_eq!(menu.selected_action(), Some(MenuAction::InspectElement(42)));
    }

    #[test]
    fn command_menu_selection_and_geometry_are_owned_by_chrome() {
        let mut menu = BrowserMenu::new();
        assert!(menu.height > 250.0 && menu.height < 550.0);
        menu.move_selection(true);
        assert_eq!(menu.selected_action(), Some(MenuAction::NewTab));
        menu.move_selection(false);
        assert_eq!(menu.selected_action(), Some(MenuAction::CloseTab));
        for (_, action) in (0..ITEMS.len()).zip(ITEMS) {
            assert!(menu.hover(Some(action.0)));
            assert_eq!(menu.selected_action(), Some(action.0));
        }
    }

    #[test]
    fn popup_viewport_tracks_its_content_after_selection() {
        for mut menu in [BrowserMenu::new()] {
            assert!(menu.document.cached_scroll_height() <= menu.height + 1.0);
            menu.move_selection(true);
            assert!(menu.document.cached_scroll_height() <= menu.height + 1.0);
        }
    }

    #[test]
    fn appearance_choices_and_motion_assets_match_their_state() {
        let appearance = Appearance { theme: Theme::Dark, compact: true, motion: false, ..Appearance::default() };
        assert!(appearance.css(false, None).contains("color:#edf5f5"));
        assert!(appearance.css(false, None).contains("height:40px"));
        assert!(appearance.css(false, None).contains("transform:none"));
        assert!(!brand(false).contains("<animate"));
        assert!(brand(true).contains("<animate"));
    }

    #[test]
    fn page_glow_foreground_keeps_minimum_text_contrast() {
        for r in (0..=255).step_by(17) { for g in (0..=255).step_by(17) { for b in (0..=255).step_by(17) {
            let background = crate::types::Color::rgb(r,g,b);
            let text = contrast_text(background);
            let (a,b) = (luminance(background),luminance(text));
            assert!((a.max(b)+0.05)/(a.min(b)+0.05) >= 4.5);
        }}}
        let appearance = Appearance { page_glow:true, ..Appearance::default() };
        let css = appearance.css(false, Some(crate::types::Color::BLACK));
        assert!(css.contains("background:#000000;color:#ffffff"));
        assert!(css.contains(".url-t,.urlbar.focused .url-t{color:#24383e}"));
        assert!(css.contains("border:2px solid"));
        assert!(css.contains("padding:0 11px;box-shadow:none"));
    }
}
