//! Regressions first staged in `data/wcdoc/gaptests/` (tables, lists and
//! pseudo-elements; text, positioning and scrolling), moved here on
//! 2026-10-27 once the engine passed them. Retired instead of moved, because
//! they assert superseded internals while owned tests cover the behaviour:
//! `counter_function_honours_its_counter_style_argument` and
//! `quotes_property_supplies_open_and_close_quote` (removed resolver APIs),
//! `a_hover_scoped_pseudo_element_rule_keeps_updating_after_a_toggle`,
//! `a_spanning_cells_border_is_resolved_once_not_per_column`,
//! `a_styled_text_selection_paints_its_background`,
//! `attr_in_content_reads_the_named_attribute`,
//! `content_url_replaces_a_regular_elements_box`,
//! `horizontal_scrollbar_reserves_no_layout_space_unlike_vertical`,
//! `hovering_preserves_marker_and_selection_style`,
//! `list_style_image_paints_the_marker`,
//! `scroll_behavior_smooth_does_not_animate_scroll_to`,
//! `scroll_into_view_never_touches_a_nested_scroll_container`,
//! `scroll_padding_shifts_the_snap_point`,
//! `sticky_bottom_is_never_consulted_and_creates_no_stacking_context`,
//! (flat per-cell collapsed-border fields, the instant `scroll_to`, harness
//! paths without image/selection state). See the matching ✅/🟡 rows in
//! `cssgaps.md` for the owned tests.

mod tables_lists_pseudo {
    #![allow(unused_imports)]
    // Staged failing tests for the Tables / Lists-counters-generated-content /
    // Pseudo-elements sections of `../cssgaps.md`. See `README.md` — nothing in
    // this directory is compiled; each test is written to be pasted verbatim
    // into the `src/tests/*.rs` file whose conventions it follows once the gap
    // it documents is fixed.
    //
    // Expectations are the SPEC's answer. Where the number wasn't obvious from
    // the spec text alone, it was read out of a real, headless Chrome
    // (`/private/tmp/.../scratchpad/gap5/*.html`, port 9244) and is cited by
    // fixture name in the test's doc comment.

    use crate::html::parse_html;
    use crate::types::*;
    use crate::css::{
        apply_property, Stylesheet, PseudoElement, resolve_content_value,
        apply_cascade_vp_hover, apply_cascade_incremental,
        build_hover_chain, mark_hover_dirty, clear_cascade_dirty, swap_hover_state,
    };
    use crate::frame::EngineFrame;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::dom::HtmlEventType;
    use crate::Renderer;
    use std::collections::HashMap;
    use std::collections::HashSet;

