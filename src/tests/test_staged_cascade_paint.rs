//! Regressions first staged in `data/wcdoc/gaptests/` (cascade, layers and
//! conditionals; paint and colour). Each gap had been fixed in the engine
//! before its staged test moved here (2026-10-27), so these did not fail first.

mod cascade_and_conditionals {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::{PseudoElement, Stylesheet, apply_property, parse_declarations, parse_length_checked,
        parse_selector, parse_stylesheet, parse_color, parse_length};
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    // Staged gap tests — cascade, layers, and conditionals.
    //
    // See `../gaptests/README.md` for the workflow. Not compiled by this crate;
    // written to be pasted verbatim into `src/tests/test_css.rs`, whose
    // conventions (`parse_and_layout`, `find_box`, `crate::Renderer::new()` +
    // `load_html`, `apply_property`/`style_with`, `evaluate_media`,
    // `parse_stylesheet`) it follows exactly. Each gap is recorded in
    // `../cssgaps.md` under "Cascade, layers, conditionals, variables".
    //
    // use crate::css::{parse_declarations, parse_stylesheet, parse_selector, apply_property, Stylesheet, PseudoElement};
    // use crate::types::*;
    // use super::harness::*;

    // ── Gap: `@layer` is sorted ABOVE origin ────────────────────────────────────
    // cssgaps.md: "`@layer` is sorted ABOVE origin, so a layered author rule
    // loses to the UA sheet." — cascade.rs:602, rule.rs:37
    //
    /// CSS Cascade 5 §6.4: origin (UA < user < author) is compared BEFORE layer
    /// order — layers only break ties WITHIN one origin. So an author rule in
    /// ANY layer, even the very first one declared, still beats every UA rule.
    ///
    /// `cascade.rs:602` sorts matched rules by `(layer_rank, specificity)` with
    /// `layer_rank` primary and NO origin term at all — origin only shows up
    /// indirectly, folded into `specificity` via `AUTHOR_ORIGIN_BOOST`
    /// (`rule.rs:37`). An unlayered UA rule gets the default `layer_rank =
    /// u32::MAX` (same value used for "unlayered", which is supposed to mean
    /// "beats every layer"), so it sorts AFTER any layered author rule and wins
    /// the cascade — even though origin should have settled this before layers
    /// were ever consulted. This is exactly the Tailwind `preflight` pattern:
    /// `@layer base { ul { padding-left: 0 } }` is meant to zero out list
    /// indentation, but loses to the UA sheet's `ol, ul, menu { padding-left:
    /// 40px }` (`ua_sheet.rs:109`).
    #[test]
    fn a_layered_author_rule_still_beats_the_ua_sheet() {
        let doc = parse_and_layout(
            "<style>@layer base { ul { padding-left: 0 } }</style><ul id=a></ul>",
            800.0,
        );
        let a = find_box(&doc.root, &|b| b.attributes.get("id").map(|v| v == "a").unwrap_or(false))
            .unwrap();
        assert_eq!(
            a.style.spacing.padding_left,
            CssLength::Zero,
            "an author rule in `@layer base` must still beat the UA sheet's `ul, ol, menu {{ \
             padding-left: 40px }}` — origin outranks layer order (CSS Cascade 5 §6.4) — got {:?}",
            a.style.spacing.padding_left
        );
    }

    // ── Gap: `@supports` is never evaluated ─────────────────────────────────────
    // cssgaps.md: "`@supports` is never evaluated — every block is spliced in
    // unconditionally." — parser.rs:98
    //
    /// CSS Conditional Rules 3 §2: an `@supports` block only applies when its
    /// condition is true. `parse_stylesheet_inner` (`parser.rs:98`) has a comment
    /// admitting it "assume[s] all features are supported" and splices the inner
    /// rules in regardless — there is no condition parser at all. A page that
    /// feature-detects with `@supports (nonexistent-prop: 1) { body { display:
    /// none } }` (a common "hide until JS/CSS support confirmed" idiom, inverted
    /// here so a plainly unsupported property proves the point) gets blanked on
    /// every engine, supporting or not.
    #[test]
    fn supports_with_an_unsupported_condition_does_not_apply() {
        let doc = parse_and_layout(
            "<style>@supports (nonexistent-prop: 1) { body { display: none } }</style>\
             <body id=b><p>text</p></body>",
            800.0,
        );
        let b = find_box(&doc.root, &|w| w.tag == "body").unwrap();
        assert_ne!(
            b.style.box_.display,
            Display::None,
            "`@supports (nonexistent-prop: 1)` is false — its block must not apply, but body.display \
             came out {:?}",
            b.style.box_.display
        );
    }

