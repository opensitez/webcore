//! Image loading and decoding.

#![allow(unused_imports)]
use crate::css::*;
use crate::types::*;
use webmedia::bitmap::premultiply_rgba;

pub(crate) mod cache;
mod gif_reader;
pub mod stream;

/// UA broken-image indicator size in CSS pixels, independent of device scale.
pub(crate) const BROKEN_IMAGE_ICON_SIZE: f32 = 16.0;

/// Formats available to image candidate selection, matching the bitmap
/// decoder and the SVG document path. MIME parameters do not change essence.
pub(crate) fn supports_image_mime_type(mime: &str) -> bool {
    matches!(mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
            | "image/bmp" | "image/svg+xml" | "image/avif" | "image/jxl"
            | "image/apng" | "image/x-icon" | "image/vnd.microsoft.icon")
}

// ─── Image loading ─────────────────────────────────────────────────────────

/// Resolve a URL against a base URL.
pub fn resolve_url(src: &str, base_url: &str) -> String {
    if src.is_empty() {
        return base_url.to_string();
    }
    if src.starts_with("data:") {
        return src.to_string();
    }
    if let Some(path) = src.strip_prefix("file://") {
        return path.to_string();
    }
    if base_url.starts_with("http://") || base_url.starts_with("https://") {
        if let Some(base) = crate::dom::url::parse(base_url, None)
            && let Some(url) = crate::dom::url::parse(src, Some(&base))
        {
            return url.href();
        }
    }
    if src.contains("://") {
        return src.to_string();
    }

    // Strip "./" prefix
    let src = src.strip_prefix("./").unwrap_or(src);

    if base_url.starts_with("http://") || base_url.starts_with("https://") {
        let scheme_end = base_url.find("://").unwrap(); // safe: starts_with guarantees this
        let after_scheme = &base_url[scheme_end + 3..];

        // Origin = scheme + host (no path)
        let origin = match after_scheme.find('/') {
            Some(i) => &base_url[..scheme_end + 3 + i],
            None => base_url,
        };

        if src.starts_with("//") {
            let scheme = &base_url[..scheme_end + 1]; // "https:" or "http:"
            return format!("{}{}", scheme, src);
        }
        if src.starts_with('/') {
            return format!("{}{}", origin, src);
        }
        // Relative path — resolve against directory of base URL
        let dir = match after_scheme.rfind('/') {
            Some(i) => &base_url[..scheme_end + 3 + i + 1], // include trailing slash
            None => {
                // Base has no path (e.g. "https://example.com") — treat as root
                return format!("{}/{}", origin, src);
            }
        };
        return format!("{}{}", dir, src);
    }
    // File or local path
    if src.starts_with('/') || base_url.is_empty() {
        return src.to_string();
    }
    let base_path = base_url.strip_prefix("file://").unwrap_or(base_url);
    let base_path = std::path::Path::new(base_path);
    let base_dir =
        if base_path.is_dir() || base_url.ends_with('/') || base_path.extension().is_none() {
            base_path
                .to_string_lossy()
                .trim_end_matches('/')
                .to_string()
        } else {
            base_path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        };
    if base_dir.is_empty() {
        src.to_string()
    } else {
        format!("{}/{}", base_dir, src)
    }
}

/// Set decoded image data on a node.
/// Dimensions are NOT baked into the style here — the layout engine handles
/// aspect-ratio sizing after the CSS cascade has set any explicit width/height.
pub fn set_image_on_node(node: &mut WebCore, data: Vec<u8>, w: u32, h: u32) {
    node.image_load_failed = false;
    node.image_is_fallback = false;
    node.svg_document = None;
    node.image_data = Some(std::sync::Arc::new(data));
    node.image_data_width = w;
    node.image_data_height = h;
    node.image_width = w;
    node.image_height = h;
    node.animated_image = None;
    node.animated_image_frame = 0;
    node.animated_image_last_tick = None;
    if node.owns_native_image_request() {
        let source = node.resolved_src.clone();
        node.publish_native_image_request(&source, false, false);
    }
}

/// Set decoded image (raster or SVG) on an img node.
/// SVGs are parsed into the native SVG tree and rasterized at paint size.
pub fn set_decoded_image_on_node(node: &mut WebCore, decoded: DecodedImage) {
    set_decoded_image_payload_on_node(node, decoded);
    if node.owns_native_image_request() {
        let source = node.resolved_src.clone();
        node.publish_native_image_request(&source, false, false);
    }
}

pub(crate) fn set_decoded_image_payload_on_node(node: &mut WebCore, decoded: DecodedImage) {
    node.image_load_failed = false;
    node.image_is_fallback = false;
    match decoded {
        DecodedImage::Raster(data, w, h) => {
            node.svg_document = None;
            node.image_data = Some(data);
            node.image_data_width = w;
            node.image_data_height = h;
            node.image_width = w;
            node.image_height = h;
            node.animated_image = None;
            node.animated_image_frame = 0;
            node.animated_image_last_tick = None;
        }
        DecodedImage::Animated(animated) => {
            node.svg_document = None;
            node.image_data = animated.frames.first().map(|frame| frame.pixels.clone());
            node.image_data_width = animated.width;
            node.image_data_height = animated.height;
            node.image_width = animated.intrinsic_width;
            node.image_height = animated.intrinsic_height;
            node.animated_image = Some(animated);
            node.animated_image_frame = 0;
            node.animated_image_last_tick = Some(std::time::Instant::now());
        }
        DecodedImage::Svg(markup, iw, ih) => {
            node.svg_document = crate::svg::parse_svg_document(&markup).ok();
            set_svg_image_dimensions(node, iw, ih);
        }
        DecodedImage::SvgDocument(doc, iw, ih) => {
            node.svg_document = Some((*doc).clone());
            set_svg_image_dimensions(node, iw, ih);
        }
    }
    if let Some(doc) = node.svg_document.as_mut() {
        doc.image_document = true;
        if doc.resource_base.is_none() && !node.resolved_src.is_empty() {
            doc.resource_base = Some(node.resolved_src.clone());
        }
    }
}

