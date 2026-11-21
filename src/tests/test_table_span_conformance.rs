//! Local CSS Tables 3 column measures/distribution and CSS 2 collapsed offsets.
use super::*;

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.02, "{actual} != {expected}");
}

fn element<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

#[test]
fn table_span_conformance_four_guesses_and_excess() {
    let percent = ColumnDistribution {
        percent: 50.0,
        originating: true,
        constrained: false,
    };
    let pixel = ColumnDistribution {
        percent: 0.0,
        originating: true,
        constrained: true,
    };
    let auto = ColumnDistribution {
        constrained: false,
        ..pixel
    };
    for (available, expected) in [
        (60.0, [20.0, 25.0, 25.0]),
        (100.0, [50.0, 25.0, 25.0]),
        (140.0, [70.0, 45.0, 25.0]),
        (210.0, [105.0, 65.0, 40.0]),
        (300.0, [150.0, 65.0, 85.0]),
    ] {
        let mut tracks = [percent, pixel, auto];
        let mut widths = [0.0; 3];
        distribute_used_column_widths(
            &mut widths,
            &[20.0, 25.0, 25.0],
            &[40.0, 65.0, 45.0],
            &mut tracks,
            available,
        );
        for (actual, expected) in widths.into_iter().zip(expected) {
            close(actual, expected);
        }
    }
    let mut widths = [0.0; 2];
    let mut tracks = [auto; 2];
    distribute_used_column_widths(&mut widths, &[0.0; 2], &[0.0; 2], &mut tracks, 100.0);
    assert_eq!(widths, [50.0; 2]);
}

fn specified_span_source(direction: &str, collapse: &str, first: bool) -> String {
    let singles = "<tr><td id=a style='width:100px'></td><td id=b style='width:100px'></td><td id=c><i style='width:100px'></i></td></tr>";
    let span = "<tr><td id=s colspan=2 style='width:600px'></td><td></td></tr>";
    let rows = if first {
        format!("{span}{singles}")
    } else {
        format!("{singles}{span}")
    };
    format!(
        "<!doctype html><style>body{{margin:0}}table{{width:400px;border-spacing:0;direction:{direction};border-collapse:{collapse}}}td{{padding:0}}i{{display:block;height:10px}}</style><table id=t>{rows}</table>"
    )
}

#[test]
fn table_span_conformance_specified_guess_grows_constrained_span_tracks() {
    for direction in ["ltr", "rtl"] {
        for collapse in ["separate", "collapse"] {
            for first in [false, true] {
                let source = specified_span_source(direction, collapse, first);
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html(&source, 800.0);
                for viewport in [800.0, 500.0, 800.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut doc, viewport);
                    close(element(&doc, "t").layout.border_rect.w, 400.0);
                    for (id, width) in [("a", 150.0), ("b", 150.0), ("c", 100.0), ("s", 300.0)] {
                        close(element(&doc, id).layout.border_rect.w, width);
                    }
                    let table = element(&doc, "t");
                    close(
                        intrinsic_min_content_width(renderer.layout_engine(), table, 16.0, 16.0),
                        300.0,
                    );
                    close(
                        intrinsic_max_content_width(renderer.layout_engine(), table, 16.0, 16.0),
                        700.0,
                    );
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_definite_content_box_offsets() {
    for sizing in ["content-box", "border-box"] {
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{border-spacing:0}}td{{padding:10px;border:2px solid;box-sizing:{sizing}}}</style><table id=t><tr><td id=s colspan=2 style='width:200px'></td></tr><tr><td id=a></td><td id=b></td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&source, 600.0);
        let expected = if sizing == "content-box" {
            224.0
        } else {
            200.0
        };
        close(element(&doc, "t").layout.border_rect.w, expected);
        close(element(&doc, "s").layout.border_rect.w, expected);
        close(
            element(&doc, "a").layout.border_rect.w + element(&doc, "b").layout.border_rect.w,
            expected,
        );
        close(
            intrinsic_max_content_width(renderer.layout_engine(), element(&doc, "t"), 16.0, 16.0),
            expected,
        );
    }
}

#[test]
fn table_span_conformance_cell_fonts_resolve_once() {
    let source = "<!doctype html><style>body{margin:0}table{border-spacing:0;font-size:20px}td{padding:1em;font-size:150%}</style><table id=t><tr><td id=s colspan=2 style='width:2em'></td></tr><tr><td></td><td></td></tr></table>";
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(source, 600.0);
    close(element(&doc, "t").layout.border_rect.w, 120.0);
    close(element(&doc, "s").layout.border_rect.w, 120.0);
    close(
        intrinsic_max_content_width(renderer.layout_engine(), element(&doc, "t"), 20.0, 16.0),
        120.0,
    );
}

#[test]
fn table_span_conformance_measures_each_origin_box_once() {
    let mut engine = LayoutEngine::new();
    let mut doc = crate::parse_html(&specified_span_source("ltr", "collapse", true));
    doc.update_computed_style(&mut engine);
    let id = doc.get_element_by_id("t").unwrap();
    let table = doc.get_box_by_id_mut(id).unwrap();
    let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
    let constraints = Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0);
    TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
    layout_table(&engine, table, &rb, &constraints);
    // Five origins, not six covered slots, and no second used-width walk.
    assert_eq!(TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get()), 5);
    close(element(&doc, "a").layout.border_rect.w, 150.0);
}

#[test]
fn table_span_conformance_streamed_span_width_mutation() {
    let mut frame = crate::frame::EngineFrame::empty(800.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<!doctype html><style>body{margin:0}table{width:400px;border-spacing:0}td{padding:0}i{display:block;height:10px}</style><table id=t><tr><td id=a style='width:100px'></td><td id=b style='width:100px'></td><td id=c><i style='width:100px'></i></td></tr>"#);
    frame.update_frame();
    close(element(&frame.doc, "a").layout.border_rect.w, 100.0);
    close(element(&frame.doc, "c").layout.border_rect.w, 200.0);
    frame.feed_html_chunk(
        br#"<tr><td id=s colspan=2 style='width:600px'></td><td></td></tr></table>"#,
    );
    frame.update_frame();
    close(element(&frame.doc, "a").layout.border_rect.w, 150.0);
    let span = frame.doc.get_element_by_id("s").unwrap();
    frame.doc.set_attribute(span, "style", "width:200px");
    frame.mark_layout_dirty();
    frame.update_frame();
    close(element(&frame.doc, "a").layout.border_rect.w, 100.0);
    close(element(&frame.doc, "c").layout.border_rect.w, 200.0);
}

#[test]
fn table_span_conformance_nested_definite_and_intrinsic_keyword_widths() {
    for width in ["auto", "min-content", "max-content"] {
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{border-spacing:0}}td{{padding:0}}#s{{width:{width}}}</style><table id=outer><tr><td id=s colspan=2><table id=inner style='width:240px'><tr><td></td><td></td></tr></table></td></tr><tr><td id=a></td><td id=b></td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&source, 600.0);
        for id in ["outer", "inner", "s"] {
            close(element(&doc, id).layout.border_rect.w, 240.0);
        }
        close(
            intrinsic_min_content_width(
                renderer.layout_engine(),
                element(&doc, "outer"),
                16.0,
                16.0,
            ),
            240.0,
        );
        close(
            intrinsic_max_content_width(
                renderer.layout_engine(),
                element(&doc, "outer"),
                16.0,
                16.0,
            ),
            240.0,
        );
    }
}

#[test]
fn table_span_conformance_collapsed_rowspan_perimeter_is_not_duplicated() {
    let source = "<!doctype html><style>body{margin:0}table{border-collapse:collapse}td{width:90px;padding:0;height:40px}tr:first-child{border-left:4px solid red}tr:last-child{border-left:6px solid blue}</style><table id=t><tr><td id=a rowspan=2></td><td id=b></td></tr><tr><td id=c></td></tr></table>";
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(source, 600.0);
    for (id, width) in [("t", 186.0), ("a", 93.0), ("b", 90.0), ("c", 90.0)] {
        close(element(&doc, id).layout.border_rect.w, width);
    }
    close(element(&doc, "a").layout.border_rect.h, 80.0);
}

#[test]
fn table_span_conformance_capped_percentage_span_preserves_residual_tracks() {
    for direction in ["ltr", "rtl"] {
        for first in [false, true] {
            let singles = "<tr><td id=a style='width:20%'></td><td id=b><i></i></td><td id=c><i></i></td></tr>";
            let spanning =
                "<tr><td id=s colspan=2 style='width:80%;max-width:40%'></td><td></td></tr>";
            let rows = if first {
                format!("{spanning}{singles}")
            } else {
                format!("{singles}{spanning}")
            };
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{width:500px;border-collapse:collapse;direction:{direction}}}td{{padding:0}}i{{display:block;width:50px;height:10px}}</style><table id=t>{rows}</table>"
            );
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&source, 800.0);
            for (id, width) in [("a", 100.0), ("b", 100.0), ("c", 300.0), ("s", 200.0)] {
                close(element(&doc, id).layout.border_rect.w, width);
            }
        }
    }
}

