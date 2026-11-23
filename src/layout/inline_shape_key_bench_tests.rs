use super::*;
use std::collections::{HashMap, hash_map::RandomState};
use std::hash::Hash;
use std::hint::black_box;
use std::time::{Duration, Instant};

// Frozen pre-scope key. Do not route this baseline through InlineShapeKey.
#[derive(PartialEq, Eq, Hash)]
struct OriginalKey {
    text: String,
    family: String,
    attrs: cosmic_text::AttrsOwned,
    metrics: [u32; 2],
    synthesis: webcanvas::fonts::FontSynthesis,
}

const FAMILY: &str = "Key Cost Fixture, sans-serif";
const METRICS: [u32; 2] = [20.0_f32.to_bits(), 24.0_f32.to_bits()];

fn stable_scope() -> InlineShapingScope {
    (FontCacheScope {
        database: 0x1000,
        faces: 128,
        revision: 3,
        reset_revision: 5,
        metric_revision: 7,
        css_faces: 11,
        environment: 13,
    }, 17)
}

fn request_attrs() -> Attrs<'static> {
    let mut features = cosmic_text::FontFeatures::new();
    features.disable(cosmic_text::FeatureTag::STANDARD_LIGATURES)
        .enable(cosmic_text::FeatureTag::KERNING);
    Attrs::new().family(Family::Name("Key Cost Fixture"))
        .weight(Weight(400)).metadata(37).font_features(features)
}

fn original_key(text: &str, attrs: &Attrs<'_>) -> OriginalKey {
    OriginalKey {
        text: text.into(),
        family: FAMILY.into(),
        attrs: cosmic_text::AttrsOwned::new(attrs),
        metrics: METRICS,
        synthesis: webcanvas::fonts::FontSynthesis::default(),
    }
}

fn widened_key(text: &str, attrs: &Attrs<'_>, scope: InlineShapingScope) -> InlineShapeKey {
    widened_key_with_fingerprint(text, attrs, scope, inline_shape_scope_fingerprint(scope))
}

fn widened_key_with_fingerprint(text: &str, attrs: &Attrs<'_>, scope: InlineShapingScope,
    scope_fingerprint: u64) -> InlineShapeKey {
    InlineShapeKey {
        scope,
        scope_fingerprint,
        text: text.into(),
        family: FAMILY.into(),
        attrs: cosmic_text::AttrsOwned::new(attrs),
        metrics: METRICS,
        synthesis: webcanvas::fonts::FontSynthesis::default(),
    }
}

fn assert_original_fields(original: &OriginalKey, widened: &InlineShapeKey) {
    // Exhaustive destructuring forces review if either key gains a field.
    let OriginalKey { text, family, attrs, metrics, synthesis } = original;
    let InlineShapeKey { scope: _, scope_fingerprint: _, text: new_text, family: new_family,
        attrs: new_attrs, metrics: new_metrics, synthesis: new_synthesis } = widened;
    assert_eq!((text, family, attrs, metrics, synthesis),
        (new_text, new_family, new_attrs, new_metrics, new_synthesis));
}

#[test]
fn shape_key_bench_baseline_fields_match_and_remain_discriminating() {
    let attrs = request_attrs();
    let original = original_key("eightkey", &attrs);
    let widened = widened_key("eightkey", &attrs, stable_scope());
    assert_original_fields(&original, &widened);
    assert!(original == original_key("eightkey", &attrs));
    assert!(widened == widened_key("eightkey", &attrs, stable_scope()));
    for field in 0..5 {
        let mut other_original = original_key("eightkey", &attrs);
        let mut other_widened = widened_key("eightkey", &attrs, stable_scope());
        match field {
            0 => { other_original.text.push('x'); other_widened.text.push('x'); }
            1 => { other_original.family.push('x'); other_widened.family.push('x'); }
            2 => {
                let changed = attrs.clone().metadata(38);
                other_original.attrs = cosmic_text::AttrsOwned::new(&changed);
                other_widened.attrs = cosmic_text::AttrsOwned::new(&changed);
            }
            3 => { other_original.metrics[0] ^= 1; other_widened.metrics[0] ^= 1; }
            _ => { other_original.synthesis.weight = false; other_widened.synthesis.weight = false; }
        }
        assert_original_fields(&other_original, &other_widened);
        assert!(original != other_original, "baseline ignored field {field}");
        assert!(widened != other_widened, "widened key ignored field {field}");
    }
}

