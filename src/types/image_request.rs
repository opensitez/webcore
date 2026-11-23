//! HTML image request ownership; current pixels remain on their DOM owner.

use super::WebCore;
use crate::html::DecodedImage;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageRequestAvailability {
    Unavailable,
    Partial,
    Complete,
    Broken,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_image() -> WebCore {
        let mut image = WebCore::new("img");
        image.attributes.insert("src", "a.png");
        image.resolved_src = "https://example.test/a.png".into();
        crate::images::set_decoded_image_on_node(&mut image,
            DecodedImage::Raster(Arc::new(vec![255; 16]), 2, 2));
        image
    }

    #[test]
    fn native_image_response_tracks_the_current_payload() {
        let mut image = ready_image();
        let original = image.resolved_src.clone();
        let final_url = "https://sub.example.test/a.png";
        image.record_native_image_response(&original, Arc::from(final_url), false);
        assert_eq!(image.native_image_response_url(), Some(final_url));
        assert_eq!(image.native_image_response_origin_clean(), Some(false));
        let next = "https://example.test/b.png";
        assert!(image.begin_native_image_request(next));
        image.resolved_src = next.into();
        image.record_native_image_response(next, Arc::from(next), true);
        assert_eq!(image.native_image_response_url(), Some(final_url));
        assert_eq!(image.native_image_response_origin_clean(), Some(false));
        crate::images::set_decoded_image_on_node(&mut image,
            DecodedImage::Raster(Arc::new(vec![0; 16]), 2, 2));
        assert_eq!(image.native_image_response_url(), None);
        image.record_native_image_response(next, Arc::from(next), true);
        assert_eq!(image.native_image_response_url(), Some(next));
        assert_eq!(image.native_image_response_origin_clean(), Some(true));
    }

    #[test]
    fn native_request_retains_current_until_replacement_completes() {
        let mut image = ready_image();
        let pixels = image.image_data.clone().unwrap();
        let next = "https://example.test/b.png";
        assert!(image.begin_native_image_request(next));
        image.resolved_src = next.into();
        assert!(image.native_image_needs_request());
        assert!(!image.native_image_complete());
        assert!(image.stage_native_image_dimensions(next, 20, 10));
        assert!(image.stage_native_image_preview(next,
            &DecodedImage::Raster(Arc::new(vec![0; 800]), 20, 10)));
        assert_eq!(image.native_image_current_source(), "https://example.test/a.png");
        assert_eq!((image.image_width, image.image_height), (2, 2));
        assert!(Arc::ptr_eq(&pixels, image.image_data.as_ref().unwrap()));
        crate::images::set_decoded_image_payload_on_node(&mut image,
            DecodedImage::Raster(Arc::new(vec![0; 800]), 20, 10));
        image.publish_native_image_request(next, false, false);
        assert_eq!(image.native_image_current_source(), next);
        assert!(image.native_image_complete());
        assert!(!image.native_image_needs_request());
        assert_eq!((image.image_width, image.image_height), (20, 10));
    }

    #[test]
    fn native_request_stale_failure_cannot_consume_new_pending_request() {
        let mut image = ready_image();
        assert!(image.begin_native_image_request("https://example.test/b.png"));
        image.resolved_src = "https://example.test/b.png".into();
        assert!(image.begin_native_image_request("https://example.test/c.png"));
        image.resolved_src = "https://example.test/c.png".into();
        image.fail_native_image_request("https://example.test/b.png");
        assert_eq!(image.native_image_requests.as_ref().unwrap().pending.as_ref().unwrap().metadata.url.as_ref(),
            "https://example.test/c.png");
        assert!(image.begin_native_image_request("https://example.test/a.png"));
        image.resolved_src = "https://example.test/a.png".into();
        assert!(image.native_image_requests.as_ref().unwrap().pending.is_none());
        assert!(!image.native_image_needs_request());
    }

    #[test]
    fn native_request_terminal_states_ignore_late_partial_updates() {
        let mut image = ready_image();
        let current = image.resolved_src.clone();
        assert!(image.stage_native_image_dimensions(&current, 900, 700));
        assert!(image.stage_native_image_preview(&current,
            &DecodedImage::Raster(Arc::new(vec![0; 4]), 1, 1)));
        assert!(image.native_image_complete());
        assert_eq!((image.image_width, image.image_height), (2, 2));
        let next = "https://example.test/b.png";
        image.begin_native_image_request(next);
        image.resolved_src = next.into();
        image.fail_native_image_request(next);
        assert_eq!(image.native_image_current_source(), next);
        assert!(image.native_image_complete());
        assert!(image.image_data.is_none());
        assert!(image.stage_native_image_dimensions(next, 900, 700));
        assert_eq!((image.image_width, image.image_height), (0, 0));
    }

    #[test]
    fn inline_primary_fallback_failure_state_is_source_specific() {
        let mut image = ready_image();
        let selected = "data:image/png;base64,broken";
        let fallback = image.resolved_src.clone();
        image.begin_native_image_request(selected);
        image.resolved_src = selected.into();
        image.image_is_fallback = true;
        assert!(!image.native_image_request_is_broken(selected));
        assert!(!image.native_image_request_is_broken(&fallback));
        image.fail_native_image_request(selected);
        assert!(image.native_image_request_is_broken(selected));
        assert!(!image.native_image_request_is_broken(&fallback));
        image.publish_native_image_request(&fallback, false, true);
        assert!(image.native_image_request_is_broken(selected));
        assert!(!image.native_image_request_is_broken(&fallback));
        let replacement = "data:image/png;base64,replacement";
        image.begin_native_image_request(replacement);
        image.resolved_src = replacement.into();
        assert!(!image.native_image_request_is_broken(replacement));
        assert!(!image.native_image_request_is_broken(selected));
    }
}

