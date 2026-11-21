use std::sync::Arc;
use super::{reset_content_value_cache_test, content_value_parse_count_test};

use crate::css::{apply_css_value, apply_property, content_value_for_source, pre_parse_value};
use crate::css::properties::PropertyId;
use crate::types::{ComputedStyle, CssValue, WebCore};

fn image_source(node: &WebCore) -> Option<Arc<str>> {
    crate::html::css_content_image_source(node)
}

#[test]
fn css_content_source_manual_img_writes_reject_stale_typed_provenance() {
    reset_content_value_cache_test();
    let old = content_value_for_source("url(old.svg)").unwrap();
    let mut image = WebCore::new("img");
    image.attributes.insert("src", "authored.png");
    {
        let style = Arc::make_mut(&mut image.style);
        style.rare_mut().content = old.source.to_string();
        style.rare_mut().content_value = Some(old.clone());
    }
    assert_eq!(image_source(&image).as_deref(), Some("old.svg"));
    assert_eq!(content_value_parse_count_test(), 1);
    for (source, expected) in [
        ("none", None),
        ("normal", None),
        ("", None),
        ("url(new.svg)", Some("new.svg")),
        ("url(one.svg) url(two.svg)", None),
        ("url(new.svg) bogus", None),
    ] {
        Arc::make_mut(&mut image.style).rare_mut().content = source.into();
        let selected = image_source(&image);
        assert_eq!(selected.as_deref(), expected);
        let parses = content_value_parse_count_test();
        for _ in 0..32 {
            let repeated = image_source(&image);
            assert_eq!(repeated.as_deref(), expected, "manual source {source:?}");
            if let (Some(first), Some(repeated)) = (&selected, &repeated) {
                assert!(Arc::ptr_eq(first, repeated));
            }
        }
        assert_eq!(content_value_parse_count_test(), parses, "warm manual source {source:?} reparsed");
        assert!(Arc::ptr_eq(image.style.rare().content_value.as_ref().unwrap(), &old),
            "read-only compatibility lookup must not mutate shared style metadata");
        assert_eq!(image.attributes.get("src").unwrap(), "authored.png");
    }
}

#[test]
fn css_content_source_checked_producer_and_compiled_apply_share_retained_payload() {
    reset_content_value_cache_test();
    let source = "url(typed-source.svg) / \"accessible source\"";
    let first = content_value_for_source(source).unwrap();
    assert_eq!(first.source.as_ref(), source);
    assert_eq!(first.image.as_ref().unwrap().url.as_ref(), "typed-source.svg");
    assert_eq!(content_value_parse_count_test(), 1);
    for _ in 0..64 {
        assert!(Arc::ptr_eq(&first, &content_value_for_source(source).unwrap()),
            "repeated checked production should reuse the retained parsed payload");
    }
    let parsed = pre_parse_value(PropertyId::Content, source);
    let CssValue::Content(compiled) = &parsed else { panic!("static content must compile as typed content"); };
    assert!(Arc::ptr_eq(&first, compiled));
    assert_eq!(parsed.raw_str(), source, "source-aware consumers cannot receive an empty typed raw_str");
    assert!(!parsed.has_var());
    let mut image = WebCore::new("img");
    for _ in 0..32 {
        apply_css_value(Arc::make_mut(&mut image.style), PropertyId::Content, &parsed);
        assert!(Arc::ptr_eq(image.style.rare().content_value.as_ref().unwrap(), compiled));
        assert_eq!(image_source(&image).as_deref(), Some("typed-source.svg"));
        assert!(Arc::ptr_eq(&image_source(&image).unwrap(), &compiled.image.as_ref().unwrap().url));
    }
    assert_eq!(content_value_parse_count_test(), 1,
        "producer, compiled apply, and warm image selection must share the original parse");
}

