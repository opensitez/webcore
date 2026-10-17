use cosmic_text::{Attrs, AttrsOwned, Font, FontMatchKey, FontSystem, Weight};
use std::sync::{Arc, Weak};
use webcanvas::fonts::{FontSynthesis, GlyphRasterOptions};

const INTERNAL_FAMILY: &str = "\0webcore-face:";

/// The request before CSS face binding changes the backend weight/style.
/// Numeric precision remains that of the current font matching API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FontRequest {
    pub weight: Weight,
    pub style: cosmic_text::Style,
    pub synthesis: FontSynthesis,
}

impl FontRequest {
    pub(crate) fn from_attrs(attrs: &Attrs<'_>, synthesis: FontSynthesis) -> Self {
        Self { weight: attrs.weight, style: attrs.style, synthesis }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FaceCapabilitySource {
    Installed,
    CssDescriptor,
}

/// Declared CSS capabilities are independent of the physical font instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FaceCapabilities {
    pub source: FaceCapabilitySource,
    pub weight_range: [f32; 2],
    pub style: cosmic_text::Style,
    pub weight_axis: Option<[f32; 2]>,
    pub auto_weight: bool,
}

impl FaceCapabilities {
    fn from_face(face: &fontdb::FaceInfo, declaration: Option<&crate::css::FontFaceDecl>,
        weight_axis: Option<(f32, f32)>) -> Self {
        let weight_axis = weight_axis.map(|(min, max)| [min, max]);
        let Some(declaration) = declaration else {
            let weight = f32::from(face.weight.0);
            return Self { source: FaceCapabilitySource::Installed,
                weight_range: weight_axis.unwrap_or([weight, weight]), style: face.style,
                weight_axis, auto_weight: false };
        };
        let normal = f32::from(Weight::NORMAL.0);
        let raw = declaration.weight.as_deref();
        let auto_weight = raw.is_some_and(|value| crate::css::syntax::keyword_eq(value, "auto"));
        // FontFaceDecl stores checked, normalized descriptor components.
        let values: Option<Vec<_>> = raw.into_iter().flat_map(str::split_whitespace)
            .map(crate::css::font::parse_absolute_font_weight_number).collect();
        let weight_range = match values.as_deref() {
            Some([value]) => [*value, *value],
            Some([min, max]) => [min.min(*max), min.max(*max)],
            _ => [normal, normal],
        };
        let style = declaration.style.as_deref()
            .and_then(|value| crate::css::font_face::normalize_font_style(value, true))
            .map_or(cosmic_text::Style::Normal, |value| match value.split_whitespace().next() {
                Some("italic") => cosmic_text::Style::Italic,
                Some("oblique") => cosmic_text::Style::Oblique,
                _ => cosmic_text::Style::Normal,
            });
        Self { source: FaceCapabilitySource::CssDescriptor, weight_range, style,
            weight_axis, auto_weight }
    }

    fn missing_bold(self, requested: Weight) -> bool {
        let bold = f32::from(Weight::SEMIBOLD.0);
        if f32::from(requested.0) < bold || self.weight_range[1] >= bold { return false; }
        // An auto descriptor does not clamp a real variable weight instance.
        let supplied_by_axis = self.auto_weight && self.weight_axis.is_some_and(|range|
            (range[0]..=range[1]).contains(&f32::from(requested.0)));
        !supplied_by_axis
    }

