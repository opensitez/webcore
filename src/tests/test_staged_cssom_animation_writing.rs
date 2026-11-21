//! Regressions first staged in `data/wcdoc/gaptests/` (CSSOM; transitions
//! and animations; writing modes and fonts), moved here on 2026-10-27 once the
//! engine passed them. Logical-property cases call `finalize_logical`, which
//! the cascade runs after every declaration is applied.

mod cssom {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::{PseudoElement, Stylesheet, apply_property, parse_declarations, parse_length_checked,
        parse_selector, parse_stylesheet, parse_color, parse_length};
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::layout::LayoutEngine;
    use crate::Document;
    use crate::renderer::Renderer;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    use tiny_skia::Pixmap;
    fn layout(html: &str) -> Document {
        let mut doc = parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.viewport_w = 400.0;
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc
    }
    // Staged, fail-first tests for the CSSOM 1 / CSSOM View 1 gaps recorded in
    // `../gapfindings/cssom.md`. See `README.md` in this directory: nothing here
    // is compiled, and each test asserts the SPEC's answer, not today's.
    //
    // **Where the expected values come from.** Every number and string below was
    // measured, not recalled: Google Chrome 141 headless
    // (`--headless=new --disable-gpu --dump-dom`, throwaway `--user-data-dir`) on
    // a page that prints `getComputedStyle` / `offset*` / `getBoundingClientRect`
    // / `el.style` / `sheet.cssRules[0].cssText` into a `<pre>`. Where the spec
    // fixes the string itself (the declaration-block and rule serializations) the
    // spec text is quoted in the doc comment as well.
    //
    // Split into four sections by destination file — paste each unchanged:
    //   - "→ test_computed_style.rs"  `Renderer::new().load_html(PAGE, 800.0)` +
    //     `get_element_by_id` + `computed_style_property`, matching that file's
    //     `page()`/`el()`/`check()` idiom.
    //   - "→ test_css.rs"  `Renderer::new().load_html(html, w)` +
    //     `get_bounding_client_rect` / `offset_*`, matching
    //     `offset_left_does_not_subtract_a_static_body` (test_css.rs:1994), plus
    //     `crate::css::parse_stylesheet` and
    //     `crate::html::serializer::serialize_rule`, both already used there.
    //   - "→ test_dom_api.rs"  `parse_html` + `get_element_by_id` +
    //     `set_style_property` / `get_style_property` / `get_attribute`, matching
    //     `set_style_property_overwrites` and `remove_style_property`.
    //   - "→ test_scroll.rs"  that file's `layout(html)` helper (`parse_html` +
    //     `LayoutEngine` at 400×300) and `layout.scroll_top`.
    //
    // Rows with no test, and why:
    //   - the five absence rows (`document.styleSheets`/`CSSStyleSheet`,
    //     `matchMedia`/`MediaQueryList`, the `Element` scrolling members,
    //     `clientTop/Left/Width/Height` + `elementFromPoint`, `visualViewport` +
    //     `devicePixelRatio`) and the `CSSStyleDeclaration` `length`/`item()`/
    //     `getPropertyPriority()`/`removeProperty()`-return row: there is no
    //     function to call, so a test would not compile rather than fail.
    //   - the `scroll_into_view` overshoot is folded into the
    //     `getBoundingClientRect` row on purpose: it is the same root cause, and
    //     a test for it would go green the moment the rect is fixed, without
    //     anyone touching `api.rs:2706`.

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_computed_style.rs
    //
    // (that file already has, at the top:
    //    use crate::types::Document;
    //    fn page() -> Document { let mut renderer = crate::Renderer::new();
    //                            renderer.load_html(PAGE, 800.0) }
    //    fn el(d: &Document, id: &str) -> u32 { d.get_element_by_id(id).unwrap() }
    //  — the tests below build their own page, in the same shape.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Property coverage (gapfindings/cssom.md row 1) ──────────────────────────

