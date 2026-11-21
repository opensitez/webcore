//! Regressions first staged in `data/wcdoc/gaptests/` (transforms and
//! effects; flex, grid and multicol layout). Each gap had been fixed in the
//! engine before its staged test moved here (2026-10-27), so most did not fail
//! first; the staged backface test is superseded by `test_transforms_3d_flat`.

mod transforms_effects {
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
    fn layout_html(html: &str, width: f32) -> Document {
        let mut doc = parse_html(html);
        let mut eng = LayoutEngine::new();
        eng.viewport_h = 900.0;
        eng.layout(&mut doc, width);
        doc
    }
    fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        if node.attributes.get("id").map(|s| s.as_str()) == Some(id) { return Some(node); }
        node.children.iter().find_map(|child| find_by_id(child, id))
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
    // Staged, fail-first tests for the transform / filter / compositing / masking
    // gaps recorded in `../gapfindings/transforms_effects.md`. See `README.md` in
    // this directory: nothing here is compiled.
    //
    // Split into four sections by destination file — paste each unchanged:
    //   - "→ test_display_list.rs"  uses the `build(html) -> (EngineFrame,
    //     DisplayList)` helper and matches on `PaintCmd`, plus direct calls to the
    //     `pub` `compute_transform_matrix` from the module that file already
    //     imports (`crate::renderer::display_list_builder`).
    //   - "→ test_render.rs"        uses `render_html(html, w, h) -> Pixmap` and
    //     `pixel(&pm, x, y) -> (u8,u8,u8,u8)` (un-premultiplied), matching
    //     `render_button_bg_covers_right_padding` / `render_float_right_text_visible`.
    //   - "→ test_css.rs"           uses `apply_property` and `crate::types::*`,
    //     both already imported at the top of that file.
    //   - "→ test_hover.rs"         uses that file's `layout_html(html, width)
    //     -> Document` and `find_by_id(&WebCore, id)` helpers.
    //
    // **Source of every expected number: spec arithmetic, or an invariant between
    // two of this engine's own renders.** No browser oracle was needed for any row
    // in this set — the pixel tests assert "this changed / these two agree", never
    // an absolute colour that would depend on font metrics or a blur kernel.
    //
    // **All 21 were RUN** (2026-09-04, a scratch copy of this crate with its own
    // `CARGO_TARGET_DIR`, tests pasted into the four destination files exactly as
    // written here): they compile clean and all 21 fail. Each one's doc comment
    // records the value the current tree actually produced, next to the value the
    // spec requires.

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_display_list.rs
    //
    // (that file already has, at the top:
    //    use crate::frame::EngineFrame;
    //    use crate::html::parse_html;
    //    use crate::renderer::display_list::{PaintCmd, DisplayList};
    //    use crate::renderer::display_list_builder::{build_display_list, build_display_list_full};
    //    fn build(html: &str) -> (EngineFrame, DisplayList) { ... }
    //  — `compute_transform_matrix` is `pub` in that same module.)
    // ═══════════════════════════════════════════════════════════════════════════

    /// Build a `ComputedStyle` from declarations and ask for the matrix the
    /// element's `transform` resolves to, against an explicit reference box.
    /// Mirrors exactly what `build_for_box` does at `display_list_builder.rs:281`.
    fn tx_matrix(decls: &[(&str, &str)], w: f32, h: f32) -> [f32; 6] {
        let mut s = crate::types::ComputedStyle::default();
        for (p, v) in decls {
            crate::css::apply_property(&mut s, p, v);
        }
        crate::renderer::display_list_builder::compute_transform_matrix(&s, &crate::types::Rect::new(0.0, 0.0, w, h),
            &crate::types::TransformCtx { font_px: s.font_size_px(16.0, 16.0), ..Default::default() })
    }

    fn close6(got: [f32; 6], want: [f32; 6], eps: f32) -> bool {
        got.iter().zip(want.iter()).all(|(a, b)| (a - b).abs() <= eps)
    }

    // ── translate() percentages (gapfindings row 1) ─────────────────────────────

    /// css-transforms-1 §transform-property: `Percentages: refer to the size of
    /// reference box` — a percentage in `translate()` resolves against the box's
    /// width (X) and height (Y), and a `<length>` resolves against the element's
    /// own font size. `parse_css_transform`'s `len` closure
    /// (`transform_parse.rs:48`-`54`) resolves EVERY argument at parse time with
    /// `resolve_vp(16.0, 0.0, 16.0, 0.0, 0.0)` — containing size 0, viewport 0×0,
    /// and a font basis hardcoded to 16px — so `%` and `vw`/`vh` collapse to 0 and
    /// `em` ignores the element's `font-size`. A percentage cannot be resolved at
    /// parse time at all: the fix has to carry it to `compute_transform_matrix`,
    /// which is where the reference box exists.
    ///
    /// Expected numbers are spec arithmetic: on a 200×100 box,
    /// `translate(-50%, -50%)` is `translate(-100px, -50px)`, and at
    /// `font-size: 40px`, `translateX(2em)` is `translateX(80px)`.
    ///
    /// Real-page consequence: `position:absolute; left:50%; top:50%;
    /// transform:translate(-50%,-50%)` — the standard centring idiom for modals,
    /// tooltips and hero content — currently moves the element by (0,0), leaving
    /// every centred overlay pinned to the middle-bottom-right quadrant.
    /// Observed on the current tree (2026-09-04): the matrix comes back as the
    /// identity `[1, 0, 0, 1, 0, 0]` — the percentage translation is exactly zero.
    #[test]
    fn translate_percentages_resolve_against_the_reference_box() {
        // transform-origin 0 0 so the origin round-trip contributes exactly zero
        // and this test isolates the argument resolution.
        let m = tx_matrix(&[("transform-origin", "0 0"),
                            ("transform", "translate(-50%, -50%)")], 200.0, 100.0);
        assert!(close6(m, [1.0, 0.0, 0.0, 1.0, -100.0, -50.0], 0.01),
            "translate(-50%,-50%) on a 200x100 box is translate(-100px,-50px); got {m:?}");

        let m = tx_matrix(&[("font-size", "40px"),
                            ("transform-origin", "0 0"),
                            ("transform", "translateX(2em)")], 200.0, 100.0);
        assert!((m[4] - 80.0).abs() < 0.01,
            "translateX(2em) at font-size:40px is 80px, not a hardcoded 16px basis; got e={}", m[4]);
    }

    // ── Matrix composition (row 2) ──────────────────────────────────────────────

    /// css-transforms-1 §transform-rendering, "transformation matrix computation"
    /// step 3: *multiply* by each transform function left to right — each function
    /// is POST-multiplied onto the matrix built so far. `compute_transform_matrix`
    /// gets the rotate/skew/matrix arms right but not these two:
    ///
    ///   * `TransformOp::Translate` (`display_list_builder.rs:1625`) does
    ///     `e += tx; f += ty`, where post-multiplication requires
    ///     `e += a*tx + c*ty; f += b*tx + d*ty`;
    ///   * `TransformOp::Scale` (`display_list_builder.rs:1635`) does
    ///     `a *= sx; d *= sy`, where post-multiplication requires all four of
    ///     `a *= sx; b *= sx; c *= sy; d *= sy`.
    ///
    /// (The origin sandwich at `:1686`-`:1687` is correct — it is exactly
    /// `T(origin) · M · T(-origin)` — so `transform-origin: 0 0` here is only to
    /// keep the arithmetic readable, not to dodge a second bug.)
    ///
    /// Expected values are spec arithmetic on the 2D matrices of §mathematical-
    /// description:
    ///   R(90°) = [0, 1, -1, 0, 0, 0], T(100,0) = [1, 0, 0, 1, 100, 0]
    ///   R·T    = [0, 1, -1, 0,  a*100 + c*0,  b*100 + d*0 ] = [0,1,-1,0, 0, 100]
    ///   S(2,1) = [2, 0, 0, 1, 0, 0]
    ///   R·S    = [a*2, b*2, c*1, d*1, 0, 0]                 = [0,2,-1,0, 0,  0]
    ///
    /// Real-page consequence: `rotate(90deg) translateX(100px)` moves the element
    /// 100px to the RIGHT instead of 100px DOWN — every "rotate then push out
    /// along the new axis" construction (radial menus, tick marks on a dial,
    /// rotated badges) lands in the wrong place.
    /// Observed on the current tree (2026-09-04):
    /// `rotate(90deg) translateX(100px)` gives `[-4.37e-8, 1, -1, -4.37e-8, 100, 0]`
    /// — the box moves right instead of down.
    #[test]
    fn transform_functions_are_post_multiplied() {
        let m = tx_matrix(&[("transform-origin", "0 0"),
                            ("transform", "rotate(90deg) translateX(100px)")], 100.0, 100.0);
        assert!(close6(m, [0.0, 1.0, -1.0, 0.0, 0.0, 100.0], 0.001),
            "rotate(90deg) translateX(100px) is R*T = [0,1,-1,0,0,100] — the translation \
             must be rotated into the new coordinate system; got {m:?}");

        let m = tx_matrix(&[("transform-origin", "0 0"),
                            ("transform", "rotate(90deg) scale(2, 1)")], 100.0, 100.0);
        assert!(close6(m, [0.0, 2.0, -1.0, 0.0, 0.0, 0.0], 0.001),
            "rotate(90deg) scale(2,1) is R*S = [0,2,-1,0,0,0] — scale must multiply all \
             four of a,b,c,d, not only a and d; got {m:?}");
    }