    fn raster_options(self, request: FontRequest) -> GlyphRasterOptions {
        request.synthesis.resolve(self.missing_bold(request.weight),
            request.style != cosmic_text::Style::Normal && self.style == cosmic_text::Style::Normal,
            request.style)
    }
}

#[derive(Clone)]
pub(crate) struct ResolvedFace {
    pub physical_face_id: fontdb::ID,
    pub shaping_face_id: fontdb::ID,
    pub physical_weight: Weight,
    pub physical_style: cosmic_text::Style,
    pub bound_attrs: AttrsOwned,
    pub request: FontRequest,
    pub capabilities: FaceCapabilities,
    pub missing_bold: bool,
    pub missing_style: bool,
    pub raster_options: GlyphRasterOptions,
}

/// Resolve once per shaped face, not per painted glyph. Selected bindings retain
/// descriptor provenance even when the backend uses an internal alias ID.
pub(crate) fn resolve_glyph_face<'a>(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    request: FontRequest,
    selected: impl IntoIterator<Item = &'a ResolvedFace>,
) -> Option<GlyphRasterOptions> {
    for face in selected {
        if id == face.physical_face_id || id == face.shaping_face_id {
            return Some(face.capabilities.raster_options(request));
        }
    }
    let mut face = fonts.db().face(id)?.clone();
    // Internal aliases encode only matching identity, never synthesis policy.
    // Recover the original registration for an alias used as a true fallback.
    if let Some((name, _)) = face.families.first().filter(|(name, _)| name.starts_with(INTERNAL_FAMILY)) {
        if let Some(original) = fonts.db().faces().find(|candidate|
            name.starts_with(&format!("{INTERNAL_FAMILY}{:?}:", candidate.id))) {
            face = original.clone();
        }
    }
    let metadata = declaration(fonts, face.id, face.weight);
    let axis = fonts.db().with_face_data(face.id, |data, index|
        swash::FontRef::from_index(data, index as usize).and_then(|font|
            font.variations().find_by_tag(swash::Tag::from_be_bytes(*b"wght"))
                .map(|axis| (axis.min_value(), axis.max_value())))).flatten();
    Some(FaceCapabilities::from_face(&face,
        metadata.as_ref().map(|(declaration, _, _)| declaration), axis).raster_options(request))
}

/// Installed-family policies, separate from CSS grammar. Incomplete generics
/// can have no match; callers must then continue the authored family stack.
pub(crate) fn generic_family_candidates(
    family: &crate::css::font::ParsedFontFamily,
) -> Option<&'static [&'static str]> {
    use crate::css::font::ScriptGenericFamily::*;
    if family.quoted { return None; }
    if let Some(generic) = family.script_generic {
        return Some(match generic {
            Fangsong => &["FangSong", "STFangsong", "FangSong_GB2312"],
            Kai => &["KaiTi", "Kaiti SC", "Kaiti TC", "STKaiti", "DFKai-SB"],
            KhmerMul => &["Khmer OS Moul", "Khmer OS Muol Light"],
            Nastaliq => &["Noto Nastaliq Urdu", "Urdu Typesetting", "Jameel Noori Nastaleeq"],
        });
    }
    match family.name.as_str() {
        "fangsong" => Some(&["FangSong", "STFangsong", "FangSong_GB2312"]),
        "math" => Some(&["Cambria Math", "STIX Two Math", "Latin Modern Math",
            "TeX Gyre Termes Math", "TeX Gyre Pagella Math", "STIX Math"]),
        #[cfg(target_os = "macos")]
        "ui-serif" => Some(&["New York", "NewYork"]),
        #[cfg(target_os = "macos")]
        "ui-sans-serif" => Some(&["System Font", ".AppleSystemUIFont", "SF Pro Text"]),
        #[cfg(target_os = "macos")]
        "ui-monospace" => Some(&["SF Mono", "SFMono"]),
        #[cfg(target_os = "macos")]
        "ui-rounded" => Some(&["SF Pro Rounded", "SF Rounded", ".SFNSRounded"]),
        #[cfg(target_os = "windows")]
        "ui-sans-serif" => Some(&["Segoe UI", "Segoe UI Variable"]),
        // No available OS-specific mapping is preferable to an unrelated face.
        name if ["ui-serif", "ui-sans-serif", "ui-monospace", "ui-rounded"].contains(&name) => Some(&[]),
        _ => None,
    }
}

#[derive(Clone)]
struct CssFace {
    font: Weak<Font>,
    id: fontdb::ID,
    weight: Weight,
    declaration: crate::css::FontFaceDecl,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    order: usize,
    revision: u64,
}

#[derive(Clone)]
pub(crate) struct FamilyFace {
    pub id: fontdb::ID,
    shaping_face_id: fontdb::ID,
    pub attrs: AttrsOwned,
    pub ranges: Vec<(u32, u32)>,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    request: FontRequest,
    physical_weight: Weight,
    physical_style: cosmic_text::Style,
    capabilities: FaceCapabilities,
}

impl FamilyFace {
    /// Resolve permission against the original request, never bound attrs.
    /// Resolve permission afresh instead of caching policy-dependent options.
    pub(crate) fn resolve_synthesis(&self, synthesis: FontSynthesis) -> ResolvedFace {
        let request = FontRequest { synthesis, ..self.request };
        let missing_bold = self.capabilities.missing_bold(request.weight);
        let missing_style = request.style != cosmic_text::Style::Normal
            && self.capabilities.style == cosmic_text::Style::Normal;
        ResolvedFace {
            physical_face_id: self.id, shaping_face_id: self.shaping_face_id,
            physical_weight: self.physical_weight,
            physical_style: self.physical_style, bound_attrs: self.attrs.clone(),
            request, capabilities: self.capabilities, missing_bold, missing_style,
            raster_options: synthesis.resolve(missing_bold, missing_style, request.style),
        }
    }

