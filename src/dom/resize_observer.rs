//! Resize Observer (W3C Resize Observer, ED): the observation bookkeeping
//! and the gather/broadcast steps of HTML §8.1.7.3 "update the rendering"
//! step 16. The callbacks belong to the script host (the replay), which
//! runs the step's loop over these primitives after layout:
//!
//! ```text
//! depth = 0; gather_active_resize_observations(0)
//! while has_active_resize_observations():
//!     for each id in active_resize_observers(): callback(broadcast_resize_observer(id))
//!     depth = the smallest depth broadcast returned; flush layout
//!     gather_active_resize_observations(depth)
//! if has_skipped_resize_observations(): report the loop error (§3.4.7)
//! ```
//!
//! Depth strictly increases each round, so the loop ends; observations
//! skipped because they were not deeper are what the error reports.
//! A document that never observes holds `None` (one pointer).

use crate::types::Document;

/// `ResizeObserverBoxOptions` (§3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeObserverBox {
    ContentBox,
    BorderBox,
    DevicePixelContentBox,
}

impl ResizeObserverBox {
    /// The IDL enumeration value; `None` for an invalid one (a TypeError).
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "content-box" => Some(Self::ContentBox),
            "border-box" => Some(Self::BorderBox),
            "device-pixel-content-box" => Some(Self::DevicePixelContentBox),
            _ => None,
        }
    }
}

/// `ResizeObserverSize` (§3.3): logical sizes in the target's writing mode.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct ResizeObserverSize {
    pub inline_size: f32,
    pub block_size: f32,
}

/// `ResizeObserverEntry` (§3.2).
#[derive(Clone, Debug, PartialEq)]
pub struct ResizeObserverEntry {
    pub target: u32,
    /// `contentRect`: x/y are the padding-left/top, width/height the
    /// content box (CSS pixels).
    pub content_rect: crate::types::Rect,
    pub border_box_size: ResizeObserverSize,
    pub content_box_size: ResizeObserverSize,
    pub device_pixel_content_box_size: ResizeObserverSize,
}

/// `ResizeObservation` (§3.4.4).
#[derive(Clone, Debug)]
struct Observation {
    target: u32,
    observed_box: ResizeObserverBox,
    last_reported: ResizeObserverSize,
}

#[derive(Debug, Default)]
struct Observer {
    id: u32,
    observation_targets: Vec<Observation>,
    /// Indexes into `observation_targets`.
    active_targets: Vec<usize>,
    skipped_targets: Vec<usize>,
}

/// Every `ResizeObserver` of a document (the document's
/// `[[resizeObservers]]` slot, §3.4.1), in creation order.
#[derive(Debug, Default)]
pub struct ResizeObservers {
    next_id: u32,
    observers: Vec<Observer>,
}

impl Document {
    fn resize_observer_mut(&mut self, observer: u32) -> Option<&mut Observer> {
        self.resize_observers.as_mut()?.observers.iter_mut().find(|o| o.id == observer)
    }

    /// `new ResizeObserver(callback)`: a new observer's id.
    pub fn create_resize_observer(&mut self) -> u32 {
        let all = self.resize_observers.get_or_insert_with(Default::default);
        all.next_id += 1;
        let id = all.next_id;
        all.observers.push(Observer { id, ..Default::default() });
        id
    }

    /// `observe(target, options)` (§3.1): a target observed again is
    /// replaced (its box may change), with lastReportedSizes back at 0×0.
    pub fn resize_observer_observe(&mut self, observer: u32, target: u32, observed_box: ResizeObserverBox) {
        let Some(o) = self.resize_observer_mut(observer) else { return };
        o.observation_targets.retain(|obs| obs.target != target);
        o.observation_targets.push(Observation { target, observed_box, last_reported: ResizeObserverSize::default() });
        o.active_targets.clear();
        o.skipped_targets.clear();
    }

