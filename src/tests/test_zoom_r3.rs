//! zoom r3 (2026-11-20): the last non-SVG leftovers of row 100 (CSS `zoom`,
//! css-viewport-1 §5): the `lh` basis, container queries in unzoomed pixels,
//! highlights handed down across a zoom boundary, physical axes of a vertical
//! inline-size container, `border-image-width: auto` over an SVG and
//! `Element.currentCSSZoom`.
use crate::tests::harness::parse_and_layout;
use crate::types::CssLength;

fn id(doc: &crate::Document, name: &str) -> u32 { doc.get_element_by_id(name).unwrap() }

fn stored_font(doc: &crate::Document, name: &str) -> CssLength {
    doc.get_computed_style(id(doc, name)).unwrap().font.font_size.clone()
}

/// WPT `zoom/line-height-computed`: `lh` in `font-size`/`line-height` takes
/// the parent's line height in unzoomed pixels and the element's own zoom
/// once; `rlh` takes the root's, whatever the root's zoom.
#[test]
fn lh_basis_is_the_unzoomed_parent_line_height() {
    for parent in ["line-height: 20px", "font-size: 100px; line-height: 20%"] {
        let mut doc = parse_and_layout(&format!("<div style='{parent}'><div id=t1 style='font-size: 1lh; line-height: 1lh'>\
            </div></div><div style='{parent}; zoom: 2'><div id=t2 style='font-size: 1lh; line-height: 1lh'></div></div>"),
            800.0);
        for name in ["t1", "t2"] {
            let element = id(&doc, name);
            assert_eq!(doc.computed_style_property(element, "font-size"), "20px", "{parent}: {name}");
            assert_eq!(doc.computed_style_property(element, "line-height"), "20px", "{parent}: {name}");
        }
        // Non-vacuity: the zoomed one stores 2x (zoomed once, not twice).
        assert_eq!(stored_font(&doc, "t1"), CssLength::Px(20.0), "{parent}");
        assert_eq!(stored_font(&doc, "t2"), CssLength::Px(40.0), "{parent}");
    }
    for root in ["line-height: 20px", "font-size: 100px; line-height: 20%"] {
        for zoom in ["", "; zoom: 2"] {
            let mut doc = parse_and_layout(&format!("<html style='{root}{zoom}'><body>\
                <div id=t style='font-size: 1rlh; line-height: 1rlh'></div>"), 800.0);
            let element = id(&doc, "t");
            assert_eq!(doc.computed_style_property(element, "font-size"), "20px", "{root}{zoom}");
            assert_eq!(doc.computed_style_property(element, "line-height"), "20px", "{root}{zoom}");
        }
    }
}

/// css-viewport-1 §5 with css-conditional-5: container queries compare
/// unzoomed CSS pixels, so `rem` is the root's unzoomed font and a `style()`
/// value matches the container's computed (unzoomed) value.
#[test]
fn container_queries_resolve_rem_and_style_values_unzoomed() {
    // The root font is 16px (32px stored under the root's zoom); the
    // container is 200px wide. 11rem = 176px < 200px: it matches only if
    // rem is unzoomed (352px would not).
    let mut doc = parse_and_layout("<html style='zoom: 2'><body style='margin: 0'><style>\
        #c { container-type: inline-size; width: 200px; font-size: 10px; padding-left: 20px; --x: 1 }\
        @container (width > 11rem) { #r { --rem: yes } }\
        @container style(padding-left: 20px) { #s { --px: yes } }\
        @container style(padding-left: 2em) { #s { --em: yes } }\
        @container style(padding-left: 40px) { #s { --zoomed: yes } }\
        </style><div id=c><div id=r></div><div id=s></div></div>", 800.0);
    assert_eq!(doc.computed_style_property(id(&doc, "r"), "--rem").trim(), "yes");
    let s = id(&doc, "s");
    assert_eq!(doc.computed_style_property(s, "--px").trim(), "yes");
    assert_eq!(doc.computed_style_property(s, "--em").trim(), "yes");
    // Non-vacuity: the stored (zoomed) 40px is not what the query sees.
    assert_eq!(doc.computed_style_property(s, "--zoomed").trim(), "");
    assert_eq!(doc.get_computed_style(id(&doc, "c")).unwrap().spacing.padding_left, CssLength::Px(40.0));
}