fn set_svg_image_dimensions(node: &mut WebCore, iw: f32, ih: f32) {
    node.image_data = None;
    node.svg_viewbox_w = iw;
    node.svg_viewbox_h = ih;
    node.image_data_width = 0;
    node.image_data_height = 0;
    node.image_width = iw.ceil() as u32;
    node.image_height = ih.ceil() as u32;
    node.animated_image = None;
    node.animated_image_frame = 0;
    node.animated_image_last_tick = None;
}

pub fn set_decoded_bg_image_on_node(node: &mut WebCore, decoded: DecodedImage) -> bool {
    let source = decoded_svg_background_source(&decoded, None,
        crate::types::SvgBackgroundSource::style_source_key(&node.style, None).to_owned());
    let is_ratio_only = match &decoded {
        DecodedImage::Svg(svg, _, _) => crate::svg::has_ratio_only_from_markup(svg),
        DecodedImage::SvgDocument(doc, _, _) => crate::svg::has_ratio_only(doc),
        _ => false,
    };
    if let Some(source) = source {
        let (width, height) = crate::svg::geometry::intrinsic_size(&source.document).unwrap_or((0.0, 0.0));
        node.bg_image_data = None;
        node.bg_image_width = width.ceil() as u32;
        node.bg_image_height = height.ceil() as u32;
        node.bg_image_ratio_only = is_ratio_only;
        node.bg_image_resolution = 1.0;
        replace_svg_background_source(node, None, Some(source));
        return true;
    }
    if let Some((data, w, h)) = decoded_image_pixels_arc(decoded) {
        node.bg_image_data = Some(data);
        node.bg_image_width = w;
        node.bg_image_height = h;
        node.bg_image_ratio_only = is_ratio_only;
        node.bg_image_resolution = 1.0;
        replace_svg_background_source(node, None, None);
        true
    } else {
        false
    }
}

pub fn set_decoded_bg_image_for_url_on_node(
    node: &mut WebCore,
    decoded: DecodedImage,
    url: &str,
    base_url: &str,
) -> bool {
    if !background_url_matches(node, None, url, base_url) { return false; }
    if !set_decoded_bg_image_on_node(node, decoded) {
        return false;
    }
    node.bg_image_resolution = node
        .style
        .rare()
        .background_image_set_source
        .as_deref()
        .and_then(|source| {
            crate::css::property_defs::image_set_resolution_for_url(source, url, base_url)
        })
        .unwrap_or(1.0);
    let resolution = node.bg_image_resolution;
    authenticate_svg_background_source(node, None, url, base_url, resolution);
    true
}

pub fn set_decoded_bg_image_layer_on_node(
    node: &mut WebCore,
    layer_index: usize,
    decoded: DecodedImage,
) -> bool {
    let source = decoded_svg_background_source(&decoded, Some(layer_index),
        crate::types::SvgBackgroundSource::style_source_key(&node.style, Some(layer_index)).to_owned());
    let is_ratio_only = match &decoded {
        DecodedImage::Svg(svg, _, _) => crate::svg::has_ratio_only_from_markup(svg),
        DecodedImage::SvgDocument(doc, _, _) => crate::svg::has_ratio_only(doc),
        _ => false,
    };
    if let Some(source) = source {
        if let Some(slot) = node.additional_bg_images.get_mut(layer_index) { *slot = None; }
        replace_svg_background_source(node, Some(layer_index), Some(source));
        return true;
    }
    if let Some((data, width, height)) = decoded_image_pixels_arc(decoded) {
        if node.additional_bg_images.len() <= layer_index {
            node.additional_bg_images
                .resize_with(layer_index + 1, || None);
        }
        node.additional_bg_images[layer_index] = Some(crate::types::DecodedBackgroundImage {
            data,
            width,
            height,
            ratio_only: is_ratio_only,
            resolution: 1.0,
        });
        replace_svg_background_source(node, Some(layer_index), None);
        true
    } else {
        false
    }
}

fn decoded_svg_background_source(
    decoded: &DecodedImage,
    layer_index: Option<usize>,
    source_key: String,
) -> Option<crate::types::SvgBackgroundSource> {
    let document = match decoded {
        DecodedImage::SvgDocument(doc, _, _) => doc.clone(),
        DecodedImage::Svg(markup, _, _) =>
            std::sync::Arc::new(crate::svg::parse_svg_document(markup).ok()?),
        _ => return None,
    };
    Some(crate::types::SvgBackgroundSource {
            layer_index,
            animation_eligible: crate::svg::animation::document_has_svg_animations(&document),
            document,
            source_key,
            resolution: 1.0,
            start_time: None,
            overrides: Vec::new(),
        })
}

fn replace_svg_background_source(
    node: &mut WebCore,
    layer_index: Option<usize>,
    source: Option<crate::types::SvgBackgroundSource>,
) {
    node.svg_background_sources.retain(|old| old.layer_index != layer_index);
    if let Some(source) = source {
        node.svg_background_sources.push(source);
    }
}

fn authenticate_svg_background_source(node: &mut WebCore, layer_index: Option<usize>,
    url: &str, base_url: &str, resolution: f32) {
    if let Some(source) = node.svg_background_sources.iter_mut().find(|source| source.layer_index == layer_index) {
        source.resolution = resolution;
        let resolved = crate::html::resolve_url(url, base_url);
        if source.document.resource_base.as_ref() != Some(&resolved) {
            std::sync::Arc::make_mut(&mut source.document).resource_base = Some(resolved);
        }
    }
}

fn background_url_matches(node: &WebCore, index: Option<usize>, url: &str, base: &str) -> bool {
    let (image_url, image_set) = match index {
        None => (node.style.background_image_url.as_str(),
            node.style.rare().background_image_set_source.as_deref()),
        Some(index) => {
            let Some(layer) = node.style.rare().additional_background_layers.get(index) else { return false; };
            (layer.image_url.as_str(), layer.image_set_source.as_deref())
        }
    };
    if let Some(source) = image_set {
        crate::css::property_defs::image_set_resolution_for_url(source, url, base).is_some()
    } else {
        !image_url.is_empty() && crate::html::resolve_url(image_url, base) == crate::html::resolve_url(url, base)
    }
}