    // ── transform-origin lengths (row 4) ────────────────────────────────────────

    /// css-transforms-1 §transform-origin-property: a `<length>` "gives a fixed
    /// length as the offset ... from the top left corner of the reference box",
    /// while a `<percentage>` is relative to the box's width/height. A single
    /// keyword sets only its own axis and the other axis stays `center`.
    ///
    /// `parse_transform_origin` returns a 0..1 FRACTION for keywords and `%` but
    /// the raw number for `px` (`transform_parse.rs:102`: `"10px"` → `10.0`) and a
    /// flat `0.5` for every other unit (`:103`), and `compute_transform_matrix`
    /// then multiplies whatever it got by the box size
    /// (`display_list_builder.rs:1618`: `rect.x + rect.w * transform_origin_x`).
    /// `transform-origin: top` also sets the HORIZONTAL fraction to 0
    /// (`parse_one` maps `"top"` to `0.0` regardless of which axis it is filling)
    /// instead of leaving it at `center`.
    ///
    /// Expected values are spec arithmetic: a 180° rotation about the point
    /// `(ox,oy)` maps `p` to `2·origin − p`, i.e. the matrix
    /// `[-1, 0, 0, -1, 2·ox, 2·oy]`. Stated through the matrix so the test says
    /// nothing about how the origin is stored.
    /// Observed on the current tree (2026-09-04): `transform-origin: 10px 10px`
    /// on a 200x200 box gives `[-1, -8.7e-8, 8.7e-8, -1, 4000, 4000]` — the origin
    /// is 200x too far out, exactly `rect.w * 10.0`.
    #[test]
    fn transform_origin_lengths_are_offsets_not_fractions() {
        // `10px 10px` on a 200x200 box: origin (10,10) -> e = f = 20.
        // The bug reads 10.0 as a fraction: ox = 200*10 = 2000 -> e = 4000.
        let m = tx_matrix(&[("transform-origin", "10px 10px"),
                            ("transform", "rotate(180deg)")], 200.0, 200.0);
        assert!(close6(m, [-1.0, 0.0, 0.0, -1.0, 20.0, 20.0], 0.01),
            "transform-origin:10px 10px is the point (10,10), so rotate(180deg) is \
             [-1,0,0,-1,20,20]; got {m:?}");

        // A single `top` keyword: vertical 0%, horizontal stays center (50%).
        // Origin (100, 0) on a 200x200 box -> e = 200, f = 0.
        let m = tx_matrix(&[("transform-origin", "top"),
                            ("transform", "rotate(180deg)")], 200.0, 200.0);
        assert!(close6(m, [-1.0, 0.0, 0.0, -1.0, 200.0, 0.0], 0.01),
            "transform-origin:top is `center top` — origin (100,0) on a 200x200 box; got {m:?}");

        // A non-px length unit is still a length: 1rem = 16px at the default root
        // font size, so origin (16,16) -> e = f = 32. The bug's `_ =>` arm returns
        // the 0.5 fraction, putting the origin at the centre.
        let m = tx_matrix(&[("transform-origin", "1rem 1rem"),
                            ("transform", "rotate(180deg)")], 200.0, 200.0);
        assert!(close6(m, [-1.0, 0.0, 0.0, -1.0, 32.0, 32.0], 0.01),
            "transform-origin:1rem 1rem is the point (16,16); got {m:?}");
    }

    // ── Stacking context / containing block predicate (row 9) ───────────────────

    /// filter-effects-1 §FilterProperty: "A computed value of other than `none`
    /// results in the creation of a stacking context the same way that CSS
    /// `opacity` does", and also "results in the creation of a containing block
    /// for absolute and fixed positioned descendants". compositing-1
    /// §mix-blend-mode: "Applying a blendmode other than `normal` to the element
    /// must establish a new stacking context", and §csscompositingrules_CSS:
    /// "Everything in CSS that creates a stacking context must be considered an
    /// 'isolated' group" — which is what `isolation: isolate` asks for on its own.
    /// css-transforms-1 §transform-rendering: a transform likewise "causes the
    /// element to establish a containing block for all descendants ... for all of
    /// its absolute-position descendants, fixed-position descendants".
    ///
    /// The builder's predicate (`display_list_builder.rs:250`-`253`) is only
    /// `z_index != 0 || opacity < 1.0 || !css_transform.ops.is_empty() ||
    /// position == Fixed`: `css_filter`, `mix_blend_mode`, `isolation` and
    /// `will_change` are all absent. And the containing block for absolutely and
    /// fixed positioned children is chosen from `position` alone
    /// (`block.rs:945`), so neither `filter` nor `transform` ever becomes one.
    ///
    /// Real-page consequence: a `position: fixed` child of a filtered or
    /// transformed panel escapes to the viewport instead of staying inside its
    /// parent, and `isolation: isolate` fails to stop a blended descendant from
    /// blending with content behind the isolating element.
    /// Observed on the current tree (2026-09-04): `filter: grayscale(1)` emits 0
    /// `BeginStackingContext` commands.
    #[test]
    fn filter_blend_isolation_and_will_change_establish_a_stacking_context() {
        for decl in ["filter: grayscale(1)",
                     "mix-blend-mode: multiply",
                     "isolation: isolate",
                     "will-change: opacity",
                     "will-change: transform",
                     "will-change: filter"] {
            let html = format!(r#"<div style="width:50px;height:50px;{decl}">x</div>"#);
            let (_, list) = build(&html);
            let n = list.commands.iter()
                .filter(|c| matches!(c, PaintCmd::BeginStackingContext { .. })).count();
            assert_eq!(n, 1, "`{decl}` must establish a stacking context, got {n} \
                              BeginStackingContext commands");
        }
    }

    /// The other half of the same row, on the layout side: `filter` (like
    /// `transform`) makes the element a containing block for all descendants, so a
    /// `position: fixed` child is laid out against the FILTERED element's padding
    /// box, not the viewport. `block.rs:945` picks the containing block from
    /// `node.style.position` alone, so the fixed child lands at the viewport
    /// origin instead.
    ///
    /// Expected number is the geometry stated in the markup: `#p` is pushed
    /// 60px right by its margin, so its padding-box left edge — and therefore
    /// `#c`'s `left: 0` — is at x = 60, not x = 0.
    /// Observed on the current tree (2026-09-04): `#c` lands at x = 0 — the
    /// viewport origin — not at its filtered parent's padding box.
    #[test]
    fn filter_establishes_a_containing_block_for_fixed_descendants() {
        let (f, _) = build(r#"<style>*{margin:0;padding:0}</style>
            <div id="p" style="margin-left:60px;width:200px;height:200px;filter:grayscale(1)">
              <div id="c" style="position:fixed;left:0;top:0;width:10px;height:10px"></div>
            </div>"#);
        fn find<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
            if n.attributes.get("id").map(|s| s.as_str()) == Some(id) { return Some(n); }
            n.children.iter().find_map(|c| find(c, id))
        }
        let c = find(&f.doc.root, "c").expect("#c must exist");
        assert!((c.layout.border_rect.x - 60.0).abs() < 1.0,
            "a position:fixed child of a filtered element resolves left:0 against that \
             element's padding box (x=60), not the viewport; got x={}", c.layout.border_rect.x);
    }

    // ── Invalid transform lists (row 12) ────────────────────────────────────────

    /// css-transforms-1 §transform-property: `<transform-list> =
    /// <transform-function>+`. A list containing a function the UA cannot parse
    /// does not match the grammar, so the whole declaration is invalid and is
    /// dropped — the element renders untransformed. `parse_css_transform`'s match
    /// ends with `_ => {}` (`transform_parse.rs:87`), which discards the offending
    /// function and KEEPS the ones it understood, producing a partially-applied
    /// transform that is more wrong than none at all.
    ///
    /// The parser has no arm for `skew()` (the two-argument form of
    /// css-transforms-1 §two-d-transform-functions), nor for any of
    /// css-transforms-2 §three-d-transform-functions.
    ///
    /// Expected values are spec arithmetic: `skew(ax, ay)` is
    /// `[1, tan(ay), tan(ax), 1, 0, 0]`; an invalid declaration leaves the
    /// identity matrix.
    /// Observed on the current tree (2026-09-04): `skew(10deg, 20deg)` yields the
    /// identity (no arm for it), so the first assert is the one that fires; the
    /// partial-application case behind it is unmeasured but reads the same way.
    #[test]
    fn an_unsupported_transform_function_invalidates_the_declaration() {
        // Valid two-argument skew() — must NOT be dropped.
        let t10 = (10.0f32).to_radians().tan();
        let t20 = (20.0f32).to_radians().tan();
        let m = tx_matrix(&[("transform-origin", "0 0"),
                            ("transform", "skew(10deg, 20deg)")], 100.0, 100.0);
        assert!(close6(m, [1.0, t20, t10, 1.0, 0.0, 0.0], 0.001),
            "skew(10deg,20deg) is [1,tan20,tan10,1,0,0]; got {m:?}");

        // A list the UA cannot parse in full is invalid IN FULL: the leading
        // rotate() must not survive on its own.
        // (`rotate3d()`/`translate3d()` are valid css-transforms-2 functions, so a
        // malformed call stands in for them.)
        for bad in ["rotate(45deg) rotate3d(1, 1, 45deg)",
                    "rotate(45deg) translate3d(1px, 2px)",
                    "rotate(45deg) notafunction(1)"] {
            let m = tx_matrix(&[("transform-origin", "0 0"), ("transform", bad)], 100.0, 100.0);
            assert!(close6(m, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0.001),
                "`transform: {bad}` is an invalid <transform-list> and must be dropped \
                 whole, leaving the identity matrix — not a bare 45deg rotation; got {m:?}");
        }
    }

    // ── Individual transform properties (row 13) ────────────────────────────────

    /// css-transforms-2 §individual-transforms and §ctm: the transformation matrix
    /// is computed by translating by `transform-origin`, then by `translate`, then
    /// rotating by `rotate`, then scaling by `scale`, then multiplying by
    /// `transform`, then translating back. All three of `translate`, `rotate` and
    /// `scale` are wired to `apply_noop`/`copy_noop`
    /// (`property_defs.rs:398`-`400`), so `ComputedStyle` carries no field for
    /// them and `compute_transform_matrix` cannot see them: the declaration is
    /// accepted and then does nothing.
    ///
    /// Expected values are the matrices of css-transforms-2
    /// §mathematical-description, with `transform-origin: 0 0` so the origin
    /// round-trip is zero.
    /// Observed on the current tree (2026-09-04): `translate: 10px 20px` yields
    /// the identity matrix `[1, 0, 0, 1, 0, 0]`.
    #[test]
    fn individual_translate_rotate_and_scale_properties_apply() {
        let m = tx_matrix(&[("transform-origin", "0 0"), ("translate", "10px 20px")], 100.0, 100.0);
        assert!(close6(m, [1.0, 0.0, 0.0, 1.0, 10.0, 20.0], 0.01),
            "`translate: 10px 20px` is translate(10px,20px); got {m:?}");

        let m = tx_matrix(&[("transform-origin", "0 0"), ("scale", "2")], 100.0, 100.0);
        assert!(close6(m, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0], 0.01),
            "`scale: 2` scales both axes (the Y value defaults to the X value); got {m:?}");

        let c = (45.0f32).to_radians().cos();
        let s = (45.0f32).to_radians().sin();
        let m = tx_matrix(&[("transform-origin", "0 0"), ("rotate", "45deg")], 100.0, 100.0);
        assert!(close6(m, [c, s, -s, c, 0.0, 0.0], 0.001),
            "`rotate: 45deg` is a 2d z-axis rotation, equivalent to rotate(45deg); got {m:?}");

        // §ctm order: `translate`/`rotate`/`scale` come BEFORE `transform`, so
        // `translate: 100px 0` + `transform: rotate(90deg)` is T*R, whose
        // translation column is (100, 0) — unlike `rotate(90deg) translateX(100px)`,
        // which is R*T and translates to (0, 100).
        let m = tx_matrix(&[("transform-origin", "0 0"),
                            ("translate", "100px 0"),
                            ("transform", "rotate(90deg)")], 100.0, 100.0);
        assert!(close6(m, [0.0, 1.0, -1.0, 0.0, 100.0, 0.0], 0.001),
            "the individual properties apply BEFORE `transform` (T*R, not R*T); got {m:?}");
    }

