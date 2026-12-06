//! Permanent browser instrumentation and comparison transport.
use super::*;

pub(super) type QueuedDebugCommand = (Option<std::time::Instant>, String, mpsc::Sender<String>);

fn paint_dump_text_decoration(value: &crate::renderer::display_list::TextDecoration) -> serde_json::Value {
    serde_json::json!({
        "thickness": value.thickness,
        "thickness_source": format!("{:?}", value.thickness_source),
        "color": [value.color.r, value.color.g, value.color.b, value.color.a],
        "style": value.style,
        "underline_offset": value.underline_offset,
        "underline_position": format!("{:?}", value.underline_position),
        "skip_ink": value.skip_ink,
    })
}

#[test]
fn paint_dump_decoration_reports_used_width_and_provenance() {
    use crate::renderer::display_list::{DecorationThicknessSource, TextDecoration};
    let value = TextDecoration {
        thickness: 2.5,
        thickness_source: DecorationThicknessSource::OwnerFont,
        color: crate::types::Color::rgba(12, 34, 56, 78),
        underline_offset: Some(-1.0),
        skip_ink: true,
        ..Default::default()
    };
    let json = paint_dump_text_decoration(&value);
    assert_eq!(json["thickness"], 2.5);
    assert_eq!(json["thickness_source"], "OwnerFont");
    assert_eq!(json["color"], serde_json::json!([12, 34, 56, 78]));
    assert_eq!(json["underline_offset"], -1.0);
    assert_eq!(json["skip_ink"], true);
    assert!(paint_dump_text_decoration(&TextDecoration::default())["underline_offset"].is_null());
}

fn paint_dump_list<'a>(
    doc: &Document,
    renderer: &'a mut Renderer,
    width: f32,
    height: f32,
    retained: bool,
) -> Option<std::borrow::Cow<'a, crate::renderer::display_list::DisplayList>> {
    if retained {
        return renderer.retained_display_list().map(std::borrow::Cow::Borrowed);
    }
    Some(std::borrow::Cow::Owned(
        crate::renderer::display_list_builder::build_display_list_full_with_font_system(
            &doc.root, width, height, doc.scroll_x, doc.scroll_y,
            doc.hovered_box, doc.active_box, &doc.visited_urls, &doc.base_url,
            Some(&mut renderer.font_system as *mut _),
        ),
    ))
}

fn debug_window_resize_request(line: &str, width: f32, height: f32)
    -> Option<winit::dpi::LogicalSize<f32>>
{
    let request: serde_json::Value = serde_json::from_str(line).ok()?;
    let request = request.as_object()?;
    let dimension = |name, fallback| match request.get(name) {
        None => Some(fallback),
        Some(value) => value.as_f64().map(|value| value as f32),
    };
    let width = dimension("width", width)?;
    let height = dimension("height", height)?;
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
        .then(|| winit::dpi::LogicalSize::new(width, height))
}

#[cfg(test)]
mod window_resize_tests {
    use super::*;

    #[test]
    fn debug_resize_preserves_unspecified_axis_and_fractional_logical_size() {
        for (line, expected) in [
            (r#"{"width":900}"#, (900.0, 820.5)),
            (r#"{"height":600}"#, (1280.25, 600.0)),
            (r#"{"width":900.5,"height":700.25}"#, (900.5, 700.25)),
        ] {
            let size = debug_window_resize_request(line, 1280.25, 820.5).unwrap();
            assert_eq!((size.width, size.height), expected);
        }
        for line in [r#"{"width":0}"#, r#"{"height":-1}"#, r#"{"width":1e309}"#,
            r#"{"width":1e40}"#, r#"{"width":"900"}"#, r#"{"height":null}"#,
            r#"{"width":true}"#, "{", "[]"] {
            assert!(debug_window_resize_request(line, 1280.0, 900.0).is_none(), "{line}");
        }
    }
}

fn dbg_compare_hidden_box_reason(display: Display, opacity: f32) -> Option<&'static str> {
    if display == Display::None {
        Some("display:none")
    } else if display != Display::Contents && opacity == 0.0 {
        Some("opacity:0")
    } else {
        None
    }
}

#[cfg(test)]
mod compare_hidden_tests {
    use super::*;

    #[test]
    fn compare_snapshot_contents_opacity_does_not_hide_descendants() {
        assert_eq!(dbg_compare_hidden_box_reason(Display::Contents, 0.0), None);
        assert_eq!(dbg_compare_hidden_box_reason(Display::Contents, 1.0), None);
        assert_eq!(dbg_compare_hidden_box_reason(Display::Block, 0.0), Some("opacity:0"));
        assert_eq!(dbg_compare_hidden_box_reason(Display::Inline, 0.0), Some("opacity:0"));
        assert_eq!(dbg_compare_hidden_box_reason(Display::None, 0.0), Some("display:none"));
        assert_eq!(dbg_compare_hidden_box_reason(Display::None, 1.0), Some("display:none"));
        assert_eq!(dbg_compare_hidden_box_reason(Display::Block, 0.5), None);
    }
}

fn dbg_font_face(fonts: &mut cosmic_text::FontSystem, id: fontdb::ID,
    weight: cosmic_text::Weight, size: f32) -> serde_json::Value {
    let Some(face) = fonts.db().face(id) else { return serde_json::Value::Null };
    let source = match &face.source {
        fontdb::Source::Binary(bytes) => serde_json::json!({"kind":"binary","bytes":bytes.as_ref().as_ref().len()}),
        fontdb::Source::File(path) => serde_json::json!({"kind":"file","path":path}),
        fontdb::Source::SharedFile(path, bytes) => serde_json::json!({"kind":"shared-file","path":path,"bytes":bytes.as_ref().as_ref().len()}),
    };
    let mut value = serde_json::json!({
        "id":format!("{id:?}"), "postscript":face.post_script_name,
        "families":face.families.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "source":source, "index":face.index,
        "weight":face.weight.0, "style":format!("{:?}",face.style),
        "stretch":format!("{:?}",face.stretch),
    });
    if let Some(font) = fonts.get_font(id, weight) {
        let m = font.metrics();
        // Raw table values, then what line layout uses (`fonts::em_line_metrics`).
        let (ascent, descent, leading) = crate::fonts::em_line_metrics(m).unwrap_or_default();
        value["metrics"] = serde_json::json!({
            "units_per_em":m.units_per_em, "ascent":m.ascent,
            "descent":m.descent, "leading":m.leading,
            "scaled_ascent":ascent*size, "scaled_descent":descent*size,
            "scaled_leading":leading*size,
        });
    }
    value
}

const FONT_INFO_MAX_FEATURE_SPANS: usize = 32;
const FONT_INFO_MAX_FEATURE_TAGS: usize = 32;

fn dbg_font_node(fonts: &mut cosmic_text::FontSystem, node: &crate::WebCore,
    root_size: f32, shape: bool) -> serde_json::Value {
    use crate::layout::inline_layout::{resolve_css_family, stretch_from_percent, weight_from_style};
    let s = &node.style;
    let size = s.font_size_px(root_size, root_size).max(1.0);
    let family = resolve_css_family(fonts, &s.font.font_family);
    let weight = weight_from_style(s.font.font_weight, &s.rare().font_variation_settings);
    let style = match s.font.font_style {
        crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
        crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
        _ => cosmic_text::Style::Normal,
    };
    let stretch = stretch_from_percent(s.font.font_stretch);
    let id = fonts.db().query(&fontdb::Query {
        families:&[family.as_family()], weight, style, stretch,
    });
    let selected = id.map(|id| dbg_font_face(fonts, id, weight, size));
    let mut value = serde_json::json!({
        "node_id":node.node_id, "family":s.font.computed_family(), "size":size,
        "query":{"family":format!("{:?}",family.as_family()),
            "mapped_family":fonts.db().family_name(&family.as_family()),
            "weight":weight.0,"style":format!("{style:?}"),"stretch":format!("{stretch:?}")},
        "selected":selected,
    });
    if shape {
        let text = node.text.as_str();
        let end = text.char_indices().nth(2048).map_or(text.len(), |(i, _)| i);
        let text = &text[..end];
        let mut attrs = cosmic_text::Attrs::new().family(family.as_family())
            .weight(weight).style(style).stretch(stretch);
        if let Some(features) = s.shaping_font_features() {
            attrs = attrs.font_features((*features).clone());
        }
        let mut buffer = cosmic_text::Buffer::new(fonts, cosmic_text::Metrics::new(size, size));
        let spans = crate::layout::inline_layout::css_font_spans(fonts, text, &s.font.font_family, &attrs);
        for (_, attrs) in &spans { crate::fonts::prepare_variable_weight(fonts, &attrs.as_attrs()); }
        buffer.set_rich_text(spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
            &attrs, cosmic_text::Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let mut face_counts = std::collections::BTreeMap::new();
        let mut clusters = Vec::new();
        let mut glyph_count = 0;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                *face_counts.entry((glyph.font_id, glyph.font_weight.0)).or_insert(0usize) += 1;
                glyph_count += 1;
                if clusters.len() < 256 {
                    clusters.push(serde_json::json!({"line":run.line_i,
                        "start":glyph.start,"end":glyph.end,"face_id":format!("{:?}",glyph.font_id),
                        "glyph_id":glyph.glyph_id,"advance":glyph.w}));
                }
            }
        }
        let faces: Vec<_> = face_counts.into_iter().map(|((id, weight), count)| {
            let mut face = dbg_font_face(fonts, id, cosmic_text::Weight(weight), size);
            face["glyph_count"] = count.into();
            face
        }).collect();
        let feature_spans: Vec<_> = spans.iter().take(FONT_INFO_MAX_FEATURE_SPANS).map(|(text, attrs)| {
            let features: Vec<_> = attrs.font_features.features.iter().take(FONT_INFO_MAX_FEATURE_TAGS).map(|feature|
                serde_json::json!({"tag":String::from_utf8_lossy(feature.tag.as_bytes()),"value":feature.value})).collect();
            serde_json::json!({"text":text,"features":features,
                "features_truncated":attrs.font_features.features.len()>FONT_INFO_MAX_FEATURE_TAGS})
        }).collect();
        value["shaping"] = serde_json::json!({"text":text,"text_truncated":end<node.text.len(),
            "glyph_count":glyph_count,"clusters_truncated":glyph_count>clusters.len(),
            "faces":faces,"clusters":clusters,"feature_spans":feature_spans,
            "feature_spans_truncated":spans.len()>FONT_INFO_MAX_FEATURE_SPANS});
    }
    value
}

fn dbg_font_info(doc: &Document, fonts: &mut cosmic_text::FontSystem, selector: &str) -> String {
    if selector.trim().is_empty() {
        return serde_json::json!({"ok":false,"error":"font-info needs selector"}).to_string();
    }
    let nodes = dbg_select_composed_with_pseudo(&doc.root, doc, selector);
    let count = nodes.len();
    let generics: Vec<_> = [cosmic_text::Family::Serif, cosmic_text::Family::SansSerif,
        cosmic_text::Family::Monospace, cosmic_text::Family::Cursive, cosmic_text::Family::Fantasy]
        .into_iter().map(|family| serde_json::json!({"generic":format!("{family:?}"),
            "family":fonts.db().family_name(&family)})).collect();
    let root_size = doc.root.style.font_size_px(16.0,16.0);
    let elements: Vec<_> = nodes.into_iter().take(32).map(|node| {
        let mut result = dbg_font_node(fonts, node, root_size, false);
        let mut text_nodes = Vec::new();
        dbg_walk_composed(node, &mut |child| {
            if child.is_text_node() { text_nodes.push(child); }
        });
        result["text_nodes_truncated"] = (text_nodes.len()>32).into();
        result["text_nodes"] = text_nodes.into_iter().take(32)
            .map(|child| dbg_font_node(fonts, child, root_size, true)).collect();
        result
    }).collect();
    serde_json::json!({"ok":true,"count":count,"elements_truncated":count>32,
        "generic_map":generics,"elements":elements}).to_string()
}

#[cfg(test)]
mod font_info_tests {
    use super::*;

    #[test]
    fn font_info_reports_raw_face_metrics_and_bounded_shaping() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let face = fonts.db().faces().next().unwrap();
        let family = face.families[0].0.clone();
        let postscript = face.post_script_name.clone();
        let mut node = crate::WebCore::new("#text");
        node.text = "a".repeat(2050);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.font.font_family = family;
        style.font.font_size = crate::types::CssLength::Px(16.0);
        let before = node.style.clone();
        let count = fonts.db().len();
        let value = dbg_font_node(&mut fonts, &node, 16.0, true);
        assert_eq!(value["selected"]["postscript"], postscript);
        assert!(value["selected"]["metrics"]["units_per_em"].as_u64().unwrap() > 0);
        assert_eq!(value["selected"]["source"]["kind"], "binary");
        assert_eq!(value["shaping"]["glyph_count"], 2048);
        assert_eq!(value["shaping"]["clusters"].as_array().unwrap().len(), 256);
        assert_eq!(value["shaping"]["text_truncated"], true);
        assert_eq!(value["shaping"]["clusters_truncated"], true);
        assert_eq!(value["shaping"]["faces"][0]["postscript"], postscript);
        assert!(std::sync::Arc::ptr_eq(&before, &node.style));
        assert_eq!(fonts.db().len(), count);
        assert!(!debug_result_requests_redraw("font-info", r#"{"ok":true}"#));
    }

    #[test]
    fn font_info_shapes_registered_face_defaults_and_reports_applied_tags() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let id = fonts.db().faces().next().unwrap().id;
        let declaration = crate::css::FontFaceDecl { family:"Rune Cache Fixture".into(),
            feature_settings:Some("'liga' off, 'kern' off".into()), ..Default::default() };
        crate::fonts::record_css_face(&mut fonts, id, &declaration);
        let mut node = crate::WebCore::new("#text");
        node.text = "office AV".into();
        std::sync::Arc::make_mut(&mut node.style).font.font_family = declaration.family;
        let value = dbg_font_node(&mut fonts, &node, 16.0, true);
        assert_eq!(value["shaping"]["feature_spans"][0]["features"],
            serde_json::json!([{"tag":"kern","value":0},{"tag":"liga","value":0}]));
        assert_eq!(value["shaping"]["glyph_count"], 9);
        assert_eq!(value["shaping"]["feature_spans_truncated"], false);
        assert_eq!(value["shaping"]["feature_spans"][0]["features_truncated"], false);
    }

    #[test]
    fn font_info_requires_selector_and_reports_empty_matches() {
        let doc = crate::parse_html("<p>text</p>");
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fontdb::Database::new());
        let invalid: serde_json::Value = serde_json::from_str(&dbg_font_info(&doc, &mut fonts, "")).unwrap();
        assert_eq!(invalid["ok"], false);
        let empty: serde_json::Value = serde_json::from_str(&dbg_font_info(&doc, &mut fonts, ".missing")).unwrap();
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["generic_map"].as_array().unwrap().len(), 5);
    }
}

fn queued_debug_command(line: String, reply: mpsc::Sender<String>) -> QueuedDebugCommand {
    (
        crate::profile::input_timeline_enabled().then(std::time::Instant::now),
        line,
        reply,
    )
}

pub(super) fn debug_input_source(cmd: &str) -> &'static str {
    match cmd {
        "hover" => "synthetic_hover",
        "scroll" | "scroll-request" => "synthetic_scroll",
        _ => "debug",
    }
}

// ─── Remote debug server ──────────────────────────────────────────────────────
// All commands mirror debugserver.rs but operate on the active tab's document.

/// Escape a string for JSON output.
pub(super) fn dbg_walk_composed<'a, F: FnMut(&'a crate::WebCore)>(
    node: &'a crate::WebCore,
    f: &mut F,
) {
    f(node);
    for child in node.effective_children() {
        dbg_walk_composed(child, f);
    }
}

pub(super) fn dbg_composed_nodes_for_ids<'a>(
    root: &'a crate::WebCore,
    ids: &std::collections::HashSet<u32>,
) -> Vec<&'a crate::WebCore> {
    let mut out = Vec::new();
    dbg_walk_composed(root, &mut |node| {
        if node.node_id != 0 && ids.contains(&node.node_id) {
            out.push(node);
        }
    });
    out
}

pub(super) fn dbg_select_composed_with_pseudo<'a>(
    root: &'a crate::WebCore,
    doc: &Document,
    sel: &str,
) -> Vec<&'a crate::WebCore> {
    // Match each list branch independently, then union physical boxes in
    // composed order. Pseudo boxes and projected copies are not arena identities.
    let mut selected = std::collections::HashSet::new();
    for branch in crate::css::parser::split_selectors(sel) {
        let branch = branch.trim();
        let pseudo = ["::before", "::after"].into_iter()
            .find_map(|tag| branch.strip_suffix(tag).map(|base| (base.trim(), tag)));
        let base = pseudo.map_or(branch, |(base, _)| base);
        let ids: std::collections::HashSet<u32> = doc.query_selector_all(base).into_iter().collect();
        for node in dbg_composed_nodes_for_ids(root, &ids) {
            if let Some((_, tag)) = pseudo {
                if let Some(child) = node.children.iter().find(|child| child.tag == tag) {
                    selected.insert(child as *const crate::WebCore);
                }
            } else {
                selected.insert(node as *const crate::WebCore);
            }
        }
    }
    let mut out = Vec::new();
    dbg_walk_composed(root, &mut |node| {
        if selected.contains(&(node as *const crate::WebCore)) { out.push(node); }
    });
    out
}

pub(super) fn dbg_get_composed_by_id<'a>(
    root: &'a crate::WebCore,
    node_id: u32,
) -> Option<&'a crate::WebCore> {
    let mut result = None;
    dbg_walk_composed(root, &mut |node| {
        if result.is_none() && node.node_id == node_id {
            result = Some(node);
        }
    });
    result
}

pub(super) fn dbg_json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\x20' => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn dbg_unknown_command_response(cmd: &str) -> String {
    format!(r#"{{"ok":false,"error":{}}}"#,
        dbg_json_escape(&format!("unknown command: {cmd}")))
}

#[cfg(test)]
mod diagnostic_response_tests {
    use super::*;

    #[test]
    fn debug_diagnostic_unknown_command_response_is_valid_json() {
        for cmd in ["dom", "", "quoted\"command", "back\\slash", "\n\r\t\0\u{001f}", "caf\u{e9}\u{1f600}"] {
            let response: serde_json::Value = serde_json::from_str(&dbg_unknown_command_response(cmd)).unwrap();
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"], format!("unknown command: {cmd}"));
            assert_eq!(response.as_object().unwrap().len(), 2);
        }
        assert_eq!(dbg_json_escape("dom"), "\"dom\"", "the shared serializer still includes JSON quotes");
    }

    fn selector_fixture() -> Document {
        let mut doc = crate::parse_html(
            "<style>#plain::before{display:block;content:'wrong'}#host::before{display:block;content:'before'}#host::after{display:block;content:'after'}</style><div id=plain data-label='a,b'>Plain</div><div id=host>Host</div>",
        );
        doc.viewport_w = 320.0;
        doc.viewport_h = 200.0;
        doc.update_computed_style(&mut crate::layout::LayoutEngine::new());
        doc
    }

    fn box_pointers(nodes: Vec<&crate::WebCore>) -> Vec<*const crate::WebCore> {
        nodes.into_iter().map(|node| node as *const crate::WebCore).collect()
    }

    #[test]
    fn debug_diagnostic_mixed_selector_lists_keep_composed_order_and_dedup() {
        let doc = selector_fixture();
        let plain = doc.get_node(doc.get_element_by_id("plain").unwrap()).unwrap();
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        let before = host.children.iter().find(|child| child.tag == "::before").unwrap();
        let after = host.children.iter().find(|child| child.tag == "::after").unwrap();
        let wrong = plain.children.iter().find(|child| child.tag == "::before").unwrap();
        let expected = vec![plain as *const _, before as *const _, after as *const _];
        for selector in [
            "#plain, #host::before, #host::after",
            "#host::after, #host::before, #plain",
            "#plain, #host::before, #plain, #host::after, #host::before",
        ] {
            let actual = box_pointers(dbg_select_composed_with_pseudo(&doc.root, &doc, selector));
            assert_eq!(actual, expected, "{selector}");
            assert!(!actual.contains(&(wrong as *const _)));
        }
    }

    #[test]
    fn debug_diagnostic_selector_lists_preserve_nested_and_quoted_commas() {
        let doc = selector_fixture();
        let plain = doc.get_node(doc.get_element_by_id("plain").unwrap()).unwrap();
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        let before = host.children.iter().find(|child| child.tag == "::before").unwrap();
        let expected = vec![plain as *const _, before as *const _];
        for selector in [
            "[data-label='a,b'], #host::before",
            "#host::before, :is(#plain, #missing)",
            ":is(#host, #missing)::before, [data-label=\"a,b\"], #plain",
        ] {
            assert_eq!(box_pointers(dbg_select_composed_with_pseudo(&doc.root, &doc, selector)), expected, "{selector}");
        }
    }

    #[test]
    fn debug_diagnostic_ordinary_and_pseudo_only_lists_keep_tree_order() {
        let doc = selector_fixture();
        let plain = doc.get_node(doc.get_element_by_id("plain").unwrap()).unwrap();
        let host = doc.get_node(doc.get_element_by_id("host").unwrap()).unwrap();
        assert_eq!(box_pointers(dbg_select_composed_with_pseudo(&doc.root, &doc, "#host, #plain, #host")),
            vec![plain as *const _, host as *const _]);
        let before = host.children.iter().find(|child| child.tag == "::before").unwrap();
        let after = host.children.iter().find(|child| child.tag == "::after").unwrap();
        assert_eq!(box_pointers(dbg_select_composed_with_pseudo(&doc.root, &doc,
            "#host::after, #host::before, #host::after")), vec![before as *const _, after as *const _]);
    }
}

pub(super) fn profile_json(limit: usize) -> String {
    if !crate::profile::is_enabled() {
        return r#"{"ok":false,"error":"start browser with --profile"}"#.to_string();
    }
    let snapshot = crate::profile::snapshot();
    let phases: Vec<_> = crate::profile::Phase::ALL
        .iter()
        .filter_map(|phase| {
            let timing = snapshot.timings[*phase as usize];
            (timing.count > 0).then(|| {
                format!(
                    r#"{{"name":{},"count":{},"total_ms":{:.3},"max_ms":{:.3}}}"#,
                    dbg_json_escape(phase.name()),
                    timing.count,
                    timing.total_ns as f64 / 1_000_000.0,
                    timing.max_ns as f64 / 1_000_000.0,
                )
            })
        })
        .collect();
    let resources: Vec<_> = snapshot
        .resources
        .iter()
        .take(limit.min(128))
        .map(|resource| {
            format!(
                r#"{{"kind":{},"url":{},"source":{},"bytes":{},"ms":{:.3}}}"#,
                dbg_json_escape(resource.kind),
                dbg_json_escape(&resource.url),
                dbg_json_escape(resource.source),
                resource.bytes,
                resource.duration_ns as f64 / 1_000_000.0,
            )
        })
        .collect();
    let rejections: Vec<_> = snapshot.rejections.iter()
        .map(|rejection| serde_json::json!({"stage": rejection.stage, "reason": rejection.reason}))
        .collect();
    let timeline: Vec<_> = snapshot
        .input_timeline
        .iter()
        .map(|sample| {
            serde_json::json!({
                "sequence": sample.sequence, "at_ms": sample.at_ms,
                "kind": sample.kind, "source": sample.source,
                "position": sample.position.map(|(x,y)| [x,y]), "redraw": sample.redraw,
                "physical_width": sample.physical_size.0, "physical_height": sample.physical_size.1,
                "dpr": sample.dpr, "queue_ms": sample.queue_ms,
            })
        })
        .collect();
    format!(
        r#"{{"ok":true,"elapsed_ms":{:.3},"phases":[{}],"resources":[{}],"rejections":{},"group_raster_cache":{},"group_raster_diagnostics":{},"input_timeline_enabled":{},"input_timeline_dropped":{},"input_timeline":{}}}"#,
        snapshot.elapsed.as_secs_f64() * 1000.0,
        phases.join(","),
        resources.join(","),
        serde_json::Value::Array(rejections),
        crate::profile::group_raster_cache_enabled(),
        crate::profile::group_raster_diagnostics_enabled(),
        crate::profile::input_timeline_enabled(),
        snapshot.input_timeline_dropped,
        serde_json::Value::Array(timeline),
    )
}

pub(super) fn dbg_json_str(json: &str, key: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value.get(key)?.as_str().map(str::to_owned)
}

fn dbg_key(key: &str) -> Option<(u32, Option<char>)> {
    Some(match key {
        "Enter" => (13, Some('\r')),
        "Tab" => (9, Some('\t')),
        "Backspace" => (8, None),
        "Delete" => (46, None),
        "Escape" => (27, None),
        "ArrowLeft" => (37, None),
        "ArrowRight" => (39, None),
        "ArrowUp" => (38, None),
        "ArrowDown" => (40, None),
        "Home" => (36, None),
        "End" => (35, None),
        "Space" => (32, Some(' ')),
        key => {
            let mut chars = key.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            (ch as u32, Some(ch))
        }
    })
}

fn dbg_key_events(request: &str) -> Result<&'static [crate::dom::HtmlEventType], &'static str> {
    use crate::dom::HtmlEventType::{KeyDown, KeyUp};
    match dbg_json_str(request, "phase").as_deref().unwrap_or("press") {
        "press" => Ok(&[KeyDown, KeyUp]),
        "down" => Ok(&[KeyDown]),
        "up" => Ok(&[KeyUp]),
        _ => Err("key phase must be press, down or up"),
    }
}

fn dbg_send_key(view: &mut crate::BrowserView, request: &str) -> String {
    let Some(key) = dbg_json_str(request, "key") else {
        return r#"{"ok":false,"error":"key needs key name"}"#.into();
    };
    let Some((code, ch)) = dbg_key(&key) else {
        return serde_json::json!({"ok":false,"error":format!("unknown key: {key}")}).to_string();
    };
    let events = match dbg_key_events(request) {
        Ok(events) => events,
        Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
    };
    let mut changed = false;
    for &event in events {
        changed |= view.handle_key(
            event,
            code,
            ch,
            dbg_json_bool(request, "ctrl").unwrap_or(false),
            dbg_json_bool(request, "shift").unwrap_or(false),
            dbg_json_bool(request, "alt").unwrap_or(false),
            dbg_json_bool(request, "meta").unwrap_or(false),
        );
    }
    serde_json::json!({"ok":true,"changed":changed}).to_string()
}

fn chrome_key_params(request: &str, key_up: bool) -> Result<String, String> {
    // CDP Input.dispatchKeyEvent defines these modifier masks.
    const ALT: u32 = 1;
    const CONTROL: u32 = 2;
    const META: u32 = 4;
    const SHIFT: u32 = 8;
    let key = dbg_json_str(request, "key").ok_or("chrome-key needs key name")?;
    let (code, ch) = dbg_key(&key).ok_or_else(|| format!("unknown key: {key}"))?;
    let mut modifiers = 0;
    for (name, mask) in [
        ("alt", ALT),
        ("ctrl", CONTROL),
        ("meta", META),
        ("shift", SHIFT),
    ] {
        if dbg_json_bool(request, name).unwrap_or(false) {
            modifiers |= mask;
        }
    }
    let code = ch
        .filter(char::is_ascii_alphabetic)
        .map_or(code, |ch| ch.to_ascii_uppercase() as u32);
    let key = if key == "Space" { " ".to_owned() } else { key };
    let mut params = serde_json::json!({
        "type": if key_up { "keyUp" } else { "keyDown" },
        "key": key,
        "modifiers": modifiers,
        "windowsVirtualKeyCode": if code <= u8::MAX as u32 { code } else { 0 },
    });
    if !key_up
        && modifiers & (CONTROL | META | ALT) == 0
        && let Some(ch) = ch
    {
        params["text"] = serde_json::Value::String(ch.to_string());
    }
    Ok(params.to_string())
}

