//! css-conditional-5 §8 `@supports-condition` named conditions and the
//! color font technologies `font-tech()` reports.

use crate::css::parser::{supports_condition_matches, NamespaceBindings};
use crate::tests::harness::{find_box, parse};
use crate::types::Color;

fn evaluate(rule: &str) -> Option<(String, bool)> {
    crate::css::parser::supports_condition_unit(rule, &NamespaceBindings::default())
}

#[test]
fn supports_condition_blocks_need_every_item_supported() {
    assert_eq!(evaluate("@supports-condition --u { text-decoration-thickness: 0.2em; text-underline-offset: 0.3em; }"),
        Some(("--u".into(), true)));
    assert_eq!(evaluate("@supports-condition --u { display: flex; display: invented-value }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { invented-property: 1px }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { color: red !important; --x: anything }"), Some(("--u".into(), true)));
    assert_eq!(evaluate("@supports-condition --u { color: red !bogus }"), Some(("--u".into(), false)));
    // Style rules test their selectors and contents; at-rules their name.
    assert_eq!(evaluate("@supports-condition --u { p:hover, a::before { color: red } }"), Some(("--u".into(), true)));
    assert_eq!(evaluate("@supports-condition --u { p:invented-pseudo { } }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { p { display: invented-value } }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { @container (width > 1px) { } }"), Some(("--u".into(), true)));
    assert_eq!(evaluate("@supports-condition --u { @invented-rule { } }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { @supports (display: invented-value) { } }"), Some(("--u".into(), false)));
    assert_eq!(evaluate("@supports-condition --u { /* nothing */ }"), Some(("--u".into(), true)));
    // The prelude is exactly one <extension-name>.
    for invalid in ["@supports-condition u { color: red }", "@supports-condition -- { color: red }",
        "@supports-condition --a --b { color: red }", "@supports-condition { color: red }",
        "@supports-condition --a;", "@supports (--a) { }"] {
        assert_eq!(evaluate(invalid), None, "{invalid}");
    }
}

#[test]
fn supports_condition_names_resolve_in_document_order() {
    let doc = parse(r#"<html><head><style>
        p { color: rgb(1, 1, 1); background-color: rgb(1, 1, 1); border-top-color: rgb(1, 1, 1);
            border-bottom-color: rgb(1, 1, 1); outline-color: rgb(1, 1, 1); }
        @supports (--early) { p { outline-color: rgb(9, 9, 9); } }
        @supports-condition --early { display: grid }
        @supports-condition --thicker-underlines {
            text-decoration-thickness: 0.2em;
            text-underline-offset: 0.3em;
        }
        @supports-condition --broken { display: invented-value }
        @supports-condition --last { display: invented-value }
        @supports-condition --last { display: block }
        @supports (--thicker-underlines) { p { color: rgb(10, 20, 30); } }
        @supports (--broken) or (--undefined) { p { background-color: rgb(99, 99, 99); } }
        @supports (not (--broken)) and (--last) { p { border-top-color: rgb(40, 50, 60); } }
        @media all { @supports (--early) { p { border-bottom-color: rgb(70, 80, 90); } } }
        @supports (--Early) { p { border-bottom-color: rgb(99, 99, 99); } }
    </style></head><body><p>Text</p></body></html>"#);
    let p = find_box(&doc.root, &|b| b.tag == "p").unwrap();
    assert_eq!(p.style.text.color, Color::rgb(10, 20, 30));
    assert_eq!(p.style.background.background_color, Color::rgb(1, 1, 1));
    assert_eq!(p.style.border.border_top_color, Color::rgb(40, 50, 60));
    // Names are case-sensitive dashed idents.
    assert_eq!(p.style.border.border_bottom_color, Color::rgb(70, 80, 90));
    // The block never applies as style, and a use before the definition is false.
    assert_ne!(p.style.box_.display, crate::types::Display::Grid);
    assert_eq!(p.style.border.outline_color, Color::rgb(1, 1, 1));
}

#[test]
fn script_supports_has_no_stylesheet_names() {
    assert!(!supports_condition_matches("(--anything)"));
    assert!(supports_condition_matches("not (--anything)"));
    // `(--a: x)` is still a custom property declaration.
    assert!(supports_condition_matches("(--a: x)"));
}

#[test]
fn font_tech_reports_the_color_formats_the_rasterizer_draws() {
    // swash renders COLRv0 layers and sbix/CBDT bitmaps; COLRv1 and
    // SVG-in-OpenType glyphs are not drawn (WPT at-supports-font-tech-001).
    for tech in ["color-COLRv0", "color-colrv0", "color-sbix", "color-CBDT", "features-opentype", "variations"] {
        assert!(supports_condition_matches(&format!("font-tech({tech})")), "{tech}");
    }
    for tech in ["color-COLRv1", "color-svg", "palettes", "incremental", "features-graphite"] {
        assert!(!supports_condition_matches(&format!("font-tech({tech})")), "{tech}");
    }
    assert!(!supports_condition_matches("font-tech(features-opentype, color-COLRv0)"));
    assert!(!supports_condition_matches("font-tech(features-opentype color-COLRv1)"));
}
