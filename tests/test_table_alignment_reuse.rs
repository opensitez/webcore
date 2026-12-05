use webcore::{Document, layout::LayoutEngine, parse_html};

#[test]
fn preserved_whitespace_keeps_its_line_box_in_table_alignment() {
    let mut doc = parse_html("<style>body{margin:0;font:16px/24px sans-serif}table{border-spacing:0}td{padding:0}#blank{white-space:pre;vertical-align:middle}</style><table><tr><td style='height:48px;width:48px'></td><td id=blank>  </td></tr></table>");
    let mut engine = LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 800.0);
    let blank = doc.get_node(doc.get_element_by_id("blank").unwrap()).unwrap();
    let line = blank.layout.line_cache.first().expect("preserved spaces need a line box");
    assert!(line.width > 0.0);
    assert!((line.height - 24.0).abs() < 0.1);
    assert!((line.y - blank.layout.border_rect.y - 12.0).abs() < 0.1);
}

fn assert_alignment(doc: &Document, offset: f32) {
    let node = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    let cell = node("name");
    let text = node("text");
    assert!((cell.layout.border_rect.h - 48.0).abs() < 0.1);
    assert!(
        (text.layout.border_rect.y - cell.layout.border_rect.y - offset).abs() < 0.1,
        "expected {offset}px content offset, cell {:?}, text {:?}, children {:?}",
        cell.layout.border_rect,
        text.layout.border_rect,
        cell.children.iter().map(|child| (&child.tag, &child.text,
            child.layout.margin_rect)).collect::<Vec<_>>()
    );
}

#[test]
fn anonymous_table_cell_alignment_survives_cached_parent_relayout() {
    for (alignment, offset) in [("middle", 12.0), ("bottom", 24.0), ("top", 0.0)] {
        let mut doc = parse_html(&format!(
            r#"
            <style>
                body {{ margin:0; font:16px/24px sans-serif }}
                a {{ display:inline-block }}
                #avatar {{ display:table-cell; width:48px; height:48px }}
                #name {{ display:table-cell; vertical-align:{alignment} }}
            </style>
            <a><span id=avatar></span><span id=name><div id=text>Author</div></span></a>
        "#
        ));
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 400.0;
        engine.layout(&mut doc, 800.0);
        assert_alignment(&doc, offset);
        for width in [800.0, 800.0, 799.0, 800.0] {
            fn dirty_parents(node: &mut webcore::types::WebCore) {
                if node
                    .attributes
                    .get("id")
                    .is_some_and(|id| id == "name" || id == "avatar")
                {
                    return;
                }
                node.layout.layout_dirty = true;
                for child in &mut node.children {
                    dirty_parents(child);
                }
            }
            dirty_parents(&mut doc.root);
            engine.layout_no_cascade(&mut doc, width);
            assert_alignment(&doc, offset);
        }
        let name = doc.get_element_by_id("name").unwrap();
        for (alignment, offset) in [("bottom", 24.0), ("top", 0.0), ("middle", 12.0)] {
            doc.set_attribute(name, "style", &format!("vertical-align:{alignment}"));
            engine.layout(&mut doc, 800.0);
            assert_alignment(&doc, offset);
        }
    }
}

#[test]
fn leaderboard_orphan_cells_center_name_inside_inline_block_wrapper() {
    for link_display in ["block", "inline"] {
        let mut doc = parse_html(&format!(r#"
            <style>
                body {{ margin:0; font:16px/24px sans-serif }}
                table {{ border-collapse:collapse; border-spacing:0 }}
                td {{ padding:0; vertical-align:top }}
                .lia-quilt-column-side-content {{ width:300px; padding-top:40px }}
                .lia-message-author-avatar-username {{ display:inline-block }}
                .UserAvatarName {{ display:{link_display} }}
                .lia-user-item .lia-user-avatar,
                .lia-user-item .lia-user-avatar + .lia-user-attributes {{
                    display:table-cell; padding-right:15px; vertical-align:top;
                }}
                .lia-panel .lia-user-attributes {{ vertical-align:middle !important }}
                .lia-user-avatar-message {{ width:48px; height:48px; vertical-align:top }}
                .lia-user-name {{ white-space:nowrap; line-height:24px }}
                .lia-user-rank-icon {{ width:28px; height:14px; vertical-align:middle }}
            </style>
            <div class=lia-quilt-column-side-content>
                <div class="lia-panel lia-component-kudos-widget-authors-leaderboard">
                    <table class=lia-list-slim><tbody><tr><td>
                        <div class="UserProfileSummary lia-user-item">
                            <div class=lia-message-author-avatar-username>
                                <a id=profile class="UserAvatarName lia-link-navigation" href=#user>
                                    <div id=avatar class="UserAvatar lia-user-avatar lia-component-common-widget-user-avatar">
                                        <img class=lia-user-avatar-message width=48 height=48 alt=Author>
                                    </div>
                                    <div id=name class=lia-user-attributes>
                                        <div id=text class=lia-user-name>
                                            <span class="UserName lia-user-name">
                                                <img class=lia-user-rank-icon width=28 height=14 alt=Rank>
                                                <span>Dan_Wroblewski</span>
                                            </span>
                                        </div>
                                    </div>
                                </a>
                            </div>
                            <div class=lia-user-attributes></div>
                        </div>
                    </td><td>123</td></tr></tbody></table>
                </div>
            </div>
        "#));
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 400.0;
        engine.layout(&mut doc, 800.0);
        for width in [800.0, 801.0, 800.0] {
            let name = doc.get_node(doc.get_element_by_id("name").unwrap()).unwrap();
            let text = doc.get_node(doc.get_element_by_id("text").unwrap()).unwrap();
            assert_eq!(name.style.box_.display, webcore::types::Display::TableCell);
            assert_eq!(name.style.box_.vertical_align, webcore::types::VerticalAlign::Middle);
            assert!((text.layout.border_rect.h - 24.0).abs() < 0.1,
                "{link_display}: unexpected name height {:?}", text.layout.border_rect);
            assert_alignment(&doc, 12.0);
            fn dirty_ancestors(node: &mut webcore::types::WebCore) {
                if node.attributes.get("id").is_some_and(|id| id == "name" || id == "avatar") {
                    return;
                }
                node.layout.layout_dirty = true;
                for child in &mut node.children {
                    dirty_ancestors(child);
                }
            }
            dirty_ancestors(&mut doc.root);
            engine.layout_no_cascade(&mut doc, width);
            assert_alignment(&doc, 12.0);
        }
    }
}
