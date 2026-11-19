use super::*;
use crate::types::{Display, Rect, SvgBackgroundSource};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ANIMATED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="8" height="8" fill="red"><animate attributeName="x" values="0;8" dur="2s" fill="freeze"/></rect></svg>"#;
const STATIC: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="8" height="8" fill="blue"/></svg>"#;

// Frozen pre-payload-guard walker. Keep its traversal, cleanup, timeline and
// branch order independent of the candidate; only work probes are added.
fn legacy_tick(node: &mut WebCore, now: Instant, band: Option<Rect>,
    running: &mut bool, visible_running: &mut bool, damage: &mut Vec<Rect>)
{
    record_svg_visibility_work(0);
    record_svg_visibility_work(1);
    let visible = node.style.text.visibility && {
        record_svg_visibility_work(2);
        node.used_display() != Display::None
    } && band.is_none_or(|band| {
        record_svg_visibility_work(3);
        let rect = node.layout.border_rect;
        rect.w > 0.0 && rect.h > 0.0
            && rect.x < band.x + band.w && rect.x + rect.w > band.x
            && rect.y < band.y + band.h && rect.y + rect.h > band.y
    });
    let replaced = node.has_css_replacement_image();
    if replaced {
        if node.current_content_image().is_some() {
            let image = node.content_image.as_mut().unwrap();
            let (active, changed) = image.sample_svg_animation(now);
            *running |= active;
            *visible_running |= visible && active;
            if visible && changed { damage.push(node.layout.border_rect); }
        }
    } else if let Some(doc) = node.svg_document.as_deref() {
        if document_has_svg_animations(doc) {
            let start = *node.svg_animation_start_time.get_or_insert(now);
            let elapsed = now.duration_since(start).as_secs_f32();
            let mut active = false;
            let sampled = sample_svg_animation_overrides_with_controls(
                doc, elapsed, &node.svg_animation_controls, &mut active);
            *running |= active;
            *visible_running |= visible && active;
            if node.svg_animation_overrides != sampled {
                if visible { damage.push(node.layout.border_rect); }
                node.svg_animation_overrides = sampled;
            }
        } else {
            if visible && !node.svg_animation_overrides.is_empty() {
                damage.push(node.layout.border_rect);
            }
            node.svg_animation_overrides.clear();
            node.svg_animation_start_time = None;
        }
    }
    let mut changed = false;
    for animation in &mut node.svg_background_sources {
        if !animation.animation_eligible || !animation.matches_source(&node.style) { continue; }
        let start = *animation.start_time.get_or_insert(now);
        let mut active = false;
        let sampled = sample_svg_animation_overrides(&animation.document,
            now.saturating_duration_since(start).as_secs_f32(), &mut active);
        *running |= active;
        *visible_running |= visible && active;
        if visible && animation.overrides != sampled {
            animation.overrides = sampled;
            changed = true;
        }
    }
    if changed { damage.push(node.layout.border_rect); }
    if replaced { return; }
    for child in &mut node.children {
        legacy_tick(child, now, band, running, visible_running, damage);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            legacy_tick(child, now, band, running, visible_running, damage);
        }
    }
}

fn plain(id: u32) -> WebCore {
    let mut node = WebCore::new("div");
    node.node_id = id;
    let style = Arc::make_mut(&mut node.style);
    style.box_.display = Display::Block;
    style.text.visibility = true;
    node.layout.border_rect = Rect::new(0.0, 0.0, 16.0, 16.0);
    node
}

fn svg(source: &str) -> SvgDocument {
    crate::svg::parse_svg_document(source).unwrap()
}

