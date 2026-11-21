//! Passes over a parsed subtree: `<picture>` resolution and list
//! numbering.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;
use crate::images::supports_image_mime_type as supported_image_type;

#[cfg(test)]
#[path = "post_process_change_tests.rs"]
mod post_process_change_tests;

pub(crate) fn parse_srcset_url_for(
    srcset: &str,
    sizes: Option<&str>,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
) -> Option<String> {
    parse_srcset_candidate_for(srcset, sizes, viewport_w, viewport_h, device_pixel_ratio)
        .map(|(url, _)| url)
}

/// The selected `srcset` candidate and its pixel density (a width
/// descriptor's density is its width over the source size).
pub(crate) fn parse_srcset_candidate_for(
    srcset: &str,
    sizes: Option<&str>,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
) -> Option<(String, f32)> {
    let mut candidates = parse_srcset_candidates(srcset);
    if candidates.is_empty() {
        return None;
    }

    let dpr = device_pixel_ratio.max(0.01);
    if candidates.iter().any(|c| c.width.is_some()) {
        let source_size = parse_sizes_width(sizes, viewport_w, viewport_h, device_pixel_ratio);
        // Normalize each width descriptor independently. Descriptorless
        // candidates retain their 1x density, even alongside width candidates.
        for candidate in &mut candidates {
            if let Some(width) = candidate.width {
                candidate.density = Some(width / source_size);
            }
        }
    }

    candidates
        .iter()
        .min_by(|a, b| {
            let ad = a.density.unwrap_or(1.0);
            let bd = b.density.unwrap_or(1.0);
            let a_good = ad >= dpr;
            let b_good = bd >= dpr;
            match (a_good, b_good) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (true, true) => ad.partial_cmp(&bd).unwrap_or(std::cmp::Ordering::Equal),
                (false, false) => bd.partial_cmp(&ad).unwrap_or(std::cmp::Ordering::Equal),
            }
        })
        .map(|c| (c.url.clone(), c.density.unwrap_or(1.0)))
}

pub(crate) fn responsive_image_preload_source(
    attrs: &crate::dom::attrs::AttrMap,
    base_url: &str,
    viewport_w: f32,
    viewport_h: f32,
    device_pixel_ratio: f32,
) -> Option<String> {
    if !attrs.get("rel").is_some_and(|rel| rel.split_ascii_whitespace()
        .any(|part| part.eq_ignore_ascii_case("preload")))
        || !attrs.get("as").is_some_and(|kind| kind.eq_ignore_ascii_case("image"))
        || attrs.get("media").is_some_and(|media|
            !crate::css::evaluate_media_for_device_pixel_ratio(media, viewport_w, viewport_h, device_pixel_ratio))
        || attrs.get("type").is_some_and(|kind| !kind.is_empty() && !supported_image_type(kind))
    {
        return None;
    }
    let srcset = attrs.get("imagesrcset")?;
    let source = parse_srcset_url_for(srcset, attrs.get("imagesizes").map(String::as_str),
        viewport_w, viewport_h, device_pixel_ratio)
        .or_else(|| attrs.get("href").cloned())?;
    Some(resolve_url(&source, base_url))
}

const IMAGE_FALLBACK_SOURCE_ATTRS: &[&str] = &[
    "src",
    "data-src",
    "data-lazy-src",
    "data-original",
    "data-original-src",
    "data-hi-res-src",
];

const IMAGE_SRCSET_SOURCE_ATTRS: &[&str] = &[
    "srcset",
    "data-srcset",
    "data-lazy-srcset",
    "data-original-srcset",
    "data-hi-res-srcset",
];

fn image_source_attr_with<'a, F>(mut get: F, names: &[&str]) -> Option<&'a str>
where
    F: FnMut(&str) -> Option<&'a String>,
{
    names.iter().find_map(|name| {
        get(name)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    })
}

pub(crate) fn image_fallback_source_attrs(attributes: &crate::dom::attrs::AttrMap) -> Option<&str> {
    image_source_attr_with(|name| attributes.get(name), IMAGE_FALLBACK_SOURCE_ATTRS)
}

pub(crate) fn image_fallback_source(node: &WebCore) -> Option<&str> {
    match node.tag.as_str() {
        // A video's image is its poster frame.
        "video" => return node.attributes.get("poster").map(String::as_str)
            .filter(|value| !value.trim().is_empty()),
        "object" | "embed" => return node.embedded_image_source(),
        _ => {}
    }
    image_source_attr_with(
        |name| node.attributes.get(name),
        IMAGE_FALLBACK_SOURCE_ATTRS,
    )
}

