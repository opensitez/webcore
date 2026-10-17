//! Container-independent audio streaming over the common PCM output and clock.

use super::{Control, PcmSender, PendingAudioClock, VideoUpdate, AUDIO_LEAD, POLL};
use super::parallel::{active, disable_audio, send_pcm};
use super::super::{MediaSample, StreamingMediaDecoder};
use std::io::Read;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

pub(super) fn decode_audio_stream<D: StreamingMediaDecoder>(
    control: Arc<Control>, pcm: PcmSender,
    mut open: impl FnMut() -> Option<Box<dyn Read + Send>>,
    mut decoder: impl FnMut() -> D,
    mut emit: impl FnMut(VideoUpdate, &AtomicBool) -> bool,
) {
    let mut loop_offset = 0.0f64;
    let mut last_generation = control.generation();
    let mut bytes = [0; 16 * 1024];
    'restart: while !control.cancelled() {
        let generation = control.generation();
        if generation != last_generation { loop_offset = 0.0; }
        last_generation = generation;
        let stop = AtomicBool::new(false);
        let pending_clock = PendingAudioClock::new(&control, generation);
        pending_clock.pin();
        let Some(mut input) = open() else {
            eprintln!("Audio media download failed");
            return;
        };
        let mut decoder = decoder();
        let seek_time = f64::from(f32::from_bits(control.time.load(Ordering::Acquire)));
        let mut metadata = None;
        let mut end_time = 0.0f64;
        let mut input_count = 0;
        loop {
            if !active(&control, generation, &stop) {
                if control.cancelled() { return; }
                continue 'restart;
            }
            let samples = match decoder.push_media(&bytes[..input_count]) {
                Ok(samples) => samples,
                Err(error) => {
                    eprintln!("Audio decode failed: {error:?}");
                    return;
                }
            };
            let current_metadata = decoder.metadata();
            if current_metadata != metadata {
                if let Some(value) = current_metadata.as_ref() {
                    if !emit(VideoUpdate::Metadata(value.clone()), &stop) { return; }
                }
                metadata = current_metadata;
            }
            let emitted_samples = !samples.is_empty();
            for sample in samples {
                let MediaSample::Audio { timestamp_ns, samples } = sample else {
                    eprintln!("Audio stream returned a non-audio sample");
                    return;
                };
                let timestamp = timestamp_ns as f64 / 1e9 + loop_offset;
                if samples.channels == 0 || samples.sample_rate == 0
                    || samples.samples.len() % usize::from(samples.channels) != 0
                    || timestamp_ns < 0
                {
                    eprintln!("Audio stream returned invalid PCM");
                    return;
                }
                let end = timestamp + samples.samples.len() as f64
                    / f64::from(samples.channels) / f64::from(samples.sample_rate);
                end_time = end_time.max(end);
                if end <= seek_time { continue; }
                while timestamp > f64::from(control.time()) + f64::from(AUDIO_LEAD)
                    && active(&control, generation, &stop)
                { std::thread::sleep(POLL); }
                if !active(&control, generation, &stop) { continue 'restart; }
                if control.audio_disabled.load(Ordering::Acquire) { continue; }
                if !send_pcm(&pcm, generation, timestamp, samples, &stop) {
                    if !active(&control, generation, &stop) { continue 'restart; }
                    disable_audio(&control, generation);
                    pending_clock.release();
                } else {
                    pending_clock.handoff(end);
                }
            }
            // Drain bounded decoder output before accepting more input bytes.
            if emitted_samples || decoder.has_buffered_samples() {
                input_count = 0;
                continue;
            }
            let count = match input.read(&mut bytes) {
                Ok(count) => count,
                Err(error) => {
                    if control.generation() != generation { continue 'restart; }
                    eprintln!("Audio media read failed: {error}");
                    return;
                }
            };
            if count == 0 {
                if let Err(error) = decoder.finish() {
                    eprintln!("Audio media truncated: {error:?}");
                    return;
                }
                break;
            }
            input_count = count;
        }
        pending_clock.release();
        if !control.looping() {
            while !control.cancelled() && control.generation() == generation {
                std::thread::sleep(POLL);
            }
            continue;
        }
        let duration = metadata.and_then(|value| value.duration)
            .map(f64::from).filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(end_time - loop_offset);
        if duration <= 0.0 { return; }
        loop_offset += duration;
        while f64::from(control.time()) + f64::from(AUDIO_LEAD) < loop_offset
            && active(&control, generation, &stop)
        { std::thread::sleep(POLL); }
    }
}