fn payload(kind: &str, id: u32) -> WebCore {
    let mut node = plain(id);
    match kind {
        "native" => node.svg_document = Some(Box::new(svg(ANIMATED))),
        "static" => node.svg_document = Some(Box::new(svg(STATIC))),
        "background" => {
            Arc::make_mut(&mut node.style).background.background_image_url = "fixture.svg".into();
            node.svg_background_sources.push(SvgBackgroundSource {
                layer_index: None, document: Arc::new(svg(ANIMATED)), source_key: "fixture.svg".into(),
                resolution: 1.0, animation_eligible: true, start_time: None, overrides: Vec::new(),
            });
        }
        "content" | "raster-content" | "pending-content" => {
            crate::css::apply_property(Arc::make_mut(&mut node.style), "content", "url(fixture.svg)");
            assert!(crate::types::reconcile_content_image(&mut node, "https://example.test/"));
            if kind != "pending-content" {
                let decoded = if kind == "content" {
                    crate::html::DecodedImage::SvgDocument(Arc::new(svg(ANIMATED)), 16.0, 16.0)
                } else {
                    crate::html::DecodedImage::Raster(Arc::new(vec![13, 17, 23, 255]), 1, 1)
                };
                node.content_image.as_mut().unwrap().set_decoded(decoded);
            }
            assert!(node.current_content_image().is_some());
        }
        "raster" => {
            node.image_data = Some(Arc::new(vec![13, 17, 23, 255]));
            node.image_data_width = 1; node.image_data_height = 1;
            node.image_width = 1; node.image_height = 1;
        }
        _ => panic!("unknown payload {kind}"),
    }
    node
}

fn pixels(doc: &SvgDocument, overrides: &[(Vec<usize>, String, String)], node: &WebCore) -> Vec<u8> {
    let sampled = svg_document_with_animation_overrides(doc, overrides);
    let pixels = crate::svg::rasterize_svg_document_to_rgba(&sampled, 16, 16,
        (16.0, 16.0), node.style.text.color, None, None).expect("fixture rasterizes");
    assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0), "nonblank pixel oracle");
    pixels
}

fn same_state(a: &WebCore, b: &WebCore) {
    assert_eq!(a.node_id, b.node_id);
    assert_eq!(a.style, b.style);
    assert_eq!(a.layout.border_rect, b.layout.border_rect);
    assert_eq!(a.svg_animation_start_time, b.svg_animation_start_time);
    assert_eq!(a.svg_animation_controls, b.svg_animation_controls);
    assert_eq!(a.svg_animation_overrides, b.svg_animation_overrides);
    assert_eq!(a.image_data, b.image_data);
    assert_eq!(a.svg_document.is_some(), b.svg_document.is_some());
    if let (Some(ad), Some(bd)) = (&a.svg_document, &b.svg_document) {
        assert_eq!(pixels(ad, &a.svg_animation_overrides, a), pixels(bd, &b.svg_animation_overrides, b));
    }
    assert_eq!(a.content_image.is_some(), b.content_image.is_some());
    if let (Some(ai), Some(bi)) = (&a.content_image, &b.content_image) {
        assert_eq!(ai.descriptor, bi.descriptor);
        assert_eq!(ai.source, bi.source);
        assert_eq!(ai.status, bi.status);
        assert_eq!([ai.image_width, ai.image_height, ai.image_data_width, ai.image_data_height],
            [bi.image_width, bi.image_height, bi.image_data_width, bi.image_data_height]);
        assert_eq!(ai.image_data, bi.image_data);
        assert_eq!(ai.svg_animation_start_time, bi.svg_animation_start_time);
        assert_eq!(ai.svg_animation_overrides, bi.svg_animation_overrides);
        assert_eq!(ai.svg_document.is_some(), bi.svg_document.is_some());
        if let (Some(ad), Some(bd)) = (&ai.svg_document, &bi.svg_document) {
            assert_eq!(pixels(ad, &ai.svg_animation_overrides, a), pixels(bd, &bi.svg_animation_overrides, b));
        }
    }
    assert_eq!(a.svg_background_sources.len(), b.svg_background_sources.len());
    for (aa, ba) in a.svg_background_sources.iter().zip(&b.svg_background_sources) {
        assert_eq!(aa.start_time, ba.start_time);
        assert_eq!(aa.source_key, ba.source_key);
        assert_eq!(aa.animation_eligible, ba.animation_eligible);
        assert_eq!(aa.overrides, ba.overrides);
        assert_eq!(pixels(&aa.document, &aa.overrides, a), pixels(&ba.document, &ba.overrides, b));
    }
    assert_eq!(a.children.len(), b.children.len());
    for (a, b) in a.children.iter().zip(&b.children) { same_state(a, b); }
    assert_eq!(a.shadow_root.is_some(), b.shadow_root.is_some());
    if let (Some(a), Some(b)) = (&a.shadow_root, &b.shadow_root) {
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { same_state(a, b); }
    }
}