pub(crate) fn image_srcset_source_attrs(attributes: &crate::dom::attrs::AttrMap) -> Option<&str> {
    image_source_attr_with(|name| attributes.get(name), IMAGE_SRCSET_SOURCE_ATTRS)
}

pub(crate) fn image_srcset_source(node: &WebCore) -> Option<&str> {
    image_source_attr_with(|name| node.attributes.get(name), IMAGE_SRCSET_SOURCE_ATTRS)
}

#[derive(Debug)]
struct SrcsetCandidate {
    url: String,
    width: Option<f32>,
    density: Option<f32>,
}

fn parse_srcset_candidates(srcset: &str) -> Vec<SrcsetCandidate> {
    let mut candidates = Vec::new();
    for entry in split_srcset_entries(srcset) {
        let entry = entry.trim_matches(srcset_whitespace);
        if entry.is_empty() {
            continue;
        }
        let mut parts = entry.split(srcset_whitespace).filter(|part| !part.is_empty());
        let url = match parts.next() {
            Some(u) if !u.is_empty() => u,
            _ => continue,
        };
        let mut width: Option<f32> = None;
        let mut density: Option<f32> = None;
        let mut invalid = false;
        for descriptor in parts {
            if let Some(w_str) = descriptor.strip_suffix('w') {
                if width.is_some() || density.is_some() {
                    invalid = true;
                    break;
                }
                match w_str.parse::<u32>() {
                    Ok(w) if w > 0 => width = Some(w as f32),
                    _ => {
                        invalid = true;
                        break;
                    }
                }
            } else if let Some(x_str) = descriptor.strip_suffix('x') {
                if density.is_some() || width.is_some() {
                    invalid = true;
                    break;
                }
                match x_str.parse::<f32>() {
                    Ok(x) if x.is_finite() && x > 0.0 => density = Some(x),
                    _ => {
                        invalid = true;
                        break;
                    }
                }
            } else {
                invalid = true;
                break;
            }
        }
        if invalid {
            continue;
        }
        candidates.push(SrcsetCandidate {
            url: url.to_string(),
            width,
            density,
        });
    }
    candidates
}

fn split_srcset_entries(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut position = 0;
    while position < bytes.len() {
        while position < bytes.len()
            && (bytes[position] == b',' || srcset_whitespace(bytes[position] as char)) {
            position += 1;
        }
        let start = position;
        // HTML collects the entire non-whitespace URL first. Commas inside
        // crop queries and data URLs are not candidate separators.
        while position < bytes.len() && !srcset_whitespace(bytes[position] as char) {
            position += 1;
        }
        if start == position { break; }
        if bytes[position - 1] == b',' {
            let mut end = position;
            while end > start && bytes[end - 1] == b',' { end -= 1; }
            out.push(&input[start..end]);
            continue;
        }
        let mut in_parens = false;
        while position < bytes.len() {
            match bytes[position] {
                b'(' if !in_parens => in_parens = true,
                b')' if in_parens => in_parens = false,
                b',' if !in_parens => break,
                _ => {},
            }
            position += 1;
        }
        out.push(&input[start..position]);
        if position < bytes.len() { position += 1; }
    }
    out
}