    // ── Gap: `!important` does not reverse layer order ──────────────────────────
    // cssgaps.md: "`!important` does not reverse layer order (earliest layer
    // should win)." — cascade.rs:700-717
    //
    /// CSS Cascade 5 §6.4.4: for IMPORTANT declarations, layer order REVERSES —
    /// the EARLIEST layer wins, opposite of normal declarations where the latest
    /// layer wins. `cascade.rs`'s important pass (~line 700) walks `matched` —
    /// which is sorted ascending by `(layer_rank, specificity)` for the NORMAL
    /// pass — in that same order for importants too, with no reversal. So the
    /// later-declared layer's `!important` is applied last and wins, exactly as
    /// if it were a normal declaration, instead of losing to the earlier layer.
    #[test]
    fn important_declarations_reverse_layer_order_earliest_wins() {
        let mut r = crate::Renderer::new();
        let d = r.load_html(
            "<style>@layer base, over;\
             @layer over { div { color: green !important } }\
             @layer base { div { color: red !important } }</style>\
             <div id=a>x</div>",
            800.0,
        );
        fn find<'a>(n: &'a crate::WebCore, id: &str) -> Option<&'a crate::WebCore> {
            if n.attributes.get("id").map(|v| v == id).unwrap_or(false) {
                return Some(n);
            }
            n.children.iter().find_map(|c| find(c, id))
        }
        let a = find(&d.root, "a").unwrap();
        assert_eq!(
            a.style.text.color,
            crate::types::Color::rgb(255, 0, 0),
            "`base` is declared BEFORE `over`, so for `!important` declarations `base` (the earliest \
             layer) must win — got {:?}, which is `over`'s colour, i.e. the NORMAL-declaration order \
             was used instead of the reversed one",
            a.style.text.color
        );
    }

    // ── Gap: an anonymous `@layer { … }` is indistinguishable from unlayered ────
    // cssgaps.md: "An anonymous `@layer { … }` is indistinguishable from
    // unlayered, so it wins on source order instead of losing to unlayered
    // rules." — parser.rs:107-110
    //
    /// CSS Cascade 5 §6.4.2: `@layer { … }` (no name) still creates a real,
    /// distinct layer — it is just anonymous, with a generated unique internal
    /// name. It must still lose to every unlayered normal declaration.
    ///
    /// `parser.rs`'s `@layer` block handler takes the header text after `@layer`
    /// as the name verbatim, giving `""` for the anonymous form, and only
    /// assigns `r.layer = name` when `r.layer.is_empty()`. An empty `layer`
    /// string is exactly what an unlayered rule also has (`layer_rank` treats
    /// `""` as `u32::MAX`, "beats everything"), so the anonymous layer is not a
    /// layer at all as far as the cascade can tell — it ties with real unlayered
    /// rules and the winner falls back to source order.
    #[test]
    fn anonymous_layer_still_loses_to_an_unlayered_rule() {
        let mut r = crate::Renderer::new();
        let d = r.load_html(
            // The unlayered rule is written FIRST and the anonymous layer SECOND,
            // so a source-order tiebreak (the bug) gives the wrong answer (red)
            // and only correct layer semantics (unlayered always wins) gives the
            // right one (green).
            "<style>div { color: green }\
             @layer { div { color: red } }</style>\
             <div id=a>x</div>",
            800.0,
        );
        fn find<'a>(n: &'a crate::WebCore, id: &str) -> Option<&'a crate::WebCore> {
            if n.attributes.get("id").map(|v| v == id).unwrap_or(false) {
                return Some(n);
            }
            n.children.iter().find_map(|c| find(c, id))
        }
        let a = find(&d.root, "a").unwrap();
        assert_eq!(
            a.style.text.color,
            crate::types::Color::rgb(0, 128, 0),
            "an unlayered rule must beat a rule in an ANONYMOUS `@layer {{ }}` too, regardless of \
             source order — got {:?}",
            a.style.text.color
        );
    }

    // ── Gap: nested layer names aren't qualified ────────────────────────────────
    // cssgaps.md: "Nested layer names aren't qualified — `@layer framework {
    // @layer base {…} }` collapses into a top-level `base`." — parser.rs:103-118
    //
    /// CSS Cascade 5 §6.4.1: a nested `@layer name { … }` is qualified by its
    /// ancestor layers with `.` — `@layer framework { @layer base { … } }`
    /// declares `framework.base`, a name distinct from any top-level `base`
    /// layer.
    ///
    /// The recursive descent in `parser.rs` resolves each `@layer name { … }`
    /// block's name from its own header only, with no parent-layer context
    /// threaded through the recursive `parse_stylesheet_inner` call. The result
    /// is unqualified: the inner block's rules get `layer == "base"`, and when
    /// that bubbles up to the outer `framework` frame, `if r.layer.is_empty()`
    /// is false (it is already `"base"`), so `framework` is silently dropped
    /// entirely rather than prefixed.
    #[test]
    fn nested_layer_names_are_qualified_with_their_parent() {
        let rules = parse_stylesheet("@layer framework { @layer base { div { color: red } } }")
            .unwrap();
        let r = rules
            .iter()
            .find(|r| !r.declarations.is_empty() || !r.important_declarations.is_empty())
            .expect("the nested rule must survive parsing");
        assert_eq!(
            r.layer, "framework.base",
            "a nested `@layer base` inside `@layer framework` must be named `framework.base`, not \
             collapse into a top-level `base` — got {:?}",
            r.layer
        );
    }

    // ── Gap: `revert`/`revert-layer` map to `initial` ───────────────────────────
    // cssgaps.md: "`revert`/`revert-layer` map to `initial` instead of rolling
    // back to the previous origin — `display: revert` on a `div` gives `inline`,
    // not `block`." — rule.rs:218, apply.rs:124
    //
    /// CSS Cascade 5 §7.4: `revert` rolls a property back to the value it would
    /// have had from the next-lower origin (here: the UA sheet), NOT to the
    /// property's global initial value. For `display` on a `div` those two
    /// answers differ: the property's initial value is `inline`
    /// (`Display::default()`), but the UA sheet says `div { display: block }`.
    ///
    /// `rule.rs:218`'s value pre-parser maps `"initial" | "revert" |
    /// "revert-layer"` all to the same `CssValue::Initial`, and `apply.rs`'s
    /// `reset_to_initial` resets straight from `ComputedStyle::default()` — there
    /// is no origin tracking to revert to, so `revert` silently becomes
    /// `initial`.
    #[test]
    fn revert_rolls_back_to_the_ua_value_not_the_property_initial() {
        let doc = parse_and_layout(
            "<style>div { display: none } div { display: revert }</style><div id=a>x</div>",
            800.0,
        );
        let a = find_box(&doc.root, &|b| b.attributes.get("id").map(|v| v == "a").unwrap_or(false))
            .unwrap();
        assert_eq!(
            a.style.box_.display,
            Display::Block,
            "`display: revert` on a `div` must roll back to the UA sheet's `div {{ display: block }}` \
             (CSS Cascade 5 §7.4), not the property's global initial value (`inline`) — got {:?}",
            a.style.box_.display
        );
    }

    // ── Gap: `background`/`border` shorthands don't reset omitted longhands ────
    // cssgaps.md: "`background`/`border` shorthands don't reset omitted
    // longhands, so `background: white` after `background: url(x.png)` leaves
    // the image painting." — property_defs.rs:1401, apply.rs:530
    //
    /// CSS Cascade 5 §2.2 / CSS Values 4 §5: setting a shorthand sets EVERY one
    /// of its longhands, resetting any the shorthand's value doesn't mention to
    /// their initial values. `background: white` therefore must reset
    /// `background-image` to `none`, not leave a previously-set url() painting
    /// underneath the new colour.
    ///
    /// `apply_background` (`property_defs.rs:1401`) only touches
    /// `background_image_url` when it finds a `url(...)` token in the value —
    /// there is no `else { s.background_image_url.clear() }` for the case where
    /// none is present, so a prior image survives an unrelated later
    /// `background:` declaration on the same element.
    #[test]
    fn background_shorthand_resets_omitted_image() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "background", "url(x.png)");
        apply_property(&mut style, "background", "white");
        assert!(
            style.background.background_image_url.is_empty(),
            "`background: white` omits `background-image`, which must reset to `none` — the image \
             from the earlier `background: url(x.png)` is still {:?}",
            style.background.background_image_url
        );
    }

    /// Same gap, the `border` shorthand: `border: 2px solid red` then a later
    /// `border: 5px` (width only) must reset `border-style` to its initial value
    /// (`none`), not leave `solid` from the earlier declaration.
    ///
    /// `apply_border_shorthand` (`apply.rs:530`) walks the value's tokens and
    /// only assigns `border_*_style`/`border_*_color`/`border_*_width` for the
    /// tokens it actually finds — nothing resets the ones a shorter shorthand
    /// omits.
    #[test]
    fn border_shorthand_resets_omitted_style() {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "border", "2px solid red");
        apply_property(&mut style, "border", "5px");
        assert_eq!(
            style.border.border_top_width,
            CssLength::Px(5.0),
            "the width from the second declaration must apply"
        );
        assert_eq!(
            style.border.border_top_style,
            BorderStyle::None,
            "`border: 5px` omits the style keyword, which must reset to its initial value (`none`) — \
             `solid` from the earlier `border: 2px solid red` must not survive, got {:?}",
            style.border.border_top_style
        );
    }

    // ── Gap: `@scope` rules are silently dropped ────────────────────────────────
    // cssgaps.md: "`@scope` rules are silently dropped, not merely unscoped." —
    // parser.rs:118
    //
    /// CSS Cascade 6 defines `@scope (...) { ... }` to limit a rule's matching to
    /// a subtree. webcore has no `@scope` handling in `parse_stylesheet_inner` at
    /// all — it falls into the catch-all "`@keyframes`, `@font-face`, etc. — skip
    /// the block" branch, so the rules inside are not merely applied unscoped
    /// (already a compliance gap) but **discarded entirely**: `@scope (.card) {
    /// p { color: red } }` styles nothing anywhere on the page, not even inside
    /// `.card`.
    #[test]
    fn at_scope_rules_are_not_silently_dropped() {
        let doc = parse_and_layout(
            "<style>@scope (.card) { p { color: rgb(255, 0, 0) } }</style>\
             <div class=card><p id=a>x</p></div>",
            800.0,
        );
        let a = find_box(&doc.root, &|b| b.attributes.get("id").map(|v| v == "a").unwrap_or(false))
            .unwrap();
        assert_eq!(
            a.style.text.color,
            crate::types::Color::rgb(255, 0, 0),
            "a rule inside `@scope (.card) {{ }}` must still reach a `<p>` inside `.card` — it is \
             being dropped entirely rather than merely applied unscoped, got {:?}",
            a.style.text.color
        );
    }

    // ── Gap: `@media` two-sided range syntax fails open ─────────────────────────
    // cssgaps.md: "`@media` range syntax fails OPEN: `(768px <= width <=
    // 1024px)` matches at every viewport because only a leading `width`/`height`
    // token is recognised." — media_query.rs:150-156
    //
    /// Media Queries 4 §2 (also verified against Chrome): the two-sided range
    /// form `(768px <= width <= 1024px)` matches viewports where `768px <= vw <=
    /// 1024px`, and nothing else.
    ///
    /// `evaluate_media` (`media_query.rs`) only ever checks `lower.strip_prefix
    /// ("width")` / `strip_prefix("height")` etc. — it requires the feature name
    /// to be the FIRST token. A two-sided range puts a length first
    /// (`"768px <= width <= 1024px"`), so none of the `strip_prefix` checks
    /// match and the condition falls all the way through to the final `// Unknown
    /// feature — fail-open` `true`, matching every viewport unconditionally.
    #[test]
    fn media_two_sided_range_is_bounded_both_ways() {
        use crate::css::evaluate_media;
        let cond = "(768px <= width <= 1024px)";
        assert!(evaluate_media(cond, 900.0, 600.0), "900px is within [768, 1024]");
        assert!(!evaluate_media(cond, 500.0, 600.0), "500px is below the range — must NOT match");
        assert!(!evaluate_media(cond, 1200.0, 600.0), "1200px is above the range — must NOT match");
    }
}

