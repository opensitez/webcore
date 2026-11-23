//! HTML §8.1.7 event loop tasks: events the spec "queues as a task" on a
//! task source wait here until the event loop's next turn instead of
//! dispatching inside the algorithm that queued them. A script that adds a
//! listener right after the step that queued the task still sees the event
//! (`<video autoplay>` then `video.addEventListener("play", …)`).
//!
//! One FIFO for every source keeps their relative order. Media elements are
//! the first user (HTML §4.8.11 "queue a media element task"). Open: image
//! load/error and DOMContentLoaded/load still fire synchronously.

use super::Document;

/// HTML §8.1.7.4 generic task sources (the ones this engine queues on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum TaskSource {
    /// HTML §4.8.11.1: the media element event task source.
    MediaElement,
    DomManipulation,
    Networking,
}

/// One queued task: fire a simple event named `event` at element `target`.
#[derive(Clone, Debug)]
pub(crate) struct QueuedTask {
    pub(crate) source: TaskSource,
    pub(crate) target: u32,
    pub(crate) event: &'static str,
    detail: EventDetail,
}

#[derive(Clone, Copy, Debug)]
enum EventDetail {
    Ui(i32),
    Toggle { was_open: bool, is_open: bool },
}

impl Document {
    /// Queue an element task that fires `event` at `target` on the next turn.
    pub(crate) fn queue_element_task(&mut self, source: TaskSource, target: u32, event: &'static str) {
        self.tasks.push_back(QueuedTask { source, target, event, detail: EventDetail::Ui(0) });
    }

    pub(crate) fn queue_svg_timing_task(&mut self, target: u32, event: &'static str, detail: i32) {
        self.tasks.push_back(QueuedTask {
            source: TaskSource::DomManipulation, target, event, detail: EventDetail::Ui(detail),
        });
    }

    /// HTML §4.11.1 retains the first old state and queues a task with the latest new state.
    pub(crate) fn queue_details_toggle(&mut self, target: u32, is_open: bool) {
        let pending = self.tasks.iter().position(|task| task.target == target
            && matches!(task.detail, EventDetail::Toggle { .. }));
        let was_open = match pending.and_then(|index| self.tasks.remove(index)) {
            Some(QueuedTask { detail: EventDetail::Toggle { was_open, .. }, .. }) => was_open,
            _ => !is_open,
        };
        self.tasks.push_back(QueuedTask {
            source: TaskSource::DomManipulation,
            target,
            event: "toggle",
            detail: EventDetail::Toggle { was_open, is_open },
        });
    }

    pub fn has_pending_tasks(&self) -> bool {
        !self.tasks.is_empty()
    }

    /// Runs the tasks queued before this call, in order, ahead of the
    /// rendering steps. Tasks their listeners queue wait for the next turn.
    /// Returns the number of tasks run.
    pub fn run_queued_tasks(&mut self) -> usize {
        self.run_queued_tasks_with_details_events(|_| {})
    }

    pub(crate) fn run_queued_tasks_with_details_events(
        &mut self,
        mut observe: impl FnMut(&crate::dom::events::DomEvent),
    ) -> usize {
        let tasks = std::mem::take(&mut self.tasks);
        let count = tasks.len();
        for task in tasks {
            match task.source {
                TaskSource::MediaElement => self.dispatch_media_event_now(task.target, task.event),
                TaskSource::DomManipulation | TaskSource::Networking => {
                    let mut event = crate::dom::events::DomEvent::new(task.event, task.target);
                    match task.detail {
                        EventDetail::Ui(detail) => event.set_ui_detail(detail),
                        EventDetail::Toggle { was_open, is_open } => {
                            event.old_state = if was_open { "open" } else { "closed" }.into();
                            event.new_state = if is_open { "open" } else { "closed" }.into();
                        }
                    }
                    self.dispatch_dom_event(&mut event);
                    if matches!(task.detail, EventDetail::Toggle { .. })
                        && !event.composed_path.is_empty()
                    {
                        observe(&event);
                    }
                }
            }
        }
        count
    }
}
