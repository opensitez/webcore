//! `Document` construction, the node index, and node lookup.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::arena::DomArena;
use crate::dom::*;
use crate::html::*;
use crate::layout::LayoutEngine;
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "inline_request_admission_tests.rs"]
mod inline_request_admission_tests;

#[cfg(test)]
thread_local! {
    static RESIZE_AUTHOR_AGGREGATE_WORK: std::cell::Cell<[usize; 2]> = const {
        std::cell::Cell::new([0; 2])
    };
    static SLOT_ELIGIBILITY_ORIGINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SLOT_ELIGIBILITY_WORK: std::cell::Cell<Option<[usize; 3]>> = const { std::cell::Cell::new(None) };
    static LINKED_REPLACEMENT_ORIGINAL_TOPOLOGY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LINKED_REPLACEMENT_TOPOLOGY_WORK: std::cell::Cell<Option<[usize; 2]>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn record_linked_replacement_topology(index: usize) {
    LINKED_REPLACEMENT_TOPOLOGY_WORK.with(|work| {
        if let Some(mut counts) = work.get() {
            counts[index] += 1;
            work.set(Some(counts));
        }
    });
}

#[cfg(test)]
fn record_slot_eligibility_work(index: usize) {
    SLOT_ELIGIBILITY_WORK.with(|work| {
        if let Some(mut counts) = work.get() {
            counts[index] += 1;
            work.set(Some(counts));
        }
    });
}

#[derive(Default)]
struct SlotEligibilityFacts {
    active: Option<bool>,
    url: Option<String>,
}

// Valid only inside one ordered installation loop. Only empty media is memoized:
// nonempty queries can read the process-wide color preference at any time.
// Installed stores and inline source authentication remain live predicate reads.
#[derive(Default)]
struct SlotEligibilityCache {
    slots: Vec<SlotEligibilityFacts>,
}

trait SlotEligibilityLookup {
    fn active(&mut self, doc: &Document, slot: usize, media: &str) -> bool;
    fn url<'a>(&'a mut self, doc: &Document, slot: usize, href: &str) -> std::borrow::Cow<'a, str>;
}

struct DirectSlotEligibility;

impl SlotEligibilityLookup for DirectSlotEligibility {
    #[inline]
    fn active(&mut self, doc: &Document, slot: usize, media: &str) -> bool {
        !doc.disabled_style_slots.contains(&slot) && eligibility_media(doc, media)
    }

    #[inline]
    fn url<'a>(&'a mut self, doc: &Document, _slot: usize, href: &str) -> std::borrow::Cow<'a, str> {
        std::borrow::Cow::Owned(eligibility_url(doc, href))
    }
}

impl SlotEligibilityCache {
    fn slot(&mut self, doc: &Document, slot: usize) -> &mut SlotEligibilityFacts {
        if self.slots.is_empty() {
            self.slots.resize_with(doc.document_stylesheets.len(), SlotEligibilityFacts::default);
            #[cfg(test)]
            record_slot_eligibility_work(0);
        }
        &mut self.slots[slot]
    }
}

impl SlotEligibilityLookup for SlotEligibilityCache {
    fn active(&mut self, doc: &Document, slot: usize, media: &str) -> bool {
        if doc.disabled_style_slots.contains(&slot) {
            return false;
        }
        if !media.trim().is_empty() {
            return eligibility_media(doc, media);
        }
        *self.slot(doc, slot).active.get_or_insert_with(|| eligibility_media(doc, media))
    }

    fn url<'a>(&'a mut self, doc: &Document, slot: usize, href: &str) -> std::borrow::Cow<'a, str> {
        std::borrow::Cow::Borrowed(self.slot(doc, slot).url
            .get_or_insert_with(|| eligibility_url(doc, href)).as_str())
    }
}

#[inline]
fn eligibility_media(doc: &Document, media: &str) -> bool {
    #[cfg(test)]
    record_slot_eligibility_work(1);
    doc.stylesheet_media_matches(media)
}

#[inline]
fn eligibility_url(doc: &Document, href: &str) -> String {
    #[cfg(test)]
    record_slot_eligibility_work(2);
    crate::html::resolve_url(href, &doc.base_url)
}

fn track_added_rule_range(range: &mut Option<std::ops::Range<usize>>, at: usize, count: usize) {
    if count == 0 { return; }
    if let Some(previous) = range {
        if at <= previous.start {
            previous.start += count;
            previous.end += count;
        } else if at < previous.end {
            previous.end += count;
        }
        // A conservative cover may include unchanged rules between insertions.
        previous.start = previous.start.min(at);
        previous.end = previous.end.max(at + count);
    } else {
        *range = Some(at..at + count);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImagePollStop {
    NoReceiver,
    ZeroLimit,
    CountLimit,
    TimeLimit,
    EmptyWaiting,
    EmptyComplete,
    Disconnected,
}

impl ImagePollStop {
    fn phase(self, admission: bool) -> crate::profile::Phase {
        use crate::profile::Phase::*;
        match (self, admission) {
            (Self::NoReceiver, false) => ImagePollStopNoReceiver,
            (Self::ZeroLimit, false) => ImagePollStopZeroLimit,
            (Self::CountLimit, false) => ImagePollStopCountLimit,
            (Self::TimeLimit, false) => ImagePollStopTimeLimit,
            (Self::EmptyWaiting, false) => ImagePollStopEmptyWaiting,
            (Self::EmptyComplete, false) => ImagePollStopEmptyComplete,
            (Self::Disconnected, false) => ImagePollStopDisconnected,
            (Self::NoReceiver, true) => GeometryAdmissionImageStopNoReceiver,
            (Self::ZeroLimit, true) => GeometryAdmissionImageStopZeroLimit,
            (Self::CountLimit, true) => GeometryAdmissionImageStopCountLimit,
            (Self::TimeLimit, true) => GeometryAdmissionImageStopTimeLimit,
            (Self::EmptyWaiting, true) => GeometryAdmissionImageStopEmptyWaiting,
            (Self::EmptyComplete, true) => GeometryAdmissionImageStopEmptyComplete,
            (Self::Disconnected, true) => GeometryAdmissionImageStopDisconnected,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ImagePollEvidence {
    pub(crate) stop: ImagePollStop,
    pub(crate) polls: usize,
    pub(crate) processed: usize,
    pub(crate) dimension_messages: usize,
    // Target branches that do not consume participation. These are messages,
    // not avoided walks: a later message in the same poll can need the map.
    pub(crate) participation_free_dimension_messages: usize,
    pub(crate) participation_free_failure_messages: usize,
    // Nonempty polls that actually finish without preparing participation.
    pub(crate) participation_avoided_polls: usize,
    // Physical copies actually changed, not distinct DOM IDs. Projected copies
    // and pending_nodes may share IDs; do not silently call this an image count.
    pub(crate) natural_changed_copies: usize,
    pub(crate) relayout_polls: usize,
}

impl Default for ImagePollEvidence {
    fn default() -> Self {
        Self { stop: ImagePollStop::NoReceiver, polls: 1, processed: 0,
            dimension_messages: 0, participation_free_dimension_messages: 0,
            participation_free_failure_messages: 0, participation_avoided_polls: 0,
            natural_changed_copies: 0, relayout_polls: 0 }
    }
}

impl ImagePollEvidence {
    pub(crate) fn merge(&mut self, next: Self) {
        self.stop = next.stop;
        self.polls += next.polls;
        self.processed += next.processed;
        self.dimension_messages += next.dimension_messages;
        self.participation_free_dimension_messages += next.participation_free_dimension_messages;
        self.participation_free_failure_messages += next.participation_free_failure_messages;
        self.participation_avoided_polls += next.participation_avoided_polls;
        self.natural_changed_copies += next.natural_changed_copies;
        self.relayout_polls += next.relayout_polls;
    }

    pub(crate) fn record(&self, admission: bool) {
        use crate::profile::Phase::*;
        // Caller has already checked is_enabled. This guard also makes direct
        // internal use safe without adding any allocations/timestamps.
        if !crate::profile::is_enabled() { return; }
        crate::profile::record_count(self.stop.phase(admission), 1);
        let values = if admission {
            [(GeometryAdmissionImagePolls, self.polls),
             (GeometryAdmissionImageProcessed, self.processed),
             (GeometryAdmissionImageDimensionMessages, self.dimension_messages),
             (GeometryAdmissionImageParticipationFreeDimensionMessages, self.participation_free_dimension_messages),
             (GeometryAdmissionImageParticipationFreeFailureMessages, self.participation_free_failure_messages),
             (GeometryAdmissionImageParticipationAvoidedPolls, self.participation_avoided_polls),
             (GeometryAdmissionImageNaturalChangedCopies, self.natural_changed_copies),
             (GeometryAdmissionImageRelayoutPolls, self.relayout_polls)]
        } else {
            [(ImagePollEvidencePolls, self.polls),
             (ImagePollEvidenceProcessed, self.processed),
             (ImagePollEvidenceDimensionMessages, self.dimension_messages),
             (ImagePollEvidenceParticipationFreeDimensionMessages, self.participation_free_dimension_messages),
             (ImagePollEvidenceParticipationFreeFailureMessages, self.participation_free_failure_messages),
             (ImagePollEvidenceParticipationAvoidedPolls, self.participation_avoided_polls),
             (ImagePollEvidenceNaturalChangedCopies, self.natural_changed_copies),
             (ImagePollEvidenceRelayoutPolls, self.relayout_polls)]
        };
        for (phase, value) in values {
            if value != 0 { crate::profile::record_count(phase, value as u64); }
        }
    }
}

#[inline]
fn image_poll_budget_stop(processed: usize, limit: usize, time_limited: bool,
    expired: impl FnOnce() -> bool) -> Option<ImagePollStop> {
    if processed >= limit { Some(ImagePollStop::CountLimit) }
    else if time_limited && expired() { Some(ImagePollStop::TimeLimit) }
    else { None }
}

#[cfg(test)]
thread_local! {
    static IMAGE_POLL_EXPIRY_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static IMAGE_POLL_EXPIRY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static IMAGE_POLL_FIRST_EMPTY_TEST: std::cell::RefCell<Option<Box<dyn FnOnce()>>>
        = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct ImagePollExpiryTestScope(Option<bool>);
#[cfg(test)]
impl ImagePollExpiryTestScope {
    pub(crate) fn new(expired: bool) -> Self {
        Self(IMAGE_POLL_EXPIRY_TEST.with(|value| value.replace(Some(expired))))
    }
}
#[cfg(test)]
impl Drop for ImagePollExpiryTestScope {
    fn drop(&mut self) { IMAGE_POLL_EXPIRY_TEST.with(|value| value.set(self.0)); }
}

#[inline]
fn image_poll_expired(start: std::time::Instant, limit: std::time::Duration) -> bool {
    #[cfg(test)]
    {
        IMAGE_POLL_EXPIRY_READS.with(|reads| reads.set(reads.get() + 1));
        if let Some(expired) = IMAGE_POLL_EXPIRY_TEST.with(|value| value.get()) { return expired; }
    }
    start.elapsed() >= limit
}


#[cfg(test)]
mod image_completion_preparation_tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;
    use std::time::Duration;
    thread_local! {
        static EAGER: Cell<bool> = const { Cell::new(false) };
        static WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    }
    pub(super) fn eager() -> bool { EAGER.with(Cell::get) }
    pub(super) fn record(counts: [usize; 3]) {
        WORK.with(|work| {
            let mut total = work.get();
            for index in 0..3 { total[index] += counts[index]; }
            work.set(total);
        });
    }
    struct Probe(bool, [usize; 3], Option<bool>);
    impl Probe {
        fn enter(eager: bool, expired: Option<bool>) -> Self {
            Self(EAGER.with(|value| value.replace(eager)),
                WORK.with(|value| value.replace([0; 3])),
                IMAGE_POLL_EXPIRY_TEST.with(|value| value.replace(expired)))
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            EAGER.with(|value| value.set(self.0));
            WORK.with(|value| value.set(self.1));
            IMAGE_POLL_EXPIRY_TEST.with(|value| value.set(self.2));
        }
    }
    pub(super) fn measure_work<R>(run: impl FnOnce() -> R) -> (R, [usize; 3]) {
        let _probe = Probe::enter(false, Some(false));
        let result = run();
        (result, WORK.with(Cell::get))
    }
    fn fixture() -> Document {
        let mut doc = Document::new();
        doc.root.node_id = 1;
        doc.root.children = (0..1023).map(|index| {
            let mut node = WebCore::new("span");
            node.node_id = index + 2;
            node.layout.border_rect = Rect::new(0.0, 10000.0 + index as f32, 20.0, 10.0);
            node
        }).collect();
        let mut hero = WebCore::new("img");
        hero.node_id = 1025;
        hero.resolved_src = "memory:hero".into();
        hero.attributes.insert("src", "memory:hero");
        Arc::make_mut(&mut hero.style).box_.width = CssLength::Px(20.0);
        Arc::make_mut(&mut hero.style).box_.height = CssLength::Px(10.0);
        hero.image_width = 20;
        hero.image_height = 10;
        hero.layout.border_rect = Rect::new(0.0, 0.0, 20.0, 10.0);
        doc.root.children.push(hero);
        doc.rebuild_node_index();
        doc
    }
    fn image(preview: bool, url: &str, value: u8) -> PendingImageResult {
        let decoded = crate::html::DecodedImage::Raster(Arc::new(vec![value; 800]), 20, 10);
        if preview { PendingImageResult::Preview {
            node_id: 1025, path: vec![1023], target: PendingImageTarget::Element,
            url: url.into(), decoded,
        }} else { PendingImageResult::Loaded {
            node_id: 1025, path: vec![1023], target: PendingImageTarget::Element,
            url: url.into(), decoded,
        }}
    }

    #[test]
    fn ignored_dimension_fifo_backlog_preserves_visible_delivery_and_removes_exact_tree_work() {
        let run = |eager| {
            let _probe = Probe::enter(eager, Some(true));
            let mut doc = fixture();
            let (tx, rx) = std::sync::mpsc::sync_channel(128);
            for index in 0..128 {
                tx.try_send(PendingImageResult::Dimensions {
                    node_id: index + 2, path: vec![index as usize],
                    target: PendingImageTarget::Background, url: format!("memory:bg-{index}"),
                    width: 20, height: 10,
                }).unwrap();
            }
            // Direct ready delivery really is full, independent of request-task
            // priority. Retain its exact payload as a worker would eventually send.
            let mut ready = match tx.try_send(image(false, "memory:hero", 255)) {
                Err(std::sync::mpsc::TrySendError::Full(event)) => Some(event),
                _ => panic!("bounded completion channel must be full"),
            };
            doc.pending_images = Some(rx);
            doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
            let mut polls = Vec::new();
            let mut evidence = Vec::new();
            for turn in 0..129 {
                let mut sample = Some(ImagePollEvidence::default());
                let poll = doc.poll_pending_images_budgeted_inner(64, Duration::from_millis(2), &mut sample);
                let sample = sample.unwrap();
                assert_eq!(sample.processed, 1, "expiry boundary must remain unchanged");
                assert_eq!(sample.stop, ImagePollStop::TimeLimit);
                assert_eq!(doc.root.children[1023].image_data.is_some(), turn == 128);
                if turn == 0 { tx.try_send(ready.take().unwrap()).unwrap(); }
                polls.push(poll);
                evidence.push(sample);
            }
            assert!(polls.last().unwrap().loaded_any);
            let payload = doc.root.children[1023].image_data.as_ref().unwrap();
            assert_eq!(payload.as_slice(), &[255; 800]);
            (polls, evidence, WORK.with(Cell::get))
        };
        let old = run(true);
        let new = run(false);
        assert_eq!(old.0, new.0);
        for (index, (old_sample, new_sample)) in old.1.iter().zip(&new.1).enumerate() {
            assert_eq!(old_sample.participation_avoided_polls, 0);
            assert_eq!(new_sample.participation_avoided_polls, usize::from(index < 128));
            assert_eq!(new_sample.participation_free_dimension_messages, usize::from(index < 128));
            assert_eq!(new_sample.participation_free_failure_messages, 0);
            let mut normalized = *new_sample;
            normalized.participation_avoided_polls = 0;
            assert_eq!(*old_sample, normalized);
        }
        assert_eq!(old.2[0], 129 * 1025);
        assert_eq!(new.2[0], 1025);
        // This is NOT a visible-first priority fix: delivery remains FIFO at
        // poll 129 under the identical deterministic time-expiry oracle.
    }

    #[test]
    fn completion_preparation_keeps_dimensions_preview_terminal_and_stale_source_order() {
        let run = |eager| {
            let _probe = Probe::enter(eager, None);
            let mut doc = fixture();
            let (tx, rx) = std::sync::mpsc::sync_channel(128);
            tx.send(PendingImageResult::Dimensions {
                node_id: 1025, path: vec![1023], target: PendingImageTarget::Element,
                url: "memory:hero".into(), width: 20, height: 10,
            }).unwrap();
            tx.send(image(true, "memory:hero", 1)).unwrap();
            tx.send(image(false, "memory:hero", 2)).unwrap();
            tx.send(image(false, "memory:stale", 3)).unwrap();
            drop(tx);
            doc.pending_images = Some(rx);
            let mut results = Vec::new();
            for expected in [None, Some(1), Some(2), Some(2)] {
                results.push(doc.poll_pending_images_budgeted(1, Duration::ZERO));
                assert_eq!(doc.root.children[1023].image_data.as_ref().map(|data| data[0]), expected);
            }
            (results, WORK.with(Cell::get))
        };
        let old = run(true);
        let new = run(false);
        assert_eq!(old, new, "genuine resource messages retain all existing preparation/order");
    }

    #[test]
    fn mixed_batch_defers_once_and_ignored_failures_preserve_errors() {
        let run = |eager| {
            let _probe = Probe::enter(eager, None);
            let mut doc = fixture();
            let (tx, rx) = std::sync::mpsc::sync_channel(128);
            tx.send(PendingImageResult::Dimensions { node_id: 2, path: vec![0],
                target: PendingImageTarget::Mask, url: "memory:mask".into(), width: 20, height: 10 }).unwrap();
            tx.send(PendingImageResult::Failed { node_id: 2, path: vec![0],
                target: PendingImageTarget::Background, url: "memory:bg".into(), error: "decode failed".into() }).unwrap();
            tx.send(image(false, "memory:hero", 9)).unwrap();
            drop(tx);
            doc.pending_images = Some(rx);
            let mut evidence = Some(ImagePollEvidence::default());
            let poll = doc.poll_pending_images_budgeted_inner(64, Duration::ZERO, &mut evidence);
            let evidence = evidence.unwrap();
            assert_eq!(evidence.participation_free_dimension_messages, 1);
            assert_eq!(evidence.participation_free_failure_messages, 1);
            assert_eq!(evidence.participation_avoided_polls, 0);
            assert!(poll.loaded_any);
            assert_eq!(doc.image_load_errors.len(), 1);
            assert_eq!(doc.root.children[1023].image_data.as_ref().unwrap()[0], 9);
            assert_eq!(WORK.with(Cell::get)[0], 1025, "one shared map for the batch");
            (poll, doc.image_load_errors)
        };
        assert_eq!(run(true), run(false));
    }

    #[test]
    fn participation_mix_evidence_counts_failure_only_and_merges_without_empty_poll_credit() {
        let _probe = Probe::enter(false, None);
        let mut doc = fixture();
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        tx.send(PendingImageResult::Failed { node_id: 2, path: vec![0],
            target: PendingImageTarget::Background, url: "memory:bg".into(),
            error: "decode failed".into() }).unwrap();
        drop(tx);
        doc.pending_images = Some(rx);
        let mut evidence = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(64, Duration::ZERO, &mut evidence);
        let mut merged = evidence.unwrap();
        assert_eq!(merged.processed, 1);
        assert_eq!(merged.participation_free_dimension_messages, 0);
        assert_eq!(merged.participation_free_failure_messages, 1);
        assert_eq!(merged.participation_avoided_polls, 1);
        assert_eq!(WORK.with(Cell::get), [0; 3]);
        assert_eq!(doc.image_load_errors.len(), 1);

        let mut empty = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(64, Duration::ZERO, &mut empty);
        assert_eq!(empty.unwrap().participation_avoided_polls, 0);
        merged.merge(empty.unwrap());
        merged.merge(evidence.unwrap());
        assert_eq!(merged.participation_free_failure_messages, 2);
        assert_eq!(merged.participation_avoided_polls, 2);
        assert_eq!(merged.polls, 3);
    }
}

#[cfg(test)]
mod image_poll_evidence_tests {
    use super::*;

    struct Expiry(Option<bool>);
    impl Expiry {
        fn new(expired: bool) -> Self {
            Self(IMAGE_POLL_EXPIRY_TEST.with(|value| value.replace(Some(expired))))
        }
    }
    impl Drop for Expiry {
        fn drop(&mut self) { IMAGE_POLL_EXPIRY_TEST.with(|value| value.set(self.0)); }
    }

    fn fixture(count: usize, in_flight: usize, connected: bool)
        -> (Document, Option<std::sync::mpsc::Sender<PendingImageResult>>) {
        let mut doc = Document::new();
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..count {
            let mut node = WebCore::new("img");
            node.resolved_src = "memory:image".into();
            node.attributes.insert("src", "memory:image");
            doc.root.children.push(node);
            tx.send(PendingImageResult::Dimensions { node_id: 0, path: vec![i],
                target: PendingImageTarget::Element, url: "memory:image".into(),
                width: 20 + i as u32, height: 10 }).unwrap();
        }
        doc.pending_images = Some(rx);
        doc.images_in_flight.store(in_flight, std::sync::atomic::Ordering::Release);
        let sender = connected.then_some(tx);
        (doc, sender)
    }

    fn remaining(doc: &Document) -> Vec<u32> {
        let Some(rx) = &doc.pending_images else { return Vec::new(); };
        rx.try_iter().map(|result| match result {
            PendingImageResult::Dimensions { width, .. } => width,
            _ => panic!("unexpected fixture result"),
        }).collect()
    }

    fn geometry(doc: &Document) -> Vec<(u32, u32, bool, bool, bool)> {
        doc.root.children.iter().map(|node| (node.image_width, node.image_height,
            node.layout.layout_dirty, node.layout.intrinsic_dirty,
            node.has_dirty_layout_descendant)).collect()
    }

    #[test]
    fn image_poll_evidence_all_seven_exits_preserve_results_queue_and_clock_calls() {
        // stop, messages, max_items, in_flight, connected, expired, has_receiver
        for (stop, messages, limit, in_flight, connected, expired, receiver) in [
            (ImagePollStop::NoReceiver, 0, 64, 0, true, false, false),
            (ImagePollStop::ZeroLimit, 3, 0, 1, true, false, true),
            (ImagePollStop::CountLimit, 3, 1, 1, true, false, true),
            (ImagePollStop::TimeLimit, 3, 64, 1, true, true, true),
            (ImagePollStop::EmptyWaiting, 3, 64, 1, true, false, true),
            (ImagePollStop::EmptyComplete, 3, 64, 0, true, false, true),
            (ImagePollStop::Disconnected, 3, 64, 0, false, false, true),
        ] {
            let _expiry = Expiry::new(expired);
            let (mut actual, _sender) = fixture(messages, in_flight, connected);
            let (mut reference, _reference_sender) = fixture(messages, in_flight, connected);
            if !receiver { actual.pending_images = None; reference.pending_images = None; }
            let mut evidence = Some(ImagePollEvidence::default());
            IMAGE_POLL_EXPIRY_READS.with(|reads| reads.set(0));
            let a = actual.poll_pending_images_budgeted_inner(limit,
                std::time::Duration::from_secs(1), &mut evidence);
            let a_reads = IMAGE_POLL_EXPIRY_READS.with(|reads| reads.replace(0));
            let b = reference.poll_pending_images_budgeted_inner(limit,
                std::time::Duration::from_secs(1), &mut None);
            let b_reads = IMAGE_POLL_EXPIRY_READS.with(|reads| reads.replace(0));
            assert_eq!(a, b, "stop={stop:?}");
            assert_eq!(geometry(&actual), geometry(&reference), "stop={stop:?}");
            assert_eq!(actual.pending_images.is_some(), reference.pending_images.is_some());
            assert_eq!(remaining(&actual), remaining(&reference), "stop={stop:?}");
            assert_eq!(a_reads, b_reads, "diagnostics must add no clock evaluations");
            let evidence = evidence.unwrap();
            assert_eq!(evidence.stop, stop);
            let processed = match stop {
                ImagePollStop::NoReceiver | ImagePollStop::ZeroLimit => 0,
                ImagePollStop::CountLimit | ImagePollStop::TimeLimit => 1,
                _ => messages,
            };
            assert_eq!(evidence.processed, processed);
            assert_eq!(evidence.dimension_messages, processed);
            assert_eq!(evidence.natural_changed_copies, processed);
            assert_eq!(evidence.relayout_polls, usize::from(a.needs_relayout));
        }
    }

    #[test]
    fn image_poll_evidence_final_send_between_empty_and_zero_recheck_is_not_lost() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        fn run(measure: bool) -> (PendingImagePoll, Vec<(u32, u32, bool, bool, bool)>,
            bool, Option<ImagePollEvidence>, usize) {
            let _expiry = Expiry::new(false);
            let (mut doc, sender) = fixture(0, 1, true);
            let mut node = WebCore::new("img");
            node.resolved_src = "memory:image".into();
            node.attributes.insert("src", "memory:image");
            doc.root.children.push(node);
            let tx = sender.as_ref().unwrap().clone();
            let in_flight = doc.images_in_flight.clone();
            let calls = Arc::new(AtomicUsize::new(0));
            let observed = calls.clone();
            struct ClearHook;
            impl Drop for ClearHook {
                fn drop(&mut self) {
                    IMAGE_POLL_FIRST_EMPTY_TEST.with(|hook| hook.borrow_mut().take());
                }
            }
            let _clear = ClearHook;
            IMAGE_POLL_FIRST_EMPTY_TEST.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                observed.fetch_add(1, Ordering::Relaxed);
                // Match production ordering: send BEFORE decrementing in-flight.
                tx.send(PendingImageResult::Dimensions { node_id: 0, path: vec![0],
                    target: PendingImageTarget::Element, url: "memory:image".into(),
                    width: 31, height: 17 }).unwrap();
                in_flight.store(0, Ordering::Release);
            })));
            let mut evidence = measure.then(ImagePollEvidence::default);
            let poll = doc.poll_pending_images_budgeted_inner(64,
                std::time::Duration::from_secs(1), &mut evidence);
            assert_eq!(doc.root.children[0].image_width, 31);
            assert_eq!(doc.root.children[0].image_height, 17);
            assert!(IMAGE_POLL_FIRST_EMPTY_TEST.with(|hook| hook.borrow().is_none()));
            (poll, geometry(&doc), doc.pending_images.is_some(), evidence, calls.load(Ordering::Relaxed))
        }
        let (a, ga, rx_a, evidence, calls_a) = run(true);
        let (b, gb, rx_b, none, calls_b) = run(false);
        assert_eq!(a, b);
        assert_eq!(ga, gb);
        assert!(!rx_a && !rx_b);
        assert_eq!((calls_a, calls_b), (1, 1));
        assert!(none.is_none());
        let evidence = evidence.unwrap();
        assert_eq!(evidence.stop, ImagePollStop::EmptyComplete);
        assert_eq!(evidence.processed, 1);
        assert_eq!(evidence.dimension_messages, 1);
        assert_eq!(evidence.natural_changed_copies, 1);
    }

    #[test]
    fn image_poll_evidence_count_budget_short_circuits_original_clock_site() {
        let _expiry = Expiry::new(true);
        let (mut doc, _sender) = fixture(3, 1, true);
        IMAGE_POLL_EXPIRY_READS.with(|reads| reads.set(0));
        let mut evidence = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(1, std::time::Duration::from_secs(1), &mut evidence);
        assert_eq!(evidence.unwrap().stop, ImagePollStop::CountLimit);
        assert_eq!(IMAGE_POLL_EXPIRY_READS.with(|reads| reads.get()), 0);
        assert_eq!(remaining(&doc), vec![21, 22]);

        let (mut doc, _sender) = fixture(3, 1, true);
        let mut evidence = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(64, std::time::Duration::ZERO, &mut evidence);
        assert_eq!(evidence.unwrap().stop, ImagePollStop::EmptyWaiting);
        assert_eq!(IMAGE_POLL_EXPIRY_READS.with(|reads| reads.get()), 0,
            "zero duration must retain the canonical unlimited-time meaning");
    }

    #[test]
    fn image_poll_evidence_ready_65_results_stop_at_64_without_drain_probe() {
        let _expiry = Expiry::new(false);
        let (mut doc, _sender) = fixture(65, 0, true);
        let mut first = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(64, std::time::Duration::from_secs(1), &mut first);
        let first = first.unwrap();
        assert_eq!(first.stop, ImagePollStop::CountLimit);
        assert_eq!(first.processed, 64);
        assert_eq!(first.natural_changed_copies, 64);
        assert_eq!(doc.root.children[64].image_width, 0);
        let mut second = Some(ImagePollEvidence::default());
        doc.poll_pending_images_budgeted_inner(64, std::time::Duration::from_secs(1), &mut second);
        let second = second.unwrap();
        assert_eq!(second.processed, 1);
        assert_eq!(second.stop, ImagePollStop::EmptyComplete);
        assert_eq!(doc.root.children[64].image_width, 84);
        let mut merged = first;
        merged.merge(second);
        assert_eq!(merged.processed, 65);
        assert_eq!(merged.dimension_messages, 65);
        assert_eq!(merged.natural_changed_copies, 65);
        assert_eq!(merged.polls, 2);
        assert_eq!(merged.stop, ImagePollStop::EmptyComplete);
    }

    #[test]
    fn image_poll_evidence_equal_and_stale_dimensions_do_not_claim_changes() {
        let _expiry = Expiry::new(false);
        let (mut doc, _sender) = fixture(0, 1, true);
        let mut node = WebCore::new("img");
        node.resolved_src = "memory:image".into();
        node.image_width = 20; node.image_height = 10;
        doc.root.children.push(node);
        let (tx, rx) = std::sync::mpsc::channel();
        for (url, width) in [("memory:image", 20), ("memory:obsolete", 999)] {
            tx.send(PendingImageResult::Dimensions { node_id: 0, path: vec![0],
                target: PendingImageTarget::Element, url: url.into(), width, height: 10 }).unwrap();
        }
        doc.pending_images = Some(rx);
        let mut evidence = Some(ImagePollEvidence::default());
        let poll = doc.poll_pending_images_budgeted_inner(64,
            std::time::Duration::ZERO, &mut evidence);
        let evidence = evidence.unwrap();
        assert_eq!(evidence.dimension_messages, 2);
        assert_eq!(evidence.natural_changed_copies, 0);
        assert!(!poll.needs_relayout);
        assert_eq!(doc.root.children[0].image_width, 20);
    }
}

fn element_image_result_is_current(
    node: &WebCore,
    url: &str,
    base_url: &str,
    fallback: bool,
) -> bool {
    // A generated `content` image has only its `src` (no `resolved_src`), so
    // both collectors request it as the element's fallback source. Counter
    // symbol images (also generated) take only their primary request.
    if node.generated_content_image {
        return (!fallback || !node.counter_symbol_image) && node.attributes.get("src").is_some_and(|source|
            !source.is_empty()
                && (source == url || crate::html::resolve_url(source, base_url) == url));
    }
    if !fallback && !node.resolved_src.is_empty() {
        return node.resolved_src == url;
    }
    crate::html::image_fallback_source(node)
        .is_some_and(|source| crate::html::resolve_url(source, base_url) == url)
}

fn element_image_intrinsic_size_controls_layout(node: &WebCore) -> bool {
    node.style.box_.width.is_auto()
        || node.style.box_.height.is_auto()
        // Percentages can have a definite final layout basis while ancestor
        // intrinsic measurement still depends on this image's natural size.
        || node.style.box_.width.has_percentage()
        || node.style.box_.height.has_percentage()
}



fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.w <= 0.0 || a.h <= 0.0 {
        return b;
    }
    if b.w <= 0.0 || b.h <= 0.0 {
        return a;
    }
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let x2 = (a.x + a.w).max(b.x + b.w);
    let y2 = (a.y + a.h).max(b.y + b.h);
    Rect::new(x1, y1, x2 - x1, y2 - y1)
}

fn for_each_webcore_mut_by_id(
    node: &mut WebCore,
    id: u32,
    f: &mut impl FnMut(&mut WebCore),
) -> bool {
    #[cfg(test)]
    image_indexed_target_tests::record_fallback_visit();
    let mut found = false;
    if node.node_id == id {
        f(node);
        found = true;
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            found |= for_each_webcore_mut_by_id(child, id, f);
        }
    }
    for child in &mut node.children {
        found |= for_each_webcore_mut_by_id(child, id, f);
    }
    found
}

fn update_image_target_in_root(
    root: &mut WebCore,
    node_index: &HashMap<u32, Vec<u32>>,
    node_id: u32,
    path: &[usize],
    participation: &RenderedResourceParticipation,
    update: &mut impl FnMut(&mut WebCore),
) -> bool {
    if node_id == 0 {
        if let Some(node) = find_node_by_path_mut(root, path) {
            update(node);
            true
        } else {
            false
        }
    } else {
        if !participation.has_multiple_copies(node_id) {
            if let Some(node) = find_node_by_path_mut(root, path)
                && node.node_id == node_id
            {
                update(node);
                return true;
            }
            let use_index = true;
            #[cfg(test)]
            let use_index = use_index && !image_indexed_target_tests::reference_enabled();
            if use_index && Document::indexed_box_by_id(root, node_index, node_id).is_some() {
                // The existing validator authenticates every step and the ID.
                // No mutation/callback occurs before following that same path.
                let mut node = &mut *root;
                for &step in &node_index[&node_id] {
                    node = &mut node.children[step as usize];
                }
                #[cfg(test)]
                image_indexed_target_tests::record_indexed_hit();
                update(node);
                return true;
            }
        }
        // A verified path alone is not proof of uniqueness: projected shadow
        // copies retain the same identity and must all receive the result.
        for_each_webcore_mut_by_id(root, node_id, update)
    }
}

