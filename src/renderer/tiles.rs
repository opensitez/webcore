//! Tiled Rendering — only rasterize visible tiles + buffer zone.
//!
//! Instead of rendering the entire page into one surface, we divide it into
//! tiles (512x512 logical pixels). Only tiles intersecting the viewport
//! (+ a buffer zone) are rasterized. Cached tiles are reused during scroll.
//!
//! This makes scroll instant: we just composite pre-rasterized tiles at
//! new offsets instead of re-rendering the entire page.

use crate::types::Rect;
use std::collections::HashMap;

/// Tile size in logical pixels.
pub const TILE_SIZE: f32 = 512.0;

/// A single rasterized tile.
pub struct RasterTile {
    /// Tile grid coordinates.
    pub tile_x: i32,
    pub tile_y: i32,
    /// Rasterized pixel data (RGBA, pre-multiplied alpha).
    pub pixmap: tiny_skia::Pixmap,
    /// Whether this tile needs re-rasterization.
    pub dirty: bool,
    /// Bounded bitmap-only damage against the otherwise valid retained pixels.
    pub bitmap_damage: Option<Rect>,
}

pub(crate) struct BitmapTileDamage {
    allocation: usize,
    side: u32,
    generation: u64,
    scale: f32,
    damage: Rect,
}

/// Refresh document-space damage in an already valid retained tile.
/// The caller proves paint eligibility and supplies a painter that keeps the
/// original full-surface coordinates and restricts writes to `dirty_clip`.
/// The dirty flag is unchanged; the caller completes/marks its whole batch.
pub(crate) fn refresh_retained_tile_region<F>(
    tile: &mut RasterTile,
    damage: Rect,
    scale: f32,
    clear: tiny_skia::Color,
    paint: F,
) -> bool
where
    F: FnOnce(&mut tiny_skia::Pixmap, f32, f32, Rect),
{
    if !scale.is_finite()
        || scale <= 0.0
        || ![
            damage.x,
            damage.y,
            damage.w,
            damage.h,
            damage.right(),
            damage.bottom(),
        ]
        .into_iter()
        .all(f32::is_finite)
        || damage.w <= 0.0
        || damage.h <= 0.0
    {
        return false;
    }
    let side = (TILE_SIZE * scale).ceil();
    if !side.is_finite()
        || side < 1.0
        || side >= u32::MAX as f32
        || tile.pixmap.width() as f32 != side
        || tile.pixmap.height() as f32 != side
    {
        return false;
    }
    let origin_x = tile.tile_x as f32 * TILE_SIZE;
    let origin_y = tile.tile_y as f32 * TILE_SIZE;
    let edges = [
        (damage.x - origin_x) * scale,
        (damage.y - origin_y) * scale,
        (damage.right() - origin_x) * scale,
        (damage.bottom() - origin_y) * scale,
    ];
    if !edges.into_iter().all(f32::is_finite) {
        return false;
    }
    let left = edges[0].floor().clamp(0.0, side) as u32;
    let top = edges[1].floor().clamp(0.0, side) as u32;
    let right = edges[2].ceil().clamp(0.0, side) as u32;
    let bottom = edges[3].ceil().clamp(0.0, side) as u32;
    if right <= left || bottom <= top {
        return false;
    }
    let x = left as f32 / scale;
    let y = top as f32 / scale;
    let clip = Rect::new(x, y, right as f32 / scale - x, bottom as f32 / scale - y);
    // A fractional scale can lose an ulp on the CSS/device round trip. Refuse
    // that case before clearing, rather than letting the painter expand damage.
    if ![clip.x, clip.y, clip.w, clip.h, clip.right(), clip.bottom()]
        .into_iter()
        .all(f32::is_finite)
        || (clip.x * scale).floor() != left as f32
        || (clip.y * scale).floor() != top as f32
        || (clip.right() * scale).ceil() != right as f32
        || (clip.bottom() * scale).ceil() != bottom as f32
    {
        return false;
    }
    #[cfg(test)]
    forget_nonempty(&tile.pixmap);
    let stride = tile.pixmap.width() as usize;
    let clear = clear.premultiply().to_color_u8();
    for row in tile
        .pixmap
        .pixels_mut()
        .chunks_exact_mut(stride)
        .skip(top as usize)
        .take((bottom - top) as usize)
    {
        row[left as usize..right as usize].fill(clear);
    }
    #[cfg(test)]
    REGIONAL_CLEAR_PIXELS.with(|count| count.set(count.get() + u64::from(right - left) * u64::from(bottom - top)));
    paint(&mut tile.pixmap, origin_x, origin_y, clip);
    true
}

