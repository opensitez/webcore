use crate::{html::parse_html, layout::LayoutEngine, types::Document};

fn rect(doc: &Document, id: &str) -> crate::types::Rect {
    let id = doc.get_element_by_id(id).unwrap();
    doc.get_box_by_id(id).unwrap().layout.border_rect
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.1, "{actual} != {expected}");
}

fn wrap(mut html: String, depth: usize) -> String {
    for _ in 0..depth {
        html = format!("<span>\n{html}\n</span>");
    }
    html
}

#[test]
fn nested_block_flow_does_not_insert_an_inline_strut_between_block_images() {
    for line_height in [25, 57, 83] {
        for first_depth in 1..=3 {
            for second_depth in 1..=3 {
                let first = wrap("<img id=preview>".into(), first_depth);
                let second = wrap("<img id=logo>".into(), second_depth);
                let mut doc = parse_html(&format!(
                    "<style>body{{margin:20px}}#heading{{margin:0;width:300px;height:34px;\
                     font-size:20px;line-height:{line_height}px}}img{{display:block}}\
                     #preview{{width:3px;height:3px}}#logo{{width:120px;height:31px}}\
                     #caption{{margin:0;line-height:25px}}</style>\
                     <h3 id=heading>\n{first}\n{second}\n</h3><p id=caption>Following text</p>"
                ));
                let mut engine = LayoutEngine::new();
                engine.layout(&mut doc, 640.0);
                let ids = ["heading", "preview", "logo", "caption"]
                    .map(|id| doc.get_element_by_id(id).unwrap());
                for _ in 0..3 {
                    let heading = rect(&doc, "heading");
                    let preview = rect(&doc, "preview");
                    let logo = rect(&doc, "logo");
                    assert!((preview.y - heading.y).abs() < 0.1,
                        "line_height={line_height}, depths={first_depth}/{second_depth}: heading={heading:?}, preview={preview:?}, logo={logo:?}");
                    close(logo.y, preview.bottom());
                    close(logo.bottom(), heading.bottom());
                    close(rect(&doc, "caption").y, heading.bottom());
                    assert_eq!(ids, ["heading", "preview", "logo", "caption"]
                        .map(|id| doc.get_element_by_id(id).unwrap()));
                    engine.layout_no_cascade(&mut doc, 640.0);
                }
            }
        }
    }
}

#[test]
fn nested_block_flow_keeps_relative_offsets_out_of_the_flow_cursor() {
    let mut doc = parse_html(
        "<style>body{margin:0}#host{width:300px;line-height:57px}\
         #shifted{position:relative;top:7px}img{display:block;width:120px;height:31px}\
         #preview{width:3px;height:3px}</style>\
         <div id=host><span id=shifted><img id=preview></span>\
         <span><span><img id=logo></span></span></div>"
    );
    LayoutEngine::new().layout(&mut doc, 640.0);
    close(rect(&doc, "preview").y, rect(&doc, "host").y + 7.0);
    close(rect(&doc, "logo").y, rect(&doc, "host").y + 3.0);
    close(rect(&doc, "host").h, 34.0);
}

#[test]
fn nested_block_flow_preserves_real_text_lines_before_and_after_blocks() {
    let render = |block: &str| {
        let mut doc = parse_html(&format!(
            "<style>body{{margin:0}}#host{{width:300px;font-size:20px;line-height:30px}}\
             #block{{height:17px}}</style><div id=host>Before{block}After</div>"
        ));
        LayoutEngine::new().layout(&mut doc, 640.0);
        doc
    };
    let reference = render("<div id=block></div>");
    let actual = render("<span><span><div id=block></div></span></span>");
    close(rect(&actual, "block").y, rect(&reference, "block").y);
    close(rect(&actual, "host").h, rect(&reference, "host").h);
}

