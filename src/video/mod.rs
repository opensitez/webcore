//! Minimal HTML media element runtime.
//!
//! This owns `HTMLMediaElement`-style state that is not part of markup:
//! playback, seeking, current time, and media events. Actual audio/video
//! decoding can sit behind the same state later; pages and SVG eventbase timing
//! already need the DOM contract even when the renderer has no demuxer.

pub(crate) mod controls;
mod source;
mod tracks;
pub(crate) mod playback;

#[cfg(feature = "audio-symphonia")]
pub use webmedia::video::symphonia_backend;
pub use webmedia::video::{
    av1, backend, h264, h264_cabac, h264_intra, h264_transform, mp4, mp4_avc, mp4_video, webm, y4m,
};

use crate::types::Document;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;

pub mod audio_output;

pub(crate) use controls::{build_media_element, video_picture_rect};
pub(crate) use source::{source_container, SourceContainer};
#[cfg(any(test, feature = "replay"))]
pub(crate) use source::candidate_sources;
pub(crate) use source::is_hls_mime as source_hls_mime;
pub use tracks::TextTrackInfo;
pub use webmedia::video::{
    AudioSamples, DecodedMedia, MediaDecodeError, MediaDecoder, MediaMetadata, NullMediaDecoder,
    MediaSample, StreamingMediaDecoder, StreamingVideoDecoder, VideoFrame,
};

#[cfg(test)]
mod integration_tests;

#[derive(Clone, Debug)]
pub struct MediaElementState {
    pub current_time: f32,
    pub seek_revision: u64,
    pub duration: Option<f32>,
    pub ready_state: u16,
    pub network_state: u16,
    pub paused: bool,
    pub ended: bool,
    pub seeking: bool,
    pub playback_rate: f32,
    pub volume: f32,
    pub muted: bool,
    pub metadata_loaded: bool,
    pub last_tick: Option<Instant>,
    pub pending_video_frames: VecDeque<VideoFrame>,
    fallback_source: Option<String>,
    pub(crate) startup_presentation: Option<StartupPresentation>,
    pub(crate) presentation_background: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct StartupPresentation {
    pub source: String,
    pub pending: bool,
    pub preview: Option<(u64, std::sync::Arc<Vec<u8>>)>,
}

impl MediaElementState {
    /// HTML §4.16.3 `:buffering`.
    pub(crate) fn buffering(&self) -> bool {
        !self.paused && self.network_state == MEDIA_NETWORK_LOADING
            && self.ready_state <= MEDIA_HAVE_CURRENT_DATA
    }
}

impl Default for MediaElementState {
    fn default() -> Self {
        Self {
            current_time: 0.0,
            seek_revision: 0,
            duration: None,
            ready_state: MEDIA_HAVE_NOTHING,
            network_state: MEDIA_NETWORK_EMPTY,
            paused: true,
            ended: false,
            seeking: false,
            playback_rate: 1.0,
            volume: 1.0,
            muted: false,
            metadata_loaded: false,
            last_tick: None,
            pending_video_frames: VecDeque::new(),
            fallback_source: None,
            startup_presentation: None,
            presentation_background: false,
        }
    }
}

pub type MediaStateMap = HashMap<u32, MediaElementState>;

pub const MEDIA_NETWORK_EMPTY: u16 = 0;
pub const MEDIA_NETWORK_IDLE: u16 = 1;
pub const MEDIA_NETWORK_LOADING: u16 = 2;
pub const MEDIA_NETWORK_NO_SOURCE: u16 = 3;

pub const MEDIA_HAVE_NOTHING: u16 = 0;
pub const MEDIA_HAVE_METADATA: u16 = 1;
pub const MEDIA_HAVE_CURRENT_DATA: u16 = 2;
pub const MEDIA_HAVE_FUTURE_DATA: u16 = 3;
pub const MEDIA_HAVE_ENOUGH_DATA: u16 = 4;

impl Document {
    pub fn initialize_media_elements(&mut self) {
        let mut ids = Vec::new();
        crate::types::Document::walk_all(&self.root, &mut |node| {
            if matches!(node.tag.as_str(), "audio" | "video") {
                ids.push(node.node_id);
            }
        });
        for id in ids {
            let autoplay = self.media_autoplay(id).unwrap_or(false);
            let preload = self
                .media_preload(id)
                .unwrap_or_else(|| "metadata".to_string());
            if autoplay {
                self.media_play(id);
            } else if preload != "none" {
                self.media_load(id);
            } else {
                self.ensure_media_state(id);
                self.sync_media_render_state(id);
            }
        }
    }

