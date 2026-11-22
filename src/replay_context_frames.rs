use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    path::Path,
    rc::{Rc, Weak},
};

use baby_js::{Value, Vm};

use crate::{script_replay::load_page_script_sources_at, types::Document};
use crate::replay_runner::{FrameAccessOrigin, FrameLocationNavigation};

use super::{DocumentRuntime, FrameDoc, FrameScriptPage, FrameTaskLoader, MAX_TASKS, Realm, RealmContext, ScheduledTask};

#[path = "replay_popup_registry.rs"]
mod popup_registry;
#[path = "replay_popup_driver.rs"]
mod popup_driver;

use popup_registry::{FIRST_POPUP, PopupNavigation, PopupRegistry, same_document_origin};
pub(super) use popup_driver::PopupDriver;

#[derive(Default)]
struct BrowsingContexts {
    origins: RefCell<BTreeMap<u32, String>>,
    popups: RefCell<PopupRegistry>,
    root_global: RefCell<Option<Value>>,
    popup_opener_url: RefCell<Option<String>>,
    messages: RefCell<VecDeque<WindowMessage>>,
    broadcasts: RefCell<BroadcastChannels>,
    local_corpus: RefCell<Option<std::path::PathBuf>>,
    active_children: RefCell<BTreeMap<u32, ActiveChild>>,
    initial_children: RefCell<BTreeMap<u32, RegisteredChild>>,
    child_navigations: RefCell<BTreeMap<u32, ChildNavigation>>,
    resource_wakeups: super::svg_use::Wakeups,
    document_generation: std::cell::Cell<u32>,
    exposed_children: RefCell<BTreeMap<u32, Rc<RefCell<FrameDoc>>>>,
}

struct RegisteredChild {
    frame: Rc<RefCell<FrameDoc>>,
    page: FrameScriptPage,
    timeline_time: Rc<Cell<u64>>,
}

struct ActiveChild {
    owner: u32,
    source: String,
    origin: crate::replay_runner::FrameAccessOrigin,
    generation: u32,
    frame: std::rc::Weak<RefCell<FrameDoc>>,
    timeline_time: Rc<Cell<u64>>,
    hosted_global: Option<Value>,
    hosted_listener_endpoint: Option<Value>,
}

impl ActiveChild {
    fn same_origin_with(&self, parent_url: Option<&str>, local_corpus: Option<&Path>) -> bool {
        match &self.origin {
            FrameAccessOrigin::Inherited => true,
            FrameAccessOrigin::Local(path) => local_corpus.is_some_and(|root| path.starts_with(root)),
            FrameAccessOrigin::Http(origin) => origin != "null" && origin == &web_origin(parent_url),
            FrameAccessOrigin::Opaque => false,
        }
    }
}

struct ChildNavigation {
    generation: u32,
    request: FrameLocationNavigation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PointerChild {
    window: u32,
    generation: u32,
}

#[derive(Default)]
struct BroadcastChannels {
    next_id: u32,
    endpoints: BTreeMap<u32, BroadcastEndpoint>,
}

struct BroadcastEndpoint {
    realm: Weak<()>,
    window: u32,
    origin: BroadcastOrigin,
    name: Vec<u16>,
}

#[derive(PartialEq, Eq)]
enum BroadcastOrigin {
    Tuple(String),
    LocalCorpus,
    RootOpaque,
    Opaque,
}

impl BroadcastOrigin {
    fn serialized(&self) -> &str {
        match self {
            Self::Tuple(origin) => origin,
            _ => "null",
        }
    }
}

#[derive(Default)]
pub(super) struct Window {
    id: u32,
    url: Option<String>,
    contexts: Rc<BrowsingContexts>,
    timeline_time: Rc<Cell<u64>>,
    popup_generation: u32,
    broadcast_realm: Rc<()>,
}

pub(super) struct WindowMessage {
    source: u32,
    target: u32,
    data: Value,
    encoded: bool,
    origin: String,
    expected_origin: Option<String>,
    broadcast_channel: Option<u32>,
}

impl WindowMessage {
    fn matches_receiver(&self, url: &str) -> bool {
        self.expected_origin.as_ref().is_none_or(|expected| {
            web_origin(Some(url)) == *expected
        })
    }
}

fn web_origin(url: Option<&str>) -> String {
    url.and_then(|url| reqwest::Url::parse(url).ok())
        .map_or_else(|| "null".into(), |url| url.origin().ascii_serialization())
}

impl Window {
    pub(super) fn id(&self) -> u32 {
        self.id
    }

    fn for_popup(opener: &Self, id: u32, generation: u32) -> Self {
        Self {
            id, url: None, contexts: opener.contexts.clone(), popup_generation: generation,
            timeline_time: Rc::new(Cell::new(0)),
            broadcast_realm: Rc::new(()),
        }
    }

    pub(super) fn is_popup(&self) -> bool {
        self.popup_generation != 0
    }

    pub(super) fn is_child(&self) -> bool {
        self.id != 0 && !self.is_popup()
    }

    pub(super) fn has_popup_support(&self) -> bool {
        self.contexts.popups.borrow().is_enabled()
    }

    pub(super) fn popup_opener(&self) -> Option<u32> {
        self.contexts.popups.borrow().owner(self.id, self.popup_generation)
    }

    pub(super) fn open_popup(&self, href: &str, noopener: bool) -> Result<Option<u32>, &'static str> {
        if self.id != 0 || href.is_empty() { return Err("NotSupportedError"); }
        self.contexts.popups.borrow_mut().open(self.id, self.url(), href, noopener)
    }

