use baby_js::{Context, Control, Value, VmResult};

use crate::{
    canvas::{Canvas, Color, CompositeOp, Shadow, SmoothingQuality},
    types::Document,
};

/// Resolve the image represented by the host's opaque CSSImageValue. The
/// final response URL determines the canvas origin-clean flag.
pub(super) fn draw_css_image(
    document: &mut Document, id: u32, page_url: &str, images: &super::images::HtmlImageLoads,
    args: &[Value],
) -> bool {
    let Some(Value::String(source)) = args.first() else { return false };
    let dimensions: Vec<_> = args[1..].iter().map(|value| match value {
        Value::Number(value) => *value as f32,
        _ => f32::NAN,
    }).collect();
    if !matches!(dimensions.len(), 2 | 4 | 8) { return false; }

    let source = crate::images::resolve_url(source, &document.base_url);
    let parsed = reqwest::Url::parse(&source).ok();
    let document_origin = reqwest::Url::parse(page_url).ok()
        .filter(crate::replay_runner::is_wpt_http_url).map(|page| page.origin().ascii_serialization());
    let (decoded, origin_clean) = if let Some(url) = parsed.filter(crate::replay_runner::is_wpt_http_url) {
        let Some(document_origin) = document_origin.as_deref() else { return false };
        if let Some((_, origin_clean)) = images.response(&source)
            && let Some(decoded) = crate::cached_decoded_image_ready(&source)
        {
            return draw_decoded_css_image(document, id, decoded, origin_clean, &dimensions);
        }
        let Some((bytes, final_url, origin_clean)) = read_image_response(url, Some(document_origin))
            else { return false };
        let decoded = crate::images::decode_image_bytes_ex(&bytes)
            .map(|image| crate::images::svg_image_fragment(image, final_url.as_str()));
        (decoded, origin_clean)
    } else if source.starts_with("data:") {
        let decoded = crate::cached_decoded_image_ready(&source)
            .or_else(|| crate::images::load_decoded_image_from_src(&source, ""));
        (decoded, true)
    } else if document_origin.is_none() && (source.starts_with("file:") || !source.contains("://")) {
        let decoded = crate::cached_decoded_image_ready(&source)
            .or_else(|| crate::loading::fetch_bytes(&source).ok().and_then(|bytes|
                crate::images::decode_image_bytes_ex(&bytes)).map(|image|
                    crate::images::svg_image_fragment(image, &source)));
        (decoded, false)
    } else {
        return false;
    };
    decoded.is_some_and(|decoded| draw_decoded_css_image(document, id, decoded, origin_clean, &dimensions))
}

fn draw_decoded_css_image(
    document: &mut Document, id: u32, decoded: crate::images::DecodedImage,
    origin_clean: bool, dimensions: &[f32],
) -> bool {
    let Some((pixels, width, height)) = crate::images::decoded_image_pixels_arc(decoded)
        else { return false };
    let image = crate::canvas::Image { pixels, width, height, origin_clean };
    document.canvas_draw_image_pixels(id, image, (width as f32, height as f32), dimensions).is_some()
}

pub(super) fn read_image_response(url: reqwest::Url, origin: Option<&str>)
    -> Option<(Vec<u8>, reqwest::Url, bool)>
{
    match request_image_response(url, origin, None)? {
        HttpImageResponse::Downloaded { bytes, url, origin_clean, .. } => Some((bytes, url, origin_clean)),
        HttpImageResponse::NotModified { .. } => None,
    }
}

pub(super) enum HttpImageResponse {
    Downloaded {
        bytes: Vec<u8>,
        url: reqwest::Url,
        origin_clean: bool,
        validator: Option<reqwest::header::HeaderValue>,
    },
    NotModified { validator: Option<reqwest::header::HeaderValue> },
}