type Tick = (bool, bool, Vec<Rect>);

fn pair(a: &mut WebCore, b: &mut WebCore, now: Instant, band: Option<Rect>)
    -> (Tick, [usize; 4], [usize; 4])
{
    SVG_VISIBILITY_WORK.with(|work| work.set([0; 4]));
    let actual = tick_svg_animations_in_band(a, now, band);
    let candidate_work = SVG_VISIBILITY_WORK.with(|work| work.replace([0; 4]));
    let (mut running, mut visible, mut damage) = (false, false, Vec::new());
    legacy_tick(b, now, band, &mut running, &mut visible, &mut damage);
    let legacy_work = SVG_VISIBILITY_WORK.with(|work| work.replace([0; 4]));
    assert_eq!(actual, (running, visible, damage));
    assert_eq!(candidate_work[0], legacy_work[0], "same traversal, not an owner registry");
    same_state(a, b);
    (actual, candidate_work, legacy_work)
}

#[test]
fn svg_payload_visibility_exact_work_plain_sparse_and_raster() {
    let now = Instant::now();
    for count in [1, 64, 10_000] {
        let mut a = plain(1);
        for id in 2..=count { a.children.push(plain(id)); }
        let mut b = a.clone();
        let (_, work, old) = pair(&mut a, &mut b, now, Some(Rect::new(0.0, 0.0, 20.0, 20.0)));
        assert_eq!(work, [count as usize, 0, 0, 0]);
        assert_eq!(old, [count as usize; 4]);
    }
    let mut a = plain(1);
    for id in 2..=10_000 { a.children.push(plain(id)); }
    a.children[10] = payload("native", 12);
    a.children[20] = payload("background", 22);
    a.children[30] = payload("content", 32);
    a.children[40] = payload("raster", 42);
    a.children[50] = payload("raster-content", 52);
    let mut b = a.clone();
    let (_, work, old) = pair(&mut a, &mut b, now, Some(Rect::new(0.0, 0.0, 20.0, 20.0)));
    assert_eq!(work, [10_000, 3, 3, 3]);
    assert_eq!(old, [10_000; 4]);
}

