//! css-borders-4 corner-shape / border-shape round 3: the shaped content
//! group (one mask per area, no seams), the paused-video overlay, the
//! rounded border-shape outline and `shape()` curves.

use crate::renderer::display_list::{DisplayList, PaintCmd};
use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn build(html: &str) -> DisplayList {
    let doc = crate::html::parse_html(html);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0)
}

fn render(html: &str) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

/// Un-premultiplied RGB of every pixel inside `0..size`.
fn pixels(pixmap: &Pixmap, size: u32) -> Vec<(u32, u32, [i32; 3])> {
    let mut out = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            out.push((x, y, [p.red() as i32, p.green() as i32, p.blue() as i32]));
        }
    }
    out
}

/// Every push has its pop, in order, over the whole list.
fn assert_balanced(list: &DisplayList) {
    let mut stack = Vec::new();
    for (index, command) in list.commands.iter().enumerate() {
        let (push, pop) = match command {
            PaintCmd::PushClip { .. } | PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. } => (Some("clip"), None),
            PaintCmd::PopClip => (None, Some("clip")),
            PaintCmd::PushFilter { .. } => (Some("filter"), None),
            PaintCmd::PopFilter => (None, Some("filter")),
            PaintCmd::PushBlendMode { .. } => (Some("blend"), None),
            PaintCmd::PopBlendMode => (None, Some("blend")),
            PaintCmd::PushOpacity { .. } => (Some("opacity"), None),
            PaintCmd::PopOpacity => (None, Some("opacity")),
            _ => (None, None),
        };
        if let Some(kind) = push {
            stack.push(kind);
        }
        if let Some(kind) = pop {
            assert_eq!(stack.pop(), Some(kind), "unbalanced pop at {index}: {:#?}", list.commands);
        }
    }
    assert!(stack.is_empty(), "unclosed {stack:?}: {:#?}", list.commands);
}

const SHAPED: &str = "width:200px;height:200px;border-radius:50%;corner-shape:bevel scoop notch square;\
    box-sizing:border-box;overflow:clip;display:block";

/// WPT `corner-shape-bevel-overflow`: the background and the clipped child
/// share the contour; masked once, the child's green covers the red
/// background at the edge instead of letting a fringe of it through.
#[test]
fn shaped_overflow_clip_lets_no_background_bleed_past_its_content() {
    let pixmap = render(&format!("<style>body{{margin:0;background:white}}#t{{{SHAPED};background:red}}\
        #c{{width:300px;height:300px;background:rgb(0,128,0)}}</style><div id=t><div id=c></div></div>"));
    let bleed: Vec<_> = pixels(&pixmap, 200).into_iter()
        .filter(|(_, _, [r, _, b])| r - b > 3).collect();
    assert!(bleed.is_empty(), "red bled at {:?}", &bleed[..bleed.len().min(6)]);
}

/// WPT `corner-shape-img-border`: where the ring's inner edge meets the
/// clipped content, the two coverages add up to the whole pixel, so the
/// page (red here) never shows between them, and no pixel is covered twice
/// (the ring and content shares sum to one: no 1px halo).
#[test]
fn shaped_ring_and_content_meet_without_a_seam_or_halo() {
    let pixmap = render(&format!("<style>body{{margin:0;background:red}}#t{{{SHAPED};border:20px solid blue}}\
        #c{{width:300px;height:300px;background:rgb(0,128,0)}}</style><div id=t><div id=c></div></div>"));
    let all = pixels(&pixmap, 200);
    let seam: Vec<_> = all.iter().filter(|(_, _, [r, g, b])| *r > 3 && *g > 3 && *b > 3).collect();
    assert!(seam.is_empty(), "the page shows through at {:?}", &seam[..seam.len().min(6)]);
    let edge: Vec<_> = all.iter().filter(|(_, _, [r, g, b])| *r <= 3 && *g > 8 && *b > 8).collect();
    assert!(!edge.is_empty(), "the inner edge is antialiased");
    for (x, y, [_, g, b]) in edge {
        let sum = *b as f32 / 255.0 + *g as f32 / 128.0;
        assert!((sum - 1.0).abs() < 0.06, "({x}, {y}) covered {sum}");
    }
}