    /// cssom-1 §7.9: `getComputedStyle()` returns a declaration block holding
    /// "all longhand properties that are supported CSS properties, in
    /// lexicographical order, with the value being the resolved value".
    ///
    /// `resolved_from_cascade` (`src/dom/computed_style.rs:308`) is a closed match
    /// list ending in `_ => return None`, and `computed_style_property` then falls
    /// back to `get_style_property` — the INLINE `style` attribute — so every
    /// property outside that list answers `""` for a value a stylesheet set. Each
    /// one below is already stored in `ComputedStyle` and already parsed by
    /// `property_defs.rs`; only the read-back is missing.
    ///
    /// `float` is on the list deliberately, and does NOT contradict the carve-out
    /// at `computed_style.rs:139`: that comment declines `float` because CSS 2.1
    /// §9.7 computes it to `none` on an absolutely positioned box and the cascade
    /// does not apply that rule. `#a` here is a STATIC box, where the rule is not
    /// in play and Chrome answers `"left"` — a `"float" => match s.box_.float` arm
    /// satisfies this test without deciding the abspos question either way.
    ///
    /// Expected values measured in Chrome 141 headless. Every one of them is `""`
    /// today (measured in a scratch copy of this crate).
    #[test]
    fn every_supported_longhand_is_answerable() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            r#"<style>
                 body { margin: 0 }
                 #a { text-align: center; visibility: hidden; line-height: 20px;
                      letter-spacing: 2px; text-transform: uppercase;
                      white-space: nowrap; direction: rtl; cursor: pointer;
                      border-top-left-radius: 4px; outline-width: 2px;
                      outline-style: solid; outline-color: red;
                      list-style-type: square; vertical-align: middle; float: left }
                 #f { display: flex; flex-direction: column; justify-content: center;
                      align-items: center; row-gap: 5px }
                 #i { flex-grow: 2; order: 3 }
               </style>
               <div id=a>A</div><div id=f><div id=i>I</div></div>"#, 800.0);
        let rows: &[(&str, &str, &str)] = &[
            ("a", "text-align",              "center"),
            ("a", "visibility",              "hidden"),
            ("a", "line-height",             "20px"),
            ("a", "letter-spacing",          "2px"),
            ("a", "text-transform",          "uppercase"),
            ("a", "white-space",             "nowrap"),
            ("a", "direction",               "rtl"),
            ("a", "cursor",                  "pointer"),
            ("a", "border-top-left-radius",  "4px"),
            ("a", "outline-width",           "2px"),
            ("a", "outline-style",           "solid"),
            ("a", "outline-color",           "rgb(255, 0, 0)"),
            ("a", "list-style-type",         "square"),
            ("a", "vertical-align",          "middle"),
            ("a", "float",                   "left"),
            ("f", "flex-direction",          "column"),
            ("f", "justify-content",         "center"),
            ("f", "align-items",             "center"),
            ("f", "row-gap",                 "5px"),
            ("i", "flex-grow",               "2"),
            ("i", "order",                   "3"),
        ];
        for (id, prop, want) in rows {
            let e = d.get_element_by_id(id).unwrap();
            assert_eq!(&d.computed_style_property(e, prop), want,
                "getComputedStyle(#{id}).{prop} should be {want:?}");
        }
    }

    // ── margin/padding are used values (row 4) ──────────────────────────────────

    /// cssom-1 §7.11: every `margin-*` and `padding-*` longhand is in the
    /// resolved-value table's "used value" group — the resolved value is the USED
    /// value, so a percentage has already been resolved against the containing
    /// block and `auto` has already been distributed.
    ///
    /// `resolved_from_cascade` (`src/dom/computed_style.rs:217`-`224`) sends them
    /// through the `len()` closure, which hands a percentage straight back as
    /// `"N%"` and `auto` back as `"auto"`.
    ///
    /// Chrome, measured: `padding-left: 50%` in a 200px parent is `"100px"`,
    /// `margin-left: 25%` is `"50px"`. This crate answers `"50%"` and `"25%"`,
    /// so `parseFloat(getComputedStyle(el).paddingLeft)` reads 50 instead of 100.
    #[test]
    fn padding_and_margin_percentages_resolve_to_used_pixels() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#p{width:200px}\
             #q{padding-left:50%;margin-left:25%;height:10px}</style>\
             <div id=p><div id=q>Q</div></div>", 800.0);
        let q = d.get_element_by_id("q").unwrap();
        assert_eq!(d.computed_style_property(q, "padding-left"), "100px",
            "padding-left: 50% of a 200px containing block is the used 100px");
        assert_eq!(d.computed_style_property(q, "margin-left"), "50px",
            "margin-left: 25% of a 200px containing block is the used 50px");
    }

    // ── Shorthands in getComputedStyle (row 6) ──────────────────────────────────

    /// cssom-1 §7.6.1 `getPropertyValue()`: "If property is a shorthand property
    /// … return the serialization of list", assembled from the longhands it maps
    /// to. `resolved_from_cascade`'s doc comment
    /// (`src/dom/computed_style.rs:146`) says the shorthands are "Not covered, on
    /// purpose", so they reach `_ => return None` and answer the inline style —
    /// `""` for an element that never set one inline.
    ///
    /// Expected values measured in Chrome 141 on a zero-margin `<div>`; each is
    /// `""` here today.
    #[test]
    fn a_shorthand_serializes_from_its_longhands() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#m1{margin:1px 2px 3px 4px;padding:1px 2px}</style>\
             <div id=m>M</div><div id=m1>M1</div>", 800.0);
        let m = d.get_element_by_id("m").unwrap();
        assert_eq!(d.computed_style_property(m, "margin"), "0px");
        assert_eq!(d.computed_style_property(m, "padding"), "0px");
        assert_eq!(d.computed_style_property(m, "overflow"), "visible");
        // …and the four-value collapse, which the all-equal case above cannot
        // catch. Measured in Chrome 141: `margin` is `"1px 2px 3px 4px"` and
        // `padding` is `"1px 2px"` — css-values shortest-form collapsing, not four
        // values every time.
        let m1 = d.get_element_by_id("m1").unwrap();
        assert_eq!(d.computed_style_property(m1, "margin"), "1px 2px 3px 4px");
        assert_eq!(d.computed_style_property(m1, "padding"), "1px 2px");
    }

    // ── z-index (row 16) ────────────────────────────────────────────────────────

    /// cssom-1 §7.11: `z-index` is not in any of the special-case groups, so its
    /// resolved value is the COMPUTED value — and `0` and `auto` are different
    /// computed values (an explicit `0` on a positioned box creates a stacking
    /// context, `auto` does not).
    ///
    /// `ComputedStyle::z_index` is a bare `i32` with no `auto` variant and the
    /// serializer at `src/dom/computed_style.rs:306` maps `0` to `"auto"`, so a
    /// declared `z-index: 0` cannot be read back. Chrome, measured: `"0"`.
    #[test]
    fn z_index_zero_is_not_auto() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>#z{position:relative;z-index:0}</style><div id=z>Z</div>", 800.0);
        let z = d.get_element_by_id("z").unwrap();
        assert_eq!(d.computed_style_property(z, "z-index"), "0",
            "a declared z-index: 0 is not `auto`");
    }

    // ── font-family serialization (rows 12 and 13) ──────────────────────────────

    /// cssom-1 §3: a component value that is not a valid identifier sequence is
    /// serialized as a STRING, so a multi-word family name keeps its quotes.
    /// `apply_font_family` (`src/css/property_defs.rs:526`) joins the split family
    /// list with the quotes stripped and `resolved_from_cascade`
    /// (`src/dom/computed_style.rs:216`) returns that raw string.
    ///
    /// Chrome, measured: `"Helvetica Neue", Arial, sans-serif`. This crate answers
    /// `Helvetica Neue, Arial, sans-serif`, which is not a value that can be
    /// assigned back — the standard `b.style.fontFamily =
    /// getComputedStyle(a).fontFamily` copy produces an invalid declaration.
    #[test]
    fn font_family_keeps_the_quotes_a_multi_word_family_needs() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>#ff{font-family:\"Helvetica Neue\", Arial, sans-serif}</style>\
             <div id=ff>F</div>", 800.0);
        let ff = d.get_element_by_id("ff").unwrap();
        assert_eq!(d.computed_style_property(ff, "font-family"),
            "\"Helvetica Neue\", Arial, sans-serif");
    }

    /// cssom-1 §7.11: `font-family` is not a special case, so its resolved value
    /// is its COMPUTED value — the author's list, with `system-ui` still spelled
    /// `system-ui`. `apply_font_family` (`src/css/property_defs.rs:530`) rewrites
    /// `system-ui`, `-apple-system`, `ui-sans-serif`, `ui-serif` and
    /// `ui-monospace` to a generic at cascade time, so the token is unreadable
    /// afterwards.
    ///
    /// Chrome, measured: `system-ui`. This crate answers `sans-serif`.
    #[test]
    fn system_ui_is_not_rewritten_to_a_generic() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<div id=s style='font-family: system-ui'>S</div>", 800.0);
        let s = d.get_element_by_id("s").unwrap();
        assert_eq!(d.computed_style_property(s, "font-family"), "system-ui");
    }

    // ── transform percentages (row 17) ──────────────────────────────────────────

    /// cssom-1 §7.11 resolves `transform` to the used matrix, and a percentage in
    /// `translate()` resolves against the element's own border box. The comment at
    /// `src/dom/computed_style.rs:288` says the matrix is deliberately composed
    /// against a ZERO rect so the transform-origin terms vanish — which also
    /// zeroes every percentage, as `computed_style.rs:292` then formats.
    ///
    /// Chrome, measured, on a 100px-wide box: `matrix(1, 0, 0, 1, 50, 0)`. This
    /// crate answers `matrix(1, 0, 0, 1, 0, 0)`, so a script reading a transform
    /// back to animate onward from it starts from the wrong offset.
    #[test]
    fn a_percentage_translation_resolves_against_the_border_box() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#t{width:100px;height:50px;\
             transform:translateX(50%)}</style><div id=t>T</div>", 800.0);
        let t = d.get_element_by_id("t").unwrap();
        assert_eq!(d.computed_style_property(t, "transform"),
            "matrix(1, 0, 0, 1, 50, 0)");
    }

    // ── min-width: auto on a flex item (row 19) ─────────────────────────────────

    /// cssom-1 §7.11: `min-width` resolves to its computed value, and css-flexbox-1
    /// §4.5 keeps the initial `auto` as `auto` on a flex item (it is the automatic
    /// minimum size, not zero). Outside a flex container `auto` computes to zero.
    /// cssom-1 cites WPT `getComputedStyle-resolved-min-size-auto.html` for
    /// exactly this.
    ///
    /// `serialize_min` (`src/dom/computed_style.rs:355`) folds both `Auto` and
    /// `None` into `"0px"` unconditionally, so the two cases are indistinguishable.
    /// Chrome, measured: `"auto"` for the flex item, `"0px"` for the plain block —
    /// this crate answers `"0px"` for both, so the plain-block half of this test
    /// passes today and only the flex-item half fails.
    #[test]
    fn min_width_auto_on_a_flex_item_stays_auto() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#f{display:flex}</style>\
             <div id=f><div id=i>I</div></div><div id=m>M</div>", 800.0);
        let i = d.get_element_by_id("i").unwrap();
        let m = d.get_element_by_id("m").unwrap();
        assert_eq!(d.computed_style_property(i, "min-width"), "auto",
            "a flex item keeps the automatic minimum size");
        assert_eq!(d.computed_style_property(i, "min-height"), "auto");
        assert_eq!(d.computed_style_property(m, "min-width"), "0px",
            "and outside a flex container `auto` computes to zero");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_css.rs
    //
    // (that file already has `use crate::css::{parse_stylesheet, ...}` and uses
    //  `crate::html::serializer::serialize_selector` around line 2665; the
    //  geometry tests use `crate::Renderer::new()` + `load_html` +
    //  `get_element_by_id` + `get_bounding_client_rect`, as in
    //  `offset_left_does_not_subtract_a_static_body` at test_css.rs:1994.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── getBoundingClientRect is viewport-relative (row 2) ──────────────────────

    /// cssom-view-1 §6: `getBoundingClientRect()` is defined over
    /// `getClientRects()`, whose rects are relative to the VIEWPORT — scrolling
    /// the page moves them. `Document::get_bounding_client_rect`
    /// (`src/dom/api.rs:2015`) returns `node.layout.border_rect` unchanged, and
    /// its own doc comment says "border box in document coordinates";
    /// `Document::scroll_x`/`scroll_y` are read nowhere in `src/dom/` except by
    /// `scroll_into_view`.
    ///
    /// Relative assertion on purpose — the absolute page position is not the
    /// point. Chrome, measured: a box whose `top` is 233 unscrolled reports 133
    /// after `window.scrollTo(0, 100)`. This crate reports the same number both
    /// times.
    ///
    /// The same root cause makes `scroll_into_view` (`api.rs:2706`) add the
    /// document-relative `rect.y` to the CURRENT offset: from `scroll_y = 100`, a
    /// box at document y 15 scrolls to 115 instead of 15. That is deliberately not
    /// a separate test — it would go green as soon as this one does.
    #[test]
    fn get_bounding_client_rect_is_viewport_relative() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#pad{height:50px}#k{width:20px;height:10px}\
             #tall{height:3000px}</style>\
             <div id=pad></div><div id=k>k</div><div id=tall>t</div>", 800.0);
        let k = d.get_element_by_id("k").unwrap();
        let before = d.get_bounding_client_rect(k).unwrap().y;
        d.scroll_y = 100.0;
        let after = d.get_bounding_client_rect(k).unwrap().y;
        assert!((after - (before - 100.0)).abs() < 0.5,
            "scrolling 100px down moves the client rect 100px up: was {before}, \
             is {after}, expected {}", before - 100.0);
    }

    // ── offset* ignore transforms (row 5) ───────────────────────────────────────

    /// cssom-view-1 §7: `offsetWidth` and `offsetHeight` return the bounding box
    /// of the element's border boxes "ignoring any transforms that apply to the
    /// element and its ancestors" — and so do `offsetTop`/`offsetLeft`.
    ///
    /// `offset_width`/`offset_height` (`src/dom/api.rs:2046`, `:2051`) delegate to
    /// `get_bounding_client_rect`, which composes the transform matrix at
    /// `api.rs:2019`-`2033`. That is correct FOR `getBoundingClientRect` and wrong
    /// here: these four need the raw `layout.border_rect`.
    ///
    /// Chrome, measured, on a 100×50 box with `transform: rotate(45deg)`:
    /// `offsetWidth` 100, `offsetHeight` 50, while `getBoundingClientRect().width`
    /// is 106.066. This crate answers 106.066 for all three.
    #[test]
    fn offset_width_ignores_the_elements_transform() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}#pad{height:20px}#t{width:100px;height:50px;\
             transform:rotate(45deg)}</style>\
             <div id=pad></div><div id=t>T</div>", 800.0);
        let t = d.get_element_by_id("t").unwrap();
        assert!((d.offset_width(t) - 100.0).abs() < 0.5,
            "offsetWidth is the untransformed border box, got {}", d.offset_width(t));
        assert!((d.offset_height(t) - 50.0).abs() < 0.5,
            "offsetHeight is the untransformed border box, got {}", d.offset_height(t));
        // The rect, by contrast, MUST include the transform — cssom-view-1 §6.
        let rect = d.get_bounding_client_rect(t).unwrap();
        assert!(rect.w > 105.0,
            "getBoundingClientRect still applies the transform, got {}", rect.w);
        // `offsetTop` takes the same "ignoring any transforms" clause. `#t`'s
        // untransformed border box starts 20px down (the spacer), while the
        // rotated bounding box starts at 20 + (50 - 106.066) / 2 = -8.03 — which
        // is what `offset_top` answers today, since `offset_origin` returns (0, 0)
        // for a static body and the element's own rect is the transformed one.
        assert!((d.offset_top(t) - 20.0).abs() < 0.5,
            "offsetTop is the untransformed border edge, got {}", d.offset_top(t));
    }

    // ── offsetTop measures from the padding edge (row 9) ────────────────────────

    /// cssom-view-1 §7 `offsetTop`: subtract "the y-coordinate of the top PADDING
    /// edge of the first box associated with the offsetParent" from the element's
    /// top border edge. `offset_origin` (`src/dom/api.rs:2740`) uses
    /// `get_bounding_client_rect(parent)`, which is the parent's BORDER box
    /// origin, so the parent's border width is never subtracted.
    ///
    /// Chrome, measured, on `#par { position: relative; border: 10px; padding: 5px }`
    /// with a child at the top of its content box: `offsetTop` 5, `offsetLeft` 5
    /// (the padding, not the padding plus the border). This crate answers 15 and 15.
    #[test]
    fn offset_top_measures_from_the_offset_parents_padding_edge() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            "<style>body{margin:0}\
             #par{position:relative;border:10px solid red;padding:5px}\
             #kid{width:20px;height:10px}</style>\
             <div id=par><div id=kid>k</div></div>", 800.0);
        let kid = d.get_element_by_id("kid").unwrap();
        assert!((d.offset_top(kid) - 5.0).abs() < 0.5,
            "offsetTop excludes the offsetParent's border, got {}", d.offset_top(kid));
        assert!((d.offset_left(kid) - 5.0).abs() < 0.5,
            "offsetLeft excludes the offsetParent's border, got {}", d.offset_left(kid));
    }

    // ── getClientRects reports one rect per fragment (row 14) ───────────────────

    /// cssom-view-1 §6 `getClientRects()`: a DOMRectList "containing DOMRect
    /// objects in content order, one for each box fragment". `get_client_rects`
    /// (`src/dom/api.rs:2695`) is
    /// `self.get_bounding_client_rect(id).into_iter().collect()` — never more than
    /// one rect, however many lines the inline occupies.
    ///
    /// Chrome, measured, on this markup: 4 rects. The exact count depends on the
    /// font and the line breaker, so the assertion is "more than one" — the gap is
    /// that a wrapped inline can never report more than a single rectangle, which
    /// covers space between the lines that the inline does not occupy.
    #[test]
    fn get_client_rects_reports_one_rect_per_line_box() {
        let mut r = crate::Renderer::new();
        let d = r.load_html(
            "<style>body{margin:0;font-family:Menlo;font-size:16px}#w{width:60px}\
             </style><div id=w><span id=s>aaaa bbbb cccc dddd</span></div>", 800.0);
        let s = d.get_element_by_id("s").unwrap();
        let rects = d.get_client_rects(s);
        assert!(rects.len() > 1,
            "an inline wrapped over several lines reports one rect per line, got {}",
            rects.len());
    }

    // ── CSSRule.cssText (row 15) ────────────────────────────────────────────────

    /// cssom-1 §7.4 "serialize a CSS rule", `CSSStyleRule` branch, verbatim: the
    /// selector, then `" {"` ("a single SPACE (U+0020), followed by LEFT CURLY
    /// BRACKET"), then "a single SPACE", then the declaration block, then `" }"`.
    /// §7.6's "serialize a CSS declaration block" returns "list joined with
    /// `" "`", each declaration ending in `";"`, with the note that the
    /// serialization "does not include any surrounding whitespace".
    ///
    /// `serialize_rule` (`src/html/serializer.rs:517`) writes
    /// `"{sel} {{\n{decls}}}\n"` with every declaration on its own two-space
    /// indented line and a trailing newline.
    ///
    /// Chrome, measured, on this same rule: `"p { font-size: 12px; text-align:
    /// left; color: red !important; }"` — note that the `!important` declaration
    /// moving to the end is NOT part of this gap, Chrome reorders it the same way
    /// `serializer.rs:513` does.
    #[test]
    fn a_style_rule_serializes_as_the_cssom_one_line_form() {
        let rules = crate::css::parse_stylesheet(
            "p { font-size: 12px; color: red !important; text-align: left; }").unwrap();
        assert_eq!(crate::html::serializer::serialize_rule(&rules[0]),
            "p { font-size: 12px; text-align: left; color: red !important; }");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_dom_api.rs
    //
    // (that file already has `use crate::html::parse_html;` and reaches the inline
    //  style through `set_style_property` / `get_style_property` /
    //  `remove_style_property`, as in `set_style_property_overwrites` and
    //  `remove_style_property`.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── The serialized declaration block (row 11) ───────────────────────────────

    /// cssom-1 §7.6 "serialize a CSS declaration" ends every declaration with
    /// `";"` — step 6, verbatim: 'Append ";" (U+003B) to s' — and "serialize a CSS
    /// declaration block" joins the list with a single space. "Update style
    /// attribute for" then writes exactly that string into the `style` attribute,
    /// so the trailing semicolon is on the attribute too.
    ///
    /// `set_style_property` (`src/dom/api.rs:1972`) rebuilds the attribute with
    /// `.join("; ")` and stops, so the last declaration has no semicolon.
    ///
    /// Chrome, measured: `el.style.setProperty('color','red')` leaves
    /// `getAttribute('style')` as `"color: red;"`. This crate leaves `"color: red"`.
    /// The assertion goes through `set_style_property` on purpose — a hand-authored
    /// attribute is never rewritten, in this crate or in a browser.
    #[test]
    fn set_property_writes_a_serialized_declaration_block() {
        let mut doc = parse_html("<div id=a></div>");
        let a = doc.get_element_by_id("a").unwrap();
        doc.set_style_property(a, "color", "red");
        assert_eq!(doc.get_attribute(a, "style").as_deref(), Some("color: red;"));
        doc.set_style_property(a, "font-size", "10px");
        assert_eq!(doc.get_attribute(a, "style").as_deref(),
            Some("color: red; font-size: 10px;"));
    }

    // ── A `;` inside a url() is not a separator (row 3) ─────────────────────────

    /// cssom-1 §7.6 parses a declaration block with the CSS tokenizer (css-syntax-3
    /// "consume a list of declarations"), where a SEMICOLON inside a url-token or
    /// a string is part of that token, not a declaration separator.
    /// `parse_inline_style` (`src/dom/api.rs:2197`) is `style.split(';')`, and the
    /// same split is duplicated in `upsert_style_attr_prop`
    /// (`src/dom/mod.rs:346`).
    ///
    /// This is the worst case in the file because the damage is WRITTEN BACK:
    /// `set_style_property` re-serializes from the same broken parse
    /// (`api.rs:1972`), so one unrelated `el.style.text.color = …` overwrites the
    /// attribute with the truncation.
    ///
    /// Chrome, measured: `getPropertyValue('background-image')` is
    /// `url("data:image/svg+xml;base64,AAAA")` before and after the colour change,
    /// and the attribute keeps the whole data URI. This crate answers
    /// `url(data:image/svg+xml` and then writes
    /// `background-image: url(data:image/svg+xml; color: blue` into the attribute.
    #[test]
    fn a_semicolon_inside_a_url_is_not_a_declaration_separator() {
        let mut doc = parse_html(
            "<div id=c style=\"background-image: url(data:image/svg+xml;base64,AAAA); \
             color: red\"></div>");
        let c = doc.get_element_by_id("c").unwrap();
        assert_eq!(doc.get_style_property(c, "background-image").as_deref(),
            Some("url(data:image/svg+xml;base64,AAAA)"),
            "a `;` inside url() does not end the declaration");
        // …and setting an unrelated property must not destroy it.
        doc.set_style_property(c, "color", "blue");
        let attr = doc.get_attribute(c, "style").unwrap_or_default();
        assert!(attr.contains("base64,AAAA"),
            "re-serializing the block keeps the data URI intact, got {attr:?}");
        assert_eq!(doc.get_style_property(c, "color").as_deref(), Some("blue"));
    }

    // ── setProperty expands a shorthand (row 7) ─────────────────────────────────

    /// cssom-1 §7.6.1 `setProperty()` step 8: "If property is a shorthand
    /// property, then for each longhand property longhand that property maps to,
    /// in canonical order … set the CSS declaration longhand with the appropriate
    /// value(s)". The declarations a block holds are longhands; the shorthand is
    /// re-assembled only when the block is serialized.
    ///
    /// `set_style_property` (`src/dom/api.rs:1967`) pushes the shorthand's own
    /// name and text as one entry, so no longhand declaration ever exists.
    ///
    /// Chrome, measured: after `el.style.setProperty('margin','10px')`,
    /// `getPropertyValue('margin-top')` is `"10px"` and `el.style.length` is 4.
    /// This crate answers `None`. The consequence beyond the read is that
    /// `removeProperty('margin-top')` after a shorthand is a silent no-op.
    #[test]
    fn setting_a_shorthand_sets_its_longhands() {
        let mut doc = parse_html("<div id=a></div>");
        let a = doc.get_element_by_id("a").unwrap();
        doc.set_style_property(a, "margin", "10px");
        for side in ["margin-top", "margin-right", "margin-bottom", "margin-left"] {
            assert_eq!(doc.get_style_property(a, side).as_deref(), Some("10px"),
                "the `margin` shorthand sets {side}");
        }
        // Removing one longhand leaves the other three — impossible if the block
        // stores the shorthand as a single opaque declaration.
        doc.remove_style_property(a, "margin-top");
        assert_eq!(doc.get_style_property(a, "margin-top"), None);
        assert_eq!(doc.get_style_property(a, "margin-left").as_deref(), Some("10px"));
    }

    // ── getPropertyValue excludes !important (row 10) ───────────────────────────

    /// cssom-1 §7.6.1: `getPropertyValue()` returns "serialize a CSS value of that
    /// declaration" — the value alone. The important flag is reported separately
    /// by `getPropertyPriority()`, whose example in the spec is
    /// `background-color:lime !IMPORTANT` returning the string `"important"`.
    ///
    /// `parse_inline_style` (`src/dom/api.rs:2203`) keeps everything after the
    /// colon, `!important` included.
    ///
    /// Chrome, measured, on `style="color: red !important"`:
    /// `getPropertyValue('color')` is `"red"` and `getPropertyPriority('color')` is
    /// `"important"`. This crate answers `"red !important"` — a string that fails
    /// `parseFloat`, fails an equality test against `"red"`, and is not a value
    /// that can be assigned back. (`getPropertyPriority` does not exist at all;
    /// that half of the row has nothing to assert against.)
    #[test]
    fn get_property_value_excludes_the_important_flag() {
        let doc = parse_html(
            "<div id=b style=\"color: red !important; font-size: 10px\"></div>");
        let b = doc.get_element_by_id("b").unwrap();
        assert_eq!(doc.get_style_property(b, "color").as_deref(), Some("red"));
        assert_eq!(doc.get_style_property(b, "font-size").as_deref(), Some("10px"));
    }

    // ── setProperty rejects an unsupported property (row 18) ────────────────────

    /// cssom-1 §7.6.1 `setProperty()` step 2.2, verbatim: "If property is not a
    /// case-sensitive match for a supported CSS property, then return." Nothing is
    /// written and the declaration block is untouched.
    ///
    /// `set_style_property` (`src/dom/api.rs:1965`) has no such check and appends
    /// whatever name it is handed.
    ///
    /// Chrome, measured: after `el.style.setProperty('colour','red')` the `style`
    /// attribute is unchanged. This crate appends `colour: red`, and every later
    /// `setProperty` round-trips the typo back out.
    #[test]
    fn set_property_ignores_an_unsupported_property_name() {
        let mut doc = parse_html("<div id=a></div>");
        let a = doc.get_element_by_id("a").unwrap();
        doc.set_style_property(a, "color", "red");
        let before = doc.get_attribute(a, "style").unwrap_or_default();
        doc.set_style_property(a, "colour", "red");
        assert_eq!(doc.get_attribute(a, "style").unwrap_or_default(), before,
            "an unsupported property name leaves the declaration block untouched");
        assert_eq!(doc.get_style_property(a, "colour"), None);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_scroll.rs
    //
    // (that file already has:
    //    fn layout(html: &str) -> Document { let mut doc = parse_html(html);
    //        let mut engine = LayoutEngine::new(); engine.viewport_w = 400.0;
    //        engine.viewport_h = 300.0; engine.layout(&mut doc, 400.0); doc }
    //  — reused below, with `let mut` because `scroll_into_view` takes `&mut`.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── scrollIntoView walks the scroll containers (row 8) ──────────────────────

    /// cssom-view-1 §6 "scroll an element into view": for each ancestor scrolling
    /// box, in inside-out order, scroll THAT box so the target's bounding border
    /// box reaches the alignment point — the viewport is only the last one.
    ///
    /// `scroll_into_view` (`src/dom/api.rs:2702`) writes `Document::scroll_y` and
    /// nothing else; the `layout.scroll_top` of an `overflow: scroll` ancestor
    /// (`src/types/layout_box.rs:37`, written by the wheel handler) is never
    /// touched.
    ///
    /// Chrome, measured, on this markup: `sbox.scrollTop` becomes 368 and the
    /// element is visible inside the box. This crate leaves `scroll_top` at 0 and
    /// moves the document instead — on a full-height app shell, where the document
    /// cannot scroll, that is a no-op the user sees as a dead "jump to" button.
    #[test]
    fn scroll_into_view_scrolls_the_nearest_scrollable_ancestor() {
        let mut doc = layout(
            "<html><head><style>\
               body { margin: 0 }\
               #sbox { overflow: scroll; width: 100px; height: 50px }\
               #deep { margin-top: 400px; height: 10px }\
             </style></head><body>\
               <div id=\"sbox\"><div id=\"deep\">d</div></div>\
             </body></html>");
        let deep = doc.get_element_by_id("deep").unwrap();
        let sbox = doc.get_element_by_id("sbox").unwrap();
        doc.scroll_into_view(deep);
        let scrolled = doc.get_node(sbox).map(|n| n.layout.scroll_top).unwrap_or(0.0);
        assert!(scrolled > 0.0,
            "scrollIntoView scrolls the nearest scrolling ancestor, not just the \
             document (box scroll_top = {scrolled}, document scroll_y = {})",
            doc.scroll_y);
    }
}

mod transitions_animations {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::{PseudoElement, Stylesheet, apply_property, parse_declarations, parse_length_checked,
        parse_selector, parse_stylesheet, parse_color, parse_length};
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::layout::LayoutEngine;
    use crate::Document;
    use crate::renderer::Renderer;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    use tiny_skia::Pixmap;
    use crate::css::properties::{PropertyId, is_inherited, is_shorthand, resolve};
    use crate::css::{extract_keyframes, parse_animation_shorthand, parse_easing, parse_transition_shorthand};
    use std::time::{Duration, Instant};
    use std::sync::{Arc, Mutex};
    fn doc_with_animation(anim_css: &str) -> Document {
        let html = format!(
            r#"<html><head><style>
                @keyframes spin {{ from {{ transform: rotate(0deg); }} to {{ transform: rotate(360deg); }} }}
                @keyframes fade {{ from {{ opacity: 0; }} to {{ opacity: 1; }} }}
                .box {{ {} }}
            </style></head><body><div class="box">hi</div></body></html>"#,
            anim_css
        );
        let mut doc = parse_html(&html);
        LayoutEngine::new().layout(&mut doc, 800.0);
        doc
    }
    // Staged, fail-first tests for the gaps recorded in
    // `../gapfindings/transitions_animations.md` (CSS Transitions 1, CSS
    // Animations 1, CSS Easing 1/2, css-values-4 §12).
    // See `README.md` in this directory: nothing here is compiled.
    //
    // Split into three sections by destination file — paste each unchanged:
    //   - "→ test_animation.rs"    the bulk. That file already has, at the top:
    //         use std::time::{Duration, Instant};
    //         use crate::css::{parse_easing, parse_animation_shorthand,
    //                          parse_transition_shorthand, extract_keyframes, Stylesheet};
    //         use crate::types::*;
    //         use crate::layout::LayoutEngine;
    //         use crate::html::parse_html;
    //         use super::harness::*;
    //     — every test below reuses those, plus the file's own
    //     `doc_with_animation` helper where noted, matching the conventions of
    //     `tick_animations_produces_overrides` / `transition_interpolates_between_values`.
    //   - "→ test_animation.rs (needs two extra `use` lines)" — the event test;
    //     the two lines it needs are stated in its doc comment.
    //   - "→ test_property_id.rs" uses `crate::css::properties::{PropertyId, resolve}`,
    //     matching that file's `resolve("display") == PropertyId::Display` style.
    //
    // Every expectation below is derived from the spec text quoted in the doc
    // comment, or from running the engine's own parser/interpolator functions
    // (extracted verbatim into a standalone binary — the crate itself could not be
    // built during the audit, the machine's disk was full). Where a number came
    // from that run it is labelled "measured".

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_animation.rs
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Row 1: comma-in-function shreds the shorthand ───────────────────────────

    /// css-transitions-1 §2.5 / css-animations-1 §4.9: the `transition` and
    /// `animation` shorthands are `<single-transition>#` / `<single-animation>#`,
    /// and css-syntax-3 §5.4.9 splits such a list only on commas **outside** a
    /// function block. `parse_transition_shorthand` (`css/animation.rs:93`) and
    /// `parse_animation_shorthand` (`css/animation.rs:46`) call `s.split(',')` on
    /// the raw string before any paren tracking, so the commas inside
    /// `cubic-bezier()` split the declaration.
    ///
    /// Measured against the current parser: the transition case yields FOUR
    /// transitions (`transform`, `"0"`, `"0.2"`, `"1)"`) and the easing silently
    /// degrades to `EasingFn::Ease` — the truncated `cubic-bezier(0.4` fails
    /// `strip_suffix(')')`, `parts.len() == 4` is false, and `css/animation.rs:28`
    /// returns `Ease`. The animation case yields TWO animations and `infinite`
    /// attaches to the junk one, so the real animation runs a single iteration.
    ///
    /// Expected values are read straight off the declaration; no browser needed.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn a_function_with_commas_does_not_split_the_shorthand() {
        let trs = parse_transition_shorthand("transform 0.3s cubic-bezier(0.4, 0, 0.2, 1)");
        assert_eq!(trs.len(), 1,
            "`transition: transform .3s cubic-bezier(.4,0,.2,1)` is ONE transition, got {}: {:?}",
            trs.len(), trs.iter().map(|t| t.property.clone()).collect::<Vec<_>>());
        assert_eq!(trs[0].property, "transform");
        assert!((trs[0].duration_ms - 300.0).abs() < 1.0, "duration should be 300ms, got {}", trs[0].duration_ms);
        assert_eq!(trs[0].timing_fn, EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0),
            "the cubic-bezier control points must survive the shorthand, got {:?}", trs[0].timing_fn);

        let anims = parse_animation_shorthand("spin 1s cubic-bezier(0.4, 0, 0.2, 1) infinite");
        assert_eq!(anims.len(), 1,
            "`animation: spin 1s cubic-bezier(...) infinite` is ONE animation, got {}: {:?}",
            anims.len(), anims.iter().map(|a| a.name.clone()).collect::<Vec<_>>());
        assert_eq!(anims[0].name, "spin");
        assert_eq!(anims[0].timing_fn, EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0));
        assert!(anims[0].iteration_count.is_infinite(),
            "`infinite` belongs to the one animation, got iteration_count {}", anims[0].iteration_count);

        // `steps()` has the same shape: the truncated `steps(4` parses its count as
        // `None` and `unwrap_or(1)` turns it into step-end (measured).
        let st = parse_transition_shorthand("opacity 1s steps(4, jump-end)");
        assert_eq!(st.len(), 1, "`steps(4, jump-end)` is one transition, got {}", st.len());
        assert_eq!(st[0].timing_fn, EasingFn::Steps(4, StepPosition::JumpEnd),
            "the step count must survive the shorthand, got {:?}", st[0].timing_fn);
    }

    // ── Row 2: the transitionable set is six hardcoded properties ───────────────

    /// css-transitions-1 §3: a pair of values is *transitionable* when its
    /// animation type is "neither not animatable nor discrete" — which covers most
    /// of CSS. `extract_transitionable_style` (`types/animation_helpers.rs:56`)
    /// builds the whole change-detection map from six hardcoded keys, and
    /// `sync_transitions` (`types/animation_runtime.rs:108`) `continue`s on any
    /// property with no key, so `transition: width 1s` never starts.
    ///
    /// This asserts the map, because the map *is* the gate — `transition: all`
    /// (`types/animation_runtime.rs:101`) enumerates exactly its keys. If the fix
    /// replaces the map with per-property dispatch, re-express the same list
    /// against `Document::sync_transitions`.
    ///
    /// The property list below is every one used by the CSS Transitions test suite
    /// examples in css-transitions-1 §1 (`left`, `background-color`) plus the
    /// non-discrete longhands a real page transitions; none of them has a discrete
    /// animation type, so all are transitionable per §3.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn the_transitionable_property_set_is_not_six_properties() {
        let mut s = ComputedStyle::default();
        for (p, v) in [
            ("width", "300px"), ("height", "40px"),
            ("margin-left", "8px"), ("padding-top", "4px"),
            ("top", "10px"), ("left", "20px"),
            ("border-radius", "6px"), ("border-left-color", "red"),
            ("box-shadow", "0 2px 4px rgba(0,0,0,0.4)"),
            ("letter-spacing", "1px"), ("line-height", "24px"),
        ] {
            crate::css::apply_property(&mut s, p, v);
        }
        let m = crate::types::animation_helpers::extract_transitionable_style_for(&s, |_| true);
        for p in ["width", "height", "margin-left", "padding-top", "top", "left",
                  "border-radius", "box-shadow", "letter-spacing", "line-height"] {
            assert!(m.contains_key(p),
                "css-transitions-1 §3: `{}` is transitionable, but it has no entry in the \
                 change-detection map, so `transition: {} 1s` is a silent no-op. \
                 Map currently holds: {:?}", p, p, {
                    let mut k: Vec<&String> = m.keys().collect(); k.sort(); k });
        }
        // The four border sides are four independent longhands (css-backgrounds-3
        // §4.2); collapsing them into one `border-color` key sourced from
        // `border_top_color` means `transition: border-left-color 1s` matches
        // nothing at all.
        for p in ["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"] {
            assert!(m.contains_key(p),
                "`{}` is its own longhand and must have its own entry, not be folded into \
                 a single `border-color` key", p);
        }
    }

    // ── Row 3: the longhands ignore their comma lists ───────────────────────────

    /// css-transitions-1 §2 ("the rules on matching lists") and css-animations-1
    /// §4: each `transition-*` / `animation-*` longhand takes a comma-separated
    /// list, the `transition-property` list fixes the count, and a shorter list is
    /// repeated until it is long enough. `ensure_transition`
    /// (`css/property_defs.rs:1780`) creates exactly one entry and each setter
    /// writes the whole raw string into every entry
    /// (`css/property_defs.rs:1789`-`1803`, `1819`-`1850`), so the list commas end
    /// up inside a single `property` string and `parse_time_ms` fails on the
    /// duration list and falls back to `0.0`.
    ///
    /// The 4-property / 2-duration expectation (2s, 1s, 2s, 1s) is the worked
    /// example given verbatim in css-transitions-1 §1.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn transition_longhands_take_a_comma_separated_list() {
        let mut s = ComputedStyle::default();
        crate::css::apply_property(&mut s, "transition-property", "opacity, transform");
        crate::css::apply_property(&mut s, "transition-duration", "200ms, 500ms");
        crate::css::apply_property(&mut s, "transition-delay", "0s, 100ms");
        let trs = &s.rare().transitions;
        assert_eq!(trs.len(), 2, "two properties means two transitions, got {}: {:?}",
            trs.len(), trs.iter().map(|t| t.property.clone()).collect::<Vec<_>>());
        assert_eq!(trs[0].property, "opacity");
        assert_eq!(trs[1].property, "transform");
        assert!((trs[0].duration_ms - 200.0).abs() < 1.0, "first duration 200ms, got {}", trs[0].duration_ms);
        assert!((trs[1].duration_ms - 500.0).abs() < 1.0, "second duration 500ms, got {}", trs[1].duration_ms);
        assert!((trs[1].delay_ms - 100.0).abs() < 1.0, "second delay 100ms, got {}", trs[1].delay_ms);

        // css-transitions-1 §1, worked example: a 4-long property list with a
        // 2-long duration list repeats the durations → 2s, 1s, 2s, 1s.
        let mut s2 = ComputedStyle::default();
        crate::css::apply_property(&mut s2, "transition-property", "opacity, left, top, width");
        crate::css::apply_property(&mut s2, "transition-duration", "2s, 1s");
        let t2 = &s2.rare().transitions;
        assert_eq!(t2.len(), 4, "the property list fixes the count at 4, got {}", t2.len());
        for (i, want) in [2000.0f32, 1000.0, 2000.0, 1000.0].iter().enumerate() {
            assert!((t2[i].duration_ms - want).abs() < 1.0,
                "duration[{}] should repeat to {}ms, got {}", i, want, t2[i].duration_ms);
        }

        // Same rule for animations (css-animations-1 §4).
        let mut s3 = ComputedStyle::default();
        crate::css::apply_property(&mut s3, "animation-name", "fade, slide");
        crate::css::apply_property(&mut s3, "animation-duration", "1s, 2s");
        let a = &s3.rare().animations;
        assert_eq!(a.len(), 2, "two names means two animations, got {}", a.len());
        assert_eq!(a[0].name, "fade");
        assert_eq!(a[1].name, "slide");
        assert!((a[1].duration_ms - 2000.0).abs() < 1.0, "second duration 2s, got {}", a[1].duration_ms);
    }

    // ── Row 4: no transition/animation events are ever fired ────────────────────

    /// css-transitions-1 §6 and css-animations-1 §5 require a `TransitionEvent` /
    /// `AnimationEvent` to be dispatched at each of `transitionend`,
    /// `animationstart`, `animationiteration` and `animationend`. The types are
    /// already listenable (`src/dom/events.rs:159` gives them bubbles/cancelable),
    /// but `tick_animations` drops a finished `TransitionState`
    /// (`types/animation_runtime.rs:251`) and a finished `AnimState`
    /// (`types/animation_runtime.rs:213`) with no dispatch, and no site in `src/`
    /// ever constructs one.
    ///
    /// The clock is advanced explicitly, so nothing here is wall-clock dependent.
    /// Destination: `src/tests/test_animation.rs`. It needs two more `use` lines
    /// at the top of that file (they do not clash with anything already there):
    ///     use std::sync::{Arc, Mutex};
    ///     use crate::dom::events::ListenerOptions;
    #[test]
    fn a_finished_transition_fires_transitionend() {
        let mut doc = parse_html(r#"<html><body><div id="b">hi</div></body></html>"#);
        let id = doc.get_element_by_id("b").expect("div#b");

        let fired: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let f = fired.clone();
        doc.add_event_listener(id, "transitionend",
            Box::new(move |_e, _d: &mut crate::Document| {
                f.lock().unwrap().push("transitionend".to_string());
            }),
            crate::dom::events::ListenerOptions::capture(false));

        let start = Instant::now();
        doc.transition_states.insert(id, vec![TransitionState {
            property:    "opacity".to_string(),
            from_value:  "0".to_string(),
            to_value:    "1".to_string(),
            start_time:  start,
            duration_ms: 100.0,
            delay_ms:    0.0,
            timing_fn:   EasingFn::Linear,
            reversing_adjusted_start_value: "0".to_string(),
            reversing_shortening_factor: 1.0,
            allow_discrete: false,
            start_event_fired: false, sampled_to_value: None, custom: None,
        }]);

        // Mid-flight: no completion event yet.
        doc.tick_animations(start + Duration::from_millis(50));
        assert!(fired.lock().unwrap().is_empty(),
            "transitionend must not fire before the transition's end time");

        // Past the end time: exactly one transitionend.
        doc.tick_animations(start + Duration::from_millis(150));
        assert_eq!(fired.lock().unwrap().len(), 1,
            "css-transitions-1 §6: a completed transition fires exactly one \
             `transitionend` on its element; got {} events",
            fired.lock().unwrap().len());
    }

    /// css-animations-1 §3: "If a `0%` or `from` keyframe is not specified, then
    /// the user agent constructs a `0%` keyframe using the computed values of the
    /// properties being animated" (and likewise for `100%`/`to`).
    /// `interpolate_keyframe_stops` has no access to the element's computed style:
    /// with a single stop it returns that stop's properties for every `t`
    /// (`types/animation_helpers.rs:72`), so `@keyframes { to { opacity: 0 } }`
    /// yields `opacity: 0` at t=0 (measured) and the element vanishes on the first
    /// frame instead of fading out over the animation.
    ///
    /// Mirrors `layout_applies_animation_override_to_style` in the destination
    /// file: a 10s animation is sampled immediately after layout, i.e. at t≈0.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn a_missing_from_keyframe_is_taken_from_the_computed_value() {
        let html = r#"<html><head><style>
            @keyframes fade-out { to { opacity: 0; } }
            .box { opacity: 1; animation: fade-out 10s linear; }
        </style></head><body><div class="box">hi</div></body></html>"#;

        let mut doc = parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);

        let b = find_box(&doc.root, &|b: &WebCore| b.tag == "div").expect("div");
        assert!(b.style.effects.opacity > 0.9,
            "css-animations-1 §3: with no `from`/`0%` keyframe the 0% keyframe is built \
             from the computed value (opacity: 1), so at t≈0 opacity is ~1, not the \
             `to` keyframe's 0; got {}", b.style.effects.opacity);
    }

    // ── Row 6: a property only in the later stop is dropped ─────────────────────

    /// css-animations-1 §3: "it is as if a set of keyframes is constructed for each
    /// property that is present in any of the keyframes, and an animation is run
    /// independently for each property." `interpolate_keyframe_stops` iterates
    /// `from.properties` only (`types/animation_helpers.rs:94`), so a property
    /// declared in the later stop but not the earlier one is never emitted.
    ///
    /// Measured: for the keyframes below the result at t=0.75 is `[("top", …)]`
    /// alone — `left` disappears for the entire second half.
    /// Per-property keyframe lists here: `left` is {0%: 0px, 100%: 100px}, so at
    /// t=0.75 `left` is 75px; `top` is {50%: 10px} only, so it stays 10px.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn a_property_missing_from_the_earlier_keyframe_still_animates() {
        let kf = extract_keyframes(
            "@keyframes k { 0% { left: 0px } 50% { top: 10px } 100% { left: 100px } }");
        let stops = kf.get("k").expect("@keyframes k");

        let props = interpolate_keyframe_stops(stops, 0.75);
        let left = props.iter().find(|(k, _)| k == "left").map(|(_, v)| v.clone());
        assert!(left.is_some(),
            "css-animations-1 §3: `left` is animated independently over {{0%: 0px, 100%: 100px}}, \
             so it must still be produced at t=0.75; got {:?}", props);
        let px: f32 = left.as_deref().unwrap_or("")
            .trim_end_matches("px").parse().unwrap_or(f32::NAN);
        assert!((px - 75.0).abs() < 1.0,
            "`left` at t=0.75 interpolates 0px→100px to 75px, got {:?}", left);
    }

    // ── Row 7: same-offset keyframe blocks are not cascaded together ────────────

    /// css-animations-1 §3: "The rules within the `@keyframes` rule then cascade;
    /// the properties of a keyframe may thus derive from more than one
    /// `@keyframes` rule with the same selector value." The spec gives this exact
    /// pair of `50%` blocks as its worked example and states the equivalent single
    /// rule is `50% { margin-left: 110px; opacity: 0.9 }`.
    /// `parse_keyframe_stops` pushes one `KeyframeStop` per block and only sorts
    /// (`css/keyframes.rs:114`), so two stops sit at offset 0.5 and the later one —
    /// which declares only `opacity` — becomes the segment start, losing
    /// `margin-left` from 50% onward (measured: t=0.75 yields `[("opacity", …)]`).
    ///
    /// Expected 155px = lerp(110px, 200px, 0.5), the merged 50% → 100% segment.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn keyframe_blocks_with_the_same_selector_cascade_together() {
        let kf = extract_keyframes(r#"
            @keyframes slide-right {
              from { margin-left: 0px; }
              50%  { margin-left: 110px; opacity: 1; }
              50%  { opacity: 0.9; }
              to   { margin-left: 200px; }
            }
        "#);
        let stops = kf.get("slide-right").expect("@keyframes slide-right");
        assert_eq!(stops.len(), 3,
            "the two 50% blocks cascade into one keyframe, so there are 3 stops (0, 0.5, 1), got {}",
            stops.len());

        let props = interpolate_keyframe_stops(stops, 0.75);
        let ml = props.iter().find(|(k, _)| k == "margin-left").map(|(_, v)| v.clone());
        assert!(ml.is_some(),
            "the merged 50% keyframe keeps `margin-left: 110px`, so it must still be \
             produced at t=0.75; got {:?}", props);
        let px: f32 = ml.as_deref().unwrap_or("").trim_end_matches("px").parse().unwrap_or(f32::NAN);
        assert!((px - 155.0).abs() < 1.0,
            "`margin-left` at t=0.75 interpolates 110px→200px to 155px, got {:?}", ml);

        let op = props.iter().find(|(k, _)| k == "opacity").map(|(_, v)| v.clone());
        assert_eq!(op.as_deref().and_then(|v| v.parse::<f32>().ok()).map(|v| (v * 100.0).round()),
            Some(90.0),
            "the later 50% block wins for `opacity`, giving 0.9; got {:?}", op);
    }

    // ── Row 8: transform identity for a multi-function list ─────────────────────

    /// css-transforms-1 §12 (and css-values-4 §12): to interpolate a `<transform-list>`
    /// against `none`, the missing side is filled with the identity value of each
    /// corresponding function — `translate(0, 0) rotate(0deg)`, not a single
    /// function. `transform_identity` (`types/animation_helpers.rs:121`) finds only
    /// the FIRST `(`, treats the whole remainder as one argument, and derives the
    /// "unit" by scanning for the first alphabetic byte, so the tail of the string
    /// is swallowed into the unit.
    ///
    /// Measured: `transform_identity("translate(-50%, -50%) rotate(45deg)")` yields
    /// `"translate(0, 0rotate(45deg)"` — unbalanced parens and no `%` — and
    /// `"scale(1.5) rotate(45deg)"` yields `"scale(1rotate(45deg)"`.
    /// A transform value is at minimum required to be balanced and to keep each
    /// function name intact; that is what is asserted, so the test does not pin a
    /// particular serialization.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn transform_identity_covers_every_function_in_the_list() {
        for target in ["translate(-50%, -50%) rotate(45deg)", "scale(1.5) rotate(45deg)"] {
            let at_zero = interpolate_value("none", target, 0.0);
            assert_eq!(at_zero.matches('(').count(), at_zero.matches(')').count(),
                "the identity form of `{}` must be a balanced transform list, got {:?}",
                target, at_zero);
            assert_eq!(at_zero.matches('(').count(), 2,
                "the identity form of `{}` keeps both functions, got {:?}", target, at_zero);
            assert!(!at_zero.contains("0rotate") && !at_zero.contains("1rotate"),
                "the second function name must not be glued onto the first function's \
                 argument; `{}` produced {:?}", target, at_zero);
        }
        // The scale identity is 1 for `scale` and 0 for the others — a list must
        // not leave a trailing `scale(2)` at its authored value.
        let at_zero = interpolate_value("none", "translateX(10px) scale(2)", 0.0);
        assert!(!at_zero.contains("scale(2)"),
            "`scale`'s identity is 1, so the identity form of \
             `translateX(10px) scale(2)` must not keep `scale(2)`, got {:?}", at_zero);

        // And the midpoint of `none` → `translate(-50%, -50%)` is
        // `translate(-25%, -25%)`, keeping the percentage unit.
        let mid = interpolate_value("none", "translate(-50%, -50%)", 0.5);
        assert_eq!(mid.matches("-25%").count(), 2,
            "half-way from the identity to translate(-50%,-50%) is translate(-25%,-25%), got {:?}", mid);
    }

    // ── Row 9: reversing an in-flight transition ────────────────────────────────

    /// css-transitions-1 §4: when the after-change value equals the running
    /// transition's *reversing-adjusted start value*, the replacement transition's
    /// end time is `start time + matching transition duration × reversing
    /// shortening factor`, where the factor is the output of the old transition's
    /// timing function at the style change event. `TransitionState`
    /// (`types/animation_types.rs:78`) carries neither field and `sync_transitions`
    /// always builds the replacement with the full `tr.duration_ms`
    /// (`types/animation_runtime.rs:131`).
    ///
    /// Numbers, all from §4: a linear 1s transition reversed at t=100ms has
    /// factor = |0.1 × 1 + (1 − 1)| = 0.1, so the reverse takes 1000ms × 0.1 =
    /// 100ms and is complete by t=210ms. The current code restarts a full 1000ms
    /// transition from 0.9, reaching only ≈0.911 by then.
    ///
    /// `sync_transitions` is called with an explicit `now`, so no wall clock is
    /// involved.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn reversing_a_transition_shortens_it_by_the_reversing_factor() {
        let html = r#"<html><head><style>
            .box { opacity: 1; transition: opacity 1s linear; }
        </style></head><body><div class="box">hi</div></body></html>"#;
        let mut doc = parse_html(html);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = find_box(&doc.root, &|b: &WebCore| b.tag == "div").expect("div").node_id;

        let t0 = Instant::now();

        // Style change 1→0: start the forward transition at t0.
        {
            let n = crate::dom::query_selector_mut(&mut doc.root, "div").expect("div");
            std::sync::Arc::make_mut(&mut n.style).effects.opacity = 0.0;
        }
        let mut prev = std::collections::HashMap::new();
        prev.insert("opacity".to_string(), "1".to_string());
        doc.prev_styles.insert(id, prev);
        doc.sync_transitions(t0);
        doc.tick_animations(t0 + Duration::from_millis(100));   // current value 0.9

        // Style change back to 1 at t0+100ms: this is a reversal.
        {
            let n = crate::dom::query_selector_mut(&mut doc.root, "div").expect("div");
            std::sync::Arc::make_mut(&mut n.style).effects.opacity = 1.0;
        }
        doc.sync_transitions(t0 + Duration::from_millis(100));

        // 110ms after the reversal the shortened (100ms) transition is complete.
        doc.tick_animations(t0 + Duration::from_millis(210));
        let v = doc.animation_overrides.get(&id)
            .and_then(|p| p.iter().find(|(k, _)| k == "opacity"))
            .and_then(|(_, v)| v.parse::<f32>().ok())
            .unwrap_or(-1.0);
        assert!(v > 0.99,
            "css-transitions-1 §4: reversing a linear 1s transition 100ms in gives a \
             reversing shortening factor of 0.1, so the reverse lasts 100ms and opacity \
             is back at 1 by t=210ms; got {}", v);
    }

    // ── Row 10: animation-play-state: paused ────────────────────────────────────

    /// css-animations-1 §4.6: while `animation-play-state` is `paused` "the
    /// animation is paused. The animation continues to apply to the element with
    /// the progress it had made before being paused." `play_state_paused` is
    /// written by both the shorthand (`css/animation.rs:78`) and the longhand
    /// (`css/property_defs.rs:1849`) and is read nowhere — `tick_animations`
    /// (`types/animation_runtime.rs:156`) derives elapsed time straight from
    /// `state.start_time` with no pause bookkeeping.
    ///
    /// A paused animation still applies its value, so the assertion is that the
    /// value does not advance, not that overrides disappear. Clock advanced
    /// explicitly.
    /// Destination: `src/tests/test_animation.rs`. Uses `doc_with_animation`
    /// (its stylesheet defines `@keyframes fade { from { opacity: 0 } to { opacity: 1 } }`).
    #[test]
    fn a_paused_animation_does_not_advance() {
        let mut doc = doc_with_animation("animation: fade 1s linear paused infinite;");
        assert!(doc.active_animations[0].animation.play_state_paused,
            "precondition: the shorthand parses `paused`");
        let start = doc.active_animations[0].start_time;

        let sample = |doc: &mut Document, ms: u64| -> f32 {
            doc.tick_animations(start + Duration::from_millis(ms));
            doc.animation_overrides.values().flat_map(|p| p.iter())
                .find(|(k, _)| k == "opacity")
                .and_then(|(_, v)| v.parse::<f32>().ok())
                .unwrap_or(-1.0)
        };
        let a = sample(&mut doc, 100);
        let b = sample(&mut doc, 900);
        assert!((a - b).abs() < 0.01,
            "css-animations-1 §4.6: a paused animation holds its progress, so the value at \
             100ms and at 900ms must be identical; got {} then {}", a, b);
    }

    // ── Row 11: colours interpolate premultiplied ───────────────────────────────

    /// css-values-4 §12 ("Combination of `<color>`"): "Interpolation is done
    /// between premultiplied colors, as defined in css-color-4 §12.3."
    /// `interpolate_color` (`types/animation_helpers.rs:148`) lerps r, g, b and a
    /// independently.
    ///
    /// Expected value derived from the spec, not from a browser: `transparent` is
    /// `rgba(0,0,0,0)` (`types/color.rs:25`). Premultiplied it is (0,0,0) at α=0;
    /// `red` is (255,0,0) at α=1. At p=0.5 the premultiplied result is
    /// (127.5, 0, 0) with α=0.5; dividing by α gives (255, 0, 0) — i.e.
    /// `rgba(255,0,0,0.5)`. The current code produces `rgba(128,0,0,0.5)`
    /// (measured), a muddy dark red.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn colours_interpolate_premultiplied() {
        let mid = interpolate_value("rgba(0,0,0,0.0000)", "rgba(255,0,0,1.0000)", 0.5);
        let inner = mid.trim_start_matches("rgba(").trim_end_matches(')');
        let n: Vec<f32> = inner.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        assert_eq!(n.len(), 4, "expected an rgba() result, got {:?}", mid);
        assert!((n[3] - 0.5).abs() < 0.01, "alpha at p=0.5 is 0.5, got {:?}", mid);
        assert!((n[0] - 255.0).abs() <= 1.0 && n[1] == 0.0 && n[2] == 0.0,
            "css-values-4 §12 / css-color-4 §12.3: premultiplied interpolation from \
             transparent to red keeps the hue, giving rgba(255,0,0,0.5); got {:?}", mid);
    }

    // ── Row 12: interpolation must respect units ────────────────────────────────

    /// css-values-4 §12: interpolation is defined per animation type — two pure
    /// `<length>`s interpolate as lengths, two pure `<percentage>`s as percentages,
    /// and a length/percentage pair must be converted into a `calc()` sum whose
    /// components are interpolated separately. `interpolate_numeric`
    /// (`types/animation_helpers.rs:170`) pulls every digit run out of both strings
    /// with `extract_nums` (`types/animation_helpers.rs:193`), lerps them
    /// positionally, and splices the results back into the `from` string; the unit
    /// after each number is never looked at.
    ///
    /// Measured: `translateX(0)` → `translateX(100%)` at p=0.5 gives
    /// `"translateX(50)"`, which is not a valid `<transform-function>` (a
    /// `translate` argument is a `<length-percentage>`), so the whole declaration is
    /// dropped and the element does not move. `1em` → `20px` gives `"10.5000em"`.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn interpolation_keeps_the_unit() {
        let mid = interpolate_value("translateX(0)", "translateX(100%)", 0.5);
        assert!(mid.contains('%'),
            "css-values-4 §12: interpolating 0 → 100% yields a percentage (50%), so the \
             result must carry `%`; got {:?} — an invalid transform argument", mid);

        // A length against a percentage is a calc() sum, not a raw digit lerp that
        // silently keeps the `from` unit.
        let mixed = interpolate_value("1em", "20px", 0.5);
        assert!(!mixed.trim().eq_ignore_ascii_case("10.5em") && !mixed.starts_with("10.5000em"),
            "css-values-4 §12: `1em` and `20px` are different units — 1em resolves to a \
             length before interpolation, so the midpoint is 18px at a 16px font, never \
             `10.5em`; got {:?}", mixed);
    }

    // ── Row 13: steps() jump positions ──────────────────────────────────────────

    /// css-easing-2 §2.3 defines four step positions and the segment algorithm:
    /// `[0, 1)` is split into `steps` half-open intervals whose values follow the
    /// keyword. `EasingFn::Steps(u32, bool)` (`types/animation_types.rs:32`) has a
    /// single "is jump-start" flag, so `css/animation.rs:36` maps BOTH `jump-none`
    /// and `jump-both` onto the jump-end arm (measured:
    /// `parse_easing("steps(3, jump-none)") == Steps(3, false)`), and
    /// `apply_easing` (`types/animation_helpers.rs:226`) has only two formulas.
    ///
    /// Expected outputs read straight off §2.3's definitions for `steps(3, …)` on
    /// the intervals `[0,⅓)`, `[⅓,⅔)`, `[⅔,1)`:
    ///   jump-end  → 0, ⅓, ⅔     jump-start → ⅓, ⅔, 1
    ///   jump-none → 0, ½, 1     jump-both  → ¼, ½, ¾
    /// Tested through `parse_easing` so the test does not name a representation the
    /// fix has yet to choose.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn steps_supports_every_jump_term() {
        let at = |f: &str, t: f32| apply_easing(&parse_easing(f), t);
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

        // jump-none: n-1 = 2 rises, and the last interval reaches 1.
        assert!(close(at("steps(3, jump-none)", 0.1), 0.0),
            "steps(3, jump-none) on [0,1/3) is 0, got {}", at("steps(3, jump-none)", 0.1));
        assert!(close(at("steps(3, jump-none)", 0.5), 0.5),
            "steps(3, jump-none) on [1/3,2/3) is 1/2, got {}", at("steps(3, jump-none)", 0.5));
        assert!(close(at("steps(3, jump-none)", 0.8), 1.0),
            "steps(3, jump-none) on [2/3,1) is 1, got {}", at("steps(3, jump-none)", 0.8));

        // jump-both: n+1 = 4 divisions, never 0 and never 1 inside [0,1).
        assert!(close(at("steps(3, jump-both)", 0.1), 0.25),
            "steps(3, jump-both) on [0,1/3) is 1/4, got {}", at("steps(3, jump-both)", 0.1));
        assert!(close(at("steps(3, jump-both)", 0.5), 0.5),
            "steps(3, jump-both) on [1/3,2/3) is 1/2, got {}", at("steps(3, jump-both)", 0.5));
        assert!(close(at("steps(3, jump-both)", 0.8), 0.75),
            "steps(3, jump-both) on [2/3,1) is 3/4, got {}", at("steps(3, jump-both)", 0.8));

        // jump-end stays as it is, and `end` is its synonym.
        assert!(close(at("steps(3, jump-end)", 0.5), 1.0 / 3.0));
        assert!(close(at("steps(3, end)", 0.5), 1.0 / 3.0));
    }

    // ── Row 14: step-start / jump-start jump at t=0 ─────────────────────────────

    /// css-easing-2 §2.3: `step-start` "computes to `steps(1, start)`", and for
    /// `jump-start` "the first interval has an output progress value of `1/steps`
    /// … (It 'jumps at the start', with no step returning 0.)" The interval
    /// `[0, 1/steps)` therefore evaluates to `1/steps`, at `t = 0` included.
    /// `apply_easing` returns 0 at t=0 for `StepStart`
    /// (`types/animation_helpers.rs:224`) and uses `ceil` for jump-start
    /// (`types/animation_helpers.rs:226`), which is a whole step low at t=0 and at
    /// every exact interval boundary (measured: `Steps(3, true)` gives 0 at t=0 and
    /// ⅓ at t=⅓, where the spec gives ⅓ and ⅔).
    ///
    /// ⚠ The existing test `apply_easing_step_start` in the destination file
    /// (`src/tests/test_animation.rs:76`) asserts the WRONG value `0.0` for t=0 and
    /// must be updated in the same change — do not read its red as a regression.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn step_start_jumps_at_the_start() {
        let at = |f: &str, t: f32| apply_easing(&parse_easing(f), t);
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

        assert!(close(at("step-start", 0.0), 1.0),
            "css-easing-2 §2.3: `step-start` is `steps(1, start)`, whose only interval \
             [0,1) has the value 1, so t=0 gives 1; got {}", at("step-start", 0.0));
        assert!(close(at("step-start", 0.5), 1.0));
        assert!(close(at("step-end", 0.0), 0.0), "`step-end` is `steps(1, end)`: [0,1) is 0");

        assert!(close(at("steps(3, jump-start)", 0.0), 1.0 / 3.0),
            "steps(3, jump-start) on [0,1/3) is 1/3, got {}", at("steps(3, jump-start)", 0.0));
        assert!(close(at("steps(3, jump-start)", 1.0 / 3.0), 2.0 / 3.0),
            "at an interval boundary the higher interval's value applies: \
             steps(3, jump-start) at t=1/3 is 2/3, got {}", at("steps(3, jump-start)", 1.0 / 3.0));
        assert!(close(at("steps(3, jump-start)", 1.0), 1.0));
    }

    // ── Row 15: linear() ────────────────────────────────────────────────────────

    /// css-easing-2 §2.1 adds `linear()` to `<easing-function>`:
    /// `linear() = linear( [ <number> && <percentage>{0,2} ]# )`, interpolating
    /// linearly between its control points, which — with no explicit input
    /// progress values — are spread evenly across [0, 1]. `is_timing_fn`
    /// (`css/animation.rs:143`) does not recognise it, so the token falls through
    /// `parse_single_animation` into the `if name.is_empty() { name = tok }`
    /// fallback (`css/animation.rs:83`) and becomes the animation name / transition
    /// property; `parse_easing`'s `_ =>` arm (`css/animation.rs:40`) would give
    /// `ease` even once the token reaches it.
    ///
    /// `linear(0, 0.25, 1)` has control points at inputs 0, 0.5 and 1 with outputs
    /// 0, 0.25 and 1, so the output at input 0.5 is 0.25 and at input 0.25 is
    /// 0.125 (midway between the first two points) — both read off §2.1's
    /// definition, no browser needed.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn linear_easing_function_is_supported() {
        // The declaration must survive intact: one animation named `fade`.
        let anims = parse_animation_shorthand("fade 1s linear(0, 0.25, 1)");
        assert_eq!(anims.len(), 1,
            "`animation: fade 1s linear(0, .25, 1)` is one animation, got {}: {:?}",
            anims.len(), anims.iter().map(|a| a.name.clone()).collect::<Vec<_>>());
        assert_eq!(anims[0].name, "fade",
            "`linear(...)` is an easing function, not the animation name");

        let f = parse_easing("linear(0, 0.25, 1)");
        assert!((apply_easing(&f, 0.5) - 0.25).abs() < 1e-3,
            "css-easing-2 §2.1: linear(0, 0.25, 1) has control points at 0, 0.5, 1, so the \
             output at input 0.5 is 0.25; got {}", apply_easing(&f, 0.5));
        assert!((apply_easing(&f, 0.25) - 0.125).abs() < 1e-3,
            "half-way between the (0,0) and (0.5,0.25) control points is 0.125; got {}",
            apply_easing(&f, 0.25));
    }

    // ── Row 16: @keyframes inside @layer / @supports ────────────────────────────

    /// css-animations-1 §3 puts no restriction on where an `@keyframes` rule
    /// lives, and css-cascade-5 §6 / css-conditional-3 §2 make `@layer` and
    /// `@supports` transparent containers for the rules inside them.
    /// `extract_keyframes_cleaned` recurses only into `@media` and `@container`
    /// (`css/keyframes.rs:62`); every other at-rule block falls to the skip path
    /// below it. Measured: both stylesheets below return an empty map, so
    /// `stylesheet.keyframes` has no entry, `tick_animations`'s
    /// `keyframes.get(&name)` misses, and the animation produces no overrides at
    /// all. `@layer` is standard in Tailwind and Bootstrap 5.3.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn keyframes_inside_layer_and_supports_are_found() {
        let layered = extract_keyframes(
            "@layer base { @keyframes fade { from { opacity: 0 } to { opacity: 1 } } }");
        assert!(layered.contains_key("fade"),
            "css-cascade-5 §6: `@layer` is a transparent container, so the `@keyframes` \
             inside it is a normal keyframes rule; got {:?}", layered.keys().collect::<Vec<_>>());
        assert_eq!(layered["fade"].len(), 2);

        let supported = extract_keyframes(
            "@supports (display: grid) { @keyframes spin { from { opacity: 0 } to { opacity: 1 } } }");
        assert!(supported.contains_key("spin"),
            "css-conditional-3 §2: a matching `@supports` block's contents are used as-is; \
             got {:?}", supported.keys().collect::<Vec<_>>());
    }

    // ── Row 17: per-keyframe animation-timing-function ──────────────────────────

    /// css-animations-1 §3.1: "A keyframe style rule may also declare the timing
    /// function that is to be used as the animation moves to the next keyframe",
    /// and §3: the `@keyframes` declaration list "accepts any CSS property except
    /// those defined in this specification, but *does* accept the
    /// 'animation-timing-function' property and interprets it specially".
    /// `parse_keyframe_stops` runs the block through `parse_declarations` with no
    /// filter (`css/keyframes.rs:86`), so the declaration is stored as an ordinary
    /// animated property (measured: the 0% stop's properties are
    /// `[("animation-timing-function", "ease-in"), ("top", "0px")]`), while
    /// `tick_animations` eases every segment with the single element-level
    /// `state.animation.timing_fn` (`types/animation_runtime.rs:205`). Worse, the
    /// stored pair is replayed through `apply_property`
    /// (`css/inherit.rs:18`), so an animation frame rewrites the element's own
    /// `animation-timing-function`.
    ///
    /// The observable half of the gap: `animation-timing-function` must not appear
    /// among the interpolated properties, and the segment must be eased.
    /// The expected 25px comes from the spec's own §3.1 example shape: a linear
    /// animation over `0% { top: 0px } 100% { top: 100px }` with the segment eased
    /// by `steps(2, jump-end)` is at floor(0.5×2)/2 = 0.5 → 50px at t=0.5, and at
    /// t=0.25 the step output is 0 → 0px. Using `steps()` keeps the number exact.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn a_keyframes_own_timing_function_eases_that_segment() {
        let kf = extract_keyframes(
            "@keyframes bounce { 0% { top: 0px; animation-timing-function: steps(2, jump-end) } \
             100% { top: 100px } }");
        let stops = kf.get("bounce").expect("@keyframes bounce");

        let props = interpolate_keyframe_stops(stops, 0.25);
        assert!(props.iter().all(|(k, _)| k != "animation-timing-function"),
            "css-animations-1 §3: `animation-timing-function` in a keyframe is interpreted \
             specially, never animated as a property; got {:?}", props);

        let top = props.iter().find(|(k, _)| k == "top").map(|(_, v)| v.clone());
        let px: f32 = top.as_deref().unwrap_or("").trim_end_matches("px").parse().unwrap_or(f32::NAN);
        assert!((px - 0.0).abs() < 1.0,
            "css-animations-1 §3.1: the 0% keyframe's `steps(2, jump-end)` eases the \
             0%→100% segment, so at t=0.25 the step output is 0 and `top` is 0px; got {:?}", top);

        let props_mid = interpolate_keyframe_stops(stops, 0.6);
        let top_mid = props_mid.iter().find(|(k, _)| k == "top").map(|(_, v)| v.clone());
        let px_mid: f32 = top_mid.as_deref().unwrap_or("").trim_end_matches("px").parse().unwrap_or(f32::NAN);
        assert!((px_mid - 50.0).abs() < 1.0,
            "at t=0.6 the step output is 1/2, so `top` is 50px; got {:?}", top_mid);
    }

    // ── Row 18: fractional animation-iteration-count ────────────────────────────

    /// css-animations-1 §4.4: "If the number is not an integer, the animation will
    /// end partway through its last cycle", and the active duration is
    /// `duration × iteration-count`. `tick_animations` compares
    /// `iteration = total_progress.floor()` with `iteration_count`
    /// (`types/animation_runtime.rs:181`), so for a count of 0.5 the test
    /// `0 >= 0.5` is false at every point in the first cycle and the animation only
    /// ends at `total_progress >= 1`.
    ///
    /// `animation: fade 1s linear 0.5` therefore has an active duration of 500ms:
    /// still running (and still in `active_animations`) at 400ms, finished at
    /// 600ms. `parse_single_animation` already stores 0.5 correctly (measured), so
    /// this isolates the runtime.
    /// Destination: `src/tests/test_animation.rs`. Uses `doc_with_animation`.
    #[test]
    fn a_fractional_iteration_count_ends_partway_through_the_cycle() {
        let mut doc = doc_with_animation("animation: fade 1s linear 0.5;");
        assert!((doc.active_animations[0].animation.iteration_count - 0.5).abs() < 0.01,
            "precondition: `0.5` parses as the iteration count");
        let start = doc.active_animations[0].start_time;

        doc.tick_animations(start + Duration::from_millis(400));
        assert!(!doc.active_animations.is_empty(),
            "at 400ms of a 500ms active duration the animation is still running");

        doc.tick_animations(start + Duration::from_millis(600));
        assert!(doc.active_animations.is_empty(),
            "css-animations-1 §4.4: `animation: fade 1s linear 0.5` has an active duration \
             of 500ms and must be finished by 600ms, not run the full second");
    }

    // ── Row 19: visibility interpolation ────────────────────────────────────────

    /// web-animations-1 §"Animation of visibility": "For the `visibility` property,
    /// `visible` is interpolated as a discrete step where values of p between 0 and
    /// 1 map to `visible`. If neither value is `visible` then discrete animation is
    /// used." `interpolate_value` (`types/animation_helpers.rs:106`) takes no
    /// property name at all, so it cannot dispatch on animation type; two
    /// non-numeric strings fall to the generic discrete rule
    /// `if t < 0.5 { from } else { to }` (`types/animation_helpers.rs:174`).
    /// Measured: `hidden` → `visible` at p=0.25 gives `hidden`, so an element
    /// revealed by a visibility keyframe stays invisible for the first half.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn visibility_is_visible_for_the_whole_interpolation() {
        let stops = vec![
            KeyframeStop { offset: 0.0, properties: vec![("visibility".into(), "hidden".into())], timing_fn: None, composition: None },
            KeyframeStop { offset: 1.0, properties: vec![("visibility".into(), "visible".into())], timing_fn: None, composition: None },
        ];
        for p in [0.25f32, 0.5, 0.75] {
            let props = interpolate_keyframe_stops(&stops, p);
            let v = props.iter().find(|(k, _)| k == "visibility").map(|(_, v)| v.clone());
            assert_eq!(v.as_deref(), Some("visible"),
                "web-animations-1 §\"Animation of visibility\": any p strictly between 0 and 1 \
                 maps to `visible` when either endpoint is `visible`; at p={} got {:?}", p, v);
        }
        // Endpoints keep their own values.
        let at0 = interpolate_keyframe_stops(&stops, 0.0);
        assert_eq!(at0.iter().find(|(k, _)| k == "visibility").map(|(_, v)| v.as_str()), Some("hidden"));

        // Neither value `visible` → plain discrete, flipping at 0.5.
        let both_hidden = vec![
            KeyframeStop { offset: 0.0, properties: vec![("visibility".into(), "hidden".into())], timing_fn: None, composition: None },
            KeyframeStop { offset: 1.0, properties: vec![("visibility".into(), "collapse".into())], timing_fn: None, composition: None },
        ];
        let d = interpolate_keyframe_stops(&both_hidden, 0.25);
        assert_eq!(d.iter().find(|(k, _)| k == "visibility").map(|(_, v)| v.as_str()), Some("hidden"),
            "with neither endpoint `visible`, discrete animation flips at 0.5");
    }

    // ── Row 20: !important in a keyframe ────────────────────────────────────────

    /// css-animations-1 §3: "None of the properties interact with the cascade (so
    /// using `!important` on them is invalid and will cause the property to be
    /// ignored)", restated as "properties qualified with !important are invalid and
    /// ignored". `parse_keyframe_stops` calls `parse_declarations`
    /// (`css/keyframes.rs:86`), which *strips* the `!important` suffix and keeps
    /// the declaration (`css/parser.rs:355`). Measured: `from { opacity: 0
    /// !important }` is stored as `("opacity", "0")` and animates, where the spec
    /// requires the `from` keyframe to have no `opacity` at all.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn important_in_a_keyframe_is_ignored() {
        let kf = extract_keyframes(
            "@keyframes k { from { opacity: 0 !important; color: red } to { opacity: 1 } }");
        let stops = kf.get("k").expect("@keyframes k");
        let from = stops.iter().find(|s| s.offset == 0.0).expect("0% stop");
        assert!(from.properties.iter().all(|(k, _)| k != "opacity"),
            "css-animations-1 §3: `opacity: 0 !important` in a keyframe is invalid and \
             ignored, so the `from` keyframe declares no opacity; got {:?}", from.properties);
        assert!(from.properties.iter().any(|(k, _)| k == "color"),
            "the non-important declarations in the same block are unaffected; got {:?}",
            from.properties);
    }

    // ── Row 21: invalid keyframe selectors ──────────────────────────────────────

    /// css-animations-1 §3: `<keyframe-selector> = from | to | <percentage [0,100]>`,
    /// and "Values less than `0%` or higher than `100%` are invalid and cause their
    /// `<keyframe-block>` to be ignored"; the note adds that a unitless `0` is an
    /// invalid keyframe selector. `parse_keyframe_stops` accepts any `%`-suffixed
    /// token and does `parse::<f32>().unwrap_or(0.0)` with no range check
    /// (`css/keyframes.rs:110`).
    ///
    /// Measured: `abc%` becomes a valid **0%** keyframe (silently redefining the
    /// animation's start frame) and `150%` becomes a stop at offset 1.5, which the
    /// `t >= stops[last].offset` clamp then pins the whole tail of the animation to.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn an_invalid_keyframe_selector_drops_its_block() {
        let kf = extract_keyframes(
            "@keyframes k { abc% { opacity: 0.1 } 150% { opacity: 0.2 } 0 { opacity: 0.3 } \
             from { opacity: 1 } to { opacity: 0 } }");
        let stops = kf.get("k").expect("@keyframes k");
        assert_eq!(stops.len(), 2,
            "only `from` and `to` are valid keyframe selectors here; the `abc%`, `150%` and \
             unitless `0` blocks are ignored. Got {:?}",
            stops.iter().map(|s| (s.offset, s.properties.clone())).collect::<Vec<_>>());
        assert!(stops.iter().all(|s| s.offset >= 0.0 && s.offset <= 1.0),
            "no stop may sit outside [0, 1]; got offsets {:?}",
            stops.iter().map(|s| s.offset).collect::<Vec<_>>());
        let from = stops.iter().find(|s| s.offset == 0.0).expect("0% stop");
        assert_eq!(from.properties.iter().find(|(k, _)| k == "opacity").map(|(_, v)| v.as_str()),
            Some("1"),
            "the dropped `abc%` block must not become the 0% keyframe; got {:?}", from.properties);
    }

    // ── Row 22: transition-property's initial value is `all` ────────────────────

    /// css-transitions-1 §2.1: `transition-property`'s **Initial** value is `all`.
    /// `ensure_transition` (`css/property_defs.rs:1780`) seeds a `ParsedTransition`
    /// whose `property` is the empty string, so `sync_transitions` takes the
    /// non-`"all"` branch and looks up `cur_vals.get("")`
    /// (`types/animation_runtime.rs:101`), which always misses — a rule that sets
    /// only `transition-duration` transitions nothing.
    /// Destination: `src/tests/test_animation.rs`.
    #[test]
    fn transition_property_defaults_to_all() {
        let mut s = ComputedStyle::default();
        crate::css::apply_property(&mut s, "transition-duration", "300ms");
        crate::css::apply_property(&mut s, "transition-timing-function", "ease-out");
        let trs = &s.rare().transitions;
        assert_eq!(trs.len(), 1, "one duration means one transition, got {}", trs.len());
        assert_eq!(trs[0].property, "all",
            "css-transitions-1 §2.1: `transition-property`'s initial value is `all`, so a \
             rule with only `transition-duration` transitions every animatable property; \
             got property {:?}", trs[0].property);
        assert!((trs[0].duration_ms - 300.0).abs() < 1.0);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_property_id.rs
    //
    // (that file already has, at the top:
    //    use crate::css::properties::{PropertyId, resolve, is_inherited, is_shorthand};
    //  — the two tests below use only `PropertyId` and `resolve`.)
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-transitions-2 §2: `transition-behavior: normal | allow-discrete`, and
    /// `<single-transition>` gains a `<transition-behavior-value>` slot.
    /// `allow-discrete` is what makes `display` and `content-visibility`
    /// transition — the pairing with `@starting-style` behind every modern
    /// popover/dialog exit animation. The property name table
    /// (`css/properties.rs:338`-`342`) lists only the four level-1 longhands plus
    /// the shorthand, so the declaration resolves to `PropertyId::Unknown` and is
    /// dropped; in the shorthand the keyword is swallowed with no effect (measured:
    /// `transition: display 1s allow-discrete` parses to one transition on
    /// `display` with the keyword discarded).
    ///
    /// This asserts only that the property is recognised — the behavioural half
    /// (that a discrete property actually transitions) needs a
    /// `ParsedTransition::behavior` field that the fix must add, and the
    /// transitionable-set row above must land first.
    /// Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn transition_behavior_is_a_recognised_property() {
        assert_ne!(resolve("transition-behavior"), PropertyId::Unknown,
            "css-transitions-2 §2 defines `transition-behavior`; an unrecognised name means \
             the declaration is dropped and `allow-discrete` can never be opted into");
    }

    /// css-animations-2 §5: `animation-composition: replace | add | accumulate`
    /// selects the composite operation used when the animation's effect value is
    /// combined with the underlying value, and may also be declared inside a
    /// keyframe. The property name table stops at `animation-play-state`
    /// (`css/properties.rs:345`-`353`), so the declaration resolves to
    /// `PropertyId::Unknown`; `ParsedAnimation` (`types/animation_types.rs:46`) has
    /// no field for it and `tick_animations` always replaces.
    ///
    /// As above, this asserts recognition only; the compositing behaviour needs a
    /// field on `ParsedAnimation` that the fix must add.
    /// Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn animation_composition_is_a_recognised_property() {
        assert_ne!(resolve("animation-composition"), PropertyId::Unknown,
            "css-animations-2 §5 defines `animation-composition`; an unrecognised name means \
             additive and accumulating animations silently collapse to replace-only");
    }
}

