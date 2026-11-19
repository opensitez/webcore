//! SVG-related external resource loading.

use crate::types::WebCore;

/// SVG 2 secure image processing permits self-contained data URLs.
/// Prepare font faces with the decoded image, before its first raster.
pub(crate) fn attach_image_fonts(document: &mut crate::svg::SvgDocument) {
    let mut pending = vec![&document.root];
    let mut fonts = Vec::new();
    while let Some(node) = pending.pop() {
        if matches!(node.kind, crate::svg::SvgElementKind::Style) && node.text.contains('@') {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(&node.text);
            fonts.extend(sheet.font_faces.into_iter().filter_map(crate::layout::PreparedSvgImageFont::prepare));
        }
        pending.extend(node.children.iter().rev());
    }
    document.image_fonts = (!fonts.is_empty()).then(|| fonts.into());
}

/// Rebind a decoded SVG's face metadata for one native raster.
pub(crate) struct SvgImageFontSystem {
    pub(crate) fonts: cosmic_text::FontSystem,
    _faces: crate::fonts::CssFaceEnvironmentScope,
    _metrics: crate::layout::inline_layout::FontMetricEnvironmentScope,
}

impl SvgImageFontSystem {
    #[inline(never)]
    pub(crate) fn new(prepared: &[crate::layout::PreparedSvgImageFont]) -> Option<Box<Self>> {
        let mut fonts = webcanvas::fonts::new_font_system();
        let faces = crate::fonts::CssFaceEnvironment::default().install(&mut fonts)?;
        let metrics = crate::layout::inline_layout::FontMetricEnvironment::default().install();
        for face in prepared {
            face.install(&mut fonts);
        }
        Some(Box::new(Self { fonts, _faces: faces, _metrics: metrics }))
    }
}

/// Post-cascade pass: load background and mask images referenced by CSS.
pub fn load_background_images(node: &mut WebCore, base_url: &str) {
    if !node.has_background_image(None) && !node.style.background.background_image_url.is_empty() {
        let url = node.style.background.background_image_url.clone();
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            crate::html::set_decoded_bg_image_on_node(node, decoded);
        }
    }
    let layers: Vec<(usize, String)> = node
        .style
        .rare()
        .additional_background_layers
        .iter()
        .enumerate()
        .filter_map(|(idx, layer)| {
            (!layer.image_url.is_empty()).then(|| (idx, layer.image_url.clone()))
        })
        .collect();
    for (layer_index, url) in layers {
        let loaded = node.has_background_image(Some(layer_index));
        if !loaded && let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            crate::html::set_decoded_bg_image_layer_on_node(node, layer_index, decoded);
        }
    }
    if node
        .mask_images
        .as_ref()
        .and_then(|images| images.has_for_source(0, node.style.mask_source_key(0)?).then_some(()))
        .is_none()
        && !node.style.rare().mask_image_url.is_empty()
        && (node.style.rare().mask_image_set_source.is_some()
            || crate::images::same_document_mask_fragment(&node.style.rare().mask_image_url, base_url).is_none())
    {
        let url = node.style.rare().mask_image_url.clone();
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            let _ = crate::html::set_decoded_mask_image_for_url_on_node(node, decoded, &url, base_url);
        }
    }
    for (index, source) in node
        .style
        .rare()
        .additional_mask_images
        .clone()
        .into_iter()
        .enumerate()
    {
        if source.url.is_empty()
            || (source.image_set_source.is_none()
                && crate::images::same_document_mask_fragment(&source.url, base_url).is_some())
            || node
                .mask_images
                .as_ref()
                .and_then(|images| {
                    images.has_for_source(index + 1, node.style.mask_source_key(index + 1)?).then_some(())
                })
                .is_some()
        {
            continue;
        }
        let url = source.url_for_dpr(1.0);
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            let _ = crate::html::set_decoded_mask_image_layer_for_url_on_node(
                node,
                index + 1,
                decoded,
                &url,
                base_url,
            );
        }
    }
    for child in &mut node.children {
        load_background_images(child, base_url);
    }
}

