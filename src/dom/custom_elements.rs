use std::sync::Arc;

use crate::types::{CustomElement, CustomElementError, Document};

impl Document {
    /// Register a custom-element definition and upgrade matching parsed nodes.
    pub fn define_custom_element(
        &mut self,
        name: &str,
        definition: impl CustomElement + 'static,
    ) -> Result<(), CustomElementError> {
        self.custom_elements.insert(name.to_string(), Arc::new(definition))?;
        // HTML §4.13.4 define() step 17: the upgrade candidates are the
        // document's shadow-including descendants with this local name, in
        // shadow-including tree order (an element inside a shadow tree a
        // constructor made is upgraded too).
        for id in self.shadow_including_elements_named(name) {
            self.upgrade_custom_element(id);
        }
        let pending = self.pending_nodes.keys().copied().collect::<Vec<_>>();
        for id in pending {
            if self.tag_name(id) == Some(name) {
                self.upgrade_custom_element(id);
            }
        }
        Ok(())
    }

    /// Elements named `name` among the document's shadow-including
    /// descendants (DOM §4.2.2), in shadow-including tree order: an element,
    /// then its shadow tree, then its children.
    fn shadow_including_elements_named(&self, name: &str) -> Vec<u32> {
        let mut found = Vec::new();
        let mut stack: Vec<u32> = self.document_element().into_iter().collect();
        while let Some(id) = stack.pop() {
            if self.tag_name(id) == Some(name) {
                found.push(id);
            }
            let mut next = Vec::new();
            if let Some(root) = self.attached_shadow_root(id) {
                next.extend(self.child_nodes(root));
            }
            next.extend(self.child_nodes(id));
            stack.extend(next.into_iter().rev());
        }
        found
    }

    /// Upgrade one element, including its existing observed attributes.
    pub fn upgrade_custom_element(&mut self, id: u32) {
        if self.custom_elements.is_empty() {
            return;
        }
        let Some(name) = self.tag_name(id).map(str::to_owned) else {
            return;
        };
        let Some(definition) = self.custom_elements.get(&name) else {
            return;
        };
        let script_upgrade = definition.requires_upgrade_completion();
        if script_upgrade && self.namespace_uri(id).as_deref() != Some("http://www.w3.org/1999/xhtml") {
            return;
        }
        if !self.custom_elements.mark_upgraded(id) {
            return;
        }
        definition.construct(self, id);
        if !script_upgrade {
            self.complete_custom_element_upgrade(id);
        }
        for attribute in definition.observed_attribute_names() {
            if let Some(value) = self.get_attribute(id, attribute) {
                definition.attribute_changed_callback(self, id, attribute, None, Some(&value));
            }
        }
        if self.is_connected(id) {
            definition.connected_callback(self, id);
        }
    }

    pub(crate) fn complete_custom_element_upgrade(&mut self, id: u32) {
        if self.custom_elements.is_upgraded(id) {
            if let Some(node) = self.find_webcore_mut(id) {
                node.custom_element_upgraded = true;
            }
            self.style_dirty = true;
        }
    }

    /// Upgrade matching elements in a subtree without connecting a detached root.
    pub fn upgrade_custom_elements(&mut self, root: u32) {
        for id in self.custom_subtree_ids(root) {
            self.upgrade_custom_element(id);
        }
    }

    pub(crate) fn custom_subtree_ids(&self, root: u32) -> Vec<u32> {
        if self.custom_elements.is_empty() {
            return Vec::new();
        }
        let mut result = vec![root];
        let mut cursor = 0;
        while cursor < result.len() {
            result.extend(self.child_nodes(result[cursor]));
            cursor += 1;
        }
        result
    }

    pub(crate) fn custom_connected(&mut self, nodes: &[u32]) {
        for &id in nodes {
            let was_upgraded = self.custom_elements.is_upgraded(id);
            self.upgrade_custom_element(id);
            let definition = self
                .tag_name(id)
                .and_then(|name| self.custom_elements.get(name));
            if let Some(definition) = definition {
                // Upgrade itself already delivered the initial connection.
                // Existing elements receive a new callback when reinserted.
                if was_upgraded {
                    definition.connected_callback(self, id);
                }
            }
        }
    }

