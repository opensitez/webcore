//! Compositor Layer Tree — separates painting from compositing.
//!
//! Elements with transform, opacity, position:fixed, overflow:scroll, or
//! will-change get their own compositing layer. The compositor handles:
//! - Scroll: update layer offset, composite (no repaint)
//! - Transform: update layer transform, composite (no repaint)
//! - Opacity: update layer opacity, composite (no repaint)
//!
//! This means scrolling is always instant — we just move pre-rasterized
//! tiles around. Only content changes trigger rasterization.

use crate::renderer::raster_guard::CheckedInvert;
use super::display_list::{DisplayList, PaintCmd};
use super::tiles::TileManager;
use crate::types::{Rect, WebCore};

const GROUP_RASTER_BYTES: usize = 16 * 1024 * 1024;
const GROUP_RASTER_ENTRIES: usize = 8;

#[derive(Clone)]
pub(super) struct GroupRasterContext {
    pub geometry: [u32; 16],
    pub damage: Option<[u32; 4]>,
    pub fonts: Option<(crate::layout::inline_layout::FontCacheScope, u64)>,
    pub clip: Option<std::sync::Arc<tiny_skia::Mask>>,
}

impl PartialEq for GroupRasterContext {
    fn eq(&self, other: &Self) -> bool {
        self.geometry == other.geometry && self.damage == other.damage && self.fonts == other.fonts
            && group_raster_clips_equal(&self.clip, &other.clip)
    }
}

fn group_raster_clips_equal(a: &Option<std::sync::Arc<tiny_skia::Mask>>,
    b: &Option<std::sync::Arc<tiny_skia::Mask>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b)
            || (a.width() == b.width() && a.height() == b.height() && a.data() == b.data()),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupRasterMiss {
    Context { geometry: bool, damage: bool, clip: bool, fonts: bool },
    Commands,
    NoExactResident,
}

impl GroupRasterMiss {
    fn record(self) {
        use crate::profile::{Phase, record_count};
        match self {
            Self::Context { geometry, damage, clip, fonts } => {
                record_count(Phase::GroupRasterMissContext, 1);
                for (changed, phase) in [(geometry, Phase::GroupRasterMissGeometry),
                    (damage, Phase::GroupRasterMissDamage), (clip, Phase::GroupRasterMissClip),
                    (fonts, Phase::GroupRasterMissFonts)] {
                    if changed { record_count(phase, 1); }
                }
            }
            Self::Commands => record_count(Phase::GroupRasterMissCommands, 1),
            Self::NoExactResident => record_count(Phase::GroupRasterMissNoExactResident, 1),
        }
    }
}

#[derive(Clone)]
pub(super) struct GroupRaster {
    pub surface: accelerate::RgbaSurface,
    pub origin: (i32, i32),
    pub bounds: Option<Rect>,
    pub region: Option<tiny_skia::IntRect>,
    pub has_content: bool,
}

struct GroupRasterEntry {
    replacement: Option<(u32, usize)>,
    context: GroupRasterContext,
    commands: Vec<PaintCmd>,
    raster: GroupRaster,
    bytes: usize,
}

/// Pictures and replay opacity groups share one bounded, exact-input raster store.
#[derive(Default)]
pub(super) struct GroupRasterCache {
    entries: Vec<GroupRasterEntry>,
    bytes: usize,
    #[cfg(test)]
    pub hits: usize,
    #[cfg(test)]
    pub admissions: usize,
}

impl GroupRasterCache {
    // Diagnostic attribution only: never used as a cache-validity proof.
    fn classify_miss(&self, context: &GroupRasterContext, commands: &[PaintCmd]) -> GroupRasterMiss {
        if let Some(entry) = self.entries.iter().rev().find(|entry| entry.commands == commands) {
            return GroupRasterMiss::Context {
                geometry: entry.context.geometry != context.geometry,
                damage: entry.context.damage != context.damage,
                clip: !group_raster_clips_equal(&entry.context.clip, &context.clip),
                fonts: entry.context.fonts != context.fonts,
            };
        }
        if self.entries.iter().any(|entry| entry.context == *context) {
            GroupRasterMiss::Commands
        } else { GroupRasterMiss::NoExactResident }
    }

    #[cfg(test)]
    pub fn region_storage_bytes(&self) -> usize {
        self.entries.iter().map(|entry| {
            let region = entry.raster.region.expect("opacity entry has a completed region");
            assert_eq!(entry.raster.origin, (region.x(), region.y()));
            assert_eq!(entry.raster.surface.dimensions(), (region.width(), region.height()));
            let bytes = region.width() as usize * region.height() as usize * 4;
            assert_eq!(entry.raster.surface.pixels().len(), bytes);
            bytes
        }).sum()
    }

    pub fn memory_bytes_excluding(&self, picture: Option<&RetainedIsolatedPicture>) -> usize {
        let shared_picture = picture.map_or(0, |picture| self.entries.iter()
            .find(|entry| entry.raster.surface.pixels().as_ptr() == picture.surface.pixels().as_ptr())
            .map_or(0, |entry| entry.raster.surface.pixels().len()));
        self.bytes.saturating_sub(shared_picture)
    }

    pub fn get(&mut self, context: &GroupRasterContext, commands: &[PaintCmd]) -> Option<GroupRaster> {
        let Some(index) = self.entries.iter().position(|entry|
            entry.context == *context && entry.commands == commands) else {
            if crate::profile::group_raster_diagnostics_enabled() {
                self.classify_miss(context, commands).record();
            }
            return None;
        };
        let entry = self.entries.remove(index);
        let raster = entry.raster.clone();
        self.entries.push(entry);
        #[cfg(test)]
        { self.hits += 1; }
        Some(raster)
    }

    pub fn admission_bytes(context: &GroupRasterContext, commands: &[PaintCmd], pixels: usize) -> Option<usize> {
        let bytes = super::display_list::DisplayListMemoryEstimate::for_commands(commands)
            .total_bytes().saturating_add(pixels)
            .saturating_add(context.clip.as_ref().map_or(0, |mask| mask.data().len()))
            .saturating_add(std::mem::size_of::<GroupRasterEntry>());
        (bytes <= GROUP_RASTER_BYTES && commands.len() <= 512).then_some(bytes)
    }

    pub fn insert(&mut self, context: GroupRasterContext, commands: &[PaintCmd], raster: GroupRaster) {
        self.insert_for_owner(context, commands, raster, None);
    }

    pub fn insert_for_owner(&mut self, context: GroupRasterContext, commands: &[PaintCmd],
        raster: GroupRaster, replacement: Option<(u32, usize)>) {
        let Some(bytes) = Self::admission_bytes(&context, commands, raster.surface.pixels().len()) else { return };
        // Identity only discards obsolete versions after successful admission.
        // Lookup still authenticates every context field and exact command.
        while let Some(index) = self.entries.iter().position(|entry|
            entry.context == context && (entry.commands == commands
                || (replacement.is_some() && entry.replacement == replacement))) {
            self.bytes -= self.entries.remove(index).bytes;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= GROUP_RASTER_ENTRIES || self.bytes.saturating_add(bytes) > GROUP_RASTER_BYTES) {
            let evicted = self.entries.remove(0).bytes;
            self.bytes -= evicted;
            if crate::profile::group_raster_diagnostics_enabled() {
                crate::profile::record_count(crate::profile::Phase::GroupRasterEvictions, 1);
                crate::profile::record_count(crate::profile::Phase::GroupRasterEvictedBytes, evicted as u64);
            }
        }
        self.bytes += bytes;
        self.entries.push(GroupRasterEntry { replacement, context, commands: commands.to_vec(), raster, bytes });
        #[cfg(test)]
        { self.admissions += 1; }
    }
}

type SharedGroupRasterCache = std::sync::Arc<std::sync::Mutex<GroupRasterCache>>;

thread_local! {
    static GROUP_RASTER_OWNER: std::cell::RefCell<Option<SharedGroupRasterCache>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) struct GroupRasterScope(Option<SharedGroupRasterCache>);

impl GroupRasterScope {
    pub fn enter(cache: SharedGroupRasterCache) -> Self {
        let cache = crate::profile::group_raster_cache_enabled().then_some(cache);
        Self(GROUP_RASTER_OWNER.with(|owner| owner.replace(cache)))
    }
}

impl Drop for GroupRasterScope {
    fn drop(&mut self) {
        GROUP_RASTER_OWNER.with(|owner| owner.replace(self.0.take()));
    }
}

pub(super) fn group_raster_owner() -> Option<SharedGroupRasterCache> {
    GROUP_RASTER_OWNER.with(|owner| owner.borrow().clone())
}

#[cfg(test)]
thread_local! {
    pub(super) static GROUP_RASTER_FONT_SNAPSHOTS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

pub(super) fn group_raster_fonts(fonts: &cosmic_text::FontSystem)
    -> (crate::layout::inline_layout::FontCacheScope, u64) {
    #[cfg(test)]
    GROUP_RASTER_FONT_SNAPSHOTS.with(|calls| calls.set(calls.get() + 1));
    (crate::layout::inline_layout::font_paint_cache_scope(fonts),
        webcanvas::fonts::font_resource_signature(fonts))
}

#[cfg(test)]
mod retained_group_raster_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn context(domain: u32) -> GroupRasterContext {
        let mut geometry = [0; 16];
        geometry[0] = domain;
        GroupRasterContext { geometry, damage: None, fonts: None, clip: None }
    }

    fn draw() -> Vec<PaintCmd> {
        vec![PaintCmd::FillRect { rect: Rect::new(2.0, 3.0, 20.0, 20.0),
            color: crate::types::Color::rgb(20, 90, 180),
            radius: [0.0; 4], radius_y: [0.0; 4] }]
    }

    fn raster(width: u32, height: u32) -> GroupRaster {
        GroupRaster {
            origin: (0, 0),
            surface: accelerate::RgbaSurface::new(Arc::new(vec![0; width as usize * height as usize * 4]),
                width, height).unwrap(),
            bounds: None, region: None, has_content: true,
        }
    }

    #[test]
    fn group_raster_miss_diagnostics_classify_exact_resident_inputs_without_mutation() {
        let commands = draw();
        let base = context(0);
        let mut cache = GroupRasterCache::default();
        assert_eq!(cache.classify_miss(&base, &commands), GroupRasterMiss::NoExactResident);
        cache.insert(base.clone(), &commands, raster(4, 4));
        let ledger = (cache.bytes, cache.entries.len(), cache.hits, cache.admissions);

        let mut geometry = base.clone();
        geometry.geometry[3] = 2.0f32.to_bits();
        assert_eq!(cache.classify_miss(&geometry, &commands),
            GroupRasterMiss::Context { geometry: true, damage: false, clip: false, fonts: false });
        let mut damage = base.clone();
        damage.damage = Some([0, 0, 10.0f32.to_bits(), 20.0f32.to_bits()]);
        assert_eq!(cache.classify_miss(&damage, &commands),
            GroupRasterMiss::Context { geometry: false, damage: true, clip: false, fonts: false });
        let mut clip = base.clone();
        clip.clip = Some(Arc::new(tiny_skia::Mask::new(4, 4).unwrap()));
        assert_eq!(cache.classify_miss(&clip, &commands),
            GroupRasterMiss::Context { geometry: false, damage: false, clip: true, fonts: false });
        let mut fonts = base.clone();
        fonts.fonts = Some(group_raster_fonts(&crate::layout::inline_layout::cache_test_font_system(false)));
        assert_eq!(cache.classify_miss(&fonts, &commands),
            GroupRasterMiss::Context { geometry: false, damage: false, clip: false, fonts: true });
        geometry.damage = damage.damage;
        assert_eq!(cache.classify_miss(&geometry, &commands),
            GroupRasterMiss::Context { geometry: true, damage: true, clip: false, fonts: false });

        let mut changed_commands = commands.clone();
        if let PaintCmd::FillRect { color, .. } = &mut changed_commands[0] {
            *color = crate::types::Color::rgb(210, 20, 80);
        }
        assert_eq!(cache.classify_miss(&base, &changed_commands), GroupRasterMiss::Commands);
        assert_eq!(cache.classify_miss(&geometry, &changed_commands), GroupRasterMiss::NoExactResident);
        assert_eq!((cache.bytes, cache.entries.len(), cache.hits, cache.admissions), ledger);

        let mut distinct_clip = clip.clone();
        distinct_clip.clip = Some(Arc::new(tiny_skia::Mask::new(4, 4).unwrap()));
        assert!(clip == distinct_clip, "equal distinct masks remain exact-equal");
        let mut changed_mask = tiny_skia::Mask::new(4, 4).unwrap();
        changed_mask.data_mut()[0] = 255;
        distinct_clip.clip = Some(Arc::new(changed_mask));
        cache.insert(clip, &commands, raster(4, 4));
        assert_eq!(cache.classify_miss(&distinct_clip, &commands),
            GroupRasterMiss::Context { geometry: false, damage: false, clip: true, fonts: false });
    }

    #[test]
    fn retained_group_raster_budget_lru_commands_masks_and_oversize() {
        let commands = draw();
        let mut cache = GroupRasterCache::default();
        for id in 0..GROUP_RASTER_ENTRIES as u32 {
            cache.insert(context(id), &commands, raster(4, 4));
        }
        assert_eq!(cache.entries.len(), GROUP_RASTER_ENTRIES);
        assert!(cache.get(&context(0), &commands).is_some());
        cache.insert(context(8), &commands, raster(4, 4));
        assert!(cache.get(&context(1), &commands).is_none());
        assert!(cache.get(&context(0), &commands).is_some());
        assert_eq!(cache.bytes, cache.entries.iter().map(|entry| entry.bytes).sum::<usize>());

        let mut cache = GroupRasterCache::default();
        // Two six-MiB rasters fit; a third must evict the least recently used.
        for id in 0..2 {
            cache.insert(context(id), &commands, raster(1536, 1024));
        }
        assert!(cache.get(&context(0), &commands).is_some());
        cache.insert(context(2), &commands, raster(1536, 1024));
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.get(&context(1), &commands).is_none());
        assert!(cache.get(&context(0), &commands).is_some());
        assert!(cache.bytes <= GROUP_RASTER_BYTES);
        assert_eq!(cache.bytes, cache.entries.iter().map(|entry| entry.bytes).sum::<usize>());
        let bytes = cache.bytes;
        cache.insert(context(0), &commands, raster(1536, 1024));
        assert_eq!(cache.bytes, bytes);
        assert_eq!(cache.entries.len(), 2);
        assert!(GroupRasterCache::admission_bytes(&context(0), &commands, GROUP_RASTER_BYTES).is_none());
        assert!(GroupRasterCache::admission_bytes(&context(0), &vec![commands[0].clone(); 513], 64).is_none());
        let mut masked = context(0);
        masked.clip = Some(Arc::new(tiny_skia::Mask::new(16, 12).unwrap()));
        assert_eq!(GroupRasterCache::admission_bytes(&masked, &commands, 64).unwrap(),
            GroupRasterCache::admission_bytes(&context(0), &commands, 64).unwrap() + 192);
        let image_commands = [PaintCmd::Image { rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            data: super::super::display_list::ImageRef::Owned(vec![0; GROUP_RASTER_BYTES], 2048, 2048) }];
        assert!(GroupRasterCache::admission_bytes(&context(0), &image_commands, 64).is_none());
    }

    #[test]
    fn retained_group_raster_owner_replacement_preserves_stable_siblings_and_rejected_version() {
        let mut cache = GroupRasterCache::default();
        let ctx = context(0);
        let versions: Vec<_> = (0..32).map(|version| {
            let mut commands = draw();
            if let PaintCmd::FillRect { color, .. } = &mut commands[0] {
                *color = crate::types::Color::rgb(version, 90, 180);
            }
            commands
        }).collect();
        for owner in 0..7 {
            cache.insert_for_owner(ctx.clone(), &versions[owner], raster(4, 4),
                Some((owner as u32 + 1, owner * 5 + 1)));
        }
        for commands in &versions[7..] {
            cache.insert_for_owner(ctx.clone(), commands, raster(4, 4), Some((8, 36)));
            assert_eq!(cache.entries.len(), 8);
            assert_eq!(cache.entries.iter().filter(|entry| entry.replacement == Some((8, 36))).count(), 1);
            assert!(cache.bytes <= GROUP_RASTER_BYTES);
            assert_eq!(cache.bytes, cache.entries.iter().map(|entry| entry.bytes).sum::<usize>());
        }
        for commands in &versions[..7] { assert!(cache.get(&ctx, commands).is_some()); }
        let before = (cache.bytes, cache.entries.len(), cache.admissions);
        cache.insert_for_owner(ctx.clone(), &vec![versions[0][0].clone(); 513],
            raster(4, 4), Some((8, 36)));
        assert_eq!((cache.bytes, cache.entries.len(), cache.admissions), before);
        assert!(cache.get(&ctx, versions.last().unwrap()).is_some());
        assert!(cache.get(&ctx, &versions[7]).is_none(), "obsolete owner version is gone");
    }

    #[test]
    fn retained_group_raster_replacement_identity_never_authenticates_pixels() {
        let mut cache = GroupRasterCache::default();
        let ctx = context(0);
        let first = draw();
        let mut second = first.clone();
        if let PaintCmd::FillRect { color, .. } = &mut second[0] { *color = crate::types::Color::rgb(255, 0, 0); }
        cache.insert_for_owner(ctx.clone(), &first, raster(4, 4), Some((7, 1)));
        assert!(cache.get(&ctx, &second).is_none());
        // Same owner at a different original position is a distinct replacement slot.
        cache.insert_for_owner(ctx.clone(), &second, raster(4, 4), Some((7, 11)));
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.get(&ctx, &first).is_some());
        let mut other_surface = ctx.clone();
        other_surface.geometry[1] = 99;
        cache.insert_for_owner(other_surface.clone(), &second, raster(4, 4), Some((7, 1)));
        assert_eq!(cache.entries.len(), 3);
        assert!(cache.get(&other_surface, &first).is_none());
        assert!(cache.get(&ctx, &first).is_some());
        let mut third = second.clone();
        if let PaintCmd::FillRect { color, .. } = &mut third[0] { *color = crate::types::Color::BLACK; }
        cache.insert_for_owner(ctx.clone(), &third, raster(4, 4), None);
        assert_eq!(cache.entries.len(), 4);
        assert!(cache.get(&ctx, &second).is_some());
        assert!(cache.get(&ctx, &third).is_some());
    }

    #[test]
    fn retained_group_raster_picture_shares_store_and_counts_pixel_allocation_once() {
        let owner = Arc::new(Mutex::new(GroupRasterCache::default()));
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = cosmic_text::SwashCache::new();
        let plan = IsolatedPicturePlan {
            node_id: 7, content: draw(), prefix: Vec::new(),
            bounds: Rect::new(2.0, 3.0, 20.0, 20.0),
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], opacity: 0.6,
            fixed: false, external_clip: None, opaque_rect: None,
        };
        let mut first = None;
        let first_surface = {
            let _scope = GroupRasterScope::enter(owner.clone());
            RetainedIsolatedPicture::prepare(&mut first, &plan, 1.0, 1, (0.0, 0.0),
                &mut fonts, &mut swash).unwrap().surface
        };
        assert_eq!(owner.lock().unwrap().admissions, 1);
        let mut second = None;
        let second_surface = {
            let _scope = GroupRasterScope::enter(owner.clone());
            RetainedIsolatedPicture::prepare(&mut second, &plan, 1.0, 1, (0.0, 0.0),
                &mut fonts, &mut swash).unwrap().surface
        };
        assert_eq!(first_surface.pixels().as_ptr(), second_surface.pixels().as_ptr());
        let cache = owner.lock().unwrap();
        assert_eq!((cache.admissions, cache.hits), (1, 1));
        assert_eq!(cache.memory_bytes_excluding(second.as_ref()) + second.as_ref().unwrap().memory_bytes(),
            cache.bytes);
        assert_eq!(cache.memory_bytes_excluding(None), cache.bytes);
    }
}

/// A final isolated group, never a viewport-cropped surface. Text is admitted
/// only under an internal rectangular clip, which bounds its actual glyph ink.
pub(crate) struct IsolatedPicturePlan {
    pub node_id: u32,
    pub content: Vec<PaintCmd>,
    pub prefix: Vec<PaintCmd>,
    pub bounds: Rect,
    pub transform: [f32; 6],
    pub opacity: f32,
    fixed: bool,
    external_clip: Option<Rect>,
    opaque_rect: Option<Rect>,
}

impl IsolatedPicturePlan {
    pub fn viewport_right(&self, scroll_x: f32, scale: f32) -> f32 {
        let Some(rect) = isolated_picture_raster_bounds(self.bounds, scale) else {
            return f32::INFINITY;
        };
        let [a, _, c, _, e, _] = self.transform;
        let mut right = f32::NEG_INFINITY;
        for (x, y) in [(rect.x, rect.y), (rect.right(), rect.y),
            (rect.x, rect.bottom()), (rect.right(), rect.bottom())] {
            let transformed = a * x + c * y + e;
            if !transformed.is_finite() { return f32::INFINITY; }
            right = right.max(transformed);
        }
        right - if self.fixed { 0.0 } else { scroll_x }
    }

    #[cfg(test)]
    pub fn topmost(
        commands: &[PaintCmd],
        transforms: &std::collections::HashMap<u32, [f32; 6]>,
    ) -> Option<Self> {
        let mut reason = "no-candidate";
        Self::topmost_with_reason(commands, transforms, &mut reason)
    }

    pub fn topmost_with_reason(
        commands: &[PaintCmd],
        transforms: &std::collections::HashMap<u32, [f32; 6]>,
        reason: &mut &'static str,
    ) -> Option<Self> {
        *reason = "unbalanced-stacking-context";
        let mut stack = Vec::new();
        let mut groups = Vec::new();
        for (index, command) in commands.iter().enumerate() {
            match command {
                PaintCmd::BeginStackingContext { node_id, .. } => stack.push((index, *node_id)),
                PaintCmd::EndStackingContext => {
                    let (start, node) = stack.pop()?;
                    groups.push((start, index, node));
                }
                _ => {}
            }
        }
        if !stack.is_empty() { return None; }
        *reason = "no-animated-final-group";
        for (start, end, node_id) in groups.into_iter().rev() {
            let Some(&transform) = transforms.get(&node_id) else { continue };
            // Nothing drawn after the picture may be lifted beneath it.
            if commands[end + 1..].iter().any(|cmd| !matches!(cmd,
                PaintCmd::EndStackingContext | PaintCmd::EndFixedPosition | PaintCmd::PopClip)) {
                *reason = "later-paint";
                continue;
            }
            // An external effect/clip cannot be detached with this group.
            let mut effects = Vec::new();
            let mut clips = Vec::new();
            let mut safe = true;
            let mut fixed = false;
            for cmd in &commands[..start] {
                match cmd {
                    PaintCmd::BeginFixedPosition => { if fixed { safe = false; } fixed = true; }
                    PaintCmd::EndFixedPosition => fixed = false,
                    PaintCmd::PushClip { rect, radius, radius_y } => {
                        if ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
                            .iter().all(|v| v.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0
                            || *radius != [0.0; 4] || *radius_y != [0.0; 4]
                            || effects.iter().any(|kind| *kind != 0)
                        { safe = false; }
                        clips.push(*rect); effects.push(0);
                    }
                    PaintCmd::PopClip => {
                        if effects.pop() != Some(0) || clips.pop().is_none() { safe = false; }
                    }
                    PaintCmd::PushOpacity { .. } => effects.push(1),
                    PaintCmd::PopOpacity => { if effects.pop() != Some(1) { safe = false; } }
                    PaintCmd::PushTransform { node_id, .. } => {
                        if transforms.contains_key(node_id) { safe = false; }
                        effects.push(2);
                    }
                    PaintCmd::PopTransform => { if effects.pop() != Some(2) { safe = false; } }
                    PaintCmd::PushFilter { .. } | PaintCmd::PopFilter
                    | PaintCmd::PushMask { .. } | PaintCmd::PushMaskGroup { .. }
                    | PaintCmd::PopMask | PaintCmd::PushBlendMode { .. }
                    | PaintCmd::PopBlendMode | PaintCmd::BackdropFilter { .. }
                    | PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. }
                    | PaintCmd::PushTextGradient { .. } | PaintCmd::PopTextGradient
                    | PaintCmd::PushTextStroke { .. } | PaintCmd::PopTextStroke
                    | PaintCmd::PushGlyphPaint { .. } | PaintCmd::PopGlyphPaint => safe = false,
                    _ => {}
                }
            }
            let closing_clips = commands[end + 1..].iter()
                .filter(|cmd| matches!(cmd, PaintCmd::PopClip)).count();
            if !safe || effects.iter().any(|kind| *kind != 0) || closing_clips != clips.len() {
                *reason = "external-clip-or-effect"; continue;
            }
            let external_clip = clips.into_iter().try_fold(None, |intersection: Option<Rect>, rect| {
                let Some(old) = intersection else { return Some(Some(rect)); };
                let x = old.x.max(rect.x); let y = old.y.max(rect.y);
                let w = old.right().min(rect.right()) - x;
                let h = old.bottom().min(rect.bottom()) - y;
                (w > 0.0 && h > 0.0).then_some(Some(Rect::new(x, y, w, h)))
            });
            let Some(external_clip) = external_clip else {
                *reason = "empty-external-clip"; continue;
            };
            if fixed && external_clip.is_some() {
                *reason = "fixed-external-clip"; continue;
            }
            let mut first = start + 1;
            let mut last = end;
            let isolated = matches!(commands.get(first), Some(PaintCmd::PushOpacity { .. }));
            let opacity = match commands.get(first) {
                Some(PaintCmd::PushOpacity { alpha }) => {
                    first += 1;
                    last = last.checked_sub(1)?;
                    if !matches!(commands[last], PaintCmd::PopOpacity) { continue; }
                    *alpha
                }
                _ => 1.0,
            };
            if !matches!(commands.get(first), Some(PaintCmd::PushTransform { node_id: id, .. }) if *id == node_id)
                || first + 1 >= last || !matches!(commands[last - 1], PaintCmd::PopTransform)
                || !opacity.is_finite() || !(0.0..=1.0).contains(&opacity)
            { *reason = "unsupported-group-wrappers"; continue; }
            if !supported_picture_transform(transform) {
                *reason = "unsupported-affine-transform"; continue;
            }
            let content = &commands[first + 1..last - 1];
            let Some(bounds) = isolated_picture_bounds(content) else {
                *reason = "unbounded-or-unsupported-content"; continue;
            };
            let opaque_rect = if isolated { None } else {
                let Some(rect) = opaque_picture_coverage(content) else {
                    *reason = "no-opacity-or-opaque-coverage"; continue;
                };
                Some(rect)
            };
            let mut prefix = commands[..start].to_vec();
            prefix.extend_from_slice(&commands[end + 1..]);
            *reason = "eligible-plan";
            return Some(Self { node_id, content: content.to_vec(), prefix, bounds, transform,
                opacity, fixed, external_clip, opaque_rect });
        }
        None
    }
}

fn supported_picture_transform(matrix: [f32; 6]) -> bool {
    let [a, b, c, d, e, f] = matrix;
    let transform = tiny_skia::Transform::from_row(a, b, c, d, e, f);
    if !transform.is_finite() || transform.checked_invert().is_none() { return false; }
    // Cache at the original DPR rather than rerasterizing every animation sample.
    // Bound magnification/minification and reject skew/reflection in this pass.
    let x_scale = a.hypot(b);
    let y_scale = c.hypot(d);
    let dot = a * c + b * d;
    a * d - b * c > 0.0
        && (0.75..=1.25).contains(&x_scale)
        && (0.75..=1.25).contains(&y_scale)
        && dot.abs() <= 0.0001 * x_scale * y_scale
}

fn isolated_picture_raster_bounds(bounds: Rect, scale: f32) -> Option<Rect> {
    if !scale.is_finite() || scale < 1.0 || bounds.w <= 0.0 || bounds.h <= 0.0 {
        return None;
    }
    let left = (bounds.x * scale).floor() - 2.0;
    let top = (bounds.y * scale).floor() - 2.0;
    let right = (bounds.right() * scale).ceil() + 2.0;
    let bottom = (bounds.bottom() * scale).ceil() + 2.0;
    if ![left, top, right, bottom].iter().all(|value| value.is_finite()) {
        return None;
    }
    Some(Rect::new(left / scale, top / scale,
        (right - left) / scale, (bottom - top) / scale))
}

fn opaque_picture_coverage(commands: &[PaintCmd]) -> Option<Rect> {
    let PaintCmd::FillRect { rect: base, color, radius, radius_y } = commands.first()? else {
        return None;
    };
    if color.a != 255 || *radius != [0.0; 4] || *radius_y != [0.0; 4] { return None; }
    let mut clips = Vec::new();
    for command in &commands[1..] {
        match command {
            PaintCmd::PushClip { rect, .. } => clips.push(*rect),
            PaintCmd::PopClip => { clips.pop()?; }
            PaintCmd::BeginStackingContext { .. } | PaintCmd::EndStackingContext
                | PaintCmd::PushOpacity { .. } | PaintCmd::PopOpacity => {}
            _ => {
                // At least one enclosing clip bounds all output inside the
                // opaque base. The general content validator rejects effects.
                if !clips.iter().any(|clip| clip.x >= base.x && clip.y >= base.y
                    && clip.right() <= base.right() && clip.bottom() <= base.bottom()) {
                    return None;
                }
            }
        }
    }
    Some(*base)
}

fn isolated_picture_bounds(commands: &[PaintCmd]) -> Option<Rect> {
    let mut clips = Vec::new();
    let mut balance = Vec::new();
    let mut bounds: Option<Rect> = None;
    for cmd in commands {
        let rect = match cmd {
            PaintCmd::PushClip { rect, radius, radius_y } => {
                if ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
                    .iter().all(|v| v.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0
                    || radius.iter().chain(radius_y).any(|v| !v.is_finite() || *v < 0.0)
                { return None; }
                clips.push(*rect); balance.push(0); continue;
            }
            PaintCmd::PopClip => { if balance.pop() != Some(0) { return None; } clips.pop()?; continue; }
            PaintCmd::PushOpacity { alpha } => {
                if !alpha.is_finite() || !(0.0..=1.0).contains(alpha) { return None; }
                balance.push(1); continue;
            }
            PaintCmd::PopOpacity => { if balance.pop() != Some(1) { return None; } continue; }
            PaintCmd::BeginStackingContext { .. } => { balance.push(2); continue; }
            PaintCmd::EndStackingContext => { if balance.pop() != Some(2) { return None; } continue; }
            PaintCmd::Text { .. } => *clips.last()?,
            PaintCmd::Gradient { blend_mode, .. } | PaintCmd::BackgroundImage { blend_mode, .. }
                if *blend_mode != 0 => return None,
            PaintCmd::FillRect { .. } | PaintCmd::Border { .. } | PaintCmd::BorderImage { .. }
            | PaintCmd::Image { .. } | PaintCmd::ResizeGrip { .. } | PaintCmd::Gradient { .. }
            | PaintCmd::BackgroundImage { .. } | PaintCmd::BoxShadow { .. } => {
                bounded_command_damage(cmd, 1.0)?
            }
            // Static nested transforms, filters, SVG, native controls and
            // unbounded glyph effects remain on the existing replay path.
            _ => return None,
        };
        if ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()].iter().all(|v| v.is_finite())
            || rect.w <= 0.0 || rect.h <= 0.0 { return None; }
        bounds = Some(match bounds {
            None => rect,
            Some(old) => {
                let x = old.x.min(rect.x);
                let y = old.y.min(rect.y);
                Rect::new(x, y, old.right().max(rect.right()) - x, old.bottom().max(rect.bottom()) - y)
            }
        });
    }
    if !balance.is_empty() { return None; }
    bounds
}

pub(crate) struct RetainedIsolatedPicture {
    content: Vec<PaintCmd>,
    surface: accelerate::RgbaSurface,
    origin: (f32, f32),
    scale: f32,
    font_generation: u64,
    rasterizations: u64,
    pub node_id: u32,
    prefix: Option<RetainedPictureBase>,
    base_overlay_key: Option<(f32, f32, Option<crate::types::Color>, Option<crate::types::Color>)>,
}

struct RetainedPictureBase {
    commands: Vec<PaintCmd>,
    image: std::sync::Arc<tiny_skia::Pixmap>,
    scroll: (f32, f32),
    canvas: tiny_skia::Color,
}

impl RetainedIsolatedPicture {
    pub fn prepare(
        cache: &mut Option<Self>,
        plan: &IsolatedPicturePlan,
        scale: f32,
        font_generation: u64,
        scroll: (f32, f32),
        fonts: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> Option<accelerate::PictureLayer> {
        // Guard one device pixel around bounded ink/clip antialiasing.
        if !scale.is_finite() || scale < 1.0 { return None; }
        // Opted-in affine motion uses shared/native bilinear picture resampling;
        // do not reraster glyphs for each fractional animation sample.
        if !supported_picture_transform(plan.transform) { return None; }
        let scroll = if plan.fixed { (0.0, 0.0) } else { scroll };
        if plan.opaque_rect.is_some_and(|rect| [rect.x, rect.y, rect.right(), rect.bottom()]
            .iter().any(|value| (*value * scale).fract() != 0.0)) { return None; }
        let clip = plan.external_clip.map(|rect| [rect.x - scroll.0, rect.y - scroll.1, rect.w, rect.h]);
        if clip.is_some_and(|rect| [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]]
            .iter().any(|value| !(*value * scale).is_finite() || (*value * scale).fract() != 0.0)) {
            return None;
        }
        if [plan.transform[4] - scroll.0, plan.transform[5] - scroll.1]
            .iter().any(|v| !(*v * scale).is_finite())
        { return None; }
        let raster_bounds = isolated_picture_raster_bounds(plan.bounds, scale)?;
        let w = (raster_bounds.w * scale).round() as u32;
        let h = (raster_bounds.h * scale).round() as u32;
        let bytes = u64::from(w).checked_mul(u64::from(h))?.checked_mul(4)?;
        // Do not add a large cold allocation to a CPU fallback frame.
        if w == 0 || h == 0 || bytes > 8 * 1024 * 1024
        { return None; }
        let origin = (raster_bounds.x, raster_bounds.y);
        let mut matrix = tiny_skia::Transform::from_row(plan.transform[0], plan.transform[1],
            plan.transform[2], plan.transform[3], plan.transform[4], plan.transform[5])
            .pre_translate(origin.0, origin.1).pre_scale(1.0 / scale, 1.0 / scale);
        if !plan.fixed {
            matrix.tx -= scroll.0;
            matrix.ty -= scroll.1;
        }
        if !matrix.is_finite() || matrix.checked_invert().is_none()
            || [(0.0, 0.0), (w as f32, 0.0), (0.0, h as f32), (w as f32, h as f32)]
                .iter().any(|&(x, y)| {
                    !((matrix.sx * x + matrix.kx * y + matrix.tx) * scale).is_finite()
                        || !((matrix.ky * x + matrix.sy * y + matrix.ty) * scale).is_finite()
                })
        { return None; }
        let matches = cache.as_ref().is_some_and(|cached| {
            cached.node_id == plan.node_id && cached.content == plan.content
                && cached.scale == scale && cached.font_generation == font_generation
                && cached.origin == origin && cached.surface.dimensions() == (w, h)
        });
        if !matches {
            let rasterizations = cache.as_ref().map_or(1, |old| old.rasterizations.saturating_add(1));
            let mut geometry = [0; 16];
            geometry[..6].copy_from_slice(&[1, w, h, scale.to_bits(), origin.0.to_bits(), origin.1.to_bits()]);
            let context = GroupRasterContext { geometry, damage: None, fonts: Some(group_raster_fonts(fonts)), clip: None };
            let owner = group_raster_owner();
            let retained = owner.as_ref().and_then(|owner| owner.lock().ok()?.get(&context, &plan.content));
            let surface = if let Some(retained) = retained {
                retained.surface
            } else {
                let mut raster = tiny_skia::Pixmap::new(w, h)?;
                super::display_list_replay::replay_commands_with_scroll(&plan.content, &mut raster,
                    scale, fonts, swash, origin.0, origin.1);
                let surface = accelerate::RgbaSurface::new(std::sync::Arc::new(raster.take()), w, h).ok()?;
                if context.fonts.as_ref().is_some_and(|(scope, _)|
                    *scope == crate::layout::inline_layout::font_paint_cache_scope(fonts))
                    && let Some(owner) = owner {
                    if let Ok(mut cache) = owner.lock() { cache.insert(context, &plan.content, GroupRaster {
                        surface: surface.clone(), origin: (0, 0), bounds: None, region: None, has_content: true,
                    }); }
                }
                surface
            };
            *cache = Some(Self { content: plan.content.clone(),
                surface, origin, scale, font_generation, rasterizations,
                node_id: plan.node_id, prefix: None, base_overlay_key: None });
        }
        let cached = cache.as_ref()?;
        Some(accelerate::PictureLayer { surface: cached.surface.clone(),
            transform: [matrix.sx, matrix.ky, matrix.kx, matrix.sy, matrix.tx, matrix.ty],
            opacity: plan.opacity, clip })
    }

    pub fn memory_bytes(&self) -> usize {
        self.surface.pixels().len() + self.prefix.as_ref().map_or(0, |base| base.image.data().len())
    }

    pub fn rasterizations(&self) -> u64 { self.rasterizations }

    pub fn base(&self) -> Option<std::sync::Arc<tiny_skia::Pixmap>> {
        self.prefix.as_ref().map(|base| base.image.clone())
    }

    pub fn update_base_overlay_key(&mut self,
        key: (f32, f32, Option<crate::types::Color>, Option<crate::types::Color>)) {
        if self.base_overlay_key != Some(key) {
            self.prefix = None;
            self.base_overlay_key = Some(key);
        }
    }

    /// Retain an untransformed viewport base only for opted-in native extraction.
    /// Include the canvas before replay, preserving the original SourceOver order.
    pub fn replay_prefix(
        &mut self,
        plan: &IsolatedPicturePlan,
        target: &mut tiny_skia::Pixmap,
        scroll: (f32, f32),
        canvas: tiny_skia::Color,
        fonts: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> bool {
        if target.data().len().saturating_add(self.surface.pixels().len())
            > accelerate::MAX_PICTURE_BYTES { return false; }
        let matches = self.prefix.as_ref().is_some_and(|base| {
            base.commands == plan.prefix && base.scroll == scroll && base.canvas == canvas
                && base.image.width() == target.width() && base.image.height() == target.height()
        });
        if !matches {
            let Some(mut image) = tiny_skia::Pixmap::new(target.width(), target.height()) else {
                return false;
            };
            image.fill(canvas);
            super::display_list_replay::replay_commands_with_scroll(&plan.prefix, &mut image,
                self.scale, fonts, swash, scroll.0, scroll.1);
            self.prefix = Some(RetainedPictureBase { commands: plan.prefix.clone(),
                image: std::sync::Arc::new(image), scroll, canvas });
        }
        target.data_mut().copy_from_slice(self.prefix.as_ref().unwrap().image.data());
        true
    }
}

pub struct PaintSegment {
    pub list: DisplayList,
    pub fixed: bool,
    pub backdrop_dependent: bool,
    pub tiles: TileManager,
    pub fixed_surface: Option<FixedSurface>,
    pub direct_image_update: bool,
}

impl PaintSegment {
    /// Call before testing/compositing the fixed cache. A pending surface is
    /// deliberately unmatched until this font/context-guarded refresh succeeds.
    pub(crate) fn refresh_fixed_surface_regions(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        font_generation: u64,
        transforms: &std::collections::HashMap<u32, [f32; 6]>,
        fonts: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> bool {
        if !self.fixed || self.backdrop_dependent || self.direct_image_update
            || self.has_animated_transform(transforms) { return false; }
        let Some(surface) = self.fixed_surface.as_mut() else { return false; };
        surface.refresh_pending(width, height, scale, font_generation, fonts, swash)
    }

    pub fn starts_with_opaque_viewport_base(&self, width: f32, height: f32) -> bool {
        // A complete opaque base makes the destination identical to a cleared
        // layer before subsequent commands, so no intermediate surface is needed.
        let covers = |rect: &Rect| rect.x <= 0.0 && rect.y <= 0.0
            && rect.right() >= width && rect.bottom() >= height;
        for command in &self.list.commands {
            match command {
                PaintCmd::BeginFixedPosition | PaintCmd::EndFixedPosition
                | PaintCmd::BeginStackingContext { .. } | PaintCmd::EndStackingContext
                | PaintCmd::PopClip | PaintCmd::PopTransform => {},
                PaintCmd::PushTransform { transform, .. }
                    if *transform == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] => {},
                PaintCmd::PushClip { rect, radius, radius_y }
                    if covers(rect) && *radius == [0.0; 4] && *radius_y == [0.0; 4] => {},
                PaintCmd::FillRect { rect, color, radius, radius_y }
                    if covers(rect) && color.a == 255
                        && *radius == [0.0; 4] && *radius_y == [0.0; 4] => return true,
                PaintCmd::Image { rect, data } if covers(rect) => {
                    let (pixels, w, h) = data.parts();
                    return w > 0 && h > 0
                        && u64::from(w).checked_mul(u64::from(h))
                            .and_then(|size| size.checked_mul(4)) == Some(pixels.len() as u64)
                        && super::display_list_replay::rgba_is_opaque(pixels);
                },
                _ => return false,
            }
        }
        false
    }

    pub fn has_animated_transform(
        &self,
        overrides: &std::collections::HashMap<u32, [f32; 6]>,
    ) -> bool {
        self.list.commands.iter().any(|cmd| {
            matches!(cmd, PaintCmd::PushTransform { node_id, .. } if overrides.contains_key(node_id))
        })
    }
}

/// A viewport layer cropped to the pixels that can affect compositing.
pub struct FixedSurface {
    pub image: tiny_skia::Pixmap,
    pub x: i32,
    pub y: i32,
    pub scale: f32,
    viewport_width: u32,
    viewport_height: u32,
    row_bands: Vec<(u32, u32)>,
    composite_pixels: u64,
    pending: Option<FixedRegionUpdate>,
}

struct FixedRegionUpdate {
    list: DisplayList,
    damage: Rect,
    font_generation: u64,
}

fn fixed_damage_is_regional(damage: Rect, surface: &FixedSurface) -> bool {
    let scale = surface.scale;
    let edges = [damage.x * scale, damage.y * scale, damage.right() * scale, damage.bottom() * scale];
    if !edges.iter().all(|edge| edge.is_finite()) { return false; }
    let width = surface.viewport_width as f32;
    let height = surface.viewport_height as f32;
    let w = (edges[2].ceil().clamp(0.0, width) - edges[0].floor().clamp(0.0, width)).max(0.0);
    let h = (edges[3].ceil().clamp(0.0, height) - edges[1].floor().clamp(0.0, height)).max(0.0);
    // Avoid adding scratch/copy work to a nearly full fixed-layer update.
    f64::from(w) * f64::from(h)
        < f64::from(surface.viewport_width) * f64::from(surface.viewport_height) / 2.0
}

#[cfg(test)]
thread_local! {
    // Cache hits, regional rebuilds, full rebuilds, rebuilt device pixels.
    static FIXED_REGION_STATS: std::cell::Cell<[u64; 4]> = const { std::cell::Cell::new([0; 4]) };
    static KEEP_EMPTY_PROJECTED_SCOPES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn take_fixed_region_statistics_for_test() -> [u64; 4] {
    FIXED_REGION_STATS.with(|stats| stats.replace([0; 4]))
}

impl FixedSurface {
    pub fn from_viewport(surface: tiny_skia::Pixmap, scale: f32) -> Self {
        let viewport_width = surface.width();
        let viewport_height = surface.height();
        #[cfg(test)]
        FIXED_REGION_STATS.with(|stats| {
            let mut value = stats.get();
            value[2] += 1;
            value[3] += u64::from(viewport_width) * u64::from(viewport_height);
            stats.set(value);
        });
        let mut left = viewport_width;
        let mut top = viewport_height;
        let mut right = 0;
        let mut bottom = 0;
        let mut occupied_rows = vec![0; viewport_height as usize];
        for (y, row) in surface.data().chunks_exact(viewport_width as usize * 4).enumerate() {
            let Some(first) = row.chunks_exact(4).position(|pixel| pixel[3] != 0) else {
                continue;
            };
            let last = row.chunks_exact(4).rposition(|pixel| pixel[3] != 0).unwrap();
            occupied_rows[y] = if super::display_list_replay::rgba_is_opaque(row) { 2 } else { 1 };
            left = left.min(first as u32);
            top = top.min(y as u32);
            right = right.max(last as u32 + 1);
            bottom = bottom.max(y as u32 + 1);
        }
        if right == viewport_width && bottom == viewport_height && left == 0 && top == 0 {
            let (row_bands, composite_pixels) = counted_row_bands(&occupied_rows, viewport_width);
            return Self {
                image: surface,
                x: 0,
                y: 0,
                scale,
                viewport_width,
                viewport_height,
                row_bands,
                composite_pixels,
                pending: None,
            };
        }
        if right <= left || bottom <= top {
            return Self {
                image: tiny_skia::Pixmap::new(1, 1).expect("one-pixel fixed surface"),
                x: 0,
                y: 0,
                scale,
                viewport_width,
                viewport_height,
                row_bands: Vec::new(),
                composite_pixels: 0,
                pending: None,
            };
        }
        let width = right - left;
        let height = bottom - top;
        let mut image = tiny_skia::Pixmap::new(width, height).expect("bounded fixed surface");
        let row_bytes = width as usize * 4;
        for row in 0..height as usize {
            let src = ((top as usize + row) * viewport_width as usize + left as usize) * 4;
            let dst = row * row_bytes;
            image.data_mut()[dst..dst + row_bytes]
                .copy_from_slice(&surface.data()[src..src + row_bytes]);
        }
        let (row_bands, composite_pixels) = counted_row_bands(&occupied_rows[top as usize..bottom as usize], width);
        Self {
            image,
            x: left as i32,
            y: top as i32,
            scale,
            viewport_width,
            viewport_height,
            row_bands,
            composite_pixels,
            pending: None,
        }
    }

    pub fn matches(&self, width: u32, height: u32, scale: f32) -> bool {
        self.pending.is_none() && self.viewport_width == width
            && self.viewport_height == height
            && (self.scale - scale).abs() < 0.001
    }

    /// Source pixels processed by the cached row-band blits, including transparent
    /// gaps inside a band. Cached metadata avoids scanning RGBA during profiling.
    pub(crate) fn composite_pixel_count(&self) -> u64 { self.composite_pixels }

    fn refresh_pending(
        &mut self, width: u32, height: u32, scale: f32, font_generation: u64,
        fonts: &mut cosmic_text::FontSystem, swash: &mut cosmic_text::SwashCache,
    ) -> bool {
        if self.viewport_width != width || self.viewport_height != height
            || self.scale.to_bits() != scale.to_bits() { return false; }
        let Some(pending) = self.pending.as_ref() else {
            if crate::profile::is_enabled() {
                crate::profile::record_count(crate::profile::Phase::FixedCacheHit, 1);
            }
            #[cfg(test)]
            FIXED_REGION_STATS.with(|stats| { let mut value = stats.get(); value[0] += 1; stats.set(value); });
            return true;
        };
        if pending.font_generation != font_generation { return false; }
        let d = pending.damage;
        let Some(region) = tiny_skia::IntRect::from_ltrb(
            (d.x * scale).floor().clamp(0.0, width as f32) as i32,
            (d.y * scale).floor().clamp(0.0, height as f32) as i32,
            (d.right() * scale).ceil().clamp(0.0, width as f32) as i32,
            (d.bottom() * scale).ceil().clamp(0.0, height as f32) as i32,
        ) else {
            self.pending = None;
            if crate::profile::is_enabled() {
                crate::profile::record_count(crate::profile::Phase::FixedCacheHit, 1);
            }
            return true;
        };
        // Preflight both allocations; never replace live pixels on failure.
        if u64::from(width) * u64::from(height) * 4 > 64 * 1024 * 1024 { return false; }
        let profiling = crate::profile::is_enabled();
        let _refresh = profiling.then(|| crate::profile::span(crate::profile::Phase::FixedRegionRefresh));
        let Some(mut repaint) = tiny_skia::Pixmap::new(width, height) else { return false; };
        let left = self.x.min(region.x());
        let top = self.y.min(region.y());
        let right = (self.x + self.image.width() as i32).max(region.right());
        let bottom = (self.y + self.image.height() as i32).max(region.bottom());
        let mut expanded = if left != self.x || top != self.y
            || right - left != self.image.width() as i32 || bottom - top != self.image.height() as i32 {
            let Some(image) = tiny_skia::Pixmap::new((right - left) as u32, (bottom - top) as u32) else { return false; };
            Some(image)
        } else { None };
        super::display_list_replay::replay_fixed_region_with_original_coordinates(
            &pending.list, &mut repaint, scale, fonts, swash,
            Rect::new(region.x() as f32 / scale, region.y() as f32 / scale,
                region.width() as f32 / scale, region.height() as f32 / scale),
        );
        if let Some(mut image) = expanded.take() {
            let source_stride = self.image.width() as usize * 4;
            let stride = image.width() as usize * 4;
            for (row, pixels) in self.image.data().chunks_exact(source_stride).enumerate() {
                let start = ((self.y - top) as usize + row) * stride + (self.x - left) as usize * 4;
                image.data_mut()[start..start + source_stride].copy_from_slice(pixels);
            }
            self.image = image;
            self.x = left;
            self.y = top;
        }
        let stride = self.image.width() as usize * 4;
        let source_stride = repaint.width() as usize * 4;
        let row_bytes = region.width() as usize * 4;
        for row in 0..region.height() as usize {
            let src = (region.y() as usize + row) * source_stride + region.x() as usize * 4;
            let dst = (region.y() as usize + row - self.y as usize) * stride + (region.x() - self.x) as usize * 4;
            self.image.data_mut()[dst..dst + row_bytes].copy_from_slice(&repaint.data()[src..src + row_bytes]);
        }
        self.row_bands = vec![(0, self.image.height())];
        self.composite_pixels = u64::from(self.image.width()) * u64::from(self.image.height());
        self.pending = None;
        if profiling {
            crate::profile::record_count(crate::profile::Phase::FixedRegionRebuiltPixels,
                u64::from(region.width()) * u64::from(region.height()));
        }
        #[cfg(test)]
        FIXED_REGION_STATS.with(|stats| {
            let mut value = stats.get(); value[1] += 1;
            value[3] += u64::from(region.width()) * u64::from(region.height()); stats.set(value);
        });
        true
    }

    pub fn composite(&self, target: &mut tiny_skia::Pixmap) {
        self.composite_at(target, 0, 0);
    }

    pub(crate) fn composite_at(&self, target: &mut tiny_skia::Pixmap, origin_x: i32, origin_y: i32) {
        let stride = self.image.width() as usize * 4;
        for &(top, bottom) in &self.row_bands {
            let pixels = &self.image.data()[top as usize * stride..bottom as usize * stride];
            let image = tiny_skia::PixmapRef::from_bytes(
                pixels,
                self.image.width(), bottom - top,
            ).expect("bounded fixed surface band");
            crate::gpu::draw_surface(
                target,
                image,
                self.x - origin_x,
                self.y + top as i32 - origin_y,
                &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
    }

    pub(crate) fn repaint_region(
        &mut self,
        list: &DisplayList,
        rect: tiny_skia::IntRect,
        fonts: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> bool {
        let Some(mut repaint) = tiny_skia::Pixmap::new(rect.width(), rect.height()) else { return false; };
        super::display_list_replay::replay_tile_with_scroll_and_transform_overrides(
            list, &mut repaint, self.scale, fonts, swash,
            rect.x() as f32 / self.scale, rect.y() as f32 / self.scale, 0.0, 0.0, None);
        let left = self.x.min(rect.x());
        let top = self.y.min(rect.y());
        let right = (self.x + self.image.width() as i32).max(rect.right());
        let bottom = (self.y + self.image.height() as i32).max(rect.bottom());
        if left != self.x || top != self.y
            || right - left != self.image.width() as i32
            || bottom - top != self.image.height() as i32 {
            let Some(mut expanded) = tiny_skia::Pixmap::new((right - left) as u32, (bottom - top) as u32) else { return false; };
            let old_stride = self.image.width() as usize * 4;
            let new_stride = expanded.width() as usize * 4;
            for (row, pixels) in self.image.data().chunks_exact(old_stride).enumerate() {
                let start = ((self.y - top) as usize + row) * new_stride + (self.x - left) as usize * 4;
                expanded.data_mut()[start..start + old_stride].copy_from_slice(pixels);
            }
            self.image = expanded;
            self.x = left;
            self.y = top;
        }
        let stride = self.image.width() as usize * 4;
        let row_bytes = repaint.width() as usize * 4;
        for (row, pixels) in repaint.data().chunks_exact(row_bytes).enumerate() {
            let start = ((rect.y() - self.y) as usize + row) * stride + (rect.x() - self.x) as usize * 4;
            self.image.data_mut()[start..start + row_bytes].copy_from_slice(pixels);
        }
        // A conservative occupied band avoids rescanning an entire fixed
        // surface per edit. Transparent rows remain harmless when composited.
        self.row_bands = vec![(0, self.image.height())];
        self.composite_pixels = u64::from(self.image.width()) * u64::from(self.image.height());
        true
    }
}

fn counted_row_bands(rows: &[u8], width: u32) -> (Vec<(u32, u32)>, u64) {
    let bands = occupied_row_bands(rows);
    let pixels = bands.iter().map(|&(top, bottom)| u64::from(bottom - top) * u64::from(width)).sum();
    (bands, pixels)
}

#[test]
fn fixed_composite_pixel_count_is_cached_band_work_not_rgba_scanning() {
    let mut image = tiny_skia::Pixmap::new(80, 60).unwrap();
    for y in (5..15).chain(35..45) {
        for x in 10..30 {
            image.pixels_mut()[y * 80 + x] = tiny_skia::PremultipliedColorU8::from_rgba(20, 40, 60, 160).unwrap();
        }
    }
    let mut cached = FixedSurface::from_viewport(image, 1.0);
    assert_eq!(cached.composite_pixel_count(), 20 * 20);
    // Blit work depends on retained bands even if their pixels become clear.
    cached.image.fill(tiny_skia::Color::TRANSPARENT);
    assert_eq!(cached.composite_pixel_count(), 20 * 20);
    let empty = FixedSurface::from_viewport(tiny_skia::Pixmap::new(80, 60).unwrap(), 1.0);
    assert_eq!(empty.composite_pixel_count(), 0);
    let mut full = tiny_skia::Pixmap::new(80, 60).unwrap();
    full.fill(tiny_skia::Color::from_rgba8(20, 40, 60, 160));
    assert_eq!(FixedSurface::from_viewport(full, 1.0).composite_pixel_count(), 80 * 60);
}

fn occupied_row_bands(rows: &[u8]) -> Vec<(u32, u32)> {
    let mut bands = Vec::new();
    let mut start = None;
    for (row, &occupied) in rows.iter().enumerate() {
        if row > 0 && occupied != rows[row - 1] && let Some(top) = start.take() {
            bands.push((top, row as u32));
        }
        if occupied != 0 && start.is_none() {
            start = Some(row as u32);
        } else if occupied == 0 && let Some(top) = start.take() {
            bands.push((top, row as u32));
        }
    }
    if let Some(top) = start {
        bands.push((top, rows.len() as u32));
    }
    // Highly fragmented artwork is cheaper as one draw.
    if bands.len() > 16 {
        vec![(bands[0].0, bands.last().unwrap().1)]
    } else {
        bands
    }
}

#[test]
fn fixed_surface_row_bands_match_full_blits() {
    for (fragmented, alpha) in [(false, 140), (true, 140), (false, 255)] {
        let mut source = tiny_skia::Pixmap::new(64, 80).unwrap();
        for y in 0..80 {
            if (fragmented && y % 2 == 0) || (!fragmented && (y < 8 || y >= 72)) {
                for x in 3..61 {
                    source.pixels_mut()[(y * 64 + x) as usize] =
                        tiny_skia::PremultipliedColorU8::from_rgba(35, 70, 100, alpha).unwrap();
                }
            }
        }
        let layer = FixedSurface::from_viewport(source.clone(), 1.0);
        assert_eq!(layer.row_bands.len(), if fragmented { 1 } else { 2 });
        let mut expected = tiny_skia::Pixmap::new(64, 80).unwrap();
        let mut actual = tiny_skia::Pixmap::new(64, 80).unwrap();
        expected.fill(tiny_skia::Color::from_rgba8(80, 50, 30, 255));
        actual.fill(tiny_skia::Color::from_rgba8(80, 50, 30, 255));
        expected.draw_pixmap(0, 0, source.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        layer.composite(&mut actual);
        assert_eq!(actual.data(), expected.data());
    }
}

#[test]
fn fixed_surface_region_repaint_preserves_exact_opacity_composition() {
    for scale in [1.0, 2.0] {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut swash = cosmic_text::SwashCache::new();
        let make = |color| {
            let mut list = DisplayList::new();
            list.commands = vec![PaintCmd::BeginFixedPosition,
                PaintCmd::PushOpacity { alpha: 0.9 },
                PaintCmd::FillRect { rect: Rect::new(20.0, 24.0, 80.0, 30.0), color,
                    radius: [3.0; 4], radius_y: [3.0; 4] },
                PaintCmd::PopOpacity, PaintCmd::EndFixedPosition];
            list
        };
        let before = make(crate::types::Color::rgb(180, 30, 60));
        let after = make(crate::types::Color::rgb(30, 180, 60));
        let mut old = tiny_skia::Pixmap::new((160.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
        super::display_list_replay::replay_with_scroll(&before, &mut old, scale, &mut fonts, &mut swash, 0.0, 0.0);
        let mut expected_source = old.clone();
        expected_source.fill(tiny_skia::Color::TRANSPARENT);
        super::display_list_replay::replay_with_scroll(&after, &mut expected_source, scale, &mut fonts, &mut swash, 0.0, 0.0);
        let mut retained = FixedSurface::from_viewport(old, scale);
        let rect = tiny_skia::IntRect::from_xywh((12.0 * scale) as i32, (16.0 * scale) as i32,
            (96.0 * scale) as u32, (46.0 * scale) as u32).unwrap();
        assert!(retained.repaint_region(&after, rect, &mut fonts, &mut swash));
        let mut expected = expected_source.clone();
        expected.fill(tiny_skia::Color::from_rgba8(238, 238, 255, 255));
        let mut actual = expected.clone();
        FixedSurface::from_viewport(expected_source, scale).composite(&mut expected);
        retained.composite(&mut actual);
        let mismatch = actual.pixels().iter().zip(expected.pixels()).enumerate()
            .find(|(_, (a, b))| a != b).map(|(index, (a, b))| (index, *a, *b));
        assert_eq!(mismatch, None, "exact transparent-layer rounding at DPR={scale}");
    }
}

/// Ordered document and viewport paint layers. Splitting at fixed-position
/// blocks preserves stacking order while document layers retain raster tiles
/// across scrolls.
pub struct PaintSegments {
    pub segments: Vec<PaintSegment>,
}

impl PaintSegments {
    pub(crate) fn can_repaint_fixed_controls(&self, width: u32, height: u32, scale: f32) -> bool {
        self.segments.iter().all(|segment| {
            !segment.backdrop_dependent && !segment.direct_image_update
                && if segment.fixed {
                    segment.fixed_surface.as_ref().is_some_and(|surface| surface.matches(width, height, scale))
                } else {
                    segment.tiles.tiles.values().all(|tile| !tile.dirty)
                }
        })
    }

    pub(crate) fn repaint_fixed_control_region(
        &mut self,
        changed: &std::collections::HashSet<usize>,
        target: &mut tiny_skia::Pixmap,
        rect: tiny_skia::IntRect,
        scroll: (f32, f32),
        scale: f32,
        background: tiny_skia::Color,
        fonts: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> bool {
        if !self.can_repaint_fixed_controls(target.width(), target.height(), scale) { return false; }
        let Some(mut region) = tiny_skia::Pixmap::new(rect.width(), rect.height()) else { return false; };
        for &index in changed {
            let Some(segment) = self.segments.get_mut(index) else { return false; };
            let Some(surface) = segment.fixed_surface.as_mut() else { return false; };
            if !surface.repaint_region(&segment.list, rect, fonts, swash) { return false; }
        }
        region.fill(background);
        let origin = (rect.x() as f32 / scale, rect.y() as f32 / scale);
        for segment in &self.segments {
            if let Some(surface) = &segment.fixed_surface {
                surface.composite_at(&mut region, rect.x(), rect.y());
            } else {
                segment.tiles.composite_over(&mut region, scroll.0 + origin.0, scroll.1 + origin.1, scale);
            }
        }
        let stride = target.width() as usize * 4;
        let row_bytes = region.width() as usize * 4;
        for (row, pixels) in region.data().chunks_exact(row_bytes).enumerate() {
            let start = (rect.y() as usize + row) * stride + rect.x() as usize * 4;
            target.data_mut()[start..start + row_bytes].copy_from_slice(pixels);
        }
        true
    }

    pub fn from_display_list(list: &DisplayList, viewport_w: f32, doc_h: f32) -> Option<Self> {
        let mut inside_fixed = false;
        let mut has_fixed = false;
        let mut effect_depth = 0i32;
        let mut clips: Vec<Option<Rect>> = Vec::new();
        for cmd in &list.commands {
            match cmd {
                PaintCmd::BeginFixedPosition => {
                    if inside_fixed
                        || effect_depth != 0
                        || clips.iter().flatten().any(|rect| {
                            rect.x > 0.0
                                || rect.y > 0.0
                                || rect.right() < viewport_w
                                || rect.bottom() + 0.5 < doc_h
                        })
                    {
                        return None;
                    }
                    inside_fixed = true;
                    has_fixed = true;
                }
                PaintCmd::EndFixedPosition => {
                    if !inside_fixed {
                        return None;
                    }
                    inside_fixed = false;
                }
                _ if inside_fixed => {}
                PaintCmd::PushClip { rect, .. } => clips.push(Some(*rect)),
                PaintCmd::PopClip => {
                    if clips.pop()?.is_none() {
                        effect_depth -= 1;
                    }
                }
                PaintCmd::PushClipPath { .. }
                | PaintCmd::PushClipSvgPath { .. } => {
                    clips.push(None);
                    effect_depth += 1;
                }
                PaintCmd::PushTransform { .. }
                | PaintCmd::PushOpacity { .. }
                | PaintCmd::PushFilter { .. }
                | PaintCmd::PushMask { .. }
                | PaintCmd::PushMaskGroup { .. }
                | PaintCmd::PushBlendMode { .. }
                | PaintCmd::PushTextGradient { .. } | PaintCmd::PushTextStroke { .. }
                | PaintCmd::PushGlyphPaint { .. } => effect_depth += 1,
                PaintCmd::PopTransform
                | PaintCmd::PopOpacity
                | PaintCmd::PopFilter
                | PaintCmd::PopMask
                | PaintCmd::PopBlendMode
                | PaintCmd::PopTextGradient | PaintCmd::PopTextStroke | PaintCmd::PopGlyphPaint => effect_depth -= 1,
                _ => {}
            }
        }
        if !has_fixed || inside_fixed || effect_depth != 0 || !clips.is_empty() {
            return None;
        }

        let mut kinds = vec![false];
        let mut owners = Vec::with_capacity(list.commands.len());
        let mut owner = 0usize;
        for cmd in &list.commands {
            match cmd {
                PaintCmd::BeginFixedPosition => {
                    kinds.push(true);
                    owner = kinds.len() - 1;
                    owners.push(Some(owner));
                }
                PaintCmd::EndFixedPosition => {
                    owners.push(Some(owner));
                    kinds.push(false);
                    owner = kinds.len() - 1;
                }
                _ if kinds[owner] || !paint_segment_structure(cmd) => owners.push(Some(owner)),
                _ => owners.push(None),
            }
        }
        let mut segments: Vec<_> = kinds
            .into_iter()
            .map(|fixed| PaintSegment {
                list: DisplayList::new(),
                fixed,
                backdrop_dependent: false,
                tiles: TileManager::new(),
                fixed_surface: None,
                direct_image_update: false,
            })
            .collect();
        for (cmd, owner) in list.commands.iter().zip(owners) {
            if let Some(index) = owner {
                segments[index].list.push(cmd.clone());
            } else {
                for segment in &mut segments {
                    segment.list.push(cmd.clone());
                }
            }
        }
        for segment in &mut segments {
            prune_empty_projected_scopes(&mut segment.list.commands);
        }
        segments.retain(|segment| {
            segment
                .list
                .commands
                .iter()
                .any(|cmd| !paint_segment_structure(cmd))
        });
        for segment in &mut segments {
            segment.backdrop_dependent = segment.list.commands.iter().any(|cmd| {
                match cmd {
                    PaintCmd::BackdropFilter { filters, .. } =>
                        !super::display_list::backdrop_filters_are_noop(filters),
                    PaintCmd::PushBlendMode { .. } => true,
                    _ => false,
                }
            });
        }
        Some(Self { segments })
    }

    pub fn invalidate_all(&mut self) {
        for segment in &mut self.segments {
            if segment.fixed {
                segment.fixed_surface = None;
            } else {
                segment.tiles.invalidate_all();
            }
        }
    }

    pub fn invalidate_rect(&mut self, rect: &Rect) {
        for segment in &mut self.segments {
            if segment.fixed {
                segment.fixed_surface = None;
            } else {
                segment.tiles.invalidate_rect(rect);
            }
        }
    }

    /// Reuse identical paint layers without retaining stale backdrop effects.
    pub(crate) fn retain_unchanged_rasters_with_fonts(
        &mut self,
        previous: Self,
        previous_font_generation: Option<u64>,
        font_generation: u64,
    ) -> usize {
        if previous_font_generation != Some(font_generation) {
            let trace = paint_damage_trace_enabled();
            if trace {
                for index in 0..self.segments.len().max(previous.segments.len()) {
                    trace_segment_retention(true, index, "fallback", "fonts");
                }
            }
            return 0;
        }
        self.retain_rasters_in_font_context(previous, Some(font_generation), None)
    }

    /// Command equality is sufficient only when the caller established stable fonts.
    pub fn retain_unchanged_rasters(&mut self, previous: Self) -> usize {
        self.retain_rasters_in_font_context(previous, None, None)
    }

    /// The owner must establish stable fonts and discard the entire candidate
    /// batch if measuring canonical ink changes that font context.
    pub(crate) fn retain_rasters_with_text_ink(
        &mut self, previous: Self, font_generation: u64,
        mut text_ink: impl FnMut(&PaintCmd, f32, &TileManager) -> Option<Rect>,
    ) -> usize {
        self.retain_rasters_in_font_context(previous, Some(font_generation), Some(&mut text_ink))
    }

    pub(crate) fn discard_retained_rasters(&mut self) {
        for segment in &mut self.segments {
            segment.tiles = TileManager::new();
            segment.fixed_surface = None;
            segment.direct_image_update = false;
        }
    }

    fn retain_rasters_in_font_context(&mut self, previous: Self, font_generation: Option<u64>,
        mut text_ink: Option<&mut dyn FnMut(&PaintCmd, f32, &TileManager) -> Option<Rect>>) -> usize {
        let trace = paint_damage_trace_enabled();
        if self.segments.len() != previous.segments.len()
            || self
                .segments
                .iter()
                .zip(&previous.segments)
                .any(|(new, old)| new.fixed != old.fixed)
        {
            if trace {
                for index in 0..self.segments.len().max(previous.segments.len()) {
                    trace_segment_retention(true, index, "fallback", "topology");
                }
            }
            return 0;
        }

        let mut retained = 0;
        let mut backdrop_changed = false;
        for (index, (new, old)) in self.segments.iter_mut().zip(previous.segments).enumerate() {
            let old_scale = old.tiles.scale;
            let unchanged = new.list.commands == old.list.commands;
            new.direct_image_update = !unchanged && new.fixed && !new.backdrop_dependent;
            if unchanged && !(new.backdrop_dependent && backdrop_changed) {
                new.tiles = old.tiles;
                new.fixed_surface = old.fixed_surface;
                retained += 1;
                trace_segment_retention(trace, index, "unchanged", "commands-equal");
            } else {
                if new.fixed && !new.backdrop_dependent && old.fixed_surface.as_ref().is_some_and(|surface| surface.pending.is_none())
                    && let Some(generation) = font_generation
                    && let Some(surface) = old.fixed_surface.as_ref()
                    && let Some(damage) = fixed_region_damage(&old.list, &new.list, surface.scale)
                    && fixed_damage_is_regional(damage, surface)
                {
                    let mut surface = old.fixed_surface.unwrap();
                    surface.pending = Some(FixedRegionUpdate {
                        list: new.list.clone(), damage, font_generation: generation,
                    });
                    new.fixed_surface = Some(surface);
                    new.direct_image_update = false;
                    retained += 1;
                    backdrop_changed = true;
                    trace_segment_retention(trace, index, "region", "fixed-bounded");
                    continue;
                }
                if !new.fixed
                    && !(new.backdrop_dependent && backdrop_changed)
                    && let Some(damage) = simple_paint_damage(&old.list, &new.list, old.tiles.scale)
                        .or_else(|| {
                            let text_ink = text_ink.as_mut()?;
                            if old.tiles.tiles.is_empty() || old.tiles.tiles.len() > 64 { return None; }
                            text_ink_paint_damage(&old.list, &new.list, old.tiles.scale,
                                &mut |command| text_ink(command, old.tiles.scale, &old.tiles))
                        })
                {
                    new.tiles = old.tiles;
                    for rect in damage {
                        new.tiles.invalidate_rect(&rect);
                    }
                    retained += 1;
                    trace_segment_retention(trace, index, "region", "bounded-damage");
                } else {
                    let reason = if new.backdrop_dependent && (backdrop_changed || new.fixed) {
                        "backdrop"
                    } else if new.fixed { "fixed-region-unsupported" }
                    else { "damage-unsupported" };
                    trace_segment_retention(trace, index, "fallback", reason);
                    if trace && reason == "damage-unsupported" {
                        if let Some(failure) = scoped_damage_failure(&old.list.commands, &new.list.commands,
                            old_scale, None, 0, &[], 0, 0)
                        {
                            eprintln!("[webcore paint-damage] final-scoped-reject segment={index} side={} path={:?} type={} inherited_clip={:?} reason={}",
                                failure.side, failure.path, failure.command, failure.clip, failure.reason);
                        }
                    }
                }
                if !new.fixed && trace {
                    if let (Some(before), Some(after)) = (
                        paint_damage_units_with_opacity(&old.list.commands, true),
                        paint_damage_units_with_opacity(&new.list.commands, true),
                    ) {
                        let prefix = before.iter().zip(&after)
                            .take_while(|(a, b)| a == b).count();
                        let suffix = before[prefix..].iter().rev()
                            .zip(after[prefix..].iter().rev())
                            .take_while(|(a, b)| a == b).count();
                        let first_unbounded = before[prefix..before.len() - suffix].iter()
                            .chain(&after[prefix..after.len() - suffix])
                            .find(|unit| bounded_paint_unit_damage(unit, old_scale).is_none());
                        eprintln!("[webcore paint-damage] old={} new={} prefix={} suffix={} first_unbounded={:?}",
                            before.len(), after.len(), prefix, suffix,
                            first_unbounded.map(|unit| unit.iter().take(12)
                                .map(std::mem::discriminant).collect::<Vec<_>>()));
                    }
                }
                backdrop_changed = true;
            }
        }
        retained
    }
}

#[cfg(test)]
thread_local! {
    static RETENTION_TRACE_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static RETENTION_TRACE_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RETENTION_TRACE_EVENTS: std::cell::RefCell<Vec<(usize, &'static str, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

static PAINT_DAMAGE_TRACE_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
#[cfg(test)]
static PAINT_DAMAGE_TRACE_ENV_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(super) fn paint_damage_trace_enabled() -> bool {
    #[cfg(test)]
    if let Some(enabled) = RETENTION_TRACE_OVERRIDE.with(|flag| flag.get()) { return enabled; }
    *PAINT_DAMAGE_TRACE_ENABLED.get_or_init(|| {
        #[cfg(test)]
        PAINT_DAMAGE_TRACE_ENV_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::var_os("WEBCORE_TRACE_PAINT_DAMAGE").is_some()
    })
}

fn trace_segment_retention(enabled: bool, segment: usize, outcome: &'static str, reason: &'static str) {
    if !enabled { return; }
    #[cfg(test)]
    {
        RETENTION_TRACE_WORK.with(|work| work.set(work.get() + 1));
        RETENTION_TRACE_EVENTS.with(|events| events.borrow_mut().push((segment, outcome, reason)));
    }
    eprintln!("[webcore paint-damage] final-retention segment={segment} outcome={outcome} reason={reason}");
}

#[derive(Debug, PartialEq)]
struct ScopedDamageFailure {
    side: &'static str,
    // Absolute old/new command indices; usize::MAX denotes an absent side.
    path: Vec<[usize; 2]>,
    command: &'static str,
    clip: Option<Rect>,
    reason: &'static str,
}

pub(super) fn damage_command_name(command: Option<&PaintCmd>) -> &'static str {
    let Some(command) = command else { return "Empty"; };
    match command {
        PaintCmd::FillRect { .. } => "FillRect", PaintCmd::BackgroundColor { .. } => "BackgroundColor",
        PaintCmd::Border { .. } => "Border",
        PaintCmd::BorderImage { .. } => "BorderImage", PaintCmd::Text { .. } => "Text",
        PaintCmd::PushTextGradient { .. } => "PushTextGradient", PaintCmd::PopTextGradient => "PopTextGradient",
        PaintCmd::PushTextStroke { .. } => "PushTextStroke", PaintCmd::PopTextStroke => "PopTextStroke",
        PaintCmd::PushGlyphPaint { .. } => "PushGlyphPaint", PaintCmd::PopGlyphPaint => "PopGlyphPaint",
        PaintCmd::Image { .. } => "Image", PaintCmd::PushClip { .. } => "PushClip",
        PaintCmd::PushClipPath { .. } => "PushClipPath", PaintCmd::PushClipSvgPath { .. } => "PushClipSvgPath",
        PaintCmd::PopClip => "PopClip", PaintCmd::PushTransform { .. } => "PushTransform",
        PaintCmd::PopTransform => "PopTransform", PaintCmd::PushOpacity { .. } => "PushOpacity",
        PaintCmd::PopOpacity => "PopOpacity", PaintCmd::PushFilter { .. } => "PushFilter",
        PaintCmd::PopFilter => "PopFilter", PaintCmd::BackdropFilter { .. } => "BackdropFilter",
        PaintCmd::PushMask { .. } => "PushMask", PaintCmd::PushMaskGroup { .. } => "PushMaskGroup",
        PaintCmd::PopMask => "PopMask", PaintCmd::PushBlendMode { .. } => "PushBlendMode",
        PaintCmd::PopBlendMode => "PopBlendMode", PaintCmd::BoxShadow { .. } => "BoxShadow",
        PaintCmd::Gradient { .. } => "Gradient", PaintCmd::Outline { .. } => "Outline",
        PaintCmd::ResizeGrip { .. } => "ResizeGrip", PaintCmd::HorizontalRule { .. } => "HorizontalRule",
        PaintCmd::ListMarker { .. } => "ListMarker", PaintCmd::FormElement { .. } => "FormElement",
        PaintCmd::TextShadow { .. } => "TextShadow", PaintCmd::BackgroundImage { .. } => "BackgroundImage",
        PaintCmd::BeginStackingContext { .. } => "BeginStackingContext",
        PaintCmd::EndStackingContext => "EndStackingContext",
        PaintCmd::BeginFixedPosition => "BeginFixedPosition", PaintCmd::EndFixedPosition => "EndFixedPosition",
    }
}

fn damage_failure(side: &'static str, path: &[[usize; 2]], index: [usize; 2],
    command: Option<&PaintCmd>, clip: Option<Rect>, reason: &'static str) -> ScopedDamageFailure {
    let mut path = path.to_vec();
    path.push(index);
    ScopedDamageFailure { side, path, command: damage_command_name(command), clip, reason }
}

fn scoped_bounds_failure(unit: &[PaintCmd], scale: f32, clip: Option<Rect>, depth: usize,
    path: &[[usize; 2]], index: [usize; 2], side: &'static str) -> ScopedDamageFailure {
    if depth >= 64 { return damage_failure(side, path, index, unit.first(), clip, "depth-limit"); }
    if let [command] = unit {
        let reason = if matches!(command, PaintCmd::Text { .. } | PaintCmd::TextShadow { .. }) && clip.is_none() {
            "text-without-clip"
        } else { "unsupported-or-nonfinite-ink" };
        return damage_failure(side, path, index, Some(command), clip, reason);
    }
    let Some(child_clip) = unit.first().and_then(|command| damage_scope_clip(command, clip)) else {
        return damage_failure(side, path, index, unit.first(), clip, "unsupported-or-nonfinite-scope");
    };
    let Some(children) = paint_damage_units_in_scopes(&unit[1..unit.len() - 1], true, true) else {
        return damage_failure(side, path, index, unit.first(), child_clip, "malformed-scopes");
    };
    let mut next_path = path.to_vec();
    next_path.push(index);
    let mut offset = 1;
    for child in children {
        if scoped_unit_bounds_impl::<false>(child, scale, child_clip, depth + 1).is_none() {
            let mut child_index = index;
            let slot = usize::from(side == "new");
            child_index[slot] += offset;
            child_index[1 - slot] = usize::MAX;
            return scoped_bounds_failure(child, scale, child_clip, depth + 1, &next_path, child_index, side);
        }
        offset += child.len();
    }
    damage_failure(side, path, index, unit.first(), clip, "nonfinite-aggregate")
}

// Re-run only the final scoped proof, after a terminal damage rejection and
// with tracing enabled. The canonical diff and bounds helpers own eligibility.
fn scoped_damage_failure(before: &[PaintCmd], after: &[PaintCmd], scale: f32,
    clip: Option<Rect>, depth: usize, path: &[[usize; 2]], before_offset: usize, after_offset: usize)
    -> Option<ScopedDamageFailure> {
    #[cfg(test)]
    RETENTION_TRACE_WORK.with(|work| work.set(work.get() + 1));
    if depth >= 64 || !scale.is_finite() || scale <= 0.0 {
        return Some(damage_failure("old", path, [before_offset, after_offset], before.first(), clip,
            if depth >= 64 { "depth-limit" } else { "invalid-scale" }));
    }
    let Some(old_units) = paint_damage_units_in_scopes(before, true, true) else {
        return Some(damage_failure("old", path, [before_offset, usize::MAX], before.first(), clip, "malformed-scopes"));
    };
    let Some(new_units) = paint_damage_units_in_scopes(after, true, true) else {
        return Some(damage_failure("new", path, [usize::MAX, after_offset], after.first(), clip, "malformed-scopes"));
    };
    let mut failure = None;
    let index_of = |unit: &[PaintCmd], commands: &[PaintCmd], base: usize|
        base + (unit.as_ptr() as usize - commands.as_ptr() as usize) / std::mem::size_of::<PaintCmd>();
    let _ = diff_paint_units(&old_units, &new_units, true, |a, b| {
        let index = [a.map_or(usize::MAX, |unit| index_of(unit, before, before_offset)),
            b.map_or(usize::MAX, |unit| index_of(unit, after, after_offset))];
        if let (Some(a), Some(b)) = (a, b)
            && a.len() > 1 && b.len() > 1 && a.first() == b.first()
        {
            let Some(child_clip) = damage_scope_clip(&a[0], clip) else {
                failure = Some(damage_failure("old", path, index, a.first(), clip, "unsupported-or-nonfinite-scope"));
                return None;
            };
            let mut next_path = path.to_vec(); next_path.push(index);
            failure = scoped_damage_failure(&a[1..a.len() - 1], &b[1..b.len() - 1], scale,
                child_clip, depth + 1, &next_path, index[0] + 1, index[1] + 1);
            if failure.is_some() { return None; }
        } else {
            for (side, unit) in [("old", a), ("new", b)] {
                if let Some(unit) = unit
                    && scoped_unit_bounds_impl::<false>(unit, scale, clip, depth + 1).is_none()
                {
                    failure = Some(scoped_bounds_failure(unit, scale, clip, depth + 1, path, index, side));
                    return None;
                }
            }
        }
        Some(())
    });
    failure
}

/// Only paint commands with bounded damage can retain tiles outside their
/// changed bounds. Transforms and backdrop-dependent effects take the full path.
pub(crate) fn simple_paint_damage(old: &DisplayList, new: &DisplayList, scale: f32) -> Option<Vec<Rect>> {
    paint_damage_in_coordinate_space(old, new, scale, false)
}

/// Fixed ink moves between document tiles even when its viewport position stays
/// unchanged. Bound both footprints without detaching any painter-order scopes.
pub(crate) fn fixed_scroll_damage(
    list: &DisplayList, old_scroll: (f32, f32), new_scroll: (f32, f32), scale: f32,
) -> Option<Vec<Rect>> {
    fixed_scroll_damage_with_reason(list, old_scroll, new_scroll, scale, &mut ("disabled", 0))
}

pub(crate) fn fixed_scroll_damage_with_reason(
    list: &DisplayList, old_scroll: (f32, f32), new_scroll: (f32, f32), scale: f32,
    rejection: &mut (&'static str, usize),
) -> Option<Vec<Rect>> {
    fixed_scroll_damage_impl(list, old_scroll, new_scroll, scale, rejection, true)
}

// Merge only exact rectangular unions: bounding-box gaps must not dirty extra tiles.
fn exact_fixed_damage_union(a: Rect, b: Rect) -> Option<Rect> {
    let contains = |a: Rect, b: Rect| a.x <= b.x && a.y <= b.y
        && a.right() >= b.right() && a.bottom() >= b.bottom();
    if contains(a, b) { return Some(a); }
    if contains(b, a) { return Some(b); }
    let vertical = a.x == b.x && a.right() == b.right()
        && a.y <= b.bottom() && b.y <= a.bottom();
    let horizontal = a.y == b.y && a.bottom() == b.bottom()
        && a.x <= b.right() && b.x <= a.right();
    if !vertical && !horizontal { return None; }
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    let merged = Rect::new(x, y, right - x, bottom - y);
    (merged.w.is_finite() && merged.h.is_finite()
        && merged.right() == right && merged.bottom() == bottom).then_some(merged)
}

fn coalesce_fixed_damage(damage: &mut Vec<Rect>, mut rect: Rect) {
    let mut index = 0;
    while index < damage.len() {
        if let Some(merged) = exact_fixed_damage_union(damage[index], rect) {
            rect = merged;
            damage.remove(index);
            index = 0;
        } else {
            index += 1;
        }
    }
    damage.push(rect);
}

fn fixed_scroll_damage_impl(
    list: &DisplayList, old_scroll: (f32, f32), new_scroll: (f32, f32), scale: f32,
    rejection: &mut (&'static str, usize), coalesce: bool,
) -> Option<Vec<Rect>> {
    let diagnose = rejection.0 != "disabled";
    *rejection = ("invalid-input", 0);
    if !scale.is_finite() || scale <= 0.0
        || ![old_scroll.0, old_scroll.1, new_scroll.0, new_scroll.1]
            .iter().all(|value| value.is_finite())
    { return None; }
    let mut stack: Vec<(u8, bool)> = Vec::new();
    let mut fixed_start = None;
    let mut damage = Vec::new();
    for (index, command) in list.commands.iter().enumerate() {
        match paint_command_scope(command) {
            Some(PaintCommandScope::Push { kind, complex }) => {
                let spatial = complex && !identity_paint_transform(command);
                if kind == 3 {
                    *rejection = (if fixed_start.is_some() { "nested-fixed" }
                        else { "inherited-spatial-effect" }, index);
                    if fixed_start.is_some() || stack.iter().any(|&(_, spatial)| spatial) {
                        return None;
                    }
                    fixed_start = Some(index);
                } else if fixed_start.is_some() && (spatial || matches!(command,
                    PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. })) {
                    *rejection = ("fixed-spatial-effect-or-path-clip", index);
                    return None;
                }
                stack.push((kind, spatial));
            }
            Some(PaintCommandScope::Pop(kind)) => {
                *rejection = ("unbalanced-scopes", index);
                if stack.pop().map(|(opened, _)| opened) != Some(kind) { return None; }
                if kind == 3 {
                    let start = fixed_start.take()?;
                    let units = paint_damage_units_in_scopes(
                        &list.commands[start + 1..index], true, true)?;
                    let mut unit_index = start + 1;
                    for unit in units {
                        // Inherited document clips only shrink these bounds; do
                        // not reinterpret them as viewport-space text support.
                        *rejection = ("unbounded-fixed-ink", unit_index);
                        let rect = match scoped_unit_bounds_impl::<true>(unit, scale, None, 0) {
                            Some(rect) => rect,
                            None => {
                                if diagnose {
                                    *rejection = fixed_bounds_rejection(unit, scale, None, 0, unit_index);
                                }
                                return None;
                            }
                        };
                        unit_index += unit.len();
                        if rect.w <= 0.0 || rect.h <= 0.0 { continue; }
                        *rejection = ("damage-limit", unit_index);
                        if !coalesce && damage.len() >= 128 { return None; }
                        for scroll in [old_scroll, new_scroll] {
                            let moved = Rect::new(rect.x + scroll.0, rect.y + scroll.1,
                                rect.w, rect.h);
                            *rejection = ("nonfinite-footprint", unit_index);
                            if ![moved.x, moved.y, moved.right(), moved.bottom()]
                                .iter().all(|value| value.is_finite()) { return None; }
                            if coalesce { coalesce_fixed_damage(&mut damage, moved); }
                            else { damage.push(moved); }
                        }
                        *rejection = ("damage-limit", unit_index);
                        if damage.len() > 128 { return None; }
                    }
                }
            }
            None => {}
        }
    }
    *rejection = ("unbalanced-scopes", list.commands.len());
    if !stack.is_empty() || fixed_start.is_some() { return None; }
    // Fixed ink moving under a document backdrop refilters that box. Fixed
    // backdrops move with the viewport: both footprints are already damage.
    *rejection = ("backdrop-sampling", list.commands.len());
    let filtered = backdrop_output_damage([&list.commands, &[]], &damage, scale, FixedBackdrops::Skip)?;
    for rect in filtered {
        if coalesce { coalesce_fixed_damage(&mut damage, rect); } else { damage.push(rect); }
    }
    *rejection = ("damage-limit", list.commands.len());
    if damage.len() > 128 { return None; }
    *rejection = ("eligible", 0);
    Some(damage)
}

// Diagnostic traversal only runs after a bounds rejection with profiling on.
fn fixed_bounds_rejection(
    unit: &[PaintCmd], scale: f32, clip: Option<Rect>, depth: usize, index: usize,
) -> (&'static str, usize) {
    if depth >= 64 { return ("bounds-depth-limit", index); }
    if let [command] = unit {
        return (if matches!(command, PaintCmd::Text { .. } | PaintCmd::TextShadow { .. })
            && clip.is_none() { "fixed-text-without-local-clip" }
            else { "unsupported-or-nonfinite-fixed-ink" }, index);
    }
    let Some(first) = unit.first() else { return ("empty-fixed-unit", index); };
    let child_clip = if identity_paint_transform(first) { Some(clip) }
        else { damage_scope_clip(first, clip) };
    let Some(child_clip) = child_clip else { return ("unsupported-fixed-bounds-scope", index); };
    let Some(children) = paint_damage_units_in_scopes(&unit[1..unit.len() - 1], true, true)
        else { return ("unbalanced-fixed-unit", index); };
    let mut child_index = index + 1;
    for child in children {
        if scoped_unit_bounds_impl::<true>(child, scale, child_clip, depth + 1).is_none() {
            return fixed_bounds_rejection(child, scale, child_clip, depth + 1, child_index);
        }
        child_index += child.len();
    }
    ("nonfinite-fixed-group", index)
}

fn paint_damage_in_coordinate_space(old: &DisplayList, new: &DisplayList, scale: f32, fixed_viewport: bool) -> Option<Vec<Rect>> {
    let before = paint_damage_units(&old.commands)?;
    let after = paint_damage_units(&new.commands)?;
    if old.commands == new.commands { return Some(Vec::new()); }
    let mut damage = bounded_unit_damage(&before, &after, scale)
        .or_else(|| clipped_text_unit_damage(&before, &after, scale, fixed_viewport))
        .or_else(|| {
            let before = paint_damage_units_with_opacity(&old.commands, true)?;
            let after = paint_damage_units_with_opacity(&new.commands, true)?;
            bounded_unit_damage(&before, &after, scale)
        })
        .or_else(|| scoped_paint_damage(&old.commands, &new.commands, scale))?;
    // Damage within a backdrop filter's sampling reach changes its filtered box.
    let fixed = if fixed_viewport { FixedBackdrops::SameSpace } else { FixedBackdrops::Reject };
    let filtered = backdrop_output_damage([&old.commands, &new.commands], &damage, scale, fixed)?;
    damage.extend(filtered);
    Some(damage)
}

fn fixed_region_damage(old: &DisplayList, new: &DisplayList, scale: f32) -> Option<Rect> {
    if !scale.is_finite() || scale <= 0.0 { return None; }
    // Isolated fixed layers have viewport coordinates. Spatial effect groups
    // still require full regeneration; unchanged shadows can be replayed into
    // the full-coordinate scratch surface without changing their blur input.
    // Transforms remain atomic damage units: only identical subtrees can be
    // retained around changed, untransformed paint. Refresh rejects overrides.
    if old.commands.iter().chain(&new.commands).any(|cmd| match cmd {
        PaintCmd::PushFilter { .. } | PaintCmd::BackdropFilter { .. }
        | PaintCmd::PushMask { .. } | PaintCmd::PushMaskGroup { .. } | PaintCmd::PushBlendMode { .. }
        | PaintCmd::PushTextGradient { .. } | PaintCmd::PushTextStroke { .. }
        | PaintCmd::PushGlyphPaint { .. } => true,
        _ => false,
    }) { return None; }
    let before_units = paint_damage_units(&old.commands)?;
    let after_units = paint_damage_units(&new.commands)?;
    // Match whole atomic subtrees and their painter slots, never child bounds.
    let transformed = |unit: &&[PaintCmd]| unit.iter()
        .any(|command| matches!(command, PaintCmd::PushTransform { .. }));
    if !before_units.iter().enumerate().filter(|(_, unit)| transformed(unit))
        .eq(after_units.iter().enumerate().filter(|(_, unit)| transformed(unit))) {
        return None;
    }
    // Preserve both shadow content and its painter-order slot. Insertion,
    // removal, mutation, or movement of a blurred shadow stays on the fallback.
    let blurred_shadow = |unit: &&[PaintCmd]| unit.iter().any(|command| matches!(command,
        PaintCmd::TextShadow { blur, .. } | PaintCmd::BoxShadow { blur, .. } if *blur > 0.0));
    if !before_units.iter().enumerate().filter(|(_, unit)| blurred_shadow(unit))
        .eq(after_units.iter().enumerate().filter(|(_, unit)| blurred_shadow(unit))) {
        return None;
    }
    let (before_contexts, before_headers) = clipped_text_damage_contexts(&before_units, true)?;
    let (after_contexts, after_headers) = clipped_text_damage_contexts(&after_units, true)?;
    if before_headers != after_headers { return None; }
    drop((before_contexts, after_contexts));
    paint_damage_in_coordinate_space(old, new, scale, true)?.into_iter().reduce(|a, b| {
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
    })
}

fn bounded_unit_damage(before: &[&[PaintCmd]], after: &[&[PaintCmd]], scale: f32) -> Option<Vec<Rect>> {
    let mut damage = Vec::new();
    diff_paint_units(before, after, false, |a, b| {
        for unit in a.into_iter().chain(b) {
            damage.push(bounded_paint_unit_damage(unit, scale)?);
        }
        Some(())
    })?;
    Some(damage)
}

fn diff_paint_units(
    before: &[&[PaintCmd]], after: &[&[PaintCmd]], pair_scopes: bool,
    mut changed: impl FnMut(Option<&[PaintCmd]>, Option<&[PaintCmd]>) -> Option<()>,
) -> Option<()> {
    let (mut i, mut j) = (0, 0);
    while i < before.len() && j < after.len() {
        if before[i] == after[j] {
            i += 1;
            j += 1;
            continue;
        }
        if pair_scopes && before[i].len() > 1 && after[j].len() > 1
            && before[i].first() == after[j].first()
        {
            changed(Some(before[i]), Some(after[j]))?;
            i += 1;
            j += 1;
            continue;
        }
        // Small hover insertions must not shift every subsequent painter slot.
        // Only skip exact unchanged units; unmatched scopes/effects still fail
        // the ordinary bounded-damage check, and the search is strictly capped.
        let removed = before[i + 1..before.len().min(i + 33)].iter()
            .position(|unit| *unit == after[j]).map(|offset| offset + 1);
        let inserted = after[j + 1..after.len().min(j + 33)].iter()
            .position(|unit| *unit == before[i]).map(|offset| offset + 1);
        match (removed, inserted) {
            (Some(count), next) if next.is_none_or(|other| count <= other) => {
                for unit in &before[i..i + count] {
                    changed(Some(unit), None)?;
                }
                i += count;
            }
            (_, Some(count)) => {
                for unit in &after[j..j + count] {
                    changed(None, Some(unit))?;
                }
                j += count;
            }
            _ => {
                changed(Some(before[i]), Some(after[j]))?;
                i += 1;
                j += 1;
            }
        }
    }
    for unit in &before[i..] { changed(Some(unit), None)?; }
    for unit in &after[j..] { changed(None, Some(unit))?; }
    Some(())
}

fn scoped_paint_damage(before: &[PaintCmd], after: &[PaintCmd], scale: f32) -> Option<Vec<Rect>> {
    if !scale.is_finite() || scale <= 0.0 { return None; }
    let mut damage = Vec::new();
    scoped_damage_inner::<false>(before, after, scale, None, 0, &mut damage, &mut |_| None)?;
    Some(damage)
}

// The caller authenticates fonts and the eventual raster origin. Other damage
// callers deliberately retain the existing unsupported-text fallback.
pub(crate) fn simple_paint_damage_with_text_ink(
    before: &DisplayList, after: &DisplayList, scale: f32,
    mut text_ink: impl FnMut(&PaintCmd) -> Option<Rect>,
) -> Option<Vec<Rect>> {
    if let Some(damage) = simple_paint_damage(before, after, scale) {
        return Some(damage);
    }
    text_ink_paint_damage(before, after, scale, &mut text_ink)
}

#[cfg(test)]
mod list_marker_ink_tests {
    use super::*;
    use crate::renderer::display_list_replay::{self, list_marker_ink_test_command};
    use crate::types::Color;
    use cosmic_text::SwashCache;
    use tiny_skia::Pixmap;

    fn list(command: PaintCmd) -> DisplayList {
        let mut list = DisplayList::new();
        list.commands = vec![PaintCmd::BeginStackingContext { node_id: 7, z_index: 0 },
            PaintCmd::PushOpacity { alpha: 0.7 }, command,
            PaintCmd::PopOpacity, PaintCmd::EndStackingContext];
        list
    }

    #[test]
    fn list_marker_ink_global_damage_covers_exact_cold_pixel_changes_and_removal() {
        for scale in [1.0, 2.0] {
            for kind in 0..5 {
                for change in 0..4 {
                    let mut before = list(list_marker_ink_test_command(kind));
                    let mut after = before.clone();
                    if change == 2 {
                        after.commands.remove(2);
                    } else if let PaintCmd::ListMarker { x, y, text, color, image, .. } = &mut after.commands[2] {
                        *x += 3.625; *y += 27.375; *color = Color::rgb(20, 140, 80);
                        if change == 1 {
                            *text = "999. 日本語".into();
                            if kind == 4 {
                                *image = Some(crate::renderer::display_list::ImageRef::Owned(
                                    [30, 90, 0, 128].repeat(57 * 11), 57, 11));
                            }
                        }
                    }
                    if change == 3 {
                        // A sticky sidebar's viewport clip moves in document coordinates.
                        for (list, dy) in [(&mut before, 0.0), (&mut after, 20.0)] {
                            list.commands.insert(1, PaintCmd::PushClip {
                                rect: Rect::new(8.0, 10.0 + dy, 140.0, 70.0),
                                radius: [0.0; 4], radius_y: [0.0; 4],
                            });
                            let end = list.commands.len() - 1;
                            list.commands.insert(end, PaintCmd::PopClip);
                        }
                    }
                    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
                    let mut glyphs = SwashCache::new();
                    let bounds = simple_paint_damage_with_text_ink(&before, &after, scale, |cmd|
                        display_list_replay::text_command_ink_bounds(cmd, &mut fonts, &mut glyphs,
                            scale, (0.0, 0.0))).expect("canonical marker ink admitted");
                    assert!(!bounds.is_empty());
                    let mut old = Pixmap::new((180.0 * scale) as u32, (130.0 * scale) as u32).unwrap();
                    let mut cold = old.clone();
                    display_list_replay::replay_with_scroll(&before, &mut old, scale,
                        &mut fonts, &mut glyphs, 0.0, 0.0);
                    display_list_replay::replay_with_scroll(&after, &mut cold, scale,
                        &mut fonts, &mut glyphs, 0.0, 0.0);
                    let mut changes = 0;
                    for (index, (a, b)) in old.data().chunks_exact(4).zip(cold.data().chunks_exact(4)).enumerate() {
                        if a == b { continue; }
                        changes += 1;
                        let x = (index % old.width() as usize) as f32 + 0.5;
                        let y = (index / old.width() as usize) as f32 + 0.5;
                        assert!(bounds.iter().any(|r| r.contains(x / scale, y / scale)),
                            "kind={kind} change={change} DPR={scale} first uncovered pixel={x},{y} actual={a:?} cold={b:?}");
                    }
                    assert!(changes > 0);
                    // Replacing only certified pixels must reconstruct the exact cold surface.
                    let width = old.width() as usize;
                    for (index, (a, b)) in old.data_mut().chunks_exact_mut(4).zip(cold.data().chunks_exact(4)).enumerate() {
                        let x = (index % width) as f32 + 0.5;
                        let y = (index / width) as f32 + 0.5;
                        if bounds.iter().any(|r| r.contains(x / scale, y / scale)) { a.copy_from_slice(b); }
                    }
                    assert!(old.data() == cold.data(), "kind={kind} change={change} DPR={scale}");
                }
            }
        }
    }

    #[test]
    fn list_marker_ink_preserves_transform_mask_shadow_and_missing_font_proof_rejection() {
        for kind in ["transform", "mask", "shadow", "missing-font-proof", "unknown"] {
            let mut before = list(list_marker_ink_test_command(3));
            let mut after = before.clone();
            if let PaintCmd::ListMarker { y, marker_type, .. } = &mut after.commands[2] {
                *y += 20.0;
                if kind == "unknown" { *marker_type = 255; }
            }
            match kind {
                "transform" | "mask" => {
                    let (push, pop) = if kind == "transform" {
                        (PaintCmd::PushTransform { node_id: 9,
                            transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] }, PaintCmd::PopTransform)
                    } else {
                        (PaintCmd::PushMaskGroup { layers: Vec::new() }, PaintCmd::PopMask)
                    };
                    for list in [&mut before, &mut after] {
                        list.commands.insert(0, push.clone()); list.commands.push(pop.clone());
                    }
                }
                "shadow" => {
                    let shadow = PaintCmd::TextShadow {
                        font_synthesis: Default::default(), font_features: None,
                        x: 5.0, y: 20.0, text: "marker".into(), font_family: "sans-serif".into(),
                        font_size: 20.0, font_weight: 400, font_style: 0, font_stretch: 100.0,
                        line_height: 25.0, color: Color::BLACK, blur: 3.0,
                        letter_spacing: 0.0, word_spacing: 0.0, small_caps: false,
                    };
                    before.commands.insert(2, shadow.clone()); after.commands.insert(2, shadow);
                    if let PaintCmd::TextShadow { y, .. } = &mut after.commands[2] { *y += 20.0; }
                }
                _ => {}
            }
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = SwashCache::new();
            let mut calls = 0;
            let damage = simple_paint_damage_with_text_ink(&before, &after, 1.0, |cmd| {
                calls += 1;
                if kind == "missing-font-proof" { None } else {
                    display_list_replay::text_command_ink_bounds(cmd, &mut fonts, &mut glyphs,
                        1.0, (0.0, 0.0))
                }
            });
            assert!(damage.is_none(), "kind={kind}");
            if kind == "transform" || kind == "mask" { assert_eq!(calls, 0); }
        }
    }
}

fn text_ink_paint_damage(
    before: &DisplayList, after: &DisplayList, scale: f32,
    text_ink: &mut dyn FnMut(&PaintCmd) -> Option<Rect>,
) -> Option<Vec<Rect>> {
    let _diagnostic = TextInkDiagnosticScope::enter(before, after);
    if !scale.is_finite() || scale <= 0.0 {
        return text_ink_reject::<true, _>("invalid_scale", None, 0);
    }
    let mut damage = Vec::new();
    scoped_damage_inner::<true>(&before.commands, &after.commands, scale,
        None, 0, &mut damage, text_ink)?;
    let filtered = backdrop_output_damage([&before.commands, &after.commands], &damage, scale,
        FixedBackdrops::Reject)
        .or_else(|| text_ink_reject::<true, _>("backdrop_sampling_space", None, 0))?;
    damage.extend(filtered);
    Some(damage)
}

#[derive(Clone, Copy)]
struct TextInkDiagnosticContext {
    before: (usize, usize),
    after: (usize, usize),
    emitted: bool,
}

thread_local! {
    static TEXT_INK_DIAGNOSTIC: std::cell::Cell<Option<TextInkDiagnosticContext>> =
        const { std::cell::Cell::new(None) };
}

struct TextInkDiagnosticScope(Option<Option<TextInkDiagnosticContext>>);

impl TextInkDiagnosticScope {
    fn enter(before: &DisplayList, after: &DisplayList) -> Self {
        if !crate::profile::is_enabled() || !paint_damage_trace_enabled() { return Self(None); }
        Self(Some(TEXT_INK_DIAGNOSTIC.with(|state| state.replace(Some(TextInkDiagnosticContext {
            before: (before.commands.as_ptr() as usize, before.commands.len()),
            after: (after.commands.as_ptr() as usize, after.commands.len()),
            emitted: false,
        })))))
    }
}

impl Drop for TextInkDiagnosticScope {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            TEXT_INK_DIAGNOSTIC.with(|state| state.set(previous));
        }
    }
}

// One first failure per proof attempt under --profile + the existing trace flag.
// Default operation performs no formatting, allocation or diagnostic TLS access.
fn text_ink_reject<const ENABLED: bool, T>(
    reason: &'static str, command: Option<&PaintCmd>, depth: usize,
) -> Option<T> {
    if ENABLED && crate::profile::is_enabled() && paint_damage_trace_enabled() {
        TEXT_INK_DIAGNOSTIC.with(|state| {
            let Some(mut context) = state.get().filter(|context| !context.emitted) else { return; };
            context.emitted = true;
            state.set(Some(context));
            let location = command.and_then(|command| {
                let address = command as *const PaintCmd as usize;
                [("before", context.before), ("after", context.after)].into_iter()
                    .find_map(|(side, (base, count))| {
                        let offset = address.checked_sub(base)?;
                        let size = std::mem::size_of::<PaintCmd>();
                        (offset % size == 0 && offset / size < count).then_some((side, offset / size))
                    })
            });
            let kind = damage_command_name(command);
            let text_flags = command.and_then(|command| match command {
                PaintCmd::Text { decoration, selection, x, y, font_size, line_height, .. } =>
                    Some(serde_json::json!({"selection":selection.is_some(),
                        "underline":decoration.underline,"overline":decoration.overline,
                        "strikethrough":decoration.strikethrough,"x":x,"y":y,
                        "font_size":font_size,"line_height":line_height})),
                _ => None,
            });
            let transform = command.and_then(|command| match command {
                PaintCmd::PushTransform { transform, .. } => Some(*transform),
                _ => None,
            });
            eprintln!("[webcore text-ink-reject] {}", serde_json::json!({
                "reason":reason,"depth":depth,"location":location,"command_kind":kind,
                "text_flags":text_flags,"transform":transform,
            }));
        });
    }
    None
}

fn scoped_damage_inner<const TEXT_INK: bool>(
    before: &[PaintCmd], after: &[PaintCmd], scale: f32, clip: Option<Rect>,
    depth: usize, damage: &mut Vec<Rect>,
    text_ink: &mut dyn FnMut(&PaintCmd) -> Option<Rect>,
) -> Option<()> {
    if depth >= 64 { return text_ink_reject::<TEXT_INK, _>("scope_depth", before.first(), depth); }
    let before = paint_damage_units_in_scopes(before, true, true)
        .or_else(|| text_ink_reject::<TEXT_INK, _>("malformed_before_scopes", before.first(), depth))?;
    let after = paint_damage_units_in_scopes(after, true, true)
        .or_else(|| text_ink_reject::<TEXT_INK, _>("malformed_after_scopes", after.first(), depth))?;
    diff_paint_units(&before, &after, true, |a, b| {
        if let (Some(a), Some(b)) = (a, b)
            && a.len() > 1 && b.len() > 1 && a.first() == b.first()
        {
            let child_clip = damage_scope_clip(&a[0], clip).or_else(||
                text_ink_reject::<TEXT_INK, _>("paired_scope_coordinate_space", a.first(), depth))?;
            let Some((tx, ty)) = sticky_patch_offset(&a[0]) else {
                return scoped_damage_inner::<TEXT_INK>(&a[1..a.len() - 1], &b[1..b.len() - 1],
                    scale, child_clip, depth + 1, damage, text_ink);
            };
            let mut inner = Vec::new();
            scoped_damage_inner::<TEXT_INK>(&a[1..a.len() - 1], &b[1..b.len() - 1],
                scale, child_clip, depth + 1, &mut inner, text_ink)?;
            damage.extend(inner.into_iter().map(|rect| Rect::new(rect.x + tx, rect.y + ty, rect.w, rect.h)));
            return Some(());
        }
        for unit in a.into_iter().chain(b) {
            damage.push(scoped_unit_bounds_with_text::<false, TEXT_INK>(
                unit, scale, clip, depth + 1, text_ink)?);
        }
        Some(())
    })
}

// Only these scopes preserve document-space ink. Spatial effects and fixed
// coordinates are kept atomic and continue to require the existing fallback.
fn damage_scope_clip(command: &PaintCmd, clip: Option<Rect>) -> Option<Option<Rect>> {
    if let Some((tx, ty)) = sticky_patch_offset(command) {
        return Some(clip.map(|clip| Rect::new(clip.x - tx, clip.y - ty, clip.w, clip.h)));
    }
    match command {
        PaintCmd::BeginStackingContext { .. } => Some(clip),
        PaintCmd::PushOpacity { alpha } if alpha.is_finite() => Some(clip),
        PaintCmd::PushClip { rect, radius, radius_y } => {
            if rect.w < 0.0 || rect.h < 0.0 || ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
                .iter().chain(radius).chain(radius_y).all(|value| value.is_finite()) { return None; }
            Some(Some(clip.map_or(*rect, |outer| {
                let x = outer.x.max(rect.x);
                let y = outer.y.max(rect.y);
                Rect::new(x, y, (outer.right().min(rect.right()) - x).max(0.0),
                    (outer.bottom().min(rect.bottom()) - y).max(0.0))
            })))
        }
        _ => None,
    }
}

/// Translation of a sticky patch scope (`PushTransform { node_id: 0 }`): its
/// subtree's ink moves by exactly this offset. Node transforms are excluded
/// because replay may substitute their sampled animation values.
fn sticky_patch_offset(command: &PaintCmd) -> Option<(f32, f32)> {
    match command {
        PaintCmd::PushTransform { node_id: 0, transform }
            if transform[..4] == [1.0, 0.0, 0.0, 1.0]
                && transform[4].is_finite() && transform[5].is_finite() =>
            Some((transform[4], transform[5])),
        _ => None,
    }
}

fn identity_paint_transform(command: &PaintCmd) -> bool {
    matches!(command, PaintCmd::PushTransform { transform, .. }
        if *transform == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
}

fn scoped_unit_bounds_impl<const IDENTITY_TRANSFORMS: bool>(
    unit: &[PaintCmd], scale: f32, clip: Option<Rect>, depth: usize,
) -> Option<Rect> {
    scoped_unit_bounds_with_text::<IDENTITY_TRANSFORMS, false>(
        unit, scale, clip, depth, &mut |_| None)
}

fn scoped_unit_bounds_with_text<const IDENTITY_TRANSFORMS: bool, const TEXT_INK: bool>(
    unit: &[PaintCmd], scale: f32, clip: Option<Rect>, depth: usize,
    text_ink: &mut dyn FnMut(&PaintCmd) -> Option<Rect>,
) -> Option<Rect> {
    if depth >= 64 { return text_ink_reject::<TEXT_INK, _>("unit_depth", unit.first(), depth); }
    if unit.len() == 1 {
        if TEXT_INK && let Some(bounds) = (ClippedTextDamageUnit {
            commands: unit, context: 0, clip,
        }).damage(scale) { return Some(bounds); }
        if TEXT_INK && matches!(&unit[0], PaintCmd::Text { .. } | PaintCmd::ListMarker { .. }) {
            if let PaintCmd::Text { selection, decoration, .. } = &unit[0]
                && (selection.is_some() || decoration.has_lines())
            { return text_ink_reject::<TEXT_INK, _>("text_selection_or_decoration", unit.first(), depth); }
            // The original clipped-text path was already tried. New unbounded
            // text and marker support requires the resolver's canonical ink proof.
            let ink = text_ink(&unit[0]).or_else(||
                text_ink_reject::<TEXT_INK, _>("glyph_ink_resolver", unit.first(), depth))?;
            if ![ink.x, ink.y, ink.w, ink.h, ink.right(), ink.bottom()]
                .iter().all(|v| v.is_finite()) || ink.w < 0.0 || ink.h < 0.0
            { return text_ink_reject::<TEXT_INK, _>("invalid_glyph_ink", unit.first(), depth); }
            if ink.w == 0.0 || ink.h == 0.0 { return Some(Rect::default()); }
            return Some(clip.map_or(ink, |clip| {
                let x = ink.x.max(clip.x);
                let y = ink.y.max(clip.y);
                Rect::new(x, y, (ink.right().min(clip.right()) - x).max(0.0),
                    (ink.bottom().min(clip.bottom()) - y).max(0.0))
            }));
        }
        if TEXT_INK && matches!(&unit[0], PaintCmd::TextShadow { .. }) {
            return text_ink_reject::<TEXT_INK, _>("unbounded_text_shadow", unit.first(), depth);
        }
        return ClippedTextDamageUnit { commands: unit, context: 0, clip }.damage(scale)
            .or_else(|| text_ink_reject::<TEXT_INK, _>("unsupported_bounded_command", unit.first(), depth));
    }
    let offset = sticky_patch_offset(unit.first()?);
    let child_clip = if IDENTITY_TRANSFORMS && identity_paint_transform(unit.first()?) {
        if !matches!(unit.last(), Some(PaintCmd::PopTransform)) { return None; }
        clip
    } else {
        damage_scope_clip(unit.first()?, clip).or_else(||
            text_ink_reject::<TEXT_INK, _>("unit_scope_coordinate_space", unit.first(), depth))?
    };
    let children = paint_damage_units_in_scopes(&unit[1..unit.len() - 1], true, true)
        .or_else(|| text_ink_reject::<TEXT_INK, _>("malformed_child_scopes", unit.first(), depth))?;
    let mut bounds: Option<Rect> = None;
    for child in children {
        let rect = scoped_unit_bounds_with_text::<IDENTITY_TRANSFORMS, TEXT_INK>(
            child, scale, child_clip, depth + 1, text_ink)?;
        bounds = Some(bounds.map_or(rect, |old| {
            let x = old.x.min(rect.x);
            let y = old.y.min(rect.y);
            Rect::new(x, y, old.right().max(rect.right()) - x, old.bottom().max(rect.bottom()) - y)
        }));
    }
    Some(match (bounds, offset) {
        (Some(bounds), Some((tx, ty))) => Rect::new(bounds.x + tx, bounds.y + ty, bounds.w, bounds.h),
        (bounds, _) => bounds.unwrap_or_default(),
    })
}

fn bounded_paint_unit_damage(unit: &[PaintCmd], scale: f32) -> Option<Rect> {
    bounded_paint_unit_damage_at_depth(unit, scale, 0)
}

fn bounded_paint_unit_damage_at_depth(unit: &[PaintCmd], scale: f32, depth: usize) -> Option<Rect> {
    if !scale.is_finite() || scale <= 0.0 { return None; }
    if depth >= 64 { return None; }
    if let [command] = unit {
        return bounded_command_damage(command, scale);
    }
    // Opacity cannot expand ink. Bound the complete old/new group so adding,
    // removing or changing its alpha never hides damage outside one child.
    let (PaintCmd::PushOpacity { alpha }, Some(PaintCmd::PopOpacity)) =
        (unit.first()?, unit.last()) else { return None; };
    if !alpha.is_finite() { return None; }
    let units = paint_damage_units_with_opacity(&unit[1..unit.len() - 1], true)?;
    let mut bounds: Option<Rect> = None;
    for child in units {
        if matches!(child, [PaintCmd::PushClip { .. } | PaintCmd::PopClip
            | PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. }
            | PaintCmd::BeginStackingContext { .. } | PaintCmd::EndStackingContext]) {
            continue;
        }
        let rect = bounded_paint_unit_damage_at_depth(child, scale, depth + 1)?;
        bounds = Some(bounds.map_or(rect, |old| {
            let x = old.x.min(rect.x);
            let y = old.y.min(rect.y);
            Rect::new(x, y, old.right().max(rect.right()) - x,
                old.bottom().max(rect.bottom()) - y)
        }));
    }
    let bounds = bounds.unwrap_or_default();
    [bounds.x, bounds.y, bounds.w, bounds.h, bounds.right(), bounds.bottom()]
        .iter().all(|value| value.is_finite()).then_some(bounds)
}

struct ClippedTextDamageUnit<'a> {
    commands: &'a [PaintCmd],
    context: usize,
    clip: Option<Rect>,
}

impl ClippedTextDamageUnit<'_> {
    fn same_as(&self, other: &Self) -> bool {
        self.context == other.context && self.commands == other.commands
    }

    fn damage(&self, scale: f32) -> Option<Rect> {
        let [command] = self.commands else { return None; };
        if let Some(bounds) = bounded_command_damage(command, scale) { return Some(bounds); }
        if !matches!(command, PaintCmd::Text { .. } | PaintCmd::TextShadow { .. }) { return None; }
        let clip = self.clip?;
        // Clip support, not glyph ink: cover every potentially nonzero edge
        // pixel and round outwards in the same document/device coordinate space.
        let edges = [clip.x * scale, clip.y * scale, clip.right() * scale, clip.bottom() * scale];
        if !edges.iter().all(|edge| edge.is_finite()) { return None; }
        let x = (edges[0].floor() - 2.0) / scale;
        let y = (edges[1].floor() - 2.0) / scale;
        let right = (edges[2].ceil() + 2.0) / scale;
        let bottom = (edges[3].ceil() + 2.0) / scale;
        let bounds = Rect::new(x, y, right - x, bottom - y);
        [x, y, right, bottom, bounds.w, bounds.h].iter()
            .all(|value| value.is_finite()).then_some(bounds)
    }
}

fn clipped_text_damage_contexts<'a>(
    units: &[&'a [PaintCmd]],
    fixed_viewport: bool,
) -> Option<(Vec<ClippedTextDamageUnit<'a>>, Vec<&'a PaintCmd>)> {
    let mut result = Vec::with_capacity(units.len());
    let mut headers = Vec::new();
    let mut stack = vec![(None::<Rect>, false)];
    for &commands in units {
        let (clip, blocked) = *stack.last()?;
        let mut next = (clip, blocked);
        let mut push = false;
        let mut pop = false;
        if let [command] = commands {
            match command {
                PaintCmd::PushClip { rect, radius, radius_y } => {
                    if rect.w < 0.0 || rect.h < 0.0
                        || ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom()]
                            .iter().chain(radius).chain(radius_y).all(|value| value.is_finite()) {
                        return None;
                    }
                    next.0 = Some(clip.map_or(*rect, |outer| {
                        let x = outer.x.max(rect.x);
                        let y = outer.y.max(rect.y);
                        Rect::new(x, y, (outer.right().min(rect.right()) - x).max(0.0),
                            (outer.bottom().min(rect.bottom()) - y).max(0.0))
                    }));
                    push = true;
                }
                PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. } => {
                    next.1 = true;
                    push = true;
                }
                PaintCmd::BeginFixedPosition => {
                    next.1 |= !fixed_viewport;
                    push = true;
                }
                PaintCmd::PushOpacity { .. } | PaintCmd::BeginStackingContext { .. } => push = true,
                PaintCmd::PopClip | PaintCmd::PopOpacity | PaintCmd::EndStackingContext
                | PaintCmd::EndFixedPosition => pop = true,
                _ => {}
            }
            if push || pop { headers.push(command); }
        }
        result.push(ClippedTextDamageUnit {
            commands, context: headers.len(), clip: (!blocked).then_some(clip).flatten(),
        });
        if push { stack.push(next); }
        if pop { stack.pop()?; }
    }
    // Complex effect units are already validated and kept atomic by
    // paint_damage_units; a changed one never supplies a text damage bound.
    (stack.len() == 1).then_some((result, headers))
}

fn clipped_text_unit_damage(before: &[&[PaintCmd]], after: &[&[PaintCmd]], scale: f32, fixed_viewport: bool) -> Option<Vec<Rect>> {
    if !scale.is_finite() || scale <= 0.0 { return None; }
    let (before, before_headers) = clipped_text_damage_contexts(before, fixed_viewport)?;
    let (after, after_headers) = clipped_text_damage_contexts(after, fixed_viewport)?;
    if before_headers != after_headers {
        if paint_damage_trace_enabled() {
            let mismatch = before_headers.iter().zip(&after_headers)
                .position(|(a, b)| a != b).unwrap_or(before_headers.len().min(after_headers.len()));
            eprintln!("[webcore paint-damage] scope-mismatch slot={} old={:?} new={:?} headers={}/{}",
                mismatch, before_headers.get(mismatch), after_headers.get(mismatch),
                before_headers.len(), after_headers.len());
        }
        return None;
    }
    let mut damage = Vec::new();
    if before.len() == after.len() {
        for (a, b) in before.iter().zip(&after) {
            if a.same_as(b) { continue; }
            damage.push(a.damage(scale)?);
            damage.push(b.damage(scale)?);
        }
    } else {
        let prefix = before.iter().zip(&after).take_while(|(a, b)| a.same_as(b)).count();
        let suffix = before[prefix..].iter().rev().zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| a.same_as(b)).count();
        for unit in before[prefix..before.len() - suffix].iter()
            .chain(&after[prefix..after.len() - suffix]) {
            damage.push(unit.damage(scale)?);
        }
    }
    Some(damage)
}

enum PaintCommandScope {
    Push { kind: u8, complex: bool },
    Pop(u8),
}

fn paint_command_scope(cmd: &PaintCmd) -> Option<PaintCommandScope> {
    let push = match cmd {
        PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. }
            | PaintCmd::PushClipSvgPath { .. } => Some((0, false)),
        PaintCmd::PushOpacity { .. } => Some((1, false)),
        PaintCmd::BeginStackingContext { .. } => Some((2, false)),
        PaintCmd::BeginFixedPosition => Some((3, false)),
        PaintCmd::PushTransform { .. } => Some((4, true)),
        PaintCmd::PushFilter { .. } => Some((5, true)),
        PaintCmd::PushMask { .. } | PaintCmd::PushMaskGroup { .. } => Some((6, true)),
        PaintCmd::PushBlendMode { .. } => Some((7, true)),
        PaintCmd::PushTextGradient { .. } => Some((8, true)),
        PaintCmd::PushTextStroke { .. } => Some((9, true)),
        PaintCmd::PushGlyphPaint { .. } => Some((10, true)),
        _ => None,
    };
    let pop = match cmd {
        PaintCmd::PopClip => Some(0), PaintCmd::PopOpacity => Some(1),
        PaintCmd::EndStackingContext => Some(2), PaintCmd::EndFixedPosition => Some(3),
        PaintCmd::PopTransform => Some(4), PaintCmd::PopFilter => Some(5),
        PaintCmd::PopMask => Some(6), PaintCmd::PopBlendMode => Some(7),
        PaintCmd::PopTextGradient => Some(8), PaintCmd::PopTextStroke => Some(9),
        PaintCmd::PopGlyphPaint => Some(10), _ => None,
    };
    push.map(|(kind, complex)| PaintCommandScope::Push { kind, complex })
        .or_else(|| pop.map(PaintCommandScope::Pop))
}

/// Validate before mutating: a malformed projection keeps its original replay.
fn prune_empty_projected_scopes(commands: &mut Vec<PaintCmd>) -> usize {
    #[cfg(test)]
    if KEEP_EMPTY_PROJECTED_SCOPES.with(|flag| flag.get()) { return 0; }
    let mut keep = vec![true; commands.len()];
    let mut stack: Vec<(usize, u8, bool)> = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        match paint_command_scope(command) {
            Some(PaintCommandScope::Push { kind, .. }) => stack.push((index, kind, false)),
            Some(PaintCommandScope::Pop(kind)) => {
                let Some((start, opened, has_paint)) = stack.pop() else { return 0; };
                if opened != kind { return 0; }
                // Fixed-coordinate wrappers stay intact even without paint.
                keep[start] = has_paint || kind == 3;
                keep[index] = keep[start];
                if let Some((_, _, parent_paint)) = stack.last_mut() {
                    *parent_paint |= has_paint;
                }
            }
            None => {
                if paint_segment_structure(command) { return 0; }
                if let Some((_, _, has_paint)) = stack.last_mut() { *has_paint = true; }
            }
        }
    }
    if !stack.is_empty() { return 0; }
    let removed = keep.iter().filter(|&&keep| !keep).count();
    if removed != 0 {
        let mut index = 0;
        commands.retain(|_| { let retain = keep[index]; index += 1; retain });
    }
    removed
}

/// Keep complex effects atomic: equal headers alone cannot establish that their
/// contents (or their transformed/blurred output bounds) stayed unchanged.
fn paint_damage_units(commands: &[PaintCmd]) -> Option<Vec<&[PaintCmd]>> {
    paint_damage_units_with_opacity(commands, false)
}

fn paint_damage_units_with_opacity(commands: &[PaintCmd], atomic_opacity: bool) -> Option<Vec<&[PaintCmd]>> {
    paint_damage_units_in_scopes(commands, atomic_opacity, false)
}

fn paint_damage_units_in_scopes(commands: &[PaintCmd], atomic_opacity: bool, atomic_scopes: bool) -> Option<Vec<&[PaintCmd]>> {
    let mut units = Vec::new();
    let mut stack = Vec::new();
    let mut atomic = None;
    for (index, cmd) in commands.iter().enumerate() {
        match paint_command_scope(cmd) {
            Some(PaintCommandScope::Push { kind, complex }) => {
                if (complex || atomic_scopes || (atomic_opacity && kind == 1)) && atomic.is_none() {
                    atomic = Some((index, stack.len()));
                }
                stack.push(kind);
            }
            Some(PaintCommandScope::Pop(kind)) => {
                if stack.pop() != Some(kind) { return None; }
                if let Some((start, depth)) = atomic
                    && stack.len() == depth {
                    units.push(&commands[start..=index]);
                    atomic = None;
                    continue;
                }
            }
            None => {}
        }
        if atomic.is_none() { units.push(&commands[index..=index]); }
    }
    if !stack.is_empty() || atomic.is_some() { return None; }
    Some(units)
}

fn bounded_command_damage(cmd: &PaintCmd, scale: f32) -> Option<Rect> {
    let (rect, inflate) = match cmd {
        PaintCmd::FillRect { rect, .. } | PaintCmd::BackgroundColor { rect, .. } => (*rect, 1.0),
        PaintCmd::Border { rect, .. }
        | PaintCmd::BorderImage { rect, .. }
        | PaintCmd::Image { rect, .. }
        | PaintCmd::ResizeGrip { rect, .. } => (*rect, 2.0),
        PaintCmd::Gradient { clip, .. } | PaintCmd::BackgroundImage { clip, .. } => (*clip, 2.0),
        // Filtered output stays inside the box; the sampling reach only decides
        // when other damage propagates into it (`backdrop_output_damage`).
        PaintCmd::BackdropFilter { rect, filters, .. } => {
            backdrop_sampling_region(*rect, filters, scale)?;
            (*rect, 2.0)
        }
        PaintCmd::HorizontalRule { .. } => (super::display_list_replay::cmd_bounds(cmd)?, 2.0),
        // Regional tile replay already relies on native control paint staying
        // within these bounds plus its 64px dirty cull margin.
        PaintCmd::FormElement { .. } => (super::display_list_replay::cmd_bounds(cmd)?, 64.0),
        // Outline rect already contains its offset and full used thickness.
        PaintCmd::Outline { rect, .. } => (*rect, 2.0),
        PaintCmd::BoxShadow {
            rect,
            offset_x,
            offset_y,
            blur,
            spread,
            inset,
            ..
        } => (
            box_shadow_damage_rect(*rect, *offset_x, *offset_y, *blur, *spread, *inset, scale),
            1.0,
        ),
        _ => return None,
    };
    if ![rect.x, rect.y, rect.w, rect.h, rect.right(), rect.bottom(), inflate]
        .iter().all(|v| v.is_finite()) || rect.w < 0.0 || rect.h < 0.0 { return None; }
    let damage = Rect::new(
        rect.x - inflate,
        rect.y - inflate,
        rect.w + inflate * 2.0,
        rect.h + inflate * 2.0,
    );
    [damage.x, damage.y, damage.w, damage.h, damage.right(), damage.bottom()]
        .iter().all(|v| v.is_finite()).then_some(damage)
}

fn box_shadow_damage_rect(
    rect: Rect,
    offset_x: f32,
    offset_y: f32,
    blur: f32,
    spread: f32,
    inset: bool,
    scale: f32,
) -> Rect {
    if inset {
        return rect;
    }
    // Replay allocates a blurred shadow with 4 * blur + 4 device pixels of
    // padding. Include the original box because replay clears its interior.
    let blur_pad = (blur.max(0.0) * 4.0 + 4.0) / scale.max(0.001);
    let reach = spread.abs() + blur_pad;
    let left = rect.x.min(rect.x + offset_x) - reach;
    let top = rect.y.min(rect.y + offset_y) - reach;
    let right = rect.right().max(rect.right() + offset_x) + reach;
    let bottom = rect.bottom().max(rect.bottom() + offset_y) + reach;
    Rect::new(left, top, right - left, bottom - top)
}

/// Document-space pixels a backdrop filter reads: its box plus the blur and
/// drop-shadow support replay samples around it (never less than replay's
/// `filter_sampling_padding`). `None` for filter kinds whose sampling extent
/// is unknown (projective warps, `url()` graphs) or non-finite parameters.
fn backdrop_sampling_region(
    rect: Rect, filters: &[(u8, f32, f32, f32, crate::types::Color)], scale: f32,
) -> Option<Rect> {
    if !scale.is_finite() || scale <= 0.0 || rect.w < 0.0 || rect.h < 0.0 { return None; }
    let (mut pad_x, mut pad_y) = (0.0f64, 0.0f64);
    for &(kind, value, dx, dy, _) in filters {
        if kind > 9 || !value.is_finite() || !dx.is_finite() || !dy.is_finite() { return None; }
        if kind == 0 || kind == 9 {
            // Unclamped full support never undercounts replay's reduced support.
            let support = f64::from(webcanvas::canvas::blur_support(value * scale)?);
            pad_x += support;
            pad_y += support;
            if kind == 9 {
                pad_x += f64::from((dx * scale).round().abs());
                pad_y += f64::from((dy * scale).round().abs());
            }
        }
    }
    let pad_x = (pad_x / f64::from(scale)) as f32 + 2.0;
    let pad_y = (pad_y / f64::from(scale)) as f32 + 2.0;
    let region = Rect::new(rect.x - pad_x, rect.y - pad_y, rect.w + 2.0 * pad_x, rect.h + 2.0 * pad_y);
    [region.x, region.y, region.w, region.h, region.right(), region.bottom()]
        .iter().all(|value| value.is_finite()).then_some(region)
}

/// How backdrop filters inside a fixed scope relate to the damage space.
#[derive(Clone, Copy, PartialEq)]
enum FixedBackdrops {
    /// The whole list is in one coordinate space (a fixed viewport layer).
    SameSpace,
    /// Fixed backdrops move with the viewport and are damaged separately.
    Skip,
    /// Viewport-space boxes cannot be compared with document damage.
    Reject,
}

/// Boxes of backdrop filters whose sampling region touches `damage`, iterated
/// to a fixpoint so a refiltered box that feeds a later backdrop propagates
/// too. `None` when a backdrop's document position is unknown (node
/// transforms, which replay may re-sample) or its reach is unbounded.
fn backdrop_output_damage(
    lists: [&[PaintCmd]; 2], damage: &[Rect], scale: f32, fixed: FixedBackdrops,
) -> Option<Vec<Rect>> {
    let mut backdrops: Vec<(Rect, Rect)> = Vec::new();
    for commands in lists {
        let mut offsets: Vec<Option<(f32, f32)>> = Vec::new();
        let mut fixed_depth = 0usize;
        for command in commands {
            match command {
                PaintCmd::PushTransform { .. } => offsets.push(sticky_patch_offset(command)),
                PaintCmd::PopTransform => { offsets.pop(); }
                PaintCmd::BeginFixedPosition => fixed_depth += 1,
                PaintCmd::EndFixedPosition => fixed_depth = fixed_depth.saturating_sub(1),
                PaintCmd::BackdropFilter { rect, filters, .. } => {
                    if super::display_list::backdrop_filters_are_noop(filters) { continue; }
                    match fixed {
                        FixedBackdrops::Skip if fixed_depth > 0 => continue,
                        FixedBackdrops::Reject if fixed_depth > 0 => return None,
                        _ => {}
                    }
                    let (mut tx, mut ty) = (0.0, 0.0);
                    for offset in &offsets {
                        let (dx, dy) = (*offset)?;
                        tx += dx;
                        ty += dy;
                    }
                    let moved = Rect::new(rect.x + tx, rect.y + ty, rect.w, rect.h);
                    let input = backdrop_sampling_region(moved, filters, scale)?;
                    let output = Rect::new(moved.x - 2.0, moved.y - 2.0, moved.w + 4.0, moved.h + 4.0);
                    backdrops.push((input, output));
                }
                _ => {}
            }
        }
    }
    let mut added = Vec::new();
    let mut pending = vec![true; backdrops.len()];
    loop {
        let mut progressed = false;
        for (index, (input, output)) in backdrops.iter().enumerate() {
            if !pending[index] { continue; }
            if damage.iter().chain(&added).any(|rect| rects_overlap(rect, input)) {
                added.push(*output);
                pending[index] = false;
                progressed = true;
            }
        }
        if !progressed { return Some(added); }
    }
}

fn rects_overlap(a: &Rect, b: &Rect) -> bool {
    a.w > 0.0 && a.h > 0.0 && b.w > 0.0 && b.h > 0.0
        && a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn paint_segment_structure(cmd: &PaintCmd) -> bool {
    matches!(
        cmd,
        PaintCmd::BeginFixedPosition
            | PaintCmd::EndFixedPosition
            | PaintCmd::PushClip { .. }
            | PaintCmd::PopClip
            | PaintCmd::PushClipPath { .. }
            | PaintCmd::PushClipSvgPath { .. }
            | PaintCmd::PushTransform { .. }
            | PaintCmd::PopTransform
            | PaintCmd::PushOpacity { .. }
            | PaintCmd::PopOpacity
            | PaintCmd::PushFilter { .. }
            | PaintCmd::PopFilter
            | PaintCmd::PushMask { .. }
            | PaintCmd::PushMaskGroup { .. }
            | PaintCmd::PopMask
            | PaintCmd::PushBlendMode { .. }
            | PaintCmd::PopBlendMode
            | PaintCmd::PushTextGradient { .. }
            | PaintCmd::PopTextGradient
            | PaintCmd::PushTextStroke { .. }
            | PaintCmd::PopTextStroke
            | PaintCmd::PushGlyphPaint { .. }
            | PaintCmd::PopGlyphPaint
            | PaintCmd::BeginStackingContext { .. }
            | PaintCmd::EndStackingContext
    )
}

/// Unique layer identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct LayerId(pub u32);

/// A compositing layer — owns a portion of the display that can be
/// independently scrolled, transformed, or opacity-adjusted.
#[derive(Clone, Debug)]
pub struct CompositorLayer {
    pub id: LayerId,
    /// DOM node that created this layer (for hit-testing).
    pub node_id: u32,
    /// Bounds in parent layer coordinates.
    pub bounds: Rect,
    /// Scroll offset — applied to all content in this layer.
    pub scroll_x: f32,
    pub scroll_y: f32,
    /// Maximum scroll extent.
    pub scroll_width: f32,
    pub scroll_height: f32,
    /// Transform relative to parent layer (2D affine: [a, b, c, d, e, f]).
    pub transform: [f32; 6],
    /// Opacity (0.0 = transparent, 1.0 = opaque).
    pub opacity: f32,
    /// Whether this layer's content needs re-rasterization.
    pub needs_raster: bool,
    /// Whether this layer clips its children (overflow:hidden/scroll/auto).
    pub clips: bool,
    /// Child layers (painted on top of this layer).
    pub children: Vec<LayerId>,
    /// Reason this layer was created (for debugging).
    pub reason: LayerReason,
}

/// Why a layer was created — for debugging and optimization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerReason {
    /// Root layer (the document).
    Root,
    /// position:fixed — stays in place during scroll.
    Fixed,
    /// overflow:scroll/auto — content scrolls independently.
    ScrollContainer,
    /// CSS transform (non-identity).
    Transform,
    /// opacity < 1.0.
    Opacity,
    /// will-change hint.
    WillChange,
    /// CSS filter.
    Filter,
}

impl CompositorLayer {
    pub fn new(id: LayerId, node_id: u32, bounds: Rect, reason: LayerReason) -> Self {
        Self {
            id,
            node_id,
            bounds,
            scroll_x: 0.0,
            scroll_y: 0.0,
            scroll_width: 0.0,
            scroll_height: 0.0,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], // identity
            opacity: 1.0,
            needs_raster: true,
            clips: false,
            children: Vec::new(),
            reason,
        }
    }

    /// Is this the identity transform?
    pub fn has_transform(&self) -> bool {
        let [a, b, c, d, e, f] = self.transform;
        (a - 1.0).abs() > 0.001
            || b.abs() > 0.001
            || c.abs() > 0.001
            || (d - 1.0).abs() > 0.001
            || e.abs() > 0.001
            || f.abs() > 0.001
    }

    /// Is this layer scrollable?
    pub fn is_scrollable(&self) -> bool {
        self.scroll_height > self.bounds.h || self.scroll_width > self.bounds.w
    }
}

/// The compositor manages all layers and handles compositing.
#[derive(Clone, Debug)]
pub struct Compositor {
    /// All layers, indexed by LayerId.
    layers: Vec<CompositorLayer>,
    /// Root layer (always layers[0]).
    root: LayerId,
    /// Next layer ID to assign.
    next_id: u32,
}

impl Compositor {
    pub fn new() -> Self {
        let root = CompositorLayer::new(
            LayerId(0),
            0,
            Rect::new(0.0, 0.0, 0.0, 0.0),
            LayerReason::Root,
        );
        Self {
            layers: vec![root],
            root: LayerId(0),
            next_id: 1,
        }
    }

    /// Build the layer tree from the DOM after layout.
    /// Walks the DOM tree and creates layers for elements that need them.
    pub fn build_layers(&mut self, root: &WebCore, viewport_w: f32, viewport_h: f32) {
        self.layers.clear();
        self.next_id = 0;

        // Root layer covers the viewport
        let root_layer = self.alloc_layer(
            0,
            Rect::new(0.0, 0.0, viewport_w, viewport_h),
            LayerReason::Root,
        );
        self.root = root_layer;

        // Walk DOM and create child layers
        self.build_layers_walk(root, root_layer);
    }

    fn build_layers_walk(&mut self, node: &WebCore, parent_layer: LayerId) {
        use crate::types::*;

        if matches!(node.used_display(), Display::None) {
            return;
        }

        let needs_layer = self.needs_own_layer(node);

        let current_layer = if let Some(reason) = needs_layer {
            let layer = self.alloc_layer(node.node_id, node.layout.border_rect, reason);

            // Set layer properties from node style
            if let Some(l) = self.get_mut(layer) {
                l.opacity = node.style.effects.opacity;
                l.clips = matches!(
                    node.style.box_.overflow_x,
                    Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
                ) || matches!(
                    node.style.box_.overflow_y,
                    Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
                );

                if l.clips {
                    l.scroll_width = node.layout.scroll_width;
                    l.scroll_height = node.layout.scroll_height;
                }

                // Parse transform
                if !node.style.effects.transform.is_empty() {
                    // Basic transform support — extract translate/scale
                    // Full matrix parsing would go here
                    l.transform = parse_transform_basic(
                        &node.style.effects.transform,
                        node.layout.border_rect.w,
                        node.layout.border_rect.h,
                    );
                }
            }

            // Add as child of parent
            if let Some(parent) = self.get_mut(parent_layer) {
                parent.children.push(layer);
            }
            layer
        } else {
            parent_layer
        };

        // Recurse into children
        for child in &node.children {
            self.build_layers_walk(child, current_layer);
        }
    }

    /// Determine if a node needs its own compositing layer.
    fn needs_own_layer(&self, node: &WebCore) -> Option<LayerReason> {
        use crate::types::*;

        // position:fixed — always gets own layer
        if node.style.box_.position == Position::Fixed {
            return Some(LayerReason::Fixed);
        }

        // overflow:scroll/auto — scroll container
        if matches!(node.style.box_.overflow_x, Overflow::Scroll | Overflow::Auto)
            || matches!(node.style.box_.overflow_y, Overflow::Scroll | Overflow::Auto)
        {
            return Some(LayerReason::ScrollContainer);
        }

        // CSS transform
        if !node.style.effects.transform.is_empty() {
            return Some(LayerReason::Transform);
        }

        // opacity < 1.0
        if node.style.effects.opacity < 0.999 {
            return Some(LayerReason::Opacity);
        }

        // CSS filter
        if !node.style.rare().filter.is_empty() {
            return Some(LayerReason::Filter);
        }

        None
    }

    /// Allocate a new layer.
    fn alloc_layer(&mut self, node_id: u32, bounds: Rect, reason: LayerReason) -> LayerId {
        let id = LayerId(self.next_id);
        self.next_id += 1;
        self.layers
            .push(CompositorLayer::new(id, node_id, bounds, reason));
        id
    }

    /// Get a layer by ID.
    pub fn get(&self, id: LayerId) -> Option<&CompositorLayer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// Get a mutable layer by ID.
    pub fn get_mut(&mut self, id: LayerId) -> Option<&mut CompositorLayer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    /// Get the root layer.
    pub fn root_layer(&self) -> &CompositorLayer {
        self.get(self.root).unwrap()
    }

    /// Number of layers.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Update scroll offset for a layer. Returns true if changed.
    /// This is a compositor-only operation — no layout or paint needed.
    pub fn scroll_layer(&mut self, layer_id: LayerId, dx: f32, dy: f32) -> bool {
        if let Some(layer) = self.get_mut(layer_id) {
            let max_x = (layer.scroll_width - layer.bounds.w).max(0.0);
            let max_y = (layer.scroll_height - layer.bounds.h).max(0.0);
            let new_x = (layer.scroll_x + dx).max(0.0).min(max_x);
            let new_y = (layer.scroll_y + dy).max(0.0).min(max_y);
            if (new_x - layer.scroll_x).abs() > 0.01 || (new_y - layer.scroll_y).abs() > 0.01 {
                layer.scroll_x = new_x;
                layer.scroll_y = new_y;
                return true;
            }
        }
        false
    }

    /// Update opacity for a layer. Returns true if changed.
    /// Compositor-only — no repaint needed.
    pub fn set_layer_opacity(&mut self, layer_id: LayerId, opacity: f32) -> bool {
        if let Some(layer) = self.get_mut(layer_id) {
            if (layer.opacity - opacity).abs() > 0.001 {
                layer.opacity = opacity;
                return true;
            }
        }
        false
    }

    /// Find the layer containing a document-space point.
    /// Used for scroll routing — determines which scroll container handles a scroll event.
    pub fn hit_test_layer(&self, doc_x: f32, doc_y: f32) -> LayerId {
        self.hit_test_walk(self.root, doc_x, doc_y)
    }

    fn hit_test_walk(&self, layer_id: LayerId, x: f32, y: f32) -> LayerId {
        if let Some(layer) = self.get(layer_id) {
            // Check children in reverse order (topmost first)
            for &child_id in layer.children.iter().rev() {
                let result = self.hit_test_walk(child_id, x, y);
                if result != self.root {
                    return result;
                }
            }
            // Check this layer
            let lx = x - layer.bounds.x + layer.scroll_x;
            let ly = y - layer.bounds.y + layer.scroll_y;
            if lx >= 0.0 && ly >= 0.0 && lx <= layer.bounds.w && ly <= layer.bounds.h {
                if layer.is_scrollable() {
                    return layer_id;
                }
            }
        }
        self.root
    }

    /// Mark all layers as needing re-rasterization (after layout change).
    pub fn invalidate_all(&mut self) {
        for layer in &mut self.layers {
            layer.needs_raster = true;
        }
    }

    /// Mark a specific layer as needing re-rasterization.
    pub fn invalidate_layer(&mut self, layer_id: LayerId) {
        if let Some(layer) = self.get_mut(layer_id) {
            layer.needs_raster = true;
        }
    }
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

/// Basic transform parsing — extracts translate and scale from CSS transform string.
fn parse_transform_basic(transform: &str, w: f32, h: f32) -> [f32; 6] {
    let mut result = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]; // identity

    for part in transform.split(')') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }

        if let Some(args) = part
            .strip_prefix("translate(")
            .or_else(|| part.strip_prefix("translateX("))
        {
            let vals: Vec<f32> = args
                .split(',')
                .enumerate()
                .filter_map(|(axis, s)| length(s, if axis == 0 { w } else { h }))
                .collect();
            if !vals.is_empty() {
                result[4] += vals[0];
            }
            if vals.len() > 1 {
                result[5] += vals[1];
            }
        } else if let Some(args) = part.strip_prefix("translateY(") {
            if let Some(v) = length(args, h) {
                result[5] += v;
            }
        } else if let Some(args) = part.strip_prefix("scale(") {
            let vals: Vec<f32> = args
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            if !vals.is_empty() {
                result[0] *= vals[0];
                result[3] *= vals.get(1).copied().unwrap_or(vals[0]);
            }
        }
    }

    result
}

/// One `<length-percentage>` from a transform function.
///
/// **A percentage translate resolves against the element's OWN box** — the
/// reference box, per css-transforms-1 §3: `translateX(50%)` is half this
/// element's width, not half the viewport's. That is what the `w`/`h`
/// parameters are for, and this is the piece that was missing: they were
/// accepted, passed down from the layer builder, and never read, so every
/// percentage translate silently parsed as nothing and the element did not
/// move at all.
fn length(text: &str, reference: f32) -> Option<f32> {
    let text = text.trim();
    match text.strip_suffix('%') {
        Some(pct) => pct
            .trim()
            .parse::<f32>()
            .ok()
            .map(|p| p / 100.0 * reference),
        None => text.trim_end_matches("px").trim().parse::<f32>().ok(),
    }
}

#[cfg(test)]
mod sticky_contents_ink_probe_tests {
    use super::*;
    use super::super::{Renderer, text_ink_at_retained_origins};

    #[derive(Clone, Copy, Debug)]
    enum Case { Anchors, RotatedDisclosure, NativeDisclosure }

    fn fixture(case: Case) -> String {
        // Neutralized saved sidebar rules: paint-contained column, pinned
        // scrollport, nested stacking, normal block anchors and a sticky fade.
        // No remote assets, scripts, animations or page-specific selectors.
        let disclosure = match case {
            Case::Anchors => "<span id=disclosure class=disclosure>+</span>",
            Case::RotatedDisclosure => "<span id=disclosure class='disclosure rotated'>+</span>",
            Case::NativeDisclosure => "<button id=disclosure class=disclosure type=button aria-label='Toggle section'>+</button>",
        };
        let links = (0..18).map(|index| format!(
            "<li><a href='#section-{index}'><span>Section {index} with ordinary link text</span></a></li>"))
            .collect::<String>();
        let body = (0..40).map(|index| format!(
            "<section id=section-{index}><h2>Section {index}</h2><p>Unchanged article body with an <a href='#section-0'>ordinary anchor</a> and enough offscreen content to occupy distant tiles.</p></section>"))
            .collect::<String>();
        format!("<!doctype html><style>\
            html{{scrollbar-width:none}}body{{margin:0;background:white;color:#202122;font:16px/24px 'Rune Cache Fixture'}}\
            #page{{display:grid;grid-template-columns:220px 1fr;gap:40px;min-height:9000px}}\
            #column{{contain:paint;margin-top:44.8px;border-top:1px solid transparent}}\
            #sidebar{{position:sticky;top:24px;overflow:hidden auto;max-height:calc(100vh - 48px);box-sizing:border-box}}\
            #panel{{position:relative;z-index:0;background:white;padding:0 16px;margin-bottom:32px}}\
            #panel h2{{font-size:16px;margin:0;padding:6px 0;border-bottom:1px solid #a2a9b1}}\
            #panel ul{{margin:0;padding:0;list-style:none}}#panel li{{position:relative;list-style:none;padding-left:12px}}\
            a{{color:#36c;text-decoration:none;background:none}}a:hover,a:focus{{text-decoration:underline}}\
            #panel a{{display:block;word-break:break-word}}#panel a span{{display:block;padding:6px 0}}\
            .disclosure{{display:inline-block;position:relative;width:22px;height:22px;padding:0;border:0;\
                background:none;font:inherit;vertical-align:middle}}.rotated{{transform:rotate(-90deg)}}\
            #sidebar::after{{content:'';display:block;position:sticky;bottom:0;left:0;right:0;height:16px;\
                background:linear-gradient(rgba(255,255,255,0),white);background-repeat:no-repeat}}\
            main{{padding-top:20px;max-width:800px}}main section{{height:240px}}main h2{{font-size:20px}}\
            </style><div id=page><aside id=column><nav id=sidebar><div id=panel>\
            <h2>Contents {disclosure}</h2><ul>{links}</ul></div></nav></aside><main>{body}</main></div>")
    }

    fn exact_pixels(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap, label: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(a, b)| a != b) {
            let byte = index * 4;
            panic!("{label}: first pixel ({},{}) actual={:?} expected={:?}",
                index % actual.width() as usize, index / actual.width() as usize,
                &actual.data()[byte..byte + 4], &expected.data()[byte..byte + 4]);
        }
    }

    fn run(case: Case, scale: f32) {
        let mut renderer = Box::new(Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = true;
        renderer.retained_pictures_native = false;
        renderer.retained_pictures_software = false;
        let mut doc = renderer.load_html_vp(&fixture(case), 1280.0, 816.0);
        let mut pixels = tiny_skia::Pixmap::new((1280.0 * scale) as u32, (816.0 * scale) as u32).unwrap();
        renderer.render(&mut doc, &mut pixels, scale);
        assert!(renderer.paint_segments.is_none(), "fixture must exercise the GLOBAL tile path");
        let list = renderer.cached_display_list.as_ref().unwrap();
        assert!(list.has_scroll_dependent_sticky || !list.sticky_patches.is_empty());
        let sidebar_id = doc.get_element_by_id("sidebar").unwrap();
        assert!(doc.get_node(sidebar_id).unwrap().layout.border_rect.h > 0.0);
        for scroll in [80.0, 160.0] {
            let before = renderer.cached_display_list.as_ref().unwrap().clone();
            let previous_key = renderer.cached_tile_paint_key;
            let layout_generation = doc.layout_generation;
            let work = renderer.bitmap_region_test_work[2];
            doc.scroll_y = scroll;
            renderer.render(&mut doc, &mut pixels, scale);
            let retained_pixels = renderer.bitmap_region_test_work[2] - work;
            assert_eq!(doc.layout_generation, layout_generation, "scroll probe must not relayout");
            assert!(renderer.paint_segments.is_none());
            assert_eq!(renderer.cached_tile_paint_key, previous_key,
                "{case:?}: do not mislabel an outer font/viewport/key rejection as inner damage");
            assert!(renderer.tile_manager.tiles.len() <= 64,
                "{case:?}: do not mislabel retained-origin capacity rejection as a command rejection");
            let after = renderer.cached_display_list.as_ref().unwrap().clone();
            assert_ne!(before.commands, after.commands, "sticky painting must actually move");
            let normal_link_text = after.commands.iter().filter_map(|command| match command {
                PaintCmd::Text { text, decoration, selection, .. } if text.contains("Section") =>
                    Some((decoration, selection)),
                _ => None,
            }).collect::<Vec<_>>();
            assert!(!normal_link_text.is_empty(), "must paint actual normal anchors, not only plain div text");
            assert!(normal_link_text.iter().all(|(decoration, selection)| selection.is_none()
                && !decoration.has_lines()));
            let mut measured = 0;
            let damage = {
                let Renderer { font_system, swash_cache, tile_manager, .. } = &mut *renderer;
                simple_paint_damage_with_text_ink(&before, &after, scale, |command| {
                    measured += 1;
                    text_ink_at_retained_origins(command, font_system, swash_cache,
                        scale, (0.0, 0.0), Some(tile_manager))
                })
            };
            if damage.is_none() {
                let legacy = scoped_damage_failure(&before.commands, &after.commands,
                    scale, None, 0, &[], 0, 0);
                eprintln!("sticky_contents_ink_probe case={case:?} DPR={scale} scroll={scroll} measured={measured} legacy_first={legacy:?}");
                // This line is descriptive only when measured!=0: legacy bounds
                // cannot classify a failure that the new glyph path passes.
            }
            match case {
                Case::Anchors => assert!(damage.is_some(),
                    "normal anchors plus stacking/finite clips must not be blamed without a rejecting command"),
                // Native controls are bounded by their box plus replay's dirty
                // cull margin (`bounded_command_damage`), so the disclosure
                // button no longer rejects the sticky sidebar's glyph damage.
                Case::NativeDisclosure => assert!(damage.is_some(),
                    "a native disclosure button must take bounded FormElement damage"),
                Case::RotatedDisclosure => {
                    assert!(damage.is_none(), "fixture must reproduce actual unsupported damage admission");
                    assert_eq!(measured, 0,
                        "failure must precede glyph-only differences; otherwise legacy failure tracing is not an exact oracle");
                    // All earlier text is canonically clipped and no ink resolver
                    // ran. Thus the legacy scoped tracer and TEXT_INK=true walk
                    // reach the SAME unsupported coordinate/native command here.
                    // Never use this legacy tracer as a general glyph-reject oracle.
                    let failure = scoped_damage_failure(&before.commands, &after.commands,
                        scale, None, 0, &[], 0, 0).expect("first scoped failure");
                    assert!(failure.clip.is_some(), "failure must survive the realistic inherited finite clip");
                    assert_eq!(failure.command, "PushTransform", "{failure:?}");
                    assert_eq!(failure.reason, "unsupported-or-nonfinite-scope", "{failure:?}");
                    assert!(!failure.path.is_empty());
                    eprintln!("sticky_contents_ink_probe case={case:?} DPR={scale} scroll={scroll} first={failure:?}");
                }
            }
            renderer.cached_content_surface = None;
            renderer.tile_manager.invalidate_all();
            renderer.invalidate_display_list();
            let work = renderer.bitmap_region_test_work[2];
            let mut cold = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
            renderer.render(&mut doc, &mut cold, scale);
            let cold_pixels = renderer.bitmap_region_test_work[2] - work;
            exact_pixels(&pixels, &cold, &format!("{case:?} DPR={scale} scroll={scroll}"));
            if matches!(case, Case::Anchors | Case::NativeDisclosure) {
                assert!(retained_pixels < cold_pixels,
                    "{case:?} must retain unchanged body tiles: {retained_pixels} vs {cold_pixels}");
            }
        }
    }

    #[test]
    fn sticky_contents_ink_probe_normal_anchors_clips_and_long_body_control() {
        for scale in [1.0, 2.0] { run(Case::Anchors, scale); }
    }

    #[test]
    fn sticky_contents_ink_probe_rotated_disclosure_exact_rejection_and_cold_pixels() {
        for scale in [1.0, 2.0] { run(Case::RotatedDisclosure, scale); }
    }

    #[test]
    fn sticky_contents_ink_probe_native_disclosure_bounded_control_damage_and_cold_pixels() {
        for scale in [1.0, 2.0] { run(Case::NativeDisclosure, scale); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_html;

    fn retention_trace<T>(enabled: bool, run: impl FnOnce() -> T)
        -> (T, Vec<(usize, &'static str, &'static str)>, usize) {
        struct Restore(Option<bool>);
        impl Drop for Restore {
            fn drop(&mut self) { RETENTION_TRACE_OVERRIDE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(RETENTION_TRACE_OVERRIDE.with(|flag| flag.replace(Some(enabled))));
        RETENTION_TRACE_EVENTS.with(|events| events.borrow_mut().clear());
        RETENTION_TRACE_WORK.with(|work| work.set(0));
        let result = run();
        (result, RETENTION_TRACE_EVENTS.with(|events| events.borrow().clone()), RETENTION_TRACE_WORK.with(|work| work.get()))
    }

    fn retention_trace_segment(list: DisplayList, backdrop_dependent: bool) -> PaintSegment {
        PaintSegment { list, fixed: false, backdrop_dependent, tiles: TileManager::new(),
            fixed_surface: None, direct_image_update: false }
    }

    fn retention_trace_fill(color: crate::types::Color) -> DisplayList {
        let mut list = DisplayList::new();
        list.push(PaintCmd::FillRect { rect: Rect::new(10.0, 10.0, 20.0, 20.0), color,
            radius: [0.0; 4], radius_y: [0.0; 4] });
        list
    }

    #[test]
    fn final_retention_trace_startup_flag_is_cached_with_scoped_test_override() {
        assert!(RETENTION_TRACE_OVERRIDE.with(|flag| flag.get()).is_none());
        let enabled = paint_damage_trace_enabled();
        assert_eq!(PAINT_DAMAGE_TRACE_ENABLED.get(), Some(&enabled));
        for _ in 0..32 {
            assert_eq!(paint_damage_trace_enabled(), enabled);
        }
        assert_eq!(retention_trace(false, paint_damage_trace_enabled).0, false);
        assert_eq!(retention_trace(true, paint_damage_trace_enabled).0, true);
        assert_eq!(paint_damage_trace_enabled(), enabled);
        assert_eq!(PAINT_DAMAGE_TRACE_ENV_READS.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn final_retention_trace_reports_exact_terminal_reasons_and_segment_indices() {
        let before = retention_trace_fill(crate::types::Color::BLACK);
        let after = retention_trace_fill(crate::types::Color::WHITE);
        for (kind, expected) in [
            ("unchanged", vec![(0, "unchanged", "commands-equal")]),
            ("region", vec![(0, "region", "bounded-damage")]),
            ("fonts", vec![(0, "fallback", "fonts")]),
            ("topology", vec![(0, "fallback", "topology"), (1, "fallback", "topology")]),
            ("backdrop", vec![(0, "region", "bounded-damage"), (1, "fallback", "backdrop")]),
        ] {
            let (retained, events, _) = retention_trace(true, || {
                let mut old = PaintSegments { segments: vec![retention_trace_segment(before.clone(), false)] };
                let mut new = PaintSegments { segments: vec![retention_trace_segment(
                    if kind == "unchanged" { before.clone() } else { after.clone() }, false)] };
                if kind == "topology" { new.segments.push(retention_trace_segment(after.clone(), false)); }
                if kind == "backdrop" {
                    let mut backdrop = DisplayList::new();
                    backdrop.push(PaintCmd::BackdropFilter { source_depth: 0, rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                        radii: [0.0; 4], radii_y: [0.0; 4], filters: Vec::new() });
                    old.segments.push(retention_trace_segment(backdrop.clone(), true));
                    new.segments.push(retention_trace_segment(backdrop, true));
                }
                new.retain_unchanged_rasters_with_fonts(old, Some(1), if kind == "fonts" { 2 } else { 1 })
            });
            assert_eq!(events, expected, "{kind}");
            assert_eq!(retained, usize::from(!matches!(kind, "fonts" | "topology")), "{kind}");
        }
    }

    #[test]
    fn final_retention_trace_identifies_unclipped_text_and_clipped_unsupported_scope() {
        let (fixture, _, text_index) = clipped_text_damage_fixture();
        let text = fixture.commands[text_index].clone();
        let mut before = DisplayList::new();
        before.push(PaintCmd::PushOpacity { alpha: 0.9 });
        before.push(text);
        before.push(PaintCmd::PopOpacity);
        let mut after = before.clone();
        if let PaintCmd::Text { color, .. } = &mut after.commands[1] { *color = crate::types::Color::WHITE; }
        assert!(simple_paint_damage(&before, &after, 1.0).is_none());
        let (_, events, work) = retention_trace(true, || {
            let mut new = PaintSegments { segments: vec![retention_trace_segment(after.clone(), false)] };
            let old = PaintSegments { segments: vec![retention_trace_segment(before.clone(), false)] };
            assert_eq!(new.retain_unchanged_rasters_with_fonts(old, Some(1), 1), 0);
            let failure = scoped_damage_failure(&before.commands, &after.commands, 1.0, None, 0, &[], 0, 0).unwrap();
            assert_eq!(failure.command, "Text");
            assert_eq!(failure.reason, "text-without-clip");
            assert_eq!(failure.clip, None);
            assert_eq!(failure.path, vec![[0, 0], [1, 1]]);
            assert_eq!(failure.side, "old");
        });
        assert_eq!(events, vec![(0, "fallback", "damage-unsupported")]);
        assert!(work > 1);
        let clip = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut old = DisplayList::new();
        old.push(PaintCmd::PushClip { rect: clip, radius: [0.0; 4], radius_y: [0.0; 4] });
        old.push(PaintCmd::PushTransform { node_id: 1, transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] });
        old.push(before.commands[1].clone()); old.push(PaintCmd::PopTransform); old.push(PaintCmd::PopClip);
        let mut new = old.clone(); new.commands[2] = after.commands[1].clone();
        assert!(simple_paint_damage(&old, &new, 1.0).is_none());
        let failure = retention_trace(true, || scoped_damage_failure(&old.commands, &new.commands,
            1.0, None, 0, &[], 0, 0).unwrap()).0;
        assert_eq!(failure.command, "PushTransform");
        assert_eq!(failure.clip, Some(clip));
        assert_eq!(failure.path, vec![[0, 0], [1, 1]]);
        assert_eq!(failure.reason, "unsupported-or-nonfinite-scope");
    }

    #[test]
    fn final_retention_trace_changed_clip_is_not_a_terminal_rejection() {
        let (before, _, text) = clipped_text_damage_fixture();
        let mut after = before.clone();
        if let PaintCmd::Text { color, .. } = &mut after.commands[text] { *color = crate::types::Color::WHITE; }
        for command in &mut after.commands {
            if let PaintCmd::PushClip { rect, .. } = command { rect.x += 0.25; break; }
        }
        assert!(simple_paint_damage(&before, &after, 1.0).is_some());
        let (_, events, work) = retention_trace(true, || {
            let mut new = PaintSegments { segments: vec![retention_trace_segment(after, false)] };
            let old = PaintSegments { segments: vec![retention_trace_segment(before, false)] };
            assert_eq!(new.retain_unchanged_rasters_with_fonts(old, Some(1), 1), 1);
        });
        assert_eq!(events, vec![(0, "region", "bounded-damage")]);
        assert_eq!(work, 1, "no scoped diagnostic walk after successful proof");
    }

    #[test]
    fn final_retention_trace_disabled_has_zero_diagnostic_work() {
        let (fixture, _, text) = clipped_text_damage_fixture();
        let mut before = DisplayList::new(); before.push(fixture.commands[text].clone());
        let mut after = before.clone();
        if let PaintCmd::Text { color, .. } = &mut after.commands[0] { *color = crate::types::Color::WHITE; }
        let (_, events, work) = retention_trace(false, || {
            for font in [1, 2] {
                let mut new = PaintSegments { segments: vec![retention_trace_segment(after.clone(), false)] };
                let old = PaintSegments { segments: vec![retention_trace_segment(before.clone(), false)] };
                assert_eq!(new.retain_unchanged_rasters_with_fonts(old, Some(1), font), 0);
            }
        });
        assert!(events.is_empty());
        assert_eq!(work, 0);
    }

    fn fixed_damage_fixture(rects: &[Rect]) -> DisplayList {
        let mut list = DisplayList::new();
        list.push(PaintCmd::BeginFixedPosition);
        for &rect in rects {
            list.push(PaintCmd::FillRect { rect, color: crate::types::Color::rgba(80, 130, 190, 170),
                radius: [0.0; 4], radius_y: [0.0; 4] });
        }
        list.push(PaintCmd::EndFixedPosition);
        list
    }

    fn original_fixed_damage(list: &DisplayList, old: (f32, f32), new: (f32, f32)) -> Option<Vec<Rect>> {
        fixed_scroll_damage_impl(list, old, new, 1.0, &mut ("disabled", 0), false)
    }

    fn assert_exact_damage_coverage(before: &[Rect], after: &[Rect]) {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for rect in before.iter().chain(after) {
            xs.extend([rect.x, rect.right()]);
            ys.extend([rect.y, rect.bottom()]);
        }
        for values in [&mut xs, &mut ys] {
            values.sort_by(|a, b| a.partial_cmp(b).unwrap());
            values.dedup();
            let midpoints: Vec<_> = values.windows(2).map(|v| (v[0] + v[1]) * 0.5).collect();
            values.extend(midpoints);
        }
        let covered = |rects: &[Rect], x, y| rects.iter().any(|r|
            x >= r.x && x < r.right() && y >= r.y && y < r.bottom());
        for x in xs {
            for &y in &ys {
                assert_eq!(covered(before, x, y), covered(after, x, y), "coverage at {x},{y}");
            }
        }
    }

    #[test]
    fn fixed_damage_coalescing_exact_coverage_and_limits() {
        let rects = [Rect::new(10.0, 10.0, 32.0, 16.0),
            Rect::new(10.0, 18.0, 32.0, 16.0), Rect::new(14.0, 14.0, 4.0, 4.0),
            Rect::new(30.0, 26.0, 32.0, 16.0), Rect::new(180.0, 90.0, 12.0, 12.0)];
        let list = fixed_damage_fixture(&rects);
        for (old, new) in [((0.0, 0.0), (0.0, 600.0)),
            ((0.0, 600.0), (0.0, 0.0)), ((-17.25, 80.5), (13.5, -120.25)),
            ((0.0, 0.0), (0.0, 0.0))] {
            let before = original_fixed_damage(&list, old, new).unwrap();
            let after = fixed_scroll_damage(&list, old, new, 1.0).unwrap();
            assert!(after.len() < before.len());
            assert_exact_damage_coverage(&before, &after);
        }
        // A diagonal overlap is not a rectangular union; its empty corners stay empty.
        assert!(exact_fixed_damage_union(rects[0], rects[3]).is_none());
        assert!(exact_fixed_damage_union(rects[0], rects[4]).is_none());
        let mut bridge = vec![Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 0.0, 10.0, 10.0)];
        coalesce_fixed_damage(&mut bridge, Rect::new(10.0, 0.0, 10.0, 10.0));
        assert_eq!(bridge, vec![Rect::new(0.0, 0.0, 30.0, 10.0)]);
        // Finite endpoints alone do not make the reconstructed extent finite.
        assert!(exact_fixed_damage_union(Rect::new(-f32::MAX, 0.0, f32::MAX, 1.0),
            Rect::new(0.0, 0.0, f32::MAX, 1.0)).is_none());
        assert_eq!(fixed_scroll_damage(&DisplayList::new(), (0.0, 0.0), (0.0, 1.0), 1.0), Some(vec![]));
        assert_eq!(fixed_scroll_damage(&fixed_damage_fixture(&[]), (0.0, 0.0), (0.0, 1.0), 1.0), Some(vec![]));
        for count in [64, 65] {
            let rects: Vec<_> = (0..count).map(|i| Rect::new(i as f32 * 20.0, 10.0, 2.0, 2.0)).collect();
            let list = fixed_damage_fixture(&rects);
            let mut reason = ("enabled", 0);
            let damage = fixed_scroll_damage_with_reason(&list, (0.0, 0.0), (0.0, 600.0), 1.0, &mut reason);
            if count == 64 { assert_eq!(damage.unwrap().len(), 128); }
            else { assert!(damage.is_none()); assert_eq!(reason.0, "damage-limit"); }
        }
        let dense = fixed_damage_fixture(&vec![rects[0]; 100]);
        assert!(original_fixed_damage(&dense, (0.0, 0.0), (0.0, 600.0)).is_none());
        assert_eq!(fixed_scroll_damage(&dense, (0.0, 0.0), (0.0, 600.0), 1.0).unwrap().len(), 2);
        let mut unsupported = dense;
        unsupported.push(PaintCmd::PopOpacity);
        assert!(fixed_scroll_damage(&unsupported, (0.0, 0.0), (0.0, 600.0), 1.0).is_none());
        let mut unsupported = fixed_damage_fixture(&vec![rects[0]; 100]);
        unsupported.commands.extend(fixed_regional_fixture().0.commands);
        let transform = PaintCmd::PushTransform { node_id: 7,
            transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] };
        unsupported.commands.insert(1, transform);
        unsupported.commands.insert(102, PaintCmd::PopTransform);
        let mut reason = ("enabled", 0);
        assert!(fixed_scroll_damage_with_reason(&unsupported, (0.0, 0.0), (0.0, 600.0), 1.0, &mut reason).is_none());
        assert_eq!(reason.0, "fixed-spatial-effect-or-path-clip");
        for scale in [0.0, f32::NAN, f32::INFINITY] {
            assert!(fixed_scroll_damage(&list, (0.0, 0.0), (0.0, 1.0), scale).is_none());
        }
        assert!(fixed_scroll_damage(&list, (0.0, 0.0), (0.0, f32::INFINITY), 1.0).is_none());
    }

    #[test]
    fn fixed_damage_coalescing_reduces_tile_work_with_exact_pixels() {
        use super::super::display_list_replay;
        let rect = Rect::new(10.0, 10.0, 32.0, 16.0);
        let list = fixed_damage_fixture(&vec![rect; 48]);
        let old = (0.0, 0.0);
        let new = (0.0, 600.0);
        let before = original_fixed_damage(&list, old, new).unwrap();
        let after = fixed_scroll_damage(&list, old, new, 1.0).unwrap();
        assert_eq!((before.len(), after.len()), (96, 2));
        let tile_visits = |rects: &[Rect]| rects.iter().map(|r| {
            let width = ((r.right().ceil() - 1.0) / 512.0).floor() as i64 - (r.x / 512.0).floor() as i64 + 1;
            let height = ((r.bottom().ceil() - 1.0) / 512.0).floor() as i64 - (r.y / 512.0).floor() as i64 + 1;
            width * height
        }).sum::<i64>();
        assert_eq!((tile_visits(&before), tile_visits(&after)), (96, 2));
        assert_exact_damage_coverage(&before, &after);
        let dirty_set = |rects: &[Rect]| {
            let mut tiles = TileManager::new();
            for ty in 0..4 { tiles.ensure_tile(0, ty); tiles.mark_clean(0, ty); }
            for rect in rects { tiles.invalidate_rect(rect); }
            let mut dirty: Vec<_> = tiles.tiles.iter().filter_map(|(key, tile)| tile.dirty.then_some(*key)).collect();
            dirty.sort();
            dirty
        };
        assert_eq!(dirty_set(&before), dirty_set(&after));
        let dense = fixed_damage_fixture(&vec![rect; 80]);
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut glyphs = cosmic_text::SwashCache::new();
        for scale in [1.0, 1.25] {
            let mut tiles = TileManager::new();
            tiles.scale = scale;
            let mut previous = old;
            for ty in 0..4 {
                tiles.ensure_tile(0, ty);
                display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                    &dense, &mut tiles.tiles.get_mut(&(0, ty)).unwrap().pixmap, scale,
                    &mut fonts, &mut glyphs, 0.0, ty as f32 * 512.0, old.0, old.1, None);
                tiles.mark_clean(0, ty);
            }
            for current in [new, old] {
                assert!(original_fixed_damage(&dense, previous, current).is_none());
                let damage = fixed_scroll_damage(&dense, previous, current, scale).unwrap();
                for rect in damage { tiles.invalidate_rect(&rect); }
                assert_eq!(tiles.tiles.values().filter(|tile| tile.dirty).count(), 2);
                // The original cap fallback dirties all four cached tiles.
                for ty in 0..4 {
                    let tile = tiles.tiles.get_mut(&(0, ty)).unwrap();
                    if tile.dirty {
                        tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                            &dense, &mut tile.pixmap, scale, &mut fonts, &mut glyphs,
                            0.0, ty as f32 * 512.0, current.0, current.1, None);
                    }
                    let mut fresh = tiny_skia::Pixmap::new(tile.pixmap.width(), tile.pixmap.height()).unwrap();
                    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                        &dense, &mut fresh, scale, &mut fonts, &mut glyphs,
                        0.0, ty as f32 * 512.0, current.0, current.1, None);
                    assert_eq!(tile.pixmap.data(), fresh.data(), "DPR={scale} tile={ty} {previous:?}->{current:?}");
                    tiles.mark_clean(0, ty);
                }
                previous = current;
            }
        }
    }

    fn picture_fixture() -> Vec<PaintCmd> {
        use crate::types::Color;
        vec![
            PaintCmd::FillRect { rect: Rect::new(0.0, 0.0, 64.0, 48.0),
                color: Color::rgb(29, 47, 61), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::BeginStackingContext { node_id: 7, z_index: 1 },
            PaintCmd::PushOpacity { alpha: 1.0 },
            PaintCmd::PushTransform { node_id: 7, transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
            PaintCmd::PushClip { rect: Rect::new(-12.0, 4.0, 48.0, 28.0),
                radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::FillRect { rect: Rect::new(-12.0, 4.0, 48.0, 28.0),
                color: Color::rgb(173, 59, 41), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::Text {
                font_synthesis: Default::default(),
                font_features: None, selection: None, x: -8.0, y: 7.0, text: "Retained".into(),
                font_family: "sans-serif".into(), font_size: 12.0, font_weight: 400,
                font_style: 0, font_stretch: 100.0, line_height: 16.0,
                color: Color::rgb(255, 255, 255), decoration: Default::default(),
                letter_spacing: 0.0, word_spacing: 0.0, small_caps: false },
            PaintCmd::PopClip, PaintCmd::PopTransform, PaintCmd::PopOpacity,
            PaintCmd::EndStackingContext,
        ]
    }

    #[test]
    fn segment_font_generation_change_discards_equal_command_rasters() {
        let mut fonts = cosmic_text::FontSystem::new();
        let old_generation = super::super::isolated_picture_font_generation(&fonts);
        let mut list = DisplayList::new();
        list.commands = picture_fixture();
        list.commands.extend([
            PaintCmd::BeginFixedPosition,
            PaintCmd::FillRect { rect: Rect::new(0.0, 0.0, 64.0, 48.0),
                color: crate::types::Color::BLACK, radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::EndFixedPosition,
        ]);
        let original = list.clone();
        let populated = || {
            let mut segments = PaintSegments::from_display_list(&list, 64.0, 48.0).unwrap();
            for segment in &mut segments.segments {
                if segment.fixed {
                    let mut image = tiny_skia::Pixmap::new(64, 48).unwrap();
                    image.fill(tiny_skia::Color::BLACK);
                    segment.fixed_surface = Some(FixedSurface::from_viewport(image, 1.0));
                } else {
                    segment.tiles.ensure_tile(0, 0);
                    segment.tiles.mark_clean(0, 0);
                }
            }
            segments
        };
        let mut stable = PaintSegments::from_display_list(&list, 64.0, 48.0).unwrap();
        assert!(stable.retain_unchanged_rasters_with_fonts(populated(), Some(old_generation), old_generation) > 0);
        assert!(stable.segments.iter().any(|segment| !segment.tiles.tiles.is_empty()));
        assert!(stable.segments.iter().any(|segment| segment.fixed_surface.is_some()));
        fonts.db_mut().set_serif_family("retained-segment-font-change");
        let changed_generation = super::super::isolated_picture_font_generation(&fonts);
        assert_ne!(old_generation, changed_generation);
        assert_eq!(list.commands, original.commands, "database change leaves paint commands equal");
        let mut rebuilt = PaintSegments::from_display_list(&list, 64.0, 48.0).unwrap();
        assert_eq!(rebuilt.retain_unchanged_rasters_with_fonts(populated(), Some(old_generation), changed_generation), 0);
        assert!(rebuilt.segments.iter().all(|segment| segment.tiles.tiles.is_empty() && segment.fixed_surface.is_none()));
        assert!(rebuilt.segments.iter_mut().all(|segment| segment.tiles.ensure_tile(0, 0)),
            "font change must demand a fresh raster rather than a clean retained tile");
    }

    #[test]
    fn retained_picture_matches_direct_text_replay_and_reuses_raster() {
        for scale in [1.0, 2.0] {
            let mut fonts = cosmic_text::FontSystem::new();
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut cache = None;
            let mut previous = None;
            for (dx, opacity) in [(-40.0, 1.0), (24.0, 1.0), (30.0, 0.5)] {
                let mut commands = picture_fixture();
                let transform = [1.0, 0.0, 0.0, 1.0, dx, 0.0];
                commands[2] = PaintCmd::PushOpacity { alpha: opacity };
                commands[3] = PaintCmd::PushTransform { node_id: 7, transform };
                let overrides = std::collections::HashMap::from([(7, transform)]);
                let plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
                let picture = RetainedIsolatedPicture::prepare(&mut cache, &plan, scale, 1,
                    (0.0, 0.0), &mut fonts, &mut glyphs).unwrap();
                if let Some(old) = &previous {
                    assert!(std::sync::Arc::ptr_eq(old, picture.surface.pixels()));
                }
                previous = Some(picture.surface.pixels().clone());
                let mut direct = tiny_skia::Pixmap::new((64.0 * scale) as u32, (48.0 * scale) as u32).unwrap();
                let mut retained = direct.clone();
                super::super::display_list_replay::replay_commands_with_scroll(&commands,
                    &mut direct, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
                super::super::display_list_replay::replay_commands_with_scroll(&plan.prefix,
                    &mut retained, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
                assert!(accelerate::draw_pictures(&mut retained, &[picture], scale));
                assert_eq!(direct.data(), retained.data(), "DPR={scale}, dx={dx}, opacity={opacity}");
            }
        }
    }

    #[test]
    fn retained_picture_affine_geometry_and_raster_padding_are_exact() {
        let commands = picture_fixture();
        let transform = [0.0, 1.0, -1.0, 0.0, 100.0, 0.0];
        let overrides = std::collections::HashMap::from([(7, transform)]);
        let mut plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
        plan.bounds = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!(plan.viewport_right(7.0, 2.0), 74.0);
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut cache = None;
        let picture = RetainedIsolatedPicture::prepare(&mut cache, &plan, 2.0, 1,
            (7.0, 3.0), &mut fonts, &mut glyphs).unwrap();
        assert_eq!(picture.surface.dimensions(), (64, 84));
        assert_eq!(picture.transform, [0.0, 0.5, -0.5, 0.0, 74.0, 6.0]);
        plan.fixed = true;
        assert_eq!(plan.viewport_right(7.0, 2.0), 81.0);
    }

    #[test]
    fn retained_picture_quarter_turn_matches_direct_opaque_replay() {
        for scale in [1.0, 2.0] {
            let mut commands = picture_fixture();
            commands.remove(6); // Exact vector geometry without glyph resampling.
            commands.remove(8);
            commands.remove(2);
            commands.swap(3, 4);
            let transform = [0.0, 1.0, -1.0, 0.0, 40.0, 12.0];
            commands[2] = PaintCmd::PushTransform { node_id: 7, transform };
            let overrides = std::collections::HashMap::from([(7, transform)]);
            let plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
            assert!(plan.opaque_rect.is_some());
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = cosmic_text::SwashCache::new();
            let picture = RetainedIsolatedPicture::prepare(&mut None, &plan, scale, 1,
                (0.0, 0.0), &mut fonts, &mut glyphs).unwrap();
            let mut direct = tiny_skia::Pixmap::new((64.0 * scale) as u32, (48.0 * scale) as u32).unwrap();
            let mut retained = direct.clone();
            super::super::display_list_replay::replay_commands_with_scroll(&commands,
                &mut direct, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
            super::super::display_list_replay::replay_commands_with_scroll(&plan.prefix,
                &mut retained, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
            assert!(accelerate::draw_pictures(&mut retained, &[picture], scale));
            assert_eq!(direct.data(), retained.data(), "quarter turn DPR={scale}");
        }
    }

    #[test]
    fn retained_picture_rotation_scale_text_shadow_and_clip_have_bounded_error() {
        for scale in [1.0, 2.0] {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut cache = None;
            let mut previous = None;
            for (angle, sx, sy) in [(0.0_f32, 1.0, 1.0), (8.0, 1.1, 1.1), (-9.0, 0.9, 1.05),
                (0.0, 0.75, 0.75), (0.0, 1.25, 1.25)] {
                let (sin, cos) = angle.to_radians().sin_cos();
                let [a, b, c, d] = [cos * sx, sin * sx, -sin * sy, cos * sy];
                let transform = [a, b, c, d, 76.0 - a * 12.0 - c * 18.0,
                    66.0 - b * 12.0 - d * 18.0];
                let mut commands = picture_fixture();
                if let PaintCmd::FillRect { rect, .. } = &mut commands[0] { *rect = Rect::new(0.0, 0.0, 192.0, 144.0); }
                commands[2] = PaintCmd::PushOpacity { alpha: 0.8 };
                commands[3] = PaintCmd::PushTransform { node_id: 7, transform };
                commands.insert(4, PaintCmd::BoxShadow {
                    rect: Rect::new(-12.0, 4.0, 48.0, 28.0),
                    color: crate::types::Color::rgba(0, 0, 0, 160),
                    offset_x: 2.0, offset_y: 3.0, blur: 3.0, spread: 1.0,
                    inset: false, radii: [0.0; 4], radii_y: [0.0; 4],
                });
                let clip = Rect::new(52.0, 40.0, 48.0, 50.0);
                commands.insert(1, PaintCmd::PushClip { rect: clip, radius: [0.0; 4], radius_y: [0.0; 4] });
                commands.push(PaintCmd::PopClip);
                let overrides = std::collections::HashMap::from([(7, transform)]);
                let plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
                assert!(plan.bounds.x < -12.0 && plan.bounds.bottom() > 32.0, "shadow padding must not be clipped to the card");
                let picture = RetainedIsolatedPicture::prepare(&mut cache, &plan, scale, 1,
                    (0.0, 0.0), &mut fonts, &mut glyphs).unwrap();
                assert_eq!(picture.clip, Some([52.0, 40.0, 48.0, 50.0]));
                if let Some(old) = &previous { assert!(std::sync::Arc::ptr_eq(old, picture.surface.pixels())); }
                previous = Some(picture.surface.pixels().clone());
                let mut direct = tiny_skia::Pixmap::new((192.0 * scale) as u32, (144.0 * scale) as u32).unwrap();
                let mut retained = direct.clone();
                let mut prefix = direct.clone();
                super::super::display_list_replay::replay_commands_with_scroll(&commands,
                    &mut direct, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
                super::super::display_list_replay::replay_commands_with_scroll(&plan.prefix,
                    &mut prefix, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
                retained.data_mut().copy_from_slice(prefix.data());
                assert!(accelerate::draw_pictures(&mut retained, &[picture], scale));
                let mut error = 0_u64;
                let mut active = 0_u64;
                let mut large_errors = 0_u64;
                for (index, ((actual, reference), base)) in retained.pixels().iter()
                    .zip(direct.pixels()).zip(prefix.pixels()).enumerate() {
                    let x = (index % retained.width() as usize) as f32 / scale;
                    let y = (index / retained.width() as usize) as f32 / scale;
                    if x < clip.x || x >= clip.right() || y < clip.y || y >= clip.bottom() {
                        assert_eq!(actual, base, "destination clip must not rotate with the picture");
                    }
                    if actual != base || reference != base {
                        let deltas = [actual.red().abs_diff(reference.red()), actual.green().abs_diff(reference.green()),
                            actual.blue().abs_diff(reference.blue()), actual.alpha().abs_diff(reference.alpha())];
                        error += deltas.iter().map(|value| u64::from(*value)).sum::<u64>();
                        large_errors += u64::from(deltas.iter().any(|value| *value > 64));
                        active += 1;
                    }
                }
                assert!(active > 0, "reference must contain painted text/shadow pixels");
                let mean = error as f64 / (active * 4) as f64;
                let large = large_errors as f64 / active as f64;
                eprintln!("affine DPR={scale} angle={angle} scale=({sx},{sy}): active mean error={mean:.3}, large-error fraction={large:.3}");
                assert!(mean <= 6.0 && large <= 0.04, "retained text/shadow resampling exceeded its bounded raster-reference error");
            }
            assert_eq!(cache.as_ref().unwrap().rasterizations(), 1);
        }
    }

    #[test]
    fn retained_picture_invalidates_content_fonts_scale_and_internal_clip() {
        let commands = picture_fixture();
        let overrides = std::collections::HashMap::from([(7, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        let mut plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
        let mut fonts = cosmic_text::FontSystem::new();
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut cache = None;
        let mut old = RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).unwrap().surface;
        for (scale, generation, change) in [(1.0, 2, 0), (2.0, 2, 0), (2.0, 2, 1), (2.0, 2, 2)] {
            if change == 1 {
                if let PaintCmd::Text { text, .. } = &mut plan.content[2] { text.push('!'); }
            } else if change == 2 {
                if let PaintCmd::PushClip { rect, .. } = &mut plan.content[0] { rect.w -= 1.0; }
            }
            let new = RetainedIsolatedPicture::prepare(&mut cache, &plan, scale, generation,
                (0.0, 0.0), &mut fonts, &mut glyphs).unwrap().surface;
            assert!(!std::sync::Arc::ptr_eq(old.pixels(), new.pixels()));
            old = new;
        }
    }

    #[test]
    fn retained_picture_rejects_later_paint_rounded_external_clip_and_unbounded_text() {
        let commands = picture_fixture();
        let overrides = std::collections::HashMap::from([(7, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        let mut later = commands.clone();
        later.push(commands[0].clone());
        assert!(IsolatedPicturePlan::topmost(&later, &overrides).is_none());
        let mut external = commands.clone();
        external.insert(0, commands[4].clone());
        external.push(PaintCmd::PopClip);
        let clipped = IsolatedPicturePlan::topmost(&external, &overrides).unwrap();
        assert_eq!(clipped.external_clip, Some(Rect::new(-12.0, 4.0, 48.0, 28.0)));
        if let PaintCmd::PushClip { radius, .. } = &mut external[0] { *radius = [5.0; 4]; }
        assert!(IsolatedPicturePlan::topmost(&external, &overrides).is_none());
        let mut unbounded = commands.clone();
        unbounded.remove(7);
        unbounded.remove(4);
        assert!(IsolatedPicturePlan::topmost(&unbounded, &overrides).is_none());
        let mut malformed = commands.clone();
        malformed.remove(8);
        assert!(IsolatedPicturePlan::topmost(&malformed, &overrides).is_none());
        let scaled = std::collections::HashMap::from([(7, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0])]);
        assert!(IsolatedPicturePlan::topmost(&commands, &scaled).is_none());
        for transform in [
            [0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.2, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [0.5, 0.0, 0.0, 0.5, 0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0, f32::NAN, 0.0],
        ] {
            let overrides = std::collections::HashMap::from([(7, transform)]);
            assert!(IsolatedPicturePlan::topmost(&commands, &overrides).is_none());
        }
        let mut not_isolated = commands.clone();
        not_isolated.remove(9);
        not_isolated.remove(2);
        assert!(IsolatedPicturePlan::topmost(&not_isolated, &overrides).is_none());
    }

    #[test]
    fn retained_opaque_picture_coverage_requires_clipped_output_and_opaque_base() {
        let mut commands = picture_fixture();
        commands.remove(9);
        commands.remove(2);
        // Paint the opaque base before the clipping stack, matching the builder.
        commands.swap(3, 4);
        let overrides = std::collections::HashMap::from([(7, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        assert!(IsolatedPicturePlan::topmost(&commands, &overrides).is_some());
        let mut transparent = commands.clone();
        if let PaintCmd::FillRect { color, .. } = &mut transparent[3] { color.a = 128; }
        assert!(IsolatedPicturePlan::topmost(&transparent, &overrides).is_none());
        let mut rounded = commands.clone();
        if let PaintCmd::FillRect { radius, .. } = &mut rounded[3] { *radius = [4.0; 4]; }
        assert!(IsolatedPicturePlan::topmost(&rounded, &overrides).is_none());
        let mut escaping = commands.clone();
        if let PaintCmd::PushClip { rect, .. } = &mut escaping[4] { rect.w += 10.0; }
        assert!(IsolatedPicturePlan::topmost(&escaping, &overrides).is_none());
    }

    #[test]
    fn retained_picture_unsupported_preparation_does_not_replace_cache() {
        let commands = picture_fixture();
        let overrides = std::collections::HashMap::from([(7, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        let mut plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
        let mut fonts = cosmic_text::FontSystem::new();
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut cache = None;
        let original = RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).unwrap().surface;
        plan.transform[4] = f32::NAN;
        assert!(RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).is_none());
        plan.transform[4] = 0.0;
        plan.transform[2] = 0.2;
        assert!(RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).is_none());
        assert!(std::sync::Arc::ptr_eq(original.pixels(), cache.as_ref().unwrap().surface.pixels()));
        plan.transform[2] = 0.0;
        plan.bounds.w = 1_000_000.0;
        assert!(RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).is_none());
        assert!(std::sync::Arc::ptr_eq(original.pixels(), cache.as_ref().unwrap().surface.pixels()));
    }

    #[test]
    fn retained_picture_prefix_reuses_base_and_invalidates_scroll_canvas_viewport() {
        let commands = picture_fixture();
        let overrides = std::collections::HashMap::from([(7, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]);
        let mut plan = IsolatedPicturePlan::topmost(&commands, &overrides).unwrap();
        if let PaintCmd::FillRect { rect, .. } = &mut plan.prefix[0] { rect.w = 24.0; }
        let mut fonts = cosmic_text::FontSystem::new();
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut cache = None;
        RetainedIsolatedPicture::prepare(&mut cache, &plan, 1.0, 1,
            (0.0, 0.0), &mut fonts, &mut glyphs).unwrap();
        let cached = cache.as_mut().unwrap();
        let mut target = tiny_skia::Pixmap::new(64, 48).unwrap();
        let white = tiny_skia::Color::WHITE;
        assert!(cached.replay_prefix(&plan, &mut target, (0.0, 0.0), white, &mut fonts, &mut glyphs));
        let first = target.data().to_vec();
        let storage = cached.prefix.as_ref().unwrap().image.data().as_ptr();
        target.fill(tiny_skia::Color::TRANSPARENT);
        assert!(cached.replay_prefix(&plan, &mut target, (0.0, 0.0), white, &mut fonts, &mut glyphs));
        assert_eq!(storage, cached.prefix.as_ref().unwrap().image.data().as_ptr());
        assert_eq!(first, target.data());
        assert!(cached.replay_prefix(&plan, &mut target, (4.0, 0.0), white, &mut fonts, &mut glyphs));
        assert_ne!(first, target.data());
        let canvas = tiny_skia::Color::from_rgba8(80, 90, 100, 255);
        assert!(cached.replay_prefix(&plan, &mut target, (4.0, 0.0), canvas, &mut fonts, &mut glyphs));
        assert_eq!(target.pixel(63, 47).unwrap().red(), 80);
        let mut larger = tiny_skia::Pixmap::new(80, 64).unwrap();
        assert!(cached.replay_prefix(&plan, &mut larger, (4.0, 0.0), canvas, &mut fonts, &mut glyphs));
        assert_eq!(cached.prefix.as_ref().unwrap().image.width(), 80);
        assert_eq!(larger.pixel(79, 63).unwrap().red(), 80);
        if let PaintCmd::FillRect { color, .. } = &mut plan.prefix[0] {
            *color = crate::types::Color::rgb(200, 30, 40);
        }
        assert!(cached.replay_prefix(&plan, &mut larger, (4.0, 0.0), canvas, &mut fonts, &mut glyphs));
        assert_eq!(larger.pixel(0, 0).unwrap().red(), 200);
    }

    #[test]
    fn direct_image_updates_require_complete_opaque_coverage() {
        use super::super::display_list::ImageRef;
        let mut segment = PaintSegment {
            list: DisplayList::new(), fixed: true, backdrop_dependent: false,
            tiles: TileManager::new(), fixed_surface: None, direct_image_update: true,
        };
        let image = PaintCmd::Image {
            rect: Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
            data: ImageRef::Owned(vec![255; 16], 2, 2),
        };
        segment.list.push(image.clone());
        assert!(segment.starts_with_opaque_viewport_base(100.0, 60.0));
        segment.list.commands.insert(0, PaintCmd::PopClip);
        assert!(segment.starts_with_opaque_viewport_base(100.0, 60.0));
        segment.list.commands.remove(0);
        assert!(!segment.starts_with_opaque_viewport_base(101.0, 60.0));
        segment.list.commands.insert(0, PaintCmd::PushOpacity { alpha: 0.5 });
        assert!(!segment.starts_with_opaque_viewport_base(100.0, 60.0));
        segment.list.commands[0] = PaintCmd::PushClip {
            rect: Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
            radius: [5.0; 4], radius_y: [5.0; 4],
        };
        assert!(!segment.starts_with_opaque_viewport_base(100.0, 60.0));
        segment.list.commands.remove(0);
        if let PaintCmd::Image { data: ImageRef::Owned(bytes, ..), .. } = &mut segment.list.commands[0] {
            bytes[3] = 254;
        }
        assert!(!segment.starts_with_opaque_viewport_base(100.0, 60.0));
    }

    #[test]
    fn fixed_segment_ignores_unrelated_transform_animation() {
        let mut segment = PaintSegment {
            list: DisplayList::new(),
            fixed: true,
            backdrop_dependent: false,
            tiles: TileManager::new(),
            fixed_surface: None,
            direct_image_update: false,
        };
        segment.list.push(PaintCmd::PushTransform {
            node_id: 7,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        });
        segment.list.push(PaintCmd::PopTransform);

        let mut overrides = std::collections::HashMap::new();
        overrides.insert(8, [1.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
        assert!(!segment.has_animated_transform(&overrides));
        overrides.insert(7, [1.0, 0.0, 0.0, 1.0, 20.0, 0.0]);
        assert!(segment.has_animated_transform(&overrides));
    }

    #[test]
    fn cropped_fixed_surface_composites_identically_to_full_viewport() {
        let mut source = tiny_skia::Pixmap::new(100, 60).unwrap();
        for y in 8..18usize {
            for x in 30..50usize {
                let offset = (y * 100 + x) * 4;
                source.data_mut()[offset..offset + 4].copy_from_slice(&[80, 20, 10, 128]);
            }
        }
        let mut expected = tiny_skia::Pixmap::new(100, 60).unwrap();
        expected.fill(tiny_skia::Color::from_rgba8(10, 30, 90, 255));
        let mut actual = expected.clone();
        expected.draw_pixmap(
            0,
            0,
            source.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
        let retained = FixedSurface::from_viewport(source, 2.0);
        assert_eq!((retained.x, retained.y), (30, 8));
        assert_eq!((retained.image.width(), retained.image.height()), (20, 10));
        assert!(retained.matches(100, 60, 2.0));
        assert!(!retained.matches(100, 60, 1.0));
        retained.composite(&mut actual);
        assert_eq!(actual.data(), expected.data());

        let empty = FixedSurface::from_viewport(tiny_skia::Pixmap::new(100, 60).unwrap(), 1.0);
        assert_eq!((empty.image.width(), empty.image.height()), (1, 1));
        let before = actual.clone();
        empty.composite(&mut actual);
        assert_eq!(actual.data(), before.data());
    }

    fn two_layer_paint_list(
        document_color: crate::types::Color,
        fixed_color: crate::types::Color,
    ) -> DisplayList {
        let mut list = DisplayList::new();
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 200.0, 100.0),
            color: document_color,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 20.0, 20.0),
            color: fixed_color,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);
        list
    }

    #[test]
    fn closed_path_clips_before_fixed_segments_preserve_pixels_and_eligibility() {
        use crate::types::Color;
        let mut path = tiny_skia::PathBuilder::new();
        path.move_to(12.0, 10.0);
        path.line_to(190.0, 30.0);
        path.line_to(100.0, 150.0);
        path.close();
        for clip in [
            PaintCmd::PushClipPath {
                points: vec![(12.0, 10.0), (190.0, 30.0), (100.0, 150.0)],
                even_odd: false,
            },
            PaintCmd::PushClipSvgPath {
                path: std::sync::Arc::new(path.finish().unwrap()),
                fill_rule: tiny_skia::FillRule::Winding, origin: (0.0, 0.0),
            },
        ] {
            let mut list = two_layer_paint_list(Color::rgb(20, 80, 150), Color::rgb(180, 30, 70));
            list.commands.insert(0, PaintCmd::PushClip {
                rect: Rect::new(0.0, 0.0, 200.0, 160.0),
                radius: [6.0; 4], radius_y: [6.0; 4],
            });
            list.commands.insert(1, clip.clone());
            list.commands.insert(3, PaintCmd::PopClip);
            list.commands.insert(4, PaintCmd::PopClip);
            list.push(PaintCmd::FillRect {
                rect: Rect::new(10.0, 12.0, 20.0, 20.0), color: Color::rgba(20, 170, 50, 130),
                radius: [0.0; 4], radius_y: [0.0; 4],
            });
            let segments = PaintSegments::from_display_list(&list, 200.0, 1000.0)
                .expect("closed path clip must not leak effect depth");
            assert!(segments.segments.iter().any(|segment| segment.fixed));
            let mut reverse_nesting = list.clone();
            reverse_nesting.commands.swap(0, 1);
            assert!(PaintSegments::from_display_list(&reverse_nesting, 200.0, 1000.0).is_some());
            let mut fonts = webcanvas::fonts::bootstrap_font_system();
            let mut glyphs = cosmic_text::SwashCache::new();
            for scale in [1.0, 2.0] {
                for scroll in [(0.0, 0.0), (12.5, 40.25), (0.0, 0.0)] {
                    let mut full = tiny_skia::Pixmap::new((200.0 * scale) as u32,
                        (160.0 * scale) as u32).unwrap();
                    let mut projected = full.clone();
                    super::super::display_list_replay::replay_with_scroll(
                        &list, &mut full, scale, &mut fonts, &mut glyphs, scroll.0, scroll.1);
                    for segment in &segments.segments {
                        super::super::display_list_replay::replay_with_scroll(
                            &segment.list, &mut projected, scale, &mut fonts, &mut glyphs,
                            scroll.0, scroll.1);
                    }
                    assert_clipped_text_pixels(&projected, &full,
                        &format!("closed path projection DPR={scale} scroll={scroll:?}"));
                }
            }
            let mut crossing = two_layer_paint_list(Color::WHITE, Color::BLACK);
            crossing.commands.insert(1, clip);
            crossing.push(PaintCmd::PopClip);
            assert!(PaintSegments::from_display_list(&crossing, 200.0, 1000.0).is_none());
            let mut malformed = list.clone();
            malformed.commands.insert(0, PaintCmd::PopClip);
            assert!(PaintSegments::from_display_list(&malformed, 200.0, 1000.0).is_none());
        }
    }

    #[test]
    fn retained_file_button_order_only_change_matches_cold_and_reuses_unchanged_tile() {
        use super::super::{display_list_builder, display_list_replay};
        use crate::types::{Color, CssLength, PaintOrder, PaintPhase};
        for scale in [1.0, 2.0] {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut node = WebCore::new("input");
            node.attributes.insert("type", "file");
            node.layout.content_rect = Rect::new(20.25, 20.5, 400.0, 70.0);
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.font.font_size = CssLength::Px(48.0);
            style.font.font_family = "Rune Cache Fixture".into();
            style.rare_mut().text_fill_color = Some(Color::rgb(0, 0, 255));
            style.rare_mut().text_stroke_color = Some(Color::rgb(255, 0, 0));
            style.rare_mut().text_stroke_width = CssLength::Px(6.0);
            let mut before = DisplayList::new();
            display_list_builder::build_form_element(&node, &mut before, 0.0, 0.0, 16.0,
                Some(&mut fonts), &node.style);
            let mut after = before.clone();
            let PaintCmd::FormElement { file_button_typography: Some(button), .. } = &mut after.commands[0]
                else { panic!("missing file-button typography"); };
            button.paint_order = PaintOrder::from_specified(&[PaintPhase::Stroke, PaintPhase::Fill]).unwrap();
            assert_ne!(before.commands, after.commands);

            let mut old = retention_trace_segment(before.clone(), false);
            old.tiles.scale = scale;
            assert!(old.tiles.ensure_tile(0, 0));
            display_list_replay::replay_with_scroll(&before,
                &mut old.tiles.tiles.get_mut(&(0, 0)).unwrap().pixmap, scale,
                &mut fonts, &mut glyphs, 0.0, 0.0);
            old.tiles.mark_clean(0, 0);
            let old_pixels = old.tiles.tiles[&(0, 0)].pixmap.data().to_vec();
            let mut next = PaintSegments { segments: vec![retention_trace_segment(after.clone(), false)] };
            assert_eq!(next.retain_unchanged_rasters_with_fonts(
                PaintSegments { segments: vec![old] }, Some(7), 7), 0);
            let tiles = &mut next.segments[0].tiles;
            tiles.scale = scale;
            assert!(tiles.ensure_tile(0, 0), "order change must require raster work");
            let tile = tiles.tiles.get_mut(&(0, 0)).unwrap();
            display_list_replay::replay_with_scroll(&after, &mut tile.pixmap, scale,
                &mut fonts, &mut glyphs, 0.0, 0.0);
            let mut cold = tiny_skia::Pixmap::new(tile.pixmap.width(), tile.pixmap.height()).unwrap();
            let mut cold_fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut cold_glyphs = cosmic_text::SwashCache::new();
            display_list_replay::replay_with_scroll(&after, &mut cold, scale,
                &mut cold_fonts, &mut cold_glyphs, 0.0, 0.0);
            assert_eq!(tile.pixmap.data(), cold.data(), "cold equality DPR={scale}");
            assert_ne!(tile.pixmap.data(), old_pixels.as_slice(), "order must change pixels DPR={scale}");
            let allocation = tile.pixmap.data().as_ptr();
            tiles.mark_clean(0, 0);
            let mut unchanged = PaintSegments { segments: vec![retention_trace_segment(after.clone(), false)] };
            assert_eq!(unchanged.retain_unchanged_rasters_with_fonts(next, Some(7), 7), 1);
            let tiles = &mut unchanged.segments[0].tiles;
            assert!(!tiles.ensure_tile(0, 0), "unchanged frame must not require raster work");
            assert_eq!(tiles.tiles[&(0, 0)].pixmap.data().as_ptr(), allocation);
            assert_eq!(tiles.tiles[&(0, 0)].pixmap.data(), cold.data());
        }
    }

    #[test]
    fn rebuilt_paint_segments_retain_only_unchanged_rasters() {
        use crate::types::Color;

        let list = two_layer_paint_list(Color::WHITE, Color::rgb(0, 0, 255));
        let mut previous = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
        let document = previous
            .segments
            .iter_mut()
            .find(|segment| !segment.fixed)
            .unwrap();
        document
            .tiles
            .update_viewport(Rect::new(0.0, 0.0, 100.0, 100.0), 1.0);
        assert!(document.tiles.ensure_tile(0, 0));
        document.tiles.mark_clean(0, 0);
        previous
            .segments
            .iter_mut()
            .find(|segment| segment.fixed)
            .unwrap()
            .fixed_surface = Some(FixedSurface::from_viewport(
            tiny_skia::Pixmap::new(100, 100).unwrap(),
            1.0,
        ));

        let changed_fixed = two_layer_paint_list(Color::WHITE, Color::rgb(255, 0, 0));
        let mut rebuilt = PaintSegments::from_display_list(&changed_fixed, 200.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        let document = rebuilt
            .segments
            .iter()
            .find(|segment| !segment.fixed)
            .unwrap();
        assert!(!document.tiles.tiles.get(&(0, 0)).unwrap().dirty);
        assert!(
            rebuilt
                .segments
                .iter()
                .find(|segment| segment.fixed)
                .unwrap()
                .fixed_surface
                .is_none()
        );

        let changed_document = two_layer_paint_list(Color::rgb(0, 255, 0), Color::rgb(255, 0, 0));
        let mut rebuilt_again =
            PaintSegments::from_display_list(&changed_document, 200.0, 100.0).unwrap();
        rebuilt_again.retain_unchanged_rasters(rebuilt);
        assert!(
            rebuilt_again
                .segments
                .iter()
                .find(|segment| !segment.fixed)
                .unwrap()
                .tiles
                .tiles
                .get(&(0, 0))
                .unwrap()
                .dirty
        );
    }

    #[test]
    fn local_fill_change_keeps_distant_document_tiles_clean() {
        use crate::types::Color;

        let mut list = DisplayList::new();
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1200.0, 100.0),
            color: Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::FillRect {
            rect: Rect::new(10.0, 10.0, 40.0, 40.0),
            color: Color::rgb(0, 0, 255),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            color: Color::rgb(0, 0, 0),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);
        let mut previous = PaintSegments::from_display_list(&list, 1200.0, 100.0).unwrap();
        let document = previous
            .segments
            .iter_mut()
            .find(|segment| !segment.fixed)
            .unwrap();
        for tx in [0, 1] {
            document.tiles.ensure_tile(tx, 0);
            document.tiles.mark_clean(tx, 0);
        }
        if let PaintCmd::FillRect { color, .. } = &mut list.commands[1] {
            *color = Color::rgb(255, 0, 0);
        }
        let mut rebuilt = PaintSegments::from_display_list(&list, 1200.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        let document = rebuilt
            .segments
            .iter()
            .find(|segment| !segment.fixed)
            .unwrap();
        assert!(document.tiles.tiles.get(&(0, 0)).unwrap().dirty);
        assert!(!document.tiles.tiles.get(&(1, 0)).unwrap().dirty);
    }

    #[test]
    fn bounded_change_inside_unchanged_opacity_group_keeps_distant_tiles() {
        use crate::types::Color;

        let mut list = DisplayList::new();
        list.push(PaintCmd::PushOpacity { alpha: 0.5 });
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1200.0, 100.0),
            color: Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::FillRect {
            rect: Rect::new(10.0, 10.0, 40.0, 40.0),
            color: Color::rgb(0, 0, 255),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::PopOpacity);
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            color: Color::BLACK,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);
        let original = list.clone();
        let mut previous = PaintSegments::from_display_list(&list, 1200.0, 100.0).unwrap();
        let document = previous
            .segments
            .iter_mut()
            .find(|segment| !segment.fixed)
            .unwrap();
        for tx in [0, 1] {
            document.tiles.ensure_tile(tx, 0);
            document.tiles.mark_clean(tx, 0);
        }

        if let PaintCmd::FillRect { color, .. } = &mut list.commands[2] {
            *color = Color::rgb(255, 0, 0);
        }
        let mut rebuilt = PaintSegments::from_display_list(&list, 1200.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        let document = rebuilt
            .segments
            .iter()
            .find(|segment| !segment.fixed)
            .unwrap();
        assert!(document.tiles.tiles.get(&(0, 0)).unwrap().dirty);
        assert!(!document.tiles.tiles.get(&(1, 0)).unwrap().dirty);

        let mut fonts = cosmic_text::FontSystem::new();
        let mut glyphs = cosmic_text::SwashCache::new();
        for (tile_x, changed) in [(0.0, true), (512.0, false)] {
            let mut before = tiny_skia::Pixmap::new(512, 512).unwrap();
            let mut after = tiny_skia::Pixmap::new(512, 512).unwrap();
            crate::renderer::display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                &original,
                &mut before,
                1.0,
                &mut fonts,
                &mut glyphs,
                tile_x,
                0.0,
                0.0,
                0.0,
                None,
            );
            crate::renderer::display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                &list,
                &mut after,
                1.0,
                &mut fonts,
                &mut glyphs,
                tile_x,
                0.0,
                0.0,
                0.0,
                None,
            );
            assert_eq!(before.data() != after.data(), changed, "tile x={tile_x}");
        }

        let mut changed_alpha = list.clone();
        changed_alpha.commands[0] = PaintCmd::PushOpacity { alpha: 0.8 };
        let damage = simple_paint_damage(&list, &changed_alpha, 1.0).unwrap();
        assert!(damage.iter().any(|rect| rect.x <= 0.0 && rect.right() >= 1200.0));

        let mut inserted = list.clone();
        inserted.commands.insert(
            3,
            PaintCmd::FillRect {
                rect: Rect::new(70.0, 10.0, 20.0, 20.0),
                color: Color::BLACK,
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            },
        );
        let damage = simple_paint_damage(&list, &inserted, 1.0).unwrap();
        assert_eq!(damage.len(), 1);
        assert!(damage[0].right() < 512.0);
    }

    #[test]
    fn changed_bounded_opacity_group_keeps_distant_tiles_and_matches_full_replay() {
        let mut fonts = cosmic_text::FontSystem::new();
        let mut glyphs = cosmic_text::SwashCache::new();
        for scale in [1.0, 2.0] {
            for (old_alpha, new_alpha) in [(0.2, 0.8), (0.8, 0.2)] {
                let mut before = DisplayList::new();
                before.commands = vec![
                    PaintCmd::PushOpacity { alpha: old_alpha },
                    PaintCmd::PushOpacity { alpha: 0.5 },
                    PaintCmd::FillRect {
                        rect: Rect::new(30.0, 20.0, 40.0, 30.0),
                        color: crate::types::Color::rgb(120, 60, 30),
                        radius: [0.0; 4], radius_y: [0.0; 4],
                    },
                    PaintCmd::PopOpacity, PaintCmd::PopOpacity,
                    PaintCmd::BeginFixedPosition,
                    PaintCmd::FillRect {
                        rect: Rect::new(0.0, 0.0, 1.0, 1.0),
                        color: crate::types::Color::BLACK,
                        radius: [0.0; 4], radius_y: [0.0; 4],
                    },
                    PaintCmd::EndFixedPosition,
                ];
                let mut after = before.clone();
                after.commands[0] = PaintCmd::PushOpacity { alpha: new_alpha };
                let damage = simple_paint_damage(&before, &after, scale).unwrap();
                assert!(damage.iter().all(|rect| rect.right() < 512.0));
                let mut previous = PaintSegments::from_display_list(&before, 1200.0, 200.0).unwrap();
                let tiles = &mut previous.segments[0].tiles;
                tiles.update_viewport(Rect::new(0.0, 0.0, 1200.0, 200.0), scale);
                for tx in [0, 1] {
                    tiles.ensure_tile(tx, 0);
                    tiles.mark_clean(tx, 0);
                }
                let mut retained = PaintSegments::from_display_list(&after, 1200.0, 200.0).unwrap();
                retained.retain_unchanged_rasters(previous);
                assert!(retained.segments[0].tiles.tiles[&(0, 0)].dirty);
                assert!(!retained.segments[0].tiles.tiles[&(1, 0)].dirty);
                for tx in [0, 1] {
                    let size = (512.0 * scale) as u32;
                    let mut old = tiny_skia::Pixmap::new(size, size).unwrap();
                    let mut new = old.clone();
                    for (list, pixels) in [(&before, &mut old), (&after, &mut new)] {
                        crate::renderer::display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                            list, pixels, scale, &mut fonts, &mut glyphs,
                            tx as f32 * 512.0, 0.0, 0.0, 0.0, None,
                        );
                    }
                    assert_eq!(old.data() != new.data(), tx == 0);
                }
            }
        }
    }

    #[test]
    fn opacity_group_insertion_removal_is_bounded_but_spatial_effects_reject_reuse() {
        let fill = PaintCmd::FillRect {
            rect: Rect::new(40.0, 20.0, 30.0, 30.0),
            color: crate::types::Color::BLACK,
            radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let before = DisplayList::new();
        let mut after = DisplayList::new();
        after.commands = vec![PaintCmd::PushOpacity { alpha: 0.5 }, fill.clone(), PaintCmd::PopOpacity];
        for (old, new) in [(&before, &after), (&after, &before)] {
            let damage = simple_paint_damage(old, new, 2.0).unwrap();
            assert_eq!(damage.len(), 1);
            assert!(damage[0].x <= 40.0 && damage[0].right() >= 70.0);
            assert!(damage[0].right() < 100.0);
        }
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(simple_paint_damage(&before, &after, scale).is_none());
        }
        let mut transformed = after.clone();
        transformed.commands.insert(1, PaintCmd::PushTransform {
            node_id: 1, transform: [1.0, 0.0, 0.0, 1.0, 700.0, 0.0],
        });
        transformed.commands.insert(3, PaintCmd::PopTransform);
        assert!(simple_paint_damage(&before, &transformed, 1.0).is_none());
        let mut malformed = after.clone();
        malformed.commands.pop();
        assert!(simple_paint_damage(&before, &malformed, 1.0).is_none());
        let mut invalid_alpha = after;
        invalid_alpha.commands[0] = PaintCmd::PushOpacity { alpha: f32::NAN };
        assert!(simple_paint_damage(&before, &invalid_alpha, 1.0).is_none());
    }

    #[test]
    fn transformed_paint_change_does_not_retain_tiles_by_untransformed_bounds() {
        use crate::types::Color;

        let mut before = DisplayList::new();
        before.push(PaintCmd::PushTransform {
            node_id: 1,
            transform: [1.0, 0.0, 0.0, 1.0, 700.0, 0.0],
        });
        before.push(PaintCmd::FillRect {
            rect: Rect::new(10.0, 10.0, 40.0, 40.0),
            color: Color::rgb(0, 0, 255),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        before.push(PaintCmd::PopTransform);
        let mut after = DisplayList::new();
        after.commands = before.commands.clone();
        if let PaintCmd::FillRect { color, .. } = &mut after.commands[1] {
            *color = Color::rgb(255, 0, 0);
        }
        assert!(simple_paint_damage(&before, &after, 1.0).is_none());
    }

    #[test]
    fn balanced_complex_range_equality_retains_only_unaffected_paint() {
        let fill = |x| PaintCmd::FillRect {
            rect: Rect::new(x, 10.0, 40.0, 40.0), color: crate::types::Color::BLACK,
            radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let mut before = DisplayList::new();
        before.commands = vec![
            PaintCmd::PushFilter { filters: vec![(0, 4.0, 0.0, 0.0, crate::types::Color::BLACK)] },
            PaintCmd::PushTransform { node_id: 7, transform: [1.0, 0.0, 0.0, 1.0, 700.0, 0.0] },
            fill(10.0), PaintCmd::PopTransform, PaintCmd::PopFilter, fill(600.0),
        ];
        let mut after = before.clone();
        if let PaintCmd::FillRect { color, .. } = &mut after.commands[5] {
            *color = crate::types::Color::WHITE;
        }
        let damage = simple_paint_damage(&before, &after, 1.0).unwrap();
        assert_eq!(damage.len(), 2);
        assert!(damage.iter().all(|rect| rect.x > 500.0 && rect.right() < 700.0));
        after.commands.push(fill(1100.0));
        assert!(simple_paint_damage(&before, &after, 1.0).is_some());
        if let PaintCmd::FillRect { color, .. } = &mut after.commands[2] {
            *color = crate::types::Color::WHITE;
        }
        assert!(simple_paint_damage(&before, &after, 1.0).is_none(),
            "changed transformed/blurred child needs full effect invalidation");
        let mut malformed = before.clone();
        malformed.commands.swap(3, 4);
        assert!(simple_paint_damage(&malformed, &malformed, 1.0).is_none());
    }

    #[test]
    fn local_shadow_change_invalidates_blur_reach_but_retains_distant_tiles() {
        use crate::types::Color;

        let mut list = DisplayList::new();
        list.push(PaintCmd::BoxShadow {
            rect: Rect::new(505.0, 20.0, 20.0, 20.0),
            color: Color::rgb(0, 0, 255),
            offset_x: 0.0,
            offset_y: 0.0,
            blur: 3.0,
            spread: 0.0,
            inset: false,
            radii: [0.0; 4],
            radii_y: [0.0; 4],
        });
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            color: Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);
        let mut previous = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
        let document = previous
            .segments
            .iter_mut()
            .find(|segment| !segment.fixed)
            .unwrap();
        document
            .tiles
            .update_viewport(Rect::new(0.0, 0.0, 1600.0, 100.0), 1.0);
        for tx in 0..3 {
            document.tiles.ensure_tile(tx, 0);
            document.tiles.mark_clean(tx, 0);
        }
        if let PaintCmd::BoxShadow { color, .. } = &mut list.commands[0] {
            *color = Color::rgb(255, 0, 0);
        }
        let mut rebuilt = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        let document = rebuilt
            .segments
            .iter()
            .find(|segment| !segment.fixed)
            .unwrap();
        assert!(document.tiles.tiles.get(&(0, 0)).unwrap().dirty);
        assert!(document.tiles.tiles.get(&(1, 0)).unwrap().dirty);
        assert!(!document.tiles.tiles.get(&(2, 0)).unwrap().dirty);
    }

    #[test]
    fn inserted_bounded_paint_keeps_unaffected_document_tiles() {
        use crate::types::Color;

        let mut list = DisplayList::new();
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1600.0, 100.0),
            color: Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            color: Color::BLACK,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);
        let mut previous = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
        let document = previous
            .segments
            .iter_mut()
            .find(|segment| !segment.fixed)
            .unwrap();
        document
            .tiles
            .update_viewport(Rect::new(0.0, 0.0, 1600.0, 100.0), 1.0);
        for tx in 0..3 {
            document.tiles.ensure_tile(tx, 0);
            document.tiles.mark_clean(tx, 0);
        }

        list.commands.insert(
            1,
            PaintCmd::FillRect {
                rect: Rect::new(600.0, 10.0, 20.0, 20.0),
                color: Color::rgb(255, 0, 0),
                radius: [0.0; 4],
                radius_y: [0.0; 4],
            },
        );
        let mut rebuilt = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        let document = rebuilt
            .segments
            .iter()
            .find(|segment| !segment.fixed)
            .unwrap();
        assert!(!document.tiles.tiles.get(&(0, 0)).unwrap().dirty);
        assert!(document.tiles.tiles.get(&(1, 0)).unwrap().dirty);
        assert!(!document.tiles.tiles.get(&(2, 0)).unwrap().dirty);
    }

    #[test]
    fn structural_damage_rejects_effect_layers_and_unbounded_commands() {
        use crate::types::Color;

        let fill = PaintCmd::FillRect {
            rect: Rect::new(600.0, 10.0, 20.0, 20.0),
            color: Color::rgb(255, 0, 0),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        };
        let mut before = DisplayList::new();
        before.push(PaintCmd::PushTransform {
            node_id: 1,
            transform: [1.0, 0.0, 0.0, 1.0, 500.0, 0.0],
        });
        before.push(PaintCmd::PopTransform);
        let mut after = DisplayList::new();
        after.commands = before.commands.clone();
        after.commands.insert(1, fill.clone());
        assert!(simple_paint_damage(&before, &after, 1.0).is_none());

        // A `url()` filter graph has no known sampling reach.
        before.commands.clear();
        before.push(PaintCmd::BackdropFilter {
            source_depth: 0,
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            radii: [0.0; 4],
            radii_y: [0.0; 4],
            filters: vec![(20, 0.0, 0.0, 0.0, Color::BLACK)],
        });
        after.commands = before.commands.clone();
        after.push(fill);
        assert!(simple_paint_damage(&before, &after, 1.0).is_none());
    }

    #[test]
    fn removed_bounded_paint_inside_unchanged_clip_has_local_damage() {
        use crate::types::Color;

        let mut before = DisplayList::new();
        before.push(PaintCmd::PushClip {
            rect: Rect::new(0.0, 0.0, 800.0, 100.0),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        before.push(PaintCmd::FillRect {
            rect: Rect::new(550.0, 10.0, 20.0, 20.0),
            color: Color::BLACK,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        before.push(PaintCmd::PopClip);
        let mut after = DisplayList::new();
        after.commands = vec![before.commands[0].clone(), before.commands[2].clone()];
        let damage = simple_paint_damage(&before, &after, 1.0).expect("bounded removal");
        assert_eq!(damage.len(), 1);
        assert!(damage[0].x <= 550.0 && damage[0].right() >= 570.0);
        assert!(damage[0].right() < 600.0);
    }

    #[test]
    fn hover_icon_moves_align_unchanged_text_and_clip_slots() {
        let fill = |x, y, w, color| PaintCmd::FillRect {
            rect: Rect::new(x, y, w, 20.0), color,
            radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let (fixture, _, text) = clipped_text_damage_fixture();
        let mut label = fixture.commands[text].clone();
        if let PaintCmd::Text { x, y, text, .. } = &mut label {
            *x = 600.0; *y = 5.0; *text = "Unchanged".into();
        }
        let mut before = DisplayList::new();
        before.commands = vec![
            fill(0.0, 0.0, 768.0, crate::types::Color::WHITE),
            fill(10.0, 0.0, 20.0, crate::types::Color::BLACK),
            label,
            PaintCmd::PushClip { rect: Rect::new(0.0, 30.0, 768.0, 40.0),
                radius: [0.0; 4], radius_y: [0.0; 4] },
            fill(100.0, 40.0, 50.0, crate::types::Color::rgb(30, 90, 150)),
            PaintCmd::PopClip,
        ];
        let mut after = before.clone();
        after.commands.remove(1);
        after.commands.insert(4, fill(10.0, 40.0, 20.0, crate::types::Color::BLACK));
        let mut fonts = webcanvas::fonts::bootstrap_font_system();
        let mut swash = cosmic_text::SwashCache::new();
        for scale in [1.0, 2.0] {
            for (old, new) in [(&before, &after), (&after, &before)] {
                let damage = simple_paint_damage(old, new, scale).expect("only two icons changed");
                assert_eq!(damage.len(), 2);
                assert!(damage.iter().all(|rect| rect.right() < 40.0));
                let mut a = tiny_skia::Pixmap::new((768.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                let mut b = a.clone();
                for (list, pixels) in [(old, &mut a), (new, &mut b)] {
                    super::super::display_list_replay::replay_with_scroll(
                        list, pixels, scale, &mut fonts, &mut swash, 0.0, 0.0);
                }
                assert_ne!(a.data(), b.data());
                for y in 0..a.height() {
                    for x in 0..a.width() {
                        if !damage.iter().any(|rect| rect.contains(x as f32 / scale, y as f32 / scale)) {
                            assert_eq!(a.pixel(x, y), b.pixel(x, y), "DPR={scale} ({x},{y})");
                        }
                    }
                }
            }
        }
        let mut changed_clip = after.clone();
        if let PaintCmd::PushClip { rect, .. } = &mut changed_clip.commands[2] {
            rect.w = 20.0;
        }
        for scale in [1.0, 2.0] {
            let damage = simple_paint_damage(&before, &changed_clip, scale)
                .expect("changed clip is bounded together with its complete contents");
            assert_scoped_damage_pixels(&before, &changed_clip, &damage, scale);
        }
    }

    #[test]
    fn text_ink_damage_matches_cold_pixels_at_fractional_negative_origins_and_scroll() {
        use super::super::display_list_replay;
        use crate::types::Color;
        for scale in [1.0, 2.0] {
            for origin in [(0.0, 0.0), (12.375, 8.625), (-3.125, -2.75)] {
                for text in ["  fÁgj italic overhang", "שלום العربية 日本語 fallback"] {
                    let mut before = DisplayList::new();
                    before.commands = vec![
                        PaintCmd::BeginStackingContext { node_id: 7, z_index: 1 },
                        PaintCmd::Text {
                            font_synthesis: Default::default(),
                            font_features: None,
                            selection: None, x: -3.25, y: 15.625, text: text.into(),
                            font_family: "UnavailableInkTestFamily, sans-serif".into(),
                            font_size: 22.0, font_weight: 400, font_style: 1,
                            font_stretch: 100.0, line_height: 27.5, color: Color::BLACK,
                            decoration: Default::default(), letter_spacing: 0.375,
                            word_spacing: 0.0, small_caps: false,
                        }, PaintCmd::EndStackingContext,
                    ];
                    let mut after = before.clone();
                    if let PaintCmd::Text { color, .. } = &mut after.commands[1] {
                        *color = Color::rgb(180, 20, 70);
                    }
                    assert!(simple_paint_damage(&before, &after, scale).is_none(),
                        "no-resolver callers must retain their unbounded-text fallback");
                    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
                    let mut glyphs = cosmic_text::SwashCache::new();
                    let damage = simple_paint_damage_with_text_ink(&before, &after, scale,
                        |command| display_list_replay::text_command_ink_bounds(command,
                            &mut fonts, &mut glyphs, scale, origin)).expect("canonical glyph ink");
                    assert!(!damage.is_empty());
                    let mut actual = tiny_skia::Pixmap::new((320.0 * scale) as u32,
                        (100.0 * scale) as u32).unwrap();
                    let mut expected = actual.clone();
                    display_list_replay::replay_with_scroll(&before, &mut actual, scale,
                        &mut fonts, &mut glyphs, origin.0, origin.1);
                    display_list_replay::replay_with_scroll(&after, &mut expected, scale,
                        &mut fonts, &mut glyphs, origin.0, origin.1);
                    assert_ne!(actual.data(), expected.data(), "must change actual glyph pixels");
                    let ink = damage.iter().copied().reduce(|a, b| {
                        let x = a.x.min(b.x);
                        let y = a.y.min(b.y);
                        Rect::new(x, y, a.right().max(b.right()) - x,
                            a.bottom().max(b.bottom()) - y)
                    }).unwrap();
                    assert!(ink.w * ink.h < 320.0 * 100.0, "damage remains local");
                    let clip = Rect::new(ink.x - origin.0, ink.y - origin.1, ink.w, ink.h);
                    let left = (clip.x * scale).floor().max(0.0) as usize;
                    let top = (clip.y * scale).floor().max(0.0) as usize;
                    let right = (clip.right() * scale).ceil().min(actual.width() as f32).max(0.0) as usize;
                    let bottom = (clip.bottom() * scale).ceil().min(actual.height() as f32).max(0.0) as usize;
                    let stride = actual.width() as usize * 4;
                    for row in top..bottom {
                        actual.data_mut()[row * stride + left * 4..row * stride + right * 4].fill(0);
                    }
                    display_list_replay::replay_with_scroll_clip(&after, &mut actual, scale,
                        &mut fonts, &mut glyphs, origin.0, origin.1, clip);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("canonical ink DPR={scale} origin={origin:?} text={text:?}"));
                }
            }
        }
    }

    #[test]
    fn text_ink_damage_keeps_unsupported_effect_decoration_and_scope_fallbacks() {
        let (fixture, shadow, text) = clipped_text_damage_fixture();
        let mut before = DisplayList::new();
        before.commands = vec![PaintCmd::BeginStackingContext { node_id: 7, z_index: 1 },
            fixture.commands[text].clone(), PaintCmd::EndStackingContext];
        let mut after = before.clone();
        if let PaintCmd::Text { color, .. } = &mut after.commands[1] {
            *color = crate::types::Color::WHITE;
        }
        let ink = |_: &PaintCmd| Some(Rect::new(0.0, 0.0, 20.0, 20.0));
        assert!(simple_paint_damage_with_text_ink(&before, &after, 1.0, ink).is_some());
        for (start, end) in [
            (PaintCmd::PushTransform { node_id: 7, transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] }, PaintCmd::PopTransform),
            (PaintCmd::PushFilter { filters: vec![(0, 2.0, 0.0, 0.0, crate::types::Color::BLACK)] }, PaintCmd::PopFilter),
        ] {
            let mut a = before.clone();
            let mut b = after.clone();
            for list in [&mut a, &mut b] {
                list.commands.insert(0, start.clone());
                list.commands.push(end.clone());
            }
            assert!(simple_paint_damage_with_text_ink(&a, &b, 1.0, ink).is_none());
        }
        let mut malformed = after.clone();
        malformed.commands.pop();
        assert!(simple_paint_damage_with_text_ink(&before, &malformed, 1.0, ink).is_none());
        for kind in 0..3 {
            let mut decorated = after.clone();
            if let PaintCmd::Text { decoration, .. } = &mut decorated.commands[1] {
                decoration.underline = kind == 0;
                decoration.overline = kind == 1;
                decoration.strikethrough = kind == 2;
            }
            assert!(simple_paint_damage_with_text_ink(&before, &decorated, 1.0, ink).is_none());
        }
        let mut shadowed = after.clone();
        shadowed.commands.insert(1, fixture.commands[shadow].clone());
        assert!(simple_paint_damage_with_text_ink(&before, &shadowed, 1.0, ink).is_none());
    }

    #[test]
    fn segment_text_ink_retention_preserves_clipped_shadow_proof_with_unbounded_plain_text() {
        use super::super::{display_list_replay, text_ink_at_retained_origins};
        let (mut before, _, text) = clipped_text_damage_fixture();
        let mut plain = before.commands[text].clone();
        if let PaintCmd::Text { x, y, .. } = &mut plain { *x = 3.25; *y = 140.625; }
        before.commands.push(plain);
        let mut after = before.clone();
        if let PaintCmd::PushOpacity { alpha } = &mut after.commands[1] { *alpha = 0.4; }
        if let Some(PaintCmd::Text { color, .. }) = after.commands.last_mut() {
            *color = crate::types::Color::WHITE;
        }
        for scale in [1.0, 2.0] {
            assert!(simple_paint_damage(&before, &after, scale).is_none());
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut old = retention_trace_segment(before.clone(), false);
            old.tiles.scale = scale;
            old.tiles.ensure_tile(0, 0);
            display_list_replay::replay_with_scroll(&before,
                &mut old.tiles.tiles.get_mut(&(0, 0)).unwrap().pixmap, scale,
                &mut fonts, &mut glyphs, 0.0, 0.0);
            old.tiles.mark_clean(0, 0);
            let mut next = PaintSegments { segments: vec![retention_trace_segment(after.clone(), false)] };
            let mut measures = 0;
            assert_eq!(next.retain_rasters_with_text_ink(PaintSegments { segments: vec![old] }, 1,
                |command, scale, retained| {
                    measures += 1;
                    assert!(matches!(command, PaintCmd::Text { .. }));
                    text_ink_at_retained_origins(command, &mut fonts, &mut glyphs,
                        scale, (0.0, 0.0), Some(retained))
                }), 1);
            assert!(measures > 0);
            let tile = next.segments[0].tiles.tiles.get_mut(&(0, 0)).unwrap();
            assert!(tile.dirty);
            tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
            display_list_replay::replay_with_scroll(&after, &mut tile.pixmap, scale,
                &mut fonts, &mut glyphs, 0.0, 0.0);
            let mut cold = tiny_skia::Pixmap::new(tile.pixmap.width(), tile.pixmap.height()).unwrap();
            display_list_replay::replay_with_scroll(&after, &mut cold, scale,
                &mut fonts, &mut glyphs, 0.0, 0.0);
            assert_clipped_text_pixels(&tile.pixmap, &cold, "mixed clipped shadow/unbounded plain ink");
        }
    }

    fn clipped_text_damage_fixture() -> (DisplayList, usize, usize) {
        use crate::types::Color;
        let fill = |rect, color| PaintCmd::FillRect {
            rect, color, radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let mut list = DisplayList::new();
        list.push(fill(Rect::new(0.0, 0.0, 1024.0, 512.0), Color::rgba(30, 50, 70, 160)));
        list.push(PaintCmd::PushOpacity { alpha: 0.65 });
        list.push(PaintCmd::PushClip { rect: Rect::new(24.25, 18.5, 280.5, 96.25),
            radius: [9.0; 4], radius_y: [6.0; 4] });
        list.push(PaintCmd::PushClip { rect: Rect::new(32.5, 24.25, 260.75, 80.5),
            radius: [3.0; 4], radius_y: [5.0; 4] });
        list.push(fill(Rect::new(20.0, 20.0, 300.0, 100.0), Color::rgba(180, 140, 40, 170)));
        let shadow = list.commands.len();
        list.push(PaintCmd::TextShadow {
            font_synthesis: Default::default(),
            font_features: None,
            x: -120.25, y: 28.5, text: "Long clipped shadow WWii 0123456789 WWWWWW".into(),
            font_family: "sans-serif".into(), font_size: 28.0, font_weight: 400, font_style: 0,
            font_stretch: 100.0, line_height: 34.0, color: Color::rgba(20, 10, 160, 180),
            blur: 5.0, letter_spacing: 0.5, word_spacing: 0.0, small_caps: false,
        });
        let text = list.commands.len();
        list.push(PaintCmd::Text {
            font_synthesis: Default::default(),
            font_features: None,
            selection: None,
            x: -120.25, y: 25.5, text: "Long clipped glyph WWii 0123456789 WWWWWW".into(),
            font_family: "sans-serif".into(), font_size: 28.0, font_weight: 400, font_style: 0,
            font_stretch: 100.0, line_height: 34.0, color: Color::rgb(20, 40, 180),
            decoration: Default::default(), letter_spacing: 0.5, word_spacing: 0.0, small_caps: false,
        });
        list.push(fill(Rect::new(60.25, 35.5, 100.0, 35.0), Color::rgba(20, 180, 40, 90)));
        list.push(PaintCmd::PopClip);
        list.push(PaintCmd::PopClip);
        list.push(PaintCmd::PopOpacity);
        list.push(fill(Rect::new(600.25, 20.5, 120.0, 100.0), Color::rgba(160, 30, 80, 180)));
        (list, shadow, text)
    }

    #[test]
    fn global_fixed_scroll_damage_matches_full_tiles_both_directions_and_scale() {
        use super::super::display_list_replay;
        use crate::types::Color;
        let fill = |rect, color| PaintCmd::FillRect {
            rect, color, radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let mut list = DisplayList::new();
        // A partial document clip deliberately makes segment extraction unsafe.
        list.push(PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 1024.0, 2100.0),
            radius: [8.0; 4], radius_y: [8.0; 4] });
        list.push(fill(Rect::new(0.0, 0.0, 1024.0, 3000.0), Color::WHITE));
        for row in 0..5 {
            list.push(fill(Rect::new(90.0, row as f32 * 512.0 + 140.0, 700.0, 100.0),
                Color::rgb(20, 80, 130)));
        }
        let identity = PaintCmd::PushTransform { node_id: 99,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
        let mut header = fixed_regional_fixture().0;
        header.commands.insert(1, identity.clone());
        header.commands.insert(2, identity.clone());
        header.commands.insert(header.commands.len() - 1, PaintCmd::PopTransform);
        header.commands.insert(header.commands.len() - 1, PaintCmd::PopTransform);
        list.commands.extend(header.commands);
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::PushOpacity { alpha: 0.9 });
        list.push(fill(Rect::new(800.25, 650.5, 180.0, 70.0), Color::rgb(30, 170, 110)));
        list.push(PaintCmd::PopOpacity);
        list.push(PaintCmd::EndFixedPosition);
        // Later document paint stays later; no overlay is extracted or reordered.
        list.push(fill(Rect::new(820.0, 690.0, 30.0, 1300.0), Color::rgba(190, 40, 80, 110)));
        list.push(PaintCmd::PopClip);
        list.commands.insert(0, identity);
        list.push(PaintCmd::PopTransform);
        assert!(PaintSegments::from_display_list(&list, 1024.0, 3000.0).is_none());
        for scale in [1.0, 2.0] {
            let mut fonts = webcanvas::fonts::bootstrap_font_system();
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut tiles = TileManager::new();
            tiles.scale = scale;
            let mut old_scroll = (0.0, 0.0);
            for tx in 0..2 {
                for ty in 0..5 {
                    tiles.ensure_tile(tx, ty);
                    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                        &list, &mut tiles.tiles.get_mut(&(tx, ty)).unwrap().pixmap,
                        scale, &mut fonts, &mut glyphs, tx as f32 * 512.0, ty as f32 * 512.0,
                        old_scroll.0, old_scroll.1, None);
                    tiles.mark_clean(tx, ty);
                }
            }
            for new_scroll in [(12.5, 530.25), (0.0, 1100.5), (12.5, 530.25), (0.0, 0.0)] {
                let damage = fixed_scroll_damage(&list, old_scroll, new_scroll, scale).unwrap();
                for rect in damage { tiles.invalidate_rect(&rect); }
                let work = tiles.tiles.values().filter(|tile| tile.dirty).count();
                assert!(work > 0 && work < tiles.tiles.len(), "bounded fixed work: {work}");
                let mut fresh = tiny_skia::Pixmap::new((512.0 * scale) as u32,
                    (512.0 * scale) as u32).unwrap();
                for tx in 0..2 {
                    for ty in 0..5 {
                        if tiles.tiles[&(tx, ty)].dirty {
                            let tile = tiles.tiles.get_mut(&(tx, ty)).unwrap();
                            tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                            display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                                &list, &mut tile.pixmap, scale, &mut fonts, &mut glyphs,
                                tx as f32 * 512.0, ty as f32 * 512.0,
                                new_scroll.0, new_scroll.1, None);
                            tiles.mark_clean(tx, ty);
                        }
                        fresh.fill(tiny_skia::Color::TRANSPARENT);
                        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                            &list, &mut fresh, scale, &mut fonts, &mut glyphs,
                            tx as f32 * 512.0, ty as f32 * 512.0,
                            new_scroll.0, new_scroll.1, None);
                        assert_clipped_text_pixels(&tiles.tiles[&(tx, ty)].pixmap, &fresh,
                            &format!("fixed scroll DPR={scale} tile={tx},{ty} {old_scroll:?}->{new_scroll:?}"));
                    }
                }
                old_scroll = new_scroll;
            }
        }
    }

    #[test]
    fn global_fixed_scroll_damage_rejection_identifies_unclipped_text() {
        let mut list = fixed_regional_fixture().0;
        list.commands.remove(3);
        list.commands.remove(5);
        let mut rejection = ("eligible", 0);
        assert!(fixed_scroll_damage_with_reason(&list, (0.0, 0.0), (0.0, 40.0),
            1.0, &mut rejection).is_none());
        assert_eq!(rejection, ("fixed-text-without-local-clip", 3));
    }

    #[test]
    fn global_fixed_scroll_damage_accepts_only_exact_balanced_identity() {
        let list = fixed_regional_fixture().0;
        let expected = fixed_scroll_damage(&list, (0.0, 0.0), (12.5, 40.25), 2.0).unwrap();
        let mut identity = list.clone();
        identity.commands.insert(1, PaintCmd::PushTransform { node_id: 99,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] });
        identity.commands.insert(identity.commands.len() - 1, PaintCmd::PopTransform);
        assert_eq!(fixed_scroll_damage(&identity, (0.0, 0.0), (12.5, 40.25), 2.0), Some(expected));
        for matrix in [
            [1.0, 0.0, 0.0, 1.0, f32::EPSILON, 0.0],
            [1.0, 0.0, 0.0, 1.0, f32::NAN, 0.0],
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.0],
        ] {
            let mut changed = identity.clone();
            if let PaintCmd::PushTransform { transform, .. } = &mut changed.commands[1] {
                *transform = matrix;
            }
            assert!(fixed_scroll_damage(&changed, (0.0, 0.0), (12.5, 40.25), 2.0).is_none());
        }
        identity.commands.remove(identity.commands.len() - 2);
        assert!(fixed_scroll_damage(&identity, (0.0, 0.0), (12.5, 40.25), 2.0).is_none());
    }

    #[test]
    fn global_fixed_scroll_damage_rejects_unsafe_scopes_and_unbounded_text() {
        let list = fixed_regional_fixture().0;
        assert!(fixed_scroll_damage(&list, (0.0, 0.0), (0.0, 40.0), 1.0).is_some());
        let transform = PaintCmd::PushTransform { node_id: 99,
            transform: [1.0, 0.0, 0.0, 1.0, 20.0, 0.0] };
        let mut nested = list.clone();
        nested.commands.insert(1, transform.clone());
        nested.commands.insert(nested.commands.len() - 1, PaintCmd::PopTransform);
        assert!(fixed_scroll_damage(&nested, (0.0, 0.0), (0.0, 40.0), 1.0).is_none());
        let mut ancestor = list.clone();
        ancestor.commands.insert(0, transform);
        ancestor.push(PaintCmd::PopTransform);
        assert!(fixed_scroll_damage(&ancestor, (0.0, 0.0), (0.0, 40.0), 1.0).is_none());
        for (push, pop) in [
            (PaintCmd::PushFilter { filters: Vec::new() }, PaintCmd::PopFilter),
            (PaintCmd::PushMaskGroup { layers: Vec::new() }, PaintCmd::PopMask),
            (PaintCmd::PushBlendMode { mode: 1 }, PaintCmd::PopBlendMode),
        ] {
            let mut effect = list.clone();
            effect.commands.insert(1, push);
            effect.commands.insert(effect.commands.len() - 1, pop);
            assert!(fixed_scroll_damage(&effect, (0.0, 0.0), (0.0, 40.0), 1.0).is_none());
        }
        let mut backdrop = list.clone();
        backdrop.push(PaintCmd::BackdropFilter {
            source_depth: 0,
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            radii: [0.0; 4], radii_y: [0.0; 4],
            filters: vec![(20, 0.0, 0.0, 0.0, crate::types::Color::BLACK)],
        });
        assert!(fixed_scroll_damage(&backdrop, (0.0, 0.0), (0.0, 40.0), 1.0).is_none(),
            "a url() backdrop graph has no known sampling reach");
        let mut unbounded = list.clone();
        unbounded.commands.remove(3);
        unbounded.commands.remove(5);
        assert!(fixed_scroll_damage(&unbounded, (0.0, 0.0), (0.0, 40.0), 1.0).is_none());
        let mut malformed = list.clone();
        malformed.commands.pop();
        assert!(fixed_scroll_damage(&malformed, (0.0, 0.0), (0.0, 40.0), 1.0).is_none());
        assert!(fixed_scroll_damage(&list, (0.0, 0.0), (0.0, 40.0), f32::NAN).is_none());
    }

    fn fixed_regional_fixture() -> (DisplayList, usize, usize) {
        use crate::types::Color;
        let mut list = DisplayList::new();
        list.commands = vec![
            PaintCmd::BeginFixedPosition,
            PaintCmd::PushOpacity { alpha: 0.65 },
            PaintCmd::FillRect { rect: Rect::new(0.0, 0.0, 512.0, 128.0),
                color: Color::rgba(100, 50, 180, 80), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::PushClip { rect: Rect::new(12.25, 10.5, 200.5, 70.75),
                radius: [7.0; 4], radius_y: [5.0; 4] },
            PaintCmd::Text {
                font_synthesis: Default::default(),
                font_features: None, selection: None, x: -80.25, y: 20.5, text: "Clipped fixed WWii 0123456789 WWWWWWWWW".into(),
                font_family: "sans-serif".into(), font_size: 22.0, font_weight: 400, font_style: 0,
                font_stretch: 100.0, line_height: 28.0, color: Color::rgb(20, 40, 180),
                decoration: Default::default(), letter_spacing: 0.5, word_spacing: 0.0, small_caps: false },
            PaintCmd::FillRect { rect: Rect::new(40.25, 25.5, 60.0, 25.0),
                color: Color::rgba(40, 120, 180, 70), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::PopClip,
            PaintCmd::FillRect { rect: Rect::new(280.0, 20.0, 100.0, 50.0),
                color: Color::rgba(160, 30, 80, 180), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::PopOpacity, PaintCmd::EndFixedPosition,
        ];
        (list, 4, 5)
    }

    fn fixed_regional_segment(list: DisplayList, surface: Option<FixedSurface>) -> PaintSegment {
        PaintSegment { list, fixed: true, backdrop_dependent: false, tiles: TileManager::new(),
            fixed_surface: surface, direct_image_update: false }
    }

    fn projected_scope_fixture(alpha: f32) -> DisplayList {
        let (fixed, _, _) = fixed_regional_fixture();
        let mut list = DisplayList::new();
        list.commands = vec![
            PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 512.0, 160.0),
                radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::PushClip { rect: Rect::new(12.25, 10.5, 200.5, 70.75),
                radius: [7.0; 4], radius_y: [5.0; 4] },
            PaintCmd::PushOpacity { alpha },
            PaintCmd::PushFilter { filters: vec![(1, 0.75, 0.0, 0.0, crate::types::Color::BLACK)] },
            fixed.commands[4].clone(), fixed.commands[5].clone(),
            PaintCmd::PopFilter, PaintCmd::PopOpacity, PaintCmd::PopClip,
            PaintCmd::PushOpacity { alpha: 0.3 },
            PaintCmd::PushClip { rect: Rect::new(5.25, 6.5, 10.0, 12.0),
                radius: [3.0; 4], radius_y: [2.0; 4] },
            PaintCmd::PopClip, PaintCmd::PopOpacity,
        ];
        list.commands.extend(fixed.commands);
        list.commands.extend([
            PaintCmd::PushClip { rect: Rect::new(200.25, 25.5, 150.5, 90.75),
                radius: [6.0; 4], radius_y: [4.0; 4] },
            PaintCmd::PushOpacity { alpha: 0.45 },
            PaintCmd::FillRect { rect: Rect::new(180.0, 30.0, 190.0, 65.0),
                color: crate::types::Color::rgba(30, 160, 80, 170),
                radius: [5.0; 4], radius_y: [3.0; 4] },
            PaintCmd::PopOpacity, PaintCmd::PopClip, PaintCmd::PopClip,
        ]);
        list
    }

    fn unpruned_scope_segments(list: &DisplayList) -> PaintSegments {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { KEEP_EMPTY_PROJECTED_SCOPES.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(KEEP_EMPTY_PROJECTED_SCOPES.with(|flag| flag.replace(true)));
        PaintSegments::from_display_list(list, 512.0, 160.0).unwrap()
    }

    fn projected_segment_pixels(
        segments: &PaintSegments, scale: f32, scroll: (f32, f32),
        fonts: &mut cosmic_text::FontSystem, swash: &mut cosmic_text::SwashCache,
    ) -> tiny_skia::Pixmap {
        let width = (512.0 * scale) as u32;
        let height = (160.0 * scale) as u32;
        let mut actual = tiny_skia::Pixmap::new(width, height).unwrap();
        for segment in &segments.segments {
            let mut layer = tiny_skia::Pixmap::new(width, height).unwrap();
            super::super::display_list_replay::replay_with_scroll(&segment.list, &mut layer,
                scale, fonts, swash, scroll.0, scroll.1);
            actual.draw_pixmap(0, 0, layer.as_ref(), &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::identity(), None);
        }
        actual
    }

    fn projected_nonoverlapping_scope_fixture() -> DisplayList {
        let mut list = DisplayList::new();
        list.push(PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 512.0, 160.0),
            radius: [0.0; 4], radius_y: [0.0; 4] });
        for (row, y) in [10.0, 65.0, 115.0].into_iter().enumerate() {
            if row == 1 { list.push(PaintCmd::BeginFixedPosition); }
            list.commands.extend([
                PaintCmd::PushClip { rect: Rect::new(12.25, y - 4.5, 200.5, 40.75),
                    radius: [7.0; 4], radius_y: [5.0; 4] },
                PaintCmd::PushOpacity { alpha: 1.0 },
                PaintCmd::FillRect { rect: Rect::new(20.0, y, 100.0, 20.0),
                    color: crate::types::Color::rgb(30, 80, 160),
                    radius: [0.0; 4], radius_y: [0.0; 4] },
                PaintCmd::PopOpacity, PaintCmd::PopClip,
            ]);
            if row == 1 { list.push(PaintCmd::EndFixedPosition); }
        }
        list.push(PaintCmd::PopClip);
        list
    }

    #[test]
    fn projected_empty_scopes_match_unpruned_and_full_replay_at_dpr() {
        use super::super::display_list_replay;
        for scale in [1.0, 2.0] {
            for scroll in [(0.0, 0.0), (8.25, 4.5)] {
                let list = projected_scope_fixture(0.65);
                let projected = PaintSegments::from_display_list(&list, 512.0, 160.0).unwrap();
                let reference = unpruned_scope_segments(&list);
                assert_eq!(projected.segments.iter().map(|segment| segment.fixed).collect::<Vec<_>>(),
                    [false, true, false]);
                // Empty pairs in projections: D0=8, F1=14, D2=10 commands.
                assert_eq!(reference.segments.iter().zip(&projected.segments)
                    .map(|(old, new)| old.list.commands.len() - new.list.commands.len())
                    .collect::<Vec<_>>(), [8, 14, 10]);
                let width = (512.0 * scale) as u32;
                let height = (160.0 * scale) as u32;
                let mut fonts = webcanvas::fonts::bootstrap_font_system();
                let mut swash = cosmic_text::SwashCache::new();
                // Keep the overlapping translucent fixture on the same grouping
                // oracle: old segmented replay can round differently from one pass.
                let expected = projected_segment_pixels(&reference, scale, scroll, &mut fonts, &mut swash);
                let actual = projected_segment_pixels(&projected, scale, scroll, &mut fonts, &mut swash);
                assert_clipped_text_pixels(&actual, &expected,
                    &format!("pruned vs unpruned segmented DPR={scale}, scroll={scroll:?}"));

                let opaque = projected_nonoverlapping_scope_fixture();
                let mut expected = tiny_skia::Pixmap::new(width, height).unwrap();
                display_list_replay::replay_with_scroll(&opaque, &mut expected, scale,
                    &mut fonts, &mut swash, scroll.0, scroll.1);
                for (name, segments) in [("unpruned", unpruned_scope_segments(&opaque)),
                    ("projected", PaintSegments::from_display_list(&opaque, 512.0, 160.0).unwrap())] {
                    let actual = projected_segment_pixels(&segments, scale, scroll, &mut fonts, &mut swash);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("nonoverlapping full parity projection={name}, DPR={scale}, scroll={scroll:?}"));
                }
            }
        }
    }

    #[test]
    fn projected_closed_row_scope_change_retains_unrelated_fixed_and_document_rasters() {
        let before = projected_scope_fixture(0.65);
        let mut after = projected_scope_fixture(0.4);
        if let PaintCmd::PushClip { rect, .. } = &mut after.commands[1] { rect.x += 0.5; }
        let reference_before = unpruned_scope_segments(&before);
        let reference_after = unpruned_scope_segments(&after);
        assert!(reference_before.segments[1].list.commands != reference_after.segments[1].list.commands);
        let mut previous = PaintSegments::from_display_list(&before, 512.0, 160.0).unwrap();
        previous.segments[1].fixed_surface = Some(FixedSurface::from_viewport(
            tiny_skia::Pixmap::new(512, 160).unwrap(), 1.0));
        let address = previous.segments[1].fixed_surface.as_ref().unwrap().image.data().as_ptr();
        previous.segments[2].tiles.ensure_tile(0, 0);
        previous.segments[2].tiles.mark_clean(0, 0);
        let mut next = PaintSegments::from_display_list(&after, 512.0, 160.0).unwrap();
        assert!(previous.segments[0].list.commands != next.segments[0].list.commands);
        assert_eq!(previous.segments[1].list.commands, next.segments[1].list.commands);
        assert_eq!(previous.segments[2].list.commands, next.segments[2].list.commands);
        assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 2);
        assert_eq!(next.segments[1].fixed_surface.as_ref().unwrap().image.data().as_ptr(), address);
        assert!(next.segments[1].fixed_surface.as_ref().unwrap().pending.is_none());
        assert!(!next.segments[2].tiles.tiles[&(0, 0)].dirty);
    }

    #[test]
    fn projected_scope_pruning_keeps_malformed_lists_fixed_wrappers_and_transparent_paint() {
        let clip = PaintCmd::PushClip { rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            radius: [0.0; 4], radius_y: [0.0; 4] };
        for mut commands in [
            vec![clip.clone(), PaintCmd::PopClip, PaintCmd::PopOpacity],
            vec![clip.clone(), PaintCmd::PushOpacity { alpha: 0.5 }, PaintCmd::PopClip, PaintCmd::PopOpacity],
            vec![clip.clone()],
        ] {
            let original = commands.clone();
            assert_eq!(prune_empty_projected_scopes(&mut commands), 0);
            assert_eq!(commands, original);
        }
        let mut commands = vec![PaintCmd::BeginFixedPosition, PaintCmd::EndFixedPosition,
            clip, PaintCmd::FillRect { rect: Rect::new(100.0, 100.0, 1.0, 1.0),
                color: crate::types::Color::rgba(0, 0, 0, 0), radius: [0.0; 4], radius_y: [0.0; 4] },
            PaintCmd::PopClip];
        let original = commands.clone();
        assert_eq!(prune_empty_projected_scopes(&mut commands), 0);
        assert_eq!(commands, original);
    }

    #[test]
    fn projected_scope_pruning_preserves_native_control_command_locations() {
        use super::super::{NativeControlCommandIndex, Renderer};
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp("<input value='scope fixture'>", 512.0, 160.0);
        let mut pixels = tiny_skia::Pixmap::new(512, 160).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let command = renderer.cached_display_list.as_ref().unwrap().commands.iter()
            .find(|command| matches!(command, PaintCmd::FormElement { .. })).unwrap().clone();
        let mut list = projected_scope_fixture(0.65);
        let fixed = list.commands.iter().position(|command| matches!(command, PaintCmd::BeginFixedPosition)).unwrap();
        for (position, id) in [(fixed + 1, 42), (fixed, 41)] {
            let mut control = command.clone();
            if let PaintCmd::FormElement { node_id, .. } = &mut control { *node_id = id; }
            list.commands.insert(position, control);
        }
        let segments = PaintSegments::from_display_list(&list, 512.0, 160.0).unwrap();
        let index = NativeControlCommandIndex::build(&list, Some(&segments));
        for (id, segment, fixed) in [(41, 0, false), (42, 1, true)] {
            let location = &index.controls[&id];
            assert_eq!(location.fixed, fixed);
            assert_eq!(location.segments.len(), 1);
            let (owner, position) = location.segments[0];
            assert_eq!(owner, segment);
            assert_eq!(segments.segments[owner].list.commands[position], list.commands[location.command]);
        }
    }

    #[test]
    fn projected_empty_effect_scopes_preserve_destination_pixels_at_dpr() {
        use super::super::display_list_replay;
        let mut list = projected_scope_fixture(0.65);
        let at = list.commands.iter().position(|command| matches!(command, PaintCmd::BeginFixedPosition)).unwrap();
        let mut empty = vec![PaintCmd::PushFilter {
            filters: (0..=9).map(|kind| (kind, 0.75, 2.25, -1.5,
                crate::types::Color::rgba(30, 80, 120, 170))).collect(),
        }];
        for mode in 0..=15 {
            empty.extend([PaintCmd::PushBlendMode { mode }, PaintCmd::PopBlendMode]);
        }
        let rect = Rect::new(5.25, 6.5, 30.0, 20.0);
        empty.extend([
            PaintCmd::PushMask { rect, no_clip: false, origin: rect, tile: rect,
                data: super::super::display_list::ImageRef::Owned(Vec::new(), 0, 0),
                luminance: true, repeat_x_mode: 0, repeat_y_mode: 0 },
            PaintCmd::PushMaskGroup { layers: Vec::new() },
            PaintCmd::PopMask, PaintCmd::PopMask, PaintCmd::PopFilter,
        ]);
        assert_eq!(empty.len(), 38);
        list.commands.splice(at..at, empty);
        let mut pruned = list.clone();
        assert_eq!(prune_empty_projected_scopes(&mut pruned.commands), 42);
        for scale in [1.0, 2.0] {
            let mut fonts = webcanvas::fonts::bootstrap_font_system();
            let mut swash = cosmic_text::SwashCache::new();
            let mut expected = tiny_skia::Pixmap::new((512.0 * scale) as u32,
                (160.0 * scale) as u32).unwrap();
            expected.fill(tiny_skia::Color::from_rgba8(40, 70, 100, 180));
            let mut actual = expected.clone();
            display_list_replay::replay_with_scroll(&list, &mut expected, scale,
                &mut fonts, &mut swash, 0.0, 0.0);
            display_list_replay::replay_with_scroll(&pruned, &mut actual, scale,
                &mut fonts, &mut swash, 0.0, 0.0);
            assert_clipped_text_pixels(&actual, &expected, &format!("empty effects DPR={scale}"));
        }
        let mut backdrop = vec![PaintCmd::PushOpacity { alpha: 0.5 },
            PaintCmd::BackdropFilter { source_depth: 0, rect, radii: [3.0; 4], radii_y: [2.0; 4],
                filters: vec![(1, 0.75, 0.0, 0.0, crate::types::Color::BLACK)] },
            PaintCmd::PopOpacity];
        let original = backdrop.clone();
        assert_eq!(prune_empty_projected_scopes(&mut backdrop), 0);
        assert_eq!(backdrop, original);
    }

    fn fixed_regional_transform_fixture(transform: [f32; 6]) -> (DisplayList, usize, usize) {
        let (mut list, _, fill) = fixed_regional_fixture();
        let start = fill + 1;
        list.commands.splice(start..start, [
            PaintCmd::PushTransform { node_id: 91, transform },
            PaintCmd::PushClip { rect: Rect::new(17.25, 11.5, 150.5, 75.25),
                radius: [9.0; 4], radius_y: [6.0; 4] },
            PaintCmd::PushOpacity { alpha: 0.55 },
            PaintCmd::FillRect { rect: Rect::new(25.25, 20.5, 110.5, 50.25),
                color: crate::types::Color::rgba(180, 80, 30, 170),
                radius: [4.0; 4], radius_y: [3.0; 4] },
            PaintCmd::BoxShadow { rect: Rect::new(25.25, 20.5, 110.5, 50.25),
                color: crate::types::Color::rgba(30, 10, 90, 140), offset_x: 2.5,
                offset_y: -1.25, blur: 3.5, spread: 0.75, inset: false,
                radii: [4.0; 4], radii_y: [3.0; 4] },
            PaintCmd::PopOpacity, PaintCmd::PopClip, PaintCmd::PopTransform,
        ]);
        (list, fill, start)
    }

    #[test]
    fn fixed_regional_unchanged_transform_matches_full_hover_replay_at_dpr() {
        use super::super::display_list_replay;
        for scale in [1.0, 2.0] {
            for transform in [
                [1.0, 0.12, -0.08, 1.0, 5.25, -3.5],
                [0.8, 0.0, 0.0, 1.2, 18.25, -4.5],
                [-1.0, 0.0, 0.0, 1.0, 150.25, 0.5],
            ] {
                let (baseline, fill, _) = fixed_regional_transform_fixture(transform);
                let mut hovered = baseline.clone();
                if let PaintCmd::FillRect { color, .. } = &mut hovered.commands[fill] {
                    *color = crate::types::Color::rgba(180, 40, 120, 130);
                }
                assert!(fixed_region_damage(&baseline, &hovered, scale).is_some());
                let width = (512.0 * scale) as u32;
                let height = (160.0 * scale) as u32;
                let mut fonts = webcanvas::fonts::bootstrap_font_system();
                let mut swash = cosmic_text::SwashCache::new();
                let mut initial = tiny_skia::Pixmap::new(width, height).unwrap();
                display_list_replay::replay_with_scroll(&baseline, &mut initial, scale,
                    &mut fonts, &mut swash, 0.0, 0.0);
                let baseline_pixels = initial.clone();
                let mut previous = PaintSegments { segments: vec![fixed_regional_segment(
                    baseline.clone(), Some(FixedSurface::from_viewport(initial, scale)))] };
                for (step, target) in [&hovered, &baseline, &hovered].into_iter().enumerate() {
                    let mut next = PaintSegments { segments: vec![fixed_regional_segment(target.clone(), None)] };
                    FIXED_REGION_STATS.with(|stats| stats.set([0; 4]));
                    assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 1);
                    let segment = &mut next.segments[0];
                    assert!(!segment.direct_image_update);
                    if step == 0 {
                        let overrides = std::collections::HashMap::from([(91, transform)]);
                        assert!(!segment.refresh_fixed_surface_regions(width, height, scale, 7,
                            &overrides, &mut fonts, &mut swash));
                        assert!(segment.fixed_surface.as_ref().unwrap().pending.is_some());
                    }
                    assert!(segment.refresh_fixed_surface_regions(width, height, scale, 7,
                        &std::collections::HashMap::new(), &mut fonts, &mut swash));
                    let stats = FIXED_REGION_STATS.with(|stats| stats.get());
                    assert_eq!((stats[1], stats[2]), (1, 0));
                    assert!(stats[3] > 0 && stats[3] < u64::from(width) * u64::from(height) / 2);
                    let mut expected = tiny_skia::Pixmap::new(width, height).unwrap();
                    display_list_replay::replay_with_scroll(target, &mut expected, scale,
                        &mut fonts, &mut swash, 0.0, 0.0);
                    if step == 0 {
                        assert!(expected.data() != baseline_pixels.data(), "hover must change pixels");
                    }
                    let mut actual = tiny_skia::Pixmap::new(width, height).unwrap();
                    segment.fixed_surface.as_ref().unwrap().composite(&mut actual);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("unchanged transform DPR={scale}, matrix={transform:?}, step={step}"));
                    previous = next;
                }
            }
        }
    }

    #[test]
    fn fixed_regional_transform_changes_and_malformed_units_still_fall_back() {
        let (mut before, fill, start) = fixed_regional_transform_fixture(
            [1.0, 0.12, -0.08, 1.0, 5.25, -3.5]);
        // Isolate the transform guard from the existing blurred-shadow guard.
        before.commands.remove(start + 4);
        let mut hovered = before.clone();
        if let PaintCmd::FillRect { color, .. } = &mut hovered.commands[fill] {
            *color = crate::types::Color::BLACK;
        }
        assert!(fixed_region_damage(&before, &hovered, 1.0).is_some());
        for mutation in 0..6 {
            let mut changed = hovered.clone();
            match mutation {
                0 => if let PaintCmd::PushTransform { transform, .. } = &mut changed.commands[start] {
                    transform[4] += 1.0;
                },
                1 => if let PaintCmd::FillRect { color, .. } = &mut changed.commands[start + 3] {
                    *color = crate::types::Color::WHITE;
                },
                2 => if let PaintCmd::PushClip { radius, .. } = &mut changed.commands[start + 1] {
                    *radius = [0.0; 4];
                },
                3 => { changed.commands.drain(start..start + 7); },
                4 => { changed.commands.insert(start, PaintCmd::FillRect {
                    rect: Rect::new(1.0, 1.0, 2.0, 2.0), color: crate::types::Color::BLACK,
                    radius: [0.0; 4], radius_y: [0.0; 4] }); },
                _ => { changed.commands.swap(start + 5, start + 6); },
            }
            assert!(fixed_region_damage(&before, &changed, 1.0).is_none(), "mutation={mutation}");
            assert!(fixed_region_damage(&changed, &before, 1.0).is_none(), "reverse mutation={mutation}");
        }
    }

    #[test]
    fn fixed_regional_retention_matches_full_replacement_removal_opacity_overlap_and_scroll() {
        use super::super::display_list_replay;
        for scale in [1.0, 2.0] {
            for mutation in 0..3 {
                let (before, text, fill) = fixed_regional_fixture();
                let mut after = before.clone();
                match mutation {
                    0 => if let PaintCmd::Text { text, color, .. } = &mut after.commands[text] {
                        *text = "Replacement fixed WWWWWWWWWWW 9876543210".into();
                        *color = crate::types::Color::rgb(180, 20, 40);
                    },
                    1 => { after.commands.remove(text); },
                    _ => if let PaintCmd::FillRect { color, .. } = &mut after.commands[fill] {
                        *color = crate::types::Color::rgba(180, 40, 120, 130);
                    },
                }
                let width = (512.0 * scale) as u32;
                let height = (160.0 * scale) as u32;
                let mut fonts = webcanvas::fonts::bootstrap_font_system();
                let mut swash = cosmic_text::SwashCache::new();
                let mut old = tiny_skia::Pixmap::new(width, height).unwrap();
                display_list_replay::replay_with_scroll(&before, &mut old, scale, &mut fonts, &mut swash, 0.0, 0.0);
                let old_surface = FixedSurface::from_viewport(old.clone(), scale);
                let old_allocation = old_surface.image.data().as_ptr();
                let previous = PaintSegments { segments: vec![fixed_regional_segment(before, Some(old_surface))] };
                let mut next = PaintSegments { segments: vec![fixed_regional_segment(after.clone(), None)] };
                FIXED_REGION_STATS.with(|stats| stats.set([0; 4]));
                assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 1);
                let segment = &mut next.segments[0];
                assert!(!segment.fixed_surface.as_ref().unwrap().matches(width, height, scale));
                assert!(segment.refresh_fixed_surface_regions(width, height, scale, 7,
                    &std::collections::HashMap::new(), &mut fonts, &mut swash));
                let stats = FIXED_REGION_STATS.with(|stats| stats.get());
                assert_eq!(stats[1], 1);
                assert_eq!(stats[2], 0);
                assert!(stats[3] > 0 && stats[3] < u64::from(width) * u64::from(height) / 2);
                let surface = segment.fixed_surface.as_ref().unwrap();
                assert!(surface.matches(width, height, scale));
                assert_eq!(surface.image.data().as_ptr(), old_allocation);
                let mut expected = tiny_skia::Pixmap::new(width, height).unwrap();
                display_list_replay::replay_with_scroll(&after, &mut expected, scale, &mut fonts, &mut swash, 0.0, 0.0);
                assert!(old.data() != expected.data(), "fixture must change pixels");
                let mut actual = tiny_skia::Pixmap::new(width, height).unwrap();
                surface.composite(&mut actual);
                assert_clipped_text_pixels(&actual, &expected, &format!("fixed DPR={scale}, mutation={mutation}"));
                for scroll in [(0.0, 0.0), (12.5, 8.25)] {
                    let mut body = DisplayList::new();
                    body.push(PaintCmd::FillRect { rect: Rect::new(10.25, 12.5, 400.0, 100.0),
                        color: crate::types::Color::rgba(20, 180, 40, 110), radius: [0.0; 4], radius_y: [0.0; 4] });
                    let mut a = tiny_skia::Pixmap::new(width, height).unwrap();
                    a.fill(tiny_skia::Color::from_rgba8(20, 40, 60, 160));
                    display_list_replay::replay_with_scroll(&body, &mut a, scale, &mut fonts, &mut swash, scroll.0, scroll.1);
                    let mut b = a.clone();
                    surface.composite(&mut a);
                    b.draw_pixmap(0, 0, expected.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
                    assert_clipped_text_pixels(&a, &b,
                        &format!("fixed DPR={scale}, mutation={mutation}, scroll={scroll:?}, painter order"));
                }
                assert!(segment.refresh_fixed_surface_regions(width, height, scale, 7,
                    &std::collections::HashMap::new(), &mut fonts, &mut swash));
                assert_eq!(FIXED_REGION_STATS.with(|stats| stats.get()[0]), 1);
            }
        }
    }

    #[test]
    fn fixed_regional_retention_guards_fonts_viewport_scale_headers_and_spatial_shadows() {
        let (before, text, _) = fixed_regional_fixture();
        let mut after = before.clone();
        if let PaintCmd::Text { text, .. } = &mut after.commands[text] { *text = "changed".into(); }
        let previous = || PaintSegments { segments: vec![fixed_regional_segment(before.clone(),
            Some(FixedSurface::from_viewport(tiny_skia::Pixmap::new(512, 160).unwrap(), 1.0)))] };
        let mut next = PaintSegments { segments: vec![fixed_regional_segment(after.clone(), None)] };
        assert_eq!(next.retain_unchanged_rasters_with_fonts(previous(), Some(7), 8), 0);
        assert!(next.segments[0].fixed_surface.is_none());
        assert_eq!(next.retain_unchanged_rasters_with_fonts(previous(), Some(7), 7), 1);
        let mut fonts = webcanvas::fonts::bootstrap_font_system();
        let mut swash = cosmic_text::SwashCache::new();
        for (width, height, scale, generation) in [(513, 160, 1.0, 7), (512, 161, 1.0, 7),
            (512, 160, 1.01, 7), (512, 160, 1.0, 8)] {
            assert!(!next.segments[0].refresh_fixed_surface_regions(width, height, scale, generation,
                &std::collections::HashMap::new(), &mut fonts, &mut swash));
            assert!(!next.segments[0].fixed_surface.as_ref().unwrap().matches(512, 160, 1.0));
        }
        let mut changed_opacity = after.clone();
        changed_opacity.commands[1] = PaintCmd::PushOpacity { alpha: 0.4 };
        assert!(fixed_region_damage(&before, &changed_opacity, 1.0).is_none());
        for effect in [
            PaintCmd::TextShadow {
                font_synthesis: Default::default(),
                font_features: None, x: 10.0, y: 20.0, text: "shadow".into(), font_family: "sans-serif".into(),
                font_size: 18.0, font_weight: 400, font_style: 0, font_stretch: 100.0, line_height: 24.0,
                color: crate::types::Color::BLACK, blur: 5.0, letter_spacing: 0.0, word_spacing: 0.0, small_caps: false },
            PaintCmd::BackdropFilter { source_depth: 0, rect: Rect::new(0.0, 0.0, 100.0, 40.0), radii: [0.0; 4], radii_y: [0.0; 4],
                filters: vec![(0, 2.0, 0.0, 0.0, crate::types::Color::BLACK)] },
        ] {
            let mut old = before.clone(); let mut new = after.clone();
            old.commands.insert(text, effect.clone()); new.commands.insert(text, effect);
            if let PaintCmd::TextShadow { blur, .. } = &mut new.commands[text] {
                *blur = 6.0;
            }
            assert!(fixed_region_damage(&old, &new, 1.0).is_none());
        }
        let mut old = before.clone(); let mut new = after.clone();
        for list in [&mut old, &mut new] {
            list.commands.insert(text, PaintCmd::PushTransform { node_id: 1, transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] });
            list.commands.insert(text + 2, PaintCmd::PopTransform);
        }
        assert!(fixed_region_damage(&old, &new, 1.0).is_none());
    }

    #[test]
    fn fixed_regional_unchanged_blurred_shadows_match_full_hover_in_and_out_at_dpr() {
        use super::super::display_list_replay;
        use crate::types::Color;
        for scale in [1.0, 2.0] {
            for viewport_edge in [false, true] {
                let (mut baseline, _, fill) = fixed_regional_fixture();
                if viewport_edge {
                    if let PaintCmd::PushClip { rect, .. } = &mut baseline.commands[3] {
                        *rect = Rect::new(-8.25, -6.5, 96.5, 72.75);
                    }
                    if let PaintCmd::FillRect { rect, .. } = &mut baseline.commands[fill] {
                        *rect = Rect::new(-2.25, 2.5, 60.0, 25.0);
                    }
                }
                baseline.commands.insert(4, PaintCmd::BoxShadow {
                    rect: if viewport_edge { Rect::new(-3.25, -2.5, 50.0, 25.0) }
                        else { Rect::new(25.25, 18.5, 70.0, 28.0) },
                    color: Color::rgba(40, 10, 160, 180), offset_x: 3.5, offset_y: 2.25,
                    blur: 5.0, spread: 1.5, inset: false, radii: [4.0; 4], radii_y: [3.0; 4],
                });
                baseline.commands.insert(5, PaintCmd::TextShadow {
                    font_synthesis: Default::default(),
                    font_features: None,
                    x: -20.25, y: if viewport_edge { -1.5 } else { 22.5 },
                    text: "Unchanged shadow WWWii 0123456789".into(),
                    font_family: "sans-serif".into(), font_size: 22.0, font_weight: 400,
                    font_style: 0, font_stretch: 100.0, line_height: 28.0,
                    color: Color::rgba(20, 10, 160, 180), blur: 5.0,
                    letter_spacing: 0.5, word_spacing: 0.0, small_caps: false,
                });
                let mut hovered = baseline.clone();
                if let PaintCmd::FillRect { color, .. } = &mut hovered.commands[fill + 2] {
                    *color = Color::rgba(180, 40, 120, 130);
                }
                let width = (512.0 * scale) as u32;
                let height = (160.0 * scale) as u32;
                let mut fonts = webcanvas::fonts::bootstrap_font_system();
                let mut swash = cosmic_text::SwashCache::new();
                let mut initial = tiny_skia::Pixmap::new(width, height).unwrap();
                display_list_replay::replay_with_scroll(&baseline, &mut initial, scale,
                    &mut fonts, &mut swash, 0.0, 0.0);
                let mut previous = PaintSegments { segments: vec![fixed_regional_segment(
                    baseline.clone(), Some(FixedSurface::from_viewport(initial, scale)))] };
                for (step, target) in [&hovered, &baseline, &hovered].into_iter().enumerate() {
                    let mut next = PaintSegments { segments: vec![fixed_regional_segment(target.clone(), None)] };
                    FIXED_REGION_STATS.with(|stats| stats.set([0; 4]));
                    assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 1);
                    assert!(next.segments[0].refresh_fixed_surface_regions(width, height, scale, 7,
                        &std::collections::HashMap::new(), &mut fonts, &mut swash));
                    let stats = FIXED_REGION_STATS.with(|stats| stats.get());
                    assert_eq!((stats[1], stats[2]), (1, 0));
                    assert!(stats[3] > 0 && stats[3] < u64::from(width) * u64::from(height) / 2);
                    let mut expected = tiny_skia::Pixmap::new(width, height).unwrap();
                    display_list_replay::replay_with_scroll(target, &mut expected, scale,
                        &mut fonts, &mut swash, 0.0, 0.0);
                    let mut actual = tiny_skia::Pixmap::new(width, height).unwrap();
                    next.segments[0].fixed_surface.as_ref().unwrap().composite(&mut actual);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("unchanged shadows DPR={scale}, viewport_edge={viewport_edge}, step={step}"));
                    previous = next;
                }
            }
        }
    }

    #[test]
    fn fixed_regional_changed_blurred_shadow_slots_remain_ineligible() {
        use crate::types::Color;
        let (mut before, _, fill) = fixed_regional_fixture();
        before.commands.insert(4, PaintCmd::BoxShadow {
            rect: Rect::new(25.25, 18.5, 70.0, 28.0), color: Color::BLACK,
            offset_x: 3.5, offset_y: 2.25, blur: 5.0, spread: 1.5,
            inset: false, radii: [4.0; 4], radii_y: [3.0; 4],
        });
        let mut after = before.clone();
        if let PaintCmd::FillRect { color, .. } = &mut after.commands[fill + 1] {
            *color = Color::rgb(180, 20, 40);
        }
        assert!(fixed_region_damage(&before, &after, 1.0).is_some());
        for mutation in 0..5 {
            let mut changed = after.clone();
            match mutation {
                0 => if let PaintCmd::BoxShadow { color, .. } = &mut changed.commands[4] {
                    *color = Color::rgb(10, 20, 30);
                },
                1 => if let PaintCmd::BoxShadow { blur, .. } = &mut changed.commands[4] { *blur = 0.0; },
                2 => { changed.commands.remove(4); },
                3 => { changed.commands.swap(4, 5); },
                _ => { changed.commands.insert(4, changed.commands[4].clone()); },
            }
            assert!(fixed_region_damage(&before, &changed, 1.0).is_none(), "mutation={mutation}");
        }
    }

    #[test]
    #[ignore = "release-only alternating fixed regional retention benchmark"]
    fn benchmark_fixed_regional_retention() {
        use std::{hint::black_box, time::Instant};
        assert!(!cfg!(debug_assertions), "run with --release");
        let (before, text, _) = fixed_regional_fixture();
        let mut after = before.clone();
        if let PaintCmd::Text { text, .. } = &mut after.commands[text] { *text = "Replacement fixed WWWWWWWWWWW".into(); }
        let mut fonts = webcanvas::fonts::bootstrap_font_system(); let mut swash = cosmic_text::SwashCache::new();
        let mut base = tiny_skia::Pixmap::new(1024, 320).unwrap();
        super::super::display_list_replay::replay_with_scroll(&before, &mut base, 2.0, &mut fonts, &mut swash, 0.0, 0.0);
        let mut samples = [Vec::new(), Vec::new()]; let mut totals = [[0u64; 4]; 2];
        let mut parity_reference: Option<FixedSurface> = None;
        for round in 0..9 {
            for index in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let old_surface = FixedSurface::from_viewport(base.clone(), 2.0);
                FIXED_REGION_STATS.with(|stats| stats.set([0; 4]));
                let start = Instant::now();
                let surface = if index == 0 {
                    let mut image = tiny_skia::Pixmap::new(1024, 320).unwrap();
                    super::super::display_list_replay::replay_with_scroll(&after, &mut image, 2.0, &mut fonts, &mut swash, 0.0, 0.0);
                    FixedSurface::from_viewport(image, 2.0)
                } else {
                    let previous = PaintSegments { segments: vec![fixed_regional_segment(before.clone(), Some(old_surface))] };
                    let mut next = PaintSegments { segments: vec![fixed_regional_segment(after.clone(), None)] };
                    assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 1);
                    assert!(next.segments[0].refresh_fixed_surface_regions(1024, 320, 2.0, 7,
                        &std::collections::HashMap::new(), &mut fonts, &mut swash));
                    assert!(next.segments[0].refresh_fixed_surface_regions(1024, 320, 2.0, 7,
                        &std::collections::HashMap::new(), &mut fonts, &mut swash));
                    next.segments.remove(0).fixed_surface.unwrap()
                };
                if round == 0 && index == 0 {
                    parity_reference = Some(surface);
                } else {
                    if round == 0 {
                        let reference = parity_reference.as_ref().unwrap();
                        assert_eq!((surface.x, surface.y), (reference.x, reference.y));
                        assert_clipped_text_pixels(&surface.image, &reference.image, "fixed benchmark parity prerequisite");
                    }
                    black_box(surface);
                }
                if round > 0 {
                    samples[index].push(start.elapsed());
                    let stats = FIXED_REGION_STATS.with(|stats| stats.get());
                    for (total, count) in totals[index].iter_mut().zip(stats) { *total += count; }
                }
            }
        }
        for samples in &mut samples { samples.sort_unstable(); }
        eprintln!("DPR2 fixed layer full {:?}, regional {:?}, ratio {:.3}; [hits, regional, full, rebuilt_pixels] {:?} vs {:?}",
            samples[0][4], samples[1][4], samples[0][4].as_secs_f64() / samples[1][4].as_secs_f64(), totals[0], totals[1]);
    }

    #[test]
    fn fixed_regional_shadow_fallback_rebuilds_full_reference_at_dpr() {
        for scale in [1.0, 2.0] {
            let (mut before, text, _) = fixed_regional_fixture();
            before.commands.insert(text, PaintCmd::TextShadow {
                font_synthesis: Default::default(),
                font_features: None,
                x: -80.25, y: 22.5, text: "Full fallback shadow WWWWWWWW".into(), font_family: "sans-serif".into(),
                font_size: 22.0, font_weight: 400, font_style: 0, font_stretch: 100.0, line_height: 28.0,
                color: crate::types::Color::rgba(20, 10, 160, 180), blur: 5.0,
                letter_spacing: 0.5, word_spacing: 0.0, small_caps: false,
            });
            let mut after = before.clone();
            if let PaintCmd::TextShadow { text, blur, .. } = &mut after.commands[text] {
                *text = "Changed spatial shadow WWii 0123456789".into(); *blur = 9.0;
            }
            let width = (512.0 * scale) as u32; let height = (160.0 * scale) as u32;
            let mut fonts = webcanvas::fonts::bootstrap_font_system(); let mut swash = cosmic_text::SwashCache::new();
            let mut original = tiny_skia::Pixmap::new(width, height).unwrap();
            super::super::display_list_replay::replay_with_scroll(&before, &mut original, scale, &mut fonts, &mut swash, 0.0, 0.0);
            let previous = PaintSegments { segments: vec![fixed_regional_segment(before,
                Some(FixedSurface::from_viewport(original.clone(), scale)))] };
            let mut next = PaintSegments { segments: vec![fixed_regional_segment(after.clone(), None)] };
            assert_eq!(next.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 0);
            assert!(next.segments[0].fixed_surface.is_none());
            assert!(!next.segments[0].refresh_fixed_surface_regions(width, height, scale, 7,
                &std::collections::HashMap::new(), &mut fonts, &mut swash));
            let mut reference = tiny_skia::Pixmap::new(width, height).unwrap();
            super::super::display_list_replay::replay_with_scroll(&after, &mut reference, scale, &mut fonts, &mut swash, 0.0, 0.0);
            assert!(original.data() != reference.data(), "spatial shadow fixture must change pixels");
            let mut full = tiny_skia::Pixmap::new(width, height).unwrap();
            super::super::display_list_replay::replay_with_scroll(&next.segments[0].list, &mut full, scale, &mut fonts, &mut swash, 0.0, 0.0);
            FIXED_REGION_STATS.with(|stats| stats.set([0; 4]));
            let surface = FixedSurface::from_viewport(full, scale);
            let mut actual = tiny_skia::Pixmap::new(width, height).unwrap(); surface.composite(&mut actual);
            assert_clipped_text_pixels(&actual, &reference, &format!("fixed shadow fallback DPR={scale}"));
            assert_eq!(FIXED_REGION_STATS.with(|stats| stats.get()), [0, 0, 1, u64::from(width) * u64::from(height)]);
        }
    }

    fn assert_clipped_text_pixels(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap, label: &str) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(a, b)| a != b) {
            let at = index * 4;
            panic!("{label}: pixel ({},{}) {:?} != {:?}",
                index % actual.width() as usize, index / actual.width() as usize,
                &actual.data()[at..at + 4], &expected.data()[at..at + 4]);
        }
    }

    #[test]
    fn clipped_text_damage_retained_tiles_and_dirty_replay_match_full_dpr_scroll() {
        use super::super::display_list_replay;
        for scale in [1.0, 2.0] {
            for mutation in 0..4 {
                let (before, shadow, text) = clipped_text_damage_fixture();
                let mut after = before.clone();
                match mutation {
                    0 => {
                        if let PaintCmd::Text { text, color, letter_spacing, .. } = &mut after.commands[text] {
                            *text = "Replacement clipped glyph WWWWWW 9876543210".into();
                            *color = crate::types::Color::rgb(180, 20, 40);
                            *letter_spacing = 1.25;
                        }
                        if let PaintCmd::TextShadow { text, blur, .. } = &mut after.commands[shadow] {
                            *text = "Changed clipped shadow WWWWWWWWWWWWWWWWWWW".into();
                            *blur = 9.0;
                        }
                    }
                    1 => { after.commands.drain(shadow..=text); }
                    2 => {
                        let inserted = after.commands[text].clone();
                        after.commands.insert(text + 1, inserted);
                    }
                    _ => {
                        if let PaintCmd::Text { x, y, .. } = &mut after.commands[text] { *x -= 12.5; *y -= 8.25; }
                        if let PaintCmd::TextShadow { x, y, .. } = &mut after.commands[shadow] { *x -= 12.5; *y -= 8.25; }
                    }
                }
                let damage = simple_paint_damage(&before, &after, scale).expect("unchanged rectangular clip support");
                assert!(!damage.is_empty());
                assert!(damage.iter().all(|rect| rect.x >= 30.0 && rect.right() < 300.0
                    && rect.y >= 22.0 && rect.bottom() < 110.0));
                let mut fonts = webcanvas::fonts::bootstrap_font_system();
                let mut swash = cosmic_text::SwashCache::new();
                let mut tiles = TileManager::new();
                tiles.scale = scale;
                for tx in 0..2 {
                    tiles.ensure_tile(tx, 0);
                    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                        &before, &mut tiles.tiles.get_mut(&(tx, 0)).unwrap().pixmap,
                        scale, &mut fonts, &mut swash, tx as f32 * 512.0, 0.0, 0.0, 0.0, None);
                    tiles.mark_clean(tx, 0);
                }
                let distant_allocation = tiles.tiles[&(1, 0)].pixmap.data().as_ptr();
                let segment = |list, tiles| PaintSegment {
                    list, tiles, fixed: false, backdrop_dependent: false,
                    fixed_surface: None, direct_image_update: false,
                };
                let previous = PaintSegments { segments: vec![segment(before.clone(), tiles)] };
                let mut retained = PaintSegments { segments: vec![segment(after.clone(), TileManager::new())] };
                assert_eq!(retained.retain_unchanged_rasters_with_fonts(previous, Some(7), 7), 1);
                let tiles = &mut retained.segments[0].tiles;
                assert!(tiles.tiles[&(0, 0)].dirty);
                assert!(!tiles.tiles[&(1, 0)].dirty);
                assert_eq!(tiles.tiles[&(1, 0)].pixmap.data().as_ptr(), distant_allocation);
                let mut fresh_tiles = TileManager::new();
                fresh_tiles.scale = scale;
                for tx in 0..2 {
                    if tiles.tiles[&(tx, 0)].dirty {
                        let tile = tiles.tiles.get_mut(&(tx, 0)).unwrap();
                        tile.pixmap.fill(tiny_skia::Color::TRANSPARENT);
                        display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                            &after, &mut tile.pixmap, scale, &mut fonts, &mut swash,
                            tx as f32 * 512.0, 0.0, 0.0, 0.0, None);
                        tiles.mark_clean(tx, 0);
                    }
                    fresh_tiles.ensure_tile(tx, 0);
                    display_list_replay::replay_tile_with_scroll_and_transform_overrides(
                        &after, &mut fresh_tiles.tiles.get_mut(&(tx, 0)).unwrap().pixmap,
                        scale, &mut fonts, &mut swash, tx as f32 * 512.0, 0.0, 0.0, 0.0, None);
                    fresh_tiles.mark_clean(tx, 0);
                    assert_clipped_text_pixels(&tiles.tiles[&(tx, 0)].pixmap,
                        &fresh_tiles.tiles[&(tx, 0)].pixmap, &format!("DPR={scale} mutation={mutation} tile={tx}"));
                }
                for scroll in [(0.0, 0.0), (12.5, 8.25)] {
                    let mut actual = tiny_skia::Pixmap::new((768.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                    let mut expected = actual.clone();
                    tiles.composite_to(&mut actual, scroll.0, scroll.1, scale);
                    fresh_tiles.composite_to(&mut expected, scroll.0, scroll.1, scale);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("DPR={scale} mutation={mutation} scroll={scroll:?} retained composition"));
                    actual.fill(tiny_skia::Color::TRANSPARENT);
                    expected.fill(tiny_skia::Color::TRANSPARENT);
                    display_list_replay::replay_with_scroll(&before, &mut actual, scale,
                        &mut fonts, &mut swash, scroll.0, scroll.1);
                    display_list_replay::replay_with_scroll(&after, &mut expected, scale,
                        &mut fonts, &mut swash, scroll.0, scroll.1);
                    assert!(actual.data() != expected.data(),
                        "DPR={scale} mutation={mutation} scroll={scroll:?}: fixture must change pixels");
                    let clip = damage.iter().copied().reduce(|a, b| {
                        let x = a.x.min(b.x);
                        let y = a.y.min(b.y);
                        Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
                    }).unwrap();
                    let clip = Rect::new(clip.x - scroll.0, clip.y - scroll.1, clip.w, clip.h);
                    let left = (clip.x * scale).floor().max(0.0) as usize;
                    let top = (clip.y * scale).floor().max(0.0) as usize;
                    let right = (clip.right() * scale).ceil().min(actual.width() as f32) as usize;
                    let bottom = (clip.bottom() * scale).ceil().min(actual.height() as f32) as usize;
                    let stride = actual.width() as usize * 4;
                    for row in top..bottom {
                        actual.data_mut()[row * stride + left * 4..row * stride + right * 4].fill(0);
                    }
                    display_list_replay::replay_with_scroll_clip(&after, &mut actual, scale,
                        &mut fonts, &mut swash, scroll.0, scroll.1, clip);
                    assert_clipped_text_pixels(&actual, &expected,
                        &format!("DPR={scale} mutation={mutation} scroll={scroll:?} dirty replay"));
                }
            }
        }
    }

    #[test]
    fn scoped_hover_icon_moves_keep_distant_tiles_and_match_replay() {
        let fill = |rect, color| PaintCmd::FillRect {
            rect, color, radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let (fixture, _, text) = clipped_text_damage_fixture();
        let icon = |node, y| {
            let mut glyph = fixture.commands[text].clone();
            if let PaintCmd::Text { x, y: baseline, text, .. } = &mut glyph {
                *x = 290.0; *baseline = y; *text = "X".into();
            }
            vec![PaintCmd::BeginStackingContext { node_id: node, z_index: 1 },
                PaintCmd::PushOpacity { alpha: 0.6 }, glyph,
                PaintCmd::PopOpacity, PaintCmd::EndStackingContext]
        };
        let row = |node, y, hovered| {
            let mut commands = vec![
                PaintCmd::BeginStackingContext { node_id: node, z_index: 0 },
                PaintCmd::PushClip { rect: Rect::new(10.25, y, 330.5, 32.5),
                    radius: [4.0; 4], radius_y: [4.0; 4] },
                fill(Rect::new(10.25, y, 330.5, 32.5), crate::types::Color::rgb(190, 210, 230)),
            ];
            let mut label = fixture.commands[text].clone();
            if let PaintCmd::Text { x, y: baseline, text, .. } = &mut label {
                *x = 20.0; *baseline = y + 1.25; *text = "Stable row".into();
            }
            commands.push(label);
            if hovered { commands.extend(icon(node + 1, y + 1.25)); }
            commands.extend([PaintCmd::PopClip, PaintCmd::EndStackingContext]);
            commands
        };
        let list = |first_hover| {
            let mut list = DisplayList::new();
            list.push(fill(Rect::new(0.0, 0.0, 1024.0, 128.0), crate::types::Color::WHITE));
            list.commands.extend(row(10, 10.25, first_hover));
            list.commands.extend(row(20, 55.5, !first_hover));
            list.push(fill(Rect::new(600.0, 0.0, 100.0, 100.0), crate::types::Color::BLACK));
            list.push(PaintCmd::BeginFixedPosition);
            list.push(fill(Rect::new(0.0, 0.0, 1.0, 1.0), crate::types::Color::BLACK));
            list.push(PaintCmd::EndFixedPosition);
            list
        };
        let before = list(true);
        let after = list(false);
        for scale in [1.0, 2.0] {
            for (old, new) in [(&before, &after), (&after, &before)] {
                let damage = simple_paint_damage(old, new, scale).expect("row-local scoped damage");
                assert!(!damage.is_empty());
                assert!(damage.iter().all(|rect| rect.right() < 512.0 && rect.bottom() < 100.0));
                assert_scoped_damage_pixels(old, new, &damage, scale);
                let mut previous = PaintSegments::from_display_list(old, 1024.0, 128.0).unwrap();
                previous.segments[0].tiles.update_viewport(Rect::new(0.0, 0.0, 1024.0, 128.0), scale);
                for x in [0, 1] {
                    previous.segments[0].tiles.ensure_tile(x, 0);
                    previous.segments[0].tiles.mark_clean(x, 0);
                }
                let mut next = PaintSegments::from_display_list(new, 1024.0, 128.0).unwrap();
                assert_eq!(next.retain_unchanged_rasters(previous), 2);
                assert!(next.segments[0].tiles.tiles[&(0, 0)].dirty);
                assert!(!next.segments[0].tiles.tiles[&(1, 0)].dirty);
            }
        }
    }

    fn assert_scoped_damage_pixels(before: &DisplayList, after: &DisplayList, damage: &[Rect], scale: f32) {
        let mut fonts = webcanvas::fonts::bootstrap_font_system();
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut old = tiny_skia::Pixmap::new((1024.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
        let mut new = old.clone();
        for (list, pixels) in [(before, &mut old), (after, &mut new)] {
            super::super::display_list_replay::replay_with_scroll(
                list, pixels, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
        }
        assert_ne!(old.data(), new.data(), "fixture must visibly change");
        for y in 0..old.height() {
            for x in 0..old.width() {
                if !damage.iter().any(|rect| rect.contains(x as f32 / scale, y as f32 / scale)) {
                    assert_eq!(old.pixel(x, y), new.pixel(x, y), "outside damage DPR={scale} ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn clipped_text_damage_preserves_unchanged_effect_units_and_bounds_reparenting() {
        let (mut before, _, text) = clipped_text_damage_fixture();
        let mut after = before.clone();
        if let PaintCmd::Text { text, .. } = &mut after.commands[text] { *text = "changed".into(); }
        for list in [&mut before, &mut after] {
            list.commands.extend([
                PaintCmd::PushTransform { node_id: 99,
                    transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] },
                PaintCmd::FillRect { rect: Rect::new(700.0, 20.0, 30.0, 30.0),
                    color: crate::types::Color::BLACK, radius: [0.0; 4], radius_y: [0.0; 4] },
                PaintCmd::PopTransform,
            ]);
        }
        assert!(simple_paint_damage(&before, &after, 1.0).is_some());
        let text_command = before.commands[text].clone();
        let clip = |x| PaintCmd::PushClip {
            rect: Rect::new(x, 10.0, 100.0, 100.0), radius: [0.0; 4], radius_y: [0.0; 4],
        };
        let mut old = DisplayList::new();
        old.commands = vec![clip(0.0), text_command.clone(), PaintCmd::PopClip, clip(600.0), PaintCmd::PopClip];
        let mut new = DisplayList::new();
        new.commands = vec![clip(0.0), PaintCmd::PopClip, clip(600.0), text_command, PaintCmd::PopClip];
        let damage = simple_paint_damage(&old, &new, 1.0).expect("both text clips bound reparenting");
        assert_eq!(damage.len(), 2);
        assert!(damage.iter().any(|rect| rect.x <= 0.0 && rect.right() >= 100.0));
        assert!(damage.iter().any(|rect| rect.x <= 600.0 && rect.right() >= 700.0));
        assert_scoped_damage_pixels(&old, &new, &damage, 1.0);
    }

    #[test]
    fn clipped_text_damage_bounds_changed_headers_but_rejects_unbounded_effects_and_malformed_stacks() {
        let (before, _, text) = clipped_text_damage_fixture();
        let mut changed = before.clone();
        if let PaintCmd::Text { text, .. } = &mut changed.commands[text] { *text = "changed".into(); }
        assert!(simple_paint_damage(&before, &changed, 1.0).is_some());
        for header in [1, 2, 3] {
            let mut incompatible = changed.clone();
            match &mut incompatible.commands[header] {
                PaintCmd::PushOpacity { alpha } => *alpha = 0.4,
                PaintCmd::PushClip { rect, .. } => rect.x += 0.25,
                _ => unreachable!(),
            }
            for scale in [1.0, 2.0] {
                let damage = simple_paint_damage(&before, &incompatible, scale)
                    .expect("complete scoped output has a clip bound");
                assert!(damage.iter().all(|rect| rect.right() < 512.0));
                assert_scoped_damage_pixels(&before, &incompatible, &damage, scale);
            }
        }
        for (push, pop) in [
            (PaintCmd::PushTransform { node_id: 1, transform: [1.0, 0.0, 0.0, 1.0, 2.0, 0.0] }, PaintCmd::PopTransform),
            (PaintCmd::PushFilter { filters: vec![(0, 4.0, 0.0, 0.0, crate::types::Color::BLACK)] }, PaintCmd::PopFilter),
            (PaintCmd::PushBlendMode { mode: 1 }, PaintCmd::PopBlendMode),
        ] {
            let mut old = before.clone();
            let mut new = changed.clone();
            for list in [&mut old, &mut new] {
                list.commands.insert(text, push.clone());
                list.commands.insert(text + 2, pop.clone());
            }
            assert!(simple_paint_damage(&old, &new, 1.0).is_none());
        }
        let mut old = before.clone();
        let mut new = changed.clone();
        for list in [&mut old, &mut new] {
            list.push(PaintCmd::BackdropFilter { source_depth: 0, rect: Rect::new(0.0, 0.0, 64.0, 48.0),
                radii: [0.0; 4], radii_y: [0.0; 4],
                filters: vec![(0, 2.0, 0.0, 0.0, crate::types::Color::BLACK)] });
        }
        // The clipped text change lies inside the backdrop's sampling reach:
        // its filtered box is refiltered instead of invalidating the list.
        let damage = simple_paint_damage(&old, &new, 1.0)
            .expect("a backdrop filter beside clipped text takes sampling-reach damage");
        assert!(damage.iter().any(|rect| rect.x <= -2.0 && rect.y <= -2.0
            && rect.right() >= 66.0 && rect.bottom() >= 50.0), "{damage:?}");
        assert!(damage.iter().all(|rect| rect.right() < 512.0), "{damage:?}");
        assert_scoped_damage_pixels(&old, &new, &damage, 1.0);
        let mut unbounded_old = DisplayList::new();
        let mut unbounded_new = DisplayList::new();
        unbounded_old.push(before.commands[text].clone());
        unbounded_new.push(changed.commands[text].clone());
        assert!(simple_paint_damage(&unbounded_old, &unbounded_new, 1.0).is_none());
        let mut malformed = before.clone();
        malformed.commands.remove(2);
        assert!(simple_paint_damage(&malformed, &changed, 1.0).is_none());
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(simple_paint_damage(&before, &changed, scale).is_none());
        }
    }

    #[test]
    fn replacing_fill_with_clipped_gradient_retains_distant_tiles() {
        use crate::types::{Color, GradientDirection};

        let mut before = DisplayList::new();
        before.push(PaintCmd::FillRect {
            rect: Rect::new(600.0, 10.0, 30.0, 30.0),
            color: Color::BLACK,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        let mut after = DisplayList::new();
        after.push(PaintCmd::Gradient { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
            rect: Rect::new(0.0, 0.0, 1200.0, 100.0),
            container: Rect::new(0.0, 0.0, 1200.0, 100.0),
            clip: Rect::new(600.0, 10.0, 30.0, 30.0),
            repeat_x_mode: 0,
            repeat_y_mode: 0,
            gradient_type: 1,
            angle: 0.0,
            direction: GradientDirection::default(),
            radial_center_x: 0.5,
            radial_center_y: 0.5,
            radial_radius_x: 0.5,
            radial_radius_y: 0.5,
            stops: vec![(Color::WHITE, 0.0), (Color::BLACK, 1.0)],
            radii: [0.0; 4],
            radii_y: [0.0; 4],
            opacity: 1.0,
            blend_mode: 0,
        });
        let damage = simple_paint_damage(&before, &after, 1.0).expect("bounded replacement");
        assert_eq!(damage.len(), 2);
        assert!(
            damage
                .iter()
                .all(|rect| rect.x > 500.0 && rect.right() < 700.0)
        );
    }

    #[test]
    fn inserted_background_image_uses_paint_clip_not_positioning_area() {
        use crate::renderer::display_list::ImageRef;

        let before = DisplayList::new();
        let mut after = DisplayList::new();
        after.push(PaintCmd::BackgroundImage { space: crate::renderer::display_list::BackgroundPaintSpace::Scroll,
            container: Rect::new(0.0, 0.0, 1200.0, 100.0),
            clip: Rect::new(600.0, 10.0, 30.0, 30.0),
            data: ImageRef::Owned(vec![255, 255, 255, 255], 1, 1),
            size_mode: 0,
            draw_w: 1.0,
            draw_h: 1.0,
            pos_x: 0.0,
            pos_y: 0.0,
            repeat_x_mode: 1,
            repeat_y_mode: 1,
            radii: [0.0; 4],
            radii_y: [0.0; 4],
            blend_mode: 0,
        });
        let damage = simple_paint_damage(&before, &after, 1.0).expect("bounded insertion");
        assert_eq!(damage.len(), 1);
        assert!(damage[0].x > 500.0 && damage[0].right() < 700.0);
    }

    #[test]
    fn outline_damage_uses_outer_ink_bounds_without_reapplying_width_or_offset() {
        let damage = bounded_command_damage(
            &PaintCmd::Outline {
                rect: Rect::new(600.0, 10.0, 30.0, 30.0),
                width: 12.0,
                color: crate::types::Color::BLACK,
                style: 1,
                offset: 100.0,
                radii: [0.0; 4],
                radii_y: [0.0; 4],
            },
            1.0,
        )
        .unwrap();
        assert_eq!(damage, Rect::new(598.0, 8.0, 34.0, 34.0));
    }

    #[test]
    fn changed_shadow_damage_includes_old_and_new_extents_at_device_scale() {
        let old = box_shadow_damage_rect(
            Rect::new(100.0, 10.0, 20.0, 20.0),
            0.0,
            0.0,
            4.0,
            0.0,
            false,
            2.0,
        );
        let new = box_shadow_damage_rect(
            Rect::new(700.0, 10.0, 20.0, 20.0),
            0.0,
            0.0,
            4.0,
            0.0,
            false,
            2.0,
        );
        assert!(old.x <= 90.0 && old.right() >= 130.0);
        assert!(new.x <= 690.0 && new.right() >= 730.0);
    }

    #[test]
    fn zero_blur_backdrop_keeps_commands_without_destination_dependency() {
        use crate::types::Color;
        for filters in [vec![], vec![(0, 0.0, 0.0, 0.0, Color::BLACK)],
            vec![(0, -0.0, 0.0, 0.0, Color::BLACK); 2]] {
            let mut list = two_layer_paint_list(Color::WHITE, Color::rgb(0, 0, 255));
            list.commands.insert(list.commands.len() - 1, PaintCmd::BackdropFilter {
                source_depth: 0,
                rect: Rect::new(0.0, 0.0, 100.0, 100.0),
                radii: [0.0; 4], radii_y: [0.0; 4], filters,
            });
            let mut segments = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
            let segment = segments.segments.iter_mut().find(|segment| segment.fixed).unwrap();
            assert!(!segment.backdrop_dependent);
            assert!(segment.list.commands.iter().any(|command|
                matches!(command, PaintCmd::BackdropFilter { .. })));
            segment.fixed_surface = Some(FixedSurface::from_viewport(
                tiny_skia::Pixmap::new(200, 100).unwrap(), 1.0));
            let address = segment.fixed_surface.as_ref().unwrap().image.data().as_ptr();
            if let PaintCmd::FillRect { color, .. } = &mut list.commands[0] {
                *color = Color::rgb(255, 0, 0);
            }
            let mut next = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
            next.retain_unchanged_rasters_with_fonts(segments, Some(7), 7);
            let surface = next.segments.iter().find(|segment| segment.fixed)
                .unwrap().fixed_surface.as_ref().expect("unchanged zero-blur fixed surface");
            assert_eq!(surface.image.data().as_ptr(), address);
            let backdrop_index = list.commands.len() - 2;
            if let PaintCmd::BackdropFilter { filters, .. } = &mut list.commands[backdrop_index] {
                *filters = vec![(0, 1.0, 0.0, 0.0, Color::BLACK)];
            }
            let mut blurred = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
            blurred.retain_unchanged_rasters_with_fonts(next, Some(7), 7);
            let segment = blurred.segments.iter().find(|segment| segment.fixed).unwrap();
            assert!(segment.backdrop_dependent);
            assert!(segment.fixed_surface.is_none(), "nonzero blur cannot reuse independent pixels");
        }
        for (kind, value) in [(0, f32::NAN), (0, 0.01), (1, 0.0), (255, 0.0)] {
            assert!(!super::super::display_list::backdrop_filters_are_noop(
                &[(kind, value, 0.0, 0.0, Color::BLACK)]));
        }
    }

    #[test]
    fn changed_backdrop_invalidates_an_unchanged_dependent_segment() {
        use crate::types::Color;

        let mut list = two_layer_paint_list(Color::WHITE, Color::rgb(0, 0, 255));
        list.push(PaintCmd::BackdropFilter {
            source_depth: 0,
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            radii: [0.0; 4],
            radii_y: [0.0; 4],
            filters: vec![(0, 4.0, 0.0, 0.0, Color::WHITE)],
        });
        let mut previous = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
        let dependent = previous.segments.last_mut().unwrap();
        assert!(dependent.backdrop_dependent);
        dependent
            .tiles
            .update_viewport(Rect::new(0.0, 0.0, 100.0, 100.0), 1.0);
        dependent.tiles.ensure_tile(0, 0);
        dependent.tiles.mark_clean(0, 0);

        if let PaintCmd::FillRect { color, .. } = &mut list.commands[0] {
            *color = Color::rgb(255, 0, 0);
        }
        let mut rebuilt = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
        rebuilt.retain_unchanged_rasters(previous);
        assert!(rebuilt.segments.last().unwrap().tiles.tiles.is_empty());
    }

    fn backdrop_blur_box(rect: Rect) -> PaintCmd {
        PaintCmd::BackdropFilter { source_depth: 0, rect, radii: [0.0; 4], radii_y: [0.0; 4],
            filters: vec![(0, 4.0, 0.0, 0.0, crate::types::Color::BLACK)] }
    }

    fn plain_fill(rect: Rect, color: crate::types::Color) -> PaintCmd {
        PaintCmd::FillRect { rect, color, radius: [0.0; 4], radius_y: [0.0; 4] }
    }

    fn covers(damage: &[Rect], rect: Rect) -> bool {
        damage.iter().any(|d| d.x <= rect.x && d.right() >= rect.right()
            && d.y <= rect.y && d.bottom() >= rect.bottom())
    }

    #[test]
    fn changed_paint_under_backdrop_filter_dirties_its_box_by_sampling_reach() {
        use crate::types::Color;
        let backdrop = Rect::new(500.0, 0.0, 100.0, 60.0);
        for (x, propagates) in [(100.0, false), (470.0, true), (490.0, true)] {
            let mut before = DisplayList::new();
            before.commands = vec![
                plain_fill(Rect::new(0.0, 0.0, 1024.0, 60.0), Color::WHITE),
                plain_fill(Rect::new(x, 10.0, 20.0, 20.0), Color::BLACK),
                backdrop_blur_box(backdrop),
                plain_fill(Rect::new(900.0, 10.0, 20.0, 20.0), Color::rgb(0, 0, 255)),
            ];
            let mut after = before.clone();
            after.commands[1] = plain_fill(Rect::new(x, 10.0, 20.0, 20.0), Color::rgb(255, 0, 0));
            for scale in [1.0, 2.0] {
                let damage = simple_paint_damage(&before, &after, scale)
                    .expect("bounded paint beside a backdrop filter");
                assert_eq!(covers(&damage, backdrop), propagates, "x={x} DPR={scale} {damage:?}");
                assert!(damage.iter().all(|rect| rect.right() < 880.0), "distant paint stays retained");
                assert_scoped_damage_pixels(&before, &after, &damage, scale);
                if x == 490.0 {
                    // The blur spreads the change across the box, beyond the
                    // changed fill's own bounds: the extension is required.
                    let mut fonts = webcanvas::fonts::bootstrap_font_system();
                    let mut glyphs = cosmic_text::SwashCache::new();
                    let mut old = tiny_skia::Pixmap::new((1024.0 * scale) as u32, (60.0 * scale) as u32).unwrap();
                    let mut new = old.clone();
                    for (list, pixels) in [(&before, &mut old), (&after, &mut new)] {
                        super::super::display_list_replay::replay_with_scroll(
                            list, pixels, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
                    }
                    let (px, py) = ((516.0 * scale) as u32, (20.0 * scale) as u32);
                    assert_ne!(old.pixel(px, py), new.pixel(px, py), "DPR={scale}");
                }
            }
        }
    }

    #[test]
    fn hover_under_document_backdrop_filter_retains_distant_tiles() {
        use crate::types::Color;
        let backdrop = Rect::new(500.0, 0.0, 100.0, 60.0);
        for (x, dirty) in [(100.0, [true, false, false]), (490.0, [true, true, false])] {
            let mut list = DisplayList::new();
            list.commands = vec![
                plain_fill(Rect::new(0.0, 0.0, 1600.0, 100.0), Color::WHITE),
                plain_fill(Rect::new(x, 10.0, 20.0, 20.0), Color::BLACK),
                backdrop_blur_box(backdrop),
                plain_fill(Rect::new(1200.0, 10.0, 20.0, 20.0), Color::rgb(0, 0, 255)),
                PaintCmd::BeginFixedPosition,
                plain_fill(Rect::new(0.0, 0.0, 1.0, 1.0), Color::BLACK),
                PaintCmd::EndFixedPosition,
            ];
            let mut previous = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
            let document = previous.segments.iter_mut().find(|segment| !segment.fixed).unwrap();
            assert!(document.backdrop_dependent);
            document.tiles.update_viewport(Rect::new(0.0, 0.0, 1600.0, 100.0), 1.0);
            for tx in 0..3 {
                document.tiles.ensure_tile(tx, 0);
                document.tiles.mark_clean(tx, 0);
            }
            list.commands[1] = plain_fill(Rect::new(x, 10.0, 20.0, 20.0), Color::rgb(255, 0, 0));
            let mut rebuilt = PaintSegments::from_display_list(&list, 1600.0, 100.0).unwrap();
            assert_eq!(rebuilt.retain_unchanged_rasters(previous), 2);
            let document = rebuilt.segments.iter().find(|segment| !segment.fixed).unwrap();
            for (tx, expected) in dirty.into_iter().enumerate() {
                assert_eq!(document.tiles.tiles[&(tx as i32, 0)].dirty, expected, "x={x} tile {tx}");
            }
        }
    }

    #[test]
    fn backdrop_damage_rejects_unknown_reach_and_node_transforms_but_follows_sticky_offsets() {
        use crate::types::Color;
        let changed = |color| plain_fill(Rect::new(490.0, 10.0, 20.0, 20.0), color);
        let base = |backdrop: PaintCmd, wrap: Option<(PaintCmd, PaintCmd)>| {
            let mut list = DisplayList::new();
            list.commands = vec![plain_fill(Rect::new(0.0, 0.0, 1024.0, 60.0), Color::WHITE),
                changed(Color::BLACK)];
            match wrap {
                Some((push, pop)) => list.commands.extend([push, backdrop, pop]),
                None => list.push(backdrop),
            }
            list
        };
        let hover = |before: &DisplayList| {
            let mut after = before.clone();
            after.commands[1] = changed(Color::rgb(255, 0, 0));
            after
        };
        let mut reference = backdrop_blur_box(Rect::new(500.0, 0.0, 100.0, 60.0));
        if let PaintCmd::BackdropFilter { filters, .. } = &mut reference {
            *filters = vec![(20, 0.0, 0.0, 0.0, Color::BLACK)];
        }
        let before = base(reference, None);
        assert!(simple_paint_damage(&before, &hover(&before), 1.0).is_none(),
            "url() filter graphs have no known sampling reach");
        let node = (PaintCmd::PushTransform { node_id: 7, transform: [1.0, 0.0, 0.0, 1.0, 20.0, 0.0] },
            PaintCmd::PopTransform);
        let before = base(backdrop_blur_box(Rect::new(480.0, 0.0, 100.0, 60.0)), Some(node));
        assert!(simple_paint_damage(&before, &hover(&before), 1.0).is_none(),
            "node transforms may be re-sampled by replay");
        let sticky = (PaintCmd::PushTransform { node_id: 0, transform: [1.0, 0.0, 0.0, 1.0, 0.0, 30.0] },
            PaintCmd::PopTransform);
        let before = base(backdrop_blur_box(Rect::new(500.0, -30.0, 100.0, 60.0)), Some(sticky));
        let damage = simple_paint_damage(&before, &hover(&before), 1.0).expect("sticky patch offset");
        assert!(covers(&damage, Rect::new(500.0, 0.0, 100.0, 60.0)), "{damage:?}");
        assert!(!covers(&damage, Rect::new(500.0, -30.0, 100.0, 30.0)), "{damage:?}");
        let mut untouched = before.clone();
        untouched.commands[1] = plain_fill(Rect::new(100.0, 10.0, 20.0, 20.0), Color::BLACK);
        let mut after = untouched.clone();
        after.commands[1] = plain_fill(Rect::new(100.0, 10.0, 20.0, 20.0), Color::rgb(255, 0, 0));
        let damage = simple_paint_damage(&untouched, &after, 1.0).unwrap();
        assert!(damage.iter().all(|rect| rect.right() < 200.0), "{damage:?}");
    }

    #[test]
    fn chained_backdrop_filters_propagate_damage_in_painter_order() {
        use crate::types::Color;
        let first = Rect::new(300.0, 0.0, 100.0, 60.0);
        let second = Rect::new(404.0, 0.0, 100.0, 60.0);
        let far = Rect::new(700.0, 0.0, 100.0, 60.0);
        let mut before = DisplayList::new();
        before.commands = vec![
            plain_fill(Rect::new(0.0, 0.0, 1024.0, 60.0), Color::WHITE),
            plain_fill(Rect::new(350.0, 10.0, 20.0, 20.0), Color::BLACK),
            backdrop_blur_box(first), backdrop_blur_box(second), backdrop_blur_box(far),
        ];
        let mut after = before.clone();
        after.commands[1] = plain_fill(Rect::new(350.0, 10.0, 20.0, 20.0), Color::rgb(255, 0, 0));
        for scale in [1.0, 2.0] {
            let damage = simple_paint_damage(&before, &after, scale).expect("chained backdrops");
            assert!(covers(&damage, first) && covers(&damage, second), "DPR={scale} {damage:?}");
            assert!(!covers(&damage, far), "DPR={scale} {damage:?}");
            assert_scoped_damage_pixels(&before, &after, &damage, scale);
        }
    }

    #[test]
    fn fixed_scroll_damage_refilters_document_backdrops_over_moving_fixed_ink() {
        let (list, _, _) = fixed_regional_fixture();
        let plain = fixed_scroll_damage(&list, (0.0, 0.0), (0.0, 40.0), 1.0).unwrap();
        for (rect, included) in [(Rect::new(100.0, 150.0, 100.0, 50.0), true),
            (Rect::new(100.0, 300.0, 100.0, 50.0), false)] {
            let mut with_backdrop = list.clone();
            with_backdrop.push(backdrop_blur_box(rect));
            let damage = fixed_scroll_damage(&with_backdrop, (0.0, 0.0), (0.0, 40.0), 1.0)
                .expect("document backdrop with known reach");
            assert_eq!(covers(&damage, rect), included, "{rect:?} {damage:?}");
        }
        let mut noop = list.clone();
        noop.push(PaintCmd::BackdropFilter { source_depth: 0, rect: Rect::new(100.0, 150.0, 100.0, 50.0),
            radii: [0.0; 4], radii_y: [0.0; 4], filters: Vec::new() });
        assert_eq!(fixed_scroll_damage(&noop, (0.0, 0.0), (0.0, 40.0), 1.0).unwrap(), plain);
        // A fixed backdrop moves with the viewport: both footprints are damage.
        let mut fixed_backdrop = list.clone();
        let inner = fixed_backdrop.commands.len() - 2;
        fixed_backdrop.commands.insert(inner, backdrop_blur_box(Rect::new(0.0, 0.0, 50.0, 200.0)));
        let damage = fixed_scroll_damage(&fixed_backdrop, (0.0, 0.0), (0.0, 40.0), 1.0)
            .expect("fixed backdrop is bounded by its box");
        assert!(covers(&damage, Rect::new(0.0, 0.0, 50.0, 200.0)) && covers(&damage, Rect::new(0.0, 40.0, 50.0, 200.0)),
            "{damage:?}");
    }

    #[test]
    fn hover_text_and_bounded_paint_inside_unchanged_scopes_dirty_only_intersecting_tiles() {
        use super::super::display_list_replay;
        use crate::types::Color;
        let text = |color| PaintCmd::Text {
            font_synthesis: Default::default(), font_features: None, selection: None,
            x: 20.0, y: 30.0, text: "Inbox subject line".into(), font_family: "sans-serif".into(),
            font_size: 16.0, font_weight: 400, font_style: 0, font_stretch: 100.0, line_height: 20.0,
            color, decoration: Default::default(), letter_spacing: 0.0, word_spacing: 0.0, small_caps: false,
        };
        let mut before = DisplayList::new();
        before.commands = vec![
            plain_fill(Rect::new(0.0, 0.0, 1600.0, 100.0), Color::WHITE),
            PaintCmd::BeginStackingContext { node_id: 7, z_index: 0 },
            PaintCmd::PushOpacity { alpha: 0.9 },
            text(Color::BLACK),
            plain_fill(Rect::new(300.0, 10.0, 20.0, 20.0), Color::rgb(200, 200, 200)),
            PaintCmd::PopOpacity,
            PaintCmd::EndStackingContext,
            plain_fill(Rect::new(1200.0, 10.0, 20.0, 20.0), Color::rgb(0, 0, 255)),
            PaintCmd::BeginFixedPosition,
            plain_fill(Rect::new(0.0, 0.0, 1.0, 1.0), Color::BLACK),
            PaintCmd::EndFixedPosition,
        ];
        let mut after = before.clone();
        after.commands[3] = text(Color::rgb(180, 20, 70));
        after.commands[4] = plain_fill(Rect::new(300.0, 10.0, 20.0, 20.0), Color::rgb(30, 90, 150));
        after.commands.insert(5, PaintCmd::Border { rect: Rect::new(298.0, 8.0, 24.0, 24.0),
            widths: [1.0; 4], colors: [Color::BLACK; 4], styles: [1; 4], radii: [0.0; 4],
            radii_y: [0.0; 4], opacity: 1.0 });
        for scale in [1.0, 2.0] {
            assert!(simple_paint_damage(&before, &after, scale).is_none(), "text needs the glyph ink proof");
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = cosmic_text::SwashCache::new();
            let damage = simple_paint_damage_with_text_ink(&before, &after, scale, |command|
                display_list_replay::text_command_ink_bounds(command, &mut fonts, &mut glyphs, scale, (0.0, 0.0)))
                .expect("text and bounded commands inside unchanged scopes");
            assert!(damage.iter().all(|rect| rect.right() < 512.0), "{damage:?}");
            let mut old = tiny_skia::Pixmap::new((1600.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            let mut new = old.clone();
            for (list, pixels) in [(&before, &mut old), (&after, &mut new)] {
                display_list_replay::replay_with_scroll(list, pixels, scale, &mut fonts, &mut glyphs, 0.0, 0.0);
            }
            assert_ne!(old.data(), new.data());
            for y in 0..old.height() {
                for x in 0..old.width() {
                    if !damage.iter().any(|rect| rect.contains(x as f32 / scale, y as f32 / scale)) {
                        assert_eq!(old.pixel(x, y), new.pixel(x, y), "DPR={scale} ({x},{y})");
                    }
                }
            }
            let mut previous = PaintSegments::from_display_list(&before, 1600.0, 100.0).unwrap();
            let document = previous.segments.iter_mut().find(|segment| !segment.fixed).unwrap();
            document.tiles.update_viewport(Rect::new(0.0, 0.0, 1600.0, 100.0), scale);
            for tx in 0..3 {
                document.tiles.ensure_tile(tx, 0);
                document.tiles.mark_clean(tx, 0);
            }
            let mut rebuilt = PaintSegments::from_display_list(&after, 1600.0, 100.0).unwrap();
            assert_eq!(rebuilt.retain_rasters_with_text_ink(previous, 1, |command, scale, _| {
                display_list_replay::text_command_ink_bounds(command, &mut fonts, &mut glyphs, scale, (0.0, 0.0))
            }), 2);
            let document = rebuilt.segments.iter().find(|segment| !segment.fixed).unwrap();
            assert!(document.tiles.tiles[&(0, 0)].dirty, "DPR={scale}");
            assert!(!document.tiles.tiles[&(1, 0)].dirty, "DPR={scale}");
            assert!(!document.tiles.tiles[&(2, 0)].dirty, "DPR={scale}");
        }
    }

    #[test]
    fn empty_fixed_layers_do_not_create_paint_segments() {
        let mut list = DisplayList::new();
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 200.0, 100.0),
            color: crate::types::Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::EndFixedPosition);
        list.push(PaintCmd::BeginFixedPosition);
        list.push(PaintCmd::FillRect {
            rect: Rect::new(0.0, 0.0, 20.0, 20.0),
            color: crate::types::Color::WHITE,
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::EndFixedPosition);

        let segments = PaintSegments::from_display_list(&list, 200.0, 100.0).unwrap();
        assert_eq!(segments.segments.len(), 2);
        assert_eq!(
            segments
                .segments
                .iter()
                .filter(|segment| segment.fixed)
                .count(),
            1
        );
    }

    #[test]
    fn a_percentage_translate_resolves_against_the_elements_own_box() {
        // css-transforms-1 §3 — the reference box is this element's border box.
        let t = parse_transform_basic("translate(50%, 25%)", 200.0, 80.0);
        assert_eq!(t[4], 100.0);
        assert_eq!(t[5], 20.0);
        // Pixels keep working, and the two spellings can be mixed.
        let t = parse_transform_basic("translate(10px, 50%)", 200.0, 80.0);
        assert_eq!(t[4], 10.0);
        assert_eq!(t[5], 40.0);
    }

    #[test]
    fn compositor_basic() {
        let comp = Compositor::new();
        assert_eq!(comp.layer_count(), 1); // root layer
    }

    #[test]
    fn compositor_builds_layers() {
        let doc = load_html(
            concat!(
                "<div style='position:fixed;top:0;left:0;width:100px;height:50px'>Fixed</div>",
                "<div style='overflow:auto;height:200px'><div style='height:1000px'>Scroll</div></div>",
                "<div style='opacity:0.5'>Semi</div>",
            ),
            800.0,
        );
        let mut comp = Compositor::new();
        comp.build_layers(&doc.root, 800.0, 600.0);
        // Should have: root + fixed + scroll + opacity = 4 layers
        assert!(
            comp.layer_count() >= 4,
            "expected >=4 layers, got {}",
            comp.layer_count()
        );
    }

    #[test]
    fn compositor_scroll() {
        let mut comp = Compositor::new();
        let layer = comp.alloc_layer(
            1,
            Rect::new(0.0, 0.0, 100.0, 100.0),
            LayerReason::ScrollContainer,
        );
        if let Some(l) = comp.get_mut(layer) {
            l.scroll_height = 500.0;
        }
        assert!(comp.scroll_layer(layer, 0.0, 50.0));
        assert_eq!(comp.get(layer).unwrap().scroll_y, 50.0);
        // Clamp to max
        comp.scroll_layer(layer, 0.0, 500.0);
        assert_eq!(comp.get(layer).unwrap().scroll_y, 400.0); // 500 - 100
    }

    #[test]
    fn parse_transform_translate() {
        let t = parse_transform_basic("translate(10px, 20px)", 100.0, 100.0);
        assert_eq!(t[4], 10.0);
        assert_eq!(t[5], 20.0);
    }

    #[test]
    fn parse_transform_scale() {
        let t = parse_transform_basic("scale(2)", 100.0, 100.0);
        assert_eq!(t[0], 2.0);
        assert_eq!(t[3], 2.0);
    }
}
