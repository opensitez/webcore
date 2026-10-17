//! Response-side embedding checks. HTML source: "The X-Frame-Options header".
//! CSP support is intentionally limited: unsupported ancestor sources fail closed
//! with a diagnostic, rather than silently widening an enforced policy. No meta
//! CSP, report-only enforcement/reporting, or inherited/opaque origin resolution.
//! HTTP(S) host sources support ASCII DNS names, host/port wildcards and RFC3986
//! absolute paths. Paths match the serialized ancestor origin (whose path is `/`),
//! never the ancestor document's path. Local reference: WPT frame-ancestors/
//! support/frame-ancestors-test.sub.js::testUrlWithPathIgnored and generic/
//! source-list-wildcard-host-and-port.https.sub.html. No standalone local CSP
//! spec was found. IP literals, escaped/Unicode hosts and non-HTTP(S) sources
//! remain unsupported, including in alternatives; this is not full conformance.

use reqwest::{Url, header::HeaderMap};

pub(super) fn validate(
    destination: &Url,
    headers: &HeaderMap,
    ancestors: &[String],
) -> Result<(), String> {
    if ancestors.is_empty() {
        return Ok(());
    }
    let blocked = |reason: &str| format!("embedding blocked for {destination}: {reason}");
    let mut has_frame_ancestors = false;
    for header in headers.get_all("content-security-policy") {
        let value = header
            .to_str()
            .map_err(|_| blocked("non-ASCII enforced CSP"))?;
        // Multiple header fields and comma-joined policies all intersect. Within
        // one policy only the first occurrence of a directive is used.
        for policy in value.split(',') {
            for directive in policy.split(';') {
                let mut words = directive.split_ascii_whitespace();
                if !words
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("frame-ancestors"))
                {
                    continue;
                }
                has_frame_ancestors = true;
                let sources = words
                    .map(|word| Source::parse(word, destination))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|err| blocked(&err))?;
                for ancestor in ancestors {
                    let url = parse_ancestor(ancestor).map_err(|reason| blocked(&reason))?;
                    if !sources
                        .iter()
                        .any(|source| source.matches(&url, destination))
                    {
                        return Err(blocked(&format!(
                            "CSP frame-ancestors rejects ancestor {ancestor}"
                        )));
                    }
                }
                break;
            }
        }
    }
    if has_frame_ancestors {
        return Ok(());
    }

    // HTML's get/decode/split algorithm deduplicates case-insensitively, and
    // blocks conflicting values if any recognized (including legacy ALLOWALL).
    let mut values = std::collections::HashSet::new();
    for header in headers.get_all("x-frame-options") {
        let value = header
            .to_str()
            .map_err(|_| blocked("non-ASCII X-Frame-Options"))?;
        for token in value.split(',') {
            values.insert(token.trim().to_ascii_lowercase());
        }
    }
    if values.len() > 1
        && values
            .iter()
            .any(|value| matches!(value.as_str(), "deny" | "sameorigin" | "allowall"))
    {
        return Err(blocked("conflicting X-Frame-Options values"));
    }
    if values.contains("deny") {
        return Err(blocked("X-Frame-Options DENY"));
    }
    if values.contains("sameorigin") {
        for ancestor in ancestors {
            let url = parse_ancestor(ancestor).map_err(|reason| blocked(&reason))?;
            if !same_origin(&url, destination) {
                return Err(blocked(&format!(
                    "X-Frame-Options SAMEORIGIN rejects ancestor {ancestor}"
                )));
            }
        }
    }
    Ok(())
}

fn parse_ancestor(ancestor: &str) -> Result<Url, String> {
    let url = Url::parse(ancestor).map_err(|_| format!("unparseable ancestor URL {ancestor:?}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "unsupported ancestor origin for {ancestor:?} (URL-only ancestry; fail closed)"
        ));
    }
    Ok(url)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    // Only network tuple origins can be established from the supplied URL strings.
    matches!(a.scheme(), "http" | "https")
        && matches!(b.scheme(), "http" | "https")
        && a.origin() == b.origin()
}

enum Source {
    None,
    SelfOrigin,
    Any,
    Scheme(String),
    Host {
        scheme: String,
        host: Host,
        port: Port,
        matches_origin_path: bool,
    },
}

enum Host {
    Any,
    Exact(String),
    Subdomains(String),
}