fn srcset_whitespace(character: char) -> bool {
    matches!(character, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

fn parse_sizes_width(sizes: Option<&str>, viewport_w: f32, viewport_h: f32, device_pixel_ratio: f32) -> f32 {
    let viewport_w = viewport_w.max(1.0);
    let viewport_h = viewport_h.max(1.0);
    let Some(sizes) = sizes else {
        return viewport_w;
    };
    for item in split_comma_list(sizes) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (condition, length) = split_size_condition(item);
        if !condition.is_empty() && !crate::css::evaluate_media_for_device_pixel_ratio(condition, viewport_w, viewport_h, device_pixel_ratio) {
            continue;
        }
        if let Some(length) = crate::css::value_parse::parse_length_checked(length) {
            let resolved = length.resolve_vp(16.0, viewport_w, 16.0, viewport_w, viewport_h);
            if resolved > 0.0 {
                return resolved;
            }
        }
    }
    viewport_w
}

fn split_size_condition(item: &str) -> (&str, &str) {
    let mut depth = 0usize;
    for (idx, ch) in item.char_indices().rev() {
        match ch {
            ')' => depth += 1,
            '(' => depth = depth.saturating_sub(1),
            c if c.is_ascii_whitespace() && depth == 0 => {
                return (item[..idx].trim(), item[idx..].trim());
            }
            _ => {}
        }
    }
    ("", item.trim())
}

fn split_comma_list(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&input[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&input[start..]);
    out
}

/// Resolve the best `<source>` for a `<picture>` element and set it on the child `<img>`.
pub(crate) fn resolve_picture_source_for_device_pixel_ratio(
    picture: &mut WebCore,
    base_url: &str,
    vw: f32,
    vh: f32,
    device_pixel_ratio: f32,
) -> bool {
    select_picture_source(picture, base_url, vw, vh, device_pixel_ratio).0
}

fn select_picture_source(
    picture: &mut WebCore, base_url: &str, vw: f32, vh: f32, device_pixel_ratio: f32,
) -> (bool, Option<u32>) {
    // Find the first matching <source>. In a <picture> context only `srcset`
    // participates in image candidate selection; `source[src]` is for media
    // elements and must not replace the fallback <img>.
    let mut best_url: Option<(String, f32)> = None;
    let mut dimensions = None;
    for child in &picture.children {
        if child.tag != "source" {
            continue;
        }
        if let Some(typ) = child.attributes.get("type") {
            let typ = typ.trim();
            if !typ.is_empty() && !supported_image_type(typ) {
                continue;
            }
        }
        // Check media query if present
        if let Some(media) = child.attributes.get("media") {
            if vw > 0.0 || vh > 0.0 {
                if !crate::css::evaluate_media_for_device_pixel_ratio(media, vw, vh, device_pixel_ratio) {
                    continue;
                }
            } else {
                // Viewport unknown — skip conditional sources
                continue;
            }
        }
        // Extract URL from srcset. Lazy-loading libraries often stash the
        // same candidate list in data-*srcset until script promotes it.
        if let Some(srcset) = image_srcset_source(child) {
            let sizes = child
                .attributes
                .get("sizes")
                .map(|s| s.as_str())
                .or_else(|| {
                    picture
                        .children
                        .iter()
                        .find(|c| c.tag == "img")
                        .and_then(|img| img.attributes.get("sizes"))
                        .map(|s| s.as_str())
                });
            if let Some((url, density)) = parse_srcset_candidate_for(srcset, sizes, vw, vh, device_pixel_ratio) {
                // The chosen `<source>` candidate's density is the image's
                // current pixel density, as for `<img srcset>`.
                best_url = Some((url, if density.is_finite() && density > 0.0 { density } else { 1.0 }));
                if child.attributes.contains_key("width") || child.attributes.contains_key("height") {
                    let dimension = |name| child.attributes.get(name)
                        .and_then(|value| parse_html_dimension(value)).map(HtmlDimension::css_length);
                    dimensions = Some(ImageDimensionHints {
                        width: dimension("width"), height: dimension("height"),
                    });
                }
                break; // First matching source wins
            }
        }
    }

    if let Some((url, density)) = best_url {
        // Find the child <img> and set its src + dimensions from the source
        for child in &mut picture.children {
            if child.tag == "img" {
                // Only the RESOLVED url changes. `src` is the author's content
                // attribute and picking a `<source>` does not rewrite it —
                // `img.src` still reads back what the markup said, and the
                // chosen candidate is what `currentSrc` reports. Overwriting
                // the attribute made `<picture>` mutate the document.
                let density_changed = child.image_source_density != density;
                child.image_source_density = density;
                let changed = apply_resolved_image_source(child, &url, base_url, dimensions) | density_changed;
                return (true, changed.then_some(child.node_id));
            }
        }
    }
    (false, None)
}

/// Post-pass: re-resolve `<picture>` elements with real viewport dimensions.
pub fn resolve_picture_elements(node: &mut WebCore, base_url: &str, vw: f32, vh: f32) {
    resolve_picture_elements_for_device_pixel_ratio(node, base_url, vw, vh, 1.0);
}

pub fn resolve_picture_elements_for_device_pixel_ratio(
    node: &mut WebCore,
    base_url: &str,
    vw: f32,
    vh: f32,
    device_pixel_ratio: f32,
) {
    let _ = reselect_image_sources_for_device_pixel_ratio(node, base_url, vw, vh, device_pixel_ratio);
}

pub(crate) fn css_content_image_source(node: &WebCore) -> Option<std::sync::Arc<str>> {
    let value = crate::types::checked_content_image(node)?;
    let image = value.image.as_ref()?;
    Some(image.url.clone())
}

/// Return changed identities so the frame can rearm previously requested sources.
pub(crate) fn reselect_image_sources_for_device_pixel_ratio(
    node: &mut WebCore,
    base_url: &str,
    vw: f32,
    vh: f32,
    device_pixel_ratio: f32,
) -> Vec<u32> {
    fn walk(node: &mut WebCore, base_url: &str, vw: f32, vh: f32,
        device_pixel_ratio: f32, changed: &mut Vec<u32>) {
    if node.tag == "picture" {
        let (source_matched, changed_image) = select_picture_source(
            node,
            base_url,
            vw,
            vh,
            device_pixel_ratio,
        );
        if let Some(id) = changed_image { changed.push(id); }
        for child in &mut node.children {
            if child.tag == "img" && source_matched {
                continue;
            } else {
                walk(child, base_url, vw, vh, device_pixel_ratio, changed);
            }
        }
        if node.children.iter().any(|child| child.layout.layout_dirty || child.has_dirty_layout_descendant) {
            node.has_dirty_layout_descendant = true;
        }
        if node.children.iter().any(|child| child.cascade_dirty || child.has_dirty_descendant) {
            node.has_dirty_descendant = true;
        }
        return;
    } else if node.tag == "img" {
        if resolve_img_source_for_device_pixel_ratio(node, base_url, vw, vh, device_pixel_ratio) {
            changed.push(node.node_id);
        }
    } else if node.is_image_element() {
        if let Some(src) = image_fallback_source(node).map(str::to_string) {
            apply_resolved_image_source(node, &src, base_url, None);
        }
    }
    for child in &mut node.children {
        walk(child, base_url, vw, vh, device_pixel_ratio, changed);
        if child.layout.layout_dirty || child.has_dirty_layout_descendant {
            node.has_dirty_layout_descendant = true;
        }
        if child.cascade_dirty || child.has_dirty_descendant {
            node.has_dirty_descendant = true;
        }
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            walk(child, base_url, vw, vh, device_pixel_ratio, changed);
            if child.layout.layout_dirty || child.has_dirty_layout_descendant {
                node.has_dirty_layout_descendant = true;
            }
            if child.cascade_dirty || child.has_dirty_descendant {
                node.has_dirty_descendant = true;
            }
        }
    }
    }
    let mut changed = Vec::new();
    walk(node, base_url, vw, vh, device_pixel_ratio, &mut changed);
    changed
}