    pub(super) fn navigate_popup(&self, location: &str, href: Option<&str>) -> Result<(), &'static str> {
        let kind = if href.is_some() { PopupNavigation::Replace } else { PopupNavigation::Reload };
        self.contexts.popups.borrow_mut().navigate(self.id, self.popup_generation, location, href, kind)
    }

    pub(super) fn push_popup(&self, location: &str, href: &str) -> Result<(), &'static str> {
        self.contexts.popups.borrow_mut().navigate(self.id, self.popup_generation, location, Some(href), PopupNavigation::Push)
    }

    pub(super) fn navigate_child(&self, base: &str, href: &str) {
        let children = self.contexts.active_children.borrow();
        let Some(child) = children.get(&self.id).filter(|child|
            Rc::ptr_eq(&child.timeline_time, &self.timeline_time)) else { return; };
        let local_source = match &child.origin {
            FrameAccessOrigin::Local(path) => Some(path.clone()),
            FrameAccessOrigin::Inherited => self.contexts.popup_opener_url.borrow().as_deref()
                .and_then(|url| reqwest::Url::parse(url).ok()).and_then(|url| url.to_file_path().ok()),
            _ => None,
        };
        self.queue_child_navigation(self.id, child,
            FrameLocationNavigation { base: base.into(), href: href.into(), local_source });
    }

    pub(super) fn navigate_owned_child(&self, parent: &Document, target: u32, base: &str, href: &str)
        -> Result<(), &'static str> {
        let child = self.current_child(parent, target)?;
        reqwest::Url::parse(base).and_then(|url| url.join(href)).map_err(|_| "SyntaxError")?;
        let local_source = reqwest::Url::parse(self.url()).ok().and_then(|url| url.to_file_path().ok());
        self.queue_child_navigation(target, &child,
            FrameLocationNavigation { base: base.into(), href: href.into(), local_source });
        Ok(())
    }

    fn queue_child_navigation(&self, target: u32, child: &ActiveChild, request: FrameLocationNavigation) {
        self.contexts.child_navigations.borrow_mut().insert(target, ChildNavigation {
            generation: child.generation,
            request,
        });
    }

    pub(super) fn close_popup(&self, id: u32) {
        if self.id == 0 || self.id == id {
            self.contexts.popups.borrow_mut().close(id);
        }
    }

    pub(super) fn popup_closed(&self, id: u32) -> bool {
        id >= FIRST_POPUP && self.contexts.popups.borrow().closed(id)
    }

    pub(super) fn frame_parent_global(&self) -> Option<Value> {
        if !self.is_child() { return None; }
        let children = self.contexts.active_children.borrow();
        let child = children.get(&self.id)?;
        if !Rc::ptr_eq(&child.timeline_time, &self.timeline_time)
            || child.hosted_global.is_none()
            || !child.same_origin_with(
                self.contexts.popup_opener_url.borrow().as_deref(),
                self.contexts.local_corpus.borrow().as_deref(),
            )
        {
            return None;
        }
        self.contexts.root_global.borrow().clone()
    }

    pub(super) fn popup_opener_global(&self) -> Option<Value> {
        if self.popup_opener() != Some(0) {
            return None;
        }
        let source = reqwest::Url::parse(self.url()).ok()?;
        let opener = self.contexts.popup_opener_url.borrow();
        let opener = reqwest::Url::parse(opener.as_deref()?).ok()?;
        if !same_document_origin(&opener, &source, self.contexts.local_corpus.borrow().as_deref()) {
            return None;
        }
        self.contexts.root_global.borrow().clone()
    }

    pub(super) fn set_timeline_time(&self, time: u64) {
        self.timeline_time.set(time);
    }

    pub(super) fn timeline_time(&self) -> u64 {
        self.timeline_time.get()
    }

    pub(super) fn set_url(&mut self, url: Option<String>) {
        if self.id == 0 {
            self.contexts.popup_opener_url.replace(url.clone());
        }
        let origin = if self.id != 0 && url.as_deref() == Some("about:blank")
            && self.contexts.active_children.borrow().get(&self.id)
                .is_some_and(|child| matches!(child.origin, crate::replay_runner::FrameAccessOrigin::Inherited))
        {
            self.contexts.origins.borrow().get(&0).cloned().unwrap_or_else(|| "null".into())
        } else {
            web_origin(url.as_deref())
        };
        self.contexts.origins.borrow_mut().insert(self.id, origin);
        self.url = url;
    }

    pub(super) fn stylesheet_resource_scope(&self) -> (Option<std::path::PathBuf>, Option<String>) {
        match self.broadcast_origin() {
            BroadcastOrigin::LocalCorpus => (self.contexts.local_corpus.borrow().clone(), None),
            BroadcastOrigin::Tuple(origin) => (None, Some(origin)),
            _ => (None, None),
        }
    }

    pub(super) fn svg_use_origin(&self) -> Option<String> {
        use crate::replay_runner::FrameAccessOrigin;
        if self.id != 0 && !self.is_popup() {
            let children = self.contexts.active_children.borrow();
            if !matches!(children.get(&self.id)?.origin, FrameAccessOrigin::Inherited | FrameAccessOrigin::Http(_)) {
                return None;
            }
        }
        let url = reqwest::Url::parse(self.url()).ok().filter(crate::replay_runner::is_wpt_http_url)?;
        Some(url.origin().ascii_serialization())
    }

    /// Availability reuse for a directly committed, known HTTP origin.
    /// An inherited document can have a distinct resolution base.
    pub(super) fn available_image_origin(&self) -> Option<String> {
        if self.id == 0 || self.is_popup() { return self.svg_use_origin(); }
        match &self.contexts.active_children.borrow().get(&self.id)?.origin {
            crate::replay_runner::FrameAccessOrigin::Http(origin) => Some(origin.clone()),
            _ => None,
        }
    }

    pub(super) fn resource_wakeup(&self) -> std::sync::mpsc::SyncSender<()> {
        self.contexts.resource_wakeups.sender()
    }

    pub(super) fn wait_for_resource_wakeup(&self, timeout: std::time::Duration) -> bool {
        self.contexts.resource_wakeups.wait(timeout)
    }

    pub(super) fn url(&self) -> &str {
        self.url.as_deref().unwrap_or("about:blank")
    }

    pub(super) fn child_owners<'a>(&self, parent: &'a Document) -> impl Iterator<Item = u32> + 'a {
        let elements = if self.id == 0 { parent.get_elements_by_tag_name("*") } else { Vec::new() };
        elements.into_iter().filter(|&id| {
            matches!(parent.tag_name(id), Some("iframe" | "frame"))
                && parent.namespace_uri(id).as_deref() == Some("http://www.w3.org/1999/xhtml")
        })
    }

    pub(super) fn frame_id(&self, element: u32) -> Option<u32> {
        if self.id != 0 {
            return None;
        }
        let id = element.checked_add(1).filter(|id| *id < FIRST_POPUP)?;
        self.contexts
            .origins
            .borrow_mut()
            .entry(id)
            .or_insert_with(|| web_origin(self.url.as_deref()));
        Some(id)
    }

    /// A local replay page can inspect only documents read from the same
    /// canonical WPT corpus. Opaque URL origins never compare by their string.
    pub(super) fn set_local_corpus(&self, wpt_root: &Path) {
        *self.contexts.local_corpus.borrow_mut() = (|| {
            let root = wpt_root.canonicalize().ok()?;
            let page = reqwest::Url::parse(self.url()).ok()?.to_file_path().ok()?.canonicalize().ok()?;
            page.starts_with(&root).then_some(root)
        })();
    }

    fn register_child(&self, window: u32, page: &FrameScriptPage, source: &str,
        frame: Option<&Rc<RefCell<FrameDoc>>>) -> Result<Rc<Cell<u64>>, String> {
        let generation = self.contexts.document_generation.get().checked_add(1)
            .ok_or("frame document generation exhausted")?;
        self.contexts.document_generation.set(generation);
        let timeline_time = Rc::new(Cell::new(0));
        self.contexts.active_children.borrow_mut().insert(window, ActiveChild {
            owner: page.owner,
            source: source.to_owned(),
            origin: page.access_origin.clone(),
            generation,
            frame: frame.map(Rc::downgrade).unwrap_or_default(),
            timeline_time: timeline_time.clone(),
            hosted_global: None,
            hosted_listener_endpoint: None,
        });
        Ok(timeline_time)
    }

    pub(super) fn prepare_initial_frame(&self, parent: &Document, owner: u32) -> Result<bool, String> {
        use crate::replay_runner::FrameAccessOrigin;

        if self.id != 0 || !parent.is_connected(owner)
            || !matches!(parent.tag_name(owner), Some("iframe" | "frame"))
            || parent.namespace_uri(owner).as_deref() != Some("http://www.w3.org/1999/xhtml")
            || parent.has_attribute(owner, "srcdoc")
        {
            return Ok(false);
        }
        let source = crate::script_replay::frame_source(parent, owner);
        if !source.is_empty() && !source.eq_ignore_ascii_case("about:blank") {
            return Ok(false);
        }
        let id = self.frame_id(owner).ok_or("invalid initial child window")?;
        if self.contexts.active_children.borrow().contains_key(&id) {
            return Ok(false);
        }
        let sandboxed = parent.get_attribute(owner, "sandbox").is_some_and(|tokens|
            !tokens.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("allow-same-origin")));
        let page = FrameScriptPage {
            owner,
            html: String::new(),
            directory: reqwest::Url::parse(&parent.base_url).ok()
                .and_then(|url| url.to_file_path().ok()).unwrap_or_default(),
            document_url: reqwest::Url::parse("about:blank").ok(),
            access_origin: if sandboxed { FrameAccessOrigin::Opaque } else { FrameAccessOrigin::Inherited },
        };
        let (width, height) = parent.get_node(owner).map_or((300.0, 150.0), |node| {
            let rect = node.layout.content_rect;
            if rect.w >= 1.0 && rect.h >= 1.0 { (rect.w, rect.h) } else { (300.0, 150.0) }
        });
        let mut renderer = crate::Renderer::new();
        renderer.set_canvas_background(tiny_skia::Color::TRANSPARENT);
        let mut doc = renderer.load_html_with_base(
            "<!doctype html><html><head></head><body></body></html>", &parent.base_url, width, height);
        doc.navigation_url = Some("about:blank".into());
        let frame = Rc::new(RefCell::new(FrameDoc { iframe: owner, source, doc, renderer }));
        let timeline_time = self.register_child(id, &page, &frame.borrow().source, Some(&frame))?;
        self.contexts.initial_children.borrow_mut().insert(owner, RegisteredChild { frame, page, timeline_time });
        Ok(true)
    }

    pub(super) fn retire_disconnected_child_documents(&self, parent: &Document) {
        if self.id != 0 { return; }
        let mut active = self.contexts.active_children.borrow_mut();
        if active.is_empty() { return; }
        active.retain(|_, child| parent.is_connected(child.owner));
        self.contexts.initial_children.borrow_mut().retain(|owner, _| parent.is_connected(*owner));
    }

    pub(super) fn is_active_child_document(&self, parent: &Document, generation: u32) -> bool {
        self.contexts.active_children.borrow().values().any(|child|
            child.generation == generation && parent.is_connected(child.owner))
    }

    fn current_child(&self, parent: &Document, target: u32)
        -> Result<std::cell::Ref<'_, ActiveChild>, &'static str> {
        if self.id != 0 { return Err("SecurityError"); }
        let active = std::cell::Ref::filter_map(self.contexts.active_children.borrow(),
            |children| children.get(&target)).map_err(|_| "InvalidStateError")?;
        if !parent.is_connected(active.owner)
            || crate::script_replay::frame_source(parent, active.owner) != active.source
        {
            return Err("InvalidStateError");
        }
        Ok(active)
    }

    fn accessible_child(&self, parent: &Document, target: u32)
        -> Result<std::cell::Ref<'_, ActiveChild>, &'static str> {
        let active = self.current_child(parent, target)?;
        if !active.same_origin_with(Some(self.url()), self.contexts.local_corpus.borrow().as_deref()) {
            return Err("SecurityError");
        }
        Ok(active)
    }

    pub(super) fn pointer_child_at(&self, parent: &Document, point: (f32, f32)) -> Option<(PointerChild, (f32, f32))> {
        let active = self.contexts.active_children.borrow();
        if self.id != 0 || active.is_empty() { return None; }
        let owner = parent.viewport_pointer_hit(point.0, point.1)?;
        let window = owner.checked_add(1)?;
        let child = active.get(&window)?;
        let local = parent.embedded_frame_content_point(owner, point)?;
        Some((PointerChild { window, generation: child.generation }, local))
    }

    /// Selects the active frame for native input dispatch.
    /// Script-visible frame handles still use the origin-checked path.
    pub(super) fn pointer_frame(&self, parent: &Document, target: PointerChild) -> Option<Rc<RefCell<FrameDoc>>> {
        if self.id != 0 { return None; }
        let active = self.contexts.active_children.borrow();
        let child = active.get(&target.window)?;
        if child.generation != target.generation || !parent.is_connected(child.owner)
            || crate::script_replay::frame_source(parent, child.owner) != child.source
        {
            return None;
        }
        child.frame.upgrade()
    }

    pub(super) fn hosted_child_global(&self, parent: &Document, target: u32) -> Result<Option<Value>, &'static str> {
        self.accessible_child(parent, target).map(|child| child.hosted_global.clone())
    }

    pub(super) fn with_accessible_child<R>(&self, parent: &Document, target: u32,
        run: impl FnOnce(&mut FrameDoc) -> R,
    ) -> Result<R, &'static str> {
        let child = self.accessible_child(parent, target)?;
        let frame = child.frame.upgrade().ok_or("InvalidStateError")?;
        drop(child);
        let mut frame = frame.try_borrow_mut().map_err(|_| "InvalidStateError")?;
        Ok(run(&mut frame))
    }

    pub(super) fn reloadable_frame(&self, parent: &Document, window: u32) -> Result<u32, &'static str> {
        self.accessible_child(parent, window).map(|child| child.owner)
    }

    /// The current getter authorizes the real child's loaded origin. Retain
    /// only documents the page actually exposed, including handles held over
    /// a subsequent navigation, until this Replay page finishes.
    pub(super) fn expose_iframe_document(&self, parent: &Document, owner: u32) -> Option<u32> {
        let target = owner.checked_add(1)?;
        self.expose_frame_window_document(parent, target).ok()
    }

    pub(super) fn expose_frame_window_document(&self, parent: &Document, target: u32) -> Result<u32, &'static str> {
        let child = self.accessible_child(parent, target)?;
        let frame = child.frame.upgrade().ok_or("InvalidStateError")?;
        self.contexts.exposed_children.borrow_mut().entry(child.generation).or_insert(frame);
        Ok(child.generation)
    }

    pub(super) fn with_iframe_document<R>(&self, generation: u32, call: impl FnOnce(&mut FrameDoc) -> R) -> Option<R> {
        if self.id != 0 { return None; }
        let frame = self.contexts.exposed_children.borrow().get(&generation)?.clone();
        let mut frame = frame.try_borrow_mut().ok()?;
        Some(call(&mut frame))
    }

    pub(super) fn iframe_document_window(&self, parent: &Document, generation: u32) -> Option<u32> {
        let target = self.contexts.active_children.borrow().iter()
            .find(|(_, child)| child.generation == generation).map(|(&target, _)| target)?;
        self.accessible_child(parent, target).ok()?;
        Some(target)
    }

    pub(super) fn hosted_iframe_listener_endpoint(
        &self, parent: &Document, generation: u32,
    ) -> Option<Option<Value>> {
        if !self.contexts.exposed_children.borrow().contains_key(&generation) {
            return None;
        }
        let target = self.iframe_document_window(parent, generation)?;
        self.accessible_child(parent, target).ok().map(|child| child.hosted_listener_endpoint.clone())
    }

    pub(super) fn iframe_document_is_borrowed(&self, parent: &Document, generation: u32) -> bool {
        self.iframe_document_window(parent, generation).is_some()
            && self.contexts.exposed_children.borrow().get(&generation)
                .is_some_and(|frame| frame.try_borrow_mut().is_err())
    }

    pub(super) fn iframe_document_timeline_time(&self, parent: &Document, generation: u32) -> Option<u64> {
        let target = self.iframe_document_window(parent, generation)?;
        Some(self.contexts.active_children.borrow().get(&target)?.timeline_time.get())
    }

    pub(super) fn publish_child_frames_for_capture(&self, parent: &mut Document, renderer: &mut super::Renderer) {
        if self.id != 0 { return; }
        let children = self.contexts.active_children.borrow();
        if children.is_empty() { return; }
        super::flush_style(parent, Some(renderer));
        let mut painted = false;
        for child in children.values() {
            if !parent.is_connected(child.owner)
                || crate::script_replay::frame_source(parent, child.owner) != child.source
            {
                continue;
            }
            if let Some(frame) = child.frame.upgrade()
                && let Ok(mut frame) = frame.try_borrow_mut()
            {
                let local = self.contexts.local_corpus.borrow();
                let known_parent = local.is_some() || web_origin(self.url.as_deref()) != "null";
                let allows_svg_reference = known_parent && child.same_origin_with(Some(self.url()), local.as_deref());
                painted |= crate::replay_runner::paint_nested_document(parent, &mut frame, allows_svg_reference);
            }
        }
        if painted { renderer.invalidate_paint_only_display_list(); }
    }

    pub(super) fn release_exposed_iframe_documents(&self) {
        self.contexts.exposed_children.borrow_mut().clear();
    }

    pub(super) fn post(
        &self,
        target: u32,
        data: Value,
        origin: &str,
        encoded: bool,
    ) -> Result<(), &'static str> {
        if target != 0 && !self.contexts.origins.borrow().contains_key(&target) {
            return Err("InvalidStateError");
        }
        let sender = web_origin(self.url.as_deref());
        let origins = self.contexts.origins.borrow();
        let destination = if target == self.id {
            sender.as_str()
        } else {
            origins.get(&target).map_or("null", String::as_str)
        };
        let expected_origin = (origin != "*").then(|| destination.to_owned());
        let deliver = match origin {
            "*" => true,
            "/" => target == self.id || sender != "null" && sender == destination,
            origin => {
                let origin = reqwest::Url::parse(origin)
                    .map_err(|_| "SyntaxError")?
                    .origin()
                    .ascii_serialization();
                origin != "null" && origin == destination
            }
        };
        if !deliver {
            return Ok(());
        }
        if encoded && !matches!(data, Value::String(_)) {
            return Err("DataCloneError");
        }
        match data {
            Value::Undefined
            | Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Utf16String(_)
            | Value::BigInt(_) => {}
            Value::Symbol(_) => return Err("DataCloneError"),
            _ => return Err("NotSupportedError"),
        }
        self.contexts
            .messages
            .borrow_mut()
            .push_back(WindowMessage {
                source: self.id,
                target,
                data,
                encoded,
                origin: sender,
                expected_origin,
                broadcast_channel: None,
            });
        Ok(())
    }

    fn broadcast_origin_for_url(&self, url: Option<&str>, opaque: BroadcastOrigin) -> BroadcastOrigin {
        let Some(url) = url.and_then(|url| reqwest::Url::parse(url).ok()) else { return opaque; };
        if url.scheme() == "file" && same_document_origin(&url, &url, self.contexts.local_corpus.borrow().as_deref()) {
            return BroadcastOrigin::LocalCorpus;
        }
        let origin = url.origin().ascii_serialization();
        if origin != "null" {
            return BroadcastOrigin::Tuple(origin);
        }
        opaque
    }

    fn broadcast_origin(&self) -> BroadcastOrigin {
        if self.id == 0 {
            return self.broadcast_origin_for_url(self.url.as_deref(), BroadcastOrigin::RootOpaque);
        }
        if self.is_popup() {
            return self.broadcast_origin_for_url(self.url.as_deref(), BroadcastOrigin::Opaque);
        }
        use crate::replay_runner::FrameAccessOrigin;
        let children = self.contexts.active_children.borrow();
        match children.get(&self.id).map(|child| &child.origin) {
            Some(FrameAccessOrigin::Inherited) => self.broadcast_origin_for_url(
                self.contexts.popup_opener_url.borrow().as_deref(), BroadcastOrigin::RootOpaque,
            ),
            Some(FrameAccessOrigin::Local(path)) if self.contexts.local_corpus.borrow().as_ref()
                .is_some_and(|root| path.starts_with(root)) => BroadcastOrigin::LocalCorpus,
            Some(FrameAccessOrigin::Http(origin)) if origin != "null" => BroadcastOrigin::Tuple(origin.clone()),
            _ => BroadcastOrigin::Opaque,
        }
    }

    pub(super) fn open_broadcast(&self, name: Vec<u16>) -> Result<u32, &'static str> {
        let mut channels = self.contexts.broadcasts.borrow_mut();
        channels.endpoints.retain(|_, endpoint| endpoint.realm.strong_count() != 0);
        let id = channels.next_id.checked_add(1).ok_or("QuotaExceededError")?;
        channels.next_id = id;
        channels.endpoints.insert(id, BroadcastEndpoint {
            realm: Rc::downgrade(&self.broadcast_realm),
            window: self.id,
            origin: self.broadcast_origin(),
            name,
        });
        Ok(id)
    }

    fn owns_broadcast(&self, endpoint: &BroadcastEndpoint) -> bool {
        endpoint.realm.as_ptr() == Rc::as_ptr(&self.broadcast_realm)
    }

    fn has_broadcast(&self, channel: u32) -> bool {
        self.contexts.broadcasts.borrow().endpoints.get(&channel)
            .is_some_and(|endpoint| self.owns_broadcast(endpoint))
    }

    pub(super) fn close_broadcast(&self, channel: u32) {
        let mut channels = self.contexts.broadcasts.borrow_mut();
        if channels.endpoints.get(&channel).is_some_and(|endpoint| self.owns_broadcast(endpoint)) {
            channels.endpoints.remove(&channel);
        }
    }

    pub(super) fn post_broadcast(&self, channel: u32, data: String) -> Result<(), &'static str> {
        let channels = self.contexts.broadcasts.borrow();
        let source = channels.endpoints.get(&channel)
            .filter(|endpoint| self.owns_broadcast(endpoint)).ok_or("InvalidStateError")?;
        let data = Value::String(data.into());
        let mut queue = self.contexts.messages.borrow_mut();
        for (&id, target) in &channels.endpoints {
            if id == channel || target.realm.strong_count() == 0 || target.name != source.name
                || target.origin != source.origin
                || (source.origin == BroadcastOrigin::Opaque && !target.realm.ptr_eq(&source.realm))
            {
                continue;
            }
            queue.push_back(WindowMessage {
                source: self.id,
                target: target.window,
                data: data.clone(),
                encoded: true,
                origin: source.origin.serialized().to_owned(),
                expected_origin: None,
                broadcast_channel: Some(id),
            });
        }
        Ok(())
    }

    pub(super) fn take_own_message(&self) -> Option<WindowMessage> {
        let mut messages = self.contexts.messages.borrow_mut();
        let index = messages
            .iter()
            .position(|message| message.target == self.id)?;
        messages.remove(index)
    }
}