#[test]
fn table_span_conformance_cyclic_padding_is_deferred_without_table_growth() {
    for direction in ["ltr", "rtl"] {
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                for nested in [false, true] {
                    let inner = "<table id=t><tr><td id=s colspan=2 style='width:50%;max-width:80%;padding:calc(5px + 10%)'><i id=content></i></td></tr><tr><td id=a></td><td id=b></td></tr></table>";
                    let markup = if nested {
                        format!("<table id=outer><tr><td>{inner}</td></tr></table>")
                    } else {
                        inner.to_owned()
                    };
                    let source = format!(
                        "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;border-collapse:{collapse};direction:{direction}}}td{{padding:0;box-sizing:{sizing}}}i{{display:block;width:100px;height:10px}}</style>{markup}"
                    );
                    let mut renderer = crate::Renderer::new();
                    let mut doc = renderer.load_html(&source, 800.0);
                    for viewport in [800.0, 300.0, 800.0] {
                        renderer
                            .layout_engine()
                            .layout_no_cascade(&mut doc, viewport);
                        close(element(&doc, "t").layout.border_rect.w, 110.0);
                        close(element(&doc, "s").layout.border_rect.w, 110.0);
                        close(element(&doc, "s").layout.resolved_pad_left, 16.0);
                        close(element(&doc, "s").layout.resolved_pad_right, 16.0);
                        close(element(&doc, "s").layout.content_rect.w, 78.0);
                        close(element(&doc, "content").layout.border_rect.w, 100.0);
                        close(element(&doc, "a").layout.border_rect.w, 55.0);
                        close(element(&doc, "b").layout.border_rect.w, 55.0);
                        if nested {
                            close(element(&doc, "outer").layout.border_rect.w, 110.0);
                        }
                        close(
                            intrinsic_min_content_width(
                                renderer.layout_engine(),
                                element(&doc, "t"),
                                16.0,
                                16.0,
                            ),
                            110.0,
                        );
                        close(
                            intrinsic_max_content_width(
                                renderer.layout_engine(),
                                element(&doc, "t"),
                                16.0,
                                16.0,
                            ),
                            110.0,
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_cyclic_cell_minimum_keeps_calc_length_and_box_offsets() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for nested in [false, true] {
                let inner = "<table id=t><tr><td id=s colspan=2><i></i></td></tr><tr><td></td><td></td></tr></table>";
                let markup = if nested {
                    format!("<table id=outer><tr><td>{inner}</td></tr></table>")
                } else {
                    inner.to_owned()
                };
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;direction:{direction}}}td{{padding:0}}#s{{min-width:calc(200px + 50%);max-width:calc(1px + 1%);padding:calc(5px + 10%);border:2px solid;box-sizing:{sizing}}}i{{display:block;width:10px;height:10px}}</style>{markup}"
                );
                let expected = if sizing == "border-box" { 200.0 } else { 214.0 };
                let mut renderer = crate::Renderer::new();
                let doc = renderer.load_html(&source, 800.0);
                close(element(&doc, "t").layout.border_rect.w, expected);
                close(element(&doc, "s").layout.border_rect.w, expected);
                if nested {
                    close(element(&doc, "outer").layout.border_rect.w, expected);
                }
                close(
                    intrinsic_min_content_width(
                        renderer.layout_engine(),
                        element(&doc, "t"),
                        16.0,
                        16.0,
                    ),
                    expected,
                );
                close(
                    intrinsic_max_content_width(
                        renderer.layout_engine(),
                        element(&doc, "t"),
                        16.0,
                        16.0,
                    ),
                    expected,
                );
                close(
                    element(&doc, "s").layout.resolved_pad_left,
                    5.0 + expected * 0.1,
                );
            }
        }
    }
}

#[test]
fn table_span_conformance_cyclic_column_and_group_minima_keep_length_terms() {
    for direction in ["ltr", "rtl"] {
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;direction:{direction}}}td{{padding:0}}</style><table id=t><colgroup style='min-width:calc(60px + 70%)'><col style='min-width:calc(80px + 25%);box-sizing:border-box'><col style='max-width:calc(1px + 1%);box-sizing:border-box'></colgroup><tr><td id=a></td><td id=b></td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&source, 800.0);
        for viewport in [800.0, 300.0, 800.0] {
            renderer
                .layout_engine()
                .layout_no_cascade(&mut doc, viewport);
            close(element(&doc, "a").layout.border_rect.w, 80.0);
            close(element(&doc, "b").layout.border_rect.w, 60.0);
            close(element(&doc, "t").layout.border_rect.w, 140.0);
            close(
                intrinsic_min_content_width(
                    renderer.layout_engine(),
                    element(&doc, "t"),
                    16.0,
                    16.0,
                ),
                140.0,
            );
            close(
                intrinsic_max_content_width(
                    renderer.layout_engine(),
                    element(&doc, "t"),
                    16.0,
                    16.0,
                ),
                140.0,
            );
        }
    }
}

#[test]
fn table_span_conformance_cyclic_maximum_is_initial_but_definite_cap_is_used() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for maximum in ["10%", "calc(1px + 1%)", "60px"] {
                for span in [1, 2] {
                    let tail = if span == 2 {
                        "<tr><td></td><td></td></tr>"
                    } else {
                        ""
                    };
                    let source = format!(
                        "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;direction:{direction}}}td{{padding:0;font:16px monospace}}#s{{max-width:{maximum};padding:calc(3px + 10%);border:2px solid;box-sizing:{sizing}}}</style><table id=t><tr><td id=s colspan={span}>xxxx xxxx</td></tr>{tail}</table>"
                    );
                    let mut renderer = crate::Renderer::new();
                    let doc = renderer.load_html(&source, 800.0);
                    let engine = renderer.layout_engine();
                    let cell = element(&doc, "s");
                    let raw_maximum = engine.max_content_width_of_content(cell, 16.0, 16.0);
                    let raw_minimum = engine.min_content_width_of_content(cell, 16.0, 16.0);
                    assert!(raw_minimum + 10.0 < 60.0 && raw_maximum > 60.0);
                    let expected = if maximum == "60px" {
                        if sizing == "border-box" { 60.0 } else { 70.0 }
                    } else {
                        raw_maximum + 10.0
                    };
                    close(element(&doc, "t").layout.border_rect.w, expected);
                    close(cell.layout.border_rect.w, expected);
                    close(
                        intrinsic_max_content_width(engine, element(&doc, "t"), 16.0, 16.0),
                        expected,
                    );
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_percentage_edges_reuse_bounded_content_measurements() {
    let mut doc = crate::parse_html(
        "<!doctype html><style>td{font:16px monospace;min-width:calc(20px + 30%);max-width:60px;padding:calc(3px + 10%);border:2px solid}</style><table><tr><td id=s>xxxx xxxx</td></tr></table>",
    );
    let mut engine = LayoutEngine::new();
    doc.update_computed_style(&mut engine);
    let cell = element(&doc, "s");
    let measurements = engine.intrinsic_measurement_memo.begin(&engine, cell);
    super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
    super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
    let first = cell_intrinsic_outer_width(&engine, cell, 16.0, 0.0, 16.0);
    let work = (
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
    );
    assert!(work.0 > 0 && work.1 > 0);
    let second = cell_intrinsic_outer_width(&engine, cell, 16.0, 300.0, 16.0);
    assert_eq!(
        work,
        (
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
        )
    );
    close(first.1, 70.0);
    close(second.1, 130.0);
    drop(measurements);
    assert_eq!(
        second,
        cell_intrinsic_outer_width(&engine, cell, 16.0, 300.0, 16.0)
    );
    let (minimum, rb) = cell_min_content_outer_width_and_box(&engine, cell, 16.0, 0.0, 16.0);
    let minimum_calls = super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get());
    let maximum = cell_max_content_outer_width_with_minimum(
        &engine,
        cell,
        16.0,
        0.0,
        16.0,
        Some((minimum, rb)),
    );
    assert_eq!(
        minimum_calls,
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get())
    );
    close(maximum, 70.0);
}