#[cfg(test)]
mod command_field_tests {
    #[test]
    fn scroll_metrics_command_reads_cssom_without_relayout() {
        let mut view = crate::BrowserView::new(400.0, 240.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<!doctype html><html><head><style>body{margin:0}main{height:900px}</style></head><body><main></main></body></html>",
        )));
        let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let result: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view, r#"{"cmd":"scroll-metrics","selector":"html"}"#,
        )).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["elements"][0]["clientWidth"], 400.0);
        assert_eq!(result["elements"][0]["clientHeight"], 240.0);
        assert_eq!(result["elements"][0]["scrollHeight"], 900.0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        assert!(!super::debug_cmd_requests_redraw("scroll-metrics"));
    }

    #[test]
    fn client_rects_command_reports_table_fragments_without_relayout() {
        let mut view = crate::BrowserView::new(400.0, 240.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>table{width:100px;border-spacing:0}caption{height:20px;padding:0}\
             td{height:30px;padding:0}</style><table id=t><caption></caption><tr><td></td></tr></table>",
        )));
        let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let generation = view.document().unwrap().layout_generation;
        let result: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view, r##"{"cmd":"client-rects","selector":"#t"}"##,
        )).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["count"], 1);
        // One wrapper rect, as Chrome reports: caption 20 + grid 30.
        assert_eq!(result["elements"][0]["rects"].as_array().unwrap().len(), 1);
        assert_eq!(result["elements"][0]["rects"][0]["h"], 50.0);
        assert_eq!(view.document().unwrap().layout_generation, generation);
        let missing: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view, r#"{"cmd":"client-rects"}"#,
        )).unwrap();
        assert_eq!(missing["ok"], false);
    }

    #[test]
    fn pointer_phases_select_myanmar_cluster_through_normal_view_input() {
        let mut view = crate::BrowserView::new(600.0, 160.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<style>body{margin:0}#row{font:16px/26px sans-serif}bdi{white-space:nowrap}</style>\
             <div id=row><bdi dir=rtl>العربية</bdi>&nbsp;<b>·</b> \
             <bdi dir=ltr><a>Mirandés</a></bdi>&nbsp;<b>·</b> \
             <bdi dir=ltr><a>မြန်မာဘာသာ</a></bdi>&nbsp;<b>·</b> <bdi dir=rtl>مازِرونی</bdi></div>",
        )));
        let mut pixels = tiny_skia::Pixmap::new(600, 160).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let (id, start, left, right, y, cached) = {
            let doc = view.document().unwrap();
            let id = doc.get_element_by_id("row").unwrap();
            let node = doc.get_node(id).unwrap();
            let flat = crate::layout::inline_layout::collect_flat_text(node);
            let start = flat.find("မြန်မာဘာသာ").unwrap();
            let line = &node.layout.line_cache[0];
            (id, start,
                crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, start),
                crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, start + "မြ".len()),
                line.y + line.height / 2.0, line.char_x.clone())
        };
        for (phase, x) in [("down", left + 0.01), ("move", right - 0.01), ("up", right - 0.01)] {
            let result: serde_json::Value = serde_json::from_str(&crate::inspection::command(
                &mut view, &format!(r#"{{"cmd":"pointer","phase":"{phase}","x":{x},"y":{y}}}"#),
            )).unwrap();
            assert_eq!(result["ok"], true, "{result}");
            if phase != "down" {
                assert_eq!(result["selection"][0]["text"], "မြ");
                assert_eq!(result["selection"][0]["node_id"], id);
                assert_eq!(result["selection"][0]["start"], start);
                assert_eq!(result["selection"][0]["end"], start + "မြ".len());
            }
        }
        assert!(!view.document().unwrap().editor.mouse_down);
        assert_eq!(view.document().unwrap().get_node(id).unwrap().layout.line_cache[0].char_x, cached);
        let invalid: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view, r#"{"cmd":"pointer","phase":"bad","x":0,"y":0}"#,
        )).unwrap();
        assert_eq!(invalid["ok"], false);
    }

    #[test]
    fn scroll_request_uses_options_and_coalesces_notifications() {
        let doc = crate::parse_html(
            "<div id=box style='width:100px;height:60px;overflow:auto'><div style='height:300px'></div></div>",
        );
        let id = doc.get_element_by_id("box").unwrap();
        let mut view = crate::BrowserView::new(400.0, 300.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        for top in [40, 80] {
            let result: serde_json::Value = serde_json::from_str(&crate::inspection::command(
                &mut view, &format!(r##"{{"cmd":"scroll-request","selector":"#box","top":{top},"behavior":"instant"}}"##),
            )).unwrap();
            assert_eq!(result["ok"], true);
        }
        assert_eq!(view.document().unwrap().element_scroll_top(id), 80.0);
        assert_eq!(view.document().unwrap().pending_scroll_events, vec![id]);
        let invalid: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view,
            r##"{"cmd":"scroll-request","selector":"#box","top":20,"behavior":"bogus"}"##,
        ))
        .unwrap();
        assert_eq!(invalid["ok"], false);
        assert_eq!(view.document().unwrap().element_scroll_top(id), 80.0);
    }

    #[test]
    fn embedded_css_reads_sampled_properties_in_one_snapshot() {
        let mut view = crate::BrowserView::new(360.0, 180.0, crate::PageLoadOptions::default());
        let doc = crate::parse_html("<div id=box style='width:100px;color:red'>sample</div>");
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        let request = r##"{"cmd":"css","selector":"#box","props":"display,width,opacity,filter,text-shadow"}"##;
        crate::inspection::command(&mut view, request);
        let generation;
        {
            let mut doc = view.document_mut().unwrap();
            let id = doc.get_element_by_id("box").unwrap();
            generation = doc.layout_generation;
            doc.get_box_by_id_mut(id)
                .unwrap()
                .attributes
                .insert("class", "quoted\"\\class");
            doc.animation_overrides.insert(
                id,
                vec![
                    ("opacity".into(), "0.5".into()),
                    ("filter".into(), "blur(3px)".into()),
                    ("text-shadow".into(), "2px 0 blue".into()),
                ],
            );
        }
        let result: serde_json::Value =
            serde_json::from_str(&crate::inspection::command(&mut view, request)).unwrap();
        assert_eq!(result["ok"], true);
        let element = &result["elements"][0];
        assert_eq!(element["class"], "quoted\"\\class");
        assert_eq!(element["display"], "block");
        assert_eq!(element["width"], "100px");
        assert_eq!(element["opacity"], "0.5");
        assert_eq!(element["filter"], "blur(3px)");
        assert_eq!(element["text-shadow"], "rgb(0, 0, 255) 2px 0px 0px");
        assert_eq!(view.document().unwrap().layout_generation, generation);
    }

    #[test]
    fn embedded_query_memo_refreshes_between_commands_without_layout() {
        let mut view = crate::BrowserView::new(360.0, 180.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<input id=search name=old>",
        )));
        let request = r#"{"cmd":"inspect","selector":"input[name=q]"}"#;
        let before: serde_json::Value = serde_json::from_str(
            &crate::inspection::command(&mut view, request),
        ).unwrap();
        assert_eq!(before["count"], 0);
        let generation;
        {
            let mut doc = view.document_mut().unwrap();
            generation = doc.layout_generation;
            let id = doc.get_element_by_id("search").unwrap();
            doc.get_box_by_id_mut(id).unwrap().attributes.insert("name", "q");
            assert_eq!(doc.layout_generation, generation);
        }
        let after: serde_json::Value = serde_json::from_str(
            &crate::inspection::command(&mut view, request),
        ).unwrap();
        assert_eq!(after["count"], 1);
        assert_eq!(view.document().unwrap().layout_generation, generation);

        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
            "<input id=search name=other>",
        )));
        let replaced: serde_json::Value = serde_json::from_str(
            &crate::inspection::command(&mut view, request),
        ).unwrap();
        assert_eq!(replaced["count"], 0, "matching IDs cannot leak across documents");
    }

    #[test]
    fn debug_query_memo_reuses_one_walk_but_refreshes_state_at_command_boundary() {
        super::reset_debug_query_memo();
        let mut doc = crate::parse_html("<div id=target class=box>Target</div>");
        let id = doc.get_element_by_id("target").unwrap();
        let generation = doc.layout_generation;
        assert!(!super::dbg_matches_query(&doc, doc.get_node(id).unwrap(), ".box:hover"));
        doc.hovered_box = id;
        // Deliberately retain the same command's immutable query snapshot.
        assert!(!super::dbg_matches_query(&doc, doc.get_node(id).unwrap(), ".box:hover"));
        super::reset_debug_query_memo();
        assert!(super::dbg_matches_query(&doc, doc.get_node(id).unwrap(), ".box:hover"));
        assert_eq!(doc.layout_generation, generation);
        doc.hovered_box = 0;
        super::reset_debug_query_memo();
        assert!(!super::dbg_matches_query(&doc, doc.get_node(id).unwrap(), ".box:hover"));
    }

    #[test]
    fn embedded_cancel_input_disarms_held_activation_and_is_idempotent() {
        let mut doc = crate::parse_html("<input id=check type=checkbox>");
        let id = doc.get_element_by_id("check").unwrap();
        doc.focus(id);
        let mut view = crate::BrowserView::new(360.0, 180.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        crate::inspection::command(&mut view, r#"{"cmd":"key","key":"Space","phase":"down"}"#);
        assert_eq!(view.document().unwrap().active_box, id);
        let result: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view,
            r#"{"cmd":"cancel-input"}"#,
        ))
        .unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["changed"], true);
        let repeated: serde_json::Value = serde_json::from_str(&crate::inspection::command(
            &mut view,
            r#"{"cmd":"cancel-input"}"#,
        ))
        .unwrap();
        assert_eq!(repeated["changed"], false);
        crate::inspection::command(&mut view, r#"{"cmd":"key","key":"Space","phase":"up"}"#);
        assert!(!view.document().unwrap().get_node(id).unwrap().checkedness);
    }

    #[test]
    fn key_command_supports_press_and_held_key_phases() {
        let mut doc = crate::parse_html("<input id=check type=checkbox>");
        let id = doc.get_element_by_id("check").unwrap();
        doc.focus(id);
        let mut view = crate::BrowserView::new(360.0, 180.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        super::dbg_send_key(&mut view, r#"{"key":"Space","phase":"down"}"#);
        assert!(!view.document().unwrap().get_node(id).unwrap().checkedness);
        assert_eq!(view.document().unwrap().active_box, id);
        super::dbg_send_key(&mut view, r#"{"key":"Space","phase":"up"}"#);
        assert!(view.document().unwrap().get_node(id).unwrap().checkedness);
        super::dbg_send_key(&mut view, r#"{"key":"Space"}"#);
        assert!(!view.document().unwrap().get_node(id).unwrap().checkedness);
        let invalid: serde_json::Value = serde_json::from_str(&super::dbg_send_key(
            &mut view,
            r#"{"key":"Space","phase":"invalid"}"#,
        ))
        .unwrap();
        assert_eq!(invalid["ok"], false);
        assert!(!view.document().unwrap().get_node(id).unwrap().checkedness);
        let state: serde_json::Value = serde_json::from_str(&super::dbg_control_state(
            &view.document().unwrap(),
            "#check",
        ))
        .unwrap();
        assert_eq!(state["controls"][0]["checked"], false);
    }
    #[test]
    fn chrome_key_encodes_modifiers_and_releases_without_text() {
        assert_eq!(
            super::dbg_key_events(r#"{"phase":"down"}"#).unwrap(),
            &[crate::dom::HtmlEventType::KeyDown]
        );
        assert_eq!(
            super::dbg_key_events(r#"{"phase":"up"}"#).unwrap(),
            &[crate::dom::HtmlEventType::KeyUp]
        );
        assert!(super::dbg_key_events(r#"{"phase":"invalid"}"#).is_err());
        let request = r#"{"key":"a","ctrl":true,"shift":true,"meta":true}"#;
        let down: serde_json::Value =
            serde_json::from_str(&super::chrome_key_params(request, false).unwrap()).unwrap();
        assert_eq!(down["modifiers"], 14);
        assert_eq!(down["windowsVirtualKeyCode"], 65);
        assert!(down.get("text").is_none());
        let up: serde_json::Value =
            serde_json::from_str(&super::chrome_key_params(r#"{"key":"Space"}"#, true).unwrap())
                .unwrap();
        assert_eq!(up["type"], "keyUp");
        assert!(up.get("text").is_none());
        assert_eq!(super::dbg_key("م"), Some(('م' as u32, Some('م'))));
    }
    #[test]
    fn control_state_reports_live_values_and_utf16_selection() {
        let mut doc = crate::parse_html("<input id=t value=default>");
        let id = doc.get_element_by_id("t").unwrap();
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.value_state = Some("a\u{1f600}b".into());
        node.input_sel_anchor = 1;
        node.input_cursor = 2;
        doc.focused_box = id;
        let state: serde_json::Value =
            serde_json::from_str(&super::dbg_control_state(&doc, "#t")).unwrap();
        let control = &state["controls"][0];
        assert_eq!(control["value"], "a\u{1f600}b");
        assert_eq!(control["selection_start"], 1);
        assert_eq!(control["selection_end"], 3);
        assert_eq!(control["focused"], true);
        assert!(control["picker"].is_null());
    }

    #[test]
    fn control_state_reports_browsed_picker_geometry_without_changing_value() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html("<input id=t type=month value=2026-08>", 400.0);
        let id = doc.get_element_by_id("t").unwrap();
        doc.open_picker = id;
        doc.picker_calendar = Some((2027, 9));
        let state: serde_json::Value =
            serde_json::from_str(&super::dbg_control_state(&doc, "#t")).unwrap();
        let control = &state["controls"][0];
        assert_eq!(control["value"], "2026-08");
        assert_eq!(control["picker"]["kind"], "month");
        assert_eq!(control["picker"]["calendar"]["year"], 2027);
        assert_eq!(control["picker"]["calendar"]["month"], 9);
        assert_eq!(
            control["picker"]["height"].as_f64().unwrap(),
            f64::from(crate::widgets::MonthGrid::height())
        );
    }

    #[test]
    fn string_fields_are_not_confused_with_command_values() {
        for command in [
            r#"{"cmd":"key","key":"Enter"}"#,
            r#"{"key":"Enter","cmd":"key"}"#,
        ] {
            assert_eq!(
                super::dbg_json_str(command, "key").as_deref(),
                Some("Enter")
            );
        }
        assert_eq!(
            super::dbg_json_str(r#"{"cmd":"type","text":"\u0645\n\t\""}"#, "text").as_deref(),
            Some("م\n\t\"")
        );
    }
}

fn dbg_json_nid(json: &str) -> Result<Option<u32>, &'static str> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|_| "invalid JSON request")?;
    let object = value.as_object().ok_or("request must be a JSON object")?;
    object.get("nid").map(|value| {
        value.as_u64().and_then(|id| u32::try_from(id).ok())
            .ok_or("nid must be an unsigned 32-bit integer")
    }).transpose()
}

#[cfg(test)]
mod exact_nid_tests {
    use super::*;

    #[test]
    fn debug_exact_nid_helper_preserves_u32_and_rejects_invalid_values() {
        for id in [0u32, 1, 16_777_217, 4_294_965_916, 4_294_965_917, u32::MAX] {
            assert_eq!(dbg_json_nid(&format!(r#"{{"nid":{id}}}"#)), Ok(Some(id)));
        }
        for request in [
            r#"{"nid":1.5}"#, r#"{"nid":-1}"#, r#"{"nid":4294967296}"#,
            r#"{"nid":18446744073709551616}"#, r#"{"nid":"4294965916"}"#,
            r#"{"nid":"{\"nid\":4294965916}"}"#, r#"{"nid":{"nid":1}}"#,
            r#"{"nid":null}"#, r#"{"nid":true}"#, r#"{"nid":[]}"#, "{", "[]",
        ] {
            assert!(dbg_json_nid(request).is_err(), "request={request}");
        }
        assert_eq!(dbg_json_nid(r#"{"cmd":"dom-tree"}"#), Ok(None));
        assert_eq!(dbg_json_nid(r#"{"nested":{"nid":12},"text":"nid"}"#), Ok(None));
        assert_eq!(dbg_json_num(r#"{"x":1.25}"#, "x"), Some(1.25), "coordinate parsing unchanged");
    }

    fn fixture() -> crate::BrowserView {
        let mut view = crate::BrowserView::new(320.0, 180.0, crate::PageLoadOptions::default());
        view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html("<div>Root</div>")));
        {
            let mut doc = view.document_mut().unwrap();
            for (id, label) in [(4_294_965_916, "exact-a"), (4_294_965_917, "exact-b"),
                (4_294_966_016, "rounded-alias")] {
                let mut pseudo = crate::WebCore::new("::before");
                pseudo.node_id = id;
                pseudo.attributes.insert("id", label);
                pseudo.cascade_dirty = false;
                pseudo.has_dirty_descendant = false;
                pseudo.layout.layout_dirty = false;
                pseudo.layout.intrinsic_dirty = false;
                doc.root.children.push(pseudo);
            }
            doc.rebuild_node_index();
        }
        view
    }

    fn command(view: &mut crate::BrowserView, request: &str) -> serde_json::Value {
        serde_json::from_str(&dispatch_view_command(view, 320.0, 180.0, request, &None, 0)).unwrap()
    }

    #[test]
    fn debug_exact_nid_actual_inspect_and_dom_tree_routes_distinguish_high_adjacent_ids() {
        let mut view = fixture();
        for (id, label) in [(4_294_965_916u32, "exact-a"), (4_294_965_917, "exact-b"),
            (4_294_966_016, "rounded-alias")] {
            let inspected = command(&mut view, &format!(r#"{{"cmd":"inspect-node","nid":{id}}}"#));
            assert_eq!(inspected["ok"], true);
            assert_eq!(inspected["nid"].as_u64(), Some(u64::from(id)));
            assert_eq!(inspected["id"], label);
            assert_eq!(inspected["tag"], "::before");
            let tree = command(&mut view, &format!(r#"{{"cmd":"dom-tree","nid":{id},"depth":0}}"#));
            assert_eq!(tree["ok"], true);
            assert_eq!(tree["tree"]["nid"].as_u64(), Some(u64::from(id)));
            assert_eq!(tree["tree"]["id"], label);
        }
    }

    #[test]
    fn debug_exact_nid_actual_routes_reject_invalid_or_missing_targets_without_root_fallback() {
        let mut view = fixture();
        let root_id = view.document().unwrap().root.node_id;
        let root = command(&mut view, r#"{"cmd":"dom-tree","depth":0}"#);
        assert_eq!(root["ok"], true);
        assert_eq!(root["tree"]["nid"].as_u64(), Some(u64::from(root_id)));
        for cmd in ["inspect-node", "dom-tree"] {
            for nid in ["1.5", "-1", "4294967296", r#""4294965916""#,
                r#""{\"nid\":4294965916}""#, r#"{"nid":1}"#, "null", "true", "0", "4294965915"] {
                let response = command(&mut view, &format!(r#"{{"cmd":"{cmd}","nid":{nid}}}"#));
                assert_eq!(response["ok"], false, "cmd={cmd} nid={nid} response={response}");
                assert!(response.get("tree").is_none());
            }
        }
        assert_eq!(command(&mut view, r#"{"cmd":"inspect-node"}"#)["ok"], false);
    }
}

pub(super) fn dbg_json_num(json: &str, key: &str) -> Option<f32> {
    let needle = format!("\"{}\"", key);
    let pos = json.find(&needle)?;
    let after = &json[pos + needle.len()..];
    let after = after.trim_start().strip_prefix(':')?;
    let after = after.trim_start();
    let end = after
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(after.len());
    after[..end].parse().ok()
}

pub(super) fn dbg_json_bool(json: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{}\"", key);
    let pos = json.find(&needle)?;
    let after = &json[pos + needle.len()..];
    let after = after.trim_start().strip_prefix(':')?;
    let after = after.trim_start();
    if after.starts_with("true") {
        Some(true)
    } else if after.starts_with("false") {
        Some(false)
    } else {
        dbg_json_num(json, key).map(|value| value != 0.0)
    }
}

/// Read live form state rather than the reset defaults stored in attributes.
fn dbg_control_state(doc: &Document, selector: &str) -> String {
    let controls: Vec<_> = doc
        .query_selector_all(selector)
        .into_iter()
        .filter_map(|id| {
            let node = doc.get_node(id)?;
            let value = crate::types::input_value(node);
            let picker = if doc.open_picker == id {
                doc.picker_rect(id).map(|(x, y, width, height)| {
                    let kind = doc.picker_kind(id);
                    let calendar = matches!(
                        kind,
                        Some(crate::types::PickerKind::Calendar | crate::types::PickerKind::Month)
                    )
                    .then(|| {
                        let (year, month, _) = doc.picker_month(id);
                        serde_json::json!({"year":year,"month":month})
                    });
                    serde_json::json!({"kind":match kind {
                        Some(crate::types::PickerKind::Calendar) => "calendar",
                        Some(crate::types::PickerKind::Month) => "month",
                        Some(crate::types::PickerKind::Time) => "time",
                        Some(crate::types::PickerKind::Color) => "color",
                        None => "unknown",
                    },"x":x,"y":y,"width":width,"height":height,"calendar":calendar,
                    "time":doc.picker_time.as_ref().map(|draft| serde_json::json!({"value":draft.value(),"active_part":draft.active}))})
                })
            } else {
                None
            };
            let utf16_offset = |chars: usize| {
                value
                    .chars()
                    .take(chars)
                    .map(char::len_utf16)
                    .sum::<usize>()
            };
            Some(serde_json::json!({
                "node_id": id,
                "tag": node.tag,
                "value": value,
                "cursor_char": node.input_cursor,
                "anchor_char": node.input_sel_anchor,
                "selection_start": utf16_offset(node.input_cursor.min(node.input_sel_anchor)),
                "selection_end": utf16_offset(node.input_cursor.max(node.input_sel_anchor)),
                "focused": doc.focused_box == id,
                "disabled": doc.is_actually_disabled(id),
                "checked": node.checkedness,
                "indeterminate": node.data.get("indeterminate").is_some_and(|value| value == "true"),
                "scroll_left": node.layout.scroll_left,
                "scroll_top": node.layout.scroll_top,
                "caret_visible": doc.editor.caret_visible,
                "picker": picker,
                "select_popup": if doc.open_select == id {
                    doc.select_popup().map(|popup| serde_json::json!({
                        "x":popup.rect.x,"y":popup.rect.y,
                        "width":popup.rect.w,"height":popup.rect.h,
                        "font_size":popup.font_px,"scroll":popup.scroll,
                        "max_scroll":popup.max_scroll,"rows":popup.rows.len(),
                    }))
                } else { None },
            }))
        })
        .collect();
    serde_json::json!({"ok": true, "controls": controls}).to_string()
}

/// Node ids matching `query`, resolved with the engine's own selector engine.
pub(super) fn dbg_query_ids(doc: &Document, query: &str) -> std::collections::HashSet<u32> {
    doc.query_selector_all(query).into_iter().collect()
}

thread_local! {
    /// Last (selector, matching node ids) within one inspector command.
    static DBG_QUERY_MEMO: std::cell::RefCell<Option<(String, std::collections::HashSet<u32>)>> =
        const { std::cell::RefCell::new(None) };
}

fn reset_debug_query_memo() {
    DBG_QUERY_MEMO.with(|memo| *memo.borrow_mut() = None);
}

/// Does `node` match `query`?
///
/// The fast path below only understands `tag#id.class`. Anything else — a
/// combinator, a pseudo-class, an attribute selector — is handed to the ENGINE's
/// selector matcher via `query_selector_all`, because this hand-rolled parser
/// used to answer `false` for those instead of admitting it could not tell:
/// `{"cmd":"find","selector":"table tbody"}` reported `count: 0` on a document
/// that plainly had one, which reads exactly like a missing element. A debug
/// tool that lies about the DOM is worse than no debug tool.
///
/// One-entry memo because every caller walks the whole tree with a single fixed
/// selector — without it this would be O(n²) per command.
pub(super) fn dbg_matches_query(doc: &Document, node: &crate::WebCore, query: &str) -> bool {
    if node.tag == "#text" {
        return false;
    }
    let query = query.trim();
    if query.contains([' ', '>', '+', '~', ':', '[', ',']) {
        if node.node_id == 0 {
            return false;
        }
        return DBG_QUERY_MEMO.with(|memo| {
            let mut memo = memo.borrow_mut();
            let stale = memo.as_ref().map(|(q, _)| q != query).unwrap_or(true);
            if stale {
                let ids: std::collections::HashSet<u32> =
                    doc.query_selector_all(query).into_iter().collect();
                *memo = Some((query.to_string(), ids));
            }
            memo.as_ref().unwrap().1.contains(&node.node_id)
        });
    }
    let mut tag_q = "";
    let mut id_q = "";
    let mut classes_q: Vec<&str> = Vec::new();
    let mut rest = query;
    if !rest.starts_with('#') && !rest.starts_with('.') {
        let end = rest
            .find(|c: char| c == '#' || c == '.')
            .unwrap_or(rest.len());
        tag_q = &rest[..end];
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        if rest.starts_with('#') {
            rest = &rest[1..];
            let end = rest
                .find(|c: char| c == '#' || c == '.')
                .unwrap_or(rest.len());
            id_q = &rest[..end];
            rest = &rest[end..];
        } else if rest.starts_with('.') {
            rest = &rest[1..];
            let end = rest
                .find(|c: char| c == '#' || c == '.')
                .unwrap_or(rest.len());
            classes_q.push(&rest[..end]);
            rest = &rest[end..];
        } else {
            break;
        }
    }
    if !tag_q.is_empty() && !node.tag.eq_ignore_ascii_case(tag_q) {
        return false;
    }
    if !id_q.is_empty() {
        if node.attributes.get("id").map(|s| s.as_str()) != Some(id_q) {
            return false;
        }
    }
    if !classes_q.is_empty() {
        let cls = node
            .attributes
            .get("class")
            .map(|s| s.as_str())
            .unwrap_or("");
        for c in &classes_q {
            if !cls.split_ascii_whitespace().any(|token| token == *c) {
                return false;
            }
        }
    }
    true
}

fn dbg_compare_direct_text(doc: &Document, node_id: u32) -> String {
    use crate::dom::arena::{NodeId, NodeType};
    let text: String = doc.arena.children(NodeId(node_id))
        .filter_map(|id| {
            let node = doc.arena.get(id);
            (node.node_type == NodeType::Text).then_some(node.text.as_str())
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
        .chars().take(160).collect()
}

#[cfg(test)]
mod compare_text_tests {
    #[test]
    fn snapshot_text_does_not_insert_spaces_at_streamed_text_boundaries() {
        let mut doc = crate::Document::new();
        let parent = doc.create_element("span");
        for chunk in ["  Alassane O", "uattara", "\n  next"] {
            let text = doc.create_text_node(chunk);
            doc.append_child(parent, text);
        }
        assert_eq!(super::dbg_compare_direct_text(&doc, parent), "Alassane Ouattara next");
    }
}

pub(super) fn dbg_collect_text(node: &crate::WebCore, out: &mut String) {
    if node.tag == "#text" {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(node.text.trim());
    }
    for child in &node.children {
        dbg_collect_text(child, out);
    }
}

pub(super) fn dbg_inspect_json(node: &crate::WebCore) -> String {
    let s = &node.style;
    let id = node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
    let cls = node
        .attributes
        .get("class")
        .map(|v| v.as_str())
        .unwrap_or("");
    let bg = s.background.background_color;
    let bg_str = if bg.a > 0 {
        format!("#{:02x}{:02x}{:02x}", bg.r, bg.g, bg.b)
    } else {
        "transparent".to_string()
    };
    let color_str = format!("#{:02x}{:02x}{:02x}", s.text.color.r, s.text.color.g, s.text.color.b);
    let mask_image = s.rare().mask_image_url.as_str();
    let svg_child_count = node
        .svg_document
        .as_ref()
        .map(|doc| doc.root.children.len())
        .unwrap_or(0);
    format!(
        concat!(
            r#"{{"tag":{0},"id":{1},"class":{2},"#,
            r#""content":{{"x":{3:.1},"y":{4:.1},"w":{5:.1},"h":{6:.1}}},"#,
            r#""padding":{{"x":{7:.1},"y":{8:.1},"w":{9:.1},"h":{10:.1}}},"#,
            r#""margin":{{"x":{11:.1},"y":{12:.1},"w":{13:.1},"h":{14:.1}}},"#,
            r#""display":{15},"position":{16},"#,
            r#""font_size":{17:.1},"text_align":{18},"color":{19},"background":{20},"#,
            r#""margin_trbl":[{21:.1},{22:.1},{23:.1},{24:.1}],"#,
            r#""padding_trbl":[{25:.1},{26:.1},{27:.1},{28:.1}],"#,
            r#""border_trbl":[{29:.1},{30:.1},{31:.1},{32:.1}],"#,
            r#""children":{33},"svg_parsed":{34},"svg_children":{35},"#,
            r#""mask_image":{36},"mask_loaded":{37},"mask_size":[{38},{39}]}}"#
        ),
        dbg_json_escape(&node.tag),
        dbg_json_escape(id),
        dbg_json_escape(cls),
        node.layout.content_rect.x,
        node.layout.content_rect.y,
        node.layout.content_rect.w,
        node.layout.content_rect.h,
        node.layout.padding_rect.x,
        node.layout.padding_rect.y,
        node.layout.padding_rect.w,
        node.layout.padding_rect.h,
        node.layout.margin_rect.x,
        node.layout.margin_rect.y,
        node.layout.margin_rect.w,
        node.layout.margin_rect.h,
        dbg_json_escape(&format!("{:?}", s.box_.display)),
        dbg_json_escape(&format!("{:?}", s.box_.position)),
        s.font_size_px(16.0, 16.0),
        dbg_json_escape(&format!("{:?}", s.text.text_align)),
        dbg_json_escape(&color_str),
        dbg_json_escape(&bg_str),
        node.layout.resolved_margin_top,
        node.layout.resolved_margin_right,
        node.layout.resolved_margin_bottom,
        node.layout.resolved_margin_left,
        node.layout.resolved_pad_top,
        node.layout.resolved_pad_right,
        node.layout.resolved_pad_bottom,
        node.layout.resolved_pad_left,
        node.layout.resolved_border_top,
        node.layout.resolved_border_right,
        node.layout.resolved_border_bottom,
        node.layout.resolved_border_left,
        node.children.iter().filter(|c| c.tag != "#text").count(),
        node.svg_document.is_some(),
        svg_child_count,
        dbg_json_escape(mask_image),
        node.mask_images
            .as_ref()
            .and_then(|images| images.first.as_ref())
            .is_some(),
        node.mask_images
            .as_ref()
            .and_then(|images| images.first.as_ref())
            .map_or(0, |image| image.width),
        node.mask_images
            .as_ref()
            .and_then(|images| images.first.as_ref())
            .map_or(0, |image| image.height),
    )
}

pub(super) fn dbg_svg_metrics_json(root: &crate::WebCore) -> String {
    let mut summary = crate::svg::SvgUnsupportedSummary::default();
    Document::walk_all(root, &mut |node| {
        if let Some(doc) = node.svg_document.as_deref() {
            summary.merge(crate::svg::unsupported_summary(doc));
        }
    });
    format!(
        r#"{{"documents":{},"unsupported_count":{},"clean":{},"unknown_elements":{},"unsupported_elements":{},"unsupported_attributes":{}}}"#,
        summary.documents,
        svg_metric_total(&summary),
        summary.is_empty(),
        dbg_count_map_json(&summary.unknown_elements),
        dbg_count_map_json(&summary.unsupported_elements),
        dbg_count_map_json(&summary.unsupported_attributes),
    )
}

pub(super) fn svg_metric_total(summary: &crate::svg::SvgUnsupportedSummary) -> usize {
    summary.unknown_elements.values().sum::<usize>()
        + summary.unsupported_elements.values().sum::<usize>()
        + summary.unsupported_attributes.values().sum::<usize>()
}

pub(super) fn dbg_count_map_json(map: &std::collections::BTreeMap<String, usize>) -> String {
    let mut parts = Vec::new();
    for (key, count) in map {
        parts.push(format!("{}:{}", dbg_json_escape(key), count));
    }
    format!("{{{}}}", parts.join(","))
}

fn dbg_client_rects_json(doc: &Document, selector: &str) -> String {
    let mut elements = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        if node.node_id != 0 && dbg_matches_query(doc, node, selector) {
            let rects: Vec<_> = doc.get_client_rects(node.node_id).into_iter()
                .map(|rect| serde_json::json!({"x":rect.x,"y":rect.y,"w":rect.w,"h":rect.h}))
                .collect();
            elements.push(serde_json::json!({
                "node_id": node.node_id,
                "tag": node.tag,
                "id": node.attributes.get("id").map(|id| id.as_str()).unwrap_or(""),
                "rects": rects,
            }));
        }
    });
    serde_json::json!({"ok":true,"count":elements.len(),"elements":elements}).to_string()
}

pub(super) fn dbg_computed_json(node: &crate::WebCore) -> String {
    use std::fmt::Write;
    let s = &node.style;
    let id = node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
    let cls = node
        .attributes
        .get("class")
        .map(|v| v.as_str())
        .unwrap_or("");
    let bg = s.background.background_color;
    let bg_str = if bg.a > 0 {
        format!("#{:02x}{:02x}{:02x}", bg.r, bg.g, bg.b)
    } else {
        "transparent".to_string()
    };
    let c = s.text.color;
    let color_hex = format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    let oc = s.border.outline_color;
    let outline_color_hex = format!("#{:02x}{:02x}{:02x}{:02x}", oc.r, oc.g, oc.b, oc.a);
    let mut buf = String::with_capacity(2048);
    let _ = write!(
        buf,
        r#"{{"node_id":{},"tag":{},"id":{},"class":{}"#,
        node.node_id,
        dbg_json_escape(&node.tag),
        dbg_json_escape(id),
        dbg_json_escape(cls)
    );
    let _ = write!(
        buf,
        r#","box":{{"content":[{:.1},{:.1},{:.1},{:.1}],"padding":[{:.1},{:.1},{:.1},{:.1}],"margin":[{:.1},{:.1},{:.1},{:.1}],"border":[{:.1},{:.1},{:.1},{:.1}]}}"#,
        node.layout.content_rect.x,
        node.layout.content_rect.y,
        node.layout.content_rect.w,
        node.layout.content_rect.h,
        node.layout.padding_rect.x,
        node.layout.padding_rect.y,
        node.layout.padding_rect.w,
        node.layout.padding_rect.h,
        node.layout.margin_rect.x,
        node.layout.margin_rect.y,
        node.layout.margin_rect.w,
        node.layout.margin_rect.h,
        node.layout.border_rect.x,
        node.layout.border_rect.y,
        node.layout.border_rect.w,
        node.layout.border_rect.h
    );
    let _ = write!(
        buf,
        r#","display":{},"position":{},"float":{}"#,
        dbg_json_escape(&format!("{:?}", s.box_.display)),
        dbg_json_escape(&format!("{:?}", s.box_.position)),
        dbg_json_escape(&format!("{:?}", s.box_.float))
    );
    let _ = write!(
        buf,
        r#","visibility":{},"opacity":{:.2}"#,
        dbg_json_escape(&format!("{:?}", s.text.visibility)),
        s.effects.opacity
    );
    let _ = write!(
        buf,
        r#","overflow":[{},{}],"box_sizing":{}"#,
        dbg_json_escape(&format!("{:?}", s.box_.overflow_x)),
        dbg_json_escape(&format!("{:?}", s.box_.overflow_y)),
        dbg_json_escape(&format!("{:?}", s.box_.box_sizing))
    );
    let _ = write!(
        buf,
        r#","width":{},"height":{}"#,
        dbg_json_escape(&format!("{:?}", s.box_.width)),
        dbg_json_escape(&format!("{:?}", s.box_.height))
    );
    let _ = write!(
        buf,
        r#","grid_placement":{{"column":[{},{}],"row":[{},{}],"order":{}}}"#,
        s.layout.grid_column_start, s.layout.grid_column_end, s.layout.grid_row_start, s.layout.grid_row_end, s.layout.order
    );
    let _ = write!(
        buf,
        r#","font_size":{:.1},"font_weight":{},"font_family":{}"#,
        s.font_size_px(
            crate::ComputedStyle::INITIAL_FONT_SIZE_PX,
            crate::ComputedStyle::INITIAL_FONT_SIZE_PX
        ),
        dbg_json_escape(&format!("{:?}", s.font.font_weight)),
        dbg_json_escape(s.font.computed_family())
    );
    let _ = write!(
        buf,
        r#","text_align":{},"vertical_align":{},"direction":{},"writing_mode":{}"#,
        dbg_json_escape(&format!("{:?}", s.text.text_align)),
        dbg_json_escape(&format!("{:?}", s.box_.vertical_align)),
        dbg_json_escape(&format!("{:?}", s.text.direction)),
        dbg_json_escape(&format!("{:?}", s.text.writing_mode))
    );
    let _ = write!(
        buf,
        r#","color":{},"background":{}"#,
        dbg_json_escape(&color_hex),
        dbg_json_escape(&bg_str)
    );
    let _ = write!(
        buf,
        r#","outline":{{"width":{},"style":{},"offset":{},"color":{}}}"#,
        dbg_json_escape(&crate::html::serializer::serialize_length(&s.border.outline_width)),
        dbg_json_escape(&format!("{:?}", s.border.outline_style)),
        dbg_json_escape(&crate::html::serializer::serialize_length(&s.border.outline_offset)),
        dbg_json_escape(&outline_color_hex)
    );
    let _ = write!(
        buf,
        r#","flex_direction":{},"flex_wrap":{}"#,
        dbg_json_escape(&format!("{:?}", s.layout.flex_direction)),
        dbg_json_escape(&format!("{:?}", s.layout.flex_wrap))
    );
    let _ = write!(
        buf,
        r#","flex_grow":{},"flex_shrink":{},"align_items":{},"justify_content":{}"#,
        s.layout.flex_grow,
        s.layout.flex_shrink,
        dbg_json_escape(&format!("{}{:?}",
            if s.layout.align_safety & crate::css::property_defs::SAFETY_ALIGN_ITEMS != 0 { "safe " } else { "" },
            s.layout.align_items)),
        dbg_json_escape(&format!("{}{:?}",
            if s.layout.align_safety & crate::css::property_defs::SAFETY_JUSTIFY_CONTENT != 0 { "safe " } else { "" },
            s.layout.justify_content))
    );
    let _ = write!(
        buf,
        r#","css_padding":[{},{},{},{}]"#,
        dbg_json_escape(&format!("{:?}", s.spacing.padding_top)),
        dbg_json_escape(&format!("{:?}", s.spacing.padding_right)),
        dbg_json_escape(&format!("{:?}", s.spacing.padding_bottom)),
        dbg_json_escape(&format!("{:?}", s.spacing.padding_left))
    );
    let _ = write!(
        buf,
        r#","css_margin":[{},{},{},{}]"#,
        dbg_json_escape(&format!("{:?}", s.spacing.margin_top)),
        dbg_json_escape(&format!("{:?}", s.spacing.margin_right)),
        dbg_json_escape(&format!("{:?}", s.spacing.margin_bottom)),
        dbg_json_escape(&format!("{:?}", s.spacing.margin_left))
    );
    let _ = write!(
        buf,
        r#","resolved_padding":[{:.1},{:.1},{:.1},{:.1}]"#,
        node.layout.resolved_pad_top,
        node.layout.resolved_pad_right,
        node.layout.resolved_pad_bottom,
        node.layout.resolved_pad_left
    );
    let _ = write!(
        buf,
        r#","resolved_margin":[{:.1},{:.1},{:.1},{:.1}]"#,
        node.layout.resolved_margin_top,
        node.layout.resolved_margin_right,
        node.layout.resolved_margin_bottom,
        node.layout.resolved_margin_left
    );
    let _ = write!(
        buf,
        r#","checked":{},"selected":{},"dirty_checked":{},"dirty_selected":{}"#,
        node.checkedness, node.selectedness, node.dirty_checked, node.dirty_selectedness
    );
    let _ = write!(
        buf,
        r#", "scroll":{{"left":{:.2},"top":{:.2},"width":{:.2},"height":{:.2}}}"#,
        node.layout.scroll_left,
        node.layout.scroll_top,
        node.layout.scroll_width,
        node.layout.scroll_height
    );
    let _ = write!(
        buf,
        r#","border_collapse":{},"matched_rules":{},"line_count":{}}}"#,
        s.text.border_collapse,
        node.matched_rules.len(),
        node.layout.line_cache.len()
    );
    buf
}

pub(super) fn dbg_match_report_json(doc: &Document, node: &crate::WebCore) -> String {
    let hover_chain = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
    let Some(report) = crate::css::debug_match_report_for_node_with_active(
        &doc.root,
        &doc.stylesheet,
        node.node_id,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        doc.keyboard_focus,
        &hover_chain,
        0,
        &doc.base_url,
        doc.active_box,
    ) else {
        return format!(
            r#"{{"node_id":{},"ok":false,"error":"node not found"}}"#,
            node.node_id
        );
    };
    let rule_names = |indices: &[usize]| -> String {
        indices
            .iter()
            .filter_map(|idx| {
                doc.stylesheet.rules.get(*idx).map(|rule| {
                    format!(
                        r#"{{"idx":{},"selector":{},"pseudo":"{:?}"}}"#,
                        idx,
                        dbg_json_escape(&rule.original_selector),
                        rule.pseudo_element
                    )
                })
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    format!(
        r#"{{"ok":true,"node_id":{},"tag":{},"id":{},"class":{},"candidate_count":{},"matched_count":{},"candidates":[{}],"matched":[{}],"hover":[{}],"active":[{}],"visited":[{}],"before":[{}],"after":[{}]}}"#,
        report.node_id,
        dbg_json_escape(&report.tag),
        dbg_json_escape(&report.id),
        dbg_json_escape(&report.class_attr),
        report.candidate_rule_indices.len(),
        report.matched_rule_indices.len(),
        rule_names(&report.candidate_rule_indices),
        rule_names(&report.matched_rule_indices),
        rule_names(&report.hover_rule_indices),
        rule_names(&report.active_rule_indices),
        rule_names(&report.visited_rule_indices),
        rule_names(&report.before_rule_indices),
        rule_names(&report.after_rule_indices)
    )
}

pub(super) fn dbg_height_dump_json(root: &crate::WebCore, limit: usize) -> String {
    let mut rows: Vec<(f32, String)> = Vec::new();
    fn walk(node: &crate::WebCore, ancestors: &mut Vec<String>, rows: &mut Vec<(f32, String)>) {
        if matches!(node.style.box_.display, crate::types::Display::None) {
            return;
        }
        let mr = node.layout.margin_rect;
        let cr = node.layout.content_rect;
        let bottom = mr.y + mr.h;
        if bottom <= 0.0 {
            return;
        }
        let id = node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
        let cls = node
            .attributes
            .get("class")
            .map(|v| v.as_str())
            .unwrap_or("");
        let ancestor_json = ancestors
            .iter()
            .rev()
            .take(8)
            .rev()
            .map(|tag| dbg_json_escape(tag))
            .collect::<Vec<_>>()
            .join(",");
        rows.push((
            bottom,
            format!(
                r#"{{"node_id":{},"tag":{},"id":{},"class":{},"ancestors":[{}],"display":{},"position":{},"overflow_y":{},"visibility":{},"content":[{:.1},{:.1},{:.1},{:.1}],"margin":[{:.1},{:.1},{:.1},{:.1}],"bottom":{:.1}}}"#,
                node.node_id,
                dbg_json_escape(&node.tag),
                dbg_json_escape(id),
                dbg_json_escape(cls),
                ancestor_json,
                dbg_json_escape(&format!("{:?}", node.style.box_.display)),
                dbg_json_escape(&format!("{:?}", node.style.box_.position)),
                dbg_json_escape(&format!("{:?}", node.style.box_.overflow_y)),
                dbg_json_escape(&format!("{:?}", node.style.text.visibility)),
                cr.x,
                cr.y,
                cr.w,
                cr.h,
                mr.x,
                mr.y,
                mr.w,
                mr.h,
                bottom
            ),
        ));
        ancestors.push(node.tag.clone());
        for child in &node.children {
            walk(child, ancestors, rows);
        }
        if let Some(shadow) = node.shadow_root.as_ref() {
            ancestors.push("#shadow-root".to_string());
            for child in &shadow.children {
                walk(child, ancestors, rows);
            }
            ancestors.pop();
        }
        ancestors.pop();
    }
    walk(root, &mut Vec::new(), &mut rows);
    rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    rows.truncate(limit.max(1));
    let elements = rows.into_iter().map(|(_, json)| json).collect::<Vec<_>>();
    format!(
        r#"{{"ok":true,"count":{},"scroll_height":{:.1},"elements":[{}]}}"#,
        elements.len(),
        Document::scroll_height(root),
        elements.join(",")
    )
}

pub(super) fn dbg_dump_box(depth: usize, node: &crate::WebCore, buf: &mut String) {
    use crate::types::Display;
    use std::fmt::Write;
    if matches!(node.style.box_.display, Display::None) {
        return;
    }
    let indent = "  ".repeat(depth);
    let tag = if node.tag.is_empty() {
        "(box)"
    } else {
        &node.tag
    };
    let id = node
        .attributes
        .get("id")
        .map(|v| format!("#{v}"))
        .unwrap_or_default();
    let cls = node
        .attributes
        .get("class")
        .map(|v| {
            format!(
                ".{}",
                v.split_whitespace().take(3).collect::<Vec<_>>().join(".")
            )
        })
        .unwrap_or_default();
    let text_preview = if node.tag == "#text" && !node.text.is_empty() {
        let s: String = node.text.chars().take(40).collect();
        format!(" {:?}", s.trim())
    } else {
        String::new()
    };
    let _ = writeln!(
        buf,
        "{}{}{}{} [{:?} pos={:?} w={:?} h={:?}] c=[{:.0},{:.0} {:.0}x{:.0}] m=[{:.0},{:.0} {:.0}x{:.0}]{}",
        indent,
        tag,
        id,
        cls,
        node.style.box_.display,
        node.style.box_.position,
        node.style.box_.width,
        node.style.box_.height,
        node.layout.content_rect.x,
        node.layout.content_rect.y,
        node.layout.content_rect.w,
        node.layout.content_rect.h,
        node.layout.margin_rect.x,
        node.layout.margin_rect.y,
        node.layout.margin_rect.w,
        node.layout.margin_rect.h,
        text_preview
    );
    for child in node.effective_children() {
        dbg_dump_box(depth + 1, child, buf);
    }
}

pub(super) fn dbg_serialize_html(node: &crate::WebCore, buf: &mut String, depth: usize) {
    use std::fmt::Write;
    if node.tag == "#text" {
        let t = node.text.trim();
        if !t.is_empty() {
            let _ = write!(buf, "{}", t);
        }
        return;
    }
    let indent = "  ".repeat(depth);
    let _ = write!(buf, "{}<{}", indent, node.tag);
    for (k, v) in &node.attributes {
        let _ = write!(buf, " {}={}", k, dbg_json_escape(v));
    }
    let _ = write!(buf, ">");
    if !node.children.is_empty() {
        let _ = writeln!(buf);
        for child in &node.children {
            dbg_serialize_html(child, buf, depth + 1);
        }
        let _ = write!(buf, "{}</{}>", indent, node.tag);
    } else {
        let _ = write!(buf, "</{}>", node.tag);
    }
    let _ = writeln!(buf);
}

pub(super) fn dbg_selector_center(doc: &Document, selector: &str) -> Option<(f32, f32)> {
    dbg_select_composed_with_pseudo(&doc.root, doc, selector)
        .into_iter()
        .find_map(|node| {
            let r = doc.get_bounding_client_rect(node.node_id)?;
            if r.w > 0.0 && r.h > 0.0 {
                Some((r.x + r.w / 2.0, r.y + r.h / 2.0))
            } else {
                None
            }
        })
}

pub(super) fn dbg_element_scroll_offsets(
    doc: &Document,
) -> std::collections::HashMap<u32, (f32, f32)> {
    let mut offsets = std::collections::HashMap::new();
    dbg_walk_composed(&doc.root, &mut |node| {
        if node.node_id != 0 && (node.layout.scroll_left != 0.0 || node.layout.scroll_top != 0.0) {
            offsets.insert(
                node.node_id,
                (node.layout.scroll_left, node.layout.scroll_top),
            );
        }
    });
    offsets
}

impl BrowserApp {
    /// Handle a single remote debug command line against the active tab.
    pub(super) fn handle_debug_command(&mut self, line: &str) -> String {
        reset_debug_query_memo();
        let line = line.trim();
        if line.is_empty() {
            return String::new();
        }
        let t0 = std::time::Instant::now();
        let cmd = dbg_json_str(line, "cmd").unwrap_or_default();
        if self.pending_startup.is_some()
            && !matches!(cmd.as_str(), "profile" | "native-window" | "tabs" | "quit")
        {
            return r#"{"ok":false,"error":"browser font setup pending"}"#.into();
        }
        let result = self.dispatch_debug_cmd(&cmd, line);
        if debug_result_requests_redraw(&cmd, &result) {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        let cmd_ms = t0.elapsed().as_micros() as f64 / 1000.0;
        if result.starts_with(r#"{"ok":true"#) && cmd != "perf" {
            let insert_pos = result.len() - 1;
            let mut r = result;
            r.insert_str(insert_pos, &format!(r#","cmd_ms":{:.2}"#, cmd_ms));
            r
        } else {
            result
        }
    }

    fn dispatch_debug_cmd(&mut self, cmd: &str, line: &str) -> String {
        match cmd {
            "browser-ui" => {
                let action = dbg_json_str(line, "action");
                match dbg_json_str(line, "action").as_deref() {
                    Some("click") | Some("hover") => {
                        let point = if let Some(selector) = dbg_json_str(line, "selector") {
                            self.address_suggestions.as_ref().and_then(|s| s.control_point(&selector))
                                .or_else(|| self.chrome_menu.as_ref().and_then(|menu| menu.control_point(&selector, self.width, self.chrome_height)))
                                .or_else(|| self.inspector_panel.as_ref().filter(|_| self.inspect_mode)
                                    .and_then(|panel| panel.control_point(&selector))
                                    .map(|(x,y)| (x + self.page_width(), y + self.chrome_height)))
                                .or_else(|| self.chrome_doc.as_ref().and_then(|doc| dom::query_selector(&doc.root, &selector))
                                .map(|node| { let r = node.layout.border_rect; (r.x + r.w / 2.0, r.y + r.h / 2.0) })
                                )
                        } else { dbg_json_num(line, "x").zip(dbg_json_num(line, "y")) };
                        let Some((x, y)) = point else { return r#"{"ok":false,"error":"missing browser control"}"#.into(); };
                        if action.as_deref() == Some("hover") {
                            self.mouse_pos = (x, y);
                            if let Some(suggestions) = self.address_suggestions.as_mut().filter(|s| s.contains(x,y)) {
                                let hit = suggestions.hit(x,y);
                                suggestions.select(hit);
                            } else if let Some(menu) = self.chrome_menu.as_mut() {
                                let hit = menu.hit(x, y, self.width, self.chrome_height);
                                menu.hover(hit);
                            } else {
                                self.chrome_pixmap_dirty |= self.chrome_doc.as_mut()
                                    .is_some_and(|document| document.process_pointer_motion((x, y)));
                            }
                        } else if self.chrome_menu.is_none() && self.inspect_close_hit(x, y) {
                            self.set_inspector(false);
                        } else if self.chrome_menu.is_none() && self.inspect_mode
                            && x >= self.page_width() && y >= self.chrome_height {
                            self.inspector_click(x - self.page_width(), y - self.chrome_height);
                        } else if let Some(index) = self.address_suggestions.as_ref().and_then(|s| s.hit(x,y)) {
                            let url = self.address_suggestions.as_ref().unwrap().url(index).to_string();
                            self.address_suggestions = None;
                            self.navigate(url);
                        } else if let Some(action) = self.chrome_menu.as_ref().and_then(|menu| menu.hit(x, y, self.width, self.chrome_height)) {
                            self.activate_menu_action(action);
                        } else {
                            let hit = self.chrome_hit(x, y);
                            if matches!(hit, ChromeHit::UrlBar) {
                                self.address_pointer_button(true, (x, y));
                                self.address_pointer_button(false, (x, y));
                            } else { self.activate_chrome_hit(hit); }
                        }
                    }
                    Some("key") if self.chrome_menu.is_some() => {
                        match dbg_json_str(line, "key").as_deref() {
                            Some("ArrowDown") => self.chrome_menu.as_mut().unwrap().move_selection(true),
                            Some("ArrowUp") => self.chrome_menu.as_mut().unwrap().move_selection(false),
                            Some("Escape") | Some("Tab") => self.chrome_menu = None,
                            Some("Enter") | Some(" ") => {
                                if let Some(action) = self.chrome_menu.as_ref().and_then(chrome::BrowserMenu::selected_action) {
                                    self.activate_menu_action(action);
                                }
                            }
                            _ => return r#"{"ok":false,"error":"unsupported menu key"}"#.into(),
                        }
                    }
                    Some("type") if self.inspect_mode && !self.url_focused
                        && self.inspector_panel.as_ref().is_some_and(InspectorPanel::editor_focused) => {
                        for character in dbg_json_str(line, "text").unwrap_or_default().chars() {
                            let mut event = crate::dom::events::DomEvent::new("keydown", 0);
                            event.key_code = character as u32;
                            event.char_code = Some(character);
                            let action = self.inspector_panel.as_mut().and_then(|panel| panel.keyboard(event));
                            self.inspector_action(action);
                        }
                    }
                    Some("key") | Some("select-all") if self.inspect_mode && !self.url_focused
                        && self.inspector_panel.as_ref().is_some_and(InspectorPanel::editor_focused) => {
                        let key = dbg_json_str(line, "key").unwrap_or_default();
                        let mut event = crate::dom::events::DomEvent::new("keydown", 0);
                        event.key_code = if action.as_deref() == Some("select-all") { 65 } else {
                            match key.as_str() { "Enter" => 13, "Escape" => 27, "Backspace" => 8, "Delete" => 46,
                                "ArrowLeft" => 37, "ArrowRight" => 39, "ArrowUp" => 38, "ArrowDown" => 40, "Tab" => 9, _ => 0 }
                        };
                        event.ctrl_key = action.as_deref() == Some("select-all");
                        let action = self.inspector_panel.as_mut().and_then(|panel| panel.keyboard(event));
                        self.inspector_action(action);
                    }
                    Some("type") if self.url_focused => {
                        for ch in dbg_json_str(line, "text").unwrap_or_default().chars() {
                            self.edit_address(0, Some(ch), false, false, false, false);
                        }
                    }
                    Some("submit") if self.url_focused => self.navigate_address(),
                    Some("select-all") if self.url_focused => self.edit_address(65, Some('a'), true, false, false, false),
                    Some("key") if self.url_focused => {
                        let key = dbg_json_str(line, "key").unwrap_or_default();
                        if key == "Enter" { self.navigate_address(); }
                        else if !self.address_completion_key(&key) {
                        let ch = key.chars().next().filter(|_| key.chars().count() == 1);
                        let code = match key.as_str() {
                            "Backspace" => 8,
                            "Delete" => 46,
                            "ArrowLeft" => 37,
                            "ArrowRight" => 39,
                            "Home" => 36,
                            "End" => 35,
                            _ => ch.map(u32::from).unwrap_or(0),
                        };
                        self.edit_address(code, ch,
                            dbg_json_bool(line, "ctrl").unwrap_or(false),
                            dbg_json_bool(line, "shift").unwrap_or(false),
                            dbg_json_bool(line, "alt").unwrap_or(false),
                            dbg_json_bool(line, "meta").unwrap_or(false));
                        }
                    }
                    Some(_) => return r#"{"ok":false,"error":"unsupported action or address not focused"}"#.into(),
                    None => {}
                }
                if action.is_some() {
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
                let tabs = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(index, tab)| {
                        format!(
                            r#"{{"index":{index},"active":{},"url":{},"title":{},"loading":{}}}"#,
                            index == self.active,
                            json_quote(&tab.url),
                            json_quote(&tab.title),
                            tab.loading
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let controls = self
                    .chrome_doc
                    .as_ref()
                    .map(|doc| {
                        [
                            "#url-input",
                            "#address-icon",
                            "#btn-new-tab",
                            "#btn-back",
                            "#btn-fwd",
                            "#btn-reload",
                            "#ext-btn",
                            "#window-min",
                            "#window-max",
                            "#window-close",
                        ]
                        .iter()
                        .filter_map(|selector| {
                            let node = dom::query_selector(&doc.root, selector)?;
                            let r = node.layout.border_rect;
                            Some(format!(
                                r#"{{"selector":{},"x":{},"y":{},"width":{},"height":{}}}"#,
                                json_quote(selector),
                                r.x,
                                r.y,
                                r.w,
                                r.h
                            ))
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                    })
                    .unwrap_or_default();
                let displayed_address = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|doc| doc.query_selector("#url-input").map(|id| doc.value(id)));
                format!(
                    r#"{{"ok":true,"active":{},"inspector":{},"address":{},"displayed_address":{},"focused":{},"tabs":[{}],"controls":[{}],"menu":{},"suggestions":{},"selection":{},"link_destination":{}}}"#,
                    self.active,
                    serde_json::json!({"open":self.inspect_mode,"target":self.inspect_node,
                        "close_point":[self.width - 16.0, self.chrome_height + 16.0]}),
                    json_quote(&self.url_text),
                    displayed_address
                        .as_deref()
                        .map(json_quote)
                        .unwrap_or_else(|| "null".into()),
                    self.url_focused,
                    tabs,
                    controls,
                    self.chrome_menu.as_ref().map(|menu| menu.debug_state(self.width, self.chrome_height))
                        .unwrap_or(serde_json::Value::Null),
                    self.address_suggestions.as_ref().map(|s| s.debug_state()).unwrap_or(serde_json::Value::Null),
                    self.chrome_doc.as_ref().and_then(|doc| { let id=doc.query_selector("#url-input")?;
                        Some(serde_json::json!({"start":doc.selection_start(id),"end":doc.selection_end(id)}))
                    }).unwrap_or(serde_json::Value::Null),
                    self.tabs[self.active].view.hovered_link_url().as_deref().map(json_quote).unwrap_or_else(|| "null".into())
                )
            }
            "compare-snapshot" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.into();
                };
                let selector = dbg_json_str(line, "selector");
                let roots: std::collections::HashSet<u32> = selector
                    .as_ref()
                    .map(|sel| {
                        dbg_select_composed_with_pseudo(&doc.root, doc, sel)
                            .iter()
                            .map(|n| n.node_id)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut id_counts = std::collections::HashMap::new();
                let mut hidden_nodes = std::collections::HashMap::new();
                Document::walk_all(&doc.root, &mut |n| {
                    if let Some(reason) = dbg_compare_hidden_box_reason(n.style.box_.display, n.style.effects.opacity) {
                        hidden_nodes.insert(n.node_id, reason);
                    }
                    if let Some(id) = n.attributes.get("id").filter(|id| !id.is_empty()) {
                        *id_counts.entry(id.clone()).or_insert(0usize) += 1;
                    }
                });
                let mut elements = Vec::new();
                Document::walk_all(&doc.root, &mut |node| {
                    use crate::dom::arena::{NodeId, NodeType};
                    let Some(dom) = doc.arena.try_get(NodeId(node.node_id)) else {
                        return;
                    };
                    if dom.node_type != NodeType::Element {
                        return;
                    }
                    let mut selected = selector.is_none();
                    let mut path = Vec::new();
                    let mut anchor = String::new();
                    let mut hidden_by = if node.style.text.visibility {
                        String::new()
                    } else {
                        "visibility:hidden".to_string()
                    };
                    let mut current = NodeId(node.node_id);
                    while let Some(n) = doc.arena.try_get(current) {
                        selected |= roots.contains(&current.0);
                        if hidden_by.is_empty() {
                            if let Some(reason) = hidden_nodes.get(&current.0) {
                                hidden_by = format!("{reason} on {} (node {})", n.tag, current.0);
                            }
                        }
                        if anchor.is_empty() {
                            if let Some(id) = n
                                .attributes
                                .get("id")
                                .filter(|id| id_counts.get(*id) == Some(&1))
                            {
                                let suffix =
                                    path.iter().rev().cloned().collect::<Vec<_>>().join(" > ");
                                anchor = format!("{}|{}", id.len(), id);
                                anchor.push_str(&suffix);
                            }
                        }
                        if n.node_type == NodeType::Element {
                            let mut index = 1;
                            let mut sibling = n.prev_sibling;
                            while let Some(s) = doc.arena.try_get(sibling) {
                                if s.node_type == NodeType::Element && s.tag == n.tag {
                                    index += 1;
                                }
                                sibling = s.prev_sibling;
                            }
                            path.push(format!("{}:nth-of-type({index})", n.tag));
                        }
                        current = n.parent;
                    }
                    if !selected {
                        return;
                    }
                    path.reverse();
                    let s = &node.style;
                    let text = dbg_compare_direct_text(doc, node.node_id);
                    let attrs = ["href", "src", "alt", "aria-label", "role", "name", "type"]
                        .iter()
                        .filter_map(|key| {
                            dom.attributes.get(*key).map(|value| {
                                format!("{}:{}", dbg_json_escape(key), dbg_json_escape(value))
                            })
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    let client_rect = doc
                        .get_bounding_client_rect(node.node_id)
                        .map(|rect| [rect.x, rect.y, rect.w, rect.h]);
                    elements.push(format!(r#"{{"path":{},"anchor":{},"text":{},"hidden_by":{},"attrs":{{{}}},"computed":{},"client_rect":{},"colors":{{"color":[{},{},{},{}],"background":[{},{},{},{}]}},"image":{{"src":{},"width":{},"height":{},"decoded":{}}}}}"#,
                        dbg_json_escape(&path.join(" > ")), dbg_json_escape(&anchor), dbg_json_escape(&text), dbg_json_escape(&hidden_by), attrs, dbg_computed_json(node), serde_json::to_string(&client_rect).unwrap(),
                        s.text.color.r,s.text.color.g,s.text.color.b,s.text.color.a,
                        s.background.background_color.r,s.background.background_color.g,s.background.background_color.b,s.background.background_color.a,
                        dbg_json_escape(&node.resolved_src),node.image_width,node.image_height,
                        node.image_data.is_some() || node.svg_document.is_some()));
                });
                format!(
                    r#"{{"ok":true,"url":{},"loading":{},"chrome_port":{},"elements":[{}]}}"#,
                    dbg_json_escape(&self.tabs[self.active].url),
                    self.tabs[self.active].loading,
                    self.chrome_port,
                    elements.join(",")
                )
            }
            "chrome-eval" => {
                if self.chrome_port == 0 {
                    return r#"{"ok":false,"error":"start GUI with --chrome"}"#.to_string();
                }
                let Some(expression) = dbg_json_str(line, "expression") else {
                    return r#"{"ok":false,"error":"chrome-eval needs expression"}"#.to_string();
                };
                let params = format!(
                    r#"{{"expression":{},"returnByValue":true}}"#,
                    json_quote(&expression)
                );
                match cdp_send(self.chrome_port, "Runtime.evaluate", &params) {
                    Ok(response) => format!(r#"{{"ok":true,"cdp":{response}}}"#),
                    Err(error) => format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error)),
                }
            }
            "chrome-type" => {
                if self.chrome_port == 0 {
                    return r#"{"ok":false,"error":"start GUI with --chrome"}"#.to_string();
                }
                let Some(value) = dbg_json_str(line, "text") else {
                    return r#"{"ok":false,"error":"chrome-type needs text"}"#.to_string();
                };
                let params = format!(r#"{{"text":{}}}"#, json_quote(&value));
                match cdp_send(self.chrome_port, "Input.insertText", &params) {
                    Ok(response) => format!(r#"{{"ok":true,"cdp":{response}}}"#),
                    Err(error) => format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error)),
                }
            }
            "chrome-key" => {
                if self.chrome_port == 0 {
                    return r#"{"ok":false,"error":"start GUI with --chrome"}"#.to_string();
                }
                let events = match dbg_key_events(line) {
                    Ok(events) => events,
                    Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
                };
                for &event in events {
                    let key_up = event == crate::dom::HtmlEventType::KeyUp;
                    let params = match chrome_key_params(line, key_up) {
                        Ok(params) => params,
                        Err(error) => {
                            return serde_json::json!({"ok":false,"error":error}).to_string();
                        }
                    };
                    match cdp_send(self.chrome_port, "Input.dispatchKeyEvent", &params) {
                        Err(error) => {
                            return serde_json::json!({"ok":false,"error":error}).to_string();
                        }
                        Ok(response) => {
                            if let Ok(response) =
                                serde_json::from_str::<serde_json::Value>(&response)
                                && response.get("error").is_some()
                            {
                                return serde_json::json!({"ok":false,"cdp":response}).to_string();
                            }
                        }
                    }
                }
                r#"{"ok":true}"#.to_string()
            }
            "chrome-sync" => {
                if self.chrome_port == 0 {
                    return r#"{"ok":false,"error":"start GUI with --chrome"}"#.to_string();
                }
                let url = self.tabs[self.active].url.clone();
                let params = format!(r#"{{"url":{}}}"#, json_quote(&url));
                match cdp_send(self.chrome_port, "Page.navigate", &params) {
                    Ok(response) => format!(r#"{{"ok":true,"cdp":{response}}}"#),
                    Err(error) => format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error)),
                }
            }
            "chrome-screenshot" => {
                if self.chrome_port == 0 {
                    return r#"{"ok":false,"error":"start GUI with --chrome"}"#.to_string();
                }
                let path = dbg_json_str(line, "out")
                    .unwrap_or_else(|| "chrome_screenshot.png".to_string());
                match cdp_send(
                    self.chrome_port,
                    "Page.captureScreenshot",
                    r#"{"format":"png"}"#,
                ) {
                    Ok(response) => {
                        match decode_cdp_screenshot(&response).and_then(|bytes| {
                            std::fs::write(&path, bytes).map_err(|e| e.to_string())
                        }) {
                            Ok(()) => {
                                format!(r#"{{"ok":true,"path":{}}}"#, dbg_json_escape(&path))
                            }
                            Err(error) => {
                                format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error))
                            }
                        }
                    }
                    Err(error) => format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error)),
                }
            }
            // ── Screenshot ───────────────────────────────────────────────────
            "screenshot" => {
                let path = dbg_json_str(line, "out").unwrap_or_else(|| "snapshot.png".to_string());
                if dbg_json_bool(line, "presented").unwrap_or(false) {
                    return match self.platform.as_ref() {
                        Some(platform) => match platform.save_presented_png(&path) {
                            Ok((width, height)) => format!(
                                r#"{{"ok":true,"path":{},"width":{},"height":{},"presented":true}}"#,
                                dbg_json_escape(&path),
                                width,
                                height,
                            ),
                            Err(error) => {
                                format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error),)
                            }
                        },
                        None => r#"{"ok":false,"error":"no GUI surface"}"#.to_string(),
                    };
                }
                let scale = dbg_json_num(line, "scale")
                    .map(|v| v.clamp(0.25, 4.0) as f32)
                    .unwrap_or(1.0);
                let view_w = self.width;
                let view_h = self.content_h();
                let phys_w = ((view_w as f32) * scale).ceil() as u32;
                let ch = ((view_h as f32) * scale).ceil() as u32;
                if self.tabs[self.active].view.document().is_none() {
                    return r#"{"ok":false,"error":"no document loaded"}"#.to_string();
                }
                let Some(mut pm) = tiny_skia::Pixmap::new(phys_w.max(1), ch.max(1)) else {
                    return r#"{"ok":false,"error":"pixmap alloc failed"}"#.to_string();
                };
                pm.fill(tiny_skia::Color::WHITE);
                self.tabs[self.active].view.resize(view_w, view_h);
                self.tabs[self.active].view.paint_into(&mut pm, 0, 0, scale);
                match pm.save_png(&path) {
                    Ok(_) => format!(
                        r#"{{"ok":true,"path":{},"width":{},"height":{},"scale":{}}}"#,
                        dbg_json_escape(&path),
                        phys_w,
                        ch,
                        scale
                    ),
                    Err(e) => format!(
                        r#"{{"ok":false,"error":{}}}"#,
                        dbg_json_escape(&e.to_string())
                    ),
                }
            }
            // ── Navigation ───────────────────────────────────────────────────
            "navigate" => match dbg_json_str(line, "url") {
                Some(u) => {
                    self.navigate(normalize_url(u));
                    format!(r#"{{"ok":true}}"#)
                }
                None => r#"{"ok":false,"error":"navigate needs url"}"#.to_string(),
            },
            "back" => {
                if self.tabs[self.active].can_back() {
                    self.go_back();
                    format!(
                        r#"{{"ok":true,"url":{}}}"#,
                        dbg_json_escape(&self.tabs[self.active].url)
                    )
                } else {
                    r#"{"ok":false,"error":"no back history"}"#.to_string()
                }
            }
            "forward" => {
                if self.tabs[self.active].can_forward() {
                    self.go_forward();
                    format!(
                        r#"{{"ok":true,"url":{}}}"#,
                        dbg_json_escape(&self.tabs[self.active].url)
                    )
                } else {
                    r#"{"ok":false,"error":"no forward history"}"#.to_string()
                }
            }
            "page_reuse" => {
                let scale = self.platform.as_ref().map_or(1.0, |platform| platform.scale_factor());
                let mut report = self.tabs[self.active].view.page_reuse_diagnostic(scale);
                let destination = self.window.as_ref().map(|window| {
                    let size = window.inner_size();
                    let y = ((self.chrome_height * scale) as u32).min(size.height);
                    let (width, height) = self.tabs[self.active].view.viewport_size();
                    serde_json::json!({ "dimensions": [size.width, size.height], "origin": [0, y],
                        "fits": width.is_finite() && height.is_finite() && scale.is_finite()
                            && width > 0.0 && height > 0.0 && scale > 0.0
                            && f64::from((width * scale).ceil()) <= f64::from(size.width)
                            && f64::from(y) + f64::from((height * scale).ceil()) <= f64::from(size.height) })
                });
                report["destination"] = serde_json::json!(destination);
                report.to_string()
            }
            "profile" => {
                if let Some(enabled) = dbg_json_bool(line, "group_raster_diagnostics") {
                    if !crate::profile::set_group_raster_diagnostics(enabled) {
                        return r#"{"ok":false,"error":"group raster diagnostics require --profile"}"#.into();
                    }
                }
                if let Some(enabled) = dbg_json_bool(line, "group_raster_cache") {
                    if !crate::profile::is_enabled() {
                        return r#"{"ok":false,"error":"group raster comparison requires --profile"}"#.into();
                    }
                    crate::profile::set_group_raster_cache_enabled(enabled);
                }
                if let Some(enabled) = dbg_json_bool(line, "input_timeline") {
                    crate::profile::set_input_timeline_enabled(enabled);
                }
                if dbg_json_bool(line, "reset").unwrap_or(false) {
                    crate::profile::reset();
                }
                profile_json(dbg_json_num(line, "limit").unwrap_or(20.0) as usize)
            }
            // ── Browse tab list / switch ──────────────────────────────────────
            "tabs" => {
                let list: Vec<String> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let icon = t.icon(self.tab_icon.as_ref()).map(|icon|
                            format!(r#"{{"width":{},"height":{}}}"#, icon.width(), icon.height()))
                            .unwrap_or_else(|| "null".into());
                        format!(
                            r#"{{"index":{},"active":{},"url":{},"title":{},"icon":{}}}"#,
                            i,
                            i == self.active,
                            dbg_json_escape(&t.url),
                            dbg_json_escape(&t.title),
                            icon
                        )
                    })
                    .collect();
                format!(
                    r#"{{"ok":true,"count":{},"tabs":[{}]}}"#,
                    list.len(),
                    list.join(",")
                )
            }
            "switch-tab" => {
                if let Some(idx) = dbg_json_num(line, "index") {
                    self.switch_tab(idx as usize);
                    format!(r#"{{"ok":true,"index":{}}}"#, idx as usize)
                } else {
                    r#"{"ok":false,"error":"switch-tab needs index"}"#.to_string()
                }
            }
            "native-window" => {
                let Some(window) = self.window.as_ref() else {
                    return r#"{"ok":false,"error":"no native window"}"#.into();
                };
                let monitors: Vec<_> = window.available_monitors().collect();
                if let Some(index) = dbg_json_num(line, "monitor") {
                    let Some(monitor) = monitors.get(index as usize) else {
                        return r#"{"ok":false,"error":"invalid monitor"}"#.into();
                    };
                    window.set_outer_position(monitor.position());
                    if dbg_json_bool(line, "fullscreen") == Some(true) {
                        window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(Some(
                            monitor.clone(),
                        ))));
                    }
                }
                if dbg_json_bool(line, "fullscreen") == Some(false) {
                    window.set_fullscreen(None);
                }
                if let (Some(width), Some(height)) =
                    (dbg_json_num(line, "width"), dbg_json_num(line, "height"))
                {
                    if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
                        let _ =
                            window.request_inner_size(winit::dpi::LogicalSize::new(width, height));
                    }
                }
                let size = window.inner_size();
                serde_json::json!({
                    "ok": true,
                    "physical_size": [size.width, size.height],
                    "scale": window.scale_factor(),
                    "monitors": monitors.iter().enumerate().map(|(index, monitor)| {
                        let size = monitor.size();
                        let position = monitor.position();
                        serde_json::json!({"index": index, "name": monitor.name(),
                            "physical_size": [size.width, size.height],
                            "position": [position.x, position.y], "scale": monitor.scale_factor()})
                    }).collect::<Vec<_>>()
                })
                .to_string()
            }
            // ── Resize ───────────────────────────────────────────────────────
            "resize" => {
                let Some(size) = debug_window_resize_request(line, self.width, self.height) else {
                    return r#"{"ok":false,"error":"resize needs positive finite dimensions"}"#.into();
                };
                if let Some(window) = &self.window {
                    // The native resize event commits platform, page and chrome dimensions together.
                    let _ = window.request_inner_size(size);
                } else {
                    self.width = size.width;
                    self.height = size.height;
                    self.pending_window_resize = true;
                    self.commit_window_resize();
                }
                serde_json::json!({"ok":true,"requested_width":size.width,
                    "requested_height":size.height,"width":self.width,"height":self.content_h()}).to_string()
            }
            // ── Scroll ───────────────────────────────────────────────────────
            "scroll-request" | "scroll-metrics" | "wheel" | "pointer" => {
                let (width, height) = (self.page_width(), self.content_h());
                dispatch_view_input_command(
                    &mut self.tabs[self.active].view,
                    cmd,
                    line,
                    width,
                    height,
                )
            }
            "scroll" => {
                if self.tabs[self.active].view.document().is_none() {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                } else {
                    let before = self.tabs[self.active]
                        .view
                        .document()
                        .as_deref()
                        .map(dbg_element_scroll_offsets)
                        .unwrap_or_default();
                    let mut changed = false;
                    if dbg_json_num(line, "dx").is_some() || dbg_json_num(line, "dy").is_some() {
                        let dx = dbg_json_num(line, "dx").unwrap_or(0.0);
                        let dy = dbg_json_num(line, "dy").unwrap_or(0.0);
                        changed = self.tabs[self.active].view.scroll_by(dx, dy);
                    } else if let Some(y) = dbg_json_num(line, "y") {
                        changed = self.tabs[self.active].view.scroll_to(0.0, y);
                    }
                    let element_scroll = self.tabs[self.active]
                        .view
                        .document()
                        .as_deref()
                        .and_then(|doc| {
                            let after = dbg_element_scroll_offsets(doc);
                            after.iter().find_map(|(id, offset)| {
                                (before.get(id).copied().unwrap_or((0.0, 0.0)) != *offset)
                                    .then_some(*id)
                            })
                        });
                    format!(
                        r#"{{"ok":true,"changed":{},"scroll_x":{:.0},"scroll_y":{:.0},"element_scroll":{}}}"#,
                        changed,
                        self.tabs[self.active]
                            .view
                            .document()
                            .as_deref()
                            .map_or(0.0, |doc| doc.scroll_x),
                        self.tabs[self.active].view.scroll_y(),
                        element_scroll.map_or("null".to_string(), |id| id.to_string()),
                    )
                }
            }
            // ── Click ────────────────────────────────────────────────────────
            "click" => {
                let coords = if let Some(sel) = dbg_json_str(line, "selector") {
                    let document = self.tabs[self.active].view.document();
                    let doc = document.as_deref();
                    doc.and_then(|d| dbg_selector_center(d, &sel))
                        .ok_or_else(|| {
                            format!(
                                r#"{{"ok":false,"error":"no element matches {}"}}"#,
                                dbg_json_escape(&sel)
                            )
                        })
                } else if let (Some(x), Some(y)) =
                    (dbg_json_num(line, "x"), dbg_json_num(line, "y"))
                {
                    Ok((x, y))
                } else {
                    return r#"{"ok":false,"error":"click needs x,y or selector"}"#.to_string();
                };
                let (x, y) = match coords {
                    Ok(c) => c,
                    Err(e) => return e,
                };
                let button = dbg_json_num(line, "button").unwrap_or(0.0) as u8;
                if button == 0 && self.pick_inspector_element(x, y) {
                    if let Some(panel) = self.inspector_panel.as_mut() { panel.take_pick_release(); }
                    return format!(r#"{{"ok":true,"inspected":{}}}"#, self.inspect_node);
                }
                if button == 2 { self.chrome_menu = None; }
                self.tabs[self.active]
                    .view
                    .handle_mouse_button_with_modifiers(
                        crate::dom::HtmlEventType::MouseDown,
                        x,
                        y,
                        button,
                        dbg_json_bool(line, "ctrl").unwrap_or(false),
                        dbg_json_bool(line, "shift").unwrap_or(false),
                        dbg_json_bool(line, "alt").unwrap_or(false),
                        dbg_json_bool(line, "meta").unwrap_or(false),
                    );
                self.tabs[self.active]
                    .view
                    .handle_mouse_button_with_modifiers(
                        crate::dom::HtmlEventType::MouseUp,
                        x,
                        y,
                        button,
                        dbg_json_bool(line, "ctrl").unwrap_or(false),
                        dbg_json_bool(line, "shift").unwrap_or(false),
                        dbg_json_bool(line, "alt").unwrap_or(false),
                        dbg_json_bool(line, "meta").unwrap_or(false),
                    );
                if button == 2 { self.open_page_context_menu(); }
                format!(r#"{{"ok":true,"x":{:.0},"y":{:.0}}}"#, x, y)
            }
            // ── Hover ────────────────────────────────────────────────────────
            "hover" => {
                let coords = if let Some(sel) = dbg_json_str(line, "selector") {
                    let document = self.tabs[self.active].view.document();
                    let doc = document.as_deref();
                    doc.and_then(|d| dbg_selector_center(d, &sel))
                        .ok_or_else(|| {
                            format!(
                                r#"{{"ok":false,"error":"no element matches {}"}}"#,
                                dbg_json_escape(&sel)
                            )
                        })
                } else if let (Some(x), Some(y)) =
                    (dbg_json_num(line, "x"), dbg_json_num(line, "y"))
                {
                    Ok((x, y))
                } else {
                    return r#"{"ok":false,"error":"hover needs x,y or selector"}"#.to_string();
                };
                let (x, y) = match coords {
                    Ok(c) => c,
                    Err(e) => return e,
                };
                self.mouse_pos = (x, y + self.chrome_height);
                let scale = self.platform.as_ref().map_or(1.0, |platform| platform.scale_factor());
                self.mouse_physical = (self.mouse_pos.0 * scale, self.mouse_pos.1 * scale);
                let changed = self.tabs[self.active].view.handle_mouse_move(x, y);
                self.trace_input_timeline(
                    "synthetic_pointer",
                    "synthetic_hover",
                    Some((x, y)),
                    Some(changed),
                    None,
                );
                format!(r#"{{"ok":true,"changed":{}}}"#, changed)
            }
            // ── Type / Key ───────────────────────────────────────────────────
            "type" => match dbg_json_str(line, "text") {
                Some(text) => {
                    let mut any = false;
                    for ch in text.chars() {
                        if self.tabs[self.active].view.handle_key(
                            crate::dom::HtmlEventType::KeyDown,
                            ch as u32,
                            Some(ch),
                            false,
                            false,
                            false,
                            false,
                        ) {
                            any = true;
                        }
                    }
                    if any {}
                    format!(r#"{{"ok":true,"typed":{}}}"#, any)
                }
                None => r#"{"ok":false,"error":"type needs text"}"#.to_string(),
            },
            "key" => dbg_send_key(&mut self.tabs[self.active].view, line),
            "cancel-input" => serde_json::json!({
                "ok":true,
                "changed":self.tabs[self.active].view.cancel_input(),
            })
            .to_string(),
            // ── Find / Text / Attr / HTML ────────────────────────────────────
            "control-state" => {
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                self.tabs[self.active]
                    .view
                    .document()
                    .as_deref()
                    .map_or_else(
                        || r#"{"ok":false,"error":"no document"}"#.to_string(),
                        |doc| dbg_control_state(doc, &selector),
                    )
            }
            "find" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut results = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                let id =
                                    node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
                                let cls = node
                                    .attributes
                                    .get("class")
                                    .map(|v| v.as_str())
                                    .unwrap_or("");
                                let r = &node.layout.content_rect;
                                results.push(format!(r#"{{"node_id":{},"tag":{},"id":{},"class":{},"x":{:.0},"y":{:.0},"w":{:.0},"h":{:.0}}}"#,
                                        node.node_id, dbg_json_escape(&node.tag), dbg_json_escape(id), dbg_json_escape(cls),
                                        r.x, r.y, r.w, r.h));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        results.len(),
                        results.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"find needs selector"}"#.to_string(),
            },
            "text" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut texts = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                let mut t = String::new();
                                dbg_collect_text(node, &mut t);
                                texts.push(dbg_json_escape(&t));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"texts":[{}]}}"#,
                        texts.len(),
                        texts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"text needs selector"}"#.to_string(),
            },
            "attr" => match (dbg_json_str(line, "selector"), dbg_json_str(line, "name")) {
                (Some(sel), Some(name)) => {
                    let mut values = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                if let Some(v) = node.attributes.get(&name) {
                                    values.push(dbg_json_escape(v));
                                }
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"values":[{}]}}"#,
                        values.len(),
                        values.join(",")
                    )
                }
                _ => r#"{"ok":false,"error":"attr needs selector and name"}"#.to_string(),
            },
            "html" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut results = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                let mut buf = String::new();
                                dbg_serialize_html(node, &mut buf, 0);
                                results.push(dbg_json_escape(&buf));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"html":[{}]}}"#,
                        results.len(),
                        results.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"html needs selector"}"#.to_string(),
            },
            // ── Inspect / Computed ───────────────────────────────────────────
            "inspect" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut parts = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                parts.push(dbg_inspect_json(node));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        parts.len(),
                        parts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"inspect needs selector"}"#.to_string(),
            },
            "svg-metrics" => {
                if let Some((doc, _renderer)) =
                    self.tabs[self.active].view.document_and_renderer_mut()
                {
                    format!(r#"{{"ok":true,"svg":{}}}"#, dbg_svg_metrics_json(&doc.root))
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "client-rects" => match dbg_json_str(line, "selector") {
                Some(selector) => self.tabs[self.active].view.document().as_deref()
                    .map(|doc| dbg_client_rects_json(doc, &selector))
                    .unwrap_or_else(|| r#"{"ok":false,"error":"no document"}"#.into()),
                None => r#"{"ok":false,"error":"client-rects needs selector"}"#.into(),
            },
            "computed" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut parts = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                parts.push(dbg_computed_json(node));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        parts.len(),
                        parts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"computed needs selector"}"#.to_string(),
            },
            "lines" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut parts = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                let lines: Vec<String> = node.layout.line_cache.iter().map(|line| {
                                    format!(
                                        r#"{{"x":{},"y":{},"w":{},"h":{},"ascent":{},"descent":{},"strut":{},"text_start":{},"text_length":{},"text_x_offset":{},"char_x":{},"visual":{}}}"#,
                                        line.x, line.y, line.width, line.height,
                                        line.ascent, line.descent,
                                        line.strut.map_or(serde_json::Value::Null, |strut|
                                            serde_json::json!({"ascent":strut.ascent,"height":strut.height})),
                                        line.text_start, line.text_length, line.text_x_offset,
                                        serde_json::to_string(&line.char_x).unwrap(),
                                        serde_json::Value::Array(line.visual_segments.iter().map(|seg| serde_json::json!({
                                            "s":seg.logical_start,"len":seg.length,"level":seg.level,"x":seg.x,"w":seg.width
                                        })).collect())
                                    )
                                }).collect();
                                parts.push(format!(
                                    r#"{{"node_id":{},"lines":[{}]}}"#,
                                    node.node_id,
                                    lines.join(",")
                                ));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        parts.len(),
                        parts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"lines needs selector"}"#.to_string(),
            },
            "height-dump" => {
                let limit = dbg_json_num(line, "limit").unwrap_or(40.0).max(1.0) as usize;
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    dbg_height_dump_json(&doc.root, limit)
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "inspect-mode" => {
                let on = dbg_json_str(line, "on")
                    .map(|v| !matches!(v.as_str(), "false" | "0"))
                    .or_else(|| dbg_json_num(line, "on").map(|v| v != 0.0))
                    .unwrap_or(true);
                self.set_inspector(on);
                format!(r#"{{"ok":true,"inspect_mode":{}}}"#, on)
            }
            "display-list-stats" => {
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    let view_h = self.content_h();
                    let band =
                        crate::renderer::retained_paint_band_for_doc(doc, self.width, view_h);
                    let paint_top = band.y;
                    let paint_bottom = band.bottom();
                    let list = build_display_list_viewport(
                        &doc.root,
                        self.width,
                        view_h,
                        doc.scroll_x,
                        doc.scroll_y,
                        paint_top,
                        paint_bottom,
                        0,
                        0,
                        &std::collections::HashSet::new(),
                        &doc.base_url,
                    );
                    display_list_stats_json(
                        &list,
                        Some((paint_top, paint_bottom)),
                        self.width,
                        crate::Document::scroll_height(&doc.root),
                    )
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "animated-images" => {
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    animated_images_json(doc, self.content_h())
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "image-states" => {
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    let limit = dbg_json_num(line, "limit").unwrap_or(80.0).max(1.0) as usize;
                    image_states_json(doc, limit)
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "animations" => {
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    animations_json(doc, self.content_h())
                } else {
                    r#"{"ok":false,"error":"no document"}"#.to_string()
                }
            }
            "paint-dump" => {
                let retained = dbg_json_bool(line, "retained").unwrap_or(false);
                let x = dbg_json_num(line, "x").unwrap_or(0.0);
                let y = dbg_json_num(line, "y").unwrap_or(0.0);
                let w = dbg_json_num(line, "w").unwrap_or(self.width);
                let h = dbg_json_num(line, "h").unwrap_or(self.content_h());
                let limit = dbg_json_num(line, "limit").unwrap_or(80.0).max(1.0) as usize;
                let qx2 = x + w.max(0.0);
                let qy2 = y + h.max(0.0);
                let mut out = Vec::new();
                let view_w = self.width;
                let view_h = self.content_h();
                if let Some((doc, renderer)) =
                    self.tabs[self.active].view.document_and_renderer_mut()
                {
                    let Some(list) = paint_dump_list(&doc, renderer, view_w, view_h, retained) else {
                        return r#"{"ok":false,"error":"no retained display list"}"#.into();
                    };
                    for cmd in &list.commands {
                        if out.len() >= limit {
                            break;
                        }
                        match cmd {
                            PaintCmd::FillRect {
                                rect,
                                color,
                                radius,
                                radius_y,
                            } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                    && color.a > 0
                                {
                                    out.push(format!(
                                        r##"{{"kind":"fill","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","radius":[{:.1},{:.1},{:.1},{:.1}],"radius_y":[{:.1},{:.1},{:.1},{:.1}]}}"##,
                                        rect.x, rect.y, rect.w, rect.h,
                                        color.r, color.g, color.b, color.a,
                                        radius[0], radius[1], radius[2], radius[3],
                                        radius_y[0], radius_y[1], radius_y[2], radius_y[3]
                                    ));
                                }
                            }
                            PaintCmd::Border {
                                rect,
                                widths,
                                colors,
                                styles,
                                ..
                            } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                    && widths.iter().any(|w| *w > 0.0)
                                {
                                    out.push(format!(
                                        r##"{{"kind":"border","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"widths":[{:.1},{:.1},{:.1},{:.1}],"colors":["#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}"],"styles":[{},{},{},{}]}}"##,
                                        rect.x, rect.y, rect.w, rect.h,
                                        widths[0], widths[1], widths[2], widths[3],
                                        colors[0].r, colors[0].g, colors[0].b, colors[0].a,
                                        colors[1].r, colors[1].g, colors[1].b, colors[1].a,
                                        colors[2].r, colors[2].g, colors[2].b, colors[2].a,
                                        colors[3].r, colors[3].g, colors[3].b, colors[3].a,
                                        styles[0], styles[1], styles[2], styles[3]
                                    ));
                                }
                            }
                            PaintCmd::Outline {
                                rect,
                                width,
                                color,
                                style,
                                offset,
                                ..
                            } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                    && *width > 0.0
                                    && color.a > 0
                                {
                                    out.push(format!(
                                        r##"{{"kind":"outline","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"width":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","style":{},"offset":{:.1}}}"##,
                                        rect.x, rect.y, rect.w, rect.h,
                                        width,
                                        color.r, color.g, color.b, color.a,
                                        style,
                                        offset
                                    ));
                                }
                            }
                            // The selected copy of a phased selection repeats its text.
                            PaintCmd::Text { selection: Some(selection), .. }
                                if selection.phase == crate::renderer::display_list::SelectionPhase::Selected => {}
                            PaintCmd::Text {
                                x: tx,
                                y: ty,
                                text,
                                font_family,
                                font_size,
                                font_weight,
                                decoration,
                                letter_spacing,
                                word_spacing,
                                color,
                                ..
                            } => {
                                if *tx <= qx2
                                    && *tx + 1200.0 >= x
                                    && *ty <= qy2
                                    && *ty + *font_size >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"text","x":{:.1},"y":{:.1},"font":{},"size":{:.1},"weight":{},"letter_spacing":{:.3},"word_spacing":{:.3},"underline":{},"overline":{},"strikethrough":{},"decoration":{},"color":[{},{},{},{}],"text":{}}}"#,
                                        tx,
                                        ty,
                                        dbg_json_escape(crate::types::CjkLocale::split_family(font_family).1),
                                        font_size,
                                        font_weight,
                                        letter_spacing,
                                        word_spacing,
                                        decoration.underline,
                                        decoration.overline,
                                        decoration.strikethrough,
                                        paint_dump_text_decoration(decoration),
                                        color.r, color.g, color.b, color.a,
                                        dbg_json_escape(&text.chars().take(120).collect::<String>())
                                    ));
                                }
                            }
                            PaintCmd::TextShadow {
                                x: tx,
                                y: ty,
                                text,
                                font_family,
                                font_size,
                                ..
                            } => {
                                if *tx <= qx2
                                    && *tx + 1200.0 >= x
                                    && *ty <= qy2
                                    && *ty + *font_size >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"text-shadow","x":{:.1},"y":{:.1},"font":{},"size":{:.1},"text":{}}}"#,
                                        tx,
                                        ty,
                                        dbg_json_escape(crate::types::CjkLocale::split_family(font_family).1),
                                        font_size,
                                        dbg_json_escape(&text.chars().take(120).collect::<String>())
                                    ));
                                }
                            }
                            PaintCmd::BorderImage { rect, .. } => {
                                if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                                    && let Some(json) = paint_dump_border_image_json(cmd) {
                                    out.push(json);
                                }
                            }
                            PaintCmd::Image { rect, data } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                {
                                    let stats = paint_dump_image_stats_json(data);
                                    out.push(format!(
                                        r#"{{"kind":"image","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},{}}}"#,
                                        rect.x, rect.y, rect.w, rect.h, stats
                                    ));
                                }
                            }
                            PaintCmd::BackgroundImage {
                                container,
                                clip,
                                draw_w,
                                draw_h,
                                pos_x,
                                pos_y,
                                ..
                            } => {
                                if clip.x <= qx2
                                    && clip.right() >= x
                                    && clip.y <= qy2
                                    && clip.bottom() >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"background-image","container":[{:.1},{:.1},{:.1},{:.1}],"clip":[{:.1},{:.1},{:.1},{:.1}],"draw_w":{:.1},"draw_h":{:.1},"pos_x":{:.1},"pos_y":{:.1}}}"#,
                                        container.x, container.y, container.w, container.h,
                                        clip.x, clip.y, clip.w, clip.h,
                                        draw_w, draw_h, pos_x, pos_y
                                    ));
                                }
                            }
                            PaintCmd::Gradient {
                                rect,
                                clip,
                                gradient_type,
                                angle,
                                stops,
                                ..
                            } => {
                                if clip.x <= qx2
                                    && clip.right() >= x
                                    && clip.y <= qy2
                                    && clip.bottom() >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"gradient","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"clip":[{:.1},{:.1},{:.1},{:.1}],"gradient_type":{},"angle":{:.1},"stops":{},"resolved_stops":{}}}"#,
                                        rect.x, rect.y, rect.w, rect.h,
                                        clip.x, clip.y, clip.w, clip.h,
                                        gradient_type, angle, stops.len(),
                                        format!("[{}]", stops.iter().map(|(color, position)|
                                            format!(r#"{{"rgba":[{},{},{},{}],"position":{}}}"#, color.r, color.g, color.b, color.a, position)
                                        ).collect::<Vec<_>>().join(","))
                                    ));
                                }
                            }
                            PaintCmd::BoxShadow {
                                rect,
                                color,
                                offset_x,
                                offset_y,
                                blur,
                                spread,
                                inset,
                                ..
                            } => {
                                let sx = rect.x + offset_x - spread - blur * 4.0;
                                let sy = rect.y + offset_y - spread - blur * 4.0;
                                let sw = rect.w + spread * 2.0 + blur * 8.0;
                                let sh = rect.h + spread * 2.0 + blur * 8.0;
                                if sx <= qx2 && sx + sw >= x && sy <= qy2 && sy + sh >= y {
                                    out.push(format!(
                                        r##"{{"kind":"box-shadow","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","offset_x":{:.1},"offset_y":{:.1},"blur":{:.1},"spread":{:.1},"inset":{}}}"##,
                                        rect.x, rect.y, rect.w, rect.h,
                                        color.r, color.g, color.b, color.a,
                                        offset_x, offset_y, blur, spread, inset
                                    ));
                                }
                            }
                            PaintCmd::BeginStackingContext { node_id, z_index } => {
                                out.push(format!(
                                    r#"{{"kind":"begin-stacking-context","node_id":{},"z_index":{}}}"#,
                                    node_id, z_index
                                ));
                            }
                            PaintCmd::EndStackingContext => {
                                out.push(r#"{"kind":"end-stacking-context"}"#.to_string());
                            }
                            PaintCmd::PushClip {
                                rect,
                                radius,
                                radius_y,
                            } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"push-clip","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"radius":[{:.1},{:.1},{:.1},{:.1}],"radius_y":[{:.1},{:.1},{:.1},{:.1}]}}"#,
                                        rect.x, rect.y, rect.w, rect.h,
                                        radius[0], radius[1], radius[2], radius[3],
                                        radius_y[0], radius_y[1], radius_y[2], radius_y[3]
                                    ));
                                }
                            }
                            PaintCmd::PushClipPath { points, even_odd } => {
                                out.push(format!(
                                    r#"{{"kind":"push-clip-path","points":{},"even_odd":{}}}"#,
                                    points.len(),
                                    even_odd
                                ));
                            }
                            PaintCmd::PushClipSvgPath {
                                path,
                                fill_rule,
                                origin,
                            } => {
                                out.push(format!(
                                    r#"{{"kind":"push-clip-svg-path","segments":{},"fill_rule":"{:?}","x":{:.1},"y":{:.1}}}"#,
                                    path.len(), fill_rule, origin.0, origin.1
                                ));
                            }
                            PaintCmd::PushTransform { node_id, transform } => {
                                out.push(format!(
                                    r#"{{"kind":"push-transform","node_id":{},"matrix":[{:.4},{:.4},{:.4},{:.4},{:.1},{:.1}]}}"#,
                                    node_id,
                                    transform[0], transform[1], transform[2], transform[3],
                                    transform[4], transform[5]
                                ));
                            }
                            PaintCmd::PopTransform => {
                                out.push(r#"{"kind":"pop-transform"}"#.to_string());
                            }
                            PaintCmd::PushOpacity { alpha } => {
                                out.push(format!(
                                    r#"{{"kind":"push-opacity","alpha":{:.3}}}"#,
                                    alpha
                                ));
                            }
                            PaintCmd::PushTextStroke { width, color, stroke_first } => {
                                out.push(format!(r#"{{"kind":"push-text-stroke","width":{},"color":[{},{},{},{}],"stroke_first":{}}}"#,
                                    width, color.r, color.g, color.b, color.a, stroke_first));
                            }
                            PaintCmd::PopTextStroke => {
                                out.push(r#"{"kind":"pop-text-stroke"}"#.to_string());
                            }
                            PaintCmd::PushGlyphPaint { paint } => {
                                out.push(serde_json::json!({"kind":"push-glyph-paint",
                                    "fill":paint.fill.map(|c|[c.r,c.g,c.b,c.a]),
                                    "fill_opacity":paint.fill_opacity,
                                    "stroke_layers":paint.strokes.as_ref().map(|s|s.len()),
                                    "stroke_opacity":paint.stroke_opacity,"paint_order":paint.order.to_css(),
                                    "pending_fill":paint.pending_fill,"pending_stroke":paint.pending_stroke,
                                    "text_visibility":paint.text_visibility.as_ref().map(|visibility|
                                        visibility.ranges.iter().map(|item|serde_json::json!({
                                            "start":item.range.start,"end":item.range.end,
                                            "allow_partial_cluster":item.allow_partial_cluster})).collect::<Vec<_>>())}).to_string());
                            }
                            PaintCmd::PopGlyphPaint => { out.push(r#"{"kind":"pop-glyph-paint"}"#.to_string()); }
                            PaintCmd::PopOpacity => {
                                out.push(r#"{"kind":"pop-opacity"}"#.to_string());
                            }
                            PaintCmd::PushFilter { filters } => {
                                out.push(format!(
                                    r#"{{"kind":"push-filter","filters":{}}}"#,
                                    filters.len()
                                ));
                            }
                            PaintCmd::PopFilter => {
                                out.push(r#"{"kind":"pop-filter"}"#.to_string());
                            }
                            PaintCmd::BackdropFilter { rect, filters, .. } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                {
                                    out.push(format!(
                                        r#"{{"kind":"backdrop-filter","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"filters":{}}}"#,
                                        rect.x, rect.y, rect.w, rect.h, filters.len()
                                    ));
                                }
                            }
                            PaintCmd::PushMask { rect, data, .. } => {
                                if rect.x <= qx2
                                    && rect.right() >= x
                                    && rect.y <= qy2
                                    && rect.bottom() >= y
                                {
                                    let (mw, mh) = data.dimensions();
                                    out.push(format!(
                                        r#"{{"kind":"push-mask","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"mask_w":{},"mask_h":{}}}"#,
                                        rect.x, rect.y, rect.w, rect.h, mw, mh
                                    ));
                                }
                            }
                            PaintCmd::PopMask => {
                                out.push(r#"{"kind":"pop-mask"}"#.to_string());
                            }
                            PaintCmd::PushBlendMode { mode } => {
                                out.push(format!(
                                    r#"{{"kind":"push-blend-mode","mode":{}}}"#,
                                    mode
                                ));
                            }
                            PaintCmd::PopBlendMode => {
                                out.push(r#"{"kind":"pop-blend-mode"}"#.to_string());
                            }
                            PaintCmd::PopClip => {
                                // Standalone pop clips are technically in the global display list,
                                // but in a filtered dump they hide the commands we are trying to
                                // inspect. Keep range dumps focused on drawable/entering commands.
                            }
                            _ => {}
                        }
                    }
                }
                format!(
                    r#"{{"ok":true,"retained":{},"count":{},"commands":[{}]}}"#,
                    retained,
                    out.len(),
                    out.join(",")
                )
            }
            "rule-search" => {
                let query = dbg_json_str(line, "query").unwrap_or_default();
                let limit = dbg_json_num(line, "limit").unwrap_or(20.0).max(1.0) as usize;
                let mut matches = Vec::new();
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    for rule in &doc.stylesheet.rules {
                        if matches.len() >= limit {
                            break;
                        }
                        if rule.original_selector.contains(&query) {
                            let decls: Vec<String> = rule
                                .declarations
                                .iter()
                                .filter(|(k, _)| !k.starts_with("--"))
                                .map(|(k, v)| {
                                    format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v))
                                })
                                .collect();
                            let selector_ast = format!("{:?}", rule.selectors);
                            let scope_selector = format!("{:?}", rule.scope_selector);
                            let scope_limit_selector = format!("{:?}", rule.scope_limit_selector);
                            let scopes = format!("{:?}", rule.scopes);
                            matches.push(format!(
                                r#"{{"selector":{},"selector_ast":{},"pseudo":"{:?}","specificity":{},"layer":{},"layer_rank":{},"media":{},"scope":{},"scope_limit":{},"scopes":{},"compiled":{},"compiled_important":{},"declarations":{{{}}}}}"#,
                                dbg_json_escape(&rule.original_selector),
                                dbg_json_escape(&selector_ast),
                                rule.pseudo_element,
                                rule.specificity,
                                dbg_json_escape(&rule.layer),
                                rule.layer_rank,
                            dbg_json_escape(&rule.media_condition.label()),
                                dbg_json_escape(&scope_selector),
                                dbg_json_escape(&scope_limit_selector),
                                dbg_json_escape(&scopes),
                                rule.compiled_decls.len(),
                                rule.compiled_important.len(),
                                decls.join(",")
                            ));
                        }
                    }
                }
                format!(
                    r#"{{"ok":true,"query":{},"count":{},"rules":[{}]}}"#,
                    dbg_json_escape(&query),
                    matches.len(),
                    matches.join(",")
                )
            }
            "style-debug" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let limit = dbg_json_num(line, "limit").unwrap_or(20.0).max(1.0) as usize;
                    let query = dbg_json_str(line, "query").unwrap_or_default();
                    let mut parts = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if parts.len() >= limit {
                                return;
                            }
                            if dbg_matches_query(doc, node, &sel) {
                                let id = node.attributes.get("id").map(|s| s.as_str());
                                let class_attr = node
                                    .attributes
                                    .get("class")
                                    .map(|s| s.as_str())
                                    .unwrap_or("");
                                let mut candidates = Vec::new();
                                doc.stylesheet.candidate_rules(
                                    &node.tag,
                                    id,
                                    class_attr.split_ascii_whitespace(),
                                    &mut candidates,
                                );
                                let candidate_selectors = candidates
                                    .iter()
                                    .take(24)
                                    .filter_map(|idx| doc.stylesheet.rules.get(*idx))
                                    .map(|rule| dbg_json_escape(&rule.original_selector))
                                    .collect::<Vec<_>>();
                                let filtered_candidates = if query.is_empty() {
                                    Vec::new()
                                } else {
                                    candidates
                                        .iter()
                                        .filter_map(|idx| doc.stylesheet.rules.get(*idx))
                                        .filter(|rule| rule.original_selector.contains(&query))
                                        .map(|rule| dbg_json_escape(&rule.original_selector))
                                        .collect::<Vec<_>>()
                                };
                                parts.push(format!(
                                    r#"{{"node_id":{},"tag":{},"id":{},"class":{},"candidate_count":{},"candidates":[{}],"filtered_candidates":[{}]}}"#,
                                    node.node_id,
                                    dbg_json_escape(&node.tag),
                                    dbg_json_escape(id.unwrap_or("")),
                                    dbg_json_escape(class_attr),
                                    candidates.len(),
                                    candidate_selectors.join(","),
                                    filtered_candidates.join(",")
                                ));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        parts.len(),
                        parts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"style-debug needs selector"}"#.to_string(),
            },
            "match-debug" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut parts = Vec::new();
                    let limit = dbg_json_num(line, "limit").unwrap_or(10.0).max(1.0) as usize;
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if parts.len() >= limit {
                                return;
                            }
                            if dbg_matches_query(doc, node, &sel) {
                                parts.push(dbg_match_report_json(doc, node));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        parts.len(),
                        parts.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"match-debug needs selector"}"#.to_string(),
            },
            "node-id-stats" => {
                let mut total = 0usize;
                let mut zero = 0usize;
                let mut ids = std::collections::HashMap::<u32, usize>::new();
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    Document::walk_all(&doc.root, &mut |node| {
                        total += 1;
                        if node.node_id == 0 {
                            zero += 1;
                        } else {
                            *ids.entry(node.node_id).or_insert(0) += 1;
                        }
                    });
                }
                let mut duplicates = ids
                    .into_iter()
                    .filter(|(_, count)| *count > 1)
                    .collect::<Vec<_>>();
                duplicates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                let dup_json = duplicates
                    .iter()
                    .take(20)
                    .map(|(id, count)| format!(r#"{{"id":{},"count":{}}}"#, id, count))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    r#"{{"ok":true,"total":{},"zero":{},"unique":{},"duplicate_ids":{},"duplicates":[{}]}}"#,
                    total,
                    zero,
                    total.saturating_sub(zero).saturating_sub(
                        duplicates
                            .iter()
                            .map(|(_, count)| count.saturating_sub(1))
                            .sum::<usize>()
                    ),
                    duplicates.len(),
                    dup_json
                )
            }
            "keyframes" => {
                let query = dbg_json_str(line, "query").unwrap_or_default();
                let limit = dbg_json_num(line, "limit").unwrap_or(20.0).max(1.0) as usize;
                let mut matches = Vec::new();
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    for (name, stops) in &doc.stylesheet.keyframes {
                        if matches.len() >= limit {
                            break;
                        }
                        if !query.is_empty() && !name.contains(&query) {
                            continue;
                        }
                        let stop_json: Vec<String> = stops
                            .iter()
                            .map(|stop| {
                                let props: Vec<String> = stop
                                    .properties
                                    .iter()
                                    .map(|(k, v)| {
                                        format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v))
                                    })
                                    .collect();
                                format!(
                                    r#"{{"offset":{:.6},"properties":{{{}}}}}"#,
                                    stop.offset,
                                    props.join(",")
                                )
                            })
                            .collect();
                        matches.push(format!(
                            r#"{{"name":{},"stops":[{}]}}"#,
                            dbg_json_escape(name),
                            stop_json.join(",")
                        ));
                    }
                } else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                }
                format!(
                    r#"{{"ok":true,"query":{},"count":{},"keyframes":[{}]}}"#,
                    dbg_json_escape(&query),
                    matches.len(),
                    matches.join(",")
                )
            }
            "rules" | "matched-rules" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let mut results = Vec::new();
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                let rules: Vec<String> = node.matched_rules.iter().map(|r| {
                                        let decls: Vec<String> = r.declarations.iter()
                                            .filter(|(k, _)| !k.starts_with("--"))
                                            .map(|(k, v)| format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v)))
                                            .collect();
                                        format!(r#"{{"selector":{},"specificity":{},"source":{},"layer":{},"layer_rank":{},"declarations":{{{}}}}}"#,
                                            dbg_json_escape(&r.selector), r.specificity,
                                            dbg_json_escape(&r.source),
                                            dbg_json_escape(&r.layer), r.layer_rank, decls.join(","))
                                    }).collect();
                                let id =
                                    node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
                                let cls = node
                                    .attributes
                                    .get("class")
                                    .map(|v| v.as_str())
                                    .unwrap_or("");
                                results.push(format!(
                                    r#"{{"tag":{},"id":{},"class":{},"rules":[{}]}}"#,
                                    dbg_json_escape(&node.tag),
                                    dbg_json_escape(id),
                                    dbg_json_escape(cls),
                                    rules.join(",")
                                ));
                            }
                        });
                    }
                    format!(
                        r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                        results.len(),
                        results.join(",")
                    )
                }
                None => r#"{"ok":false,"error":"rules needs selector"}"#.to_string(),
            },
            // ── Mutation ─────────────────────────────────────────────────────
            "setstyle" => {
                match (
                    dbg_json_str(line, "selector"),
                    dbg_json_str(line, "prop"),
                    dbg_json_str(line, "value"),
                ) {
                    (Some(sel), Some(prop), Some(val)) => {
                        let mut count = 0usize;
                        if let Some(doc) = self.tabs[self.active].view.document_mut().as_deref_mut()
                        {
                            let hits = dbg_query_ids(doc, &sel);
                            for id in hits {
                                doc.set_style_property(id, &prop, &val);
                                count += 1;
                            }
                        }
                        if count > 0 {
                            self.tabs[self.active].view.inspector_mutation_complete();
                        }
                        format!(r#"{{"ok":true,"modified":{}}}"#, count)
                    }
                    _ => {
                        r#"{"ok":false,"error":"setstyle needs selector, prop, value"}"#.to_string()
                    }
                }
            }
            "setattr" => {
                match (
                    dbg_json_str(line, "selector"),
                    dbg_json_str(line, "name"),
                    dbg_json_str(line, "value"),
                ) {
                    (Some(sel), Some(name), Some(val)) => {
                        let mut count = 0usize;
                        if let Some(doc) = self.tabs[self.active].view.document_mut().as_deref_mut()
                        {
                            let hits = dbg_query_ids(doc, &sel);
                            for id in hits {
                                doc.set_attribute(id, &name, &val);
                                count += 1;
                            }
                        }
                        if count > 0 {
                            self.tabs[self.active].view.inspector_mutation_complete();
                        }
                        format!(r#"{{"ok":true,"modified":{}}}"#, count)
                    }
                    _ => {
                        r#"{"ok":false,"error":"setattr needs selector, name, value"}"#.to_string()
                    }
                }
            }
            // ── Tree ─────────────────────────────────────────────────────────
            "tree" => {
                let sel = dbg_json_str(line, "selector");
                let mut buf = String::new();
                if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                    match sel.as_deref() {
                        Some(sel) => {
                            let hit_ids: std::collections::HashSet<u32> =
                                dbg_select_composed_with_pseudo(&doc.root, doc, sel)
                                    .into_iter()
                                    .map(|hit| hit.node_id)
                                    .collect();
                            dbg_walk_composed(&doc.root, &mut |node| {
                                if hit_ids.contains(&node.node_id) {
                                    dbg_dump_box(0, node, &mut buf);
                                }
                            });
                        }
                        None => dbg_dump_box(0, &doc.root, &mut buf),
                    }
                }
                format!(r#"{{"ok":true,"tree":{}}}"#, dbg_json_escape(&buf))
            }
            // ── Highlight ────────────────────────────────────────────────────
            "highlight" => match dbg_json_str(line, "selector") {
                Some(sel) => {
                    let path =
                        dbg_json_str(line, "out").unwrap_or_else(|| "highlight.png".to_string());
                    let scale = dbg_json_num(line, "scale")
                        .map(|v| v.clamp(0.25, 4.0) as f32)
                        .unwrap_or(1.0);
                    let view_w = self.width;
                    let view_h = self.content_h();
                    let phys_w = ((view_w as f32) * scale).ceil() as u32;
                    let ch = ((view_h as f32) * scale).ceil() as u32;
                    let Some(mut pm) = tiny_skia::Pixmap::new(phys_w.max(1), ch.max(1)) else {
                        return r#"{"ok":false,"error":"pixmap alloc failed"}"#.to_string();
                    };
                    pm.fill(tiny_skia::Color::WHITE);
                    let mut count = 0usize;
                    self.tabs[self.active].view.resize(view_w, view_h);
                    self.tabs[self.active].view.paint_into(&mut pm, 0, 0, scale);
                    if let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                        Document::walk_all(&doc.root, &mut |node| {
                            if dbg_matches_query(doc, node, &sel) {
                                crate::draw_inspect_overlay(node, &mut pm, 0.0, 0.0, scale);
                                count += 1;
                            }
                        });
                    }
                    match pm.save_png(&path) {
                        Ok(_) => format!(
                            r#"{{"ok":true,"path":{},"highlighted":{}}}"#,
                            dbg_json_escape(&path),
                            count
                        ),
                        Err(e) => format!(
                            r#"{{"ok":false,"error":{}}}"#,
                            dbg_json_escape(&e.to_string())
                        ),
                    }
                }
                None => r#"{"ok":false,"error":"highlight needs selector"}"#.to_string(),
            },
            // ── Misc ─────────────────────────────────────────────────────────
            "perf" => {
                let url = self.tabs[self.active].url.clone();
                let loading = self.tabs[self.active].loading;
                format!(
                    r#"{{"ok":true,"active_tab":{},"loading":{},"tabs":{}}}"#,
                    dbg_json_escape(&url),
                    loading,
                    self.tabs.len()
                )
            }
            "resource-states" => {
                let progress = self.tabs[self.active].view.native_progress_debug_snapshot();
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                format!(
                    r#"{{"ok":true,"loading":{},"layout_preparing":{},"pending_css":{},"pending_images":{},"images_in_flight":{},"css_rules":{},"linked_stylesheets":{},"loaded_stylesheet_slots":{},"doc_height":{:.0},"native_progress":{{"candidates":{},"scheduled":{},"samples":{}}}}}"#,
                    self.tabs[self.active].loading,
                    self.tabs[self.active].view.geometry_preparation_pending(),
                    doc.pending_stylesheets.is_some(),
                    doc.pending_images.is_some(),
                    doc.images_in_flight
                        .load(std::sync::atomic::Ordering::SeqCst),
                    doc.stylesheet.rules.len(),
                    doc.linked_stylesheets.len(),
                    doc.loaded_stylesheet_slots.len(),
                    crate::Document::scroll_height(&doc.root),
                    progress.candidates,
                    progress.scheduled,
                    serde_json::json!(progress.samples),
                )
            }
            "font-info" => {
                let Some((document, renderer)) = self.tabs[self.active].view.document_and_renderer_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.into();
                };
                dbg_font_info(&document, &mut renderer.font_system,
                    &dbg_json_str(line, "selector").unwrap_or_default())
            }
            "font-faces" => {
                let Some((mut document, renderer)) =
                    self.tabs[self.active].view.document_and_renderer_mut()
                else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let doc = &mut *document;
                let faces: Vec<_> = doc
                    .stylesheet
                    .font_faces
                    .iter()
                    .map(|face| {
                        let family = face.family.trim().trim_matches(['\'', '"']);
                        let query = fontdb::Query {
                            families: &[fontdb::Family::Name(family)],
                            weight: fontdb::Weight::NORMAL,
                            stretch: fontdb::Stretch::Normal,
                            style: fontdb::Style::Normal,
                        };
                        format!(
                            r#"{{"family":{},"src":{},"available":{}}}"#,
                            dbg_json_escape(family),
                            dbg_json_escape(&face.src),
                            renderer.font_system.db().query(&query).is_some(),
                        )
                    })
                    .collect();
                format!(
                    r#"{{"ok":true,"count":{},"faces":[{}]}}"#,
                    faces.len(),
                    faces.join(",")
                )
            }
            "stylesheet-slots" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let mut slots = Vec::new();
                for (idx, sheet) in doc.document_stylesheets.iter().enumerate() {
                    match sheet {
                        crate::types::DocumentStylesheet::Inline { css, .. } => {
                            slots.push(format!(
                                r#"{{"idx":{},"kind":"inline","css_len":{},"loaded_rules":null}}"#,
                                idx,
                                css.len()
                            ));
                        }
                        crate::types::DocumentStylesheet::Linked { href, media } => {
                            let abs = crate::html::resolve_url(href, &doc.base_url);
                            let slot_rules = doc
                                .loaded_stylesheet_slots
                                .get(&idx)
                                .map(|sheet| sheet.rules.len());
                            let href_rules = doc
                                .loaded_linked_stylesheets
                                .get(&abs)
                                .map(|sheet| sheet.rules.len());
                            slots.push(format!(
                                r#"{{"idx":{},"kind":"linked","href":{},"resolved":{},"media":{},"slot_rules":{},"href_rules":{}}}"#,
                                idx,
                                dbg_json_escape(href),
                                dbg_json_escape(&abs),
                                dbg_json_escape(media),
                                slot_rules
                                    .map(|n| n.to_string())
                                    .unwrap_or_else(|| "null".to_string()),
                                href_rules
                                    .map(|n| n.to_string())
                                    .unwrap_or_else(|| "null".to_string()),
                            ));
                        }
                    }
                }
                format!(
                    r#"{{"ok":true,"base_url":{},"document_stylesheets":{},"linked_stylesheets":{},"loaded_slots":{},"loaded_hrefs":{},"slots":[{}]}}"#,
                    dbg_json_escape(&doc.base_url),
                    doc.document_stylesheets.len(),
                    doc.linked_stylesheets.len(),
                    doc.loaded_stylesheet_slots.len(),
                    doc.loaded_linked_stylesheets.len(),
                    slots.join(",")
                )
            }
            "resolve-css" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let value = dbg_json_str(line, "value").unwrap_or_default();
                let resolved =
                    crate::css::resolve_var_references(&value, &doc.stylesheet.variables);
                format!(
                    r#"{{"ok":true,"value":{},"resolved":{},"variables":{}}}"#,
                    dbg_json_escape(&value),
                    dbg_json_escape(&resolved),
                    doc.stylesheet.variables.len()
                )
            }
            "stylesheet-vars" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let query = dbg_json_str(line, "query").unwrap_or_default();
                let limit = dbg_json_num(line, "limit").unwrap_or(40.0).max(1.0) as usize;
                let mut vars = doc
                    .stylesheet
                    .variables
                    .iter()
                    .filter(|(name, value)| {
                        query.is_empty() || name.contains(&query) || value.contains(&query)
                    })
                    .collect::<Vec<_>>();
                vars.sort_by(|(a, _), (b, _)| a.cmp(b));
                let matched_count = vars.len();
                let entries = vars
                    .into_iter()
                    .take(limit)
                    .map(|(name, value)| {
                        format!(
                            r#"{{"name":{},"value":{}}}"#,
                            dbg_json_escape(name),
                            dbg_json_escape(value)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    r#"{{"ok":true,"query":{},"variables":{},"count":{},"entries":[{}]}}"#,
                    dbg_json_escape(&query),
                    doc.stylesheet.variables.len(),
                    matched_count,
                    entries
                )
            }
            "shadow-styles" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                fn walk_shadow_styles(
                    node: &crate::WebCore,
                    doc: &crate::Document,
                    out: &mut Vec<String>,
                ) {
                    if let Some(sr) = node.shadow_root.as_ref() {
                        let mut sheets = Vec::new();
                        for (idx, sheet) in sr.document_stylesheets.iter().enumerate() {
                            match sheet {
                                crate::types::DocumentStylesheet::Inline { css, .. } => {
                                    sheets.push(format!(
                                        r#"{{"idx":{},"kind":"inline","css_len":{}}}"#,
                                        idx,
                                        css.len()
                                    ));
                                }
                                crate::types::DocumentStylesheet::Linked { href, media } => {
                                    let abs = crate::html::resolve_url(href, &doc.base_url);
                                    let rules = doc
                                        .loaded_linked_stylesheets
                                        .get(&abs)
                                        .or_else(|| doc.loaded_linked_stylesheets.get(href))
                                        .map(|sheet| sheet.rules.len());
                                    sheets.push(format!(
                                        r#"{{"idx":{},"kind":"linked","href":{},"resolved":{},"media":{},"loaded_rules":{}}}"#,
                                        idx,
                                        dbg_json_escape(href),
                                        dbg_json_escape(&abs),
                                        dbg_json_escape(media),
                                        rules
                                            .map(|n| n.to_string())
                                            .unwrap_or_else(|| "null".to_string())
                                    ));
                                }
                            }
                        }
                        out.push(format!(
                            r#"{{"host_tag":{},"host_id":{},"host_class":{},"host_node_id":{},"shadow_node_id":{},"rules":{},"sheets":[{}]}}"#,
                            dbg_json_escape(&node.tag),
                            dbg_json_escape(node.attributes.get("id").map(String::as_str).unwrap_or("")),
                            dbg_json_escape(node.attributes.get("class").map(String::as_str).unwrap_or("")),
                            node.node_id,
                            sr.node_id,
                            sr.stylesheet.rules.len(),
                            sheets.join(",")
                        ));
                        for child in &sr.children {
                            walk_shadow_styles(child, doc, out);
                        }
                    }
                    for child in &node.children {
                        walk_shadow_styles(child, doc, out);
                    }
                }
                let mut roots = Vec::new();
                walk_shadow_styles(&doc.root, doc, &mut roots);
                format!(
                    r#"{{"ok":true,"count":{},"roots":[{}]}}"#,
                    roots.len(),
                    roots.join(",")
                )
            }
            "memory-stats" => {
                let stats = self.tabs[self.active].view.memory_stats();
                let process = process_memory_stats();
                format!(
                    r#"{{"ok":true,"process_rss_bytes":{},"process_vsz_bytes":{},"history_cache_entries":{},"history_cache_bytes":{},"viewport_surface_bytes":{},"renderer_cached_content_surface_bytes":{},"renderer_cached_surface_bytes":{},"tile_surface_bytes":{},"tile_count":{},"display_list_commands":{},"display_list_estimated_bytes":{},"display_list_inline_bytes":{},"display_list_heap_bytes":{},"display_list_text_bytes":{},"display_list_image_bytes":{},"display_list_vector_bytes":{},"raw_resource_cache_entries":{},"raw_resource_cache_bytes":{},"parsed_css_cache_entries":{},"parsed_css_cache_bytes":{},"decoded_image_cache_entries":{},"decoded_image_cache_bytes":{},"dom_nodes":{},"image_nodes":{},"unique_styles":{},"dom_estimated_bytes":{},"layout_estimated_bytes":{},"style_estimated_bytes":{},"line_cache_estimated_bytes":{},"matched_rules_estimated_bytes":{},"stylesheet_estimated_bytes":{},"decoded_dom_image_bytes":{}}}"#,
                    process.map(|p| p.rss_bytes).unwrap_or(0),
                    process.map(|p| p.vsz_bytes).unwrap_or(0),
                    stats.history_cache_entries,
                    stats.history_cache_bytes,
                    stats.viewport_surface_bytes,
                    stats.renderer_cached_content_surface_bytes,
                    stats.renderer_cached_surface_bytes,
                    stats.tile_surface_bytes,
                    stats.tile_count,
                    stats.display_list_commands,
                    stats.display_list_estimated_bytes,
                    stats.display_list_inline_bytes,
                    stats.display_list_heap_bytes,
                    stats.display_list_text_bytes,
                    stats.display_list_image_bytes,
                    stats.display_list_vector_bytes,
                    stats.raw_resource_cache_entries,
                    stats.raw_resource_cache_bytes,
                    stats.parsed_css_cache_entries,
                    stats.parsed_css_cache_bytes,
                    stats.decoded_image_cache_entries,
                    stats.decoded_image_cache_bytes,
                    stats.dom_nodes,
                    stats.image_nodes,
                    stats.unique_styles,
                    stats.dom_estimated_bytes,
                    stats.layout_estimated_bytes,
                    stats.style_estimated_bytes,
                    stats.line_cache_estimated_bytes,
                    stats.matched_rules_estimated_bytes,
                    stats.stylesheet_estimated_bytes,
                    stats.decoded_dom_image_bytes,
                )
            }
            "deep" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let nodes = crate::dom::query_selector_all(&doc.root, &selector);
                let mut items: Vec<String> = Vec::new();
                for node in nodes {
                    let cr = node.layout.content_rect;
                    let pr = node.layout.padding_rect;
                    let mr = node.layout.margin_rect;
                    let cls = node.attributes.get("class").cloned().unwrap_or_default();
                    let id = node.attributes.get("id").cloned().unwrap_or_default();
                    let children: Vec<String> = node.children.iter()
                        .filter(|c| c.tag != "#text" || !c.text.trim().is_empty())
                        .map(|c| {
                            let cc = c.layout.content_rect;
                            format!(r#"{{"tag":"{}","id":"{}","class":"{}","display":"{:?}","c":[{:.0},{:.0},{:.0},{:.0}]}}"#,
                                c.tag, c.attributes.get("id").unwrap_or(&String::new()),
                                c.attributes.get("class").unwrap_or(&String::new()),
                                c.style.box_.display, cc.x, cc.y, cc.w, cc.h)
                        }).collect();
                    items.push(format!(
                        r#"{{"tag":"{}","id":"{}","class":"{}","content":[{:.0},{:.0},{:.0},{:.0}],"padding":[{:.0},{:.0},{:.0},{:.0}],"margin":[{:.0},{:.0},{:.0},{:.0}],"display":"{:?}","children":[{}],"image_w":{},"image_h":{}}}"#,
                        node.tag, id, cls,
                        cr.x, cr.y, cr.w, cr.h,
                        pr.x, pr.y, pr.w, pr.h,
                        mr.x, mr.y, mr.w, mr.h,
                        node.style.box_.display,
                        children.join(","),
                        node.image_width, node.image_height
                    ));
                }
                format!(
                    r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                    items.len(),
                    items.join(",")
                )
            }
            "intrinsic" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let nodes = crate::dom::query_selector_all(&doc.root, &selector);
                let engine = crate::layout::LayoutEngine::new();
                let root_font_px = doc.root.style.font_size_px(16.0, 16.0);
                let mut items = Vec::new();
                for node in nodes {
                    let font_px = node.style.font_size_px(root_font_px, root_font_px);
                    let min_content =
                        engine.min_content_width_of_content(node, font_px, root_font_px);
                    let max_content =
                        engine.max_content_width_of_content(node, font_px, root_font_px);
                    let fit_content = engine.intrinsic_width(
                        &crate::types::CssLength::FitContent,
                        node,
                        node.layout.content_rect.w,
                        font_px,
                        root_font_px,
                        node.layout.content_rect.w,
                    );
                    items.push(format!(
                        r#"{{"tag":"{}","id":"{}","class":"{}","display":"{:?}","position":"{:?}","content_w":{:.1},"min_content":{:.1},"max_content":{:.1},"fit_content":{:.1}}}"#,
                        node.tag,
                        node.attributes.get("id").map(String::as_str).unwrap_or(""),
                        node.attributes.get("class").map(String::as_str).unwrap_or(""),
                        node.style.box_.display,
                        node.style.box_.position,
                        node.layout.content_rect.w,
                        min_content,
                        max_content,
                        fit_content
                    ));
                }
                format!(
                    r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                    items.len(),
                    items.join(",")
                )
            }
            "css" => {
                let Some((mut doc, renderer)) =
                    self.tabs[self.active].view.document_and_renderer_mut()
                else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                doc.update_computed_style(renderer.layout_engine());
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let props_str = dbg_json_str(line, "props").unwrap_or_default();
                let props: Vec<_> = props_str
                    .split(',')
                    .map(str::trim)
                    .filter(|prop| !prop.is_empty())
                    .collect();
                let nodes = dbg_select_composed_with_pseudo(&doc.root, &doc, &selector);
                let mut items: Vec<String> = Vec::new();
                for node in nodes {
                    let values = doc.computed_style_properties_current(node.node_id, &props);
                    let mut kv: Vec<String> = Vec::new();
                    kv.push(format!(r#""tag":{}"#, dbg_json_escape(&node.tag)));
                    kv.push(format!(
                        r#""id":{}"#,
                        dbg_json_escape(node.attributes.get("id").map_or("", String::as_str))
                    ));
                    kv.push(format!(
                        r#""class":{}"#,
                        dbg_json_escape(node.attributes.get("class").map_or("", String::as_str))
                    ));
                    for (&prop, resolved) in props.iter().zip(values) {
                        let val = match prop {
                            "content-rect" => {
                                let r = node.layout.content_rect;
                                format!("{:.1},{:.1} {:.1}x{:.1}", r.x, r.y, r.w, r.h)
                            }
                            "padding-rect" => {
                                let r = node.layout.padding_rect;
                                format!("{:.1},{:.1} {:.1}x{:.1}", r.x, r.y, r.w, r.h)
                            }
                            "margin-rect" => {
                                let r = node.layout.margin_rect;
                                format!("{:.1},{:.1} {:.1}x{:.1}", r.x, r.y, r.w, r.h)
                            }
                            "border-rect" => {
                                let r = node.layout.border_rect;
                                format!("{:.1},{:.1} {:.1}x{:.1}", r.x, r.y, r.w, r.h)
                            }
                            "line-count" => format!("{}", node.layout.line_cache.len()),
                            // The raw url() from the cascade, and whether the
                            // bytes for it ever arrived — the two halves of a
                            // background image, separately observable.
                            "background-image-url" => node.style.background.background_image_url.clone(),
                            "background-loaded" => format!("{}", node.has_background_image(None)),
                            "background-px" => {
                                format!("{}x{}", node.bg_image_width, node.bg_image_height)
                            }
                            "svg-path" => node
                                .svg_tree_path
                                .as_ref()
                                .map(|path| {
                                    path.iter()
                                        .map(|part| part.to_string())
                                        .collect::<Vec<_>>()
                                        .join(".")
                                })
                                .unwrap_or_default(),
                            "svg-fill-stored" => node
                                .style
                                .svg_fill
                                .map(|c| format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a))
                                .unwrap_or_else(|| "none".to_string()),
                            "svg-stroke-stored" => node
                                .style
                                .svg_stroke
                                .map(|c| format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a))
                                .unwrap_or_else(|| "none".to_string()),
                            "svg-paint-flags" => {
                                format!("{}", node.style.rare().specified_svg_paint_props)
                            }
                            "matched-rule-count" => format!("{}", node.matched_rules.len()),
                            _ => resolved,
                        };
                        kv.push(format!(
                            "{}:{}",
                            dbg_json_escape(prop),
                            dbg_json_escape(&val)
                        ));
                    }
                    items.push(format!("{{{}}}", kv.join(",")));
                }
                format!(
                    r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                    items.len(),
                    items.join(",")
                )
            }
            "bench" => {
                let n = dbg_json_num(line, "n").unwrap_or(1.0) as u32;
                let n = n.max(1).min(100);
                if self.tabs[self.active].view.document().is_none() {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                }
                let mut layout_times = Vec::new();
                for _ in 0..n {
                    let t = std::time::Instant::now();
                    self.tabs[self.active].view.relayout();
                    layout_times.push(t.elapsed().as_micros() as f64 / 1000.0);
                }
                let avg = layout_times.iter().sum::<f64>() / layout_times.len() as f64;
                format!(
                    r#"{{"ok":true,"iterations":{},"layout_avg_ms":{:.1}}}"#,
                    n, avg
                )
            }
            // ── DOM mutation commands ─────────────────────────────────────
            "set-text" => {
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let text = dbg_json_str(line, "text").unwrap_or_default();
                if let Some(node) = doc.query_selector(&selector) {
                    doc.set_text_content(node, &text);
                }
                drop(document);
                self.relayout_active();
                r#"{"ok":true}"#.to_string()
            }
            "add-class" => {
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let cls = dbg_json_str(line, "class").unwrap_or_default();
                if let Some(node) = doc.query_selector(&selector) {
                    doc.class_list_add(node, &cls);
                }
                drop(document);
                self.relayout_active();
                r#"{"ok":true}"#.to_string()
            }
            "remove-class" => {
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let cls = dbg_json_str(line, "class").unwrap_or_default();
                if let Some(node) = doc.query_selector(&selector) {
                    doc.class_list_remove(node, &cls);
                }
                drop(document);
                self.relayout_active();
                r#"{"ok":true}"#.to_string()
            }
            "toggle-class" => {
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let cls = dbg_json_str(line, "class").unwrap_or_default();
                if let Some(node) = doc.query_selector(&selector) {
                    doc.class_list_toggle(node, &cls);
                }
                drop(document);
                self.relayout_active();
                r#"{"ok":true}"#.to_string()
            }
            // ── Event listeners query ────────────────────────────────────────
            "event-listeners" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                // There is one listener system now — the WHATWG one.
                let has_listeners = !doc.event_targets.is_empty();
                format!(r#"{{"ok":true,"listeners":{}}}"#, has_listeners)
            }
            // ── Force element state ──────────────────────────────────────────
            "force-state" => {
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let state = dbg_json_str(line, "state").unwrap_or_default();
                if let Some(node) = crate::dom::query_selector(&doc.root, &selector) {
                    let nid = node.node_id;
                    match state.as_str() {
                        "hover" => {
                            doc.hovered_box = nid;
                            doc.hover_changed = true;
                        }
                        "focus" => {
                            doc.focused_box = nid;
                        }
                        "active" => {
                            doc.active_box = nid;
                        }
                        _ => {}
                    }
                }
                doc.style_dirty = true;
                drop(document);
                self.relayout_active();
                r#"{"ok":true}"#.to_string()
            }
            // ── Search DOM by text content ───────────────────────────────────
            "search" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let query = dbg_json_str(line, "query")
                    .unwrap_or_default()
                    .to_lowercase();
                let mut results: Vec<String> = Vec::new();
                fn search_walk(
                    doc: &crate::Document,
                    node: &crate::WebCore,
                    q: &str,
                    results: &mut Vec<String>,
                ) {
                    if node.tag == "#text" && node.text.to_lowercase().contains(q) {
                        // ⛔ Ask the DOM. This read `node.parent`, a render-tree
                        // field the mutation APIs never maintained, so every
                        // script-created node reported `parent_id: 0`.
                        let pid = doc.parent_node(node.node_id);
                        results.push(format!(
                            r#"{{"node_id":{},"parent_id":{},"text":{}}}"#,
                            node.node_id,
                            pid,
                            dbg_json_escape(
                                &node.text.trim().chars().take(100).collect::<String>()
                            )
                        ));
                    }
                    for child in &node.children {
                        search_walk(doc, child, q, results);
                    }
                }
                search_walk(doc, &doc.root, &query, &mut results);
                format!(
                    r#"{{"ok":true,"count":{},"results":[{}]}}"#,
                    results.len(),
                    results.join(",")
                )
            }
            // ── Box model (Chrome-style) ─────────────────────────────────────
            "box-model" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                if let Some(node) = crate::dom::query_selector(&doc.root, &selector) {
                    let l = &node.layout;
                    format!(
                        concat!(
                            r#"{{"ok":true,"tag":"{}","margin":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""border":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""padding":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""content":{{"width":{:.1},"height":{:.1}}}}}"#
                        ),
                        node.tag,
                        l.resolved_margin_top,
                        l.resolved_margin_right,
                        l.resolved_margin_bottom,
                        l.resolved_margin_left,
                        l.resolved_border_top,
                        l.resolved_border_right,
                        l.resolved_border_bottom,
                        l.resolved_border_left,
                        l.resolved_pad_top,
                        l.resolved_pad_right,
                        l.resolved_pad_bottom,
                        l.resolved_pad_left,
                        l.content_rect.w,
                        l.content_rect.h,
                    )
                } else {
                    format!(
                        r#"{{"ok":false,"error":"no match: {}"}}"#,
                        dbg_json_escape(&selector)
                    )
                }
            }
            // ── Network log ──────────────────────────────────────────────────
            "network" => {
                // Return basic info about loaded resources
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let css_count = doc.linked_stylesheets.len();
                let mut img_count = 0u32;
                crate::Document::walk_all(&doc.root, &mut |b| {
                    if b.image_data.is_some() {
                        img_count += 1;
                    }
                });
                format!(
                    r#"{{"ok":true,"stylesheets":{},"images_loaded":{}}}"#,
                    css_count, img_count
                )
            }
            // ── HTML media element control/state ────────────────────────────
            "media" => {
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let action = dbg_json_str(line, "action").unwrap_or_else(|| "state".to_string());
                let mut document = self.tabs[self.active].view.document_mut();
                let Some(doc) = document.as_deref_mut() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let Some(id) = doc.query_selector(&selector) else {
                    return format!(
                        r#"{{"ok":false,"error":"no match: {}"}}"#,
                        dbg_json_escape(&selector)
                    );
                };
                if !doc.is_media_element(id) {
                    return format!(
                        r#"{{"ok":false,"error":"not media: {}"}}"#,
                        dbg_json_escape(&selector)
                    );
                }
                let changed = match action.as_str() {
                    "play" => doc.media_play(id),
                    "pause" => doc.media_pause(id),
                    "toggle" => doc.media_toggle_playback(id),
                    "load" => doc.media_load(id),
                    "seek" => dbg_json_num(line, "time")
                        .map(|time| doc.media_set_current_time(id, time))
                        .unwrap_or(false),
                    "volume" => dbg_json_num(line, "value")
                        .map(|volume| doc.media_set_volume(id, volume))
                        .unwrap_or(false),
                    "muted" => dbg_json_bool(line, "value")
                        .map(|muted| doc.media_set_muted(id, muted))
                        .unwrap_or(false),
                    "rate" => dbg_json_num(line, "value")
                        .map(|rate| doc.media_set_playback_rate(id, rate))
                        .unwrap_or(false),
                    "state" => true,
                    _ => false,
                };
                let src = doc.media_current_src(id).unwrap_or_default();
                let current_time = doc.media_current_time(id).unwrap_or(0.0);
                let duration = doc
                    .media_duration(id)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string());
                let ready = doc.media_ready_state(id).unwrap_or(0);
                let network = doc.media_network_state(id).unwrap_or(0);
                let paused = doc.media_paused(id).unwrap_or(true);
                let ended = doc.media_ended(id).unwrap_or(false);
                let volume = doc.media_volume(id).unwrap_or(1.0);
                let muted = doc.media_muted(id).unwrap_or(false);
                let tracks = doc.media_text_tracks(id).unwrap_or_default();
                let paint_frame = doc.find_webcore(id).map(|node| serde_json::json!({
                    "hasPixels": node.image_data.is_some(),
                    "pixelWidth": node.image_data_width,
                    "pixelHeight": node.image_data_height,
                    "presentationWidth": node.image_width,
                    "presentationHeight": node.image_height,
                    "externalOverlay": node.external_video_overlay,
                })).unwrap_or(serde_json::Value::Null);
                let pending_video_frames = doc.media_states.get(&id)
                    .map_or(0, |state| state.pending_video_frames.len());
                let startup = doc.media_states.get(&id)
                    .and_then(|state| state.startup_presentation.as_ref())
                    .map(|startup| serde_json::json!({
                        "pending": startup.pending,
                        "hasPreview": startup.preview.is_some(),
                        "previewMatchesSelected": startup.preview.as_ref().is_some_and(|(_, preview)|
                            doc.find_webcore(id).and_then(|node| node.image_data.as_ref())
                                .is_some_and(|selected| std::sync::Arc::ptr_eq(preview, selected))),
                    })).unwrap_or(serde_json::Value::Null);
                let tracks_json = tracks
                    .iter()
                    .map(|track| {
                        format!(
                            r#"{{"kind":{},"label":{},"language":{},"src":{},"default":{}}}"#,
                            dbg_json_escape(&track.kind),
                            dbg_json_escape(&track.label),
                            dbg_json_escape(&track.language),
                            dbg_json_escape(&track.src),
                            track.default
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                if changed && action != "state" {
                    drop(document);
                    self.tabs[self.active].view.relayout();
                }
                format!(
                    r#"{{"ok":true,"changed":{},"node_id":{},"src":{},"currentTime":{:.3},"duration":{},"readyState":{},"networkState":{},"paused":{},"ended":{},"volume":{:.3},"muted":{},"textTracks":[{}],"paintFrame":{},"pendingVideoFrames":{},"startupPresentation":{}}}"#,
                    changed,
                    id,
                    dbg_json_escape(&src),
                    current_time,
                    duration,
                    ready,
                    network,
                    paused,
                    ended,
                    volume,
                    muted,
                    tracks_json,
                    paint_frame,
                    pending_video_frames,
                    startup
                )
            }
            // ── HTML output ────────────────────────────────────────────────
            "dom-html" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                if let Some(node) = crate::dom::query_selector(&doc.root, &selector) {
                    let html = {
                        let mut s = String::new();
                        crate::html::serializer::serialize_box(node, &mut s);
                        s
                    };
                    format!(r#"{{"ok":true,"html":{}}}"#, dbg_json_escape(&html))
                } else {
                    format!(r#"{{"ok":false,"error":"no match"}}"#)
                }
            }
            // ── Viewport info ────────────────────────────────────────────────
            "viewport" => {
                let scroll_x = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.document())
                    .map(|d| d.scroll_x)
                    .unwrap_or(0.0);
                let scroll_y = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.document())
                    .map(|d| d.scroll_y)
                    .unwrap_or(0.0);
                let doc_h = self
                    .tabs
                    .get(self.active)
                    .and_then(|t| t.view.document())
                    .map(|d| Document::scroll_height(&d.root))
                    .unwrap_or(0.0);
                format!(
                    r#"{{"ok":true,"width":{:.0},"height":{:.0},"scroll_x":{:.1},"scroll_y":{:.1},"doc_height":{:.0},"scale":{:.1},"device_scale":{}}}"#,
                    self.width,
                    self.content_h(),
                    scroll_x,
                    scroll_y,
                    doc_h,
                    self.tabs[self.active].view.zoom(),
                    self.platform
                        .as_ref()
                        .map(|p| p.scale_factor())
                        .unwrap_or(1.0)
                )
            }
            // ── Accessibility tree ───────────────────────────────────────────
            "accessibility" | "a11y" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                fn a11y_walk(node: &crate::WebCore, depth: usize, out: &mut String) {
                    let role = match node.tag.as_str() {
                        "a" => "link",
                        "button" | "input" => "button",
                        "img" => "image",
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
                        "nav" => "navigation",
                        "main" => "main",
                        "header" => "banner",
                        "footer" => "contentinfo",
                        "ul" | "ol" => "list",
                        "li" => "listitem",
                        "table" => "table",
                        "tr" => "row",
                        "td" | "th" => "cell",
                        "form" => "form",
                        "section" => "region",
                        "article" => "article",
                        "aside" => "complementary",
                        "#text" => {
                            if !node.text.trim().is_empty() {
                                "text"
                            } else {
                                return;
                            }
                        }
                        _ => {
                            let aria = node
                                .attributes
                                .get("role")
                                .map(|s| s.as_str())
                                .unwrap_or("");
                            if !aria.is_empty() { aria } else { "" }
                        }
                    };
                    if !role.is_empty() {
                        let indent = "  ".repeat(depth);
                        let label = node
                            .attributes
                            .get("aria-label")
                            .or(node.attributes.get("alt"))
                            .or(node.attributes.get("title"))
                            .cloned()
                            .unwrap_or_else(|| {
                                if node.tag == "#text" {
                                    node.text.trim().chars().take(50).collect()
                                } else {
                                    String::new()
                                }
                            });
                        out.push_str(&format!("{}{}: {}\n", indent, role, label));
                    }
                    for child in &node.children {
                        a11y_walk(child, depth + if !role.is_empty() { 1 } else { 0 }, out);
                    }
                }
                let mut tree = String::new();
                a11y_walk(&doc.root, 0, &mut tree);
                format!(r#"{{"ok":true,"tree":{}}}"#, dbg_json_escape(&tree))
            }
            // ── Measure distance between elements ────────────────────────────
            "measure" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let from = dbg_json_str(line, "from").unwrap_or_default();
                let to = dbg_json_str(line, "to").unwrap_or_default();
                let a = crate::dom::query_selector(&doc.root, &from).map(|n| n.layout.border_rect);
                let b = crate::dom::query_selector(&doc.root, &to).map(|n| n.layout.border_rect);
                match (a, b) {
                    (Some(a), Some(b)) => {
                        let dx = b.x - (a.x + a.w); // gap between right of A and left of B
                        let dy = b.y - (a.y + a.h); // gap between bottom of A and top of B
                        let cx = (b.x + b.w / 2.0) - (a.x + a.w / 2.0); // center-to-center
                        let cy = (b.y + b.h / 2.0) - (a.y + a.h / 2.0);
                        format!(
                            r#"{{"ok":true,"gap_x":{:.1},"gap_y":{:.1},"center_dx":{:.1},"center_dy":{:.1}}}"#,
                            dx, dy, cx, cy
                        )
                    }
                    _ => r#"{"ok":false,"error":"one or both selectors not found"}"#.to_string(),
                }
            }
            // ── Web inspector UI ─────────────────────────────────────────────
            "inspector" | "devtools" => {
                format!(
                    r#"{{"ok":true,"message":"Connect browser to http://127.0.0.1:{}/inspector to use the web UI"}}"#,
                    self.debug_cmd_rx
                        .as_ref()
                        .map(|_| "debug-port")
                        .unwrap_or("?")
                )
            }
            // ── Structured DOM tree (JSON) ────────────────────────────────
            // ── Inspect by node_id ────────────────────────────────────────
            "inspect-node" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let nid = match dbg_json_nid(line) {
                    Ok(Some(nid)) => nid,
                    Ok(None) => return serde_json::json!({"ok":false,"error":"nid is required"}).to_string(),
                    Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
                };
                if let Some(node) =
                    dbg_get_composed_by_id(&doc.root, nid).or_else(|| doc.get_box_by_id(nid))
                {
                    let l = &node.layout;
                    let tag = &node.tag;
                    let id = node.attributes.get("id").map(|s| s.as_str()).unwrap_or("");
                    let cls = node
                        .attributes
                        .get("class")
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    format!(
                        concat!(
                            r#"{{"ok":true,"tag":"{}","id":"{}","class":"{}","nid":{},"#,
                            r#""display":"{:?}","position":"{:?}","top":"{:?}","bottom":"{:?}","#,
                            r#""margin":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""border":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""padding":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"#,
                            r#""content":{{"x":{:.1},"y":{:.1},"width":{:.1},"height":{:.1}}},"#,
                            r#""font_size":{:.1},"color":"{:02x}{:02x}{:02x}","bg":"{:02x}{:02x}{:02x}{:02x}","#,
                            r#""image":{{"width":{},"height":{},"bytes":{},"src":"{}"}}"#,
                            r#"}}"#
                        ),
                        tag,
                        id,
                        cls,
                        nid,
                        node.style.box_.display,
                        node.style.box_.position,
                        node.style.box_.top,
                        node.style.box_.bottom,
                        l.resolved_margin_top,
                        l.resolved_margin_right,
                        l.resolved_margin_bottom,
                        l.resolved_margin_left,
                        l.resolved_border_top,
                        l.resolved_border_right,
                        l.resolved_border_bottom,
                        l.resolved_border_left,
                        l.resolved_pad_top,
                        l.resolved_pad_right,
                        l.resolved_pad_bottom,
                        l.resolved_pad_left,
                        l.content_rect.x,
                        l.content_rect.y,
                        l.content_rect.w,
                        l.content_rect.h,
                        node.style.font_size_px(16.0, 16.0),
                        node.style.text.color.r,
                        node.style.text.color.g,
                        node.style.text.color.b,
                        node.style.background.background_color.r,
                        node.style.background.background_color.g,
                        node.style.background.background_color.b,
                        node.style.background.background_color.a,
                        node.image_width,
                        node.image_height,
                        node.image_data.as_ref().map(|d| d.len()).unwrap_or(0),
                        node.resolved_src.replace('"', "\\\""),
                    )
                } else {
                    format!(r#"{{"ok":false,"error":"node {} not found"}}"#, nid)
                }
            }
            "dom-tree" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let max_depth = dbg_json_num(line, "depth").unwrap_or(3.0) as usize;
                let nid = match dbg_json_nid(line) {
                    Ok(nid) => nid,
                    Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
                };
                let root_sel = dbg_json_str(line, "selector");
                // Find root node: by nid, by selector, or document root
                let root_node = if let Some(id) = nid {
                    let Some(node) = dbg_get_composed_by_id(&doc.root, id)
                        .or_else(|| doc.get_box_by_id(id)) else {
                        return serde_json::json!({"ok":false,"error":"node not found"}).to_string();
                    };
                    node
                } else if let Some(sel) = root_sel {
                    dbg_select_composed_with_pseudo(&doc.root, &doc, &sel)
                        .into_iter()
                        .next()
                        .unwrap_or(&doc.root)
                } else {
                    &doc.root
                };
                fn tree_json(node: &crate::WebCore, depth: usize, max_depth: usize) -> String {
                    let tag = &node.tag;
                    let id = node.attributes.get("id").map(|s| s.as_str()).unwrap_or("");
                    let cls = node
                        .attributes
                        .get("class")
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    let nid = node.node_id;
                    let cr = node.layout.content_rect;
                    let child_count = node
                        .effective_children()
                        .iter()
                        .filter(|c| !(c.tag == "#text" && c.text.trim().is_empty()))
                        .count();
                    let text_preview = if tag == "#text" {
                        let t: String = node.text.trim().chars().take(60).collect();
                        format!(
                            r#","text":"{}""#,
                            t.replace('\\', "\\\\").replace('"', "\\\"")
                        )
                    } else {
                        String::new()
                    };
                    let children_json = if depth < max_depth && child_count > 0 {
                        let kids: Vec<String> = node
                            .effective_children()
                            .iter()
                            .filter(|c| !(c.tag == "#text" && c.text.trim().is_empty()))
                            .map(|c| tree_json(c, depth + 1, max_depth))
                            .collect();
                        format!(r#","children":[{}]"#, kids.join(","))
                    } else if child_count > 0 {
                        format!(r#","child_count":{}"#, child_count)
                    } else {
                        String::new()
                    };
                    format!(
                        r#"{{"tag":"{}","id":"{}","class":"{}","nid":{},"rect":[{:.0},{:.0},{:.0},{:.0}]{}{}{}}}"#,
                        tag,
                        id,
                        cls,
                        nid,
                        cr.x,
                        cr.y,
                        cr.w,
                        cr.h,
                        text_preview,
                        if child_count > 0 {
                            format!(r#","count":{}"#, child_count)
                        } else {
                            String::new()
                        },
                        children_json
                    )
                }
                let json = tree_json(root_node, 0, max_depth);
                format!(r#"{{"ok":true,"tree":{}}}"#, json)
            }
            // ── DOM path (CSS selector chain to element) ─────────────────
            "dom-path" | "path" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                let nodes = crate::dom::query_selector_all(&doc.root, &selector);
                let mut paths: Vec<String> = Vec::new();
                for node in nodes {
                    fn build_path(
                        root: &crate::WebCore,
                        target_id: u32,
                        path: &mut Vec<String>,
                    ) -> bool {
                        let id = root
                            .attributes
                            .get("id")
                            .map(|v| format!("#{v}"))
                            .unwrap_or_default();
                        let cls = root
                            .attributes
                            .get("class")
                            .map(|v| format!(".{}", v.split_whitespace().next().unwrap_or("")))
                            .unwrap_or_default();
                        path.push(format!("{}{}{}", root.tag, id, cls));
                        if root.node_id == target_id {
                            return true;
                        }
                        for child in &root.children {
                            if build_path(child, target_id, path) {
                                return true;
                            }
                        }
                        path.pop();
                        false
                    }
                    let mut p = Vec::new();
                    build_path(&doc.root, node.node_id, &mut p);
                    paths.push(dbg_json_escape(&p.join(" > ")));
                }
                format!(
                    r#"{{"ok":true,"count":{},"paths":[{}]}}"#,
                    paths.len(),
                    paths.join(",")
                )
            }
            // ── Parent / ancestor chain ──────────────────────────────────────
            "parent" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let selector = dbg_json_str(line, "selector").unwrap_or_default();
                if let Some(node) = crate::dom::query_selector(&doc.root, &selector) {
                    fn ancestors(
                        root: &crate::WebCore,
                        target_id: u32,
                        chain: &mut Vec<String>,
                    ) -> bool {
                        if root.node_id == target_id {
                            let id = root.attributes.get("id").cloned().unwrap_or_default();
                            let cls = root.attributes.get("class").cloned().unwrap_or_default();
                            chain.push(format!(
                                r#"{{"tag":"{}","id":"{}","class":"{}","nid":{}}}"#,
                                root.tag, id, cls, root.node_id
                            ));
                            return true;
                        }
                        for child in &root.children {
                            if ancestors(child, target_id, chain) {
                                let id = root.attributes.get("id").cloned().unwrap_or_default();
                                let cls = root.attributes.get("class").cloned().unwrap_or_default();
                                chain.push(format!(
                                    r#"{{"tag":"{}","id":"{}","class":"{}","nid":{}}}"#,
                                    root.tag, id, cls, root.node_id
                                ));
                                return true;
                            }
                        }
                        false
                    }
                    let mut chain = Vec::new();
                    ancestors(&doc.root, node.node_id, &mut chain);
                    format!(r#"{{"ok":true,"chain":[{}]}}"#, chain.join(","))
                } else {
                    r#"{"ok":false,"error":"not found"}"#.to_string()
                }
            }
            // ── Hit test at coordinates ──────────────────────────────────────
            "hit" => {
                let document = self.tabs[self.active].view.document();
                let Some(doc) = document.as_deref() else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                let x = dbg_json_num(line, "x").unwrap_or(0.0) as f32;
                let y = dbg_json_num(line, "y").unwrap_or(0.0) as f32;
                if let Some(hit) = doc.pointer_hit((x + doc.scroll_x, y + doc.scroll_y), 0) {
                    if let Some(node) = doc.get_box_by_id(hit) {
                        let id = node.attributes.get("id").cloned().unwrap_or_default();
                        let cls = node.attributes.get("class").cloned().unwrap_or_default();
                        format!(
                            r#"{{"ok":true,"nid":{},"tag":"{}","id":"{}","class":"{}"}}"#,
                            hit, node.tag, id, cls
                        )
                    } else {
                        format!(r#"{{"ok":true,"nid":{},"tag":"?"}}"#, hit)
                    }
                } else {
                    r#"{"ok":false,"error":"no hit"}"#.to_string()
                }
            }
            // ── Progressive layout benchmark ─────────────────────────────────
            "bench-progressive" => {
                let Some((full_ms, above_ms)) =
                    self.tabs[self.active].view.benchmark_progressive_layout()
                else {
                    return r#"{"ok":false,"error":"no document"}"#.to_string();
                };
                format!(
                    r#"{{"ok":true,"full_ms":{:.1},"above_fold_ms":{:.1}}}"#,
                    full_ms, above_ms
                )
            }
            "bench-render" => {
                let scale = dbg_json_num(line, "scale")
                    .map(|v| v.clamp(0.25, 4.0) as f32)
                    .unwrap_or(1.0);
                let dy = dbg_json_num(line, "dy").unwrap_or(500.0) as f32;
                let view_w = self.page_width();
                let view_h = self.content_h();
                let phys_w = (view_w * scale).ceil().max(1.0) as u32;
                let phys_h = (view_h * scale).ceil().max(1.0) as u32;
                let Some(mut pm) = tiny_skia::Pixmap::new(phys_w, phys_h) else {
                    return r#"{"ok":false,"error":"pixmap failed"}"#.to_string();
                };
                let view = &mut self.tabs[self.active].view;
                let original_y = view.scroll_y();
                let t0 = std::time::Instant::now();
                view.paint_into(&mut pm, 0, 0, scale);
                let first = t0.elapsed().as_micros() as f64 / 1000.0;
                view.scroll_by(0.0, dy);
                let t1 = std::time::Instant::now();
                view.paint_into(&mut pm, 0, 0, scale);
                let scroll = t1.elapsed().as_micros() as f64 / 1000.0;
                let t2 = std::time::Instant::now();
                view.paint_into(&mut pm, 0, 0, scale);
                let cached = t2.elapsed().as_micros() as f64 / 1000.0;
                let scroll_y = view.scroll_y();
                view.scroll_to(0.0, original_y);
                view.paint_into(&mut pm, 0, 0, scale);
                format!(
                    r#"{{"ok":true,"first_ms":{:.1},"scroll_ms":{:.1},"cached_ms":{:.1},"scroll_y":{:.0},"width":{},"height":{},"scale":{}}}"#,
                    first, scroll, cached, scroll_y, phys_w, phys_h, scale
                )
            }
            "quit" => {
                self.close_requested = true;
                r#"{"ok":true}"#.into()
            }
            _ => dbg_unknown_command_response(cmd),
        }
    }
}

