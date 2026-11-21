use crate::dom::attrs::AttrMap;
use crate::html::{self, DomMutation, StreamingParser};
use crate::types::{Color, WebCore};
use std::collections::BTreeMap;

const SOURCE: &str = concat!(
    "<!doctype html><html class=first><head><noscript> \n",
    "<html class=ignored lang=en><style id=sheet>.late{color:red}</style>",
    "<meta id=meta name=example content=yes><!--kept--><link id=css rel=stylesheet href=theme.css>",
    "<base href='/first/'><base href='/ignored/'>",
    "<img id=one src=one.png width=1 height=1><img id=two src=two.png width=1 height=1>",
    "</noscript></head><body class=late style='color:blue' data-first=yes>",
    "<body class=ignored style='color:red' data-second=yes><html class=ignored data-extra=yes>",
    "<main id=after>Ready</main></body></html>"
);

#[derive(Debug, Default, PartialEq)]
struct Snapshot {
    elements: BTreeMap<Vec<usize>, (String, AttrMap)>,
    root: AttrMap,
    styles: Vec<String>,
    links: Vec<String>,
    images: Vec<String>,
    bases: Vec<String>,
}

fn merge_missing(target: &mut AttrMap, incoming: &AttrMap) {
    for (name, value) in incoming {
        if !target.contains_key(name) { target.insert(name.clone(), value.clone()); }
    }
}

impl Snapshot {
    fn apply(&mut self, mutations: Vec<DomMutation>) {
        for mutation in mutations {
            match mutation {
                DomMutation::InsertElement { path, tag, attributes, .. } => {
                    assert!(self.elements.insert(path, (tag, attributes)).is_none(), "reused element path");
                }
                DomMutation::SetRootAttributes { attributes } => merge_missing(&mut self.root, &attributes),
                DomMutation::MergeBodyAttributes { attributes } => {
                    let (_, body) = self.elements.values_mut().find(|(tag, _)| tag == "body").unwrap();
                    merge_missing(body, &attributes);
                }
                DomMutation::AddStylesheet { css, .. } => self.styles.push(css),
                DomMutation::StylesheetHint { url, .. } => self.links.push(url),
                DomMutation::ResourceHint { kind: html::ResourceKind::Image, url } => self.images.push(url),
                DomMutation::SetBaseUrl { url } => self.bases.push(url),
                _ => {}
            }
        }
    }
}

fn batch_elements(node: &WebCore, path: &mut Vec<usize>, out: &mut BTreeMap<Vec<usize>, (String, AttrMap)>) {
    if !path.is_empty() && !node.tag.starts_with('#') {
        out.insert(path.clone(), (node.tag.clone(), node.attributes.clone()));
    }
    for (index, child) in node.children.iter().enumerate() {
        path.push(index);
        batch_elements(child, path, out);
        path.pop();
    }
}

fn stream(source: &str, split: usize) -> Snapshot {
    let mut parser = StreamingParser::new("https://example.test/start/");
    let mut result = Snapshot::default();
    result.apply(parser.feed_str(&source[..split]));
    result.apply(parser.feed_str(&source[split..]));
    result.apply(parser.finish());
    assert!(parser.finish().is_empty(), "EOF must not duplicate mutations");
    result
}

#[test]
fn head_noscript_every_chunk_split_preserves_batch_paths_attributes_and_resources() {
    let expected = stream(SOURCE, SOURCE.len());
    let document = html::parse_html_with_base(SOURCE, "https://example.test/start/");
    let mut elements = BTreeMap::new();
    batch_elements(&document.root, &mut Vec::new(), &mut elements);
    assert_eq!(expected.elements, elements, "batch/stream element paths and final attributes");
    assert_eq!(expected.root, document.root.attributes);
    assert_eq!(expected.styles, [".late{color:red}"]);
    assert_eq!(expected.links, ["https://example.test/start/theme.css"]);
    assert_eq!(expected.images, ["https://example.test/first/one.png", "https://example.test/first/two.png"]);
    assert_eq!(expected.bases, ["https://example.test/first/"]);
    for split in (0..=SOURCE.len()).filter(|&at| SOURCE.is_char_boundary(at)) {
        assert_eq!(stream(SOURCE, split), expected, "split={split}");
    }
}

