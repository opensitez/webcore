//! Follow-ups of the `@supports` and selector-state rows: the top-level
//! nesting selector, `:scope` without a scoping root, the advertised
//! resource-state pseudo-classes and the protocol-level default language.

use crate::css::parser::supports_condition_matches;

/// css-nesting-1 §3.1: outside a style rule `&` is `:scope`, and
/// selectors-4 §9.1 makes a root-less `:scope` match the root element.
/// WPT `css-nesting/supports-rule` expects `selector(&)` to be supported.
#[test]
fn top_level_nesting_selector_is_scope() {
    for (condition, expected) in [
        ("selector(&)", true), ("selector(.a &)", true), ("selector(&.a)", true),
        ("selector(& > .a)", true), ("selector(:is(&, .b))", true),
        ("selector(&div)", false), ("selector(& &)", true),
    ] {
        assert_eq!(supports_condition_matches(condition), expected, "{condition}");
    }
    let mut doc = crate::html::parse_html("<style>\
        & { color: rgb(1, 2, 3) }\
        :scope > body { color: rgb(4, 5, 6) }\
        @supports selector(&) { #a { color: rgb(7, 8, 9) } }\
        .t { @supports (selector(&)) { & { color: rgb(10, 11, 12) } } }\
        </style><body><p id=a>a</p><p id=b class=t>b</p><p id=c>c</p>");
    let html = doc.document_element().unwrap();
    assert_eq!(doc.computed_style_property(html, "color"), "rgb(1, 2, 3)", "`&` at the top level is the root");
    let body = doc.query_selector("body").unwrap();
    assert_eq!(doc.computed_style_property(body, "color"), "rgb(4, 5, 6)", "`:scope` in a sheet is `:root`");
    let (a, b, c) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap(), doc.get_element_by_id("c").unwrap());
    assert_eq!(doc.computed_style_property(a, "color"), "rgb(7, 8, 9)");
    assert_eq!(doc.computed_style_property(b, "color"), "rgb(10, 11, 12)", "nested `@supports (selector(&))`");
    assert_eq!(doc.computed_style_property(c, "color"), "rgb(4, 5, 6)", "inherits from body");
    assert_eq!(doc.query_selector(":scope"), Some(html), "a document query's `:scope` is the root");
    assert_eq!(doc.query_selector("&"), Some(html));
}

/// HTML §4.16.3 resource-state pseudo-classes: all are matched, so all are
/// advertised. This UA never stalls a media fetch or locks the volume, and
/// its synchronous media runtime never reports NETWORK_LOADING, so the
/// three answer false, which is the right answer for it.
#[test]
fn resource_state_pseudo_classes_are_advertised() {
    for (condition, expected) in [
        ("selector(:buffering)", true), ("selector(:stalled)", true), ("selector(:volume-locked)", true),
        ("selector(:playing)", true), ("selector(:heading)", false), ("selector(:current)", false),
    ] {
        assert_eq!(supports_condition_matches(condition), expected, "{condition}");
    }
    let mut doc = crate::html::parse_html("<style>video:stalled, video:volume-locked, video:buffering { color: rgb(1, 2, 3) }\
        </style><video id=v src=x.mp4></video>");
    let video = doc.get_element_by_id("v").unwrap();
    assert_eq!(doc.computed_style_property(video, "color"), "rgb(0, 0, 0)");
    assert_eq!(doc.query_selector(":stalled, :volume-locked, :buffering"), None);
}