fn highlight(doc: &crate::Document, name: &str) -> std::sync::Arc<crate::types::ComputedStyle> {
    let style = doc.get_computed_style(id(doc, name)).unwrap();
    let lookup = crate::css::cascade::highlight::lookup("h").unwrap();
    style.rare().highlight_styles.as_ref().and_then(|list|
        list.iter().find(|(known, _)| *known == lookup).map(|(_, style)| style.clone())).expect(name)
}

/// css-pseudo-4 §3.5: a child without highlight rules takes its parent's
/// highlight whole. Across a zoom boundary its lengths move to the child's
/// zoom (paint) and still read back unzoomed; without one the parent's style
/// is shared as it is.
#[test]
fn highlight_taken_across_a_zoom_boundary_takes_the_childs_zoom() {
    let doc = parse_and_layout("<style>#a::highlight(h){text-decoration:underline 3px;text-shadow:2px 4px red}</style>\
        <div id=a><div id=z style='zoom:2'><p id=p>text</p></div><p id=q>plain</p></div>", 800.0);
    let parent = highlight(&doc, "a");
    assert_eq!(parent.text_shadow[0].offset_y, 4.0);
    for name in ["z", "p"] {
        let zoomed = highlight(&doc, name);
        assert_eq!(crate::css::zoom::effective(&zoomed), 2.0, "{name}");
        assert_eq!(zoomed.text_shadow[0].offset_y, 8.0, "{name}");
        assert_eq!(zoomed.box_.text_decoration_thickness, CssLength::Px(6.0), "{name}");
        assert_eq!(doc.computed_style_pseudo_property_current(id(&doc, name), "::highlight(h)",
            "text-decoration-thickness"), "3px", "{name}");
    }
    // Below the boundary the zoomed style is shared again, and no zoom
    // boundary shares the parent's.
    assert!(std::sync::Arc::ptr_eq(&highlight(&doc, "z"), &highlight(&doc, "p")));
    assert!(std::sync::Arc::ptr_eq(&parent, &highlight(&doc, "q")));
}

/// css-conditional-5 §container-type: an `inline-size` container contains
/// only its inline axis, the physical height in a vertical writing mode, so
/// `width` queries skip it for an outer `size` container and `height`
/// queries select it. The horizontal control selects the other way round.
#[test]
fn vertical_inline_size_container_answers_height_not_width() {
    for (mode, width_hit, height_hit) in [("vertical-lr", "yes", "yes"), ("horizontal-tb", "", "")] {
        let mut doc = parse_and_layout(&format!("<style>\
            #outer {{ container-type: size; width: 300px; height: 300px }}\
            #v {{ container-type: inline-size; writing-mode: {mode}; width: 100px; height: 200px }}\
            @container (width > 250px) {{ #t {{ --w: yes }} }}\
            @container (height < 250px) {{ #t {{ --h: yes }} }}\
            @container (min-height: 150px) and (max-height: 250px) {{ #t {{ --legacy: yes }} }}\
            </style><div id=outer><div id=v><div id=t></div></div></div>"), 800.0);
        let t = id(&doc, "t");
        assert_eq!(doc.computed_style_property(t, "--w").trim(), width_hit, "{mode} width");
        assert_eq!(doc.computed_style_property(t, "--h").trim(), height_hit, "{mode} height");
        assert_eq!(doc.computed_style_property(t, "--legacy").trim(), height_hit, "{mode} legacy");
    }
}

