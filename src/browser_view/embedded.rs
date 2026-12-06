//! Child documents reuse BrowserView and publish retained surfaces through image paint commands.

use super::*;
use crate::types::{Display, Rect};

#[derive(Clone, PartialEq)]
enum Source {
    Inline(String),
    Url(String),
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct SandboxRestrictions {
    pub(super) opaque_origin: bool,
    pub(super) forms: bool,
    pub(super) navigation: bool,
    pub(super) popups: bool,
    pub(super) downloads: bool,
}

pub(super) struct TargetNavigation {
    url: String,
    target: String,
    options: Option<PageLoadOptions>,
}

impl SandboxRestrictions {
    fn inherited(parent: Self, attribute: Option<&str>) -> Self {
        let Some(attribute) = attribute else {
            return parent;
        };
        let allows = |name: &str| {
            attribute
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case(name))
        };
        Self {
            opaque_origin: parent.opaque_origin || !allows("allow-same-origin"),
            forms: parent.forms || !allows("allow-forms"),
            navigation: parent.navigation
                || !(allows("allow-top-navigation")
                    || allows("allow-top-navigation-by-user-activation")),
            popups: parent.popups || !allows("allow-popups"),
            downloads: parent.downloads || !allows("allow-downloads"),
        }
    }
}

pub(super) struct EmbeddedView {
    pub(super) view: Box<BrowserView>,
    source: Option<Arc<Source>>,
    name: String,
    sandbox: Option<String>,
    pub(super) dirty: bool,
    pub(super) scale: f32,
    /// The frame element's effective zoom (`frame_viewport`).
    pub(super) zoom: f32,
    pub(super) published_paint: Option<super::CompletedViewportPaint>,
    pub(super) published_pixels: std::sync::Weak<Vec<u8>>,
    count: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) load_event_pending: bool,
    pub(super) visible: bool,
    /// An `<object>` owner: its load outcome, read from
    /// `DocumentResponse::load_failed`, decides document vs fallback.
    object_response: Option<Arc<std::sync::Mutex<crate::loading::DocumentResponse>>>,
    /// The object's current source failed; the view stays as a marker so a
    /// changed `data` loads again (HTML §4.8.7).
    object_failed: bool,
    pixels: usize,
    pixel_budget: Arc<std::sync::atomic::AtomicUsize>,
}

impl EmbeddedView {
    /// The scale the child document paints at for a parent `scale`.
    pub(super) fn paint_scale(&self, scale: f32) -> f32 { scale * self.zoom }
}

/// css-viewport-1 §5: the one place a frame element's zoom reaches its
/// document. The child lays out in its own CSS pixels (the content box over
/// the effective zoom), paints at the device scale times the zoom
/// (`EmbeddedView::paint_scale`), and hit points divide by it. Returns the
/// viewport width, height and the zoom.
pub(super) fn frame_viewport(node: &WebCore) -> (f32, f32, f32) {
    let zoom = crate::css::zoom::effective(&node.style);
    let zoom = if zoom.is_finite() && zoom > 0.0 { zoom } else { 1.0 };
    let content = node.layout.content_rect;
    ((content.w / zoom).max(1.0), (content.h / zoom).max(1.0), zoom)
}