pub(super) struct Child {
    frame: Rc<RefCell<FrameDoc>>,
    page: FrameScriptPage,
    realm: Realm,
    pending_owner_load: bool,
}

impl Child {
    fn new(
        root: &mut DocumentRuntime<'_>,
        frame: FrameDoc,
        page: FrameScriptPage,
    ) -> Result<Self, String> {
        let id = root.state.window.frame_id(page.owner).ok_or("invalid child window")?;
        let frame = Rc::new(RefCell::new(frame));
        let timeline_time = root.state.window.register_child(id, &page, &frame.borrow().source, Some(&frame))?;
        Self::with_registered_frame(root, id, RegisteredChild { frame, page, timeline_time })
    }

    fn with_registered_frame(root: &mut DocumentRuntime<'_>, id: u32, child: RegisteredChild) -> Result<Self, String> {
        let RegisteredChild { frame, page, timeline_time } = child;
        let epoch = root.state.epoch;
        let clock = root.state.clock.clone();
        let mut realm = {
            let mut frame = frame.borrow_mut();
            let onload = frame.doc.body().and_then(|id| frame.doc.get_attribute(id, "onload"));
            if root.state.window.accessible_child(root.document, id).is_ok() {
                let (realm, global) = root.with_popup_opener(|parent| {
                    let mut realm = Realm::new_hosted(&mut frame.doc, onload.as_deref(), epoch, clock, parent)
                        .map_err(|error| error.to_string())?;
                    let global = realm.hosted_global(parent)?;
                    Ok((realm, global))
                })?;
                let mut children = root.state.window.contexts.active_children.borrow_mut();
                let child = children.get_mut(&id).ok_or("hosted child generation disappeared")?;
                if !Rc::ptr_eq(&timeline_time, &child.timeline_time) {
                    return Err("hosted child generation changed".to_owned());
                }
                child.hosted_global = Some(global);
                child.hosted_listener_endpoint = Some(realm.advance_lifecycle.clone());
                realm
            } else {
                Realm::new(&mut frame.doc, onload.as_deref(), None, epoch, clock)
                    .map_err(|error| error.to_string())?
            }
        };
        realm.window = Window {
            id,
            url: None,
            contexts: root.state.window.contexts.clone(),
            popup_generation: 0,
            timeline_time,
            broadcast_realm: Rc::new(()),
        };
        realm
            .window
            .set_url(page.document_url.as_ref().map(ToString::to_string));
        realm.embedder_scheme = root
            .document
            .get_node(page.owner)
            .map(|node| node.style.text.color_scheme.clone());
        realm.paint_frames = root.state.paint_frames;
        Ok(Self { frame, realm, page, pending_owner_load: false })
    }