#[test]
fn svg_payload_visibility_frozen_payload_hidden_offscreen_and_reentry_parity() {
    let now = Instant::now();
    for kind in ["native", "static", "content", "background", "raster", "raster-content", "pending-content"] {
        for mode in ["visible", "hidden", "none", "offscreen", "zero", "unbounded"] {
            let mut a = plain(1);
            a.children.push(payload(kind, 2));
            let mut b = a.clone();
            for (step, millis) in [0, 500, 2500, 3000].into_iter().enumerate() {
                for root in [&mut a, &mut b] {
                    let node = &mut root.children[0];
                    let style = Arc::make_mut(&mut node.style);
                    style.text.visibility = step == 3 || mode != "hidden";
                    style.box_.display = if step != 3 && mode == "none" { Display::None } else { Display::Block };
                    node.layout.border_rect = if step != 3 && mode == "offscreen" {
                        Rect::new(0.0, 100.0, 16.0, 16.0)
                    } else if step != 3 && mode == "zero" {
                        Rect::new(0.0, 0.0, 0.0, 16.0)
                    } else { Rect::new(0.0, 0.0, 16.0, 16.0) };
                }
                let band = (mode != "unbounded").then(|| Rect::new(0.0, 0.0, 20.0, 20.0));
                let (tick, work, old) = pair(&mut a, &mut b, now + Duration::from_millis(millis), band);
                let has_svg = matches!(kind, "native" | "static" | "content" | "background");
                assert_eq!(work[1], usize::from(has_svg), "{kind}/{mode}/{step}");
                assert_eq!(old[1], 2);
                if matches!(kind, "native" | "content" | "background") {
                    assert_eq!(tick.0, millis < 2000, "clock never paused: {kind}/{mode}/{step}");
                    let node = &a.children[0];
                    let start = match kind {
                        "native" => node.svg_animation_start_time,
                        "content" => node.content_image.as_ref().unwrap().svg_animation_start_time,
                        _ => node.svg_background_sources[0].start_time,
                    };
                    assert_eq!(start, Some(now), "hidden clocks start and persist");
                    if step == 2 && mode != "visible" && mode != "unbounded" {
                        assert!(!tick.1 && tick.2.is_empty(), "invisible damage suppressed");
                    }
                    if kind == "background" && step == 3
                        && matches!(mode, "hidden" | "none" | "offscreen" | "zero") {
                        assert!(!tick.2.is_empty(), "reentry publishes final background sample");
                    }
                } else { assert!(!tick.0 && !tick.1 && tick.2.is_empty()); }
            }
        }
    }
}

#[test]
fn svg_payload_visibility_shadow_hidden_parent_and_replacement_traversal_parity() {
    let now = Instant::now();
    let mut a = plain(1);
    Arc::make_mut(&mut a.style).box_.display = Display::None;
    a.children.push(payload("native", 2));
    a.attach_shadow(crate::types::ShadowMode::Open, "");
    a.shadow_root.as_mut().unwrap().children.clear();
    a.shadow_root.as_mut().unwrap().children.push(payload("native", 3));
    let mut replaced = payload("raster-content", 4);
    replaced.children.push(payload("native", 5));
    replaced.attach_shadow(crate::types::ShadowMode::Open, "");
    replaced.shadow_root.as_mut().unwrap().children.clear();
    replaced.shadow_root.as_mut().unwrap().children.push(payload("native", 6));
    // Native SVG is suppressed by CSS replacement, even by a raster resource.
    replaced.svg_document = Some(Box::new(svg(ANIMATED)));
    a.children.push(replaced);
    let mut b = a.clone();
    let (tick, work, old) = pair(&mut a, &mut b, now, Some(Rect::new(0.0, 0.0, 20.0, 20.0)));
    assert!(tick.0 && tick.1);
    assert_eq!(work, [4, 2, 2, 2]);
    assert_eq!(old, [4, 4, 4, 3]);
    assert_eq!(a.children[0].svg_animation_start_time, Some(now));
    assert_eq!(a.shadow_root.as_ref().unwrap().children.last().unwrap().svg_animation_start_time, Some(now));
    let replaced = &a.children[1];
    assert_eq!(replaced.svg_animation_start_time, None);
    assert_eq!(replaced.children[0].svg_animation_start_time, None);
    assert_eq!(replaced.shadow_root.as_ref().unwrap().children.last().unwrap().svg_animation_start_time, None);
}