pub fn set_decoded_bg_image_layer_for_url_on_node(
    node: &mut WebCore,
    layer_index: usize,
    decoded: DecodedImage,
    url: &str,
    base_url: &str,
) -> bool {
    if !background_url_matches(node, Some(layer_index), url, base_url) { return false; }
    if !set_decoded_bg_image_layer_on_node(node, layer_index, decoded) {
        return false;
    }
    let resolution = node
        .style
        .rare()
        .additional_background_layers
        .get(layer_index)
        .and_then(|layer| layer.image_set_source.as_deref())
        .and_then(|source| {
            crate::css::property_defs::image_set_resolution_for_url(source, url, base_url)
        })
        .unwrap_or(1.0);
    if let Some(Some(image)) = node.additional_bg_images.get_mut(layer_index) {
        image.resolution = resolution;
    }
    authenticate_svg_background_source(node, Some(layer_index), url, base_url, resolution);
    true
}

pub fn set_decoded_mask_image_for_url_on_node(
    node: &mut WebCore,
    decoded: DecodedImage,
    url: &str,
    base_url: &str,
) -> bool {
    set_decoded_mask_image_layer_for_url_on_node(node, 0, decoded, url, base_url)
}

pub fn set_decoded_mask_image_layer_for_url_on_node(
    node: &mut WebCore,
    index: usize,
    decoded: DecodedImage,
    url: &str,
    base_url: &str,
) -> bool {
    let Some(source_key) = node.style.mask_source_key(index).map(str::to_string) else {
        return false;
    };
    let image_set = if index == 0 { node.style.rare().mask_image_set_source.is_some() }
        else { node.style.rare().additional_mask_images.get(index - 1)
            .is_some_and(|layer| layer.image_set_source.is_some()) };
    if !image_set && let DecodedImage::SvgDocument(document, _, _) = &decoded
        && let Some(fragment) = url.split_once('#').map(|(_, fragment)| fragment)
        && !fragment.is_empty()
    {
        let fragment = String::from_utf8_lossy(&percent_decode_data_url_payload(fragment)).into_owned();
        std::sync::Arc::make_mut(node.mask_images.get_or_insert_with(Default::default))
            .set_svg_with_source(index, crate::types::RetainedSvgMaskSource {
                document: document.clone(), fragment,
            }, source_key);
        return true;
    }
    let Some((data, width, height)) = decoded_image_pixels_arc(decoded) else {
        return false;
    };
    let source = if index == 0 {
        node.style.rare().mask_image_set_source.as_deref()
    } else {
        node.style
            .rare()
            .additional_mask_images
            .get(index - 1)
            .and_then(|layer| layer.image_set_source.as_deref())
    };
    let resolution = source
        .and_then(|source| {
            crate::css::property_defs::image_set_resolution_for_url(source, url, base_url)
        })
        .unwrap_or(1.0);
    let image = crate::types::DecodedMaskImage {
        data,
        width,
        height,
        resolution,
    };
    std::sync::Arc::make_mut(node.mask_images.get_or_insert_with(Default::default))
        .set_with_source(index, image, source_key);
    true
}

/// Try to load an image from a file path or data URL.
/// Returns (rgba_bytes, width, height) or None on failure.
pub(crate) fn load_image_from_src(src: &str, base_url: &str) -> Option<(Vec<u8>, u32, u32)> {
    // Data URL: data:image/xxx;base64,...
    if src.starts_with("data:") {
        return load_image_data_url(src);
    }

    let path = resolve_url(src, base_url);

    // Fetch remote images via HTTP
    if path.starts_with("http://") || path.starts_with("https://") {
        let bytes = crate::loading::fetch_bytes(&path).ok()?;
        return decode_image_bytes(&bytes);
    }

    let bytes = std::fs::read(&path).ok()?;
    decode_image_bytes(&bytes)
}

/// Paint-time image lookup that never performs remote network I/O.
///
/// Display-list construction is on the render path. Fetching from there makes
/// scroll/animation frames block on network and decode work. Remote images are
/// used only once a resource task has already warmed the decoded cache; data
/// URLs and local files remain synchronous because their bytes are already local
/// to the document/runtime.
pub(crate) fn load_paint_image_from_src(
    src: &str,
    base_url: &str,
) -> Option<(std::sync::Arc<Vec<u8>>, u32, u32)> {
    if src.starts_with("data:") {
        let (data, w, h) = load_image_data_url(src)?;
        return Some((std::sync::Arc::new(data), w, h));
    }

    let path = resolve_url(src, base_url);
    if path.starts_with("http://") || path.starts_with("https://") {
        let decoded = crate::cached_decoded_image_ready(&path)?;
        return decoded_image_pixels_arc(decoded);
    }

    let bytes = std::fs::read(&path).ok()?;
    decoded_image_pixels_arc(decode_image_bytes_ex(&bytes)?)
}

pub(crate) fn load_decoded_image_from_src(src: &str, base_url: &str) -> Option<DecodedImage> {
    if src.starts_with("data:") {
        let bytes = image_data_url_bytes(src)?;
        return decode_image_bytes_ex(&bytes).map(|decoded| svg_image_fragment(decoded, src));
    }

    let path = resolve_url(src, base_url);
    if path.starts_with("http://") || path.starts_with("https://") {
        let bytes = crate::loading::fetch_bytes(&path).ok()?;
        return decode_image_bytes_ex(&bytes).map(|decoded| svg_image_fragment(decoded, &path));
    }

    let bytes = std::fs::read(path.split('#').next().unwrap_or(&path)).ok()?;
    decode_image_bytes_ex(&bytes).map(|decoded| svg_image_fragment(decoded, &path))
}