#[test]
fn table_span_conformance_preserved_zero_percentage_maximum_is_cyclic() {
    let mut doc = crate::parse_html(
        "<!doctype html><style>td{font:16px monospace;padding:0}</style><table><tr><td id=s>xxxx xxxx</td></tr></table>",
    );
    let mut engine = LayoutEngine::new();
    doc.update_computed_style(&mut engine);
    let id = doc.get_element_by_id("s").unwrap();
    let cell = doc.get_box_by_id_mut(id).unwrap();
    // The parser currently folds away zero percentage terms. Exercise the
    // table's rule with retained percentage provenance, not authored-text scans.
    std::sync::Arc::make_mut(&mut cell.style).box_.max_width =
        CssLength::CalcExpr(Box::new(CalcNode::Add(
            Box::new(CalcNode::Value(CssLength::Px(1.0))),
            Box::new(CalcNode::Value(CssLength::Percent(0.0))),
        )));
    let raw = engine.max_content_width_of_content(cell, 16.0, 16.0);
    let pair = cell_intrinsic_outer_width(&engine, cell, 16.0, 0.0, 16.0);
    close(pair.1, raw);
    close(
        cell_max_content_outer_width(&engine, cell, 16.0, 0.0, 16.0),
        raw,
    );
}

#[test]
fn table_span_conformance_caption_outer_floor_counts_table_edges_once() {
    for direction in ["ltr", "rtl"] {
        for collapse in ["separate", "collapse"] {
            for sizing in ["content-box", "border-box"] {
                for cells in [false, true] {
                    for side in ["top", "bottom"] {
                        for width in ["auto", "120px"] {
                            let rows = if cells {
                                "<tr><td id=s colspan=2><i style='width:40px'></i></td></tr><tr><td id=a style='width:25%'></td><td id=b><i style='width:10px'></i></td></tr>"
                            } else {
                                ""
                            };
                            let border = if collapse == "separate" { 2.0 } else { 4.0 };
                            let source = format!(
                                "<!doctype html><style>body{{margin:0}}table{{width:{width};box-sizing:{sizing};border-collapse:{collapse};border-spacing:3px;direction:{direction};padding:10px;border:{border}px solid}}td{{padding:0}}i{{display:block;height:10px}}caption{{width:200px;box-sizing:{sizing};padding:6px;border:2px solid;margin:5px;caption-side:{side};height:20px}}</style><table id=t><caption id=cap></caption>{rows}</table>"
                            );
                            let caption_border = if sizing == "border-box" { 200.0 } else { 216.0 };
                            let outer = caption_border + 10.0;
                            // A collapsed table without columns has no
                            // borders or padding (Chrome 154: 0×0).
                            let offsets = if collapse == "separate" {
                                24.0
                            } else if cells {
                                4.0
                            } else {
                                0.0
                            };
                            let content = outer - offsets;
                            let mut renderer = crate::Renderer::new();
                            let mut doc = renderer.load_html(&source, 800.0);
                            for viewport in [800.0, 300.0, 800.0] {
                                renderer
                                    .layout_engine()
                                    .layout_no_cascade(&mut doc, viewport);
                                close(element(&doc, "t").layout.border_rect.w, outer);
                                close(element(&doc, "t").layout.content_rect.w, content);
                                close(element(&doc, "cap").layout.border_rect.w, caption_border);
                                close(element(&doc, "cap").layout.margin_rect.w, outer);
                                close(element(&doc, "t").layout.box_fragments[0].w, outer);
                                close(
                                    intrinsic_min_content_width(
                                        renderer.layout_engine(),
                                        element(&doc, "t"),
                                        16.0,
                                        16.0,
                                    ),
                                    content,
                                );
                                close(
                                    intrinsic_max_content_width(
                                        renderer.layout_engine(),
                                        element(&doc, "t"),
                                        16.0,
                                        16.0,
                                    ),
                                    content,
                                );
                                if cells {
                                    let gap = if collapse == "separate" { 3.0 } else { 0.0 };
                                    let assignable = content - 3.0 * gap;
                                    close(
                                        element(&doc, "a").layout.border_rect.w,
                                        assignable * 0.25,
                                    );
                                    close(
                                        element(&doc, "b").layout.border_rect.w,
                                        assignable * 0.75,
                                    );
                                    close(
                                        element(&doc, "s").layout.border_rect.w,
                                        assignable + gap,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_caption_keyword_bounds_integrate_with_nested_spans() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for style in [
                "width:max-content;max-width:60px",
                "width:20px;min-width:max-content",
                "width:200px;max-width:min-content",
                "width:min-content;min-width:max-content;max-width:min-content",
                "width:fit-content(60px)",
                "width:20px;min-width:fit-content(60px)",
                "width:max-content;max-width:fit-content(60px)",
            ] {
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;direction:{direction}}}td{{padding:0}}#t{{border:2px solid;padding:3px}}caption{{font:16px monospace;padding:4px;border:2px solid;box-sizing:{sizing};{style}}}i{{display:block;width:20px;height:10px}}</style><table id=outer><tr><td><table id=t><caption id=cap>xxxx xxxx</caption><tr><td id=s colspan=2><i></i></td></tr><tr><td></td><td></td></tr></table></td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html(&source, 800.0);
                let raw_min = renderer.layout_engine().min_content_width_of_content(
                    element(&doc, "cap"),
                    16.0,
                    16.0,
                );
                let raw_max = renderer.layout_engine().max_content_width_of_content(
                    element(&doc, "cap"),
                    16.0,
                    16.0,
                );
                assert!(raw_min + 12.0 < 60.0 && raw_max > 60.0);
                let outer = match style {
                    "width:max-content;max-width:60px" => {
                        if sizing == "border-box" {
                            60.0
                        } else {
                            72.0
                        }
                    }
                    "width:200px;max-width:min-content" => raw_min + 12.0,
                    "width:20px;min-width:max-content"
                    | "width:min-content;min-width:max-content;max-width:min-content" => {
                        raw_max + 12.0
                    }
                    _ => 72.0,
                };
                for viewport in [800.0, 300.0, 800.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut doc, viewport);
                    close(element(&doc, "t").layout.border_rect.w, outer);
                    close(element(&doc, "outer").layout.border_rect.w, outer);
                    close(element(&doc, "cap").layout.border_rect.w, outer);
                    close(element(&doc, "s").layout.border_rect.w, outer - 10.0);
                    close(
                        intrinsic_min_content_width(
                            renderer.layout_engine(),
                            element(&doc, "t"),
                            16.0,
                            16.0,
                        ),
                        outer - 10.0,
                    );
                    close(
                        intrinsic_max_content_width(
                            renderer.layout_engine(),
                            element(&doc, "t"),
                            16.0,
                            16.0,
                        ),
                        outer - 10.0,
                    );
                    let cold = crate::Renderer::new().load_html(&source, viewport);
                    for id in ["t", "outer", "cap", "s"] {
                        assert_eq!(
                            element(&doc, id).layout.border_rect,
                            element(&cold, id).layout.border_rect
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_caption_cyclic_bounds_do_not_reexpand_the_grid() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{border-spacing:0;direction:{direction};padding:3px;border:2px solid}}td{{padding:0}}caption{{width:50%;min-width:calc(160px + 25%);max-width:calc(1px + 10%);padding:4px;border:2px solid;margin:3px;box-sizing:{sizing}}}i{{display:block;width:20px;height:10px}}</style><table id=t><caption id=cap><i></i></caption><tr><td colspan=2><i></i></td></tr><tr><td></td><td></td></tr></table>"
            );
            let base = if sizing == "border-box" { 160.0 } else { 172.0 };
            let outer = base + 6.0;
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&source, 800.0);
            for viewport in [800.0, 300.0, 800.0] {
                renderer
                    .layout_engine()
                    .layout_no_cascade(&mut doc, viewport);
                close(element(&doc, "t").layout.border_rect.w, outer);
                close(
                    element(&doc, "cap").layout.border_rect.w,
                    base + 0.25 * outer,
                );
                close(
                    intrinsic_min_content_width(
                        renderer.layout_engine(),
                        element(&doc, "t"),
                        16.0,
                        16.0,
                    ),
                    outer - 10.0,
                );
                close(
                    intrinsic_max_content_width(
                        renderer.layout_engine(),
                        element(&doc, "t"),
                        16.0,
                        16.0,
                    ),
                    outer - 10.0,
                );
            }
        }
    }
}

#[test]
fn table_span_conformance_caption_streamed_growth_and_bound_mutation() {
    let prefix = "<!doctype html><style>body{margin:0}table{border-spacing:0;padding:3px;border:2px solid}td{padding:0}caption{height:10px}i{display:block;width:10px;height:10px}</style><table id=t><caption id=first style='width:80px'></caption><tr><td id=a style='width:50%'></td><td id=b></td></tr><tr><td colspan=2><i></i></td></tr>";
    let mut frame = crate::frame::EngineFrame::empty(800.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(prefix.as_bytes());
    frame.update_frame();
    close(element(&frame.doc, "t").layout.border_rect.w, 80.0);
    close(element(&frame.doc, "a").layout.border_rect.w, 35.0);
    frame.feed_html_chunk(
        br#"<caption id=late style='width:200px;caption-side:bottom'></caption></table>"#,
    );
    frame.update_frame();
    close(element(&frame.doc, "t").layout.border_rect.w, 200.0);
    close(element(&frame.doc, "a").layout.border_rect.w, 95.0);
    let late = frame.doc.get_element_by_id("late").unwrap();
    frame.doc.set_attribute(
        late,
        "style",
        "width:200px;max-width:120px;caption-side:bottom",
    );
    frame.mark_layout_dirty();
    frame.update_frame();
    for viewport in [800.0, 300.0, 800.0] {
        frame.resize(viewport, 400.0);
        frame.update_frame();
        close(element(&frame.doc, "t").layout.border_rect.w, 120.0);
        close(element(&frame.doc, "a").layout.border_rect.w, 55.0);
        close(element(&frame.doc, "b").layout.border_rect.w, 55.0);
        close(element(&frame.doc, "late").layout.border_rect.w, 120.0);
    }
}

#[test]
fn table_span_conformance_caption_bounds_query_each_needed_metric_once() {
    let source = "<!doctype html><style>caption{font:16px monospace;padding:4px;border:2px solid;box-sizing:border-box;width:max-content;min-width:max-content;max-width:max-content}</style><table><caption id=cap>xxxx xxxx</caption></table>";
    let mut doc = crate::parse_html(source);
    let mut engine = LayoutEngine::new();
    doc.update_computed_style(&mut engine);
    let caption = element(&doc, "cap");
    let reset = || {
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
    };
    let work = || {
        (
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
        )
    };
    reset();
    let maximum = engine.max_content_width_of_content(caption, 16.0, 16.0);
    let reference = work();
    assert!(reference.1 > 0);
    reset();
    close(
        caption_min_content_contribution(&engine, caption, 16.0, 16.0),
        maximum + 12.0,
    );
    assert_eq!(
        work(),
        reference,
        "three keyword uses must share one raw maximum query"
    );
    let mut definite = crate::parse_html(
        "<!doctype html><style>caption{width:200px;min-width:160px;max-width:180px;padding:4px;border:2px solid;box-sizing:border-box}</style><table><caption id=cap>xxxx xxxx</caption></table>",
    );
    definite.update_computed_style(&mut engine);
    reset();
    close(
        caption_min_content_contribution(&engine, element(&definite, "cap"), 16.0, 16.0),
        180.0,
    );
    assert_eq!(
        work(),
        (0, 0),
        "definite caption bounds must not measure content"
    );
}

fn mixed_auto_source(
    request: &str,
    origin: &str,
    direction: &str,
    collapse: &str,
    bounded: bool,
) -> String {
    let content = if bounded { "xxxx xxxx" } else { "" };
    let rows = match origin {
        "column" => "<colgroup><col class=request><col></colgroup><tr><td id=a></td><td id=b><i></i></td></tr>".to_owned(),
        "span" => format!("<tr><td id=s class=request colspan=2>{content}</td><td></td></tr><tr><td id=a></td><td id=b></td><td id=c><i></i></td></tr>"),
        _ => format!("<tr><td id=a class=request>{content}</td><td id=b><i></i></td></tr>"),
    };
    let bounds = if bounded {
        "min-width:calc(40px + 10%);max-width:60px;padding:calc(3px + 5%);border:2px solid;box-sizing:border-box"
    } else {
        ""
    };
    format!(
        "<!doctype html><style>body{{margin:0}}table{{width:80%;max-width:500px;border-spacing:3px 2px;direction:{direction};border-collapse:{collapse}}}td{{padding:0;height:20px;font:16px monospace}}.request{{width:{request};{bounds}}}caption{{width:360px;height:10px}}i{{display:block;width:20px;height:10px}}</style><table id=t><caption id=cap></caption>{rows}</table>"
    )
}

fn assert_mixed_auto_geometry(actual: &Document, control: &Document, origin: &str) {
    let ids: &[&str] = if origin == "span" {
        &["t", "cap", "s", "a", "b", "c"]
    } else {
        &["t", "cap", "a", "b"]
    };
    for id in ids {
        let a = &element(actual, id).layout;
        let b = &element(control, id).layout;
        assert_eq!(a.border_rect, b.border_rect, "{origin}/{id}");
        assert_eq!(a.content_rect, b.content_rect, "{origin}/{id}");
        assert_eq!(a.padding_rect, b.padding_rect, "{origin}/{id}");
    }
}

#[test]
fn table_span_conformance_mixed_percent_auto_cells_columns_and_spans() {
    for request in [
        "calc(40px + 50%)",
        "calc(40px + 0%)",
        "min(40px, 50%)",
        "max(40px, 50%)",
        "clamp(40px, 50%, 300px)",
    ] {
        for origin in ["cell", "column", "span"] {
            for direction in ["ltr", "rtl"] {
                for collapse in ["separate", "collapse"] {
                    let source = mixed_auto_source(request, origin, direction, collapse, false);
                    let control_source =
                        mixed_auto_source("auto", origin, direction, collapse, false);
                    let mut renderer = crate::Renderer::new();
                    let mut doc = renderer.load_html(&source, 800.0);
                    for viewport in [800.0, 350.0, 900.0] {
                        renderer
                            .layout_engine()
                            .layout_no_cascade(&mut doc, viewport);
                        let control = crate::Renderer::new().load_html(&control_source, viewport);
                        assert_mixed_auto_geometry(&doc, &control, origin);
                        close(element(&doc, "a").layout.border_rect.w, 0.0);
                        if origin == "span" {
                            close(element(&doc, "b").layout.border_rect.w, 0.0);
                            close(
                                element(&doc, "s").layout.border_rect.w,
                                if collapse == "collapse" { 0.0 } else { 3.0 },
                            );
                        }
                        let requested = crate::dom::query_selector(&doc.root, ".request").unwrap();
                        assert!(
                            requested.style.box_.width.has_percentage(),
                            "{request}: authored style must survive"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_mixed_percent_auto_preserves_bounds_and_box_offsets() {
    for origin in ["cell", "span"] {
        for direction in ["ltr", "rtl"] {
            for collapse in ["separate", "collapse"] {
                let source =
                    mixed_auto_source("calc(140px + 50%)", origin, direction, collapse, true);
                let control_source = mixed_auto_source("auto", origin, direction, collapse, true);
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html(&source, 800.0);
                for viewport in [800.0, 350.0, 900.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut doc, viewport);
                    let control = crate::Renderer::new().load_html(&control_source, viewport);
                    assert_mixed_auto_geometry(&doc, &control, origin);
                    let table = element(&doc, "t");
                    let other = element(&control, "t");
                    close(
                        intrinsic_min_content_width(renderer.layout_engine(), table, 16.0, 16.0),
                        intrinsic_min_content_width(renderer.layout_engine(), other, 16.0, 16.0),
                    );
                    close(
                        intrinsic_max_content_width(renderer.layout_engine(), table, 16.0, 16.0),
                        intrinsic_max_content_width(renderer.layout_engine(), other, 16.0, 16.0),
                    );
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_mixed_percent_streaming_preserves_plain_percent_requests() {
    let mut frame = crate::frame::EngineFrame::empty(800.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<!doctype html><style>body{margin:0}table{width:500px;border-spacing:0}td{padding:0}caption{width:200px;height:10px}i{display:block;width:20px;height:10px}</style><table id=t><caption></caption><tr><td id=a style="width:calc(40px + 50%)"></td><td id=b><i></i></td></tr>"#);
    frame.update_frame();
    close(element(&frame.doc, "a").layout.border_rect.w, 0.0);
    close(element(&frame.doc, "b").layout.border_rect.w, 500.0);
    let cell = frame.doc.get_element_by_id("a").unwrap();
    for (style, expected) in [
        ("width:40%", 200.0),
        ("width:calc(80px + 50%)", 0.0),
        ("width:160px", 160.0),
        ("width:calc(80px + 0%)", 0.0),
    ] {
        frame.doc.set_attribute(cell, "style", style);
        frame.mark_layout_dirty();
        frame.update_frame();
        close(element(&frame.doc, "a").layout.border_rect.w, expected);
        close(
            element(&frame.doc, "b").layout.border_rect.w,
            500.0 - expected,
        );
    }
    frame.feed_html_chunk(
        br#"<tr><td id=s colspan=2 style="width:calc(300px + 50%)"></td></tr></table>"#,
    );
    frame.update_frame();
    close(element(&frame.doc, "t").layout.border_rect.w, 500.0);
    close(element(&frame.doc, "a").layout.border_rect.w, 0.0);
    close(element(&frame.doc, "s").layout.border_rect.w, 500.0);
}

#[test]
fn table_span_conformance_mixed_percent_measurement_work_matches_auto() {
    let run = |request| {
        let mut doc = crate::parse_html(&mixed_auto_source(
            request, "span", "rtl", "collapse", false,
        ));
        let mut engine = LayoutEngine::new();
        doc.update_computed_style(&mut engine);
        let id = doc.get_element_by_id("t").unwrap();
        let table = doc.get_box_by_id_mut(id).unwrap();
        let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
        TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
        layout_table(
            &engine,
            table,
            &rb,
            &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0),
        );
        let work = (
            TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get()),
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
        );
        (doc, work)
    };
    let actual = run("calc(40px + 50%)");
    let control = run("auto");
    assert_mixed_auto_geometry(&actual.0, &control.0, "span");
    assert_eq!(actual.1, control.1);
    assert_eq!(
        actual.1.0, 5,
        "resolve five origins, not covered slots or a second sizing walk"
    );
    assert!(actual.1.1 > 0 && actual.1.2 > 0);
}

#[test]
fn table_span_conformance_fixed_virtual_tracks_and_excess() {
    let track = |length, percent, specified| FixedColumnWidth {
        length,
        percent,
        specified,
    };
    for (tracks, expected) in [
        (
            [track(40.0, 50.0, true), track(80.0, 0.0, true)],
            [200.0, 100.0],
        ),
        (
            [track(40.0, 0.0, true), track(80.0, 0.0, true)],
            [100.0, 200.0],
        ),
        (
            [track(0.0, 25.0, true), track(0.0, 50.0, true)],
            [100.0, 200.0],
        ),
        (
            [track(0.0, 0.0, true), track(0.0, 0.0, true)],
            [150.0, 150.0],
        ),
        (
            [track(40.0, 50.0, true), track(0.0, 0.0, false)],
            [190.0, 110.0],
        ),
        (
            [track(40.0, 150.0, true), track(80.0, 50.0, true)],
            [175.0, 125.0],
        ),
        (
            [track(0.0, 150.0, true), track(0.0, 50.0, true)],
            [225.0, 75.0],
        ),
    ] {
        for reverse in [false, true] {
            let mut tracks = tracks;
            let mut expected = expected;
            if reverse {
                tracks.reverse();
                expected.reverse();
            }
            let mut widths = [0.0; 2];
            distribute_fixed_column_widths(&mut widths, &tracks, 300.0);
            for (actual, expected) in widths.into_iter().zip(expected) {
                close(actual, expected);
            }
        }
    }
}

#[test]
fn table_span_conformance_fixed_mixed_cells_columns_resize_and_zero_percent() {
    for origin in ["cell", "column"] {
        for direction in ["ltr", "rtl"] {
            for (request, expected) in [
                // csswg-drafts#94 (WPT fixed-layout-calc-width-001, Chrome
                // 154): a calc() mixing a length and a percentage is `auto`.
                ("calc(40px + 50%)", [220.0, 80.0]),
                ("calc(40px + 0%)", [220.0, 80.0]),
                ("calc(40px + 150%)", [220.0, 80.0]),
            ] {
                let columns = if origin == "column" {
                    format!("<col style='width:{request}'><col style='width:80px'>")
                } else {
                    String::new()
                };
                let first = if origin == "cell" { request } else { "auto" };
                let second = if origin == "cell" { "80px" } else { "auto" };
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;border-spacing:0;direction:{direction}}}td{{padding:0;height:10px;min-width:0;max-width:1000px}}</style><table id=t>{columns}<tr><td id=a style='width:{first}'></td><td id=b style='width:{second}'></td></tr><tr><td colspan=2 style='width:900px'></td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html(&source, 800.0);
                for viewport in [800.0, 350.0, 900.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut doc, viewport);
                    close(element(&doc, "t").layout.border_rect.w, 300.0);
                    close(element(&doc, "a").layout.border_rect.w, expected[0]);
                    close(element(&doc, "b").layout.border_rect.w, expected[1]);
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_fixed_mixed_spans_spacing_and_column_priority() {
    for direction in ["ltr", "rtl"] {
        for spacing in [0.0, 6.0] {
            // Assignable area is 300; span includes exactly one internal gap.
            let request = 40.0 + spacing;
            let table_width = 300.0 + 4.0 * spacing;
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:{table_width}px;border-spacing:{spacing}px;direction:{direction}}}td{{padding:0;height:10px}}</style><table id=t><col style='width:20px'><col><col style='width:80px'><tr><td id=s colspan=2 style='width:calc({request}px + 50%)'></td><td style='width:900px'></td></tr><tr><td id=a></td><td id=b></td><td id=c></td></tr></table>"
            );
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&source, 800.0);
            close(element(&doc, "t").layout.border_rect.w, table_width);
            // The mixed calc() span is `auto` (csswg-drafts#94; Chrome 154
            // gives 20/188/80 and a 214px span at 6px spacing in a 312px table).
            close(element(&doc, "a").layout.border_rect.w, 20.0);
            close(element(&doc, "b").layout.border_rect.w, 200.0);
            close(element(&doc, "c").layout.border_rect.w, 80.0);
            close(element(&doc, "s").layout.border_rect.w, 220.0 + spacing);
        }
    }
}

#[test]
fn table_span_conformance_fixed_percentage_cells_ignore_box_offsets() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for collapse in ["separate", "collapse"] {
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;box-sizing:border-box;border-spacing:0;border-collapse:{collapse};direction:{direction}}}td{{padding:10px;border:4px solid;box-sizing:{sizing};height:10px;min-width:0;max-width:1000px}}</style><table id=t><tr><td id=a style='width:calc(40px + 50%)'></td><td id=b style='width:80px'></td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let doc = renderer.load_html(&source, 800.0);
                let a = element(&doc, "a");
                let b = element(&doc, "b");
                // Collapsed perimeter halves consume four pixels of table width.
                let area = if collapse == "collapse" { 296.0 } else { 300.0 };
                let length_b = if sizing == "content-box" {
                    if collapse == "collapse" { 104.0 } else { 108.0 }
                } else {
                    80.0
                };
                // `a`'s mixed calc() is `auto` (csswg-drafts#94; Chrome 154:
                // 192/104 collapsed, content-box), so it takes the rest.
                close(a.layout.border_rect.w, area - length_b);
                close(b.layout.border_rect.w, length_b);
                close(element(&doc, "t").layout.border_rect.w, 300.0);
            }
        }
    }
}

#[test]
fn table_span_conformance_fixed_bounds_preserve_length_floor_and_percentage_cap() {
    for origin in ["cell", "column"] {
        for (first, expected) in [
            ("width:25%;max-width:20%;min-width:90%", [60.0, 240.0]),
            ("width:0%;min-width:90%", [0.0, 300.0]),
            (
                "width:40px;min-width:80px;max-width:20px",
                [400.0 / 3.0, 500.0 / 3.0],
            ),
        ] {
            let second = "width:80px;min-width:100px;max-width:50px";
            let columns = if origin == "column" {
                format!("<col style='{first}'><col style='{second}'>")
            } else {
                String::new()
            };
            let (first, second) = if origin == "cell" {
                (first, second)
            } else {
                ("", "")
            };
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:300px;border-spacing:0}}td{{padding:0}}</style><table id=t>{columns}<tr><td id=a style='{first}'></td><td id=b style='{second}'></td></tr></table>"
            );
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html(&source, 800.0);
            close(element(&doc, "a").layout.border_rect.w, expected[0]);
            close(element(&doc, "b").layout.border_rect.w, expected[1]);
            close(element(&doc, "t").layout.border_rect.w, 300.0);
        }
    }
}

#[test]
fn table_span_conformance_fixed_mixed_measurements_reused() {
    let run = |request, old| {
        let source = format!(
            "<!doctype html><style>table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0}}</style><table id=t><tr><td colspan=2 style='width:{request}'></td><td style='width:80px'></td></tr><tr><td></td><td></td><td></td></tr></table>"
        );
        let mut doc = crate::parse_html(&source);
        let mut engine = LayoutEngine::new();
        doc.update_computed_style(&mut engine);
        let id = doc.get_element_by_id("t").unwrap();
        let table = doc.get_box_by_id_mut(id).unwrap();
        let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
        fixed_prepass_bypass_tests::with_reference(old, || {
            TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.set(0));
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            layout_table(
                &engine,
                table,
                &rb,
                &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0),
            );
            (
                TABLE_CELL_BOX_RESOLUTIONS.with(|count| count.get()),
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
                super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
            )
        })
    };
    let mixed = run("calc(40px + 50%)", false);
    assert_eq!(mixed, run("calc(40px + 0%)", false));
    let old = run("calc(40px + 50%)", true);
    assert_eq!(old, run("calc(40px + 0%)", true));
    assert_eq!(
        old.0.0, 5,
        "canonical reference resolves five origin boxes, not covered span slots"
    );
    assert_eq!(
        mixed.0.0, 0,
        "separate fixed tracks consume no preliminary cell boxes"
    );
    assert_eq!(old.1, [15, 5]);
    assert_eq!(mixed.1, [0, 0]);
    assert!(
        mixed.0.1 < old.0.1,
        "omit actual minimum queries, not just counters"
    );
    assert_eq!(mixed.0.2, old.0.2);
}

#[test]
fn table_span_conformance_fixed_mixed_mutation_and_assignable_resize() {
    let source = "<!doctype html><style>body{margin:0}table{table-layout:fixed;width:75%;border-spacing:0}td{padding:0}</style><table id=t><tr><td id=a style='width:calc(40px + 50%)'></td><td id=b style='width:80px'></td></tr></table>";
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(source), 400.0, 400.0);
    frame.update_frame();
    let cell = frame.doc.get_element_by_id("a").unwrap();
    for (viewport, request, expected) in [
        // Mixed calc() widths are `auto` (csswg-drafts#94, Chrome 154).
        (400.0, "calc(40px + 50%)", [220.0, 80.0]),
        (800.0, "calc(40px + 50%)", [520.0, 80.0]),
        (400.0, "calc(40px + 0%)", [220.0, 80.0]),
        (400.0, "calc(40px + 150%)", [220.0, 80.0]),
        (400.0, "calc(40px + 50%)", [220.0, 80.0]),
    ] {
        frame
            .doc
            .set_attribute(cell, "style", &format!("width:{request}"));
        frame.resize(viewport, 400.0);
        frame.mark_layout_dirty();
        frame.update_frame();
        close(
            element(&frame.doc, "t").layout.border_rect.w,
            viewport * 0.75,
        );
        close(element(&frame.doc, "a").layout.border_rect.w, expected[0]);
        close(element(&frame.doc, "b").layout.border_rect.w, expected[1]);
    }
}

#[test]
fn table_span_conformance_fixed_separate_offsets_cold_warm_and_percentage_exception() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for request in ["80px", "calc(40px + 40px)", "40%", "calc(80px + 0%)"] {
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:75%;border-collapse:separate;border-spacing:0;direction:{direction}}}td{{padding:0;height:10px}}#a{{width:{request};box-sizing:{sizing};padding:10px;border:2px solid}}</style><table id=t><tr><td id=a></td><td id=b></td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let mut warm = renderer.load_html(&source, 400.0);
                for viewport in [400.0, 640.0, 400.0, 400.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut warm, viewport);
                    let cold = crate::Renderer::new().load_html(&source, viewport);
                    let table_width = viewport * 0.75;
                    // `calc(80px + 0%)` is `auto` (csswg-drafts#94; Chrome 154: 150/150).
                    let width = if request == "40%" {
                        table_width * 0.4
                    } else if request == "calc(80px + 0%)" {
                        table_width / 2.0
                    } else if sizing == "content-box" && !request.contains('%') {
                        104.0
                    } else {
                        80.0
                    };
                    for doc in [&warm, &cold] {
                        close(element(doc, "t").layout.border_rect.w, table_width);
                        close(element(doc, "a").layout.border_rect.w, width);
                        close(element(doc, "a").layout.content_rect.w, width - 24.0);
                        close(element(doc, "b").layout.border_rect.w, table_width - width);
                    }
                    for id in ["t", "a", "b"] {
                        let a = &element(&warm, id).layout;
                        let b = &element(&cold, id).layout;
                        assert_eq!(
                            a.border_rect, b.border_rect,
                            "{direction}/{sizing}/{request}/{viewport}/{id}"
                        );
                        assert_eq!(a.content_rect, b.content_rect);
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_fixed_separate_span_offsets_and_column_priority() {
    for direction in ["ltr", "rtl"] {
        for sizing in ["content-box", "border-box"] {
            for columns in [0, 1, 2] {
                let columns_html = match columns {
                    1 => "<col style='width:40px'><col><col>",
                    2 => "<col style='width:40px'><col style='width:40px'><col>",
                    _ => "",
                };
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{table-layout:fixed;width:75%;border-collapse:separate;border-spacing:6px;direction:{direction}}}td{{padding:0;height:10px}}#s{{width:80px;box-sizing:{sizing};padding:10px;border:2px solid}}</style><table id=t>{columns_html}<tr><td id=s colspan=2></td><td id=c></td></tr><tr><td id=a></td><td id=b></td><td></td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let mut warm = renderer.load_html(&source, 400.0);
                for viewport in [400.0, 640.0, 400.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut warm, viewport);
                    let cold = crate::Renderer::new().load_html(&source, viewport);
                    let area = viewport * 0.75 - 24.0;
                    let span_width = if columns == 2 {
                        86.0
                    } else if sizing == "content-box" {
                        104.0
                    } else {
                        80.0
                    };
                    let (first, second) = if columns == 0 {
                        ((span_width - 6.0) / 2.0, (span_width - 6.0) / 2.0)
                    } else {
                        (40.0, span_width - 46.0)
                    };
                    for doc in [&warm, &cold] {
                        close(element(doc, "t").layout.border_rect.w, viewport * 0.75);
                        close(element(doc, "s").layout.border_rect.w, span_width);
                        close(element(doc, "s").layout.content_rect.w, span_width - 24.0);
                        close(element(doc, "a").layout.border_rect.w, first);
                        close(element(doc, "b").layout.border_rect.w, second);
                        close(
                            element(doc, "c").layout.border_rect.w,
                            area - first - second,
                        );
                    }
                    for id in ["s", "a", "b", "c"] {
                        assert_eq!(
                            element(&warm, id).layout.border_rect,
                            element(&cold, id).layout.border_rect
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_fixed_separate_offsets_without_intrinsic_measurements() {
    for span in [1, 2] {
        let run = |padding| {
            let source = format!(
                "<!doctype html><style>table{{width:300px;table-layout:fixed;border-collapse:separate;border-spacing:0}}td{{padding:0}}#s{{width:80px;box-sizing:content-box;padding:{padding}px;border:2px solid}}</style><table id=t><tr><td id=s colspan={span}><div>words must not be intrinsically remeasured</div></td><td></td></tr></table>"
            );
            let mut doc = crate::parse_html(&source);
            let mut engine = LayoutEngine::new();
            doc.update_computed_style(&mut engine);
            let id = doc.get_element_by_id("t").unwrap();
            let table = doc.get_box_by_id_mut(id).unwrap();
            let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let (_, work) = fixed_prepass_bypass_tests::with_reference(false, || {
                layout_table(
                    &engine,
                    table,
                    &rb,
                    &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0),
                );
            });
            let measurements = (
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
                super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
            );
            close(
                element(&doc, "s").layout.border_rect.w,
                84.0 + padding as f32 * 2.0,
            );
            (measurements, work)
        };
        assert_eq!(run(0), ((0, 0), [0, 0]));
        assert_eq!(run(10), ((0, 0), [0, 0]));
    }
}

#[test]
fn table_span_conformance_fixed_separate_text_widths_follow_tables3_not_legacy_offsets() {
    // Tables 3 width-distribution-in-fixed-mode omits percentage cell offsets
    // (the parent's Chrome GUI baseline has 99/201 for 25%). An affine calc()
    // request is `auto` (csswg-drafts#94, WPT fixed-layout-calc-width-001),
    // which matches Chrome's 150/150.
    // CSS2's content-width definition does not contain the Tables 3 exception.
    for (request, sizing, span, expected) in [
        ("80px", "content-box", 1, [104.0, 196.0]),
        ("80px", "border-box", 1, [80.0, 220.0]),
        ("25%", "content-box", 1, [75.0, 225.0]),
        ("25%", "border-box", 1, [75.0, 225.0]),
        ("100px", "content-box", 2, [124.0, 176.0]),
        ("calc(40px + 20%)", "content-box", 1, [150.0, 150.0]),
    ] {
        for direction in ["ltr", "rtl"] {
            let source = format!(
                "<!doctype html><style>body{{margin:0;font:16px system-ui}}table{{table-layout:fixed;width:300px;border-collapse:separate;border-spacing:0;direction:{direction}}}td{{padding:0;height:32px}}#first{{width:{request};padding:10px;border:2px solid;box-sizing:{sizing}}}</style><table id=t><tr><td id=first colspan={span}>A</td><td id=last>B</td></tr></table>"
            );
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&source, 800.0);
            for viewport in [800.0, 500.0, 800.0] {
                renderer
                    .layout_engine()
                    .layout_no_cascade(&mut doc, viewport);
                close(element(&doc, "t").layout.border_rect.w, 300.0);
                close(element(&doc, "first").layout.border_rect.w, expected[0]);
                close(
                    element(&doc, "first").layout.content_rect.w,
                    expected[0] - 24.0,
                );
                close(element(&doc, "last").layout.border_rect.w, expected[1]);
            }
        }
    }
}

#[test]
fn table_span_conformance_rowmin_measures_lines_before_height_and_min_height_requests() {
    for tag in ["td", "th"] {
        for sizing in ["content-box", "border-box"] {
            for (request, content_box, border_box) in [
                ("height:32px", 56.0, 44.0),
                ("height:0", 44.0, 44.0),
                ("min-height:32px", 56.0, 44.0),
                ("height:0;min-height:80px", 104.0, 80.0),
            ] {
                for vertical in ["top", "middle", "bottom"] {
                    let expected = if sizing == "content-box" {
                        content_box
                    } else {
                        border_box
                    };
                    let source = format!(
                        "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0}}td,th{{padding:0;font:16px/20px sans-serif;font-weight:400}}#a{{width:80px;box-sizing:{sizing};padding:10px;border:2px solid;vertical-align:{vertical};{request}}}</style><table id=t><tr id=r><{tag} id=a>A</{tag}><td id=b>B</td></tr></table>"
                    );
                    let mut renderer = crate::Renderer::new();
                    let mut warm = renderer.load_html(&source, 800.0);
                    for viewport in [800.0, 400.0, 800.0] {
                        renderer
                            .layout_engine()
                            .layout_no_cascade(&mut warm, viewport);
                        let cold = crate::Renderer::new().load_html(&source, viewport);
                        for doc in [&warm, &cold] {
                            for id in ["t", "r", "a", "b"] {
                                close(element(doc, id).layout.border_rect.h, expected);
                            }
                            let cell = element(doc, "a");
                            close(cell.layout.content_rect.h, expected - 24.0);
                            let line = cell.layout.line_cache.first().unwrap();
                            close(line.height, 20.0);
                            assert!(line.y >= cell.layout.content_rect.y - 0.02);
                            assert!(
                                line.y + line.height <= cell.layout.content_rect.bottom() + 0.02
                            );
                            assert!(cell.layout.last_table_cell_measurement);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_rowmin_uses_block_content_and_excludes_positioned_overflow() {
    for collapse in ["separate", "collapse"] {
        for content in [
            "<div id=flow style='height:30px'></div>",
            "<div id=flow style='height:30px'></div><div style='position:absolute;height:200px'></div>",
        ] {
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0;border-collapse:{collapse}}}td{{padding:0}}#a{{height:32px;min-height:32px;box-sizing:border-box;padding:10px;border:2px solid;position:relative}}</style><table id=t><tr><td id=a>{content}</td><td></td></tr></table>"
            );
            let mut renderer = crate::Renderer::new();
            let mut doc = renderer.load_html(&source, 800.0);
            for viewport in [800.0, 500.0, 800.0] {
                renderer
                    .layout_engine()
                    .layout_no_cascade(&mut doc, viewport);
                let cell = element(&doc, "a");
                let edges = cell.layout.resolved_pad_top
                    + cell.layout.resolved_pad_bottom
                    + cell.layout.resolved_border_top
                    + cell.layout.resolved_border_bottom;
                close(cell.layout.border_rect.h, 30.0 + edges);
                close(cell.layout.content_rect.h, 30.0);
                close(element(&doc, "flow").layout.border_rect.h, 30.0);
                assert_eq!(cell.style.box_.height, CssLength::Px(32.0));
            }
        }
    }
}

#[test]
fn table_span_conformance_rowmin_retains_rowspan_requests_and_descendant_heights() {
    for sizing in ["content-box", "border-box"] {
        let expected = if sizing == "content-box" { 104.0 } else { 80.0 };
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0}}#a{{height:80px;box-sizing:{sizing};padding:10px;border:2px solid;vertical-align:top}}</style><table id=t><tr id=r1><td id=a rowspan=2><div id=flow style='height:30px'></div></td><td></td></tr><tr id=r2><td></td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&source, 800.0);
        for viewport in [800.0, 500.0, 800.0] {
            renderer
                .layout_engine()
                .layout_no_cascade(&mut doc, viewport);
            close(element(&doc, "a").layout.border_rect.h, expected);
            close(element(&doc, "t").layout.border_rect.h, expected);
            close(
                element(&doc, "r1").layout.border_rect.h + element(&doc, "r2").layout.border_rect.h,
                expected,
            );
            close(element(&doc, "flow").layout.border_rect.h, 30.0);
            assert!(!element(&doc, "flow").layout.last_table_cell_measurement);
            assert_eq!(element(&doc, "a").style.box_.height, CssLength::Px(80.0));
        }
    }
}

#[test]
fn table_span_conformance_rowmin_reuses_single_cell_layout_without_intrinsic_queries() {
    let run = |height| {
        let source = format!(
            "<!doctype html><style>table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0;font:16px/20px sans-serif}}#a{{width:80px;height:{height};box-sizing:border-box;padding:10px;border:2px solid}}</style><table id=t><tr><td id=a>A</td><td>B</td></tr></table>"
        );
        let mut doc = crate::parse_html(&source);
        let mut engine = LayoutEngine::new();
        doc.update_computed_style(&mut engine);
        let id = doc.get_element_by_id("t").unwrap();
        let table = doc.get_box_by_id_mut(id).unwrap();
        let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
        engine.layout_calls.set(0);
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
        layout_table(
            &engine,
            table,
            &rb,
            &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0),
        );
        (
            engine.layout_calls.get(),
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
        )
    };
    let work = run("auto");
    assert_eq!(work, (2, 0, 0), "one layout per originating cell");
    assert_eq!(run("32px"), work);
    assert_eq!(run("80px"), work);
}

fn first_line_baseline(doc: &Document, id: &str) -> f32 {
    let line = element(doc, id).layout.line_cache.first().unwrap();
    line.y + line.ascent
}

#[test]
fn table_span_conformance_baseline_padding_ascent_descent_and_export_cold_warm() {
    for collapse in ["separate", "collapse"] {
        for direction in ["ltr", "rtl"] {
            let source = format!(
                "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0;border-collapse:{collapse};direction:{direction}}}td{{padding:0;border:2px solid;font:16px/20px sans-serif;vertical-align:baseline}}#a{{padding-top:20px}}#b{{padding-bottom:20px}}</style><table id=t><tr id=r><td id=a>A</td><td id=b>A</td></tr></table>"
            );
            let mut renderer = crate::Renderer::new();
            let mut warm = renderer.load_html(&source, 800.0);
            for viewport in [800.0, 400.0, 800.0] {
                renderer
                    .layout_engine()
                    .layout_no_cascade(&mut warm, viewport);
                let cold = crate::Renderer::new().load_html(&source, viewport);
                for doc in [&warm, &cold] {
                    let baseline = first_line_baseline(doc, "a");
                    close(first_line_baseline(doc, "b"), baseline);
                    close(
                        element(doc, "r").layout.border_rect.h,
                        if collapse == "collapse" { 62.0 } else { 64.0 },
                    );
                    for id in ["a", "b", "r", "t"] {
                        close(element(doc, id).layout.baseline, baseline);
                    }
                }
                for id in ["t", "r", "a", "b"] {
                    assert_eq!(
                        element(&warm, id).layout.border_rect,
                        element(&cold, id).layout.border_rect
                    );
                    close(
                        element(&warm, id).layout.baseline,
                        element(&cold, id).layout.baseline,
                    );
                }
            }
        }
    }
}

#[test]
fn table_span_conformance_baseline_first_line_nested_block_and_table() {
    for (content, first, natural_height) in [
        ("A<br>A", "a", 40.0),
        (
            "<div><p id=first style='margin:0'>A<br>A</p><div style='height:10px'></div></div>",
            "first",
            50.0,
        ),
        ("<span><div id=first>A</div>A</span>", "first", 40.0),
        (
            "<table id=nested style='width:80px'><tbody><tr id=nestedrow><td id=first>A</td></tr><tr><td>A</td></tr></tbody></table>",
            "first",
            40.0,
        ),
    ] {
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0;font:16px/20px sans-serif;vertical-align:baseline}}#b{{padding-top:15px}}</style><table id=t><tr id=r><td id=a>{content}</td><td id=b>A</td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&source, 800.0);
        for viewport in [800.0, 400.0, 800.0] {
            renderer
                .layout_engine()
                .layout_no_cascade(&mut doc, viewport);
            let baseline = first_line_baseline(&doc, first);
            close(first_line_baseline(&doc, "b"), baseline);
            close(element(&doc, "a").layout.baseline, baseline);
            close(element(&doc, "t").layout.baseline, baseline);
            close(
                element(&doc, "r").layout.border_rect.h,
                natural_height + 15.0,
            );
            if first != "a" {
                let first_box = element(&doc, first);
                if first_box.layout.line_cache.len() > 1 {
                    let last = first_box.layout.line_cache.last().unwrap();
                    close(last.y + last.ascent - baseline, 20.0);
                }
            }
            if content.contains("nestedrow") {
                close(element(&doc, "nested").layout.baseline, baseline);
                close(element(&doc, "nestedrow").layout.baseline, baseline);
            }
        }
    }
}

#[test]
fn table_span_conformance_baseline_rowspan_aligns_first_row_without_clipping_span() {
    let source = "<!doctype html><style>body{margin:0}table{width:300px;table-layout:fixed;border-spacing:0}td{padding:0;font:16px/20px sans-serif;vertical-align:baseline}#a{padding-bottom:20px}#b{padding-top:20px}</style><table id=t><tr id=r1><td id=a rowspan=2>A</td><td id=b>A</td></tr><tr id=r2><td>A</td></tr></table>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(source, 800.0);
    for viewport in [800.0, 400.0, 800.0] {
        renderer
            .layout_engine()
            .layout_no_cascade(&mut doc, viewport);
        let baseline = first_line_baseline(&doc, "a");
        close(first_line_baseline(&doc, "b"), baseline);
        close(element(&doc, "r1").layout.baseline, baseline);
        close(element(&doc, "t").layout.baseline, baseline);
        close(element(&doc, "r1").layout.border_rect.h, 40.0);
        close(element(&doc, "r2").layout.border_rect.h, 20.0);
        close(element(&doc, "a").layout.border_rect.h, 60.0);
    }
}

#[test]
fn table_span_conformance_baseline_preserves_top_middle_bottom_and_fallback() {
    for (align, offset) in [("top", 0.0), ("middle", 30.0), ("bottom", 60.0)] {
        let source = format!(
            "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0}}tr{{height:100px}}td{{padding:0;font:16px/20px sans-serif;vertical-align:{align}}}#a{{padding-top:20px}}#b{{padding-bottom:20px}}</style><table id=t><tr id=r><td id=a>A</td><td id=b>A</td></tr></table>"
        );
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&source, 800.0);
        for viewport in [800.0, 400.0, 800.0] {
            renderer
                .layout_engine()
                .layout_no_cascade(&mut doc, viewport);
            let a = element(&doc, "a");
            let b = element(&doc, "b");
            close(
                a.layout.line_cache[0].y - a.layout.border_rect.y,
                20.0 + offset,
            );
            close(b.layout.line_cache[0].y - b.layout.border_rect.y, offset);
            close(element(&doc, "r").layout.border_rect.h, 100.0);
            close(
                element(&doc, "r").layout.baseline,
                a.layout.content_rect.bottom(),
            );
            close(
                element(&doc, "t").layout.baseline,
                element(&doc, "r").layout.baseline,
            );
        }
    }
    for align in ["baseline", "sub", "super", "text-top", "text-bottom", "5px"] {
        let source = format!(
            "<!doctype html><style>table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0;font:16px/20px sans-serif;vertical-align:{align}}}#a{{padding-top:20px}}#b{{padding-bottom:20px}}</style><table><tr id=r><td id=a>A</td><td id=b>A</td></tr></table>"
        );
        let doc = crate::Renderer::new().load_html(&source, 800.0);
        close(
            first_line_baseline(&doc, "a"),
            first_line_baseline(&doc, "b"),
        );
        close(element(&doc, "r").layout.border_rect.h, 60.0);
    }
}

#[test]
fn table_span_conformance_baseline_alignment_does_not_relayout_or_query_intrinsics() {
    let run = |align| {
        let source = format!(
            "<!doctype html><style>table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0;font:16px/20px sans-serif;vertical-align:{align}}}#a{{padding-top:20px}}#b{{padding-bottom:20px}}</style><table id=t><tr><td id=a>A</td><td id=b>A</td></tr></table>"
        );
        let mut doc = crate::parse_html(&source);
        let mut engine = LayoutEngine::new();
        doc.update_computed_style(&mut engine);
        let id = doc.get_element_by_id("t").unwrap();
        let table = doc.get_box_by_id_mut(id).unwrap();
        let rb = engine.res_box_for_node(table, 16.0, 800.0, 16.0);
        engine.layout_calls.set(0);
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
        super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
        layout_table(
            &engine,
            table,
            &rb,
            &Constraints::new(800.0, 0.0, 0.0, 16.0, 16.0),
        );
        (
            engine.layout_calls.get(),
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::MAX_CONTENT_EVALUATIONS.with(|count| count.get()),
        )
    };
    assert_eq!(run("baseline"), (2, 0, 0));
    assert_eq!(run("baseline"), run("top"));
}

#[test]
fn table_span_conformance_baseline_below_cell_border_keeps_signed_descent() {
    // Tables 3 explicitly permits a baseline below the cell's bottom border.
    let source = "<!doctype html><style>body{margin:0}table{width:300px;table-layout:fixed;border-spacing:0}td{padding:0;vertical-align:baseline;font:16px/20px sans-serif}#clip{height:0;overflow:hidden}</style><table id=t><tr id=r><td id=a><div id=clip>A</div></td></tr></table>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(source, 800.0);
    for viewport in [800.0, 400.0, 800.0] {
        renderer
            .layout_engine()
            .layout_no_cascade(&mut doc, viewport);
        close(element(&doc, "a").layout.border_rect.h, 0.0);
        close(element(&doc, "r").layout.border_rect.h, 0.0);
        close(element(&doc, "t").layout.border_rect.h, 0.0);
        let baseline = first_line_baseline(&doc, "clip");
        assert!(baseline > element(&doc, "a").layout.border_rect.bottom());
        close(element(&doc, "r").layout.baseline, baseline);
        close(element(&doc, "t").layout.baseline, baseline);
    }
}

#[test]
fn table_span_conformance_baseline_prefix_uses_source_order_not_visual_y() {
    let mut cell = WebCore::new("td");
    std::sync::Arc::make_mut(&mut cell.style).box_.display = Display::TableCell;
    cell.layout.line_cache.push(crate::types::LayoutLine {
        y: 100.0,
        ascent: 8.0,
        height: 10.0,
        ..Default::default()
    });
    let mut before = WebCore::new("#text");
    before.text = "Before".into();
    let mut block = WebCore::new("div");
    let style = std::sync::Arc::make_mut(&mut block.style);
    style.box_.display = Display::Block;
    style.box_.position = Position::Relative;
    block.layout.line_cache.push(crate::types::LayoutLine {
        y: 0.0,
        ascent: 8.0,
        height: 10.0,
        ..Default::default()
    });
    cell.children = vec![before, block];
    close(first_table_cell_baseline(&cell).unwrap(), 108.0);
    cell.children.swap(0, 1);
    cell.children[0].layout.line_cache[0].y = 200.0;
    close(first_table_cell_baseline(&cell).unwrap(), 208.0);
    let mut wrapper = WebCore::new("span");
    std::sync::Arc::make_mut(&mut wrapper.style).box_.display = Display::Inline;
    wrapper.children = std::mem::take(&mut cell.children);
    cell.children.push(wrapper);
    close(first_table_cell_baseline(&cell).unwrap(), 208.0);
}

#[test]
fn table_span_conformance_baseline_relative_blocks_do_not_reorder_first_flow_line() {
    for wrapped in [false, true] {
        for leading in [false, true] {
            for top in [-100, 100] {
                let block =
                    format!("<div id=block style='position:relative;top:{top}px'>Later</div>");
                let content = if leading {
                    format!("{block}After")
                } else {
                    format!("Before{block}")
                };
                let content = if wrapped {
                    format!("<span>{content}</span>")
                } else {
                    content
                };
                let source = format!(
                    "<!doctype html><style>body{{margin:0}}table{{width:300px;table-layout:fixed;border-spacing:0}}td{{padding:0;font:16px/20px sans-serif;vertical-align:baseline}}</style><table id=t><tr id=r><td id=a>{content}</td><td id=b>Peer</td></tr></table>"
                );
                let mut renderer = crate::Renderer::new();
                let mut warm = renderer.load_html(&source, 800.0);
                for viewport in [800.0, 400.0, 800.0] {
                    renderer
                        .layout_engine()
                        .layout_no_cascade(&mut warm, viewport);
                    let cold = crate::Renderer::new().load_html(&source, viewport);
                    for doc in [&warm, &cold] {
                        let baseline = element(doc, "a").layout.baseline;
                        close(first_line_baseline(doc, "b"), baseline);
                        close(element(doc, "r").layout.baseline, baseline);
                        close(element(doc, "t").layout.baseline, baseline);
                        if leading {
                            close(first_line_baseline(doc, "block"), baseline);
                        } else {
                            close(element(doc, "r").layout.border_rect.h, 40.0);
                            close(
                                element(doc, "b").layout.line_cache[0].y,
                                element(doc, "r").layout.border_rect.y,
                            );
                            assert!((first_line_baseline(doc, "block") - baseline).abs() > 20.0);
                        }
                    }
                }
            }
        }
    }
}