    // ── transform-box / reference box (row 20) ──────────────────────────────────

    /// css-transforms-1 §transform-box: `transform-box` selects the reference box
    /// that `transform` and `transform-origin` are measured against; for an
    /// element with a CSS layout box the used value of `fill-box`, `stroke-box`
    /// and `view-box` is `border-box`, and the initial `view-box` therefore means
    /// the BORDER box here. `transform-box` is not in `properties.rs`'s name
    /// table at all, so `resolve()` returns `PropertyId::Unknown` and the
    /// declaration is dropped; and the builder passes
    /// `compute_transform_matrix` a rect built from `node.layout.padding_rect`
    /// (`display_list_builder.rs:163` feeding `:281`), which is neither box.
    ///
    /// Expected number is spec arithmetic on the geometry in the markup: the
    /// border box spans x = 0..120 (100px content + a 20px left border), so its
    /// centre is x = 60 and a 180° rotation about it gives `e = 2*60 = 120`. The
    /// padding box spans x = 20..120, centre 70, giving `e = 140`.
    /// Observed on the current tree (2026-09-04): `e = 140`, i.e. twice 70, which
    /// is the centre of the PADDING box (x = 20..120) — confirming the reference
    /// box in use is `node.layout.padding_rect`, not the border box.
    #[test]
    fn the_transform_reference_box_is_the_border_box() {
        let (_, list) = build(r#"<style>*{margin:0;padding:0}</style>
            <div style="position:absolute;left:0;top:0;width:100px;height:100px;
                        border-left:20px solid black;background:red;
                        transform-origin:50% 50%;transform:rotate(180deg)"></div>"#);
        let m = list.commands.iter().find_map(|c| match c {
            PaintCmd::PushTransform { transform, node_id: _ } => Some(*transform),
            _ => None,
        }).expect("the transformed div must emit a PushTransform");
        assert!((m[4] - 120.0).abs() < 1.0,
            "transform-origin:50% 50% is the centre of the BORDER box (x=60 for a \
             120px-wide border box), so rotate(180deg) gives e=120; the padding box \
             would give 140. got e={}", m[4]);

        assert_ne!(crate::css::properties::resolve("transform-box"),
                   crate::css::properties::PropertyId::Unknown,
                   "transform-box is a real property and must not be dropped as unknown");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_hover.rs
    //
    // (that file already has `layout_html(html, width) -> Document` and
    //  `find_by_id(&WebCore, id) -> Option<&WebCore>`, plus `use crate::types::*`.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Hit testing through a transform (row 3) ─────────────────────────────────

    /// css-transforms-1 §transform-rendering: a `transform` other than `none`
    /// "establishes a new local coordinate system at the element", and a point is
    /// carried between an element's coordinate system and its parent's by the
    /// transformation matrix — so a hit test must map the incoming point through
    /// the INVERSE of the accumulated matrix before comparing it to the element's
    /// box. `hit_test_impl` (`hit_test.rs:282`) compares the raw document point
    /// against `child.layout.border_rect` in every one of its four passes and
    /// never reads `style.css_transform` — the identifier does not appear in
    /// `hit_test.rs` at all.
    ///
    /// The expected numbers are the markup's own geometry: the box is laid out at
    /// x = 0..100 and `translate(200px, 0)` paints it at x = 200..300, so that is
    /// where a click must find it.
    ///
    /// Real-page consequence: every transformed control is unclickable where it is
    /// drawn and stays clickable where it is not — CSS carousels, `scale()` hover
    /// cards, slide-in nav drawers and rotated badges all have their hit area in
    /// the wrong place.
    /// Observed on the current tree (2026-09-04): `point_to_hit` at (250, 50) —
    /// where the box is painted — returns `None` outright, so the first assert is
    /// the one that fires. The transformed box is not merely mis-attributed; it is
    /// absent from hit testing entirely at the place it is drawn.
    #[test]
    fn hit_testing_maps_the_point_through_the_transform() {
        let doc = layout_html(r#"<style>*{margin:0;padding:0}</style>
            <div id="t" style="position:absolute;left:0;top:0;width:100px;height:100px;
                               background:red;transform:translate(200px, 0)"></div>"#, 800.0);
        let want = find_by_id(&doc.root, "t").expect("#t must exist").node_id;

        // Positive: the point the box is PAINTED at hits it.
        let hit = crate::layout::hit_test::point_to_hit(&doc.root, (250.0, 50.0), 0)
            .expect("a point inside the transformed box must hit something");
        assert_eq!(hit.node_id, want,
            "a box translated 200px right must be hit at x=250, where it is painted");

        // Negative: the box's UN-transformed position is no longer part of it.
        let miss = crate::layout::hit_test::point_to_hit(&doc.root, (50.0, 50.0), 0);
        assert!(miss.map_or(true, |h| h.node_id != want),
            "the box's pre-transform position must no longer hit it");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_css.rs
    //
    // (that file already has, at the top:
    //    use crate::css::{parse_declarations, parse_stylesheet, parse_selector,
    //                     apply_property, Stylesheet, PseudoElement};
    //    use crate::types::*;
    //  — `parse_css_filter` is `pub` in `css::apply`, which `css/mod.rs`
    //    re-exports with `pub use apply::*`.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Filter argument parsing (row 15) ────────────────────────────────────────

    /// filter-effects-1 §supported-filter-functions gives each function an
    /// explicit "Default value when omitted": `1` for `brightness()`,
    /// `contrast()`, `grayscale()`, `invert()`, `opacity()`, `saturate()` and
    /// `sepia()`; `0px` for `blur()`; `0deg` for `hue-rotate()`. It also requires
    /// UAs to CLAMP amounts over `100%` to `1` for `grayscale`, `sepia`, `invert`
    /// and `opacity`. `blur()` takes a `<length>` (any unit) and `hue-rotate()` an
    /// `<angle>` (any unit).
    ///
    /// `parse_css_filter` computes one number per function by stripping only `%`,
    /// `px` and `deg` from the raw string and falling back to
    /// `unwrap_or(0.0)` (`apply.rs:318`-`319`), with no defaults table and no
    /// clamp. So an omitted argument becomes 0 — `grayscale()` is a NO-OP where
    /// the spec says fully grey, and `brightness()` blacks the element out — and
    /// `1rem`/`0.5turn` become 0.
    ///
    /// Expected numbers are spec arithmetic: `1rem` = 16px at the default 16px
    /// root font size (CSS Values 4 §6.1.1); `0.5turn` = 180deg and `1rad` =
    /// 180/PI deg (CSS Values 4 §7.1).
    /// Observed on the current tree (2026-09-04): `grayscale()` parses to
    /// `Grayscale(0.0)` — a no-op where the spec asks for fully grey — so that is
    /// the assert that fires first.
    #[test]
    fn filter_function_defaults_units_and_clamping() {
        use crate::types::FilterOp;
        let one = |v: &str| -> FilterOp {
            let f = crate::css::parse_css_filter(v);
            assert_eq!(f.ops.len(), 1, "`filter: {v}` should parse to exactly one op, got {:?}", f.ops.len());
            f.ops[0].clone()
        };

        // Omitted argument -> the per-function default, not 0.
        assert!(matches!(one("grayscale()"), FilterOp::Grayscale(a) if (a - 1.0).abs() < 0.001),
            "grayscale() defaults to 1 (fully grey), got {:?}", one("grayscale()"));
        assert!(matches!(one("sepia()"), FilterOp::Sepia(a) if (a - 1.0).abs() < 0.001),
            "sepia() defaults to 1, got {:?}", one("sepia()"));
        assert!(matches!(one("invert()"), FilterOp::Invert(a) if (a - 1.0).abs() < 0.001),
            "invert() defaults to 1, got {:?}", one("invert()"));
        assert!(matches!(one("brightness()"), FilterOp::Brightness(a) if (a - 1.0).abs() < 0.001),
            "brightness() defaults to 1 (unchanged), got {:?}", one("brightness()"));
        assert!(matches!(one("blur()"), FilterOp::Blur(a) if a.abs() < 0.001),
            "blur() defaults to 0px, got {:?}", one("blur()"));
        assert!(matches!(one("hue-rotate()"), FilterOp::HueRotate(a) if a.abs() < 0.001),
            "hue-rotate() defaults to 0deg, got {:?}", one("hue-rotate()"));

        // A <length> is a length in ANY unit; an <angle> is an angle in any unit.
        assert!(matches!(one("blur(1rem)"), FilterOp::Blur(a) if (a - 16.0).abs() < 0.01),
            "blur(1rem) is blur(16px), got {:?}", one("blur(1rem)"));
        assert!(matches!(one("hue-rotate(0.5turn)"), FilterOp::HueRotate(a) if (a - 180.0).abs() < 0.01),
            "hue-rotate(0.5turn) is 180deg, got {:?}", one("hue-rotate(0.5turn)"));
        assert!(matches!(one("hue-rotate(1rad)"), FilterOp::HueRotate(a)
                         if (a - 180.0 / std::f32::consts::PI).abs() < 0.01),
            "hue-rotate(1rad) is 180/PI deg, got {:?}", one("hue-rotate(1rad)"));

        // "Values of amount over 100% are allowed but UAs must clamp the values to 1."
        assert!(matches!(one("grayscale(200%)"), FilterOp::Grayscale(a) if (a - 1.0).abs() < 0.001),
            "grayscale(200%) must clamp to 1, got {:?}", one("grayscale(200%)"));
        assert!(matches!(one("opacity(150%)"), FilterOp::Opacity(a) if (a - 1.0).abs() < 0.001),
            "opacity(150%) must clamp to 1, got {:?}", one("opacity(150%)"));
    }

    // ── drop-shadow() colour (row 16) ───────────────────────────────────────────

    /// filter-effects-1 §supported-filter-functions: `drop-shadow() = drop-shadow(
    /// [ <color>? && <length>{2,3} ] )`. The `&&` combinator means the colour may
    /// appear BEFORE or AFTER the lengths, and §computed-values-of-filter-functions
    /// plus the function's own prose say "the missing used color is taken from the
    /// color property".
    ///
    /// `parse_css_filter`'s drop-shadow arm splits on whitespace and reads the
    /// lengths from indices 0-2 with the colour fixed at index 3, defaulting to
    /// `Color::BLACK` (`apply.rs:339`-`341`). A colour-first value therefore has
    /// `red` parsed as `dx` (0 through `unwrap_or`) and every length shifted, and
    /// an omitted colour is black instead of the element's own `color`.
    ///
    /// Expected values come straight from the grammar; the numbers are the ones
    /// written in each declaration.
    /// Observed on the current tree (2026-09-04): the colour-LAST case passes
    /// (it is the regression guard). `drop-shadow(red 1px 2px 3px)` comes back as
    /// `dx=0 dy=1 blur=2 color=(0,0,0)` — `red` consumed the `dx` slot, every
    /// length shifted by one, and `3px` failed the colour parse into black.
    #[test]
    fn drop_shadow_accepts_the_colour_in_either_position_and_defaults_to_color() {
        use crate::types::FilterOp;
        // Colour last — the shape that already works, kept so a fix cannot regress it.
        let f = crate::css::parse_css_filter("drop-shadow(1px 2px 3px red)");
        match f.ops.first() {
            Some(FilterOp::DropShadow { dx, dy, blur, color }) => {
                assert!((dx - 1.0).abs() < 0.01 && (dy - 2.0).abs() < 0.01 && (blur - 3.0).abs() < 0.01
                        && (color.r, color.g, color.b) == (255, 0, 0),
                    "drop-shadow(1px 2px 3px red) got dx={dx} dy={dy} blur={blur} color={:?}",
                    (color.r, color.g, color.b));
            }
            other => panic!("expected a DropShadow op, got {other:?}"),
        }

        // Colour FIRST — equally valid under `<color>? && <length>{2,3}`.
        let f = crate::css::parse_css_filter("drop-shadow(red 1px 2px 3px)");
        match f.ops.first() {
            Some(FilterOp::DropShadow { dx, dy, blur, color }) => {
                assert!((dx - 1.0).abs() < 0.01 && (dy - 2.0).abs() < 0.01 && (blur - 3.0).abs() < 0.01
                        && (color.r, color.g, color.b) == (255, 0, 0),
                    "drop-shadow(red 1px 2px 3px) is the same shadow with the colour first; \
                     got dx={dx} dy={dy} blur={blur} color={:?}", (color.r, color.g, color.b));
            }
            other => panic!("expected a DropShadow op, got {other:?}"),
        }

        // Omitted colour takes the element's `color`, not black. Checked through
        // `apply_property` because that is where the element's `color` is visible.
        let mut s = ComputedStyle::default();
        apply_property(&mut s, "color", "white");
        apply_property(&mut s, "filter", "drop-shadow(0 2px 4px)");
        match s.effects.css_filter.ops.first() {
            Some(FilterOp::DropShadow { color, .. }) => {
                assert_eq!((color.r, color.g, color.b), (255, 255, 255),
                    "an omitted drop-shadow colour is the element's `color` (white here), \
                     not black; got {:?}", (color.r, color.g, color.b));
            }
            other => panic!("expected a DropShadow op, got {other:?}"),
        }
    }

    // ── Invalid filter lists (row 17) ───────────────────────────────────────────

    /// filter-effects-1 §FilterProperty: `<filter-value-list> = [
    /// <filter-function> | <url> ]+`, and for `<url>`: "If the filter references a
    /// non-existent object or the referenced object is not a `filter` element,
    /// then the whole filter chain is ignored. No filter is applied to the
    /// object." A component the UA cannot honour therefore takes the WHOLE list
    /// with it. `parse_css_filter` ends in `_ => {}` (`apply.rs:344`), which drops
    /// only the unrecognised component and keeps the rest.
    ///
    /// Real-page consequence: `filter: url(#missing) grayscale(1)` currently
    /// applies a greyscale the author only ever asked for as part of an SVG
    /// filter chain, so the element renders grey instead of untouched.
    /// Observed on the current tree (2026-09-04): `url(#nonexistent) grayscale(1)`
    /// parses to 1 op — the greyscale survives on its own.
    #[test]
    fn an_unsupported_filter_component_drops_the_whole_chain() {
        // `url(#nonexistent)` parses; its chain is dropped at paint time
        // (`paint_wpt_svg_filter_reference_to_a_missing_filter_drops_the_chain`).
        for bad in ["grayscale(1) notafilter(2)"] {
            let f = crate::css::parse_css_filter(bad);
            assert!(f.ops.is_empty(),
                "`filter: {bad}` cannot be honoured in full, so no filter is applied at all; \
                 got {} op(s)", f.ops.len());
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_render.rs
    //
    // (that file already has `render_html(html, w, h) -> Pixmap` and
    //  `pixel(&pm, x, y) -> (u8,u8,u8,u8)`, un-premultiplied.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── filter: blur() (row 5) ──────────────────────────────────────────────────

    /// filter-effects-1 §supported-filter-functions: `blur()` "applies a Gaussian
    /// blur to the input image", the argument being the standard deviation. The
    /// replay's filter dispatcher has `0 => {} // blur — needs convolution,
    /// skipped` (`display_list_replay.rs:1452`), so the offscreen layer is
    /// composited back untouched. A real Gaussian blur already exists in this
    /// crate — `canvas::effects::blur_pixmap` — and is simply not reached from
    /// here.
    ///
    /// The expected value is an INVARIANT of the engine's own render, not an
    /// external number: a Gaussian blur spreads colour past the box's edge, so a
    /// pixel just outside a blurred red box cannot still be the untouched white
    /// background. Nothing here depends on the kernel or the exact sigma.
    /// Observed on the current tree (2026-09-04): the pixel 6px outside the box is
    /// rgb(255,255,255) — the untouched page. Nothing about the render changes when
    /// `blur()` is added.
    #[test]
    fn blur_filter_spreads_colour_past_the_box_edge() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:40px;top:40px;width:60px;height:60px;
                        background:red;filter:blur(6px)"></div>"#, 200, 160);
        // 6px outside the right edge (box spans x = 40..100), vertically centred.
        let (r, g, b, _) = pixel(&pm, 106, 70);
        assert!(!(r > 250 && g > 250 && b > 250),
            "blur(6px) must spread the red box past its edge; the pixel 6px outside is \
             still the untouched white background rgb({r},{g},{b})");
        // ...and the blur must soften the interior edge rather than leave it hard:
        // a pixel just INSIDE the edge is no longer fully saturated red.
        let (r2, g2, b2, _) = pixel(&pm, 98, 70);
        assert!(!(r2 > 250 && g2 < 5 && b2 < 5),
            "blur(6px) must soften the box's own edge; got fully saturated rgb({r2},{g2},{b2}) \
             just inside it");
    }

    // ── clip-path (row 6) ───────────────────────────────────────────────────────

    /// css-masking-1 §clipping-paths: "The clipping path restricts the region to
    /// which paint can be applied ... any parts of the drawing that lie outside of
    /// this region are not drawn. This includes any content, background, borders,
    /// text decoration, outline ... of the element to which the clipping path is
    /// applied, and those of its descendants." (§clipping adds that clipping —
    /// unlike masking — DOES affect hit testing.)
    ///
    /// `apply_clip_path` (`property_defs.rs:1996`) parses the full
    /// inset/circle/ellipse/polygon grammar into `ComputedStyle.clip_path`, and
    /// nothing ever reads it: `clip_path` appears nowhere in
    /// `display_list_builder.rs`, `display_list_replay.rs` or `hit_test.rs`. The
    /// builder's only acknowledgement is the comment at
    /// `display_list_builder.rs:859`, `// TODO: clip-path masks — no PaintCmd
    /// variant yet`.
    ///
    /// The expected values are the geometry written in the markup: `inset(0 50px
    /// 0 0)` on a box spanning x = 0..100 removes x = 50..100, so x = 25 stays red
    /// and x = 75 goes back to the white page.
    /// Observed on the current tree (2026-09-04): x = 75 is rgb(255,0,0) — the
    /// clipped-away half still paints in full.
    #[test]
    fn clip_path_inset_removes_the_clipped_region() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;width:100px;height:100px;
                        background:red;clip-path:inset(0 50px 0 0)"></div>"#, 200, 160);
        let (r1, g1, b1, _) = pixel(&pm, 25, 50);
        assert!(r1 > 200 && g1 < 60 && b1 < 60,
            "the unclipped half must still paint red; got rgb({r1},{g1},{b1})");
        let (r2, g2, b2, _) = pixel(&pm, 75, 50);
        assert!(r2 > 200 && g2 > 200 && b2 > 200,
            "clip-path:inset(0 50px 0 0) removes the right 50px, so x=75 is the white \
             page; got rgb({r2},{g2},{b2})");
    }

    // ── opacity as a group (row 7) ──────────────────────────────────────────────

    /// compositing-1 §csscompositingrules_CSS: "Everything in CSS that creates a
    /// stacking context must be considered an 'isolated' group" — a non-opaque
    /// element is rendered into an offscreen group and that group is composited
    /// ONCE at the given alpha, so overlapping descendants inside it never show
    /// through one another (css-color-4 §transparency states the same rule for
    /// `opacity`).
    ///
    /// `PushOpacity` (`display_list_replay.rs:283`) merely pushes the alpha onto
    /// `opacity_stack`, and each drawing site multiplies
    /// `opacity_stack.iter().product()` into its own colour (`:141`, `:157`,
    /// `:245`, `:341`, `:369`, …). Two overlapping opaque children therefore
    /// composite TWICE in the overlap. `PushFilter` at `:282` already does this
    /// correctly with a real offscreen layer; that is the mechanism `PushOpacity`
    /// needs.
    ///
    /// The expected value is an INVARIANT between two pixels of this engine's own
    /// render — no external oracle: under the spec the overlap and the non-overlap
    /// are the same colour. (The current per-command bug gives roughly
    /// rgb(255,128,128) outside the overlap and rgb(255,64,64) inside it.)
    /// Observed on the current tree (2026-09-04): non-overlap rgb(255,128,128) vs
    /// overlap rgb(255,64,64) — the second child composites over the first at 50%
    /// a second time, exactly as a per-command alpha would.
    #[test]
    fn opacity_composites_the_element_as_one_group() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;opacity:0.5">
              <div style="position:absolute;left:0;top:0;width:100px;height:60px;background:red"></div>
              <div style="position:absolute;left:50px;top:0;width:100px;height:60px;background:red"></div>
            </div>"#, 240, 120);
        let solo    = pixel(&pm, 20, 30);   // only the first child
        let overlap = pixel(&pm, 75, 30);   // both children
        let d = |a: u8, b: u8| (a as i32 - b as i32).abs();
        assert!(d(solo.0, overlap.0) <= 4 && d(solo.1, overlap.1) <= 4 && d(solo.2, overlap.2) <= 4,
            "opacity applies to the element as a group, so two overlapping opaque children \
             must not double-composite: non-overlap rgb({},{},{}) vs overlap rgb({},{},{})",
            solo.0, solo.1, solo.2, overlap.0, overlap.1, overlap.2);
    }

    // ── filter: drop-shadow() (row 8) ───────────────────────────────────────────

    /// filter-effects-1 §supported-filter-functions: `drop-shadow()` is "a
    /// blurred, offset version of the input image's alpha mask drawn in a
    /// particular color, composited below the image". Nothing paints it: the
    /// builder maps `FilterOp::DropShadow` to filter id `9` while explicitly
    /// discarding the offsets — `{ dx: _, dy: _, blur, color }`,
    /// `display_list_builder.rs:308` — and `apply_pixel_filter`'s match stops at
    /// `8` with `_ => {} // drop-shadow or unknown`
    /// (`display_list_replay.rs:1543`).
    ///
    /// The expected values are the geometry written in the markup, with a zero
    /// blur so the assertion does not depend on the (also missing) blur kernel:
    /// the box spans 40..100, `drop-shadow(30px 30px 0 blue)` puts an opaque blue
    /// copy of it at 70..130 / 70..130, so (115, 115) is shadow-only and must be
    /// blue, while (50, 50) is box-only and must stay red.
    /// Observed on the current tree (2026-09-04): the shadow region is
    /// rgb(255,255,255) — nothing is painted there at all.
    #[test]
    fn drop_shadow_paints_an_offset_copy_below_the_element() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:40px;top:40px;width:60px;height:60px;
                        background:red;filter:drop-shadow(30px 30px 0 blue)"></div>"#, 200, 200);
        let (r, g, b, _) = pixel(&pm, 115, 115);
        assert!(b > 200 && r < 60 && g < 60,
            "drop-shadow(30px 30px 0 blue) must paint a blue copy offset by (30,30); \
             got rgb({r},{g},{b}) there");
        let (r2, g2, b2, _) = pixel(&pm, 50, 50);
        assert!(r2 > 200 && g2 < 60 && b2 < 60,
            "the shadow is composited BELOW the element, which must still be red; \
             got rgb({r2},{g2},{b2})");
    }

    // ── mix-blend-mode's backdrop (row 10) ──────────────────────────────────────

    /// compositing-1 §mix-blend-mode: "An element that has blending applied, must
    /// blend with all the underlying content of the stacking context that that
    /// element belongs to" — and only with that. `PopBlendMode` composites the
    /// blended element's layer with `blend_composite(pixmap, …)`
    /// (`display_list_replay.rs:336`) — the ROOT pixmap — instead of
    /// `layer_stack.last_mut()`, which is the target every drawing site in the
    /// same function uses. A blended element nested inside another group
    /// (a `filter` or `opacity` layer) therefore jumps out of its parent's layer
    /// and lands straight on the page.
    ///
    /// The expected value is spec arithmetic on §blendingseparable's `multiply`
    /// formula, `Cr = Cb × Cs`: the parent group's blue backdrop rgb(0,0,255)
    /// multiplied by the child's red rgb(255,0,0) is rgb(0,0,0) in every channel.
    /// The current code multiplies the red child against the WHITE page instead
    /// (leaving it red) and then paints the parent's blue over it, so the pixel
    /// comes out blue.
    /// Observed on the current tree (2026-09-04): the pixel is rgb(0,0,255) —
    /// pure blue. The red child was multiplied against the white PAGE (leaving it
    /// red) and the parent's blue was then drawn over the top, which is exactly the
    /// `blend_composite(pixmap, ...)` root-target trace above.
    #[test]
    fn a_blended_element_blends_with_its_own_stacking_context() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;width:120px;height:120px;
                        background:blue;filter:opacity(1)">
              <div style="position:absolute;left:20px;top:20px;width:60px;height:60px;
                          background:red;mix-blend-mode:multiply"></div>
            </div>"#, 200, 200);
        let (r, g, b, _) = pixel(&pm, 50, 50);
        assert!(r < 80 && g < 80 && b < 80,
            "multiply of the child's red over its parent GROUP's blue backdrop is \
             rgb(0,0,0); blending against the page instead leaves the pixel blue. \
             got rgb({r},{g},{b})");
    }

    // ── filter + mix-blend-mode on one element (row 11) ─────────────────────────

    /// compositing-1 §compositingandblendingorder: "first any filter effect is
    /// applied, then any clipping, masking, blending and compositing". The builder
    /// pushes `PushBlendMode` (`display_list_builder.rs:271`) before `PushFilter`
    /// (`:311`) but pops `PopBlendMode` (`:848`) BEFORE `PopFilter` (`:858`), so
    /// the two push/pop pairs are crossed. Both pushes allocate a layer in the
    /// replay, so `PopBlendMode` pops the FILTER layer and composites it with
    /// `blend_mode: 254`, which falls into `blend_composite`'s
    /// `_ => (sr_n, sg_n, sb_n)` plain source-over arm, and `PopFilter` then
    /// applies the filter ops to the (empty) blend layer. Net: neither effect
    /// happens.
    ///
    /// The expected value is spec arithmetic: `multiply` against the white page
    /// leaves the source unchanged (`Cb × Cs` with `Cb = 1`), so the only visible
    /// effect is `grayscale(1)`, whose result for red is the ITU-R BT.709
    /// luminance the engine's own greyscale matrix uses
    /// (`display_list_replay.rs:1476`): `0.2126 × 255 ≈ 54` in all three channels.
    /// Asserting `|r-g| < 30` states "it is grey" without pinning the coefficient.
    /// Observed on the current tree (2026-09-04): the pixel is rgb(255,0,0) —
    /// neither the greyscale nor the multiply happened, which is the layer swap the
    /// crossed push/pop order predicts.
    #[test]
    fn filter_and_mix_blend_mode_on_the_same_element_both_apply() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;width:100px;height:100px;
                        background:red;filter:grayscale(1);mix-blend-mode:multiply"></div>"#,
            200, 160);
        let (r, g, b, _) = pixel(&pm, 50, 50);
        assert!((r as i32 - g as i32).abs() < 30 && (g as i32 - b as i32).abs() < 30,
            "grayscale(1) must still apply when the element also has mix-blend-mode; \
             got rgb({r},{g},{b}), which is the un-filtered red");
    }

    // ── backface-visibility / the 3D properties (row 14) ────────────────────────

    /// filter-effects-2 §BackdropFilterProperty (level 2 of filter-effects-1):
    /// `backdrop-filter` filters everything painted BEHIND the element within the
    /// backdrop root, and the element is then composited over that filtered
    /// result. `apply_backdrop_filter` writes the raw string into
    /// `rare_mut().backdrop_filter` (`property_defs.rs:1768`) and nothing outside
    /// `copy_backdrop_filter` ever reads it: it is never parsed into
    /// `CssFilters`, and the display list has no command for it.
    ///
    /// The expected value is spec arithmetic on filter-effects-1's greyscale
    /// matrix, which the engine already implements at
    /// `display_list_replay.rs:1476`: the luminance of red is
    /// `0.2126 × 255 ≈ 54`, so the covered part of the red backdrop becomes
    /// roughly rgb(54,54,54) — grey — while the uncovered part stays red.
    /// Asserted as "grey vs red", not as an exact byte.
    ///
    /// Real-page consequence: every frosted-glass overlay, iOS-style translucent
    /// sticky header and modal scrim renders as plain transparency.
    /// Observed on the current tree (2026-09-04): the covered region is
    /// rgb(255,0,0) — the backdrop is untouched.
    #[test]
    fn backdrop_filter_filters_the_content_behind_the_element() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;width:200px;height:100px;
                        background:red"></div>
            <div style="position:absolute;left:100px;top:0;width:100px;height:100px;
                        backdrop-filter:grayscale(1)"></div>"#, 240, 140);
        let (r1, g1, b1, _) = pixel(&pm, 50, 50);   // backdrop only
        assert!(r1 > 200 && g1 < 60 && b1 < 60,
            "the uncovered backdrop must stay red; got rgb({r1},{g1},{b1})");
        let (r2, g2, b2, _) = pixel(&pm, 150, 50);  // behind the backdrop-filter box
        assert!((r2 as i32 - g2 as i32).abs() < 30 && (g2 as i32 - b2 as i32).abs() < 30,
            "backdrop-filter:grayscale(1) must grey the content behind the element; \
             got rgb({r2},{g2},{b2}), which is the unfiltered red backdrop");
    }

    // ── mask (row 19) ───────────────────────────────────────────────────────────

    /// css-masking-1 §the-mask-image and §the-mask-image-rendering-model: a
    /// `<mask-source>` or `<image>` in `mask-image` is used as a mask; for an
    /// `<image>` the mask value defaults to the image's ALPHA channel
    /// (§the-mask-mode, `mask-mode: match-source` → `alpha` for a CSS image), and
    /// the element's paint is multiplied by it. §the-mask-image also notes that
    /// masking, unlike clipping, has "no effect on the geometry or hit-testing".
    ///
    /// Only `mask-image` is in `properties.rs`'s name table (line 228) — `"mask"`
    /// and every other longhand (`mask-mode`, `mask-repeat`, `mask-position`,
    /// `mask-clip`, `mask-origin`, `mask-size`, `mask-composite`) resolve to
    /// `PropertyId::Unknown` and are dropped at parse time — and
    /// `apply_mask_image` (`property_defs.rs:1593`) stores a bare URL string that
    /// SVG resource loading reads, so a masked CSS box paints entirely unmasked.
    ///
    /// The expected values are the geometry written in the gradient: the mask is
    /// opaque black for the left half and transparent for the right half, so a
    /// 100px-wide red box keeps x = 0..50 and loses x = 50..100.
    /// Observed on the current tree (2026-09-04): x = 75 is rgb(255,0,0) — the
    /// masked-out half paints in full.
    #[test]
    fn a_css_image_mask_hides_the_transparent_part_of_the_element() {
        let pm = render_html(r#"<style>*{margin:0;padding:0}body{background:white}</style>
            <div style="position:absolute;left:0;top:0;width:100px;height:100px;background:red;
                        mask-image:linear-gradient(to right, black 0 50%, transparent 50% 100%)"></div>"#,
            200, 160);
        let (r1, g1, b1, _) = pixel(&pm, 25, 50);
        assert!(r1 > 200 && g1 < 60 && b1 < 60,
            "the opaque half of the mask keeps the element painted; got rgb({r1},{g1},{b1})");
        let (r2, g2, b2, _) = pixel(&pm, 75, 50);
        assert!(r2 > 200 && g2 > 200 && b2 > 200,
            "the transparent half of the mask hides the element, revealing the white page; \
             got rgb({r2},{g2},{b2})");

        assert_ne!(crate::css::properties::resolve("mask"),
                   crate::css::properties::PropertyId::Unknown,
                   "the `mask` shorthand must not be dropped as an unknown property");
    }
}

