//! URLs and transport for a Replay run against the upstream WPT server.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use reqwest::{Url, blocking::ClientBuilder};

/// An HTTP origin for tests found in a local WPT checkout. The checkout still
/// enumerates the tests. wptserve supplies their actual response bodies.
#[derive(Clone, Debug)]
pub struct WptOrigin(Url);

impl WptOrigin {
    pub fn parse(value: &str) -> Result<Self, String> {
        let url = Url::parse(value).map_err(|error| error.to_string())?;
        if !is_http(&url) || url.path() != "/" || url.query().is_some() || url.fragment().is_some()
        {
            return Err("expected a bare HTTP or HTTPS origin, including its port".into());
        }
        Ok(Self(url))
    }

    pub(super) fn for_path(&self, root: &Path, path: &Path) -> Result<Url, String> {
        let path = path.canonicalize().map_err(|error| error.to_string())?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| format!("{} is outside the WPT checkout", path.display()))?;
        let mut url = self.0.clone();
        {
            let mut segments = url.path_segments_mut().expect("HTTP URL path segments");
            segments.pop_if_empty();
            for segment in relative {
                segments.push(segment.to_str().ok_or("WPT path is not UTF-8")?);
            }
        }
        Ok(url)
    }
}

pub(crate) fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn read_http(url: Url) -> Result<(String, Url), String> {
    if !is_http(&url) {
        return Err(format!("unsupported WPT resource URL {url}"));
    }
    let describe = |error: reqwest::Error| format!("{url}: {}", crate::http_error_message(&error));
    let response = crate::http_client()
        .get(url.clone())
        .send()
        .map_err(&describe)?;
    let response = response.error_for_status().map_err(&describe)?;
    let final_url = response.url().clone();
    let text = response.text().map_err(describe)?;
    Ok((text, final_url))
}

/// Follow a window navigation without losing the provenance of earlier redirects.
pub(crate) fn read_navigation(mut url: Url) -> Result<(String, Url, bool), String> {
    static CLIENT: OnceLock<Option<reqwest::blocking::Client>> = OnceLock::new();
    let client = CLIENT.get_or_init(|| configure_http_client(
        reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
    ).build().ok()).as_ref().ok_or("could not configure the WPT navigation client")?;
    let request_origin = url.origin();
    let mut same_origin_chain = true;
    for _ in 0..=10 {
        if !is_http(&url) {
            return Err(format!("unsupported WPT navigation URL {url}"));
        }
        same_origin_chain &= request_origin == url.origin();
        let describe = |error: reqwest::Error| format!("{url}: {}", crate::http_error_message(&error));
        let response = client.get(url.clone()).send().map_err(&describe)?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let header = response.headers().get(reqwest::header::LOCATION).and_then(|value| value.to_str().ok())
                .ok_or_else(|| format!("missing navigation redirect target for {url}"))?;
            url = url.join(header).map_err(|error| error.to_string())?;
        } else {
            let response = response.error_for_status().map_err(&describe)?;
            let text = response.text().map_err(describe)?;
            return Ok((text, url, same_origin_chain));
        }
    }
    Err(format!("too many WPT navigation redirects for {url}"))
}

/// Represent a served resource in existing script diagnostics and local-module
/// bookkeeping. `to_file_path` decodes URL path segments without interpreting
/// their query or origin as path characters.
pub(crate) fn local_path(root: &Path, url: &Url) -> Option<PathBuf> {
    let url = Url::parse(&format!("file://{}", url.path())).ok()?;
    let relative = url.to_file_path().ok()?;
    let relative = relative.strip_prefix("/").ok()?;
    if !relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(root.join(relative))
}

static HOSTS: OnceLock<Vec<(String, SocketAddr)>> = OnceLock::new();

/// Install only for a wcdriver process, before it creates HTTP clients.
/// Accepts the standard output of `wpt make-hosts-file` without changing DNS.
pub fn configure_wpt_hosts(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let mappings = parse_hosts(&text)?;
    HOSTS
        .set(mappings)
        .map_err(|_| "WPT hosts already configured".into())
}

fn parse_hosts(text: &str) -> Result<Vec<(String, SocketAddr)>, String> {
    let mut hosts = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mut fields = line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_ascii_whitespace();
        let Some(ip) = fields.next() else { continue };
        let ip = ip
            .parse::<IpAddr>()
            .map_err(|_| format!("invalid address in hosts file line {}", index + 1))?;
        for host in fields {
            let host = Url::parse(&format!("http://{host}/"))
                .ok()
                .filter(|url| {
                    is_http(url)
                        && url.path() == "/"
                        && url.port().is_none()
                        && url.query().is_none()
                        && url.fragment().is_none()
                })
                .and_then(|url| url.domain().map(str::to_owned))
                .ok_or_else(|| format!("invalid hostname in hosts file line {}", index + 1))?;
            hosts.push((host, SocketAddr::new(ip, 0)));
        }
    }
    Ok(hosts)
}

pub(crate) fn configure_http_client(builder: ClientBuilder) -> ClientBuilder {
    let Some(hosts) = HOSTS.get() else {
        return builder;
    };
    // Requests in the explicitly configured local WPT run go straight to
    // its listener, including when the process inherits an HTTP proxy.
    hosts
        .iter()
        .fold(builder.no_proxy(), |builder, (domain, address)| {
            builder.resolve(domain, *address)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bare_origins_and_preserves_ports() {
        assert_eq!(
            WptOrigin::parse("http://web-platform.test:8976")
                .unwrap()
                .0
                .port(),
            Some(8976)
        );
        for invalid in [
            "file:///tmp",
            "https://a.test/test.html",
            "http://name@a.test/",
            "http://a.test/?test",
        ] {
            assert!(WptOrigin::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn parses_the_wpt_hosts_format() {
        let mappings = parse_hosts(
            "# generated by wpt\n127.0.0.1 web-platform.test www.web-platform.test # note\n",
        )
        .unwrap();
        assert_eq!(mappings.len(), 2);
        assert_eq!(
            mappings[1],
            (
                "www.web-platform.test".into(),
                "127.0.0.1:0".parse().unwrap()
            )
        );
        assert!(parse_hosts("oops web-platform.test").is_err());
        assert!(parse_hosts("127.0.0.1 https://web-platform.test").is_err());
    }

    #[test]
    fn resource_bookkeeping_ignores_origin_query_and_fragment() {
        let url = Url::parse("http://www.web-platform.test:8977/css/a%20b.js?pipe=sub#x").unwrap();
        assert_eq!(
            local_path(Path::new("/suite"), &url).unwrap(),
            Path::new("/suite/css/a b.js")
        );
    }
}