/// The standalone rasterizer's resource step (`rasterize_svg_to_rgba`, which
/// has no resource scheduler): decode the document's own `data:` images
/// before painting, through the same `attach_external_resource` the engine's
/// scheduler feeds, so paint stays cache-only. Repeats while an attached SVG
/// image brings in pending `data:` references of its own.
pub(crate) fn attach_data_url_resources(document: &mut crate::svg::SvgDocument) {
    let mut tried: Vec<String> = Vec::new();
    loop {
        let pending: Vec<String> = document.pending_external_resources("").into_iter()
            .filter(|url| url.starts_with("data:") && !tried.contains(url)).collect();
        if pending.is_empty() { return; }
        for url in pending {
            if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, "") {
                document.attach_external_resource(&url, "", decoded);
            }
            tried.push(url);
        }
    }
}

/// css-link-params-1 §2 (`param()` in an SVG image URL's fragment): the
/// parameters `#param(--name, value), param(...)` pass to the image, by
/// name, the last one winning. `None` when the fragment is not a parameter
/// list.
pub(crate) fn link_parameters_from_fragment(fragment: &str) -> Option<Vec<(String, String)>> {
    let mut params: Vec<(String, String)> = Vec::new();
    let mut rest = fragment.trim();
    if !rest.starts_with("param(") { return None; }
    while !rest.is_empty() {
        let inner = rest.strip_prefix("param(")?;
        let end = closing_parenthesis(inner)?;
        let (name, value) = inner[..end].split_once(',')?;
        let name = name.trim();
        if !name.starts_with("--") || name.len() < 3 { return None; }
        params.retain(|(existing, _)| existing != name);
        params.push((name.to_owned(), value.trim().to_owned()));
        rest = inner[end + 1..].trim_start();
        rest = rest.strip_prefix(',').map_or(rest, str::trim_start);
    }
    Some(params)
}

/// The index of the `)` closing an already-opened `(` in `text`.
fn closing_parenthesis(text: &str) -> Option<usize> {
    let mut depth = 1usize;
    text.char_indices().find_map(|(at, ch)| {
        match ch {
            '(' => depth += 1,
            ')' => { depth -= 1; if depth == 0 { return Some(at); } }
            _ => {}
        }
        None
    })
}