mod layout_flex_grid_multicol {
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
    // Staged gap tests — Sizing and Multi-column sections of `cssgaps.md`.
    // See `gaptests/README.md`: nothing here is compiled; each test documents an
    // unfixed gap and is written to FAIL against the current engine. When a gap
    // is fixed, move the test into the destination file named in its header,
    // watch it fail once (proving it isn't a vacuous assertion), then land the
    // fix and watch it pass.
    //
    // ── Grid section: not written ─────────────────────────────────────────────
    // All three ⬜ Grid rows in `cssgaps.md` (Maximize Tracks freezing, min- vs
    // max-content track contributions, column-axis spanning-item excess) are
    // ALREADY FIXED and already have passing tests in `src/tests/test_grid.rs`
    // (`grid_only_auto_tracks_take_the_leftover_space`,
    // `grid_min_content_track_uses_the_min_content_contribution`,
    // `grid_a_spanning_item_contributes_only_its_column_excess`). Verified by
    // running exactly those three tests against a clean worktree at HEAD
    // (commit 98c918e, the same commit `cssgaps.md` was written from) — `test
    // result: ok. 3 passed; 0 failed`. A fourth, harsher repro matching row 1's
    // own wording ("auto auto", a tiny vs. a large intrinsic column, both tracks
    // growable) was also tried by hand against that worktree: base sizes freeze
    // at their own max-content (30 / 200) and only the genuine `§12.7` leftover
    // (170) is then split equally between the two `auto` tracks (115 / 285) —
    // textbook-correct, not the reported "squeezed" failure. `cssgaps.md`'s Grid
    // section is stale; writing new gaptests here would just add three more
    // green tests to a directory whose entire premise is red-until-fixed.
    //
    // ── Flex section: not written ─────────────────────────────────────────────
    // The one ⬜ Flex row *is* an open, already-red test: `wpt_css_flexbox_check_layout`
    // (`src/tests/test_wpt_flexbox.rs:112`, `TEST_FLOOR = 11`). The row itself
    // says the specific regressed change "is not yet isolated" — there is no
    // narrower repro to stage. Duplicating an already-failing corpus test here
    // would add nothing; the real one already blocks the suite.