#[test]
fn shape_key_bench_widened_key_separates_owner_and_resources() {
    let attrs = request_attrs();
    let scope = stable_scope();
    let original = original_key("eightkey", &attrs);
    let random = RandomState::new();
    let mut old_map = HashMap::with_capacity_and_hasher(8, random.clone());
    let mut new_map = HashMap::with_capacity_and_hasher(8, random);
    old_map.insert(original, 1);
    new_map.insert(widened_key("eightkey", &attrs, scope), 1);
    assert_eq!(new_map.get(&widened_key("eightkey", &attrs, scope)), Some(&1));
    for changed in [
        (FontCacheScope { database: scope.0.database + 1, ..scope.0 }, scope.1),
        (scope.0, scope.1 + 1),
    ] {
        let widened = widened_key("eightkey", &attrs, changed);
        let original = original_key("eightkey", &attrs);
        assert_original_fields(&original, &widened);
        assert_eq!(old_map.get(&original), Some(&1));
        assert_eq!(new_map.get(&widened), None);
    }
}

fn changed_scopes(scope: InlineShapingScope) -> [InlineShapingScope; 8] {
    // New scope fields must acquire an explicit separation test.
    let FontCacheScope { database, faces, revision, reset_revision, metric_revision,
        css_faces, environment } = scope.0;
    [
        (FontCacheScope { database: database ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { faces: faces ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { revision: revision ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { reset_revision: reset_revision ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { metric_revision: metric_revision ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { css_faces: css_faces ^ 1, ..scope.0 }, scope.1),
        (FontCacheScope { environment: environment ^ 1, ..scope.0 }, scope.1),
        (scope.0, scope.1 ^ 1),
    ]
}

#[test]
fn shape_key_hash_is_fingerprint_then_every_original_field() {
    #[derive(Default)]
    struct Writes(Vec<Vec<u8>>);
    impl std::hash::Hasher for Writes {
        fn finish(&self) -> u64 { 0 }
        fn write(&mut self, bytes: &[u8]) { self.0.push(bytes.to_vec()); }
    }
    let attrs = request_attrs();
    let scope = stable_scope();
    let fingerprint = inline_shape_scope_fingerprint(scope);
    let original = original_key("eightkey", &attrs);
    let widened = widened_key_with_fingerprint("eightkey", &attrs, scope, fingerprint);
    let mut expected = Writes::default();
    fingerprint.hash(&mut expected);
    original.hash(&mut expected);
    let mut actual = Writes::default();
    widened.hash(&mut actual);
    assert_eq!(actual.0, expected.0);
}

#[test]
fn shape_key_fingerprint_collisions_never_authorize_scope_hits() {
    use std::hash::BuildHasher;
    let attrs = request_attrs();
    let scope = stable_scope();
    let forced_fingerprint = 42;
    let mut map = HashMap::new();
    let original = widened_key_with_fingerprint("eightkey", &attrs, scope, forced_fingerprint);
    let original_hash = map.hasher().hash_one(&original);
    map.insert(original, 1);
    for (field, changed) in changed_scopes(scope).into_iter().enumerate() {
        let other = widened_key_with_fingerprint("eightkey", &attrs, changed, forced_fingerprint);
        assert_eq!(map.hasher().hash_one(&other), original_hash, "must force a full hash collision");
        assert!(other != widened_key_with_fingerprint("eightkey", &attrs, scope, forced_fingerprint));
        assert_eq!(map.get(&other), None, "colliding scope field {field} must not authorize a hit");
    }
    assert_eq!(map.get(&widened_key_with_fingerprint("eightkey", &attrs, scope, forced_fingerprint)), Some(&1));
}

#[test]
fn shape_key_cached_fingerprint_stable_a_b_a_and_unchanged_access() {
    let attrs = request_attrs();
    let a = stable_scope();
    let b = changed_scopes(a)[0];
    let mut cache = InlineShapeCache::default();
    let a_fingerprint = cache.fingerprint_for_scope(a);
    cache.entries.insert(widened_key_with_fingerprint("eightkey", &attrs, a, a_fingerprint),
        std::rc::Rc::new(Vec::new()));
    cache.bytes = 123;
    cache.invalidate_for_scope(a);
    assert_eq!(cache.fingerprint_for_scope(a), a_fingerprint);
    assert_eq!((cache.entries.len(), cache.bytes), (1, 123));
    let b_fingerprint = cache.fingerprint_for_scope(b);
    assert_eq!(b_fingerprint, inline_shape_scope_fingerprint(b));
    cache.entries.insert(widened_key_with_fingerprint("eightkey", &attrs, b, b_fingerprint),
        std::rc::Rc::new(Vec::new()));
    assert_eq!(cache.fingerprint_for_scope(a), a_fingerprint);
    assert_eq!((cache.entries.len(), cache.bytes), (2, 123));
    assert!(cache.entries.contains_key(&widened_key_with_fingerprint("eightkey", &attrs, a, a_fingerprint)));
    assert!(cache.entries.contains_key(&widened_key_with_fingerprint("eightkey", &attrs, b, b_fingerprint)));
}

#[test]
fn shape_key_cached_fingerprint_preserves_global_and_same_owner_fences() {
    let attrs = request_attrs();
    let scope = stable_scope();
    for (field, changed) in changed_scopes(scope).into_iter().enumerate().skip(1) {
        for cross_owner in [false, true] {
            let mut previous = scope;
            if cross_owner { previous.0.database ^= 1; }
            let mut cache = InlineShapeCache::default();
            let fingerprint = cache.fingerprint_for_scope(previous);
            cache.entries.insert(widened_key_with_fingerprint("eightkey", &attrs, previous, fingerprint),
                std::rc::Rc::new(Vec::new()));
            cache.bytes = 123;
            let changed_fingerprint = cache.fingerprint_for_scope(changed);
            assert_eq!(cache.scope, Some(changed));
            assert_eq!(changed_fingerprint, inline_shape_scope_fingerprint(changed));
            let global_change = (2..=5).contains(&field);
            let cleared = global_change || !cross_owner;
            assert_eq!(cache.entries.is_empty(), cleared, "field={field} cross_owner={cross_owner}");
            assert_eq!(cache.bytes, if cleared { 0 } else { 123 });
            assert_eq!(cache.fingerprint_for_scope(changed), changed_fingerprint);
        }
    }
}

fn time_key_lookups<K: Eq + Hash>(map: &HashMap<K, u64>, texts: &[String],
    iterations: usize, make_key: impl Fn(&str) -> K) -> (Duration, u64) {
    let mut checksum = 0_u64;
    let started = Instant::now();
    for iteration in 0..iterations {
        let key = make_key(black_box(texts[iteration & 7].as_str()));
        let value = black_box(map).get(black_box(&key)).copied().expect("seeded key must hit");
        checksum = checksum.wrapping_add(black_box(value));
        // Key destruction, including String/Attrs allocations, stays inside timing.
        drop(key);
    }
    let elapsed = started.elapsed();
    (elapsed, black_box(checksum))
}

fn median(mut values: [f64; 7]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[3]
}

#[test]
#[ignore = "optimized key-cost microbenchmark only; run --release --ignored --nocapture"]
fn inline_shape_key_single_owner_construction_and_lookup_cost() {
    assert!(!cfg!(debug_assertions), "run this ignored benchmark in an optimized release target");
    const ITERATIONS: usize = 100_000;
    const PAIRS: usize = 7;
    let attrs = black_box(request_attrs());
    let scope = black_box(stable_scope());
    let mut scope_cache = InlineShapeCache::default();
    let scope_fingerprint = black_box(scope_cache.fingerprint_for_scope(scope));
    let random = RandomState::new();
    eprintln!("KEY COST ONLY: construction + eight-entry HashMap hit + destruction; \
        fingerprint precomputed outside timing for stable-owner access; \
        scope transitions/fingerprint computation, validation, shaping, cache invalidation, \
        admission, allocation counting, and end-to-end layout excluded");
    eprintln!("original_key_bytes={} widened_key_bytes={} scope_bytes={}",
        std::mem::size_of::<OriginalKey>(), std::mem::size_of::<InlineShapeKey>(),
        std::mem::size_of::<InlineShapingScope>());
    for bytes in [8, 64, 1024] {
        let texts: Vec<String> = (0..8).map(|index| {
            let mut text = vec![b'x'; bytes];
            text[0] = b'a' + index;
            String::from_utf8(text).unwrap()
        }).collect();
        let mut original_map = HashMap::with_capacity_and_hasher(8, random.clone());
        let mut widened_map = HashMap::with_capacity_and_hasher(8, random.clone());
        for (index, text) in texts.iter().enumerate() {
            original_map.insert(original_key(text, &attrs), index as u64 + 1);
            widened_map.insert(widened_key_with_fingerprint(text, &attrs, scope, scope_fingerprint), index as u64 + 1);
        }
        assert_eq!((original_map.len(), widened_map.len()), (8, 8));
        assert_eq!(original_map.capacity(), widened_map.capacity());
        let run_original = |iterations| time_key_lookups(&original_map, &texts, iterations,
            |text| original_key(text, black_box(&attrs)));
        let run_widened = |iterations| time_key_lookups(&widened_map, &texts, iterations,
            |text| widened_key_with_fingerprint(text, black_box(&attrs), scope, scope_fingerprint));
        // Warm both lookup/allocation paths; maps and fixture setup are not timed.
        let _ = black_box(run_original(1024));
        let _ = black_box(run_widened(1024));
        let mut original_ns = [0.0; PAIRS];
        let mut widened_ns = [0.0; PAIRS];
        let mut delta_ns = [0.0; PAIRS];
        let mut overhead_pct = [0.0; PAIRS];
        for pair in 0..PAIRS {
            let (original, widened) = if pair % 2 == 0 {
                (run_original(ITERATIONS), run_widened(ITERATIONS))
            } else {
                let widened = run_widened(ITERATIONS);
                (run_original(ITERATIONS), widened)
            };
            let expected_checksum = (ITERATIONS / 8) as u64 * 36;
            assert_eq!(original.1, expected_checksum);
            assert_eq!(widened.1, expected_checksum);
            original_ns[pair] = original.0.as_secs_f64() * 1e9 / ITERATIONS as f64;
            widened_ns[pair] = widened.0.as_secs_f64() * 1e9 / ITERATIONS as f64;
            delta_ns[pair] = widened_ns[pair] - original_ns[pair];
            overhead_pct[pair] = delta_ns[pair] / original_ns[pair] * 100.0;
            eprintln!("text_bytes={bytes} pair={} order={} iterations={ITERATIONS} \
                original_ns/op={:.3} widened_ns/op={:.3} delta_ns/op={:.3} overhead_pct={:.3} checksum={}",
                pair + 1, if pair % 2 == 0 { "original-first" } else { "widened-first" },
                original_ns[pair], widened_ns[pair], delta_ns[pair], overhead_pct[pair], original.1);
        }
        eprintln!("text_bytes={bytes} entries=8 capacity={} pairs={PAIRS} \
            median_original_ns/op={:.3} median_widened_ns/op={:.3} \
            median_paired_delta_ns/op={:.3} median_paired_overhead_pct={:.3}",
            original_map.capacity(), median(original_ns), median(widened_ns),
            median(delta_ns), median(overhead_pct));
    }
}