#[cfg(test)]
mod image_indexed_target_tests {
    use super::*;
    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // Actual all-copies recursive visits, authenticated indexed updates.
        static WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(|flag| flag.get()) }
    fn record(index: usize) {
        if ACTIVE.with(|flag| flag.get()) {
            WORK.with(|work| { let mut counts = work.get(); counts[index] += 1; work.set(counts); });
        }
    }
    pub(super) fn record_fallback_visit() { record(0); }
    pub(super) fn record_indexed_hit() { record(1); }
    fn reference<R>(old: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
        struct Restore(bool, bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                ACTIVE.with(|flag| flag.set(self.1));
                WORK.with(|work| work.set(self.2));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(old)),
            ACTIVE.with(|flag| flag.replace(true)), WORK.with(|work| work.replace([0; 2])));
        let result = run();
        (result, WORK.with(|work| work.get()))
    }
    fn image(id: u32) -> WebCore {
        let mut node = WebCore::new("img"); node.node_id = id;
        node.resolved_src = "memory:current".into();
        node.attributes.insert("src", "memory:current");
        node
    }
    fn snapshot(node: &WebCore, out: &mut Vec<String>) {
        let mut layout = node.layout.clone(); layout.inline_input_key = 0;
        out.push(format!("{}:{}:{:?}:{:?}:{:?}:{layout:?}", node.node_id, node.tag,
            (node.image_width, node.image_height, node.image_data_width, node.image_data_height),
            node.image_data, node.style));
        if let Some(shadow) = &node.shadow_root {
            for child in &shadow.children { snapshot(child, out); }
        }
        for child in &node.children { snapshot(child, out); }
    }
    fn parity(a: &[String], b: &[String], label: &str) {
        assert_eq!(a.len(), b.len());
        for (index, (a, b)) in a.iter().zip(b).enumerate() {
            if a != b {
                let at = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
                let a: String = a.chars().skip(at.saturating_sub(80)).take(240).collect();
                let b: String = b.chars().skip(at.saturating_sub(80)).take(240).collect();
                panic!("{label}: first node={index}, character={at}, actual={a:?}, old={b:?}");
            }
        }
    }
    fn routed(mut doc: Document, id: u32, path: &[usize], old: bool)
        -> ((bool, Vec<String>, Vec<String>), [usize; 2])
    {
        let participation = RenderedResourceParticipation::collect(&doc.root);
        reference(old, || {
            let mut calls = Vec::new();
            let found = update_image_target_in_root(&mut doc.root, &doc.node_index,
                id, path, &participation, &mut |node| {
                    calls.push(format!("{}:{}", node.node_id, node.attributes.get("data-copy").map(String::as_str).unwrap_or("single")));
                    node.image_width = 23; node.image_height = 17;
                });
            let mut state = Vec::new(); snapshot(&doc.root, &mut state);
            (found, calls, state)
        })
    }
    #[test]
    fn image_indexed_target_unique_stale_request_removes_whole_tree_fallback() {
        let fixture = || {
            let mut doc = Document::new(); doc.root.node_id = 1;
            for i in 0..1024 {
                let mut child = WebCore::new("div"); child.node_id = 100 + i;
                doc.root.children.push(child);
            }
            let mut wrapper = WebCore::new("div"); wrapper.node_id = 0;
            wrapper.children.push(image(9000));
            doc.root.children.push(wrapper);
            doc.rebuild_node_index(); doc
        };
        // The old request points at the now-inserted anonymous wrapper.
        let (actual, work) = routed(fixture(), 9000, &[1024], false);
        let (expected, old_work) = routed(fixture(), 9000, &[1024], true);
        assert_eq!(actual, expected);
        assert_eq!(work, [0, 1]);
        assert_eq!(old_work, [1027, 0]);
        assert_eq!(actual.1.len(), 1);
    }
    #[test]
    fn image_indexed_target_root_path_shadow_duplicates_and_stale_index_match_old() {
        for case in 0..9 {
            let fixture = || {
                let mut doc = Document::new(); doc.root.node_id = 1;
                let mut target = image(42);
                if case == 0 { doc.root = target; }
                else if case == 3 || case == 4 {
                    let mut host = WebCore::new("div"); host.node_id = 2;
                    host.attach_shadow(ShadowMode::Open, "");
                    target.attributes.insert("data-copy", "shadow");
                    host.shadow_root.as_mut().unwrap().children.push(target);
                    if case == 4 {
                        let mut source = image(42); source.attributes.insert("data-copy", "light");
                        host.children.push(source);
                    }
                    doc.root.children.push(host);
                } else {
                    if case == 6 { target.node_id = 0; }
                    if case == 8 { target.node_id = 44; }
                    doc.root.children.push(target);
                    let mut wrong = WebCore::new("div"); wrong.node_id = 43;
                    doc.root.children.push(wrong);
                }
                doc.rebuild_node_index();
                if case == 2 { doc.node_index.insert(42, vec![1]); }
                if case == 5 { doc.node_index.clear(); }
                if case == 7 { doc.node_index.insert(42, vec![u32::MAX]); }
                doc
            };
            let id = if case == 6 { 0 } else { 42 };
            let path: &[usize] = if case == 1 || case == 6 { &[0] } else { &[9, 9] };
            let (actual, work) = routed(fixture(), id, path, false);
            let (expected, old_work) = routed(fixture(), id, path, true);
            assert_eq!(actual, expected, "routing case={case}");
            assert_eq!(actual.0, case != 8);
            if case == 0 { assert_eq!(work, [0, 1]); assert_eq!(old_work, [1, 0]); }
            else { assert_eq!(work, old_work, "case={case} must retain original path/fallback"); }
            if case == 4 {
                assert_eq!(actual.1, vec!["42:shadow", "42:light"], "all copies and order preserved even with a valid light index");
            }
        }
    }
    #[test]
    fn image_indexed_target_late_sizes_pixels_and_stale_sources_match_reference() {
        const URL: &str = "memory:current";
        for scale in [1.0, 2.0] {
            let run = |old| {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html("<!doctype html><style>body{margin:0}#host{display:block}img{display:block}#after{height:8px;background:#246}</style><div id=host><img id=image src='memory:current'></div><div id=after></div>");
                {
                    let engine = renderer.layout_engine(); engine.viewport_h = 160.0; engine.scale = scale;
                    engine.layout(&mut doc, 400.0);
                }
                let id = doc.get_element_by_id("image").unwrap();
                let mut request_path = Vec::new();
                assert!(find_child_path_by_id(&doc.root, id, &mut request_path));
                let host = doc.get_element_by_id("host").unwrap();
                let host = doc.get_box_by_id_mut(host).unwrap();
                let mut wrapper = WebCore::new("div"); wrapper.node_id = 0;
                wrapper.style = host.style.clone();
                wrapper.children = std::mem::take(&mut host.children);
                host.children.push(wrapper);
                doc.rebuild_node_index();
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                renderer.layout_engine().layout_no_cascade(&mut doc, 400.0);
                assert_ne!(find_node_by_path_mut(&mut doc.root, &request_path).unwrap().node_id, id);
                doc.get_box_by_id_mut(id).unwrap().resolved_src = URL.into();
                let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
                doc.images_in_flight.store(1, std::sync::atomic::Ordering::Release);
                let (results, work) = reference(old, || {
                    let mut results = Vec::new();
                    for stage in 0..4 {
                        let viewport = if stage == 0 { 400.0 } else { 240.0 };
                        let url = if stage < 2 { URL } else { "memory:obsolete" };
                        let result = if stage % 2 == 0 {
                            PendingImageResult::Dimensions { node_id: id, path: request_path.clone(),
                                target: PendingImageTarget::Element, url: url.into(), width: 20, height: 10 }
                        } else {
                            PendingImageResult::Loaded { node_id: id, path: request_path.clone(),
                                target: PendingImageTarget::Element, url: url.into(),
                                decoded: crate::html::DecodedImage::Raster(
                                    std::sync::Arc::new(vec![127; 24 * 14 * 4]), 24, 14) }
                        };
                        tx.send(result).unwrap();
                        let poll = doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
                        assert_eq!(poll.needs_relayout, stage < 2, "stage={stage}");
                        if poll.needs_relayout { renderer.layout_engine().layout_no_cascade(&mut doc, viewport); }
                        let mut pixels = tiny_skia::Pixmap::new((viewport * scale) as u32, (160.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                        let mut state = Vec::new(); snapshot(&doc.root, &mut state);
                        results.push((poll, state, pixels.data().to_vec()));
                    }
                    results
                });
                (results, work)
            };
            let (actual, work) = run(false); let (expected, old_work) = run(true);
            assert_eq!(work, [0, 4]); assert!(old_work[0] > 0); assert_eq!(old_work[1], 0);
            for (stage, (a, b)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(a.0, b.0, "poll stage={stage}");
                parity(&a.1, &b.1, &format!("DPR={scale}/stage={stage}"));
                assert!(a.2 == b.2, "DPR={scale}/stage={stage}: first pixel {:?}",
                    a.2.chunks_exact(4).zip(b.2.chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b));
            }
            parity(&actual[1].1, &actual[2].1, "stale dimensions preserve committed state");
            parity(&actual[1].1, &actual[3].1, "stale loaded payload preserves committed state");
        }
    }
}

fn find_child_path_by_id(node: &WebCore, id: u32, path: &mut Vec<usize>) -> bool {
    #[cfg(test)]
    image_dirty_path_tests::record_visit(0);
    if node.node_id == id {
        return true;
    }
    for (index, child) in node.children.iter().enumerate() {
        path.push(index);
        if find_child_path_by_id(child, id, path) {
            return true;
        }
        path.pop();
    }
    false
}

fn mark_image_layout_path_dirty(
    root: &mut WebCore,
    node_index: &HashMap<u32, Vec<u32>>,
    participation: &RenderedResourceParticipation,
    node_id: u32,
    path: &[usize],
) -> bool {
    fn refresh_marker_path(node: &mut WebCore, path: &[usize]) -> bool {
        let mut changed = false;
        if let Some((&index, rest)) = path.split_first()
            && let Some(child) = node.children.get_mut(index)
        {
            changed |= refresh_marker_path(child, rest);
        }
        if node.style.is_list_item()
            && !node.style.text.list_style_image.is_empty()
        {
            changed |= crate::css::cascade::sync_inside_text_marker(node);
        }
        changed
    }

    fn mark_and_refresh_marker(root: &mut WebCore, path: &[usize]) -> bool {
        mark_layout_path_dirty(root, path);
        // Image completion changes marker contents without requiring a cascade.
        // Walk the known path once, refreshing ancestors bottom-up so marker
        // child replacement cannot invalidate an outstanding descendant path.
        refresh_marker_path(root, path)
    }
    if node_id == 0 || find_node_by_path_mut(root, path).is_some_and(|node| node.node_id == node_id)
    {
        mark_and_refresh_marker(root, path)
    } else {
        let use_index = true;
        #[cfg(test)]
        let use_index = use_index && !image_dirty_path_tests::reference_enabled()
            && !image_indexed_target_tests::reference_enabled();
        if use_index && !participation.has_multiple_copies(node_id)
            && Document::indexed_box_by_id(root, node_index, node_id).is_some()
        {
            let current_path: Vec<usize> = node_index[&node_id].iter().map(|&step| step as usize).collect();
            return mark_and_refresh_marker(root, &current_path);
        }
        let mut current_path = Vec::new();
        if find_child_path_by_id(root, node_id, &mut current_path) {
            mark_and_refresh_marker(root, &current_path)
        } else {
            mark_layout_node_dirty(root);
            false
        }
    }
}

#[cfg(test)]
mod image_dirty_path_tests {
    use super::*;
    thread_local! {
        static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(|flag| flag.get()) }
    pub(super) fn record_visit(index: usize) {
        if ACTIVE.with(|flag| flag.get()) {
            WORK.with(|work| { let mut counts = work.get(); counts[index] += 1; work.set(counts); });
        }
    }
    fn measured<R>(old: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
        struct Restore(bool, bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                ACTIVE.with(|flag| flag.set(self.1));
                WORK.with(|work| work.set(self.2));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(old)),
            ACTIVE.with(|flag| flag.replace(true)), WORK.with(|work| work.replace([0; 2])));
        let result = run();
        (result, WORK.with(|work| work.get()))
    }
    fn node(tag: &str, id: u32) -> WebCore {
        let mut node = WebCore::new(tag); node.node_id = id; node
    }
    fn clean(node: &mut WebCore) {
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.layout.paint_dirty = false;
        node.layout.cached_intrinsic_w.set(17.0);
        node.has_dirty_layout_descendant = false;
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children { clean(child); }
        }
        for child in &mut node.children { clean(child); }
    }
    fn snapshot(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{}:{}:{:?}:{:?}:{:?}:{:?}:{:?}", node.node_id, node.tag,
            node.text, node.style, node.layout, node.has_dirty_layout_descendant,
            node.children.iter().map(|child| child.node_id).collect::<Vec<_>>()));
        if let Some(shadow) = &node.shadow_root {
            out.push("shadow".into());
            for child in &shadow.children { snapshot(child, out); }
        }
        for child in &node.children { snapshot(child, out); }
    }
    fn clone_with_index(doc: &Document) -> Document {
        let mut cloned = doc.clone();
        cloned.node_index = doc.node_index.clone();
        cloned
    }
    fn run(mut doc: Document, id: u32, path: &[usize], old: bool)
        -> (Vec<String>, [usize; 2])
    {
        let participation = RenderedResourceParticipation::collect(&doc.root);
        let (_, work) = measured(old, || mark_image_layout_path_dirty(
            &mut doc.root, &doc.node_index, &participation, id, path));
        let mut state = Vec::new(); snapshot(&doc.root, &mut state);
        (state, work)
    }

    #[test]
    fn image_dirty_path_verified_index_skips_large_prefix_and_preserves_marker_refresh() {
        let mut doc = Document::new(); doc.root.node_id = 1;
        for id in 100..1124 { doc.root.children.push(node("div", id)); }
        let mut item = node("li", 2);
        let style = std::sync::Arc::make_mut(&mut item.style);
        style.box_.display = Display::ListItem;
        style.text.list_style_position = ListStylePosition::Inside;
        style.text.list_style_image = "memory:marker".into();
        style.marker_content = "fresh".into();
        let mut marker_style = ComputedStyle::default();
        marker_style.rare_mut().content = "'fresh'".into();
        style.marker_style = Some(std::sync::Arc::new(marker_style));
        let mut wrapper = node("div", 0); wrapper.children.push(node("img", 42));
        let mut marker = node("::marker", 3); marker.text = "old".into();
        item.children = vec![wrapper, marker];
        doc.root.children.push(item); doc.rebuild_node_index(); clean(&mut doc.root);
        let mut actual = clone_with_index(&doc); let mut expected = doc;
        let participation = RenderedResourceParticipation::collect(&actual.root);
        let reference_participation = RenderedResourceParticipation::collect(&expected.root);
        let (_, new_work) = measured(false, || mark_image_layout_path_dirty(
            &mut actual.root, &actual.node_index, &participation, 42, &[1024]));
        let (_, old_work) = measured(true, || mark_image_layout_path_dirty(
            &mut expected.root, &expected.node_index, &reference_participation, 42, &[1024]));
        let mut a = Vec::new(); let mut b = Vec::new();
        snapshot(&actual.root, &mut a); snapshot(&expected.root, &mut b);
        assert_eq!(a, b);
        assert_eq!(old_work, [1028, 0]);
        assert_eq!(new_work, [0, 4]); // root, list item, anonymous wrapper, img
        let item = &actual.root.children[1024];
        assert_eq!(item.children[0].tag, "::marker");
        assert_eq!(item.children[0].node_id, 3);
        assert_eq!(item.children[0].text, "fresh");
        assert!(item.children[1].children[0].layout.layout_dirty);
        assert!(actual.root.has_dirty_layout_descendant);
        assert!(!actual.root.children[0].layout.intrinsic_dirty);
        // Marker reordering invalidates the old index. Revalidate and fall back
        // rather than trusting the previous message's authenticated path.
        assert!(Document::indexed_box_by_id(&actual.root, &actual.node_index, 42).is_none());
        let (a, work) = run(actual, 42, &[1024], false);
        let (b, old_work) = run(expected, 42, &[1024], true);
        assert_eq!(a, b);
        assert_eq!(work, [1029, 3]);
        assert_eq!(old_work, [1029, 0]);
    }

    #[test]
    fn image_dirty_path_duplicate_shadow_raw_index_zero_and_root_match_legacy() {
        for case in 0..13 {
            let mut doc = Document::new(); doc.root.node_id = 1;
            doc.root.children = vec![node("img", 42), node("div", 43)];
            if case == 0 { doc.root = node("img", 42); }
            if case == 2 || case == 3 {
                doc.root.children.push(node("img", 42));
            }
            if case == 4 || case == 5 {
                let mut host = node("div", 44); host.attach_shadow(ShadowMode::Open, "");
                host.shadow_root.as_mut().unwrap().children.push(node("img", 42));
                doc.root.children = vec![host];
                if case == 5 { doc.root.children.push(node("img", 42)); }
            }
            if case == 9 { doc.root.children[0].node_id = 0; }
            if case == 10 { doc.root.children[0].node_id = 99; }
            if case == 12 { doc.root.node_id = 42; }
            doc.rebuild_node_index();
            if case == 2 || case == 3 { doc.node_index.insert(42, vec![2]); }
            if case == 6 { doc.node_index.insert(42, vec![1]); }
            if case == 7 { doc.node_index.insert(42, vec![u32::MAX]); }
            if case == 8 { doc.node_index.clear(); }
            if case == 11 { doc.root.children.reverse(); } // raw no-generation mutation
            clean(&mut doc.root);
            let id = if case == 9 { 0 } else { 42 };
            let path: &[usize] = match case { 1 => &[0], 3 => &[2], _ => &[9, 9] };
            let (actual, work) = run(clone_with_index(&doc), id, path, false);
            let (expected, old_work) = run(doc, id, path, true);
            assert_eq!(actual, expected, "case={case}");
            if case == 0 { assert_eq!(work, [0, 1]); assert_eq!(old_work, [1, 0]); }
            else { assert_eq!(work[0], old_work[0], "case={case} retains DFS behavior"); }
            if case == 2 || case == 3 || case == 5 || case == 9 || case == 12 {
                assert_eq!(work[1], 0, "duplicate/zero/valid-path gates precede index");
            }
        }
    }
}

#[cfg(test)]
mod participation_marker_lifetime_tests {
    use super::*;

    fn clean(node: &mut WebCore) {
        node.layout.layout_dirty = false; node.layout.intrinsic_dirty = false;
        node.has_dirty_layout_descendant = false;
        node.layout.cached_intrinsic_w.set(17.0);
        for child in &mut node.children { clean(child); }
    }
    fn fixture(settled_marker: bool) -> Document {
        let mut doc = Document::new(); doc.root.node_id = 1;
        let style = std::sync::Arc::make_mut(&mut doc.root.style);
        style.box_.display = Display::ListItem;
        style.text.list_style_position = ListStylePosition::Inside;
        style.text.list_style_image = "memory:list-marker".into();
        style.marker_content = "fresh".into();
        let mut marker_style = ComputedStyle::default(); marker_style.text.visibility = false;
        marker_style.rare_mut().content = "'fresh'".into();
        style.marker_style = Some(std::sync::Arc::new(marker_style));
        let image = |id, source: &str| {
            let mut node = WebCore::new("img"); node.node_id = id;
            node.resolved_src = source.into(); node.attributes.insert("src", source); node
        };
        let mut marker = WebCore::new("::marker"); marker.node_id = 3; marker.text = "old".into();
        std::sync::Arc::make_mut(&mut marker.style).text.visibility = false;
        doc.root.children = vec![image(42, "memory:first"), image(43, "memory:second"), marker];
        if settled_marker { assert!(crate::css::cascade::sync_inside_text_marker(&mut doc.root)); }
        doc.rebuild_node_index(); clean(&mut doc.root); doc
    }
    fn loaded(node_id: u32, path: Vec<usize>, url: &str, pixels: &std::sync::Arc<Vec<u8>>) -> PendingImageResult {
        PendingImageResult::Loaded { node_id, path, target: PendingImageTarget::Element,
            url: url.into(), decoded: DecodedImage::Raster(pixels.clone(), 20, 10) }
    }

    #[test]
    fn participation_marker_receipt_invalidates_and_recollects_fresh_membership() {
        let mut doc = fixture(false);
        let mut sample = Some(RenderedResourceParticipation::collect(&doc.root));
        let storage = doc.root.children.as_ptr();
        assert!(sample.as_ref().unwrap().contains(&doc.root.children[1], true));
        assert!(!sample.as_ref().unwrap().contains(&doc.root.children[2], true));
        let changed = mark_image_layout_path_dirty(&mut doc.root, &doc.node_index,
            sample.as_ref().unwrap(), 42, &[0]);
        assert!(changed);
        if changed { sample = None; }
        assert!(sample.is_none());
        assert_eq!(doc.root.children.as_ptr(), storage);
        assert_eq!(doc.root.children.iter().map(|node| node.node_id).collect::<Vec<_>>(), [3, 42, 43]);
        let fresh = sample.get_or_insert_with(|| RenderedResourceParticipation::collect(&doc.root));
        assert!(fresh.contains(&doc.root.children[2], true));
        assert!(!fresh.contains(&doc.root.children[0], true));
        assert!(!mark_image_layout_path_dirty(&mut doc.root, &doc.node_index, fresh, 42, &[1]),
            "unchanged marker must return no invalidation receipt");
    }

    #[test]
    fn participation_two_message_marker_reorder_matches_split_poll_all_dirty_callers() {
        for kind in 0..3 {
            let run = |split| {
                let mut doc = fixture(false);
                let pixels = std::sync::Arc::new(vec![127; 20 * 10 * 4]);
                let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
                let first = match kind {
                    0 => PendingImageResult::Dimensions { node_id: 42, path: vec![0],
                        target: PendingImageTarget::Element, url: "memory:first".into(), width: 20, height: 10 },
                    1 => PendingImageResult::Failed { node_id: 42, path: vec![0],
                        target: PendingImageTarget::Element, url: "memory:first".into(), error: "test failure".into() },
                    _ => loaded(42, vec![0], "memory:first", &pixels),
                };
                tx.send(first).unwrap(); tx.send(loaded(43, vec![1], "memory:second", &pixels)).unwrap();
                let (_, work) = image_completion_preparation_tests::measure_work(|| {
                    if split {
                        assert!(doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO).needs_relayout);
                    }
                    assert!(doc.poll_pending_images_budgeted(if split { 1 } else { 2 }, std::time::Duration::ZERO).loaded_any);
                });
                let second = &doc.root.children[2]; assert_eq!(second.node_id, 43);
                assert_eq!((second.image_width, second.image_height), (20, 10));
                assert!(std::sync::Arc::ptr_eq(second.image_data.as_ref().unwrap(), &pixels));
                ((second.layout.layout_dirty, second.layout.intrinsic_dirty, second.has_dirty_layout_descendant), work)
            };
            let expected = run(true); let actual = run(false);
            assert_eq!(expected, ((true, true, true), [8, 6, 8]));
            assert_eq!(actual, expected, "first-message kind={kind}");
        }
    }

    #[test]
    fn participation_unchanged_marker_reuses_one_sample_for_two_messages() {
        let mut doc = fixture(true);
        let pixels = std::sync::Arc::new(vec![127; 20 * 10 * 4]);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        tx.send(loaded(42, vec![1], "memory:first", &pixels)).unwrap();
        tx.send(loaded(43, vec![2], "memory:second", &pixels)).unwrap();
        let (_, work) = image_completion_preparation_tests::measure_work(|| {
            let mut evidence = Some(ImagePollEvidence::default());
            let poll = doc.poll_pending_images_budgeted_inner(2, std::time::Duration::ZERO, &mut evidence);
            assert!(poll.needs_relayout && poll.loaded_any);
            assert_eq!(evidence.unwrap().participation_avoided_polls, 0);
        });
        assert_eq!(work, [4, 3, 4], "one four-node collection, not one collection per message");
        assert!(doc.root.children[2].layout.layout_dirty);
    }

    #[test]
    fn participation_invalidated_last_sample_is_not_reported_avoided() {
        let mut doc = fixture(false);
        let pixels = std::sync::Arc::new(vec![127; 20 * 10 * 4]);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        tx.send(loaded(42, vec![0], "memory:first", &pixels)).unwrap();
        let (_, work) = image_completion_preparation_tests::measure_work(|| {
            let mut evidence = Some(ImagePollEvidence::default());
            assert!(doc.poll_pending_images_budgeted_inner(1, std::time::Duration::ZERO, &mut evidence).needs_relayout);
            assert_eq!(evidence.unwrap().participation_avoided_polls, 0);
        });
        assert_eq!(work, [4, 3, 4], "retired sample's actual work remains counted");
    }
}

impl Document {
    pub(crate) fn mark_font_usage_changed(&mut self) {
        self.font_usage_generation = self.font_usage_generation.wrapping_add(1);
        self.font_usage_wide_generation = self.font_usage_generation;
        self.font_usage_changed_nodes.clear();
    }

    /// Paint-only text/value edits can update font demand without walking the DOM.
    pub(crate) fn mark_font_usage_changed_for_node(&mut self, id: u32) {
        if id == 0
            || (self.font_usage_changed_nodes.len() >= 64
                && !self.font_usage_changed_nodes.contains_key(&id))
            || self.font_usage_generation == u64::MAX
        {
            self.mark_font_usage_changed();
            return;
        }
        self.font_usage_generation += 1;
        self.font_usage_changed_nodes
            .insert(id, self.font_usage_generation);
    }

    pub(crate) fn note_scroll_action(&mut self, id: u32) {
        let serial = self.scroll_action_serial.entry(id).or_default();
        *serial = serial.wrapping_add(1);
    }

    pub fn new() -> Self {
        Self {
            root: WebCore::new("html"),
            custom_elements: super::CustomElementRegistry::default(),
            stylesheet: Stylesheet::default(),
            title: String::new(),
            arena: DomArena::new(),
            next_node_id: 1, // 0 = NodeId::NONE (reserved)
            node_index: HashMap::new(),
            kind: DocumentKind::Html,
            layout_store: crate::layout::layout_box::LayoutStore::new(),
            pending_nodes: HashMap::new(),
            template_contents: HashMap::new(),
            base_url: String::new(),
            navigation_url: None,
            document_hidden: false,
            linked_stylesheets: Vec::new(),
            document_stylesheets: Vec::new(),
            inline_stylesheet_cache: HashMap::new(),
            async_inline_stylesheet_slots: HashSet::new(),
            async_inline_stylesheet_requests: HashMap::new(),
            dynamic_style_slots: HashMap::new(),
            parser_style_slots: HashMap::new(),
            disabled_style_slots: HashSet::new(),
            resize_observers: None,
            disabled_shadow_style_owners: HashMap::new(),
            constructed_sheets: Default::default(),
            style_slots_out_of_order: false,
            inline_declaration_blocks: HashMap::new(),
            media_query_lists: Vec::new(),
            loaded_linked_stylesheets: HashMap::new(),
            loaded_stylesheet_slots: HashMap::new(),
            preserve_stylesheet_document_order: true,
            editor: Editor::new(),
            canvas_surfaces: crate::canvas::CanvasSurfaces::default(),
            media_states: crate::types::MediaStateMap::new(),
            event_targets: crate::dom::events::EventTargetMap::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            scroll_action_serial: HashMap::new(),
            anchor_scroll_deps: Vec::new(),
            popover_invokers: HashMap::new(),
            timeline_scrolls: Vec::new(),
            scrollbar_drag: None,
            resize_drag: None,
            hovered_box: 0,
            hover_suppress_count: 0,
            active_box: 0,
            focused_box: 0,
            mousedown_target: 0,
            pointer_activation_target: None,
            pointer_snapshot: None,
            pointer_buttons: 0,
            touch_contacts: None,
            keyboard_activation_target: None,
            keyboard_space_target: 0,
            last_click_target: 0,
            last_click_time: None,
            drag_source: 0,
            drag_start_doc_pt: (0.0, 0.0),
            drag_active: false,
            visited_urls: std::collections::HashSet::new(),
            custom_validity: HashMap::new(),
            validation_report: None,
            validation_report_dirty: false,
            validation_report_wake: None,
            doctype: 0,
            quirks: crate::html::doctype::QuirksMode::Quirks,
            character_set: "UTF-8".to_string(),
            traversals: crate::dom::traversal::TraversalStore::new(),
            ranges: crate::dom::range::RangeStore::new(),
            highlights: Default::default(),
            top_layer: Vec::new(),
            view_transition: None,
            scoped_view_transitions: None,
            worklets: None,
            dialog_states: HashMap::new(),
            listbox_anchors: HashMap::new(),
            listbox_active_options: HashMap::new(),
            suppress_range_updates: false,
            viewport_w: 0.0,
            viewport_h: 0.0,
            device_pixel_ratio: 1.0,
            keyboard_focus: false,
            caret_blink_epoch: std::time::Instant::now(),
            open_select: 0,
            open_picker: 0,
            picker_calendar: None,
            picker_time: None,
            dropdown_hover_idx: -1,
            dropdown_scroll: 0.0,
            // Transient interaction state, like the two popups beside it: a
            // fresh document is holding nothing.
            dragging_range: 0,
            range_drag_origin: String::new(),
            on_form_event: None,
            on_navigate: None,
            on_title_change: None,
            on_dom_mutation: None,
            on_visibility_change: None,
            active_animations: Vec::new(),
            animation_underlying_cache: Default::default(),
            use_instance_cache: Default::default(),
            use_instance_samples: Default::default(),
            animation_sample_time: None,
            style_change_pending: (false, 0),
            finished_animations: Vec::new(),
            transition_states: HashMap::new(),
            prev_styles: HashMap::new(),
            transition_style_refs: HashMap::new(),
            pseudo_effect_owners: HashMap::new(),
            starting_style_rendered: Default::default(),
            animation_overrides: HashMap::new(),
            custom_property_samples: Default::default(),
            custom_property_bases: HashMap::new(),
            custom_property_cascaded: HashMap::new(),
            animation_geometry_cache: Default::default(),
            needs_animation_frame: false,
            smooth_scrolls: Vec::new(),
            pending_scroll_events: Vec::new(),
            active_scroll_events: Vec::new(),
            running_scroll_steps: false,
            pending_scrollend_events: Vec::new(),
            tasks: std::collections::VecDeque::new(),
            user_scroll_end_deadlines: Vec::new(),
            scroll_state: Default::default(),
            scrollbar_drag_scrolled: false,
            content_visibility_auto_ids: Vec::new(),
            content_visibility_key: None,
            content_visibility_forced: 0,
            content_visibility_forced_nearest: false,
            content_visibility_smooth_target: 0,
            content_visibility_events: Vec::new(),
            hover_changed: false,
            hover_sensitive_nodes: HashSet::new(),
            // A new document has never had the author/UA cascade applied.
            // Reused renderers keep layout-engine cache state across pages, so
            // the document itself must force its first cascade even when the
            // viewport is unchanged and no media query boundary moved.
            style_dirty: true,
            native_state_dirty: false,
            native_state_geometry_reusable: false,
            svg_structure_dirty: Vec::new(),
            prev_hovered_box: 0,
            pending_announcements: Vec::new(),
            live_region_snapshots: HashMap::new(),
            live_regions_initialized: false,
            layout_generation: 0,
            document_serial: crate::types::document::next_document_serial(),
            font_usage_generation: 0,
            font_usage_wide_generation: 0,
            font_usage_changed_nodes: HashMap::new(),
            scroll_height_cache: std::cell::Cell::new(None),
            scroll_width_cache: std::cell::Cell::new(None),
            paged_layout: None,
            pending_images: None,
            image_load_errors: Vec::new(),
            images_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pending_stylesheets: None,
            stylesheet_publication: None,
            pending_stylesheet_base: None,
        }
    }

    /// Marks every ancestor of `id`, through shadow hosts, with
    /// `has_dirty_layout_descendant`. Every producer that sets a node's
    /// `layout_dirty` outside a layout pass calls this so `has_dirty_layout`
    /// can answer from the root.
    pub(crate) fn propagate_dirty_layout(&mut self, id: u32) {
        if let Some(path) = self.node_index.get(&id) {
            let mut node = &self.root;
            let valid = path.iter().all(|step| node.children.get(*step as usize)
                .map(|child| node = child).is_some()) && node.node_id == id;
            if valid {
                let mut node = &mut self.root;
                for step in path {
                    node.has_dirty_layout_descendant = true;
                    node = &mut node.children[*step as usize];
                }
                return;
            }
        }
        fn walk(node: &mut WebCore, id: u32) -> bool {
            if node.node_id == id { return true; }
            let found = node.shadow_root.as_mut()
                .is_some_and(|shadow| shadow.children.iter_mut().any(|child| walk(child, id)))
                || node.children.iter_mut().any(|child| walk(child, id));
            if found { node.has_dirty_layout_descendant = true; }
            found
        }
        walk(&mut self.root, id);
    }

    /// O(1): every dirty node's ancestors, through shadow hosts, carry
    /// `has_dirty_layout_descendant`, so the root summarises the tree.
    pub(crate) fn has_dirty_layout(&self) -> bool {
        let summary = self.root.layout.layout_dirty || self.root.has_dirty_layout_descendant;
        #[cfg(test)]
        {
            fn walk(node: &WebCore) -> bool {
                node.layout.layout_dirty
                    || node.has_dirty_layout_descendant
                    || node.children.iter().any(walk)
                    || node
                        .shadow_root
                        .as_ref()
                        .is_some_and(|shadow| shadow.children.iter().any(walk))
            }
            /// Ancestor chain (tag, layout_dirty, descendant bit) to the first dirty node.
            fn first_dirty(node: &WebCore, chain: &mut Vec<String>) -> bool {
                chain.push(format!("{}#{}({},{})", node.tag, node.node_id,
                    node.layout.layout_dirty, node.has_dirty_layout_descendant));
                let found = (chain.len() > 1 && (node.layout.layout_dirty || node.has_dirty_layout_descendant))
                    || node.children.iter().any(|child| first_dirty(child, chain))
                    || node.shadow_root.as_ref().is_some_and(|shadow| {
                        chain.push("#shadow".into());
                        let found = shadow.children.iter().any(|child| first_dirty(child, chain));
                        if !found { chain.pop(); }
                        found
                    });
                if !found { chain.pop(); }
                found
            }
            let tree = walk(&self.root);
            if summary != tree {
                let mut chain = Vec::new();
                first_dirty(&self.root, &mut chain);
                panic!("dirty layout summary {summary} disagrees with the tree {tree}: {}", chain.join(" > "));
            }
        }
        summary
    }

    pub fn animation_overrides_for(&self, element_id: u32) -> Option<&[(String, String)]> {
        let samples = self.animation_overrides.get(&element_id)?;
        if super::animation_runtime::samples_have_delayed_transform_hint(samples) {
            let values = &samples[..samples.len() - 1];
            return (!values.is_empty()).then_some(values);
        }
        Some(samples)
    }

    pub(crate) fn has_delayed_transform_hint(&self, element_id: u32) -> bool {
        self.animation_overrides.get(&element_id).is_some_and(|samples| {
            super::animation_runtime::samples_have_delayed_transform_hint(samples)
        })
    }

