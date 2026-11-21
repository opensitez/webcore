//! Highlight inheritance and paired defaults for `::selection`
//! (css-pseudo-4 §3.5, §3.6). Markup follows the WPT
//! `css-pseudo/highlight-cascade/*` tests; those run a selection script the
//! reftest replay cannot run yet, so the selection is made from Rust here.
use crate::Renderer;
use crate::css::cascade::highlight::{UA_SELECTION_BACKGROUND, UA_SELECTION_FOREGROUND};
use crate::types::*;

fn load(html: &str) -> (Renderer, Document) {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(html, 400.0);
    (renderer, doc)
}

/// The `::selection` colour and background of an element.
fn selection(doc: &Document, id: &str) -> Option<(Color, Color)> {
    let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    node.style.selection_style.as_ref().map(|style| (style.text.color, style.background.background_color))
}

const GREEN: Color = Color::rgb(0, 128, 0);
const WHITE: Color = Color::rgb(255, 255, 255);

#[test]
fn unset_on_a_child_selection_inherits_the_parent_selection() {
    // WPT highlight-cascade-001.
    let (_, doc) = load(r#"<style>
        main::selection { background-color: green; color: white; }
        main > span::selection { background-color: unset; color: unset; }
        </style><main id=m><span id=s>quick</span></main>"#);
    assert_eq!(selection(&doc, "m"), Some((WHITE, GREEN)));
    assert_eq!(selection(&doc, "s"), Some((WHITE, GREEN)));
}

#[test]
fn descendants_without_selection_rules_inherit_the_ancestor_selection() {
    let (_, doc) = load(r#"<style>
        div::selection { background-color: green; color: white; }
        #b::selection { color: yellow; }
        </style><div id=d><p id=p><span id=s>a</span><b id=b>b</b></p></div><p id=o>c</p>"#);
    assert_eq!(selection(&doc, "p"), Some((WHITE, GREEN)));
    assert_eq!(selection(&doc, "s"), Some((WHITE, GREEN)));
    // Setting only `color` keeps the inherited background: every highlight
    // property inherits, `background-color` included.
    assert_eq!(selection(&doc, "b"), Some((Color::rgb(255, 255, 0), GREEN)));
    // Outside the subtree the UA default stays (no style).
    assert_eq!(selection(&doc, "o"), None);
}

#[test]
fn a_background_only_selection_keeps_the_text_colour() {
    // WPT highlight-paired-cascade-002 and highlight-currentcolor-root-implicit-default.
    let (_, doc) = load(r#"<style>
        main { color: green; }
        main::selection { background-color: black; }
        </style><main id=m>x</main>"#);
    assert_eq!(selection(&doc, "m"), Some((GREEN, Color::rgb(0, 0, 0))));
}

#[test]
fn a_colour_only_selection_has_no_ua_background() {
    // WPT highlight-paired-cascade-001.
    let (_, doc) = load(r#"<style>main::selection { color: green; }</style><main id=m>x</main>"#);
    assert_eq!(selection(&doc, "m"), Some((GREEN, Color::TRANSPARENT)));
}

#[test]
fn a_selection_without_highlight_colours_keeps_the_ua_pair() {
    // WPT highlight-paired-cascade-003: text-decoration is not a highlight colour.
    let (_, doc) = load(r#"<style>main::selection { text-decoration: underline; }</style>
        <main id=m>x</main>"#);
    assert_eq!(selection(&doc, "m"), Some((UA_SELECTION_FOREGROUND, UA_SELECTION_BACKGROUND)));
}

#[test]
fn highlight_variables_come_from_the_originating_element() {
    // WPT highlight-cascade-008.
    let (_, doc) = load(r#"<style>
        main { --bg: red; }
        span { --bg: green; }
        main::selection, span::selection { background-color: var(--bg); color: white; }
        </style><main id=m><span id=s>x</span></main>"#);
    assert_eq!(selection(&doc, "m"), Some((WHITE, Color::rgb(255, 0, 0))));
    assert_eq!(selection(&doc, "s"), Some((WHITE, GREEN)));
}

#[test]
fn selected_text_in_a_nested_inline_paints_the_inherited_selection() {
    let (mut renderer, mut doc) = load(r#"<style>
        body { margin: 0; background: white; }
        #text { font: 20px/24px sans-serif; color: black; }
        #text::selection { background-color: rgb(255, 0, 0); color: white; }
        </style><div id="text"><p style="margin:0"><span id=s>hello world</span></p></div>"#);
    let span = doc.get_element_by_id("s").unwrap();
    let t = doc.child_nodes(span)[0];
    assert!(doc.selection_set_base_and_extent(t, 0, t, 5));
    doc.editor.caret_visible = false;
    let mut pixmap = tiny_skia::Pixmap::new(240, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    // Scan the first line's left part for the red selection background.
    let red = (0..40u32).flat_map(|x| (2..22u32).map(move |y| (x, y)))
        .filter(|&(x, y)| { let p = pixmap.pixel(x, y).unwrap();
            p.red() > 200 && p.green() < 80 && p.blue() < 80 })
        .count();
    assert!(red > 100, "red selection pixels: {red}");
}

/// WPT `css-pseudo/file-selector-button-after-part`: a shadow tree set by
/// `shadowRoot.innerHTML` after load gets the document's `::part()` rules,
/// including `::part(x)::file-selector-button`.
#[test]
fn script_set_shadow_content_gets_part_and_part_pseudo_rules() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<!doctype html><style>
        #host::part(file-input) { color: rgb(0, 128, 0); }
        #host::part(file-input)::file-selector-button { background-color: rgb(0, 0, 255); }
        </style><div id=host></div>"#), 400.0, 200.0);
    frame.update_frame();
    let host = frame.doc.get_element_by_id("host").unwrap();
    assert!(frame.doc.attach_shadow(host, ShadowMode::Open).is_some());
    assert!(frame.doc.set_shadow_inner_html(host, "<input type=file part=file-input>"));
    frame.update_frame();
    let node = frame.doc.get_node(host).unwrap();
    let input = node.shadow_root.as_ref().unwrap().children.iter()
        .find(|child| child.tag == "input").expect("shadow input");
    assert_eq!(input.style.text.color, GREEN);
    let button = input.style.file_selector_button_style.as_ref().expect("button style");
    assert_eq!(button.background.background_color, Color::rgb(0, 0, 255));
}
