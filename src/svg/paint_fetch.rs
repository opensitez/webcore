//! Anonymous CORS for external SVG paint references.

use reqwest::header::{ACCESS_CONTROL_ALLOW_ORIGIN, HeaderMap, LOCATION};
use reqwest::{StatusCode, Url};

use crate::svg::SvgDocument;

#[derive(Clone)]
pub struct AuthorizedSvgPaint {
    requested: Url,
    document: SvgDocument,
}

impl AuthorizedSvgPaint {
    fn from_markup(request: SvgPaintRequest, markup: &str) -> Option<Self> {
        let mut document = crate::svg::parse_svg_document(markup).ok()?;
        document.image_document = true;
        document.resource_base = Some(request.current.to_string());
        Some(Self {
            requested: request.requested,
            document,
        })
    }

    pub(crate) fn into_resource(self) -> (Url, SvgDocument) {
        (self.requested, self.document)
    }
}

#[derive(Clone)]
pub(crate) struct SvgPaintClient(reqwest::blocking::Client);

pub(crate) struct SvgPaintNavigation {
    pub(crate) client: SvgPaintClient,
    pub(crate) origin: String,
    pub(crate) wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl SvgPaintClient {
    pub(crate) fn new(
        configure: impl FnOnce(reqwest::blocking::ClientBuilder) -> reqwest::blocking::ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        configure(reqwest::blocking::Client::builder())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map(Self)
    }

    pub(crate) fn load(&self, target: Url, owner_origin: String) -> Option<AuthorizedSvgPaint> {
        let mut request = SvgPaintRequest::new(target, owner_origin)?;
        loop {
            let response = self
                .0
                .get(request.current.clone())
                .header(reqwest::header::ORIGIN, request.origin_header())
                .send()
                .ok()?;
            if request
                .check_response(response.status(), response.headers())
                .ok()?
                == SvgPaintResponse::Redirect
            {
                continue;
            }
            return AuthorizedSvgPaint::from_markup(request, &response.text().ok()?);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SvgPaintResponse {
    Redirect,
    Complete,
}

/// The requesting origin is supplied by the active browsing context.
/// This path starts with an actual cross-origin paint reference.
struct SvgPaintRequest {
    owner_origin: String,
    requested: Url,
    current: Url,
    redirect_tainted: bool,
    redirects: u8,
}

impl SvgPaintRequest {
    fn new(mut target: Url, owner_origin: String) -> Option<Self> {
        if !network_url_is_allowed(&target) || target.origin().ascii_serialization() == owner_origin
        {
            return None;
        }
        target.set_fragment(None);
        Some(Self {
            owner_origin,
            requested: target.clone(),
            current: target,
            redirect_tainted: false,
            redirects: 0,
        })
    }

    fn origin_header(&self) -> &str {
        if self.redirect_tainted {
            "null"
        } else {
            &self.owner_origin
        }
    }

    /// Check headers before following a redirect or reading the final body.
    /// The client must disable automatic redirects and send no credentials.
    fn check_response(
        &mut self,
        status: StatusCode,
        headers: &HeaderMap,
    ) -> Result<SvgPaintResponse, &'static str> {
        if headers.get_all(ACCESS_CONTROL_ALLOW_ORIGIN).iter().count() != 1
            || crate::loading::cors_allows(headers, self.origin_header()).is_err()
        {
            return Err("SVG paint response failed CORS");
        }
        if status.is_success() {
            return Ok(SvgPaintResponse::Complete);
        }
        if !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Err("SVG paint request did not complete");
        }
        // Fetch limits HTTP redirects to twenty.
        if self.redirects == 20 {
            return Err("too many SVG paint redirects");
        }
        let location = headers
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or("missing SVG paint redirect target")?;
        let mut next = self
            .current
            .join(location)
            .map_err(|_| "invalid SVG paint redirect target")?;
        if !network_url_is_allowed(&next) {
            return Err("unsupported SVG paint redirect target");
        }
        let current_origin = self.current.origin();
        // Both Fetch same-site and cross-site redirect taint serialize to null.
        self.redirect_tainted |= next.origin() != current_origin
            && current_origin.ascii_serialization() != self.owner_origin;
        next.set_fragment(None);
        self.current = next;
        self.redirects += 1;
        Ok(SvgPaintResponse::Redirect)
    }
}

pub(super) fn network_url_is_allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    const OWNER: &str = "https://svg.test";

    fn response(allowed: &str, location: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_str(allowed).unwrap(),
        );
        if let Some(location) = location {
            headers.insert(LOCATION, HeaderValue::from_str(location).unwrap());
        }
        headers
    }