impl ImageRequestAvailability {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Partial => "partial",
            Self::Complete => "complete",
            Self::Broken => "broken",
        }
    }

    pub(crate) fn available(self) -> bool {
        matches!(self, Self::Partial | Self::Complete)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ImageRequestMetadata {
    pub url: Arc<str>,
    pub state: ImageRequestAvailability,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingNativeImageRequest {
    pub metadata: ImageRequestMetadata,
    pub dimensions: Option<(u32, u32)>,
}

impl PendingNativeImageRequest {
    fn new(url: &str) -> Self {
        Self { metadata: ImageRequestMetadata {
            url: Arc::from(url), state: ImageRequestAvailability::Unavailable,
        }, dimensions: None }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NativeImageRequests {
    pub current: ImageRequestMetadata,
    pub pending: Option<PendingNativeImageRequest>,
    response: Option<ImageResponseProvenance>,
}

#[derive(Clone, Debug)]
struct ImageResponseProvenance {
    url: Arc<str>,
    origin_clean: bool,
}

impl WebCore {
    pub(crate) fn owns_native_image_request(&self) -> bool {
        self.tag == "img" && !self.generated_content_image && !self.counter_symbol_image
    }

    fn inferred_image_availability(&self) -> ImageRequestAvailability {
        if self.image_load_failed { ImageRequestAvailability::Broken }
        else if self.image_data.is_some() || self.svg_document.is_some() {
            ImageRequestAvailability::Complete
        } else if self.image_width > 0 && self.image_height > 0 {
            ImageRequestAvailability::Partial
        } else { ImageRequestAvailability::Unavailable }
    }

    fn ensure_native_image_requests(&mut self, source: &str) {
        if self.native_image_requests.is_none() {
            self.native_image_requests = Some(Box::new(NativeImageRequests {
                current: ImageRequestMetadata {
                    url: Arc::from(source), state: self.inferred_image_availability(),
                }, pending: None, response: None,
            }));
        }
    }

    /// Returns whether the existing current payload must survive selection.
    pub(crate) fn begin_native_image_request(&mut self, source: &str) -> bool {
        if !self.owns_native_image_request() { return false; }
        if source.is_empty() {
            self.native_image_requests = None;
            return false;
        }
        let previous = self.resolved_src.clone();
        self.ensure_native_image_requests(&previous);
        let requests = self.native_image_requests.as_mut().unwrap();
        if requests.current.state.available() {
            requests.pending = if requests.current.url.as_ref() == source { None }
                else { Some(PendingNativeImageRequest::new(source)) };
            true
        } else {
            requests.response = None;
            requests.current = ImageRequestMetadata {
                url: Arc::from(source), state: ImageRequestAvailability::Unavailable,
            };
            requests.pending = None;
            false
        }
    }

    pub(crate) fn native_image_needs_request(&self) -> bool {
        self.native_image_requests.as_ref().map_or(
            !self.image_load_failed && self.image_data.is_none() && self.svg_document.is_none(), |requests|
            requests.pending.as_ref().is_some_and(|pending| pending.metadata.state != ImageRequestAvailability::Broken)
                || requests.current.state == ImageRequestAvailability::Unavailable)
    }

    /// Whether the request for `source`, current or pending, has its pixels.
    pub(crate) fn native_image_request_is_complete(&self, source: &str) -> bool {
        match &self.native_image_requests {
            Some(requests) => requests.pending.as_ref().map(|pending| &pending.metadata)
                .filter(|metadata| metadata.url.as_ref() == source)
                .or_else(|| (requests.current.url.as_ref() == source).then_some(&requests.current))
                .is_some_and(|metadata| metadata.state == ImageRequestAvailability::Complete),
            None => self.resolved_src == source
                && (self.image_data.is_some() || self.svg_document.is_some()),
        }
    }

    /// A displayed fallback and the selected request can have different states.
    /// Never use a node-wide error flag to infer failure of an unrelated URL.
    pub(crate) fn native_image_request_is_broken(&self, source: &str) -> bool {
        if let Some(requests) = &self.native_image_requests {
            requests.pending.as_ref().map(|pending| &pending.metadata)
                .filter(|metadata| metadata.url.as_ref() == source)
                .or_else(|| (requests.current.url.as_ref() == source).then_some(&requests.current))
                .is_some_and(|metadata| metadata.state == ImageRequestAvailability::Broken)
        } else {
            self.resolved_src == source && self.image_load_failed
        }
    }

    /// Pending dimensions are not the current image's intrinsic dimensions.
    pub(crate) fn stage_native_image_dimensions(&mut self, source: &str, width: u32, height: u32) -> bool {
        if !self.owns_native_image_request() { return false; }
        self.ensure_native_image_requests(source);
        let requests = self.native_image_requests.as_mut().unwrap();
        if let Some(pending) = requests.pending.as_mut().filter(|pending| pending.metadata.url.as_ref() == source) {
            if pending.metadata.state == ImageRequestAvailability::Broken { return true; }
            pending.dimensions = Some((width, height));
            pending.metadata.state = ImageRequestAvailability::Partial;
            return true;
        }
        if requests.current.url.as_ref() == source {
            if matches!(requests.current.state, ImageRequestAvailability::Complete | ImageRequestAvailability::Broken) { return true; }
            requests.current.state = ImageRequestAvailability::Partial;
        }
        false
    }

    pub(crate) fn stage_native_image_preview(&mut self, source: &str, decoded: &DecodedImage) -> bool {
        if !self.owns_native_image_request() { return false; }
        if self.native_image_requests.as_ref().is_some_and(|requests|
            requests.current.url.as_ref() == source
                && matches!(requests.current.state, ImageRequestAvailability::Complete | ImageRequestAvailability::Broken))
        { return true; }
        let Some(pending) = self.native_image_requests.as_mut()
            .and_then(|requests| requests.pending.as_mut())
            .filter(|pending| pending.metadata.url.as_ref() == source) else { return false; };
        if pending.metadata.state == ImageRequestAvailability::Broken { return true; }
        pending.dimensions = Some(match decoded {
            DecodedImage::Raster(_, width, height) => (*width, *height),
            DecodedImage::Animated(image) => (image.intrinsic_width, image.intrinsic_height),
            DecodedImage::Svg(_, width, height) | DecodedImage::SvgDocument(_, width, height) =>
                (width.ceil() as u32, height.ceil() as u32),
        });
        pending.metadata.state = ImageRequestAvailability::Partial;
        true
    }

    pub(crate) fn publish_native_image_request(&mut self, source: &str, preview: bool, fallback: bool) {
        if !self.owns_native_image_request() { return; }
        self.ensure_native_image_requests(source);
        let requests = self.native_image_requests.as_mut().unwrap();
        let failed_selected = requests.current.url.as_ref() == self.resolved_src
            && requests.current.state == ImageRequestAvailability::Broken;
        let pending_matches = requests.pending.as_ref().is_some_and(|pending| pending.metadata.url.as_ref() == source);
        let url = if pending_matches {
            requests.pending.take().unwrap().metadata.url
        } else if requests.current.url.as_ref() == source { requests.current.url.clone() }
        else { Arc::from(source) };
        requests.response = None;
        requests.current = ImageRequestMetadata { url,
            state: if preview { ImageRequestAvailability::Partial } else { ImageRequestAvailability::Complete } };
        if fallback && source != self.resolved_src && !self.resolved_src.is_empty() {
            if requests.pending.as_ref().is_none_or(|pending| pending.metadata.url.as_ref() != self.resolved_src) {
                requests.pending = Some(PendingNativeImageRequest::new(&self.resolved_src));
                if failed_selected {
                    requests.pending.as_mut().unwrap().metadata.state = ImageRequestAvailability::Broken;
                }
            }
        } else if pending_matches || source == self.resolved_src {
            requests.pending = None;
        }
    }

    pub(crate) fn fail_native_image_request(&mut self, source: &str) {
        if !self.owns_native_image_request() { return; }
        self.ensure_native_image_requests(source);
        let requests = self.native_image_requests.as_mut().unwrap();
        // A failed preferred candidate must not discard a successfully decoded
        // fallback. Keep its terminal outcome so discovery does not retry it.
        if self.image_is_fallback && (self.image_data.is_some() || self.svg_document.is_some())
            && let Some(pending) = requests.pending.as_mut().filter(|pending| pending.metadata.url.as_ref() == source)
        {
            pending.metadata.state = ImageRequestAvailability::Broken;
            return;
        }
        let pending = if requests.pending.as_ref().is_some_and(|pending| pending.metadata.url.as_ref() == source) {
            requests.pending.take()
        } else { None };
        if let Some(pending) = pending {
            requests.response = None;
            requests.current = ImageRequestMetadata {
                url: pending.metadata.url, state: ImageRequestAvailability::Broken,
            };
            self.clear_native_image_payload();
        } else if requests.current.url.as_ref() == source && self.image_data.is_none() && self.svg_document.is_none() {
            requests.current.state = ImageRequestAvailability::Broken;
            requests.response = None;
            self.image_width = 0;
            self.image_height = 0;
        }
    }

    pub(crate) fn clear_native_image_payload(&mut self) {
        self.image_data = None;
        self.svg_document = None;
        self.svg_viewbox_w = 0.0;
        self.svg_viewbox_h = 0.0;
        self.image_data_width = 0;
        self.image_data_height = 0;
        self.image_width = 0;
        self.image_height = 0;
        self.animated_image = None;
        self.animated_image_frame = 0;
        self.animated_image_last_tick = None;
        self.svg_animation_start_time = None;
        self.svg_animation_overrides.clear();
        self.svg_animation_controls.clear();
    }

    pub(crate) fn record_native_image_response(&mut self, source: &str, final_url: Arc<str>, origin_clean: bool) {
        if let Some(requests) = self.native_image_requests.as_mut()
            && requests.current.url.as_ref() == source
            && requests.current.state == ImageRequestAvailability::Complete
        {
            requests.response = Some(ImageResponseProvenance { url: final_url, origin_clean });
        }
    }

    pub(crate) fn native_image_response_url(&self) -> Option<&str> {
        Some(self.native_image_requests.as_ref()?.response.as_ref()?.url.as_ref())
    }

    pub(crate) fn native_image_response_origin_clean(&self) -> Option<bool> {
        Some(self.native_image_requests.as_ref()?.response.as_ref()?.origin_clean)
    }

    pub(crate) fn native_image_current_source(&self) -> &str {
        self.native_image_requests.as_ref().map_or(self.resolved_src.as_str(), |requests| requests.current.url.as_ref())
    }

    pub(crate) fn native_image_current_state(&self) -> ImageRequestAvailability {
        self.native_image_requests.as_ref().map_or_else(
            || self.inferred_image_availability(), |requests| requests.current.state)
    }

    pub(crate) fn native_image_complete(&self) -> bool {
        let src = self.attributes.get("src");
        if !self.attributes.contains_key("srcset") && src.is_none_or(|source| source.is_empty()) { return true; }
        self.native_image_requests.as_ref().map_or_else(
            || matches!(self.inferred_image_availability(), ImageRequestAvailability::Complete | ImageRequestAvailability::Broken),
            |requests| requests.pending.as_ref().is_none_or(|pending| pending.metadata.state == ImageRequestAvailability::Broken)
                && matches!(requests.current.state, ImageRequestAvailability::Complete | ImageRequestAvailability::Broken))
    }
}