    /// Poll for linked stylesheets that arrived from background fetch threads.
    /// Returns true if the stylesheet changed and the caller should re-layout.
    pub fn poll_pending_stylesheets(&mut self) -> bool {
        self.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::from_secs(60))
    }

    pub(crate) fn stylesheet_media_matches(&self, media: &str) -> bool {
        let (width, height) = self.stylesheet.media_dimensions(self.viewport_w, self.viewport_h);
        crate::css::evaluate_media_for_device_pixel_ratio(media, width, height, self.device_pixel_ratio)
    }

    /// Whether author sheet `slot` (whose owner's media text is `media`)
    /// contributes to the cascade: its disabled flag is unset (cssom-1
    /// §6.1) and its media matches. The one activeness test for author
    /// slots; `media` alone decides only for sheets with no CSSOM object.
    pub(crate) fn author_slot_applies(&self, slot: usize, media: &str) -> bool {
        Self::sheet_applies(self.disabled_style_slots.contains(&slot), || self.stylesheet_media_matches(media))
    }

    /// The one activeness rule of an author sheet, document or shadow
    /// (cssom-1 §6.1, §4.2): its disabled flag unset and its media
    /// matching. `media_matches` runs only for an enabled sheet.
    pub(crate) fn sheet_applies(disabled: bool, media_matches: impl FnOnce() -> bool) -> bool {
        !disabled && media_matches()
    }

    /// The element owning inline author slot `slot`: a parser-created or a
    /// DOM-created (also streamed) `<style>`.
    fn inline_slot_owner(&self, slot: usize) -> Option<u32> {
        self.parser_style_slots.get(&slot).copied().or_else(|| self.dynamic_style_slots.iter()
            .find_map(|(owner, owned)| (*owned == Some(slot)).then_some(*owner)))
    }

    /// Inline slot `slot`'s sheet as its owner applies it: a prelude-less
    /// `@scope` scopes to the owning `<style>`'s parent element, or to the
    /// shadow host for one directly in a shadow root (css-cascade-6
    /// §2.2.1; WPT css-cascade `scope-implicit-*`, `scope-shadow-sharing`).
    /// Parsed sheets are shared by text between owners, so a sheet with such
    /// a block gets its own copy; any other sheet is returned as it is.
    pub(crate) fn scope_inline_slot_sheet(&self, slot: usize, sheet: std::sync::Arc<crate::css::Stylesheet>)
        -> std::sync::Arc<crate::css::Stylesheet>
    {
        if !sheet.has_implicit_scopes() {
            return sheet;
        }
        let root = self.inline_slot_owner(slot).map_or(0, |owner| self.parent_node(owner));
        if root == 0 || crate::dom::events::is_document_target(root) {
            return sheet;
        }
        let mut scoped = (*sheet).clone();
        scoped.scope_implicit_roots_from(0, root);
        std::sync::Arc::new(scoped)
    }

    pub(crate) fn add_streamed_inline_stylesheet(&mut self, css: String, media: String) -> bool {
        if self.stylesheet.device_pixel_ratio() != self.device_pixel_ratio {
            self.reevaluate_stylesheet_media(self.viewport_w, self.viewport_h);
        }
        let source: std::sync::Arc<str> = css.into();
        let slot = self.document_stylesheets.len();
        let active = self.author_slot_applies(slot, &media);
        self.document_stylesheets.push(DocumentStylesheet::Inline {
            css: source.clone(),
            media,
        });
        if active {
            let sheet = self.scope_inline_slot_sheet(slot, crate::parsed_inline_stylesheet(&source, &self.base_url));
            self.stylesheet.append_fragment((*sheet).clone());
            self.inline_stylesheet_cache.insert(
                slot,
                CachedInlineStylesheet {
                    source,
                    base_url: self.base_url.clone(),
                    sheet,
                },
            );
            // The append went after the adopted tail: re-place it.
            if self.constructed_sheets.has_document_tail() {
                self.rebuild_author_aggregate_from_sources();
            }
        }
        active
    }

    pub(crate) fn reserve_streamed_inline_stylesheet(&mut self, css: String, media: String) {
        self.preserve_stylesheet_document_order = true;
        let slot = self.document_stylesheets.len();
        self.document_stylesheets.push(DocumentStylesheet::Inline { css: css.into(), media });
        self.async_inline_stylesheet_slots.insert(slot);
    }

    pub(crate) fn has_pending_async_inline_stylesheets(&self) -> bool {
        self.async_inline_stylesheet_slots.iter().any(|slot| {
            let Some(DocumentStylesheet::Inline { css, media }) = self.document_stylesheets.get(*slot) else {
                return false;
            };
            self.author_slot_applies(*slot, media)
                && !self.inline_stylesheet_cache.get(slot).is_some_and(|cached| {
                    cached.base_url == self.base_url
                        && (std::sync::Arc::ptr_eq(&cached.source, css) || cached.source.as_ref() == css.as_ref())
                })
        })
    }

    pub(crate) fn take_inline_stylesheet_requests(&mut self) -> Vec<(usize, std::sync::Arc<str>, String, String)> {
        let mut requests = Vec::new();
        for &slot in &self.async_inline_stylesheet_slots {
            let Some(DocumentStylesheet::Inline { css, media }) = self.document_stylesheets.get(slot) else {
                self.async_inline_stylesheet_requests.remove(&slot);
                continue;
            };
            if !self.author_slot_applies(slot, media) {
                continue;
            }
            let matches = |source: &std::sync::Arc<str>, base: &str| {
                base == self.base_url
                    && (std::sync::Arc::ptr_eq(source, css) || source.as_ref() == css.as_ref())
            };
            if self.inline_stylesheet_cache.get(&slot).is_some_and(|cached| matches(&cached.source, &cached.base_url))
                || self.async_inline_stylesheet_requests.get(&slot).is_some_and(|(source, base)| matches(source, base))
            {
                continue;
            }
            self.async_inline_stylesheet_requests.insert(slot, (css.clone(), self.base_url.clone()));
            requests.push((slot, css.clone(), self.base_url.clone(), media.clone()));
        }
        // Most polls find only installed or in-flight sources. Preserve document
        // request order without copying and sorting all of those slots again.
        requests.sort_unstable_by_key(|request| request.0);
        #[cfg(test)]
        inline_request_admission_tests::record_sorted(requests.len());
        requests
    }

    /// Bring DOM-created `<style>` elements into the author cascade after a
    /// tree or text mutation. Parser-created sheets already have their slots.
    pub(crate) fn sync_dynamic_style_sheets(&mut self) {
        let ids: Vec<u32> = self.dynamic_style_slots.keys().copied().collect();
        let mut changed = false;
        let mut created = false;
        for id in ids {
            if self.dynamic_style_slots[&id].is_none() && self.tag_name(id) == Some("link") { continue; }
            if let Some(slot) = self.dynamic_style_slots[&id]
                && matches!(self.document_stylesheets[slot], DocumentStylesheet::Linked { .. })
            {
                if self.connected_stylesheet_link_url(id).is_none() {
                    self.dynamic_style_slots.insert(id, None);
                    self.retire_dynamic_link_slot(slot);
                    changed = true;
                } else {
                    let media = self.get_attribute_ns(id, "", "media").unwrap_or_default();
                    if let DocumentStylesheet::Linked { media: old, .. } = &mut self.document_stylesheets[slot]
                        && *old != media
                    {
                        *old = media;
                        changed = true;
                    }
                }
                continue;
            }
            // A `<style>` in a shadow tree styles that tree
            // (`Document::resync_shadow_style_sources`), never the document.
            let connected = self.is_connected(id)
                && self.arena.shadow_host_of(crate::dom::arena::NodeId(id)).is_none();
            let css = if connected {
                self.text_content(id)
            } else {
                String::new()
            };
            let media = if connected {
                self.get_attribute(id, "media").unwrap_or_default()
            } else {
                String::new()
            };
            if let Some(slot) = self.dynamic_style_slots[&id] {
                let text_matches = matches!(&self.document_stylesheets[slot],
                    DocumentStylesheet::Inline { css: old, .. } if old.as_ref() == css);
                if (!connected || !text_matches) && self.detach_author_style_handle(slot) {
                    self.dynamic_style_slots.insert(id, None);
                    changed = true;
                }
            }
            let slot = match self.dynamic_style_slots[&id] {
                Some(slot) => slot,
                None if connected => {
                    let slot = self.document_stylesheets.len();
                    self.dynamic_style_slots.insert(id, Some(slot));
                    self.document_stylesheets.push(DocumentStylesheet::Inline {
                        css: std::sync::Arc::from(""),
                        media: String::new(),
                    });
                    created = true;
                    slot
                }
                None => continue,
            };
            let current = &self.document_stylesheets[slot];
            if matches!(current, DocumentStylesheet::Inline { css: old_css, media: old_media }
                if old_css.as_ref() == css && old_media == &media)
            {
                continue;
            }
            // HTML "update a style block": new text is a new CSSStyleSheet,
            // whose disabled flag starts unset (a media change keeps the sheet).
            if !matches!(current, DocumentStylesheet::Inline { css: old_css, .. } if old_css.as_ref() == css) {
                self.disabled_style_slots.remove(&slot);
            }
            self.document_stylesheets[slot] = DocumentStylesheet::Inline {
                css: css.into(),
                media,
            };
            changed = true;
        }
        // cssom-1 §6.2: sheets cascade in tree order of their owners; a new
        // slot is appended, so check whether its owner sits before others.
        if created && !self.style_slots_out_of_order {
            self.style_slots_out_of_order = self.compute_author_slot_order().iter().enumerate()
                .any(|(position, slot)| position != *slot);
        }
        if changed {
            self.rebuild_author_stylesheet_from_document_order();
            self.stylesheet
                .resolve_variables_for_viewport(self.viewport_w, self.viewport_h);
            self.stylesheet.rebuild_index();
            self.style_dirty = true;
        }
    }

    /// Poll already queued stylesheet work without waiting for workers.
    /// A zero `max_time` disables the time limit; `max_sheets` is still honored.
    /// Frame callers use bounded polls and coalesce visual work separately.
    pub fn poll_pending_stylesheets_budgeted(
        &mut self,
        max_sheets: usize,
        max_time: std::time::Duration,
    ) -> bool {
        let mut appended = None;
        self.poll_pending_stylesheets_with_appended_rules(max_sheets, max_time, &mut appended)
    }

    /// Reports only a plain, ordered suffix of newly installed author rules.
    /// This does not suppress the existing style invalidation or resolve whether
    /// those rules match the live DOM; callers must handle that independently.
    pub(crate) fn poll_pending_stylesheets_with_appended_rules(
        &mut self,
        max_sheets: usize,
        max_time: std::time::Duration,
        appended: &mut Option<std::ops::Range<usize>>,
    ) -> bool {
        self.poll_pending_stylesheets_with_status(max_sheets, max_time, appended, &mut None, &mut false)
    }

    pub(crate) fn poll_pending_stylesheets_with_status(
        &mut self,
        max_sheets: usize,
        max_time: std::time::Duration,
        appended: &mut Option<std::ops::Range<usize>>,
        added: &mut Option<std::ops::Range<usize>>,
        queue_drained: &mut bool,
    ) -> bool {
        *queue_drained = false;
        *appended = None;
        *added = None;
        let media_changed = self.stylesheet.device_pixel_ratio() != self.device_pixel_ratio;
        if media_changed {
            self.reevaluate_stylesheet_media(self.viewport_w, self.viewport_h);
        }
        let Some(rx) = self.pending_stylesheets.take() else {
            *queue_drained = true;
            return false;
        };
        if max_sheets == 0 {
            self.pending_stylesheets = Some(rx);
            return false;
        }
        let mut published = self.stylesheet_publication.as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(|publication| publication.take_ready()).unwrap_or_default().into_iter();
        let published_count = published.len();
        let batch_limit = max_sheets.saturating_add(published_count);
        let rebuild_from_document_order =
            self.preserve_stylesheet_document_order && !self.document_stylesheets.is_empty();
        let initial_rules = self.stylesheet.rules.len();
        let mut append_only = rebuild_from_document_order && !media_changed;
        let mut additions_only = !media_changed;
        let mut added_range = None;
        let start = std::time::Instant::now();
        let time_limited = !max_time.is_zero();
        let mut disconnected = false;
        let mut changed = false;
        let mut rebuild_needed = false;
        let mut variables_changed = false;
        let mut inline_changed = false;
        let mut changed_urls = HashSet::new();
        let mut author_copies = HashMap::new();
        let mut active_linked_urls = None;
        if rebuild_from_document_order {
            let mut results = Vec::new();
            loop {
                match published.next().map(Ok).unwrap_or_else(|| rx.try_recv()) {
                    Ok(item) => results.push(item),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        *queue_drained = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        *queue_drained = true;
                        disconnected = true;
                        break;
                    }
                }
                if results.len() >= batch_limit || (published.len() == 0 && time_limited && start.elapsed() >= max_time) {
                    break;
                }
            }
            results.sort_by_key(|update| update.slot);
            // Inline import publications are complete snapshots of one source.
            // Only its latest valid snapshot can affect this frame; fragments
            // and obsolete source/base results still take their normal paths.
            let mut latest_inline = HashMap::new();
            for (position, update) in results.iter().enumerate() {
                if update.kind != crate::types::StylesheetUpdateKind::Replace {
                    continue;
                }
                let Some((source, base_url, _)) = &update.inline_source else { continue; };
                if base_url != &self.base_url { continue; }
                if let Some(DocumentStylesheet::Inline { css, .. }) = self.document_stylesheets.get(update.slot)
                    && (std::sync::Arc::ptr_eq(source, css) || source.as_ref() == css.as_ref())
                {
                    latest_inline.insert(update.slot, position);
                }
            }
            let mut position = 0;
            results.retain(|update| {
                let keep = update.inline_source.is_none()
                    || update.kind != crate::types::StylesheetUpdateKind::Replace
                    || latest_inline.get(&update.slot).is_none_or(|last| *last == position);
                position += 1;
                keep
            });
            let cache_slots = results.len() > 1;
            #[cfg(test)]
            let cache_slots = cache_slots && !SLOT_ELIGIBILITY_ORIGINAL.get();
            let mut eligibility = cache_slots.then(SlotEligibilityCache::default);
            // Installation changes sheet stores, not topology. Shadow refresh
            // occurs after this loop; source/media/store checks remain live.
            let mut replacement_topology = None;
            for update in results {
                let _profile_merge = crate::profile::span(crate::profile::Phase::CssHandoffMerge);
                let crate::types::PendingStylesheetResult {
                    slot: idx,
                    url: css_url,
                    sheet,
                    kind,
                    prepared,
                    inline_source,
                    media,
                    ..
                } = update;
                if let Some((source, base_url, parsed)) = inline_source {
                    let Some(DocumentStylesheet::Inline { css, media }) = self.document_stylesheets.get(idx) else {
                        continue;
                    };
                    if !self.async_inline_stylesheet_slots.contains(&idx)
                        || base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&source, css) || source.as_ref() == css.as_ref())
                    {
                        continue;
                    }
                    let active = self.author_slot_applies(idx, media);
                    let previous = self.inline_stylesheet_cache.get(&idx);
                    let already_installed = previous.is_some_and(|cached| {
                        cached.base_url == base_url
                            && (std::sync::Arc::ptr_eq(&cached.source, &source) || cached.source.as_ref() == source.as_ref())
                            && std::sync::Arc::ptr_eq(&cached.sheet, &parsed)
                    });
                    let old_variables = previous.is_some_and(|cached| cached.sheet.may_change_root_variables());
                    let append_in_order = active && !rebuild_needed && previous.is_none()
                        && match eligibility.as_mut() {
                            Some(cache) => self.can_append_inline_stylesheet_slot_with_facts(idx, cache),
                            None => self.can_append_inline_stylesheet_slot(idx),
                        };
                    self.async_inline_stylesheet_requests.remove(&idx);
                    if already_installed {
                        continue;
                    }
                    // The owner's own copy for a prelude-less `@scope`
                    // (`scope_inline_slot_sheet`); the installed check above
                    // compares the shared parse.
                    let scoped = self.scope_inline_slot_sheet(idx, parsed.clone());
                    let sheet = if std::sync::Arc::ptr_eq(&scoped, &parsed) { sheet } else { (*scoped).clone() };
                    self.inline_stylesheet_cache.insert(idx, CachedInlineStylesheet { source, base_url, sheet: scoped });
                    if active {
                        inline_changed = true;
                        variables_changed |= old_variables || sheet.may_change_root_variables();
                        if append_in_order {
                            let plain = sheet.is_plain_rules_fragment()
                                && !sheet.may_change_root_variables();
                            append_only &= plain;
                            additions_only &= plain;
                            track_added_rule_range(&mut added_range, self.stylesheet.rules.len(), sheet.rules.len());
                            self.stylesheet.append_fragment(sheet);
                        } else {
                            append_only = false;
                            author_copies.insert(idx, sheet);
                            rebuild_needed = true;
                        }
                        changed = true;
                    }
                    continue;
                }
                if kind == crate::types::StylesheetUpdateKind::Replace
                    && self.identical_linked_replacement(idx, &css_url, &media, &sheet, &mut replacement_topology)
                    && prepared.as_ref().is_none_or(|(author, slot)| {
                        crate::css::cascade_preparation::same_sheet_source(author, &sheet)
                            && crate::css::cascade_preparation::same_sheet_source(slot, &sheet)
                            && author.source_count == sheet.source_count
                            && slot.source_count == sheet.source_count
                    })
                {
                    // Both installed stores already contain this terminal source.
                    // Keep their identities and the clean aggregate unchanged.
                    continue;
                }
                let (mut author_copy, mut slot_copy) = prepared
                    .map_or((None, None), |(author, slot)| (Some(author), Some(slot)));
                let replace = kind == crate::types::StylesheetUpdateKind::Replace;
                // A source-less empty fragment only records completion. Source
                // counts feed shadow-sheet signatures; replacements can remove rules.
                if !replace
                    && sheet.source_count == 0
                    && sheet.rules.is_empty()
                    && sheet.is_plain_rules_fragment()
                {
                    self.loaded_stylesheet_slots
                        .entry(idx)
                        .or_insert_with(|| slot_copy.take().unwrap_or_else(|| sheet.clone()));
                    self.loaded_linked_stylesheets.entry(css_url).or_insert(sheet);
                    continue;
                }
                let affects_active_styles = media_changed
                    || !self.linked_publication_has_only_inactive_consumers(
                        idx, &css_url, &mut active_linked_urls);
                if affects_active_styles {
                    changed_urls.insert(css_url.clone());
                    variables_changed |= sheet.may_change_root_variables();
                    if replace {
                        variables_changed |= self
                            .loaded_stylesheet_slots
                            .get(&idx)
                            .is_some_and(crate::css::Stylesheet::may_change_root_variables);
                    }
                    let append_in_order = !replace
                        && !rebuild_needed
                        && match eligibility.as_mut() {
                            Some(cache) => self.can_append_linked_stylesheet_fragment_with_facts(idx, &css_url, cache),
                            None => self.can_append_linked_stylesheet_fragment(idx, &css_url),
                        };
                    if append_in_order {
                        let plain = sheet.is_plain_rules_fragment()
                            && !sheet.may_change_root_variables();
                        append_only &= plain;
                        additions_only &= plain;
                        track_added_rule_range(&mut added_range, self.stylesheet.rules.len(), sheet.rules.len());
                        self.stylesheet.append_fragment(
                            author_copy.take().unwrap_or_else(|| sheet.clone()),
                        );
                    } else if !replace
                        && !rebuild_needed
                        && let Some(at) = match eligibility.as_mut() {
                            Some(cache) => self.plain_fragment_insert_index_with_facts(idx, &css_url, &sheet, cache),
                            None => self.plain_fragment_insert_index(idx, &css_url, &sheet),
                        }
                    {
                        append_only = false;
                        track_added_rule_range(&mut added_range, at, sheet.rules.len());
                        self.stylesheet
                            .insert_plain_rules_fragment(
                                at, author_copy.take().unwrap_or_else(|| sheet.clone()),
                            );
                    } else {
                        append_only = false;
                        rebuild_needed = true;
                    }
                    if rebuild_needed && self.document_stylesheets.get(idx).is_some_and(|entry| {
                        matches!(entry, DocumentStylesheet::Linked { media, .. }
                            if self.author_slot_applies(idx, media))
                    }) {
                        let author = author_copy.take().unwrap_or_else(|| sheet.clone());
                        if replace {
                            author_copies.insert(idx, author);
                        } else {
                            // A fragment is not a complete slot snapshot: retain its
                            // installed prefix once, then move subsequent fragments.
                            author_copies.entry(idx).or_insert_with(|| {
                                self.loaded_stylesheet_slots.get(&idx).cloned().unwrap_or_default()
                            }).append_fragment(author);
                        }
                    }
                }
                if replace {
                    self.loaded_stylesheet_slots.insert(
                        idx, slot_copy.take().unwrap_or_else(|| sheet.clone()),
                    );
                    self.loaded_linked_stylesheets.insert(css_url, sheet);
                } else {
                    let slot_sheet = slot_copy.take().unwrap_or_else(|| sheet.clone());
                    match self.loaded_stylesheet_slots.entry(idx) {
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            entry.get_mut().append_fragment(slot_sheet);
                        }
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(slot_sheet);
                        }
                    }
                    match self.loaded_linked_stylesheets.entry(css_url) {
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            entry.get_mut().append_fragment(sheet);
                        }
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(sheet);
                        }
                    }
                }
                changed |= affects_active_styles;
            }
        } else {
            let mut processed = 0usize;
            let mut last_slot = self.loaded_stylesheet_slots.keys().copied().max();
            loop {
                match published.next().map(Ok).unwrap_or_else(|| rx.try_recv()) {
                    Ok(update)
                        if update.kind == crate::types::StylesheetUpdateKind::Fragment
                            && update.sheet.source_count == 0
                            && update.sheet.rules.is_empty()
                            && update.sheet.is_plain_rules_fragment() =>
                    {
                        self.loaded_stylesheet_slots
                            .entry(update.slot)
                            .or_insert(update.sheet);
                        processed += 1;
                    }
                    Ok(update) => {
                        let _profile_merge = crate::profile::span(crate::profile::Phase::CssHandoffMerge);
                        let crate::types::PendingStylesheetResult {
                            slot, sheet, kind, prepared, ..
                        } = update;
                        if self.pending_stylesheet_base.is_none() {
                            self.pending_stylesheet_base = Some(self.stylesheet.clone());
                        }
                        let replace = kind == crate::types::StylesheetUpdateKind::Replace;
                        if replace {
                            variables_changed |= self
                                .loaded_stylesheet_slots
                                .get(&slot)
                                .is_some_and(crate::css::Stylesheet::may_change_root_variables);
                        }
                        rebuild_needed |= replace || last_slot.is_some_and(|last| slot < last);
                        last_slot = Some(last_slot.map_or(slot, |last| last.max(slot)));
                        variables_changed |= sheet.may_change_root_variables();
                        additions_only &= sheet.is_plain_rules_fragment()
                            && !sheet.may_change_root_variables();
                        if !rebuild_needed {
                            track_added_rule_range(&mut added_range, self.stylesheet.rules.len(), sheet.rules.len());
                            self.stylesheet.append_fragment(
                                prepared.map_or_else(|| sheet.clone(), |(author, _)| author),
                            );
                        }
                        if replace {
                            self.loaded_stylesheet_slots.insert(slot, sheet);
                        } else {
                            match self.loaded_stylesheet_slots.entry(slot) {
                                std::collections::hash_map::Entry::Occupied(mut entry) => {
                                    entry.get_mut().append_fragment(sheet);
                                }
                                std::collections::hash_map::Entry::Vacant(entry) => {
                                    entry.insert(sheet);
                                }
                            }
                        }
                        processed += 1;
                        changed = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        *queue_drained = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        *queue_drained = true;
                        disconnected = true;
                        break;
                    }
                }
                if processed >= batch_limit || (published.len() == 0 && time_limited && start.elapsed() >= max_time) {
                    break;
                }
            }
        }
        if !disconnected {
            self.pending_stylesheets = Some(rx);
        }
        if !changed {
            return false;
        }
        let _profile_merge = crate::profile::span(crate::profile::Phase::CssHandoffMerge);
        if rebuild_from_document_order && rebuild_needed {
            let _profile_aggregate = crate::profile::span(crate::profile::Phase::CssHandoffAggregate);
            self.rebuild_author_stylesheet_with_copies(author_copies);
        } else if rebuild_needed {
            if let Some(base) = &self.pending_stylesheet_base {
                let _profile_aggregate = crate::profile::span(crate::profile::Phase::CssHandoffAggregate);
                let print_media_size = self.stylesheet.print_media_size();
                self.stylesheet = base.clone();
                self.stylesheet.set_print_media_size(print_media_size);
                let mut slots: Vec<_> = self.loaded_stylesheet_slots.iter().collect();
                slots.sort_by_key(|(idx, _)| **idx);
                for (_, sheet) in slots {
                    self.stylesheet.append_fragment(sheet.clone());
                }
            }
        }
        // Appends and inserts above place author sheets as if they were the
        // aggregate's tail; with `document.adoptedStyleSheets` present the
        // adopted sheets are the tail (CSSOM §6.1), so rebuild in order.
        if self.constructed_sheets.has_document_tail() {
            self.rebuild_author_stylesheet_from_document_order();
            rebuild_needed = true;
        }
        self.stylesheet.set_media_environment(self.viewport_w, self.viewport_h, self.device_pixel_ratio);
        if rebuild_needed || variables_changed || inline_changed {
            let _profile_variables = crate::profile::span(crate::profile::Phase::CssHandoffVariables);
            self.stylesheet
                .resolve_variables_for_viewport(self.viewport_w, self.viewport_h);
        } else {
            let _profile_index = crate::profile::span(crate::profile::Phase::CssHandoffIndex);
            self.stylesheet.rebuild_index();
        }
        if !changed_urls.is_empty() {
            let _profile_shadow = crate::profile::span(crate::profile::Phase::CssHandoffShadow);
            self.refresh_shadow_linked_stylesheets_for(&changed_urls);
        }
        if append_only && !rebuild_needed && !variables_changed
            && self.stylesheet.rules.len() > initial_rules
        {
            *appended = Some(initial_rules..self.stylesheet.rules.len());
        }
        if additions_only && !rebuild_needed && !variables_changed {
            *added = added_range;
        }
        self.style_dirty = true;
        true
    }

    fn identical_linked_replacement(&self, idx: usize, url: &str, media: &str,
        sheet: &crate::css::Stylesheet, topology: &mut Option<bool>,
    ) -> bool {
        // Reuse the ordered aggregate's existing clean-source contract. A dirty
        // document, changed environment or incomplete aggregate takes the old path.
        if !self.resize_preserves_author_aggregate(self.viewport_w, self.viewport_h,
            crate::css::color_scheme_preference())
        { return false; }
        let Some(DocumentStylesheet::Linked { href, media: installed_media }) =
            self.document_stylesheets.get(idx)
        else { return false; };
        if installed_media != media || !self.author_slot_applies(idx, installed_media)
            || crate::html::resolve_url(href, &self.base_url) != url
        { return false; }
        // Shared URL stores can serve other slots and shadow roots. Keep their
        // canonical refresh semantics until each consumer is authenticated.
        if self.document_stylesheets.iter().enumerate().any(|(slot, entry)| {
            slot != idx && matches!(entry, DocumentStylesheet::Linked { href, .. }
                if crate::html::resolve_url(href, &self.base_url) == url)
        }) { return false; }
        let Some(slot) = self.loaded_stylesheet_slots.get(&idx) else { return false; };
        let Some(shared) = self.loaded_linked_stylesheets.get(url) else { return false; };
        let same = |installed: &crate::css::Stylesheet| {
            installed.source_count == sheet.source_count
                && crate::css::cascade_preparation::same_sheet_source(installed, sheet)
        };
        if !same(slot) || !same(shared) { return false; }
        let scan = || {
            #[cfg(test)]
            record_linked_replacement_topology(0);
            let mut shadow_or_projection = false;
            Self::walk_all(&self.root, &mut |node| {
                #[cfg(test)]
                record_linked_replacement_topology(1);
                shadow_or_projection |= node.shadow_root.is_some()
                    || crate::types::is_projected_slot_subtree(node);
            });
            shadow_or_projection
        };
        #[cfg(test)]
        if LINKED_REPLACEMENT_ORIGINAL_TOPOLOGY.get() { return !scan(); }
        !*topology.get_or_insert_with(scan)
    }

    fn linked_publication_has_only_inactive_consumers(
        &self, idx: usize, url: &str, active_urls: &mut Option<HashSet<String>>,
    ) -> bool {
        let Some(DocumentStylesheet::Linked { href, media }) = self.document_stylesheets.get(idx)
        else { return false; };
        if self.author_slot_applies(idx, media)
            || crate::html::resolve_url(href, &self.base_url) != url
        { return false; }
        // URL storage is shared with shadow sheets. Capture active consumers
        // lazily once per batch, not once per inactive source or fragment.
        let active_urls = active_urls.get_or_insert_with(|| {
            let mut urls = HashSet::new();
            for (slot, entry) in self.document_stylesheets.iter().enumerate() {
                if let DocumentStylesheet::Linked { href, media } = entry
                    && self.author_slot_applies(slot, media)
                {
                    urls.insert(crate::html::resolve_url(href, &self.base_url));
                }
            }
            Self::walk_all(&self.root, &mut |node| {
                if let Some(shadow) = &node.shadow_root {
                    for entry in &shadow.document_stylesheets {
                        if let DocumentStylesheet::Linked { href, media } = entry
                            && self.stylesheet_media_matches(media)
                        {
                            urls.insert(href.clone());
                            urls.insert(crate::html::resolve_url(href, &self.base_url));
                        }
                    }
                }
            });
            urls
        });
        !active_urls.contains(url)
    }

    #[cfg(test)]
    fn can_append_inline_stylesheet_slot_original(&self, idx: usize) -> bool {
        let media_matches = |slot: usize, media: &str| !self.disabled_style_slots.contains(&slot) && eligibility_media(self, media);
        let resolve = |href: &str| eligibility_url(self, href);
        let mut active_rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        for (slot, entry) in self.document_stylesheets.iter().enumerate() {
            let sheet = match entry {
                DocumentStylesheet::Inline { css, media }
                    if media_matches(slot, media) =>
                {
                    let Some(cached) = self.inline_stylesheet_cache.get(&slot) else {
                        if self.async_inline_stylesheet_slots.contains(&slot) {
                            continue;
                        }
                        return false;
                    };
                    if cached.base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&cached.source, css)
                            || cached.source.as_ref() == css.as_ref())
                    {
                        return false;
                    }
                    Some(cached.sheet.as_ref())
                }
                DocumentStylesheet::Linked { href, media }
                    if media_matches(slot, media) =>
                {
                    let url = resolve(href);
                    self.loaded_stylesheet_slots.get(&slot)
                        .or_else(|| self.loaded_linked_stylesheets.get(&url))
                }
                _ => None,
            };
            if let Some(sheet) = sheet {
                if slot > idx {
                    return false;
                }
                active_rules += sheet.rules.len();
            }
        }
        active_rules == self.stylesheet.rules.len()
    }

    #[cfg(test)]
    fn can_append_linked_stylesheet_fragment_original(&self, idx: usize, css_url: &str) -> bool {
        let media_matches = |slot: usize, media: &str| !self.disabled_style_slots.contains(&slot) && eligibility_media(self, media);
        let resolve = |href: &str| eligibility_url(self, href);
        let Some(DocumentStylesheet::Linked { href, media }) = self.document_stylesheets.get(idx)
        else {
            return false;
        };
        if !media_matches(idx, media)
            || resolve(href) != css_url
        {
            return false;
        }
        for (later_idx, later) in self.document_stylesheets.iter().enumerate() {
            if let DocumentStylesheet::Linked { href, .. } = later {
                if later_idx != idx && resolve(href) == css_url {
                    return false;
                }
            }
            if later_idx <= idx {
                continue;
            }
            match later {
                DocumentStylesheet::Inline { media, .. }
                    if media_matches(later_idx, media)
                        && (!self.async_inline_stylesheet_slots.contains(&later_idx)
                            || self.inline_stylesheet_cache.contains_key(&later_idx)) =>
                {
                    return false;
                }
                DocumentStylesheet::Linked { href, media }
                    if media_matches(later_idx, media)
                        && (self.loaded_stylesheet_slots.contains_key(&later_idx)
                            || self
                                .loaded_linked_stylesheets
                                .contains_key(&resolve(href))) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    #[cfg(test)]
    fn plain_fragment_insert_index_original(
        &self,
        idx: usize,
        css_url: &str,
        fragment: &crate::css::Stylesheet,
    ) -> Option<usize> {
        let media_matches = |slot: usize, media: &str| !self.disabled_style_slots.contains(&slot) && eligibility_media(self, media);
        let resolve = |href: &str| eligibility_url(self, href);
        if !fragment.is_plain_rules_fragment() {
            return None;
        }
        let Some(DocumentStylesheet::Linked { href, media }) = self.document_stylesheets.get(idx)
        else {
            return None;
        };
        if !media_matches(idx, media)
            || resolve(href) != css_url
        {
            return None;
        }

        let mut active_rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        let mut later_rules = 0usize;
        for (slot, entry) in self.document_stylesheets.iter().enumerate() {
            let sheet = match entry {
                DocumentStylesheet::Inline { css, media }
                    if media_matches(slot, media) =>
                {
                    let Some(cached) = self.inline_stylesheet_cache.get(&slot) else {
                        if self.async_inline_stylesheet_slots.contains(&slot) {
                            continue;
                        }
                        return None;
                    };
                    if cached.base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&cached.source, css)
                            || cached.source.as_ref() == css.as_ref())
                    {
                        return None;
                    }
                    Some(cached.sheet.as_ref())
                }
                DocumentStylesheet::Linked { href, media }
                    if media_matches(slot, media) =>
                {
                    let url = resolve(href);
                    if slot != idx && url == css_url {
                        return None;
                    }
                    self.loaded_stylesheet_slots
                        .get(&slot)
                        .or_else(|| self.loaded_linked_stylesheets.get(&url))
                }
                _ => None,
            };
            if let Some(sheet) = sheet {
                active_rules += sheet.rules.len();
                if slot > idx {
                    later_rules += sheet.rules.len();
                }
            }
        }
        (active_rules == self.stylesheet.rules.len())
            .then_some(self.stylesheet.rules.len() - later_rules)
    }

    fn can_append_inline_stylesheet_slot(&self, idx: usize) -> bool {
        #[cfg(test)]
        if SLOT_ELIGIBILITY_ORIGINAL.get() { return self.can_append_inline_stylesheet_slot_original(idx); }
        self.can_append_inline_stylesheet_slot_with_facts(idx, &mut DirectSlotEligibility)
    }

    fn can_append_linked_stylesheet_fragment(&self, idx: usize, css_url: &str) -> bool {
        #[cfg(test)]
        if SLOT_ELIGIBILITY_ORIGINAL.get() { return self.can_append_linked_stylesheet_fragment_original(idx, css_url); }
        self.can_append_linked_stylesheet_fragment_with_facts(idx, css_url, &mut DirectSlotEligibility)
    }

    fn plain_fragment_insert_index(&self, idx: usize, css_url: &str,
        fragment: &crate::css::Stylesheet,
    ) -> Option<usize> {
        #[cfg(test)]
        if SLOT_ELIGIBILITY_ORIGINAL.get() { return self.plain_fragment_insert_index_original(idx, css_url, fragment); }
        self.plain_fragment_insert_index_with_facts(idx, css_url, fragment, &mut DirectSlotEligibility)
    }

    fn can_append_inline_stylesheet_slot_with_facts<F: SlotEligibilityLookup>(&self, idx: usize, cache: &mut F) -> bool {
        // Slot offsets below assume slot order is cascade order.
        if self.style_slots_out_of_order { return false; }
        let mut active_rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        for (slot, entry) in self.document_stylesheets.iter().enumerate() {
            let sheet = match entry {
                DocumentStylesheet::Inline { css, media } if cache.active(self, slot, media) => {
                    let Some(cached) = self.inline_stylesheet_cache.get(&slot) else {
                        if self.async_inline_stylesheet_slots.contains(&slot) { continue; }
                        return false;
                    };
                    if cached.base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&cached.source, css) || cached.source.as_ref() == css.as_ref())
                    { return false; }
                    Some(cached.sheet.as_ref())
                }
                DocumentStylesheet::Linked { href, media } if cache.active(self, slot, media) => {
                    let url = cache.url(self, slot, href);
                    self.loaded_stylesheet_slots.get(&slot)
                        .or_else(|| self.loaded_linked_stylesheets.get(url.as_ref()))
                }
                _ => None,
            };
            if let Some(sheet) = sheet {
                if slot > idx { return false; }
                active_rules += sheet.rules.len();
            }
        }
        active_rules == self.stylesheet.rules.len()
    }

    fn can_append_linked_stylesheet_fragment_with_facts<F: SlotEligibilityLookup>(&self, idx: usize, css_url: &str,
        cache: &mut F,
    ) -> bool {
        if self.style_slots_out_of_order { return false; }
        let Some(DocumentStylesheet::Linked { href, media }) = self.document_stylesheets.get(idx)
            else { return false; };
        if !cache.active(self, idx, media) || cache.url(self, idx, href) != css_url { return false; }
        for (later_idx, later) in self.document_stylesheets.iter().enumerate() {
            if let DocumentStylesheet::Linked { href, .. } = later {
                // Duplicate linked URLs disqualify append even for inactive slots.
                if later_idx != idx && cache.url(self, later_idx, href) == css_url { return false; }
            }
            if later_idx <= idx { continue; }
            match later {
                DocumentStylesheet::Inline { media, .. }
                    if cache.active(self, later_idx, media)
                        && (!self.async_inline_stylesheet_slots.contains(&later_idx)
                            || self.inline_stylesheet_cache.contains_key(&later_idx)) =>
                { return false; }
                DocumentStylesheet::Linked { href, media }
                    if cache.active(self, later_idx, media)
                        && (self.loaded_stylesheet_slots.contains_key(&later_idx)
                            || self.loaded_linked_stylesheets.contains_key(cache.url(self, later_idx, href).as_ref())) =>
                { return false; }
                _ => {}
            }
        }
        true
    }

    fn plain_fragment_insert_index_with_facts<F: SlotEligibilityLookup>(&self, idx: usize, css_url: &str,
        fragment: &crate::css::Stylesheet, cache: &mut F,
    ) -> Option<usize> {
        if !fragment.is_plain_rules_fragment() || self.style_slots_out_of_order { return None; }
        let Some(DocumentStylesheet::Linked { href, media }) = self.document_stylesheets.get(idx)
            else { return None; };
        if !cache.active(self, idx, media) || cache.url(self, idx, href) != css_url { return None; }
        let mut active_rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        let mut later_rules = 0usize;
        for (slot, entry) in self.document_stylesheets.iter().enumerate() {
            let sheet = match entry {
                DocumentStylesheet::Inline { css, media } if cache.active(self, slot, media) => {
                    let Some(cached) = self.inline_stylesheet_cache.get(&slot) else {
                        if self.async_inline_stylesheet_slots.contains(&slot) { continue; }
                        return None;
                    };
                    if cached.base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&cached.source, css) || cached.source.as_ref() == css.as_ref())
                    { return None; }
                    Some(cached.sheet.as_ref())
                }
                DocumentStylesheet::Linked { href, media } if cache.active(self, slot, media) => {
                    let url = cache.url(self, slot, href);
                    if slot != idx && url == css_url { return None; }
                    self.loaded_stylesheet_slots.get(&slot)
                        .or_else(|| self.loaded_linked_stylesheets.get(url.as_ref()))
                }
                _ => None,
            };
            if let Some(sheet) = sheet {
                active_rules += sheet.rules.len();
                if slot > idx { later_rules += sheet.rules.len(); }
            }
        }
        // The document's adopted sheets are the aggregate's tail.
        let adopted = self.document_adopted_rule_count();
        (active_rules + adopted == self.stylesheet.rules.len())
            .then_some(self.stylesheet.rules.len() - later_rules - adopted)
    }

    pub(crate) fn apply_streamed_doctype(
        &mut self,
        doctype: Option<&crate::html::doctype::Doctype>,
    ) {
        let mode = crate::html::doctype::quirks_mode(doctype);
        self.doctype = doctype.map_or(0, |doctype| {
            self.arena
                .create_doctype(&doctype.name, &doctype.public_id, &doctype.system_id)
                .0
        });
        if self.quirks != mode {
            self.quirks = mode;
            self.rebuild_author_stylesheet_from_document_order();
            self.style_dirty = true;
            self.root.layout.layout_dirty = true;
        }
    }

    pub(crate) fn rebuild_author_stylesheet_from_document_order(&mut self) {
        self.rebuild_author_stylesheet_with_copies(HashMap::new());
    }

    fn rebuild_author_stylesheet_with_copies(&mut self, mut copies: HashMap<usize, crate::css::Stylesheet>) {
        #[cfg(test)]
        RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| {
            let mut counts = work.get(); counts[0] += 1; work.set(counts);
        });
        let (inspect_mode, eager_backdrops, unshared_selections) = (self.stylesheet.inspect_mode,
            self.stylesheet.eager_backdrops, self.stylesheet.unshared_selections);
        let print_media_size = self.stylesheet.print_media_size();
        self.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(self.quirks);
        self.stylesheet.set_print_media_size(print_media_size);
        self.stylesheet.inspect_mode = inspect_mode;
        self.stylesheet.eager_backdrops = eager_backdrops;
        self.stylesheet.unshared_selections = unshared_selections;
        self.stylesheet.set_media_environment(self.viewport_w, self.viewport_h, self.device_pixel_ratio);
        for idx in self.author_slot_cascade_order() {
            let ds = &self.document_stylesheets[idx];
            match ds {
                DocumentStylesheet::Inline { css, media } => {
                    if !self.author_slot_applies(idx, media) {
                        continue;
                    }
                    let cached = self
                        .inline_stylesheet_cache
                        .get(&idx)
                        .is_some_and(|cached| {
                            cached.base_url == self.base_url
                                && (std::sync::Arc::ptr_eq(&cached.source, css)
                                    || cached.source.as_ref() == css.as_ref())
                        });
                    if !cached {
                        // These slots belong to worker parsing, even during resize/doctype rebuilds.
                        if self.async_inline_stylesheet_slots.contains(&idx) {
                            continue;
                        }
                        let sheet = self.scope_inline_slot_sheet(idx, crate::parsed_inline_stylesheet(css, &self.base_url));
                        self.inline_stylesheet_cache.insert(
                            idx,
                            CachedInlineStylesheet {
                                source: css.clone(),
                                base_url: self.base_url.clone(),
                                sheet,
                            },
                        );
                    }
                    self.stylesheet.append_fragment(copies.remove(&idx)
                        .unwrap_or_else(|| {
                            #[cfg(test)]
                            RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| {
                                let mut counts = work.get(); counts[1] += 1; work.set(counts);
                            });
                            (*self.inline_stylesheet_cache[&idx].sheet).clone()
                        }));
                }
                DocumentStylesheet::Linked { href, media } => {
                    if !self.author_slot_applies(idx, media) {
                        continue;
                    }
                    let abs = crate::html::resolve_url(href, &self.base_url);
                    if let Some(sheet) = self
                        .loaded_stylesheet_slots
                        .get(&idx)
                        .or_else(|| self.loaded_linked_stylesheets.get(&abs))
                    {
                        self.stylesheet.append_fragment(copies.remove(&idx).unwrap_or_else(|| {
                            #[cfg(test)]
                            RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| {
                                let mut counts = work.get(); counts[1] += 1; work.set(counts);
                            });
                            sheet.clone()
                        }));
                    }
                }
            }
        }
        // `document.adoptedStyleSheets` follow the document's own sheets
        // (CSSOM §6.1 "document or shadow root CSS style sheets"); a
        // disabled one does not apply. Empty unless a script adopted one.
        for sheet in self.constructed_sheets.document_tail() {
            self.stylesheet.append_fragment(sheet.clone());
        }
    }

    /// A new device pixel ratio: stores it and re-evaluates media queries,
    /// reporting `matchMedia` changes. The one step both owners take
    /// (`EngineFrame::set_device_pixel_ratio`, and
    /// `set_document_device_pixel_ratio` for non-streaming documents);
    /// each then reschedules its own images. False when unchanged or invalid.
    pub(crate) fn apply_device_pixel_ratio(&mut self, ratio: f32, viewport_w: f32, viewport_h: f32) -> bool {
        if !ratio.is_finite() || ratio <= 0.0 || self.device_pixel_ratio == ratio {
            return false;
        }
        self.device_pixel_ratio = ratio;
        self.reevaluate_stylesheet_media(viewport_w, viewport_h);
        self.report_media_query_changes();
        true
    }

    pub(crate) fn reevaluate_stylesheet_media(&mut self, viewport_w: f32, viewport_h: f32) {
        self.reevaluate_stylesheet_media_with_rebuild(viewport_w, viewport_h, true);
    }

    /// Only the viewport owner may use this path; source mutations retain the
    /// ordinary style-dirty contract and the unconditional reevaluation API.
    pub(crate) fn reevaluate_stylesheet_media_on_resize(&mut self, viewport_w: f32, viewport_h: f32,
        previous_color_scheme: crate::css::ColorSchemePreference) {
        self.reevaluate_stylesheet_media_on_resize_with_provenance(
            viewport_w, viewport_h, previous_color_scheme, false);
    }

    /// A settled viewport owner may preserve clean base styles; Engine.layout
    /// still decides media/full versus viewport-dependent incremental work.
    pub(crate) fn reevaluate_stylesheet_media_on_resize_with_provenance(&mut self,
        viewport_w: f32, viewport_h: f32,
        previous_color_scheme: crate::css::ColorSchemePreference, settled_clean_owner: bool,
    ) {
        let reuse = self.resize_preserves_author_aggregate(viewport_w, viewport_h, previous_color_scheme);
        fn has_shadow(node: &WebCore) -> bool {
            node.shadow_root.is_some() || node.children.iter().any(has_shadow)
        }
        // Root-sheet membership does not authenticate shadow media/source state.
        // A post-refresh count signature is not an exact shadow-source proof.
        let preserve_clean_style = settled_clean_owner && reuse
            && self.stylesheet.cascade_preparation_is_current()
            && !has_shadow(&self.root);
        self.reevaluate_stylesheet_media_with_rebuild(viewport_w, viewport_h, !reuse);
        if preserve_clean_style { self.style_dirty = false; }
    }

    fn resize_preserves_author_aggregate(&self, viewport_w: f32, viewport_h: f32,
        previous_color_scheme: crate::css::ColorSchemePreference) -> bool {
        if previous_color_scheme != crate::css::color_scheme_preference()
            || self.style_dirty || !self.preserve_stylesheet_document_order
            || ![self.viewport_w, self.viewport_h, viewport_w, viewport_h,
                self.device_pixel_ratio].into_iter().all(|value| value.is_finite() && value > 0.0)
            || self.stylesheet.device_pixel_ratio() != self.device_pixel_ratio
            || self.stylesheet.counter_style_viewport != (self.viewport_w, self.viewport_h)
        {
            return false;
        }
        let mut rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        for (slot, entry) in self.document_stylesheets.iter().enumerate() {
            let media = match entry {
                DocumentStylesheet::Inline { media, .. }
                | DocumentStylesheet::Linked { media, .. } => media,
            };
            // A disabled sheet is out of the aggregate at both sizes.
            if self.disabled_style_slots.contains(&slot) { continue; }
            let was_active = self.author_slot_applies(slot, media);
            let (query_width, query_height) = self.stylesheet.media_dimensions(viewport_w, viewport_h);
            let active = crate::css::evaluate_media_for_device_pixel_ratio(
                media, query_width, query_height, self.device_pixel_ratio);
            if active != was_active { return false; }
            if !active { continue; }
            match entry {
                DocumentStylesheet::Inline { css, .. } => {
                    let Some(cached) = self.inline_stylesheet_cache.get(&slot) else { return false; };
                    if cached.base_url != self.base_url
                        || !(std::sync::Arc::ptr_eq(&cached.source, css)
                            || cached.source.as_ref() == css.as_ref())
                    { return false; }
                    rules += cached.sheet.rules.len();
                }
                DocumentStylesheet::Linked { href, .. } => {
                    let url = crate::html::resolve_url(href, &self.base_url);
                    if let Some(sheet) = self.loaded_stylesheet_slots.get(&slot)
                        .or_else(|| self.loaded_linked_stylesheets.get(&url))
                    { rules += sheet.rules.len(); }
                }
            }
        }
        // Catch missing/new source slots without comparing or copying every rule.
        // Same-sized linked replacements still require normal source dirtiness.
        rules + self.document_adopted_rule_count() == self.stylesheet.rules.len()
    }

    fn reevaluate_stylesheet_media_with_rebuild(&mut self, viewport_w: f32, viewport_h: f32,
        rebuild_author: bool) {
        self.viewport_w = viewport_w;
        self.viewport_h = viewport_h;
        self.stylesheet.set_media_environment(viewport_w, viewport_h, self.device_pixel_ratio);
        if self.preserve_stylesheet_document_order && rebuild_author {
            self.rebuild_author_stylesheet_from_document_order();
            self.stylesheet.rebuild_index();
        }
        self.stylesheet
            .resolve_variables_for_viewport(viewport_w, viewport_h);
        self.refresh_shadow_linked_stylesheets();
        self.style_dirty = true;
    }

    pub(crate) fn refresh_shadow_linked_stylesheets(&mut self) -> bool {
        self.refresh_shadow_linked_stylesheets_matching(None)
    }

    fn refresh_shadow_linked_stylesheets_for(&mut self, urls: &HashSet<String>) -> bool {
        self.refresh_shadow_linked_stylesheets_matching(Some(urls))
    }

    fn refresh_shadow_linked_stylesheets_matching(
        &mut self,
        changed_urls: Option<&HashSet<String>>,
    ) -> bool {
        fn signature(sheet: &crate::css::Stylesheet) -> (usize, usize, usize, usize, usize) {
            (
                sheet.rules.len(),
                sheet.font_faces.len(),
                sheet.keyframes.len(),
                sheet.counter_styles.len(),
                sheet.source_count,
            )
        }

        fn refresh_node(
            node: &mut WebCore,
            base_url: &str,
            loaded_linked: &HashMap<String, crate::css::Stylesheet>,
            viewport_w: f32,
            viewport_h: f32,
            device_pixel_ratio: f32,
            changed_urls: Option<&HashSet<String>>,
            constructed: &[crate::dom::cssom_sheets::ConstructedSheet],
        ) -> bool {
            let mut changed = false;
            if let Some(sr) = node.shadow_root.as_mut() {
                let needs_rebuild = if let Some(urls) = changed_urls {
                    sr.document_stylesheets.iter().any(|sheet| {
                        matches!(sheet, DocumentStylesheet::Linked { href, .. }
                            if urls.contains(&crate::html::resolve_url(href, base_url)))
                    })
                } else {
                    !sr.document_stylesheets.is_empty() || !sr.adopted_stylesheets.is_empty()
                };
                if needs_rebuild {
                    let before = signature(&sr.stylesheet);
                    let mut stylesheet = crate::css::ua_stylesheet();
                    stylesheet.set_media_environment(viewport_w, viewport_h, device_pixel_ratio);
                    stylesheet.tree_scope = node.node_id;
                    for (source, ds) in sr.document_stylesheets.iter().enumerate() {
                        match ds {
                            DocumentStylesheet::Inline { css, media } => {
                                if !crate::css::evaluate_media_for_device_pixel_ratio(media, viewport_w, viewport_h, device_pixel_ratio) {
                                    continue;
                                }
                                let first = stylesheet.rules.len();
                                // An `@import` prefix loads in place (WPT
                                // css-shadow `shadow-at-import`).
                                match crate::shadow_inline_sheet_with_imports(css, base_url) {
                                    Some(sheet) => stylesheet.append_fragment(sheet),
                                    None => stylesheet.parse_and_add_author(css),
                                }
                                // A prelude-less `@scope` scopes to its
                                // `<style>`'s parent, or the host.
                                if let Some(root) = sr.style_scope_roots.get(source) {
                                    stylesheet.scope_implicit_roots_from(first, *root);
                                }
                            }
                            DocumentStylesheet::Linked { href, media } => {
                                if !crate::css::evaluate_media_for_device_pixel_ratio(media, viewport_w, viewport_h, device_pixel_ratio) {
                                    continue;
                                }
                                let abs = crate::html::resolve_url(href, base_url);
                                if let Some(sheet) =
                                    loaded_linked.get(&abs).or_else(|| loaded_linked.get(href))
                                {
                                    stylesheet.append_fragment(sheet.clone());
                                }
                            }
                        }
                    }
                    // Adopted constructed sheets follow the tree's own
                    // sheets (CSSOM §6.1 "document or shadow root CSS style
                    // sheets"); a disabled one does not apply.
                    for id in &sr.adopted_stylesheets {
                        if let Some(sheet) = constructed.get(*id as usize).filter(|sheet| !sheet.disabled) {
                            stylesheet.append_fragment(sheet.sheet.clone());
                        }
                    }
                    stylesheet.resolve_variables_for_viewport(viewport_w, viewport_h);
                    stylesheet.rebuild_index();
                    let after = signature(&stylesheet);
                    if before != after || sr.stylesheet.counter_styles != stylesheet.counter_styles
                    {
                        changed = true;
                    }
                    sr.stylesheet = stylesheet;
                }
            }
            changed
        }

        let base_url = self.base_url.clone();
        let loaded_linked = &self.loaded_linked_stylesheets;
        let constructed = self.constructed_sheets.sheets();
        let mut changed = false;
        Self::walk_all_mut(&mut self.root, &mut |node| {
            changed |= refresh_node(
                node,
                &base_url,
                loaded_linked,
                self.viewport_w,
                self.viewport_h,
                self.device_pixel_ratio,
                changed_urls,
                constructed,
            );
        });
        changed
    }

    /// Poll for images that arrived from background fetch threads.
    /// Returns whether pixels changed and whether intrinsic sizing changed
    /// enough to require layout. Most late image arrivals should repaint only:
    /// dimensions are often already known from attributes, srcset hints, or SVG
    /// metadata, and relaying out the entire document for those is brutal on
    /// image-heavy pages.
    pub fn poll_pending_images_detailed(&mut self) -> PendingImagePoll {
        self.poll_pending_images_budgeted(usize::MAX, std::time::Duration::from_secs(60))
    }

    /// Poll image decode/fetch results. A zero `max_time` drains the currently
    /// queued results without blocking; resource workers keep decoding in the
    /// background and the next frame picks up whatever arrived meanwhile.
    pub fn poll_pending_images_budgeted(
        &mut self, max_images: usize, max_time: std::time::Duration,
    ) -> PendingImagePoll {
        self.poll_pending_images_budgeted_with_evidence(max_images, max_time).0
    }

    pub(crate) fn poll_pending_images_budgeted_with_evidence(
        &mut self, max_images: usize, max_time: std::time::Duration,
    ) -> (PendingImagePoll, Option<ImagePollEvidence>) {
        let mut evidence = crate::profile::is_enabled().then(ImagePollEvidence::default);
        let poll = self.poll_pending_images_budgeted_inner(max_images, max_time, &mut evidence);
        if let Some(e) = &evidence { e.record(false); }
        (poll, evidence)
    }

    fn poll_pending_images_budgeted_inner(
        &mut self,
        max_images: usize,
        max_time: std::time::Duration,
        evidence: &mut Option<ImagePollEvidence>,
    ) -> PendingImagePoll {
        let rx = match self.pending_images.take() {
            Some(rx) => rx,
            None => return PendingImagePoll::default(),
        };
        if max_images == 0 {
            if let Some(e) = evidence.as_mut() { e.stop = ImagePollStop::ZeroLimit; }
            self.pending_images = Some(rx);
            return PendingImagePoll::default();
        }
        let mut poll = PendingImagePoll::default();
        let start = std::time::Instant::now();
        let time_limited = !max_time.is_zero();
        let mut processed = 0usize;
        let mut finished = false;
        let mut participation = None;
        let mut participation_invalidated = false;
        loop {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    #[cfg(test)]
                    {
                        let hook = IMAGE_POLL_FIRST_EMPTY_TEST.with(|hook| hook.borrow_mut().take());
                        if let Some(hook) = hook { hook(); }
                    }
                    if self
                        .images_in_flight
                        .load(std::sync::atomic::Ordering::SeqCst)
                        != 0
                    {
                        if let Some(e) = evidence.as_mut() { e.stop = ImagePollStop::EmptyWaiting; }
                        break;
                    }
                    // Workers send before decrementing the count. Recheck after
                    // observing zero so a final send racing the first poll is drained.
                    match rx.try_recv() {
                        Ok(result) => result,
                        Err(error) => {
                            if let Some(e) = evidence.as_mut() {
                                e.stop = match error {
                                    std::sync::mpsc::TryRecvError::Empty => ImagePollStop::EmptyComplete,
                                    std::sync::mpsc::TryRecvError::Disconnected => ImagePollStop::Disconnected,
                                };
                            }
                            finished = true;
                            break;
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(e) = evidence.as_mut() { e.stop = ImagePollStop::Disconnected; }
                    finished = true;
                    break;
                }
            };
            #[cfg(test)]
            if image_completion_preparation_tests::eager() {
                participation.get_or_insert_with(|| RenderedResourceParticipation::collect(&self.root));
            }
            let mut marker_changed = false;
            let is_preview = matches!(&result, PendingImageResult::Preview { .. });
            let (node_id, path, target, url, decoded) = match result {
                PendingImageResult::SvgPaint { owner, gradient } => {
                    let root = &mut self.root;
                    if owner == root.node_id
                        && let Some(svg) = root.svg_document.as_deref_mut()
                        && svg.publish_authorized_gradient(&self.base_url, *gradient)
                    {
                        root.layout.paint_dirty = true;
                        poll.loaded_any = true;
                        poll.paint_rects.push(root.layout.border_rect);
                    }
                    processed += 1;
                    if let Some(stop) = image_poll_budget_stop(processed, max_images, time_limited,
                        || image_poll_expired(start, max_time)) {
                        if let Some(e) = evidence.as_mut() { e.stop = stop; }
                        break;
                    }
                    continue;
                }
                PendingImageResult::Dimensions {
                    node_id,
                    path,
                    target,
                    url,
                    width,
                    height,
                } => {
                    if let Some(e) = evidence.as_mut() { e.dimension_messages += 1; }
                    if matches!(target, PendingImageTarget::Element | PendingImageTarget::ContentImage) {
                        let sample = participation.get_or_insert_with(|| RenderedResourceParticipation::collect(&self.root));
                        let mut needs_relayout = false;
                        let base_url = &self.base_url;
                        // A flex or grid item's automatic minimum size comes
                        // from its natural ratio even with both `width` and
                        // `height` given (css-flexbox-1 §4.5; css-grid-2 §6.6).
                        let ratio_sets_minimum = path.split_last().and_then(|(_, parent)| {
                            let mut node = &self.root;
                            for &index in parent { node = node.children.get(index)?; }
                            Some(matches!(node.used_display(),
                                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid))
                        }).unwrap_or(false);
                        let mut update = |node: &mut WebCore| {
                            let can_paint = sample.contains(node, target == PendingImageTarget::Element);
                            let size_controls_layout = element_image_intrinsic_size_controls_layout(node)
                                || (ratio_sets_minimum
                                    && (node.style.box_.min_width.is_auto() || node.style.box_.min_height.is_auto()));
                            if target == PendingImageTarget::ContentImage {
                                if !content_image_result_is_current(node, &url, base_url) { return; }
                                let controls_layout = can_paint && element_image_intrinsic_size_controls_layout(node);
                                let state = node.content_image.as_mut().unwrap();
                                if state.status == ContentImageStatus::Pending && !state.has_pixels()
                                    && (state.image_width, state.image_height) != (width, height)
                                {
                                    if let Some(e) = evidence.as_mut() { e.natural_changed_copies += 1; }
                                    state.image_width = width; state.image_height = height;
                                    needs_relayout |= controls_layout;
                                    if controls_layout { crate::css::cascade::mark_layout_subtree_dirty(node); }
                                }
                                return;
                            }
                            if !element_image_result_is_current(node, &url, base_url, false) {
                                return;
                            }
                            if node.stage_native_image_dimensions(&url, width, height) { return; }
                            if node.image_width != width || node.image_height != height {
                                if let Some(e) = evidence.as_mut() { e.natural_changed_copies += 1; }
                                node.image_width = width;
                                node.image_height = height;
                                needs_relayout |= can_paint && size_controls_layout;
                                if can_paint && size_controls_layout {
                                    crate::css::cascade::mark_layout_subtree_dirty(node);
                                }
                            }
                        };
                        let root_updated = update_image_target_in_root(
                            &mut self.root,
                            &self.node_index,
                            node_id,
                            &path,
                            sample,
                            &mut update,
                        );
                        if node_id != 0 {
                            for pending in self.pending_nodes.values_mut() {
                                for_each_webcore_mut_by_id(pending, node_id, &mut update);
                            }
                        }
                        if needs_relayout {
                            if root_updated {
                                marker_changed = mark_image_layout_path_dirty(&mut self.root, &self.node_index, sample, node_id, &path);
                            }
                            poll.needs_relayout = true;
                            poll.loaded_any = true;
                        }
                    } else if let Some(e) = evidence.as_mut() {
                        e.participation_free_dimension_messages += 1;
                    }
                    if marker_changed {
                        #[cfg(test)]
                        if let Some(sample) = participation.as_ref() {
                            image_completion_preparation_tests::record(sample.test_work_counts());
                        }
                        participation = None;
                        participation_invalidated = true;
                    }
                    processed += 1;
                    if let Some(stop) = image_poll_budget_stop(processed, max_images, time_limited,
                        || image_poll_expired(start, max_time)) {
                        if let Some(e) = evidence.as_mut() { e.stop = stop; }
                        break;
                    }
                    continue;
                }
                PendingImageResult::Loaded {
                    node_id,
                    path,
                    target,
                    url,
                    decoded,
                } | PendingImageResult::Preview {
                    node_id, path, target, url, decoded,
                } => (node_id, path, target, url, decoded),
                PendingImageResult::Failed {
                    node_id,
                    path,
                    target,
                    url,
                    error,
                } => {
                    let mut record_error = target != PendingImageTarget::ContentImage;
                    if matches!(target, PendingImageTarget::Element | PendingImageTarget::ElementFallback | PendingImageTarget::ContentImage) {
                        let sample = participation.get_or_insert_with(|| RenderedResourceParticipation::collect(&self.root));
                        let mut changed = false;
                        let mut visible_changed = false;
                        let mut needs_relayout = false;
                        let mut rect = None;
                        let base_url = &self.base_url;
                        let mut fail = |node: &mut WebCore| {
                            let can_paint = sample.contains(node, target != PendingImageTarget::ContentImage);
                            if target == PendingImageTarget::ContentImage {
                                if !content_image_result_is_current(node, &url, base_url) { return; }
                                let controls_layout = can_paint && element_image_intrinsic_size_controls_layout(node);
                                let state = node.content_image.as_mut().unwrap();
                                if state.status == ContentImageStatus::Failed { return; }
                                state.fail();
                                node.layout.paint_dirty |= can_paint;
                                needs_relayout |= controls_layout;
                                if controls_layout { crate::css::cascade::mark_layout_subtree_dirty(node); }
                                if can_paint { rect = Some(match rect {
                                    Some(existing) => union_rect(existing, node.layout.border_rect),
                                    None => node.layout.border_rect,
                                }); }
                                visible_changed |= can_paint;
                                changed = true;
                                return;
                            }
                            if !node.is_image_element() || node.image_load_failed
                                || (matches!(target, PendingImageTarget::ElementFallback)
                                    && !node.resolved_src.is_empty() && node.resolved_src != url)
                                || !element_image_result_is_current(node, &url, base_url,
                                    matches!(target, PendingImageTarget::ElementFallback))
                            {
                                return;
                            }
                            node.fail_native_image_request(&url);
                            if node.image_data.is_some() || node.svg_document.is_some() { return; }
                            node.image_load_failed = true;
                            node.layout.paint_dirty |= can_paint;
                            // A failed `<object>` image falls back to its children.
                            if node.tag == "object" {
                                needs_relayout = true;
                                crate::css::cascade::mark_layout_subtree_dirty(node);
                            }
                            needs_relayout |= can_paint && (node.terminal_empty_image() || node.terminal_invalid_content_image() || node.counter_symbol_image
                                || node.image_width == 0 || node.image_height == 0)
                                // A percentage may be indefinite, which behaves as auto.
                                && (node.style.box_.width.is_auto() || node.style.box_.height.is_auto()
                                    || node.style.box_.width.has_percentage() || node.style.box_.height.has_percentage());
                            // A broken inline image moves its baseline to the content-box
                            // bottom, which differs only with bottom edges.
                            needs_relayout |= can_paint && node.style.is_inline_level()
                                && node.layout.margin_rect.bottom() != node.layout.content_rect.bottom();
                            if can_paint && needs_relayout { crate::css::cascade::mark_layout_subtree_dirty(node); }
                            if can_paint { rect = Some(match rect {
                                Some(existing) => union_rect(existing, node.layout.border_rect),
                                None => node.layout.border_rect,
                            }); }
                            visible_changed |= can_paint;
                            changed = true;
                        };
                        let root_updated = update_image_target_in_root(&mut self.root, &self.node_index, node_id, &path, sample, &mut fail);
                        if node_id != 0 {
                            for pending in self.pending_nodes.values_mut() {
                                for_each_webcore_mut_by_id(pending, node_id, &mut fail);
                            }
                        }
                        if changed {
                            record_error = true;
                            poll.loaded_any |= visible_changed;
                            if needs_relayout {
                                if root_updated { marker_changed = mark_image_layout_path_dirty(&mut self.root, &self.node_index, sample, node_id, &path); }
                                poll.needs_relayout = true;
                            } else if let Some(rect) = rect { poll.paint_rects.push(rect); }
                        }
                    } else if target == PendingImageTarget::ShapeOutside {
                        // css-shapes-1 §6: a refused CORS fetch leaves the
                        // float its margin box; its lines relayout without
                        // the shape its own pixels may have given it.
                        if crate::dom::propagate_dirty_to_root(&mut self.root, node_id) {
                            poll.needs_relayout = true;
                        }
                    } else if let Some(e) = evidence.as_mut() {
                        e.participation_free_failure_messages += 1;
                    }
                    if marker_changed {
                        #[cfg(test)]
                        if let Some(sample) = participation.as_ref() {
                            image_completion_preparation_tests::record(sample.test_work_counts());
                        }
                        participation = None;
                        participation_invalidated = true;
                    }
                    if record_error { self.image_load_errors.push((path, target, url, error)); }
                    processed += 1;
                    if let Some(stop) = image_poll_budget_stop(processed, max_images, time_limited,
                        || image_poll_expired(start, max_time)) {
                        if let Some(e) = evidence.as_mut() { e.stop = stop; }
                        break;
                    }
                    continue;
                }
            };
            let sample = participation.get_or_insert_with(|| RenderedResourceParticipation::collect(&self.root));
            let mut loaded_target = false;
            let mut visible_loaded = false;
            let mut loaded_svg_animation = false;
            let mut target_needs_relayout = false;
            let mut paint_rect = None;
            let loaded_path = path.clone();
            let loaded_target_kind = target;
            let base_url = self.base_url.clone();
            let device_pixel_ratio = self.device_pixel_ratio;
            // As for dimension messages above: a flex or grid item's automatic
            // minimum follows its natural ratio whatever its specified size.
            let ratio_sets_minimum = path.split_last().and_then(|(_, parent)| {
                let mut node = &self.root;
                for &index in parent { node = node.children.get(index)?; }
                Some(matches!(node.used_display(),
                    Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid))
            }).unwrap_or(false);
            let mut apply_to_node = |node: &mut WebCore| {
                // css-images-3 §5.3 `image-orientation: none`: content images
                // use the pixels as stored, without their EXIF rotation.
                let unoriented = if matches!(target, PendingImageTarget::SvgReference) { None }
                    else { crate::images::unoriented_for_style(node, &decoded, &url, &base_url) };
                let decoded = unoriented.as_ref().unwrap_or(&decoded);
                let native = matches!(target, PendingImageTarget::Element | PendingImageTarget::ElementFallback)
                    || (target == PendingImageTarget::SvgReference && node.current_content_image().is_none());
                let can_paint = sample.contains(node, native);
                let previous_paint_rect = paint_rect;
                if can_paint { paint_rect = Some(match paint_rect {
                    Some(existing) => union_rect(existing, node.layout.border_rect),
                    None => node.layout.border_rect,
                }); }
                match target {
                    PendingImageTarget::ContentImage => {
                        if !content_image_result_is_current(node, &url, &base_url) {
                            paint_rect = previous_paint_rect;
                            return;
                        }
                        let controls_layout = can_paint && element_image_intrinsic_size_controls_layout(node);
                        let state = node.content_image.as_mut().unwrap();
                        let old_size = state.natural_dimensions();
                        let identical = match &decoded {
                            DecodedImage::Raster(data, w, h) => state.status == ContentImageStatus::Ready
                                && state.image_data.as_ref().is_some_and(|old| std::sync::Arc::ptr_eq(old, data))
                                && (state.image_data_width, state.image_data_height) == (*w, *h)
                                && state.animated_image.is_none() && state.svg_document.is_none(),
                            _ => false,
                        };
                        state.set_decoded(decoded.clone());
                        if let Some(e) = evidence.as_mut() {
                            e.natural_changed_copies += usize::from(old_size != state.natural_dimensions());
                        }
                        target_needs_relayout |= controls_layout && old_size != state.natural_dimensions();
                        let dirty_geometry = controls_layout && old_size != state.natural_dimensions();
                        loaded_target = true;
                        if identical { paint_rect = previous_paint_rect; }
                        loaded_svg_animation |= can_paint && state.svg_document.as_deref()
                            .is_some_and(crate::svg::animation::document_has_svg_animations);
                        if dirty_geometry { crate::css::cascade::mark_layout_subtree_dirty(node); }
                    }
                    PendingImageTarget::SvgReference => {
                        if let Some(state) = node.content_image.as_mut()
                            && let Some(owner) = state.svg_document.as_mut()
                        {
                            loaded_target |= std::sync::Arc::make_mut(owner)
                                .attach_external_resource(&url, &base_url, decoded.clone());
                        }
                        if node.content_image.is_none() && let Some(owner) = node.svg_document.as_deref_mut()
                        {
                            loaded_target = owner.attach_external_resource(&url, &base_url, decoded.clone());
                        }
                    }
                    PendingImageTarget::Element | PendingImageTarget::ElementFallback => {
                        if !element_image_result_is_current(
                            node,
                            &url,
                            &base_url,
                            matches!(target, PendingImageTarget::ElementFallback),
                        ) {
                            return;
                        }
                        if matches!(target, PendingImageTarget::ElementFallback)
                            && (node.image_data.is_some() || node.svg_document.is_some())
                            && !node.image_is_fallback
                        {
                            return;
                        }
                        if is_preview && node.stage_native_image_preview(&url, &decoded) { return; }
                        let old_size = (node.image_width, node.image_height);
                        let intrinsic_size_controls_layout = can_paint
                            && (element_image_intrinsic_size_controls_layout(node)
                                || (ratio_sets_minimum && (node.style.box_.min_width.is_auto()
                                    || node.style.box_.min_height.is_auto())));
                        let identical_raster = match &decoded {
                            DecodedImage::Raster(data, width, height) => {
                                *width > 0 && *height > 0
                                    && old_size == (*width, *height)
                                    && (node.image_data_width, node.image_data_height) == (*width, *height)
                                    && node.image_data.as_ref().is_some_and(|old| std::sync::Arc::ptr_eq(old, data))
                                    && !node.image_load_failed
                                    && node.image_is_fallback == matches!(target, PendingImageTarget::ElementFallback)
                                    && node.svg_document.is_none()
                                    && node.animated_image.is_none()
                                    && node.animated_image_frame == 0
                                    && node.animated_image_last_tick.is_none()
                            }
                            _ => false,
                        };
                        let had_svg = node.svg_document.is_some();
                        crate::images::set_decoded_image_payload_on_node(node, decoded.clone());
                        if let Some(e) = evidence.as_mut() {
                            e.natural_changed_copies += usize::from(old_size != (node.image_width, node.image_height));
                        }
                        node.publish_native_image_request(&url, is_preview,
                            matches!(target, PendingImageTarget::ElementFallback));
                        node.image_is_fallback =
                            matches!(target, PendingImageTarget::ElementFallback);
                        // A sizeless SVG keeps 0×0 but gains the default
                        // object size, so arriving as SVG changes layout too.
                        // An SVG with a natural size swapped for a raster of
                        // that size changes nothing.
                        let new_size = (node.image_width, node.image_height);
                        let natural_changed = old_size != new_size
                            || had_svg != node.svg_document.is_some() && (old_size == (0, 0) || new_size == (0, 0));
                        target_needs_relayout |= intrinsic_size_controls_layout && natural_changed;
                        // css-shapes-1 §6: a float shaped by its own image
                        // wraps lines around its pixels, so they relayout
                        // even when its size holds (WPT `shape-image-024`).
                        target_needs_relayout |= floats_with_url_shape(node);
                        if intrinsic_size_controls_layout && natural_changed {
                            crate::css::cascade::mark_layout_subtree_dirty(node);
                        }
                        loaded_target = true;
                        // A terminal result may repeat the preview's exact Arc.
                        // Still install and finish bookkeeping, but add no damage.
                        if identical_raster {
                            paint_rect = previous_paint_rect;
                        }
                    }
                    PendingImageTarget::Background => {
                        let selected = node.style.background_image_url_for_dpr(device_pixel_ratio);
                        let expected = crate::html::resolve_url(&selected, &base_url);
                        if selected.is_empty()
                            || (url != expected
                                && (node.has_background_image(None)
                                    || node.style.rare().background_image_set_source.is_none()))
                        {
                            return;
                        }
                        if crate::html::set_decoded_bg_image_for_url_on_node(
                            node,
                            decoded.clone(),
                            &url,
                            &base_url,
                        ) {
                            loaded_target = true;
                            target_needs_relayout |= floats_with_url_shape(node);
                        }
                    }
                    PendingImageTarget::BackgroundLayer(layer_index) => {
                        let Some(layer) = node
                            .style
                            .rare()
                            .additional_background_layers
                            .get(layer_index)
                        else {
                            return;
                        };
                        let selected = layer.image_url_for_dpr(device_pixel_ratio);
                        let expected = crate::html::resolve_url(&selected, &base_url);
                        let loaded = node.has_background_image(Some(layer_index));
                        if selected.is_empty()
                            || (url != expected && (loaded || layer.image_set_source.is_none()))
                        {
                            return;
                        }
                        if crate::html::set_decoded_bg_image_layer_for_url_on_node(
                            node,
                            layer_index,
                            decoded.clone(),
                            &url,
                            &base_url,
                        ) {
                            loaded_target = true;
                        }
                    }
                    PendingImageTarget::Mask => {
                        let selected = node.style.mask_image_url_for_dpr(device_pixel_ratio);
                        let expected = crate::html::resolve_url(&selected, &base_url);
                        let belongs_to_image_set = node
                            .style
                            .rare()
                            .mask_image_set_source
                            .as_deref()
                            .and_then(|source| {
                                crate::css::property_defs::image_set_resolution_for_url(
                                    source, &url, &base_url,
                                )
                            })
                            .is_some();
                        if selected.is_empty()
                            || (url != expected
                                && (!belongs_to_image_set
                                    || node
                                        .mask_images
                                        .as_ref()
                                        .and_then(|images| {
                                            images.has_for_source(0, node.style.mask_source_key(0)?).then_some(())
                                        })
                                        .is_some()))
                        {
                            return;
                        }
                        if crate::html::set_decoded_mask_image_for_url_on_node(
                            node,
                            decoded.clone(),
                            &url,
                            &base_url,
                        ) {
                            loaded_target = true;
                        }
                    }
                    PendingImageTarget::MaskLayer(layer_index) => {
                        let Some(layer) = node.style.rare().additional_mask_images.get(layer_index)
                        else {
                            return;
                        };
                        let selected = layer.url_for_dpr(device_pixel_ratio);
                        let expected = crate::html::resolve_url(&selected, &base_url);
                        let belongs_to_image_set = layer
                            .image_set_source
                            .as_deref()
                            .and_then(|source| {
                                crate::css::property_defs::image_set_resolution_for_url(
                                    source, &url, &base_url,
                                )
                            })
                            .is_some();
                        if selected.is_empty()
                            || (url != expected
                                && (!belongs_to_image_set
                                    || node
                                        .mask_images
                                        .as_ref()
                                        .and_then(|images| {
                                            images.has_for_source(
                                                layer_index + 1,
                                                node.style.mask_source_key(layer_index + 1)?,
                                            ).then_some(())
                                        })
                                        .is_some()))
                        {
                            return;
                        }
                        if crate::html::set_decoded_mask_image_layer_for_url_on_node(
                            node,
                            layer_index + 1,
                            decoded.clone(),
                            &url,
                            &base_url,
                        ) {
                            loaded_target = true;
                        }
                    }
                    // Float layout reads the pixels from the decoded-image
                    // cache (`layout::image_float_shape`); the float's
                    // exclusion changes, so its lines relayout.
                    // First-line paint reads the decoded-image cache.
                    PendingImageTarget::FirstLine => {
                        loaded_target = node.style.first_line_style.is_some()
                            || node.layout.propagated_first_line().is_some();
                    }
                    // Only the pointer reads a cursor image: nothing repaints.
                    PendingImageTarget::Cursor => {}
                    // Paint reads the input from the decoded-image cache
                    // (`lib::push_paint_inputs`): repaint the node. A box
                    // replaced by a cross-fade takes its natural size from
                    // the inputs (css-images-4 §2.6.1): relayout it.
                    PendingImageTarget::PaintInput => {
                        loaded_target = true;
                        target_needs_relayout = crate::images::content_cross_fade(node).is_some();
                    }
                    PendingImageTarget::ShapeOutside => {
                        if crate::layout::shape_outside_url(&node.style.shape_outside).is_some() {
                            loaded_target = true;
                            target_needs_relayout = true;
                        }
                    }
                }
                visible_loaded |= loaded_target && can_paint;
                if loaded_target && can_paint && (node.has_svg_background_animations()
                    || (!node.has_css_replacement_image() && node.svg_document.as_deref().is_some_and(crate::svg::animation::document_has_svg_animations)))
                {
                    loaded_svg_animation = true;
                }
            };
            let root_updated =
                update_image_target_in_root(&mut self.root, &self.node_index, node_id, &path, sample, &mut apply_to_node);
            if node_id != 0 {
                for pending in self.pending_nodes.values_mut() {
                    for_each_webcore_mut_by_id(pending, node_id, &mut apply_to_node);
                }
            }
            if loaded_target {
                self.needs_animation_frame |= visible_loaded && loaded_svg_animation;
                self.image_load_errors
                    .retain(|(err_path, err_target, _, _)| {
                        err_path != &loaded_path || *err_target != loaded_target_kind
                    });
                if target_needs_relayout {
                    if root_updated {
                        marker_changed = mark_image_layout_path_dirty(&mut self.root, &self.node_index, sample, node_id, &path);
                    }
                    poll.needs_relayout = true;
                } else if let Some(rect) = paint_rect
                    && rect.w > 0.0
                    && rect.h > 0.0
                {
                    poll.paint_rects.push(rect);
                }
                poll.loaded_any |= visible_loaded;
            }
            if marker_changed {
                #[cfg(test)]
                if let Some(sample) = participation.as_ref() {
                    image_completion_preparation_tests::record(sample.test_work_counts());
                }
                participation = None;
                participation_invalidated = true;
            }
            processed += 1;
            if let Some(stop) = image_poll_budget_stop(processed, max_images, time_limited,
                || image_poll_expired(start, max_time)) {
                if let Some(e) = evidence.as_mut() { e.stop = stop; }
                break;
            }
        }
        #[cfg(test)]
        image_completion_preparation_tests::record(participation.as_ref()
            .map(RenderedResourceParticipation::test_work_counts).unwrap_or([0; 3]));
        if !finished {
            self.pending_images = Some(rx);
        }
        if let Some(e) = evidence.as_mut() {
            e.processed = processed;
            e.relayout_polls = usize::from(poll.needs_relayout);
            e.participation_avoided_polls = usize::from(processed != 0 && participation.is_none()
                && !participation_invalidated);
        }
        poll
    }

    /// Compatibility wrapper for callers that only need a yes/no signal.
    pub fn poll_pending_images(&mut self) -> bool {
        self.poll_pending_images_detailed().loaded_any
    }

    /// Advance animated image frames. Returns true when pixels changed and the
    /// caller should repaint.
    pub fn tick_animated_images(&mut self, now: std::time::Instant) -> bool {
        self.tick_animated_images_detailed(now).changed_any
    }

    pub fn tick_animated_images_detailed(&mut self, now: std::time::Instant) -> AnimatedImageTick {
        self.tick_animated_images_in_viewport_detailed(now, 0.0, f32::INFINITY)
    }

    /// Advance animated images that intersect the current viewport. Offscreen
    /// animations should not force full-window repaints while the user is not
    /// looking at them.
    pub fn tick_animated_images_in_viewport(
        &mut self,
        now: std::time::Instant,
        scroll_y: f32,
        viewport_h: f32,
    ) -> bool {
        self.tick_animated_images_in_viewport_detailed(now, scroll_y, viewport_h)
            .changed_any
    }

    pub fn tick_animated_images_in_viewport_detailed(
        &mut self,
        now: std::time::Instant,
        scroll_y: f32,
        viewport_h: f32,
    ) -> AnimatedImageTick {
        self.tick_animated_images_with_pixels(now, scroll_y, viewport_h, false).0
    }

    pub(crate) fn tick_animated_images_with_pixels(
        &mut self, now: std::time::Instant, scroll_y: f32, viewport_h: f32, capture: bool,
    ) -> (AnimatedImageTick, Vec<crate::renderer::CommittedPixelUpdate>, bool) {
        fn tick_node(
            node: &mut WebCore,
            now: std::time::Instant,
            scroll_y: f32,
            viewport_h: f32,
            inherited_visible: bool,
            clip_top: f32,
            clip_bottom: f32,
            tick: &mut AnimatedImageTick,
            capture: bool,
            updates: &mut Vec<crate::renderer::CommittedPixelUpdate>,
            complete: &mut bool,
        ) {
            let visible = inherited_visible && !animated_image_hidden_by_style(node);
            if !visible {
                collapse_animated_subtree(node);
                return;
            }
            let intersects =
                animated_image_intersects_clip(node, scroll_y, viewport_h, clip_top, clip_bottom);
            if let Some(image) = node.content_image.as_mut() {
                let old = capture.then(|| image.image_data.clone()).flatten();
                let old_size = (image.image_data_width, image.image_data_height);
                let changed = tick_content_image(image, now, intersects,
                    node.layout.border_rect.w.ceil().max(1.0) as u32,
                    node.layout.border_rect.h.ceil().max(1.0) as u32);
                if changed {
                    tick.changed_any = true;
                    if capture {
                        if old_size == (image.image_data_width, image.image_data_height)
                            && let (Some(old), Some(new)) = (old, image.image_data.as_ref())
                        {
                            updates.push(crate::renderer::CommittedPixelUpdate {
                                old, new: new.clone(), width: old_size.0, height: old_size.1,
                            });
                        } else { *complete = false; }
                    }
                    let rect = node.layout.border_rect;
                    if rect.w > 0.0 && rect.h > 0.0 { tick.paint_rects.push(rect); }
                }
                return;
            }
            if intersects {
                if let Some(animated) = node.animated_image.as_mut() {
                    if animated.source_bytes.is_some() && !animated.fully_decoded {
                        let target_width = node.layout.border_rect.w.ceil().max(1.0) as u32;
                        let target_height = node.layout.border_rect.h.ceil().max(1.0) as u32;
                        if crate::html::poll_animated_image_expansion(
                            animated,
                            target_width,
                            target_height,
                        ) {
                            let old = capture.then(|| node.image_data.clone()).flatten();
                            let old_size = (node.image_data_width, node.image_data_height);
                            node.animated_image_frame = 0;
                            node.animated_image_last_tick = Some(now);
                            node.image_data =
                                animated.frames.first().map(|frame| frame.pixels.clone());
                            node.image_data_width = animated.width;
                            node.image_data_height = animated.height;
                            if capture && old_size == (animated.width, animated.height) {
                                if let (Some(old), Some(new)) = (old, node.image_data.as_ref()) {
                                    updates.push(crate::renderer::CommittedPixelUpdate {
                                        old, new: new.clone(), width: old_size.0, height: old_size.1,
                                    });
                                } else { *complete = false; }
                            } else if capture { *complete = false; }
                            tick.changed_any = true;
                            let rect = node.layout.border_rect;
                            if rect.w > 0.0 && rect.h > 0.0 {
                                tick.paint_rects.push(rect);
                            }
                        }
                    }
                    if animated.frames.len() > 1 {
                        let current = node
                            .animated_image_frame
                            .min(animated.frames.len().saturating_sub(1));
                        let last = node.animated_image_last_tick.unwrap_or(now);
                        if let Some((next, frame_start)) =
                            advance_animated_image_frame(animated, current, last, now)
                        {
                            node.animated_image_frame = next;
                            node.animated_image_last_tick = Some(frame_start);
                            if next != current {
                                let old = capture.then(|| node.image_data.clone()).flatten();
                                let old_size = (node.image_data_width, node.image_data_height);
                                node.image_data = Some(animated.frames[next].pixels.clone());
                                node.image_data_width = animated.width;
                                node.image_data_height = animated.height;
                                if capture && old_size == (animated.width, animated.height) {
                                    if let (Some(old), Some(new)) = (old, node.image_data.as_ref()) {
                                        updates.push(crate::renderer::CommittedPixelUpdate {
                                            old, new: new.clone(), width: old_size.0, height: old_size.1,
                                        });
                                    } else { *complete = false; }
                                } else if capture { *complete = false; }
                                tick.changed_any = true;
                                let rect = node.layout.border_rect;
                                if rect.w > 0.0 && rect.h > 0.0 {
                                    tick.paint_rects.push(rect);
                                }
                            }
                        } else if node.animated_image_last_tick.is_none() {
                            node.animated_image_last_tick = Some(now);
                        }
                    }
                }
            } else {
                let may_collapse = node.animated_image.as_ref().is_some_and(|animated|
                    animated.fully_decoded && animated.source_bytes.is_some() && animated.frames.len() > 1);
                let old = (capture && may_collapse).then(|| node.image_data.clone()).flatten();
                let old_size = (node.image_data_width, node.image_data_height);
                if collapse_node_animation(node) {
                    let unchanged = old.as_ref().zip(node.image_data.as_ref()).is_some_and(|(a, b)|
                        std::sync::Arc::ptr_eq(a, b))
                        && old_size == (node.image_data_width, node.image_data_height);
                    if !capture || !unchanged {
                        tick.changed_any = true;
                        if capture && old_size == (node.image_data_width, node.image_data_height) {
                            if let (Some(old), Some(new)) = (old, node.image_data.as_ref()) {
                                updates.push(crate::renderer::CommittedPixelUpdate {
                                    old, new: new.clone(), width: old_size.0, height: old_size.1,
                                });
                            } else { *complete = false; }
                        } else if capture { *complete = false; }
                    }
                }
            }
            let (child_clip_top, child_clip_bottom) =
                animated_child_clip(node, scroll_y, viewport_h, clip_top, clip_bottom);
            if child_clip_bottom < child_clip_top {
                return;
            }
            for child in &mut node.children {
                tick_node(
                    child,
                    now,
                    scroll_y,
                    viewport_h,
                    visible,
                    child_clip_top,
                    child_clip_bottom,
                    tick,
                    capture,
                    updates,
                    complete,
                );
            }
        }

        // Every tick, expansion and collapse needs a live animated image.
        if !crate::images::animated_images_live() {
            return (AnimatedImageTick::default(), Vec::new(), true);
        }
        let clip_top = scroll_y;
        let clip_bottom = scroll_y + viewport_h;
        let mut tick = AnimatedImageTick::default();
        let mut updates = Vec::new();
        let mut complete = true;
        tick_node(
            &mut self.root,
            now,
            scroll_y,
            viewport_h,
            true,
            clip_top,
            clip_bottom,
            &mut tick,
            capture,
            &mut updates,
            &mut complete,
        );
        (tick, updates, complete)
    }

    pub fn has_animated_images(&self) -> bool {
        crate::images::animated_images_live() && has_animated_images(&self.root)
    }

    pub fn has_visible_animated_images(&self, scroll_y: f32, viewport_h: f32) -> bool {
        crate::images::animated_images_live()
            && has_visible_animated_images(&self.root, scroll_y, viewport_h)
    }

    pub fn next_visible_animated_image_deadline(
        &self,
        now: std::time::Instant,
        scroll_y: f32,
        viewport_h: f32,
    ) -> Option<std::time::Instant> {
        if !crate::images::animated_images_live() { return None; }
        next_visible_animated_image_deadline(&self.root, now, scroll_y, viewport_h)
    }

    /// Rebuild cached light-tree node paths for validated O(depth) lookup.
    /// Called after layout (tree structure is stable until next mutation).
    pub fn rebuild_node_index(&mut self) {
        self.node_index.clear();
        fn collect(node: &WebCore, path: &mut Vec<u32>, map: &mut HashMap<u32, Vec<u32>>) {
            if node.node_id != 0 {
                match map.entry(node.node_id) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(path.clone());
                    }
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        // Ambiguous identities cannot authenticate an indexed path.
                        *entry.get_mut() = vec![u32::MAX];
                    }
                }
            }
            for (i, child) in node.children.iter().enumerate() {
                path.push(i as u32);
                collect(child, path, map);
                path.pop();
            }
        }
        let mut path = Vec::new();
        collect(&self.root, &mut path, &mut self.node_index);
    }

    /// Backward-compat alias.
    pub fn rebuild_node_map(&mut self) {
        self.rebuild_node_index();
    }

    /// Follow a validated cached node path in O(depth), falling back to a tree walk.
    #[inline]
    pub fn get_box_by_id(&self, node_id: u32) -> Option<&WebCore> {
        if node_id == 0 {
            return None;
        }
        if let Some(node) = Self::indexed_box_by_id(&self.root, &self.node_index, node_id) {
            return Some(node);
        }
        // Fallback: tree walk (index not built yet)
        fn walk(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id {
                return Some(node);
            }
            if let Some(shadow) = node.shadow_root.as_ref() {
                for child in &shadow.children {
                    if let Some(f) = walk(child, id) {
                        return Some(f);
                    }
                }
            }
            for child in &node.children {
                if let Some(f) = walk(child, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&self.root, node_id)
    }

    pub(crate) fn indexed_box_by_id<'a>(
        root: &'a WebCore,
        index: &HashMap<u32, Vec<u32>>,
        node_id: u32,
    ) -> Option<&'a WebCore> {
        if node_id == 0 { return None; }
        // Follow the cached path. O(depth) rather than O(1), and no `unsafe`:
        // a stale path leads somewhere wrong, which the id check below
        // rejects, where a stale POINTER was undefined behaviour.
        if let Some(path) = index.get(&node_id) {
            let mut cur = root;
            #[cfg(test)]
            image_dirty_path_tests::record_visit(1);
            let mut ok = true;
            for step in path {
                match cur.children.get(*step as usize) {
                    Some(next) => {
                        cur = next;
                        #[cfg(test)]
                        image_dirty_path_tests::record_visit(1);
                    }
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && cur.node_id == node_id {
                return Some(cur);
            }
        }
        None
    }

    /// Same validated path lookup as get_box_by_id.
    #[inline]
    pub fn get_node(&self, node_id: u32) -> Option<&WebCore> {
        self.get_box_by_id(node_id)
    }

    pub(crate) fn input_propagation_path(&self, target: u32) -> Vec<(u32, u32)> {
        if target != 0 && let Some(steps) = self.node_index.get(&target) {
            let mut node = &self.root;
            let mut path = vec![
                (crate::dom::events::WINDOW_TARGET, 0),
                (crate::dom::events::DOCUMENT_TARGET, 0),
                (node.node_id, 0),
            ];
            let mut valid = true;
            for step in steps {
                let Some(child) = node.children.get(*step as usize) else {
                    valid = false;
                    break;
                };
                node = child;
                path.push((node.node_id, 0));
            }
            if valid && node.node_id == target {
                return path;
            }
        }
        // Shadow children are not indexed; mutations can also stale a path.
        let mut path = crate::dom::events::EventTargetMap::propagation_path(&self.root, target);
        if !path.is_empty() {
            return path;
        }
        // Detached nodes have no window in their path. Their arena parent
        // links still provide the actual target and any detached ancestors.
        let mut current = crate::dom::arena::NodeId(target);
        while let Some(node) = self.arena.try_get(current) {
            path.push((current.0, 0));
            current = node.parent;
        }
        if path.last().is_some_and(|(id, _)| *id == self.root.node_id) {
            path.push((crate::dom::events::DOCUMENT_TARGET, 0));
            path.push((crate::dom::events::WINDOW_TARGET, 0));
        }
        path.reverse();
        path
    }

    /// O(1) mutable node lookup via tree walk (arena stores clones, not references).
    /// For mutable access, we must use the tree since the arena is a snapshot.
    pub fn get_box_by_id_mut(&mut self, node_id: u32) -> Option<&mut WebCore> {
        if node_id == 0 {
            return None;
        }
        fn walk(node: &mut WebCore, id: u32) -> Option<&mut WebCore> {
            if node.node_id == id {
                return Some(node);
            }
            if let Some(shadow) = node.shadow_root.as_mut() {
                for child in &mut shadow.children {
                    if let Some(f) = walk(child, id) {
                        return Some(f);
                    }
                }
            }
            for child in &mut node.children {
                if let Some(f) = walk(child, id) {
                    return Some(f);
                }
            }
            None
        }
        walk(&mut self.root, node_id)
    }

    /// Allocate the next node_id (for dynamically created nodes outside the parser).
    pub fn alloc_node_id(&mut self) -> u32 {
        let id = self.next_node_id;
        self.next_node_id += 1;
        id
    }

    /// Walk all boxes in depth-first order.
    pub fn walk_all<F: FnMut(&WebCore)>(root: &WebCore, f: &mut F) {
        f(root);
        if let Some(shadow) = root.shadow_root.as_ref() {
            for child in &shadow.children {
                Self::walk_all(child, f);
            }
        }
        for child in &root.children {
            Self::walk_all(child, f);
        }
    }

    pub fn walk_all_mut<F: FnMut(&mut WebCore)>(root: &mut WebCore, f: &mut F) {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            f(node);
            // Reverse insertion preserves shadow-before-light depth-first order.
            pending.extend(node.children.iter_mut().rev());
            if let Some(shadow) = node.shadow_root.as_mut() {
                pending.extend(shadow.children.iter_mut().rev());
            }
        }
    }

    pub(crate) fn viewport_overflow_body(root: &WebCore) -> Option<u32> {
        let html = if root.tag == "html" {
            root
        } else {
            root.effective_children()
                .iter()
                .find(|child| child.tag == "html")?
        };
        if html.style.box_.overflow_x != Overflow::Visible || html.style.box_.overflow_y != Overflow::Visible
            || html.used_display() == Display::None
        {
            return None;
        }
        if html.has_containment() { return None; }
        html.effective_children()
            .iter()
            .find(|child| child.tag == "body" && child.used_display() != Display::None)
            .filter(|body| !body.has_containment())
            .map(|body| body.node_id)
    }

    /// Read the natural scrollable extent retained by layout.
    pub fn scroll_height(root: &WebCore) -> f32 {
        // Use layout's retained overflow, not a viewport floor or canvas height.
        // A short CSS root can have distant positioned descendants, and a
        // formerly tall page must shrink when those descendants disappear.
        // The root's own margin box belongs to the viewport's scrollable
        // overflow too, end padding included, as `scroll_width` counts it
        // (WPT css-writing-modes `sizing-orthog-vlr-in-htb-004-ref`: a
        // `height: 100%` root with 100px vertical padding scrolls 800px).
        (root.layout.content_rect.y + root.layout.scroll_height).max(root.layout.margin_rect.bottom()).max(0.0)
    }

    pub fn cached_scroll_height(&self) -> f32 {
        if !self.style_dirty
            && !self.root.layout.layout_dirty
            && !self.root.has_dirty_layout_descendant
            && let Some((generation, height)) = self.scroll_height_cache.get()
            && generation == self.layout_generation
        {
            return height;
        }
        let height = Self::scroll_height(&self.root);
        if !self.style_dirty
            && !self.root.layout.layout_dirty
            && !self.root.has_dirty_layout_descendant
        {
            self.scroll_height_cache
                .set(Some((self.layout_generation, height)));
        }
        height
    }

    pub fn scroll_width(root: &WebCore) -> f32 {
        // Layout has already projected transforms and clipped nested overflow.
        // A second raw descendant walk would count unpainted pre-transform boxes.
        root.layout.margin_rect.w.max(root.layout.content_rect.x + root.layout.scroll_width)
    }

    /// The viewport's horizontal origin follows the principal writing mode.
    /// The SVG document host retains its own viewport handling.
    pub(crate) fn viewport_scrolls_left(root: &WebCore) -> bool {
        root.tag == "html" && Self::viewport_style_scrolls_left(&root.style)
    }

    pub(crate) fn viewport_style_scrolls_left(style: &ComputedStyle) -> bool {
        matches!(style.text.writing_mode, WritingMode::VerticalRL | WritingMode::SidewaysRL)
            || (style.text.writing_mode == WritingMode::HorizontalTB
                && style.text.direction == Direction::RTL)
    }

    pub(crate) fn viewport_content_rect(root: &WebCore, viewport_w: f32, viewport_h: f32) -> Rect {
        let (left, right) = Self::viewport_content_x_bounds(root, viewport_w);
        Rect::new(left, 0.0, right - left, Self::scroll_height(root).max(viewport_h))
    }

    fn viewport_content_x_bounds(root: &WebCore, viewport_w: f32) -> (f32, f32) {
        if Self::viewport_scrolls_left(root) {
            let layout = &root.layout;
            let left = layout.margin_rect.x.min(layout.border_rect.x)
                .min(layout.content_rect.right() - layout.scroll_width).min(0.0);
            (left, viewport_w)
        } else {
            (0.0, Self::scroll_width(root).max(viewport_w))
        }
    }

    pub(crate) fn viewport_scroll_x_range(&self, viewport_w: f32) -> (f32, f32) {
        let span = (self.cached_scroll_width() - viewport_w).max(0.0);
        if Self::viewport_scrolls_left(&self.root) { (0.0 - span, 0.0) } else { (0.0, span) }
    }

    /// The direct host input path defers clamping the far edge until paint.
    pub(crate) fn clamp_viewport_x_to_origin(&self, x: f32) -> f32 {
        if Self::viewport_scrolls_left(&self.root) { x.min(0.0) } else { x.max(0.0) }
    }

    pub fn cached_scroll_width(&self) -> f32 {
        if !self.style_dirty
            && !self.root.layout.layout_dirty
            && !self.root.has_dirty_layout_descendant
            && let Some((generation, width)) = self.scroll_width_cache.get()
            && generation == self.layout_generation
        {
            return width;
        }
        let width = if Self::viewport_scrolls_left(&self.root) {
            let (left, right) = Self::viewport_content_x_bounds(&self.root, self.viewport_w);
            right - left
        } else {
            Self::scroll_width(&self.root)
        };
        if !self.style_dirty
            && !self.root.layout.layout_dirty
            && !self.root.has_dirty_layout_descendant
        {
            self.scroll_width_cache
                .set(Some((self.layout_generation, width)));
        }
        width
    }

    pub fn viewport_y_scroll_locked(&self) -> bool {
        fn locks(style: &ComputedStyle) -> bool {
            matches!(style.box_.overflow_y, Overflow::Hidden | Overflow::Clip)
        }
        if locks(&self.root.style) {
            return true;
        }
        Self::viewport_overflow_body(&self.root)
            .and_then(|id| self.find_webcore(id))
            .is_some_and(|body| locks(&body.style))
    }
}

