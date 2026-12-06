//! Resize-only orchestration of the existing private cascade/geometry transaction.
//! Visible prefixes use the joint worker's existing authenticated checkpoint API.

use super::EngineFrame;
use crate::css::cascade_preparation::{
    BeginGeometryError, CascadePreparation, CascadePreparationPoll, JointCascadeGeometryPreparation,
    JointPreparationPoll, PreparedCascade,
};

enum Stage {
    Cascade(CascadePreparation),
    Received(PreparedCascade),
    Geometry(JointCascadeGeometryPreparation),
}

pub(super) struct ResizePreparation {
    stage: Stage,
    width: f32,
    height: f32,
    epoch: u64,
    retired: bool,
    retirement_observed: bool,
}

impl ResizePreparation {
    pub(super) fn retired(&self) -> bool { self.retired }

    pub(super) fn input_update_pending(&self) -> bool {
        !self.retired || !self.retirement_observed
    }

    pub(super) fn matches_identity(&self,
        identity: &crate::layout::preparation::GeometryJobIdentity,
    ) -> bool {
        !self.retired && matches!(&self.stage,
            Stage::Geometry(job) if job.matches_identity(identity))
    }

    pub(super) fn running(&self) -> bool {
        match &self.stage {
            Stage::Cascade(job) => job.running(),
            Stage::Received(job) => job.worker_running(),
            Stage::Geometry(job) => job.running(),
        }
    }

    fn retire(&mut self) {
        self.retired = true;
        self.retirement_observed = false;
        match &mut self.stage {
            Stage::Cascade(job) => job.retire(),
            Stage::Received(_) => {},
            Stage::Geometry(job) => job.retire(),
        }
    }
}

pub(super) fn has_viewport_style_dependency(node: &crate::types::WebCore,
    old_w: f32, old_h: f32, w: f32, h: f32,
) -> bool {
    let axes = u8::from(old_w != w) | (u8::from(old_h != h) << 1);
    node.style.rare().viewport_style_axes & axes != 0
        || node.children.iter().any(|child|
            has_viewport_style_dependency(child, old_w, old_h, w, h))
}

