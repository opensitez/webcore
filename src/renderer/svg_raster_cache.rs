//! Bounded retained rasters for static SVG display-list images.

use crate::svg::{SvgDocument, SvgNode};
use crate::types::{Color, ComputedStyle, WebCore};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque, hash_map::DefaultHasher};
use std::fmt::{self, Write};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex};

const MAX_BYTES: usize = 64 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    // [SVG documents hashed, SVG nodes hashed], including external documents.
    static SVG_RASTER_HASH_VISITS: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    // [hit promotions, compactions, compaction entries examined, queue growths].
    static SVG_RASTER_LRU_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    // Inline roots painted (cache misses) by `rasterize_inline_overflowing`.
    static SVG_INLINE_RASTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct RasterKey {
    kind: u8,
    fonts: u64,
    svg: u64,
    dom: u64,
    ids: u64,
    props: u64,
    width: u32,
    height: u32,
    intrinsic: [u32; 2],
    root_font_size: Option<[u32; 2]>,
    colors: [Option<[u8; 4]>; 3],
}

#[derive(Default)]
struct RasterCache {
    entries: HashMap<RasterKey, (Arc<Vec<u8>>, usize, u64, Option<MaskRasterGeometry>, SvgBlendRuns)>,
    order: VecDeque<(RasterKey, u64)>,
    bytes: usize,
    generation: u64,
}

pub(super) type SvgBlendRuns = Option<Arc<[crate::svg::paint::SvgBlendRun]>>;

#[derive(Clone, Copy)]
struct MaskRasterGeometry {
    css_rect: crate::types::Rect,
    pixel_width: u32,
    pixel_height: u32,
}

impl RasterCache {
    fn get(&mut self, key: &RasterKey) -> Option<Arc<Vec<u8>>> {
        self.get_with_rect(key).map(|(image, _)| image)
    }

    fn get_with_rect(&mut self, key: &RasterKey) -> Option<(Arc<Vec<u8>>, Option<MaskRasterGeometry>)> {
        self.get_with_runs(key).map(|(image, rect, _)| (image, rect))
    }

    fn get_with_runs(&mut self, key: &RasterKey)
        -> Option<(Arc<Vec<u8>>, Option<MaskRasterGeometry>, SvgBlendRuns)> {
        let (image, _, entry_generation, rect, runs) = self.entries.get_mut(key)?;
        // A consecutive hit is already most recent. Authenticate the live
        // tail generation so stale queue records cannot bypass a promotion.
        if self.order.back().is_some_and(|(recent, generation)|
            recent == key && *generation == *entry_generation) {
            return Some((Arc::clone(image), *rect, runs.clone()));
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        *entry_generation = self.generation;
        #[cfg(test)]
        let capacity = self.order.capacity();
        self.order.push_back((key.clone(), self.generation));
        #[cfg(test)]
        SVG_RASTER_LRU_WORK.with(|work| {
            let mut n = work.get(); n[0] += 1; n[3] += usize::from(self.order.capacity() != capacity); work.set(n);
        });
        let image = Arc::clone(image);
        let rect = *rect;
        let runs = runs.clone();
        self.compact();
        Some((image, rect, runs))
    }

    fn insert(&mut self, key: RasterKey, image: Arc<Vec<u8>>) {
        self.insert_with_rect(key, image, None);
    }

    fn insert_with_rect(&mut self, key: RasterKey, image: Arc<Vec<u8>>, rect: Option<MaskRasterGeometry>) {
        self.insert_with_runs(key, image, rect, None);
    }

    fn insert_with_runs(&mut self, key: RasterKey, image: Arc<Vec<u8>>, rect: Option<MaskRasterGeometry>,
        runs: SvgBlendRuns) {
        let bytes = runs.iter().flat_map(|runs| runs.iter())
            .fold(image.len(), |bytes, run| bytes.saturating_add(run.pixels.len()));
        if bytes > MAX_BYTES {
            return;
        }
        if let Some((_, old_bytes, _, _, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
        }
        while self.bytes.saturating_add(bytes) > MAX_BYTES {
            let Some((old_key, generation)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&old_key)
                .is_some_and(|entry| entry.2 == generation)
                && let Some((_, old_bytes, _, _, _)) = self.entries.remove(&old_key)
            {
                self.bytes = self.bytes.saturating_sub(old_bytes);
            }
        }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.bytes += bytes;
        self.order.push_back((key.clone(), self.generation));
        self.entries.insert(key, (image, bytes, self.generation, rect, runs));
        self.compact();
    }

    fn compact(&mut self) {
        if self.order.len() > self.entries.len().saturating_mul(4).saturating_add(32) {
            #[cfg(test)]
            SVG_RASTER_LRU_WORK.with(|work| {
                let mut n = work.get(); n[1] += 1; n[2] += self.order.len(); work.set(n);
            });
            self.order.retain(|(key, generation)| {
                self.entries
                    .get(key)
                    .is_some_and(|entry| entry.2 == *generation)
            });
        }
    }
}

static CACHE: LazyLock<Mutex<RasterCache>> = LazyLock::new(|| Mutex::new(RasterCache::default()));

fn color_bytes(color: Option<Color>) -> Option<[u8; 4]> {
    color.map(|c| [c.r, c.g, c.b, c.a])
}

fn hash_svg_node(node: &SvgNode, hash: &mut impl Hasher) -> bool {
    hash_svg_node_facts(node, hash, &mut false)
}

/// [`hash_svg_node`], also noting whether an attribute uses a viewport unit
/// (`transform_uses_viewport_units`), from the same walk the key already takes.
fn hash_svg_node_facts(node: &SvgNode, hash: &mut impl Hasher, viewport_units: &mut bool) -> bool {
    #[cfg(test)]
    SVG_RASTER_HASH_VISITS.with(|visits| { let mut n = visits.get(); n[1] += 1; visits.set(n); });
    std::mem::discriminant(&node.kind).hash(hash);
    node.text.hash(hash);
    node.text_runs.len().hash(hash);
    for run in &node.text_runs {
        run.range.start.hash(hash);
        run.range.end.hash(hash);
        run.before_child.hash(hash);
    }
    for attr in &node.attributes {
        attr.namespace.hash(hash);
        attr.name.hash(hash);
        attr.value.hash(hash);
        *viewport_units = *viewport_units || mentions_viewport_unit(&attr.value);
    }
    let mut static_content = node.animation.is_none();
    if node.text.contains("animation:") || node.text.contains("transition:") {
        static_content = false;
    }
    for attr in &node.attributes {
        if attr.value.contains("animation:") || attr.value.contains("transition:") {
            static_content = false;
        }
    }
    for child in &node.children {
        static_content &= hash_svg_node_facts(child, hash, viewport_units);
    }
    static_content
}

fn hash_length(length: &crate::types::CssLength, hash: &mut impl Hasher) {
    use crate::types::CssLength;
    std::mem::discriminant(length).hash(hash);
    match length {
        CssLength::Px(v)
        | CssLength::Em(v)
        | CssLength::Rem(v)
        | CssLength::Percent(v)
        | CssLength::Vw(v)
        | CssLength::Vh(v)
        | CssLength::Vmin(v)
        | CssLength::Vmax(v)
        | CssLength::Cqw(v)
        | CssLength::Cqh(v)
        | CssLength::Cqi(v)
        | CssLength::Cqb(v)
        | CssLength::Cqmin(v)
        | CssLength::Cqmax(v) => v.to_bits().hash(hash),
        CssLength::FontRelative(v, unit) => {
            v.to_bits().hash(hash);
            unit.as_css_str().hash(hash);
        }
        CssLength::LogicalViewport(v, unit) => {
            v.to_bits().hash(hash);
            unit.as_css_str().hash(hash);
        }
        CssLength::Calc(values) => {
            for value in values.iter() {
                value.to_bits().hash(hash);
            }
        }
        CssLength::Min(values) | CssLength::Max(values) => {
            values.len().hash(hash);
            for value in values.iter() {
                hash_length(value, hash);
            }
        }
        CssLength::Clamp(values) => {
            for value in values.iter() {
                hash_length(value, hash);
            }
        }
        CssLength::FitContentArg(value) => hash_length(value, hash),
        CssLength::CalcExpr(_) | CssLength::Anchor(_) | CssLength::CalcSize(_) => {
            write!(&mut HashWriter(hash), "{length:?}").expect("hashing SVG length cannot fail");
        }
        CssLength::Auto
        | CssLength::Zero
        | CssLength::Content
        | CssLength::MinContent
        | CssLength::MaxContent
        | CssLength::FitContent
        | CssLength::Stretch
        | CssLength::None => {}
    }
}

struct HashWriter<'a, H>(&'a mut H);

impl<H: Hasher> Write for HashWriter<'_, H> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.0.write(value.as_bytes());
        Ok(())
    }
}

const MAX_DIGEST_ENTRIES: usize = 128;

struct ArcDigestCache<T> {
    entries: HashMap<usize, (Arc<T>, u64)>,
    order: VecDeque<usize>,
    #[cfg(test)]
    hits: usize,
    #[cfg(test)]
    misses: usize,
}

impl<T> Default for ArcDigestCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
        }
    }
}

impl<T> ArcDigestCache<T> {
    fn digest(&mut self, value: &Arc<T>, compute: impl FnOnce(&T) -> u64) -> u64 {
        let identity = Arc::as_ptr(value) as usize;
        if let Some((retained, digest)) = self.entries.get(&identity)
            && Arc::ptr_eq(retained, value)
        {
            #[cfg(test)]
            { self.hits += 1; }
            return *digest;
        }
        #[cfg(test)]
        { self.misses += 1; }
        let digest = compute(value);
        while self.entries.len() >= MAX_DIGEST_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        // Strong ownership prevents address reuse and makes safe mutation COW.
        self.entries.insert(identity, (Arc::clone(value), digest));
        self.order.push_back(identity);
        digest
    }
}

#[derive(Default)]
struct SvgDigestCache {
    styles: ArcDigestCache<ComputedStyle>,
    props: ArcDigestCache<crate::types::var_map::VarMap>,
    /// 1 when the style's `transform`/`translate` uses a viewport unit.
    viewport_transforms: ArcDigestCache<ComputedStyle>,
}

impl SvgDigestCache {
    fn style_digest(&mut self, style: &Arc<ComputedStyle>) -> u64 {
        let props = &mut self.props;
        self.styles.digest(style, |style| {
            style_fingerprint(style, props.digest(&style.custom_props, props_fingerprint))
        })
    }
}

thread_local! {
    static DIGEST_CACHE: RefCell<SvgDigestCache> = RefCell::new(SvgDigestCache::default());
}

fn hash_typed_svg_paint(style: &ComputedStyle, hash: &mut impl Hasher) {
    use crate::css::fill_stroke::{self, Declaration, PaintColor, PaintSource};
    use crate::css::properties::PropertyId;
    for id in [PropertyId::FillColor, PropertyId::FillImage,
        PropertyId::StrokeColor, PropertyId::StrokeImage]
    {
        let selected = fill_stroke::source_selected(style, id);
        selected.hash(hash);
        if !selected { continue; }
        let Some(value) = fill_stroke::value(style, id) else { continue; };
        match value.as_ref() {
            Declaration::Colors(_, colors) => {
                colors.len().hash(hash);
                for color in colors.iter() {
                    std::mem::discriminant(color).hash(hash);
                    if let PaintColor::Color(color) = color { color_bytes(Some(*color)).hash(hash); }
                }
            }
            Declaration::Images(_, images) => {
                images.len().hash(hash);
                for image in images.iter() {
                    std::mem::discriminant(image).hash(hash);
                    match image {
                        PaintSource::Url(url) => url.hash(hash),
                        PaintSource::Image(image) => image.hash(hash),
                        PaintSource::Child(index) => index.hash(hash),
                        PaintSource::None | PaintSource::LastChild => {}
                    }
                }
            }
            _ => {}
        }
    }
    for id in [PropertyId::FillOpacity, PropertyId::StrokeOpacity] {
        let Some(value) = fill_stroke::value(style, id) else { continue; };
        if let Declaration::Opacity(_, opacity) = value.as_ref() {
            std::mem::discriminant(opacity).hash(hash);
            match opacity {
                fill_stroke::PaintOpacity::Number(value) => value.to_bits().hash(hash),
                fill_stroke::PaintOpacity::Calculation(node, percentage) => {
                    percentage.hash(hash);
                    write!(&mut HashWriter(&mut *hash), "{node:?}").expect("hashing SVG opacity cannot fail");
                }
            }
        }
    }
}