/// Translucent content and a translucent border keep their own areas: the
/// page shows through the content's half alpha, not the border colour, and
/// through the border, not the content.
#[test]
fn shaped_content_group_keeps_translucent_content_and_border_apart() {
    let pixmap = render(&format!("<style>body{{margin:0;background:red}}\
        #t{{{SHAPED};border:20px solid rgba(0,0,255,0.5)}}\
        #c{{width:300px;height:300px;background:rgba(0,128,0,0.5)}}</style><div id=t><div id=c></div></div>"));
    // The content's middle: half green over the red page, no blue.
    let middle = pixmap.pixel(60, 150).unwrap().demultiply();
    assert!(middle.blue() < 4 && (middle.red() as i32 - 128).abs() < 6, "{middle:?}");
    // Inside the left border (square bottom-left corner): half blue over
    // red, no green.
    let ring = pixmap.pixel(8, 190).unwrap().demultiply();
    assert!(ring.green() < 4 && (ring.blue() as i32 - 128).abs() < 6, "{ring:?}");
}

/// The group opens in the box's decorations and closes after its overflow
/// clip, whatever the content: an image that never loads included.
#[test]
fn shaped_content_group_balances_its_layers() {
    for html in [
        format!("<style>body{{margin:0}}#t{{{SHAPED};border:20px solid blue}}</style><img id=t src=missing.png>"),
        format!("<style>body{{margin:0}}#t{{{SHAPED};border:20px solid blue;background:green}}</style><div id=t></div>"),
        format!("<style>body{{margin:0}}#t{{{SHAPED};background:green;box-shadow:0 0 4px black, inset 0 0 4px red}}\
            </style><div id=t><p>text</p></div>"),
        format!("<style>body{{margin:0}}#t{{{SHAPED};border:20px solid blue;display:none}}</style><div id=t></div>"),
    ] {
        let list = build(&html);
        assert_balanced(&list);
    }
    let list = build(&format!("<style>body{{margin:0}}#t{{{SHAPED};border:20px solid blue;background:green}}\
        </style><div id=t>x</div>"));
    assert!(list.commands.iter().any(|command| matches!(command,
        PaintCmd::PushBlendMode { mode } if *mode == crate::renderer::display_list::BLEND_MODE_PLUS)),
        "a shaped box with a ring and clipped content adds the two areas");
    // Unshaped boxes take no layers.
    let plain = build("<style>body{margin:0}#t{width:200px;height:200px;border-radius:50%;overflow:clip;\
        border:20px solid blue;background:green}</style><div id=t>x</div>");
    assert!(!plain.commands.iter().any(|command| matches!(command, PaintCmd::PushBlendMode { .. })));
}

/// HTML §4.8.11.13: the user agent's controls (its paused play button
/// included) show only with the `controls` attribute.
#[test]
fn paused_video_draws_the_play_overlay_only_with_controls() {
    let overlay = |list: &DisplayList| list.commands.iter().any(|command| matches!(command,
        PaintCmd::FillRect { color, .. } if color.r == 0 && color.g == 0 && color.b == 0 && color.a == 180));
    let bare = build("<video width=200 height=200 poster=missing.png></video>");
    assert!(!overlay(&bare));
    let controls = build("<video width=200 height=200 controls></video>");
    assert!(overlay(&controls));
}

/// WPT `border-shape-outline-auto-with-border`: an `inset()` border-shape
/// rings with the rounded box's own outline (true arcs), as a
/// `border-radius` box does.
#[test]
fn rounded_border_shape_outline_is_the_rounded_box_outline() {
    let list = build("<style>body{margin:0}#t{margin:20px;width:100px;height:100px;border:10px solid green;\
        border-shape:inset(0 round 60px);outline:auto 4px blue}</style><div id=t tabindex=0></div>");
    let outlines: Vec<_> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Outline { rect, radii, .. } => Some((*rect, *radii)),
        _ => None,
    }).collect();
    assert_eq!(outlines.len(), 1, "{:#?}", list.commands);
    let (rect, radii) = outlines[0];
    assert!((rect.w - 122.0).abs() < 0.01 && (radii[0] - 61.0).abs() < 0.01, "{rect:?} {radii:?}");
}