/// Keep the fragment in the SVG image's own document, not the embedding DOM.
pub(crate) fn same_document_mask_fragment<'a>(url: &'a str, base: &str) -> Option<std::borrow::Cow<'a, str>> {
    let (document, fragment) = url.split_once('#')?;
    if !document.is_empty() && crate::html::resolve_url(document, base)
        != base.split('#').next().unwrap_or(base) { return None; }
    Some(if fragment.contains('%') {
        std::borrow::Cow::Owned(String::from_utf8_lossy(&percent_decode_data_url_payload(fragment)).into_owned())
    } else { std::borrow::Cow::Borrowed(fragment) })
}

pub(crate) fn svg_image_fragment(mut decoded: DecodedImage, url: &str) -> DecodedImage {
    if let DecodedImage::SvgDocument(document, _, _) = &mut decoded {
        if document.resource_base.as_deref() != Some(url) {
            std::sync::Arc::make_mut(document).resource_base = Some(url.to_owned());
        }
        let target = url.split_once('#').map(|(_, fragment)| {
            String::from_utf8_lossy(&percent_decode_data_url_payload(fragment)).into_owned()
        }).filter(|fragment| !fragment.is_empty());
        if document.target_id.as_deref() != target.as_deref() {
            std::sync::Arc::make_mut(document).target_id = target.map(Into::into);
        }
    }
    decoded
}

fn load_image_data_url(src: &str) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = image_data_url_bytes(src)?;
    // SVG data URLs need actual native rasterization, not a transparent
    // dimensions placeholder.
    if std::str::from_utf8(&bytes)
        .ok()
        .is_some_and(|text| text.trim_start().starts_with('<') && text.contains("<svg"))
    {
        return decode_image_bytes(&bytes);
    }
    decode_image_bytes(&bytes)
}

pub(crate) fn image_data_url_bytes(src: &str) -> Option<Vec<u8>> {
    // data:image/png;base64,<data> or data:image/svg+xml,<percent-encoded markup>
    let (header, encoded) = src.strip_prefix("data:")?.split_once(',')?;
    let header = header.trim_end_matches(['\t', '\n', '\x0c', '\r', ' ']);
    let is_base64 = header.get(header.len().saturating_sub(6)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("base64"))
        && header[..header.len().saturating_sub(6)]
            .trim_end_matches(['\t', '\n', '\x0c', '\r', ' ']).ends_with(';');
    if !is_base64 {
        return Some(percent_decode_data_url_payload(encoded));
    }
    // Fetch percent-decodes the body before Infra's forgiving base64 decode.
    let decoded = percent_decode_data_url_payload(encoded);
    base64_decode(std::str::from_utf8(&decoded).ok()?)
}