    /// `unobserve(target)`.
    pub fn resize_observer_unobserve(&mut self, observer: u32, target: u32) {
        let Some(o) = self.resize_observer_mut(observer) else { return };
        o.observation_targets.retain(|obs| obs.target != target);
        o.active_targets.clear();
        o.skipped_targets.clear();
    }

    /// `disconnect()`: clears the observation, active and skipped targets.
    pub fn resize_observer_disconnect(&mut self, observer: u32) {
        let Some(o) = self.resize_observer_mut(observer) else { return };
        o.observation_targets.clear();
        o.active_targets.clear();
        o.skipped_targets.clear();
    }

    /// The target's shadow-including depth (§3.4.6 "calculate depth for node").
    fn resize_observation_depth(&self, target: u32) -> usize {
        let mut depth = 0;
        let mut current = target;
        loop {
            let parent = self.parent_node(current);
            let next = if parent != 0 && !crate::dom::events::is_document_target(parent) && self.node_type(parent) != 11 {
                parent
            } else if let Some(host) = self.arena.shadow_host_of(crate::dom::arena::NodeId(current)) {
                host.0
            } else {
                break;
            };
            depth += 1;
            current = next;
        }
        depth
    }

    /// Whether `id` is being rendered (connected, has a box: not
    /// `display: contents`, no `display: none` on it or an ancestor).
    fn resize_target_rendered(&self, id: u32) -> bool {
        if !self.is_connected(id) { return false; }
        let Some(node) = self.find_webcore(id) else { return false };
        if node.used_display() == crate::types::Display::Contents { return false; }
        let mut ancestor = Some(id);
        while let Some(current) = ancestor {
            if self.find_webcore(current).is_some_and(|node| node.used_display() == crate::types::Display::None) {
                return false;
            }
            ancestor = self.parent_element(current);
        }
        true
    }

    /// §3.4.6 "calculate box size", all three boxes plus `contentRect`,
    /// in unzoomed CSS pixels (css-viewport-1 §5, as `offsetWidth`).
    /// A target that is not being rendered measures 0×0.
    fn resize_observer_measure(&self, target: u32) -> ResizeObserverEntry {
        let zero = ResizeObserverEntry {
            target,
            content_rect: crate::types::Rect::default(),
            border_box_size: ResizeObserverSize::default(),
            content_box_size: ResizeObserverSize::default(),
            device_pixel_content_box_size: ResizeObserverSize::default(),
        };
        if !self.resize_target_rendered(target) { return zero; }
        let Some(node) = self.find_webcore(target) else { return zero };
        let zoom = crate::css::zoom::effective(&node.style);
        let zoom = if zoom > 0.0 && zoom.is_finite() { zoom } else { 1.0 };
        let layout = &node.layout;
        // The content box excludes the scrollbar gutters (as clientWidth).
        let (gutter_left, gutter_right) = node.scrollbar_gutter_widths();
        let content_w = (layout.content_rect.w - gutter_left - gutter_right).max(0.0) / zoom;
        let content_h = layout.content_rect.h.max(0.0) / zoom;
        let (border_w, border_h) = (layout.border_rect.w.max(0.0) / zoom, layout.border_rect.h.max(0.0) / zoom);
        let vertical = node.style.text.writing_mode != crate::types::WritingMode::HorizontalTB;
        let logical = |w: f32, h: f32| if vertical {
            ResizeObserverSize { inline_size: h, block_size: w }
        } else {
            ResizeObserverSize { inline_size: w, block_size: h }
        };
        let ratio = self.device_pixel_ratio;
        // Device pixels: the content box snapped to the device grid.
        let device = |length: f32| (length * zoom * ratio).round();
        ResizeObserverEntry {
            target,
            content_rect: crate::types::Rect {
                x: (layout.content_rect.x - layout.padding_rect.x) / zoom,
                y: (layout.content_rect.y - layout.padding_rect.y) / zoom,
                w: content_w,
                h: content_h,
            },
            border_box_size: logical(border_w, border_h),
            content_box_size: logical(content_w, content_h),
            device_pixel_content_box_size: logical(device(content_w), device(content_h)),
        }
    }