    fn with_runtime<R>(&mut self, call: impl FnOnce(&mut DocumentRuntime<'_>) -> R) -> R {
        let mut frame = self.frame.borrow_mut();
        let FrameDoc { doc, renderer, .. } = &mut *frame;
        call(&mut self.realm.bind(doc, Some(renderer)))
    }

    fn with_script_runtime<R>(
        &mut self, root: &mut DocumentRuntime<'_>, run: impl FnOnce(&mut DocumentRuntime<'_>) -> Result<R, String>,
    ) -> Result<R, String> {
        if matches!(self.realm.context, RealmContext::Standalone(_)) {
            return self.with_runtime(run);
        }
        root.with_popup_opener(|opener| {
            let mut frame = self.frame.borrow_mut();
            let FrameDoc { doc, renderer, .. } = &mut *frame;
            let mut runtime = self.realm.bind(doc, Some(renderer));
            runtime.opener_context = Some(opener);
            run(&mut runtime)
        })
    }

    pub(super) fn active_in(&self, parent: &Document) -> bool {
        parent.is_connected(self.page.owner)
            && self.realm.window.contexts.active_children.borrow().get(&self.realm.window.id)
                .is_some_and(|child| Rc::ptr_eq(&child.timeline_time, &self.realm.window.timeline_time))
            && crate::script_replay::frame_source(parent, self.page.owner) == self.frame.borrow().source
    }