fn advance_animated_image_frame(
    animated: &crate::html::AnimatedImage,
    current: usize,
    last: std::time::Instant,
    now: std::time::Instant,
) -> Option<(usize, std::time::Instant)> {
    let frame_count = animated.frames.len();
    if frame_count < 2 {
        return None;
    }
    let cycle_ms: u64 = animated
        .frames
        .iter()
        .map(|frame| frame.duration_ms.max(10) as u64)
        .sum();
    let elapsed_ms = now.saturating_duration_since(last).as_millis();
    let cycle_ms = cycle_ms as u128;
    let mut remaining_ms = elapsed_ms % cycle_ms;
    let mut next = current;
    let mut advanced = elapsed_ms >= cycle_ms;
    for _ in 0..frame_count {
        let delay = animated.frames[next].duration_ms.max(10) as u128;
        if remaining_ms < delay {
            break;
        }
        remaining_ms -= delay;
        next = (next + 1) % frame_count;
        advanced = true;
    }
    advanced.then(|| {
        (
            next,
            now - std::time::Duration::from_millis(remaining_ms as u64),
        )
    })
}

fn tick_content_image(image: &mut ContentImageState, now: std::time::Instant,
    visible: bool, target_width: u32, target_height: u32,
) -> bool {
    let Some(animated) = image.animated_image.as_mut() else { return false; };
    let mut changed = false;
    if !visible {
        if animated.fully_decoded && animated.source_bytes.is_some() && animated.frames.len() > 1
            && crate::html::collapse_animated_image(std::sync::Arc::make_mut(animated), image.animated_image_frame)
        {
            image.animated_image_frame = 0; image.animated_image_last_tick = None;
            changed = true;
        }
    } else {
        if animated.source_bytes.is_some() && !animated.fully_decoded
            && crate::html::poll_animated_image_expansion(std::sync::Arc::make_mut(animated), target_width, target_height)
        {
            image.animated_image_frame = 0; image.animated_image_last_tick = Some(now);
            changed = true;
        }
        let current = image.animated_image_frame.min(animated.frames.len().saturating_sub(1));
        if let Some((next, start)) = advance_animated_image_frame(animated, current,
            image.animated_image_last_tick.unwrap_or(now), now)
        {
            image.animated_image_frame = next; image.animated_image_last_tick = Some(start);
            changed |= next != current;
        } else if image.animated_image_last_tick.is_none() { image.animated_image_last_tick = Some(now); }
    }
    if changed {
        image.image_data = animated.frames.get(image.animated_image_frame).map(|frame| frame.pixels.clone());
        image.image_data_width = animated.width; image.image_data_height = animated.height;
    }
    changed
}