#[test]
fn nested_block_flow_streams_picture_wrappers_before_eof_and_recascades() {
    let mut frame = crate::frame::EngineFrame::empty(640.0, 240.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(
        b"<!doctype html><style>body{margin:0}#heading{margin:0;width:300px;\
          height:34px;font-size:20px;line-height:57px}img{display:block}\
          #preview{width:3px;height:3px}#logo{width:120px;height:31px}\
          #caption{margin:0;line-height:25px}</style><body><h3 id=heading>\
          <picture><img id=preview></picture>"
    );
    frame.update_frame();
    let preview_id = frame.doc.get_element_by_id("preview").unwrap();
    close(rect(&frame.doc, "preview").y, rect(&frame.doc, "heading").y);
    frame.feed_html_chunk(
        b"<noscript><picture><img id=logo></picture></noscript></h3>\
          <p id=caption>Following text</p>"
    );
    frame.update_frame();
    assert_eq!(frame.doc.get_element_by_id("preview"), Some(preview_id));
    close(rect(&frame.doc, "logo").y, rect(&frame.doc, "preview").bottom());
    close(rect(&frame.doc, "caption").y, rect(&frame.doc, "heading").bottom());
    let heading_id = frame.doc.get_element_by_id("heading").unwrap();
    frame.doc.set_attribute(heading_id, "style", "line-height:83px;color:green");
    frame.update_frame();
    close(rect(&frame.doc, "logo").y, rect(&frame.doc, "preview").bottom());
    frame.finish_loading();
    frame.update_frame();
    assert_eq!(frame.doc.get_element_by_id("preview"), Some(preview_id));
    close(rect(&frame.doc, "logo").bottom(), rect(&frame.doc, "heading").bottom());
}

#[test]
fn nested_block_flow_paragraph_wraps_the_same_as_a_direct_block_beside_a_float() {
    let render = |wrapped: bool| {
        let paragraph = "<p id=title>Report on monetary policy for the current year</p>";
        let paragraph = if wrapped { format!("<a>{paragraph}</a>") }
            else { paragraph.to_string() };
        let mut doc = parse_html(&format!(
            "<style>body{{margin:0}}#list{{width:300px}}li{{list-style:none}}\
             p{{margin:0;font-size:16px;line-height:20px}}\
             img{{float:left;width:90px;height:120px;margin-right:10px}}</style>\
             <ul id=list><li><div><a>\n<img id=cover>\n</a>\n{paragraph}</div></li></ul>"
        ));
        LayoutEngine::new().layout(&mut doc, 500.0);
        doc
    };
    let reference = render(false);
    let actual = render(true);
    assert_eq!(rect(&actual, "cover"), rect(&reference, "cover"));
    assert_eq!(rect(&actual, "title"), rect(&reference, "title"));
    let lines = |doc: &Document| {
        doc.get_box_by_id(doc.get_element_by_id("title").unwrap()).unwrap()
            .layout.line_cache.iter().map(|line|
                (line.x, line.y, line.width, line.height, line.text_length))
            .collect::<Vec<_>>()
    };
    let actual_lines = lines(&actual);
    assert_eq!(actual_lines, lines(&reference));
    assert!(actual_lines.len() > 1);
    let cover = actual.get_box_by_id(actual.get_element_by_id("cover").unwrap()).unwrap();
    assert!(actual_lines[0].0 >= cover.layout.margin_rect.right() - 0.1,
        "text lines {actual_lines:?} overlap float {:?}", cover.layout.margin_rect);
}

#[test]
fn a_collapsing_margin_moves_only_the_static_axes_of_an_absolute_box() {
    // Chrome 154: the margin collapsing through <section> and <body> moves the
    // flow, not the initial containing block the inset axes resolve against.
    let mut doc = parse_html("<style>*{margin:0}p{line-height:18px}i{position:absolute;width:20px;height:20px}</style>
        <section><i id=a style='top:10px;left:10px'></i><i id=b style='left:40px'></i>
        <i id=c style='top:10px'></i><p style='margin-top:150px'>x</p></section>
        <div style='position:relative'><i id=d style='top:10px;left:70px'></i>
        <p style='margin-top:50px'>x</p></div>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    for (id, x, y) in [("a", 10.0, 10.0), ("b", 40.0, 150.0), ("c", 0.0, 10.0), ("d", 70.0, 228.0)] {
        let rect = rect(&doc, id);
        assert!((rect.x - x).abs() < 0.1 && (rect.y - y).abs() < 0.1, "{id}: {rect:?}");
    }
}