#[test]
fn css_content_source_copy_reset_and_invalid_assignment_keep_metadata_coherent() {
    reset_content_value_cache_test();
    let mut parent = ComputedStyle::default();
    apply_property(&mut parent, "content", "url(parent.svg)");
    let original = parent.rare().content_value.as_ref().unwrap().clone();
    let mut child = ComputedStyle::default();
    (crate::css::property_defs::get(PropertyId::Content).copy)(&mut child, &parent);
    assert_eq!(child.rare().content, parent.rare().content);
    assert!(Arc::ptr_eq(child.rare().content_value.as_ref().unwrap(), &original));
    apply_property(&mut child, "content", "url(invalid.svg) bogus");
    let parses = content_value_parse_count_test();
    for _ in 0..32 {
        apply_property(&mut child, "content", "url(invalid.svg) bogus");
    }
    assert_eq!(content_value_parse_count_test(), parses, "cached invalid values must not reparse");
    assert_eq!(child.rare().content, parent.rare().content);
    assert!(Arc::ptr_eq(child.rare().content_value.as_ref().unwrap(), &original));
    for reset in [CssValue::Initial, CssValue::Unset] {
        let mut image = WebCore::new("img");
        image.style = Arc::new(child.clone());
        apply_css_value(Arc::make_mut(&mut image.style), PropertyId::Content, &reset);
        assert!(image_source(&image).is_none());
        if let Some(value) = &image.style.rare().content_value {
            assert_eq!(value.source.as_ref(), image.style.rare().content.as_str());
            assert!(value.image.is_none());
        }
    }
}

#[test]
fn css_content_source_variable_resolution_keeps_typed_source_not_rendered_text() {
    reset_content_value_cache_test();
    let source = "url(variable-source.svg) / \"variable alternative\"";
    let parsed = pre_parse_value(PropertyId::Content, "var(--replacement)");
    assert!(parsed.has_var(), "unresolved variables must retain their contextual raw path");
    assert_eq!(content_value_parse_count_test(), 0, "raw variables must not enter the static checked producer");
    let document = crate::parse_html(&format!(
        "<style>:root{{--replacement:{source}}}.image{{content:var(--replacement)}}</style><img id=a class=image><img id=b class=image>"
    ));
    let a = document.get_node(document.get_element_by_id("a").unwrap()).unwrap();
    let b = document.get_node(document.get_element_by_id("b").unwrap()).unwrap();
    for node in [a, b] {
        let value = node.style.rare().content_value.as_ref().unwrap();
        assert_eq!(value.source.as_ref(), node.style.rare().content.as_str());
        assert_eq!(value.image.as_ref().unwrap().url.as_ref(), "variable-source.svg");
        assert_eq!(image_source(node).as_deref(), Some("variable-source.svg"));
        assert!(node.style.rare().content.contains("variable alternative"));
    }
    assert!(Arc::ptr_eq(a.style.rare().content_value.as_ref().unwrap(),
        b.style.rare().content_value.as_ref().unwrap()));
    let parses = content_value_parse_count_test();
    for _ in 0..32 {
        assert_eq!(image_source(a).as_deref(), Some("variable-source.svg"));
        assert_eq!(image_source(b).as_deref(), Some("variable-source.svg"));
    }
    assert_eq!(content_value_parse_count_test(), parses);
}

#[test]
fn css_content_source_inherit_and_raw_variable_reset_do_not_keep_old_image() {
    reset_content_value_cache_test();
    let document = crate::parse_html("<style>#parent{content:url(inherited.svg)}#copy{content:inherit}#invalid{content:url(old.svg);content:var(--missing)}#fallback{content:var(--missing,none)}</style><div id=parent><img id=copy><img id=invalid><img id=fallback></div>");
    let parent = document.get_node(document.get_element_by_id("parent").unwrap()).unwrap();
    let child = document.get_node(document.get_element_by_id("copy").unwrap()).unwrap();
    assert!(Arc::ptr_eq(parent.style.rare().content_value.as_ref().unwrap(),
        child.style.rare().content_value.as_ref().unwrap()));
    assert_eq!(image_source(child).as_deref(), Some("inherited.svg"));
    for id in ["invalid", "fallback"] {
        let node = document.get_node(document.get_element_by_id(id).unwrap()).unwrap();
        assert!(image_source(node).is_none(), "{id} retained an obsolete image descriptor");
        if let Some(value) = &node.style.rare().content_value {
            assert_eq!(value.source.as_ref(), node.style.rare().content.as_str());
            assert!(value.image.is_none());
        }
    }
}

#[test]
fn css_content_source_oversized_descriptors_remain_checked_without_cache_retention() {
    reset_content_value_cache_test();
    let source = format!("url({}.svg)", "a".repeat(super::MAX_CONTENT_CACHE_ENTRY_BYTES));
    let first = content_value_for_source(&source).unwrap();
    let second = content_value_for_source(&source).unwrap();
    assert_eq!(first, second);
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(content_value_parse_count_test(), 2);
}