pub(crate) fn resolve_img_source_for_device_pixel_ratio(
    node: &mut WebCore,
    base_url: &str,
    vw: f32,
    vh: f32,
    device_pixel_ratio: f32,
) -> bool {
    if node.tag == "input" && node.is_image_element() {
        if let Some(src) = node.attributes.get("src").cloned() {
            return apply_resolved_image_source(node, &src, base_url, None);
        }
        return false;
    }
    if let Some(srcset) = image_srcset_source(node) {
        let sizes = node.attributes.get("sizes").map(|s| s.as_str());
        if let Some((best, density)) = parse_srcset_candidate_for(srcset, sizes, vw, vh, device_pixel_ratio) {
            // HTML "current pixel density": the selected candidate's density
            // divides the image's natural size (a 0.5x image lays out at
            // twice its bitmap size; WPT css-images `image-set-resolution-*`
            // references use `<img srcset="... 0.5x">`).
            let density = if density.is_finite() && density > 0.0 { density } else { 1.0 };
            let density_changed = node.image_source_density != density;
            node.image_source_density = density;
            return apply_resolved_image_source(node, &best, base_url, None) | density_changed;
        }
    }
    // A generated image (a list marker from `image-set()`) carries the
    // resolution its generator chose; an authored `src` is 1x.
    if !node.generated_content_image { node.image_source_density = 1.0; }
    if let Some(src) = image_fallback_source(node) {
        let src = src.to_string();
        return apply_resolved_image_source(node, &src, base_url, None);
    } else if node.owns_native_image_request() || node.tag == "img" && !node.resolved_src.is_empty() {
        return apply_resolved_image_source(node, "", base_url, None);
    }
    false
}