mod writing_modes_fonts {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::{PseudoElement, Stylesheet, apply_property, parse_declarations, parse_length_checked,
        parse_selector, parse_stylesheet, parse_color, parse_length};
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::layout::LayoutEngine;
    use crate::Document;
    use crate::renderer::Renderer;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    use tiny_skia::Pixmap;
    fn build(html: &str) -> (EngineFrame, DisplayList) {
        let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
        f.update_frame();
        let list = build_display_list(&f.doc.root, 800.0, 600.0);
        (f, list)
    }
    fn render_html(html: &str, w: u32, h: u32) -> Pixmap {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(html, w as f32);
        let mut pixmap = Pixmap::new(w, h).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        pixmap
    }
    fn pixel(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let idx = (y * pm.width() + x) as usize * 4;
        let d = pm.data();
        let a = d[idx + 3];
        if a == 0 { return (0, 0, 0, 0); }
        let un = |c: u8| ((c as u32 * 255) / a as u32) as u8;
        (un(d[idx]), un(d[idx + 1]), un(d[idx + 2]), a)
    }
    use crate::css::properties::{PropertyId, is_inherited, is_shorthand, resolve};
    // Staged, fail-first tests for the gaps recorded in
    // `../gapfindings/writing_modes_fonts.md` — CSS Writing Modes 4,
    // CSS Logical Properties 1, CSS Fonts 4 and CSS Text Decoration 4.
    // See `README.md` in this directory: nothing here is compiled.
    //
    // Split into sections by destination file — paste each unchanged:
    //   - "→ test_css_values.rs"  pure `apply_property` / `parse_length` checks,
    //     matching that file's conventions (it already has
    //     `use crate::types::CssLength; use crate::css::parse_length;`).
    //     Everything else is written fully qualified so the paste needs no new
    //     `use` line, exactly as `paint_and_colour.rs` does.
    //   - "→ test_property_id.rs"  `resolve(name) != PropertyId::Unknown`, for
    //     the properties that have NO physical counterpart to assert against.
    //     That file already has `use crate::css::properties::{PropertyId,
    //     resolve, is_inherited, is_shorthand};`.
    //   - "→ test_css.rs"  layout-level checks; that file already has
    //     `use crate::types::*;` and `use super::harness::*;`.
    //   - "→ test_display_list.rs"  uses the `build(html) -> (EngineFrame,
    //     DisplayList)` helper and matches on `PaintCmd::Text`.
    //   - "→ test_render.rs"  uses that file's `render_html(html,w,h) -> Pixmap`
    //     and `pixel(pm,x,y)` helpers.
    //   - "→ NOT YET COMPILABLE"  two @font-face tests written against the API
    //     the fix must add (`FontFaceDecl` has no field for the descriptors it
    //     drops). Stated up front rather than faked with a `Debug`-string match.
    //
    // Expected values: every number below is either a spec keyword, a value the
    // test itself declared (`12px` in must land on the right physical side), or
    // an invariant between two of the engine's OWN renders (the `ltr` render vs
    // the `rtl` render, the `offset:0` render vs the `offset:20px` render). No
    // Chrome oracle was needed and none was used — text metrics here differ from
    // Chrome's, so a hand-typed pixel count would have been the wrong answer.

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_css_values.rs
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-logical-1 §4.2/§4.4 and css-writing-modes-4 §6.4: the inline-start /
    /// inline-end mapping is taken from the element's computed `direction`, so in
    /// an `rtl` element `margin-inline-start` is `margin-right` and
    /// `padding-inline-end` is `padding-left`. `apply_margin_inline_start`
    /// (`property_defs.rs:2227`) and the five functions around it assign
    /// `margin_left` / `padding_left` unconditionally — while
    /// `apply_inset_inline_start` (`property_defs.rs:2237`), twelve lines below,
    /// *does* branch on `s.text.direction`.
    ///
    /// Expected value: `12px` — the value the test declared; only its physical
    /// SIDE is in question, and the spec's mapping table names that side.
    /// Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn logical_inline_margins_and_padding_follow_direction() {
        for (dir, near, far) in [
            (crate::types::Direction::LTR, "left",  "right"),
            (crate::types::Direction::RTL, "right", "left"),
        ] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "direction",
                if dir == crate::types::Direction::RTL { "rtl" } else { "ltr" });
            crate::css::apply_property(&mut s, "margin-inline-start",  "12px");
            crate::css::apply_property(&mut s, "padding-inline-end",   "7px");
            crate::css::finalize_logical(&mut s);

            let (m_near, m_far) = if near == "left" {
                (&s.spacing.margin_left, &s.spacing.margin_right)
            } else {
                (&s.spacing.margin_right, &s.spacing.margin_left)
            };
            assert_eq!(*m_near, CssLength::Px(12.0),
                "direction:{near}-start — margin-inline-start must be the {near} margin, got {m_near:?}");
            assert_ne!(*m_far, CssLength::Px(12.0),
                "margin-inline-start must NOT also land on the {far} side");

            // inline-END is the opposite physical side from inline-start.
            let p_far = if near == "left" { &s.spacing.padding_right } else { &s.spacing.padding_left };
            assert_eq!(*p_far, CssLength::Px(7.0),
                "padding-inline-end must be the {far} padding, got {p_far:?}");
        }
    }

    /// css-logical-1 §4.5: `border-inline-start`, `border-block-end`,
    /// `border-inline-start-width/-style/-color` and the two-value
    /// `border-inline` / `border-block` shorthands are flow-relative borders.
    /// `resolve()` (`properties.rs:470`) has no arm for any of them — the logical
    /// block ends at `padding-inline-end` — so each is `PropertyId::Unknown` and
    /// the declaration is dropped without trace.
    ///
    /// Expected value: `4px` and `Solid` — declared by the test; the physical
    /// side comes from css-writing-modes-4 §6.4 (`ltr` ⇒ inline-start = left,
    /// block-end = bottom). Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn logical_border_longhands_map_to_a_physical_side() {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "border-inline-start", "4px solid red");
        crate::css::finalize_logical(&mut s);
        assert_eq!(s.border.border_left_width, CssLength::Px(4.0),
            "border-inline-start must set border-left-width in an ltr horizontal-tb element");
        assert_eq!(s.border.border_left_style, crate::types::BorderStyle::Solid,
            "border-inline-start must set border-left-style");

        let mut s2 = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s2, "border-block-end-width", "3px");
        crate::css::apply_property(&mut s2, "border-block-end-style", "dashed");
        crate::css::finalize_logical(&mut s2);
        assert_eq!(s2.border.border_bottom_width, CssLength::Px(3.0),
            "border-block-end-width must set border-bottom-width in horizontal-tb");
        assert_eq!(s2.border.border_bottom_style, crate::types::BorderStyle::Dashed,
            "border-block-end-style must set border-bottom-style");

        // rtl flips only the INLINE sides, never the block ones.
        let mut s3 = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s3, "direction", "rtl");
        crate::css::apply_property(&mut s3, "border-inline-start-width", "5px");
        crate::css::finalize_logical(&mut s3);
        assert_eq!(s3.border.border_right_width, CssLength::Px(5.0),
            "in an rtl element border-inline-start-width is border-right-width");
    }

    /// css-logical-1 §4.1 defines `min-inline-size`, `max-inline-size`,
    /// `min-block-size` and `max-block-size` alongside `inline-size`/`block-size`.
    /// `resolve()` (`properties.rs:447`) stops after `block-size`, so all four
    /// min/max forms are `PropertyId::Unknown` and dropped — `max-inline-size:
    /// 65ch`, the measure cap in every modern typographic reset, is a no-op.
    ///
    /// Expected values: the lengths the test declared; the physical property each
    /// maps to is the §6.4 table's answer for the default `horizontal-tb ltr`.
    /// Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn logical_min_and_max_sizes_map_to_physical_min_and_max() {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "max-inline-size", "300px");
        crate::css::apply_property(&mut s, "min-inline-size", "100px");
        crate::css::apply_property(&mut s, "max-block-size",  "400px");
        crate::css::apply_property(&mut s, "min-block-size",  "50px");
        crate::css::finalize_logical(&mut s);
        assert_eq!(s.box_.max_width,  CssLength::Px(300.0), "max-inline-size is max-width in horizontal-tb");
        assert_eq!(s.box_.min_width,  CssLength::Px(100.0), "min-inline-size is min-width in horizontal-tb");
        assert_eq!(s.box_.max_height, CssLength::Px(400.0), "max-block-size is max-height in horizontal-tb");
        assert_eq!(s.box_.min_height, CssLength::Px(50.0),  "min-block-size is min-height in horizontal-tb");
    }

    /// css-fonts-4 §2.7: the `font` shorthand resets *every* longhand it covers —
    /// `font-style`, `font-variant`, `font-weight`, `font-stretch` and
    /// `line-height` — to its initial value, whether or not that component
    /// appears in the value. `apply_font_shorthand` (`apply.rs:997`) only assigns
    /// what it finds while walking tokens; there is no initialisation pass, so a
    /// previously-set italic or bold survives a `font:` that omits it.
    ///
    /// Expected values: the INITIAL values named by css-fonts-4 (`font-style:
    /// normal`, `font-weight: normal`, `font-variant: normal`) — spec keywords,
    /// not measurements. Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn font_shorthand_resets_the_longhands_it_omits() {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "font-style",   "italic");
        crate::css::apply_property(&mut s, "font-weight",  "700");
        crate::css::apply_property(&mut s, "font-variant", "small-caps");
        crate::css::apply_property(&mut s, "font-stretch", "condensed");
        crate::css::finalize_logical(&mut s);
        // A shorthand naming only size and family.
        crate::css::apply_property(&mut s, "font", "14px/1.4 Arial, sans-serif");
        crate::css::finalize_logical(&mut s);

        assert_eq!(s.font.font_style, crate::types::FontStyle::Normal,
            "`font: 14px/1.4 Arial` must reset font-style to its initial value");
        assert_eq!(s.font.font_weight.value(), 400,
            "`font: 14px/1.4 Arial` must reset font-weight to normal (400), got {}", s.font.font_weight.value());
        assert!(!s.font.small_caps,
            "`font: 14px/1.4 Arial` must reset font-variant to normal");
        assert!((s.font.font_stretch - 100.0).abs() < 0.01,
            "`font: 14px/1.4 Arial` must reset font-stretch to normal (100%), got {}", s.font.font_stretch);
    }

    /// css-writing-modes-4 §6.4 (Abstract-Physical Mapping) and css-logical-1
    /// §4.1: `inline-size` is `width` only in `horizontal-tb`; in `vertical-rl`
    /// and `vertical-lr` it is `height`, and `block-size` is `width`. The
    /// property table wires `InlineSize => apply_width` and `BlockSize =>
    /// apply_height` with no writing-mode branch (`property_defs.rs:391-392`).
    ///
    /// Expected values: `20em`/`200px` as declared; which physical property each
    /// lands in is read straight off the §6.4 table.
    /// Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn inline_size_follows_the_writing_mode() {
        // horizontal-tb: inline-size == width (this half must already pass).
        let mut h = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut h, "inline-size", "200px");
        crate::css::finalize_logical(&mut h);
        assert_eq!(h.box_.width, CssLength::Px(200.0),
            "sanity: in horizontal-tb, inline-size is width");

        // vertical-rl: the inline axis is vertical, so inline-size is HEIGHT.
        let mut v = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut v, "writing-mode", "vertical-rl");
        crate::css::apply_property(&mut v, "inline-size", "200px");
        crate::css::apply_property(&mut v, "block-size",  "300px");
        crate::css::finalize_logical(&mut v);
        assert_eq!(v.box_.height, CssLength::Px(200.0),
            "in vertical-rl, inline-size is height, got {:?}", v.box_.height);
        assert_eq!(v.box_.width, CssLength::Px(300.0),
            "in vertical-rl, block-size is width, got {:?}", v.box_.width);
    }

    /// css-fonts-4 §6.11 makes `font-variant` a shorthand over
    /// `font-variant-ligatures`, `-caps`, `-numeric`, `-east-asian`,
    /// `-alternates`, `-position` and `-emoji` (§6.6, §6.7). `apply_font_variant`
    /// (`property_defs.rs:573`) is the single line `s.font.small_caps = v ==
    /// "small-caps"`, so a multi-keyword value CLEARS small-caps instead of
    /// setting it, and `resolve()` has no arm for any longhand.
    ///
    /// Expected value: the spec keyword `small-caps` must switch small-caps ON in
    /// both spellings. Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn font_variant_is_a_shorthand_and_font_variant_caps_exists() {
        // Multi-keyword shorthand: small-caps must still be set.
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "font-variant", "common-ligatures small-caps");
        crate::css::finalize_logical(&mut s);
        assert!(s.font.small_caps,
            "`font-variant: common-ligatures small-caps` must set small-caps");

        // The longhand must exist and do the same job.
        let mut s2 = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s2, "font-variant-caps", "small-caps");
        crate::css::finalize_logical(&mut s2);
        assert!(s2.font.small_caps,
            "`font-variant-caps: small-caps` must set small-caps");
    }

    /// css-fonts-4 §2.4: `font-style` is `normal | italic | oblique <angle>?`.
    /// `apply_font_style` (`property_defs.rs:547`) matches the bare strings
    /// `"italic"` and `"oblique"` only, so `oblique 14deg` falls into
    /// `_ => FontStyle::Normal` and the text loses its slant entirely — not just
    /// the angle.
    ///
    /// Expected value: the spec keyword — the computed `font-style` of
    /// `oblique 14deg` is an oblique, so at minimum it must not be `Normal`.
    /// Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn font_style_oblique_with_an_angle_is_still_oblique() {
        // `oblique 0deg` computes to `normal` (WPT font-style-computed.html).
        for v in ["oblique 14deg", "oblique 20deg"] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "font-style", v);
            crate::css::finalize_logical(&mut s);
            assert_eq!(s.font.font_style, crate::types::FontStyle::Oblique,
                "`font-style: {v}` computes to an oblique, got {:?}", s.font.font_style);
        }
    }

    /// css-logical-1 §4 and css-writing-modes-4 §6.4: the flow-relative → physical
    /// mapping uses the element's COMPUTED `direction`, which is a
    /// computed-value-time fact and cannot depend on where in the declaration
    /// block `direction` was written. `apply_inset_inline_start`
    /// (`property_defs.rs:2237`) reads `s.text.direction` at the instant
    /// `inset-inline-start` is applied, so the two declaration orders below
    /// disagree. Same class as the recorded `currentColor` ordering bug, and the
    /// two-order construction is copied from that test.
    ///
    /// Expected value: an INVARIANT between the engine's own two runs — whichever
    /// side is right, both orders must produce the same one.
    /// Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn logical_mapping_does_not_depend_on_declaration_order() {
        let mut a = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut a, "direction", "rtl");
        crate::css::apply_property(&mut a, "inset-inline-start", "10px");
        crate::css::finalize_logical(&mut a);

        let mut b = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut b, "inset-inline-start", "10px");
        crate::css::apply_property(&mut b, "direction", "rtl");
        crate::css::finalize_logical(&mut b);

        assert_eq!(a.box_.right, CssLength::Px(10.0),
            "sanity: with `direction` first, inset-inline-start is `right` in rtl");
        assert_eq!(b.box_.right, a.box_.right,
            "`inset-inline-start` must map through the element's computed direction, \
             not the direction seen so far: declaring it before `direction: rtl` \
             put it on `left` ({:?}) instead of `right`", b.box_.left);
        assert_eq!(b.box_.left, a.box_.left, "and must not also write the opposite side");
    }

    /// css-fonts-4 §2.7 puts `<font-stretch-css3>` in the pre-size position of the
    /// `font` shorthand, next to style/variant/weight. The token walk in
    /// `apply_font_shorthand` (`apply.rs:1033-1046`) has arms for
    /// `italic`/`oblique`/`small-caps`/`bold`/`bolder`/`lighter`/`normal` and a
    /// numeric weight, and a `_ => {}` that swallows `condensed`/`expanded`.
    ///
    /// Expected value: `75.0` — css-fonts-4 §2.3's own keyword table
    /// (`condensed` = 75%), the same table `apply_font_stretch` already
    /// implements for the longhand. Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn font_shorthand_accepts_a_font_stretch_keyword() {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "font", "italic condensed 700 16px/1.2 Arial");
        crate::css::finalize_logical(&mut s);
        assert!((s.font.font_stretch - 75.0).abs() < 0.01,
            "`condensed` in the font shorthand is font-stretch: 75%, got {}", s.font.font_stretch);
        // The neighbouring components must still land, so a fix cannot pass by
        // simply consuming the token and dropping the rest.
        assert_eq!(s.font.font_style, crate::types::FontStyle::Italic, "the `italic` component");
        assert_eq!(s.font.font_weight.value(), 700, "the `700` component");
    }

    /// css-writing-modes-4 §3.2 defines `sideways-rl` and `sideways-lr` as
    /// vertical writing modes (the whole line is rotated rather than the glyphs
    /// being uprighted). `apply_writing_mode` (`property_defs.rs:1874-1879`) has
    /// arms for `vertical-rl` and `vertical-lr` only and answers
    /// `WritingMode::HorizontalTB` for everything else — `WritingMode` has no
    /// variant for either value.
    ///
    /// Expected value: the spec keyword — both are vertical writing modes, so
    /// neither may compute to `HorizontalTB`. Asserted as `assert_ne!` rather
    /// than naming a variant so the test compiles today and still passes once the
    /// enum grows the two variants. Destination: `src/tests/test_css_values.rs`.
    #[test]
    fn sideways_writing_modes_are_not_horizontal() {
        for v in ["sideways-rl", "sideways-lr"] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "writing-mode", v);
            crate::css::finalize_logical(&mut s);
            assert_ne!(s.text.writing_mode, crate::types::WritingMode::HorizontalTB,
                "`writing-mode: {v}` is a VERTICAL writing mode, not horizontal-tb");
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_property_id.rs
    //
    // (that file already has:
    //    use crate::css::properties::{PropertyId, resolve, is_inherited, is_shorthand};)
    //
    // These four properties have no physical counterpart anywhere in
    // `ComputedStyle`, so there is nothing to assert a mapping against; the
    // spec's requirement is simply that the declaration is not thrown away.
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-text-decor-4 §2.7: `text-underline-position: auto | [ from-font ||
    /// [ under | left | right ] ]` moves the underline's zero position — the
    /// declaration that keeps an underline clear of CJK glyphs and deep Latin
    /// descenders. `resolve()` (`properties.rs:261`, the text-decoration block)
    /// has no arm for it, so it is `PropertyId::Unknown` and dropped.
    ///
    /// Expected value: the spec's own property name must resolve to something
    /// other than `Unknown`. Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn text_underline_position_is_a_known_property() {
        assert_ne!(resolve("text-underline-position"), PropertyId::Unknown,
            "css-text-decor-4 §2.7 defines text-underline-position");
        assert!(is_inherited(resolve("text-underline-position")),
            "text-underline-position is an inherited property (css-text-decor-4 §2.7)");
    }

    /// css-text-decor-4 §3.1–§3.4: `text-emphasis-style`, `text-emphasis-color`,
    /// `text-emphasis-position` and the `text-emphasis` shorthand are the CJK
    /// equivalent of italics — the only typographic way to emphasise Japanese
    /// text. None of the four names appears in `resolve()` (`properties.rs:261`),
    /// so every one is `PropertyId::Unknown` and dropped.
    ///
    /// Expected value: each spec-defined name must resolve, and `text-emphasis`
    /// must be a shorthand (css-text-decor-4 §3.3).
    /// Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn text_emphasis_properties_are_known() {
        for name in ["text-emphasis-style", "text-emphasis-color", "text-emphasis-position"] {
            assert_ne!(resolve(name), PropertyId::Unknown,
                "css-text-decor-4 §3 defines {name}");
        }
        assert_ne!(resolve("text-emphasis"), PropertyId::Unknown,
            "css-text-decor-4 §3.3 defines the text-emphasis shorthand");
        assert!(is_shorthand(resolve("text-emphasis")),
            "text-emphasis is a shorthand over -style and -color");
    }

    /// css-fonts-4 §2.8: `font-synthesis` (and its `-weight`, `-style`,
    /// `-small-caps` and `-position` longhands) switches OFF the UA's synthetic
    /// bold / oblique / small-caps. `resolve()` (`properties.rs:245`, the font
    /// block) has no arm, so `font-synthesis: none` is dropped and a family that
    /// ships only a regular weight still gets the smeared synthetic bold the
    /// author explicitly opted out of.
    ///
    /// Expected value: the spec's own property names must resolve.
    /// Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn font_synthesis_properties_are_known() {
        assert_ne!(resolve("font-synthesis"), PropertyId::Unknown,
            "css-fonts-4 §2.8 defines font-synthesis");
        for name in ["font-synthesis-weight", "font-synthesis-style", "font-synthesis-small-caps"] {
            assert_ne!(resolve(name), PropertyId::Unknown,
                "css-fonts-4 §2.8 defines {name}");
        }
    }

    /// css-writing-modes-4 §5.1: `text-orientation: mixed | upright | sideways`
    /// controls glyph orientation in a vertical writing mode, and §6.4 notes that
    /// `upright` additionally forces the USED `direction` to `ltr`. `resolve()`
    /// (`properties.rs:274`, next to `direction`/`unicode-bidi`/`writing-mode`)
    /// has no arm, so the declaration is dropped and Latin runs inside CJK
    /// vertical text can never be uprighted.
    ///
    /// Expected value: the spec's own property name must resolve, and it is an
    /// inherited property (css-writing-modes-4 §5.1).
    /// Destination: `src/tests/test_property_id.rs`.
    #[test]
    fn text_orientation_is_a_known_property() {
        assert_ne!(resolve("text-orientation"), PropertyId::Unknown,
            "css-writing-modes-4 §5.1 defines text-orientation");
        assert!(is_inherited(resolve("text-orientation")),
            "text-orientation is inherited (css-writing-modes-4 §5.1)");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_css.rs
    //
    // (that file already has `use crate::types::*;` and `use super::harness::*;`,
    //  which supply `parse_and_layout`, `find_box` and every type named below.)
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-writing-modes-4 §2.2: `unicode-bidi: bidi-override` forces every
    /// character in the box to the box's own embedding level, so an `rtl`
    /// override yields a single ODD-level run covering the whole box regardless
    /// of the characters' own Unicode classes — that is the entire purpose of
    /// `<bdo>`, which the UA sheet already styles (`ua_sheet.rs:219`).
    /// `resolve_bidi_line` (`layout/text.rs:37`) takes only the PARAGRAPH
    /// direction and re-runs `BidiInfo` over the raw text; `s.box_.unicode_bidi` has no
    /// reader anywhere outside `property_defs.rs`, so `bidi-override` is inert and
    /// `<bdo dir="rtl">abc</bdo>` is laid out in logical order.
    ///
    /// Expected value: the spec's own rule — under an rtl override every
    /// character is at an odd level. The `<span dir="rtl">` control shows what the
    /// engine does today for the same text without the override.
    /// Destination: `src/tests/test_css.rs`.
    #[test]
    fn bidi_override_forces_every_character_to_the_boxs_own_level() {
        // Control: plain `direction: rtl` over Latin text leaves the Latin at an
        // even (LTR) level — this must keep working.
        let ctrl = parse_and_layout(
            r#"<div id="c" style="direction: rtl; font-size: 16px">abc</div>"#, 800.0);
        let c = find_box(&ctrl.root, &|b| b.attributes.get("id").map(|s| s == "c").unwrap_or(false))
            .expect("#c");
        assert!(c.layout.line_cache[0].visual_segments.iter().all(|s| s.level & 1 == 0),
            "sanity: `direction: rtl` alone leaves strong-LTR characters at an even level");

        // `<bdo dir="rtl">` — unicode-bidi: bidi-override from the UA sheet.
        let doc = parse_and_layout(
            r#"<div id="o" style="font-size: 16px"><bdo dir="rtl">abc</bdo></div>"#, 800.0);
        let o = find_box(&doc.root, &|b| b.attributes.get("id").map(|s| s == "o").unwrap_or(false))
            .expect("#o");
        let segs = &o.layout.line_cache[0].visual_segments;
        assert!(!segs.is_empty(),
            "an rtl bidi-override must produce a reordered visual segment, got none");
        assert!(segs.iter().all(|s| s.level & 1 == 1),
            "`unicode-bidi: bidi-override` with `direction: rtl` puts EVERY character at \
             an odd level; got levels {:?}", segs.iter().map(|s| s.level).collect::<Vec<_>>());
    }

    /// css-logical-1 §2.2 adds `inline-start` / `inline-end` to `float` and
    /// `clear`, mapped through the containing block's writing mode. `apply_float`
    /// (`property_defs.rs:724`) matches only `"left"`/`"right"` and falls through
    /// to `Float::None`; `apply_clear` (`property_defs.rs:729`) likewise. Because
    /// `finalize_display` (`cascade.rs:107`) blockifies only when `float != None`,
    /// the element is not even blockified — it just stays in normal flow, so the
    /// following paragraph stacks below it instead of wrapping beside it.
    ///
    /// Expected value: the §6.4 mapping table — `horizontal-tb ltr` ⇒
    /// inline-start = left, inline-end = right; `rtl` swaps them.
    /// Destination: `src/tests/test_css.rs`.
    #[test]
    fn float_and_clear_accept_flow_relative_keywords() {
        let doc = parse_and_layout(
            r#"<div style="direction: ltr">
                 <div id="f" style="float: inline-start; width: 50px; height: 20px"></div>
                 <div id="c" style="clear: inline-end"></div>
               </div>"#, 800.0);
        let f = find_box(&doc.root, &|b| b.attributes.get("id").map(|s| s == "f").unwrap_or(false))
            .expect("#f");
        assert_eq!(f.style.box_.float, Float::Left,
            "in an ltr containing block `float: inline-start` is `float: left`");
        let c = find_box(&doc.root, &|b| b.attributes.get("id").map(|s| s == "c").unwrap_or(false))
            .expect("#c");
        assert_eq!(c.style.box_.clear, Clear::Right,
            "in an ltr containing block `clear: inline-end` is `clear: right`");

        let rtl = parse_and_layout(
            r#"<div style="direction: rtl">
                 <div id="f" style="float: inline-start; width: 50px; height: 20px"></div>
               </div>"#, 800.0);
        let rf = find_box(&rtl.root, &|b| b.attributes.get("id").map(|s| s == "f").unwrap_or(false))
            .expect("#f rtl");
        assert_eq!(rf.style.box_.float, Float::Right,
            "in an rtl containing block `float: inline-start` is `float: right`");
    }

    /// HTML's `dir="auto"` is the first-strong heuristic css-writing-modes-4
    /// §2.4.1 specifies (and §7.7 maps the HTML attributes): the base direction
    /// comes from the first strong character of the element's content. Both
    /// attribute handlers — `cascade.rs:558-561` and `presentational.rs:166` —
    /// match `"rtl"` and send EVERYTHING ELSE, `auto` included, to
    /// `direction: ltr`, so an `auto` element is not merely un-detected, it is
    /// forced back to LTR even inside an RTL document.
    ///
    /// Expected value: the spec's first-strong rule. "\u{05D0}" is HEBREW LETTER
    /// ALEF, an unambiguously strong-RTL character, and "A" is strong-LTR.
    /// Destination: `src/tests/test_css.rs`.
    #[test]
    fn dir_auto_takes_the_first_strong_characters_direction() {
        let doc = parse_and_layout(
            "<div id=\"heb\" dir=\"auto\">\u{05D0}\u{05D1}\u{05D2} (1)</div>\
             <div id=\"lat\" dir=\"auto\">Abc \u{05D0}\u{05D1}</div>", 800.0);

        let heb = find_box(&doc.root, &|b| b.attributes.get("id").map(|s| s == "heb").unwrap_or(false))
            .expect("#heb");
        assert_eq!(heb.style.text.direction, Direction::RTL,
            "`dir=auto` on content whose first strong character is Hebrew resolves to rtl");

        let lat = find_box(&doc.root, &|b| b.attributes.get("id").map(|s| s == "lat").unwrap_or(false))
            .expect("#lat");
        assert_eq!(lat.style.text.direction, Direction::LTR,
            "`dir=auto` on content whose first strong character is Latin resolves to ltr");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_display_list.rs
    //
    // (that file already has the `build(html) -> (EngineFrame, DisplayList)`
    //  helper and `use crate::renderer::display_list::{PaintCmd, DisplayList};`)
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-text-decor-4 §2: a decoration specified on a block container is
    /// propagated to an anonymous inline box wrapping its in-flow inline children,
    /// and "for all other box types, the decorations are propagated to all
    /// [=in-flow=] children" — the spec's worked example underlines an
    /// `em { display: block }` inside a decorated `blockquote`. The decorating
    /// style is carried only WITHIN one block's inline layout: `container_deco`
    /// (`inline_layout.rs:190`) is built from the block's own style and passed to
    /// `collect_items_inner`, and `layout_block_with_fc` (`block.rs:339`) — the
    /// function that lays out block-level children — has no parameter for it, so
    /// nothing crosses the block boundary. Once the decorated block has ANY
    /// block-level child, its own direct text loses the decoration as well.
    ///
    /// Expected value: the spec keyword — every in-flow text run under the
    /// decorating box is decorated. The numbers below are the engine's own
    /// measured output, not a browser oracle: with this markup it currently emits
    /// four text runs, all with `underline=false`.
    /// Destination: `src/tests/test_display_list.rs`.
    #[test]
    fn a_decoration_propagates_to_in_flow_block_level_descendants() {
        let (_, list) = build(
            r#"<div style="text-decoration: underline">inflow
                 <p>block child</p>
                 <div><span>nested inline in block</span></div>
                 <table><tr><td>cell</td></tr></table>
               </div>"#);

        let runs: Vec<(String, bool)> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, decoration, .. } if !text.trim().is_empty() =>
                Some((text.trim().to_string(), decoration.underline)),
            _ => None,
        }).collect();
        assert!(runs.len() >= 4, "expected a text run per in-flow descendant, got {runs:?}");
        for (text, underlined) in &runs {
            assert!(*underlined,
                "css-text-decor-4 §2: the decoration is propagated to every in-flow \
                 descendant of the decorating box; run {text:?} came back undecorated \
                 (all runs: {runs:?})");
        }
    }

    /// css-text-decor-4 §2 (and its worked example) / §2.3: a line decoration
    /// belongs to the DECORATING BOX, and its colour is that box's — the spec's
    /// own example has a blue underline from a `blockquote` running unchanged
    /// under a fuchsia `cite`. The propagation step
    /// (`inline_layout.rs:1122`) only carries `text_decoration_color` when the
    /// ancestor set it EXPLICITLY, and the painter then falls back to the run's
    /// own colour (`.unwrap_or(text_color)`, `display_list_builder.rs:1156`), so
    /// the underline changes colour halfway along.
    ///
    /// Expected value: an INVARIANT between two runs of the same render — every
    /// underlined run on the line must carry the SAME decoration colour, and that
    /// colour is the decorating box's `color` (blue, declared by the test).
    /// Destination: `src/tests/test_display_list.rs`.
    #[test]
    fn a_propagated_underline_keeps_the_decorating_boxs_colour() {
        let (_, list) = build(
            r#"<p style="color: rgb(0,0,255); text-decoration: underline">
                 plain <span style="color: rgb(255,0,0)">red</span>
               </p>"#);

        let deco: Vec<_> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, decoration, .. } if decoration.underline =>
                Some((text.clone(), decoration.color)),
            _ => None,
        }).collect();
        assert!(deco.len() >= 2,
            "expected an underlined run for both the plain text and the span, got {deco:?}");
        for (text, c) in &deco {
            assert_eq!((c.r, c.g, c.b), (0, 0, 255),
                "the underline is the <p>'s decoration, so it is blue on every run it \
                 crosses; run {text:?} drew it as rgb({},{},{})", c.r, c.g, c.b);
        }
    }

    /// Nothing in css-fonts-4 §2.4 exempts right-to-left scripts from
    /// `font-style`. `display_list_builder.rs:1126-1129` computes
    /// `let effective_font_style = if chunk.rtl { FontStyle::Normal } else {
    /// style_ref.font_style }`, and `chunk.rtl` is `(vs.level & 1) != 0`
    /// (`display_list_builder.rs:930`) — any run the bidi algorithm resolved to an
    /// odd level. So italic silently disappears on Hebrew and Arabic while
    /// surviving on the Latin text in the same paragraph.
    ///
    /// Expected value: `1` — the builder's own encoding of `FontStyle::Italic`
    /// (`display_list.rs:41`: 0=normal, 1=italic, 2=oblique). The Hebrew letters
    /// are needed because `chunk.rtl` follows the resolved bidi LEVEL, not the
    /// `dir` attribute: Latin inside `dir=rtl` stays at an even level.
    /// Destination: `src/tests/test_display_list.rs`.
    #[test]
    fn italic_survives_on_a_right_to_left_run() {
        let (_, list) = build(
            "<p style=\"font-style: italic; font-size: 20px\">\u{05E9}\u{05DC}\u{05D5}\u{05DD}</p>");

        let styles: Vec<u8> = list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, font_style, .. } if text.contains('\u{05E9}') => Some(*font_style),
            _ => None,
        }).collect();
        assert!(!styles.is_empty(), "the Hebrew run must produce a Text command");
        for st in styles {
            assert_eq!(st, 1,
                "`font-style: italic` applies to RTL runs too; the builder forced \
                 FontStyle::Normal for chunk.rtl and emitted font_style={st}");
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_render.rs
    //
    // (that file already has `fn render_html(html:&str,w:u32,h:u32) -> Pixmap`
    //  and `fn pixel(pm:&Pixmap,x:u32,y:u32) -> (u8,u8,u8,u8)`.)
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-text-decor-4 §2.8: `text-underline-offset` offsets the underline from
    /// its zero position by a `<length>` (or a percentage of 1em).
    /// `apply_text_underline_offset` (`property_defs.rs:973`) parses and stores
    /// it, `apply.rs:256` assigns it and `copy_text_underline_offset` inherits it
    /// — but the only underline-positioning code in the crate hardcodes
    /// `let offset = thickness * 2.0; // approximate text-underline-offset`
    /// (`display_list_replay.rs:1326`) and never reads
    /// `style.text.text_underline_offset`, so the property has no effect at all.
    ///
    /// Expected value: an INVARIANT between two of the engine's OWN renders —
    /// nothing is compared against a browser and no glyph metric is assumed. The
    /// underline is painted red on white so it can be found by colour; a 24px
    /// offset must push it at least 12px lower than a 0px offset. Half the
    /// declared offset is the tolerance, so nothing here depends on where the
    /// engine puts the zero-offset underline.
    /// Destination: `src/tests/test_render.rs`.
    #[test]
    fn text_underline_offset_moves_the_underline() {
        fn lowest_red_row(pm: &tiny_skia::Pixmap) -> Option<u32> {
            let mut found = None;
            for y in 0..pm.height() {
                for x in 0..pm.width() {
                    let (r, g, b, a) = pixel(pm, x, y);
                    if a > 128 && r > 180 && g < 80 && b < 80 { found = Some(y); break; }
                }
            }
            found
        }
        let page = |off: &str| format!(
            r#"<body style="margin:0;background:#fff">
                 <p style="margin:0;font-size:20px;color:#000;text-decoration:underline;
                           text-decoration-color:rgb(255,0,0);text-underline-offset:{off}">Hxy</p>
               </body>"#);

        let base = render_html(&page("0px"), 200, 200);
        let moved = render_html(&page("24px"), 200, 200);

        let y0 = lowest_red_row(&base).expect("the 0px render must paint a red underline");
        let y1 = lowest_red_row(&moved).expect("the 24px render must paint a red underline");
        assert!(y1 >= y0 + 12,
            "`text-underline-offset: 24px` must push the underline down; it sat at y={y0} \
             with offset 0 and y={y1} with offset 24px");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → NOT YET COMPILABLE — written against the API the fix must add
    //
    // ⛔ These two do NOT compile against the crate as it stands: `FontFaceDecl`
    // (`css/font_face.rs:12`) has exactly four fields — `family`, `src`, `weight`,
    // `style` — and there is no way to observe a dropped descriptor through
    // today's public surface. Asserting on a `format!("{:?}", face)` substring
    // would compile, but it would be checking a derived-Debug incidental rather
    // than the spec's answer, so it is not done here. Move each of these into
    // `src/tests/test_css.rs` at the same time as the field it names.
    // ═══════════════════════════════════════════════════════════════════════════

    /// css-fonts-4 §4.5 (`unicode-range`), §4.11 (`size-adjust`,
    /// `ascent-override`, `descent-override`, `line-gap-override`) and §4.9
    /// (`font-display`) are all `@font-face` descriptors.
    /// `extract_font_faces_cleaned`'s `match prop.as_str()`
    /// (`css/animation.rs:353-362`) has arms for `font-family`, `src`,
    /// `font-weight` and `font-style` and a bare `_ => {}` for the rest.
    /// A Google Fonts stylesheet distinguishes one face per script subset ONLY by
    /// `unicode-range`; with the ranges gone every subset becomes an unrestricted
    /// face of the same family and Latin text can be shaped from the Cyrillic
    /// subset, i.e. tofu.
    ///
    /// Expected values: the descriptor values the test itself declared — the
    /// question is only whether they survive parsing.
    /// Destination: `src/tests/test_css.rs`, once `FontFaceDecl` carries them.
    #[test]
    fn font_face_descriptors_survive_parsing() {
        let mut faces: Vec<crate::css::FontFaceDecl> = Vec::new();
        crate::css::extract_font_faces(r#"
            @font-face {
              font-family: "Sub";
              src: url(sub.woff2) format("woff2");
              unicode-range: U+0000-00FF, U+0131;
              font-display: swap;
              size-adjust: 105%;
              ascent-override: 90%;
              descent-override: 22%;
            }"#, &mut faces);
        assert_eq!(faces.len(), 1, "one @font-face rule");
        let f = &faces[0];
        assert_eq!(f.unicode_range.as_deref(), Some("U+0000-00FF, U+0131"),
            "css-fonts-4 §4.5: the unicode-range descriptor must be retained");
        assert_eq!(f.display.as_deref(), Some("swap"),
            "css-fonts-4 §4.9: the font-display descriptor must be retained");
        assert_eq!(f.size_adjust.as_deref(), Some("105%"),
            "css-fonts-4 §4.11: the size-adjust descriptor must be retained");
        assert_eq!(f.ascent_override.as_deref(), Some("90%"),
            "css-fonts-4 §4.11: the ascent-override descriptor must be retained");
        assert_eq!(f.descent_override.as_deref(), Some("22%"),
            "css-fonts-4 §4.11: the descent-override descriptor must be retained");
    }
}
