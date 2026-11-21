//! HTML §15.3.3 "align descendants" and the §15.3.7 quirks table reset.
//! `<center>` and `align` on div/table parts align block-level children with
//! non-auto inline margins, expressed as the legacy `text-align:
//! -webkit-left|right|center` keywords (as Chrome and Gecko do). Hacker News
//! (`<center><table id=hnmain width=85%>` in a quirks document) rendered its
//! table at the left edge with centred titles. Expected values: Chrome 157
//! (sitesr2/chr_align.html, chr_quirk.html) at an 800px body.

use super::harness::*;

fn by_id<'a>(doc: &'a crate::Document, id: &str) -> &'a crate::WebCore {
    find_box(&doc.root, &|node: &crate::WebCore| node.attributes.get("id").map(String::as_str) == Some(id))
        .unwrap_or_else(|| panic!("#{id}"))
}

fn left(doc: &crate::Document, id: &str) -> f32 {
    by_id(doc, id).layout.border_rect.x
}

fn text_align(doc: &crate::Document, id: &str) -> String {
    crate::dom::computed_style::discrete_style_value(&by_id(doc, id).style, "text-align").expect("text-align")
}

const STANDARDS: &str = "<!doctype html><html><body style='margin:0;width:800px'>\
    <center id=cen><table id=t1 style='width:400px' cellspacing=0><tr><td id=c1>x</td></tr></table></center>\
    <div align=center><table id=t2 width='85%' cellspacing=0><tr><td>x</td></tr></table></div>\
    <center><div style='text-align:left'><table id=t3 style='width:400px'><tr><td>x</td></tr></table></div></center>\
    <div align=right><div id=d4 style='width:100px;margin-right:auto'>x</div>\
    <div id=d5 style='width:100px;float:left'>f</div>\
    <div id=d6 style='width:100px;margin-left:10px;clear:both'>m</div></div>\
    <div align=left style='direction:rtl'><div id=d7 style='width:100px'>l</div></div>\
    <div align=center><div id=d8 style='width:100px;position:absolute;top:0;left:0'>a</div></div>";

#[test]
fn center_and_div_align_center_block_children() {
    let doc = parse_and_layout(STANDARDS, 800.0);
    // <center><table style=width:400px>: centred.
    assert!((left(&doc, "t1") - 200.0).abs() < 0.5, "center>table at {}", left(&doc, "t1"));
    // <div align=center><table width=85%>: (800 - 680) / 2.
    assert!((left(&doc, "t2") - 60.0).abs() < 0.5, "div align=center>table at {}", left(&doc, "t2"));
    assert_eq!(text_align(&doc, "cen"), "-webkit-center");
}

#[test]
fn legacy_alignment_stops_at_plain_keywords_auto_margins_floats_and_abspos() {
    let doc = parse_and_layout(STANDARDS, 800.0);
    // A descendant's plain `text-align: left` clears the flag.
    assert!(left(&doc, "t3").abs() < 0.5, "text-align:left stops it: {}", left(&doc, "t3"));
    // Auto margins keep the CSS equation; floats and abspos are not aligned.
    assert!(left(&doc, "d4").abs() < 0.5, "auto margin: {}", left(&doc, "d4"));
    assert!(left(&doc, "d5").abs() < 0.5, "float: {}", left(&doc, "d5"));
    assert!(left(&doc, "d8").abs() < 0.5, "abspos: {}", left(&doc, "d8"));
    // align=right keeps the margin box at the right edge.
    assert!((left(&doc, "d6") - 700.0).abs() < 0.5, "align=right: {}", left(&doc, "d6"));
    // Physical: align=left in an rtl block is left.
    assert!(left(&doc, "d7").abs() < 0.5, "align=left rtl: {}", left(&doc, "d7"));
}

/// Tables never inherit the legacy keywords (Chrome StyleAdjuster, Servo
/// `adjust_for_table_text_align`): the cells of a centred table start-align.
#[test]
fn tables_reset_inherited_legacy_alignment() {
    let doc = parse_and_layout(STANDARDS, 800.0);
    assert_eq!(text_align(&doc, "c1"), "start");
}

#[test]
fn quirks_center_table_is_centred_and_its_cells_start_align() {
    let doc = parse_and_layout("<html><body style='margin:0;width:800px'><center>\
        <table id=t width='50%' cellspacing=0><tr><td id=c>x</td></tr></table></center>", 800.0);
    assert!((left(&doc, "t") - 200.0).abs() < 0.5, "quirks center>table at {}", left(&doc, "t"));
    assert_eq!(text_align(&doc, "c"), "start");
}

/// Control: plain `text-align: center` (no legacy keyword) aligns inline
/// content only; a fixed-width table child stays at the start edge.
#[test]
fn plain_text_align_center_does_not_move_block_children() {
    let doc = parse_and_layout("<!doctype html><body style='margin:0;width:800px'><div style='text-align:center'>\
        <table id=t style='width:400px'><tr><td id=c>x</td></tr></table></div>", 800.0);
    assert!(left(&doc, "t").abs() < 0.5, "text-align:center moved the table to {}", left(&doc, "t"));
    assert_eq!(text_align(&doc, "c"), "center");
}

/// Chrome 157 (sitesr2/chr_align2.html): only the HTML `<table>` element is
/// reset, even against an author `-webkit-center`; a `display: table` div
/// keeps the inherited legacy value; floats and abspos under `<center>` stay
/// at the start edge.
#[test]
fn table_reset_is_html_table_only_and_wins_over_author_legacy() {
    let doc = parse_and_layout("<!doctype html><style>.own{text-align:-webkit-center}</style>\
        <body style='margin:0;width:800px'>\
        <center><div id=dt style='display:table;width:400px'><div style='display:table-cell' id=dc>x</div></div></center>\
        <center><table id=ot class=own style='width:400px'><tr><td id=oc>x</td></tr></table></center>\
        <center><div id=fl style='float:left;width:100px'>f</div><div id=ab style='position:absolute;left:0;width:100px'>a</div></center>", 800.0);
    assert!((left(&doc, "dt") - 200.0).abs() < 0.5, "display:table div at {}", left(&doc, "dt"));
    assert_eq!(text_align(&doc, "dc"), "-webkit-center");
    assert!((left(&doc, "ot") - 200.0).abs() < 0.5, "authored table at {}", left(&doc, "ot"));
    assert_eq!(text_align(&doc, "oc"), "start");
    assert!(left(&doc, "fl").abs() < 0.5, "float: {}", left(&doc, "fl"));
    assert!(left(&doc, "ab").abs() < 0.5, "abspos: {}", left(&doc, "ab"));
}
