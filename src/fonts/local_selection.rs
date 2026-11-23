use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::SystemTime;

use cosmic_text::skrifa::raw::{FontRef, TableProvider, types::NameId};

const MIN_LOCAL_NAME_CACHE_CAPACITY: usize = 512;

#[derive(Clone)]
enum SourceIdentity {
    Memory(Weak<dyn AsRef<[u8]> + Send + Sync>),
    File { path: PathBuf, modified: SystemTime, bytes: u64 },
}

impl SourceIdentity {
    fn new(source: &fontdb::Source) -> Option<Self> {
        match source {
            fontdb::Source::Binary(data) | fontdb::Source::SharedFile(_, data) =>
                Some(Self::Memory(Arc::downgrade(data))),
            fontdb::Source::File(path) => {
                #[cfg(test)]
                NAME_CACHE_WORK.with(|work| work.borrow_mut()[2] += 1);
                let metadata = std::fs::metadata(path).ok()?;
                Some(Self::File { path: path.clone(), modified: metadata.modified().ok()?, bytes: metadata.len() })
            }
        }
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory(a), Self::Memory(b)) => Weak::ptr_eq(a, b),
            (Self::File { path: a, modified: am, bytes: ab },
                Self::File { path: b, modified: bm, bytes: bb }) => a == b && am == bm && ab == bb,
            _ => false,
        }
    }

    fn live(&self) -> bool {
        match self {
            Self::Memory(data) => data.strong_count() != 0,
            Self::File { .. } => true,
        }
    }
}

impl PartialEq for SourceIdentity {
    fn eq(&self, other: &Self) -> bool { self.matches(other) }
}

impl Eq for SourceIdentity {}

impl Hash for SourceIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Memory(data) => {
                0u8.hash(state);
                // Hash only the address; equality still authenticates the retained Weak.
                (data.as_ptr() as *const ()).hash(state);
            }
            Self::File { path, modified, bytes } => {
                1u8.hash(state);
                path.hash(state);
                modified.hash(state);
                bytes.hash(state);
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FullNameKey {
    source: SourceIdentity,
    index: u32,
}

#[derive(Default)]
struct FullNameCache {
    names: HashMap<FullNameKey, CachedNames>,
    fifo: VecDeque<FullNameKey>,
}

struct CachedNames {
    first: Option<String>,
    // Normally absent; preserve FIFO semantics if source access reenters after a miss.
    later: Option<Box<VecDeque<Option<String>>>>,
}

impl FullNameCache {
    fn matches(&self, key: &FullNameKey, requested: &str) -> Option<bool> {
        #[cfg(test)]
        NAME_CACHE_WORK.with(|work| work.borrow_mut()[0] += 1);
        self.names.get(key).map(|names| names.first.as_deref() == Some(requested))
    }

    fn insert(&mut self, key: FullNameKey, name: Option<String>, capacity: usize) {
        let names = &mut self.names;
        self.fifo.retain(|entry| {
            #[cfg(test)]
            NAME_CACHE_WORK.with(|work| work.borrow_mut()[1] += 1);
            if entry.source.live() { return true; }
            // Weak liveness cannot revive: dead duplicates form a suffix for this key.
            let cached = names.get_mut(entry).expect("FIFO key must be indexed");
            if cached.later.as_mut().and_then(|later| later.pop_back()).is_none() {
                names.remove(entry);
            }
            false
        });
        while self.fifo.len() >= capacity {
            if let Some(oldest) = self.fifo.pop_front() {
                let entry = names.get_mut(&oldest).expect("FIFO key must be indexed");
                if let Some(next) = entry.later.as_mut().and_then(|later| later.pop_front()) {
                    entry.first = next;
                } else {
                    names.remove(&oldest);
                }
            }
        }
        match names.entry(key.clone()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(CachedNames { first: name, later: None });
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.get_mut().later.get_or_insert_with(Default::default).push_back(name);
            }
        }
        self.fifo.push_back(key);
    }

    #[cfg(test)]
    fn clear(&mut self) { self.names.clear(); self.fifo.clear(); }

    #[cfg(test)]
    fn len(&self) -> usize { self.fifo.len() }
}

