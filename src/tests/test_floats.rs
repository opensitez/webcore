#[cfg(test)]
mod tests {
    use crate::layout::hit_test::hit_test_box_at;
    use crate::layout::LayoutEngine;
    use crate::tests::harness::parse_and_layout;

    #[test]
    fn a_bfc_moves_below_floats_when_its_padding_and_borders_do_not_fit() {
        // Chrome 154, 420px. Under a `width:100%` float a padded BFC drops
        // below it at full width (space.com's hero caption was 40px wide);
        // beside a 400px float a 20px band holds 10px of padding or squeezed
        // text, but not 30px of padding, a 25px border or `min-width:30px`.
        let doc = parse_and_layout("<style>*{margin:0}body{width:420px}.f{float:left;width:100%;height:50px}
            .f2{float:left;width:400px;height:50px}.o{overflow:hidden}.r{display:flow-root}</style>
            <div class=r><div class=f id=fa></div><div class=o id=a style='padding:0 20px'>text text</div></div>
            <div class=r><div class=f2 id=fc></div><div class=o id=c style='padding:0 5px'>t</div></div>
            <div class=r><div class=f2 id=fd></div><div class=o id=d style='padding:0 15px'>t</div></div>
            <div class=r><div class=f2 id=fe></div><div class=o id=e>texttexttext</div></div>
            <div class=r><div class=f2 id=fh></div><div class=o id=h style='border-left:25px solid'></div></div>
            <div class=r><div class=f2 id=fg></div><div class=o id=g style='min-width:30px'>t</div></div>", 420.0);
        let find = |id: &str| crate::tests::test_grid::find_by_id(&doc.root, id).unwrap();
        for (id, x, below, w) in [("a", 0.0, true, 420.0), ("c", 400.0, false, 20.0), ("d", 0.0, true, 420.0),
            ("e", 400.0, false, 20.0), ("h", 0.0, true, 420.0), ("g", 0.0, true, 420.0)] {
            let (r, float) = (find(id).layout.border_rect, find(&format!("f{id}")).layout.border_rect);
            let y = float.y + if below { 50.0 } else { 0.0 };
            assert!((r.x - x).abs() < 0.5 && (r.w - w).abs() < 0.5 && (r.y - y).abs() < 0.5, "#{id}: {r:?} after {float:?}");
        }
    }

    #[test]
    fn bfc_margins_may_overlap_floats_while_the_border_box_avoids_them() {
        // Chrome 154, body 1000px, right float 300×400. mediawiki.org's
        // main-page flex row (`margin-right:384px` beside a floated photo)
        // was 484px instead of 836px, wrapping its three cards to two.
        let doc = parse_and_layout("<style>*{margin:0}body{width:1000px}#f{float:right;width:300px;height:400px}
            .r{display:flex;height:20px}.o{overflow:hidden;height:20px}.l{float:left;width:200px;height:400px}</style>
            <div id=f></div>
            <div class=r id=a style='margin-right:384px'></div>
            <div class=o id=b style='margin-right:100px'></div>
            <div class=o id=c style='margin-left:100px;margin-right:400px'></div>
            <div class=o id=d style='margin-right:301px'></div>
            <div class=r id=e></div>", 1000.0);
        let rect = |id: &str| crate::tests::test_grid::find_by_id(&doc.root, id).unwrap().layout.border_rect;
        for (id, x, y, w) in [("a", 0.0, 0.0, 616.0), ("b", 0.0, 20.0, 700.0), ("c", 100.0, 40.0, 500.0),
            ("d", 0.0, 60.0, 699.0), ("e", 0.0, 80.0, 700.0)] {
            let r = rect(id);
            assert!((r.x - x).abs() < 0.5 && (r.y - y).abs() < 0.5 && (r.w - w).abs() < 0.5, "#{id}: {r:?}");
        }
        // A left float: the margin lies under it, the border box starts after it.
        let doc = parse_and_layout("<style>*{margin:0}body{width:1000px}#f{float:left;width:200px;height:100px}
            .o{overflow:hidden;height:20px}</style><div id=f></div>
            <div class=o id=a style='margin-left:150px'></div><div class=o id=b style='margin-left:250px'></div>", 1000.0);
        let rect = |id: &str| crate::tests::test_grid::find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((rect("a").x - 200.0).abs() < 0.5 && (rect("a").w - 800.0).abs() < 0.5, "{:?}", rect("a"));
        assert!((rect("b").x - 250.0).abs() < 0.5 && (rect("b").w - 750.0).abs() < 0.5, "{:?}", rect("b"));
        // mediawiki.org at 1920px: 1220px content, a 330px floated photo,
        // and three `flex:1; min-width:210px` cards share one 836px row.
        let doc = parse_and_layout("<style>*{margin:0}body{width:1220px}#f{float:right;width:330px;height:300px}
            .row{display:flex;flex-flow:row wrap;gap:10px;margin-right:384px}
            .box{flex:1;min-width:210px;border:1px solid;padding:0 10px 10px;height:50px}</style>
            <div id=f></div><div class=row id=row><div class=box id=a></div><div class=box id=b></div><div class=box id=c></div></div>", 1220.0);
        let rect = |id: &str| crate::tests::test_grid::find_by_id(&doc.root, id).unwrap().layout.border_rect;
        assert!((rect("row").w - 836.0).abs() < 0.5, "{:?}", rect("row"));
        assert!(rect("a").y == rect("c").y && (rect("c").right() - 836.0).abs() < 0.5, "{:?} {:?}", rect("a"), rect("c"));
    }

    #[test]
    fn overflow_clip_shares_float_context_and_allows_child_margin_collapse() {
        for overflow in ["visible", "clip", "hidden"] {
            let doc = parse_and_layout(&format!(
                "<style>body{{margin:0}}#outer{{display:flow-root}}#inner{{overflow:{overflow}}}#float{{float:left;width:30px;height:60px}}</style><div id=outer><div id=inner><div id=float></div></div></div>"
            ), 400.0);
            let inner = crate::tests::test_grid::find_by_id(&doc.root, "inner").unwrap();
            let outer = crate::tests::test_grid::find_by_id(&doc.root, "outer").unwrap();
            assert_eq!(inner.layout.content_rect.h, if overflow == "hidden" { 60.0 } else { 0.0 }, "{overflow}");
            assert_eq!(outer.layout.content_rect.h, 60.0, "{overflow}: outer flow-root contains its float");
            let doc = parse_and_layout(&format!(
                "<style>body{{margin:0}}#outer{{display:flow-root}}#inner{{overflow:{overflow}}}#child{{height:20px;margin-top:30px}}</style><div id=outer><div id=inner><div id=child></div></div></div>"
            ), 400.0);
            let inner = crate::tests::test_grid::find_by_id(&doc.root, "inner").unwrap();
            let child = crate::tests::test_grid::find_by_id(&doc.root, "child").unwrap();
            assert_eq!(inner.layout.content_rect.h, if overflow == "hidden" { 50.0 } else { 20.0 }, "{overflow}");
            assert_eq!(child.layout.border_rect.y, 30.0, "{overflow}: child margin must not be counted twice");
        }
    }

    #[test]
    fn float_nonwrapping_lines_overflow_beside_prefix_instead_of_clearing() {
        use crate::types::{CssLength, Float, WhiteSpace};
        let long = "longword".repeat(20);
        for whitespace in ["normal", "nowrap", "pre"] {
            for text in [&long[..], "alphabet betaword", "alphabet beta"] {
                for side in ["left", "right"] {
                    let html = format!(
                        "<style>body{{margin:0}}#row{{width:100px;overflow:hidden;white-space:{whitespace};font:10px/20px monospace;text-overflow:ellipsis}}#prefix{{float:{side};width:70px;height:20px}}</style><div id=row><span id=prefix></span><span id=text>{text}</span></div>"
                    );
                    let mut doc = parse_and_layout(&html, 400.0);
                    for pass in 0..3 {
                        let row = crate::tests::test_grid::find_by_id(&doc.root, "row").unwrap();
                        let prefix =
                            crate::tests::test_grid::find_by_id(&doc.root, "prefix").unwrap();
                        assert_eq!(
                            prefix.style.box_.float,
                            if side == "left" {
                                Float::Left
                            } else {
                                Float::Right
                            }
                        );
                        let line = row.layout.line_cache.first().unwrap();
                        if whitespace == "normal" {
                            assert!(
                                line.y >= prefix.layout.margin_rect.bottom(),
                                "normal text must retain float fitting: {side}/{text}/pass={pass}"
                            );
                        } else {
                            assert_eq!(row.layout.line_cache.len(), 1);
                            assert_eq!(
                                line.y, prefix.layout.margin_rect.y,
                                "{whitespace}/{side}/{text}/pass={pass}"
                            );
                            assert_eq!(
                                line.x,
                                row.layout.content_rect.x + if side == "left" { 70.0 } else { 0.0 }
                            );
                            assert_eq!(row.layout.content_rect.h, 20.0);
                            assert!(
                                line.width
                                    > row.layout.content_rect.w - prefix.layout.margin_rect.w
                            );
                            assert_eq!(row.style.font.line_height, CssLength::Px(20.0));
                            assert!(matches!(
                                row.style.text.white_space,
                                WhiteSpace::Nowrap | WhiteSpace::Pre
                            ));
                        }
                        let list = crate::renderer::display_list_builder::build_display_list(
                            &doc.root, 400.0, 200.0,
                        );
                        if whitespace != "normal" && text == long {
                            assert!(
                                list.commands.iter().any(|cmd| matches!(cmd,
                                crate::renderer::display_list::PaintCmd::Text {text, ..}
                                    if text.contains('…'))),
                                "ellipsis must survive {whitespace}/{side}"
                            );
                        }
                        LayoutEngine::new().layout(&mut doc, 400.0);
                    }
                }
            }
        }
    }

    #[test]
    fn float_atomic_inline_fitting_depends_on_line_whitespace_not_child_whitespace() {
        for whitespace in ["normal", "nowrap", "pre"] {
            for child_whitespace in ["normal", "nowrap"] {
                for side in ["left", "right"] {
                    let html = format!(
                        "<style>body{{margin:0}}#row{{width:100px;overflow:hidden;white-space:{whitespace};font:10px/20px monospace}}#prefix{{float:{side};width:70px;height:20px}}#atomic{{display:inline-block;width:80px;height:20px;vertical-align:top;white-space:{child_whitespace}}}</style><div id=row><span id=prefix></span><span id=atomic></span></div>"
                    );
                    let doc = parse_and_layout(&html, 400.0);
                    let row = crate::tests::test_grid::find_by_id(&doc.root, "row").unwrap();
                    let prefix = crate::tests::test_grid::find_by_id(&doc.root, "prefix").unwrap();
                    let atomic = crate::tests::test_grid::find_by_id(&doc.root, "atomic").unwrap();
                    if whitespace == "normal" {
                        assert!(
                            atomic.layout.border_rect.y >= prefix.layout.margin_rect.bottom(),
                            "{whitespace}/{child_whitespace}/{side}: {:?}",
                            atomic.layout.border_rect
                        );
                    } else {
                        assert_eq!(
                            atomic.layout.border_rect.y, prefix.layout.margin_rect.y,
                            "{whitespace}/{child_whitespace}/{side}"
                        );
                        assert_eq!(
                            atomic.layout.border_rect.x,
                            if side == "left" {
                                prefix.layout.margin_rect.right()
                            } else {
                                row.layout.content_rect.x
                            }
                        );
                        assert_eq!(row.layout.content_rect.h, 20.0);
                    }
                }
            }
        }
    }

    #[test]
    fn float_nonwrapping_lines_inherited_nowrap_keeps_gmail_sized_prefix_on_first_line() {
        let long = "longword".repeat(30);
        let html = format!(
            "<style>body{{margin:0}}#outer{{white-space:nowrap;font:10px/20px monospace}}#row{{width:100px;overflow:hidden;text-overflow:ellipsis}}#prefix{{float:left;width:6px;height:20px}}</style><div id=outer><div id=row><span id=prefix></span><span><span id=text>{long}</span></span></div></div>"
        );
        let mut doc = parse_and_layout(&html, 400.0);
        for pass in 0..3 {
            let row = crate::tests::test_grid::find_by_id(&doc.root, "row").unwrap();
            let text = crate::tests::test_grid::find_by_id(&doc.root, "text").unwrap();
            assert_eq!(row.style.text.white_space, crate::types::WhiteSpace::Nowrap);
            assert_eq!(text.style.text.white_space, crate::types::WhiteSpace::Nowrap);
            assert_eq!(row.layout.line_cache.len(), 1, "pass={pass}");
            let line = &row.layout.line_cache[0];
            assert_eq!(line.y, row.layout.content_rect.y, "pass={pass}");
            assert_eq!(line.x, row.layout.content_rect.x + 6.0);
            assert!(line.width > row.layout.content_rect.w);
            assert_eq!(row.layout.content_rect.h, 20.0, "pass={pass}");
            LayoutEngine::new().layout(&mut doc, 400.0);
        }
    }

    #[test]
    fn float_nonwrapping_lines_pre_preserves_newlines_without_clearing_in_ltr_and_rtl() {
        // CSS Text 3: pre forbids soft wrapping, but retains forced line breaks.
        let long = "longword".repeat(20);
        for direction in ["ltr", "rtl"] {
            for side in ["left", "right"] {
                let html = format!(
                    "<style>body{{margin:0}}#row{{width:100px;overflow:hidden;white-space:pre;direction:{direction};font:10px/20px monospace}}#prefix{{float:{side};width:70px;height:40px}}</style><div id=row><span id=prefix></span><span>{long}\n{long}\n{long}</span></div>"
                );
                let mut doc = parse_and_layout(&html, 400.0);
                for pass in 0..3 {
                    let row = crate::tests::test_grid::find_by_id(&doc.root, "row").unwrap();
                    let prefix = crate::tests::test_grid::find_by_id(&doc.root, "prefix").unwrap();
                    assert_eq!(
                        row.layout.line_cache.len(),
                        3,
                        "{direction}/{side}/pass={pass}"
                    );
                    for (index, line) in row.layout.line_cache.iter().enumerate() {
                        assert_eq!(
                            line.y,
                            prefix.layout.margin_rect.y + index as f32 * 20.0,
                            "{direction}/{side}/line={index}/pass={pass}"
                        );
                        assert!(line.width > row.layout.content_rect.w);
                        if direction == "ltr" {
                            assert_eq!(
                                line.x,
                                row.layout.content_rect.x
                                    + if side == "left" && index < 2 {
                                        70.0
                                    } else {
                                        0.0
                                    }
                            );
                        }
                    }
                    assert_eq!(row.layout.content_rect.h, 60.0);
                    LayoutEngine::new().layout(&mut doc, 400.0);
                }
            }
        }
    }

    #[test]
    fn float_nonwrapping_lines_normal_wraps_fitting_words_beside_float() {
        for side in ["left", "right"] {
            let doc = parse_and_layout(
                &format!(
                    "<style>body{{margin:0}}#row{{width:100px;overflow:hidden;white-space:normal;font:10px/20px monospace}}#prefix{{float:{side};width:70px;height:40px}}</style><div id=row><span id=prefix></span><span>a a a a a a a a a a a a a a a a a a a a</span></div>"
                ),
                400.0,
            );
            let row = crate::tests::test_grid::find_by_id(&doc.root, "row").unwrap();
            let prefix = crate::tests::test_grid::find_by_id(&doc.root, "prefix").unwrap();
            assert!(row.layout.line_cache.len() > 2);
            assert_eq!(row.layout.line_cache[0].y, prefix.layout.margin_rect.y);
            for line in &row.layout.line_cache {
                if line.y < prefix.layout.margin_rect.bottom() {
                    assert!(line.width <= 30.0, "{side}: {:?}", line.width);
                    assert_eq!(
                        line.x,
                        row.layout.content_rect.x + if side == "left" { 70.0 } else { 0.0 }
                    );
                }
            }
            assert!(row.layout.line_cache.last().unwrap().y >= prefix.layout.margin_rect.bottom());
        }
    }

    #[test]
    fn later_floats_align_with_the_final_line_edges_and_logical_indent() {
        for direction in ["ltr", "rtl"] {
            for side in ["left", "right"] {
                for alignment in ["start", "end", "center"] {
                    for indent in [0.0, 20.0] {
                        for whitespace in ["normal", "nowrap", "pre"] {
                            for leading in [false, true] {
                                let label = "<span id=label></span>";
                                let float = "<span id=float></span>";
                                let inner = if leading {
                                    format!("{float}{label}")
                                } else {
                                    format!("{label}{float}")
                                };
                                let html = format!("<style>body{{margin:0}}#row{{width:300px;direction:{direction};text-align:{alignment};text-indent:{indent}px;white-space:{whitespace}}}#label{{display:inline-block;width:50px;height:20px}}#float{{float:{side};width:100px;height:40px}}</style><div id=row>{inner}</div>");
                                let mut doc = parse_and_layout(&html, 800.0);
                                let mut left = if side == "left" { 100.0 } else { 0.0 };
                                let mut right = if side == "right" { 200.0 } else { 300.0 };
                                if direction == "rtl" {
                                    right -= indent;
                                } else {
                                    left += indent;
                                }
                                let expected = match alignment {
                                    "center" => left + (right - left - 50.0) / 2.0,
                                    "start" if direction == "rtl" => right - 50.0,
                                    "end" if direction == "ltr" => right - 50.0,
                                    _ => left,
                                };
                                for pass in 0..3 {
                                    let label =
                                        crate::tests::test_grid::find_by_id(&doc.root, "label")
                                            .unwrap();
                                    assert!((label.layout.border_rect.x - expected).abs() < 0.1,
                                        "{direction}/{side}/{alignment}/{indent}/{whitespace}/leading={leading}/pass={pass}: {:?}, expected {expected}", label.layout.border_rect);
                                    LayoutEngine::new().layout(&mut doc, 800.0);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_later_float_leaves_space_for_content_already_on_the_line() {
        let doc = parse_and_layout(
            "<style>body{margin:0}#row{width:300px}span{display:inline-block;height:20px}#first{width:40px}#float{float:right;width:100px;height:60px}.tail{width:100px}</style><div id=row><span id=first></span><span id=float></span><span id=second class=tail></span><span id=third class=tail></span></div>",
            800.0,
        );
        let first = crate::tests::test_grid::find_by_id(&doc.root, "first").unwrap();
        let second = crate::tests::test_grid::find_by_id(&doc.root, "second").unwrap();
        let third = crate::tests::test_grid::find_by_id(&doc.root, "third").unwrap();
        assert_eq!(first.layout.border_rect.y, second.layout.border_rect.y);
        assert!(third.layout.border_rect.y > second.layout.border_rect.y);
        assert!(second.layout.border_rect.right() <= 200.0);
        assert!(third.layout.border_rect.right() <= 200.0);
    }

    #[test]
    fn leading_float_negative_margin_does_not_reserve_its_border_width() {
        let doc = parse_and_layout(
            r#"<style>
            body { margin:0; font:16px/20px monospace; }
            p { margin:0 0 0 80px; }
            #number { float:left; width:64px; margin-left:-64px; }
            </style><p><span id=number>1</span><span id=label>Introduction</span></p>"#,
            400.0,
        );
        let number = crate::tests::test_grid::find_by_id(&doc.root, "number").unwrap();
        let label = crate::tests::test_grid::find_by_id(&doc.root, "label").unwrap();
        assert!((number.layout.border_rect.x - 16.0).abs() < 0.5);
        assert!(
            (label.layout.border_rect.x - 80.0).abs() < 0.5,
            "negative-margin float must not displace text: {:?}",
            label.layout.border_rect
        );
    }

    #[test]
    fn clear_accounts_for_float_inside_cached_sibling() {
        let html = r#"
            <style>
                body { margin: 0; }
                aside { width: 300px; overflow: hidden; }
                article { clear: left; }
                .poll { float: left; width: 120px; height: 220px; }
            </style>
            <aside>
                <article><section><div class="poll"></div></section></article>
                <article id="next">Next</article>
            </aside>
        "#;
        let mut doc = parse_and_layout(html, 300.0);
        let first_y = crate::tests::test_grid::find_by_id(&doc.root, "next")
            .expect("next article")
            .layout
            .border_rect
            .y;
        assert!(
            first_y >= 220.0,
            "clear must account for nested float: {first_y}"
        );

        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 300.0);
        let next_y = crate::tests::test_grid::find_by_id(&doc.root, "next")
            .expect("next article")
            .layout
            .border_rect
            .y;
        assert!(next_y >= 220.0, "cached sibling lost its float: {next_y}");
    }

    #[test]
    fn full_width_float_follows_inline_block_line() {
        let doc = parse_and_layout(
            r#"<style>body { margin: 0; width: 300px; }
                 #quote { display: inline-block; width: 140px; height: 36px; }
                 #footer { float: left; clear: both; width: 300px; height: 30px; }
               </style><section id="quote"></section><footer id="footer"></footer>"#,
            300.0,
        );
        let quote = crate::tests::test_grid::find_by_id(&doc.root, "quote").unwrap();
        let footer = crate::tests::test_grid::find_by_id(&doc.root, "footer").unwrap();
        assert!(
            footer.layout.border_rect.y >= quote.layout.border_rect.bottom(),
            "full-width float must not overlap the preceding inline line: quote={:?} footer={:?}",
            quote.layout.border_rect,
            footer.layout.border_rect,
        );
    }

    #[test]
    fn full_width_float_follows_inline_block_after_block_content() {
        let doc = parse_and_layout(
            r#"<style>body { margin: 0; padding: 0 13px; width: 1280px; box-sizing: border-box; }
                 #previous { height: 40px; }
                 #quote { display: inline-block; position: relative; top: -19px;
                          margin: 19px 336px 0 120px; width: 520px; }
                 #quote blockquote { margin: 0; }
                 #quote p { margin: 10px 1px 0 0; height: 25px; }
                 #footer { float: left; clear: both; position: relative;
                           width: 99.8%; height: 40px; margin-bottom: -8px; }
               </style><div id="previous"></div><section id="quote"><blockquote><p>Per buck you get more computing action</p></blockquote></section><footer id="footer"></footer>"#,
            1280.0,
        );
        let quote = crate::tests::test_grid::find_by_id(&doc.root, "quote").unwrap();
        let footer = crate::tests::test_grid::find_by_id(&doc.root, "footer").unwrap();
        assert!(
            footer.layout.border_rect.y >= quote.layout.border_rect.bottom() + 8.0,
            "footer must follow the quote after preceding block content: quote={:?} footer={:?}",
            quote.layout.border_rect,
            footer.layout.border_rect,
        );
    }

    #[test]
    fn positioned_control_does_not_create_empty_line_before_label_text() {
        let doc = parse_and_layout(
            r#"<style>
                body { margin: 0; }
                label { display: inline-block; position: relative; box-sizing: border-box;
                        width: 86px; padding: 4px 28px; font: bold 13px/19px Arial; }
                input { position: absolute; left: 6px; top: 3px; width: 13px; height: 13px; }
               </style><label id="choice"><input type="radio">Almost all of it (80%+)</label>"#,
            200.0,
        );
        let label = crate::tests::test_grid::find_by_id(&doc.root, "choice").unwrap();
        assert!(
            label.layout.border_rect.h < 100.0,
            "positioned input must not create a separate line: {:?}",
            label.layout.border_rect,
        );
    }

    #[test]
    fn test_float_right_on_same_line() {
        let html = r#"
            <style>body { margin: 0; }</style>
            <div style="width: 200px; font-size: 10px;">
                Text <span id="float" style="float: right; width: 50px; height: 10px;"></span>
            </div>
        "#;
        let doc = parse_and_layout(html, 200.0);

        let float_box =
            crate::tests::test_grid::find_by_id(&doc.root, "float").expect("float box not found");
        // Float should be at Y=0 (same as text)
        assert_eq!(
            float_box.layout.border_rect.y, 0.0,
            "Float should be on the same line as text"
        );
        assert_eq!(
            float_box.layout.border_rect.x, 150.0,
            "Float should be on the right edge"
        );
    }

    #[test]
    fn test_float_left_no_overlap() {
        let html = r#"
            <div id="wrap" style="width: 200px; font-size: 10px;">
                <span id="dot" style="float: left; width: 10px; height: 10px;"></span>
                <span id="text">Text</span>
            </div>
        "#;
        let doc = parse_and_layout(html, 200.0);

        let dot_box =
            crate::tests::test_grid::find_by_id(&doc.root, "dot").expect("dot box not found");
        let wrap_box =
            crate::tests::test_grid::find_by_id(&doc.root, "wrap").expect("wrap box not found");

        println!("Dot rect: {:?}", dot_box.layout.border_rect);

        // The float occupies x=0..10 on the first line.
        // The parent's first line_cache entry must start at x >= 10 so
        // the inline text doesn't overlap the float.
        assert!(
            !wrap_box.layout.line_cache.is_empty(),
            "wrap div must have at least one layout line"
        );
        let first_line = &wrap_box.layout.line_cache[0];
        println!("First line x: {}", first_line.x);
        assert!(
            first_line.x >= 10.0,
            "First text line must start after the 10px float (x >= 10); got x={}",
            first_line.x
        );
    }

    #[test]
    fn test_float_sibling_no_leakage() {
        let html = r#"
            <div style="width: 200px; font-size: 10px;">
                <div id="row1" style="height: 10px;">
                    <span style="float: right; width: 50px; height: 10px;"></span>
                    Row1
                </div>
                <div id="row2" style="height: 10px;">
                    Row2
                </div>
            </div>
        "#;
        let doc = parse_and_layout(html, 200.0);

        let row2_box =
            crate::tests::test_grid::find_by_id(&doc.root, "row2").expect("row2 not found");

        let row2_text_line = &row2_box.layout.line_cache[0];
        // Row2 should start at its box's content_rect.x
        assert!(
            (row2_text_line.x - row2_box.layout.content_rect.x).abs() < 0.1,
            "Row2.x ({}) should be equal to content_rect.x ({})",
            row2_text_line.x,
            row2_box.layout.content_rect.x
        );
    }

    #[test]
    fn hit_testing_reaches_controls_inside_float_overlapping_later_block() {
        let html = r#"
            <style>
                body { margin: 0; }
                #search { width: 300px; }
                #form { float: right; width: 120px; height: 30px; }
                #q { width: 100px; height: 24px; }
                #cover { height: 100px; }
            </style>
            <div id="search">
                <form id="form"><input id="q" value=""></form>
            </div>
            <div id="cover"></div>
        "#;
        let mut doc = parse_and_layout(html, 300.0);
        let input = crate::tests::test_grid::find_by_id(&doc.root, "q").expect("input not found");
        let cover = crate::tests::test_grid::find_by_id(&doc.root, "cover").expect("cover");
        assert!(
            cover.layout.border_rect.y <= input.layout.border_rect.y + 0.5,
            "test setup needs later block overlapping the floated form vertically: cover={:?} input={:?}",
            cover.layout.border_rect,
            input.layout.border_rect
        );

        let pt = (
            input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
            input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
        );
        let hit = crate::layout::hit_test::point_to_hit(&doc.root, pt, 0).expect("hit");
        assert_eq!(
            hit.node_id, input.node_id,
            "visible input inside a float must receive the pointer event"
        );
        assert_eq!(
            hit_test_box_at(&doc.root, pt, 0),
            input.node_id,
            "the secondary hit walker must agree"
        );

        doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, pt, 0);
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, pt, 0);
        assert_eq!(doc.focused_box, hit.node_id);
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            'x' as u32,
            Some('x'),
            false,
            false,
            false,
            false,
        );
        let input = crate::tests::test_grid::find_by_id(&doc.root, "q").expect("input not found");
        assert_eq!(crate::types::input_value(input), "x");
    }

    #[test]
    fn right_float_narrows_nested_list_item_text() {
        let html = r#"
            <style>
                body { margin: 0; }
                #wrap { width: 420px; font-size: 16px; line-height: 20px; }
                #pic { float: right; width: 120px; height: 100px; }
                ul { margin: 0; padding-left: 32px; }
            </style>
            <div id="wrap">
                <div id="pic"></div>
                <ul>
                    <li id="item">This list item should wrap before the right float instead of painting underneath it.</li>
                </ul>
            </div>
        "#;
        let doc = parse_and_layout(html, 500.0);
        let item =
            crate::tests::test_grid::find_by_id(&doc.root, "item").expect("list item not found");
        let pic = crate::tests::test_grid::find_by_id(&doc.root, "pic").expect("float not found");
        assert!(
            !item.layout.line_cache.is_empty(),
            "list item should have inline line cache"
        );
        let first = &item.layout.line_cache[0];
        assert!(
            first.x + first.width <= pic.layout.border_rect.x + 1.0,
            "first list line should end before right float: line x={} w={}, float x={}",
            first.x,
            first.width,
            pic.layout.border_rect.x
        );
    }

    #[test]
    fn inline_block_clears_floats_when_wider_than_gap() {
        let html = r#"
            <style>
                body { margin: 0; }
                .container { width: 500px; }
                .fleft { float: left; width: 200px; height: 50px; }
                .fright { float: right; width: 200px; height: 40px; }
                .wide-ib { display: inline-block; width: 300px; height: 30px; }
            </style>
            <div class="container">
                <div class="fleft"></div>
                <div class="fright"></div>
                <div>
                    <span id="ib" class="wide-ib">Hello</span>
                </div>
            </div>
        "#;
        let doc = parse_and_layout(html, 500.0);
        let ib = crate::tests::test_grid::find_by_id(&doc.root, "ib").expect("ib not found");
        assert!(
            ib.layout.margin_rect.y >= 40.0,
            "wide inline block must drop down below constricting floats, got y={}",
            ib.layout.margin_rect.y
        );
    }

    #[test]
    fn floated_percentage_columns_ignore_auto_horizontal_margins() {
        let html = r#"
            <style>
                body { margin: 0; }
                .row { width: 1200px; }
                .main, .side {
                    float: left;
                    margin-left: auto;
                    margin-right: auto;
                    box-sizing: border-box;
                    height: 40px;
                }
                .main { width: 66.66666667%; }
                .side { width: 33.33333333%; }
            </style>
            <div class="row">
                <div id="main" class="main"></div>
                <div id="side" class="side"></div>
            </div>
        "#;
        let doc = parse_and_layout(html, 1300.0);
        let main = crate::tests::test_grid::find_by_id(&doc.root, "main").expect("main not found");
        let side = crate::tests::test_grid::find_by_id(&doc.root, "side").expect("side not found");

        assert!(
            (main.layout.margin_rect.y - side.layout.margin_rect.y).abs() < 0.1,
            "floated percentage columns should share a row; main y={}, side y={}, main={:?}, side={:?}, main margins=({}, {}), side margins=({}, {})",
            main.layout.margin_rect.y,
            side.layout.margin_rect.y,
            main.layout.margin_rect,
            side.layout.margin_rect,
            main.layout.resolved_margin_left,
            main.layout.resolved_margin_right,
            side.layout.resolved_margin_left,
            side.layout.resolved_margin_right
        );
        assert!(
            side.layout.margin_rect.x >= main.layout.margin_rect.right() - 1.0,
            "sidebar should sit after main column, main={:?}, side={:?}",
            main.layout.margin_rect,
            side.layout.margin_rect
        );
        assert_eq!(main.layout.resolved_margin_left, 0.0);
        assert_eq!(side.layout.resolved_margin_right, 0.0);
    }

    #[test]
    fn flex_items_contain_internal_floats_for_cross_size() {
        let html = r#"
            <style>
                body { margin: 0; }
                .bar {
                    display: flex;
                    align-items: center;
                    width: 500px;
                    height: 60px;
                }
                .center { flex: 1 1 auto; }
                .item {
                    float: left;
                    width: 80px;
                    height: 60px;
                }
            </style>
            <div class="bar">
                <div id="center" class="center">
                    <div id="item" class="item"></div>
                </div>
            </div>
        "#;
        let doc = parse_and_layout(html, 600.0);
        let center =
            crate::tests::test_grid::find_by_id(&doc.root, "center").expect("center not found");
        let item = crate::tests::test_grid::find_by_id(&doc.root, "item").expect("item not found");

        assert!(
            center.layout.margin_rect.h >= 59.0,
            "flex item should contain internal floats for auto cross-size, center={:?}, item={:?}",
            center.layout.margin_rect,
            item.layout.margin_rect
        );
        assert!(
            (center.layout.margin_rect.y - item.layout.margin_rect.y).abs() < 0.1,
            "internal float should start at the flex item's top, center={:?}, item={:?}",
            center.layout.margin_rect,
            item.layout.margin_rect
        );
    }
}
