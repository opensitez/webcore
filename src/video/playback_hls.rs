//! HLS transport download/demux and independently scheduled codec workers.

use super::{Control, PcmSender, PendingAudioClock, VideoUpdate, POLL, parallel};
use super::hls_source::HlsSource;
use std::io::Read;
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc};
use webmedia::video::mpeg_ts::{ElementaryPacket, StreamKind, TransportStream};
use webmedia::video::transport_media::{TransportAudioDecoder, TransportVideoDecoder, independent_h264_packet};

#[derive(Default)]
struct Timeline {
    origin: Option<u64>,
    base: u64,
    reference: Option<i64>,
}

impl Timeline {
    fn reset(&mut self, seconds: f64) {
        self.origin = None;
        self.reference = None;
        self.base = (seconds.max(0.0) * 90_000.0).round() as u64;
    }

    fn normalize(&mut self, packet: &mut ElementaryPacket) -> Result<(), String> {
        const WRAP: i64 = 1 << 33;
        let Some(first) = packet.dts.or(packet.pts) else { return Ok(()); };
        let origin = *self.origin.get_or_insert(first);
        let relative = |raw: u64, reference: i64| -> Result<i64, String> {
            if raw >= WRAP as u64 { return Err("invalid HLS timestamp".into()); }
            let mut value = raw as i64 - origin as i64;
            value += ((reference - value + WRAP / 2).div_euclid(WRAP)) * WRAP;
            Ok(value)
        };
        let reference = relative(first, self.reference.unwrap_or(0))?;
        self.reference = Some(reference);
        for timestamp in [&mut packet.pts, &mut packet.dts] {
            if let Some(raw) = *timestamp {
                let value = relative(raw, reference)?;
                *timestamp = Some(self.base.checked_add_signed(value).unwrap_or(0));
            }
        }
        Ok(())
    }
}

struct Encoded {
    packet: ElementaryPacket,
    _reservation: parallel::Reservation,
}