    use crate::tests::harness::{parse_and_layout, find_box};
    use crate::types::*;

    // `test_layout_advanced.rs` already defines a `find_by_id` with this exact
    // signature (line 319) — six of the ten tests below move there, so DROP this
    // definition on that paste, it would collide (E0428). `test_css.rs` and
    // `test_computed_style.rs` have no such helper, so the two tests moving to
    // those files need to bring this definition (or the one-liner inline) with them.
    fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        find_box(node, &|b: &WebCore| b.attributes.get("id").map(|s| s == id).unwrap_or(false))
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Sizing (css-sizing-3)
    // ═══════════════════════════════════════════════════════════════════════════

    /// **css-sizing-3 §6.1 — `min-width: max-content` must expand the box to its
    /// content's max-content size, not collapse it.** `CssLength::resolve_vp`
    /// (`src/types/length.rs:138`) returns `0.0` for `MinContent`/`MaxContent`/
    /// `FitContent`, and `is_auto()` (`:150`) reports `true` for all three, so
    /// `block.rs:404`'s `min_w` is always 0 for these keywords — a `width:0` box
    /// with `min-width:max-content` stays at 0 instead of growing to fit.
    ///
    /// Two fixed-width inline-blocks (no text) so the expected max-content is
    /// exact arithmetic (50+50=100), matching the convention already used by
    /// `grid_min_content_track_uses_the_min_content_contribution` in
    /// `test_grid.rs` for the same reason: no font-dependent measurement.
    ///
    /// Expectation source: spec arithmetic (sum of the two fixed widths), not Chrome.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): this fixture
    /// currently measures W=0.
    #[test]
    fn min_width_max_content_expands_a_zero_width_box() {
        let html = r#"
            <div id="box" style="width:0px; min-width:max-content;">
              <span style="display:inline-block; width:50px; height:10px"></span><span style="display:inline-block; width:50px; height:10px"></span>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let b = find_by_id(&doc.root, "box").unwrap();
        assert!((b.layout.border_rect.w - 100.0).abs() < 0.5,
            "min-width:max-content on a width:0 box should give 100 (50+50), got {}", b.layout.border_rect.w);
    }