#[cfg(test)]
thread_local! {
    static REGIONAL_CLEAR_PIXELS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn regional_clear_pixels_for_test() -> u64 {
    REGIONAL_CLEAR_PIXELS.with(std::cell::Cell::get)
}

// Experimental hints remain test-only until timing, not just scan counts,
// demonstrates a worthwhile gain over the original transparent-tile check.
#[cfg(test)]
const MAX_NONEMPTY_HINTS: usize = 1024;

#[cfg(test)]
thread_local! {
    static NONEMPTY_HINTS: std::cell::RefCell<std::collections::HashSet<usize>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

#[cfg(test)]
fn forget_nonempty(pixmap: &tiny_skia::Pixmap) {
    NONEMPTY_HINTS.with(|hints| {
        hints
            .borrow_mut()
            .remove(&(pixmap.data().as_ptr() as usize));
    });
}

#[cfg(test)]
fn remember_nonempty(pixmap: &tiny_skia::Pixmap) {
    remember_nonempty_impl::<true>(pixmap);
}

#[cfg(test)]
fn remember_nonempty_impl<const TRACK_SCANS: bool>(pixmap: &tiny_skia::Pixmap) {
    let transparent = tile_is_transparent_impl::<TRACK_SCANS>(pixmap);
    NONEMPTY_HINTS.with(|hints| {
        let mut hints = hints.borrow_mut();
        let key = pixmap.data().as_ptr() as usize;
        if transparent {
            hints.remove(&key);
        } else {
            if hints.len() >= MAX_NONEMPTY_HINTS {
                hints.clear();
            }
            hints.insert(key);
        }
    });
}

#[cfg(test)]
fn tile_needs_composition<const TRACK_SCANS: bool>(pixmap: &tiny_skia::Pixmap) -> bool {
    // Public mutable pixmaps make cached *empty* results unsafe. A stale
    // nonempty hint only draws the current pixels with source-over; it cannot
    // hide new ink or replay old pixels, even after allocation address reuse.
    NONEMPTY_HINTS.with(|hints| hints.borrow().contains(&(pixmap.data().as_ptr() as usize)))
        || !tile_is_transparent_impl::<TRACK_SCANS>(pixmap)
}

#[cfg(test)]
fn tile_is_transparent_impl<const TRACK_SCANS: bool>(pixmap: &tiny_skia::Pixmap) -> bool {
    if TRACK_SCANS {
        TRANSPARENCY_SCANS.with(|count| count.set(count.get() + 1));
    }
    super::display_list_replay::rgba_is_transparent(pixmap.data())
}

#[cfg(test)]
thread_local! {
    static TRANSPARENCY_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Manages the tile grid — decides which tiles exist, which are dirty,
/// and evicts distant tiles to save memory.
pub struct TileManager {
    /// Active tiles, keyed by (tile_x, tile_y).
    pub tiles: HashMap<(i32, i32), RasterTile>,
    /// Current viewport in document coordinates.
    pub viewport: Rect,
    /// Scale factor (for HiDPI).
    pub scale: f32,
    /// Total document size (for tile range clamping).
    pub doc_width: f32,
    pub doc_height: f32,
    /// Generation counter — incremented on layout change.
    pub generation: u64,
}

impl TileManager {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
            viewport: Rect::default(),
            scale: 1.0,
            doc_width: 0.0,
            doc_height: 0.0,
            generation: 0,
        }
    }

    /// Update viewport position (called on scroll).
    /// Returns the set of tile coordinates that need rasterization.
    pub fn update_viewport(&mut self, viewport: Rect, scale: f32) -> Vec<(i32, i32)> {
        self.update_viewport_with_document_left(viewport, scale, 0.0)
    }

    pub(super) fn update_viewport_with_document_left(
        &mut self,
        viewport: Rect,
        scale: f32,
        document_left: f32,
    ) -> Vec<(i32, i32)> {
        if self.scale != scale {
            self.invalidate_all();
        }
        self.viewport = viewport;
        self.scale = scale;
        self.needed_tiles(document_left)
    }

    /// Get tiles intersecting the viewport. Offscreen work must not hold up a
    /// visible frame; prefetch can be scheduled separately when idle.
    fn needed_tiles(&self, document_left: f32) -> Vec<(i32, i32)> {
        if self.viewport.w <= 0.0 || self.viewport.h <= 0.0 {
            return Vec::new();
        }
        let min_tx = (self.viewport.x / TILE_SIZE).floor() as i32;
        let max_tx = ((self.viewport.x + self.viewport.w - 0.001) / TILE_SIZE).floor() as i32;
        let min_ty = (self.viewport.y / TILE_SIZE).floor() as i32;
        let max_ty = ((self.viewport.y + self.viewport.h - 0.001) / TILE_SIZE).floor() as i32;

        // Clamp to document bounds
        let doc_min_tx = (document_left / TILE_SIZE).floor() as i32;
        let doc_right = document_left + self.doc_width;
        let doc_max_tx = ((doc_right - 0.001).max(document_left) / TILE_SIZE).floor() as i32;
        let doc_max_ty = ((self.doc_height - 0.001).max(0.0) / TILE_SIZE).floor() as i32;

        let mut needed = Vec::new();
        for ty in min_ty.max(0)..=max_ty.min(doc_max_ty) {
            for tx in min_tx.max(doc_min_tx)..=max_tx.min(doc_max_tx) {
                needed.push((tx, ty));
            }
        }
        needed
    }

    /// Ensure a tile exists, creating it if needed. Returns whether it needs rasterization.
    pub fn ensure_tile(&mut self, tx: i32, ty: i32) -> bool {
        let phys_size = (TILE_SIZE * self.scale).ceil() as u32;
        let tile = self.tiles.entry((tx, ty)).or_insert_with(|| RasterTile {
            tile_x: tx,
            tile_y: ty,
            pixmap: tiny_skia::Pixmap::new(phys_size.max(1), phys_size.max(1))
                .unwrap_or_else(|| tiny_skia::Pixmap::new(1, 1).unwrap()),
            dirty: true,
            bitmap_damage: None,
        });
        if tile.pixmap.width() != phys_size || tile.pixmap.height() != phys_size {
            #[cfg(test)]
            forget_nonempty(&tile.pixmap);
            tile.pixmap = tiny_skia::Pixmap::new(phys_size.max(1), phys_size.max(1))
                .unwrap_or_else(|| tiny_skia::Pixmap::new(1, 1).unwrap());
            tile.dirty = true;
            tile.bitmap_damage = None;
        }
        #[cfg(test)]
        if tile.dirty {
            forget_nonempty(&tile.pixmap);
        }
        tile.dirty
    }

    /// Mark a tile as clean after rasterization.
    pub fn mark_clean(&mut self, tx: i32, ty: i32) {
        if let Some(tile) = self.tiles.get_mut(&(tx, ty)) {
            #[cfg(test)]
            remember_nonempty(&tile.pixmap);
            tile.dirty = false;
            tile.bitmap_damage = None;
        }
    }

    /// Mark all tiles as dirty (after layout change).
    pub fn invalidate_all(&mut self) {
        for tile in self.tiles.values_mut() {
            #[cfg(test)]
            forget_nonempty(&tile.pixmap);
            tile.dirty = true;
            tile.bitmap_damage = None;
        }
        self.generation += 1;
    }

    /// Mark tiles that intersect a dirty rect as needing re-rasterization.
    pub fn invalidate_rect(&mut self, rect: &Rect) {
        self.invalidate_rect_impl(rect, false);
    }

    /// The renderer has proved this is the same already-published bitmap batch.
    /// This never gives regional eligibility to a full-dirty or missing tile.
    pub(crate) fn invalidate_bitmap_batch_rect(&mut self, rect: &Rect) {
        self.invalidate_rect_impl(rect, true);
    }

    fn invalidate_rect_impl(&mut self, rect: &Rect, same_bitmap_batch: bool) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let min_tx = (rect.x / TILE_SIZE).floor() as i32;
        let max_tx = (((rect.x + rect.w).ceil() - 1.0) / TILE_SIZE).floor() as i32;
        let min_ty = (rect.y / TILE_SIZE).floor() as i32;
        let max_ty = (((rect.y + rect.h).ceil() - 1.0) / TILE_SIZE).floor() as i32;

        for ty in min_ty..=max_ty {
            for tx in min_tx..=max_tx {
                if let Some(tile) = self.tiles.get_mut(&(tx, ty)) {
                    tile.dirty = true;
                    if !same_bitmap_batch { tile.bitmap_damage = None; }
                    #[cfg(test)]
                    forget_nonempty(&tile.pixmap);
                }
            }
        }
    }

    /// Capture only previously valid allocations; no missing/full-dirty tile
    /// can acquire regional eligibility after a payload publication.
    pub(crate) fn capture_bitmap_damage(&self, rects: &[Rect]) -> HashMap<(i32, i32), BitmapTileDamage> {
        let side = (TILE_SIZE * self.scale).ceil();
        let mut captured = HashMap::new();
        if !self.scale.is_finite() || self.scale <= 0.0 { return captured; }
        for (&key, tile) in &self.tiles {
            if (tile.dirty && tile.bitmap_damage.is_none())
                || tile.pixmap.width() as f32 != side || tile.pixmap.height() as f32 != side { continue; }
            let origin = (tile.tile_x as f32 * TILE_SIZE, tile.tile_y as f32 * TILE_SIZE);
            let mut damage = tile.bitmap_damage;
            let mut intersects = false;
            for rect in rects {
                if ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
                    .into_iter().all(f32::is_finite) || rect.w <= 0.0 || rect.h <= 0.0 { continue; }
                let x = rect.x.max(origin.0);
                let y = rect.y.max(origin.1);
                let right = rect.right().min(origin.0 + TILE_SIZE);
                let bottom = rect.bottom().min(origin.1 + TILE_SIZE);
                if right <= x || bottom <= y { continue; }
                intersects = true;
                damage = Some(match damage {
                    Some(old) => {
                        let x = x.min(old.x);
                        let y = y.min(old.y);
                        Rect::new(x, y, right.max(old.right()) - x, bottom.max(old.bottom()) - y)
                    }
                    None => Rect::new(x, y, right - x, bottom - y),
                });
            }
            if intersects {
                captured.insert(key, BitmapTileDamage {
                    allocation: tile.pixmap.data().as_ptr() as usize,
                    side: tile.pixmap.width(),
                    generation: self.generation, scale: self.scale, damage: damage.unwrap(),
                });
            }
        }
        captured
    }

    pub(crate) fn publish_bitmap_damage(&mut self, captured: HashMap<(i32, i32), BitmapTileDamage>) {
        for (key, proof) in captured {
            if proof.generation != self.generation || proof.scale != self.scale { continue; }
            if let Some(tile) = self.tiles.get_mut(&key) {
                if tile.pixmap.data().as_ptr() as usize != proof.allocation
                    || tile.pixmap.width() != proof.side || tile.pixmap.height() != proof.side { continue; }
                tile.dirty = true;
                tile.bitmap_damage = Some(proof.damage);
            }
        }
    }

    /// List replacement may reuse only clean pixels from the previous list.
    /// Keep the bitmap allocation/scale/generation authentication unchanged.
    pub(crate) fn invalidate_proven_list_damage(&mut self, rects: &[Rect], regional: bool) {
        let mut captured = if regional { self.capture_bitmap_damage(rects) } else { HashMap::new() };
        captured.retain(|key, _| self.tiles.get(key).is_some_and(|tile| !tile.dirty));
        for rect in rects { self.invalidate_rect(rect); }
        self.publish_bitmap_damage(captured);
    }

    pub(crate) fn discard_bitmap_damage(&mut self) {
        for tile in self.tiles.values_mut() { tile.bitmap_damage = None; }
    }

    /// Evict tiles that are far from the viewport to save memory.
    pub fn evict_distant(&mut self) {
        let center_x = self.viewport.x + self.viewport.w / 2.0;
        let center_y = self.viewport.y + self.viewport.h / 2.0;
        let max_dist = (self.viewport.w + self.viewport.h) * 2.0; // 2x viewport diagonal

        self.tiles.retain(|&(tx, ty), _tile| {
            let tile_left = tx as f32 * TILE_SIZE;
            let tile_top = ty as f32 * TILE_SIZE;
            let visible = tile_left < self.viewport.right()
                && tile_left + TILE_SIZE > self.viewport.x
                && tile_top < self.viewport.bottom()
                && tile_top + TILE_SIZE > self.viewport.y;
            let tile_cx = tx as f32 * TILE_SIZE + TILE_SIZE / 2.0;
            let tile_cy = ty as f32 * TILE_SIZE + TILE_SIZE / 2.0;
            let dist = ((tile_cx - center_x).powi(2) + (tile_cy - center_y).powi(2)).sqrt();
            let keep = visible || dist < max_dist;
            #[cfg(test)]
            if !keep {
                forget_nonempty(&_tile.pixmap);
            }
            keep
        });
    }

    /// Composite visible tiles onto the output pixmap.
    pub fn composite_over(
        &self,
        output: &mut tiny_skia::Pixmap,
        scroll_x: f32,
        scroll_y: f32,
        scale: f32,
    ) {
        self.composite_over_impl::<false, false>(output, scroll_x, scroll_y, scale);
    }

    fn composite_over_impl<const USE_HINTS: bool, const TRACK_SCANS: bool>(
        &self,
        output: &mut tiny_skia::Pixmap,
        scroll_x: f32,
        scroll_y: f32,
        scale: f32,
    ) {
        for ((tx, ty), tile) in &self.tiles {
            if tile.dirty {
                continue;
            }
            let x = (*tx as f32 * TILE_SIZE - scroll_x) * scale;
            let y = (*ty as f32 * TILE_SIZE - scroll_y) * scale;
            if x + tile.pixmap.width() as f32 <= 0.0
                || y + tile.pixmap.height() as f32 <= 0.0
                || x >= output.width() as f32
                || y >= output.height() as f32
            {
                continue;
            }
            #[cfg(test)]
            let needs_composition = if USE_HINTS {
                tile_needs_composition::<TRACK_SCANS>(&tile.pixmap)
            } else {
                !tile_is_transparent_impl::<TRACK_SCANS>(&tile.pixmap)
            };
            #[cfg(not(test))]
            let needs_composition =
                !super::display_list_replay::rgba_is_transparent(tile.pixmap.data());
            if !needs_composition {
                continue;
            }
            let transform = tiny_skia::Transform::from_translate(x.round(), y.round());
            crate::gpu::draw_surface(
                output,
                tile.pixmap.as_ref(),
                0,
                0,
                &tiny_skia::PixmapPaint::default(),
                transform,
                None,
            );
        }
    }

    /// Composite visible tiles onto the output pixmap.
    /// This is the fast path — just copy pre-rasterized tiles at the right offset.
    pub fn composite_to(
        &self,
        output: &mut tiny_skia::Pixmap,
        scroll_x: f32,
        scroll_y: f32,
        scale: f32,
    ) {
        let out_w = output.width() as i32;
        let out_h = output.height() as i32;
        let phys_tile = (TILE_SIZE * scale).ceil() as i32;

        for ((tx, ty), tile) in &self.tiles {
            if tile.dirty {
                continue;
            } // skip unrasterized tiles

            // Tile position in physical pixels, adjusted for scroll
            let px = (*tx as f32 * TILE_SIZE - scroll_x) * scale;
            let py = (*ty as f32 * TILE_SIZE - scroll_y) * scale;
            let ipx = px.round() as i32;
            let ipy = py.round() as i32;

            // Skip if entirely off-screen
            if ipx + phys_tile <= 0 || ipy + phys_tile <= 0 || ipx >= out_w || ipy >= out_h {
                continue;
            }

            // Copy tile pixels to output
            let tile_w = tile.pixmap.width() as i32;
            let tile_h = tile.pixmap.height() as i32;
            let src_data = tile.pixmap.data();
            let dst_data = output.data_mut();

            let src_x0 = if ipx < 0 { -ipx } else { 0 };
            let src_y0 = if ipy < 0 { -ipy } else { 0 };
            let dst_x0 = ipx.max(0);
            let dst_y0 = ipy.max(0);
            let copy_w = (tile_w - src_x0).min(out_w - dst_x0);
            let copy_h = (tile_h - src_y0).min(out_h - dst_y0);

            if copy_w <= 0 || copy_h <= 0 {
                continue;
            }

            for row in 0..copy_h {
                let src_offset = ((src_y0 + row) * tile_w + src_x0) as usize * 4;
                let dst_offset = ((dst_y0 + row) * out_w as i32 + dst_x0) as usize * 4;
                let len = copy_w as usize * 4;
                if src_offset + len <= src_data.len() && dst_offset + len <= dst_data.len() {
                    dst_data[dst_offset..dst_offset + len]
                        .copy_from_slice(&src_data[src_offset..src_offset + len]);
                }
            }
        }
    }

    /// Number of cached tiles.
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Number of dirty tiles.
    pub fn dirty_count(&self) -> usize {
        self.tiles.values().filter(|t| t.dirty).count()
    }
}