/// `shape()` keeps its arcs as curves for a border-shape stroke.
#[test]
fn shape_function_path_keeps_arcs_as_curves() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "clip-path", "shape(from 50% 10%, arc to 90% 80% of 80px ccw, close)");
    let path = crate::types::css_types_extra::shape_path(&style.effects.clip_path.shape,
        crate::types::Rect::new(0.0, 0.0, 100.0, 100.0), 16.0, 16.0).expect("a path");
    assert!(path.segments().any(|segment| matches!(segment,
        tiny_skia::PathSegment::CubicTo(..) | tiny_skia::PathSegment::QuadTo(..))));
}

/// WPT css-backgrounds `clip-border-shape-table-part-background`: a row's
/// background shows in a `border-shape` cell only inside the cell's shape;
/// an unshaped table keeps the cell-rectangle polygon clip.
#[test]
fn table_part_background_follows_a_border_shape_cell() {
    let table = |cell: &str| build(&format!("<style>body{{margin:0}}table{{border-spacing:0}}\
        td{{width:160px;height:120px;padding:0;box-sizing:border-box;border:28px solid transparent;{cell}}}\
        tr{{background:blue}}</style><table><tr><td></td></tr></table>"));
    let shaped = table("border-shape:circle(50%) padding-box");
    let circle = shaped.commands.iter().find_map(|command| match command {
        PaintCmd::PushClipSvgPath { path, .. } => Some(path.bounds()),
        _ => None,
    }).expect("the row background's clip is the cell's circle");
    // The padding box is 104x64; circle(50%) has radius sqrt(104²+64²)/sqrt(2)/2.
    let radius = ((104.0f32 * 104.0 + 64.0 * 64.0) / 2.0).sqrt() * 0.5;
    assert!((circle.width() - 2.0 * radius).abs() < 1.0, "{circle:?}");
    let plain = table("");
    assert!(plain.commands.iter().any(|command| matches!(command, PaintCmd::PushClipPath { .. })));
    assert!(!plain.commands.iter().any(|command| matches!(command, PaintCmd::PushClipSvgPath { .. })));
}

/// WPT `corner-shape-img-border-ref`: a shaped box's background under its
/// ring no longer bleeds past the ring's antialiased outer edge (Chrome's
/// bleed-avoidance clip layer): the outer edge mixes the border colour with
/// the page only.
#[test]
fn shaped_background_does_not_bleed_past_the_ring() {
    let pixmap = render("<style>body{margin:0;background:red}#t{width:200px;height:200px;border-radius:50%;\
        corner-shape:bevel scoop notch square;box-sizing:border-box;border:20px solid blue;\
        background:rgb(0,128,0)}</style><div id=t></div>");
    let bleed: Vec<_> = pixels(&pixmap, 200).into_iter()
        .filter(|(_, _, [r, g, b])| *r > 3 && *g > 3 && *b > 3).collect();
    assert!(bleed.is_empty(), "green bled at {:?}", &bleed[..bleed.len().min(6)]);
}

/// WPT CSS2 `blocks-026`: a devolved `<input>` (author border) has square
/// corners, as Chrome computes 0px for it; its 100px green border covers
/// the red beneath to the very corner pixel.
#[test]
fn devolved_input_with_a_wide_border_has_square_corners() {
    let pixmap = render("<style>body{margin:0;background:red}input{display:block;margin:0;padding:0;\
        box-sizing:border-box;width:250px;height:250px;border:100px solid rgb(0,128,0);background:rgb(0,128,0)}</style><input>");
    for (x, y) in [(0, 0), (249, 0), (0, 249), (249, 249)] {
        let p = pixmap.pixel(x, y).unwrap().demultiply();
        assert_eq!((p.red(), p.green()), (0, 128), "corner ({x}, {y})");
    }
}

/// Chrome reports `border-radius: 0px` for native form controls: their
/// rounded look is theme paint, which still rounds the native input's
/// border and background.
#[test]
fn native_control_rounding_is_paint_not_computed_style() {
    let html = "<input id=i><select id=s></select><button id=b>b</button>";
    let doc = crate::html::parse_html(html);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    for id in ["i", "s", "b"] {
        let id = frame.doc.get_element_by_id(id).unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        let radius = &node.style.border.border_top_left_radius;
        assert!(matches!(radius, crate::types::CssLength::Zero)
            || matches!(radius, crate::types::CssLength::Px(px) if *px == 0.0), "{radius:?}");
    }
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    assert!(list.commands.iter().any(|command| matches!(command,
        PaintCmd::Border { radii, .. } if radii.iter().all(|r| (*r - 3.0).abs() < 0.01))),
        "the native input paints its 3px theme rounding");
}

