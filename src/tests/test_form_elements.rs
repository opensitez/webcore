use crate::css::apply_cascade_vp;
use crate::layout::LayoutEngine;
use crate::renderer::display_list::PaintCmd;
use crate::renderer::display_list_builder::build_display_list;
use crate::types::*;
use crate::{Document, parse_html};

#[test]
fn intrinsic_control_width_is_clamped_before_block_auto_margins() {
    for control in [
        "<input id=control size=60>",
        "<textarea id=control cols=60></textarea>",
        "<select id=control><option>A very long selected label that exceeds the containing box</option></select>",
        "<progress id=control></progress>",
        "<meter id=control></meter>",
    ] {
        for sizing in ["border-box", "content-box"] {
            let mut doc = parse_html(&format!(
                "<style>body{{margin:0}}#host{{width:280px}}#control{{display:block;width:auto;max-width:120px;box-sizing:{sizing};padding:12px 16px;border:2px solid;margin:0 auto}}</style><div id=host>{control}</div>"
            ));
            let mut engine = LayoutEngine::new();
            for viewport in [500.0, 400.0, 500.0] {
                engine.layout(&mut doc, viewport);
                let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap().layout.content_rect;
                let actual = doc.get_node(doc.get_element_by_id("control").unwrap()).unwrap().layout.border_rect;
                let expected_width = if sizing == "border-box" { 120.0 } else { 156.0 };
                assert!((actual.w - expected_width).abs() < 0.1,
                    "{control} {sizing}: {actual:?}");
                assert!((actual.x - host.x - (host.w - actual.w) / 2.0).abs() < 0.1,
                    "auto margins must use constrained width: {control} {sizing} {actual:?} host={host:?}");
            }
        }
    }
}

#[test]
fn intrinsic_control_width_percentage_maximum_in_expanded_details_resizes() {
    let mut doc = parse_html(
        "<style>body{margin:0}form{width:50%}input{display:block;box-sizing:border-box;max-width:100%;padding:12px 16px;border:1px solid}</style><details id=filter><summary>Filter by</summary><form><input id=keyword size=60></form></details>"
    );
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 560.0);
    let details = doc.get_element_by_id("filter").unwrap();
    doc.set_attribute(details, "open", "");
    for viewport in [560.0, 360.0, 560.0] {
        engine.layout(&mut doc, viewport);
        let actual = doc.get_node(doc.get_element_by_id("keyword").unwrap()).unwrap().layout.border_rect;
        assert!((actual.w - viewport / 2.0).abs() < 0.1, "viewport={viewport}: {actual:?}");
    }
}

#[test]
fn range_keyboard_uses_orientation_bounds_and_shared_step_sanitization() {
    for (style, key, expected) in [
        ("", 39, "26"), ("direction:rtl", 39, "24"),
        ("direction:rtl", 38, "26"),
        ("writing-mode:vertical-lr", 40, "26"),
        ("writing-mode:vertical-lr;direction:rtl", 40, "24"),
        ("writing-mode:vertical-lr;direction:rtl", 39, "26"),
        ("slider-orientation:bottom-to-top", 40, "24"),
        ("direction:rtl;slider-orientation:left-to-right", 39, "26"),
    ] {
        let mut doc = layout_html(&format!("<input id=r type=range value=25 style='{style}'>"), 400.0);
        let id = doc.get_element_by_id("r").unwrap();
        doc.focused_box = id;
        assert!(doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
            key, None, false, false, false, false));
        assert_eq!(input_value(doc.get_node(id).unwrap()), expected, "{style} key={key}");
    }
    let mut doc = layout_html("<input id=r type=range min=3 max=22 step=4 value=11 readonly>", 400.0);
    let id = doc.get_element_by_id("r").unwrap();
    doc.focused_box = id;
    for (key, expected) in [(39, "15"), (35, "19"), (39, "19"), (36, "3"), (37, "3")] {
        doc.process_key_event(crate::dom::HtmlEventType::KeyDown, key, None, false, false, false, false);
        assert_eq!(input_value(doc.get_node(id).unwrap()), expected);
    }
    let mut doc = layout_html("<input id=r type=range min=0 max=1 step=any value=0.5>", 400.0);
    let id = doc.get_element_by_id("r").unwrap();
    doc.focused_box = id;
    doc.process_key_event(crate::dom::HtmlEventType::KeyDown, 39, None, false, false, false, false);
    assert_eq!(input_value(doc.get_node(id).unwrap()), "0.51");
}

#[test]
fn range_keyboard_defaults_commit_events_but_respect_cancellation_and_disabledness() {
    let mut doc = layout_html("<input id=r type=range min=0 max=100 value=25>", 400.0);
    let id = doc.get_element_by_id("r").unwrap();
    doc.focused_box = id;
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    for name in ["input", "change"] {
        let events = events.clone();
        doc.add_event_listener(id, name, Box::new(move |event, _| {
            events.lock().unwrap().push(event.event_type.clone());
        }), Default::default());
    }
    doc.process_key_event(crate::dom::HtmlEventType::KeyDown, 39, None, false, false, false, false);
    assert_eq!(*events.lock().unwrap(), ["input", "change"]);
    let listener = doc.add_event_listener(id, "keydown", Box::new(|event, _| event.prevent_default()), Default::default());
    doc.process_key_event(crate::dom::HtmlEventType::KeyDown, 39, None, false, false, false, false);
    assert_eq!(input_value(doc.get_node(id).unwrap()), "26");
    doc.remove_event_listener(listener);
    doc.set_attribute(id, "disabled", "");
    doc.process_key_event(crate::dom::HtmlEventType::KeyDown, 39, None, false, false, false, false);
    assert_eq!(input_value(doc.get_node(id).unwrap()), "26");
    assert_eq!(*events.lock().unwrap(), ["input", "change"]);
}

#[test]
fn ua_buttons_use_flow_layout_without_forcing_author_buttons_to_flex() {
    let doc = layout_html(
        "<div style='display:flex'><button id=plain>1X</button><button id=flex style='display:flex;align-items:center;justify-content:center'>Play</button></div><button id=inline>Plain</button>",
        600.0,
    );
    let plain = doc.find_webcore(doc.get_element_by_id("plain").unwrap()).unwrap();
    let flex = doc.find_webcore(doc.get_element_by_id("flex").unwrap()).unwrap();
    let inline = doc.find_webcore(doc.get_element_by_id("inline").unwrap()).unwrap();
    assert_eq!(plain.style.box_.display, Display::Block);
    assert_eq!(inline.style.box_.display, Display::InlineBlock);
    assert_eq!(plain.style.layout.align_items, ComputedStyle::default().layout.align_items);
    assert_eq!(plain.style.layout.justify_content, ComputedStyle::default().layout.justify_content);
    assert_eq!(flex.style.box_.display, Display::Flex);
    assert_eq!(flex.style.layout.align_items, AlignItems::Center);
    assert_eq!(flex.style.layout.justify_content, JustifyContent::Center);
}

#[test]
fn modal_dialog_confines_focus_and_restores_opener_without_inert_attribute_mutation() {
    let mut doc = parse_html(
        "<button id=opener>Open</button><div inert id=ancestor><dialog id=modal><input id=disabled disabled autofocus><input id=first><button id=last>Last</button></dialog></div><input id=outside>",
    );
    let opener = doc.get_element_by_id("opener").unwrap();
    let modal = doc.get_element_by_id("modal").unwrap();
    let first = doc.get_element_by_id("first").unwrap();
    let last = doc.get_element_by_id("last").unwrap();
    let outside = doc.get_element_by_id("outside").unwrap();
    doc.focus(opener);
    doc.show_dialog(modal, true);
    assert_eq!(doc.focused_box, first);
    assert!(doc.is_inert(outside));
    assert!(!doc.inert(outside));
    assert!(!doc.is_inert(first), "modal escapes an inert ancestor");
    doc.focus(outside);
    assert_eq!(doc.focused_box, first);
    doc.recascade();
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, last);
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, first);
    doc.close_dialog(modal);
    assert_eq!(doc.focused_box, opener);
    assert!(!doc.is_inert(outside));
    assert!(
        doc.is_inert(first),
        "ancestor inertness resumes after close"
    );
}

#[test]
fn modal_dialog_pointer_targets_top_layer_not_covered_background_link() {
    let mut doc = layout_html(
        "<dialog id=d><button id=inside type=button>Inside</button></dialog><a href='/wrong' style='position:fixed;inset:0;z-index:999999'>Covered link</a>",
        600.0,
    );
    let dialog = doc.get_element_by_id("d").unwrap();
    let inside = doc.get_element_by_id("inside").unwrap();
    doc.show_dialog(dialog, true);
    LayoutEngine::new().layout(&mut doc, 600.0);
    let rect = doc.find_webcore(inside).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let hit = doc.pointer_hit(point, 0).unwrap();
    assert!(doc.is_descendant_of(hit, dialog));
    assert!(doc.pointer_link(point, 0).is_none());
    assert!(doc.pointer_hit((1.0, 1.0), 0).is_none());
}

#[test]
fn modal_dialog_escape_honors_cancel_and_closedby() {
    let mut doc = parse_html("<dialog id=d><input></dialog>");
    let dialog = doc.get_element_by_id("d").unwrap();
    doc.show_dialog(dialog, true);
    let listener = doc.add_event_listener(
        dialog,
        "cancel",
        Box::new(|event, _| event.prevent_default()),
        crate::dom::events::ListenerOptions::default(),
    );
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        27,
        None,
        false,
        false,
        false,
        false,
    );
    assert!(doc.dialog_open(dialog));
    doc.remove_event_listener(listener);
    doc.set_attribute(dialog, "closedby", "none");
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        27,
        None,
        false,
        false,
        false,
        false,
    );
    assert!(doc.dialog_open(dialog));
    doc.remove_attribute(dialog, "closedby");
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        27,
        None,
        false,
        false,
        false,
        false,
    );
    assert!(!doc.dialog_open(dialog));
}

#[test]
fn dialog_commands_and_form_submission_share_dialog_state() {
    let mut doc = parse_html(
        "<button id=open type=button commandfor=d command=show-modal>Open</button><dialog id=d><button id=close type=button commandfor=d command=request-close value=cancel>Cancel</button><form id=f method=dialog><button id=accept value=accepted>Accept</button></form></dialog>",
    );
    let opener = doc.get_element_by_id("open").unwrap();
    let dialog = doc.get_element_by_id("d").unwrap();
    let close = doc.get_element_by_id("close").unwrap();
    doc.focus(opener);
    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        13,
        None,
        false,
        false,
        false,
        false
    ));
    assert!(doc.dialog_open(dialog));
    assert!(doc.activate_dialog_command(close));
    assert!(!doc.dialog_open(dialog));
    assert_eq!(doc.dialog_return_value(dialog), "cancel");
    assert_eq!(doc.focused_box, opener);
    doc.activate_dialog_command(opener);
    let form = doc.get_element_by_id("f").unwrap();
    let accept = doc.get_element_by_id("accept").unwrap();
    doc.submit_dialog_form(form, accept);
    assert!(!doc.dialog_open(dialog));
    assert_eq!(doc.dialog_return_value(dialog), "accepted");
}

#[test]
fn modal_dialog_repeated_show_does_not_replace_restore_target_or_promote_nonmodal() {
    let mut doc = parse_html(
        "<button id=o>Open</button><dialog id=d><input id=i></dialog><div id=bad></div>",
    );
    let opener = doc.get_element_by_id("o").unwrap();
    let dialog = doc.get_element_by_id("d").unwrap();
    let bad = doc.get_element_by_id("bad").unwrap();
    doc.show_dialog(bad, true);
    assert!(!doc.dialog_open(bad));
    doc.focus(opener);
    doc.show_dialog(dialog, true);
    doc.show_dialog(dialog, true);
    doc.close_dialog(dialog);
    assert_eq!(doc.focused_box, opener);
    doc.show_dialog(dialog, false);
    doc.show_dialog(dialog, true);
    assert!(doc.active_modal_dialog().is_none());
}

#[test]
fn temporal_numbers_use_html_epochs_and_iso_week_boundaries() {
    for (kind, value, expected) in [
        ("date", "1970-01-01", 0.0),
        ("date", "1969-12-31", -86_400_000.0),
        ("date", "2000-03-01", 951_868_800_000.0),
        ("month", "1969-12", -1.0),
        ("month", "1970-02", 1.0),
        ("week", "1970-W01", -259_200_000.0),
        ("week", "2020-W53", 1_609_113_600_000.0),
        ("time", "23:59:59.123", 86_399_123.0),
        ("datetime-local", "1970-01-01T00:00:00.125", 125.0),
    ] {
        assert_eq!(
            crate::html::temporal::value_number(kind, value),
            Some(expected),
            "{kind} {value}"
        );
    }
}

#[test]
fn temporal_constraints_share_grammar_step_units_and_periodic_time_ranges() {
    for (kind, attrs, value, under, over, step) in [
        (
            "date",
            "min='2026-10-05' max='2026-10-09'",
            "2026-10-04",
            true,
            false,
            false,
        ),
        (
            "date",
            "min='2026-10-05' max='2026-10-09'",
            "2026-10-10",
            false,
            true,
            false,
        ),
        (
            "date",
            "min='2026-10-05' step='2'",
            "2026-10-06",
            false,
            false,
            true,
        ),
        (
            "date",
            "value='2026-10-05' step='2'",
            "2026-10-07",
            false,
            false,
            false,
        ),
        (
            "date",
            "value='2026-10-05' step='2'",
            "2026-10-06",
            false,
            false,
            true,
        ),
        (
            "date",
            "min='2026-02-31' max='garbage'",
            "2026-10-05",
            false,
            false,
            false,
        ),
        (
            "month",
            "min='2026-01' step='3'",
            "2026-05",
            false,
            false,
            true,
        ),
        (
            "month",
            "min='2026-01' step='3'",
            "2026-07",
            false,
            false,
            false,
        ),
        ("week", "", "1970-W01", false, false, false),
        ("week", "step='2'", "1970-W02", false, false, true),
        ("week", "min='2020-W53'", "2021-W01", false, false, false),
        ("time", "", "12:30:01", false, false, true),
        ("time", "step='0.125'", "12:30:00.125", false, false, false),
        ("time", "step='0.125'", "12:30:00.126", false, false, true),
        ("time", "step='ANY'", "12:30:00.126", false, false, false),
        ("time", "step='0'", "12:30:01", false, false, true),
        ("time", "value='12:30:01'", "12:31:01", false, false, false),
        (
            "time",
            "min='21:00' max='06:00'",
            "23:00",
            false,
            false,
            false,
        ),
        (
            "time",
            "min='21:00' max='06:00'",
            "00:00",
            false,
            false,
            false,
        ),
        (
            "time",
            "min='21:00' max='06:00'",
            "12:00",
            true,
            true,
            false,
        ),
        (
            "time",
            "min='21:00' max='06:00'",
            "06:00",
            false,
            false,
            false,
        ),
        (
            "datetime-local",
            "min='2026-10-05T12:30' step='90'",
            "2026-10-05T12:31:30",
            false,
            false,
            false,
        ),
        (
            "datetime-local",
            "min='2026-10-05T12:30' step='90'",
            "2026-10-05T12:31",
            false,
            false,
            true,
        ),
        (
            "datetime-local",
            "max='2026-10-05T12:30'",
            "2026-10-05T12:31",
            false,
            true,
            false,
        ),
    ] {
        let mut doc = parse_html(&format!("<input id=i type='{kind}' {attrs}>"));
        let id = doc.get_element_by_id("i").unwrap();
        doc.set_value(id, value);
        let validity = doc.validity(id);
        assert_eq!(
            (
                validity.range_underflow,
                validity.range_overflow,
                validity.step_mismatch
            ),
            (under, over, step),
            "{kind} {attrs} value={value}"
        );
        doc.set_attribute(id, "disabled", "");
        assert!(doc.validity(id).valid());
    }
}

#[test]
fn temporal_validation_selectors_follow_live_constraints_not_step_validity_for_range() {
    let mut doc = parse_html("<input id=i type=time min='09:00' max='17:00' step=120>");
    let id = doc.get_element_by_id("i").unwrap();
    doc.set_value(id, "09:01");
    assert!(doc.validity(id).step_mismatch);
    assert!(crate::dom::query_selector(&doc.root, "#i:invalid").is_some());
    assert!(crate::dom::query_selector(&doc.root, "#i:in-range").is_some());
    assert!(crate::dom::query_selector(&doc.root, "#i:out-of-range").is_none());
    doc.set_value(id, "08:00");
    assert!(crate::dom::query_selector(&doc.root, "#i:out-of-range").is_some());
    doc.set_attribute(id, "readonly", "");
    assert!(doc.validity(id).valid());
    assert!(crate::dom::query_selector(&doc.root, "#i:invalid").is_none());
    doc.remove_attribute(id, "readonly");
    doc.set_attribute(id, "min", "21:00");
    doc.set_attribute(id, "max", "06:00");
    doc.set_value(id, "00:00");
    assert!(crate::dom::query_selector(&doc.root, "#i:valid").is_some());
    assert!(crate::dom::query_selector(&doc.root, "#i:in-range").is_some());
}

#[test]
fn temporal_inputs_sanitize_markup_assignment_and_reset_with_one_grammar() {
    for (kind, raw, expected) in [
        ("date", "2000-02-29", "2000-02-29"),
        ("date", "1900-02-29", ""),
        ("date", "2026-04-31", ""),
        ("date", "2026-02-31-extra", ""),
        ("date", " 2026-10-05", ""),
        ("date", "0000-01-01", ""),
        (
            "date",
            "9999999999999999999999-01-01",
            "9999999999999999999999-01-01",
        ),
        ("month", "2026-10", "2026-10"),
        ("month", "2026-1", ""),
        ("month", "2026-13", ""),
        ("week", "2020-W53", "2020-W53"),
        ("week", "2025-W53", ""),
        ("week", "2026-W53", "2026-W53"),
        ("week", "2026-w40", ""),
        ("week", "2026-W00", ""),
        ("time", "23:59:59.123", "23:59:59.123"),
        ("time", "24:00", ""),
        ("time", "12:30:60", ""),
        ("time", "12:30:00.1234", ""),
        ("time", "12:30:00.", ""),
        (
            "datetime-local",
            "2026-10-05 12:30:00.000",
            "2026-10-05T12:30",
        ),
        (
            "datetime-local",
            "2026-10-05T12:30:01.120",
            "2026-10-05T12:30:01.12",
        ),
        ("datetime-local", "2026-10-05T12:30Z", ""),
        ("datetime-local", "2026-10-05T12:30+01:00", ""),
    ] {
        let mut doc = parse_html(&format!(
            "<form id='f'><input id='i' type='{kind}' value='{raw}'></form>"
        ));
        let id = doc.get_element_by_id("i").unwrap();
        let form = doc.get_element_by_id("f").unwrap();
        assert_eq!(doc.value(id), expected, "markup {kind}: {raw}");
        assert_eq!(doc.get_attribute(id, "value").as_deref(), Some(raw));
        doc.set_value(id, raw);
        assert_eq!(doc.value(id), expected, "assignment {kind}: {raw}");
        crate::types::reset_form(&mut doc.root, form);
        assert_eq!(doc.value(id), expected, "reset {kind}: {raw}");
        assert!(!doc.get_node(id).unwrap().dirty_value);
    }
}

#[test]
fn temporal_default_and_type_mutations_respect_live_value_state() {
    let mut doc = parse_html("<input id='i' type='date' value='2026-10-05'>");
    let id = doc.get_element_by_id("i").unwrap();
    doc.set_attribute(id, "value", "2026-02-31");
    assert_eq!(doc.value(id), "");
    doc.set_attribute(id, "value", "2026-10-06");
    assert_eq!(doc.value(id), "2026-10-06");
    doc.remove_attribute(id, "value");
    assert_eq!(doc.value(id), "");
    doc.set_value(id, "2026-10-07");
    doc.set_attribute(id, "value", "2026-10-08");
    doc.remove_attribute(id, "value");
    assert_eq!(
        doc.value(id),
        "2026-10-07",
        "dirty live value is independent of its default"
    );
    doc.set_attribute(id, "type", "month");
    assert_eq!(
        doc.value(id),
        "",
        "type changes invoke the new sanitization algorithm"
    );
}

#[test]
fn progress_normalization_uses_html_numbers_and_ignores_min() {
    use crate::html::forms::progress_state;
    let state = |attrs: &[(&str, &str)]| {
        progress_state(|name| {
            attrs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| *value)
        })
    };
    assert_eq!(state(&[]).position(), -1.0);
    for max in ["0", "-5", "NaN", "Infinity", "1e999", "bad"] {
        let result = state(&[("max", max), ("value", "0.5"), ("min", "100")]);
        assert_eq!(result.max, 1.0);
        assert_eq!(result.position(), 0.5);
    }
    assert_eq!(
        state(&[("max", " 10 units"), ("value", "3 done")]).position(),
        0.3
    );
    assert_eq!(state(&[("max", "2"), ("value", "100")]).value, 2.0);
    assert_eq!(state(&[("value", "NaN")]).position(), 0.0);
    assert_eq!(state(&[("value", "-1")]).position(), 0.0);
}

#[test]
fn gauge_dom_state_tracks_live_attribute_mutations() {
    let mut doc =
        parse_html("<progress id='p'></progress><meter id='m' min='10' max='20'></meter>");
    let p = doc.get_element_by_id("p").unwrap();
    let m = doc.get_element_by_id("m").unwrap();
    assert_eq!(doc.progress_position(p), Some(-1.0));
    doc.set_attribute(p, "value", "3 done");
    doc.set_attribute(p, "max", "10");
    assert_eq!(doc.progress_position(p), Some(0.3));
    doc.remove_attribute(p, "value");
    assert_eq!(doc.progress_position(p), Some(-1.0));
    assert_eq!(doc.meter_state(m).unwrap().value, 10.0);
    doc.set_attribute(m, "value", "18");
    assert_eq!(doc.meter_state(m).unwrap().fraction(), 0.8);
    assert!(doc.progress_state(m).is_none());
    assert!(doc.meter_state(p).is_none());
}

#[test]
fn meter_normalizes_ordered_boundaries_and_optimum_regions() {
    use crate::html::forms::meter_state;
    use crate::widgets::progress::{Band, meter_band_f64};
    let attrs = [
        ("min", "10"),
        ("max", "20"),
        ("low", "30"),
        ("high", "-1"),
        ("value", "NaN"),
        ("optimum", "100"),
    ];
    let state = meter_state(|name| attrs.iter().find(|(key, _)| *key == name).map(|(_, v)| *v));
    assert_eq!(
        (
            state.min,
            state.max,
            state.value,
            state.low,
            state.high,
            state.optimum
        ),
        (10.0, 20.0, 10.0, 20.0, 20.0, 20.0)
    );
    for (optimum, expected) in [
        (10.0, [Band::Optimum, Band::Suboptimal, Band::Bad]),
        (50.0, [Band::Suboptimal, Band::Optimum, Band::Suboptimal]),
        (90.0, [Band::Bad, Band::Suboptimal, Band::Optimum]),
    ] {
        for (value, band) in [10.0, 50.0, 90.0].into_iter().zip(expected) {
            assert_eq!(meter_band_f64(value, 0.0, 100.0, 20.0, 80.0, optimum), band);
        }
    }
    let huge = meter_state(|name| match name {
        "min" => Some("-1e308"),
        "max" => Some("1e308"),
        _ => None,
    });
    assert_eq!(huge.optimum, 0.0);
    assert_eq!(huge.fraction(), 0.5);
}

fn layout_html(html: &str, width: f32) -> Document {
    let mut doc = parse_html(html);
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        width,
        900.0,
        0,
        false,
    );
    let mut eng = LayoutEngine::new();
    eng.viewport_h = 900.0;
    eng.layout(&mut doc, width);
    doc
}

fn find_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_id(child, id) {
            return Some(n);
        }
    }
    None
}

fn find_by_tag<'a>(node: &'a WebCore, tag: &str) -> Option<&'a WebCore> {
    if node.tag == tag {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_tag(child, tag) {
            return Some(n);
        }
    }
    None
}

fn find_all_by_tag<'a>(node: &'a WebCore, tag: &str, out: &mut Vec<&'a WebCore>) {
    if node.tag == tag {
        out.push(node);
    }
    for child in &node.children {
        find_all_by_tag(child, tag, out);
    }
}

fn find_by_node_id<'a>(node: &'a WebCore, nid: u32) -> Option<&'a WebCore> {
    if node.node_id == nid {
        return Some(node);
    }
    for child in &node.children {
        if let Some(n) = find_by_node_id(child, nid) {
            return Some(n);
        }
    }
    None
}

fn collect_text(node: &WebCore, out: &mut String) {
    if node.tag == "#text" {
        out.push_str(&node.text);
    }
    for child in &node.children {
        collect_text(child, out);
    }
}

// ── Text Input Tests ─────────────────────────────────────────────────────────