impl Default for TileManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_region_tiles_only_admit_clean_allocations_and_reset_on_invalidation() {
        let rect = Rect::new(500.25, 498.5, 34.5, 26.75);
        let mut tiles = TileManager::new();
        tiles.doc_width = 2048.0;
        tiles.doc_height = 2048.0;
        tiles.update_viewport(Rect::new(0.0, 0.0, 1024.0, 1024.0), 1.25);
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 0)] {
            tiles.ensure_tile(x, y);
            if x != 2 { tiles.mark_clean(x, y); }
        }
        let damage = [rect, Rect::new(1030.0, 10.0, 20.0, 20.0), Rect::new(1550.0, 10.0, 20.0, 20.0)];
        let proof = tiles.capture_bitmap_damage(&damage);
        assert_eq!(proof.len(), 4, "missing and already-full-dirty tiles are not regional");
        for rect in &damage { tiles.invalidate_rect(rect); }
        tiles.publish_bitmap_damage(proof);
        assert_eq!(tiles.tiles.values().filter(|tile| tile.bitmap_damage.is_some()).count(), 4);
        tiles.invalidate_bitmap_batch_rect(&rect);
        assert_eq!(tiles.tiles.values().filter(|tile| tile.bitmap_damage.is_some()).count(), 4);
        tiles.invalidate_rect(&rect);
        assert!(tiles.tiles.values().all(|tile| tile.bitmap_damage.is_none()));
        assert!(tiles.capture_bitmap_damage(&[rect]).is_empty(), "ordinary damage cannot be readmitted");

        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] { tiles.mark_clean(x, y); }
        let stale = tiles.capture_bitmap_damage(&[rect]);
        tiles.invalidate_all();
        tiles.publish_bitmap_damage(stale);
        assert!(tiles.tiles.values().all(|tile| tile.bitmap_damage.is_none()));

        tiles.mark_clean(0, 0);
        let rect = Rect::new(10.25, 20.75, 30.5, 25.5);
        let proof = tiles.capture_bitmap_damage(&[rect]);
        tiles.publish_bitmap_damage(proof);
        let second = Rect::new(12.0, 45.0, 5.0, 10.0);
        let proof = tiles.capture_bitmap_damage(&[second]);
        tiles.publish_bitmap_damage(proof);
        let union = tiles.tiles[&(0, 0)].bitmap_damage.unwrap();
        assert!(union.x <= rect.x && union.right() >= rect.right() && union.bottom() >= second.bottom());
        tiles.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 2.0);
        assert!(tiles.tiles.values().all(|tile| tile.bitmap_damage.is_none()));
        tiles.ensure_tile(0, 0);
        assert_eq!(tiles.tiles[&(0, 0)].pixmap.width(), 1024);
        assert!(tiles.tiles[&(0, 0)].dirty);
    }

    #[test]
    fn retained_tile_region_clear_is_aligned_bounded_and_keeps_allocation() {
        for scale in [1.0, 2.0] {
            for damage in [
                Rect::new(10.25, 20.75, 3.5, 2.0),
                Rect::new(-5.25, 510.25, 20.5, 10.0),
            ] {
                let side = (TILE_SIZE * scale) as u32;
                let mut tile = RasterTile {
                    tile_x: 1,
                    tile_y: 2,
                    pixmap: tiny_skia::Pixmap::new(side, side).unwrap(),
                    dirty: true,
                    bitmap_damage: None,
                };
                tile.pixmap
                    .fill(tiny_skia::Color::from_rgba8(20, 40, 80, 150));
                let before = tile.pixmap.clone();
                let address = tile.pixmap.data().as_ptr() as usize;
                let left = (damage.x * scale).floor().clamp(0.0, side as f32) as u32;
                let top = (damage.y * scale).floor().clamp(0.0, side as f32) as u32;
                let right = (damage.right() * scale).ceil().clamp(0.0, side as f32) as u32;
                let bottom = (damage.bottom() * scale).ceil().clamp(0.0, side as f32) as u32;
                let doc_damage = Rect::new(
                    damage.x + TILE_SIZE,
                    damage.y + TILE_SIZE * 2.0,
                    damage.w,
                    damage.h,
                );
                let mut calls = 0;
                assert!(refresh_retained_tile_region(
                    &mut tile,
                    doc_damage,
                    scale,
                    tiny_skia::Color::TRANSPARENT,
                    |pixels, ox, oy, clip| {
                        calls += 1;
                        assert_eq!((ox, oy), (TILE_SIZE, TILE_SIZE * 2.0));
                        assert_eq!(pixels.data().as_ptr() as usize, address);
                        assert_eq!((pixels.width(), pixels.height()), (side, side));
                        assert_eq!(
                            (
                                clip.x * scale,
                                clip.y * scale,
                                clip.right() * scale,
                                clip.bottom() * scale
                            ),
                            (left as f32, top as f32, right as f32, bottom as f32)
                        );
                        for y in 0..side {
                            for x in 0..side {
                                let offset = ((y * side + x) * 4) as usize;
                                let actual = &pixels.data()[offset..offset + 4];
                                if x >= left && x < right && y >= top && y < bottom {
                                    assert_eq!(actual, &[0; 4]);
                                } else {
                                    assert_eq!(actual, &before.data()[offset..offset + 4]);
                                }
                            }
                        }
                    }
                ));
                assert_eq!(calls, 1);
                assert!(tile.dirty, "batch completion remains caller-owned");
            }
        }
    }

    #[test]
    fn retained_tile_region_rejection_does_not_mutate_or_call_painter() {
        let mut tile = RasterTile {
            tile_x: 0,
            tile_y: 0,
            pixmap: tiny_skia::Pixmap::new(512, 512).unwrap(),
            dirty: false,
            bitmap_damage: None,
        };
        tile.pixmap.fill(tiny_skia::Color::WHITE);
        let before = tile.pixmap.clone();
        let normal = Rect::new(10.0, 10.0, 4.0, 4.0);
        for (damage, scale) in [
            (normal, 0.0),
            (normal, -1.0),
            (normal, f32::NAN),
            (normal, f32::INFINITY),
            (normal, f32::MAX),
            (normal, 2.0),
            (Rect::new(f32::NAN, 0.0, 4.0, 4.0), 1.0),
            (Rect::new(0.0, 0.0, f32::INFINITY, 4.0), 1.0),
            (Rect::new(f32::MAX, 0.0, f32::MAX, 4.0), 1.0),
            (Rect::new(0.0, 0.0, 0.0, 4.0), 1.0),
            (Rect::new(0.0, 0.0, 4.0, -1.0), 1.0),
            (Rect::new(512.0, 0.0, 4.0, 4.0), 1.0),
        ] {
            assert!(!refresh_retained_tile_region(
                &mut tile,
                damage,
                scale,
                tiny_skia::Color::TRANSPARENT,
                |_, _, _, _| panic!("rejected damage called painter")
            ));
            assert!(tile.pixmap.data() == before.data());
            assert!(!tile.dirty);
        }
    }

    #[test]
    fn retained_tile_region_updates_match_full_repaint_with_opacity_mask_and_transparency() {
        use super::super::display_list::{DisplayList, ImageRef, PaintCmd};
        use crate::types::Color;
        fn scene(state: usize) -> DisplayList {
            let fill = |rect, color| PaintCmd::FillRect {
                rect,
                color,
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            };
            let mut list = DisplayList::new();
            list.push(fill(
                Rect::new(0.0, 0.0, 512.0, 512.0),
                Color::rgba(30, 60, 90, 155),
            ));
            list.push(fill(
                Rect::new(200.25, 100.5, 40.0, 30.0),
                Color::rgba(90, 40, 140, 190),
            ));
            if state != 0 {
                let rect = if state == 2 {
                    Rect::new(20.5, 20.0, 18.5, 16.5)
                } else {
                    Rect::new(14.25, 17.75, 18.5, 16.5)
                };
                let rgba: Vec<u8> = (0..64)
                    .flat_map(|index| {
                        let alpha = [0, 80, 160, 255][index % 4];
                        [alpha; 4]
                    })
                    .collect();
                list.commands.extend([
                    PaintCmd::PushOpacity { alpha: 0.65 },
                    PaintCmd::PushClip {
                        rect,
                        radius: [3.0; 4],
                        radius_y: [2.0; 4],
                    },
                    PaintCmd::PushMask {
                        rect,
                        no_clip: false,
                        origin: rect,
                        tile: rect,
                        data: ImageRef::Owned(rgba, 8, 8),
                        luminance: false,
                        repeat_x_mode: 0,
                        repeat_y_mode: 0,
                    },
                    PaintCmd::PushOpacity { alpha: 0.55 },
                    fill(
                        rect,
                        if state == 2 {
                            Color::rgba(180, 60, 20, 130)
                        } else {
                            Color::rgba(30, 160, 80, 230)
                        },
                    ),
                    PaintCmd::PopOpacity,
                    PaintCmd::PopMask,
                    PaintCmd::PopClip,
                    PaintCmd::PopOpacity,
                ]);
            }
            list
        }
        let mut fonts = webcanvas::fonts::bootstrap_font_system();
        let mut swash = cosmic_text::SwashCache::new();
        for scale in [1.0, 2.0] {
            for (tx, ty) in [(0, 0), (1, 2), (-1, 0)] {
                let side = (TILE_SIZE * scale) as u32;
                let mut tile = RasterTile {
                    tile_x: tx,
                    tile_y: ty,
                    pixmap: tiny_skia::Pixmap::new(side, side).unwrap(),
                    dirty: true,
                    bitmap_damage: None,
                };
                super::super::display_list_replay::replay(&scene(0), &mut tile.pixmap, scale);
                let local = Rect::new(12.25, 15.5, 30.5, 24.75);
                let damage = Rect::new(
                    tx as f32 * TILE_SIZE + local.x,
                    ty as f32 * TILE_SIZE + local.y,
                    local.w,
                    local.h,
                );
                for state in [1, 2, 0, 1, 0] {
                    let list = scene(state);
                    let before = tile.pixmap.clone();
                    let mut expected = tiny_skia::Pixmap::new(side, side).unwrap();
                    super::super::display_list_replay::replay(&list, &mut expected, scale);
                    // This fixture's commands are tile-local; the supplied
                    // origin is validated separately, without a cropped shader.
                    assert!(refresh_retained_tile_region(
                        &mut tile,
                        damage,
                        scale,
                        tiny_skia::Color::TRANSPARENT,
                        |pixels, ox, oy, clip| {
                            assert_eq!((ox, oy), (tx as f32 * TILE_SIZE, ty as f32 * TILE_SIZE));
                            super::super::display_list_replay::replay_fixed_region_with_original_coordinates(
                            &list, pixels, scale, &mut fonts, &mut swash, clip);
                        }
                    ));
                    assert!(
                        tile.pixmap.data() == expected.data(),
                        "regional/full parity DPR={scale}, tile=({tx},{ty}), state={state}"
                    );
                    assert!(
                        tile.pixmap.data() != before.data(),
                        "update must change real pixels"
                    );
                    let left = (local.x * scale).floor() as u32;
                    let top = (local.y * scale).floor() as u32;
                    let right = (local.right() * scale).ceil() as u32;
                    let bottom = (local.bottom() * scale).ceil() as u32;
                    let stride = side as usize * 4;
                    for (y, (actual, old)) in tile
                        .pixmap
                        .data()
                        .chunks_exact(stride)
                        .zip(before.data().chunks_exact(stride))
                        .enumerate()
                    {
                        if y < top as usize || y >= bottom as usize {
                            assert_eq!(actual, old, "outside row changed");
                        } else {
                            assert_eq!(
                                &actual[..left as usize * 4],
                                &old[..left as usize * 4],
                                "outside left bytes changed"
                            );
                            assert_eq!(
                                &actual[right as usize * 4..],
                                &old[right as usize * 4..],
                                "outside right bytes changed"
                            );
                        }
                    }
                }
            }
        }
    }

    fn transparency_scans() -> usize {
        TRANSPARENCY_SCANS.with(|count| count.replace(0))
    }

    fn has_hint(tiles: &TileManager, key: (i32, i32)) -> bool {
        NONEMPTY_HINTS.with(|hints| {
            hints
                .borrow()
                .contains(&(tiles.tiles[&key].pixmap.data().as_ptr() as usize))
        })
    }

    fn classified_tile(scale: f32, color: tiny_skia::Color) -> TileManager {
        let mut tiles = TileManager::new();
        tiles.doc_width = 2048.0;
        tiles.doc_height = 2048.0;
        tiles.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), scale);
        tiles.ensure_tile(0, 0);
        tiles.tiles.get_mut(&(0, 0)).unwrap().pixmap.fill(color);
        tiles.mark_clean(0, 0);
        tiles
    }

    #[test]
    fn tile_manager_keeps_hashmap_and_struct_literal_public_api() {
        let mut tiles = TileManager {
            tiles: HashMap::new(),
            viewport: Rect::default(),
            scale: 1.0,
            doc_width: 0.0,
            doc_height: 0.0,
            generation: 0,
        };
        tiles.tiles = HashMap::new();
        let TileManager {
            tiles: owned,
            viewport: _,
            scale: _,
            doc_width: _,
            doc_height: _,
            generation: _,
        } = tiles;
        let _: HashMap<(i32, i32), RasterTile> = owned;
    }

    #[test]
    #[ignore = "release-only alternating original/nonempty-hint component benchmark"]
    fn benchmark_tile_transparency_hint_tradeoffs() {
        use std::{
            hint::black_box,
            time::{Duration, Instant},
        };
        assert!(
            !cfg!(debug_assertions),
            "run the existing release test target"
        );
        assert!(
            !crate::profile::is_enabled(),
            "keep command profiling disabled for this component benchmark"
        );

        fn classify<const HINTS: bool>(tiles: &TileManager) {
            for _ in 0..64 {
                for tile in tiles.tiles.values() {
                    let pixels = black_box(&tile.pixmap);
                    black_box(if HINTS {
                        tile_needs_composition::<false>(pixels)
                    } else {
                        !tile_is_transparent_impl::<false>(pixels)
                    });
                }
            }
        }

        fn compose<const HINTS: bool>(
            tiles: &TileManager,
            output: &mut tiny_skia::Pixmap,
            scale: f32,
        ) {
            for frame in 0..8 {
                let scroll = frame as f32 * 0.75;
                tiles.composite_over_impl::<HINTS, false>(
                    black_box(&mut *output),
                    scroll,
                    scroll,
                    scale,
                );
                black_box(output.data());
            }
        }

        fn median(samples: &mut [Duration]) -> Duration {
            samples.sort_unstable();
            samples[samples.len() / 2]
        }

        for scale in [1.0, 2.0] {
            // Kind 0: empty; 1: opaque; 2: ink only in the final pixel.
            for (name, kinds) in [
                ("opaque", [1; 6]),
                ("transparent", [0; 6]),
                ("sparse", [2; 6]),
                ("mixed", [1, 1, 1, 0, 0, 2]),
            ] {
                NONEMPTY_HINTS.with(|hints| hints.borrow_mut().clear());
                let mut tiles = TileManager::new();
                tiles.update_viewport(Rect::new(0.0, 0.0, 1536.0, 1024.0), scale);
                for (index, kind) in kinds.into_iter().enumerate() {
                    let key = ((index % 3) as i32, (index / 3) as i32);
                    tiles.ensure_tile(key.0, key.1);
                    let tile = tiles.tiles.get_mut(&key).unwrap();
                    if kind == 1 {
                        tile.pixmap.fill(tiny_skia::Color::BLACK);
                    }
                    if kind == 2 {
                        *tile.pixmap.pixels_mut().last_mut().unwrap() =
                            tiny_skia::PremultipliedColorU8::from_rgba(40, 80, 120, 255).unwrap();
                    }
                    tile.dirty = false;
                    remember_nonempty_impl::<false>(&tile.pixmap);
                }
                let mut original =
                    tiny_skia::Pixmap::new((1536.0 * scale) as u32, (1024.0 * scale) as u32)
                        .unwrap();
                original.fill(tiny_skia::Color::from_rgba8(180, 50, 90, 200));
                let mut candidate = original.clone();
                compose::<false>(&tiles, &mut original, scale);
                compose::<true>(&tiles, &mut candidate, scale);
                assert!(
                    original.data() == candidate.data(),
                    "benchmark parity prerequisite: {name}, scale={scale}"
                );

                let mut classification = [Vec::new(), Vec::new()];
                let mut composition = [Vec::new(), Vec::new()];
                let mut cold = Vec::new();
                for round in 0..8 {
                    for path in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                        let started = Instant::now();
                        if path == 0 {
                            classify::<false>(&tiles);
                        } else {
                            classify::<true>(&tiles);
                        }
                        let elapsed = started.elapsed();
                        if round > 0 {
                            classification[path].push(elapsed);
                        }
                        let started = Instant::now();
                        if path == 0 {
                            compose::<false>(&tiles, &mut original, scale);
                        } else {
                            compose::<true>(&tiles, &mut candidate, scale);
                        }
                        let elapsed = started.elapsed();
                        if round > 0 {
                            composition[path].push(elapsed);
                        }
                    }
                    assert!(original.data() == candidate.data());
                    let started = Instant::now();
                    for _ in 0..64 {
                        NONEMPTY_HINTS.with(|hints| hints.borrow_mut().clear());
                        for tile in tiles.tiles.values() {
                            remember_nonempty_impl::<false>(black_box(&tile.pixmap));
                        }
                    }
                    let elapsed = started.elapsed();
                    if round > 0 {
                        cold.push(elapsed);
                    }
                }
                let original_classify = median(&mut classification[0]);
                let hinted_classify = median(&mut classification[1]);
                let original_compose = median(&mut composition[0]);
                let hinted_compose = median(&mut composition[1]);
                let cold_hint = median(&mut cold);
                eprintln!(
                    "tiles={name} DPR={scale}: classify/64 original={original_classify:?} hinted={hinted_classify:?} ratio={:.3}; compose/8 original={original_compose:?} hinted={hinted_compose:?} ratio={:.3}; cold hint classify/64={cold_hint:?}; no scan counters, no presentation/FPS measurement",
                    original_classify.as_secs_f64() / hinted_classify.as_secs_f64(),
                    original_compose.as_secs_f64() / hinted_compose.as_secs_f64()
                );
            }
        }
        NONEMPTY_HINTS.with(|hints| hints.borrow_mut().clear());
    }

    #[test]
    fn sparse_nonempty_tiles_bypass_repeated_whole_buffer_classification() {
        for scale in [1.0, 2.0] {
            let mut tiles = classified_tile(scale, tiny_skia::Color::TRANSPARENT);
            let tile = tiles.tiles.get_mut(&(0, 0)).unwrap();
            *tile.pixmap.pixels_mut().last_mut().unwrap() =
                tiny_skia::PremultipliedColorU8::from_rgba(40, 80, 120, 255).unwrap();
            transparency_scans();
            tiles.mark_clean(0, 0);
            assert_eq!(transparency_scans(), 1);
            let side = (512.0 * scale) as u32;
            let mut actual = tiny_skia::Pixmap::new(side, side).unwrap();
            let mut expected = actual.clone();
            let mut cached_scans = 0;
            let mut reference_scans = 0;
            for _ in 0..32 {
                actual.fill(tiny_skia::Color::WHITE);
                expected.fill(tiny_skia::Color::WHITE);
                tiles.composite_over_impl::<true, true>(&mut actual, 0.0, 0.0, scale);
                cached_scans += transparency_scans();
                forget_nonempty(&tiles.tiles[&(0, 0)].pixmap);
                tiles.composite_over_impl::<true, true>(&mut expected, 0.0, 0.0, scale);
                reference_scans += transparency_scans();
                assert!(actual.data() == expected.data());
                assert_ne!(
                    &actual.data()[actual.data().len() - 4..],
                    &[255; 4],
                    "last-pixel ink must be painted"
                );
                tiles.mark_clean(0, 0);
                transparency_scans();
            }
            assert_eq!(
                (cached_scans, reference_scans),
                (0, 32),
                "count only composition classification, not rasterization or presentation"
            );
        }
    }

    #[test]
    fn nonempty_hints_are_bounded_and_stale_hints_only_draw_current_pixels() {
        NONEMPTY_HINTS.with(|hints| hints.borrow_mut().clear());
        let mut live = Vec::new();
        for _ in 0..MAX_NONEMPTY_HINTS + 1 {
            let mut pixels = tiny_skia::Pixmap::new(1, 1).unwrap();
            pixels.fill(tiny_skia::Color::BLACK);
            remember_nonempty(&pixels);
            live.push(pixels);
            assert!(NONEMPTY_HINTS.with(|hints| hints.borrow().len()) <= MAX_NONEMPTY_HINTS);
        }
        // Simulate an address-reused hint without relying on allocator behavior.
        let tiles = classified_tile(1.0, tiny_skia::Color::TRANSPARENT);
        let key = tiles.tiles[&(0, 0)].pixmap.data().as_ptr() as usize;
        NONEMPTY_HINTS.with(|hints| {
            hints.borrow_mut().insert(key);
        });
        let mut actual = tiny_skia::Pixmap::new(32, 32).unwrap();
        actual.fill(tiny_skia::Color::from_rgba8(50, 80, 120, 180));
        let expected = actual.clone();
        transparency_scans();
        tiles.composite_over_impl::<true, true>(&mut actual, 0.0, 0.0, 1.0);
        assert_eq!(transparency_scans(), 0);
        assert!(
            actual.data() == expected.data(),
            "stale hints must not supply stale pixels"
        );
        NONEMPTY_HINTS.with(|hints| hints.borrow_mut().clear());
    }

    #[test]
    fn repeated_tile_composition_reuses_transparency_and_matches_scanned_pixels() {
        for scale in [1.0, 2.0] {
            for color in [
                tiny_skia::Color::TRANSPARENT,
                tiny_skia::Color::from_rgba8(40, 80, 120, 255),
                tiny_skia::Color::from_rgba8(40, 80, 120, 100),
            ] {
                transparency_scans();
                let cached = classified_tile(scale, color);
                assert_eq!(transparency_scans(), 1, "classify once at mark_clean");
                let scanned = classified_tile(scale, color);
                forget_nonempty(&scanned.tiles[&(0, 0)].pixmap);
                transparency_scans();
                let mut expected = tiny_skia::Pixmap::new(192, 128).unwrap();
                let mut actual = expected.clone();
                for frame in 0..32 {
                    let background = tiny_skia::Color::from_rgba8(180, 50, 90, 200);
                    expected.fill(background);
                    actual.fill(background);
                    let scroll = frame as f32 * 0.75;
                    cached.composite_over_impl::<true, true>(&mut actual, scroll, scroll, scale);
                    assert_eq!(
                        transparency_scans(),
                        usize::from(color == tiny_skia::Color::TRANSPARENT),
                        "nonempty hints bypass scans; empty tiles must still scan"
                    );
                    scanned.composite_over_impl::<true, true>(&mut expected, scroll, scroll, scale);
                    assert_eq!(
                        transparency_scans(),
                        1,
                        "reference scans once per composition"
                    );
                    assert!(
                        actual.data() == expected.data(),
                        "composition parity scale={scale}, frame={frame}"
                    );
                }
            }
        }
    }

    #[test]
    fn public_tile_mutation_preserves_pixels_even_without_dirty_or_mark_clean() {
        let mutations: [fn(&mut HashMap<(i32, i32), RasterTile>); 6] = [
            |tiles| {
                tiles
                    .get_mut(&(0, 0))
                    .unwrap()
                    .pixmap
                    .fill(tiny_skia::Color::WHITE)
            },
            |tiles| {
                tiles
                    .values_mut()
                    .next()
                    .unwrap()
                    .pixmap
                    .fill(tiny_skia::Color::WHITE)
            },
            |tiles| {
                tiles
                    .iter_mut()
                    .next()
                    .unwrap()
                    .1
                    .pixmap
                    .fill(tiny_skia::Color::WHITE)
            },
            |tiles| {
                let raw: &mut HashMap<(i32, i32), RasterTile> = tiles;
                raw.get_mut(&(0, 0))
                    .unwrap()
                    .pixmap
                    .fill(tiny_skia::Color::WHITE);
            },
            |tiles| {
                for (_, tile) in tiles {
                    tile.pixmap.fill(tiny_skia::Color::WHITE);
                }
            },
            |tiles| {
                tiles.entry((0, 0)).and_modify(|tile| {
                    tile.pixmap = tiny_skia::Pixmap::new(512, 512).unwrap();
                    tile.pixmap.fill(tiny_skia::Color::WHITE);
                });
            },
        ];
        for mutate in mutations {
            for initial in [tiny_skia::Color::TRANSPARENT, tiny_skia::Color::BLACK] {
                let mut tiles = classified_tile(1.0, initial);
                mutate(&mut tiles.tiles);
                assert!(!tiles.tiles[&(0, 0)].dirty);
                transparency_scans();
                let mut actual = tiny_skia::Pixmap::new(32, 32).unwrap();
                tiles.composite_over_impl::<true, true>(&mut actual, 0.0, 0.0, 1.0);
                assert!(transparency_scans() <= 1);
                let mut expected = actual.clone();
                expected.fill(tiny_skia::Color::WHITE);
                assert!(
                    actual.data() == expected.data(),
                    "a formerly empty tile must not be skipped"
                );
                tiles
                    .tiles
                    .get_mut(&(0, 0))
                    .unwrap()
                    .pixmap
                    .fill(tiny_skia::Color::TRANSPARENT);
                tiles.composite_over_impl::<true, true>(&mut actual, 0.0, 0.0, 1.0);
                assert!(
                    actual.data() == expected.data(),
                    "cleared pixels must preserve the destination"
                );
            }
        }
    }

    #[test]
    fn tile_transparency_invalidation_reclassification_and_eviction() {
        let mut tiles = classified_tile(1.0, tiny_skia::Color::BLACK);
        tiles.ensure_tile(1, 0);
        tiles
            .tiles
            .get_mut(&(1, 0))
            .unwrap()
            .pixmap
            .fill(tiny_skia::Color::BLACK);
        tiles.mark_clean(1, 0);
        assert!(has_hint(&tiles, (0, 0)) && has_hint(&tiles, (1, 0)));
        assert!(!tiles.ensure_tile(0, 0));
        assert!(
            has_hint(&tiles, (0, 0)),
            "unchanged ensure must retain metadata"
        );
        tiles.invalidate_rect(&Rect::new(20.0, 20.0, 10.0, 10.0));
        assert!(!has_hint(&tiles, (0, 0)));
        assert!(has_hint(&tiles, (1, 0)));
        tiles
            .tiles
            .get_mut(&(0, 0))
            .unwrap()
            .pixmap
            .fill(tiny_skia::Color::BLACK);
        assert!(
            has_hint(&tiles, (1, 0)),
            "a pixel write must retain other tile metadata"
        );
        tiles.mark_clean(0, 0);
        assert!(has_hint(&tiles, (0, 0)));
        tiles.invalidate_all();
        assert!(!has_hint(&tiles, (0, 0)) && !has_hint(&tiles, (1, 0)));
        tiles.mark_clean(0, 0);
        tiles.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 2.0);
        assert!(tiles.ensure_tile(0, 0));
        assert!(!has_hint(&tiles, (0, 0)));
        tiles.mark_clean(0, 0);
        assert!(
            !has_hint(&tiles, (0, 0)),
            "empty results must never be trusted"
        );
        tiles.ensure_tile(15, 15);
        tiles
            .tiles
            .get_mut(&(15, 15))
            .unwrap()
            .pixmap
            .fill(tiny_skia::Color::BLACK);
        tiles.mark_clean(15, 15);
        let distant_key = tiles.tiles[&(15, 15)].pixmap.data().as_ptr() as usize;
        tiles.evict_distant();
        assert!(!NONEMPTY_HINTS.with(|hints| hints.borrow().contains(&distant_key)));
    }

    #[test]
    fn externally_cleaned_tiles_use_scan_fallback() {
        let mut tiles = TileManager::new();
        tiles.ensure_tile(0, 0);
        let tile = tiles.tiles.get_mut(&(0, 0)).unwrap();
        tile.pixmap.fill(tiny_skia::Color::WHITE);
        tile.dirty = false;
        forget_nonempty(&tile.pixmap);
        transparency_scans();
        let mut actual = tiny_skia::Pixmap::new(16, 16).unwrap();
        tiles.composite_over_impl::<true, true>(&mut actual, 0.0, 0.0, 1.0);
        assert_eq!(transparency_scans(), 1);
        assert!(actual.data().iter().all(|&channel| channel == 255));
    }

    #[test]
    fn tile_manager_basic() {
        let mut tm = TileManager::new();
        tm.doc_width = 2000.0;
        tm.doc_height = 5000.0;
        let needed = tm.update_viewport(Rect::new(0.0, 0.0, 800.0, 600.0), 1.0);
        assert_eq!(needed, vec![(0, 0), (1, 0), (0, 1), (1, 1)]);
    }

    #[test]
    fn viewport_edge_does_not_rasterize_an_offscreen_tile() {
        let mut tm = TileManager::new();
        tm.doc_width = 2048.0;
        tm.doc_height = 2048.0;
        assert_eq!(
            tm.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 1.0),
            vec![(0, 0)]
        );
        assert_eq!(
            tm.update_viewport(Rect::new(0.0, 500.0, 512.0, 512.0), 1.0),
            vec![(0, 0), (0, 1)]
        );
    }

    #[test]
    fn tile_invalidation() {
        let mut tm = TileManager::new();
        tm.doc_width = 2000.0;
        tm.doc_height = 2000.0;
        tm.ensure_tile(0, 0);
        tm.mark_clean(0, 0);
        assert!(!tm.tiles[&(0, 0)].dirty);

        tm.invalidate_rect(&Rect::new(100.0, 100.0, 50.0, 50.0));
        assert!(tm.tiles[&(0, 0)].dirty);
    }

    #[test]
    fn tile_eviction() {
        let mut tm = TileManager::new();
        tm.doc_width = 10000.0;
        tm.doc_height = 10000.0;
        tm.viewport = Rect::new(0.0, 0.0, 800.0, 600.0);

        // Create tiles far away
        tm.ensure_tile(0, 0);
        tm.ensure_tile(15, 15); // very far from viewport
        assert_eq!(tm.tile_count(), 2);

        tm.evict_distant();
        assert!(tm.tile_count() < 2, "distant tile should be evicted");
    }

    #[test]
    fn eviction_keeps_a_visible_tile_in_a_small_viewport() {
        let mut tm = TileManager::new();
        tm.doc_width = 50.0;
        tm.doc_height = 50.0;
        tm.update_viewport(Rect::new(0.0, 0.0, 50.0, 50.0), 1.0);
        tm.ensure_tile(0, 0);
        tm.mark_clean(0, 0);
        tm.evict_distant();
        assert!(tm.tiles.contains_key(&(0, 0)));
    }

    #[test]
    fn cached_tile_reallocates_when_scale_changes() {
        let mut tiles = TileManager::new();
        tiles.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 1.0);
        assert!(tiles.ensure_tile(0, 0));
        tiles.mark_clean(0, 0);
        assert!(!tiles.ensure_tile(0, 0));

        tiles.update_viewport(Rect::new(0.0, 0.0, 512.0, 512.0), 2.0);
        assert!(tiles.ensure_tile(0, 0));
        assert_eq!(tiles.tiles[&(0, 0)].pixmap.width(), 1024);
    }

    #[test]
    fn paint_invalidation_only_dirties_intersecting_tiles() {
        let mut tiles = TileManager::new();
        tiles.update_viewport(Rect::new(0.0, 0.0, 1024.0, 512.0), 1.0);
        tiles.ensure_tile(0, 0);
        tiles.ensure_tile(1, 0);
        tiles.mark_clean(0, 0);
        tiles.mark_clean(1, 0);
        tiles.invalidate_rect(&Rect::new(20.0, 20.0, 30.0, 30.0));
        assert!(tiles.tiles[&(0, 0)].dirty);
        assert!(!tiles.tiles[&(1, 0)].dirty);
    }
}
