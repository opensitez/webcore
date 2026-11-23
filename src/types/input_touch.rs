//! Document-owned contact state and DOM Touch Event snapshots.

use std::sync::Arc;

use crate::{dom::events::DomEvent, types::Document};

#[derive(Clone, Copy)]
pub(crate) enum TouchInputPhase {
    Start,
    Move,
    End,
    Cancel,
}

impl TouchInputPhase {
    fn event_type(self) -> &'static str {
        match self {
            Self::Start => "touchstart",
            Self::Move => "touchmove",
            Self::End => "touchend",
            Self::Cancel => "touchcancel",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TouchPoint {
    pub(crate) identifier: i32,
    pub(crate) target: u32,
    pub(crate) client: (f32, f32),
    pub(crate) page: (f32, f32),
    pub(crate) force: f32,
}

#[derive(Debug)]
pub(crate) struct TouchEventData {
    pub(crate) changed: TouchPoint,
    pub(crate) active: Vec<TouchPoint>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TouchSource {
    Platform(u64),
    Replay,
}

struct ActiveTouch {
    source_id: TouchSource,
    point: TouchPoint,
    suppress_gesture: bool,
}

#[derive(Default)]
pub(crate) struct TouchContacts {
    active: Vec<ActiveTouch>,
    next_identifier: i32,
}

#[derive(Default)]
pub(crate) struct TouchDispatch {
    pub(crate) handled: bool,
    pub(crate) prevented: bool,
}

impl TouchContacts {
    pub(crate) fn targets(&self) -> impl Iterator<Item = u32> + '_ {
        self.active.iter().map(|contact| contact.point.target)
    }

    fn allocate_identifier(&mut self) -> i32 {
        loop {
            let id = self.next_identifier;
            self.next_identifier = self.next_identifier.wrapping_add(1);
            if !self.active.iter().any(|contact| contact.point.identifier == id) {
                return id;
            }
        }
    }

    fn advance(
        &mut self,
        source_id: TouchSource,
        phase: TouchInputPhase,
        new_target: Option<u32>,
        client: (f32, f32),
        page: (f32, f32),
        force: f32,
    ) -> Option<TouchEventData> {
        let index = self.active.iter().position(|contact| contact.source_id == source_id);
        let changed = match (phase, index) {
            (TouchInputPhase::Start, None) => {
                let point = TouchPoint {
                    identifier: self.allocate_identifier(),
                    target: new_target?,
                    client,
                    page,
                    force,
                };
                self.active.push(ActiveTouch { source_id, point, suppress_gesture: false });
                point
            }
            (TouchInputPhase::Move, Some(index)) => {
                let point = &mut self.active[index].point;
                point.update(client, page, force);
                *point
            }
            (TouchInputPhase::End | TouchInputPhase::Cancel, Some(index)) => {
                let mut point = self.active.remove(index).point;
                point.update(client, page, force);
                point
            }
            _ => return None,
        };
        Some(TouchEventData {
            changed,
            active: self.active.iter().map(|contact| contact.point).collect(),
        })
    }
}

impl TouchPoint {
    fn update(&mut self, client: (f32, f32), page: (f32, f32), force: f32) {
        if client.0.is_finite() && client.1.is_finite() {
            self.client = client;
            self.page = page;
        }
        self.force = force;
    }
}

impl Document {
    pub(crate) fn dispatch_touch_input(
        &mut self,
        source_id: TouchSource,
        phase: TouchInputPhase,
        client: (f32, f32),
        force: f32,
    ) -> TouchDispatch {
        let new_target = if matches!(phase, TouchInputPhase::Start) {
            let Some(target) = self.sample_touch_start_target(client) else {
                return TouchDispatch::default();
            };
            self.touch_contacts.get_or_insert_with(Box::<TouchContacts>::default);
            Some(target)
        } else {
            None
        };
        let Some(contacts) = self.touch_contacts.as_deref_mut() else {
            return TouchDispatch::default();
        };
        let page = (client.0 + self.scroll_x, client.1 + self.scroll_y);
        let force = if force.is_finite() { force.clamp(0.0, 1.0) } else { 0.0 };
        let Some(data) = contacts.advance(source_id, phase, new_target, client, page, force) else {
            return TouchDispatch::default();
        };
        let point = data.changed;
        let mut event = DomEvent::new(phase.event_type(), point.target);
        event.client_x = point.client.0;
        event.client_y = point.client.1;
        event.set_scroll_offset(self.scroll_x, self.scroll_y);
        event.touch = Some(Arc::new(data));

        let handled = self.dispatch_dom_event(&mut event);
        let prevented = event.default_prevented();
        if prevented && matches!(phase, TouchInputPhase::Start)
            && let Some(touch) = self.touch_contacts.as_deref_mut().and_then(|contacts|
                contacts.active.iter_mut().find(|item| item.point.identifier == point.identifier))
        {
            touch.suppress_gesture = true;
        }
        TouchDispatch { handled, prevented }
    }

    pub(crate) fn touch_blocks_platform_gesture(&self) -> bool {
        self.touch_contacts.as_deref().is_some_and(|contacts|
            contacts.active.iter().any(|contact| contact.suppress_gesture))
    }

    pub(crate) fn cancel_touch_contacts(&mut self) -> bool {
        let Some(contacts) = self.touch_contacts.as_deref() else { return false };
        let pending: Vec<_> = contacts.active.iter()
            .map(|contact| (contact.source_id, contact.point)).collect();
        let mut handled = false;
        for (source_id, point) in pending {
            let active = self.touch_contacts.as_deref().is_some_and(|contacts|
                contacts.active.iter().any(|contact|
                    contact.source_id == source_id && contact.point.identifier == point.identifier));
            if active {
                handled |= self.dispatch_touch_input(source_id, TouchInputPhase::Cancel, point.client, point.force).handled;
            }
        }
        handled
    }
}