/// `value` with each `env(--name[, fallback])` replaced by the link
/// parameter of that name, else its fallback (css-link-params-1 §3: an SVG
/// image reads its parameters through `env()`). `None` when `value` has no
/// `env(--` reference.
pub(crate) fn substitute_link_parameters(value: &str, params: &[(String, String)]) -> Option<String> {
    if !value.contains("env(") { return None; }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    let mut changed = false;
    while let Some(at) = rest.find("env(") {
        let inner = &rest[at + 4..];
        let Some(end) = closing_parenthesis(inner) else { break };
        let args = &inner[..end];
        let (name, fallback) = args.split_once(',').map_or((args.trim(), ""), |(name, fallback)| (name.trim(), fallback.trim()));
        out.push_str(&rest[..at]);
        if name.starts_with("--") {
            match params.iter().rev().find(|(param, _)| param == name) {
                Some((_, value)) => out.push_str(value),
                None => out.push_str(fallback),
            }
            changed = true;
        } else {
            out.push_str(&rest[at..at + 4 + end + 1]);
        }
        rest = &inner[end + 1..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// Resolves the `env(--name)` references of an SVG image's attributes and
/// style sheets with its link parameters (`params`; the fallbacks when it
/// has none). Returns whether anything changed; a resolved document has no
/// references left, so applying it again changes nothing.
/// Whether an SVG image still has `env(--name)` references to resolve
/// ([`apply_link_parameters`]), checked before cloning a shared document.
pub(crate) fn link_parameters_pending(document: &crate::svg::SvgDocument) -> bool {
    fn has_reference(node: &crate::svg::SvgNode) -> bool {
        node.attributes.iter().any(|attr| attr.value.contains("env(--"))
            || (node.kind == crate::svg::SvgElementKind::Style && node.text.contains("env(--"))
            || node.children.iter().any(has_reference)
    }
    has_reference(&document.root)
}

pub(crate) fn apply_link_parameters(document: &mut crate::svg::SvgDocument, params: &[(String, String)]) -> bool {
    fn apply(node: &mut crate::svg::SvgNode, params: &[(String, String)]) {
        for attr in &mut node.attributes {
            if let Some(value) = substitute_link_parameters(&attr.value, params) { attr.value = value; }
        }
        if node.kind == crate::svg::SvgElementKind::Style
            && let Some(text) = substitute_link_parameters(&node.text, params)
        {
            node.text = text;
            node.text_runs.clear();
        }
        for child in &mut node.children { apply(child, params); }
    }
    if !link_parameters_pending(document) { return false; }
    apply(&mut document.root, params);
    true
}

/// css-link-params-1: `document` resolved with the `link-parameters` of the
/// element embedding it. The URL fragment's `param()`s override the
/// property's (WPT `css-linked-parameters-precedence-1`); the fallbacks fill
/// the rest. `None` when the element passes none or the document has no
/// `env(--name)` reference (then the decoded document already holds the
/// fragment's resolution).
pub(crate) fn document_with_link_parameters(document: &crate::svg::SvgDocument,
    params: Option<&crate::types::LinkParameters>) -> Option<crate::svg::SvgDocument>
{
    let params = params?;
    let source = document.link_source.as_deref()?;
    let mut merged = params.params.clone();
    if let Some(fragment) = source.target_id.as_deref().and_then(link_parameters_from_fragment) {
        merged.extend(fragment);
    }
    // The decoded document, with any external resources attached since,
    // over the unresolved tree.
    let mut resolved = document.clone();
    resolved.link_source = None;
    resolved.root = source.root.clone();
    apply_link_parameters(&mut resolved, &merged);
    Some(resolved)
}

/// [`document_with_link_parameters`] for an SVG background layer.
pub(crate) fn background_with_link_parameters<'a>(source: &'a crate::types::SvgBackgroundSource,
    params: Option<&crate::types::LinkParameters>) -> std::borrow::Cow<'a, crate::types::SvgBackgroundSource>
{
    match document_with_link_parameters(&source.document, params) {
        Some(document) => std::borrow::Cow::Owned(crate::types::SvgBackgroundSource {
            document: std::sync::Arc::new(document), ..source.clone() }),
        None => std::borrow::Cow::Borrowed(source),
    }
}

#[cfg(test)]
mod link_parameter_tests {
    use super::*;

    #[test]
    fn link_parameters_resolve_env_references_or_their_fallbacks() {
        let params = link_parameters_from_fragment("param(--color, green), param(--stroke, blue)").unwrap();
        assert_eq!(params, vec![("--color".into(), "green".into()), ("--stroke".into(), "blue".into())]);
        assert_eq!(substitute_link_parameters("env(--color, black)", &params).as_deref(), Some("green"));
        assert_eq!(substitute_link_parameters("env(--other, rgb(1, 2, 3))", &params).as_deref(), Some("rgb(1, 2, 3)"));
        assert_eq!(substitute_link_parameters("red", &params), None);
        assert!(link_parameters_from_fragment("myview").is_none());
        let mut doc = crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg'>\
            <rect fill='env(--bg, #101010)'/></svg>").unwrap();
        assert!(apply_link_parameters(&mut doc, &[]));
        assert_eq!(doc.root.children[0].attr("fill"), Some("#101010"));
        assert!(!apply_link_parameters(&mut doc, &[]));
    }
}
