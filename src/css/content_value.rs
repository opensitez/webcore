//! Checked content descriptors shared by declaration producers and image selection.
use crate::types::{CssContentImage, CssContentValue, GeneratedContentPart};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

const MAX_CONTENT_CACHE_ENTRIES: usize = 128;
const MAX_CONTENT_CACHE_BYTES: usize = 256 * 1024;
const MAX_CONTENT_CACHE_ENTRY_BYTES: usize = 16 * 1024;

#[derive(Default)]
struct ContentCache {
    entries: HashMap<Arc<str>, (Option<Arc<CssContentValue>>, usize)>,
    order: VecDeque<Arc<str>>,
    bytes: usize,
}

thread_local! {
    static CACHE: std::cell::RefCell<ContentCache> = Default::default();
    #[cfg(test)]
    static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn parse(source: &str) -> Option<Arc<CssContentValue>> {
    #[cfg(test)]
    PARSES.with(|count| count.set(count.get() + 1));
    let mut parts = super::apply::parse_content_parts_checked(source, None)?;
    let image = if parts.len() == 1 {
        // An `image-set()` keeps its chosen option's resolution, which scales
        // the replaced element's natural size (WPT `image-set-resolution-001`).
        let resolution = super::syntax::name_token(source)
            .filter(|(_, _, function)| *function)
            .and_then(|(_, start, _)| super::syntax::function_body(source, start))
            .and_then(|(_, end)| super::property_defs::content_image_set_choice(&source[..end]))
            .map_or(1.0, |(_, resolution)| resolution);
        let resolution_bits = resolution.to_bits();
        match parts.pop().unwrap() {
            GeneratedContentPart::Image(url) =>
                Some(CssContentImage { url: url.into(), gradient: false, resolution_bits }),
            GeneratedContentPart::Gradient(source) =>
                Some(CssContentImage { url: source.into(), gradient: true, resolution_bits: 1f32.to_bits() }),
            _ => None,
        }
    } else { None };
    let source: Arc<str> = match super::syntax::keyword_token(source) {
        Some(name) if name.eq_ignore_ascii_case("normal") => "normal".into(),
        Some(name) if name.eq_ignore_ascii_case("none") => "none".into(),
        _ => source.into(),
    };
    Some(Arc::new(CssContentValue { source, image }))
}

pub(crate) fn content_image_value_for_style(style: &crate::types::ComputedStyle) -> Option<Arc<CssContentValue>> {
    let source = style.rare().content.trim();
    if source.is_empty() { return None; }
    if let Some(value) = style.rare().content_value.as_ref()
        .filter(|value| value.source.as_ref() == source)
    {
        return value.image.as_ref().map(|_| value.clone());
    }
    let value = content_value_for_source(source)?;
    value.image.as_ref()?;
    Some(value)
}

pub(crate) fn content_value_for_source(source: &str) -> Option<Arc<CssContentValue>> {
    let source = source.trim();
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((value, _)) = cache.entries.get(source) { return value.clone(); }
        let value = parse(source);
        if source.len() > MAX_CONTENT_CACHE_ENTRY_BYTES { return value; }
        let key: Arc<str> = match &value {
            Some(value) if value.source.as_ref() == source => value.source.clone(),
            _ => source.into(),
        };
        let bytes = key.len() + value.as_ref().map_or(0, |value| {
            std::mem::size_of::<CssContentValue>()
                + if Arc::ptr_eq(&key, &value.source) { 0 } else { value.source.len() }
                + value.image.as_ref().map_or(0, |image| image.url.len())
        });
        if bytes > MAX_CONTENT_CACHE_ENTRY_BYTES { return value; }
        while cache.entries.len() >= MAX_CONTENT_CACHE_ENTRIES
            || cache.bytes + bytes > MAX_CONTENT_CACHE_BYTES
        {
            let Some(oldest) = cache.order.pop_front() else { break; };
            if let Some((_, bytes)) = cache.entries.remove(&oldest) { cache.bytes -= bytes; }
        }
        cache.bytes += bytes;
        cache.order.push_back(key.clone());
        cache.entries.insert(key, (value.clone(), bytes));
        value
    })
}

#[cfg(test)]
pub(crate) fn reset_content_value_cache_test() {
    CACHE.with(|cache| *cache.borrow_mut() = ContentCache::default());
    PARSES.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn content_value_parse_count_test() -> usize { PARSES.with(|count| count.get()) }

#[cfg(test)]
#[path = "../tests/test_css_content_sources.rs"]
mod source_tests;

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn entry_eviction_preserves_live_descriptors_and_negative_results() {
        reset_content_value_cache_test();
        let retained = content_value_for_source("url(first.svg)").unwrap();
        for index in 0..MAX_CONTENT_CACHE_ENTRIES {
            assert!(content_value_for_source(&format!("url(image-{index}.svg)")).is_some());
        }
        CACHE.with(|cache| {
            let cache = cache.borrow();
            assert_eq!(cache.entries.len(), MAX_CONTENT_CACHE_ENTRIES);
            assert_eq!(cache.order.len(), cache.entries.len());
            assert!(!cache.entries.contains_key("url(first.svg)"));
        });
        assert_eq!(retained.image.as_ref().unwrap().url.as_ref(), "first.svg");
        let fresh = content_value_for_source("url(first.svg)").unwrap();
        assert_eq!(retained, fresh);
        assert!(!Arc::ptr_eq(&retained, &fresh));
        assert!(content_value_for_source("url(image.svg) bogus").is_none());
        let parses = content_value_parse_count_test();
        assert!(content_value_for_source("url(image.svg) bogus").is_none());
        assert_eq!(content_value_parse_count_test(), parses);
    }

    #[test]
    fn byte_budget_evicts_before_entry_limit_without_stale_accounting() {
        reset_content_value_cache_test();
        let padding = "a".repeat(MAX_CONTENT_CACHE_ENTRY_BYTES / 3);
        for index in 0..MAX_CONTENT_CACHE_ENTRIES {
            assert!(content_value_for_source(&format!("url({padding}-{index}.svg)")).is_some());
            CACHE.with(|cache| {
                let cache = cache.borrow();
                assert!(cache.bytes <= MAX_CONTENT_CACHE_BYTES);
                assert_eq!(cache.bytes, cache.entries.values().map(|(_, bytes)| bytes).sum::<usize>());
                assert_eq!(cache.order.len(), cache.entries.len());
            });
        }
        CACHE.with(|cache| assert!(cache.borrow().entries.len() < MAX_CONTENT_CACHE_ENTRIES));
    }
}
