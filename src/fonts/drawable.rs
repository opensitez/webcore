//! Whether a face's glyphs can be drawn at all.
//!
//! css-fonts-4 §5 matches a family only when it is available, and a face that
//! fails to load or whose glyphs the rasterizer cannot draw is not: text must
//! move on to the next family and then to system fallback, never shape with
//! the face and paint nothing. macOS 26's PingFang (`PingFangUI.ttc`) is the
//! case that motivated this. It has a full `cmap`, `hmtx` and line metrics,
//! but its outlines live only in Apple's `hvgl` table, which swash cannot
//! draw. Bound under `lang=zh`, it shaped whole runs, Latin included, into
//! correctly sized blank lines.
//!
//! This is the one predicate for every path that binds a face for painting:
//! CSS family matching (`matching_family_faces`, `resolve_css_family`'s
//! availability set) and the system fallback cascade
//! (`renderer::ChromeMacFallback`). Faces stay in the database, so deliberate
//! metrics-only use (`renderer::metrics_only_pingfang`, Chrome's PingFang line
//! extents for Han) can still read them.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// Tables holding glyph images that swash draws: TrueType and CFF outlines,
/// and colour or bitmap glyphs.
const DRAWABLE_TABLES: [&[u8; 4]; 7] = [b"glyf", b"CFF ", b"CFF2", b"sbix", b"CBDT", b"EBDT", b"COLR"];

/// Whether `data`'s face `index` parses and has a table of drawable glyphs.
pub(crate) fn font_data_is_drawable(data: &[u8], index: u32) -> bool {
    let Some(font) = swash::FontRef::from_index(data, index as usize) else { return false; };
    DRAWABLE_TABLES.iter().any(|tag| font.table(u32::from_be_bytes(**tag)).is_some())
}

/// File faces are checked once per process: a database is rebuilt for every
/// font system, but the files on disk are the same. Keyed by path, then face
/// index, so a lookup borrows the path instead of cloning it.
static FILE_FACES: LazyLock<Mutex<HashMap<std::path::PathBuf, Vec<(u32, bool)>>>> =
    LazyLock::new(Default::default);

/// Whether the face `id` loads and has glyphs the rasterizer can draw. A face
/// that is missing from the database or cannot be read counts as undrawable.
pub(crate) fn face_is_drawable(db: &fontdb::Database, id: fontdb::ID) -> bool {
    let Some(face) = db.face(id) else { return false; };
    let path = match &face.source {
        fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => Some(path),
        _ => None,
    };
    if let Some(path) = path {
        let hit = FILE_FACES.lock().ok().and_then(|cache| cache.get(path.as_path())
            .and_then(|faces| faces.iter().find(|(index, _)| *index == face.index).map(|(_, ok)| *ok)));
        if let Some(hit) = hit { return hit; }
    }
    // In-memory faces (web fonts) are checked from their bytes each time:
    // a table-directory read, no I/O.
    let drawable = db.with_face_data(id, font_data_is_drawable).unwrap_or(false);
    if let Some(path) = path {
        if let Ok(mut cache) = FILE_FACES.lock() {
            cache.entry(path.clone()).or_default().push((face.index, drawable));
        }
    }
    drawable
}

/// Whether any face in `db` can be drawn: shaping's last-resort default face
/// must be one, or cosmic-text panics ("no default font found"). Called per
/// measured run; the scan stops at the first drawable face (normally the
/// first one) and takes each verdict from `face_is_drawable`, so no table is
/// read twice. No per-database cache: fontdb has no revision counter, and an
/// address-and-count key could match a different database.
pub(crate) fn has_drawable_face(db: &fontdb::Database) -> bool {
    db.faces().any(|face| face_is_drawable(db, face.id))
}

/// The family names none of whose faces can be drawn, which system fallback
/// must never pick (each name is interned once per process).
pub(crate) fn undrawable_families(db: &fontdb::Database) -> Vec<&'static str> {
    let mut drawable: HashMap<&str, bool> = HashMap::new();
    for face in db.faces() {
        let ok = face_is_drawable(db, face.id);
        for (name, _) in &face.families {
            *drawable.entry(name.as_str()).or_insert(false) |= ok;
        }
    }
    let mut names: Vec<&'static str> = drawable.into_iter()
        .filter(|(_, ok)| !ok).map(|(name, _)| intern(name)).collect();
    names.sort_unstable();
    names
}

fn intern(name: &str) -> &'static str {
    static NAMES: LazyLock<Mutex<std::collections::HashSet<&'static str>>> = LazyLock::new(Default::default);
    let Ok(mut names) = NAMES.lock() else { return Box::leak(name.into()); };
    if let Some(found) = names.get(name) { return found; }
    let leaked: &'static str = Box::leak(name.into());
    names.insert(leaked);
    leaked
}