/// The green background's fill rect in a box's display list.
fn green_fill(html: &str) -> crate::types::Rect {
    build(html).commands.iter().find_map(|command| match command {
        PaintCmd::FillRect { rect, color, .. } if color.g == 128 && color.r == 0 => Some(*rect),
        _ => None,
    }).expect("the green background fill")
}

const SHRINK_BOX: &str = "<style>body{margin:0;background:white}div{width:80px;height:80px;\
    background:rgb(0,128,0);border:10px solid BORDER;border-radius:RADIUS}</style><div></div>";

/// Blink's `kBackgroundBleedShrinkBackground`: a rounded box with an opaque
/// solid border paints its background one device pixel inside the border
/// box, so the border's antialiased outer edge carries no background tint.
#[test]
fn rounded_opaque_border_shrinks_the_background_out_of_its_outer_edge() {
    let html = SHRINK_BOX.replace("BORDER", "black").replace("RADIUS", "25px");
    let rect = green_fill(&html);
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (1.0, 1.0, 98.0, 98.0));
    let pixmap = render(&html);
    for (x, y, [r, g, b]) in pixels(&pixmap, 100) {
        // The border's outer half: only black over white, never green.
        if x < 5 || y < 5 || x >= 95 || y >= 95 {
            assert!((g - r).abs() <= 1 && (g - b).abs() <= 1, "({x}, {y}) tinted: {r} {g} {b}");
        }
    }
}

/// A translucent border shows the background beneath it, so the background
/// keeps the whole border box (the ordinary path).
#[test]
fn translucent_rounded_border_keeps_the_full_background() {
    let html = SHRINK_BOX.replace("BORDER", "rgba(0,0,0,0.5)").replace("RADIUS", "25px");
    let rect = green_fill(&html);
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 0.0, 100.0, 100.0));
    let p = render(&html).pixel(0, 50).unwrap().demultiply();
    assert!(p.green() > p.red() + 20, "the background shows under the left border: {p:?}");
}

/// A square box never shrinks its background: its border edges are
/// pixel-aligned and leave no antialiased bleed.
#[test]
fn square_box_keeps_the_full_background() {
    let html = SHRINK_BOX.replace("BORDER", "black").replace("RADIUS", "0");
    let rect = green_fill(&html);
    assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 0.0, 100.0, 100.0));
}

/// The radii of the border painted in `color`'s green channel.
fn border_radii(list: &DisplayList, green: u8) -> [f32; 4] {
    list.commands.iter().find_map(|command| match command {
        PaintCmd::Border { colors, radii, .. } if colors[0].g == green && colors[0].r == 0 => Some(*radii),
        _ => None,
    }).expect("the border")
}

/// WPT css-shadow `part-nested-pseudo`: a `::part()` border is author CSS,
/// so it devolves the part's text input like the input's own rules would,
/// and the input loses the theme's rounded corners.
#[test]
fn part_border_devolves_the_input_out_of_its_theme_rounding() {
    let list = build("<style>#host::part(input){border:1px solid rgb(0,128,0)}</style>\
        <div id=host><template shadowrootmode=open><input type=text part=input></template></div>");
    assert_eq!(border_radii(&list, 128), [0.0; 4]);
    let plain = build("<style>input{border:1px solid rgb(0,128,0)}</style><input type=text>");
    assert_eq!(border_radii(&plain, 128), [0.0; 4]);
}

/// A drop-down `<select>` never devolves, but an author radius still beats
/// the theme's 3px; without one the native look keeps it.
#[test]
fn author_radius_beats_the_theme_radius_on_a_drop_down_select() {
    let list = build("<select style=\"border-radius:6px;border-color:rgb(0,99,0)\"><option>a</select>");
    assert_eq!(border_radii(&list, 99), [6.0; 4]);
    let native = build("<select><option>a</select>");
    let radii = native.commands.iter().find_map(|command| match command {
        PaintCmd::Border { radii, .. } => Some(*radii),
        _ => None,
    }).expect("the native select's border");
    assert_eq!(radii, [3.0; 4]);
}