    pub(super) fn notify_owner_load(&mut self, root: &mut DocumentRuntime<'_>) {
        let window = &self.realm.window;
        if self.pending_owner_load && self.active_in(root.document)
            && !window.contexts.child_navigations.borrow().contains_key(&window.id)
        {
            self.pending_owner_load = false;
            root.notify_frame_load(self.page.owner);
        }
    }

    pub(super) fn start_at(&mut self, root: &mut DocumentRuntime<'_>, wpt_root: &Path) -> Result<(), String> {
        let scripts = load_page_script_sources_at(
            &self.page.html,
            &self.page.directory,
            wpt_root,
            self.page.document_url.as_ref().filter(|url| crate::replay_runner::is_wpt_http_url(url)),
            |script, path| (script, path),
        )?;
        let time = root.state.tasks.time;
        let directory = self.page.directory.clone();
        let url = self.page.document_url.as_ref().map(ToString::to_string);
        self.with_script_runtime(root, |runtime| {
            runtime.advance_clock(time);
            runtime.run_page_scripts(scripts, &directory, wpt_root, url)?;
            runtime.lifecycle("load")
        })?;
        self.pending_owner_load = true;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<FrameDoc, String> {
        if self.frame.borrow().doc.paint_images().is_some() {
            self.with_runtime(|runtime| runtime.paint());
        }
        let mut frame = Rc::try_unwrap(self.frame)
            .map_err(|_| "frame document still borrowed after Replay".to_owned())?.into_inner();
        self.realm.animations.uninstall(&mut frame.doc);
        Ok(frame)
    }

    pub(super) fn uncaught(&self) -> usize {
        self.realm.uncaught
    }

    pub(super) fn sync_environment(&mut self, parent: &Document) {
        let Some(frame) = parent.get_node(self.page.owner) else {
            return;
        };
        let width = frame.layout.content_rect.w.round();
        let height = frame.layout.content_rect.h.round();
        let mut frame_doc = self.frame.borrow_mut();
        let FrameDoc { doc: document, renderer, .. } = &mut *frame_doc;
        let resized = document.viewport() != (width, height);
        let scheme = &frame.style.text.color_scheme;
        if width < 1.0
            || height < 1.0
            || (!resized && self.realm.embedder_scheme.as_ref() == Some(scheme))
        {
            return;
        }
        let previous = {
            let _scope = self
                .realm
                .embedder_scheme
                .as_deref()
                .map(crate::css::enter_embedded_image_color_scheme);
            crate::css::color_scheme_preference()
        };
        self.realm.embedder_scheme = Some(scheme.clone());
        let _scope = crate::css::enter_embedded_image_color_scheme(scheme);
        crate::css::cascade::mark_layout_subtree_dirty(&mut document.root);
        document.reevaluate_stylesheet_media_on_resize(width, height, previous);
        document.update_computed_style(renderer.layout_engine());
        renderer.invalidate_display_list();
        if resized {
            document.fire_window_event("resize");
        }
    }
}

/// Local corpus documents which the parent may inspect through an SVG object.
/// This borrow is separate from scheduled child realms and expires before the runner paints.
pub(super) struct SvgObjectDocuments<'a> {
    frames: &'a mut [FrameDoc],
    owners: BTreeMap<u32, u32>,
}

impl<'a> SvgObjectDocuments<'a> {
    pub(super) fn new(
        parent: &Document,
        frames: &'a mut [FrameDoc],
        page_url: Option<&str>,
        wpt_root: &Path,
    ) -> Option<Self> {
        if frames.iter().all(|frame| frame.doc.navigation_url.is_none()) { return None; }
        let page = reqwest::Url::parse(page_url?).ok()?.to_file_path().ok()?.canonicalize().ok()?;
        let corpus = wpt_root.canonicalize().ok()?;
        if !page.starts_with(&corpus) { return None; }
        let mut owners = BTreeMap::new();
        for (index, frame) in frames.iter().enumerate() {
            if parent.tag_name(frame.iframe) != Some("object")
                || parent.namespace_uri(frame.iframe).as_deref() != Some("http://www.w3.org/1999/xhtml")
                || frame.doc.document_element().and_then(|root| frame.doc.tag_name(root)) != Some("svg")
            {
                continue;
            }
            let actual_file = frame.doc.navigation_url.as_deref()
                .and_then(|url| reqwest::Url::parse(url).ok())
                .and_then(|url| url.to_file_path().ok());
            if actual_file.is_some_and(|path| path.starts_with(&corpus)) {
                owners.insert(frame.iframe, u32::try_from(index).ok()?);
            }
        }
        (!owners.is_empty()).then_some(Self { frames, owners })
    }

    pub(super) fn current_root(&self, parent: &Document, owner: u32) -> Option<(u32, u32)> {
        let index = *self.owners.get(&owner)?;
        let frame = self.frames.get(index as usize)?;
        if !parent.is_connected(owner) || crate::script_replay::frame_source(parent, owner) != frame.source {
            return None;
        }
        Some((index, frame.doc.document_element()?))
    }

