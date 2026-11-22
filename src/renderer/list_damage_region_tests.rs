//! Full tiled replay is the pixel oracle; no DOM rectangle is damage evidence.
use super::*;
use display_list::{DisplayList, PaintCmd};

fn fill(rect: Rect, color: Color) -> PaintCmd {
    PaintCmd::FillRect { rect, color, radius: [3.25; 4], radius_y: [2.5; 4] }
}

fn scene(after: bool, overlapping_art: bool) -> DisplayList {
    let mut list = DisplayList::new();
    list.commands.push(fill(Rect::new(0.0, 0.0, 1024.0, 512.0), Color::rgba(40, 90, 130, 120)));
    list.commands.push(PaintCmd::PushClip {
        rect: Rect::new(12.25, 180.5, 409.0, 300.0), radius: [5.0; 4], radius_y: [5.0; 4],
    });
    list.commands.push(PaintCmd::PushOpacity { alpha: 0.65 });
    list.commands.push(fill(Rect::new(24.25, 198.5 - if after { 1.0 } else { 0.0 }, 90.5, 42.25), Color::rgba(220, 50, 80, 160)));
    list.commands.push(fill(Rect::new(180.5, 390.25, 61.75, 28.5),
        if after { Color::rgba(20, 210, 70, 110) } else { Color::rgba(210, 140, 20, 180) }));
    list.commands.extend([PaintCmd::PopOpacity, PaintCmd::PopClip]);
    list.commands.push(fill(Rect::new(600.25, 240.5, 35.5, 28.25),
        if after { Color::rgba(30, 70, 210, 140) } else { Color::rgba(230, 30, 50, 190) }));
    // Unchanged art shares a tile with pane damage; in the overlap variant it
    // must be composited again inside the region, in original painter order.
    let art_x = if overlapping_art { 70.25 } else { 482.25 };
    list.commands.push(PaintCmd::PushOpacity { alpha: 0.45 });
    list.commands.push(fill(Rect::new(art_x, 190.25, 130.5, 270.5), Color::rgba(180, 50, 210, 200)));
    list.commands.push(PaintCmd::Text {
        font_synthesis: Default::default(), font_features: None, selection: None,
        x: art_x, y: 208.5, text: "WW colored art 0123".into(), font_family: "sans-serif".into(),
        font_size: 19.0, font_weight: 400, font_style: 0, font_stretch: 100.0,
        line_height: 24.0, color: Color::rgba(30, 220, 160, 180),
        decoration: Default::default(), letter_spacing: 0.0, word_spacing: 0.0, small_caps: false,
    });
    list.commands.push(PaintCmd::PopOpacity);
    list
}

fn raster(list: &DisplayList, scale: f32, tx: i32, clear: tiny_skia::Color,
    fonts: &mut FontSystem, swash: &mut SwashCache) -> Pixmap {
    let side = (tiles::TILE_SIZE * scale).ceil() as u32;
    let mut pixels = Pixmap::new(side, side).unwrap();
    pixels.fill(clear);
    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
        list, &mut pixels, scale, fonts, swash, tx as f32 * tiles::TILE_SIZE, 0.0, 0.0, 0.0, None);
    pixels
}

#[test]
fn list_damage_regions_match_full_pixels_opacity_multiple_damage_and_dpr() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut swash = SwashCache::new();
    let clear = tiny_skia::Color::from_rgba8(30, 60, 90, 170);
    for scale in [1.0, 1.25, 2.0] {
        for overlap in [false, true] {
            let before = scene(false, overlap);
            let after = scene(true, overlap);
            for (old, new) in [(&before, &after), (&after, &before)] {
                let damage = compositor::simple_paint_damage_with_text_ink(old, new, scale, |_| {
                    panic!("unchanged art requires no new ink proof")
                }).expect("existing old/new command proof");
                assert!(damage.len() >= 2, "exercise multiple actual proved rectangles: {damage:?}");
                assert!(bitmap_region_replay_supported(old) && bitmap_region_replay_supported(new));
                let mut manager = tiles::TileManager::new();
                manager.update_viewport(Rect::new(0.0, 0.0, 1024.0, 512.0), scale);
                for tx in [0, 1] {
                    manager.tiles.insert((tx, 0), tiles::RasterTile {
                        tile_x: tx, tile_y: 0, pixmap: raster(old, scale, tx, clear, &mut fonts, &mut swash),
                        dirty: false, bitmap_damage: None,
                    });
                }
                manager.invalidate_proven_list_damage(&damage, true);
                for tx in [0, 1] {
                    let tile = manager.tiles.get_mut(&(tx, 0)).unwrap();
                    let rect = tile.bitmap_damage.expect("clean retained allocation admitted");
                    eprintln!("list-damage scale={scale} overlap={overlap} tile={tx},0 actual={rect:?}");
                    assert!(rect.w * rect.h < tiles::TILE_SIZE * tiles::TILE_SIZE / 2.0);
                    if tx == 0 { assert!(rect.right() < 430.0, "disjoint art is not the damage rectangle"); }
                    let allocation = tile.pixmap.data().as_ptr();
                    let before_region = tile.pixmap.data().to_vec();
                    let regional = replay_bitmap_tile_region(new, tile, scale, clear, &mut fonts, &mut swash, (0.0, 0.0));
                    if !regional {
                        assert_eq!(tile.pixmap.data(), before_region, "round-trip rejection must not write");
                        assert_eq!(scale, 1.25, "integer DPR must exercise regional replay");
                        tile.pixmap = raster(new, scale, tx, clear, &mut fonts, &mut swash);
                    } else {
                        assert_eq!(tile.pixmap.data().as_ptr(), allocation);
                    }
                    let full = raster(new, scale, tx, clear, &mut fonts, &mut swash);
                    assert!(tile.pixmap.data() == full.data(),
                        "full RGBA oracle scale={scale} overlap={overlap} tile={tx},0 region={rect:?}");
                }
            }
        }
    }
}