fn percent_decode_data_url_payload(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Result of decoding image bytes: either rasterized RGBA or SVG markup to rasterize later.
#[derive(Clone)]
pub enum DecodedImage {
    Raster(std::sync::Arc<Vec<u8>>, u32, u32),
    Animated(AnimatedImage),
    Svg(String, f32, f32), // markup, intrinsic_w, intrinsic_h
    SvgDocument(std::sync::Arc<crate::svg::SvgDocument>, f32, f32),
}

#[derive(Clone, Debug)]
pub struct AnimatedImageFrame {
    pub pixels: std::sync::Arc<Vec<u8>>,
    pub duration_ms: u32,
}

#[derive(Clone, Debug)]
pub struct AnimatedImage {
    pub intrinsic_width: u32,
    pub intrinsic_height: u32,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AnimatedImageFrame>,
    pub source_bytes: Option<std::sync::Arc<Vec<u8>>>,
    pub fully_decoded: bool,
    pub(crate) pending_decode: Option<std::sync::Arc<std::sync::OnceLock<AnimatedImage>>>,
}

impl AnimatedImage {
    pub fn can_animate(&self) -> bool {
        self.frames.len() > 1 || self.source_bytes.is_some()
    }
}

pub fn decode_image_bytes_ex(bytes: &[u8]) -> Option<DecodedImage> {
    decode_image_bytes_result(bytes).ok()
}

pub fn decode_image_bytes_arc(bytes: std::sync::Arc<Vec<u8>>) -> Option<DecodedImage> {
    decode_image_bytes_arc_result(bytes).ok()
}

pub(crate) fn decode_image_bytes_result(bytes: &[u8]) -> Result<DecodedImage, String> {
    decode_image_bytes_ex_with_source(bytes, None)
}

pub(crate) fn decode_image_bytes_arc_result(bytes: std::sync::Arc<Vec<u8>>) -> Result<DecodedImage, String> {
    decode_image_bytes_ex_with_source(bytes.as_slice(), Some(bytes.clone()))
}

fn decode_image_bytes_ex_with_source(
    bytes: &[u8],
    source_bytes: Option<std::sync::Arc<Vec<u8>>>,
) -> Result<DecodedImage, String> {
    let _profile_decode = crate::profile::span(crate::profile::Phase::ImageDecode);
    if (bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"))
        && let Some(animated) = decode_animated_image(bytes, source_bytes.clone())
    {
        if animated.can_animate() {
            return Ok(DecodedImage::Animated(animated));
        }
        if let Some(frame) = animated.frames.first() {
            return Ok(DecodedImage::Raster(
                frame.pixels.clone(),
                animated.width,
                animated.height,
            ));
        }
    }

    // Try raster formats first (PNG, JPEG, GIF, WebP, BMP).
    let raster_error = match webmedia::bitmap::decode_raster(bytes) {
        Ok(image) => {
            let surface = image.into_surface().map_err(|error| format!("invalid decoded raster: {error:?}"))?;
            let (width, height) = surface.dimensions();
            return Ok(DecodedImage::Raster(surface.into_pixels(), width, height));
        }
        Err(error) => error.to_string(),
    };
    if let Some(animated) = decode_animated_image(bytes, source_bytes) {
        if animated.can_animate() {
            return Ok(DecodedImage::Animated(animated));
        }
    }
    // SVG: return the markup for deferred rasterization at paint time
    if let Ok(svg_str) = std::str::from_utf8(bytes) {
        let trimmed = svg_str.trim_start();
        if trimmed.starts_with('<') && (trimmed.contains("<svg") || trimmed.starts_with("<?xml")) {
            let doc = crate::svg::parse_svg_document(svg_str).map_err(|error| format!("SVG decode failed: {error:?}"))?;
            let (iw, ih) = crate::svg::geometry::intrinsic_size(&doc).unwrap_or((0.0, 0.0));
            return Ok(DecodedImage::SvgDocument(std::sync::Arc::new(doc), iw, ih));
        }
    }
    Err(raster_error)
}

pub fn decode_image_bytes(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    decoded_image_pixels(decode_image_bytes_ex(bytes)?)
}

pub fn decoded_image_pixels(decoded: DecodedImage) -> Option<(Vec<u8>, u32, u32)> {
    decoded_image_pixels_arc(decoded).map(|(data, w, h)| (data.as_ref().clone(), w, h))
}

pub fn decoded_image_pixels_arc(
    decoded: DecodedImage,
) -> Option<(std::sync::Arc<Vec<u8>>, u32, u32)> {
    match decoded {
        DecodedImage::Raster(data, w, h) => Some((data, w, h)),
        DecodedImage::Animated(animated) => animated
            .frames
            .first()
            .map(|frame| (frame.pixels.clone(), animated.width, animated.height)),
        DecodedImage::Svg(svg, _, _) => {
            let mut doc = crate::svg::parse_svg_document(&svg).ok()?;
            doc.image_document = true;
            crate::svg::rasterize_svg_document_intrinsic(&doc)
                .map(|(data, w, h)| (std::sync::Arc::new(data), w, h))
        }
        DecodedImage::SvgDocument(mut doc, _, _) => {
            if !doc.image_document {
                std::sync::Arc::make_mut(&mut doc).image_document = true;
            }
            crate::svg::rasterize_svg_document_intrinsic(&doc)
                .map(|(data, w, h)| (std::sync::Arc::new(data), w, h))
        }
    }
}

fn decode_animated_image(
    bytes: &[u8],
    source_bytes: Option<std::sync::Arc<Vec<u8>>>,
) -> Option<AnimatedImage> {
    let decoded = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        if !decoder.is_apng().ok()? {
            return None;
        }
        let (width, height) = image::ImageDecoder::dimensions(&decoder);
        decode_animation_frames_with_size(decoder.apng().ok()?, width, height, None, Some(2), None)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        decode_animation_frames_inner(
            image::codecs::gif::GifDecoder::new(
                gif_reader::reader(std::io::Cursor::new(bytes)).ok()?,
            )
            .ok()?,
            None,
            Some(2),
            None,
        )
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        decode_animation_frames_inner(
            image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?,
            None,
            Some(2),
            None,
        )
    } else {
        None
    };
    let mut decoded = decoded?;
    if !decoded.fully_decoded {
        decoded.source_bytes =
            Some(source_bytes.unwrap_or_else(|| std::sync::Arc::new(bytes.to_vec())));
    }
    Some(decoded)
}

fn decode_animation_frames_inner<'a, D>(
    decoder: D,
    source_bytes: Option<std::sync::Arc<Vec<u8>>>,
    max_frames: Option<usize>,
    target_size: Option<(u32, u32)>,
) -> Option<AnimatedImage>
where
    D: image::AnimationDecoder<'a> + image::ImageDecoder,
{
    let (width, height) = decoder.dimensions();
    decode_animation_frames_with_size(
        decoder,
        width,
        height,
        source_bytes,
        max_frames,
        target_size,
    )
}

fn decode_animation_frames_with_size<'a, D>(
    decoder: D,
    width: u32,
    height: u32,
    source_bytes: Option<std::sync::Arc<Vec<u8>>>,
    max_frames: Option<usize>,
    target_size: Option<(u32, u32)>,
) -> Option<AnimatedImage>
where
    D: image::AnimationDecoder<'a>,
{
    let (frame_width, frame_height) = animated_frame_decode_size(width, height, target_size);
    let limit = max_frames.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    for frame in decoder.into_frames().take(limit) {
        let frame = frame.ok()?;
        let delay_ms = frame.delay().numer_denom_ms();
        let duration_ms = if delay_ms.0 == 0 {
            100
        } else {
            ((delay_ms.0 as f64 / delay_ms.1.max(1) as f64).round() as u32).max(10)
        };
        let raw = resize_animated_frame(frame.into_buffer(), frame_width, frame_height)?;
        out.push(AnimatedImageFrame {
            pixels: std::sync::Arc::new(raw),
            duration_ms,
        });
    }
    if out.is_empty() {
        return None;
    }
    let has_more_frames = max_frames.is_some() && out.len() > 1;
    if has_more_frames {
        out.truncate(1);
    }
    let fully_decoded = max_frames.is_none() || !has_more_frames;
    Some(AnimatedImage {
        intrinsic_width: width,
        intrinsic_height: height,
        width: frame_width,
        height: frame_height,
        frames: out,
        source_bytes: if has_more_frames { source_bytes } else { None },
        fully_decoded,
        pending_decode: None,
    })
}

fn resize_animated_frame(buffer: image::RgbaImage, width: u32, height: u32) -> Option<Vec<u8>> {
    let (source_width, source_height) = buffer.dimensions();
    let mut pixels = buffer.into_raw();
    premultiply_rgba(&mut pixels);
    if source_width == width && source_height == height {
        return Some(pixels);
    }
    let premultiplied = image::RgbaImage::from_raw(source_width, source_height, pixels)?;
    let mut resized = image::imageops::resize(
        &premultiplied,
        width,
        height,
        image::imageops::FilterType::Lanczos3,
    )
    .into_raw();
    for pixel in resized.chunks_exact_mut(4) {
        pixel[0] = pixel[0].min(pixel[3]);
        pixel[1] = pixel[1].min(pixel[3]);
        pixel[2] = pixel[2].min(pixel[3]);
    }
    Some(resized)
}