    pub(super) fn document_for_root(&mut self, record: u32, root: u32) -> Option<&mut Document> {
        let frame = self.frames.get_mut(record as usize)?;
        if self.owners.get(&frame.iframe) != Some(&record) || frame.doc.document_element() != Some(root) {
            return None;
        }
        Some(&mut frame.doc)
    }
}

pub(super) fn with_live_child_scopes<T>(children: &mut BTreeMap<u32, Child>, run: impl FnOnce() -> T) -> T {
    fn enter<'a, T>(mut children: impl Iterator<Item = &'a mut Child>, run: impl FnOnce() -> T) -> T {
        if let Some(child) = children.next() {
            child.realm.with_lazy_frame_dispatch(&child.frame, || enter(children, run))
        } else {
            run()
        }
    }
    enter(children.values_mut().filter(|child| matches!(child.realm.context, RealmContext::Hosted(_))), run)
}

pub(super) fn prepare_children(
    root: &mut DocumentRuntime<'_>,
    frames: &mut Vec<FrameDoc>,
    pages: Vec<FrameScriptPage>,
) -> Result<BTreeMap<u32, Child>, String> {
    let mut pages: BTreeMap<_, _> = pages.into_iter().map(|page| (page.owner, page)).collect();
    let mut children = BTreeMap::new();
    for frame in std::mem::take(frames) {
        if let Some(page) = pages.remove(&frame.iframe) {
            let child = Child::new(root, frame, page)?;
            children.insert(child.realm.window.id, child);
        } else {
            frames.push(frame);
        }
    }
    Ok(children)
}

pub(super) fn navigate_pending(
    root: &mut DocumentRuntime<'_>,
    children: &mut BTreeMap<u32, Child>,
    loader: Option<&mut FrameTaskLoader<'_>>,
    wpt_root: &Path,
    retired_errors: &mut usize,
) -> Result<bool, String> {
    let owner = root.state.tasks.frame_loads.pop_first();
    if owner.is_none() && root.state.window.contexts.child_navigations.borrow().is_empty() {
        return Ok(false);
    }
    if root.state.tasks.executed >= MAX_TASKS {
        return Err("page exceeded its task budget".into());
    }
    root.state.tasks.executed += 1;
    let Some(owner) = owner else {
        commit_child_navigation(root, children, loader, wpt_root, retired_errors)?;
        return Ok(true);
    };
    if !root.document.is_connected(owner) {
        return Ok(true);
    }
    super::flush_style(root.document, root.renderer.as_deref_mut());
    let window = &root.state.window;
    window.prepare_initial_frame(root.document, owner)?;
    let initial = window.contexts.initial_children.borrow_mut().remove(&owner);
    let mut next = None;
    if let Some(initial) = initial {
        let id = window.frame_id(owner).ok_or("invalid initial child window")?;
        if initial.frame.borrow().source == crate::script_replay::frame_source(root.document, owner)
            && !root.document.has_attribute(owner, "srcdoc")
        {
            next = Some(Child::with_registered_frame(root, id, initial)?);
        } else {
            window.contexts.active_children.borrow_mut().remove(&id);
        }
    }
    if next.is_none() && let Some((frame, page)) = loader.and_then(|loader| loader(root.document, owner, None)) {
        next = Some(Child::new(root, frame, page)?);
    }
    if let Some(child) = next {
        start_replacement_child(root, children, child, wpt_root, retired_errors)?;
    }
    Ok(true)
}

fn commit_child_navigation(
    root: &mut DocumentRuntime<'_>,
    children: &mut BTreeMap<u32, Child>,
    loader: Option<&mut FrameTaskLoader<'_>>,
    wpt_root: &Path,
    retired_errors: &mut usize,
) -> Result<(), String> {
    let contexts = root.state.window.contexts.clone();
    let Some((id, navigation)) = contexts.child_navigations.borrow_mut().pop_first() else { return Ok(()); };
    let current_generation = contexts.active_children.borrow().get(&id).map(|child| child.generation);
    let Some(child) = children.get_mut(&id).filter(|child| child.active_in(root.document)
        && current_generation == Some(navigation.generation)) else { return Ok(()); };
    super::flush_style(root.document, root.renderer.as_deref_mut());
    let Some((frame, page)) = loader.and_then(|loader|
        loader(root.document, child.page.owner, Some(&navigation.request))) else {
        child.notify_owner_load(root);
        return Ok(());
    };
    let replacement = Child::new(root, frame, page)?;
    start_replacement_child(root, children, replacement, wpt_root, retired_errors)
}

fn start_replacement_child(
    root: &mut DocumentRuntime<'_>,
    children: &mut BTreeMap<u32, Child>,
    mut child: Child,
    wpt_root: &Path,
    retired_errors: &mut usize,
) -> Result<(), String> {
    let id = child.realm.window.id;
    // Requests queued by the outgoing document belong to its generation.
    let contexts = &root.state.window.contexts;
    contexts.messages.borrow_mut().retain(|message| message.target != id);
    contexts.child_navigations.borrow_mut().remove(&id);
    if let Some(previous) = children.remove(&id) {
        *retired_errors += previous.uncaught();
    }
    child.start_at(root, wpt_root)?;
    child.notify_owner_load(root);
    children.insert(id, child);
    Ok(())
}

pub(super) fn run_frame_tasks(
    root: &mut DocumentRuntime<'_>,
    children: &mut BTreeMap<u32, Child>,
    wait_for_capture: bool,
    mut loader: Option<&mut FrameTaskLoader<'_>>,
    wpt_root: &Path,
    retired_errors: &mut usize,
    popups: &mut PopupDriver<'_>,
) -> Result<(), String> {
    let time = children
        .values()
        .map(|child| child.realm.tasks.time)
        .chain(Some(root.state.tasks.time))
        .max()
        .unwrap_or_default();
    root.advance_clock(time);
    for child in children.values_mut() {
        child.with_runtime(|runtime| runtime.advance_clock(time));
    }
    loop {
        if root.state.tasks.root_navigation.is_some() { return Ok(()); }
        if popups.apply_pending(root, wpt_root, retired_errors)? {
            continue;
        }
        if wait_for_capture && !root.waiting_for_capture() {
            return Ok(());
        }
        if navigate_pending(root, children, loader.as_deref_mut(), wpt_root, retired_errors)? {
            continue;
        }
        root.sample_animations();
        popups.sample_animations();
        for child in children
            .values_mut()
            .filter(|child| child.active_in(root.document))
        {
            child.sync_environment(root.document);
            child.with_runtime(|runtime| runtime.sample_animations());
        }

        let queued = root.state.window.contexts.messages.borrow_mut().pop_front();
        if let Some(message) = queued {
            let window = message.target;
            if window == 0 {
                with_live_child_scopes(children, || popups.with_live_scopes(|| root.dispatch_message(message)))?;
            } else if window >= FIRST_POPUP {
                popups.message(root, window, message)?;
            } else if let Some(child) = children
                .get_mut(&window)
                .filter(|child| child.active_in(root.document))
            {
                child.with_script_runtime(root, |runtime| runtime.dispatch_message(message))?;
            }
            continue;
        }

        if with_live_child_scopes(children, || popups.with_live_scopes(|| {
            Ok::<_, String>(root.resolve_animation_promises()? || root.dispatch_native_event()?)
        }))? {
            continue;
        }
        let mut worked = false;
        for child in children.values_mut() {
            if !child.active_in(root.document) { continue; }
            if child.with_script_runtime(root, |runtime| Ok::<_, String>(
                runtime.resolve_animation_promises()? || runtime.dispatch_native_event()?))?
            {
                worked = true;
                break;
            }
        }
        if worked || popups.dispatch_events(root)? {
            continue;
        }

        let capture_pending = root.waiting_for_capture();
        let root_task = root.next_scheduled(capture_pending).map(|task| (0, task));
        let next = root_task
            .into_iter()
            .chain(
                children
                    .iter_mut()
                    .filter(|(_, child)| child.active_in(root.document))
                    .filter_map(|(&id, child)| child.with_runtime(|runtime| runtime.next_scheduled(capture_pending)).map(|task| (id, task))),
            )
            .chain(popups.next_tasks(capture_pending))
            .min_by_key(|(window, task)| (task.time(), *window));
        let deadline = root.state.tasks.resource_deadline(root.document).into_iter()
            .chain(children.values().filter(|child| child.active_in(root.document))
                .filter_map(|child| child.realm.tasks.resource_deadline(&child.frame.borrow().doc)))
            .chain(popups.resource_deadline())
            .min();
        if let Some(deadline) = deadline && root.wait_for_resource(deadline, next.map(|(_, task)| task.time())) {
            continue;
        }
        let Some((window, task)) = next else { return Ok(()); };
        let time = task.time().max(root.state.tasks.time);
        root.advance_clock(time);
        for child in children.values_mut() {
            child.with_runtime(|runtime| runtime.advance_clock(time));
        }
        popups.advance_clock(time);
        if window == 0 {
            with_live_child_scopes(children, || popups.with_live_scopes(|| root.run_scheduled(task)))?;
        } else if window >= FIRST_POPUP {
            popups.run(root, window, task)?;
        } else {
            children
                .get_mut(&window)
                .expect("scheduled child")
                .with_script_runtime(root, |runtime| runtime.run_scheduled(task))?;
        }
    }
}