fn apply_resolved_image_source(
    node: &mut WebCore,
    raw_url: &str,
    base_url: &str,
    dimensions: Option<ImageDimensionHints>,
) -> bool {
    let mut preserve_current = false;
    let mut changed = if raw_url == node.resolved_src {
        false
    } else {
        let resolved = if raw_url.is_empty() { String::new() } else { resolve_url(raw_url, base_url) };
        let changed = node.resolved_src != resolved;
        if changed {
            preserve_current = node.begin_native_image_request(&resolved);
            node.resolved_src = resolved;
        }
        changed
    };
    // HTML's null selected source is terminal, including the initial empty
    // selection. It aborts current/pending requests without fetching the page URL.
    let empty_request = raw_url.is_empty() && node.owns_native_image_request();
    if empty_request && !node.image_load_failed {
        if !changed { node.begin_native_image_request(""); }
        changed = true;
    }

    let dimensions_changed = node.selected_source_dimensions.as_deref() != dimensions.as_ref();
    if dimensions_changed {
        node.selected_source_dimensions = dimensions.map(std::sync::Arc::new);
        node.cascade_dirty = true;
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.paint_dirty = true;
    }

    if changed {
        node.image_load_failed = empty_request;
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.paint_dirty = true;
        if !preserve_current {
            node.image_is_fallback = false;
            node.clear_native_image_payload();
        }
    }
    changed
}

pub(crate) fn number_lists(node: &mut WebCore) {
    number_lists_with_changes(node);
}

pub(crate) fn number_lists_with_changes(node: &mut WebCore) -> bool {
    let mut changed = false;
    if node.tag == "ol" {
        let mut idx = 1i32;
        for child in &mut node.children {
            if child.tag == "li" {
                if child.style.list_index != idx {
                    std::sync::Arc::make_mut(&mut child.style).list_index = idx;
                    changed = true;
                }
                idx += 1;
            }
        }
    }
    for child in &mut node.children {
        changed |= number_lists_with_changes(child);
    }
    changed
}

/// Finalize the same light-tree nodes as the streaming EOF pass, reporting
/// real changes without clearing dirtiness established by earlier mutations.
/// Whether `node` is an HTML `<template>` whose `shadowrootmode` is `open`
/// or `closed` (any other value is the "none" state, HTML §4.12.3).
pub(crate) fn has_valid_shadowrootmode(node: &WebCore) -> bool {
    crate::dom::template::is_html_template(node)
        && node.attributes.get("shadowrootmode")
            .is_some_and(|mode| mode.eq_ignore_ascii_case("open") || mode.eq_ignore_ascii_case("closed"))
}

/// DOM §4.2.14 "valid shadow host name": the HTML elements `attachShadow()`
/// accepts, and autonomous custom elements.
pub(crate) fn is_valid_shadow_host(tag: &str, namespace: &crate::types::Namespace) -> bool {
    namespace == &crate::types::Namespace::Html
        && (matches!(tag, "article" | "aside" | "blockquote" | "body" | "div" | "footer" | "h1" | "h2"
            | "h3" | "h4" | "h5" | "h6" | "header" | "main" | "nav" | "p" | "section" | "span")
            || crate::types::custom_elements::valid_custom_element_name(tag))
}

/// HTML §13.2.6.4.4, a `template` start tag with a `shadowrootmode`: whether
/// `template`, inserted into an element named `parent_tag` after `siblings`,
/// becomes that element's declarative shadow root rather than an ordinary
/// template. The first such template on a valid host does; a later one, or
/// one on a host that cannot take a shadow root, is an ordinary template
/// (Chrome and the spec agree: `attachShadow` fails and the template is
/// inserted normally). The parser keeps the chosen template's children on it
/// until `post_process_node` turns them into the shadow tree.
pub(crate) fn declarative_shadow_template(
    template: &WebCore,
    parent_tag: &str,
    parent_namespace: &crate::types::Namespace,
    siblings: &[WebCore],
) -> bool {
    has_valid_shadowrootmode(template)
        && is_valid_shadow_host(parent_tag, parent_namespace)
        && !siblings.iter().any(has_valid_shadowrootmode)
}