#[test]
fn head_noscript_legacy_callback_keeps_raw_source_but_declining_keeps_disabled_semantics() {
    for handled in [false, true] {
        let callbacks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let observed = callbacks.clone();
        let hooks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = hooks.clone();
        let source = "<!doctype html><html><head><noscript><img id=one width=1 height=1></noscript></head><body><main>Ready</main></body></html>";
        let document = html::parse_html_with_scripts(source, "", move |tag, _| opened.borrow_mut().push(tag.to_owned()),
            move |tag, _, raw| { observed.borrow_mut().push((tag.to_owned(), raw.to_owned())); handled });
        assert_eq!(&*callbacks.borrow(), &[("noscript".to_owned(), "<img id=one width=1 height=1>".to_owned())]);
        let body = document.root.children.iter().find(|node| node.tag == "body").unwrap();
        assert_eq!(body.children.iter().filter(|node| node.tag == "img").count(), usize::from(!handled));
        assert_eq!(hooks.borrow().iter().filter(|tag| tag.as_str() == "img").count(), usize::from(!handled));
    }
}

#[test]
fn head_noscript_reprocessing_fires_resource_hooks_once_and_merges_root_body_styles() {
    let hooks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let opened = hooks.clone();
    let document = html::parse_html_with_hooks(SOURCE, "https://example.test/start/", move |tag, attrs| {
        if matches!(tag, "img" | "link" | "style") { opened.borrow_mut().push((tag.to_owned(), attrs.get("id").cloned())); }
    });
    for id in ["one", "two", "css", "sheet"] {
        assert_eq!(hooks.borrow().iter().filter(|(_, value)| value.as_deref() == Some(id)).count(), 1, "hook {id}");
    }
    let body = document.root.children.iter().find(|node| node.tag == "body").unwrap();
    assert_eq!(body.attributes.get("class").map(String::as_str), Some("late"));
    assert_eq!(body.attributes.get("style").map(String::as_str), Some("color:blue"));
    assert_eq!(body.attributes.get("data-second").map(String::as_str), Some("yes"));
    assert_eq!(body.style.text.color, Color::rgb(0, 0, 255));
    assert_eq!(document.root.attributes.get("class").map(String::as_str), Some("first"));
    assert_eq!(document.root.attributes.get("lang").map(String::as_str), Some("en"));
    assert_eq!(document.root.attributes.get("data-extra").map(String::as_str), Some("yes"));
    assert_eq!(document.base_url, "https://example.test/first/");
}

#[test]
fn head_noscript_streaming_publishes_open_text_and_resources_before_eof() {
    let mut parser = StreamingParser::new("https://example.test/");
    parser.feed_str("<html><head><noscript>");
    for _ in 0..128 {
        let mutations = parser.feed_str("   ");
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::AppendText { text, .. } | DomMutation::AppendTextContinuation { text, .. } if text == "   ")));
    }
    for text in ["Visible", " text", " now"] {
        let mutations = parser.feed_str(text);
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::AppendText { text: actual, .. } | DomMutation::AppendTextContinuation { text: actual, .. } if actual == text)));
    }
    let mutations = parser.feed_str("<img src=ready.png>");
    assert!(mutations.iter().any(|mutation| matches!(mutation,
        DomMutation::ResourceHint { kind: html::ResourceKind::Image, url } if url == "https://example.test/ready.png")));
    parser.finish();
    assert!(parser.finish().is_empty());
}