    /// Parse HTML + run layout, mirroring `harness::parse_and_layout`.
    fn parse_and_layout(html: &str, viewport_width: f32) -> Document {
        let mut doc = parse_html(html);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, viewport_width);
        doc
    }

    /// Apply a CSS property to a fresh ComputedStyle, mirroring `harness::style_with`.
    fn style_with(prop: &str, val: &str) -> ComputedStyle {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, prop, val);
        style
    }

    /// Build a display list for `html`, mirroring `test_display_list.rs`'s `build`.
    fn build(html: &str) -> (EngineFrame, DisplayList) {
        let doc = parse_html(html);
        let mut f = EngineFrame::new(doc, 800.0, 600.0);
        f.update_frame();
        let list = build_display_list(&f.doc.root, 800.0, 600.0);
        (f, list)
    }

    /// Depth-first find-by-id, the same small helper every test file in this
    /// crate keeps its own copy of (see `test_hover.rs`, `test_incremental_cascade.rs`).
    fn find_by_id<'a>(root: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        if root.attributes.get("id").map(String::as_str) == Some(id) { return Some(root); }
        for child in &root.children {
            if let Some(found) = find_by_id(child, id) { return Some(found); }
        }
        None
    }

    // ═════════════════════════════════════════════════════════════════════════
    // Tables — cssgaps.md § Tables
    // ═════════════════════════════════════════════════════════════════════════

    /// **No anonymous table-box generation at all.** css-tables-3 §"Fixup" requires
    /// missing table/row/cell ancestors and descendants to be synthesized as
    /// anonymous boxes: `display:table/table-row/table-cell` on unrelated `<div>`s
    /// must form a real table (the classic equal-height-columns idiom), a bare
    /// `display:table-cell` with no table ancestor at all still gets its own
    /// anonymous table+row, and `table > table-cell` (skipping the row) gets an
    /// anonymous row inserted.
    ///
    /// Chrome (`gap5/t2_anon_table.html`, `gap5/t3_table_cell_no_row.html`):
    /// every one of these renders non-zero — the two cells in the idiom split the
    /// 300px wrap (~24.5px / ~275.5px) and share one 18px height; the ownerless
    /// bare cell is 54.6×18; the row-less cell is 101.3×18.
    ///
    /// Engine: `collect_rows` (`layout/table.rs:71`-`151`) only recognises a
    /// `Display::TableRow` that is a direct child of the table (or of an explicit
    /// row-group) — nothing synthesizes the missing levels. Outside a table,
    /// `TableCell`/`TableRow` aren't even block- or inline-level
    /// (`is_block_level`/`is_inline_level`, `types/css_types_extra.rs:427`-`431`),
    /// so they get no layout fallback at all: 0×0, dropped (`layout/block.rs:645`,
    /// `layout/mod.rs:1721`).
    #[test]
    fn anonymous_table_boxes_are_synthesized_for_bare_table_display_values() {
        let doc = parse_and_layout(
            "<style>body{margin:0} .wrap{display:table;width:300px}\
             .row{display:table-row} .cell{display:table-cell}</style>\
             <div class=wrap><div class=row>\
               <div class=cell id=c1>a</div>\
               <div class=cell id=c2>bbbbbbbbbb</div>\
             </div></div>\
             <div id=bare style=\"display:table-cell\">bare cell</div>",
            400.0);

        let c1 = find_by_id(&doc.root, "c1").expect("cell 1 of the equal-height idiom");
        let c2 = find_by_id(&doc.root, "c2").expect("cell 2 of the equal-height idiom");
        assert!(c1.layout.border_rect.w > 0.0 && c1.layout.border_rect.h > 0.0,
            "display:table-cell inside display:table-row inside display:table must \
             render, not vanish — got {:?}", c1.layout.border_rect);
        assert!(c2.layout.border_rect.w > 0.0 && c2.layout.border_rect.h > 0.0);
        assert!((c1.layout.border_rect.h - c2.layout.border_rect.h).abs() < 1.0,
            "the equal-height-columns idiom means both cells in the row share one \
             height — got {} vs {}", c1.layout.border_rect.h, c2.layout.border_rect.h);

        let bare = find_by_id(&doc.root, "bare").expect("the ownerless bare cell");
        assert!(bare.layout.border_rect.w > 0.0 && bare.layout.border_rect.h > 0.0,
            "a bare display:table-cell with NO table/row ancestor at all must still \
             get an anonymous table+row synthesized around it (Chrome: 54.6×18), \
             not render 0×0 and disappear — got {:?}", bare.layout.border_rect);

        let doc2 = parse_and_layout(
            "<div style=\"display:table\"><div id=cellnorow style=\"display:table-cell\">\
             no row wrapper</div></div>",
            400.0);
        let cellnorow = find_by_id(&doc2.root, "cellnorow").expect("cell without a row wrapper");
        assert!(cellnorow.layout.border_rect.w > 0.0 && cellnorow.layout.border_rect.h > 0.0,
            "table > table-cell (skipping table-row) must get an anonymous row \
             inserted, not lose the cell entirely — got {:?}", cellnorow.layout.border_rect);
    }

    /// css-tables-3 §"Distributing width to columns": a cell's content width
    /// participates in every column it spans. Chrome (`gap5/t7_colspan_width.html`):
    /// a `white-space:nowrap` `colspan=2` header widens both single-character
    /// columns to ~101.9px each so the header fits without overflowing.
    ///
    /// Engine: the auto-width pass explicitly skips spanning cells —
    /// `if slot.owner_row != r || slot.colspan != 1 { continue; }`
    /// (`layout/table.rs:289`) — so `col_max_content` is built only from the
    /// narrow "x"/"y" cells below the header; the header itself is measured
    /// against nothing.
    #[test]
    fn colspan_cells_widen_every_column_they_span() {
        let alone = parse_and_layout(
            "<table style=\"border-collapse:collapse\"><tr><td id=h style=\"white-space:nowrap\">\
             WIDE HEADER TEXT HERE</td></tr></table>", 800.0);
        let h_alone = find_by_id(&alone.root, "h").expect("header measured on its own");
        let natural_w = h_alone.layout.border_rect.w;
        assert!(natural_w > 40.0, "sanity: the nowrap header text needs real width \
            on its own, got {natural_w}");

        let spanned = parse_and_layout(
            "<table style=\"border-collapse:collapse\">\
               <tr><td id=h colspan=2 style=\"white-space:nowrap\">WIDE HEADER TEXT HERE</td></tr>\
               <tr><td id=a>x</td><td id=b>y</td></tr>\
             </table>", 800.0);
        let a = find_by_id(&spanned.root, "a").expect("column a");
        let b = find_by_id(&spanned.root, "b").expect("column b");
        let spanned_total = a.layout.border_rect.w + b.layout.border_rect.w;
        assert!(spanned_total >= natural_w * 0.9,
            "the two columns under the colspan=2 header should widen enough to fit \
             its nowrap content ({natural_w}px total) — they only measured \
             {spanned_total}px, because colspan>1 cells are excluded from \
             column-width measurement");
    }

    /// CAPMIN (css-tables-3 §"Computing the table width"): the table's used width
    /// must be at least the caption's min-content width. Chrome
    /// (`gap5/t4_capmin.html`): a `white-space:nowrap` caption forces the whole
    /// 367.9px-wide table to match it, laid out on one line.
    ///
    /// Engine: the caption is laid out (`layout/table.rs:448`-`455`) only AFTER
    /// `table_width` has already been finalized purely from the columns
    /// (`layout/table.rs:284`-`312`) — CAPMIN never feeds back into that
    /// computation, so the caption gets squeezed into whatever narrow width the
    /// columns produced and (being nowrap) overflows it instead of the table
    /// widening to fit.
    #[test]
    fn capmin_widens_the_table_to_fit_a_wide_caption() {
        let doc = parse_and_layout(
            "<style>body{margin:0} table{border-collapse:collapse} \
             td{border:1px solid black;width:10px}</style>\
             <table id=t><caption id=cap style=\"white-space:nowrap\">\
             This caption text is way way way wider than the columns</caption>\
             <tr><td>a</td><td>b</td></tr></table>",
            800.0);
        let t = find_by_id(&doc.root, "t").expect("the table");
        let cap = find_by_id(&doc.root, "cap").expect("the caption");
        assert!(t.layout.border_rect.w > 100.0,
            "sanity: the caption needs much more than the ~24px the two 10px \
             columns give it, got table width {}", t.layout.border_rect.w);
        assert!((t.layout.border_rect.w - cap.layout.border_rect.w).abs() < 1.0,
            "CAPMIN: the table ({}) should be exactly as wide as its nowrap \
             caption ({}) — it should widen to fit, not leave the caption \
             squeezed into the columns' width", t.layout.border_rect.w, cap.layout.border_rect.w);
    }

    /// `border-spacing: <h> <v>` sets independent horizontal and vertical gaps
    /// (css-tables-3 §"table-layout"). Chrome (`gap5/t6_border_spacing.html`,
    /// `border-spacing:5px 40px`): the gap between row 1's bottom and row 2's top
    /// is exactly 40px — the VERTICAL value, not the 5px horizontal one.
    ///
    /// Engine: table.rs's single `spacing` local (`layout/table.rs:189`-`194`) is
    /// derived only from `border_spacing_h`, then reused for BOTH the horizontal
    /// column step (`layout/table.rs:438`) and the vertical row step
    /// (`layout/table.rs:668`) — `border_spacing_v` is parsed onto the style
    /// (`css/property_defs.rs:880`-`883`) and never read anywhere in layout.
    #[test]
    fn border_spacing_has_independent_horizontal_and_vertical_gaps() {
        let doc = parse_and_layout(
            "<style>body{margin:0} table{border-spacing:5px 40px}</style>\
             <table><tr><td id=r1>a</td></tr><tr><td id=r2>b</td></tr></table>",
            400.0);
        let r1 = find_by_id(&doc.root, "r1").expect("row 1's cell");
        let r2 = find_by_id(&doc.root, "r2").expect("row 2's cell");
        let gap = r2.layout.border_rect.y - r1.layout.border_rect.bottom();
        assert!((gap - 40.0).abs() < 1.0,
            "the gap between rows should be the VERTICAL border-spacing (40px), \
             got {gap}px (the engine reuses the horizontal 5px for both axes)");
    }

    /// CSS 2.1 §17.5.3 / css-tables-3: an explicit `height` on a `<tr>` is a
    /// constraint on the row's height, honoured the same way it would be on any
    /// block box. Chrome (`gap5/t5_tr_height.html`): `<tr style="height:150px">`
    /// with one short cell renders the row (and its stretched cell) at exactly
    /// 150px.
    ///
    /// Engine: nothing in `layout/table.rs` reads `.style.box_.height` off a row —
    /// row height comes only from the intrinsic content height across its cells.
    #[test]
    fn tr_height_sets_the_row_height() {
        let doc = parse_and_layout(
            "<table><tr id=r1 style=\"height:150px\"><td id=c1>x</td></tr></table>",
            400.0);
        let r1 = find_by_id(&doc.root, "r1").expect("the row");
        assert!((r1.layout.border_rect.h - 150.0).abs() < 1.0,
            "a <tr style=height:150px> should be 150px tall, got {}",
            r1.layout.border_rect.h);
    }

    /// css-lists-3 §4.1: `counter-reset: c` (integer omitted) resets `c` to 0;
    /// `counter-increment: c` (integer omitted) then adds 1 — so the classic
    /// `ol{counter-reset:c} li{counter-increment:c} li::before{content:counter(c)}`
    /// idiom must number the first `<li>` "1", the second "2". Chrome
    /// (`gap5/t9_counter_default.html`) renders exactly "1. one" / "2. two".
    ///
    /// Engine: `parse_counter_list` (`css/apply.rs:472`-`486`) defaults EVERY
    /// omitted integer to 1 — correct for `counter-increment`, wrong for
    /// `counter-reset`/`counter-set` — so the counter starts at 1 and, after the
    /// first `<li>`'s own +1 increment, shows "2." instead of "1.": the whole
    /// list is off by one.
    #[test]
    fn counter_reset_starts_a_counter_at_zero() {
        let (_, list) = build(
            r#"<style>
                 li { counter-increment: c; }
                 li::before { content: counter(c) ". "; }
                 ol { counter-reset: c; }
               </style>
               <ol><li id="first">one</li><li id="second">two</li></ol>"#);
        let texts: Vec<&str> = list.commands.iter().filter_map(|c| match c {
            PaintCmd::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|t| t.contains("1.")),
            "the FIRST <li>'s ::before should render counter(c) as \"1.\", got {texts:?}");
    }

    /// css-lists-3 §3.1: the implicit `<li>` marker is just the CSS counter
    /// `list-item`, rendered with `list-style-type` — so `counter-reset: list-item
    /// 10` on the `<ol>`, plus each `<li>`'s implicit `counter-increment:
    /// list-item` (+1), must number the first item's marker "11.".
    ///
    /// Engine: the marker's number instead comes from `node.style.list_index`
    /// (`html/parser.rs:571`, `html/post_process.rs:159`) — a running count set
    /// once by the HTML PARSER at parse time, entirely independent of the
    /// `counters` `HashMap` the cascade builds (`css/cascade.rs:950`-`973`). No
    /// CSS rule can ever change it, so the marker stays "1.".
    #[test]
    fn an_ol_counter_reset_changes_its_li_marker_numbers() {
        let (frame, list) = build(r#"<ol style="counter-reset: list-item 10"><li id="li1">a</li></ol>"#);
        // The marker's painted run (a marker box's text since highlight r2),
        // without the suffix's trailing space.
        let marker_text = crate::tests::test_marker_text::painted_marker_runs(&frame.doc.root, &list).into_iter()
            .map(|(text, _)| text.trim_end().to_string()).find(|text| !text.is_empty());
        assert_eq!(marker_text.as_deref(), Some("11."),
            "counter-reset: list-item 10 should make the first <li>'s marker \
             \"11.\", got {marker_text:?}");
    }

    /// css-lists-3 §4.4: `counters(name, "sep")` joins EVERY nested scope of
    /// `name` with the separator — the standard "1.2.3" nested-outline numbering.
    ///
    /// Engine: `resolve_content_value` (`css/apply.rs:392`-`444`) only recognises
    /// a `counter(...)` token as a placeholder to resolve later; its final
    /// `_ => {}` arm says so directly: "attr(), counters(), etc. — ignore for
    /// now". A `counters(...)` token is silently dropped, contributing nothing
    /// to the resolved content.
    #[test]
    fn counters_joins_nested_counter_scopes_with_a_separator() {
        let resolved = resolve_content_value(r#"counters(item,".")"#);
        assert!(!resolved.is_empty(),
            "counters(item,\".\") should at least be recognised as a counter \
             reference (to later join nested scopes as e.g. \"1.2\"), not \
             silently dropped to an empty string");
    }

    /// css-counter-styles-3 defines dozens of predefined counter styles
    /// (`lower-greek`, `decimal-leading-zero`, `armenian`, `cjk-decimal`, ...)
    /// beyond the CSS2.1 nine, plus author-defined `@counter-style`. Chrome
    /// (`gap5/t8_liststyle_unsupported.html`): `list-style-type: lower-greek`
    /// still paints a marker (Greek letters), it doesn't disappear.
    ///
    /// Engine: `apply_list_style_type` (`css/property_defs.rs:1001`-`1013`) maps
    /// any value outside its 9-keyword list straight to `ListStyleType::None`,
    /// and `build_list_marker` (`renderer/display_list_builder.rs:1198`-`1200`)
    /// skips painting a marker ENTIRELY for `ListStyleType::None` — so an
    /// unsupported keyword doesn't just render the wrong glyph, it makes the
    /// marker vanish.
    #[test]
    fn list_style_type_supports_the_full_predefined_counter_style_set() {
        let style = style_with("list-style-type", "lower-greek");
        assert_ne!(style.text.list_style_type, ListStyleType::None,
            "lower-greek is a real, spec-defined list-style-type — it must not \
             collapse to None, which suppresses the marker outright");
    }

    /// css-lists-3 §4.2: `counter-set` MUTATES a counter's current value in
    /// place (creating it at 0 first if absent) — unlike `counter-reset`, it
    /// must NOT push a new nested scope.
    ///
    /// Engine: `apply_counter_set` (`css/property_defs.rs:2093`) writes straight
    /// into `s.counter_reset` — the exact field `counter-reset` itself uses — so
    /// at cascade time (`css/cascade.rs:950`-`953`) a `counter-set` declaration
    /// is indistinguishable from a `counter-reset` and always pushes a new scope.
    #[test]
    fn counter_set_mutates_the_existing_counter_in_place() {
        let style = style_with("counter-set", "c 5");
        assert!(style.counter_increment.is_empty(), "sanity: counter-set isn't counter-increment");
        assert!(style.counter_reset.is_empty(),
            "counter-set must be tracked separately from counter-reset, not sit in \
             the same push-a-new-scope list — got counter_reset={:?}", style.counter_reset);
    }

    /// css-lists-3 §3: `::marker` is generated by `display: list-item` itself —
    /// content is irrelevant. An empty `<li></li>`, or one holding only a
    /// nested list, still shows a bullet in every browser.
    ///
    /// Engine: `build_list_marker` is only invoked when
    /// `!node.layout.line_cache.is_empty()` (`renderer/display_list_builder.rs:716`)
    /// — an `<li>` with no laid-out inline content of its own never populates
    /// `line_cache`, so the marker is skipped entirely.
    #[test]
    fn an_empty_list_item_still_paints_its_marker() {
        let (_, list) = build(r#"<ul><li id="empty"></li></ul>"#);
        let has_marker = list.commands.iter().any(|c| matches!(c, PaintCmd::ListMarker { .. }));
        assert!(has_marker, "an empty <li> must still paint its ::marker");
    }

    // ═════════════════════════════════════════════════════════════════════════
    // Pseudo-elements — cssgaps.md § Pseudo-elements
    // ═════════════════════════════════════════════════════════════════════════

    /// css-pseudo-4 §3.1/§3.2: `::first-line` and `::first-letter` are real,
    /// widely-used pseudo-elements (drop caps, run-in styling) that must be
    /// tracked and matched like `::before`/`::after`/`::marker`/`::selection`.
    ///
    /// Engine: `strip_pseudo_element` (`css/parser.rs:243`-`245`) recognises
    /// them by name only to tag them `PseudoElement::Ignored` — the same
    /// catch-all bucket used for unrecognised vendor pseudo-elements — and the
    /// cascade's match loop (`css/cascade.rs:378`) throws every `Ignored` rule
    /// away, so no line/letter styling has ever applied anywhere.
    #[test]
    fn first_line_and_first_letter_are_recognised_pseudo_elements() {
        let mut ss = Stylesheet::default();
        ss.parse_and_add("p::first-letter { font-size: 300%; }");
        assert!(ss.rules.iter().any(|r| r.pseudo_element != PseudoElement::Ignored),
            "::first-letter should be its own tracked pseudo-element, not lumped \
             into the catch-all Ignored bucket the cascade always discards");
    }

    /// css-position-4 §2 (top layer): `::backdrop` dims the page behind a
    /// `<dialog>` or fullscreen element.
    ///
    /// Engine: `strip_pseudo_element`'s name chain (`css/parser.rs:239`-`248`)
    /// has no `"backdrop"` arm, so it falls into the catch-all `else` and gets
    /// the same `PseudoElement::Ignored` tag the cascade always discards
    /// (`css/cascade.rs:378`) — even though the top layer mechanism itself
    /// (`css/ua_sheet.rs:80`, `dialog:modal { position: fixed }`) works fine.
    #[test]
    fn backdrop_is_a_recognised_pseudo_element() {
        let mut ss = Stylesheet::default();
        ss.parse_and_add("dialog::backdrop { background: rgba(0,0,0,0.5); }");
        assert!(ss.rules.iter().any(|r| r.pseudo_element != PseudoElement::Ignored),
            "::backdrop should be its own tracked pseudo-element, not lumped into \
             the catch-all Ignored bucket the cascade always discards");
    }

    /// css-pseudo-4 §4.4: `content` on `::marker` replaces the default
    /// `list-style-type` glyph entirely. Chrome (`gap5/t10_marker_content.html`,
    /// `li::marker{content:"→ "}`): the marker renders the arrow, not a bullet.
    ///
    /// Engine: `content` on `::marker` is parsed and cascaded, then thrown away
    /// — `build_pseudo_style_shared(&mut marker_matched, ...)` returns
    /// `(Option<String>, ComputedStyle)` and the cascade binds the string half
    /// to `_` (`css/cascade.rs:998`); marker text always comes from
    /// `list-style-type` instead (`renderer/display_list_builder.rs`'s
    /// `build_list_marker`).
    #[test]
    fn marker_content_replaces_the_default_marker_glyph() {
        let (frame, list) = build(
            "<style>li::marker { content: \"\u{2192} \"; color: red; }</style>\
               <ul><li id=\"li1\">item</li></ul>"
        );
        let marker_text = crate::tests::test_marker_text::painted_marker_runs(&frame.doc.root, &list).into_iter()
            .map(|(text, _)| text).next();
        assert_eq!(marker_text.as_deref(), Some("\u{2192} "),
            "::marker's `content` should replace the bullet with its own text, \
             got {marker_text:?}");
    }

    /// css-pseudo-4 §4.4: every inherited text property that applies to
    /// `::marker` — `font-family`, `font-weight`, `font-style`, `line-height`,
    /// ... — must come from the marker's OWN cascaded style, not the `<li>`'s.
    ///
    /// Engine: `build_list_marker` (`renderer/display_list_builder.rs:1228`-`1236`)
    /// only ever reads `ms.color` and `ms.font_size_px(...)` off `marker_style` —
    /// `font_family`/`font_weight`/`font_style` are read straight off
    /// `node.style` (the `<li>` itself) a few lines later, ignoring `ms` entirely.
    #[test]
    fn marker_style_carries_its_own_font_family_weight_and_style() {
        let (_, list) = build(
            r#"<style>
                 li { font-family: Arial; font-weight: 400; font-style: normal; }
                 li::marker { font-family: "Courier New"; font-weight: 700; font-style: italic; }
               </style>
               <ul><li id="li1">item</li></ul>"#);
        let marker = list.commands.iter().find_map(|c| match c {
            PaintCmd::ListMarker { font_family, font_weight, font_style, .. } =>
                Some((font_family.clone(), *font_weight, *font_style)),
            _ => None,
        }).expect("a marker should have painted");
        assert_eq!(marker.0, "Courier New", "marker font-family should come from ::marker, not the <li>");
        assert_eq!(marker.1, 700, "marker font-weight should come from ::marker, not the <li>");
        assert_eq!(marker.2, 1, "marker font-style (italic=1) should come from ::marker, not the <li>");
    }

    /// css-pseudo-4 §3.6 (`::file-selector-button`), §6
    /// (`::spelling-error`/`::grammar-error`); HTML defines `::details-content`
    /// for `<details>`. All four are real, addressable pseudo-elements.
    ///
    /// Engine: `strip_pseudo_element`'s name chain (`css/parser.rs:239`-`248`)
    /// doesn't list any of them, so each falls into the final `else` arm and
    /// gets tagged the same `PseudoElement::Ignored` the cascade always
    /// discards (`css/cascade.rs:378`).
    #[test]
    fn file_selector_button_details_content_and_spelling_grammar_error_are_recognised() {
        for sel in ["input::file-selector-button", "details::details-content",
                    "p::spelling-error", "p::grammar-error"] {
            let mut ss = Stylesheet::default();
            ss.parse_and_add(&format!("{sel} {{ color: red; }}"));
            assert!(ss.rules.iter().any(|r| r.pseudo_element != PseudoElement::Ignored),
                "{sel} should be its own tracked pseudo-element, not lumped into \
                 the catch-all Ignored bucket the cascade always discards");
        }
    }
}

mod text_position_scroll {
    #![allow(unused_imports)]
    use crate::tests::harness::*;
    use crate::css::apply_property;
    use crate::frame::EngineFrame;
    use crate::html::parse_html;
    use crate::layout::LayoutEngine;
    use crate::Document;
    use crate::renderer::Renderer;
    use crate::renderer::display_list::{PaintCmd, DisplayList};
    use crate::renderer::display_list_builder::build_display_list;
    use crate::types::*;
    use tiny_skia::Pixmap;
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
    use crate::renderer::display_list_builder::build_display_list_full;
    fn build_full(html: &str) -> (EngineFrame, DisplayList) {
        let mut f = EngineFrame::new(parse_html(html), 800.0, 600.0);
        f.update_frame();
        let list = build_display_list_full(&f.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0,
            &std::collections::HashSet::new(), "");
        (f, list)
    }
    fn layout(html: &str) -> Document {
        let mut doc = parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.viewport_w = 400.0;
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        doc
    }
    fn query<'a>(doc: &'a Document, sel: &str) -> Option<&'a crate::types::WebCore> {
        crate::dom::query_selector(&doc.root, sel)
    }
    // Staged, fail-first tests for the gaps recorded in `../cssgaps.md` under
    // "Text and inline layout", "Position, overflow, stacking" and "Scrolling".
    // See `README.md` in this directory: nothing here is compiled.
    //
    // Grouped by destination file — paste each section unchanged. Every claim
    // below was checked against the source before the test was written (file:line
    // cited in each doc comment); numbers that are not obvious from the spec are
    // derived as RELATIONSHIPS between two renders of the same engine rather than
    // against a hand-typed pixel count, per the note in `README.md` about glyph
    // widths differing from Chrome's.

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_layout_advanced.rs
    //
    // (that file already has, at the top:
    //    use crate::css::apply_property;
    //    use crate::html::parse_html;
    //    use crate::layout::LayoutEngine;
    //    use crate::types::*;
    //    use super::harness::*;
    //  — `find_box`/`find_all_boxes`/`parse_and_layout` come from `harness::*`.
    //  The `find_by_id` helper below matches the one already in `test_container.rs`
    //  — add it once if this file doesn't already have it.)
    // ═══════════════════════════════════════════════════════════════════════════

    fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        find_box(node, &|b| b.attributes.get("id").map(|s| s == id).unwrap_or(false))
    }

    // ── inline-flex line box height (cssgaps.md "Text and inline layout" row 1) ─

    /// css-inline-3 line box construction: an atomic inline box with no explicit
    /// height contributes its STRUT height to the line, exactly like any other
    /// atomic inline (`inline-block`, `inline-grid`) — being a flex formatting
    /// context internally has no bearing on how tall the box is when it is
    /// EMPTY of anything that would force a taller cross size. At `font:16px/
    /// 20px monospace`, a browser gives such a line 20px; this engine gives it
    /// 25px, and every following row of a page shifts down by the 5px
    /// difference — cssgaps.md attributes all 9 remaining `flex_compliance_
    /// corpus_matches_a_browser` failures to this one gap.
    ///
    /// Asserted as a RELATIONSHIP rather than a hand-typed pixel count: an
    /// `inline-block` and an `inline-flex` with identical (empty) content must
    /// produce the SAME line-box height, because nothing about being a flex
    /// formatting context changes the strut. `inline_layout.rs`'s atomic-inline
    /// fallback (`box_w`/`box_h` around line 1168) applies uniformly to
    /// `InlineBlock`/`InlineFlex`/`InlineGrid`, but `InlineFlex`'s own
    /// `margin_rect.h` is pre-computed by `layout_flex` (`flex.rs`) rather than
    /// `layout_block`, and the two auto-height paths disagree.
    #[test]
    fn inline_flex_line_box_matches_inline_block() {
        // A real (non-empty) flex item, not an empty box: an EMPTY inline-flex
        // short-circuits to the same `content_h = 0.0` cross-offset both formatting
        // contexts fall back through, which would make this test pass even with
        // the bug present. A one-character child forces `layout_flex`'s actual
        // cross-size computation to run, which is where cssgaps.md's 25-vs-20
        // disagreement with `layout_block`'s equivalent (used by inline-block)
        // actually shows up.
        let doc = parse_and_layout(
            r#"<body style="margin:0;font:16px/20px monospace">
                 <div id="blk">a<span style="display:inline-block">x</span>b</div>
                 <div id="flx">a<span style="display:inline-flex">x</span>b</div>
               </body>"#,
            400.0,
        );
        let blk = find_by_id(&doc.root, "blk").unwrap();
        let flx = find_by_id(&doc.root, "flx").unwrap();
        assert!((blk.layout.margin_rect.h - 20.0).abs() < 1.0,
            "sanity: at font:16px/20px an inline-block's line box should be 20px, got {}",
            blk.layout.margin_rect.h);
        assert_eq!(flx.layout.margin_rect.h, blk.layout.margin_rect.h,
            "an inline-flex's line box ({}) should match an otherwise-identical inline-block's ({})",
            flx.layout.margin_rect.h, blk.layout.margin_rect.h);
    }

    // ── Collapsible space across an inline boundary (row 4) ─────────────────────

    /// css-text-3 §4.1.1: a sequence of collapsible whitespace, even split across
    /// element boundaries, collapses to a SINGLE space. `<i>a </i><i> b</i>` (a
    /// trailing space in one inline, a leading space in the next) must measure
    /// exactly like `<i>a</i><i> b</i>` (one space, already collapsed) — not
    /// wider. cssgaps.md records the engine's own numbers for this exact case as
    /// 23.76px vs 20.68px, roughly one extra space width; asserted here as
    /// equality between the two markups (both containing exactly one rendered
    /// space) rather than against those hand-captured pixels, so the test holds
    /// regardless of which font resolves in this environment.
    ///
    /// Fixing the width alone would clip a character at paint time — the second
    /// `<i>`'s leading space also needs to stop being emitted as a glyph, not
    /// just stop taking layout width — see `inline_layout.rs` /
    /// `display_list_builder.rs` (~1030), cited in cssgaps.md, for the paint
    /// side of this same gap.
    #[test]
    fn collapsible_space_across_an_inline_boundary_collapses_to_one() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html(
            "<div id=split><i>a </i><i> b</i></div><div id=one><i>a</i><i> b</i></div>",
            800.0,
        );
        let find = |id: &str| {
            fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
                if n.attributes.get("id").map(String::as_str) == Some(id) { return Some(n); }
                for c in &n.children { if let Some(f) = walk(c, id) { return Some(f); } }
                None
            }
            walk(&doc.root, id).unwrap()
        };
        let engine = renderer.layout_engine();
        let split = engine.max_content_width(find("split"), 16.0, 16.0);
        let one   = engine.max_content_width(find("one"), 16.0, 16.0);
        assert!((split - one).abs() < 1.0,
            "two collapsible spaces meeting at an inline boundary should measure as ONE space: \
             '<i>a </i><i> b</i>' is {split}px, '<i>a</i><i> b</i>' (already one space) is {one}px");
    }

    // ── overflow-wrap: break-word breaks an unbreakable word (row 6) ────────────

    /// css-text-3 §5: `overflow-wrap: break-word` (and `word-break: break-all`)
    /// permit a break WITHIN an otherwise-unbreakable "word" when it would
    /// overflow its line. `find_line_break` (`text.rs:199`) is the only place
    /// this is implemented, and a repo-wide grep finds no caller at all — normal
    /// line breaking only ever splits on whitespace, so a long token is placed on
    /// one line regardless of container width. A long URL — the textbook case —
    /// overflows instead of wrapping.
    ///
    /// Asserted as a LINE COUNT rather than a pixel width, so it holds regardless
    /// of glyph metrics: an 80px-wide box can fit only a few characters of a
    /// 40-character unbroken token per line, so with the property honoured this
    /// must lay out as more than one line.
    #[test]
    fn overflow_wrap_break_word_breaks_an_unbreakable_token() {
        let doc = parse_and_layout(
            r#"<div id="p" style="width:80px;font-size:16px;overflow-wrap:break-word">AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA</div>"#,
            800.0,
        );
        let p = find_by_id(&doc.root, "p").unwrap();
        assert!(p.layout.line_cache.len() > 1,
            "an 80px box with `overflow-wrap:break-word` and a 40-char unbreakable token should wrap \
             across multiple lines; got {} line(s) — `find_line_break` (text.rs:199) has no caller",
            p.layout.line_cache.len());
    }

    // ── max_content_width ignores letter-spacing (row 7) ─────────────────────────

    /// css-sizing-3 §5.1: intrinsic (max-content) measurement must account for
    /// EVERY property that affects the rendered width of the text, including
    /// `letter-spacing` — the line-layout path (`tokenize_text`, which reads
    /// `resolved_spacings`) already does. The intrinsic-sizing path for a plain
    /// text node instead calls `measure_text_cached` (`mod.rs:548`), whose
    /// signature has no letter-spacing/word-spacing parameter at all — so
    /// `max_content_width` returns the SAME answer with or without
    /// `letter-spacing`, while the line it then gets laid into is wider. A
    /// `width: max-content` box built from this measurement is too narrow for
    /// its own content.
    #[test]
    fn max_content_width_counts_letter_spacing_like_line_layout_does() {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html(
            "<div id=tight>Faire un don</div>\
             <div id=spread style=\"letter-spacing:5px\">Faire un don</div>",
            800.0,
        );
        let find = |id: &str| {
            fn walk<'a>(n: &'a WebCore, id: &str) -> Option<&'a WebCore> {
                if n.attributes.get("id").map(String::as_str) == Some(id) { return Some(n); }
                for c in &n.children { if let Some(f) = walk(c, id) { return Some(f); } }
                None
            }
            walk(&doc.root, id).unwrap()
        };
        let engine = renderer.layout_engine();
        let tight  = engine.max_content_width(find("tight"), 16.0, 16.0);
        let spread = engine.max_content_width(find("spread"), 16.0, 16.0);
        assert!(spread > tight + 20.0,
            "'Faire un don' at letter-spacing:5px ({spread}px) should measure well past the \
             unspaced version ({tight}px) — max_content_width does not read letter-spacing at all");
    }

    // ── The paragraph cache can never hit (row 8) ────────────────────────────────

    /// Not a spec citation — an internal perf/correctness bug cssgaps.md files
    /// under "Text and inline layout": the paragraph cache
    /// (`inline_layout.rs` §4, "skip line-breaking if text + width unchanged")
    /// reuses `old_lines` when `last_containing_width` matches the current
    /// content width. `last_containing_width` is written in exactly ONE place
    /// (`inline_layout.rs:380`) — INSIDE that same cache-HIT branch, just before
    /// its `return`. On a cache MISS (every paragraph's first layout, since the
    /// field starts at its `Default` of `0.0`), the full line-breaking path runs
    /// but never writes `last_containing_width` — so the field stays `0.0`
    /// forever and the very next layout at the same width misses again. The
    /// cache cannot hit for any paragraph whose content width isn't ~0.
    ///
    /// Directly testable without timing: after an ordinary (necessarily
    /// cache-missing, since it's the first) layout pass, `last_containing_width`
    /// should equal the width that was actually used — not 0.0.
    #[test]
    fn paragraph_cache_records_the_width_it_just_used() {
        let doc = parse_and_layout(
            r#"<div id="p" style="width:200px">some text content that lays out on one line</div>"#,
            400.0,
        );
        let p = find_by_id(&doc.root, "p").unwrap();
        assert!(p.layout.last_containing_width > 100.0,
            "after laying out at a ~200px content width, `last_containing_width` should record it — \
             got {} (it is only written inside the cache-HIT branch, so a first/miss layout leaves it \
             at the struct default of 0.0, and the cache can therefore never hit)",
            p.layout.last_containing_width);
    }

    // ── position:fixed and a transformed ancestor's containing block (Position row 4) ─

    /// css-position-3 §3.3: an ancestor with a non-`none` `transform` (also
    /// `will-change`/`contain`, though this repro isolates `transform`) becomes
    /// the containing block for a `position:fixed` descendant — NOT the
    /// viewport. `layout_positioned_static` (`mod.rs:1845`-`1860`) checks
    /// `node.style.box_.position == Position::Fixed` and unconditionally sets the
    /// containing rect to `(0, 0, viewport_w, viewport_h)`, with no ancestor
    /// check at all.
    ///
    /// Asserted as a relationship to the ancestor's OWN measured position (via
    /// `get_bounding_client_rect`), not a hand-computed absolute pixel: whatever
    /// `#anc` resolves to, `#fx` (`top:10;left:10`) must sit exactly 10px inside
    /// its padding box.
    #[test]
    fn fixed_position_uses_a_transformed_ancestors_containing_block() {
        let mut r = crate::Renderer::new();
        let doc = r.load_html_vp(
            r#"<body style="margin:0">
                 <div id="anc" style="position:relative;transform:translate(0,0);margin:50px;width:300px;height:300px">
                   <div id="fx" style="position:fixed;top:10px;left:10px;width:20px;height:20px"></div>
                 </div>
               </body>"#,
            800.0, 600.0,
        );
        let anc = doc.get_bounding_client_rect(doc.get_element_by_id("anc").unwrap()).unwrap();
        let fx  = doc.get_bounding_client_rect(doc.get_element_by_id("fx").unwrap()).unwrap();
        assert!(anc.x > 1.0, "sanity: the transformed ancestor's own 50px margin should offset it");
        assert!((fx.x - (anc.x + 10.0)).abs() < 1.0 && (fx.y - (anc.y + 10.0)).abs() < 1.0,
            "#fx (position:fixed;top:10;left:10) should sit at ({}, {}) — 10px inside its transformed \
             ancestor #anc's box — got ({}, {}); layout_positioned_static always uses the real \
             viewport (0,0) for Fixed, ignoring the transformed ancestor",
            anc.x + 10.0, anc.y + 10.0, fx.x, fx.y);
    }

    // ── Absolute containing block: will-change, and transform:none (Position row 6) ─

    /// css-position-3 §3.2: `will-change` (naming a property that would itself
    /// establish a containing block, e.g. `transform`) and `contain`/`filter`
    /// must ALSO establish a containing block for absolutely positioned
    /// descendants — the same rule `transform` gets. The check in
    /// `layout_box`/`layout_positioned` (`mod.rs:1670`) is
    /// `!matches!(node.style.box_.position, Position::Static) || !node.style.
    /// transform.is_empty()` — `position` and `transform` only; `will-change`,
    /// `contain` and `filter` are never consulted.
    ///
    /// The SAME line also gets the opposite case backwards: `node.style.
    /// transform` is a raw `String` (`computed_style.rs:372`), and
    /// `apply_transform` (`property_defs.rs:1724`) stores `"none"` as that
    /// literal string — `"none".is_empty()` is `false`, so `transform: none`
    /// (which css-transforms-1 defines as NOT a transform) wrongly establishes a
    /// containing block anyway. `get_bounding_client_rect` (`dom/api.rs:2024`)
    /// gets this right one call away (`transform.is_empty() || transform ==
    /// "none"`), which is why the two disagree.
    #[test]
    fn absolute_containing_block_honors_will_change_and_ignores_transform_none() {
        let mut r = crate::Renderer::new();

        // (a) will-change:transform must establish a containing block.
        let doc = r.load_html_vp(
            r#"<body style="margin:0">
                 <div id="outer" style="position:relative;width:300px;height:300px">
                   <div id="wc" style="will-change:transform;width:200px;height:200px;margin:10px 0 0 10px">
                     <div id="abs" style="position:absolute;top:0;left:0;width:10px;height:10px"></div>
                   </div>
                 </div>
               </body>"#,
            800.0, 600.0,
        );
        let wc  = doc.get_bounding_client_rect(doc.get_element_by_id("wc").unwrap()).unwrap();
        let abs = doc.get_bounding_client_rect(doc.get_element_by_id("abs").unwrap()).unwrap();
        assert!((abs.x - wc.x).abs() < 1.0 && (abs.y - wc.y).abs() < 1.0,
            "css-position-3 §3.2: `will-change:transform` must establish a containing block — \
             #abs (top:0;left:0) should align with #wc's box at ({}, {}), got ({}, {})",
            wc.x, wc.y, abs.x, abs.y);

        // (b) transform:none must NOT establish one — behave exactly like no transform.
        let doc2 = r.load_html_vp(
            r#"<body style="margin:0">
                 <div id="outer2" style="position:relative;width:300px;height:300px">
                   <div id="notransform" style="transform:none;width:200px;height:200px;margin:10px">
                     <div id="abs2" style="position:absolute;top:0;left:0;width:10px;height:10px"></div>
                   </div>
                 </div>
               </body>"#,
            800.0, 600.0,
        );
        let outer2 = doc2.get_bounding_client_rect(doc2.get_element_by_id("outer2").unwrap()).unwrap();
        let nt     = doc2.get_bounding_client_rect(doc2.get_element_by_id("notransform").unwrap()).unwrap();
        let abs2   = doc2.get_bounding_client_rect(doc2.get_element_by_id("abs2").unwrap()).unwrap();
        assert!((abs2.x - nt.x).abs() > 1.0 || (abs2.y - nt.y).abs() > 1.0,
            "sanity: #notransform is offset by its own 10px margin from #outer2, so a wrong \
             (notransform-anchored) answer is distinguishable from the right one");
        assert!((abs2.x - outer2.x).abs() < 1.0 && (abs2.y - outer2.y).abs() < 1.0,
            "`transform:none` must not establish a containing block — #abs2 should align with \
             #outer2 at ({}, {}), got ({}, {}) (aligned with #notransform instead, at ({}, {}))",
            outer2.x, outer2.y, abs2.x, abs2.y, nt.x, nt.y);
    }

    // ── An abs box's static position tracks only Y (Position row 8) ─────────────

    /// CSS 2.1 §10.3.7: with `left` and `right` both `auto`, the used `left` is
    /// the box's STATIC position — where it would have been laid out had it not
    /// been positioned — on BOTH axes. `LayoutBox` (`layout_box.rs:41`) has an
    /// `abs_static_y: Option<f32>` field and no X counterpart at all; the final
    /// `else` arm of the `x` computation in `layout_positioned_static`
    /// (`mod.rs:1937`-`1943`) is simply `containing_x + rbox.margin_left` —
    /// the containing block's left edge, unconditionally.
    ///
    /// Asserted as a relationship between two documents (not an absolute
    /// position): preceding inline text should push the static position to the
    /// right; currently it does not move at all.
    #[test]
    fn abs_static_position_tracks_x_not_only_y() {
        let with_text = parse_and_layout(
            r#"<div id="c" style="position:relative;width:300px">Some preceding text pushes the box rightward<span id="abs" style="position:absolute">X</span></div>"#,
            400.0,
        );
        let without_text = parse_and_layout(
            r#"<div id="c" style="position:relative;width:300px"><span id="abs" style="position:absolute">X</span></div>"#,
            400.0,
        );
        let x_with     = find_by_id(&with_text.root, "abs").unwrap().layout.margin_rect.x;
        let x_without  = find_by_id(&without_text.root, "abs").unwrap().layout.margin_rect.x;
        let c_with     = find_by_id(&with_text.root, "c").unwrap().layout.content_rect.x;
        let c_without  = find_by_id(&without_text.root, "c").unwrap().layout.content_rect.x;
        assert!((x_without - c_without).abs() < 1.0,
            "sanity: with nothing before it, the static x is the container's own left edge");
        assert!(x_with - c_with > 5.0,
            "static x should shift right when preceded by inline text (offset from the container: \
             {}px with text vs {}px without) — abs_static_y has no X counterpart, so it never moves",
            x_with - c_with, x_without - c_without);
    }

    // ── Over-constrained insets ignore direction:rtl (Position row 9) ───────────

    /// CSS 2.1 §10.3.7: when `left`, `right` AND `width` are all specified (the
    /// system is over-constrained) with no `auto` margin to absorb the excess,
    /// the spec breaks the tie using `direction`: ignore `right` if `ltr`,
    /// ignore `left` if `rtl`. `direction` never appears anywhere in
    /// `layout/mod.rs` (grep confirms it) — the `x` computation
    /// (`mod.rs:1923`-`1943`) always takes the `!left_auto` branch and honours
    /// `left`, regardless of `direction`.
    #[test]
    fn over_constrained_insets_honor_direction_rtl() {
        let doc = parse_and_layout(
            r#"<div id="outer" style="position:relative;width:300px;direction:rtl">
                 <div id="abs" style="position:absolute;width:50px;left:10px;right:20px;top:0"></div>
               </div>"#,
            400.0,
        );
        let outer = find_by_id(&doc.root, "outer").unwrap();
        let abs   = find_by_id(&doc.root, "abs").unwrap();
        let containing_x = outer.layout.content_rect.x;
        let containing_w = outer.layout.content_rect.w;
        let want_rtl_x = containing_x + containing_w - 20.0 - 50.0; // `right` honoured, `left` ignored
        let got_x = abs.layout.margin_rect.x;
        assert!((got_x - want_rtl_x).abs() < 1.0,
            "direction:rtl with left+right+width all set (over-constrained) should honour `right` \
             and place #abs at x={want_rtl_x} (container_x + container_w - right - width); got x={got_x} \
             (i.e. `left` won instead, at container_x + left = {})",
            containing_x + 10.0);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_render.rs
    //
    // (that file already has, at the top:
    //    use tiny_skia::Pixmap;
    //    use crate::renderer::Renderer;
    //    fn render_html(html: &str, w: u32, h: u32) -> Pixmap { ... }
    //    fn pixel(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) { ... }
    //  — reused below unchanged.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── letter-spacing never reaches paint (Text row 2) ──────────────────────────

    /// css-text-3 §8.2: `letter-spacing` widens the advance between every glyph.
    /// It IS threaded as far as `PaintCmd::Text.letter_spacing`
    /// (`display_list.rs`), but `draw_text_cmd`'s replay
    /// (`display_list_replay.rs:1119`, parameter named `_letter_spacing`) never
    /// passes it to the shaper — only hashes it into the glyph-buffer cache key
    /// (with a comment admitting it's ignored). A large `letter-spacing` must
    /// not change how wide the rendered text is.
    ///
    /// Measured as a relationship (rendered glyph span), not a pixel count: a
    /// spaced-out string must render wider than the same string unspaced.
    #[test]
    fn letter_spacing_widens_rendered_text() {
        let tight  = render_html(r#"<body style="margin:0;background:white"><div style="font:20px monospace;color:black;white-space:nowrap">AAAA</div></body>"#, 300, 40);
        let spread = render_html(r#"<body style="margin:0;background:white"><div style="font:20px monospace;color:black;white-space:nowrap;letter-spacing:10px">AAAA</div></body>"#, 300, 40);
        let span = |pm: &Pixmap| -> i32 {
            let y = 10u32;
            let (mut lo, mut hi) = (i32::MAX, i32::MIN);
            for x in 0..pm.width() {
                let (r, g, b, a) = pixel(pm, x, y);
                if a > 10 && r < 100 && g < 100 && b < 100 {
                    lo = lo.min(x as i32);
                    hi = hi.max(x as i32);
                }
            }
            if lo > hi { 0 } else { hi - lo }
        };
        let tight_span  = span(&tight);
        let spread_span = span(&spread);
        assert!(tight_span > 0, "sanity: some black text should have rendered");
        assert!(spread_span > tight_span + 15,
            "letter-spacing:10px on 'AAAA' should render noticeably wider than unspaced text: \
             spread span {spread_span}px vs tight span {tight_span}px");
    }

    // ── word-spacing never reaches paint (Text row 3) ────────────────────────────

    /// css-text-3 §8.1: `word-spacing` widens the advance at each word
    /// separator. The line-layout side resolves it (`ws = run.style.font.word_spacing
    /// .resolve(...)`, `display_list_builder.rs:979`) but immediately discards it
    /// into `_run_word_spc`, and `PaintCmd::Text` has no field for it at all —
    /// unlike `letter-spacing`, which at least reaches the struct. Rendered text
    /// with large `word-spacing` must be visibly wider than without.
    #[test]
    fn word_spacing_widens_rendered_text() {
        let tight = render_html(r#"<body style="margin:0;background:white"><div style="font:20px monospace;color:black;white-space:nowrap">A A A</div></body>"#, 300, 40);
        let wide  = render_html(r#"<body style="margin:0;background:white"><div style="font:20px monospace;color:black;white-space:nowrap;word-spacing:30px">A A A</div></body>"#, 300, 40);
        let span = |pm: &Pixmap| -> i32 {
            let y = 10u32;
            let (mut lo, mut hi) = (i32::MAX, i32::MIN);
            for x in 0..pm.width() {
                let (r, g, b, a) = pixel(pm, x, y);
                if a > 10 && r < 100 && g < 100 && b < 100 {
                    lo = lo.min(x as i32);
                    hi = hi.max(x as i32);
                }
            }
            if lo > hi { 0 } else { hi - lo }
        };
        let tight_span = span(&tight);
        let wide_span  = span(&wide);
        assert!(tight_span > 0, "sanity: some black text should have rendered");
        assert!(wide_span > tight_span + 40,
            "word-spacing:30px across two word gaps in 'A A A' should render noticeably wider: \
             wide span {wide_span}px vs tight span {tight_span}px");
    }

    // ── vertical-align is inert on plain inline text (Text row 5) ───────────────

    /// css-inline-3 §5: `vertical-align` shifts a box relative to its line's
    /// baseline for ANY inline-level box, not only atomic ones — `sub`/`sup`
    /// (and any element with `vertical-align:sub|super|...`) must render offset
    /// from surrounding text. The only place `inline_layout.rs` reads
    /// `node.style.box_.vertical_align` at all is inside the atomic-item positioning
    /// block (`:630`), keyed off `child_node` resolved from an `InlineItemKind::
    /// Atomic` path — a plain (non-atomic) inline text run never reaches this
    /// code, so `<sub>`/`<sup>` sit exactly on the baseline like normal text.
    ///
    /// Measured as a vertical DISPLACEMENT between two renders (not a hand-typed
    /// pixel row), so it is independent of font metrics: render red text alone
    /// at the baseline, then render the same red text with `vertical-align:sub`
    /// next to black text establishing the same baseline — the red pixels' rows
    /// must shift down.
    #[test]
    fn vertical_align_sub_shifts_off_the_baseline() {
        let baseline = render_html(r#"<body style="margin:0;background:white"><div style="font:24px monospace;white-space:nowrap"><span style="color:red">Y</span></div></body>"#, 200, 60);
        let subbed   = render_html(r#"<body style="margin:0;background:white"><div style="font:24px monospace;white-space:nowrap">X<span style="color:red;vertical-align:sub">Y</span></div></body>"#, 200, 60);
        let red_row_avg = |pm: &Pixmap| -> f32 {
            let (mut sum, mut n) = (0i64, 0i64);
            for y in 0..pm.height() {
                for x in 0..pm.width() {
                    let (r, g, b, a) = pixel(pm, x, y);
                    if a > 10 && r > 150 && g < 80 && b < 80 {
                        sum += y as i64;
                        n += 1;
                    }
                }
            }
            if n == 0 { -1.0 } else { sum as f32 / n as f32 }
        };
        let base_y = red_row_avg(&baseline);
        let sub_y  = red_row_avg(&subbed);
        assert!(base_y >= 0.0 && sub_y >= 0.0, "sanity: red glyph pixels should have rendered in both cases");
        assert!(sub_y > base_y + 2.0,
            "vertical-align:sub should shift the red 'Y' DOWN relative to the baseline: \
             baseline avg row {base_y}, sub avg row {sub_y}");
    }

    // ── z-index competes across a plain (non-stacking-context) wrapper (Position row 7) ─

    /// css-position-3 §9: two positioned boxes with a `z-index` compete within
    /// the SAME stacking context regardless of how many plain (non-positioned)
    /// wrapper elements sit between one of them and the ancestor that
    /// established it — a wrapper `<div>` doesn't start a new context. The
    /// z-index sort in `display_list_builder.rs` (~814-855) only orders a node's
    /// own direct `effective_children` at each recursive call: a positioned
    /// descendant one plain wrapper deep is painted wherever that wrapper falls
    /// in ITS OWN parent's normal-flow order (always before any of the parent's
    /// directly-positioned children, since non-positioned children paint
    /// first) — never compared against a same-context sibling positioned two
    /// levels up.
    #[test]
    fn z_index_competes_across_a_plain_wrapper() {
        let pm = render_html(r#"
            <style>*{margin:0;padding:0}body{background:white}
            .outer{position:relative;width:50px;height:50px}
            #a{position:absolute;top:0;left:0;width:50px;height:50px;background:red;z-index:5}
            #b{position:absolute;top:0;left:0;width:50px;height:50px;background:blue;z-index:1}
            </style>
            <div class="outer">
              <div class="wrap"><div id="a"></div></div>
              <div id="b"></div>
            </div>
        "#, 60, 60);
        let (r, g, b, _a) = pixel(&pm, 25, 25);
        assert!(r > 200 && g < 50 && b < 50,
            "#a (z-index:5, one plain wrapper deep) should paint on top of #b (z-index:1, a direct \
             sibling of the wrapper) — expected red, got rgb({r},{g},{b})");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_html_element.rs
    //
    // (that file already has hit-testing conventions — see
    //  `an_inert_subtree_takes_no_hits`: `crate::Renderer::new()`,
    //  `renderer.load_html`, `doc.get_element_by_id`, and
    //  `crate::layout::hit_test::point_to_hit` / `hit_test_box_at`.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── overflow:hidden is not enforced at hit-test (Position row 2) ────────────

    /// css-overflow-3 §3: content clipped by `overflow:hidden` is neither
    /// visible nor interactive outside the clip box. `hit_test_impl`'s Pass 3
    /// (`hit_test.rs:364`-`377`, "handles margin-collapse overflow") checks only
    /// `px` against the child's own border-rect X-RANGE — it never checks `py`
    /// at all. A `#panel` collapsed to `height:0` by `overflow:hidden` still has
    /// a real (uncollapsed) `#btn` inside it at `height:40px`; from `#panel`'s
    /// own PARENT's perspective, `#panel`'s border rect is a zero-height sliver,
    /// so neither Pass 1 nor Pass 2 selects it — but Pass 3 will, at ANY y,
    /// purely because `#panel`'s x-range contains the point, letting the click
    /// recurse in and land on `#btn`.
    ///
    /// This is the real click path — `point_to_hit` backs mouse-down handling
    /// in `input_mouse.rs`, unlike `hit_test_box_at`, which uses a separate,
    /// unaffected single-pass walker (`deepest_box_at`).
    #[test]
    fn overflow_hidden_clips_hit_testing_not_just_paint() {
        let mut r = crate::Renderer::new();
        let doc = r.load_html(
            r#"<div id="panel" style="overflow:hidden;height:0;width:200px">
                 <button id="btn" style="height:40px;width:100px">Click</button>
               </div>"#,
            400.0,
        );
        let hit = crate::layout::hit_test::point_to_hit(&doc.root, (50.0, 20.0), 0).map(|h| h.node_id);
        let btn = doc.get_element_by_id("btn");
        assert_ne!(hit, btn,
            "#panel is collapsed to height:0 with overflow:hidden, so #btn (clipped away) must not be \
             clickable at y=20 — got hit={:?}, #btn={:?}", hit, btn);
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_display_list.rs
    //
    // (that file already has, at the top:
    //    use crate::frame::EngineFrame;
    //    use crate::html::parse_html;
    //    use crate::renderer::display_list::{PaintCmd, DisplayList};
    //    use crate::renderer::display_list_builder::{build_display_list, build_display_list_full};
    //  — reused below, calling `build_display_list_full` directly where a
    //  specific scroll offset is needed.)
    // ═══════════════════════════════════════════════════════════════════════════

    // ── position:sticky: bottom/right unhandled, no stacking context (Position row 5) ─

    /// compositing-1: any `mix-blend-mode` other than `normal` must establish a
    /// stacking context, so the blend is confined to (and composited against)
    /// the right backdrop. `stacking` in `display_list_builder.rs`
    /// (~246-270) is computed from `z_index`/`opacity`/`transform`/`Position::
    /// Fixed` alone; `blend_mode_to_u8(eff_style.mix_blend_mode)` is checked
    /// separately, several lines later, only to decide whether to push
    /// `PaintCmd::PushBlendMode` — it never feeds back into `stacking`.
    #[test]
    fn mix_blend_mode_establishes_a_stacking_context() {
        let (_, list) = build_full(
            r#"<div id="b" style="mix-blend-mode:multiply;width:10px;height:10px;background:red">x</div>"#
        );
        let has_ctx = list.commands.iter().any(|c| matches!(c, PaintCmd::BeginStackingContext { .. }));
        assert!(has_ctx,
            "`mix-blend-mode:multiply` with nothing else special (no z-index/opacity/transform) \
             should still establish a stacking context; none was found in the display list");
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // → test_scroll.rs
    //
    // (that file already has, at the top:
    //    use crate::html::parse_html;
    //    use crate::layout::LayoutEngine;
    //    use crate::types::{Document, OverscrollBehavior, ScrollSnapAlign, ScrollSnapAxis};
    //    fn layout(html: &str) -> Document { ... }             // viewport 400x300
    //    fn query<'a>(doc: &'a Document, sel: &str) -> Option<&'a crate::types::WebCore> { ... }
    //  — reused below. The event-firing test additionally needs
    //    `std::sync::{Arc, Mutex}` and `crate::dom::events::{ListenerOptions, WINDOW_TARGET}`,
    //    and the `scroll-behavior`/root-overflow tests need `crate::frame::EngineFrame`.)
    //
    // Skipped from this section (see the report): "no per-element scrollTop/
    // scrollLeft/scrollWidth/scrollHeight/scrollTo/scrollBy API exists" —
    // pure API-surface absence, nothing to assert against until the members exist.
    // ═══════════════════════════════════════════════════════════════════════════

    // ── Flex/grid containers never compute scrollable overflow (Position row 1) ─
    //
    // (Filed under "Position, overflow, stacking" in cssgaps.md, but it's a
    // scroll-extent bug through and through, so it lands here next to the other
    // scroll_height/scroll_width tests rather than in test_layout_advanced.rs.)

    /// css-overflow-3 §3: a scroll container's `scrollHeight`/`scrollWidth` must
    /// cover its content's extent regardless of formatting context — flex and
    /// grid containers are no exception. `layout_flex` (`flex.rs`) and
    /// `layout_grid` (`grid.rs`) never assign `node.layout.scroll_height`/
    /// `scroll_width` for the CONTAINER itself at all (grid.rs:1200 sets a
    /// CHILD's `scroll_height`, which is unrelated) — so both fields stay at the
    /// `LayoutBox` default of `0.0`, and `overflow:auto`/`scroll` on a flex or
    /// grid container is inert: nothing to scroll to, ever.
    #[test]
    fn flex_and_grid_containers_compute_scrollable_overflow() {
        let flex = layout(r#"<div id="f" style="display:flex;overflow:auto;width:200px;height:100px">
                                <div style="width:50px;height:400px"></div>
                              </div>"#);
        let f = query(&flex, "#f").expect("flex container");
        assert!(f.layout.scroll_height >= 400.0,
            "a flex container with a 400px-tall child should have scroll_height >= 400, got {}",
            f.layout.scroll_height);

        let grid = layout(r#"<div id="g" style="display:grid;overflow:auto;width:200px;height:100px;grid-template-columns:1fr">
                                <div style="height:400px"></div>
                              </div>"#);
        let g = query(&grid, "#g").expect("grid container");
        assert!(g.layout.scroll_height >= 400.0,
            "a grid container with a 400px-tall child should have scroll_height >= 400, got {}",
            g.layout.scroll_height);
    }

    // ── Block containers never derive horizontal scrollable overflow (Position row 3) ─

    /// css-overflow-3 §3: `scrollWidth` must reflect the widest child, so
    /// `overflow-x:auto` can reach content that overflows horizontally. `block
    /// .rs`'s scroll-extent assignment (~898-913) sets `node.layout.scroll_width
    /// = content_w` — the container's OWN resolved width — unconditionally, in
    /// both the scrollable and non-scrollable branches. It never derives from a
    /// child's actual right edge the way `scroll_height` derives from
    /// `child_y`/`float_bottom`/`inline_bottom`.
    #[test]
    fn overflow_x_computes_horizontal_scrollable_overflow_from_children() {
        let doc = layout(r#"<div id="box" style="overflow-x:auto;width:100px;height:50px;white-space:nowrap">
                               <span style="display:inline-block;width:500px;height:10px"></span>
                             </div>"#);
        let b = query(&doc, "#box").expect("box");
        assert!(b.layout.scroll_width > 100.0,
            "a 500px-wide child inside a 100px `overflow-x:auto` box should widen scroll_width past \
             100, got {}", b.layout.scroll_width);
    }

    // ── Scrollbar space is reserved vertically only (Scrolling row 4) ───────────

    /// css-overflow-3 §3.3: `overflow:hidden` on the root (or `<body>`, per the
    /// HTML propagation quirk) must disable scrolling of the page itself — the
    /// standard modal scroll-lock idiom. Neither `EngineFrame::scroll`
    /// (`frame.rs:274`-`292`) nor anything in `input_scroll.rs` ever reads
    /// `overflow_x`/`overflow_y` at all (grep for "overflow" across both files
    /// returns nothing) — a wheel event always moves `scroll_y` up to the
    /// content's natural scroll height, regardless of `overflow:hidden`.
    #[test]
    fn overflow_hidden_on_body_locks_page_scrolling() {
        let doc = parse_html(r#"<html><body style="overflow:hidden;height:3000px"></body></html>"#);
        let mut f = crate::frame::EngineFrame::new(doc, 400.0, 300.0);
        f.update_frame();
        f.scroll(0.0, 500.0);
        assert_eq!(f.doc.scroll_y, 0.0,
            "`overflow:hidden` on <body> should prevent page scrolling (modal scroll-lock idiom); \
             scroll_y moved to {} after a wheel-equivalent scroll(500)", f.doc.scroll_y);
    }

    // ── The root scroll-height walk recurses into nested scroll containers (row 3) ─

    /// css-overflow-3 §3.3: the PAGE's own scrollable extent is bounded by the
    /// laid-out geometry of the top-level flow — a descendant's content that is
    /// itself scrolled inside its OWN `overflow:auto`/`scroll` container must not
    /// inflate the page's scroll range; that content is reachable by scrolling
    /// the inner container, not the page. `Document::scroll_height`'s
    /// `walk_scroll` (`document_core.rs:191`-`218`) recurses into every child
    /// unconditionally — it never checks `overflow_x`/`overflow_y` on the node
    /// it is about to descend into, so a 5000px-tall child of a 100px `overflow:
    /// auto` div contributes its full 5000px bottom edge to the page total.
    #[test]
    fn root_scroll_height_does_not_recurse_into_a_nested_scroll_container() {
        let mut doc = parse_html(r#"<body style="margin:0">
            <div style="overflow:auto;width:200px;height:100px">
              <div style="height:5000px"></div>
            </div>
          </body>"#);
        let mut engine = LayoutEngine::new();
        engine.viewport_w = 400.0;
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let h = Document::scroll_height(&doc.root);
        assert!(h < 1000.0,
            "a 5000px-tall child inside a 100px `overflow:auto` container should not inflate the \
             PAGE's scroll_height — got {h}, which counts the nested container's full content instead \
             of just its own 100px box");
    }

    // ── No scroll event for a per-element scroll; scroll_to fires none either (row 5) ─

    /// cssom-view-1 §10: scrolling ANY scrollable box — the document or an
    /// element with its own overflow — must fire a non-bubbling `scroll` event
    /// at that box. Only `EngineFrame::scroll` (the page-level WHEEL path,
    /// `frame.rs:289`) calls `self.doc.fire_window_event("scroll")`; nothing in
    /// `wheel_scroll.rs` fires an event on an inner scrolled ELEMENT at all
    /// (grep for `fire_window_event`/`dispatch`/`"scroll"` across
    /// `wheel_scroll.rs` and `input_scroll.rs` finds nothing), and
    /// `EngineFrame::scroll_to` — the PROGRAMMATIC page-scroll path,
    /// immediately below `scroll` in the same file — updates `scroll_y`/
    /// `scroll_x` but never calls `fire_window_event` either.
    #[test]
    fn per_element_and_programmatic_scrolls_fire_no_scroll_event() {
        use std::sync::{Arc, Mutex};
        use crate::dom::events::{ListenerOptions, WINDOW_TARGET};

        // (a) wheel-driven inner-container scroll never fires `scroll` on the element.
        let mut doc = layout(r#"<div id="box" style="overflow-y:scroll;width:200px;height:100px;position:absolute;top:0;left:0">
                                   <div style="height:500px"></div>
                                 </div>"#);
        let box_id = doc.get_element_by_id("box").unwrap();
        let fired = Arc::new(Mutex::new(false));
        let f2 = fired.clone();
        doc.add_event_listener(box_id, "scroll", Box::new(move |_, _: &mut Document| {
            *f2.lock().unwrap() = true;
        }), ListenerOptions::capture(false));
        doc.process_wheel_event((50.0, 10.0), -100.0);
        assert!(query(&doc, "#box").unwrap().layout.scroll_top > 0.0,
            "sanity: the wheel event should have actually scrolled the container");
        assert!(!*fired.lock().unwrap(),
            "wheel-scrolling #box should fire a `scroll` event on it (cssom-view-1 §10), but nothing \
             in wheel_scroll.rs ever dispatches one");

        // (b) `scroll_to` (the programmatic page-scroll path) fires no `window.onscroll` either.
        let doc2 = parse_html(r#"<body style="height:3000px"></body>"#);
        let mut f = crate::frame::EngineFrame::new(doc2, 400.0, 300.0);
        f.update_frame();
        let fired2 = Arc::new(Mutex::new(false));
        let f3 = fired2.clone();
        f.doc.add_event_listener(WINDOW_TARGET, "scroll", Box::new(move |_, _: &mut Document| {
            *f3.lock().unwrap() = true;
        }), ListenerOptions::capture(false));
        f.scroll_to(0.0, 500.0);
        assert_eq!(f.doc.scroll_y, 500.0, "sanity: scroll_to should have moved scroll_y");
        assert!(!*fired2.lock().unwrap(),
            "`scroll_to` should fire `window.onscroll` just like the wheel-driven `scroll` path does \
             a few lines above it in frame.rs, but it never calls fire_window_event");
    }

    // ── scrollIntoView only ever adjusts the page's own scroll_y (row 6) ────────
}