enum Port {
    Default,
    Any,
    Exact(u16),
}

impl Source {
    fn parse(token: &str, destination: &Url) -> Result<Self, String> {
        let unsupported =
            || format!("unsupported CSP frame-ancestors source {token:?} (fail closed)");
        match token.to_ascii_lowercase().as_str() {
            "'none'" => return Ok(Self::None),
            "'self'" => return Ok(Self::SelfOrigin),
            "*" => return Ok(Self::Any),
            _ => {}
        }
        if let Some(scheme) = token.strip_suffix(':') {
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                return Ok(Self::Scheme(scheme.to_ascii_lowercase()));
            }
            return Err(unsupported());
        }
        let (scheme, host_path) = token
            .split_once("://")
            .unwrap_or((destination.scheme(), token));
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err(unsupported());
        }
        let (authority, path) = match host_path.find('/') {
            Some(index) => (&host_path[..index], &host_path[index..]),
            None => (host_path, ""),
        };
        if !valid_source_path(path) {
            return Err(unsupported());
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, "*")) => (host, Port::Any),
            Some((host, port)) => {
                if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(unsupported());
                }
                (host, Port::Exact(port.parse().map_err(|_| unsupported())?))
            }
            None => (authority, Port::Default),
        };
        let host = if host == "*" {
            Host::Any
        } else {
            let subdomains = host.starts_with("*.");
            let name = host.strip_prefix("*.").unwrap_or(host);
            // Validate the CSP host grammar before the URL parser can repair
            // empty labels, credentials, escapes, or non-ASCII input.
            if !valid_dns_source(name) {
                return Err(unsupported());
            }
            let url = Url::parse(&format!("{scheme}://{name}/")).map_err(|_| unsupported())?;
            let name = url.host_str().ok_or_else(unsupported)?;
            if name.parse::<std::net::IpAddr>().is_ok() {
                return Err(unsupported());
            }
            if subdomains {
                Host::Subdomains(name.to_string())
            } else {
                Host::Exact(name.to_string())
            }
        };
        Ok(Self::Host {
            scheme: scheme.to_ascii_lowercase(),
            host,
            port,
            // CSP compares an origin URL, not the document URL. Its path is
            // always `/`. Preserve source paths literally: URL dot-segment
            // normalization must not turn `/a/../` or `/%2e/` into `/`.
            matches_origin_path: path.is_empty() || path == "/",
        })
    }

    fn matches(&self, ancestor: &Url, destination: &Url) -> bool {
        if !matches!(ancestor.scheme(), "http" | "https") {
            return false;
        }
        match self {
            Self::None => false,
            Self::SelfOrigin => {
                same_origin(ancestor, destination)
                    || destination.scheme() == "http"
                        && ancestor.scheme() == "https"
                        && destination.host_str() == ancestor.host_str()
                        && (destination.port_or_known_default() == ancestor.port_or_known_default()
                            || destination.port_or_known_default() == Some(80)
                                && ancestor.port_or_known_default() == Some(443))
            }
            Self::Any => true,
            Self::Scheme(scheme) => scheme_matches(scheme, ancestor.scheme()),
            Self::Host {
                scheme,
                host,
                port,
                matches_origin_path,
            } => {
                let actual = ancestor.host_str().unwrap_or("");
                let host_matches = match host {
                    Host::Any => true,
                    Host::Exact(expected) => actual == expected,
                    Host::Subdomains(expected) => actual
                        .strip_suffix(expected.as_str())
                        .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.')),
                };
                let port_matches = match port {
                    Port::Any => true,
                    Port::Default => ancestor.port().is_none(),
                    Port::Exact(expected) => {
                        ancestor.port_or_known_default() == Some(*expected)
                            || *expected == 80 && ancestor.port_or_known_default() == Some(443)
                    }
                };
                scheme_matches(scheme, ancestor.scheme())
                    && host_matches
                    && port_matches
                    && *matches_origin_path
            }
        }
    }
}

fn valid_dns_source(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn valid_source_path(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    // RFC3986 path-absolute: `/` followed by a nonempty first segment if any.
    if !path.starts_with('/') || path.starts_with("//") {
        return false;
    }
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
                || !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
            {
                return false;
            }
        } else if !byte.is_ascii_alphanumeric()
            && !matches!(
                byte,
                b'/' | b'-'
                    | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            )
        {
            return false;
        }
    }
    true
}