    pub(crate) fn apply_feature_defaults(&self, attrs: &mut Attrs<'_>) {
        let Some(defaults) = &self.features else { return; };
        let mut features = (**defaults).clone();
        for requested in &attrs.font_features.features {
            if let Some(feature) = features.features.iter_mut().find(|feature| feature.tag == requested.tag) {
                feature.value = requested.value;
            } else {
                features.features.push(*requested);
            }
        }
        features.features.sort_unstable_by_key(|feature| *feature.tag.as_bytes());
        attrs.font_features = features;
    }
}

fn descriptor_features(declaration: &crate::css::FontFaceDecl) -> Option<Arc<cosmic_text::FontFeatures>> {
    let settings = crate::css::font::parse_feature_settings_checked(declaration.feature_settings.as_deref()?)?;
    if settings.is_empty() { return None; }
    let settings = crate::css::font::computed_font_settings(settings);
    let mut features = cosmic_text::FontFeatures::new();
    for (tag, value) in settings {
        let tag: [u8; 4] = tag.as_bytes().try_into().ok()?;
        features.set(cosmic_text::FeatureTag::new(&tag), value);
    }
    Some(Arc::new(features))
}

struct CachedFamily {
    matches: Weak<Vec<FontMatchKey>>,
    revision: u64,
    faces: Vec<FamilyFace>,
}

#[derive(Clone, PartialEq)]
struct TransferredCssFace {
    id: fontdb::ID,
    weight: Weight,
    declaration: crate::css::FontFaceDecl,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    order: usize,
}

/// Owner-independent registration data. Weak font tokens are rebound locally.
#[derive(Clone, PartialEq)]
pub(crate) struct CssFaceEnvironment {
    revision: u64,
    faces: Vec<TransferredCssFace>,
}

pub(crate) fn capture_css_face_environment(fonts: &mut FontSystem) -> CssFaceEnvironment {
    let records = CSS_FACES.with(|records| records.borrow().clone());
    let mut revision = 0;
    let faces = records
        .into_iter()
        .filter_map(|record| {
            let face = fonts.db().face(record.id)?;
            if face.weight != record.weight {
                return None;
            }
            let font = fonts.get_font(record.id, record.weight)?;
            if !record.font.ptr_eq(&Arc::downgrade(&font)) {
                return None;
            }
            revision = revision.max(record.revision);
            Some(TransferredCssFace {
                id: record.id,
                weight: record.weight,
                declaration: record.declaration,
                features: record.features,
                order: record.order,
            })
        })
        .collect();
    CssFaceEnvironment {
        revision,
        faces,
    }
}

