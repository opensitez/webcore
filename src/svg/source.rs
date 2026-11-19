//! SVG source assembly and intrinsic sizing helpers.

use crate::dom::attrs::AttrMap;
use crate::types::WebCore;

/// Parse an SVG length that is definite at parse time.
///
/// SVG presentation attributes accept unitless lengths as px, and `px` lengths
/// are directly usable. Contextual lengths like `%`/`em` must be left to CSS
/// layout instead of being coerced by their numeric prefix.
pub(crate) fn parse_svg_length_px(s: &str) -> Option<f32> {
    super::geometry::parse_svg_length(s).and_then(super::geometry::definite_intrinsic_length)
}

/// Parse definite pixels from a string like "20px", "512", "20px;height:10px".
pub(crate) fn parse_px(s: &str) -> Option<u32> {
    parse_svg_length_px(s).map(|n| n.round() as u32)
}

/// Parse a viewBox attribute value "min-x min-y width height" -> (width, height).
pub(crate) fn parse_viewbox_value(val: Option<&str>) -> Option<(u32, u32)> {
    let val = val?;
    let parts: Vec<f32> = val
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    // SVG 2 §8.6: a negative width or height is an error that makes the
    // attribute ignored, as `geometry::parse_view_box` reads it (WPT svg
    // `viewBox-baseVal-change-invalid`).
    if parts.len() >= 4 && parts[2] >= 0.0 && parts[3] >= 0.0 {
        Some((parts[2].round() as u32, parts[3].round() as u32))
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InlineSvgSource {
    pub markup: String,
    pub viewbox_w: f32,
    pub viewbox_h: f32,
    pub explicit_w: Option<u32>,
    pub explicit_h: Option<u32>,
}

pub(crate) fn build_inline_svg_source(attrs: &AttrMap, body: &str) -> InlineSvgSource {
    let mut svg_tag = String::from("<svg");
    for (k, v) in attrs.iter() {
        svg_tag.push_str(&format!(
            " {}=\"{}\"", html_svg_attribute_name(k), escape_svg_attr(v)
        ));
    }
    if !svg_tag.contains("xmlns=") {
        svg_tag.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
    }
    if body.contains("xlink:") && !svg_tag.contains("xmlns:xlink") {
        svg_tag.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
    }
    svg_tag.push('>');

    let vb_str = attrs.get("viewBox").or_else(|| attrs.get("viewbox"));
    let (viewbox_w, viewbox_h) = parse_viewbox_value(vb_str.map(|s| s.as_str()))
        .map(|(w, h)| (w as f32, h as f32))
        .unwrap_or((0.0, 0.0));

    InlineSvgSource {
        markup: format!("{}{}</svg>", svg_tag, body),
        viewbox_w,
        viewbox_h,
        explicit_w: attrs.get("width").and_then(|s| parse_px(s)),
        explicit_h: attrs.get("height").and_then(|s| parse_px(s)),
    }
}

pub(crate) fn build_inline_svg_source_from_node(node: &WebCore) -> InlineSvgSource {
    let body = node
        .children
        .iter()
        .map(serialize_svg_dom_node)
        .collect::<String>();
    build_inline_svg_source(&node.attributes, &body)
}

/// Rebuild an inline `<svg>` root's native tree from its DOM children after
/// script insertions or removals, and rebind the tree path of every element
/// child (paths count element children only, as in the native tree).
pub(crate) fn rebuild_inline_svg_document(node: &mut WebCore) {
    let source = build_inline_svg_source_from_node(node);
    let Ok(document) = super::parse_svg_document(&source.markup) else { return; };
    fn bind(children: &mut [WebCore], native: &super::SvgNode, path: &mut Vec<usize>) {
        let mut natives = native.children.iter();
        let mut index = 0;
        for child in children.iter_mut() {
            if !child.is_element() { continue; }
            match natives.next() {
                Some(native_child) => {
                    path.push(index);
                    if child.svg_tree_path.as_ref() != Some(path) {
                        child.svg_tree_path = Some(path.clone());
                    }
                    bind(&mut child.children, native_child, path);
                    path.pop();
                    index += 1;
                }
                None => clear(child),
            }
        }
    }
    fn clear(node: &mut WebCore) {
        node.svg_tree_path = None;
        for child in &mut node.children { clear(child); }
    }
    bind(&mut node.children, &document.root, &mut Vec::new());
    let mut document = document;
    // Wrapped text lines stay until the next layout rebuilds them.
    if let Some(old) = node.svg_document.as_deref_mut() {
        document.text_lines = old.text_lines.clone();
        document.current_view = old.current_view;
        document.quirks = old.quirks;
        document.timing_sample = std::mem::take(&mut old.timing_sample);
    }
    node.svg_document = Some(Box::new(document));
    node.svg_viewbox_w = source.viewbox_w;
    node.svg_viewbox_h = source.viewbox_h;
}

/// Re-derive the state an inline `<svg>` owner caches from its SVG tree's
/// attributes at parse time, as `build_inline_svg_source` derives it, after
/// a script changed one (`sync_svg_attribute`). Only the root's `viewBox`
/// size is cached on the owner (`svg_viewbox_w`/`_h`, the intrinsic ratio);
/// nested `<svg>`, `<symbol>`, `<marker>` and `<pattern>` viewBoxes,
/// `preserveAspectRatio` and the rest are read from the tree at paint time,
/// and the root's `width`/`height` reach its style through the cascade's
/// presentation hints. A stale size painted a live `viewBox` change wrong
/// (WPT svg `viewBox-baseVal-change-invalid`).
pub(crate) fn rederive_cached_svg_state(owner: &mut WebCore) {
    let Some(document) = owner.svg_document.as_deref() else { return; };
    let (w, h) = parse_viewbox_value(document.root.attr_ascii_case_insensitive("viewBox"))
        .map_or((0.0, 0.0), |(w, h)| (w as f32, h as f32));
    if (owner.svg_viewbox_w, owner.svg_viewbox_h) != (w, h) {
        (owner.svg_viewbox_w, owner.svg_viewbox_h) = (w, h);
        owner.layout.layout_dirty = true;
        owner.layout.intrinsic_dirty = true;
    }
}

fn serialize_svg_dom_node(node: &WebCore) -> String {
    if node.tag == "#text" {
        return escape_svg_text(&node.text);
    }
    if node.tag.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push('<');
    out.push_str(&node.tag);
    for (name, value) in &node.attributes {
        out.push(' ');
        out.push_str(html_svg_attribute_name(name));
        out.push_str("=\"");
        out.push_str(&escape_svg_attr(value));
        out.push('"');
    }
    if node.children.is_empty() {
        out.push_str("/>");
        return out;
    }
    out.push('>');
    for child in &node.children {
        out.push_str(&serialize_svg_dom_node(child));
    }
    out.push_str("</");
    out.push_str(&node.tag);
    out.push('>');
    out
}

fn escape_svg_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// HTML foreign-content tokens lowercase these names. Restore their SVG spelling
// only at the HTML-DOM serialization boundary; XML parsing remains case-sensitive.
pub(crate) fn html_svg_attribute_name(name: &str) -> &str {
    match name {
        "attributename" => "attributeName",
        "attributetype" => "attributeType",
        "basefrequency" => "baseFrequency",
        "baseprofile" => "baseProfile",
        "calcmode" => "calcMode",
        "clippathunits" => "clipPathUnits",
        "diffuseconstant" => "diffuseConstant",
        "edgemode" => "edgeMode",
        "filterunits" => "filterUnits",
        "glyphref" => "glyphRef",
        "gradienttransform" => "gradientTransform",
        "gradientunits" => "gradientUnits",
        "kernelmatrix" => "kernelMatrix",
        "kernelunitlength" => "kernelUnitLength",
        "keypoints" => "keyPoints",
        "keysplines" => "keySplines",
        "keytimes" => "keyTimes",
        "lengthadjust" => "lengthAdjust",
        "limitingconeangle" => "limitingConeAngle",
        "markerheight" => "markerHeight",
        "markerunits" => "markerUnits",
        "markerwidth" => "markerWidth",
        "maskcontentunits" => "maskContentUnits",
        "maskunits" => "maskUnits",
        "numoctaves" => "numOctaves",
        "pathlength" => "pathLength",
        "patterncontentunits" => "patternContentUnits",
        "patterntransform" => "patternTransform",
        "patternunits" => "patternUnits",
        "pointsatx" => "pointsAtX",
        "pointsaty" => "pointsAtY",
        "pointsatz" => "pointsAtZ",
        "preservealpha" => "preserveAlpha",
        "preserveaspectratio" => "preserveAspectRatio",
        "primitiveunits" => "primitiveUnits",
        "refx" => "refX",
        "refy" => "refY",
        "repeatcount" => "repeatCount",
        "repeatdur" => "repeatDur",
        "requiredextensions" => "requiredExtensions",
        "requiredfeatures" => "requiredFeatures",
        "specularconstant" => "specularConstant",
        "specularexponent" => "specularExponent",
        "spreadmethod" => "spreadMethod",
        "startoffset" => "startOffset",
        "stddeviation" => "stdDeviation",
        "stitchtiles" => "stitchTiles",
        "surfacescale" => "surfaceScale",
        "systemlanguage" => "systemLanguage",
        "tablevalues" => "tableValues",
        "targetx" => "targetX",
        "targety" => "targetY",
        "textlength" => "textLength",
        "viewbox" => "viewBox",
        "viewtarget" => "viewTarget",
        "xchannelselector" => "xChannelSelector",
        "ychannelselector" => "yChannelSelector",
        "zoomandpan" => "zoomAndPan",
        _ => name,
    }
}

fn escape_svg_attr(value: &str) -> String {
    escape_svg_text(value).replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::{SvgElementKind, parse_svg_document};

    fn find_svg(node: &WebCore) -> Option<&WebCore> {
        if node.tag == "svg" { return Some(node); }
        node.children.iter().find_map(find_svg)
    }

    fn streamed_svg(markup: &str, chunk_size: usize) -> crate::frame::EngineFrame {
        let mut frame = crate::frame::EngineFrame::empty(40.0, 20.0);
        frame.start_streaming("https://svg-serialization.test/");
        for chunk in markup.as_bytes().chunks(chunk_size) {
            frame.feed_html_chunk(chunk);
        }
        frame.finish_loading();
        frame
    }

    fn raster(doc: &crate::svg::SvgDocument, width: u32, height: u32) -> Vec<u8> {
        crate::svg::rasterize_svg_document_to_rgba(
            doc, width, height, (width as f32, height as f32),
            crate::types::Color::BLACK, Some(crate::types::Color::BLACK), None,
        ).unwrap()
    }

    #[test]
    fn html_svg_gradient_units_static_streaming_and_dom_roundtrip_match() {
        for (units, x2) in [("userSpaceOnUse", "20"), ("objectBoundingBox", "1")] {
            let markup = format!(r##"<svg width="20" height="10" viewBox="0 0 20 10" preserveAspectRatio="none"><defs><linearGradient id="g" gradientUnits="{units}" gradientTransform="translate(0 0)" spreadMethod="pad" x1="0" y1="0" x2="{x2}" y2="0"><stop stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient></defs><rect width="20" height="10" fill="url(#g)"/></svg>"##);
            let static_doc = crate::parse_html(&markup);
            let native = find_svg(&static_doc.root).unwrap().svg_document.as_deref().unwrap();
            let expected = raster(native, 20, 10);
            for chunk_size in [1, 7, markup.len()] {
                let frame = streamed_svg(&markup, chunk_size);
                let svg = find_svg(&frame.doc.root).unwrap();
                let streamed = svg.svg_document.as_deref().unwrap();
                assert_eq!(streamed.root.attr("viewBox"), Some("0 0 20 10"));
                assert_eq!(streamed.root.attr("preserveAspectRatio"), Some("none"));
                let gradient = &streamed.root.children[0].children[0];
                assert_eq!(gradient.kind, SvgElementKind::LinearGradient);
                assert_eq!(gradient.attr("gradientUnits"), Some(units));
                assert_eq!(gradient.attr("gradientTransform"), Some("translate(0 0)"));
                assert_eq!(gradient.attr("spreadMethod"), Some("pad"));
                assert_eq!(raster(streamed, 20, 10), expected, "{units}, chunk {chunk_size}");
                let roundtrip = parse_svg_document(&build_inline_svg_source_from_node(svg).markup).unwrap();
                assert_eq!(raster(&roundtrip, 20, 10), expected);
            }
            let left = (5 * 20 + 1) * 4;
            let right = (5 * 20 + 18) * 4;
            assert!(i16::from(expected[left]) > i16::from(expected[right]) + 100);
            assert!(i16::from(expected[right + 2]) > i16::from(expected[left + 2]) + 100);
        }
    }

    #[test]
    fn mixed_dom_svg_attribute_spellings_roundtrip_without_changing_values() {
        let mut attrs = AttrMap::new();
        attrs.insert("viewbox", "1 2 30 40");
        attrs.insert("preserveAspectRatio", "xMidYMid meet");
        attrs.insert("data-note", "gradientunits & viewbox");
        let source = build_inline_svg_source(&attrs, "<g/>");
        let doc = parse_svg_document(&source.markup).unwrap();
        assert_eq!(doc.root.attr("viewBox"), Some("1 2 30 40"));
        assert_eq!(doc.root.attr("preserveAspectRatio"), Some("xMidYMid meet"));
        assert_eq!(doc.root.attr("data-note"), Some("gradientunits & viewbox"));
        let xml = parse_svg_document("<svg><linearGradient gradientunits='userSpaceOnUse'/></svg>").unwrap();
        assert_eq!(xml.root.children[0].attr("gradientUnits"), None);
        assert_eq!(xml.root.children[0].attr("gradientunits"), Some("userSpaceOnUse"));
    }

    #[test]
    fn aws_chat_icon_user_space_gradient_survives_streamed_dom_serialization() {
        let markup = r##"<svg width="20" height="20" viewBox="0 0 20 20" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M17.5 1H2.5C1.12 1 0 2.12 0 3.5V13.5C0 14.88 1.12 16 2.5 16H6V19C6 19.38 6.21 19.72 6.55 19.89C6.69 19.96 6.84 20 7 20C7.21 20 7.42 19.93 7.6 19.8L12.67 16H17.5C18.88 16 20 14.88 20 13.5V3.5C20 2.12 18.88 1 17.5 1ZM18 13.5C18 13.78 17.78 14 17.5 14H12.33C12.11 14 11.9 14.07 11.73 14.2L8 17V15C8 14.45 7.55 14 7 14H2.5C2.22 14 2 13.78 2 13.5V3.5C2 3.22 2.22 3 2.5 3H17.5C17.78 3 18 3.22 18 3.5V13.5Z" fill="url(#paint0_linear_3029_1053)"/><defs><lineargradient id="paint0_linear_3029_1053" x1="-4.46667" y1="10.4221" x2="24.6" y2="10.4601" gradientUnits="userSpaceOnUse"><stop stop-color="#F299FF"/><stop offset="1" stop-color="#00F5E4"/></lineargradient></defs></svg>"##;
        let expected = raster(&parse_svg_document(markup).unwrap(), 20, 20);
        let frame = streamed_svg(markup, 11);
        let svg = find_svg(&frame.doc.root).unwrap();
        let actual = raster(svg.svg_document.as_deref().unwrap(), 20, 20);
        assert_eq!(actual, expected);
        let left = (10 * 20) * 4;
        let right = (10 * 20 + 19) * 4;
        assert!(actual[left + 3] > 200 && actual[right + 3] > 200);
        assert!(i16::from(actual[left]) > i16::from(actual[right]) + 60);
        assert!(i16::from(actual[right + 1]) > i16::from(actual[left + 1]) + 30);
    }

    #[test]
    fn root_attribute_escaping_roundtrips_without_injection() {
        for value in [
            "quote \" ampersand & less-than < greater-than > apostrophe '",
            "&quot; &amp; &lt;",
            "\" injected=\"yes",
            "\"><g id=\"injected\"/></svg><svg data-note=\"",
        ] {
            let mut attrs = AttrMap::new();
            attrs.insert("width", "20");
            attrs.insert("data-note", value);
            let source = build_inline_svg_source(&attrs, "<rect width=\"1\" height=\"1\"/>");
            let doc = parse_svg_document(&source.markup).expect("escaped SVG must parse");

            assert_eq!(doc.root.kind, SvgElementKind::Svg);
            assert_eq!(doc.root.attr("data-note"), Some(value));
            assert_eq!(doc.root.attr("width"), Some("20"));
            assert_eq!(doc.root.attr("xmlns"), Some("http://www.w3.org/2000/svg"));
            assert_eq!(doc.root.attributes.len(), 3, "unexpected root attributes");
            assert_eq!(doc.root.children.len(), 1, "unexpected injected elements");
            let rect = &doc.root.children[0];
            assert_eq!(rect.kind, SvgElementKind::Rect);
            assert_eq!(rect.attr("width"), Some("1"));
            assert_eq!(rect.attr("height"), Some("1"));
            assert_eq!(rect.attributes.len(), 2);
            assert!(rect.children.is_empty());
            assert!(doc.root.text.is_empty());
        }
    }
}