    fn observed_size(entry: &ResizeObserverEntry, observed_box: ResizeObserverBox) -> ResizeObserverSize {
        match observed_box {
            ResizeObserverBox::ContentBox => entry.content_box_size,
            ResizeObserverBox::BorderBox => entry.border_box_size,
            ResizeObserverBox::DevicePixelContentBox => entry.device_pixel_content_box_size,
        }
    }

    /// §3.4.2 "gather active resize observations at depth": an observation
    /// whose size changed is active when its target is deeper than `depth`,
    /// skipped otherwise. Callers flush layout first.
    pub fn gather_active_resize_observations(&mut self, depth: usize) {
        let Some(all) = self.resize_observers.as_ref() else { return };
        let mut found = Vec::new();
        for o in &all.observers {
            let (mut active, mut skipped) = (Vec::new(), Vec::new());
            for (index, obs) in o.observation_targets.iter().enumerate() {
                let entry = self.resize_observer_measure(obs.target);
                if Self::observed_size(&entry, obs.observed_box) == obs.last_reported { continue; }
                if self.resize_observation_depth(obs.target) > depth { active.push(index) } else { skipped.push(index) }
            }
            found.push((active, skipped));
        }
        let Some(all) = self.resize_observers.as_mut() else { return };
        for (o, (active, skipped)) in all.observers.iter_mut().zip(found) {
            o.active_targets = active;
            o.skipped_targets = skipped;
        }
    }

    /// §3.4.3 "has active resize observations".
    pub fn has_active_resize_observations(&self) -> bool {
        self.resize_observers.as_ref().is_some_and(|all| all.observers.iter().any(|o| !o.active_targets.is_empty()))
    }

    /// §3.4.4 "has skipped resize observations".
    pub fn has_skipped_resize_observations(&self) -> bool {
        self.resize_observers.as_ref().is_some_and(|all| all.observers.iter().any(|o| !o.skipped_targets.is_empty()))
    }

    /// The observers with active targets, in creation order (§3.4.5 step 2).
    pub fn active_resize_observers(&self) -> Vec<u32> {
        self.resize_observers.as_ref().map_or_else(Vec::new, |all| all.observers.iter()
            .filter(|o| !o.active_targets.is_empty()).map(|o| o.id).collect())
    }

    /// §3.4.5 "broadcast active resize observations" for one observer: its
    /// entries (measured now, so an earlier observer's callback is seen),
    /// each observation's lastReportedSizes updated, the active list
    /// cleared, and the shallowest depth among its targets. The caller
    /// invokes the callback with the entries; `None` when nothing is active.
    pub fn broadcast_resize_observer(&mut self, observer: u32) -> Option<(Vec<ResizeObserverEntry>, usize)> {
        let o = self.resize_observers.as_ref()?.observers.iter().find(|o| o.id == observer)?;
        if o.active_targets.is_empty() { return None; }
        let active: Vec<(usize, u32, ResizeObserverBox)> = o.active_targets.iter()
            .filter_map(|index| o.observation_targets.get(*index).map(|obs| (*index, obs.target, obs.observed_box)))
            .collect();
        let mut entries = Vec::new();
        let mut shallowest = usize::MAX;
        let mut reported = Vec::new();
        for (index, target, observed_box) in active {
            let entry = self.resize_observer_measure(target);
            reported.push((index, Self::observed_size(&entry, observed_box)));
            shallowest = shallowest.min(self.resize_observation_depth(target));
            entries.push(entry);
        }
        let o = self.resize_observer_mut(observer)?;
        for (index, size) in reported {
            if let Some(obs) = o.observation_targets.get_mut(index) { obs.last_reported = size; }
        }
        o.active_targets.clear();
        Some((entries, shallowest))
    }
}