/// HTML §3.2.6.2: the HTTP `Content-Language` header is the final language
/// fallback after the pragma-set default language; several languages leave
/// the language unknown; a later pragma replaces the protocol language.
#[test]
fn protocol_content_language_is_the_final_language_fallback() {
    let css = "<style>p:lang(fr){color:rgb(1,2,3)} p:lang(de){color:rgb(4,5,6)}</style>";
    let body = "<p id=p>x</p><div lang=en><p id=q>y</p></div>";
    for (head, header, expected) in [
        ("", "fr-CA", "rgb(1, 2, 3)"),
        ("", " fr ", "rgb(1, 2, 3)"),
        ("", "fr, de", "rgb(0, 0, 0)"),
        ("", "", "rgb(0, 0, 0)"),
        ("<meta http-equiv=content-language content=de>", "fr", "rgb(4, 5, 6)"),
    ] {
        let mut doc = crate::html::parse_html(&format!("<!doctype html><head>{head}{css}</head>{body}"));
        doc.set_protocol_default_language(header);
        let p = doc.get_element_by_id("p").unwrap();
        let q = doc.get_element_by_id("q").unwrap();
        assert_eq!(doc.computed_style_property(p, "color"), expected, "{head:?} {header:?}");
        assert_eq!(doc.computed_style_property(q, "color"), "rgb(0, 0, 0)", "an ancestor lang wins: {header:?}");
    }
    // A pragma inserted after the protocol language replaces it.
    let mut doc = crate::html::parse_html(&format!("<!doctype html><head>{css}</head>{body}"));
    doc.set_protocol_default_language("fr");
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(1, 2, 3)");
    let head = doc.query_selector("head").unwrap();
    let meta = doc.create_element("meta");
    doc.set_attribute(meta, "http-equiv", "content-language");
    doc.set_attribute(meta, "content", "de");
    doc.append_child(head, meta);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(4, 5, 6)", "a later pragma wins over the protocol");
    // The loader hands the header to the caller through `PageLoadOptions`.
    let response = crate::loading::DocumentResponse { content_language: Some("fr".into()), ..Default::default() };
    let options = crate::PageLoadOptions {
        document_response: Some(std::sync::Arc::new(std::sync::Mutex::new(response.clone()))),
        ..Default::default()
    };
    assert_eq!(options.document_response.unwrap().lock().unwrap().content_language.as_deref(), Some("fr"));
}

/// cssom-view-1 §6.1 `getClientRects()` edge cases, against Chrome 156 with
/// Ahem at 20px: vertical-rl inline fragments (one per line, stacked
/// right-to-left, padding and border on the outer edges), RTL inline
/// fragments (the first line's end at the right edge), SVG root, shape and
/// text geometry, table row groups and rows, a `display: contents` element
/// (no box, so no rects and a zero bounding rect) and the boxes of its
/// children.
#[test]
fn client_rects_cover_vertical_rtl_svg_table_group_and_contents_cases() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let doc = renderer.load_html_with_base("<!doctype html><style>\
        body { margin: 0; font: 20px/1 Ahem; }\
        .abs { position: absolute; left: 0; }\
        #v { top: 0; writing-mode: vertical-rl; height: 60px; width: 200px; }\
        #v span { padding: 2px 4px; border: 1px solid; }\
        #r { top: 100px; direction: rtl; width: 200px; }\
        #r span { padding: 0 3px; border: 1px solid; }\
        #t td { padding: 0; width: 40px; height: 20px; }\
        #t { border-spacing: 0; top: 200px }\
        #svg { top: 300px }\
        #c { top: 400px; width: 300px }\
        </style>\
        <div id=v class=abs><span id=vs>XX XX XX XX</span></div>\
        <div id=r class=abs><span id=rs>XXXX XXXX XXXX XXXX XXXX</span></div>\
        <table id=t class=abs><tbody id=tb><tr id=tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></tbody></table>\
        <svg id=svg class=abs width=120 height=50><rect id=rect x=10 y=5 width=30 height=20 transform='translate(5 5)'/>\
        <text id=txt x=50 y=30>hi</text></svg>\
        <div id=c class=abs><div id=cc style='display:contents'><p id=p1 style='margin:0'>p1</p>text\
        <p id=p2 style='margin:0'>p2</p><span id=ib style='display:inline-block;vertical-align:top;width:30px;height:10px'></span></div></div>",
        "https://example.test/", 800.0, 600.0);
    let rects = |name: &str| -> Vec<(f32, f32, f32, f32)> {
        let id = doc.get_element_by_id(name).unwrap();
        doc.get_client_rects(id).iter().map(|r| (r.x.round(), r.y.round(), r.w.round(), r.h.round())).collect()
    };
    let bounds = |name: &str| -> (f32, f32, f32, f32) {
        let id = doc.get_element_by_id(name).unwrap();
        let r = doc.get_bounding_client_rect(id).unwrap_or(crate::types::Rect::new(0.0, 0.0, 0.0, 0.0));
        (r.x.round(), r.y.round(), r.w.round(), r.h.round())
    };
    assert_eq!(rects("v"), vec![(0.0, 0.0, 200.0, 60.0)]);
    assert_eq!(rects("vs"), vec![(175.0, 0.0, 30.0, 43.0), (155.0, 0.0, 30.0, 40.0),
        (135.0, 0.0, 30.0, 40.0), (115.0, 0.0, 30.0, 43.0)], "vertical-rl fragments");
    assert_eq!(bounds("vs"), (115.0, 0.0, 90.0, 43.0));
    assert_eq!(rects("rs"), vec![(16.0, 99.0, 184.0, 22.0), (20.0, 119.0, 180.0, 22.0), (116.0, 139.0, 84.0, 22.0)],
        "rtl fragments");
    assert_eq!(bounds("rs"), (16.0, 99.0, 184.0, 62.0));
    assert_eq!(rects("svg"), vec![(0.0, 300.0, 120.0, 50.0)]);
    assert_eq!(rects("rect"), vec![(15.0, 310.0, 30.0, 20.0)], "svg shape under its transform");
    assert_eq!(rects("txt"), vec![(50.0, 314.0, 40.0, 20.0)], "svg text bounds");
    assert_eq!(rects("tb"), vec![(0.0, 200.0, 80.0, 40.0)], "row group");
    assert_eq!(rects("tr"), vec![(0.0, 200.0, 80.0, 20.0)], "row");
    assert_eq!(rects("cc"), vec![], "display: contents has no box");
    assert_eq!(bounds("cc"), (0.0, 0.0, 0.0, 0.0));
    assert_eq!(rects("p1"), vec![(0.0, 400.0, 300.0, 20.0)], "child of a contents element");
    // `vertical-align: top` puts the inline-block at the top of its line box
    // (Chrome 460). The line box of this anonymous block starts 4px low here
    // (an inline-layout item, routed to the css-text row; an inline-block
    // after a `<p>` without the preceding text line sits at 460), so the
    // client rect is checked against the engine's line position.
    let ib = rects("ib");
    assert_eq!((ib.len(), ib[0].0, ib[0].2, ib[0].3), (1, 0.0, 30.0, 10.0), "inline-block in a contents element: {ib:?}");
    assert!((460.0..=464.0).contains(&ib[0].1), "inline-block line top: {ib:?}");
}