pub(crate) struct CssFaceEnvironmentScope {
    previous: Vec<CssFace>,
    revision: u64,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl CssFaceEnvironment {
    pub(crate) fn install(&self, fonts: &mut FontSystem) -> Option<CssFaceEnvironmentScope> {
        let mut rebound = Vec::with_capacity(self.faces.len());
        for face in &self.faces {
            if fonts.db().face(face.id)?.weight != face.weight {
                return None;
            }
            let font = fonts.get_font(face.id, face.weight)?;
            rebound.push(CssFace {
                font: Arc::downgrade(&font),
                id: face.id,
                weight: face.weight,
                declaration: face.declaration.clone(),
                features: face.features.clone(),
                order: face.order,
                revision: self.revision,
            });
        }
        let previous = CSS_FACES.with(|records| records.replace(rebound));
        let revision =
            CSS_REVISION.with(|revision| revision.replace(revision.get().wrapping_add(1)));
        FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
        Some(CssFaceEnvironmentScope {
            previous,
            revision,
            _thread: std::marker::PhantomData,
        })
    }
}

pub(crate) fn install_css_face_environment(
    fonts: &mut FontSystem,
    environment: &CssFaceEnvironment,
) -> Option<CssFaceEnvironmentScope> {
    environment.install(fonts)
}

impl Drop for CssFaceEnvironmentScope {
    fn drop(&mut self) {
        CSS_FACES.with(|records| records.replace(std::mem::take(&mut self.previous)));
        CSS_REVISION.with(|revision| revision.set(self.revision));
        FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    }
}

thread_local! {
    static CSS_FACES: std::cell::RefCell<Vec<CssFace>> = const { std::cell::RefCell::new(Vec::new()) };
    static CSS_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FAMILY_MATCHES: std::cell::RefCell<std::collections::VecDeque<CachedFamily>> = const {
        std::cell::RefCell::new(std::collections::VecDeque::new())
    };
}

pub(crate) fn css_face_revision() -> u64 {
    CSS_REVISION.with(|revision| revision.get())
}

fn next_face_revision(records: &[CssFace]) -> u64 {
    // Transferred records may have a newer owner clock than this worker's
    // cache clock. Subsequent local changes must remain newer than both.
    records.iter().map(|record| record.revision)
        .fold(css_face_revision(), u64::max).wrapping_add(1)
}

pub(crate) fn record_css_face(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    declaration: &crate::css::FontFaceDecl,
) {
    let Some(weight) = fonts.db().face(id).map(|face| face.weight) else {
        return;
    };
    let Some(font) = fonts.get_font(id, weight) else {
        return;
    };
    let features = descriptor_features(declaration);
    CSS_FACES.with(|records| {
        let mut records = records.borrow_mut();
        records.retain(|record| record.font.strong_count() != 0);
        let revision = next_face_revision(&records);
        let order = records
            .iter()
            .map(|record| record.order)
            .max()
            .map_or(0, |order| order + 1);
        records.push(CssFace {
            font: Arc::downgrade(&font),
            id,
            weight,
            declaration: declaration.clone(),
            features,
            order,
            revision,
        });
    });
    CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
}

// Downloads may finish out of order. Restore cascade declaration order from
// the document rather than using arrival order for overlapping subsets.
pub(crate) fn sync_css_face_order(
    fonts: &mut FontSystem,
    declarations: &[crate::css::FontFaceDecl],
) {
    let changed = CSS_FACES.with(|records| {
        let mut records = records.borrow_mut();
        records.retain(|record| record.font.strong_count() != 0);
        let revision = next_face_revision(&records);
        let mut changed = false;
        for record in records.iter_mut() {
            let Some(face) = fonts.db().face(record.id) else {
                continue;
            };
            if face.weight != record.weight
                || !face
                    .families
                    .iter()
                    .any(|(name, _)| name == &record.declaration.family)
            {
                continue;
            }
            let Some(font) = fonts.get_font(record.id, record.weight) else {
                continue;
            };
            if !record.font.ptr_eq(&Arc::downgrade(&font)) {
                continue;
            }
            if let Some(order) = declarations
                .iter()
                .rposition(|face| face == &record.declaration)
            {
                if record.order != order {
                    changed = true;
                    record.order = order;
                    record.revision = revision;
                }
            }
        }
        changed
    });
    if changed {
        CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    }
}

fn declaration(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    weight: Weight,
) -> Option<(crate::css::FontFaceDecl, usize, Option<Arc<cosmic_text::FontFeatures>>)> {
    let _profile = crate::profile::span(crate::profile::Phase::FontFamilyDeclaration);
    // No registration can match an empty environment. In particular, ordinary
    // system-family selection must not load every candidate just to prove this.
    if !legacy_family_resolution() && CSS_FACES.with(|records| records.borrow().is_empty()) {
        return None;
    }
    #[cfg(test)]
    FAMILY_RESOLUTION_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
    let font = fonts.get_font(id, weight)?;
    let token = Arc::downgrade(&font);
    CSS_FACES.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .find(|record| record.font.ptr_eq(&token))
            .map(|record| (record.declaration.clone(), record.order, record.features.clone()))
    })
}

fn legacy_family_resolution() -> bool {
    #[cfg(test)]
    { LEGACY_FAMILY_RESOLUTION.with(|legacy| legacy.get()) }
    #[cfg(not(test))]
    { false }
}