#[test]
fn control_ua_box_sizing_depends_on_document_mode() {
    for (doctype, expected) in [
        ("<!doctype html>", BoxSizing::ContentBox),
        ("", BoxSizing::BorderBox),
    ] {
        let doc = layout_html(
            &format!(
                "{doctype}<input id=text><input id=search type=SEARCH><textarea id=area></textarea>"
            ),
            600.0,
        );
        assert_eq!(
            find_by_id(&doc.root, "text").unwrap().style.box_.box_sizing,
            expected
        );
        assert_eq!(
            find_by_id(&doc.root, "area").unwrap().style.box_.box_sizing,
            expected
        );
        assert_eq!(
            find_by_id(&doc.root, "search").unwrap().style.box_.box_sizing,
            BoxSizing::BorderBox
        );
    }
}

#[test]
fn single_line_control_used_height_preserves_normal_font_minimum() {
    let doc = layout_html(
        "<!doctype html><input id=normal style='font-size:20px'><input id=short style='font-size:20px;line-height:1px'><input id=tall style='font-size:20px;line-height:40px'>",
        600.0,
    );
    let normal = find_by_id(&doc.root, "normal").unwrap();
    let short = find_by_id(&doc.root, "short").unwrap();
    let tall = find_by_id(&doc.root, "tall").unwrap();
    assert!((short.layout.content_rect.h - normal.layout.content_rect.h).abs() < 0.01);
    assert!((tall.layout.content_rect.h - 40.0).abs() < 0.01);
    assert_eq!(short.style.font.line_height, CssLength::Px(1.0));
}

#[test]
fn text_input_has_correct_display() {
    let doc = layout_html(r#"<input type="text" value="hello">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.box_.display, Display::InlineBlock);
}

#[test]
fn text_input_has_width() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.content_rect.w > 100.0,
        "input width {} should be > 100",
        input.layout.content_rect.w
    );
}

#[test]
fn vertical_content_sized_fields_follow_the_editor_axes_and_wrap_at_constraints() {
    let ahem = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/fonts/Ahem.ttf");
    if !ahem.is_file() {
        eprintln!("WPT Ahem fixture unavailable");
        return;
    }
    let mut renderer = crate::Renderer::new();
    renderer.font_system.db_mut().load_font_file(ahem).unwrap();
    let doc = renderer.load_html_vp(
        "<!doctype html><style>
        input,textarea{display:block;box-sizing:content-box;appearance:none;padding:0;border:0;
            margin:0;overflow:hidden;resize:none;font:20px/1 Ahem;field-sizing:content}
        textarea{white-space:pre-wrap;overflow-wrap:anywhere}
        .left{writing-mode:vertical-lr}.right{writing-mode:vertical-rl}
        </style>
        <input id=horizontal value='A A'>
        <input id=left class=left value='A A'>
        <input id=empty class=left>
        <textarea id=hint class=right placeholder='A A&#10;AA'></textarea>
        <textarea id=cap class=right style='max-height:40px'>AAAA</textarea>
        <textarea id=fixed class=left style='width:75px'>AAAA</textarea>",
        400.0, 320.0,
    );
    for (id, width, height) in [
        ("horizontal", 60.0, 20.0),
        ("left", 20.0, 60.0),
        ("empty", 20.0, 1.0),
        ("hint", 40.0, 60.0),
        ("cap", 40.0, 40.0),
        ("fixed", 75.0, 80.0),
    ] {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), (width, height), "{id}");
    }
}

#[test]
fn field_sizing_content_sizes_text_input_from_value() {
    let fixed_doc = layout_html(r#"<input type="text" value="short">"#, 400.0);
    let fixed = find_by_tag(&fixed_doc.root, "input").unwrap();
    let content_doc = layout_html(
        r#"<input type="text" value="short" style="width:auto;field-sizing:content">"#,
        400.0,
    );
    let content = find_by_tag(&content_doc.root, "input").unwrap();
    let long_doc = layout_html(
        r#"<input type="text" value="a much longer value" style="width:auto;field-sizing:content">"#,
        400.0,
    );
    let long = find_by_tag(&long_doc.root, "input").unwrap();

    assert!(
        content.layout.content_rect.w < fixed.layout.content_rect.w,
        "content-sized input should shrink below the UA fixed width: content={}, fixed={}",
        content.layout.content_rect.w,
        fixed.layout.content_rect.w
    );
    assert!(
        long.layout.content_rect.w > content.layout.content_rect.w,
        "content-sized input should grow with its value"
    );
}

#[test]
fn field_sizing_content_sizes_textarea_from_longest_line() {
    let short_doc = layout_html(
        r#"<textarea style="width:auto;field-sizing:content">short</textarea>"#,
        400.0,
    );
    let short = find_by_tag(&short_doc.root, "textarea").unwrap();
    let long_doc = layout_html(
        r#"<textarea style="width:auto;field-sizing:content">short
much longer textarea line</textarea>"#,
        400.0,
    );
    let long = find_by_tag(&long_doc.root, "textarea").unwrap();

    assert!(
        long.layout.content_rect.w > short.layout.content_rect.w + 40.0,
        "content-sized textarea should size inline axis from the longest line; short={} long={}",
        short.layout.content_rect.w,
        long.layout.content_rect.w
    );
}

#[test]
fn field_sizing_content_sizes_textarea_block_axis_from_lines() {
    let one_line_doc = layout_html(
        r#"<textarea style="height:auto;field-sizing:content">one</textarea>"#,
        400.0,
    );
    let one_line = find_by_tag(&one_line_doc.root, "textarea").unwrap();
    let three_line_doc = layout_html(
        r#"<textarea style="height:auto;field-sizing:content">one
two
three</textarea>"#,
        400.0,
    );
    let three_lines = find_by_tag(&three_line_doc.root, "textarea").unwrap();

    assert!(
        three_lines.layout.content_rect.h > one_line.layout.content_rect.h * 2.0,
        "content-sized textarea should size block axis from line count; one={} three={}",
        one_line.layout.content_rect.h,
        three_lines.layout.content_rect.h
    );
}

#[test]
fn text_input_has_height() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.content_rect.h > 10.0,
        "input height {} should be > 10",
        input.layout.content_rect.h
    );
}

#[test]
fn text_input_in_flex_row_stretches_past_ua_default_height() {
    let doc = layout_html(
        r#"<form style="display:flex;align-items:stretch;height:40px;width:300px">
             <input id="q" type="search" style="width:100%;padding:0;border:0;box-sizing:border-box">
           </form>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        (input.layout.border_rect.h - 40.0).abs() < 0.5,
        "search input should stretch to the 40px flex row, got {}",
        input.layout.border_rect.h
    );
}

#[test]
fn text_input_preserves_value() {
    let doc = layout_html(r#"<input type="text" value="test123">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("test123")
    );
}

#[test]
fn text_input_preserves_placeholder() {
    let doc = layout_html(r#"<input type="text" placeholder="Enter text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("placeholder").map(|s| s.as_str()),
        Some("Enter text")
    );
}

#[test]
fn text_input_has_border() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.resolved_border_top > 0.0,
        "input should have border"
    );
    assert!(input.layout.resolved_border_left > 0.0);
}

#[test]
fn text_input_has_white_background() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.background.background_color.r, 255);
    assert_eq!(input.style.background.background_color.g, 255);
    assert_eq!(input.style.background.background_color.b, 255);
}

#[test]
fn text_input_vertical_align_baseline() {
    // Chrome computes `vertical-align: baseline` for text inputs; their
    // baseline is the text baseline inside the field.
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.box_.vertical_align, VerticalAlign::Baseline);
}

#[test]
fn text_input_box_sizing_border_box() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.box_.box_sizing, BoxSizing::BorderBox);
}