#[test]
fn list_damage_regions_reject_stale_keys_and_unsupported_lists() {
    let key = (7, 1.25, 1280.0, 800.0, tiny_skia::Color::WHITE);
    assert!(list_damage_region_key_matches(Some(key), key, 1.25, false));
    assert!(!list_damage_region_key_matches(None, key, 1.25, false));
    for changed in [
        (8, key.1, key.2, key.3, key.4),
        (7, 2.0, key.2, key.3, key.4),
        (7, key.1, 1000.0, key.3, key.4),
        (7, key.1, key.2, 700.0, key.4),
        (7, key.1, key.2, key.3, tiny_skia::Color::BLACK),
    ] {
        assert!(!list_damage_region_key_matches(Some(key), changed, changed.1, false));
    }
    assert!(!list_damage_region_key_matches(Some(key), key, 2.0, false));
    assert!(!list_damage_region_key_matches(Some(key), key, f32::NAN, false));
    assert!(!list_damage_region_key_matches(Some(key), key, 1.25, true));
    let mut unsupported = scene(false, false);
    unsupported.commands.push(PaintCmd::PushFilter {
        filters: vec![(0, 1.0, 0.0, 0.0, Color::TRANSPARENT)],
    });
    unsupported.commands.push(PaintCmd::PopFilter);
    assert!(!bitmap_region_replay_supported(&unsupported));
    let mut fixed = scene(false, false);
    fixed.fixed_commands.push(fill(Rect::new(0.0, 0.0, 20.0, 20.0), Color::BLACK));
    assert!(!bitmap_region_replay_supported(&fixed));
}

#[test]
fn list_damage_regions_reject_dirty_missing_resized_and_stale_proofs() {
    let rect = Rect::new(10.25, 20.5, 30.5, 40.25);
    let mut manager = tiles::TileManager::new();
    manager.ensure_tile(0, 0);
    manager.mark_clean(0, 0);
    manager.invalidate_proven_list_damage(&[rect], true);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_some());
    // Even an already regionally dirty bitmap tile cannot authorize list reuse.
    manager.invalidate_proven_list_damage(&[rect], true);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none());
    manager.mark_clean(0, 0);
    manager.invalidate_proven_list_damage(&[rect], false);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none());
    manager.mark_clean(0, 0);
    let proof = manager.capture_bitmap_damage(&[rect]);
    manager.invalidate_all();
    manager.publish_bitmap_damage(proof);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none());
    manager.mark_clean(0, 0);
    let proof = manager.capture_bitmap_damage(&[rect]);
    manager.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 2.0);
    manager.publish_bitmap_damage(proof);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none());
    manager.mark_clean(0, 0);
    manager.invalidate_proven_list_damage(&[rect], true);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none(), "wrong-sized retained allocation");
    manager.tiles.clear();
    manager.invalidate_proven_list_damage(&[rect], true);
    assert!(manager.tiles.is_empty(), "missing tiles cannot acquire regional proof");
    manager.ensure_tile(0, 0);
    assert!(manager.tiles[&(0, 0)].dirty && manager.tiles[&(0, 0)].bitmap_damage.is_none());
    manager.mark_clean(0, 0);
    let proof = manager.capture_bitmap_damage(&[rect]);
    let old = manager.tiles.remove(&(0, 0)).unwrap();
    manager.ensure_tile(0, 0);
    manager.publish_bitmap_damage(proof);
    assert!(manager.tiles[&(0, 0)].bitmap_damage.is_none(), "replacement allocation is not authenticated");
    drop(old);
}

fn outline(rect: Rect, width: f32, color: Color, style: u8) -> PaintCmd {
    PaintCmd::Outline { rect, width, color, style, offset: 0.0, radii: [0.0; 4], radii_y: [0.0; 4] }
}