impl DocumentRuntime<'_> {
    pub(super) fn dispatch_message(&mut self, message: WindowMessage) -> Result<(), String> {
        if message.broadcast_channel.is_some_and(|id| !self.state.window.has_broadcast(id)) {
            return Ok(());
        }
        if self.state.tasks.executed >= MAX_TASKS {
            return Err("page exceeded its task budget".into());
        }
        self.state.tasks.executed += 1;
        let (task, phase) = if message.broadcast_channel.is_some() {
            ("broadcast message", "broadcast-message")
        } else {
            ("window message", "window-message")
        };
        self.state.task.set(task);
        let handler = self.state.advance_lifecycle.clone();
        let result = self.enter(|context| {
            let payload = context.create_array(vec![
                Value::Number(f64::from(message.broadcast_channel.unwrap_or(message.source))),
                message.data,
                Value::String(message.origin.into()),
                Value::Bool(message.encoded),
            ]);
            context.call(
                &handler,
                vec![Value::String(phase.into()), payload],
            )
        });
        self.report(result, task)?;
        self.checkpoint()
    }
}

#[cfg(test)]
mod frame_access_tests {
    #[test]
    fn broadcast_routes_by_name_tuple_and_current_window_generation() {
        use super::{FIRST_POPUP, Window};

        let mut root = Window::default();
        root.set_url(Some("https://source.test/a".into()));
        let mut same = Window::for_popup(&root, FIRST_POPUP, 1);
        same.set_url(Some("https://source.test/b".into()));
        let mut cross = Window::for_popup(&root, FIRST_POPUP + 1, 1);
        cross.set_url(Some("https://source.test:8443/b".into()));
        let open = |window: &Window, name: &str| window.open_broadcast(name.encode_utf16().collect()).unwrap();
        let source = open(&root, "updates");
        let self_peer = open(&root, "updates");
        let same_peer = open(&same, "updates");
        open(&cross, "updates");
        open(&root, "other");

        root.post_broadcast(source, "payload".into()).unwrap();
        root.close_broadcast(source);
        assert_eq!(root.post_broadcast(source, String::new()), Err("InvalidStateError"));
        assert_eq!(root.take_own_message().unwrap().broadcast_channel, Some(self_peer));
        assert!(root.take_own_message().is_none());
        assert!(cross.take_own_message().is_none());
        let message = same.take_own_message().unwrap();
        assert_eq!(message.broadcast_channel, Some(same_peer));
        assert_eq!(message.origin, "https://source.test");
        assert!(same.has_broadcast(same_peer));

        let newer = Window::for_popup(&root, FIRST_POPUP, 2);
        assert!(!newer.has_broadcast(same_peer));
        same.close_broadcast(same_peer);
        assert!(!same.has_broadcast(same_peer));
    }

    #[test]
    fn broadcast_does_not_merge_unrelated_opaque_documents() {
        use super::{FIRST_POPUP, Window};

        let root = Window::default();
        let first = Window::for_popup(&root, FIRST_POPUP, 1);
        let second = Window::for_popup(&root, FIRST_POPUP + 1, 1);
        let name: Vec<u16> = "opaque".encode_utf16().collect();
        let sender = first.open_broadcast(name.clone()).unwrap();
        let peer = first.open_broadcast(name.clone()).unwrap();
        second.open_broadcast(name).unwrap();
        first.post_broadcast(sender, "payload".into()).unwrap();
        let message = first.take_own_message().unwrap();
        assert_eq!(message.broadcast_channel, Some(peer));
        assert_eq!(message.origin, "null");
        assert!(second.take_own_message().is_none());
    }

    #[test]
    fn popup_opener_access_tracks_the_committed_origin_and_generation() {
        let mut root = Window::default();
        root.set_url(Some("https://opener.test/page".into()));
        root.contexts.popups.borrow_mut().enable();
        let global = baby_js::Context::new().get_global("globalThis").unwrap();
        root.contexts.root_global.replace(Some(global));
        let id = root.open_popup("/old", false).unwrap().unwrap();
        let commit = |generation, url| {
            let parsed = reqwest::Url::parse(url).unwrap();
            let generation = root.contexts.popups.borrow_mut().commit(id, generation, parsed).unwrap();
            let mut popup = Window::for_popup(&root, id, generation);
            popup.set_url(Some(url.into()));
            (popup, generation)
        };
        let (old, first) = commit(0, "https://opener.test/old");
        assert!(old.popup_opener_global().is_some());
        let (foreign, second) = commit(first, "https://opener.test:8443/new");
        assert!(old.popup_opener_global().is_none());
        assert!(foreign.popup_opener_global().is_none());
        let (same, _) = commit(second, "https://opener.test/final");
        assert!(same.popup_opener_global().is_some());
        root.close_popup(id);
        assert!(same.popup_opener_global().is_none());
    }

    use super::*;
    use crate::replay_runner::FrameAccessOrigin;

