//! Web font decoding and variable-weight shaping preparation.

pub use webmedia::font::{WOFF1_MAGIC, WOFF2_MAGIC, ctf, decode, eot, lzcomp, mtx, woff2};

mod family_selection;
mod feature_selection;
mod local_selection;
pub(crate) use local_selection::local_font_face;
pub(crate) use feature_selection::{
    CompiledVariantFeatures, compile_variant_features, variant_feature_key,
};
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
pub(crate) use family_selection::FaceCapabilitySource;
pub(crate) use family_selection::{
    FontRequest, ResolvedFace, resolve_glyph_face,
    CssFaceEnvironment, CssFaceEnvironmentScope, capture_css_face_environment, css_face_revision,
    generic_family_candidates, install_css_face_environment, matching_family_faces, record_css_face, sync_css_face_order,
};

thread_local! {
    // Match lists are owned and invalidated by FontSystem::db_mut. Weak tokens
    // cannot keep a dead font system or its resources alive, and never use a
    // recycled object address as identity.
    static PREPARED_WEIGHT_MATCHES: std::cell::RefCell<std::collections::VecDeque<
        std::sync::Weak<Vec<cosmic_text::FontMatchKey>>
    >> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
    #[cfg(test)]
    static WEIGHT_PREPARATION_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn remember_prepared_weight(matches: &std::sync::Arc<Vec<cosmic_text::FontMatchKey>>) {
    PREPARED_WEIGHT_MATCHES.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|token| token.strong_count() != 0);
        if cache.len() >= 256 {
            cache.pop_front();
        }
        cache.push_back(std::sync::Arc::downgrade(matches));
    });
}

/// Make the selected variable face eligible for cosmic-text's exact-weight
/// preferred-family pass without changing the weight used for its variation axis.
pub(crate) fn prepare_variable_weight(
    fonts: &mut cosmic_text::FontSystem,
    attrs: &cosmic_text::Attrs<'_>,
) {
    if !(1..=1000).contains(&attrs.weight.0) {
        return;
    }
    let matches = fonts.get_font_matches(attrs);
    let token = std::sync::Arc::downgrade(&matches);
    if PREPARED_WEIGHT_MATCHES.with(|cache| {
        cache
            .borrow()
            .iter()
            .any(|prepared| prepared.ptr_eq(&token))
    }) {
        return;
    }
    #[cfg(test)]
    WEIGHT_PREPARATION_WORK.with(|work| {
        let (queries, axes) = work.get();
        work.set((queries + 1, axes));
    });
    let Some(id) = fonts.db().query(&fontdb::Query {
        families: &[attrs.family],
        weight: attrs.weight,
        stretch: attrs.stretch,
        style: attrs.style,
    }) else {
        remember_prepared_weight(&matches);
        return;
    };
    let Some(face) = fonts.db().face(id) else {
        return;
    };
    if face.weight == attrs.weight {
        remember_prepared_weight(&matches);
        return;
    }
    #[cfg(test)]
    WEIGHT_PREPARATION_WORK.with(|work| {
        let (queries, axes) = work.get();
        work.set((queries, axes + 1));
    });
    let variable_weight = fonts
        .db()
        .with_face_data(id, |data, index| {
            swash::FontRef::from_index(data, index as usize).is_some_and(|font| {
                font.variations()
                    .find_by_tag(swash::Tag::from_be_bytes(*b"wght"))
                    .is_some()
            })
        })
        .unwrap_or(false);
    if !variable_weight {
        remember_prepared_weight(&matches);
        return;
    }
    let mut alias = face.clone();
    alias.id = fontdb::ID::dummy();
    alias.weight = attrs.weight;
    // Source data is shared; only matching metadata is duplicated. db_mut also
    // invalidates cosmic-text's cached matches. A repeated request finds this alias.
    fonts.db_mut().push_face_info(alias);
    // Alias insertion invalidated the old list. Remember the new generation,
    // so the very next span can reuse the completed preparation.
    remember_prepared_weight(&fonts.get_font_matches(attrs));
}

#[cfg(test)]
pub(crate) fn compressed_eot_fixture() -> Vec<u8> {
    match std::env::var("WEBCORE_EOT_FIXTURE") {
        Ok(path) => std::fs::read(path).expect("read EOT test fixture"),
        Err(_) => include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
    }
}
