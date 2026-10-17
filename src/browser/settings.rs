//! Browser preferences use normal HTML controls and delegated DOM events.

use std::sync::mpsc::Sender;
use super::chrome::{Appearance, Scheme, Theme};
use crate::{Document, dom::events::ListenerOptions};

pub(super) const URL: &str = "about:settings";
pub(super) fn is_url(url: &str) -> bool { url.split('#').next() == Some(URL) }

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Change {
    Theme(Theme), Scheme(Scheme), PageGlow(bool), Compact(bool), Motion(bool),
    Images(bool), Cache(bool), Navigation(bool), NewTab(String), UseCurrent, ResetNewTab,
}

pub(super) struct State<'a> {
    pub appearance: Appearance,
    pub images: bool,
    pub cache: bool,
    pub navigation: bool,
    pub newtab: &'a str,
}

pub(super) fn sync(document: &mut Document, state: &State<'_>) {
    let appearance = state.appearance;
    for (name, value) in [
        ("density", if appearance.compact { "compact" } else { "comfortable" }),
        ("newtab", state.newtab),
    ] {
        if let Some(id) = document.get_element_by_id(name) {
            if document.value(id) != value { document.set_value(id, value); }
        }
    }
    for (name, selected) in [("theme", match appearance.theme { Theme::System => "system", Theme::Light => "light", Theme::Dark => "dark" }),
        ("scheme", appearance.scheme.name())] {
        for id in document.query_selector_all(&format!("input[name={name}]")) {
            let checked = document.value(id) == selected;
            if document.checked(id) != checked { document.set_checked(id, checked); }
        }
    }
    for (name, checked) in [("page-glow", appearance.page_glow), ("motion", appearance.motion),
        ("images", state.images), ("cache", state.cache), ("navigation", state.navigation)] {
        if let Some(id) = document.get_element_by_id(name) {
            if document.checked(id) != checked { document.set_checked(id, checked); }
        }
    }
}

fn change(document: &Document, target: u32) -> Option<Change> {
    let name = document.get_attribute(target, "id")?;
    let checked = document.checked(target);
    let value = document.value(target);
    if checked && name.starts_with("theme-") {
        return Some(Change::Theme(match value.as_str() { "dark" => Theme::Dark, "light" => Theme::Light, _ => Theme::System }));
    }
    if checked && name.starts_with("scheme-") { return Scheme::from_name(&value).map(Change::Scheme); }
    match name.as_str() {
        "density" => Some(Change::Compact(value == "compact")),
        "page-glow" => Some(Change::PageGlow(checked)), "motion" => Some(Change::Motion(checked)),
        "images" => Some(Change::Images(checked)), "cache" => Some(Change::Cache(checked)),
        "navigation" => Some(Change::Navigation(checked)), "newtab" => Some(Change::NewTab(value)),
        _ => None,
    }
}

pub(super) fn document(state: &State<'_>, sender: Sender<Change>, wake: impl Fn() + Send + Sync + 'static) -> Document {
    let mut html = include_str!("assets/settings.html").replace("__BRAND__", &super::chrome::brand(false));
    for scheme in [Scheme::Mint, Scheme::Ocean, Scheme::Rose, Scheme::Gold, Scheme::Graphite] {
        let color = scheme.accent();
        html = html.replace(&format!("__{}__", scheme.name().to_ascii_uppercase()),
            &format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b));
    }
    let mut document = crate::parse_html(&html);
    document.base_url = URL.into();
    document.title = "Settings".into();
    sync(&mut document, state);
    let wake = std::sync::Arc::new(wake);
    let change_wake = wake.clone();
    let changes = sender.clone();
    let root = document.root.node_id;
    document.add_event_listener(root, "change", Box::new(move |event, document| {
        if let Some(change) = change(document, event.target) {
            if changes.send(change).is_ok() { change_wake(); }
        }
    }), ListenerOptions::default());
    document.add_event_listener(root, "click", Box::new(move |event, document| {
        let Some(button) = document.closest(event.target, "button") else { return; };
        let action = match document.get_attribute(button, "id").as_deref() {
            Some("use-current") => Change::UseCurrent,
            Some("reset-newtab") => Change::ResetNewTab,
            _ => return,
        };
        if sender.send(action).is_ok() { wake(); }
    }), ListenerOptions::default());
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_controls_reflect_values_and_emit_absolute_changes() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let state = State { appearance: Appearance::default(), images:true, cache:false, navigation:true, newtab:"about:newtab" };
        let mut doc = document(&state, sender, || {});
        for id in ["theme-system", "scheme-mint", "density", "motion", "page-glow", "images", "cache", "navigation", "newtab"] {
            assert!(doc.get_element_by_id(id).is_some(), "{id}");
        }
        assert!(doc.checked(doc.get_element_by_id("theme-system").unwrap()));
        let id = doc.get_element_by_id("theme-dark").unwrap();
        assert!(doc.activate_control_click(id));
        assert_eq!(receiver.try_recv().unwrap(), Change::Theme(Theme::Dark));
        let id = doc.get_element_by_id("images").unwrap();
        assert!(doc.activate_control_click(id));
        assert_eq!(receiver.try_recv().unwrap(), Change::Images(false));
        let id = doc.get_element_by_id("scheme-gold").unwrap();
        assert!(doc.activate_control_click(id));
        assert_eq!(receiver.try_recv().unwrap(), Change::Scheme(Scheme::Gold));
        assert!(receiver.try_recv().is_err(), "one change per activation");
        let id = doc.get_element_by_id("density").unwrap();
        doc.set_value(id, "compact");
        doc.send_select_update_notifications(id);
        assert_eq!(receiver.try_recv().unwrap(), Change::Compact(true));
        assert!(receiver.try_recv().is_err());
    }
}
