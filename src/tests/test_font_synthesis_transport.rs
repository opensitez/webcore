use super::{DisplayList, PaintCmd};
use webcanvas::fonts::{FontSynthesis, FontSynthesisStyle};

fn build(html: &str) -> DisplayList {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(html, 640.0, 480.0);
    crate::renderer::display_list_builder::build_display_list(&doc.root, 640.0, 480.0)
}

#[test]
fn font_synthesis_transport_preserves_run_shadow_and_marker_styles() {
    let list = build(r#"<!doctype html><style>
        body{font:16px/24px monospace;font-synthesis:none}
        #run{font-synthesis-style:oblique-only;text-shadow:1px 1px red;transform:translateX(2px)}
        li::marker{content:'PolicyMarker';font-synthesis:weight}
        </style><p id=run>PolicyRun</p><ul><li>PolicyItem</li></ul>"#);
    let restricted = FontSynthesis { weight: false, style: FontSynthesisStyle::ObliqueOnly,
        small_caps: false, position: false, upright_oblique: false, size_adjust: None };
    let mut seen = [false; 3];
    for command in &list.commands {
        match command {
            PaintCmd::Text { text, font_synthesis, .. } if text == "PolicyRun" => {
                assert_eq!(*font_synthesis, restricted);
                seen[0] = true;
            }
            PaintCmd::TextShadow { text, font_synthesis, .. } if text == "PolicyRun" => {
                assert_eq!(*font_synthesis, restricted);
                seen[1] = true;
            }
            // The marker paints as a `ListMarker` command or, as a horizontal
            // outside text marker box (highlight r2), as its own text run.
            PaintCmd::ListMarker { text, font_synthesis, .. } | PaintCmd::Text { text, font_synthesis, .. }
                if text == "PolicyMarker" => {
                assert_eq!(*font_synthesis, FontSynthesis { weight: true,
                    style: FontSynthesisStyle::None, small_caps: false, position: false, upright_oblique: false, size_adjust: None });
                seen[2] = true;
            }
            _ => {}
        }
    }
    assert_eq!(seen, [true; 3]);
}

#[test]
fn font_synthesis_transport_keeps_control_and_pseudo_policies_separate() {
    let list = build(r#"<!doctype html><style>
        input{font-synthesis:none}
        input::placeholder{font-synthesis:style}
        #file::file-selector-button{font-synthesis:weight; font-synthesis-style:oblique-only}
        </style><input placeholder='PolicyPlaceholder' value='PolicyValue'><input id=file type=file>"#);
    let none = FontSynthesis { weight: false, style: FontSynthesisStyle::None,
        small_caps: false, position: false, upright_oblique: false, size_adjust: None };
    let mut controls = 0;
    for command in &list.commands {
        let PaintCmd::FormElement { input_type, font_synthesis, value_typography,
            placeholder_typography, file_button_font_synthesis, .. } = command else { continue; };
        assert_eq!(*font_synthesis, none);
        assert_eq!(value_typography.as_ref().unwrap().font_synthesis, none);
        if input_type != "file" {
            assert_eq!(placeholder_typography.as_ref().unwrap().font_synthesis,
                FontSynthesis { style: FontSynthesisStyle::Auto, ..none });
        }
        assert_eq!(*file_button_font_synthesis, if input_type == "file" {
            FontSynthesis { weight: true, style: FontSynthesisStyle::ObliqueOnly, ..none }
        } else { none });
        controls += 1;
    }
    assert_eq!(controls, 2);
}

#[test]
fn font_synthesis_transport_invalidates_retained_command_equality() {
    // Text `::marker` content paints as marker-box text (`PaintCmd::Text`);
    // a `disc` symbol keeps its `ListMarker` command.
    let list = build(r#"<!doctype html><style>
        p{text-shadow:1px 1px red}li.m::marker{content:'Marker'}input::placeholder{color:gray}
        </style><p>Run</p><ul><li class=m>Item</li><li>Disc</li></ul><input placeholder='Placeholder'><input type=file>"#);
    let mut changed = [false; 4];
    for command in &list.commands {
        let mut next = command.clone();
        let (index, policy) = match &mut next {
            PaintCmd::Text { font_synthesis, .. } => (0, font_synthesis),
            PaintCmd::TextShadow { font_synthesis, .. } => (1, font_synthesis),
            PaintCmd::ListMarker { font_synthesis, .. } => (2, font_synthesis),
            PaintCmd::FormElement { font_synthesis, .. } => (3, font_synthesis),
            _ => continue,
        };
        policy.style = FontSynthesisStyle::ObliqueOnly;
        assert_ne!(command, &next);
        changed[index] = true;
        if let PaintCmd::FormElement { .. } = command {
            for pseudo in 0..3 {
                let mut next = command.clone();
                let PaintCmd::FormElement { value_typography, placeholder_typography,
                    file_button_font_synthesis, .. } = &mut next else { unreachable!() };
                let policy = match pseudo {
                    0 => &mut value_typography.as_mut().unwrap().font_synthesis,
                    1 => {
                        let Some(typography) = placeholder_typography.as_mut() else { continue; };
                        &mut typography.font_synthesis
                    }
                    _ => file_button_font_synthesis,
                };
                policy.weight = !policy.weight;
                assert_ne!(command, &next);
            }
        }
    }
    assert_eq!(changed, [true; 4]);
}