#[cfg(test)]
mod raster_decode_tests {
    use super::*;

    #[test]
    fn svg_image_fragments_select_sprites_without_changing_shared_source() {
        let source = br##"<svg xmlns="http://www.w3.org/2000/svg" class="sprites" viewBox="0 0 24 24">
            <defs><style>svg { display:none } svg.sprites { display:inline }
                svg:is(:target) { display:inline } svg:not(:target).sprites { fill:black }
                svg[id^="custom/"] use { fill:#00ff00 }
            </style><g id="shape"><rect width="24" height="24"/></g></defs>
            <svg id="custom/one.svg"><use href="#shape"/></svg>
            <svg id="custom/two.svg"><rect width="24" height="24" fill="red"/></svg>
        </svg>"##;
        let original = decode_image_bytes_ex(source).unwrap();
        let render = |url: &str| decoded_image_pixels(svg_image_fragment(original.clone(), url)).unwrap().0;
        assert!(render("https://example.test/sprite.svg").iter().all(|byte| *byte == 0));
        for fragment in ["custom/one.svg", "custom%2Fone.svg"] {
            let pixels = render(&format!("https://example.test/sprite.svg#{fragment}"));
            assert_eq!(&pixels[4 * (12 * 24 + 12)..][..4], &[0, 255, 0, 255]);
        }
        let pixels = render("https://example.test/sprite.svg#custom/two.svg");
        assert_eq!(&pixels[4 * (12 * 24 + 12)..][..4], &[255, 0, 0, 255]);
        let DecodedImage::SvgDocument(document, _, _) = original else { panic!("SVG document expected") };
        assert!(document.target_id.is_none());
    }

    #[test]
    fn image_decode_errors_preserve_the_shared_decoder_reason() {
        let bytes = b"not a supported raster image";
        let expected = webmedia::bitmap::decode_raster(bytes).err().unwrap().to_string();
        assert_eq!(decode_image_bytes_result(bytes).err().unwrap(), expected);
        assert_eq!(decode_image_bytes_arc_result(std::sync::Arc::new(bytes.to_vec())).err().unwrap(), expected);
        assert!(decode_image_bytes_ex(bytes).is_none());
    }

    #[test]
    fn image_publication_replaces_raster_and_svg_representations() {
        let mut node = WebCore::new("img");
        let svg = || {
            decode_image_bytes_ex(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#).unwrap()
        };
        set_image_on_node(&mut node, vec![255, 0, 0, 255], 1, 1);
        set_decoded_image_on_node(&mut node, svg());
        assert!(
            node.image_data.is_none(),
            "old raster must not hide the new SVG"
        );
        assert!(node.svg_document.is_some());
        assert_eq!((node.image_width, node.image_height), (20, 10));
        set_decoded_image_on_node(
            &mut node,
            DecodedImage::Raster(std::sync::Arc::new(vec![0, 0, 255, 255]), 1, 1),
        );
        assert!(
            node.svg_document.is_none(),
            "old SVG must not survive a raster replacement"
        );
        assert_eq!(
            node.image_data.as_ref().unwrap().as_slice(),
            &[0, 0, 255, 255]
        );
    }

    #[test]
    fn image_data_url_percent_decoding_precedes_forgiving_base64() {
        for (url, expected) in [
            ("data:image/png;base64,YQ%3D%3D", b"a".as_slice()),
            ("data:image/png; BASE64 ,Y%09Q%0C%3D%3D", b"a".as_slice()),
            ("data:image/png;base64,YQ", b"a".as_slice()),
            ("data:image/png;base64,YWI", b"ab".as_slice()),
            ("data:image/png;base64,YR==", b"a".as_slice()),
            ("data:image/svg+xml,a%2Bb", b"a+b".as_slice()),
            ("data:text/plain;foo=base64,YQ==", b"YQ==".as_slice()),
        ] {
            assert_eq!(image_data_url_bytes(url).as_deref(), Some(expected), "{url}");
        }
        for data in ["Y", "YQ=", "YQ===", "Y=Q=", "YQ==AAAA", "YW!j", "YQ%0B==", "%FF"] {
            let url = format!("data:image/png;base64,{data}");
            assert!(image_data_url_bytes(&url).is_none(), "invalid data: {data}");
        }
        let gif = image_data_url_bytes("data:image/gif;base64,R0lGODlhAQABAID/AMDAwAAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw%3D%3D").unwrap();
        let DecodedImage::Raster(pixels, width, height) = decode_image_bytes_ex(&gif).unwrap() else {
            panic!("expected decoded Gmail transparent GIF")
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(pixels.as_slice(), &[0, 0, 0, 0]);
    }

    #[test]
    fn palette_free_gif_retains_transparency_and_intrinsic_size() {
        let bytes = image_data_url_bytes(
            "data:image/gif;base64,R0lGODlhAQABAHAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==",
        )
        .unwrap();
        let DecodedImage::Raster(pixels, width, height) = decode_image_bytes_ex(&bytes).unwrap()
        else {
            panic!("expected raster")
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(pixels.as_slice(), &[0, 0, 0, 0]);
    }

    fn encode(img: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut output = std::io::Cursor::new(Vec::new());
        img.write_to(&mut output, format)
            .expect("encode test image");
        output.into_inner()
    }

    #[test]
    fn transparent_png_is_premultiplied() {
        let pixels = image::RgbaImage::from_raw(1, 1, vec![200, 100, 50, 128]).unwrap();
        let bytes = encode(
            image::DynamicImage::ImageRgba8(pixels),
            image::ImageFormat::Png,
        );
        let DecodedImage::Raster(data, width, height) = decode_image_bytes_ex(&bytes).unwrap()
        else {
            panic!("expected raster image");
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(data.as_slice(), &[100, 50, 25, 128]);
    }

    #[test]
    fn opaque_jpeg_keeps_full_alpha() {
        let pixels = image::RgbImage::from_raw(1, 1, vec![120, 80, 40]).unwrap();
        let bytes = encode(
            image::DynamicImage::ImageRgb8(pixels),
            image::ImageFormat::Jpeg,
        );
        let DecodedImage::Raster(data, width, height) = decode_image_bytes_ex(&bytes).unwrap()
        else {
            panic!("expected raster image");
        };
        assert_eq!((width, height), (1, 1));
        assert_eq!(data[3], 255);
    }
}

#[cfg(test)]
mod svg_decode_tests {
    use super::*;

    #[test]
    fn decoded_svg_document_reaches_image_node_with_intrinsic_size() {
        let svg = br#"<svg width="12.5" height="8"><rect width="12.5" height="8"/></svg>"#;
        let decoded = decode_image_bytes_ex(svg).expect("SVG decode");
        assert!(matches!(decoded, DecodedImage::SvgDocument(_, 12.5, 8.0)));
        let mut node = WebCore::new("img");
        set_decoded_image_on_node(&mut node, decoded);
        assert!(node.svg_document.is_some());
        assert_eq!((node.svg_viewbox_w, node.svg_viewbox_h), (12.5, 8.0));
        assert_eq!((node.image_width, node.image_height), (13, 8));
    }

    #[test]
    fn decoded_svg_background_retains_source_and_dimensions_without_pixels() {
        let svg = br#"<svg viewBox="0 0 10 6"><rect width="10" height="6" fill="red"/></svg>"#;
        let decoded = decode_image_bytes_ex(svg).expect("SVG decode");
        let mut node = WebCore::new("div");
        assert!(set_decoded_bg_image_on_node(&mut node, decoded));
        assert!(node.bg_image_ratio_only);
        assert_eq!((node.bg_image_width, node.bg_image_height), (10, 6));
        assert!(node.bg_image_data.is_none());
        assert!(node.has_background_image(None));
        assert_eq!(node.svg_background_sources.len(), 1);
        assert!(!node.has_svg_background_animations());
        let now = std::time::Instant::now();
        let (running, damage) = crate::svg::animation::tick_svg_animations_with_damage(&mut node, now);
        assert!(!running && damage.is_empty());
        assert!(node.svg_background_sources[0].start_time.is_none());
    }

    const SPINNER: &[u8] = br##"<svg width="38" height="38" stroke="#fff"><g fill="none" stroke-width="2" transform="translate(1 1)"><circle cx="18" cy="18" r="18" stroke-opacity=".5"/><path d="M36 18c0-9.94-8.06-18-18-18"><animateTransform attributeName="transform" dur="1s" from="0 18 18" repeatCount="indefinite" to="360 18 18" type="rotate"/></path></g></svg>"##;

    fn background_viewport_pixels(node: &WebCore, slot: Option<usize>) -> Vec<u8> {
        let source = node.svg_background_source(slot, &node.style).unwrap();
        let document = crate::svg::svg_document_with_animation_overrides(&source.document, &source.overrides);
        crate::svg::paint::rasterize_svg_image_in_viewport(&document, 80, 50,
            crate::svg::geometry::SvgImageViewport::new(80.0, 50.0).unwrap(), None).unwrap()
    }

    #[test]
    fn svg_background_spinner_ticks_primary_and_additional_layers_without_layout() {
        let mut node = WebCore::new("div");
        node.layout.border_rect = crate::types::Rect { x: 0.0, y: 0.0, w: 50.0, h: 50.0 };
        assert!(set_decoded_bg_image_on_node(&mut node, decode_image_bytes_ex(SPINNER).unwrap()));
        assert!(set_decoded_bg_image_layer_on_node(&mut node, 1, decode_image_bytes_ex(SPINNER).unwrap()));
        assert_eq!(node.svg_background_sources.len(), 2);
        let now = std::time::Instant::now();
        crate::svg::animation::tick_svg_animations_with_damage(&mut node, now);
        let first = background_viewport_pixels(&node, None);
        let first_layer = background_viewport_pixels(&node, Some(1));
        let document = node.svg_background_sources[0].document.clone();
        let geometry = node.layout.border_rect;
        let (running, damage) = crate::svg::animation::tick_svg_animations_with_damage(
            &mut node, now + std::time::Duration::from_millis(250));
        assert!(running);
        assert_eq!(damage, vec![geometry]);
        assert_eq!(node.layout.border_rect, geometry);
        assert_ne!(first, background_viewport_pixels(&node, None));
        assert_ne!(first_layer, background_viewport_pixels(&node, Some(1)));
        assert!(node.bg_image_data.is_none() && node.additional_bg_images.is_empty());
        assert!(std::sync::Arc::ptr_eq(&document, &node.svg_background_sources[0].document));
        let painted = background_viewport_pixels(&node, None);
        let (_, damage) = crate::svg::animation::tick_svg_animations_with_damage(
            &mut node, now + std::time::Duration::from_millis(250));
        assert!(damage.is_empty());
        assert_eq!(painted, background_viewport_pixels(&node, None));
    }

    #[test]
    fn svg_background_offscreen_sampling_keeps_pixels_and_resumes_at_current_time() {
        let mut node = WebCore::new("div");
        node.layout.border_rect = crate::types::Rect { x: 0.0, y: 1000.0, w: 50.0, h: 50.0 };
        assert!(set_decoded_bg_image_on_node(&mut node, decode_image_bytes_ex(SPINNER).unwrap()));
        let first = background_viewport_pixels(&node, None);
        let now = std::time::Instant::now();
        let band = crate::types::Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 };
        let (running, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(&mut node, now, Some(band));
        assert!(running && !visible && damage.is_empty());
        assert_eq!(first, background_viewport_pixels(&node, None));
        let visible_band = node.layout.border_rect;
        let (_, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(
            &mut node, now + std::time::Duration::from_millis(250), Some(visible_band));
        assert!(visible && damage.len() == 1);
        assert_ne!(first, background_viewport_pixels(&node, None));
        assert!(set_decoded_bg_image_on_node(&mut node, DecodedImage::Raster(std::sync::Arc::new(vec![0; 4]), 1, 1)));
        assert!(node.svg_background_sources.is_empty());
    }

    #[test]
    fn decoded_animated_svg_preserves_animation_tree() {
        let svg = br#"<svg width="10" height="10"><rect width="2" height="2"><animate attributeName="x" from="0" to="5" dur="1s"/></rect></svg>"#;
        let decoded = decode_image_bytes_ex(svg).expect("SVG decode");
        let mut node = WebCore::new("img");
        set_decoded_image_on_node(&mut node, decoded);
        assert!(crate::svg::animation::document_has_svg_animations(
            node.svg_document.as_ref().unwrap()
        ));
    }
}

#[cfg(test)]
mod animated_resize_tests {
    use super::resize_animated_frame;

    #[test]
    fn transparent_gif_edges_do_not_bleed_into_resized_pixels() {
        let source =
            image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 255, 255, 255, 0]).unwrap();
        let pixels = resize_animated_frame(source, 5, 1).unwrap();
        assert!(
            pixels
                .chunks_exact(4)
                .all(|pixel| { pixel[1] == 0 && pixel[2] == 0 && pixel[0] <= pixel[3] })
        );
    }
}

/// Publish completed animation frames without waiting for a decoder on the UI thread.
pub(crate) fn poll_animated_image_expansion(
    animated: &mut AnimatedImage,
    target_width: u32,
    target_height: u32,
) -> bool {
    if let Some(pending) = animated.pending_decode.as_ref() {
        let ready = pending.get().cloned();
        if let Some(decoded) = ready {
            *animated = decoded;
            return true;
        }
        return false;
    }
    if animated.fully_decoded || animated.source_bytes.is_none() {
        return false;
    }
    let mut decoding = animated.clone();
    let pending = std::sync::Arc::new(std::sync::OnceLock::new());
    animated.pending_decode = Some(pending.clone());
    crate::spawn_animation_decode_task(move || {
        let _profile = crate::profile::span(crate::profile::Phase::ImageDecode);
        expand_animated_image_to_size(&mut decoding, target_width, target_height);
        let _ = pending.set(decoding);
    });
    false
}

pub(crate) fn expand_animated_image_to_size(
    animated: &mut AnimatedImage,
    target_width: u32,
    target_height: u32,
) -> bool {
    if animated.fully_decoded {
        return false;
    }
    let Some(bytes) = animated.source_bytes.clone() else {
        animated.fully_decoded = true;
        return false;
    };
    let target_size = if target_width > 0 && target_height > 0 {
        Some((
            target_width.max(animated.width),
            target_height.max(animated.height),
        ))
    } else {
        None
    };
    let decoded = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes.as_slice()))
            .ok()
            .and_then(|decoder| {
                let (width, height) = image::ImageDecoder::dimensions(&decoder);
                decode_animation_frames_with_size(
                    decoder.apng().ok()?,
                    width,
                    height,
                    None,
                    None,
                    target_size,
                )
            })
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        gif_reader::reader(std::io::Cursor::new(bytes.as_slice()))
            .ok()
            .and_then(|reader| image::codecs::gif::GifDecoder::new(reader).ok())
            .and_then(|decoder| decode_animation_frames_inner(decoder, None, None, target_size))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes.as_slice()))
            .ok()
            .and_then(|decoder| decode_animation_frames_inner(decoder, None, None, target_size))
    } else {
        None
    };
    let Some(decoded) = decoded else {
        animated.fully_decoded = true;
        animated.source_bytes = None;
        return false;
    };
    *animated = decoded;
    animated.fully_decoded = true;
    animated.source_bytes = Some(bytes);
    true
}