    pub fn is_media_element(&self, id: u32) -> bool {
        matches!(self.tag_name(id), Some("audio" | "video"))
    }

    pub fn media_current_src(&self, id: u32) -> Option<String> {
        let node = self.find_webcore(id)?;
        if let Some(source) = self.media_states.get(&id).and_then(|state| state.fallback_source.as_ref())
            && source::candidate_sources(node, &self.base_url)?.any(|candidate| &candidate == source)
        {
            return Some(source.clone());
        }
        source::current_src(node, &self.base_url)
    }

    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn record_presented_media_source(&mut self, id: u32, fallback: Option<String>) {
        if let Some(state) = self.media_states.get_mut(&id) {
            state.fallback_source = fallback;
        }
    }

    pub fn media_can_play_type(&self, id: u32, media_type: &str) -> Option<&'static str> {
        let node = self.find_webcore(id)?;
        source::can_play_type(&node.tag, media_type)
    }

    pub fn media_duration(&mut self, id: u32) -> Option<f32> {
        self.ensure_media_state(id).and_then(|s| s.duration)
    }

    pub fn media_ready_state(&mut self, id: u32) -> Option<u16> {
        self.ensure_media_state(id).map(|s| s.ready_state)
    }

    pub fn media_network_state(&mut self, id: u32) -> Option<u16> {
        self.ensure_media_state(id).map(|s| s.network_state)
    }

    pub fn media_current_time(&mut self, id: u32) -> Option<f32> {
        let should_loop = self.media_loop(id).unwrap_or(false);
        self.ensure_media_state(id).map(|state| {
            if should_loop && let Some(duration) = state.duration.filter(|value| *value > 0.0) {
                state.current_time % duration
            } else {
                state.current_time
            }
        })
    }

    pub fn media_paused(&mut self, id: u32) -> Option<bool> {
        self.ensure_media_state(id).map(|s| s.paused)
    }

    pub fn media_ended(&mut self, id: u32) -> Option<bool> {
        self.ensure_media_state(id).map(|s| s.ended)
    }

    pub fn media_volume(&mut self, id: u32) -> Option<f32> {
        self.ensure_media_state(id).map(|s| s.volume)
    }

    pub fn media_muted(&mut self, id: u32) -> Option<bool> {
        self.ensure_media_state(id).map(|s| s.muted)
    }

    pub fn media_playback_rate(&mut self, id: u32) -> Option<f32> {
        self.ensure_media_state(id).map(|s| s.playback_rate)
    }

    pub fn media_set_playback_rate(&mut self, id: u32, rate: f32) -> bool {
        if self.ensure_media_state(id).is_none() || !rate.is_finite() || rate == 0.0 {
            return false;
        }
        let state = self.media_states.get_mut(&id).expect("checked above");
        if (state.playback_rate - rate).abs() <= f32::EPSILON {
            return true;
        }
        state.playback_rate = rate;
        self.fire_media_event(id, "ratechange");
        true
    }

    pub fn media_autoplay(&self, id: u32) -> Option<bool> {
        self.media_bool_attr(id, "autoplay")
    }

    pub fn media_controls(&self, id: u32) -> Option<bool> {
        self.media_bool_attr(id, "controls")
    }

    pub fn media_loop(&self, id: u32) -> Option<bool> {
        self.media_bool_attr(id, "loop")
    }

    pub fn media_preload(&self, id: u32) -> Option<String> {
        if !self.is_media_element(id) {
            return None;
        }
        let raw = self.get_attribute(id, "preload").unwrap_or_default();
        let normalized = match raw.trim().to_ascii_lowercase().as_str() {
            "" => "auto",
            "none" => "none",
            "metadata" => "metadata",
            "auto" => "auto",
            _ => "metadata",
        };
        Some(normalized.to_string())
    }

    pub fn media_text_tracks(&self, id: u32) -> Option<Vec<TextTrackInfo>> {
        let node = self.find_webcore(id)?;
        tracks::text_tracks(node, &self.base_url)
    }