fn collapse_node_animation(node: &mut WebCore) -> bool {
    let Some(animated) = node.animated_image.as_mut() else {
        return false;
    };
    if !crate::html::collapse_animated_image(animated, node.animated_image_frame) {
        return false;
    }
    node.animated_image_frame = 0;
    node.animated_image_last_tick = None;
    node.image_data = animated.frames.first().map(|frame| frame.pixels.clone());
    node.image_data_width = animated.width;
    node.image_data_height = animated.height;
    true
}

fn collapse_animated_subtree(node: &mut WebCore) {
    if let Some(image) = node.content_image.as_mut() {
        tick_content_image(image, std::time::Instant::now(), false, 1, 1);
        return;
    }
    collapse_node_animation(node);
    for child in &mut node.children {
        collapse_animated_subtree(child);
    }
}

fn has_animated_images(node: &WebCore) -> bool {
    if let Some(image) = &node.content_image {
        return image.animated_image.as_ref().is_some_and(|animated| animated.can_animate());
    }
    node.animated_image
        .as_ref()
        .is_some_and(|animated| animated.can_animate())
        || node.children.iter().any(has_animated_images)
}

#[cfg(test)]
thread_local! {
    static ANIMATED_PRESENCE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Document {
    #[cfg(test)]
    pub(crate) fn take_animated_presence_visits_for_test() -> usize {
        ANIMATED_PRESENCE_VISITS.with(|visits| visits.replace(0))
    }
}

fn has_visible_animated_images(node: &WebCore, scroll_y: f32, viewport_h: f32) -> bool {
    fn walk(
        node: &WebCore,
        scroll_y: f32,
        viewport_h: f32,
        inherited_visible: bool,
        clip_top: f32,
        clip_bottom: f32,
    ) -> bool {
        #[cfg(test)]
        ANIMATED_PRESENCE_VISITS.with(|visits| visits.set(visits.get() + 1));
        let visible = inherited_visible && !animated_image_hidden_by_style(node);
        if !visible {
            return false;
        }
        if let Some(image) = &node.content_image {
            return animated_image_intersects_clip(node, scroll_y, viewport_h, clip_top, clip_bottom)
                && image.animated_image.as_ref().is_some_and(|animated| animated.can_animate());
        }
        if animated_image_intersects_clip(node, scroll_y, viewport_h, clip_top, clip_bottom)
            && node
                .animated_image
                .as_ref()
                .is_some_and(|animated| animated.can_animate())
        {
            return true;
        }
        let (child_clip_top, child_clip_bottom) =
            animated_child_clip(node, scroll_y, viewport_h, clip_top, clip_bottom);
        if child_clip_bottom < child_clip_top {
            return false;
        }
        node.children.iter().any(|child| {
            walk(
                child,
                scroll_y,
                viewport_h,
                visible,
                child_clip_top,
                child_clip_bottom,
            )
        })
    }

    walk(
        node,
        scroll_y,
        viewport_h,
        true,
        scroll_y,
        scroll_y + viewport_h,
    )
}

fn next_visible_animated_image_deadline(
    node: &WebCore,
    now: std::time::Instant,
    scroll_y: f32,
    viewport_h: f32,
) -> Option<std::time::Instant> {
    fn walk(
        node: &WebCore,
        now: std::time::Instant,
        scroll_y: f32,
        viewport_h: f32,
        inherited_visible: bool,
        clip_top: f32,
        clip_bottom: f32,
        best: &mut Option<std::time::Instant>,
    ) {
        let visible = inherited_visible && !animated_image_hidden_by_style(node);
        if !visible {
            return;
        }
        if let Some(image) = &node.content_image {
            if animated_image_intersects_clip(node, scroll_y, viewport_h, clip_top, clip_bottom)
                && let Some(animated) = image.animated_image.as_ref().filter(|animated| animated.can_animate())
                && let Some(frame) = animated.frames.get(image.animated_image_frame)
            {
                let delay = std::time::Duration::from_millis(frame.duration_ms.max(10) as u64);
                let due = image.animated_image_last_tick.map(|last| last + delay).unwrap_or(now);
                if best.is_none_or(|existing| due < existing) { *best = Some(due); }
            }
            return;
        }
        if animated_image_intersects_clip(node, scroll_y, viewport_h, clip_top, clip_bottom)
            && let Some(animated) = node.animated_image.as_ref()
            && animated.can_animate()
        {
            let current = node
                .animated_image_frame
                .min(animated.frames.len().saturating_sub(1));
            let delay = std::time::Duration::from_millis(
                animated.frames[current].duration_ms.max(10) as u64,
            );
            let due = node
                .animated_image_last_tick
                .map(|last| last + delay)
                .unwrap_or(now);
            if best.is_none_or(|existing| due < existing) {
                *best = Some(due);
            }
        }
        let (child_clip_top, child_clip_bottom) =
            animated_child_clip(node, scroll_y, viewport_h, clip_top, clip_bottom);
        if child_clip_bottom < child_clip_top {
            return;
        }
        for child in &node.children {
            walk(
                child,
                now,
                scroll_y,
                viewport_h,
                visible,
                child_clip_top,
                child_clip_bottom,
                best,
            );
        }
    }

    let mut best = None;
    walk(
        node,
        now,
        scroll_y,
        viewport_h,
        true,
        scroll_y,
        scroll_y + viewport_h,
        &mut best,
    );
    best
}

fn animated_image_hidden_by_style(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::None)
        || !node.style.text.visibility
        || node.style.effects.opacity <= 0.0
}

fn animated_image_intersects_clip(
    node: &WebCore,
    scroll_y: f32,
    viewport_h: f32,
    clip_top: f32,
    clip_bottom: f32,
) -> bool {
    let rect = node.layout.margin_rect;
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return viewport_h.is_infinite();
    }
    let (top, bottom) = animated_vertical_interval(node, scroll_y);
    let viewport_top = scroll_y;
    let viewport_bottom = scroll_y + viewport_h;
    bottom >= viewport_top && top <= viewport_bottom && bottom >= clip_top && top <= clip_bottom
}

fn animated_child_clip(
    node: &WebCore,
    scroll_y: f32,
    _viewport_h: f32,
    clip_top: f32,
    clip_bottom: f32,
) -> (f32, f32) {
    if matches!(
        node.style.box_.overflow_y,
        Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto
    ) {
        let content = node.layout.content_rect;
        if content.h <= 0.0 {
            return (1.0, 0.0);
        }
        let (top, bottom) = if node.is_viewport_fixed() {
            (scroll_y + content.y, scroll_y + content.y + content.h)
        } else {
            (content.y, content.y + content.h)
        };
        (clip_top.max(top), clip_bottom.min(bottom))
    } else {
        (clip_top, clip_bottom)
    }
}

fn animated_vertical_interval(node: &WebCore, scroll_y: f32) -> (f32, f32) {
    let rect = node.layout.margin_rect;
    if node.is_viewport_fixed() {
        (scroll_y + rect.y, scroll_y + rect.y + rect.h)
    } else {
        (rect.y, rect.y + rect.h)
    }
}

fn mark_layout_path_dirty(node: &mut WebCore, path: &[usize]) -> bool {
    if path.is_empty() {
        mark_layout_node_dirty(node);
        return true;
    }
    let Some(child) = node.children.get_mut(path[0]) else {
        return false;
    };
    if mark_layout_path_dirty(child, &path[1..]) {
        node.layout.cached_intrinsic_w.set(f32::NAN);
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
        return true;
    }
    false
}

fn mark_layout_node_dirty(node: &mut WebCore) {
    node.layout.layout_dirty = true;
    node.layout.cached_intrinsic_w.set(f32::NAN);
    node.layout.intrinsic_dirty = true;
    node.has_dirty_layout_descendant = true;
}

#[cfg(test)]
mod tests {
    #[test]
    fn generated_content_image_results_reject_empty_and_stale_sources() {
        let base = "https://example.test/";
        let mut node = super::WebCore::new("img");
        node.generated_content_image = true;
        node.attributes.insert("src", "generated.svg");
        let expected = "https://example.test/generated.svg";
        assert!(super::element_image_result_is_current(&node, expected, base, false));
        assert!(super::element_image_result_is_current(&node, expected, base, true));
        node.counter_symbol_image = true;
        assert!(!super::element_image_result_is_current(&node, expected, base, true));
        node.counter_symbol_image = false;
        assert!(!super::element_image_result_is_current(&node, "https://example.test/old.svg", base, false));
        node.attributes.insert("src", "");
        assert!(!super::element_image_result_is_current(&node, expected, base, false));
    }

