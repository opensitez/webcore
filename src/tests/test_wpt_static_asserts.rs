//! Probe (ignored): static `getComputedStyle(...).color` assertions of WPT
//! testharness tests, for suites (container queries) whose tests are mostly
//! testharness-based. `WC_ASSERT_FILES` names a file listing test paths;
//! each page loads without running scripts, and every assertion of the form
//! `getComputedStyle(document.querySelector("#id")).color, green` (or
//! `getComputedStyle(id).color, green` for a bare element id) that appears
//! before the page's first DOM or style mutation is checked.

use crate::renderer::Renderer;

/// Ids asserted green before the script first mutates anything.
fn static_green_ids(source: &str) -> Vec<String> {
    const MUTATIONS: [&str; 12] = [".style.", "classList", "className", "setAttribute", "append",
        "insert", "remove", "innerHTML", "textContent", ".focus(", "scroll", "test_evaluation"];
    let mut ids = Vec::new();
    for (index, chunk) in source.split("<script").enumerate() {
        if index == 0 { continue; }
        let body = chunk.split("</script>").next().unwrap_or("");
        if MUTATIONS.iter().any(|name| body.contains(name)) {
            // A block whose changes are undone by `add_cleanup` leaves later
            // blocks static; any other mutation ends the static prefix.
            if body.contains("add_cleanup") { continue; }
            break;
        }
        let mut rest = body;
        while let Some(at) = rest.find("getComputedStyle(") {
            rest = &rest[at + "getComputedStyle(".len()..];
            let Some(close) = rest.find(").color, green") else { break };
            let target = &rest[..close];
            let id = if let Some(inner) = target.strip_prefix("document.querySelector(\"#") {
                inner.strip_suffix("\")")
            } else if let Some(inner) = target.strip_prefix("document.getElementById(\"") {
                inner.strip_suffix("\")")
            } else if target.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
                Some(target)
            } else { None };
            if let Some(id) = id { ids.push(id.to_string()); }
            rest = &rest[close..];
        }
    }
    ids
}

#[test]
#[ignore]
fn probe_wpt_static_color_asserts() {
    let list = std::fs::read_to_string(std::env::var("WC_ASSERT_FILES").expect("set WC_ASSERT_FILES")).unwrap();
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for path in list.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let Ok(source) = std::fs::read_to_string(path) else { continue };
        let ids = static_green_ids(&source);
        if ids.is_empty() { println!("NOASSERT {path}"); continue; }
        let root = format!("file://{}/", wpt.display());
        let mut html = source.clone();
        for (from, to) in [("href=\"/", "href=\""), ("src=\"/", "src=\"")] {
            html = html.replace(from, &format!("{to}{root}"));
        }
        let base = format!("file://{}/", std::path::Path::new(path).parent().unwrap().display());
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
        renderer.layout_engine().layout(&mut doc, 800.0);
        doc.update_computed_style(renderer.layout_engine());
        let (mut pass, mut fail) = (0, Vec::new());
        for id in &ids {
            let color = doc.get_element_by_id(id)
                .map(|node| doc.computed_style_property_current(node, "color"));
            if color.as_deref() == Some("rgb(0, 128, 0)") { pass += 1; } else { fail.push(format!("#{id}={color:?}")); }
        }
        println!("{} {path} {pass}/{} {}", if fail.is_empty() { "PASS" } else { "FAIL" }, ids.len(), fail.join(" "));
    }
}