    #[test]
    fn native_pointer_uses_child_content_coordinates_without_exposing_its_document() {
        use super::super::input::Pointer;
        use crate::dom::events::ListenerOptions;
        use std::sync::{Arc, Mutex};

        let mut renderer = crate::Renderer::new();
        let mut parent = renderer.load_html_vp(r#"<!doctype html><style>
            body { margin: 0 }
            #parent-target { position: absolute; left: 4px; top: 7px; width: 30px; height: 24px }
            #clipper { position: absolute; left: 90px; top: 65px; width: 78px; height: 80px; overflow: hidden }
            #cover { position: absolute; left: 143px; top: 75px; width: 16px; height: 22px; z-index: 3 }
            iframe { position: absolute; left: 0; top: 0; width: 130px; height: 90px;
                     border: solid; border-width: 9px 4px 6px 7px }
            </style><button id=parent-target>parent</button><div id=clipper>
            <iframe id=child sandbox src=opaque.html></iframe></div><div id=cover></div>"#,
            400.0, 200.0);
        let owner = parent.get_element_by_id("child").unwrap();
        let parent_target = parent.get_element_by_id("parent-target").unwrap();
        let cover = parent.get_element_by_id("cover").unwrap();
        let window = Window::default();
        let id = window.frame_id(owner).unwrap();
        let page = FrameScriptPage {
            owner, html: String::new(), directory: Default::default(), document_url: None,
            access_origin: FrameAccessOrigin::Opaque,
        };
        let source = crate::script_replay::frame_source(&parent, owner);
        let create_frame = || {
            let mut renderer = crate::Renderer::new();
            let doc = renderer.load_html_vp(r#"<!doctype html><style>body { margin: 0 }
                #target { position: absolute; left: 8px; top: 7px; width: 45px; height: 28px }
                </style><button id=target>child</button>"#, 130.0, 90.0);
            Rc::new(RefCell::new(FrameDoc { iframe: owner, source: source.clone(), doc, renderer }))
        };
        let frame = create_frame();
        let child_target = frame.borrow().doc.get_element_by_id("target").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        for kind in ["pointermove", "mousemove", "mousedown", "pointerdown", "mouseup", "pointerup", "click"] {
            let events = Arc::clone(&events);
            frame.borrow_mut().doc.add_event_listener(child_target, kind, Box::new(move |event, _| {
                assert!(event.is_trusted);
                assert_eq!(event.target, child_target);
                events.lock().unwrap().push((kind, event.client_x, event.client_y, event.button, event.buttons()));
            }), ListenerOptions::default());
        }
        window.register_child(id, &page, &source, Some(&frame)).unwrap();
        assert_eq!(window.expose_frame_window_document(&parent, id), Err("SecurityError"));

        let mut pointer = Pointer::default();
        let point = (90.0 + 7.0 + 17.0, 65.0 + 9.0 + 13.0);
        assert!(window.pointer_child_at(&parent, (92.0, 68.0)).is_none(), "frame border");
        let stacked = (150.0, 87.0);
        assert!(parent.embedded_frame_content_point(owner, stacked).is_some());
        assert_eq!(parent.element_from_point(stacked.0, stacked.1), Some(cover));
        assert!(window.pointer_child_at(&parent, stacked).is_none(), "stacked parent cover");
        let clipped = (170.0, 87.0);
        assert!(parent.embedded_frame_content_point(owner, clipped).is_some());
        assert!(window.pointer_child_at(&parent, clipped).is_none(), "overflow-clipped frame content");
        let (first, local) = window.pointer_child_at(&parent, point).unwrap();
        assert_eq!(local, (17.0, 13.0));
        pointer.move_to(&window, &mut parent, point.0, point.1, None, false).unwrap();
        assert_eq!(frame.borrow().doc.hovered_box, child_target);
        assert_eq!(parent.hovered_box, 0);

        pointer.button(&window, &mut parent, true, 2);
        pointer.button(&window, &mut parent, false, 2);
        let events = events.lock().unwrap();
        assert_eq!(events.iter().map(|event| event.0).collect::<Vec<_>>(),
            ["pointermove", "mousemove", "mousedown", "pointerdown", "mouseup", "pointerup"]);
        assert!(events.iter().all(|event| (event.1, event.2) == local));
        assert_eq!(events[2..].iter().map(|event| (event.3, event.4)).collect::<Vec<_>>(),
            [(2, 2), (2, 2), (2, 0), (2, 0)]);
        drop(events);

        pointer.move_to(&window, &mut parent, 12.0 - point.0, 15.0 - point.1, None, true).unwrap();
        assert_eq!(parent.hovered_box, parent_target, "relative move uses the parent viewport");
        assert_eq!(frame.borrow().doc.hovered_box, 0);

        let latest = create_frame();
        window.register_child(id, &page, &source, Some(&latest)).unwrap();
        assert!(window.pointer_frame(&parent, first).is_none(), "the prior generation cannot receive input");
        pointer.move_to(&window, &mut parent, point.0, point.1, None, false).unwrap();
        assert_eq!(latest.borrow().doc.hovered_box, child_target);
        assert_eq!(frame.borrow().doc.hovered_box, 0);
        assert_eq!(window.expose_frame_window_document(&parent, id), Err("SecurityError"));
        parent.set_attribute(owner, "src", "different.html");
        let (current, _) = window.pointer_child_at(&parent, point).unwrap();
        assert!(window.pointer_frame(&parent, current).is_none(), "the live source must match the registered frame");
    }

    #[test]
    fn parent_location_write_targets_only_the_current_owned_frame() {
        let mut parent = crate::html::parse_html("<iframe id='child' src='child.html'></iframe>");
        let owner = parent.get_element_by_id("child").unwrap();
        let mut window = Window::default();
        let base = "https://same.test/folder/parent.html";
        window.set_url(Some(base.into()));
        let target = window.frame_id(owner).unwrap();
        let page = FrameScriptPage {
            owner,
            html: String::new(),
            directory: std::path::PathBuf::new(),
            document_url: None,
            access_origin: FrameAccessOrigin::Http("https://other.test".into()),
        };
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Err("SecurityError"));
        assert_eq!(window.navigate_owned_child(&parent, target, base, "replacement.html"), Ok(()));
        {
            let navigations = window.contexts.child_navigations.borrow();
            let current = window.current_child(&parent, target).unwrap();
            let navigation = &navigations[&target];
            assert_eq!(navigation.generation, current.generation);
            assert_eq!(navigation.request.base, base);
            assert_eq!(navigation.request.href, "replacement.html");
        }

        let mut other_caller = Window::default();
        other_caller.id = target;
        assert_eq!(other_caller.navigate_owned_child(&parent, target, base, "other.html"), Err("SecurityError"));
        parent.set_attribute(owner, "src", "updated.html");
        assert_eq!(window.navigate_owned_child(&parent, target, base, "stale.html"), Err("InvalidStateError"));
    }

    #[test]
    fn active_frame_access_uses_explicit_origins_and_generation() {
        let mut parent = crate::html::parse_html(r#"<iframe id="child" src="child.html"></iframe>"#);
        let owner = parent.get_element_by_id("child").unwrap();
        let mut window = Window::default();
        let target = window.frame_id(owner).unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/browser/assets");
        let asset = assets.join("webcore.svg").canonicalize().unwrap();
        let url = reqwest::Url::from_file_path(&asset).unwrap();
        window.set_url(Some(url.to_string()));
        window.set_local_corpus(&assets);
        let mut page = FrameScriptPage {
            owner,
            html: String::new(),
            directory: assets,
            document_url: None,
            access_origin: FrameAccessOrigin::Local(asset),
        };
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Ok(owner));
        let first = window.accessible_child(&parent, target).unwrap().generation;

        page.access_origin = FrameAccessOrigin::Local(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml").canonicalize().unwrap());
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Err("SecurityError"));

        page.access_origin = FrameAccessOrigin::Inherited;
        window.register_child(target, &page, "child.html", None).unwrap();
        assert!(window.accessible_child(&parent, target).unwrap().generation > first);
        page.access_origin = FrameAccessOrigin::Opaque;
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Err("SecurityError"));

        window.set_url(Some("https://same.test/page".into()));
        page.access_origin = FrameAccessOrigin::Http("https://same.test".into());
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Ok(owner));
        page.access_origin = FrameAccessOrigin::Http("https://same.test:8443".into());
        window.register_child(target, &page, "child.html", None).unwrap();
        assert_eq!(window.reloadable_frame(&parent, target), Err("SecurityError"));

        page.access_origin = FrameAccessOrigin::Inherited;
        window.register_child(target, &page, "child.html", None).unwrap();
        parent.set_attribute(owner, "src", "other.html");
        assert_eq!(window.reloadable_frame(&parent, target), Err("InvalidStateError"));
    }
}