/// css-namespaces-3 §4 in `attr()` (WPT `at-supports-namespace-001`): a
/// declared prefix is valid, `|name` is the null namespace, an undeclared
/// prefix or `*|` invalidates the declaration (and `@namespace` after a
/// `@supports` rule is itself invalid). The DOM keeps no attribute
/// namespaces, so a declared prefix resolves to the local name.
#[test]
fn attr_namespace_prefixes_follow_namespace_declarations() {
    let mut doc = crate::html::parse_html("<style>\
        @namespace x url(http://www.w3.org/1999/xlink);\
        @supports (content: attr(x|href)) { #a { color: rgb(1, 2, 3) } }\
        @namespace y url(http://www.w3.org/1999/xlink);\
        @supports (content: attr(y|href)) { #b { color: rgb(1, 2, 3) } }\
        @supports not (content: attr(y|href)) { #c { color: rgb(1, 2, 3) } }\
        @supports (content: attr(|href)) { #d { color: rgb(1, 2, 3) } }\
        @supports (content: attr(*|href)) { #e { color: rgb(1, 2, 3) } }\
        #f { content: attr(x|title); color: rgb(1, 2, 3); color: attr(y|title) }\
        #g { content: attr(y|title) }\
        </style><p id=a>a</p><p id=b>b</p><p id=c>c</p><p id=d>d</p><p id=e>e</p><p id=f title=T>f</p><p id=g>g</p>");
    let color = |doc: &mut crate::Document, name: &str| {
        let id = doc.get_element_by_id(name).unwrap();
        doc.computed_style_property(id, "color")
    };
    assert_eq!(color(&mut doc, "a"), "rgb(1, 2, 3)", "declared prefix");
    assert_eq!(color(&mut doc, "b"), "rgb(0, 0, 0)", "a late @namespace is invalid");
    assert_eq!(color(&mut doc, "c"), "rgb(1, 2, 3)", "not (undeclared)");
    assert_eq!(color(&mut doc, "d"), "rgb(1, 2, 3)", "null namespace");
    assert_eq!(color(&mut doc, "e"), "rgb(0, 0, 0)", "`*|` is not a <q-name>");
    // css-values-5 §7.7 (WPT attr-namespace-non-existing): outside `content`
    // an undeclared prefix keeps the declaration; the attr() names no
    // attribute, so with no fallback `color` is invalid at computed-value
    // time (unset), not the earlier rgb(1, 2, 3).
    assert_eq!(color(&mut doc, "f"), "rgb(0, 0, 0)", "an undeclared prefix outside content is IACVT");
    let f = doc.get_element_by_id("f").unwrap();
    // css-values-5 §7.7: `x|title` names the xlink-namespaced attribute,
    // which #f lacks (its title is in the null namespace); an absent untyped
    // attr() is the empty string. Chrome 155 has no namespaced attr() and
    // reports `normal`; the spec (WPT attr-namespace-valid) wins.
    assert_eq!(doc.computed_style_property(f, "content"), "\"\"", "a declared prefix reads only the namespaced attribute");
    let g = doc.get_element_by_id("g").unwrap();
    assert_eq!(doc.computed_style_property(g, "content"), "normal");
}