fn scheme_matches(source: &str, target: &str) -> bool {
    source == target || source == "http" && target == "https"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(headers: &[(&str, &str)], ancestors: &[&str]) -> Result<(), String> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        validate(
            &Url::parse("https://child.test/doc").unwrap(),
            &map,
            &ancestors
                .iter()
                .map(|url| url.to_string())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn top_level_ignores_response_embedding_policies() {
        assert!(
            check(
                &[
                    ("x-frame-options", "DENY"),
                    ("content-security-policy", "frame-ancestors unsupported:")
                ],
                &[]
            )
            .is_ok()
        );
    }

    #[test]
    fn xfo_html_duplicates_conflicts_and_invalid_values() {
        for value in [
            "DENY",
            "deny, DENY",
            "SAMEORIGIN, DENY",
            "SAMEORIGIN, garbage",
            "ALLOWALL, garbage",
        ] {
            assert!(
                check(&[("x-frame-options", value)], &["https://child.test"]).is_err(),
                "{value}"
            );
        }
        for value in [
            "SAMEORIGIN, sameorigin",
            "ALLOW-FROM https://other.test",
            "garbage, invalid",
            "ALLOWALL",
        ] {
            assert!(
                check(
                    &[("x-frame-options", value)],
                    &["https://child.test:443/path"]
                )
                .is_ok(),
                "{value}"
            );
        }
        assert!(
            check(
                &[
                    ("x-frame-options", "deny"),
                    ("x-frame-options", "sameorigin")
                ],
                &["https://child.test"]
            )
            .is_err()
        );
    }

    #[test]
    fn sameorigin_checks_every_ancestor_and_tuple_component() {
        assert!(
            check(
                &[("x-frame-options", "SAMEORIGIN")],
                &["https://child.test/a", "https://child.test:443/b"]
            )
            .is_ok()
        );
        for url in [
            "https://outer.test",
            "http://child.test",
            "https://child.test:444",
            "about:blank",
            "not a url",
        ] {
            assert!(
                check(
                    &[("x-frame-options", "SAMEORIGIN")],
                    &["https://child.test", url]
                )
                .is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn enforced_csp_overrides_xfo_but_report_only_and_default_src_do_not() {
        assert!(
            check(
                &[
                    ("x-frame-options", "DENY"),
                    ("content-security-policy", "frame-ancestors 'self'")
                ],
                &["https://child.test"]
            )
            .is_ok()
        );
        for name in [
            "content-security-policy-report-only",
            "content-security-policy",
        ] {
            let policy = if name.ends_with("only") {
                "frame-ancestors *"
            } else {
                "default-src *"
            };
            assert!(
                check(
                    &[("x-frame-options", "DENY"), (name, policy)],
                    &["https://child.test"]
                )
                .is_err()
            );
        }
        assert!(
            check(
                &[(
                    "content-security-policy-report-only",
                    "frame-ancestors 'none'"
                )],
                &["https://other.test"]
            )
            .is_ok()
        );
        assert!(
            check(
                &[("content-security-policy", "default-src 'none'")],
                &["https://other.test"]
            )
            .is_ok()
        );
    }

    #[test]
    fn csp_intersects_policies_and_uses_first_duplicate_directive() {
        for headers in [
            vec![(
                "content-security-policy",
                "frame-ancestors *, frame-ancestors 'self'",
            )],
            vec![
                ("content-security-policy", "frame-ancestors *"),
                ("content-security-policy", "frame-ancestors 'self'"),
            ],
        ] {
            assert!(check(&headers, &["https://child.test", "https://outer.test"]).is_err());
        }
        assert!(
            check(
                &[(
                    "content-security-policy",
                    "FRAME-ANCESTORS *; frame-ancestors 'none'"
                )],
                &["https://outer.test"]
            )
            .is_ok()
        );
        for value in [
            "frame-ancestors",
            "frame-ancestors 'none'",
            "frame-ancestors 'self'",
        ] {
            assert!(
                check(
                    &[("content-security-policy", value)],
                    &["https://outer.test"]
                )
                .is_err()
            );
        }
        assert!(
            check(
                &[(
                    "content-security-policy",
                    "frame-ancestors 'none' https://outer.test"
                )],
                &["https://outer.test"]
            )
            .is_ok()
        );
    }

    #[test]
    fn csp_host_scheme_port_and_subdomain_matching() {
        for (source, allowed, denied) in [
            ("http:", "https://outer.test:8443", "file:///outer"),
            ("https:", "https://outer.test", "http://outer.test"),
            ("outer.test", "https://outer.test", "https://evilouter.test"),
            (
                "http://outer.test",
                "https://outer.test",
                "https://outer.test:444",
            ),
            (
                "http://outer.test",
                "http://outer.test",
                "https://outer.test:80",
            ),
            (
                "http://outer.test:80",
                "https://outer.test:80",
                "https://outer.test:444",
            ),
            (
                "https://outer.test:8443",
                "https://outer.test:8443",
                "https://outer.test",
            ),
            (
                "https://outer.test:*",
                "https://outer.test:8443",
                "http://outer.test:8443",
            ),
            (
                "https://*.outer.test",
                "https://a.outer.test",
                "https://outer.test",
            ),
            (
                "https://*.outer.test",
                "https://b.a.outer.test",
                "https://evilouter.test",
            ),
        ] {
            let value = format!("frame-ancestors {source}");
            assert!(
                check(&[("content-security-policy", &value)], &[allowed]).is_ok(),
                "{source}"
            );
            assert!(
                check(&[("content-security-policy", &value)], &[denied]).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn unsupported_sources_fail_closed_even_alongside_wildcard() {
        for source in [
            "https://outer.test?x",
            "https://user@outer.test",
            "https://127.0.0.1",
            "https://[::1]",
            "data:",
            "'unsafe-inline'",
            "https://outer.test:",
            "https://outer%2etest",
            "https://outer..test",
            "https://.outer.test",
            "https://outer.test:65536",
            "https://outer.test:+443",
            "https://outer.test/path?query",
            "https://outer.test/path#fragment",
            "https://outer.test/%",
            "https://outer.test/%2g",
            "https://outer.test//",
        ] {
            let value = format!("frame-ancestors * {source}");
            let error = check(
                &[("content-security-policy", &value)],
                &["https://outer.test"],
            )
            .unwrap_err();
            assert!(error.contains("unsupported CSP"), "{error}");
        }
        assert!(
            check(
                &[("content-security-policy", "frame-ancestors *")],
                &["about:blank"]
            )
            .is_err()
        );
    }

    #[test]
    fn csp_self_allows_secure_upgrade_but_xfo_requires_exact_origin() {
        let destination = Url::parse("http://child.test/doc").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-frame-options", "SAMEORIGIN".parse().unwrap());
        let ancestors = vec!["https://child.test".to_string()];
        assert!(validate(&destination, &headers, &ancestors).is_err());
        headers.insert(
            "content-security-policy",
            "frame-ancestors 'SELF'".parse().unwrap(),
        );
        assert!(validate(&destination, &headers, &ancestors).is_ok());
        assert!(validate(&destination, &headers, &["https://child.test:444".into()]).is_err());
    }

    #[test]
    fn malformed_security_headers_fail_closed_only_for_embedded_loads() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "content-security-policy",
            reqwest::header::HeaderValue::from_bytes(b"frame-ancestors \xff").unwrap(),
        );
        let destination = Url::parse("https://child.test").unwrap();
        assert!(validate(&destination, &headers, &[destination.to_string()]).is_err());
        assert!(validate(&destination, &headers, &[]).is_ok());
    }

    #[test]
    fn csp_paths_match_serialized_origin_not_document_path() {
        // Local WPT testUrlWithPathIgnored: /test cannot match the origin URL,
        // even when the real ancestor URL has exactly that document path.
        for ancestor in [
            "https://child.test",
            "https://child.test/test",
            "https://child.test/other?q=x#f",
        ] {
            assert!(
                check(
                    &[(
                        "content-security-policy",
                        "frame-ancestors https://child.test/"
                    )],
                    &[ancestor]
                )
                .is_ok()
            );
            for path in [
                "/test", "/test/", "/a/../", "/./", "/%2e/", "/%2f", "/*", "/a%20b", "/a@b:c",
                "/a//b",
            ] {
                let policy = format!("frame-ancestors https://child.test{path}");
                let error =
                    check(&[("content-security-policy", &policy)], &[ancestor]).unwrap_err();
                assert!(
                    error.contains("CSP frame-ancestors rejects"),
                    "{path}: {error}"
                );
                assert!(!error.contains("unsupported"), "{path}: {error}");
            }
        }
    }

    #[test]
    fn valid_nonmatching_path_is_not_an_unsupported_alternative() {
        assert!(
            check(
                &[
                    ("x-frame-options", "DENY"),
                    (
                        "content-security-policy",
                        "frame-ancestors https://child.test/test 'self'"
                    )
                ],
                &["https://child.test/page"]
            )
            .is_ok()
        );
        let error = check(
            &[
                ("x-frame-options", "SAMEORIGIN"),
                (
                    "content-security-policy",
                    "frame-ancestors https://child.test/test",
                ),
            ],
            &["https://child.test/test"],
        )
        .unwrap_err();
        assert!(error.contains("CSP frame-ancestors rejects"));
        assert!(!error.contains("X-Frame-Options"));
    }

    #[test]
    fn wildcard_host_still_checks_scheme_port_and_origin_path() {
        for (source, allowed, denied) in [
            ("https://*", "https://other.test", "http://other.test"),
            (
                "https://*",
                "https://other.test:443",
                "https://other.test:8443",
            ),
            (
                "http://*:80/",
                "https://other.test:443/page",
                "https://other.test:8443/page",
            ),
            (
                "https://*:8443/",
                "https://other.test:8443/page",
                "https://other.test/page",
            ),
            (
                "https://*:*/",
                "https://other.test:8443/page",
                "http://other.test:8443/page",
            ),
            (
                "*:*/",
                "https://other.test:8443/page",
                "http://other.test:8443/page",
            ),
            ("https://*:*", "https://127.0.0.1:8443", "about:blank"),
        ] {
            let policy = format!("frame-ancestors {source}");
            assert!(
                check(&[("content-security-policy", &policy)], &[allowed]).is_ok(),
                "{source}"
            );
            assert!(
                check(&[("content-security-policy", &policy)], &[denied]).is_err(),
                "{source}"
            );
        }
        let error = check(
            &[(
                "content-security-policy",
                "frame-ancestors https://*:*/test",
            )],
            &["https://other.test:8443/test"],
        )
        .unwrap_err();
        assert!(error.contains("CSP frame-ancestors rejects"));
    }

    #[test]
    fn scheme_inheritance_case_and_dns_boundaries() {
        assert!(
            check(
                &[(
                    "content-security-policy",
                    "frame-ancestors HTTPS://*.OUTER.TEST:*/"
                )],
                &["https://a.outer.test:8443/page"]
            )
            .is_ok()
        );
        assert!(
            check(
                &[("content-security-policy", "frame-ancestors *.outer.test:*/")],
                &["http://a.outer.test:8443/page"]
            )
            .is_err()
        );
        assert!(
            check(
                &[(
                    "content-security-policy",
                    "frame-ancestors https://*.outer.test"
                )],
                &["https://a.outer.test.evil"]
            )
            .is_err()
        );
        assert!(
            check(
                &[("content-security-policy", "frame-ancestors outer.test.")],
                &["https://outer.test./page"]
            )
            .is_ok()
        );
        assert!(
            check(
                &[("content-security-policy", "frame-ancestors outer.test.")],
                &["https://outer.test/page"]
            )
            .is_err()
        );
        assert!(
            check(
                &[(
                    "content-security-policy",
                    "frame-ancestors xn--bcher-kva.test"
                )],
                &["https://b\u{fc}cher.test/page"]
            )
            .is_ok()
        );
    }

    #[test]
    fn unresolved_ancestor_origins_report_a_limitation_not_a_policy_mismatch() {
        for policy in [
            vec![("content-security-policy", "frame-ancestors *")],
            vec![("x-frame-options", "SAMEORIGIN")],
        ] {
            for ancestor in [
                "about:blank",
                "data:text/html,hello",
                "blob:https://child.test/id",
                "file:///parent",
                "ftp://child.test",
            ] {
                let error = check(&policy, &[ancestor]).unwrap_err();
                assert!(error.contains("unsupported ancestor origin"), "{error}");
                assert!(!error.contains("rejects ancestor"), "{error}");
            }
        }
    }
}
