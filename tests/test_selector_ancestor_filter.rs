use webcore::parse_html;

#[test]
fn mandatory_ancestor_filter_preserves_chain_and_sibling_matches() {
    let doc = parse_html("<main id=root class=CommunityPage><div class=outer><section class=layer><i class=previous></i><div id=target class=target><a id=link class=lia-link-navigation>Link</a></div></section></div></main>");
    let target = doc.get_element_by_id("target").unwrap();
    let link = doc.get_element_by_id("link").unwrap();
    for selector in [
        ".CommunityPage .outer .layer > .target a",
        ".CommunityPage .outer:not(.absent) .layer > .target a",
        ".CommunityPage .outer:is(div, .absent) .layer > .target a",
        ".CommunityPage .outer:where(div, .absent) .layer > .target a",
        ".CommunityPage .outer[class] .layer > .target a",
        ".CommunityPage .outer .layer:has(.previous + .target) > .target a",
        ".CommunityPage .outer .layer > .target:is(.previous + .target) a",
        "MAIN#root > DIV.outer > SECTION.layer > .target > a",
        ".previous + .target a",
        ".previous ~ .target a",
        ".outer .previous + .target a",
        ":is(.CommunityPage, .OtherPage) .target a",
        ":not(.OtherPage) > .outer .target a",
        "main:has(.target) .target a",
    ] {
        assert_eq!(doc.query_selector_all(selector), vec![link], "{selector}");
    }
    for selector in [".previous + .target", ".previous ~ .target"] {
        assert_eq!(doc.query_selector_all(selector), vec![target], "{selector}");
    }
    for selector in [
        ".OtherPage .outer .layer .target a",
        ".OtherPage .outer:not(.absent) .layer .target a",
        ".OtherPage .outer:is(div, .absent) .layer .target a",
        ".CommunityPage .absent:not(.outer) .layer .target a",
        ".CommunityPage #absent .layer .target a",
        "article .outer .layer .target a",
        ".layer .outer .target a",
        ".CommunityPage > .layer .target a",
    ] {
        assert!(doc.query_selector_all(selector).is_empty(), "{selector}");
    }
}

#[test]
fn long_missing_page_chain_does_not_backtrack_through_repeated_classes() {
    let html = format!("<main class=CommunityPage>{}<a id=link class=lia-link-navigation>Link</a>{}</main>",
        "<div class=layer>".repeat(24), "</div>".repeat(24));
    let doc = parse_html(&html);
    let link = doc.get_element_by_id("link").unwrap();
    let chain = ".layer ".repeat(8);
    assert!(doc.query_selector_all(&format!(".OtherPage {chain}.lia-link-navigation")).is_empty());
    assert!(doc.query_selector_all(&format!(".OtherPage:not(.CommunityPage) {chain}.lia-link-navigation")).is_empty());
    assert_eq!(doc.query_selector_all(&format!(".CommunityPage {chain}.lia-link-navigation")), vec![link]);
}

#[test]
#[ignore = "manual same-binary selector benchmark"]
fn benchmark_missing_ancestor_against_equivalent_functional_chain() {
    let html = format!("<main class=CommunityPage>{}<a class=lia-link-navigation>Link</a>{}</main>",
        "<div class=layer>".repeat(24), "</div>".repeat(24));
    let doc = parse_html(&html);
    let chain = ".layer ".repeat(8);
    for prefix in [".OtherPage", ":is(.OtherPage)", ".CommunityPage", ":is(.CommunityPage)"] {
        let selector = format!("{prefix} {chain}.lia-link-navigation");
        let start = std::time::Instant::now();
        for _ in 0..10 {
            let result = std::hint::black_box(doc.query_selector_all(&selector));
            assert_eq!(result.len(), usize::from(prefix.contains("CommunityPage")));
        }
        eprintln!("{prefix}: {:?} / 10 queries", start.elapsed());
    }
}