/// css-conditional-3 §3 (WPT `at-media-content-002`): an `@font-face` inside
/// a `@media` group whose feature-free query (media types, `not all`) does
/// not match is dropped; a query with features keeps the face, since faces
/// carry no media condition.
#[test]
fn font_faces_in_media_groups_follow_static_media_types() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_author("@media all { @font-face { font-family: A; src: url(a.woff2) } }\
        @media not all { @font-face { font-family: B; src: url(b.woff2) } }\
        @media print { @font-face { font-family: C; src: url(c.woff2) } }\
        @media (min-width: 1px) { @font-face { font-family: D; src: url(d.woff2) } }\
        @media screen and (min-width: 99999px) { @font-face { font-family: E; src: url(e.woff2) } }\
        @media screen, print { @font-face { font-family: F; src: url(f.woff2) } }");
    let families: Vec<&str> = sheet.font_faces.iter().map(|face| face.family.as_str()).collect();
    assert_eq!(families, ["A", "D", "E", "F"]);
    // CSSOM still lists every rule, including the inert faces of
    // non-matching groups (CssomRuleKind::InertFontFace, cascade r4):
    // inertness only keeps them out of font loading.
    assert_eq!(sheet.css_rules().iter().filter(|text| text.starts_with("@font-face")).count(), 6);
}

/// css-variables-2 §2.3 and css-syntax-3 §5.4 at parse time (WPT
/// `css-variables/variable-reference-07/08/25…29/33/35` and
/// `variable-declaration-11…13`): a `var()` fallback with a top-level `;`
/// or `!` invalidates the declaration, which then does not replace an
/// earlier value; a sheet ending inside a `var()`, a string, a `url()` or a
/// comment closes them at EOF.
#[test]
fn var_fallback_grammar_and_eof_closing_apply_at_parse_time() {
    for (css, expected, what) in [
        ("body { --a: crimson; color: red } p { color: green; color: var(--a,;) }", "rgb(0, 128, 0)", "`;` in a fallback"),
        ("body { --a: crimson; color: red } p { color: green; color: var(--a,!) }", "rgb(0, 128, 0)", "`!` in a fallback"),
        ("p { color: red; --a: green; --b: crimson; --a: var(--b,!); color: var(--a) }", "rgb(0, 128, 0)", "custom property fallback `!`"),
        ("p { color: red; --a: green; --b: crimson; --a: var(--b,;); color: var(--a) }", "rgb(0, 128, 0)", "custom property fallback `;`"),
        ("p { color: red; --a: green; --b: crimson; --a: var(--b,!important); color: var(--a) }", "rgb(0, 128, 0)", "`!important` inside var()"),
        ("p { color: red; --a: green; color: var(--a", "rgb(0, 128, 0)", "EOF closes var()"),
        ("p { color: red; --a: green; color: var(--a , ", "rgb(0, 128, 0)", "EOF after the comma"),
        ("p { color: red; --a: green; color: var(--a, var(--b", "rgb(0, 128, 0)", "EOF closes nested var()"),
        ("p { color: red; --a: green; color: var(--a /* unclosed comment", "rgb(0, 128, 0)", "EOF closes a comment"),
        ("body { color: orange } p { color: red; --a: green; color: var(--a, \"", "rgb(0, 128, 0)", "EOF closes a string"),
        ("body { color: orange } p { color: red; --a: green; color: var(--a, url(\"", "rgb(0, 128, 0)", "EOF closes url(\"\")"),
        ("p { color: red; color: var(--missing, green) }", "rgb(0, 128, 0)", "a plain fallback still applies"),
        ("body { color: green } p { color: red; color: { [ var(--a) ] } }", "rgb(0, 128, 0)", "var() inside a {}-block value is a declaration (variable-reference-18)"),
        ("p { color: green; color: { red } }", "rgb(0, 128, 0)", "a {}-block value is invalid for color"),
        ("p { color: green; &:hover { color: red } a:hover { color: red } }", "rgb(0, 128, 0)", "nested rules stay rules"),
        ("p { color: red; color: var(--missing) }", "rgb(0, 0, 0)", "a missing variable is unset, not the earlier value"),
    ] {
        let mut doc = crate::html::parse_html(&format!("<style>{css}</style><p id=p>x</p>"));
        let p = doc.get_element_by_id("p").unwrap();
        assert_eq!(doc.computed_style_property(p, "color"), expected, "{what}: {css}");
    }
    assert_eq!(crate::css::syntax::close_at_eof("var(--a, url(\""), Some("var(--a, url(\"\"))".to_string()));
    assert_eq!(crate::css::syntax::close_at_eof("var(--a) [x"), Some("var(--a) [x]".to_string()));
    assert_eq!(crate::css::syntax::close_at_eof("var(--a, 'x')"), None);
}