pub(super) fn debug_cmd_requests_redraw(cmd: &str) -> bool {
    matches!(
        cmd,
        "navigate"
            | "switch-tab"
            | "resize"
            | "scroll"
            | "scroll-request"
            | "wheel"
            | "click"
            | "pointer"
            | "hover"
            | "type"
            | "key"
            | "set-text"
            | "add-class"
            | "remove-class"
            | "toggle-class"
            | "force-state"
            | "bench"
            | "bench-progressive"
    )
}

pub(super) fn debug_result_requests_redraw(cmd: &str, result: &str) -> bool {
    if !debug_cmd_requests_redraw(cmd) || dbg_json_bool(result, "ok") != Some(true) {
        return false;
    }
    !matches!(cmd, "hover" | "pointer" | "scroll" | "scroll-request")
        || dbg_json_bool(result, "changed") != Some(false)
}

#[test]
fn page_reuse_diagnostic_command_does_not_request_redraw() {
    assert!(!debug_cmd_requests_redraw("page_reuse"));
    assert!(!debug_result_requests_redraw("page_reuse", r#"{"ok":true}"#));
}

#[test]
fn unchanged_pointer_and_scroll_commands_do_not_force_native_redraw() {
    for cmd in ["hover", "pointer", "scroll", "scroll-request"] {
        assert!(!debug_result_requests_redraw(
            cmd,
            r#"{"ok":true,"changed":false}"#
        ));
        assert!(debug_result_requests_redraw(
            cmd,
            r#"{"ok":true,"changed":true}"#
        ));
        assert!(!debug_result_requests_redraw(cmd, r#"{"ok":false}"#));
    }
    assert!(debug_result_requests_redraw("navigate", r#"{"ok":true}"#));
    assert!(!debug_result_requests_redraw("profile", r#"{"ok":true}"#));
}

#[test]
fn element_scroll_inspection_requests_native_redraw() {
    assert!(debug_cmd_requests_redraw("scroll-request"));
    assert!(debug_cmd_requests_redraw("scroll"));
    assert!(!debug_cmd_requests_redraw("profile"));
}

/// Owns the listener and its active clients for one browser context.
pub(super) struct DebugServer {
    address: std::net::SocketAddr,
    stopped: Arc<std::sync::atomic::AtomicBool>,
    clients: Arc<std::sync::Mutex<Vec<std::sync::Weak<std::net::TcpStream>>>>,
    listener: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DebugServer {
    fn drop(&mut self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        // Wake the blocking accept without a polling timer in the idle browser.
        let _ = std::net::TcpStream::connect_timeout(
            &self.address,
            std::time::Duration::from_millis(100),
        );
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
        if let Ok(clients) = self.clients.lock() {
            for client in clients.iter().filter_map(std::sync::Weak::upgrade) {
                let _ = client.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

/// TCP transport for the documented custom inspector protocol, not CDP.
fn wait_debug_reply(
    receiver: &mpsc::Receiver<String>,
    stopped: &std::sync::atomic::AtomicBool,
    timeout: std::time::Duration,
) -> Option<String> {
    let deadline = std::time::Instant::now() + timeout;
    while !stopped.load(std::sync::atomic::Ordering::Acquire) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match receiver.recv_timeout(remaining.min(std::time::Duration::from_millis(100))) {
            Ok(reply) => return Some(reply),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    None
}

pub(super) fn browser_debug_spawn_tcp(
    port: u16,
    cmd_tx: mpsc::Sender<QueuedDebugCommand>,
    proxy: EventLoopProxy<()>,
) -> std::io::Result<DebugServer> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let address = listener.local_addr()?;
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let clients = Arc::new(std::sync::Mutex::new(Vec::<
        std::sync::Weak<std::net::TcpStream>,
    >::new()));
    let thread_stopped = stopped.clone();
    let thread_clients = clients.clone();
    let thread = std::thread::spawn(move || {
        eprintln!("[debug] Listening on 127.0.0.1:{port}");
        while !thread_stopped.load(std::sync::atomic::Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if thread_stopped.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    let stream = Arc::new(stream);
                    if let Ok(mut clients) = thread_clients.lock() {
                        clients.retain(|client| client.strong_count() > 0);
                        clients.push(Arc::downgrade(&stream));
                    }
                    let cmd_tx = cmd_tx.clone();
                    let proxy = proxy.clone();
                    let client_stopped = thread_stopped.clone();
                    std::thread::spawn(move || {
                        let peer = stream
                            .peer_addr()
                            .map(|a| a.to_string())
                            .unwrap_or_default();
                        eprintln!("[debug] connect {peer}");
                        let Ok(read_stream) = stream.try_clone() else {
                            return;
                        };
                        let Ok(mut writer) = stream.try_clone() else {
                            return;
                        };
                        let mut reader = BufReader::new(read_stream);
                        let cmd_tx = cmd_tx.clone();
                        let proxy = proxy.clone();

                        // Peek first line to detect HTTP vs JSON
                        let mut first_line = String::new();
                        if reader.read_line(&mut first_line).is_err() {
                            return;
                        }

                        if first_line.starts_with("GET ") {
                            // HTTP request — serve the inspector web UI
                            // Read remaining headers (discard)
                            loop {
                                let mut h = String::new();
                                if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                                    break;
                                }
                            }
                            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                            let (content_type, body) = if path == "/api"
                                || path.starts_with("/api?")
                            {
                                // API endpoint for the inspector: extract cmd from query string
                                let query = path.split('?').nth(1).unwrap_or("");
                                let cmd_json =
                                    urldecode(query.strip_prefix("cmd=").unwrap_or("{}"));
                                let (reply_tx, reply_rx) = mpsc::channel();
                                let _ = cmd_tx.send(queued_debug_command(cmd_json, reply_tx));
                                let _ = proxy.send_event(());
                                let resp = wait_debug_reply(
                                    &reply_rx,
                                    &client_stopped,
                                    std::time::Duration::from_secs(10),
                                )
                                .unwrap_or_else(|| r#"{"ok":false,"error":"timeout"}"#.to_string());
                                ("application/json", resp)
                            } else {
                                ("text/html", INSPECTOR_HTML.to_string())
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{}",
                                content_type,
                                body.len(),
                                body
                            );
                            let _ = writer.write_all(response.as_bytes());
                            let _ = writer.flush();
                        } else {
                            // JSON command protocol
                            let line = first_line;
                            if !line.trim().is_empty() {
                                let (reply_tx, reply_rx) = mpsc::channel();
                                let _ = cmd_tx
                                    .send(queued_debug_command(line.trim().to_string(), reply_tx));
                                let _ = proxy.send_event(());
                                if let Some(resp) = wait_debug_reply(
                                    &reply_rx,
                                    &client_stopped,
                                    std::time::Duration::from_secs(30),
                                ) {
                                    if !resp.is_empty() {
                                        let _ = writeln!(writer, "{}", resp);
                                        let _ = writer.flush();
                                    }
                                }
                            }
                            // Continue reading more JSON commands on same connection
                            for line in reader.lines() {
                                let line = match line {
                                    Ok(l) => l,
                                    Err(_) => break,
                                };
                                if line.trim().is_empty() {
                                    continue;
                                }
                                let (reply_tx, reply_rx) = mpsc::channel();
                                let _ = cmd_tx.send(queued_debug_command(line, reply_tx));
                                let _ = proxy.send_event(());
                                if let Some(resp) = wait_debug_reply(
                                    &reply_rx,
                                    &client_stopped,
                                    std::time::Duration::from_secs(30),
                                ) {
                                    if !resp.is_empty() {
                                        let _ = writeln!(writer, "{}", resp);
                                        let _ = writer.flush();
                                    }
                                }
                            }
                        }
                        eprintln!("[debug] disconnect {peer}");
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    eprintln!("[debug] accept error: {e}");
                    break;
                }
            }
        }
    });
    Ok(DebugServer {
        address,
        stopped,
        clients,
        listener: Some(thread),
    })
}

pub(super) fn find_chrome() -> Option<String> {
    let mac = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    if std::path::Path::new(mac).exists() {
        return Some(mac.to_string());
    }
    for name in &[
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
    ] {
        if std::process::Command::new("which")
            .arg(name)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return Some(name.to_string());
        }
    }
    None
}

/// The websocket URL of Chrome's PAGE target, from a `/json` listing.
///
/// The listing is a flat array of objects; each is scanned for `"type":"page"`
/// and its own `webSocketDebuggerUrl` taken, so a browser-UI target listed
/// first cannot capture the connection.
pub(super) fn cdp_page_target(body: &str) -> Option<String> {
    let mut fallback = None;
    for chunk in body.split("{\n").chain(body.split("},")) {
        let Some(ws) = chunk
            .split("\"webSocketDebuggerUrl\": \"")
            .nth(1)
            .or_else(|| chunk.split("\"webSocketDebuggerUrl\":\"").nth(1))
            .and_then(|s| s.split('"').next())
        else {
            continue;
        };
        let is_page = chunk.contains("\"type\": \"page\"") || chunk.contains("\"type\":\"page\"");
        if is_page {
            return Some(ws.to_string());
        }
        if fallback.is_none() {
            fallback = Some(ws.to_string());
        }
    }
    fallback
}

pub(super) fn cdp_send(chrome_port: u16, method: &str, params: &str) -> Result<String, String> {
    let list_url = format!("http://127.0.0.1:{}/json", chrome_port);
    let resp = reqwest::blocking::Client::new()
        .get(&list_url)
        .timeout(std::time::Duration::from_secs(2))
        .send()
        .map_err(|e| format!("CDP: {e}"))?;
    let body = resp.text().map_err(|e| e.to_string())?;
    // ⛔ Pick the PAGE target. The list also carries browser-UI targets — an
    // omnibox popup is routinely first — and taking whichever debugger URL
    // appeared first sent every command to the wrong target, which fails as
    // "No debugger URL" or, worse, silently evaluates against Chrome's own UI.
    let ws_url = cdp_page_target(&body).ok_or("No page target")?;
    // The CDP params travel into the helper as a quoted literal and are parsed
    // there, so their JSON stays JSON. Quoted the same way as everything else
    // that crosses this boundary — JSON string syntax is a subset of Python's,
    // so one quoter serves both.
    let params_py = json_quote(params);
    let script = format!(
        r#"
import socket,json,struct,random,base64
url="{ws_url}"
PARAMS={params_py}
p=url.replace("ws://","").split("/",1);hp=p[0].split(":")
s=socket.socket();s.settimeout(5);s.connect((hp[0],int(hp[1])))
path="/"+p[1] if len(p)>1 else "/"
key=base64.b64encode(random.randbytes(16)).decode()
s.sendall(f"GET {{path}} HTTP/1.1\r\nHost: {{hp[0]}}:{{hp[1]}}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {{key}}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
r=b""
while b"\r\n\r\n" not in r: r+=s.recv(4096)
# ⛔ params is JSON, not a Python literal: interpolating it raw made
# `true`/`false`/`null` NameErrors, which broke every command that passed
# one — `returnByValue:true` among them.
msg=json.dumps({{"id":1,"method":"{method}","params":json.loads(PARAMS)}}).encode()
f=bytearray([0x81]);mk=random.randbytes(4);l=len(msg)
if l<126: f.append(0x80|l)
elif l<65536: f.append(0x80|126);f.extend(struct.pack(">H",l))
else: f.append(0x80|127);f.extend(struct.pack(">Q",l))
f.extend(mk);f.extend(bytearray(b^mk[i%4] for i,b in enumerate(msg)));s.sendall(bytes(f))
d=b""
while len(d)<2: d+=s.recv(4096)
pl=d[1]&0x7F;o=2
if pl==126: pl=struct.unpack(">H",d[2:4])[0];o=4
elif pl==127: pl=struct.unpack(">Q",d[2:10])[0];o=10
while len(d)<o+pl: d+=s.recv(65536)
print(d[o:o+pl].decode());s.close()
"#
    );
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(&script)
        .output()
        .map_err(|e| format!("python3: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn decode_cdp_screenshot(response: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let value: serde_json::Value = serde_json::from_str(response).map_err(|e| e.to_string())?;
    if let Some(error) = value.get("error") {
        return Err(error
            .get("message")
            .and_then(|message| message.as_str())
            .unwrap_or("Chrome screenshot request failed")
            .to_owned());
    }
    let data = value
        .get("result")
        .and_then(|result| result.get("data"))
        .and_then(|data| data.as_str())
        .ok_or("Chrome screenshot missing data")?;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod screenshot_response_tests {
    use super::decode_cdp_screenshot;

    #[test]
    fn cdp_screenshot_reads_nested_result_and_json_escapes() {
        assert_eq!(
            decode_cdp_screenshot(r#"{"id":1,"result":{"data":"YWI\u003d"}}"#).unwrap(),
            b"ab"
        );
    }

    #[test]
    fn cdp_screenshot_rejects_invalid_data_and_reports_protocol_errors() {
        for response in [
            r#"{"id":1,"data":"YWJj"}"#,
            r#"{"id":1,"result":{"data":"!"}}"#,
            r#"{"id":1,"result":{}}"#,
            "not json",
        ] {
            assert!(decode_cdp_screenshot(response).is_err());
        }
        assert_eq!(
            decode_cdp_screenshot(r#"{"id":1,"error":{"message":"No screenshot target"}}"#)
                .unwrap_err(),
            "No screenshot target"
        );
    }
}

pub(super) fn urldecode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.bytes();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let h1 = chars.next().unwrap_or(b'0');
            let h2 = chars.next().unwrap_or(b'0');
            let hex = [h1, h2];
            if let Ok(s) = std::str::from_utf8(&hex) {
                if let Ok(v) = u8::from_str_radix(s, 16) {
                    out.push(v as char);
                    continue;
                }
            }
            out.push('%');
            out.push(h1 as char);
            out.push(h2 as char);
        } else if b == b'+' {
            out.push(' ');
        } else {
            out.push(b as char);
        }
    }
    out
}

pub(super) const INSPECTOR_HTML: &str = r##"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<title>webcore Inspector</title>
<style>
*{box-sizing:border-box;margin:0;padding:0}
body{font:12px/1.4 Menlo,Monaco,"Courier New",monospace;background:#1e1e1e;color:#d4d4d4;display:flex;flex-direction:column;height:100vh}
#toolbar{background:#2d2d2d;padding:6px 12px;display:flex;gap:8px;align-items:center;border-bottom:1px solid #3e3e3e}
#toolbar input{flex:1;background:#3c3c3c;border:1px solid #555;color:#eee;padding:4px 8px;border-radius:3px;font:inherit}
#toolbar button{background:#0e639c;color:#fff;border:none;padding:4px 12px;border-radius:3px;cursor:pointer;font:inherit}
#toolbar button:hover{background:#1177bb}
#main{display:flex;flex:1;overflow:hidden}
#tree-panel{width:50%;overflow:auto;padding:8px;border-right:1px solid #3e3e3e}
#detail-panel{width:50%;overflow:auto;padding:8px}
.tn{cursor:pointer;padding:1px 0;white-space:nowrap}
.tn:hover{background:#264f78}
.tn.sel{background:#094771}
.tog{display:inline-block;width:14px;text-align:center;color:#888;cursor:pointer;user-select:none}
.tog:hover{color:#fff}
.tag{color:#569cd6}.an{color:#9cdcfe}.av{color:#ce9178}.tx{color:#6a9955;font-style:italic}
.dim{color:#555;font-size:10px}
h3{color:#ccc;margin:8px 0 4px;font-size:12px;border-bottom:1px solid #3e3e3e;padding-bottom:4px}
.prop{display:flex;padding:1px 0}.pn{color:#9cdcfe;min-width:160px}.pv{color:#ce9178}
.bm{text-align:center;padding:12px}
.bm .mb{border:1px dashed #f90;padding:8px;display:inline-block;position:relative}
.bm .bb{border:1px solid #fd5;padding:8px;background:#333}
.bm .pb{border:1px dashed #6c6;padding:8px;background:#2a3a2a}
.bm .cb{background:#264f78;padding:6px;color:#fff;min-width:50px}
.bm span{font-size:10px;color:#aaa}
.lbl{position:absolute;font-size:9px;color:#f90}
.lbl.t{top:-2px;left:50%;transform:translateX(-50%)}
.lbl.b{bottom:-2px;left:50%;transform:translateX(-50%)}
.lbl.l{left:2px;top:50%;transform:translateY(-50%)}
.lbl.r{right:2px;top:50%;transform:translateY(-50%)}
#console{height:120px;border-top:1px solid #3e3e3e;display:flex;flex-direction:column}
#co{flex:1;overflow:auto;padding:4px 8px;font-size:11px;color:#999}
#ci{background:#2d2d2d;border:none;border-top:1px solid #3e3e3e;color:#eee;padding:4px 8px;font:inherit}
</style>
</head>
<body>
<div id="toolbar">
  <input id="sel" placeholder="CSS selector" value="body" onkeydown="if(event.key==='Enter')doFind()">
  <button onclick="doFind()">Find</button>
  <button onclick="doScreenshot()">Screenshot</button>
  <button onclick="loadTree()">Reload Tree</button>
</div>
<div id="main">
  <div id="tree-panel"><i>Loading DOM tree...</i></div>
  <div id="detail-panel"><i>Click an element to inspect</i></div>
</div>
<div id="console">
  <div id="co"></div>
  <input id="ci" placeholder='{"cmd":"find","selector":"h1"}' onkeydown="if(event.key==='Enter')runCmd()">
</div>
<script>
async function api(c){const r=await fetch('/api?cmd='+encodeURIComponent(JSON.stringify(c)));return r.json()}
function log(m){const e=document.getElementById('co');e.innerHTML+='<div>'+(typeof m==='string'?m:JSON.stringify(m).slice(0,200))+'</div>';e.scrollTop=e.scrollHeight}

// ── DOM tree rendering ──
function renderNode(n, depth) {
  if (n.tag==='#text') {
    if (!n.text||!n.text.trim()) return '';
    const t = n.text.trim().slice(0,50);
    return `<div class="tn" style="padding-left:${depth*16}px" onclick="inspect(${n.nid})"><span class="tx">"${esc(t)}"</span></div>`;
  }
  const has = n.children ? n.children.length > 0 : (n.count||0) > 0;
  const tog = has ? `<span class="tog" onclick="event.stopPropagation();toggle(this,${n.nid},${depth+1})">▶</span>` : '<span class="tog"> </span>';
  let attrs = '';
  if (n.id) attrs += ` <span class="an">id</span>=<span class="av">"${esc(n.id)}"</span>`;
  if (n.class) attrs += ` <span class="an">class</span>=<span class="av">"${esc(n.class)}"</span>`;
  const dim = `<span class="dim"> ${n.rect[2]}x${n.rect[3]}</span>`;
  let html = `<div class="tn" style="padding-left:${depth*16}px" data-nid="${n.nid}" onclick="inspect(${n.nid})">${tog}<span class="tag">&lt;${n.tag}</span>${attrs}<span class="tag">&gt;</span>${dim}</div>`;
  if (n.children) {
    html += `<div class="kids" data-parent="${n.nid}">`;
    for (const c of n.children) html += renderNode(c, depth+1);
    html += '</div>';
  } else if (has) {
    html += `<div class="kids" data-parent="${n.nid}" style="display:none"></div>`;
  }
  return html;
}

async function toggle(el, nid, depth) {
  const kids = el.closest('.tn').nextElementSibling;
  if (!kids) return;
  if (kids.style.display === 'none') {
    if (!kids.innerHTML) {
      kids.innerHTML = '<i style="padding-left:'+depth*16+'px;color:#666">Loading...</i>';
      // Fetch subtree rooted at this node
      const r = await api({cmd:'dom-tree', nid: nid, depth: 2});
      if (r.ok && r.tree && r.tree.children) {
        kids.innerHTML = r.tree.children.map(c => renderNode(c, depth)).join('');
      } else {
        kids.innerHTML = `<i style="padding-left:${depth*16}px;color:#666">(empty)</i>`;
      }
    }
    kids.style.display = '';
    el.textContent = '▼';
  } else {
    kids.style.display = 'none';
    el.textContent = '▶';
  }
}

async function loadTree() {
  const r = await api({cmd:'dom-tree', depth: 2});
  if (!r.ok) { document.getElementById('tree-panel').innerHTML='<i>Error</i>'; return; }
  document.getElementById('tree-panel').innerHTML = renderNode(r.tree, 0);
  log('DOM tree loaded');
}

let curNid = 0;
let curTab = 'box';
let curData = null;

async function inspect(nid) {
  document.querySelectorAll('.tn.sel').forEach(e=>e.classList.remove('sel'));
  const el = document.querySelector(`.tn[data-nid="${nid}"]`);
  if (el) el.classList.add('sel');
  curNid = nid;
  curData = await api({cmd:'inspect-node', nid: nid});
  if (!curData.ok) { document.getElementById('detail-panel').innerHTML = '<i>Not found</i>'; return; }
  renderDetail();
}

function switchTab(t) { curTab = t; renderDetail(); }

function renderDetail() {
  const r = curData;
  if (!r || !r.ok) return;
  const dp = document.getElementById('detail-panel');
  const tabs = ['box','computed','dom','layout','attrs','styles'];
  let html = `<div style="background:#252526;border-bottom:1px solid #3e3e3e;display:flex;font-size:11px">`;
  for (const t of tabs) {
    const active = t===curTab;
    html += `<div onclick="switchTab('${t}')" style="padding:5px 10px;cursor:pointer;${active?'color:#fff;border-bottom:2px solid #4fc3f7':'color:#888;border-bottom:2px solid transparent'}">${t}</div>`;
  }
  html += `</div>`;
  html += `<div style="padding:6px 10px;background:#2d2d30;border-bottom:1px solid #3e3e42;font:12px monospace">&lt;${esc(r.tag)}&gt; ${r.id?'#'+esc(r.id):''} ${r.class?'.'+esc(r.class.split(' ').join('.')):''}</div>`;
  html += `<div style="padding:8px;overflow:auto">`;

  if (curTab==='box') {
    const m=r.margin, b=r.border, p=r.padding, c=r.content;
    html += `<div class="bm"><div class="mb"><span class="lbl t">${m.top}</span><span class="lbl b">${m.bottom}</span><span class="lbl l">${m.left}</span><span class="lbl r">${m.right}</span>`;
    html += `<div class="bb"><span>border ${b.top} ${b.right} ${b.bottom} ${b.left}</span><br><div class="pb"><span>padding ${p.top} ${p.right} ${p.bottom} ${p.left}</span><br>`;
    html += `<div class="cb">${c.width} × ${c.height}</div></div></div></div></div>`;
    html += `<div style="text-align:center;color:#666;font-size:10px">position: (${c.x}, ${c.y})</div>`;
  }
  else if (curTab==='computed') {
    for (const [k,v] of Object.entries(r)) {
      if (['ok','cmd_ms','margin','border','padding','content'].includes(k)) continue;
      html += `<div class="prop"><span class="pn">${k}</span><span class="pv">${typeof v==='object'?JSON.stringify(v):v}</span></div>`;
    }
  }
  else if (curTab==='dom') {
    // Fetch tree rooted at this node
    html += `<div id="dom-sub"><i>Loading...</i></div>`;
    dp.innerHTML = html + '</div>';
    (async()=>{
      const t = await api({cmd:'dom-tree', nid: curNid, depth: 3});
      const sub = document.getElementById('dom-sub');
      if (!sub) return;
      if (t.ok && t.tree) {
        // Ancestor chain
        let chain = `<h3 style="color:#ccc;font-size:11px;border-bottom:1px solid #3e3e3e;padding-bottom:4px">Ancestors</h3>`;
        let cur = t.tree;
        // Show the node's tag path
        chain += `<div style="color:#4fc3f7;font-weight:600">&lt;${esc(t.tree.tag)}&gt; #${t.tree.id} .${t.tree.class}</div>`;
        chain += `<h3 style="color:#ccc;font-size:11px;border-bottom:1px solid #3e3e3e;padding-bottom:4px;margin-top:8px">Children (${t.tree.count||0})</h3>`;
        if (t.tree.children) {
          for (const c of t.tree.children) {
            const cid = c.id ? '#'+c.id : '';
            const ccls = c.class ? '.'+c.class.split(' ').slice(0,3).join('.') : '';
            if (c.tag==='#text' && c.text) {
              chain += `<div style="color:#6a9955;font-style:italic;padding:1px 0">"${esc(c.text.slice(0,50))}"</div>`;
            } else {
              chain += `<div style="padding:1px 0;cursor:pointer" onclick="inspect(${c.nid})"><span class="tag">&lt;${c.tag}&gt;</span>${cid}${ccls} <span style="color:#555">${c.rect[2]}x${c.rect[3]} (${c.count||0} children)</span></div>`;
            }
          }
        }
        sub.innerHTML = chain;
      } else { sub.innerHTML = '<i>Error loading</i>'; }
    })();
    return;
  }
  else if (curTab==='layout') {
    const c=r.content, m=r.margin;
    html += `<h3 style="color:#ccc;font-size:11px">Geometry</h3>`;
    html += `<div class="prop"><span class="pn">content</span><span class="pv">(${c.x}, ${c.y}) ${c.width} × ${c.height}</span></div>`;
    html += `<div class="prop"><span class="pn">display</span><span class="pv">${r.display}</span></div>`;
    html += `<div class="prop"><span class="pn">position</span><span class="pv">${r.position}</span></div>`;
    html += `<div class="prop"><span class="pn">font-size</span><span class="pv">${r.font_size}px</span></div>`;
    html += `<div class="prop"><span class="pn">node_id</span><span class="pv">${r.nid}</span></div>`;
  }
  else if (curTab==='attrs') {
    // Fetch deep info for attributes
    html += `<div id="attrs-sub"><i>Loading...</i></div>`;
    dp.innerHTML = html + '</div>';
    (async()=>{
      const d = await api({cmd:'deep', selector: '*'});
      const sub = document.getElementById('attrs-sub');
      if (!sub) return;
      // Find our node - deep returns all, we need to search
      // Just show what we have from inspect-node
      let h = '';
      h += `<div class="prop"><span class="pn">tag</span><span class="pv">${r.tag}</span></div>`;
      if (r.id) h += `<div class="prop"><span class="pn">id</span><span class="pv">${r.id}</span></div>`;
      if (r.class) h += `<div class="prop"><span class="pn">class</span><span class="pv" style="word-break:break-all">${esc(r.class)}</span></div>`;
      h += `<div class="prop"><span class="pn">color</span><span class="pv"><span style="display:inline-block;width:12px;height:12px;background:${r.color};border:1px solid #555;vertical-align:middle;margin-right:4px"></span>${r.color}</span></div>`;
      h += `<div class="prop"><span class="pn">background</span><span class="pv"><span style="display:inline-block;width:12px;height:12px;background:${r.bg};border:1px solid #555;vertical-align:middle;margin-right:4px"></span>${r.bg}</span></div>`;
      sub.innerHTML = h;
    })();
    return;
  }
  else if (curTab==='styles') {
    html += `<div style="color:#888;padding:8px">Matched CSS rules are shown in the F12 browser inspector (Styles tab).<br><br>Use the console to query: <code>{"cmd":"rules","selector":".class"}</code></div>`;
  }
  html += '</div>';
  dp.innerHTML = html;
}

function esc(s){return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/"/g,'&quot;')}

async function doFind() {
  const s = document.getElementById('sel').value;
  const r = await api({cmd:'find',selector:s});
  log(`find "${s}": ${r.count} results`);
  if (r.ok && r.count > 0) {
    const p = document.getElementById('tree-panel');
    p.innerHTML = r.elements.map(el =>
      `<div class="tn" onclick="inspect(0)"><span class="tag">&lt;${el.tag}</span>` +
      (el.id?` <span class="an">id</span>=<span class="av">"${el.id}"</span>`:'')+
      (el.class?` <span class="an">class</span>=<span class="av">"${esc(el.class)}"</span>`:'')+
      `<span class="tag">&gt;</span> <span class="dim">${el.w}x${el.h} @${el.x},${el.y}</span></div>`
    ).join('');
  }
}
async function doScreenshot(){await api({cmd:'screenshot',out:'/tmp/inspector.png'});log('Saved /tmp/inspector.png')}
async function runCmd(){const i=document.getElementById('ci');try{log(await api(JSON.parse(i.value)))}catch(e){log('Error: '+e.message)}i.value=''}

// Auto-load tree on page open
loadTree();
</script>
</body>
</html>"##;

/// Headless mode: load a URL, serve debug commands on TCP, no window.
pub(super) fn run_headless(
    url: Option<String>,
    port: u16,
    width: f32,
    height: f32,
    cache_dir: Option<String>,
    no_images: bool,
    chrome_port: u16,
) {
    use std::io::{BufRead, Write};

    let url = normalize_url(url.unwrap_or_else(|| "about:blank".into()));
    eprintln!("[headless] Loading {} ({}x{})", url, width, height);

    // Launch Chrome if requested
    let mut _chrome_process: Option<std::process::Child> = None;
    if chrome_port > 0 {
        if let Some(chrome_path) = find_chrome() {
            eprintln!("[headless] Launching Chrome on port {} ...", chrome_port);
            match std::process::Command::new(&chrome_path)
                .arg(format!("--remote-debugging-port={}", chrome_port))
                .arg(format!("--window-size={},{}", width as u32, height as u32))
                .arg("--disable-extensions")
                .arg("--disable-gpu")
                .arg("--blink-settings=scriptEnabled=false")
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg(format!(
                    "--user-data-dir=/tmp/browser-chrome-{}",
                    chrome_port
                ))
                .arg(format!("--app={}", url))
                .spawn()
            {
                Ok(child) => {
                    eprintln!("[headless] Chrome launched (pid {})", child.id());
                    _chrome_process = Some(child);
                }
                Err(e) => eprintln!("[headless] Chrome not found: {e}"),
            }
            std::thread::sleep(std::time::Duration::from_secs(2)); // wait for Chrome to start
        } else {
            eprintln!("[headless] Chrome not found");
        }
    }

    // Load document through the same browser view/widget used by the GUI path.
    let fetch_start = std::time::Instant::now();
    let mut view = crate::BrowserView::new(
        width,
        height,
        crate::PageLoadOptions {
            cache_dir: cache_dir.clone(),
            load_images: !no_images,
            emit_preview: true,
            ..Default::default()
        },
    );
    view.load_until_ready(url.clone(), std::time::Duration::from_secs(30));

    let load_ms = fetch_start.elapsed().as_millis();
    let (node_count, rule_count) = view
        .document()
        .as_deref()
        .map(|doc| (doc.root.child_count(), doc.stylesheet.rules.len()))
        .unwrap_or((0, 0));
    eprintln!(
        "[headless] Loaded in {}ms ({} nodes, {} rules)",
        load_ms, node_count, rule_count
    );
    eprintln!("[headless] Debug server on http://127.0.0.1:{}", port);

    // Socket reads may block; the owning thread must keep progressing resources.
    let listener = match std::net::TcpListener::bind(format!("127.0.0.1:{}", port)) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("[headless] Could not bind debug server on 127.0.0.1:{port}: {err}");
            return;
        }
    };
    let (requests, commands) = std::sync::mpsc::sync_channel::<(
        String,
        std::sync::mpsc::SyncSender<String>,
    )>(1);
    std::thread::spawn(move || {
        let dispatch = |line: &str| -> String {
            let (reply, response) = std::sync::mpsc::sync_channel(1);
            if requests.send((line.to_string(), reply)).is_err() {
                return r#"{"ok":false,"error":"headless browser closed"}"#.into();
            }
            response.recv().unwrap_or_else(|_| {
                r#"{"ok":false,"error":"headless browser closed"}"#.into()
            })
        };
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut first_line = String::new();
            if reader.read_line(&mut first_line).is_err() {
                continue;
            }

            if first_line.starts_with("GET ") {
                // HTTP — serve inspector or API
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                }
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let (ct, body) = if path.starts_with("/api") {
                    let query = path.split('?').nth(1).unwrap_or("");
                    let cmd_json = urldecode(query.strip_prefix("cmd=").unwrap_or("{}"));
                    let resp = dispatch(&cmd_json);
                    ("application/json", resp)
                } else {
                    ("text/html", INSPECTOR_HTML.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = writer.write_all(resp.as_bytes());
            } else {
                // JSON protocol
                let line = first_line.trim().to_string();
                if !line.is_empty() {
                    let resp = dispatch(&line);
                    let _ = writeln!(writer, "{}", resp);
                    let _ = writer.flush();
                }
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    let resp = dispatch(&line);
                    let _ = writeln!(writer, "{}", resp);
                    let _ = writer.flush();
                }
            }
        }
    });
    loop {
        match commands.recv_timeout(crate::scheduling::ANIMATION_FRAME_INTERVAL) {
            Ok((line, reply)) => {
                let response =
                    dispatch_view_command(&mut view, width, height, &line, &cache_dir, chrome_port);
                let _ = reply.send(response);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                view.drive_headless_idle();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Quote a string as a JSON scalar.
pub(super) fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[test]
fn border_image_paint_dump_serializes_raster_source_geometry() {
    let cmd = PaintCmd::BorderImage {
        rect: crate::types::Rect::new(3.0, 4.0, 20.0, 30.0),
        widths: [2.0; 4], slices: [0.5; 4], repeat_x_mode: 3, repeat_y_mode: 2,
        fill_center: false, data: ImageRef::Owned(vec![17, 29, 43, 255], 1, 1).into(),
    };
    let json: serde_json::Value = serde_json::from_str(&paint_dump_border_image_json(&cmd).unwrap()).unwrap();
    assert_eq!(json["kind"], "border-image");
    assert_eq!(json["source"]["type"], "raster");
    assert_eq!(json["source"]["img_w"], 1);
    assert_eq!(json["source"]["nontransparent"], 1);
    assert_eq!(json["slices"], serde_json::json!([0.5, 0.5, 0.5, 0.5]));
    assert_eq!(json["fill_center"], false);
}

fn paint_dump_border_image_json(cmd: &PaintCmd) -> Option<String> {
    let PaintCmd::BorderImage { rect, widths, slices, repeat_x_mode, repeat_y_mode, fill_center, data } = cmd else { return None; };
    let source = match data {
        crate::renderer::display_list::BorderImageSource::Raster(image) => {
            let mut stats: serde_json::Value = serde_json::from_str(
                &format!("{{{}}}", paint_dump_image_stats_json(image))).ok()?;
            stats["type"] = serde_json::json!("raster");
            stats
        }
        crate::renderer::display_list::BorderImageSource::Gradient(gradient) => {
            let stops = gradient.stops.iter().map(|(color, position)|
                serde_json::json!({"rgba":[color.r,color.g,color.b,color.a],"position":position}))
                .collect::<Vec<_>>();
            serde_json::json!({"type":"gradient","width":gradient.rect.w,"height":gradient.rect.h,
                "gradient_type":gradient.gradient_type,"angle":gradient.angle,
                "direction":format!("{:?}",gradient.direction),
                "radial_center":[gradient.radial_center_x,gradient.radial_center_y],
                "radial_radii":[gradient.radial_radius_x,gradient.radial_radius_y],"resolved_stops":stops})
        }
    };
    Some(serde_json::json!({"kind":"border-image","x":rect.x,"y":rect.y,"w":rect.w,"h":rect.h,
        "widths":widths,"slices":slices,"repeat_x_mode":repeat_x_mode,"repeat_y_mode":repeat_y_mode,
        "fill_center":fill_center,"source":source}).to_string())
}

pub(super) fn paint_dump_image_stats_json(data: &ImageRef) -> String {
    let (bytes, w, h) = data.parts();
    let mut nontransparent = 0usize;
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut color_sum = [0usize; 3];
    for (i, px) in bytes.chunks_exact(4).enumerate() {
        if px[3] == 0 {
            continue;
        }
        let x = (i as u32) % w;
        let y = (i as u32) / w;
        nontransparent += 1;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        color_sum[0] += px[0] as usize;
        color_sum[1] += px[1] as usize;
        color_sum[2] += px[2] as usize;
    }
    let bounds = if nontransparent == 0 {
        "null".to_string()
    } else {
        format!("[{min_x},{min_y},{max_x},{max_y}]")
    };
    let avg = if nontransparent == 0 {
        "[0,0,0]".to_string()
    } else {
        format!(
            "[{},{},{}]",
            color_sum[0] / nontransparent,
            color_sum[1] / nontransparent,
            color_sum[2] / nontransparent
        )
    };
    format!(
        r#""img_w":{},"img_h":{},"img_bytes":{},"nontransparent":{},"content_bounds":{},"avg_rgb":{}"#,
        w,
        h,
        bytes.len(),
        nontransparent,
        bounds,
        avg
    )
}

/// Format a layout coordinate for the debug protocol: the exact value, with
/// the trailing `.0` dropped so whole pixels stay readable.
pub(super) fn fmt_px(v: f32) -> String {
    if (v - v.round()).abs() < 0.001 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.3}", v)
    }
}

pub(super) fn animated_images_json(doc: &Document, viewport_h: f32) -> String {
    fn hidden_by_style(node: &crate::WebCore) -> bool {
        matches!(node.style.box_.display, Display::None)
            || !node.style.text.visibility
            || node.style.effects.opacity <= 0.0
    }

    fn interval(node: &crate::WebCore, scroll_y: f32) -> (f32, f32) {
        let r = node.layout.margin_rect;
        if matches!(node.style.box_.position, Position::Fixed) {
            (scroll_y + r.y, scroll_y + r.y + r.h)
        } else {
            (r.y, r.y + r.h)
        }
    }

    fn child_clip(
        node: &crate::WebCore,
        scroll_y: f32,
        clip_top: f32,
        clip_bottom: f32,
    ) -> (f32, f32) {
        if matches!(
            node.style.box_.overflow_y,
            Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
        ) {
            let r = node.layout.content_rect;
            if r.h <= 0.0 {
                return (1.0, 0.0);
            }
            let (top, bottom) = if matches!(node.style.box_.position, Position::Fixed) {
                (scroll_y + r.y, scroll_y + r.y + r.h)
            } else {
                (r.y, r.y + r.h)
            };
            (clip_top.max(top), clip_bottom.min(bottom))
        } else {
            (clip_top, clip_bottom)
        }
    }

    fn walk(
        node: &crate::WebCore,
        scroll_y: f32,
        viewport_h: f32,
        inherited_visible: bool,
        clip_top: f32,
        clip_bottom: f32,
        out: &mut Vec<String>,
    ) {
        let visible_branch = inherited_visible && !hidden_by_style(node);
        let (top, bottom) = interval(node, scroll_y);
        let r = node.layout.margin_rect;
        if let Some(animated) = node.animated_image.as_ref() {
            let visible = visible_branch
                && r.w > 0.0
                && r.h > 0.0
                && bottom >= scroll_y
                && top <= scroll_y + viewport_h
                && bottom >= clip_top
                && top <= clip_bottom;
            let src = node
                .attributes
                .get("src")
                .or_else(|| node.attributes.get("data-src"))
                .map(|s| s.as_str())
                .unwrap_or("");
            let class = node
                .attributes
                .get("class")
                .map(|s| s.as_str())
                .unwrap_or("");
            out.push(format!(
                r#"{{"nid":{},"tag":{},"class":{},"src":{},"visible":{},"frames":{},"frame":{},"x":{},"y":{},"w":{},"h":{},"clip_top":{},"clip_bottom":{}}}"#,
                node.node_id,
                dbg_json_escape(&node.tag),
                dbg_json_escape(class),
                dbg_json_escape(src),
                visible,
                animated.frames.len(),
                node.animated_image_frame,
                fmt_px(r.x),
                fmt_px(r.y),
                fmt_px(r.w),
                fmt_px(r.h),
                fmt_px(clip_top),
                fmt_px(clip_bottom)
            ));
        }
        if !visible_branch {
            return;
        }
        let (child_clip_top, child_clip_bottom) = child_clip(node, scroll_y, clip_top, clip_bottom);
        if child_clip_bottom < child_clip_top {
            return;
        }
        for child in &node.children {
            walk(
                child,
                scroll_y,
                viewport_h,
                visible_branch,
                child_clip_top,
                child_clip_bottom,
                out,
            );
        }
    }

    let mut items = Vec::new();
    walk(
        &doc.root,
        doc.scroll_y,
        viewport_h,
        true,
        doc.scroll_y,
        doc.scroll_y + viewport_h,
        &mut items,
    );
    let visible = items
        .iter()
        .filter(|item| item.contains(r#""visible":true"#))
        .count();
    format!(
        r#"{{"ok":true,"count":{},"visible":{},"items":[{}]}}"#,
        items.len(),
        visible,
        items.join(",")
    )
}

pub(super) fn image_states_json(doc: &Document, limit: usize) -> String {
    fn walk(node: &crate::WebCore, out: &mut Vec<String>, limit: usize) {
        if out.len() >= limit {
            return;
        }
        let has_element_image = node.image_data.is_some();
        let has_background = node.has_background_image(None);
        let has_mask = node
            .mask_images
            .as_ref()
            .and_then(|images| images.first.as_ref())
            .is_some();
        let is_image_like = node.has_css_replacement_image() || node.is_image_element()
            || node.tag == "video"
            || has_element_image
            || has_background
            || has_mask
            || !node.style.background.background_image_url.is_empty()
            || !node.style.rare().mask_image_url.is_empty();
        if is_image_like {
            let r = node.layout.border_rect;
            let native_requests = if node.owns_native_image_request() {
                serde_json::json!({
                    "current_src":node.native_image_current_source(),
                    "complete":node.native_image_complete(),
                    "current_state":node.native_image_current_state().as_str(),
                    "pending":node.native_image_requests.as_ref().and_then(|requests| requests.pending.as_ref()).map(|pending|
                        serde_json::json!({"source":pending.metadata.url.as_ref(),
                            "state":pending.metadata.state.as_str(),"dimensions":pending.dimensions})),
                }).to_string()
            } else { "null".to_owned() };
            let content_image = if node.has_css_replacement_image() {
                let state = node.current_content_image();
                let descriptor = crate::types::checked_content_image(node);
                let source = state.map(|state| state.source.as_ref())
                    .or_else(|| descriptor.as_ref().and_then(|value| value.image.as_ref())
                        .map(|image| image.url.as_ref())).unwrap_or("");
                let status = match state.map(|state| state.status) {
                    Some(crate::types::ContentImageStatus::Ready) => "ready",
                    Some(crate::types::ContentImageStatus::Failed) => "failed",
                    _ => "pending",
                };
                let (width, height) = state.map_or((0.0, 0.0), |state| state.natural_dimensions());
                serde_json::json!({"source":source,"source_resolved":state.is_some(),
                    "state":status,"natural_size":[width,height],
                    "has_pixels":state.is_some_and(|state| state.has_pixels()),
                    "has_svg":state.is_some_and(|state| state.svg_document.is_some()),
                    "buffer_size":state.map_or([0,0], |state| [state.image_data_width,state.image_data_height]),
                    "bytes":state.and_then(|state| state.image_data.as_ref()).map_or(0, |data| data.len())
                }).to_string()
            } else { "null".to_owned() };
            let src = if !node.resolved_src.is_empty() {
                node.resolved_src.as_str()
            } else {
                node.attributes
                    .get("src")
                    .or_else(|| node.attributes.get("poster"))
                    .or_else(|| node.attributes.get("data-src"))
                    .map(|s| s.as_str())
                    .unwrap_or("")
            };
            out.push(format!(
                concat!(
                    r#"{{"nid":{},"tag":{},"class":{},"src":{},"srcset":{},"#,
                    r#""element_loaded":{},"element_size":[{},{}],"element_bytes":{},"#,
                    r#""element_fallback":{},"element_failed":{},"buffer_size":[{},{}],"#,
                    r#""background_url":{},"background_loaded":{},"background_size":[{},{}],"#,
                    r#""mask_url":{},"mask_loaded":{},"mask_size":[{},{}],"#,
                    r#""content_image":{},"native_requests":{},"rect":[{},{},{},{}]}}"#
                ),
                node.node_id,
                dbg_json_escape(&node.tag),
                dbg_json_escape(
                    node.attributes
                        .get("class")
                        .map(String::as_str)
                        .unwrap_or("")
                ),
                dbg_json_escape(src),
                dbg_json_escape(
                    node.attributes
                        .get("srcset")
                        .map(String::as_str)
                        .unwrap_or("")
                ),
                has_element_image,
                node.image_width,
                node.image_height,
                node.image_data.as_ref().map(|d| d.len()).unwrap_or(0),
                node.image_is_fallback,
                node.image_load_failed,
                node.image_data_width,
                node.image_data_height,
                dbg_json_escape(&node.style.background.background_image_url),
                has_background,
                node.bg_image_width,
                node.bg_image_height,
                dbg_json_escape(&node.style.rare().mask_image_url),
                has_mask,
                node.mask_images
                    .as_ref()
                    .and_then(|images| images.first.as_ref())
                    .map_or(0, |image| image.width),
                node.mask_images
                    .as_ref()
                    .and_then(|images| images.first.as_ref())
                    .map_or(0, |image| image.height),
                content_image,
                native_requests,
                fmt_px(r.x),
                fmt_px(r.y),
                fmt_px(r.w),
                fmt_px(r.h)
            ));
        }
        for child in &node.children {
            walk(child, out, limit);
            if out.len() >= limit {
                break;
            }
        }
    }

    let mut items = Vec::new();
    walk(&doc.root, &mut items, limit);
    let errors: Vec<String> = doc
        .image_load_errors
        .iter()
        .rev()
        .take(limit)
        .map(|(path, target, url, error)| {
            format!(
                r#"{{"path":{},"target":"{:?}","url":{},"error":{}}}"#,
                dbg_json_escape(&format!("{path:?}")),
                target,
                dbg_json_escape(url),
                dbg_json_escape(error)
            )
        })
        .collect();
    format!(
        r#"{{"ok":true,"count":{},"errors":{},"pending_channel":{},"in_flight":{},"images":[{}],"load_errors":[{}]}}"#,
        items.len(),
        doc.image_load_errors.len(),
        doc.pending_images.is_some(),
        doc.images_in_flight
            .load(std::sync::atomic::Ordering::SeqCst),
        items.join(","),
        errors.join(",")
    )
}

pub(super) fn animations_json(doc: &Document, viewport_h: f32) -> String {
    let mut items = Vec::new();
    // Include owners not sampled yet without inventing a property value. Use
    // the same document-space paint bounds as frame damage and render culling.
    let mut overrides = doc.animation_overrides.clone();
    for state in &doc.active_animations {
        overrides.entry(state.element_id).or_default();
    }
    let mut paint_bounds = std::collections::HashMap::<u32, Rect>::new();
    for (id, rect) in crate::renderer::animation_override_rects_for_document(
        doc, &overrides, doc.viewport_w, viewport_h,
    ) {
        paint_bounds.entry(id).and_modify(|bounds| {
            let x = bounds.x.min(rect.x);
            let y = bounds.y.min(rect.y);
            *bounds = Rect::new(x, y, bounds.right().max(rect.right()) - x,
                bounds.bottom().max(rect.bottom()) - y);
        }).or_insert(rect);
    }
    for state in &doc.active_animations {
        let props = doc
            .stylesheet
            .keyframes
            .get(&state.animation.name)
            .map(|stops| {
                let mut props = Vec::<String>::new();
                for stop in stops.iter() {
                    for (prop, _) in &stop.properties {
                        if !props.iter().any(|p| p == prop) {
                            props.push(prop.clone());
                        }
                    }
                }
                props
            })
            .unwrap_or_default();
        let node = doc.get_box_by_id(state.element_id);
        let tag = node.map(|n| n.tag.as_str()).unwrap_or("");
        let rect = paint_bounds.get(&state.element_id).copied().unwrap_or_default();
        let current: Vec<String> = doc
            .animation_overrides_for(state.element_id)
            .map(|props| {
                props
                    .iter()
                    .map(|(name, value)| {
                        format!("{}:{}", dbg_json_escape(name), dbg_json_escape(value))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let visible = node.is_some_and(|n| {
            !matches!(n.style.box_.display, Display::None)
                && n.style.text.visibility
                && n.style.effects.opacity > 0.0
                && rect.w > 0.0
                && rect.h > 0.0
                && rect.x + rect.w >= doc.scroll_x
                && rect.x <= doc.scroll_x + doc.viewport_w
                && rect.y + rect.h >= doc.scroll_y
                && rect.y <= doc.scroll_y + viewport_h
        });
        items.push(format!(
            r#"{{"nid":{},"tag":{},"name":{},"visible":{},"x":{},"y":{},"w":{},"h":{},"duration_ms":{},"delay_ms":{},"iterations":{},"infinite":{},"paused":{},"properties":[{}],"current":{{{}}}}}"#,
            state.element_id,
            dbg_json_escape(tag),
            dbg_json_escape(&state.animation.name),
            visible,
            fmt_px(rect.x),
            fmt_px(rect.y),
            fmt_px(rect.w),
            fmt_px(rect.h),
            state.animation.duration_ms,
            state.animation.delay_ms,
            serde_json::json!(state.animation.iteration_count),
            state.animation.iteration_count == f32::INFINITY,
            state.animation.play_state_paused,
            props
                .iter()
                .map(|p| dbg_json_escape(p))
                .collect::<Vec<_>>()
                .join(","),
            current.join(",")
        ));
    }
    let mut transition_properties = std::collections::BTreeMap::<&str, (usize, Vec<String>)>::new();
    for state in doc.transition_states.values().flatten() {
        let entry = transition_properties.entry(state.property.as_str()).or_default();
        entry.0 += 1;
        let sample = format!("{} -> {}", state.from_value, state.to_value);
        if entry.1.len() < 4 && !entry.1.contains(&sample) { entry.1.push(sample); }
    }
    format!(
        r#"{{"ok":true,"needs_frame":{},"active":{},"transitions":{},"transition_properties":{},"items":[{}]}}"#,
        doc.needs_animation_frame,
        doc.active_animations.len(),
        doc.transition_states.len(),
        serde_json::json!(transition_properties),
        items.join(",")
    )
}

#[cfg(test)]
mod animation_report_tests {
    #[test]
    fn animation_report_fixed_sticky_visibility_uses_painted_document_bounds() {
        for position in ["fixed", "sticky"] {
            let html = format!("<!doctype html><style>html,body{{margin:0}}@keyframes spin{{to{{transform:rotate(1turn)}}}}#host{{position:{position};top:8px;width:200px;height:40px}}#arc{{width:16px;height:16px;animation:spin 1s linear infinite}}</style><div style='height:200px'></div><header id=host><div id=arc></div></header><div style='height:900px'></div>");
            let mut doc = crate::Renderer::new().load_html_vp(&html, 200.0, 120.0);
            let id = doc.get_element_by_id("arc").unwrap();
            doc.animation_overrides.insert(id, vec![("transform".into(), "rotate(45deg)".into())]);
            for scroll in [500.0, 220.0, 500.0] {
                doc.scroll_y = scroll;
                let report: serde_json::Value = serde_json::from_str(
                    &super::animations_json(&doc, 120.0)).unwrap();
                let item = report["items"].as_array().unwrap().iter()
                    .find(|item| item["nid"] == id).unwrap();
                assert_eq!(item["visible"], true, "{position}, scroll={scroll}");
                assert!(item["y"].as_f64().unwrap() > 100.0);
            }
        }
    }

    #[test]
    fn animation_report_serializes_infinite_and_fractional_iterations_as_valid_json() {
        let mut doc = crate::parse_html("<!doctype html><style>@keyframes pulse{to{opacity:.5}}#infinite{animation:pulse 2s infinite}#finite{animation:pulse 2s 2.5}</style><div id=infinite></div><div id=finite></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 240.0);
        let report: serde_json::Value = serde_json::from_str(&super::animations_json(&doc, 160.0)).unwrap();
        let items = report["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let infinite = items.iter().find(|item| item["nid"] == doc.get_element_by_id("infinite").unwrap()).unwrap();
        assert!(infinite["iterations"].is_null());
        assert_eq!(infinite["infinite"], true);
        let finite = items.iter().find(|item| item["nid"] == doc.get_element_by_id("finite").unwrap()).unwrap();
        assert_eq!(finite["iterations"], 2.5);
        assert_eq!(finite["infinite"], false);
    }
}

pub(super) fn display_list_stats_json(
    list: &crate::renderer::display_list::DisplayList,
    paint_band: Option<(f32, f32)>,
    viewport_w: f32,
    doc_h: f32,
) -> String {
    let mut fills = 0usize;
    let mut borders = 0usize;
    let mut text = 0usize;
    let mut images = 0usize;
    let mut clips = 0usize;
    let mut clip_paths = 0usize;
    let mut transforms = 0usize;
    let mut layers = 0usize;
    let mut masks = 0usize;
    let mut opacity_layers = 0usize;
    let mut filter_layers = 0usize;
    let mut blend_layers = 0usize;
    let mut fixed_boundaries = 0usize;
    for cmd in list.commands.iter().chain(list.fixed_commands.iter()) {
        match cmd {
            PaintCmd::FillRect { .. } => fills += 1,
            PaintCmd::Border { .. } | PaintCmd::BorderImage { .. } => borders += 1,
            PaintCmd::Text { .. } => text += 1,
            PaintCmd::Image { .. }
            | PaintCmd::BackgroundImage { .. }
            | PaintCmd::ListMarker { image: Some(_), .. } => images += 1,
            PaintCmd::PushClip { .. } => clips += 1,
            PaintCmd::PushClipPath { .. } | PaintCmd::PushClipSvgPath { .. } => clip_paths += 1,
            PaintCmd::PushTransform { .. } => transforms += 1,
            PaintCmd::PushOpacity { .. } => {
                layers += 1;
                opacity_layers += 1;
            }
            PaintCmd::PushFilter { .. } => {
                layers += 1;
                filter_layers += 1;
            }
            PaintCmd::PushBlendMode { .. } => {
                layers += 1;
                blend_layers += 1;
            }
            PaintCmd::PushMask { .. } => masks += 1,
            PaintCmd::BeginFixedPosition => fixed_boundaries += 1,
            _ => {}
        }
    }
    let segmented = (fixed_boundaries > 0).then(|| {
        crate::renderer::compositor::PaintSegments::from_display_list(list, viewport_w, doc_h)
            .is_some()
    });
    let band_json = paint_band
        .map(|(top, bottom)| format!(r#","paint_top":{top:.1},"paint_bottom":{bottom:.1}"#))
        .unwrap_or_default();
    format!(
        r#"{{"ok":true,"commands":{},"fixed_commands":{},"fixed_boundaries":{},"segmented":{},"fills":{},"borders":{},"text":{},"images":{},"clips":{},"clip_paths":{},"transforms":{},"layers":{},"opacity_layers":{},"filter_layers":{},"blend_layers":{},"masks":{}{}}}"#,
        list.commands.len(),
        list.fixed_commands.len(),
        fixed_boundaries,
        segmented.map_or("null", |value| if value { "true" } else { "false" }),
        fills,
        borders,
        text,
        images,
        clips,
        clip_paths,
        transforms,
        layers,
        opacity_layers,
        filter_layers,
        blend_layers,
        masks,
        band_json
    )
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ProcessMemoryStats {
    pub(super) rss_bytes: u64,
    pub(super) vsz_bytes: u64,
}

pub(super) fn process_memory_stats() -> Option<ProcessMemoryStats> {
    let pid = std::process::id().to_string();
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=,vsz=", "-p", &pid])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let mut parts = text.split_whitespace();
    let rss_kib = parts.next()?.parse::<u64>().ok()?;
    let vsz_kib = parts.next()?.parse::<u64>().ok()?;
    Some(ProcessMemoryStats {
        rss_bytes: rss_kib.saturating_mul(1024),
        vsz_bytes: vsz_kib.saturating_mul(1024),
    })
}

pub(super) fn append_cmd_ms(result: String, started: std::time::Instant) -> String {
    let ms = started.elapsed().as_micros() as f64 / 1000.0;
    if result.ends_with('}') {
        format!(
            "{}{}\"cmd_ms\":{:.2}}}",
            &result[..result.len() - 1],
            if result.len() > 2 { "," } else { "" },
            ms
        )
    } else {
        result
    }
}

pub(super) fn dispatch_view_input_command(
    view: &mut crate::BrowserView,
    cmd: &str,
    line: &str,
    width: f32,
    height: f32,
) -> String {
    match cmd {
        "scroll-metrics" => {
            let Some(selector) = dbg_json_str(line, "selector") else {
                return r#"{"ok":false,"error":"scroll-metrics needs selector"}"#.into();
            };
            let Some(doc) = view.document() else {
                return r#"{"ok":false,"error":"no document"}"#.into();
            };
            let elements: Vec<_> = dbg_query_ids(&doc, &selector).into_iter().map(|id| serde_json::json!({
                "node_id": id,
                "clientWidth": doc.client_width(id), "clientHeight": doc.client_height(id),
                "scrollWidth": doc.element_scroll_width(id), "scrollHeight": doc.element_scroll_height(id),
                "scrollLeft": doc.element_scroll_left(id), "scrollTop": doc.element_scroll_top(id),
            })).collect();
            serde_json::json!({"ok":true, "count":elements.len(), "elements":elements,
                "layout_generation":doc.layout_generation, "style_dirty":doc.style_dirty}).to_string()
        }
        // Separate phases exercise the same drag/selection path as native input.
        "pointer" => {
            let (Some(x), Some(y)) = (dbg_json_num(line, "x"), dbg_json_num(line, "y")) else {
                return r#"{"ok":false,"error":"pointer needs x,y and phase: down, move or up"}"#.into();
            };
            let phase = dbg_json_str(line, "phase").unwrap_or_default();
            let changed = match phase.as_str() {
                "move" => view.handle_mouse_move(x, y),
                "down" | "up" => view.handle_mouse_button_with_modifiers(
                    if phase == "down" { crate::dom::HtmlEventType::MouseDown } else { crate::dom::HtmlEventType::MouseUp },
                    x, y, dbg_json_num(line, "button").unwrap_or(0.0) as u8,
                    dbg_json_bool(line, "ctrl").unwrap_or(false),
                    dbg_json_bool(line, "shift").unwrap_or(false),
                    dbg_json_bool(line, "alt").unwrap_or(false),
                    dbg_json_bool(line, "meta").unwrap_or(false),
                ),
                _ => return r#"{"ok":false,"error":"invalid pointer phase"}"#.into(),
            };
            let selection = view.document().map(|doc| {
                doc.editor.selection_segments(&doc.root).into_iter().map(|(id, start, end)| {
                    let text = doc.get_node(id).map(crate::layout::inline_layout::collect_flat_text).unwrap_or_default();
                    serde_json::json!({"node_id":id,"start":start,"end":end,"text":text.get(start..end)})
                }).collect::<Vec<_>>()
            }).unwrap_or_default();
            serde_json::json!({"ok":true,"changed":changed,"selection":selection}).to_string()
        }
        "wheel" => {
            if let (Some(x), Some(y)) = (dbg_json_num(line, "x"), dbg_json_num(line, "y")) {
                view.handle_mouse_move(x as f32, y as f32);
            }
            let dx = dbg_json_num(line, "dx").unwrap_or(0.0) as f32;
            let dy = dbg_json_num(line, "dy").unwrap_or(0.0) as f32;
            let changed = view.handle_wheel(dx, dy);
            format!(
                r#"{{"ok":true,"changed":{},"scroll_y":{}}}"#,
                changed,
                view.scroll_y()
            )
        }
        "scroll-request" => {
            use crate::dom::api::{ScrollBehavior, ScrollToOptions};
            let behavior = match dbg_json_str(line, "behavior").as_deref().unwrap_or("auto") {
                "auto" => ScrollBehavior::Auto,
                "instant" => ScrollBehavior::Instant,
                "smooth" => ScrollBehavior::Smooth,
                _ => return r#"{"ok":false,"error":"invalid scroll behavior"}"#.into(),
            };
            let options = ScrollToOptions {
                left: dbg_json_num(line, "left").map(|v| v as f32),
                top: dbg_json_num(line, "top").map(|v| v as f32),
                behavior,
            };
            let relative = dbg_json_bool(line, "relative").unwrap_or(false);
            let changed = if let Some(selector) = dbg_json_str(line, "selector") {
                let id = view
                    .document()
                    .and_then(|doc| doc.query_selector(&selector));
                let Some(id) = id else {
                    return r#"{"ok":false,"error":"no matching scroll element"}"#.into();
                };
                if relative {
                    view.scroll_element_by_with_options(id, options)
                } else {
                    view.scroll_element_to_with_options(id, options)
                }
            } else if relative {
                view.scroll_by_with_options(options)
            } else {
                view.scroll_to_with_options(options)
            };
            format!(
                r#"{{"ok":true,"changed":{changed},"scroll_y":{}}}"#,
                view.scroll_y()
            )
        }
        "screenshot" => {
            let path = dbg_json_str(line, "out").unwrap_or_else(|| "snapshot.png".to_string());
            let scale = dbg_json_num(line, "scale")
                .map(|v| v.clamp(0.25, 4.0) as f32)
                .unwrap_or(1.0);
            let phys_w = (width * scale).ceil().max(1.0) as u32;
            let phys_h = (height * scale).ceil().max(1.0) as u32;
            let Some(mut pm) = tiny_skia::Pixmap::new(phys_w, phys_h) else {
                return r#"{"ok":false,"error":"pixmap failed"}"#.to_string();
            };
            pm.fill(tiny_skia::Color::WHITE);
            view.resize(width, height);
            view.paint_into(&mut pm, 0, 0, scale);
            match pm.save_png(&path) {
                Ok(_) => format!(
                    r#"{{"ok":true,"path":"{}","width":{},"height":{},"scale":{}}}"#,
                    path, phys_w, phys_h, scale
                ),
                Err(e) => format!(r#"{{"ok":false,"error":"{}"}}"#, e),
            }
        }
        "scroll" => {
            let changed;
            if let Some(y) = dbg_json_num(line, "y") {
                changed = view.scroll_to(0.0, y as f32);
            } else {
                let dx = dbg_json_num(line, "dx").unwrap_or(0.0) as f32;
                let dy = dbg_json_num(line, "dy").unwrap_or(0.0) as f32;
                changed = view.scroll_by(dx, dy);
            }
            let x = view.document().map_or(0.0, |doc| doc.scroll_x);
            format!(
                r#"{{"ok":true,"changed":{},"scroll_x":{:.0},"scroll_y":{:.0}}}"#,
                changed,
                x,
                view.scroll_y()
            )
        }
        "click" => {
            let coords = if let Some(sel) = dbg_json_str(line, "selector") {
                view.document()
                    .as_deref()
                    .and_then(|doc| dbg_selector_center(doc, &sel))
                    .ok_or_else(|| {
                        format!(
                            r#"{{"ok":false,"error":"no element matches {}"}}"#,
                            dbg_json_escape(&sel)
                        )
                    })
            } else if let (Some(x), Some(y)) = (dbg_json_num(line, "x"), dbg_json_num(line, "y")) {
                Ok((x, y))
            } else {
                return r#"{"ok":false,"error":"click needs x,y or selector"}"#.to_string();
            };
            let (x, y) = match coords {
                Ok(c) => c,
                Err(e) => return e,
            };
            for kind in [
                crate::dom::HtmlEventType::MouseDown,
                crate::dom::HtmlEventType::MouseUp,
            ] {
                view.handle_mouse_button_with_modifiers(
                    kind,
                    x,
                    y,
                    0,
                    dbg_json_bool(line, "ctrl").unwrap_or(false),
                    dbg_json_bool(line, "shift").unwrap_or(false),
                    dbg_json_bool(line, "alt").unwrap_or(false),
                    dbg_json_bool(line, "meta").unwrap_or(false),
                );
            }
            format!(r#"{{"ok":true,"x":{:.0},"y":{:.0}}}"#, x, y)
        }
        "hover" => {
            let coords = if let Some(sel) = dbg_json_str(line, "selector") {
                view.document()
                    .as_deref()
                    .and_then(|doc| dbg_selector_center(doc, &sel))
                    .ok_or_else(|| {
                        format!(
                            r#"{{"ok":false,"error":"no element matches {}"}}"#,
                            dbg_json_escape(&sel)
                        )
                    })
            } else if let (Some(x), Some(y)) = (dbg_json_num(line, "x"), dbg_json_num(line, "y")) {
                Ok((x, y))
            } else {
                return r#"{"ok":false,"error":"hover needs x,y or selector"}"#.to_string();
            };
            let (x, y) = match coords {
                Ok(c) => c,
                Err(e) => return e,
            };
            let changed = view.handle_mouse_move(x, y);
            format!(r#"{{"ok":true,"changed":{}}}"#, changed)
        }
        "type" => match dbg_json_str(line, "text") {
            Some(text) => {
                let mut any = false;
                for ch in text.chars() {
                    any |= view.handle_key(
                        crate::dom::HtmlEventType::KeyDown,
                        ch as u32,
                        Some(ch),
                        false,
                        false,
                        false,
                        false,
                    );
                }
                format!(r#"{{"ok":true,"typed":{}}}"#, any)
            }
            None => r#"{"ok":false,"error":"type needs text"}"#.to_string(),
        },
        "key" => dbg_send_key(view, line),
        "cancel-input" => serde_json::json!({"ok":true,"changed":view.cancel_input()}).to_string(),
        "inspect-mode" => {
            let on = dbg_json_str(line, "on")
                .map(|v| !matches!(v.as_str(), "false" | "0"))
                .or_else(|| dbg_json_num(line, "on").map(|v| v != 0.0))
                .unwrap_or(true);
            view.set_inspect_mode(on);
            format!(r#"{{"ok":true,"inspect_mode":{}}}"#, on)
        }
        "resize" => {
            view.resize(width, height);
            r#"{"ok":true}"#.to_string()
        }
        "bench-progressive" => match view.benchmark_progressive_layout() {
            Some((full, above)) => format!(
                r#"{{"ok":true,"full_ms":{:.1},"above_fold_ms":{:.1}}}"#,
                full, above
            ),
            None => r#"{"ok":false,"error":"no document"}"#.to_string(),
        },
        "bench-render" => {
            let scale = dbg_json_num(line, "scale")
                .map(|v| v.clamp(0.25, 4.0) as f32)
                .unwrap_or(1.0);
            let dy = dbg_json_num(line, "dy").unwrap_or(500.0) as f32;
            let phys_w = (width * scale).ceil().max(1.0) as u32;
            let phys_h = (height * scale).ceil().max(1.0) as u32;
            let Some(mut pm) = tiny_skia::Pixmap::new(phys_w, phys_h) else {
                return r#"{"ok":false,"error":"pixmap failed"}"#.to_string();
            };
            let original_y = view.scroll_y();
            let t0 = std::time::Instant::now();
            view.paint_into(&mut pm, 0, 0, scale);
            let first = t0.elapsed().as_micros() as f64 / 1000.0;
            view.scroll_by(0.0, dy);
            let t1 = std::time::Instant::now();
            view.paint_into(&mut pm, 0, 0, scale);
            let scrolled = t1.elapsed().as_micros() as f64 / 1000.0;
            let t2 = std::time::Instant::now();
            view.paint_into(&mut pm, 0, 0, scale);
            let cached = t2.elapsed().as_micros() as f64 / 1000.0;
            view.scroll_to(0.0, original_y);
            format!(
                r#"{{"ok":true,"first_ms":{:.1},"scroll_ms":{:.1},"cached_ms":{:.1},"width":{},"height":{},"scale":{}}}"#,
                first, scrolled, cached, phys_w, phys_h, scale
            )
        }
        _ => r#"{"ok":false,"error":"unsupported browser command"}"#.to_string(),
    }
}

pub(super) fn dispatch_view_command(
    view: &mut crate::BrowserView,
    width: f32,
    height: f32,
    line: &str,
    _cache_dir: &Option<String>,
    chrome_port: u16,
) -> String {
    let cmd_start = std::time::Instant::now();
    view.drive_headless_idle();
    reset_debug_query_memo();
    let cmd = dbg_json_str(line, "cmd").unwrap_or_default();
    if cmd == "profile" {
        if let Some(enabled) = dbg_json_bool(line, "group_raster_diagnostics") {
            if !crate::profile::set_group_raster_diagnostics(enabled) {
                return r#"{"ok":false,"error":"group raster diagnostics require --profile"}"#.into();
            }
        }
        if dbg_json_bool(line, "reset").unwrap_or(false) {
            crate::profile::reset();
        }
        return append_cmd_ms(
            profile_json(dbg_json_num(line, "limit").unwrap_or(20.0) as usize),
            cmd_start,
        );
    }
    if cmd == "navigate" {
        let result = if let Some(new_url) = dbg_json_str(line, "url") {
            let new_url = normalize_url(new_url);
            crate::profile::reset();
            view.navigate(new_url.clone());
            format!(r#"{{"ok":true,"url":"{}"}}"#, view.url())
        } else {
            r#"{"ok":false,"error":"need url"}"#.to_string()
        };
        return append_cmd_ms(result, cmd_start);
    }
    if matches!(
        cmd.as_str(),
        "screenshot"
            | "scroll"
            | "scroll-request"
            | "scroll-metrics"
            | "click"
            | "pointer"
            | "hover"
            | "type"
            | "key"
            | "cancel-input"
            | "inspect-mode"
            | "resize"
            | "bench-progressive"
            | "bench-render"
    ) {
        return append_cmd_ms(
            dispatch_view_input_command(view, &cmd, line, width, height),
            cmd_start,
        );
    }

    let Some((mut document, renderer)) = view.document_and_renderer_mut() else {
        return r#"{"ok":false,"error":"no document"}"#.to_string();
    };
    let doc = &mut *document;
    let result = match cmd.as_str() {
        "step" | "tick" => {
            let ms = dbg_json_num(line, "ms").unwrap_or(100.0);
            if ms > 0.0 {
                std::thread::sleep(std::time::Duration::from_millis(ms as u64));
            }
            renderer.layout_engine().viewport_h = height;
            renderer.layout_engine().layout(doc, width);
            renderer.invalidate_display_list();
            format!(r#"{{"ok":true,"ms":{}}}"#, ms)
        }
        "control-state" => {
            dbg_control_state(doc, &dbg_json_str(line, "selector").unwrap_or_default())
        }
        "find" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let nodes = crate::dom::query_selector_all(&doc.root, &sel);
            let items: Vec<String> = nodes
                .iter()
                .map(|n| {
                    let b = n.layout.border_rect;
                    format!(
                        r#"{{"node_id":{},"tag":"{}","id":"{}","class":"{}","x":{},"y":{},"w":{},"h":{}}}"#,
                        n.node_id,
                        n.tag,
                        n.attributes.get("id").unwrap_or(&String::new()),
                        n.attributes.get("class").unwrap_or(&String::new()),
                        // ⛔ Not `as i32`. Truncating the rect threw away the
                        // sub-pixel part, so a box at 38.7 reported 38 and every
                        // comparison against a browser — which rounds — was off by
                        // one for no reason. Layout works in fractional pixels;
                        // an inspector that hides them cannot be used to diff.
                        fmt_px(b.x),
                        fmt_px(b.y),
                        fmt_px(b.w),
                        fmt_px(b.h)
                    )
                })
                .collect();
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                items.len(),
                items.join(",")
            )
        }
        "height-dump" => {
            let limit = dbg_json_num(line, "limit").unwrap_or(40.0).max(1.0) as usize;
            dbg_height_dump_json(&doc.root, limit)
        }
        "display-list-stats" => {
            let band = crate::renderer::retained_paint_band_for_doc(doc, width, height);
            let paint_top = band.y;
            let paint_bottom = band.bottom();
            let list = build_display_list_viewport(
                &doc.root,
                width,
                height,
                doc.scroll_x,
                doc.scroll_y,
                paint_top,
                paint_bottom,
                0,
                0,
                &std::collections::HashSet::new(),
                &doc.base_url,
            );
            display_list_stats_json(
                &list,
                Some((paint_top, paint_bottom)),
                width,
                Document::scroll_height(&doc.root),
            )
        }
        "animated-images" => animated_images_json(doc, height),
        "image-states" => {
            let limit = dbg_json_num(line, "limit").unwrap_or(80.0).max(1.0) as usize;
            image_states_json(doc, limit)
        }
        "animations" => animations_json(doc, height),
        "paint-dump" => {
            let retained = dbg_json_bool(line, "retained").unwrap_or(false);
            let x = dbg_json_num(line, "x").unwrap_or(0.0);
            let y = dbg_json_num(line, "y").unwrap_or(0.0);
            let w = dbg_json_num(line, "w").unwrap_or(width);
            let h = dbg_json_num(line, "h").unwrap_or(height);
            let limit = dbg_json_num(line, "limit").unwrap_or(80.0).max(1.0) as usize;
            let qx2 = x + w.max(0.0);
            let qy2 = y + h.max(0.0);
            let Some(list) = paint_dump_list(doc, renderer, width, height, retained) else {
                return r#"{"ok":false,"error":"no retained display list"}"#.into();
            };
            let mut out = Vec::new();
            for (index, cmd) in list.commands.iter().enumerate() {
                if out.len() >= limit {
                    break;
                }
                // Sticky patch subtrees are recorded box-relative; query them
                // in that frame and report their recorded coordinates.
                let (ox, oy) = list.sticky_offset_at(index).unwrap_or((0.0, 0.0));
                let (x, y, qx2, qy2) = (x - ox, y - oy, qx2 - ox, qy2 - oy);
                match cmd {
                    PaintCmd::FillRect {
                        rect,
                        color,
                        radius,
                        radius_y,
                    } => {
                        if rect.x <= qx2
                            && rect.right() >= x
                            && rect.y <= qy2
                            && rect.bottom() >= y
                            && color.a > 0
                        {
                            out.push(format!(
                                r##"{{"kind":"fill","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","radius":[{:.1},{:.1},{:.1},{:.1}],"radius_y":[{:.1},{:.1},{:.1},{:.1}]}}"##,
                                rect.x, rect.y, rect.w, rect.h,
                                color.r, color.g, color.b, color.a,
                                radius[0], radius[1], radius[2], radius[3],
                                radius_y[0], radius_y[1], radius_y[2], radius_y[3]
                            ));
                        }
                    }
                    PaintCmd::Border {
                        rect,
                        widths,
                        colors,
                        styles,
                        ..
                    } => {
                        if rect.x <= qx2
                            && rect.right() >= x
                            && rect.y <= qy2
                            && rect.bottom() >= y
                            && widths.iter().any(|w| *w > 0.0)
                        {
                            out.push(format!(
                                r##"{{"kind":"border","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"widths":[{:.1},{:.1},{:.1},{:.1}],"colors":["#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}","#{:02x}{:02x}{:02x}{:02x}"],"styles":[{},{},{},{}]}}"##,
                                rect.x, rect.y, rect.w, rect.h,
                                widths[0], widths[1], widths[2], widths[3],
                                colors[0].r, colors[0].g, colors[0].b, colors[0].a,
                                colors[1].r, colors[1].g, colors[1].b, colors[1].a,
                                colors[2].r, colors[2].g, colors[2].b, colors[2].a,
                                colors[3].r, colors[3].g, colors[3].b, colors[3].a,
                                styles[0], styles[1], styles[2], styles[3]
                            ));
                        }
                    }
                    PaintCmd::Outline {
                        rect,
                        width,
                        color,
                        style,
                        offset,
                        ..
                    } => {
                        if rect.x <= qx2
                            && rect.right() >= x
                            && rect.y <= qy2
                            && rect.bottom() >= y
                            && *width > 0.0
                            && color.a > 0
                        {
                            out.push(format!(
                                r##"{{"kind":"outline","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"width":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","style":{},"offset":{:.1}}}"##,
                                rect.x, rect.y, rect.w, rect.h,
                                width,
                                color.r, color.g, color.b, color.a,
                                style,
                                offset
                            ));
                        }
                    }
                    // The selected copy of a phased selection repeats its text.
                    PaintCmd::Text { selection: Some(selection), .. }
                        if selection.phase == crate::renderer::display_list::SelectionPhase::Selected => {}
                    PaintCmd::Text {
                        x: tx,
                        y: ty,
                        text,
                        font_family,
                        font_size,
                        font_weight,
                        decoration,
                        letter_spacing,
                        word_spacing,
                        color,
                        ..
                    } => {
                        if *tx <= qx2 && *tx + 1200.0 >= x && *ty <= qy2 && *ty + *font_size >= y {
                            out.push(format!(
                                r#"{{"kind":"text","x":{:.1},"y":{:.1},"font":{},"size":{:.1},"weight":{},"letter_spacing":{:.3},"word_spacing":{:.3},"underline":{},"overline":{},"strikethrough":{},"decoration":{},"color":[{},{},{},{}],"text":{}}}"#,
                                tx,
                                ty,
                                dbg_json_escape(crate::types::CjkLocale::split_family(font_family).1),
                                font_size,
                                font_weight,
                                letter_spacing,
                                word_spacing,
                                decoration.underline,
                                decoration.overline,
                                decoration.strikethrough,
                                paint_dump_text_decoration(decoration),
                                color.r, color.g, color.b, color.a,
                                dbg_json_escape(&text.chars().take(120).collect::<String>())
                            ));
                        }
                    }
                    PaintCmd::TextShadow {
                        x: tx,
                        y: ty,
                        text,
                        font_family,
                        font_size,
                        ..
                    } => {
                        if *tx <= qx2 && *tx + 1200.0 >= x && *ty <= qy2 && *ty + *font_size >= y {
                            out.push(format!(
                                r#"{{"kind":"text-shadow","x":{:.1},"y":{:.1},"font":{},"size":{:.1},"text":{}}}"#,
                                tx,
                                ty,
                                dbg_json_escape(crate::types::CjkLocale::split_family(font_family).1),
                                font_size,
                                dbg_json_escape(&text.chars().take(120).collect::<String>())
                            ));
                        }
                    }
                    PaintCmd::BorderImage { rect, .. } => {
                        if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                            && let Some(json) = paint_dump_border_image_json(cmd) {
                            out.push(json);
                        }
                    }
                    PaintCmd::Image { rect, data } => {
                        if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                        {
                            let stats = paint_dump_image_stats_json(data);
                            out.push(format!(
                                r#"{{"kind":"image","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},{}}}"#,
                                rect.x, rect.y, rect.w, rect.h, stats
                            ));
                        }
                    }
                    PaintCmd::BackgroundImage {
                        container,
                        clip,
                        draw_w,
                        draw_h,
                        pos_x,
                        pos_y,
                        ..
                    } => {
                        if clip.x <= qx2 && clip.right() >= x && clip.y <= qy2 && clip.bottom() >= y
                        {
                            out.push(format!(
                                r#"{{"kind":"background-image","container":[{:.1},{:.1},{:.1},{:.1}],"clip":[{:.1},{:.1},{:.1},{:.1}],"draw_w":{:.1},"draw_h":{:.1},"pos_x":{:.1},"pos_y":{:.1}}}"#,
                                container.x, container.y, container.w, container.h,
                                clip.x, clip.y, clip.w, clip.h,
                                draw_w, draw_h, pos_x, pos_y
                            ));
                        }
                    }
                    PaintCmd::Gradient {
                        rect,
                        clip,
                        gradient_type,
                        angle,
                        stops,
                        ..
                    } => {
                        if clip.x <= qx2 && clip.right() >= x && clip.y <= qy2 && clip.bottom() >= y
                        {
                            out.push(format!(
                                r#"{{"kind":"gradient","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"clip":[{:.1},{:.1},{:.1},{:.1}],"gradient_type":{},"angle":{:.1},"stops":{},"resolved_stops":{}}}"#,
                                rect.x, rect.y, rect.w, rect.h,
                                clip.x, clip.y, clip.w, clip.h,
                                gradient_type, angle, stops.len(),
                                format!("[{}]", stops.iter().map(|(color, position)|
                                    format!(r#"{{"rgba":[{},{},{},{}],"position":{}}}"#, color.r, color.g, color.b, color.a, position)
                                ).collect::<Vec<_>>().join(","))
                            ));
                        }
                    }
                    PaintCmd::BoxShadow {
                        rect,
                        color,
                        offset_x,
                        offset_y,
                        blur,
                        spread,
                        inset,
                        ..
                    } => {
                        let sx = rect.x + offset_x - spread - blur * 4.0;
                        let sy = rect.y + offset_y - spread - blur * 4.0;
                        let sw = rect.w + spread * 2.0 + blur * 8.0;
                        let sh = rect.h + spread * 2.0 + blur * 8.0;
                        if sx <= qx2 && sx + sw >= x && sy <= qy2 && sy + sh >= y {
                            out.push(format!(
                                r##"{{"kind":"box-shadow","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"color":"#{:02x}{:02x}{:02x}{:02x}","offset_x":{:.1},"offset_y":{:.1},"blur":{:.1},"spread":{:.1},"inset":{}}}"##,
                                rect.x, rect.y, rect.w, rect.h,
                                color.r, color.g, color.b, color.a,
                                offset_x, offset_y, blur, spread, inset
                            ));
                        }
                    }
                    PaintCmd::BeginStackingContext { node_id, z_index } => {
                        out.push(format!(
                            r#"{{"kind":"begin-stacking-context","node_id":{},"z_index":{}}}"#,
                            node_id, z_index
                        ));
                    }
                    PaintCmd::EndStackingContext => {
                        out.push(r#"{"kind":"end-stacking-context"}"#.to_string());
                    }
                    PaintCmd::PushClip {
                        rect,
                        radius,
                        radius_y,
                    } => {
                        if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                        {
                            out.push(format!(
                                r#"{{"kind":"push-clip","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"radius":[{:.1},{:.1},{:.1},{:.1}],"radius_y":[{:.1},{:.1},{:.1},{:.1}]}}"#,
                                rect.x, rect.y, rect.w, rect.h,
                                radius[0], radius[1], radius[2], radius[3],
                                radius_y[0], radius_y[1], radius_y[2], radius_y[3]
                            ));
                        }
                    }
                    PaintCmd::PushClipPath { points, even_odd } => {
                        out.push(format!(
                            r#"{{"kind":"push-clip-path","points":{},"even_odd":{}}}"#,
                            points.len(),
                            even_odd
                        ));
                    }
                    PaintCmd::PushClipSvgPath {
                        path,
                        fill_rule,
                        origin,
                    } => {
                        out.push(format!(
                            r#"{{"kind":"push-clip-svg-path","segments":{},"fill_rule":"{:?}","x":{:.1},"y":{:.1}}}"#,
                            path.len(), fill_rule, origin.0, origin.1
                        ));
                    }
                    PaintCmd::PushTransform { node_id, transform } => {
                        out.push(format!(
                            r#"{{"kind":"push-transform","node_id":{},"matrix":[{:.4},{:.4},{:.4},{:.4},{:.1},{:.1}]}}"#,
                            node_id,
                            transform[0], transform[1], transform[2], transform[3],
                            transform[4], transform[5]
                        ));
                    }
                    PaintCmd::PopTransform => {
                        out.push(r#"{"kind":"pop-transform"}"#.to_string());
                    }
                    PaintCmd::PushOpacity { alpha } => {
                        out.push(format!(r#"{{"kind":"push-opacity","alpha":{:.3}}}"#, alpha));
                    }
                    PaintCmd::PushTextStroke { width, color, stroke_first } => {
                        out.push(format!(r#"{{"kind":"push-text-stroke","width":{},"color":[{},{},{},{}],"stroke_first":{}}}"#,
                            width, color.r, color.g, color.b, color.a, stroke_first));
                    }
                    PaintCmd::PopTextStroke => {
                        out.push(r#"{"kind":"pop-text-stroke"}"#.to_string());
                    }
                    PaintCmd::PushGlyphPaint { paint } => {
                        out.push(serde_json::json!({"kind":"push-glyph-paint",
                            "fill":paint.fill.map(|c|[c.r,c.g,c.b,c.a]),
                            "fill_opacity":paint.fill_opacity,
                            "stroke_layers":paint.strokes.as_ref().map(|s|s.len()),
                            "stroke_opacity":paint.stroke_opacity,"paint_order":paint.order.to_css(),
                            "pending_fill":paint.pending_fill,"pending_stroke":paint.pending_stroke,
                            "text_visibility":paint.text_visibility.as_ref().map(|visibility|
                                visibility.ranges.iter().map(|item|serde_json::json!({
                                    "start":item.range.start,"end":item.range.end,
                                    "allow_partial_cluster":item.allow_partial_cluster})).collect::<Vec<_>>())}).to_string());
                    }
                    PaintCmd::PopGlyphPaint => { out.push(r#"{"kind":"pop-glyph-paint"}"#.to_string()); }
                    PaintCmd::PopOpacity => {
                        out.push(r#"{"kind":"pop-opacity"}"#.to_string());
                    }
                    PaintCmd::PushFilter { filters } => {
                        out.push(format!(
                            r#"{{"kind":"push-filter","filters":{}}}"#,
                            filters.len()
                        ));
                    }
                    PaintCmd::PopFilter => {
                        out.push(r#"{"kind":"pop-filter"}"#.to_string());
                    }
                    PaintCmd::BackdropFilter { rect, filters, .. } => {
                        if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                        {
                            out.push(format!(
                                r#"{{"kind":"backdrop-filter","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"filters":{}}}"#,
                                rect.x, rect.y, rect.w, rect.h, filters.len()
                            ));
                        }
                    }
                    PaintCmd::PushMask { rect, data, .. } => {
                        if rect.x <= qx2 && rect.right() >= x && rect.y <= qy2 && rect.bottom() >= y
                        {
                            let (mw, mh) = data.dimensions();
                            out.push(format!(
                                r#"{{"kind":"push-mask","x":{:.1},"y":{:.1},"w":{:.1},"h":{:.1},"mask_w":{},"mask_h":{}}}"#,
                                rect.x, rect.y, rect.w, rect.h, mw, mh
                            ));
                        }
                    }
                    PaintCmd::PopMask => out.push(r#"{"kind":"pop-mask"}"#.to_string()),
                    PaintCmd::PushBlendMode { mode } => {
                        out.push(format!(r#"{{"kind":"push-blend-mode","mode":{}}}"#, mode));
                    }
                    PaintCmd::PopBlendMode => {
                        out.push(r#"{"kind":"pop-blend-mode"}"#.to_string());
                    }
                    PaintCmd::PopClip => out.push(r#"{"kind":"pop-clip"}"#.to_string()),
                    _ => {}
                }
            }
            format!(
                r#"{{"ok":true,"retained":{},"count":{},"commands":[{}]}}"#,
                retained,
                out.len(),
                out.join(",")
            )
        }
        "tree" => {
            let mut buf = String::new();
            fn dump(n: &crate::WebCore, buf: &mut String, depth: usize) {
                let indent = "  ".repeat(depth);
                let id = n
                    .attributes
                    .get("id")
                    .map(|v| format!("#{v}"))
                    .unwrap_or_default();
                let cls = n
                    .attributes
                    .get("class")
                    .map(|v| {
                        format!(
                            ".{}",
                            v.split_whitespace().take(2).collect::<Vec<_>>().join(".")
                        )
                    })
                    .unwrap_or_default();
                let c = n.layout.content_rect;
                if n.tag == "#text" {
                    let t: String = n.text.trim().chars().take(40).collect();
                    if !t.is_empty() {
                        buf.push_str(&format!("{indent}#text \"{t}\"\n"));
                    }
                } else {
                    buf.push_str(&format!(
                        "{indent}{}{}{} [{:?}] {:.0}x{:.0}\n",
                        n.tag, id, cls, n.style.box_.display, c.w, c.h
                    ));
                }
                for ch in &n.children {
                    dump(ch, buf, depth + 1);
                }
            }
            dump(&doc.root, &mut buf, 0);
            format!(r#"{{"ok":true,"tree":{}}}"#, dbg_json_escape(&buf))
        }
        "dom-tree" => {
            let nid = match dbg_json_nid(line) {
                Ok(nid) => nid,
                Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
            };
            let depth = dbg_json_num(line, "depth").unwrap_or(3.0) as usize;
            let root_node = if let Some(id) = nid {
                let Some(node) = doc.get_box_by_id(id) else {
                    return serde_json::json!({"ok":false,"error":"node not found"}).to_string();
                };
                node
            } else {
                &doc.root
            };
            fn tj(n: &crate::WebCore, d: usize, mx: usize) -> String {
                let cc = n
                    .children
                    .iter()
                    .filter(|c| !(c.tag == "#text" && c.text.trim().is_empty()))
                    .count();
                let tp = if n.tag == "#text" {
                    let t: String = n.text.trim().chars().take(60).collect();
                    format!(
                        r#","text":"{}""#,
                        t.replace('\\', "\\\\").replace('"', "\\\"")
                    )
                } else {
                    String::new()
                };
                let ch = if d < mx && cc > 0 {
                    let k: Vec<String> = n
                        .children
                        .iter()
                        .filter(|c| !(c.tag == "#text" && c.text.trim().is_empty()))
                        .map(|c| tj(c, d + 1, mx))
                        .collect();
                    format!(r#","children":[{}]"#, k.join(","))
                } else if cc > 0 {
                    format!(r#","child_count":{cc}"#)
                } else {
                    String::new()
                };
                let r = n.layout.content_rect;
                format!(
                    r#"{{"tag":"{}","id":"{}","class":"{}","nid":{},"rect":[{:.0},{:.0},{:.0},{:.0}]{},"count":{}{}}}"#,
                    n.tag,
                    n.attributes.get("id").unwrap_or(&String::new()),
                    n.attributes.get("class").unwrap_or(&String::new()),
                    n.node_id,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    tp,
                    cc,
                    ch
                )
            }
            format!(r#"{{"ok":true,"tree":{}}}"#, tj(root_node, 0, depth))
        }
        "inspect-node" => {
            let nid = match dbg_json_nid(line) {
                Ok(Some(nid)) => nid,
                Ok(None) => return serde_json::json!({"ok":false,"error":"nid is required"}).to_string(),
                Err(error) => return serde_json::json!({"ok":false,"error":error}).to_string(),
            };
            if let Some(n) = doc.get_box_by_id(nid) {
                let l = &n.layout;
                format!(
                    r#"{{"ok":true,"tag":"{}","id":"{}","class":"{}","nid":{},"display":"{:?}","position":"{:?}","top":"{:?}","bottom":"{:?}","margin":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"border":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"padding":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"content":{{"x":{:.1},"y":{:.1},"width":{:.1},"height":{:.1}}},"font_size":{:.1},"color":"{:02x}{:02x}{:02x}","bg":"{:02x}{:02x}{:02x}{:02x}","image":{{"width":{},"height":{},"bytes":{},"src":"{}"}}}}"#,
                    n.tag,
                    n.attributes.get("id").unwrap_or(&String::new()),
                    n.attributes.get("class").unwrap_or(&String::new()),
                    nid,
                    n.style.box_.display,
                    n.style.box_.position,
                    n.style.box_.top,
                    n.style.box_.bottom,
                    l.resolved_margin_top,
                    l.resolved_margin_right,
                    l.resolved_margin_bottom,
                    l.resolved_margin_left,
                    l.resolved_border_top,
                    l.resolved_border_right,
                    l.resolved_border_bottom,
                    l.resolved_border_left,
                    l.resolved_pad_top,
                    l.resolved_pad_right,
                    l.resolved_pad_bottom,
                    l.resolved_pad_left,
                    l.content_rect.x,
                    l.content_rect.y,
                    l.content_rect.w,
                    l.content_rect.h,
                    n.style.font_size_px(16.0, 16.0),
                    n.style.text.color.r,
                    n.style.text.color.g,
                    n.style.text.color.b,
                    n.style.background.background_color.r,
                    n.style.background.background_color.g,
                    n.style.background.background_color.b,
                    n.style.background.background_color.a,
                    n.image_width,
                    n.image_height,
                    n.image_data.as_ref().map(|d| d.len()).unwrap_or(0),
                    n.resolved_src.replace('"', "\\\"")
                )
            } else {
                format!(r#"{{"ok":false,"error":"node not found"}}"#)
            }
        }
        "chrome-screenshot" => {
            if chrome_port == 0 {
                return r#"{"ok":false,"error":"no --chrome"}"#.to_string();
            }
            let params = r#"{"format":"png"}"#;
            match cdp_send(chrome_port, "Page.captureScreenshot", params) {
                Ok(resp) => {
                    let path = dbg_json_str(line, "out")
                        .unwrap_or_else(|| "chrome_screenshot.png".to_string());
                    match decode_cdp_screenshot(&resp)
                        .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
                    {
                        Ok(()) => format!(r#"{{"ok":true,"path":{}}}"#, dbg_json_escape(&path)),
                        Err(error) => {
                            format!(r#"{{"ok":false,"error":{}}}"#, dbg_json_escape(&error))
                        }
                    }
                }
                Err(e) => format!(r#"{{"ok":false,"error":"{}"}}"#, e),
            }
        }
        // Ask BOTH engines for the same selector's geometry and report only
        // where they disagree.
        //
        // Everything needed for this was already here — a CDP transport and a
        // layout query — but nothing joined them, so comparing against a real
        // browser meant hand-writing a fixture with a `getBoundingClientRect`
        // script in it, dumping the DOM, and diffing the text by hand. One
        // command does it, and it scales to any page rather than only to
        // fixtures written for the purpose.
        "compare" => {
            if chrome_port == 0 {
                return r#"{"ok":false,"error":"no --chrome"}"#.to_string();
            }
            let sel = dbg_json_str(line, "selector").unwrap_or_else(|| "*".to_string());
            let tol: f32 = dbg_json_str(line, "tolerance")
                .and_then(|t| t.parse().ok())
                .unwrap_or(0.5);

            // Optional: put BOTH engines into the same hover state first, so a
            // menu that only exists while hovered can be compared at all. A
            // static diff cannot see a dropdown, which is exactly where the
            // interesting differences live.
            if let Some(hsel) = dbg_json_str(line, "hover") {
                // Chrome: ask the page where the target is, then send a real
                // mouse move there. JS cannot set `:hover`; the input event can.
                let find_js = format!(
                    "(()=>{{const e=document.querySelector({hsel:?});if(!e)return '';\
                     const r=e.getBoundingClientRect();\
                     return (r.x+r.width/2)+','+(r.y+r.height/2)}})()"
                );
                let params = format!(
                    r#"{{"expression":{},"returnByValue":true}}"#,
                    json_quote(&find_js)
                );
                if let Ok(resp) = cdp_send(chrome_port, "Runtime.evaluate", &params) {
                    if let Some(v) = dbg_json_str(&resp, "value") {
                        let mut it = v.split(',');
                        if let (Some(x), Some(y)) = (it.next(), it.next()) {
                            let move_params = format!(
                                r#"{{"type":"mouseMoved","x":{},"y":{},"button":"none","buttons":0,"clickCount":0}}"#,
                                x.trim(),
                                y.trim()
                            );
                            let _ = cdp_send(chrome_port, "Input.dispatchMouseEvent", &move_params);
                        }
                    }
                }
                // Ours: the same move, then a full layout so the hover cascade
                // runs before anything is measured.
                if let Some((hx, hy)) = dbg_selector_center(doc, &hsel) {
                    let pt = (hx + doc.scroll_x, hy + doc.scroll_y);
                    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, pt, 0);
                    renderer.layout_engine().layout(doc, width);
                }
            }

            // Key each match by its id, falling back to document order, so the
            // two lists line up even when a selector matches unnamed elements.
            // Document-relative, not viewport-relative: `getBoundingClientRect`
            // is relative to the viewport, our rects are absolute, and any page
            // tall enough to scroll made every y disagree by the scroll offset.
            let js = format!(
                "[...document.querySelectorAll({sel:?})].map((e,i)=>{{const r=e.getBoundingClientRect();                 return [e.id||('@'+i),r.x+window.scrollX,r.y+window.scrollY,r.width,r.height].join(',')}}).join(';')"
            );
            let params = format!(
                r#"{{"expression":{},"returnByValue":true}}"#,
                json_quote(&js)
            );
            let resp = match cdp_send(chrome_port, "Runtime.evaluate", &params) {
                Ok(r) => r,
                Err(e) => return format!(r#"{{"ok":false,"error":"{}"}}"#, e),
            };
            let Some(payload) = dbg_json_str(&resp, "value") else {
                return format!(
                    r#"{{"ok":false,"error":"no value from Chrome","raw":{}}}"#,
                    json_quote(&resp)
                );
            };
            let mut theirs: Vec<(String, [f32; 4])> = Vec::new();
            for rec in payload.split(';').filter(|r| !r.is_empty()) {
                let f: Vec<&str> = rec.split(',').collect();
                if f.len() == 5 {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(f32::NAN);
                    theirs.push((f[0].to_string(), [n(1), n(2), n(3), n(4)]));
                }
            }
            let nodes = crate::dom::query_selector_all(&doc.root, &sel);
            let mut diffs: Vec<String> = Vec::new();
            for (i, n) in nodes.iter().enumerate() {
                let key = match n.attributes.get("id") {
                    Some(id) if !id.is_empty() => id.clone(),
                    _ => format!("@{i}"),
                };
                let Some((_, t)) = theirs.iter().find(|(k, _)| *k == key) else {
                    continue;
                };
                let b = n.layout.border_rect;
                let ours = [b.x, b.y, b.w, b.h];
                if ours.iter().zip(t.iter()).any(|(a, c)| (a - c).abs() > tol) {
                    diffs.push(format!(
                        r#"{{"key":"{}","tag":"{}","ours":{{"x":{},"y":{},"w":{},"h":{}}},"chrome":{{"x":{},"y":{},"w":{},"h":{}}}}}"#,
                        key, n.tag,
                        fmt_px(ours[0]), fmt_px(ours[1]), fmt_px(ours[2]), fmt_px(ours[3]),
                        fmt_px(t[0]), fmt_px(t[1]), fmt_px(t[2]), fmt_px(t[3])));
                }
            }
            format!(
                r#"{{"ok":true,"selector":"{}","tolerance":{},"ours":{},"chrome":{},"mismatched":{},"diffs":[{}]}}"#,
                sel,
                tol,
                nodes.len(),
                theirs.len(),
                diffs.len(),
                diffs.join(",")
            )
        }
        "chrome-sync" | "sync" => {
            if chrome_port == 0 {
                return r#"{"ok":false,"error":"no --chrome"}"#.to_string();
            }
            let scroll_y = doc.scroll_y;
            let params = format!(
                r#"{{"expression":"window.scrollTo(0,{});[window.scrollX,window.scrollY,document.title]","returnByValue":true}}"#,
                scroll_y as i32
            );
            match cdp_send(chrome_port, "Runtime.evaluate", &params) {
                Ok(resp) => format!(r#"{{"ok":true,"chrome_response":{}}}"#, resp),
                Err(e) => format!(r#"{{"ok":false,"error":"{}"}}"#, e),
            }
        }
        "box-model" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            if let Some(n) = crate::dom::query_selector(&doc.root, &sel) {
                let l = &n.layout;
                format!(
                    r#"{{"ok":true,"tag":"{}","margin":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"border":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"padding":{{"top":{:.1},"right":{:.1},"bottom":{:.1},"left":{:.1}}},"content":{{"width":{:.1},"height":{:.1}}}}}"#,
                    n.tag,
                    l.resolved_margin_top,
                    l.resolved_margin_right,
                    l.resolved_margin_bottom,
                    l.resolved_margin_left,
                    l.resolved_border_top,
                    l.resolved_border_right,
                    l.resolved_border_bottom,
                    l.resolved_border_left,
                    l.resolved_pad_top,
                    l.resolved_pad_right,
                    l.resolved_pad_bottom,
                    l.resolved_pad_left,
                    l.content_rect.w,
                    l.content_rect.h
                )
            } else {
                r#"{"ok":false,"error":"not found"}"#.to_string()
            }
        }
        "dom-path" | "path" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            if let Some(n) = crate::dom::query_selector(&doc.root, &sel) {
                fn bp(root: &crate::WebCore, tid: u32, p: &mut Vec<String>) -> bool {
                    let id = root
                        .attributes
                        .get("id")
                        .map(|v| format!("#{v}"))
                        .unwrap_or_default();
                    let cls = root
                        .attributes
                        .get("class")
                        .map(|v| format!(".{}", v.split_whitespace().next().unwrap_or("")))
                        .unwrap_or_default();
                    p.push(format!("{}{}{}", root.tag, id, cls));
                    if root.node_id == tid {
                        return true;
                    }
                    for c in &root.children {
                        if bp(c, tid, p) {
                            return true;
                        }
                    }
                    p.pop();
                    false
                }
                let mut p = Vec::new();
                bp(&doc.root, n.node_id, &mut p);
                format!(r#"{{"ok":true,"path":"{}"}}"#, p.join(" > "))
            } else {
                r#"{"ok":false,"error":"not found"}"#.to_string()
            }
        }
        "parent" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            if let Some(n) = crate::dom::query_selector(&doc.root, &sel) {
                fn anc(r: &crate::WebCore, tid: u32, ch: &mut Vec<String>) -> bool {
                    if r.node_id == tid {
                        ch.push(format!(r#"{{"tag":"{}","nid":{}}}"#, r.tag, r.node_id));
                        return true;
                    }
                    for c in &r.children {
                        if anc(c, tid, ch) {
                            ch.push(format!(r#"{{"tag":"{}","nid":{}}}"#, r.tag, r.node_id));
                            return true;
                        }
                    }
                    false
                }
                let mut ch = Vec::new();
                anc(&doc.root, n.node_id, &mut ch);
                format!(r#"{{"ok":true,"chain":[{}]}}"#, ch.join(","))
            } else {
                r#"{"ok":false,"error":"not found"}"#.to_string()
            }
        }
        "hit" => {
            let x = dbg_json_num(line, "x").unwrap_or(0.0) as f32;
            let y = dbg_json_num(line, "y").unwrap_or(0.0) as f32;
            if let Some(hit) = crate::layout::hit_test::point_to_hit_scrolled(
                &doc.root,
                (x + doc.scroll_x, y + doc.scroll_y),
                (doc.scroll_x, doc.scroll_y),
                0,
            ) {
                if let Some(n) = doc.get_box_by_id(hit.node_id) {
                    format!(
                        r#"{{"ok":true,"nid":{},"tag":"{}","class":"{}"}}"#,
                        hit.node_id,
                        n.tag,
                        n.attributes.get("class").unwrap_or(&String::new())
                    )
                } else {
                    format!(r#"{{"ok":true,"nid":{}}}"#, hit.node_id)
                }
            } else {
                r#"{"ok":false,"error":"no hit"}"#.to_string()
            }
        }
        "search" => {
            let q = dbg_json_str(line, "query")
                .unwrap_or_default()
                .to_lowercase();
            let mut results = Vec::new();
            fn sw(n: &crate::WebCore, q: &str, r: &mut Vec<String>) {
                if n.tag == "#text" && n.text.to_lowercase().contains(q) {
                    r.push(format!(
                        r#"{{"nid":{},"text":"{}"}}"#,
                        n.node_id,
                        n.text
                            .trim()
                            .chars()
                            .take(60)
                            .collect::<String>()
                            .replace('"', "\\\"")
                    ));
                }
                for c in &n.children {
                    sw(c, q, r);
                }
            }
            sw(&doc.root, &q, &mut results);
            format!(
                r#"{{"ok":true,"count":{},"results":[{}]}}"#,
                results.len(),
                results.join(",")
            )
        }
        "viewport" => {
            let doc_h = Document::scroll_height(&doc.root);
            format!(
                r#"{{"ok":true,"width":{:.0},"height":{:.0},"doc_height":{:.0}}}"#,
                width, height, doc_h
            )
        }
        "network" => {
            let mut img = 0u32;
            crate::Document::walk_all(&doc.root, &mut |b| {
                if b.image_data.is_some() {
                    img += 1;
                }
            });
            format!(
                r#"{{"ok":true,"stylesheets":{},"images":{}}}"#,
                doc.linked_stylesheets.len(),
                img
            )
        }
        "a11y" | "accessibility" => {
            fn aw(n: &crate::WebCore, d: usize, o: &mut String) {
                let role = match n.tag.as_str() {
                    "a" => "link",
                    "button" | "input" => "button",
                    "img" => "image",
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
                    "nav" => "navigation",
                    "main" => "main",
                    "ul" | "ol" => "list",
                    "li" => "listitem",
                    "#text" => {
                        if !n.text.trim().is_empty() {
                            "text"
                        } else {
                            return;
                        }
                    }
                    _ => n.attributes.get("role").map(|s| s.as_str()).unwrap_or(""),
                };
                if !role.is_empty() {
                    let label = n
                        .attributes
                        .get("aria-label")
                        .or(n.attributes.get("alt"))
                        .cloned()
                        .unwrap_or_else(|| {
                            if n.tag == "#text" {
                                n.text.trim().chars().take(40).collect()
                            } else {
                                String::new()
                            }
                        });
                    o.push_str(&format!("{}{}: {}\n", "  ".repeat(d), role, label));
                }
                for c in &n.children {
                    aw(c, d + if !role.is_empty() { 1 } else { 0 }, o);
                }
            }
            let mut t = String::new();
            aw(&doc.root, 0, &mut t);
            format!(r#"{{"ok":true,"tree":{}}}"#, dbg_json_escape(&t))
        }
        "text" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let nodes = crate::dom::query_selector_all(&doc.root, &sel);
            let texts: Vec<String> = nodes
                .iter()
                .map(|n| {
                    format!(
                        "\"{}\"",
                        crate::dom::get_text_content(n).replace('"', "\\\"")
                    )
                })
                .collect();
            format!(
                r#"{{"ok":true,"count":{},"texts":[{}]}}"#,
                texts.len(),
                texts.join(",")
            )
        }
        "attr" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let name = dbg_json_str(line, "name").unwrap_or_default();
            let nodes = crate::dom::query_selector_all(&doc.root, &sel);
            let vals: Vec<String> = nodes
                .iter()
                .map(|n| {
                    format!(
                        "\"{}\"",
                        n.attributes
                            .get(&name)
                            .unwrap_or(&String::new())
                            .replace('"', "\\\"")
                    )
                })
                .collect();
            format!(
                r#"{{"ok":true,"count":{},"values":[{}]}}"#,
                vals.len(),
                vals.join(",")
            )
        }
        "setstyle" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let prop = dbg_json_str(line, "prop").unwrap_or_default();
            let val = dbg_json_str(line, "value").unwrap_or_default();
            if let Some(n) = doc.query_selector(&sel) {
                doc.set_style_property(n, &prop, &val);
            }
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        "highlight" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let out = dbg_json_str(line, "out").unwrap_or_else(|| "highlight.png".to_string());
            let rh = Document::scroll_height(&doc.root).ceil() as u32;
            let rh = rh.max(1).min(4000);
            if let Some(mut pm) = tiny_skia::Pixmap::new(width as u32, rh) {
                pm.fill(tiny_skia::Color::WHITE);
                renderer.render(doc, &mut pm, 1.0);
                for node in crate::dom::query_selector_all(&doc.root, &sel) {
                    crate::draw_inspect_overlay(node, &mut pm, doc.scroll_x, doc.scroll_y, 1.0);
                }
                let _ = pm.save_png(&out);
                format!(r#"{{"ok":true,"path":"{}"}}"#, out)
            } else {
                r#"{"ok":false,"error":"pixmap failed"}"#.to_string()
            }
        }
        // ── Inspect (by selector or nid) ─────────────────────────────────
        "inspect" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let mut parts = Vec::new();
            Document::walk_all(&doc.root, &mut |node| {
                if dbg_matches_query(doc, node, &sel) {
                    parts.push(dbg_inspect_json(node));
                }
            });
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                parts.len(),
                parts.join(",")
            )
        }
        "svg-metrics" => {
            format!(r#"{{"ok":true,"svg":{}}}"#, dbg_svg_metrics_json(&doc.root))
        }
        "client-rects" => match dbg_json_str(line, "selector") {
            Some(selector) => dbg_client_rects_json(doc, &selector),
            None => r#"{"ok":false,"error":"client-rects needs selector"}"#.into(),
        },
        // ── Computed styles ──────────────────────────────────────────────
        "computed" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let mut parts = Vec::new();
            Document::walk_all(&doc.root, &mut |node| {
                if dbg_matches_query(doc, node, &sel) {
                    parts.push(dbg_computed_json(node));
                }
            });
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                parts.len(),
                parts.join(",")
            )
        }
        // ── Matched CSS rules ────────────────────────────────────────────
        "rules" | "matched-rules" => {
            let sel = dbg_json_str(line, "selector").unwrap_or_default();
            let mut results = Vec::new();
            Document::walk_all(&doc.root, &mut |node| {
                if dbg_matches_query(doc, node, &sel) {
                    let rules: Vec<String> = node.matched_rules.iter().map(|r| {
                        let decls: Vec<String> = r.declarations.iter()
                            .filter(|(k, _)| !k.starts_with("--"))
                            .map(|(k, v)| format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v)))
                            .collect();
                        format!(r#"{{"selector":{},"specificity":{},"source":{},"layer":{},"layer_rank":{},"declarations":{{{}}}}}"#,
                            dbg_json_escape(&r.selector), r.specificity,
                            dbg_json_escape(&r.source),
                            dbg_json_escape(&r.layer), r.layer_rank, decls.join(","))
                    }).collect();
                    let id = node.attributes.get("id").map(|v| v.as_str()).unwrap_or("");
                    let cls = node
                        .attributes
                        .get("class")
                        .map(|v| v.as_str())
                        .unwrap_or("");
                    results.push(format!(
                        r#"{{"tag":{},"id":{},"class":{},"rules":[{}]}}"#,
                        dbg_json_escape(&node.tag),
                        dbg_json_escape(id),
                        dbg_json_escape(cls),
                        rules.join(",")
                    ));
                }
            });
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                results.len(),
                results.join(",")
            )
        }
        // ── Deep inspect ─────────────────────────────────────────────────
        "deep" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let nodes = crate::dom::query_selector_all(&doc.root, &selector);
            let mut items: Vec<String> = Vec::new();
            for node in nodes {
                let cr = node.layout.content_rect;
                let pr = node.layout.padding_rect;
                let mr = node.layout.margin_rect;
                let cls = node.attributes.get("class").cloned().unwrap_or_default();
                let id = node.attributes.get("id").cloned().unwrap_or_default();
                let before_display = node
                    .style
                    .before_style
                    .as_ref()
                    .map(|s| format!("{:?}", s.box_.display))
                    .unwrap_or_default();
                let after_display = node
                    .style
                    .after_style
                    .as_ref()
                    .map(|s| format!("{:?}", s.box_.display))
                    .unwrap_or_default();
                let children: Vec<String> = node.children.iter()
                    .filter(|c| c.tag != "#text" || !c.text.trim().is_empty())
                    .map(|c| {
                        let cc = c.layout.content_rect;
                        format!(r#"{{"tag":"{}","id":"{}","class":"{}","display":"{:?}","float":"{:?}","c":[{:.0},{:.0},{:.0},{:.0}]}}"#,
                            c.tag, c.attributes.get("id").unwrap_or(&String::new()),
                            c.attributes.get("class").unwrap_or(&String::new()),
                            c.style.box_.display, c.style.box_.float, cc.x, cc.y, cc.w, cc.h)
                    }).collect();
                items.push(format!(
                    r#"{{"tag":"{}","id":"{}","class":"{}","content":[{:.0},{:.0},{:.0},{:.0}],"padding":[{:.0},{:.0},{:.0},{:.0}],"margin":[{:.0},{:.0},{:.0},{:.0}],"display":"{:?}","float":"{:?}","before_content":{},"before_display":{},"after_content":{},"after_display":{},"children":[{}]}}"#,
                    node.tag, id, cls,
                    cr.x, cr.y, cr.w, cr.h,
                    pr.x, pr.y, pr.w, pr.h,
                    mr.x, mr.y, mr.w, mr.h,
                    node.style.box_.display, node.style.box_.float,
                    dbg_json_escape(&node.style.before_content),
                    dbg_json_escape(&before_display),
                    dbg_json_escape(&node.style.after_content),
                    dbg_json_escape(&after_display),
                    children.join(",")
                ));
            }
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                items.len(),
                items.join(",")
            )
        }
        // ── CSS property query ───────────────────────────────────────────
        "css" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let props_str = dbg_json_str(line, "props").unwrap_or_default();
            doc.update_computed_style(renderer.layout_engine());
            let props: Vec<_> = props_str
                .split(',')
                .map(str::trim)
                .filter(|prop| !prop.is_empty())
                .collect();
            let ids = crate::dom::query_selector_all_ids(&doc.root, &selector);
            let mut items: Vec<String> = Vec::new();
            for nid in ids {
                let values = doc.computed_style_properties_current(nid, &props);
                let (tag, id, cls) = match doc.get_box_by_id(nid) {
                    Some(n) => (
                        n.tag.clone(),
                        n.attributes.get("id").cloned().unwrap_or_default(),
                        n.attributes.get("class").cloned().unwrap_or_default(),
                    ),
                    None => continue,
                };
                let mut kv: Vec<String> = vec![
                    format!(r#""tag":{}"#, dbg_json_escape(&tag)),
                    format!(r#""id":{}"#, dbg_json_escape(&id)),
                    format!(r#""class":{}"#, dbg_json_escape(&cls)),
                ];
                for (&prop, resolved) in props.iter().zip(values) {
                    // Geometry the resolver does not carry.
                    let val = match prop {
                        "content-rect" | "padding-rect" | "margin-rect" | "border-rect" => {
                            match doc.get_box_by_id(nid) {
                                Some(n) => {
                                    let r = match prop {
                                        "content-rect" => n.layout.content_rect,
                                        "padding-rect" => n.layout.padding_rect,
                                        "margin-rect" => n.layout.margin_rect,
                                        _ => n.layout.border_rect,
                                    };
                                    format!("{:.1},{:.1} {:.1}x{:.1}", r.x, r.y, r.w, r.h)
                                }
                                None => String::new(),
                            }
                        }
                        "svg-path" => doc
                            .get_box_by_id(nid)
                            .and_then(|n| {
                                n.svg_tree_path.as_ref().map(|path| {
                                    path.iter()
                                        .map(|part| part.to_string())
                                        .collect::<Vec<_>>()
                                        .join(".")
                                })
                            })
                            .unwrap_or_default(),
                        "svg-fill-stored" => doc
                            .get_box_by_id(nid)
                            .and_then(|n| n.style.svg_fill)
                            .map(|c| format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a))
                            .unwrap_or_else(|| "none".to_string()),
                        "svg-stroke-stored" => doc
                            .get_box_by_id(nid)
                            .and_then(|n| n.style.svg_stroke)
                            .map(|c| format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a))
                            .unwrap_or_else(|| "none".to_string()),
                        "svg-paint-flags" => doc
                            .get_box_by_id(nid)
                            .map(|n| format!("{}", n.style.rare().specified_svg_paint_props))
                            .unwrap_or_default(),
                        "matched-rule-count" => doc
                            .get_box_by_id(nid)
                            .map(|n| format!("{}", n.matched_rules.len()))
                            .unwrap_or_default(),
                        _ => resolved,
                    };
                    kv.push(format!(
                        "{}:{}",
                        dbg_json_escape(prop),
                        dbg_json_escape(&val)
                    ));
                }
                items.push(format!("{{{}}}", kv.join(",")));
            }
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                items.len(),
                items.join(",")
            )
        }
        // ── Benchmark ────────────────────────────────────────────────────
        "bench" => {
            let n = dbg_json_num(line, "n").unwrap_or(1.0) as u32;
            let n = n.max(1).min(100);
            let mut layout_times = Vec::new();
            for _ in 0..n {
                let t = std::time::Instant::now();
                renderer.layout_engine().layout(doc, width);
                layout_times.push(t.elapsed().as_micros() as f64 / 1000.0);
            }
            let avg = layout_times.iter().sum::<f64>() / layout_times.len() as f64;
            format!(
                r#"{{"ok":true,"iterations":{},"layout_avg_ms":{:.1}}}"#,
                n, avg
            )
        }
        "perf" => {
            let rules = doc.stylesheet.rules.len();
            let mut node_count = 0u32;
            Document::walk_all(&doc.root, &mut |_| {
                node_count += 1;
            });
            format!(
                r#"{{"ok":true,"nodes":{},"css_rules":{},"doc_height":{:.0}}}"#,
                node_count,
                rules,
                Document::scroll_height(&doc.root)
            )
        }
        "rule-search" => {
            let query = dbg_json_str(line, "query").unwrap_or_default();
            let limit = dbg_json_num(line, "limit").unwrap_or(20.0).max(1.0) as usize;
            let mut matches = Vec::new();
            for rule in &doc.stylesheet.rules {
                if matches.len() >= limit {
                    break;
                }
                if rule.original_selector.contains(&query) {
                    let decls: Vec<String> = rule
                        .declarations
                        .iter()
                        .filter(|(k, _)| !k.starts_with("--"))
                        .map(|(k, v)| format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v)))
                        .collect();
                    let selector_ast = format!("{:?}", rule.selectors);
                    let scope_selector = format!("{:?}", rule.scope_selector);
                    let scope_limit_selector = format!("{:?}", rule.scope_limit_selector);
                    let scopes = format!("{:?}", rule.scopes);
                    matches.push(format!(
                        r#"{{"selector":{},"selector_ast":{},"pseudo":"{:?}","specificity":{},"layer":{},"layer_rank":{},"media":{},"scope":{},"scope_limit":{},"scopes":{},"compiled":{},"compiled_important":{},"declarations":{{{}}}}}"#,
                        dbg_json_escape(&rule.original_selector),
                        dbg_json_escape(&selector_ast),
                        rule.pseudo_element,
                        rule.specificity,
                        dbg_json_escape(&rule.layer),
                        rule.layer_rank,
                        dbg_json_escape(&rule.media_condition.label()),
                        dbg_json_escape(&scope_selector),
                        dbg_json_escape(&scope_limit_selector),
                        dbg_json_escape(&scopes),
                        rule.compiled_decls.len(),
                        rule.compiled_important.len(),
                        decls.join(",")
                    ));
                }
            }
            format!(
                r#"{{"ok":true,"query":{},"count":{},"rules":[{}]}}"#,
                dbg_json_escape(&query),
                matches.len(),
                matches.join(",")
            )
        }
        "match-debug" => match dbg_json_str(line, "selector") {
            Some(sel) => {
                let mut parts = Vec::new();
                let limit = dbg_json_num(line, "limit").unwrap_or(10.0).max(1.0) as usize;
                Document::walk_all(&doc.root, &mut |node| {
                    if parts.len() >= limit {
                        return;
                    }
                    if dbg_matches_query(doc, node, &sel) {
                        parts.push(dbg_match_report_json(doc, node));
                    }
                });
                format!(
                    r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                    parts.len(),
                    parts.join(",")
                )
            }
            None => r#"{"ok":false,"error":"match-debug needs selector"}"#.to_string(),
        },
        "node-id-stats" => {
            let mut total = 0usize;
            let mut zero = 0usize;
            let mut ids = std::collections::HashMap::<u32, usize>::new();
            Document::walk_all(&doc.root, &mut |node| {
                total += 1;
                if node.node_id == 0 {
                    zero += 1;
                } else {
                    *ids.entry(node.node_id).or_insert(0) += 1;
                }
            });
            let mut duplicates = ids
                .into_iter()
                .filter(|(_, count)| *count > 1)
                .collect::<Vec<_>>();
            duplicates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let duplicate_extras = duplicates
                .iter()
                .map(|(_, count)| count.saturating_sub(1))
                .sum::<usize>();
            let dup_json = duplicates
                .iter()
                .take(20)
                .map(|(id, count)| format!(r#"{{"id":{},"count":{}}}"#, id, count))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                r#"{{"ok":true,"total":{},"zero":{},"unique":{},"duplicate_ids":{},"duplicates":[{}]}}"#,
                total,
                zero,
                total.saturating_sub(zero).saturating_sub(duplicate_extras),
                duplicates.len(),
                dup_json
            )
        }
        "keyframes" => {
            let query = dbg_json_str(line, "query").unwrap_or_default();
            let limit = dbg_json_num(line, "limit").unwrap_or(20.0).max(1.0) as usize;
            let mut matches = Vec::new();
            for (name, stops) in &doc.stylesheet.keyframes {
                if matches.len() >= limit {
                    break;
                }
                if !query.is_empty() && !name.contains(&query) {
                    continue;
                }
                let stop_json: Vec<String> = stops
                    .iter()
                    .map(|stop| {
                        let props: Vec<String> = stop
                            .properties
                            .iter()
                            .map(|(k, v)| format!("{}:{}", dbg_json_escape(k), dbg_json_escape(v)))
                            .collect();
                        format!(
                            r#"{{"offset":{:.6},"properties":{{{}}}}}"#,
                            stop.offset,
                            props.join(",")
                        )
                    })
                    .collect();
                matches.push(format!(
                    r#"{{"name":{},"stops":[{}]}}"#,
                    dbg_json_escape(name),
                    stop_json.join(",")
                ));
            }
            format!(
                r#"{{"ok":true,"query":{},"count":{},"keyframes":[{}]}}"#,
                dbg_json_escape(&query),
                matches.len(),
                matches.join(",")
            )
        }
        "resolve-css" => {
            let value = dbg_json_str(line, "value").unwrap_or_default();
            let resolved = crate::css::resolve_var_references(&value, &doc.stylesheet.variables);
            format!(
                r#"{{"ok":true,"value":{},"resolved":{},"variables":{}}}"#,
                dbg_json_escape(&value),
                dbg_json_escape(&resolved),
                doc.stylesheet.variables.len()
            )
        }
        "stylesheet-vars" => {
            let query = dbg_json_str(line, "query").unwrap_or_default();
            let limit = dbg_json_num(line, "limit").unwrap_or(40.0).max(1.0) as usize;
            let mut vars = doc
                .stylesheet
                .variables
                .iter()
                .filter(|(name, value)| {
                    query.is_empty() || name.contains(&query) || value.contains(&query)
                })
                .collect::<Vec<_>>();
            vars.sort_by(|(a, _), (b, _)| a.cmp(b));
            let matched_count = vars.len();
            let entries = vars
                .into_iter()
                .take(limit)
                .map(|(name, value)| {
                    format!(
                        r#"{{"name":{},"value":{}}}"#,
                        dbg_json_escape(name),
                        dbg_json_escape(value)
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!(
                r#"{{"ok":true,"query":{},"variables":{},"count":{},"entries":[{}]}}"#,
                dbg_json_escape(&query),
                doc.stylesheet.variables.len(),
                matched_count,
                entries
            )
        }
        // ── Force element state ──────────────────────────────────────────
        "force-state" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let state = dbg_json_str(line, "state").unwrap_or_default();
            if let Some(node) = crate::dom::query_selector(&doc.root, &selector) {
                let nid = node.node_id;
                match state.as_str() {
                    "hover" => {
                        doc.hovered_box = nid;
                        doc.hover_changed = true;
                    }
                    "focus" => {
                        doc.focused_box = nid;
                    }
                    "active" => {
                        doc.active_box = nid;
                    }
                    _ => {}
                }
            }
            doc.style_dirty = true;
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        // ── Set attribute ────────────────────────────────────────────────
        "setattr" => {
            match (
                dbg_json_str(line, "selector"),
                dbg_json_str(line, "name"),
                dbg_json_str(line, "value"),
            ) {
                (Some(sel), Some(name), Some(val)) => {
                    let mut count = 0usize;
                    let hits = dbg_query_ids(doc, &sel);
                    for id in hits {
                        doc.set_attribute(id, &name, &val);
                        count += 1;
                    }
                    if count > 0 {
                        renderer.layout_engine().layout(doc, width);
                    }
                    format!(r#"{{"ok":true,"modified":{}}}"#, count)
                }
                _ => r#"{"ok":false,"error":"setattr needs selector, name, value"}"#.to_string(),
            }
        }
        // ── Set text content ─────────────────────────────────────────────
        "set-text" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let text = dbg_json_str(line, "text").unwrap_or_default();
            if let Some(node) = doc.query_selector(&selector) {
                doc.set_text_content(node, &text);
            }
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        // ── Add/remove/toggle class ──────────────────────────────────────
        "add-class" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let cls = dbg_json_str(line, "class").unwrap_or_default();
            if let Some(node) = doc.query_selector(&selector) {
                doc.class_list_add(node, &cls);
            }
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        "remove-class" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let cls = dbg_json_str(line, "class").unwrap_or_default();
            if let Some(node) = doc.query_selector(&selector) {
                doc.class_list_remove(node, &cls);
            }
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        "toggle-class" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let cls = dbg_json_str(line, "class").unwrap_or_default();
            if let Some(node) = doc.query_selector(&selector) {
                doc.class_list_toggle(node, &cls);
            }
            renderer.layout_engine().layout(doc, width);
            r#"{"ok":true}"#.to_string()
        }
        // Line boxes for a selector: the only view of what inline layout
        // actually produced — heights, baselines and text extents.
        "lines" => {
            let selector = dbg_json_str(line, "selector").unwrap_or_default();
            let nodes = crate::dom::query_selector_all(&doc.root, &selector);
            let mut items: Vec<String> = Vec::new();
            for node in nodes.into_iter().take(6) {
                let lines: Vec<String> = node.layout.line_cache.iter().map(|l| {
                    let visual: Vec<String> = l.visual_segments.iter().map(|seg| format!(
                        r#"{{"s":{},"len":{},"level":{},"x":{:.2},"w":{:.2}}}"#,
                        seg.logical_start, seg.length, seg.level, seg.x, seg.width
                    )).collect();
                    format!(
                        r#"{{"x":{:.2},"y":{:.2},"h":{:.2},"asc":{:.2},"desc":{:.2},"w":{:.2},"text_x":{:.2},"len":{},"strut":{},"visual":[{}]}}"#,
                        l.x,
                        l.y,
                        l.height,
                        l.ascent,
                        l.descent,
                        l.width,
                        l.text_x_offset,
                        l.text_length,
                        l.strut.map_or(serde_json::Value::Null, |strut|
                            serde_json::json!({"ascent":strut.ascent,"height":strut.height})),
                        visual.join(",")
                    )
                }).collect();
                items.push(format!(
                    r#"{{"tag":"{}","id":"{}","font_px":{:.2},"line_height":"{:?}","content_h":{:.2},"lines":[{}]}}"#,
                    node.tag,
                    node.attributes.get("id").unwrap_or(&String::new()),
                    node.style.font_size_px(16.0, 16.0),
                    node.style.font.line_height,
                    node.layout.content_rect.h,
                    lines.join(",")));
            }
            format!(
                r#"{{"ok":true,"count":{},"elements":[{}]}}"#,
                items.len(),
                items.join(",")
            )
        }
        "quit" => r#"{"ok":false,"error":"close the owning context"}"#.into(),
        _ => format!(r#"{{"ok":false,"error":"unknown: {}"}}"#, cmd),
    };
    let ms = cmd_start.elapsed().as_micros() as f64 / 1000.0;
    if result.ends_with('}') {
        format!(
            "{}{}\"cmd_ms\":{:.2}}}",
            &result[..result.len() - 1],
            if result.len() > 2 { "," } else { "" },
            ms
        )
    } else {
        result
    }
}