thread_local! {
    static FULL_NAMES: RefCell<FullNameCache> = RefCell::new(FullNameCache::default());
    #[cfg(test)]
    static NAME_TABLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    #[cfg(test)]
    static NAME_CACHE_WORK: RefCell<[usize; 3]> = const { RefCell::new([0; 3]) };
    #[cfg(test)]
    static NAME_RECORD_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

fn full_name(bytes: &[u8], index: u32) -> Option<String> {
    let font = FontRef::from_index(bytes, index).ok()?;
    let names = font.name().ok()?;
    let mut first = None;
    for record in names.name_record() {
        if record.name_id() != NameId::FULL_NAME { continue; }
        let preferred = (record.platform_id() == 3 && record.language_id() == 0x0409)
            || (record.platform_id() == 1 && record.language_id() == 0);
        // Later fallback localizations cannot replace the first usable one.
        if first.is_some() && !preferred { continue; }
        #[cfg(test)]
        NAME_RECORD_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
        let Ok(value) = record.string(names.string_data()) else { continue; };
        #[cfg(test)]
        NAME_RECORD_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
        let value = value.to_string();
        if value.is_empty() { continue; }
        // CSS Fonts uses US English, or the first localization when absent,
        // independently of the host's current locale.
        if preferred {
            return Some(value.to_lowercase());
        }
        if first.is_none() { first = Some(value.to_lowercase()); }
    }
    first
}

fn full_name_matches(db: &fontdb::Database, face: &fontdb::FaceInfo, requested: &str) -> bool {
    let key = SourceIdentity::new(&face.source)
        .map(|source| FullNameKey { source, index: face.index });
    if let Some(key) = key.as_ref() {
        if let Some(matches) = FULL_NAMES.with(|cache| cache.borrow().matches(key, requested)) {
            return matches;
        }
    }
    #[cfg(test)]
    NAME_TABLE_READS.with(|reads| reads.set(reads.get() + 1));
    let name = db.with_face_data(face.id, full_name).flatten();
    let matches = name.as_deref() == Some(requested);
    if let Some(key) = key {
        FULL_NAMES.with(|cache| {
            let mut cache = cache.borrow_mut();
            // Fit the active catalogue, avoiding repeated full scans when a
            // machine has more faces than the minimum front-cache capacity.
            let capacity = db.len().max(MIN_LOCAL_NAME_CACHE_CAPACITY);
            cache.insert(key, name, capacity);
        });
    }
    matches
}

pub(crate) fn local_font_face(db: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
    if let Some(face) = db.faces().find(|face| face.post_script_name.eq_ignore_ascii_case(name)) {
        return Some(face.id);
    }
    let requested = name.to_lowercase();
    // Family names only prioritize likely candidates. They never constitute
    // a successful local() match or a platform substitution.
    let likely = |face: &fontdb::FaceInfo| face.families.iter()
        .any(|(family, _)| name.eq_ignore_ascii_case(family));
    db.faces().filter(|face| likely(face))
        .chain(db.faces().filter(|face| !likely(face)))
        .find(|face| full_name_matches(db, face, &requested))
        .map(|face| face.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Frozen original deque lookup, cleanup and eviction; no indexed-cache helpers.
    #[derive(Default)]
    struct ReferenceCache {
        entries: VecDeque<(SourceIdentity, u32, Option<String>)>,
        checks: usize,
        live_checks: usize,
        reads: usize,
    }

    impl ReferenceCache {
        fn lookup(&mut self, source: &SourceIdentity, index: u32, requested: &str) -> Option<bool> {
            for (cached_source, cached_index, name) in &self.entries {
                self.checks += 1;
                if *cached_index == index && cached_source.matches(source) {
                    return Some(name.as_deref() == Some(requested));
                }
            }
            None
        }

        fn insert(&mut self, source: SourceIdentity, index: u32,
            name: Option<String>, capacity: usize) {
            let live_checks = &mut self.live_checks;
            self.entries.retain(|entry| {
                *live_checks += 1;
                entry.0.live()
            });
            while self.entries.len() >= capacity { self.entries.pop_front(); }
            self.entries.push_back((source, index, name));
        }

        fn full_name_matches(&mut self, db: &fontdb::Database,
            face: &fontdb::FaceInfo, requested: &str) -> bool {
            let identity = SourceIdentity::new(&face.source);
            if let Some(identity) = identity.as_ref() {
                if let Some(matches) = self.lookup(identity, face.index, requested) { return matches; }
            }
            self.reads += 1;
            let name = db.with_face_data(face.id, full_name).flatten();
            let matches = name.as_deref() == Some(requested);
            if let Some(source) = identity {
                self.insert(source, face.index, name, db.len().max(MIN_LOCAL_NAME_CACHE_CAPACITY));
            }
            matches
        }

        fn local_font_face(&mut self, db: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
            if let Some(face) = db.faces().find(|face| face.post_script_name.eq_ignore_ascii_case(name)) {
                return Some(face.id);
            }
            let requested = name.to_lowercase();
            let likely = |face: &fontdb::FaceInfo| face.families.iter()
                .any(|(family, _)| name.eq_ignore_ascii_case(family));
            db.faces().filter(|face| likely(face))
                .chain(db.faces().filter(|face| !likely(face)))
                .find(|face| self.full_name_matches(db, face, &requested))
                .map(|face| face.id)
        }

        fn assert_cache(&self, cache: &FullNameCache) {
            assert_eq!(cache.fifo.len(), self.entries.len());
            let mut offsets = HashMap::new();
            for (key, (source, index, name)) in cache.fifo.iter().zip(&self.entries) {
                assert!(key.source.matches(source));
                assert_eq!(key.index, *index);
                let offset = offsets.entry(key).or_insert(0usize);
                let names = cache.names.get(key).unwrap();
                let actual = if *offset == 0 { &names.first }
                    else { &names.later.as_ref().unwrap()[*offset - 1] };
                assert_eq!(actual, name);
                *offset += 1;
            }
            assert_eq!(cache.names.len(), offsets.len());
            for (key, count) in offsets {
                let names = &cache.names[key];
                assert_eq!(1 + names.later.as_ref().map_or(0, |later| later.len()), count);
            }
        }

        fn assert_global(&self) {
            FULL_NAMES.with(|cache| self.assert_cache(&cache.borrow()));
            assert_eq!(NAME_TABLE_READS.with(|reads| reads.get()), self.reads);
        }
    }

    fn reset_cache() {
        FULL_NAMES.with(|cache| cache.borrow_mut().clear());
        NAME_TABLE_READS.with(|reads| reads.set(0));
        NAME_CACHE_WORK.with(|work| *work.borrow_mut() = [0; 3]);
    }

    fn compare_query(db: &fontdb::Database, reference: &mut ReferenceCache, name: &str) -> Option<fontdb::ID> {
        let actual = local_font_face(db, name);
        assert_eq!(actual, reference.local_font_face(db, name));
        reference.assert_global();
        actual
    }

    #[test]
    fn indexed_local_names_duplicate_insertions_keep_first_until_fifo_eviction() {
        let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(vec![0u8]);
        let key = FullNameKey { source: SourceIdentity::Memory(Arc::downgrade(&data)), index: 0 };
        let other = FullNameKey { source: key.source.clone(), index: 1 };
        let mut actual = FullNameCache::default();
        let mut reference = ReferenceCache::default();
        for (key, name) in [(key.clone(), Some("first".to_owned())),
            (key.clone(), None), (other.clone(), Some("other".to_owned()))] {
            actual.insert(key.clone(), name.clone(), 512);
            reference.insert(key.source, key.index, name, 512);
            reference.assert_cache(&actual);
        }
        assert_eq!(actual.matches(&key, "first"), Some(true));
        // A later small-catalogue miss evicts just the first duplicate, not both.
        let last = FullNameKey { source: key.source.clone(), index: 2 };
        actual.insert(last.clone(), None, 3);
        reference.insert(last.source, last.index, None, 3);
        reference.assert_cache(&actual);
        assert_eq!(actual.matches(&key, "first"), Some(false));
        assert_eq!(reference.lookup(&key.source, key.index, "first"), Some(false));
        actual.insert(FullNameKey { source: key.source.clone(), index: 3 }, None, 3);
        reference.insert(key.source.clone(), 3, None, 3);
        reference.assert_cache(&actual);
        assert_eq!(actual.matches(&key, "first"), None);
        actual.insert(other.clone(), Some("duplicate".into()), 512);
        reference.insert(other.source.clone(), other.index, Some("duplicate".into()), 512);
        drop(data);
        assert!(!key.source.live());
        let file_key = FullNameKey { source: SourceIdentity::File {
            path: PathBuf::from("not-statted"), modified: SystemTime::UNIX_EPOCH, bytes: 0,
        }, index: 0 };
        actual.insert(file_key.clone(), None, 512);
        reference.insert(file_key.source, file_key.index, None, 512);
        reference.assert_cache(&actual);
        assert_eq!(actual.len(), 1, "dead duplicate cleanup drops every occurrence");
    }

    #[test]
    fn indexed_local_names_exact_warm_work_matches_frozen_deque() {
        let mut db = fontdb::Database::new();
        let seed = fixture(false);
        assert_eq!(seed.index, 0);
        let n = 800;
        for index in 0..n {
            let mut face = seed.clone();
            face.id = fontdb::ID::dummy();
            face.post_script_name = format!("Face-{index}");
            face.source = fontdb::Source::Binary(Arc::new(name_fixture(&[
                (3, 0x0409, &format!("Full {index}")),
            ])));
            db.push_face_info(face);
        }
        reset_cache();
        let mut reference = ReferenceCache::default();
        assert_eq!(compare_query(&db, &mut reference, "Missing Cold"), None);
        assert_eq!(reference.checks, n * (n - 1) / 2);
        assert_eq!(reference.live_checks, n * (n - 1) / 2);
        assert_eq!(NAME_CACHE_WORK.with(|work| *work.borrow()),
            [n, n * (n - 1) / 2, 0]);
        assert_eq!(reference.reads, n);
        reference.checks = 0;
        reference.live_checks = 0;
        NAME_CACHE_WORK.with(|work| *work.borrow_mut() = [0; 3]);
        for index in 0..10 {
            assert_eq!(compare_query(&db, &mut reference, &format!("Missing Warm {index}")), None);
        }
        assert_eq!(reference.checks, 10 * n * (n + 1) / 2);
        assert_eq!(reference.live_checks, 0);
        assert_eq!(reference.reads, n);
        assert_eq!(NAME_CACHE_WORK.with(|work| *work.borrow()), [10 * n, 0, 0]);
        // The counter measures map get calls, not hash probes or elapsed time.
    }

    #[test]
    fn indexed_local_names_fifo_capacity_and_dead_weak_match_frozen_deque() {
        let buffers: Vec<Arc<dyn AsRef<[u8]> + Send + Sync>> = (0..540)
            .map(|_| Arc::new(vec![0u8]) as Arc<dyn AsRef<[u8]> + Send + Sync>).collect();
        let keys: Vec<_> = buffers.iter().enumerate().map(|(index, data)| FullNameKey {
            source: SourceIdentity::Memory(Arc::downgrade(data)), index: (index % 3) as u32,
        }).collect();
        let mut actual = FullNameCache::default();
        let mut reference = ReferenceCache::default();
        for (index, key) in keys.iter().take(530).enumerate() {
            let name = (index % 7 != 0).then(|| format!("Name {index}"));
            assert_eq!(actual.matches(key, "missing"),
                reference.lookup(&key.source, key.index, "missing"));
            actual.insert(key.clone(), name.clone(), 600);
            reference.insert(key.source.clone(), key.index, name, 600);
            reference.assert_cache(&actual);
        }
        // A hit under a smaller database's budget must neither trim nor touch FIFO.
        assert_eq!(actual.matches(&keys[0], "missing"), Some(false));
        assert_eq!(reference.lookup(&keys[0].source, keys[0].index, "missing"), Some(false));
        reference.assert_cache(&actual);
        for key in &keys[530..] {
            assert_eq!(actual.matches(key, "missing"), None);
            actual.insert(key.clone(), None, 512);
            reference.insert(key.source.clone(), key.index, None, 512);
            reference.assert_cache(&actual);
        }
        assert_eq!(actual.len(), 512);
        assert_eq!(actual.matches(&keys[0], "missing"), None, "hit did not promote oldest entry");
        drop(buffers);
        assert!(keys.iter().all(|key| !key.source.live()));
        let live: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(vec![1u8]);
        let key = FullNameKey { source: SourceIdentity::Memory(Arc::downgrade(&live)), index: 0 };
        actual.insert(key.clone(), Some("live".into()), 512);
        reference.insert(key.source, key.index, Some("live".into()), 512);
        reference.assert_cache(&actual);
        assert_eq!(actual.len(), 1);
    }

    #[test]
    fn indexed_local_names_selection_order_and_locale_match_frozen_deque() {
        let seed = fixture(false);
        let mut db = fontdb::Database::new();
        for (ps, family, records) in [
            ("First", "Other", vec![(3, 0x040c, "French"), (3, 0x0409, "Target")]),
            ("Likely", "Target", vec![(1, 0, "Target")]),
            ("TARGET", "Other", vec![(3, 0x0409, "Unrelated")]),
            ("Fourth", "Other", vec![(3, 0x040c, "Écho"), (3, 0x0809, "Ignored")]),
        ] {
            let mut face = seed.clone();
            face.id = fontdb::ID::dummy();
            face.post_script_name = ps.into();
            face.families = vec![(family.into(), fontdb::Language::English_UnitedStates)];
            face.source = fontdb::Source::Binary(Arc::new(name_fixture(&records)));
            db.push_face_info(face);
        }
        reset_cache();
        let mut reference = ReferenceCache::default();
        let ps = db.faces().find(|face| face.post_script_name == "TARGET").unwrap().id;
        assert_eq!(compare_query(&db, &mut reference, "target"), Some(ps));
        assert_eq!(reference.reads, 0, "PostScript wins before full-name candidates");
        db.remove_face(ps);
        let likely = db.faces().find(|face| face.post_script_name == "Likely").unwrap().id;
        assert_eq!(compare_query(&db, &mut reference, "target"), Some(likely));
        db.remove_face(likely);
        let first = db.faces().find(|face| face.post_script_name == "First").unwrap().id;
        assert_eq!(compare_query(&db, &mut reference, "TARGET"), Some(first));
        let fourth = db.faces().find(|face| face.post_script_name == "Fourth").unwrap().id;
        assert_eq!(compare_query(&db, &mut reference, "ÉCHO"), Some(fourth));
        for name in ["French", "Ignored", "Other", "not present", "Écho"] {
            compare_query(&db, &mut reference, name);
        }
    }

    #[test]
    fn indexed_local_names_memory_aliases_indices_and_replacement_match_frozen_deque() {
        let seed = fixture(false);
        let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(name_fixture(&[(3, 0x0409, "Shared")]));
        let weak = Arc::downgrade(&data);
        let mut db = fontdb::Database::new();
        for source in [fontdb::Source::Binary(data.clone()),
            fontdb::Source::SharedFile(PathBuf::from("not-opened"), data.clone()),
            fontdb::Source::Binary(Arc::new(name_fixture(&[(3, 0x0409, "Shared")])))] {
            let mut face = seed.clone();
            face.id = fontdb::ID::dummy();
            face.post_script_name = "DifferentPS".into();
            face.source = source;
            db.push_face_info(face);
        }
        let mut invalid = db.faces().next().unwrap().clone();
        invalid.id = fontdb::ID::dummy();
        invalid.index = 1;
        db.push_face_info(invalid);
        reset_cache();
        let mut reference = ReferenceCache::default();
        assert_eq!(compare_query(&db, &mut reference, "Missing"), None);
        assert_eq!(reference.reads, 3, "same Arc aliases share; new Arc and index do not");
        assert_eq!(compare_query(&db, &mut reference, "Missing again"), None);
        assert_eq!(reference.reads, 3, "invalid-index None is cached too");
        drop(data);
        drop(db);
        assert!(weak.upgrade().is_none(), "both caches must retain only Weak");
        let mut replacement = seed;
        replacement.id = fontdb::ID::dummy();
        replacement.post_script_name = "DifferentPS".into();
        replacement.source = fontdb::Source::Binary(Arc::new(name_fixture(&[(3, 0x0409, "Replacement")])));
        let mut db = fontdb::Database::new();
        db.push_face_info(replacement);
        assert_eq!(compare_query(&db, &mut reference, "Shared"), None);
        assert!(compare_query(&db, &mut reference, "Replacement").is_some());
        FULL_NAMES.with(|cache| assert_eq!(cache.borrow().len(), 1));
    }

    #[test]
    fn indexed_local_names_file_key_dimensions_are_independent() {
        let mut actual = FullNameCache::default();
        let mut reference = ReferenceCache::default();
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let mut keys = Vec::new();
        for (path, modified, bytes, index) in [
            ("same", time, 100, 0),
            ("same", time + std::time::Duration::from_secs(1), 100, 0),
            ("same", time, 101, 0),
            ("other", time, 100, 0),
            ("same", time, 100, 1),
        ] {
            let key = FullNameKey {
                source: SourceIdentity::File { path: PathBuf::from(path), modified, bytes }, index,
            };
            assert_eq!(actual.matches(&key, "name"), None);
            assert_eq!(reference.lookup(&key.source, key.index, "name"), None);
            actual.insert(key.clone(), Some("name".into()), 512);
            reference.insert(key.source.clone(), key.index, Some("name".into()), 512);
            keys.push(key);
            reference.assert_cache(&actual);
        }
        for key in &keys {
            assert_eq!(actual.matches(key, "name"), Some(true));
            assert_eq!(reference.lookup(&key.source, key.index, "name"), Some(true));
        }
        reference.assert_cache(&actual);
    }

    #[test]
    fn indexed_local_names_file_freshness_and_stat_failure_match_frozen_deque() {
        struct OwnedDirectory(PathBuf);
        impl Drop for OwnedDirectory {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        static NEXT_DIRECTORY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let directory = OwnedDirectory(std::env::temp_dir().join(format!(
            "webcore-local-name-file-{}-{}", std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, std::sync::atomic::Ordering::Relaxed))));
        std::fs::create_dir(&directory.0).unwrap();
        let path = directory.0.join("face.ttf");
        std::fs::write(&path, name_fixture(&[(3, 0x0409, "Before")])).unwrap();
        let mut face = fixture(false);
        face.id = fontdb::ID::dummy();
        face.post_script_name = "DistinctPostScript".into();
        face.source = fontdb::Source::File(path.clone());
        let mut db = fontdb::Database::new();
        db.push_face_info(face);
        reset_cache();
        let mut reference = ReferenceCache::default();
        assert!(compare_query(&db, &mut reference, "Before").is_some());
        NAME_CACHE_WORK.with(|work| *work.borrow_mut() = [0; 3]);
        assert!(local_font_face(&db, "Before").is_some());
        assert_eq!(NAME_CACHE_WORK.with(|work| *work.borrow()), [1, 0, 1]);
        assert!(reference.local_font_face(&db, "Before").is_some());
        reference.assert_global();
        let old_len = std::fs::metadata(&path).unwrap().len();
        std::fs::write(&path, name_fixture(&[(3, 0x0409, "After Much Longer")])).unwrap();
        assert_ne!(std::fs::metadata(&path).unwrap().len(), old_len);
        assert_eq!(compare_query(&db, &mut reference, "Before"), None);
        assert!(compare_query(&db, &mut reference, "After Much Longer").is_some());
        assert_eq!(reference.reads, 2);
        FULL_NAMES.with(|cache| assert_eq!(cache.borrow().len(), 2, "old File versions remain FIFO-live"));
        std::fs::remove_file(&path).unwrap();
        for _ in 0..2 { assert_eq!(compare_query(&db, &mut reference, "After Much Longer"), None); }
        assert_eq!(reference.reads, 4, "stat failure must not reuse or insert an entry");
    }

    fn fixture(icons: bool) -> fontdb::FaceInfo {
        crate::layout::inline_layout::cache_test_font_system(icons).db().faces().next().unwrap().clone()
    }

    fn name_fixture(records: &[(u16, u16, &str)]) -> Vec<u8> {
        let mut table = Vec::new();
        let storage_offset = 6 + records.len() * 12;
        for value in [0, records.len() as u16, storage_offset as u16] {
            table.extend_from_slice(&value.to_be_bytes());
        }
        let mut strings = Vec::new();
        for &(platform, language, text) in records {
            let encoded: Vec<_> = if platform == 1 { text.as_bytes().to_vec() }
                else { text.encode_utf16().flat_map(u16::to_be_bytes).collect() };
            for value in [platform, u16::from(platform != 1), language, 4,
                encoded.len() as u16, strings.len() as u16] {
                table.extend_from_slice(&value.to_be_bytes());
            }
            strings.extend_from_slice(&encoded);
        }
        table.extend(strings);
        // A single name table is enough for the structured name-table reader.
        let mut sfnt = Vec::new();
        sfnt.extend_from_slice(&0x00010000u32.to_be_bytes());
        for value in [1u16, 16, 0, 0] { sfnt.extend_from_slice(&value.to_be_bytes()); }
        sfnt.extend_from_slice(b"name");
        for value in [0u32, 28, table.len() as u32] { sfnt.extend_from_slice(&value.to_be_bytes()); }
        sfnt.extend(table);
        sfnt
    }

    #[test]
    fn local_full_names_use_us_english_or_first_localization_without_locale_substitution() {
        assert_eq!(full_name(&name_fixture(&[(3, 0x040c, "French"),
            (3, 0x0809, "British"), (3, 0x0409, "US English")]), 0).as_deref(), Some("us english"));
        assert_eq!(full_name(&name_fixture(&[(3, 0x040c, "First"),
            (3, 0x0809, "British")]), 0).as_deref(), Some("first"));
        assert_eq!(full_name(&name_fixture(&[(3, 0x040c, "First"),
            (1, 0, "Mac English")]), 0).as_deref(), Some("mac english"));
        assert!(full_name(&[0; 12], 0).is_none());
        assert!(full_name(&name_fixture(&[(3, 0x0409, "Valid")]), 1).is_none());
    }

    #[test]
    fn local_full_name_skips_discarded_localizations_with_original_selection() {
        fn reference(bytes: &[u8]) -> (Option<String>, [usize; 2]) {
            let font = FontRef::from_index(bytes, 0).unwrap();
            let names = font.name().unwrap();
            let mut first = None;
            let mut work = [0; 2];
            for record in names.name_record() {
                if record.name_id() != NameId::FULL_NAME { continue; }
                work[0] += 1;
                let Ok(value) = record.string(names.string_data()) else { continue; };
                work[1] += 1;
                let value = value.to_string();
                if value.is_empty() { continue; }
                if (record.platform_id() == 3 && record.language_id() == 0x0409)
                    || (record.platform_id() == 1 && record.language_id() == 0)
                {
                    return (Some(value.to_lowercase()), work);
                }
                if first.is_none() { first = Some(value.to_lowercase()); }
            }
            (first, work)
        }
        fn check(bytes: &[u8], expected: Option<&str>) -> [usize; 2] {
            let (old, _) = reference(bytes);
            NAME_RECORD_WORK.with(|work| work.set([0; 2]));
            let actual = full_name(bytes, 0);
            assert_eq!(actual, old);
            assert_eq!(actual.as_deref(), expected);
            NAME_RECORD_WORK.with(|work| work.get())
        }
        let many = name_fixture(&vec![(3, 0x040c, "Fallback"); 64]);
        assert_eq!(reference(&many).1, [64, 64]);
        assert_eq!(check(&many, Some("fallback")), [1, 1]);
        for (records, expected) in [
            (vec![(3, 0x040c, "First"), (3, 0x0809, "Second"), (3, 0x0409, "US")], Some("us")),
            (vec![(3, 0x040c, "First"), (1, 0, "Mac"), (3, 0x0409, "US")], Some("mac")),
            (vec![(3, 0x040c, "First"), (3, 0x0409, ""), (1, 0, "Mac")], Some("mac")),
            (vec![(3, 0x040c, ""), (3, 0x0809, "First"), (3, 0x040c, "Second")], Some("first")),
            (vec![(3, 0x040c, ""), (3, 0x0409, "")], None),
            (vec![(3, 0x040c, "  MiXeD  ")], Some("  mixed  ")),
        ] {
            check(&name_fixture(&records), expected);
        }
        // Corrupt a preferred record's string offset, without changing record order.
        let mut invalid_preferred = name_fixture(&[(3, 0x040c, "First"),
            (3, 0x0409, "Invalid"), (3, 0x0809, "Discarded"), (1, 0, "Mac")]);
        let offset = 28 + 6 + 12 + 10;
        invalid_preferred[offset..offset + 2].copy_from_slice(&u16::MAX.to_be_bytes());
        check(&invalid_preferred, Some("mac"));
        let mut invalid_first = name_fixture(&[(3, 0x040c, "Invalid"), (3, 0x0809, "First")]);
        let offset = 28 + 6 + 10;
        invalid_first[offset..offset + 2].copy_from_slice(&u16::MAX.to_be_bytes());
        check(&invalid_first, Some("first"));
    }

    #[test]
    fn repeated_missing_local_names_do_not_reparse_a_large_font_catalogue() {
        FULL_NAMES.with(|cache| cache.borrow_mut().clear());
        NAME_TABLE_READS.with(|reads| reads.set(0));
        let mut db = fontdb::Database::new();
        let seed = fixture(false);
        for index in 0..MIN_LOCAL_NAME_CACHE_CAPACITY + 16 {
            let mut face = seed.clone();
            face.id = fontdb::ID::dummy();
            face.post_script_name = format!("Face-{index}");
            face.source = fontdb::Source::Binary(Arc::new(name_fixture(&[(3, 0x0409, &format!("Full {index}"))])));
            db.push_face_info(face);
        }
        assert_eq!(local_font_face(&db, "Missing First"), None);
        assert_eq!(NAME_TABLE_READS.with(|reads| reads.get()), db.len());
        assert_eq!(local_font_face(&db, "Missing Second"), None);
        assert_eq!(NAME_TABLE_READS.with(|reads| reads.get()), db.len());
        FULL_NAMES.with(|cache| assert!(cache.borrow().len() <= db.len()));
    }

    #[test]
    fn local_font_names_select_full_or_postscript_names_not_family_variants() {
        FULL_NAMES.with(|cache| cache.borrow_mut().clear());
        NAME_TABLE_READS.with(|reads| reads.set(0));
        let mut db = fontdb::Database::new();
        let mut ornaments = fixture(true);
        ornaments.id = fontdb::ID::dummy();
        ornaments.post_script_name = "UnrelatedOrnaments".into();
        ornaments.families = vec![("Roboto".into(), fontdb::Language::English_UnitedStates)];
        db.push_face_info(ornaments);
        let mut regular = fixture(false);
        regular.id = fontdb::ID::dummy();
        regular.post_script_name = "UniqueRegularFace".into();
        regular.families = vec![("Roboto".into(), fontdb::Language::English_UnitedStates)];
        db.push_face_info(regular);
        let id = db.faces().find(|face| face.post_script_name == "UniqueRegularFace").unwrap().id;
        assert_eq!(local_font_face(&db, "Roboto"), Some(id));
        assert_eq!(local_font_face(&db, "uniqueregularface"), Some(id));
        let reads = NAME_TABLE_READS.with(|reads| reads.get());
        assert_eq!(reads, 2);
        assert_eq!(local_font_face(&db, "ROBOTO"), Some(id));
        assert_eq!(NAME_TABLE_READS.with(|reads| reads.get()), reads);
        let mut copy = db.face(id).unwrap().clone();
        copy.id = fontdb::ID::dummy();
        copy.post_script_name = "AliasUniqueRegularFace".into();
        copy.families = vec![("InventedFamilyOnly".into(), fontdb::Language::English_UnitedStates)];
        db.push_face_info(copy);
        assert_eq!(local_font_face(&db, "InventedFamilyOnly"), None);
        assert_eq!(NAME_TABLE_READS.with(|reads| reads.get()), reads);
    }

    #[test]
    fn local_font_name_cache_does_not_retain_fonts_or_reuse_replaced_bytes() {
        FULL_NAMES.with(|cache| cache.borrow_mut().clear());
        let mut db = fontdb::Database::new();
        let mut face = fixture(false);
        face.id = fontdb::ID::dummy();
        face.post_script_name = "ReusedMetadata".into();
        let weak = match &face.source {
            fontdb::Source::Binary(data) => Arc::downgrade(data),
            _ => panic!("fixture must be in memory"),
        };
        db.push_face_info(face);
        assert!(local_font_face(&db, "Roboto").is_some());
        let id = db.faces().next().unwrap().id;
        db.remove_face(id);
        let mut replacement = fixture(true);
        replacement.id = fontdb::ID::dummy();
        replacement.post_script_name = "ReusedMetadata".into();
        db.push_face_info(replacement);
        assert_eq!(local_font_face(&db, "Roboto"), None);
        assert!(weak.upgrade().is_none(), "name cache must not hold decoded font buffers");
    }
}
