//! css-color-adjust-1 §2–§3: forced colors mode keeps author system colors
//! and implements `forced-color-adjust: none` / `preserve-parent-color`
//! inheritance of the unforced and forced `color`.

use crate::tests::harness::{find_box, parse_and_layout};
use crate::types::{Color, ComputedStyle, Document};

fn style(doc: &Document, id: &str) -> ComputedStyle {
    ComputedStyle::clone(&find_box(&doc.root, &|node| node.attributes.get("id").is_some_and(|value| value == id))
        .unwrap_or_else(|| panic!("{id}")).style)
}

const LINK_TEXT: Color = Color::rgb(0, 0, 238);
const BLACK: Color = Color::rgb(0, 0, 0);
const RED: Color = Color::rgb(255, 0, 0);

#[test]
fn forced_colors_keep_author_system_colors() {
    let html = r##"<style>
        #s { color: LinkText; background-color: Mark; border: 2px solid GrayText;
             outline: 1px solid Highlight; }
        #o { color: LinkText; background: Mark; }
        #o.x { color: red; background: yellow; }
        #c { color: linktext; border: 1px solid; }
        #e { color: \4c inkText; }
        #sides { border-color: GrayText red; border-style: solid; }
      </style>
      <div id=s>s</div><div id=o class=x>o</div><div id=c>c</div><div id=e>e</div>
      <div id=sides>b</div>"##;
    let doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    let s = style(&doc, "s");
    assert_eq!(s.text.color, LINK_TEXT, "an author system color is not forced");
    assert_eq!(s.background.background_color, Color::rgb(255, 255, 0), "Mark");
    assert_eq!(s.border.border_top_color, Color::rgb(128, 128, 128), "GrayText from the shorthand");
    assert_eq!(s.border.border_left_color, Color::rgb(128, 128, 128));
    assert_eq!(s.border.outline_color, Color::rgb(0, 120, 215), "Highlight");
    let o = style(&doc, "o");
    assert_eq!((o.text.color, o.background.background_color), (BLACK, Color::WHITE),
        "a later non-system declaration clears the provenance");
    let c = style(&doc, "c");
    assert_eq!((c.text.color, c.border.border_top_color), (LINK_TEXT, LINK_TEXT),
        "currentColor follows the kept system color");
    assert_eq!(style(&doc, "e").text.color, LINK_TEXT, "escaped system color keyword");
    let sides = style(&doc, "sides");
    assert_eq!(sides.border.border_top_color, Color::rgb(128, 128, 128));
    assert_eq!(sides.border.border_right_color, BLACK, "the red side is forced");

    let doc = crate::css::forced_colors::with_test_forced_colors(false, || parse_and_layout(html, 800.0));
    assert_eq!(style(&doc, "s").text.color, LINK_TEXT);
    assert_eq!(style(&doc, "o").text.color, RED);
}

#[test]
fn forced_color_adjust_none_and_preserve_parent_color_inherit_per_spec() {
    let html = r##"<div id=p style="color:red">
          <span id=pp style="forced-color-adjust:preserve-parent-color">x</span>
          <span id=pl style="forced-color-adjust:preserve-parent-color;color:blue">y</span>
          <span id=pn style="forced-color-adjust:none">z</span>
        </div>
        <div id=r style="color:red"><div id=r2><span id=rn style="forced-color-adjust:none">w</span></div></div>
        <svg id=sv width=10 height=10><foreignObject id=fo width=10 height=10></foreignObject></svg>"##;
    let mut doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    assert_eq!(style(&doc, "p").text.color, BLACK);
    assert_eq!(style(&doc, "pp").text.color, BLACK, "preserve-parent-color keeps the parent's used color");
    assert_eq!(style(&doc, "pl").text.color, Color::rgb(0, 0, 255), "a local color behaves as none");
    assert_eq!(style(&doc, "pn").text.color, RED, "none inherits the parent's computed, unforced color");
    assert_eq!(style(&doc, "r2").text.color, BLACK);
    assert_eq!(style(&doc, "rn").text.color, RED, "the unforced color inherits through forced elements");

    let svg = doc.get_element_by_id("sv").unwrap();
    assert_eq!(doc.computed_style_property(svg, "forced-color-adjust"), "preserve-parent-color");
    let fo = doc.get_element_by_id("fo").unwrap();
    assert_eq!(doc.computed_style_property(fo, "forced-color-adjust"), "auto");

    let doc = crate::css::forced_colors::with_test_forced_colors(false, || parse_and_layout(html, 800.0));
    assert_eq!(style(&doc, "pp").text.color, RED);
    assert_eq!(style(&doc, "pn").text.color, RED);
}