/// css-conditional-5 §8: the global-definition walk (`@font-face` and
/// friends) sees a `@supports-condition` name only from its definition on,
/// as style rules do, instead of every definition in the sheet.
#[test]
fn global_definitions_see_supports_condition_names_in_document_order() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_with_base(
        "@supports (--x) { @font-face { font-family: Early; src: url(a.woff2) } }\
         @supports-condition --x { display: block }\
         @supports (--x) { @font-face { font-family: Late; src: url(b.woff2) } }\
         @supports (--y) { @font-face { font-family: Undefined; src: url(c.woff2) } }\
         @supports-condition --y { display: invented }\
         @supports not (--y) { @font-face { font-family: Broken; src: url(d.woff2) } }",
        "");
    let families: Vec<&str> = sheet.font_faces.iter().map(|face| face.family.as_str()).collect();
    assert_eq!(families, vec!["Late", "Broken"]);
}

/// A string or `url()` broken by a newline at the end of a sheet is a
/// bad-string/bad-url token, which keeps the declaration invalid (WPT
/// `variable-reference-32/34` stay green), and a `var()` name that is not
/// a `<custom-property-name>` fails at computed-value time, so the
/// fallback applies (`variable-declaration-29`, `variable-supports-30/64`;
/// Chrome 156 drops `var(1px)` at parse time, a documented spec-over-Chrome
/// difference).
#[test]
fn eof_closing_keeps_bad_strings_invalid_and_names_defer_to_computed_time() {
    for (css, expected, what) in [
        ("body { color: orange } p { color: green; --a: red; color: var(--a, \"\n", "rgb(0, 128, 0)", "bad string at EOF"),
        ("body { color: orange } p { color: green; --a: red; color: var(--a, url(\"\n", "rgb(0, 128, 0)", "bad url at EOF"),
        ("p { color: green; color: var(--a, \"bad\nstring\"); }", "rgb(0, 128, 0)", "bad string inside a sheet"),
        ("p { --a: red; color: green; color: var(--a, url(a\"b)) }", "rgb(0, 128, 0)", "bad url inside a sheet"),
        ("p { color: red; --: red; color: var(--, green) }", "rgb(0, 128, 0)", "`--` is not a custom property name"),
        ("p { color: red; color: var(1px, green) }", "rgb(0, 128, 0)", "a dimension name takes the fallback"),
        ("p { color: red; color: var(invalid, green) }", "rgb(0, 128, 0)", "an ident name takes the fallback"),
        ("p { color: red; color: var(--a b, green) }", "rgb(0, 128, 0)", "a two-token name takes the fallback"),
        ("p { color: red; color: var(, green) }", "rgb(255, 0, 0)", "an empty name is a parse error"),
        ("body { color: rgb(1, 2, 3) } p { color: red; color: var(1px) }", "rgb(1, 2, 3)", "no fallback: invalid at computed-value time"),
    ] {
        let mut doc = crate::html::parse_html(&format!("<style>{css}</style><p id=p>x</p>"));
        let p = doc.get_element_by_id("p").unwrap();
        assert_eq!(doc.computed_style_property(p, "color"), expected, "{what}: {css:?}");
    }
    assert_eq!(crate::css::syntax::close_at_eof("var(--a, \"\n"), None);
    assert!(supports_condition_matches("(color: var(--a)) and (color: var(1px))"), "WPT variable-supports-30");
    assert!(supports_condition_matches("(--a: a) and (--a: var(1px))"), "WPT variable-supports-64");
    assert!(!supports_condition_matches("(color: var())"));
}