mod paint_and_colour {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::{PseudoElement, Stylesheet, apply_property, parse_declarations, parse_length_checked,
        parse_selector, parse_stylesheet, parse_color, parse_length};
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    fn resolve(val: &CssLength, containing: f32, vw: f32) -> f32 { val.resolve_vp(16.0, containing, 16.0, vw, 600.0) }
    fn build(html: &str) -> (EngineFrame, DisplayList) {
        let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
        f.update_frame();
        let list = build_display_list(&f.doc.root, 800.0, 600.0);
        (f, list)
    }
    // Staged, fail-first tests for the paint/colour gaps recorded in
    // `../cssgaps.md` under "Values, colour, fonts" and "Backgrounds, images,
    // gradients". See `README.md` in this directory: nothing here is compiled.
    //
    // Split into two sections by destination file — paste each unchanged:
    //   - "→ test_css_values.rs"   uses `crate::css::apply_property` /
    //     `crate::css::parse_length` / `CssLength::resolve_vp`, matching that
    //     file's conventions (see `colour_keywords_are_case_insensitive`,
    //     `accent_color_does_not_overwrite_the_background`,
    //     `font_size_xxx_large_is_not_zero`, `clamp_with_calc`).
    //   - "→ test_display_list.rs" uses the `build(html) -> (EngineFrame,
    //     DisplayList)` helper and matches on `PaintCmd`, matching that file's
    //     `box_shadow_produces_command` / `a_second_background_layer_does_not_
    //     corrupt_the_first` / `render_display_list_produces_colored_pixels`.

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_css_values.rs
    //
    // (that file already has, at the top:
    //    use crate::types::CssLength;
    //    use crate::css::parse_length;
    //    fn resolve(val: &CssLength, containing: f32, vw: f32) -> f32 {
    //        val.resolve_vp(16.0, containing, 16.0, vw, 600.0)
    //    }
    //  — reused below where the fixed vh=600 in that helper doesn't matter.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Modern colour syntax (cssgaps.md row 2) ──────────────────────────────────