pub(crate) fn finalize_streamed_tree(node: &mut WebCore, base_url: &str) -> bool {
    fn post_process(node: &mut WebCore, base_url: &str) -> bool {
        let mut changed = false;
        for child in &mut node.children {
            changed |= post_process(child, base_url);
        }
        changed | crate::html::parser::HtmlParser::post_process_node_with_changes(node, base_url)
    }
    let changed = post_process(node, base_url);
    changed | number_lists_with_changes(node)
}

impl crate::html::parser::HtmlParser {
    /// Finish an element the tree builder has closed, before it joins its
    /// parent (`parent`: the parent's tag, namespace and children so far).
    ///
    /// A `<template>`'s children were built on it, out of every tree, while
    /// it was open; they are its CONTENT (parsing §13.2.6.1, "appropriate
    /// place for inserting a node": "if the adjusted insertion location is
    /// inside a template element, let it instead be inside the template
    /// element's template contents"), so they move into its content fragment
    /// here and the element joins the tree empty. The one exception is the
    /// template that becomes its parent's declarative shadow root
    /// (`declarative_shadow_template`), whose children `post_process_node`
    /// turns into the shadow tree when the parent finishes.
    pub(crate) fn finish_element(
        &mut self,
        node: &mut WebCore,
        parent: Option<(&str, &Namespace, &[WebCore])>,
    ) {
        if crate::dom::template::is_html_template(node)
            && !parent.is_some_and(|(tag, namespace, siblings)| {
                declarative_shadow_template(node, tag, namespace, siblings)
            })
        {
            self.stage_template_content(node);
        }
        Self::post_process_node(node, &self.base_url);
    }

    /// Move `template`'s children into a new content fragment (see
    /// `finish_element`); `public_api` hands the fragments to the document.
    #[inline(never)]
    pub(crate) fn stage_template_content(&mut self, template: &mut WebCore) {
        let fragment = self.arena.create_document_fragment();
        self.arena.set_template_content(crate::dom::arena::NodeId(template.node_id), fragment);
        self.next_node_id = self.next_node_id.max(fragment.0 + 1);
        let mut content = WebCore::new("#document-fragment");
        content.node_id = fragment.0;
        apply_property(std::sync::Arc::make_mut(&mut content.style), "display", "none");
        content.children = std::mem::take(&mut template.children);
        self.template_contents.push(content);
    }

    /// Post-processing applied to a node after its children have been parsed.
    pub(crate) fn post_process_node(node: &mut WebCore, base_url: &str) {
        Self::post_process_node_with_changes(node, base_url);
    }