#[cfg(test)]
thread_local! {
    static LEGACY_FAMILY_RESOLUTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Candidate get_font calls and variation-table inspections.
    static FAMILY_RESOLUTION_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(super) fn test_family_resolution(
    fonts: &mut FontSystem, attrs: &Attrs<'_>, legacy: bool,
) -> (Vec<FamilyFace>, [usize; 2]) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { LEGACY_FAMILY_RESOLUTION.with(|mode| mode.set(self.0)); }
    }
    let _restore = Restore(LEGACY_FAMILY_RESOLUTION.with(|mode| mode.replace(legacy)));
    FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    FAMILY_RESOLUTION_WORK.with(|work| work.set([0; 2]));
    let faces = matching_family_faces(fonts, attrs);
    (faces, FAMILY_RESOLUTION_WORK.with(|work| work.get()))
}

fn descriptor_weight(raw: Option<&str>, requested: Weight, fallback: Weight) -> Weight {
    let Some(raw) = raw else {
        return Weight::NORMAL;
    };
    let values: Vec<_> = raw
        .split_whitespace()
        .filter_map(|value| match value {
            "normal" | "auto" => Some(400.0),
            "bold" => Some(700.0),
            _ => value.parse::<f32>().ok(),
        })
        .collect();
    match values.as_slice() {
        [value] => Weight(value.round() as u16),
        [min, max] => Weight((requested.0 as f32).clamp(*min, *max).round() as u16),
        _ => fallback,
    }
}

pub(crate) fn matching_family_faces(fonts: &mut FontSystem, attrs: &Attrs<'_>) -> Vec<FamilyFace> {
    let matches = fonts.get_font_matches(attrs);
    let token = Arc::downgrade(&matches);
    let revision = CSS_REVISION.with(|revision| revision.get());
    if let Some(faces) = FAMILY_MATCHES.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|entry| entry.revision == revision && entry.matches.ptr_eq(&token))
            .map(|entry| entry.faces.clone())
    }).filter(|_| !legacy_family_resolution()) {
        return faces;
    }
    let _profile = crate::profile::span(crate::profile::Phase::FontFamilyResolve);
    let name = fonts.db().family_name(&attrs.family).to_string();
    let faces: Vec<_> = fonts
        .db()
        .faces()
        .filter(|face| {
            !face
                .families
                .first()
                .is_some_and(|(name, _)| name.starts_with(INTERNAL_FAMILY))
                && face
                    .families
                    .iter()
                    .any(|family| family.0.eq_ignore_ascii_case(&name))
        })
        .cloned()
        .collect();
    // CSS matching selects stretch, then style, before weight. Query the same
    // candidate metadata first; variable weight axes cannot change those two
    // dimensions. Keep every face in the winning group for weight/range/order.
    let group = if legacy_family_resolution() { None } else {
        let mut groups = fontdb::Database::new();
        for face in &faces {
            let mut candidate = face.clone();
            candidate.id = fontdb::ID::dummy();
            candidate.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
            groups.push_face_info(candidate);
        }
        groups.query(&fontdb::Query {
            families: &[fontdb::Family::Name(&name)],
            weight: attrs.weight, stretch: attrs.stretch, style: attrs.style,
        }).and_then(|id| groups.face(id)).map(|face| (face.stretch, face.style))
    };
    let mut matching = fontdb::Database::new();
    let mut originals = Vec::new();
    for face in faces {
        if group.is_some_and(|(stretch, style)| face.stretch != stretch || face.style != style) {
            continue;
        }
        let metadata = declaration(fonts, face.id, face.weight);
        let variable = {
            let _profile = crate::profile::span(crate::profile::Phase::FontFamilyAxisInspect);
            #[cfg(test)]
            FAMILY_RESOLUTION_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
            fonts
            .db()
            .with_face_data(face.id, |data, index| {
                swash::FontRef::from_index(data, index as usize).and_then(|font| {
                    font.variations()
                        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"))
                        .map(|axis| (axis.min_value(), axis.max_value()))
                })
            })
            .flatten()
        };
        let mut candidate = face.clone();
        candidate.id = fontdb::ID::dummy();
        candidate.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
        candidate.weight = if let Some((declaration, _, _)) = &metadata {
            descriptor_weight(declaration.weight.as_deref(), attrs.weight, face.weight)
        } else if let Some((min, max)) = variable {
            Weight((attrs.weight.0 as f32).clamp(min, max).round() as u16)
        } else {
            face.weight
        };
        let matched = matching.push_face_info(candidate);
        let capabilities = FaceCapabilities::from_face(&face,
            metadata.as_ref().map(|(declaration, _, _)| declaration), variable);
        originals.push((matched, face, metadata, variable.is_some(), capabilities));
    }
    let best = matching.query(&fontdb::Query {
        families: &[fontdb::Family::Name(&name)],
        weight: attrs.weight,
        stretch: attrs.stretch,
        style: attrs.style,
    });
    let mut selected = Vec::new();
    if let Some(best) = best.and_then(|id| matching.face(id)) {
        let eligible_count = originals
            .iter()
            .filter(|(id, _, _, _, _)| {
                let candidate = matching.face(*id).unwrap();
                candidate.weight == best.weight
                    && candidate.style == best.style
                    && candidate.stretch == best.stretch
            })
            .count();
        for (matched, face, metadata, variable, capabilities) in originals {
            let candidate = matching.face(matched).unwrap();
            if candidate.weight != best.weight
                || candidate.style != best.style
                || candidate.stretch != best.stretch
            {
                continue;
            }
            let order = metadata.as_ref().map_or(0, |(_, order, _)| *order);
            let ranges = metadata
                .as_ref()
                .and_then(|(declaration, _, _)| declaration.unicode_range.as_deref())
                .and_then(crate::css::font_face::parse_unicode_ranges_checked)
                .unwrap_or_else(|| vec![(0, 0x10ffff)]);
            let weight = if variable { attrs.weight } else { face.weight };
            let family = if !variable && eligible_count == 1 {
                name.clone()
            } else {
                format!("{INTERNAL_FAMILY}{:?}:{}", face.id, weight.0)
            };
            let existing = fonts.db().query(&fontdb::Query {
                families: &[fontdb::Family::Name(&family)],
                weight,
                stretch: face.stretch,
                style: face.style,
            });
            let shaping_face_id = if let Some(id) = existing {
                id
            } else {
                let mut alias = face.clone();
                alias.id = fontdb::ID::dummy();
                alias
                    .families
                    .insert(0, (family.clone(), fontdb::Language::English_UnitedStates));
                alias.weight = weight;
                fonts.db_mut().push_face_info(alias)
            };
            let bound = attrs
                .clone()
                .family(fontdb::Family::Name(&family))
                .weight(weight);
            selected.push((
                order,
                FamilyFace {
                    id: face.id,
                    shaping_face_id,
                    attrs: AttrsOwned::new(&bound),
                    ranges,
                    features: metadata.as_ref().and_then(|(_, _, features)| features.clone()),
                    request: FontRequest::from_attrs(attrs, FontSynthesis::default()),
                    physical_weight: face.weight,
                    physical_style: face.style,
                    capabilities,
                },
            ));
        }
    }
    selected.sort_by(|left, right| right.0.cmp(&left.0));
    let faces: Vec<_> = selected.into_iter().map(|(_, face)| face).collect();
    // Creating internal aliases invalidates match lists; cache the final generation.
    let matches = fonts.get_font_matches(attrs);
    FAMILY_MATCHES.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|entry| entry.matches.strong_count() != 0);
        if cache.len() >= 256 {
            cache.pop_front();
        }
        cache.push_back(CachedFamily {
            matches: Arc::downgrade(&matches),
            revision,
            faces: faces.clone(),
        });
    });
    faces
}