    pub fn media_play(&mut self, id: u32) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        if !self.media_has_source(id) {
            self.media_load(id);
            return false;
        }
        let mut events = Vec::new();
        {
            let state = self.media_states.get_mut(&id).expect("checked above");
            if !state.metadata_loaded {
                state.metadata_loaded = true;
                state.network_state = MEDIA_NETWORK_IDLE;
                state.ready_state = MEDIA_HAVE_ENOUGH_DATA;
                events.push("loadstart");
                events.push("loadedmetadata");
                events.push("durationchange");
                events.push("loadeddata");
                events.push("canplay");
                events.push("canplaythrough");
            }
            state.paused = false;
            state.ended = false;
            state.last_tick = Some(Instant::now());
            events.push("play");
            events.push("playing");
        }
        self.sync_media_render_state(id);
        for event in events {
            self.fire_media_event(id, event);
        }
        self.needs_animation_frame = true;
        true
    }

    pub fn media_load(&mut self, id: u32) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        let mut events = Vec::new();
        let has_source = self.media_has_source(id);
        {
            let state = self.media_states.get_mut(&id).expect("checked above");
            state.fallback_source = None;
            state.current_time = 0.0;
            state.paused = true;
            state.ended = false;
            state.seeking = false;
            state.last_tick = None;
            state.pending_video_frames.clear();
            events.push("loadstart");
            if has_source {
                state.metadata_loaded = true;
                state.network_state = MEDIA_NETWORK_IDLE;
                state.ready_state = MEDIA_HAVE_ENOUGH_DATA;
                events.push("loadedmetadata");
                events.push("durationchange");
                events.push("loadeddata");
                events.push("canplay");
                events.push("canplaythrough");
            } else {
                state.metadata_loaded = false;
                state.network_state = MEDIA_NETWORK_NO_SOURCE;
                state.ready_state = MEDIA_HAVE_NOTHING;
                events.push("error");
            }
        }
        self.sync_media_render_state(id);
        for event in events {
            self.fire_media_event(id, event);
        }
        true
    }

    pub fn media_apply_video_metadata(&mut self, id: u32, metadata: MediaMetadata) -> bool {
        if self.tag_name(id) != Some("video") {
            return false;
        }
        self.media_apply_metadata(id, metadata)
    }

    pub fn media_apply_metadata(&mut self, id: u32, metadata: MediaMetadata) -> bool {
        if !self.is_media_element(id) {
            return false;
        }
        let duration = metadata
            .duration
            .filter(|value| value.is_finite() && *value >= 0.0);
        let dimensions = (self.tag_name(id) == Some("video"))
            .then(|| metadata.display_dimensions()).flatten();
        let audio_format = metadata.sample_rate.is_some_and(|rate| rate > 0)
            && metadata.channels.is_some_and(|channels| channels > 0);
        if duration.is_none() && dimensions.is_none() && !audio_format {
            return false;
        }
        let mut duration_changed = false;
        let mut metadata_arrived = false;
        if let Some(state) = self.ensure_media_state(id) {
            if let Some(duration) = duration {
                duration_changed = state.duration != Some(duration);
                state.duration = Some(duration);
            }
            // Actual metadata must survive subsequent getters on paused preload.
            metadata_arrived = !state.metadata_loaded;
            state.metadata_loaded = true;
            state.ready_state = state.ready_state.max(MEDIA_HAVE_METADATA);
            if matches!(state.network_state, MEDIA_NETWORK_EMPTY | MEDIA_NETWORK_NO_SOURCE) {
                state.network_state = MEDIA_NETWORK_IDLE;
            }
        }
        let mut dimensions_changed = false;
        if let Some((width, height)) = dimensions {
            if let Some(node) = self.find_webcore_mut(id) {
                if node.image_width != width || node.image_height != height {
                    node.image_width = width;
                    node.image_height = height;
                    crate::dom::mark_layout_dirty(node);
                    dimensions_changed = true;
                }
            }
        }
        if dimensions_changed {
            crate::dom::propagate_dirty_to_root(&mut self.root, id);
        }
        self.sync_media_render_state(id);
        if duration_changed {
            self.fire_media_event(id, "durationchange");
        }
        if metadata_arrived {
            self.fire_media_event(id, "loadedmetadata");
        }
        self.needs_animation_frame = true;
        true
    }

    pub fn media_present_video_frame(&mut self, id: u32, frame: VideoFrame) -> bool {
        if self.tag_name(id) != Some("video")
            || frame.width == 0
            || frame.height == 0
            || !frame.timestamp.is_finite()
            || frame.timestamp < 0.0
            || !crate::gpu::software::rgba_size_matches(frame.rgba.len(), frame.width, frame.height)
        {
            return false;
        }
        let (display_width, display_height) = frame.display_dimensions();
        let Ok(surface) = frame.surface() else { return false; };
        let Some(node) = self.find_webcore_mut(id) else {
            return false;
        };
        let dimensions_changed =
            node.image_width != display_width || node.image_height != display_height;
        (node.image_data_width, node.image_data_height) = surface.dimensions();
        node.image_data = Some(surface.into_pixels());
        node.image_width = display_width;
        node.image_height = display_height;
        node.svg_document = None;
        let pixels = node.image_data.as_ref().unwrap().clone();
        if dimensions_changed {
            crate::dom::mark_layout_dirty(node);
            crate::dom::propagate_dirty_to_root(&mut self.root, id);
        }
        if let Some(state) = self.media_states.get_mut(&id)
            && let Some(startup) = state.startup_presentation.as_mut()
            && startup.pending
        {
            startup.preview = Some((state.seek_revision, pixels));
        }
        self.needs_animation_frame = true;
        true
    }

    pub fn media_queue_video_frames(&mut self, id: u32, frames: Vec<VideoFrame>) -> bool {
        if self.tag_name(id) != Some("video") {
            return false;
        }
        let needs_first_frame = self
            .find_webcore(id)
            .is_some_and(|node| node.image_data.is_none());
        let Some(state) = self.ensure_media_state(id) else {
            return false;
        };
        let gated = state.startup_presentation.as_ref().is_some_and(|startup| startup.pending);
        let needs_first_frame = needs_first_frame || gated && state.startup_presentation
            .as_ref().is_some_and(|startup| startup.preview.is_none());
        if state.pending_video_frames.len() + frames.len() > 8 {
            crate::profile::record_video_backpressure(false, frames.len());
            return false;
        }
        let mut last_timestamp = state
            .pending_video_frames
            .back()
            .map(|frame| frame.timestamp);
        for frame in &frames {
            if frame.width == 0
                || frame.height == 0
                || !frame.timestamp.is_finite()
                || frame.timestamp < 0.0
                || !crate::gpu::software::rgba_size_matches(frame.rgba.len(), frame.width, frame.height)
                || last_timestamp.is_some_and(|last| frame.timestamp < last)
            {
                return false;
            }
            last_timestamp = Some(frame.timestamp);
        }
        let first = frames.first().cloned();
        for frame in frames {
            state.pending_video_frames.push_back(frame);
        }
        if needs_first_frame && let Some(frame) = first {
            if !gated {
                state.current_time = frame.timestamp;
            }
            if !state.paused {
                state.last_tick = Some(Instant::now());
            }
            self.media_present_video_frame(id, frame);
        }
        true
    }

    pub fn media_pause(&mut self, id: u32) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        let mut should_fire = false;
        {
            let state = self.media_states.get_mut(&id).expect("checked above");
            if !state.paused {
                should_fire = true;
            }
            state.paused = true;
            state.last_tick = None;
        }
        if should_fire {
            self.fire_media_event(id, "pause");
        }
        self.sync_media_render_state(id);
        true
    }

    pub fn media_toggle_playback(&mut self, id: u32) -> bool {
        let paused = match self.media_paused(id) {
            Some(value) => value,
            None => return false,
        };
        if paused {
            self.media_play(id)
        } else {
            self.media_pause(id)
        }
    }

    pub fn media_seek_time_for_point(&mut self, id: u32, point: (f32, f32)) -> Option<f32> {
        let duration = self.media_duration(id)?;
        if duration <= 0.0 || !duration.is_finite() {
            return None;
        }
        let node = self.find_webcore(id)?;
        let controls = controls::media_control_layout(node)?;
        if controls.timeline_w <= 8.0 {
            return None;
        }
        let (x, y) = point;
        let in_timeline = x >= controls.timeline_x
            && x <= controls.timeline_x + controls.timeline_w
            && y >= controls.rail_y
            && y <= controls.rail_y + controls.rail_h;
        if !in_timeline {
            return None;
        }
        Some(((x - controls.timeline_x) / controls.timeline_w).clamp(0.0, 1.0) * duration)
    }

    pub(crate) fn media_mute_for_point(&self, id: u32, point: (f32, f32)) -> Option<bool> {
        let node = self.find_webcore(id)?;
        let rect = controls::media_control_layout(node)?.mute_rect?;
        (point.0 >= rect.x && point.0 <= rect.right()
            && point.1 >= rect.y && point.1 <= rect.bottom()).then_some(!node.media_muted)
    }

    pub fn media_set_current_time(&mut self, id: u32, seconds: f32) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        let seconds = seconds.max(0.0);
        {
            let state = self.media_states.get_mut(&id).expect("checked above");
            state.seeking = true;
        }
        self.fire_media_event(id, "seeking");
        {
            let state = self.media_states.get_mut(&id).expect("checked above");
            let duration = state.duration.unwrap_or(f32::INFINITY);
            state.current_time = seconds.min(duration);
            state.seek_revision = state.seek_revision.wrapping_add(1);
            if let Some(startup) = state.startup_presentation.as_mut()
                && startup.pending
            {
                startup.preview = None;
                state.pending_video_frames.clear();
            }
            if crate::profile::media_enabled() {
                eprintln!("media seek node={id} requested={seconds:.3} target={:.3} revision={} paused={}",
                    state.current_time, state.seek_revision, state.paused);
            }
            state.ended = state.duration.is_some_and(|d| state.current_time >= d);
            state.seeking = false;
            if !state.paused {
                state.last_tick = Some(Instant::now());
            }
        }
        self.sync_media_render_state(id);
        self.fire_media_event(id, "timeupdate");
        self.fire_media_event(id, "seeked");
        true
    }

    pub fn media_set_volume(&mut self, id: u32, volume: f32) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        let state = self.media_states.get_mut(&id).expect("checked above");
        let next = volume.clamp(0.0, 1.0);
        if (state.volume - next).abs() <= f32::EPSILON {
            return true;
        }
        state.volume = next;
        self.fire_media_event(id, "volumechange");
        true
    }

    pub fn media_set_muted(&mut self, id: u32, muted: bool) -> bool {
        if self.ensure_media_state(id).is_none() {
            return false;
        }
        let state = self.media_states.get_mut(&id).expect("checked above");
        if state.muted == muted {
            return true;
        }
        state.muted = muted;
        self.sync_media_render_state(id);
        self.fire_media_event(id, "volumechange");
        true
    }

    pub fn tick_media(&mut self, now: Instant) -> bool {
        self.tick_media_with_frames(now).0
    }

    pub(crate) fn tick_media_with_frames(&mut self, now: Instant) -> (bool, Vec<u32>) {
        self.tick_media_with_external_clocks(now, &[])
    }

    pub(crate) fn tick_media_with_external_clocks(&mut self, now: Instant, clocks: &[(u32, f32)]) -> (bool, Vec<u32>) {
        let (running, presented, _, _) = self.tick_media_with_pixels_inner(now, clocks, false);
        (running, presented)
    }

    pub(crate) fn tick_media_with_external_clocks_and_pixels(
        &mut self, now: Instant, clocks: &[(u32, f32)],
    ) -> (bool, Vec<u32>, Vec<crate::renderer::CommittedPixelUpdate>, bool) {
        self.tick_media_with_pixels_inner(now, clocks, true)
    }

    fn tick_media_with_pixels_inner(
        &mut self, now: Instant, clocks: &[(u32, f32)], capture: bool,
    ) -> (bool, Vec<u32>, Vec<crate::renderer::CommittedPixelUpdate>, bool) {
        static TRACE_START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
        let trace_start = TRACE_START.get_or_init(|| {
            std::env::var_os("WEBCORE_TRACE_VIDEO_DELIVERY").map(|_| Instant::now())
        });
        let ids: Vec<u32> = self.media_states.keys().copied().collect();
        let mut events = Vec::<(u32, &'static str)>::new();
        let mut sync_ids = Vec::<u32>::new();
        let mut video_frames = Vec::<(u32, VideoFrame)>::new();
        let mut any_playing = false;

        for id in ids {
            let should_loop = self.media_loop(id).unwrap_or(false);
            let is_video = self.tag_name(id) == Some("video");
            let Some(state) = self.media_states.get_mut(&id) else {
                continue;
            };
            if state.paused || state.ended {
                continue;
            }
            if state.startup_presentation.as_ref().is_some_and(|startup| startup.pending) {
                state.last_tick = Some(now);
                any_playing = true;
                continue;
            }
            let external_time = clocks.iter().find(|(node_id, time)| *node_id == id && time.is_finite())
                .map(|(_, time)| *time);
            if let Some(time) = external_time { state.current_time = time.max(0.0); }
            let device_reached_end = !should_loop && external_time.is_some_and(|time|
                state.duration.is_some_and(|duration| time >= duration));
            if is_video && state.pending_video_frames.is_empty() && !device_reached_end {
                state.last_tick = Some(now);
                any_playing = true;
                continue;
            }
            let Some(last) = state.last_tick.replace(now) else {
                continue;
            };
            let dt = now.duration_since(last).as_secs_f32() * state.playback_rate;
            if external_time.is_none() && dt <= 0.0 {
                any_playing = true;
                continue;
            }
            if external_time.is_none() { state.current_time = (state.current_time + dt).max(0.0); }
            let mut latest = None;
            while state
                .pending_video_frames
                .front()
                .is_some_and(|frame| frame.timestamp <= state.current_time)
            {
                latest = state.pending_video_frames.pop_front();
            }
            if let Some(frame) = latest {
                if let Some(start) = trace_start {
                    eprintln!("video presentation node={id} wall={:.3} pts={:.3} clock={:.3} queued={}",
                        now.saturating_duration_since(*start).as_secs_f64(), frame.timestamp,
                        state.current_time, state.pending_video_frames.len());
                }
                video_frames.push((id, frame));
            }
            events.push((id, "timeupdate"));
            if let Some(duration) = state.duration {
                if state.current_time >= duration {
                    if should_loop && duration > 0.0 && !is_video {
                        state.current_time = 0.0;
                        events.push((id, "timeupdate"));
                    } else if !should_loop {
                        state.current_time = duration;
                        state.ended = true;
                        state.paused = true;
                        state.last_tick = None;
                        events.push((id, "ended"));
                        sync_ids.push(id);
                        continue;
                    }
                }
            }
            any_playing = true;
            sync_ids.push(id);
        }

        sync_ids.sort_unstable();
        sync_ids.dedup();
        for id in sync_ids {
            self.sync_media_render_state(id);
        }
        // Preserve the legacy notification contract. The capturing consumer
        // reports only accepted publications, never merely decoded/queued work.
        let mut presented_ids = if capture { Vec::new() }
            else { video_frames.iter().map(|(id, _)| *id).collect() };
        let mut captured = Vec::new();
        let mut complete = true;
        for (id, frame) in video_frames {
            let inline = capture && self.find_webcore(id)
                .is_some_and(|node| !node.external_video_overlay);
            let before = if inline {
                self.find_webcore(id).filter(|node| !node.attributes.contains_key("controls"))
                    .and_then(|node| node.image_data.as_ref().map(|old| (
                        old.clone(), node.style.clone(), node.layout.content_rect,
                        node.layout.border_rect, node.attributes.clone(),
                        [node.image_width, node.image_height, node.image_data_width, node.image_data_height],
                    )))
            } else { None };
            let source = before.as_ref().and_then(|_| self.media_current_src(id));
            if !self.media_present_video_frame(id, frame) { continue; }
            if capture { presented_ids.push(id); }
            if !inline { continue; }
            let Some((old, style, content, border, attrs, sizes)) = before else {
                complete = false;
                continue;
            };
            let Some(new) = self.find_webcore(id).and_then(|node| node.image_data.clone()) else {
                complete = false;
                continue;
            };
            captured.push((id, source, style, content, border, attrs, sizes,
                crate::renderer::CommittedPixelUpdate { old, new, width: sizes[2], height: sizes[3] }));
        }

        for (id, event) in events {
            self.fire_media_event(id, event);
        }
        let mut pixels = Vec::new();
        // Presenting can change the slot (new dimensions, a dropped payload).
        // Media events are queued tasks (HTML §4.8.11), so no handler runs
        // before this batch is consumed; their changes go through the next
        // turn's normal invalidation. Validate the accepted slot before
        // publishing proof.
        for (id, source, style, content, border, attrs, sizes, update) in captured {
            let valid = self.find_webcore(id).is_some_and(|node|
                !node.external_video_overlay && !node.attributes.contains_key("controls")
                    && std::sync::Arc::ptr_eq(&style, &node.style)
                    && content == node.layout.content_rect && border == node.layout.border_rect
                    && attrs == node.attributes
                    && sizes == [node.image_width, node.image_height, node.image_data_width, node.image_data_height]
                    && node.image_data.as_ref().is_some_and(|new| std::sync::Arc::ptr_eq(new, &update.new)))
                && source == self.media_current_src(id);
            if valid { pixels.push(update); } else { complete = false; }
        }
        if any_playing {
            self.needs_animation_frame = true;
        }
        (any_playing, presented_ids, pixels, complete)
    }

    fn ensure_media_state(&mut self, id: u32) -> Option<&mut MediaElementState> {
        if !self.is_media_element(id) {
            return None;
        }
        let duration = self.media_duration_from_markup(id);
        let has_source = self.media_has_source(id);
        let muted = self.media_bool_attr(id, "muted").unwrap_or(false);
        let state = self
            .media_states
            .entry(id)
            .or_insert_with(|| MediaElementState {
                muted,
                ..MediaElementState::default()
            });
        if !state.metadata_loaded {
            state.duration = duration;
            state.network_state = if has_source {
                MEDIA_NETWORK_IDLE
            } else {
                MEDIA_NETWORK_NO_SOURCE
            };
        }
        Some(state)
    }

    fn media_has_source(&self, id: u32) -> bool {
        self.media_current_src(id)
            .map(|src| !src.is_empty())
            .unwrap_or(false)
    }

    fn sync_media_render_state(&mut self, id: u32) {
        let Some(state) = self.media_states.get(&id).cloned() else {
            return;
        };
        let mut selector_state_changed = false;
        if let Some(node) = self.find_webcore_mut(id) {
            selector_state_changed = node.media_paused != state.paused
                || node.media_ended != state.ended
                || node.media_seeking != state.seeking
                || node.media_muted != state.muted
                || node.media_buffering != state.buffering();
            node.media_current_time = if node.attributes.contains_key("loop") {
                state
                    .duration
                    .filter(|duration| *duration > 0.0)
                    .map(|duration| state.current_time % duration)
                    .unwrap_or(state.current_time)
            } else {
                state.current_time
            };
            node.media_duration = state.duration;
            node.media_paused = state.paused;
            node.media_ended = state.ended;
            node.media_seeking = state.seeking;
            node.media_muted = state.muted;
            node.media_buffering = state.buffering();
            if selector_state_changed {
                node.cascade_dirty = true;
            }
        }
        if selector_state_changed {
            self.style_dirty = true;
        }
    }

    fn media_duration_from_markup(&self, id: u32) -> Option<f32> {
        let node = self.find_webcore(id)?;
        for key in ["data-duration", "duration"] {
            if let Some(value) = node.attributes.get(key) {
                if let Ok(seconds) = value.trim().parse::<f32>() {
                    if seconds.is_finite() && seconds >= 0.0 {
                        return Some(seconds);
                    }
                }
            }
        }
        None
    }

    /// HTML §4.8.11: media events are fired by "queue a media element
    /// task"; state changes are synchronous, the event waits for the next
    /// event-loop turn (`Document::run_queued_tasks`).
    fn fire_media_event(&mut self, id: u32, event_type: &'static str) {
        self.queue_element_task(crate::types::task_queue::TaskSource::MediaElement, id, event_type);
    }

    pub(crate) fn dispatch_media_event_now(&mut self, id: u32, event_type: &'static str) {
        self.svg_trigger_event_from_dom_id(id, event_type);
        let mut event = crate::dom::events::DomEvent::new(event_type, id);
        self.dispatch_dom_event(&mut event);
    }

    fn media_bool_attr(&self, id: u32, name: &str) -> Option<bool> {
        if !self.is_media_element(id) {
            return None;
        }
        Some(self.get_attribute(id, name).is_some())
    }
}