/// WPT css-break `borders-008`: each `box-decoration-break: clone` column
/// fragment is a whole rounded, opaque-bordered box, so each shrinks its
/// background out of the border's antialiased outer edge, as an
/// unfragmented box does.
#[test]
fn cloned_column_fragments_shrink_their_backgrounds() {
    let list = build("<div style=\"columns:3;width:320px;gap:10px;column-fill:auto;height:100px\">\
        <div style=\"box-decoration-break:clone;border:10px solid;border-radius:50px;width:80px;\
        height:240px;background:rgb(255,255,0)\"></div></div>");
    let fills: Vec<_> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::FillRect { rect, color, .. } if color.r == 255 && color.g == 255 && color.b == 0 => Some(*rect),
        _ => None,
    }).collect();
    assert_eq!(fills.len(), 3, "{fills:?}");
    for rect in fills {
        assert_eq!((rect.w, rect.h), (98.0, 98.0), "{rect:?}");
    }
}

/// A `box-decoration-break: slice` block split over columns has no border
/// on its fragments' cut sides, so it does not obscure the background edge
/// there and keeps the whole unshrunk background, which reaches every cut
/// edge (WPT css-break `borders-003`/`-004`, whose references remove those
/// sides).
#[test]
fn sliced_column_fragments_keep_the_whole_background() {
    let list = build("<div style=\"columns:3;width:320px;gap:10px;column-fill:auto;height:100px\">\
        <div style=\"border:10px solid;border-radius:50px;width:80px;\
        height:240px;background:rgb(255,255,0)\"></div></div>");
    let fills: Vec<_> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::FillRect { rect, color, .. } if color.r == 255 && color.g == 255 && color.b == 0 => Some(*rect),
        _ => None,
    }).collect();
    assert!(!fills.is_empty());
    for rect in fills {
        // The whole 100 x 260 border box, far taller than a 100px fragment.
        assert_eq!((rect.w, rect.h), (100.0, 260.0), "{rect:?}");
    }
}

/// The `FormElement` accent of the control `#c` in `html`.
fn form_accent(html: &str) -> Option<crate::types::Color> {
    build(html).commands.iter().find_map(|command| match command {
        PaintCmd::FormElement { accent_color, attributes, .. }
            if attributes.iter().any(|(name, value)| name == "id" && value == "c") => Some(*accent_color),
        _ => None,
    }).expect("the control")
}

/// css-ui-4 §3.2: a translucent `accent-color` is precomposed over the used
/// color scheme's Canvas and painted opaque, for every control and in both
/// schemes, whatever is behind it (Chrome 157: `rgba(0,0,255,.5)` paints
/// (127,127,255) light and (9,9,137) dark on white and orange alike).
#[test]
fn translucent_accent_precomposes_over_the_scheme_canvas_for_every_control() {
    let over = |canvas: crate::types::Color| {
        let mix = |c: u32, under: u8| ((c * 128 + under as u32 * 127 + 127) / 255) as u8;
        crate::types::Color::rgb(mix(0, canvas.r), mix(0, canvas.g), mix(255, canvas.b))
    };
    for (scheme, dark) in [("light", false), ("dark", true)] {
        let canvas = crate::css::value_parse::system_color_value("canvas", dark).unwrap();
        for control in ["<input id=c type=checkbox checked", "<input id=c type=radio checked",
            "<input id=c type=range", "<progress id=c value=1 max=1", "<meter id=c value=1"]
        {
            let html = format!("<style>body{{background:orange}}#c{{color-scheme:{scheme};\
                accent-color:rgba(0,0,255,0.5)}}</style>{control}>");
            let accent = form_accent(&html).expect("an accent");
            assert_eq!(accent, over(canvas), "{scheme} {control}");
            assert_eq!(accent.a, 255, "{scheme} {control}: painted opaque");
        }
    }
    // An opaque accent is unchanged.
    let opaque = form_accent("<style>#c{accent-color:rgb(0,0,255)}</style><input id=c type=radio checked>");
    assert_eq!(opaque, Some(crate::types::Color::rgb(0, 0, 255)));
}

/// Chrome 157 paints `<meter>` in its own colours whatever the accent:
/// a translucent accent leaves its pixels unchanged.
#[test]
fn meter_ignores_accent_color() {
    let page = |accent: &str| render(&format!(
        "<style>body{{margin:0;background:white}}meter{{width:120px;{accent}}}</style><meter value=1></meter>"));
    let (plain, tinted) = (page(""), page("accent-color:rgba(0,0,255,0.5)"));
    assert_eq!(plain.data(), tinted.data());
}
