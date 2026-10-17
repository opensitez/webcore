use super::Constraints;
use crate::layout::text::resolve_bidi_line;
use crate::layout::{
    FloatContext, FloatSide, LayoutEngine, ResolvedBox, clear_layout_subtree,
    is_layout_inert_svg_node, layout_positioned,
};
use crate::types::*;
use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Stretch, Style as CTextStyle, Weight};

#[path = "vertical.rs"]
mod vertical;
pub(super) use vertical::intrinsic_physical_width as vertical_intrinsic_physical_width;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FontCacheScope {
    database: usize,
    faces: usize,
    revision: u64,
    reset_revision: u64,
    metric_revision: u64,
    css_faces: u64,
    environment: u64,
}

#[cfg(not(test))]
static FONT_CACHE_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const MAX_MEASURED_FONT_FEATURES: usize = 256;

thread_local! {
    #[cfg(test)]
    static FONT_CACHE_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FONT_CACHE_RESET_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FONT_METRIC_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub(crate) fn font_cache_scope(fs: &cosmic_text::FontSystem) -> FontCacheScope {
    use std::hash::{Hash, Hasher};
    let mut environment = std::collections::hash_map::DefaultHasher::new();
    fs.locale().hash(&mut environment);
    for family in [
        Family::Serif,
        Family::SansSerif,
        Family::Monospace,
        Family::Cursive,
        Family::Fantasy,
    ] {
        fs.db().family_name(&family).hash(&mut environment);
    }
    FontCacheScope {
        database: fs.db() as *const fontdb::Database as usize,
        faces: fs.db().len(),
        #[cfg(not(test))]
        revision: FONT_CACHE_REVISION.load(std::sync::atomic::Ordering::Relaxed),
        #[cfg(test)]
        revision: FONT_CACHE_REVISION.with(|revision| revision.get()),
        reset_revision: FONT_CACHE_RESET_REVISION.with(|revision| revision.get()),
        metric_revision: FONT_METRIC_REVISION.with(|revision| revision.get()),
        css_faces: crate::fonts::css_face_revision(),
        environment: environment.finish(),
    }
}

/// Paint depends on font contents, not lookup-cache housekeeping in another renderer.
pub(crate) fn font_paint_cache_scope(fs: &cosmic_text::FontSystem) -> FontCacheScope {
    let mut scope = font_cache_scope(fs);
    scope.reset_revision = 0;
    scope
}

#[cfg(test)]
pub(crate) fn cache_test_font_system(icons: bool) -> cosmic_text::FontSystem {
    let bytes = if icons {
        crate::woff::decode(include_bytes!(
            "../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2"
        ))
        .unwrap()
    } else {
        webmedia::font::eot::decode_for_page(
            include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot"),
            "https://example.test/",
        )
        .unwrap()
    };
    let mut source = fontdb::Database::new();
    source.load_font_data(bytes);
    let mut face = source.faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![(
        "Rune Cache Fixture".into(),
        fontdb::Language::English_UnitedStates,
    )];
    let mut database = fontdb::Database::new();
    database.push_face_info(face);
    cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database)
}

#[cfg(test)]
#[test]
fn ordinary_space_measurement_uses_its_shaped_advance() {
    let mut fonts = cache_test_font_system(false);
    let attrs = Attrs::new().family(Family::Name("Rune Cache Fixture"));
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(16.0, 20.0));
    buffer.set_text(&mut fonts, " ", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts, false);
    let advance = buffer.layout_runs().flat_map(|run| run.glyphs.iter())
        .map(|glyph| glyph.w).sum::<f32>();
    assert!(advance > 0.0, "fixture must contain a measurable ordinary space");
    let measured = measure_text_width_fs_attrs(
        &mut fonts, " ", 16.0, Weight::NORMAL, CTextStyle::Normal,
        1.0, "Rune Cache Fixture", Stretch::Normal,
    );
    assert!((measured - advance).abs() < 0.01, "space {measured} != glyph advance {advance}");
}

#[cfg(test)]
#[test]
fn measured_width_cache_separates_equal_face_count_databases() {
    let mut first = cache_test_font_system(true);
    let mut second = cache_test_font_system(false);
    let mut reference = cache_test_font_system(false);
    assert_eq!(first.db().len(), second.db().len());
    let measure = |fonts: &mut cosmic_text::FontSystem| {
        measure_text_width_fs_attrs(
            fonts,
            "WWii 123",
            20.0,
            Weight::NORMAL,
            CTextStyle::Normal,
            1.0,
            "Rune Cache Fixture",
            Stretch::Normal,
        )
    };
    let expected = measure(&mut reference);
    let other = measure(&mut first);
    assert_ne!(other, expected, "fixtures must have different advances");
    assert_eq!(measure(&mut second), expected);
    assert_eq!(measure(&mut first), other);
}

#[cfg(test)]
#[test]
fn measured_width_cache_rechecks_explicit_font_revision() {
    let mut fonts = cache_test_font_system(false);
    let measure = |fonts: &mut cosmic_text::FontSystem| {
        measure_text_width_fs_attrs(
            fonts,
            "WWii 123",
            20.0,
            Weight::NORMAL,
            CTextStyle::Normal,
            1.0,
            "Rune Cache Fixture",
            Stretch::Normal,
        )
    };
    let expected = measure(&mut fonts);
    MEASURED_TEXT_WIDTHS.with(|cache| {
        for width in cache.borrow_mut().1.values_mut() {
            *width = -1.0;
        }
    });
    let before = font_cache_scope(&fonts);
    clear_font_family_caches();
    assert_ne!(before, font_cache_scope(&fonts));
    assert_eq!(measure(&mut fonts), expected);
}

#[cfg(test)]
#[test]
#[ignore = "explicit process-wide font invalidation assertions: run this test alone"]
fn font_cache_reset_preserves_paint_scope_but_invalidates_shaping() {
    let fonts = cache_test_font_system(false);
    let shaping = font_cache_scope(&fonts);
    let paint = font_paint_cache_scope(&fonts);
    reset_font_family_caches();
    assert_ne!(shaping, font_cache_scope(&fonts));
    assert_eq!(paint, font_paint_cache_scope(&fonts));
    std::thread::spawn(reset_font_family_caches).join().unwrap();
    assert_eq!(paint, font_paint_cache_scope(&fonts));
    clear_font_family_caches();
    assert_ne!(paint, font_paint_cache_scope(&fonts));
}

#[cfg(test)]
#[test]
#[ignore = "explicit process-wide font invalidation assertions: run this test alone"]
fn font_paint_scope_tracks_effective_metric_override_changes() {
    let fonts = cache_test_font_system(false);
    let family = "Rune Revision Fixture";
    let before = font_paint_cache_scope(&fonts);
    set_font_metric_override(family, FontMetricOverride::default());
    assert_eq!(before, font_paint_cache_scope(&fonts));
    let metrics = FontMetricOverride {
        size_adjust: Some(1.25),
        ..Default::default()
    };
    set_font_metric_override(family, metrics);
    let changed = font_paint_cache_scope(&fonts);
    assert_ne!(before, changed);
    set_font_metric_override(family, metrics);
    assert_eq!(changed, font_paint_cache_scope(&fonts));
    set_font_metric_override(family, FontMetricOverride::default());
    assert_ne!(changed, font_paint_cache_scope(&fonts));
}

#[cfg(test)]
#[test]
fn font_cache_scope_tracks_generic_mapping_without_face_count_change() {
    let mut fonts = cache_test_font_system(false);
    let before = font_cache_scope(&fonts);
    let faces = fonts.db().len();
    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
    assert_eq!(fonts.db().len(), faces);
    assert_ne!(font_cache_scope(&fonts), before);
}

thread_local! {
    static MEASURED_TEXT_WIDTHS: std::cell::RefCell<(Option<InlineShapingScope>, std::collections::HashMap<MeasuredTextKey, f32>)> =
        std::cell::RefCell::new((None, std::collections::HashMap::new()));
    static INLINE_SHAPES: std::cell::RefCell<InlineShapeCache> = Default::default();
    static INLINE_FONT_RESOURCES: std::cell::RefCell<std::collections::VecDeque<(usize, u64)>> = Default::default();
    static INLINE_SHAPING_PASS: std::cell::Cell<Option<ActiveInlineShapingPass>> = const { std::cell::Cell::new(None) };
    static INLINE_SHAPING_PASS_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

type InlineShapingScope = (FontCacheScope, u64);

#[derive(Clone, Copy)]
struct ActiveInlineShapingPass {
    id: u64,
    fonts: usize,
    resources: u64,
}

/// Hold only across callback-free layout/recording with no authored font-resource mutations.
/// Nested passes discard the outer snapshot; dropping never restores it.
#[must_use]
pub(crate) struct InlineShapingPass {
    id: u64,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

fn clear_inline_pass_metadata() {
    CANONICAL_FAMILIES.with(|cache| *cache.borrow_mut() = CanonicalFamilyCache::default());
    FACE_COVERAGE.with(|cache| *cache.borrow_mut() = FaceCoverageCache::default());
}

fn clear_inline_shape_results() {
    clear_inline_pass_metadata();
    INLINE_SHAPES.with(|cell| {
        let mut cache = cell.borrow_mut();
        cache.entries.clear();
        cache.bytes = 0;
        cache.scope = None;
    });
    MEASURED_TEXT_WIDTHS.with(|cell| {
        let mut cache = cell.borrow_mut();
        cache.1.clear();
        cache.0 = None;
    });
}

pub(crate) fn begin_inline_shaping_pass(fs: &cosmic_text::FontSystem) -> InlineShapingPass {
    if INLINE_SHAPING_PASS.with(|pass| pass.replace(None)).is_some() {
        clear_inline_shape_results();
    } else {
        clear_inline_pass_metadata();
    }
    // Width-independent results may cross passes, but never the full resource
    // check. This also rejects entries preceding lazy file-face promotion.
    let scope = inline_shaping_scope(fs);
    INLINE_SHAPES.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.scope != Some(scope) {
            *cache = InlineShapeCache::default();
        }
    });
    MEASURED_TEXT_WIDTHS.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.0 != Some(scope) {
            cache.0 = None;
            cache.1.clear();
        }
    });
    let resources = scope.1;
    let id = INLINE_SHAPING_PASS_ID.with(|next| {
        let id = next.get().checked_add(1).expect("inline shaping pass identity overflow");
        next.set(id);
        id
    });
    INLINE_SHAPING_PASS.with(|pass| pass.set(Some(ActiveInlineShapingPass {
        id, fonts: fs as *const cosmic_text::FontSystem as usize, resources,
    })));
    InlineShapingPass { id, _thread: std::marker::PhantomData }
}

impl Drop for InlineShapingPass {
    fn drop(&mut self) {
        let removed = INLINE_SHAPING_PASS.with(|pass| {
            if pass.get().is_some_and(|active| active.id == self.id) {
                pass.set(None);
                true
            } else {
                false
            }
        });
        if removed {
            if std::thread::panicking() {
                clear_inline_shape_results();
            } else {
                // Pass-local face metadata cannot outlive its snapshot. Result
                // caches validate their complete scope before every reuse.
                clear_inline_pass_metadata();
            }
        }
    }
}

fn scan_inline_font_resources(fs: &cosmic_text::FontSystem) -> u64 {
    #[cfg(test)]
    INLINE_RESOURCE_SCANS.with(|scans| scans.set(scans.get() + 1));
    webcanvas::fonts::font_resource_signature(fs)
}

#[cfg(test)]
pub(crate) fn inline_resource_scans_for_test() -> usize {
    INLINE_RESOURCE_SCANS.with(|scans| scans.get())
}

fn inline_shaping_scope(fs: &cosmic_text::FontSystem) -> InlineShapingScope {
    if let Some(active) = INLINE_SHAPING_PASS.with(|pass| pass.get())
        && active.fonts == fs as *const cosmic_text::FontSystem as usize
    {
        return (font_cache_scope(fs), active.resources);
    }
    let resources = scan_inline_font_resources(fs);
    let database = fs.db() as *const fontdb::Database as usize;
    let changed = INLINE_FONT_RESOURCES.with(|cell| {
        let mut owners = cell.borrow_mut();
        let previous = owners.iter().position(|(owner, _)| *owner == database)
            .and_then(|index| owners.remove(index));
        let changed = previous.is_none_or(|(_, signature)| signature != resources);
        if owners.len() >= 16 { owners.pop_front(); }
        owners.push_back((database, resources));
        changed
    });
    if changed {
        // Unknown owners and same-count replacements invalidate auxiliary lookups too.
        reset_font_family_caches();
    }
    (font_cache_scope(fs), resources)
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct MeasuredTextKey {
    text: String,
    font_px: u32,
    weight: Weight,
    style: CTextStyle,
    scale: u32,
    family: String,
    stretch: Stretch,
    size_adjust: u32,
    features: Option<cosmic_text::FontFeatures>,
}

#[derive(PartialEq, Eq, Hash)]
struct InlineShapeKey {
    text: String,
    family: String,
    attrs: cosmic_text::AttrsOwned,
    metrics: [u32; 2],
    synthesis: webcanvas::fonts::FontSynthesis,
}

struct InlineShapedRun {
    glyphs: Vec<cosmic_text::LayoutGlyph>,
    width: f32,
    rtl: bool,
}

#[derive(Default)]
struct InlineShapeCache {
    scope: Option<InlineShapingScope>,
    entries: std::collections::HashMap<InlineShapeKey, std::rc::Rc<Vec<InlineShapedRun>>>,
    bytes: usize,
}

#[cfg(test)]
#[test]
fn inline_synthesis_policy_cache_is_typed_and_preserves_shaped_advances() {
    let mut fonts = cache_test_font_system(false);
    let scope = inline_shaping_scope(&fonts);
    let family = "Rune Cache Fixture";
    let attrs = Attrs::new().family(Family::Name(family))
        .weight(Weight::BOLD).style(CTextStyle::Oblique).metadata(19);
    let metrics = Metrics::new(20.0, 24.0);
    let permitted = webcanvas::fonts::FontSynthesis::default();
    let denied = webcanvas::fonts::FontSynthesis { weight: false,
        style: webcanvas::fonts::FontSynthesisStyle::None, ..permitted };
    let first = cached_inline_shape_with_synthesis(&mut fonts, scope,
        "AB office", family, &attrs, metrics, permitted);
    let disabled = cached_inline_shape_with_synthesis(&mut fonts, scope,
        "AB office", family, &attrs, metrics, denied);
    let restored = cached_inline_shape_with_synthesis(&mut fonts, scope,
        "AB office", family, &attrs, metrics, permitted);
    assert!(!std::rc::Rc::ptr_eq(&first, &disabled));
    assert!(std::rc::Rc::ptr_eq(&first, &restored));
    let signature = |runs: &[InlineShapedRun]| runs.iter().flat_map(|run| run.glyphs.iter())
        .map(|glyph| (glyph.font_id, glyph.glyph_id, glyph.font_weight,
            glyph.x.to_bits(), glyph.w.to_bits(), glyph.metadata, glyph.cache_key_flags))
        .collect::<Vec<_>>();
    assert!(!first.is_empty());
    assert_eq!(signature(&first), signature(&disabled),
        "raster synthesis changes neither advances nor encoded metadata/flags");
}

#[cfg(test)]
#[test]
fn automatic_missing_glyph_fallback_resolves_its_own_synthesis_policy() {
    std::thread::spawn(|| {
        let mut fonts = cache_test_font_system(true);
        let icon_id = fonts.db().faces().next().unwrap().id;
        let icon = fonts.db().with_face_data(icon_id, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize).unwrap();
            (0xe000..=0xf8ff).filter_map(char::from_u32)
                .find(|&ch| font.charmap().map(ch) != 0).unwrap()
        }).unwrap();
        let latin = cache_test_font_system(false);
        let mut face = latin.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![("Latin Fallback".into(), fontdb::Language::English_UnitedStates)];
        let latin_id = fonts.db_mut().push_face_info(face);
        fonts.db_mut().set_sans_serif_family("Latin Fallback");
        fonts.db_mut().set_serif_family("Latin Fallback");
        crate::fonts::record_css_face(&mut fonts, icon_id, &crate::css::FontFaceDecl {
            family: "Rune Cache Fixture".into(), weight: Some("700".into()),
            style: Some("italic".into()), ..Default::default() });
        let attrs = Attrs::new().family(Family::Name("Rune Cache Fixture"))
            .weight(Weight::BOLD).style(CTextStyle::Italic);
        let policy = webcanvas::fonts::FontSynthesis::default();
        let text = format!("{icon}x");
        let spans = resolved_css_font_spans(&mut fonts, &text, "Rune Cache Fixture", &attrs, policy);
        assert!(spans.iter().any(|span| span.resolved.as_ref().is_some_and(|face|
            face.physical_face_id == icon_id && face.raster_options == Default::default())));
        assert!(spans.iter().any(|span| span.resolved.is_none()));
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(20.0, 24.0));
        buffer.set_rich_text(&mut fonts, spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
            &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let keys: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter())
            .map(|glyph| glyph.physical((0.0, 0.0), 1.0).cache_key).collect();
        assert!(keys.iter().any(|key| key.font_id == latin_id),
            "the Latin character must actually shape through a different fallback font");
        for key in keys.iter().filter(|key| key.font_id == latin_id) {
            assert_eq!(resolve_shaped_glyph_synthesis(&mut fonts, *key, &spans,
                attrs.weight, attrs.style, policy), webcanvas::fonts::GlyphRasterOptions {
                    synthetic_bold: true, synthetic_italic: true,
                }, "the fallback cannot reuse the selected icon's descriptor capability");
        }
    }).join().unwrap();
}

#[cfg(test)]
thread_local! {
    // [buffer/rich-text shapes, cache hits]; bypass leaves the original work intact.
    static INLINE_SHAPE_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static INLINE_SHAPE_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static INLINE_RESOURCE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INLINE_CARET_SPACING_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // [source normalization visits, extra normalized-text counting visits].
    static INLINE_CARET_SPACING_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static CARET_SCRATCH_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CARET_SCRATCH_RECORDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Segments, normalized-text backing growths, source-offset backing growths.
    static CARET_SCRATCH_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    static CARET_SCRATCH_SEGMENTS: std::cell::RefCell<Vec<(String, Vec<usize>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(super) fn take_inline_shape_work_for_test() -> [usize; 3] {
    let [shapes, hits] = INLINE_SHAPE_WORK.with(|work| work.replace([0; 2]));
    [shapes, hits, INLINE_RESOURCE_SCANS.with(|scans| scans.replace(0))]
}

fn cached_inline_shape(
    fs: &mut cosmic_text::FontSystem,
    scope: InlineShapingScope,
    text: &str,
    family: &str,
    attrs: &Attrs<'_>,
    metrics: Metrics,
) -> std::rc::Rc<Vec<InlineShapedRun>> {
    cached_inline_shape_with_synthesis(fs, scope, text, family, attrs, metrics,
        webcanvas::fonts::FontSynthesis::default())
}

fn cached_inline_shape_with_synthesis(
    fs: &mut cosmic_text::FontSystem,
    scope: InlineShapingScope,
    text: &str,
    family: &str,
    attrs: &Attrs<'_>,
    metrics: Metrics,
    synthesis: webcanvas::fonts::FontSynthesis,
) -> std::rc::Rc<Vec<InlineShapedRun>> {
    const MAX_BYTES: usize = 8 * 1024 * 1024;
    const MAX_ENTRIES: usize = 2048;
    let cacheable = text.len() <= 16 * 1024 && family.len() <= 4096;
    #[cfg(test)]
    let cacheable = cacheable && !INLINE_SHAPE_BASELINE.with(|baseline| baseline.get());
    let key = cacheable.then(|| InlineShapeKey {
        text: text.into(), family: family.into(),
        attrs: cosmic_text::AttrsOwned::new(attrs),
        metrics: [metrics.font_size.to_bits(), metrics.line_height.to_bits()],
        synthesis,
    });
    if let Some(key) = &key {
        let cached = INLINE_SHAPES.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.scope != Some(scope) {
                cache.entries.clear();
                cache.bytes = 0;
                cache.scope = Some(scope);
            }
            cache.entries.get(key).cloned()
        });
        if let Some(cached) = cached {
            #[cfg(test)]
            INLINE_SHAPE_WORK.with(|work| { let mut value = work.get(); value[1] += 1; work.set(value); });
            return cached;
        }
    }
    let _hot = super::perf::node_span("inline-shape-miss", 0);
    #[cfg(test)]
    INLINE_SHAPE_WORK.with(|work| { let mut value = work.get(); value[0] += 1; work.set(value); });
    let mut buffer = {
        let _hot = super::perf::node_span("inline-shape-buffer-init", 0);
        Buffer::new(fs, metrics)
    };
    let spans = {
        let _hot = super::perf::node_span("inline-shape-css-spans", 0);
        resolved_css_font_spans(fs, text, family, attrs, synthesis)
    };
    let _shape_hot = super::perf::node_span("inline-shape-buffer-work", 0);
    for span in &spans {
        crate::fonts::prepare_variable_weight(fs, &span.attrs.as_attrs());
    }
    buffer.set_rich_text(fs, spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
        attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);
    drop(_shape_hot);
    let result: std::rc::Rc<Vec<InlineShapedRun>> = std::rc::Rc::new(buffer.layout_runs()
        .map(|run| InlineShapedRun { glyphs: run.glyphs.to_vec(), width: run.line_w, rtl: run.rtl })
        .collect());
    if let Some(key) = key {
        let family_bytes = match key.attrs.family_owned.as_family() {
            Family::Name(name) => name.len(), _ => 0,
        };
        let bytes = key.text.capacity() + key.family.capacity() + family_bytes
            + std::mem::size_of::<InlineShapeKey>()
            + result.capacity() * std::mem::size_of::<InlineShapedRun>()
            + result.iter().map(|run| run.glyphs.capacity() * std::mem::size_of::<cosmic_text::LayoutGlyph>()).sum::<usize>();
        if bytes <= MAX_BYTES / 4 {
            INLINE_SHAPES.with(|cell| {
                let mut cache = cell.borrow_mut();
                if cache.entries.len() >= MAX_ENTRIES || cache.bytes + bytes > MAX_BYTES {
                    cache.entries.clear();
                    cache.bytes = 0;
                }
                cache.bytes += bytes;
                cache.entries.insert(key, result.clone());
            });
        }
    }
    result
}

fn content_box_height_clamps(
    engine: &LayoutEngine,
    style: &ComputedStyle,
    rbox: &ResolvedBox,
    font_px: f32,
    root_font_px: f32,
) -> (f32, f32) {
    let bb_extra = if style.box_sizing == BoxSizing::BorderBox {
        rbox.padding_top + rbox.padding_bottom + rbox.border_top + rbox.border_bottom
    } else {
        0.0
    };
    let min_h = if style.min_height.is_auto() {
        0.0
    } else {
        (engine.res_len(&style.min_height, font_px, 0.0, root_font_px) - bb_extra).max(0.0)
    };
    let max_h = if style.max_height.is_none() || style.max_height.is_auto() {
        f32::MAX
    } else {
        let v = engine.res_len(&style.max_height, font_px, 0.0, root_font_px);
        if v == 0.0 && matches!(style.max_height, CssLength::Percent(_)) {
            f32::MAX
        } else {
            (v - bb_extra).max(0.0)
        }
    };
    (min_h, max_h)
}

/// Empty editing hosts need a caret line; ordinary empty boxes do not.
pub(super) fn is_empty_editing_host(node: &WebCore) -> bool {
    node.text.is_empty() && node.effective_children().is_empty()
        && crate::html::forms::content_editable_override(&node.attributes) == Some(true)
}

/// Lay out a box whose children are inline-level (text runs, inline-block).
/// Returns total outer height of the box.
/// `float_ctx` is the float context from the containing block (may be None).
pub fn layout_inline_block(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    parent_float_ctx: Option<&mut FloatContext>,
) -> f32 {
    let split_inline_flow = has_split_inline_flow(node);
    layout_inline_block_with_split_flow(engine, node, rbox, c, parent_float_ctx, split_inline_flow)
}

pub(super) fn layout_inline_block_with_split_flow(
    engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
    mut parent_float_ctx: Option<&mut FloatContext>, split_inline_flow: bool,
) -> f32 {
    if !split_inline_flow && vertical::supports(node) {
        return vertical::layout(engine, node, rbox, c);
    }
    node.layout.set_inline_flow_geometry(None);
    let measure = super::needs_auto_scrollbar_measurement(engine, node);
    let height = layout_inline_pass(engine, node, rbox, c, parent_float_ctx.as_deref_mut(), false, split_inline_flow, None);
    if measure && node.layout.scroll_height > node.layout.content_rect.h + 0.5 {
        layout_inline_pass(engine, node, rbox, c, parent_float_ctx, true, split_inline_flow, None)
    } else {
        height
    }
}

fn layout_inline_pass(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    parent_float_ctx: Option<&mut FloatContext>,
    auto_scrollbar_present: bool,
    split_inline_flow: bool,
    sizing_style: Option<&ComputedStyle>,
) -> f32 {
    let physical_style = node.style.clone();
    let sizing_style = sizing_style.unwrap_or(&physical_style);
    node.layout.client_rect_publication = None;
    let mut containing_w = c.available_width;
    let mut x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    // BFC roots contain their own floats; normal-flow inline content shares
    // its parent's float context so floats can affect later siblings.
    let mut fc_owned = FloatContext::default();
    let establishes_own_float_context = c.force_independent_formatting_context
        || crate::layout::block::establishes_bfc(&node.style);
    if establishes_own_float_context && node.style.float == Float::None
        && rbox.content_width.is_none() && let Some(context) = parent_float_ctx.as_ref()
    {
        (x, containing_w) = crate::layout::block::bfc_float_band(context, rbox, c);
    }
    let has_parent_fc = parent_float_ctx.is_some() && !establishes_own_float_context;
    let mut float_ctx: Option<&mut FloatContext> = if establishes_own_float_context {
        Some(&mut fc_owned)
    } else if let Some(fc) = parent_float_ctx {
        Some(fc)
    } else {
        Some(&mut fc_owned)
    };

    let raw_w = match rbox.content_width {
        Some(w) => w,
        None => (containing_w - rbox.h_space()).max(0.0),
    };
    // CSS Sizing §5 — the intrinsic keywords, resolved here because this is
    // where the node is in hand. See the same branch in `block.rs`: they read
    // as `auto` to every caller that cannot measure content, so a
    // `width: min-content` box otherwise filled its containing block.
    // Only when nothing definite was resolved: a forced size — the main size
    // flex hands its items — outranks the item's own intrinsic keyword.
    let raw_w = match sizing_style
        .width
        .intrinsic()
        .filter(|_| rbox.content_width.is_none())
    {
        Some(kind) => {
            engine.intrinsic_width(&kind, node, raw_w, font_px, root_font_px, containing_w)
        }
        None => raw_w,
    };

    // Apply min/max-width, converting from border-box to content-box when needed.
    // CSS: with box-sizing:border-box, min/max-width refer to the border box, not the content box.
    let bb_extra = if sizing_style.box_sizing == crate::types::BoxSizing::BorderBox {
        rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
    } else {
        0.0
    };
    // An intrinsic keyword on min-/max-width names a CONTENT size, so it is
    // measured, not resolved, and `box_sizing` has nothing to convert. Same
    // rule as `block.rs`.
    let avail_w = (containing_w - rbox.h_space()).max(0.0);
    let min_w = match engine.res_len_sizing(
        &sizing_style.min_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None => {
            let v = engine.res_len(&sizing_style.min_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = match engine.res_len_sizing(
        &sizing_style.max_width,
        node,
        avail_w,
        font_px,
        containing_w,
        root_font_px,
    ) {
        Some(v) => v,
        None if sizing_style.max_width.is_none() || sizing_style.max_width.is_auto() => f32::MAX,
        None => {
            let v = engine.res_len(&sizing_style.max_width, font_px, containing_w, root_font_px);
            (v - bb_extra).max(0.0)
        }
    };
    let max_w = max_w.max(min_w);
    let content_w = raw_w.max(min_w).min(max_w);
    let ratio_content_minimum = rbox.ratio_has_content_height_minimum(node);
    let mut resolved_box = *rbox;
    if node.used_display() != Display::Inline {
        let (min_h, max_h) = engine.resolved_content_height_limits(
            sizing_style, rbox, c.available_height, font_px, root_font_px,
        );
        resolved_box.content_height = rbox.preferred_content_height(sizing_style, content_w)
            .map(|height| height.clamp(min_h, max_h));
    }
    let rbox = &resolved_box;
    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);

    // Auto margin centering (CSS 2.1 §10.3.3)
    // Applies only to block-level non-replaced elements in normal flow.
    // For inline-block and inline elements, auto margins evaluate to 0 (CSS 2.1 §10.3.10).
    let margin_left;
    let margin_right;
    let left_is_auto = sizing_style.margin_left.is_auto();
    let right_is_auto = sizing_style.margin_right.is_auto();
    let is_block_box = node.style.is_block_level()
        && !matches!(
            node.used_display(),
            Display::InlineBlock | Display::Inline | Display::InlineFlex | Display::InlineGrid
        );
    if !matches!(node.style.float, Float::None) {
        margin_left = if left_is_auto { 0.0 } else { rbox.margin_left };
        margin_right = if right_is_auto {
            0.0
        } else {
            rbox.margin_right
        };
    } else if is_block_box && (left_is_auto || right_is_auto) {
        let non_margin_space = rbox.border_left
            + rbox.padding_left
            + content_w
            + rbox.padding_right
            + rbox.border_right;
        let available = (containing_w - non_margin_space).max(0.0);
        // An auto width can still leave space after max-width clamping.
        if sizing_style.width.is_auto() && available == 0.0 {
            margin_left = rbox.margin_left;
            margin_right = rbox.margin_right;
        } else if left_is_auto && right_is_auto {
            margin_left = (available / 2.0).floor();
            margin_right = available - margin_left;
        } else if left_is_auto {
            margin_left = available - rbox.margin_right;
            margin_right = rbox.margin_right;
        } else {
            margin_left = rbox.margin_left;
            margin_right = available - rbox.margin_left;
        }
    } else {
        margin_left = rbox.margin_left;
        margin_right = rbox.margin_right;
    }

    let box_content_x = x + margin_left + rbox.border_left + rbox.padding_left;
    let box_content_w = content_w;
    let (left_gutter, right_gutter) = super::vertical_scrollbar_gutters(engine, node, auto_scrollbar_present);
    let content_w = (box_content_w - left_gutter - right_gutter).max(0.0);
    let content_x = box_content_x + left_gutter;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;

    // Set float context origin now that content_y is known
    if let Some(ref mut fc) = float_ctx {
        if establishes_own_float_context || (fc.origin_y == 0.0 && fc.floats.is_empty()) {
            fc.origin_x = content_x;
            fc.origin_y = content_y;
        }
    }

    // ── 0. Pre-layout atomic inline-block and float children so sizes are known ──
    //    Mirrors C++ LayoutInlines(): LayoutBox(*run.atomicBox, …) before line-breaking
    //    Also recurse into inline children to pre-layout nested inline-blocks (e.g.
    //    <input type="radio"> inside a <label>).
    let avail_h = if node.used_display() == Display::Inline || node.tag == "anonymous-block" {
        // Ordinary inline wrappers do not establish a new height containing block.
        c.available_height
    } else {
        rbox.content_height
    };
    prelayout_nested_inline_blocks(engine, node, content_w, avail_h, font_px, root_font_px);

    // The recursive pass already visits ordinary Contents wrappers with these
    // same inputs. Host callbacks can invalidate prepared resources mid-pass.
    let reuse_contents = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let reuse_contents = reuse_contents && !CONTENTS_PREPARATION_BASELINE.with(|flag| flag.get());

    let children = node.effective_children_mut();
    for ci in 0..children.len() {
        if matches!(children[ci].used_display(), Display::Contents) {
            if !reuse_contents
                || matches!(children[ci].style.position, Position::Absolute | Position::Fixed)
                || children[ci].style.float != Float::None
                || is_atomic_inline_replaced(&children[ci])
            {
                let child_font_px = children[ci].style.font_size_px(font_px, root_font_px);
                prelayout_nested_inline_blocks(engine, &mut children[ci], content_w,
                    avail_h, child_font_px, root_font_px);
            }
            continue;
        }
        if matches!(
            children[ci].used_display(),
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ) || is_atomic_inline_replaced(&children[ci])
        {
            let child_constraints = match avail_h {
                Some(h) => Constraints::with_height(content_w, h, 0.0, 0.0, font_px, root_font_px),
                None => Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px),
            };
            engine.layout_box(&mut children[ci], &child_constraints);
            // Shrink-to-fit for auto-width inline-block (CSS §10.3.9):
            // InlineBlock with width:auto should size to content, not expand to fill container.
            if children[ci].style.width.is_auto()
                && !children[ci].skips_contents()
                && !has_percentage_width_table_child(&children[ci])
            {
                // Use line.width (raw text content width) not line.x + line.width - origin,
                // because line.x includes the text-align centering offset which inflates
                // the result when text-align:center is inherited.
                let max_line_w = children[ci]
                    .layout
                    .line_cache
                    .iter()
                    .map(|l| l.width)
                    .fold(0.0_f32, f32::max);
                // The first pass may have expanded fluid descendants (for
                // example a flex link inside a nav item) to the temporary
                // containing width. Prefer max-content when available; fall
                // back to the laid-out line width only for boxes whose
                // intrinsic walk has no useful answer.
                let max_content_w = engine.max_content_width(&children[ci], font_px, root_font_px);
                let intrinsic_w = shrink_to_fit_intrinsic_width(max_line_w, max_content_w);
                {
                    let irb = &children[ci];
                    let shrink_w = intrinsic_w
                        + irb.layout.resolved_pad_left
                        + irb.layout.resolved_pad_right
                        + irb.layout.resolved_border_left
                        + irb.layout.resolved_border_right
                        + irb.layout.resolved_margin_left
                        + irb.layout.resolved_margin_right;
                    if (shrink_w > 0.0 || !is_atomic_inline_replaced(&children[ci]))
                        && (shrink_w < content_w
                            || matches!(
                                children[ci].style.white_space,
                                WhiteSpace::Nowrap | WhiteSpace::Pre
                            ))
                    {
                        let shrink_constraints = shrink_to_fit_constraints(
                            engine, &children[ci], content_w, shrink_w, avail_h, font_px, root_font_px,
                        );
                        engine.layout_box(&mut children[ci], &shrink_constraints);
                    }
                }
            }
        } else if children[ci].style.is_inline_level() && has_in_flow_block_children(&children[ci])
        {
            // Inline element containing block-level children (e.g. <a><strong style="display:block">).
            // Per CSS, this creates an anonymous block formatting context. We approximate by
            // pre-laying the element out as a block container so its children get proper dimensions.
            let child_constraints = match avail_h {
                Some(h) => Constraints::with_height(content_w, h, 0.0, 0.0, font_px, root_font_px),
                None => Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px),
            };
            engine.layout_box(&mut children[ci], &child_constraints);
        } else if !matches!(children[ci].style.float, crate::types::Float::None) {
            // Float children need to be laid out to get valid dimensions.
            engine.layout_box(
                &mut children[ci],
                &Constraints::new(content_w, content_x, content_y, font_px, root_font_px),
            );
            // Shrink-to-fit for auto-width floats
            if children[ci].style.width.is_auto()
                && !children[ci].skips_contents()
                && children[ci].used_display() != Display::Table
            {
                let max_line_w = children[ci]
                    .layout
                    .line_cache
                    .iter()
                    .map(|line| line.width)
                    .fold(0.0_f32, f32::max);
                let max_content_w = engine.max_content_width(&children[ci], font_px, root_font_px);
                let intrinsic_w = shrink_to_fit_intrinsic_width(max_line_w, max_content_w);
                // Empty floats have a valid zero intrinsic width, including
                // percentage-padding ratio spacers beside inline images.
                if intrinsic_w < content_w {
                    let irb = &children[ci];
                    let shrink_w = intrinsic_w
                        + irb.layout.resolved_pad_left
                        + irb.layout.resolved_pad_right
                        + irb.layout.resolved_border_left
                        + irb.layout.resolved_border_right
                        + irb.layout.resolved_margin_left
                        + irb.layout.resolved_margin_right;
                    let mut shrink_constraints = shrink_to_fit_constraints(
                        engine, &children[ci], content_w, shrink_w, avail_h, font_px, root_font_px,
                    );
                    shrink_constraints.x = content_x;
                    shrink_constraints.y = content_y;
                    engine.layout_box(&mut children[ci], &shrink_constraints);
                }
            }
        }
    }

    // ── 2. Collect flat inline items from all inline children ─────────────────
    let mut text_offset = 0usize;
    let mut items: Vec<InlineItem> = Vec::new();
    let mut continuations: Option<InlineContinuationPlan> = None;
    let mut runs: Vec<InlineRun> = Vec::new();
    // Text decoration is not inherited by the cascade, but CSS paints
    // decorations generated by an inline box across its descendant inline
    // content. Carry that painting source separately from normal inheritance.
    let container_paint_style = decoration_paint_style(engine, &node.style, font_px);
    let container_decoration_source = if node.style.text_decoration.underline
        || node.style.text_decoration.overline
        || node.style.text_decoration.strikethrough
        || !node.style.href.is_empty()
    {
        Some(container_paint_style.as_ref())
    } else {
        None
    };
    let mut previous_collapsible_space = false;
    if !node.style.before_content.is_empty() {
        let pseudo_style = node
            .style
            .before_style
            .as_deref()
            .unwrap_or_else(|| node.style.as_ref());
        emit_generated_inline_content(
            engine,
            &node.style.before_content,
            pseudo_style,
            font_px,
            root_font_px,
            &mut items,
            &mut runs,
            &mut text_offset,
            &[],
            &mut previous_collapsible_space,
        );
    }
    let capture_authored_runs = generated_content_for_layout(node).is_empty()
        && !node.uses_html_image_alt_flow()
        && !node.is_text_node()
        && own_text_runs_cover_source(&node.text, &node.layout.inline_runs)
        && node.layout.inline_runs.iter().all(|run| run.metrics.is_none() && run.path.is_empty());
    if capture_authored_runs {
        node.layout.authored_inline_runs = Some(node.layout.inline_runs.clone().into());
    }
    let generated_content = generated_content_for_layout(node);
    let fallback_before = node.uses_html_image_alt_flow().then(||
        node.effective_children().iter().position(|child| child.tag == "::before")).flatten();
    if let Some(index) = fallback_before {
        let child = &node.effective_children()[index];
        if split_inline_flow {
            collect_items_with_continuations::<true, true, false>(
                engine, child, font_px, root_font_px, &mut items, &mut runs,
                &mut text_offset, Some(index), true, &[], container_decoration_source,
                &mut previous_collapsible_space, false, node.style.direction, &mut continuations,
            );
        } else {
            collect_items_with_continuations::<true, false, false>(
                engine, child, font_px, root_font_px, &mut items, &mut runs,
                &mut text_offset, Some(index), true, &[], container_decoration_source,
                &mut previous_collapsible_space, false, node.style.direction, &mut continuations,
            );
        }
    }
    // Also collect from own text (text directly inside element)
    let own_text = if generated_content.is_empty() {
        node.inline_text_source()
    } else {
        generated_content
    };
    let authored_runs = node.layout.authored_inline_runs.as_deref()
        .filter(|runs| own_text_runs_cover_source(own_text, runs));
    if !own_text.is_empty() {
        if node.is_text_node() {
            // Text node laid out directly (e.g. as a flex child): collect self,
            // but skip whitespace-only nodes (handled by parent inline layout).
            if !node.text.chars().all(|c| c.is_ascii_whitespace()) {
                collect_items_inner(
                    engine,
                    node,
                    font_px,
                    root_font_px,
                    &mut items,
                    &mut runs,
                    &mut text_offset,
                    None,
                    false,
                    &[],
                    container_decoration_source,
                    &mut previous_collapsible_space,
                );
            }
        } else if generated_content.is_empty() && authored_runs.is_some()
        {
            // Block has pre-built inline runs (e.g. from the markdown parser).
            // Emit one #text item per run to preserve bold, italic, link color, etc.
            // The plain "node.style" path below would silently drop all inline formatting.
            for run in authored_runs.expect("checked authored run input") {
                let end = run.text_offset + run.length;
                if run.text_offset >= end {
                    continue;
                }
                let run_text = node.text[run.text_offset..end].to_string();
                let mut tmp = WebCore::new("#text");
                tmp.text = run_text;
                tmp.style = std::sync::Arc::new(run.style.clone());
                collect_items(
                    engine,
                    &tmp,
                    font_px,
                    root_font_px,
                    &mut items,
                    &mut runs,
                    &mut text_offset,
                    0,
                    false,
                    &[],
                );
            }
        } else {
            let mut tmp_node = WebCore::new("#text");
            tmp_node.text = own_text.to_string();
            tmp_node.style = node.style.clone();
            if generated_content.is_empty() && !node.uses_html_image_alt_flow() {
                collect_items(
                    engine, &tmp_node, font_px, root_font_px, &mut items,
                    &mut runs, &mut text_offset, 0, false, &[],
                );
            } else {
                // An atomic pseudo owns its text; there is no child at index 0.
                collect_items_inner(
                    engine, &tmp_node, font_px, root_font_px, &mut items,
                    &mut runs, &mut text_offset, None, false, &[],
                    container_decoration_source, &mut previous_collapsible_space,
                );
            }
        }
    }
    // Match DOM/flat-text source order: own text precedes child text.
    if generated_content.is_empty() {
        for (i, child) in node.effective_children().iter().enumerate() {
            if fallback_before == Some(i) { continue; }
            if matches!(child.used_display(), Display::None) || is_layout_inert_svg_node(child) {
                continue;
            }
            if split_inline_flow {
                collect_items_with_continuations::<true, true, false>(
                    engine, child, font_px, root_font_px, &mut items, &mut runs,
                    &mut text_offset, Some(i), true, &[], container_decoration_source,
                    &mut previous_collapsible_space, false,
                    node.style.direction, &mut continuations,
                );
            } else {
                collect_items_with_continuations::<true, false, false>(
                    engine, child, font_px, root_font_px, &mut items, &mut runs,
                    &mut text_offset, Some(i), true, &[], container_decoration_source,
                    &mut previous_collapsible_space, false,
                    node.style.direction, &mut continuations,
                );
            }
        }
    }
    if split_inline_flow {
        clear_split_paragraph_caches(node);
    }
    if let Some(plan) = continuations.as_mut() { plan.finish(); }
    if !node.style.after_content.is_empty() {
        let pseudo_style = node
            .style
            .after_style
            .as_deref()
            .unwrap_or_else(|| node.style.as_ref());
        emit_generated_inline_content(
            engine,
            &node.style.after_content,
            pseudo_style,
            font_px,
            root_font_px,
            &mut items,
            &mut runs,
            &mut text_offset,
            &[],
            &mut previous_collapsible_space,
        );
    }

    // ── 3. Save old lines for early-stop optimization ─────────────────────────
    let old_lines: Vec<LayoutLine> = std::mem::take(&mut node.layout.line_cache);
    let old_box_fragments: Vec<Rect> = std::mem::take(&mut node.layout.box_fragments);

    if items.is_empty() {
        // Ordinary empty lines are phantom lines (CSS2 9.4.2), regardless of
        // the element's tag. Preserve the explicit editing host's caret strut.
        const VOID_TAGS: &[&str] = &[
            "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
            "source", "track", "wbr",
        ];
        let is_void = VOID_TAGS.contains(&node.tag.as_str());
        let add_placeholder = !is_void && is_empty_editing_host(node);
        if add_placeholder {
            let (ascent, descent) = strut_metrics(engine, node, font_px, root_font_px);
            let line_h = ascent + descent;
            node.layout.line_cache = vec![LayoutLine {
                text_start: text_offset,
                text_length: 0,
                x: content_x
                    + if node.style.direction == Direction::RTL {
                        content_w
                    } else {
                        0.0
                    },
                y: content_y,
                width: 0.0,
                height: line_h,
                ascent,
                descent,
                extra_space_per_word: 0.0,
                text_x_offset: 0.0,
                visual_segments: Vec::new(),
                char_x: Vec::new(),
                has_clamped_continuation: false,
                char_x_key: 0,
            }];
        }
        // <br> in block context (no inline siblings collected it as a Break item)
        // must still produce a line-height of vertical space, just like it would
        // inside a paragraph.
        let br_h = if node.tag == "br" { font_px * 1.2 } else { 0.0 };
        let placeholder_h = if node.has_height_containment() {
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
        } else if add_placeholder {
            node.layout.line_cache[0].height
        } else {
            br_h
        };
        let (min_h, max_h) =
            content_box_height_clamps(engine, sizing_style, rbox, font_px, root_font_px);
        let content_h = if let Some(h) = rbox.content_height {
            h
        } else if let Some(ratio) = node.style.aspect_ratio {
            if ratio > 0.0 {
                (box_content_w / ratio).max(0.0).max(min_h).min(max_h)
            } else {
                placeholder_h
            }
        } else {
            placeholder_h
        };
        let content_h = content_h.max(min_h).min(max_h);
        set_box_rects(
            node,
            box_content_x,
            content_y,
            box_content_w,
            content_h,
            rbox,
            margin_left,
            margin_right,
        );
        node.layout.inline_runs = runs;
        // Still need to lay out absolutely/fixed positioned children.
        // Use collect_grid_children to flatten through display:contents,
        // matching block layout behaviour (CSS §2.7).
        let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
            node.layout.padding_rect
        } else {
            engine.pos_cb.get()
        };
        let eff = crate::layout::grid::collect_grid_children(node);
        let abs_paths: Vec<Vec<usize>> = eff
            .into_iter()
            .filter(|path| {
                let c = crate::layout::grid::grid_child_ref(node, path);
                matches!(c.style.position, Position::Absolute | Position::Fixed)
            })
            .collect();
        for path in &abs_paths {
            let child = crate::layout::grid::grid_child_mut(node, path);
            layout_positioned(engine, child, containing_rect, font_px, root_font_px);
            if crate::layout::block::place_outside_marker(node, path, font_px, root_font_px) { continue; }
            // All-auto correction: when no insets are specified, place at containing block's origin.
            let child = crate::layout::grid::grid_child_mut(node, path);
            let all_auto = child.style.left.is_auto()
                && child.style.right.is_auto()
                && child.style.top.is_auto()
                && child.style.bottom.is_auto();
            if all_auto && matches!(child.style.position, Position::Absolute) {
                let dx = containing_rect.x - child.layout.border_rect.x;
                let dy = containing_rect.y - child.layout.border_rect.y;
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    crate::layout::shift_rects(child, dx, dy);
                }
            }
        }
        for child in node.effective_children_mut() {
            if matches!(child.used_display(), Display::Inline) {
                reset_empty_inline_flow_box(child, content_x, content_y, font_px, root_font_px);
                let child_font_px = child.style.font_size_px(font_px, root_font_px);
                let child_cb = if crate::layout::establishes_positioned_containing_block(child) {
                    child.layout.padding_rect
                } else {
                    containing_rect
                };
                layout_positioned_descendants(engine, child, child_cb, child_font_px, root_font_px);
            }
        }
        crate::layout::update_scroll_extents_from_children(
            engine, node, content_x, content_y, content_w, content_h,
        );
        return node.layout.margin_rect.h;
    }

    // ── 4. Paragraph cache: skip line-breaking if text + width unchanged ────
    // If content hasn't changed since last layout, the old line_cache is valid.
    // Just reposition and return.
    // This shortcut rebases the first line to content_y, losing flow alignment.
    if !split_inline_flow && !old_lines.is_empty()
        && !node.layout.layout_dirty
        && !matches!(node.style.align_content,
            AlignContent::Center | AlignContent::FlexEnd | AlignContent::SpaceAround | AlignContent::SpaceEvenly)
        && (node.layout.last_containing_width - content_w).abs() < 0.5
        && super::same_containing_height(node.layout.last_containing_height, c.available_height)
        && float_ctx.is_none()
    {
        // Reuse old lines — just shift to new position
        node.layout.line_cache = old_lines;
        node.layout.box_fragments = old_box_fragments;
        let dy = content_y - node.layout.line_cache.first().map_or(content_y, |l| l.y);
        if dy.abs() > 0.01 {
            for line in &mut node.layout.line_cache {
                line.y += dy;
            }
            for rect in &mut node.layout.box_fragments {
                rect.y += dy;
            }
        }
        let bottom = node
            .layout
            .line_cache
            .last()
            .map(|l| l.y + l.height)
            .unwrap_or(content_y);
        let raw_h = (bottom - content_y).max(0.0);
        let content_h = match rbox.content_height {
            Some(h) => h,
            None if node.has_height_containment() => {
                engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
            }
            None => raw_h,
        };
        let (min_h, max_h) =
            content_box_height_clamps(engine, &node.style, rbox, font_px, root_font_px);
        let content_h = content_h.max(min_h).min(max_h).max(0.0);
        crate::layout::block::build_box_rects(
            node,
            rbox,
            box_content_x,
            content_y,
            box_content_w,
            content_h,
            margin_left,
            margin_right,
        );
        if let Some(last_line) = node.layout.line_cache.last() {
            node.layout.baseline = last_line.y + last_line.ascent;
        }
        node.layout.layout_dirty = false;
        node.layout.last_containing_width = c.available_width;
        node.layout.last_containing_height = c.available_height;
        return node.layout.margin_rect.h;
    }

    // ── Line-by-line layout (float-aware) ────────────────────────────────────
    let has_tabs = items.iter().any(|item|
        matches!(item.kind, InlineItemKind::Text { tab_stop: Some(_), .. }));
    let floats_before = float_ctx.as_ref().map_or(0, |fc| fc.floats.len());
    let text_indent = engine.res_len(&node.style.text_indent, font_px, content_w, root_font_px);
    let is_rtl = node.style.direction == Direction::RTL;

    let balance_inline_width = if !split_inline_flow && matches!(node.style.text_wrap.as_str(), "balance" | "pretty")
        && !matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap)
        && text_indent.abs() < 0.01
        && floats_before == float_ctx.as_ref().map_or(0, |fc| fc.floats.len())
    {
        Some(if node.style.text_wrap == "pretty" {
            pretty_wrap_width(&items, content_w, continuations.as_ref().map(|plan| plan.view(0)))
        } else {
            balanced_wrap_width(&items, content_w, continuations.as_ref().map(|plan| plan.view(0)))
        })
    } else {
        None
    };

    let mut cursor_y = content_y;
    let mut split_previous_margin = crate::types::CollapsedMarginGroup::default();
    let mut split_first_margin = crate::types::CollapsedMarginGroup::default();
    let mut split_at_top = !establishes_own_float_context
        && crate::layout::block::can_collapse_top_with_first_child(node, rbox);
    let split_collapse_bottom = !establishes_own_float_context
        && crate::layout::block::can_collapse_bottom_with_last_child(node, rbox);
    let mut paragraph_first_line = true;
    let mut passed_split_block = false;
    let mut split_balance_width = None;
    let mut item_idx = 0usize;
    let mut line_cache: Vec<LayoutLine> = Vec::new();
    let mut atomic_pos: Vec<(Vec<usize>, Rect)> = Vec::new();
    let mut out_of_flow_static_pos: Vec<(Vec<usize>, f32, f32)> = Vec::new(); // (path, x, y)
    let mut inline_fragment_rects: std::collections::HashMap<Vec<usize>, Vec<Rect>> =
        std::collections::HashMap::new();
    let ordered_inline = items.iter().any(|item|
        matches!(item.kind, InlineItemKind::Break | InlineItemKind::ElementBreak { .. }));
    let mut client_rect_sources = (split_inline_flow || ordered_inline).then(|| SplitClientRectSources {
        ordered_inline, ..Default::default()
    });
    let mut client_rect_text_checked = false;
    let mut inline_fragment_metrics = std::collections::HashMap::new();
    let mut continuation_owner_scratch = Vec::new();
    let previous_inline_input_key = node.layout.inline_input_key;
    let inline_input_key = inline_inputs_fingerprint(
        engine, node, &items, &runs, font_px, root_font_px, &mut inline_fragment_metrics,
    );
    node.layout.inline_input_key = inline_input_key;
    let has_out_of_flow_items = items.iter().any(|item| {
        matches!(item.kind, InlineItemKind::OutOfFlow { .. } | InlineItemKind::Block { .. })
    });
    let mut old_line_idx = 0usize;
    let mut ends_with_break = false;
    // Line positioning changes geometry, not the block's text. Keep one
    // pass-local snapshot, and avoid collecting it when early-stop reuses lines.
    let mut flat_text = None;
    let ordered_runs = engine.font_system.and_then(|_| OrderedInlineRuns::new(&runs));

    while item_idx < items.len() {
        engine.check_geometry_cancellation();
        // Collapsible whitespace before a block cannot create a paragraph.
        while item_idx < items.len() && items[item_idx].is_space { item_idx += 1; }
        if item_idx == items.len() { break; }
        if let InlineItemKind::Block { path } = &items[item_idx].kind {
            if let Some(sources) = client_rect_sources.as_mut() {
                sources.source(line_cache.len(), item_idx, 0, None);
                record_split_block_client_rects(node, path, sources);
            }
            let mut parent_font = font_px;
            for length in 1..path.len() {
                if let Some(owner) = resolve_path(node, &path[..length]) {
                    parent_font = owner.style.font_size_px(parent_font, root_font_px);
                }
            }
            let mut constraints = Constraints::new(content_w, content_x, cursor_y, parent_font, root_font_px);
            constraints.available_height = avail_h;
            if let Some(child) = resolve_path_mut(node, path) {
                if let Some(fc) = float_ctx.as_deref_mut() {
                    let cleared = fc.clear_y(cursor_y - fc.origin_y, child.style.clear) + fc.origin_y;
                    if cleared > cursor_y {
                        cursor_y = cleared;
                        constraints.y = cursor_y;
                        split_previous_margin = crate::types::CollapsedMarginGroup::default();
                        split_at_top = false;
                    }
                }
                engine.layout_box_with_fc(child, &constraints, float_ctx.as_deref_mut());
                let placement = crate::layout::block::adjoining_block_placement(
                    child, cursor_y - content_y, split_previous_margin, split_at_top,
                );
                if split_at_top { split_first_margin = split_first_margin.adjoining(placement.top); }
                let left = if is_rtl && !child.style.margin_left.is_auto() && !child.style.margin_right.is_auto() {
                    content_x + content_w - child.layout.margin_rect.w
                } else { child.layout.margin_rect.x };
                let dx = left - child.layout.margin_rect.x;
                let dy = content_y + placement.physical_y - child.layout.border_rect.y;
                crate::layout::shift_rects(child, dx, dy);
                cursor_y = if placement.through { content_y + placement.flow_y }
                    else { child.layout.border_rect.bottom() + placement.bottom.value() };
                split_previous_margin = placement.pending;
                split_at_top &= placement.through;
                if child.style.position == Position::Relative {
                    let child_font = child.style.font_size_px(parent_font, root_font_px);
                    crate::layout::block::apply_relative_offset(engine, child, child_font, content_w, root_font_px);
                }
            }
            paragraph_first_line = true;
            passed_split_block = true;
            split_balance_width = None;
            ends_with_break = false;
            item_idx += 1;
            continue;
        }
        // Anonymous paragraphs after a block are not the container's first
        // formatted line, even when they restart paragraph balancing.
        let is_first_line = line_cache.is_empty() && !passed_split_block;
        if split_inline_flow && paragraph_first_line && matches!(node.style.text_wrap.as_str(), "balance" | "pretty")
            && !matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap)
            && text_indent.abs() < 0.01 && floats_before == float_ctx.as_ref().map_or(0, |fc| fc.floats.len())
        {
            let end = items[item_idx..].iter().position(|item| matches!(item.kind, InlineItemKind::Block { .. }))
                .map_or(items.len(), |end| item_idx + end);
            split_balance_width = Some(if node.style.text_wrap == "pretty" {
                pretty_wrap_width(&items[item_idx..end], content_w, continuations.as_ref().map(|plan| plan.view(item_idx)))
            } else { balanced_wrap_width(&items[item_idx..end], content_w, continuations.as_ref().map(|plan| plan.view(item_idx))) });
        }

        // ── Place leading floats before current line ──────────────────────────
        while item_idx < items.len() {
            if let InlineItemKind::Float { path } = &items[item_idx].kind {
                if let Some(ref mut fc) = float_ctx {
                    let Some(child) = resolve_path_mut(node, path) else {
                        item_idx += 1;
                        continue;
                    };
                    let float_w = child.layout.border_rect.w
                        + child.layout.resolved_margin_left
                        + child.layout.resolved_margin_right;
                    let float_h = super::float_margin_box_height(child);
                    let side = if child.style.float == crate::types::Float::Right {
                        FloatSide::Right
                    } else {
                        FloatSide::Left
                    };
                    let local_x = content_x - fc.origin_x;
                    let placed = fc.place_float_in(
                        engine,
                        child.style.font_size_px(font_px, root_font_px),
                        local_x,
                        cursor_y - fc.origin_y,
                        float_w,
                        float_h,
                        content_w,
                        side,
                        &child.style.shape_outside,
                        engine.res_len_for_style(
                            &child.style,
                            &child.style.shape_margin,
                            child.style.font_size_px(font_px, root_font_px),
                            content_w,
                            root_font_px,
                        ),
                        crate::layout::float_shape_reference(
                            &child.style,
                            &child.layout,
                            root_font_px,
                        ),
                    );
                    let dx = content_x + placed.x - child.layout.margin_rect.x;
                    let dy = fc.origin_y + placed.y - child.layout.margin_rect.y;
                    crate::layout::shift_rects(child, dx, dy);
                }
                item_idx += 1;
            } else {
                break;
            }
        }

        if item_idx == items.len() { break; }
        // Leading floats may expose a block marker. Let the outer flow path
        // place it rather than asking the line breaker to consume that block.
        if matches!(items[item_idx].kind, InlineItemKind::Block { .. }) { continue; }

        // Query float context for available horizontal band at this Y
        let est_line_h = font_px * 1.2;
        let (mut fc_left, mut fc_right) = (0.0f32, content_w);
        if let Some(fc) = float_ctx.as_ref() {
            let local_x = content_x - fc.origin_x;
            let mut next_clear = fc.available_width_in_with_next_clear(
                local_x,
                cursor_y - fc.origin_y,
                est_line_h,
                content_w,
                cursor_y - fc.origin_y + 0.001,
                &mut fc_left,
                &mut fc_right,
            );

            // A block nested in an inline box participates in the surrounding
            // block flow. Its pre-layout used the full containing width, but a
            // preceding float can leave a narrower band for this line.
            relayout_block_in_inline_for_float(
                engine,
                node,
                &mut items,
                item_idx,
                fc_right - fc_left,
                font_px,
                root_font_px,
            );

            // If there are floats constricting the width and the first non-space item
            // cannot fit in the available width, move the line box down past floats
            // until it fits or no more floats constrict the width (CSS 2.1 §9.5).
            let first_item = items[item_idx..]
                .iter()
                .find(|it| inline_item_has_visible_flow_content(it));
            // A nonwrapping line overflows its shortened band; moving it below
            // a float would introduce a break forbidden by nowrap/pre.
            if let Some(item) = first_item.filter(|_| {
                !matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap)
            }) {
                let check_h = est_line_h.max(item.height);
                let mut avail = (fc_right - fc_left).max(0.0);
                while item.advance > avail && (fc_left > 0.0 || fc_right < content_w) {
                    engine.check_geometry_cancellation();
                    if let Some(clear) = fc.next_clear_after_band(
                        cursor_y - fc.origin_y + 0.001, next_clear) {
                        let next_y = fc.origin_y + clear;
                        debug_assert!(next_y.is_finite() && next_y > cursor_y,
                            "float retry must advance its band");
                        // Invalid/rounded band geometry must not spin. Keep
                        // laying out the source in the current band instead.
                        if !next_y.is_finite() || next_y <= cursor_y { break; }
                        cursor_y = next_y;
                        next_clear = fc.available_width_in_with_next_clear(
                            local_x,
                            cursor_y - fc.origin_y,
                            check_h,
                            content_w,
                            cursor_y - fc.origin_y + 0.001,
                            &mut fc_left,
                            &mut fc_right,
                        );
                        avail = (fc_right - fc_left).max(0.0);
                    } else {
                        break;
                    }
                }
            }
        }

        // Apply text-indent on first line
        let indent_edges = |left: &mut f32, right: &mut f32| {
            if is_first_line {
                if is_rtl { *right -= text_indent; } else { *left += text_indent; }
            }
        };
        indent_edges(&mut fc_left, &mut fc_right);

        // white-space:pre and nowrap never wrap at word boundaries.
        // avail_w controls line-breaking; align_w is used for text alignment
        // (always finite so right/center alignment doesn't overflow).
        let nowrap = matches!(node.style.white_space, WhiteSpace::Pre | WhiteSpace::Nowrap);
        let break_width = |finite: f32| {
            let width = if nowrap { f32::MAX } else { finite };
            split_balance_width.or(balance_inline_width).map_or(width, |balance| width.min(balance).max(1.0))
        };
        let mut avail_w = break_width((fc_right - fc_left).max(0.0));

        // Break items for this line
        let (mut line_start, mut line_end, mut next_start, mut was_break) =
            break_one_line_at_origin(&items, item_idx, avail_w,
                if is_rtl { content_w - fc_right } else { fc_left },
                continuations.as_ref().map(|plan| plan.view(0)), true);

        // Greedily pull in and place floats that were included in the line slice
        // If a float placement narrows the width such that items no longer fit,
        // we must re-break the line.
        let mut i = line_start;
        while i < line_end {
            if let InlineItemKind::Float { path } = &items[i].kind {
                if let Some(ref mut fc) = float_ctx {
                    let Some(child) = resolve_path_mut(node, path) else {
                        i += 1;
                        continue;
                    };
                    let float_w = child.layout.border_rect.w
                        + child.layout.resolved_margin_left
                        + child.layout.resolved_margin_right;
                    let opening = continuations.as_ref().map_or(0.0, |plan| plan.view(0).state(line_start).leading);
                    let preceding_width = opening + inline_width_at(&items[line_start..i],
                        opening + if is_rtl { content_w - fc_right } else { fc_left });
                    if preceding_width > 0.0 && preceding_width + float_w > avail_w + 0.5 {
                        line_end = i;
                        next_start = i;
                        was_break = false;
                        break;
                    }
                    let float_h = super::float_margin_box_height(child);
                    let side = if child.style.float == crate::types::Float::Right {
                        FloatSide::Right
                    } else {
                        FloatSide::Left
                    };
                    let local_x = content_x - fc.origin_x;
                    let placed = fc.place_float_in(
                        engine,
                        child.style.font_size_px(font_px, root_font_px),
                        local_x,
                        cursor_y - fc.origin_y,
                        float_w,
                        float_h,
                        content_w,
                        side,
                        &child.style.shape_outside,
                        engine.res_len_for_style(
                            &child.style,
                            &child.style.shape_margin,
                            child.style.font_size_px(font_px, root_font_px),
                            content_w,
                            root_font_px,
                        ),
                        crate::layout::float_shape_reference(
                            &child.style,
                            &child.layout,
                            root_font_px,
                        ),
                    );
                    let dx = content_x + placed.x - child.layout.margin_rect.x;
                    let dy = fc.origin_y + placed.y - child.layout.margin_rect.y;
                    crate::layout::shift_rects(child, dx, dy);

                    // Width might have changed
                    let local_x = content_x - fc.origin_x;
                    fc.available_width_in(
                        local_x,
                        cursor_y - fc.origin_y,
                        est_line_h,
                        content_w,
                        &mut fc_left,
                        &mut fc_right,
                    );
                    indent_edges(&mut fc_left, &mut fc_right);
                    avail_w = break_width((fc_right - fc_left).max(0.0));

                    relayout_block_in_inline_for_float(
                        engine,
                        node,
                        &mut items,
                        i + 1,
                        avail_w,
                        font_px,
                        root_font_px,
                    );

                    // Re-evaluate line break from THIS point forward
                    let (_new_start, new_end, new_next, new_break) =
                        break_one_line_at_origin(&items, i + 1, (avail_w - preceding_width).max(0.0),
                            preceding_width + if is_rtl { content_w - fc_right } else { fc_left },
                            continuations.as_ref().map(|plan| plan.view(0)), false);
                    line_end = new_end;
                    next_start = new_next;
                    was_break = new_break;
                }
            }
            i += 1;
        }

        if next_start <= item_idx {
            engine.check_geometry_cancellation();
            debug_assert!(next_start > item_idx, "inline line breaker stalled");
            // Release-build recovery must render, not skip, the next item.
            // Blocks/floats have already been handled above; oversized and
            // zero-height inline content still has a valid one-item line.
            line_start = item_idx;
            line_end = item_idx + 1;
            next_start = line_end;
            was_break = items[item_idx].is_forced_break();
            if was_break { line_end = item_idx; }
        }

        ends_with_break = was_break;
        let align_w = (fc_right - fc_left).max(0.0);
        let continuation_leading = continuations.as_ref().map_or(0.0, |plan| plan.leading(line_start));
        let continuation_trailing = continuations.as_ref().map_or(0.0, |plan| plan.trailing(line_end));

        if has_tabs {
            let mut position = continuation_leading + if is_rtl { content_w - fc_right } else { fc_left };
            for item in &mut items[line_start..line_end] {
                item.advance = item.advance_at(position);
                position += item.advance;
            }
        }
        let line_items = &items[line_start..line_end];
        let forced_break_index = if was_break {
            items[line_end..next_start].iter().position(InlineItem::is_forced_break)
                .map(|offset| line_end + offset)
        } else { None };

        // CSS 2.1 9.4.2: out-of-flow markers and collapsed whitespace alone
        // form a phantom line, not a strut-sized line. Retain static positions.
        let block_terminated = items.get(next_start).is_some_and(|item| matches!(item.kind, InlineItemKind::Block { .. }));
        if (!was_break || block_terminated) && !line_items.iter().any(inline_item_has_visible_flow_content) {
            let static_x = content_x + if is_rtl { fc_right } else { fc_left };
            for item in line_items {
                if let InlineItemKind::OutOfFlow { path } = &item.kind {
                    out_of_flow_static_pos.push((path.clone(), static_x, cursor_y));
                }
            }
            item_idx = next_start;
            continue;
        }

        // Compute line metrics from the items and the STRUT.
        //
        // CSS 2.1 §10.8: every line box contains a strut — a zero-width inline
        // box carrying the block's own font and line-height — whose ascent and
        // descent take part in the line box's height. Without it a line holding
        // only atomic inlines had no room below the baseline at all: a 20px
        // image or inline-block produced a 20px line where a browser gives 25.
        // The `line-height` was instead bolted on afterwards, and only ever to
        // GROW the line, so it could not shrink one either.
        let (strut_asc, strut_desc) = strut_metrics(engine, node, font_px, root_font_px);
        let (line_h, line_asc, line_desc) =
            measure_metrics(engine, node, &items[line_start..forced_break_index
                .filter(|&index| matches!(items[index].kind, InlineItemKind::ElementBreak { .. }))
                .map_or(line_end, |index| index + 1)], strut_asc, strut_desc,
                font_px, root_font_px, &mut inline_fragment_metrics);

        // Measure content width: CSS requires stripping leading/trailing
        // collapsible whitespace from each line before alignment.
        // Find the first and last non-space, non-break items.
        let first_content = line_items
            .iter()
            .position(inline_item_has_visible_flow_content);
        let last_content = line_items
            .iter()
            .rposition(inline_item_has_visible_flow_content);
        let mut content_line_w: f32 = match (first_content, last_content) {
            (Some(f), Some(l)) => line_items[f..=l].iter().map(|it| it.advance).sum(),
            _ => 0.0,
        };
        content_line_w += continuation_leading + continuation_trailing;
        let forced_line_end = was_break || next_start >= items.len();
        if !forced_line_end || content_line_w > align_w {
            let hanging: f32 = match (first_content, last_content) {
                (Some(first), Some(last)) => line_items[first..=last].iter().rev()
                    .take_while(|item| item.hang_at_line_end)
                    .map(|item| item.advance).sum(),
                _ => 0.0,
            };
            let without_hanging = (content_line_w - hanging).max(0.0);
            content_line_w = if forced_line_end {
                without_hanging.max(content_line_w.min(align_w))
            } else {
                without_hanging
            };
        }

        // Resolve text-align Start/End based on direction
        let final_line = was_break || next_start >= items.len();
        let specified_align = if final_line {
            node.style.rare().text_align_last.unwrap_or_else(|| {
                if node.style.text_align == TextAlign::Justify { TextAlign::Start } else { node.style.text_align }
            })
        } else {
            node.style.text_align
        };
        // CSS Text 3: overfull inline content is start-aligned and overflows
        // the inline-end edge, irrespective of the requested alignment.
        let overfull = content_line_w > align_w;
        let effective_align = if overfull {
            if is_rtl { TextAlign::Right } else { TextAlign::Left }
        } else { match specified_align {
            TextAlign::Start => {
                if is_rtl {
                    TextAlign::Right
                } else {
                    TextAlign::Left
                }
            }
            TextAlign::End => {
                if is_rtl {
                    TextAlign::Left
                } else {
                    TextAlign::Right
                }
            }
            a => a,
        }};

        // Justify: compute extra space per word gap (use align_w, never f32::MAX)
        let extra_per_gap =
            if effective_align == TextAlign::Justify {
                let gaps = match (first_content, last_content) {
                    (Some(first), Some(last)) => line_items[first..=last].iter().filter(|it| it.is_space).count() as f32,
                    _ => 0.0,
                };
                if gaps > 0.0 {
                    ((align_w - content_line_w) / gaps).max(0.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };

        // X offset for text alignment (use align_w, never f32::MAX)
        let mut line_x = content_x
            + fc_left
            + match effective_align {
                TextAlign::Right => align_w - content_line_w,
                TextAlign::Center => ((align_w - content_line_w) / 2.0).max(0.0),
                TextAlign::Justify if extra_per_gap == 0.0 && is_rtl => (align_w - content_line_w).max(0.0),
                _ => 0.0,
            };
        if !overfull && text_indent >= 0.0 && line_x < content_x {
            line_x = content_x;
        }

        let line_w_total = if extra_per_gap > 0.0 { align_w } else { content_line_w };

        // Compute text range for this line, stripping leading/trailing collapsible
        // whitespace per CSS §16.6.1. Use first_content/last_content from above.
        let content_items = match (first_content, last_content) {
            (Some(f), Some(l)) => &line_items[f..=l],
            _ => &line_items[0..0],
        };
        let text_s = content_items
            .iter()
            .filter_map(|it| {
                if let InlineItemKind::Text { text_start, .. } = &it.kind {
                    Some(*text_start)
                } else {
                    None
                }
            })
            .min()
            .unwrap_or_else(|| {
                // Fallback: use any item if all are spaces
                line_items
                    .iter()
                    .filter_map(|it| {
                        if let InlineItemKind::Text { text_start, .. } = &it.kind {
                            Some(*text_start)
                        } else {
                            None
                        }
                    })
                    .min()
                    .unwrap_or(0)
            });
        let text_e = content_items
            .iter()
            .filter_map(|it| {
                if let InlineItemKind::Text {
                    text_start,
                    text_len,
                    ..
                } = &it.kind
                {
                    Some(text_start + text_len)
                } else {
                    None
                }
            })
            .max()
            .unwrap_or_else(|| {
                line_items
                    .iter()
                    .filter_map(|it| {
                        if let InlineItemKind::Text {
                            text_start,
                            text_len,
                            ..
                        } = &it.kind
                        {
                            Some(text_start + text_len)
                        } else {
                            None
                        }
                    })
                    .max()
                    .unwrap_or(text_s)
            });

        // Early-stop: if matching an old cached line with same breaks at same X and Y
        // (only when no floats involved; check x so different column positions don't reuse cache)
        if float_ctx.is_none() && old_line_idx > 0 && old_line_idx < old_lines.len()
            && previous_inline_input_key == inline_input_key
            && inline_input_key != 0
            && (node.layout.last_containing_width - content_w).abs() < 0.5
            && !has_out_of_flow_items
        {
            let ol = &old_lines[old_line_idx];
            if ol.text_start == text_s
                && ol.text_length == text_e.saturating_sub(text_s)
                && ol.y == cursor_y
                && (ol.x - line_x).abs() < 0.5
                && ol.height == line_h
                && ol.ascent == line_asc
                && ol.descent == line_desc
            {
                // Rest of lines unchanged — copy them
                for j in old_line_idx..old_lines.len() {
                    line_cache.push(old_lines[j].clone());
                }
                node.layout.line_cache = line_cache;
                node.layout.inline_runs = runs;
                node.layout.box_fragments = old_box_fragments;
                // Update box rects with cached height
                let bottom = node
                    .layout
                    .line_cache
                    .last()
                    .map(|l| l.y + l.height)
                    .unwrap_or(cursor_y);
                let raw_h = (bottom - content_y).max(0.0);
                let content_h = match rbox.content_height {
                    Some(h) => h,
                    None if node.has_height_containment() => {
                        engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
                    }
                    None => raw_h,
                };
                let (min_h, max_h) =
                    content_box_height_clamps(engine, &node.style, rbox, font_px, root_font_px);
                let content_h = content_h.max(min_h).min(max_h);
                set_box_rects(
                    node,
                    box_content_x,
                    content_y,
                    box_content_w,
                    content_h,
                    rbox,
                    margin_left,
                    margin_right,
                );
                return node.layout.margin_rect.h;
            }
        }

        let flat_text = flat_text.get_or_insert_with(|| {
            let mut text = String::new();
            if split_inline_flow { collect_flat_text_mode::<true>(node, &mut text, true, false); }
            else { collect_flat_text_mode::<false>(node, &mut text, true, false); }
            text
        });
        if !client_rect_text_checked {
            let bidi = node.style.direction == Direction::RTL || flat_text.chars().any(|ch|
                matches!(unicode_bidi::bidi_class(ch), unicode_bidi::BidiClass::R
                    | unicode_bidi::BidiClass::AL | unicode_bidi::BidiClass::AN
                    | unicode_bidi::BidiClass::RLE | unicode_bidi::BidiClass::RLO
                    | unicode_bidi::BidiClass::RLI | unicode_bidi::BidiClass::FSI
                    | unicode_bidi::BidiClass::LRE | unicode_bidi::BidiClass::LRO
                    | unicode_bidi::BidiClass::LRI));
            if bidi { client_rect_sources.get_or_insert_with(SplitClientRectSources::new).ordered_inline = true; }
            client_rect_text_checked = true;
        }

        // Collect atomic positions and inline fragment rects on this line
        let atomic_line_start = atomic_pos.len();
        {
            if let Some(index) = forced_break_index
                && let InlineItemKind::ElementBreak { path } = &items[index].kind
            {
                if let Some(sources) = client_rect_sources.as_mut() {
                    sources.source(line_cache.len(), index, text_e.saturating_sub(1).max(text_s), None);
                }
                let rect = Rect::new(if is_rtl { line_x + continuation_trailing }
                    else { line_x + line_w_total - continuation_trailing },
                    cursor_y, 0.0, line_h);
                for len in 1..path.len() {
                    let owner = &path[..len];
                    let fragment = cached_inline_owner_metrics(engine, node, owner, font_px,
                        root_font_px, &mut inline_fragment_metrics)
                        .map_or(rect, |metrics| inline_owner_fragment(rect, cursor_y + line_asc, metrics));
                    add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, owner, fragment);
                }
                let fragment = cached_line_break_metrics(engine, node, path, font_px,
                    root_font_px, &mut inline_fragment_metrics)
                    .map_or(rect, |metrics| inline_owner_fragment(rect, cursor_y + line_asc, metrics));
                add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, path, fragment);
            }
            let mut cur_x = line_x + continuation_leading;
            let mut prefix_w = continuation_leading;
            let mut source_byte = text_s;
            for (offset, item) in line_items.iter().enumerate() {
                if let Some(sources) = client_rect_sources.as_mut() {
                    sources.source(line_cache.len(), line_start + offset, source_byte, None);
                }
                let atomic_x = if is_rtl {
                    line_x + (line_w_total - prefix_w - item.advance)
                } else {
                    cur_x
                };
                match &item.kind {
                    InlineItemKind::Atomic { path, .. } => {
                        let child_node = resolve_path(node, path);
                        let box_h = child_node
                            .map(|n| n.layout.margin_rect.h)
                            .unwrap_or(item.height);
                        let box_w = child_node
                            .map(|n| n.layout.margin_rect.w)
                            .unwrap_or(item.advance);
                        let valign = child_node
                            .map(|n| n.style.vertical_align.clone())
                            .unwrap_or(crate::types::VerticalAlign::Baseline);
                        let ay = match valign {
                            crate::types::VerticalAlign::Top => cursor_y,
                            crate::types::VerticalAlign::Bottom => cursor_y + line_h - box_h,
                            crate::types::VerticalAlign::Middle => {
                                cursor_y + line_asc - item.ascent
                            }
                            _ => {
                                // Baseline alignment uses the item's synthesized
                                // ascent. For inline-block that is the bottom edge;
                                // for inline-flex/grid it can be the container's
                                // own baseline contribution.
                                let ay = cursor_y + line_asc - item.ascent;
                                ay.max(cursor_y)
                            }
                        };
                        atomic_pos.push((path.clone(), Rect::new(atomic_x, ay, box_w, box_h)));
                    }
                    InlineItemKind::OutOfFlow { path } => {
                        let display = resolve_path(node, path).map(|target|
                            target.style.normal_flow_display.unwrap_or(target.style.display));
                        let block_start = display.is_some_and(|display| matches!(display,
                            Display::Block | Display::Flex | Display::Grid | Display::Table
                                | Display::ListItem | Display::FlowRoot));
                        let static_x = if block_start {
                            content_x + if is_rtl { fc_right } else { fc_left }
                        } else { atomic_x };
                        out_of_flow_static_pos.push((path.clone(), static_x, cursor_y));
                    }
                    _ => {}
                }
                cur_x += item.advance;
                prefix_w += item.advance;
                if let InlineItemKind::Text { text_start, text_len, .. } = item.kind {
                    source_byte = (text_start + text_len).saturating_sub(1).max(text_start);
                }
            }
        }

        // Build LayoutLine
        // Compute text_x_offset: sum of advances before the first retained text
        // byte on the line. Leading collapsible whitespace can be a Text item
        // before an atomic inline child; stopping at that whitespace paints the
        // visible text under the atomic child.
        let mut text_x_off = if is_rtl { continuation_trailing } else { continuation_leading };
        let mut prefix_w = continuation_leading;
        let mut seen_atomic_before_text = false;
        for item in line_items.iter() {
            match &item.kind {
                InlineItemKind::Text {
                    text_start,
                    text_len,
                    ..
                } if *text_start + *text_len > text_s => {
                    let seg_start = floor_cb(&flat_text, (*text_start).max(text_s));
                    let seg_end =
                        floor_cb(&flat_text, (*text_start + *text_len).min(flat_text.len()));
                    if seg_start < seg_end && flat_text[seg_start..seg_end].trim().is_empty() {
                        if !is_rtl {
                            text_x_off += item.advance;
                        }
                        prefix_w += item.advance;
                        continue;
                    }
                    if is_rtl && seen_atomic_before_text {
                        text_x_off = line_w_total - prefix_w - item.advance;
                    }
                    break;
                }
                InlineItemKind::Atomic { .. } => {
                    if !is_rtl {
                        text_x_off += item.advance;
                    }
                    prefix_w += item.advance;
                    seen_atomic_before_text = true;
                }
                _ => {
                    if !is_rtl {
                        text_x_off += item.advance;
                    }
                    prefix_w += item.advance;
                }
            }
        }

        // RTL text can span several items after an atomic inline box. Its
        // paint origin is the leftmost retained text, not the first logical
        // word (which is the rightmost one).
        if is_rtl
            && line_items
                .iter()
                .any(|item| matches!(item.kind, InlineItemKind::Atomic { .. }))
        {
            let mut prefix = continuation_leading;
            let mut text_left = f32::INFINITY;
            for item in line_items {
                if let InlineItemKind::Text {
                    text_start,
                    text_len,
                    ..
                } = &item.kind
                {
                    if *text_start + *text_len > text_s && *text_start < text_e {
                        text_left = text_left.min(line_w_total - prefix - item.advance);
                    }
                }
                prefix += item.advance;
            }
            if text_left.is_finite() {
                text_x_off = text_left;
            }
        }

        let mut ll = LayoutLine {
            text_start: text_s,
            text_length: text_e.saturating_sub(text_s),
            x: line_x,
            y: cursor_y,
            width: line_w_total,
            height: line_h,
            ascent: line_asc,
            descent: line_desc,
            extra_space_per_word: extra_per_gap,
            text_x_offset: text_x_off,
            visual_segments: Vec::new(),
            char_x: Vec::new(),
            has_clamped_continuation: false,
            char_x_key: 0,
        };

        // Resolve BiDi visual segments for this line
        let para_dir = node.style.direction;
        resolve_bidi_line(&flat_text, &mut ll, para_dir, node.style.unicode_bidi);
        let bidi_parts = engine.font_system.and_then(|_| bidi_inline_parts(
            &flat_text, &mut ll, line_items, para_dir, node.style.unicode_bidi));
        #[cfg(test)]
        saved_azure_page_local_tests::record_if_invalid(node, split_inline_flow,
            text_offset, &flat_text, text_s, text_e, line_items, &runs);


        // Cached glyph runs are font-resource scoped, independent of a node's
        // previous layout. Reapply source offsets, bidi, spacing and atomic
        // advances on every line, including initially offscreen content.
        let mut bidi_placement = None;
        if let Some(fs_ptr) = engine.font_system {
            let fs = unsafe { &mut *fs_ptr };
            fill_char_x_for_line_impl(fs, &flat_text, &runs, &mut ll, engine.scale,
                root_font_px, ordered_runs.as_ref());
            if let Some(parts) = bidi_parts {
                let physical_left_edge = if is_rtl { continuation_trailing } else { continuation_leading };
                bidi_placement = place_bidi_inline_parts(node, &mut ll, line_items, parts, physical_left_edge);
            }
            if bidi_placement.is_none() {
                align_char_x_to_inline_items(&mut ll, line_items, is_rtl, continuation_leading);
            }
        }

        if let Some(placement) = &bidi_placement {
            if let Some(sources) = client_rect_sources.as_mut() {
                for &(paint_start, run_start) in &placement.groups {
                    sources.visual_groups.insert((line_cache.len(), paint_start), run_start);
                }
            }
            let mut atoms = atomic_pos[atomic_line_start..].iter_mut();
            for (index, item) in line_items.iter().enumerate() {
                if matches!(item.kind, InlineItemKind::Atomic { .. }) {
                    let (_, rect) = atoms.next().expect("retained atomic owner rectangle");
                    if let Some(left) = placement.left[index] { rect.x = ll.x + left; }
                }
            }
        }

        // Text fragments share the shaped visual geometry used by paint and
        // caret placement, not the logical order of line-breaking items.
        let has_bidi = bidi_placement.is_some() || ll.visual_segments.iter().any(|segment| segment.level & 1 != 0);
        let has_inline_edges = continuation_leading != 0.0 || continuation_trailing != 0.0 || line_items.iter().any(|item| {
            matches!(item.kind, InlineItemKind::Text { text_len: 0, .. } | InlineItemKind::GeneratedEdge { .. })
                && item.advance != 0.0
        });
        let mut prefix = continuation_leading;
        let mut source_byte = text_s;
        if let Some(plan) = continuations.as_ref() {
            publish_continuation_edges(plan, line_start, true, is_rtl, &ll, line_cache.len(),
                node, engine, font_px, root_font_px, &mut continuation_owner_scratch,
                &mut inline_fragment_metrics, &mut inline_fragment_rects, &mut client_rect_sources);
        }
        let mut atomic_fragments = atomic_pos[atomic_line_start..].iter();
        for (offset, item) in line_items.iter().enumerate() {
            if let Some(sources) = client_rect_sources.as_mut() {
                let attachment = bidi_placement.as_ref().and_then(|placement| placement.source[offset]);
                sources.source(line_cache.len(), line_start + offset,
                    attachment.map_or(source_byte, |(byte, _)| byte), attachment.map(|(_, run)| run));
            }
            let item_advance = item.advance
                + if item.is_space { ll.extra_space_per_word } else { 0.0 };
            if let InlineItemKind::Atomic { path, .. } = &item.kind
            {
                // Placement measured this rectangle already. Publish it between
                // its preceding/following text, not before all text on the line.
                let rect = atomic_fragments.next().expect("retained atomic owner rectangle").1;
                for len in 1..path.len() {
                    let path = &path[..len];
                    let fragment = cached_inline_owner_metrics(engine, node, path, font_px,
                        root_font_px, &mut inline_fragment_metrics)
                        .map_or(rect, |metrics| inline_owner_fragment(rect, cursor_y + line_asc, metrics));
                    add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, path, fragment);
                }
            }
            if let InlineItemKind::InlineBox { path, source_offset, .. } = &item.kind {
                let boundary = bidi_placement.is_none().then(||
                    inline_visual_source_boundary(&ll, *source_offset)).flatten();
                if let Some(boundary) = &boundary && let Some(sources) = client_rect_sources.as_mut() {
                    sources.source(line_cache.len(), line_start + offset, boundary.byte, Some(boundary.run));
                }
                let x = ll.x + bidi_placement.as_ref().and_then(|placement| placement.left[offset])
                    .or_else(|| boundary.as_ref().map(|boundary| ll.text_x_offset + boundary.x))
                    .unwrap_or_else(|| if is_rtl { line_w_total - prefix } else { prefix });
                let rect = Rect::new(x, cursor_y, 0.0, line_h);
                for len in 1..=path.len() {
                    let p = &path[..len];
                    let metrics = cached_inline_owner_metrics(engine, node, p, font_px,
                        root_font_px, &mut inline_fragment_metrics);
                    let fragment = metrics.map_or(rect, |metrics| {
                        inline_owner_fragment(rect, cursor_y + line_asc, metrics)
                    });
                    add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, p, fragment);
                }
            }
            if let InlineItemKind::GeneratedEdge { path, .. } = &item.kind {
                let left = ll.x + bidi_placement.as_ref().and_then(|placement| placement.left[offset])
                    .unwrap_or_else(|| if is_rtl { line_w_total - prefix - item_advance } else { prefix });
                let rect = Rect::new(left, cursor_y, item_advance, line_h);
                // A pseudo's outer edges are inside its originating inline
                // owner, unlike that owner's own sliced outer edges.
                for len in 1..=path.len() {
                    let p = &path[..len];
                    let metrics = cached_inline_owner_metrics(engine, node, p, font_px,
                        root_font_px, &mut inline_fragment_metrics);
                    let fragment = metrics.map_or(rect, |metrics|
                        inline_owner_fragment(rect, cursor_y + line_asc, metrics));
                    add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, p, fragment);
                }
            }
            if let InlineItemKind::Text {
                path,
                text_start,
                text_len,
                ..
            } = &item.kind {
                let start = (*text_start).max(ll.text_start);
                let end = (*text_start + *text_len).min(ll.text_start + ll.text_length);
                if *text_len == 0 && item_advance != 0.0 {
                    // A descendant's edge occupies its ancestors' content
                    // area. Its own box adds that edge separately below.
                    let left = ll.x + bidi_placement.as_ref().and_then(|placement| placement.left[offset])
                        .unwrap_or_else(|| if is_rtl { line_w_total - prefix - item_advance } else { prefix });
                    let rect = Rect::new(left, cursor_y, item_advance, line_h);
                    for len in 1..path.len() {
                        let p = &path[..len];
                        let metrics = cached_inline_owner_metrics(engine, node, p, font_px,
                            root_font_px, &mut inline_fragment_metrics);
                        let fragment = metrics.map_or(rect, |metrics| {
                            inline_owner_fragment(rect, cursor_y + line_asc, metrics)
                        });
                        add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, p, fragment);
                    }
                }
                if start < end {
                    let mut emit = |left: f32, right: f32, byte: usize, bidi_start: Option<usize>| {
                        if let Some(sources) = client_rect_sources.as_mut() {
                            sources.source(line_cache.len(), line_start + offset, byte, bidi_start);
                        }
                        let rect = Rect::new(left.min(right), cursor_y, (right - left).abs(), line_h);
                        for len in 1..=path.len() {
                            let p = &path[..len];
                            let metrics = cached_inline_owner_metrics(engine, node, p, font_px,
                                root_font_px, &mut inline_fragment_metrics);
                            let fragment = metrics.map_or(rect, |metrics| {
                                inline_owner_fragment(rect, cursor_y + line_asc, metrics)
                            });
                            add_inline_fragment_with_source(&mut inline_fragment_rects, &mut client_rect_sources, p, fragment);
                        }
                    };
                    let origin = ll.x + ll.text_x_offset;
                    if has_bidi && !ll.char_x.is_empty() {
                        for segment in &ll.visual_segments {
                            let s = start.max(segment.logical_start);
                            let e = end.min(segment.logical_start + segment.length);
                            if s >= e {
                                continue;
                            }
                            let rtl = segment.level & 1 != 0;
                            let left = if s == segment.logical_start {
                                segment.x + if rtl { segment.width } else { 0.0 }
                            } else {
                                ll.char_x[s - ll.text_start]
                            };
                            let right = if e == segment.logical_start + segment.length {
                                segment.x + if rtl { 0.0 } else { segment.width }
                            } else {
                                ll.char_x[e - ll.text_start]
                            };
                            emit(origin + left, origin + right, s, Some(segment.logical_start));
                        }
                    } else if has_inline_edges {
                        // Shared caret boundaries include the next box's edge
                        // advance; fragments end at this item's own text edge.
                        let left = ll.x + if is_rtl {
                            line_w_total - prefix - item_advance
                        } else {
                            prefix
                        };
                        emit(left, left + item_advance, start, None);
                    } else if !ll.char_x.is_empty() {
                        emit(
                            origin + ll.char_x[start - ll.text_start],
                            origin + ll.char_x[end - ll.text_start],
                            start, None,
                        );
                    } else {
                        let left = ll.x + if is_rtl {
                            line_w_total - prefix - item.advance
                        } else {
                            prefix
                        };
                        emit(left, left + item.advance, start, None);
                    }
                }
            }
            prefix += item_advance;
            if let InlineItemKind::Text { text_start, text_len, .. } = item.kind {
                source_byte = (text_start + text_len).saturating_sub(1).max(text_start);
            }
        }
        if let Some(plan) = continuations.as_ref() {
            publish_continuation_edges(plan, line_end, false, is_rtl, &ll, line_cache.len(),
                node, engine, font_px, root_font_px, &mut continuation_owner_scratch,
                &mut inline_fragment_metrics, &mut inline_fragment_rects, &mut client_rect_sources);
        }
        line_cache.push(ll);
        cursor_y += line_h;
        paragraph_first_line = false;
        split_at_top = false;
        split_previous_margin = crate::types::CollapsedMarginGroup::default();
        item_idx = next_start;
        old_line_idx += 1;
    }

    // Empty block with no content: add one empty line so the caret has a home.
    if line_cache.is_empty() && items.is_empty() {
        let (ascent, descent) = strut_metrics(engine, node, font_px, root_font_px);
        let height = ascent + descent;
        line_cache.push(LayoutLine {
            text_start: text_offset,
            text_length: 0,
            x: content_x
                + if node.style.direction == Direction::RTL {
                    content_w
                } else {
                    0.0
                },
            y: cursor_y,
            width: 0.0,
            height,
            ascent,
            descent,
            extra_space_per_word: 0.0,
            text_x_offset: 0.0,
            visual_segments: Vec::new(),
            char_x: Vec::new(),
            has_clamped_continuation: false,
            char_x_key: 0,
        });
        cursor_y += height;
    }

    // A final <br> terminates its line; it does not create another ordinary
    // line box. Retain the editing host's caret placeholder only for editing.
    let editing_host = node.attributes.get("contenteditable").is_some_and(|value| {
        value.is_empty()
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("plaintext-only")
    });
    if ends_with_break && editing_host {
        let (ascent, descent) = strut_metrics(engine, node, font_px, root_font_px);
        let height = ascent + descent;
        line_cache.push(LayoutLine {
            text_start: text_offset,
            text_length: 0,
            x: content_x
                + if node.style.direction == Direction::RTL {
                    content_w
                } else {
                    0.0
                },
            y: cursor_y,
            width: 0.0,
            height,
            ascent,
            descent,
            extra_space_per_word: 0.0,
            text_x_offset: 0.0,
            visual_segments: Vec::new(),
            char_x: Vec::new(),
            has_clamped_continuation: false,
            char_x_key: 0,
        });
        cursor_y += height;
    }

    if let Some(limit) = node.style.line_clamp {
        let limit = limit as usize;
        if limit > 0 && line_cache.len() > limit {
            line_cache.truncate(limit);
            if let Some(last) = line_cache.last_mut() {
                last.has_clamped_continuation = true;
            }
            cursor_y = line_cache
                .last()
                .map(|line| line.y + line.height)
                .unwrap_or(content_y);
        }
    }

    // ── 5. Compute content height ──────────────────────────────────────────────
    let split_bottom_margin = if split_inline_flow && split_collapse_bottom {
        cursor_y -= split_previous_margin.value();
        split_previous_margin
    } else { crate::types::CollapsedMarginGroup::default() };
    let inline_h = (cursor_y - content_y).max(0.0);
    // Only a BFC root contains its floats. In normal flow they can extend
    // beyond this box and constrain following siblings.
    let float_bottom = if !has_parent_fc {
        if let Some(ref fc) = float_ctx {
            let offset = content_y - fc.origin_y;
            fc.floats
                .iter()
                .map(|f| (f.clear - offset).max(0.0))
                .fold(0.0f32, f32::max)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let raw_h = inline_h.max(float_bottom);
    let (min_h, max_h) =
        content_box_height_clamps(engine, sizing_style, rbox, font_px, root_font_px);
    let content_h = match rbox.content_height {
        Some(h) => h,
        None if node.has_height_containment() => {
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
        }
        None => raw_h,
    };
    let content_h = content_h.max(min_h).min(max_h);

    // A preferred ratio supplies a height, not a content-clipping constraint.
    // CSS Sizing 4 gives non-scrollable, non-replaced boxes an automatic
    // content minimum in the ratio-dependent axis.
    let content_h = if rbox.content_height.is_none() {
        if let Some(ratio) = node.style.aspect_ratio {
            if ratio > 0.0 {
                (box_content_w / ratio).max(0.0).max(min_h).min(max_h)
            } else {
                content_h
            }
        } else {
            content_h
        }
    } else {
        content_h
    };

    let content_h = if ratio_content_minimum { content_h.max(raw_h.min(max_h)) } else { content_h };

    set_box_rects(
        node,
        box_content_x,
        content_y,
        box_content_w,
        content_h,
        rbox,
        margin_left,
        margin_right,
    );
    if split_inline_flow {
        node.layout.set_collapsed_margin_groups(
            crate::types::CollapsedMarginGroup::from_margin(rbox.margin_top).adjoining(split_first_margin),
            crate::types::CollapsedMarginGroup::from_margin(rbox.margin_bottom).adjoining(split_bottom_margin),
        );
    }
    if let Some(last_line) = line_cache.last() {
        node.layout.baseline = last_line.y + last_line.ascent;
    }
    node.layout.line_cache = line_cache;
    node.layout.inline_runs = runs;

    // Keep visible inline overflow available to an ancestor scroll container.
    let natural_w = node
        .layout
        .line_cache
        .iter()
        .map(|line| line.x + line.width - content_x)
        .fold(content_w, f32::max);
    node.layout.scroll_width = natural_w;
    node.layout.scroll_height = raw_h.max(content_h);

    // ── 6. Position atomic inline-block children ──────────────────────────────
    //    Separate pass after all lines are built (mirrors C++ post-loop pass)
    for (path, rect) in atomic_pos {
        if let Some(target) = resolve_path_mut(node, &path) {
            // Shift child rects to final position
            let dx = rect.x - target.layout.margin_rect.x;
            let dy = rect.y - target.layout.margin_rect.y;
            crate::layout::shift_rects(target, dx, dy);
            if target.style.position == Position::Relative {
                let child_font_px = target.style.font_size_px(font_px, root_font_px);
                crate::layout::block::apply_relative_offset(
                    engine,
                    target,
                    child_font_px,
                    content_w,
                    root_font_px,
                );
            }
        }
    }

    // ── 6a. Static positions for absolute/fixed inline descendants ──────────
    for (path, sx, sy) in out_of_flow_static_pos {
        if let Some(target) = resolve_path_mut(node, &path) {
            target.layout.abs_static_x = Some(sx);
            target.layout.abs_static_x_is_right_edge = is_rtl;
            target.layout.abs_static_y = Some(sy);
        }
    }

    // ── 6b. Position non-atomic inline element fragments ─────────────────────
    reset_unfragmented_inline_whitespace(
        node, &mut Vec::new(), &inline_fragment_rects,
        content_x, content_y, font_px, root_font_px,
    );
    for (index, child) in node.effective_children_mut().iter_mut().enumerate() {
        if child.used_display() == Display::Inline
            && !inline_fragment_rects.contains_key(&[index][..])
        {
            reset_empty_inline_flow_box(child, content_x, content_y, font_px, root_font_px);
        }
    }
    if let Some(sources) = client_rect_sources.as_mut() {
        for (path, fragments) in &inline_fragment_rects {
            if sources.owners.contains_key(path) && let Some(first) = fragments.first() {
                sources.origins.insert(path.clone(), (first.x, first.y));
            }
        }
    }
    publish_inline_fragments(engine, node, inline_fragment_rects, font_px, content_w, root_font_px);
    if let Some(sources) = client_rect_sources {
        publish_split_client_rect_sources(node, sources);
    }

    crate::layout::block::align_flow_content(node, raw_h, content_h);
    if let Some(last_line) = node.layout.line_cache.last() {
        node.layout.baseline = last_line.y + last_line.ascent;
    }

    // ── 7. Absolutely/fixed positioned children ────────────────────────────────
    //    Inline containers can still be containing blocks for absolutely-positioned
    //    children (e.g. a `position:relative` div whose only visible in-flow content
    //    is text while its absolutely-placed children are out-of-flow).
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        node.layout.padding_rect
    } else {
        engine.pos_cb.get()
    };
    let eff2 = crate::layout::grid::collect_grid_children(node);
    let abs_paths2: Vec<Vec<usize>> = eff2
        .into_iter()
        .filter(|path| {
            let c = crate::layout::grid::grid_child_ref(node, path);
            matches!(c.style.position, Position::Absolute | Position::Fixed)
        })
        .collect();
    for path in &abs_paths2 {
        let fallback_static_x = node.layout.line_cache.last().map(|line| {
            if node.style.direction == Direction::RTL {
                line.x
            } else {
                line.x + line.width
            }
        });
        let child = crate::layout::grid::grid_child_mut(node, path);
        // Record static position: where this element would sit in normal flow
        // at the inline cursor after laid-out in-flow content.
        if child.layout.abs_static_x.is_none() {
            let static_x = fallback_static_x.unwrap_or(content_x);
            child.layout.abs_static_x = Some(static_x);
            child.layout.abs_static_x_is_right_edge = is_rtl;
        }
        if child.layout.abs_static_y.is_none() {
            child.layout.abs_static_y = Some(content_y);
        }
        let had_static_x = child.layout.abs_static_x.is_some();
        let had_static_y = child.layout.abs_static_y.is_some();
        layout_positioned(engine, child, containing_rect, font_px, root_font_px);
        if crate::layout::block::place_outside_marker(node, path, font_px, root_font_px) { continue; }
        let child = crate::layout::grid::grid_child_mut(node, path);
        let all_auto = child.style.left.is_auto()
            && child.style.right.is_auto()
            && child.style.top.is_auto()
            && child.style.bottom.is_auto();
        if all_auto
            && matches!(child.style.position, Position::Absolute)
            && !had_static_x
            && !had_static_y
        {
            let dx = containing_rect.x - child.layout.border_rect.x;
            let dy = containing_rect.y - child.layout.border_rect.y;
            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                crate::layout::shift_rects(child, dx, dy);
            }
        }
    }

    // Lay out positioned descendants of inline children (e.g. ::after pseudo-elements on inline <i>)
    for child in positioned_inline_children(node) {
        if matches!(child.used_display(), Display::Inline) {
            let child_font_px = child.style.font_size_px(font_px, root_font_px);
            let child_cb = if crate::layout::establishes_positioned_containing_block(child) {
                child.layout.padding_rect
            } else {
                containing_rect
            };
            layout_positioned_descendants(engine, child, child_cb, child_font_px, root_font_px);
        }
    }

    let (scroll_w, scroll_h) = crate::layout::scroll_extents_from_children(
        engine, node, content_x, content_y,
        node.layout.scroll_width, node.layout.scroll_height,
    );
    node.layout.scroll_width = scroll_w;
    node.layout.scroll_height = scroll_h;
    super::clamp_scroll_offsets(node, content_w, content_h);
    node.layout.layout_dirty = false;
    node.layout.last_containing_width = content_w;
    node.layout.last_containing_height = c.available_height;
    node.layout.margin_rect.h
}

#[cfg(test)]
mod inline_flow_align_content_tests {
    use super::*;

    fn source(alignment: &str, reference: bool, short: bool) -> String {
        let inline_alignment = if reference { "normal" } else { alignment };
        let height = if short { "height:12px;min-height:12px" } else { "min-height:60px" };
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
            main{{display:flex;align-items:flex-start;gap:8px}}\
            .action{{display:inline-block;width:84px;padding:6px 10px;{height};background:#ddecf4;align-content:{alignment}}}\
            .inline{{align-content:{inline_alignment}}}.icon{{display:inline-block;position:relative;bottom:2px;right:1px}}\
            svg{{display:inline-block;width:16px;height:16px;vertical-align:middle}}\
            .nested{{display:flex;align-items:center;gap:3px}}\
            </style><main><a id=text class='action inline'>Neutral action words</a>\
            <span id=graphic class='action inline'><span class=icon><svg viewBox='0 0 16 16'><path fill='#226644' d='M2 2H14V14H2Z'/></svg></span> Icon</span>\
            <a id=nested class=action><span class=nested><svg viewBox='0 0 16 16'><path fill='#884422' d='M2 2H14V14H2Z'/></svg><span>Nested</span></span></a></main>")
    }

    fn signature(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (&node.tag, &node.text, node.layout.border_rect,
            node.layout.padding_rect, node.layout.content_rect, node.layout.margin_rect,
            node.layout.baseline, &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.text_x_offset, line.extra_space_per_word].map(f32::to_bits),
                &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children() { signature(child, out); }
    }

    fn run(alignment: &str, reference: bool, short: bool, scale: f32, tiled: bool)
        -> Vec<(Vec<String>, Vec<u8>)> {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        renderer.use_tiles = tiled;
        let mut doc = crate::parse_html(&source(alignment, reference, short));
        let mut result = Vec::new();
        for (width, height) in [(420.0, 180.0), (220.0, 260.0), (460.0, 200.0)] {
            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            let engine = renderer.layout_engine();
            engine.scale = scale;
            engine.viewport_h = height;
            engine.layout(&mut doc, width);
            let mut snapshot = Vec::new();
            for id in ["text", "graphic", "nested"] {
                let key = doc.query_selector(&format!("#{id}")).unwrap();
                let node = doc.get_box_by_id_mut(key).unwrap();
                assert_eq!([node.layout.resolved_pad_top, node.layout.resolved_pad_right,
                    node.layout.resolved_pad_bottom, node.layout.resolved_pad_left], [6.0, 10.0, 6.0, 10.0]);
                if reference && id != "nested" {
                    // The pre-existing block formatter is the translation oracle
                    // for a normal inline formatter's already placed line subject.
                    let natural_h = node.layout.line_cache.last().unwrap().y
                        + node.layout.line_cache.last().unwrap().height
                        - node.layout.content_rect.y;
                    let align = match alignment {
                        "center" => AlignContent::Center,
                        "end" => AlignContent::FlexEnd,
                        "space-evenly" => AlignContent::SpaceEvenly,
                        _ => AlignContent::Stretch,
                    };
                    std::sync::Arc::make_mut(&mut node.style).align_content = align;
                    let content_h = node.layout.content_rect.h;
                    crate::layout::block::align_flow_content(node, natural_h, content_h);
                    let last = node.layout.line_cache.last().unwrap();
                    node.layout.baseline = last.y + last.ascent;
                    // The reference translates after layout's finalization;
                    // restore the same canonical non-box SVG descendants.
                    crate::layout::clear_layout_inert_svg_subtrees(node, false);
                }
                if id != "nested" {
                    assert!(!node.layout.line_cache.is_empty(), "exercise the inline-only formatter");
                    let line = &node.layout.line_cache[0];
                    let natural_h: f32 = node.layout.line_cache.iter().map(|line| line.height).sum();
                    let spare = (node.layout.content_rect.h - natural_h).max(0.0);
                    let expected = match alignment {
                        "center" | "space-evenly" => spare / 2.0,
                        "end" => spare,
                        _ => 0.0,
                    };
                    assert_eq!(line.y, node.layout.content_rect.y + expected);
                    if short { assert_eq!(expected, 0.0, "overflow must remain reachable"); }
                    if id == "graphic" {
                        let icon = node.effective_children().iter().find(|child|
                            child.attributes.get("class").is_some_and(|class| class == "icon")).unwrap();
                        let fragment = icon.layout.border_rect;
                        assert!(fragment.w > 0.0 && fragment.h > 0.0);
                    }
                }
                signature(node, &mut snapshot);
            }
            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (height * scale) as u32).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut pixels, scale);
            result.push((snapshot, pixels.data().to_vec()));
            if reference {
                for id in ["text", "graphic"] {
                    let key = doc.query_selector(&format!("#{id}")).unwrap();
                    let node = doc.get_box_by_id_mut(key).unwrap();
                    std::sync::Arc::make_mut(&mut node.style).align_content = AlignContent::Stretch;
                }
            }
        }
        result
    }

    #[test]
    fn inline_flow_align_content_matches_block_translation_geometry_pixels_resize() {
        for alignment in ["normal", "center", "end", "space-evenly"] {
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let actual = run(alignment, false, false, scale, tiled);
                    let expected = run(alignment, true, false, scale, tiled);
                    for (step, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                        assert_eq!(actual.0, expected.0, "geometry {alignment}/DPR{scale}/tiles{tiled}/step{step}");
                        assert!(actual.1 == expected.1, "pixels {alignment}/DPR{scale}/tiles{tiled}/step{step}; first difference {:?}",
                            actual.1.iter().zip(&expected.1).position(|(a, b)| a != b));
                    }
                }
            }
        }
    }

    #[test]
    fn inline_flow_align_content_overflow_matches_normal_placement() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let centered = run("center", false, true, scale, tiled);
                let normal = run("normal", false, true, scale, tiled);
                for (actual, expected) in centered.iter().zip(&normal) {
                    assert_eq!(actual.0, expected.0);
                    assert!(actual.1 == expected.1, "overflow pixels DPR{scale}/tiles{tiled}");
                }
            }
        }
    }
}

fn publish_inline_fragments(
    engine: &LayoutEngine,
    node: &mut WebCore,
    fragments: impl IntoIterator<Item = (Vec<usize>, Vec<Rect>)>,
    font_px: f32,
    content_w: f32,
    root_font_px: f32,
) {
    let mut relative_paths = Vec::new();
    for (path, rects) in fragments {
        if let Some(target) = resolve_path_mut(node, &path) {
            target.layout.client_rect_publication = None;
            if (target.style.is_inline_level() || target.tag == "anonymous-block")
                && !matches!(target.style.display,
                    Display::InlineBlock | Display::InlineFlex | Display::InlineGrid)
            {
                let mut rect = rects.first().copied().unwrap_or_default();
                for fragment in rects.iter().skip(1) {
                    union_rect(&mut rect, fragment);
                }
                let child_font_px = target.style.font_size_px(font_px, root_font_px);
                let rb = if target.tag == "br" { ResolvedBox::default() }
                    else { engine.res_box(&target.style, child_font_px, 0.0, root_font_px) };
                target.layout.content_rect = rect;
                target.layout.box_fragments = rects;
                // These fragments belong to the ancestor's paragraph. A prior
                // block layout must not leave another copy of their text behind.
                if !has_in_flow_block_children(target) {
                    target.layout.line_cache.clear();
                    target.layout.inline_runs.clear();
                    target.layout.inline_input_key = 0;
                }
                target.layout.resolved_pad_top = rb.padding_top;
                target.layout.resolved_pad_right = rb.padding_right;
                target.layout.resolved_pad_bottom = rb.padding_bottom;
                target.layout.resolved_pad_left = rb.padding_left;
                target.layout.resolved_border_top = rb.border_top;
                target.layout.resolved_border_right = rb.border_right;
                target.layout.resolved_border_bottom = rb.border_bottom;
                target.layout.resolved_border_left = rb.border_left;
                target.layout.resolved_margin_top = rb.margin_top;
                target.layout.resolved_margin_right = rb.margin_right;
                target.layout.resolved_margin_bottom = rb.margin_bottom;
                target.layout.resolved_margin_left = rb.margin_left;
                target.layout.padding_rect = Rect::new(rect.x - rb.padding_left,
                    rect.y - rb.padding_top, rect.w + rb.padding_left + rb.padding_right,
                    rect.h + rb.padding_top + rb.padding_bottom);
                target.layout.border_rect = Rect::new(target.layout.padding_rect.x - rb.border_left,
                    target.layout.padding_rect.y - rb.border_top,
                    target.layout.padding_rect.w + rb.border_left + rb.border_right,
                    target.layout.padding_rect.h + rb.border_top + rb.border_bottom);
                target.layout.margin_rect = Rect::new(target.layout.border_rect.x - rb.margin_left,
                    target.layout.border_rect.y - rb.margin_top,
                    target.layout.border_rect.w + rb.margin_left + rb.margin_right,
                    target.layout.border_rect.h + rb.margin_top + rb.margin_bottom);
                target.layout.scroll_width = target.layout.content_rect.w;
                target.layout.scroll_height = target.layout.content_rect.h;
                if target.tag != "br" && target.style.position == Position::Relative {
                    relative_paths.push((path, child_font_px));
                }
            }
        }
    }
    // Assign every paragraph-space base rectangle before translating any
    // subtree. Descendant shifts must precede their ancestors' shifts.
    relative_paths.sort_unstable_by(|(a, _), (b, _)|
        b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    for (path, child_font_px) in relative_paths {
        if let Some(target) = resolve_path_mut(node, &path) {
            crate::layout::block::apply_relative_offset(engine, target,
                child_font_px, content_w, root_font_px);
        }
    }
}

#[cfg(test)]
mod rtl_inline_visual_placement_tests {
    use super::*;

    #[test]
    fn rtl_inline_visual_empty_boundaries_follow_shaped_runs_without_changing_text() {
        let hebrew = "&#1488;&#1489;&#1490;";
        for (direction, before, after, middle_owner, middle_right) in [
            ("rtl", hebrew, hebrew, "before", false),
            ("ltr", "ABC", hebrew, "before", true),
            ("rtl", "ABC", hebrew, "after", true),
            ("rtl", hebrew, "ABC", "before", false),
            ("ltr", hebrew, "ABC", "after", false),
            ("ltr", "ABC", "DEF", "before", true),
        ] {
            let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
            for position in 0..3 {
                let mut body = [String::new(), format!("<a id=before href='#before'>{before}</a>"),
                    String::new(), format!("<a id=after href='#after'>{after}</a>"), String::new()];
                let style = format!("<style>body{{margin:0;font:20px/40px sans-serif}}#host{{direction:{direction}}}a{{color:black;text-decoration:none}}</style>");
                let control = format!("{style}<div id=host>{}</div>", body.concat());
                body[position * 2] = "<span id=empty></span>".into();
                let mut actual = crate::parse_html(&format!("{style}<div id=host>{}</div>", body.concat()));
                let mut reference = crate::parse_html(&control);
                for scale in [1.0, 1.5, 2.0] {
                    layout(&mut renderer, &mut reference, 420.0, scale);
                    layout(&mut renderer, &mut actual, 420.0, scale);
                    for id in ["before", "after"] {
                        assert_eq!(node(&actual, id).layout.border_rect, node(&reference, id).layout.border_rect,
                            "{direction} position={position}: an empty inline must not move text");
                    }
                    let line = &node(&actual, "host").layout.line_cache[0];
                    let reference_line = &node(&reference, "host").layout.line_cache[0];
                    assert_eq!(line.char_x, reference_line.char_x, "empty inline must preserve caret geometry");
                    assert_eq!(format!("{:?}", line.visual_segments), format!("{:?}", reference_line.visual_segments));
                    let (owner, right) = match position {
                        0 => ("before", before == hebrew),
                        1 => (middle_owner, middle_right),
                        _ => ("after", after != hebrew),
                    };
                    let anchor = node(&actual, owner).layout.border_rect;
                    let expected = if right { anchor.right() } else { anchor.x };
                    let rects = actual.get_client_rects(node(&actual, "empty").node_id);
                    assert_eq!(rects.len(), 1);
                    assert_eq!(rects[0].w, 0.0);
                    assert!(rects[0].h > 0.0);
                    assert!((rects[0].x - expected).abs() < 0.02,
                        "{direction} position={position} DPR={scale}: empty {rects:?}, expected source boundary {expected}");
                    let before_rect = node(&actual, "before").layout.border_rect;
                    assert_eq!(crate::layout::hit_test::hit_test_link(&actual.root,
                        (before_rect.x + before_rect.w / 2.0, before_rect.y + before_rect.h / 2.0), 0).as_deref(),
                        Some("#before"), "a zero-width owner must not steal its neighbor's hit target");
                }
            }
        }
    }

    #[test]
    fn rtl_inline_visual_empty_boundaries_beside_atomic_keep_owner_and_caret_geometry() {
        let hebrew = "&#1488;&#1489;&#1490;&#1491;";
        let control = source([hebrew; 3], true);
        let with_empty = control.replace("<i id=atom></i>",
            "<span id=empty-before></span><i id=atom></i><span id=empty-after></span>");
        assert_ne!(with_empty, control);
        let mut actual = crate::parse_html(&with_empty);
        let mut reference = crate::parse_html(&control);
        let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
        for scale in [1.0, 1.5, 2.0] {
            for width in [720.0, 620.0, 720.0] {
                layout(&mut renderer, &mut reference, width, scale);
                layout(&mut renderer, &mut actual, width, scale);
                let atom = node(&actual, "atom").layout.margin_rect;
                for (id, expected) in [("empty-before", atom.right()), ("empty-after", atom.x)] {
                    let rects = actual.get_client_rects(node(&actual, id).node_id);
                    assert_eq!(rects.len(), 1);
                    assert_eq!(rects[0].w, 0.0);
                    assert!((rects[0].x - expected).abs() < 0.02,
                        "{id} DPR={scale}: {rects:?}, atomic margin box {atom:?}");
                }
                for id in ["one", "two", "three", "atom"] {
                    assert_eq!(node(&actual, id).layout.border_rect, node(&reference, id).layout.border_rect,
                        "{id}: empty inline must not alter bidi object/edge placement");
                    assert_eq!(actual.get_client_rects(node(&actual, id).node_id),
                        reference.get_client_rects(node(&reference, id).node_id));
                }
                let line = &node(&actual, "host").layout.line_cache[0];
                let reference_line = &node(&reference, "host").layout.line_cache[0];
                assert_eq!(line.char_x, reference_line.char_x);
                assert_eq!(format!("{:?}", line.visual_segments), format!("{:?}", reference_line.visual_segments));
            }
        }
    }

    #[test]
    fn rtl_inline_visual_empty_non_atomic_inline_does_not_change_object_bidi_order() {
        let text = |start, length, width| InlineItem {
            kind: InlineItemKind::Text { text_start: start, text_len: length,
                path: vec![0], tab_stop: None }, advance: width,
            ascent: 12.0, descent: 4.0, height: 16.0, is_space: false,
            breakable: false, break_after: false, hang_at_line_end: false,
            inline_box_end: false, emergency_break: EmergencyBreak::None,
        };
        let mut atom = text(0, 0, 17.0);
        atom.kind = InlineItemKind::Atomic { path: vec![1], display: Display::InlineBlock };
        let mut empty = text(0, 0, 0.0);
        empty.kind = InlineItemKind::InlineBox { path: vec![2], has_decoration: false, source_offset: 4 };
        let baseline = vec![text(0, 4, 20.0), atom, text(4, 3, 30.0)];
        let flat = "\u{05d0}\u{05d1}ABC";
        let resolve = |items: &[InlineItem]| {
            let mut line = LayoutLine { text_length: flat.len(), ..Default::default() };
            resolve_bidi_line(flat, &mut line, Direction::RTL, UnicodeBidi::Normal);
            let parts = bidi_inline_parts(flat, &mut line, items, Direction::RTL, UnicodeBidi::Normal).unwrap();
            let order = parts.iter().map(|part| {
                assert!(!matches!(items[part.item].kind, InlineItemKind::InlineBox { .. }),
                    "an empty non-atomic inline must not become a bidi object character");
                (part.source, part.level, part.group,
                    matches!(items[part.item].kind, InlineItemKind::Atomic { .. }))
            }).collect::<Vec<_>>();
            assert_eq!(order.iter().filter(|entry| entry.3).count(), 1,
                "only the actual atomic box supplies a neutral object");
            (order, format!("{:?}", line.visual_segments))
        };
        let expected = resolve(&baseline);
        for index in 0..=baseline.len() {
            let mut actual = baseline.clone();
            actual.insert(index, empty.clone());
            assert_eq!(resolve(&actual), expected, "empty inline at logical index {index}");
        }
    }

    #[test]
    fn rtl_inline_visual_eligibility_keeps_even_text_and_admits_object_induced_odd_runs() {
        let text = InlineItem { kind: InlineItemKind::Text { text_start: 0, text_len: 3,
            path: vec![0], tab_stop: None }, advance: 30.0, ascent: 12.0, descent: 4.0,
            height: 16.0, is_space: false, breakable: false, break_after: false,
            hang_at_line_end: false, inline_box_end: false, emergency_break: EmergencyBreak::None };
        let mut edge = text.clone();
        edge.kind = InlineItemKind::Text { text_start: 0, text_len: 0, path: vec![0], tab_stop: None };
        edge.advance = 5.0;
        for direction in [Direction::LTR, Direction::RTL] {
            let mut line = LayoutLine { text_length: 3, width: 35.0, ..Default::default() };
            resolve_bidi_line("ABC", &mut line, direction, UnicodeBidi::Normal);
            let before = format!("{:?}", line.visual_segments);
            assert!(bidi_inline_parts("ABC", &mut line, &[edge.clone(), text.clone()],
                direction, UnicodeBidi::Normal).is_none());
            assert_eq!(format!("{:?}", line.visual_segments), before,
                "ordinary even-only lines must retain their legacy geometry");
        }
        let mut atom = text.clone();
        atom.kind = InlineItemKind::Atomic { path: vec![1], display: Display::InlineBlock };
        atom.advance = 17.0;
        let mut line = LayoutLine { text_length: 3, width: 47.0, ..Default::default() };
        resolve_bidi_line("ABC", &mut line, Direction::RTL, UnicodeBidi::Normal);
        assert!(line.visual_segments.iter().all(|segment| segment.level & 1 == 0));
        let parts = bidi_inline_parts("ABC", &mut line, &[atom, text], Direction::RTL, UnicodeBidi::Normal)
            .expect("a leading neutral object in an RTL base needs its resolved object level");
        assert!(parts.iter().any(|part| part.source.is_none() && part.level & 1 != 0));
        assert!(parts.iter().any(|part| part.source == Some((0, 3))));
    }

    fn source(words: [&str; 3], atomic: bool) -> String {
        let last = if atomic {
            format!("<span id=before-atom>{}</span><i id=atom></i><span id=after-atom>{}</span>", words[2], words[2])
        } else { words[2].to_owned() };
        format!(r#"<style>
            html {{ scrollbar-width:none }}
            body {{ margin:0;background:white;font:20px/52px sans-serif }}
            #oracle {{ width:40px;height:20px;margin:10px;background:rgba(0,0,0,.5) }}
            #host {{ direction:rtl;margin:40px 24px 0;position:relative;left:.25px;top:.25px }}
            a {{ margin-left:11px;margin-right:17px;padding:8px 12px;
                 line-height:24px;background:rgba(0,0,0,.5);color:black;text-decoration:none }}
            .child {{ margin-left:4px;margin-right:7px;padding:0 2px;border-left:1px solid }}
            #two::after {{ content:'\25bc';font-size:14px;margin-left:4px;margin-right:7px;padding:0 2px }}
            #atom {{ display:inline-block;width:17px;height:12px;margin-left:3px;margin-right:5px;background:blue }}
            </style><div id=oracle></div><div id=host><a id=one href='#one'>{}<span class=child>&#9660;</span></a><a id=two href='#two'>{}</a><a id=three href='#three'>{last}</a></div>"#, words[0], words[1])
    }

    fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
        doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap()
    }

    fn layout(renderer: &mut crate::Renderer, doc: &mut Document, width: f32, scale: f32) {
        doc.device_pixel_ratio = scale;
        let engine = renderer.layout_engine();
        engine.scale = scale;
        engine.viewport_h = 240.0;
        engine.layout(doc, width);
        doc.rebuild_node_index();
    }

    #[test]
    fn rtl_inline_visual_three_links_keep_intrinsic_width_client_rects_and_carets() {
        let arabic = "&#1593;&#1585;&#1576;&#1610;";
        let hebrew = "&#1488;&#1489;&#1490;&#1491;";
        for words in [[arabic; 3], [hebrew; 3], [arabic, hebrew, arabic]] {
            let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
            let mut doc = crate::parse_html(&source(words, false));
            for scale in [1.0, 1.5, 2.0] {
                for width in [640.0, 520.0, 640.0] {
                    layout(&mut renderer, &mut doc, width, scale);
                    let host = node(&doc, "host");
                    assert_eq!(host.layout.line_cache.len(), 1);
                    let line = &host.layout.line_cache[0];
                    assert!(line.visual_segments.iter().any(|segment| segment.level & 1 != 0),
                        "real Arabic/Hebrew must exercise odd-level placement");
                    let mut previous_left = host.layout.content_rect.right();
                    for id in ["one", "two", "three"] {
                        let link = node(&doc, id);
                        let rects = doc.get_client_rects(link.node_id);
                        assert_eq!(rects.len(), 1, "{id}: one contiguous RTL link, {rects:?}");
                        let rect = rects[0];
                        let expected_width = renderer.layout_engine()
                            .max_content_width_of_content(link, 20.0, 16.0) + 24.0;
                        assert!((rect.w - expected_width).abs() < 0.1,
                            "{id}: source intrinsic width {expected_width}, published {rect:?}, DPR={scale}");
                        assert!(rect.right() <= previous_left + 0.1,
                            "{id}: adjacent RTL links overlap: {rect:?}, previous left {previous_left}");
                        previous_left = rect.x;
                        let point = (rect.x + rect.w / 2.0, rect.y + 3.0);
                        assert_eq!(crate::layout::hit_test::hit_test_link(&doc.root, point, 0).as_deref(),
                            Some(format!("#{id}").as_str()), "{id}: fragment/hit-test ownership");
                        // Interior Arabic/Hebrew carets avoid the ambiguous
                        // shared boundary between two differently styled runs.
                        let flat = collect_flat_text(host);
                        for run in &host.layout.inline_runs {
                            if run.path.first().copied().and_then(|index| host.children.get(index))
                                .is_none_or(|owner| owner.node_id != link.node_id) { continue; }
                            let Some(text) = flat.get(run.text_offset..run.text_offset + run.length) else { continue; };
                            if let Some((offset, _)) = text.char_indices().nth(1) {
                                let x = crate::layout::hit_test::get_caret_x(&flat,
                                    &host.layout.inline_runs, line, run.text_offset + offset);
                                assert!(x >= rect.x - 0.1 && x <= rect.right() + 0.1,
                                    "{id}: caret {x} escaped its canonical client rectangle {rect:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn rtl_inline_visual_atomic_neutral_keeps_object_between_rtl_text_and_inside_link() {
        let hebrew = "&#1488;&#1489;&#1490;&#1491;";
        let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
        let mut doc = crate::parse_html(&source([hebrew; 3], true));
        for scale in [1.0, 1.5, 2.0] {
            layout(&mut renderer, &mut doc, 720.0, scale);
            let atom = node(&doc, "atom");
            let before = node(&doc, "before-atom").layout.border_rect;
            let after = node(&doc, "after-atom").layout.border_rect;
            let link = node(&doc, "three").layout.border_rect;
            assert_eq!(atom.layout.content_rect.w, 17.0);
            assert!(after.right() <= atom.layout.margin_rect.x + 0.1,
                "logical trailing RTL text must be visually left of neutral atom");
            assert!(atom.layout.margin_rect.right() <= before.x + 0.1,
                "neutral atom must be visually left of logical leading RTL text");
            assert!(atom.layout.margin_rect.x >= link.x && atom.layout.margin_rect.right() <= link.right());
            let point = (atom.layout.border_rect.x + 8.0, atom.layout.border_rect.y + 4.0);
            assert_eq!(crate::layout::hit_test::hit_test_link(&doc.root, point, 0).as_deref(), Some("#three"));
            assert_eq!(doc.get_client_rects(node(&doc, "three").node_id).len(), 1,
                "an inline object must not split the enclosing link's client rectangle");
        }
    }

    #[test]
    fn rtl_inline_visual_disjoint_bidi_owner_keeps_foreign_glyph_outside_fragments() {
        let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
        let mut doc = crate::parse_html(r#"<style>
            body { margin:0;font:20px/40px sans-serif }
            #host { direction:rtl;width:500px }
            #owner { padding:0 12px }
            #atom { display:inline-block;width:17px;height:12px }
            #split { background:rgba(0,0,0,.5) }
            </style><div id=host><span id=owner><i id=atom></i><span id=split>&#1488;&#1489;A</span>B</span></div>"#);
        for scale in [1.0, 1.5, 2.0] {
            layout(&mut renderer, &mut doc, 640.0, scale);
            let split = node(&doc, "split");
            let rects = doc.get_client_rects(split.node_id);
            assert_eq!(rects.len(), 2, "Hebrew and A are visually separated by foreign B: {rects:?}");
            assert_eq!(rects[0].y, rects[1].y);
            assert!(rects[0].x > rects[1].right(), "do not merge through foreign text: {rects:?}");
            assert_eq!(split.layout.box_fragments.len(), 2);
        }
    }

    #[test]
    fn rtl_inline_visual_three_links_backgrounds_cover_once_and_leave_own_margin_gaps() {
        let words = ["&#1593;&#1585;&#1576;&#1610;", "&#1488;&#1489;&#1490;&#1491;", "&#1593;&#1585;&#1576;&#1610;"];
        for scale in [1.0, 1.5, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
                renderer.use_tiles = tiled;
                let mut doc = crate::parse_html(&source(words, false));
                layout(&mut renderer, &mut doc, 640.0, scale);
                let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                let pixel = |x: f32, y: f32| {
                    let index = (((y * scale).floor() as u32 * pixels.width()
                        + (x * scale).floor() as u32) * 4) as usize;
                    &pixels.data()[index..index + 4]
                };
                let reference = node(&doc, "oracle").layout.border_rect;
                let expected = pixel(reference.x + 10.0, reference.y + 10.0).to_vec();
                assert!(expected[0] > 100 && expected[0] < 150 && expected[3] == 255);
                let mut previous = None;
                for id in ["one", "two", "three"] {
                    let rect = node(&doc, id).layout.border_rect;
                    let y = rect.y + 3.0;
                    for x in ((rect.x + 2.0) * scale).ceil() as u32..((rect.right() - 2.0) * scale).floor() as u32 {
                        let index = (((y * scale).floor() as u32 * pixels.width() + x) * 4) as usize;
                        assert_eq!(&pixels.data()[index..index + 4], expected.as_slice(),
                            "{id}: DPR={scale} tiled={tiled}, pixel ({x},{}) rect={rect:?}", (y * scale).floor());
                    }
                    if let Some(right_neighbor_left) = previous {
                        assert!(rect.right() < right_neighbor_left);
                        assert_eq!(pixel((rect.right() + right_neighbor_left) / 2.0, y), &[255,255,255,255],
                            "separate link margins must remain unpainted");
                    }
                    previous = Some(rect.x);
                }
            }
        }
    }
}

#[cfg(test)]
mod inline_fragment_publication_tests {
    use super::*;

    #[test]
    fn inline_descendant_margin_background_pixels_cover_once_and_exclude_own_margins() {
        for scale in [1.0, 1.5, 2.0] {
            for tiled in [false, true] {
                for direction in ["ltr", "rtl"] {
                    for generated in [false, true] {
                        let child = if generated { "" } else { "<span class=child>v</span>" };
                        let pseudo = if generated {
                            "#link::after{content:'v';margin-left:7px;margin-right:9px;padding:0 2px}"
                        } else { "" };
                        let html = format!(r#"<style>
                            html {{ scrollbar-width:none }}
                            body {{ margin:0; background:white; font:16px/50px 'Rune Cache Fixture' }}
                            #oracle {{ width:40px;height:20px;margin:10px;background:rgba(0,0,0,.5) }}
                            #host {{ margin:60px 24px 0;direction:{direction};position:relative;left:.25px;top:.25px }}
                            #link {{ margin:0 11px;padding:8px 12px;line-height:20px;background:rgba(0,0,0,.5) }}
                            .child {{ margin-left:7px;margin-right:9px;padding:0 2px }}
                            {pseudo}</style><div id=oracle></div><div id=host><a id=link>US{child}</a></div>"#);
                        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                        renderer.use_tiles = tiled;
                        let mut doc = crate::parse_html(&html);
                        let engine = renderer.layout_engine();
                        engine.scale = scale;
                        engine.viewport_h = 160.0;
                        engine.layout(&mut doc, 320.0);
                        let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (160.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        let link = doc.find_webcore(doc.get_element_by_id("link").unwrap()).unwrap();
                        let rect = link.layout.border_rect;
                        let pixel = |x: u32, y: u32| {
                            let index = ((y * pixels.width() + x) * 4) as usize;
                            &pixels.data()[index..index + 4]
                        };
                        let oracle = doc.find_webcore(doc.get_element_by_id("oracle").unwrap()).unwrap();
                        let oracle_rect = oracle.layout.border_rect;
                        assert_eq!((oracle_rect.w, oracle_rect.h), (40.0, 20.0));
                        assert!(oracle_rect.right() <= rect.x || rect.right() <= oracle_rect.x
                            || oracle_rect.bottom() <= rect.y || rect.bottom() <= oracle_rect.y,
                            "reference and tested background must not overlap: oracle={oracle_rect:?}, link={rect:?}");
                        let oracle_x = ((oracle_rect.x + oracle_rect.w / 2.0) * scale).floor() as u32;
                        let oracle_y = ((oracle_rect.y + oracle_rect.h / 2.0) * scale).floor() as u32;
                        assert!(oracle_x < pixels.width() && oracle_y < pixels.height(),
                            "reference rectangle must be in the painted viewport: {oracle_rect:?}");
                        let expected = pixel(oracle_x, oracle_y).to_vec();
                        assert!(expected[0] > 100 && expected[0] < 150 && expected[3] == 255,
                            "oracle must be one translucent fill over white: {expected:?}, rect={oracle_rect:?}, sample=({oracle_x},{oracle_y}), scale={scale}, tiled={tiled}");
                        // Top padding has no glyph ink. Its full interior band
                        // must match one fill, including all descendant margins.
                        let y = ((rect.y + 3.0) * scale).floor() as u32;
                        let start = ((rect.x + 2.0) * scale).ceil() as u32;
                        let end = ((rect.right() - 2.0) * scale).floor() as u32;
                        assert!(end > start + (20.0 * scale) as u32);
                        for x in start..end {
                            assert_eq!(pixel(x, y), expected.as_slice(),
                                "scale={scale} tiled={tiled} direction={direction} generated={generated} at ({x},{y}) rect={rect:?}");
                        }
                        for x in [rect.x - 3.0, rect.right() + 3.0] {
                            assert_eq!(pixel((x * scale).floor() as u32, y), &[255,255,255,255],
                                "owner's own margins must stay outside its background");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn descendant_inline_margins_fill_owner_fragment_but_not_child_border_box() {
        let mut doc = crate::parse_html(r#"<style>
            body { margin:0; font:14px/50px monospace }
            #link { padding:8px 12px; line-height:18px }
            #child { margin-left:4px; margin-right:3px; padding:0 2px; border:1px solid }
            </style><div id=host><a id=link>U.S.<span id=child>v</span></a></div>"#);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 600.0);
        let node = |id| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
        let owner = node("link");
        let child = node("child");
        assert_eq!(owner.layout.box_fragments.len(), 1);
        let content = owner.layout.box_fragments[0];
        let line = &node("host").layout.line_cache[0];
        assert!((content.w + 24.0 - line.width).abs() < 0.01);
        assert!(content.x <= child.layout.border_rect.x - 4.0 + 0.01);
        assert!((content.right() - child.layout.border_rect.right() - 3.0).abs() < 0.01,
            "the descendant's trailing margin is inside the parent content fragment");
        let rects = doc.get_client_rects(child.node_id);
        assert_eq!(rects.len(), 1);
        assert!((rects[0].w - child.layout.border_rect.w).abs() < 0.01,
            "child client rectangle must still exclude its own margins");
    }

    #[test]
    fn disjoint_visual_inline_fragments_are_not_blanket_merged() {
        let mut fragments = std::collections::HashMap::new();
        let path = [0];
        let first = Rect::new(10.0, 5.0, 20.0, 16.0);
        let second = Rect::new(50.0, 5.0, 15.0, 16.0);
        add_inline_fragment(&mut fragments, &path, first);
        add_inline_fragment(&mut fragments, &path, second);
        assert_eq!(fragments.get(path.as_slice()).unwrap(), &[first, second],
            "separated visual runs must not paint the intervening content");
    }

    #[test]
    fn generated_pseudo_edges_keep_originating_inline_fragment_continuous() {
        for decoration in ["slice", "clone"] {
            for pseudo in ["before", "after"] {
                let mut doc = crate::parse_html(&format!(r#"<style>
                    body {{ margin:0; font:14px/50px monospace }}
                    #host {{ width:400px }}
                    #link {{ padding:8px 12px; line-height:18px;
                        background:rgba(255,255,255,.2); border-radius:4px;
                        box-decoration-break:{decoration} }}
                    #link::{pseudo} {{ content:'\25bc'; font-size:9px;
                        margin-left:4px; margin-right:3px; padding:0 2px;
                        border-left:1px solid }}
                    </style><div id=host><a id=link><span>U.S.</span></a></div>"#));
                let mut engine = LayoutEngine::new();
                for width in [600.0, 500.0, 600.0] {
                    engine.layout(&mut doc, width);
                    let host = doc.find_webcore(doc.get_element_by_id("host").unwrap()).unwrap();
                    let id = doc.get_element_by_id("link").unwrap();
                    let link = doc.find_webcore(id).unwrap();
                    assert_eq!(host.layout.line_cache.len(), 1);
                    assert_eq!(link.layout.box_fragments.len(), 1,
                        "{decoration} ::{pseudo}: generated spacing belongs inside the anchor: {:?}",
                        link.layout.box_fragments);
                    let line = &host.layout.line_cache[0];
                    let content = link.layout.box_fragments[0];
                    assert!((content.w + 24.0 - line.width).abs() < 0.01,
                        "{decoration} ::{pseudo}: fragment must include pseudo margins/padding/border: {content:?}, line width {}",
                        line.width);
                    let rects = doc.get_client_rects(id);
                    assert_eq!(rects.len(), 1, "{decoration} ::{pseudo}: no same-line seam");
                    assert!((rects[0].w - line.width).abs() < 0.01);
                }
            }
        }
    }

    fn fixture(relative: bool) -> WebCore {
        let mut style = ComputedStyle::default();
        style.display = Display::Inline;
        style.font_family = "Rune Cache Fixture, serif".into();
        style.font_size = CssLength::Px(20.0);
        let mut text = WebCore::new("#text");
        text.node_id = 4;
        text.text = "nested words wrap across several lines".into();
        text.style = std::sync::Arc::new(style.clone());
        let mut child = WebCore::new("span");
        child.node_id = 3;
        let mut child_style = style.clone();
        if relative {
            child_style.position = Position::Relative;
            child_style.left = CssLength::Px(-2.0);
            child_style.top = CssLength::Px(7.0);
        }
        child.style = std::sync::Arc::new(child_style);
        child.children.push(text);
        let mut parent = WebCore::new("span");
        parent.node_id = 2;
        let mut parent_style = style.clone();
        if relative {
            parent_style.position = Position::Relative;
            parent_style.left = CssLength::Px(3.0);
            parent_style.top = CssLength::Px(-5.0);
        }
        parent.style = std::sync::Arc::new(parent_style);
        parent.children.push(child);
        let mut peer = WebCore::new("span");
        peer.node_id = 5;
        peer.text = " sibling".into();
        peer.style = std::sync::Arc::new(style.clone());
        let mut root = WebCore::new("div");
        root.node_id = 1;
        style.display = Display::Block;
        root.style = std::sync::Arc::new(style);
        root.children = vec![parent, peer];
        root
    }

    fn assert_shifted(actual: Rect, base: Rect, dx: f32, dy: f32) {
        assert_eq!([actual.x, actual.y, actual.w, actual.h].map(f32::to_bits),
            [base.x + dx, base.y + dy, base.w, base.h].map(f32::to_bits));
    }

    #[test]
    fn inline_fragment_publication_nested_relative_offsets_ignore_opposing_entry_orders() {
        let engine = LayoutEngine::new();
        let entries = vec![
            (vec![0], vec![Rect::new(10.0, 20.0, 10.0, 10.0), Rect::new(8.0, 35.0, 20.0, 10.0)]),
            (vec![0, 0], vec![Rect::new(12.0, 22.0, 8.0, 10.0)]),
            (vec![0, 0, 0], vec![Rect::new(14.0, 24.0, 6.0, 10.0)]),
            (vec![1], vec![Rect::new(80.0, 20.0, 10.0, 10.0)]),
        ];
        let mut roots = [fixture(true), fixture(true)];
        for turn in 0..8 {
            for (index, root) in roots.iter_mut().enumerate() {
                let mut ordered = entries.clone();
                if (turn + index) % 2 != 0 { ordered.reverse(); }
                publish_inline_fragments(&engine, root, ordered, 20.0, 200.0, 16.0);
                for (path, base, dx, dy) in [
                    (&[0][..], Rect::new(8.0, 20.0, 20.0, 25.0), 3.0, -5.0),
                    (&[0, 0][..], Rect::new(12.0, 22.0, 8.0, 10.0), 1.0, 2.0),
                    (&[0, 0, 0][..], Rect::new(14.0, 24.0, 6.0, 10.0), 1.0, 2.0),
                    (&[1][..], Rect::new(80.0, 20.0, 10.0, 10.0), 0.0, 0.0),
                ] {
                    let target = resolve_path(root, path).unwrap();
                    for rect in [target.layout.content_rect, target.layout.padding_rect,
                        target.layout.border_rect, target.layout.margin_rect] {
                        assert_shifted(rect, base, dx, dy);
                    }
                }
                for (path, bases) in &entries {
                    let target = resolve_path(root, path).unwrap();
                    let (dx, dy) = if path.as_slice() == [0] { (3.0, -5.0) }
                        else if path[0] == 0 { (1.0, 2.0) } else { (0.0, 0.0) };
                    assert_eq!(target.layout.box_fragments.len(), bases.len());
                    for (actual, base) in target.layout.box_fragments.iter().zip(bases) {
                        assert_shifted(*actual, *base, dx, dy);
                    }
                }
            }
        }
    }

    #[test]
    fn inline_fragment_publication_nested_relative_relayouts_preserve_accumulated_offsets() {
        let mut fonts = cache_test_font_system(false);
        for scale in [1.0, 2.0] {
            let mut doc = crate::parse_html("");
            doc.root = fixture(true);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts as *mut _);
            engine.scale = scale;
            engine.viewport_h = 1000.0;
            for width in [200.0, 64.0, 140.0, 64.0, 200.0] {
                let mut base = crate::parse_html("");
                base.root = fixture(false);
                let mut reference = LayoutEngine::new();
                reference.font_system = Some(&mut fonts as *mut _);
                reference.scale = scale;
                reference.viewport_h = 1000.0;
                reference.layout_geometry(&mut base, width, 16.0);
                doc.root.layout.layout_dirty = true;
                engine.layout_geometry(&mut doc, width, 16.0);
                assert!(!doc.root.layout.line_cache.is_empty());
                for (path, dx, dy) in [(&[0][..], 3.0, -5.0), (&[0, 0][..], 1.0, 2.0),
                    (&[0, 0, 0][..], 1.0, 2.0), (&[1][..], 0.0, 0.0)] {
                    let actual = resolve_path(&doc.root, path).unwrap();
                    let expected = resolve_path(&base.root, path).unwrap();
                    assert!(actual.layout.content_rect.w > 0.0, "must have real fragment geometry");
                    for (actual, expected) in [
                        (actual.layout.content_rect, expected.layout.content_rect),
                        (actual.layout.padding_rect, expected.layout.padding_rect),
                        (actual.layout.border_rect, expected.layout.border_rect),
                        (actual.layout.margin_rect, expected.layout.margin_rect),
                    ] { assert_shifted(actual, expected, dx, dy); }
                    assert_eq!(actual.layout.box_fragments.len(), expected.layout.box_fragments.len());
                    for (actual, expected) in actual.layout.box_fragments.iter().zip(&expected.layout.box_fragments) {
                        assert_shifted(*actual, *expected, dx, dy);
                    }
                }
                assert_eq!(doc.root.layout.line_cache.len(), base.root.layout.line_cache.len());
                for (actual, expected) in doc.root.layout.line_cache.iter().zip(&base.root.layout.line_cache) {
                    assert_eq!((actual.text_start, actual.text_length), (expected.text_start, expected.text_length));
                    assert_eq!([actual.x, actual.y, actual.width, actual.height, actual.ascent, actual.descent]
                        .map(f32::to_bits), [expected.x, expected.y, expected.width, expected.height,
                            expected.ascent, expected.descent].map(f32::to_bits));
                    assert_eq!(actual.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        expected.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
                }
            }
        }
    }
}

fn reset_unfragmented_inline_whitespace(
    node: &mut WebCore,
    path: &mut Vec<usize>,
    fragments: &std::collections::HashMap<Vec<usize>, Vec<Rect>>,
    x: f32,
    y: f32,
    parent_font_px: f32,
    root_font_px: f32,
) {
    for (index, child) in node.effective_children_mut().iter_mut().enumerate() {
        if child.used_display() != Display::Inline
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || child.style.float != Float::None
            || is_atomic_inline_replaced(child)
        {
            continue;
        }
        path.push(index);
        // Collapsed text without a current fragment has no geometry. Retaining
        // its previous paragraph bounds manufactures overflow after a resize.
        if child.is_text_node() && !fragments.contains_key(path.as_slice()) {
            reset_empty_inline_flow_box(child, x, y, parent_font_px, root_font_px);
        } else if !child.is_text_node() {
            let font_px = child.style.font_size_px(parent_font_px, root_font_px);
            reset_unfragmented_inline_whitespace(
                child, path, fragments, x, y, font_px, root_font_px,
            );
        }
        path.pop();
    }
}

fn reset_empty_inline_flow_box(
    node: &mut WebCore,
    x: f32,
    y: f32,
    parent_font_px: f32,
    root_font_px: f32,
) {
    if !is_empty_inline_flow_box(node) {
        return;
    }

    node.layout.content_rect = Rect::new(x, y, 0.0, 0.0);
    node.layout.padding_rect = node.layout.content_rect;
    node.layout.border_rect = node.layout.content_rect;
    node.layout.margin_rect = node.layout.content_rect;
    node.layout.box_fragments.clear();
    node.layout.client_rect_publication = None;
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.scroll_width = 0.0;
    node.layout.scroll_height = 0.0;
    node.layout.scroll_left = 0.0;
    node.layout.scroll_top = 0.0;
    node.layout.layout_dirty = false;

    let child_font_px = node.style.font_size_px(parent_font_px, root_font_px);
    for child in node.effective_children_mut() {
        reset_empty_inline_flow_box(child, x, y, child_font_px, root_font_px);
    }
}

fn is_empty_inline_flow_box(node: &WebCore) -> bool {
    if node.is_text_node() {
        return matches!(node.style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap)
            && node.text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000c}'));
    }
    node.used_display() == Display::Inline
        && !node.is_text_node()
        && !is_atomic_inline_replaced(node)
        && node.tag != "br"
        && node.inline_text_source().trim().is_empty()
        && node.effective_children().iter().all(|child| {
            matches!(child.used_display(), Display::None)
                || matches!(child.style.position, Position::Absolute | Position::Fixed)
                || child.style.float != Float::None
                || is_empty_inline_flow_box(child)
        })
        && node.style.before_content.is_empty()
        && node.style.after_content.is_empty()
        && matches!(
            node.style.position,
            Position::Static | Position::Relative | Position::Sticky
        )
        && matches!(node.style.float, crate::types::Float::None)
}

// ─── Path resolution helpers ─────────────────────────────────────────────────

/// Follow a chain of child indices to find the target node (immutable).
fn resolve_path<'a>(root: &'a WebCore, path: &[usize]) -> Option<&'a WebCore> {
    let mut cur = root;
    for &idx in path {
        #[cfg(test)]
        record_inline_owner_fingerprint_work(0);
        if idx >= cur.effective_children().len() {
            return None;
        }
        cur = &cur.effective_children()[idx];
    }
    Some(cur)
}

/// Follow a chain of child indices to find the target node (mutable).
fn resolve_path_mut<'a>(root: &'a mut WebCore, path: &[usize]) -> Option<&'a mut WebCore> {
    let mut cur = root;
    for &idx in path {
        if idx >= cur.effective_children().len() {
            return None;
        }
        cur = &mut cur.effective_children_mut()[idx];
    }
    Some(cur)
}

// ─── Box rect helper ──────────────────────────────────────────────────────────

fn set_box_rects(
    node: &mut WebCore,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
    rbox: &ResolvedBox,
    margin_left: f32,
    margin_right: f32,
) {
    node.layout.content_rect = Rect::new(content_x, content_y, content_w, content_h);
    node.layout.padding_rect = Rect::new(
        content_x - rbox.padding_left,
        content_y - rbox.padding_top,
        content_w + rbox.padding_left + rbox.padding_right,
        content_h + rbox.padding_top + rbox.padding_bottom,
    );
    node.layout.border_rect = Rect::new(
        node.layout.padding_rect.x - rbox.border_left,
        node.layout.padding_rect.y - rbox.border_top,
        node.layout.padding_rect.w + rbox.border_left + rbox.border_right,
        node.layout.padding_rect.h + rbox.border_top + rbox.border_bottom,
    );
    // Match block box construction: negative margins reduce the outer extent;
    // the separate border rectangle retains the painted width.
    let mr_w = (node.layout.border_rect.w + margin_left + margin_right).max(0.0);
    let mr_h = (node.layout.border_rect.h + rbox.margin_top + rbox.margin_bottom)
        .max(node.layout.border_rect.h);
    node.layout.margin_rect = Rect::new(
        node.layout.border_rect.x - margin_left,
        node.layout.border_rect.y - rbox.margin_top,
        mr_w,
        mr_h,
    );
    node.layout.baseline = if node.used_display() == Display::InlineBlock {
        node.layout.border_rect.bottom() + rbox.margin_bottom
    } else {
        content_y + content_h
    };
    // Cache resolved values (same as build_box_rects in block.rs)
    node.layout.resolved_margin_top = rbox.margin_top;
    node.layout.resolved_margin_right = margin_right;
    node.layout.resolved_margin_bottom = rbox.margin_bottom;
    node.layout.resolved_margin_left = margin_left;
    node.layout.resolved_border_top = rbox.border_top;
    node.layout.resolved_border_right = rbox.border_right;
    node.layout.resolved_border_bottom = rbox.border_bottom;
    node.layout.resolved_border_left = rbox.border_left;
    node.layout.resolved_pad_top = rbox.padding_top;
    node.layout.resolved_pad_right = rbox.padding_right;
    node.layout.resolved_pad_bottom = rbox.padding_bottom;
    node.layout.resolved_pad_left = rbox.padding_left;
    node.layout.resolved_content_width = content_w;
    // Keep edges separate; the parent joins them when this box collapses through.
    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
}

fn layout_positioned_descendants(
    engine: &LayoutEngine,
    node: &mut WebCore,
    cb: Rect,
    font_px: f32,
    root_font_px: f32,
) {
    if node.has_css_replacement_image() { return; }
    let marker_placement = crate::layout::block::outside_marker_placement(node, font_px, root_font_px);
    for child in positioned_inline_children(node) {
        if matches!(child.used_display(), Display::None) {
            clear_layout_subtree(child);
            continue;
        }
        if matches!(child.style.position, Position::Absolute | Position::Fixed) {
            layout_positioned(engine, child, cb, font_px, root_font_px);
            if let Some(placement) = marker_placement { placement.place(child); }
        } else if matches!(child.used_display(), Display::Inline | Display::Contents) {
            let child_font_px = child.style.font_size_px(font_px, root_font_px);
            let child_cb = if crate::layout::establishes_positioned_containing_block(child) {
                child.layout.padding_rect
            } else {
                cb
            };
            layout_positioned_descendants(engine, child, child_cb, child_font_px, root_font_px);
        }
    }
    let rect = node.layout.content_rect;
    crate::layout::update_scroll_extents_from_children(
        engine, node, rect.x, rect.y, rect.w, rect.h,
    );
}

fn positioned_inline_children(node: &mut WebCore) -> &mut Vec<WebCore> {
    #[cfg(test)]
    if INLINE_SHADOW_POSITIONING_LIGHT_REFERENCE.with(|flag| flag.get()) {
        return &mut node.children;
    }
    // Inline item paths and published fragments use the composed children;
    // positioned layout must reach that same tree after fragment placement.
    node.effective_children_mut()
}

#[cfg(test)]
thread_local! {
    static INLINE_SHADOW_POSITIONING_LIGHT_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod inline_shadow_caption_tests {
    use super::*;

    fn light_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { INLINE_SHADOW_POSITIONING_LIGHT_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(INLINE_SHADOW_POSITIONING_LIGHT_REFERENCE.with(|flag| flag.replace(legacy)));
        run()
    }

    fn source(shadow: bool, positioned: bool, video: bool) -> String {
        let caption = |id, top, text| if positioned {
            format!("<p id='{id}' style='position:absolute;left:0;top:{top}px;width:170px;margin:0'>{text}</p>")
        } else {
            format!("<p id='{id}' style='margin:0;width:170px'>{text}</p>")
        };
        let media = if video { "<video id=media style='display:inline-block;width:48px;height:24px'></video>" }
            else { "" };
        let inner = format!("<span>anchor {media}</span>{}{}",
            caption("first", 36, "First neutral caption"), caption("second", 64, "Second neutral caption"));
        let inner = if shadow {
            format!("<template shadowrootmode=open><link rel=stylesheet href='https://example.test/pending.css'>{inner}</template>")
        } else { inner };
        let outer = format!("<span><x-card id=card style='display:inline;position:relative'>{inner}</x-card></span>");
        let outer = if shadow { format!("<template shadowrootmode=open>{outer}</template>") }
            else { outer };
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}</style><div id=before style='height:400px'></div><main id=flow><x-feed id=feed style='display:inline'>{outer}</x-feed></main>")
    }

    fn find<'a>(node: &'a WebCore, id: &str) -> &'a WebCore {
        if node.attributes.get("id").is_some_and(|value| value == id) { return node; }
        for child in node.effective_children() {
            if contains(child, id) { return find(child, id); }
        }
        panic!("missing composed node {id}");
    }

    fn contains(node: &WebCore, id: &str) -> bool {
        node.attributes.get("id").is_some_and(|value| value == id)
            || node.effective_children().iter().any(|child| contains(child, id))
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (&node.tag, &node.text,
            (node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect, node.layout.margin_rect),
            (node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height),
            &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                    segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>())));
        }
        for child in node.effective_children() { geometry(child, out); }
    }

    fn run(shadow: bool, positioned: bool, video: bool, failed: bool,
        legacy: bool, scale: f32, tiled: bool, widths: &[f32])
        -> Vec<(Vec<String>, Vec<u8>, Vec<u8>)> {
        light_reference(legacy, || {
            let mut fonts = cache_test_font_system(false);
            fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
            fonts.db_mut().set_serif_family("Rune Cache Fixture");
            let mut renderer = crate::Renderer::from_font_system(fonts);
            renderer.use_tiles = tiled;
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut renderer.font_system);
            engine.scale = scale;
            engine.viewport_h = 200.0;
            let mut doc = crate::parse_html(&source(shadow, positioned, video));
            let (sender, receiver) = std::sync::mpsc::channel::<crate::types::PendingStylesheetResult>();
            doc.pending_stylesheets = Some(receiver);
            // Pending and failed requests both leave the authored inline
            // positioning intact. No loader or network request is started.
            let _pending = if failed {
                drop(sender);
                doc.poll_pending_stylesheets();
                doc.loaded_linked_stylesheets.insert("https://example.test/pending.css".into(),
                    crate::css::Stylesheet::default());
                doc.refresh_shadow_linked_stylesheets();
                assert!(doc.pending_stylesheets.is_none());
                None
            } else { Some(sender) };
            let mut result = Vec::new();
            for &width in widths {
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.layout(&mut doc, width);
                let first = find(&doc.root, "first");
                let second = find(&doc.root, "second");
                if !legacy {
                    assert!(first.layout.content_rect.y >= 400.0);
                    assert!(second.layout.content_rect.y > first.layout.content_rect.y);
                    assert!(first.layout.content_rect.w > 0.0 && first.layout.content_rect.h > 0.0);
                    assert!(!first.layout.line_cache.is_empty());
                    assert!(!second.layout.line_cache.is_empty());
                    assert!(find(&doc.root, "flow").layout.content_rect.h > 0.0);
                    if video {
                        let media = find(&doc.root, "media");
                        assert!(media.layout.content_rect.y >= 400.0);
                        assert_eq!([media.layout.content_rect.w, media.layout.content_rect.h], [48.0, 24.0]);
                    }
                }
                let mut snapshot = Vec::new();
                geometry(&doc.root, &mut snapshot);
                let mut top = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut top, scale);
                if !legacy {
                    assert!(top.data().chunks_exact(4).all(|pixel| pixel == [255, 255, 255, 255]),
                        "below-fold captions/media must not paint at the viewport origin");
                }
                let mut full = tiny_skia::Pixmap::new((width * scale) as u32, (600.0 * scale) as u32).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut full, scale);
                if !legacy {
                    assert!(full.data().chunks_exact(4).any(|pixel| pixel != [255, 255, 255, 255]),
                        "below-fold content must actually paint when exposed");
                }
                result.push((snapshot, top.data().to_vec(), full.data().to_vec()));
            }
            result
        })
    }

    #[test]
    fn inline_shadow_captions_positioned_walk_reaches_composed_descendants() {
        let expected = run(false, true, false, false, false, 1.0, false, &[320.0]);
        let actual = run(true, true, false, false, false, 1.0, false, &[320.0]);
        assert_eq!(actual, expected, "composed and equivalent light layout must agree exactly");
        let legacy = run(true, true, false, false, true, 1.0, false, &[320.0]);
        assert_ne!(legacy[0].0, expected[0].0, "the regression must expose the old skipped shadow walk");
        assert_ne!(legacy[0].1, expected[0].1, "old unlaid captions painted at the viewport origin");
    }

    #[test]
    fn inline_shadow_captions_pending_failed_css_flow_video_resize_pixel_parity() {
        for positioned in [false, true] {
            for failed in [false, true] {
                for scale in [1.0, 2.0] {
                    for tiled in [false, true] {
                        let widths = [320.0, 180.0, 480.0];
                        let actual = run(true, positioned, true, failed, false, scale, tiled, &widths);
                        let expected = run(false, positioned, true, failed, false, scale, tiled, &widths);
                        assert_eq!(actual.len(), expected.len());
                        for (index, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                            assert_eq!(actual.0, expected.0,
                                "geometry: positioned={positioned}/failed={failed}/DPR={scale}/tiled={tiled}/width={}", widths[index]);
                            for (label, actual, expected) in [("top", &actual.1, &expected.1), ("full", &actual.2, &expected.2)] {
                                assert!(actual == expected,
                                    "{label} pixels: positioned={positioned}/failed={failed}/DPR={scale}/tiled={tiled}/width={}; first difference={:?}",
                                    widths[index], actual.iter().zip(expected).position(|(a,b)| a != b));
                            }
                        }
                    }
                }
            }
        }
    }
}

// ─── Line metrics ─────────────────────────────────────────────────────────────

/// Line metrics: the tallest ascent and deepest descent among the line's items
/// AND the strut, which is always present (CSS 2.1 §10.8). An empty line is
/// exactly the strut.
fn measure_metrics(
    engine: &LayoutEngine,
    root: &WebCore,
    items: &[InlineItem],
    strut_asc: f32,
    strut_desc: f32,
    font_px: f32,
    root_font_px: f32,
    owner_cache: &mut InlineOwnerMetricsCache,
) -> (f32, f32, f32) {
    let mut max_asc = strut_asc;
    let mut max_desc = strut_desc;
    let mut edge_aligned_h = 0.0f32;
    let mut bottom_aligned_h = 0.0f32;
    let mut previous_path: &[usize] = &[];
    for it in items {
        if matches!(it.kind, InlineItemKind::Break | InlineItemKind::Float { .. } | InlineItemKind::OutOfFlow { .. }) {
            continue;
        }
        if let InlineItemKind::Atomic { path, .. } = &it.kind {
            // Edge-aligned boxes constrain height without exporting their baseline.
            let alignment = resolve_path(root, path).map(|node| &node.style.vertical_align);
            if matches!(alignment, Some(VerticalAlign::Top | VerticalAlign::Bottom)) {
                edge_aligned_h = edge_aligned_h.max(it.height);
                if alignment == Some(&VerticalAlign::Bottom) {
                    bottom_aligned_h = bottom_aligned_h.max(it.height);
                }
                continue;
            }
        }
        let path = match &it.kind {
            InlineItemKind::ElementBreak { path } => &path[..path.len().saturating_sub(1)],
            InlineItemKind::Text { path, .. } | InlineItemKind::GeneratedEdge { path, .. } | InlineItemKind::Atomic { path, .. }
                | InlineItemKind::InlineBox { path, .. } => path.as_slice(),
            _ => &[],
        };
        let shared = previous_path.iter().zip(path).take_while(|(a, b)| a == b).count();
        for len in shared + 1..=path.len() {
            if let Some(metrics) = cached_inline_owner_metrics(engine, root, &path[..len],
                font_px, root_font_px, owner_cache)
            {
                max_asc = max_asc.max(metrics.line_ascent - metrics.baseline_offset);
                max_desc = max_desc.max(metrics.line_descent + metrics.baseline_offset);
            }
        }
        previous_path = path;
        if matches!(it.kind, InlineItemKind::InlineBox { .. }
            | InlineItemKind::Text { text_len: 0, .. } | InlineItemKind::GeneratedEdge { .. }) && it.height == 0.0
        {
            continue;
        }
        if it.ascent > max_asc {
            max_asc = it.ascent;
        }
        if it.descent > max_desc {
            max_desc = it.descent;
        }
    }
    let (base_h, line_asc, line_desc) = (max_asc + max_desc, max_asc, max_desc);
    let line_h = base_h.max(edge_aligned_h);
    let line_asc = line_asc.max(bottom_aligned_h - line_desc);
    (line_h, line_asc, line_h - line_asc)
}

#[derive(Clone, Copy)]
struct InlineOwnerMetrics {
    ascent: f32,
    descent: f32,
    baseline_offset: f32,
    line_ascent: f32,
    line_descent: f32,
}

type InlineOwnerMetricsCache = std::collections::HashMap<Vec<usize>, Option<InlineOwnerMetrics>>;

#[cfg(test)]
thread_local! {
    static INLINE_OWNER_FINGERPRINT_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static INLINE_OWNER_FINGERPRINT_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // [owner path edges, metric-cache probes]
    static INLINE_OWNER_FINGERPRINT_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
fn record_inline_owner_fingerprint_work(index: usize) {
    if INLINE_OWNER_FINGERPRINT_ACTIVE.with(|flag| flag.get()) {
        INLINE_OWNER_FINGERPRINT_WORK.with(|work| {
            let mut counts = work.get(); counts[index] += 1; work.set(counts);
        });
    }
}

#[cfg(test)]
struct InlineOwnerFingerprintWorkScope(bool);

#[cfg(test)]
impl InlineOwnerFingerprintWorkScope {
    fn enter() -> Self {
        Self(INLINE_OWNER_FINGERPRINT_ACTIVE.with(|flag| flag.replace(true)))
    }
}

#[cfg(test)]
impl Drop for InlineOwnerFingerprintWorkScope {
    fn drop(&mut self) {
        INLINE_OWNER_FINGERPRINT_ACTIVE.with(|flag| flag.set(self.0));
    }
}

struct InlineOwnerContext<'a> {
    owner: &'a WebCore,
    font_px: f32,
    vertical_align: &'a VerticalAlign,
}

impl<'a> InlineOwnerContext<'a> {
    fn root(owner: &'a WebCore, font_px: f32) -> Self {
        Self { owner, font_px, vertical_align: &VerticalAlign::Baseline }
    }

    fn child(&self, index: usize, root_font_px: f32) -> Option<Self> {
        #[cfg(test)]
        record_inline_owner_fingerprint_work(0);
        let owner = self.owner.effective_children().get(index)?;
        Some(Self {
            owner,
            font_px: owner.style.font_size_px(self.font_px, root_font_px),
            vertical_align: if owner.style.vertical_align == VerticalAlign::Baseline {
                self.vertical_align
            } else { &owner.style.vertical_align },
        })
    }
}

fn cached_inline_owner_metrics<'a>(
    engine: &LayoutEngine, root: &WebCore, path: &[usize], font_px: f32,
    root_font_px: f32, cache: &'a mut InlineOwnerMetricsCache,
) -> Option<&'a InlineOwnerMetrics> {
    #[cfg(test)]
    record_inline_owner_fingerprint_work(1);
    if !cache.contains_key(path) {
        #[cfg(test)]
        fragment_path_tests::record_metrics_key();
        #[cfg(test)]
        record_inline_owner_fingerprint_work(1);
        cache.insert(path.to_vec(), inline_owner_metrics(engine, root, path, font_px, root_font_px));
    }
    #[cfg(test)]
    record_inline_owner_fingerprint_work(1);
    cache.get(path).and_then(Option::as_ref)
}

fn inline_inputs_fingerprint(
    engine: &LayoutEngine, root: &WebCore, items: &[InlineItem], runs: &[InlineRun],
    font_px: f32, root_font_px: f32, cache: &mut InlineOwnerMetricsCache,
) -> u64 {
    use std::hash::{Hash, Hasher};
    #[cfg(test)]
    let _work_scope = InlineOwnerFingerprintWorkScope::enter();
    let reuse_context = true;
    #[cfg(test)]
    let reuse_context = !INLINE_OWNER_FINGERPRINT_BASELINE.with(|flag| flag.get());
    let mut previous_path: &[usize] = &[];
    let mut contexts = Vec::new();
    let mut key = std::collections::hash_map::DefaultHasher::new();
    let mut reusable = true;
    root.text.hash(&mut key);
    engine.scale.to_bits().hash(&mut key);
    root_font_px.to_bits().hash(&mut key);
    std::mem::discriminant(&root.style.direction).hash(&mut key);
    std::mem::discriminant(&root.style.unicode_bidi).hash(&mut key);
    std::mem::discriminant(&root.style.text_align).hash(&mut key);
    root.style.text_wrap.hash(&mut key);
    hash_inline_typography(&root.style, font_px,
        resolved_spacings(engine, &root.style, font_px, root_font_px), &mut key);
    if let Some(fs) = engine.font_system {
        font_paint_cache_scope(unsafe { &*fs }).hash(&mut key);
        inline_shaping_scope(unsafe { &*fs }).1.hash(&mut key);
    }
    for item in items {
        std::mem::discriminant(&item.kind).hash(&mut key);
        for value in [item.advance, item.ascent, item.descent, item.height] {
            value.to_bits().hash(&mut key);
        }
        item.is_space.hash(&mut key);
        item.breakable.hash(&mut key);
        item.break_after.hash(&mut key);
        item.hang_at_line_end.hash(&mut key);
        item.inline_box_end.hash(&mut key);
        std::mem::discriminant(&item.emergency_break).hash(&mut key);
        let path: &[usize] = match &item.kind {
            InlineItemKind::Text { path, text_start, text_len, tab_stop } => {
                text_start.hash(&mut key);
                text_len.hash(&mut key);
                if let Some(stop) = tab_stop {
                    stop.interval.to_bits().hash(&mut key);
                    stop.minimum.to_bits().hash(&mut key);
                }
                path
            }
            InlineItemKind::InlineBox { path, has_decoration, source_offset } => {
                has_decoration.hash(&mut key);
                source_offset.hash(&mut key);
                path
            }
            InlineItemKind::ElementBreak { path } => {
                path.hash(&mut key);
                &path[..path.len().saturating_sub(1)]
            }
            InlineItemKind::GeneratedEdge { path, source_start, source_end, trailing } => {
                source_start.hash(&mut key);
                source_end.hash(&mut key);
                trailing.hash(&mut key);
                path
            }
            InlineItemKind::Atomic { path, .. } | InlineItemKind::Block { path } | InlineItemKind::Float { path }
                | InlineItemKind::OutOfFlow { path } => path,
            InlineItemKind::Break => continue,
        };
        path.hash(&mut key);
        let shared = if reuse_context {
            previous_path.iter().zip(path).take_while(|(a, b)| a == b).count()
        } else { 0 };
        if reuse_context {
            if contexts.is_empty() && !path.is_empty() {
                contexts.push(Some(InlineOwnerContext::root(root, font_px)));
            }
            contexts.truncate(shared + 1);
        }
        for len in 1..=path.len() {
            if reuse_context {
                // Every shared prefix was already observed and cached by the
                // previous item; skipping it preserves first-encounter hashes.
                if len <= shared { continue; }
                let next = contexts.last().and_then(Option::as_ref)
                    .and_then(|context| context.child(path[len - 1], root_font_px));
                contexts.push(next);
            }
            let prefix = &path[..len];
            #[cfg(test)]
            record_inline_owner_fingerprint_work(1);
            if cache.contains_key(prefix) { continue; }
            let metrics = if reuse_context {
                let metrics = contexts[len].as_ref().and_then(|context|
                    inline_owner_metrics_for_context(engine, context, root_font_px));
                #[cfg(test)]
                {
                    fragment_path_tests::record_metrics_key();
                    record_inline_owner_fingerprint_work(1);
                }
                cache.insert(prefix.to_vec(), metrics);
                metrics
            } else {
                cached_inline_owner_metrics(engine, root, prefix, font_px,
                    root_font_px, cache).copied()
            };
            prefix.hash(&mut key);
            let owner = if reuse_context { contexts[len].as_ref().map(|context| context.owner) }
                else { resolve_path(root, prefix) };
            if let Some(owner) = owner {
                std::mem::discriminant(&owner.style.rare().box_decoration_break).hash(&mut key);
                owner.text.hash(&mut key);
                owner.style.before_content.hash(&mut key);
                owner.style.after_content.hash(&mut key);
                owner.attributes.get("lang").hash(&mut key);
                let owner_font = owner.style.font_size_px(font_px, root_font_px);
                hash_inline_typography(&owner.style, owner_font,
                    resolved_spacings(engine, &owner.style, owner_font, root_font_px), &mut key);
                if metrics.is_some() {
                    let rb = engine.res_box(&owner.style,
                        owner.style.font_size_px(font_px, root_font_px), 0.0, root_font_px);
                    for value in [rb.padding_left, rb.padding_right, rb.padding_top, rb.padding_bottom,
                        rb.border_left, rb.border_right, rb.border_top, rb.border_bottom,
                        rb.margin_left, rb.margin_right] {
                        value.to_bits().hash(&mut key);
                    }
                    // Relative/sticky offsets need their containing-block
                    // dependency resolved before whole-tail reuse is valid.
                    reusable &= owner.style.position == Position::Static;
                }
            }
            if let Some(metrics) = metrics {
                for value in [metrics.ascent, metrics.descent, metrics.line_ascent,
                    metrics.line_descent, metrics.baseline_offset] {
                    value.to_bits().hash(&mut key);
                }
            }
        }
        previous_path = path;
    }
    for run in runs {
        run.text_offset.hash(&mut key);
        run.length.hash(&mut key);
        let used_font = run.metrics.map_or(font_px, |metrics| metrics.font_size);
        let spacings = run.metrics.map_or_else(
            || resolved_spacings(engine, &run.style, used_font, root_font_px),
            |metrics| (metrics.letter_spacing, metrics.word_spacing));
        hash_inline_typography(&run.style, used_font, spacings, &mut key);
    }
    if reusable { key.finish().max(1) } else { 0 }
}

fn hash_inline_typography(
    style: &ComputedStyle, font_px: f32, spacings: (f32, f32), key: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;
    font_px.to_bits().hash(key);
    style.used_font_weight().value().hash(key);
    std::mem::discriminant(&style.font_style).hash(key);
    style.font_stretch.to_bits().hash(key);
    style.font_family.hash(key);
    // Equal advances do not imply equal glyphs or caret clusters. Tail reuse
    // must retain the shaping request, not only measured item dimensions.
    style.shaping_font_features().hash(key);
    style.font_synthesis().hash(key);
    spacings.0.to_bits().hash(key);
    spacings.1.to_bits().hash(key);
    std::mem::discriminant(&style.text_transform).hash(key);
}

fn inline_owner_metrics(
    engine: &LayoutEngine,
    root: &WebCore,
    path: &[usize],
    font_px: f32,
    root_font_px: f32,
) -> Option<InlineOwnerMetrics> {
    let mut context = InlineOwnerContext::root(root, font_px);
    for &index in path {
        context = context.child(index, root_font_px)?;
    }
    inline_owner_metrics_for_context(engine, &context, root_font_px)
}

fn inline_owner_metrics_for_context(
    engine: &LayoutEngine, context: &InlineOwnerContext<'_>, root_font_px: f32,
) -> Option<InlineOwnerMetrics> {
    let owner = context.owner;
    let vertical_align = context.vertical_align;
    if owner.is_text_node()
        || owner.style.display != Display::Inline
        || is_atomic_inline_replaced(owner)
        || matches!(
            vertical_align,
            VerticalAlign::Top | VerticalAlign::Bottom | VerticalAlign::Middle
        )
    {
        return None;
    }
    Some(inline_context_font_metrics(engine, context, root_font_px))
}

fn cached_line_break_metrics<'a>(
    engine: &LayoutEngine, root: &WebCore, path: &[usize], font_px: f32,
    root_font_px: f32, cache: &'a mut InlineOwnerMetricsCache,
) -> Option<&'a InlineOwnerMetrics> {
    // HTML's newline has the enclosing text context, not an independent box font.
    if !cache.contains_key(path) {
        let mut context = Some(InlineOwnerContext::root(root, font_px));
        for &index in &path[..path.len().saturating_sub(1)] {
            context = context.and_then(|owner| owner.child(index, root_font_px));
        }
        cache.insert(path.to_vec(), context.map(|context|
            inline_context_font_metrics(engine, &context, root_font_px)));
    }
    cache.get(path).and_then(Option::as_ref)
}

fn inline_context_font_metrics(
    engine: &LayoutEngine, context: &InlineOwnerContext<'_>, root_font_px: f32,
) -> InlineOwnerMetrics {
    let owner = context.owner;
    let owner_font_px = context.font_px;
    let vertical_align = context.vertical_align;
    let font_system = unsafe { engine.font_system.map(|fs| &mut *fs) };
    let (ascent, descent, _) = font_metrics_for_style(font_system, &owner.style, owner_font_px);
    let line_height = resolve_line_height(
        engine,
        &owner.style,
        owner_font_px,
        root_font_px,
    )
    .unwrap_or(ascent + descent);
    let (line_ascent, line_descent) = used_line_metrics(
        ascent, descent, line_height, &owner.style.line_height);
    let shift = vertical_align_shift(vertical_align, owner_font_px, line_height);
    let baseline_offset = if *vertical_align == VerticalAlign::Sub {
        shift
    } else {
        -shift
    };
    InlineOwnerMetrics {
        ascent,
        descent,
        baseline_offset,
        line_ascent,
        line_descent,
    }
}

fn inline_owner_fragment(rect: Rect, baseline: f32, metrics: &InlineOwnerMetrics) -> Rect {
    // Inline content edges use the owner's font, not its descendants' line or replaced boxes.
    Rect::new(
        rect.x,
        baseline + metrics.baseline_offset - metrics.ascent,
        rect.w,
        metrics.ascent + metrics.descent,
    )
}

fn publish_continuation_edges(
    plan: &InlineContinuationPlan, boundary: usize, leading: bool, rtl: bool,
    line: &LayoutLine, line_index: usize, root: &WebCore, engine: &LayoutEngine,
    font_px: f32, root_font_px: f32, scratch: &mut Vec<usize>, metrics: &mut InlineOwnerMetricsCache,
    fragments: &mut std::collections::HashMap<Vec<usize>, Vec<Rect>>,
    sources: &mut Option<SplitClientRectSources>,
) {
    scratch.clear();
    let mut active = plan.view(0).state(boundary).owner;
    while let Some(index) = active {
        scratch.push(index);
        active = plan.owners[index].parent;
    }
    let mut used = 0.0;
    for &index in scratch.iter().rev() {
        let owner = &plan.owners[index];
        let width = if leading { owner.leading } else { owner.trailing };
        let left = if leading != rtl { line.x + used }
            else { line.x + line.width - used - width };
        used += width;
        if width <= 0.0 { continue; }
        if let Some(sources) = sources.as_mut() {
            sources.source(line_index, boundary, if leading { line.text_start }
                else { (line.text_start + line.text_length).saturating_sub(1).max(line.text_start) }, None);
        }
        let rect = Rect::new(left, line.y, width, line.height);
        for len in 1..owner.path.len() {
            let path = &owner.path[..len];
            let fragment = cached_inline_owner_metrics(engine, root, path, font_px, root_font_px, metrics)
                .map_or(rect, |metrics| inline_owner_fragment(rect, line.y + line.ascent, metrics));
            add_inline_fragment_with_source(fragments, sources, path, fragment);
        }
    }
}

#[cfg(test)]
mod inline_owner_fragment_tests {
    use super::*;

    #[test]
    fn inline_owner_content_edges_ignore_descendant_height_and_leading() {
        let metrics = InlineOwnerMetrics {
            ascent: 18.0,
            descent: 4.0,
            baseline_offset: 0.0,
            line_ascent: 18.0,
            line_descent: 4.0,
        };
        for descendant in [
            Rect::new(8.0, 54.0, 28.0, 20.0),
            Rect::new(8.0, 52.0, 20.0, 23.0),
            Rect::new(8.0, 10.0, 20.0, 80.0),
        ] {
            let fragment = inline_owner_fragment(descendant, 74.0, &metrics);
            assert_eq!((fragment.x, fragment.w), (descendant.x, descendant.w));
            assert_eq!((fragment.y, fragment.h), (56.0, 22.0));
        }
        let raised = InlineOwnerMetrics {
            baseline_offset: -3.0,
            ..metrics
        };
        let fragment = inline_owner_fragment(Rect::new(0.0, 0.0, 20.0, 20.0), 74.0, &raised);
        assert_eq!((fragment.y, fragment.h), (53.0, 22.0));
        let lowered = InlineOwnerMetrics {
            baseline_offset: 3.0,
            ..raised
        };
        let fragment = inline_owner_fragment(Rect::new(0.0, 0.0, 20.0, 20.0), 74.0, &lowered);
        assert_eq!((fragment.y, fragment.h), (59.0, 22.0));
    }

    #[test]
    fn zero_font_inline_fragments_keep_used_origin_and_spacing() {
        let doc = crate::tests::harness::parse_and_layout(
            "<style>body{margin:24px;font:14px/21px sans-serif}
             #row{padding:8px;min-height:48px}
             span{font-size:0;line-height:32px}
             #spaced{letter-spacing:12px}</style>
             <div id=row><span id=spaced>ABCD</span><span id=empty>X</span></div>",
            800.0,
        );
        let row = crate::dom::query_selector(&doc.root, "#row").unwrap();
        let spaced = crate::dom::query_selector(&doc.root, "#spaced").unwrap();
        let empty = crate::dom::query_selector(&doc.root, "#empty").unwrap();
        assert_eq!(spaced.layout.content_rect.x, row.layout.content_rect.x);
        assert_eq!(spaced.layout.content_rect.w, 48.0);
        assert_eq!(spaced.layout.content_rect.h, 0.0);
        assert!(spaced.layout.content_rect.y >= row.layout.content_rect.y);
        assert_eq!(empty.layout.content_rect.x, spaced.layout.content_rect.right());
        assert_eq!((empty.layout.content_rect.w, empty.layout.content_rect.h), (0.0, 0.0));
        assert!(!spaced.layout.box_fragments.is_empty());
        assert!(!empty.layout.box_fragments.is_empty());
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct InlineClientRectOrder {
    paragraph: usize,
    line: usize,
    item: usize,
    byte: usize,
}

enum PendingClientRectSource {
    Inline { rect: Rect, order: InlineClientRectOrder, bidi_start: Option<usize> },
    Descendant { path: Box<[usize]>, expected_node_id: u32, order: InlineClientRectOrder },
}

impl PendingClientRectSource {
    fn order(&self) -> InlineClientRectOrder {
        match self { Self::Inline { order, .. } | Self::Descendant { order, .. } => *order }
    }
}

#[derive(Default)]
struct SplitClientRectSources {
    owners: std::collections::HashMap<Vec<usize>, Vec<PendingClientRectSource>>,
    origins: std::collections::HashMap<Vec<usize>, (f32, f32)>,
    current: InlineClientRectOrder,
    bidi_start: Option<usize>,
    ordered_inline: bool,
    // Paint segments split around spacing; canonical bidi runs do not.
    visual_groups: std::collections::HashMap<(usize, usize), usize>,
}

impl SplitClientRectSources {
    fn new() -> Self { Self::default() }

    fn source(&mut self, line: usize, item: usize, byte: usize, bidi_start: Option<usize>) {
        self.current.line = line;
        self.current.item = item;
        self.current.byte = byte;
        self.bidi_start = bidi_start;
    }
}

#[cfg(test)]
mod split_inline_client_rect_tests {
    use super::*;

    #[test]
    fn rtl_inline_visual_canonical_run_identity_unites_spacing_not_disjoint_bidi() {
        let mut root = WebCore::new("div");
        let mut owner = WebCore::new("span");
        owner.node_id = 7;
        std::sync::Arc::make_mut(&mut owner.style).display = Display::Inline;
        root.children.push(owner);
        root.layout.line_cache.push(LayoutLine { visual_segments: vec![
            VisualSegment { logical_start: 0, length: 2, level: 1, x: 0.0, width: 10.0 },
            VisualSegment { logical_start: 2, length: 2, level: 1, x: 14.0, width: 6.0 },
            VisualSegment { logical_start: 4, length: 1, level: 2, x: 30.0, width: 8.0 },
        ], ..Default::default() });
        let mut fragments = std::collections::HashMap::new();
        let mut source = SplitClientRectSources { ordered_inline: true, ..Default::default() };
        source.visual_groups.insert((0, 0), 0);
        source.visual_groups.insert((0, 2), 0);
        source.visual_groups.insert((0, 4), 4);
        let mut sources = Some(source);
        for (ordinal, run, rect) in [
            (0, 0, Rect::new(0.0, 0.0, 10.0, 16.0)),
            (1, 2, Rect::new(10.0, 0.0, 4.0, 16.0)),
            (2, 2, Rect::new(14.0, 0.0, 6.0, 16.0)),
            (3, 4, Rect::new(30.0, 0.0, 8.0, 16.0)),
        ] {
            sources.as_mut().unwrap().source(0, ordinal, run, Some(run));
            add_inline_fragment_with_source(&mut fragments, &mut sources, &[0], rect);
        }
        publish_split_client_rect_sources(&mut root, sources.unwrap());
        assert_eq!(root.children[0].layout.box_fragments, vec![
            Rect::new(0.0, 0.0, 20.0, 16.0), Rect::new(30.0, 0.0, 8.0, 16.0)],
            "paint-only splits must not create AA seams, and real bidi gaps must survive");
    }

    fn fixture(extra: &str) -> (crate::Renderer, crate::Document) {
        let renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let doc = crate::parse_html(&format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}#host{{width:480px}}#block{{height:30px;background:blue}}{extra}</style><div id=host><span id=outer>A<span id=owner>B<div id=block></div>C</span>D</span></div>"));
        (renderer, doc)
    }

    fn layout(renderer: &mut crate::Renderer, doc: &mut crate::Document, width: f32) {
        let engine = renderer.layout_engine();
        engine.viewport_h = 600.0;
        engine.layout(doc, width);
        doc.rebuild_node_index();
    }

    #[test]
    fn split_inline_client_rects_include_block_in_content_order_without_paint_changes() {
        let (mut renderer, mut doc) = fixture("");
        layout(&mut renderer, &mut doc, 600.0);
        let block = doc.get_element_by_id("block").unwrap();
        let block_rect = doc.get_node(block).unwrap().layout.border_rect;
        for name in ["owner", "outer"] {
            let id = doc.get_element_by_id(name).unwrap();
            let fragments = doc.get_node(id).unwrap().layout.box_fragments.clone();
            let rects = doc.get_client_rects(id);
            let index = rects.iter().position(|rect| *rect == block_rect).expect("intervening block box");
            assert!(index > 0 && index + 1 < rects.len(), "prefix/block/suffix order: {rects:?}");
            let bounds = doc.get_bounding_client_rect(id).unwrap();
            assert!(bounds.w >= block_rect.w && bounds.y <= block_rect.y && bounds.bottom() >= block_rect.bottom());
            assert_eq!(doc.get_node(id).unwrap().layout.box_fragments, fragments);
        }
    }

    #[test]
    fn split_inline_client_rects_apply_ancestor_transform_once() {
        let (mut renderer, mut doc) = fixture("#host{transform:translate(17px,23px)}");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let expected = crate::types::transformed_rect(doc.get_node(block).unwrap().layout.border_rect,
            doc.client_rect_transform(owner).unwrap());
        assert!(doc.get_client_rects(owner).contains(&expected));
    }

    #[test]
    fn split_inline_client_rects_keep_logical_order_when_blocks_overlap() {
        let (mut renderer, mut doc) = fixture("#block{position:relative;top:-40px}");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let block_rect = doc.get_node(block).unwrap().layout.border_rect;
        let rects = doc.get_client_rects(owner);
        let index = rects.iter().position(|rect| *rect == block_rect).unwrap();
        assert!(index > 0 && index + 1 < rects.len());
        assert!(rects[index].y < rects[index - 1].y, "content order is not geometric order");
    }

    #[test]
    fn split_inline_client_rects_clear_after_block_becomes_inline() {
        let (mut renderer, mut doc) = fixture("");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        assert!(doc.get_node(owner).unwrap().layout.client_rect_publication.is_some());
        doc.set_attribute(block, "style", "display:inline");
        layout(&mut renderer, &mut doc, 600.0);
        assert!(doc.get_node(owner).unwrap().layout.client_rect_publication.is_none());
    }

    #[test]
    fn split_inline_client_rect_sources_preserve_overlapping_paragraphs_in_shared_publication() {
        let mut root = WebCore::new("span");
        std::sync::Arc::make_mut(&mut root.style).display = Display::Inline;
        let mut child = WebCore::new("div");
        child.node_id = 42;
        root.children.push(child);
        let mut fragments = std::collections::HashMap::new();
        let mut sources = Some(SplitClientRectSources::new());
        let before = Rect::new(0.0, 0.0, 10.0, 20.0);
        let after = Rect::new(10.0, 0.0, 15.0, 20.0);
        add_inline_fragment_with_source(&mut fragments, &mut sources, &[], before);
        record_split_block_client_rects(&root, &[0], sources.as_mut().unwrap());
        add_inline_fragment_with_source(&mut fragments, &mut sources, &[], after);
        root.layout.box_fragments = fragments.remove(&Vec::new()).unwrap();
        assert_eq!(root.layout.box_fragments.len(), 1, "legacy geometric merge exposes the regression");
        publish_split_client_rect_sources(&mut root, sources.unwrap());
        assert_eq!(root.layout.box_fragments, vec![before, after],
            "separate paragraphs must retain separate paint and CSSOM boxes");
        let entries = root.layout.client_rect_publication.as_deref().unwrap().sources.as_deref().unwrap();
        assert!(matches!(entries, [ClientRectSource::InlineFragment { index: 0, .. },
            ClientRectSource::DescendantBox { .. }, ClientRectSource::InlineFragment { index: 1, .. }]));
    }

    #[test]
    fn split_inline_client_rect_sources_leave_ordinary_inline_unallocated() {
        let (mut renderer, mut doc) = fixture("#block{display:inline}");
        layout(&mut renderer, &mut doc, 600.0);
        for name in ["host", "outer", "owner", "block"] {
            let id = doc.get_element_by_id(name).unwrap();
            assert!(doc.get_node(id).unwrap().layout.client_rect_publication.is_none());
        }
    }

    #[test]
    fn split_inline_client_rects_contents_rtl_and_warm_resize_match_cold() {
        for width in [600.0, 240.0, 600.0] {
            let extra = "#outer{display:contents}#host{width:100%;direction:rtl}";
            let (mut renderer, mut warm) = fixture(extra);
            layout(&mut renderer, &mut warm, 480.0);
            layout(&mut renderer, &mut warm, width);
            let (mut cold_renderer, mut cold) = fixture(extra);
            layout(&mut cold_renderer, &mut cold, width);
            let owner = warm.get_element_by_id("owner").unwrap();
            let cold_owner = cold.get_element_by_id("owner").unwrap();
            assert_eq!(warm.get_client_rects(owner), cold.get_client_rects(cold_owner));
            let block = warm.get_element_by_id("block").unwrap();
            assert!(warm.get_client_rects(owner).contains(&warm.get_node(block).unwrap().layout.border_rect));
        }
    }

    #[test]
    fn split_inline_client_rects_expand_anonymous_boxes_and_keep_zero_area() {
        let (mut renderer, mut doc) = fixture("");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let block_node = doc.get_node(block).unwrap().clone();
        let expected = block_node.layout.border_rect;
        let mut zero = WebCore::new("div");
        zero.node_id = u32::MAX;
        zero.layout.border_rect = Rect::new(17.0, 91.0, 0.0, 0.0);
        let zero_rect = zero.layout.border_rect;
        let mut inner = WebCore::new("anonymous-block");
        inner.node_id = 0;
        inner.children = vec![block_node, zero];
        let mut outer = WebCore::new("anonymous-block");
        outer.node_id = 0;
        outer.children.push(inner);
        let node = doc.find_webcore_mut(owner).unwrap();
        node.children = vec![outer];
        node.layout.client_rect_publication = Some(Box::new(InlineClientRectPublication { sources: Some(vec![ClientRectSource::DescendantBox {
            path: vec![0].into_boxed_slice(), expected_node_id: 0,
        }].into_boxed_slice()), ..Default::default() }));
        doc.rebuild_node_index();
        assert_eq!(doc.get_client_rects(owner), vec![expected, zero_rect]);
    }

    #[test]
    fn split_inline_client_rects_forced_break_keeps_one_owner_fragment_per_line() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = crate::parse_html("<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#host{width:400px}#owner{border:2px solid red;padding:0 3px}#atom{display:inline-block;width:20px;height:16px}#block{height:20px}</style><div id=host><span id=owner>A<i id=atom></i>B<br id=break>C<span id=empty></span><div id=block></div>D</span></div>");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let block = doc.get_element_by_id("block").unwrap();
        let paint_fragments = doc.get_node(owner).unwrap().layout.box_fragments.clone();
        assert_eq!(paint_fragments.len(), 3, "no extra BR-end fragment may paint an owner border");
        let rects = doc.get_client_rects(owner);
        assert_eq!(rects.len(), 4, "first line, second line, block, final line: {rects:?}");
        assert_eq!(rects[2], doc.get_node(block).unwrap().layout.border_rect);
        assert!(rects[0].w > 20.0 && rects[0].y < rects[1].y);
        for name in ["break", "empty"] {
            let id = doc.get_element_by_id(name).unwrap();
            let rects = doc.get_client_rects(id);
            assert_eq!(rects.len(), 1, "genuine empty/BR box must survive: {name}");
            assert_eq!(rects[0].w, 0.0);
        }
        assert_eq!(doc.get_node(owner).unwrap().layout.box_fragments, paint_fragments);
    }

    #[test]
    fn split_inline_client_rects_mixed_bidi_enumerate_logical_not_visual_order() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = crate::parse_html("<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#host{direction:rtl;width:400px}#block{height:20px}</style><div id=host><span id=split><span id=bidi>&#x05d0;&#x05d1;A</span>B<div id=block></div>C</span></div>");
        layout(&mut renderer, &mut doc, 600.0);
        let bidi = doc.get_element_by_id("bidi").unwrap();
        let paint_fragments = doc.get_node(bidi).unwrap().layout.box_fragments.clone();
        let rects = doc.get_client_rects(bidi);
        assert_eq!(rects.len(), 2, "Hebrew and Latin fragments are separated by the outside B: {rects:?}");
        assert!(rects[0].x > rects[1].right(), "logical Hebrew precedes visually leftmost A: {rects:?}");
        assert_eq!(doc.get_node(bidi).unwrap().layout.box_fragments, paint_fragments);
    }

    #[test]
    fn split_inline_client_rects_consecutive_breaks_preserve_real_empty_line() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = crate::parse_html("<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#host{width:400px}#block{height:20px}</style><div id=host><span id=owner>A<br id=one><br id=two>B<div id=block></div>C</span></div>");
        layout(&mut renderer, &mut doc, 600.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let rects = doc.get_client_rects(owner);
        assert_eq!(rects.len(), 5, "three lines including the empty one, block, final line: {rects:?}");
        assert_eq!(rects[1].w, 0.0);
        assert!(rects[1].h > 0.0 && rects[1].y > rects[0].y && rects[1].y < rects[2].y);
        for name in ["one", "two"] {
            let id = doc.get_element_by_id(name).unwrap();
            let rects = doc.get_client_rects(id);
            assert_eq!(rects.len(), 1);
            assert_eq!(rects[0].w, 0.0);
        }
    }

    #[test]
    fn split_inline_client_rect_sources_visual_edges_are_independent_of_logical_keys() {
        let mut root = WebCore::new("span");
        let style = std::sync::Arc::make_mut(&mut root.style);
        style.display = Display::Inline;
        style.direction = Direction::RTL;
        root.layout.line_cache.push(LayoutLine { visual_segments: vec![
            VisualSegment { logical_start: 4, length: 1, level: 2, x: 0.0, width: 10.0 },
            VisualSegment { logical_start: 0, length: 4, level: 1, x: 20.0, width: 20.0 },
        ], ..Default::default() });
        let mut fragments = std::collections::HashMap::new();
        let mut sources = Some(SplitClientRectSources { ordered_inline: true, ..Default::default() });
        sources.as_mut().unwrap().source(0, 0, 4, Some(4));
        add_inline_fragment_with_source(&mut fragments, &mut sources, &[], Rect::new(0.0, 0.0, 10.0, 20.0));
        sources.as_mut().unwrap().source(0, 0, 0, Some(0));
        add_inline_fragment_with_source(&mut fragments, &mut sources, &[], Rect::new(20.0, 0.0, 20.0, 20.0));
        root.layout.box_fragments = fragments.remove(&Vec::new()).unwrap();
        publish_split_client_rect_sources(&mut root, sources.unwrap());
        assert!(matches!(root.layout.client_rect_publication.as_deref().unwrap().sources.as_deref().unwrap(), [
            ClientRectSource::InlineFragment { index: 1, left_edge: false, right_edge: true },
            ClientRectSource::InlineFragment { index: 0, left_edge: true, right_edge: false },
        ]));
        assert_eq!(root.layout.inline_fragment_edges(0, true), (true, false));
        assert_eq!(root.layout.inline_fragment_edges(1, true), (false, true));
    }

    #[test]
    fn split_inline_client_rect_sources_do_not_merge_coincident_different_lines() {
        let mut root = WebCore::new("span");
        std::sync::Arc::make_mut(&mut root.style).display = Display::Inline;
        let mut fragments = std::collections::HashMap::new();
        let mut sources = Some(SplitClientRectSources { ordered_inline: true, ..Default::default() });
        for line in 0..2 {
            sources.as_mut().unwrap().source(line, line, 0, None);
            add_inline_fragment_with_source(&mut fragments, &mut sources, &[], Rect::new(0.0, 0.0, 0.0, 20.0));
        }
        root.layout.box_fragments = fragments.remove(&Vec::new()).unwrap();
        assert_eq!(root.layout.box_fragments.len(), 1, "legacy geometry alone cannot distinguish lines");
        publish_split_client_rect_sources(&mut root, sources.unwrap());
        assert_eq!(root.layout.box_fragments.len(), 2, "shared paint publication must also preserve both lines");
        assert_eq!(root.layout.client_rect_publication.as_deref().unwrap().sources.as_deref().unwrap().len(), 2,
            "coincident genuine empty line fragments remain distinct");
    }
}

fn record_split_block_client_rects(root: &WebCore, path: &[usize], sources: &mut SplitClientRectSources) {
    let Some(child) = resolve_path(root, path) else { return; };
    for len in 0..path.len() {
        let owner_path = &path[..len];
        let Some(owner) = resolve_path(root, owner_path) else { continue; };
        if owner.used_display() == Display::Inline && !owner.is_text_node()
            && !owner.is_atomic_inline_replaced()
        {
            sources.owners.entry(owner_path.to_vec()).or_default().push(PendingClientRectSource::Descendant {
                path: path[len..].into(), expected_node_id: child.node_id, order: sources.current,
            });
        }
    }
    sources.current.paragraph += 1;
}

fn add_inline_fragment_with_source(
    fragments: &mut std::collections::HashMap<Vec<usize>, Vec<Rect>>,
    sources: &mut Option<SplitClientRectSources>, path: &[usize], rect: Rect,
) {
    add_inline_fragment(fragments, path, rect);
    let Some(sources) = sources.as_mut() else { return; };
    if rect.w < 0.0 || rect.h < 0.0 || !rect.x.is_finite() || !rect.y.is_finite()
        || !rect.w.is_finite() || !rect.h.is_finite() { return; }
    if !fragments.contains_key(path) { return; }
    sources.owners.entry(path.to_vec()).or_default().push(PendingClientRectSource::Inline {
        rect, order: sources.current, bidi_start: sources.bidi_start,
    });
}

fn publish_split_client_rect_sources(root: &mut WebCore, sources: SplitClientRectSources) {
    let formatter_rtl = root.style.direction == Direction::RTL;
    let mut visual_runs = std::collections::HashMap::new();
    let logical_runs: Vec<Vec<usize>> = root.layout.line_cache.iter().enumerate().map(|(line, layout)| {
        let mut starts: Vec<_> = layout.visual_segments.iter().enumerate().map(|(visual, run)| {
            visual_runs.insert((line, run.logical_start), visual);
            run.logical_start
        }).collect();
        starts.sort_unstable();
        starts
    }).collect();
    for (&(line, paint_start), &run_start) in &sources.visual_groups {
        if let Some(&visual) = visual_runs.get(&(line, paint_start)) {
            visual_runs.entry((line, run_start)).and_modify(|current| *current = (*current).min(visual))
                .or_insert(visual);
        }
    }
    for (path, mut entries) in sources.owners {
        if !sources.ordered_inline && !entries.iter().any(|entry| matches!(entry, PendingClientRectSource::Descendant { .. })) {
            continue;
        }
        entries.sort_by_key(PendingClientRectSource::order);
        let mut grouped: Vec<PendingClientRectSource> = Vec::new();
        let mut groups = std::collections::HashMap::new();
        for entry in entries {
            match entry {
                PendingClientRectSource::Inline { rect, order, bidi_start } => {
                    let run = bidi_start.or_else(|| logical_runs.get(order.line).and_then(|starts|
                        starts.get(starts.partition_point(|start| *start <= order.byte).saturating_sub(1)).copied()))
                        .map(|start| sources.visual_groups.get(&(order.line, start)).copied().unwrap_or(start));
                    let group = (order.paragraph, order.line, run);
                    if let Some(&previous) = groups.get(&group) {
                        if let PendingClientRectSource::Inline { rect: existing, .. } = &mut grouped[previous] {
                            union_rect(existing, &rect);
                        }
                    } else {
                        groups.insert(group, grouped.len());
                        grouped.push(PendingClientRectSource::Inline { rect, order, bidi_start: run });
                    }
                }
                other => grouped.push(other),
            }
        }
        // Logical order enumerates boxes; visual run ownership determines the
        // sliced inline edges independently, without sorting physical geometry.
        let visual_key = |order: InlineClientRectOrder, bidi_start: Option<usize>| {
            let visual = bidi_start.and_then(|start| visual_runs.get(&(order.line, start))).copied().unwrap_or(0);
            (order.paragraph, order.line, visual)
        };
        let first_line = grouped.iter().filter_map(|entry| match entry {
            PendingClientRectSource::Inline { order, .. } => Some((order.paragraph, order.line)), _ => None,
        }).min();
        let last_line = grouped.iter().filter_map(|entry| match entry {
            PendingClientRectSource::Inline { order, .. } => Some((order.paragraph, order.line)), _ => None,
        }).max();
        let edge = |line, right: bool| {
            let candidates = grouped.iter().enumerate().filter_map(|(i, entry)| match entry {
                PendingClientRectSource::Inline { order, bidi_start, .. }
                    if Some((order.paragraph, order.line)) == line => Some((i, visual_key(*order, *bidi_start))),
                _ => None,
            });
            if right { candidates.max_by_key(|(_, key)| *key).map(|(i, _)| i) }
            else { candidates.min_by_key(|(_, key)| *key).map(|(i, _)| i) }
        };
        let left_owner = edge(if formatter_rtl { last_line } else { first_line }, false);
        let right_owner = edge(if formatter_rtl { first_line } else { last_line }, true);
        let mut visual: Vec<_> = grouped.iter().enumerate().filter_map(|(ordinal, entry)| match entry {
            PendingClientRectSource::Inline { rect, order, bidi_start } =>
                Some((ordinal, *rect, visual_key(*order, *bidi_start))),
            _ => None,
        }).collect();
        visual.sort_by_key(|(_, _, key)| *key);
        let mut paint_indices = vec![0; grouped.len()];
        for (index, (ordinal, _, _)) in visual.iter().enumerate() { paint_indices[*ordinal] = index; }
        let Some(owner) = resolve_path_mut(root, &path) else { continue; };
        if owner.is_text_node() || owner.used_display() != Display::Inline { continue; }
        let (dx, dy) = sources.origins.get(&path).and_then(|&(x, y)|
            owner.layout.box_fragments.first().map(|rect| (rect.x - x, rect.y - y))).unwrap_or((0.0, 0.0));
        // Paragraph-space groups become the one shared fragment publication.
        // The prior publication already applied relative ancestor translations.
        owner.layout.box_fragments = visual.into_iter().map(|(_, rect, _)|
            Rect::new(rect.x + dx, rect.y + dy, rect.w, rect.h)).collect();
        let edge_owners = left_owner.zip(right_owner)
            .map(|(left, right)| (paint_indices[left], paint_indices[right]));
        let cloned = owner.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone;
        let sources = grouped.into_iter().enumerate().map(|(ordinal, entry)| match entry {
            PendingClientRectSource::Inline { .. } => {
                let index = paint_indices[ordinal];
                let (left_edge, right_edge) = (cloned || left_owner == Some(ordinal), cloned || right_owner == Some(ordinal));
                ClientRectSource::InlineFragment { index, left_edge, right_edge }
            }
            PendingClientRectSource::Descendant { path, expected_node_id, .. } =>
                ClientRectSource::DescendantBox { path, expected_node_id },
        }).collect::<Vec<_>>().into_boxed_slice();
        owner.layout.client_rect_publication = Some(Box::new(InlineClientRectPublication {
            sources: Some(sources), edge_owners, flow_geometry: None,
        }));
    }
}

fn add_inline_fragment(
    fragments: &mut std::collections::HashMap<Vec<usize>, Vec<Rect>>,
    path: &[usize],
    rect: Rect,
) {
    // Zero-size fonts still generate inline boxes and spacing advances.
    if rect.w < 0.0 || rect.h < 0.0
        || !rect.x.is_finite() || !rect.y.is_finite()
        || !rect.w.is_finite() || !rect.h.is_finite()
    {
        return;
    }
    let Some(entry) = fragments.get_mut(path) else {
        #[cfg(test)]
        fragment_path_tests::record_fragment_key();
        let mut entry = Vec::new();
        entry.push(rect);
        fragments.insert(path.to_vec(), entry);
        return;
    };
    if let Some(last) = entry.last_mut() {
        let same_line = (last.y - rect.y).abs() < 0.5 && (last.h - rect.h).abs() < 0.5;
        let touching = rect.x <= last.right() + 0.5 && last.x <= rect.right() + 0.5;
        if same_line && touching {
            union_rect(last, &rect);
            return;
        }
    }
    entry.push(rect);
}

#[cfg(test)]
mod fragment_path_tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    thread_local! {
        static FRAGMENT_KEYS: Cell<usize> = const { Cell::new(0) };
        static METRICS_KEYS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record_fragment_key() {
        FRAGMENT_KEYS.with(|count| count.set(count.get() + 1));
    }

    pub(super) fn record_metrics_key() {
        METRICS_KEYS.with(|count| count.set(count.get() + 1));
    }

    fn owned_reference(fragments: &mut HashMap<Vec<usize>, Vec<Rect>>, path: Vec<usize>, rect: Rect) {
        if rect.w < 0.0 || rect.h < 0.0
            || !rect.x.is_finite() || !rect.y.is_finite()
            || !rect.w.is_finite() || !rect.h.is_finite()
        {
            return;
        }
        let entry = fragments.entry(path).or_default();
        if let Some(last) = entry.last_mut() {
            let same_line = (last.y - rect.y).abs() < 0.5 && (last.h - rect.h).abs() < 0.5;
            let touching = rect.x <= last.right() + 0.5 && last.x <= rect.right() + 0.5;
            if same_line && touching {
                union_rect(last, &rect);
                return;
            }
        }
        entry.push(rect);
    }

    #[test]
    fn borrowed_fragment_paths_preserve_merge_order_and_allocate_only_on_miss() {
        FRAGMENT_KEYS.with(|count| count.set(0));
        let mut actual = HashMap::new();
        let mut reference = HashMap::new();
        let path = [2, 0, 4, 1];
        let rects = [
            Rect::new(10.0, 0.0, 5.0, 12.0),
            Rect::new(5.0, 0.0, 5.0, 12.0),
            Rect::new(15.25, 0.25, 3.0, 12.25),
            Rect::new(40.0, 0.0, 2.0, 12.0),
            Rect::new(0.0, 15.0, 0.0, 0.0),
            Rect::new(0.0, 15.0, 0.0, 12.0),
            Rect::new(0.0, 30.0, 3.0, 12.0),
            Rect::new(f32::NAN, 0.0, 1.0, 1.0),
            Rect::new(0.0, f32::INFINITY, 1.0, 1.0),
            Rect::new(0.0, 0.0, -1.0, 1.0),
            Rect::new(0.0, 0.0, 1.0, -1.0),
        ];
        for rect in rects {
            for len in 1..=path.len() {
                add_inline_fragment(&mut actual, &path[..len], rect);
                owned_reference(&mut reference, path[..len].to_vec(), rect);
                assert_eq!(actual, reference);
            }
        }
        for _ in 0..1000 {
            for len in 1..=path.len() {
                let rect = Rect::new(1.0, 45.0, 3.0, 12.0);
                add_inline_fragment(&mut actual, &path[..len], rect);
                owned_reference(&mut reference, path[..len].to_vec(), rect);
            }
        }
        add_inline_fragment(&mut actual, &[99], Rect::new(0.0, 0.0, f32::NAN, 1.0));
        assert_eq!(actual, reference);
        assert_eq!(FRAGMENT_KEYS.with(Cell::get), path.len());
    }

    fn metric_bits(metrics: Option<&InlineOwnerMetrics>) -> Option<[u32; 5]> {
        metrics.map(|metrics| [metrics.ascent, metrics.descent, metrics.baseline_offset,
            metrics.line_ascent, metrics.line_descent].map(f32::to_bits))
    }

    #[test]
    fn borrowed_metrics_paths_preserve_values_and_cache_rejections() {
        METRICS_KEYS.with(|count| count.set(0));
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        let mut span = WebCore::new("span");
        std::sync::Arc::make_mut(&mut span.style).display = Display::Inline;
        let mut text = WebCore::new("#text");
        text.text = "nested text".into();
        span.children.push(text);
        root.children.push(span);
        let paths: [&[usize]; 3] = [&[0], &[0, 0], &[99]];
        let reference: Vec<_> = paths.iter().map(|path| {
            let metrics = inline_owner_metrics(&engine, &root, path, 16.0, 16.0);
            metric_bits(metrics.as_ref())
        }).collect();
        assert!(reference[0].is_some());
        assert!(reference[1].is_none() && reference[2].is_none());
        let mut cache = InlineOwnerMetricsCache::new();
        for _ in 0..1000 {
            for (path, expected) in paths.iter().zip(&reference) {
                let metrics = cached_inline_owner_metrics(&engine, &root, path,
                    16.0, 16.0, &mut cache);
                assert_eq!(metric_bits(metrics), *expected);
            }
        }
        assert_eq!(cache.len(), paths.len());
        assert_eq!(METRICS_KEYS.with(Cell::get), paths.len());
    }

    #[test]
    fn borrowed_recursion_path_keeps_nested_item_and_run_paths() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("span");
        std::sync::Arc::make_mut(&mut root.style).display = Display::Inline;
        let mut nested = WebCore::new("span");
        std::sync::Arc::make_mut(&mut nested.style).display = Display::Inline;
        let mut text = WebCore::new("#text");
        text.text = "alpha beta".into();
        nested.children.push(text);
        root.children.push(nested);
        let mut items = Vec::new();
        let mut runs = Vec::new();
        collect_items(&engine, &root, 16.0, 16.0, &mut items, &mut runs,
            &mut 0, 7, false, &[3],
        );
        let text_paths: Vec<_> = items.iter().filter_map(|item| match &item.kind {
            InlineItemKind::Text { path, text_len, .. } if *text_len > 0 => Some(path.as_slice()),
            _ => None,
        }).collect();
        assert!(!text_paths.is_empty());
        assert!(text_paths.iter().all(|path| *path == [3, 7, 0, 0]));
        assert!(!runs.is_empty());
        assert!(runs.iter().all(|run| run.path == [3, 7, 0, 0]));
    }

    #[test]
    fn borrowed_prebuilt_runs_preserve_distinct_typography() {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("div");
        std::sync::Arc::make_mut(&mut node.style).display = Display::Block;
        node.text = "one two".into();
        let mut bold = node.style.as_ref().clone();
        bold.font_weight = FontWeight::Bold;
        node.layout.inline_runs = vec![
            InlineRun { text_offset: 0, length: 4, style: node.style.as_ref().clone(),
                path: Vec::new(), metrics: None },
            InlineRun { text_offset: 4, length: 3, style: bold,
                path: Vec::new(), metrics: None },
        ];
        engine.layout_box(&mut node, &Constraints::new(300.0, 0.0, 0.0, 16.0, 16.0));
        assert!(!node.layout.line_cache.is_empty());
        assert!(node.layout.inline_runs.iter().any(|run| run.style.font_weight.value() == 700));
        assert!(node.layout.inline_runs.iter().any(|run| run.style.font_weight.value() == 400));
        for width in [160.0, 320.0, 160.0] {
            node.layout.layout_dirty = true;
            engine.layout_box(&mut node, &Constraints::new(width, 0.0, 0.0, 16.0, 16.0));
            assert!(node.layout.inline_runs.iter().any(|run| run.style.font_weight.value() == 700));
            assert!(node.layout.inline_runs.iter().any(|run| run.style.font_weight.value() == 400));
            assert_eq!(node.layout.authored_inline_runs.as_ref().unwrap().len(), 2);
        }
    }
}

fn union_rect(a: &mut Rect, b: &Rect) {
    if b.w <= 0.0 && b.h <= 0.0 {
        return;
    }
    if a.w <= 0.0 && a.h <= 0.0 {
        *a = *b;
        return;
    }
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    a.x = x0;
    a.y = y0;
    a.w = (x1 - x0).max(0.0);
    a.h = (y1 - y0).max(0.0);
}

fn shifted_inline_metrics(
    vertical_align: &VerticalAlign,
    font_px: f32,
    ascent: f32,
    descent: f32,
) -> (f32, f32) {
    let shift = vertical_align_shift(vertical_align, font_px, ascent + descent);
    match vertical_align {
        VerticalAlign::Super => (ascent + shift, (descent - shift).max(0.0)),
        VerticalAlign::Sub => ((ascent - shift).max(0.0), descent + shift),
        VerticalAlign::TextTop => (ascent + shift, (descent - shift).max(0.0)),
        VerticalAlign::TextBottom => ((ascent + shift).max(0.0), descent - shift),
        VerticalAlign::Length(_) if shift >= 0.0 => (ascent + shift, (descent - shift).max(0.0)),
        VerticalAlign::Length(_) => ((ascent + shift).max(0.0), descent - shift),
        _ => (ascent, descent),
    }
}

pub(crate) fn vertical_align_shift(
    vertical_align: &VerticalAlign,
    font_px: f32,
    line_height_px: f32,
) -> f32 {
    match vertical_align {
        VerticalAlign::Super => font_px * 0.35,
        VerticalAlign::Sub => font_px * 0.20,
        VerticalAlign::TextTop => font_px * 0.25,
        VerticalAlign::TextBottom => -(font_px * 0.25),
        VerticalAlign::Length(length) => length.resolve(font_px, line_height_px, font_px),
        _ => 0.0,
    }
}

fn effective_inline_vertical_align(
    own: VerticalAlign,
    parent: Option<&crate::types::ComputedStyle>,
) -> VerticalAlign {
    if own != VerticalAlign::Baseline {
        own
    } else {
        parent
            .map(|style| style.vertical_align.clone())
            .filter(|vertical_align| *vertical_align != VerticalAlign::Baseline)
            .unwrap_or(own)
    }
}

/// Split an inline box's leading evenly above and below its font
/// (CSS 2.1 §10.8.1). A `line-height` under the font's own height gives
/// negative leading, which is how a tight `line-height` shrinks a line.
pub(crate) fn half_leading(font_asc: f32, font_desc: f32, line_h: f32) -> (f32, f32) {
    let lead = line_h - (font_asc + font_desc);
    let half = lead / 2.0;
    (font_asc + half, font_desc + (lead - half))
}

fn used_line_metrics(font_asc: f32, font_desc: f32, line_h: f32, value: &CssLength) -> (f32, f32) {
    let (ascent, descent) = half_leading(font_asc, font_desc, line_h);
    if value.is_auto() {
        // Normal uses the font's pixel-aligned baseline while preserving total height.
        let ascent = ascent.floor();
        (ascent, line_h - ascent)
    } else {
        (ascent, descent)
    }
}

#[cfg(test)]
mod used_line_metric_tests {
    use super::*;

    #[test]
    fn retained_typography_key_tracks_shaping_without_invalidating_for_color() {
        use std::hash::Hasher;
        let fingerprint = |style: &ComputedStyle| {
            let mut key = std::collections::hash_map::DefaultHasher::new();
            hash_inline_typography(style, 20.0, (0.0, 0.0), &mut key);
            key.finish()
        };
        let original = ComputedStyle::default();
        let initial = fingerprint(&original);
        for (property, value) in [
            ("font-kerning", "none"),
            ("font-variant-ligatures", "no-common-ligatures"),
            ("font-variant-caps", "small-caps"),
            ("font-variant-numeric", "tabular-nums"),
            ("font-feature-settings", "\"liga\" 0"),
            ("font-synthesis", "none"),
        ] {
            let mut style = original.clone();
            crate::css::apply_property(&mut style, property, value);
            assert_ne!(fingerprint(&style), initial, "missing {property} dependency");
            assert_eq!(fingerprint(&original), initial, "warm key must remain stable");
        }
        let mut paint_only = original.clone();
        crate::css::apply_property(&mut paint_only, "color", "red");
        crate::css::apply_property(&mut paint_only, "background-color", "blue");
        assert_eq!(fingerprint(&paint_only), initial,
            "paint-only changes must not discard retained inline geometry");
    }

    #[test]
    fn font_relative_typography_uses_explicit_face_and_retained_spacing() {
        let mut fonts = cache_test_font_system(false);
        let mut style = ComputedStyle::default();
        style.font_family = "Rune Cache Fixture".into();
        style.font_size = CssLength::Px(30.0);
        style.letter_spacing = CssLength::FontRelative(0.5, FontRelativeUnit::Ch);
        style.word_spacing = CssLength::FontRelative(1.0, FontRelativeUnit::Ex);
        style.line_height = CssLength::FontRelative(3.0, FontRelativeUnit::Cap);
        let ratios = font_relative_ratios(&mut fonts, &style);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let spacing = resolved_spacings(&engine, &style, 30.0, 40.0);
        assert!((spacing.0 - ratios.ch.unwrap() * 15.0).abs() < 0.001);
        assert!((spacing.1 - ratios.ex.unwrap() * 30.0).abs() < 0.001);
        assert!((resolve_line_height(&engine, &style, 30.0, 40.0).unwrap()
            - ratios.cap.unwrap() * 90.0).abs() < 0.001);

        let text = "a b";
        let retained = InlineRun {
            text_offset: 0, length: text.len(), style: style.clone(), path: Vec::new(),
            metrics: Some(InlineRunMetrics { font_size: 30.0, ascent: 24.0,
                line_height: 36.0, letter_spacing: spacing.0, word_spacing: spacing.1 }),
        };
        let mut reference = retained.clone();
        reference.metrics = None;
        reference.style.letter_spacing = CssLength::Px(spacing.0);
        reference.style.word_spacing = CssLength::Px(spacing.1);
        let mut actual_line = LayoutLine { text_length: text.len(), ..Default::default() };
        let mut expected_line = actual_line.clone();
        fill_char_x_for_line(&mut fonts, text, &[retained.clone()], &mut actual_line, 1.0, 40.0);
        fill_char_x_for_line(&mut fonts, text, &[reference], &mut expected_line, 1.0, 40.0);
        assert_eq!(actual_line.char_x, expected_line.char_x);
        assert_eq!(retained.used_spacings(12.0, 80.0), spacing);

        use std::hash::Hasher;
        let fingerprint = |spacing| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            hash_inline_typography(&style, 30.0, spacing, &mut hash);
            hash.finish()
        };
        assert_ne!(fingerprint(spacing), fingerprint((spacing.0 + 1.0, spacing.1)));
        assert_ne!(fingerprint(spacing), fingerprint((spacing.0, spacing.1 + 1.0)));
    }

    #[test]
    fn normal_baseline_alignment_preserves_height_and_explicit_half_leading() {
        assert_eq!(used_line_metrics(14.0, 3.0, 18.0, &CssLength::Auto), (14.0, 4.0));
        assert_eq!(used_line_metrics(18.0, 4.0, 23.0, &CssLength::Auto), (18.0, 5.0));
        for height in [0.0, 12.0, 18.0, 30.0] {
            assert_eq!(used_line_metrics(14.0, 3.0, height, &CssLength::Px(height)),
                half_leading(14.0, 3.0, height));
        }
    }
}

/// The height of a line box holding a single atomic inline `box_h` tall, strut
/// included. `block.rs` builds such lines directly when a block mixes inline
/// children with block-level ones, and it needs the same answer this module
/// computes for a full inline formatting context.
pub fn strut_line_height(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
    box_h: f32,
) -> f32 {
    let (strut_asc, strut_desc) = strut_metrics(engine, node, font_px, root_font_px);
    baseline_bottom_atomic_line_height(box_h, strut_asc, strut_desc)
}

fn baseline_bottom_atomic_line_height(box_h: f32, strut_asc: f32, strut_desc: f32) -> f32 {
    // The atomic margin box extends from -box_h to zero relative to its
    // baseline; negative strut leading cannot shrink that occupied extent.
    box_h.max(strut_asc) + strut_desc.max(0.0)
}

fn resolve_line_height(
    engine: &LayoutEngine,
    style: &ComputedStyle,
    font_px: f32,
    root_font_px: f32,
) -> Option<f32> {
    if style.line_height.is_auto() {
        None
    } else {
        Some(engine.res_len_for_style(style, &style.line_height, font_px, font_px, root_font_px))
    }
}

/// The strut for a block: its own font and `line-height`.
fn strut_metrics(
    engine: &LayoutEngine,
    node: &WebCore,
    font_px: f32,
    root_font_px: f32,
) -> (f32, f32) {
    let fs = unsafe { engine.font_system.map(|fs| &mut *fs) };
    let (fa, fd, natural_lh) = font_metrics_for_style(fs, &node.style, font_px);
    let line_h = resolve_line_height(engine, &node.style, font_px, root_font_px)
        .unwrap_or(natural_lh);
    used_line_metrics(fa, fd, line_h, &node.style.line_height)
}

// ─── Inline Item ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct CloneInlineOwner {
    path: Vec<usize>,
    start: usize,
    end: usize,
    leading: f32,
    trailing: f32,
    parent: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default)]
struct CloneBoundaryState {
    at: usize,
    leading: f32,
    trailing: f32,
    owner: Option<usize>,
}

#[derive(Default, Debug)]
pub(super) struct InlineContinuationPlan {
    owners: Vec<CloneInlineOwner>,
    boundaries: Vec<CloneBoundaryState>,
    collecting: Option<usize>,
}

#[derive(Clone, Copy)]
struct ClonePlanView<'a> {
    plan: &'a InlineContinuationPlan,
    offset: usize,
}

struct CloneBoundaryCursor<'a> {
    view: ClonePlanView<'a>,
    next: usize,
    state: CloneBoundaryState,
}

impl CloneBoundaryCursor<'_> {
    fn advance(&mut self, boundary: usize) -> CloneBoundaryState {
        while let Some(state) = self.view.plan.boundaries.get(self.next) {
            if state.at > boundary + self.view.offset { break; }
            self.state = *state;
            self.next += 1;
        }
        self.state
    }
}

impl InlineContinuationPlan {
    fn begin(&mut self, path: &[usize], start: usize, leading: f32, trailing: f32) -> usize {
        let index = self.owners.len();
        self.owners.push(CloneInlineOwner { path: path.to_vec(), start, end: start,
            leading, trailing, parent: self.collecting });
        self.collecting = Some(index);
        index
    }

    fn end(&mut self, owner: usize, end: usize) {
        self.owners[owner].end = end;
        self.collecting = self.owners[owner].parent;
    }

    pub(super) fn finish(&mut self) {
        self.boundaries.clear();
        let mut events = Vec::with_capacity(self.owners.len() * 2);
        for (index, owner) in self.owners.iter().enumerate() {
            if owner.start + 1 < owner.end {
                events.push((owner.start + 1, true, index));
                events.push((owner.end, false, index));
            }
        }
        events.sort_unstable_by_key(|&(at, opening, index)|
            (at, opening, if opening { index } else { usize::MAX - index }));
        let mut state = CloneBoundaryState::default();
        for (at, opening, index) in events {
            let owner = &self.owners[index];
            if opening {
                state.leading += owner.leading;
                state.trailing += owner.trailing;
                state.owner = Some(index);
            } else {
                state.leading -= owner.leading;
                state.trailing -= owner.trailing;
                state.owner = owner.parent;
            }
            state.at = at;
            if self.boundaries.last().is_some_and(|previous| previous.at == at) {
                *self.boundaries.last_mut().unwrap() = state;
            } else {
                self.boundaries.push(state);
            }
        }
    }

    fn view(&self, offset: usize) -> ClonePlanView<'_> { ClonePlanView { plan: self, offset } }

    pub(super) fn leading(&self, boundary: usize) -> f32 { self.view(0).state(boundary).leading }
    pub(super) fn trailing(&self, boundary: usize) -> f32 { self.view(0).state(boundary).trailing }
}

impl<'a> ClonePlanView<'a> {
    fn state(self, boundary: usize) -> CloneBoundaryState {
        let at = boundary + self.offset;
        self.plan.boundaries.partition_point(|state| state.at <= at).checked_sub(1)
            .map_or_else(CloneBoundaryState::default, |index| self.plan.boundaries[index])
    }

    fn cursor(self, boundary: usize) -> CloneBoundaryCursor<'a> {
        let next = self.plan.boundaries.partition_point(|state| state.at <= boundary + self.offset);
        CloneBoundaryCursor { view: self, next,
            state: next.checked_sub(1).map_or_else(CloneBoundaryState::default, |index| self.plan.boundaries[index]) }
    }

    fn break_boundary(self, boundary: usize, line_start: usize, last_ink: Option<usize>,
        mut owner: Option<usize>) -> usize {
        let mut result = boundary;
        while let Some(index) = owner {
            let entry = &self.plan.owners[index];
            if entry.start < line_start + self.offset
                || last_ink.is_some_and(|ink| ink + self.offset >= entry.start) { break; }
            result = result.min(entry.start.saturating_sub(self.offset));
            owner = entry.parent;
        }
        result
    }
}

#[cfg(test)]
mod inline_clone_continuation_tests {
    use super::*;

    fn item(advance: f32, space: bool, offset: usize) -> InlineItem {
        InlineItem { kind: InlineItemKind::Text { text_start: offset, text_len: 1,
            path: vec![0], tab_stop: None }, advance, ascent: 12.0, descent: 4.0,
            height: 16.0, is_space: space, breakable: space || offset > 1,
            break_after: false, hang_at_line_end: false, inline_box_end: false,
            emergency_break: EmergencyBreak::None }
    }

    fn model() -> (Vec<InlineItem>, InlineContinuationPlan) {
        let mut items = Vec::new();
        push_inline_decoration_edge(&mut items, 0, &[0], 14.0, false);
        items.extend([item(40.0, false, 0), item(5.0, true, 1), item(40.0, false, 2),
            item(5.0, true, 3), item(40.0, false, 4)]);
        push_inline_decoration_edge(&mut items, 5, &[0], 14.0, true);
        let mut plan = InlineContinuationPlan::default();
        let owner = plan.begin(&[0], 0, 14.0, 14.0);
        plan.end(owner, items.len());
        plan.finish();
        (items, plan)
    }

    fn fit(items: &[InlineItem], plan: &InlineContinuationPlan, width: f32) -> Vec<(usize, usize, f32)> {
        let mut result = Vec::new();
        let mut next = 0;
        while next < items.len() {
            let (start, end, following, _) = break_one_line_at_origin(items, next, width,
                0.0, Some(plan.view(0)), true);
            assert!(following > next, "each fit must consume source items");
            result.push((start, end, items[start..end].iter().map(|item| item.advance).sum::<f32>()
                + plan.leading(start) + plan.trailing(end)));
            next = following;
        }
        result
    }

    fn fixture(contents: &str, extra: &str, width: f32) -> (crate::Renderer, crate::Document) {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let doc = renderer.load_html_vp(&format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}#host{{width:100%}}.owner{{box-decoration-break:clone;padding:0 12px;border:2px solid green}}{extra}</style><div id=host>{contents}</div>"), width, 300.0);
        (renderer, doc)
    }

    #[test]
    fn inline_clone_continuation_exact_fit_and_closing_edge_reservation() {
        let (items, plan) = model();
        assert_eq!(fit(&items, &plan, 100.0).iter().map(|line| line.2).collect::<Vec<_>>(), vec![68.0; 3]);
        assert_eq!(fit(&items, &plan, 113.0).iter().map(|line| line.2).collect::<Vec<_>>(), vec![113.0, 68.0]);
        assert_eq!(fit(&items, &plan, 112.98).len(), 3);
        assert_eq!(break_one_line(&items, 0, 100.0).1, 4, "slice retains its original item-only fit");
    }

    #[test]
    fn inline_clone_continuation_nested_sparse_boundary_state() {
        let mut plan = InlineContinuationPlan::default();
        let outer = plan.begin(&[0], 0, 3.0, 11.0);
        let inner = plan.begin(&[0, 0], 1, 5.0, 7.0);
        plan.end(inner, 6);
        plan.end(outer, 7);
        plan.finish();
        assert_eq!((plan.leading(0), plan.trailing(0)), (0.0, 0.0));
        assert_eq!((plan.leading(2), plan.trailing(2)), (8.0, 18.0));
        assert_eq!((plan.leading(6), plan.trailing(6)), (3.0, 11.0));
        assert_eq!((plan.leading(7), plan.trailing(7)), (0.0, 0.0));
        assert_eq!(plan.boundaries.len(), 4, "storage scales with owners, not items or lines");
    }

    #[test]
    fn inline_clone_continuation_forced_break_trims_spaces_and_reopens() {
        let (mut items, mut plan) = model();
        items[2].kind = InlineItemKind::Break;
        items[2].is_space = false;
        items[2].advance = 0.0;
        plan.finish();
        let lines = fit(&items, &plan, 200.0);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].2, 68.0);
        assert_eq!(lines[1].2, 113.0);
    }

    #[test]
    fn inline_clone_continuation_ordinary_and_slice_collection_has_no_plan() {
        for mode in ["slice", "clone", "plain"] {
            let content = if mode == "plain" { "<span>One Two Three Four Five</span>" }
                else { "<span class=owner>One Two Three Four Five</span>" };
            let (mut renderer, doc) = fixture(content,
                &format!(".owner{{box-decoration-break:{mode}}}"), 90.0);
            let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
            let engine = renderer.layout_engine();
            let mut items = Vec::new();
            let mut plan = None;
            let mut offset = 0;
            for (index, child) in host.effective_children().iter().enumerate() {
                collect_intrinsic_items_with_continuations::<false>(&engine, child, 16.0, 16.0,
                    &mut items, &mut offset, index, true, &[], &mut false,
                    host.style.direction, &mut plan);
            }
            if mode != "clone" { assert!(plan.is_none()); }
            else { assert_eq!(plan.unwrap().owners.len(), 1, "one descriptor, independent of wrapped line count"); }
        }
    }

    #[test]
    fn inline_clone_continuation_asymmetric_client_rects_fit_ltr_and_rtl() {
        for direction in ["ltr", "rtl"] {
          for text in ["One Two Three Four Five Seven", "\u{05d0}\u{05d1}\u{05d2} \u{05d3}\u{05d4}\u{05d5} \u{05d6}\u{05d7}\u{05d8} \u{05d9}\u{05db}\u{05dc} \u{05de}\u{05e0}\u{05e1}"] {
            let (_, doc) = fixture(&format!("<span id=owner class=owner>{text}</span>"),
                &format!("#host{{direction:{direction}}}.owner{{padding-left:7px;padding-right:13px;border-left-width:2px;border-right-width:3px}}"), 95.0);
            let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
            let id = doc.query_selector("#owner").unwrap();
            let owner = doc.get_node(id).unwrap();
            let rects = doc.get_client_rects(id);
            assert!(rects.len() > 1);
            assert_eq!(rects.len(), owner.layout.box_fragments.len());
            for (content, border) in owner.layout.box_fragments.iter().zip(rects) {
                assert_eq!(border.x, content.x - 9.0);
                assert_eq!(border.w, content.w + 25.0);
                assert!(border.x >= host.layout.content_rect.x - 0.1, "{direction}: left edge {border:?}");
                assert!(border.right() <= host.layout.content_rect.right() + 0.1, "{direction}: right edge {border:?}");
            }
            assert_eq!(host.layout.line_cache.len(), owner.layout.box_fragments.len());
            for (line, content) in host.layout.line_cache.iter().zip(&owner.layout.box_fragments) {
                let origin = line.x + line.text_x_offset;
                let left = line.char_x.iter().copied().fold(f32::INFINITY, f32::min) + origin;
                let right = line.char_x.iter().copied().fold(f32::NEG_INFINITY, f32::max) + origin;
                assert!((left - content.x).abs() < 0.2, "{direction}: leading caret and content edge agree");
                assert!((right - content.right()).abs() < 0.2, "{direction}: trailing caret and content edge agree");
            }
          }
        }
    }

    #[test]
    fn inline_clone_continuation_nested_edges_and_br_publication() {
        let (_, doc) = fixture("<span id=outer class=owner>One <span id=inner class=owner>Two Three<br>Four Five</span> Six</span>",
            ".owner{padding-left:3px;padding-right:5px;border-width:1px}", 100.0);
        for selector in ["#outer", "#inner"] {
            let id = doc.query_selector(selector).unwrap();
            let owner = doc.get_node(id).unwrap();
            let rects = doc.get_client_rects(id);
            assert!(rects.len() > 1);
            assert_eq!(rects.len(), owner.layout.box_fragments.len());
            for (content, border) in owner.layout.box_fragments.iter().zip(rects) {
                assert_eq!(border.x, content.x - 4.0);
                assert_eq!(border.w, content.w + 10.0);
            }
            assert!(owner.layout.client_rect_publication.as_ref().unwrap().sources.as_ref().unwrap().iter().all(|source|
                !matches!(source, ClientRectSource::InlineFragment { left_edge: false, .. }
                    | ClientRectSource::InlineFragment { right_edge: false, .. })));
        }
    }

    #[test]
    fn inline_clone_continuation_intrinsic_minimum_and_forced_maximum_include_edges() {
        for text in ["A Longword B", "A<br>B"] {
            let (mut renderer, doc) = fixture(&format!("<span class=owner>{text}</span>"), "", 100.0);
            let (mut reference_renderer, reference) = fixture(&format!("<span>{text}</span>"), "", 100.0);
            let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
            let control = reference.get_node(reference.query_selector("#host").unwrap()).unwrap();
            let engine = renderer.layout_engine();
            let control_engine = reference_renderer.layout_engine();
            assert!((engine.min_content_width_of_content(host, 16.0, 16.0)
                - control_engine.min_content_width_of_content(control, 16.0, 16.0) - 28.0).abs() < 0.1);
            assert!((engine.max_content_width_of_content(host, 16.0, 16.0)
                - control_engine.max_content_width_of_content(control, 16.0, 16.0) - 28.0).abs() < 0.1);
        }
    }

    fn signature(doc: &crate::Document) -> (Vec<Rect>, Vec<String>) {
        let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
        (doc.get_client_rects(doc.query_selector("#owner").unwrap()),
            host.layout.line_cache.iter().map(|line| format!("{:?}",
                (line.text_start, line.text_length, line.x, line.y, line.width,
                    line.height, line.text_x_offset, &line.char_x, &line.visual_segments))).collect())
    }

    #[test]
    fn inline_clone_continuation_float_atomic_tab_alignment_cold_warm_resize_mutation() {
        for direction in ["ltr", "rtl"] {
            for align in ["start", "center", "end", "justify"] {
                let content = "<i class=float></i><span id=owner class=owner>One\tTwo <i class=atom></i> Three Four Five Seven</span>";
                let extra = format!("#host{{direction:{direction};text-align:{align};white-space:pre-wrap;tab-size:4}}.float{{float:left;width:19px;height:30px}}.atom{{display:inline-block;width:13px;height:12px}}.owner{{padding:0 4px;border-width:1px}}");
                let (mut renderer, mut warm) = fixture(content, &extra, 150.0);
                for (width, mode) in [(150.0, "clone"), (95.0, "clone"), (95.0, "slice"),
                    (95.0, "clone"), (170.0, "clone"), (150.0, "clone")] {
                    let id = warm.query_selector("#owner").unwrap();
                    warm.set_attribute(id, "style", &format!("box-decoration-break:{mode}"));
                    renderer.layout_engine().layout(&mut warm, width);
                    let cold_content = content.replace("id=owner", &format!("id=owner style='box-decoration-break:{mode}'"));
                    let (_, cold) = fixture(&cold_content, &extra, width);
                    assert_eq!(signature(&warm), signature(&cold), "{direction}/{align}/{mode}/{width}");
                }
            }
        }
    }

    #[test]
    fn inline_clone_continuation_fragment_border_pixels_dpr1_dpr2() {
        for scale in [1.0, 2.0] {
            let (mut renderer, mut doc) = fixture("<span id=owner class=owner>One Two Three Four Five Seven</span>", "body{background:white}", 95.0);
            let mut pixels = tiny_skia::Pixmap::new((95.0 * scale) as u32, (300.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let rects = doc.get_client_rects(doc.query_selector("#owner").unwrap());
            assert!(rects.len() > 1);
            for rect in rects {
                for x in [rect.x + 1.0, rect.right() - 1.0] {
                    let x = (x * scale).floor() as u32;
                    let y = ((rect.y + rect.h / 2.0) * scale).floor() as u32;
                    let pixel = pixels.pixel(x, y).expect("cloned border remains in the viewport");
                    assert!(pixel.green() > pixel.red().saturating_add(20)
                        && pixel.green() > pixel.blue().saturating_add(20), "DPR={scale}, fragment={rect:?}");
                }
            }
        }
    }

    #[test]
    fn inline_clone_continuation_atomic_owner_single_line_matches_independent_width_oracle() {
        for mode in ["slice", "clone"] {
            for direction in ["ltr", "rtl"] {
                let (mut renderer, doc) = fixture("<span id=owner class=owner>AA<i class=atom></i>BB</span>",
                    &format!("#host{{direction:{direction}}}.owner{{box-decoration-break:{mode}}}.atom{{display:inline-block;width:18px;height:18px}}"), 230.0);
                let id = doc.query_selector("#owner").unwrap();
                let owner = doc.get_node(id).unwrap();
                let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
                assert_eq!(host.layout.line_cache.len(), 1);
                let line = &host.layout.line_cache[0];
                let engine = renderer.layout_engine();
                let measure = |text| engine.measure_text_cached_with_stretch(text, 16.0,
                    owner.style.used_font_weight(), owner.style.font_style,
                    &owner.style.font_family, owner.style.font_stretch);
                // Independent inputs: two separately shaped text chunks, the
                // authored atomic width, and both authored decoration edges.
                let width = measure("AA") + 18.0 + measure("BB") + 28.0;
                let (ascent, descent, _) = font_metrics_for_style(Some(&mut renderer.font_system), &owner.style, 16.0);
                let expected = Rect::new(line.x, line.y + line.ascent - ascent - 2.0,
                    width, ascent + descent + 4.0);
                let rects = doc.get_client_rects(id);
                assert_eq!(rects.len(), 1, "{mode}/{direction}: an atomic child does not split its owner");
                for (actual, expected) in [(rects[0].x, expected.x), (rects[0].y, expected.y),
                    (rects[0].w, expected.w), (rects[0].h, expected.h)] {
                    assert!((actual - expected).abs() < 0.01, "{mode}/{direction}: {:?} != {expected:?}", rects[0]);
                }
                assert_eq!(owner.layout.box_fragments.len(), 1);
            }
        }
    }

    #[test]
    fn inline_clone_continuation_float_atomic_owner_has_one_canonical_rect_per_line() {
        for mode in ["slice", "clone"] {
            let (mut renderer, doc) = fixture("<i class=float></i><span id=owner class=owner>One two <i class=atom></i> three four five six seven eight.</span>",
                &format!("body{{font:18px/36px 'Rune Cache Fixture'}}.owner{{box-decoration-break:{mode}}}.float{{float:left;width:35px;height:50px}}.atom{{display:inline-block;width:18px;height:18px}}"), 230.0);
            let owner = doc.get_node(doc.query_selector("#owner").unwrap()).unwrap();
            let host = doc.get_node(doc.query_selector("#host").unwrap()).unwrap();
            let rects = doc.get_client_rects(owner.node_id);
            let (ascent, descent, _) = font_metrics_for_style(Some(&mut renderer.font_system), &owner.style, 18.0);
            assert!(host.layout.line_cache.len() > 1);
            assert_eq!(rects.len(), host.layout.line_cache.len(), "{mode}: no duplicate atom/prefix/suffix fragments");
            for (rect, line) in rects.iter().zip(&host.layout.line_cache) {
                let expected = Rect::new(line.x, line.y + line.ascent - ascent - 2.0,
                    line.width, ascent + descent + 4.0);
                for (actual, expected) in [(rect.x, expected.x), (rect.y, expected.y),
                    (rect.w, expected.w), (rect.h, expected.h)] {
                    assert!((actual - expected).abs() < 0.01, "{mode}: {rect:?} must match {line:?}");
                }
            }
        }
    }

    #[test]
    fn inline_clone_continuation_atomic_publication_keeps_real_bidi_discontinuity() {
        for mode in ["slice", "clone"] {
            let (_, doc) = fixture("<span class=owner><i class=atom></i><span id=bidi>&#x05d0;&#x05d1;A</span>B</span>",
                &format!("#host{{direction:rtl}}.owner{{box-decoration-break:{mode}}}.atom{{display:inline-block;width:18px;height:18px}}"), 400.0);
            let id = doc.query_selector("#bidi").unwrap();
            let rects = doc.get_client_rects(id);
            assert_eq!(rects.len(), 2, "{mode}: Hebrew and A are separated visually by outside B");
            assert_eq!(rects[0].y, rects[1].y, "both fragments occupy one line");
            assert!(rects[0].x > rects[1].right(), "do not union across the intervening outside glyph: {rects:?}");
            let owner = doc.get_node(id).unwrap();
            assert_eq!(owner.layout.box_fragments.len(), 2);
            assert!(owner.layout.client_rect_publication.as_ref().unwrap().sources.as_ref().unwrap().iter()
                .all(|source| matches!(source, ClientRectSource::InlineFragment { .. })));
        }
    }
}

#[derive(Debug, Clone)]
pub enum InlineItemKind {
    /// An empty non-atomic inline owner: no glyph or advance, but its font
    /// metrics and decorated empty box participate in the formatting context.
    InlineBox { path: Vec<usize>, has_decoration: bool, source_offset: usize },
    /// A generated pseudo's spacing advance, contained by the originating
    /// inline owner at `path` rather than excluded as that owner's own edge.
    GeneratedEdge { path: Vec<usize>, source_start: usize, source_end: usize, trailing: bool },
    /// A word or space segment. text_start/text_len are offsets into the
    /// concatenated text collected by `collect_items`.
    Text {
        text_start: usize,
        text_len: usize,
        path: Vec<usize>,
        tab_stop: Option<TabStop>,
    },
    /// An atomic inline-level child. `path` is a chain of child indices from
    /// the block container down to the actual node (e.g. [2, 0, 0] means
    /// node.children[2].children[0].children[0]).
    Atomic { path: Vec<usize>, display: Display },
    /// An in-flow block that splits its inline ancestors into continuations.
    /// Its text remains owned by the block's own formatting context.
    Block { path: Vec<usize> },
    /// An out-of-flow inline descendant. It consumes no line advance, but the
    /// inline formatter records the static position that absolute/fixed layout
    /// needs when all inset offsets are auto.
    OutOfFlow { path: Vec<usize> },
    /// A preserved newline in text, with no separate DOM inline box.
    Break,
    /// A DOM line break whose zero-width inline fragment belongs to this path.
    ElementBreak { path: Vec<usize> },
    /// A floated child. `path` is rooted at the inline formatting context.
    Float { path: Vec<usize> },
}

#[derive(Debug, Clone, Copy)]
pub struct TabStop {
    interval: f32,
    minimum: f32,
}

impl InlineItem {
    pub(crate) fn is_forced_break(&self) -> bool {
        matches!(self.kind, InlineItemKind::Break | InlineItemKind::ElementBreak { .. })
    }

    pub(crate) fn advance_at(&self, position: f32) -> f32 {
        let InlineItemKind::Text { tab_stop: Some(stop), .. } = self.kind else {
            return self.advance;
        };
        if stop.interval <= 0.0 { return 0.0; }
        let mut advance = stop.interval - position.rem_euclid(stop.interval);
        if advance < stop.minimum { advance += stop.interval; }
        advance
    }
}

#[cfg(test)]
mod tab_stop_tests {
    use super::*;

    #[test]
    fn tab_stops_use_position_minimum_and_zero_interval() {
        let mut item = InlineItem {
            kind: InlineItemKind::Text { text_start: 0, text_len: 1, path: Vec::new(),
                tab_stop: Some(TabStop { interval: 40.0, minimum: 5.0 }) },
            advance: 8.0, ascent: 10.0, descent: 2.0, height: 12.0,
            is_space: false, breakable: false, break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        };
        for (position, expected) in [(0.0, 40.0), (10.0, 30.0), (35.0, 5.0),
            (36.0, 44.0), (40.0, 40.0), (-10.0, 10.0)] {
            assert_eq!(item.advance_at(position), expected);
        }
        if let InlineItemKind::Text { tab_stop: Some(stop), .. } = &mut item.kind {
            stop.interval = 0.0;
        }
        assert_eq!(item.advance_at(10.0), 0.0);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmergencyBreak {
    None,
    WrapOnly,
    MinContent,
}

#[derive(Debug, Clone)]
pub struct InlineItem {
    pub kind: InlineItemKind,
    pub advance: f32,
    pub ascent: f32,
    pub descent: f32,
    pub height: f32,
    pub is_space: bool,
    pub breakable: bool,
    pub break_after: bool,
    pub hang_at_line_end: bool,
    pub inline_box_end: bool,
    pub emergency_break: EmergencyBreak,
}

fn inline_item_has_visible_flow_content(item: &InlineItem) -> bool {
    !item.is_space
        && !matches!(
            item.kind,
            InlineItemKind::Break | InlineItemKind::ElementBreak { .. }
                | InlineItemKind::Block { .. }
                | InlineItemKind::Float { .. } | InlineItemKind::OutOfFlow { .. }
                | InlineItemKind::InlineBox { has_decoration: false, .. }
        )
}

fn inline_item_has_ink(item: &InlineItem) -> bool {
    inline_item_has_visible_flow_content(item)
        && !matches!(item.kind, InlineItemKind::Text { text_len: 0, .. } | InlineItemKind::GeneratedEdge { .. })
}

fn relayout_block_in_inline_for_float(
    engine: &LayoutEngine,
    node: &mut WebCore,
    items: &mut [InlineItem],
    start: usize,
    available: f32,
    font_px: f32,
    root_font_px: f32,
) {
    if available <= 0.0 {
        return;
    }
    let Some(item) = items[start..]
        .iter_mut()
        .find(|item| inline_item_has_visible_flow_content(item))
    else {
        return;
    };
    let InlineItemKind::Atomic { path, .. } = &item.kind else {
        return;
    };
    let Some(child) = resolve_path_mut(node, path) else {
        return;
    };
    if child.used_display() != Display::Inline
        || !child.style.width.is_auto()
        || !has_in_flow_block_children(child)
        || item.advance <= available + 0.01
    {
        return;
    }
    engine.layout_box(
        child,
        &Constraints::new(available, 0.0, 0.0, font_px, root_font_px),
    );
    item.advance = child.layout.border_rect.w
        + child.layout.resolved_margin_left
        + child.layout.resolved_margin_right;
    item.height = child.layout.margin_rect.h;
    item.ascent = item.height;
    item.descent = 0.0;
}

// ─── Collect inline items ────────────────────────────────────────────────────

/// Walk a node and emit InlineItems into `items`, also building style runs.
/// `text_offset` tracks the current byte position in the global flat-text string.
/// `is_direct_child` describes the caller's traversal position; a pre-laid-out
/// block-owning inline keeps its atomic ownership at every nesting depth.
pub fn collect_items(
    engine: &LayoutEngine,
    node: &WebCore,
    parent_font_px: f32,
    root_font_px: f32,
    items: &mut Vec<InlineItem>,
    runs: &mut Vec<InlineRun>,
    text_offset: &mut usize,
    box_idx: usize,
    is_direct_child: bool,
    ancestor_path: &[usize],
) {
    // Text decoration is not inherited via CSS cascade, but visually paints
    // across descendants. Track the nearest ancestor's decoration to apply
    // to text runs within decorated inline elements.
    collect_items_inner(
        engine,
        node,
        parent_font_px,
        root_font_px,
        items,
        runs,
        text_offset,
        Some(box_idx),
        is_direct_child,
        ancestor_path,
        None,
        &mut false,
    );
}

pub fn collect_items_continuing(
    engine: &LayoutEngine,
    node: &WebCore,
    parent_font_px: f32,
    root_font_px: f32,
    items: &mut Vec<InlineItem>,
    runs: &mut Vec<InlineRun>,
    text_offset: &mut usize,
    box_idx: usize,
    is_direct_child: bool,
    ancestor_path: &[usize],
    previous_collapsible_space: &mut bool,
) {
    collect_items_inner(
        engine,
        node,
        parent_font_px,
        root_font_px,
        items,
        runs,
        text_offset,
        Some(box_idx),
        is_direct_child,
        ancestor_path,
        None,
        previous_collapsible_space,
    );
}

#[inline]
fn collect_items_inner(
    engine: &LayoutEngine,
    node: &WebCore,
    parent_font_px: f32,
    root_font_px: f32,
    items: &mut Vec<InlineItem>,
    runs: &mut Vec<InlineRun>,
    text_offset: &mut usize,
    box_idx: Option<usize>,
    is_direct_child: bool,
    ancestor_path: &[usize],
    parent_decoration: Option<&crate::types::ComputedStyle>,
    previous_collapsible_space: &mut bool,
) {
    collect_items_inner_impl::<true>(engine, node, parent_font_px, root_font_px,
        items, runs, text_offset, box_idx, is_direct_child, ancestor_path,
        parent_decoration, previous_collapsible_space);
}

/// Intrinsic widths consume items, not the paint runs produced alongside them.
pub(super) fn collect_intrinsic_items_continuing(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    items: &mut Vec<InlineItem>, text_offset: &mut usize, box_idx: usize,
    is_direct_child: bool, ancestor_path: &[usize], previous_collapsible_space: &mut bool,
) {
    collect_intrinsic_items_with_continuations::<false>(engine, node, parent_font_px, root_font_px,
        items, text_offset, box_idx, is_direct_child, ancestor_path, previous_collapsible_space,
        node.style.direction, &mut None);
}

pub(super) fn collect_intrinsic_items_with_continuations<const CONTENT_ROOT: bool>(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    items: &mut Vec<InlineItem>, text_offset: &mut usize, box_idx: usize,
    is_direct_child: bool, ancestor_path: &[usize], previous_collapsible_space: &mut bool,
    parent_direction: Direction, continuations: &mut Option<InlineContinuationPlan>,
) {
    let mut runs = Vec::new();
    #[cfg(test)]
    let _record = intrinsic_items_only_tests::Recording::enter();
    #[cfg(test)]
    if intrinsic_items_only_tests::baseline_enabled() {
        collect_items_with_continuations::<true, false, CONTENT_ROOT>(engine, node, parent_font_px, root_font_px,
            items, &mut runs, text_offset, Some(box_idx), is_direct_child, ancestor_path,
            None, previous_collapsible_space, false, parent_direction, continuations);
        return;
    }
    collect_items_with_continuations::<false, false, CONTENT_ROOT>(engine, node, parent_font_px, root_font_px,
        items, &mut runs, text_offset, Some(box_idx), is_direct_child, ancestor_path,
        None, previous_collapsible_space, false, parent_direction, continuations);
}

fn collect_items_inner_impl<const EMIT_RUNS: bool>(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    items: &mut Vec<InlineItem>, runs: &mut Vec<InlineRun>, text_offset: &mut usize,
    box_idx: Option<usize>, _is_direct_child: bool, ancestor_path: &[usize],
    parent_decoration: Option<&crate::types::ComputedStyle>, previous_collapsible_space: &mut bool,
) {
    collect_items_mode_impl::<EMIT_RUNS, false>(engine, node, parent_font_px, root_font_px,
        items, runs, text_offset, box_idx, _is_direct_child, ancestor_path,
        parent_decoration, previous_collapsible_space, false);
}

fn collect_items_mode_impl<const EMIT_RUNS: bool, const SPLIT_BLOCKS: bool>(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    items: &mut Vec<InlineItem>, runs: &mut Vec<InlineRun>, text_offset: &mut usize,
    box_idx: Option<usize>, _is_direct_child: bool, ancestor_path: &[usize],
    parent_decoration: Option<&crate::types::ComputedStyle>, previous_collapsible_space: &mut bool,
    inside_split: bool,
) {
    collect_items_with_continuations::<EMIT_RUNS, SPLIT_BLOCKS, false>(engine, node,
        parent_font_px, root_font_px, items, runs, text_offset, box_idx, _is_direct_child,
        ancestor_path, parent_decoration, previous_collapsible_space, inside_split,
        node.style.direction, &mut None);
}

fn collect_items_with_continuations<const EMIT_RUNS: bool, const SPLIT_BLOCKS: bool, const CONTENT_ROOT: bool>(
    engine: &LayoutEngine, node: &WebCore, parent_font_px: f32, root_font_px: f32,
    items: &mut Vec<InlineItem>, runs: &mut Vec<InlineRun>, text_offset: &mut usize,
    box_idx: Option<usize>, _is_direct_child: bool, ancestor_path: &[usize],
    parent_decoration: Option<&crate::types::ComputedStyle>, previous_collapsible_space: &mut bool,
    inside_split: bool, parent_direction: Direction,
    continuations: &mut Option<InlineContinuationPlan>,
) {
    let _hot = (!EMIT_RUNS).then(||
        super::perf::node_span("intrinsic-inline-collect", node.node_id));
    if matches!(node.used_display(), Display::None) {
        return;
    }
    let generated_content = generated_content_for_layout(node);
    let mut current_path = ancestor_path.to_vec();
    // A directly laid-out text node owns its runs; it has no child at index 0.
    if let Some(box_idx) = box_idx {
        current_path.push(box_idx);
    }

    // Absolutely/fixed positioned elements are out of flow, but an inline
    // formatting context still establishes their static position when all
    // inset offsets are auto. Keep a zero-width marker at the insertion point.
    if !node.is_text_node() && matches!(node.style.position, Position::Absolute | Position::Fixed) {
        items.push(InlineItem {
            kind: InlineItemKind::OutOfFlow { path: current_path },
            advance: 0.0,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
        return;
    }

    // ── Float ─────────────────────────────────────────────────────────────
    if !node.is_text_node() && !matches!(node.style.float, crate::types::Float::None) {
        items.push(InlineItem {
            kind: InlineItemKind::Float { path: current_path },
            advance: 0.0,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
        return;
    }

    if SPLIT_BLOCKS && (inside_split || _is_direct_child)
        && node.tag != "anonymous-block" && node.style.is_block_level()
    {
        items.push(InlineItem {
            kind: InlineItemKind::Block { path: current_path },
            advance: 0.0, ascent: 0.0, descent: 0.0, height: 0.0,
            is_space: false, breakable: false, break_after: false,
            hang_at_line_end: false, inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
        *previous_collapsible_space = false;
        return;
    }

    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    let resolve_metrics = || {
        #[cfg(test)]
        discarded_inline_metrics_tests::record_metrics();
        let font_system = unsafe { engine.font_system.map(|fs| &mut *fs) };
        let (font_asc, font_desc, natural_lh) =
            font_metrics_for_style(font_system, &node.style, font_px);
        let line_h = resolve_line_height(engine, &node.style, font_px, root_font_px)
            .unwrap_or(natural_lh);
        // CSS 2.1 §10.8.1: split leading around the font, not its em box.
        let (ascent, descent) =
            used_line_metrics(font_asc, font_desc, line_h, &node.style.line_height);
        (ascent, descent, line_h)
    };
    #[cfg(test)]
    let eager_metrics = discarded_inline_metrics_tests::baseline_enabled().then(resolve_metrics);

    // ── Text node ─────────────────────────────────────────────────────────
    if node.is_text_node() {
        #[cfg(test)]
        let (ascent, descent, line_h) = eager_metrics.unwrap_or_else(resolve_metrics);
        #[cfg(not(test))]
        let (ascent, descent, line_h) = resolve_metrics();
        let rendered_text = if generated_content.is_empty() {
            node.text.as_str()
        } else {
            generated_content
        };
        if !rendered_text.is_empty() {
            let start = *text_offset;
            let (letter_s, word_s) = resolved_spacings(engine, &node.style, font_px, root_font_px);
            let vertical_align = effective_inline_vertical_align(
                node.style.vertical_align.clone(),
                parent_decoration,
            );
            let (item_ascent, item_descent) =
                shifted_inline_metrics(&vertical_align, font_px, ascent, descent);
            tokenize_text(
                engine,
                rendered_text,
                node.style.white_space,
                start,
                font_px,
                item_ascent,
                item_descent,
                line_h,
                &current_path,
                items,
                node.style.used_font_weight(),
                node.style.font_style,
                &node.style.font_family,
                node.style.font_stretch,
                letter_s,
                word_s,
                node.style.word_break,
                node.style.overflow_wrap,
                node.style.hyphens,
                previous_collapsible_space,
                node.style.text_transform,
                &node.style.rare().tab_size,
                node.style.shaping_font_features().as_deref(),
            );
            if EMIT_RUNS {
                #[cfg(test)]
                intrinsic_items_only_tests::record_run(current_path.len());
                // ⛔ `node.style.clone()` now clones the ARC. This wants the
                // VALUE — it is mutated below and stored in an `InlineRun`.
                let mut run_style = decoration_paint_style(engine, &node.style, font_px).into_owned();
                // Carry inline paint metadata from the nearest decorating/linking
                // ancestor. This is deliberately not cascade inheritance:
                // `text-decoration` stays non-inherited in computed style, but the
                // decorating box paints its line through descendant inline content.
                if let Some(ps) = parent_decoration {
                    if ps.text_decoration.underline {
                        run_style.text_decoration.underline = true;
                    }
                    if ps.text_decoration.overline {
                        run_style.text_decoration.overline = true;
                    }
                    if ps.text_decoration.strikethrough {
                        run_style.text_decoration.strikethrough = true;
                    }
                    if run_style.text_decoration_color.is_none() {
                        run_style.text_decoration_color =
                            Some(ps.text_decoration_color.unwrap_or(ps.color));
                    }
                    if run_style.text_decoration_style == TextDecorationStyle::Solid {
                        run_style.text_decoration_style = ps.text_decoration_style;
                    }
                    propagate_decoration_thickness(&mut run_style, ps);
                    // Propagate href from parent <a> element
                    if run_style.href.is_empty() && !ps.href.is_empty() {
                        run_style.href = ps.href.clone();
                    }
                    if run_style.vertical_align == VerticalAlign::Baseline
                        && ps.vertical_align != VerticalAlign::Baseline
                    {
                        run_style.vertical_align = ps.vertical_align.clone();
                    }
                }
                runs.push(InlineRun {
                    text_offset: start,
                    length: rendered_text.len(),
                    style: run_style,
                    path: current_path.clone(),
                    metrics: Some(InlineRunMetrics {
                        font_size: font_px,
                        ascent: item_ascent,
                        line_height: line_h,
                        letter_spacing: letter_s,
                        word_spacing: word_s,
                    }),
                });
            }
            *text_offset += rendered_text.len();
        }
        return;
    }

    // ── Forced line break ─────────────────────────────────────────────────
    if node.tag == "br" {
        *previous_collapsible_space = false;
        items.push(InlineItem {
            kind: InlineItemKind::ElementBreak { path: current_path.clone() },
            advance: 0.0,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
        return;
    }

    // ── Atomic inline-block ───────────────────────────────────────────────
    // Also treat inline elements that contain block-level children as atomic.
    // This handles the "block inside inline" case (e.g. <a><strong display:block>).
    let is_inline_with_block_children = !SPLIT_BLOCKS && inline_has_block_children(node);
    if is_inline_with_block_children
        && node.layout.margin_rect.h <= 0.0
        && node.layout.border_rect.h <= 0.0
    {
        return;
    }
    if is_atomic_inline_child(node, is_inline_with_block_children) {
        // Use the pre-laid-out border box plus the resolved margins. The
        // stored rectangle cannot express a negative outer size, but inline
        // advances can; Slashdot's nav uses `li { margin-left:-4px }`.
        let used_margin_w = node.layout.border_rect.w
            + node.layout.resolved_margin_left
            + node.layout.resolved_margin_right;
        let box_w = used_margin_w;
        // Prelayout supplies the actual box, including a legitimate zero
        // height. The containing line's strut provides its own font metrics.
        let box_h = node.layout.margin_rect.h;
        let full_path = current_path.clone();
        let (item_ascent, item_descent) = if matches!(
            node.used_display(),
            Display::InlineFlex | Display::InlineGrid
        ) {
            // Empty flex/grid containers have no content-derived baseline set.
            // Inline baseline synthesis uses the bottom margin edge, not the
            // content-box bottom cached by their layout finishers.
            let a = if node.layout.baseline > 0.0 && !node.has_layout_containment()
                && has_atomic_baseline_items(node)
            {
                (node.layout.baseline - node.layout.margin_rect.y).clamp(0.0, box_h)
            } else if node.tag == "button" {
                // Empty HTML buttons retain a control baseline at the content
                // edge, including appearance:none. Use actual box geometry;
                // borders, padding and margins must not become fixed offsets.
                (node.layout.content_rect.bottom() - node.layout.margin_rect.y).clamp(0.0, box_h)
            } else { box_h };
            (a, (box_h - a).max(0.0))
        } else if matches!(node.used_display(), Display::InlineBlock)
            || is_inline_with_block_children
        {
            // CSS 2.1 §10.8.1: baseline of an 'inline-block' is the baseline of its
            // LAST line box in normal flow, unless it has no in-flow line boxes
            // or overflow is not 'visible' — then baseline is the bottom margin edge.
            // Our atomic approximation for block-in-inline wrappers must also
            // use the exported descendant baseline, not always the bottom edge.
            let has_visible_overflow = matches!(node.style.overflow_x, Overflow::Visible)
                && matches!(node.style.overflow_y, Overflow::Visible);
            // The synthetic atomic wrapper still has computed display:inline,
            // so the normal applicability check excludes its containment.
            let contains_layout = node.has_layout_containment()
                || (is_inline_with_block_children && node.style.contain_layout);
            if has_visible_overflow && !contains_layout && node.layout.baseline > 0.0
            {
                let a = (node.layout.baseline - node.layout.margin_rect.y).max(0.0);
                (a, (box_h - a).max(0.0))
            } else {
                (box_h, 0.0)
            }
        } else {
            (box_h, 0.0)
        };
        let (item_ascent, item_descent) = if node.style.vertical_align == VerticalAlign::Middle {
            // CSS 2.1 §10.8.1: the midpoint of an atomic inline aligns with
            // the parent's baseline plus half its x-height. It does not sit
            // on the baseline with an extra strut descent below it.
            let mid = (parent_font_px * 0.25).min(box_h / 2.0);
            (box_h / 2.0 + mid, box_h / 2.0 - mid)
        } else {
            (item_ascent, item_descent)
        };
        items.push(InlineItem {
            kind: InlineItemKind::Atomic {
                path: full_path,
                display: node.used_display(),
            },
            advance: box_w,
            ascent: item_ascent,
            descent: item_descent,
            height: box_h,
            is_space: false,
            breakable: true,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
        *previous_collapsible_space = false;
        return;
    }

    #[cfg(test)]
    let (ascent, descent, line_h) = eager_metrics.unwrap_or_else(resolve_metrics);
    #[cfg(not(test))]
    let (ascent, descent, line_h) = resolve_metrics();

    // Intrinsic callers request the root's content width; its caller adds
    // the outer edges. Descendant inline boxes still contribute their edges.
    let has_inline_decoration = !CONTENT_ROOT && !node.is_text_node()
        && node.used_display() == Display::Inline;
    let (mut inline_left, mut inline_right, has_decoration) = if has_inline_decoration {
        let rb = engine.res_box(&node.style, font_px, 0.0, root_font_px);
        (rb.padding_left + rb.border_left + rb.margin_left,
            rb.padding_right + rb.border_right + rb.margin_right,
            [rb.padding_left, rb.padding_right, rb.padding_top, rb.padding_bottom,
                rb.border_left, rb.border_right, rb.border_top, rb.border_bottom,
                rb.margin_left, rb.margin_right].iter().any(|value| *value != 0.0))
    } else { (0.0, 0.0, false) };
    let cloned = has_inline_decoration
        && node.style.rare().box_decoration_break == crate::types::BoxDecorationBreak::Clone;
    if parent_direction == Direction::RTL {
        std::mem::swap(&mut inline_left, &mut inline_right);
    }
    let clone_owner = (cloned && (inline_left != 0.0 || inline_right != 0.0)).then(||
        continuations.get_or_insert_with(InlineContinuationPlan::default)
            .begin(&current_path, items.len(), inline_left, inline_right));
    // The owner's leading edge surrounds all of its content, including
    // generated ::before and direct text, not just its child nodes.
    if inline_left > 0.0 || cloned && inline_left != 0.0 {
        push_inline_decoration_edge(items, *text_offset, &current_path, inline_left, false);
    }

    if !node.style.before_content.is_empty() {
        let pseudo_style = node
            .style
            .before_style
            .as_deref()
            .unwrap_or_else(|| node.style.as_ref());
        emit_generated_inline_content_impl::<EMIT_RUNS>(
            engine,
            &node.style.before_content,
            pseudo_style,
            font_px,
            root_font_px,
            items,
            runs,
            text_offset,
            &current_path,
            previous_collapsible_space,
        );
    }

    // A terminal image alternative follows its materialized ::before, just
    // as an authored text child would, without changing the DOM child list.
    let fallback_before = node.uses_html_image_alt_flow().then(||
        node.effective_children().iter().position(|child| child.tag == "::before")).flatten();
    if let Some(index) = fallback_before {
        collect_items_with_continuations::<EMIT_RUNS, SPLIT_BLOCKS, false>(
            engine, &node.effective_children()[index], font_px, root_font_px,
            items, runs, text_offset, Some(index), false, &current_path,
            parent_decoration, previous_collapsible_space,
            inside_split || (SPLIT_BLOCKS && node.used_display() == Display::Inline),
            node.style.direction, continuations,
        );
    }
    // ── Own text ──────────────────────────────────────────────────────────
    let rendered_text = if generated_content.is_empty() {
        node.inline_text_source()
    } else {
        generated_content
    };
    if !rendered_text.is_empty() {
        let start = *text_offset;
        let (letter_s, word_s) = resolved_spacings(engine, &node.style, font_px, root_font_px);
        let (item_ascent, item_descent) =
            shifted_inline_metrics(&node.style.vertical_align, font_px, ascent, descent);
        tokenize_text(
            engine,
            rendered_text,
            node.style.white_space,
            start,
            font_px,
            item_ascent,
            item_descent,
            line_h,
            &current_path,
            items,
            node.style.used_font_weight(),
            node.style.font_style,
            &node.style.font_family,
            node.style.font_stretch,
            letter_s,
            word_s,
            node.style.word_break,
            node.style.overflow_wrap,
            node.style.hyphens,
            previous_collapsible_space,
            node.style.text_transform,
            &node.style.rare().tab_size,
            node.style.shaping_font_features().as_deref(),
        );
        if EMIT_RUNS {
            #[cfg(test)]
            intrinsic_items_only_tests::record_run(current_path.len());
            runs.push(InlineRun {
                text_offset: start,
                length: rendered_text.len(),
                style: decoration_paint_style(engine, &node.style, font_px).into_owned(),
                path: current_path.clone(),
                metrics: Some(InlineRunMetrics {
                    font_size: font_px,
                    ascent: item_ascent,
                    line_height: line_h,
                    letter_spacing: letter_s,
                    word_spacing: word_s,
                }),
            });
        }
        *text_offset += rendered_text.len();
    }

    // ── Recurse into children ─────────────────────────────────────────────
    if has_inline_decoration && is_empty_inline_flow_box(node) {
        items.push(InlineItem {
            kind: InlineItemKind::InlineBox { path: current_path.clone(), has_decoration, source_offset: *text_offset },
            advance: 0.0, ascent: 0.0, descent: 0.0, height: 0.0,
            is_space: false, breakable: false, break_after: false,
            hang_at_line_end: false, inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
    }
    let runs_before = runs.len();
    // Pass this element's style to children for inline visual effects that
    // apply through the inline box rather than normal CSS inheritance.
    let source_paint_style = if EMIT_RUNS {
        decoration_paint_style(engine, &node.style, font_px)
    } else { std::borrow::Cow::Borrowed(node.style.as_ref()) };
    let deco_source = if node.style.text_decoration.underline
        || node.style.text_decoration.overline
        || node.style.text_decoration.strikethrough
        || !node.style.href.is_empty()
        || node.style.vertical_align != VerticalAlign::Baseline
    {
        Some(source_paint_style.as_ref())
    } else {
        parent_decoration
    };
    if generated_content.is_empty() {
        for (i, child) in node.effective_children().iter().enumerate() {
            if fallback_before == Some(i) { continue; }
            collect_items_with_continuations::<EMIT_RUNS, SPLIT_BLOCKS, false>(
                engine,
                child,
                font_px,
                root_font_px,
                items,
                runs,
                text_offset,
                Some(i),
                false,
                &current_path,
                deco_source,
                previous_collapsible_space,
                inside_split || (SPLIT_BLOCKS && node.used_display() == Display::Inline),
                node.style.direction,
                continuations,
            );
        }
    }

    if !node.style.after_content.is_empty() {
        let pseudo_style = node
            .style
            .after_style
            .as_deref()
            .unwrap_or_else(|| node.style.as_ref());
        emit_generated_inline_content_impl::<EMIT_RUNS>(
            engine,
            &node.style.after_content,
            pseudo_style,
            font_px,
            root_font_px,
            items,
            runs,
            text_offset,
            &current_path,
            previous_collapsible_space,
        );
    }

    // Emit right decoration
    if inline_right > 0.0 || (cloned && inline_right != 0.0) {
        items.push(InlineItem {
            kind: InlineItemKind::Text {
                text_start: *text_offset,
                text_len: 0,
                path: current_path.clone(),
                tab_stop: None,
            },
            advance: inline_right,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: true,
            emergency_break: EmergencyBreak::None,
        });
    }
    if let Some(owner) = clone_owner {
        continuations.as_mut().unwrap().end(owner, items.len());
    }
    // CSS background-color is not inherited, but an inline element's background
    // must visually paint behind its descendant text runs.  Propagate this
    // element's background-color down to any child run that has none of its own.
    if EMIT_RUNS && node.style.background_color.a > 0 && !node.is_text_node() {
        for run in &mut runs[runs_before..] {
            if run.style.background_color.a == 0 {
                run.style.background_color = node.style.background_color;
            }
        }
    }
}

fn push_inline_decoration_edge(items: &mut Vec<InlineItem>, text_offset: usize,
    path: &[usize], advance: f32, end: bool) {
    items.push(InlineItem {
        kind: InlineItemKind::Text { text_start: text_offset, text_len: 0,
            path: path.to_vec(), tab_stop: None },
        advance, ascent: 0.0, descent: 0.0, height: 0.0,
        is_space: false, breakable: false, break_after: false, hang_at_line_end: false,
        inline_box_end: end, emergency_break: EmergencyBreak::None,
    });
}

pub(crate) fn generated_inline_content_in_flow(style: &ComputedStyle) -> bool {
    style.display != Display::None
        && !matches!(style.position, Position::Absolute | Position::Fixed)
}

#[inline]
fn emit_generated_inline_content(
    engine: &LayoutEngine,
    content: &str,
    style: &ComputedStyle,
    parent_font_px: f32,
    root_font_px: f32,
    items: &mut Vec<InlineItem>,
    runs: &mut Vec<InlineRun>,
    text_offset: &mut usize,
    path: &[usize],
    previous_collapsible_space: &mut bool,
) {
    emit_generated_inline_content_impl::<true>(engine, content, style, parent_font_px,
        root_font_px, items, runs, text_offset, path, previous_collapsible_space);
}

fn emit_generated_inline_content_impl<const EMIT_RUNS: bool>(
    engine: &LayoutEngine, content: &str, style: &ComputedStyle, parent_font_px: f32,
    root_font_px: f32, items: &mut Vec<InlineItem>, runs: &mut Vec<InlineRun>,
    text_offset: &mut usize, path: &[usize], previous_collapsible_space: &mut bool,
) {
    if content.is_empty() || !generated_inline_content_in_flow(style) {
        return;
    }
    let font_px = style.font_size_px(parent_font_px, root_font_px);
    let font_system = unsafe { engine.font_system.map(|fs| &mut *fs) };
    let (font_asc, font_desc, natural_lh) = font_metrics_for_style(font_system, style, font_px);
    let line_h = resolve_line_height(engine, style, font_px, root_font_px)
        .unwrap_or(natural_lh);
    let (ascent, descent) = used_line_metrics(font_asc, font_desc, line_h, &style.line_height);
    let rb = engine.res_box(style, font_px, 0.0, root_font_px);
    let mut left = rb.margin_left + rb.border_left + rb.padding_left;
    let mut right = rb.padding_right + rb.border_right + rb.margin_right;
    if style.direction == Direction::RTL { std::mem::swap(&mut left, &mut right); }
    let source_start = *text_offset;
    let source_end = source_start + content.len();
    if left > 0.0 {
        items.push(InlineItem {
            kind: InlineItemKind::GeneratedEdge { path: path.to_vec(), source_start, source_end, trailing: false },
            advance: left,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: false,
            emergency_break: EmergencyBreak::None,
        });
    }
    let start = *text_offset;
    let items_before_text = items.len();
    let (letter_s, word_s) = resolved_spacings(engine, style, font_px, root_font_px);
    let (item_ascent, item_descent) =
        shifted_inline_metrics(&style.vertical_align, font_px, ascent, descent);
    tokenize_text(
        engine,
        content,
        style.white_space,
        start,
        font_px,
        item_ascent,
        item_descent,
        line_h,
        path,
        items,
        style.used_font_weight(),
        style.font_style,
        &style.font_family,
        style.font_stretch,
        letter_s,
        word_s,
        style.word_break,
        style.overflow_wrap,
        style.hyphens,
        previous_collapsible_space,
        style.text_transform,
        &style.rare().tab_size,
        style.shaping_font_features().as_deref(),
    );
    let emitted_text_w = items[items_before_text..]
        .iter()
        .map(|item| item.advance)
        .sum::<f32>();
    if matches!(
        style.display,
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
    ) && !style.width.is_auto()
        && !style.width.has_percentage()
    {
        let target_w = engine.res_len_for_style(style, &style.width, font_px, 0.0, root_font_px);
        let extra = (target_w - emitted_text_w).max(0.0);
        if extra > 0.0 {
            items.push(InlineItem {
                kind: InlineItemKind::GeneratedEdge { path: path.to_vec(), source_start, source_end, trailing: true },
                advance: extra,
                ascent: 0.0,
                descent: 0.0,
                height: 0.0,
                is_space: false,
                breakable: false,
                break_after: false,
                hang_at_line_end: false,
                inline_box_end: false,
                emergency_break: EmergencyBreak::None,
            });
        }
    }
    if EMIT_RUNS {
        #[cfg(test)]
        intrinsic_items_only_tests::record_run(path.len());
        runs.push(InlineRun {
            text_offset: start,
            length: content.len(),
            style: decoration_paint_style(engine, style, font_px).into_owned(),
            path: path.to_vec(),
            metrics: Some(InlineRunMetrics {
                font_size: font_px,
                ascent,
                line_height: line_h,
                letter_spacing: letter_s,
                word_spacing: word_s,
            }),
        });
    }
    *text_offset += content.len();
    if right > 0.0 {
        items.push(InlineItem {
            kind: InlineItemKind::GeneratedEdge { path: path.to_vec(), source_start, source_end, trailing: true },
            advance: right,
            ascent: 0.0,
            descent: 0.0,
            height: 0.0,
            is_space: false,
            breakable: false,
            break_after: false,
            hang_at_line_end: false,
            inline_box_end: true,
            emergency_break: EmergencyBreak::None,
        });
    }
}

#[cfg(test)]
mod discarded_inline_metrics_tests {
    use super::*;

    thread_local! {
        static BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static CALLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn baseline_enabled() -> bool { BASELINE.with(|flag| flag.get()) }
    pub(super) fn record_metrics() {
        CALLS.with(|calls| {
            if let Some(count) = calls.get() { calls.set(Some(count + 1)); }
        });
    }

    struct Scope(bool, Option<usize>);
    impl Scope {
        fn enter(old: bool) -> Self {
            Self(BASELINE.with(|flag| flag.replace(old)), CALLS.with(|calls| calls.replace(Some(0))))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0));
            CALLS.with(|calls| calls.set(self.1));
        }
    }

    fn collect(engine: &LayoutEngine, node: &WebCore, old: bool) -> (String, usize, bool, usize) {
        let _scope = Scope::enter(old);
        let mut items = Vec::new();
        let mut runs = Vec::new();
        let mut offset = 3;
        let mut previous = true;
        collect_items_inner_impl::<true>(engine, node, 16.0, 16.0,
            &mut items, &mut runs, &mut offset, Some(2), true, &[1], None, &mut previous);
        (format!("{items:?}/{runs:?}"), offset, previous, CALLS.with(|calls| calls.get().unwrap()))
    }

    #[test]
    fn discarded_inline_metrics_atomic_br_exact_items_runs_and_zero_calls() {
        let _environment = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        for tag in ["br", "span", "img", "select", "input", "button", "a"] {
            for display in [Display::InlineBlock, Display::InlineFlex, Display::InlineGrid] {
                for align in [VerticalAlign::Baseline, VerticalAlign::Middle,
                    VerticalAlign::Top, VerticalAlign::Super] {
                    for overflow in [Overflow::Visible, Overflow::Hidden] {
                        for height in [0.0, 21.0] {
                            let mut node = WebCore::new(tag);
                            let style = std::sync::Arc::make_mut(&mut node.style);
                            style.display = if tag == "a" { Display::Inline } else { display };
                            style.font_family = "Rune Cache Fixture".into();
                            style.vertical_align = align.clone();
                            style.overflow_x = overflow;
                            style.overflow_y = overflow;
                            node.layout.border_rect = Rect::new(2.0, 3.0, 19.0, height);
                            node.layout.margin_rect = Rect::new(1.0, 2.0, 21.0, height);
                            node.layout.content_rect = Rect::new(3.0, 4.0, 17.0, height);
                            node.layout.baseline = 15.0;
                            node.layout.resolved_margin_left = -2.0;
                            node.layout.resolved_margin_right = 1.0;
                            if tag == "a" || matches!(display, Display::InlineFlex | Display::InlineGrid) {
                                let mut child = WebCore::new("div");
                                std::sync::Arc::make_mut(&mut child.style).display = Display::Block;
                                child.text = "baseline child".into();
                                child.layout.border_rect = node.layout.border_rect;
                                node.children.push(child);
                            }
                            for _ in 0..2 {
                                let expected = collect(&engine, &node, true);
                                let actual = collect(&engine, &node, false);
                                assert_eq!((&actual.0, actual.1, actual.2),
                                    (&expected.0, expected.1, expected.2),
                                    "{tag}/{display:?}/{align:?}/{overflow:?}/{height}");
                                assert_eq!(expected.3, 1);
                                assert_eq!(actual.3, 0);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn discarded_inline_metrics_text_precedes_atomic_and_normal_inline_keeps_metrics() {
        let mut fonts = cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        for tag in ["#text", "span"] {
            let mut node = WebCore::new(tag);
            node.text = "text first".into();
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.font_family = "Rune Cache Fixture".into();
            style.display = if tag == "#text" { Display::InlineBlock } else { Display::Inline };
            style.vertical_align = VerticalAlign::Super;
            let expected = collect(&engine, &node, true);
            let actual = collect(&engine, &node, false);
            assert_eq!(actual, expected);
            assert_eq!(actual.3, 1);
            assert!(actual.1 > 3);
        }
    }

    #[test]
    fn discarded_inline_metrics_bottom_edge_guard_eager_oracle() {
        for (guard, text) in [("overflow:hidden", "Label"), ("contain:layout", "Label"), ("", "")] {
            let html = format!(
                "<style>body{{margin:0;font:14px/20px sans-serif}}.row{{width:200px}}\
                .box{{display:flex;height:36px}}.wrapper{{{guard}}}#reference{{display:inline-block}}</style>\
                <div id=actual-row class=row><a id=actual class=wrapper><div class=box>{text}</div></a></div>\
                <div id=reference-row class=row><span id=reference class=wrapper><div class=box>{text}</div></span></div>"
            );
            // Both paths start with the same authored identities and cold geometry.
            let seed = crate::html::parse_html(&html);
            let run = |old| {
                let _scope = Scope::enter(old);
                let mut doc = seed.clone();
                let mut engine = LayoutEngine::new();
                let mut snapshots = Vec::new();
                for width in [800.0, 800.0, 600.0] {
                    engine.layout(&mut doc, width);
                    snapshots.push(doc.root.clone());
                }
                snapshots
            };
            let expected = run(true);
            let actual = run(false);
            // Check the old metrics oracle first, including every exported baseline.
            for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                compare(actual, expected);
                for id in ["#actual-row", "#reference-row", "#actual", "#reference"] {
                    let actual = crate::dom::query_selector(actual, id).unwrap();
                    let expected = crate::dom::query_selector(expected, id).unwrap();
                    assert_eq!(actual.layout.baseline.to_bits(), expected.layout.baseline.to_bits(),
                        "eager metrics baseline {guard}/{text}/{id}/pass{pass}");
                }
            }
            for (path, snapshots) in [("eager", &expected), ("deferred", &actual)] {
              for (pass, root) in snapshots.iter().enumerate() {
                let actual = crate::dom::query_selector(root, "#actual-row").unwrap();
                let reference = crate::dom::query_selector(root, "#reference-row").unwrap();
                let wrapper = crate::dom::query_selector(root, "#actual").unwrap();
                if guard.is_empty() && text.is_empty() {
                    // CSS 2 section 9.2.1.1 (Overview.bs:6186): empty inline
                    // edges around an in-flow block do not create a line strut.
                    assert!(wraps_only_block_flow(wrapper), "unguarded pure-block normalization");
                    assert!(actual.layout.line_cache.is_empty(), "block-flow row has no anonymous line");
                    assert!(wrapper.layout.line_cache.is_empty(), "wrapper has no synthetic line artifact");
                    assert!(!reference.layout.line_cache.is_empty(), "inline-block reference creates a line");
                    assert!(actual.effective_children().iter().all(|child| child.tag != "anonymous-block"));
                    let block = wrapper.effective_children().iter()
                        .find(|child| child.used_display() == Display::Flex).unwrap();
                    assert!((actual.layout.border_rect.y - block.layout.border_rect.y).abs() < 0.1);
                    assert!((actual.layout.border_rect.bottom() - block.layout.border_rect.bottom()).abs() < 0.1);
                    assert!((actual.layout.border_rect.h - 36.0).abs() < 0.1);
                    assert!((reference.layout.border_rect.h - 42.0).abs() < 0.1);
                    continue;
                }
                assert!((actual.layout.border_rect.h - reference.layout.border_rect.h).abs() < 0.1,
                    "after exact eager parity {path}/{guard}/{text}/pass{pass}: actual {:?}, reference {:?}; baselines {:?}/{:?}",
                    actual.layout.border_rect, reference.layout.border_rect,
                    actual.layout.baseline, reference.layout.baseline);
                assert!((actual.layout.border_rect.h - 42.0).abs() < 0.1,
                    "bottom-edge baseline must retain strut descent");
                assert!((actual.layout.baseline - wrapper.layout.margin_rect.bottom()).abs() < 0.1,
                    "{path}/{guard}/{text}/pass{pass}: line must align to wrapper bottom edge");
              }
            }
        }
    }

    fn cold(node: &mut WebCore) {
        node.layout = LayoutBox::default();
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
        for child in &mut node.children { cold(child); }
    }

    fn compare(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id),
            (&expected.tag, &expected.text, expected.node_id));
        assert_eq!(actual.style, expected.style);
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "exact layout for {} #{}", actual.tag, actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare(actual, expected); }
    }

    fn select_width(node: &WebCore) -> Option<u32> {
        if node.tag == "select" { return Some(node.layout.border_rect.w.to_bits()); }
        node.children.iter().find_map(select_width)
    }

    #[test]
    fn discarded_inline_metrics_cold_warm_resize_font_geometry_pixels() {
        let _environment = capture_font_metric_environment().install();
        set_font_metric_override("Later Discarded Metrics", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        let html = "<style>body{margin:0;font:16px/24px 'Later Discarded Metrics','Rune Cache Fixture'}\
            .atomic{display:inline-block;width:31px;height:20px;background:#ddffcc}\
            .flex{display:inline-flex}.grid{display:inline-grid}.clip{overflow:hidden}\
            .middle{vertical-align:middle}.super{vertical-align:super}.zero{height:0}\
            select,button,input{font:inherit}strong{display:block}</style>\
            <p>text <br><span class='atomic middle'>box</span>\
            <span class='atomic flex'>flex</span><span class='atomic grid super'>grid</span>\
            <span class='atomic clip'>clip</span><span class='atomic zero'></span>\
            <img width=12 height=9><select><option>All</option><option>Knowledge base</option></select>\
            <input size=4 value=text><button>Button</button><a><strong>block inside inline</strong></a> tail</p>";
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                renderer.use_tiles = tiled;
                let mut seed = renderer.load_html_vp(html, 320.0, 240.0);
                let mut font_widths = Vec::new();
                let mut font_pixels = Vec::new();
                let mut font_geometry = Vec::new();
                for arrived in [false, true] {
                    if arrived {
                        let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                        face.id = fontdb::ID::dummy();
                        face.families = vec![("Later Discarded Metrics".into(), fontdb::Language::English_UnitedStates)];
                        renderer.font_system.db_mut().push_face_info(face);
                        seed.mark_font_usage_changed();
                    }
                    assert_eq!(font_size_adjust_scale(&renderer.font_system,
                        "Later Discarded Metrics, Rune Cache Fixture"), if arrived { 1.25 } else { 1.0 });
                    let mut run = |old| {
                        let _scope = Scope::enter(old);
                        let mut doc = seed.clone();
                        cold(&mut doc.root);
                        let mut snapshots = Vec::new();
                        for width in [320.0, 320.0, 180.0, 320.0] {
                            let engine = renderer.layout_engine();
                            engine.viewport_h = 240.0;
                            engine.scale = scale;
                            engine.layout_no_cascade(&mut doc, width);
                            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut doc, &mut pixels, scale);
                            snapshots.push((doc.root.clone(), pixels.data().to_vec()));
                        }
                        (snapshots, CALLS.with(|calls| calls.get().unwrap()))
                    };
                    let (expected, old_calls) = run(true);
                    let (actual, calls) = run(false);
                    assert!(calls < old_calls, "discarded calls {calls} vs {old_calls}");
                    for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                        compare(&actual.0, &expected.0);
                        assert!(actual.1 == expected.1,
                            "pixels DPR{scale}/tiles{tiled}/font{arrived}/pass{pass}; first difference {:?}",
                            actual.1.iter().zip(&expected.1).position(|(a,b)| a != b));
                    }
                    font_pixels.push(actual[0].1.clone());
                    font_geometry.push(select_width(&actual[0].0).unwrap());
                    let paragraph = seed.query_selector("p").unwrap();
                    let engine = renderer.layout_engine();
                    font_widths.push(engine.measure_text_for_style("Knowledge base", 16.0,
                        &seed.get_node(paragraph).unwrap().style).to_bits());
                }
                assert_ne!(font_widths[0], font_widths[1], "installed face must change actual text metrics");
                assert_ne!(font_geometry[0], font_geometry[1], "font arrival must change select geometry");
                assert!(font_pixels[0] != font_pixels[1], "font arrival must affect actual pixels");
            }
        }
    }
}

#[cfg(test)]
mod intrinsic_items_only_tests {
    use super::*;

    thread_local! {
        static BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static RECORDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // [run/style constructions, owned run paths, copied path entries].
        static WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    }

    pub(super) fn baseline_enabled() -> bool { BASELINE.with(|flag| flag.get()) }
    pub(super) fn record_run(path_len: usize) {
        if RECORDING.with(|flag| flag.get()) {
            WORK.with(|work| {
                let mut value = work.get();
                value[0] += 1;
                value[1] += usize::from(path_len != 0);
                value[2] += path_len;
                work.set(value);
            });
        }
    }

    pub(super) struct Recording(bool);
    impl Recording {
        pub(super) fn enter() -> Self {
            Self(RECORDING.with(|flag| flag.replace(true)))
        }
    }
    impl Drop for Recording {
        fn drop(&mut self) { RECORDING.with(|flag| flag.set(self.0)); }
    }

    struct Baseline(bool);
    impl Baseline {
        fn enter(old: bool) -> Self { Self(BASELINE.with(|flag| flag.replace(old))) }
    }
    impl Drop for Baseline {
        fn drop(&mut self) { BASELINE.with(|flag| flag.set(self.0)); }
    }

    fn item_fields(items: &[InlineItem]) -> Vec<(String, [u32; 4], [bool; 6], EmergencyBreak)> {
        items.iter().map(|item| (format!("{:?}", item.kind),
            [item.advance, item.ascent, item.descent, item.height].map(f32::to_bits),
            [item.is_space, item.breakable, item.break_after, item.hang_at_line_end,
                item.inline_box_end, item.is_forced_break()],
            item.emergency_break)).collect()
    }

    fn inline_node(tag: &str, text: &str) -> WebCore {
        let mut node = WebCore::new(tag);
        node.text = text.into();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.display = Display::Inline;
        style.font_family = "Rune Cache Fixture".into();
        style.font_size = CssLength::Px(18.0);
        node
    }

    fn fixture(space: WhiteSpace) -> WebCore {
        let mut root = inline_node("span", "own אבג ");
        let style = std::sync::Arc::make_mut(&mut root.style);
        style.white_space = space;
        style.background_color = Color::rgb(10, 20, 30);
        style.vertical_align = VerticalAlign::Super;
        style.text_decoration.underline = true;
        style.href = "/intrinsic".into();
        style.before_content = "prefix ".into();
        style.after_content = " suffix".into();
        let mut text = inline_node("#text", "  a\tword\n漢字 e\u{301}  ");
        std::sync::Arc::make_mut(&mut text.style).white_space = space;
        let mut nested = inline_node("a", "nested words");
        nested.children.push(text.clone());
        let mut contents = inline_node("label", "");
        std::sync::Arc::make_mut(&mut contents.style).display = Display::Contents;
        contents.children.push(nested);
        let mut atomic = inline_node("span", "atomic");
        std::sync::Arc::make_mut(&mut atomic.style).display = Display::InlineBlock;
        atomic.layout.margin_rect = Rect::new(4.0, 5.0, 31.0, 22.0);
        atomic.layout.content_rect = atomic.layout.margin_rect;
        atomic.layout.baseline = 20.0;
        let mut float = inline_node("i", "floating");
        std::sync::Arc::make_mut(&mut float.style).float = Float::Left;
        let mut positioned = inline_node("b", "positioned");
        std::sync::Arc::make_mut(&mut positioned.style).position = Position::Absolute;
        let mut host = inline_node("aside", "");
        host.attach_shadow(ShadowMode::Open, "");
        host.children.push(inline_node("#text", "ignored light text"));
        host.shadow_root.as_mut().unwrap().children.push(text.clone());
        root.children.extend([text, contents, atomic, float, positioned, host, inline_node("br", "")]);
        root
    }

    #[test]
    fn intrinsic_items_only_preserves_every_item_offset_whitespace_and_font_observation() {
        let _environment = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        for font_turn in 0..2 {
            if font_turn == 1 {
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                clear_font_family_caches();
            }
            for space in [WhiteSpace::Normal, WhiteSpace::Nowrap, WhiteSpace::Pre,
                WhiteSpace::PreWrap, WhiteSpace::PreLine] {
                let mut node = fixture(space);
                if font_turn == 1 {
                    std::sync::Arc::make_mut(&mut node.style).font_family = "Missing Fixture, serif".into();
                }
                let fonts_ptr = &mut fonts as *mut _;
                for initial_space in [false, true] {
                    let run = |old| {
                        let _baseline = Baseline::enter(old);
                        let node = node.clone();
                        let mut engine = LayoutEngine::new();
                        engine.font_system = Some(fonts_ptr);
                        engine.viewport_w = 320.0;
                        engine.viewport_h = 200.0;
                        assert!(engine.text_width_cache.borrow().is_empty());
                        MEASURED_TEXT_WIDTHS.with(|cache| cache.borrow_mut().1.clear());
                        INLINE_SHAPES.with(|cache| *cache.borrow_mut() = InlineShapeCache::default());
                        INLINE_SHAPE_WORK.with(|work| work.set([0; 2]));
                        WORK.with(|work| work.set([0; 3]));
                        let mut items = Vec::new();
                        let mut offset = 7;
                        let mut collapsible = initial_space;
                        collect_intrinsic_items_continuing(&engine, &node, 16.0, 16.0,
                            &mut items, &mut offset, 2, false, &[1, 3], &mut collapsible);
                        (item_fields(&items), offset, collapsible,
                            INLINE_SHAPE_WORK.with(|work| work.get()), WORK.with(|work| work.get()),
                            font_paint_cache_scope(unsafe { &*engine.font_system.unwrap() }))
                    };
                    let expected = run(true);
                    let actual = run(false);
                    assert_eq!(actual.0.len(), expected.0.len(), "item count");
                    for (index, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                        assert_eq!(actual, expected,
                            "item {index}, whitespace {space:?}, font turn {font_turn}, initial space {initial_space}");
                    }
                    assert_eq!(actual.1, expected.1, "final byte offset");
                    assert_eq!(actual.2, expected.2, "collapsible-space state");
                    assert_eq!(actual.3, expected.3, "cold shaping operations");
                    assert!(actual.3[0] > 0, "both independently cold routes must actually shape text");
                    assert!(!actual.0.is_empty());
                    assert!(expected.4[0] >= 5 && expected.4[2] > expected.4[0]);
                    assert_eq!(actual.4, [0; 3]);
                    assert_eq!(actual.5, expected.5, "font resources/environment unchanged");
                }
            }
        }
    }

    fn compare_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id),
            (&expected.tag, &expected.text, expected.node_id));
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "all layout fields for {} #{}", actual.tag, actual.node_id);
        assert_eq!((actual.cascade_dirty, actual.has_dirty_descendant, actual.has_dirty_layout_descendant),
            (expected.cascade_dirty, expected.has_dirty_descendant, expected.has_dirty_layout_descendant));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare_tree(actual, expected); }
        match (&actual.shadow_root, &expected.shadow_root) {
            (Some(actual), Some(expected)) => {
                assert_eq!(actual.children.len(), expected.children.len());
                for (actual, expected) in actual.children.iter().zip(&expected.children) { compare_tree(actual, expected); }
            }
            (None, None) => {}
            _ => panic!("shadow attachment changed"),
        }
    }

    fn cold_geometry(node: &mut WebCore) {
        node.layout = LayoutBox::default();
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
        node.component_width = 0.0;
        node.component_height = 0.0;
        for child in &mut node.children { cold_geometry(child); }
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children { cold_geometry(child); }
        }
    }

    #[test]
    fn intrinsic_items_only_matches_real_cold_layout_pixels_and_eliminates_unused_run_work() {
        let _environment = capture_font_metric_environment().install();
        let cards: String = (0..48).map(|i| format!(
            "<section class=card><a>unique{i} אבג words <b>nested</b></a><span class=atomic>box{i}</span></section>"
        )).collect();
        let html = format!("<style>body{{margin:0;font:18px/24px 'Rune Cache Fixture'}}\
            main{{display:flex;flex-wrap:wrap;gap:3px}}.card{{display:grid;grid-template-columns:min-content auto;gap:2px}}\
            a{{background:#ddeeff;text-decoration:underline}}b{{vertical-align:super}}\
            .atomic{{display:inline-block;width:25px;height:20px}}\
            .card a::before{{content:'pre ';padding-left:2px}}.card a::after{{content:' end'}}\
            #contents{{display:contents}}#float{{float:left;width:auto}}</style>\
            <main>{cards}</main><p id=contents>space <b>other text</b></p>\
            <div id=float>float words</div><aside id=host></aside>");
        for scale in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut seed = renderer.load_html_vp(&html, 320.0, 200.0);
            let host = seed.query_selector("#host").unwrap();
            seed.get_box_by_id_mut(host).unwrap().attach_shadow(ShadowMode::Open,
                "<section style='display:grid;grid-template-columns:min-content auto'><b>shadow words</b><span>tail</span></section>");
            {
                let engine = renderer.layout_engine();
                engine.scale = scale;
                engine.layout(&mut seed, 320.0);
            }
            let mut prime = tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
            renderer.render(&mut seed, &mut prime, scale);
            // Strip only geometry to make both paths cold at each width, using
            // the same styled source IDs and the same font/database identity.
            let mut run = |old| {
                let _baseline = Baseline::enter(old);
                WORK.with(|work| work.set([0; 3]));
                let mut snapshots = Vec::new();
                for width in [320.0, 96.0, 180.0, 320.0] {
                    let mut doc = seed.clone();
                    cold_geometry(&mut doc.root);
                    let engine = renderer.layout_engine();
                    engine.viewport_h = 200.0;
                    engine.scale = scale;
                    engine.layout_no_cascade(&mut doc, width);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut doc, &mut pixels, scale);
                    snapshots.push((doc.root, pixels.data().to_vec()));
                }
                (snapshots, WORK.with(|work| work.get()))
            };
            let (expected, old_work) = run(true);
            let (actual, work) = run(false);
            assert!(old_work[0] >= 48 && old_work[1] >= 48 && old_work[2] > old_work[1],
                "real cold intrinsic run/style/path work: {old_work:?}");
            assert_eq!(work, [0; 3]);
            for (actual, expected) in actual.iter().zip(&expected) {
                compare_tree(&actual.0, &expected.0);
                assert_eq!(actual.1, expected.1, "cold pixels at DPR {scale}");
            }
        }
    }

    #[test]
    fn intrinsic_items_only_observes_fresh_style_text_generated_and_font_inputs() {
        let _environment = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        let mut node = fixture(WhiteSpace::Normal);
        for turn in 0..5 {
            match turn {
                1 => node.children[0].text = "changed longer words אבג".into(),
                2 => {
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.before_content = "different prefix".into();
                    style.font_size = CssLength::Px(24.0);
                    style.letter_spacing = CssLength::Px(1.25);
                }
                3 => node.children.reverse(),
                4 => {
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    clear_font_family_caches();
                    std::sync::Arc::make_mut(&mut node.style).font_family = "Missing Fixture, sans-serif".into();
                }
                _ => {}
            }
            let query = |old| {
                let _baseline = Baseline::enter(old);
                let min = engine.min_content_width_of_content(&node, 16.0, 16.0);
                let max = engine.max_content_width_of_content(&node, 16.0, 16.0);
                [min, max].map(f32::to_bits)
            };
            assert_eq!(query(false), query(true), "fresh intrinsic inputs turn {turn}");
        }
    }

    #[test]
    fn intrinsic_items_only_preserves_host_callback_order_and_layout() {
        let _environment = capture_font_metric_environment().install();
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let seed = renderer.load_html_vp("<style>body{margin:0;font:18px/24px 'Rune Cache Fixture'}\
            main{display:flex;flex-wrap:wrap}section{display:grid;grid-template-columns:min-content auto}\
            intrinsic-probe{display:inline-block}</style><main><section><span>first words</span>\
            <intrinsic-probe>probe</intrinsic-probe></section><section><span>second words</span>\
            <intrinsic-probe>other</intrinsic-probe></section></main>", 320.0, 200.0);
        let mut fonts = cache_test_font_system(false);
        for width in [320.0, 96.0, 180.0] {
            let run = |old| {
                let _baseline = Baseline::enter(old);
                let mut doc = seed.clone();
                cold_geometry(&mut doc.root);
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut fonts as *mut _);
                engine.viewport_h = 200.0;
                let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let observations = calls.clone();
                engine.component_registry.register("intrinsic-probe",
                    std::sync::Arc::new(move |node, width| {
                        let mut observations = observations.lock().unwrap();
                        observations.push((node.node_id, width.to_bits()));
                        (40.0 + (observations.len() % 2) as f32 * 3.0, 20.0)
                    }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                fn probe_ids(node: &WebCore, ids: &mut Vec<u32>) {
                    if node.tag == "intrinsic-probe" { ids.push(node.node_id); }
                    for child in &node.children { probe_ids(child, ids); }
                }
                let mut ids = Vec::new();
                probe_ids(&doc.root, &mut ids);
                assert_eq!(ids.len(), 2, "fixture must contain both registered components");
                engine.layout_geometry(&mut doc, width, 16.0);
                let observations = calls.lock().unwrap().clone();
                for id in ids {
                    assert!(observations.iter().any(|(observed, _)| *observed == id),
                        "cold layout must invoke registered component #{id}");
                }
                (doc.root, observations, engine.layout_call_count())
            };
            let mut run = run;
            let expected = run(true);
            let actual = run(false);
            assert!(!expected.1.is_empty(), "real host callbacks must run");
            assert_eq!(actual.1, expected.1);
            assert_eq!(actual.2, expected.2);
            compare_tree(&actual.0, &expected.0);
        }
    }
}

/// Used values of `letter-spacing` and `word-spacing`, in px.
///
/// `normal` computes to `auto` here, which is zero spacing — resolving it as a
/// length would hand back whatever `auto` degrades to.
fn resolved_spacings(
    engine: &LayoutEngine,
    style: &ComputedStyle,
    font_px: f32,
    root_font_px: f32,
) -> (f32, f32) {
    let res = |len: &CssLength| -> f32 {
        if len.is_auto() {
            0.0
        } else {
            engine.res_len_for_style(style, len, font_px, 0.0, root_font_px)
        }
    };
    (res(&style.letter_spacing), res(&style.word_spacing))
}

fn inline_measurement_text(text: &str, transform: TextTransform) -> std::borrow::Cow<'_, str> {
    if transform == TextTransform::None {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(
            crate::renderer::display_list_builder::apply_text_transform(text, transform),
        )
    }
}

#[cfg(test)]
thread_local! {
    static TOKENIZER_TRACKING_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TOKENIZER_TRACKING_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn inline_letter_tracking(text: &str, spacing: f32) -> f32 {
    let skip_count = spacing == 0.0;
    #[cfg(test)]
    let skip_count = skip_count && !TOKENIZER_TRACKING_BASELINE.with(|baseline| baseline.get());
    if skip_count {
        // Multiplication by a finite nonnegative character count preserves +/-0.
        return spacing;
    }
    let chars = text.chars();
    #[cfg(test)]
    let chars = chars.inspect(|_| TOKENIZER_TRACKING_VISITS.with(|visits| visits.set(visits.get() + 1)));
    spacing * chars.count() as f32
}

/// Split `text` at whitespace boundaries and emit word/space InlineItems.
/// For `white-space: pre`, `pre-wrap`, and `pre-line`, newlines (`\n`) produce
/// a forced `Break` item rather than being treated as a collapsible space.
///
/// `letter_spacing` and `word_spacing` are the resolved used values in px.
/// **They are part of the ADVANCE of the items, not a paint-time flourish**
/// (css-text-3 §8.1/§8.2): the same items are summed for the shrink-to-fit
/// width, walked by `break_one_line` to pick wrap points, and measured again
/// by `fill_char_x_for_line`. Leaving the spacing out of the advance sizes the
/// box for text narrower than what is painted into it, which clips the last
/// character inside an `overflow: hidden` box and overlaps the next inline
/// outside one.
fn tokenize_text(
    engine: &LayoutEngine,
    text: &str,
    white_space: WhiteSpace,
    base_offset: usize,
    font_px: f32,
    ascent: f32,
    descent: f32,
    line_h: f32,
    path: &[usize],
    items: &mut Vec<InlineItem>,
    font_weight: FontWeight,
    font_style: FontStyle,
    font_family: &str,
    font_stretch: f32,
    letter_spacing: f32,
    word_spacing: f32,
    word_break: WordBreak,
    overflow_wrap: OverflowWrap,
    hyphens: Hyphens,
    previous_collapsible_space: &mut bool,
    text_transform: TextTransform,
    tab_size: &TabSize,
    font_features: Option<&cosmic_text::FontFeatures>,
) {
    if text.is_empty() {
        return;
    }

    let preserve_newlines = matches!(
        white_space,
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces | WhiteSpace::PreLine
    );

    let measure_transformed = |engine: &LayoutEngine, s: &str| -> (f32, f32) {
        let transformed = inline_measurement_text(s, text_transform);
        let w = engine.measure_text_cached_with_features(
            &transformed,
            font_px,
            font_weight,
            font_style,
            font_family,
            font_stretch,
            font_features,
        );
        let tracking = inline_letter_tracking(&transformed, letter_spacing);
        (w, tracking)
    };

    let mut word_start = 0usize;
    let mut i = 0usize;
    let mut has_subword_breaks = false;
    // All measurement dependencies are fixed for this callback-free invocation.
    let mut ordinary_space_width = None;
    let mut tab_minimum = None;
    let mut emergency_items = Vec::new();

    while i <= text.len() {
        let at_end = i == text.len();
        let ch = if at_end {
            None
        } else {
            text[i..].chars().next()
        };
        let ch_len = ch.map_or(0, |c| c.len_utf8());
        let is_nl = matches!(ch, Some('\n')) && preserve_newlines;
        let is_space = ch.is_some_and(|c| {
            !is_nl
                && (c.is_ascii_whitespace()
                    || (white_space == WhiteSpace::BreakSpaces
                        && matches!(
                            c,
                            '\u{1680}' | '\u{2000}'
                                ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
                        )))
        });

        if (at_end || is_space || is_nl) && i > word_start {
            let first_word_item = items.len();
            // Emit word — use cached measurement to avoid redundant font shaping
            let word = &text[word_start..i];
            let break_before_word = (word_start > 0 || *previous_collapsible_space)
                && !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
            *previous_collapsible_space = false;
            let break_inside_word = matches!(word_break, WordBreak::BreakAll)
                && !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
            if break_inside_word {
                use unicode_segmentation::UnicodeSegmentation;
                for (rel, part) in word.grapheme_indices(true) {
                    let next = rel + part.len();
                    let (w, _) = measure_transformed(engine, part);
                    items.push(InlineItem {
                        kind: InlineItemKind::Text {
                            text_start: base_offset + word_start + rel,
                            text_len: next - rel,
                            path: path.to_vec(),
                            tab_stop: None,
                        },
                        advance: w + letter_spacing,
                        ascent,
                        descent,
                        height: line_h,
                        is_space: false,
                        breakable: break_before_word || rel > 0,
                        break_after: false,
                        hang_at_line_end: false,
                        inline_box_end: false,
                        emergency_break: EmergencyBreak::None,
                    });
                }
            } else if has_subword_breaks {
                let mut segment_start = 0usize;
                let mut starts_after_break = break_before_word;
                for (rel, ch) in word.char_indices() {
                    let next_rel = rel + ch.len_utf8();
                    if ch == '\u{00ad}' && hyphens != Hyphens::None {
                        if rel > segment_start {
                            let segment = &word[segment_start..rel];
                            let (w, tracking) = measure_transformed(engine, segment);
                            items.push(InlineItem {
                                kind: InlineItemKind::Text {
                                    text_start: base_offset + word_start + segment_start,
                                    text_len: rel - segment_start,
                                    path: path.to_vec(),
                                    tab_stop: None,
                                },
                                advance: w + tracking,
                                ascent,
                                descent,
                                height: line_h,
                                is_space: false,
                                breakable: starts_after_break,
                                break_after: false,
                                hang_at_line_end: false,
                                inline_box_end: false,
                                emergency_break: EmergencyBreak::None,
                            });
                        }
                        segment_start = next_rel;
                        starts_after_break = true;
                    } else {
                        let is_cjk = word_break != WordBreak::KeepAll
                            && ((ch >= '\u{3000}' && ch <= '\u{9fff}')
                                || (ch >= '\u{f900}' && ch <= '\u{faff}'));
                        let is_break_after =
                            ch == '-' || ch == '\u{2013}' || ch == '\u{2014}' || is_cjk;
                        let is_break_before_cjk = is_cjk && rel > segment_start;
                        if is_break_before_cjk {
                            let segment = &word[segment_start..rel];
                            let (w, tracking) = measure_transformed(engine, segment);
                            items.push(InlineItem {
                                kind: InlineItemKind::Text {
                                    text_start: base_offset + word_start + segment_start,
                                    text_len: rel - segment_start,
                                    path: path.to_vec(),
                                    tab_stop: None,
                                },
                                advance: w + tracking,
                                ascent,
                                descent,
                                height: line_h,
                                is_space: false,
                                breakable: starts_after_break,
                                break_after: false,
                                hang_at_line_end: false,
                                inline_box_end: false,
                                emergency_break: EmergencyBreak::None,
                            });
                            segment_start = rel;
                            starts_after_break = true;
                        }
                        if is_break_after {
                            let segment = &word[segment_start..next_rel];
                            let (w, tracking) = measure_transformed(engine, segment);
                            items.push(InlineItem {
                                kind: InlineItemKind::Text {
                                    text_start: base_offset + word_start + segment_start,
                                    text_len: next_rel - segment_start,
                                    path: path.to_vec(),
                                    tab_stop: None,
                                },
                                advance: w + tracking,
                                ascent,
                                descent,
                                height: line_h,
                                is_space: false,
                                breakable: starts_after_break,
                                break_after: false,
                                hang_at_line_end: false,
                                inline_box_end: false,
                                emergency_break: EmergencyBreak::None,
                            });
                            segment_start = next_rel;
                            starts_after_break = true;
                        }
                    }
                }
                if segment_start < word.len() {
                    let segment = &word[segment_start..];
                    let (w, tracking) = measure_transformed(engine, segment);
                    items.push(InlineItem {
                        kind: InlineItemKind::Text {
                            text_start: base_offset + word_start + segment_start,
                            text_len: word.len() - segment_start,
                            path: path.to_vec(),
                            tab_stop: None,
                        },
                        advance: w + tracking,
                        ascent,
                        descent,
                        height: line_h,
                        is_space: false,
                        breakable: starts_after_break,
                        break_after: false,
                        hang_at_line_end: false,
                        inline_box_end: false,
                        emergency_break: EmergencyBreak::None,
                    });
                }
            } else {
                let (w, tracking) = measure_transformed(engine, word);
                items.push(InlineItem {
                    kind: InlineItemKind::Text {
                        text_start: base_offset + word_start,
                        text_len: i - word_start,
                        path: path.to_vec(),
                        tab_stop: None,
                    },
                    advance: w + tracking,
                    ascent,
                    descent,
                    height: line_h,
                    is_space: false,
                    breakable: break_before_word,
                    break_after: false,
                    hang_at_line_end: false,
                    inline_box_end: false,
                    emergency_break: EmergencyBreak::None,
                });
            }
            if !matches!(white_space, WhiteSpace::Nowrap | WhiteSpace::Pre)
                && (matches!(
                    overflow_wrap,
                    OverflowWrap::Anywhere | OverflowWrap::BreakWord
                ) || word_break == WordBreak::BreakWord)
            {
                use unicode_segmentation::UnicodeSegmentation;
                emergency_items.extend(items.drain(first_word_item..));
                for item in emergency_items.drain(..) {
                    let InlineItemKind::Text {
                        text_start,
                        text_len,
                        ..
                    } = &item.kind
                    else {
                        items.push(item);
                        continue;
                    };
                    let start = *text_start;
                    let segment = &text[start - base_offset..start - base_offset + text_len];
                    let first_part = items.len();
                    for (offset, grapheme) in segment.grapheme_indices(true) {
                        let mut part = item.clone();
                        if let InlineItemKind::Text {
                            text_start,
                            text_len,
                            ..
                        } = &mut part.kind
                        {
                            *text_start = start + offset;
                            *text_len = grapheme.len();
                        }
                        let (width, tracking) = measure_transformed(engine, grapheme);
                        part.advance = width + tracking;
                        part.breakable = offset == 0 && item.breakable;
                        part.emergency_break = if offset == 0 {
                            EmergencyBreak::None
                        } else if overflow_wrap == OverflowWrap::Anywhere
                            || word_break == WordBreak::BreakWord
                        {
                            EmergencyBreak::MinContent
                        } else {
                            EmergencyBreak::WrapOnly
                        };
                        items.push(part);
                    }
                    // Character-by-character shaping omits kerning across the
                    // emergency break opportunities. Preserve the measured
                    // width of the unsplit run until a break is actually used.
                    let separate_width: f32 =
                        items[first_part..].iter().map(|part| part.advance).sum();
                    if separate_width > 0.0 {
                        let ratio = item.advance / separate_width;
                        for part in &mut items[first_part..] {
                            part.advance *= ratio;
                        }
                    }
                }
            }
        }
        if at_end {
            break;
        }
        if is_nl || is_space {
            has_subword_breaks = false;
        } else if !has_subword_breaks {
            has_subword_breaks = ch.is_some_and(|ch| {
                (ch == '\u{00ad}' && hyphens != Hyphens::None)
                    || matches!(ch, '-' | '\u{2013}' | '\u{2014}')
                    || (word_break != WordBreak::KeepAll
                        && matches!(ch, '\u{3000}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'))
            });
        }

        if is_nl {
            *previous_collapsible_space = false;
            // Newline in a pre-like context: forced line break.
            // The newline byte itself is represented as a 1-byte Text item with
            // zero advance so caret offsets stay in sync.
            items.push(InlineItem {
                kind: InlineItemKind::Text {
                    text_start: base_offset + i,
                    text_len: ch_len,
                    path: path.to_vec(),
                    tab_stop: None,
                },
                advance: 0.0,
                ascent,
                descent,
                height: line_h,
                is_space: false,
                breakable: false,
                break_after: false,
                hang_at_line_end: false,
                inline_box_end: false,
                emergency_break: EmergencyBreak::None,
            });
            items.push(InlineItem {
                kind: InlineItemKind::Break,
                advance: 0.0,
                ascent,
                descent,
                height: line_h,
                is_space: false,
                breakable: false,
                break_after: false,
                hang_at_line_end: false,
                inline_box_end: false,
                emergency_break: EmergencyBreak::None,
            });
            i += ch_len;
            word_start = i;
            continue;
        }

        if is_space {
            // Emit one space item per space character so caret byte offsets stay in sync.
            // (Previously all consecutive spaces were collapsed to one rendered item,
            //  causing the caret to drift right while text stayed left.)
            let preserved = matches!(
                white_space,
                WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces
            );
            let space_text = if preserved && ch != Some('\t') {
                &text[i..i + ch_len]
            } else {
                " "
            };
            let measure_space = || engine.measure_text_cached_with_features(
                space_text, font_px, font_weight, font_style, font_family, font_stretch,
                font_features,
            );
            let space_w = if space_text == " " {
                *ordinary_space_width.get_or_insert_with(measure_space)
            } else {
                measure_space()
            };
            // A space is a word separator (css-text-3 §8.1) and a character
            // (§8.2), so it carries both spacings.
            let space_w = space_w + word_spacing + letter_spacing;
            let tab_stop = if preserved && ch == Some('\t') {
                let interval = match tab_size {
                    TabSize::Number(number) => number * space_w,
                    TabSize::Length(length) => length.resolve(font_px, 0.0, font_px),
                }.max(0.0);
                let minimum = *tab_minimum.get_or_insert_with(|| {
                    0.5 * engine.measure_text_cached_with_features(
                        "0", font_px, font_weight, font_style, font_family, font_stretch,
                        font_features)
                });
                Some(TabStop { interval, minimum })
            } else { None };
            // In white-space:pre / pre-wrap, spaces are significant (not collapsible).
            // Mark them as non-space so break_one_line doesn't strip leading whitespace,
            // and non-breakable in pre mode (only \n breaks lines).
            let preserve_spaces = preserved;
            let collapsible_space = !preserve_spaces;
            let advance = if collapsible_space && *previous_collapsible_space {
                0.0
            } else {
                space_w
            };
            items.push(InlineItem {
                kind: InlineItemKind::Text {
                    text_start: base_offset + i,
                    text_len: ch_len,
                    path: path.to_vec(),
                    tab_stop,
                },
                advance,
                ascent,
                descent,
                height: line_h,
                is_space: !preserve_spaces,
                breakable: !matches!(
                    white_space,
                    WhiteSpace::Nowrap | WhiteSpace::Pre | WhiteSpace::BreakSpaces
                ),
                break_after: white_space == WhiteSpace::BreakSpaces,
                hang_at_line_end: white_space == WhiteSpace::PreWrap,
                inline_box_end: false,
                emergency_break: EmergencyBreak::None,
            });
            *previous_collapsible_space = collapsible_space;
            i += ch_len; // consume exactly one space character
            word_start = i;
            continue;
        }

        i += ch_len;
    }
}

#[cfg(test)]
mod tokenizer_reuse_tests {
    use super::*;

    fn tokenize(engine: &LayoutEngine, text: &str, style: &ComputedStyle) -> Vec<InlineItem> {
        let font_px = style.font_size_px(16.0, 16.0);
        let (letter, word) = resolved_spacings(engine, style, font_px, 16.0);
        let mut items = Vec::new();
        let mut previous_space = false;
        tokenize_text(
            engine, text, style.white_space, 7, font_px, 10.0, 2.0, 12.0,
            &[2, 1], &mut items, style.used_font_weight(), style.font_style,
            &style.font_family, style.font_stretch, letter, word,
            style.word_break, style.overflow_wrap, style.hyphens, &mut previous_space,
            style.text_transform, &style.rare().tab_size,
            style.shaping_font_features().as_deref(),
        );
        items
    }

    fn source<'a>(text: &'a str, item: &InlineItem) -> &'a str {
        let InlineItemKind::Text { text_start, text_len, ref path, .. } = item.kind else {
            panic!("expected a text item");
        };
        assert_eq!(path, &[2, 1]);
        &text[text_start - 7..text_start - 7 + text_len]
    }

    #[test]
    fn zero_tracking_skips_recount_and_preserves_signed_zero_and_nonzero_bits() {
        for text in ["", "ffi", "a\u{301}", "STRASSE", "\u{0627}\u{0644}"] {
            for spacing in [0.0, -0.0, 1.25, -0.5, f32::from_bits(0x7fc1_2345),
                f32::INFINITY, f32::NEG_INFINITY] {
                TOKENIZER_TRACKING_VISITS.with(|visits| visits.set(0));
                let expected = spacing * text.chars().count() as f32;
                let actual = inline_letter_tracking(text, spacing);
                assert_eq!(actual.to_bits(), expected.to_bits(), "text={text:?}, spacing={spacing:?}");
                assert_eq!(TOKENIZER_TRACKING_VISITS.with(|visits| visits.get()),
                    if spacing == 0.0 { 0 } else { text.chars().count() });
            }
        }
    }

    #[test]
    fn zero_tracking_tokenization_matches_recount_baseline_exactly() {
        struct TrackingBaseline(bool);
        impl Drop for TrackingBaseline {
            fn drop(&mut self) {
                TOKENIZER_TRACKING_BASELINE.with(|baseline| baseline.set(self.0));
            }
        }

        let mut fonts = cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        for text in ["Repeated SAP labels", "stra\u{00df}e a\u{301}-b\u{00ad}cd\n\t\u{05d0}\u{05d1} x\u{00a0}y"] {
            for scale in [1.0, 2.0] {
                engine.scale = scale;
                for whitespace in [WhiteSpace::Normal, WhiteSpace::BreakSpaces] {
                    for transform in [TextTransform::None, TextTransform::Uppercase] {
                        for word_break in [WordBreak::Normal, WordBreak::BreakAll] {
                            for spacing in [0.0, -0.0, 0.75, -0.5, f32::NAN] {
                                let mut style = ComputedStyle::default();
                                style.font_family = "Rune Cache Fixture".into();
                                style.white_space = whitespace;
                                style.text_transform = transform;
                                style.word_break = word_break;
                                style.letter_spacing = CssLength::Px(spacing);
                                TOKENIZER_TRACKING_VISITS.with(|visits| visits.set(0));
                                let expected = {
                                    let _baseline = TrackingBaseline(
                                        TOKENIZER_TRACKING_BASELINE.with(|baseline| baseline.replace(true)));
                                    tokenize(&engine, text, &style)
                                };
                                let baseline_visits = TOKENIZER_TRACKING_VISITS.with(|visits| visits.get());
                                assert!(baseline_visits > 0);
                                TOKENIZER_TRACKING_VISITS.with(|visits| visits.set(0));
                                let actual = tokenize(&engine, text, &style);
                                assert_eq!(actual.len(), expected.len());
                                for (actual, expected) in actual.iter().zip(&expected) {
                                    match (&actual.kind, &expected.kind) {
                                        (InlineItemKind::Text { text_start: a_start, text_len: a_len, path: a_path, tab_stop: a_tab },
                                         InlineItemKind::Text { text_start: e_start, text_len: e_len, path: e_path, tab_stop: e_tab }) => {
                                            assert_eq!((a_start, a_len, a_path), (e_start, e_len, e_path));
                                            assert_eq!(a_tab.map(|tab| (tab.interval.to_bits(), tab.minimum.to_bits())),
                                                e_tab.map(|tab| (tab.interval.to_bits(), tab.minimum.to_bits())));
                                        }
                                        (InlineItemKind::Break, InlineItemKind::Break) => {}
                                        _ => panic!("token kinds differ: {:?} vs {:?}", actual.kind, expected.kind),
                                    }
                                    assert_eq!([actual.advance, actual.ascent, actual.descent, actual.height].map(f32::to_bits),
                                        [expected.advance, expected.ascent, expected.descent, expected.height].map(f32::to_bits));
                                    assert_eq!((actual.is_space, actual.breakable, actual.break_after,
                                        actual.hang_at_line_end, actual.inline_box_end, actual.emergency_break),
                                        (expected.is_space, expected.breakable, expected.break_after,
                                        expected.hang_at_line_end, expected.inline_box_end, expected.emergency_break));
                                }
                                let (letter, _) = resolved_spacings(&engine, &style, 16.0, 16.0);
                                assert_eq!(TOKENIZER_TRACKING_VISITS.with(|visits| visits.get()),
                                    if letter == 0.0 { 0 } else { baseline_visits });
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn identity_transform_borrows_and_expanding_transform_keeps_source_offsets() {
        let text = "stra\u{00df}e";
        let borrowed = inline_measurement_text(text, TextTransform::None);
        assert!(matches!(borrowed, std::borrow::Cow::Borrowed(_)));
        assert_eq!(borrowed.as_ptr(), text.as_ptr());
        let engine = LayoutEngine::new();
        let mut style = ComputedStyle::default();
        style.text_transform = TextTransform::Uppercase;
        style.letter_spacing = CssLength::Px(1.25);
        let items = tokenize(&engine, text, &style);
        assert_eq!(items.len(), 1);
        assert_eq!(source(text, &items[0]), text);
        let transformed = "STRASSE";
        let expected = engine.measure_text_cached_with_stretch(
            transformed, style.font_size_px(16.0, 16.0), style.used_font_weight(),
            style.font_style, &style.font_family, style.font_stretch,
        ) + 1.25 * transformed.chars().count() as f32;
        assert_eq!(items[0].advance.to_bits(), expected.to_bits());
    }

    #[test]
    fn whitespace_reuse_is_local_to_typography_and_preserves_unicode_and_tabs() {
        for icons in [false, true] {
            let mut fonts = cache_test_font_system(icons);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            for (px, scale, letter, word) in [(16.0, 1.0, 0.0, 0.0), (23.0, 2.0, -0.5, 3.0)] {
                engine.scale = scale;
                let mut style = ComputedStyle::default();
                style.font_family = "Rune Cache Fixture".into();
                style.font_size = CssLength::Px(px);
                style.white_space = WhiteSpace::BreakSpaces;
                style.letter_spacing = CssLength::Px(letter);
                style.word_spacing = CssLength::Px(word);
                if scale > 1.0 {
                    style.font_weight = FontWeight::Bold;
                    style.font_style = FontStyle::Italic;
                    style.font_stretch = 125.0;
                    style.font_family = "missing, Rune Cache Fixture, serif".into();
                }
                style.rare_mut().tab_size = TabSize::Number(4.0);
                let text = " \t\u{2003} \t";
                let items = tokenize(&engine, text, &style);
                assert_eq!(items.len(), 5);
                let measure = |sample| engine.measure_text_cached_with_stretch(
                    sample, px, style.used_font_weight(), style.font_style,
                    &style.font_family, style.font_stretch,
                );
                for item in &items {
                    let sample = source(text, item);
                    let expected = measure(if sample == "\t" { " " } else { sample }) + word + letter;
                    assert_eq!(item.advance.to_bits(), expected.to_bits());
                    assert!(!item.is_space);
                    assert!(item.break_after);
                    if let InlineItemKind::Text { tab_stop: Some(stop), .. } = item.kind {
                        assert_eq!(sample, "\t");
                        assert_eq!(stop.interval, (4.0 * expected).max(0.0));
                        assert_eq!(stop.minimum, 0.5 * measure("0"));
                        assert_eq!(item.advance_at(0.0), item.advance_at(stop.interval));
                    } else {
                        assert_ne!(sample, "\t");
                    }
                }
            }
        }
    }

    #[test]
    fn fused_word_scan_resets_at_spaces_and_newlines_and_honors_keep_all() {
        let engine = LayoutEngine::new();
        let mut style = ComputedStyle::default();
        style.white_space = WhiteSpace::PreLine;
        style.hyphens = Hyphens::Manual;
        let text = "ab-cd plain\nef\u{00ad}gh \u{4e00}\u{4e01}";
        let items = tokenize(&engine, text, &style);
        let words: Vec<_> = items.iter().filter(|item| {
            !item.is_space && !item.is_forced_break()
                && source(text, item) != "\n"
        }).map(|item| (source(text, item), item.breakable)).collect();
        assert_eq!(words, vec![("ab-", false), ("cd", true), ("plain", true),
            ("ef", true), ("gh", true), ("\u{4e00}", true), ("\u{4e01}", true)]);
        assert_eq!(items.iter().filter(|item| item.is_forced_break()).count(), 1);
        style.word_break = WordBreak::KeepAll;
        style.hyphens = Hyphens::None;
        let text = "ef\u{00ad}gh \u{4e00}\u{4e01}";
        let items = tokenize(&engine, text, &style);
        assert_eq!(items.len(), 3);
        assert_eq!(source(text, &items[0]), "ef\u{00ad}gh");
        assert_eq!(source(text, &items[2]), "\u{4e00}\u{4e01}");
        style.white_space = WhiteSpace::Normal;
        let collapsed = tokenize(&engine, "  a\t \nb", &style);
        assert_eq!(collapsed.len(), 7);
        assert!(collapsed[0].advance > 0.0);
        assert_eq!(collapsed[1].advance, 0.0);
        assert!(collapsed[3].advance > 0.0);
        assert_eq!(collapsed[4].advance, 0.0);
        assert_eq!(collapsed[5].advance, 0.0);
        assert!(collapsed[6].breakable);
    }

    #[test]
    fn emergency_scratch_reuse_preserves_graphemes_advances_and_width_dependent_wraps() {
        let engine = LayoutEngine::new();
        let mut style = ComputedStyle::default();
        style.overflow_wrap = OverflowWrap::Anywhere;
        let text = "a\u{301}bc def";
        let items = tokenize(&engine, text, &style);
        let sources: Vec<_> = items.iter().map(|item| source(text, item)).collect();
        assert_eq!(sources, vec!["a\u{301}", "b", "c", " ", "d", "e", "f"]);
        for index in [1, 2, 5, 6] {
            assert_eq!(items[index].emergency_break, EmergencyBreak::MinContent);
            assert!(!items[index].breakable);
        }
        for (range, word) in [(0..3, "a\u{301}bc"), (4..7, "def")] {
            let expected = engine.measure_text_cached_with_stretch(
                word, style.font_size_px(16.0, 16.0), style.used_font_weight(),
                style.font_style, &style.font_family, style.font_stretch,
            );
            let actual: f32 = items[range].iter().map(|item| item.advance).sum();
            assert!((actual - expected).abs() < 0.001);
        }
        let wide = break_lines(&items, 1000.0);
        let narrow = break_lines(&items, items[0].advance + 0.01);
        assert_eq!(wide.len(), 1);
        assert!(narrow.len() > wide.len());
        assert_eq!(break_lines(&items, 1000.0).len(), wide.len());
        style.overflow_wrap = OverflowWrap::BreakWord;
        let wrap_only = tokenize(&engine, text, &style);
        assert_eq!(wrap_only[1].emergency_break, EmergencyBreak::WrapOnly);
        assert_eq!(wrap_only[5].emergency_break, EmergencyBreak::WrapOnly);
    }

    #[test]
    fn font_spans_keep_whole_clusters_order_and_uncovered_fallback() {
        let mut fonts = cache_test_font_system(false);
        let attrs = Attrs::new().family(Family::Serif);
        assert!(css_font_spans(&mut fonts, "", "Rune Cache Fixture", &attrs).is_empty());
        let text = "abc \u{10ffff}\u{301} def";
        let spans = css_font_spans(&mut fonts, text, "missing, Rune Cache Fixture, serif", &attrs);
        assert_eq!(spans.iter().map(|(text, _)| *text).collect::<String>(), text);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[1].0, "\u{10ffff}\u{301}");
        assert_eq!(spans[1].1, cosmic_text::AttrsOwned::new(&attrs));
        let covered = css_font_spans(&mut fonts, "abc def", "Rune Cache Fixture, serif", &attrs);
        assert_eq!(covered.len(), 1);
        assert_eq!(covered[0].0, "abc def");
    }
}

// ─── Per-line breaker ─────────────────────────────────────────────────────────

/// Break one line from `items[start_idx..]` fitting in `avail_w`.
///
/// Returns `(line_start, line_end, next_start, was_forced_break)`:
/// - `items[line_start..line_end]` are on the current line.
/// - `items[next_start..]` remain for subsequent lines.
/// - `was_forced_break` is true if a `<br>` item terminated the line.
fn break_one_line(
    items: &[InlineItem],
    start_idx: usize,
    avail_w: f32,
) -> (usize, usize, usize, bool) {
    break_one_line_at_origin(items, start_idx, avail_w, 0.0, None, true)
}

fn inline_width_at(items: &[InlineItem], origin: f32) -> f32 {
    items.iter().fold(0.0, |width, item| width + item.advance_at(origin + width))
}

fn break_one_line_at_origin(
    items: &[InlineItem], start_idx: usize, avail_w: f32, origin: f32,
    continuations: Option<ClonePlanView<'_>>, continuation_start: bool,
) -> (usize, usize, usize, bool) {
    const LINE_BREAK_EPSILON: f32 = 0.01;
    // Skip leading spaces
    let mut i = start_idx;
    while i < items.len() && items[i].is_space {
        i += 1;
    }
    let line_start = i;

    let mut cur_w = if continuation_start {
        continuations.map_or(0.0, |plan| plan.state(line_start).leading)
    } else { 0.0 };
    let mut has_visible_content = false;
    let mut last_ink = None;
    let mut last_bp: Option<usize> = None; // items index of last break opportunity
    let mut emergency_bp: Option<usize> = None;
    let mut clone_cursor = continuations.map(|plan| plan.cursor(line_start));

    while i < items.len() {
        let item = &items[i];
        let clone_before = clone_cursor.as_mut().map_or_else(CloneBoundaryState::default, |cursor| cursor.advance(i));

        if matches!(item.kind, InlineItemKind::Block { .. }) {
            let mut end = i;
            while end > line_start && items[end - 1].is_space { end -= 1; }
            // Unlike a forced newline, the block must be consumed by flow
            // placement, never measured as a line or an inline baseline.
            return (line_start, end, i, true);
        }

        // Forced break: terminate line here, consume the break item
        if item.is_forced_break() {
            let mut line_end = i;
            while line_end > line_start && items[line_end - 1].is_space {
                line_end -= 1;
            }
            let mut next = i + 1;
            while next < items.len() && items[next].is_space {
                next += 1;
            }
            return (line_start, line_end, next, true);
        }

        // Pre-wrap preserves this whitespace on the preceding line even when
        // its advance overflows. A following word may wrap after the sequence.
        if item.hang_at_line_end && has_visible_content {
            cur_w += item.advance_at(origin + cur_w);
            last_bp = Some(i + 1);
            i += 1;
            continue;
        }

        // A closing inline edge cannot be separated from the preceding
        // content. Carry a whitespace break past the edge, not before it.
        if item.inline_box_end && last_bp == Some(i) {
            cur_w += item.advance_at(origin + cur_w);
            last_bp = Some(i + 1);
            i += 1;
            continue;
        }

        // Text items mark a break opportunity before the item. Atomic
        // inline-level boxes mark one after the box, but only after this item
        // has actually fit; otherwise the overflowing item would be included
        // on the previous line.
        if item.breakable
            && has_visible_content
            && !matches!(item.kind, InlineItemKind::Atomic { .. })
        {
            let boundary = continuations.map_or(i, |plan| plan.break_boundary(i, line_start, last_ink, clone_before.owner));
            if boundary > line_start { last_bp = Some(boundary); }
        }
        if item.emergency_break != EmergencyBreak::None && has_visible_content {
            let boundary = continuations.map_or(i, |plan| plan.break_boundary(i, line_start, last_ink, clone_before.owner));
            if boundary > line_start { emergency_bp = Some(boundary); }
        }

        let new_w = cur_w + item.advance_at(origin + cur_w);
        let closing = clone_cursor.as_mut().map_or(0.0, |cursor| cursor.advance(i + 1).trailing);
        if new_w + closing > avail_w + LINE_BREAK_EPSILON && has_visible_content {
            if let Some(bp) = last_bp {
                let gap_w = items
                    .get(bp)
                    .filter(|it| it.is_space)
                    .map_or(0.0, |it| it.advance);
                let atomic_gap = gap_w > 0.0
                    && bp > line_start
                    && matches!(items[bp - 1].kind, InlineItemKind::Atomic { .. })
                    && matches!(item.kind, InlineItemKind::Atomic { .. });
                if atomic_gap && new_w + closing - gap_w <= avail_w + LINE_BREAK_EPSILON {
                    cur_w = new_w;
                    if continuations.is_some() && inline_item_has_ink(item) { last_ink = Some(i); }
                    i += 1;
                    continue;
                }
            }
            if let Some(bp) = last_bp.or(emergency_bp) {
                // Trim trailing spaces from line
                let mut line_end = bp;
                while line_end > line_start && items[line_end - 1].is_space {
                    line_end -= 1;
                }
                // Skip leading spaces at start of next line
                let mut next = bp;
                while next < items.len() && items[next].is_space {
                    next += 1;
                }
                return (line_start, line_end, next, false);
            } else {
                // No valid break point: this is one unbreakable run. Let it
                // overflow the line instead of splitting generated box-model
                // fragments away from their glyph/content.
                cur_w = new_w;
                if continuations.is_some() && inline_item_has_ink(item) { last_ink = Some(i); }
                if item.break_after {
                    last_bp = Some(i + 1);
                }
                i += 1;
                continue;
            }
        }

        cur_w = new_w;
        if continuations.is_some() && inline_item_has_ink(item) { last_ink = Some(i); }
        has_visible_content |= inline_item_has_visible_flow_content(item);
        if item.break_after
            || (item.breakable && matches!(item.kind, InlineItemKind::Atomic { .. }))
        {
            last_bp = Some(i + 1);
        }
        i += 1;
    }

    // Consumed all items: trim trailing spaces from line_end
    let mut line_end = i;
    while line_end > line_start && items[line_end - 1].is_space {
        line_end -= 1;
    }
    (line_start, line_end, i, false)
}

fn balanced_wrap_width(items: &[InlineItem], max_w: f32, continuations: Option<ClonePlanView<'_>>) -> f32 {
    if !max_w.is_finite() || max_w <= 0.0 || items.is_empty() {
        return max_w;
    }
    let greedy = line_stats_for_width(items, max_w, continuations);
    if greedy.count <= 1 {
        return max_w;
    }

    let min_w = items
        .iter()
        .filter(|item| inline_item_has_visible_flow_content(item))
        .map(|item| item.advance)
        .fold(1.0_f32, f32::max)
        .min(max_w);
    let mut lo = min_w;
    let mut hi = max_w;
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        let stats = line_stats_for_width(items, mid, continuations);
        if stats.count > greedy.count {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi.clamp(min_w, max_w)
}

fn pretty_wrap_width(items: &[InlineItem], max_w: f32, continuations: Option<ClonePlanView<'_>>) -> f32 {
    if !max_w.is_finite() || max_w <= 0.0 || items.is_empty() {
        return max_w;
    }
    let greedy = line_stats_for_width(items, max_w, continuations);
    if greedy.count <= 1 || !greedy.last_line_is_single_word {
        return max_w;
    }
    let balanced = balanced_wrap_width(items, max_w, continuations);
    let balanced_stats = line_stats_for_width(items, balanced, continuations);
    if balanced_stats.count == greedy.count && !balanced_stats.last_line_is_single_word {
        balanced
    } else {
        max_w
    }
}

#[derive(Default)]
struct LineStats {
    count: usize,
    max_width: f32,
    last_line_is_single_word: bool,
}

fn line_stats_for_width(items: &[InlineItem], width: f32, continuations: Option<ClonePlanView<'_>>) -> LineStats {
    let mut stats = LineStats::default();
    let mut idx = 0usize;
    let mut guard = 0usize;
    while idx < items.len() {
        guard += 1;
        if guard > items.len() + 4 {
            break;
        }
        let (line_start, line_end, next, was_break) = break_one_line_at_origin(items, idx, width, 0.0, continuations, true);
        if line_end > line_start {
            let line_items = &items[line_start..line_end];
            let opening = continuations.map_or(0.0, |plan| plan.state(line_start).leading);
            let closing = continuations.map_or(0.0, |plan| plan.state(line_end).trailing);
            let line_w = trimmed_line_width(line_items, was_break || next >= items.len(),
                (width - closing).max(0.0), opening) + closing;
            stats.max_width = stats.max_width.max(line_w);
            stats.last_line_is_single_word = trimmed_line_word_count(line_items) == 1;
            stats.count += 1;
            idx = next;
        } else if was_break {
            stats.last_line_is_single_word = false;
            stats.count += 1;
            idx = next;
        } else {
            idx = next.max(idx + 1);
        }
    }
    stats
}

fn trimmed_line_word_count(items: &[InlineItem]) -> usize {
    let first = items.iter().position(inline_item_has_visible_flow_content);
    let last = items.iter().rposition(inline_item_has_visible_flow_content);
    let Some((f, l)) = first.zip(last) else {
        return 0;
    };
    let mut words = 0usize;
    let mut in_word = false;
    for item in &items[f..=l] {
        if !inline_item_has_visible_flow_content(item) || item.hang_at_line_end {
            in_word = false;
        } else if !in_word {
            words += 1;
            in_word = true;
        }
    }
    words
}

fn trimmed_line_width(items: &[InlineItem], was_break: bool, available: f32, opening: f32) -> f32 {
    let first = items.iter().position(inline_item_has_visible_flow_content);
    let last = items.iter().rposition(inline_item_has_visible_flow_content);
    match (first, last) {
        (Some(f), Some(l)) => {
            let (width, hanging) = items[f..=l].iter().fold((opening, 0.0), |(width, hanging), item| {
                let advance = item.advance_at(width);
                (width + advance, if item.hang_at_line_end { hanging + advance } else { 0.0 })
            });
            let without_hanging = (width - hanging).max(0.0);
            if was_break { without_hanging.max(width.min(available)) } else { without_hanging }
        }
        _ => 0.0,
    }
}

// ─── Legacy full-document line breaker (kept for compatibility) ───────────────

/// Greedy line-breaker. Returns a vec of LineBuild, each holding its items
/// plus computed metrics (height, ascent, descent) and text byte-range.
/// NOTE: Does not handle floats; use `layout_inline_block` with a `FloatContext`
/// for float-aware layout.
pub fn break_lines(items: &[InlineItem], max_w: f32) -> Vec<LineBuild> {
    let mut lines: Vec<LineBuild> = Vec::new();
    let mut idx = 0;
    while idx < items.len() {
        let (line_start, line_end, next, was_break) = break_one_line(items, idx, max_w);
        if line_end > line_start {
            push_line_from_slice(&mut lines, &items[line_start..line_end]);
        } else if !was_break && line_end == line_start {
            // No progress and no break — guard against infinite loop
            idx = next.max(idx + 1);
            continue;
        }
        if was_break {
            // Emit empty break line
            push_line_from_slice(&mut lines, &[]);
        }
        idx = next;
    }
    lines
}

// ─── Line buffer ──────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct LineBuild {
    pub items: Vec<InlineItem>,
    pub width: f32,
    pub height: f32,
    pub ascent: f32,
    pub descent: f32,
    /// Byte offset of the first character on this line in the flat text string.
    pub text_start: usize,
    /// Total byte length of text on this line.
    pub text_len: usize,
}

fn push_line_from_slice(lines: &mut Vec<LineBuild>, slice: &[InlineItem]) {
    let mut line = LineBuild::default();
    let mut text_start = usize::MAX;
    let mut text_end = 0usize;

    for item in slice {
        let mut used_item = item.clone();
        used_item.advance = item.advance_at(line.width);
        line.width += used_item.advance;
        line.items.push(used_item);
        if item.ascent > line.ascent {
            line.ascent = item.ascent;
        }
        if item.descent > line.descent {
            line.descent = item.descent;
        }
        if item.height > line.height {
            line.height = item.height;
        }

        if let InlineItemKind::Text {
            text_start: ts,
            text_len: tl,
            ..
        } = &item.kind
        {
            if *ts < text_start {
                text_start = *ts;
            }
            let end = ts + tl;
            if end > text_end {
                text_end = end;
            }
        }
    }

    if line.height == 0.0 {
        line.height = (line.ascent + line.descent).max(16.0);
    }

    line.text_start = if text_start == usize::MAX {
        0
    } else {
        text_start
    };
    line.text_len = if text_end > line.text_start {
        text_end - line.text_start
    } else {
        0
    };

    lines.push(line);
}

// ─── Font resolution helpers ───────────────────────────────────────────────────

/// Borrow the first decoded family from the shared bounded parser cache.
pub(crate) fn with_first_css_family<T>(raw: &str, use_family: impl FnOnce(Family<'_>) -> T) -> T {
    let families = crate::css::font::font_families_for_render(raw);
    use_family(families.first().map_or(Family::SansSerif, |family| {
        decoded_css_family_to_cosmic(&family.name, family.quoted)
    }))
}

fn decoded_css_family_to_cosmic(name: &str, quoted: bool) -> Family<'_> {
    if quoted { return Family::Name(name); }
    match name {
        name if name.eq_ignore_ascii_case("serif") => Family::Serif,
        name if name.eq_ignore_ascii_case("sans-serif") => Family::SansSerif,
        name if name.eq_ignore_ascii_case("monospace") => Family::Monospace,
        name if name.eq_ignore_ascii_case("cursive") => Family::Cursive,
        name if name.eq_ignore_ascii_case("fantasy") => Family::Fantasy,
        name if name.eq_ignore_ascii_case("system-ui")
            || name.eq_ignore_ascii_case("-apple-system")
            || name.eq_ignore_ascii_case("BlinkMacSystemFont") => {
            #[cfg(target_os = "macos")]
            {
                Family::Name("System Font")
            }
            #[cfg(not(target_os = "macos"))]
            {
                Family::SansSerif
            }
        }
        "" => Family::SansSerif,
        name => Family::Name(name),
    }
}

/// A resolved font family, owned so it can be cached.
#[derive(Clone, Debug)]
pub(crate) enum ResolvedFamily {
    Generic(&'static str),
    /// ⛔ `Rc<str>`, not `String`. This is looked up per shaped segment per
    /// line; a `String` clone on every cache HIT allocated more than the
    /// fallback scan it exists to avoid.
    Named(std::rc::Rc<str>),
}

impl ResolvedFamily {
    pub(crate) fn as_family(&self) -> Family<'_> {
        match self {
            ResolvedFamily::Generic("serif") => Family::Serif,
            ResolvedFamily::Generic("monospace") => Family::Monospace,
            ResolvedFamily::Generic("cursive") => Family::Cursive,
            ResolvedFamily::Generic("fantasy") => Family::Fantasy,
            ResolvedFamily::Generic(_) => Family::SansSerif,
            ResolvedFamily::Named(s) => Family::Name(&**s),
        }
    }
}

thread_local! {
    /// Database identity and face count scope all family lookup caches.
    static AVAILABLE: std::cell::RefCell<((usize, usize), std::collections::HashSet<String>)> =
        std::cell::RefCell::new(((usize::MAX, usize::MAX), std::collections::HashSet::new()));
    /// CSS `font-family` string → the family actually used.
    static FAMILY_CACHE: std::cell::RefCell<std::collections::HashMap<Box<str>, ResolvedFamily>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static CANONICAL_FAMILIES: std::cell::RefCell<CanonicalFamilyCache> =
        std::cell::RefCell::new(CanonicalFamilyCache::default());
}

#[derive(Default)]
struct CanonicalFamilyCache {
    scope: Option<(u64, FontCacheScope)>,
    names: std::collections::HashMap<String, Option<String>>,
}

#[derive(Default)]
struct FaceCoverageCache {
    scope: Option<(u64, FontCacheScope)>,
    entries: std::collections::HashMap<(fontdb::ID, cosmic_text::AttrsOwned), FaceCoverage>,
    glyphs: usize,
}

struct FaceCoverage {
    attrs: cosmic_text::AttrsOwned,
    glyphs: std::collections::HashMap<char, bool>,
}

thread_local! {
    static FACE_COVERAGE: std::cell::RefCell<FaceCoverageCache> =
        std::cell::RefCell::new(FaceCoverageCache::default());
}

#[cfg(test)]
thread_local! {
    static CANONICAL_FAMILY_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FACE_COVERAGE_DATA_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FACE_COVERAGE_CHARACTER_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FACE_COVERAGE_REPEAT_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn coverage_ignorable(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

fn face_cluster_coverage(
    fs: &cosmic_text::FontSystem, id: fontdb::ID, attrs: &Attrs<'_>,
    ranges: &[(u32, u32)], clusters: &[(usize, &str)], chosen: &[Option<usize>],
) -> (cosmic_text::AttrsOwned, Vec<bool>) {
    let pass = INLINE_SHAPING_PASS.with(|pass| pass.get())
        .filter(|pass| pass.fonts == fs as *const cosmic_text::FontSystem as usize);
    let cacheable = pass.is_some() && match attrs.family {
        Family::Name(name) => name.len() <= 4096, _ => true,
    };
    #[cfg(test)]
    let cacheable = cacheable && !INLINE_SHAPE_BASELINE.with(|baseline| baseline.get());
    let scope = pass.filter(|_| cacheable).map(|pass| (pass.id, font_cache_scope(fs)));
    if scope.is_none() {
        let mut resolved = cosmic_text::AttrsOwned::new(attrs);
        let mut covered = vec![false; clusters.len()];
        #[cfg(test)]
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(probes.get() + 1));
        fs.db().with_face_data(id, |data, index| {
            let Some(font) = swash::FontRef::from_index(data, index as usize) else { return; };
            if let Some(face) = fs.db().face(id) {
                resolved = cosmic_text::AttrsOwned::new(
                    &webcanvas::fonts::resolve_actual_attrs(attrs.clone(), face.weight, font));
            }
            let charmap = font.charmap();
            for (i, (_, cluster)) in clusters.iter().enumerate() {
                covered[i] = chosen[i].is_none() && cluster.chars().all(|c|
                    coverage_ignorable(c) || (ranges.iter().any(|(start, end)| (*start..=*end).contains(&(c as u32)))
                        && charmap.map(c) != 0));
            }
        });
        return (resolved, covered);
    }
    let key = scope.map(|_| (id, cosmic_text::AttrsOwned::new(attrs)));
    let mut entry = key.as_ref().and_then(|key| FACE_COVERAGE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.scope != scope {
            *cache = FaceCoverageCache { scope, ..Default::default() };
        }
        let entry = cache.entries.remove(key);
        if let Some(entry) = &entry { cache.glyphs -= entry.glyphs.len(); }
        entry
    }));
    let mut missing = std::collections::HashSet::new();
    let mut covered = vec![false; clusters.len()];
    for (i, (_, cluster)) in clusters.iter().enumerate() {
        if chosen[i].is_some() { continue; }
        let mut cluster_covered = entry.is_some();
        for c in cluster.chars().filter(|c| !coverage_ignorable(*c)) {
            let glyph = entry.as_ref().and_then(|entry| {
                #[cfg(test)]
                FACE_COVERAGE_CHARACTER_PROBES.with(|probes| probes.set(probes.get() + 1));
                entry.glyphs.get(&c).copied()
            });
            if glyph.is_none() { missing.insert(c); }
            if cluster_covered {
                cluster_covered = ranges.iter().any(|(start, end)| (*start..=*end).contains(&(c as u32)))
                    && glyph.unwrap_or(false);
            }
        }
        covered[i] = cluster_covered;
    }
    let needs_loading = entry.is_none() || !missing.is_empty();
    if needs_loading {
        #[cfg(test)]
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(probes.get() + 1));
        let loaded = fs.db().with_face_data(id, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize)?;
            let resolved = fs.db().face(id).map_or_else(|| attrs.clone(), |face|
                webcanvas::fonts::resolve_actual_attrs(attrs.clone(), face.weight, font));
            let mut value = entry.take().unwrap_or_else(|| FaceCoverage {
                attrs: cosmic_text::AttrsOwned::new(&resolved), glyphs: Default::default(),
            });
            let charmap = font.charmap();
            for c in missing { value.glyphs.insert(c, charmap.map(c) != 0); }
            Some(value)
        }).flatten();
        entry = loaded;
    }
    let Some(entry) = entry else {
        covered.fill(false);
        return (cosmic_text::AttrsOwned::new(attrs), covered);
    };
    // Warm glyph answers already determine whole-cluster coverage. Only new
    // face data requires another walk; scope/range checks remain per request.
    let repeat_scan = needs_loading;
    #[cfg(test)]
    let repeat_scan = repeat_scan || FACE_COVERAGE_REPEAT_SCAN.with(|repeat| repeat.get());
    if repeat_scan {
        for (i, (_, cluster)) in clusters.iter().enumerate() {
            covered[i] = chosen[i].is_none() && cluster.chars().all(|c|
                coverage_ignorable(c) || (ranges.iter().any(|(start, end)| (*start..=*end).contains(&(c as u32)))
                    && {
                        #[cfg(test)]
                        FACE_COVERAGE_CHARACTER_PROBES.with(|probes| probes.set(probes.get() + 1));
                        entry.glyphs.get(&c).copied().unwrap_or(false)
                    }));
        }
    }
    let resolved = entry.attrs.clone();
    if let Some(key) = key && entry.glyphs.len() <= 1024 {
        FACE_COVERAGE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.entries.len() >= 256 || cache.glyphs + entry.glyphs.len() > 16_384 {
                cache.entries.clear();
                cache.glyphs = 0;
            }
            cache.glyphs += entry.glyphs.len();
            cache.entries.insert(key, entry);
        });
    }
    (resolved, covered)
}

fn canonical_css_family_name(fs: &cosmic_text::FontSystem, name: &str) -> Option<String> {
    // Only callback-free geometry passes admit cached metadata. Outside a pass,
    // preserve direct lookup, including same-count database replacement.
    let pass = INLINE_SHAPING_PASS.with(|pass| pass.get())
        .filter(|pass| pass.fonts == fs as *const cosmic_text::FontSystem as usize);
    let cacheable = pass.is_some() && name.len() <= 4096;
    #[cfg(test)]
    let cacheable = cacheable && !INLINE_SHAPE_BASELINE.with(|baseline| baseline.get());
    let scope = pass.filter(|_| cacheable).map(|pass| (pass.id, font_cache_scope(fs)));
    let key = scope.map(|_| name.to_ascii_lowercase());
    if let Some(scope) = scope {
        let hit = CANONICAL_FAMILIES.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.scope != Some(scope) {
                cache.names.clear();
                cache.scope = Some(scope);
            }
            cache.names.get(key.as_ref().unwrap()).cloned()
        });
        if let Some(hit) = hit { return hit; }
    }
    #[cfg(test)]
    CANONICAL_FAMILY_SCANS.with(|scans| scans.set(scans.get() + 1));
    let found = fs.db().faces().flat_map(|face| face.families.iter())
        .find(|(actual, _)| actual.eq_ignore_ascii_case(name)).map(|(actual, _)| actual.clone());
    if let Some(key) = key {
        CANONICAL_FAMILIES.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.names.len() >= 256 { cache.names.clear(); }
            cache.names.insert(key, found.clone());
        });
    }
    found
}

/// Resolve a CSS `font-family` stack to the first family that EXISTS.
///
/// ⛔ This used to take the FIRST name in the stack and hand it to cosmic-text
/// whatever it was. CSS says "first AVAILABLE family" (CSS Fonts §5.2), and the
/// difference is not cosmetic: Wikipedia asks for
/// `"Linux Libertine", Georgia, Times, serif`, and on a machine without Linux
/// Libertine cosmic-text answered by walking its whole face list calling
/// `face_contains_family` — **per shaped run**. That was the single largest
/// cost in a page load, ahead of layout itself.
///
/// Cached per stack string, and the availability set is rebuilt whenever the
/// font DB grows (a `@font-face` load).
pub(crate) fn resolve_css_family(fs: &cosmic_text::FontSystem, raw: &str) -> ResolvedFamily {
    let scope = (fs.db() as *const fontdb::Database as usize, fs.db().len());
    let changed = AVAILABLE.with(|available| {
        let mut available = available.borrow_mut();
        if available.0 == scope {
            return false;
        }
        available.1.clear();
        for face in fs.db().faces() {
            for (name, _) in &face.families {
                available.1.insert(name.to_ascii_lowercase());
            }
        }
        available.0 = scope;
        true
    });
    if changed {
        FAMILY_CACHE.with(|cache| cache.borrow_mut().clear());
        FRONT.with(|cache| cache.borrow_mut().clear());
    }
    // A front cache starts with the string's address, then verifies its contents.
    // This is called once per shaped segment per line; hashing a font stack
    // ("Linux Libertine", Georgia, Times, "Source Serif Pro", serif) on every
    // one of those cost 12.7 us a call — more than the fallback scan it
    // exists to prevent. `font_family` lives in an `Arc<ComputedStyle>` shared
    // across elements, so the same pointer comes back over and over.
    FRONT
        .with(|f| {
            let f = f.borrow();
            for (ptr, cached_raw, fam) in f.iter() {
                if *ptr == raw.as_ptr() && cached_raw.as_ref() == raw {
                    return Some(fam.clone());
                }
            }
            None
        })
        .map(Some)
        .unwrap_or(None)
        .map_or_else(|| resolve_css_family_slow(raw), |f| f)
}

thread_local! {
    /// (address, content, family) — content guards against reused string storage.
    static FRONT: std::cell::RefCell<Vec<(*const u8, Box<str>, ResolvedFamily)>> =
        std::cell::RefCell::new(Vec::new());
}

#[cfg(test)]
#[test]
fn font_family_cache_rechecks_reused_string_storage() {
    let fs = cosmic_text::FontSystem::new();
    clear_font_family_caches();
    let mut family = String::from("sans-serif");
    assert!(matches!(
        resolve_css_family(&fs, &family),
        ResolvedFamily::Generic("sans-serif")
    ));
    family.replace_range(.., "serif     ");
    assert!(matches!(
        resolve_css_family(&fs, &family),
        ResolvedFamily::Generic("serif")
    ));
}

#[cfg(test)]
#[test]
fn font_family_cache_is_scoped_to_database_and_face_count() {
    let face = |name: &str| fontdb::FaceInfo {
        id: fontdb::ID::dummy(),
        source: fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
        index: 0,
        families: vec![(name.to_string(), fontdb::Language::English_UnitedStates)],
        post_script_name: name.to_string(),
        style: fontdb::Style::Normal,
        weight: fontdb::Weight::NORMAL,
        stretch: fontdb::Stretch::Normal,
        monospaced: false,
    };
    let system = |name: &str| {
        let mut db = fontdb::Database::new();
        db.push_face_info(face(name));
        cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db)
    };
    let first = system("Webcore Test A");
    let mut second = system("Webcore Test B");
    let family = "Webcore Test A, monospace";
    clear_font_family_caches();
    assert_eq!(first.db().len(), second.db().len());
    assert!(matches!(
        resolve_css_family(&first, family),
        ResolvedFamily::Named(_)
    ));
    assert!(matches!(
        resolve_css_family(&second, family),
        ResolvedFamily::Generic("monospace")
    ));
    // A distinct allocation exercises the content-keyed cache as well as FRONT.
    assert!(matches!(
        resolve_css_family(&first, &family.to_string()),
        ResolvedFamily::Named(_)
    ));
    assert!(matches!(
        resolve_css_family(&second, &family.to_string()),
        ResolvedFamily::Generic("monospace")
    ));
    second.db_mut().push_face_info(face("Webcore Test A"));
    assert!(matches!(
        resolve_css_family(&second, family),
        ResolvedFamily::Named(_)
    ));
}

#[cfg(test)]
#[test]
fn font_family_cache_preserves_quoted_commas_and_generic_named_faces() {
    let mut db = fontdb::Database::new();
    for name in ["A,B", "serif"] {
        db.push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
            index: 0, families: vec![(name.into(), fontdb::Language::English_UnitedStates)],
            post_script_name: name.into(), style: fontdb::Style::Normal,
            weight: fontdb::Weight::NORMAL, stretch: fontdb::Stretch::Normal, monospaced: false,
        });
    }
    let fs = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db);
    clear_font_family_caches();
    for raw in [r#""A,B", monospace"#, r#"A\,B, monospace"#] {
        for _ in 0..2 {
            let resolved = resolve_css_family(&fs, raw);
            assert!(matches!(resolved, ResolvedFamily::Named(ref name) if name.as_ref() == "A,B"));
        }
    }
    assert!(matches!(resolve_css_family(&fs, "serif"), ResolvedFamily::Generic("serif")));
    assert!(matches!(resolve_css_family(&fs, r#""serif", monospace"#),
        ResolvedFamily::Named(ref name) if name.as_ref() == "serif"));
}

#[cfg(test)]
#[test]
fn unavailable_font_family_uses_default_serif_unless_stack_specifies_fallback() {
    let fs = cosmic_text::FontSystem::new();
    let missing = "webcore-nonexistent-font-family-314159";
    assert!(matches!(
        resolve_css_family(&fs, missing),
        ResolvedFamily::Generic("serif")
    ));
    assert!(matches!(
        resolve_css_family(&fs, &format!("{missing}, sans-serif")),
        ResolvedFamily::Generic("sans-serif")
    ));
}

#[cfg(test)]
#[test]
fn script_generic_family_selection_reuses_common_shaping_and_refreshes_after_load() {
    for (function, installed) in [
        ("generic(fangsong)", "STFangsong"),
        ("generic(kai)", "Kaiti SC"),
        ("generic(khmer-mul)", "Khmer OS Moul"),
        ("generic(nastaliq)", "Noto Nastaliq Urdu"),
    ] {
        let mut fonts = cache_test_font_system(false);
        let raw = format!("{function}, monospace");
        assert!(matches!(resolve_css_family(&fonts, &raw), ResolvedFamily::Generic("monospace")));
        let mut face = fonts.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![(installed.into(), fontdb::Language::English_UnitedStates)];
        let id = fonts.db_mut().push_face_info(face);
        let chosen = resolve_css_family(&fonts, &raw);
        assert!(matches!(&chosen, ResolvedFamily::Named(name) if name.as_ref() == installed));
        let attrs = Attrs::new().family(chosen.as_family());
        let spans = css_font_spans(&mut fonts, "office AV", &raw, &attrs);
        assert_eq!(spans.len(), 1);
        assert!(matches!(spans[0].1.family_owned.as_family(), Family::Name(name) if name == installed));
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(32.0, 40.0));
        buffer.set_rich_text(&mut fonts, spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
            &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter()).collect();
        assert!(!glyphs.is_empty());
        assert!(glyphs.iter().all(|glyph| glyph.font_id == id));
        let width = measure_text_width_fs_attrs(&mut fonts, "office AV", 32.0,
            Weight::NORMAL, CTextStyle::Normal, 1.0, &raw, Stretch::Normal);
        let reference = measure_text_width_fs_attrs(&mut fonts, "office AV", 32.0,
            Weight::NORMAL, CTextStyle::Normal, 1.0, installed, Stretch::Normal);
        assert_eq!(width, reference);
        assert!(width > 0.0);
    }
}

#[cfg(test)]
#[test]
fn generic_catalogue_selection_shaping_and_measurement_share_loaded_faces() {
    for generic in ["math", "ui-serif", "ui-sans-serif", "ui-monospace", "ui-rounded"] {
        let parsed = crate::css::font::font_families_for_render(generic);
        let candidates = crate::fonts::generic_family_candidates(&parsed[0]).unwrap();
        let mut fonts = cache_test_font_system(false);
        let raw = format!("{generic}, monospace");
        let before = resolve_css_family(&fonts, &raw);
        assert!(matches!(before, ResolvedFamily::Generic(name)
            if name == if generic == "math" { "serif" } else { "monospace" }));
        let Some(installed) = candidates.first() else { continue; };
        let mut face = fonts.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![((*installed).into(), fontdb::Language::English_UnitedStates)];
        fonts.db_mut().push_face_info(face);
        let chosen = resolve_css_family(&fonts, &raw);
        assert!(matches!(&chosen, ResolvedFamily::Named(name) if name.as_ref() == *installed));
        let attrs = Attrs::new().family(chosen.as_family());
        let spans = css_font_spans(&mut fonts, "office AV", &raw, &attrs);
        assert_eq!(spans.len(), 1);
        assert!(matches!(spans[0].1.family_owned.as_family(), Family::Name(name) if name == *installed));
        let width = measure_text_width_fs_attrs(&mut fonts, "office AV", 32.0,
            Weight::NORMAL, CTextStyle::Normal, 1.0, &raw, Stretch::Normal);
        let reference = measure_text_width_fs_attrs(&mut fonts, "office AV", 32.0,
            Weight::NORMAL, CTextStyle::Normal, 1.0, installed, Stretch::Normal);
        assert_eq!(width, reference);
        assert!(width > 0.0);
        let quoted = format!("\"{generic}\", monospace");
        assert!(matches!(resolve_css_family(&fonts, &quoted), ResolvedFamily::Generic("monospace")));
    }
}

#[cfg(test)]
pub(crate) fn clear_font_family_caches() {
    // Explicit fixture invalidation covers changes outside database metadata,
    // but must not invalidate another test thread's unchanged font resources.
    FONT_CACHE_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    reset_font_family_caches();
}

/// Reset thread-local shaping lookups without invalidating unrelated painted pixels.
pub(crate) fn reset_font_family_caches() {
    CANONICAL_FAMILIES.with(|cache| *cache.borrow_mut() = CanonicalFamilyCache::default());
    FACE_COVERAGE.with(|cache| *cache.borrow_mut() = FaceCoverageCache::default());
    FONT_CACHE_RESET_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    FAMILY_CACHE.with(|c| c.borrow_mut().clear());
    FRONT.with(|f| f.borrow_mut().clear());
    FONT_RATIOS.with(|c| c.borrow_mut().clear());
    CONTROL_WIDTH_RATIOS.with(|c| c.borrow_mut().clear());
    AVAILABLE.with(|a| {
        let mut a = a.borrow_mut();
        a.0 = (usize::MAX, usize::MAX);
        a.1.clear();
    });
}

/// Preserve the CSS family order for missing glyphs instead of handing the
/// entire run to system fallback after the first installed family.
pub(crate) fn css_font_spans<'a>(
    fs: &mut cosmic_text::FontSystem,
    text: &'a str,
    families: &str,
    attrs: &Attrs<'_>,
) -> Vec<(&'a str, cosmic_text::AttrsOwned)> {
    resolved_css_font_spans(fs, text, families, attrs, webcanvas::fonts::FontSynthesis::default())
        .into_iter().map(|span| (span.text, span.attrs)).collect()
}

#[derive(Clone)]
pub(crate) struct ResolvedCssFontSpan<'a> {
    pub text: &'a str,
    pub attrs: cosmic_text::AttrsOwned,
    pub resolved: Option<crate::fonts::ResolvedFace>,
}

pub(crate) fn resolve_shaped_glyph_synthesis(
    fonts: &mut cosmic_text::FontSystem,
    key: cosmic_text::CacheKey,
    selected_spans: &[ResolvedCssFontSpan<'_>],
    request_weight: Weight,
    request_style: CTextStyle,
    synthesis: webcanvas::fonts::FontSynthesis,
) -> webcanvas::fonts::GlyphRasterOptions {
    resolve_fallback_glyph(fonts, key,
        crate::fonts::FontRequest { weight: request_weight, style: request_style, synthesis },
        selected_spans).unwrap_or_default()
}

pub(crate) fn resolve_fallback_glyph(
    fonts: &mut cosmic_text::FontSystem,
    key: cosmic_text::CacheKey,
    original_request: crate::fonts::FontRequest,
    selected_spans: &[ResolvedCssFontSpan<'_>],
) -> Option<webcanvas::fonts::GlyphRasterOptions> {
    crate::fonts::resolve_glyph_face(fonts, key.font_id, original_request,
        selected_spans.iter().filter_map(|span| span.resolved.as_ref()))
}

/// Bound shaping attributes and original request/capabilities travel separately.
pub(crate) fn resolved_css_font_spans<'a>(
    fs: &mut cosmic_text::FontSystem,
    text: &'a str,
    families: &str,
    attrs: &Attrs<'_>,
    synthesis: webcanvas::fonts::FontSynthesis,
) -> Vec<ResolvedCssFontSpan<'a>> {
    use unicode_segmentation::UnicodeSegmentation;
    let clusters: Vec<_> = text.grapheme_indices(true).collect();
    if clusters.is_empty() {
        return Vec::new();
    }
    let mut chosen = vec![None; clusters.len()];
    let mut remaining = clusters.len();
    let mut candidates = Vec::new();
    let parsed_families = crate::css::font::font_families_for_render(families);
    for parsed in parsed_families.iter() {
        let ordinary_name = [parsed.name.as_str()];
        let generic_candidates = crate::fonts::generic_family_candidates(parsed);
        let names = generic_candidates.unwrap_or(ordinary_name.as_slice());
        // Math is a complete generic, unlike script/UI variants. Retain a
        // serif fallback for glyphs absent from installed mathematical faces.
        let math_fallback = (!parsed.quoted && parsed.name == "math").then_some(("serif", false));
        for (name, literal) in names.iter()
            .map(|name| (*name, parsed.quoted || generic_candidates.is_some()))
            .chain(math_fallback)
        {
            let family = match decoded_css_family_to_cosmic(name, literal) {
                Family::Name(name) => {
                    let Some(canonical) = canonical_css_family_name(fs, name) else {
                        continue;
                    };
                    cosmic_text::FamilyOwned::Name(canonical.into())
                }
                other => cosmic_text::FamilyOwned::new(other),
            };
            let family_attrs = attrs.clone().family(family.as_family());
            for face in crate::fonts::matching_family_faces(fs, &family_attrs) {
                let id = face.id;
                let binding = face.attrs.as_attrs();
                let mut request = attrs.clone().family(binding.family).weight(binding.weight);
                face.apply_feature_defaults(&mut request);
                let (candidate, covered) = face_cluster_coverage(fs, id, &request, &face.ranges, &clusters, &chosen);
                for (i, covered) in covered.into_iter().enumerate() {
                    if covered {
                        chosen[i] = Some(candidates.len());
                        remaining -= 1;
                    }
                }
                static PROFILE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                    std::env::var("WEBCORE_PROFILE_SVG_FONTS").is_ok_and(|value| value == "1")
                });
                if *PROFILE {
                    thread_local! {
                        static SEEN: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::default();
                    }
                    let message = format!(
                        "[css-font-match] db={:p} faces={} raw={families:?} family={family:?} requested_weight={} shaped_weight={} style={:?} match={id:?} face={:?}",
                        fs.db(),
                        fs.db().len(),
                        attrs.weight.0,
                        candidate.weight.0,
                        attrs.style,
                        fs.db().face(id).map(|face| (
                            &face.families,
                            &face.post_script_name,
                            face.weight.0,
                            face.monospaced
                        ))
                    );
                    if SEEN.with(|seen| {
                        let mut seen = seen.borrow_mut();
                        seen.len() < 512 && seen.insert(message.clone())
                    }) {
                        eprintln!("{message}");
                    }
                }
                let mut resolved = face.resolve_synthesis(synthesis);
                resolved.bound_attrs = candidate.clone();
                candidates.push((candidate, resolved));
                if remaining == 0 {
                    break;
                }
            }
            if remaining == 0 {
                break;
            }
        }
        if remaining == 0 {
            break;
        }
    }
    let mut spans = Vec::new();
    let mut start = 0;
    while start < clusters.len() {
        let mut end = start + 1;
        while end < clusters.len() && chosen[end] == chosen[start] {
            end += 1;
        }
        let end_byte = clusters.get(end).map_or(text.len(), |(offset, _)| *offset);
        let (selected, face) = chosen[start].map_or_else(
            || (cosmic_text::AttrsOwned::new(attrs), None),
            |i| (candidates[i].0.clone(), Some(candidates[i].1.clone())),
        );
        spans.push(ResolvedCssFontSpan { text: &text[clusters[start].0..end_byte], attrs: selected, resolved: face });
        start = end;
    }
    spans
}

fn resolve_css_family_slow(raw: &str) -> ResolvedFamily {
    let found = FAMILY_CACHE.with(|c| c.borrow().get(raw).cloned());
    if let Some(hit) = found {
        FRONT.with(|f| {
            let mut f = f.borrow_mut();
            if f.len() >= 16 {
                f.clear();
            }
            f.push((raw.as_ptr(), raw.into(), hit.clone()));
        });
        return hit;
    }
    let mut chosen: Option<ResolvedFamily> = None;
    let parsed_families = crate::css::font::font_families_for_render(raw);
    for family in parsed_families.iter() {
        let name = family.name.as_str();
        if name.is_empty() {
            continue;
        }
        if let Some(candidates) = crate::fonts::generic_family_candidates(family) {
            let candidate = AVAILABLE.with(|available| candidates.iter()
                .find(|candidate| available.borrow().1.contains(&candidate.to_ascii_lowercase())).copied());
            if let Some(candidate) = candidate {
                chosen = Some(ResolvedFamily::Named(std::rc::Rc::from(candidate)));
                break;
            }
            if family.name == "math" {
                chosen = Some(ResolvedFamily::Generic("serif"));
                break;
            }
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if family.quoted {
            if AVAILABLE.with(|a| a.borrow().1.contains(&lower)) {
                chosen = Some(ResolvedFamily::Named(std::rc::Rc::from(name)));
                break;
            }
            continue;
        }
        match lower.as_str() {
            "system-ui" | "-apple-system" | "blinkmacsystemfont" => {
                #[cfg(target_os = "macos")]
                if AVAILABLE.with(|a| a.borrow().1.contains("system font")) {
                    chosen = Some(ResolvedFamily::Named(std::rc::Rc::from("System Font")));
                    break;
                }
                chosen = Some(ResolvedFamily::Generic("sans-serif"));
                break;
            }
            "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" => {
                let g = match lower.as_str() {
                    "serif" => "serif",
                    "monospace" => "monospace",
                    "cursive" => "cursive",
                    "fantasy" => "fantasy",
                    _ => "sans-serif",
                };
                chosen = Some(ResolvedFamily::Generic(g));
                break;
            }
            _ => {
                let present = AVAILABLE.with(|a| a.borrow().1.contains(&lower));
                if present {
                    chosen = Some(ResolvedFamily::Named(std::rc::Rc::from(name)));
                    break;
                }
            }
        }
    }
    let chosen = chosen.unwrap_or(ResolvedFamily::Generic("serif"));
    FAMILY_CACHE.with(|c| c.borrow_mut().insert(Box::from(raw), chosen.clone()));
    FRONT.with(|f| {
        let mut f = f.borrow_mut();
        if f.len() >= 16 {
            f.clear();
        }
        f.push((raw.as_ptr(), raw.into(), chosen.clone()));
    });
    chosen
}

#[cfg(test)]
mod canonical_family_pass_tests {
    use super::*;

    #[test]
    fn canonical_family_pass_reuses_positive_and_missing_names_with_unicode_span_parity() {
        let mut fonts = cache_test_font_system(false);
        let _pass = begin_inline_shaping_pass(&fonts);
        let attrs = Attrs::new();
        let families = "Missing Fixture, rUnE Cache Fixture";
        let mut baseline_scans = 0;
        let mut cached_scans = 0;
        for index in 0..32 {
            let text = format!("office {index} Omega \u{03a9}\u{200d}");
            CANONICAL_FAMILY_SCANS.with(|scans| scans.set(0));
            INLINE_SHAPE_BASELINE.with(|baseline| baseline.set(true));
            let expected = css_font_spans(&mut fonts, &text, families, &attrs);
            INLINE_SHAPE_BASELINE.with(|baseline| baseline.set(false));
            baseline_scans += CANONICAL_FAMILY_SCANS.with(|scans| scans.replace(0));
            let actual = css_font_spans(&mut fonts, &text, families, &attrs);
            cached_scans += CANONICAL_FAMILY_SCANS.with(|scans| scans.get());
            assert_eq!(actual, expected, "sample {index}");
        }
        assert_eq!(baseline_scans, 64);
        assert_eq!(cached_scans, 2);
    }

    #[test]
    fn canonical_family_pass_rechecks_growth_reset_next_pass_and_standalone_replacement() {
        let mut fonts = cache_test_font_system(false);
        let name = "Late Fixture";
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            assert_eq!(canonical_css_family_name(&fonts, name), None);
            let mut face = fonts.db().faces().next().unwrap().clone();
            face.id = fontdb::ID::dummy();
            face.families = vec![(name.into(), fontdb::Language::English_UnitedStates)];
            fonts.db_mut().push_face_info(face);
            assert_eq!(canonical_css_family_name(&fonts, name).as_deref(), Some(name));
            CANONICAL_FAMILY_SCANS.with(|scans| scans.set(0));
            assert_eq!(canonical_css_family_name(&fonts, name).as_deref(), Some(name));
            assert_eq!(CANONICAL_FAMILY_SCANS.with(|scans| scans.get()), 0);
            reset_font_family_caches();
            assert_eq!(canonical_css_family_name(&fonts, name).as_deref(), Some(name));
            assert_eq!(CANONICAL_FAMILY_SCANS.with(|scans| scans.get()), 1);
        }
        CANONICAL_FAMILIES.with(|cache| assert!(cache.borrow().names.is_empty()));
        // Replace metadata with the same face count outside a pass. Direct
        // lookup must not retain the formerly available name at this address.
        let mut replacement = cache_test_font_system(false);
        let mut face = replacement.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![("Different Fixture".into(), fontdb::Language::English_UnitedStates)];
        replacement.db_mut().push_face_info(face);
        assert_eq!(fonts.db().len(), replacement.db().len());
        fonts = replacement;
        assert_eq!(canonical_css_family_name(&fonts, name), None);
        let _pass = begin_inline_shaping_pass(&fonts);
        assert_eq!(canonical_css_family_name(&fonts, name), None);
        assert_eq!(canonical_css_family_name(&fonts, "Different Fixture").as_deref(), Some("Different Fixture"));
    }

    #[test]
    fn canonical_family_pass_reuses_size_adjust_availability_and_observes_metric_revision() {
        let _restore = capture_font_metric_environment().install();
        let fonts = cache_test_font_system(false);
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        let _pass = begin_inline_shaping_pass(&fonts);
        CANONICAL_FAMILY_SCANS.with(|scans| scans.set(0));
        for _ in 0..32 {
            assert_eq!(font_size_adjust_scale(&fonts, "rUnE Cache Fixture"), 1.25);
        }
        assert_eq!(CANONICAL_FAMILY_SCANS.with(|scans| scans.get()), 1);
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
            size_adjust: Some(1.5), ..Default::default()
        });
        assert_eq!(font_size_adjust_scale(&fonts, "Rune Cache Fixture"), 1.5);
        assert_eq!(CANONICAL_FAMILY_SCANS.with(|scans| scans.get()), 2);
        set_font_metric_override("Missing Fixture", FontMetricOverride {
            size_adjust: Some(2.0), ..Default::default()
        });
        assert_eq!(font_size_adjust_scale(&fonts, "Missing Fixture"), 1.0);
    }
}

#[cfg(test)]
mod face_coverage_pass_tests {
    use super::*;

    struct RepeatScan(bool);
    impl RepeatScan {
        fn enter() -> Self {
            Self(FACE_COVERAGE_REPEAT_SCAN.with(|repeat| repeat.replace(true)))
        }
    }
    impl Drop for RepeatScan {
        fn drop(&mut self) { FACE_COVERAGE_REPEAT_SCAN.with(|repeat| repeat.set(self.0)); }
    }

    fn baseline_spans<'a>(fonts: &mut cosmic_text::FontSystem, text: &'a str, attrs: &Attrs<'_>)
        -> Vec<(&'a str, cosmic_text::AttrsOwned)>
    {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { INLINE_SHAPE_BASELINE.with(|mode| mode.set(self.0)); }
        }
        let _restore = Restore(INLINE_SHAPE_BASELINE.with(|mode| mode.replace(true)));
        css_font_spans(fonts, text, "Rune Cache Fixture", attrs)
    }

    #[test]
    fn face_coverage_warm_labels_halve_character_probes_with_exact_spans() {
        let mut fonts = cache_test_font_system(false);
        let _pass = begin_inline_shaping_pass(&fonts);
        let attrs = Attrs::new();
        let family = "Rune Cache Fixture";
        let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 ";
        let warm = css_font_spans(&mut fonts, alphabet, family, &attrs);
        assert_eq!(warm.len(), 1);
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(0));
        let mut characters = 0;
        let mut baseline_probes = 0;
        let mut actual_probes = 0;
        for index in 0..32 {
            let text = format!("SAP ordinary label {index}");
            characters += text.chars().count();
            FACE_COVERAGE_CHARACTER_PROBES.with(|probes| probes.set(0));
            let expected = {
                let _repeat = RepeatScan::enter();
                css_font_spans(&mut fonts, &text, family, &attrs)
            };
            baseline_probes += FACE_COVERAGE_CHARACTER_PROBES.with(|probes| probes.replace(0));
            let actual = css_font_spans(&mut fonts, &text, family, &attrs);
            actual_probes += FACE_COVERAGE_CHARACTER_PROBES.with(|probes| probes.get());
            assert_eq!(actual, expected);
            assert_eq!(actual.len(), 1);
        }
        assert_eq!(baseline_probes, characters * 2);
        assert_eq!(actual_probes, characters);
        assert_eq!(FACE_COVERAGE_DATA_PROBES.with(|probes| probes.get()), 0,
            "complete warm answers must not reload face data");
    }

    #[test]
    fn face_coverage_single_scan_matches_repeat_for_clusters_ranges_and_reset() {
        use unicode_segmentation::UnicodeSegmentation;

        let fonts = cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        let _pass = begin_inline_shaping_pass(&fonts);
        let attrs = Attrs::new();
        let text = "A a\u{301} \u{200d} \u{10ffff}\u{301} ffi";
        let clusters: Vec<_> = text.grapheme_indices(true).collect();
        for ranges in [&[(0, 0x10ffff)][..], &[(0x41, 0x5a)][..],
            &[(0x61, 0x7a), (0x300, 0x36f)][..], &[][..]] {
            for chosen in [vec![None; clusters.len()],
                (0..clusters.len()).map(|index| (index % 2 == 0).then_some(0)).collect(),
                vec![Some(0); clusters.len()]] {
                for reset in [false, true] {
                    if reset { reset_font_family_caches(); }
                    let actual = face_cluster_coverage(&fonts, id, &attrs, ranges, &clusters, &chosen);
                    let expected = {
                        let _repeat = RepeatScan::enter();
                        face_cluster_coverage(&fonts, id, &attrs, ranges, &clusters, &chosen)
                    };
                    assert_eq!(actual, expected, "ranges={ranges:?}, chosen={chosen:?}, reset={reset}");
                }
            }
        }
    }

    #[test]
    fn face_coverage_pass_reuses_charmap_probes_with_unicode_span_and_glyph_parity() {
        let mut fonts = cache_test_font_system(false);
        let _pass = begin_inline_shaping_pass(&fonts);
        let attrs = Attrs::new();
        let mut baseline_probes = 0;
        let mut cached_probes = 0;
        for index in 0..32 {
            let text = format!("office ffi 0123456789 {index} \u{03a9}\u{200d}\u{fe0f}");
            FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(0));
            let expected = baseline_spans(&mut fonts, &text, &attrs);
            baseline_probes += FACE_COVERAGE_DATA_PROBES.with(|probes| probes.replace(0));
            let actual = css_font_spans(&mut fonts, &text, "Rune Cache Fixture", &attrs);
            cached_probes += FACE_COVERAGE_DATA_PROBES.with(|probes| probes.get());
            assert_eq!(actual, expected);
            let mut shape = |spans: &[(&str, cosmic_text::AttrsOwned)]| {
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(20.0, 24.0));
                buffer.set_rich_text(&mut fonts, spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
                    &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|glyph|
                    (glyph.font_id, glyph.font_weight, glyph.glyph_id, glyph.x.to_bits(), glyph.w.to_bits())))
                    .collect::<Vec<_>>()
            };
            assert_eq!(shape(&actual), shape(&expected));
        }
        assert_eq!(baseline_probes, 32);
        assert_eq!(cached_probes, 1);
    }

    #[test]
    fn face_coverage_pass_checks_ranges_chosen_clusters_attrs_and_reset_on_every_request() {
        let fonts = cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        let _pass = begin_inline_shaping_pass(&fonts);
        let attrs = Attrs::new();
        let clusters = vec![(0, "A"), (1, "a"), (2, "\u{200d}")];
        let chosen = [None, None, None];
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(0));
        let (_, uppercase) = face_cluster_coverage(&fonts, id, &attrs, &[(0x41, 0x5a)], &clusters, &chosen);
        let (_, lowercase) = face_cluster_coverage(&fonts, id, &attrs, &[(0x61, 0x7a)], &clusters, &chosen);
        assert_eq!(uppercase, [true, false, true]);
        assert_eq!(lowercase, [false, true, true]);
        assert_eq!(FACE_COVERAGE_DATA_PROBES.with(|probes| probes.get()), 1);
        let (_, covered) = face_cluster_coverage(&fonts, id, &attrs, &[(0, 0x10ffff)], &clusters,
            &[Some(0), None, Some(0)]);
        assert_eq!(covered, [false, true, false]);
        let bold = attrs.clone().weight(Weight::BOLD);
        let (resolved, _) = face_cluster_coverage(&fonts, id, &bold, &[(0, 0x10ffff)], &clusters, &chosen);
        INLINE_SHAPE_BASELINE.with(|mode| mode.set(true));
        let (expected, _) = face_cluster_coverage(&fonts, id, &bold, &[(0, 0x10ffff)], &clusters, &chosen);
        INLINE_SHAPE_BASELINE.with(|mode| mode.set(false));
        assert_eq!(resolved, expected);
        reset_font_family_caches();
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(0));
        face_cluster_coverage(&fonts, id, &attrs, &[(0, 0x10ffff)], &clusters, &chosen);
        assert_eq!(FACE_COVERAGE_DATA_PROBES.with(|probes| probes.get()), 1);
        drop(_pass);
        FACE_COVERAGE.with(|cache| assert!(cache.borrow().entries.is_empty()));
    }

    #[test]
    fn face_coverage_pass_bounds_admission_and_never_reuses_standalone_results() {
        let fonts = cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        let attrs = Attrs::new();
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            let text: String = (0x1000..0x1500).filter_map(char::from_u32).collect();
            let clusters = vec![(0, text.as_str())];
            face_cluster_coverage(&fonts, id, &attrs, &[(0, 0x10ffff)], &clusters, &[None]);
            FACE_COVERAGE.with(|cache| assert!(cache.borrow().entries.is_empty()));
        }
        FACE_COVERAGE_DATA_PROBES.with(|probes| probes.set(0));
        for _ in 0..2 {
            face_cluster_coverage(&fonts, id, &attrs, &[(0, 0x10ffff)], &[(0, "A")], &[None]);
        }
        assert_eq!(FACE_COVERAGE_DATA_PROBES.with(|probes| probes.get()), 2);
    }
}

/// Map a `font_stretch` percentage (100.0 = normal) to a cosmic-text `Stretch` variant.
pub(crate) fn stretch_from_percent(pct: f32) -> Stretch {
    // CSS spec breakpoints (midpoints between defined values):
    if pct <= 56.25 {
        Stretch::UltraCondensed
    } else if pct <= 68.75 {
        Stretch::ExtraCondensed
    } else if pct <= 81.25 {
        Stretch::Condensed
    } else if pct <= 93.75 {
        Stretch::SemiCondensed
    } else if pct <= 106.25 {
        Stretch::Normal
    } else if pct <= 118.75 {
        Stretch::SemiExpanded
    } else if pct <= 137.5 {
        Stretch::Expanded
    } else if pct <= 175.0 {
        Stretch::ExtraExpanded
    } else {
        Stretch::UltraExpanded
    }
}

/// Build a cosmic-text `Weight` from a `FontWeight` enum, optionally overridden
/// by a `font-variation-settings` `"wght"` axis.
pub(crate) fn weight_from_style(weight: FontWeight, var: &[(String, f32)]) -> Weight {
    Weight(weight.with_weight_axis(var).value())
}

// ─── Text measurement ─────────────────────────────────────────────────────────

pub fn measure_text_width(
    text: &str,
    font_px: f32,
    font_system: Option<&mut cosmic_text::FontSystem>,
) -> f32 {
    measure_text_width_scaled(text, font_px, font_system, 1.0)
}

pub fn measure_text_width_scaled(
    text: &str,
    font_px: f32,
    font_system: Option<&mut cosmic_text::FontSystem>,
    scale: f32,
) -> f32 {
    if let Some(fs) = font_system {
        measure_text_width_fs(fs, text, font_px, scale)
    } else {
        measure_text_width_ts(text, font_px, 8)
    }
}

pub fn measure_text_width_weighted(
    text: &str,
    font_px: f32,
    font_system: Option<&mut cosmic_text::FontSystem>,
    weight: FontWeight,
    style: FontStyle,
    scale: f32,
    font_family: &str,
    font_stretch: f32,
) -> f32 {
    if let Some(fs) = font_system {
        let ct_weight = Weight(weight.value());
        let ct_style = match style {
            FontStyle::Italic => CTextStyle::Italic,
            FontStyle::Oblique => CTextStyle::Oblique,
            FontStyle::Normal => CTextStyle::Normal,
        };
        let ct_stretch = stretch_from_percent(font_stretch);
        measure_text_width_fs_attrs(
            fs,
            text,
            font_px,
            ct_weight,
            ct_style,
            scale,
            font_family,
            ct_stretch,
        )
    } else {
        let w = measure_text_width_ts(text, font_px, 8);
        if weight.is_bold() { w * 1.15 } else { w }
    }
}

pub fn measure_text_width_fs(
    fs: &mut cosmic_text::FontSystem,
    text: &str,
    font_px: f32,
    scale: f32,
) -> f32 {
    measure_text_width_fs_attrs(
        fs,
        text,
        font_px,
        Weight::NORMAL,
        CTextStyle::Normal,
        scale,
        "",
        Stretch::Normal,
    )
}

/// Measure text width by shaping at physical pixel size (font_px * scale) and
/// scaling the result back to logical pixels.  This matches the renderer which
/// also shapes at physical size, ensuring line-breaking decisions agree with
/// the actual rendered glyph widths.
pub fn measure_text_width_fs_attrs(
    fs: &mut cosmic_text::FontSystem,
    text: &str,
    font_px: f32,
    weight: Weight,
    style: CTextStyle,
    scale: f32,
    font_family: &str,
    stretch: Stretch,
) -> f32 {
    measure_text_width_fs_attrs_features(fs, text, font_px, weight, style,
        scale, font_family, stretch, None)
}

pub(crate) fn measure_text_width_fs_attrs_features(
    fs: &mut cosmic_text::FontSystem,
    text: &str,
    font_px: f32,
    weight: Weight,
    style: CTextStyle,
    scale: f32,
    font_family: &str,
    stretch: Stretch,
    features: Option<&cosmic_text::FontFeatures>,
) -> f32 {
    if text.is_empty() || font_px <= 0.0 {
        return 0.0;
    }
    let scope = inline_shaping_scope(fs);
    let size_adjust = font_size_adjust_scale(fs, font_family);
    let key = MeasuredTextKey {
        text: text.into(), font_px: font_px.to_bits(), weight, style,
        scale: scale.to_bits(), family: font_family.into(), stretch,
        size_adjust: size_adjust.to_bits(),
        features: features.filter(|features| !features.features.is_empty()).cloned(),
    };
    if let Some(width) = MEASURED_TEXT_WIDTHS.with(|cell| {
        #[cfg(test)]
        if INLINE_SHAPE_BASELINE.with(|baseline| baseline.get()) { return None; }
        let mut cache = cell.borrow_mut();
        if cache.0 != Some(scope) {
            cache.1.clear();
            cache.0 = Some(scope);
        }
        cache.1.get(&key).copied()
    }) {
        return width;
    }
    let phys_px = font_px * size_adjust * scale.max(1.0);
    if phys_px <= 0.0 {
        return 0.0;
    }
    let inv = if scale > 1.0 { 1.0 / scale } else { 1.0 };
    let metrics = Metrics::new(phys_px, phys_px * 1.2);
    let mut attrs = Attrs::new().weight(weight).style(style).stretch(stretch);
    if let Some(features) = features {
        attrs = attrs.font_features(features.clone());
    }
    // Set the correct font family so monospace/serif/etc. are measured accurately
    let resolved;
    if !font_family.is_empty() {
        resolved = resolve_css_family(fs, font_family);
        attrs = attrs.family(resolved.as_family());
    }

    let measure_shaped = |fs: &mut cosmic_text::FontSystem, sample: &str, attrs: &Attrs| -> f32 {
        if sample.is_empty() {
            return 0.0;
        }
        let shaped = cached_inline_shape(fs, scope, sample, font_family, attrs, metrics);
        let whitespace_only = sample.chars().all(char::is_whitespace);
        let mut max_w = 0.0f32;
        for run in shaped.iter() {
            // Line widths may omit collapsible whitespace, but its shaped
            // glyph advance is still needed when measuring a word separator.
            let width = if whitespace_only {
                run.glyphs.iter().map(|glyph| glyph.x + glyph.w).fold(run.width, f32::max)
            } else {
                run.width
            };
            max_w = max_w.max(width);
        }
        max_w * inv
    };

    let width = if text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace) {
        let space_width = {
            let space = measure_shaped(fs, " ", &attrs);
            let measured = if space > 0.1 {
                space
            } else {
                measure_shaped(fs, "n n", &attrs) - measure_shaped(fs, "nn", &attrs)
            };
            if measured > 0.1 {
                measured
            } else {
                font_px * size_adjust * 0.25
            }
        };
        let mut whitespace_advance = |ch: char| {
            if ch == '\t' {
                space_width * 4.0
            } else if ch.is_ascii_whitespace() || ch == '\u{00a0}' {
                space_width
            } else {
                // Unicode separators retain their own font advances; they are
                // not collapsible U+0020 spaces in CSS Text.
                let sample = format!("n{ch}n");
                (measure_shaped(fs, &sample, &attrs) - measure_shaped(fs, "nn", &attrs)).max(0.0)
            }
        };
        if let Some(core_start) = text
            .char_indices()
            .find_map(|(idx, ch)| (!ch.is_whitespace()).then_some(idx))
        {
            let core_end = text
                .char_indices()
                .rev()
                .find_map(|(idx, ch)| (!ch.is_whitespace()).then_some(idx + ch.len_utf8()))
                .unwrap_or(core_start);
            let leading = text[..core_start]
                .chars()
                .map(&mut whitespace_advance)
                .sum::<f32>();
            let trailing = text[core_end..]
                .chars()
                .map(&mut whitespace_advance)
                .sum::<f32>();
            leading + measure_shaped(fs, &text[core_start..core_end], &attrs) + trailing
        } else {
            text.chars().map(whitespace_advance).sum()
        }
    } else {
        measure_shaped(fs, text, &attrs)
    };
    MEASURED_TEXT_WIDTHS.with(|cell| {
        #[cfg(test)]
        if INLINE_SHAPE_BASELINE.with(|baseline| baseline.get()) { return; }
        let mut cache = cell.borrow_mut();
        if cache.1.len() >= 2048 {
            cache.1.clear();
        }
        if key.text.len() <= 4096 && key.family.len() <= 4096
            && key.features.as_ref().is_none_or(|features| features.features.len() <= MAX_MEASURED_FONT_FEATURES) {
            cache.1.insert(key, width);
        }
    });
    width
}

/// Primary-face advance metrics for HTML's character-width conversion.
/// Cache unscaled ratios so size changes do not require another face lookup.
pub(crate) fn control_character_widths(
    fs: &mut cosmic_text::FontSystem,
    family: &str,
    font_px: f32,
    weight: FontWeight,
    style: FontStyle,
    stretch: f32,
) -> Option<(f32, f32)> {
    let key = (
        family.to_string(),
        weight.value(),
        style as u8,
        stretch.to_bits(),
        font_cache_scope(fs),
    );
    let cached = CONTROL_WIDTH_RATIOS.with(|cache| cache.borrow().get(&key).copied());
    let ratios = if let Some(cached) = cached {
        cached
    } else {
        let resolved = resolve_css_family(fs, family);
        let measured = (|| {
            let font_style = match style {
                FontStyle::Italic => fontdb::Style::Italic,
                FontStyle::Oblique => fontdb::Style::Oblique,
                FontStyle::Normal => fontdb::Style::Normal,
            };
            let font_stretch = stretch_from_percent(stretch);
            let id = fs.db().query(&fontdb::Query {
                families: &[resolved.as_family()],
                weight: fontdb::Weight(weight.value()),
                style: font_style,
                stretch: font_stretch,
            });
            let id = match id {
                Some(id) => id,
                None => {
                    // Generic mappings can be absent in a host-provided font
                    // database. Use the shaper's platform fallback in that case.
                    let attrs = Attrs::new()
                        .family(resolved.as_family())
                        .weight(Weight(weight.value()))
                        .style(font_style)
                        .stretch(font_stretch);
                    let mut buffer = Buffer::new(fs, Metrics::new(16.0, 16.0));
                    buffer.set_text(fs, "0", &attrs, Shaping::Advanced, None);
                    buffer.shape_until_scroll(fs, false);
                    buffer.layout_runs().next()?.glyphs.first()?.font_id
                }
            };
            let font = fs.get_font(id, Weight(weight.value()))?;
            let metrics = font.metrics();
            let units = f32::from(metrics.units_per_em);
            let average = metrics.average_width?;
            let maximum = metrics.max_width?;
            (units > 0.0 && average > 0.0 && maximum > 0.0)
                .then_some((average / units, maximum / units))
        })();
        CONTROL_WIDTH_RATIOS.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.len() >= MAX_CONTROL_FONT_METRICS {
                cache.clear();
            }
            cache.insert(key, measured);
        });
        measured
    }?;
    let size = font_px * font_size_adjust_scale(fs, family);
    Some((ratios.0 * size, ratios.1 * size))
}

const MAX_CONTROL_FONT_METRICS: usize = 512;
type ControlFontKey = (String, u16, u8, u32, FontCacheScope);
thread_local! {
    static CONTROL_WIDTH_RATIOS: std::cell::RefCell<std::collections::HashMap<ControlFontKey, Option<(f32, f32)>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

pub fn measure_text_width_ts(text: &str, font_px: f32, tab_size: i32) -> f32 {
    let char_w = font_px * 0.55;
    let space_w = char_w * 0.35;
    let ts = (tab_size.max(1)) as f32;
    text.chars()
        .map(|c| {
            if c == '\t' {
                space_w * ts
            } else if "iIlj1!|:;,.'`".contains(c) {
                char_w * 0.45
            } else if "mwMW".contains(c) {
                char_w * 1.20
            } else if c == ' ' {
                space_w
            } else if c.is_ascii() {
                char_w
            } else {
                font_px * 1.0
            } // emoji / CJK: full square width
        })
        .sum()
}

/// The font's ascent, descent and natural line height at `font_px`.
///
/// ⛔ Reads the REAL font when a font system is available. The flat
/// `0.80 / 0.20` guess it used to return sums to one em, but a text font's
/// ascent and descent sum to well over that — Menlo is 0.928 / 0.236 — so the
/// baseline sat too high inside every line box and `line-height: normal` was
/// the wrong height. The ratios are cached per face attributes: this is the layout hot
/// path, and shaping a probe per element would be a per-frame cost.
pub fn font_metrics(
    fs: Option<&mut cosmic_text::FontSystem>,
    family: &str,
    font_px: f32,
) -> (f32, f32, f32) {
    font_metrics_for_attrs(fs, family, font_px, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal)
}

pub(crate) fn font_metrics_for_style(
    fs: Option<&mut cosmic_text::FontSystem>,
    style: &ComputedStyle,
    font_px: f32,
) -> (f32, f32, f32) {
    let weight = weight_from_style(style.font_weight, &style.rare().font_variation_settings);
    let font_style = match style.font_style {
        FontStyle::Normal => CTextStyle::Normal,
        FontStyle::Italic => CTextStyle::Italic,
        FontStyle::Oblique => CTextStyle::Oblique,
    };
    font_metrics_for_attrs(fs, &style.font_family, font_px, weight, font_style,
        stretch_from_percent(style.font_stretch))
}

pub(crate) fn font_metrics_for_attrs(
    fs: Option<&mut cosmic_text::FontSystem>,
    family: &str,
    font_px: f32,
    weight: Weight,
    style: CTextStyle,
    stretch: Stretch,
) -> (f32, f32, f32) {
    // Fallback ratios, used when no font system is reachable. They are a
    // typical text font's, not an em box.
    // (ascent, descent, leading) as fractions of the em.
    const FALLBACK: (f32, f32, f32) = (0.8, 0.2, 0.2);
    let (a, d, lead) = match fs {
        Some(fs) => font_metric_ratios(fs, family, weight, style, stretch).unwrap_or(FALLBACK),
        None => FALLBACK,
    };
    // ⛔ Rounded to whole pixels, which is what a browser's font metrics are:
    // the leading is then computed from the ROUNDED extent, so a `line-height`
    // one pixel off the font's own height splits into a clean half-pixel above
    // and below. Leaving the raw fractions in put every such line a pixel
    // short of what a browser reports.
    let asc = (a * font_px).round();
    let desc = (d * font_px).round();
    (asc, desc, asc + desc + (lead * font_px).round())
}

type FontMetricKey = (FontCacheScope, String, u16, u8, u8);

/// First-available-face underline width in ems. Unlike relative character
/// metrics this lookup never shapes sample text or chooses a glyph fallback.
pub(crate) fn font_underline_thickness_ratio(
    fs: &mut cosmic_text::FontSystem, family: &str, weight: Weight,
    style: CTextStyle, stretch: Stretch,
) -> Option<f32> {
    let key = font_metric_key(fs, family, weight, style, stretch);
    if let Some(value) = FONT_UNDERLINE_RATIOS.with(|cache| cache.borrow().get(&key).copied()) {
        return value;
    }
    let family = resolve_css_family(fs, family);
    let value = fs.db().query(&fontdb::Query { families: &[family.as_family()], weight, style, stretch })
        .and_then(|id| fs.get_font(id, weight)).and_then(|font| {
            #[cfg(test)]
            FONT_UNDERLINE_FACE_READS.with(|reads| reads.set(reads.get() + 1));
            let metrics = font.metrics();
            let width = metrics.underline?.thickness;
            (metrics.units_per_em != 0 && width.is_finite() && width > 0.0)
                .then(|| width / f32::from(metrics.units_per_em))
        });
    FONT_UNDERLINE_RATIOS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CONTROL_FONT_METRICS { cache.clear(); }
        cache.insert(key, value);
    });
    value
}

/// Only paint copies acquire an absolute owner width; computed values retain
/// the keyword. Unavailable metrics use the owner's existing auto heuristic.
pub(crate) fn decoration_paint_style<'a>(engine: &LayoutEngine, style: &'a ComputedStyle,
    font_px: f32) -> std::borrow::Cow<'a, ComputedStyle> {
    if !style.rare().text_decoration_from_font || !style.text_decoration_thickness.is_auto()
        || !(style.text_decoration.underline || style.text_decoration.overline || style.text_decoration.strikethrough) {
        return std::borrow::Cow::Borrowed(style);
    }
    let width = engine.font_system.and_then(|fonts| {
        // Layout owns the font system for the duration of this callback-free pass.
        let fonts = unsafe { &mut *fonts };
        let font_style = match style.font_style { FontStyle::Normal => CTextStyle::Normal,
            FontStyle::Italic => CTextStyle::Italic, FontStyle::Oblique => CTextStyle::Oblique };
        font_underline_thickness_ratio(fonts, &style.font_family, Weight(style.used_font_weight().value()),
            font_style, stretch_from_percent(style.font_stretch))
            .map(|ratio| ratio * font_px * font_size_adjust_scale(fonts, &style.font_family))
    }).unwrap_or_else(|| (font_px / 12.0).max(1.0));
    let mut paint = style.clone();
    paint.text_decoration_thickness = CssLength::Px(width);
    std::borrow::Cow::Owned(paint)
}

pub(crate) fn propagate_decoration_thickness(run: &mut ComputedStyle, owner: &ComputedStyle) {
    let owner_from_font = owner.rare().text_decoration_from_font
        && (owner.text_decoration.underline || owner.text_decoration.overline || owner.text_decoration.strikethrough);
    if owner_from_font || (run.text_decoration_thickness.is_auto() && !run.rare().text_decoration_from_font) {
        run.text_decoration_thickness = owner.text_decoration_thickness.clone();
        if run.rare().text_decoration_from_font != owner.rare().text_decoration_from_font {
            run.rare_mut().text_decoration_from_font = owner.rare().text_decoration_from_font;
        }
    }
}

/// Exactly the face attributes consumed by the shared font-relative metric path.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FontRelativeSelection {
    family: std::sync::Arc<str>,
    weight: u16,
    style: FontStyle,
    stretch: f32,
}

impl FontRelativeSelection {
    pub(crate) fn capture(style: &ComputedStyle) -> Self {
        Self { family: std::sync::Arc::from(style.font_family.as_str()),
            weight: style.used_font_weight().value(), style: style.font_style, stretch: style.font_stretch }
    }

    pub(crate) fn measure(&self, fs: &mut cosmic_text::FontSystem) -> crate::types::FontRelativeRatios {
        font_relative_ratios_for_attrs(fs, &self.family, self.weight, self.style, self.stretch)
    }
}

pub(crate) fn font_relative_ratios(
    fs: &mut cosmic_text::FontSystem, style: &ComputedStyle,
) -> crate::types::FontRelativeRatios {
    font_relative_ratios_for_attrs(fs, &style.font_family, style.used_font_weight().value(),
        style.font_style, style.font_stretch)
}

fn font_relative_ratios_for_attrs(fs: &mut cosmic_text::FontSystem, family_name: &str,
    weight: u16, style: FontStyle, stretch: f32) -> crate::types::FontRelativeRatios
{
    // Shaping fallback requires a default face and panics before fonts arrive
    // when the database is empty. Leave metrics unavailable, not synthesized.
    if fs.db().is_empty() { return crate::types::FontRelativeRatios::default(); }
    let font_style = match style {
        FontStyle::Normal => CTextStyle::Normal,
        FontStyle::Italic => CTextStyle::Italic,
        FontStyle::Oblique => CTextStyle::Oblique,
    };
    let weight = Weight(weight);
    let stretch = stretch_from_percent(stretch);
    let key = font_metric_key(fs, family_name, weight, font_style, stretch);
    if let Some(cached) = FONT_RELATIVE_RATIOS.with(|cache| cache.borrow().get(&key).copied()) {
        return cached;
    }
    let family = resolve_css_family(fs, family_name);
    let id = fs.db().query(&fontdb::Query {
        families: &[family.as_family()], weight, style: font_style, stretch,
    }).or_else(|| {
        let attrs = Attrs::new().family(family.as_family()).weight(weight).style(font_style).stretch(stretch);
        let size = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let mut buffer = Buffer::new(fs, Metrics::new(size, size));
        buffer.set_text(fs, "0", &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fs, false);
        buffer.layout_runs().next()?.glyphs.first().map(|glyph| glyph.font_id)
    });
    let measured = id.and_then(|id| fs.db().with_face_data(id, |data, index| {
        #[cfg(test)]
        FONT_RELATIVE_FACE_READS.with(|reads| reads.set(reads.get() + 1));
        let font = swash::FontRef::from_index(data, index as usize)?;
        let metrics = font.metrics(&[]);
        let units = f32::from(metrics.units_per_em);
        if units <= 0.0 { return None; }
        let scale = font_size_adjust_scale(fs, family_name) / units;
        let usable = |value: f32| (value.is_finite() && value > 0.0).then_some(value * scale);
        let advance = |ch: char| {
            let glyph = font.charmap().map(ch);
            (glyph != 0).then(|| usable(font.glyph_metrics(&[]).advance_width(glyph))).flatten()
        };
        Some(crate::types::FontRelativeRatios {
            ex: usable(metrics.x_height),
            ch: advance('0'),
            ic: advance('\u{6c34}'),
            cap: usable(metrics.cap_height).or_else(|| usable(metrics.ascent)),
        })
    })).flatten().unwrap_or_default();
    FONT_RELATIVE_RATIOS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_CONTROL_FONT_METRICS { cache.clear(); }
        cache.insert(key, measured);
    });
    measured
}

fn font_metric_key(
    fs: &cosmic_text::FontSystem, family: &str, weight: Weight, style: CTextStyle, stretch: Stretch,
) -> FontMetricKey {
    (font_cache_scope(fs), family.trim().to_ascii_lowercase(), weight.0, style as u8, stretch as u8)
}

thread_local! {
    static FONT_UNDERLINE_RATIOS: std::cell::RefCell<std::collections::HashMap<FontMetricKey, Option<f32>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static FONT_RELATIVE_RATIOS: std::cell::RefCell<std::collections::HashMap<FontMetricKey, crate::types::FontRelativeRatios>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static FONT_RATIOS: std::cell::RefCell<std::collections::HashMap<FontMetricKey, Option<(f32, f32, f32)>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static FONT_METRIC_OVERRIDES: std::cell::RefCell<std::collections::HashMap<String, FontMetricOverride>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(test)]
thread_local! {
    static FONT_RELATIVE_FACE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FONT_UNDERLINE_FACE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[test]
fn font_relative_metrics_reuse_faces_and_refresh_size_adjust() {
    let _restore = capture_font_metric_environment().install();
    let mut fonts = cache_test_font_system(false);
    let mut style = ComputedStyle::default();
    style.font_family = "Rune Cache Fixture".into();
    FONT_RELATIVE_FACE_READS.with(|reads| reads.set(0));
    let first = font_relative_ratios(&mut fonts, &style);
    assert!(first.ch.is_some());
    let reads = FONT_RELATIVE_FACE_READS.with(|reads| reads.get());
    assert_eq!(reads, 1);
    for _ in 0..20 {
        assert_eq!(font_relative_ratios(&mut fonts, &style).ch, first.ch);
    }
    assert_eq!(FONT_RELATIVE_FACE_READS.with(|reads| reads.get()), reads);
    set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
        size_adjust: Some(1.25), ..Default::default()
    });
    let updated = font_relative_ratios(&mut fonts, &style);
    assert!((updated.ch.unwrap() - first.ch.unwrap() * 1.25).abs() < 0.0001);
    assert_eq!(FONT_RELATIVE_FACE_READS.with(|reads| reads.get()), reads + 1);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FontMetricOverride {
    pub size_adjust: Option<f32>,
    pub ascent: Option<f32>,
    pub descent: Option<f32>,
    pub line_gap: Option<f32>,
}

#[derive(Clone)]
pub(crate) struct FontMetricEnvironment {
    revision: u64,
    overrides: std::collections::HashMap<String, FontMetricOverride>,
}

impl PartialEq for FontMetricEnvironment {
    fn eq(&self, other: &Self) -> bool {
        fn bits(metrics: &FontMetricOverride) -> [Option<u32>; 4] {
            [metrics.size_adjust, metrics.ascent, metrics.descent, metrics.line_gap]
                .map(|value| value.map(f32::to_bits))
        }
        self.revision == other.revision && self.overrides.len() == other.overrides.len()
            && self.overrides.iter().all(|(family, metrics)| {
                other.overrides.get(family).is_some_and(|other| bits(metrics) == bits(other))
            })
    }
}

pub(crate) fn capture_font_metric_environment() -> FontMetricEnvironment {
    FontMetricEnvironment {
        revision: FONT_METRIC_REVISION.with(|revision| revision.get()),
        overrides: FONT_METRIC_OVERRIDES.with(|overrides| overrides.borrow().clone()),
    }
}

pub(crate) struct FontMetricEnvironmentScope {
    previous: FontMetricEnvironment,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl FontMetricEnvironment {
    pub(crate) fn install(&self) -> FontMetricEnvironmentScope {
        let previous = capture_font_metric_environment();
        FONT_METRIC_OVERRIDES.with(|overrides| overrides.replace(self.overrides.clone()));
        FONT_METRIC_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
        reset_font_family_caches();
        FontMetricEnvironmentScope { previous, _thread: std::marker::PhantomData }
    }
}

impl Drop for FontMetricEnvironmentScope {
    fn drop(&mut self) {
        FONT_METRIC_OVERRIDES.with(|overrides| {
            overrides.replace(std::mem::take(&mut self.previous.overrides));
        });
        FONT_METRIC_REVISION.with(|revision| revision.set(self.previous.revision));
        reset_font_family_caches();
    }
}

impl FontMetricOverride {
    fn apply(self, asc: f32, desc: f32, leading: f32) -> (f32, f32, f32) {
        let size_adjust = self.size_adjust.unwrap_or(1.0).max(0.0);
        let mut asc = asc * size_adjust;
        let mut desc = desc * size_adjust;
        let mut leading = leading * size_adjust;
        if let Some(v) = self.ascent {
            asc = v.max(0.0) * size_adjust;
        }
        if let Some(v) = self.descent {
            desc = v.max(0.0) * size_adjust;
        }
        if let Some(v) = self.line_gap {
            leading = v.max(0.0) * size_adjust;
        }
        (asc, desc, leading)
    }
}

#[cfg(test)]
mod font_metric_override_tests {
    use super::FontMetricOverride;

    #[test]
    fn font_metric_overrides_use_the_size_adjusted_em() {
        let metrics = FontMetricOverride {
            size_adjust: Some(1.1),
            ascent: Some(1.2),
            descent: Some(0.2),
            line_gap: Some(0.1),
        };
        let (ascent, descent, gap) = metrics.apply(0.8, 0.2, 0.0);
        assert!((ascent - 1.32).abs() < 0.00001);
        assert!((descent - 0.22).abs() < 0.00001);
        assert!((gap - 0.11).abs() < 0.00001);

        let normal = FontMetricOverride {
            size_adjust: Some(1.1),
            ..Default::default()
        };
        let (ascent, descent, gap) = normal.apply(0.8, 0.2, 0.1);
        assert!((ascent - 0.88).abs() < 0.00001);
        assert!((descent - 0.22).abs() < 0.00001);
        assert!((gap - 0.11).abs() < 0.00001);
    }

    #[test]
    fn metric_environment_transfer_is_scoped_and_revision_sensitive() {
        use super::*;
        let previous = capture_font_metric_environment();
        let _restore = previous.install();
        let metrics = FontMetricOverride {
            size_adjust: Some(1.25), ascent: Some(0.9),
            descent: Some(0.2), line_gap: Some(0.1),
        };
        set_font_metric_override("Rune Cache Fixture", metrics);
        let environment = capture_font_metric_environment();
        let before = environment.clone();
        std::thread::spawn(move || {
            let mut fonts = cache_test_font_system(false);
            let previous = capture_font_metric_environment();
            {
                let _scope = environment.install();
                assert_eq!(font_size_adjust_scale(&fonts, "Rune Cache Fixture"), 1.25);
                let ratios = font_metric_ratios(&mut fonts, "Rune Cache Fixture",
                    Weight::NORMAL, CTextStyle::Normal, Stretch::Normal).unwrap();
                assert_eq!(ratios, (1.125, 0.25, 0.125));
            }
            assert!(capture_font_metric_environment() == previous);
        }).join().unwrap();
        set_font_metric_override("Rune Cache Fixture", FontMetricOverride::default());
        set_font_metric_override("Rune Cache Fixture", metrics);
        assert!(capture_font_metric_environment() != before);
    }
}

pub(crate) fn set_font_metric_override(family: &str, metrics: FontMetricOverride) {
    // Registration receives a decoded @font-face name, not a CSS family list.
    let key = family.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    let changed = FONT_METRIC_OVERRIDES.with(|m| {
        let mut overrides = m.borrow_mut();
        let changed = overrides.get(&key).copied().unwrap_or_default() != metrics;
        overrides.insert(key.clone(), metrics);
        changed
    });
    if changed {
        FONT_METRIC_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    }
    FONT_RATIOS.with(|c| {
        c.borrow_mut().retain(|(_, family, ..), _| family != &key);
    });
}

pub(crate) fn font_size_adjust_scale(fs: &cosmic_text::FontSystem, family: &str) -> f32 {
    let adjustment = FONT_METRIC_OVERRIDES.with(|overrides| {
        let overrides = overrides.borrow();
        if overrides.is_empty() {
            return None;
        }
        let ResolvedFamily::Named(name) = resolve_css_family(fs, family) else {
            return None;
        };
        let key = name.to_ascii_lowercase();
        overrides
            .get(&key)
            .and_then(|metrics| metrics.size_adjust)
            .map(|value| (key, value))
    });
    match adjustment {
        Some((key, value)) if font_family_available(fs, &key) => value.max(0.0),
        _ => 1.0,
    }
}

/// Ascent, descent and leading as fractions of the em.
fn font_metric_ratios(
    fs: &mut cosmic_text::FontSystem, family: &str, weight: Weight, style: CTextStyle, stretch: Stretch,
) -> Option<(f32, f32, f32)> {
    let key = font_metric_key(fs, family, weight, style, stretch);
    if let Some(hit) = FONT_RATIOS.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    let _hot = super::perf::node_span("inline-metric-ratio-miss", 0);
    let computed = measure_font_ratios(fs, family, weight, style, stretch).map(|(asc, desc, leading)| {
        let ResolvedFamily::Named(name) = resolve_css_family(fs, family) else {
            return (asc, desc, leading);
        };
        let override_key = name.to_ascii_lowercase();
        FONT_METRIC_OVERRIDES
            .with(|m| m.borrow().get(&override_key).copied())
            .filter(|_| font_family_available(fs, &override_key))
            .map(|metrics| metrics.apply(asc, desc, leading))
            .unwrap_or((asc, desc, leading))
    });
    FONT_RATIOS.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= MAX_CONTROL_FONT_METRICS {
            cache.clear();
        }
        cache.insert(key, computed);
    });
    computed
}

fn font_family_available(fs: &cosmic_text::FontSystem, lower_family: &str) -> bool {
    !lower_family.is_empty() && canonical_css_family_name(fs, lower_family).is_some()
}

#[cfg(test)]
#[test]
fn metric_overrides_follow_decoded_selected_faces_not_generic_names() {
    let _restore = capture_font_metric_environment().install();
    let mut fonts = cache_test_font_system(false);
    let source = fonts.db().faces().next().unwrap().clone();
    let metrics = FontMetricOverride {
        size_adjust: Some(1.25), ascent: Some(0.9),
        descent: Some(0.2), line_gap: Some(0.1),
    };
    for name in ["A,B", "serif", "A\"B"] {
        let mut face = source.clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![(name.into(), fontdb::Language::English_UnitedStates)];
        fonts.db_mut().push_face_info(face);
        set_font_metric_override(name, metrics);
    }
    clear_font_family_caches();
    for family in [r#""A,B", monospace"#, r#"A\,B, monospace"#,
        r#""serif", monospace"#, r#""A\"B", monospace"#,
        r#"Missing, "A,B", monospace"#] {
        assert_eq!(font_size_adjust_scale(&fonts, family), 1.25, "{family}");
        assert_eq!(font_metric_ratios(&mut fonts, family, Weight::NORMAL,
            CTextStyle::Normal, Stretch::Normal), Some((1.125, 0.25, 0.125)), "{family}");
    }
    assert_eq!(font_size_adjust_scale(&fonts, "serif"), 1.0);
    assert_ne!(font_metric_ratios(&mut fonts, "serif", Weight::NORMAL,
        CTextStyle::Normal, Stretch::Normal), Some((1.125, 0.25, 0.125)));
}

fn measure_font_ratios(
    fs: &mut cosmic_text::FontSystem, family: &str, weight: Weight, style: CTextStyle, stretch: Stretch,
) -> Option<(f32, f32, f32)> {
    // Without any face, shaping cannot provide a default font. Let callers
    // use their existing unavailable-metrics fallback until a font arrives.
    if fs.db().is_empty() { return None; }
    let resolved = resolve_css_family(fs, family);
    let font_id = fs.db().query(&fontdb::Query {
        families: &[resolved.as_family()],
        weight,
        style,
        stretch,
    });
    let font_id = match font_id {
        Some(id) => id,
        None => {
            // Host databases may lack a generic mapping. Only then use the
            // shaper's fallback; an icon face need not contain an 'x' glyph.
            let attrs = Attrs::new().family(resolved.as_family())
                .weight(weight).style(style).stretch(stretch);
            let mut buffer = Buffer::new(fs, Metrics::new(16.0, 16.0));
            buffer.set_text(fs, "x", &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(fs, false);
            buffer.layout_runs().next()?.glyphs.first()?.font_id
        }
    };
    let font = fs.get_font(font_id, weight)?;
    let m = font.metrics();
    let upem = m.units_per_em as f32;
    if upem <= 0.0 {
        return None;
    }
    // `descent` is negative in font units — it measures DOWN from the baseline.
    let asc = m.ascent / upem;
    let desc = -m.descent / upem;
    if asc <= 0.0 || desc < 0.0 {
        return None;
    }
    // The leading is carried as its own ratio rather than folded into a
    // natural line height and subtracted back out later — that subtraction
    // left floating-point dust on an exact value.
    Some((asc, desc, m.leading.max(0.0) / upem))
}

#[cfg(test)]
mod face_font_metric_tests {
    use super::*;

    const FAMILY: &str = "Rune Face Metrics Fixture";

    fn fixture(weight: Weight, style: CTextStyle, stretch: Stretch) -> (cosmic_text::FontSystem, fontdb::ID) {
        let normal = cache_test_font_system(false);
        let alternate = cache_test_font_system(true);
        let mut database = fontdb::Database::new();
        let mut regular = normal.db().faces().next().unwrap().clone();
        regular.families = vec![(FAMILY.into(), fontdb::Language::English_UnitedStates)];
        regular.weight = Weight::NORMAL;
        regular.style = CTextStyle::Normal;
        regular.stretch = Stretch::Normal;
        database.push_face_info(regular);
        let mut face = alternate.db().faces().next().unwrap().clone();
        face.families = vec![(FAMILY.into(), fontdb::Language::English_UnitedStates)];
        face.weight = weight;
        face.style = style;
        face.stretch = stretch;
        let alternate_id = database.push_face_info(face);
        (cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database), alternate_id)
    }

    fn expected(fonts: &mut cosmic_text::FontSystem, id: fontdb::ID, weight: Weight, size: f32) -> (f32, f32, f32) {
        let font = fonts.get_font(id, weight).unwrap();
        let m = font.metrics();
        let units = f32::from(m.units_per_em);
        let ascent = (m.ascent / units * size).round();
        let descent = (-m.descent / units * size).round();
        (ascent, descent, ascent + descent + (m.leading.max(0.0) / units * size).round())
    }

    #[test]
    fn font_metrics_face_attributes_select_and_cache_the_requested_face() {
        for (weight, style, stretch) in [
            (Weight::BOLD, CTextStyle::Normal, Stretch::Normal),
            (Weight::NORMAL, CTextStyle::Italic, Stretch::Normal),
            (Weight::NORMAL, CTextStyle::Oblique, Stretch::Normal),
            (Weight::NORMAL, CTextStyle::Normal, Stretch::Condensed),
            (Weight::NORMAL, CTextStyle::Normal, Stretch::Expanded),
        ] {
            let (mut fonts, id) = fixture(weight, style, stretch);
            assert_eq!(fonts.db().query(&fontdb::Query {
                families: &[fontdb::Family::Name(FAMILY)], weight, style, stretch,
            }), Some(id));
            let normal = font_metrics(Some(&mut fonts), FAMILY, 20.0);
            let wanted = expected(&mut fonts, id, weight, 20.0);
            assert_ne!(normal, wanted, "fixture must expose distinct vertical metrics");
            let mut computed = ComputedStyle::default();
            computed.font_family = FAMILY.into();
            computed.font_weight = FontWeight::Value(weight.0);
            computed.font_style = match style {
                CTextStyle::Italic => FontStyle::Italic,
                CTextStyle::Oblique => FontStyle::Oblique,
                _ => FontStyle::Normal,
            };
            computed.font_stretch = match stretch {
                Stretch::Condensed => 75.0,
                Stretch::Expanded => 125.0,
                _ => 100.0,
            };
            assert_eq!(font_metrics_for_style(Some(&mut fonts), &computed, 20.0), wanted);
            for _ in 0..3 {
                assert_eq!(font_metrics_for_attrs(Some(&mut fonts), FAMILY, 20.0, weight, style, stretch), wanted);
                assert_eq!(font_metrics(Some(&mut fonts), FAMILY, 20.0), normal);
            }
            let larger = expected(&mut fonts, id, weight, 31.5);
            assert_eq!(font_metrics_for_attrs(Some(&mut fonts), FAMILY, 31.5, weight, style, stretch), larger);
        }
    }

    #[test]
    fn font_metrics_placeholder_line_height_uses_face_attributes() {
        for (weight, style, stretch) in [
            (Weight::BOLD, CTextStyle::Normal, Stretch::Normal),
            (Weight::NORMAL, CTextStyle::Italic, Stretch::Normal),
            (Weight::NORMAL, CTextStyle::Normal, Stretch::Condensed),
        ] {
            let (mut fonts, selected_id) = fixture(weight, style, stretch);
            let regular_id = fonts.db().query(&fontdb::Query {
                families: &[fontdb::Family::Name(FAMILY)],
                weight: Weight::NORMAL,
                style: CTextStyle::Normal,
                stretch: Stretch::Normal,
            }).unwrap();
            let regular_height = expected(&mut fonts, regular_id, Weight::NORMAL, 20.0).2;
            let selected_height = expected(&mut fonts, selected_id, weight, 20.0).2;
            assert_ne!(regular_height, selected_height);
            let mut computed = ComputedStyle::default();
            computed.font_family = FAMILY.into();
            computed.font_size = CssLength::Px(20.0);
            let mut regular = crate::renderer::display_list_builder::control_typography(
                &computed, 20.0, 20.0,
            );
            regular.normal_line_height = true;
            let mut selected = regular.clone();
            selected.font_weight = weight.0;
            selected.font_style = if style == CTextStyle::Italic { 1 } else { 0 };
            selected.font_stretch = if stretch == Stretch::Condensed { 75.0 } else { 100.0 };
            for _ in 0..3 {
                assert_eq!(regular.used_line_height(&mut fonts, false), regular_height);
                assert_eq!(selected.used_line_height(&mut fonts, false), selected_height);
                assert_eq!(selected.used_line_height(&mut fonts, true), selected_height);
            }
            for typography in [&mut regular, &mut selected] {
                let natural = typography.used_line_height(&mut fonts, false);
                typography.normal_line_height = false;
                typography.line_height = natural - 1.0;
                assert_eq!(typography.used_line_height(&mut fonts, false), natural - 1.0);
                assert_eq!(typography.used_line_height(&mut fonts, true), natural);
                typography.line_height = natural + 1.0;
                assert_eq!(typography.used_line_height(&mut fonts, false), natural + 1.0);
                assert_eq!(typography.used_line_height(&mut fonts, true), natural + 1.0);
            }
        }
    }

    #[test]
    fn font_metrics_style_helper_follows_shaping_weight_variation() {
        let (mut fonts, id) = fixture(Weight::BOLD, CTextStyle::Normal, Stretch::Normal);
        let mut style = ComputedStyle::default();
        style.font_family = FAMILY.into();
        let normal = font_metrics_for_style(Some(&mut fonts), &style, 20.0);
        style.rare_mut().font_variation_settings = vec![("wght".into(), 700.0)];
        let wanted = expected(&mut fonts, id, Weight::BOLD, 20.0);
        assert_ne!(normal, wanted);
        assert_eq!(font_metrics_for_style(Some(&mut fonts), &style, 20.0), wanted);
        style.rare_mut().font_variation_settings.clear();
        assert_eq!(font_metrics_for_style(Some(&mut fonts), &style, 20.0), normal);
    }

    #[test]
    fn font_metrics_block_strut_uses_the_selected_face() {
        let (mut fonts, id) = fixture(Weight::BOLD, CTextStyle::Normal, Stretch::Normal);
        let (ascent, descent, natural) = expected(&mut fonts, id, Weight::BOLD, 20.0);
        let regular = font_metrics(Some(&mut fonts), FAMILY, 20.0);
        assert_ne!((ascent, descent, natural), regular);
        let mut node = WebCore::new("div");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.font_family = FAMILY.into();
        style.font_weight = FontWeight::Bold;
        style.font_size = CssLength::Px(20.0);
        style.line_height = CssLength::Auto;
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        assert_eq!(strut_metrics(&engine, &node, 20.0, 20.0),
            used_line_metrics(ascent, descent, natural, &CssLength::Auto));
    }

    #[test]
    fn font_metrics_missing_face_does_not_poison_other_face_attributes() {
        let (mut fonts, alternate_id) = fixture(Weight::BOLD, CTextStyle::Normal, Stretch::Normal);
        let mut regular = fonts.db().faces().find(|face| face.id != alternate_id).unwrap().clone();
        fonts.db_mut().remove_face(regular.id);
        regular.source = fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new()));
        fonts.db_mut().push_face_info(regular);
        assert_eq!(font_metric_ratios(&mut fonts, FAMILY, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal), None);
        assert!(font_metric_ratios(&mut fonts, FAMILY, Weight::BOLD, CTextStyle::Normal, Stretch::Normal).is_some());
        assert_eq!(font_metric_ratios(&mut fonts, FAMILY, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal), None);
    }

    #[test]
    fn font_metric_overrides_invalidate_every_face_attribute_key() {
        let (mut fonts, _) = fixture(Weight::BOLD, CTextStyle::Normal, Stretch::Normal);
        font_metrics(Some(&mut fonts), FAMILY, 20.0);
        font_metrics_for_attrs(Some(&mut fonts), FAMILY, 20.0, Weight::BOLD, CTextStyle::Normal, Stretch::Normal);
        set_font_metric_override(FAMILY, FontMetricOverride {
            ascent: Some(2.0), descent: Some(0.25), line_gap: Some(0.5), ..Default::default()
        });
        assert_eq!(font_metrics(Some(&mut fonts), FAMILY, 20.0), (40.0, 5.0, 55.0));
        assert_eq!(font_metrics_for_attrs(Some(&mut fonts), FAMILY, 20.0, Weight::BOLD,
            CTextStyle::Normal, Stretch::Normal), (40.0, 5.0, 55.0));
        set_font_metric_override(FAMILY, FontMetricOverride::default());
    }
}

#[cfg(test)]
mod icon_font_metric_tests {
    use super::*;

    fn font_metric_ratios(fs: &mut cosmic_text::FontSystem, family: &str) -> Option<(f32, f32, f32)> {
        super::font_metric_ratios(fs, family, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal)
    }

    fn measure_font_ratios(fs: &mut cosmic_text::FontSystem, family: &str) -> Option<(f32, f32, f32)> {
        super::measure_font_ratios(fs, family, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal)
    }

    fn unusable_fixture_font_system() -> cosmic_text::FontSystem {
        let mut fonts = cache_test_font_system(false);
        let mut face = fonts.db().faces().next().unwrap().clone();
        fonts.db_mut().remove_face(face.id);
        face.id = fontdb::ID::dummy();
        face.source = fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new()));
        fonts.db_mut().push_face_info(face);
        fonts
    }

    fn control_metrics(fonts: &mut cosmic_text::FontSystem, family: &str) -> Option<(f32, f32)> {
        control_character_widths(
            fonts,
            family,
            20.0,
            FontWeight::Normal,
            FontStyle::Normal,
            100.0,
        )
    }

    #[test]
    fn font_ratio_cache_separates_equal_count_baselines() {
        let mut first = cache_test_font_system(true);
        let mut second = cache_test_font_system(false);
        assert_eq!(first.db().len(), second.db().len());
        let expected = measure_font_ratios(&mut second, "Rune Cache Fixture").unwrap();
        let other = font_metric_ratios(&mut first, "Rune Cache Fixture").unwrap();
        assert_ne!(other, expected, "fixtures must have different baselines");
        assert_eq!(
            font_metric_ratios(&mut second, "Rune Cache Fixture"),
            Some(expected),
        );
        assert_eq!(
            font_metric_ratios(&mut first, "Rune Cache Fixture"),
            Some(other),
        );
    }

    #[test]
    fn font_metric_caches_do_not_reuse_none_from_equal_count_database() {
        let mut missing = unusable_fixture_font_system();
        let mut ready = cache_test_font_system(false);
        assert_eq!(missing.db().len(), ready.db().len());
        assert_eq!(font_metric_ratios(&mut missing, "Rune Cache Fixture"), None);
        assert_eq!(control_metrics(&mut missing, "Rune Cache Fixture"), None);
        assert!(font_metric_ratios(&mut ready, "Rune Cache Fixture").is_some());
        assert!(control_metrics(&mut ready, "Rune Cache Fixture").is_some());
        assert_eq!(font_metric_ratios(&mut missing, "Rune Cache Fixture"), None);
        assert_eq!(control_metrics(&mut missing, "Rune Cache Fixture"), None);
    }

    #[test]
    fn font_metric_caches_follow_same_count_generic_mapping_change() {
        let mut fonts = cache_test_font_system(false);
        let alternate = cache_test_font_system(true);
        let mut face = alternate.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![(
            "Rune Alternate Fixture".into(),
            fontdb::Language::English_UnitedStates,
        )];
        fonts.db_mut().push_face_info(face);
        fonts.db_mut().set_serif_family("Rune Cache Fixture");
        let _ = font_metric_ratios(&mut fonts, "serif");
        let _ = control_metrics(&mut fonts, "serif");
        FONT_RATIOS.with(|cache| {
            for ratios in cache.borrow_mut().values_mut() {
                *ratios = Some((99.0, 99.0, 99.0));
            }
        });
        CONTROL_WIDTH_RATIOS.with(|cache| {
            for ratios in cache.borrow_mut().values_mut() {
                *ratios = Some((99.0, 99.0));
            }
        });
        let count = fonts.db().len();
        fonts.db_mut().set_serif_family("Rune Alternate Fixture");
        assert_eq!(fonts.db().len(), count);
        let mut reference =
            cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fonts.db().clone());
        let expected_baseline = measure_font_ratios(&mut reference, "serif");
        let expected_control = control_metrics(&mut reference, "serif");
        assert_eq!(font_metric_ratios(&mut fonts, "serif"), expected_baseline);
        assert_eq!(control_metrics(&mut fonts, "serif"), expected_control);
    }

    #[test]
    fn icon_font_metrics_do_not_depend_on_a_missing_latin_probe() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let sfnt = crate::woff::decode(bytes).unwrap();
        let mut fs = cosmic_text::FontSystem::new();
        let ids = fs
            .db_mut()
            .load_font_source(fontdb::Source::Binary(std::sync::Arc::new(sfnt)));
        assert!(!ids.is_empty());
        let resolved = resolve_css_family(&fs, "bootstrap-icons");
        let id = fs
            .db()
            .query(&fontdb::Query {
                families: &[resolved.as_family()],
                weight: fontdb::Weight::NORMAL,
                style: fontdb::Style::Normal,
                stretch: fontdb::Stretch::Normal,
            })
            .unwrap();
        assert!(ids.contains(&id));
        let mut probe = Buffer::new(&mut fs, Metrics::new(20.0, 20.0));
        let attrs = Attrs::new().family(Family::Name("bootstrap-icons"));
        probe.set_text(&mut fs, "x", &attrs, Shaping::Advanced, None);
        probe.shape_until_scroll(&mut fs, false);
        assert_ne!(
            probe.layout_runs().next().unwrap().glyphs[0].font_id,
            id,
            "fixture must demonstrate the missing-Latin-glyph fallback"
        );
        let face = fs.get_font(id, Weight::NORMAL).unwrap();
        let metrics = face.metrics();
        let expected = (
            (metrics.ascent / metrics.units_per_em as f32 * 20.0).round(),
            (-metrics.descent / metrics.units_per_em as f32 * 20.0).round(),
        );
        for family in ["bootstrap-icons", "RuneMissingMetricFace, bootstrap-icons"] {
            FONT_RATIOS.with(|cache| {
                cache
                    .borrow_mut()
                    .remove(&font_metric_key(&fs, family, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal));
            });
            let (ascent, descent, _) = font_metrics(Some(&mut fs), family, 20.0);
            assert_eq!((ascent, descent), expected, "family stack {family}");
        }
    }
}

pub(crate) fn floor_cb(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

struct InlineVisualSourceBoundary {
    x: f32,
    byte: usize,
    run: usize,
    level: u8,
}

// The lower embedding level supplies the primary visual boundary. A source
// boundary inside one run has the same position from either adjacent side.
fn following_bidi_boundary(previous: Option<u8>, following: Option<u8>) -> bool {
    following.is_some_and(|following| previous.is_none_or(|previous| following < previous))
}

fn inline_visual_source_boundary(line: &LayoutLine, offset: usize) -> Option<InlineVisualSourceBoundary> {
    if line.visual_segments.is_empty() || offset < line.text_start
        || offset > line.text_start + line.text_length { return None; }
    let make = |segment: &VisualSegment, byte| {
        let end = segment.logical_start + segment.length;
        let rtl = segment.level & 1 != 0;
        let x = if offset == segment.logical_start { segment.x + if rtl { segment.width } else { 0.0 } }
            else if offset == end { segment.x + if rtl { 0.0 } else { segment.width } }
            else { *line.char_x.get(offset - line.text_start)? };
        Some(InlineVisualSourceBoundary { x, byte, run: segment.logical_start, level: segment.level })
    };
    let previous = line.visual_segments.iter().find(|segment|
        segment.logical_start < offset && offset <= segment.logical_start + segment.length)
        .and_then(|segment| make(segment, offset.saturating_sub(1)));
    let following = line.visual_segments.iter().find(|segment|
        segment.logical_start <= offset && offset < segment.logical_start + segment.length)
        .and_then(|segment| make(segment, offset));
    if following_bidi_boundary(previous.as_ref().map(|boundary| boundary.level),
        following.as_ref().map(|boundary| boundary.level)) { following }
    else { previous.or(following) }
}

#[derive(Clone)]
struct BidiInlinePart {
    item: usize,
    source: Option<(usize, usize)>,
    level: u8,
    group: usize,
}

struct BidiInlinePlacement {
    left: Vec<Option<f32>>,
    source: Vec<Option<(usize, usize)>>,
    groups: Vec<(usize, usize)>,
}

fn inline_item_path(item: &InlineItem) -> &[usize] {
    match &item.kind {
        InlineItemKind::Text { path, .. } | InlineItemKind::GeneratedEdge { path, .. }
        | InlineItemKind::Atomic { path, .. } | InlineItemKind::InlineBox { path, .. }
        | InlineItemKind::OutOfFlow { path } => path,
        _ => &[],
    }
}

fn append_visual_inline_segment(segments: &mut Vec<VisualSegment>, part: &BidiInlinePart,
    x: f32, width: f32, join: bool) {
    let Some((start, end)) = part.source else { return; };
    if join && let Some(last) = segments.last_mut() {
        let contiguous = if part.level & 1 != 0 { end == last.logical_start }
            else { last.logical_start + last.length == start };
        if last.level == part.level && contiguous && (last.x + last.width - x).abs() < 0.01 {
            last.logical_start = last.logical_start.min(start);
            last.length += end - start;
            last.width += width;
            return;
        }
    }
    segments.push(VisualSegment { logical_start: start, length: end - start,
        level: part.level, x, width });
}

// Text keeps the existing UBA/shaper source ranges. Atomic boxes participate
// as neutral object characters, then immediately map back to document offsets.
fn bidi_inline_parts(flat: &str, line: &mut LayoutLine, items: &[InlineItem],
    direction: Direction, unicode_bidi: UnicodeBidi) -> Option<Vec<BidiInlinePart>> {
    let odd_text = line.visual_segments.iter().any(|segment| segment.level & 1 != 0);
    let rtl_base = if unicode_bidi == UnicodeBidi::Plaintext {
        flat.get(line.text_start..line.text_start + line.text_length)
            .is_some_and(|text| crate::layout::text::detect_paragraph_direction(text) == Direction::RTL)
    } else { direction == Direction::RTL };
    if !odd_text && !rtl_base { return None; }
    let objects = items.iter().any(|item| matches!(item.kind, InlineItemKind::Atomic { .. }));
    // Keep the existing even-only placement, including RTL Latin text. A
    // neutral object can introduce an odd run only in an RTL base/context.
    if !(odd_text || objects && rtl_base) || !items.iter().any(|item| item.advance != 0.0
        && matches!(item.kind, InlineItemKind::Atomic { .. }
            | InlineItemKind::GeneratedEdge { .. } | InlineItemKind::Text { text_len: 0, .. })) {
        return None;
    }
    let mut spans = Vec::new();
    let mut object_text = String::new();
    for (index, item) in items.iter().enumerate() {
        if let InlineItemKind::Text { text_start, text_len, .. } = item.kind {
            if text_len == 0 { continue; }
            let start = text_start.max(line.text_start);
            let end = (text_start + text_len).min(line.text_start + line.text_length);
            if start >= end { continue; }
            if objects {
                let offset = object_text.len();
                object_text.push_str(flat.get(start..end)?);
                spans.push((offset, object_text.len(), index, Some(start)));
            } else { spans.push((start, end, index, Some(start))); }
        } else if objects && matches!(item.kind, InlineItemKind::Atomic { .. }) {
            let offset = object_text.len();
            object_text.push('\u{fffc}');
            spans.push((offset, object_text.len(), index, None));
        }
    }
    let mut object_line = LayoutLine { text_length: object_text.len(), ..Default::default() };
    if objects { resolve_bidi_line(&object_text, &mut object_line, direction, unicode_bidi); }
    let segments = if objects { &object_line.visual_segments } else { &line.visual_segments };
    if objects && !segments.iter().any(|segment| segment.level & 1 != 0) { return None; }
    let mut parts = Vec::new();
    for segment in segments {
        let mut run = Vec::new();
        for &(start, end, item, source) in &spans {
            let s = start.max(segment.logical_start);
            let e = end.min(segment.logical_start + segment.length);
            if s < e {
                run.push(BidiInlinePart { item, source: source.map(|source| (source + s - start, source + e - start)),
                    level: segment.level, group: 0 });
            }
        }
        if segment.level & 1 != 0 { run.reverse(); }
        let group = run.iter().filter_map(|part| part.source.map(|(start, _)| start)).min()
            .unwrap_or(line.text_start);
        for part in &mut run { part.group = group; }
        parts.extend(run);
    }
    if parts.is_empty() { return None; }
    if objects {
        line.visual_segments.clear();
        let mut join = false;
        for part in &parts {
            append_visual_inline_segment(&mut line.visual_segments, part, 0.0, 0.0, join);
            join = part.source.is_some();
        }
    }
    Some(parts)
}

fn place_bidi_inline_parts(root: &WebCore, line: &mut LayoutLine, items: &[InlineItem],
    parts: Vec<BidiInlinePart>, leading: f32) -> Option<BidiInlinePlacement> {
    if line.char_x.is_empty() && parts.iter().any(|part| part.source.is_some()) { return None; }
    let original = line.char_x.clone();
    let bounds = |part: &BidiInlinePart| -> Option<(f32, f32)> {
        let (start, end) = part.source?;
        let segment = line.visual_segments.iter().find(|segment|
            segment.logical_start <= start && end <= segment.logical_start + segment.length)?;
        let rtl = segment.level & 1 != 0;
        let a = if start == segment.logical_start { segment.x + if rtl { segment.width } else { 0.0 } }
            else { *original.get(start - line.text_start)? };
        let b = if end == segment.logical_start + segment.length { segment.x + if rtl { 0.0 } else { segment.width } }
            else { *original.get(end - line.text_start)? };
        Some((a.min(b), a.max(b)))
    };
    let mut totals = vec![0.0f32; items.len()];
    let mut counts = vec![0usize; items.len()];
    let mut tokens = Vec::new();
    for part in parts {
        let raw = bounds(&part);
        if part.source.is_some() && raw.is_none() { return None; }
        if let Some((left, right)) = raw { totals[part.item] += right - left; counts[part.item] += 1; }
        tokens.push((part, raw, 0.0f32));
    }
    for (part, raw, width) in &mut tokens {
        let item = &items[part.item];
        let advance = item.advance + if item.is_space { line.extra_space_per_word } else { 0.0 };
        *width = raw.map_or(advance, |(left, right)| if totals[part.item] > 0.0 {
            advance * (right - left) / totals[part.item]
        } else { advance / counts[part.item].max(1) as f32 });
    }
    let mut edges: Vec<_> = items.iter().enumerate().filter_map(|(index, item)| {
        let rank = match &item.kind {
            InlineItemKind::GeneratedEdge { path, .. } => path.len() * 2 + 1,
            InlineItemKind::Text { path, text_len: 0, .. } => path.len() * 2,
            _ => return None,
        };
        (item.advance != 0.0).then_some((index, rank))
    }).collect();
    edges.sort_by_key(|&(index, rank)| (std::cmp::Reverse(rank), index));
    let mut attachment = vec![None; items.len()];
    // Empty non-atomic owners inherit a source boundary from real visual
    // content. They never enter UBA or consume an advance of their own.
    for (index, item) in items.iter().enumerate() {
        let InlineItemKind::InlineBox { source_offset, .. } = item.kind else { continue; };
        let previous = tokens.iter().enumerate().filter(|(_, (part, _, _))| part.item < index)
            .max_by_key(|(_, (part, _, _))| (part.item, part.source.map(|(_, end)| end).unwrap_or(0)));
        let following = tokens.iter().enumerate().filter(|(_, (part, _, _))| part.item > index)
            .min_by_key(|(_, (part, _, _))| (part.item, part.source.map(|(start, _)| start).unwrap_or(0)));
        let use_following = following_bidi_boundary(previous.map(|(_, (part, _, _))| part.level),
            following.map(|(_, (part, _, _))| part.level));
        let Some((anchor, (neighbor, _, _))) = (if use_following { following } else { previous.or(following) }) else { continue; };
        let before = if use_following { neighbor.level & 1 == 0 } else { neighbor.level & 1 != 0 };
        let part = BidiInlinePart { item: index, source: None, level: neighbor.level, group: neighbor.group };
        attachment[index] = neighbor.source.map(|(start, end)| source_offset.clamp(start, end.saturating_sub(1)))
            .or(attachment[neighbor.item]);
        tokens.insert(if before { anchor } else { anchor + 1 }, (part, None, 0.0));
    }
    for (index, _) in edges {
        let item = &items[index];
        let path = inline_item_path(item);
        let generated = match item.kind {
            InlineItemKind::GeneratedEdge { source_start, source_end, trailing, .. } => Some((source_start, source_end, trailing)),
            _ => None,
        };
        let belongs = |part: &BidiInlinePart| {
            if let Some((start, end, _)) = generated {
                return part.source.is_some_and(|(s, e)| start <= s && e <= end);
            }
            let other = &items[part.item];
            inline_item_path(other).starts_with(path) && !(matches!(other.kind,
                InlineItemKind::Text { text_len: 0, .. }) && inline_item_path(other) == path)
        };
        let Some(first) = tokens.iter().position(|(part, _, _)| belongs(part)) else { continue; };
        let last = tokens.iter().rposition(|(part, _, _)| belongs(part)).unwrap();
        let parent = if generated.is_some() { resolve_path(root, path) }
            else { resolve_path(root, &path[..path.len().saturating_sub(1)]) };
        let rtl = parent.unwrap_or(root).style.direction == Direction::RTL;
        let trailing = generated.map_or(item.inline_box_end, |(_, _, trailing)| trailing);
        let left_side = trailing == rtl;
        let anchor = if left_side { first } else { last };
        attachment[index] = if left_side {
            tokens[first..=last].iter().find_map(|(part, _, _)| part.source.map(|(start, _)| start))
        } else {
            tokens[first..=last].iter().rev().find_map(|(part, _, _)| part.source.map(|(start, _)| start))
        };
        let part = BidiInlinePart { item: index, source: None, level: tokens[anchor].0.level,
            group: tokens[anchor].0.group };
        tokens.insert(if left_side { first } else { last + 1 }, (part, None, item.advance));
    }
    // All geometry below uses this same visual token order. Only gaps occupied
    // by real inline advances are inserted; disjoint bidi runs stay separate.
    let mut result = BidiInlinePlacement { left: vec![None; items.len()], source: vec![None; items.len()], groups: Vec::new() };
    let mut segments = Vec::new();
    let mut groups = Vec::new();
    let mut cursor = leading;
    let mut join = false;
    for (part, raw, width) in tokens {
        result.left[part.item].get_or_insert(cursor);
        if let Some((start, end)) = part.source {
            let (left, right) = raw.unwrap();
            for offset in start - line.text_start..=end - line.text_start {
                let fraction = if right > left { (original[offset] - left) / (right - left) } else { 0.0 };
                line.char_x[offset] = cursor + fraction.clamp(0.0, 1.0) * width;
            }
            let before = segments.len();
            append_visual_inline_segment(&mut segments, &part, cursor, width,
                join && groups.last() == Some(&part.group));
            if segments.len() != before { groups.push(part.group); }
            join = true;
        } else if !matches!(items[part.item].kind, InlineItemKind::InlineBox { .. }) {
            join = false;
        }
        cursor += width;
    }
    result.groups = segments.iter().zip(groups).map(|(segment, group)| (segment.logical_start, group)).collect();
    for (index, byte) in attachment.into_iter().enumerate() {
        if let Some(byte) = byte && let Some(segment) = segments.iter().find(|segment|
            segment.logical_start <= byte && byte < segment.logical_start + segment.length) {
            result.source[index] = Some((byte, segment.logical_start));
        }
    }
    line.visual_segments = segments;
    line.text_x_offset = 0.0;
    Some(result)
}

fn align_char_x_to_inline_items(line: &mut LayoutLine, items: &[InlineItem], is_rtl: bool, continuation_leading: f32) {
    if line.char_x.is_empty() || line.visual_segments.iter().any(|seg| seg.level & 1 != 0) {
        return;
    }
    let text_budget = (line.width - line.text_x_offset).max(0.0);
    // Shaping sees only flat text, not atomic boxes or inline edge spacing.
    // Even when the text fits, its caret origins must include those advances.
    if continuation_leading == 0.0 && !items.iter().any(|item| {
        matches!(item.kind, InlineItemKind::Atomic { .. })
            || matches!(item.kind, InlineItemKind::Text { tab_stop: Some(_), .. })
            || matches!(item.kind, InlineItemKind::Text { text_len: 0, .. } | InlineItemKind::GeneratedEdge { .. }) && item.advance != 0.0
    }) && line
        .char_x
        .last()
        .is_some_and(|end| *end <= text_budget + 2.0)
    {
        return;
    }
    let shaped = line.char_x.clone();
    let mut advance = continuation_leading;
    let mut text_group_end = 0;
    let mut text_group_start = 0.0;
    let mut text_group_advance = 0.0;
    for (index, item) in items.iter().enumerate() {
        // This path has only even bidi levels. RTL positions the text group
        // beside atomic boxes, but its words and carets remain LTR internally.
        if is_rtl && index >= text_group_end
            && matches!(item.kind, InlineItemKind::Text { text_len, .. } if text_len > 0)
        {
            text_group_end = index;
            let mut width = 0.0;
            while let Some(next) = items.get(text_group_end) {
                if !matches!(next.kind, InlineItemKind::Text { text_len, .. } if text_len > 0) {
                    break;
                }
                width += next.advance + if next.is_space { line.extra_space_per_word } else { 0.0 };
                text_group_end += 1;
            }
            text_group_start = line.width - advance - width;
            text_group_advance = 0.0;
        }
        let item_advance = item.advance
            + if item.is_space {
                line.extra_space_per_word
            } else {
                0.0
            };
        if let InlineItemKind::Text {
            text_start,
            text_len,
            ..
        } = &item.kind
        {
            let start = text_start.saturating_sub(line.text_start);
            let end = start.saturating_add(*text_len);
            if *text_len > 0
                && *text_start >= line.text_start
                && end < line.char_x.len()
                && end < shaped.len()
            {
                let raw_width = shaped[end] - shaped[start];
                let item_start = if is_rtl {
                    text_group_start + text_group_advance
                } else {
                    advance
                };
                let target_start = item_start - line.text_x_offset;
                for offset in start..=end {
                    let fraction = if raw_width > 0.001 {
                        ((shaped[offset] - shaped[start]) / raw_width).clamp(0.0, 1.0)
                    } else {
                        (offset - start) as f32 / (end - start).max(1) as f32
                    };
                    line.char_x[offset] = target_start + item_advance * fraction;
                }
            }
        }
        if is_rtl && index < text_group_end {
            text_group_advance += item_advance;
        }
        advance += item_advance;
    }
}

// ─── Accurate per-character x positions using cosmic_text ────────────────────

#[derive(Clone, Copy)]
pub(crate) enum InlineTextMode {
    Retain,
    Space,
    Omit,
}

#[cfg(test)]
thread_local! {
    static INLINE_RUN_WINDOW_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // [ordering visits, search probes, caret run visits, whitespace prefix skips]
    static INLINE_RUN_WINDOW_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[cfg(test)]
fn record_inline_run_window_work(index: usize) {
    INLINE_RUN_WINDOW_WORK.with(|work| {
        let mut counts = work.get();
        counts[index] += 1;
        work.set(counts);
    });
}

// This proof borrows the collected runs for one layout only. Public arbitrary
// run inputs continue through the original full-scan entry point.
struct OrderedInlineRuns<'a> {
    runs: &'a [InlineRun],
}

impl<'a> OrderedInlineRuns<'a> {
    fn new(runs: &'a [InlineRun]) -> Option<Self> {
        #[cfg(test)]
        if INLINE_RUN_WINDOW_BASELINE.with(|baseline| baseline.get()) { return None; }
        let mut previous_end = 0;
        for run in runs {
            #[cfg(test)]
            record_inline_run_window_work(0);
            if run.text_offset < previous_end { return None; }
            previous_end = run.text_offset.checked_add(run.length)?;
        }
        Some(Self { runs })
    }

    fn window(&self, start: usize, end: usize, following: bool) -> &'a [InlineRun] {
        let first = self.runs.partition_point(|run| {
            #[cfg(test)]
            record_inline_run_window_work(1);
            run.text_offset + run.length <= start
        });
        let last = self.runs.partition_point(|run| {
            #[cfg(test)]
            record_inline_run_window_work(1);
            run.text_offset < end
        });
        // Whitespace collapse observes the next run even in a gap. Keep that
        // sentinel, including a zero-length run at the following boundary.
        &self.runs[first..last.max(first).saturating_add(usize::from(following)).min(self.runs.len())]
    }
}

pub(crate) fn inline_text_modes(
    flat: &str,
    runs: &[InlineRun],
    start: usize,
    end: usize,
) -> Vec<InlineTextMode> {
    // Decide collapse in logical order once, before bidi reorders styled runs.
    let Some(text) = flat.get(start..end) else { return Vec::new(); };
    let mut modes = vec![InlineTextMode::Retain; end - start];
    let mut run_index = 0;
    let mut previous_space = false;
    for (offset, ch) in text.char_indices() {
        let absolute = start + offset;
        while run_index < runs.len()
            && runs[run_index].text_offset + runs[run_index].length <= absolute
        {
            #[cfg(test)]
            record_inline_run_window_work(3);
            run_index += 1;
        }
        let collapses = runs.get(run_index).is_none_or(|run| matches!(
            run.style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine
        ));
        if collapses && ch.is_ascii_whitespace() {
            modes[offset] = if previous_space { InlineTextMode::Omit } else { InlineTextMode::Space };
            previous_space = true;
        } else {
            previous_space = false;
        }
    }
    modes
}

fn fill_cluster_carets(
    glyphs: &[cosmic_text::LayoutGlyph],
    source_offsets: &[usize],
    positions: &mut [f32],
    line_start: usize,
    cursor_x: f32,
    inv_scale: f32,
) -> f32 {
    let mut advance = 0.0_f32;
    for cluster in glyphs.chunk_by(|a, b| a.start == b.start && a.end == b.end && a.level == b.level) {
        let first = &cluster[0];
        let start = source_offsets[first.start].saturating_sub(line_start);
        let end = source_offsets[first.end].saturating_sub(line_start).min(positions.len() - 1);
        // A shaping cluster may contain several advancing glyphs plus marks.
        // Its caret interval is the complete advance, not the first glyph.
        let left = cluster.iter().map(|glyph| glyph.x).fold(f32::INFINITY, f32::min);
        let right = cluster.iter().map(|glyph| glyph.x + glyph.w).fold(f32::NEG_INFINITY, f32::max);
        let x0 = cursor_x + left * inv_scale;
        let x1 = cursor_x + right * inv_scale;
        let span = end.saturating_sub(start).max(1);
        for k in 0..=span {
            let index = start + k;
            if index < positions.len() && positions[index].is_nan() {
                let fraction = k as f32 / span as f32;
                positions[index] = if first.level.is_rtl() {
                    x1 + (x0 - x1) * fraction
                } else {
                    x0 + (x1 - x0) * fraction
                };
            }
        }
        advance = advance.max(right * inv_scale);
    }
    advance
}

#[cfg(test)]
mod cluster_caret_tests {
    use super::*;

    #[test]
    fn cluster_carets_include_all_advancing_glyphs_and_marks() {
        for (level, expected) in [(unicode_bidi::Level::ltr(), (5.0, 19.5)),
                                  (unicode_bidi::Level::rtl(), (19.5, 5.0))] {
            let base = cosmic_text::LayoutGlyph {
                start: 0, end: 6, font_size: 16.0,
                font_weight: cosmic_text::Weight::NORMAL,
                line_height_opt: None, font_id: fontdb::ID::dummy(), glyph_id: 0,
                x: 0.0, y: 0.0, w: 3.5, level, x_offset: 0.0, y_offset: 0.0,
                color_opt: None, metadata: 0, cache_key_flags: cosmic_text::CacheKeyFlags::empty(),
            };
            let mut following = base.clone();
            following.x = 3.5;
            following.w = 11.0;
            let mut mark = base.clone();
            mark.x = 14.5;
            mark.w = 0.0;
            let mut positions = [f32::NAN; 7];
            let advance = fill_cluster_carets(&[base, following, mark], &[0,1,2,3,4,5,6],
                &mut positions, 0, 5.0, 1.0);
            assert_eq!(advance, 14.5);
            assert_eq!((positions[0], positions[6]), expected);
            assert!(positions.iter().all(|x| x.is_finite()));
        }
    }
}

/// Populate `line.char_x` with shaped positions relative to `line.x`.
/// Entries map source byte boundaries to the complete shaping-cluster advance.
pub fn fill_char_x_for_line(
    fs: &mut cosmic_text::FontSystem,
    flat: &str,
    runs: &[InlineRun],
    line: &mut LayoutLine,
    scale: f32,
    root_font_px: f32,
) {
    fill_char_x_for_line_impl(fs, flat, runs, line, scale, root_font_px, None);
}

fn fill_char_x_for_line_impl(
    fs: &mut cosmic_text::FontSystem,
    flat: &str,
    runs: &[InlineRun],
    line: &mut LayoutLine,
    scale: f32,
    root_font_px: f32,
    ordered: Option<&OrderedInlineRuns<'_>>,
) {
    let line_start = line.text_start;
    // Fragment endpoints use this declared source range. A partial caret table
    // cannot authenticate it; reject the range rather than silently truncating.
    let line_end = line_start.checked_add(line.text_length);
    let Some(line_end) = line_end.filter(|end| flat.get(line_start..*end).is_some()) else {
        line.char_x.clear();
        line.char_x_key = 0;
        return;
    };
    let range_len = line_end.saturating_sub(line_start);
    if range_len == 0 {
        return;
    }

    let shaping_scope = inline_shaping_scope(fs);

    // One entry per byte boundary plus one for end-of-line.
    let mut positions = vec![f32::NAN; range_len + 1];
    let mode_runs = ordered.map_or(runs, |ordered| ordered.window(line_start, line_end, true));
    let text_modes = inline_text_modes(flat, mode_runs, line_start, line_end);

    let inv_scale = if scale > 0.0 { 1.0 / scale } else { 1.0 };

    // Helper: measure a text segment and fill char_x positions
    let mut normalized = String::new();
    let mut source_offsets = Vec::new();
    let mut measure_segment = |fs: &mut cosmic_text::FontSystem,
                           s: usize,
                           e: usize,
                           cursor_x: f32,
                           run: &InlineRun,
                           rtl: bool,
                           positions: &mut Vec<f32>|
     -> f32 {
        #[cfg(test)]
        let baseline = CARET_SCRATCH_BASELINE.get();
        #[cfg(not(test))]
        let baseline = false;
        #[cfg(test)]
        let before = if baseline { (0, 0) } else { (normalized.capacity(), source_offsets.capacity()) };
        if baseline {
            normalized = String::with_capacity(e - s);
            source_offsets = Vec::with_capacity(e - s + 1);
        } else {
            normalized.clear();
            source_offsets.clear();
            normalized.reserve(e - s);
            source_offsets.reserve(e - s + 1);
        }
        #[cfg(test)]
        if CARET_SCRATCH_RECORDING.get() {
            let mut work = CARET_SCRATCH_WORK.get();
            work[0] += 1;
            work[1] += usize::from(normalized.capacity() > before.0);
            work[2] += usize::from(source_offsets.capacity() > before.1);
            CARET_SCRATCH_WORK.set(work);
        }
        let mut space_count = 0usize;
        let mut char_count = 0usize;
        for (offset, ch) in flat[s..e].char_indices() {
            #[cfg(test)]
            INLINE_CARET_SPACING_WORK.with(|work| {
                let mut counts = work.get(); counts[0] += 1; work.set(counts);
            });
            let absolute = s + offset;
            let normalized_ch = match text_modes[absolute - line_start] {
                InlineTextMode::Omit => continue,
                InlineTextMode::Space => {
                    normalized.push(' ');
                    source_offsets.push(absolute);
                    ' '
                }
                InlineTextMode::Retain => {
                    normalized.push(ch);
                    source_offsets.extend(absolute..absolute + ch.len_utf8());
                    ch
                }
            };
            char_count += 1;
            space_count += usize::from(normalized_ch == ' ');
        }
        source_offsets.push(e);
        #[cfg(test)]
        if CARET_SCRATCH_RECORDING.get() {
            CARET_SCRATCH_SEGMENTS.with(|segments| segments.borrow_mut()
                .push((normalized.clone(), source_offsets.clone())));
        }
        let seg_text = normalized.as_str();
        let font_px = run.used_font_size(ComputedStyle::INITIAL_FONT_SIZE_PX, root_font_px);
        let ct_w = weight_from_style(
            run.style.font_weight,
            &run.style.rare().font_variation_settings,
        );
        let ct_s = match run.style.font_style {
            FontStyle::Italic => CTextStyle::Italic,
            FontStyle::Oblique => CTextStyle::Oblique,
            FontStyle::Normal => CTextStyle::Normal,
        };
        let ct_stretch = stretch_from_percent(run.style.font_stretch);
        let size_adjust = font_size_adjust_scale(fs, &run.style.font_family);
        let phys_px = font_px * size_adjust * scale;
        let mut seg_advance = 0.0f32;
        let mut segment_rtl = rtl;
        if phys_px <= 0.0 {
            // Zero-size glyphs still contribute authored spacing and source carets.
            for &offset in &source_offsets {
                positions[offset - line_start] = cursor_x;
            }
        } else {
        let metrics = Metrics::new(phys_px, phys_px * 1.2);
        let resolved = resolve_css_family(fs, &run.style.font_family);
        let family = resolved.as_family();
        let mut attrs = Attrs::new()
            .weight(ct_w)
            .style(ct_s)
            .stretch(ct_stretch)
            .family(family);
        if let Some(features) = run.style.shaping_font_features() {
            attrs = attrs.font_features((*features).clone());
        }
        let shaped = cached_inline_shape_with_synthesis(fs, shaping_scope, seg_text,
            &run.style.font_family, &attrs, metrics, run.style.font_synthesis());
        for lr in shaped.iter() {
            segment_rtl = lr.rtl;
            seg_advance = seg_advance.max(fill_cluster_carets(
                &lr.glyphs, &source_offsets, positions.as_mut_slice(), line_start, cursor_x, inv_scale,
            ));
            let lw = lr.width * inv_scale;
            if lw > seg_advance {
                seg_advance = lw;
            }
        }
        }
        // The shaper knows nothing about the two spacing properties, so the
        // segment's advance has to carry them or this cursor drifts out of
        // step with the item advances the line was built from.
        let (letter_s, word_s) = run.used_spacings(ComputedStyle::INITIAL_FONT_SIZE_PX, root_font_px);
        let extra = line.extra_space_per_word;
        let (n_spc, n_chars) = (space_count as f32, char_count as f32);
        #[cfg(test)]
        let (n_spc, n_chars) = if INLINE_CARET_SPACING_BASELINE.with(|baseline| baseline.get()) {
            let count_visit = |_: &char| INLINE_CARET_SPACING_WORK.with(|work| {
                let mut counts = work.get(); counts[1] += 1; work.set(counts);
            });
            (seg_text.chars().inspect(count_visit).filter(|&ch| ch == ' ').count() as f32,
             seg_text.chars().inspect(count_visit).count() as f32)
        } else {
            (n_spc, n_chars)
        };
        let total_adjustment = n_spc * (word_s + extra) + n_chars * letter_s;
        let mut adjustment = 0.0;
        for (rel, ch) in seg_text.char_indices() {
            let idx = source_offsets[rel] - line_start;
            if idx < positions.len() && positions[idx].is_finite() {
                positions[idx] += if segment_rtl {
                    total_adjustment - adjustment
                } else {
                    adjustment
                };
            }
            adjustment += letter_s;
            if ch == ' ' {
                adjustment += word_s + extra;
            }
        }
        let final_advance = seg_advance + total_adjustment;
        let end_idx = e - line_start;
        if end_idx < positions.len() {
            let end_x = if segment_rtl {
                cursor_x
            } else {
                cursor_x + final_advance
            };
            if segment_rtl {
                positions[end_idx] = end_x;
            } else if positions[end_idx].is_finite() {
                positions[end_idx] += adjustment;
                if positions[end_idx] < end_x {
                    positions[end_idx] = end_x;
                }
            } else {
                positions[end_idx] = end_x;
            }
        }
        if s >= line_start {
            let start_idx = s - line_start;
            if start_idx < positions.len() && positions[start_idx].is_nan() {
                positions[start_idx] = if segment_rtl {
                    cursor_x + final_advance
                } else {
                    cursor_x
                };
            }
        }
        final_advance
    };

    let mut cursor_x = 0.0f32;

    if !line.visual_segments.is_empty() {
        // BiDi: iterate in visual segment order so cursor_x advances
        // left-to-right in visual order, and RTL text gets correct positions.
        for vs_idx in 0..line.visual_segments.len() {
            let vs_start = line.visual_segments[vs_idx].logical_start;
            let vs_end = vs_start + line.visual_segments[vs_idx].length;
            let segment_x = cursor_x;

            // Find the inline run(s) that cover this visual segment
            let rtl = line.visual_segments[vs_idx].level & 1 != 0;
            let segment_runs = ordered.map_or(runs, |ordered|
                ordered.window(line_start.max(vs_start), line_end.min(vs_end), false));
            for index in 0..segment_runs.len() {
                #[cfg(test)]
                record_inline_run_window_work(2);
                let run = &segment_runs[if rtl {segment_runs.len() - 1 - index} else {index}];
                let rs = line_start.max(run.text_offset);
                let re = line_end.min(run.text_offset + run.length);
                let cs = vs_start.max(rs);
                let ce = vs_end.min(re);
                if cs >= ce {
                    continue;
                }

                let mut s = cs;
                while s < flat.len() && !flat.is_char_boundary(s) {
                    s += 1;
                }
                let mut e = ce;
                while e > 0 && !flat.is_char_boundary(e) {
                    e -= 1;
                }
                if s >= e {
                    continue;
                }

                let advance = measure_segment(fs, s, e, cursor_x, run, rtl, &mut positions);
                cursor_x += advance;
            }

            line.visual_segments[vs_idx].x = segment_x;
            line.visual_segments[vs_idx].width = (cursor_x - segment_x).max(0.0);
        }

        // Forward-fill NaN gaps
        {
            let mut last = 0.0f32;
            for p in positions.iter_mut() {
                if p.is_nan() {
                    *p = last;
                } else {
                    last = *p;
                }
            }
        }

        line.char_x = positions;
        return;
    }

    // No BiDi: iterate inline runs in DOM order (all LTR)
    let line_runs = ordered.map_or(runs, |ordered| ordered.window(line_start, line_end, false));
    for run in line_runs {
        #[cfg(test)]
        record_inline_run_window_work(2);
        let seg_s = line_start.max(run.text_offset);
        let seg_e = line_end.min(run.text_offset + run.length);
        if seg_s >= seg_e {
            continue;
        }

        let mut s = seg_s;
        while s < flat.len() && !flat.is_char_boundary(s) {
            s += 1;
        }
        let mut e = seg_e;
        while e > 0 && !flat.is_char_boundary(e) {
            e -= 1;
        }
        if s >= e {
            continue;
        }

        let advance = measure_segment(fs, s, e, cursor_x, run, false, &mut positions);
        cursor_x += advance;
    }

    // End-of-line position.
    positions[range_len] = cursor_x;

    // Forward-fill NaN gaps (intermediate bytes of multi-byte / ligature glyphs).
    let mut last = 0.0f32;
    for p in positions.iter_mut() {
        if p.is_nan() {
            *p = last;
        } else {
            last = *p;
        }
    }

    line.char_x = positions;
}

#[cfg(test)]
mod inline_shape_cache_tests {
    use super::*;

    struct Baseline;
    impl Baseline {
        fn enter() -> Self {
            INLINE_SHAPE_BASELINE.with(|value| value.set(true));
            Self
        }
    }
    impl Drop for Baseline {
        fn drop(&mut self) {
            INLINE_SHAPE_BASELINE.with(|value| value.set(false));
        }
    }

    fn reset() {
        INLINE_SHAPES.with(|cache| *cache.borrow_mut() = InlineShapeCache::default());
        MEASURED_TEXT_WIDTHS.with(|cache| { cache.borrow_mut().1.clear(); });
        INLINE_SHAPE_WORK.with(|work| work.set([0; 2]));
        INLINE_RESOURCE_SCANS.with(|scans| scans.set(0));
    }

    fn run(text: &str, style: ComputedStyle) -> InlineRun {
        InlineRun { text_offset: 0, length: text.len(), style, path: Vec::new(), metrics: None }
    }

    fn fixture_style() -> ComputedStyle {
        let mut style = ComputedStyle::default();
        style.font_family = "Rune Cache Fixture, serif".into();
        style.font_size = CssLength::Px(20.0);
        style
    }

    fn assert_geometry(actual: &LayoutLine, expected: &LayoutLine) {
        assert_eq!(actual.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            expected.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
        assert_eq!(actual.visual_segments.len(), expected.visual_segments.len());
        for (a, b) in actual.visual_segments.iter().zip(&expected.visual_segments) {
            assert_eq!((a.logical_start, a.length, a.level, a.x.to_bits(), a.width.to_bits()),
                (b.logical_start, b.length, b.level, b.x.to_bits(), b.width.to_bits()));
        }
    }

    fn parity(fonts: &mut cosmic_text::FontSystem, text: &str, runs: &[InlineRun], seed: &LayoutLine, scale: f32) {
        let mut expected = seed.clone();
        {
            let _baseline = Baseline::enter();
            fill_char_x_for_line(fonts, text, runs, &mut expected, scale, 16.0);
        }
        let mut actual = seed.clone();
        fill_char_x_for_line(fonts, text, runs, &mut actual, scale, 16.0);
        assert_geometry(&actual, &expected);
        let mut repeated = seed.clone();
        fill_char_x_for_line(fonts, text, runs, &mut repeated, scale, 16.0);
        assert_geometry(&repeated, &expected);
        assert!(repeated.char_x.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn caret_spacing_counts_reuse_normalization_with_exact_geometry() {
        struct SpacingBaseline(bool);
        impl Drop for SpacingBaseline {
            fn drop(&mut self) {
                INLINE_CARET_SPACING_BASELINE.with(|baseline| baseline.set(self.0));
            }
        }

        let mut fonts = cache_test_font_system(false);
        for text in ["office ffi", "  a\t  b\n c  ",
            "a\u{301} \u{05d0}\u{05d1} abc \u{0627}\u{0644}",
            "x\u{00a0}y\u{2003}z\u{00ad} end"] {
            for scale in [1.0, 2.0] {
                for whitespace in [WhiteSpace::Normal, WhiteSpace::Pre, WhiteSpace::PreLine] {
                    for font_px in [0.0, 20.0] {
                        for direction in [Direction::LTR, Direction::RTL] {
                            let mut style = fixture_style();
                            style.font_size = CssLength::Px(font_px);
                            style.white_space = whitespace;
                            style.word_spacing = CssLength::Px(3.25);
                            style.letter_spacing = CssLength::Px(-0.5);
                            let runs = [run(text, style)];
                            let mut seed = LayoutLine {
                                text_length: text.len(), extra_space_per_word: 1.5,
                                ..Default::default()
                            };
                            resolve_bidi_line(text, &mut seed, direction, UnicodeBidi::Normal);
                            let mut expected = seed.clone();
                            INLINE_CARET_SPACING_WORK.with(|work| work.set([0; 2]));
                            {
                                let _baseline = SpacingBaseline(
                                    INLINE_CARET_SPACING_BASELINE.with(|baseline| baseline.replace(true)));
                                fill_char_x_for_line(&mut fonts, text, &runs, &mut expected, scale, 16.0);
                            }
                            let baseline_work = INLINE_CARET_SPACING_WORK.with(|work| work.get());
                            assert!(baseline_work[0] > 0 && baseline_work[1] > 0);
                            for _ in 0..2 {
                                INLINE_CARET_SPACING_WORK.with(|work| work.set([0; 2]));
                                let mut actual = seed.clone();
                                fill_char_x_for_line(&mut fonts, text, &runs, &mut actual, scale, 16.0);
                                assert_geometry(&actual, &expected);
                                assert_eq!(INLINE_CARET_SPACING_WORK.with(|work| work.get()),
                                    [baseline_work[0], 0],
                                    "space/character recounts must disappear without skipping normalization");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cached_carets_match_baseline_whitespace_spacing_bidi_and_attributes() {
        let mut fonts = cache_test_font_system(false);
        reset();
        for text in ["office ffi", "a\u{301} e\u{301}", "a\t  b\n c", "\u{05d0}\u{05d1} abc \u{0627}\u{0644}", "x\u{00a0}y\u{2003}z"] {
            for scale in [0.75, 1.0, 2.0] {
                for whitespace in [WhiteSpace::Normal, WhiteSpace::Pre, WhiteSpace::PreLine] {
                    for spaced in [false, true] {
                        let mut style = fixture_style();
                        style.white_space = whitespace;
                        if spaced {
                            style.word_spacing = CssLength::Px(3.25);
                            style.letter_spacing = CssLength::Px(-0.5);
                            style.font_stretch = 125.0;
                            style.font_style = FontStyle::Italic;
                            style.rare_mut().font_variation_settings = vec![("wght".into(), 700.0)];
                        }
                        let runs = [run(text, style)];
                        let mut seed = LayoutLine { text_length: text.len(), extra_space_per_word: 1.5, ..Default::default() };
                        resolve_bidi_line(text, &mut seed, Direction::LTR, UnicodeBidi::Normal);
                        parity(&mut fonts, text, &runs, &seed, scale);
                    }
                }
            }
        }
        assert!(INLINE_SHAPE_WORK.with(|work| work.get()[1]) > 0);
    }

    #[test]
    fn duplicate_measurements_and_carets_share_real_shaping_work() {
        let mut fonts = cache_test_font_system(false);
        let text = "Repeated SAP label";
        let runs = [run(text, fixture_style())];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        let width = measure_text_width_fs_attrs(&mut fonts, text, 20.0, Weight::NORMAL,
            CTextStyle::Normal, 1.0, &runs[0].style.font_family, Stretch::Normal);
        assert_eq!(INLINE_SHAPE_WORK.with(|work| work.get()[0]), 1);
        let mut first = seed.clone();
        for _ in 0..32 {
            let mut line = seed.clone();
            fill_char_x_for_line(&mut fonts, text, &runs, &mut line, 1.0, 16.0);
            first = line;
        }
        assert_eq!(INLINE_SHAPE_WORK.with(|work| work.get()), [1, 32]);
        let before = INLINE_SHAPE_WORK.with(|work| work.get()[0]);
        {
            let _baseline = Baseline::enter();
            for _ in 0..32 {
                let mut reference = seed.clone();
                fill_char_x_for_line(&mut fonts, text, &runs, &mut reference, 1.0, 16.0);
                assert_geometry(&first, &reference);
            }
        }
        assert_eq!(INLINE_SHAPE_WORK.with(|work| work.get()[0]) - before, 32);
        {
            let _baseline = Baseline::enter();
            let expected_width = measure_text_width_fs_attrs(&mut fonts, text, 20.0,
                Weight::NORMAL, CTextStyle::Normal, 1.0, &runs[0].style.font_family, Stretch::Normal);
            assert_eq!(width.to_bits(), expected_width.to_bits());
        }
    }

    #[test]
    fn cached_measurements_match_baseline_attributes_and_separators() {
        let mut fonts = cache_test_font_system(false);
        reset();
        for text in ["office ffi", " ", "\t\t", "  words  ", "\u{2003}words\u{2003}", "\u{05d0}\u{05d1} abc"] {
            for scale in [0.75, 1.0, 2.0] {
                for (weight, style, stretch) in [
                    (Weight::NORMAL, CTextStyle::Normal, Stretch::Normal),
                    (Weight::BOLD, CTextStyle::Italic, Stretch::Condensed),
                    (Weight::NORMAL, CTextStyle::Oblique, Stretch::Expanded),
                ] {
                    let expected = {
                        let _baseline = Baseline::enter();
                        measure_text_width_fs_attrs(&mut fonts, text, 20.0, weight, style,
                            scale, "Rune Cache Fixture, serif", stretch)
                    };
                    for _ in 0..2 {
                        let actual = measure_text_width_fs_attrs(&mut fonts, text, 20.0,
                            weight, style, scale, "Rune Cache Fixture, serif", stretch);
                        assert_eq!(actual.to_bits(), expected.to_bits());
                    }
                }
            }
        }
    }

    #[test]
    fn cached_geometry_rechecks_sources_locale_generics_and_revision() {
        let mut fonts = cache_test_font_system(false);
        let text = "WWii 123";
        let runs = [run(text, fixture_style())];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        parity(&mut fonts, text, &runs, &seed, 1.0);
        for mutation in 0..4 {
            let before = INLINE_SHAPE_WORK.with(|work| work.get()[0]);
            match mutation {
                0 => { let faces = fonts.db().len(); fonts = cache_test_font_system(true); assert_eq!(fonts.db().len(), faces); }
                1 => { fonts = cosmic_text::FontSystem::new_with_locale_and_db("ar".into(), fonts.db().clone()); }
                2 => { fonts.db_mut().set_serif_family("Rune Cache Fixture"); }
                _ => reset_font_family_caches(),
            }
            parity(&mut fonts, text, &runs, &seed, 1.0);
            assert!(INLINE_SHAPE_WORK.with(|work| work.get()[0]) >= before + 2,
                "baseline and fresh cached shape must both run after mutation {mutation}");
        }
    }

    #[test]
    fn cached_carets_remap_different_offsets_and_run_boundaries() {
        let mut fonts = cache_test_font_system(false);
        reset();
        for prefix in ["", "unused prefix "] {
            let text = format!("{prefix}one  two");
            let start = prefix.len();
            let mut first = run(&text, fixture_style());
            first.text_offset = start;
            first.length = 4;
            let mut second = first.clone();
            second.text_offset = start + 4;
            second.length = 4;
            second.style.white_space = WhiteSpace::Pre;
            second.style.letter_spacing = CssLength::Px(0.75);
            let seed = LayoutLine { text_start: start, text_length: 8, y: 100_000.0, ..Default::default() };
            parity(&mut fonts, &text, &[first, second], &seed, 2.0);
        }
    }

    #[test]
    fn shape_cache_admission_is_bounded() {
        let mut fonts = cache_test_font_system(false);
        let scope = inline_shaping_scope(&fonts);
        let attrs = Attrs::new().family(Family::Name("Rune Cache Fixture"));
        let metrics = Metrics::new(20.0, 24.0);
        reset();
        INLINE_SHAPES.with(|cell| {
            let mut cache = cell.borrow_mut();
            cache.scope = Some(scope);
            for index in 0..2048 {
                cache.entries.insert(InlineShapeKey { text: format!("seed-{index}"), family: String::new(),
                    attrs: cosmic_text::AttrsOwned::new(&attrs), metrics: [20.0_f32.to_bits(), 24.0_f32.to_bits()],
                    synthesis: webcanvas::fonts::FontSynthesis::default() },
                    std::rc::Rc::new(Vec::new()));
            }
        });
        cached_inline_shape(&mut fonts, scope, "admitted", "Rune Cache Fixture", &attrs, metrics);
        INLINE_SHAPES.with(|cell| {
            let cache = cell.borrow();
            assert_eq!(cache.entries.len(), 1);
            assert!(cache.bytes > 0 && cache.bytes <= 8 * 1024 * 1024);
        });
        INLINE_SHAPES.with(|cell| cell.borrow_mut().bytes = 8 * 1024 * 1024);
        cached_inline_shape(&mut fonts, scope, "byte pressure", "Rune Cache Fixture", &attrs, metrics);
        INLINE_SHAPES.with(|cell| assert_eq!(cell.borrow().entries.len(), 1));
        let oversized = "a".repeat(16 * 1024 + 1);
        cached_inline_shape(&mut fonts, scope, &oversized, "Rune Cache Fixture", &attrs, metrics);
        INLINE_SHAPES.with(|cell| assert_eq!(cell.borrow().entries.len(), 1));
    }

    #[test]
    fn face_feature_changes_refresh_shared_shaping_and_explicit_requests_override_defaults() {
        let mut fonts = cache_test_font_system(false);
        let family = "Rune Cache Fixture";
        let attrs = Attrs::new().family(Family::Name(family));
        let metrics = Metrics::new(40.0, 48.0);
        let scope = inline_shaping_scope(&fonts);
        let baseline = cached_inline_shape(&mut fonts, scope,
            "office AV", family, &attrs, metrics);
        let signature = |runs: &[InlineShapedRun]| runs.iter().flat_map(|run| run.glyphs.iter())
            .map(|glyph| (glyph.glyph_id, glyph.x.to_bits(), glyph.w.to_bits())).collect::<Vec<_>>();
        let id = fonts.db().faces().next().unwrap().id;
        let declaration = crate::css::FontFaceDecl { family: family.into(),
            feature_settings: Some("'liga' 0, 'kern' 0".into()), ..Default::default() };
        crate::fonts::record_css_face(&mut fonts, id, &declaration);
        let scope = inline_shaping_scope(&fonts);
        let disabled = cached_inline_shape(&mut fonts, scope, "office AV", family, &attrs, metrics);
        assert_ne!(signature(&baseline), signature(&disabled), "fixture must discriminate feature changes");
        let repeated = cached_inline_shape(&mut fonts, scope, "office AV", family, &attrs, metrics);
        assert!(std::rc::Rc::ptr_eq(&disabled, &repeated));
        let spans = css_font_spans(&mut fonts, "office AV", family, &attrs);
        assert!(!spans.is_empty());
        assert!(spans.iter().all(|(_, span)| span.font_features.features.len() == 2));
        let mut requested = cosmic_text::FontFeatures::new();
        requested.enable(cosmic_text::FeatureTag::KERNING)
            .enable(cosmic_text::FeatureTag::STANDARD_LIGATURES);
        let override_attrs = attrs.clone().font_features(requested);
        let scope = inline_shaping_scope(&fonts);
        let overridden = cached_inline_shape(&mut fonts, scope, "office AV", family, &override_attrs, metrics);
        assert_eq!(signature(&baseline), signature(&overridden));
        let declaration = crate::css::FontFaceDecl { family: family.into(),
            feature_settings: Some("normal".into()), ..Default::default() };
        crate::fonts::record_css_face(&mut fonts, id, &declaration);
        let scope = inline_shaping_scope(&fonts);
        let restored = cached_inline_shape(&mut fonts, scope, "office AV", family, &attrs, metrics);
        assert_eq!(signature(&baseline), signature(&restored));
    }

    fn assert_results_cleared() {
        INLINE_SHAPES.with(|cell| {
            let cache = cell.borrow();
            assert!(cache.entries.is_empty());
            assert_eq!(cache.bytes, 0);
            assert!(cache.scope.is_none());
        });
        MEASURED_TEXT_WIDTHS.with(|cell| {
            let cache = cell.borrow();
            assert!(cache.1.is_empty());
            assert!(cache.0.is_none());
        });
    }

    #[test]
    fn pass_snapshot_scans_once_and_observes_cheap_revisions() {
        let mut fonts = cache_test_font_system(false);
        let text = "Repeated SAP label";
        let runs = [run(text, fixture_style())];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            let before = inline_shaping_scope(&fonts);
            for _ in 0..32 {
                measure_text_width_fs_attrs(&mut fonts, text, 20.0, Weight::NORMAL,
                    CTextStyle::Normal, 1.0, &runs[0].style.font_family, Stretch::Normal);
                parity(&mut fonts, text, &runs, &seed, 1.0);
            }
            reset_font_family_caches();
            let after = inline_shaping_scope(&fonts);
            assert_ne!(before.0, after.0);
            assert_eq!(before.1, after.1);
            assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 1);
        }
        assert!(INLINE_SHAPING_PASS.with(|pass| pass.get()).is_none());
        let _next = begin_inline_shaping_pass(&fonts);
        assert_results_cleared();
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 2);
    }

    #[test]
    fn pass_snapshot_matches_only_its_font_system_pointer() {
        let fonts = cache_test_font_system(false);
        let other = cache_test_font_system(true);
        reset();
        let _pass = begin_inline_shaping_pass(&fonts);
        let before = inline_shaping_scope(&fonts);
        inline_shaping_scope(&other);
        let after = inline_shaping_scope(&fonts);
        assert_eq!(before.1, after.1);
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 2);
    }

    #[test]
    fn nested_pass_discards_outer_snapshot_without_restoring_it() {
        let mut fonts = cache_test_font_system(false);
        let other = cache_test_font_system(true);
        let text = "WWii 123";
        let runs = [run(text, fixture_style())];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        let outer = begin_inline_shaping_pass(&fonts);
        parity(&mut fonts, text, &runs, &seed, 1.0);
        {
            let _inner = begin_inline_shaping_pass(&other);
            assert_results_cleared();
            // The outer owner is suspended, so replacement cannot reuse its snapshot.
            fonts = cache_test_font_system(true);
        }
        assert!(INLINE_SHAPING_PASS.with(|pass| pass.get()).is_none());
        assert_results_cleared();
        let before = INLINE_RESOURCE_SCANS.with(|scans| scans.get());
        parity(&mut fonts, text, &runs, &seed, 1.0);
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), before + 3);
        drop(outer);
        assert!(INLINE_SHAPING_PASS.with(|pass| pass.get()).is_none());
    }

    #[test]
    fn pass_snapshot_and_admitted_results_clear_on_unwind() {
        let mut fonts = cache_test_font_system(false);
        reset();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _pass = begin_inline_shaping_pass(&fonts);
            measure_text_width_fs_attrs(&mut fonts, "unwind label", 20.0, Weight::NORMAL,
                CTextStyle::Normal, 1.0, "Rune Cache Fixture", Stretch::Normal);
            panic!("test pass unwind");
        }));
        assert!(result.is_err());
        assert!(INLINE_SHAPING_PASS.with(|pass| pass.get()).is_none());
        assert_results_cleared();
        let before = INLINE_RESOURCE_SCANS.with(|scans| scans.get());
        inline_shaping_scope(&fonts);
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), before + 1);
    }

    #[test]
    fn next_pass_rechecks_same_count_replacement_and_standalone_calls_scan() {
        let mut fonts = cache_test_font_system(false);
        let text = "WWii 123";
        let runs = [run(text, fixture_style())];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        let previous;
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            previous = inline_shaping_scope(&fonts).1;
            parity(&mut fonts, text, &runs, &seed, 1.0);
        }
        INLINE_SHAPES.with(|cache| assert!(!cache.borrow().entries.is_empty()));
        let count = fonts.db().len();
        fonts = cache_test_font_system(true);
        assert_eq!(fonts.db().len(), count);
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            assert_ne!(inline_shaping_scope(&fonts).1, previous);
            assert_results_cleared();
            parity(&mut fonts, text, &runs, &seed, 1.0);
        }
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 2);
        INLINE_SHAPES.with(|cache| assert!(!cache.borrow().entries.is_empty()));
        let before = INLINE_RESOURCE_SCANS.with(|scans| scans.get());
        parity(&mut fonts, text, &runs, &seed, 1.0);
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), before + 3);
    }

    #[test]
    fn lazily_promoted_file_results_are_rejected_before_next_pass_reuse() {
        let mut database = fontdb::Database::new();
        database.load_font_file(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../webcanvas/assets/fonts/VeraMono.ttf")).unwrap();
        let family = database.faces().next().unwrap().families[0].0.clone();
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database);
        assert!(matches!(fonts.db().faces().next().unwrap().source, fontdb::Source::File(_)));
        let before = webcanvas::fonts::font_resource_signature(&fonts);
        let text = "file-backed office ffi";
        let mut style = fixture_style();
        style.font_family = family.clone();
        let runs = [run(text, style)];
        let seed = LayoutLine { text_length: text.len(), ..Default::default() };
        reset();
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            measure_text_width_fs_attrs(&mut fonts, text, 20.0, Weight::NORMAL,
                CTextStyle::Normal, 1.0, &family, Stretch::Normal);
            parity(&mut fonts, text, &runs, &seed, 1.0);
            assert_ne!(webcanvas::fonts::font_resource_signature(&fonts), before);
            assert_eq!(inline_shaping_scope(&fonts).1, before);
            assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 1);
        }
        {
            let _pass = begin_inline_shaping_pass(&fonts);
            assert_ne!(inline_shaping_scope(&fonts).1, before);
            assert_results_cleared();
            parity(&mut fonts, text, &runs, &seed, 1.0);
        }
        assert_eq!(INLINE_RESOURCE_SCANS.with(|scans| scans.get()), 2);
    }

    fn resize_fixture() -> WebCore {
        let mut node = WebCore::new("div");
        let mut style = fixture_style();
        style.display = Display::Block;
        style.overflow_wrap = OverflowWrap::Anywhere;
        node.style = std::sync::Arc::new(style);
        node.text = "office ffi a\u{301} abc \u{05d0}\u{05d1} \u{0627}\u{0644} x\u{00a0}y labels and words ".repeat(4);
        node
    }

    fn resize_lines(node: &WebCore, fonts: Option<&mut cosmic_text::FontSystem>, width: f32, scale: f32) -> Vec<LayoutLine> {
        let mut doc = crate::parse_html("");
        doc.root = node.clone();
        // Fresh engines/documents prevent local measured-width or old-line
        // reuse from concealing work in the cross-pass caches under test.
        let mut engine = LayoutEngine::new();
        engine.font_system = fonts.map(|fonts| fonts as *mut cosmic_text::FontSystem);
        engine.scale = scale;
        engine.viewport_h = 1000.0;
        engine.layout_geometry(&mut doc, width, 16.0);
        assert!(!doc.root.layout.line_cache.is_empty());
        doc.root.layout.line_cache.clone()
    }

    fn assert_lines(actual: &[LayoutLine], expected: &[LayoutLine]) {
        assert_eq!(actual.len(), expected.len());
        for (a, b) in actual.iter().zip(expected) {
            assert_eq!((a.text_start, a.text_length, a.has_clamped_continuation),
                (b.text_start, b.text_length, b.has_clamped_continuation));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset].map(f32::to_bits));
            assert_geometry(a, b);
        }
    }

    struct RunWindowBaseline(bool);

    impl RunWindowBaseline {
        fn enter(full_scan: bool) -> Self {
            Self(INLINE_RUN_WINDOW_BASELINE.with(|flag| flag.replace(full_scan)))
        }
    }

    impl Drop for RunWindowBaseline {
        fn drop(&mut self) {
            INLINE_RUN_WINDOW_BASELINE.with(|flag| flag.set(self.0));
        }
    }

    fn run_window_layout(
        node: &WebCore, fonts: &mut cosmic_text::FontSystem,
        width: f32, scale: f32, full_scan: bool,
    ) -> (WebCore, [usize; 4]) {
        let _baseline = RunWindowBaseline::enter(full_scan);
        INLINE_RUN_WINDOW_WORK.with(|work| work.set([0; 4]));
        let mut doc = crate::parse_html("");
        doc.root = node.clone();
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(fonts as *mut _);
        engine.scale = scale;
        engine.viewport_h = 1000.0;
        engine.layout_geometry(&mut doc, width, 16.0);
        (doc.root, INLINE_RUN_WINDOW_WORK.with(|work| work.get()))
    }

    fn assert_run_window_tree(actual: &WebCore, expected: &WebCore) {
        let mut pending = vec![(actual, expected)];
        while let Some((a, b)) = pending.pop() {
            assert_eq!((a.node_id, &a.tag, &a.text, a.children.len()),
                (b.node_id, &b.tag, &b.text, b.children.len()));
            for (ar, br) in [
                (a.layout.content_rect, b.layout.content_rect),
                (a.layout.padding_rect, b.layout.padding_rect),
                (a.layout.border_rect, b.layout.border_rect),
                (a.layout.margin_rect, b.layout.margin_rect),
            ] {
                assert_eq!([ar.x, ar.y, ar.w, ar.h].map(f32::to_bits),
                    [br.x, br.y, br.w, br.h].map(f32::to_bits), "node {}", a.node_id);
            }
            assert_eq!([a.layout.baseline, a.layout.scroll_width, a.layout.scroll_height]
                .map(f32::to_bits), [b.layout.baseline, b.layout.scroll_width, b.layout.scroll_height]
                .map(f32::to_bits));
            assert_eq!(a.layout.box_fragments, b.layout.box_fragments);
            assert_lines(&a.layout.line_cache, &b.layout.line_cache);
            assert_eq!(a.layout.inline_runs.len(), b.layout.inline_runs.len());
            for (ar, br) in a.layout.inline_runs.iter().zip(&b.layout.inline_runs) {
                assert_eq!((ar.text_offset, ar.length, &ar.path, &ar.style),
                    (br.text_offset, br.length, &br.path, &br.style));
            }
            pending.extend(a.children.iter().zip(&b.children));
        }
    }

    fn run_window_fixture(mode: usize, count: usize) -> WebCore {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut style = fixture_style();
        style.display = Display::Block;
        style.direction = if mode == 1 { Direction::RTL } else { Direction::LTR };
        style.before_content = if mode == 2 { "prefix ".into() } else { String::new() };
        style.after_content = if mode == 2 { " suffix".into() } else { String::new() };
        root.style = std::sync::Arc::new(style.clone());
        for index in 0..count {
            let mut child = WebCore::new("span");
            child.node_id = index as u32 + 2;
            let mut child_style = style.clone();
            child_style.display = Display::Inline;
            child_style.before_content.clear();
            child_style.after_content.clear();
            child_style.font_style = if index % 3 == 0 { FontStyle::Italic } else { FontStyle::Normal };
            child_style.letter_spacing = CssLength::Px(if mode == 2 { 0.25 } else { 0.0 });
            child_style.word_spacing = CssLength::Px(if mode == 2 { 0.75 } else { 0.0 });
            child_style.white_space = if mode == 2 && index % 2 == 0 {
                WhiteSpace::PreWrap
            } else { WhiteSpace::Normal };
            child.text = match mode {
                1 => if index % 2 == 0 { "abc " } else { "\u{05d0}\u{05d1} \u{0627}\u{0644} " },
                2 => "  ffi a\u{301}\t \nword ",
                _ => "word ",
            }.into();
            if mode == 2 && index % 7 == 0 {
                child_style.display = Display::InlineBlock;
                child_style.width = CssLength::Px(27.0);
                child_style.height = CssLength::Px(23.0);
                child.text = "box".into();
            }
            child.style = std::sync::Arc::new(child_style);
            root.children.push(child);
        }
        root
    }

    #[test]
    fn inline_run_window_matches_cold_geometry_resize_bidi_fonts_generated_and_atomic() {
        let mut fonts = cache_test_font_system(false);
        for mode in 0..3 {
            let mut node = run_window_fixture(mode, 32);
            for font_turn in 0..2 {
                if font_turn == 1 {
                    fonts.db_mut().set_serif_family("Rune Cache Fixture");
                    std::sync::Arc::make_mut(&mut node.style).font_size = CssLength::Px(23.0);
                    for child in &mut node.children {
                        let style = std::sync::Arc::make_mut(&mut child.style);
                        style.font_family = "Missing Run Window Fixture, serif".into();
                        style.font_size = CssLength::Px(23.0);
                    }
                }
                for scale in [1.0, 2.0] {
                    for width in [320.0, 96.0, 180.0, 64.0, 320.0] {
                        let (expected, _) = run_window_layout(&node, &mut fonts, width, scale, true);
                        let (actual, work) = run_window_layout(&node, &mut fonts, width, scale, false);
                        assert!(!actual.layout.line_cache.is_empty());
                        assert!(work[0] > 0 && work[1] > 0, "must exercise checked windows");
                        assert_run_window_tree(&actual, &expected);
                        if mode == 1 {
                            assert!(actual.layout.line_cache.iter().any(|line|
                                line.visual_segments.iter().any(|segment| segment.level & 1 != 0)),
                                "must exercise RTL visual segment lookup");
                        }
                        if mode == 2 {
                            assert!(actual.layout.inline_runs.iter().any(|run| run.path.is_empty()),
                                "must exercise generated content runs");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn inline_run_window_reduces_total_run_work_for_styled_ltr_and_bidi_paragraphs() {
        let mut fonts = cache_test_font_system(false);
        for mode in [0, 1] {
            let node = run_window_fixture(mode, 256);
            for scale in [1.0, 2.0] {
                let (expected, full) = run_window_layout(&node, &mut fonts, 96.0, scale, true);
                let (actual, bounded) = run_window_layout(&node, &mut fonts, 96.0, scale, false);
                assert_run_window_tree(&actual, &expected);
                assert!(actual.layout.line_cache.len() > 16);
                assert_eq!(full[0], 0);
                assert_eq!(bounded[0], actual.layout.inline_runs.len(), "one ordering pass only");
                assert!(full[2] >= actual.layout.inline_runs.len() * 16);
                assert!(bounded.iter().sum::<usize>() * 4 < full.iter().sum::<usize>(),
                    "including validation and binary searches: bounded={bounded:?}, full={full:?}, mode={mode}, DPR={scale}");
            }
        }
    }

    #[test]
    fn inline_run_window_preserves_zero_boundaries_following_whitespace_and_arbitrary_fallback() {
        let text = "aa  bb cc";
        let mut fonts = cache_test_font_system(false);
        let mut runs = Vec::new();
        for (offset, length, white_space) in [(0, 2, WhiteSpace::Normal),
            (4, 2, WhiteSpace::PreWrap), (6, 0, WhiteSpace::Normal), (7, 2, WhiteSpace::Normal)] {
            let mut style = fixture_style();
            style.white_space = white_space;
            runs.push(InlineRun { text_offset: offset, length, style, path: Vec::new(), metrics: None });
        }
        let ordered = OrderedInlineRuns::new(&runs).unwrap();
        assert_eq!(ordered.window(2, 4, true)[0].text_offset, 4);
        for (start, end) in [(0, 2), (2, 4), (4, 6), (6, 7), (7, 9)] {
            let expected = inline_text_modes(text, &runs, start, end);
            let actual = inline_text_modes(text, ordered.window(start, end, true), start, end);
            for (a, b) in actual.iter().zip(&expected) {
                assert_eq!(std::mem::discriminant(a), std::mem::discriminant(b));
            }
            let mut baseline = LayoutLine::default();
            baseline.text_start = start;
            baseline.text_length = end - start;
            let mut actual = baseline.clone();
            fill_char_x_for_line(&mut fonts, text, &runs, &mut baseline, 1.0, 16.0);
            fill_char_x_for_line_impl(&mut fonts, text, &runs, &mut actual, 1.0, 16.0, Some(&ordered));
            assert_geometry(&actual, &baseline);
        }
        let mut cases = vec![runs.iter().rev().cloned().collect::<Vec<_>>()];
        let mut overlapping = runs.clone();
        overlapping[1].text_offset = 1;
        cases.push(overlapping);
        let mut overflowing = runs.clone();
        overflowing[3].length = usize::MAX;
        assert!(OrderedInlineRuns::new(&overflowing).is_none());
        for runs in cases {
            assert!(OrderedInlineRuns::new(&runs).is_none());
            let mut expected = LayoutLine::default();
            expected.text_length = text.len();
            let mut actual = expected.clone();
            fill_char_x_for_line(&mut fonts, text, &runs, &mut expected, 1.0, 16.0);
            fill_char_x_for_line_impl(&mut fonts, text, &runs, &mut actual, 1.0, 16.0,
                OrderedInlineRuns::new(&runs).as_ref());
            assert_geometry(&actual, &expected);
        }
    }

    struct OwnerFingerprintBaseline(bool);

    impl OwnerFingerprintBaseline {
        fn enter(full_walks: bool) -> Self {
            Self(INLINE_OWNER_FINGERPRINT_BASELINE.with(|flag| flag.replace(full_walks)))
        }
    }

    impl Drop for OwnerFingerprintBaseline {
        fn drop(&mut self) {
            INLINE_OWNER_FINGERPRINT_BASELINE.with(|flag| flag.set(self.0));
        }
    }

    fn owner_fingerprint_fixture(depth: usize, branches: usize) -> WebCore {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut style = fixture_style();
        style.display = Display::Block;
        root.style = std::sync::Arc::new(style.clone());
        for branch in 0..branches {
            let mut leaf = WebCore::new("#text");
            leaf.node_id = (2 + branch * (depth + 1) + depth) as u32;
            leaf.text = if branch % 2 == 0 { "office ffi a\u{301} words ".repeat(4) }
                else { "abc \u{05d0}\u{05d1} \u{0627}\u{0644} labels ".repeat(4) };
            let mut leaf_style = style.clone();
            leaf_style.display = Display::Inline;
            leaf.style = std::sync::Arc::new(leaf_style);
            for level in (0..depth).rev() {
                let mut parent = WebCore::new("span");
                parent.node_id = (2 + branch * (depth + 1) + level) as u32;
                let mut parent_style = style.clone();
                parent_style.display = Display::Inline;
                parent_style.font_size = CssLength::Em(1.02);
                parent_style.vertical_align = match level % 5 {
                    1 => VerticalAlign::Super,
                    3 => VerticalAlign::Sub,
                    _ => VerticalAlign::Baseline,
                };
                parent.style = std::sync::Arc::new(parent_style);
                parent.children.push(leaf);
                leaf = parent;
            }
            root.children.push(leaf);
        }
        root
    }

    fn fingerprint_items(engine: &LayoutEngine, node: &WebCore) -> (Vec<InlineItem>, Vec<InlineRun>) {
        let mut items = Vec::new();
        let mut runs = Vec::new();
        collect_items_inner(engine, node, 20.0, 16.0, &mut items, &mut runs,
            &mut 0, None, false, &[], None, &mut false);
        (items, runs)
    }

    fn owner_fingerprint(
        engine: &LayoutEngine, node: &WebCore, items: &[InlineItem], runs: &[InlineRun],
        full_walks: bool, mut cache: InlineOwnerMetricsCache,
    ) -> (u64, InlineOwnerMetricsCache, [usize; 2]) {
        let _baseline = OwnerFingerprintBaseline::enter(full_walks);
        INLINE_OWNER_FINGERPRINT_WORK.with(|work| work.set([0; 2]));
        let key = inline_inputs_fingerprint(engine, node, items, runs, 20.0, 16.0, &mut cache);
        (key, cache, INLINE_OWNER_FINGERPRINT_WORK.with(|work| work.get()))
    }

    fn assert_owner_metric_caches(actual: &InlineOwnerMetricsCache, expected: &InlineOwnerMetricsCache) {
        assert_eq!(actual.len(), expected.len());
        let bits = |metrics: &Option<InlineOwnerMetrics>| metrics.map(|m|
            [m.ascent, m.descent, m.baseline_offset, m.line_ascent, m.line_descent].map(f32::to_bits));
        for (path, expected) in expected {
            assert_eq!(bits(actual.get(path).expect("same cached path")), bits(expected), "{path:?}");
        }
    }

    #[test]
    fn inline_owner_fingerprint_preserves_exact_hash_metrics_and_arbitrary_path_observations() {
        let mut fonts = cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts as *mut _);
        let mut node = owner_fingerprint_fixture(6, 3);
        let (mut items, runs) = fingerprint_items(&engine, &node);
        let seed = items.iter().find(|item| matches!(item.kind, InlineItemKind::Text { text_len, .. }
            if text_len > 0)).unwrap().clone();
        for path in [vec![99], vec![0, 99, 0], Vec::new(), vec![1, 0], vec![0]] {
            let mut item = seed.clone();
            if let InlineItemKind::Text { path: target, .. } = &mut item.kind { *target = path; }
            items.push(item);
        }
        for font_turn in 0..2 {
            if font_turn == 1 {
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                std::sync::Arc::make_mut(&mut node.children[1].style).font_family =
                    "Missing Owner Fingerprint Fixture, serif".into();
            }
            for reversed in [false, true] {
                let mut ordered = items.clone();
                if reversed { ordered.reverse(); }
                for seeded in [false, true] {
                    let mut seed_cache = InlineOwnerMetricsCache::new();
                    if seeded {
                        cached_inline_owner_metrics(&engine, &node, &[0], 20.0, 16.0, &mut seed_cache);
                    }
                    let (expected, old_cache, _) = owner_fingerprint(&engine, &node, &ordered, &runs,
                        true, seed_cache.clone());
                    let (actual, new_cache, _) = owner_fingerprint(&engine, &node, &ordered, &runs,
                        false, seed_cache);
                    assert_ne!(expected, 0, "must compare real hash values, not disabled reuse");
                    assert_eq!(actual, expected);
                    assert_owner_metric_caches(&new_cache, &old_cache);
                    assert!(new_cache.get(&vec![99]).unwrap().is_none());
                    assert!(new_cache.get(&vec![0, 99, 0]).unwrap().is_none());
                }
            }
        }
    }

    #[test]
    fn inline_owner_fingerprint_reduces_path_edges_and_probes_for_nested_branching_items() {
        let engine = LayoutEngine::new();
        for branches in [1, 4] {
            let node = owner_fingerprint_fixture(24, branches);
            let (items, runs) = fingerprint_items(&engine, &node);
            let (expected, old_cache, old_work) = owner_fingerprint(&engine, &node, &items, &runs,
                true, InlineOwnerMetricsCache::new());
            let (actual, new_cache, work) = owner_fingerprint(&engine, &node, &items, &runs,
                false, InlineOwnerMetricsCache::new());
            assert_eq!(actual, expected);
            assert_ne!(actual, 0);
            assert_owner_metric_caches(&new_cache, &old_cache);
            assert!(old_work[0] > 500 && old_work[1] > 500);
            assert!(work[0] * 8 < old_work[0], "edges: {work:?} versus {old_work:?}");
            assert!(work[1] * 8 < old_work[1], "probes: {work:?} versus {old_work:?}");
        }
    }

    #[test]
    fn inline_owner_fingerprint_matches_cold_layout_relative_generated_atomic_shadow_and_fonts() {
        let mut fonts = cache_test_font_system(false);
        for context in 0..4 {
            let mut node = owner_fingerprint_fixture(5, 3);
            match context {
                1 => {
                    let style = std::sync::Arc::make_mut(&mut node.children[0].style);
                    style.position = Position::Relative;
                    style.left = CssLength::Px(3.0);
                    style.top = CssLength::Px(-2.0);
                }
                2 => {
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.before_content = "prefix ".into();
                    style.after_content = " suffix".into();
                    let mut atomic = WebCore::new("span");
                    atomic.node_id = 10000;
                    atomic.text = "box".into();
                    let mut style = fixture_style();
                    style.display = Display::InlineBlock;
                    style.width = CssLength::Px(29.0);
                    style.height = CssLength::Px(23.0);
                    atomic.style = std::sync::Arc::new(style);
                    node.children.push(atomic);
                }
                3 => {
                    let host = &mut node.children[1];
                    let children = std::mem::take(&mut host.children);
                    host.attach_shadow(ShadowMode::Open, "");
                    host.shadow_root.as_mut().unwrap().children = children;
                    let mut ignored = WebCore::new("#text");
                    ignored.text = "ignored light DOM".into();
                    host.children.push(ignored);
                }
                _ => {}
            }
            for font_turn in 0..2 {
                if font_turn == 1 {
                    let before = font_cache_scope(&fonts);
                    fonts.db_mut().set_serif_family("Rune Cache Fixture");
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    // Explicitly change the canonical font revision even if a
                    // previous fixture already installed the same generic map.
                    clear_font_family_caches();
                    assert_ne!(font_cache_scope(&fonts), before);
                    std::sync::Arc::make_mut(&mut node.children[0].style).font_family =
                        "Missing Owner Fingerprint Fixture, serif".into();
                }
                for scale in [1.0, 2.0] {
                    for width in [240.0, 80.0, 160.0] {
                        let expected = {
                            let _baseline = OwnerFingerprintBaseline::enter(true);
                            run_window_layout(&node, &mut fonts, width, scale, false).0
                        };
                        let actual = run_window_layout(&node, &mut fonts, width, scale, false).0;
                        assert_run_window_tree(&actual, &expected);
                        assert!(actual.layout.line_cache.iter().any(|line| !line.char_x.is_empty()));
                        let mut pending = vec![(&actual, &expected)];
                        while let Some((a, b)) = pending.pop() {
                            assert_eq!(a.layout.inline_input_key, b.layout.inline_input_key,
                                "context={context} font_turn={font_turn} DPR={scale} width={width} id={}", a.node_id);
                            pending.extend(a.children.iter().zip(&b.children));
                            assert_eq!(a.shadow_root.is_some(), b.shadow_root.is_some());
                            if let (Some(a), Some(b)) = (&a.shadow_root, &b.shadow_root) {
                                assert_eq!(a.children.len(), b.children.len());
                                for (a, b) in a.children.iter().zip(&b.children) {
                                    assert_run_window_tree(a, b);
                                    pending.push((a, b));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    struct ContentsPreparationBaseline(bool, bool);

    impl ContentsPreparationBaseline {
        fn enter(repeat: bool) -> Self {
            Self(CONTENTS_PREPARATION_BASELINE.with(|flag| flag.replace(repeat)),
                CONTENTS_PREPARATION_RECORD.with(|flag| flag.replace(true)))
        }
    }

    impl Drop for ContentsPreparationBaseline {
        fn drop(&mut self) {
            CONTENTS_PREPARATION_BASELINE.with(|flag| flag.set(self.0));
            CONTENTS_PREPARATION_RECORD.with(|flag| flag.set(self.1));
        }
    }

    fn contents_fixture(kind: usize, definite_height: bool, shadow: bool) -> WebCore {
        let mut style = fixture_style();
        style.display = Display::Block;
        if definite_height { style.height = CssLength::Px(140.0); }
        let mut root = WebCore::new("div");
        root.node_id = 1;
        root.style = std::sync::Arc::new(style.clone());
        let mut atomic = WebCore::new(if kind == 5 { "input" } else { "div" });
        atomic.node_id = 4;
        atomic.text = if kind == 5 { String::new() } else { "atomic words".into() };
        let mut atomic_style = fixture_style();
        atomic_style.display = match kind {
            1 => Display::InlineFlex,
            2 => Display::InlineGrid,
            4 => Display::Block,
            5 => Display::Inline,
            _ => Display::InlineBlock,
        };
        if kind == 4 { atomic_style.float = Float::Left; }
        atomic.style = std::sync::Arc::new(atomic_style);
        if kind == 3 {
            atomic.text.clear();
            let mut table = WebCore::new("table");
            table.node_id = 5;
            let mut table_style = fixture_style();
            table_style.display = Display::Table;
            table_style.width = CssLength::Percent(100.0);
            table.style = std::sync::Arc::new(table_style);
            let mut row = WebCore::new("tr");
            row.node_id = 6;
            let mut row_style = fixture_style();
            row_style.display = Display::TableRow;
            row.style = std::sync::Arc::new(row_style);
            let mut cell = WebCore::new("td");
            cell.node_id = 7;
            cell.text = "table words".into();
            let mut cell_style = fixture_style();
            cell_style.display = Display::TableCell;
            cell.style = std::sync::Arc::new(cell_style);
            row.children.push(cell);
            table.children.push(row);
            atomic.children.push(table);
        }
        let mut nested = WebCore::new("span");
        nested.node_id = 3;
        let mut nested_style = fixture_style();
        nested_style.display = Display::Contents;
        nested_style.font_size = CssLength::Em(0.8);
        nested.style = std::sync::Arc::new(nested_style);
        nested.children.push(atomic);
        let mut contents = WebCore::new("span");
        contents.node_id = 2;
        let mut contents_style = fixture_style();
        contents_style.display = Display::Contents;
        contents_style.font_size = CssLength::Em(1.25);
        contents.style = std::sync::Arc::new(contents_style);
        if shadow {
            contents.attach_shadow(ShadowMode::Open, "");
            contents.shadow_root.as_mut().unwrap().children.push(nested);
            let mut ignored = WebCore::new("#text");
            ignored.text = "ignored light content".into();
            contents.children.push(ignored);
        } else { contents.children.push(nested); }
        root.children.push(contents);
        root
    }

    struct ContentsProbe(std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>>);

    impl ContentsProbe {
        fn observe(&self, node: &WebCore, width: f32) -> (f32, f32) {
            let mut calls = self.0.lock().unwrap();
            calls.push((node.node_id, width.to_bits()));
            (60.0 + (calls.len() % 2) as f32 * 5.0, 18.0)
        }
    }

    impl crate::types::Component for ContentsProbe {
        fn measure(&self, node: &WebCore, width: f32) -> (f32, f32) {
            self.observe(node, width)
        }

        fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
            _: f32, _: f32, _: f32, _: f32, _: f32) {}
    }

    fn contents_layout(
        node: &WebCore, fonts: &mut cosmic_text::FontSystem, scale: f32,
        repeat: bool, callback: usize,
    ) -> (WebCore, [usize; 2], usize, Vec<(u32, [u32; 3], Option<u32>)>, Vec<(u32, u32)>) {
        let _baseline = ContentsPreparationBaseline::enter(repeat);
        CONTENTS_PREPARATION_WORK.with(|work| work.set([0; 2]));
        CONTENTS_PREPARATION_INPUTS.with(|inputs| inputs.borrow_mut().clear());
        let mut doc = crate::parse_html("");
        doc.root = node.clone();
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(fonts as *mut _);
        engine.scale = scale;
        engine.viewport_h = 1000.0;
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        if callback == 1 {
            let probe = ContentsProbe(calls.clone());
            engine.component_registry.register("contents-probe",
                std::sync::Arc::new(move |node, width| probe.observe(node, width)),
                std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        } else if callback == 2 {
            engine.component_registry.register_component("contents-probe", ContentsProbe(calls.clone()));
        }
        engine.layout_geometry(&mut doc, 240.0, 16.0);
        let sequence = calls.lock().unwrap().clone();
        (doc.root, CONTENTS_PREPARATION_WORK.with(|work| work.get()),
            engine.layout_call_count(), CONTENTS_PREPARATION_INPUTS.with(|inputs| inputs.borrow().clone()), sequence)
    }

    #[test]
    fn contents_preparation_once_matches_original_atomic_tables_floats_shadow_fonts_and_height() {
        let mut fonts = cache_test_font_system(false);
        for font_turn in 0..2 {
            if font_turn == 1 {
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                clear_font_family_caches();
            }
            for kind in 0..6 {
                for height in [false, true] {
                    for shadow in [false, true] {
                        let node = contents_fixture(kind, height, shadow);
                        for scale in [1.0, 2.0] {
                            let (expected, _, _, old_inputs, _) = contents_layout(&node, &mut fonts, scale, true, 0);
                            let (actual, _, _, inputs, _) = contents_layout(&node, &mut fonts, scale, false, 0);
                            assert_run_window_tree(&actual, &expected);
                            let mut pending = vec![(&actual, &expected)];
                            while let Some((a, b)) = pending.pop() {
                                pending.extend(a.children.iter().zip(&b.children));
                                if let (Some(a), Some(b)) = (&a.shadow_root, &b.shadow_root) {
                                    assert_eq!(a.children.len(), b.children.len());
                                    for (a, b) in a.children.iter().zip(&b.children) {
                                        assert_run_window_tree(a, b);
                                        pending.push((a, b));
                                    }
                                }
                            }
                            for id in [2, 3] {
                                let repeated: Vec<_> = old_inputs.iter().filter(|input| input.0 == id).collect();
                                let once: Vec<_> = inputs.iter().filter(|input| input.0 == id).collect();
                                assert_eq!(repeated.len(), 2, "old pass must really repeat wrapper {id}");
                                assert_eq!(once.len(), 1);
                                assert!(repeated.iter().all(|input| *input == once[0]),
                                    "exact width/font/root-font/height inputs, id={id}: {repeated:?} vs {once:?}");
                                assert_eq!(once[0].1[1], if id == 2 { 25.0_f32 } else { 20.0_f32 }.to_bits());
                                assert_eq!(once[0].2.is_some(), height);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn contents_preparation_once_reduces_layout_intrinsic_queries_and_child_visits() {
        let mut fonts = cache_test_font_system(false);
        for kind in [0, 1, 2, 4] {
            let node = contents_fixture(kind, false, false);
            let (expected, full, old_layouts, _, _) = contents_layout(&node, &mut fonts, 1.0, true, 0);
            let (actual, work, layouts, _, _) = contents_layout(&node, &mut fonts, 1.0, false, 0);
            assert_run_window_tree(&actual, &expected);
            assert!(work[0] < full[0], "child visits {work:?} vs {full:?}, kind={kind}");
            assert!(full[1] > 0 && work[1] < full[1], "intrinsic queries {work:?} vs {full:?}, kind={kind}");
            assert!(layouts < old_layouts, "layout calls {layouts} vs {old_layouts}, kind={kind}");
        }
    }

    #[test]
    fn contents_preparation_once_preserves_callback_order_and_skipped_wrapper_fallbacks() {
        let mut fonts = cache_test_font_system(false);
        for callback in [1, 2] {
            let mut node = contents_fixture(0, true, false);
            let mut sibling = WebCore::new("contents-probe");
            sibling.node_id = 10;
            let mut style = fixture_style();
            style.display = Display::InlineBlock;
            sibling.style = std::sync::Arc::new(style);
            node.children.insert(0, sibling);
            node.children[1].children[0].children[0].tag = "contents-probe".into();
            for scale in [1.0, 2.0] {
                let (expected, old_work, old_layouts, old_inputs, old_calls) = contents_layout(&node,
                    &mut fonts, scale, true, callback);
                let (actual, work, layouts, inputs, calls) = contents_layout(&node,
                    &mut fonts, scale, false, callback);
                assert!(!calls.is_empty(), "must observe real host measurements");
                assert_eq!((work, layouts, &inputs, &calls), (old_work, old_layouts, &old_inputs, &old_calls));
                assert_run_window_tree(&actual, &expected);
            }
        }
        for exclusion in 0..3 {
            let mut node = contents_fixture(0, false, false);
            let wrapper = &mut node.children[0];
            // Isolate the excluded wrapper: independently eligible nested
            // Contents wrappers are covered by the admission tests above.
            let mut nested = wrapper.children.remove(0);
            wrapper.children.push(nested.children.remove(0));
            match exclusion {
                0 => std::sync::Arc::make_mut(&mut wrapper.style).position = Position::Absolute,
                1 => std::sync::Arc::make_mut(&mut wrapper.style).float = Float::Left,
                _ => wrapper.tag = "input".into(),
            }
            let (expected, old_work, old_layouts, old_inputs, _) = contents_layout(&node, &mut fonts, 1.0, true, 0);
            let (actual, work, layouts, inputs, _) = contents_layout(&node, &mut fonts, 1.0, false, 0);
            assert_eq!((work, layouts, inputs), (old_work, old_layouts, old_inputs));
            assert_run_window_tree(&actual, &expected);
        }
    }

    #[test]
    fn width_only_resize_reuses_shapes_with_exact_lines_carets_and_bidi() {
        let widths = [320.0, 96.0, 180.0, 64.0, 320.0];
        for fallback in [false, true] {
            let mut fonts = cache_test_font_system(false);
            if fallback {
                // Advanced shaping needs a default face, even for missing glyphs.
                // Exercise CSS fallback without depending on installed host fonts.
                let database = fonts.db_mut();
                database.set_serif_family("Rune Cache Fixture");
                database.set_sans_serif_family("Rune Cache Fixture");
                database.set_monospace_family("Rune Cache Fixture");
                database.set_cursive_family("Rune Cache Fixture");
                database.set_fantasy_family("Rune Cache Fixture");
            }
            for scale in [1.0, 2.0] {
                let mut node = resize_fixture();
                if fallback {
                    std::sync::Arc::make_mut(&mut node.style).font_family = "Missing Resize Fixture, serif".into();
                    assert!(matches!(resolve_css_family(&fonts, &node.style.font_family),
                        ResolvedFamily::Generic("serif")));
                }
                reset();
                let expected: Vec<_> = {
                    let _baseline = Baseline::enter();
                    widths.iter().map(|&width| resize_lines(&node, Some(&mut fonts), width, scale)).collect()
                };
                let cold_work = INLINE_SHAPE_WORK.with(|work| work.get()[0]);
                assert!(cold_work > 0);
                reset();
                for (width, lines) in widths.iter().zip(&expected) {
                    assert_lines(&resize_lines(&node, Some(&mut fonts), *width, scale), lines);
                }
                let warm_work = INLINE_SHAPE_WORK.with(|work| work.get()[0]);
                assert!(warm_work < cold_work, "width-independent measurements must survive resize");
                for (width, lines) in widths.iter().zip(&expected) {
                    assert_lines(&resize_lines(&node, Some(&mut fonts), *width, scale), lines);
                }
                let mut doc = crate::parse_html("");
                doc.root = node.clone();
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut fonts);
                engine.scale = scale;
                engine.viewport_h = 1000.0;
                for (width, lines) in widths.iter().zip(&expected) {
                    doc.root.layout.layout_dirty = true;
                    engine.layout_geometry(&mut doc, *width, 16.0);
                    assert_lines(&doc.root.layout.line_cache, lines);
                }
                assert_eq!(INLINE_SHAPE_WORK.with(|work| work.get()[0]), warm_work,
                    "revisiting widths must need no new CPU shaping (fallback={fallback}, scale={scale})");
            }
        }
        // No font system uses the ordinary scalar fallback on every platform.
        let node = resize_fixture();
        for scale in [1.0, 2.0] {
            for width in widths {
                let expected = resize_lines(&node, None, width, scale);
                assert_lines(&resize_lines(&node, None, width, scale), &expected);
            }
        }
    }

    #[test]
    fn resize_rechecks_font_stream_style_text_and_same_owner_reset() {
        let _restore = capture_font_metric_environment().install();
        let mut fonts = cache_test_font_system(false);
        let mut node = resize_fixture();
        reset();
        resize_lines(&node, Some(&mut fonts), 180.0, 1.0);
        for mutation in 0..8 {
            match mutation {
                0 => node.text.push_str(" added text"),
                1 => std::sync::Arc::make_mut(&mut node.style).font_size = CssLength::Px(23.0),
                2 => reset_font_family_caches(),
                3 => fonts.db_mut().set_serif_family("Rune Cache Fixture"),
                4 => {
                    let count = fonts.db().len();
                    fonts = cache_test_font_system(true);
                    assert_eq!(fonts.db().len(), count);
                }
                5 => {
                    let mut face = cache_test_font_system(false).db().faces().next().unwrap().clone();
                    face.id = fontdb::ID::dummy();
                    face.families = vec![("Streamed Fixture".into(), fontdb::Language::English_UnitedStates)];
                    fonts.db_mut().push_face_info(face);
                    std::sync::Arc::make_mut(&mut node.style).font_family = "Streamed Fixture, serif".into();
                }
                6 => set_font_metric_override("Streamed Fixture", FontMetricOverride {
                    size_adjust: Some(1.25), ..Default::default()
                }),
                _ => clear_font_family_caches(),
            }
            let before = INLINE_SHAPE_WORK.with(|work| work.get()[0]);
            let actual = resize_lines(&node, Some(&mut fonts), 96.0, 1.0);
            assert!(INLINE_SHAPE_WORK.with(|work| work.get()[0]) > before,
                "mutation {mutation} must not reuse stale shaping");
            let expected = {
                let _baseline = Baseline::enter();
                resize_lines(&node, Some(&mut fonts), 96.0, 1.0)
            };
            assert_lines(&actual, &expected);
        }
    }

struct CaretScratchScope(bool, bool, [usize; 3], Vec<(String, Vec<usize>)>);
impl CaretScratchScope {
    fn enter(baseline: bool, record: bool) -> Self {
        Self(CARET_SCRATCH_BASELINE.replace(baseline), CARET_SCRATCH_RECORDING.replace(record),
            CARET_SCRATCH_WORK.replace([0; 3]),
            CARET_SCRATCH_SEGMENTS.with(|segments| segments.replace(Vec::new())))
    }
}
impl Drop for CaretScratchScope {
    fn drop(&mut self) {
        CARET_SCRATCH_BASELINE.set(self.0);
        CARET_SCRATCH_RECORDING.set(self.1);
        CARET_SCRATCH_WORK.set(self.2);
        CARET_SCRATCH_SEGMENTS.with(|segments| { segments.replace(std::mem::take(&mut self.3)); });
    }
}

fn scratch_carets(fonts: &mut cosmic_text::FontSystem, text: &str, runs: &[InlineRun],
    seed: &LayoutLine, scale: f32, baseline: bool)
    -> (LayoutLine, [usize; 3], Vec<(String, Vec<usize>)>) {
    let _scope = CaretScratchScope::enter(baseline, true);
    let mut line = seed.clone();
    fill_char_x_for_line(fonts, text, runs, &mut line, scale, 16.0);
    (line, CARET_SCRATCH_WORK.get(), CARET_SCRATCH_SEGMENTS.with(|segments| segments.borrow().clone()))
}

#[test]
fn caret_scratch_reuse_equal_segments_reduce_backing_allocations_64_to_2() {
    let mut fonts = cache_test_font_system(false);
    let chunk = "office ffi ";
    let text = chunk.repeat(32);
    let runs: Vec<_> = (0..32).map(|index| InlineRun {
        text_offset: index * chunk.len(), length: chunk.len(), style: fixture_style(),
        path: Vec::new(), metrics: None,
    }).collect();
    let seed = LayoutLine { text_length: text.len(), ..Default::default() };
    for scale in [1.0, 2.0] {
        let (expected, old_work, old_segments) = scratch_carets(&mut fonts, &text, &runs, &seed, scale, true);
        let (actual, work, segments) = scratch_carets(&mut fonts, &text, &runs, &seed, scale, false);
        assert_geometry(&actual, &expected);
        assert_eq!(segments, old_segments);
        assert_eq!(old_work, [32, 32, 32]);
        assert_eq!(work, [32, 1, 1]);
    }
}

#[test]
fn caret_scratch_reuse_preserves_normalized_utf8_offsets_bidi_and_spacing_bits() {
    let mut fonts = cache_test_font_system(false);
    let chunks = ["office \t", "a\u{301} \n", "\u{05d0}\u{05d1} ", "\u{0627}\u{0644}", " ffi"];
    let text = chunks.concat();
    for whitespace in [WhiteSpace::Normal, WhiteSpace::Nowrap, WhiteSpace::Pre,
        WhiteSpace::PreLine, WhiteSpace::PreWrap] {
        for spacing in [0.0, -0.0, 0.25, -0.5, f32::NAN] {
            let mut offset = 0;
            let runs: Vec<_> = chunks.iter().map(|chunk| {
                let mut style = fixture_style();
                style.white_space = whitespace;
                style.letter_spacing = CssLength::Px(spacing);
                style.word_spacing = CssLength::Px(spacing);
                let run = InlineRun { text_offset: offset, length: chunk.len(), style,
                    path: Vec::new(), metrics: None };
                offset += chunk.len();
                run
            }).collect();
            for direction in [Direction::LTR, Direction::RTL] {
                let mut seed = LayoutLine { text_length: text.len(), extra_space_per_word: 1.5,
                    ..Default::default() };
                resolve_bidi_line(&text, &mut seed, direction, UnicodeBidi::Normal);
                for scale in [1.0, 2.0] {
                    let (expected, old_work, old_segments) = scratch_carets(&mut fonts, &text, &runs, &seed, scale, true);
                    let (actual, work, segments) = scratch_carets(&mut fonts, &text, &runs, &seed, scale, false);
                    assert_geometry(&actual, &expected);
                    assert_eq!(segments, old_segments);
                    assert_eq!(work[0], old_work[0]);
                    assert!(work[1] <= old_work[1] && work[2] <= old_work[2]);
                    for (normalized, offsets) in segments {
                        assert_eq!(offsets.len(), normalized.len() + 1);
                        assert!(offsets.iter().all(|offset| *offset <= text.len()));
                    }
                }
            }
        }
    }
}

fn scratch_tree_signature(node: &WebCore, out: &mut Vec<String>) {
    let l = &node.layout;
    out.push(format!("{} {:?} {:?} {:?} {:?} {:?} {:?} {:?}", node.tag, node.text,
        l.content_rect, l.padding_rect, l.border_rect, l.margin_rect,
        [l.baseline, l.scroll_width, l.scroll_height].map(f32::to_bits), l.box_fragments));
    for line in &l.line_cache {
        out.push(format!("{:?} {:?} {:?} {:?}",
            (line.text_start, line.text_length, line.has_clamped_continuation),
            [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
            line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>()));
    }
    for child in node.effective_children() { scratch_tree_signature(child, out); }
}

fn scratch_pipeline(baseline: bool, scale: f32, tiled: bool) -> Vec<(Vec<String>, Vec<u8>)> {
    let _environment = capture_font_metric_environment().install();
    let _scope = CaretScratchScope::enter(baseline, false);
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    renderer.use_tiles = tiled;
    let mut doc = crate::parse_html("<style>html{scrollbar-width:none}body{margin:0;background:white}main{font:20px 'Rune Cache Fixture';overflow-wrap:anywhere}b{letter-spacing:-.25px}i{white-space:pre-wrap}main::before{content:'prefix '}.box{display:inline-block;width:19px;height:21px}</style><main><span id=edit>office ffi a&#x301; </span><b>abc &#x5d0;&#x5d1; </b><i>x\t  y\n&#x627;&#x644;</i><span class=box></span> trailing words repeat words repeat words</main>");
    let edit = doc.query_selector("#edit").unwrap();
    let mut result = Vec::new();
    for (step, width) in [420.0, 140.0, 300.0, 180.0, 420.0].into_iter().enumerate() {
        if step == 2 {
            doc.set_text_content(edit, "changed ffi \u{05d0}\u{05d1} a\u{301} \t \u{0627}\u{0644}");
            doc.set_attribute(edit, "style", "font-size:23px;word-spacing:2px;letter-spacing:.5px");
        }
        if step == 3 {
            let mut face = renderer.font_system.db().faces().next().unwrap().clone();
            face.id = fontdb::ID::dummy();
            face.families = vec![("Scratch Streamed Fixture".into(), fontdb::Language::English_UnitedStates)];
            renderer.font_system.db_mut().push_face_info(face);
            doc.set_attribute(edit, "style", "font-family:'Scratch Streamed Fixture';font-size:23px;word-spacing:2px;letter-spacing:.5px");
            set_font_metric_override("Scratch Streamed Fixture", FontMetricOverride {
                size_adjust: Some(1.125), ..Default::default()
            });
        }
        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
        let engine = renderer.layout_engine();
        engine.scale = scale;
        engine.viewport_h = 360.0;
        engine.layout(&mut doc, width);
        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (360.0 * scale) as u32).unwrap();
        renderer.invalidate_display_list();
        renderer.render(&mut doc, &mut pixels, scale);
        let mut signature = Vec::new();
        scratch_tree_signature(&doc.root, &mut signature);
        assert!(signature.iter().any(|line| line.contains("prefix")), "generated source must be present");
        let mut pending = vec![&doc.root];
        let mut carets = 0;
        while let Some(node) = pending.pop() {
            carets += node.layout.line_cache.iter().filter(|line| !line.char_x.is_empty()).count();
            pending.extend(node.effective_children());
        }
        assert!(carets > 0);
        assert!(pixels.data().chunks_exact(4).any(|pixel| pixel != [255, 255, 255, 255]));
        result.push((signature, pixels.data().to_vec()));
    }
    result
}

#[test]
fn caret_scratch_reuse_resize_text_style_streamed_font_geometry_and_pixels() {
    for scale in [1.0, 2.0] {
        for tiled in [false, true] {
            let expected = scratch_pipeline(true, scale, tiled);
            let actual = scratch_pipeline(false, scale, tiled);
            assert_eq!(actual.len(), expected.len());
            for (step, ((geometry, pixels), (old_geometry, old_pixels))) in
                actual.iter().zip(&expected).enumerate() {
                assert_eq!(geometry, old_geometry, "geometry step={step} DPR={scale} tiled={tiled}");
                assert!(pixels == old_pixels, "pixels step={step} DPR={scale} tiled={tiled} first_diff={:?}",
                    pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4)).position(|(a, b)| a != b));
            }
        }
    }
}
    #[test]
    fn initially_offscreen_layout_keeps_complete_carets() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html_vp(
            "<style>body{margin:0}#label{margin-top:20000px}</style><div id=label>office ffi</div>",
            300.0, 100.0,
        );
        let label = doc.get_node(doc.get_element_by_id("label").unwrap()).unwrap();
        let line = label.layout.line_cache.first().unwrap();
        assert!(line.y > 1000.0);
        assert_eq!(line.char_x.len(), line.text_length + 1);
        assert!(line.char_x.iter().all(|x| x.is_finite()));
    }
}

// ─── Collect flat text (same traversal as collect_items) ─────────────────────
fn own_text_runs_cover_source(text: &str, runs: &[InlineRun]) -> bool {
    if runs.is_empty() { return false; }
    let mut end = 0;
    for run in runs {
        if run.text_offset != end { return false; }
        let Some(next) = end.checked_add(run.length) else { return false; };
        if text.get(end..next).is_none() { return false; }
        end = next;
    }
    end == text.len()
}

#[cfg(test)]
mod root_flat_text_source_tests {
    use super::*;

    #[test]
    fn retained_feature_updates_match_cold_caret_geometry() {
        let html = |declaration: &str| format!(r#"<!doctype html><style>
            body{{margin:0}}#text{{width:160px;font:20px/26px 'Rune Cache Fixture';{declaration}}}
            </style><div id=text>office AV 12345 office AV 67890 office</div>"#);
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(&html(""), 320.0, 240.0);
        let id = doc.get_element_by_id("text").unwrap();
        for (property, value) in [
            ("font-kerning", "none"),
            ("font-kerning", "normal"),
            ("font-feature-settings", "\"liga\" 0"),
            ("font-feature-settings", "\"liga\" 1"),
            ("font-variant-numeric", "tabular-nums"),
        ] {
            let declaration = format!("{property}:{value}");
            doc.set_attribute(id, "style", &declaration);
            renderer.layout_engine().layout(&mut doc, 320.0);
            let mut cold_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let cold = cold_renderer.load_html_vp(&html(&declaration), 320.0, 240.0);
            let actual = doc.get_node(id).unwrap();
            let expected = cold.get_node(cold.get_element_by_id("text").unwrap()).unwrap();
            assert_eq!(actual.layout.line_cache.len(), expected.layout.line_cache.len(), "{declaration}");
            for (a, b) in actual.layout.line_cache.iter().zip(&expected.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length), "{declaration}");
                assert_eq!(a.char_x, b.char_x, "stale carets after {declaration}");
                assert!((a.width - b.width).abs() < 0.001, "stale width after {declaration}");
            }
        }
    }

    #[test]
    fn retained_own_text_font_weight_matches_live_style_cold_metrics_and_paint() {
        let html = |weight| format!(r#"<!doctype html><style>
            body{{margin:0}}a{{display:block;width:180px;font:24px/30px Roboto;
                font-weight:{weight};font-variation-settings:normal}}
            </style><a id=headline class=headline-s-regular>George and Amal Home</a>"#);
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(&html(600), 320.0, 200.0);
        let id = doc.get_element_by_id("headline").unwrap();
        let headline = doc.get_node(id).unwrap();
        assert!(!headline.layout.inline_runs.is_empty());
        assert!(headline.layout.inline_runs.iter().all(|run| run.style.used_font_weight().value() == 600));
        for weight in [450, 400, 600, 450] {
            doc.set_style_property(id, "font-weight", &weight.to_string());
            renderer.layout_engine().layout(&mut doc, 320.0);
            let mut cold_renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let cold_doc = cold_renderer.load_html_vp(&html(weight), 320.0, 200.0);
            let warm = doc.get_node(id).unwrap();
            let cold = cold_doc.get_node(cold_doc.get_element_by_id("headline").unwrap()).unwrap();
            assert_eq!(warm.style.used_font_weight().value(), weight);
            assert!(warm.layout.authored_inline_runs.is_none(), "CSS output is not authored input");
            assert!(warm.layout.inline_runs.iter().all(|run|
                run.style.used_font_weight().value() == weight), "stale retained weight after {weight}");
            assert_eq!(warm.layout.line_cache.len(), cold.layout.line_cache.len());
            for (a, b) in warm.layout.line_cache.iter().zip(&cold.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
                assert_eq!(a.char_x, b.char_x, "retained advances after {weight}");
                for (actual, expected) in [(a.width, b.width), (a.height, b.height),
                    (a.ascent, b.ascent), (a.descent, b.descent)] {
                    assert!((actual - expected).abs() < 0.001, "metrics after {weight}: {actual} vs {expected}");
                }
            }
            let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 320.0, 200.0);
            let mut text_commands = 0;
            for command in &list.commands {
                if let crate::renderer::display_list::PaintCmd::Text { text, font_weight, .. } = command
                    && (text.contains("George") || text.contains("Amal") || text.contains("Home"))
                {
                    assert_eq!(*font_weight, weight, "paint must use newly shaped style");
                    text_commands += 1;
                }
            }
            assert!(text_commands > 0);
        }
    }

    #[test]
    fn root_flat_text_source_matches_own_first_layout_after_text_changes() {
        let mut renderer = crate::Renderer::from_font_system(
            cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(
            "<div id=host style=\"width:80px;font:16px/20px 'Rune Cache Fixture'\"><span>abc אבג wrapping words</span></div>",
            320.0, 200.0);
        let id = doc.get_element_by_id("host").unwrap();
        for text in ["changed אבג longer content", "short αβ", ""] {
            doc.get_box_by_id_mut(id).unwrap().text = text.into();
            doc.get_box_by_id_mut(id).unwrap().layout.layout_dirty = true;
            let engine = renderer.layout_engine();
            engine.viewport_h = 200.0;
            engine.layout_no_cascade(&mut doc, 320.0);
            let host = doc.get_box_by_id(id).unwrap();
            let expected = format!("{text}abc אבג wrapping words");
            assert_eq!(collect_flat_text(host), expected);
            assert_eq!(flat_text_child_range(host, &host.children[0]),
                Some((text.len(), expected.len())));
            for line in &host.layout.line_cache {
                let end = line.text_start.checked_add(line.text_length).unwrap();
                assert!(expected.get(line.text_start..end).is_some());
                assert_eq!(line.char_x.len(), line.text_length + 1);
            }
            let mut pixels = tiny_skia::Pixmap::new(320, 200).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut pixels, 1.0);
        }
    }

    #[test]
    fn root_flat_text_source_rejects_stale_or_non_utf8_run_boundaries() {
        let text = "aאבb";
        let mut run = InlineRun { text_offset: 0, length: text.len(),
            style: ComputedStyle::default(), path: Vec::new(), metrics: None };
        assert!(own_text_runs_cover_source(text, &[run.clone()]));
        for (offset, length) in [(0, 2), (2, 1), (0, usize::MAX), (1, text.len())] {
            run.text_offset = offset;
            run.length = length;
            assert!(!own_text_runs_cover_source(text, &[run.clone()]));
        }
        let mut fonts = cache_test_font_system(false);
        for (start, length) in [(2, 1), (text.len() + 1, 0), (1, usize::MAX)] {
            let mut line = LayoutLine { text_start: start, text_length: length,
                char_x: vec![1.0], char_x_key: 99, ..Default::default() };
            fill_char_x_for_line(&mut fonts, text, &[], &mut line, 1.0, 16.0);
            assert!(line.char_x.is_empty());
            assert_eq!(line.char_x_key, 0);
        }
        assert!(inline_text_modes(text, &[], 2, 3).is_empty());
        assert!(inline_text_modes(text, &[], 3, 2).is_empty());
    }
}

/// Used by the renderer to map text_start offsets back to characters.
pub fn collect_flat_text(node: &WebCore) -> String {
    let _profile = crate::profile::span(crate::profile::Phase::InlineTextCollect);
    collect_flat_text_query(node, None).0
}

/// The byte interval contributed by a child to its owner's rendered text.
/// Uses the same transformation and out-of-flow exclusions as line offsets.
pub(crate) fn flat_text_child_range(parent: &WebCore, target: &WebCore) -> Option<(usize, usize)> {
    if parent.used_display() == Display::None || !generated_content_for_layout(parent).is_empty() {
        return None;
    }
    collect_flat_text_query(parent, Some(target)).1
}

#[derive(Default)]
struct FlatTextQuery {
    text: String,
    legacy_cuts: Vec<std::ops::Range<usize>>,
    split_cuts: Vec<std::ops::Range<usize>>,
    target: Option<(usize, usize)>,
}

#[derive(Default)]
struct FlatFlowSummary {
    blocks: bool,
    inline: bool,
    mixed: bool,
    legacy_blocks: bool,
}

fn collect_flat_text_query(root: &WebCore, target: Option<&WebCore>) -> (String, Option<(usize, usize)>) {
    let mut query = FlatTextQuery::default();
    let summary = query.walk(root, true, target);
    let cuts = if summary.mixed || root.uses_html_image_alt_flow() {
        &query.split_cuts
    } else { &query.legacy_cuts };
    let remap = |offset: usize| offset - cuts.iter().map(|cut|
        offset.min(cut.end).saturating_sub(cut.start)).sum::<usize>();
    let target = query.target.map(|(start, end)| (remap(start), remap(end)));
    let mut index = 0;
    let mut offset = 0;
    query.text.retain(|ch| {
        while index < cuts.len() && cuts[index].end <= offset { index += 1; }
        let retain = index == cuts.len() || offset < cuts[index].start;
        offset += ch.len_utf8();
        retain
    });
    (query.text, target)
}

impl FlatTextQuery {
    // Each text byte is appended once. Nested exclusions replace their child
    // exclusions, leaving sorted disjoint ranges for linear in-place compaction.
    fn walk(&mut self, node: &WebCore, root: bool, target: Option<&WebCore>) -> FlatFlowSummary {
        #[cfg(test)]
        SPLIT_FLOW_WORK.with(|work| { let mut value = work.get(); value[2] += 1; work.set(value); });
        if node.used_display() == Display::None
            || (!root && (node.style.float != Float::None
                || matches!(node.style.position, Position::Absolute | Position::Fixed)))
        { return FlatFlowSummary::default(); }
        if !root && is_atomic_inline_child(node, false) {
            return FlatFlowSummary { inline: true, ..Default::default() };
        }
        let start = self.text.len();
        let legacy_start = self.legacy_cuts.len();
        let split_start = self.split_cuts.len();
        let mut summary = FlatFlowSummary {
            inline: significant_inline_text(node.inline_text_source(), node.style.white_space)
                || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
                || split_owner_has_inline_edges(node),
            ..Default::default()
        };
        if !node.style.before_content.is_empty() {
            let style = node.style.before_style.as_deref().unwrap_or(&node.style);
            if generated_inline_content_in_flow(style) {
                push_flat_rendered_text(&mut self.text, &node.style.before_content, style);
            }
        }
        let generated = generated_content_for_layout(node);
        if node.is_text_node() {
            push_flat_rendered_text(&mut self.text, &node.text, &node.style);
            if root && !node.style.after_content.is_empty() {
                let style = node.style.after_style.as_deref().unwrap_or(&node.style);
                if generated_inline_content_in_flow(style) {
                    push_flat_rendered_text(&mut self.text, &node.style.after_content, style);
                }
            }
        } else if node.tag != "br" {
            let own_text = if generated.is_empty() { node.inline_text_source() } else { generated };
            let mut pending_own = node.uses_html_image_alt_flow();
            if !pending_own { self.text.push_str(own_text); }
            if generated.is_empty() {
                for child in node.effective_children() {
                    if pending_own && child.tag != "::before" {
                        self.text.push_str(own_text);
                        pending_own = false;
                    }
                    if matches!(child.style.position, Position::Absolute | Position::Fixed) { continue; }
                    let child_start = self.text.len();
                    let part = self.walk(child, false, None);
                    if root && target.is_some_and(|target| std::ptr::eq(child, target)) {
                        self.target = Some((child_start, self.text.len()));
                    }
                    if child.used_display() == Display::None || child.style.float != Float::None { continue; }
                    summary.legacy_blocks |= child.style.is_block_level()
                        || matches!(child.used_display(), Display::Inline | Display::Contents) && part.legacy_blocks;
                    if child.style.is_block_level() && child.tag != "anonymous-block" {
                        summary.blocks = true;
                    } else if is_atomic_inline_child(child, false) {
                        summary.inline = true;
                    } else if matches!(child.used_display(), Display::Inline | Display::Contents)
                        || child.tag == "anonymous-block"
                    {
                        summary.blocks |= part.blocks;
                        summary.inline |= part.inline;
                        summary.mixed |= part.mixed;
                    }
                }
            }
            if pending_own { self.text.push_str(own_text); }
            if !node.style.after_content.is_empty() {
                let style = node.style.after_style.as_deref().unwrap_or(&node.style);
                if generated_inline_content_in_flow(style) {
                    push_flat_rendered_text(&mut self.text, &node.style.after_content, style);
                }
            }
        }
        summary.mixed |= node.used_display() == Display::Inline && !node.is_atomic_inline_replaced()
            && summary.blocks && summary.inline;
        if !root && node.style.is_inline_level() && !node.is_text_node() && summary.legacy_blocks {
            self.legacy_cuts.truncate(legacy_start);
            self.legacy_cuts.push(start..self.text.len());
        }
        if !root && node.style.is_block_level() && node.tag != "anonymous-block" {
            self.split_cuts.truncate(split_start);
            self.split_cuts.push(start..self.text.len());
        }
        summary
    }
}

fn collect_flat_text_mode<const SPLIT_BLOCKS: bool>(
    node: &WebCore, out: &mut String, is_root: bool, inside_split: bool,
) {
    if matches!(node.used_display(), Display::None) {
        return;
    }
    let generated_content = generated_content_for_layout(node);
    if SPLIT_BLOCKS && inside_split && node.tag != "anonymous-block" && node.style.is_block_level() {
        return;
    }
    if !is_root && is_atomic_inline_child(
        node, !SPLIT_BLOCKS && inline_has_block_children(node),
    ) {
        return;
    }
    if !node.style.before_content.is_empty() {
        let ps = node.style.before_style.as_deref().unwrap_or(&node.style);
        if generated_inline_content_in_flow(ps) {
            push_flat_rendered_text(out, &node.style.before_content, ps);
        }
    }
    if node.is_text_node() {
        push_flat_rendered_text(out, node.text.as_str(), &node.style);
        if is_root && !node.style.after_content.is_empty() {
            let ps = node.style.after_style.as_deref().unwrap_or(&node.style);
            if generated_inline_content_in_flow(ps) {
                push_flat_rendered_text(out, &node.style.after_content, ps);
            }
        }
        return;
    }
    if node.tag == "br" {
        return;
    }
    // Floats are emitted as Float items in collect_items and their text is not
    // counted in text_offset — skip them here to keep byte offsets in sync.
    // Exception: when called as root (rendering the float itself), include its text.
    if !is_root && !matches!(node.style.float, crate::types::Float::None) {
        return;
    }
    // Atomic inline-blocks are emitted as Atomic items by the parent; their internal
    // text is NOT part of the parent's flat-text string. However when we are rendering
    // the inline-block itself (is_root=true) we DO want its own text content.
    let rendered_text = if generated_content.is_empty() {
        node.inline_text_source()
    } else {
        generated_content
    };
    let mut pending_own = node.uses_html_image_alt_flow();
    if !pending_own && !rendered_text.is_empty() {
        out.push_str(rendered_text);
    }
    if generated_content.is_empty() {
        let children = node.effective_children();
        for child in children {
            if pending_own && child.tag != "::before" {
                out.push_str(rendered_text);
                pending_own = false;
            }
            // Positioned children own separate text; generated pseudos own no child text.
            if matches!(child.style.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            collect_flat_text_mode::<SPLIT_BLOCKS>(child, out, false,
                inside_split || (SPLIT_BLOCKS && (is_root || node.used_display() == Display::Inline)));
        }
    }
    if pending_own { out.push_str(rendered_text); }
    if !node.style.after_content.is_empty() {
        let ps = node.style.after_style.as_deref().unwrap_or(&node.style);
        if generated_inline_content_in_flow(ps) {
            push_flat_rendered_text(out, &node.style.after_content, ps);
        }
    }
}

fn generated_content_for_layout(node: &WebCore) -> &str {
    if matches!(node.tag.as_str(), "::before" | "::after" | "::marker") {
        // Materialized pseudos carry resolved strings here. Computed `content`
        // retains its CSS tokens; flex/grid pseudos instead own text children.
        node.text.as_str()
    } else {
        ""
    }
}

#[cfg(test)]
mod generated_alias_visibility_tests {
    use super::*;
    use std::sync::Arc;

    fn alias_node(font: f32, display: Display, position: Position) -> WebCore {
        let mut node = WebCore::new("div");
        node.node_id = 1;
        let mut style = ComputedStyle::default();
        style.display = Display::Block;
        style.font_size = CssLength::Px(font);
        style.before_content = "\u{3a9}".into();
        style.after_content = "\u{2022}".into();
        let mut pseudo = ComputedStyle::default();
        pseudo.inherit_from(&style);
        pseudo.display = display;
        pseudo.position = position;
        pseudo.width = CssLength::Px(24.0);
        pseudo.margin_right = CssLength::Px(8.0);
        style.before_style = Some(Box::new(pseudo.clone()));
        style.after_style = Some(Box::new(pseudo));
        let mut child = WebCore::new("span");
        child.node_id = 2;
        child.text = "Posts".into();
        let mut child_style = ComputedStyle::default();
        child_style.inherit_from(&style);
        child_style.display = Display::Inline;
        child.style = Arc::new(child_style);
        node.style = Arc::new(style);
        node.children.push(child);
        node
    }

    fn items(engine: &LayoutEngine, node: &WebCore) -> (Vec<InlineItem>, Vec<InlineRun>, usize) {
        let mut items = Vec::new();
        let mut runs = Vec::new();
        let mut offset = 0;
        collect_items(engine, node, 16.0, 16.0, &mut items, &mut runs, &mut offset, 0, false, &[]);
        (items, runs, offset)
    }

    #[test]
    fn legacy_hidden_generated_aliases_preserve_intrinsic_line_and_flat_text_offsets() {
        use crate::renderer::display_list::PaintCmd;
        for font in [16.0, 72.0] {
            for (display, position) in [(Display::None, Position::Static),
                (Display::Inline, Position::Absolute), (Display::Inline, Position::Fixed)] {
                let node = alias_node(font, display, position);
                let mut control = node.clone();
                let control_style = Arc::make_mut(&mut control.style);
                control_style.before_content.clear();
                control_style.after_content.clear();
                control_style.before_style = None;
                control_style.after_style = None;
                let mut engine = LayoutEngine::new();
                let (actual_items, actual_runs, actual_offset) = items(&engine, &node);
                let (control_items, _, control_offset) = items(&engine, &control);
                assert_eq!(actual_offset, control_offset);
                assert_eq!(actual_offset, "Posts".len());
                assert_eq!(actual_items.iter().map(|item| item.advance).collect::<Vec<_>>(),
                    control_items.iter().map(|item| item.advance).collect::<Vec<_>>());
                assert_eq!(actual_runs.len(), 1);
                assert_eq!(actual_runs[0].text_offset, 0);
                assert_eq!(collect_flat_text(&node), "Posts");
                assert_eq!(flat_text_child_range(&node, &node.children[0]), Some((0, 5)));
                assert_eq!(engine.min_content_width(&node, 16.0, 16.0),
                    engine.min_content_width(&control, 16.0, 16.0));
                assert_eq!(engine.max_content_width(&node, 16.0, 16.0),
                    engine.max_content_width(&control, 16.0, 16.0));
                let mut doc = crate::parse_html("");
                doc.root = node;
                engine.viewport_h = 200.0;
                engine.layout_geometry(&mut doc, 1000.0, 16.0);
                assert_eq!(collect_flat_text(&doc.root), "Posts");
                assert_eq!(doc.root.layout.line_cache.len(), 1);
                assert_eq!(doc.root.layout.line_cache[0].text_length, 5);
                let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 1000.0, 200.0);
                assert!(!list.commands.iter().any(|command| matches!(command,
                    PaintCmd::Text { text, .. } if text.contains('\u{3a9}') || text.contains('\u{2022}'))));
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::Text { text, .. } if text.contains("Posts"))));
            }
        }
    }

    #[test]
    fn generated_inline_alias_ignores_width_but_keeps_visibility_hidden_geometry() {
        for font in [16.0, 72.0] {
            let mut node = alias_node(font, Display::Inline, Position::Static);
            let engine = LayoutEngine::new();
            let expected_text = "\u{3a9}Posts\u{2022}";
            let (baseline, _, baseline_offset) = items(&engine, &node);
            let advances = baseline.iter().map(|item| item.advance).collect::<Vec<_>>();
            let preferred = engine.max_content_width(&node, 16.0, 16.0);
            for width in [0.0, 24.0, 72.0, 240.0] {
                let style = Arc::make_mut(&mut node.style);
                style.before_style.as_mut().unwrap().width = CssLength::Px(width);
                style.after_style.as_mut().unwrap().width = CssLength::Px(width);
                let (actual, _, offset) = items(&engine, &node);
                assert_eq!(actual.iter().map(|item| item.advance).collect::<Vec<_>>(), advances);
                assert_eq!(offset, baseline_offset);
                assert_eq!(collect_flat_text(&node), expected_text);
                assert_eq!(engine.max_content_width(&node, 16.0, 16.0), preferred);
            }
            let style = Arc::make_mut(&mut node.style);
            style.before_style.as_mut().unwrap().visibility = false;
            style.after_style.as_mut().unwrap().visibility = false;
            assert!(generated_inline_content_in_flow(style.before_style.as_deref().unwrap()));
            assert_eq!(items(&engine, &node).0.iter().map(|item| item.advance).collect::<Vec<_>>(), advances);
            assert_eq!(collect_flat_text(&node), expected_text);
            assert_eq!(flat_text_child_range(&node, &node.children[0]),
                Some(("\u{3a9}".len(), "\u{3a9}Posts".len())));
        }
    }
}

#[cfg(test)]
mod atomic_generated_layout_tests {
    use super::*;
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;

    #[test]
    fn empty_atomic_flex_grid_synthesize_margin_edge_despite_box_decorations() {
        let mut renderer = crate::Renderer::new();
        for display in ["inline-flex", "inline-grid"] {
            for children in ["", " \n ", "<i style='display:none'>text</i>",
                "<i style='display:contents'> </i>",
                "<i style='position:absolute;height:100px'>text</i>"]
            {
                let doc = renderer.load_html(&format!(r#"<style>
                    body {{ margin:0; font:16px/20px Menlo }}
                    #reference {{ display:inline-block; width:20px; height:80px }}
                    #subject {{ display:{display}; position:relative; width:20px; height:30px;
                        padding:3px 5px 9px; border:2px solid; margin-bottom:7px }}
                    </style><div id=line><span id=reference></span><span id=subject>{children}</span></div>"#), 800.0);
                let subject = crate::dom::query_selector(&doc.root, "#subject").unwrap();
                let reference = crate::dom::query_selector(&doc.root, "#reference").unwrap();
                let line = crate::dom::query_selector(&doc.root, "#line").unwrap();
                assert_eq!(line.layout.line_cache.len(), 1);
                assert!((subject.layout.margin_rect.bottom() - reference.layout.margin_rect.bottom()).abs() < 0.01,
                    "{display} {children:?}: {:?} versus {:?}",
                    subject.layout.margin_rect, reference.layout.margin_rect);
                assert!((subject.layout.margin_rect.bottom() - line.layout.baseline).abs() < 0.01);
            }
        }
    }

    #[test]
    fn populated_inline_flex_preserves_content_baseline_with_padding_and_margins() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(r#"<style>
            body { margin:0; font:16px/20px Menlo }
            #subject { display:inline-flex; height:30px; padding:3px 5px 9px;
                border:2px solid; margin-bottom:7px }
            </style><div id=line>reference<span id=subject>text</span></div>"#, 800.0);
        let subject = crate::dom::query_selector(&doc.root, "#subject").unwrap();
        let line = crate::dom::query_selector(&doc.root, "#line").unwrap();
        assert!((subject.layout.baseline - line.layout.baseline).abs() < 0.01);
        assert!(subject.layout.margin_rect.bottom() - subject.layout.baseline > 10.0,
            "populated flex must not use the bottom margin edge as its baseline");
    }

    #[test]
    fn empty_html_button_baseline_uses_content_edge_not_appearance_or_magic_offset() {
        let mut renderer = crate::Renderer::new();
        for display in ["inline-flex", "inline-grid"] {
            for appearance in ["auto", "none"] {
                for (border, padding, margin) in [(0, 0, 0), (2, 0, 0), (3, 5, 0), (3, 5, 7)] {
                    let doc = renderer.load_html(&format!(r#"<style>
                        * {{ margin:0; padding:0 }}
                        .nav {{ width:1000px; font:16px/20px Arial }}
                        #reference, #generic-reference {{ display:inline-flex; width:1000px; height:50px }}
                        .atomic {{ display:{display}; box-sizing:border-box; width:40px; height:40px;
                            margin-left:-40px; position:sticky; appearance:{appearance};
                            border:{border}px solid; padding-bottom:{padding}px;
                            margin-bottom:{margin}px; font:16px/20px Arial }}
                        </style><div class=nav><header id=reference></header><button id=button class=atomic></button></div>
                        <div class=nav><header id=generic-reference></header><span id=generic class=atomic></span></div>"#), 1200.0);
                    let button = crate::dom::query_selector(&doc.root, "#button").unwrap();
                    let reference = crate::dom::query_selector(&doc.root, "#reference").unwrap();
                    let generic = crate::dom::query_selector(&doc.root, "#generic").unwrap();
                    let generic_reference = crate::dom::query_selector(&doc.root, "#generic-reference").unwrap();
                    assert_eq!(button.layout.border_rect.w, 40.0);
                    assert_eq!(button.layout.border_rect.h, 40.0);
                    assert_eq!(button.layout.border_rect.x, 960.0);
                    assert!((button.layout.content_rect.bottom() - reference.layout.margin_rect.bottom()).abs() < 0.01,
                        "{display} {appearance} border={border} padding={padding} margin={margin}");
                    assert!((button.layout.border_rect.y - reference.layout.border_rect.y
                        - (10 + border + padding) as f32).abs() < 0.01);
                    assert!((generic.layout.margin_rect.bottom() - generic_reference.layout.margin_rect.bottom()).abs() < 0.01);
                    assert!((generic.layout.border_rect.y - generic_reference.layout.border_rect.y
                        - (10 - margin) as f32).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn generated_atomic_text_owns_line_metrics_and_resolved_paint_once() {
        let mut renderer = crate::Renderer::new();
        for display in ["inline-block", "inline-flex", "inline-grid"] {
            for line_height in [20, 30] {
                let doc = renderer.load_html(&format!(r#"<style>
                    body {{ margin:0; font:20px/{line_height}px Arial }}
                    #subject::before {{ content:'A'; display:{display}; width:40px }}
                    #subject::after {{ content:'B'; display:{display}; width:40px }}
                    </style><div id=subject>Label</div>"#), 800.0);
                let owner = crate::dom::query_selector(&doc.root, "#subject").unwrap();
                for tag in ["::before", "::after"] {
                    let pseudo = owner.children.iter().find(|child| child.tag == tag).unwrap();
                    assert_eq!(pseudo.layout.content_rect.w, 40.0);
                    assert!((pseudo.layout.content_rect.h - line_height as f32).abs() < 0.1,
                        "{display} {tag}: {:?}", pseudo.layout.content_rect);
                    assert!(pseudo.layout.baseline > pseudo.layout.content_rect.y);
                    if display != "inline-grid" {
                        assert!(pseudo.layout.baseline < pseudo.layout.content_rect.bottom());
                    }
                    assert_eq!(collect_flat_text(pseudo), if tag == "::before" { "A" } else { "B" });
                }
                let list = build_display_list(&doc.root, 800.0, 200.0);
                for glyph in ["A", "B"] {
                    assert_eq!(list.commands.iter().filter(|command| matches!(command,
                        PaintCmd::Text { text, .. } if text == glyph)).count(), 1,
                        "{display} {glyph}");
                }
            }
        }
    }

    #[test]
    fn generated_atomic_text_exports_last_line_baseline_without_fallback_height() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(r#"<style>
            body { margin:0; font:20px/20px Arial }
            #line { width:20px }
            #icon::before { content:'X'; display:inline-block; width:20px; margin-left:4px }
            </style><div id=line><i id=icon></i></div>"#, 800.0);
        let line = crate::dom::query_selector(&doc.root, "#line").unwrap();
        let icon = crate::dom::query_selector(&doc.root, "#icon").unwrap();
        let pseudo = icon.children.iter().find(|child| child.tag == "::before").unwrap();
        assert_eq!(pseudo.layout.content_rect.h, 20.0);
        assert_eq!(line.layout.line_cache.len(), 1);
        assert!((line.layout.content_rect.h - 20.0).abs() < 0.1);
        assert!((line.layout.baseline - pseudo.layout.baseline).abs() < 0.1);
        assert!(pseudo.layout.margin_rect.right() > line.layout.content_rect.right(),
            "unbreakable atomic content must overflow without creating another line");
    }
}

fn push_flat_rendered_text(out: &mut String, text: &str, style: &ComputedStyle) {
    // Normalize newlines/tabs to spaces in normal white-space mode so that flat
    // text matches what tokenize_text rendered.
    if matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap) {
        for c in text.chars() {
            out.push(if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            });
        }
    } else {
        out.push_str(text);
    }
}

// ─── Recursive inline-block pre-layout ───────────────────────────────────────

fn shrink_to_fit_intrinsic_width(line_w: f32, max_content_w: f32) -> f32 {
    if max_content_w > 0.0 {
        max_content_w
    } else {
        line_w.max(0.0)
    }
}

pub(super) fn shrink_to_fit_constraints(
    engine: &LayoutEngine, node: &WebCore, containing_width: f32, outer_width: f32,
    available_height: Option<f32>, font_px: f32, root_font_px: f32,
) -> Constraints {
    // Percentage limits retain the original containing block during shrink-to-fit.
    let edges = node.layout.resolved_pad_left + node.layout.resolved_pad_right
        + node.layout.resolved_border_left + node.layout.resolved_border_right
        + node.layout.resolved_margin_left + node.layout.resolved_margin_right;
    let child_font_px = node.style.font_size_px(font_px, root_font_px);
    let mut rbox = engine.res_box(&node.style, child_font_px, containing_width, root_font_px);
    rbox.content_width = Some((outer_width - edges).max(0.0));
    // Clamp the shrink-to-fit candidate before it becomes a forced layout size.
    engine.clamp_resolved_content_width(
        &mut rbox, node, containing_width, child_font_px, root_font_px,
    );
    let mut constraints = Constraints::new(containing_width, 0.0, 0.0, font_px, root_font_px);
    constraints.available_height = available_height;
    constraints.forced_width = rbox.content_width;
    constraints
}

fn is_atomic_inline_replaced(node: &WebCore) -> bool {
    node.is_atomic_inline_replaced()
}

fn has_atomic_baseline_items(node: &WebCore) -> bool {
    node.effective_children().iter().any(|child| {
        if child.used_display() == Display::Contents {
            has_atomic_baseline_items(child)
        } else if child.used_display() == Display::None
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || (child.is_text_node() && child.text.chars().all(|c| c.is_ascii_whitespace()))
        {
            false
        } else {
            true
        }
    })
}

fn inline_has_block_children(node: &WebCore) -> bool {
    // Prelayout owns these subtrees even below display:contents. Flattening
    // their text again would retain two independent paragraph paint sources.
    node.style.is_inline_level() && !node.is_text_node()
        && has_in_flow_block_children(node)
}

pub(super) fn has_split_inline_flow(node: &WebCore) -> bool {
    #[cfg(test)]
    SPLIT_FLOW_WORK.with(|work| { let mut value = work.get(); value[0] += 1; work.set(value); });
    split_inline_flow_summary(node).2
}

#[cfg(test)]
thread_local! {
    // [classification calls, classified nodes, flat-query nodes].
    static SPLIT_FLOW_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
}

fn significant_inline_text(text: &str, white_space: WhiteSpace) -> bool {
    match white_space {
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => !text.is_empty(),
        WhiteSpace::PreLine => text.chars().any(|ch| !matches!(ch, ' ' | '\t' | '\x0c')),
        WhiteSpace::Normal | WhiteSpace::Nowrap =>
            text.chars().any(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c')),
    }
}

fn split_owner_has_inline_edges(node: &WebCore) -> bool {
    if node.used_display() != Display::Inline || node.is_text_node() { return false; }
    let zero = |length: &CssLength| matches!(length, CssLength::Zero | CssLength::Px(0.0));
    !zero(&node.style.padding_top) || !zero(&node.style.padding_right)
        || !zero(&node.style.padding_bottom) || !zero(&node.style.padding_left)
        || node.style.border_top_style != BorderStyle::None
        || node.style.border_right_style != BorderStyle::None
        || node.style.border_bottom_style != BorderStyle::None
        || node.style.border_left_style != BorderStyle::None
}

// One topology pass, including prior anonymous paragraphs, but never crossing
// a real block or atomic inline formatting-context boundary.
fn split_inline_flow_summary(node: &WebCore) -> (bool, bool, bool) {
    #[cfg(test)]
    SPLIT_FLOW_WORK.with(|work| { let mut value = work.get(); value[1] += 1; work.set(value); });
    let mut blocks = false;
    let mut inline = significant_inline_text(node.inline_text_source(), node.style.white_space)
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
        || split_owner_has_inline_edges(node);
    let mut mixed = false;
    for child in node.effective_children() {
        #[cfg(test)]
        SPLIT_FLOW_WORK.with(|work| { let mut value = work.get(); value[1] += 1; work.set(value); });
        if child.used_display() == Display::None || child.style.float != Float::None
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
        { continue; }
        if child.style.is_block_level() && child.tag != "anonymous-block" {
            blocks = true;
        } else if is_atomic_inline_child(child, false) {
            inline = true;
        } else if matches!(child.used_display(), Display::Inline | Display::Contents)
            || child.tag == "anonymous-block"
        {
            let (child_blocks, child_inline, child_mixed) = split_inline_flow_summary(child);
            blocks |= child_blocks;
            inline |= child_inline;
            mixed |= child_mixed;
        }
        if mixed || (node.used_display() == Display::Inline && !node.is_atomic_inline_replaced() && blocks && inline) {
            return (blocks, inline, true);
        }
    }
    mixed |= node.used_display() == Display::Inline && !node.is_atomic_inline_replaced() && blocks && inline;
    (blocks, inline, mixed)
}

fn clear_split_paragraph_caches(node: &mut WebCore) {
    for child in node.effective_children_mut() {
        if matches!(child.style.position, Position::Absolute | Position::Fixed)
            || child.style.float != crate::types::Float::None
        { continue; }
        let inline = matches!(child.used_display(), Display::Inline | Display::Contents)
            && !child.is_atomic_inline_replaced();
        let anonymous = child.tag == "anonymous-block";
        if inline || anonymous {
            child.layout.line_cache.clear();
            child.layout.inline_runs.clear();
            clear_split_paragraph_caches(child);
        }
    }
}

#[cfg(test)]
mod split_flow_traversal_tests {
    use super::*;

    fn element(tag: &str, display: Display, text: &str) -> WebCore {
        let mut node = WebCore::new(tag);
        std::sync::Arc::make_mut(&mut node.style).display = display;
        node.text = text.into();
        node
    }

    #[test]
    fn block_in_inline_split_significant_whitespace_classification() {
        for (white_space, text, expected) in [
            (WhiteSpace::Normal, " \t\r\n\x0c", false),
            (WhiteSpace::Nowrap, " \t\n", false),
            (WhiteSpace::PreLine, " \t", false),
            (WhiteSpace::PreLine, "\n", true),
            (WhiteSpace::PreLine, "\r", true),
            (WhiteSpace::Pre, " ", true),
            (WhiteSpace::PreWrap, "\t", true),
            (WhiteSpace::BreakSpaces, " ", true),
            (WhiteSpace::Normal, "\u{a0}", true),
            (WhiteSpace::Nowrap, "\u{a0}", true),
            (WhiteSpace::Normal, "\u{2003}", true),
        ] {
            let mut owner = element("span", Display::Inline, text);
            std::sync::Arc::make_mut(&mut owner.style).white_space = white_space;
            owner.children.push(element("div", Display::Block, "block"));
            assert_eq!(has_split_inline_flow(&owner), expected, "{white_space:?}/{text:?}");
        }
    }

    #[test]
    fn block_in_inline_split_positive_classification_stops_before_large_tail() {
        let mut owner = element("span", Display::Inline, "prefix");
        owner.children.push(element("div", Display::Block, "block"));
        for _ in 0..2048 { owner.children.push(element("span", Display::Inline, "tail")); }
        SPLIT_FLOW_WORK.with(|work| work.set([0; 3]));
        assert!(has_split_inline_flow(&owner));
        assert_eq!(SPLIT_FLOW_WORK.with(|work| work.get()), [1, 2, 0]);
    }

    #[test]
    fn block_in_inline_split_flat_queries_are_single_linear_walks() {
        for mixed in [false, true] {
            for count in [16, 256, 2048] {
                let mut root = element("div", Display::Block, "");
                for _ in 0..count {
                    let mut child = element("span", Display::Inline, "P");
                    if mixed {
                        child.children.push(element("div", Display::Block, "excluded"));
                        child.children.push(element("#text", Display::Inline, "S"));
                    }
                    root.children.push(child);
                }
                let expected = if mixed { "PS" } else { "P" }.repeat(count);
                SPLIT_FLOW_WORK.with(|work| work.set([0; 3]));
                assert_eq!(collect_flat_text(&root), expected);
                let visits = 1 + count * if mixed { 3 } else { 1 };
                assert_eq!(SPLIT_FLOW_WORK.with(|work| work.get()), [0, 0, visits]);
                SPLIT_FLOW_WORK.with(|work| work.set([0; 3]));
                let step = if mixed { 2 } else { 1 };
                assert_eq!(flat_text_child_range(&root, root.children.last().unwrap()),
                    Some(((count - 1) * step, count * step)));
                assert_eq!(SPLIT_FLOW_WORK.with(|work| work.get()), [0, 0, visits]);
                let mut reference = String::new();
                if mixed { collect_flat_text_mode::<true>(&root, &mut reference, true, false); }
                else { collect_flat_text_mode::<false>(&root, &mut reference, true, false); }
                assert_eq!(expected, reference);
            }
        }
    }
}

#[cfg(test)]
mod nested_block_inline_ownership_tests {
    use super::*;
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;

    fn fixture(contents_depth: usize, rtl: bool, relative: bool) -> crate::types::Document {
        let mut html = format!(r#"<style>
            body {{ margin:0; font:16px/20px 'Rune Cache Fixture'; direction:{}; }}
            #frame {{ margin-left:23px; padding-top:31px; width:240px; }}
            #host {{ width:140px; }}
            .contents {{ display:contents; }}
            #link {{ color:black; text-decoration:none; {} }}
            #panel {{ padding:3px 5px; border-top:1px solid black; }}
            #headline {{ font-size:18px; line-height:22px; }}
            #caption {{ display:flex; gap:4px; padding-top:7px; font-size:12px; line-height:16px; }}
            #after {{ margin-top:9px; }}
            </style><div id=frame><div id=host>"#,
            if rtl { "rtl" } else { "ltr" },
            if relative { "position:relative;left:3px;top:5px;" } else { "" });
        for _ in 0..contents_depth { html.push_str("<span class=contents>"); }
        html.push_str("<a id=link href='/neutral'><div id=panel><div id=headline>HeadlineA neutral wrapping words</div><div id=caption><span>CaptionB</span><span>DetailD</span></div></div></a>");
        for _ in 0..contents_depth { html.push_str("</span>"); }
        html.push_str("</div><div id=after>AfterC</div></div>");
        crate::parse_html(&html)
    }

    fn dirty(node: &mut WebCore) {
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
        for child in &mut node.children { dirty(child); }
    }

    fn layout(renderer: &mut crate::Renderer, doc: &mut crate::types::Document, width: f32, scale: f32) {
        let host = crate::dom::query_selector_mut(&mut doc.root, "#host").unwrap();
        std::sync::Arc::make_mut(&mut host.style).width = CssLength::Px(width);
        dirty(&mut doc.root);
        doc.device_pixel_ratio = scale;
        doc.viewport_w = 420.0;
        doc.viewport_h = 320.0;
        let engine = renderer.layout_engine();
        engine.scale = scale;
        engine.viewport_h = 320.0;
        engine.layout_no_cascade(doc, 420.0);
    }

    fn assert_geometry(actual: &WebCore, expected: &WebCore) {
        let a = &actual.layout;
        let b = &expected.layout;
        assert_eq!((a.content_rect, a.padding_rect, a.border_rect, a.margin_rect),
            (b.content_rect, b.padding_rect, b.border_rect, b.margin_rect), "{} {:?}", actual.tag, actual.attributes.get("id"));
        assert_eq!([a.baseline, a.scroll_width, a.scroll_height,
            a.resolved_margin_top, a.resolved_margin_right, a.resolved_margin_bottom, a.resolved_margin_left,
            a.resolved_pad_top, a.resolved_pad_right, a.resolved_pad_bottom, a.resolved_pad_left,
            a.resolved_border_top, a.resolved_border_right, a.resolved_border_bottom, a.resolved_border_left,
            a.collapsed_margin_top, a.collapsed_margin_bottom].map(f32::to_bits),
            [b.baseline, b.scroll_width, b.scroll_height,
            b.resolved_margin_top, b.resolved_margin_right, b.resolved_margin_bottom, b.resolved_margin_left,
            b.resolved_pad_top, b.resolved_pad_right, b.resolved_pad_bottom, b.resolved_pad_left,
            b.resolved_border_top, b.resolved_border_right, b.resolved_border_bottom, b.resolved_border_left,
            b.collapsed_margin_top, b.collapsed_margin_bottom].map(f32::to_bits));
        assert_eq!(a.box_fragments, b.box_fragments);
        assert_eq!(a.line_cache.len(), b.line_cache.len());
        for (a, b) in a.line_cache.iter().zip(&b.line_cache) {
            assert_eq!((a.text_start, a.text_length, a.has_clamped_continuation),
                (b.text_start, b.text_length, b.has_clamped_continuation));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset].map(f32::to_bits));
            assert_eq!(a.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                b.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
            assert_eq!(format!("{:?}", a.visual_segments), format!("{:?}", b.visual_segments));
        }
    }

    fn text_commands(doc: &crate::types::Document) -> Vec<PaintCmd> {
        build_display_list(&doc.root, 420.0, 320.0).commands.into_iter()
            .filter(|command| matches!(command, PaintCmd::Text { .. })).collect()
    }

    fn assert_source_once(commands: &[PaintCmd]) {
        for source in ["HeadlineA", "CaptionB", "DetailD", "AfterC"] {
            assert_eq!(commands.iter().map(|command| match command {
                PaintCmd::Text { text, .. } => text.matches(source).count(),
                _ => 0,
            }).sum::<usize>(), 1, "{source} must have exactly one canonical paint source");
        }
    }

    #[test]
    fn nested_block_inline_ownership_contents_link_matches_direct_geometry_and_paint_once() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for scale in [1.0, 2.0] {
            for rtl in [false, true] {
                for relative in [false, true] {
                    let mut reference = fixture(0, rtl, relative);
                    layout(&mut renderer, &mut reference, 140.0, scale);
                    let expected = text_commands(&reference);
                    assert_source_once(&expected);
                    for depth in [1, 2, 3] {
                        let mut actual = fixture(depth, rtl, relative);
                        layout(&mut renderer, &mut actual, 140.0, scale);
                        let host = crate::dom::query_selector(&actual.root, "#host").unwrap();
                        assert!(collect_flat_text(host).is_empty(), "the link's text belongs to its own block paragraphs");
                        assert!(host.layout.inline_runs.is_empty());
                        let headline = crate::dom::query_selector(&actual.root, "#headline").unwrap();
                        assert!(!headline.layout.line_cache.is_empty(), "real text must still be laid out");
                        for id in ["frame", "host", "link", "panel", "headline", "caption", "after"] {
                            assert_geometry(crate::dom::query_selector(&actual.root, &format!("#{id}")).unwrap(),
                                crate::dom::query_selector(&reference.root, &format!("#{id}")).unwrap());
                        }
                        let commands = text_commands(&actual);
                        assert_source_once(&commands);
                        assert_eq!(commands, expected, "depth={depth} rtl={rtl} relative={relative} scale={scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn nested_block_inline_ownership_cold_and_repeated_resize_geometry_match() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for scale in [1.0, 2.0] {
            let seed = fixture(2, false, true);
            let mut warm = seed.clone();
            for width in [140.0, 90.0, 160.0, 90.0, 140.0, 140.0] {
                let mut cold = seed.clone();
                layout(&mut renderer, &mut cold, width, scale);
                layout(&mut renderer, &mut warm, width, scale);
                for id in ["frame", "host", "link", "panel", "headline", "caption", "after"] {
                    assert_geometry(crate::dom::query_selector(&warm.root, &format!("#{id}")).unwrap(),
                        crate::dom::query_selector(&cold.root, &format!("#{id}")).unwrap());
                }
                let commands = text_commands(&warm);
                assert_source_once(&commands);
                assert_eq!(commands, text_commands(&cold));
            }
        }
    }

    #[test]
    fn nested_block_inline_ownership_keeps_plain_and_out_of_flow_inline_text_semantics() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = crate::parse_html(r#"<style>
            body {margin:0;font:16px/20px 'Rune Cache Fixture'}
            #host {width:140px;position:relative}
            .contents {display:contents}
            #hidden {display:none}
            #positioned {position:absolute;top:60px}
            </style><div id=host><span class=contents><a id=plain href='/neutral'><span>PlainA</span><span id=hidden><div>HiddenB</div></span><span id=positioned><div>PositionedC</div></span></a></span></div>"#);
        layout(&mut renderer, &mut doc, 140.0, 1.0);
        let plain = crate::dom::query_selector(&doc.root, "#plain").unwrap();
        assert!(!inline_has_block_children(plain));
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
        assert_eq!(collect_flat_text(host), "PlainA");
        assert!(!host.layout.inline_runs.is_empty(), "ordinary inline text must remain in the enclosing paragraph");
        let commands = text_commands(&doc);
        for (source, expected) in [("PlainA", 1), ("HiddenB", 0), ("PositionedC", 1)] {
            assert_eq!(commands.iter().map(|command| match command {
                PaintCmd::Text { text, .. } => text.matches(source).count(), _ => 0,
            }).sum::<usize>(), expected, "{source}");
        }
    }
}

#[cfg(test)]
mod block_in_inline_split_tests {
    use super::*;
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;

    fn source(depth: usize, rtl: bool, decorated: bool) -> String {
        let mut html = format!(r#"<style>
            body {{ margin:0; font:16px/20px 'Rune Cache Fixture'; direction:{}; }}
            .flow {{ width:100%; }}
            .block {{ height:32px; margin:0; }}
            .segment {{ margin:0; }}
            {}</style><div id=actual class=flow><span id=a-before>BeforeA</span> "#,
            if rtl { "rtl" } else { "ltr" },
            if decorated { ".owner{line-height:28px;padding:7px 5px;border:3px solid black}.inner{line-height:24px}" }
                else { "" });
        for index in 0..depth {
            html.push_str(if index == 0 { "<span id=owner class=owner>" } else { "<span class=inner>" });
        }
        html.push_str("<span id=a-prefix>InnerB</span><div id=a-block class=block>BlockC</div><span id=a-suffix>InnerD</span>");
        for _ in 0..depth { html.push_str("</span>"); }
        html.push_str(" <span id=a-after>AfterE</span></div>");
        html.push_str("<div id=reference class=flow><div class=segment><span id=r-before>BeforeA</span> <span><span id=r-prefix>InnerB</span></span></div><div id=r-block class=block>BlockC</div><div class=segment><span><span id=r-suffix>InnerD</span></span> <span id=r-after>AfterE</span></div></div>");
        html
    }

    fn layout(renderer: &mut crate::Renderer, doc: &mut crate::types::Document, width: f32) {
        let engine = renderer.layout_engine();
        engine.viewport_h = 1200.0;
        engine.layout(doc, width);
    }

    fn node<'a>(doc: &'a crate::types::Document, id: &str) -> &'a WebCore {
        crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
    }

    fn relative_rect(rect: Rect, origin: Rect) -> Rect {
        Rect::new(rect.x - origin.x, rect.y - origin.y, rect.w, rect.h)
    }

    fn near(actual: f32, expected: f32, context: &str) {
        assert!((actual - expected).abs() < 0.01, "{context}: {actual} != {expected}");
    }

    fn assert_reference(doc: &crate::types::Document) {
        let actual = node(doc, "actual").layout.content_rect;
        let reference = node(doc, "reference").layout.content_rect;
        near(actual.h, reference.h, "anonymous paragraph total height");
        for suffix in ["before", "prefix", "block", "suffix", "after"] {
            let a = relative_rect(node(doc, &format!("a-{suffix}")).layout.border_rect, actual);
            let r = relative_rect(node(doc, &format!("r-{suffix}")).layout.border_rect, reference);
            for (actual, expected) in [a.x, a.y, a.w, a.h].into_iter().zip([r.x, r.y, r.w, r.h]) {
                near(actual, expected, suffix);
            }
        }
    }

    fn assert_paint_once(root: &WebCore) {
        let commands = build_display_list(root, 640.0, 1200.0).commands;
        for token in ["BeforeA", "InnerB", "BlockC", "InnerD", "AfterE"] {
            let count: usize = commands.iter().map(|command| match command {
                PaintCmd::Text { text, .. } => text.matches(token).count(),
                _ => 0,
            }).sum();
            assert_eq!(count, 1, "canonical paint source {token}");
        }
    }

    #[test]
    fn block_in_inline_split_nested_text_matches_anonymous_paragraphs_ltr_rtl() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for rtl in [false, true] {
            for depth in [1, 3] {
                for width in [96.0, 240.0] {
                    let mut doc = crate::parse_html(&source(depth, rtl, false));
                    layout(&mut renderer, &mut doc, width);
                    assert_paint_once(node(&doc, "actual"));
                    assert_reference(&doc);
                }
            }
        }
    }

    #[test]
    fn block_in_inline_split_decorated_edges_do_not_become_atomic_line_height() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for rtl in [false, true] {
            let mut doc = crate::parse_html(&source(2, rtl, true));
            layout(&mut renderer, &mut doc, 480.0);
            let host = node(&doc, "actual").layout.content_rect;
            let block = node(&doc, "a-block").layout.border_rect;
            // CSS2 9.2.1.1 splits inline ancestors; 10.6.1 excludes their
            // vertical padding/borders from line-height calculations.
            near(block.y - host.y, 28.0, "preceding anonymous line");
            near(block.w, host.w, "block containing width excludes inline edges");
            near(host.h, 28.0 + 32.0 + 28.0, "split line/block/line flow");
            let fragments = &node(&doc, "owner").layout.box_fragments;
            assert!(fragments.len() >= 2, "both inline continuations need owner fragments");
            assert!(fragments.iter().any(|rect| rect.y < block.y));
            assert!(fragments.iter().any(|rect| rect.bottom() > block.bottom()),
                "following continuation may paint vertical padding above its line");
            assert_paint_once(node(&doc, "actual"));
        }
    }

    #[test]
    fn block_in_inline_split_cold_warm_resize_preserves_source_and_geometry() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for rtl in [false, true] {
            let html = source(3, rtl, false);
            let mut warm = crate::parse_html(&html);
            for width in [240.0, 96.0, 180.0, 96.0, 240.0, 240.0] {
                let mut cold = crate::parse_html(&html);
                layout(&mut renderer, &mut cold, width);
                layout(&mut renderer, &mut warm, width);
                for id in ["actual", "owner", "a-before", "a-prefix", "a-block", "a-suffix", "a-after"] {
                    let a = node(&warm, id);
                    let b = node(&cold, id);
                    assert_eq!(a.layout.border_rect, b.layout.border_rect, "cold/warm {id}/{width}");
                    assert_eq!(a.layout.box_fragments, b.layout.box_fragments, "fragments {id}/{width}");
                }
                assert_paint_once(node(&warm, "actual"));
                assert_reference(&warm);
            }
        }
    }

    #[test]
    fn block_in_inline_split_empty_edges_consecutive_blocks_have_no_phantom_lines() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for rtl in [false, true] {
            let html = format!(r#"<style>
                body {{ margin:0; font:16px/20px 'Rune Cache Fixture'; direction:{}; }}
                #media {{ height:152px; }} #content {{ margin-top:12px; height:80px; }}
                #positioned {{ position:absolute; top:0; height:7px; }}
                </style><div id=host><span id=outer> <span><div id=media></div></span>
                <span id=positioned></span> <div id=content></div> </span></div>"#,
                if rtl { "rtl" } else { "ltr" });
            let mut doc = crate::parse_html(&html);
            for width in [227.0, 96.0, 227.0] {
                layout(&mut renderer, &mut doc, width);
                let media = node(&doc, "media").layout.border_rect;
                let content = node(&doc, "content").layout.border_rect;
                near(content.y - media.bottom(), 12.0, "adjoining blocks through inline owners");
                near(node(&doc, "host").layout.content_rect.h, 244.0, "empty inline edges");
            }
        }
    }

    #[test]
    fn block_in_inline_split_out_of_flow_descendants_do_not_split_text() {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        for position in ["absolute", "fixed"] {
            let html = format!(r#"<style>
                body {{ margin:0; font:16px/20px 'Rune Cache Fixture'; }}
                #positioned {{ position:{position}; top:80px; height:32px; }}
                </style><div id=host>BeforeA<span id=owner>InnerB
                <div id=positioned>BlockC</div>InnerD</span>AfterE</div>"#);
            let mut doc = crate::parse_html(&html);
            layout(&mut renderer, &mut doc, 480.0);
            assert!(!has_in_flow_block_children(node(&doc, "owner")));
            near(node(&doc, "host").layout.content_rect.h, 20.0, "out-of-flow block must not break line");
            assert_paint_once(node(&doc, "host"));
        }
    }
}

fn is_atomic_inline_child(node: &WebCore, inline_with_block_children: bool) -> bool {
    // Item offsets and paint/caret text must exclude the same atomic children.
    !node.is_text_node() && node.tag != "br" && (matches!(
        node.used_display(), Display::InlineBlock | Display::InlineFlex | Display::InlineGrid,
    ) || inline_with_block_children || is_atomic_inline_replaced(node))
}

/// Recursively walk inline children and pre-layout any nested inline-block
/// elements (e.g. `<input>` inside `<label>`).  This ensures that when
/// `collect_items` encounters an `InlineBlock`, its `margin_rect` is non-zero
/// so the item gets the correct advance width and ascent.
pub(super) fn has_percentage_width_table_child(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::InlineBlock)
        && node.effective_children().iter().any(|child| {
            !matches!(child.used_display(), Display::None)
                && !matches!(child.style.position, Position::Absolute | Position::Fixed)
                && matches!(child.style.float, Float::None)
                && matches!(child.used_display(), Display::Table)
                && child.style.width.has_percentage()
        })
}

fn prelayout_nested_inline_blocks(
    engine: &LayoutEngine,
    node: &mut WebCore,
    content_w: f32,
    avail_h: Option<f32>,
    font_px: f32,
    root_font_px: f32,
) {
    #[cfg(test)]
    if CONTENTS_PREPARATION_RECORD.with(|flag| flag.get()) {
        CONTENTS_PREPARATION_INPUTS.with(|inputs| inputs.borrow_mut().push((node.node_id,
            [content_w, font_px, root_font_px].map(f32::to_bits), avail_h.map(f32::to_bits))));
    }
    let recurse_atomic = matches!(node.used_display(), Display::Inline | Display::Contents);
    let children = node.effective_children_mut();
    for ci in 0..children.len() {
        #[cfg(test)]
        record_contents_preparation_work(0);
        if matches!(children[ci].used_display(), Display::None) {
            clear_layout_subtree(&mut children[ci]);
            continue;
        }
        if matches!(
            children[ci].style.position,
            Position::Absolute | Position::Fixed
        ) {
            continue;
        }
        if !matches!(children[ci].style.float, crate::types::Float::None) {
            let child_constraints = match avail_h {
                Some(h) => Constraints::with_height(content_w, h, 0.0, 0.0, font_px, root_font_px),
                None => Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px),
            };
            engine.layout_box(&mut children[ci], &child_constraints);
            if children[ci].style.width.is_auto()
                && !children[ci].skips_contents()
                && children[ci].used_display() != Display::Table
            {
                let max_line_w = children[ci]
                    .layout
                    .line_cache
                    .iter()
                    .map(|l| l.width)
                    .fold(0.0_f32, f32::max);
                #[cfg(test)]
                record_contents_preparation_work(1);
                let max_content_w = engine.max_content_width(&children[ci], font_px, root_font_px);
                let intrinsic_w = shrink_to_fit_intrinsic_width(max_line_w, max_content_w);
                let fc = &children[ci];
                let shrink_w = intrinsic_w
                    + fc.layout.resolved_pad_left
                    + fc.layout.resolved_pad_right
                    + fc.layout.resolved_border_left
                    + fc.layout.resolved_border_right
                    + fc.layout.resolved_margin_left
                    + fc.layout.resolved_margin_right;
                if shrink_w > 0.0
                    && (shrink_w < content_w
                        || matches!(
                            children[ci].style.white_space,
                            WhiteSpace::Nowrap | WhiteSpace::Pre
                        ))
                {
                    let shrink_constraints = shrink_to_fit_constraints(
                        engine, &children[ci], content_w, shrink_w, avail_h, font_px, root_font_px,
                    );
                    engine.layout_box(&mut children[ci], &shrink_constraints);
                }
            }
            continue;
        }
        if matches!(
            children[ci].used_display(),
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ) || is_atomic_inline_replaced(&children[ci])
        {
            // When called from the top-level (block container), direct inline-block
            // children are already handled by the step 0 loop in layout_inline_block().
            // Only lay out here in the recursive case (node is an inline wrapper,
            // e.g. span > a > img where this function was called on the <a>).
            if recurse_atomic {
                let child_constraints = match avail_h {
                    Some(h) => {
                        Constraints::with_height(content_w, h, 0.0, 0.0, font_px, root_font_px)
                    }
                    None => Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px),
                };
                engine.layout_box(&mut children[ci], &child_constraints);
                if children[ci].style.width.is_auto()
                    && !children[ci].skips_contents()
                    && !has_percentage_width_table_child(&children[ci])
                {
                    let max_line_w = children[ci]
                        .layout
                        .line_cache
                        .iter()
                        .map(|l| l.width)
                        .fold(0.0_f32, f32::max);
                    #[cfg(test)]
                    record_contents_preparation_work(1);
                    let max_content_w =
                        engine.max_content_width(&children[ci], font_px, root_font_px);
                    let intrinsic_w = shrink_to_fit_intrinsic_width(max_line_w, max_content_w);
                    let gc = &children[ci];
                    let shrink_w = intrinsic_w
                        + gc.layout.resolved_pad_left
                        + gc.layout.resolved_pad_right
                        + gc.layout.resolved_border_left
                        + gc.layout.resolved_border_right
                        + gc.layout.resolved_margin_left
                        + gc.layout.resolved_margin_right;
                    if (shrink_w > 0.0 || !is_atomic_inline_replaced(&children[ci]))
                        && (shrink_w < content_w
                            || matches!(
                                children[ci].style.white_space,
                                WhiteSpace::Nowrap | WhiteSpace::Pre
                            ))
                    {
                        let shrink_constraints = shrink_to_fit_constraints(
                            engine, &children[ci], content_w, shrink_w, avail_h, font_px, root_font_px,
                        );
                        engine.layout_box(&mut children[ci], &shrink_constraints);
                    }
                }
            }
            continue;
        }
        // Block-in-inline wrappers are laid out as a unit by the direct-child
        // pass. Moving their descendants first corrupts the cached subtree
        // coordinates if that unit can subsequently reuse its layout.
        if children[ci].used_display() == Display::Inline
            && has_in_flow_block_children(&children[ci])
        {
            if recurse_atomic {
                let child_constraints = match avail_h {
                    Some(h) => Constraints::with_height(content_w, h, 0.0, 0.0, font_px, root_font_px),
                    None => Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px),
                };
                engine.layout_box(&mut children[ci], &child_constraints);
            }
            continue;
        }
        if matches!(
            children[ci].used_display(),
            Display::Inline | Display::Contents
        ) {
            let child_font_px = children[ci].style.font_size_px(font_px, root_font_px);
            prelayout_nested_inline_blocks(
                engine,
                &mut children[ci],
                content_w,
                avail_h,
                child_font_px,
                root_font_px,
            );
        }
    }
}

#[cfg(test)]
thread_local! {
    static CONTENTS_PREPARATION_BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTENTS_PREPARATION_RECORD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTENTS_PREPARATION_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static CONTENTS_PREPARATION_INPUTS: std::cell::RefCell<Vec<(u32, [u32; 3], Option<u32>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn record_contents_preparation_work(index: usize) {
    if CONTENTS_PREPARATION_RECORD.with(|flag| flag.get()) {
        CONTENTS_PREPARATION_WORK.with(|work| {
            let mut counts = work.get(); counts[index] += 1; work.set(counts);
        });
    }
}

pub(super) fn wraps_nested_block_flow(node: &WebCore) -> bool {
    block_flow_wrapper_facts(node).1
}

pub(super) fn block_flow_wrapper_facts(node: &WebCore) -> (bool, bool) {
    let only = wraps_only_block_flow(node);
    let nested = only && node.effective_children().iter().any(|child| {
        child.used_display() == Display::Inline && wraps_only_block_flow(child)
    });
    (only, nested)
}

pub(super) fn wraps_only_block_flow(node: &WebCore) -> bool {
    #[cfg(test)]
    block_flow_query_probe::visit(node.node_id);
    if node.used_display() != Display::Inline || node.is_atomic_inline_replaced()
        || !node.inline_text_source().chars().all(|ch| ch.is_ascii_whitespace())
        || !node.style.before_content.is_empty() || !node.style.after_content.is_empty()
        || node.style.contain_layout
        || !matches!(node.style.overflow_x, Overflow::Visible)
        || !matches!(node.style.overflow_y, Overflow::Visible)
    {
        return false;
    }
    let mut has_content = false;
    for child in node.effective_children() {
        if matches!(child.used_display(), Display::None)
            || matches!(child.style.position, Position::Absolute | Position::Fixed)
            || child.is_text_node() && child.text.chars().all(|ch| ch.is_ascii_whitespace())
        {
            continue;
        }
        if !matches!(child.style.float, crate::types::Float::None)
            || !(child.style.is_block_level() || wraps_only_block_flow(child))
        {
            return false;
        }
        has_content = true;
    }
    has_content
}

#[cfg(test)]
pub(super) mod block_flow_query_probe {
    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static VISITS: std::cell::RefCell<Option<Vec<u32>>> = const { std::cell::RefCell::new(None) };
    }
    pub(crate) struct Scope(bool, Option<Vec<u32>>);
    impl Scope {
        pub(crate) fn enter(reference: bool) -> Self {
            Self(REFERENCE.with(|flag| flag.replace(reference)),
                VISITS.with(|visits| visits.replace(Some(Vec::new()))))
        }
        pub(crate) fn visits(&self) -> Vec<u32> {
            VISITS.with(|visits| visits.borrow().as_ref().unwrap().clone())
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            REFERENCE.with(|flag| flag.set(self.0));
            VISITS.with(|visits| *visits.borrow_mut() = self.1.take());
        }
    }
    pub(crate) fn reference() -> bool { REFERENCE.with(|flag| flag.get()) }
    pub(super) fn visit(id: u32) {
        VISITS.with(|visits| {
            if let Some(visits) = visits.borrow_mut().as_mut() { visits.push(id); }
        });
    }
}

pub(crate) fn has_in_flow_block_children(node: &WebCore) -> bool {
    node.effective_children().iter().any(|c| {
        if matches!(c.used_display(), Display::None) {
            return false;
        }
        if matches!(c.used_display(), Display::Contents) {
            return has_in_flow_block_children(c);
        }
        let in_flow = matches!(
            c.style.position,
            Position::Static | Position::Relative | Position::Sticky
        ) && matches!(c.style.float, crate::types::Float::None);
        in_flow && (c.style.is_block_level()
            || matches!(c.used_display(), Display::Inline)
                && has_in_flow_block_children(c))
    })
}

#[cfg(test)]
mod saved_azure_page_local_tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    thread_local! {
        static ACTIVE: Cell<bool> = const { Cell::new(false) };
        static MISMATCHES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record_if_invalid(node: &WebCore, split: bool, total: usize,
        flat: &str, start: usize, end: usize, items: &[InlineItem], runs: &[InlineRun]) {
        if !ACTIVE.with(Cell::get) || flat.get(start..end).is_some() { return; }
        MISMATCHES.with(|records| {
            let mut records = records.borrow_mut();
            if records.len() >= 32 { return; }
            let spans: Vec<_> = items.iter().filter_map(|item| match &item.kind {
                InlineItemKind::Text { text_start, text_len, path, .. } =>
                    Some((*text_start, *text_len, path)),
                _ => None,
            }).collect();
            let run_spans: Vec<_> = runs.iter().map(|run|
                (run.text_offset, run.length, &run.path)).collect();
            records.push(format!(
                "owner={} tag={:?} id={:?} class={:?} split={} total_item_bytes={} flat_bytes={} line={}..{} own={:?} before={:?} after={:?} line_items={:?} runs={:?} flat_tail={:?}",
                node.node_id, node.tag, node.attributes.get("id"), node.attributes.get("class"),
                split, total, flat.len(), start, end,
                node.text.chars().take(180).collect::<String>(), node.style.before_content,
                node.style.after_content, spans, run_spans,
                flat.chars().rev().take(120).collect::<String>().chars().rev().collect::<String>()));
        });
    }

    struct Capture(bool);
    impl Capture {
        fn enter() -> Self {
            MISMATCHES.with(|records| records.borrow_mut().clear());
            Self(ACTIVE.with(|active| active.replace(true)))
        }
    }
    impl Drop for Capture {
        fn drop(&mut self) { ACTIVE.with(|active| active.set(self.0)); }
    }

    #[test]
    #[ignore = "requires local websites/microsoftazure.html and saved CSS; filesystem-only diagnostic"]
    fn saved_azure_full_page_local_css_has_complete_inline_source_across_widths() {
        let path = std::env::var_os("WEBCORE_SAVED_AZURE_HTML").map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("websites/microsoftazure.html"));
        let path = path.canonicalize().expect("saved Azure HTML missing");
        let root = path.parent().unwrap().to_path_buf();
        let html = std::fs::read_to_string(&path).expect("read exact saved HTML");
        let base = reqwest::Url::from_file_path(&path).unwrap().to_string();
        let mut css_source_shape = None;

        for scale in [1.0, 2.0] {
            let requests = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
            let seen = requests.clone();
            let allowed = root.clone();
            let loader: crate::StylesheetLoader = Arc::new(move |url| {
                // This is the ONLY stylesheet transport, including @import.
                // No network fallback, basename guessing or altered CSS bytes.
                let result = (|| {
                    let file = if std::path::Path::new(url).is_absolute() {
                        std::path::PathBuf::from(url)
                    } else {
                        let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
                        if parsed.scheme() != "file" { return Err(format!("network CSS denied: {url}")); }
                        parsed.to_file_path().map_err(|_| format!("invalid file URL: {url}"))?
                    };
                    let file = file.canonicalize().map_err(|error| format!("{url}: {error}"))?;
                    if !file.starts_with(&allowed) { return Err(format!("CSS outside saved tree denied: {url}")); }
                    std::fs::read_to_string(file).map_err(|error| error.to_string())
                })();
                seen.lock().unwrap().push((url.into(), result.is_ok()));
                result
            });
            let mut renderer = crate::Renderer::new();
            renderer.set_scale(scale);
            // Parse and assemble exact local CSS BEFORE the first geometry pass,
            // so the capture can identify the very first failing owner. Existing
            // internal loader boundary; images disabled and no initial layout.
            let mut doc = crate::load_html_with_resource_loaders_and_initial_layout(
                &html, &base, 1280.0, 800.0, renderer.component_registry.clone(),
                None, Some(loader), None, Some(Arc::new(|_| None)),
                false, true, false, Duration::from_secs(60), false, None);
            let deadline = Instant::now() + Duration::from_secs(60);
            while doc.pending_stylesheets.is_some() {
                doc.poll_pending_stylesheets_budgeted(usize::MAX, Duration::ZERO);
                assert!(Instant::now() < deadline, "local CSS assembly timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
            let requests = requests.lock().unwrap().clone();
            let shape = (doc.stylesheet.rules.len(), doc.stylesheet.font_faces.len(),
                doc.linked_stylesheets.len());
            if let Some(expected) = css_source_shape {
                assert_eq!(shape, expected, "cached CSS must retain the complete saved source");
            } else {
                assert!(requests.iter().any(|(_, ok)| *ok), "must load actual saved CSS: {requests:#?}");
                css_source_shape = Some(shape);
            }
            assert!(requests.iter().all(|(url, ok)| *ok
                || !(url.starts_with("file:") || std::path::Path::new(url).is_absolute())),
                "required local stylesheet missing/unreadable: {requests:#?}");
            eprintln!("saved Azure local CSS outcomes DPR={scale}: {requests:#?}");
            // Remote font fetching has no injectable transport in this API.
            // Seed its EXISTING failed-source set for network font URLs only;
            // do not strip or rewrite CSS. Local/data fonts remain supported.
            // This deliberately does NOT claim cached-webfont parity with GUI.
            for width in [1280.0, 1024.0, 800.0, 640.0, 390.0, 1440.0, 1280.0] {
                doc.reevaluate_stylesheet_media(width, 800.0);
                let mut blocked_fonts = 0;
                {
                    let engine = renderer.layout_engine();
                    engine.viewport_w = width;
                    engine.viewport_h = 800.0;
                    engine.scale = scale;
                    for face in &doc.stylesheet.font_faces {
                        let sources = if face.sources.is_empty() {
                            crate::css::font_face::parse_font_face_sources(&face.src)
                        } else { face.sources.clone() };
                        for source in sources {
                            if let crate::css::FontFaceSourceKind::Url(url) = source.kind {
                                let clean = url.split('#').next().unwrap_or(&url);
                                let resolved = crate::html::resolve_url(clean, &doc.base_url);
                                if resolved.starts_with("http://") || resolved.starts_with("https://") {
                                    engine.failed_font_sources.insert(resolved);
                                    blocked_fonts += 1;
                                }
                            }
                        }
                    }
                    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                }
                let _capture = Capture::enter();
                eprintln!("saved Azure layout DPR={scale} width={width}; blocked remote font declarations={blocked_fonts}");
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let deadline = Instant::now() + Duration::from_secs(60);
                    loop {
                        renderer.layout_engine().layout(&mut doc, width);
                        if !renderer.layout_engine().has_pending_fonts() { break; }
                        while renderer.layout_engine().has_pending_fonts() {
                            renderer.layout_engine().poll_pending_fonts_budgeted(
                                usize::MAX, Duration::ZERO);
                            assert!(Instant::now() < deadline, "saved local fonts timed out");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                    }
                }));
                let failures = MISMATCHES.with(|records| records.borrow().clone());
                assert!(result.is_ok(), "layout panicked DPR={scale} width={width}; invalid source owners={failures:#?}");
                assert!(failures.is_empty(), "upstream source mismatch DPR={scale} width={width}: {failures:#?}");
                let mut lines = 0;
                let mut carets = 0;
                let mut pending = vec![&doc.root];
                while let Some(node) = pending.pop() {
                    for line in &node.layout.line_cache {
                        if line.text_length != 0 {
                            lines += 1;
                            if !line.char_x.is_empty() {
                                assert_eq!(line.char_x.len(), line.text_length + 1,
                                    "incomplete published caret table: owner={} tag={} id={:?} width={width}",
                                    node.node_id, node.tag, node.attributes.get("id"));
                            }
                            carets += line.char_x.len();
                        }
                    }
                    pending.extend(node.effective_children());
                }
                assert!(lines > 10 && carets > 100, "full-page text coverage must be nonvacuous");
                assert!(!renderer.layout_engine().has_pending_fonts(), "no unblocked async font work");
            }
        }
    }
}

#[cfg(test)]
mod generated_suffix_caret_provenance_tests {
    use super::*;

    #[test]
    fn caret_source_range_must_not_publish_a_partial_table() {
        let mut fonts = cache_test_font_system(false);
        for prefix in [0, 17] {
            let flat = format!("{}{}", "p".repeat(prefix), "a".repeat(252));
            let run = InlineRun { text_offset: prefix, length: 258,
                style: ComputedStyle::default(), path: Vec::new(), metrics: None };
            let mut line = LayoutLine { text_start: prefix, text_length: 258,
                char_x: vec![99.0], char_x_key: 42, ..Default::default() };
            fill_char_x_for_line(&mut fonts, &flat, &[run], &mut line, 1.0, 16.0);
            assert!(line.char_x.is_empty(), "must reject missing six source bytes, not return 253 positions");
            assert_eq!(line.char_x_key, 0);
            assert_eq!((line.text_start, line.text_length), (prefix, 258),
                "do not silently rewrite declared item provenance");
        }
    }

    #[test]
    fn generated_and_direct_text_roots_keep_after_alias_source_and_carets_complete() {
        let mut fonts = cache_test_font_system(false);
        for tag in ["::before", "::after", "::marker", "#text"] {
            for unicode in [false, true] {
                for suffix_mode in 0..3 {
                    let mut root = WebCore::new(tag);
                    root.node_id = 1;
                    root.text = if unicode { format!("{}a ", "\u{e9}".repeat(125)) }
                        else { format!("{} ", "a".repeat(251)) };
                    assert_eq!(root.text.len(), 252);
                    let style = std::sync::Arc::make_mut(&mut root.style);
                    style.display = Display::Block;
                    style.font_family = "Rune Cache Fixture".into();
                    style.font_size = CssLength::Px(16.0);
                    style.white_space = WhiteSpace::Nowrap;
                    style.after_content = "suffix".into();
                    let mut suffix_style = style.clone();
                    suffix_style.display = if suffix_mode == 1 { Display::None } else { Display::Inline };
                    suffix_style.position = if suffix_mode == 2 { Position::Absolute } else { Position::Static };
                    style.after_style = Some(Box::new(suffix_style));
                    let expected = format!("{}{}", root.text, if suffix_mode == 0 { "suffix" } else { "" });
                    assert_eq!(collect_flat_text(&root), expected, "query source tag={tag}");
                    for split in [false, true] {
                        let mut flat = String::new();
                        if split { collect_flat_text_mode::<true>(&root, &mut flat, true, false); }
                        else { collect_flat_text_mode::<false>(&root, &mut flat, true, false); }
                        assert_eq!(flat, expected, "layout source tag={tag}, split={split}");
                    }
                    let mut doc = crate::parse_html("");
                    doc.root = root;
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut fonts);
                    engine.viewport_h = 200.0;
                    engine.layout_geometry(&mut doc, 3000.0, 16.0);
                    assert!(!doc.root.layout.line_cache.is_empty(), "must lay out actual text");
                    let flat = collect_flat_text(&doc.root);
                    let mut max_end = 0;
                    for line in &doc.root.layout.line_cache {
                        let end = line.text_start.checked_add(line.text_length).unwrap();
                        assert!(flat.get(line.text_start..end).is_some());
                        assert_eq!(line.char_x.len(), line.text_length + 1,
                            "every retained nonempty caret table covers its entire declared range");
                        assert!(line.char_x.iter().all(|x| x.is_finite()));
                        max_end = max_end.max(end);
                    }
                    if suffix_mode == 0 {
                        assert_eq!(max_end, 258, "suffix bytes must be retained, not clipped away");
                        assert_eq!(flat.len(), 258);
                    } else {
                        assert!(max_end <= 252);
                    }
                }
            }
        }
    }
}
