use super::*;

#[test]
fn decoration_owner_percentage_paint_copy_preserves_computed_value_and_new_origin() {
    let engine = LayoutEngine::new();
    let mut owner = ComputedStyle::default();
    crate::css::apply_property(&mut owner, "text-decoration", "underline 10%");
    let before = owner.clone();
    let paint = decoration_paint_style(&engine, &owner, 20.0);
    assert_eq!(paint.box_.text_decoration_thickness, CssLength::Px(2.0));
    assert_eq!(owner, before);
    let mut descendant = ComputedStyle::default();
    descendant.box_.text_decoration_thickness = CssLength::Px(9.0);
    propagate_decoration_thickness(&mut descendant, &paint, false);
    assert_eq!(descendant.box_.text_decoration_thickness, CssLength::Px(2.0));
    let mut inherited = owner.clone();
    inherited.font.font_size = CssLength::Px(60.0);
    let own = decoration_paint_style(&engine, &inherited, 60.0);
    assert_eq!(own.box_.text_decoration_thickness, CssLength::Px(6.0));
    let mut run = own.into_owned();
    propagate_decoration_thickness(&mut run, &paint, true);
    assert_eq!(run.box_.text_decoration_thickness, CssLength::Px(6.0));
    crate::css::apply_property(&mut inherited, "text-decoration-thickness", "calc(10% + 1px)");
    let before = inherited.clone();
    assert_eq!(decoration_paint_style(&engine, &inherited, 60.0).box_.text_decoration_thickness,
        CssLength::Px(7.0));
    assert_eq!(inherited, before);
    let mut undecorated = owner.clone();
    undecorated.box_.text_decoration = Default::default();
    assert!(matches!(decoration_paint_style(&engine, &undecorated, 60.0),
        std::borrow::Cow::Borrowed(_)), "no paint-copy allocation for a non-originating percentage");
}

fn widths(renderer: &crate::Renderer, needle: &str) -> Vec<f32> {
    renderer.dynamic_bitmap_commands_for_test().commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, decoration, .. }
            if text.contains(needle) && decoration.underline => Some(decoration.thickness),
        _ => None,
    }).collect()
}

#[test]
fn decoration_owner_units_nested_container_and_measured_inheritance_match_fresh_pixels() {
    for value in ["1ch", "10cqi", "calc(10% + 1ch + 10cqi)"] {
        for dpr in [1.0,2.0] {
            let fixture = |value: &str, size: u32, container: u32| format!("<!doctype html><style>\
                html{{font:12px 'Rune Cache Fixture'}}body{{margin:0;background:white}}\
                #outer{{width:{container}px;container-type:inline-size}}\
                #source{{font-size:{size}px;line-height:120px;text-decoration-thickness:{value}}}\
                #inner{{width:100px;container-type:inline-size;text-decoration-thickness:inherit}}\
                #target{{font-size:60px;white-space:nowrap;text-decoration:underline red;\
                text-decoration-thickness:inherit;text-decoration-skip-ink:none}}</style>\
                <div id=outer><div id=source><div id=inner><span id=target>OwnerUnits</span></div></div></div>");
            let mut fonts = cache_test_font_system(false);
            let ratio = font_relative_ratios(&mut fonts,&{
                let mut style = ComputedStyle::default();
                style.font.font_family = "'Rune Cache Fixture'".into();
                style
            }).ch.unwrap();
            let mut renderer = crate::Renderer::from_font_system(fonts);
            let mut doc = renderer.load_html_vp(&fixture(value,20,300),800.0,180.0);
            let source = doc.get_element_by_id("source").unwrap();
            let outer = doc.get_element_by_id("outer").unwrap();
            let target = doc.get_element_by_id("target").unwrap();
            for (size,container) in [(20,300),(30,400),(20,300)] {
                doc.set_style_property(source,"font-size",&format!("{size}px"));
                doc.set_style_property(outer,"width",&format!("{container}px"));
                let engine = renderer.layout_engine();
                engine.viewport_h = 180.0;
                engine.layout(&mut doc,800.0);
                let expected = match value {
                    "1ch" => size as f32*ratio,
                    "10cqi" => container as f32*0.1,
                    _ => 6.0 + size as f32*ratio + container as f32*0.1,
                };
                let mut actual = tiny_skia::Pixmap::new((800.0*dpr) as u32,(180.0*dpr) as u32).unwrap();
                renderer.render(&mut doc,&mut actual,dpr);
                let recorded = widths(&renderer,"OwnerUnits");
                assert!(!recorded.is_empty());
                assert!(recorded.iter().all(|width| (*width-expected).abs()<0.001),
                    "{value}/{size}/{container}: {recorded:?}, expected {expected}");
                let style = &doc.find_webcore(target).unwrap().style;
                assert!(!style.box_.text_decoration_thickness.has_font_relative());
                assert!(!crate::css::length_needs_container_context(&style.box_.text_decoration_thickness));
                let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
                let mut reference = fresh.load_html_vp(&fixture(&format!("{expected}px"),size,container),800.0,180.0);
                let mut pixels = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
                fresh.render(&mut reference,&mut pixels,dpr);
                assert_pixels_equal(&actual,&pixels,&format!("{value}/{size}/{container}/DPR{dpr}"));
            }
        }
    }
}