pub(crate) fn collapse_animated_image(animated: &mut AnimatedImage, current_frame: usize) -> bool {
    // Dropping the publication slot lets an offscreen decode result be freed
    // by its worker instead of retaining all frames for an invisible image.
    animated.pending_decode = None;
    if !animated.fully_decoded || animated.source_bytes.is_none() || animated.frames.len() <= 1 {
        return false;
    }
    let frame = animated
        .frames
        .get(current_frame.min(animated.frames.len().saturating_sub(1)))
        .cloned()
        .or_else(|| animated.frames.first().cloned());
    let Some(frame) = frame else {
        return false;
    };
    animated.frames.clear();
    animated.frames.push(frame);
    animated.fully_decoded = false;
    true
}

fn animated_frame_decode_size(
    width: u32,
    height: u32,
    target_size: Option<(u32, u32)>,
) -> (u32, u32) {
    const MAX_ANIMATED_FRAME_PIXELS: u32 = 128 * 1024;
    if let Some((target_w, target_h)) = target_size {
        let target_w = target_w.max(1).min(width.max(1));
        let target_h = target_h.max(1).min(height.max(1));
        let target_pixels = target_w.saturating_mul(target_h);
        if target_pixels <= MAX_ANIMATED_FRAME_PIXELS {
            return (target_w, target_h);
        }
    }
    let pixels = width.saturating_mul(height);
    if width == 0 || height == 0 || pixels <= MAX_ANIMATED_FRAME_PIXELS {
        return (width, height);
    }
    let scale = (MAX_ANIMATED_FRAME_PIXELS as f64 / pixels as f64).sqrt();
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// Infra forgiving-base64 decode, using the existing base64 dependency.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::{Engine, engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig}};
    const DECODER: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true));
    let mut clean: Vec<u8> = s.bytes()
        .filter(|b| !matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')).collect();
    if clean.len() % 4 == 0 {
        for _ in 0..2 {
            if clean.last() == Some(&b'=') { clean.pop(); }
        }
    }
    // After optional terminal padding was removed, '=' anywhere is invalid.
    if clean.len() % 4 == 1 || clean.contains(&b'=') { return None; }
    DECODER.decode(clean).ok()
}