#[cfg(test)]
mod inline_video_pixel_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn pixels(timestamp: f32, color: [u8; 4]) -> VideoFrame {
        VideoFrame { presentation_size: None, width: 2, height: 2,
            rgba: Arc::new(color.repeat(4)), timestamp }
    }

    fn fixture() -> (Document, u32, Instant, Arc<Vec<u8>>) {
        let mut doc = crate::html::parse_html("<video id=clip src='test:synthetic' preload=none></video>");
        let id = doc.get_element_by_id("clip").unwrap();
        let first = pixels(0.0, [200, 30, 60, 255]);
        let old = first.rgba.clone();
        assert!(doc.media_present_video_frame(id, first));
        assert!(doc.media_play(id));
        let now = Instant::now();
        doc.media_states.get_mut(&id).unwrap().last_tick = Some(now);
        (doc, id, now, old)
    }

    #[test]
    fn inline_video_pixels_capture_only_accepted_presentations_not_queued_frames() {
        let (mut doc, id, now, old) = fixture();
        let next = pixels(1.0, [20, 70, 230, 130]);
        let new = next.rgba.clone();
        assert!(doc.media_queue_video_frames(id, vec![next]));
        assert!(Arc::ptr_eq(doc.find_webcore(id).unwrap().image_data.as_ref().unwrap(), &old));
        let (running, presented, updates, complete) = doc.tick_media_with_external_clocks_and_pixels(
            now + Duration::from_millis(10), &[(id, 0.5)]);
        assert!(running && complete);
        assert!(presented.is_empty() && updates.is_empty());
        assert!(Arc::ptr_eq(doc.find_webcore(id).unwrap().image_data.as_ref().unwrap(), &old));

        let (_, presented, updates, complete) = doc.tick_media_with_external_clocks_and_pixels(
            now + Duration::from_millis(20), &[(id, 1.0)]);
        assert!(complete);
        assert_eq!(presented, vec![id]);
        assert_eq!(updates.len(), 1);
        assert!(Arc::ptr_eq(&updates[0].old, &old) && Arc::ptr_eq(&updates[0].new, &new));
        assert_eq!((updates[0].width, updates[0].height), (2, 2));

        let mut rejected = pixels(1.1, [30, 180, 40, 255]);
        rejected.rgba = Arc::new(vec![0; 3]);
        doc.media_states.get_mut(&id).unwrap().pending_video_frames.push_back(rejected.clone());
        let (_, presented, updates, complete) = doc.tick_media_with_external_clocks_and_pixels(
            now + Duration::from_millis(30), &[(id, 1.1)]);
        assert!(complete && presented.is_empty() && updates.is_empty());
        assert!(Arc::ptr_eq(doc.find_webcore(id).unwrap().image_data.as_ref().unwrap(), &new));
        doc.media_states.get_mut(&id).unwrap().pending_video_frames.push_back(rejected);
        let (_, legacy_ids) = doc.tick_media_with_external_clocks(
            now + Duration::from_millis(40), &[(id, 1.1)]);
        assert_eq!(legacy_ids, vec![id], "legacy notification semantics remain unchanged");
    }

    #[test]
    fn inline_video_pixels_first_dimensions_controls_overlay_and_event_changes_fail_closed() {
        // The plain accepted frame, for the event modes below.
        let plain_updates = {
            let (mut doc, id, now, _) = fixture();
            doc.media_states.get_mut(&id).unwrap().pending_video_frames.push_back(pixels(1.0, [20, 70, 230, 255]));
            doc.tick_media_with_external_clocks_and_pixels(now + Duration::from_millis(10), &[(id, 1.0)]).2.len()
        };
        for mode in 0..8 {
            let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (mut doc, id, now, _) = fixture();
            let mut next = pixels(1.0, [20, 70, 230, 255]);
            match mode {
                0 => doc.find_webcore_mut(id).unwrap().image_data = None,
                1 => { next.width = 3; next.presentation_size = Some((2.0, 2.0)); next.rgba = Arc::new(vec![255; 24]); },
                2 => next.presentation_size = Some((3.0, 2.0)),
                3 => { doc.set_attribute(id, "controls", ""); },
                4 => doc.find_webcore_mut(id).unwrap().external_video_overlay = true,
                _ => {
                    let ran = ran.clone();
                    doc.add_event_listener(id, "timeupdate", Box::new(move |_, doc| {
                        ran.store(true, std::sync::atomic::Ordering::Relaxed);
                        match mode {
                            5 => { doc.set_attribute(id, "src", "test:replacement"); },
                            6 => { doc.set_attribute(id, "style", "opacity:.5"); },
                            _ => { assert!(doc.media_present_video_frame(id, pixels(1.0, [30, 180, 40, 255]))); }
                        }
                    }), Default::default());
                }
            }
            // Direct insertion models the accepted presentation, not queue's
            // first-frame preview publication (which intentionally stays cold).
            doc.media_states.get_mut(&id).unwrap().pending_video_frames.push_back(next);
            let (_, presented, updates, complete) = doc.tick_media_with_external_clocks_and_pixels(
                now + Duration::from_millis(10), &[(id, 1.0)]);
            assert_eq!(presented, vec![id], "accepted frame mode={mode}");
            if mode >= 5 {
                // `timeupdate` is a queued media element task (HTML
                // §4.8.11): no listener runs inside the tick, so the batch
                // is the plain frame's; the listener runs on the next turn.
                assert!(!ran.load(std::sync::atomic::Ordering::Relaxed), "mode={mode}");
                assert_eq!(updates.len(), plain_updates, "mode={mode}");
                doc.run_queued_tasks();
                assert!(ran.load(std::sync::atomic::Ordering::Relaxed), "mode={mode}");
                continue;
            }
            assert!(updates.is_empty(), "unproven payload mode={mode}");
            assert_eq!(complete, mode == 4, "external overlays are outside the inline batch; mode={mode}");
        }
    }
}