#[test]
fn decoration_owner_percentage_descendant_pixels_and_warm_changes_match_absolute_owner() {
    for display in ["block", "flex", "grid"] {
        for wrapper in ["", "vertical-align:middle"] {
            for dpr in [1.0, 2.0] {
                for tiled in [false, true] {
                    let fixture = |thickness: &str, size: u32| format!("<!doctype html><style>\
                        body{{margin:0;background:white}}#owner{{display:{display};font:{size}px/100px 'Rune Cache Fixture';\
                        text-decoration:underline {thickness} red;text-decoration-skip-ink:none}}\
                        #wrapper{{{wrapper}}}#child{{font-size:60px;text-decoration-thickness:9px}}</style>\
                        <div id=owner><span id=wrapper><span id=child>Large</span></span></div>");
                    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut doc = renderer.load_html_vp(&fixture("10%",20),500.0,160.0);
                    let owner = doc.get_element_by_id("owner").unwrap();
                    let child = doc.get_element_by_id("child").unwrap();
                    for size in [20,30,20] {
                        doc.set_style_property(owner,"font-size",&format!("{size}px"));
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 160.0;
                        engine.layout(&mut doc,500.0);
                        assert_eq!(doc.computed_style_property_current(owner,"text-decoration-thickness"),"10%");
                        assert_eq!(doc.computed_style_property_current(child,"text-decoration-thickness"),"9px");
                        let mut actual = tiny_skia::Pixmap::new((500.0*dpr) as u32,(160.0*dpr) as u32).unwrap();
                        renderer.render(&mut doc,&mut actual,dpr);
                        let recorded = widths(&renderer,"Large");
                        assert!(!recorded.is_empty(),"must record decorated descendant text");
                        assert!(recorded.iter().all(|width| (*width-size as f32/10.0).abs()<0.0001),
                            "owner width: {display}/{wrapper}/font{size}: {recorded:?}");
                        let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
                        fresh.use_tiles = tiled;
                        let mut reference = fresh.load_html_vp(&fixture(&format!("{}px",size as f32/10.0),size),500.0,160.0);
                        let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
                        fresh.render(&mut reference,&mut expected,dpr);
                        let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                            .enumerate().find(|(_, (a,b))| a != b)
                            .map(|(index,(a,b))| (index % actual.width() as usize,index / actual.width() as usize,a,b));
                        assert!(difference.is_none(),"{display}/{wrapper}/font{size}/DPR{dpr}/tiles{tiled}: {difference:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn decoration_owner_percentage_explicit_inherit_is_relative_and_barriers_stay_undecorated() {
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;font-family:'Rune Cache Fixture'}\
        #source{font-size:20px;text-decoration-thickness:10%}#new{font-size:60px;\
        text-decoration:underline;text-decoration-thickness:inherit;text-decoration-skip-ink:none}\
        #owner{font:20px/80px 'Rune Cache Fixture';text-decoration:underline 10%}\
        #atomic{display:inline-block}#absolute{position:absolute;top:180px}\
        </style><div id=source><span id=new>NewOrigin</span></div>\
        <div id=owner><span id=atomic>AtomicBarrier</span><span id=absolute>AbsoluteBarrier</span></div>",500.0,260.0);
    let new = doc.get_element_by_id("new").unwrap();
    assert_eq!(doc.computed_style_property_current(new,"text-decoration-thickness"),"10%");
    let mut pixels = tiny_skia::Pixmap::new(500,260).unwrap();
    renderer.render(&mut doc,&mut pixels,1.0);
    let recorded = widths(&renderer,"NewOrigin");
    assert!(!recorded.is_empty());
    assert!(recorded.iter().all(|width| (*width-6.0).abs()<0.0001),"{recorded:?}");
    for needle in ["AtomicBarrier","AbsoluteBarrier"] {
        let commands = renderer.dynamic_bitmap_commands_for_test();
        let text: Vec<_> = commands.commands.iter().filter_map(|command| match command {
            crate::renderer::display_list::PaintCmd::Text { text, decoration, .. }
                if text.contains(needle) => Some(decoration), _ => None,
        }).collect();
        assert!(!text.is_empty(),"must paint {needle}");
        assert!(text.iter().all(|decoration| !decoration.underline),"{needle}: {text:?}");
    }
}

#[test]
fn decoration_owner_percentage_crosses_non_inline_containers_until_receiving_ifc() {
    for display in ["flex", "grid", "block"] {
        let fixture = |thickness: &str| format!("<!doctype html><style>body{{margin:0;background:white}}\
            #owner{{display:{display};font:20px/120px 'Rune Cache Fixture';\
            text-decoration:underline {thickness} red;text-decoration-skip-ink:none}}\
            #child{{display:block;font-size:60px}}#large{{font-size:80px}}</style>\
            <div id=owner><div id=child>Receiving<span id=large>Descendant</span></div></div>");
        for dpr in [1.0,2.0] {
            let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut doc = renderer.load_html_vp(&fixture("10%"),800.0,180.0);
            let mut actual = tiny_skia::Pixmap::new((800.0*dpr) as u32,(180.0*dpr) as u32).unwrap();
            renderer.render(&mut doc,&mut actual,dpr);
            for needle in ["Receiving","Descendant"] {
                let recorded = widths(&renderer,needle);
                assert!(!recorded.is_empty(),"{display}: {needle} must paint");
                assert!(recorded.iter().all(|width| (*width-6.0).abs()<0.0001),
                    "receiving IFC, not originating container or descendant: {display}/{needle}: {recorded:?}");
            }
            let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut reference = fresh.load_html_vp(&fixture("6px"),800.0,180.0);
            let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
            fresh.render(&mut reference,&mut expected,dpr);
            let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                .enumerate().find(|(_, (a,b))| a != b)
                .map(|(index,(a,b))| (index % actual.width() as usize,index / actual.width() as usize,a,b));
            assert!(difference.is_none(),"{display}/DPR{dpr}: {difference:?}");
        }
    }
}

fn assert_pixels_equal(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap, context: &str) {
    assert_eq!((actual.width(),actual.height()),(expected.width(),expected.height()));
    let difference = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
        .enumerate().find(|(_, (a,b))| a != b)
        .map(|(index,(a,b))| (index % actual.width() as usize,index / actual.width() as usize,a,b));
    assert!(difference.is_none(),"{context}: {difference:?}");
}

#[test]
fn decoration_owner_percentage_declaring_em_rem_components_survive_inherit_and_warm_mutation() {
    for mode in ["inline", "flex", "inherit"] {
        for (value,percent,root_relative) in [
            ("1em",0.0,false), ("1rem",0.0,true),
            ("calc(10% + 1em)",0.1,false), ("calc(10% + 1rem)",0.1,true),
        ] {
            for dpr in [1.0,2.0] {
                let fixture = |source_font:u32, root_font:u32, source_value:&str, child_value:&str| {
                    let display = if mode == "flex" { "display:flex" } else { "display:block" };
                    let line = if mode == "inherit" { "none" } else { "underline" };
                    let child_line = if mode == "inherit" { "underline" } else { "none" };
                    format!("<!doctype html><html id=root><style>html{{font-size:{root_font}px}}body{{margin:0;background:white;\
                        font-family:'Rune Cache Fixture'}}#source{{{display};font-size:{source_font}px;line-height:100px;\
                        text-decoration-line:{line};text-decoration-color:red;text-decoration-skip-ink:none;\
                        text-decoration-thickness:{source_value}}}#child{{font-size:60px;\
                        text-decoration-line:{child_line};text-decoration-color:red;text-decoration-skip-ink:none;\
                        text-decoration-thickness:{child_value}}}</style><div id=source><span id=child>Declared</span></div>")
                };
                let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
                let mut doc = renderer.load_html_vp(&fixture(20,10,value,"inherit"),600.0,160.0);
                let source = doc.get_element_by_id("source").unwrap();
                let root = doc.get_element_by_id("root").unwrap();
                for (source_font,root_font) in [(20,10),(30,12),(20,10)] {
                    doc.set_style_property(source,"font-size",&format!("{source_font}px"));
                    doc.set_style_property(root,"font-size",&format!("{root_font}px"));
                    let engine = renderer.layout_engine();
                    engine.viewport_h = 160.0;
                    engine.layout(&mut doc,600.0);
                    let receiver = if mode == "inline" { source_font as f32 } else { 60.0 };
                    let absolute = if root_relative { root_font as f32 } else { source_font as f32 };
                    let expected_width = absolute + percent*receiver;
                    for id in [source,doc.get_element_by_id("child").unwrap()] {
                        let style = &doc.get_node(id).unwrap().style;
                        assert!(!style.box_.text_decoration_thickness.has_font_relative(),
                            "{mode}/{value}: relative font component escaped declaring cascade: {:?}",style.box_.text_decoration_thickness);
                        let resolved = style.box_.text_decoration_thickness.resolve_vp(60.0,60.0,root_font as f32,600.0,160.0);
                        assert!((resolved-(absolute+percent*60.0)).abs()<0.0001,
                            "computed source/inherited component: {mode}/{value}: {resolved}");
                    }
                    let mut actual = tiny_skia::Pixmap::new((600.0*dpr) as u32,(160.0*dpr) as u32).unwrap();
                    renderer.render(&mut doc,&mut actual,dpr);
                    let recorded = widths(&renderer,"Declared");
                    assert!(!recorded.is_empty());
                    assert!(recorded.iter().all(|width| (*width-expected_width).abs()<0.0001),
                        "{mode}/{value}/font{source_font}/root{root_font}: {recorded:?}, expected {expected_width}");
                    let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
                    let fixed = format!("{expected_width}px");
                    let mut reference = fresh.load_html_vp(&fixture(source_font,root_font,&fixed,&fixed),600.0,160.0);
                    let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
                    fresh.render(&mut reference,&mut expected,dpr);
                    assert_pixels_equal(&actual,&expected,&format!("{mode}/{value}/font{source_font}/root{root_font}/DPR{dpr}"));
                }
            }
        }
    }
}

#[test]
fn decoration_owner_percentage_computation_fast_defaults_do_not_resolve_or_allocate() {
    use crate::css::property_defs::{decoration_thickness_needs_computation,finalize_decoration_thickness};
    for value in [CssLength::Auto,CssLength::Zero,CssLength::Px(2.0),CssLength::Percent(10.0)] {
        let mut style = ComputedStyle::default();
        style.box_.text_decoration_thickness = value;
        let before = style.clone();
        assert!(style.rare.is_none());
        assert!(!decoration_thickness_needs_computation(&style));
        finalize_decoration_thickness(&mut style,&|_| panic!("fast values must not invoke resolver"));
        assert_eq!(style,before);
        assert!(style.rare.is_none());
    }
}

#[test]
fn decoration_owner_percentage_cached_hover_active_use_each_declaring_font() {
    use crate::dom::HtmlEventType;
    let mut fonts = cache_test_font_system(false);
    let mut font_style = ComputedStyle::default();
    font_style.font.font_family = "'Rune Cache Fixture'".into();
    let ch = font_relative_ratios(&mut fonts,&font_style).ch.unwrap();
    for (unit,ratio) in [("em",1.0),("ch",ch)] {
    let fixture = |reference:Option<f32>| {
        let value = |percent:u32| reference.map(|value|format!("{value}px"))
            .unwrap_or_else(||format!("calc({percent}% + 1{unit})"));
        format!("<!doctype html><style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}\
            #owner{{font-size:20px;line-height:100px;text-decoration:underline {} red;text-decoration-skip-ink:none}}\
            #owner:hover{{font-size:30px;text-decoration-thickness:{}}}\
            #owner:active{{font-size:40px;text-decoration-thickness:{}}}\
            #child{{font-size:60px}}#off{{height:60px}}</style>\
            <div id=owner><span id=child>State</span></div><div id=off></div>",value(10),value(20),value(30))
    };
    for dpr in [1.0,2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(cache_test_font_system(false)));
        let doc = renderer.load_html_vp(&fixture(None),600.0,220.0);
        let mut frame = crate::frame::EngineFrame::new(doc,600.0,220.0);
        frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
        frame.set_device_pixel_ratio(dpr);
        frame.update_frame();
        for (target,event,expected_width) in [
            ("off",HtmlEventType::MouseMove,2.0+20.0*ratio),
            ("owner",HtmlEventType::MouseMove,6.0+30.0*ratio),
            ("owner",HtmlEventType::MouseDown,12.0+40.0*ratio),
            ("owner",HtmlEventType::MouseUp,6.0+30.0*ratio),
            ("off",HtmlEventType::MouseMove,2.0+20.0*ratio),
        ] {
            let id = frame.doc.get_element_by_id(target).unwrap();
            let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
            frame.doc.process_mouse_event(event,(rect.x+4.0,rect.y+4.0),0);
            let update = frame.update_frame_detailed();
            if update.rebuild_display_list { renderer.invalidate_display_list(); }
            else if update.paint_only_display_list_rebuild { renderer.invalidate_paint_only_display_list(); }
            let mut actual = tiny_skia::Pixmap::new((600.0*dpr) as u32,(220.0*dpr) as u32).unwrap();
            renderer.render(&mut frame.doc,&mut actual,dpr);
            let recorded = widths(&renderer,"State");
            assert!(!recorded.is_empty());
            assert!(recorded.iter().all(|width| (*width-expected_width).abs()<0.0001),
                "{target}/{event:?}: {recorded:?}, expected {expected_width}");
            let mut fresh = Box::new(crate::Renderer::from_font_system(cache_test_font_system(false)));
            let mut cold = fresh.load_html_vp(&fixture(Some(expected_width)),600.0,220.0);
            cold.hovered_box = frame.doc.hovered_box;
            cold.active_box = frame.doc.active_box;
            cold.focused_box = frame.doc.focused_box;
            cold.keyboard_focus = frame.doc.keyboard_focus;
            cold.style_dirty = true;
            crate::css::cascade::mark_layout_subtree_dirty(&mut cold.root);
            let mut reference = crate::frame::EngineFrame::new(cold,600.0,220.0);
            reference.engine.font_system = Some(&mut fresh.font_system as *mut _);
            reference.set_device_pixel_ratio(dpr);
            reference.update_frame();
            let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
            fresh.render(&mut reference.doc,&mut expected,dpr);
            assert_pixels_equal(&actual,&expected,&format!("cached {target}/{event:?}/DPR{dpr}"));
        }
    }
    }
}

#[test]
fn decoration_owner_percentage_generated_before_after_compute_their_own_length_components() {
    let fixture = |reference:bool| format!("<!doctype html><style>html{{font-size:10px}}\
        body{{margin:0;background:white;font:20px/100px 'Rune Cache Fixture'}}\
        #generated::before{{content:'Before';font-size:30px;text-decoration:underline {} red;text-decoration-skip-ink:none}}\
        #generated::after{{content:'After';font-size:40px;text-decoration:underline {} red;text-decoration-skip-ink:none}}\
        </style><div id=generated></div>",
        if reference { "33px" } else { "calc(10% + 1em)" },
        if reference { "14px" } else { "calc(10% + 1rem)" });
    for dpr in [1.0,2.0] {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(&fixture(false),600.0,180.0);
        let id = doc.get_element_by_id("generated").unwrap();
        let style = &doc.get_node(id).unwrap().style;
        for (pseudo,font,expected) in [(style.before_style.as_ref(),30.0,33.0),
            (style.after_style.as_ref(),40.0,14.0)] {
            let pseudo = pseudo.expect("generated style must exist");
            assert!(!pseudo.box_.text_decoration_thickness.has_font_relative());
            assert!((pseudo.box_.text_decoration_thickness.resolve_vp(font,font,10.0,600.0,180.0)-expected).abs()<0.0001);
        }
        let mut actual = tiny_skia::Pixmap::new((600.0*dpr) as u32,(180.0*dpr) as u32).unwrap();
        renderer.render(&mut doc,&mut actual,dpr);
        for (needle,expected) in [("Before",33.0),("After",14.0)] {
            let recorded = widths(&renderer,needle);
            assert!(!recorded.is_empty(),"must paint {needle}");
            assert!(recorded.iter().all(|width| (*width-expected).abs()<0.0001),"{needle}: {recorded:?}");
        }
        let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut reference = fresh.load_html_vp(&fixture(true),600.0,180.0);
        let mut expected = tiny_skia::Pixmap::new(actual.width(),actual.height()).unwrap();
        fresh.render(&mut reference,&mut expected,dpr);
        assert_pixels_equal(&actual,&expected,&format!("generated/DPR{dpr}"));
    }
}