impl Drop for EmbeddedView {
    fn drop(&mut self) {
        self.count
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        self.pixel_budget
            .fetch_sub(self.pixels, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The canvas an embedded document paints over (css-color-adjust-1 §2.2):
/// transparent, or opaque `Canvas` when the frame element's used color
/// scheme differs from the embedded document element's.
fn embedded_canvas_background(embedder_scheme: &str, child: &BrowserView) -> tiny_skia::Color {
    let root_scheme = child.document().and_then(|doc| doc.document_element()
        .and_then(|root| doc.get_computed_style(root).map(|style| style.text.color_scheme.clone())));
    root_scheme.and_then(|root| crate::css::value_parse::embedded_canvas_color(embedder_scheme, &root))
        .map_or(tiny_skia::Color::TRANSPARENT, |color| color.to_tiny_skia())
}

#[derive(Clone)]
struct Descriptor {
    id: u32,
    source: Arc<Source>,
    name: String,
    sandbox: Option<String>,
    width: f32,
    height: f32,
    visible: bool,
    lazy: bool,
    /// `[marginwidth, marginheight]` for the child's body (HTML §15.3.3).
    margins: Option<[Option<u32>; 2]>,
    /// An `<object>` owner (HTML §4.8.7), not an iframe/frame.
    object: bool,
}

/// Elements that own a content navigable: iframe, frame, and an `<object>`
/// whose data names a document (HTML §4.8.7), also after that load
/// failed, so a changed `data` is seen and loads again.
fn is_frame_owner(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "iframe" | "frame") || node.nested_document_source().is_some()
}

fn embedded_box_visual_eligible(node: &WebCore) -> bool {
    node.used_display() != Display::None
        && node.style.text.visibility
        && node.layout.content_rect.w > 0.0
        && node.layout.content_rect.h > 0.0
}

fn embedded_visual_eligible(node: &WebCore, rect: Rect, width: f32, height: f32) -> bool {
    embedded_box_visual_eligible(node)
        && rect.w > 0.0
        && rect.h > 0.0
        && rect.right() > 0.0
        && rect.bottom() > 0.0
        && rect.x < width
        && rect.y < height
}

#[cfg(test)]
thread_local! {
    static EMBEDDED_VISUAL_RECT_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static EMBEDDED_LEAF_POLL_SKIPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn embedded_visual_at(doc: &Document, node: &WebCore, width: f32, height: f32) -> bool {
    if !embedded_box_visual_eligible(node) { return false; }
    #[cfg(test)]
    EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.set(queries.get() + 1));
    let rect = doc.get_bounding_client_rect(node.node_id).unwrap_or_default();
    embedded_visual_eligible(node, rect, width, height)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct EmptyEmbeddedDiscovery {
    load_id: usize,
    root_address: usize,
    root_id: u32,
    layout_generation: u64,
    streamed_html_len: usize,
    viewport: [u32; 2],
}

pub(super) struct EmbeddedDiscovery {
    key: EmptyEmbeddedDiscovery,
    base: String,
    url: String,
    descriptors: Vec<Descriptor>,
}

fn refresh_descriptor(doc: &Document, node: &WebCore, descriptor: &mut Descriptor,
    width: f32, height: f32) {
    (descriptor.width, descriptor.height, _) = frame_viewport(node);
    descriptor.visible = embedded_visual_at(doc, node, width, height);
    descriptor.margins = crate::html::container_frame_margins(node);
}

impl BrowserView {
    pub(super) fn advance_embedded_discovery_byte_progress(&mut self, previous: usize, next: usize) {
        // No DOM change occurred. Retain validated membership without weakening
        // the load/root/layout/base checks in the discovery key.
        if let Some(key) = self.empty_embedded_discovery.as_mut()
            && key.streamed_html_len == previous
        {
            key.streamed_html_len = next;
        }
        if let Some(cache) = self.embedded_discovery.as_mut()
            && cache.key.streamed_html_len == previous
        {
            cache.key.streamed_html_len = next;
        }
    }

    pub(super) fn embedded_publication_owners_ready(&self) -> bool {
        // Navigation can affect the host even when the child has no pixels.
        if self.embedded_views.values().any(|child|
            child.view.document_navigation_pending || child.view.joint_navigation_pending) {
            return false;
        }
        if !self.embedded_work_deferred && self.embedded_views.values().all(|child|
            !child.load_event_pending && child.view.visible_input_presentation.is_none()
                && !child.view.embedded_work_deferred) {
            return true;
        }
        let Some(frame) = self.stream_frame.as_ref() else { return false; };
        let doc = &frame.doc;
        if doc.style_dirty || doc.native_state_dirty || doc.has_dirty_layout() { return false; }
        let Some(discovery) = self.embedded_discovery.as_ref() else { return false; };
        let key = EmptyEmbeddedDiscovery {
            load_id: self.load_id, root_address: &doc.root as *const WebCore as usize,
            root_id: doc.root.node_id, layout_generation: doc.layout_generation,
            streamed_html_len: self.streamed_html_len,
            viewport: [self.width.to_bits(), self.height.to_bits()],
        };
        if discovery.key != key || discovery.base != doc.base_url || discovery.url != self.url
            || discovery.descriptors.len() > 64
            || self.embedded_views.keys().any(|id|
                !discovery.descriptors.iter().any(|descriptor| descriptor.id == *id)) {
            return false;
        }
        // Recheck current client geometry, including scroll and transforms;
        // cached child.visible alone cannot authenticate an offscreen owner.
        discovery.descriptors.iter().all(|descriptor| {
            let Some(node) = doc.get_node(descriptor.id).filter(|node|
                is_frame_owner(node)) else { return false; };
            let visible = embedded_visual_at(doc, node, self.width, self.height);
            let child = self.embedded_views.get(&descriptor.id);
            let pending = child.is_some_and(|child|
                child.load_event_pending || child.view.visible_input_presentation.is_some()
                    || child.view.embedded_work_deferred);
            if self.embedded_work_deferred || pending {
                !visible
            } else {
                // Unknown/unprocessed visible descriptors cannot borrow the
                // separate pixel proof, which validates known visible owners.
                !visible || child.is_some_and(|child| child.visible)
            }
        })
    }

    #[cfg(test)]
    pub(super) fn update_embedded_views(&mut self) -> bool {
        self.update_embedded_views_with_budget(&IdlePollBudget::new())
    }

    pub(super) fn update_embedded_views_with_budget(&mut self, budget: &IdlePollBudget) -> bool {
        let _profile = crate::profile::span(crate::profile::Phase::EmbeddedUpdate);
        self.embedded_work_deferred = false;
        if self.embedded_depth >= 16 {
            return false;
        }
        let Some(doc) = self.active_doc() else {
            return false;
        };
        // Shared BrowserDocument handles permit unflagged raw tree writes.
        // Only privately owned stream documents have a bounded invalidation path.
        // Pending style or layout does not change membership; DOM/source writes
        // invalidate this cache through mutable access or streamed byte counts,
        // and a committed layout or viewport change rescans.
        let empty_key = self.stream_frame.is_some()
            .then_some(EmptyEmbeddedDiscovery {
                load_id: self.load_id,
                root_address: &doc.root as *const WebCore as usize,
                root_id: doc.root.node_id,
                layout_generation: doc.layout_generation,
                streamed_html_len: self.streamed_html_len,
                viewport: [self.width.to_bits(), self.height.to_bits()],
            });
        if empty_key.is_some() && empty_key == self.empty_embedded_discovery
            && self.embedded_views.is_empty()
        {
            return false;
        }
        let base = doc.base_url.clone();
        let origin = self.effective_origin_url().to_string();
        let cached = self.embedded_discovery.as_ref().filter(|cache|
            empty_key == Some(cache.key) && cache.base == base && cache.url == self.url);
        let mut descriptors = cached.map(|cache| cache.descriptors.clone());
        let mut valid = true;
        if let Some(items) = descriptors.as_mut() {
            for item in items {
                let Some(node) = doc.get_node(item.id).filter(|node| is_frame_owner(node)) else {
                    valid = false;
                    break;
                };
                refresh_descriptor(&doc, node, item, self.width, self.height);
            }
        }
        if !valid { descriptors = None; }
        let cache_hit = descriptors.is_some();
        let mut descriptors = descriptors.unwrap_or_default();
        let mut cacheable = empty_key.is_some();
        let mut ids = std::collections::HashSet::new();
        #[cfg(test)]
        let scanned = self.embedded_discovery_scans + 1;
        if !cache_hit { Document::walk_all(&doc.root, &mut |node| {
            // Projected slot copies can share IDs; indexed lookup must identify
            // precisely the same frame as discovery, never a different copy.
            if crate::types::is_projected_slot_subtree(node) { cacheable = false; }
            if !is_frame_owner(node) {
                return;
            }
            cacheable &= node.node_id != 0 && ids.insert(node.node_id)
                && doc.get_node(node.node_id).is_some_and(|found| std::ptr::eq(found, node));
            let source = if let Some(html) = node
                .attributes
                .get("srcdoc")
                .filter(|_| node.tag == "iframe")
            {
                Source::Inline(html.clone())
            } else if let Some(data) = node.nested_document_source() {
                Source::Url(resolve_browser_target(data, &base, &self.url))
            } else {
                let url = node
                    .attributes
                    .get("src")
                    .filter(|url| !url.trim().is_empty())
                    .map(|url| resolve_browser_target(url, &base, &self.url))
                    .unwrap_or_else(|| "about:blank".into());
                Source::Url(url)
            };
            descriptors.push(Descriptor {
                id: node.node_id,
                source: Arc::new(source),
                name: node.attributes.get("name").cloned().unwrap_or_default(),
                sandbox: node.attributes.get("sandbox").cloned().filter(|_| node.tag == "iframe"),
                width: frame_viewport(node).0,
                height: frame_viewport(node).1,
                visible: embedded_visual_at(&doc, node, self.width, self.height),
                lazy: node
                    .attributes
                    .get("loading")
                    .is_some_and(|value| value.eq_ignore_ascii_case("lazy")),
                margins: crate::html::container_frame_margins(node),
                object: node.tag == "object",
            });
        }); }
        drop(doc);
        #[cfg(test)]
        { if !cache_hit { self.embedded_discovery_scans = scanned; } }
        let validated_empty = if descriptors.is_empty() { empty_key } else { None };
        // Publish before any DOM callbacks/navigation. Their existing mutable
        // access invalidates both caches and must not be overwritten afterward.
        self.empty_embedded_discovery = validated_empty;
        if !cache_hit {
            self.embedded_discovery = empty_key.filter(|_| cacheable).map(|key| EmbeddedDiscovery {
                key, base: base.clone(), url: self.url.clone(), descriptors: descriptors.clone(),
            });
        }
        self.remember_current_history_entry();
        self.embedded_views
            .retain(|id, _| descriptors.iter().any(|item| item.id == *id));
        let mut changed = false;
        let mut navigations = Vec::new();
        let mut recovered_objects = Vec::new();
        descriptors.truncate(64);
        let count = descriptors.len();
        let start = self.embedded_poll_cursor % count.max(1);
        descriptors.rotate_left(start);
        let mut resume = None;
        for (offset, descriptor) in descriptors.into_iter().enumerate() {
            let visible = descriptor.visible && !self.embedded_visual_deferred;
            let guaranteed_progress = budget.exhausted() && !budget.work_started.get();
            if budget.exhausted() && budget.work_started.get() {
                self.embedded_work_deferred = true;
                resume.get_or_insert((start + offset) % count);
                break;
            }
            budget.work_started.set(true);
            if !self.embedded_views.contains_key(&descriptor.id)
                && self
                    .embedded_count
                    .fetch_update(
                        std::sync::atomic::Ordering::Relaxed,
                        std::sync::atomic::Ordering::Relaxed,
                        |count| (count < 64).then_some(count + 1),
                    )
                    .is_err()
            {
                continue;
            }
            let mut options = self.options.clone();
            options.request_method = "GET".into();
            options.request_body = None;
            options.request_content_type = None;
            options.embedding_ancestors.insert(0, origin.clone());
            let object_response = descriptor.object.then(|| {
                let response = Arc::new(std::sync::Mutex::new(crate::loading::DocumentResponse::default()));
                options.document_response = Some(response.clone());
                response
            });
            let child = self.embedded_views.entry(descriptor.id).or_insert_with(|| {
                let mut view = BrowserView::new(descriptor.width, descriptor.height, options);
                view.renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
                view.embedded_depth = self.embedded_depth + 1;
                view.embedded_count = self.embedded_count.clone();
                view.embedded_pixels = self.embedded_pixels.clone();
                view.wake = self.wake.clone();
                EmbeddedView {
                    view: Box::new(view),
                    source: None,
                    name: String::new(),
                    sandbox: None,
                    dirty: true,
                    scale: 0.0,
                    zoom: 1.0,
                    published_paint: None,
                    published_pixels: std::sync::Weak::new(),
                    count: self.embedded_count.clone(),
                    load_event_pending: false,
                    visible,
                    object_response,
                    object_failed: false,
                    pixels: 0,
                    pixel_budget: self.embedded_pixels.clone(),
                }
            });
            child.name = descriptor.name;
            child.visible = visible;
            child.dirty |= child.view.set_embedded_visual_visibility(visible);
            if child.view.background_geometry_preparation != self.background_geometry_preparation {
                child.view.set_background_geometry_preparation(self.background_geometry_preparation);
            }
            let source_changed = child.source.as_ref().is_none_or(|source|
                !Arc::ptr_eq(source, &descriptor.source) && source != &descriptor.source);
            if source_changed
                && (!descriptor.lazy
                    || visible
                    || matches!(descriptor.source.as_ref(), Source::Inline(_)))
            {
                if child.object_failed || child.object_response.is_some() {
                    // A new `data` reruns the object algorithm: back to the
                    // document path until this load's outcome is known.
                    if let Some(response) = child.object_response.as_ref()
                        && let Ok(mut response) = response.lock() {
                        response.load_failed = false;
                    }
                    if child.object_failed {
                        child.object_failed = false;
                        recovered_objects.push(descriptor.id);
                    }
                }
                child.sandbox = descriptor.sandbox;
                child.view.embedded_sandbox =
                    SandboxRestrictions::inherited(self.embedded_sandbox, child.sandbox.as_deref());
                child.view.inherited_origin_url = Some(origin.clone());
                match descriptor.source.as_ref() {
                    Source::Inline(html) => {
                        child
                            .view
                            .install_embedded_markup(html, &base, "about:srcdoc")
                    }
                    Source::Url(url) if url == "about:blank" => {
                        child.view.install_embedded_markup("", &base, "about:blank")
                    }
                    Source::Url(url) if reqwest::Url::parse(url).is_ok_and(|parsed|
                        !matches!(parsed.scheme(), "http" | "https" | "file" | "data" | "about")) => {
                        // Unsupported child-frame schemes are not HTTP resources.
                        child.view.install_embedded_markup("", &base, "about:blank")
                    }
                    Source::Url(url) => child.view.navigate(url.clone()),
                }
                child.source = Some(descriptor.source);
                child.view.document_navigation_pending = false;
                if let Some(id) = self.current_history_id {
                    child.view.set_history_entry(id);
                }
                child.dirty = true;
                child.load_event_pending = true;
                changed = true;
            } else if !source_changed {
                child.source = Some(descriptor.source);
            }
            if child.view.viewport_size() != (descriptor.width, descriptor.height) {
                child.view.resize_embedded_view(descriptor.width, descriptor.height);
                child.dirty = true;
            }
            // HTML §15.3.3: the frame's margins reach the child's body; a
            // newly installed child document takes them here too.
            if child.view.document().is_some_and(|doc| doc.container_frame_margins() != descriptor.margins)
                && let Some(mut doc) = child.view.document_mut() {
                child.dirty |= doc.set_container_frame_margins(descriptor.margins);
            }
            if child.view.settled_leaf_poll_can_be_skipped() {
                #[cfg(test)]
                EMBEDDED_LEAF_POLL_SKIPS.with(|skips| skips.set(skips.get() + 1));
            } else if !child.view.visible_input_priority_at(Instant::now()) {
                child.dirty |= child.view.poll_with_budget(budget);
            }
            child.dirty |= child.view.dispatch_pending_hash_events();
            child.dirty |= child.view.drain_pending_navigation();
            if child.view.embedded_visual_deferred {
                // Once finalization starts, Frame owns resource installation:
                // collect completed geometry before accepting another batch.
                let frame_resources = child.view.hidden_finalization_uses_frame_resources(child.load_event_pending);
                if !frame_resources {
                    child.dirty |= child.view.poll_deferred_embedded_resources(budget);
                }
                // Preserve existing load/geometry ordering with one final hidden preparation.
                if child.load_event_pending && !child.view.loading && child.view.embedded_finalization_pending()
                    && child.view.stream_frame.as_ref().is_none_or(|frame|
                        !frame.doc.has_pending_async_inline_stylesheets())
                    && (!budget.exhausted() || !child.view.stream_layout_committed || guaranteed_progress)
                {
                    child.dirty |= child.view.update_streamed_frame_before_paint();
                }
            } else if !budget.exhausted() || !child.view.stream_layout_committed || guaranteed_progress {
                child.dirty |= child.view.update_embedded_streamed_frame_if_due();
            } else if child.view.stream_update_pending() {
                self.embedded_work_deferred = true;
                resume.get_or_insert((start + offset + 1) % count);
            }
            changed |= child.dirty && child.visible;
            if child.view.take_document_navigation() {
                self.document_navigation_pending = true;
                self.joint_navigation_pending = true;
            }
            navigations.append(&mut child.view.pending_target_navigation);
            self.auxiliary_navigations
                .append(&mut child.view.auxiliary_navigations);
        }
        self.embedded_poll_cursor = resume.unwrap_or((start + 1) % count.max(1));
        for id in recovered_objects {
            self.set_object_fallback(id, false);
            changed = true;
        }
        let loaded = self
            .embedded_views
            .iter_mut()
            .filter_map(|(&id, child)| {
                if child.load_event_pending && !child.view.loading && !child.view.embedded_finalization_pending()
                    && child.view.stream_frame.as_ref().is_none_or(|frame|
                        !frame.doc.has_pending_async_inline_stylesheets())
                {
                    child.load_event_pending = false;
                    // HTML §4.8.7 step "if the load failed (e.g. there was
                    // an HTTP 404 error, there was a DNS error)": fire
                    // `error` and show the fallback content. A non-2xx
                    // response counts even with an HTML body. Iframes never
                    // fall back, so only an object reads the outcome.
                    let failed = child.object_response.as_ref()
                        .is_some_and(|response| response.lock().is_ok_and(|response| response.load_failed));
                    child.object_failed = failed;
                    Some((id, child.object_response.is_some(), failed))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let mut failed_objects = Vec::new();
        if !loaded.is_empty() {
            if let Some(mut doc) = self.active_doc_mut() {
                for (id, object, failed) in loaded {
                    if !object {
                        let mut event = crate::dom::events::DomEvent::new("load", id);
                        doc.dispatch_dom_event(&mut event);
                        continue;
                    }
                    if failed { failed_objects.push(id); }
                    // Object events are queued element tasks (DOM
                    // manipulation task source, HTML §4.8.7).
                    doc.queue_element_task(crate::types::task_queue::TaskSource::DomManipulation,
                        id, if failed { "error" } else { "load" });
                }
            }
        }
        for id in failed_objects {
            self.set_object_fallback(id, true);
            changed = true;
        }
        for navigation in navigations {
            if navigation.target.eq_ignore_ascii_case("_parent") {
                self.apply_target_request(navigation.url, navigation.options);
            } else {
                self.navigate_target_request(navigation.url, navigation.target, navigation.options);
            }
            changed = true;
        }
        changed
    }

    /// HTML §4.8.7: an `<object>` whose document failed shows its fallback
    /// content (an ordinary element); a new `data` brings the navigable back.
    fn set_object_fallback(&mut self, id: u32, failed: bool) {
        if let Some(mut doc) = self.active_doc_mut()
            && let Some(node) = doc.find_webcore_mut(id) {
            node.image_load_failed = failed;
            if failed { node.image_data = None; }
            crate::css::cascade::mark_layout_subtree_dirty(node);
        }
        if let Some(frame) = self.stream_frame.as_mut() { frame.mark_layout_dirty(); }
        self.stream_needs_layout = true;
    }

    fn settled_leaf_poll_can_be_skipped(&mut self) -> bool {
        if self.loading || (!self.embedded_visual_deferred && !self.stream_layout_committed)
            || self.html_parse_backlog || self.deferred_load_result.is_some()
            || self.embedded_work_deferred || !self.embedded_views.is_empty()
            || !self.pending_hash_events.is_empty()
            || (!self.embedded_visual_deferred && self.stream_update_pending())
            || (self.embedded_visual_deferred && self.stream_idle_state().0)
        {
            return false;
        }
        let Some(frame) = self.stream_frame.as_ref() else {
            // Shared documents allow raw writes outside BrowserView's guards.
            return false;
        };
        let key = EmptyEmbeddedDiscovery {
            load_id: self.load_id,
            root_address: &frame.doc.root as *const WebCore as usize,
            root_id: frame.doc.root.node_id,
            layout_generation: frame.doc.layout_generation,
            streamed_html_len: self.streamed_html_len,
            viewport: [self.width.to_bits(), self.height.to_bits()],
        };
        if self.empty_embedded_discovery != Some(key) {
            return false;
        }
        // Preserve queued delivery, even if it arrives without a loading flag.
        // The normal poll consumes this saved event in the same parent turn.
        let queued = self.rx.try_recv().ok().or_else(|| {
            let (load_id, rx) = self.prepared_rx.as_ref()?;
            rx.try_recv().ok().map(|event| BrowserViewLoadResult::from_prepared(*load_id, event))
        });
        if let Some(event) = queued {
            self.deferred_load_result = Some(event);
            return false;
        }
        true
    }

    fn update_embedded_streamed_frame_if_due(&mut self) -> bool {
        // Reuse parent idle's backlog rule, including its first-layout and
        // interaction exceptions, instead of cascading each partial child batch.
        !self.embedded_visual_deferred
            && !self.defer_queued_html_layout()
            && self.stream_frame_update_due()
            && self.stream_idle_state().0
            && self.update_streamed_frame_before_paint()
    }

    fn set_embedded_visual_visibility(&mut self, visible: bool) -> bool {
        let changed = self.embedded_visual_deferred == visible;
        self.embedded_visual_deferred = !visible;
        if changed && visible {
            self.last_stream_frame_update = None;
            self.stream_needs_layout |= self.stream_frame.is_some();
        }
        if !visible && changed {
            for child in self.embedded_views.values_mut() {
                child.visible = false;
                child.view.set_embedded_visual_visibility(false);
            }
        }
        if changed { self.wire_streamed_font_resources(); }
        changed
    }

    fn embedded_finalization_pending(&self) -> bool {
        self.stream_needs_layout || self.geometry_preparation_pending()
            || self.stream_frame.as_ref().is_some_and(|frame|
                frame.needs_immediate_update() || frame.has_pending_style_or_resource_commit())
    }

    fn hidden_finalization_uses_frame_resources(&self, load_event_pending: bool) -> bool {
        load_event_pending && !self.loading && self.embedded_finalization_pending()
            && self.stream_frame.as_ref().is_some_and(|frame|
                !frame.doc.has_pending_async_inline_stylesheets())
    }

    fn resize_embedded_view(&mut self, width: f32, height: f32) {
        if !self.embedded_visual_deferred {
            self.resize(width, height);
            return;
        }
        if (self.width - width).abs() < 0.5 && (self.height - height).abs() < 0.5 {
            return;
        }
        self.width = width.max(1.0);
        self.height = height.max(1.0);
        if let Some(frame) = self.stream_frame.as_mut() {
            frame.set_viewport(self.width, self.height);
        }
        self.stream_needs_layout = true;
        self.empty_embedded_discovery = None;
        self.embedded_discovery = None;
        self.invalidate_backing();
    }

    fn poll_deferred_embedded_resources(&mut self, budget: &IdlePollBudget) -> bool {
        self.poll_deferred_embedded_resources_at(budget, Instant::now())
    }

    fn poll_deferred_embedded_resources_at(&mut self, budget: &IdlePollBudget, now: Instant) -> bool {
        if budget.exhausted() { return false; }
        let Some(frame) = self.stream_frame.as_mut() else { return false; };
        let time = Duration::from_millis(1);
        let css = frame.poll_streamed_stylesheets_if_due_at(now);
        let images = !budget.exhausted()
            && frame.doc.poll_pending_images_budgeted(16, time).loaded_any;
        let fonts = !budget.exhausted() && frame.engine.poll_pending_fonts_budgeted(4, time);
        let media_due = self.last_stream_frame_update.is_none_or(|last|
            now.saturating_duration_since(last) >= BACKGROUND_MEDIA_INTERVAL);
        let media = if !budget.exhausted() && media_due && frame.needs_media_progress() {
            budget.work_started.set(true);
            self.last_stream_frame_update = Some(now);
            frame.poll_hidden_media(16, time)
        } else {
            false
        };
        let changed = css || images || fonts || media;
        if changed {
            budget.work_started.set(true);
            if images || fonts {
                frame.engine.invalidate_cascade();
                frame.mark_style_dirty();
            }
            self.stream_needs_layout |= css || images || fonts;
        }
        changed
    }

    pub(super) fn navigate_link_target(&mut self, url: String, target: String) {
        self.navigate_target_request(url, target, None);
    }

    pub(super) fn apply_target_request(&mut self, url: String, request: Option<PageLoadOptions>) {
        if let Some(request) = request {
            let mut options = self.options.clone();
            options.request_method = request.request_method;
            options.request_body = request.request_body;
            options.request_content_type = request.request_content_type;
            self.document_navigation_pending = true;
            self.navigate_with_options(url, options);
        } else {
            self.navigate(url);
        }
    }

    pub(super) fn navigate_target_request(
        &mut self,
        url: String,
        target: String,
        options: Option<PageLoadOptions>,
    ) {
        if target.is_empty() || target.eq_ignore_ascii_case("_self") {
            self.apply_target_request(url, options);
        } else if target.eq_ignore_ascii_case("_blank") {
            if !self.embedded_sandbox.popups {
                self.auxiliary_navigations.push_back(TargetNavigation {
                    url,
                    target,
                    options,
                });
                self.wake();
            }
        } else if target.eq_ignore_ascii_case("_parent") || target.eq_ignore_ascii_case("_top") {
            if self.embedded_depth == 0 {
                self.apply_target_request(url, options);
            } else if !self.embedded_sandbox.navigation {
                self.pending_target_navigation.push(TargetNavigation {
                    url,
                    target,
                    options,
                });
                self.wake();
            }
        } else if !self.embedded_sandbox.navigation {
            if !self.navigate_named_frame(&target, &url, &options) {
                if self.embedded_depth > 0 {
                    self.pending_target_navigation.push(TargetNavigation {
                        url,
                        target,
                        options,
                    });
                } else if !self.embedded_sandbox.popups {
                    self.auxiliary_navigations.push_back(TargetNavigation {
                        url,
                        target,
                        options,
                    });
                }
                self.wake();
            }
        }
    }

    fn navigate_named_frame(
        &mut self,
        name: &str,
        url: &str,
        options: &Option<PageLoadOptions>,
    ) -> bool {
        // Names are case-sensitive; reserved target keywords are not.
        let mut ids = self.embedded_views.keys().copied().collect::<Vec<_>>();
        ids.sort_unstable();
        for id in ids {
            let child = self.embedded_views.get_mut(&id).unwrap();
            if child.name == name {
                child
                    .view
                    .apply_target_request(url.to_string(), options.clone());
                child.dirty = true;
                return true;
            }
            if child.view.navigate_named_frame(name, url, options) {
                child.dirty = true;
                return true;
            }
        }
        false
    }

    /// Consume a link requesting a new top-level browsing surface. The host chooses a tab/window.
    pub fn take_auxiliary_navigation(&mut self) -> Option<String> {
        self.auxiliary_navigations
            .pop_front()
            .map(|request| request.url)
    }

    /// Includes form method/body; hosts should use this instead of the URL-only convenience API.
    pub fn take_auxiliary_request(&mut self) -> Option<(String, PageLoadOptions)> {
        let request = self.auxiliary_navigations.pop_front()?;
        let mut options = self.options.clone();
        options.embedding_ancestors.clear();
        options.request_method = "GET".into();
        options.request_body = None;
        options.request_content_type = None;
        if let Some(form) = request.options {
            options.request_method = form.request_method;
            options.request_body = form.request_body;
            options.request_content_type = form.request_content_type;
        }
        Some((request.url, options))
    }

    pub(super) fn set_embedded_media_playback(&mut self, playing: bool) {
        for child in self.embedded_views.values_mut() {
            if let Some(frame) = child.view.stream_frame.as_mut() {
                if playing {
                    frame.resume_media_playback();
                } else {
                    frame.stop_media_playback();
                }
            }
            child.view.set_embedded_media_playback(playing);
        }
    }

    pub(super) fn embedded_memory_bytes(&self) -> usize {
        self.embedded_views.values().fold(0usize, |total, child| {
            let mut stats = super::BrowserMemoryStats::default();
            child.view.add_document_memory_stats(&mut stats);
            total
                .saturating_add(stats.dom_estimated_bytes)
                .saturating_add(stats.layout_estimated_bytes)
                .saturating_add(stats.style_estimated_bytes)
                .saturating_add(stats.line_cache_estimated_bytes)
                .saturating_add(stats.stylesheet_estimated_bytes)
                .saturating_add(stats.decoded_dom_image_bytes)
                .saturating_add(child.view.history_cache_bytes)
                .saturating_add(child.view.viewport_pixmap.as_ref()
                    .map_or(0, |surface| surface.data().len()))
                .saturating_add(child.view.renderer.cached_surface_bytes())
                .saturating_add(child.view.embedded_memory_bytes())
        })
    }

    pub(super) fn embedded_history_urls(&self, entry_id: u64) -> Vec<(u32, String)> {
        self.embedded_views
            .iter()
            .map(|(&id, child)| {
                let previous = child
                    .view
                    .document_navigation_pending
                    .then(|| {
                        child
                            .view
                            .same_document_history
                            .iter()
                            .find(|entry| entry.id == entry_id)
                            .or_else(|| {
                                child
                                    .view
                                    .history_cache
                                    .iter()
                                    .flat_map(|page| &page.entries)
                                    .find(|entry| entry.id == entry_id)
                            })
                            .map(|entry| entry.url.clone())
                    })
                    .flatten();
                (id, previous.unwrap_or_else(|| child.view.url.clone()))
            })
            .collect()
    }

    pub(super) fn restore_embedded_history(&mut self, entries: &[(u32, String)], entry_id: u64) {
        for (id, url) in entries {
            if let Some(child) = self.embedded_views.get_mut(id) {
                child.view.navigate_history(url.clone(), entry_id, true);
                child.dirty = true;
            }
        }
    }

    pub(super) fn effective_origin_url(&self) -> &str {
        if self.embedded_sandbox.opaque_origin {
            "null"
        } else if self.has_inherited_origin() {
            self.inherited_origin_url.as_deref().unwrap_or(&self.url)
        } else {
            &self.url
        }
    }

    /// The effective response origin of the current rendered document.
    fn embedded_svg_filter_origin(&self) -> Option<String> {
        if self.embedded_sandbox.opaque_origin || (self.loading && !self.stream_paint_ready)
            || self.active_doc().is_none()
        {
            return None;
        }
        let origin = reqwest::Url::parse(self.effective_origin_url()).ok()?.origin().ascii_serialization();
        (origin != "null").then_some(origin)
    }

    fn has_inherited_origin(&self) -> bool {
        reqwest::Url::parse(&self.url)
            .is_ok_and(|url| url.scheme() == "about" && matches!(url.path(), "blank" | "srcdoc"))
    }

    fn install_embedded_markup(&mut self, html: &str, base: &str, url: &str) {
        self.embedded_views.clear();
        self.load_id = self.load_id.wrapping_add(1);
        self.stream_frame = None;
        self.feed_streaming_chunk(base, html);
        let frame = self.stream_frame.as_mut().unwrap();
        frame.doc.navigation_url = Some(url.into());
        frame.finish_loading();
        self.url = url.into();
        self.loading = false;
        self.stream_paint_ready = true;
        self.stream_needs_layout = true;
        if !self.embedded_visual_deferred {
            self.ensure_streamed_layout_current();
        }
    }

    pub(super) fn paint_embedded_surfaces(&mut self, scale: f32) {
        let sizes = self
            .active_doc()
            .map(|doc| {
                self.embedded_views
                    .keys()
                    .filter_map(|&id| {
                        let node = doc.get_box_by_id(id)?;
                        let (width, height, zoom) = frame_viewport(node);
                        Some((
                            id,
                            (width, height, zoom),
                            embedded_visual_at(&doc, node, self.width, self.height),
                            node.style.text.color_scheme.clone(),
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (id, (width, height, zoom), visible, embedder_scheme) in sizes {
            let child = self.embedded_views.get_mut(&id).unwrap();
            if child.zoom != zoom { child.zoom = zoom; child.dirty = true; }
            child.dirty |= child.view.renderer.set_canvas_background(
                embedded_canvas_background(&embedder_scheme, &child.view));
            child.visible = visible && !self.embedded_visual_deferred;
            child.dirty |= child.view.set_embedded_visual_visibility(child.visible);
            if child.view.viewport_size() != (width, height) {
                child.view.resize_embedded_view(width, height);
                child.dirty = true;
            }
        }
        let mut updates = Vec::new();
        let parent_scale = scale;
        for (&id, child) in &mut self.embedded_views {
            // A failed object shows its fallback, not the error page.
            if !child.visible || child.object_failed {
                continue;
            }
            let scale = child.paint_scale(parent_scale);
            let candidate = child.view.completed_viewport_stamp(scale).and_then(|stamp|
                child.view.completed_viewport_current(stamp, super::CompletedViewportSource::Direct));
            if let Some(published) = child.published_paint {
                if child.view.completed_viewport_paint != Some(published)
                    || candidate != Some(published) {
                    // A previously authenticated raster lost its input proof.
                    // Refresh through the canonical child paint, never attach
                    // current fonts/state to the old published pixels.
                    child.dirty = true;
                }
            } else if candidate.is_some() {
                // Ack/blur may remove the blocker after an uncertified paint.
                // Eligibility requests a fresh canonical publication; it is
                // never itself attached to the old bitmap. Focused/pending
                // children remain ineligible and cannot form a repaint loop.
                child.dirty = true;
            }
            if !child.dirty && child.scale == scale {
                continue;
            }
            let width = (child.view.width * scale).ceil().max(1.0) as u32;
            let height = (child.view.height * scale).ceil().max(1.0) as u32;
            if u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
                continue;
            }
            let pixels = width as usize * height as usize;
            let previous = child.pixels;
            if pixels > previous
                && child
                    .pixel_budget
                    .fetch_update(
                        std::sync::atomic::Ordering::Relaxed,
                        std::sync::atomic::Ordering::Relaxed,
                        |count| {
                            count
                                .checked_add(pixels - previous)
                                .filter(|&next| next <= 32 * 1024 * 1024)
                        },
                    )
                    .is_err()
            {
                continue;
            }
            let Some(mut surface) = Pixmap::new(width, height) else {
                if pixels > previous {
                    child
                        .pixel_budget
                        .fetch_sub(pixels - previous, std::sync::atomic::Ordering::Relaxed);
                }
                continue;
            };
            if pixels < previous {
                child
                    .pixel_budget
                    .fetch_sub(previous - pixels, std::sync::atomic::Ordering::Relaxed);
            }
            child.pixels = pixels;
            child.view.paint_into(&mut surface, 0, 0, scale);
            let pixels = Arc::new(surface.take());
            child.published_paint = child.view.completed_viewport_paint.filter(|proof|
                proof.source == super::CompletedViewportSource::Direct);
            child.published_pixels = Arc::downgrade(&pixels);
            updates.push((id, pixels, width, height, child.view.embedded_svg_filter_origin()));
            child.dirty = false;
            child.scale = scale;
        }
        if !updates.is_empty() {
            let parent_origin = self.embedded_svg_filter_origin();
            if let Some(mut doc) = self.active_doc_mut() {
                for (id, pixels, width, height, origin) in updates {
                    if let Some(node) = doc.get_box_by_id_mut(id) {
                        let allows_svg_reference = parent_origin.as_ref().zip(origin.as_ref())
                            .is_some_and(|(parent, child)| parent == child);
                        node.publish_embedded_bitmap(pixels, width, height, allows_svg_reference);
                    }
                }
            }
            self.renderer.invalidate_paint_only_display_list();
        }
    }

    pub(super) fn embedded_at(&self, x: f32, y: f32) -> Option<(u32, f32, f32)> {
        if self.embedded_views.is_empty() {
            return None;
        }
        let id = {
            let doc = self.active_doc()?;
            doc.viewport_pointer_hit(x, y)?
        };
        self.embedded_at_target(x, y, id)
    }

    pub(super) fn embedded_at_target(&self, x: f32, y: f32, id: u32) -> Option<(u32, f32, f32)> {
        let doc = self.active_doc()?;
        self.embedded_at_target_in_document(&doc, x, y, id)
    }

    pub(super) fn embedded_at_target_in_document(&self, doc: &Document, x: f32, y: f32,
        id: u32) -> Option<(u32, f32, f32)> {
        let child = self.embedded_views.get(&id)?;
        let (x, y) = doc.embedded_frame_content_point(id, (x, y))?;
        Some((id, x.min(child.view.width), y.min(child.view.height)))
    }

    /// Access a same-origin child DOM; sandbox without allow-same-origin has an opaque origin.
    pub fn embedded_document(&self, id: u32) -> Option<crate::browser::DocumentRead<'_>> {
        let child = self.embedded_views.get(&id)?;
        if self.embedded_sandbox.opaque_origin || child.view.embedded_sandbox.opaque_origin {
            return None;
        }
        let parent = reqwest::Url::parse(self.effective_origin_url()).ok()?;
        let nested = reqwest::Url::parse(child.view.effective_origin_url()).ok()?;
        if parent.origin() != nested.origin() {
            return None;
        }
        child.view.document()
    }
}

impl Document {
    pub(crate) fn embedded_frame_content_point(&self, id: u32, (x, y): (f32, f32)) -> Option<(f32, f32)> {
        let node = self.get_box_by_id(id)?;
        let border = self.get_bounding_client_rect(id)?;
        let content = node.layout.content_rect;
        let rect = Rect::new(
            border.x + content.x - node.layout.border_rect.x,
            border.y + content.y - node.layout.border_rect.y,
            content.w,
            content.h,
        );
        let (_, _, zoom) = frame_viewport(node);
        rect.contains(x, y).then_some(((x - rect.x) / zoom, (y - rect.y) / zoom))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hover_priority_iframe(open_stream: bool) -> (BrowserView, u32, [(f32, f32); 2], Pixmap) {
        let mut view = parent(
            "<style>body{margin:0}iframe{border:0;width:120px;height:80px}</style>\
            <iframe id=child srcdoc='<style>body{margin:0}div{width:100px;height:30px;background:white}\
            #one:hover{background:red}#two:hover{background:blue}</style>\
            <div id=one></div><div id=two></div>'></iframe>",
        );
        let mut pixels = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("child").unwrap();
        let origin = doc.get_node(id).unwrap().layout.content_rect;
        drop(doc);
        if open_stream {
            let embedded = view.embedded_views.get_mut(&id).unwrap();
            let Source::Inline(prefix) = embedded.source.as_deref().unwrap() else {
                panic!("expected srcdoc fixture");
            };
            let prefix = prefix.clone();
            let child = &mut embedded.view;
            let base = child.document().unwrap().base_url.clone();
            // srcdoc installation finishes at EOF. Start a fresh local stream
            // with the same prefix, retaining its parser and node-ID mapping
            // until the queued continuation is delivered.
            child.stream_frame = None;
            child.feed_streaming_chunk(&base, &prefix);
            child.stream_frame.as_mut().unwrap().doc.navigation_url = Some(child.url.clone());
            child.loading = true;
            child.renderer.invalidate_display_list();
            assert!(child.update_streamed_frame_before_paint());
            embedded.dirty = true;
            view.paint_into(&mut pixels, 0, 0, 1.0);
        }
        let child = &view.embedded_views[&id].view;
        assert!(child.stream_layout_committed);
        let points = ["one", "two"].map(|name| {
            let doc = child.document().unwrap();
            let rect = doc.get_bounding_client_rect(doc.get_element_by_id(name).unwrap()).unwrap();
            (origin.x + rect.x + 4.0, origin.y + rect.y + 4.0)
        });
        for &(x, y) in &points {
            assert_eq!(view.embedded_at(x, y).unwrap().0, id);
        }
        assert!(view.visible_input_presentation.is_none());
        assert!(child.visible_input_presentation.is_none());
        (view, id, points, pixels)
    }

    #[test]
    fn cursor_lookup_reuses_one_parent_sample_for_iframe_routing() {
        let (mut view, id, points, _) = hover_priority_iframe(false);
        for scroll_y in [0.0, 10.0, 0.0] {
            view.document_mut().unwrap().scroll_y = scroll_y;
            for &(x, y) in &points {
                let y = y - scroll_y;
                if y < 0.0 { continue; }
                let route = view.embedded_at(x, y).unwrap();
                let expected = view.embedded_views[&id].view.cursor_at(route.1, route.2);
                let before = crate::dom::top_layer::pointer_hit_samples();
                assert_eq!(view.cursor_at(x, y), expected);
                assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 2,
                    "one parent hit and one child hit at scroll={scroll_y}");
            }
        }
        for (x, y) in [(250.0, 150.0), (-1.0, 100.0), (f32::NAN, 100.0)] {
            let expected = {
                let doc = view.document().unwrap();
                doc.pointer_hit((x + doc.scroll_x, y + doc.scroll_y), 0)
                    .and_then(|target| doc.get_box_by_id(target))
                    .map(|node| node.style.text.cursor).unwrap_or(CSSCursor::Auto)
            };
            let before = crate::dom::top_layer::pointer_hit_samples();
            assert_eq!(view.cursor_at(x, y), expected);
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
        }
    }

    #[test]
    fn embedded_at_shared_document_releases_sample_lock_and_hits_once() {
        let (view, id, points, _) = hover_priority_iframe(false);
        assert!(view.stream_frame.is_none() && view.doc.is_some());
        let expected = {
            let child = view.embedded_views[&id].view.document().unwrap();
            let target = child.get_element_by_id("one").unwrap();
            let rect = child.get_bounding_client_rect(target).unwrap();
            (id, rect.x + 4.0, rect.y + 4.0)
        };
        let (x, y) = points[0];
        for _ in 0..2 {
            let before = crate::dom::top_layer::pointer_hit_samples();
            assert_eq!(view.embedded_at(x, y), Some(expected));
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
            // A supplied target requires geometry mapping, not another hit.
            assert_eq!(view.embedded_at_target(x, y, id), Some(expected));
            assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
        }
        let before = crate::dom::top_layer::pointer_hit_samples();
        assert!(view.embedded_at(250.0, 150.0).is_none());
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 1);
    }

    /// A wheel transaction over an iframe routes every event into the child
    /// from its latched target, without hit testing the parent again.
    #[test]
    fn wheel_transaction_over_iframe_routes_without_rehitting() {
        let mut view = parent(
            "<style>body{margin:0}iframe{border:0;width:120px;height:80px}</style>\
            <iframe id=child srcdoc='<style>body{margin:0}</style><div style=height:600px></div>'></iframe>\
            <div style='height:2000px'></div>",
        );
        let mut pixels = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        view.handle_mouse_move(20.0, 20.0);
        let child_scroll = |view: &BrowserView| view.embedded_views[&id].view.scroll_y();
        assert!(view.handle_wheel(0.0, 40.0));
        assert!(child_scroll(&view) > 0.0);
        let scrolled = child_scroll(&view);
        let before = crate::dom::top_layer::pointer_hit_samples();
        assert!(view.handle_wheel(0.0, 40.0));
        assert_eq!(crate::dom::top_layer::pointer_hit_samples() - before, 0);
        assert!(child_scroll(&view) > scrolled);
        assert_eq!(view.scroll_y(), 0.0);
    }

    #[test]
    fn embedded_hover_priority_propagates_and_keeps_motion_deadline_bounded() {
        let (mut view, id, points, mut pixels) = hover_priority_iframe(false);
        assert!(view.handle_mouse_move(points[0].0, points[0].1));
        let deadline = Instant::now() + Duration::from_secs(60);
        view.visible_input_presentation.as_mut().unwrap().deadline = deadline;
        view.embedded_views.get_mut(&id).unwrap().view.visible_input_presentation
            .as_mut().unwrap().deadline = deadline;
        let first_parent = view.visible_input_presentation.unwrap().serial;
        let first_child = view.embedded_views[&id].view.visible_input_presentation.unwrap().serial;
        assert!(view.handle_mouse_move(points[1].0, points[1].1));
        assert_ne!(view.visible_input_presentation.unwrap().serial, first_parent);
        assert_ne!(view.embedded_views[&id].view.visible_input_presentation.unwrap().serial, first_child);
        assert_eq!(view.visible_input_presentation.unwrap().deadline, deadline);
        assert_eq!(view.embedded_views[&id].view.visible_input_presentation.unwrap().deadline, deadline);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let offset = (points[1].1 as usize * pixels.width() as usize + points[1].0 as usize) * 4;
        assert_eq!(&pixels.data()[offset..offset + 4], &[0, 0, 255, 255]);
        let parent_serial = view.visible_input_presentation.unwrap().serial;
        let child_serial = view.embedded_views[&id].view.visible_input_presentation.unwrap().serial;
        assert!(!view.handle_mouse_move(points[1].0 + 1.0, points[1].1));
        assert_eq!(view.visible_input_presentation.unwrap().serial, parent_serial);
        assert_eq!(view.embedded_views[&id].view.visible_input_presentation.unwrap().serial, child_serial);
        assert!(!view.interaction_layout_pending);
        assert!(!view.embedded_views[&id].view.interaction_layout_pending);

        // Leaving the child onto otherwise inert parent content is still a
        // presentation change, even without parent hover rules.
        assert!(view.handle_mouse_move(250.0, 150.0));
        assert!(view.hovered_embedded.is_none());
        assert_eq!(view.embedded_views[&id].view.document().unwrap().hovered_box, 0);
        assert_ne!(view.visible_input_presentation.unwrap().serial, parent_serial);
        assert_eq!(view.visible_input_presentation.unwrap().deadline, deadline);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert!(view.handle_mouse_move(points[0].0, points[0].1));
        assert_eq!(view.hovered_embedded, Some(id));
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let serial = view.visible_input_presentation.unwrap().serial;
        assert!(view.handle_mouse_leave());
        assert!(view.hovered_embedded.is_none());
        assert_eq!(view.embedded_views[&id].view.document().unwrap().hovered_box, 0);
        assert_ne!(view.visible_input_presentation.unwrap().serial, serial);
        assert_eq!(view.visible_input_presentation.unwrap().deadline, deadline);
        assert_eq!(view.embedded_views[&id].view.visible_input_presentation.unwrap().deadline, deadline);
    }

    #[test]
    fn embedded_hover_priority_defers_html_then_allows_acknowledged_or_expired_delivery() {
        for expire in [false, true] {
            let (mut view, id, points, mut pixels) = hover_priority_iframe(true);
            assert!(view.handle_mouse_move(points[0].0, points[0].1));
            let deadline = Instant::now() + Duration::from_secs(60);
            view.visible_input_presentation.as_mut().unwrap().deadline = deadline;
            let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
            child.visible_input_presentation.as_mut().unwrap().deadline = deadline;
            let before = child.streamed_html_len;
            child.tx.send(BrowserViewLoadResult::HtmlChunk {
                load_id: child.load_id, url: child.url.clone(),
                html: "<div id=late></div>".into(),
            }).unwrap();
            let budget = || IdlePollBudget {
                deadline: Instant::now() + Duration::from_secs(60),
                work_started: std::cell::Cell::new(false),
            };
            view.update_embedded_views_with_budget(&budget());
            assert_eq!(view.embedded_views[&id].view.streamed_html_len, before);
            assert!(view.embedded_views[&id].view.document().unwrap().get_element_by_id("late").is_none());
            view.paint_into(&mut pixels, 0, 0, 1.0);
            let offset = (points[0].1 as usize * pixels.width() as usize + points[0].0 as usize) * 4;
            assert_eq!(&pixels.data()[offset..offset + 4], &[255, 0, 0, 255]);
            let parent_token = view.visible_input_presentation_token().expect("parent hover painted");
            assert!(view.embedded_views[&id].view.visible_input_presentation_token().is_some());
            if expire {
                let expired = Instant::now() - Duration::from_secs(1);
                view.visible_input_presentation.as_mut().unwrap().deadline = expired;
                view.embedded_views.get_mut(&id).unwrap().view.visible_input_presentation
                    .as_mut().unwrap().deadline = expired;
                for point in [points[1], points[0], points[1]] {
                    assert!(view.handle_mouse_move(point.0, point.1));
                    assert_eq!(view.visible_input_presentation.unwrap().deadline, expired);
                    assert_eq!(view.embedded_views[&id].view.visible_input_presentation.unwrap().deadline, expired);
                }
            } else {
                assert!(view.acknowledge_visible_input_presentation(parent_token));
                assert!(view.embedded_views[&id].view.visible_input_presentation.is_none());
                assert!(view.handle_mouse_move(points[1].0, points[1].1));
                assert!(!view.visible_input_priority_at(Instant::now()));
                assert!(!view.embedded_views[&id].view.visible_input_priority_at(Instant::now()));
            }
            view.update_embedded_views_with_budget(&budget());
            let child = &view.embedded_views[&id].view;
            assert!(child.streamed_html_len > before, "background delivery after expire={expire}");
            assert!(child.document().unwrap().get_element_by_id("late").is_some());
        }
    }

    fn settled_pair() -> (BrowserView, u32, u32) {
        let mut view = parent("<iframe id=first srcdoc='First'></iframe><iframe id=second srcdoc='Second'></iframe>");
        for _ in 0..8 {
            if !view.embedded_work_deferred { break; }
            view.update_embedded_views();
        }
        let doc = view.document().unwrap();
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        drop(doc);
        assert_eq!(view.embedded_views.len(), 2);
        (view, first, second)
    }

    #[test]
    fn nested_poll_budget_defers_without_losing_children_or_html() {
        let (mut view, first, second) = settled_pair();
        let child = &mut view.embedded_views.get_mut(&first).unwrap().view;
        let (tx, rx) = mpsc::channel::<ParsedPageLoadEvent>();
        child.adopt_prepared_navigation(PreparedBrowserNavigation {
            url: "about:budget".into(), options: child.options.clone(), rx: rx.into(),
            profile_started: None,
        }, None);
        let before = child.streamed_html_len;
        tx.send(PageLoadEvent::Chunk {
            url: "about:budget".into(), html: "<body><p id=late>Later</p>".into(),
        }.into()).unwrap();
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true),
        };
        view.update_embedded_views_with_budget(&expired);
        assert!(view.embedded_work_deferred);
        assert!(view.stream_idle_state().0);
        assert!(view.embedded_views.contains_key(&second));
        assert_eq!(view.embedded_views[&first].view.streamed_html_len, before);
        view.update_embedded_views();
        assert!(view.embedded_views[&first].view.streamed_html_len > before);
        assert!(view.embedded_views[&first].view.document().unwrap().get_element_by_id("late").is_some());
    }

    #[test]
    fn nested_poll_budget_makes_progress_when_discovery_exhausts_deadline() {
        let (mut view, first, second) = settled_pair();
        for id in [first, second] {
            view.embedded_views.get_mut(&id).unwrap().view.stream_frame.as_mut().unwrap().mark_style_dirty();
        }
        view.embedded_poll_cursor = 0;
        let generation = view.embedded_views[&first].view.document().unwrap().layout_generation;
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(false),
        };
        view.update_embedded_views_with_budget(&expired);
        assert!(view.embedded_views[&first].view.document().unwrap().layout_generation > generation);
        assert!(!view.embedded_views[&first].view.document().unwrap().style_dirty);
        assert!(view.embedded_views[&second].view.document().unwrap().style_dirty);
        assert!(view.embedded_work_deferred);
        assert_eq!(view.embedded_poll_cursor, 1);
    }

    #[test]
    fn nested_poll_budget_is_shared_and_rotates_after_slow_child() {
        struct LayoutProbe(Arc<std::sync::atomic::AtomicBool>, bool);
        impl crate::frame::EngineCallbacks for LayoutProbe {
            fn on_layout_complete(&mut self, _: f32) {
                self.0.store(true, std::sync::atomic::Ordering::Relaxed);
                if self.1 { std::thread::sleep(Duration::from_millis(20)); }
            }
        }
        let (mut view, first, second) = settled_pair();
        let first_ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second_ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        for (id, ran, slow) in [(first, first_ran.clone(), true), (second, second_ran.clone(), false)] {
            let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
            let frame = child.stream_frame.as_mut().unwrap();
            frame.set_callbacks(LayoutProbe(ran, slow));
            frame.mark_style_dirty();
        }
        view.embedded_poll_cursor = 0;
        view.update_embedded_views();
        assert!(first_ran.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!second_ran.load(std::sync::atomic::Ordering::Relaxed));
        assert!(view.embedded_work_deferred);
        assert_eq!(view.embedded_poll_cursor, 1);
        view.update_embedded_views();
        assert!(second_ran.load(std::sync::atomic::Ordering::Relaxed));
    }

    fn parent(html: &str) -> BrowserView {
        let mut doc = crate::parse_html(html);
        doc.base_url = "https://example.test/index.html".into();
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.poll();
        view
    }

    fn hidden_background_parent(enabled: bool) -> (BrowserView, u32, Arc<std::sync::atomic::AtomicUsize>) {
        let mut doc = crate::parse_html("<iframe id=child style='visibility:hidden;width:100px;height:80px;border:0' srcdoc='<style>body{margin:0}#box{width:73px;height:21px;background:red}</style><div id=box></div>'></iframe>");
        doc.base_url = "https://example.test/index.html".into();
        let id = doc.get_element_by_id("child").unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = loads.clone();
        doc.add_event_listener(id, "load", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.set_background_geometry_preparation(enabled);
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        (view, id, loads)
    }

    #[test]
    fn hidden_background_preparation_preserves_load_order_and_visible_pixels() {
        for enabled in [false, true] {
            let (mut view, id, loads) = hidden_background_parent(enabled);
            view.update_embedded_views();
            let child = &view.embedded_views[&id].view;
            assert_eq!(child.background_geometry_preparation, enabled);
            if enabled {
                assert!(child.geometry_preparation_pending());
                assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
                assert!(child.stream_idle_state().0);
                assert!(!child.stream_idle_state().1);
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while view.embedded_views[&id].load_event_pending {
                assert!(Instant::now() < deadline, "hidden finalization timed out");
                view.update_embedded_views();
                let child = &view.embedded_views[&id].view;
                if enabled {
                    assert_eq!(child.stream_frame.as_ref().unwrap().engine.layout_call_count(), 0,
                        "eligible hidden geometry must not run on owner");
                }
                if child.geometry_preparation_pending() {
                    assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
            let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
            assert!(!child.geometry_preparation_pending());
            let doc = child.document().unwrap();
            let box_id = doc.get_element_by_id("box").unwrap();
            assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.w, 73.0);
            assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.h, 21.0);
            drop(doc);
            child.set_embedded_visual_visibility(true);
            let deadline = Instant::now() + Duration::from_secs(3);
            while child.embedded_finalization_pending() {
                assert!(Instant::now() < deadline, "visible entry finalization timed out");
                child.update_streamed_frame_before_paint();
                std::thread::sleep(Duration::from_millis(1));
            }
            let mut actual = Pixmap::new(100, 80).unwrap();
            child.paint_into(&mut actual, 0, 0, 1.0);
            let mut cold = BrowserView::new(100.0, 80.0, Default::default());
            cold.renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
            cold.install_embedded_markup("<style>body{margin:0}#box{width:73px;height:21px;background:red}</style><div id=box></div>",
                "https://example.test/index.html", "about:srcdoc");
            let mut expected = Pixmap::new(100, 80).unwrap();
            cold.paint_into(&mut expected, 0, 0, 1.0);
            if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
                .position(|(actual, expected)| actual != expected) {
                let offset = index * 4;
                panic!("visible entry enabled={enabled} first pixel ({},{}): {:?} != {:?}",
                    index % 100, index / 100,
                    &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
            }
            for _ in 0..3 { view.update_embedded_views(); }
            assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn hidden_background_preparation_source_replacement_cancels_old_finalization() {
        let (mut view, id, loads) = hidden_background_parent(true);
        view.update_embedded_views();
        assert!(view.embedded_views[&id].view.geometry_preparation_pending());
        let previous_load = view.embedded_views[&id].view.load_id;
        view.document_mut().unwrap().set_attribute(id, "srcdoc",
            "<style>body{margin:0}#box{width:91px;height:29px;background:blue}</style><div id=box></div>");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "replacement finalization timed out");
            view.update_embedded_views();
            let child = &view.embedded_views[&id];
            if child.view.load_id != previous_load && !child.load_event_pending { break; }
            assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
            std::thread::sleep(Duration::from_millis(1));
        }
        let child = &view.embedded_views[&id].view;
        assert!(!child.geometry_preparation_pending());
        let doc = child.document().unwrap();
        let box_id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.w, 91.0);
        assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.h, 29.0);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn hidden_background_preparation_finalization_uses_canonical_resource_owner() {
        let (mut view, id, loads) = hidden_background_parent(true);
        view.update_embedded_views();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        assert!(child.geometry_preparation_pending());
        assert!(child.hidden_finalization_uses_frame_resources(true));
        assert!(!child.hidden_finalization_uses_frame_resources(false));
        child.loading = true;
        assert!(!child.hidden_finalization_uses_frame_resources(true));
        child.loading = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while view.embedded_views[&id].load_event_pending {
            assert!(Instant::now() < deadline, "canonical resource finalization timed out");
            view.update_embedded_views();
            let child = &view.embedded_views[&id].view;
            if child.geometry_preparation_pending() {
                assert!(child.hidden_finalization_uses_frame_resources(true));
                assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
            }
            assert_eq!(child.stream_frame.as_ref().unwrap().engine.layout_call_count(), 0);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!view.embedded_views[&id].view.hidden_finalization_uses_frame_resources(false));
    }

    fn hidden_stylesheet_readiness_fixture() -> (BrowserView, u32, Arc<std::sync::atomic::AtomicUsize>, Arc<crate::css::publication::StylesheetPublication>) {
        let (mut view, id, loads) = hidden_background_parent(false);
        view.update_embedded_views();
        loads.store(0, std::sync::atomic::Ordering::Relaxed);
        let child = view.embedded_views.get_mut(&id).unwrap();
        let mut doc = crate::parse_html("<div id=box>Ready</div>");
        doc.base_url = "https://hidden-stylesheet.test/".into();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "main.css".into(), media: String::new(),
        });
        let mut frame = crate::frame::EngineFrame::new(doc, 100.0, 80.0);
        let publication = frame.stylesheet_publication_for_test();
        publication.begin(0, "https://hidden-stylesheet.test/main.css");
        child.view.stream_frame = Some(frame);
        child.view.loading = false;
        child.view.stream_needs_layout = true;
        child.view.stream_layout_committed = false;
        child.load_event_pending = true;
        (view, id, loads, publication)
    }

    #[test]
    fn hidden_stylesheet_readiness_completed_publication_closes_without_clearing_weak() {
        let (mut view, id, _loads, publication) = hidden_stylesheet_readiness_fixture();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#box{width:73px;height:21px;color:red}");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            0, "https://hidden-stylesheet.test/main.css".into(), sheet, String::new()));
        publication.complete(0, "https://hidden-stylesheet.test/main.css");
        let expired = Arc::downgrade(&publication);
        drop(publication);
        assert!(expired.upgrade().is_some(), "Frame still owns the completed publisher until draining");
        let now = Instant::now();
        let budget = IdlePollBudget::new();
        assert!(child.poll_deferred_embedded_resources_at(&budget, now));
        assert!(budget.work_started.get());
        let frame = child.stream_frame.as_ref().unwrap();
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&0));
        assert!(frame.doc.pending_stylesheets.is_none(), "canonical cleanup must observe receiver disconnection");
        let weak = frame.doc.stylesheet_publication.as_ref().expect("production retains publication metadata");
        assert!(std::sync::Weak::ptr_eq(weak, &expired));
        assert_eq!(weak.strong_count(), 0, "canonical cleanup retired the last publisher");
        assert!(weak.upgrade().is_none());
        let drains = frame.stylesheet_poll_drain_count();
        assert_eq!(drains, 2, "one ready drain plus the canonical disconnect drain");
        let media_time = child.last_stream_frame_update;
        for turn in 0..129 {
            let budget = IdlePollBudget::new();
            assert!(!child.poll_deferred_embedded_resources_at(
                &budget, now + Duration::from_millis(turn * 20)));
            assert!(!budget.work_started.get());
        }
        let frame = child.stream_frame.as_ref().unwrap();
        assert_eq!(frame.stylesheet_poll_drain_count() - drains, 0);
        assert!(std::sync::Weak::ptr_eq(frame.doc.stylesheet_publication.as_ref().unwrap(), &expired));
        assert_eq!(child.last_stream_frame_update, media_time);
    }

    #[test]
    fn hidden_stylesheet_readiness_static_closed_css_has_zero_drains() {
        let (mut view, id, _loads) = hidden_background_parent(false);
        view.update_embedded_views();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        child.stream_frame = Some(crate::frame::EngineFrame::new(
            crate::parse_html("<div>Static</div>"), 100.0, 80.0));
        let now = Instant::now();
        let media_time = now - Duration::from_secs(1);
        child.last_stream_frame_update = Some(media_time);
        for turn in 0..129 {
            let budget = IdlePollBudget::new();
            assert!(!child.poll_deferred_embedded_resources_at(
                &budget, now + Duration::from_millis(turn * 20)));
            assert!(!budget.work_started.get());
        }
        let frame = child.stream_frame.as_ref().unwrap();
        assert_eq!(frame.stylesheet_poll_drain_count(), 0);
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(child.last_stream_frame_update, Some(media_time));
    }

    #[test]
    fn hidden_stylesheet_readiness_empty_checks_share_gate_without_media_or_work_progress() {
        let (mut view, id, loads, _publication) = hidden_stylesheet_readiness_fixture();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        let now = Instant::now();
        let media_time = now - Duration::from_secs(1);
        child.last_stream_frame_update = Some(media_time);
        for _ in 0..129 {
            let budget = IdlePollBudget::new();
            assert!(!child.poll_deferred_embedded_resources_at(&budget, now));
            assert!(!budget.work_started.get());
        }
        let frame = child.stream_frame.as_ref().unwrap();
        assert_eq!(frame.stylesheet_poll_drain_count(), 1);
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(child.last_stream_frame_update, Some(media_time));
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(!child.poll_deferred_embedded_resources_at(
            &IdlePollBudget::new(), now + crate::scheduling::ANIMATION_FRAME_INTERVAL));
        assert_eq!(child.stream_frame.as_ref().unwrap().stylesheet_poll_drain_count(), 2);
    }

    #[test]
    fn hidden_stylesheet_readiness_ready_delivery_load_and_visibility_have_no_future_wait() {
        let (mut view, id, loads, publication) = hidden_stylesheet_readiness_fixture();
        let now = Instant::now();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        assert!(!child.poll_deferred_embedded_resources_at(&IdlePollBudget::new(), now));
        assert!(child.embedded_finalization_pending());
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("body{margin:0}#box{width:73px;height:21px;color:red}");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            0, "https://hidden-stylesheet.test/main.css".into(), sheet, String::new()));
        publication.complete(0, "https://hidden-stylesheet.test/main.css");
        let budget = IdlePollBudget::new();
        assert!(child.poll_deferred_embedded_resources_at(&budget, now));
        assert!(budget.work_started.get());
        assert_eq!(child.stream_frame.as_ref().unwrap().stylesheet_poll_drain_count(), 2);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        // Canonical hidden finalization, not a manually published load event.
        view.update_embedded_views();
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        {
            let doc = view.embedded_views[&id].view.document().unwrap();
            let node = doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap();
            assert_eq!(node.layout.content_rect.w, 73.0);
            assert_eq!(node.layout.content_rect.h, 21.0);
            assert_eq!(node.style.text.color, crate::Color::rgb(255, 0, 0));
        }
        view.document_mut().unwrap().set_attribute(id, "style",
            "visibility:visible;width:100px;height:80px;border:0");
        view.layout_active();
        view.update_embedded_views();
        assert!(view.embedded_views[&id].visible);
        assert!(!view.embedded_views[&id].view.embedded_visual_deferred);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        let doc = view.embedded_views[&id].view.document().unwrap();
        assert_eq!(doc.get_node(doc.get_element_by_id("box").unwrap()).unwrap().layout.content_rect.w, 73.0);
    }

    #[test]
    fn hidden_background_preparation_ready_pixels_preserve_parent_publication_and_load() {
        let source = "<style>body{margin:0}img{display:block;width:20px;height:20px}</style><img id=pixels src='memory:queued-pixels' width=20 height=20>";
        let (mut view, id, loads) = hidden_background_parent(true);
        view.options.load_images = false;
        view.document_mut().unwrap().set_attribute(id, "srcdoc", source);
        view.update_embedded_views();
        let completions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = completions.clone();
        view.embedded_views.get_mut(&id).unwrap().view.stream_frame.as_mut().unwrap()
            .set_resource_wake(Some(Arc::new(move || {
                if std::thread::current().name() == Some("webcore-geometry") {
                    observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            })));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !view.embedded_views[&id].view.stream_frame.as_ref().unwrap().geometry_preparation_pending() {
            assert!(Instant::now() < deadline, "child geometry did not stage");
            view.update_embedded_views();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        let pixels = Arc::new(vec![17, 83, 211, 255].repeat(20 * 20));
        let image_id;
        let generation;
        {
            let frame = view.embedded_views.get_mut(&id).unwrap().view.stream_frame.as_mut().unwrap();
            image_id = frame.doc.get_element_by_id("pixels").unwrap();
            generation = frame.doc.layout_generation;
            assert!(frame.doc.get_node(image_id).unwrap().image_data.is_none());
            let (tx, rx) = mpsc::channel();
            frame.doc.pending_images = Some(rx);
            tx.send(crate::types::PendingImageResult::Loaded {
                node_id: image_id, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
                url: "memory:queued-pixels".into(),
                decoded: crate::html::DecodedImage::Raster(pixels.clone(), 20, 20),
            }).unwrap();
        }
        // Both a running job and a completed-but-uncollected job must publish
        // before this ready image result is installed by parent orchestration.
        view.update_embedded_views();
        {
            let child = &view.embedded_views[&id].view;
            let frame = child.stream_frame.as_ref().unwrap();
            assert!(frame.doc.get_node(image_id).unwrap().image_data.is_none());
            assert_eq!(frame.engine.layout_call_count(), 0);
            assert!(frame.doc.layout_generation == generation
                || frame.doc.layout_generation == generation + 1);
            if child.geometry_preparation_pending() {
                assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
            }
        }
        loop {
            assert!(Instant::now() < deadline, "queued image finalization timed out");
            view.update_embedded_views();
            let child = &view.embedded_views[&id];
            let frame = child.view.stream_frame.as_ref().unwrap();
            assert_eq!(frame.engine.layout_call_count(), 0);
            if child.view.geometry_preparation_pending() {
                assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
            }
            if !child.load_event_pending && frame.doc.get_node(image_id).unwrap().image_data.is_some()
                && completions.load(std::sync::atomic::Ordering::SeqCst) != 0 { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(completions.load(std::sync::atomic::Ordering::SeqCst), 1,
            "queued pixels must not replace the original geometry attempt");
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        assert_eq!(child.document().unwrap().layout_generation, generation + 1);
        assert_eq!(child.document().unwrap().get_node(image_id).unwrap().image_data.as_deref(), Some(pixels.as_ref()));
        child.set_embedded_visual_visibility(true);
        let visible_deadline = Instant::now() + Duration::from_secs(3);
        while child.embedded_finalization_pending() {
            assert!(Instant::now() < visible_deadline, "queued pixels visible entry timed out");
            child.update_streamed_frame_before_paint();
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut actual = Pixmap::new(100, 80).unwrap();
        child.paint_into(&mut actual, 0, 0, 1.0);
        let mut options = PageLoadOptions::default();
        options.load_images = false;
        let mut cold = BrowserView::new(100.0, 80.0, options);
        cold.renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
        cold.install_embedded_markup(source, "https://example.test/index.html", "about:srcdoc");
        {
            let frame = cold.stream_frame.as_mut().unwrap();
            let cold_id = frame.doc.get_element_by_id("pixels").unwrap();
            let (tx, rx) = mpsc::channel();
            frame.doc.pending_images = Some(rx);
            tx.send(crate::types::PendingImageResult::Loaded {
                node_id: cold_id, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
                url: "memory:queued-pixels".into(),
                decoded: crate::html::DecodedImage::Raster(pixels, 20, 20),
            }).unwrap();
        }
        cold.update_streamed_frame_before_paint();
        let mut expected = Pixmap::new(100, 80).unwrap();
        cold.paint_into(&mut expected, 0, 0, 1.0);
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(a, b)| a != b) {
            let offset = index * 4;
            panic!("queued pixels first mismatch ({},{}): {:?} != {:?}", index % 100, index / 100,
                &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
        }
        for _ in 0..3 { view.update_embedded_views(); }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn hidden_background_preparation_keeps_unsupported_canonical_fallback() {
        let mut child = BrowserView::new(100.0, 80.0, Default::default());
        child.set_background_geometry_preparation(true);
        child.set_embedded_visual_visibility(false);
        child.install_embedded_markup(
            "<style>#box{width:71px;height:23px}</style><div id=box></div><svg><rect><animate attributeName='x' from='0' to='10' dur='1s'/></rect></svg>",
            "https://example.test/index.html", "about:srcdoc");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut owner_layout = false;
        while child.embedded_finalization_pending() {
            assert!(Instant::now() < deadline, "unsupported finalization timed out");
            child.update_streamed_frame_before_paint();
            owner_layout |= child.stream_frame.as_ref().unwrap().engine.layout_call_count() > 0;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(owner_layout, "unsupported SVG animation must retain canonical layout");
        let doc = child.document().unwrap();
        let id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_node(id).unwrap().layout.content_rect.w, 71.0);
        assert_eq!(doc.get_node(id).unwrap().layout.content_rect.h, 23.0);
    }

    fn empty_discovery_parent(html: &str) -> BrowserView {
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        let base = "https://example.test/index.html";
        view.install_embedded_markup(html, base, base);
        view.update_embedded_views();
        view
    }

    fn settle_leaf_for_poll_bypass(view: &mut BrowserView) {
        // Returning the fixture moves its inline frame/root. Establish discovery
        // at its final address through real idle/paint/poll, never by seeding flags.
        let mut surface = Pixmap::new(320, 200).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            view.drive_headless_idle();
            view.paint_into(&mut surface, 0, 0, 1.0);
            view.poll();
            if view.settled_leaf_poll_can_be_skipped() {
                return;
            }
            assert!(Instant::now() < deadline, "leaf did not settle through idle/paint/poll");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn embedded_settled_leaf_poll_bypass_keeps_visibility_and_source_updates() {
        for visibility in ["hidden", "visible"] {
            let mut view = empty_discovery_parent(&format!(
                "<iframe id=child style='visibility:{visibility};width:100px;height:80px' srcdoc='First'></iframe>"
            ));
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            for _ in 0..4 { view.update_embedded_views(); }
            let load = view.embedded_views[&id].view.load_id;
            EMBEDDED_LEAF_POLL_SKIPS.with(|skips| skips.set(0));
            for _ in 0..4 { view.update_embedded_views(); }
            assert_eq!(EMBEDDED_LEAF_POLL_SKIPS.with(|skips| skips.get()), 4);

            view.document_mut().unwrap().set_attribute(id, "style",
                "visibility:visible;width:100px;height:80px");
            view.layout_active();
            view.update_embedded_views();
            assert!(view.embedded_views[&id].visible);
            assert_eq!(view.embedded_views[&id].view.load_id, load);

            view.document_mut().unwrap().set_attribute(id, "srcdoc", "Second");
            view.update_embedded_views();
            assert!(matches!(view.embedded_views[&id].source.as_deref(),
                Some(Source::Inline(text)) if text == "Second"));
            assert_ne!(view.embedded_views[&id].view.load_id, load);
        }
    }

    #[test]
    fn embedded_settled_leaf_poll_bypass_preserves_queued_delivery() {
        for prepared in [false, true] {
            let mut leaf = empty_discovery_parent("Ready");
            settle_leaf_for_poll_bypass(&mut leaf);
            assert!(leaf.settled_leaf_poll_can_be_skipped());
            if prepared {
                let (tx, rx) = mpsc::channel::<ParsedPageLoadEvent>();
                leaf.prepared_rx = Some((leaf.load_id, rx.into()));
                tx.send(PageLoadEvent::Complete {
                    url: leaf.url.clone(), html: String::new(),
                }.into()).unwrap();
            } else {
                leaf.tx.send(BrowserViewLoadResult::Complete {
                    load_id: leaf.load_id, url: leaf.url.clone(), html: String::new(),
                }).unwrap();
            }
            assert!(!leaf.settled_leaf_poll_can_be_skipped());
            assert!(leaf.deferred_load_result.is_some());
            assert!(leaf.poll());
            assert!(leaf.deferred_load_result.is_none());
            assert!(!leaf.loading);
        }
    }

    #[test]
    fn embedded_settled_leaf_poll_bypass_preserves_load_hash_and_navigation_events() {
        let mut view = empty_discovery_parent(
            "<iframe id=child style='visibility:hidden' srcdoc='<div id=slot>Ready</div>'></iframe>"
        );
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |_, doc| {
            doc.get_box_by_id_mut(id).unwrap().attributes.insert("srcdoc", "Load callback");
        }), Default::default());
        view.embedded_views.get_mut(&id).unwrap().load_event_pending = true;
        EMBEDDED_LEAF_POLL_SKIPS.with(|skips| skips.set(0));
        view.update_embedded_views();
        assert_eq!(EMBEDDED_LEAF_POLL_SKIPS.with(|skips| skips.get()), 1);
        assert!(!view.embedded_views[&id].load_event_pending);
        assert!(view.embedded_discovery.is_none());
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&id].source.as_deref(),
            Some(Source::Inline(text)) if text == "Load callback"));

        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        {
            let mut doc = child.document_mut().unwrap();
            let root = doc.root.node_id;
            doc.add_event_listener(root, "hashchange", Box::new(|_, doc| {
                // Raw callback writes must invalidate an otherwise clean leaf.
                doc.root.attributes.insert("data-hash-fired", "yes");
            }), Default::default());
        }
        child.update_embedded_views();
        assert!(child.settled_leaf_poll_can_be_skipped());
        let target = format!("{}#next", child.url);
        *child.pending_navigate.lock().unwrap() = Some(target.clone());
        view.update_embedded_views();
        assert_eq!(view.embedded_views[&id].view.url, target);
        view.update_embedded_views();
        let child = &view.embedded_views[&id].view;
        assert_eq!(child.document().unwrap().root.attributes.get("data-hash-fired")
            .map(String::as_str), Some("yes"));
    }

    #[test]
    fn embedded_settled_leaf_poll_bypass_refuses_pending_work() {
        for work in ["loading", "backlog", "layout", "hash", "css", "image", "font", "animation", "video"] {
            let mut leaf = empty_discovery_parent("Ready");
            settle_leaf_for_poll_bypass(&mut leaf);
            assert!(leaf.settled_leaf_poll_can_be_skipped());
            match work {
                "loading" => leaf.loading = true,
                "backlog" => leaf.html_parse_backlog = true,
                "layout" => leaf.stream_needs_layout = true,
                "hash" => leaf.pending_hash_events.push(("old".into(), "new".into())),
                "css" => {
                    let (_tx, rx) = mpsc::channel();
                    leaf.stream_frame.as_mut().unwrap().doc.pending_stylesheets = Some(rx);
                }
                "image" => {
                    let (_tx, rx) = mpsc::channel();
                    leaf.stream_frame.as_mut().unwrap().doc.pending_images = Some(rx);
                }
                "font" => leaf.stream_frame.as_mut().unwrap().engine.queue_ready_font_for_test(
                    crate::css::FontFaceDecl { family: "Leaf Test".into(), ..Default::default() },
                    include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
                ),
                "animation" => leaf.stream_frame.as_mut().unwrap().doc.needs_animation_frame = true,
                "video" => leaf.stream_frame.as_ref().unwrap().signal_video_update_for_test(),
                _ => unreachable!(),
            }
            assert!(!leaf.settled_leaf_poll_can_be_skipped(), "{work}");
        }
    }

    #[test]
    fn embedded_settled_leaf_poll_bypass_refuses_raw_shared_and_shadow_changes() {
        let mut leaf = empty_discovery_parent("<div id=slot>Ready</div>");
        settle_leaf_for_poll_bypass(&mut leaf);
        assert!(leaf.settled_leaf_poll_can_be_skipped());
        {
            let mut doc = leaf.document_mut().unwrap();
            let id = doc.get_element_by_id("slot").unwrap();
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.tag = "iframe".into();
            node.attributes.insert("srcdoc", "Raw child");
        }
        assert!(!leaf.settled_leaf_poll_can_be_skipped());
        leaf.poll();
        assert_eq!(leaf.embedded_views.len(), 1);

        let shared = crate::browser::BrowserDocument::new(crate::parse_html("Ready"));
        let mut attached = BrowserView::new(320.0, 200.0, Default::default());
        attached.attach_document(shared.clone());
        attached.update_embedded_views();
        assert!(!attached.settled_leaf_poll_can_be_skipped());

        let mut shadow = empty_discovery_parent(
            "<x-host><template shadowrootmode='open'><iframe srcdoc='Shadow child'></iframe></template></x-host>"
        );
        assert!(!shadow.embedded_views.is_empty());
        assert!(!shadow.settled_leaf_poll_can_be_skipped());
    }

    #[test]
    fn embedded_nonvisual_precheck_skips_rect_queries_without_suppressing_load() {
        for style in ["display:none", "visibility:hidden;width:100px;height:80px",
            "width:0;height:80px", "width:100px;height:0"] {
            EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.set(0));
            let mut view = empty_discovery_parent(&format!(
                "<body style='margin:0'><iframe id=child style='display:block;border:0;{style}' srcdoc='<p id=ready>Ready</p>'></iframe></body>"));
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            for _ in 0..4 { view.update_embedded_views(); }
            view.paint_embedded_surfaces(1.0);
            assert_eq!(EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.get()), 0, "{style}");
            let child = &view.embedded_views[&id];
            assert!(!child.visible, "{style}");
            assert_eq!(child.pixels, 0, "{style}");
            assert!(!child.load_event_pending, "{style}");
            assert!(child.view.document().unwrap().get_element_by_id("ready").is_some(), "{style}");
            assert_eq!(child.view.viewport_size(), (
                view.document().unwrap().get_node(id).unwrap().layout.content_rect.w.max(1.0),
                view.document().unwrap().get_node(id).unwrap().layout.content_rect.h.max(1.0)));
        }
    }

    #[test]
    fn embedded_nonvisual_precheck_keeps_transformed_position_queries_and_show() {
        EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.set(0));
        let mut view = empty_discovery_parent(
            "<body style='margin:0'><iframe id=child style='display:block;border:0;width:100px;height:80px;transform:translateX(500px)' srcdoc='Ready'></iframe></body>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        assert!(EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.get()) > 0);
        assert!(!view.embedded_views[&id].visible);
        let load = view.embedded_views[&id].view.load_id;
        view.document_mut().unwrap().set_attribute(id, "style",
            "display:block;border:0;width:100px;height:80px;transform:translateX(10px)");
        view.layout_active();
        EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.set(0));
        view.update_embedded_views();
        assert_eq!(EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.get()), 1);
        assert!(view.embedded_views[&id].visible);
        assert_eq!(view.embedded_views[&id].view.load_id, load);

        view.document_mut().unwrap().set_attribute(id, "style", "visibility:hidden;width:100px;height:80px");
        view.layout_active();
        EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.set(0));
        view.update_embedded_views();
        assert_eq!(EMBEDDED_VISUAL_RECT_QUERIES.with(|queries| queries.get()), 0);
        assert!(!view.embedded_views[&id].visible);
    }

    #[test]
    fn embedded_membership_cache_reuses_sources_and_rechecks_tracked_mutations() {
        let mut view = empty_discovery_parent(
            "<body id=body><iframe id=child src='about:blank' srcdoc='First'></iframe></body>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        assert!(view.embedded_discovery.is_some());
        let scans = view.embedded_discovery_scans;
        let source = view.embedded_views[&id].source.as_ref().unwrap().clone();
        for _ in 0..16 { view.update_embedded_views(); }
        assert_eq!(view.embedded_discovery_scans, scans);
        assert!(Arc::ptr_eq(&source, view.embedded_views[&id].source.as_ref().unwrap()));
        assert!(matches!(source.as_ref(), Source::Inline(text) if text == "First"));

        view.document_mut().unwrap().set_attribute(id, "srcdoc", "Second");
        assert!(view.embedded_discovery.is_none());
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&id].source.as_deref(),
            Some(Source::Inline(text)) if text == "Second"));
        view.document_mut().unwrap().remove_attribute(id, "srcdoc");
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&id].source.as_deref(),
            Some(Source::Url(url)) if url == "about:blank"));
        let new;
        {
            let mut doc = view.document_mut().unwrap();
            doc.remove_child(id);
            let body = doc.get_element_by_id("body").unwrap();
            new = doc.create_element("iframe");
            doc.set_attribute(new, "srcdoc", "Added");
            doc.append_child(body, new);
        }
        view.update_embedded_views();
        assert!(!view.embedded_views.contains_key(&id));
        assert!(view.embedded_views.contains_key(&new));
    }

    #[test]
    fn embedded_membership_cache_refreshes_visual_geometry_without_discovery() {
        let mut view = empty_discovery_parent(
            "<body style='margin:0'><iframe id=child style='border:0;display:block;width:100px;height:80px' srcdoc='Ready'></iframe></body>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        assert!(view.embedded_discovery.is_some());
        let scans = view.embedded_discovery_scans;
        let load = view.embedded_views[&id].view.load_id;
        // Simulate paint/scroll geometry updates without membership mutation or
        // a new layout generation: cached visual values must never be reused.
        {
            let doc = &mut view.stream_frame.as_mut().unwrap().doc;
            let node = doc.get_box_by_id_mut(id).unwrap();
            Arc::make_mut(&mut node.style).text.visibility = false;
            node.layout.content_rect.w = 120.0;
            node.layout.content_rect.h = 90.0;
        }
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans);
        assert!(!view.embedded_views[&id].visible);
        assert_eq!(view.embedded_views[&id].view.viewport_size(), (120.0, 90.0));
        assert_eq!(view.embedded_views[&id].view.load_id, load);
        {
            let doc = &mut view.stream_frame.as_mut().unwrap().doc;
            let node = doc.get_box_by_id_mut(id).unwrap();
            Arc::make_mut(&mut node.style).text.visibility = true;
        }
        view.update_embedded_views();
        assert!(view.embedded_views[&id].visible);
        view.stream_frame.as_mut().unwrap().doc.scroll_y = 1000.0;
        view.update_embedded_views();
        assert!(!view.embedded_views[&id].visible);
        assert_eq!(view.embedded_discovery_scans, scans);

        view.resize(400.0, 250.0);
        view.update_embedded_views();
        assert!(view.embedded_discovery_scans > scans);
        view.document_mut().unwrap().set_attribute(id, "style", "visibility:hidden;width:40px;height:30px");
        view.layout_active();
        view.update_embedded_views();
        assert!(!view.embedded_views[&id].visible);
        assert_eq!(view.embedded_views[&id].view.load_id, load);
    }

    #[test]
    fn embedded_membership_cache_refuses_shared_raw_writes_and_duplicate_ids() {
        let handle = crate::browser::BrowserDocument::new(crate::parse_html(
            "<body><iframe id=child srcdoc='First'></iframe></body>"));
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.attach_document(handle.clone());
        view.update_embedded_views();
        let id = handle.read().get_element_by_id("child").unwrap();
        assert!(view.embedded_discovery.is_none());
        let scans = view.embedded_discovery_scans;
        handle.write().get_box_by_id_mut(id).unwrap().attributes.insert("srcdoc", "Raw replacement");
        view.update_embedded_views();
        assert!(view.embedded_discovery_scans > scans);
        assert!(matches!(view.embedded_views[&id].source.as_deref(),
            Some(Source::Inline(text)) if text == "Raw replacement"));

        let mut owned = empty_discovery_parent("<body id=body><iframe id=child srcdoc='Ready'></iframe></body>");
        {
            let mut doc = owned.document_mut().unwrap();
            let id = doc.get_element_by_id("child").unwrap();
            let duplicate = doc.get_node(id).unwrap().clone();
            let body = doc.get_element_by_id("body").unwrap();
            doc.get_box_by_id_mut(body).unwrap().children.push(duplicate);
        }
        for _ in 0..4 { owned.update_embedded_views(); }
        assert!(owned.embedded_discovery.is_none());
    }

    #[test]
    fn embedded_membership_cache_load_callback_invalidation_is_not_overwritten() {
        let mut view = empty_discovery_parent("<iframe id=child srcdoc='First'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |_, doc| {
            // Deliberately omit dirty flags: the exclusive callback boundary,
            // not authored mutation discipline, must invalidate discovery.
            doc.get_box_by_id_mut(id).unwrap().attributes.insert("srcdoc", "From callback");
        }), Default::default());
        view.update_embedded_views();
        assert!(view.embedded_discovery.is_some());
        view.embedded_views.get_mut(&id).unwrap().load_event_pending = true;
        view.update_embedded_views();
        assert!(view.embedded_discovery.is_none());
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&id].source.as_deref(),
            Some(Source::Inline(text)) if text == "From callback"));
    }

    #[test]
    fn hidden_media_progress_is_timed_without_layout_or_redraw() {
        let mut child = BrowserView::new(100.0, 80.0, Default::default());
        child.set_embedded_visual_visibility(false);
        child.install_embedded_markup("<body><video id=clip src='test:clip'></video>", "about:hidden-media", "about:srcdoc");
        let id = child.document().unwrap().get_element_by_id("clip").unwrap();
        let generation = child.document().unwrap().layout_generation;
        let frame = child.stream_frame.as_mut().unwrap();
        assert!(frame.doc.media_play(id));
        assert!(frame.doc.media_queue_video_frames(id, (0..2).map(|index|
            crate::video::backend::VideoFrame {
                presentation_size: None, width: 2, height: 2,
                rgba: Arc::new(vec![index as u8 + 32, 0, 0, 255].repeat(4)),
                timestamp: index as f32 * 0.01,
            }
        ).collect()));
        frame.doc.media_states.get_mut(&id).unwrap().last_tick =
            Some(Instant::now() - Duration::from_millis(100));
        child.last_stream_frame_update = Some(Instant::now());
        let time = child.document().unwrap().media_states[&id].current_time;
        assert!(child.stream_idle_state().0);
        assert!(!child.stream_idle_state().1);
        for _ in 0..3 {
            child.last_stream_frame_update = Some(Instant::now());
            assert!(!child.poll_deferred_embedded_resources(&IdlePollBudget::new()));
            assert_eq!(child.document().unwrap().media_states[&id].current_time, time,
                "pending media must not bypass the hidden polling cadence");
        }
        child.last_stream_frame_update = Some(Instant::now() - BACKGROUND_MEDIA_INTERVAL);
        assert!(child.poll_deferred_embedded_resources(&IdlePollBudget::new()));
        let doc = child.document().unwrap();
        assert_eq!(doc.layout_generation, generation);
        assert!(doc.media_states[&id].pending_video_frames.is_empty());
        assert_eq!(doc.get_node(id).unwrap().image_data.as_ref().unwrap()[0], 33);
        drop(doc);
        assert!(!child.stream_idle_state().1);
        child.stream_frame.as_mut().unwrap().doc.media_pause(id);
        assert!(!child.stream_idle_state().0, "paused media and deferred layout must settle");
    }

    #[test]
    fn hidden_media_only_parent_uses_background_deadline() {
        let mut view = empty_discovery_parent("<body><iframe id=child style='visibility:hidden;width:100px;height:80px' srcdoc='<video id=clip src=&quot;test:clip&quot;></video>'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        let clip = child.document().unwrap().get_element_by_id("clip").unwrap();
        assert!(child.stream_frame.as_mut().unwrap().doc.media_play(clip));
        assert!(view.stream_idle_state().0);
        assert!(!view.stream_idle_state().1);
        assert_eq!(view.stream_frame_interval(), BACKGROUND_MEDIA_INTERVAL);
        let now = Instant::now();
        assert_eq!(next_frame_deadline(None, now, view.stream_frame_interval()),
            now + BACKGROUND_MEDIA_INTERVAL);
        view.loading = true;
        assert_eq!(view.stream_frame_interval(), ANIMATION_FRAME_INTERVAL);
        view.loading = false;
        let child = view.embedded_views.get_mut(&id).unwrap();
        child.visible = true;
        child.view.set_embedded_visual_visibility(true);
        assert_eq!(view.stream_frame_interval(), ANIMATION_FRAME_INTERVAL);
    }

    #[test]
    fn hidden_iframe_load_waits_for_async_inline_css_after_eof() {
        let mut view = parent("<iframe id=child style='visibility:hidden;width:100px;height:80px' srcdoc='Initial'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = loads.clone();
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let child = view.embedded_views.get_mut(&id).unwrap();
        child.view.stream_frame = None;
        let base = "about:async-hidden-completion";
        let html = "<body><div id=async-hidden-completion-box>Ready</div><style>#async-hidden-completion-box{width:83px;height:21px}</style>";
        let mut parser = crate::StreamingParser::new(base);
        child.view.feed_preparsed_chunk(base, html.len(), &parser.feed_str(html));
        child.view.stream_frame.as_mut().unwrap().finish_loading();
        child.view.loading = false;
        child.load_event_pending = true;
        assert!(child.view.document().unwrap().has_pending_async_inline_stylesheets());
        // A previous partial preparation must not imply that EOF's CSS is ready.
        child.view.stream_needs_layout = false;
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true),
        };
        view.update_embedded_views_with_budget(&expired);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(view.embedded_views[&id].load_event_pending);
        assert!(view.embedded_views[&id].view.stream_idle_state().0);
        let deadline = Instant::now() + Duration::from_secs(2);
        while view.embedded_views[&id].load_event_pending && Instant::now() < deadline {
            view.update_embedded_views();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        let child = &view.embedded_views[&id].view;
        let doc = child.document().unwrap();
        assert!(!doc.has_pending_async_inline_stylesheets());
        let box_id = doc.get_element_by_id("async-hidden-completion-box").unwrap();
        assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.w, 83.0);
        drop(doc);
        for _ in 0..3 { view.update_embedded_views(); }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!view.embedded_views[&id].view.stream_idle_state().0);
    }

    #[test]
    fn hidden_http_child_downloads_body_before_eof_without_visual_preparation() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hidden", listener.local_addr().unwrap());
        let (release_tx, release_rx) = mpsc::channel();
        let prefix = "<title>Hidden ready</title><style>#ready{width:80px;height:20px}</style><body><p id=ready>Useful body</p>";
        let tail = "<p id=tail>Tail</p></body>";
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{prefix}", prefix.len() + tail.len()).unwrap();
            socket.flush().unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(tail.as_bytes()).unwrap();
        });
        let mut view = parent(&format!("<iframe id=child style='visibility:hidden;width:100px;height:80px' src='{url}'></iframe>"));
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let generation = view.embedded_views[&id].view.document().unwrap().layout_generation;
        let deadline = Instant::now() + Duration::from_secs(4);
        while !view.embedded_views[&id].view.document().unwrap().get_element_by_id("ready").is_some()
            && Instant::now() < deadline
        {
            view.update_embedded_views();
            std::thread::sleep(Duration::from_millis(1));
        }
        let child = &view.embedded_views[&id];
        assert!(child.view.document().unwrap().get_element_by_id("ready").is_some());
        assert_eq!(child.view.title, "Hidden ready");
        assert!(child.view.loading);
        assert!(child.view.embedded_visual_deferred);
        assert_eq!(child.view.document().unwrap().layout_generation, generation);
        assert_eq!(child.pixels, 0);
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.embedded_views[&id].load_event_pending && Instant::now() < deadline {
            view.update_embedded_views();
            std::thread::sleep(Duration::from_millis(1));
        }
        let child = &view.embedded_views[&id];
        assert!(!child.view.loading);
        assert!(!child.load_event_pending);
        assert!(child.view.document().unwrap().get_element_by_id("tail").is_some());
        assert_eq!(child.view.document().unwrap().layout_generation, generation + 1);
        assert!(!child.view.stream_idle_state().0);
        assert_eq!(child.pixels, 0);
        server.join().unwrap();
    }

    #[test]
    fn hidden_stream_keeps_dom_progress_and_completes_load_once_before_reveal() {
        let mut view = parent("<iframe id=child style='visibility:hidden;width:100px;height:80px' srcdoc='Initial'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = loads.clone();
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let (tx, rx) = mpsc::channel::<ParsedPageLoadEvent>();
        let child = view.embedded_views.get_mut(&id).unwrap();
        child.view.adopt_prepared_navigation(PreparedBrowserNavigation {
            url: "about:hidden-stream".into(), options: child.view.options.clone(),
            rx: rx.into(), profile_started: None,
        }, None);
        child.load_event_pending = true;
        let generation = child.view.document().unwrap().layout_generation;
        for html in ["<body><div id=box>First</div>", "<style>#box{width:80px;height:20px}</style><p id=late>Later</p>"] {
            tx.send(PageLoadEvent::Chunk { url: "about:hidden-stream".into(), html: html.into() }.into()).unwrap();
        }
        let expired = IdlePollBudget {
            deadline: Instant::now() - Duration::from_secs(1),
            work_started: std::cell::Cell::new(true),
        };
        child.view.poll_with_budget(&expired);
        assert!(child.view.html_parse_backlog);
        assert!(child.view.document().unwrap().get_element_by_id("late").is_none());
        view.update_embedded_views();
        let child = &view.embedded_views[&id];
        assert!(child.view.document().unwrap().get_element_by_id("late").is_some());
        assert_eq!(child.view.document().unwrap().layout_generation, generation);
        assert!(child.view.loading);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        tx.send(PageLoadEvent::Complete { url: "about:hidden-stream".into(), html: String::new() }.into()).unwrap();
        view.update_embedded_views();
        let completed = view.embedded_views[&id].view.document().unwrap().layout_generation;
        assert_eq!(completed, generation + 1, "allow only the final hidden completion layout");
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        for _ in 0..3 { view.update_embedded_views(); }
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!view.embedded_views[&id].view.stream_idle_state().0);

        view.embedded_views.get_mut(&id).unwrap().view.feed_streaming_chunk("about:hidden-stream",
            "<style>#box{width:90px}</style>");
        view.update_embedded_views();
        assert_eq!(view.embedded_views[&id].view.document().unwrap().layout_generation, completed);
        view.document_mut().unwrap().set_attribute(id, "style", "visibility:visible;width:100px;height:80px");
        view.layout_active();
        view.update_embedded_views();
        let child = &view.embedded_views[&id];
        assert!(child.visible);
        assert_eq!(child.view.document().unwrap().layout_generation, completed + 1);
        let doc = child.view.document().unwrap();
        let box_id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.w, 90.0);
        drop(doc);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        let mut pixels = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(view.embedded_views[&id].view.document().unwrap().layout_generation, completed + 1);
    }

    #[test]
    fn hidden_inline_resize_and_ready_css_defer_visuals_but_keep_geometry_demand() {
        let mut child = BrowserView::new(100.0, 80.0, Default::default());
        child.set_embedded_visual_visibility(false);
        child.install_embedded_markup("<body><div id=box>Ready</div>", "about:hidden", "about:srcdoc");
        let generation = child.document().unwrap().layout_generation;
        assert!(!child.stream_layout_committed);
        child.resize_embedded_view(120.0, 90.0);
        child.resize_embedded_view(160.0, 100.0);
        let (tx, rx) = mpsc::channel();
        let frame = child.stream_frame.as_mut().unwrap();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "about:ready.css".into(), media: String::new(),
        });
        frame.doc.pending_stylesheets = Some(rx);
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#box{width:70px;height:20px}");
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0, "about:ready.css".into(), sheet, String::new(),
        )).unwrap();
        drop(tx);
        assert!(child.poll_deferred_embedded_resources(&IdlePollBudget::new()));
        assert!(child.document().unwrap().loaded_stylesheet_slots.contains_key(&0));
        assert_eq!(child.document().unwrap().layout_generation, generation);
        assert!(!child.update_embedded_streamed_frame_if_due());
        assert!(!child.stream_idle_state().0, "deferred layout alone must not keep idle awake");
        assert!(!child.drive_headless_idle());
        assert_eq!(child.document().unwrap().layout_generation, generation);
        assert!(child.layout_active(), "explicit geometry preparation remains available");
        assert_eq!(child.document().unwrap().layout_generation, generation + 1);
        let doc = child.document().unwrap();
        let id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_node(id).unwrap().layout.content_rect.w, 70.0);
        assert_eq!(child.viewport_size(), (160.0, 100.0));
    }

    #[test]
    fn hidden_ancestor_defers_locally_visible_descendants_and_offscreen_resize() {
        let mut view = parent("<iframe id=outer style='position:absolute;top:3000px;width:100px;height:80px' srcdoc='<iframe id=inner srcdoc=Ready></iframe>'></iframe>");
        let outer = view.document().unwrap().get_element_by_id("outer").unwrap();
        for _ in 0..4 { view.update_embedded_views(); }
        let child = &mut view.embedded_views.get_mut(&outer).unwrap().view;
        let inner = child.document().unwrap().get_element_by_id("inner").unwrap();
        assert!(child.embedded_visual_deferred);
        assert!(!child.embedded_views[&inner].visible);
        assert!(child.embedded_views[&inner].view.embedded_visual_deferred);
        let generation = child.document().unwrap().layout_generation;
        child.feed_streaming_chunk("about:srcdoc", "<style>body{background:red}</style>");
        child.resize_embedded_view(140.0, 100.0);
        assert_eq!(child.document().unwrap().layout_generation, generation);
        assert!(!child.update_embedded_streamed_frame_if_due());
        assert!(!child.stream_idle_state().0);
        view.document_mut().unwrap().set_attribute(outer, "style", "width:100px;height:80px");
        view.layout_active();
        view.update_embedded_views();
        let mut pixels = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let child = &view.embedded_views[&outer];
        assert!(child.visible);
        assert!(!child.view.embedded_visual_deferred);
        assert!(child.view.embedded_views[&inner].visible);
        assert!(!child.view.embedded_views[&inner].view.embedded_visual_deferred);
        assert_eq!(child.view.document().unwrap().layout_generation, generation + 1);
    }

    #[test]
    fn embedded_hidden_and_zero_area_frames_load_without_rasterizing() {
        for hidden in ["visibility:hidden;width:100px;height:80px", "width:0;height:80px", "width:100px;height:0"] {
            let mut view = parent(&format!(
                "<body style='margin:0'><iframe id=child style='display:block;border:0;{hidden}' srcdoc='<p id=ready>Ready</p>'></iframe>"
            ));
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            let load_id = view.embedded_views[&id].view.load_id;
            assert!(view.embedded_views[&id].view.document().unwrap().get_element_by_id("ready").is_some());
            assert!(!view.embedded_views[&id].view.loading);
            assert!(!view.embedded_views[&id].visible, "{hidden}");
            view.paint_embedded_surfaces(1.0);
            assert_eq!(view.embedded_views[&id].pixels, 0, "{hidden}");

            {
                let mut doc = view.document_mut().unwrap();
                doc.find_webcore_mut(id).unwrap().attributes.insert("style",
                    "display:block;border:0;visibility:visible;width:100px;height:80px");
                doc.style_dirty = true;
            }
            view.layout_active();
            view.poll();
            view.paint_embedded_surfaces(1.0);
            assert!(view.embedded_views[&id].visible, "{hidden}");
            assert!(view.embedded_views[&id].pixels > 0, "{hidden}");
            assert_eq!(view.embedded_views[&id].view.load_id, load_id,
                "showing a frame must not reload its document");
            assert!(view.embedded_views[&id].view.document().unwrap().get_element_by_id("ready").is_some());
        }
    }

    #[test]
    fn embedded_discovery_byte_progress_preserves_populated_cache() {
        let mut view = empty_discovery_parent("<body><iframe id=child srcdoc='Child'></iframe></body>");
        view.update_embedded_views();
        assert!(view.embedded_discovery.is_some());
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child_load = view.embedded_views[&id].view.load_id;
        let scans = view.embedded_discovery_scans;
        let base = view.url.clone();
        assert!(!view.feed_preparsed_chunk(&base, 64, &[]));
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans);
        assert!(view.embedded_discovery.is_some());
        assert_eq!(view.embedded_views[&id].view.load_id, child_load);
    }

    #[test]
    fn embedded_discovery_byte_progress_does_not_validate_stale_keys() {
        for field in ["root", "layout", "load"] {
            let mut view = empty_discovery_parent("<body>Ready</body>");
            view.update_embedded_views();
            let key = view.empty_embedded_discovery.as_mut().unwrap();
            match field {
                "root" => key.root_address = key.root_address.wrapping_add(1),
                "layout" => key.layout_generation = key.layout_generation.wrapping_add(1),
                "load" => key.load_id = key.load_id.wrapping_add(1),
                _ => unreachable!(),
            }
            // Both caches must be stale: a valid descriptor cache can otherwise
            // republish an empty result without scanning the tree.
            view.embedded_discovery.as_mut().unwrap().key = *key;
            let scans = view.embedded_discovery_scans;
            let base = view.url.clone();
            assert!(!view.feed_preparsed_chunk(&base, 64, &[]));
            view.update_embedded_views();
            assert_eq!(view.embedded_discovery_scans, scans + 1, "{field}");
        }
    }

    #[test]
    fn embedded_discovery_survives_pixel_only_stream_frame_updates() {
        for html in ["<body><div>Static content</div></body>",
            "<body><iframe id=child srcdoc='Child'></iframe></body>"] {
            let mut view = empty_discovery_parent(html);
            if view.embedded_views.is_empty() {
                settle_leaf_for_poll_bypass(&mut view);
            } else {
                let mut surface = Pixmap::new(320, 200).unwrap();
                for _ in 0..4 {
                    view.drive_headless_idle();
                    view.paint_into(&mut surface, 0, 0, 1.0);
                    view.poll();
                }
            }
            view.update_embedded_views();
            let scans = view.embedded_discovery_scans;
            let generation = view.active_doc().unwrap().layout_generation;
            for _ in 0..8 {
                view.stream_frame.as_mut().unwrap().mark_paint_dirty();
                view.update_streamed_frame_before_paint();
                view.update_embedded_views();
                assert_eq!(view.embedded_discovery_scans, scans,
                    "pixel publication cannot change frame membership");
                assert_eq!(view.active_doc().unwrap().layout_generation, generation);
            }
            // Existing mutable-document access still invalidates source discovery.
            drop(view.active_doc_mut().unwrap());
            view.update_embedded_views();
            assert_eq!(view.embedded_discovery_scans, scans + 1);
        }
    }

    #[test]
    fn embedded_empty_discovery_survives_real_idle_validation_checks() {
        let mut view = empty_discovery_parent("<body><div>Ready</div></body>");
        settle_leaf_for_poll_bypass(&mut view);
        view.update_embedded_views();
        let scans = view.embedded_discovery_scans;
        let generation = view.active_doc().unwrap().layout_generation;
        for _ in 0..32 {
            view.update_idle_frame();
        }
        assert_eq!(view.embedded_discovery_scans, scans,
            "validation polling must not rediscover an unchanged streamed DOM");
        assert_eq!(view.active_doc().unwrap().layout_generation, generation);
    }

    #[test]
    fn embedded_empty_discovery_skips_idle_and_pending_style_scans_and_rechecks_layout_and_viewport() {
        let mut view = empty_discovery_parent("<body><div id=slot>Ready</div></body>");
        // Returning the fixture can move its inline EngineFrame/root. Validate
        // at the final location before measuring unchanged idle polls.
        view.update_embedded_views();
        assert!(view.empty_embedded_discovery.is_some());
        let scans = view.embedded_discovery_scans;
        for _ in 0..32 { assert!(!view.update_embedded_views()); }
        assert_eq!(view.embedded_discovery_scans, scans);

        view.stream_frame.as_mut().unwrap().doc.layout_generation += 1;
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans + 1);
        // Pending style and layout, as between streamed chunks, keep membership.
        view.stream_frame.as_mut().unwrap().doc.style_dirty = true;
        view.stream_frame.as_mut().unwrap().doc.root.layout.layout_dirty = true;
        for _ in 0..32 { view.update_embedded_views(); }
        assert_eq!(view.embedded_discovery_scans, scans + 1);
        assert!(view.empty_embedded_discovery.is_some());
        view.width += 10.0;
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans + 2);
    }

    #[test]
    fn embedded_empty_discovery_moved_root_revalidates_identity() {
        let mut view = empty_discovery_parent("<body>Ready</body>");
        view.update_embedded_views();
        let previous = view.empty_embedded_discovery.unwrap();
        let scans = view.embedded_discovery_scans;
        let mut moved = Box::new(view);
        let address = &moved.stream_frame.as_ref().unwrap().doc.root as *const WebCore as usize;
        assert_ne!(previous.root_address, address);
        assert!(!moved.update_embedded_views());
        assert_eq!(moved.embedded_discovery_scans, scans + 1);
        assert_eq!(moved.empty_embedded_discovery.unwrap().root_address, address);
        for _ in 0..32 { assert!(!moved.update_embedded_views()); }
        assert_eq!(moved.embedded_discovery_scans, scans + 1);
    }

    #[test]
    fn embedded_empty_discovery_dynamic_insert_remove_and_source_mutation() {
        let mut view = empty_discovery_parent("<body id=body>Ready</body>");
        assert!(view.empty_embedded_discovery.is_some());
        let child;
        {
            let mut doc = view.document_mut().unwrap();
            let body = doc.get_element_by_id("body").unwrap();
            child = doc.create_element("iframe");
            doc.set_attribute(child, "srcdoc", "First");
            doc.append_child(body, child);
        }
        assert!(view.empty_embedded_discovery.is_none());
        view.update_embedded_views();
        assert!(view.embedded_views.contains_key(&child));
        assert!(matches!(view.embedded_views[&child].source.as_deref(), Some(Source::Inline(s)) if s == "First"));
        view.document_mut().unwrap().set_attribute(child, "srcdoc", "Second");
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&child].source.as_deref(), Some(Source::Inline(s)) if s == "Second"));
        {
            let mut doc = view.document_mut().unwrap();
            doc.remove_attribute(child, "srcdoc");
            doc.set_attribute(child, "src", "about:blank");
        }
        view.update_embedded_views();
        assert!(matches!(view.embedded_views[&child].source.as_deref(), Some(Source::Url(s)) if s == "about:blank"));
        view.document_mut().unwrap().remove_child(child);
        view.update_embedded_views();
        assert!(view.embedded_views.is_empty());
        view.stream_needs_layout = true;
        view.ensure_streamed_layout_current();
        view.update_embedded_views();
        assert!(view.empty_embedded_discovery.is_some());
        let scans = view.embedded_discovery_scans;
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans);
    }

    #[test]
    fn embedded_empty_discovery_public_raw_mutation_invalidates_owned_cache() {
        let mut view = empty_discovery_parent("<body><div id=slot></div></body>");
        assert!(view.empty_embedded_discovery.is_some());
        {
            let mut doc = view.document_mut().unwrap();
            let id = doc.get_element_by_id("slot").unwrap();
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.tag = "iframe".into();
            node.attributes.insert("srcdoc", "Raw");
            assert!(!doc.style_dirty);
        }
        assert!(view.empty_embedded_discovery.is_none());
        view.update_embedded_views();
        assert_eq!(view.embedded_views.len(), 1);
    }

    #[test]
    fn embedded_empty_discovery_refuses_untracked_shared_document_mutation() {
        let handle = crate::browser::BrowserDocument::new(crate::parse_html("<body><div id=slot></div></body>"));
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.attach_document(handle.clone());
        view.update_embedded_views();
        assert!(view.empty_embedded_discovery.is_none());
        let scans = view.embedded_discovery_scans;
        view.update_embedded_views();
        assert_eq!(view.embedded_discovery_scans, scans + 1);
        {
            let mut doc = handle.write();
            let id = doc.get_element_by_id("slot").unwrap();
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.tag = "iframe".into();
            node.attributes.insert("srcdoc", "Shared raw");
            assert!(!doc.style_dirty);
        }
        view.update_embedded_views();
        assert_eq!(view.embedded_views.len(), 1);
    }

    #[test]
    fn embedded_empty_discovery_first_partial_stream_cannot_hide_later_frame() {
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        let base = "https://example.test/index.html";
        view.feed_streaming_chunk(base, "<body><p>First paint</p>");
        view.ensure_streamed_layout_current();
        view.update_embedded_views();
        assert!(view.empty_embedded_discovery.is_some());
        let generation = view.document().unwrap().layout_generation;
        view.feed_streaming_chunk(base, "<iframe id=child srcdoc='Later'");
        assert!(view.empty_embedded_discovery.is_none());
        view.feed_streaming_chunk(base, "></iframe></body>");
        assert_eq!(view.document().unwrap().layout_generation, generation);
        view.update_embedded_views();
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        assert!(view.embedded_views.contains_key(&id));
    }

    #[test]
    fn embedded_history_memory_accounting_matches_diagnostic_totals() {
        fn diagnostic_bytes(view: &BrowserView) -> usize {
            view.embedded_views.values().fold(0usize, |total, child| {
                let stats = child.view.memory_stats();
                total.saturating_add(stats.dom_estimated_bytes)
                    .saturating_add(stats.layout_estimated_bytes)
                    .saturating_add(stats.style_estimated_bytes)
                    .saturating_add(stats.line_cache_estimated_bytes)
                    .saturating_add(stats.stylesheet_estimated_bytes)
                    .saturating_add(stats.decoded_dom_image_bytes)
                    .saturating_add(stats.history_cache_bytes)
                    .saturating_add(stats.viewport_surface_bytes)
                    .saturating_add(stats.renderer_cached_surface_bytes)
                    .saturating_add(diagnostic_bytes(&child.view))
            })
        }
        let mut view = empty_discovery_parent(
            "<body><iframe id=child srcdoc='Text'></iframe></body>");
        assert_eq!(view.embedded_views.len(), 1);
        let child = &mut view.embedded_views.values_mut().next().unwrap().view;
        child.install_embedded_markup(
            "<body><iframe srcdoc='Nested'></iframe></body>", "about:child", "about:child");
        child.update_embedded_views();
        child.viewport_pixmap = tiny_skia::Pixmap::new(32, 32);
        assert_eq!(child.embedded_views.len(), 1);
        let expected = diagnostic_bytes(&view);
        assert!(expected > 0);
        assert_eq!(view.embedded_memory_bytes(), expected);
    }

    #[test]
    fn embedded_empty_discovery_history_restore_and_replacement_revalidate() {
        let mut view = empty_discovery_parent("<body>First</body>");
        let first_url = view.url().to_string();
        assert!(view.empty_embedded_discovery.is_some());
        view.set_history_entry(1);
        view.cache_current_history_page();
        assert_eq!(view.history_cache.len(), 1);
        let second_url = "https://example.test/second.html";
        view.install_embedded_markup("<body><iframe id=child srcdoc='Second'></iframe></body>", second_url, second_url);
        view.set_history_entry(2);
        view.update_embedded_views();
        assert_eq!(view.embedded_views.len(), 1);
        assert!(view.empty_embedded_discovery.is_none());
        view.navigate_history(first_url, 1, true);
        assert!(view.empty_embedded_discovery.is_none());
        assert!(view.embedded_views.is_empty());
        view.ensure_streamed_layout_current();
        view.update_embedded_views();
        assert!(view.empty_embedded_discovery.is_some());
        assert_eq!(view.current_history_id, Some(1));
    }

    #[test]
    fn embedded_stream_backlog_preserves_first_paint_and_defers_followup_layout() {
        let mut child = BrowserView::new(320.0, 200.0, Default::default());
        let base = "https://example.test/child";
        child.feed_streaming_chunk(base,
            "<!doctype html><style>#box{width:20px;height:20px;background:red}</style><body><div id=box></div>");
        child.loading = true;
        child.html_parse_backlog = true;
        assert!(!child.stream_layout_committed);
        assert!(child.update_embedded_streamed_frame_if_due(), "first paint must not wait for EOF");
        assert!(child.stream_layout_committed);
        assert!(child.stream_paint_ready);
        let id = child.document().unwrap().get_element_by_id("box").unwrap();
        let generation = child.document().unwrap().layout_generation;
        assert_eq!(child.document().unwrap().get_node(id).unwrap().layout.content_rect.w, 20.0);
        child.feed_streaming_chunk(base, "<style>#box{width:80px}</style><p>More content</p>");
        for _ in 0..4 {
            assert!(!child.update_embedded_streamed_frame_if_due());
            assert_eq!(child.document().unwrap().layout_generation, generation);
            assert_eq!(child.document().unwrap().get_node(id).unwrap().layout.content_rect.w, 20.0);
        }
        assert!(child.stream_needs_layout);
        assert!(child.stream_idle_state().0, "deferred work must keep the child awake");
        child.html_parse_backlog = false;
        assert!(!child.update_embedded_streamed_frame_if_due(),
            "an empty parser channel is not EOF while loading continues");
        child.last_stream_frame_update = Some(Instant::now() - super::super::STREAM_PROGRESS_INTERVAL);
        assert!(child.update_embedded_streamed_frame_if_due());
        assert!(child.document().unwrap().layout_generation > generation);
        assert_eq!(child.document().unwrap().get_node(id).unwrap().layout.content_rect.w, 80.0);
    }

    #[test]
    fn embedded_stream_completion_commits_final_layout_and_fires_load_once() {
        let mut view = parent("<iframe id=child srcdoc='Initial'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = loads.clone();
        view.document_mut().unwrap().add_event_listener(id, "load", Box::new(move |event, _| {
            assert!(!event.bubbles);
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let child = view.embedded_views.get_mut(&id).unwrap();
        let base = "https://example.test/child";
        child.view.stream_frame = None;
        child.view.feed_streaming_chunk(base,
            "<!doctype html><style>#box{width:20px;height:20px}</style><body><div id=box></div>");
        child.view.loading = true;
        child.load_event_pending = true;
        child.view.html_parse_backlog = true;
        assert!(child.view.update_embedded_streamed_frame_if_due());
        child.view.feed_streaming_chunk(base, "<style>#box{width:90px}</style></body>");
        assert!(!child.view.update_embedded_streamed_frame_if_due());
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        child.view.tx.send(BrowserViewLoadResult::Complete {
            load_id: child.view.load_id,
            url: base.into(),
            html: String::new(),
        }).unwrap();
        view.poll();
        let child = &view.embedded_views[&id].view;
        assert!(!child.loading);
        assert!(!child.html_parse_backlog);
        assert!(!child.stream_needs_layout);
        let doc = child.document().unwrap();
        let box_id = doc.get_element_by_id("box").unwrap();
        assert_eq!(doc.get_node(box_id).unwrap().layout.content_rect.w, 90.0);
        drop(doc);
        view.poll();
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn embedded_stream_backlog_keeps_interaction_layout_exception() {
        let mut child = BrowserView::new(320.0, 200.0, Default::default());
        let base = "https://example.test/child";
        child.feed_streaming_chunk(base, "<!doctype html><body><p>Ready</p>");
        assert!(child.update_embedded_streamed_frame_if_due());
        child.feed_streaming_chunk(base, "<p>New content</p>");
        child.html_parse_backlog = true;
        child.interaction_layout_pending = true;
        assert!(child.update_embedded_streamed_frame_if_due());
        assert!(!child.interaction_layout_pending);
        assert!(!child.stream_needs_layout);
    }

    #[test]
    fn blank_child_canvas_is_transparent_but_explicit_background_is_painted() {
        for (child_html, expected) in [("", [255, 0, 0, 255]),
            ("<body style='background:blue'></body>", [0, 0, 255, 255])] {
            let mut view = parent(&format!("<body style='margin:0;background:red'><iframe id='child' style='width:80px;height:40px;border:0' srcdoc=\"{child_html}\"></iframe></body>"));
            let mut surface = Pixmap::new(320, 200).unwrap();
            view.paint_into(&mut surface, 0, 0, 1.0);
            let offset = (20 * 320 + 20) * 4;
            assert_eq!(&surface.data()[offset..offset + 4], &expected);
        }
    }

    /// css-color-adjust-1 §2.2: a light document in a dark-scheme frame
    /// gets an opaque light `Canvas`; matching schemes keep it transparent.
    /// The canvas is set only when it changes, so a second paint reuses the
    /// published pixels.
    #[test]
    fn mismatched_color_scheme_frames_paint_an_opaque_canvas() {
        for (frame_scheme, child_html, expected) in [
            ("dark", "", [255, 255, 255, 255]),
            ("dark", "<meta name=color-scheme content=dark>", [255, 0, 0, 255]),
            ("normal", "", [255, 0, 0, 255]),
        ] {
            let mut view = parent(&format!("<body style='margin:0;background:red'><iframe id='child' \
                style='width:80px;height:40px;border:0;color-scheme:{frame_scheme}' srcdoc=\"{child_html}\"></iframe></body>"));
            let mut surface = Pixmap::new(320, 200).unwrap();
            view.paint_into(&mut surface, 0, 0, 1.0);
            let offset = (20 * 320 + 20) * 4;
            assert_eq!(&surface.data()[offset..offset + 4], &expected, "{frame_scheme} {child_html}");
            let id = view.document().unwrap().get_element_by_id("child").unwrap();
            let pixels = view.document().unwrap().get_box_by_id(id).unwrap().image_data.clone().unwrap();
            view.paint_into(&mut surface, 0, 0, 1.0);
            let again = view.document().unwrap().get_box_by_id(id).unwrap().image_data.clone().unwrap();
            assert!(Arc::ptr_eq(&pixels, &again), "unchanged canvas repainted the frame: {frame_scheme}");
        }
    }

    /// HTML §15.3.3: an iframe's `marginwidth` sets its child document's
    /// body margins, and changing it from the parent restyles the child.
    #[test]
    fn iframe_marginwidth_reaches_the_child_body_and_follows_changes() {
        let mut view = parent("<body style='margin:0;background:red'><iframe id='child' marginwidth=40 \
            style='width:120px;height:40px;border:0' srcdoc=\"<body style='background:blue'><div style='height:30px;background:lime'></div>\"></iframe></body>");
        let mut surface = Pixmap::new(320, 200).unwrap();
        let at = |surface: &Pixmap, x: usize| { let offset = (10 * 320 + x) * 4; surface.data()[offset..offset + 4].to_vec() };
        view.paint_into(&mut surface, 0, 0, 1.0);
        assert_eq!(at(&surface, 20), [0, 0, 255, 255], "inside the 40px margin");
        assert_eq!(at(&surface, 60), [0, 255, 0, 255]);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        view.document_mut().unwrap().set_attribute(id, "marginwidth", "0");
        // The event loop's poll syncs the frames, as for any frame attribute.
        view.poll();
        view.paint_into(&mut surface, 0, 0, 1.0);
        assert_eq!(at(&surface, 20), [0, 255, 0, 255], "the body follows the new marginwidth");
    }

    /// css-viewport-1 §5 (WPT `zoom/iframe-zoom.sub`): a frame under
    /// `zoom: 2` lays its document out in the content box over the zoom,
    /// paints it at twice the scale and maps hit points back.
    #[test]
    fn zoomed_frame_lays_out_unzoomed_and_paints_and_hits_zoomed() {
        let mut view = parent("<body style='margin:0;background:red'><div style='zoom:2'><iframe id='child' \
            style='display:block;width:100px;height:50px;border:0' srcdoc=\"<body style='margin:0;background:blue'>\
            <div style='width:30px;height:20px;background:lime'></div>\"></iframe></div></body>");
        let mut surface = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut surface, 0, 0, 1.0);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child = &view.embedded_views[&id];
        assert_eq!(child.view.viewport_size(), (100.0, 50.0));
        assert_eq!(child.scale, 2.0);
        let at = |x: usize, y: usize| { let offset = (y * 320 + x) * 4; surface.data()[offset..offset + 4].to_vec() };
        assert_eq!(at(55, 35), [0, 255, 0, 255], "30x20 CSS px paint as 60x40");
        assert_eq!(at(65, 35), [0, 0, 255, 255]);
        assert_eq!(at(150, 90), [0, 0, 255, 255], "the child fills the 200x100 box");
        assert_eq!(view.embedded_at(50.0, 30.0), Some((id, 25.0, 15.0)));
    }

    #[test]
    fn unsupported_extension_frame_stays_blank_and_parent_is_preserved() {
        let view = parent("<p id='parent'>Mail</p><iframe id='extension' src='chrome-extension://example/webclient-infield.html'></iframe>");
        let doc = view.document().unwrap();
        let id = doc.get_element_by_id("extension").unwrap();
        assert!(doc.get_element_by_id("parent").is_some());
        let child = &view.embedded_views[&id].view;
        assert_eq!(child.url(), "about:blank");
        assert!(!child.loading);
        let child_doc = child.document().unwrap();
        assert!(!child_doc.text_content(child_doc.root.node_id).contains("Could not load"));
    }

    #[test]
    fn iframe_srcdoc_paints_in_place_and_keeps_parent_dom_separate() {
        let mut view = parent(
            r#"<body style="margin:0"><iframe id="child" style="width:80px;height:40px;border:0" srcdoc="&lt;body style='margin:0;background:red'&gt;&lt;p id='inside'&gt;Child&lt;/p&gt;"></iframe></body>"#,
        );
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        assert!(
            view.embedded_document(id)
                .unwrap()
                .get_element_by_id("inside")
                .is_some()
        );
        assert!(
            view.document()
                .unwrap()
                .get_element_by_id("inside")
                .is_none()
        );
        let mut surface = Pixmap::new(320, 200).unwrap();
        view.paint_into(&mut surface, 0, 0, 1.0);
        let offset = (30 * 320 + 10) * 4;
        assert_eq!(&surface.data()[offset..offset + 4], &[255, 0, 0, 255]);
        let pixels = view
            .document()
            .unwrap()
            .get_box_by_id(id)
            .unwrap()
            .image_data
            .as_ref()
            .unwrap()
            .clone();
        view.paint_into(&mut surface, 0, 0, 1.0);
        assert!(Arc::ptr_eq(
            &pixels,
            view.document()
                .unwrap()
                .get_box_by_id(id)
                .unwrap()
                .image_data
                .as_ref()
                .unwrap()
        ));
    }

    #[test]
    fn iframe_srcdoc_root_line_height_is_document_local() {
        use crate::types::CssLength;
        let mut view = parent(r#"<!doctype html><html style='line-height:20px'>
            <style>iframe { width:80px; height:60px }</style>
            <p id=measure style='font-size:1rlh'>parent</p>
            <iframe id=first srcdoc="<html style='line-height:30px'><p id=measure style='font-size:1rlh'>first"></iframe>
            <iframe id=second srcdoc="<html style='line-height:40px'><p id=measure style='font-size:1rlh'>second"></iframe>
        "#);
        // Discovery can defer sibling srcdoc work to the next poll slice.
        for _ in 0..8 {
            if !view.embedded_work_deferred { break; }
            view.update_embedded_views();
        }
        let (first, second) = {
            let doc = view.document().unwrap();
            (doc.get_element_by_id("first").unwrap(), doc.get_element_by_id("second").unwrap())
        };
        let size = |doc: &crate::Document| {
            let id = doc.get_element_by_id("measure").unwrap();
            doc.get_box_by_id(id).unwrap().style.font.font_size.clone()
        };
        let sizes = |view: &BrowserView| [
            size(&view.document().unwrap()),
            size(&view.embedded_document(first).unwrap()),
            size(&view.embedded_document(second).unwrap()),
        ];
        assert_eq!(sizes(&view), [20.0, 30.0, 40.0].map(CssLength::Px));

        view.document_mut().unwrap().set_attribute(first, "srcdoc",
            "<html style='line-height:50px'><p id=measure style='font-size:1rlh'>replacement");
        view.poll();
        assert_eq!(sizes(&view), [20.0, 50.0, 40.0].map(CssLength::Px));
    }

    #[test]
    fn iframe_srcdoc_replaces_source_and_sandbox_controls_dom_access() {
        let mut view = parent(
            r#"<iframe id="child" sandbox src="https://unused.test/" srcdoc="&lt;p id='first'&gt;First&lt;/p&gt;"></iframe>"#,
        );
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        assert_eq!(view.embedded_views[&id].view.url(), "about:srcdoc");
        assert!(view.embedded_document(id).is_none());
        {
            let mut doc = view.document_mut().unwrap();
            doc.set_attribute(id, "sandbox", "allow-same-origin");
            doc.set_attribute(id, "srcdoc", "<p id='second'>Second</p>");
        }
        view.poll();
        let child = view.embedded_document(id).unwrap();
        assert!(child.get_element_by_id("second").is_some());
        assert!(child.get_element_by_id("first").is_none());
    }

    #[test]
    fn browser_view_embedded_bitmap_proof_follows_the_committed_svg_filter_origin() {
        let mut view = parent(
            "<iframe id=eligible width=80 height=60 srcdoc='<p>same origin</p>'></iframe>\
             <iframe id=opaque width=80 height=60 sandbox srcdoc='<p>opaque</p>'></iframe>",
        );
        let (eligible, opaque) = {
            let document = view.document().unwrap();
            (document.get_element_by_id("eligible").unwrap(), document.get_element_by_id("opaque").unwrap())
        };
        poll_until(&mut view, |view| [eligible, opaque].iter().all(|id| view.embedded_views.contains_key(id)));
        view.paint_embedded_surfaces(1.0);
        {
            let document = view.document().unwrap();
            let clean = document.get_box_by_id(eligible).unwrap();
            let restricted = document.get_box_by_id(opaque).unwrap();
            assert!(clean.embedded_svg_reference_filter_allowed());
            assert!(restricted.image_data.is_some());
            assert!(!restricted.embedded_svg_reference_filter_allowed());
        }

        let mut document = view.document_mut().unwrap();
        document.set_attribute(eligible, "sandbox", "");
        document.set_attribute(eligible, "srcdoc", "<p id='replacement'>replacement</p>");
        drop(document);
        poll_until(&mut view, |view| view.embedded_views.get(&eligible).is_some_and(|child|
            child.view.document().is_some_and(|document| document.get_element_by_id("replacement").is_some())));
        assert!(view.embedded_views[&eligible].view.document()
            .is_some_and(|document| document.get_element_by_id("replacement").is_some()));
        view.paint_embedded_surfaces(1.0);
        let document = view.document().unwrap();
        let replacement = document.get_box_by_id(eligible).unwrap();
        assert!(replacement.image_data.is_some());
        assert!(!replacement.embedded_svg_reference_filter_allowed());
    }

    #[test]
    fn removed_iframe_releases_child_and_context_budget() {
        let mut view = parent("<iframe id='child' srcdoc='<p>Child</p>'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        assert_eq!(
            view.embedded_count
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        view.document_mut().unwrap().remove(id);
        view.poll();
        assert!(view.embedded_views.is_empty());
        assert_eq!(
            view.embedded_count
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn iframe_sandbox_is_case_insensitive_and_inherited() {
        let mut view = parent(
            r#"<iframe id='outer' sandbox='ALLOW-SAME-ORIGIN' srcdoc="&lt;iframe id='inner' sandbox='allow-forms allow-same-origin' srcdoc='Child'&gt;&lt;/iframe&gt;"></iframe>"#,
        );
        let outer = view.document().unwrap().get_element_by_id("outer").unwrap();
        assert!(view.embedded_document(outer).is_some());
        // A parent poll shares its 16ms budget with nested discovery. Under
        // parallel test load the inner frame can legitimately wait a turn.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let child = &view.embedded_views[&outer].view;
            let discovered = child.document().and_then(|doc| doc.get_element_by_id("inner"))
                .is_some_and(|inner| child.embedded_views.contains_key(&inner));
            if discovered { break; }
            assert!(Instant::now() < deadline, "nested frame discovery did not make progress");
            view.poll();
        }
        let child = &mut view.embedded_views.get_mut(&outer).unwrap().view;
        let inner = child
            .document()
            .unwrap()
            .get_element_by_id("inner")
            .unwrap();
        assert!(child.embedded_views[&inner].view.embedded_sandbox.forms);
        assert_eq!(
            child.options.embedding_ancestors[0],
            "https://example.test/index.html"
        );
        assert_eq!(
            child.embedded_views[&inner]
                .view
                .options
                .embedding_ancestors[0],
            "https://example.test/index.html"
        );
        child.navigate_form_submission("https://never.test/".into(), "GET", vec![]);
        assert_eq!(child.url(), "about:srcdoc");
    }

    #[test]
    fn iframe_targets_named_parent_and_top_documents() {
        let mut view = parent("<iframe id='child' name='Panel' srcdoc='Child'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        view.navigate_link_target("about:srcdoc#child".into(), "Panel".into());
        assert_eq!(view.embedded_views[&id].view.url(), "about:srcdoc#child");
        assert_eq!(view.url(), "https://example.test/index.html");
        view.navigate_link_target("https://other.test/".into(), "panel".into());
        assert_eq!(
            view.take_auxiliary_navigation().as_deref(),
            Some("https://other.test/")
        );
        view.embedded_views
            .get_mut(&id)
            .unwrap()
            .view
            .navigate_link_target(
                "https://example.test/index.html#parent".into(),
                "_PARENT".into(),
            );
        view.poll();
        assert_eq!(view.url(), "https://example.test/index.html#parent");
    }

    #[test]
    fn iframe_sandbox_blocks_top_navigation_and_popups() {
        let mut view = parent("<iframe id='child' sandbox srcdoc='Child'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        child.navigate_link_target("https://never.test/".into(), "_top".into());
        child.navigate_link_target("https://never.test/".into(), "_blank".into());
        view.poll();
        assert!(view.take_auxiliary_navigation().is_none());
        assert_eq!(view.url(), "https://example.test/index.html");
    }

    #[test]
    fn iframe_load_event_fires_once_without_bubbling() {
        let mut doc = crate::parse_html("<iframe id='child' srcdoc='Child'></iframe>");
        let id = doc.get_element_by_id("child").unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = loads.clone();
        doc.add_event_listener(
            id,
            "load",
            Box::new(move |event, _| {
                assert!(!event.bubbles);
                observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }),
            Default::default(),
        );
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        view.poll();
        view.poll();
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    fn count_events(doc: &mut crate::Document, id: u32, event_type: &str) -> Arc<std::sync::atomic::AtomicUsize> {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = count.clone();
        doc.add_event_listener(id, event_type, Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        count
    }

    fn poll_until(view: &mut BrowserView, mut done: impl FnMut(&mut BrowserView) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(view) && Instant::now() < deadline {
            view.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        // Queued element tasks run on the following turns.
        for _ in 0..3 { view.poll(); }
    }

    /// HTML §4.8.7: an `<object>` whose data is an HTML document gets a
    /// content navigable, like an iframe: a replaced 300x150 box showing the
    /// document, `load` at the object, fallback children not rendered.
    #[test]
    fn object_html_document_loads_into_a_nested_navigable() {
        let page = std::env::temp_dir().join(format!("webcore-html-r1-object-{}.html", std::process::id()));
        std::fs::write(&page, "<p id=inner>hi</p>").unwrap();
        let mut doc = crate::parse_html(&format!("<body style='margin:0'><object id=o \
            data='file://{}'><span id=fb>fallback</span></object>", page.display()));
        let id = doc.get_element_by_id("o").unwrap();
        let loads = count_events(&mut doc, id, "load");
        let errors = count_events(&mut doc, id, "error");
        let mut view = BrowserView::new(640.0, 400.0, Default::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        poll_until(&mut view, |_| loads.load(std::sync::atomic::Ordering::Relaxed) > 0);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(errors.load(std::sync::atomic::Ordering::Relaxed), 0);
        let child = view.embedded_views[&id].view.document().unwrap();
        assert!(child.get_element_by_id("inner").is_some());
        drop(child);
        let doc = view.document().unwrap();
        let node = doc.get_node(id).unwrap();
        assert!(node.object_shows_document() && node.is_atomic_inline_replaced());
        assert!(node.suppresses_rendered_children(), "fallback hidden while the document shows");
        drop(doc);
        let _ = std::fs::remove_file(&page);
    }

    /// HTML §4.8.7 "if the load failed": the object fires `error` and shows
    /// its fallback content. An iframe with the same failing URL does not
    /// fall back: it keeps its navigable and shows the page it got.
    #[test]
    fn object_document_failure_shows_fallback_and_fires_error() {
        let missing = std::env::temp_dir().join("webcore-html-r1-no-such-dir/missing.html");
        let url = format!("file://{}", missing.display());
        let mut doc = crate::parse_html(&format!("<body style='margin:0'><object id=o data='{url}'>\
            <span id=fb>fallback</span></object><iframe id=i src='{url}'></iframe>"));
        let id = doc.get_element_by_id("o").unwrap();
        let frame = doc.get_element_by_id("i").unwrap();
        let loads = count_events(&mut doc, id, "load");
        let errors = count_events(&mut doc, id, "error");
        let frame_loads = count_events(&mut doc, frame, "load");
        let mut view = BrowserView::new(640.0, 400.0, Default::default());
        view.attach_document(crate::browser::BrowserDocument::new(doc));
        poll_until(&mut view, |view| view.embedded_views.get(&id).is_some_and(|child| child.object_failed)
            && frame_loads.load(std::sync::atomic::Ordering::Relaxed) > 0);
        assert_eq!(errors.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(frame_loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        let doc = view.document().unwrap();
        let object = doc.get_node(id).unwrap();
        assert!(object.resource_load_failed() && !object.is_atomic_inline_replaced());
        assert!(!object.suppresses_rendered_children() && !object.rendered_children().is_empty(),
            "the fallback renders");
        assert!(doc.get_node(frame).unwrap().is_frame_like_replaced(), "the iframe does not fall back");
        drop(doc);
        assert!(view.embedded_views[&frame].view.document().is_some(), "the iframe shows a page");
    }

    #[test]
    fn typed_svg_object_loads_its_own_document_resources() {
        let dir = std::env::temp_dir().join(format!("webcore-svg-object-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("resource.svg");
        std::fs::write(&page, "<svg id='svg-root' xmlns='http://www.w3.org/2000/svg' width='40' height='40'><style>svg { background-image: url(fill.png) }</style></svg>").unwrap();
        let mut tile = Pixmap::new(2, 2).unwrap();
        tile.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
        tile.save_png(dir.join("fill.png")).unwrap();
        let markup = format!(
            "<body style='margin:0;background:red'>
             <object id=o width=40 height=40 style='position:absolute;left:40px;top:0' type='image/svg+xml' data='file://{}'></object>
             <object id=missing type='image/svg+xml' data='file://{}'>Fallback</object>",
            page.display(),
            dir.join("missing.svg").display(),
        );
        let index = dir.join("index.html");
        std::fs::write(&index, markup).unwrap();
        let mut view = BrowserView::new(320.0, 200.0, Default::default());
        view.navigate(format!("file://{}", index.display()));
        poll_until(&mut view, |view| !view.loading && view.document().is_some_and(|doc|
            doc.get_element_by_id("missing").is_some()));
        let (object, missing) = {
            let doc = view.document().unwrap();
            (doc.get_element_by_id("o").unwrap(), doc.get_element_by_id("missing").unwrap())
        };
        let mut pixels = Pixmap::new(320, 200).unwrap();
        poll_until(&mut view, |view| {
            let missing_failed = view.document().is_some_and(|doc| {
                doc.get_node(missing).is_some_and(|node| node.resource_load_failed())
            });
            view.paint_into(&mut pixels, 0, 0, 1.0);
            missing_failed && pixels.pixel(60, 20).is_some_and(|pixel| pixel.blue() == 255)
        });
        let rgb = |x| {
            let pixel = pixels.pixel(x, 20).unwrap();
            [pixel.red(), pixel.green(), pixel.blue()]
        };
        let doc = view.document().unwrap();
        let fallback = doc.get_node(missing).unwrap();
        assert!(fallback.resource_load_failed() && !fallback.suppresses_rendered_children(),
            "a missing SVG resource must show object fallback");
        drop(doc);
        let child = view.embedded_views[&object].view.document().unwrap();
        let root = child.get_element_by_id("svg-root").unwrap();
        assert_eq!(child.document_element(), Some(root));
        assert!(child.get_node(root).unwrap().has_background_image(None),
            "the SVG document must load its stylesheet resource");
        assert_eq!(rgb(20), [255, 0, 0]);
        assert_eq!(rgb(60), [0, 0, 255], "the object paints its document's CSS background");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn iframe_history_traverses_child_without_changing_parent_url() {
        let mut view = parent("<iframe id='child' srcdoc='Child'></iframe>");
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let url = view.url().to_string();
        view.set_history_entry(1);
        view.embedded_views
            .get_mut(&id)
            .unwrap()
            .view
            .navigate("about:srcdoc#one".into());
        view.poll();
        assert!(view.take_document_navigation());
        view.poll();
        view.set_history_entry(2);
        view.embedded_views
            .get_mut(&id)
            .unwrap()
            .view
            .navigate("about:srcdoc#two".into());
        view.poll();
        view.set_history_entry(3);
        view.navigate_history(url.clone(), 2, true);
        assert_eq!(view.embedded_views[&id].view.url(), "about:srcdoc#one");
        view.navigate_history(url.clone(), 1, true);
        assert_eq!(view.embedded_views[&id].view.url(), "about:srcdoc");
        view.navigate_history(url.clone(), 3, true);
        assert_eq!(view.embedded_views[&id].view.url(), "about:srcdoc#two");
        assert_eq!(view.url(), url);
    }

    #[test]
    fn form_blank_target_preserves_post_payload_for_host() {
        let mut view = parent(
            "<base target='_blank'><form id='form' action='/submit' method='post'><input name='message' value='hello world'><button id='submit'>Send</button></form>",
        );
        let button = view
            .document()
            .unwrap()
            .get_element_by_id("submit")
            .unwrap();
        view.handle_activation_target(button, None);
        let (url, options) = view.take_auxiliary_request().unwrap();
        assert_eq!(url, "https://example.test/submit");
        assert_eq!(options.request_method, "POST");
        assert_eq!(
            options.request_body.as_deref(),
            Some(&b"message=hello+world"[..])
        );
        assert!(options.embedding_ancestors.is_empty());
        assert_eq!(view.url(), "https://example.test/index.html");
        let mut doc = view.document_mut().unwrap();
        doc.set_attribute(button, "formtarget", "Panel");
        let form = doc.get_element_by_id("form").unwrap();
        assert_eq!(form_navigation_target(&doc, form, button), "Panel");
    }
}