impl EngineFrame {
    // Frame admission is deliberately narrower than worker eligibility. The
    // existing workers still authenticate source, fonts, resources and history.
    pub(super) fn settled_resize_environment(&self) -> bool {
        self.geometry_preparation_enabled && self.html_stream_complete
            && self.doc.event_targets.is_empty()
            && !self.doc.hover_changed && !self.doc.native_state_dirty
            && self.doc.focused_box == 0 && self.doc.active_box == 0
            && self.doc.active_animations.is_empty() && self.doc.transition_states.is_empty()
            && self.doc.animation_overrides.is_empty() && !self.doc.needs_animation_frame
            && !self.visible_svg_animation_running && self.suspended_svg_scroll.is_none()
            && !self.geometry_font_commit_pending && !self.engine.has_pending_fonts()
            && !self.pending_resource_relayout && !self.pending_resource_restyle
            && !self.pending_resource_targeted_restyle && !self.pending_density_reselection
            && self.doc.pending_stylesheets.is_none()
            && self.pending_stylesheet_schedules.is_empty()
            && !self.doc.has_pending_async_inline_stylesheets()
            && !self.video_update_pending.load(std::sync::atomic::Ordering::Acquire)
            && !self.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn retire_settled_resize(&mut self) {
        if self.settled_resize_request || self.settled_resize_preparation.is_some() {
            self.visible_geometry = None;
            self.visible_geometry_ready_pending = false;
        }
        self.settled_resize_request = false;
        self.settled_resize_epoch = self.settled_resize_epoch.wrapping_add(1);
        if let Some(job) = &mut self.settled_resize_preparation { job.retire(); }
    }

    pub(super) fn yield_settled_resize_paint(&mut self, update: &mut super::FrameUpdate) {
        update.rebuild_display_list = false;
        update.visible_geometry_ready = std::mem::take(&mut self.visible_geometry_ready_pending)
            && self.visible_geometry_consumer_enabled;
        // Independent cursor/scroll/paint work can replay the old publication.
        // An installed font batch still requires its canonical geometry fence.
        if !self.geometry_font_commit_pending {
            update.changed |= std::mem::take(&mut self.needs_paint);
        }
        if let Some(job) = &mut self.settled_resize_preparation {
            job.retirement_observed = true;
        }
    }

    pub(super) fn settled_resize_visible_checkpoint(&self) -> Option<(
        &crate::layout::preparation::GeometryJobIdentity,
        &crate::layout::preparation::VisibleGeometrySnapshot,
    )> {
        if !self.visible_geometry_consumer_enabled { return None; }
        let state = self.settled_resize_preparation.as_ref()?;
        if state.retired || state.epoch != self.settled_resize_epoch
            || state.width != self.viewport_w || state.height != self.viewport_h
        { return None; }
        let Stage::Geometry(job) = &state.stage else { return None; };
        let retained = self.visible_geometry.as_ref()?;
        if !job.matches_identity(&retained.identity)
            || job.validate_visible_checkpoint(&self.doc, &self.engine, &retained.snapshot,
                state.width, state.height, state.epoch).is_err()
        { return None; }
        Some((&retained.identity, &retained.snapshot))
    }

    pub(super) fn coalesce_settled_resize(&mut self, w: f32, h: f32) -> bool {
        if !w.is_finite() || !h.is_finite() || !self.settled_resize_environment()
            || !self.settled_resize_preparation.as_ref().is_some_and(|job|
                !job.retired && job.epoch == self.settled_resize_epoch)
        { return false; }
        // Leave the authenticated source and engine environment unchanged until
        // the old result validates. Only the latest requested viewport is queued.
        self.viewport_w = w;
        self.viewport_h = h;
        self.visible_geometry = None;
        self.visible_geometry_ready_pending = false;
        self.needs_style = true;
        self.needs_layout = true;
        self.doc.fire_window_event("resize");
        true
    }

    fn start_settled_resize(&mut self) -> Option<ResizePreparation> {
        if !self.settled_resize_environment() || self.geometry_preparation.is_some()
            || self.initial_cascade_preparation.is_some()
            || self.initial_body_cascade_pending || !self.body_geometry_committed
        { return None; }
        CascadePreparation::start_settled_resize(&self.doc, self.viewport_w, self.viewport_h,
            self.settled_resize_epoch, self.resource_wake.clone(), self.engine.last_cascade_viewport()).map(|job| ResizePreparation {
                stage: Stage::Cascade(job), width: self.viewport_w, height: self.viewport_h,
                epoch: self.settled_resize_epoch, retired: false, retirement_observed: false,
            })
    }

    /// None means retain the old publication and yield, including worker cleanup.
    pub(super) fn prepare_settled_resize(&mut self) -> Option<bool> {
        if !self.settled_resize_environment()
            && self.settled_resize_preparation.as_ref().is_none_or(|state| !state.retired)
        { self.retire_settled_resize(); }
        let Some(mut state) = self.settled_resize_preparation.take() else {
            if !self.settled_resize_request { return Some(false); }
            self.settled_resize_request = false;
            // A superseded result leaves the engine and media at the size it
            // was prepared for; the next transaction captures the latest one.
            if self.engine.viewport_w != self.viewport_w || self.engine.viewport_h != self.viewport_h {
                self.engine.viewport_w = self.viewport_w;
                self.engine.viewport_h = self.viewport_h;
                self.doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                    self.viewport_w, self.viewport_h, self.last_color_scheme_preference, true);
            }
            self.settled_resize_preparation = self.start_settled_resize();
            if self.settled_resize_preparation.is_some() { return None; }
            // Without a transaction the owner lays out the latest size.
            self.needs_style = true;
            self.needs_layout = true;
            return Some(false);
        };
        if !state.retired && state.epoch != self.settled_resize_epoch { state.retire(); }
        if state.retired {
            crate::profile::record_count(crate::profile::Phase::SettledResizeRetired, 1);
            self.settled_resize_request = false;
            if state.running() {
                self.settled_resize_preparation = Some(state);
                return None;
            }
            // A burst may have left the engine at the previous requested size.
            self.engine.viewport_w = self.viewport_w;
            self.engine.viewport_h = self.viewport_h;
            self.doc.reevaluate_stylesheet_media_on_resize(
                self.viewport_w, self.viewport_h, self.last_color_scheme_preference);
            self.needs_style = true;
            self.needs_layout = true;
            return Some(false);
        }
        let mut failed = false;
        match &mut state.stage {
            Stage::Cascade(job) => match job.poll(&self.doc, state.width, state.height, state.epoch) {
                CascadePreparationPoll::Pending => {},
                CascadePreparationPoll::Ready(prepared) => state.stage = Stage::Received(prepared),
                _ => {
                    crate::profile::record_count(crate::profile::Phase::SettledResizeCascadeFailed, 1);
                    failed = true;
                }
            },
            Stage::Received(job) if job.worker_running() => {},
            Stage::Received(_) => {
                let Stage::Received(prepared) = state.stage else { unreachable!() };
                let begin = if self.visible_geometry_consumer_enabled {
                    PreparedCascade::begin_geometry_with_visible
                } else { PreparedCascade::begin_geometry };
                match begin(prepared, &self.doc, &mut self.engine,
                    state.width, state.height, state.epoch, self.resource_wake.clone()) {
                    Ok(job) => state.stage = Stage::Geometry(job),
                    // The worker cascade is exact, but publishing it starts a CSS
                    // runtime effect the private geometry cannot sample. Publish
                    // the styles and let the owner run the full-cascade layout.
                    Err(BeginGeometryError::Ineligible(prepared))
                        if state.width == self.viewport_w && state.height == self.viewport_h =>
                    {
                        self.engine.viewport_w = self.viewport_w;
                        self.engine.viewport_h = self.viewport_h;
                        let committed = prepared.commit(&mut self.doc,
                            state.width, state.height, state.epoch).is_ok();
                        crate::profile::record_count(if committed {
                            crate::profile::Phase::SettledResizeCascadeCommitted
                        } else { crate::profile::Phase::SettledResizeCommitRejected }, 1);
                        self.needs_layout = true;
                        if committed {
                            self.settled_cascade_committed = true;
                            self.needs_style = false;
                        } else {
                            self.needs_style = true;
                            self.doc.reevaluate_stylesheet_media_on_resize(self.viewport_w,
                                self.viewport_h, self.last_color_scheme_preference);
                        }
                        return Some(false);
                    }
                    // Prepared for a size the drag has already left: owner layout
                    // cannot use it either. Prepare the latest size instead of
                    // restyling on the owner; the old pixels stay presented.
                    Err(BeginGeometryError::Ineligible(_)) => {
                        crate::profile::record_count(crate::profile::Phase::SettledResizeRetired, 1);
                        self.settled_resize_request = true;
                        return None;
                    }
                    Err(error) => {
                        use crate::css::cascade_preparation::CascadeCommitError;
                        let error = match error {
                            BeginGeometryError::Refused(error) => error,
                            BeginGeometryError::Ineligible(_) => CascadeCommitError::Unsupported,
                        };
                        crate::profile::record_count(match error {
                            CascadeCommitError::Stale => crate::profile::Phase::SettledResizeGeometryBeginStale,
                            CascadeCommitError::Unsupported =>
                                crate::profile::Phase::SettledResizeGeometryBeginUnsupported,
                        }, 1);
                        self.needs_style = true;
                        self.needs_layout = true;
                        self.engine.viewport_w = self.viewport_w;
                        self.engine.viewport_h = self.viewport_h;
                        // Unsupported is decided after the inputs matched: the live
                        // styles are still the clean ones the transaction captured,
                        // so the owner restyles only the subjects of flipped rules.
                        self.doc.reevaluate_stylesheet_media_on_resize_with_provenance(self.viewport_w,
                            self.viewport_h, self.last_color_scheme_preference,
                            error == CascadeCommitError::Unsupported);
                        return Some(false);
                    }
                }
            },
            Stage::Geometry(job) => {
                if self.visible_geometry_consumer_enabled && job.produces_visible_checkpoints()
                    && state.width == self.viewport_w && state.height == self.viewport_h
                {
                    match job.poll_visible(&self.doc, &self.engine,
                        state.width, state.height, state.epoch) {
                        Ok(Some(snapshot)) => {
                            self.visible_geometry = Some(super::RetainedVisibleGeometry {
                                identity: job.identity(), snapshot,
                            });
                            self.visible_geometry_ready_pending = true;
                            self.needs_paint = true;
                        },
                        result => {
                            let invalid = result.is_err() || self.visible_geometry.as_ref()
                                .is_some_and(|retained| !job.matches_identity(&retained.identity)
                                    || job.validate_visible_checkpoint(&self.doc, &self.engine,
                                        &retained.snapshot, state.width, state.height, state.epoch).is_err());
                            if invalid {
                                self.visible_geometry = None;
                                self.visible_geometry_ready_pending = false;
                            }
                        },
                    }
                }
                match job.poll(&self.doc, &mut self.engine,
                state.width, state.height, state.epoch) {
                JointPreparationPoll::Pending => {},
                JointPreparationPoll::Ready if job.running() => {},
                JointPreparationPoll::Ready => {
                    self.visible_geometry = None;
                    self.visible_geometry_ready_pending = false;
                    // A completed result is exact for the size it was prepared
                    // at: present it, then prepare the latest size. Discarding
                    // it during a drag would publish nothing until the drag ends.
                    let superseded = state.width != self.viewport_w || state.height != self.viewport_h;
                    let Stage::Geometry(job) = state.stage else { unreachable!() };
                    let committed = job.commit(&mut self.doc, &mut self.engine,
                        state.width, state.height, state.epoch).is_ok();
                    crate::profile::record_count(if committed { crate::profile::Phase::SettledResizeCommitted }
                        else { crate::profile::Phase::SettledResizeCommitRejected }, 1);
                    if superseded { self.settled_resize_request = true; }
                    return Some(committed);
                },
                _ => {
                    crate::profile::record_count(crate::profile::Phase::SettledResizeGeometryFailed, 1);
                    failed = true;
                }
                }
            },
        }
        if failed {
            state.retire();
            self.settled_resize_request = false;
            self.visible_geometry = None;
            self.visible_geometry_ready_pending = false;
        }
        self.settled_resize_preparation = Some(state);
        None
    }
}
