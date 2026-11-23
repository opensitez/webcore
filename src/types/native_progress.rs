//! Engine-owned native progress sampling. Paint commands contain samples, not clocks.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{Display, Document, Overflow, Rect, WebCore};

/// UA animation timing, independent of the HTML progress value/position.
pub(crate) const PROGRESS_ANIMATION_PERIOD: Duration = Duration::from_millis(1600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeProgressDocumentEpoch(u64);

impl Default for NativeProgressDocumentEpoch {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressAnimationSample {
    phase: f32,
}

impl ProgressAnimationSample {
    pub(crate) fn at_elapsed(elapsed: Duration) -> Self {
        Self { phase: (elapsed.as_secs_f64() / PROGRESS_ANIMATION_PERIOD.as_secs_f64()).fract() as f32 }
    }

    pub(crate) fn marker_start(self, length: f32) -> f32 {
        let travel = 1.0 - (2.0 * self.phase - 1.0).abs();
        (1.0 - length) * travel
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NativeProgressTick {
    pub epoch: Option<NativeProgressDocumentEpoch>,
    pub reset: bool,
    pub samples: Vec<(u32, Option<ProgressAnimationSample>)>,
    pub damage: Vec<(u32, Rect)>,
}

struct Candidate {
    id: u32,
    path: Vec<usize>,
    started: Option<Instant>,
    sample: Option<ProgressAnimationSample>,
    physical_path: bool,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct NativeProgressDebugSnapshot {
    pub candidates: usize,
    pub scheduled: bool,
    pub samples: Vec<(u32, f32)>,
}

#[derive(Default)]
pub(crate) struct NativeProgressAnimations {
    candidates: Vec<Candidate>,
    discovered: bool,
    deadline: Option<Instant>,
    viewport_overflow_body: Option<u32>,
    reset_pending: bool,
    epoch: NativeProgressDocumentEpoch,
    #[cfg(test)]
    discovery_visits: usize,
}

impl NativeProgressAnimations {
    pub(crate) fn debug_snapshot(&self) -> NativeProgressDebugSnapshot {
        NativeProgressDebugSnapshot {
            candidates: self.candidates.len(),
            scheduled: self.deadline.is_some(),
            samples: self.candidates.iter().filter_map(|candidate|
                candidate.sample.map(|sample| (candidate.id, sample.phase))).collect(),
        }
    }

    pub(crate) fn reset(&mut self) { *self = Self::default(); }

    pub(crate) fn invalidate(&mut self) { self.discovered = false; }

    pub(crate) fn deadline(&self) -> Option<Instant> { self.deadline }

    #[cfg(test)]
    pub(crate) fn discovery_visits_for_test(&self) -> usize { self.discovery_visits }

    /// Called at a layout/publication boundary, never from immutable readiness.
    pub(crate) fn reconcile(&mut self, root: &WebCore) {
        if self.discovered { return; }
        self.viewport_overflow_body = Document::viewport_overflow_body(root);
        let mut previous: HashMap<_, _> = self.candidates.drain(..).map(|c| (c.id, c)).collect();
        let mut path = Vec::new();
        let mut stack = vec![(root, 0usize)];
        while let Some(&(node, next)) = stack.last() {
            if next == 0 {
                #[cfg(test)]
                { self.discovery_visits += 1; }
                if node.tag == "progress" && node.node_id != 0 {
                    let mut candidate = previous.remove(&node.node_id).unwrap_or(Candidate {
                        id: node.node_id, path: Vec::new(), started: None, sample: None, physical_path: false,
                    });
                    candidate.path.clone_from(&path);
                    candidate.physical_path = false;
                    candidate.sample = None;
                    self.candidates.push(candidate);
                }
            }
            if let Some(child) = node.effective_children().get(next) {
                path.push(next);
                stack.last_mut().unwrap().1 += 1;
                stack.push((child, 0));
            } else {
                stack.pop();
                path.pop();
            }
        }
        self.discovered = true;
        self.reset_pending = true;
    }

    pub(crate) fn sample(&mut self, doc: &Document, now: Instant, width: f32, height: f32) -> NativeProgressTick {
        for candidate in &mut self.candidates {
            if candidate_node(&doc.root, candidate).is_some() { continue; }
            if Document::indexed_box_by_id(&doc.root, &doc.node_index, candidate.id).is_some() {
                candidate.path = doc.node_index[&candidate.id].iter().map(|&i| i as usize).collect();
                candidate.physical_path = true;
            } else {
                self.discovered = false;
                break;
            }
        }
        self.reconcile(&doc.root);
        let due = self.deadline.is_none_or(|deadline| now >= deadline);
        let mut tick = NativeProgressTick { epoch: Some(self.epoch),
            reset: std::mem::take(&mut self.reset_pending), ..Default::default() };
        let mut visible = false;
        for candidate in &mut self.candidates {
            if candidate_node(&doc.root, candidate).is_some_and(|node|
                !crate::html::forms::progress_state(|name| node.attributes.get(name).map(String::as_str)).indeterminate)
            {
                candidate.started = None;
                if candidate.sample.take().is_some() { tick.samples.push((candidate.id, None)); }
                continue;
            }
            let Some((_, rect)) = visible_progress(doc, candidate, width, height, self.viewport_overflow_body) else {
                // Hidden/offscreen controls retain their timeline, but no timer.
                if candidate.sample.take().is_some() { tick.samples.push((candidate.id, None)); }
                continue;
            };
            visible = true;
            if due || candidate.sample.is_none() {
                let started = *candidate.started.get_or_insert(now);
                let sample = ProgressAnimationSample::at_elapsed(now.saturating_duration_since(started));
                if candidate.sample != Some(sample) {
                    candidate.sample = Some(sample);
                    tick.samples.push((candidate.id, Some(sample)));
                    tick.damage.push((candidate.id,
                        Rect::new(rect.x + doc.scroll_x, rect.y + doc.scroll_y, rect.w, rect.h)));
                }
            }
        }
        self.deadline = visible.then(|| if due {
            now + crate::scheduling::ANIMATION_FRAME_INTERVAL
        } else { self.deadline.unwrap() });
        tick
    }
}

fn candidate_node<'a>(root: &'a WebCore, candidate: &Candidate) -> Option<&'a WebCore> {
    let mut node = root;
    for &index in &candidate.path {
        node = if candidate.physical_path { node.children.get(index)? }
            else { node.effective_children().get(index)? };
    }
    (node.node_id == candidate.id && node.tag == "progress").then_some(node)
}

fn clips(value: Overflow) -> bool {
    matches!(value, Overflow::Hidden | Overflow::Clip | Overflow::Auto | Overflow::Scroll)
}

fn visible_progress<'a>(doc: &'a Document, candidate: &Candidate, width: f32, height: f32,
    viewport_overflow_body: Option<u32>) -> Option<(&'a WebCore, Rect)> {
    let mut node = &doc.root;
    let mut ancestors = Vec::with_capacity(candidate.path.len());
    for &index in &candidate.path {
        if node.used_display() == Display::None || node.skips_contents() || node.has_css_replacement_image() {
            return None;
        }
        ancestors.push(node);
        node = if candidate.physical_path { node.children.get(index)? }
            else { node.effective_children().get(index)? };
    }
    if node.node_id != candidate.id || node.tag != "progress" || !node.style.text.visibility
        || matches!(node.used_display(), Display::None | Display::Contents)
        || node.style.primitive_appearance() || node.has_css_replacement_image() || node.skips_contents()
    { return None; }
    for ancestor in ancestors.iter().copied().chain(std::iter::once(node)) {
        let opacity = doc.animation_overrides.get(&ancestor.node_id).and_then(|values|
            values.iter().rev().find(|(name, _)| name == "opacity"))
            .and_then(|(_, value)| value.parse::<f32>().ok()).unwrap_or(ancestor.style.effects.opacity);
        if opacity <= 0.0 { return None; }
    }
    // Native controls have one border box: no CSSOM fragment enumeration or
    // subtree search is needed to compute their transformed viewport bounds.
    let rect = super::transformed_rect(node.layout.border_rect, doc.client_rect_transform(node.node_id)?);
    let mut left = rect.x.max(0.0);
    let mut top = rect.y.max(0.0);
    let mut right = rect.right().min(width);
    let mut bottom = rect.bottom().min(height);
    let mut out_of_flow = match node.style.box_.position {
        super::Position::Fixed | super::Position::Absolute => Some(node.style.box_.position),
        _ => None,
    };
    for ancestor in ancestors.into_iter().rev() {
        if match out_of_flow {
            Some(super::Position::Fixed) => crate::layout::establishes_fixed_positioned_containing_block(ancestor),
            Some(super::Position::Absolute) => crate::layout::establishes_positioned_containing_block(ancestor),
            _ => false,
        } { out_of_flow = None; }
        let (x, y) = ancestor.used_overflow();
        if out_of_flow.is_none() && (clips(x) || clips(y))
            && !ancestor.layout.is_document_element && Some(ancestor.node_id) != viewport_overflow_body
        {
            let root_font = doc.root_font_px();
            let font = ancestor.style.font_size_px(root_font, root_font);
            let clip = crate::css::overflow_clip_rect_for_node(ancestor, 0.0, 0.0, font, root_font);
            let clip = super::transformed_rect(clip, doc.client_rect_transform(ancestor.node_id)?);
            if clips(x) { left = left.max(clip.x); right = right.min(clip.right()); }
            if clips(y) { top = top.max(clip.y); bottom = bottom.min(clip.bottom()); }
        }
        if out_of_flow.is_none() && matches!(ancestor.style.box_.position, super::Position::Fixed | super::Position::Absolute) {
            out_of_flow = Some(ancestor.style.box_.position);
        }
    }
    (right > left && bottom > top).then_some((node, Rect::new(left, top, right - left, bottom - top)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(extra: &str) -> (Box<crate::Renderer>, Document) {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let doc = renderer.load_html_vp(&format!(
            "<style>body{{margin:0}}progress{{display:block;width:120px;height:20px}}{extra}</style>\
             <div id=owner><progress id=p></progress></div><div style='height:800px'></div>"), 240.0, 160.0);
        (renderer, doc)
    }

    #[test]
    fn native_progress_debug_snapshot_is_observational_and_keeps_sample_phase() {
        let (_renderer, doc) = fixture("");
        let mut clock = NativeProgressAnimations::default();
        assert_eq!(clock.debug_snapshot(), NativeProgressDebugSnapshot::default());
        assert_eq!(clock.discovery_visits, 0);
        let now = Instant::now();
        clock.sample(&doc, now, 240.0, 160.0);
        clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        let deadline = clock.deadline();
        let visits = clock.discovery_visits;
        let expected = NativeProgressDebugSnapshot {
            candidates: 1,
            scheduled: true,
            samples: vec![(doc.get_element_by_id("p").unwrap(), 0.25)],
        };
        for _ in 0..10 {
            assert_eq!(clock.debug_snapshot(), expected);
        }
        assert_eq!(clock.deadline(), deadline);
        assert_eq!(clock.discovery_visits, visits);
        let unchanged = clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        assert!(unchanged.samples.is_empty() && unchanged.damage.is_empty());
    }

    #[test]
    fn native_progress_clock_same_time_and_warm_idle_do_not_rediscover() {
        let (_renderer, doc) = fixture("");
        let mut clock = NativeProgressAnimations::default();
        let now = Instant::now();
        let first = clock.sample(&doc, now, 240.0, 160.0);
        assert_eq!(first.damage.len(), 1);
        assert!(first.reset && clock.deadline().is_some());
        let visits = clock.discovery_visits;
        for _ in 0..100 {
            let unchanged = clock.sample(&doc, now, 240.0, 160.0);
            assert!(unchanged.samples.is_empty() && unchanged.damage.is_empty());
        }
        assert_eq!(clock.discovery_visits, visits);
        let next = clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        assert_ne!(first.samples, next.samples);
        assert_eq!(clock.discovery_visits, visits);
    }

    #[test]
    fn native_progress_clock_moves_preserve_epoch_and_phase() {
        let (_renderer, doc) = fixture("");
        let mut clock = NativeProgressAnimations::default();
        let now = Instant::now();
        let first = clock.sample(&doc, now, 240.0, 160.0);
        let visits = clock.discovery_visits;
        let mut moved_clock = Box::new(clock);
        let moved_doc = Box::new(doc);
        let next = moved_clock.sample(&moved_doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        assert_eq!(first.epoch, next.epoch);
        assert!(!next.reset);
        assert_eq!(next.samples[0].1, Some(ProgressAnimationSample::at_elapsed(PROGRESS_ANIMATION_PERIOD / 4)));
        assert_eq!(moved_clock.discovery_visits, visits);
    }

    #[test]
    fn native_progress_clock_repairs_normalized_paths_from_node_index() {
        let (_renderer, mut doc) = fixture("");
        let mut clock = NativeProgressAnimations::default();
        let now = Instant::now();
        clock.sample(&doc, now, 240.0, 160.0);
        let visits = clock.discovery_visits;
        let owner = doc.get_element_by_id("owner").unwrap();
        let node = doc.find_webcore_mut(owner).unwrap();
        let mut wrapper = WebCore::new("anonymous-block");
        wrapper.node_id = 0;
        wrapper.style = node.style.clone();
        wrapper.layout = node.layout.clone();
        wrapper.children = std::mem::take(&mut node.children);
        node.children.push(wrapper);
        doc.rebuild_node_index();
        let tick = clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        assert_eq!(tick.damage.len(), 1, "normalization must not strand a live control");
        assert_eq!(clock.discovery_visits, visits, "validated index repair does not rediscover the DOM");
    }

    #[test]
    fn native_progress_clock_hidden_and_offscreen_stop_then_resume_timeline() {
        let (mut renderer, mut doc) = fixture("");
        let id = doc.get_element_by_id("p").unwrap();
        let mut clock = NativeProgressAnimations::default();
        let now = Instant::now();
        clock.sample(&doc, now, 240.0, 160.0);
        doc.scroll_y = 300.0;
        assert!(clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0).damage.is_empty());
        assert!(clock.deadline().is_none());
        doc.scroll_y = 0.0;
        let returned = clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 2, 240.0, 160.0);
        assert_eq!(returned.samples, vec![(id, Some(ProgressAnimationSample::at_elapsed(PROGRESS_ANIMATION_PERIOD / 2)))]);
        for style in ["appearance:none", "display:none", "visibility:hidden", "opacity:0"] {
            doc.set_attribute(id, "style", style);
            renderer.layout_engine().layout(&mut doc, 240.0);
            assert!(clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD, 240.0, 160.0).damage.is_empty(), "{style}");
            assert!(clock.deadline().is_none(), "{style}");
        }
        doc.remove_attribute(id, "style");
        doc.set_attribute(id, "value", "invalid");
        renderer.layout_engine().layout(&mut doc, 240.0);
        clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD, 240.0, 160.0);
        assert!(clock.deadline().is_none(), "invalid-but-present value remains determinate");
        doc.remove_attribute(id, "value");
        renderer.layout_engine().layout(&mut doc, 240.0);
        assert!(!clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD, 240.0, 160.0).damage.is_empty());
        assert!(clock.deadline().is_some());
    }

    #[test]
    fn native_progress_clock_document_replacement_and_removed_candidates_are_authenticated() {
        let (_renderer, mut doc) = fixture("");
        let now = Instant::now();
        let mut clock = NativeProgressAnimations::default();
        clock.sample(&doc, now, 240.0, 160.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        doc.set_inner_html(owner, "");
        clock.invalidate();
        assert!(clock.sample(&doc, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0).damage.is_empty());
        assert!(clock.deadline().is_none());
        let (_renderer, other) = fixture("");
        let old_epoch = clock.epoch;
        clock.reset();
        assert_ne!(clock.epoch, old_epoch, "navigation renews identity, not allocation addresses");
        let sample = clock.sample(&other, now + PROGRESS_ANIMATION_PERIOD / 4, 240.0, 160.0);
        assert!(sample.reset);
        assert_eq!(sample.samples[0].1, Some(ProgressAnimationSample::at_elapsed(Duration::ZERO)));
    }
}