    /// css-color-4 §7–§10 and css-color-5 §3: `oklch()`, `oklab()`, `lab()`,
    /// `lch()`, `hwb()`, `color()` and `color-mix()` are all valid `<color>`
    /// productions with a defined mapping into the sRGB gamut. `parse_color`
    /// (`value_parse.rs:282`-`513`) has no branch for any of them — the function
    /// ends after the `hsl(...)` arm — so each returns `None`, the declaration is
    /// dropped, and the element keeps whatever colour it already had.
    /// **Tailwind v4 emits `oklch()` for its entire default palette**, so every
    /// one of those utility classes is currently a silent no-op.
    ///
    /// Expected sRGB bytes are ground truth read from real Chrome
    /// (152.0.7977.82, headless: `--remote-debugging-port=9241
    /// --disable-gpu --user-data-dir=/tmp/kchrome-gap2`), not computed by hand —
    /// css-color-4's oklab/oklch/lab/lch matrices are easy to get subtly wrong.
    /// Method: a 1×1 `<canvas>`, `ctx.fillStyle = <value>` then
    /// `ctx.fillRect(0,0,1,1)`, then `ctx.getImageData(0,0,1,1).data` — this
    /// forces the browser's real colour-space conversion into concrete sRGB
    /// bytes, unlike `getComputedStyle().color`, which serializes oklch/oklab/
    /// lab/lch/color() back into their own notation and only converts hwb() to
    /// rgb(). Allow ±2 per channel for rounding.
    #[test]
    fn modern_colour_syntax_parses() {
        for (input, expect) in [
            ("oklch(0.7 0.15 30)",                     (237u8, 118u8, 101u8)),
            ("oklch(62.8% 0.25768 29.23)",             (255,     0,     0)), // canonical oklch red
            ("oklab(0.7 0.1 0.1)",                     (229,   127,    78)),
            ("lab(50% 40 59.5)",                       (191,    87,     0)),
            ("lch(52.2% 72.2 50)",                     (205,    86,    26)),
            ("hwb(120 20% 30%)",                       ( 51,   179,    51)),
            ("color(srgb 1 0 0)",                      (255,     0,     0)),
            ("color-mix(in srgb, red 50%, blue 50%)",  (128,     0,   128)),
        ] {
            let mut s = crate::types::ComputedStyle::default();
            // Sentinel: default `color` is black, and none of the expected
            // values are black, so a dropped declaration is unambiguous.
            crate::css::apply_property(&mut s, "color", input);
            let c = s.text.color;
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 2;
            assert!(close(c.r, expect.0) && close(c.g, expect.1) && close(c.b, expect.2),
                "color: {input} should resolve to rgb{:?} (+/-2), got rgb({},{},{})",
                expect, c.r, c.g, c.b);
        }
    }

