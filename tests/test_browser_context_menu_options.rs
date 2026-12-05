use webcore::browser::{BrowserChrome, BrowserOptions};

#[test]
fn browser_context_menu_policy_is_independent_of_chrome() {
    assert!(BrowserOptions::default().default_context_menu);
    let app = BrowserOptions {
        chrome: BrowserChrome::NONE,
        default_context_menu: false,
        ..Default::default()
    };
    assert!(!app.default_context_menu);
    let chromeless_browser = BrowserOptions {
        chrome: BrowserChrome::NONE,
        ..Default::default()
    };
    assert!(chromeless_browser.default_context_menu);
}