#[test]
fn css_content_source_empty_url_suppresses_author_source_until_reset() {
    let mut image = WebCore::new("img");
    image.attributes.insert("src", "author.svg");
    image.resolved_src = "https://example.test/author.svg".into();
    image.image_width = 80;
    image.image_height = 40;
    let pixels = Arc::new(vec![127; 80 * 40 * 4]);
    image.image_data = Some(pixels.clone());
    image.image_data_width = 80; image.image_data_height = 40;
    apply_property(Arc::make_mut(&mut image.style), "content", "url('')");
    assert_eq!(image_source(&image).as_deref(), Some(""));
    assert!(!crate::html::resolve_img_source_for_device_pixel_ratio(
        &mut image, "https://example.test/", 800.0, 600.0, 1.0));
    assert!(crate::types::reconcile_content_image(&mut image, "https://example.test/"));
    let state = image.current_content_image().unwrap();
    assert_eq!(state.status, crate::types::ContentImageStatus::Failed);
    assert_eq!(state.natural_dimensions(), (0.0, 0.0));
    assert!(!state.has_pixels());
    assert_eq!(image.resolved_src, "https://example.test/author.svg");
    assert_eq!((image.image_width, image.image_height), (80, 40));
    assert!(Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
    assert!(image.terminal_invalid_content_image());
    assert_eq!(image.attributes.get("src").unwrap(), "author.svg");
    apply_property(Arc::make_mut(&mut image.style), "content", "none");
    assert!(crate::types::reconcile_content_image(&mut image, "https://example.test/"));
    assert!(image.content_image.is_none());
    assert!(!crate::html::resolve_img_source_for_device_pixel_ratio(
        &mut image, "https://example.test/", 800.0, 600.0, 1.0));
    assert_eq!(image.resolved_src, "https://example.test/author.svg");
    assert!(!image.terminal_invalid_content_image());
    assert_eq!((image.image_width, image.image_height), (80, 40));
    assert_eq!((image.image_data_width, image.image_data_height), (80, 40));
    assert!(Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
}

#[test]
fn css_content_source_empty_url_remains_invalid_after_stylesheet_rebasing() {
    let resolved = crate::css::resolve_css_urls(
        "img{content:url('')}div{background-image:image-set(\"\" 1x, url(art.svg) 2x)}",
        "https://example.test/css/theme.css");
    assert!(!resolved.contains("url('https://example.test/css/theme.css')"));
    let document = crate::parse_html(&format!("<style>{resolved}</style><img id=empty src=author.svg>"));
    let node = document.get_node(document.get_element_by_id("empty").unwrap()).unwrap();
    assert_eq!(image_source(node).as_deref(), Some(""));
    assert!(resolved.contains("https://example.test/css/art.svg"));
    assert!(resolved.contains("url('')"));
}

#[test]
fn css_content_feature_queries_agree_with_checked_declarations() {
    for source in [
        "none", "normal", r"n\6f ne", "/* before */ open-quote /* after */",
        r"u\72l(icon.svg)", "url('')", "url(icon.svg) / 'label'",
        "'label' counter(item, decimal)", "attr(title, 'fallback')",
        "'counter label' / attr(title)",
    ] {
        assert!(content_value_for_source(source).is_some(), "producer: {source}");
        assert!(crate::css::supports_declaration_matches("content", source), "query: {source}");
    }
    for source in [
        "url(icon.svg) bogus", "'label' bogus", "attr()", "counter()",
        "counters(item)", "counter(n, decimal, extra)",
        "url(icon.svg), url(other.svg)", "url(icon.svg) / bogus", "'bad\nstring'",
    ] {
        assert!(content_value_for_source(source).is_none(), "producer: {source}");
        assert!(!crate::css::supports_declaration_matches("content", source), "query: {source}");
    }
    let doc = crate::parse_html(r#"<style>
        #test{color:green}
        @supports(content: url(icon.svg) bogus){#test{color:red}}
        @supports(content: u\72l(icon.svg)){#test{background-color:blue}}
    </style><p id=test>checked query</p>"#);
    let node = doc.get_node(doc.get_element_by_id("test").unwrap()).unwrap();
    assert_eq!(node.style.text.color, crate::types::Color::rgb(0, 128, 0));
    assert_eq!(node.style.background.background_color, crate::types::Color::rgb(0, 0, 255));
}