#[cfg(test)]
mod environment_tests {
    use super::*;

    #[test]
    fn descriptor_feature_defaults_are_sparse_checked_and_request_independent() {
        let mut declaration = crate::css::FontFaceDecl::default();
        assert!(descriptor_features(&declaration).is_none());
        for value in ["normal", "'bad' on", "'kern' 1, invalid"] {
            declaration.feature_settings = Some(value.into());
            assert!(descriptor_features(&declaration).is_none(), "{value}");
        }
        declaration.feature_settings = Some(r"'\6c iga' 0, 'kern' off, 'kern' on".into());
        let defaults = descriptor_features(&declaration).unwrap();
        let kern = cosmic_text::FeatureTag::new(b"kern");
        let liga = cosmic_text::FeatureTag::new(b"liga");
        assert_eq!(defaults.features, [cosmic_text::Feature { tag: kern, value: 1 },
            cosmic_text::Feature { tag: liga, value: 0 }]);
        let face = FamilyFace { id: fontdb::ID::dummy(), shaping_face_id: fontdb::ID::dummy(),
            attrs: AttrsOwned::new(&Attrs::new()),
            ranges: Vec::new(), features: Some(defaults.clone()),
            request: FontRequest::from_attrs(&Attrs::new(), FontSynthesis::default()),
            physical_weight: Weight::NORMAL, physical_style: cosmic_text::Style::Normal,
            capabilities: FaceCapabilities { source: FaceCapabilitySource::Installed,
                weight_range: [f32::from(Weight::NORMAL.0); 2], style: cosmic_text::Style::Normal,
                weight_axis: None, auto_weight: false } };
        let mut requested = cosmic_text::FontFeatures::new();
        requested.set(liga, 1).set(liga, 2);
        let mut attrs = Attrs::new().font_features(requested);
        face.apply_feature_defaults(&mut attrs);
        assert_eq!(attrs.font_features.features, [cosmic_text::Feature { tag: kern, value: 1 },
            cosmic_text::Feature { tag: liga, value: 2 }]);
        assert_eq!(defaults.features[1].value, 0, "requests must not change cached defaults");
    }