/// `border-image-width: auto` over an SVG with natural dimensions: the slice
/// numbers are its unzoomed pixels and the natural size follows the one
/// natural-size rule, so `auto` widths are the slices times the zoom.
#[test]
fn border_image_auto_width_over_svg_is_zoomed() {
    use crate::renderer::display_list::PaintCmd;
    let widths = |zoom: &str| {
        let html = format!("<body style='margin:0'><div style=\"zoom:{zoom};width:20px;height:20px;border:3px solid;\
            border-image:url('data:image/svg+xml,%3Csvg%20width=%2220%22%20height=%2220%22%20xmlns=%22http://www.w3.org/2000/svg%22%3E%3Crect%20width=%2220%22%20height=%2220%22%20fill=%22red%22/%3E%3C/svg%3E') 10 / auto\"></div></body>");
        let mut frame = crate::frame::EngineFrame::new(crate::html::parse_html(&html), 800.0, 600.0);
        frame.update_frame();
        for _ in 0..1000 {
            let idle = frame.doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
            if !frame.update_frame() && idle { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let list = crate::renderer::display_list_builder::build_display_list_full(&frame.doc.root, 800.0, 600.0,
            0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "");
        list.commands.iter().find_map(|command| match command {
            PaintCmd::BorderImage { widths, rect, .. } => Some((*widths, rect.w)),
            _ => None,
        }).expect("border image")
    };
    assert_eq!(widths("1"), ([10.0; 4], 26.0));
    assert_eq!(widths("2"), ([20.0; 4], 52.0));
}

/// CSSOM View `Element.currentCSSZoom` (WPT `cssom-view/Element-currentCSSZoom`):
/// the effective zoom, 1 for an element that is not rendered, and it follows
/// style changes.
#[test]
fn current_css_zoom_is_the_effective_zoom_of_rendered_elements() {
    let mut doc = parse_and_layout("<div id=unzoomed><div id=unzoomedChild></div></div>\
        <div style='zoom: 2' id=outer><div style='zoom: 2' id=inner><div id=renderedChild></div>\
        <div style='display: none' id=nonRenderedChild></div><div style='display: contents' id=contents>\
        <span id=inContents></span></div></div></div>", 800.0);
    for (name, zoom) in [("unzoomed", 1.0), ("outer", 2.0), ("inner", 4.0), ("renderedChild", 4.0),
        ("nonRenderedChild", 1.0), ("contents", 1.0), ("inContents", 4.0)] {
        assert_eq!(doc.current_css_zoom(id(&doc, name)), zoom, "{name}");
    }
    let detached = doc.create_element("div");
    assert_eq!(doc.current_css_zoom(detached), 1.0);
    let unzoomed = id(&doc, "unzoomed");
    doc.set_style_property(unzoomed, "zoom", "2");
    crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(doc.current_css_zoom(unzoomed), 2.0);
    assert_eq!(doc.current_css_zoom(id(&doc, "unzoomedChild")), 2.0);
}

/// `::selection` handed down whole moves to the child's zoom like a custom
/// highlight; without a zoom boundary the parent's style is shared.
#[test]
fn selection_taken_across_a_zoom_boundary_takes_the_childs_zoom() {
    let doc = parse_and_layout("<style>#a::selection{text-shadow:2px 4px red}</style>\
        <div id=a><div id=z style='zoom:2'><p id=p>text</p></div><p id=q>plain</p></div>", 800.0);
    let selection = |name: &str| doc.get_computed_style(id(&doc, name)).unwrap().selection_style.clone().expect(name);
    assert_eq!(selection("a").text_shadow[0].offset_y, 4.0);
    for name in ["z", "p"] {
        assert_eq!(crate::css::zoom::effective(&selection(name)), 2.0, "{name}");
        assert_eq!(selection(name).text_shadow[0].offset_y, 8.0, "{name}");
    }
    assert!(std::sync::Arc::ptr_eq(&selection("a"), &selection("q")));
}