    pub(crate) fn custom_disconnected(&mut self, nodes: &[u32]) {
        for &id in nodes {
            if !self.custom_elements.is_upgraded(id) {
                continue;
            }
            let definition = self
                .tag_name(id)
                .and_then(|name| self.custom_elements.get(name));
            if let Some(definition) = definition {
                definition.disconnected_callback(self, id);
            }
        }
    }

    pub(crate) fn custom_attribute_changed(
        &mut self,
        id: u32,
        name: &str,
        old_value: Option<&str>,
        new_value: Option<&str>,
    ) {
        if !self.custom_elements.is_upgraded(id) {
            return;
        }
        let definition = self
            .tag_name(id)
            .and_then(|tag| self.custom_elements.get(tag));
        if let Some(definition) = definition {
            if definition.observes_attribute(name) {
                definition.attribute_changed_callback(self, id, name, old_value, new_value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn defined_selector_builtin_visibility_and_custom_upgrade() {
        struct Definition;
        impl CustomElement for Definition {
            fn construct(&self, doc: &mut Document, id: u32) {
                assert!(!doc.query_selector_all("x-gauge:defined").contains(&id));
            }
            fn connected_callback(&self, doc: &mut Document, id: u32) {
                assert!(doc.query_selector_all("x-gauge:defined").contains(&id));
            }
        }
        let mut doc = crate::load_html("<style>\
            :not(:defined):not([data-no-fouce]){animation:2s step-end hideBriefly}\
            @keyframes hideBriefly{from{opacity:0}to{opacity:0}}\
            x-gauge:defined{color:red}\
            </style><body><div id=ordinary>visible</div><x-gauge id=custom>custom</x-gauge>\
            <not-known id=unknown></not-known><font-face id=reserved></font-face></body>", 320.0);
        let ordinary = doc.get_element_by_id("ordinary").unwrap();
        let custom = doc.get_element_by_id("custom").unwrap();
        let reserved = doc.get_element_by_id("reserved").unwrap();
        assert!(doc.query_selector_all(":defined").contains(&ordinary));
        assert!(doc.query_selector_all(":defined").contains(&reserved));
        assert!(!doc.query_selector_all(":defined").contains(&custom));
        assert!(doc.find_webcore(ordinary).unwrap().style.rare().animations.is_empty());
        assert!(!doc.find_webcore(custom).unwrap().style.rare().animations.is_empty());
        doc.style_dirty = false;
        doc.define_custom_element("x-gauge", Definition).unwrap();
        assert!(doc.style_dirty);
        assert!(doc.query_selector_all(":defined").contains(&custom));
        assert!(doc.query_selector_all(":not(:defined)").contains(&doc.get_element_by_id("unknown").unwrap()));
        let sheet = doc.stylesheet.clone();
        crate::css::apply_cascade_vp(&mut doc.root, &sheet, None, 16.0, 320.0, 160.0, 0, false);
        assert!(doc.find_webcore(custom).unwrap().style.rare().animations.is_empty());
        assert_eq!(doc.find_webcore(custom).unwrap().style.text.color, crate::types::Color::rgb(255, 0, 0));
        assert!(!doc.find_webcore(ordinary).unwrap().attributes.contains_key("custom_element_upgraded"));
    }

    #[test]
    fn empty_registry_skips_subtree_work_without_losing_late_upgrades() {
        let mut document = crate::load_html(
            "<body><div id=host><x-meter></x-meter><span>ordinary</span></div></body>", 800.0);
        let host = document.get_element_by_id("host").unwrap();
        let skipped = document.custom_subtree_ids(host);
        assert!(skipped.is_empty());
        assert_eq!(skipped.capacity(), 0);
        let events = Arc::new(Mutex::new(Vec::new()));
        document.define_custom_element("x-meter", Recorder(events.clone())).unwrap();
        assert_eq!(*events.lock().unwrap(), ["construct", "connected"]);
        assert!(!document.custom_subtree_ids(host).is_empty());
        document.remove_child(host);
        let body = document.query_selector("body").unwrap();
        document.append_child(body, host);
        assert_eq!(*events.lock().unwrap(), ["construct", "connected", "disconnected", "connected"]);
    }

    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl CustomElement for Recorder {
        fn observed_attributes(&self) -> &[&str] {
            &["data-value"]
        }

        fn construct(&self, _: &mut Document, _: u32) {
            self.0.lock().unwrap().push("construct".into());
        }

        fn connected_callback(&self, _: &mut Document, _: u32) {
            self.0.lock().unwrap().push("connected".into());
        }

        fn disconnected_callback(&self, _: &mut Document, _: u32) {
            self.0.lock().unwrap().push("disconnected".into());
        }

        fn attribute_changed_callback(
            &self,
            _: &mut Document,
            _: u32,
            name: &str,
            old: Option<&str>,
            new: Option<&str>,
        ) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{name}:{old:?}->{new:?}"));
        }
    }

    #[test]
    fn late_definition_upgrades_existing_markup_in_lifecycle_order() {
        let mut document = crate::load_html(
            "<body><x-meter data-value='one'></x-meter></body>",
            800.0,
        );
        let events = Arc::new(Mutex::new(Vec::new()));
        document
            .define_custom_element("x-meter", Recorder(events.clone()))
            .unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            ["construct", "data-value:None->Some(\"one\")", "connected"]
        );
    }

    #[test]
    fn created_element_connects_once_and_observed_attribute_changes() {
        let mut document = crate::load_html("<body></body>", 800.0);
        let events = Arc::new(Mutex::new(Vec::new()));
        document
            .define_custom_element("x-meter", Recorder(events.clone()))
            .unwrap();
        let node = document.create_element("x-meter");
        document.set_attribute(node, "data-value", "one");
        assert_eq!(
            *events.lock().unwrap(),
            ["construct", "data-value:None->Some(\"one\")"]
        );
        let body = document.query_selector("body").unwrap();
        document.append_child(body, node);
        document.set_attribute(node, "data-value", "two");
        document.remove_child(node);
        document.append_child(body, node);
        assert_eq!(
            *events.lock().unwrap(),
            [
                "construct",
                "data-value:None->Some(\"one\")",
                "connected",
                "data-value:Some(\"one\")->Some(\"two\")",
                "disconnected",
                "connected"
            ]
        );
    }

    #[test]
    fn definition_names_and_duplicates_are_checked() {
        let mut document = Document::new();
        let events = Arc::new(Mutex::new(Vec::new()));
        assert_eq!(
            document.define_custom_element("meter", Recorder(events.clone())),
            Err(CustomElementError::InvalidName)
        );
        document
            .define_custom_element("x-meter", Recorder(events.clone()))
            .unwrap();
        assert_eq!(
            document.define_custom_element("x-meter", Recorder(events)),
            Err(CustomElementError::AlreadyDefined)
        );
    }

    #[test]
    fn nested_elements_disconnect_and_reconnect_with_their_parent() {
        let mut document = crate::load_html("<body><div id='host'><x-meter></x-meter></div></body>", 800.0);
        let events = Arc::new(Mutex::new(Vec::new()));
        document.define_custom_element("x-meter", Recorder(events.clone())).unwrap();
        let host = document.query_selector("#host").unwrap();
        let body = document.query_selector("body").unwrap();
        document.remove_child(host);
        document.append_child(body, host);
        assert_eq!(*events.lock().unwrap(), ["construct", "connected", "disconnected", "connected"]);
    }

    #[test]
    fn removing_an_observed_attribute_reports_old_and_null() {
        let mut document = crate::load_html("<body><x-meter data-value='one'></x-meter></body>", 800.0);
        let events = Arc::new(Mutex::new(Vec::new()));
        document.define_custom_element("x-meter", Recorder(events.clone())).unwrap();
        let meter = document.query_selector("x-meter").unwrap();
        document.remove_attribute(meter, "data-value");
        assert_eq!(events.lock().unwrap().last().unwrap(), "data-value:Some(\"one\")->None");
    }
}