/// css-color-adjust-1 §3.1 forces only colors "other than a system color":
/// system colors in `fill`, `stroke`, `caret-color`, `text-emphasis-color`
/// and `-webkit-text-fill-color` are kept, inherited system colors stay
/// system colors, and `inherit`/`revert` carry the parent's provenance.
#[test]
fn forced_colors_keep_inherited_and_other_property_system_colors() {
    let html = r##"<style>
        #p { color: LinkText; fill: Mark; stroke: GrayText; caret-color: GrayText;
             text-emphasis-color: Mark; -webkit-text-fill-color: GrayText; }
        #q { color: red; fill: red; caret-color: red; }
        button#b { color: inherit; }
      </style>
      <div id=p>p<span id=c style="border:1px solid">c</span><button id=b>b</button><button id=d>d</button></div>
      <div id=q>q<span id=qc>qc</span></div>"##;
    const MARK: Color = Color::rgb(255, 255, 0);
    const GRAY: Color = Color::rgb(128, 128, 128);
    let doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    for id in ["p", "c"] {
        let s = style(&doc, id);
        assert_eq!(s.text.color, LINK_TEXT, "{id}");
        assert_eq!((s.svg_fill, s.svg_stroke), (Some(MARK), Some(GRAY)), "{id}");
        assert_eq!(s.text.caret_color, Some(GRAY), "{id}");
        assert_eq!(s.text.text_emphasis_color, Some(MARK), "{id}");
        assert_eq!(s.rare().text_fill_color, Some(GRAY), "{id}");
    }
    assert_eq!(style(&doc, "c").border.border_top_color, LINK_TEXT,
        "currentColor follows an inherited system color");
    assert_eq!(style(&doc, "b").text.color, LINK_TEXT, "`color: inherit` keeps the parent's system color");
    assert_ne!(style(&doc, "d").text.color, LINK_TEXT, "a button without author color takes ButtonText");
    for id in ["q", "qc"] {
        let s = style(&doc, id);
        assert_eq!(s.text.color, BLACK, "{id}");
        assert_eq!(s.svg_fill, Some(BLACK), "{id}: a non-system fill is forced");
        assert_eq!(s.text.caret_color, Some(BLACK), "{id}");
    }
}

/// The `caret`, `text-emphasis` and `-webkit-text-stroke` shorthands keep an
/// author system color too, from stylesheets and `style` attributes alike,
/// and a later non-system shorthand clears it.
#[test]
fn forced_colors_keep_system_colors_from_caret_emphasis_and_stroke_shorthands() {
    let html = r##"<style>
        #s { caret: GrayText; text-emphasis: dot Mark; -webkit-text-stroke: 1px GrayText; }
        #o { caret: GrayText; text-emphasis: dot Mark; -webkit-text-stroke: 1px GrayText; }
        #o.x { caret: red; text-emphasis: dot red; -webkit-text-stroke: 1px red; }
      </style>
      <div id=s>s</div><div id=o class=x>o</div>
      <div id=i style="caret: Mark; text-emphasis: open circle GrayText; -webkit-text-stroke: 2px Mark">i</div>"##;
    const MARK: Color = Color::rgb(255, 255, 0);
    const GRAY: Color = Color::rgb(128, 128, 128);
    let doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    let s = style(&doc, "s");
    assert_eq!(s.text.caret_color, Some(GRAY), "caret shorthand");
    assert_eq!(s.text.text_emphasis_color, Some(MARK), "text-emphasis shorthand");
    assert_eq!(s.rare().text_stroke_color, Some(GRAY), "-webkit-text-stroke shorthand");
    let i = style(&doc, "i");
    assert_eq!(i.text.caret_color, Some(MARK), "inline caret shorthand");
    assert_eq!(i.text.text_emphasis_color, Some(GRAY), "inline text-emphasis shorthand");
    assert_eq!(i.rare().text_stroke_color, Some(MARK), "inline -webkit-text-stroke shorthand");
    let o = style(&doc, "o");
    assert_ne!(o.text.caret_color, Some(GRAY), "a later non-system caret is forced");
    assert_ne!(o.text.caret_color, Some(RED));
    assert_ne!(o.text.text_emphasis_color, Some(RED), "a later non-system emphasis color is forced");
    assert_ne!(o.rare().text_stroke_color, Some(RED), "a later non-system stroke color is forced");
}

/// css-color-adjust-1 §3.1: `font-variant-emoji: normal`/`unicode` is forced
/// to `text` so emoji use their monochrome variant; an explicit `emoji` is
/// left alone. (The forced computed value inherits, so a
/// `forced-color-adjust: none` descendant inherits `text` too.)
#[test]
fn forced_colors_force_normal_and_unicode_emoji_to_text_presentation() {
    let html = r##"<div id=n>😀</div><div id=u style="font-variant-emoji: unicode">😀</div>
      <div id=e style="font-variant-emoji: emoji">😀</div>"##;
    let doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    for (id, expected) in [("n", "text"), ("u", "text"), ("e", "emoji")] {
        assert_eq!(style(&doc, id).font.font_variant_emoji, expected, "{id}");
    }
    let doc = crate::css::forced_colors::with_test_forced_colors(false, || parse_and_layout(html, 800.0));
    assert_eq!(style(&doc, "n").font.font_variant_emoji, "normal");
}

/// css-color-adjust-1 §3.1 also forces the SVG `flood-color`, `stop-color`
/// and `lighting-color`, keeping author system colors.
#[test]
fn forced_colors_force_svg_flood_stop_and_lighting_colors() {
    let html = r##"<style>
        #f { flood-color: red; stop-color: red; lighting-color: red; }
        #k { flood-color: Mark; stop-color: GrayText; lighting-color: Mark; }
      </style><div id=f>f</div><div id=k>k</div>"##;
    const MARK: Color = Color::rgb(255, 255, 0);
    const GRAY: Color = Color::rgb(128, 128, 128);
    let doc = crate::css::forced_colors::with_test_forced_colors(true, || parse_and_layout(html, 800.0));
    let f = style(&doc, "f");
    let rare = f.rare();
    assert_eq!((rare.svg_flood_color, rare.svg_stop_color, rare.svg_lighting_color), (BLACK, BLACK, BLACK));
    let k = style(&doc, "k");
    let rare = k.rare();
    assert_eq!((rare.svg_flood_color, rare.svg_stop_color, rare.svg_lighting_color), (MARK, GRAY, MARK));
    let doc = crate::css::forced_colors::with_test_forced_colors(false, || parse_and_layout(html, 800.0));
    assert_eq!(style(&doc, "f").rare().svg_flood_color, RED);
}