fn style_fingerprint(style: &ComputedStyle, props_hash: u64) -> u64 {
    let rare = style.rare();
    let mut hash = DefaultHasher::new();
    hash_typed_svg_paint(style, &mut hash);
    style.text.visibility.hash(&mut hash);
    // The outer `<svg>`'s zoom scales its user space (`svg::paint`).
    crate::css::zoom::effective(style).to_bits().hash(&mut hash);
    color_bytes(Some(style.text.color)).hash(&mut hash);
    color_bytes(style.svg_fill).hash(&mut hash);
    rare.image_rendering.as_css_str().hash(&mut hash);
    rare.image_orientation_none.hash(&mut hash);
    rare.svg_fill_paint.hash(&mut hash);
    color_bytes(style.svg_stroke).hash(&mut hash);
    rare.svg_stroke_paint.hash(&mut hash);
    color_bytes(Some(rare.svg_flood_color)).hash(&mut hash);
    rare.svg_flood_opacity.to_bits().hash(&mut hash);
    color_bytes(Some(rare.svg_stop_color)).hash(&mut hash);
    rare.svg_stop_opacity.to_bits().hash(&mut hash);
    rare.svg_filter_color_interpolation.as_css().hash(&mut hash);
    rare.svg_color_interpolation.as_css().hash(&mut hash);
    rare.svg_mask_type.as_css_str().hash(&mut hash);
    // Cascaded `filter` on projected content (its `currentcolor` resolved).
    rare.filter.hash(&mut hash);
    rare.specified_svg_paint_props.hash(&mut hash);
    rare.svg_stroke_width.is_some().hash(&mut hash);
    if let Some(width) = &rare.svg_stroke_width {
        hash_length(width, &mut hash);
    }
    rare.svg_stroke_dasharray.is_some().hash(&mut hash);
    if let Some(values) = &rare.svg_stroke_dasharray {
        values.len().hash(&mut hash);
        for value in values.iter() {
            hash_length(value, &mut hash);
        }
    }
    rare.svg_stroke_dashoffset.is_some().hash(&mut hash);
    if let Some(offset) = &rare.svg_stroke_dashoffset {
        hash_length(offset, &mut hash);
    }
    style.font.font_family.hash(&mut hash);
    style.font_synthesis().hash(&mut hash);
    crate::fonts::variant_feature_key(style).hash(&mut hash);
    rare.font_feature_settings.hash(&mut hash);
    hash_length(&style.font.font_size, &mut hash);
    std::mem::discriminant(&style.used_font_weight()).hash(&mut hash);
    style.used_font_weight().value().hash(&mut hash);
    std::mem::discriminant(&style.font.font_style).hash(&mut hash);
    hash_length(&style.font.letter_spacing, &mut hash);
    hash_length(&style.font.word_spacing, &mut hash);
    style.text.white_space.collapse.hash(&mut hash);
    let whitespace_mask = crate::css::property_defs::inherited_property_mask(
        crate::css::properties::PropertyId::WhiteSpaceCollapse);
    (style.local_inherited_properties & whitespace_mask).hash(&mut hash);
    // The typed stroke geometry and `fill-rule` the painter reads
    // (`apply_dom_computed_style`).
    for id in [crate::css::properties::PropertyId::StrokeLinejoin, crate::css::properties::PropertyId::StrokeLinecap,
        crate::css::properties::PropertyId::StrokeMiterlimit, crate::css::properties::PropertyId::FillRule]
    {
        let value = crate::css::fill_stroke::value(style, id);
        write!(&mut HashWriter(&mut hash), "{value:?}").expect("hashing SVG stroke geometry cannot fail");
    }
    // CSS mask layers on projected elements (`css_mask_layers_for_node`).
    write!(&mut HashWriter(&mut hash), "{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}", rare.mask_image_url,
        rare.mask_gradient, rare.additional_mask_images, rare.mask_origin, rare.mask_clip, rare.mask_size,
        rare.mask_position, rare.mask_repeat, rare.mask_mode, rare.mask_composite)
        .expect("hashing mask layers cannot fail");
    // The rest of `svg::paint::DOM_PAINT_PROPERTIES` (the completeness test
    // below enumerates them): the `css::svg_props` values, display, bidi,
    // text transform, tab size, color scheme, lighting color, `clip-path`
    // and the SVG geometry properties.
    write!(&mut HashWriter(&mut hash), "{:?}{:?}", (rare.svg_clip_evenodd, &rare.paint_order, rare.svg_text_anchor,
        rare.svg_dominant_baseline, &rare.svg_path, style.box_.display, style.box_.unicode_bidi,
        style.text.text_transform), (style.text.text_transform_extra, &style.text.tab_size, &style.text.color_scheme,
        color_bytes(Some(rare.svg_lighting_color)), &style.effects.clip_path, &style.box_.width, &style.box_.height,
        &rare.svg_geometry)).expect("hashing SVG paint properties cannot fail");
    // A `<use>`'s per-instance animation samples and styled shadow tree
    // (`svg::paint`, `svg::instance`).
    if let Some(instance) = rare.use_instance.as_deref() {
        write!(&mut HashWriter(&mut hash), "{instance:?}").expect("hashing instance samples cannot fail");
    }
    // `text-shadow` on SVG text (`svg::paint`, css-text-decor-3 §4).
    write!(&mut HashWriter(&mut hash), "{:?}", style.text_shadow).expect("hashing text shadows cannot fail");
    // The `::first-letter` paint and used font properties of projected SVG text.
    if let Some(letter) = style.first_letter_style.as_deref() {
        (color_bytes(letter.svg_fill), color_bytes(letter.svg_stroke), letter.rare().specified_svg_paint_props)
            .hash(&mut hash);
        write!(&mut HashWriter(&mut hash), "{:?}", letter.rare().svg_stroke_width)
            .expect("hashing first-letter paint cannot fail");
        if crate::svg::paint::svg_first_letter_declares_font_size(letter) {
            hash_length(&letter.font.font_size, &mut hash);
        }
        if crate::svg::paint::svg_first_letter_declares_font_family(letter) {
            letter.font.font_family.hash(&mut hash);
        }
    }
    // Vertical SVG text (`svg::paint::vertical_text_turn`).
    std::mem::discriminant(&style.text.writing_mode).hash(&mut hash);
    // css-ui-4 `outline` on SVG graphics elements (`svg::paint::paint_svg_outline`).
    write!(&mut HashWriter(&mut hash), "{:?}{:?}{:?}{:?}{}{}", style.border.outline_style, style.border.outline_width,
        style.border.outline_offset, color_bytes(Some(style.border.outline_color)), style.border.outline_auto,
        style.border.outline_offset_inset).expect("hashing outlines cannot fail");
    // compositing-1 blending and isolation of SVG elements.
    crate::renderer::display_list_builder::blend_mode_to_u8(style.effects.mix_blend_mode).hash(&mut hash);
    style.effects.isolation.hash(&mut hash);
    std::mem::discriminant(&style.text.text_align).hash(&mut hash);
    std::mem::discriminant(&style.text.direction).hash(&mut hash);
    style.effects.opacity.to_bits().hash(&mut hash);
    // CSS transforms on SVG children reach native rasterization.
    for transform in [&style.effects.css_translate, &style.effects.css_rotate,
        &style.effects.css_scale, &style.effects.css_transform] {
        transform.ops.len().hash(&mut hash);
        if !transform.ops.is_empty() { transform.computed_source().hash(&mut hash); }
    }
    style.effects.transform_box.hash(&mut hash);
    style.effects.transform_none.hash(&mut hash);
    rare.svg_non_scaling_stroke.hash(&mut hash);
    if let Some(origin) = &rare.transform_origin {
        write!(&mut HashWriter(&mut hash), "{origin:?}").expect("hashing a transform origin cannot fail");
    }
    std::mem::discriminant(&style.box_.overflow_x).hash(&mut hash);
    std::mem::discriminant(&style.box_.overflow_y).hash(&mut hash);
    props_hash.hash(&mut hash);
    hash.finish()
}

/// The DOM part of the key, and whether a CSS transform in the subtree uses
/// a viewport unit (`transform_uses_viewport_units`), from one walk.
fn dom_fingerprint_and_viewport_units(root: Option<&WebCore>) -> (u64, bool) {
    DIGEST_CACHE.with(|cache| {
        let cache = &mut *cache.borrow_mut();
        let mut viewport_units = false;
        let fingerprint = dom_fingerprint_facts(root, cache, &mut viewport_units);
        (fingerprint, viewport_units)
    })
}

fn dom_fingerprint(root: Option<&WebCore>) -> u64 {
    dom_fingerprint_and_viewport_units(root).0
}

#[cfg(test)]
fn dom_fingerprint_with_digests(root: Option<&WebCore>, cache: &mut SvgDigestCache) -> u64 {
    dom_fingerprint_facts(root, cache, &mut false)
}

fn dom_fingerprint_facts(root: Option<&WebCore>, cache: &mut SvgDigestCache,
    viewport_units: &mut bool) -> u64 {
    let mut hash = DefaultHasher::new();
    if let Some(root) = root {
        let mut stack = vec![root];
        let mut style_hashes = HashMap::new();
        // Inside a `<use>` instance the painter reads which inherited
        // properties an element declares (`svg::instance::instance_owns`); elsewhere only values
        // count, so equal values keep equal keys without a `<use>`.
        let mut ownership = DefaultHasher::new();
        let mut has_use = false;
        while let Some(node) = stack.pop() {
            has_use |= node.tag == "use";
            // A decoded CSS mask image arriving changes the paint.
            node.mask_images.is_some().hash(&mut hash);
            node.style.local_inherited_properties.hash(&mut ownership);
            node.tag.hash(&mut hash);
            node.text.hash(&mut hash);
            // Keep per-traversal reuse even when a large SVG exceeds the cache cap.
            let style_ptr = Arc::as_ptr(&node.style) as usize;
            let style_hash = *style_hashes.entry(style_ptr).or_insert_with(|| {
                *viewport_units = *viewport_units
                    || cache.viewport_transforms.digest(&node.style, |style| u64::from(transform_uses_viewport_units(style))) != 0;
                cache.style_digest(&node.style)
            });
            style_hash.hash(&mut hash);
            hash.write_u8(0xff);
            stack.extend(node.children.iter());
        }
        if has_use { ownership.finish().hash(&mut hash); }
    }
    hash.finish()
}

#[cfg(test)]
fn legacy_dom_fingerprint(root: Option<&WebCore>) -> u64 {
    struct HashWriter<'a, H>(&'a mut H);

    impl<H: Hasher> Write for HashWriter<'_, H> {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.0.write(value.as_bytes());
            Ok(())
        }
    }

    let mut hash = DefaultHasher::new();
    if let Some(root) = root {
        let mut stack = vec![root];
        let mut custom_props_hashes = HashMap::new();
        while let Some(node) = stack.pop() {
            node.tag.hash(&mut hash);
            node.text.hash(&mut hash);
            let style = node.style.as_ref();
            let rare = style.rare();
            rare.image_rendering.as_css_str().hash(&mut hash);
            rare.image_orientation_none.hash(&mut hash);
            rare.svg_mask_type.as_css_str().hash(&mut hash);
            write!(
                &mut HashWriter(&mut hash),
                "{:?}",
                (
                    style.text.visibility,
                    style.text.color,
                    style.svg_fill,
                    &rare.svg_fill_paint,
                    style.svg_stroke,
                    &rare.svg_stroke_paint,
                    rare.specified_svg_paint_props,
                    &rare.svg_stroke_width,
                    &style.font.font_family,
                    &style.font.font_size,
                )
            )
            .expect("hashing SVG paint style cannot fail");
            write!(
                &mut HashWriter(&mut hash),
                "{:?}",
                (
                    &style.used_font_weight(),
                    &style.font.font_style,
                    &style.font.letter_spacing,
                    &style.font.word_spacing,
                    &style.text.text_align,
                    &style.text.direction,
                    style.effects.opacity,
                    &style.box_.overflow_x,
                    &style.box_.overflow_y,
                )
            )
            .expect("hashing SVG paint style cannot fail");
            let props_ptr = Arc::as_ptr(&style.custom_props) as usize;
            let props_hash = *custom_props_hashes
                .entry(props_ptr)
                .or_insert_with(|| props_fingerprint(&style.custom_props));
            props_hash.hash(&mut hash);
            hash.write_u8(0xff);
            stack.extend(node.children.iter());
        }
    }
    hash.finish()
}

pub(super) fn document_ids_fingerprint(ids: &HashMap<String, &SvgNode>) -> u64 {
    let mut hash = DefaultHasher::new();
    let mut sorted: Vec<_> = ids.iter().collect();
    sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
    for (id, node) in sorted {
        id.hash(&mut hash);
        hash_svg_node(node, &mut hash);
    }
    hash.finish()
}

fn props_fingerprint(props: &crate::types::var_map::VarMap) -> u64 {
    let mut hash = DefaultHasher::new();
    let mut sorted: Vec<_> = props.iter().collect();
    sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
    for (name, value) in sorted {
        name.hash(&mut hash);
        value.hash(&mut hash);
    }
    hash.finish()
}

fn hash_svg_document(doc: &SvgDocument, hash: &mut impl Hasher) -> bool {
    hash_svg_document_facts(doc, hash, &mut false)
}

fn hash_svg_document_facts(doc: &SvgDocument, hash: &mut impl Hasher, viewport_units: &mut bool) -> bool {
    #[cfg(test)]
    SVG_RASTER_HASH_VISITS.with(|visits| { let mut n = visits.get(); n[0] += 1; visits.set(n); });
    doc.image_document.hash(hash);
    doc.image_fonts.is_some().hash(hash);
    doc.quirks.hash(hash);
    // The fragment selects `:target` rules and `<view>` boxes, so sprites of
    // one document must not share a raster.
    doc.target_id.hash(hash);
    doc.current_view.map(|(x, y, s)| [x.to_bits(), y.to_bits(), s.to_bits()]).hash(hash);
    // Wrapped `<text>` lines come from layout (fonts included), not the tree.
    if !doc.text_lines.is_empty() {
        let mut lines: Vec<_> = doc.text_lines.iter().collect();
        lines.sort_unstable_by_key(|(id, _)| **id);
        lines.hash(hash);
    }
    let mut static_tree = hash_svg_node_facts(&doc.root, hash, viewport_units);
    let mut images: Vec<_> = doc.external_images.iter().collect();
    images.sort_unstable_by(|a, b| a.0.cmp(b.0));
    for (source, resource) in images {
        source.hash(hash);
        resource.revision.hash(hash);
    }
    let mut documents: Vec<_> = doc.external_documents.iter().collect();
    documents.sort_unstable_by(|a, b| a.0.cmp(b.0));
    for (source, external) in documents {
        source.hash(hash);
        static_tree &= hash_svg_document(external, hash);
    }
    if let Some(documents) = doc.cors_gradient_documents.as_ref() {
        let mut gradients: Vec<_> = documents.iter().collect();
        gradients.sort_unstable_by(|a, b| a.0.cmp(b.0));
        for (source, gradient) in gradients {
            source.hash(hash);
            static_tree &= hash_svg_document(gradient, hash);
        }
    }
    static_tree
}