/// Opaque antialiased ink: tiny-skia strength-reduces opaque SourceOver to
/// Source only without a mask, so a damage mask must never select a different
/// pipeline than full tile replay. `crossing` adds unchanged opaque AA draws
/// (rounded fill, dashed and dotted outlines) straddling the damage edges.
fn opaque_scene(after: bool, crossing: bool) -> DisplayList {
    let mut list = DisplayList::new();
    list.commands.push(PaintCmd::FillRect {
        rect: Rect::new(0.0, 0.0, 1024.0, 512.0), color: Color::rgba(238, 238, 255, 255),
        radius: [0.0; 4], radius_y: [0.0; 4],
    });
    if crossing {
        list.commands.push(fill(Rect::new(30.25, 60.5, 120.5, 70.25), Color::rgba(20, 120, 60, 255)));
        list.commands.push(outline(Rect::new(150.25, 20.5, 200.0, 90.0), 3.0, Color::rgba(0, 0, 0, 255), 2));
        list.commands.push(outline(Rect::new(10.5, 90.25, 90.0, 60.5), 4.0, Color::rgba(90, 0, 120, 255), 3));
        // Opaque dashed border crossing the first damage edge.
        list.commands.push(PaintCmd::Border {
            rect: Rect::new(200.25, 40.5, 150.0, 60.0), widths: [3.0, 2.5, 3.0, 2.5],
            colors: [Color::rgba(0, 110, 40, 255); 4], styles: [2; 4],
            radii: [4.5; 4], radii_y: [4.5; 4], opacity: 1.0,
        });
        // Opaque dashed outline over earlier layer content inside an
        // unclipped opacity group, crossing the second damage edge.
        list.commands.push(PaintCmd::PushOpacity { alpha: 0.8 });
        list.commands.push(fill(Rect::new(280.25, 280.5, 70.0, 60.0), Color::rgba(250, 200, 0, 255)));
        list.commands.push(outline(Rect::new(290.25, 320.5, 120.0, 70.0), 3.0, Color::rgba(0, 0, 0, 255), 2));
        list.commands.push(PaintCmd::PopOpacity);
    }
    list.commands.push(if after {
        outline(Rect::new(32.0, 32.0, 196.0, 46.0), 5.0, Color::rgba(255, 0, 0, 255), 2)
    } else {
        outline(Rect::new(37.0, 37.0, 186.0, 36.0), 2.0, Color::rgba(0, 0, 255, 255), 1)
    });
    list.commands.push(if after {
        outline(Rect::new(300.5, 300.25, 80.5, 60.0), 6.0, Color::rgba(10, 10, 10, 255), 3)
    } else {
        outline(Rect::new(300.5, 300.25, 80.5, 60.0), 6.0, Color::rgba(200, 120, 0, 255), 2)
    });
    list
}

#[test]
fn list_damage_regions_keep_opaque_antialiased_strokes_exact() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut swash = SwashCache::new();
    let clear = tiny_skia::Color::WHITE;
    for scale in [1.0, 1.25, 2.0] {
        for crossing in [false, true] {
            let before = opaque_scene(false, crossing);
            let after = opaque_scene(true, crossing);
            for (old, new) in [(&before, &after), (&after, &before)] {
                let damage = compositor::simple_paint_damage_with_text_ink(old, new, scale, |_| None)
                    .expect("existing old/new command proof");
                assert!(bitmap_region_replay_supported(old) && bitmap_region_replay_supported(new));
                let mut manager = tiles::TileManager::new();
                manager.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), scale);
                manager.tiles.insert((0, 0), tiles::RasterTile {
                    tile_x: 0, tile_y: 0, pixmap: raster(old, scale, 0, clear, &mut fonts, &mut swash),
                    dirty: false, bitmap_damage: None,
                });
                manager.invalidate_proven_list_damage(&damage, true);
                let tile = manager.tiles.get_mut(&(0, 0)).unwrap();
                let rect = tile.bitmap_damage.expect("clean retained allocation admitted");
                let restores = display_list_replay::crossing_damage_restores_for_test();
                let regional = replay_bitmap_tile_region(new, tile, scale, clear, &mut fonts, &mut swash, (0.0, 0.0));
                let (count, saved) = display_list_replay::crossing_damage_restores_for_test();
                let (count, saved) = (count - restores.0, saved - restores.1);
                eprintln!("opaque-aa scale={scale} crossing={crossing} regional={regional} damage={rect:?} \
                    damage_px={} restores={count} saved_px={saved}", (rect.w * rect.h * scale * scale) as u64);
                if !regional {
                    assert_eq!(scale, 1.25, "integer DPR must exercise regional replay");
                    tile.pixmap = raster(new, scale, 0, clear, &mut fonts, &mut swash);
                } else if crossing {
                    assert!(count > 0, "crossing opaque AA draws must take the full-replay pipeline");
                } else {
                    // The full-viewport opaque background covers the damage
                    // with full coverage; contained outlines need no restore.
                    assert_eq!(count, 0, "background/contained draws keep the cheap path");
                }
                let full = raster(new, scale, 0, clear, &mut fonts, &mut swash);
                let differing = tile.pixmap.pixels().iter().zip(full.pixels()).filter(|(a, b)| a != b).count();
                assert_eq!(differing, 0,
                    "opaque AA full RGBA oracle scale={scale} crossing={crossing} region={rect:?}");
            }
        }
    }
}