#[test]
fn head_noscript_text_exit_noframes_and_eof_keep_paths_at_every_split() {
    for source in [
        "<!doctype html><html><head><noscript> \nVisible<img id=one></noscript></head><body><main id=after></main>",
        "<!doctype html><html><head><noscript><head><noscript></span><noframes><img src=wrong></noframes><meta id=kept></noscript></head><body><main id=after></main>",
        "<!doctype html><html><head><noscript> \n",
        "<!doctype html><html><head><noscript><style id=sheet>body{color:red}",
        "<!doctype html><html><head><noscript><noframes><img src=wrong>",
        "<!doctype html><html><head><noscript></br><img id=one>",
        "<!doctype html><noscript><img id=one>",
    ] {
        let expected = stream(source, source.len());
        let document = html::parse_html_with_base(source, "https://example.test/start/");
        let mut elements = BTreeMap::new();
        batch_elements(&document.root, &mut Vec::new(), &mut elements);
        assert_eq!(expected.elements, elements, "batch/stream: {source}");
        assert!(expected.images.is_empty(), "only noscript's hidden noframes contains src");
        if source.contains("</br>") {
            assert!(expected.elements.values().any(|(tag, _)| tag == "br"), "end br reprocesses as a real body br");
        }
        for split in (0..=source.len()).filter(|&at| source.is_char_boundary(at)) {
            assert_eq!(stream(source, split), expected, "split={split}: {source}");
        }
    }
}

#[test]
fn head_noscript_reprocessed_tracking_images_form_real_body_line() {
    let mut document = html::parse_html("<!doctype html><html><head><style>body{margin:0;font:17px/25px sans-serif}#after{height:10px}</style><noscript><img width=1 height=1><img width=1 height=1></noscript></head><body><div id=after></div></body></html>");
    crate::layout::LayoutEngine::new().layout(&mut document, 400.0);
    let id = document.get_element_by_id("after").unwrap();
    assert_eq!(document.get_box_by_id(id).unwrap().layout.border_rect.y, 25.0);
}