fn audio_worker(control: &Control, pcm: &PcmSender, generation: u64, stop: &AtomicBool,
    rx: mpsc::Receiver<Encoded>, pending_clock: &PendingAudioClock<'_>)
{
    let mut decoder = TransportAudioDecoder::new();
    while parallel::active(control, generation, stop) {
        let packet = match rx.recv_timeout(POLL) {
            Ok(packet) => packet,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let samples = match decoder.push(&packet.packet) {
            Ok(samples) => samples,
            Err(error) => {
                eprintln!("HLS audio decode failed: {error:?}");
                parallel::disable_audio(control, generation);
                pending_clock.release();
                return;
            }
        };
        for sample in samples {
            if let webmedia::video::MediaSample::Audio { timestamp_ns, samples } = sample {
                let timestamp = timestamp_ns as f64 / 1e9;
                let end = timestamp + samples.samples.len() as f64
                    / f64::from(samples.channels) / f64::from(samples.sample_rate);
                if !parallel::send_pcm(pcm, generation, timestamp, samples, stop) { return; }
                pending_clock.handoff(end);
            }
        }
    }
    if let Err(error) = decoder.finish() {
        eprintln!("HLS audio finish failed: {error:?}");
    }
    pending_clock.release();
}

fn video_worker(control: &Control, generation: u64, stop: &AtomicBool,
    rx: mpsc::Receiver<Encoded>, duration: Option<f32>,
    emit: &mut (impl FnMut(VideoUpdate, &AtomicBool) -> bool + Send))
{
    let mut decoder = TransportVideoDecoder::new();
    let mut metadata_sent = false;
    let mut first = true;
    let mut finishing = false;
    let seek_time = f32::from_bits(control.time.load(Ordering::Acquire));
    let mut catch_up = false;
    while parallel::active(control, generation, stop) {
        let result = match rx.recv_timeout(POLL) {
            Ok(mut encoded) => {
                if !control.paused() && encoded.packet.pts.is_some_and(|pts|
                    pts as f64 / 90_000.0 < f64::from(control.time()) - 1.0) {
                    catch_up = true;
                }
                if catch_up {
                    if !independent_h264_packet(&encoded.packet).unwrap_or(false) { continue; }
                    encoded.packet.discontinuity = true;
                    catch_up = false;
                }
                decoder.push(&encoded.packet)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                finishing = true;
                decoder.finish()
            }
        };
        if !metadata_sent && let Some(mut metadata) = decoder.metadata() {
            metadata.duration = duration;
            if !emit(VideoUpdate::Metadata(metadata), stop) { stop.store(true, Ordering::Release); return; }
            metadata_sent = true;
        }
        let frames = match result {
            Ok(frames) => frames,
            Err(error) => {
                eprintln!("HLS video decode failed: {error:?}");
                // Keep independent audio delivery alive; release queued byte reservations.
                while parallel::active(control, generation, stop) {
                    match rx.recv_timeout(POLL) {
                        Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {},
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                return;
            }
        };
        for frame in frames {
            if frame.timestamp < seek_time { continue; }
            while super::video_frame_needs_pacing(control, first, frame.timestamp)
                && parallel::active(control, generation, stop) {
                std::thread::sleep(POLL);
            }
            if !parallel::active(control, generation, stop) { return; }
            if !emit(VideoUpdate::Frame { generation, frame }, stop) {
                stop.store(true, Ordering::Release);
                return;
            }
            first = false;
        }
        if finishing { return; }
    }
}

pub(super) fn decode_hls(control: Arc<Control>, pcm: PcmSender, url: &str,
    mut emit: impl FnMut(VideoUpdate, &AtomicBool) -> bool + Send)
{
    let mut loop_offset = 0.0;
    while !control.cancelled() {
        let generation = control.generation();
        let stop = AtomicBool::new(false);
        let pending_clock = PendingAudioClock::new(&control, generation);
        pending_clock.pin();
        let mut source = match HlsSource::open(url, &control, generation, &stop) {
            Ok(source) => source,
            Err(error) => {
                if control.generation() != generation { loop_offset = 0.0; continue; }
                if !control.cancelled() { eprintln!("HLS playlist failed: {error}"); }
                return;
            }
        };
        let duration = source.duration();
        let seek = f64::from(f32::from_bits(control.time.load(Ordering::Acquire)));
        let offset = source.seek((seek - loop_offset).max(0.0)) + loop_offset;
        let mut timeline = Timeline::default();
        timeline.reset(offset);
        let total = Arc::new(AtomicUsize::new(0));
        let (audio_tx, audio_rx) = mpsc::sync_channel(128);
        let (video_tx, video_rx) = mpsc::sync_channel(256);
        let completed = std::thread::scope(|scope| {
            scope.spawn(|| audio_worker(&control, &pcm, generation, &stop, audio_rx, &pending_clock));
            scope.spawn(|| video_worker(&control, generation, &stop, video_rx, duration, &mut emit));
            let mut demux = TransportStream::new();
            let mut segment_offset = offset;
            let mut audio_failed = false;
            let mut video_catch_up = false;
            let mut reset_tracks = [false; 2];
            let mut bytes = [0; 32 * 1024];
            let mut dispatch = |mut packets: Vec<ElementaryPacket>, timeline: &mut Timeline,
                reset_tracks: &mut [bool; 2]| -> Result<bool, String> {
                for packet in &mut packets {
                    timeline.normalize(packet)?;
                    let track = usize::from(packet.kind == StreamKind::Aac);
                    if reset_tracks[track] { packet.discontinuity = true; reset_tracks[track] = false; }
                }
                for mut packet in packets {
                    if !parallel::active(&control, generation, &stop) { return Ok(false); }
                    if packet.kind == StreamKind::Aac && audio_failed { continue; }
                    if packet.kind == StreamKind::H264 && video_catch_up {
                        if !independent_h264_packet(&packet).unwrap_or(false) { continue; }
                        packet.discontinuity = true;
                    }
                    let reservation = loop {
                        if let Some(reservation) = parallel::Reservation::acquire(&total, packet.data.capacity() + 128) { break Some(reservation); }
                        if packet.kind == StreamKind::H264 { video_catch_up = true; break None; }
                        if !parallel::active(&control, generation, &stop) { return Ok(false); }
                        std::thread::sleep(POLL);
                    };
                    let Some(reservation) = reservation else { continue; };
                    let encoded = Encoded { packet, _reservation: reservation };
                    match encoded.packet.kind {
                        StreamKind::Aac if !audio_failed => {
                            if !parallel::send(&audio_tx, encoded, &control, generation, &stop) {
                                if !parallel::active(&control, generation, &stop) { return Ok(false); }
                                audio_failed = true;
                                parallel::disable_audio(&control, generation);
                                pending_clock.release();
                            }
                        }
                        StreamKind::Aac => {},
                        StreamKind::H264 => {
                            match video_tx.try_send(encoded) {
                                Ok(()) => video_catch_up = false,
                                Err(mpsc::TrySendError::Full(_)) => video_catch_up = true,
                                Err(mpsc::TrySendError::Disconnected(_)) => return Ok(false),
                            }
                        }
                    }
                }
                Ok(true)
            };
            let result = (|| -> Result<bool, String> {
                while let Some(mut segment) = source.next(&control, generation, &stop)? {
                    if segment.discontinuity {
                        demux.reset();
                        timeline.reset(segment_offset);
                        reset_tracks = [true; 2];
                    }
                    loop {
                        if !parallel::active(&control, generation, &stop) { return Ok(false); }
                        let count = segment.reader.read(&mut bytes).map_err(|error| error.to_string())?;
                        if count == 0 { break; }
                        let packets = demux.push(&bytes[..count]).map_err(|error| format!("{error:?}"))?;
                        if demux.program_number().is_some() && !demux.streams().any(|(_, kind)| kind == StreamKind::Aac) {
                            parallel::disable_audio(&control, generation);
                            pending_clock.release();
                        }
                        if !dispatch(packets, &mut timeline, &mut reset_tracks)? { return Ok(false); }
                    }
                    if !dispatch(demux.finish_segment().map_err(|error| format!("{error:?}"))?, &mut timeline, &mut reset_tracks)? { return Ok(false); }
                    segment_offset += segment.duration;
                }
                Ok(parallel::active(&control, generation, &stop))
            })();
            drop(dispatch);
            if let Err(error) = &result {
                eprintln!("HLS stream failed: {error}");
                stop.store(true, Ordering::Release);
            }
            drop(audio_tx);
            drop(video_tx);
            result.unwrap_or(false)
        });
        if control.generation() != generation { loop_offset = 0.0; continue; }
        if !completed || control.cancelled() { return; }
        let Some(duration) = duration else { return; };
        while control.time() < loop_offset as f32 + duration && !control.cancelled()
            && control.generation() == generation { std::thread::sleep(POLL); }
        if control.generation() != generation { loop_offset = 0.0; continue; }
        if !control.looping() { return; }
        loop_offset += f64::from(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Playback;
    use std::sync::atomic::{AtomicU32, AtomicU64};
    use std::time::{Duration, Instant};

    // No output thread or native device: the test consumes the bounded PCM queue.
    fn playback() -> (Playback, PcmSender, mpsc::Receiver<super::super::Packet>) {
        let control = Arc::new(Control {
            cancelled: AtomicBool::new(false), paused: AtomicBool::new(false),
            looping: AtomicBool::new(false), volume: AtomicU32::new(0.0f32.to_bits()),
            time: AtomicU32::new(0.0f32.to_bits()), rate: AtomicU32::new(0.0f32.to_bits()),
            origin: Instant::now(), anchor_ns: AtomicU64::new(0), generation: AtomicU64::new(0),
            completed: AtomicU64::new(0), audio_clock: AtomicU64::new(u64::from(f32::NAN.to_bits())),
            audio_disabled: AtomicBool::new(false),
            video_visible: AtomicBool::new(true),
        });
        let (tx, rx) = mpsc::sync_channel(8);
        (Playback { control: control.clone(), last_seek_revision: 0, last_rate: 0.0 },
            PcmSender { control, tx }, rx)
    }

    #[test]
    fn full_hls_encoded_queue_releases_reservations_on_seek_cancel_and_stop() {
        for reason in 0..3 {
            let (mut playback, _pcm, _pcm_rx) = playback();
            let control = playback.control.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let total = Arc::new(AtomicUsize::new(0));
            let encoded = || Encoded {
                packet: ElementaryPacket { pid: 256, kind: StreamKind::H264,
                    pts: Some(0), dts: Some(0), discontinuity: false, data: vec![0; 16] },
                _reservation: parallel::Reservation::acquire(&total, 144).unwrap(),
            };
            let (tx, rx) = mpsc::sync_channel(1);
            tx.try_send(encoded()).ok().unwrap();
            let pending = encoded();
            let worker_control = control.clone();
            let worker_stop = stop.clone();
            let (started_tx, started_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                let sent = parallel::send(&tx, pending, &worker_control, 0, &worker_stop);
                done_tx.send(sent).unwrap();
            });
            started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(matches!(done_rx.recv_timeout(POLL * 4), Err(mpsc::RecvTimeoutError::Timeout)));
            assert_eq!(total.load(Ordering::Acquire), 288);
            match reason {
                0 => { assert!(playback.update(6.0, false, true, 0.0, false, 0.0, 1)); }
                1 => drop(playback),
                _ => stop.store(true, Ordering::Release),
            }
            let result = done_rx.recv_timeout(Duration::from_secs(1));
            // Disconnect even on failure, so a broken cancellation check cannot hang a join.
            drop(rx);
            worker.join().unwrap();
            assert_eq!(result.unwrap(), false, "termination reason {reason}");
            assert_eq!(total.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn full_hls_pcm_queue_interrupts_local_pass_failure_without_a_device() {
        let (playback, pcm, pcm_rx) = playback();
        let samples = || super::super::AudioSamples {
            sample_rate: 48_000, channels: 1, samples: vec![0.25; 960],
        };
        for index in 0..8 {
            assert!(pcm.send(0, f64::from(index) * 0.02, samples()));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let sent = parallel::send_pcm(&pcm, 0, 0.16, samples(), &worker_stop);
            done_tx.send(sent).unwrap();
        });
        assert!(matches!(done_rx.recv_timeout(POLL * 4), Err(mpsc::RecvTimeoutError::Timeout)));
        stop.store(true, Ordering::Release);
        let result = done_rx.recv_timeout(Duration::from_secs(1));
        // The pass-local stop must suffice while playback itself remains active.
        assert!(!playback.control.cancelled());
        assert_eq!(playback.control.generation(), 0);
        let queued: Vec<_> = pcm_rx.try_iter().collect();
        drop(pcm_rx);
        worker.join().unwrap();
        assert!(!result.unwrap(), "local failure did not interrupt PCM backpressure");
        assert_eq!(queued.len(), 8);
        assert!(queued.iter().all(|packet| packet.timestamp < 0.16));
    }

    #[test]
    fn idle_hls_codec_workers_exit_on_seek_and_playback_drop() {
        for seek in [true, false] {
            let (mut playback, pcm, _pcm_rx) = playback();
            let control = playback.control.clone();
            let worker_control = control.clone();
            let (audio_tx, audio_rx) = mpsc::sync_channel(1);
            let (video_tx, video_rx) = mpsc::sync_channel(1);
            let (done_tx, done_rx) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let stop = AtomicBool::new(false);
                let clock = PendingAudioClock::new(&worker_control, 0);
                clock.pin();
                std::thread::scope(|scope| {
                    scope.spawn(|| audio_worker(&worker_control, &pcm, 0, &stop, audio_rx, &clock));
                    scope.spawn(|| video_worker(&worker_control, 0, &stop, video_rx, None,
                        &mut |_, _| panic!("empty codec queue emitted an update")));
                });
                done_tx.send(()).unwrap();
            });
            assert!(matches!(done_rx.recv_timeout(POLL * 4), Err(mpsc::RecvTimeoutError::Timeout)));
            if seek { playback.update(6.0, false, true, 0.0, false, 0.0, 1); }
            else { drop(playback); }
            let result = done_rx.recv_timeout(Duration::from_secs(1));
            drop((audio_tx, video_tx));
            worker.join().unwrap();
            result.expect("idle HLS codec workers did not abandon the old pass");
            assert!(control.audio_time().is_none(), "provisional clock leaked after pass exit");
        }
    }

    #[test]
    #[ignore = "set WEBCORE_HLS_FIXTURE to a muxed H.264/AAC .m3u8 URL; no native audio device"]
    fn bounded_hls_video_delivery_preserves_pcm_then_abandons_seek_and_cancels() {
        let url = std::env::var("WEBCORE_HLS_FIXTURE").expect("WEBCORE_HLS_FIXTURE playlist URL");
        let (mut playback, pcm, pcm_rx) = playback();
        let control = playback.control.clone();
        let blocked = Arc::new(AtomicU64::new(0));
        let abandoned = Arc::new(AtomicBool::new(false));
        let worker_control = control.clone();
        let worker_blocked = blocked.clone();
        let worker_abandoned = abandoned.clone();
        let (video_tx, video_rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            decode_hls(worker_control.clone(), pcm, &url, |mut update, stop| {
                if matches!(update, VideoUpdate::Metadata(_)) { return true; }
                loop {
                    if worker_control.cancelled() || stop.load(Ordering::Acquire) { return false; }
                    let VideoUpdate::Frame { generation, .. } = &update else { unreachable!() };
                    if *generation != worker_control.generation() {
                        worker_abandoned.store(true, Ordering::Release);
                        return true;
                    }
                    match video_tx.try_send(update) {
                        Ok(()) => return true,
                        Err(mpsc::TrySendError::Full(value)) => {
                            let VideoUpdate::Frame { generation, .. } = &value else { unreachable!() };
                            worker_blocked.store(*generation + 1, Ordering::Release);
                            update = value;
                            std::thread::sleep(POLL);
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => return false,
                    }
                }
            });
            let _ = done_tx.send(());
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut delivered = 0;
        let mut nonzero = false;
        while Instant::now() < deadline && delivered < 12 {
            if let Ok(packet) = pcm_rx.recv_timeout(POLL) {
                let end = packet.timestamp + packet.samples.samples.len() as f64
                    / f64::from(packet.samples.channels) / f64::from(packet.samples.sample_rate);
                control.publish_audio_time(packet.generation, end);
                if blocked.load(Ordering::Acquire) == 1 {
                    delivered += 1;
                    nonzero |= packet.samples.samples.iter().any(|value| value.abs() > 0.0001);
                }
            }
        }
        playback.update(6.0, false, true, 0.0, false, 0.0, 1);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut new_picture = false;
        while Instant::now() < deadline && !new_picture {
            if let Ok(packet) = pcm_rx.recv_timeout(POLL) {
                if packet.generation == 1 {
                    let end = packet.timestamp + packet.samples.samples.len() as f64
                        / f64::from(packet.samples.channels) / f64::from(packet.samples.sample_rate);
                    control.publish_audio_time(1, end.max(6.0));
                }
            }
            if let Ok(VideoUpdate::Frame { generation, .. }) = video_rx.try_recv() {
                new_picture = generation == 1;
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && blocked.load(Ordering::Acquire) != 2 {
            let _ = pcm_rx.recv_timeout(POLL);
        }
        let blocked_after_seek = blocked.load(Ordering::Acquire) == 2;
        let start = Instant::now();
        drop(playback);
        let drop_elapsed = start.elapsed();
        let result = done_rx.recv_timeout(Duration::from_secs(2));
        drop((pcm_rx, video_rx));
        if result.is_ok() { worker.join().unwrap(); }
        assert!(delivered >= 12 && nonzero, "PCM stopped behind bounded video delivery: {delivered} packets");
        assert!(abandoned.load(Ordering::Acquire), "seek did not abandon the blocked old picture");
        assert!(new_picture && blocked_after_seek, "new generation did not resume bounded picture delivery");
        assert!(drop_elapsed < Duration::from_millis(250), "Playback drop waited for worker teardown");
        result.expect("HLS workers did not cancel with both output queues held");
    }

    #[test]
    fn shared_transport_timeline_preserves_track_offset_reordering_and_wrap() {
        let wrap = 1u64 << 33;
        let mut timeline = Timeline::default();
        let packet = |pts, dts| ElementaryPacket { pid: 256, kind: StreamKind::H264,
            pts: Some(pts), dts: Some(dts), discontinuity: false, data: vec![] };
        let mut first = packet(wrap - 1000, wrap - 2000);
        timeline.normalize(&mut first).unwrap();
        assert_eq!((first.pts, first.dts), (Some(1000), Some(0)));
        let mut audio = packet(500, 500);
        timeline.normalize(&mut audio).unwrap();
        assert_eq!(audio.pts, Some(2500));
        let mut reordered = packet(wrap - 500, 1000);
        timeline.normalize(&mut reordered).unwrap();
        assert_eq!((reordered.pts, reordered.dts), (Some(1500), Some(3000)));
        timeline.reset(10.0);
        let mut restarted = packet(90_000, 90_000);
        timeline.normalize(&mut restarted).unwrap();
        assert_eq!(restarted.pts, Some(900_000));
    }
}