pub(super) fn request_image_response(
    mut url: reqwest::Url, origin: Option<&str>, validator: Option<&reqwest::header::HeaderValue>,
) -> Option<HttpImageResponse> {
    use reqwest::{StatusCode, header::{ETAG, IF_NONE_MATCH, LOCATION}};

    static CLIENT: std::sync::OnceLock<Option<reqwest::blocking::Client>> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| crate::replay_runner::configure_wpt_http_client(
        reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15)),
    ).build().ok()).as_ref()?;
    let mut origin_clean = true;
    for redirect in 0..=10 {
        if !crate::replay_runner::is_wpt_http_url(&url) { return None; }
        origin_clean &= origin.is_some_and(|origin| origin == url.origin().ascii_serialization());
        let conditional = validator.filter(|_| redirect == 0 && origin_clean);
        let mut request = client.get(url.clone());
        if let Some(validator) = conditional {
            request = request.header(IF_NONE_MATCH, validator.clone());
        }
        let response = request.send().ok()?;
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED {
            let previous = conditional?;
            let headers = response.headers();
            let validator = allows_stale_image_preview(headers, true)
                .then(|| headers.get(ETAG).unwrap_or(previous).clone());
            return Some(HttpImageResponse::NotModified { validator });
        }
        if status.is_redirection() {
            let location = response.headers().get(LOCATION)?.to_str().ok()?;
            url = url.join(location).ok()?;
        } else {
            let headers = response.headers();
            let validator = (redirect == 0 && origin_clean && status == StatusCode::OK
                && allows_stale_image_preview(headers, false)).then(|| headers.get(ETAG).cloned()).flatten();
            return response.error_for_status().ok()?.bytes().ok()
                .map(|bytes| HttpImageResponse::Downloaded { bytes: bytes.to_vec(), url, origin_clean, validator });
        }
    }
    None
}

fn allows_stale_image_preview(headers: &reqwest::header::HeaderMap, validating: bool) -> bool {
    use reqwest::header::{CACHE_CONTROL, VARY};

    if headers.contains_key(VARY) { return false; }
    let mut max_age = None;
    for value in headers.get_all(CACHE_CONTROL) {
        let Ok(value) = value.to_str() else { return false; };
        for directive in value.split(',') {
            let (name, argument) = directive.trim().split_once('=').unwrap_or((directive.trim(), ""));
            let name = name.trim();
            if ["no-store", "no-cache", "must-revalidate"].iter().any(|blocked| name.eq_ignore_ascii_case(blocked)) {
                return false;
            }
            if name.eq_ignore_ascii_case("max-age") {
                if max_age.is_some() { return false; }
                let Ok(seconds) = argument.trim().trim_matches('"').parse::<u64>() else { return false; };
                max_age = Some(seconds);
            }
        }
    }
    max_age.map_or(validating, |seconds| seconds == 0)
}