    /// **css-sizing-3 §5 — `aspect-ratio` must transfer height→width when width
    /// is auto, not only width→height.** `block.rs:887`'s aspect-ratio block only
    /// fires `if rbox.content_height.is_none()` (deriving height from width);
    /// there is no symmetric branch for a definite height with `width:auto`.
    /// `inline_layout.rs:310` has the identical one-way shape. The cssgaps.md
    /// repro is exact: `display:inline-block; aspect-ratio:2/1; height:100px`
    /// collapses to ~0 wide instead of the spec's 200.
    ///
    /// (The general FLEX cross→main transfer already works — see
    /// `an_aspect_ratio_transfers_the_cross_size_to_the_main_axis` in
    /// `test_css.rs` — because flex resolves it in `flex.rs`'s own flex-basis
    /// code, a separate path from the general auto-width algorithm this test
    /// exercises.)
    ///
    /// Expectation source: spec arithmetic (100 × 2/1 = 200), not Chrome.
    /// Destination: `src/tests/test_css.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): this fixture
    /// currently measures W=0, H=100.
    #[test]
    fn aspect_ratio_transfers_height_to_width_outside_flex() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            r#"<div id="box" style="display:inline-block; aspect-ratio:2/1; height:100px; background:red;"></div>"#,
            900.0);
        let mut pm = tiny_skia::Pixmap::new(400, 400).unwrap();
        r.render(&mut d, &mut pm, 1.0);
        let e = d.get_element_by_id("box").unwrap();
        let rect = d.get_bounding_client_rect(e).unwrap();
        assert!((rect.w - 200.0).abs() < 0.5,
            "aspect-ratio:2/1 with height:100px (no width) should give width 200, got {}", rect.w);
    }

    /// **css-sizing-3 §6.1 — the `fit-content(<length>)` function form must
    /// parse and clamp.** `value_parse.rs:24` only recognises the bare
    /// `fit-content` keyword string; `fit-content(200px)` falls through to
    /// `parse_length_inner` and comes back `Auto` (confirmed directly:
    /// `parse_length("fit-content(200px)")` → `Auto` against the clean worktree).
    /// As a `width` that is indistinguishable from plain `width:auto` — and a
    /// block box with `width:auto` fills its containing block rather than
    /// shrink-to-fitting — so the box comes out at the full available width
    /// (884px in this fixture's 900px viewport) instead of clamped to 200.
    ///
    /// The fixture's content is many short repeated words so max-content is far
    /// above 200px and min-content is far below it regardless of the exact font
    /// metrics — the clamp value 200 is the only number that can come out
    /// correctly, so no Chrome measurement or pixel tolerance for text is
    /// needed; a generous tolerance is kept only for layout rounding.
    ///
    /// Expectation source: the fit-content(X) formula itself (X clamped between
    /// min- and max-content, both of which this fixture keeps clear of 200 by a
    /// wide margin), not Chrome.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    #[test]
    fn fit_content_function_form_clamps_the_box() {
        let html = r#"
            <div id="box" style="width:fit-content(200px);">
              <p style="margin:0">word word word word word word word word word word word word word word word</p>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let b = find_by_id(&doc.root, "box").unwrap();
        assert!((b.layout.border_rect.w - 200.0).abs() < 3.0,
            "fit-content(200px) should clamp the box to ~200px, got {}", b.layout.border_rect.w);
    }

    /// **css-sizing-3 — `aspect-ratio: auto 16/9` must parse the ratio as 16/9,
    /// not fold the `auto` keyword into the numerator.** `apply_aspect_ratio`
    /// (`property_defs.rs:1706`) checks `v == "auto"` for exact equality, so
    /// `"auto 16/9"` falls into the `v.find('/')` branch, where
    /// `v[..slash].trim().parse::<f32>()` tries to parse `"auto 16"` as a number,
    /// fails, and silently falls back to `unwrap_or(1.0)` — giving `1/9 ≈ 0.111`
    /// instead of `16/9 ≈ 1.778`.
    ///
    /// Expectation source: spec arithmetic (16/9), not Chrome. Confirmed against
    /// the engine directly (clean worktree, HEAD 98c918e):
    /// `apply_property(&mut style, "aspect-ratio", "auto 16 / 9")` currently
    /// gives `style.aspect_ratio == Some(0.11111111)`.
    /// Destination: `src/tests/test_css.rs`.
    #[test]
    fn aspect_ratio_auto_keyword_does_not_corrupt_the_ratio() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "aspect-ratio", "auto 16 / 9");
        let ratio = style.box_.aspect_ratio.expect("auto 16/9 must still set a ratio");
        assert!((ratio - 16.0 / 9.0).abs() < 0.01,
            "\"auto 16/9\" should parse to 16/9 ≈ 1.778, got {ratio}");
    }

    /// **css-display-3 §2.7 — a flex/grid item's blockification must be visible
    /// to `getComputedStyle`, not undone after layout.** `flex.rs:221`'s own
    /// comment says it plainly: "blockify inline-level flex items (temporary —
    /// restored after layout)". `grid.rs:153` and `:398` do the same. Per spec,
    /// blockification happens at computed-value time and is NOT supposed to be
    /// temporary — a flex item that was `display:inline` in the author's
    /// stylesheet must compute to `block` for as long as it stays a flex item.
    ///
    /// Expectation source: css-display-3 §2.7 itself (the computed value is
    /// "block"), not Chrome; the existing serialization test convention in
    /// `test_computed_style.rs` (`computed_style_property`) is followed.
    /// Destination: `src/tests/test_computed_style.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): this fixture
    /// currently answers `"inline"`.
    #[test]
    fn flex_item_blockification_survives_into_computed_style() {
        let mut r = crate::Renderer::new();
        let mut d = r.load_html(
            r#"<div style="display:flex"><span id="a" style="display:inline">x</span></div>"#,
            900.0);
        let mut pm = tiny_skia::Pixmap::new(400, 400).unwrap();
        r.render(&mut d, &mut pm, 1.0);
        let e = d.get_element_by_id("a").unwrap();
        assert_eq!(d.computed_style_property(e, "display"), "block",
            "an inline flex item must compute to block-level (css-display-3 §2.7)");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Multi-column (css-multicol-1, css-break-3)
    // ═══════════════════════════════════════════════════════════════════════════

    /// **css-multicol-1 §7, §8.2 — `column-fill: auto` with a constrained
    /// `height` must overflow into a second column once the first is full.**
    /// `layout_columns` (`block.rs:1034`) takes `_rbox` (leading underscore: truly
    /// unused) and never reads any height constraint; with `balance = false`
    /// (`column-fill:auto`), `target_col_h` is set to `f32::MAX`
    /// (`block.rs:1090`) unconditionally, so the "does this overflow the column"
    /// check at `:1119` can never fire. Content stacks in column 1 and spills
    /// past the container's own height instead of flowing into column 2.
    ///
    /// Expectation source: spec behaviour (a full column moves to the next),
    /// not Chrome — this only needs the item count in column 1 vs. column 2 to
    /// differ, not exact pixel positions.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): all four
    /// items currently land at the same x (8, 8, 8, 8) — one distinct column
    /// position, not two.
    #[test]
    fn column_fill_auto_overflows_a_full_column() {
        let html = r#"
            <div style="column-fill:auto; column-count:2; height:50px; width:200px; column-gap:0;">
              <div class="item" style="height:20px">a</div>
              <div class="item" style="height:20px">b</div>
              <div class="item" style="height:20px">c</div>
              <div class="item" style="height:20px">d</div>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let items = crate::tests::harness::find_all_boxes(&doc.root,
            &|b: &WebCore| b.attributes.get("class").map(|c| c == "item").unwrap_or(false));
        let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert_eq!(xs.len(), 2,
            "a full first column (height:50, 2×20px items) must overflow into a second column, got {} distinct x positions", xs.len());
    }

    /// **css-break-3 §3 — `break-before: column` must force a new column,
    /// independent of whether the current column has room.** A grep of
    /// `block.rs` for `break_inside`/`break_before`/`break_after` returns zero
    /// hits — the properties are parsed and cascaded but consulted nowhere in
    /// `layout_columns`.
    ///
    /// `column-fill:auto` keeps this isolated from the balancing algorithm (a
    /// separate gap, tested above/below): with no height constraint and no
    /// forced break, everything would naturally stay in column 1, so any move
    /// to column 2 here can only be the forced break firing.
    ///
    /// Expectation source: spec behaviour (forced break starts a new column),
    /// not Chrome.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): item `b`
    /// currently lands at the same x as `a` (x=8), stacked directly below it.
    #[test]
    fn break_before_column_forces_a_new_column() {
        let html = r#"
            <div style="column-fill:auto; column-count:3; width:300px; column-gap:0;">
              <div id="a" style="height:10px">a</div>
              <div id="b" style="break-before:column; height:10px">b</div>
              <div id="c" style="height:10px">c</div>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let a = find_by_id(&doc.root, "a").unwrap();
        let b = find_by_id(&doc.root, "b").unwrap();
        assert!((b.layout.margin_rect.x - a.layout.margin_rect.x).abs() > 1.0,
            "break-before:column on b must move it to a new column (a.x={}, b.x={})",
            a.layout.margin_rect.x, b.layout.margin_rect.x);
    }

    /// **css-multicol-1 §7 — balancing must not leave a column empty while
    /// unplaced content remains.** The algorithm in `block.rs:1087`–`1132` uses
    /// one global average (`total_content_h / n_cols`) with a flat 1.1 slack and
    /// checks *before* placing each item whether it alone would overshoot —
    /// including the very first item in a column. A single item taller than the
    /// average blows the slack on the FIRST column before anything has been
    /// placed there, so the whole column is skipped and every remaining item
    /// (including that first, tall one) piles into the last column.
    ///
    /// This asserts the invariant the naive-average approach violates — every
    /// column receives some content — rather than a specific pixel split. A real
    /// shortest-fit balance could legitimately choose several different splits
    /// (and this engine is not a fragmentation container, so it cannot split the
    /// 100px item across columns the way Chrome might); what no correct
    /// algorithm does is leave a column at zero while content is left over.
    ///
    /// Expectation source: the invariant itself (no starved column), not a
    /// specific Chrome layout — deliberately robust to whichever correct
    /// algorithm the fix picks.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): all five
    /// items currently land at the same x (column 2); column 1 gets nothing.
    #[test]
    fn balance_never_starves_a_column() {
        let html = r#"
            <div style="column-count:2; width:200px; column-gap:0;">
              <div class="item" style="height:100px">a</div>
              <div class="item" style="height:1px">b</div>
              <div class="item" style="height:1px">c</div>
              <div class="item" style="height:1px">d</div>
              <div class="item" style="height:1px">e</div>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let items = crate::tests::harness::find_all_boxes(&doc.root,
            &|b: &WebCore| b.attributes.get("class").map(|c| c == "item").unwrap_or(false));
        let mut xs: Vec<f32> = items.iter().map(|b| b.layout.margin_rect.x).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        assert_eq!(xs.len(), 2,
            "with 104px of content over 2 columns, both columns must receive some content, got {} distinct x positions (all content in one column)", xs.len());
    }

    /// **css-multicol-1 §3.4 step 11 — column width is `max(0, …)`, not
    /// `max(1px, …)`.** `block.rs:1071`: `let col_w = ((content_w - total_gaps) /
    /// n_cols as f32).max(1.0);`. With more columns/gap than available width the
    /// formula goes negative and the spec floors it at 0; this floors it at 1px
    /// instead, so every column paints/measures 1px wider than it should in that
    /// (admittedly extreme) case.
    ///
    /// Expectation source: spec arithmetic — `(5 - 9×10) / 10 = -8.5`, floored to
    /// 0 by the spec and to 1 by the engine — not Chrome.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): the column
    /// items currently measure width 1.0, not 0.0.
    #[test]
    fn column_width_floors_at_zero_not_one_pixel() {
        let html = r#"
            <div style="column-count:10; column-gap:10px; width:5px;">
              <div id="a">a</div><div id="b">b</div><div id="c">c</div>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let a = find_by_id(&doc.root, "a").unwrap();
        assert!(a.layout.border_rect.w < 0.5,
            "(5 - 9×10)/10 = -8.5 must floor at 0, not 1px, got {}", a.layout.border_rect.w);
    }

    /// **css-multicol-1 §3 — multi-column is a fragmentation container, so a
    /// single block taller than one column's budget must be split across the
    /// column boundary, not overflow past it whole.** `layout_columns` lays out
    /// every child once, at the fixed column width, and never revisits it for a
    /// height budget — there is no fragment-box concept anywhere in the engine
    /// (`block.rs::layout_columns`, confirmed by inspection: one `layout_box`
    /// call per child, one box in the tree per child).
    ///
    /// A real fix needs an API this engine does not have yet (a way to represent
    /// "the rest of this box continues in the next column fragment"), so this
    /// only asserts the one geometric fact that IS meaningful without that API:
    /// the box must not be taller than the column's own height budget. It is not
    /// a full fragmentation test — there is no second fragment to check — and
    /// the header says so on purpose so nobody mistakes it for one.
    ///
    /// Expectation source: the column height budget itself (100px), not Chrome.
    /// Destination: `src/tests/test_layout_advanced.rs`.
    ///
    /// Confirmed against the engine (clean worktree, HEAD 98c918e): the tall
    /// child currently measures its full 250px height, unconstrained.
    #[test]
    fn a_tall_block_does_not_exceed_the_column_height_budget() {
        let html = r#"
            <div style="column-count:2; height:100px; width:200px; column-gap:0;">
              <div id="tall" style="height:250px">tall</div>
            </div>
        "#;
        let doc = parse_and_layout(html, 900.0);
        let tall = find_by_id(&doc.root, "tall").unwrap();
        assert!(tall.layout.border_rect.h <= 100.0 + 0.5,
            "a block taller than the column budget (100px) must be fragmented, not overflow whole; got height {}",
            tall.layout.border_rect.h);
    }
}