#[test]
fn svg_payload_visibility_bounds_short_circuit_and_unbounded_parity() {
    let now = Instant::now();
    let band = Rect::new(0.0, 0.0, 20.0, 20.0);
    for rect in [
        Rect::new(20.0, 0.0, 16.0, 16.0), Rect::new(-16.0, 0.0, 16.0, 16.0),
        Rect::new(0.0, 20.0, 16.0, 16.0), Rect::new(0.0, -16.0, 16.0, 16.0),
        Rect::new(0.0, 0.0, -1.0, 16.0), Rect::new(0.0, 0.0, 16.0, 0.0),
    ] {
        let mut a = payload("native", 1);
        a.layout.border_rect = rect;
        let mut b = a.clone();
        let (tick, work, old) = pair(&mut a, &mut b, now, Some(band));
        assert!(tick.0 && !tick.1 && tick.2.is_empty());
        assert_eq!(work, [1; 4]); assert_eq!(old, [1; 4]);
        let (tick, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(500), None);
        assert!(tick.0 && tick.1 && !tick.2.is_empty(), "no band means no geometry gate");
        assert_eq!(work, [1, 1, 1, 0]);
    }
}

#[test]
fn svg_payload_visibility_combined_owners_preserve_damage_and_replacement_precedence() {
    let now = Instant::now();
    let band = Some(Rect::new(0.0, 0.0, 20.0, 20.0));
    for kind in ["native", "content", "raster-content", "stale-content"] {
        let mut a = payload("background", 1);
        a.svg_document = Some(Box::new(svg(ANIMATED)));
        if kind != "native" {
            let content = payload(if kind == "stale-content" { "content" } else { kind }, 1);
            crate::css::apply_property(Arc::make_mut(&mut a.style), "content", "url(fixture.svg)");
            a.content_image = content.content_image;
            if kind == "stale-content" {
                crate::css::apply_property(Arc::make_mut(&mut a.style), "content", "url(changed.svg)");
            }
        }
        a.children.push(payload("native", 2));
        let mut b = a.clone();
        let (tick, work, old) = pair(&mut a, &mut b, now, band);
        let visits = if kind == "native" { 2 } else { 1 };
        assert_eq!(work, [visits; 4]); assert_eq!(old, [visits; 4]);
        let damage = match kind { "native" => 3, "content" => 2, _ => 1 };
        assert_eq!(tick.2.len(), damage, "per-payload damage order/multiplicity: {kind}");
        assert!(tick.0 && tick.1);
        assert_eq!(a.svg_animation_start_time.is_some(), kind == "native");
        assert_eq!(a.children[0].svg_animation_start_time.is_some(), kind == "native");
        assert_eq!(a.svg_background_sources[0].start_time, Some(now));
    }
}

#[test]
fn svg_payload_visibility_native_cleanup_and_control_changes_parity() {
    let now = Instant::now();
    for hidden in [false, true] {
        let mut a = payload("native", 1);
        let mut b = a.clone();
        let band = Some(Rect::new(0.0, 0.0, 20.0, 20.0));
        pair(&mut a, &mut b, now, band);
        pair(&mut a, &mut b, now + Duration::from_millis(500), band);
        let previous = a.svg_animation_overrides.clone();
        for node in [&mut a, &mut b] {
            node.svg_document = Some(Box::new(svg(&ANIMATED.replace("values=\"0;8\"", "values=\"8;0\""))));
        }
        pair(&mut a, &mut b, now + Duration::from_millis(625), band);
        assert_ne!(a.svg_animation_overrides, previous, "changed source is sampled immediately");
        assert_eq!(a.svg_animation_start_time, Some(now));
        for node in [&mut a, &mut b] {
            node.svg_animation_controls.push((vec![0, 0], "end".into(), 0.25));
        }
        pair(&mut a, &mut b, now + Duration::from_millis(750), band);
        for node in [&mut a, &mut b] {
            node.svg_animation_controls.push((vec![0, 0], "begin".into(), 1.0));
        }
        pair(&mut a, &mut b, now + Duration::from_millis(1250), band);
        assert!(!a.svg_animation_overrides.is_empty());
        for node in [&mut a, &mut b] {
            node.svg_document = Some(Box::new(svg(STATIC)));
            Arc::make_mut(&mut node.style).text.visibility = !hidden;
        }
        let (tick, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(1500), band);
        assert!(!tick.0 && !tick.1);
        assert_eq!(tick.2.len(), usize::from(!hidden), "cleanup damage");
        assert!(a.svg_animation_overrides.is_empty());
        assert_eq!(a.svg_animation_start_time, None);
        assert_eq!(work[1], 1, "nonanimated SVG still needs cleanup visibility");
        a.svg_document = None; b.svg_document = None;
        let (_, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(1750), band);
        assert_eq!(work, [1, 0, 0, 0]);
    }
}