    pub(crate) fn post_process_node_with_changes(node: &mut WebCore, base_url: &str) -> bool {
        let mut changed = false;
        // Declarative Shadow DOM: <template shadowrootmode="open|closed">
        // Convert the template's children into a shadow root on the parent.
        //
        // Only the template the tree builder kept as a declarative shadow
        // root (`declarative_shadow_template`): the first one with a valid
        // mode on a host that can take a shadow root. Any other template has
        // its children in its content, like every template.
        let shadow_template = (node.shadow_root.is_none()
            && is_valid_shadow_host(&node.tag, node.namespaces.namespace()))
            .then(|| node.children.iter().position(has_valid_shadowrootmode))
            .flatten();
        if let Some(shadow_template) = shadow_template {
            changed = true;
            let mut shadow_children = Vec::new();
            let mut shadow_stylesheets = Vec::new();
            let mut shadow_mode = crate::types::ShadowMode::Open;
            // Extract the template with shadowrootmode
            let mut index = 0;
            node.children.retain(|c| {
                index += 1;
                if index - 1 == shadow_template {
                    if let Some(mode) = c.attributes.get("shadowrootmode") {
                        shadow_mode = if mode == "closed" {
                            crate::types::ShadowMode::Closed
                        } else {
                            crate::types::ShadowMode::Open
                        };
                        // Collect template children as shadow tree. A
                        // `<style>`/`<link>` both feeds the scoped sheet and
                        // stays a child: it is a sibling for `:nth-child()`
                        // and the tree-structural pseudo-classes (WPT
                        // `invalidation/nth-last-child-in-shadow-root`).
                        for child in &c.children {
                            shadow_children.push(child.clone());
                        }
                        return false; // remove the template from light DOM
                    }
                }
                true
            });
            // Every `<style>`/`<link rel=stylesheet>` of the shadow tree, in
            // tree order, at any depth (a nested host's light children are
            // this tree's too; a `<template>`'s are inert content), with the
            // element a prelude-less `@scope` in it scopes to: its parent,
            // or the host for one directly in the root (css-cascade-6
            // §2.2.1; WPT css-cascade `scope-part`). The same walk as
            // `Document::resync_shadow_style_sources`.
            fn collect_shadow_sheets(nodes: &[WebCore], parent: u32,
                sheets: &mut Vec<crate::types::DocumentStylesheet>, roots: &mut Vec<u32>) {
                for child in nodes {
                    let attr = |name: &str| child.attributes.get(name).cloned().unwrap_or_default();
                    match child.tag.as_str() {
                        "template" => {}
                        "style" => {
                            let css = if child.text.is_empty() { child.text_content() } else { child.text.clone() };
                            sheets.push(crate::types::DocumentStylesheet::Inline { css: css.into(), media: attr("media") });
                            roots.push(parent);
                        }
                        "link" if attr("rel").split_ascii_whitespace().any(|rel| rel.eq_ignore_ascii_case("stylesheet"))
                            && !child.attributes.contains_key("disabled") => {
                            if !attr("href").is_empty() {
                                sheets.push(crate::types::DocumentStylesheet::Linked { href: attr("href"), media: attr("media") });
                                roots.push(parent);
                            }
                        }
                        _ => collect_shadow_sheets(&child.children, child.node_id, sheets, roots),
                    }
                }
            }
            let mut style_scope_roots = Vec::new();
            collect_shadow_sheets(&shadow_children, node.node_id, &mut shadow_stylesheets, &mut style_scope_roots);
            if !shadow_children.is_empty() || !shadow_stylesheets.is_empty() {
                for child in &mut shadow_children {
                    post_process_shadow_subtree(child, base_url);
                }
                // Start with UA stylesheet so shadow tree gets default styles
                let mut stylesheet = crate::css::ua_stylesheet();
                for (sheet, root) in shadow_stylesheets.iter().zip(&style_scope_roots) {
                    if let crate::types::DocumentStylesheet::Inline { css, media } = sheet {
                        if !crate::css::evaluate_media(media, 0.0, 0.0) {
                            continue;
                        }
                        // Author origin: a shadow root's own `<style>` outranks the
                        // UA sheet it is layered on, the same as a document's.
                        let first = stylesheet.rules.len();
                        stylesheet.parse_and_add_author(css);
                        stylesheet.scope_implicit_roots_from(first, *root);
                    }
                }
                node.shadow_root = Some(Box::new(crate::types::ShadowRoot {
                    children: shadow_children,
                    stylesheet,
                    document_stylesheets: shadow_stylesheets,
                    style_scope_roots,
                    mode: shadow_mode,
                    node_id: crate::dom::arena::next_shadow_node_id(),
                    delegates_focus: false,
                    slot_assignment: crate::types::SlotAssignment::Named,
                    clonable: false,
                    serializable: false,
                    adopted_stylesheets: Vec::new(),
                    slot_own_children: Vec::new(),
                    manual_slots: Vec::new(),
                }));
            }
        }

        // <form> inside <table>: browsers treat form as transparent (display:contents)
        // so it doesn't break table row structure.
        if matches!(node.tag.as_str(), "table" | "thead" | "tbody" | "tfoot") {
            for child in &mut node.children {
                if child.tag == "form" && child.style.box_.display != Display::Contents {
                    std::sync::Arc::make_mut(&mut child.style).box_.display = Display::Contents;
                    changed = true;
                }
            }
        }
        // <select>: keep option children in the DOM for CSS styling.
        // The selected option's text is shown inline; others are display:none.
        // When the dropdown opens, all options are rendered as a popup.
        if node.tag == "select" {
            let mut previous = Vec::new();
            crate::html::forms::for_each_option_mut(node, &mut |option, _| {
                previous.push((option.selectedness, option.dirty_selectedness));
            });
            // `<option selected>` in the markup seeds SELECTEDNESS, exactly as
            // `<input checked>` seeds checkedness, and the attribute stays put
            // as the default a form reset restores to.
            //
            // Then the selectedness setting algorithm decides what a document
            // with no `selected` anywhere shows. ⛔ Its auto-select step is
            // guarded on a display size of 1, so a DROP-DOWN lands on its first
            // enabled option and a LIST BOX is left with nothing selected —
            // which is the state HTML says it starts in. This used to default
            // an index to 0 unconditionally and every list box opened with a
            // highlighted first row.
            crate::html::forms::for_each_option_mut(node, &mut |option, _| {
                option.selectedness = option.attributes.contains_key("selected");
                option.dirty_selectedness = false;
            });
            crate::html::forms::run_selectedness_setting_algorithm(node);
            let mut index = 0;
            crate::html::forms::for_each_option_mut(node, &mut |option, _| {
                changed |= previous[index] != (option.selectedness, option.dirty_selectedness);
                index += 1;
            });

            // The options are hidden either way: a drop-down shows one label,
            // and a list box's rows are painted by the control itself rather
            // than laid out as boxes.
            fn hide_options(node: &mut WebCore) -> bool {
                let mut changed = false;
                for child in &mut node.children {
                    if matches!(child.tag.as_str(), "option" | "optgroup") {
                        if child.style.box_.display != Display::None {
                            apply_property(
                                std::sync::Arc::make_mut(&mut child.style),
                                "display",
                                "none",
                            );
                            changed = true;
                        }
                        changed |= hide_options(child);
                    }
                }
                changed
            }
            changed |= hide_options(node);

            // ⛔ NO display text node. A drop-down's label is not a child of
            // the select — the author never wrote it, and inventing one put a
            // text node in `childNodes` that doubled `textContent` and came
            // back duplicated through every serialize/reparse round
            // (`<option>Thin</option>Thin` became `ThinThin`).
            //
            // Nothing needed it: the painter reads the label straight off the
            // option whose selectedness is set (`display_list_builder`), which
            // is also the only reading that tracks a selection the user has
            // changed since parse.
            // Set overflow hidden so options don't leak
            if node.style.box_.overflow_x != Overflow::Hidden || node.style.box_.overflow_y != Overflow::Hidden {
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "overflow",
                    "hidden",
                );
                changed = true;
            }
        }
        // <input>: seed the control's state from its content attributes.
        if node.tag == "input" {
            // `<input checked>` in the markup seeds CHECKEDNESS, and the
            // attribute stays as the default a reset restores to. The
            // `defaultChecked` attribute this used to invent was never a
            // content attribute — `defaultChecked` is the IDL name for the
            // `checked` attribute, which is right here.
            if node.attributes.contains_key("checked") && !node.checkedness {
                node.checkedness = true;
                changed = true;
            }
            // "Invoke the value sanitization algorithm, if one is defined for
            // the type attribute's state." For a range that is what turns a
            // step-mismatched or out-of-bounds `value` into the number the
            // control actually holds, before anything paints or reads it.
            let previous_value = node.value_state.clone();
            let previous_dirty = node.dirty_value;
            crate::html::forms::seed_input_value(node);
            changed |= previous_value != node.value_state || previous_dirty != node.dirty_value;
            let input_type = node
                .attributes
                .get("type")
                .map(|s| s.as_str())
                .unwrap_or("text");
            match input_type {
                "submit" | "button" | "reset" => {
                    let label =
                        node.attributes
                            .get("value")
                            .cloned()
                            .unwrap_or_else(|| match input_type {
                                "submit" => "Submit".to_string(),
                                "reset" => "Reset".to_string(),
                                _ => String::new(),
                            });
                    if !label.is_empty() && !(node.children.len() == 1
                        && node.children[0].tag == "#text" && node.children[0].text == label
                        && node.children[0].attributes.is_empty() && node.children[0].children.is_empty()
                        && node.children[0].shadow_root.is_none())
                    {
                        node.children.clear();
                        let mut text_node = WebCore::new("#text");
                        text_node.text = label;
                        node.children.push(text_node);
                        changed = true;
                    }
                }
                "image" => {
                    // Image input: treat src like <img src>
                    if let Some(src) = node.attributes.get("src").cloned() {
                        let resolved = resolve_url(&src, base_url);
                        if node.resolved_src != resolved {
                            node.resolved_src = resolved;
                            changed = true;
                        }
                    }
                }
                _ => {}
            }
        }
        changed
    }
}

fn post_process_shadow_subtree(node: &mut WebCore, base_url: &str) {
    for child in &mut node.children {
        post_process_shadow_subtree(child, base_url);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            post_process_shadow_subtree(child, base_url);
        }
    }
    crate::html::parser::HtmlParser::post_process_node(node, base_url);
}