    #[test]
    fn every_svg_paint_hop_uses_its_serialized_request_origin() {
        let requested = Url::parse("https://gradient.test/initial.svg").unwrap();
        let mut request = SvgPaintRequest::new(requested.clone(), OWNER.into()).unwrap();
        assert_eq!(request.origin_header(), OWNER);
        assert_eq!(
            request.check_response(StatusCode::FOUND, &response(OWNER, Some("/other.svg"))),
            Ok(SvgPaintResponse::Redirect)
        );
        assert_eq!(request.origin_header(), OWNER);
        assert_eq!(
            request.check_response(
                StatusCode::FOUND,
                &response("*", Some("https://another.test/final.svg"))
            ),
            Ok(SvgPaintResponse::Redirect)
        );
        assert_eq!(request.origin_header(), "null");
        assert_eq!(request.requested, requested);
        assert_eq!(request.current.as_str(), "https://another.test/final.svg");
        assert!(
            request
                .check_response(StatusCode::OK, &response(OWNER, None))
                .is_err()
        );
        assert_eq!(
            request.check_response(StatusCode::OK, &response("null", None)),
            Ok(SvgPaintResponse::Complete)
        );
    }

    #[test]
    fn a_denied_redirect_does_not_advance_svg_paint() {
        let url = Url::parse("https://gradient.test/initial.svg").unwrap();
        let mut request = SvgPaintRequest::new(url.clone(), OWNER.into()).unwrap();
        let mut duplicate = response(OWNER, Some("/alternate.svg"));
        duplicate.append(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        assert!(
            request
                .check_response(StatusCode::FOUND, &duplicate)
                .is_err()
        );
        assert!(
            request
                .check_response(StatusCode::FOUND, &response("*", Some("file:///foo")))
                .is_err()
        );
        assert!(
            request
                .check_response(
                    StatusCode::FOUND,
                    &response("*", Some("https://username@gradient.test/other.svg"))
                )
                .is_err()
        );
        assert_eq!(request.current, url);
        assert_eq!(request.redirects, 0);
    }

    #[test]
    fn a_verified_gradient_result_paints_only_for_its_current_svg_owner() {
        let remote = "https://gradient.test/resources.svg";
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_svg_document_with_base(
            &format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='20'>
                <rect id='paint' width='20' height='20' fill='url({remote}#g) red'/>
                <use x='20' href='{remote}#shape'/>
            </svg>"
            ),
            "https://svg.test/owner.svg",
            40.0,
            20.0,
        );
        let owner = doc.document_element().unwrap();
        let mut request = SvgPaintRequest::new(Url::parse(remote).unwrap(), OWNER.into()).unwrap();
        assert_eq!(
            request.check_response(StatusCode::OK, &response("*", None)),
            Ok(SvgPaintResponse::Complete)
        );
        let gradient = AuthorizedSvgPaint::from_markup(request,
            "<svg>
                <linearGradient id='g'><stop stop-color='lime'/><stop offset='1' stop-color='lime'/></linearGradient>
                <rect id='shape' width='20' height='20' fill='yellow'/>
            </svg>").unwrap();
        let offer = |doc: &mut crate::Document, owner| {
            let (sender, receiver) = std::sync::mpsc::channel();
            doc.pending_images = Some(receiver);
            assert!(
                sender
                    .send(crate::types::PendingImageResult::SvgPaint {
                        owner,
                        gradient: Box::new(gradient.clone()),
                    })
                    .is_ok()
            );
            doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
        };
        assert!(!offer(&mut doc, owner + 1).loaded_any);
        let actual = doc.root.svg_document.as_deref().unwrap();
        assert_eq!(
            actual.pending_cors_gradient_urls(&doc.base_url, OWNER),
            [Url::parse(remote).unwrap()]
        );
        assert!(offer(&mut doc, owner).loaded_any);
        let actual = doc.root.svg_document.as_deref().unwrap();
        assert!(
            actual
                .pending_cors_gradient_urls(&doc.base_url, OWNER)
                .is_empty()
        );
        assert!(actual.external_documents.is_empty());
        let pixels = crate::svg::rasterize_svg_document_to_rgba(
            actual,
            40,
            20,
            (40.0, 20.0),
            crate::types::Color::BLACK,
            Some(crate::types::Color::BLACK),
            None,
        )
        .unwrap();
        let color = |x: usize| &pixels[(10 * 40 + x) * 4..(10 * 40 + x + 1) * 4];
        assert_eq!(color(10), &[0, 255, 0, 255]);
        assert_eq!(color(30), &[0, 0, 0, 0]);
        let paint = doc.get_element_by_id("paint").unwrap();
        doc.set_attribute(paint, "fill", "red");
        assert!(!offer(&mut doc, owner).loaded_any);
    }
}