    // ── opacity (cssgaps.md row "opacity rejects 50%/calc()") ───────────────────

    /// css-color-4 §14: `<alpha-value>` is a `<number>` **or** a `<percentage>`
    /// (the two are declared equivalent, `50%` == `0.5`), and `calc()` of either
    /// is a normal value. `apply_opacity` (`property_defs.rs:496`) does
    /// `v.parse::<f32>()` on the raw string, which fails on anything containing
    /// `%` or `calc(`, and silently falls back to fully opaque (1.0) via
    /// `unwrap_or(1.0)`.
    #[test]
    fn opacity_accepts_percentage_and_calc() {
        for (input, expect) in [("50%", 0.5f32), ("calc(0.5)", 0.5f32), ("calc(50%)", 0.5f32)] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "opacity", input);
            assert!((s.effects.opacity - expect).abs() < 0.01,
                "opacity: {input} should resolve to {expect}, got {}", s.effects.opacity);
        }
    }

    // ── calc() gaps (cssgaps.md rows under "Values, colour, fonts") ─────────────

    /// css-values-4 §10.6: `Product` is `<calc-value> [ '*' <calc-value> ]*` —
    /// multiplication commutes, so a leading scalar must work exactly like a
    /// trailing one. `parse_calc_tree_multiplicative` (`calc.rs:69`-`100`) finds
    /// the `*` and only accepts a bare scalar on the RIGHT
    /// (`rhs_str.parse::<f32>()`); with the scalar on the left, that parse fails
    /// and the code falls through to `parse_calc_tree_atom` on the WHOLE
    /// expression `"2 * min(50%, 300px)"`, which `parse_length` cannot parse and
    /// answers `CssLength::Auto` — silently 0 (`CssLength::Auto => 0.0`,
    /// `length.rs:129`).
    #[test]
    fn calc_multiplication_by_a_leading_scalar_is_not_zero() {
        let containing = 800.0;
        let vw = 1024.0;
        let left  = resolve(&parse_length("calc(2 * min(50%, 300px))"), containing, vw);
        let right = resolve(&parse_length("calc(min(50%, 300px) * 2)"), containing, vw);
        // min(50%, 300px) of an 800px containing block is min(400,300) = 300px; * 2 = 600px.
        assert_eq!(right, 600.0, "sanity: the scalar-on-the-right form must still work");
        assert_eq!(left, right,
            "calc(2 * min(...)) should equal calc(min(...) * 2) — multiplication commutes; got {left} vs {right}");
    }

    /// css-values-4 §6.1.2: `vmin` is "the smaller of vw and vh", the SAME
    /// definition whether or not it appears inside `calc()`. The coefficient-
    /// based calc parser has no vmin/vmax coefficient slot and reuses the `vw`
    /// slot for `CssLength::Vmin`/`Vmax` (`calc.rs:294`-`309`, the `Vmin(v) |
    /// Vmax(v) => c[4] = v` arm — the comment there already admits it is the
    /// wrong axis). With only that one coefficient non-zero, `parse_calc`
    /// (`calc.rs:36`-`43`) collapses the whole `calc(50vmin)` to plain
    /// `CssLength::Vw(50.0)`, which then resolves against `vw` alone instead of
    /// `min(vw, vh)` — the SAME textual length gives two different answers
    /// depending only on whether it's spelled inside `calc()`.
    #[test]
    fn calc_vmin_resolves_against_the_smaller_axis_like_bare_vmin() {
        let viewport_w = 1024.0;
        let viewport_h = 600.0; // the smaller axis
        let bare_px = parse_length("50vmin").resolve_vp(16.0, 0.0, 16.0, viewport_w, viewport_h);
        let calc_px = parse_length("calc(50vmin)").resolve_vp(16.0, 0.0, 16.0, viewport_w, viewport_h);
        assert_eq!(bare_px, 300.0, "sanity: 50vmin of a 1024x600 viewport is min(1024,600)*0.5 = 300px");
        assert_eq!(calc_px, bare_px,
            "calc(50vmin) disagreed with bare 50vmin: {calc_px}px vs {bare_px}px");
    }

    /// css-values-4 §5.1 / css-syntax-3: a `calc()` component in a unit the
    /// engine does not understand does not parse as a length at all — folding it
    /// in as if it were pixels is not a conforming fallback. The coefficient-
    /// based calc term parser's catch-all (`calc.rs:308`, `_ => c[1] = num`)
    /// reads the numeric part of `"1lh"` as `"1"` and adds it to the px
    /// coefficient as though the unit were absent — so `calc(1lh + 2px)`
    /// silently becomes 3px instead of leaving the declaration invalid.
    ///
    /// Two cases, because `lh`'s own fix is ambiguous: `parse_length` may grow a
    /// real `lh`/`rlh` arm (they're legitimate CSS Values 4 units — cssgaps.md
    /// lists them only as the example that currently triggers the bug), in which
    /// case `calc(1lh + 2px)` should correctly resolve against the line box
    /// rather than stay invalid, and the first case below would need reworking.
    /// `zz` is not a CSS unit under any fix and pins the general rule
    /// unambiguously: a calc() with a component in a unit `parse_length` cannot
    /// ever recognise must not silently overwrite a value that DID parse.
    #[test]
    fn calc_does_not_silently_treat_an_unknown_unit_as_pixels() {
        for bad in ["calc(1qq + 2px)", "calc(1zz + 2px)"] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "width", "50px");
            crate::css::apply_property(&mut s, "width", bad);
            let px = s.box_.width.resolve(16.0, 0.0, 16.0);
            assert_eq!(px, 50.0,
                "a calc() containing an unsupported unit must not silently overwrite a valid `width: 50px` (from {bad:?}); got {px}px");
        }
    }

    // ── font-weight bolder/lighter (cssgaps.md row) ──────────────────────────────

    /// css-fonts-4 §2.2's relative-weight table recomputes from the INHERITED
    /// weight, not a flat 700/300: from 400 (normal), `lighter` is 100; from 700
    /// (bold), `bolder` is 900. `apply_font_weight` (`property_defs.rs:520`)
    /// hardcodes `"bolder" => FontWeight::Value(700)` and `"lighter" =>
    /// FontWeight::Value(300)` regardless of what `s.font_weight` (the inherited
    /// value already sitting in the style being mutated) was.
    #[test]
    fn font_weight_bolder_and_lighter_use_the_inherited_relative_table() {
        let mut normal = crate::types::ComputedStyle::default();
        normal.font.font_weight = crate::types::FontWeight::Value(400);
        crate::css::apply_property(&mut normal, "font-weight", "lighter");
        assert_eq!(normal.font.font_weight.value(), 100,
            "lighter from 400 should be 100, got {}", normal.font.font_weight.value());

        let mut bold = crate::types::ComputedStyle::default();
        bold.font.font_weight = crate::types::FontWeight::Value(700);
        crate::css::apply_property(&mut bold, "font-weight", "bolder");
        assert_eq!(bold.font.font_weight.value(), 900,
            "bolder from 700 should be 900, got {}", bold.font.font_weight.value());
    }

    // ── background-repeat: space/round (cssgaps.md row) ──────────────────────────

    /// css-backgrounds-3 §2.4 defines `space` and `round` as `<repeat-style>`
    /// keywords alongside `repeat`/`no-repeat`/`repeat-x`/`repeat-y`. The
    /// `BackgroundRepeat` enum (`types/computed_style.rs:422`) only has variants
    /// for the latter four, so `apply_background_repeat` (`property_defs.rs:
    /// 1533`) falls back to `Repeat` for both unrecognised keywords — a `space`
    /// background silently tiles edge-to-edge with no gaps, and `round` silently
    /// tiles instead of stretching tiles to fit exactly.
    ///
    /// Asserted via `{:?}` rather than the enum variant directly, because the
    /// variants (`Space`/`Round`) don't exist yet — adding them IS the fix, and
    /// this file is not compiled (see `README.md`), so it can name them ahead of
    /// time without breaking a build.
    #[test]
    fn background_repeat_space_and_round_are_distinct_from_repeat() {
        for (input, expect_debug) in [("space", "Space"), ("round", "Round")] {
            let mut s = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut s, "background-repeat", input);
            assert_eq!(format!("{:?}", s.background.background_repeat), expect_debug,
                "background-repeat: {input} should be a distinct {expect_debug} variant, got {:?}",
                s.background.background_repeat);
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_display_list.rs
    //
    // (that file already has, at the top:
    //    use crate::frame::EngineFrame;
    //    use crate::html::parse_html;
    //    use crate::renderer::display_list::{PaintCmd, DisplayList};
    //    use crate::renderer::display_list_builder::{build_display_list, build_display_list_full};
    //    fn build(html: &str) -> (EngineFrame, DisplayList) { ... }
    //  — reused below.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Multiple background layers (cssgaps.md "Backgrounds, images, gradients") ─

    /// css-backgrounds-3 §2.2: `background-image` (and the `background`
    /// shorthand) accept a comma-separated list of LAYERS; each paints as its
    /// own image, later layers composited on top of earlier ones. `ComputedStyle`
    /// has exactly one `gradient_type`/`gradient_stops` slot
    /// (`types/computed_style.rs:127`-`341`), so `apply_gradient` (`apply.rs:
    /// 869`-`877`) explicitly keeps only the first layer that contains a
    /// gradient and drops the rest — the display list builder can therefore
    /// never emit more than one `Gradient` command for a box no matter how many
    /// layers were declared.
    ///
    /// (`a_second_background_layer_does_not_corrupt_the_first` in
    /// `test_display_list.rs` already documents that the SECOND layer is the one
    /// that's dropped; this test asserts the actual spec requirement — that BOTH
    /// layers paint — rather than accepting the drop.)
    #[test]
    fn multiple_background_layers_each_paint() {
        let (_, list) = build(r#"<div style="width:100px;height:50px;background:linear-gradient(red,red),linear-gradient(blue,blue)">x</div>"#);
        let gradient_count = list.commands.iter().filter(|c| matches!(c, PaintCmd::Gradient { .. })).count();
        assert_eq!(gradient_count, 2,
            "two comma-separated background layers should paint as two Gradient commands, got {gradient_count}");
    }

    // ── box-shadow: multiple shadows, and inset (cssgaps.md row) ─────────────────

    /// css-backgrounds-3 §2.2 (shadow list) / css-ui: `box-shadow` takes a
    /// comma-separated list of `<shadow>`s, each painted independently, closest
    /// on top. `ComputedStyle.box_shadow` is `Option<BoxShadow>` — ONE shadow,
    /// not a list (`types/computed_style.rs:195`) — and `apply_box_shadow`
    /// (`property_defs.rs:1623`) never splits `v` on commas at all: it feeds the
    /// whole string to `parse_shadow_value`, which tokenises on whitespace only
    /// (`split_paren_aware`, `apply.rs:665`, no `,` handling) and to a second,
    /// independent whitespace split for the spread number
    /// (`property_defs.rs:1627`). For `"0 0 5px red, 0 0 10px blue"` the trailing
    /// comma glues onto `"red,"`, which then fails BOTH the colour parse and the
    /// number parse and is silently dropped, so the two shadows' numbers get
    /// merged into one bogus shadow (offsets from the first, colour from the
    /// last colour token that did parse).
    #[test]
    fn comma_separated_box_shadows_each_paint() {
        let (_, list) = build(r#"<div style="width:100px;height:50px;box-shadow: 0 0 5px red, 0 0 10px blue">x</div>"#);
        let count = list.commands.iter().filter(|c| matches!(c, PaintCmd::BoxShadow { .. })).count();
        assert_eq!(count, 2,
            "two comma-separated box-shadows should paint as two BoxShadow commands, got {count}");
    }

    /// css-backgrounds-3 §2.2: `inset` paints the shadow INSIDE the border edge,
    /// clipped to the padding box — it must still be visible. The display list
    /// builder does push a `PaintCmd::BoxShadow { inset: true, .. }`
    /// (`display_list_builder.rs:529`-`538`), but the replayer only draws the
    /// non-inset branch — `PaintCmd::BoxShadow { .. }` in
    /// `display_list_replay.rs:340`-`355` wraps its entire fill in `if !inset {
    /// ... }` with no `else`, so an inset shadow reaches paint and draws
    /// literally nothing.
    #[test]
    fn inset_box_shadow_paints_inside_the_box() {
        // A 50px inset spread on a 100x100 box covers the whole interior, so the
        // centre pixel should be tinted red under the spec's definition of
        // `inset` — the bug leaves it at the white background instead.
        //
        // Checked as a red-minus-green DIFFERENTIAL, not an absolute colour: the
        // existing (non-inset) paint path softens the shadow to 50% alpha
        // (`c.a = (c.a as f32 * 0.5) as u8; // soften`, `display_list_replay.rs`
        // just above the `if !inset` guard), and a correct inset fix will
        // plausibly share that softening. Red over white at 50% alpha is
        // rgb(255,191,191) roughly — `r` stays near 255 while `g`/`b` drop — so
        // `r - g` is a large positive number whether the fix paints at full or
        // half alpha, and is exactly 0 while nothing is painted at all.
        let doc = crate::html::parse_html(r#"<div style="background: white; width: 100px; height: 100px; position: absolute; left: 10px; top: 10px; box-shadow: inset 0 0 0 50px red">x</div>"#);
        let mut f = crate::frame::EngineFrame::new(doc, 400.0, 300.0);
        f.update_frame();

        let mut pixmap = tiny_skia::Pixmap::new(400, 300).unwrap();
        let mut renderer = crate::Renderer::new();
        renderer.render(&mut f.doc, &mut pixmap, 1.0);

        let data = pixmap.data();
        let idx = (60 * 400 + 60) as usize * 4; // centre of the box
        let r = data[idx] as i32;
        let g = data[idx + 1] as i32;
        assert!(r - g > 60,
            "an inset box-shadow covering the box should tint its centre red; got rgb({},{},{})",
            data[idx], data[idx + 1], data[idx + 2]);
    }
}