    #[test]
    fn feature_descriptors_survive_worker_transfer_and_cached_family_selection() {
        let mut source = crate::layout::inline_layout::cache_test_font_system(false);
        let id = source.db().faces().next().unwrap().id;
        let declaration = crate::css::FontFaceDecl { family: "Rune Cache Fixture".into(),
            feature_settings: Some("'liga' off".into()), ..Default::default() };
        record_css_face(&mut source, id, &declaration);
        let environment = capture_css_face_environment(&mut source);
        let defaults = environment.faces[0].features.clone().unwrap();
        let database = source.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let _scope = environment.install(&mut worker).unwrap();
            let attrs = Attrs::new().family(fontdb::Family::Name("Rune Cache Fixture"));
            let first = matching_family_faces(&mut worker, &attrs);
            let second = matching_family_faces(&mut worker, &attrs);
            assert_eq!(first.len(), 1);
            assert!(Arc::ptr_eq(&defaults, first[0].features.as_ref().unwrap()),
                "worker/family matching must share the producer's compiled features");
            assert!(Arc::ptr_eq(first[0].features.as_ref().unwrap(), second[0].features.as_ref().unwrap()));
            let mut request = attrs.clone();
            first[0].apply_feature_defaults(&mut request);
            assert_eq!(request.font_features.features, [cosmic_text::Feature {
                tag: cosmic_text::FeatureTag::STANDARD_LIGATURES, value: 0 }]);
        }).join().unwrap();
    }

    fn registered_faces(name: &str) -> (FontSystem, [crate::css::FontFaceDecl; 2]) {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let base = fonts.db().faces().next().unwrap().clone();
        let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
            family: name.into(), unicode_range: Some(range.into()),
            weight: Some("400".into()), ..Default::default()
        });
        for declaration in &declarations {
            let mut alias = base.clone();
            alias.id = fontdb::ID::dummy();
            alias.families = vec![(name.into(), fontdb::Language::English_UnitedStates)];
            let id = fonts.db_mut().push_face_info(alias);
            record_css_face(&mut fonts, id, declaration);
        }
        sync_css_face_order(&mut fonts, &declarations);
        (fonts, declarations)
    }

    #[test]
    fn css_face_environment_scoped_revision_ignores_unrelated_font_system_changes() {
        let mut empty = crate::layout::inline_layout::cache_test_font_system(false);
        let empty_before = capture_css_face_environment(&mut empty);
        assert!(empty_before.faces.is_empty());
        assert_eq!(empty_before.revision, 0);
        let (mut source, _) = registered_faces("Scoped Source");
        let before = capture_css_face_environment(&mut source);
        assert_eq!(before.faces.len(), 2);
        let global = css_face_revision();
        let (mut other, declarations) = registered_faces("Scoped Other");
        assert!(css_face_revision() > global);
        let source_face = &before.faces[0];
        let source_font = source.get_font(source_face.id, source_face.weight).unwrap();
        let other_environment = capture_css_face_environment(&mut other);
        let other_face = &other_environment.faces[0];
        let other_font = other.get_font(other_face.id, other_face.weight).unwrap();
        assert!(!Arc::ptr_eq(&source_font, &other_font), "distinct FontSystem tokens");
        assert!(capture_css_face_environment(&mut source) == before);
        assert!(capture_css_face_environment(&mut empty) == empty_before);
        let global = css_face_revision();
        sync_css_face_order(&mut other, &[declarations[1].clone(), declarations[0].clone()]);
        assert_eq!(css_face_revision(), global.wrapping_add(1), "global family-cache clock unchanged");
        assert!(capture_css_face_environment(&mut source) == before);
        sync_css_face_order(&mut other, &declarations);
        assert!(capture_css_face_environment(&mut source) == before);
        assert!(capture_css_face_environment(&mut empty) == empty_before);
    }

    #[test]
    fn css_face_environment_scoped_revision_preserves_own_change_return_history() {
        let (mut source, declarations) = registered_faces("Scoped History");
        let before = capture_css_face_environment(&mut source);
        sync_css_face_order(&mut source, &[declarations[1].clone(), declarations[0].clone()]);
        let changed = capture_css_face_environment(&mut source);
        assert!(changed != before);
        assert!(changed.revision > before.revision);
        sync_css_face_order(&mut source, &declarations);
        let returned = capture_css_face_environment(&mut source);
        assert!(returned.faces == before.faces, "canonical declarations/order restored");
        assert!(returned != before, "own change-and-return must reject captured proof");
        assert!(returned.revision > changed.revision);
        sync_css_face_order(&mut source, &declarations);
        assert!(capture_css_face_environment(&mut source) == returned, "unchanged order is not a mutation");
        record_css_face(&mut source, before.faces[0].id, &declarations[0]);
        assert!(capture_css_face_environment(&mut source) != returned, "own registration remains invalidating");
    }

    #[test]
    fn css_face_environment_scoped_revision_worker_install_drop_preserves_proof() {
        let (mut source, declarations) = registered_faces("Scoped Worker");
        let environment = capture_css_face_environment(&mut source);
        let owner_environment = environment.clone();
        let database = source.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let (mut other, _) = registered_faces("Scoped Worker Other");
            let previous = capture_css_face_environment(&mut other);
            let global = css_face_revision();
            {
                let _scope = environment.install(&mut worker).unwrap();
                assert_eq!(css_face_revision(), global.wrapping_add(1));
                assert!(capture_css_face_environment(&mut worker) == environment);
                sync_css_face_order(&mut worker, &[declarations[1].clone(), declarations[0].clone()]);
                sync_css_face_order(&mut worker, &declarations);
                let returned = capture_css_face_environment(&mut worker);
                assert!(returned.faces == environment.faces);
                assert!(returned.revision > environment.revision);
                assert!(returned != environment, "worker's own history remains authenticated");
            }
            assert_eq!(css_face_revision(), global);
            assert!(capture_css_face_environment(&mut other) == previous);
            assert!(capture_css_face_environment(&mut worker).faces.is_empty());
        }).join().unwrap();
        assert!(capture_css_face_environment(&mut source) == owner_environment);
    }

    #[test]
    fn css_face_transfer_rebinds_aliases_and_preserves_unicode_overlap_order() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let base = fonts.db().faces().next().unwrap().clone();
        let mut ids = Vec::new();
        for _ in 0..2 {
            let mut alias = base.clone();
            alias.id = fontdb::ID::dummy();
            alias.families = vec![(
                "Transfer Probe".into(),
                fontdb::Language::English_UnitedStates,
            )];
            ids.push(fonts.db_mut().push_face_info(alias));
        }
        let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
            family: "Transfer Probe".into(),
            unicode_range: Some(range.into()),
            weight: Some("400".into()),
            ..Default::default()
        });
        record_css_face(&mut fonts, ids[1], &declarations[1]);
        record_css_face(&mut fonts, ids[0], &declarations[0]);
        sync_css_face_order(&mut fonts, &declarations);
        let attrs = Attrs::new().family(fontdb::Family::Name("Transfer Probe"));
        let expected: Vec<_> = matching_family_faces(&mut fonts, &attrs)
            .into_iter()
            .map(|face| (face.id, face.ranges, face.attrs.as_attrs().weight))
            .collect();
        assert_eq!(expected.len(), 2);
        assert_eq!(expected[0].0, ids[1]);
        let environment = capture_css_face_environment(&mut fonts);
        assert_eq!(environment.faces.len(), 2);
        let database = fonts.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let previous = capture_css_face_environment(&mut worker);
            {
                let _scope = environment.install(&mut worker).unwrap();
                let actual: Vec<_> = matching_family_faces(
                    &mut worker,
                    &Attrs::new().family(fontdb::Family::Name("Transfer Probe")),
                )
                .into_iter()
                .map(|face| (face.id, face.ranges, face.attrs.as_attrs().weight))
                .collect();
                assert_eq!(actual, expected);
            }
            assert!(capture_css_face_environment(&mut worker) == previous);
        })
        .join()
        .unwrap();
    }
}