pub(super) fn read_pixels(
    context: &Context, document: &mut Document, id: u32, area: [i32; 4], display_p3: bool,
) -> Value {
    let error = |name: &'static str| Value::String(name.into());
    let [x, y, sw, sh] = area;
    let width = sw.unsigned_abs();
    let height = sh.unsigned_abs();
    if width == 0 || height == 0 { return error("IndexSizeError"); }
    if !document.canvas_surfaces.origin_clean(id) { return error("SecurityError"); }
    // Check the VM's ArrayBuffer limit before allocating the native readback.
    if u64::from(width) * u64::from(height) > 256 * 1024 * 1024 / 4 {
        return error("RangeError");
    }
    let image = document.with_canvas_2d(id, |canvas| canvas.get_image_data_checked(
        x.saturating_add(sw.min(0)), y.saturating_add(sh.min(0)), width, height,
    ));
    let mut bytes = match image {
        Some(Ok(image)) => image.data,
        Some(Err(name)) => return error(name),
        None => return error("InvalidStateError"),
    };
    if display_p3 {
        use crate::css::color_spaces::{RgbSpace, srgb_decode};
        for rgba in bytes.chunks_exact_mut(4) {
            let linear = [rgba[0], rgba[1], rgba[2]].map(|v| srgb_decode(f64::from(v) / 255.0));
            let p3 = RgbSpace::DisplayP3.from_linear_srgb(linear);
            for (channel, value) in rgba[..3].iter_mut().zip(p3) {
                *channel = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    context.array_buffer_from_bytes(bytes).unwrap_or_else(|_| error("RangeError"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_readback_checks_origin_before_allocating() {
        let mut document = crate::parse_html("<canvas id=bitmap width=1 height=1></canvas>");
        let id = document.get_element_by_id("bitmap").unwrap();
        assert!(document.get_context_2d(id));
        document.canvas_surfaces.set_origin_clean(id, false);
        let context = Context::new();
        for extent in [1, i32::MAX] {
            assert!(matches!(read_pixels(&context, &mut document, id, [0, 0, extent, extent], false),
                Value::String(error) if error.as_ref() == "SecurityError"));
        }
    }
}

pub(super) fn call(
    document: &mut Document,
    id: u32,
    operation: &str,
    args: &[Value],
) -> VmResult<Value, Value> {
    use Value::{Bool, Null, Number, String, Undefined};

    let text = |index: usize| match args.get(index) {
        Some(String(text)) => text.to_string(),
        Some(Value::Utf16String(text)) => std::string::String::from_utf16_lossy(text),
        _ => std::string::String::new(),
    };
    let number = |index: usize| match args.get(index) {
        Some(Number(value)) => *value as f32,
        _ => f32::NAN,
    };
    let flag = |index: usize| matches!(args.get(index), Some(Bool(true)));
    let from_text = |text: std::string::String| String(text.into());

    Ok(match operation {
        "getContext" => Bool(document.get_context_2d_with_alpha(id, flag(0))),
        "toDataURL" => match document.canvas_to_data_url_checked(
            id,
            &text(0),
            number(1).is_finite().then(|| number(1)),
        ) {
            Ok(result) => result.map_or(Null, from_text),
            Err(name) => from_text(name.into()),
        },
        "drawImage" => {
            let dimensions = (1..args.len()).map(number).collect::<Vec<_>>();
            if let Some(Number(source)) = args.first() {
                document.canvas_draw_image(id, *source as u32, &dimensions);
            }
            Undefined
        }
        "getWidth" | "getHeight" | "setWidth" | "setHeight" => {
            let read_size = |name: &str, default| {
                document
                    .get_attribute(id, name)
                    .and_then(|value| value.trim().parse::<u32>().ok())
                    .unwrap_or(default)
            };
            let width = read_size("width", 300);
            let height = read_size("height", 150);
            let size = match args.first() {
                Some(Number(value)) => *value as u32,
                _ => 0,
            };
            match operation {
                "getWidth" => Number(f64::from(width)),
                "getHeight" => Number(f64::from(height)),
                "setWidth" => {
                    document.set_canvas_size(id, size, height);
                    Undefined
                }
                _ => {
                    document.set_canvas_size(id, width, size);
                    Undefined
                }
            }
        }
        _ => document
            .with_canvas_2d(id, |canvas| draw(canvas, operation, args))
            .unwrap_or(Ok(Null))?,
    })
}

pub(super) fn draw(
    canvas: &mut dyn Canvas,
    operation: &str,
    args: &[Value],
) -> VmResult<Value, Value> {
    use Value::{Bool, Number, String, Undefined};

    let text = |index: usize| match args.get(index) {
        Some(String(text)) => text.to_string(),
        Some(Value::Utf16String(text)) => std::string::String::from_utf16_lossy(text),
        _ => std::string::String::new(),
    };
    let number = |index: usize| match args.get(index) {
        Some(Number(value)) => *value as f32,
        _ => f32::NAN,
    };
    let flag = |index: usize| matches!(args.get(index), Some(Bool(true)));
    let from_text = |text: std::string::String| String(text.into());
    let from_number = |value: f32| Number(f64::from(value));

    let n = number;
    Ok(match operation {
        "getFillStyle" => from_text(canvas.fill_style_css()),
        "getStrokeStyle" => from_text(canvas.stroke_style_css()),
        "getFilter" => from_text(canvas.filter_css()),
        "getFont" => from_text(canvas.current_font_css()),
        "getGlobalAlpha" => from_number(canvas.global_alpha()),
        "getLineWidth" => from_number(canvas.line_width()),
        "getGlobalCompositeOperation" => {
            from_text(canvas.global_composite_operation().as_str().into())
        }
        "getImageSmoothingEnabled" => Bool(canvas.image_smoothing()),
        "getImageSmoothingQuality" => from_text(canvas.image_smoothing_quality().as_str().into()),
        "getShadowColor" => from_text(canvas.shadow_color_css()),
        "getShadowBlur" => from_number(canvas.shadow_blur()),
        "getShadowOffsetX" => from_number(canvas.shadow_offset_x()),
        "getShadowOffsetY" => from_number(canvas.shadow_offset_y()),
        command => {
            match command {
                "setFillStyle" => canvas.set_fill_style_css(&text(0)),
                "setStrokeStyle" => canvas.set_stroke_style_css(&text(0)),
                "setFilter" => canvas.set_filter(&text(0)),
                "setFont" => canvas.set_font_css(&text(0)),
                "setGlobalAlpha" if (0.0..=1.0).contains(&n(0)) => canvas.set_global_alpha(n(0)),
                "setLineWidth" if n(0).is_finite() && n(0) > 0.0 => canvas.set_line_width(n(0)),
                "setGlobalAlpha" | "setLineWidth" => {}
                "setGlobalCompositeOperation" => {
                    if let Some(mode) = CompositeOp::parse(&text(0)) {
                        canvas.set_global_composite_operation(mode);
                    }
                }
                "setImageSmoothingEnabled" => canvas.set_image_smoothing(flag(0)),
                "setImageSmoothingQuality" => {
                    if let Some(quality) = SmoothingQuality::parse(&text(0)) {
                        canvas.set_image_smoothing_quality(quality);
                    }
                }
                "setShadowColor" => canvas.set_shadow_color_css(&text(0)),
                "setShadowBlur" | "setShadowOffsetX" | "setShadowOffsetY" => {
                    let value = n(0);
                    if value.is_finite() && (command != "setShadowBlur" || value >= 0.0) {
                        let mut shadow = Shadow {
                            color: crate::canvas::parse_color_css(&canvas.shadow_color_css())
                                .unwrap_or(Color::TRANSPARENT),
                            blur: canvas.shadow_blur(),
                            offset_x: canvas.shadow_offset_x(),
                            offset_y: canvas.shadow_offset_y(),
                        };
                        match command {
                            "setShadowBlur" => shadow.blur = value,
                            "setShadowOffsetX" => shadow.offset_x = value,
                            _ => shadow.offset_y = value,
                        }
                        canvas.set_shadow(&shadow);
                    }
                }
                "fillRect" => canvas.fill_rect(n(0), n(1), n(2), n(3)),
                "strokeRect" => canvas.stroke_rect(n(0), n(1), n(2), n(3)),
                "clearRect" => canvas.clear_rect(n(0), n(1), n(2), n(3)),
                "fillText" if args.len() == 4 => {
                    canvas.fill_text_constrained(&text(0), n(1), n(2), n(3))
                }
                "fillText" => canvas.fill_text(&text(0), n(1), n(2)),
                "strokeText" if args.len() == 4 => {
                    canvas.stroke_text_constrained(&text(0), n(1), n(2), n(3))
                }
                "strokeText" => canvas.stroke_text(&text(0), n(1), n(2)),
                "save" => canvas.save(),
                "restore" => canvas.restore(),
                "reset" => canvas.reset(),
                "translate" => canvas.translate(n(0), n(1)),
                "scale" => canvas.scale(n(0), n(1)),
                "rotate" => canvas.rotate(n(0)),
                "setTransform" | "transform" => {
                    if command == "setTransform" {
                        canvas.reset_transform();
                    }
                    canvas.transform(n(0), n(1), n(2), n(3), n(4), n(5));
                }
                "resetTransform" => canvas.reset_transform(),
                "beginPath" => canvas.begin_path(),
                "closePath" => canvas.close_path(),
                "moveTo" => canvas.move_to(n(0), n(1)),
                "lineTo" => canvas.line_to(n(0), n(1)),
                "rect" => canvas.rect(n(0), n(1), n(2), n(3)),
                "arc" => canvas.arc(n(0), n(1), n(2), n(3), n(4), flag(5)),
                "fill" => canvas.fill(),
                "stroke" => canvas.stroke(),
                "clip" => canvas.clip(),
                _ => {
                    return Err(Control::Bail(format!("unknown canvas operation {command}")));
                }
            }
            Undefined
        }
    })
}