#[test]
fn svg_payload_visibility_background_source_eligibility_and_content_replacement_changes_parity() {
    let now = Instant::now();
    let band = Some(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut a = payload("background", 1);
    let mut b = a.clone();
    pair(&mut a, &mut b, now, band);
    let initial = a.svg_background_sources[0].overrides.clone();
    for node in [&mut a, &mut b] { node.svg_background_sources[0].animation_eligible = false; }
    let (tick, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(500), band);
    assert!(!tick.0 && !tick.1 && tick.2.is_empty());
    assert_eq!(work[1], 1, "any retained background source retains visibility evaluation");
    assert_eq!(a.svg_background_sources[0].overrides, initial);
    for node in [&mut a, &mut b] {
        node.svg_background_sources[0].animation_eligible = true;
        Arc::make_mut(&mut node.style).background.background_image_url = "changed.svg".into();
    }
    let (tick, _, _) = pair(&mut a, &mut b, now + Duration::from_millis(750), band);
    assert!(!tick.0 && tick.2.is_empty());
    for node in [&mut a, &mut b] { node.svg_background_sources[0].source_key = "changed.svg".into(); }
    let (tick, _, _) = pair(&mut a, &mut b, now + Duration::from_millis(1000), band);
    assert!(tick.0 && tick.1 && !tick.2.is_empty());
    assert_eq!(a.svg_background_sources[0].start_time, Some(now));
    for node in [&mut a, &mut b] { node.svg_background_sources.clear(); }
    let (_, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(1250), band);
    assert_eq!(work, [1, 0, 0, 0]);

    let mut a = payload("content", 1);
    let mut b = a.clone();
    pair(&mut a, &mut b, now, band);
    pair(&mut a, &mut b, now + Duration::from_millis(500), band);
    let old = a.content_image.as_ref().unwrap().svg_animation_overrides.clone();
    for node in [&mut a, &mut b] {
        // A stale descriptor is not the current replacement resource.
        crate::css::apply_property(Arc::make_mut(&mut node.style), "content", "url(changed.svg)");
    }
    let (tick, _, _) = pair(&mut a, &mut b, now + Duration::from_millis(750), band);
    assert!(!tick.0 && tick.2.is_empty());
    assert_eq!(a.content_image.as_ref().unwrap().svg_animation_overrides, old);
    for node in [&mut a, &mut b] {
        assert!(crate::types::reconcile_content_image(node, "https://example.test/"));
        node.content_image.as_mut().unwrap().set_decoded(
            crate::html::DecodedImage::Raster(Arc::new(vec![4, 5, 6, 255]), 1, 1));
    }
    let (_, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(1000), band);
    assert_eq!(work, [1, 0, 0, 0]);
    assert!(a.content_image.as_ref().unwrap().svg_animation_overrides.is_empty());
    for node in [&mut a, &mut b] {
        crate::css::apply_property(Arc::make_mut(&mut node.style), "content", "normal");
        assert!(crate::types::reconcile_content_image(node, "https://example.test/"));
        node.svg_document = Some(Box::new(svg(ANIMATED)));
    }
    let (tick, work, _) = pair(&mut a, &mut b, now + Duration::from_millis(1250), band);
    assert!(tick.0 && tick.1);
    assert_eq!(work, [1, 1, 1, 1]);
    assert_eq!(a.svg_animation_start_time, Some(now + Duration::from_millis(1250)));
}