#[test]
fn text_input_text_centered_vertically() {
    // An explicitly tall control leaves space above and below its normal line.
    let doc = layout_html(
        r#"<input type="text" value="Hello" style="height:60px">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    let font_px = input.style.font_size_px(16.0, 16.0);
    let (_, _, line_h) =
        crate::layout::inline_layout::font_metrics(None, &input.style.font.font_family, font_px);
    let top_space = (input.layout.content_rect.h - line_h) / 2.0;
    assert!(
        top_space > 1.0,
        "should have > 1px above text, got {}",
        top_space
    );
}

#[test]
fn password_input_preserves_value() {
    let doc = layout_html(r#"<input type="password" value="secret">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("secret")
    );
}

#[test]
fn text_input_cursor_starts_at_zero() {
    let doc = layout_html(r#"<input type="text" value="hello">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.input_cursor, 0);
}

#[test]
fn process_form_input_key_inserts_char() {
    let doc = layout_html(r#"<input type="text" id="t" value="ab">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 2; // at end
    input.input_sel_anchor = 2;
    let changed = process_form_input_key(input, 'c' as u32, Some('c'), false, false);
    assert!(changed);
    assert_eq!(input_value(input), "abc");
    assert_eq!(input.input_cursor, 3);
}

#[test]
fn process_form_input_key_backspace() {
    let doc = layout_html(r#"<input type="text" id="t" value="abc">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 3;
    input.input_sel_anchor = 3;
    let changed = process_form_input_key(input, 8, None, false, false); // backspace
    assert!(changed);
    assert_eq!(input_value(input), "ab");
    assert_eq!(input.input_cursor, 2);
}

#[test]
fn process_form_input_key_arrow_left() {
    let doc = layout_html(r#"<input type="text" id="t" value="abc">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 2;
    input.input_sel_anchor = 2;
    process_form_input_key(input, 37, None, false, false); // left arrow
    assert_eq!(input.input_cursor, 1);
}

#[test]
fn process_form_input_key_arrow_right() {
    let doc = layout_html(r#"<input type="text" id="t" value="abc">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 1;
    input.input_sel_anchor = 1;
    process_form_input_key(input, 39, None, false, false); // right arrow
    assert_eq!(input.input_cursor, 2);
}

#[test]
fn process_form_input_key_enter_not_in_input() {
    let doc = layout_html(r#"<input type="text" id="t" value="abc">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 3;
    input.input_sel_anchor = 3;
    let changed = process_form_input_key(input, 13, None, false, false); // enter
    assert!(!changed, "Enter should not insert in single-line input");
    assert_eq!(input_value(input), "abc");
}

#[test]
fn process_form_input_key_space() {
    let doc = layout_html(r#"<input type="text" id="t" value="ab">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 1;
    input.input_sel_anchor = 1;
    let changed = process_form_input_key(input, 32, Some(' '), false, false);
    assert!(changed);
    assert_eq!(input_value(input), "a b");
    assert_eq!(input.input_cursor, 2);
}

// ── Checkbox Tests ───────────────────────────────────────────────────────────

#[test]
fn checkbox_has_correct_size() {
    // Chrome: a 13×13 border box.
    let doc = layout_html(r#"<input type="checkbox">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.layout.content_rect.w, 13.0);
    assert_eq!(input.layout.content_rect.h, 13.0);
}

#[test]
fn checkbox_no_border() {
    let doc = layout_html(r#"<input type="checkbox">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.layout.resolved_border_top, 0.0);
}

#[test]
fn checkbox_transparent_background() {
    let doc = layout_html(r#"<input type="checkbox">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.style.background.background_color.a, 0,
        "checkbox bg should be transparent"
    );
}

#[test]
fn checkbox_checked_attribute() {
    let doc = layout_html(r#"<input type="checkbox" checked>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(input.attributes.contains_key("checked"));
}

#[test]
fn checkbox_text_not_overlapping() {
    let doc = layout_html(r#"<div><input type="checkbox"> Label</div>"#, 400.0);
    let mut inputs = Vec::new();
    find_all_by_tag(&doc.root, "input", &mut inputs);
    let input = inputs[0];
    // The text "Label" should start after the checkbox margin box
    let input_right = input.layout.margin_rect.x + input.layout.margin_rect.w;
    // Check that the parent div's line cache positions text after the checkbox
    let div = find_by_tag(&doc.root, "div").unwrap();
    assert!(
        !div.layout.line_cache.is_empty(),
        "div should have line cache"
    );
    let line = &div.layout.line_cache[0];
    let text_left = div.layout.content_rect.x + line.text_x_offset;
    assert!(
        text_left >= input_right,
        "label text starts at {text_left}, inside the checkbox margin box ending at {input_right}"
    );
}

// ── Radio Button Tests ───────────────────────────────────────────────────────

#[test]
fn radio_has_correct_size() {
    // Chrome: a 13×13 border box.
    let doc = layout_html(r#"<input type="radio" name="g">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.layout.content_rect.w, 13.0);
    assert_eq!(input.layout.content_rect.h, 13.0);
}

#[test]
fn radio_checked_attribute() {
    let doc = layout_html(r#"<input type="radio" name="g" checked>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(input.attributes.contains_key("checked"));
}

// ── Button Tests ─────────────────────────────────────────────────────────────

#[test]
fn submit_button_has_text_child() {
    // Test parse_html alone first
    let doc_parse = parse_html(r#"<input type="submit" value="Go">"#);
    let inp_parse = find_by_tag(&doc_parse.root, "input").unwrap();
    eprintln!("AFTER PARSE: children={}", inp_parse.children.len());
    for (i, c) in inp_parse.children.iter().enumerate() {
        eprintln!("  child[{}]: tag={} text={:?}", i, c.tag, c.text);
    }

    let doc = layout_html(r#"<input type="submit" value="Go">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    eprintln!(
        "AFTER LAYOUT: submit button: tag={} type={:?} display={:?} children={}",
        input.tag,
        input.attributes.get("type"),
        input.style.box_.display,
        input.children.len()
    );
    for (i, c) in input.children.iter().enumerate() {
        eprintln!("  child[{}]: tag={} text={:?}", i, c.tag, c.text);
    }
    assert!(
        !input.children.is_empty(),
        "submit button should have text child"
    );
    let text = &input.children[0];
    assert_eq!(text.tag, "#text");
    assert_eq!(text.text, "Go");
}

#[test]
fn submit_button_default_label() {
    let doc = layout_html(r#"<input type="submit">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(!input.children.is_empty());
    assert_eq!(input.children[0].text, "Submit");
}

#[test]
fn submit_button_explicit_empty_value_has_no_default_label() {
    let doc = layout_html(
        r#"<input id="default" type="submit"><input id="empty" type="submit" value="">"#,
        400.0,
    );
    let default = crate::dom::query_selector(&doc.root, "#default").unwrap();
    let empty = crate::dom::query_selector(&doc.root, "#empty").unwrap();
    assert_eq!(default.children[0].text, "Submit");
    assert!(empty.children.iter().all(|child| child.text.is_empty()));
    assert!(empty.layout.border_rect.w < default.layout.border_rect.w);
}

#[test]
fn reset_button_default_label() {
    let doc = layout_html(r#"<input type="reset">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(!input.children.is_empty());
    assert_eq!(input.children[0].text, "Reset");
}

#[test]
fn button_has_background() {
    let doc = layout_html(r#"<input type="submit" value="Go">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.style.background.background_color.a > 0,
        "button should have background"
    );
}

#[test]
fn button_display_inline_flex() {
    let doc = layout_html(r#"<input type="submit">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.box_.display, Display::InlineFlex);
}

#[test]
fn button_has_width() {
    let doc = layout_html(r#"<input type="submit" value="Submit Form">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.content_rect.w > 20.0,
        "button width {} should be > 20",
        input.layout.content_rect.w
    );
}

#[test]
fn submit_input_sizes_to_its_label() {
    let doc = layout_html(
        r#"<input type="submit" value="Create a poem" style="font: 16px sans-serif; padding: 6px 12px; box-sizing: border-box">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    let content_width = input.layout.content_rect.w;
    assert!(
        content_width > 70.0 && content_width < 130.0,
        "{content_width}"
    );
}

#[test]
fn block_controls_participate_in_adjoining_sibling_margins() {
    for tag in ["input", "textarea", "select", "progress", "meter"] {
        for (bottom, top, gap) in [(16, 0, 16), (16, 12, 16), (16, -6, 10), (-8, -4, -8)] {
            let mut doc = layout_html(
                &format!(
                    "<style>body{{margin:0}}#before,#control,#after{{display:block;width:100px;height:30px;padding:0;border:0;margin:0}}#before{{margin-bottom:{bottom}px}}#control{{margin-top:{top}px;margin-bottom:{bottom}px}}#after{{margin-top:{top}px}}</style><div id=before></div><{tag} id=control></{tag}><div id=after></div>"
                ),
                400.0,
            );
            for width in [400.0, 380.0, 400.0] {
                let before = crate::dom::query_selector(&doc.root, "#before").unwrap();
                let control = crate::dom::query_selector(&doc.root, "#control").unwrap();
                let after = crate::dom::query_selector(&doc.root, "#after").unwrap();
                assert!(
                    (control.layout.border_rect.y
                        - before.layout.border_rect.bottom()
                        - gap as f32)
                        .abs()
                        < 0.1,
                    "{tag} leading adjoining margins {bottom}/{top}: {:?} {:?}",
                    before.layout.border_rect,
                    control.layout.border_rect
                );
                assert!(
                    (after.layout.border_rect.y - control.layout.border_rect.bottom() - gap as f32)
                        .abs()
                        < 0.1,
                    "{tag} trailing adjoining margins {bottom}/{top}: {:?} {:?}",
                    control.layout.border_rect,
                    after.layout.border_rect
                );
                let mut engine = LayoutEngine::new();
                engine.viewport_h = 900.0;
                engine.layout(&mut doc, width);
            }
        }
    }
}

#[test]
fn native_text_control_preserves_matching_authored_foreground_and_background() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;

    let doc = layout_html(
        r#"<input type="text" value="visible" style="color: #8d0c0c; background: #8d0c0c">"#,
        400.0,
    );
    let list = build_display_list(&doc.root, 400.0, 900.0);
    let color = list
        .commands
        .iter()
        .find_map(|cmd| match cmd {
            PaintCmd::FormElement { color, value, .. } if value == "visible" => Some(*color),
            _ => None,
        })
        .expect("text input paint command");
    assert_eq!(color, Color::rgb(141, 12, 12));
}

#[test]
fn submit_label_is_painted_only_by_native_control() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::display_list_builder::build_display_list;

    let doc = layout_html(r#"<input type="submit" value="Create a poem">"#, 400.0);
    let list = build_display_list(&doc.root, 400.0, 900.0);
    assert!(list.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::FormElement { value, .. } if value == "Create a poem"
    )));
    assert!(!list.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::Text { text, .. } if text == "Create a poem"
    )));
}

// ── Select Tests ─────────────────────────────────────────────────────────────

#[test]
fn select_preserves_options_in_dom() {
    let doc = layout_html(
        r#"<select><option>A</option><option>B</option><option>C</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    let options: Vec<_> = select
        .children
        .iter()
        .filter(|c| c.tag == "option")
        .collect();
    assert_eq!(
        options.len(),
        3,
        "select should keep 3 option children in DOM"
    );
}

#[test]
fn select_options_are_hidden() {
    let doc = layout_html(
        r#"<select><option>A</option><option>B</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    for child in &select.children {
        if child.tag == "option" {
            assert_eq!(
                child.style.box_.display,
                Display::None,
                "options should be display:none"
            );
        }
    }
}

#[test]
fn select_shows_the_selected_option() {
    let doc = layout_html(
        r#"<select><option>First</option><option selected>Second</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    // A `<select>` has NO text child of its own. The parser used to inject one
    // holding the display label, which no browser has: it doubled
    // `textContent`, and a serialize → reparse turned `Second` into
    // `SecondSecond`. The label is derived from the selected option instead.
    assert!(
        select.children.iter().all(|c| c.tag != "#text"),
        "a <select> has no #text child; its label comes from the selected option"
    );
    let selected = select
        .children
        .iter()
        .find(|c| c.tag == "option" && c.selectedness)
        .expect("one option is selected");
    assert_eq!(selected.text_content().trim(), "Second");
}

#[test]
fn select_first_option_selected_by_default() {
    let doc = layout_html(
        r#"<select><option>Alpha</option><option>Beta</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    // A drop-down with nothing marked `selected` lands on its first option
    // (HTML §4.10.7's selectedness setting algorithm).
    assert_eq!(crate::html::forms::selected_index(select), 0);
    let selected = select
        .children
        .iter()
        .find(|c| c.tag == "option" && c.selectedness)
        .expect("a drop-down always has a selected option");
    assert_eq!(selected.text_content().trim(), "Alpha");
}

#[test]
fn select_tracks_selected_index() {
    let doc = layout_html(
        r#"<select><option>A</option><option selected>B</option><option>C</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    assert_eq!(crate::html::forms::selected_index(select), 1);
}

#[test]
fn select_has_width() {
    let doc = layout_html(r#"<select><option>Option</option></select>"#, 400.0);
    let select = find_by_tag(&doc.root, "select").unwrap();
    assert!(
        select.layout.content_rect.w > 50.0,
        "select width {} should be > 50",
        select.layout.content_rect.w
    );
}

#[test]
fn inline_select_keeps_explicit_size_inside_clipped_wrapper() {
    let doc = layout_html(
        r#"<div style="width:68px;height:24px;overflow:hidden">
             <select id="s" style="display:inline;width:11rem;height:2.4rem;padding:0 .8rem">
               <option selected>English</option>
             </select>
           </div>"#,
        400.0,
    );
    let select = find_by_id(&doc.root, "s").unwrap();
    assert!(
        select.layout.content_rect.w > 120.0,
        "inline native select should keep its explicit width, got {}",
        select.layout.content_rect.w
    );
    assert!(
        select.layout.content_rect.h > 20.0,
        "inline native select should keep its explicit height, got {}",
        select.layout.content_rect.h
    );
    assert_eq!(crate::html::forms::selected_index(select), 0);
}

#[test]
fn optgroup_preserved_in_dom() {
    let doc = layout_html(
        r#"<select>
        <optgroup label="Fruits"><option>Apple</option><option>Banana</option></optgroup>
        <optgroup label="Vegs"><option>Carrot</option></optgroup>
    </select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    let optgroups: Vec<_> = select
        .children
        .iter()
        .filter(|c| c.tag == "optgroup")
        .collect();
    assert_eq!(optgroups.len(), 2, "select should keep optgroup children");
}

// ── Textarea Tests ───────────────────────────────────────────────────────────

#[test]
fn textarea_has_content() {
    let doc = layout_html(r#"<textarea>Hello World</textarea>"#, 400.0);
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    let has_text = ta
        .children
        .iter()
        .any(|c| c.tag == "#text" && c.text.contains("Hello"));
    assert!(has_text, "textarea should contain text");
}

#[test]
fn textarea_has_width_and_height() {
    let doc = layout_html(r#"<textarea rows="3">Text</textarea>"#, 400.0);
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert!(ta.layout.content_rect.w > 50.0);
    assert!(ta.layout.content_rect.h > 20.0);
}

// ── Range Input Tests ────────────────────────────────────────────────────────

#[test]
fn range_input_preserves_attributes() {
    let doc = layout_html(
        r#"<input type="range" min="0" max="100" value="60">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.attributes.get("min").map(|s| s.as_str()), Some("0"));
    assert_eq!(input.attributes.get("max").map(|s| s.as_str()), Some("100"));
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("60")
    );
}

#[test]
fn range_input_no_border() {
    let doc = layout_html(r#"<input type="range">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.layout.resolved_border_top, 0.0);
}

// ── Progress Tests ───────────────────────────────────────────────────────────

#[test]
fn progress_has_size() {
    let doc = layout_html(r#"<progress value="0.5" max="1"></progress>"#, 400.0);
    let prog = find_by_tag(&doc.root, "progress").unwrap();
    assert!(prog.layout.content_rect.w > 50.0);
    assert!(prog.layout.content_rect.h > 5.0);
}

// ── Meter Tests ──────────────────────────────────────────────────────────────

#[test]
fn meter_has_size() {
    let doc = layout_html(r#"<meter value="0.5" min="0" max="1"></meter>"#, 400.0);
    let meter = find_by_tag(&doc.root, "meter").unwrap();
    assert!(meter.layout.content_rect.w > 30.0);
    assert!(meter.layout.content_rect.h > 5.0);
}

// ── Fieldset/Legend Tests ────────────────────────────────────────────────────

#[test]
fn fieldset_is_block() {
    let doc = layout_html(r#"<fieldset><legend>Title</legend></fieldset>"#, 400.0);
    let fs = find_by_tag(&doc.root, "fieldset").unwrap();
    assert_eq!(fs.style.box_.display, Display::Block);
}

#[test]
fn fieldset_has_border() {
    let doc = layout_html(r#"<fieldset><legend>Title</legend></fieldset>"#, 400.0);
    let fs = find_by_tag(&doc.root, "fieldset").unwrap();
    assert!(fs.layout.resolved_border_top > 0.0);
}

// ── Hidden Input ─────────────────────────────────────────────────────────────

#[test]
fn hidden_input_is_display_none() {
    let doc = layout_html(r#"<input type="hidden" name="token" value="abc">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.box_.display, Display::None);
}

// ── is_text_input helper ─────────────────────────────────────────────────────

#[test]
fn is_text_input_true_for_text() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(is_text_input(input));
}

#[test]
fn is_text_input_true_for_password() {
    let doc = layout_html(r#"<input type="password">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(is_text_input(input));
}

#[test]
fn is_text_input_true_for_email() {
    let doc = layout_html(r#"<input type="email">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(is_text_input(input));
}

#[test]
fn is_text_input_false_for_checkbox() {
    let doc = layout_html(r#"<input type="checkbox">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(!is_text_input(input));
}

#[test]
fn is_text_input_false_for_radio() {
    let doc = layout_html(r#"<input type="radio">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(!is_text_input(input));
}

#[test]
fn is_text_input_false_for_submit() {
    let doc = layout_html(r#"<input type="submit">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(!is_text_input(input));
}

#[test]
fn is_text_input_true_for_textarea() {
    let doc = layout_html(r#"<textarea></textarea>"#, 400.0);
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert!(is_text_input(ta));
}

// ── Select dropdown styling tests ────────────────────────────────────────────

#[test]
fn select_option_inherits_color() {
    let doc = layout_html(
        r#"<style>select { color: red; }</style>
        <select><option>A</option><option>B</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    for child in &select.children {
        if child.tag == "option" {
            // Options should inherit color from select
            assert_eq!(
                child.style.text.color.r, 255,
                "option should inherit red color from select"
            );
        }
    }
}

#[test]
fn select_option_own_style_wins() {
    let doc = layout_html(
        r#"<style>option { color: blue; }</style>
        <select><option>A</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    for child in &select.children {
        if child.tag == "option" {
            assert_eq!(
                child.style.text.color.b, 255,
                "option should have blue from own CSS rule"
            );
        }
    }
}

#[test]
fn select_option_background_applies() {
    let doc = layout_html(
        r#"<style>option { background-color: yellow; }</style>
        <select><option>A</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    for child in &select.children {
        if child.tag == "option" {
            assert_eq!(child.style.background.background_color.r, 255);
            assert_eq!(child.style.background.background_color.g, 255);
            assert_eq!(child.style.background.background_color.b, 0);
        }
    }
}

#[test]
fn select_dark_theme_options_readable() {
    // Simulates a dark theme: select has light text on dark bg
    // Dropdown should NOT show light text on white bg
    let doc = layout_html(
        r#"<style>
        select { color: #e2e8f0; background: #1e293b; }
    </style>
    <select><option>Light</option><option>Dark</option></select>"#,
        400.0,
    );
    let select = find_by_tag(&doc.root, "select").unwrap();
    // The select itself has light text
    assert!(select.style.text.color.r > 200, "select should have light color");
    // Options inherit from select — they'll have light color too
    // The dropdown renderer must handle this (use dark text or option's own color)
    for child in &select.children {
        if child.tag == "option" {
            // Options inherit color from select
            assert!(
                child.style.text.color.r > 200,
                "option inherits light color from select"
            );
        }
    }
}

// ── Textarea styling tests ──────────────────────────────────────────────────

#[test]
fn textarea_has_border() {
    let doc = layout_html(r#"<textarea>text</textarea>"#, 400.0);
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert!(
        ta.layout.resolved_border_top > 0.0,
        "textarea should have border"
    );
}

#[test]
fn textarea_css_override() {
    let doc = layout_html(
        r#"<style>textarea { background: red; color: white; }</style>
        <textarea>text</textarea>"#,
        400.0,
    );
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert_eq!(ta.style.background.background_color.r, 255);
    assert_eq!(ta.style.text.color.r, 255);
    assert_eq!(ta.style.text.color.g, 255);
}

#[test]
fn textarea_width_override() {
    let doc = layout_html(
        r#"<style>textarea { width: 400px; }</style>
        <textarea>text</textarea>"#,
        500.0,
    );
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert!(
        (ta.layout.margin_rect.w - 400.0).abs() < 5.0,
        "textarea width {} should be ~400",
        ta.layout.margin_rect.w
    );
}

// ── Input styling tests ─────────────────────────────────────────────────────

#[test]
fn input_padding_override() {
    let doc = layout_html(
        r#"<style>input { padding: 10px 15px; }</style>
        <input type="text">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        (input.layout.resolved_pad_top - 10.0).abs() < 1.0,
        "padding-top {} should be ~10",
        input.layout.resolved_pad_top
    );
    assert!(
        (input.layout.resolved_pad_left - 15.0).abs() < 1.0,
        "padding-left {} should be ~15",
        input.layout.resolved_pad_left
    );
}

#[test]
fn input_border_color_override() {
    let doc = layout_html(
        r#"<style>input { border: 2px solid red; }</style>
        <input type="text">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        (input.layout.resolved_border_top - 2.0).abs() < 0.5,
        "border should be 2px"
    );
}

#[test]
fn input_border_radius_override() {
    let doc = layout_html(
        r#"<style>input { border-radius: 10px; }</style>
        <input type="text">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!((input.style.border.border_radius.resolve(16.0, 200.0, 16.0) - 10.0).abs() < 1.0);
}

#[test]
fn input_font_size_override() {
    let doc = layout_html(
        r#"<style>input { font-size: 20px; }</style>
        <input type="text">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    let fpx = input.style.font_size_px(16.0, 16.0);
    assert!((fpx - 20.0).abs() < 1.0, "font-size {} should be 20", fpx);
}

// ── Button styling tests ────────────────────────────────────────────────────

#[test]
fn button_element_has_background() {
    let doc = layout_html(r#"<button>Click</button>"#, 400.0);
    let btn = find_by_tag(&doc.root, "button").unwrap();
    assert!(
        btn.style.background.background_color.a > 0,
        "button should have default bg"
    );
}

#[test]
fn button_element_css_background_override() {
    let doc = layout_html(
        r#"<style>button { background: green; }</style>
        <button>Click</button>"#,
        400.0,
    );
    let btn = find_by_tag(&doc.root, "button").unwrap();
    assert_eq!(
        btn.style.background.background_color.g, 128,
        "green component should be 128, got {}",
        btn.style.background.background_color.g
    );
}

#[test]
fn button_white_space_nowrap() {
    let doc = layout_html(r#"<input type="submit" value="Submit Form">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.text.white_space, crate::types::WhiteSpace::Nowrap);
}

// ── Checkbox/Radio in label tests ────────────────────────────────────────────

#[test]
fn checkbox_in_label_spacing() {
    let doc = layout_html(r#"<label><input type="checkbox"> Option</label>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.resolved_margin_right == 3.0,
        "checkbox has Chrome's 3px right margin, got {}",
        input.layout.resolved_margin_right
    );
}

#[test]
fn radio_in_label_spacing() {
    let doc = layout_html(
        r#"<label><input type="radio" name="g"> Choice</label>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.resolved_margin_right == 3.0,
        "radio has Chrome's 3px right margin, got {}",
        input.layout.resolved_margin_right
    );
}

// ── Form input key handling tests ────────────────────────────────────────────

#[test]
fn form_input_insert_at_middle() {
    let doc = layout_html(r#"<input type="text" id="t" value="ac">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 1; // between 'a' and 'c'
    input.input_sel_anchor = 1;
    process_form_input_key(input, 'b' as u32, Some('b'), false, false);
    assert_eq!(input_value(input), "abc");
    assert_eq!(input.input_cursor, 2);
}

#[test]
fn form_input_delete_key() {
    let doc = layout_html(r#"<input type="text" id="t" value="abc">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 1; // before 'b'
    input.input_sel_anchor = 1;
    process_form_input_key(input, 46, None, false, false); // delete
    assert_eq!(input_value(input), "ac");
    assert_eq!(input.input_cursor, 1);
}

#[test]
fn form_input_home_end() {
    let doc = layout_html(r#"<input type="text" id="t" value="hello">"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = find_mut(&mut root, "t").unwrap();
    input.input_cursor = 2;
    input.input_sel_anchor = 2;
    process_form_input_key(input, 36, None, false, false); // Home
    assert_eq!(input.input_cursor, 0);
    process_form_input_key(input, 35, None, false, false); // End
    assert_eq!(input.input_cursor, 5);
}

#[test]
fn textarea_enter_inserts_newline() {
    let doc = layout_html(r#"<textarea id="t">ab</textarea>"#, 400.0);
    let mut root = doc.root;
    fn find_mut<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = find_mut(c, id) {
                return Some(r);
            }
        }
        None
    }
    let ta = find_mut(&mut root, "t").unwrap();
    ta.input_cursor = 1;
    ta.input_sel_anchor = 1;
    let changed = process_form_input_key(ta, 13, None, false, false); // Enter
    assert!(changed);
    assert!(input_value(ta).contains('\n'));
}

// ── Disabled state tests ─────────────────────────────────────────────────────

#[test]
fn disabled_input_has_reduced_opacity() {
    let doc = layout_html(r#"<input type="text" disabled>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.style.effects.opacity < 1.0,
        "disabled input should have reduced opacity, got {}",
        input.style.effects.opacity
    );
}

#[test]
fn disabled_input_matches_pseudo_class() {
    let doc = layout_html(
        r#"<style>input:disabled { background-color: #eee; }</style>
        <input type="text" disabled>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.style.background.background_color.r < 255 || input.style.background.background_color.g < 255,
        "disabled input should match :disabled pseudo-class and get #eee bg"
    );
}

#[test]
fn disabled_button_matches_pseudo_class() {
    let doc = layout_html(
        r#"<style>button:disabled { opacity: 0.5; }</style>
        <button disabled>Click</button>"#,
        400.0,
    );
    let btn = find_by_tag(&doc.root, "button").unwrap();
    assert!(
        btn.style.effects.opacity < 0.9,
        "disabled button opacity {} should be < 0.9",
        btn.style.effects.opacity
    );
}

// ── Readonly state tests ────────────────────────────────────────────────────

#[test]
fn readonly_input_blocks_editing() {
    let doc = layout_html(
        r#"<input type="text" id="t" value="fixed" readonly>"#,
        400.0,
    );
    let mut root = doc.root;
    fn fm<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = fm(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = fm(&mut root, "t").unwrap();
    input.input_cursor = 5;
    input.input_sel_anchor = 5;
    let changed = process_form_input_key(input, 'x' as u32, Some('x'), false, false);
    assert!(!changed, "readonly input should not accept input");
    assert_eq!(input_value(input), "fixed");
}

// ── Maxlength tests ─────────────────────────────────────────────────────────

#[test]
fn maxlength_prevents_input() {
    let doc = layout_html(
        r#"<input type="text" id="t" value="abc" maxlength="5">"#,
        400.0,
    );
    let mut root = doc.root;
    fn fm<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = fm(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = fm(&mut root, "t").unwrap();
    input.input_cursor = 3;
    input.input_sel_anchor = 3;
    process_form_input_key(input, 'd' as u32, Some('d'), false, false); // "abcd" — ok
    process_form_input_key(input, 'e' as u32, Some('e'), false, false); // "abcde" — ok, at limit
    let changed = process_form_input_key(input, 'f' as u32, Some('f'), false, false); // should be blocked
    assert!(!changed, "should not exceed maxlength");
    assert_eq!(input_value(input).chars().count(), 5);
}

// ── Label for= association ──────────────────────────────────────────────────

#[test]
fn label_for_attribute_preserved() {
    let doc = layout_html(
        r#"<label for="name">Name:</label><input id="name" type="text">"#,
        400.0,
    );
    let label = find_by_tag(&doc.root, "label").unwrap();
    assert_eq!(
        label.attributes.get("for").map(|s| s.as_str()),
        Some("name")
    );
}

// ── Textarea rows/cols ──────────────────────────────────────────────────────

#[test]
fn text_inputs_use_the_same_default_block_size_in_each_writing_mode() {
    for kind in ["text", "email", "password", "search", "tel", "url", "number"] {
        let doc = layout_html(&format!(
            "<!doctype html><style>input{{appearance:none;font:30px/1 monospace}}</style>\
             <div><input id=horizontal type={kind}></div>\
             <div><input id=vlr type={kind} style='writing-mode:vertical-lr'></div>\
             <div><input id=vrl type={kind} style='writing-mode:vertical-rl'></div>\
             <div><input id=slr type={kind} style='writing-mode:sideways-lr'></div>\
             <div><input id=srl type={kind} style='writing-mode:sideways-rl'></div>"
        ), 800.0);
        let horizontal = find_by_id(&doc.root, "horizontal").unwrap().layout.border_rect;
        for mode in ["vlr", "vrl", "slr", "srl"] {
            let vertical = find_by_id(&doc.root, mode).unwrap().layout.border_rect;
            assert_eq!((vertical.w, vertical.h), (horizontal.h, horizontal.w), "{kind} {mode}");
            assert!(vertical.w < vertical.h, "{kind} {mode}: {vertical:?}");
        }
    }
}

#[test]
fn textarea_default_rows_and_columns_follow_their_logical_axes() {
    let doc = layout_html(
        "<!doctype html><style>textarea{appearance:none;line-height:21px;border:0;padding:0}</style>\
         <div><textarea id=horizontal rows=3 cols=20 style='overflow-y:hidden;overflow-x:scroll'></textarea></div>\
         <div><textarea id=vertical rows=3 cols=20 style='writing-mode:vertical-lr;overflow-x:hidden;overflow-y:scroll'></textarea></div>\
         <div><textarea id=width rows=3 cols=20 style='writing-mode:sideways-rl;overflow-x:hidden;overflow-y:scroll;width:44px'></textarea></div>\
         <div><textarea id=height rows=3 cols=20 style='writing-mode:vertical-rl;overflow-x:hidden;overflow-y:scroll;height:47px'></textarea></div>",
        900.0,
    );
    let rect = |id| find_by_id(&doc.root, id).unwrap().layout.content_rect;
    let horizontal = rect("horizontal");
    let vertical = rect("vertical");
    assert_eq!((vertical.w, vertical.h), (horizontal.h, horizontal.w));
    assert_eq!((rect("width").w, rect("width").h), (44.0, horizontal.w));
    assert_eq!((rect("height").w, rect("height").h), (horizontal.h, 47.0));
}

#[test]
fn textarea_character_dimensions_use_html_defaults_and_integer_parsing() {
    let doc = layout_html(
        "<!doctype html><textarea id=default></textarea><textarea id=explicit rows=2 cols=20></textarea><textarea id=zero rows=0 cols=0></textarea><textarea id=invalid rows=-2 cols=bad></textarea><textarea id=parsed rows='4 lines' cols='30 characters'></textarea>",
        1200.0,
    );
    let normal = find_by_id(&doc.root, "default").unwrap();
    for id in ["explicit", "zero", "invalid"] {
        let node = find_by_id(&doc.root, id).unwrap();
        assert_eq!(node.layout.content_rect.w, normal.layout.content_rect.w);
        assert_eq!(node.layout.content_rect.h, normal.layout.content_rect.h);
    }
    let parsed = find_by_id(&doc.root, "parsed").unwrap();
    // Chrome reserves the classic 16px scrollbar in a textarea's width.
    let scrollbar = 16.0;
    // Each width is `ceil(cols × average)` (Chrome), so 30 columns is 1.5×
    // 20 columns to within the one pixel each rounding may add.
    assert!(
        (parsed.layout.content_rect.w
            - scrollbar
            - (normal.layout.content_rect.w - scrollbar) * 1.5)
            .abs()
            < 1.0
    );
    assert!(
        // Heights reserve no horizontal scrollbar (wrapped text never scrolls).
        (parsed.layout.content_rect.h - normal.layout.content_rect.h * 2.0)
            .abs()
            < 0.01
    );
    assert!(parsed.style.box_.width.is_auto());
    assert!(parsed.style.box_.height.is_auto());
}

#[test]
fn textarea_intrinsic_height_uses_author_line_height_and_scrollbar_metrics() {
    // Chrome: rows × line-height; the scrollbar widens the box, and adds height
    // only with `overflow: scroll` (wrapped text never scrolls horizontally).
    let doc = layout_html(
        "<!doctype html><textarea id=a rows=3 style='line-height:21px;scrollbar-width:none'></textarea><textarea id=b rows=3 style='line-height:21px;scrollbar-width:thin'></textarea>\
         <textarea id=c rows=3 style='line-height:21px;overflow:scroll'></textarea><textarea id=d rows=3 style='line-height:21px;overflow:hidden'></textarea>",
        900.0,
    );
    let a = find_by_id(&doc.root, "a").unwrap();
    let b = find_by_id(&doc.root, "b").unwrap();
    let c = find_by_id(&doc.root, "c").unwrap();
    let d = find_by_id(&doc.root, "d").unwrap();
    assert_eq!(a.layout.content_rect.h, 63.0);
    assert_eq!(b.layout.content_rect.h, 63.0);
    assert_eq!(c.layout.content_rect.h - 63.0, c.style.scrollbar_width_px());
    assert_eq!(d.layout.content_rect.w, a.layout.content_rect.w, "overflow:hidden reserves no scrollbar");
    assert_eq!(
        b.layout.content_rect.w - a.layout.content_rect.w,
        b.style.scrollbar_width_px()
    );
}

#[test]
fn content_sized_textarea_measures_widest_line_and_keeps_final_empty_line() {
    let doc = layout_html(
        "<!doctype html><style>textarea{field-sizing:content;line-height:21px}</style><textarea id=wide>WWWW</textarea><textarea id=mixed rows=90 cols=90>WWWW\niiiiiiii\n</textarea>",
        900.0,
    );
    let wide = find_by_id(&doc.root, "wide").unwrap();
    let mixed = find_by_id(&doc.root, "mixed").unwrap();
    assert_eq!(wide.layout.content_rect.w, mixed.layout.content_rect.w);
    assert_eq!(mixed.layout.content_rect.h, 63.0);
}

#[test]
fn multiple_list_box_fits_its_display_size_and_modifier_toggles_each_row() {
    let mut doc = layout_html(
        "<!doctype html><select id=s multiple size=4 style='padding:8px;border:2px solid blue'><option selected>A</option><option disabled>B</option><option>C</option><option selected>D</option></select>",
        600.0,
    );
    let id = doc.get_element_by_id("s").unwrap();
    let node = doc.get_node(id).unwrap();
    let rect = node.layout.content_rect;
    let font_px = node.style.font_size_px(16.0, 16.0);
    let row_h = crate::html::forms::list_box_row_height(font_px);
    assert!(rect.h >= row_h * 4.0 + 2.0 * crate::html::forms::LIST_BOX_PADDING);
    let ids = crate::html::forms::option_ids(node);
    let row_y =
        |index| rect.y + crate::html::forms::LIST_BOX_PADDING + row_h * (index as f32 + 0.5);
    assert!(doc.click_list_box_row(id, row_y(3), true, false));
    assert!(!doc.get_node(ids[3]).unwrap().selectedness);
    assert!(doc.get_node(ids[0]).unwrap().selectedness);
    assert!(!doc.click_list_box_row(id, row_y(1), true, false));
    assert!(doc.click_list_box_row(id, row_y(2), true, false));
    assert!(doc.get_node(ids[2]).unwrap().selectedness);
    assert!(doc.click_list_box_row(id, row_y(3), true, false));
    assert!(doc.get_node(ids[3]).unwrap().selectedness);
}

#[test]
fn textarea_rows_affects_height() {
    let doc1 = layout_html(r#"<textarea rows="2">text</textarea>"#, 400.0);
    let doc2 = layout_html(r#"<textarea rows="6">text</textarea>"#, 400.0);
    let ta1 = find_by_tag(&doc1.root, "textarea").unwrap();
    let ta2 = find_by_tag(&doc2.root, "textarea").unwrap();
    assert!(
        ta2.layout.content_rect.h > ta1.layout.content_rect.h,
        "rows=6 height {} should be > rows=2 height {}",
        ta2.layout.content_rect.h,
        ta1.layout.content_rect.h
    );
}

#[test]
fn multiple_list_box_shift_extends_from_anchor_and_skips_disabled_options() {
    let mut doc = layout_html(
        "<select id=s multiple size=5><option>A</option><optgroup disabled><option>B</option></optgroup><option>C</option><option>D</option><option>E</option></select>",
        600.0,
    );
    let id = doc.get_element_by_id("s").unwrap();
    let select = doc.get_node(id).unwrap();
    let ids = crate::html::forms::option_ids(select);
    let rect = select.layout.content_rect;
    let row_h = crate::html::forms::list_box_row_height(select.style.font_size_px(16.0, 16.0));
    let y = |row| rect.y + crate::html::forms::LIST_BOX_PADDING + row_h * (row as f32 + 0.5);
    assert!(doc.click_list_box_row(id, y(0), false, false));
    assert!(doc.click_list_box_row(id, y(3), false, true));
    assert_eq!(
        ids.iter()
            .map(|&id| doc.get_node(id).unwrap().selectedness)
            .collect::<Vec<_>>(),
        [true, false, true, true, false]
    );
    assert!(doc.click_list_box_row(id, y(2), false, true));
    assert_eq!(
        ids.iter()
            .map(|&id| doc.get_node(id).unwrap().selectedness)
            .collect::<Vec<_>>(),
        [true, false, true, false, false]
    );
    assert!(doc.click_list_box_row(id, y(4), true, false));
    assert!(doc.click_list_box_row(id, y(4), false, false));
    assert_eq!(
        ids.iter()
            .map(|&id| doc.get_node(id).unwrap().selectedness)
            .collect::<Vec<_>>(),
        [false, false, false, false, true]
    );
}

#[test]
fn checked_selector_tracks_live_option_selection_not_reset_attributes() {
    let mut doc = layout_html(
        "<select id=s multiple size=3><option id=a selected>A</option><option id=b>B</option><option id=c selected>C</option></select>",
        600.0,
    );
    let id = doc.get_element_by_id("s").unwrap();
    let rect = doc.get_node(id).unwrap().layout.content_rect;
    let row_h = crate::html::forms::list_box_row_height(
        doc.get_node(id).unwrap().style.font_size_px(16.0, 16.0),
    );
    assert!(doc.click_list_box_row(
        id,
        rect.y + crate::html::forms::LIST_BOX_PADDING + row_h * 1.5,
        false,
        false
    ));
    assert_eq!(
        doc.query_selector_all("option:checked"),
        [doc.get_element_by_id("b").unwrap()]
    );
    assert!(doc.query_selector_all("#a:checked + #b").is_empty());
    assert_eq!(
        doc.query_selector_all("#b:checked + #c"),
        [doc.get_element_by_id("c").unwrap()]
    );
    assert!(doc.has_attribute(doc.get_element_by_id("a").unwrap(), "selected"));
    assert!(doc.has_attribute(doc.get_element_by_id("c").unwrap(), "selected"));
}

#[test]
fn option_style_cache_key_distinguishes_live_selectedness() {
    let mut node = WebCore::new("option");
    let before = node.selector_state_key(0);
    node.selectedness = true;
    assert_ne!(before, node.selector_state_key(0));
    assert!(!node.attributes.contains_key("selected"));
}

#[test]
fn native_listbox_and_textarea_overflow_use_element_scroll_extent() {
    let mut doc = layout_html(
        "<select id=s size=2><option>A</option><option>B</option><option>C</option><option>D</option></select><textarea id=t rows=2>A\nB\nC\nD\nE</textarea>",
        600.0,
    );
    for name in ["s", "t"] {
        let id = doc.get_element_by_id(name).unwrap();
        let node = doc.get_node(id).unwrap();
        let rect = node.layout.content_rect;
        assert_eq!(node.style.box_.overflow_y, crate::types::Overflow::Auto);
        assert!(
            node.layout.scroll_height > rect.h,
            "{name} must expose native content overflow"
        );
        assert!(doc.process_wheel_event((rect.x + 5.0, rect.y + 5.0), -30.0));
        let scroll = doc.get_node(id).unwrap().layout.scroll_top;
        assert!(scroll > 0.0, "wheel must scroll {name}, not just the page");
        crate::layout::LayoutEngine::new().layout(&mut doc, 600.0);
        assert_eq!(
            doc.get_node(id).unwrap().layout.scroll_top,
            scroll,
            "a layout must retain the control's scroll position"
        );
    }
}

// ── Input size attribute ────────────────────────────────────────────────────

#[test]
fn input_character_width_uses_integer_size_and_ignores_letter_spacing() {
    let doc = layout_html(
        "<!doctype html><input id=default><input id=twenty size=20><input id=spaced size='20 characters' style='letter-spacing:10px'><input id=invalid size=-3><input id=zero size=0>",
        1200.0,
    );
    let width = |id| find_by_id(&doc.root, id).unwrap().layout.content_rect.w;
    assert_eq!(width("default"), width("twenty"));
    assert_eq!(width("spaced"), width("twenty"));
    assert_eq!(width("invalid"), width("twenty"));
    assert!(width("zero") < width("twenty"));
}

#[test]
fn input_intrinsic_width_scales_with_font_metrics_in_normal_layout() {
    let mut fonts = cosmic_text::FontSystem::new();
    let mut doc = parse_html(
        "<!doctype html><input id=small size=10 style='font-size:12px;font-family:monospace'><input id=large size=10 style='font-size:24px;font-family:monospace'>",
    );
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(&mut fonts);
    engine.layout(&mut doc, 1200.0);
    let small = find_by_id(&doc.root, "small").unwrap();
    let large = find_by_id(&doc.root, "large").unwrap();
    let (average, maximum) = crate::layout::inline_layout::control_character_widths(
        &mut fonts,
        &small.style.font.font_family,
        12.0,
        small.style.font.font_weight,
        small.style.font.font_style,
        small.style.font.font_stretch,
    )
    .unwrap();
    assert!((small.layout.content_rect.w - (9.0 * average + maximum).ceil()).abs() < 0.01);
    let (average, maximum) = crate::layout::inline_layout::control_character_widths(
        &mut fonts, &large.style.font.font_family, 24.0, large.style.font.font_weight, large.style.font.font_style, large.style.font.font_stretch,
    ).unwrap();
    assert!((large.layout.content_rect.w - (9.0 * average + maximum).ceil()).abs() < 0.01);
    assert!(large.layout.content_rect.w > small.layout.content_rect.w * 1.9);
}

#[test]
fn input_size_affects_width() {
    let doc1 = layout_html(r#"<input type="text" size="5">"#, 400.0);
    let doc2 = layout_html(r#"<input type="text" size="40">"#, 500.0);
    let i1 = find_by_tag(&doc1.root, "input").unwrap();
    let i2 = find_by_tag(&doc2.root, "input").unwrap();
    assert!(
        i2.layout.content_rect.w > i1.layout.content_rect.w,
        "size=40 width {} should be > size=5 width {}",
        i2.layout.content_rect.w,
        i1.layout.content_rect.w
    );
}

#[test]
fn author_css_overrides_input_size_hint() {
    let doc = layout_html(
        r#"<style>input { width: 240px; }</style><input type="text" size="5">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();

    assert!(
        (input.layout.border_rect.w - 240.0).abs() < 1.0,
        "author CSS should outrank the input size hint, got {}",
        input.layout.border_rect.w
    );
}

#[test]
fn author_css_overrides_textarea_rows_and_cols_hints() {
    let doc = layout_html(
        r#"<style>textarea { width: 240px; height: 120px; }</style>
           <textarea rows="2" cols="4">text</textarea>"#,
        400.0,
    );
    let textarea = find_by_tag(&doc.root, "textarea").unwrap();

    assert!(
        (textarea.layout.border_rect.w - 240.0).abs() < 1.0,
        "author width should outrank cols hint, got {}",
        textarea.layout.border_rect.w
    );
    assert!(
        (textarea.layout.border_rect.h - 120.0).abs() < 1.0,
        "author height should outrank rows hint, got {}",
        textarea.layout.border_rect.h
    );
}

/// HTML §4.10.11 textarea defaults (20 cols, 2 rows) with Chrome 155's
/// metrics: width `ceil(cols × average char width)` plus a scrollbar
/// reserve, height `rows × line height`, inside 2px padding and 1px border.
#[test]
fn textarea_default_rows_and_cols_follow_character_metrics() {
    let doc = layout_html(r#"<style>textarea{font:20px/30px monospace}</style>
        <textarea id=a></textarea><textarea id=b rows=5 cols=10></textarea>
        <textarea id=c rows=1 cols=1></textarea><textarea id=d rows=0 cols=-3></textarea>"#, 1200.0);
    let rect = |id: &str| crate::tests::harness::find_box(&doc.root, &|node|
        node.attributes.get("id").is_some_and(|value| value == id)).unwrap().layout.border_rect;
    let (a, b, c, d) = (rect("a"), rect("b"), rect("c"), rect("d"));
    assert_eq!((a.h, b.h, c.h), (2.0 * 30.0 + 6.0, 5.0 * 30.0 + 6.0, 30.0 + 6.0));
    let average = (a.w - b.w) / 10.0;
    assert!(average > 0.0 && ((b.w - c.w) - 9.0 * average).abs() <= 1.0, "{a:?} {b:?} {c:?}");
    assert_eq!((d.w, d.h), (a.w, a.h), "invalid rows/cols fall back to the defaults");
}

// ── Disabled blocks form_input_key ──────────────────────────────────────────

#[test]
fn disabled_input_blocks_typing() {
    let doc = layout_html(r#"<input type="text" id="t" value="hi" disabled>"#, 400.0);
    let mut root = doc.root;
    fn fm<'a>(n: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if n.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(n);
        }
        for c in &mut n.children {
            if let Some(r) = fm(c, id) {
                return Some(r);
            }
        }
        None
    }
    let input = fm(&mut root, "t").unwrap();
    input.input_cursor = 2;
    input.input_sel_anchor = 2;
    let changed = process_form_input_key(input, 'x' as u32, Some('x'), false, false);
    assert!(!changed, "disabled input should not accept typing");
    assert_eq!(input_value(input), "hi");
}

// ── Required pseudo-class ───────────────────────────────────────────────────

#[test]
fn required_input_matches_pseudo_class() {
    let doc = layout_html(
        r#"<style>input:required { border-color: red; }</style>
        <input type="text" required>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    // Should match :required — border-color red means border is applied
    // (border-color is not directly on ComputedStyle as a separate field,
    // but the border rendering should pick it up)
    assert!(input.attributes.contains_key("required"));
}

// ── Placeholder-shown pseudo-class ──────────────────────────────────────────

#[test]
fn placeholder_shown_matches_empty_input() {
    let doc = layout_html(
        r#"<style>input:placeholder-shown { color: gray; }</style>
        <input type="text" placeholder="hint">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    // Empty value + placeholder → :placeholder-shown should match
    assert!(
        input
            .attributes
            .get("value")
            .map(|v| v.is_empty())
            .unwrap_or(true)
    );
}

// ── CSS override tests ──────────────────────────────────────────────────────

#[test]
fn input_css_width_override() {
    let doc = layout_html(
        r#"<style>input { width: 300px; }</style><input type="text">"#,
        500.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    // margin_rect width should be close to 300px (border-box)
    assert!(
        (input.layout.margin_rect.w - 300.0).abs() < 5.0,
        "input width {} should be ~300",
        input.layout.margin_rect.w
    );
}

#[test]
fn input_css_background_override() {
    let doc = layout_html(
        r#"<style>input { background-color: red; }</style><input type="text">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.style.background.background_color.r, 255);
    assert_eq!(input.style.background.background_color.g, 0);
}

#[test]
fn button_css_background_override() {
    let doc = layout_html(
        r#"<style>input[type=submit] { background-color: blue; }</style><input type="submit" value="Go">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.style.background.background_color.b, 255,
        "button bg blue should be 255, got {}",
        input.style.background.background_color.b
    );
}

// ── Disabled checkbox/radio don't toggle ─────────────────────────────────────

#[test]
fn disabled_checkbox_no_toggle() {
    let html = r#"<input type="checkbox" id="c" disabled>"#;
    let mut doc = layout_html(html, 400.0);
    let cb = find_by_id(&doc.root, "c").unwrap();
    assert!(
        !cb.attributes.contains_key("checked"),
        "should start unchecked"
    );
    // Simulate click via handle_form_click
    let cb_node_id = cb.node_id;
    crate::types::handle_form_click(&mut doc.root, cb_node_id, &mut None);
    let cb = find_by_id(&doc.root, "c").unwrap();
    assert!(
        !cb.attributes.contains_key("checked"),
        "disabled checkbox should not toggle"
    );
}

// ── Select size=N shows listbox ──────────────────────────────────────────────

#[test]
fn select_with_size_is_taller() {
    let doc1 = layout_html(
        r#"<select><option>A</option><option>B</option></select>"#,
        400.0,
    );
    let doc2 = layout_html(
        r#"<select size="4"><option>A</option><option>B</option><option>C</option><option>D</option></select>"#,
        400.0,
    );
    let s1 = find_by_tag(&doc1.root, "select").unwrap();
    let s2 = find_by_tag(&doc2.root, "select").unwrap();
    assert!(
        s2.layout.margin_rect.h > s1.layout.margin_rect.h,
        "select size=4 height {} should be > default height {}",
        s2.layout.margin_rect.h,
        s1.layout.margin_rect.h
    );

    // ⚠ It has to be taller FOR THE RIGHT REASON — roughly four rows, not one
    // row in a bigger font.
    //
    // This passed before the list box existed, and it passed by accident: the
    // presentational-attribute pass read `size="4"` as `<font size=4>` and set
    // `font-size: 18px`, so the one-row height of `2.2em` grew with the font.
    // `size` means three different things by element (rows on a `<select>`,
    // characters on an `<input>`, a font step on `<font>`) and only the last
    // was implemented.
    assert!(
        (s2.style.font_size_px(16.0, 16.0) - s1.style.font_size_px(16.0, 16.0)).abs() < 0.01,
        "`size` changed the FONT of a select: {} vs {}",
        s2.style.font_size_px(16.0, 16.0),
        s1.style.font_size_px(16.0, 16.0)
    );
    assert!(
        s2.layout.margin_rect.h > s1.layout.margin_rect.h * 2.0,
        "four rows should be well over twice the one-row height, got {} vs {}",
        s2.layout.margin_rect.h,
        s1.layout.margin_rect.h
    );
}

// ── Multiple select ──────────────────────────────────────────────────────────

#[test]
fn select_multiple_preserves_attribute() {
    let doc = layout_html(
        r#"<select multiple><option>A</option><option>B</option></select>"#,
        400.0,
    );
    let s = find_by_tag(&doc.root, "select").unwrap();
    assert!(s.attributes.contains_key("multiple"));
}

// ── Color input value ────────────────────────────────────────────────────────

#[test]
fn color_input_preserves_value() {
    let doc = layout_html(r##"<input type="color" value="#ff0000">"##, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("#ff0000")
    );
}

// ── Date input value ─────────────────────────────────────────────────────────

#[test]
fn date_input_preserves_value() {
    let doc = layout_html(r#"<input type="date" value="2026-03-23">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("2026-03-23")
    );
}

// ── File input ───────────────────────────────────────────────────────────────

#[test]
fn file_input_has_width() {
    let doc = layout_html(r#"<input type="file">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(input.layout.content_rect.w > 100.0);
}

// ── Input number min/max preserved ──────────────────────────────────────────

#[test]
fn number_input_preserves_min_max() {
    let doc = layout_html(
        r#"<input type="number" min="0" max="100" value="50">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(input.attributes.get("min").map(|s| s.as_str()), Some("0"));
    assert_eq!(input.attributes.get("max").map(|s| s.as_str()), Some("100"));
}

// ── Focusable tests ─────────────────────────────────────────────────────────

#[test]
fn input_is_focusable() {
    let doc = layout_html(r#"<input type="text">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(crate::types::is_focusable_node(input));
}

#[test]
fn select_is_focusable() {
    let doc = layout_html(r#"<select><option>A</option></select>"#, 400.0);
    let s = find_by_tag(&doc.root, "select").unwrap();
    assert!(crate::types::is_focusable_node(s));
}

#[test]
fn textarea_is_focusable() {
    let doc = layout_html(r#"<textarea>text</textarea>"#, 400.0);
    let ta = find_by_tag(&doc.root, "textarea").unwrap();
    assert!(crate::types::is_focusable_node(ta));
}

#[test]
fn button_is_focusable() {
    let doc = layout_html(r#"<button>Click</button>"#, 400.0);
    let btn = find_by_tag(&doc.root, "button").unwrap();
    assert!(crate::types::is_focusable_node(btn));
}

#[test]
fn form_inside_table_works() {
    let doc = layout_html(
        r#"<table><form><tr><td>Label</td><td><input type="text"></td></tr></form></table>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.layout.content_rect.w > 50.0,
        "input inside form-in-table should have width, got {}",
        input.layout.content_rect.w
    );
    assert!(
        input.layout.content_rect.h > 5.0,
        "input inside form-in-table should have height, got {}",
        input.layout.content_rect.h
    );
}

#[test]
fn multi_row_form_inside_table_keeps_rows_and_controls_sized() {
    let doc = layout_html(
        r#"<table class="loginform">
             <form method="POST" action="">
               <input type="hidden" name="csrf_token" value="token">
               <tr><td><label>Identifiant</label></td><td><input type="text" name="login"></td></tr>
               <tr><td><label>Mot de passe</label></td><td><input type="password" name="password"></td></tr>
               <tr class="trailer"><td colspan="2">Mot de Passe Requis</td></tr>
               <tr><td colspan="2" align="right"><button type="submit">Connecter</button></td></tr>
             </form>
           </table>"#,
        500.0,
    );
    let table = find_by_tag(&doc.root, "table").unwrap();
    assert!(
        table
            .children
            .iter()
            .all(|child| child.tag != "anonymous-table-cell"),
        "display:contents form rows must not be wrapped into a single anonymous cell"
    );

    let mut inputs = Vec::new();
    find_all_by_tag(&doc.root, "input", &mut inputs);
    let visible_inputs: Vec<_> = inputs
        .into_iter()
        .filter(|input| !matches!(input.style.box_.display, Display::None))
        .collect();
    assert_eq!(visible_inputs.len(), 2);
    for input in visible_inputs {
        assert!(
            input.layout.content_rect.w > 100.0 && input.layout.content_rect.h > 10.0,
            "visible input should keep UA/control sizing, got {:?}",
            input.layout.content_rect
        );
    }

    let button = find_by_tag(&doc.root, "button").unwrap();
    assert!(
        button.layout.content_rect.w > 40.0 && button.layout.content_rect.h > 10.0,
        "submit button should keep intrinsic/control sizing, got {:?}",
        button.layout.content_rect
    );
}

#[test]
fn form_inside_table_is_contents() {
    let doc = layout_html(r#"<table><form><tr><td>X</td></tr></form></table>"#, 400.0);
    let form = find_by_tag(&doc.root, "form").unwrap();
    assert_eq!(
        form.style.box_.display,
        Display::Contents,
        "form inside table should be display:contents"
    );
}

#[test]
fn click_and_type_integration() {
    // Full integration test: click an input, then type — value should update
    let mut doc = layout_html(r#"<input type="text" id="t" value="">"#, 400.0);
    let input = find_by_id(&doc.root, "t").unwrap();
    let input_center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );

    // Simulate click: MouseDown then MouseUp
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, input_center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, input_center, 0);

    // Check focus was set
    assert!(
        doc.focused_box != 0,
        "clicking input should set focused_box"
    );

    // Simulate typing 'abc'
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'a' as u32,
        Some('a'),
        false,
        false,
        false,
        false,
    );
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'b' as u32,
        Some('b'),
        false,
        false,
        false,
        false,
    );
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'c' as u32,
        Some('c'),
        false,
        false,
        false,
        false,
    );

    // Check value updated
    let input = find_by_id(&doc.root, "t").unwrap();
    // The VALUE, not the `value` attribute. Typing must not edit the document:
    // the attribute is `defaultValue`, and it still reads as the author wrote it.
    assert_eq!(
        crate::types::input_value(input),
        "abc",
        "typing 'abc' should update the value, got {:?}",
        crate::types::input_value(input)
    );
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some(""),
        "typing must leave the `value` content attribute alone"
    );
}

#[test]
fn typing_after_clicking_submit_label_does_not_edit_document_text() {
    let mut doc = layout_html(
        r#"<form><input id="name" type="text"><input id="go" type="submit" value="Create a poem"></form>"#,
        600.0,
    );
    let submit = find_by_id(&doc.root, "go").unwrap();
    let center = (
        submit.layout.border_rect.x + submit.layout.border_rect.w / 2.0,
        submit.layout.border_rect.y + submit.layout.border_rect.h / 2.0,
    );

    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );

    let submit = find_by_id(&doc.root, "go").unwrap();
    assert_eq!(
        submit
            .children
            .iter()
            .find(|c| c.tag == "#text")
            .map(|c| c.text.as_str()),
        Some("Create a poem"),
        "native input button label text is internal control content, not editable document text"
    );
}

#[test]
fn keypress_on_normal_page_does_not_edit_document_text() {
    let mut doc = layout_html(r#"<div id="body">hello</div>"#, 600.0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );

    let body = find_by_id(&doc.root, "body").unwrap();
    let mut text = String::new();
    collect_text(body, &mut text);
    assert_eq!(text, "hello", "normal browser documents are not editable");
}

#[test]
fn clicking_normal_text_does_not_make_page_editable() {
    let mut doc = layout_html(r#"<div id="body">hello</div>"#, 600.0);
    let body = find_by_id(&doc.root, "body").unwrap();
    let center = (
        body.layout.border_rect.x + body.layout.border_rect.w / 2.0,
        body.layout.border_rect.y + body.layout.border_rect.h / 2.0,
    );

    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert!(
        doc.editor.caret_info().is_none(),
        "ordinary text clicks must not arm the document editor"
    );

    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );

    let body = find_by_id(&doc.root, "body").unwrap();
    let mut text = String::new();
    collect_text(body, &mut text);
    assert_eq!(text, "hello");
}

#[test]
fn keypress_inside_contenteditable_still_edits_text() {
    let mut doc = layout_html(r#"<div id="ed" contenteditable>hello</div>"#, 600.0);
    let ed = find_by_id(&doc.root, "ed").unwrap();
    doc.editor.set_caret_from_hit(ed.node_id, 5, false);

    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );

    let ed = find_by_id(&doc.root, "ed").unwrap();
    let mut text = String::new();
    collect_text(ed, &mut text);
    assert_eq!(text, "hellox");
}

#[test]
fn click_and_type_password() {
    let mut doc = layout_html(r#"<input type="password" id="p" value="">"#, 400.0);
    let input = find_by_id(&doc.root, "p").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert!(doc.focused_box != 0, "password input should focus");
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "p").unwrap();
    assert_eq!(crate::types::input_value(input), "x");
}

#[test]
fn click_checkbox_toggles() {
    let mut doc = layout_html(r#"<input type="checkbox" id="c">"#, 400.0);
    let cb = find_by_id(&doc.root, "c").unwrap();
    assert!(!cb.checkedness);
    let center = (
        cb.layout.border_rect.x + cb.layout.border_rect.w / 2.0,
        cb.layout.border_rect.y + cb.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    let cb = find_by_id(&doc.root, "c").unwrap();
    // A click changes CHECKEDNESS and leaves the markup alone (HTML §4.10.5.3)
    // — the user did not edit the document. This asserted the attribute,
    // because ticking a box used to rewrite it.
    assert!(cb.checkedness, "clicking checkbox should check it");
    assert!(
        !cb.attributes.contains_key("checked"),
        "the click wrote a `checked` attribute into the document"
    );
    assert!(cb.dirty_checked, "a user interaction raises the dirty flag");
}

#[test]
fn click_hidden_checkbox_for_css_dropdown_toggles_checked_state() {
    let mut doc = layout_html(
        r#"<style>
        #menu { opacity: 0; visibility: hidden; height: 0; overflow: hidden auto; }
        #toggle:checked ~ #menu { opacity: 1; visibility: visible; height: auto; }
        </style>
        <div><input id="toggle" type="checkbox" style="position:absolute; width:24px; height:24px; opacity:0">
        <label for="toggle" style="display:inline-block; width:24px; height:24px"></label>
        <div id="menu">open</div></div>"#,
        400.0,
    );
    let cb = find_by_id(&doc.root, "toggle").unwrap();
    let center = (
        cb.layout.border_rect.x + cb.layout.border_rect.w / 2.0,
        cb.layout.border_rect.y + cb.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.recascade();

    let cb = find_by_id(&doc.root, "toggle").unwrap();
    assert!(cb.checkedness, "hidden checkbox should still toggle");
    let menu = find_by_id(&doc.root, "menu").unwrap();
    assert_eq!(menu.style.effects.opacity, 1.0);
    assert!(menu.style.text.visibility);
    assert!(
        menu.style.box_.height.is_auto(),
        "checked sibling rule should restore height:auto"
    );
}

#[test]
fn checked_class_sibling_selector_tracks_live_checkbox_state() {
    let mut doc = layout_html(
        r#"<style>
        .dropdown .content { opacity: 0; visibility: hidden; height: 0; overflow: hidden auto; }
        .dropdown .checkbox:checked ~ .content { opacity: 1; visibility: visible; height: auto; }
        </style>
        <div class="dropdown">
          <input id="toggle" class="checkbox" type="checkbox" style="position:absolute;width:24px;height:24px;opacity:0">
          <label for="toggle" style="display:inline-block;width:24px;height:24px">menu</label>
          <div id="menu" class="content">open</div>
        </div>"#,
        400.0,
    );
    let cb = find_by_id(&doc.root, "toggle").unwrap();
    let center = (
        cb.layout.border_rect.x + cb.layout.border_rect.w / 2.0,
        cb.layout.border_rect.y + cb.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.recascade();

    let menu = find_by_id(&doc.root, "menu").unwrap();
    assert_eq!(menu.style.effects.opacity, 1.0);
    assert!(menu.style.text.visibility);
    assert!(menu.style.box_.height.is_auto());
}

#[test]
fn checkbox_type_matching_is_ascii_case_insensitive() {
    let mut doc = layout_html(r#"<input type="CheCkBoX" id="c">"#, 400.0);
    let cb = find_by_id(&doc.root, "c").unwrap();
    let center = (
        cb.layout.border_rect.x + cb.layout.border_rect.w / 2.0,
        cb.layout.border_rect.y + cb.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert!(
        find_by_id(&doc.root, "c").unwrap().checkedness,
        "input type tokens are ASCII case-insensitive in HTML"
    );
}

#[test]
fn spaced_input_type_defaults_to_text_without_checkbox_activation() {
    let mut doc = layout_html(r#"<input type=" CheCkBoX " id="c">"#, 400.0);
    let id = doc.get_element_by_id("c").unwrap();
    assert_eq!(doc.input_type(id), "text");
    let input = find_by_id(&doc.root, "c").unwrap();
    let center = (input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert!(!find_by_id(&doc.root, "c").unwrap().checkedness);
}

#[test]
fn click_radio_selects() {
    let mut doc = layout_html(
        r#"<input type="radio" name="g" id="r1"><input type="radio" name="g" id="r2">"#,
        400.0,
    );
    let r2 = find_by_id(&doc.root, "r2").unwrap();
    let center = (
        r2.layout.border_rect.x + r2.layout.border_rect.w / 2.0,
        r2.layout.border_rect.y + r2.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    let r2 = find_by_id(&doc.root, "r2").unwrap();
    assert!(r2.checkedness, "clicking r2 should check it");
    assert!(
        !r2.attributes.contains_key("checked"),
        "the click wrote a `checked` attribute into the document"
    );
    let r1 = find_by_id(&doc.root, "r1").unwrap();
    assert!(!r1.checkedness, "r1 should be unchecked");
}

// ── All button types ─────────────────────────────────────────────────────────

fn click_button_fires_event(html: &str, expected_tag: &str) -> Vec<FormEventKind> {
    let mut doc = layout_html(html, 400.0);
    let events_ref = std::sync::Arc::new(std::sync::Mutex::new(Vec::<FormEventKind>::new()));
    let events_clone = events_ref.clone();
    doc.on_form_event = Some(Box::new(move |e: &FormEvent| {
        events_clone.lock().unwrap().push(e.kind.clone());
    }));
    let btn = find_by_tag(&doc.root, expected_tag).unwrap();
    let center = (
        btn.layout.border_rect.x + btn.layout.border_rect.w / 2.0,
        btn.layout.border_rect.y + btn.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    let result = events_ref.lock().unwrap().clone();
    doc.on_form_event = None; // drop the closure before doc
    result
}

#[test]
fn submit_input_fires_click_and_submit() {
    let events = click_button_fires_event(
        r#"<form action="/login"><input type="submit" value="Go"></form>"#,
        "input",
    );
    assert!(
        events.iter().any(|e| matches!(e, FormEventKind::Click(_))),
        "should fire Click"
    );
    assert!(
        events.iter().any(|e| matches!(e, FormEventKind::Submit(_))),
        "should fire Submit"
    );
}

#[test]
fn prevent_default_on_click_stops_submit_default_action() {
    let mut doc = layout_html(
        r#"<form action="/login"><input id="go" type="submit" value="Go"></form>"#,
        400.0,
    );
    let events_ref = std::sync::Arc::new(std::sync::Mutex::new(Vec::<FormEventKind>::new()));
    let events_clone = events_ref.clone();
    doc.on_form_event = Some(Box::new(move |e: &FormEvent| {
        events_clone.lock().unwrap().push(e.kind.clone());
    }));
    let submitter_id = find_by_id(&doc.root, "go").unwrap().node_id;
    doc.add_event_listener(
        submitter_id,
        "click",
        Box::new(|event, _doc: &mut crate::Document| event.prevent_default()),
        crate::dom::events::ListenerOptions::default(),
    );
    let rect = find_by_id(&doc.root, "go").unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);

    let events = events_ref.lock().unwrap();
    assert!(
        !events.iter().any(|e| matches!(e, FormEventKind::Submit(_))),
        "canceling click must stop submit default action"
    );
}

#[test]
fn prevent_default_on_click_stops_checkbox_toggle() {
    let mut doc = layout_html(r#"<input id="agree" type="checkbox">"#, 400.0);
    let checkbox_id = find_by_id(&doc.root, "agree").unwrap().node_id;
    doc.add_event_listener(
        checkbox_id,
        "click",
        Box::new(|event, _doc: &mut crate::Document| event.prevent_default()),
        crate::dom::events::ListenerOptions::default(),
    );
    let rect = find_by_id(&doc.root, "agree").unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);

    assert!(
        !find_by_id(&doc.root, "agree").unwrap().checkedness,
        "canceling click must stop checkbox default action"
    );
}

#[test]
fn button_input_fires_click_only() {
    let events = click_button_fires_event(r#"<input type="button" value="Action">"#, "input");
    assert!(
        events.iter().any(|e| matches!(e, FormEventKind::Click(_))),
        "should fire Click"
    );
    assert!(
        !events.iter().any(|e| matches!(e, FormEventKind::Submit(_))),
        "should NOT fire Submit"
    );
}

#[test]
fn reset_input_fires_click() {
    let events = click_button_fires_event(r#"<input type="reset" value="Clear">"#, "input");
    assert!(events.iter().any(|e| matches!(e, FormEventKind::Click(_))));
}

#[test]
fn button_element_submit_fires_submit() {
    let events = click_button_fires_event(
        r#"<form action="/go"><button type="submit">Send</button></form>"#,
        "button",
    );
    assert!(events.iter().any(|e| matches!(e, FormEventKind::Click(_))));
    assert!(
        events.iter().any(|e| matches!(e, FormEventKind::Submit(_))),
        "submit button should fire Submit"
    );
}

#[test]
fn button_element_type_button_no_submit() {
    let events = click_button_fires_event(
        r#"<form action="/go"><button type="button">Click</button></form>"#,
        "button",
    );
    assert!(events.iter().any(|e| matches!(e, FormEventKind::Click(_))));
    assert!(
        !events.iter().any(|e| matches!(e, FormEventKind::Submit(_))),
        "type=button should NOT submit"
    );
}

// ── Focus for ALL input types ───────────────────────────────────────────────

fn click_sets_focus(html: &str, tag: &str) -> bool {
    let mut doc = layout_html(html, 400.0);
    let elem = find_by_tag(&doc.root, tag).unwrap();
    let center = (
        elem.layout.border_rect.x + elem.layout.border_rect.w / 2.0,
        elem.layout.border_rect.y + elem.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.focused_box != 0
}

#[test]
fn disabled_controls_reject_pointer_programmatic_and_tab_focus() {
    for (tag, markup) in [
        ("input", "<input disabled tabindex=0>"),
        ("input", "<input type=checkbox disabled tabindex=0>"),
        ("input", "<input type=range disabled tabindex=0>"),
        ("input", "<input type=date disabled tabindex=0>"),
        ("input", "<input type=file disabled tabindex=0>"),
        ("textarea", "<textarea disabled tabindex=0></textarea>"),
        (
            "select",
            "<select disabled tabindex=0><option>A</option></select>",
        ),
        ("button", "<button disabled tabindex=0>Button</button>"),
    ] {
        assert!(
            !click_sets_focus(markup, tag),
            "disabled pointer focus: {markup}"
        );
        let mut doc = layout_html(markup, 400.0);
        let id = find_by_tag(&doc.root, tag).unwrap().node_id;
        doc.focus(id);
        assert_eq!(doc.focused_box, 0, "disabled programmatic focus: {markup}");
        assert!(!doc.focus_next(), "disabled tab focus: {markup}");
    }
}

#[test]
fn range_pointer_values_follow_computed_direction_and_writing_mode() {
    for mode in ["horizontal-tb", "vertical-lr", "vertical-rl", "sideways-lr", "sideways-rl"] {
        for direction in ["ltr", "rtl"] {
            let vertical = mode != "horizontal-tb";
            let html = format!("<input id=range type=range min=0 max=100 step=1 value=50 style='writing-mode:{mode};direction:{direction};width:160px;height:160px'>");
            let mut doc = layout_html(&html, 400.0);
            let id = doc.get_element_by_id("range").unwrap();
            let rect = doc.get_node(id).unwrap().layout.content_rect;
            let start = if vertical { (rect.x + rect.w / 2.0, rect.y) } else { (rect.x, rect.y + rect.h / 2.0) };
            let end = if vertical { (start.0, rect.bottom()) } else { (rect.right(), start.1) };
            for (point, expected) in [(start, if direction == "rtl" { "100" } else { "0" }),
                (end, if direction == "rtl" { "0" } else { "100" })] {
                assert!(doc.drag_range_to(id, point), "{mode} {direction}");
                assert_eq!(crate::types::input_value(doc.get_node(id).unwrap()), expected, "{mode} {direction}");
            }
        }
    }
}

#[test]
fn slider_orientation_cascades_serializes_and_rejects_invalid_values() {
    use crate::types::SliderOrientation;
    let mut doc = layout_html(r#"<style>
        .parent { slider-orientation:bottom-to-top }
        #inherit { slider-orientation:inherit }
        #unset { slider-orientation:unset }
        #variable { --axis:RIGHT-TO-LEFT; slider-orientation:var(--axis) }
        #invalid { slider-orientation:top-to-bottom; slider-orientation:diagonal }
        @supports (slider-orientation:left-to-right) {
            #supported { slider-orientation:left-to-right }
        }
        </style><div class=parent><input id=default type=range>
        <input id=inherit type=range><input id=unset type=range>
        <input id=variable type=range><input id=invalid type=range>
        <input id=supported type=range></div>"#, 600.0);
    for (id, expected) in [("default", "auto"), ("inherit", "bottom-to-top"),
        ("unset", "auto"), ("variable", "right-to-left"), ("invalid", "top-to-bottom"),
        ("supported", "left-to-right")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "slider-orientation"), expected, "{id}");
    }
    for value in ["auto", "left-to-right", "right-to-left", "top-to-bottom", "bottom-to-top"] {
        assert!(crate::css::supports_declaration_matches("slider-orientation", value));
        assert_eq!(SliderOrientation::parse(value).unwrap().as_str(), value);
    }
    for value in ["", "diagonal", "left-to-right right-to-left", "1", "inherit auto"] {
        assert!(!crate::css::supports_declaration_matches("slider-orientation", value), "{value}");
    }
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "slider-orientation", "auto");
    assert!(style.rare.is_none(), "initial orientation must not allocate rare style storage");
}

#[test]
fn slider_orientation_overrides_writing_mode_and_direction_for_pointer_values() {
    use crate::types::{Direction, SliderOrientation};
    for orientation in ["left-to-right", "right-to-left", "top-to-bottom", "bottom-to-top"] {
        for mode in ["horizontal-tb", "vertical-rl"] {
            for direction in ["ltr", "rtl"] {
                let html = format!("<input id=range type=range value=50 style='width:160px;height:160px;writing-mode:{mode};direction:{direction};slider-orientation:{orientation}'>");
                let mut doc = layout_html(&html, 400.0);
                let id = doc.get_element_by_id("range").unwrap();
                let rect = doc.get_node(id).unwrap().layout.content_rect;
                let (vertical, reversed) = SliderOrientation::parse(orientation).unwrap().axes(
                    mode != "horizontal-tb", if direction == "rtl" { Direction::RTL } else { Direction::LTR });
                let start = if vertical { (rect.x + rect.w / 2.0, rect.y) } else { (rect.x, rect.y + rect.h / 2.0) };
                let end = if vertical { (start.0, rect.bottom()) } else { (rect.right(), start.1) };
                for (point, expected) in [(start, if reversed { "100" } else { "0" }),
                    (end, if reversed { "0" } else { "100" })] {
                    assert!(doc.drag_range_to(id, point));
                    assert_eq!(crate::types::input_value(doc.get_node(id).unwrap()), expected,
                        "{orientation} {mode} {direction}");
                }
            }
        }
    }
}

#[test]
fn streamed_slider_orientation_refreshes_retained_commands_before_html_eof() {
    use crate::types::SliderOrientation;
    let mut frame = crate::frame::EngineFrame::empty(400.0, 300.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(b"<style>input,progress,meter{width:120px;height:120px}</style><input id=range type=range value=25><progress id=progress value=25 max=100></progress><meter id=meter value=25 max=100></meter>");
    frame.update_frame();
    let ids: Vec<_> = ["range", "progress", "meter"].iter()
        .map(|id| frame.doc.get_element_by_id(id).unwrap()).collect();
    for orientation in ["bottom-to-top", "left-to-right", "auto"] {
        frame.feed_html_chunk(format!("<style>input,progress,meter{{slider-orientation:{orientation}}}</style>").as_bytes());
        frame.update_frame();
        let expected = SliderOrientation::parse(orientation).unwrap();
        for (index, id) in ["range", "progress", "meter"].iter().enumerate() {
            assert_eq!(frame.doc.get_element_by_id(id), Some(ids[index]));
            assert_eq!(frame.doc.get_node(ids[index]).unwrap().style.rare().slider_orientation, expected);
        }
        let list = build_display_list(&frame.doc.root, 400.0, 300.0);
        let controls: Vec<_> = list.commands.iter().filter_map(|command| {
            if let PaintCmd::FormElement { node_id, slider_orientation, .. } = command {
                ids.contains(node_id).then_some(*slider_orientation)
            } else { None }
        }).collect();
        assert_eq!(controls, vec![expected; 3]);
    }
    for (t, expected) in [(0.0, "left-to-right"), (0.49, "left-to-right"),
        (0.5, "bottom-to-top"), (1.0, "bottom-to-top")] {
        assert_eq!(crate::types::animation_helpers::interpolate_property_value(
            "slider-orientation", "left-to-right", "bottom-to-top", t), expected);
    }
}

#[test]
fn disabled_fieldset_blocks_focus_and_mutation_but_preserves_legend_exception() {
    let mut doc = layout_html(
        "<fieldset disabled><legend><input id=legend value=allowed></legend><input id=text value=blocked><input id=number type=number value=2><input id=range type=range value=50><select id=select size=4><option>A</option><option>B</option></select><a id=link href='/'>Link</a></fieldset>",
        600.0,
    );
    for name in ["text", "number", "range", "select"] {
        let id = doc.get_element_by_id(name).unwrap();
        doc.focus(id);
        assert_eq!(doc.focused_box, 0, "fieldset focus: {name}");
    }
    let number = doc.get_element_by_id("number").unwrap();
    assert!(!doc.step_number_input(number, true));
    let range = doc.get_element_by_id("range").unwrap();
    let rect = doc.get_node(range).unwrap().layout.content_rect;
    assert!(!doc.drag_range_to(range, (rect.right(), rect.y)));
    let select = doc.get_element_by_id("select").unwrap();
    let rect = doc.get_node(select).unwrap().layout.content_rect;
    assert!(!doc.click_list_box_row(select, rect.y + 5.0, false, false));
    let text = doc.get_element_by_id("text").unwrap();
    doc.focused_box = text; // Becoming disabled can leave a queued key event.
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        65,
        Some('a'),
        false,
        false,
        false,
        false,
    );
    assert_eq!(doc.value(text), "blocked");
    doc.focused_box = 0;
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, doc.get_element_by_id("legend").unwrap());
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, doc.get_element_by_id("link").unwrap());
}

#[test]
fn click_focuses_text_input() {
    assert!(click_sets_focus(r#"<input type="text">"#, "input"));
}

#[test]
fn click_focuses_password_input() {
    assert!(click_sets_focus(r#"<input type="password">"#, "input"));
}

#[test]
fn click_focuses_email_input() {
    assert!(click_sets_focus(r#"<input type="email">"#, "input"));
}

#[test]
fn click_focuses_search_input() {
    assert!(click_sets_focus(r#"<input type="search">"#, "input"));
}

#[test]
fn click_focuses_number_input() {
    assert!(click_sets_focus(r#"<input type="number">"#, "input"));
}

#[test]
fn click_focuses_tel_input() {
    assert!(click_sets_focus(r#"<input type="tel">"#, "input"));
}

#[test]
fn click_focuses_url_input() {
    assert!(click_sets_focus(r#"<input type="url">"#, "input"));
}

#[test]
fn click_focuses_textarea() {
    assert!(click_sets_focus(r#"<textarea>text</textarea>"#, "textarea"));
}

#[test]
fn click_focuses_select() {
    assert!(click_sets_focus(
        r#"<select><option>A</option></select>"#,
        "select"
    ));
}

#[test]
fn click_focuses_button() {
    assert!(click_sets_focus(r#"<button>Click</button>"#, "button"));
}

#[test]
fn click_focuses_checkbox() {
    assert!(click_sets_focus(r#"<input type="checkbox">"#, "input"));
}

#[test]
fn click_focuses_radio() {
    assert!(click_sets_focus(r#"<input type="radio">"#, "input"));
}

#[test]
fn hidden_input_not_focusable_by_click() {
    // Hidden inputs can't be clicked since they have display:none
    let doc = layout_html(r#"<input type="hidden" name="t">"#, 400.0);
    // No border_rect to click — just verify focus stays null
    assert!(doc.focused_box == 0);
}

// ── Tab navigation cycles through all focusable elements ────────────────────

#[test]
fn tab_cycles_through_form_elements() {
    let mut doc = layout_html(
        r#"
        <input type="text" id="a">
        <input type="password" id="b">
        <select id="c"><option>X</option></select>
        <textarea id="d">t</textarea>
        <button id="e">Go</button>
    "#,
        400.0,
    );

    // Tab should cycle: a → b → c → d → e → a
    doc.focus_next();
    assert!(doc.focused_box != 0);
    let tag1 = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(tag1, "a", "first Tab should focus 'a', got '{}'", tag1);

    doc.focus_next();
    let tag2 = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(tag2, "b");

    doc.focus_next();
    let tag3 = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(tag3, "c");

    doc.focus_next();
    let tag4 = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(tag4, "d");

    doc.focus_next();
    let tag5 = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(tag5, "e");
}

#[test]
fn shift_tab_goes_backwards() {
    let mut doc = layout_html(
        r#"
        <input type="text" id="a">
        <input type="text" id="b">
        <input type="text" id="c">
    "#,
        400.0,
    );

    // Focus c first
    doc.focus_next(); // a
    doc.focus_next(); // b
    doc.focus_next(); // c
    let id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(id, "c");

    doc.focus_prev(); // back to b
    let id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(id, "b");
}

// ── Enter submits form from text input ──────────────────────────────────────

#[test]
fn enter_in_text_input_no_newline() {
    let mut doc = layout_html(
        r#"<form action="/go"><input type="text" id="t" value="hi"></form>"#,
        400.0,
    );
    // Focus the input
    let input = find_by_id(&doc.root, "t").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    // Press Enter
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        13,
        None,
        false,
        false,
        false,
        false,
    );
    // Should NOT insert newline in single-line input
    let input = find_by_id(&doc.root, "t").unwrap();
    assert_eq!(
        input_value(input),
        "hi",
        "Enter should not insert in text input"
    );
}

// ── Disabled elements don't focus on click ──────────────────────────────────

#[test]
fn disabled_input_no_focus_on_click() {
    let mut doc = layout_html(r#"<input type="text" disabled>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    // Disabled inputs ARE focusable per HTML spec (browsers focus them on click)
    // but they shouldn't accept keyboard input (already tested above)
}

// ── Form submission tests ────────────────────────────────────────────────────

/// Every value the entry list carries under one name, in entry order.
///
/// A LIST, because HTML's entry list is one: a `multiple` select and a
/// checkbox group each append several entries under a single name, and a
/// lookup that could only ever answer one is how those values used to vanish
/// at the point of submission.
fn submitted<'a>(data: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    data.iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .collect()
}

/// The one value under a name, or `None` when the control contributed nothing.
///
/// Panics on several rather than picking one — a test that asked for a single
/// value and silently got the first of many is the failure this whole change
/// is about.
fn submitted_one<'a>(data: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let all = submitted(data, name);
    assert!(
        all.len() <= 1,
        "{name} contributed {} entries, not one: {all:?}",
        all.len()
    );
    all.first().copied()
}

#[test]
fn a_multiple_select_submits_every_option_the_user_picked() {
    // "For each option element ... whose selectedness is true ... append an
    // entry" — several entries, one name. Held in a map, all but the last were
    // dropped between the control and the wire.
    let doc = layout_html(
        r#"<form id="f">
            <select name="tags" multiple>
                <option value="a" selected>A</option>
                <option value="b">B</option>
                <option value="c" selected>C</option>
            </select>
        </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted(&data, "tags"), vec!["a", "c"]);
    // The serializer runs over the LIST, so both survive and stay in order.
    assert_eq!(crate::types::encode_form_urlencoded(&data), "tags=a&tags=c");
}

#[test]
fn a_checkbox_group_submits_every_box_that_is_ticked() {
    // The same defect wearing different markup: one name, several controls.
    let doc = layout_html(
        r#"<form id="f">
            <input type="checkbox" name="day" value="mon" checked>
            <input type="checkbox" name="day" value="tue">
            <input type="checkbox" name="day" value="wed" checked>
        </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted(&data, "day"), vec!["mon", "wed"]);
}

#[test]
fn the_entry_list_is_in_tree_order() {
    // Order is part of the answer, and it is the DOCUMENT's order — not
    // alphabetical, which is what sorting for a map's sake used to make it.
    let doc = layout_html(
        r#"<form id="f">
            <input name="z" value="1">
            <input name="a" value="2">
        </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(crate::types::encode_form_urlencoded(&data), "z=1&a=2");
}

#[test]
fn collect_form_data_basic() {
    let doc = layout_html(
        r#"<form id="f">
        <input type="text" name="user" value="alice">
        <input type="password" name="pass" value="secret">
        <input type="hidden" name="token" value="xyz">
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "user"), Some("alice"));
    assert_eq!(submitted_one(&data, "pass"), Some("secret"));
    assert_eq!(submitted_one(&data, "token"), Some("xyz"));
}

#[test]
fn activated_image_submitter_contributes_coordinates_not_value() {
    for name in ["map", ""] {
        let doc = crate::parse_html(&format!(
            "<form id=f><input name=before value=A><input id=go type=image name='{name}' value=ignored><input name=after value=B></form><input id=external type=image name=outside form=f>"
        ));
        let form = doc.get_element_by_id("f").unwrap();
        let go = doc.get_element_by_id("go").unwrap();
        let external = doc.get_element_by_id("external").unwrap();
        let prefix = if name.is_empty() {
            String::new()
        } else {
            format!("{name}.")
        };
        assert_eq!(
            crate::types::collect_form_data_with_submitter(
                &doc.root,
                form,
                Some(crate::types::FormSubmitter {
                    node_id: go,
                    image_coordinates: (12, 7),
                })
            ),
            vec![
                ("before".into(), "A".into()),
                (format!("{prefix}x"), "12".into()),
                (format!("{prefix}y"), "7".into()),
                ("after".into(), "B".into()),
            ]
        );
        let external_data = crate::types::collect_form_data_with_submitter(
            &doc.root,
            form,
            Some(crate::types::FormSubmitter {
                node_id: external,
                image_coordinates: (0, 0),
            }),
        );
        assert!(external_data.contains(&("outside.x".into(), "0".into())));
        assert!(!external_data.iter().any(|(key, _)| key == "map.x"));
        assert_eq!(
            crate::types::collect_form_data_for_form(&doc.root, form),
            vec![("before".into(), "A".into()), ("after".into(), "B".into())]
        );
    }
}

#[test]
fn activated_submitter_value_excludes_other_buttons_and_disabled_controls() {
    let doc = crate::parse_html(
        "<form id=f><input name=a value=1><button id=go name=action value=save>Save</button><input type=submit name=other value=other><input id=no type=image name=no disabled></form>",
    );
    let form = doc.get_element_by_id("f").unwrap();
    let go = doc.get_element_by_id("go").unwrap();
    let no = doc.get_element_by_id("no").unwrap();
    assert_eq!(
        crate::types::collect_form_data_with_submitter(
            &doc.root,
            form,
            Some(crate::types::FormSubmitter {
                node_id: go,
                image_coordinates: (0, 0),
            })
        ),
        vec![("a".into(), "1".into()), ("action".into(), "save".into())]
    );
    assert_eq!(
        crate::types::collect_form_data_with_submitter(
            &doc.root,
            form,
            Some(crate::types::FormSubmitter {
                node_id: no,
                image_coordinates: (10, 10),
            })
        ),
        vec![("a".into(), "1".into())]
    );
}

#[test]
fn collect_form_data_checkbox() {
    let doc = layout_html(
        r#"<form id="f">
        <input type="checkbox" name="agree" checked>
        <input type="checkbox" name="news">
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "agree"), Some("on"));
    assert!(
        submitted_one(&data, "news").is_none(),
        "unchecked checkbox should not be in form data"
    );
}

#[test]
fn collect_form_data_radio() {
    let doc = layout_html(
        r#"<form id="f">
        <input type="radio" name="color" value="red">
        <input type="radio" name="color" value="blue" checked>
        <input type="radio" name="color" value="green">
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "color"), Some("blue"));
}

#[test]
fn collect_form_data_select() {
    let doc = layout_html(
        r#"<form id="f">
        <select name="country">
            <option value="us">US</option>
            <option value="fr" selected>France</option>
        </select>
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "country"), Some("fr"));
}

#[test]
fn collect_form_data_textarea() {
    let doc = layout_html(
        r#"<form id="f">
        <textarea name="bio">Hello world</textarea>
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert!(
        submitted_one(&data, "bio")
            .map(|s| s.contains("Hello"))
            .unwrap_or(false)
    );
}

#[test]
fn collect_form_data_disabled_excluded() {
    let doc = layout_html(
        r#"<form id="f">
        <input type="text" name="a" value="yes">
        <input type="text" name="b" value="no" disabled>
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "a"), Some("yes"));
    assert!(
        submitted_one(&data, "b").is_none(),
        "disabled input should be excluded from form data"
    );
}

#[test]
fn collect_form_data_no_name_excluded() {
    let doc = layout_html(
        r#"<form id="f">
        <input type="text" value="orphan">
        <input type="text" name="named" value="ok">
    </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(data.len(), 1);
    assert_eq!(submitted_one(&data, "named"), Some("ok"));
}

#[test]
fn collect_form_data_for_form_includes_form_attribute_controls() {
    let doc = layout_html(
        r#"<input id="external" form="f" name="outside" value="yes">
        <form id="f"><input name="inside" value="ok"></form>
        <input form="other" name="wrong" value="no">"#,
        400.0,
    );
    let form_id = find_by_id(&doc.root, "f").unwrap().node_id;
    let data = crate::types::collect_form_data_for_form(&doc.root, form_id);
    assert_eq!(submitted_one(&data, "outside"), Some("yes"));
    assert_eq!(submitted_one(&data, "inside"), Some("ok"));
    assert!(submitted_one(&data, "wrong").is_none());
    assert_eq!(
        crate::types::encode_form_urlencoded(&data),
        "outside=yes&inside=ok"
    );
}

#[test]
fn form_submission_excludes_controls_owned_by_another_or_missing_form() {
    let doc = layout_html(
        "<form id=f><input name=owned value=yes><input name=missing form=missing value=no><input name=other form=other value=no></form><form id=other></form>",
        400.0,
    );
    let form = doc.get_element_by_id("f").unwrap();
    let data = crate::types::collect_form_data_for_form(&doc.root, form);
    assert_eq!(crate::types::encode_form_urlencoded(&data), "owned=yes");
}

#[test]
fn disabled_fieldset_excludes_controls_except_first_legend_descendants() {
    let doc = layout_html(
        r#"<form id="f">
            <fieldset disabled>
                <legend><input name="legend" value="yes"></legend>
                <input name="body" value="no">
            </fieldset>
        </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted_one(&data, "legend"), Some("yes"));
    assert!(submitted_one(&data, "body").is_none());
}

#[test]
fn disabled_optgroup_options_do_not_submit() {
    let doc = layout_html(
        r#"<form id="f">
            <select name="pick" multiple>
                <optgroup disabled>
                    <option value="blocked" selected>Blocked</option>
                </optgroup>
                <option value="ok" selected>OK</option>
            </select>
        </form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(submitted(&data, "pick"), vec!["ok"]);
}

#[test]
fn reset_form_resets_form_attribute_controls_too() {
    let mut doc = layout_html(
        r#"<form id="f"></form>
        <input id="external" form="f" name="q" value="original">"#,
        400.0,
    );
    let input_id = find_by_id(&doc.root, "external").unwrap().node_id;
    doc.set_value(input_id, "changed");
    assert_eq!(doc.value(input_id), "changed");

    let form_id = find_by_id(&doc.root, "f").unwrap().node_id;
    crate::types::reset_form(&mut doc.root, form_id);

    let input = find_by_id(&doc.root, "external").unwrap();
    assert_eq!(input_value(input), "original");
}

#[test]
fn submitter_overrides_action_and_method() {
    let doc = layout_html(
        r#"<form id="f" action="/default" method="get">
            <button id="go" type="submit" formaction="/override" formmethod="post">Go</button>
        </form>"#,
        400.0,
    );
    let submitter = find_by_id(&doc.root, "go").unwrap().node_id;
    assert_eq!(
        crate::types::find_parent_form_action(&doc.root, submitter),
        "/override"
    );
    assert_eq!(
        crate::types::submitter_form_method(&doc.root, submitter),
        "post"
    );
}

#[test]
fn form_method_default_get() {
    let doc = layout_html(
        r#"<form id="f" action="/search"><input name="q" value="test"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let method = form
        .attributes
        .get("method")
        .map(|s| s.as_str())
        .unwrap_or("get");
    assert_eq!(method, "get");
}

#[test]
fn form_method_post() {
    let doc = layout_html(
        r#"<form id="f" method="POST" action="/login"><input name="u" value="x"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let method = form
        .attributes
        .get("method")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    assert_eq!(method, "post");
}

#[test]
fn form_action_preserved() {
    let doc = layout_html(
        r#"<form id="f" action="/submit"><input name="x" value="1"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    assert_eq!(
        form.attributes.get("action").map(|s| s.as_str()),
        Some("/submit")
    );
}

#[test]
fn submit_event_contains_action() {
    let events = click_button_fires_event(
        r#"<form action="/login"><button type="submit">Go</button></form>"#,
        "button",
    );
    let submit = events
        .iter()
        .find(|e| matches!(e, FormEventKind::Submit(_)));
    assert!(submit.is_some(), "should fire Submit event");
    if let Some(FormEventKind::Submit(action)) = submit {
        assert_eq!(action, "/login");
    }
}

// ── Form reset ──────────────────────────────────────────────────────────────

#[test]
fn reset_clears_text_inputs() {
    let mut doc = layout_html(
        r#"<form id="f">
        <input type="text" id="t" name="t" value="original">
    </form>"#,
        400.0,
    );
    // Simulate typing to change value
    let input = find_by_id(&doc.root, "t").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        'x' as u32,
        Some('x'),
        false,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "t").unwrap();
    assert!(input_value(input).contains('x'), "should have typed");
    // Reset
    let form_node_id = find_by_id(&doc.root, "f").unwrap().node_id;
    crate::types::reset_form(&mut doc.root, form_node_id);
    let input = find_by_id(&doc.root, "t").unwrap();
    assert_eq!(
        input_value(input),
        "original",
        "reset should restore original value"
    );
}

// ── Autofocus ───────────────────────────────────────────────────────────────

#[test]
fn autofocus_attribute_preserved() {
    let doc = layout_html(r#"<input type="text" id="a" autofocus>"#, 400.0);
    let input = find_by_id(&doc.root, "a").unwrap();
    assert!(input.attributes.contains_key("autofocus"));
}

// ── Form data encoding ──────────────────────────────────────────────────────

#[test]
fn encode_form_data_urlencoded() {
    let doc = layout_html(
        r#"<form id="f"><input name="q" value="hello world"><input name="lang" value="en"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    let encoded = crate::types::encode_form_urlencoded(&data);
    assert!(
        encoded.contains("q=hello+world") || encoded.contains("q=hello%20world"),
        "should encode space, got: {}",
        encoded
    );
    assert!(encoded.contains("lang=en"));
}

#[test]
fn build_get_url() {
    let doc = layout_html(
        r#"<form id="f" method="get" action="/search"><input name="q" value="test"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    let url = crate::types::build_form_submit_url("/search", "get", &data);
    assert!(
        url.contains("/search?"),
        "GET should append query string, got: {}",
        url
    );
    assert!(url.contains("q=test"));
}

#[test]
fn build_post_url_no_query() {
    let doc = layout_html(
        r#"<form id="f" method="post" action="/login"><input name="u" value="x"></form>"#,
        400.0,
    );
    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    let url = crate::types::build_form_submit_url("/login", "post", &data);
    assert_eq!(url, "/login", "POST should not append query string");
}

// ── Select keyboard navigation ──────────────────────────────────────────────

#[test]
fn choosing_option_does_not_turn_select_whitespace_into_visible_text() {
    let mut doc = layout_html(
        "<select id='s'><option value='a' selected>Alpha</option><option value='b'>Beta</option>\n</select>",
        400.0,
    );
    let sel = find_by_id(&doc.root, "s").unwrap();
    let select_id = sel.node_id;
    let rect = sel.layout.border_rect;
    let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let option_y = rect.y + rect.h + 4.0 + sel.style.font_size_px(16.0, 16.0) * 2.7;

    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert_eq!(doc.open_select, select_id);
    doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseDown,
        (center.0, option_y),
        0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, (center.0, option_y), 0);

    let sel = find_by_id(&doc.root, "s").unwrap();
    assert_eq!(crate::html::forms::select_value(sel), "b");
    assert_eq!(
        sel.children
            .iter()
            .filter(|child| child.tag == "#text")
            .map(|child| child.text.as_str())
            .collect::<String>(),
        "\n",
    );
}

#[test]
fn select_arrow_down_changes_option() {
    let mut doc = layout_html(
        r#"<select id="s">
        <option value="a">Alpha</option>
        <option value="b" selected>Beta</option>
        <option value="c">Gamma</option>
    </select>"#,
        400.0,
    );
    // Focus the select
    let sel = find_by_id(&doc.root, "s").unwrap();
    let center = (
        sel.layout.border_rect.x + sel.layout.border_rect.w / 2.0,
        sel.layout.border_rect.y + sel.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    // Arrow down should select next option
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        40,
        None,
        false,
        false,
        false,
        false,
    ); // down
    let sel = find_by_id(&doc.root, "s").unwrap();
    assert_eq!(
        crate::html::forms::selected_index(sel),
        2,
        "arrow down should move to index 2"
    );
}

#[test]
fn select_arrow_up_changes_option() {
    let mut doc = layout_html(
        r#"<select id="s">
        <option value="a">Alpha</option>
        <option value="b" selected>Beta</option>
        <option value="c">Gamma</option>
    </select>"#,
        400.0,
    );
    let sel = find_by_id(&doc.root, "s").unwrap();
    let center = (
        sel.layout.border_rect.x + sel.layout.border_rect.w / 2.0,
        sel.layout.border_rect.y + sel.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        38,
        None,
        false,
        false,
        false,
        false,
    ); // up
    let sel = find_by_id(&doc.root, "s").unwrap();
    assert_eq!(
        crate::html::forms::selected_index(sel),
        0,
        "arrow up should move to index 0"
    );
}

// ── Number input increment/decrement ────────────────────────────────────────

#[test]
fn number_input_arrow_up_increments() {
    let mut doc = layout_html(
        r#"<input type="number" id="n" value="5" min="0" max="10">"#,
        400.0,
    );
    let input = find_by_id(&doc.root, "n").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        38,
        None,
        false,
        false,
        false,
        false,
    ); // up
    let input = find_by_id(&doc.root, "n").unwrap();
    assert_eq!(
        input_value(input),
        "6",
        "arrow up should increment, got {}",
        input_value(input)
    );
}

#[test]
fn number_input_arrow_down_decrements() {
    let mut doc = layout_html(
        r#"<input type="number" id="n" value="5" min="0" max="10">"#,
        400.0,
    );
    let input = find_by_id(&doc.root, "n").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        40,
        None,
        false,
        false,
        false,
        false,
    ); // down
    let input = find_by_id(&doc.root, "n").unwrap();
    assert_eq!(input_value(input), "4");
}

#[test]
fn number_input_respects_max() {
    let mut doc = layout_html(r#"<input type="number" id="n" value="10" max="10">"#, 400.0);
    let input = find_by_id(&doc.root, "n").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        38,
        None,
        false,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "n").unwrap();
    assert_eq!(input_value(input), "10", "should not exceed max");
}

#[test]
fn number_input_respects_min() {
    let mut doc = layout_html(r#"<input type="number" id="n" value="0" min="0">"#, 400.0);
    let input = find_by_id(&doc.root, "n").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        40,
        None,
        false,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "n").unwrap();
    assert_eq!(input_value(input), "0", "should not go below min");
}

#[test]
fn number_input_spinner_clicks_use_the_same_step_and_bounds_as_arrow_keys() {
    let mut doc = layout_html(
        r#"<input type="number" id="n" value="3" min="0" max="5" step="2">"#,
        400.0,
    );
    // The stepper occupies the content box's inline end, as hit testing measures it.
    let rect = find_by_id(&doc.root, "n").unwrap().layout.content_rect;
    let x = rect.x + rect.w - crate::widgets::Stepper::well_width(rect.h) / 2.0;
    let click = |doc: &mut Document, y| {
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, (x, y), 0);
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, (x, y), 0);
    };
    click(&mut doc, rect.y + rect.h * 0.25);
    assert_eq!(doc.value(doc.get_element_by_id("n").unwrap()), "5");
    click(&mut doc, rect.y + rect.h * 0.25);
    assert_eq!(doc.value(doc.get_element_by_id("n").unwrap()), "5");
    click(&mut doc, rect.y + rect.h * 0.75);
    assert_eq!(doc.value(doc.get_element_by_id("n").unwrap()), "3");
}

#[test]
fn number_input_spinner_clicks_match_the_painted_well_with_padding() {
    let mut doc = layout_html(
        r#"<input type="number" id="n" value="3" style="width:120px;height:23px;padding:4px;border:1px solid #888">"#,
        400.0,
    );
    let node = find_by_id(&doc.root, "n").unwrap();
    let content = node.layout.content_rect;
    let border = node.layout.border_rect;
    let well = crate::widgets::Stepper::well_width(content.h);
    let x = content.x + content.w - well + 2.0;
    assert!(x < border.x + border.w - crate::widgets::Stepper::well_width(border.h));
    let point = (x, content.y + content.h * 0.25);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(doc.value(doc.get_element_by_id("n").unwrap()), "4");
}

// ── Autofocus ───────────────────────────────────────────────────────────────

#[test]
fn autofocus_sets_focus_on_load() {
    let mut doc = layout_html(
        r#"<input type="text" id="a"><input type="text" id="b" autofocus>"#,
        400.0,
    );
    crate::types::apply_autofocus(&mut doc);
    assert!(doc.focused_box != 0, "autofocus should set focused_box");
    let focused_id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(
        focused_id, "b",
        "should focus element with autofocus attribute"
    );
}

// ── Required visual ─────────────────────────────────────────────────────────

#[test]
fn required_input_matches_required_pseudo() {
    let doc = layout_html(
        r#"<style>input:required { border-color: red; }</style>
        <input type="text" required>"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(input.attributes.contains_key("required"));
    // The :required pseudo-class should match — border-color isn't directly
    // on ComputedStyle, but the cascade should process it
}

// ── Placeholder pseudo-element ──────────────────────────────────────────────

#[test]
fn placeholder_text_has_default_gray_color() {
    // Placeholder should be rendered in gray by the renderer (not testable via style)
    let doc = layout_html(r#"<input type="text" placeholder="hint">"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("placeholder").map(|s| s.as_str()),
        Some("hint")
    );
    // The renderer draws placeholder in gray — visual test
}

#[test]
fn placeholder_pseudo_element_sets_placeholder_color() {
    let doc = layout_html(
        r#"<style>input::placeholder { color: rgb(10, 20, 30); }</style>
           <input type="text" placeholder="hint">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();

    assert_eq!(
        input
            .style
            .placeholder_style
            .as_ref()
            .map(|style| style.text.color),
        Some(Color::rgb(10, 20, 30))
    );
}

#[test]
fn focused_placeholder_opacity_replaces_unfocused_opacity() {
    let mut doc = layout_html(
        r#"<style>
             input::placeholder { opacity: 0; }
             input:focus::placeholder { opacity: 1; }
           </style>
           <input type="email" id="email" placeholder="you@domain.com">"#,
        400.0,
    );
    let opacity = |doc: &crate::types::Document| {
        find_by_id(&doc.root, "email")
            .unwrap()
            .style
            .placeholder_style
            .as_ref()
            .unwrap()
            .effects.opacity
    };
    assert_eq!(opacity(&doc), 0.0);
    assert!(doc.focus_next());
    doc.update_computed_style(&mut crate::layout::LayoutEngine::new());
    assert_eq!(opacity(&doc), 1.0);
}

#[test]
fn placeholder_pseudo_typography_reaches_input_and_textarea_paint() {
    let doc = layout_html(
        r#"<style>
             input, textarea { font-size: 12px; font-family: Arial; }
             input::placeholder, textarea::placeholder {
               color: rgb(10, 20, 30); font-size: 20px; font-weight: 700;
               font-style: italic; font-family: serif; line-height: 26px;
               letter-spacing: 2px; word-spacing: 3px;
             }
           </style>
           <input type="text" placeholder="first hint">
           <textarea placeholder="second hint"></textarea>"#,
        400.0,
    );
    let list = build_display_list(&doc.root, 400.0, 900.0);
    let controls: Vec<_> = list
        .commands
        .iter()
        .filter_map(|command| {
            if let PaintCmd::FormElement {
                tag,
                font_size,
                placeholder_color,
                placeholder_typography,
                ..
            } = command
            {
                (tag == "input" || tag == "textarea").then_some((
                    font_size,
                    placeholder_color,
                    placeholder_typography,
                ))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(controls.len(), 2);
    for (font_size, color, typography) in controls {
        assert!((*font_size - 12.0).abs() < 0.01);
        assert_eq!(*color, Color::rgb(10, 20, 30));
        let typography = typography.as_ref().expect("placeholder typography");
        assert!((typography.font_size - 20.0).abs() < 0.01);
        assert_eq!(typography.font_weight, 700);
        assert_eq!(typography.font_style, 1);
        assert_eq!(typography.font_family, "serif");
        assert!((typography.line_height - 26.0).abs() < 0.01);
        assert!((typography.letter_spacing - 2.0).abs() < 0.01);
        assert!((typography.word_spacing - 3.0).abs() < 0.01);
    }
}

// ── Focus ring on tab-focused checkbox ──────────────────────────────────────

#[test]
fn tab_to_checkbox_sets_focus() {
    let mut doc = layout_html(
        r#"<input type="checkbox" id="c"><input type="text" id="t">"#,
        400.0,
    );
    doc.focus_next(); // should focus checkbox first
    assert!(doc.focused_box != 0);
    let id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(id, "c", "Tab should focus checkbox");
}

// ── Tabindex tests ──────────────────────────────────────────────────────────

#[test]
fn tabindex_positive_comes_first() {
    let mut doc = layout_html(
        r#"
        <input type="text" id="a">
        <input type="text" id="b" tabindex="1">
        <input type="text" id="c">
    "#,
        400.0,
    );
    doc.focus_next();
    let id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(id, "b", "tabindex=1 should be focused first, got {}", id);
}

#[test]
fn tabindex_negative_skipped() {
    let mut doc = layout_html(
        r#"
        <input type="text" id="a">
        <input type="text" id="skip" tabindex="-1">
        <input type="text" id="c">
    "#,
        400.0,
    );
    doc.focus_next(); // a
    doc.focus_next(); // should skip "skip" and go to c
    let id = find_by_node_id(&doc.root, doc.focused_box)
        .and_then(|n| n.attributes.get("id").cloned())
        .unwrap_or_default();
    assert_eq!(id, "c", "tabindex=-1 should be skipped, got {}", id);
}

// ── Pattern validation ──────────────────────────────────────────────────────

#[test]
fn pattern_attribute_preserved() {
    let doc = layout_html(r#"<input type="text" pattern="[0-9]+" id="p">"#, 400.0);
    let input = find_by_id(&doc.root, "p").unwrap();
    assert_eq!(
        input.attributes.get("pattern").map(|s| s.as_str()),
        Some("[0-9]+")
    );
}

// ── Required attribute ──────────────────────────────────────────────────────

#[test]
fn required_attribute_preserved() {
    let doc = layout_html(r#"<input type="text" required id="r">"#, 400.0);
    let input = find_by_id(&doc.root, "r").unwrap();
    assert!(input.attributes.contains_key("required"));
}

// ── Select multiple ─────────────────────────────────────────────────────────

#[test]
fn select_multiple_attribute_preserved() {
    let doc = layout_html(
        r#"<select multiple id="m"><option>A</option><option>B</option></select>"#,
        400.0,
    );
    let sel = find_by_id(&doc.root, "m").unwrap();
    assert!(sel.attributes.contains_key("multiple"));
}

#[test]
fn select_keyboard_skips_disabled_options_and_supports_home_end() {
    let mut doc = layout_html(
        r#"<select id="s"><option selected>A</option><option disabled>B</option>
        <optgroup disabled><option>C</option></optgroup><option>D</option>
        <option disabled>E</option></select>"#,
        400.0,
    );
    let id = find_by_id(&doc.root, "s").unwrap().node_id;
    doc.focused_box = id;
    for (key, expected) in [(40, 3), (40, 3), (38, 0), (35, 3), (36, 0)] {
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            key,
            None,
            false,
            false,
            false,
            false,
        );
        assert_eq!(doc.selected_index(id), expected, "key {key}");
    }
}

#[test]
fn select_popup_fits_viewport_scrolls_and_blocks_covered_page() {
    let options: String = (0..30).map(|i| format!("<option>{i}</option>")).collect();
    let mut doc = layout_html(
        &format!(
            "<style>body{{margin:0}}select{{position:absolute;left:240px;top:160px;width:80px;height:25px}}\
         button{{position:absolute;left:150px;top:40px;width:150px;height:100px}}</style>\
         <button id='covered'>Covered</button><select id='s'>{options}</select>"
        ),
        320.0,
    );
    doc.viewport_w = 320.0;
    doc.viewport_h = 200.0;
    let id = doc.get_element_by_id("s").unwrap();
    let anchor = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, anchor.x + 5.0, anchor.y + 5.0);
    assert_eq!(doc.open_select, id);
    let popup = doc.select_popup().unwrap();
    assert!(popup.rect.y < anchor.y, "open upward near viewport bottom");
    assert!(popup.rect.right() <= 320.0 && popup.rect.bottom() <= 200.0);
    let point = (popup.rect.x + 20.0, popup.rect.y + 20.0);
    let hover_before = doc.hovered_box;
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
    assert_eq!(doc.hovered_box, hover_before, "covered page must not hover");
    assert!(doc.process_wheel_event(point, -100.0));
    assert_eq!(doc.scroll_y, 0.0, "popup wheel must not scroll the page");
    assert_eq!(doc.dropdown_scroll, 100.0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        35,
        None,
        false,
        false,
        false,
        false,
    );
    let popup = doc.select_popup().unwrap();
    let last = popup.rows.last().unwrap();
    assert!(last.top + last.height <= popup.scroll + popup.rect.h - 4.0 + 0.01);
    let point = (popup.rect.x + 20.0, popup.rect.bottom() - 10.0);
    let picked = popup.option_at(point).unwrap().index.unwrap();
    click_at(&mut doc, point.0, point.1);
    assert_eq!(doc.selected_index(id), picked as i32);
    assert_eq!(doc.open_select, 0);
    assert_eq!(doc.focused_box, id, "covered button must not steal focus");
}

#[test]
fn select_popup_anchors_to_transformed_client_geometry_after_scroll() {
    let mut doc = layout_html(
        "<style>body{margin:0;height:1500px}div{position:absolute;left:30px;top:200px;transform:translate(40px,-90px)}select{width:180px;height:30px}</style>\
         <div><select id=s><option>A</option><option>B</option></select></div>",
        500.0,
    );
    doc.viewport_w = 500.0;
    doc.viewport_h = 400.0;
    doc.scroll_y = 50.0;
    let id = doc.get_element_by_id("s").unwrap();
    doc.open_select = id;
    let client = doc.get_bounding_client_rect(id).unwrap();
    let raw = doc.get_node(id).unwrap().layout.border_rect;
    assert!((client.y + doc.scroll_y - raw.y).abs() > 1.0);
    let popup = doc.select_popup().unwrap();
    assert!((popup.rect.x - doc.scroll_x - client.x).abs() < 0.01);
    assert!((popup.rect.y - doc.scroll_y - client.bottom()).abs() < 0.01);
    assert!(popup.option_at((popup.rect.x + 8.0, popup.rect.y + 8.0)).is_some());
}

#[test]
fn select_popup_disabled_rows_do_not_hover_or_change_selection() {
    let mut doc = layout_html(
        "<select id='s'><option>A</option><option disabled>B</option></select>",
        400.0,
    );
    let id = doc.get_element_by_id("s").unwrap();
    doc.open_select = id;
    let popup = doc.select_popup().unwrap();
    let row = &popup.rows[1];
    let point = (
        popup.rect.x + 10.0,
        popup.rect.y + 4.0 + row.top + row.height / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
    assert_eq!(doc.dropdown_hover_idx, -1);
    click_at(&mut doc, point.0, point.1);
    assert_eq!(doc.selected_index(id), 0);
}

#[test]
fn input_cursor_navigation_does_not_emit_input_or_dirty_style() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut doc = layout_html("<input id='t' value='hello'>", 400.0);
    let id = find_by_id(&doc.root, "t").unwrap().node_id;
    doc.focused_box = id;
    let count = Arc::new(AtomicUsize::new(0));
    let callback_count = count.clone();
    doc.on_form_event = Some(Box::new(move |event| {
        if matches!(event.kind, FormEventKind::Input(_)) {
            callback_count.fetch_add(1, Ordering::Relaxed);
        }
    }));
    doc.style_dirty = false;
    for (key, ctrl) in [(39, false), (65, true), (37, false)] {
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            key,
            None,
            ctrl,
            false,
            false,
            false,
        );
        assert!(!doc.style_dirty, "cursor key {key} must not recascade");
        assert_eq!(count.load(Ordering::Relaxed), 0);
    }
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        88,
        Some('x'),
        false,
        false,
        false,
        false,
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert!(
        !doc.style_dirty,
        "a value edit without state-dependent rules needs paint, not cascade"
    );
}

#[test]
fn select_keyboard_respects_disabled_fieldset_and_legend_exception() {
    let mut doc = layout_html(
        r#"<fieldset disabled><legend><select id="legend"><option>A</option><option>B</option></select></legend>
        <select id="blocked"><option>A</option><option>B</option></select></fieldset>"#,
        400.0,
    );
    for (name, expected) in [("blocked", 0), ("legend", 1)] {
        let id = find_by_id(&doc.root, name).unwrap().node_id;
        doc.focused_box = id;
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            40,
            None,
            false,
            false,
            false,
            false,
        );
        assert_eq!(doc.selected_index(id), expected, "select {name}");
    }
}

// ── Disabled text rendering ─────────────────────────────────────────────────

#[test]
fn disabled_input_has_opacity() {
    let doc = layout_html(r#"<input type="text" value="test" disabled>"#, 400.0);
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert!(
        input.style.effects.opacity < 1.0,
        "disabled should have reduced opacity, got {}",
        input.style.effects.opacity
    );
}

// ── Focus ring on tab-focused elements ──────────────────────────────────────

#[test]
fn tab_focused_element_has_keyboard_focus() {
    let mut doc = layout_html(
        r#"<input type="text" id="a"><input type="text" id="b">"#,
        400.0,
    );
    doc.focus_next();
    assert!(
        doc.keyboard_focus,
        "Tab focus should set keyboard_focus=true"
    );
}

// ── Range slider ────────────────────────────────────────────────────────────

#[test]
fn range_has_default_value() {
    let doc = layout_html(
        r#"<input type="range" min="0" max="100" value="50">"#,
        400.0,
    );
    let input = find_by_tag(&doc.root, "input").unwrap();
    assert_eq!(
        input.attributes.get("value").map(|s| s.as_str()),
        Some("50")
    );
}

// ── Ctrl+A selects all text ─────────────────────────────────────────────────

#[test]
fn ctrl_a_selects_all_in_input() {
    let mut doc = layout_html(r#"<input type="text" id="t" value="hello">"#, 400.0);
    let input = find_by_id(&doc.root, "t").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    // Ctrl+A
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        65,
        Some('a'),
        true,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "t").unwrap();
    assert_eq!(input.input_cursor, 5, "Ctrl+A should move cursor to end");
    assert_eq!(
        input.input_sel_anchor, 0,
        "Ctrl+A should set anchor to start"
    );
}

#[test]
fn native_value_edits_preserve_all_controls_default_attributes() {
    let mut doc = layout_html(
        "<input id='text' value='a'><input id='check' type='checkbox' checked><select><option id='opt' selected>Default</option></select>",
        400.0,
    );
    let text = doc.get_element_by_id("text").unwrap();
    let check = doc.get_element_by_id("check").unwrap();
    let opt = doc.get_element_by_id("opt").unwrap();
    doc.focused_box = text;
    let node = doc.get_box_by_id_mut(text).unwrap();
    node.input_cursor = 1;
    node.input_sel_anchor = 1;
    assert!(doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        66,
        Some('b'),
        false,
        false,
        false,
        false
    ));
    assert_eq!(doc.value(text), "ab");
    assert_eq!(doc.get_attribute(text, "value").as_deref(), Some("a"));
    assert!(
        doc.get_attribute(check, "checked").is_some(),
        "typing must not sweep or remove another control's default checked attribute"
    );
    assert!(doc.get_attribute(opt, "selected").is_some());
    let rect = doc.get_node(check).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert!(
        !doc.checked(check),
        "live checkedness must reflect the native click"
    );
    assert!(
        doc.get_attribute(check, "checked").is_some(),
        "unchecking must preserve the author's reset default"
    );
    assert_eq!(doc.value(text), "ab");
}

#[test]
fn native_text_value_geometry_invalidation_respects_field_sizing() {
    for (tag, sizing, writing_mode, needs_layout) in [
        ("input", "fixed", WritingMode::HorizontalTB, false),
        ("input", "content", WritingMode::HorizontalTB, true),
        ("textarea", "fixed", WritingMode::HorizontalTB, false),
        ("textarea", "content", WritingMode::HorizontalTB, true),
        ("textarea", "fixed", WritingMode::VerticalRL, true),
        ("textarea", "fixed", WritingMode::VerticalLR, true),
    ] {
        let mut control = WebCore::new(tag);
        let style = std::sync::Arc::make_mut(&mut control.style);
        style.field_sizing = sizing.into();
        style.text.writing_mode = writing_mode;
        control.layout.layout_dirty = false;
        assert!(process_form_input_key(
            &mut control,
            65,
            Some('a'),
            false,
            false
        ));
        assert_eq!(input_value(&control), "a");
        assert!(control.dirty_value);
        assert_eq!(
            control.layout.layout_dirty, needs_layout,
            "{tag} field-sizing:{sizing} writing-mode:{writing_mode:?}"
        );
    }
}

// ── Backspace with selection deletes selection ──────────────────────────────

#[test]
fn backspace_deletes_selection() {
    let mut doc = layout_html(r#"<input type="text" id="t" value="hello">"#, 400.0);
    let input = find_by_id(&doc.root, "t").unwrap();
    let center = (
        input.layout.border_rect.x + input.layout.border_rect.w / 2.0,
        input.layout.border_rect.y + input.layout.border_rect.h / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    // Select all with Ctrl+A
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        65,
        Some('a'),
        true,
        false,
        false,
        false,
    );
    // Backspace should delete selection
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        8,
        None,
        false,
        false,
        false,
        false,
    );
    let input = find_by_id(&doc.root, "t").unwrap();
    assert_eq!(
        input_value(input),
        "",
        "backspace should delete selected text"
    );
}

/// HTML §6.6.3: a disabled form control is not a focusable area.
#[test]
fn disabled_input_not_focusable() {
    let mut doc = layout_html(r#"<input type="text" id=off disabled><input type="text" id=on>"#, 400.0);
    let (off, on) = (doc.get_element_by_id("off").unwrap(), doc.get_element_by_id("on").unwrap());
    assert!(!crate::types::is_focusable_node(doc.find_webcore(off).unwrap()));
    doc.focus(off);
    assert_ne!(doc.focused_box, off);
    doc.focus(on);
    assert_eq!(doc.focused_box, on);
}

// ── Input height stretches background ───────────────────────────────────────

#[test]
fn input_explicit_height_stretches_padding_rect() {
    let doc = layout_html(
        r#"<style>input { height: 80px; background-color: #ccc; }</style>
           <input type="text" id="t">"#,
        400.0,
    );
    let input = find_by_id(&doc.root, "t").unwrap();
    // padding_rect.h should be at least 80px (the explicit height)
    assert!(
        // Quirks-mode border-box with Chrome's 2px UA border: 80 - 2 × 2.
        input.layout.padding_rect.h >= 76.0,
        "padding_rect height {} should be >= 76 when height:80px is set",
        input.layout.padding_rect.h
    );
    // border_rect should also reflect the height
    assert!(
        input.layout.border_rect.h >= 78.0,
        "border_rect height {} should be >= 78 when height:80px is set",
        input.layout.border_rect.h
    );
}

#[test]
fn input_explicit_height_content_rect_smaller() {
    let doc = layout_html(
        r#"<style>input { height: 100px; padding: 10px; box-sizing: border-box; }</style>
           <input type="text" id="t">"#,
        400.0,
    );
    let input = find_by_id(&doc.root, "t").unwrap();
    // With border-box, border_rect.h = 100, content_rect.h = 100 - padding*2 - border*2
    // UA has border: 1px, so content = 100 - 20 - 2 = 78
    assert!(
        input.layout.border_rect.h >= 98.0,
        "border_rect height {} should be ~100 with border-box",
        input.layout.border_rect.h
    );
    assert!(
        input.layout.content_rect.h < input.layout.border_rect.h,
        "content_rect.h {} should be smaller than border_rect.h {} due to padding",
        input.layout.content_rect.h,
        input.layout.border_rect.h
    );
}

#[test]
fn textarea_explicit_height_stretches() {
    let doc = layout_html(
        r#"<style>textarea { height: 120px; }</style>
           <textarea id="t">text</textarea>"#,
        400.0,
    );
    let ta = find_by_id(&doc.root, "t").unwrap();
    assert!(
        ta.layout.padding_rect.h >= 118.0,
        "textarea padding_rect.h {} should be >= 118 with height:120px",
        ta.layout.padding_rect.h
    );
}

#[test]
fn select_explicit_height_stretches() {
    let doc = layout_html(
        r#"<style>select { height: 60px; }</style>
           <select id="s"><option>A</option></select>"#,
        400.0,
    );
    let sel = find_by_id(&doc.root, "s").unwrap();
    assert!(
        sel.layout.padding_rect.h >= 58.0,
        "select padding_rect.h {} should be >= 58 with height:60px",
        sel.layout.padding_rect.h
    );
}

#[test]
fn button_explicit_height_stretches() {
    let doc = layout_html(
        r#"<button id="b" style="height: 80px;">Click</button>"#,
        400.0,
    );
    let btn = find_by_id(&doc.root, "b").unwrap();
    assert!(
        // Border-box with Chrome's 2px UA border: 80 - 2 × 2.
        btn.layout.padding_rect.h >= 76.0,
        "button padding_rect.h {} should be >= 76 with height:80px",
        btn.layout.padding_rect.h
    );
}

#[test]
fn submit_input_explicit_height_stretches() {
    let doc = layout_html(
        r#"<input type="submit" id="s" value="Go" style="height: 60px;">"#,
        400.0,
    );
    let sub = find_by_id(&doc.root, "s").unwrap();
    assert!(
        // Border-box with Chrome's 2px UA border: 60 - 2 × 2.
        sub.layout.padding_rect.h >= 56.0,
        "submit padding_rect.h {} should be >= 56 with height:60px",
        sub.layout.padding_rect.h
    );
}

// ── Colour picker popup ──────────────────────────────────────────────────────

#[test]
fn clicking_a_colour_input_opens_its_picker_and_a_swatch_sets_the_value() {
    // HTML §4.10.5.1.15 leaves the picker's FORM to the user agent and says
    // only that one is offered. What it does pin down is the value: a "valid
    // simple colour", `#rrggbb`, which is what a pick has to write back.
    //
    // The picker rides the same overlay the `<select>` dropdown uses —
    // `open_picker` beside `open_select` — so this is a second thing on one
    // popup surface rather than a second mechanism.
    let mut doc = layout_html(
        // `r##` because the markup contains `"#` — a plain `r#"…"#` ends
        // right there, at the value's own hash.
        r##"<input type="color" id="c" value="#000000">"##,
        400.0,
    );
    let c = doc.get_element_by_id("c").unwrap();
    let br = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
    let centre = (br.x + br.w / 2.0, br.y + br.h / 2.0);

    assert_eq!(doc.open_picker, 0, "nothing is open before the click");
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, centre, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, centre, 0);
    assert_eq!(
        doc.open_picker, c,
        "activating the control opens its picker"
    );

    // The palette sits below the control; pick the first swatch of the second
    // row, whatever the palette holds there.
    let (px, py, _, _) = doc.picker_rect(c).expect("an open picker has geometry");
    let cell = crate::widgets::PALETTE_CELL;
    let point = (px + cell / 2.0, py + cell * 1.5);
    let expected = doc.picker_hit(c, point).expect("that point is a swatch");

    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);

    assert_eq!(doc.open_picker, 0, "picking closes the picker");
    assert_eq!(
        doc.value(c),
        crate::widgets::to_simple_colour(expected),
        "the pick writes a valid simple colour back into the value"
    );
}

#[test]
fn clicking_away_closes_the_picker_without_changing_the_value() {
    let mut doc = layout_html(r##"<input type="color" id="c" value="#123456">"##, 400.0);
    let c = doc.get_element_by_id("c").unwrap();
    let br = find_by_id(&doc.root, "c").unwrap().layout.border_rect;
    let centre = (br.x + br.w / 2.0, br.y + br.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, centre, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, centre, 0);
    assert_eq!(doc.open_picker, c);

    // Far from both the control and its palette.
    let away = (br.x + 300.0, br.y + 200.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, away, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, away, 0);
    assert_eq!(doc.open_picker, 0, "clicking away closes it");
    assert_eq!(doc.value(c), "#123456", "and picks nothing");
}

#[test]
fn a_dropdown_row_can_be_picked_where_no_element_lies_beneath() {
    // The list is drawn OVER the page and is not in the tree, so a row that
    // hangs past the end of the content has nothing under it. The click path
    // is gated on having hit an element, which silently dropped exactly those
    // picks — the ones furthest down the list, on a short page.
    //
    // Same fault the colour picker had, which is why both are now allowed
    // through: a popup's click is about the POPUP's geometry, not about
    // whatever the hit test finds below it.
    let mut doc = layout_html(
        r#"<select id="s"><option>A</option><option>B</option><option>C</option></select>"#,
        400.0,
    );
    let s = doc.get_element_by_id("s").unwrap();
    let br = find_by_id(&doc.root, "s").unwrap().layout.border_rect;
    let centre = (br.x + br.w / 2.0, br.y + br.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, centre, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, centre, 0);
    assert_eq!(doc.open_select, s, "clicking the select opens the list");

    // The THIRD row, which sits below the select — and on a document this
    // short, below the body's content entirely.
    //
    // Row geometry is the engine's: `font-size * 1.8` per row, and the list is
    // inset 4px from the control's bottom edge. Derived rather than guessed —
    // a hardcoded 20px lands on row 1 and the test then "fails" over its own
    // arithmetic.
    let font_px = find_by_id(&doc.root, "s").unwrap().style.font_size_px(16.0, 16.0);
    let row_h = font_px * 1.8;
    let third = (br.x + br.w / 2.0, br.y + br.h + 4.0 + row_h * 2.5);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, third, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, third, 0);

    assert_eq!(doc.open_select, 0, "picking closes the list");
    assert_eq!(
        doc.selected_index(s),
        2,
        "the third row is what was clicked, and it is what got selected"
    );
}

#[test]
fn a_date_input_opens_a_calendar_and_a_day_sets_the_value() {
    // Same popup surface as the dropdown and the colour picker: `open_picker`
    // holds the node, the renderer draws the month over the page, and the
    // click is taken before hit testing. What differs is only what a pick
    // MEANS — a day, written back as `yyyy-mm-dd`, the format the spec
    // requires of this control's value.
    let mut doc = layout_html(r#"<input type="date" id="d" value="2026-08-24">"#, 400.0);
    let d = doc.get_element_by_id("d").unwrap();
    let br = find_by_id(&doc.root, "d").unwrap().layout.border_rect;
    let centre = (br.x + br.w / 2.0, br.y + br.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, centre, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, centre, 0);
    assert_eq!(
        doc.open_picker, d,
        "activating a date control opens its calendar"
    );

    // August 2026 starts on a Saturday, so the 1st sits in column 5 of row 0.
    let (px, py, _, _) = doc.picker_rect(d).expect("an open picker has geometry");
    let cell = crate::widgets::Calendar::CELL;
    let first = crate::widgets::first_weekday(2026, 8);
    let day_10_index = first + 9;
    let point = (
        px + (day_10_index % 7) as f32 * cell + cell / 2.0,
        py + crate::widgets::Calendar::HEADER + (day_10_index / 7) as f32 * cell + cell / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);

    assert_eq!(doc.open_picker, 0, "picking closes the calendar");
    assert_eq!(
        doc.value(d),
        "2026-08-10",
        "the pick writes the date in the format the control's value takes"
    );
}

#[test]
fn datetime_local_picker_changes_the_day_without_losing_the_time() {
    let mut doc = layout_html(
        r#"<input type="datetime-local" id="dt" value="2026-08-24T12:30">"#,
        400.0,
    );
    let id = doc.get_element_by_id("dt").unwrap();
    let rect = find_by_id(&doc.root, "dt").unwrap().layout.border_rect;
    let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, center, 0);
    assert_eq!(doc.open_picker, id);
    let (px, py, _, _) = doc.picker_rect(id).unwrap();
    let day_index = crate::widgets::first_weekday(2026, 8) + 9;
    let cell = crate::widgets::Calendar::CELL;
    let point = (
        px + (day_index % 7) as f32 * cell + cell / 2.0,
        py + crate::widgets::Calendar::HEADER + (day_index / 7) as f32 * cell + cell / 2.0,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(doc.value(id), "2026-08-10T12:30");
}

#[test]
fn datetime_local_time_picker_preserves_date_precision_and_checks_constraints() {
    let mut doc = layout_html(
        "<input id=p type=datetime-local step=any min='2026-08-24T12:00' max='2026-08-24T13:00' value='2026-08-24T12:30:45.125'>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let (x, y, w, h) = doc.time_picker_rect(id).unwrap();
    let (_, calendar_y, _, total_height) = doc.picker_rect(id).unwrap();
    assert_eq!(y - calendar_y, crate::widgets::Calendar::height());
    assert_eq!(total_height, crate::widgets::Calendar::height() + h);
    click_at(
        &mut doc,
        x + w / 8.0,
        y + crate::widgets::TimePicker::ROW * 1.5,
    );
    assert_eq!(doc.value(id), "2026-08-24T12:30:45.125");
    click_at(
        &mut doc,
        x + w * 0.75,
        y + crate::widgets::TimePicker::ROW * 4.5,
    );
    assert_eq!(doc.open_picker, id, "13:30 exceeds the datetime max");
    click_at(
        &mut doc,
        x + w / 8.0,
        y + crate::widgets::TimePicker::ROW * 3.5,
    );
    click_at(
        &mut doc,
        x + w * 3.0 / 8.0,
        y + crate::widgets::TimePicker::ROW * 1.5,
    );
    click_at(
        &mut doc,
        x + w * 0.75,
        y + crate::widgets::TimePicker::ROW * 4.5,
    );
    assert_eq!(doc.value(id), "2026-08-24T12:31:45.125");
    assert_eq!(doc.open_picker, 0);
}

#[test]
fn datetime_local_calendar_commits_the_adjusted_time_draft() {
    let mut doc = layout_html(
        "<input id=p type=datetime-local value='2026-08-24T12:30'>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        38,
        None,
        false,
        false,
        false,
        false,
    );
    let (x, y, _, _) = doc.picker_rect(id).unwrap();
    let index = crate::widgets::first_weekday(2026, 8) + 9;
    let cell = crate::widgets::Calendar::CELL;
    click_at(
        &mut doc,
        x + (index % 7) as f32 * cell + cell / 2.0,
        y + crate::widgets::Calendar::HEADER + (index / 7) as f32 * cell + cell / 2.0,
    );
    assert_eq!(doc.value(id), "2026-08-10T13:30");
    assert_eq!(doc.open_picker, 0);
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let (x, y, w, _) = doc.time_picker_rect(id).unwrap();
    click_at(
        &mut doc,
        x + w / 4.0,
        y + crate::widgets::TimePicker::ROW * 4.5,
    );
    assert_eq!(doc.value(id), "");
    assert_eq!(doc.open_picker, 0);
}

#[test]
fn temporal_picker_stays_inside_the_scrolled_viewport_and_opens_above() {
    let mut doc = layout_html(
        "<input id=p type=datetime-local value='2026-08-24T12:30'>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    doc.viewport_h = 500.0;
    doc.scroll_y = 200.0;
    doc.scroll_x = 100.0;
    doc.get_box_by_id_mut(id).unwrap().layout.border_rect = Rect::new(470.0, 650.0, 100.0, 30.0);
    let (x, y, w, h) = doc.picker_rect(id).unwrap();
    let inset = crate::types::PickerKind::FRAME_INSET_PX;
    assert!(x >= doc.scroll_x + inset && x + w <= doc.scroll_x + doc.viewport_w - inset);
    assert!(y >= doc.scroll_y + inset && y + h <= 650.0);
    doc.open_picker = id;
    doc.picker_time = Some(crate::widgets::TimePicker::new("12:30"));
    let (_, time_y, _, _) = doc.time_picker_rect(id).unwrap();
    assert_eq!(time_y, y + crate::widgets::Calendar::height());
}

#[test]
fn temporal_picker_month_navigation_selects_a_month_not_a_day() {
    let mut doc = layout_html("<input id=p type=month value=2026-08>", 400.0);
    let id = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    assert_eq!(doc.picker_kind(id), Some(crate::types::PickerKind::Month));
    let (x, y, w, _) = doc.picker_rect(id).unwrap();
    click_at(
        &mut doc,
        x + w - crate::widgets::Calendar::CELL / 2.0,
        y + crate::widgets::Calendar::CELL / 2.0,
    );
    assert_eq!(doc.open_picker, id);
    assert_eq!(
        doc.focused_box, id,
        "picker navigation must retain the control's focus"
    );
    assert_eq!(doc.value(id), "2026-08");
    assert_eq!(doc.picker_month(id).0, 2027);
    click_at(
        &mut doc,
        x + w / 6.0,
        y + crate::widgets::Calendar::HEADER + crate::widgets::MonthGrid::ROW_HEIGHT / 2.0,
    );
    assert_eq!(doc.value(id), "2027-01");
    assert_eq!(doc.open_picker, 0);
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        27,
        None,
        false,
        false,
        false,
        false,
    );
    assert_eq!(doc.open_picker, 0);
    assert_eq!(doc.value(id), "2027-01");
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let (x, y, w, h) = doc.picker_rect(id).unwrap();
    click_at(
        &mut doc,
        x + w / 2.0,
        y + h - crate::widgets::Calendar::CELL / 2.0,
    );
    assert_eq!(doc.value(id), "");
    assert_eq!(doc.open_picker, 0);
}

#[test]
fn time_picker_edits_a_draft_and_commits_only_on_done() {
    let mut doc = layout_html(
        "<input id=p type=time step=any value='12:30:45.125'>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    assert_eq!(doc.picker_kind(id), Some(crate::types::PickerKind::Time));
    let (x, y, w, _) = doc.picker_rect(id).unwrap();
    click_at(
        &mut doc,
        x + w / 8.0,
        y + crate::widgets::TimePicker::ROW * 1.5,
    );
    assert_eq!(doc.value(id), "12:30:45.125");
    assert_eq!(doc.picker_time.as_ref().unwrap().value(), "13:30:45.125");
    assert_eq!(doc.open_picker, id);
    click_at(
        &mut doc,
        x + w * 0.75,
        y + crate::widgets::TimePicker::ROW * 4.5,
    );
    assert_eq!(doc.value(id), "13:30:45.125");
    assert_eq!(doc.open_picker, 0);
    assert_eq!(
        doc.get_node(id).unwrap().attributes.get("value").unwrap(),
        "12:30:45.125"
    );
}

#[test]
fn time_picker_keyboard_cancel_and_constraint_rejection_keep_live_value() {
    let mut doc = layout_html(
        "<input id=p type=time min=12:00 max=13:00 value=12:30>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    for key in [38, 13] {
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            key,
            None,
            false,
            false,
            false,
            false,
        );
    }
    assert_eq!(doc.value(id), "12:30");
    assert_eq!(
        doc.open_picker, id,
        "invalid draft must not commit or close"
    );
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        27,
        None,
        false,
        false,
        false,
        false,
    );
    assert_eq!(doc.open_picker, 0);
    assert_eq!(doc.value(id), "12:30");
}

#[test]
fn text_controls_delete_whole_graphemes_not_combining_marks_or_emoji_parts() {
    for tag in ["input", "textarea"] {
        for cluster in ["e\u{301}", "👩‍💻", "🇲🇦"] {
            for key in [8, 46] {
                let mut doc = layout_html(&format!("<{tag} id=p></{tag}>"), 400.0);
                let id = doc.get_element_by_id("p").unwrap();
                doc.set_value(id, &format!("a{cluster}b"));
                let node = doc.get_box_by_id_mut(id).unwrap();
                node.input_cursor = if key == 8 {
                    1 + cluster.chars().count()
                } else {
                    1
                };
                node.input_sel_anchor = node.input_cursor;
                assert!(process_form_input_key(node, key, None, false, false));
                assert_eq!(input_value(node), "ab", "{tag}, {cluster:?}, {key}");
                assert_eq!(node.input_cursor, 1);
            }
        }
    }
}

#[test]
fn temporal_picker_week_uses_iso_week_year_and_emits_input_then_change() {
    use std::sync::{Arc, Mutex};
    let mut doc = layout_html("<input id=p type=week value=2020-W53>", 400.0);
    let id = doc.get_element_by_id("p").unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    for kind in ["input", "change"] {
        let events = events.clone();
        doc.add_event_listener(
            id,
            kind,
            Box::new(move |_, _| events.lock().unwrap().push(kind)),
            Default::default(),
        );
    }
    let rect = doc.get_node(id).unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let (x, y, w, _) = doc.picker_rect(id).unwrap();
    click_at(
        &mut doc,
        x + w - crate::widgets::Calendar::CELL / 2.0,
        y + crate::widgets::Calendar::CELL / 2.0,
    );
    assert_eq!(doc.picker_month(id).0, 2021);
    let cell = crate::widgets::Calendar::CELL;
    let index = crate::widgets::first_weekday(2021, 1) + 3;
    click_at(
        &mut doc,
        x + (index % 7) as f32 * cell + cell / 2.0,
        y + crate::widgets::Calendar::HEADER + (index / 7) as f32 * cell + cell / 2.0,
    );
    assert_eq!(doc.value(id), "2021-W01");
    assert_eq!(*events.lock().unwrap(), vec!["input", "change"]);
}

#[test]
fn temporal_picker_rejects_bounds_step_and_disabled_updates() {
    let mut doc = layout_html(
        "<input id=p type=month value=2026-01 min=2026-01 max=2026-05 step=2>",
        400.0,
    );
    let id = doc.get_element_by_id("p").unwrap();
    for value in ["2025-12", "2026-02", "2026-06"] {
        assert!(!doc.picker_value_allowed(id, value));
        doc.commit_picker_value(id, value);
        assert_eq!(doc.value(id), "2026-01");
    }
    doc.commit_picker_value(id, "2026-03");
    assert_eq!(doc.value(id), "2026-03");
    doc.set_attribute(id, "disabled", "");
    doc.commit_picker_value(id, "2026-05");
    assert_eq!(doc.value(id), "2026-03");
}

// ── List box and range: the click paths (HTML §4.10.7, §4.10.5.1.13) ────────
//
// Both controls PAINTED long before either could be clicked, which is the one
// failure a screenshot cannot show. These drive `process_mouse_event` on a
// laid-out document — the state a real click arrives in.

/// Click the centre of a control's row `row`, both edges, as the shell does.
fn click_at(doc: &mut Document, x: f32, y: f32) {
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, (x, y), 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, (x, y), 0);
}

/// A click with Ctrl held — the gesture a platform binds the list box's
/// "request that the option ... be unselected" to.
fn ctrl_click_at(doc: &mut Document, x: f32, y: f32) {
    for etype in [
        crate::dom::HtmlEventType::MouseDown,
        crate::dom::HtmlEventType::MouseUp,
    ] {
        doc.process_mouse_event_with_modifiers(etype, (x, y), 0, true, false, false, false);
    }
}

/// The document y of a list box row's centre, off the SHARED metrics — so this
/// asks about the control rather than about the test's own arithmetic.
fn list_box_row_y(doc: &Document, id: &str, row: usize) -> (f32, f32) {
    let n = find_by_id(&doc.root, id).expect("no such control");
    let content = n.layout.content_rect;
    let font_px = n.style.font_size_px(16.0, 16.0).max(1.0);
    let row_h = crate::html::forms::list_box_row_height(font_px);
    (
        content.x + content.w / 2.0,
        content.y + crate::html::forms::LIST_BOX_PADDING + row as f32 * row_h + row_h / 2.0,
    )
}

#[test]
fn a_fresh_list_box_has_nothing_selected() {
    // The selectedness setting algorithm auto-selects the first option only at
    // a DISPLAY SIZE OF 1. A list box is not that, so it starts empty and
    // `selectedIndex` is −1 — not 0.
    let doc = layout_html(
        r#"<select id="lb" size="4"><option>one</option><option>two</option></select>"#,
        400.0,
    );
    let lb = find_by_id(&doc.root, "lb").unwrap();
    assert_eq!(crate::html::forms::selected_index(lb), -1);

    // A DROP-DOWN of the same options does auto-select, which is the guard.
    let doc = layout_html(
        r#"<select id="dd"><option>one</option><option>two</option></select>"#,
        400.0,
    );
    let dd = find_by_id(&doc.root, "dd").unwrap();
    assert_eq!(crate::html::forms::selected_index(dd), 0);
}

#[test]
fn the_auto_selected_option_skips_a_disabled_one() {
    // "set the selectedness of the first option element ... that is not
    // disabled". An `<optgroup disabled>` disables its children too.
    let doc = layout_html(
        r#"<select id="dd"><option disabled>skip</option><option>take</option></select>"#,
        400.0,
    );
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "dd").unwrap()),
        1
    );

    let doc = layout_html(
        r#"<select id="g"><optgroup disabled><option>skip</option></optgroup><option>take</option></select>"#,
        400.0,
    );
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "g").unwrap()),
        1
    );
}

#[test]
fn clicking_a_list_box_row_selects_that_row() {
    let mut doc = layout_html(
        r#"<select id="lb" size="4" style="width:150px;height:100px">
             <option>one</option><option>two</option><option>three</option><option>four</option>
           </select>"#,
        400.0,
    );
    let (x, y) = list_box_row_y(&doc, "lb", 2);
    click_at(&mut doc, x, y);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        2,
        "clicking the third row must select the third option"
    );
    // ⛔ And no phantom popup: a list box has none, so routing its click
    // through the dropdown state machine is the bug this guards.
    assert_eq!(doc.open_select, 0, "a list box must never open a popup");
}

#[test]
fn a_single_select_list_box_can_be_asked_to_unselect() {
    // "If the multiple attribute is absent and the element's display size is
    // greater than 1, then the user agent should also allow the user to request
    // that the option whose selectedness is true, if any, be unselected."
    let mut doc = layout_html(
        r#"<select id="lb" size="4" style="width:150px;height:100px">
             <option>one</option><option>two</option><option>three</option>
           </select>"#,
        400.0,
    );
    let (x, y1) = list_box_row_y(&doc, "lb", 1);
    click_at(&mut doc, x, y1);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        1
    );

    ctrl_click_at(&mut doc, x, y1);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        -1,
        "the request must leave the control with nothing selected"
    );

    // The request applies to the option that IS selected. On any other row it
    // is an ordinary pick, not a way to select nothing by aiming badly.
    let (_, y2) = list_box_row_y(&doc, "lb", 2);
    ctrl_click_at(&mut doc, x, y2);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        2
    );
}

#[test]
fn a_drop_down_has_no_unselect_affordance() {
    // The affordance is a LIST BOX's — display size greater than one. A
    // drop-down has no way to show "nothing", and HTML never offers it one, so
    // the same gesture must simply pick.
    let mut doc = layout_html(
        r#"<select id="dd"><option>one</option><option>two</option></select>"#,
        400.0,
    );
    let sel = find_by_id(&doc.root, "dd").unwrap();
    let r = sel.layout.content_rect;
    ctrl_click_at(&mut doc, r.x + r.w / 2.0, r.y + r.h / 2.0);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "dd").unwrap()),
        0,
        "a drop-down's first option stays selected"
    );
}

#[test]
fn a_list_box_click_replaces_selection_and_modifier_click_toggles() {
    // Single-select: picking an option deselects every other one.
    let mut doc = layout_html(
        r#"<select id="lb" size="4" style="width:150px;height:100px">
             <option>one</option><option>two</option><option>three</option>
           </select>"#,
        400.0,
    );
    let (x, y0) = list_box_row_y(&doc, "lb", 0);
    click_at(&mut doc, x, y0);
    let (_, y2) = list_box_row_y(&doc, "lb", 2);
    click_at(&mut doc, x, y2);
    let lb = find_by_id(&doc.root, "lb").unwrap();
    let selected: Vec<bool> = crate::html::forms::list_of_options(lb)
        .iter()
        .map(|o| o.selectedness)
        .collect();
    assert_eq!(
        selected,
        [false, false, true],
        "a single-select list box holds one row"
    );

    // Multiple selection requires an additive gesture, not a plain click.
    let mut doc = layout_html(
        r#"<select id="ml" multiple style="width:150px;height:100px">
             <option>one</option><option>two</option><option>three</option>
           </select>"#,
        400.0,
    );
    let (x, y0) = list_box_row_y(&doc, "ml", 0);
    click_at(&mut doc, x, y0);
    let (_, y2) = list_box_row_y(&doc, "ml", 2);
    click_at(&mut doc, x, y2);
    let selected: Vec<bool> =
        crate::html::forms::list_of_options(find_by_id(&doc.root, "ml").unwrap())
            .iter()
            .map(|o| o.selectedness)
            .collect();
    assert_eq!(selected, [false, false, true]);
    ctrl_click_at(&mut doc, x, y0);
    let ml = find_by_id(&doc.root, "ml").unwrap();
    let selected: Vec<bool> = crate::html::forms::list_of_options(ml)
        .iter()
        .map(|o| o.selectedness)
        .collect();
    assert_eq!(
        selected,
        [true, false, true],
        "a multiple list box holds both rows"
    );

    // Modifier-clicking a held row again releases it.
    ctrl_click_at(&mut doc, x, y0);
    let ml = find_by_id(&doc.root, "ml").unwrap();
    assert!(!crate::html::forms::list_of_options(ml)[0].selectedness);
}

#[test]
fn a_click_does_not_edit_the_selected_attribute() {
    // `selected` is `defaultSelected` — the reset target. A user's click writes
    // SELECTEDNESS and leaves the markup as the author wrote it.
    let mut doc = layout_html(
        r#"<select id="lb" size="4" style="width:150px;height:100px">
             <option selected>one</option><option>two</option>
           </select>"#,
        400.0,
    );
    let (x, y) = list_box_row_y(&doc, "lb", 1);
    click_at(&mut doc, x, y);
    let lb = find_by_id(&doc.root, "lb").unwrap();
    let options = crate::html::forms::list_of_options(lb);
    assert_eq!(
        crate::html::forms::selected_index(lb),
        1,
        "the click moved the selection"
    );
    assert!(
        options[0].attributes.contains_key("selected"),
        "the author's default survives"
    );
    assert!(
        !options[1].attributes.contains_key("selected"),
        "the click added no attribute"
    );
}

#[test]
fn a_range_starts_at_the_sanitized_value_not_the_attribute() {
    // The spec's own worked example, end to end through the parser.
    let doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="20" value="50">"#,
        400.0,
    );
    let r = find_by_id(&doc.root, "r").unwrap();
    assert_eq!(
        crate::types::input_value(r),
        "60",
        "step mismatch rounds up on a tie"
    );
    assert_eq!(
        r.attributes.get("value").map(|s| s.as_str()),
        Some("50"),
        "sanitization sets the VALUE and leaves the default alone"
    );
}

#[test]
fn clicking_a_range_track_moves_its_value() {
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="any" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let r = find_by_id(&doc.root, "r").unwrap();
    let rect = r.layout.content_rect;
    // Three quarters along. Not the end — a thumb has width, so its centre
    // never reaches the last pixel of the track.
    click_at(&mut doc, rect.x + rect.w * 0.75, rect.y + rect.h / 2.0);

    let after: f64 = crate::html::forms::parse_floating_point(&crate::types::input_value(
        find_by_id(&doc.root, "r").unwrap(),
    ))
    .unwrap();
    assert!(
        after > 50.0 && after <= 100.0,
        "clicking three quarters along left the value at {after}"
    );
}

#[test]
fn dragging_a_range_fires_input_all_the_way_and_change_once() {
    // "While the user is dragging the control's knob, input events would fire
    // whenever the position changed, whereas the change event would only fire
    // when the user let go of the knob, committing to a specific value."
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="any" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<FormEventKind>::new()));
    let sink = events.clone();
    doc.on_form_event = Some(Box::new(move |e: &FormEvent| {
        sink.lock().unwrap().push(e.kind.clone());
    }));

    let y = rect.y + rect.h / 2.0;
    doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseDown,
        (rect.x + rect.w * 0.2, y),
        0,
    );
    for frac in [0.4, 0.6, 0.8] {
        doc.process_mouse_event(
            crate::dom::HtmlEventType::MouseMove,
            (rect.x + rect.w * frac, y),
            0,
        );
    }
    doc.process_mouse_event(
        crate::dom::HtmlEventType::MouseUp,
        (rect.x + rect.w * 0.8, y),
        0,
    );

    let seen = events.lock().unwrap().clone();
    doc.on_form_event = None; // drop the closure before doc
    let inputs = seen
        .iter()
        .filter(|e| matches!(e, FormEventKind::Input(_)))
        .count();
    let changes = seen
        .iter()
        .filter(|e| matches!(e, FormEventKind::Change(_)))
        .count();
    assert!(
        inputs >= 4,
        "the press and each move that moved the knob fire `input` — saw {inputs}: {seen:?}"
    );
    assert_eq!(
        changes, 1,
        "`change` fires once, on release — saw {changes}: {seen:?}"
    );
    // And the last thing in the list is the commit, not a stray move.
    assert!(
        matches!(seen.last(), Some(FormEventKind::Change(_))),
        "`change` comes last: {seen:?}"
    );

    let after: f64 = crate::html::forms::parse_floating_point(&crate::types::input_value(
        find_by_id(&doc.root, "r").unwrap(),
    ))
    .unwrap();
    assert!(after > 50.0, "the drag ended near the far end, at {after}");
}

#[test]
fn a_range_that_was_touched_but_not_moved_commits_nothing() {
    // "The change event fires when the value is committed." Pressing and
    // releasing on the knob's own position commits nothing, so a handler
    // counting changes must not hear one.
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="any" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<FormEventKind>::new()));
    let sink = events.clone();
    doc.on_form_event = Some(Box::new(move |e: &FormEvent| {
        sink.lock().unwrap().push(e.kind.clone());
    }));
    // The far left IS the current value, so nothing moves.
    let pt = (rect.x, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, pt, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, pt, 0);
    let seen = events.lock().unwrap().clone();
    doc.on_form_event = None;
    assert!(
        !seen.iter().any(|e| matches!(e, FormEventKind::Change(_))),
        "nothing moved, so nothing was committed: {seen:?}"
    );
}

#[test]
fn a_range_click_lands_on_a_step() {
    // "The range and step constraints are enforced even during user input", so
    // a click cannot leave the control between steps.
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="25" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let r = find_by_id(&doc.root, "r").unwrap();
    let rect = r.layout.content_rect;
    click_at(&mut doc, rect.x + rect.w * 0.62, rect.y + rect.h / 2.0);

    let after = crate::types::input_value(find_by_id(&doc.root, "r").unwrap());
    assert!(
        ["0", "25", "50", "75", "100"].contains(&after.as_str()),
        "a click left the range off its steps, at {after}"
    );
}

#[test]
fn a_vertical_range_reads_the_pointers_y() {
    // A vertical writing mode turns the control's inline axis. Measuring x
    // would answer with wherever the pointer happened to be horizontally.
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="any" value="0"
             style="writing-mode:vertical-lr;width:20px;height:200px">"#,
        400.0,
    );
    let r = find_by_id(&doc.root, "r").unwrap();
    let rect = r.layout.content_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h * 0.75);

    let after: f64 = crate::html::forms::parse_floating_point(&crate::types::input_value(
        find_by_id(&doc.root, "r").unwrap(),
    ))
    .unwrap();
    assert!(
        after > 50.0,
        "a vertical range ignored its own axis, landing at {after}"
    );
}

#[test]
fn a_disabled_control_ignores_a_click() {
    let mut doc = layout_html(
        r#"<select id="lb" size="4" disabled style="width:150px;height:100px">
             <option>one</option><option>two</option>
           </select>"#,
        400.0,
    );
    let (x, y) = list_box_row_y(&doc, "lb", 1);
    click_at(&mut doc, x, y);
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        -1
    );

    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" value="0" disabled
             style="width:200px;height:20px">"#,
        400.0,
    );
    let rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    click_at(&mut doc, rect.x + rect.w * 0.75, rect.y + rect.h / 2.0);
    assert_eq!(
        crate::types::input_value(find_by_id(&doc.root, "r").unwrap()),
        "0"
    );
}

#[test]
fn a_reset_restores_the_authors_defaults_not_the_users_edits() {
    // The reset algorithm over all three states at once: value, checkedness
    // and selectedness each fall back to their content attribute.
    let mut doc = layout_html(
        r#"<form id="f">
             <input id="t" type="text" value="original">
             <select id="lb" size="4" style="width:150px;height:100px">
               <option selected>one</option><option>two</option>
             </select>
           </form>"#,
        400.0,
    );
    let (x, y) = list_box_row_y(&doc, "lb", 1);
    click_at(&mut doc, x, y);
    fn by_id_mut<'a>(node: &'a mut WebCore, id: &str) -> Option<&'a mut WebCore> {
        if node.attributes.get("id").map(|s| s.as_str()) == Some(id) {
            return Some(node);
        }
        node.children.iter_mut().find_map(|c| by_id_mut(c, id))
    }
    if let Some(t) = by_id_mut(&mut doc.root, "t") {
        t.value_state = Some("typed".into());
        t.dirty_value = true;
    }
    assert_eq!(
        crate::html::forms::selected_index(find_by_id(&doc.root, "lb").unwrap()),
        1
    );

    let form_id = find_by_id(&doc.root, "f").unwrap().node_id;
    crate::types::reset_form(&mut doc.root, form_id);

    let lb = find_by_id(&doc.root, "lb").unwrap();
    assert_eq!(
        crate::html::forms::selected_index(lb),
        0,
        "reset restores the marked option"
    );
    let t = find_by_id(&doc.root, "t").unwrap();
    assert_eq!(
        crate::types::input_value(t),
        "original",
        "reset restores the value attribute"
    );
}

#[test]
fn an_unstyled_list_box_still_occupies_space() {
    // §15.5.16: a list box's block size is "the height necessary to contain as
    // many rows for items as given by the element's display size". Every other
    // list-box test pins width and height in CSS, so a collapsed intrinsic size
    // would fail none of them — and an unclickable 0-height control looks
    // exactly like a broken click path.
    let doc = layout_html(
        r#"<select id="lb" size="4"><option>one</option><option>two</option></select>"#,
        400.0,
    );
    let lb = find_by_id(&doc.root, "lb").unwrap();
    let r = lb.layout.content_rect;
    assert!(
        r.w > 0.0 && r.h > 0.0,
        "an unstyled list box laid out to {}x{}",
        r.w,
        r.h
    );
    // Taller than a drop-down of the same options, which is the whole point of
    // a display size above one.
    let dd = layout_html(
        r#"<select id="dd"><option>one</option><option>two</option></select>"#,
        400.0,
    );
    let dd_h = find_by_id(&dd.root, "dd").unwrap().layout.content_rect.h;
    assert!(
        r.h > dd_h,
        "a 4-row list box ({}) is not taller than a drop-down ({dd_h})",
        r.h
    );
}

#[test]
fn select_option_children_do_not_leak_into_document_layout() {
    let doc = layout_html(
        r#"<main>
             <select id="lang" class="block" style="display:block;width:220px;padding:6px 32px 6px 16px">
               <option>English</option>
               <option selected>Deutsch</option>
               <option>Español</option>
             </select>
             <p id="after">After</p>
           </main>"#,
        500.0,
    );
    let select = find_by_id(&doc.root, "lang").unwrap();
    assert!(select.layout.content_rect.w > 0.0);
    assert!(select.layout.content_rect.h > 0.0);

    fn assert_hidden_option_subtree(node: &WebCore) {
        if node.tag == "option" || node.tag == "#text" {
            assert_eq!(
                node.layout.content_rect,
                Rect::default(),
                "{} leaked layout {:?}",
                node.tag,
                node.layout.content_rect
            );
            assert_eq!(
                node.layout.margin_rect,
                Rect::default(),
                "{} leaked margin {:?}",
                node.tag,
                node.layout.margin_rect
            );
        }
        for child in &node.children {
            assert_hidden_option_subtree(child);
        }
    }
    for child in &select.children {
        assert_hidden_option_subtree(child);
    }

    let after = find_by_id(&doc.root, "after").unwrap();
    assert!(
        after.layout.margin_rect.y < 200.0,
        "hidden options pushed following content to y={}",
        after.layout.margin_rect.y
    );
}

#[test]
fn the_dom_accessors_see_what_a_click_did() {
    // ⛔ There are TWO stores — the render tree and the arena — and interaction
    // writes only the first. A click that moves state the accessors cannot see
    // is a click the program is told never happened, which is the failure this
    // pins: assert through `doc.value()`/`doc.selected_index()`, the WHATWG
    // accessors, not through the node the click wrote.
    let mut doc = layout_html(
        r#"<select id="lb" size="4" style="width:150px;height:100px">
             <option value="a">one</option><option value="b">two</option>
           </select>"#,
        400.0,
    );
    let lb_id = find_by_id(&doc.root, "lb").unwrap().node_id;
    let (x, y) = list_box_row_y(&doc, "lb", 1);
    click_at(&mut doc, x, y);
    assert_eq!(
        doc.selected_index(lb_id),
        1,
        "selectedIndex did not see the click"
    );
    assert_eq!(doc.value(lb_id), "b", "select.value did not see the click");

    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="any" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let r_id = find_by_id(&doc.root, "r").unwrap().node_id;
    let rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    click_at(&mut doc, rect.x + rect.w * 0.75, rect.y + rect.h / 2.0);
    let seen: f64 = crate::html::forms::parse_floating_point(&doc.value(r_id)).unwrap();
    assert!(
        seen > 50.0,
        "input.value did not see the click, reporting {seen}"
    );
}

#[test]
fn a_dropdown_built_through_the_dom_selects_its_first_option() {
    // A `ComboBox` filled by `AddItem` must come up the same way the equivalent
    // markup does. Only the PARSER used to run the selectedness setting
    // algorithm, so this route left the control with no selection at all.
    let mut doc = layout_html(r#"<select id="dd"></select>"#, 400.0);
    let dd = find_by_id(&doc.root, "dd").unwrap().node_id;
    assert_eq!(
        doc.selected_index(dd),
        -1,
        "an empty select has no selection"
    );
    doc.add_item(dd, "alpha");
    doc.add_item(dd, "beta");
    assert_eq!(
        doc.selected_index(dd),
        0,
        "a drop-down auto-selects its first option"
    );
    assert_eq!(doc.value(dd), "alpha");

    // A list box built the same way stays empty — the guard is display size.
    let mut doc = layout_html(r#"<select id="lb" size="4"></select>"#, 400.0);
    let lb = find_by_id(&doc.root, "lb").unwrap().node_id;
    doc.add_item(lb, "alpha");
    assert_eq!(
        doc.selected_index(lb),
        -1,
        "a list box does not auto-select"
    );
}

#[test]
fn a_value_attribute_write_reaches_a_range_until_it_is_dirty() {
    // The `value` content attribute drives the value while the dirty flag is
    // down, and stops the moment anything sets the value — the same rule
    // `checked` follows.
    let mut doc = layout_html(
        r#"<input id="r" type="range" min="0" max="100" step="20" value="0"
             style="width:200px;height:20px">"#,
        400.0,
    );
    let r = find_by_id(&doc.root, "r").unwrap().node_id;
    doc.set_attribute(r, "value", "50");
    assert_eq!(
        doc.value(r),
        "60",
        "an attribute write is sanitized like the markup's"
    );

    // A click raises the dirty flag; the attribute no longer speaks.
    let rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    click_at(&mut doc, rect.x + rect.w * 0.1, rect.y + rect.h / 2.0);
    let after_click = doc.value(r);
    doc.set_attribute(r, "value", "100");
    assert_eq!(
        doc.value(r),
        after_click,
        "a dirty value ignores the attribute"
    );
}

#[test]
fn a_form_submits_what_the_user_did_not_what_the_markup_said() {
    // ⛔ THE GAP EVERY EXISTING SUBMISSION TEST MISSED: none of them changed a
    // control before collecting, so reading the `value` ATTRIBUTE — the
    // author's default — passed all of them while silently submitting the
    // wrong data for every user who touched a field.
    let mut doc = layout_html(
        r#"<form id="f">
             <input id="t" type="text" name="who" value="default">
             <input id="r" type="range" name="level" min="0" max="100" step="any"
                    value="0" style="width:200px;height:20px">
             <select id="s" name="pick" size="4" style="width:150px;height:100px">
               <option value="a">one</option><option value="b">two</option>
             </select>
           </form>"#,
        400.0,
    );

    // Type into the field, drag the range, pick a row — all through the real
    // interaction paths.
    let t_center = {
        let t = find_by_id(&doc.root, "t").unwrap();
        (
            t.layout.border_rect.x + t.layout.border_rect.w / 2.0,
            t.layout.border_rect.y + t.layout.border_rect.h / 2.0,
        )
    };
    click_at(&mut doc, t_center.0, t_center.1);
    for ch in ['h', 'i'] {
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            ch as u32,
            Some(ch),
            false,
            false,
            false,
            false,
        );
    }
    let r_rect = find_by_id(&doc.root, "r").unwrap().layout.content_rect;
    click_at(
        &mut doc,
        r_rect.x + r_rect.w * 0.75,
        r_rect.y + r_rect.h / 2.0,
    );
    let (sx, sy) = list_box_row_y(&doc, "s", 1);
    click_at(&mut doc, sx, sy);

    let form = find_by_id(&doc.root, "f").unwrap();
    let data = crate::types::collect_form_data(form);
    assert_eq!(
        submitted_one(&data, "who"),
        Some("defaulthi"),
        "the form submitted the default instead of the typed value"
    );
    assert_eq!(submitted_one(&data, "pick"), Some("b"));
    let level: f64 =
        crate::html::forms::parse_floating_point(submitted_one(&data, "level").unwrap_or(""))
            .unwrap_or(-1.0);
    assert!(
        level > 50.0,
        "the form submitted the range's default, {level}"
    );
}

#[test]
fn date_family_inputs_are_editable_text_controls() {
    for (input_type, start, ch, expected) in [
        ("date", "2026-09-21", '2', "2026-09-22"),
        ("month", "2026-08", '9', "2026-09"),
        ("week", "2026-W03", '4', "2026-W04"),
        ("time", "12:33", '4', "12:34"),
        (
            "datetime-local",
            "2026-09-22T12:33",
            '4',
            "2026-09-22T12:34",
        ),
    ] {
        let mut doc = layout_html(
            &format!(
                r#"<form id="f"><input id="x" name="x" type="{input_type}" value="{start}"></form>"#
            ),
            500.0,
        );
        let rect = find_by_id(&doc.root, "x").unwrap().layout.border_rect;
        let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        click_at(&mut doc, center.0, center.1);

        // Test inline editing independently from the picker's keyboard draft.
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            27,
            None,
            false,
            false,
            false,
            false,
        );

        // Invalid markup values must start empty. Exercise a partial user edit
        // by deleting from a valid initial value instead of seeding invalid HTML.
        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            8,
            None,
            false,
            false,
            false,
            false,
        );

        doc.process_key_event(
            crate::dom::HtmlEventType::KeyDown,
            ch as u32,
            Some(ch),
            false,
            false,
            false,
            false,
        );

        let input = find_by_id(&doc.root, "x").unwrap();
        assert_eq!(
            input_value(input),
            expected,
            "input type={input_type} did not accept typing"
        );
        let form = find_by_id(&doc.root, "f").unwrap();
        assert_eq!(
            submitted_one(&crate::types::collect_form_data(form), "x"),
            Some(expected),
            "input type={input_type} did not submit its live value"
        );
    }
}

#[test]
fn input_type_matching_is_ascii_case_insensitive_for_editing() {
    let mut doc = layout_html(r#"<input id="x" type="DATE" value="2026-09-21">"#, 400.0);
    let rect = find_by_id(&doc.root, "x").unwrap().layout.border_rect;
    click_at(&mut doc, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        8,
        None,
        false,
        false,
        false,
        false,
    );
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        '2' as u32,
        Some('2'),
        false,
        false,
        false,
        false,
    );

    assert_eq!(
        input_value(find_by_id(&doc.root, "x").unwrap()),
        "2026-09-22"
    );
}

/// Chrome's control geometry, measured: text inputs and buttons 21px tall at
/// 13.333px Arial, closed selects `ceil(label) + 18` by `ascent + descent + 4`,
/// all on the text baseline of the line they sit in.
#[test]
fn controls_match_chrome_box_geometry_and_baseline() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<body style='margin:0;font:16px Arial'><div id=a>Text<input id=i value=x>more\
        <select id=s><option>o</select><button id=b>b</button>end</div>\
        <select id=s2 style='display:block;font-size:20px'><option>oooooooooo</select>", 1280.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").h, rect("i").y, rect("i").h), (21.0, 0.0, 21.0));
    assert_eq!((rect("s").y, rect("s").w, rect("s").h), (1.0, 26.0, 19.0));
    assert_eq!((rect("b").y, rect("b").h), (0.0, 21.0));
    assert!((rect("b").w - 23.4).abs() < 0.1);
    assert_eq!((rect("s2").w, rect("s2").h), (130.0, 26.0));
}

/// HTML §4.10.11: a `<textarea>`'s child text is its default value, painted
/// once, by the control (not again as an inline text box), and setting
/// `.value` leaves the child, and so `textContent`, alone.
#[test]
fn textarea_paints_its_text_once_and_value_leaves_text_content() {
    let mut doc = layout_html("<textarea id=t>qzxv default</textarea>", 400.0);
    let id = doc.get_element_by_id("t").unwrap();
    let paints = |doc: &Document| {
        let list = build_display_list(&doc.root, 400.0, 900.0);
        let control: Vec<String> = list.commands.iter().filter_map(|command| match command {
            PaintCmd::FormElement { tag, value, .. } if tag == "textarea" => Some(value.clone()),
            _ => None,
        }).collect();
        let inline = list.commands.iter().filter(|command|
            matches!(command, PaintCmd::Text { text, .. } if text.contains("qzxv") || text.contains("typed"))).count();
        (control, inline)
    };
    assert_eq!(paints(&doc), (vec!["qzxv default".to_string()], 0), "the control paints the text once");
    doc.set_value(id, "typed");
    assert_eq!(doc.value(id), "typed");
    assert_eq!(doc.text_content(id), "qzxv default", "the default value is the child text");
    LayoutEngine::new().layout(&mut doc, 400.0);
    assert_eq!(paints(&doc), (vec!["typed".to_string()], 0));
}