fn props_fingerprint_with_provenance(
    props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
) -> u64 {
    if let Some(root) = dom_root
        && std::ptr::eq(props, root.style.custom_props.as_ref())
    {
        return DIGEST_CACHE.with(|cache| {
            cache.borrow_mut().props.digest(&root.style.custom_props, props_fingerprint)
        });
    }
    props_fingerprint(props)
}

pub(super) fn font_fingerprint(fonts: Option<&cosmic_text::FontSystem>) -> u64 {
    // Face metadata and immutable source identity, not only face count:
    // @font-face aliases and equal-sized databases must not retain fallback
    // rasters. The shared signature covers both and is memoized per database.
    // Text hidden by a font-display block period must re-raster when the
    // period ends even if no face has loaded.
    fonts.map_or(0, |fonts| webcanvas::fonts::font_resource_signature(fonts)
        ^ crate::fonts::font_display::blocking_signature(fonts as *const _ as usize))
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize(
    node_id: u32,
    paint_context: Option<(f32, f32, f32, f32)>,
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    ids_fingerprint: u64,
    animated: bool,
) -> Option<Arc<Vec<u8>>> {
    rasterize_with_fonts(
        node_id,
        paint_context,
        doc,
        width,
        height,
        intrinsic,
        current_color,
        fill,
        stroke,
        props,
        dom_root,
        document_ids,
        ids_fingerprint,
        animated,
        None,
        None,
    )
}

/// Inputs that produced an animated inline SVG raster, other than the SVG
/// document and its live animation sample, which are read from the node.
#[derive(Clone, Copy, Debug)]
pub(super) struct AnimatedRasterInputs {
    pub node_id: u32,
    pub paint_context: Option<(f32, f32, f32, f32)>,
    pub width: u32,
    pub height: u32,
    pub intrinsic: (f32, f32),
    pub current_color: Color,
    pub fill: Option<Color>,
    pub stroke: Option<Color>,
    pub root_font_size: Option<SvgRootFont>,
    pub page_viewport: Option<(f32, f32)>,
}

/// The root element's font size (`rem`) and metrics (`rex`, `rch`, ...)
/// an inline SVG's length attributes resolve against.
pub(super) type SvgRootFont = (
    crate::svg::paint::SvgRootFontSize, Option<crate::svg::paint::SvgRootFontMetrics>,
);

const MAX_ANIMATED_PROVENANCE: usize = 256;

thread_local! {
    /// Provenance of animated rasters recorded on this thread, keyed by payload
    /// identity. A payload that left every display list is pruned.
    static ANIMATED_PROVENANCE: RefCell<Vec<(std::sync::Weak<Vec<u8>>, AnimatedRasterInputs)>> =
        const { RefCell::new(Vec::new()) };
}

pub(super) fn record_animated_raster(pixels: &Arc<Vec<u8>>, inputs: AnimatedRasterInputs) {
    ANIMATED_PROVENANCE.with(|entries| {
        let mut entries = entries.borrow_mut();
        entries.retain(|(payload, _)| payload.strong_count() > 0);
        if entries.len() >= MAX_ANIMATED_PROVENANCE { entries.remove(0); }
        entries.push((Arc::downgrade(pixels), inputs));
    });
}

pub(super) fn animated_raster_inputs(pixels: &Arc<Vec<u8>>) -> Option<AnimatedRasterInputs> {
    let key = Arc::downgrade(pixels);
    ANIMATED_PROVENANCE.with(|entries| entries.borrow().iter()
        .find(|(payload, _)| payload.ptr_eq(&key)).map(|(_, inputs)| *inputs))
}

/// The `foreignObject` backdrop filters a raster holds, keyed by payload
/// identity so a cache hit on any thread finds them; a payload that left the
/// cache and every display list is pruned.
static FOREIGN_OBJECT_BACKDROPS: Mutex<Vec<(std::sync::Weak<Vec<u8>>,
    Arc<[crate::svg::paint::ForeignObjectBackdrop]>)>> = Mutex::new(Vec::new());

fn record_foreign_object_backdrops(pixels: &Arc<Vec<u8>>, backdrops: Vec<crate::svg::paint::ForeignObjectBackdrop>) {
    if let Ok(mut entries) = FOREIGN_OBJECT_BACKDROPS.lock() {
        entries.retain(|(payload, _)| payload.strong_count() > 0);
        if entries.len() >= MAX_ANIMATED_PROVENANCE { entries.remove(0); }
        entries.push((Arc::downgrade(pixels), backdrops.into()));
    }
}

/// The `foreignObject` backdrop filters recorded for `pixels`, in paint order.
pub(super) fn foreign_object_backdrops(pixels: &Arc<Vec<u8>>)
    -> Option<Arc<[crate::svg::paint::ForeignObjectBackdrop]>> {
    let key = Arc::downgrade(pixels);
    FOREIGN_OBJECT_BACKDROPS.lock().ok()?.iter()
        .find(|(payload, _)| payload.ptr_eq(&key)).map(|(_, backdrops)| Arc::clone(backdrops))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_with_fonts(
    node_id: u32,
    paint_context: Option<(f32, f32, f32, f32)>,
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    ids_fingerprint: u64,
    animated: bool,
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
    root_font_size: Option<f32>,
) -> Option<Arc<Vec<u8>>> {
    rasterize_with_fonts_vp(node_id, paint_context, doc, width, height, intrinsic, current_color,
        fill, stroke, props, dom_root, document_ids, ids_fingerprint, animated, fonts,
        root_font_size.map(|size| (crate::svg::paint::SvgRootFontSize::new(size, 1.0), None)), None)
}

/// css-values-4 §6.1.2: viewport units resolve against the initial
/// containing block, inside inline SVG too. The page viewport reaches the
/// painter and the key only when the subtree uses one (a `transform` or a
/// length attribute), so a resize does not re-rasterize other SVGs.
fn transform_uses_viewport_units(style: &ComputedStyle) -> bool {
    let effects = &style.effects;
    [&effects.css_transform, &effects.css_translate].into_iter().any(|transform| {
        !transform.ops.is_empty() && {
            // Those lengths stay unresolved in the computed style.
            let source = transform.computed_source().to_ascii_lowercase();
            ["vw", "vh", "vi", "vb", "vmin", "vmax"].iter().any(|unit| source.contains(unit))
        }
    })
}

/// Both facts by a walk of their own, for a raster that takes no key.
fn inline_svg_uses_viewport_units(doc: &SvgDocument, root: &WebCore) -> bool {
    let mut viewport_units = false;
    hash_svg_document_facts(doc, &mut DefaultHasher::new(), &mut viewport_units);
    let mut stack = vec![root];
    while !viewport_units && let Some(node) = stack.pop() {
        viewport_units = transform_uses_viewport_units(&node.style);
        stack.extend(node.children.iter());
    }
    viewport_units
}

/// A number followed by a viewport-percentage unit (`1vw`, `.5vmin`).
fn mentions_viewport_unit(value: &str) -> bool {
    let bytes = value.as_bytes();
    ["vw", "vh", "vi", "vb", "vmin", "vmax"].iter().any(|unit| {
        value.match_indices(unit).any(|(at, _)| {
            let end = at + unit.len();
            at > 0 && (bytes[at - 1].is_ascii_digit() || bytes[at - 1] == b'.')
                && bytes.get(end).is_none_or(|next| !next.is_ascii_alphanumeric())
        })
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_with_fonts_vp(
    node_id: u32,
    paint_context: Option<(f32, f32, f32, f32)>,
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    ids_fingerprint: u64,
    animated: bool,
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
    root_font_size: Option<SvgRootFont>,
    page_viewport: Option<(f32, f32)>,
) -> Option<Arc<Vec<u8>>> {
    rasterize_inline_overflowing(node_id, paint_context, doc, width, height, intrinsic, current_color,
        fill, stroke, props, dom_root, document_ids, ids_fingerprint, animated, fonts, root_font_size,
        page_viewport, None, 1.0, false, None).map(|(image, _, _)| image)
}

/// [`rasterize_with_fonts_vp`] for an inline `<svg>` root whose content may
/// paint outside its viewport (`max_pads`: top, right, bottom, left device
/// px; `crate::svg::paint::rasterize_inline_svg_overflowing`). Returns the
/// raster and the pads it grew by on each side.
#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_inline_overflowing(
    node_id: u32,
    paint_context: Option<(f32, f32, f32, f32)>,
    doc: &SvgDocument,
    width: u32,
    height: u32,
    intrinsic: (f32, f32),
    current_color: Color,
    fill: Option<Color>,
    stroke: Option<Color>,
    props: &crate::types::var_map::VarMap,
    dom_root: Option<&WebCore>,
    document_ids: Option<&HashMap<String, &SvgNode>>,
    ids_fingerprint: u64,
    animated: bool,
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
    root_font: Option<SvgRootFont>,
    page_viewport: Option<(f32, f32)>,
    max_pads: Option<[f32; 4]>,
    // Device pixels per CSS pixel (`width`/`height` are device pixels); a
    // root with `max_pads` rasters at 1.
    device_scale: f32,
    collect_blends: bool,
    visited_color: Option<Color>,
) -> Option<(Arc<Vec<u8>>, [u32; 4], SvgBlendRuns)> {
    let device_scale = if max_pads.is_none() && device_scale.is_finite() && device_scale > 0.0 {
        device_scale
    } else { 1.0 };
    let (root_font_size, root_metrics) = (root_font.map(|(size, _)| size), root_font.and_then(|(_, metrics)| metrics));
    let max_pads = max_pads.filter(|pads| pads.iter().any(|pad| *pad >= 1.0));
    let _profile_key = crate::profile::span(crate::profile::Phase::SvgRasterKey);
    let visited_fill = dom_root.zip(visited_color)
        .and_then(|(root, color)| crate::svg::paint::SvgVisitedFill::new(root, color));
    let mut hash = DefaultHasher::new();
    let mut viewport_units = false;
    let static_content = !animated && {
        let _profile_tree = crate::profile::span(crate::profile::Phase::SvgRasterTreeKey);
        hash_svg_document_facts(doc, &mut hash, &mut viewport_units)
    };
    // `page_viewport` is the page's (inline roots only); it counts only when
    // the subtree uses a viewport unit.
    let dom_key = static_content.then(|| {
        let _profile_dom = crate::profile::span(crate::profile::Phase::SvgRasterDomKey);
        dom_fingerprint_and_viewport_units(dom_root)
    });
    let page_viewport = page_viewport.filter(|_| dom_root.is_some()).filter(|_| match dom_key {
        Some((_, transforms)) => viewport_units || transforms,
        None => dom_root.is_some_and(|root| inline_svg_uses_viewport_units(doc, root)),
    });
    if !static_content {
        crate::profile::record(
            crate::profile::Phase::SvgRasterBypass,
            std::time::Duration::ZERO,
        );
    }
    let key = static_content.then(|| RasterKey {
        kind: match (collect_blends, max_pads.is_some()) {
            (true, true) => 7,
            (true, false) => 6,
            (false, true) => 4,
            (false, false) => 0,
        },
        fonts: fonts.as_ref().map_or(0, |(identity, _)| *identity),
        svg: hash.finish(),
        dom: {
            let mut fingerprint = dom_key.map_or(0, |(fingerprint, _)| fingerprint);
            if let Some(metrics) = root_metrics {
                let mut root = DefaultHasher::new();
                (fingerprint, format!("{metrics:?}")).hash(&mut root);
                fingerprint = root.finish();
            }
            if let Some((w, h)) = page_viewport {
                let mut viewport = DefaultHasher::new();
                (fingerprint, w.to_bits(), h.to_bits()).hash(&mut viewport);
                fingerprint = viewport.finish();
            }
            // The installed foreignObject lists' digests (style identities,
            // text, images, rects of their subtrees: `foreign_object_lists`).
            if let Some(lists) = super::foreign_object_lists::installed_digest() {
                let mut foreign = DefaultHasher::new();
                (fingerprint, lists).hash(&mut foreign);
                fingerprint = foreign.finish();
            }
            if let Some(fill) = &visited_fill {
                let mut visited = DefaultHasher::new();
                fingerprint.hash(&mut visited);
                fill.hash_colors(&mut visited);
                fingerprint = visited.finish();
            }
            let selected_text = crate::svg::paint::selected_svg_text_fingerprint();
            if selected_text != 0 {
                let mut selection = DefaultHasher::new();
                (fingerprint, selected_text).hash(&mut selection);
                fingerprint = selection.finish();
            }
            if let Some(pads) = max_pads {
                let mut overflow = DefaultHasher::new();
                (fingerprint, pads.map(f32::to_bits)).hash(&mut overflow);
                fingerprint = overflow.finish();
            }
            if device_scale != 1.0 {
                let mut scaled = DefaultHasher::new();
                (fingerprint, device_scale.to_bits()).hash(&mut scaled);
                fingerprint = scaled.finish();
            }
            fingerprint
        },
        ids: if document_ids.is_some() {
            ids_fingerprint
        } else {
            0
        },
        props: props_fingerprint_with_provenance(props, dom_root),
        width,
        height,
        intrinsic: [intrinsic.0.to_bits(), intrinsic.1.to_bits()],
        root_font_size: root_font_size.map(|size| [size.unzoomed.to_bits(), size.computed.to_bits()]),
        colors: [
            color_bytes(Some(current_color)),
            color_bytes(fill),
            color_bytes(stroke),
        ],
    });
    if let Some(key) = key.as_ref()
        && let Ok(mut cache) = CACHE.lock()
        && let Some((image, geometry, runs)) = cache.get_with_runs(key)
    {
        crate::profile::record(
            crate::profile::Phase::SvgRasterHit,
            std::time::Duration::ZERO,
        );
        return Some((image, geometry.map_or([0; 4], overflow_pads), runs));
    }
    drop(_profile_key);
    #[cfg(test)]
    SVG_INLINE_RASTERS.with(|count| count.set(count.get() + 1));
    let _profile_paint = crate::profile::span(crate::profile::Phase::SvgRasterPaint);
    let sample = crate::profile::is_enabled()
        .then(|| (crate::profile::epoch(), std::time::Instant::now()));
    // A nested rasterization (a `foreignObject`'s own SVG) takes its records
    // first; the painter's records of this document follow those taken here.
    let outer_backdrops = crate::svg::paint::take_foreign_object_backdrops();
    let blend_capture = collect_blends.then(|| crate::svg::paint::SvgBlendCapture::enter(doc));
    let _visited = crate::svg::paint::SvgVisitedFillScope::enter(visited_fill);
    let (pixels, pads) = match max_pads {
        Some(max_pads) => crate::svg::paint::rasterize_inline_svg_overflowing(doc, width, height,
            intrinsic, current_color, fill, stroke, props, dom_root, document_ids,
            fonts.map(|(_, fonts)| fonts), root_font_size, root_metrics, page_viewport, max_pads)
            .map_or((None, [0; 4]), |(pixels, pads)| (Some(pixels), pads)),
        None if device_scale != 1.0 => (crate::svg::paint::rasterize_inline_svg_at_scale(doc, width, height,
            intrinsic, current_color, fill, stroke, props, dom_root, document_ids,
            fonts.map(|(_, fonts)| fonts), root_font_size, root_metrics, page_viewport, device_scale), [0; 4]),
        None => (crate::svg::rasterize_svg_document_to_rgba_with_fonts_vp(
            doc,
            width,
            height,
            intrinsic,
            current_color,
            fill,
            stroke,
            props,
            dom_root,
            document_ids,
            fonts.map(|(_, fonts)| fonts),
            root_font_size,
            root_metrics,
            page_viewport,
        ), [0; 4]),
    };
    let backdrops = crate::svg::paint::take_foreign_object_backdrops();
    crate::svg::paint::restore_foreign_object_backdrops(outer_backdrops);
    let blends = blend_capture.as_ref().map(|capture| capture.take_runs()).unwrap_or_default();
    drop(blend_capture);
    let blends: SvgBlendRuns = (!blends.is_empty()).then(|| blends.into());
    let image = Arc::new(pixels?);
    if !backdrops.is_empty() {
        record_foreign_object_backdrops(&image, backdrops);
    }
    if let Some((epoch, started)) = sample {
        let location =
            paint_context.map_or_else(String::new, |(border_y, content_y, top, bottom)| {
                format!(
                    " border_y:{border_y:.0} content_y:{content_y:.0} clip:{top:.0}-{bottom:.0}"
                )
            });
        crate::profile::record_resource_for(
            epoch,
            "svg-raster",
            &format!("node:{node_id} {}x{}{location}", width, height),
            if static_content {
                "cache-miss"
            } else {
                "dynamic"
            },
            image.len(),
            started.elapsed(),
        );
    }
    if let Some(key) = key
        && let Ok(mut cache) = CACHE.lock()
    {
        let geometry = (pads != [0; 4]).then(|| MaskRasterGeometry {
            css_rect: crate::types::Rect::new(pads[3] as f32, pads[0] as f32, pads[1] as f32, pads[2] as f32),
            pixel_width: width + pads[1] + pads[3],
            pixel_height: height + pads[0] + pads[2],
        });
        cache.insert_with_runs(key, Arc::clone(&image), geometry, blends.clone());
    }
    Some((image, pads, blends))
}

/// Device pixels an overflowing inline SVG raster may hold in all: 16 MiB
/// of RGBA, a quarter of the raster cache, so a grown raster stays cached.
const MAX_OVERFLOW_PIXELS: f32 = 2048.0 * 2048.0;

/// How far an inline `<svg>` root's raster may grow past its content box on
/// each side (top, right, bottom, left), or `None` when its content is
/// clipped to the content box (the UA's `overflow: hidden;
/// overflow-clip-margin: content-box`). css-overflow-3: a `visible` axis
/// paints its overflow (bounded here by the paint clip); a clipping axis
/// clips at its overflow clip edge, which `overflow-clip-margin` may move
/// outside the content box. Every side is bounded by the paint clip, and
/// the whole raster by [`MAX_OVERFLOW_PIXELS`].
pub(super) fn inline_svg_overflow_pads(node: &WebCore, scroll: (f32, f32),
    paint_clip: crate::types::Rect, font_px: f32, root_font_px: f32) -> Option<[f32; 4]> {
    use crate::types::Overflow;
    // The document element of an SVG document always clips to its viewport:
    // its `overflow` propagated to the viewport (css-overflow-3 §3.3), so
    // its own value is not the box's (Blink `LayoutSVGRoot::
    // ShouldApplyViewportClip`; WPT svg/path/distance/pathlength-*-mutating).
    if node.is_document_element() { return None; }
    let (ox, oy) = node.used_overflow();
    let contained = node.has_paint_containment();
    let visible_x = ox == Overflow::Visible && !contained;
    let visible_y = oy == Overflow::Visible && !contained;
    let cr = node.layout.content_rect;
    let content = crate::types::Rect::new(cr.x - scroll.0, cr.y - scroll.1, cr.w, cr.h);
    let clip = crate::css::overflow_clip_rect_for_node(node, scroll.0, scroll.1, font_px, root_font_px);
    let (left, right) = if visible_x { (f32::NEG_INFINITY, f32::INFINITY) } else { (clip.x, clip.right()) };
    let (top, bottom) = if visible_y { (f32::NEG_INFINITY, f32::INFINITY) } else { (clip.y, clip.bottom()) };
    let left = left.max(paint_clip.x);
    let right = right.min(paint_clip.right());
    let top = top.max(paint_clip.y);
    let bottom = bottom.min(paint_clip.bottom());
    let finite = |pad: f32| if pad.is_finite() { pad.clamp(0.0, 4096.0).floor() } else { 0.0 };
    let mut pads = [finite(content.y - top), finite(right - content.right()),
        finite(bottom - content.bottom()), finite(content.x - left)];
    if pads.iter().all(|pad| *pad < 1.0) { return None; }
    let area = (cr.w + pads[1] + pads[3]) * (cr.h + pads[0] + pads[2]);
    if area > MAX_OVERFLOW_PIXELS {
        let keep = (MAX_OVERFLOW_PIXELS / area).sqrt();
        for pad in &mut pads { *pad = (*pad * keep).floor(); }
    }
    pads.iter().any(|pad| *pad >= 1.0).then_some(pads)
}

/// The (top, right, bottom, left) pads an overflowing inline raster stored
/// in its cache geometry (`css_rect` = left, top, right, bottom).
fn overflow_pads(geometry: MaskRasterGeometry) -> [u32; 4] {
    let rect = geometry.css_rect;
    [rect.y as u32, rect.w as u32, rect.h as u32, rect.x as u32]
}

pub(super) fn background_image_rgba(
    source: &crate::types::SvgBackgroundSource,
    viewport: crate::svg::geometry::SvgImageViewport,
    scale: f32,
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    let (width, height) = background_raster_dimensions(viewport, scale)?;
    let document = if source.overrides.is_empty() {
        std::borrow::Cow::Borrowed(source.document.as_ref())
    } else {
        std::borrow::Cow::Owned(crate::svg::svg_document_with_animation_overrides(
            &source.document, &source.overrides))
    };
    let mut hash = DefaultHasher::new();
    let static_content = hash_svg_document(&document, &mut hash);
    let key = static_content.then(|| RasterKey {
        kind: 2,
        fonts: fonts.as_ref().map_or(0, |(identity, _)| *identity),
        svg: hash.finish(), dom: 0, ids: 0, props: 0,
        width, height,
        intrinsic: [viewport.width.to_bits(), viewport.height.to_bits()],
        root_font_size: None,
        colors: [None; 3],
    });
    if let Some(key) = key.as_ref() && let Ok(mut cache) = CACHE.lock()
        && let Some(image) = cache.get(key)
    { return Some((image, width, height)); }
    let image = Arc::new(crate::svg::paint::rasterize_svg_image_in_viewport(
        &document, width, height, viewport, fonts.map(|(_, fonts)| fonts))?);
    if let Some(key) = key && let Ok(mut cache) = CACHE.lock() {
        cache.insert(key, image.clone());
    }
    Some((image, width, height))
}

/// A replaced SVG image (`<img>`, `content: url()`) rastered at its device
/// size: `pixels` device pixels for its `viewport` (its own CSS pixels), or
/// only the `window` of it that is visible. Keyed by the device size and
/// window, so a zoom or device-scale change re-rasters. An animated sample
/// (`animated`) is not cached.
pub(super) fn replaced_image_rgba(
    document: &SvgDocument,
    viewport: crate::svg::geometry::SvgImageViewport,
    (width, height): (u32, u32),
    window: Option<crate::svg::paint::SvgRasterWindow>,
    animated: bool,
) -> Option<Arc<Vec<u8>>> {
    if width == 0 || height == 0 || width > 1 << 15 || height > 1 << 15
        || u64::from(width) * u64::from(height) > 1 << 26 { return None; }
    let mut hash = DefaultHasher::new();
    let static_content = !animated && hash_svg_document(document, &mut hash);
    if let Some(window) = window {
        for value in [window.offset_x, window.offset_y, window.scale] { value.to_bits().hash(&mut hash); }
    }
    let key = static_content.then(|| RasterKey {
        kind: 5,
        fonts: 0,
        svg: hash.finish(), dom: 0, ids: 0, props: 0,
        width, height,
        intrinsic: [viewport.width.to_bits(), viewport.height.to_bits()],
        root_font_size: None,
        colors: [None; 3],
    });
    if let Some(key) = key.as_ref() && let Ok(mut cache) = CACHE.lock()
        && let Some(image) = cache.get(key)
    { return Some(image); }
    let pixels = match window {
        Some(window) => crate::svg::paint::rasterize_svg_image_window(document, width, height, viewport, window, None),
        None => crate::svg::paint::rasterize_svg_image_in_viewport(document, width, height, viewport, None),
    };
    let image = Arc::new(pixels?);
    if let Some(key) = key && let Ok(mut cache) = CACHE.lock() {
        cache.insert(key, image.clone());
    }
    Some(image)
}

/// A `width`x`height` device-pixel window of an SVG background image whose
/// full raster would be too large (an extreme `viewBox` under `cover`).
pub(super) fn background_window_rgba(
    source: &crate::types::SvgBackgroundSource,
    viewport: crate::svg::geometry::SvgImageViewport,
    window: crate::svg::paint::SvgRasterWindow,
    (width, height): (u32, u32),
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
) -> Option<Arc<Vec<u8>>> {
    if width == 0 || height == 0 || width > 1 << 15 || height > 1 << 15 { return None; }
    let document = if source.overrides.is_empty() {
        std::borrow::Cow::Borrowed(source.document.as_ref())
    } else {
        std::borrow::Cow::Owned(crate::svg::svg_document_with_animation_overrides(
            &source.document, &source.overrides))
    };
    let mut hash = DefaultHasher::new();
    let static_content = hash_svg_document(&document, &mut hash);
    for value in [window.offset_x, window.offset_y, window.scale] { value.to_bits().hash(&mut hash); }
    let key = static_content.then(|| RasterKey {
        kind: 3,
        fonts: fonts.as_ref().map_or(0, |(identity, _)| *identity),
        svg: hash.finish(), dom: 0, ids: 0, props: 0,
        width, height,
        intrinsic: [viewport.width.to_bits(), viewport.height.to_bits()],
        root_font_size: None,
        colors: [None; 3],
    });
    if let Some(key) = key.as_ref() && let Ok(mut cache) = CACHE.lock()
        && let Some(image) = cache.get(key)
    { return Some(image); }
    let image = Arc::new(crate::svg::paint::rasterize_svg_image_window(
        &document, width, height, viewport, window, fonts.map(|(_, fonts)| fonts))?);
    if let Some(key) = key && let Ok(mut cache) = CACHE.lock() {
        cache.insert(key, image.clone());
    }
    Some(image)
}

fn background_raster_dimensions(viewport: crate::svg::geometry::SvgImageViewport,
    scale: f32) -> Option<(u32, u32)> {
    crate::svg::geometry::SvgImageViewport::new(viewport.width, viewport.height)?;
    if !scale.is_finite() || scale <= 0.0 { return None; }
    let width = (f64::from(viewport.width) * f64::from(scale)).ceil();
    let height = (f64::from(viewport.height) * f64::from(scale)).ceil();
    // Match tiny-skia's coordinate/row limits, not the retained-cache budget.
    if width < 1.0 || height < 1.0 || width > f64::from(i32::MAX / 4)
        || height > f64::from(i32::MAX)
    { return None; }
    let (width, height) = (width as u32, height as u32);
    let bytes = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    (bytes <= isize::MAX as usize).then_some((width, height))
}

pub(super) fn css_mask_rgba(
    definition: crate::svg::paint::SvgMaskDefinition<'_>,
    fragment: &str,
    size: (f32, f32),
    context: crate::types::TransformCtx,
    raster: crate::svg::paint::CssMaskRasterContext,
    mode: Option<crate::types::SvgMaskType>,
    ids: Option<&HashMap<String, &SvgNode>>,
    ids_fingerprint: u64,
    fonts: Option<(u64, &mut cosmic_text::FontSystem)>,
) -> Option<(Arc<Vec<u8>>, u32, u32, crate::types::Rect)> {
    if !size.0.is_finite() || !size.1.is_finite() || size.0 <= 0.0 || size.1 <= 0.0 {
        return None;
    }
    let mut hash = DefaultHasher::new();
    let static_content = hash_svg_document(definition.document, &mut hash);
    fragment.hash(&mut hash);
    mode.map(|mode| mode.as_css_str()).hash(&mut hash);
    for value in [context.font_px, context.root_font_px, context.viewport_w, context.viewport_h] {
        value.to_bits().hash(&mut hash);
    }
    for value in [raster.scale, raster.sample_window.x, raster.sample_window.y,
        raster.sample_window.w, raster.sample_window.h, raster.origin.0, raster.origin.1] {
        value.to_bits().hash(&mut hash);
    }
    let key = static_content.then(|| RasterKey {
        kind: 1,
        fonts: fonts.as_ref().map_or(0, |(identity, _)| *identity),
        svg: hash.finish(),
        dom: dom_fingerprint(definition.dom_root),
        ids: if ids.is_some() { ids_fingerprint } else { 0 },
        props: 0,
        width: 0, height: 0,
        intrinsic: [size.0.to_bits(), size.1.to_bits()],
        root_font_size: Some([context.root_font_px.to_bits(); 2]),
        colors: [None; 3],
    });
    if let Some(key) = key.as_ref()
        && let Ok(mut cache) = CACHE.lock()
        && let Some((image, Some(geometry))) = cache.get_with_rect(key) {
        return Some((image, geometry.pixel_width, geometry.pixel_height, geometry.css_rect));
    }
    let (image, width, height, rect) = crate::svg::paint::rasterize_css_mask(definition.document,
        fragment, definition.dom_root, ids, size, context, raster, mode,
        fonts.map(|(_, fonts)| fonts))?;
    let image = Arc::new(image);
    if let Some(key) = key && let Ok(mut cache) = CACHE.lock() {
        cache.insert_with_rect(key, image.clone(), Some(MaskRasterGeometry {
            css_rect: rect, pixel_width: width, pixel_height: height,
        }));
    }
    Some((image, width, height, rect))
}

#[cfg(test)]
mod tests {
    /// An inline `<svg>` under an animated ancestor scale rasters at its
    /// device size in quantized steps (`inline_svg_raster_scale`): 30
    /// frames of scale 1 → 3 raster a bounded number of times, not 30.
    #[test]
    fn inline_svg_under_an_animated_scale_rasters_a_bounded_number_of_times() {
        let mut steps = Vec::new();
        for frame in 0..30 {
            let scale = 1.0 + 2.0 * frame as f32 / 29.0;
            let step = crate::renderer::display_list_builder::inline_svg_raster_scale(
                crate::types::Rect::new(0.0, 0.0, 40.0, 40.0), scale);
            assert!(step >= scale - 1.0e-3, "frame {frame}: {step} < {scale}");
            if !steps.contains(&step.to_bits()) { steps.push(step.to_bits()); }
        }
        assert!(steps.len() <= 8, "{} distinct raster scales", steps.len());
        // A huge root stays within the per-image pixel cap.
        let big = crate::renderer::display_list_builder::inline_svg_raster_scale(
            crate::types::Rect::new(0.0, 0.0, 3000.0, 3000.0), 3.0);
        assert_eq!(big, 1.0);

        let before = super::SVG_INLINE_RASTERS.with(std::cell::Cell::get);
        let mut renderer = crate::renderer::Renderer::new();
        for frame in 0..30 {
            let scale = 1.0 + 2.0 * frame as f32 / 29.0;
            // A distinctive colour keeps other tests' cache entries apart.
            let html = format!("<style>body{{margin:0}}#a{{width:40px;height:40px;transform:scale({scale});                transform-origin:0 0}}</style><div id=a><svg width=40 height=40 style='display:block'>                <circle cx=20 cy=20 r=15 fill='rgb(1,2,203)'/></svg></div>");
            let mut doc = renderer.load_html(&html, 160.0);
            let mut pixmap = tiny_skia::Pixmap::new(160, 160).unwrap();
            renderer.render(&mut doc, &mut pixmap, 1.0);
        }
        let rasters = super::SVG_INLINE_RASTERS.with(std::cell::Cell::get) - before;
        assert!(rasters <= steps.len(), "{rasters} rasters for {} scale steps", steps.len());
    }

    fn raster_lru_test_key(id: u64) -> super::RasterKey {
        super::RasterKey { kind: 0, fonts: 0, svg: id, dom: 0, ids: 0, props: 0,
            width: 2, height: 2, intrinsic: [2.0_f32.to_bits(); 2], root_font_size: None,
            colors: [None; 3] }
    }

    fn legacy_raster_get(cache: &mut super::RasterCache, key: &super::RasterKey)
        -> Option<(std::sync::Arc<Vec<u8>>, Option<super::MaskRasterGeometry>)> {
        use super::*;
        let (image, _, entry_generation, rect, _) = cache.entries.get_mut(key)?;
        cache.generation = cache.generation.wrapping_add(1).max(1);
        *entry_generation = cache.generation;
        let capacity = cache.order.capacity();
        cache.order.push_back((key.clone(), cache.generation));
        SVG_RASTER_LRU_WORK.with(|work| {
            let mut n = work.get(); n[0] += 1; n[3] += usize::from(cache.order.capacity() != capacity); work.set(n);
        });
        let result = (Arc::clone(image), *rect);
        cache.compact(); Some(result)
    }

    fn live_raster_lru(cache: &super::RasterCache) -> Vec<u64> {
        cache.order.iter().filter_map(|(key, generation)|
            cache.entries.get(key).filter(|entry| entry.2 == *generation).map(|_| key.svg)).collect()
    }

    #[test]
    fn svg_raster_mru_hits_remove_exact_queue_and_compaction_work() {
        use super::*;
        let cold = raster_lru_test_key(1); let hot = raster_lru_test_key(2);
        let pixels = Arc::new([19, 37, 73, 255].repeat(4));
        let rect = MaskRasterGeometry { css_rect: crate::types::Rect::new(1.25, 2.5, 2.0, 2.0),
            pixel_width: 2, pixel_height: 2 };
        let run = |legacy| {
            let mut cache = RasterCache::default();
            cache.insert(cold.clone(), pixels.clone());
            cache.insert_with_rect(hot.clone(), pixels.clone(), Some(rect));
            let capacity = cache.order.capacity(); let generation = cache.generation;
            SVG_RASTER_LRU_WORK.with(|work| work.set([0; 4]));
            for _ in 0..780 {
                let (image, geometry) = if legacy { legacy_raster_get(&mut cache, &hot) }
                    else { cache.get_with_rect(&hot) }.unwrap();
                assert!(Arc::ptr_eq(&image, &pixels)); assert_eq!(image.as_slice(), pixels.as_slice());
                let geometry = geometry.unwrap();
                assert_eq!(geometry.css_rect, rect.css_rect);
                assert_eq!((geometry.pixel_width, geometry.pixel_height), (2, 2));
            }
            let work = SVG_RASTER_LRU_WORK.with(std::cell::Cell::get);
            if !legacy {
                assert_eq!(cache.generation, generation);
                assert_eq!(cache.order.capacity(), capacity);
                assert_eq!(cache.order.len(), 2);
            }
            (work, live_raster_lru(&cache), cache.bytes)
        };
        let legacy = run(true); let actual = run(false);
        assert_eq!(&legacy.0[..3], &[780, 20, 820]);
        assert!(legacy.0[3] > 0, "legacy hits must actually grow the deque");
        assert_eq!(actual.0, [0; 4]);
        assert_eq!((actual.1, actual.2), (legacy.1, legacy.2));
    }

    #[test]
    fn svg_raster_mru_mixed_hits_misses_replacement_and_eviction_match_legacy() {
        use super::*;
        let (a, b, c, d) = (raster_lru_test_key(1), raster_lru_test_key(2),
            raster_lru_test_key(3), raster_lru_test_key(4));
        // One shared allocation fills two entries' logical byte budget.
        let large = Arc::new(vec![0; MAX_BYTES / 2]);
        let replacement = Arc::new(vec![7; 16]);
        let mut actual = RasterCache::default(); let mut legacy = RasterCache::default();
        for cache in [&mut actual, &mut legacy] {
            cache.insert(a.clone(), large.clone()); cache.insert(b.clone(), large.clone());
        }
        for key in [&a, &a, &d, &b, &b, &a, &a] {
            let before_miss = (actual.generation, actual.order.clone());
            let got = actual.get(key); let expected = legacy_raster_get(&mut legacy, key).map(|entry| entry.0);
            assert_eq!(got.is_some(), expected.is_some());
            if let (Some(got), Some(expected)) = (got, expected) { assert!(Arc::ptr_eq(&got, &expected)); }
            else { assert!(actual.generation == before_miss.0 && actual.order == before_miss.1); }
            assert_eq!(live_raster_lru(&actual), live_raster_lru(&legacy));
        }
        for cache in [&mut actual, &mut legacy] {
            cache.insert(c.clone(), large.clone());
            assert!(!cache.entries.contains_key(&b), "B is least recent");
            assert!(cache.entries.contains_key(&a) && cache.entries.contains_key(&c));
            cache.insert(a.clone(), replacement.clone());
        }
        let got = actual.get(&a).unwrap(); let expected = legacy_raster_get(&mut legacy, &a).unwrap().0;
        assert!(Arc::ptr_eq(&got, &replacement) && Arc::ptr_eq(&expected, &replacement));
        for cache in [&mut actual, &mut legacy] {
            cache.insert(d.clone(), large.clone());
            assert!(!cache.entries.contains_key(&c), "replacement must not resurrect stale A records");
            assert!(cache.entries.contains_key(&a) && cache.entries.contains_key(&d));
        }
        assert_eq!(actual.bytes, legacy.bytes);
        assert_eq!(live_raster_lru(&actual), live_raster_lru(&legacy));
    }

    fn svg_hash_shape(doc: &super::SvgDocument) -> [usize; 2] {
        fn nodes(node: &super::SvgNode) -> usize {
            1 + node.children.iter().map(nodes).sum::<usize>()
        }
        doc.external_documents.values().fold([1, nodes(&doc.root)], |mut count, external| {
            let next = svg_hash_shape(external); count[0] += next[0]; count[1] += next[1]; count
        })
    }

    #[test]
    fn cached_svg_rasters_keep_approved_gradients_scoped_to_their_owner() {
        use super::*;
        let remote = "https://gradient.test/resource.svg";
        let markup = format!(
            "<svg width='20' height='20'><rect width='20' height='20' fill='url({remote}#g) red'/></svg>"
        );
        let mut left = crate::svg::parse_svg_document(&markup).unwrap();
        let mut right = crate::svg::parse_svg_document(&markup).unwrap();
        let props = crate::types::var_map::VarMap::new();
        let color = |document: &SvgDocument| {
            let pixels = rasterize_with_fonts(0, None, document, 20, 20, (20.0, 20.0),
                Color::BLACK, Some(Color::BLACK), None, &props, None, None, 0, false, None, None).unwrap();
            <[u8; 4]>::try_from(&pixels[(10 * 20 + 10) * 4..][..4]).unwrap()
        };
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::ACCESS_CONTROL_ALLOW_ORIGIN, "https://owner-a.test".parse().unwrap());
        let green = "<svg><linearGradient id='g'><stop stop-color='lime'/><stop offset='1' stop-color='lime'/></linearGradient></svg>";
        assert!(left.attach_cors_gradient_response(remote, "https://owner-a.test/main.svg",
            "https://owner-a.test", reqwest::StatusCode::OK, &headers, green));
        assert_eq!(color(&left), [0, 255, 0, 255]);
        assert!(!right.attach_cors_gradient_response(remote, "https://owner-b.test/main.svg",
            "https://owner-b.test", reqwest::StatusCode::OK, &headers, green));
        assert_eq!(color(&right), [255, 0, 0, 255]);
        headers.insert(reqwest::header::ACCESS_CONTROL_ALLOW_ORIGIN, "https://owner-b.test".parse().unwrap());
        let blue = "<svg><linearGradient id='g'><stop stop-color='blue'/><stop offset='1' stop-color='blue'/></linearGradient></svg>";
        assert!(right.attach_cors_gradient_response(remote, "https://owner-b.test/main.svg",
            "https://owner-b.test", reqwest::StatusCode::OK, &headers, blue));
        assert_eq!(color(&right), [0, 0, 255, 255]);
        assert_eq!(color(&left), [0, 255, 0, 255]);
    }

    #[test]
    fn animated_svg_bypass_skips_exact_tree_hash_work_with_canonical_pixels() {
        use super::*;
        for nested in [false, true] {
            let shapes = "<rect x='1' y='1' width='20' height='20' fill='blue'/>".repeat(64);
            let shapes = if nested {
                format!("{}{shapes}{}", "<g>".repeat(32), "</g>".repeat(32))
            } else { shapes };
            let mut source = crate::svg::parse_svg_document(&format!(
                "<svg width='32' height='32'>{shapes}<rect x='2' y='2' width='28' height='28' fill='red'><animate attributeName='opacity' values='.2;.7;.2' dur='5s' repeatCount='indefinite'/></rect></svg>"
            )).unwrap();
            let external = Arc::new(crate::svg::parse_svg_document(
                "<svg><g><circle cx='2' cy='2' r='1'/></g></svg>"
            ).unwrap());
            let documents = Arc::make_mut(&mut source.external_documents);
            documents.insert("unused-a.svg".into(), external.clone());
            documents.insert("unused-b.svg".into(), external);
            let props = crate::types::var_map::VarMap::new();
            let mut previous: Option<Arc<Vec<u8>>> = None;
            for time in [0.0, 1.25, 2.5] {
                let overrides = crate::svg::animation::sample_svg_animation_overrides(&source, time, &mut false);
                assert!(!overrides.is_empty());
                let sampled = crate::svg::svg_document_with_animation_overrides(&source, &overrides);
                let expected_visits = svg_hash_shape(&sampled);
                // Exact legacy preflight: the old expression hashed first,
                // even though the caller's animated flag forbade cache use.
                SVG_RASTER_HASH_VISITS.with(|visits| visits.set([0; 2]));
                hash_svg_document(&sampled, &mut DefaultHasher::new());
                assert_eq!(SVG_RASTER_HASH_VISITS.with(std::cell::Cell::get), expected_visits);
                assert_eq!(expected_visits[0], 3, "include both external aliases");
                SVG_RASTER_HASH_VISITS.with(|visits| visits.set([0; 2]));
                let actual = rasterize_with_fonts(0, None, &sampled, 32, 32, (32.0, 32.0),
                    Color::BLACK, Some(Color::BLACK), None, &props, None, None, 0, true, None, None).unwrap();
                assert_eq!(SVG_RASTER_HASH_VISITS.with(std::cell::Cell::get), [0, 0]);
                let canonical = crate::svg::rasterize_svg_document_to_rgba_with_fonts(
                    &sampled, 32, 32, (32.0, 32.0), Color::BLACK, Some(Color::BLACK), None,
                    &props, None, None, None, None).unwrap();
                assert_eq!(actual.as_slice(), canonical.as_slice());
                if let Some(previous) = &previous {
                    assert_ne!(actual.as_slice(), previous.as_slice(), "every animation sample remains visible");
                }
                previous = Some(actual);
            }
        }
    }

    #[test]
    fn unflagged_svg_keeps_tree_hash_and_static_cache_admission() {
        use super::*;
        for animated_source in [false, true] {
            let animation = if animated_source {
                "<animate attributeName='opacity' values='.2;.7;.2' dur='5s' repeatCount='indefinite'/>"
            } else { "" };
            let doc = crate::svg::parse_svg_document(&format!(
                "<svg width='19' height='17'><rect width='19' height='17' fill='#734c2a'>{animation}</rect></svg>"
            )).unwrap();
            let expected_visits = svg_hash_shape(&doc);
            let mut previous: Option<Arc<Vec<u8>>> = None;
            for _ in 0..2 {
                SVG_RASTER_HASH_VISITS.with(|visits| visits.set([0; 2]));
                let actual = rasterize_with_fonts(0, None, &doc, 19, 17, (19.0, 17.0),
                    Color::BLACK, None, None, &crate::types::var_map::VarMap::new(), None, None, 0, false, None, None).unwrap();
                assert_eq!(SVG_RASTER_HASH_VISITS.with(std::cell::Cell::get), expected_visits);
                if let Some(previous) = &previous {
                    assert_eq!(Arc::ptr_eq(previous, &actual), !animated_source);
                    assert_eq!(previous.as_slice(), actual.as_slice());
                }
                previous = Some(actual);
            }
        }
    }

    #[test]
    fn svg_background_viewport_dimensions_are_not_limited_by_cache_budget() {
        use crate::svg::geometry::SvgImageViewport;
        assert_eq!(super::background_raster_dimensions(SvgImageViewport::new(4096.5, 4096.5).unwrap(), 2.0),
            Some((8193, 8193)));
        for scale in [0.0, -1.0, f32::INFINITY, f32::NAN, f32::MAX] {
            assert!(super::background_raster_dimensions(SvgImageViewport::new(100.0, 50.0).unwrap(), scale).is_none());
        }
    }

    #[test]
    fn css_svg_mask_reference_dpr_projection_and_warm_switch_keep_css_geometry() {
        use super::*;
        let document = crate::svg::parse_svg_document(r#"<svg><defs>
            <mask id="m" maskContentUnits="objectBoundingBox" mask-type="alpha">
            <rect width=".525" height="1" fill="black"/></mask></defs></svg>"#).unwrap();
        let context = crate::types::TransformCtx { font_px: 20.0, root_font_px: 18.0,
            viewport_w: 100.0, viewport_h: 80.0 };
        let render = |scale| css_mask_rgba(
            crate::svg::paint::SvgMaskDefinition { document: &document, dom_root: None },
            "m", (20.0, 10.0), context, crate::svg::paint::CssMaskRasterContext {
                scale, sample_window: crate::types::Rect::new(-10.0, -10.0, 40.0, 30.0), origin: (0.0, 0.0),
            }, None, None, 0, None).unwrap();
        let mut retained = Vec::new();
        for scale in [1.0, 2.0, 1.5] {
            let (pixels, width, height, rect) = render(scale);
            assert_eq!(pixels.len(), width as usize * height as usize * 4);
            assert!((rect.w * scale - width as f32).abs() < 0.0001);
            assert!((rect.h * scale - height as f32).abs() < 0.0001);
            assert!(rect.x <= -2.0 && rect.x >= -2.0 - 1.0 / scale);
            assert!(rect.y <= -1.0 && rect.y >= -1.0 - 1.0 / scale);
            let area = pixels.chunks_exact(4).map(|pixel| f64::from(pixel[3])).sum::<f64>()
                / (255.0 * f64::from(scale).powi(2));
            assert!((area - 105.0).abs() < 0.5, "normalized rectangle area at DPR {scale}: {area}");
            retained.push((scale, pixels, width, height, rect));
        }
        for (scale, pixels, width, height, rect) in retained {
            let (warm, warm_width, warm_height, warm_rect) = render(scale);
            assert!(Arc::ptr_eq(&pixels, &warm));
            assert_eq!((warm_width, warm_height, warm_rect), (width, height, rect));
        }
    }

    #[test]
    fn css_svg_mask_reference_extreme_regions_crop_before_casts_and_allocation() {
        use super::*;
        let context = crate::types::TransformCtx { font_px: 20.0, root_font_px: 18.0,
            viewport_w: 20.0, viewport_h: 10.0 };
        let raster = crate::svg::paint::CssMaskRasterContext { scale: 2.0,
            sample_window: crate::types::Rect::new(0.0, 0.0, 20.0, 10.0), origin: (0.0, 0.0) };
        for extent in ["1e20", "1e38"] {
            let doc = crate::svg::parse_svg_document(&format!(r#"<svg><defs>
                <mask id="m" x="-{extent}" y="-{extent}" width="{extent}" height="{extent}"
                    mask-type="alpha" maskContentUnits="objectBoundingBox">
                <rect width="1" height="1" fill="black"/></mask></defs></svg>"#)).unwrap();
            // Make the region straddle the reference box without overflowing
            // authored f32 values; its projection can nevertheless exceed f32.
            let mut doc = doc;
            let mask = &mut doc.root.children[0].children[0];
            for attr in &mut mask.attributes {
                if attr.name == "x" || attr.name == "y" { attr.value = format!("-{}", extent.parse::<f64>().unwrap() / 2.0); }
            }
            let (pixels, width, height, rect) = css_mask_rgba(
                crate::svg::paint::SvgMaskDefinition { document: &doc, dom_root: None },
                "m", (20.0, 10.0), context, raster, None, None, 0, None).unwrap();
            assert_eq!((width, height), (42, 22));
            assert_eq!(rect, crate::types::Rect::new(-0.5, -0.5, 21.0, 11.0));
            assert_eq!(pixels[((6 * width + 6) * 4 + 3) as usize], 255);
            for scale in [0.0, f32::NAN, f32::INFINITY, 1e30] {
                assert!(css_mask_rgba(crate::svg::paint::SvgMaskDefinition { document: &doc, dom_root: None },
                    "m", (20.0, 10.0), context, crate::svg::paint::CssMaskRasterContext { scale, ..raster },
                    None, None, 0, None).is_none());
            }
            assert!(css_mask_rgba(crate::svg::paint::SvgMaskDefinition { document: &doc, dom_root: None },
                "m", (20.0, 10.0), context, crate::svg::paint::CssMaskRasterContext {
                    sample_window: crate::types::Rect::new(f32::NAN, 0.0, 20.0, 10.0), ..raster },
                None, None, 0, None).is_none());
        }
    }

    #[test]
    fn css_svg_mask_reference_cache_modes_resize_and_definition_changes() {
        use super::*;
        let mut document = crate::svg::parse_svg_document(r#"<svg><defs>
            <mask id="m" maskContentUnits="objectBoundingBox" mask-type="luminance">
            <rect width=".5" height="1" fill="black"/></mask></defs></svg>"#).unwrap();
        let context = crate::types::TransformCtx { font_px: 20.0, root_font_px: 18.0,
            viewport_w: 100.0, viewport_h: 80.0 };
        let raster = crate::svg::paint::CssMaskRasterContext { scale: 1.0,
            sample_window: crate::types::Rect::new(0.0, 0.0, 100.0, 80.0), origin: (0.0, 0.0) };
        let render = |doc: &SvgDocument, size, mode| css_mask_rgba(
            crate::svg::paint::SvgMaskDefinition { document: doc, dom_root: None },
            "m", size, context, raster, mode, None, 0, None).unwrap();
        let (black, _, _, _) = render(&document, (20.0, 10.0), None);
        assert!(black.chunks_exact(4).all(|pixel| pixel[3] == 0));
        let (alpha, width, _, rect) = render(&document, (20.0, 10.0), Some(crate::types::SvgMaskType::Alpha));
        let (warm, _, _, _) = render(&document, (20.0, 10.0), Some(crate::types::SvgMaskType::Alpha));
        assert!(Arc::ptr_eq(&alpha, &warm), "warm masks reuse retained pixels");
        let at = |data: &[u8], width: u32, rect: crate::types::Rect, x: f32, y: f32|
            data[(((y - rect.y) as u32 * width + (x - rect.x) as u32) * 4 + 3) as usize];
        assert_eq!(at(&alpha, width, rect, 3.0, 3.0), 255);
        assert_eq!(at(&alpha, width, rect, 15.0, 3.0), 0);
        let (resized, width, _, rect) = render(&document, (40.0, 10.0), Some(crate::types::SvgMaskType::Alpha));
        assert_eq!(at(&resized, width, rect, 15.0, 3.0), 255);
        assert_eq!(at(&resized, width, rect, 25.0, 3.0), 0);
        document.root.children[0].children[0].attributes.iter_mut()
            .find(|attr| attr.name == "mask-type").unwrap().value = "alpha".into();
        let (changed, width, _, rect) = render(&document, (20.0, 10.0), None);
        assert_eq!(at(&changed, width, rect, 3.0, 3.0), 255);
        assert!(!Arc::ptr_eq(&black, &changed));
        assert!(css_mask_rgba(crate::svg::paint::SvgMaskDefinition { document: &document, dom_root: None },
            "missing", (20.0, 10.0), context, raster, None, None, 0, None).is_none());
    }

    #[test]
    fn logical_viewport_lengths_keep_unit_and_value_in_svg_cache_identity() {
        use crate::types::{CssLength, LogicalViewportUnit};
        use std::hash::Hasher;
        let fingerprint = |length| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            super::hash_length(&length, &mut hash);
            hash.finish()
        };
        let mut identities = std::collections::HashSet::new();
        for unit in [LogicalViewportUnit::Vi, LogicalViewportUnit::Vb,
            LogicalViewportUnit::Svi, LogicalViewportUnit::Svb,
            LogicalViewportUnit::Lvi, LogicalViewportUnit::Lvb,
            LogicalViewportUnit::Dvi, LogicalViewportUnit::Dvb] {
            assert!(identities.insert(fingerprint(CssLength::LogicalViewport(10.0, unit))));
        }
        assert!(!identities.contains(&fingerprint(CssLength::LogicalViewport(20.0, LogicalViewportUnit::Vi))));
        assert!(!identities.contains(&fingerprint(CssLength::Vw(10.0))));
    }

    #[test]
    fn svg_style_fingerprint_includes_each_font_synthesis_permission() {
        let style = crate::types::ComputedStyle::default();
        let baseline = super::style_fingerprint(&style, 0);
        for option in 0..5 {
            let mut changed = style.clone();
            match option {
                0 => changed.font.font_synthesis_weight = !changed.font.font_synthesis_weight,
                1 => changed.font.font_synthesis_style = webcanvas::fonts::FontSynthesisStyle::None,
                2 => changed.font.font_synthesis_style = webcanvas::fonts::FontSynthesisStyle::ObliqueOnly,
                3 => changed.font.font_synthesis_small_caps = !changed.font.font_synthesis_small_caps,
                _ => changed.font.font_synthesis_position = !changed.font.font_synthesis_position,
            }
            assert_ne!(baseline, super::style_fingerprint(&changed, 0), "permission {option}");
        }
    }

    #[test]
    fn svg_style_fingerprint_tracks_consumed_font_features() {
        let baseline_style = ComputedStyle::default();
        let baseline = style_fingerprint(&baseline_style, 0);
        for (property, value) in [
            ("font-kerning", "none"),
            ("font-kerning", "normal"),
            ("font-feature-settings", "\"liga\" 0"),
            ("font-feature-settings", "\"ss01\" 2"),
            ("font-variant-ligatures", "no-common-ligatures"),
            ("font-variant-numeric", "tabular-nums"),
            ("font-variant-caps", "small-caps"),
            ("font-variant-position", "super"),
            ("font-variant-east-asian", "full-width"),
        ] {
            let mut style = baseline_style.clone();
            crate::css::apply_property(&mut style, property, value);
            let changed = style_fingerprint(&style, 0);
            assert_ne!(baseline, changed, "{property}: {value}");
            let clone = style.clone();
            assert_eq!(changed, style_fingerprint(&clone, 0),
                "equal feature values must not depend on allocation identity");
            crate::css::apply_property(&mut style, property,
                if property == "font-kerning" { "auto" } else { "normal" });
            assert_eq!(baseline, style_fingerprint(&style, 0), "restored {property}");
        }
    }
    #[test]
    fn inline_svg_root_font_context_invalidates_retained_pixels() {
        let doc = crate::svg::parse_svg_document(
            "<svg width='100' height='60' font-size='10'><rect width='2rem' height='1rem' fill='green'/></svg>"
        ).unwrap();
        let props = crate::types::var_map::VarMap::new();
        let render = |root| rasterize_with_fonts(0, None, &doc, 100, 60, (100.0, 60.0),
            Color::BLACK, Some(Color::BLACK), None, &props, None, None, 0, false,
            None, Some(root)).unwrap();
        let first = render(20.0);
        assert!(Arc::ptr_eq(&first, &render(20.0)));
        let second = render(30.0);
        assert!(!Arc::ptr_eq(&first, &second));
        assert_ne!(first.as_slice(), second.as_slice());
        assert!(Arc::ptr_eq(&second, &render(30.0)));
    }

    use super::*;

    #[test]
    fn svg_raster_updates_when_image_preview_is_replaced() {
        let mut doc = crate::svg::parse_svg_document("<svg width='4' height='4'><image href='https://example.test/photo.png' width='4' height='4'/></svg>").unwrap();
        let render = |doc: &SvgDocument| rasterize(0, None, doc, 4, 4, (4.0, 4.0),
            Color::BLACK, None, None, &crate::types::var_map::VarMap::new(), None, None, 0, false).unwrap();
        let pending = render(&doc);
        assert!(pending.chunks_exact(4).all(|pixel| pixel[3] == 0));
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            assert!(doc.attach_external_resource("https://example.test/photo.png", "https://example.test/",
                crate::html::DecodedImage::Raster(Arc::new(color.to_vec()), 1, 1)));
            let ready = render(&doc);
            assert!(!Arc::ptr_eq(&pending, &ready));
            assert_eq!(&ready[(2 * 4 + 2) * 4..][..4], &color);
            assert!(Arc::ptr_eq(&ready, &render(&doc)));
        }
    }

    #[test]
    fn svg_immutable_arc_digests_reuse_warm_keys_and_reject_cow_changes() {
        let mut cache = SvgDigestCache::default();
        let mut root = WebCore::new("svg");
        Arc::make_mut(&mut root.style).custom_props = Arc::new(crate::types::var_map::VarMap::from([
            ("--paint".into(), "red".into()),
        ]));
        let old_style = Arc::clone(&root.style);
        let old_props = Arc::clone(&root.style.custom_props);
        let first = dom_fingerprint_with_digests(Some(&root), &mut cache);
        assert_eq!(first, dom_fingerprint_with_digests(Some(&root), &mut cache));
        assert_eq!((cache.styles.misses, cache.styles.hits), (1, 1));
        assert_eq!((cache.props.misses, cache.props.hits), (1, 0));
        assert_eq!(cache.style_digest(&old_style),
            style_fingerprint(&old_style, props_fingerprint(&old_props)));

        Arc::make_mut(&mut root.style).effects.opacity = 0.375;
        assert!(!Arc::ptr_eq(&old_style, &root.style));
        let faded = dom_fingerprint_with_digests(Some(&root), &mut cache);
        assert_ne!(first, faded);
        assert_eq!(faded, dom_fingerprint_with_digests(Some(&root), &mut SvgDigestCache::default()));
        assert_eq!(cache.props.misses, 1, "unchanged properties must reuse their digest");
        assert_eq!(cache.props.hits, 1);

        Arc::make_mut(&mut Arc::make_mut(&mut root.style).custom_props)
            .insert("--paint".into(), "blue".into());
        assert!(!Arc::ptr_eq(&old_props, &root.style.custom_props));
        let recolored = dom_fingerprint_with_digests(Some(&root), &mut cache);
        assert_ne!(faded, recolored);
        assert_eq!(recolored, dom_fingerprint_with_digests(Some(&root), &mut SvgDigestCache::default()));
        assert_eq!(old_props.get("--paint").map(String::as_str), Some("red"));

        root.text = "changed text".into();
        let text_changed = dom_fingerprint_with_digests(Some(&root), &mut cache);
        assert_ne!(recolored, text_changed);
        root.children.push(WebCore::new("path"));
        assert_ne!(text_changed, dom_fingerprint_with_digests(Some(&root), &mut cache));
    }

    #[test]
    fn svg_immutable_arc_digest_ownership_is_bounded_and_evicted() {
        let mut cache = SvgDigestCache::default();
        let first = Arc::new(ComputedStyle::default());
        let weak = Arc::downgrade(&first);
        cache.style_digest(&first);
        drop(first);
        assert!(weak.upgrade().is_some(), "cache must retain identity provenance");
        for index in 0..MAX_DIGEST_ENTRIES + 1 {
            let mut style = ComputedStyle::default();
            style.custom_props = Arc::new(crate::types::var_map::VarMap::from([
                ("--paint".into(), index.to_string()),
            ]));
            let style = Arc::new(style);
            assert_eq!(cache.style_digest(&style),
                style_fingerprint(&style, props_fingerprint(&style.custom_props)));
            assert!(cache.styles.entries.len() <= MAX_DIGEST_ENTRIES);
            assert!(cache.props.entries.len() <= MAX_DIGEST_ENTRIES);
            assert_eq!(cache.styles.entries.len(), cache.styles.order.len());
            assert_eq!(cache.props.entries.len(), cache.props.order.len());
        }
        assert!(weak.upgrade().is_none(), "evicted styles must release strong ownership");
        let retained_props = cache.props.entries.values().next().unwrap().0.clone();
        let weak_props = Arc::downgrade(&retained_props);
        drop(retained_props);
        drop(cache);
        assert!(weak_props.upgrade().is_none());
    }

    #[test]
    fn svg_immutable_arc_props_require_actual_dom_provenance() {
        let mut root = WebCore::new("svg");
        Arc::make_mut(&mut root.style).custom_props = Arc::new(crate::types::var_map::VarMap::from([
            ("--paint".into(), "red".into()),
        ]));
        let external = crate::types::var_map::VarMap::from([("--paint".into(), "blue".into())]);
        assert_eq!(props_fingerprint_with_provenance(&external, Some(&root)),
            props_fingerprint(&external));
        assert_ne!(props_fingerprint_with_provenance(&external, Some(&root)),
            props_fingerprint_with_provenance(&root.style.custom_props, Some(&root)));
        assert_eq!(props_fingerprint_with_provenance(&root.style.custom_props, Some(&root)),
            props_fingerprint(&root.style.custom_props));
    }

    #[test]
    fn svg_dom_direct_hash_preserves_style_invalidation() {
        use crate::types::{CssLength, Direction, FontStyle, FontWeight, Overflow, TextAlign};
        let mut root = WebCore::new("svg");
        let mut child = WebCore::new("path");
        child.style = Arc::clone(&root.style);
        root.children.push(child);
        let baseline = dom_fingerprint(Some(&root));
        let legacy = legacy_dom_fingerprint(Some(&root));
        let edits: Vec<Box<dyn Fn(&mut crate::types::ComputedStyle)>> = vec![
            Box::new(|s| s.text.visibility = false),
            Box::new(|s| s.text.color = Color::rgb(1, 2, 3)),
            Box::new(|s| s.svg_fill = Some(Color::rgb(4, 5, 6))),
            Box::new(|s| s.svg_stroke = Some(Color::rgb(7, 8, 9))),
            Box::new(|s| s.font.font_family = "OtherFace".into()),
            Box::new(|s| s.font.font_size = CssLength::Em(1.25)),
            Box::new(|s| s.font.font_weight = FontWeight::Value(550)),
            Box::new(|s| s.rare_mut().font_variation_settings = vec![(String::from("wght"), 650.0)]),
            Box::new(|s| s.font.font_style = FontStyle::Italic),
            Box::new(|s| s.font.letter_spacing = CssLength::Px(0.3)),
            Box::new(|s| s.font.word_spacing = CssLength::Calc(Box::new([0., 1., 0., 0., 0., 0.]))),
            Box::new(|s| s.text.text_align = TextAlign::Center),
            Box::new(|s| s.text.direction = Direction::RTL),
            Box::new(|s| s.effects.opacity = 0.5),
            Box::new(|s| s.box_.overflow_x = Overflow::Hidden),
            Box::new(|s| s.box_.overflow_y = Overflow::Scroll),
            Box::new(|s| {
                s.custom_props = Arc::new(crate::types::var_map::VarMap::from([("--paint".into(), "red".into())]))
            }),
            Box::new(|s| s.rare_mut().svg_fill_paint = Some("url(#paint)".into())),
            Box::new(|s| s.rare_mut().svg_stroke_paint = Some("url(#stroke)".into())),
            Box::new(|s| s.rare_mut().specified_svg_paint_props = 255),
            Box::new(|s| s.rare_mut().svg_stroke_width = Some(CssLength::Px(2.5))),
        ];
        for (index, edit) in edits.iter().enumerate() {
            let mut changed = root.clone();
            edit(Arc::make_mut(&mut changed.children[0].style));
            assert_ne!(baseline, dom_fingerprint(Some(&changed)), "edit {index}");
            assert_ne!(
                legacy,
                legacy_dom_fingerprint(Some(&changed)),
                "legacy edit {index}"
            );
        }
        let mut separate = root.clone();
        separate.children[0].style = Arc::new((*root.style).clone());
        assert_eq!(baseline, dom_fingerprint(Some(&separate)));
    }

    #[test]
    fn svg_typed_solid_paint_digest_tracks_values_not_allocations() {
        let mut root = WebCore::new("svg");
        let baseline = dom_fingerprint(Some(&root));
        for (property, first, second) in [
            ("fill-color", "red", "blue"), ("stroke-color", "red", "blue"),
            ("fill-image", "none", "url(#paint)"),
            ("stroke-image", "none", "url(#paint)"),
            ("fill-opacity", ".2", ".8"), ("stroke-opacity", ".2", ".8"),
        ] {
            root.style = Arc::new(ComputedStyle::default());
            crate::css::apply_property(Arc::make_mut(&mut root.style), property, first);
            let first_key = dom_fingerprint(Some(&root));
            assert_ne!(baseline, first_key, "explicit {property}");
            let mut equivalent = root.clone();
            equivalent.style = Arc::new((*root.style).clone());
            assert_eq!(first_key, dom_fingerprint(Some(&equivalent)));
            crate::css::apply_property(Arc::make_mut(&mut root.style), property, second);
            assert_ne!(first_key, dom_fingerprint(Some(&root)), "updated {property}");
            crate::css::apply_property(Arc::make_mut(&mut root.style), property, first);
            assert_eq!(first_key, dom_fingerprint(Some(&root)), "returned {property}");
        }
    }

    #[test]
    #[ignore = "component performance comparison; run explicitly"]
    fn svg_dom_key_direct_hash_benchmark() {
        let measure = |root: &WebCore, fingerprint: fn(Option<&WebCore>) -> u64| {
            let mut samples = Vec::new();
            for _ in 0..7 {
                let started = std::time::Instant::now();
                for _ in 0..1000 {
                    std::hint::black_box(fingerprint(Some(std::hint::black_box(root))));
                }
                samples.push(started.elapsed());
            }
            samples.sort();
            samples[3]
        };
        for count in [1, 4, 24] {
            for shared in [false, true] {
                let mut root = WebCore::new("svg");
                for _ in 0..count {
                    let mut path = WebCore::new("path");
                    path.style = if shared {
                        Arc::clone(&root.style)
                    } else {
                        Arc::new((*root.style).clone())
                    };
                    root.children.push(path);
                }
                let legacy = measure(&root, legacy_dom_fingerprint);
                let direct = measure(&root, dom_fingerprint);
                eprintln!(
                    "SVG DOM key children={count} shared={shared} median/1000: legacy={legacy:?} direct={direct:?} ratio={:.2}x",
                    legacy.as_secs_f64() / direct.as_secs_f64()
                );
            }
        }
    }

    #[test]
    fn loaded_font_invalidates_cached_svg_fallback() {
        let doc = crate::svg::parse_svg_document("<svg viewBox='0 0 96 48' font-family='CachedSvgFace,monospace' font-size='32'><text x='4' y='36'>&#xf101;</text></svg>").unwrap();
        let props = crate::types::var_map::VarMap::new();
        let mut fonts = cosmic_text::FontSystem::new();
        let render = |fonts: &mut cosmic_text::FontSystem| {
            rasterize_with_fonts(
                0,
                None,
                &doc,
                96,
                48,
                (96.0, 48.0),
                Color::BLACK,
                Some(Color::BLACK),
                None,
                &props,
                None,
                None,
                0,
                false,
                Some((font_fingerprint(Some(fonts)), fonts)),
                None,
            )
            .unwrap()
        };
        let fallback = render(&mut fonts);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        assert!(engine.load_font_face_bytes(
            &crate::css::FontFaceDecl {
                family: "CachedSvgFace".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
        ));
        let loaded = render(&mut fonts);
        assert!(!Arc::ptr_eq(&fallback, &loaded));
        assert!(fallback.iter().zip(loaded.iter()).any(|(a, b)| a != b));
        assert!(Arc::ptr_eq(&loaded, &render(&mut fonts)));
        let mut other_fonts = cosmic_text::FontSystem::new();
        assert!(!Arc::ptr_eq(&loaded, &render(&mut other_fonts)));
    }

    #[test]
    fn mixed_svg_text_order_changes_raster_and_reference_fingerprints() {
        let parse = |content: &str| {
            crate::svg::parse_svg_document(&format!(
            r#"<svg width="120" height="36"><text id="label" x="4" y="28" font-size="22" font-family="monospace">{content}</text></svg>"#,
        )).unwrap()
        };
        let ordered = parse("A<tspan>B</tspan>C");
        let reordered = parse("AC<tspan>B</tspan>");
        assert_eq!(
            ordered.root.children[0].text,
            reordered.root.children[0].text
        );
        assert_eq!(
            ordered.root.children[0].children,
            reordered.root.children[0].children
        );
        let fingerprint = |doc: &SvgDocument| {
            let mut hash = DefaultHasher::new();
            assert!(hash_svg_node(&doc.root, &mut hash));
            hash.finish()
        };
        assert_ne!(fingerprint(&ordered), fingerprint(&reordered));
        let ids = |doc: &SvgDocument| {
            document_ids_fingerprint(&HashMap::from([("label".into(), &doc.root.children[0])]))
        };
        assert_ne!(ids(&ordered), ids(&reordered));
        let render = |doc: &SvgDocument| {
            rasterize(
                0,
                None,
                doc,
                120,
                36,
                (120.0, 36.0),
                Color::BLACK,
                Some(Color::BLACK),
                None,
                &crate::types::var_map::VarMap::new(),
                None,
                None,
                0,
                false,
            )
            .unwrap()
        };
        let first = render(&ordered);
        let second = render(&reordered);
        assert_ne!(first.as_slice(), second.as_slice());
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&first, &render(&ordered)));
    }

    #[test]
    fn svg_dom_hash_tracks_paint_properties() {
        let mut root = WebCore::new("svg");
        Arc::make_mut(&mut root.style).text.color = Color::rgb(12, 34, 56);
        let mut child = WebCore::new("path");
        Arc::make_mut(&mut child.style).text.color = Color::rgb(78, 90, 123);
        root.children.push(child);
        let original = dom_fingerprint(Some(&root));
        Arc::make_mut(&mut root.children[0].style).text.color = Color::rgb(1, 2, 3);
        assert_ne!(dom_fingerprint(Some(&root)), original);
        let recolored = dom_fingerprint(Some(&root));
        Arc::make_mut(&mut root.children[0].style).effects.opacity = 0.5;
        assert_ne!(dom_fingerprint(Some(&root)), recolored);
        let faded = dom_fingerprint(Some(&root));
        Arc::make_mut(&mut root.children[0].style).custom_props =
            Arc::new(crate::types::var_map::VarMap::from([("--accent".into(), "red".into())]));
        assert_ne!(dom_fingerprint(Some(&root)), faded);
        let variables = dom_fingerprint(Some(&root));
        Arc::make_mut(&mut root.children[0].style).rare_mut().svg_flood_color = Color::rgb(0,255,0);
        assert_ne!(dom_fingerprint(Some(&root)), variables);
        let flood = dom_fingerprint(Some(&root));
        Arc::make_mut(&mut root.children[0].style).rare_mut().svg_flood_opacity = 0.25;
        assert_ne!(dom_fingerprint(Some(&root)), flood);
        let opacity = dom_fingerprint(Some(&root));
        crate::css::apply_property(Arc::make_mut(&mut root.children[0].style),
            "stroke-dasharray", "2px 4%");
        assert_ne!(dom_fingerprint(Some(&root)), opacity);
        let dashed = dom_fingerprint(Some(&root));
        crate::css::apply_property(Arc::make_mut(&mut root.children[0].style),
            "stroke-dashoffset", "3px");
        assert_ne!(dom_fingerprint(Some(&root)), dashed);
    }

    /// Completeness: each property the SVG painter reads from a projected
    /// element (`svg::paint::DOM_PAINT_PROPERTIES`) changes the DOM key,
    /// so a page that changes only that property never reuses a stale raster.
    /// Wrapped `<text>` lines come from layout (they change with fonts and
    /// relayout, not with the tree), so they are part of the raster key.
    #[test]
    fn svg_raster_key_covers_wrapped_text_lines() {
        use crate::svg::tree::{SvgTextLine, SvgTextLines};
        let key = |doc: &SvgDocument| { let mut hash = DefaultHasher::new(); hash_svg_document(doc, &mut hash); hash.finish() };
        let mut doc = crate::svg::parse_svg_document("<svg><text x='0' y='20'>aa bb</text></svg>").unwrap();
        let plain = key(&doc);
        let lines = |split: &str| Arc::new(SvgTextLines { lines: split.split('|').enumerate()
            .map(|(index, text)| SvgTextLine { baseline: (index as f32 * 20.0).to_bits(),
                segments: vec![(7, text.into())], first_letter_segment: None })
            .collect(), initial_span_path: None });
        doc.text_lines = Arc::new(HashMap::from([(7, lines("aa bb"))]));
        let one_line = key(&doc);
        doc.text_lines = Arc::new(HashMap::from([(7, lines("aa|bb"))]));
        let two_lines = key(&doc);
        assert!(plain != one_line && one_line != two_lines && plain != two_lines);
    }

    #[test]
    fn svg_dom_key_covers_every_property_the_painter_reads() {
        let tree = |property: Option<(&str, &str)>| {
            let mut root = WebCore::new("svg");
            let mut child = WebCore::new("path");
            if let Some((name, value)) = property {
                crate::css::apply_property(Arc::make_mut(&mut child.style), name, value);
            }
            root.children.push(child);
            root
        };
        let baseline = dom_fingerprint(Some(&tree(None)));
        let missing: Vec<&str> = crate::svg::paint::DOM_PAINT_PROPERTIES.iter()
            .filter(|(name, value)| dom_fingerprint(Some(&tree(Some((name, value))))) == baseline)
            .map(|(name, _)| *name).collect();
        assert!(missing.is_empty(), "the SVG raster key ignores {missing:?}");
    }

    #[test]
    fn svg_dom_hash_tracks_whitespace_policy_and_cow_restoration() {
        use crate::types::{TextWrapMode, WhiteSpaceCollapse};
        let mut root = WebCore::new("svg");
        let mut text = WebCore::new("text");
        text.text = " A  B ".into();
        root.children.push(text);
        let original = Arc::clone(&root.children[0].style);
        let baseline = dom_fingerprint(Some(&root));
        let mut keys = vec![baseline];
        for collapse in [WhiteSpaceCollapse::Preserve, WhiteSpaceCollapse::PreserveBreaks,
            WhiteSpaceCollapse::PreserveSpaces, WhiteSpaceCollapse::BreakSpaces] {
            Arc::make_mut(&mut root.children[0].style).text.white_space.collapse = collapse;
            let key = dom_fingerprint(Some(&root));
            assert!(!keys.contains(&key), "{collapse:?} must invalidate retained SVG text");
            assert_eq!(key, dom_fingerprint(Some(&root)));
            keys.push(key);
        }
        assert_eq!(original.text.white_space.collapse, WhiteSpaceCollapse::Collapse);
        root.children[0].style = original;
        assert_eq!(dom_fingerprint(Some(&root)), baseline);
        // Wrapping is not consumed by the current unbounded SVG text painter.
        Arc::make_mut(&mut root.children[0].style).text.white_space.wrap_mode = TextWrapMode::Nowrap;
        assert_eq!(dom_fingerprint(Some(&root)), baseline);
    }

    #[test]
    fn svg_whitespace_cache_key_keeps_explicit_normal_ownership() {
        let inherited = ComputedStyle::default();
        let baseline = style_fingerprint(&inherited, 0);
        let mut explicit = inherited.clone();
        crate::css::apply_property(&mut explicit, "white-space", "normal");
        assert_eq!(explicit.text.white_space, inherited.text.white_space);
        assert_ne!(style_fingerprint(&explicit, 0), baseline,
            "explicit normal overrides legacy XML preservation despite equal CSS values");
        crate::css::apply_property(&mut explicit, "white-space", "inherit");
        assert_eq!(style_fingerprint(&explicit, 0), baseline);
    }

    #[test]
    fn svg_whitespace_mutation_repaints_and_restores_retained_pixels() {
        let document = crate::svg::parse_svg_document(
            "<svg width='160' height='40'><text x='8' y='28'> A   B </text></svg>").unwrap();
        let mut root = WebCore::new("svg");
        let mut text = WebCore::new("text");
        text.text = " A   B ".into();
        root.children.push(text);
        let props = crate::types::var_map::VarMap::new();
        let render = |dom: &WebCore| rasterize(0, None, &document, 160, 40,
            (160.0, 40.0), Color::BLACK, Some(Color::BLACK), None, &props,
            Some(dom), None, 0, false).unwrap();
        let normal_style = Arc::clone(&root.children[0].style);
        let normal = render(&root);
        assert!(normal.chunks_exact(4).any(|pixel| pixel[3] != 0));
        assert!(Arc::ptr_eq(&normal, &render(&root)));
        crate::css::apply_property(Arc::make_mut(&mut root.children[0].style),
            "white-space", "pre");
        let preserved = render(&root);
        assert!(!Arc::ptr_eq(&normal, &preserved));
        assert_ne!(normal.as_slice(), preserved.as_slice(),
            "a new key must also produce different character positions");
        assert!(Arc::ptr_eq(&preserved, &render(&root)));
        root.children[0].style = normal_style;
        assert!(Arc::ptr_eq(&normal, &render(&root)));
        assert_eq!(document.root.children[0].text, " A   B ",
            "normalization must not rewrite authored SVG text");
    }

    #[test]
    fn static_svg_raster_reuses_pixels_but_color_changes_key() {
        let doc = crate::svg::parse_svg_document(
            r#"<svg width="8" height="8"><rect width="8" height="8" fill="currentColor"/></svg>"#,
        )
        .unwrap();
        let props = crate::types::var_map::VarMap::new();
        let render = |color| {
            rasterize(
                0,
                None,
                &doc,
                8,
                8,
                (8.0, 8.0),
                color,
                Some(Color::BLACK),
                None,
                &props,
                None,
                None,
                0,
                false,
            )
            .unwrap()
        };
        let red = render(Color::rgb(255, 0, 0));
        assert!(Arc::ptr_eq(&red, &render(Color::rgb(255, 0, 0))));
        let blue = render(Color::rgb(0, 0, 255));
        assert!(!Arc::ptr_eq(&red, &blue));
        assert_ne!(red.as_slice(), blue.as_slice());
    }

    #[test]
    fn svg_dom_filter_color_key_tracks_cow_and_equal_computed_values() {
        let mut root = WebCore::new("svg");
        let mut primitive = WebCore::new("fecomponenttransfer");
        primitive.style = Arc::clone(&root.style);
        root.children.push(primitive);
        let baseline = dom_fingerprint(Some(&root));
        let retained = Arc::clone(&root.children[0].style);
        let mut keys = vec![baseline];
        for value in ["sRGB", "auto"] {
            crate::css::apply_property(Arc::make_mut(&mut root.children[0].style),
                "color-interpolation-filters", value);
            let key = dom_fingerprint(Some(&root));
            assert!(!keys.contains(&key), "{value} must change the computed paint key");
            assert_eq!(key, dom_fingerprint(Some(&root)));
            keys.push(key);
        }
        assert_eq!(retained.rare().svg_filter_color_interpolation,
            crate::types::SvgFilterColorInterpolation::LinearRgb);
        assert!(!Arc::ptr_eq(&retained, &root.children[0].style));
        crate::css::apply_property(Arc::make_mut(&mut root.children[0].style),
            "color-interpolation-filters", "linearRGB");
        assert_eq!(baseline, dom_fingerprint(Some(&root)),
            "equal computed paint values must retain equal raster keys");
    }

    #[test]
    fn static_svg_raster_tracks_inherited_filter_space_without_source_changes() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<!doctype html><style>body{margin:0;background:white}</style><main id='host'><svg id='canvas' width='16' height='16'><defs><filter id='f'><feComponentTransfer id='primitive'><feFuncR type='linear' slope='.5'/><feFuncG type='linear' slope='.5'/><feFuncB type='linear' slope='.5'/></feComponentTransfer></filter></defs><rect width='16' height='16' fill='white' filter='url(#f)'/></svg></main>",
            32.0, 32.0);
        let host = doc.get_element_by_id("host").unwrap();
        let svg = doc.get_element_by_id("canvas").unwrap();
        let primitive = doc.get_element_by_id("primitive").unwrap();
        let source = crate::svg::source::build_inline_svg_source_from_node(
            doc.get_box_by_id(svg).unwrap()).markup;
        let mut pixels = tiny_skia::Pixmap::new(32, 32).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        assert_eq!(pixels.pixel(8, 8).unwrap().red(), 188);
        for (value, canonical, expected) in [("sRGB", "srgb", 128), ("linearRGB", "linearrgb", 188),
            ("sRGB", "srgb", 128), ("auto", "auto", 188)] {
            doc.set_style_property(host, "color-interpolation-filters", value);
            renderer.layout_engine().layout(&mut doc, 32.0);
            renderer.invalidate_display_list();
            assert_eq!(doc.computed_style_property_current(primitive, "color-interpolation-filters"), canonical);
            assert_eq!(source, crate::svg::source::build_inline_svg_source_from_node(
                doc.get_box_by_id(svg).unwrap()).markup);
            renderer.render(&mut doc, &mut pixels, 1.0);
            let pixel = pixels.pixel(8, 8).unwrap();
            assert_eq!([pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()],
                [expected, expected, expected, u8::MAX], "{value}");
            renderer.render(&mut doc, &mut pixels, 1.0);
            assert_eq!(pixels.pixel(8, 8).unwrap(), pixel);
        }
    }

    #[test]
    fn animated_svg_raster_is_not_retained() {
        let doc = crate::svg::parse_svg_document(
            r#"<svg width="8" height="8"><rect width="8" height="8"><animate attributeName="x" from="0" to="2" dur="1s"/></rect></svg>"#,
        )
        .unwrap();
        let render = || {
            rasterize(
                0,
                None,
                &doc,
                8,
                8,
                (8.0, 8.0),
                Color::BLACK,
                Some(Color::BLACK),
                None,
                &crate::types::var_map::VarMap::new(),
                None,
                None,
                0,
                false,
            )
            .unwrap()
        };
        assert!(!Arc::ptr_eq(&render(), &render()));
    }

    #[test]
    fn static_svg_text_raster_is_retained() {
        let doc = crate::svg::parse_svg_document(
            r#"<svg width="40" height="20"><text x="2" y="15">Hello</text></svg>"#,
        )
        .unwrap();
        let render = || {
            rasterize(
                0,
                None,
                &doc,
                40,
                20,
                (40.0, 20.0),
                Color::BLACK,
                Some(Color::BLACK),
                None,
                &crate::types::var_map::VarMap::new(),
                None,
                None,
                0,
                false,
            )
            .unwrap()
        };
        assert!(Arc::ptr_eq(&render(), &render()));
    }
}
