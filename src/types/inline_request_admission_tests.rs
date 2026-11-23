use super::*;
use std::sync::Arc;

type Request = (usize, Arc<str>, String, String);

thread_local! {
    static SORTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn record_sorted(count: usize) { SORTED.with(|work| work.set(work.get() + count)); }

// Previous admission algorithm, retaining its full-slot sorting independently.
fn original(doc: &mut Document) -> (Vec<Request>, usize) {
    let mut slots: Vec<_> = doc.async_inline_stylesheet_slots.iter().copied().collect();
    slots.sort_unstable();
    let sorted = slots.len();
    let mut requests = Vec::new();
    for slot in slots {
        let Some(DocumentStylesheet::Inline { css, media }) = doc.document_stylesheets.get(slot) else {
            doc.async_inline_stylesheet_requests.remove(&slot);
            continue;
        };
        if !doc.stylesheet_media_matches(media) { continue; }
        let matches = |source: &Arc<str>, base: &str| {
            base == doc.base_url && (Arc::ptr_eq(source, css) || source.as_ref() == css.as_ref())
        };
        if doc.inline_stylesheet_cache.get(&slot).is_some_and(|cached| matches(&cached.source, &cached.base_url))
            || doc.async_inline_stylesheet_requests.get(&slot).is_some_and(|(source, base)| matches(source, base))
        { continue; }
        doc.async_inline_stylesheet_requests.insert(slot, (css.clone(), doc.base_url.clone()));
        requests.push((slot, css.clone(), doc.base_url.clone(), media.clone()));
    }
    (requests, sorted)
}

fn compare(doc: &mut Document) -> (usize, usize, usize) {
    let mut expected = doc.clone();
    // Ordinary cloning intentionally drops live async requests.
    expected.async_inline_stylesheet_requests = doc.async_inline_stylesheet_requests.clone();
    let (requests, original_work) = original(&mut expected);
    SORTED.with(|work| work.set(0));
    let actual = doc.take_inline_stylesheet_requests();
    assert_eq!(actual, requests);
    assert_eq!(doc.async_inline_stylesheet_requests, expected.async_inline_stylesheet_requests);
    (actual.len(), SORTED.with(std::cell::Cell::get), original_work)
}

#[test]
fn inline_request_admission_sorts_only_new_work_with_exact_original_oracle() {
    let mut doc = crate::parse_html("<!doctype html><body><p>Ready</p>");
    for slot in 0..2048 {
        doc.reserve_streamed_inline_stylesheet(format!(".item-{slot}{{color:red}}"), String::new());
    }
    assert_eq!(compare(&mut doc), (2048, 2048, 2048));
    for _ in 0..8 { assert_eq!(compare(&mut doc), (0, 0, 2048)); }
    let DocumentStylesheet::Inline { css, .. } = &mut doc.document_stylesheets[900] else { unreachable!() };
    *css = ".changed{color:blue}".into();
    assert_eq!(compare(&mut doc), (1, 1, 2048));
    // Installed results can replace in-flight records, without scheduling again.
    for slot in 0..2048 {
        let DocumentStylesheet::Inline { css, .. } = &doc.document_stylesheets[slot] else { unreachable!() };
        doc.inline_stylesheet_cache.insert(slot, CachedInlineStylesheet {
            source: css.clone(), base_url: doc.base_url.clone(), sheet: Arc::new(Stylesheet::default()),
        });
    }
    doc.async_inline_stylesheet_requests.clear();
    assert_eq!(compare(&mut doc), (0, 0, 2048));
    doc.base_url = "https://example.test/rebased/".into();
    assert_eq!(compare(&mut doc), (2048, 2048, 2048));
}

#[test]
fn inline_request_admission_keeps_media_source_identity_order_and_stale_cleanup() {
    let mut doc = crate::parse_html("<!doctype html><body>");
    doc.viewport_w = 320.0;
    doc.viewport_h = 240.0;
    doc.device_pixel_ratio = 1.0;
    for (source, media) in [("a{}", "all"), ("b{}", "(min-width:600px)"),
        ("c{}", "(min-resolution:2dppx)"), ("d{}", "all")] {
        doc.reserve_streamed_inline_stylesheet(source.into(), media.into());
    }
    assert_eq!(compare(&mut doc), (2, 2, 4));
    doc.viewport_w = 800.0;
    doc.device_pixel_ratio = 2.0;
    assert_eq!(compare(&mut doc), (2, 2, 4));
    // Equal content in a distinct Arc must not generate a duplicate request.
    let DocumentStylesheet::Inline { css, .. } = &mut doc.document_stylesheets[0] else { unreachable!() };
    *css = Arc::from(css.to_string());
    assert_eq!(compare(&mut doc), (0, 0, 4));
    doc.document_stylesheets[0] = DocumentStylesheet::Linked { href: "other.css".into(), media: String::new() };
    doc.async_inline_stylesheet_slots.insert(100);
    doc.async_inline_stylesheet_requests.insert(100, ("stale{}".into(), doc.base_url.clone()));
    assert_eq!(compare(&mut doc), (0, 0, 5));
    assert!(!doc.async_inline_stylesheet_requests.contains_key(&0));
    assert!(!doc.async_inline_stylesheet_requests.contains_key(&100));
}