    #[test]
    fn css_content_image_results_reject_empty_and_superseded_sources() {
        let mut node = super::WebCore::new("img");
        let base = "https://example.test/";
        let author = "https://example.test/author.svg";
        node.attributes.insert("src", "author.svg");
        node.resolved_src = author.into();
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "url('')");
        super::reconcile_content_image(&mut node, base);
        assert!(!super::content_image_result_is_current(&node, author, base));
        assert!(super::element_image_result_is_current(&node, author, base, false));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "url(replacement.svg)");
        let replacement = "https://example.test/replacement.svg";
        super::reconcile_content_image(&mut node, base);
        assert!(super::content_image_result_is_current(&node, replacement, base));
        assert!(super::element_image_result_is_current(&node, author, base, false));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "url(next.svg)");
        assert!(!super::content_image_result_is_current(&node, replacement, base));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "none");
        super::reconcile_content_image(&mut node, base);
        assert!(node.content_image.is_none());
        assert_eq!(node.resolved_src, author);
        assert!(super::element_image_result_is_current(&node, author, base, false));
        node.attributes.remove("src");
        node.resolved_src.clear();
        assert!(!super::element_image_result_is_current(&node, replacement, base, false));
        assert!(!super::element_image_result_is_current(&node, replacement, base, true));
    }

    fn resize_author_aggregate_fixture() -> Document {
        let mut doc = crate::parse_html("<!doctype html><body><div class=probe></div>");
        doc.base_url = "https://resize-aggregate.test/page".into();
        doc.preserve_stylesheet_document_order = true;
        doc.document_stylesheets = vec![
            DocumentStylesheet::Inline {
                css: ":root{--size:17px}body{margin:0}.probe{width:var(--size);height:11px;color:red;background:currentColor}@media(min-width:600px){:root{--size:23px}}@media(min-height:300px){@keyframes pulse{to{opacity:.4}}}".into(),
                media: String::new(),
            },
            DocumentStylesheet::Linked { href: "middle.css".into(), media: "(min-width:500px)".into() },
            DocumentStylesheet::Inline {
                css: ".probe{color:green;padding-left:3px}".into(),
                media: "(min-height:300px)".into(),
            },
        ];
        let mut middle = crate::css::Stylesheet::default();
        middle.parse_and_add_author(".probe{color:blue;margin-left:7px}");
        doc.loaded_stylesheet_slots.insert(1, middle);
        doc.reevaluate_stylesheet_media(640.0, 400.0);
        doc.style_dirty = false;
        doc
    }

    fn assert_resize_author_aggregate_parity(actual: &Document, expected: &Document) {
        assert!(crate::css::cascade_preparation::same_sheet_source(
            &actual.stylesheet, &expected.stylesheet));
        assert_eq!(actual.stylesheet.variables, expected.stylesheet.variables);
        assert_eq!(actual.stylesheet.counter_style_viewport, expected.stylesheet.counter_style_viewport);
        assert_eq!(actual.style_dirty, expected.style_dirty);
        assert_author_matches_uncopied_rebuild(actual);
        let snapshot = |doc: &Document| {
            let mut doc = doc.clone();
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = doc.viewport_h;
            let width = doc.viewport_w;
            engine.layout(&mut doc, width);
            let mut nodes = Vec::new();
            Document::walk_all(&doc.root, &mut |node| {
                nodes.push((node.node_id, node.style.clone(), node.layout.margin_rect,
                    node.layout.border_rect, node.layout.padding_rect, node.layout.content_rect,
                    node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height));
            });
            nodes
        };
        assert_eq!(snapshot(actual), snapshot(expected));
        for scale in [1.0, 2.0] {
            let render = |source: &Document| {
                let mut doc = source.clone();
                let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                let mut renderer = crate::Renderer::from_font_system(fonts);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.font_system = Some(&mut renderer.font_system);
                engine.viewport_h = doc.viewport_h;
                engine.scale = scale;
                let width = doc.viewport_w;
                engine.layout(&mut doc, width);
                let mut pixels = tiny_skia::Pixmap::new(
                    (doc.viewport_w * scale).ceil() as u32,
                    (doc.viewport_h * scale).ceil() as u32,
                ).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                pixels
            };
            let actual_pixels = render(actual);
            let expected_pixels = render(expected);
            assert_eq!((actual_pixels.width(), actual_pixels.height()),
                (expected_pixels.width(), expected_pixels.height()));
            if let Some(byte) = actual_pixels.data().iter().zip(expected_pixels.data())
                .position(|(actual, expected)| actual != expected)
            {
                let pixel = byte / 4;
                let start = pixel * 4;
                panic!("resize aggregate pixel mismatch DPR={scale} x={} y={} actual={:?} expected={:?}",
                    pixel % actual_pixels.width() as usize, pixel / actual_pixels.width() as usize,
                    &actual_pixels.data()[start..start + 4],
                    &expected_pixels.data()[start..start + 4]);
            }
        }
    }

    #[test]
    fn resize_author_aggregate_same_membership_reuses_fragments_and_resolves_variables() {
        let mut actual = resize_author_aggregate_fixture();
        let mut expected = actual.clone();
        // The second resize crosses an INTERNAL rule threshold, not a slot
        // membership threshold. It must still resolve variables canonically.
        for (width, height, size) in [(650.0, 410.0, "23px"), (550.0, 320.0, "17px"), (560.0, 330.0, "17px")] {
            actual.style_dirty = false;
            expected.style_dirty = false;
            let rules = actual.stylesheet.rules.as_ptr();
            RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
            actual.reevaluate_stylesheet_media_on_resize(width, height, crate::css::color_scheme_preference());
            assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get), [0, 0]);
            assert_eq!(actual.stylesheet.rules.as_ptr(), rules);
            expected.reevaluate_stylesheet_media(width, height);
            assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get), [1, 3]);
            assert_eq!(actual.stylesheet.variables.get("--size").map(String::as_str), Some(size));
            assert_resize_author_aggregate_parity(&actual, &expected);
        }
    }

    #[test]
    fn resize_provenance_preexisting_dirty_cannot_be_cleared_by_trusted_owner() {
        let mut actual = resize_author_aggregate_fixture();
        actual.style_dirty = true;
        let mut expected = actual.clone();
        RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
        actual.reevaluate_stylesheet_media_on_resize_with_provenance(
            650.0, 410.0, crate::css::color_scheme_preference(), true);
        assert!(actual.style_dirty, "owner eligibility cannot erase preexisting dirtiness");
        assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get)[0], 1);
        expected.reevaluate_stylesheet_media(650.0, 410.0);
        assert_resize_author_aggregate_parity(&actual, &expected);
    }

    #[test]
    fn resize_provenance_stale_color_preference_retains_full_style_dirty() {
        let current = crate::css::color_scheme_preference();
        let previous = match current {
            crate::css::ColorSchemePreference::Light => crate::css::ColorSchemePreference::Dark,
            crate::css::ColorSchemePreference::Dark => crate::css::ColorSchemePreference::Light,
        };
        let mut actual = resize_author_aggregate_fixture();
        actual.style_dirty = false;
        let mut expected = actual.clone();
        actual.reevaluate_stylesheet_media_on_resize_with_provenance(650.0, 410.0, previous, true);
        expected.reevaluate_stylesheet_media(650.0, 410.0);
        assert!(actual.style_dirty);
        assert_resize_author_aggregate_parity(&actual, &expected);
    }

    #[test]
    fn resize_author_aggregate_slot_thresholds_restore_exact_inline_linked_order() {
        let mut actual = resize_author_aggregate_fixture();
        let mut expected = actual.clone();
        for (width, height, clones) in [(499.0, 400.0, 2), (501.0, 400.0, 3),
            (501.0, 299.0, 2), (501.0, 301.0, 3)] {
            actual.style_dirty = false;
            expected.style_dirty = false;
            RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
            actual.reevaluate_stylesheet_media_on_resize(width, height, crate::css::color_scheme_preference());
            assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get), [1, clones]);
            expected.reevaluate_stylesheet_media(width, height);
            assert_resize_author_aggregate_parity(&actual, &expected);
        }
    }

    #[test]
    fn resize_author_aggregate_preference_change_with_equal_slot_counts_rebuilds() {
        let current = crate::css::color_scheme_preference();
        let previous = match current {
            crate::css::ColorSchemePreference::Light => crate::css::ColorSchemePreference::Dark,
            crate::css::ColorSchemePreference::Dark => crate::css::ColorSchemePreference::Light,
        };
        let mut actual = crate::parse_html("<!doctype html><body><div class=probe></div>");
        actual.base_url = "https://resize-preference.test/page".into();
        actual.preserve_stylesheet_document_order = true;
        for (slot, (media, css)) in [
            ("(prefers-color-scheme:light)", "body{margin:0}.probe{width:23px;height:11px;background:green}"),
            ("(prefers-color-scheme:dark)", "body{margin:0}.probe{width:23px;height:11px;background:blue}"),
        ].into_iter().enumerate() {
            let source: std::sync::Arc<str> = css.into();
            let sheet = crate::parsed_inline_stylesheet(&source, &actual.base_url);
            actual.document_stylesheets.push(DocumentStylesheet::Inline {
                css: source.clone(), media: media.into(),
            });
            actual.inline_stylesheet_cache.insert(slot, CachedInlineStylesheet {
                source, base_url: actual.base_url.clone(), sheet,
            });
        }
        actual.reevaluate_stylesheet_media(640.0, 400.0);
        // Construct the previously published aggregate instead of changing the
        // process-global preference and racing unrelated parallel tests.
        let previous_slot = usize::from(previous == crate::css::ColorSchemePreference::Dark);
        let previous_sheet = actual.inline_stylesheet_cache[&previous_slot].sheet.clone();
        actual.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(actual.quirks);
        actual.stylesheet.append_fragment((*previous_sheet).clone());
        actual.stylesheet.set_media_environment(640.0, 400.0, actual.device_pixel_ratio);
        actual.stylesheet.resolve_variables_for_viewport(640.0, 400.0);
        actual.style_dirty = false;
        assert!(actual.resize_preserves_author_aggregate(650.0, 410.0, current),
            "equal slot counts alone cannot distinguish the previous aggregate");
        let mut expected = actual.clone();
        expected.reevaluate_stylesheet_media(650.0, 410.0);
        assert!(!crate::css::cascade_preparation::same_sheet_source(
            &actual.stylesheet, &expected.stylesheet));
        RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
        actual.reevaluate_stylesheet_media_on_resize(650.0, 410.0, previous);
        assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get), [1, 1]);
        assert_resize_author_aggregate_parity(&actual, &expected);
    }

    #[test]
    fn resize_author_aggregate_dirty_source_and_environment_changes_rebuild() {
        for mutation in 0..7 {
            let mut actual = resize_author_aggregate_fixture();
            match mutation {
                0 => actual.style_dirty = true,
                1 => {
                    // Even a raw inline replacement with forgotten dirtiness
                    // is rejected by the existing cached source identity.
                    if let DocumentStylesheet::Inline { css, .. } = &mut actual.document_stylesheets[0] {
                        *css = ".probe{width:31px;color:black}".into();
                    }
                }
                2 => {
                    actual.loaded_stylesheet_slots.get_mut(&1).unwrap()
                        .parse_and_add_author(".probe{height:29px}");
                    actual.style_dirty = true;
                }
                3 => actual.base_url = "https://resize-aggregate.test/replaced/page".into(),
                4 => actual.device_pixel_ratio = 2.0,
                5 => actual.stylesheet.counter_style_viewport = (123.0, 456.0),
                _ => {
                    actual.document_stylesheets.swap(0, 2);
                    actual.style_dirty = true;
                }
            }
            let mut expected = actual.clone();
            RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
            actual.reevaluate_stylesheet_media_on_resize(650.0, 410.0, crate::css::color_scheme_preference());
            assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(std::cell::Cell::get), [1, 3], "mutation {mutation}");
            expected.reevaluate_stylesheet_media(650.0, 410.0);
            assert_resize_author_aggregate_parity(&actual, &expected);
        }
    }

    #[test]
    fn media_resolution_async_inline_work_uses_current_dpr_without_mutating_cache() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.viewport_w = 320.0;
        doc.viewport_h = 240.0;
        doc.device_pixel_ratio = 2.0;
        doc.reserve_streamed_inline_stylesheet(".density{color:green}".into(),
            "(min-resolution:2dppx)".into());
        let request = doc.take_inline_stylesheet_requests().pop().unwrap();
        let slot = request.0;
        let result = inline_worker_result(request);
        doc.device_pixel_ratio = 1.0;
        doc.reevaluate_stylesheet_media(320.0, 240.0);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(result).unwrap();
        doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO);
        let cached = doc.inline_stylesheet_cache[&slot].sheet.clone();
        assert!(!doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".density"));
        doc.device_pixel_ratio = 2.0;
        doc.reevaluate_stylesheet_media(320.0, 240.0);
        assert!(doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".density"));
        assert!(std::sync::Arc::ptr_eq(&cached, &doc.inline_stylesheet_cache[&slot].sheet));
        assert_eq!(cached.device_pixel_ratio(), 1.0);
        assert!(doc.take_inline_stylesheet_requests().is_empty());
    }

    fn inline_worker_result(request: (usize, std::sync::Arc<str>, String, String)) -> crate::types::PendingStylesheetResult {
        let (slot, source, base, media) = request;
        let parsed = crate::parsed_inline_stylesheet(&source, &base);
        let mut update = crate::types::PendingStylesheetResult::replace(slot, String::new(), (*parsed).clone(), media);
        update.inline_source = Some((source, base, parsed));
        update
    }

    #[test]
    fn removing_exposed_inline_sheet_rejects_its_pending_parse_result() {
        let mut doc = crate::parse_html("<!doctype html><style id=sheet>.deferred { color: red }</style>");
        let owner = doc.get_element_by_id("sheet").unwrap();
        let slot = doc.style_sheet_list()[0].slot;
        doc.inline_stylesheet_cache.remove(&slot);
        doc.async_inline_stylesheet_slots.insert(slot);
        let pending = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        doc.constructed_sheets.retain_author_handle(slot);

        doc.remove_child(owner);
        assert!(doc.style_sheet_list().is_empty());
        assert!(!doc.has_pending_async_inline_stylesheets());
        assert!(doc.async_inline_stylesheet_requests.is_empty());
        let detached = doc.with_author_style_sheet(slot, |sheet| sheet.grouped_css_rules(&[]))
            .flatten().unwrap();
        assert_eq!(detached.len(), 1);
        assert!(detached[0].contains(".deferred"));

        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(pending).unwrap();
        doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO);
        assert!(!doc.inline_stylesheet_cache.contains_key(&slot));
        assert!(!doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".deferred"));
        assert_eq!(doc.with_author_style_sheet(slot, |sheet| sheet.grouped_css_rules(&[]))
            .flatten(), Some(detached));

        doc.append_child(doc.head().unwrap(), owner);
        assert_ne!(doc.style_sheet_list()[0].slot, slot);
        assert!(doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".deferred"));
    }

    #[test]
    fn async_inline_reservation_rebuilds_never_parse_pending_sources() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://pending-inline.test/old/page".into();
        doc.viewport_w = 320.0;
        doc.viewport_h = 200.0;
        doc.reserve_streamed_inline_stylesheet(".deferred{color:red}".into(), String::new());
        assert!(doc.has_pending_async_inline_stylesheets());
        assert_eq!(doc.take_inline_stylesheet_requests().len(), 1);
        assert!(doc.take_inline_stylesheet_requests().is_empty());
        doc.reevaluate_stylesheet_media(640.0, 200.0);
        doc.apply_streamed_doctype(None);
        assert!(doc.inline_stylesheet_cache.is_empty());
        assert!(!doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".deferred"));
        doc.base_url = "https://pending-inline.test/new/page".into();
        doc.rebuild_author_stylesheet_from_document_order();
        let requests = doc.take_inline_stylesheet_requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].2, doc.base_url);
        assert!(doc.inline_stylesheet_cache.is_empty());
    }

    #[test]
    fn async_inline_cumulative_snapshots_coalesce_without_losing_linked_fragments() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://inline-batch.test/index.html".into();
        doc.reserve_streamed_inline_stylesheet(".local{color:green}".into(), String::new());
        let request = doc.take_inline_stylesheet_requests().remove(0);
        let first = inline_worker_result(request.clone());
        let (slot, source, base, media) = request;
        let mut complete = stylesheet_with_rule(".imported");
        complete.append_fragment((*crate::parsed_inline_stylesheet(&source, &base)).clone());
        let complete = std::sync::Arc::new(complete);
        let mut last = crate::types::PendingStylesheetResult::replace(
            slot, String::new(), (*complete).clone(), media);
        last.inline_source = Some((source, base, complete.clone()));
        let url = "https://inline-batch.test/linked.css";
        doc.document_stylesheets.push(DocumentStylesheet::Linked { href: url.into(), media: String::new() });
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(first).unwrap();
        tx.send(crate::types::PendingStylesheetResult::fragment(1, url.into(), stylesheet_with_rule(".linked"), String::new())).unwrap();
        tx.send(last).unwrap();
        drop(tx);
        doc.pending_stylesheets = Some(rx);
        assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert!(std::sync::Arc::ptr_eq(&doc.inline_stylesheet_cache[&0].sheet, &complete));
        let selectors: Vec<_> = doc.stylesheet.rules.iter().filter_map(|rule| {
            matches!(rule.original_selector.as_str(), ".imported" | ".local" | ".linked")
                .then_some(rule.original_selector.as_str())
        }).collect();
        assert_eq!(selectors, [".imported", ".local", ".linked"]);
    }

    #[test]
    fn async_inline_reverse_delivery_preserves_mixed_source_order_and_metadata() {
        let mut doc = crate::parse_html("<!doctype html><body><p id=probe>Ready</p>");
        doc.base_url = "https://ordered-inline.test/page".into();
        doc.viewport_w = 320.0;
        doc.viewport_h = 200.0;
        doc.reserve_streamed_inline_stylesheet(":root{--ink:red}@layer base{#probe{padding-left:1px}}@keyframes pulse{from{opacity:0}to{opacity:1}}@font-face{font-family:Unused;src:url(data:font/ttf;base64,AA==)}".into(), String::new());
        let linked_url = "https://ordered-inline.test/middle.css";
        doc.document_stylesheets.push(super::DocumentStylesheet::Linked { href: linked_url.into(), media: String::new() });
        doc.reserve_streamed_inline_stylesheet(":root{--ink:green}#probe{color:var(--ink)}".into(), String::new());
        let mut requests = doc.take_inline_stylesheet_requests();
        let first = inline_worker_result(requests.remove(0));
        let last = inline_worker_result(requests.remove(0));
        let mut middle = crate::css::Stylesheet::default();
        middle.parse_and_add_author(":root{--ink:blue}");
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(last).unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.variables.get("--ink").map(String::as_str), Some("green"));
        assert!(doc.has_pending_async_inline_stylesheets());
        tx.send(crate::types::PendingStylesheetResult::fragment(1, linked_url.into(), middle, String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.variables.get("--ink").map(String::as_str), Some("green"));
        tx.send(first).unwrap();
        drop(tx);
        assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.variables.get("--ink").map(String::as_str), Some("green"));
        assert_eq!(doc.stylesheet.font_faces.len(), 1);
        assert!(doc.stylesheet.keyframes.contains_key("pulse"));
        assert_eq!(doc.loaded_linked_stylesheets.len(), 1);
        assert_eq!(doc.loaded_stylesheet_slots.len(), 1);
        assert!(doc.loaded_stylesheet_slots.contains_key(&1));
        assert!(!doc.has_pending_async_inline_stylesheets());
        assert!(doc.async_inline_stylesheet_requests.is_empty());
    }

    #[test]
    fn async_inline_discards_stale_source_and_base_without_replacing_ready_styles() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://stale-inline.test/old/page".into();
        doc.reserve_streamed_inline_stylesheet(":root{--ink:red}".into(), String::new());
        let old_source = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        let new_source: std::sync::Arc<str> = ":root{--ink:green}".into();
        doc.document_stylesheets[0] = super::DocumentStylesheet::Inline { css: new_source, media: String::new() };
        let old_base = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        doc.base_url = "https://stale-inline.test/new/page".into();
        let ready = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(ready).unwrap();
        tx.send(old_source).unwrap();
        tx.send(old_base).unwrap();
        drop(tx);
        doc.pending_stylesheets = Some(rx);
        assert!(doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.variables.get("--ink").map(String::as_str), Some("green"));
        assert_eq!(doc.inline_stylesheet_cache[&0].base_url, doc.base_url);
        assert!(doc.async_inline_stylesheet_requests.is_empty());
        let mut restored = doc.clone();
        assert!(restored.take_inline_stylesheet_requests().is_empty());
    }

    #[test]
    fn async_inline_inactive_media_defers_work_until_needed() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://media-inline.test/page".into();
        doc.viewport_w = 320.0;
        doc.viewport_h = 200.0;
        doc.reserve_streamed_inline_stylesheet(".wide{color:red}".into(), "(min-width:500px)".into());
        assert!(!doc.has_pending_async_inline_stylesheets());
        assert!(doc.take_inline_stylesheet_requests().is_empty());
        doc.reevaluate_stylesheet_media(640.0, 200.0);
        assert!(doc.has_pending_async_inline_stylesheets());
        let ready = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        doc.reevaluate_stylesheet_media(320.0, 200.0);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(ready).unwrap();
        drop(tx);
        doc.pending_stylesheets = Some(rx);
        assert!(!doc.poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO));
        assert!(!doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".wide"));
        doc.reevaluate_stylesheet_media(640.0, 200.0);
        assert!(doc.take_inline_stylesheet_requests().is_empty());
        assert!(doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".wide"));
    }

    use super::*;

    fn slot_eligibility_mode<R>(original: bool, run: impl FnOnce() -> R) -> (R, [usize; 3]) {
        struct Restore(bool, Option<[usize; 3]>);
        impl Drop for Restore {
            fn drop(&mut self) {
                SLOT_ELIGIBILITY_ORIGINAL.set(self.0);
                SLOT_ELIGIBILITY_WORK.set(self.1);
            }
        }
        let _restore = Restore(SLOT_ELIGIBILITY_ORIGINAL.replace(original),
            SLOT_ELIGIBILITY_WORK.replace(Some([0; 3])));
        let result = run();
        (result, SLOT_ELIGIBILITY_WORK.get().unwrap())
    }

    fn slot_eligibility_fixture() -> Document {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(doc.quirks);
        doc.base_url = "https://slot-cache.test/path/index.html".into();
        doc.viewport_w = 800.0;
        doc.viewport_h = 400.0;
        doc.preserve_stylesheet_document_order = true;
        for href in ["first.css", "middle.css", "last.css"] {
            doc.document_stylesheets.push(DocumentStylesheet::Linked {
                href: href.into(), media: String::new(),
            });
        }
        doc
    }

    fn assert_slot_eligibility_helpers(doc: &Document, cache: &mut SlotEligibilityCache) {
        let plain = stylesheet_with_rule(".plain");
        let mut metadata = crate::css::Stylesheet::default();
        metadata.parse_and_add_author("@layer theme{.metadata{color:red}}");
        for idx in 0..=doc.document_stylesheets.len() {
            assert_eq!(doc.can_append_inline_stylesheet_slot_with_facts(idx, cache),
                doc.can_append_inline_stylesheet_slot_original(idx), "inline slot={idx}");
            assert_eq!(doc.can_append_inline_stylesheet_slot(idx),
                doc.can_append_inline_stylesheet_slot_original(idx), "direct inline slot={idx}");
            let url = match doc.document_stylesheets.get(idx) {
                Some(DocumentStylesheet::Linked { href, .. }) => crate::html::resolve_url(href, &doc.base_url),
                _ => "https://slot-cache.test/missing.css".into(),
            };
            for url in [url.as_str(), "https://slot-cache.test/wrong.css"] {
                assert_eq!(doc.can_append_linked_stylesheet_fragment_with_facts(idx, url, cache),
                    doc.can_append_linked_stylesheet_fragment_original(idx, url), "linked slot={idx} url={url}");
                assert_eq!(doc.can_append_linked_stylesheet_fragment(idx, url),
                    doc.can_append_linked_stylesheet_fragment_original(idx, url), "direct linked slot={idx} url={url}");
                for fragment in [&plain, &metadata] {
                    assert_eq!(doc.plain_fragment_insert_index_with_facts(idx, url, fragment, cache),
                        doc.plain_fragment_insert_index_original(idx, url, fragment), "insert slot={idx} url={url}");
                    assert_eq!(doc.plain_fragment_insert_index(idx, url, fragment),
                        doc.plain_fragment_insert_index_original(idx, url, fragment), "direct insert slot={idx} url={url}");
                }
            }
        }
    }

    #[test]
    fn slot_eligibility_cache_exact_work_and_lazy_early_exits() {
        let doc = slot_eligibility_fixture();
        let url = "https://slot-cache.test/path/last.css";
        let plain = stylesheet_with_rule(".plain");
        let (_, original) = slot_eligibility_mode(true, || {
            for _ in 0..4 {
                assert!(doc.can_append_linked_stylesheet_fragment(2, url));
                assert!(doc.can_append_inline_stylesheet_slot(2));
                assert_eq!(doc.plain_fragment_insert_index(2, url, &plain), Some(doc.stylesheet.rules.len()));
            }
        });
        let (_, cached) = slot_eligibility_mode(false, || {
            let mut cache = SlotEligibilityCache::default();
            for _ in 0..4 {
                assert!(doc.can_append_linked_stylesheet_fragment_with_facts(2, url, &mut cache));
                assert!(doc.can_append_inline_stylesheet_slot_with_facts(2, &mut cache));
                assert_eq!(doc.plain_fragment_insert_index_with_facts(2, url, &plain, &mut cache),
                    Some(doc.stylesheet.rules.len()));
            }
        });
        // This fixture uses empty media only: evaluations 32 -> 3, URLs 40 -> 3.
        assert_eq!(original, [0, 32, 40]);
        assert_eq!(cached, [1, 3, 3]);
        let (_, direct) = slot_eligibility_mode(false, || {
            for _ in 0..4 {
                assert!(doc.can_append_linked_stylesheet_fragment(2, url));
                assert!(doc.can_append_inline_stylesheet_slot(2));
                assert_eq!(doc.plain_fragment_insert_index(2, url, &plain), Some(doc.stylesheet.rules.len()));
            }
        });
        assert_eq!(direct, original, "direct lookup retains original short-circuit work without cache allocation");
        let (_, untouched) = slot_eligibility_mode(false, || {
            let mut cache = SlotEligibilityCache::default();
            assert!(!doc.can_append_linked_stylesheet_fragment_with_facts(99, url, &mut cache));
            let mut metadata = crate::css::Stylesheet::default();
            metadata.parse_and_add_author("@layer theme{.metadata{color:red}}");
            assert_eq!(doc.plain_fragment_insert_index_with_facts(2, url, &metadata, &mut cache), None);
            assert!(cache.slots.is_empty());
        });
        assert_eq!(untouched, [0; 3]);
        let (_, nonempty) = slot_eligibility_mode(false, || {
            let mut cache = SlotEligibilityCache::default();
            for _ in 0..4 {
                assert!(cache.active(&doc, 2, "(min-width:600px)"));
            }
            assert!(cache.slots.is_empty(), "nonempty media alone must not allocate a cache");
        });
        assert_eq!(nonempty, [0, 4, 0], "all nonempty media remains live, even without a preference feature");
    }

    #[test]
    #[ignore = "mutates process-global color preference: run alone with --ignored --test-threads=1"]
    fn slot_eligibility_cache_color_scheme_changes_keep_live_media() {
        use crate::css::{ColorSchemePreference, color_scheme_preference, set_color_scheme_preference};
        struct Restore(ColorSchemePreference);
        impl Drop for Restore {
            fn drop(&mut self) { set_color_scheme_preference(self.0); }
        }
        let _restore = Restore(color_scheme_preference());
        let queries = [
            "(prefers-color-scheme:light)",
            "(prefers-color-scheme:dark)",
            "(min-width:600px) and (prefers-color-scheme:dark)",
            "not all and (prefers-color-scheme:dark)",
            "(prefers-color-scheme:dark), (max-width:100px)",
            "(min-width:600px)",
        ];
        let mut doc = slot_eligibility_fixture();
        doc.document_stylesheets = queries.iter().enumerate().map(|(slot, media)| {
            DocumentStylesheet::Linked { href: format!("sheet-{slot}.css"), media: (*media).into() }
        }).collect();
        doc.reserve_streamed_inline_stylesheet(".inline{color:green}".into(),
            "(prefers-color-scheme:dark)".into());
        let mut cache = SlotEligibilityCache::default();
        std::thread::scope(|scope| {
            let (change, changes) = std::sync::mpsc::channel();
            let (ack, acknowledgements) = std::sync::mpsc::channel();
            scope.spawn(move || {
                while let Ok(preference) = changes.recv() {
                    set_color_scheme_preference(preference);
                    if ack.send(()).is_err() { break; }
                }
            });
            for (round, preference) in [ColorSchemePreference::Light,
                ColorSchemePreference::Dark, ColorSchemePreference::Light].into_iter().enumerate()
            {
                change.send(preference).unwrap();
                acknowledgements.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                // The worker waits for the next command while both lookup modes
                // and the independent original predicates observe this preference.
                for repeat in 0..2 {
                    let (_, work) = slot_eligibility_mode(false, || {
                        for (slot, entry) in doc.document_stylesheets.iter().enumerate() {
                            let media = match entry {
                                DocumentStylesheet::Linked { media, .. }
                                | DocumentStylesheet::Inline { media, .. } => media,
                            };
                            let active = cache.active(&doc, slot, media);
                            assert_eq!(active, doc.stylesheet_media_matches(media));
                            if slot == 0 { assert_eq!(active, preference == ColorSchemePreference::Light); }
                            if slot == 1 { assert_eq!(active, preference == ColorSchemePreference::Dark); }
                            if let DocumentStylesheet::Linked { href, .. } = entry {
                                assert_eq!(cache.url(&doc, slot, href), crate::html::resolve_url(href, &doc.base_url));
                            }
                        }
                    });
                    assert_eq!(work, if round == 0 && repeat == 0 {
                        [1, queries.len() + 1, queries.len()]
                    } else {
                        [0, queries.len() + 1, 0]
                    });
                    assert!(cache.slots.iter().all(|facts| facts.active.is_none()),
                        "nonempty media must never retain an active result");
                }
                assert_slot_eligibility_helpers(&doc, &mut cache);
            }
            drop(change);
        });
    }

    #[test]
    fn slot_eligibility_cache_helpers_keep_live_stores_sources_and_counts() {
        let mut doc = slot_eligibility_fixture();
        doc.reserve_streamed_inline_stylesheet(".inline{color:green}".into(), String::new());
        let request = doc.take_inline_stylesheet_requests().remove(0);
        let (slot, source, base, _) = request;
        let parsed = crate::parsed_inline_stylesheet(&source, &base);
        let mut cache = SlotEligibilityCache::default();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        let url = "https://slot-cache.test/path/last.css";
        assert!(doc.can_append_linked_stylesheet_fragment_with_facts(0,
            "https://slot-cache.test/path/first.css", &mut cache));
        let linked = stylesheet_with_rule(".last");
        doc.loaded_linked_stylesheets.insert(url.into(), linked.clone());
        doc.rebuild_author_stylesheet_from_document_order();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        assert!(!doc.can_append_linked_stylesheet_fragment_with_facts(0,
            "https://slot-cache.test/path/first.css", &mut cache));
        doc.loaded_stylesheet_slots.insert(2, linked);
        doc.inline_stylesheet_cache.insert(slot, CachedInlineStylesheet {
            source, base_url: base.clone(), sheet: parsed,
        });
        doc.rebuild_author_stylesheet_from_document_order();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        doc.stylesheet.rules.pop();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        let cached = doc.inline_stylesheet_cache.get_mut(&slot).unwrap();
        cached.base_url = "https://stale.test/".into();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        let cached = doc.inline_stylesheet_cache.get_mut(&slot).unwrap();
        cached.base_url = base;
        cached.source = ".stale{color:red}".into();
        assert_slot_eligibility_helpers(&doc, &mut cache);
    }

    #[test]
    fn slot_eligibility_cache_inactive_duplicates_and_new_poll_environment() {
        let mut doc = slot_eligibility_fixture();
        doc.document_stylesheets[2] = DocumentStylesheet::Linked {
            href: "./first.css".into(), media: "(min-width:99999px)".into(),
        };
        let url = "https://slot-cache.test/path/first.css";
        let mut cache = SlotEligibilityCache::default();
        assert_slot_eligibility_helpers(&doc, &mut cache);
        assert!(!doc.can_append_linked_stylesheet_fragment_with_facts(0, url, &mut cache));
        doc.document_stylesheets[2] = DocumentStylesheet::Linked {
            href: "last.css".into(), media: "(min-resolution:2dppx) and (min-width:600px)".into(),
        };
        for (width, dpr, base, active) in [
            (800.0, 1.0, "https://slot-cache.test/path/", false),
            (800.0, 2.0, "https://other.test/new/", true),
            (320.0, 2.0, "https://slot-cache.test/path/", false),
        ] {
            doc.viewport_w = width;
            doc.device_pixel_ratio = dpr;
            doc.base_url = base.into();
            let mut cache = SlotEligibilityCache::default();
            assert_slot_eligibility_helpers(&doc, &mut cache);
            let DocumentStylesheet::Linked { href, media } = &doc.document_stylesheets[2] else { unreachable!() };
            assert_eq!(cache.active(&doc, 2, media), active);
            assert_eq!(cache.url(&doc, 2, href), format!("{base}last.css"));
        }
    }

    #[test]
    fn slot_eligibility_cache_poll_matches_original_and_aggregate_oracle() {
        fn run(original: bool, batch: usize) -> (Document, Vec<(bool, Option<std::ops::Range<usize>>, Option<std::ops::Range<usize>>, bool)>, [usize; 3]) {
            let mut doc = slot_eligibility_fixture();
            doc.reserve_streamed_inline_stylesheet(".inline{color:green}:root{--tone:green}".into(), String::new());
            let inline = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(rx);
            let url = "https://slot-cache.test/path/first.css";
            let last = "https://slot-cache.test/path/last.css";
            tx.send(PendingStylesheetResult::fragment(2, last.into(), stylesheet_with_rule(".last"), String::new())).unwrap();
            // Install a later slot first so the multi-result poll must insert
            // earlier fragments rather than merely exercise tail append.
            assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert_author_matches_uncopied_rebuild(&doc);
            tx.send(PendingStylesheetResult::fragment(0, url.into(), stylesheet_with_rule(".first"), String::new())).unwrap();
            tx.send(PendingStylesheetResult::fragment(0, url.into(), stylesheet_with_rule(".second"), String::new())).unwrap();
            tx.send(inline).unwrap();
            drop(tx);
            let ((doc, statuses), work) = slot_eligibility_mode(original, || {
                let mut statuses = Vec::new();
                while doc.pending_stylesheets.is_some() {
                    let (mut appended, mut added, mut drained) = (None, None, false);
                    let changed = doc.poll_pending_stylesheets_with_status(batch, std::time::Duration::ZERO,
                        &mut appended, &mut added, &mut drained);
                    statuses.push((changed, appended, added, drained));
                    assert_author_matches_uncopied_rebuild(&doc);
                }
                (doc, statuses)
            });
            (doc, statuses, work)
        }
        for batch in [1, 2, 8] {
            let (actual, status, work) = run(false, batch);
            let (expected, expected_status, original_work) = run(true, batch);
            assert_eq!(status, expected_status);
            assert!(crate::css::cascade_preparation::same_sheet_source(&actual.stylesheet, &expected.stylesheet));
            assert_eq!(actual.stylesheet.source_count, expected.stylesheet.source_count);
            assert_eq!(actual.stylesheet.variables, expected.stylesheet.variables);
            assert_eq!(actual.style_dirty, expected.style_dirty);
            assert_eq!(actual.loaded_stylesheet_slots.len(), expected.loaded_stylesheet_slots.len());
            for (slot, sheet) in &actual.loaded_stylesheet_slots {
                assert_eq!(sheet.source_count, expected.loaded_stylesheet_slots[slot].source_count);
                assert!(crate::css::cascade_preparation::same_sheet_source(sheet, &expected.loaded_stylesheet_slots[slot]));
            }
            if batch == 1 { assert_eq!(work, original_work); assert_eq!(work[0], 0); }
            else { assert!(work[0] > 0); }
        }
        let (_, work) = slot_eligibility_mode(false, || {
            let mut doc = slot_eligibility_fixture();
            let (_tx, rx) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(rx);
            assert!(!doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
            assert!(!doc.poll_pending_stylesheets_budgeted(0, std::time::Duration::ZERO));
        });
        assert_eq!(work, [0; 3]);
    }

    #[test]
    fn dom_created_style_element_updates_and_detaches_author_rules() {
        let mut doc = crate::load_html(
            "<html><body><button class='key'>7</button></body></html>",
            800.0,
        );
        let base_rules = doc.stylesheet.rules.len();
        let body = doc.body().unwrap();
        let style = doc.create_element("style");
        let text = doc.create_text_node(".key { width: 60px; }");
        doc.append_child(style, text);
        assert!(!doc.stylesheet.rules.iter().any(|rule| {
            rule.declarations
                .get("width")
                .is_some_and(|value| value == "60px")
        }));

        doc.append_child(body, style);
        assert_eq!(doc.stylesheet.rules.len(), base_rules + 1);
        assert!(doc.stylesheet.rules.iter().any(|rule| {
            rule.declarations
                .get("width")
                .is_some_and(|value| value == "60px")
        }));

        doc.set_text_content(style, ".key { width: 80px; }");
        assert_eq!(doc.stylesheet.rules.len(), base_rules + 1);
        assert!(doc.stylesheet.rules.iter().any(|rule| {
            rule.declarations
                .get("width")
                .is_some_and(|value| value == "80px")
        }));
        assert!(!doc.stylesheet.rules.iter().any(|rule| {
            rule.declarations
                .get("width")
                .is_some_and(|value| value == "60px")
        }));

        doc.remove_child(style);
        assert_eq!(doc.stylesheet.rules.len(), base_rules);
    }

    fn stylesheet_with_rule(selector: &str) -> crate::css::Stylesheet {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(&format!("{selector} {{ color: red }}"));
        sheet
    }

    fn stylesheet_with_color(selector: &str, color: &str) -> crate::css::Stylesheet {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(&format!("{selector} {{ color: {color} }}"));
        sheet
    }

    #[test]
    fn appended_rules_metadata_ordered_linked_append_insert_and_replace() {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://append-metadata.test/".into();
        doc.preserve_stylesheet_document_order = true;
        for href in ["first.css", "last.css"] {
            doc.document_stylesheets.push(DocumentStylesheet::Linked {
                href: href.into(), media: String::new(),
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let initial = doc.stylesheet.rules.len();
        let mut appended = Some(0..0);
        tx.send(crate::types::PendingStylesheetResult::fragment(1,
            "https://append-metadata.test/last.css".into(), stylesheet_with_rule(".last"), String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, Some(initial..initial + 1));
        assert!(doc.style_dirty, "metadata must not suppress existing invalidation");

        tx.send(crate::types::PendingStylesheetResult::fragment(0,
            "https://append-metadata.test/first.css".into(), stylesheet_with_rule(".first"), String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None, "earlier insertion is not a suffix");
        let authored: Vec<_> = doc.stylesheet.rules.iter()
            .filter(|rule| matches!(rule.original_selector.as_str(), ".first" | ".last"))
            .map(|rule| rule.original_selector.as_str()).collect();
        assert_eq!(authored, [".first", ".last"]);

        tx.send(crate::types::PendingStylesheetResult::replace(1,
            "https://append-metadata.test/last.css".into(), stylesheet_with_rule(".replacement"), String::new())).unwrap();
        appended = Some(0..0);
        assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None, "replacement requires the full path");
        appended = Some(0..0);
        assert!(!doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None, "an empty poll clears stale output");
    }

    #[test]
    fn appended_rules_metadata_inline_append_and_replacement() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://append-inline-metadata.test/".into();
        doc.reserve_streamed_inline_stylesheet(".first{color:red}".into(), String::new());
        doc.reserve_streamed_inline_stylesheet(".last{color:blue}".into(), String::new());
        let requests = doc.take_inline_stylesheet_requests();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let initial = doc.stylesheet.rules.len();
        for (offset, request) in requests.into_iter().enumerate() {
            tx.send(inline_worker_result(request)).unwrap();
            let mut appended = None;
            assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
            assert_eq!(appended, Some(initial + offset..initial + offset + 1));
            assert!(doc.style_dirty);
        }
        doc.document_stylesheets[1] = DocumentStylesheet::Inline {
            css: ".replacement{color:green}".into(), media: String::new(),
        };
        tx.send(inline_worker_result(doc.take_inline_stylesheet_requests().remove(0))).unwrap();
        let mut appended = Some(0..0);
        assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None);
    }

    #[test]
    fn added_rules_metadata_tracks_ordered_insertions_without_changing_suffix_contract() {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(doc.quirks);
        doc.base_url = "https://added-rules.test/".into();
        doc.preserve_stylesheet_document_order = true;
        for href in ["first.css", "last.css"] {
            doc.document_stylesheets.push(DocumentStylesheet::Linked {
                href: href.into(), media: String::new(),
            });
        }
        let first_author = doc.stylesheet.rules.len();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let mut appended = None;
        let mut added = None;
        let mut drained = false;
        tx.send(crate::types::PendingStylesheetResult::fragment(1,
            "https://added-rules.test/last.css".into(), stylesheet_with_rule(".last"), String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_with_status(8, std::time::Duration::ZERO,
            &mut appended, &mut added, &mut drained));
        assert_eq!(added, Some(first_author..first_author + 1));
        tx.send(crate::types::PendingStylesheetResult::fragment(0,
            "https://added-rules.test/first.css".into(), stylesheet_with_rule(".first"), String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_with_status(8, std::time::Duration::ZERO,
            &mut appended, &mut added, &mut drained));
        assert_eq!(appended, None);
        assert_eq!(added, Some(first_author..first_author + 1));
        assert_eq!(doc.stylesheet.rules[added.clone().unwrap()].iter()
            .map(|rule| rule.original_selector.as_str()).collect::<Vec<_>>(), [".first"]);
        tx.send(crate::types::PendingStylesheetResult::replace(0,
            "https://added-rules.test/first.css".into(), stylesheet_with_rule(".replacement"), String::new())).unwrap();
        assert!(doc.poll_pending_stylesheets_with_status(8, std::time::Duration::ZERO,
            &mut appended, &mut added, &mut drained));
        assert_eq!(added, None, "replacement can remove old matches and must use the full path");
    }

    #[test]
    fn added_rule_cover_follows_offsets_across_multiple_insertions() {
        let mut cover = None;
        track_added_rule_range(&mut cover, 10, 2);
        assert_eq!(cover, Some(10..12));
        track_added_rule_range(&mut cover, 5, 3);
        assert_eq!(cover, Some(5..15));
        track_added_rule_range(&mut cover, 8, 2);
        assert_eq!(cover, Some(5..17));
        track_added_rule_range(&mut cover, 20, 1);
        assert_eq!(cover, Some(5..21));
        track_added_rule_range(&mut cover, 5, 1);
        assert_eq!(cover, Some(5..22));
        track_added_rule_range(&mut cover, 0, 0);
        assert_eq!(cover, Some(5..22));
    }

    #[test]
    fn appended_rules_metadata_rejects_variables_and_global_metadata_batches() {
        for css in [
            ":root{--tone:red}.target{color:var(--tone)}",
            "@layer theme{.target{color:red}}",
            "@font-face{font-family:probe;src:url(probe.woff2)}.target{color:red}",
            "@property --tone{syntax:'<color>';inherits:false;initial-value:red}.target{color:red}",
            "@counter-style probe{system:cyclic;symbols:'X'}.target{color:red}",
            "@keyframes probe{to{opacity:.5}}.target{color:red}",
        ] {
            let mut doc = Document::new();
            doc.stylesheet = crate::css::ua_stylesheet();
            doc.base_url = "https://append-metadata.test/".into();
            doc.preserve_stylesheet_document_order = true;
            doc.document_stylesheets.push(DocumentStylesheet::Linked {
                href: "main.css".into(), media: String::new(),
            });
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            assert!(!sheet.is_plain_rules_fragment() || sheet.may_change_root_variables(), "{css}");
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(rx);
            tx.send(crate::types::PendingStylesheetResult::fragment(0,
                "https://append-metadata.test/main.css".into(), sheet, String::new())).unwrap();
            tx.send(crate::types::PendingStylesheetResult::fragment(0,
                "https://append-metadata.test/main.css".into(), stylesheet_with_rule(".plain"), String::new())).unwrap();
            let mut appended = Some(0..0);
            assert!(doc.poll_pending_stylesheets_with_appended_rules(2, std::time::Duration::ZERO, &mut appended));
            assert_eq!(appended, None, "one unsafe update disqualifies the entire batch: {css}");
            assert!(doc.style_dirty);
        }
    }

    #[test]
    fn appended_rules_metadata_rejects_unordered_path_and_clears_zero_budget() {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_stylesheet();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(crate::types::PendingStylesheetResult::fragment(0,
            "https://append-metadata.test/main.css".into(), stylesheet_with_rule(".plain"), String::new())).unwrap();
        let mut appended = Some(0..0);
        assert!(!doc.poll_pending_stylesheets_with_appended_rules(0, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None);
        assert!(doc.poll_pending_stylesheets_with_appended_rules(1, std::time::Duration::ZERO, &mut appended));
        assert_eq!(appended, None);
    }

    #[test]
    fn async_inline_ordered_append_reuses_existing_author_storage() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://append-inline.test/".into();
        doc.reserve_streamed_inline_stylesheet(".prefix{color:red}:root{--tone:red}".into(), String::new());
        doc.reserve_streamed_inline_stylesheet("@layer last{.tail{color:green}}:root{--tone:green}".into(), String::new());
        let mut requests = doc.take_inline_stylesheet_requests();
        let first = inline_worker_result(requests.remove(0));
        let last = inline_worker_result(requests.remove(0));
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(first).unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let prefix = doc.stylesheet.rules.iter_mut().find(|rule| rule.original_selector == ".prefix").unwrap();
        prefix.original_selector.reserve(4096);
        let capacity = prefix.original_selector.capacity();
        assert!(doc.can_append_inline_stylesheet_slot(1));
        tx.send(last).unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.rules.iter().find(|rule| rule.original_selector == ".prefix").unwrap()
            .original_selector.capacity(), capacity, "ordered append must retain the existing rule storage");
        assert_eq!(doc.stylesheet.variables.get("--tone").map(String::as_str), Some("green"));
        assert_author_matches_uncopied_rebuild(&doc);
    }

    fn assert_author_matches_uncopied_rebuild(doc: &Document) {
        let mut oracle = doc.clone();
        oracle.rebuild_author_stylesheet_from_document_order();
        oracle.stylesheet.resolve_variables_for_viewport(doc.viewport_w, doc.viewport_h);
        oracle.stylesheet.rebuild_index();
        let actual = &doc.stylesheet;
        let expected = &oracle.stylesheet;
        assert_eq!(actual.rules.len(), expected.rules.len());
        for (actual, expected) in actual.rules.iter().zip(&expected.rules) {
            assert_eq!(actual.original_selector, expected.original_selector);
            assert_eq!(actual.declarations, expected.declarations);
            assert_eq!(actual.important_declarations, expected.important_declarations);
            assert_eq!(actual.layer, expected.layer);
        }
        assert_eq!(actual.source_count, expected.source_count);
        assert_eq!(actual.variables, expected.variables);
        assert_eq!(actual.layer_order, expected.layer_order);
        assert_eq!(actual.font_faces, expected.font_faces);
        assert_eq!(actual.counter_style_viewport, expected.counter_style_viewport);
        assert_eq!(actual.keyframes.len(), expected.keyframes.len());
        for (name, stops) in &actual.keyframes {
            let expected = &expected.keyframes[name];
            assert_eq!(stops.len(), expected.len());
            for (actual, expected) in stops.iter().zip(expected.iter()) {
                assert_eq!(actual.offset, expected.offset);
                assert_eq!(actual.properties, expected.properties);
                assert_eq!(actual.timing_fn, expected.timing_fn);
            }
        }
    }

    #[test]
    fn async_inline_metadata_append_uses_current_viewport() {
        let mut doc = crate::parse_html("<!doctype html><body><ol><li id=probe>Item</li></ol>");
        doc.base_url = "https://metadata-append.test/".into();
        doc.viewport_w = 400.0;
        doc.viewport_h = 200.0;
        doc.reserve_streamed_inline_stylesheet(
            "@media(min-width:300px){@counter-style ticks{system:cyclic;symbols:\"X\";suffix:\" \"}@keyframes pulse{to{opacity:.5}}}@layer markers{li{list-style-type:ticks}}".into(),
            String::new(),
        );
        assert!(doc.can_append_inline_stylesheet_slot(0));
        let ready = inline_worker_result(doc.take_inline_stylesheet_requests().remove(0));
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(ready).unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        assert_eq!(doc.stylesheet.counter_style_viewport, (400.0, 200.0));
        assert!(doc.stylesheet.keyframes.contains_key("pulse"));
        assert_author_matches_uncopied_rebuild(&doc);
        let mut frame = crate::frame::EngineFrame::new(doc, 400.0, 200.0);
        frame.update_frame();
        let probe = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(probe).unwrap().style.marker_content, "X ");
    }

    #[test]
    fn prepared_linked_rebuild_reuses_full_slot_snapshots_and_metadata() {
        let mut doc = crate::parse_html("<!doctype html><body>");
        doc.base_url = "https://copy-rebuild.test/".into();
        doc.document_stylesheets = vec![
            DocumentStylesheet::Linked { href: "first.css".into(), media: String::new() },
            DocumentStylesheet::Inline { css: ":root{--tone:green}@layer tail{.tail{color:green}}".into(), media: String::new() },
            DocumentStylesheet::Linked { href: "first.css".into(), media: "(min-width:500px)".into() },
        ];
        doc.preserve_stylesheet_document_order = true;
        doc.viewport_w = 800.0;
        doc.rebuild_author_stylesheet_from_document_order();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let send = |css: &str, replace: bool| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            let mut update = if replace {
                crate::types::PendingStylesheetResult::replace(0, "https://copy-rebuild.test/first.css".into(), sheet, String::new())
            } else {
                crate::types::PendingStylesheetResult::fragment(0, "https://copy-rebuild.test/first.css".into(), sheet, String::new())
            };
            update.prepare_owned_copies();
            for rule in &mut update.prepared.as_mut().unwrap().0.rules {
                rule.original_selector.reserve(4096);
            }
            tx.send(update).unwrap();
        };
        send("@layer prefix{.prefix{color:red}}@font-face{font-family:Prefix;src:local(Prefix)}@keyframes pulse{to{opacity:1}}", false);
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        assert_author_matches_uncopied_rebuild(&doc);
        send("@layer middle{.middle{color:blue}}:root{--tone:blue}", false);
        send("@layer next{.next{color:black}}", false);
        assert!(doc.poll_pending_stylesheets_budgeted(2, std::time::Duration::ZERO));
        assert_author_matches_uncopied_rebuild(&doc);
        assert!(doc.stylesheet.rules.iter().filter(|rule| rule.original_selector == ".next")
            .any(|rule| rule.original_selector.capacity() >= 4096));
        send("@layer discard{.discard{color:red}}", false);
        send("@layer replacement{.replacement{color:blue}}@font-face{font-family:Replacement;src:local(Replacement)}@keyframes pulse{to{opacity:.5}}", true);
        send("@layer post{.post{color:black}}", false);
        assert!(doc.poll_pending_stylesheets_budgeted(3, std::time::Duration::ZERO));
        assert_author_matches_uncopied_rebuild(&doc);
        assert!(!doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".discard" || rule.original_selector == ".prefix"));
        assert!(doc.stylesheet.rules.iter().filter(|rule| rule.original_selector == ".replacement")
            .any(|rule| rule.original_selector.capacity() >= 4096));
        doc.reevaluate_stylesheet_media(320.0, 200.0);
        assert_author_matches_uncopied_rebuild(&doc);
        doc.reevaluate_stylesheet_media(800.0, 200.0);
        assert_author_matches_uncopied_rebuild(&doc);
    }

    #[test]
    fn prepared_stylesheet_delivery_matches_legacy_order_and_replacement() {
        fn run(prepared: bool) -> Document {
            let mut doc = Document::new();
            doc.base_url = "https://handoff.test/".into();
            doc.viewport_w = 800.0;
            doc.viewport_h = 600.0;
            doc.preserve_stylesheet_document_order = true;
            doc.document_stylesheets = vec![
                DocumentStylesheet::Linked { href: "first.css".into(), media: "".into() },
                DocumentStylesheet::Inline { css: ".inline { color: green }".into(), media: "".into() },
                DocumentStylesheet::Linked { href: "last.css".into(), media: "".into() },
            ];
            doc.rebuild_author_stylesheet_from_document_order();
            let (sender, receiver) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(receiver);
            for (slot, selector, replace) in [
                (2, ".last", false),
                (0, ".imported", false),
                (0, ".parent", false),
                (0, ".replacement", true),
            ] {
                let url = format!("https://handoff.test/{}.css", if slot == 0 { "first" } else { "last" });
                let sheet = stylesheet_with_rule(selector);
                let mut update = if replace {
                    crate::types::PendingStylesheetResult::replace(slot, url, sheet, "".into())
                } else {
                    crate::types::PendingStylesheetResult::fragment(slot, url, sheet, "".into())
                };
                if prepared { update.prepare_owned_copies(); }
                sender.send(update).unwrap();
                assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            }
            doc
        }
        let legacy = run(false);
        let prepared = run(true);
        let selectors = |sheet: &crate::css::Stylesheet| sheet.rules.iter()
            .map(|rule| rule.original_selector.clone()).collect::<Vec<_>>();
        assert_eq!(selectors(&legacy.stylesheet), selectors(&prepared.stylesheet));
        assert_eq!(legacy.stylesheet.source_count, prepared.stylesheet.source_count);
        for slot in [0, 2] {
            assert_eq!(selectors(&legacy.loaded_stylesheet_slots[&slot]),
                selectors(&prepared.loaded_stylesheet_slots[&slot]));
            assert_eq!(legacy.loaded_stylesheet_slots[&slot].source_count,
                prepared.loaded_stylesheet_slots[&slot].source_count);
        }
        for (url, sheet) in &legacy.loaded_linked_stylesheets {
            assert_eq!(selectors(sheet), selectors(&prepared.loaded_linked_stylesheets[url]));
        }
        let rules = selectors(&prepared.stylesheet);
        let position = |selector| rules.iter().position(|rule| rule == selector).unwrap();
        assert!(position(".replacement") < position(".inline"));
        assert!(position(".inline") < position(".last"));
        assert!(!rules.iter().any(|rule| rule == ".imported" || rule == ".parent"));
    }

    #[test]
    #[ignore = "manual local HTML CSS handoff timing; set WEBCORE_CSS_HANDOFF_FIXTURE"]
    fn benchmark_prepared_css_gui_handoff() {
        let path = std::env::var("WEBCORE_CSS_HANDOFF_FIXTURE").expect("local HTML fixture path");
        let html = std::fs::read_to_string(path).unwrap();
        let sheet = crate::parse_html(&html).stylesheet;
        assert!(!sheet.rules.is_empty());
        for prepared in [false, true] {
            let mut preparation = std::time::Duration::ZERO;
            let mut merge = std::time::Duration::ZERO;
            for _ in 0..10 {
                let mut doc = Document::new();
                doc.base_url = "https://handoff.test/".into();
                doc.preserve_stylesheet_document_order = true;
                doc.document_stylesheets.push(DocumentStylesheet::Linked {
                    href: "fixture.css".into(), media: "".into(),
                });
                let (sender, receiver) = std::sync::mpsc::channel();
                doc.pending_stylesheets = Some(receiver);
                let mut update = crate::types::PendingStylesheetResult::fragment(
                    0, "https://handoff.test/fixture.css".into(), sheet.clone(), "".into(),
                );
                let started = std::time::Instant::now();
                if prepared { update.prepare_owned_copies(); }
                preparation += started.elapsed();
                sender.send(update).unwrap();
                let started = std::time::Instant::now();
                assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
                merge += started.elapsed();
                std::hint::black_box(doc);
            }
            eprintln!("prepared={prepared}, rules={}, ten preparations={preparation:?}, ten GUI merges/indexes={merge:?}", sheet.rules.len());
        }
    }

    #[test]
    fn document_order_excludes_nonmatching_linked_media() {
        let mut doc = Document::new();
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        doc.document_stylesheets = vec![
            DocumentStylesheet::Linked {
                href: "screen.css".into(),
                media: "screen".into(),
            },
            DocumentStylesheet::Linked {
                href: "print.css".into(),
                media: "print".into(),
            },
        ];
        doc.loaded_stylesheet_slots
            .insert(0, stylesheet_with_color(".screen-only", "red"));
        doc.loaded_stylesheet_slots
            .insert(1, stylesheet_with_color(".print-only", "blue"));
        doc.rebuild_author_stylesheet_from_document_order();
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|r| r.declarations.get("color").is_some_and(|v| v == "red"))
        );
        assert!(
            !doc.stylesheet
                .rules
                .iter()
                .any(|r| r.declarations.get("color").is_some_and(|v| v == "blue"))
        );
        assert!(doc.loaded_stylesheet_slots.contains_key(&1));
    }

    #[test]
    fn pending_stylesheet_poll_respects_the_document_order_budget() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Linked {
                href: "https://example.test/0.css".to_string(),
                media: String::new(),
            });
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..3 {
            tx.send(
                (
                    i,
                    format!("https://example.test/{i}.css"),
                    stylesheet_with_rule(&format!(".c{i}")),
                    String::new(),
                )
                    .into(),
            )
            .unwrap();
        }
        doc.pending_stylesheets = Some(rx);

        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::from_secs(1)));
        assert_eq!(doc.loaded_linked_stylesheets.len(), 1);
        assert!(
            doc.pending_stylesheets.is_some(),
            "remaining stylesheet fragments should stay queued for later frames"
        );

        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::from_secs(1)));
        assert_eq!(doc.loaded_linked_stylesheets.len(), 2);
    }

    #[test]
    fn inline_stylesheet_media_tracks_viewport_when_rebuilt() {
        let mut doc = Document::new();
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Inline {
                css: ".wide-only { color: red }".into(),
                media: "(min-width: 600px)".to_string(),
            });
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        doc.rebuild_author_stylesheet_from_document_order();
        let wide_rules = doc.stylesheet.rules.len();

        doc.viewport_w = 400.0;
        doc.rebuild_author_stylesheet_from_document_order();
        assert_eq!(doc.stylesheet.rules.len() + 1, wide_rules);
    }

    #[test]
    fn inline_stylesheet_parse_is_reused_and_invalidated_by_source_or_base() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/one/".into();
        doc.document_stylesheets.push(DocumentStylesheet::Inline {
            css: ".target { background-image: url(icon.svg) }".into(),
            media: String::new(),
        });
        doc.rebuild_author_stylesheet_from_document_order();
        let first = doc.inline_stylesheet_cache[&0].sheet.clone();
        doc.rebuild_author_stylesheet_from_document_order();
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &doc.inline_stylesheet_cache[&0].sheet
        ));

        doc.document_stylesheets[0] = DocumentStylesheet::Inline {
            css: ".updated { background-image: url(icon.svg) }".into(),
            media: String::new(),
        };
        doc.rebuild_author_stylesheet_from_document_order();
        let second = doc.inline_stylesheet_cache[&0].sheet.clone();
        assert!(!std::sync::Arc::ptr_eq(&first, &second));
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".updated")
        );
        assert!(
            !doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".target")
        );

        doc.base_url = "https://example.test/two/".into();
        doc.rebuild_author_stylesheet_from_document_order();
        assert!(!std::sync::Arc::ptr_eq(
            &second,
            &doc.inline_stylesheet_cache[&0].sheet
        ));
        assert!(doc.stylesheet.rules.iter().any(|rule| {
            rule.declarations
                .iter()
                .any(|(_, value)| value.contains("https://example.test/two/icon.svg"))
        }));
    }

    #[test]
    fn inline_stylesheet_parse_is_reused_across_documents() {
        let css: std::sync::Arc<str> = ".revisited { background-image: url(icon.svg) }".into();
        let make_doc = || {
            let mut doc = Document::new();
            doc.base_url = "https://example.test/revisited/".into();
            doc.document_stylesheets.push(DocumentStylesheet::Inline {
                css: css.clone(),
                media: String::new(),
            });
            doc.rebuild_author_stylesheet_from_document_order();
            doc
        };
        // The process-wide cache neither waits for nor fills a contended lock,
        // and concurrent tests contend it; a lost share retries the pair.
        let shared = (0..50).any(|_| {
            let (first, second) = (make_doc(), make_doc());
            std::sync::Arc::ptr_eq(
                &first.inline_stylesheet_cache[&0].sheet,
                &second.inline_stylesheet_cache[&0].sheet,
            )
        });
        assert!(shared, "two documents share one parse of the same inline sheet");
    }

    #[test]
    fn initial_load_reuses_parsed_inline_stylesheet_across_documents() {
        let html = "<style>.shared { color: red }</style><div class='shared'>hello</div>";
        // A contended process-wide cache loses the share; retry the pair.
        let load = || crate::load_html_with_base(html, "https://example.test/page", 800.0, 600.0);
        let second = (0..50).find_map(|_| {
            let (first, second) = (load(), load());
            std::sync::Arc::ptr_eq(
                &first.inline_stylesheet_cache[&0].sheet,
                &second.inline_stylesheet_cache[&0].sheet,
            ).then_some(second)
        }).expect("two loads share one parse of the same inline sheet");
        assert!(
            second
                .stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".shared")
        );
    }

    #[test]
    fn pending_stylesheet_poll_preserves_document_order_not_arrival_order() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://example.test/page/".to_string();
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Inline {
                css: ".target { color: rgb(10, 0, 0) }".into(),
                media: String::new(),
            });
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Linked {
                href: "https://example.test/slow.css".to_string(),
                media: String::new(),
            });
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Inline {
                css: ".target { color: rgb(20, 0, 0) }".into(),
                media: String::new(),
            });
        doc.document_stylesheets
            .push(crate::types::DocumentStylesheet::Linked {
                href: "https://example.test/fast.css".to_string(),
                media: String::new(),
            });

        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(
            (
                3,
                "https://example.test/fast.css".to_string(),
                stylesheet_with_color(".target", "rgb(40, 0, 0)"),
                String::new(),
            )
                .into(),
        )
        .unwrap();
        tx.send(
            (
                1,
                "https://example.test/slow.css".to_string(),
                stylesheet_with_color(".target", "rgb(30, 0, 0)"),
                String::new(),
            )
                .into(),
        )
        .unwrap();
        doc.pending_stylesheets = Some(rx);

        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::from_secs(1)));

        let target_rules: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .collect();
        assert_eq!(target_rules.len(), 4);
        let reds: Vec<_> = target_rules
            .iter()
            .map(|rule| {
                rule.declarations
                    .iter()
                    .find(|decl| decl.0 == "color")
                    .map(|decl| decl.1.as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        assert_eq!(
            reds,
            vec![
                "rgb(10, 0, 0)",
                "rgb(30, 0, 0)",
                "rgb(20, 0, 0)",
                "rgb(40, 0, 0)"
            ],
            "parallel stylesheet completion must fill source-order slots"
        );
    }

    #[test]
    fn plain_out_of_order_fragment_inserts_without_rebuilding_later_rules() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://example.test/".to_string();
        doc.document_stylesheets = vec![
            DocumentStylesheet::Inline {
                css: ".target { color: rgb(10, 0, 0) }".into(),
                media: String::new(),
            },
            DocumentStylesheet::Linked {
                href: "slow.css".to_string(),
                media: String::new(),
            },
            DocumentStylesheet::Inline {
                css: ".target { color: rgb(20, 0, 0) }".into(),
                media: String::new(),
            },
            DocumentStylesheet::Linked {
                href: "fast.css".to_string(),
                media: String::new(),
            },
        ];
        doc.rebuild_author_stylesheet_from_document_order();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(PendingStylesheetResult::fragment(
            3,
            "https://example.test/fast.css".to_string(),
            stylesheet_with_color(".target", "rgb(40, 0, 0)"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let later_rule = doc
            .stylesheet
            .rules
            .iter()
            .rfind(|rule| rule.original_selector == ".target")
            .unwrap();
        let later_selector_ptr = later_rule.original_selector.as_ptr();

        let slow = stylesheet_with_color(".target", "rgb(30, 0, 0)");
        assert!(
            doc.plain_fragment_insert_index(1, "https://example.test/slow.css", &slow)
                .is_some()
        );
        tx.send(PendingStylesheetResult::fragment(
            1,
            "https://example.test/slow.css".to_string(),
            slow,
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let target_rules: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .collect();
        let colors: Vec<_> = target_rules
            .iter()
            .map(|rule| rule.declarations.get("color").unwrap().as_str())
            .collect();
        assert_eq!(
            colors,
            [
                "rgb(10, 0, 0)",
                "rgb(30, 0, 0)",
                "rgb(20, 0, 0)",
                "rgb(40, 0, 0)",
            ]
        );
        assert_eq!(
            target_rules[3].original_selector.as_ptr(),
            later_selector_ptr
        );

        tx.send(PendingStylesheetResult::fragment(
            1,
            "https://example.test/slow.css".to_string(),
            stylesheet_with_color(".target", "rgb(35, 0, 0)"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let target_rules: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .collect();
        let colors: Vec<_> = target_rules
            .iter()
            .map(|rule| rule.declarations.get("color").unwrap().as_str())
            .collect();
        assert_eq!(
            colors,
            [
                "rgb(10, 0, 0)",
                "rgb(30, 0, 0)",
                "rgb(35, 0, 0)",
                "rgb(20, 0, 0)",
                "rgb(40, 0, 0)",
            ]
        );
        assert_eq!(
            target_rules[4].original_selector.as_ptr(),
            later_selector_ptr
        );
        let mut candidates = Vec::new();
        doc.stylesheet
            .candidate_rules("div", None, ["target"], &mut candidates);
        let indexed_colors: Vec<_> = candidates
            .iter()
            .filter_map(|&i| {
                let rule = &doc.stylesheet.rules[i];
                (rule.original_selector == ".target")
                    .then(|| rule.declarations.get("color"))
                    .flatten()
            })
            .map(String::as_str)
            .collect();
        assert_eq!(indexed_colors, colors);

        tx.send(PendingStylesheetResult::replace(
            1,
            "https://example.test/slow.css".to_string(),
            stylesheet_with_color(".target", "rgb(31, 0, 0)"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let replacement_colors: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .map(|rule| rule.declarations.get("color").unwrap().as_str())
            .collect();
        assert_eq!(
            replacement_colors,
            [
                "rgb(10, 0, 0)",
                "rgb(31, 0, 0)",
                "rgb(20, 0, 0)",
                "rgb(40, 0, 0)",
            ]
        );
    }

    #[test]
    fn plain_fragment_fast_path_rejects_cascade_metadata() {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("@layer theme { .item { color: red } }");
        assert!(!sheet.is_plain_rules_fragment());

        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("@font-face { font-family: Demo; src: url(demo.woff2) }");
        assert!(!sheet.is_plain_rules_fragment());
    }

    #[test]
    fn pending_stylesheet_poll_preserves_repeated_href_slots() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://example.test/".to_string();
        for _ in 0..2 {
            doc.document_stylesheets
                .push(crate::types::DocumentStylesheet::Linked {
                    href: "https://example.test/app.css".to_string(),
                    media: String::new(),
                });
        }

        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(
            (
                1,
                "https://example.test/app.css".to_string(),
                stylesheet_with_color(".target", "rgb(20, 0, 0)"),
                String::new(),
            )
                .into(),
        )
        .unwrap();
        tx.send(
            (
                0,
                "https://example.test/app.css".to_string(),
                stylesheet_with_color(".target", "rgb(10, 0, 0)"),
                String::new(),
            )
                .into(),
        )
        .unwrap();
        doc.pending_stylesheets = Some(rx);

        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::from_secs(1)));
        let reds: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .filter_map(|rule| {
                rule.declarations
                    .iter()
                    .find(|decl| decl.0 == "color")
                    .map(|decl| decl.1.as_str())
            })
            .collect();
        assert_eq!(reds, vec!["rgb(10, 0, 0)", "rgb(20, 0, 0)"]);
    }

    #[test]
    fn linked_replace_identical_source_preserves_pending_frame_epoch_and_completion() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut frame = crate::EngineFrame::new(linked_replace_fixture(), 640.0, 240.0);
        frame.engine.font_system = Some(&mut renderer.font_system);
        frame.set_initial_cascade_preparation_enabled(true);
        // The aggregate is canonical and clean; the frame still owes its
        // initial body cascade/geometry and therefore starts a private job.
        frame.doc.style_dirty = false;
        let launch_before = std::time::Instant::now();
        frame.update_frame_detailed();
        let launch_after = std::time::Instant::now();
        assert!(frame.initial_cascade_preparation_pending());
        assert!(frame.initial_cascade_snapshot_started().is_none(),
            "valid pending work must not expose a replacement batching timestamp");
        let rules = frame.doc.stylesheet.rules.as_ptr();
        let sheet = frame.doc.loaded_stylesheet_slots[&0].clone();
        let (tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        let mut update = PendingStylesheetResult::replace(0,
            "https://identical-replace.test/first.css".into(), sheet, String::new());
        update.prepare_owned_copies();
        tx.send(update).unwrap();
        drop(tx);
        RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.set([0; 2]));
        assert!(!frame.poll_streamed_stylesheets());
        assert_eq!(RESIZE_AUTHOR_AGGREGATE_WORK.with(|work| work.get()), [0; 2]);
        assert_eq!(frame.doc.stylesheet.rules.as_ptr(), rules);
        assert!(frame.doc.pending_stylesheets.is_none(), "terminal disconnection still drains");
        assert!(frame.initial_cascade_preparation_pending());
        assert!(frame.initial_cascade_snapshot_started().is_none(),
            "equal replacement must leave the original job valid, not retired");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while frame.initial_cascade_preparation_pending() || frame.geometry_preparation_pending() {
            assert!(std::time::Instant::now() < deadline, "original worker must commit");
            frame.update_frame_detailed();
            std::thread::yield_now();
        }
        let committed_snapshot_started = frame.initial_cascade_snapshot_started().unwrap();
        assert!(committed_snapshot_started >= launch_before
            && committed_snapshot_started <= launch_after,
            "committed snapshot must be the original launch, not an epoch restart");
        assert!(frame.doc.layout_generation > 0);
    }

    fn linked_replace_fixture() -> Document {
        let mut doc = crate::parse_html("<!doctype html><html><body><div class=probe>Neutral text</div><div class=tail>Tail</div></body></html>");
        doc.base_url = "https://identical-replace.test/".into();
        doc.viewport_w = 640.0;
        doc.viewport_h = 240.0;
        doc.preserve_stylesheet_document_order = true;
        doc.document_stylesheets = vec![
            DocumentStylesheet::Linked { href: "first.css".into(), media: String::new() },
            DocumentStylesheet::Linked { href: "last.css".into(), media: String::new() },
        ];
        for (slot, href, css) in [
            (0, "first.css", "body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}.probe{width:120px;height:30px;color:blue;background:#def}.tail{width:60px;height:20px;background:#abc}"),
            (1, "last.css", ".probe{padding-left:3px}.tail{color:green}"),
        ] {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            doc.loaded_stylesheet_slots.insert(slot, sheet.clone());
            doc.loaded_linked_stylesheets.insert(format!("{}{}", doc.base_url, href), sheet);
        }
        doc.rebuild_author_stylesheet_from_document_order();
        doc.stylesheet.set_media_environment(640.0, 240.0, doc.device_pixel_ratio);
        doc.stylesheet.resolve_variables_for_viewport(640.0, 240.0);
        doc.style_dirty = false;
        doc
    }

    fn assert_linked_replace_pixels(actual: &Document, expected: &Document, scale: f32) {
        let render = |source: &Document| {
            let mut doc = source.clone();
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 240.0;
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            let mut records = Vec::new();
            Document::walk_all(&doc.root, &mut |node| records.push((node.node_id,
                node.tag.clone(), node.style.clone(), node.children.len(),
                node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect,
                node.layout.margin_rect, node.layout.baseline)));
            let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            (records, pixels.data().to_vec())
        };
        let actual = render(actual);
        let expected = render(expected);
        assert_eq!(actual.0, expected.0, "exact cold styles/topology/geometry DPR={scale}");
        if let Some(index) = actual.1.iter().zip(&expected.1).position(|(a, b)| a != b) {
            let pixel = index / 4;
            let offset = pixel * 4;
            panic!("DPR={scale} pixel ({},{}): {:?} != {:?}",
                pixel % (640.0 * scale) as usize, pixel / (640.0 * scale) as usize,
                &actual.1[offset..offset + 4], &expected.1[offset..offset + 4]);
        }
        assert_eq!(actual.1.len(), expected.1.len());
    }

    mod linked_replacement_topology_tests {
        use super::*;

        fn measured<R>(original: bool, run: impl FnOnce() -> R) -> (R, [usize; 2]) {
            struct Restore(bool, Option<[usize; 2]>);
            impl Drop for Restore {
                fn drop(&mut self) {
                    LINKED_REPLACEMENT_ORIGINAL_TOPOLOGY.set(self.0);
                    LINKED_REPLACEMENT_TOPOLOGY_WORK.set(self.1);
                }
            }
            let _restore = Restore(LINKED_REPLACEMENT_ORIGINAL_TOPOLOGY.replace(original),
                LINKED_REPLACEMENT_TOPOLOGY_WORK.replace(Some([0; 2])));
            let result = run();
            (result, LINKED_REPLACEMENT_TOPOLOGY_WORK.get().unwrap())
        }

        fn fixture() -> Document {
            let mut doc = linked_replace_fixture();
            for slot in 2..4 {
                let href = format!("distinct-{slot}.css");
                let sheet = stylesheet_with_rule(&format!(".distinct-{slot}"));
                doc.document_stylesheets.push(DocumentStylesheet::Linked {
                    href: href.clone(), media: String::new(),
                });
                doc.loaded_stylesheet_slots.insert(slot, sheet.clone());
                doc.loaded_linked_stylesheets.insert(format!("{}{href}", doc.base_url), sheet);
            }
            doc.rebuild_author_stylesheet_from_document_order();
            doc.stylesheet.set_media_environment(doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio);
            doc.stylesheet.resolve_variables_for_viewport(doc.viewport_w, doc.viewport_h);
            doc.style_dirty = false;
            assert_eq!(doc.loaded_linked_stylesheets.len(), 4, "four distinct qualifying sources, not repeated fragments");
            doc
        }

        fn nodes(doc: &Document) -> usize {
            let mut count = 0;
            Document::walk_all(&doc.root, &mut |_| count += 1);
            count
        }

        fn poll(doc: &mut Document, original: bool, changed_slot: Option<usize>)
            -> ((bool, Option<std::ops::Range<usize>>, Option<std::ops::Range<usize>>, bool), [usize; 2])
        {
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(rx);
            for (slot, entry) in doc.document_stylesheets.iter().enumerate() {
                let DocumentStylesheet::Linked { href, media } = entry else { unreachable!() };
                let mut sheet = doc.loaded_stylesheet_slots[&slot].clone();
                if changed_slot == Some(slot) {
                    sheet.rules[0].declarations.insert("color".into(), "purple".into());
                }
                let mut update = PendingStylesheetResult::replace(slot,
                    crate::html::resolve_url(href, &doc.base_url), sheet, media.clone());
                update.prepare_owned_copies();
                tx.send(update).unwrap();
            }
            drop(tx);
            measured(original, || {
                let (mut appended, mut added, mut drained) = (None, None, false);
                let changed = doc.poll_pending_stylesheets_with_status(8, std::time::Duration::ZERO,
                    &mut appended, &mut added, &mut drained);
                (changed, appended, added, drained)
            })
        }

        fn assert_equivalent(actual: &Document, expected: &Document) {
            assert_eq!(actual.loaded_stylesheet_slots.len(), expected.loaded_stylesheet_slots.len());
            assert_eq!(actual.loaded_linked_stylesheets.len(), expected.loaded_linked_stylesheets.len());
            assert!(crate::css::cascade_preparation::same_sheet_source(&actual.stylesheet, &expected.stylesheet));
            assert_eq!(actual.stylesheet.source_count, expected.stylesheet.source_count);
            assert_eq!(actual.stylesheet.variables, expected.stylesheet.variables);
            assert_eq!(actual.style_dirty, expected.style_dirty);
            assert_eq!(actual.pending_stylesheets.is_some(), expected.pending_stylesheets.is_some());
            for (slot, sheet) in &actual.loaded_stylesheet_slots {
                let expected = &expected.loaded_stylesheet_slots[slot];
                assert_eq!(sheet.source_count, expected.source_count);
                assert!(crate::css::cascade_preparation::same_sheet_source(sheet, expected));
            }
            for (url, sheet) in &actual.loaded_linked_stylesheets {
                let expected = &expected.loaded_linked_stylesheets[url];
                assert_eq!(sheet.source_count, expected.source_count);
                assert!(crate::css::cascade_preparation::same_sheet_source(sheet, expected));
            }
            let shadows = |doc: &Document| {
                let mut sheets = Vec::new();
                Document::walk_all(&doc.root, &mut |node| {
                    if let Some(shadow) = &node.shadow_root {
                        sheets.push((node.node_id, shadow.stylesheet.clone()));
                    }
                });
                sheets
            };
            let actual_shadows = shadows(actual);
            let expected_shadows = shadows(expected);
            assert_eq!(actual_shadows.len(), expected_shadows.len());
            for ((id, sheet), (expected_id, expected_sheet)) in actual_shadows.iter().zip(&expected_shadows) {
                assert_eq!(id, expected_id);
                assert_eq!(sheet.source_count, expected_sheet.source_count);
                assert!(crate::css::cascade_preparation::same_sheet_source(sheet, expected_sheet));
            }
            assert_author_matches_uncopied_rebuild(actual);
        }

        #[test]
        fn distinct_replacements_share_one_lazy_walk_and_preserve_output() {
            let mut actual = fixture();
            let mut expected = actual.clone();
            let count = nodes(&actual);
            let rules = actual.stylesheet.rules.as_ptr();
            let (status, work) = poll(&mut actual, false, None);
            let (old_status, old_work) = poll(&mut expected, true, None);
            assert_eq!(status, (false, None, None, true));
            assert_eq!(status, old_status);
            assert_eq!(work, [1, count]);
            assert_eq!(old_work, [4, 4 * count]);
            assert_eq!(actual.stylesheet.rules.as_ptr(), rules);
            assert_equivalent(&actual, &expected);
            for scale in [1.0, 2.0] { assert_linked_replace_pixels(&actual, &expected, scale); }
        }

        #[test]
        fn shadow_and_projection_reject_noop_and_topology_is_rechecked_next_poll() {
            for projection in [false, true] {
                let mut actual = fixture();
                assert!(!poll(&mut actual, false, None).0.0);
                if projection {
                    actual.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
                } else {
                    actual.root.attach_shadow(crate::types::ShadowMode::Open,
                        "<link rel=stylesheet href='https://identical-replace.test/first.css'><span>Shadow</span>");
                }
                let mut expected = actual.clone();
                let count = nodes(&actual);
                let (status, work) = poll(&mut actual, false, None);
                let (old_status, old_work) = poll(&mut expected, true, None);
                assert!(status.0, "topology added after a previous poll must reject the noop");
                assert_eq!(status, old_status);
                assert_eq!(work, [1, count]);
                assert_eq!(old_work, [4, 4 * count]);
                assert_equivalent(&actual, &expected);
            }
        }

        #[test]
        fn mixed_changed_sources_keep_live_authentication_and_batch_results() {
            for changed_slot in [0, 1, 3] {
                let mut actual = fixture();
                let mut expected = actual.clone();
                let count = nodes(&actual);
                let (status, work) = poll(&mut actual, false, Some(changed_slot));
                let (old_status, old_work) = poll(&mut expected, true, Some(changed_slot));
                assert!(status.0);
                assert_eq!(status, old_status);
                assert_eq!(work, [1, count]);
                assert_eq!(old_work, [3, 3 * count]);
                assert_equivalent(&actual, &expected);
                for scale in [1.0, 2.0] { assert_linked_replace_pixels(&actual, &expected, scale); }
            }
        }

        #[test]
        fn early_source_and_media_rejections_do_not_construct_topology_fact() {
            let mut doc = fixture();
            let sheet = doc.loaded_stylesheet_slots[&0].clone();
            let (_, work) = measured(false, || {
                let mut topology = None;
                assert!(!doc.identical_linked_replacement(0, "https://wrong.test/", "", &sheet, &mut topology));
                assert!(!doc.identical_linked_replacement(0, "https://identical-replace.test/first.css",
                    "(min-width:1px)", &sheet, &mut topology));
                let mut changed = sheet.clone();
                changed.source_count += 1;
                assert!(!doc.identical_linked_replacement(0, "https://identical-replace.test/first.css",
                    "", &changed, &mut topology));
                assert!(topology.is_none());
                doc.style_dirty = true;
                assert!(!doc.identical_linked_replacement(0, "https://identical-replace.test/first.css",
                    "", &sheet, &mut topology));
                assert!(topology.is_none());
            });
            assert_eq!(work, [0; 2]);
            doc.style_dirty = false;
            let (_, work) = measured(false, || {
                let mut topology = None;
                let url = "https://identical-replace.test/first.css";
                assert!(doc.identical_linked_replacement(0, url, "", &sheet, &mut topology));
                assert_eq!(topology, Some(false));
                assert!(!doc.identical_linked_replacement(0, url, "print", &sheet, &mut topology));
                let mut changed = sheet.clone();
                changed.source_count += 1;
                assert!(!doc.identical_linked_replacement(0, url, "", &changed, &mut topology));
                doc.style_dirty = true;
                assert!(!doc.identical_linked_replacement(0, url, "", &sheet, &mut topology));
            });
            assert_eq!(work, [1, nodes(&doc)], "a cached topology fact cannot bypass later live checks");
        }
    }

    #[test]
    fn linked_replace_identical_source_exact_canonical_parity_and_changed_fallbacks() {
        for case in 0..14 {
            let mut actual = linked_replace_fixture();
            let mut sheet = actual.loaded_stylesheet_slots[&0].clone();
            let mut url = "https://identical-replace.test/first.css".to_string();
            let mut media = String::new();
            match case {
                1 => sheet.rules[1].declarations.insert("color".into(), "red".into()),
                2 => sheet.rules.swap(1, 2),
                3 => sheet.parse_and_add_author(":root{--new-color:red}"),
                4 => sheet.parse_and_add_author("@font-face{font-family:NewFace;src:local(NewFace)}"),
                5 => { actual.root.attach_shadow(crate::types::ShadowMode::Open,
                    "<link rel=stylesheet href='https://identical-replace.test/first.css'><div class=probe>Shadow</div>"); },
                6 => actual.style_dirty = true,
                7 => { actual.document_stylesheets.swap(0, 1); actual.style_dirty = true; },
                8 => url = "https://identical-replace.test/other.css".into(),
                9 => media = "(min-width:1px)".into(),
                10 => actual.document_stylesheets.push(DocumentStylesheet::Linked {
                    href: "first.css".into(), media: "(min-width:99999px)".into() }),
                11 => actual.stylesheet.set_media_environment(640.0, 241.0, 1.0),
                13 => sheet.source_count = sheet.source_count.saturating_add(1),
                _ => {}
            }
            let mut expected = actual.clone();
            // Dirty provenance forces the original canonical replacement path.
            expected.style_dirty = true;
            let mut actual_changed = false;
            let mut expected_changed = false;
            for (doc, changed) in [(&mut actual, &mut actual_changed), (&mut expected, &mut expected_changed)] {
                let (tx, rx) = std::sync::mpsc::channel();
                doc.pending_stylesheets = Some(rx);
                let update = if case == 12 {
                    PendingStylesheetResult::fragment(0, url.clone(), sheet.clone(), media.clone())
                } else {
                    PendingStylesheetResult::replace(0, url.clone(), sheet.clone(), media.clone())
                };
                tx.send(update).unwrap();
                drop(tx);
                *changed = doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO);
                assert!(doc.pending_stylesheets.is_none());
            }
            assert_eq!(actual_changed, case != 0, "case={case}");
            assert!(expected_changed, "canonical replacement case={case}");
            assert!(crate::css::cascade_preparation::same_sheet_source(&actual.stylesheet, &expected.stylesheet), "case={case}");
            assert_eq!(actual.loaded_stylesheet_slots[&0].source_count, expected.loaded_stylesheet_slots[&0].source_count);
            for scale in [1.0, 2.0] { assert_linked_replace_pixels(&actual, &expected, scale); }
        }
    }

    #[test]
    fn linked_replace_changed_sources_retire_pending_frame_worker() {
        for case in 0..4 {
            let mut frame = crate::EngineFrame::new(linked_replace_fixture(), 640.0, 240.0);
            frame.set_initial_cascade_preparation_enabled(true);
            frame.doc.style_dirty = false;
            let launch_before = std::time::Instant::now();
            frame.update_frame_detailed();
            let launch_after = std::time::Instant::now();
            assert!(frame.initial_cascade_preparation_pending());
            assert!(frame.initial_cascade_snapshot_started().is_none());
            let mut sheet = frame.doc.loaded_stylesheet_slots[&0].clone();
            match case {
                0 => sheet.rules[1].declarations.insert("color".into(), "red".into()),
                1 => sheet.rules.swap(1, 2),
                2 => sheet.parse_and_add_author(":root{--new-color:red}"),
                _ => sheet.parse_and_add_author("@font-face{font-family:NewFace;src:local(NewFace)}"),
            }
            let (tx, rx) = std::sync::mpsc::channel();
            frame.doc.pending_stylesheets = Some(rx);
            tx.send(PendingStylesheetResult::replace(0,
                "https://identical-replace.test/first.css".into(), sheet, String::new())).unwrap();
            drop(tx);
            assert!(frame.poll_streamed_stylesheets(), "case={case}");
            let retired_snapshot_started = frame.initial_cascade_snapshot_started().unwrap();
            assert!(retired_snapshot_started >= launch_before
                && retired_snapshot_started <= launch_after,
                "changed source must retire the original job, case={case}");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            frame.update_frame_detailed();
            // Leave no actively executing fixture job behind.
            while frame.initial_cascade_preparation_pending() || frame.geometry_preparation_pending() {
                assert!(std::time::Instant::now() < deadline, "replacement commit case={case}");
                frame.update_frame_detailed();
                std::thread::yield_now();
            }
            assert!(frame.initial_cascade_snapshot_started().unwrap() > launch_after,
                "changed source must commit a replacement launch, case={case}");
        }
    }

    #[test]
    fn empty_stylesheet_completion_does_not_restyle_but_imported_rules_do() {
        for ordered in [false, true] {
            let mut doc = Document::new();
            doc.preserve_stylesheet_document_order = ordered;
            doc.base_url = "https://example.test/".into();
            doc.document_stylesheets.push(DocumentStylesheet::Linked {
                href: "app.css".into(),
                media: String::new(),
            });
            let url = "https://example.test/app.css".to_string();
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_stylesheets = Some(rx);
            doc.style_dirty = false;
            let initial_rules = doc.stylesheet.rules.len();

            // Completion of an empty sheet must consume budget, not swallow
            // the following imported rules into the same one-item poll.
            tx.send(PendingStylesheetResult::fragment(
                0,
                url.clone(),
                crate::css::Stylesheet::default(),
                String::new(),
            ))
            .unwrap();
            tx.send(PendingStylesheetResult::fragment(
                0,
                url.clone(),
                stylesheet_with_rule(".imported"),
                String::new(),
            ))
            .unwrap();
            assert!(!doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(!doc.style_dirty);
            assert_eq!(doc.stylesheet.rules.len(), initial_rules);
            assert!(doc.loaded_stylesheet_slots.contains_key(&0));
            assert!(doc.pending_stylesheets.is_some());
            if ordered {
                assert!(doc.loaded_linked_stylesheets.contains_key(&url));
            } else {
                assert!(doc.pending_stylesheet_base.is_none());
            }

            assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(doc.style_dirty);
            assert!(doc.stylesheet.rules.iter().any(|r| r.original_selector == ".imported"));
            doc.style_dirty = false;
            let rules_after_import = doc.stylesheet.rules.len();
            tx.send(PendingStylesheetResult::fragment(
                0,
                url.clone(),
                crate::css::Stylesheet::default(),
                String::new(),
            ))
            .unwrap();
            assert!(!doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(!doc.style_dirty);
            assert_eq!(doc.stylesheet.rules.len(), rules_after_import);
            assert!(
                doc.loaded_stylesheet_slots[&0].rules.iter()
                    .any(|r| r.original_selector == ".imported")
            );

            // A completion must not clear dirtiness from another source.
            doc.style_dirty = true;
            tx.send(PendingStylesheetResult::fragment(
                0,
                url.clone(),
                crate::css::Stylesheet::default(),
                String::new(),
            ))
            .unwrap();
            assert!(!doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(doc.style_dirty);
            doc.style_dirty = false;

            tx.send(PendingStylesheetResult::fragment(
                0,
                url.clone(),
                stylesheet_with_rule(".parent"),
                String::new(),
            ))
            .unwrap();
            assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(doc.style_dirty);
            assert!(doc.stylesheet.rules.iter().any(|r| r.original_selector == ".parent"));
            doc.style_dirty = false;

            tx.send(PendingStylesheetResult::replace(
                0,
                url,
                crate::css::Stylesheet::default(),
                String::new(),
            ))
            .unwrap();
            assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(doc.style_dirty);
            assert!(
                !doc.stylesheet.rules.iter()
                    .any(|r| matches!(r.original_selector.as_str(), ".imported" | ".parent"))
            );
            doc.style_dirty = false;
            drop(tx);
            assert!(!doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
            assert!(!doc.style_dirty);
            assert!(doc.pending_stylesheets.is_none());
        }
    }

    #[test]
    fn stylesheet_metadata_fragments_still_restyle() {
        for ordered in [false, true] {
            for css in [
                "/* parsed source-only update */",
                "@layer imported;",
                "@media (min-width: 99999px) { @layer imported; }",
                "@font-face { font-family: Imported; src: url(imported.woff2); }",
                "@media (min-width: 99999px) { @keyframes imported { to { opacity: 0; } } }",
                "@page { margin: 12px; }",
                "@counter-style imported { system: cyclic; symbols: x; }",
                ":root { --imported: red; }",
            ] {
                let mut doc = Document::new();
                doc.preserve_stylesheet_document_order = ordered;
                doc.base_url = "https://example.test/".into();
                doc.document_stylesheets.push(DocumentStylesheet::Linked {
                    href: "app.css".into(),
                    media: String::new(),
                });
                let mut sheet = crate::css::Stylesheet::default();
                sheet.parse_and_add_author(css);
                let source_count = sheet.source_count;
                assert!(
                    sheet.source_count > 0
                        || !sheet.rules.is_empty()
                        || !sheet.is_plain_rules_fragment(),
                    "{css}"
                );
                let (tx, rx) = std::sync::mpsc::channel();
                doc.pending_stylesheets = Some(rx);
                doc.style_dirty = false;
                tx.send(PendingStylesheetResult::fragment(
                    0,
                    "https://example.test/app.css".into(),
                    sheet,
                    String::new(),
                ))
                .unwrap();
                assert!(
                    doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO),
                    "{css}"
                );
                assert!(doc.style_dirty, "{css}");
                assert_eq!(doc.loaded_stylesheet_slots[&0].source_count, source_count);
                assert!(doc.stylesheet.source_count >= source_count);
            }
        }
    }

    #[test]
    fn pending_stylesheet_replacement_discards_partial_rules() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://example.test/".into();
        doc.document_stylesheets.push(DocumentStylesheet::Linked {
            href: "app.css".into(),
            media: String::new(),
        });
        let url = "https://example.test/app.css".to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0,
            url.clone(),
            stylesheet_with_color(".target", "red"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        tx.send(crate::types::PendingStylesheetResult::replace(
            0,
            url,
            stylesheet_with_color(".target", "blue"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        let colors: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["blue"]);
    }

    #[test]
    fn unordered_pending_stylesheet_replacement_discards_partial_rules() {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_stylesheet();
        let url = "https://example.test/app.css".to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0,
            url.clone(),
            stylesheet_with_color(".target", "red"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        tx.send(crate::types::PendingStylesheetResult::replace(
            0,
            url,
            stylesheet_with_color(".target", "blue"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        let colors: Vec<_> = doc
            .stylesheet
            .rules
            .iter()
            .filter(|rule| rule.original_selector == ".target")
            .filter_map(|rule| rule.declarations.get("color"))
            .map(String::as_str)
            .collect();
        assert_eq!(colors, ["blue"]);
    }

    #[test]
    fn tail_stylesheet_fragments_keep_existing_rule_storage() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = true;
        doc.stylesheet = crate::css::ua_stylesheet();
        doc.base_url = "https://example.test/".into();
        doc.document_stylesheets.push(DocumentStylesheet::Linked {
            href: "tail.css".into(),
            media: String::new(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let url = "https://example.test/tail.css".to_string();
        tx.send(
            (
                0,
                url.clone(),
                stylesheet_with_rule(".first"),
                String::new(),
            )
                .into(),
        )
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        let first = doc
            .stylesheet
            .rules
            .iter()
            .find(|rule| rule.original_selector == ".first")
            .unwrap();
        let first_selector_storage = first.original_selector.as_ptr();

        tx.send((0, url, stylesheet_with_rule(".second"), String::new()).into())
            .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        let first = doc
            .stylesheet
            .rules
            .iter()
            .find(|rule| rule.original_selector == ".first")
            .unwrap();
        assert_eq!(first.original_selector.as_ptr(), first_selector_storage);
        assert!(
            doc.stylesheet
                .rules
                .iter()
                .any(|rule| rule.original_selector == ".second")
        );
    }

    #[test]
    fn streamed_root_variables_keep_importance_across_unrelated_fragments() {
        let mut doc = Document::new();
        doc.stylesheet = crate::css::ua_stylesheet();
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        let send = |css: &str| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            tx.send((0, String::new(), sheet, String::new()).into())
                .unwrap();
        };

        send(":root { --brand: red !important }");
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        assert_eq!(
            doc.stylesheet.variables.get("--brand").map(String::as_str),
            Some("red")
        );

        send(".unrelated { color: blue }");
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        assert_eq!(
            doc.stylesheet.variables.get("--brand").map(String::as_str),
            Some("red")
        );

        send("html { --brand: green; --accent: blue }");
        assert!(doc.poll_pending_stylesheets_budgeted(8, std::time::Duration::ZERO));
        assert_eq!(
            doc.stylesheet.variables.get("--brand").map(String::as_str),
            Some("red")
        );
        assert_eq!(
            doc.stylesheet.variables.get("--accent").map(String::as_str),
            Some("blue")
        );
    }

    #[test]
    fn stylesheet_tail_append_rejects_later_inline_css_and_repeated_href() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        doc.document_stylesheets = vec![
            DocumentStylesheet::Linked {
                href: "app.css".into(),
                media: String::new(),
            },
            DocumentStylesheet::Inline {
                css: "p { color: blue }".into(),
                media: String::new(),
            },
        ];
        assert!(!doc.can_append_linked_stylesheet_fragment(0, "https://example.test/app.css"));
        doc.document_stylesheets.pop();
        assert!(doc.can_append_linked_stylesheet_fragment(0, "https://example.test/app.css"));
        doc.document_stylesheets.push(DocumentStylesheet::Linked {
            href: "app.css".into(),
            media: String::new(),
        });
        assert!(!doc.can_append_linked_stylesheet_fragment(0, "https://example.test/app.css"));
    }

    #[test]
    fn pending_stylesheet_poll_appends_live_fragments_without_rebuild_storage() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = false;
        doc.stylesheet = crate::css::ua_stylesheet();
        let ua_rules = doc.stylesheet.rules.len();
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..2 {
            tx.send(
                (
                    i,
                    format!("https://example.test/{i}.css"),
                    stylesheet_with_rule(&format!(".live{i}")),
                    String::new(),
                )
                    .into(),
            )
            .unwrap();
        }
        doc.pending_stylesheets = Some(rx);

        assert!(doc.poll_pending_stylesheets_budgeted(2, std::time::Duration::from_secs(1)));
        assert!(
            doc.stylesheet.rules.len() >= ua_rules + 2,
            "live fragments should append directly to active stylesheet"
        );
        assert!(
            doc.loaded_linked_stylesheets.is_empty(),
            "live mode should not fill rebuild storage for every CSS fragment"
        );
    }

    #[test]
    fn pending_stylesheet_live_poll_handles_large_fragment_batches_in_place() {
        let mut doc = Document::new();
        doc.preserve_stylesheet_document_order = false;
        doc.stylesheet = crate::css::ua_stylesheet();
        let ua_rules = doc.stylesheet.rules.len();
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..512 {
            tx.send(
                (
                    i,
                    "https://example.test/app.css".to_string(),
                    stylesheet_with_rule(&format!(".item{i}")),
                    String::new(),
                )
                    .into(),
            )
            .unwrap();
        }
        doc.pending_stylesheets = Some(rx);

        assert!(doc.poll_pending_stylesheets_budgeted(512, std::time::Duration::from_secs(1)));
        assert!(
            doc.stylesheet.rules.len() >= ua_rules + 512,
            "all live fragments should append directly to the active stylesheet"
        );
        assert!(doc.loaded_linked_stylesheets.is_empty());
    }

    #[test]
    fn unrelated_link_update_does_not_rebuild_shadow_stylesheet() {
        fn shadow_sheet(doc: &mut Document, host_id: u32) -> &mut crate::css::Stylesheet {
            &mut crate::dom::find_box_mut(&mut doc.root, host_id)
                .expect("host box")
                .shadow_root
                .as_mut()
                .expect("shadow root")
                .stylesheet
        }

        let mut doc = crate::html::parse_html(
            "<x-host id='host'><template shadowrootmode='open'>\
             <link rel='stylesheet' href='shadow.css'><span class='inside'>x</span>\
             </template></x-host>",
        );
        doc.base_url = "https://example.test/page/".to_string();
        doc.preserve_stylesheet_document_order = true;
        doc.document_stylesheets.push(DocumentStylesheet::Linked {
            href: "other.css".to_string(),
            media: String::new(),
        });
        let host_id = doc.get_element_by_id("host").expect("shadow host");
        shadow_sheet(&mut doc, host_id).parse_and_add_author(".sentinel { color: red }");

        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_stylesheets = Some(rx);
        tx.send(PendingStylesheetResult::fragment(
            0,
            "https://example.test/page/other.css".to_string(),
            stylesheet_with_rule(".other"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        assert!(
            shadow_sheet(&mut doc, host_id)
                .rules
                .iter()
                .any(|r| r.original_selector == ".sentinel")
        );

        tx.send(PendingStylesheetResult::fragment(
            1,
            "https://example.test/page/shadow.css".to_string(),
            stylesheet_with_rule(".inside"),
            String::new(),
        ))
        .unwrap();
        assert!(doc.poll_pending_stylesheets_budgeted(1, std::time::Duration::ZERO));
        let rules = &shadow_sheet(&mut doc, host_id).rules;
        assert!(rules.iter().any(|r| r.original_selector == ".inside"));
        assert!(!rules.iter().any(|r| r.original_selector == ".sentinel"));
    }

    #[test]
    fn pending_image_poll_respects_the_live_budget() {
        let mut doc = Document::new();
        for i in 0..3 {
            let mut node = WebCore::new("img");
            node.resolved_src = format!("memory:{i}");
            node.attributes.insert("src", node.resolved_src.clone());
            doc.root.children.push(node);
        }
        let decoded =
            crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255, 0, 0, 255]), 1, 1);
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..3 {
            tx.send(PendingImageResult::Loaded {
                node_id: 0,
                path: vec![i],
                target: PendingImageTarget::Element,
                url: format!("memory:{i}"),
                decoded: decoded.clone(),
            })
            .unwrap();
        }
        doc.pending_images = Some(rx);

        let first = doc.poll_pending_images_budgeted(1, std::time::Duration::from_secs(1));
        assert!(first.loaded_any);
        assert_eq!(doc.root.children[0].image_width, 1);
        assert_eq!(doc.root.children[1].image_width, 0);
        assert!(
            doc.pending_images.is_some(),
            "remaining image results should stay queued for later frames"
        );

        let second = doc.poll_pending_images_budgeted(1, std::time::Duration::from_secs(1));
        assert!(second.loaded_any);
        assert_eq!(doc.root.children[1].image_width, 1);
        assert_eq!(doc.root.children[2].image_width, 0);
    }

    #[test]
    fn external_svg_completion_invalidates_paint_without_changing_layout() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/page".into();
        let mut icon = WebCore::new("svg");
        icon.svg_document = Some(Box::new(crate::svg::parse_svg_document(
            r##"<svg viewBox="0 0 24 24"><use href="/icons.svg#earth"/></svg>"##,
        ).unwrap()));
        icon.layout.border_rect = Rect { x: 10.0, y: 20.0, w: 24.0, h: 24.0 };
        doc.root.children.push(icon);
        let mut sprite = crate::svg::parse_svg_document(
            r#"<svg><symbol id="earth"><circle cx="12" cy="12" r="10"/></symbol></svg>"#,
        ).unwrap();
        // The image pipeline publishes URL-bound documents; nested references
        // must resolve against the fetched resource, not the embedding page.
        sprite.resource_base = Some("https://example.test/icons.svg".into());
        let sprite = std::sync::Arc::new(sprite);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(PendingImageResult::Loaded {
            node_id: 0, path: vec![0], target: PendingImageTarget::SvgReference,
            url: "https://example.test/icons.svg".into(),
            decoded: crate::html::DecodedImage::SvgDocument(sprite.clone(), 0.0, 0.0),
        }).unwrap();
        doc.pending_images = Some(rx);
        let poll = doc.poll_pending_images_detailed();
        assert!(poll.loaded_any);
        assert!(!poll.needs_relayout);
        assert_eq!(poll.paint_rects, vec![doc.root.children[0].layout.border_rect]);
        let owner = doc.root.children[0].svg_document.as_deref().unwrap();
        assert!(std::sync::Arc::ptr_eq(&owner.external_documents["/icons.svg"], &sprite));
        assert_eq!(owner.external_documents["/icons.svg"].resource_base.as_deref(),
            Some("https://example.test/icons.svg"));
        assert!(owner.pending_external_uses(&doc.base_url).is_empty());
    }

    #[test]
    fn streamed_image_dimensions_invalidate_percentage_intrinsic_ancestors() {
        let mut doc = Document::new();
        let mut figure = WebCore::new("figure");
        figure.layout.layout_dirty = false;
        let mut image = WebCore::new("img");
        image.node_id = 12;
        image.resolved_src = "memory:image".into();
        image.layout.layout_dirty = false;
        image.layout.last_containing_height = Some(189.0);
        let style = std::sync::Arc::make_mut(&mut image.style);
        crate::css::apply_property(style, "width", "100%");
        crate::css::apply_property(style, "height", "100%");
        figure.children.push(image);
        doc.root.children.push(figure);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        tx.send(PendingImageResult::Dimensions {
            node_id: 12,
            path: vec![0, 0],
            target: PendingImageTarget::Element,
            url: "memory:image".into(),
            width: 384,
            height: 216,
        }).unwrap();
        let poll = doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(poll.needs_relayout);
        assert!(doc.root.children[0].layout.intrinsic_dirty);
        assert!(doc.root.children[0].has_dirty_layout_descendant);
        assert!(doc.root.children[0].children[0].layout.layout_dirty);
    }

    #[test]
    fn image_results_use_verified_path_and_relocate_stale_node_ids() {
        let mut doc = Document::new();
        let mut first = WebCore::new("div");
        first.node_id = 11;
        first.layout.layout_dirty = false;
        let mut image = WebCore::new("img");
        image.node_id = 12;
        image.resolved_src = "memory:image".into();
        image.layout.layout_dirty = false;
        doc.root.children.push(first);
        doc.root.children.push(image);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);

        tx.send(PendingImageResult::Dimensions {
            node_id: 12,
            path: vec![1],
            target: PendingImageTarget::Element,
            url: "memory:image".into(),
            width: 20,
            height: 10,
        })
        .unwrap();
        assert!(
            doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .needs_relayout
        );
        assert_eq!(doc.root.children[1].image_width, 20);
        assert!(!doc.root.children[0].layout.layout_dirty);

        doc.root.children[1].image_width = 0;
        doc.root.children[1].image_height = 0;
        doc.root.children[1].layout.layout_dirty = false;
        tx.send(PendingImageResult::Loaded {
            node_id: 12,
            path: vec![0],
            target: PendingImageTarget::Element,
            url: "memory:image".into(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![255, 0, 0, 255]),
                1,
                1,
            ),
        })
        .unwrap();
        assert!(
            doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .needs_relayout
        );
        assert_eq!(doc.root.children[0].image_width, 0);
        assert_eq!(doc.root.children[1].image_width, 1);
        assert!(
            !doc.root.children[0].layout.layout_dirty,
            "stale path must not dirty the wrong sibling"
        );
        assert!(
            doc.root.children[1].layout.layout_dirty,
            "relocated image must dirty its current path"
        );
    }

    #[test]
    fn identical_raster_completion_omits_damage_but_finishes_bookkeeping() {
        for fallback in [false, true] {
            let mut doc = Document::new();
            let pixels = std::sync::Arc::new(vec![20, 40, 60, 255].repeat(4));
            let mut node = WebCore::new("img");
            node.resolved_src = "memory:identical".into();
            // Fallback completions authenticate against authored source attributes,
            // independently of the selected request's resolved_src.
            if fallback { node.attributes.insert("src", "memory:identical"); }
            crate::html::set_decoded_image_on_node(&mut node,
                DecodedImage::Raster(pixels.clone(), 2, 2));
            node.image_is_fallback = fallback;
            node.layout.border_rect = Rect::new(10.0, 20.0, 30.0, 40.0);
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            doc.root.children.push(node);
            let target = if fallback { PendingImageTarget::ElementFallback }
                else { PendingImageTarget::Element };
            doc.image_load_errors.push((vec![0], target, "memory:identical".into(), "old error".into()));
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_images = Some(rx);
            tx.send(PendingImageResult::Loaded {
                node_id: 0, path: vec![0], target, url: "memory:identical".into(),
                decoded: DecodedImage::Raster(pixels.clone(), 2, 2),
            }).unwrap();
            drop(tx);
            let poll = doc.poll_pending_images_detailed();
            assert!(poll.loaded_any, "terminal bookkeeping must still run: fallback={fallback}");
            assert!(!poll.needs_relayout);
            assert_eq!(poll.paint_rects.len(), 0, "identical completion adds zero paint operations");
            assert!(doc.pending_images.is_none());
            assert!(doc.image_load_errors.is_empty());
            let node = &doc.root.children[0];
            assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
            assert_eq!(node.image_is_fallback, fallback);
            assert!(!node.image_load_failed);
            assert!(node.native_image_complete());
            assert_eq!(node.native_image_current_source(), "memory:identical");
            assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty);
        }
    }

    #[test]
    fn identical_raster_completion_rejects_untrusted_fallback_source() {
        for source in [None, Some("memory:new-fallback")] {
            let mut doc = Document::new();
            let pixels = std::sync::Arc::new(vec![20, 40, 60, 255].repeat(4));
            let mut node = WebCore::new("img");
            node.resolved_src = "memory:identical".into();
            if let Some(source) = source { node.attributes.insert("src", source); }
            crate::html::set_decoded_image_on_node(&mut node,
                DecodedImage::Raster(pixels.clone(), 2, 2));
            node.image_is_fallback = true;
            node.layout.border_rect = Rect::new(10.0, 20.0, 30.0, 40.0);
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            doc.root.children.push(node);
            let error = (vec![0], PendingImageTarget::ElementFallback,
                "memory:identical".into(), "old error".into());
            doc.image_load_errors.push(error.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_images = Some(rx);
            tx.send(PendingImageResult::Loaded {
                node_id: 0, path: vec![0], target: PendingImageTarget::ElementFallback,
                url: "memory:identical".into(),
                decoded: DecodedImage::Raster(pixels.clone(), 2, 2),
            }).unwrap();
            drop(tx);
            let poll = doc.poll_pending_images_detailed();
            assert!(!poll.loaded_any && !poll.needs_relayout);
            assert!(poll.paint_rects.is_empty());
            assert!(doc.pending_images.is_none());
            assert_eq!(doc.image_load_errors, vec![error]);
            let node = &doc.root.children[0];
            assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
            assert_eq!((node.image_width, node.image_height), (2, 2));
            assert!(node.image_is_fallback);
            assert_eq!(node.native_image_current_source(), "memory:identical");
            assert!(node.native_image_requests.as_ref().unwrap().pending.is_none());
            assert!(!node.image_load_failed);
            assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty);
        }
    }

    #[test]
    fn identical_raster_completion_requires_exact_payload_dimensions_and_state() {
        for mode in 0..8 {
            let mut doc = Document::new();
            let pixels = std::sync::Arc::new(vec![20, 40, 60, 255].repeat(4));
            let mut node = WebCore::new("img");
            node.resolved_src = "memory:identical".into();
            crate::html::set_decoded_image_on_node(&mut node,
                DecodedImage::Raster(pixels.clone(), 2, 2));
            node.layout.border_rect = Rect::new(10.0, 20.0, 30.0, 40.0);
            let incoming = match mode {
                0 => std::sync::Arc::new(pixels.as_ref().clone()),
                _ => pixels.clone(),
            };
            match mode {
                1 => node.image_width = 1,
                2 => node.image_data_height = 1,
                3 => node.image_load_failed = true,
                4 => node.image_is_fallback = true,
                5 => node.svg_document = Some(Box::new(crate::svg::parse_svg_document(
                    "<svg width='2' height='2'/>").unwrap())),
                6 => node.animated_image_frame = 1,
                7 => node.animated_image_last_tick = Some(std::time::Instant::now()),
                _ => {}
            }
            doc.root.children.push(node);
            let (tx, rx) = std::sync::mpsc::channel();
            doc.pending_images = Some(rx);
            tx.send(PendingImageResult::Loaded {
                node_id: 0, path: vec![0], target: PendingImageTarget::Element,
                url: "memory:identical".into(),
                decoded: DecodedImage::Raster(incoming.clone(), 2, 2),
            }).unwrap();
            drop(tx);
            let poll = doc.poll_pending_images_detailed();
            assert!(poll.loaded_any, "mode {mode}");
            assert_eq!(poll.needs_relayout, mode == 1, "mode {mode}");
            if mode != 1 {
                assert_eq!(poll.paint_rects, vec![doc.root.children[0].layout.border_rect], "mode {mode}");
            }
            let node = &doc.root.children[0];
            assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &incoming));
            assert_eq!((node.image_width, node.image_height), (2, 2));
            assert_eq!((node.image_data_width, node.image_data_height), (2, 2));
            assert!(!node.image_load_failed && !node.image_is_fallback);
            assert!(node.svg_document.is_none() && node.animated_image.is_none());
            assert_eq!(node.animated_image_frame, 0);
            assert!(node.animated_image_last_tick.is_none());
        }
    }

    #[test]
    fn streamed_svg_background_starts_animation_clock_without_relayout() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        let mut node = WebCore::new("div");
        node.layout.border_rect = crate::types::Rect { x: 0.0, y: 0.0, w: 38.0, h: 38.0 };
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "background-image", "url(spinner.svg)");
        doc.root.children.push(node);
        let svg = br#"<svg width="38" height="38"><rect width="10" height="10"><animate attributeName="x" from="0" to="20" dur="1s" repeatCount="indefinite"/></rect></svg>"#;
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        tx.send(PendingImageResult::Loaded {
            node_id: 0,
            path: vec![0],
            target: PendingImageTarget::Background,
            url: "https://example.test/spinner.svg".into(),
            decoded: crate::images::decode_image_bytes_ex(svg).unwrap(),
        }).unwrap();
        assert!(!doc.needs_animation_frame);
        let poll = doc.poll_pending_images_detailed();
        assert!(poll.loaded_any && !poll.needs_relayout);
        assert_eq!(poll.paint_rects, vec![doc.root.children[0].layout.border_rect]);
        assert!(doc.needs_animation_frame);
        assert_eq!(doc.root.children[0].svg_background_sources.len(), 1);
    }

    #[test]
    fn css_svg_mask_reference_streamed_publication_rejects_stale_source() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        let mut node = WebCore::new("div");
        node.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 20.0, 10.0);
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "mask-image", "url(new.svg#m)");
        doc.root.children.push(node);
        let source = std::sync::Arc::new(crate::svg::parse_svg_document(
            "<svg><defs><mask id='m'><rect width='20' height='10' fill='white'/></mask></defs></svg>").unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        let result = |url: &str| PendingImageResult::Loaded {
            node_id: 0, path: vec![0], target: PendingImageTarget::Mask,
            url: url.into(), decoded: crate::html::DecodedImage::SvgDocument(source.clone(), 0.0, 0.0),
        };
        // The current request is still running while the obsolete result arrives.
        doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(result("https://example.test/old.svg#m")).unwrap();
        assert!(!doc.poll_pending_images_detailed().loaded_any);
        assert!(doc.root.children[0].mask_images.is_none());
        assert!(doc.pending_images.is_some(), "an in-flight current request retains the receiver");
        tx.send(result("https://example.test/new.svg#m")).unwrap();
        // Match the worker protocol: publish the result before decrementing.
        doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        let update = doc.poll_pending_images_detailed();
        assert!(update.loaded_any && !update.needs_relayout);
        let node = &doc.root.children[0];
        let retained = node.mask_images.as_ref().unwrap().svg_for_source(0,
            node.style.mask_source_key(0).unwrap()).unwrap();
        assert!(std::sync::Arc::ptr_eq(&retained.document, &source));
        assert_eq!(retained.fragment, "m");
        assert!(node.mask_images.as_ref().unwrap().first.is_none(), "publication must not rasterize the document");
    }

    #[test]
    fn image_set_keeps_low_density_pixels_until_high_density_arrives() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        let mut node = WebCore::new("div");
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut node.style),
            "background-image",
            "image-set(url(one.png) 1x, url(two.png) 2x)",
        );
        doc.root.children.push(node);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        let loaded = |url: &str, red: u8| PendingImageResult::Loaded {
            node_id: 0,
            path: vec![0],
            target: PendingImageTarget::Background,
            url: url.to_string(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![red, 0, 0, 255]),
                1,
                1,
            ),
        };

        tx.send(loaded("https://example.test/one.png", 40)).unwrap();
        assert!(
            doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .loaded_any
        );
        assert_eq!(doc.root.children[0].bg_image_data.as_ref().unwrap()[0], 40);

        doc.device_pixel_ratio = 2.0;
        assert_eq!(doc.root.children[0].bg_image_data.as_ref().unwrap()[0], 40);
        tx.send(loaded("https://example.test/two.png", 90)).unwrap();
        tx.send(loaded("https://example.test/one.png", 40)).unwrap();
        assert!(
            doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .loaded_any
        );
        assert_eq!(doc.root.children[0].bg_image_data.as_ref().unwrap()[0], 90);
        assert!(
            !doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .loaded_any
        );
        assert_eq!(doc.root.children[0].bg_image_data.as_ref().unwrap()[0], 90);
    }

    #[test]
    fn streamed_image_queue_survives_empty_poll_until_workers_finish() {
        let mut doc = Document::new();
        let mut image = WebCore::new("img");
        image.node_id = 12;
        image.resolved_src = "https://example.test/image.png".into();
        doc.root.children.push(image);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        doc.images_in_flight
            .store(1, std::sync::atomic::Ordering::SeqCst);

        assert!(!doc.poll_pending_images_detailed().loaded_any);
        assert!(
            doc.pending_images.is_some(),
            "a live producer can still publish"
        );
        tx.send(PendingImageResult::Loaded {
            node_id: 12,
            path: vec![0],
            target: PendingImageTarget::Element,
            url: "https://example.test/image.png".into(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![90, 0, 0, 255]),
                1,
                1,
            ),
        })
        .unwrap();
        doc.images_in_flight
            .store(0, std::sync::atomic::Ordering::SeqCst);
        drop(tx);
        assert!(doc.poll_pending_images_detailed().loaded_any);
        assert_eq!(doc.root.children[0].image_data.as_ref().unwrap()[0], 90);
        assert!(
            doc.pending_images.is_none(),
            "a drained disconnected queue is released"
        );
    }

    #[test]
    fn native_request_failed_candidate_retains_fallback_in_either_delivery_order() {
        for failure_first in [false, true] {
            for vector in [false, true] {
                let mut doc = Document::new();
                doc.base_url = "https://example.test/".into();
                let mut image = WebCore::new("img");
                image.node_id = 12;
                image.attributes.insert("src", "fallback.png");
                image.attributes.insert("srcset", "selected.png 2x");
                image.begin_native_image_request("https://example.test/selected.png");
                image.resolved_src = "https://example.test/selected.png".into();
                image.layout.border_rect = Rect::new(0.0, 0.0, 50.0, 40.0);
                doc.root.children.push(image);
                let (tx, rx) = std::sync::mpsc::channel();
                doc.pending_images = Some(rx);
                let decoded = if vector {
                    crate::html::DecodedImage::Svg(
                        "<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2'><path d='M0 0h2v2H0z'/></svg>".into(),
                        2.0, 2.0)
                } else {
                    crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 16]), 2, 2)
                };
                let loaded = PendingImageResult::Loaded {
                    node_id: 12, path: vec![0], target: PendingImageTarget::ElementFallback,
                    url: "https://example.test/fallback.png".into(), decoded,
                };
                let failed = PendingImageResult::Failed {
                    node_id: 12, path: vec![0], target: PendingImageTarget::Element,
                    url: "https://example.test/selected.png".into(), error: "HTTP 404".into(),
                };
                let results = if failure_first { [failed, loaded] } else { [loaded, failed] };
                for result in results {
                    tx.send(result).unwrap();
                    doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
                }
                let image = &doc.root.children[0];
                assert!(!image.image_load_failed);
                assert!(image.image_is_fallback);
                assert_eq!((image.image_width, image.image_height), (2, 2));
                assert!(image.image_data.is_some() || image.svg_document.is_some());
                assert_eq!(image.native_image_current_source(), "https://example.test/fallback.png");
                assert!(image.native_image_complete());
                assert!(!image.native_image_needs_request());
                let image = &mut doc.root.children[0];
                assert!(image.stage_native_image_dimensions("https://example.test/selected.png", 900, 700));
                assert!(image.stage_native_image_preview("https://example.test/selected.png",
                    &crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![0; 4]), 1, 1)));
                assert!(image.native_image_complete());
                assert_eq!((image.image_width, image.image_height), (2, 2));
            }
        }
    }

    #[test]
    fn native_request_pending_previews_do_not_damage_current_pixels() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        let mut image = WebCore::new("img");
        image.node_id = 12;
        image.attributes.insert("src", "a.png");
        image.resolved_src = "https://example.test/a.png".into();
        image.layout.border_rect = Rect::new(10.0, 20.0, 50.0, 40.0);
        crate::images::set_decoded_image_on_node(&mut image,
            crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 16]), 2, 2));
        let original = image.image_data.clone().unwrap();
        assert!(image.begin_native_image_request("https://example.test/b.png"));
        image.resolved_src = "https://example.test/b.png".into();
        doc.root.children.push(image);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        let decoded = crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![0; 800]), 20, 10);
        tx.send(PendingImageResult::Dimensions {
            node_id: 12, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/b.png".into(), width: 20, height: 10,
        }).unwrap();
        tx.send(PendingImageResult::Preview {
            node_id: 12, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/b.png".into(), decoded: decoded.clone(),
        }).unwrap();
        for _ in 0..2 {
            let poll = doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
            assert!(!poll.loaded_any);
            assert!(!poll.needs_relayout);
            assert!(poll.paint_rects.is_empty());
            assert!(std::sync::Arc::ptr_eq(&original, doc.root.children[0].image_data.as_ref().unwrap()));
            assert_eq!(doc.image_current_src(12).as_deref(), Some("https://example.test/a.png"));
            assert_eq!(doc.image_complete(12), Some(false));
        }
        tx.send(PendingImageResult::Loaded {
            node_id: 12, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/b.png".into(), decoded,
        }).unwrap();
        let poll = doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(poll.loaded_any);
        assert_eq!(doc.image_current_src(12).as_deref(), Some("https://example.test/b.png"));
        assert_eq!(doc.image_complete(12), Some(true));
        assert_eq!((doc.root.children[0].image_width, doc.root.children[0].image_height), (20, 10));
        // Late previews must not overwrite the completed buffer or reopen the request.
        let completed = doc.root.children[0].image_data.clone().unwrap();
        tx.send(PendingImageResult::Preview {
            node_id: 12, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/b.png".into(),
            decoded: crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1),
        }).unwrap();
        assert!(!doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO).loaded_any);
        assert!(std::sync::Arc::ptr_eq(&completed, doc.root.children[0].image_data.as_ref().unwrap()));
    }

    #[test]
    fn streamed_image_previews_finish_and_reject_stale_sources() {
        let mut doc = Document::new();
        doc.base_url = "https://example.test/".into();
        let mut image = WebCore::new("img");
        image.node_id = 12;
        image.resolved_src = "https://example.test/selected.png".into();
        image.attributes.insert("src", "fallback.png");
        image.layout.border_rect = Rect::new(10.0, 20.0, 50.0, 40.0);
        doc.root.children.push(image);
        let (tx, rx) = std::sync::mpsc::channel();
        doc.pending_images = Some(rx);
        let loaded = |target, url: &str, red| PendingImageResult::Loaded {
            node_id: 12,
            path: vec![0],
            target,
            url: url.into(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![red, 0, 0, 255]),
                1,
                1,
            ),
        };
        for red in [40, 90] {
            tx.send(loaded(
                PendingImageTarget::ElementFallback,
                "https://example.test/fallback.png",
                red,
            ))
            .unwrap();
            assert!(
                doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                    .loaded_any
            );
            assert_eq!(doc.root.children[0].image_data.as_ref().unwrap()[0], red);
        }
        for red in [120, 150] {
            tx.send(loaded(
                PendingImageTarget::Element,
                "https://example.test/selected.png",
                red,
            ))
            .unwrap();
            let poll = doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
            assert!(poll.loaded_any);
            assert!(
                !poll.paint_rects.is_empty(),
                "each same-size update must repaint"
            );
            assert_eq!(doc.root.children[0].image_data.as_ref().unwrap()[0], red);
        }
        for (target, url) in [
            (
                PendingImageTarget::ElementFallback,
                "https://example.test/fallback.png",
            ),
            (PendingImageTarget::Element, "https://example.test/old.png"),
        ] {
            tx.send(loaded(target, url, 200)).unwrap();
            assert!(
                !doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                    .loaded_any
            );
            assert_eq!(doc.root.children[0].image_data.as_ref().unwrap()[0], 150);
        }
        tx.send(PendingImageResult::Dimensions {
            node_id: 12,
            path: vec![0],
            target: PendingImageTarget::Element,
            url: "https://example.test/old.png".into(),
            width: 900,
            height: 700,
        })
        .unwrap();
        assert!(
            !doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO)
                .loaded_any
        );
        assert_eq!(
            (
                doc.root.children[0].image_width,
                doc.root.children[0].image_height
            ),
            (1, 1)
        );
    }
}

/// A float whose `shape-outside` names an image: its decoded pixels shape
/// the lines beside it.
fn floats_with_url_shape(node: &WebCore) -> bool {
    node.style.box_.float != crate::types::Float::None
        && crate::layout::shape_outside_url(&node.style.shape_outside).is_some()
}