#[test]
fn head_noscript_frame_consumes_body_attributes_and_live_text_continuations() {
    let mut frame = crate::frame::EngineFrame::empty(400.0, 200.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(b"<!doctype html><html class=first><head><style>.first .late{color:red;background-color:green}</style><noscript> ");
    frame.feed_html_chunk(b" \n");
    frame.feed_html_chunk(b"<html class=ignored lang=en><img width=1 height=1></noscript></head>");
    frame.feed_html_chunk(b"<body class=late style='color:blue'><body class=ignored style='color:red' data-extra=yes><main id=target>Read");
    let id = frame.doc.get_element_by_id("target").unwrap();
    assert_eq!(frame.doc.get_node(id).unwrap().children.last().unwrap().text, "Read");
    frame.feed_html_chunk(b"y");
    let node = frame.doc.get_node(id).unwrap();
    assert_eq!(node.children.len(), 1, "one text node across feeds, not one per chunk");
    assert_eq!(node.children[0].text, "Ready", "text is published without a close tag or EOF");
    frame.feed_html_chunk(b"</main></body></html>");
    frame.finish_loading();
    frame.engine.layout(&mut frame.doc, 400.0);
    let bodies: Vec<_> = frame.doc.root.children.iter().filter(|node| node.tag == "body").collect();
    assert_eq!(bodies.len(), 1);
    let body = bodies[0];
    assert_eq!(body.attributes.get("class").map(String::as_str), Some("late"));
    assert_eq!(body.attributes.get("data-extra").map(String::as_str), Some("yes"));
    assert_eq!(body.style.text.color, Color::rgb(0, 0, 255));
    assert_eq!(body.style.background.background_color, Color::rgb(0, 128, 0));
    assert_eq!(frame.doc.root.attributes.get("class").map(String::as_str), Some("first"));
    assert_eq!(frame.doc.root.attributes.get("lang").map(String::as_str), Some("en"));
}

#[test]
fn head_noscript_default_tokens_are_markup_while_script_remains_raw() {
    let tokens = html::tokenizer::tokenize("<head><noscript><img id=real></noscript><script>'<img id=fake>'</script></head>");
    let images: Vec<_> = tokens.iter().filter_map(|token| match token {
        html::tokenizer::Token::OpenTag { tag, attrs, .. } if tag == "img" => attrs.get("id").map(String::as_str),
        _ => None,
    }).collect();
    assert_eq!(images, ["real"]);
}

#[test]
fn head_noscript_raw_callback_contract_does_not_enable_scripting() {
    let callbacks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = callbacks.clone();
    let source = "<!doctype html><html><head><script>if(a<b){go('<img>')}</script><noscript><img id=real></noscript></head><body></body></html>";
    let document = html::parse_html_with_scripts(source, "", |_, _| {}, move |tag, _, raw| {
        recorded.borrow_mut().push((tag.to_owned(), raw.to_owned()));
        tag == "script"
    });
    assert_eq!(&*callbacks.borrow(), &[
        ("script".to_owned(), "if(a<b){go('<img>')}".to_owned()),
        ("noscript".to_owned(), "<img id=real>".to_owned()),
    ]);
    let body = document.root.children.iter().find(|node| node.tag == "body").unwrap();
    assert_eq!(body.children.iter().filter(|node| node.tag == "img").count(), 1);
    assert_eq!(body.children.iter().find(|node| node.tag == "img").unwrap().attributes.get("id").map(String::as_str), Some("real"));
}

#[test]
fn head_noscript_late_body_preserves_prefix_in_both_document_entry_paths() {
    for explicit_html in [false, true] {
        let source = format!("<!doctype html>{}<head><noscript>Before<img id=one width=1 height=1></noscript></head><body class=late><main id=after>After</main></body>{}",
            if explicit_html { "<html>" } else { "" },
            if explicit_html { "</html>" } else { "" });
        let hooks = std::rc::Rc::new(std::cell::Cell::new(0));
        let observed = hooks.clone();
        let document = html::parse_html_with_hooks(&source, "", move |tag, _| {
            if tag == "img" { observed.set(observed.get() + 1); }
        });
        let body = document.root.children.iter().find(|node| node.tag == "body").unwrap();
        assert_eq!(body.children.iter().map(|node| node.tag.as_str()).collect::<Vec<_>>(),
            ["#text", "img", "main"], "explicit_html={explicit_html}");
        assert_eq!(body.children[0].text, "Before");
        assert_eq!(body.children[1].attributes.get("id").map(String::as_str), Some("one"));
        assert_eq!(body.attributes.get("class").map(String::as_str), Some("late"));
        assert_eq!(hooks.get(), 1, "one hook despite insertion-mode reprocessing");
    }
}

const OWNER_SELECTOR: &str = "#noscript-style-owner";

fn style_owner_source(middle_media: &str, tail_media: &str, closed: bool) -> String {
    format!("<!doctype html><html><head><style>{OWNER_SELECTOR}{{color:rgb(11,22,33)}}</style>\
        <noscript><style id=middle media='{middle_media}'>{OWNER_SELECTOR}{{color:rgb(44,55,66)}}</style></noscript>\
        </head><body><div id=noscript-style-owner>Ink</div><noscript><style id=tail media='{tail_media}'>\
        {OWNER_SELECTOR}{{color:rgb(77,88,99)}}{}", if closed { "</style></noscript></body></html>" } else { "" })
}

fn owner_rule_count(document: &crate::types::Document) -> usize {
    document.stylesheet.rules.iter().filter(|rule| rule.original_selector == OWNER_SELECTOR).count()
}

fn owner_sources(document: &crate::types::Document) -> Vec<(String, String)> {
    document.document_stylesheets.iter().filter_map(|sheet| match sheet {
        crate::types::DocumentStylesheet::Inline { css, media } if css.contains(OWNER_SELECTOR) =>
            Some((css.to_string(), media.clone())),
        _ => None,
    }).collect()
}

fn assert_style_owner_slots(document: &crate::types::Document) {
    assert_eq!(document.document_stylesheets.len(), 3, "one source slot per authored sheet, including inactive media");
    let mut slots: Vec<_> = document.dynamic_style_slots.values().filter_map(|slot| *slot).collect();
    slots.sort_unstable();
    assert_eq!(slots, [1, 2], "retained nodes bind to the original streamed slots");
}

fn finish_owner_publications(frame: &mut crate::frame::EngineFrame) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while frame.doc.has_pending_async_inline_stylesheets() {
        assert!(std::time::Instant::now() < deadline, "inline CSS worker did not complete");
        frame.poll_streamed_stylesheets();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn head_noscript_style_single_owner_real_frame_matches_cold_at_every_split_and_eof() {
    let mut frame = crate::frame::EngineFrame::empty(400.0, 200.0);
    for (middle_media, tail_media, rule_count, expected_color) in [
        ("all", "all", 3, Color::rgb(77, 88, 99)),
        ("(max-width:100px)", "all", 2, Color::rgb(77, 88, 99)),
        ("all", "(max-width:100px)", 2, Color::rgb(44, 55, 66)),
    ] {
        for closed in [false, true] {
            let source = style_owner_source(middle_media, tail_media, closed);
            let mut cold = html::parse_html(&source);
            cold.reevaluate_stylesheet_media(400.0, 200.0);
            frame.engine.layout(&mut cold, 400.0);
            assert_eq!(owner_rule_count(&cold), rule_count);
            let cold_id = cold.get_element_by_id("noscript-style-owner").unwrap();
            assert_eq!(cold.get_node(cold_id).unwrap().style.text.color, expected_color);
            let sources = owner_sources(&cold);
            for split in 0..=source.len() {
                frame.start_streaming("https://example.test/");
                frame.feed_html_chunk(&source.as_bytes()[..split]);
                frame.feed_html_chunk(&source.as_bytes()[split..]);
                frame.finish_loading();
                assert_style_owner_slots(&frame.doc);
                assert_eq!(owner_sources(&frame.doc), sources, "split={split}, closed={closed}");
                assert_eq!(owner_rule_count(&frame.doc), rule_count, "no duplicate rule registration at split={split}");
                frame.engine.layout(&mut frame.doc, 400.0);
                let id = frame.doc.get_element_by_id("noscript-style-owner").unwrap();
                assert_eq!(frame.doc.get_node(id).unwrap().style.text.color, expected_color,
                    "source order/media vs cold, split={split}, closed={closed}");
                assert_style_owner_slots(&frame.doc);
            }
        }
    }
}

#[test]
fn head_noscript_style_single_owner_keeps_worker_publication_and_dynamic_slot_identity() {
    let source = style_owner_source("all", "all", false);
    let mut parser = StreamingParser::new("https://example.test/");
    let mut frame = crate::frame::EngineFrame::new_preparsed_streaming(400.0, 200.0, "https://example.test/");
    for chunk in source.as_bytes().chunks(11) {
        frame.feed_preparsed_mutations(&parser.feed(chunk));
    }
    frame.feed_preparsed_mutations(&parser.finish());
    frame.finish_loading();
    assert_style_owner_slots(&frame.doc);
    assert_eq!(frame.doc.async_inline_stylesheet_slots.len(), 3, "all sheets keep normal worker publication");
    finish_owner_publications(&mut frame);
    assert_eq!(owner_rule_count(&frame.doc), 3);
    frame.engine.layout(&mut frame.doc, 400.0);
    let id = frame.doc.get_element_by_id("noscript-style-owner").unwrap();
    assert_eq!(frame.doc.get_node(id).unwrap().style.text.color, Color::rgb(77, 88, 99));

    let tail = frame.doc.get_element_by_id("tail").unwrap();
    frame.doc.set_text_content(tail, &format!("{OWNER_SELECTOR}{{color:rgb(101,102,103)}}"));
    finish_owner_publications(&mut frame);
    frame.engine.invalidate_cascade();
    frame.engine.layout(&mut frame.doc, 400.0);
    assert_style_owner_slots(&frame.doc);
    assert_eq!(owner_rule_count(&frame.doc), 3, "later DOM updates reuse the same owner slot");
    assert_eq!(frame.doc.get_node(id).unwrap().style.text.color, Color::rgb(101, 102, 103));
}
