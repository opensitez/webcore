//! Silent tests of the actual playback module; included by its test-only hook.
//! The supplied fixture is a Vorbis derivative, not evidence of Opus playback.

use super::*;
use std::sync::Mutex;

fn frozen_control() -> Arc<Control> {
    Arc::new(Control {
        cancelled: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        looping: AtomicBool::new(false),
        volume: AtomicU32::new(1.0f32.to_bits()),
        time: AtomicU32::new(0.0f32.to_bits()),
        rate: AtomicU32::new(0.0f32.to_bits()),
        origin: Instant::now(),
        anchor_ns: AtomicU64::new(0),
        generation: AtomicU64::new(0),
        completed: AtomicU64::new(0),
        audio_clock: AtomicU64::new(u64::from(f32::NAN.to_bits())),
        audio_disabled: AtomicBool::new(false),
        video_visible: AtomicBool::new(true),
    })
}

fn pcm_wave_fixture(frames: usize) -> Vec<u8> {
    let size = (frames * 2) as u32;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&96_000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    for index in 0..frames {
        bytes.extend_from_slice(&((index % 1024) as i16 - 512).to_le_bytes());
    }
    bytes
}

#[test]
fn actual_wav_playback_delivers_all_pcm_through_shared_queue() {
    let control = frozen_control();
    let bytes: Arc<[u8]> = pcm_wave_fixture(12_000).into();
    let (tx, rx) = mpsc::sync_channel(8);
    let (metadata_tx, metadata_rx) = mpsc::channel();
    let worker_control = control.clone();
    let worker = std::thread::spawn(move || {
        decode_wav(worker_control.clone(), PcmSender { control: worker_control, tx },
            || Some(Box::new(std::io::Cursor::new(bytes.clone()))),
            |update, _| {
                if let VideoUpdate::Metadata(value) = update { metadata_tx.send(value).ok(); }
                true
            });
    });
    let result = (|| {
        let metadata = metadata_rx.recv_timeout(Duration::from_secs(3)).map_err(|e| e.to_string())?;
        if metadata.duration != Some(0.25) { return Err(format!("invalid duration: {metadata:?}")); }
        let mut samples = Vec::new();
        while samples.len() < 12_000 {
            let packet = rx.recv_timeout(Duration::from_secs(3)).map_err(|e| e.to_string())?;
            let end = packet.timestamp + packet.samples.samples.len() as f64 / 48_000.0;
            control.publish_audio_time(packet.generation, end);
            samples.extend(packet.samples.samples);
        }
        for (index, value) in samples.iter().enumerate() {
            let expected = ((index % 1024) as i16 - 512) as f32 / 32768.0;
            if *value != expected { return Err(format!("PCM mismatch at {index}")); }
        }
        Ok(())
    })();
    control.cancelled.store(true, Ordering::Release);
    drop(rx);
    worker.join().unwrap();
    result.unwrap();
}

#[test]
fn actual_wav_seek_restarts_with_current_generation_and_boundary_pcm() {
    let control = frozen_control();
    control.time.store(0.1f32.to_bits(), Ordering::Release);
    let bytes: Arc<[u8]> = pcm_wave_fixture(12_000).into();
    let (tx, rx) = mpsc::sync_channel(8);
    let worker_control = control.clone();
    let worker = std::thread::spawn(move || {
        decode_wav(worker_control.clone(), PcmSender { control: worker_control, tx },
            || Some(Box::new(std::io::Cursor::new(bytes.clone()))), |_, _| true);
    });
    let result = (|| {
        let packet = rx.recv_timeout(Duration::from_secs(3)).map_err(|e| e.to_string())?;
        let end = packet.timestamp + packet.samples.samples.len() as f64 / 48_000.0;
        if packet.generation != 0 || packet.timestamp > 0.1 || end <= 0.1 {
            return Err("seek did not retain the output-trimmable boundary block".to_string());
        }
        control.time.store(0.2f32.to_bits(), Ordering::Release);
        control.generation.store(1, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let packet = rx.recv_timeout(POLL).ok();
            if let Some(packet) = packet.filter(|packet| packet.generation == 1) {
                let end = packet.timestamp + packet.samples.samples.len() as f64 / 48_000.0;
                if packet.timestamp > 0.2 || end <= 0.2 { return Err("new seek boundary is wrong".to_string()); }
                return Ok(());
            }
            if Instant::now() >= deadline { return Err("seek did not interrupt the audio pass".to_string()); }
        }
    })();
    control.cancelled.store(true, Ordering::Release);
    drop(rx);
    worker.join().unwrap();
    result.unwrap();
}

#[test]
fn actual_webm_metadata_pins_requested_clock_before_pcm() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../webmedia/tests/fixtures/vp8-opus-startup.webm");
    let control = startup_control(Duration::from_secs(3));
    control.time.store(1.25f32.to_bits(), Ordering::Release);
    let (pcm_tx, pcm_rx) = mpsc::sync_channel(8);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let worker_control = control.clone();
    let worker = std::thread::spawn(move || {
        decode_webm(
            worker_control.clone(),
            PcmSender { control: worker_control, tx: pcm_tx },
            || Some(Box::new(std::fs::File::open(&path).unwrap()) as Box<dyn std::io::Read + Send>),
            move |update, _stop| {
                if let VideoUpdate::Metadata(metadata) = update {
                    let _ = entered_tx.send(metadata);
                    let _ = release_rx.recv_timeout(Duration::from_secs(3));
                }
                false
            },
        );
    });
    let metadata = entered_rx.recv_timeout(Duration::from_secs(3));
    let pinned = control.audio_time();
    let observed = control.time();
    let no_pcm = pcm_rx.try_recv().is_err();
    control.cancelled.store(true, Ordering::Release);
    let _ = release_tx.send(());
    let joined = worker.join();
    joined.unwrap();
    let metadata = metadata.expect("real fixture metadata before worker dispatch");
    eprintln!("actual metadata: audio={:?}/{:?}, pinned={pinned:?}, clock={observed}, no_pcm={no_pcm}", metadata.sample_rate, metadata.channels);
    assert!(metadata.sample_rate.is_some() && metadata.channels.is_some());
    assert!(no_pcm);
    assert_eq!(pinned, Some(1.25));
    assert_eq!(observed, 1.25);
}

#[test]
fn pending_audio_clock_preserves_handoff_loop_and_newer_seek_ownership() {
    let control = frozen_control();
    let pending = PendingAudioClock::new(&control, 0);
    pending.pin();
    assert_eq!(control.audio_time(), Some(0.0));
    pending.handoff(0.02);
    pending.release();
    assert_eq!(control.audio_time(), Some(0.0), "identical PCM/startup bits must survive handoff");
    control.publish_audio_time(0, 2.0);
    let loop_pass = PendingAudioClock::new(&control, 0);
    loop_pass.pin();
    loop_pass.release();
    assert_eq!(control.audio_time(), Some(2.0), "loop metadata must not rewind a device clock");

    let control = frozen_control();
    control.time.store(1.25f32.to_bits(), Ordering::Release);
    let old = PendingAudioClock::new(&control, 0);
    old.pin();
    old.handoff(0.2);
    old.release();
    assert_eq!(control.audio_time(), None, "preroll before a seek must not claim the clock");
    assert!(!control.audio_disabled.load(Ordering::Acquire));
    old.pin();
    control.generation.store(1, Ordering::Release);
    control.publish_audio_time(1, 3.0);
    old.release();
    let stale = PendingAudioClock::new(&control, 0);
    stale.pin();
    stale.release();
    assert_eq!(control.audio_time(), Some(3.0), "old passes must preserve the newer seek clock");
}

#[test]
fn declared_empty_audio_track_releases_clock_without_pcm_or_disabling_audio() {
    let bytes = include_bytes!("../../../webmedia/tests/fixtures/vp8-empty-opus-track.webm");
    let control = frozen_control();
    let worker_control = control.clone();
    let (pcm_tx, pcm_rx) = mpsc::sync_channel(8);
    let (events_tx, events_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        decode_webm(worker_control.clone(), PcmSender { control: worker_control.clone(), tx: pcm_tx },
            || Some(Box::new(std::io::Cursor::new(bytes.as_slice()))),
            |update, _stop| {
                match update {
                    VideoUpdate::Metadata(metadata) => {
                        let _ = events_tx.send((Some((metadata, worker_control.audio_time())), false));
                    }
                    VideoUpdate::Frame { .. } => { let _ = events_tx.send((None, true)); }
                }
                true
            });
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut metadata = None;
    let mut pictures = 0;
    while Instant::now() < deadline {
        if let Ok((value, picture)) = events_rx.recv_timeout(POLL) {
            if value.is_some() { metadata = value; }
            pictures += usize::from(picture);
        }
        if metadata.is_some() && pictures == 2 && control.audio_time().is_none() { break; }
    }
    let released = control.audio_time().is_none();
    let disabled = control.audio_disabled.load(Ordering::Acquire);
    let no_pcm = pcm_rx.try_recv().is_err();
    control.cancelled.store(true, Ordering::Release);
    drop(pcm_rx);
    worker.join().unwrap();
    let (metadata, pin) = metadata.expect("declared audio metadata");
    assert_eq!((metadata.sample_rate, metadata.channels), (Some(48000), Some(2)));
    assert_eq!(pin, Some(0.0));
    assert_eq!(pictures, 2, "empty audio must not stop actual VP8 pictures");
    assert!(released, "EOS without PCM must release the provisional clock");
    assert!(!disabled, "empty EOS must not permanently disable audio for later seeks");
    assert!(no_pcm, "an empty track must not produce substitute silence");
}

#[test]
fn actual_webm_read_failure_after_audio_discovery_releases_pending_clock() {
    struct FaultReader(std::io::Cursor<Vec<u8>>);
    impl std::io::Read for FaultReader {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            if bytes.is_empty() { return Ok(0); }
            if self.0.position() < self.0.get_ref().len() as u64 { return self.0.read(bytes); }
            Err(std::io::Error::other("injected failure after audio discovery"))
        }
    }
    let bytes = include_bytes!("../../../webmedia/tests/fixtures/vp8-opus-startup.webm");
    let mut stream = webmedia::video::webm::WebmStream::new();
    let mut prefix_end = None;
    for (index, byte) in bytes.iter().enumerate() {
        let packets = stream.push_packets(std::slice::from_ref(byte)).unwrap();
        assert!(packets.is_empty(), "metadata prefix must precede media packets");
        if stream.metadata().is_some_and(|value| value.sample_rate.is_some() && value.channels.is_some()) {
            prefix_end = Some(index + 1);
            break;
        }
    }
    let prefix = bytes[..prefix_end.expect("audio track header")].to_vec();
    let control = frozen_control();
    let worker_control = control.clone();
    let (pcm_tx, pcm_rx) = mpsc::sync_channel(8);
    let (metadata_tx, metadata_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut prefix = Some(prefix);
        decode_webm(worker_control.clone(), PcmSender { control: worker_control.clone(), tx: pcm_tx },
            || prefix.take().map(|bytes| Box::new(FaultReader(std::io::Cursor::new(bytes))) as Box<dyn std::io::Read + Send>),
            |update, _stop| {
                if matches!(update, VideoUpdate::Metadata(_)) {
                    let _ = metadata_tx.send(worker_control.audio_time());
                }
                true
            });
        let _ = done_tx.send(());
    });
    let finished = done_rx.recv_timeout(Duration::from_secs(10)).is_ok();
    let released = control.audio_time().is_none();
    let no_pcm = pcm_rx.try_recv().is_err();
    control.cancelled.store(true, Ordering::Release);
    drop(pcm_rx);
    worker.join().unwrap();
    assert_eq!(metadata_rx.try_recv().unwrap(), Some(0.0));
    assert!(finished, "read failure must exit without external cancellation");
    assert!(released);
    assert!(no_pcm);
    assert!(!control.audio_disabled.load(Ordering::Acquire));
}

#[test]
fn seek_past_audio_endpoint_then_back_restores_real_pcm_and_pictures() {
    let bytes = include_bytes!("../../../webmedia/tests/fixtures/vp8-opus-startup.webm");
    let control = frozen_control();
    control.time.store(1.25f32.to_bits(), Ordering::Release);
    let state = Arc::new(Mutex::new(DeviceState { accelerate: true, ..DeviceState::default() }));
    let (pcm_tx, pcm_rx) = mpsc::sync_channel(8);
    let output_control = control.clone();
    let output_state = state.clone();
    let output = std::thread::spawn(move || run_output(output_control.clone(), pcm_rx,
        |rate, channels| Ok(BoundedOutput {
            control: output_control.clone(), state: output_state.clone(),
            rate, channels: usize::from(channels),
        })));
    let (metadata_tx, metadata_rx) = mpsc::channel();
    let (frames_tx, frames_rx) = mpsc::channel();
    let worker_control = control.clone();
    let worker = std::thread::spawn(move || {
        decode_webm(worker_control.clone(), PcmSender { control: worker_control.clone(), tx: pcm_tx },
            || Some(Box::new(std::io::Cursor::new(bytes.as_slice()))),
            |update, _stop| {
                match update {
                    VideoUpdate::Metadata(_) => { let _ = metadata_tx.send(worker_control.audio_time()); }
                    VideoUpdate::Frame { generation, .. } => { let _ = frames_tx.send(generation); }
                }
                true
            });
    });
    let first_pin = metadata_rx.recv_timeout(Duration::from_secs(10));
    let deadline = Instant::now() + Duration::from_secs(10);
    while control.audio_time().is_some() && Instant::now() < deadline {
        std::thread::sleep(POLL);
    }
    let released = control.audio_time().is_none();
    let disabled = control.audio_disabled.load(Ordering::Acquire);
    let preroll_submitted = !state.lock().unwrap().samples.is_empty();
    control.time.store(0.0f32.to_bits(), Ordering::Release);
    control.generation.fetch_add(1, Ordering::AcqRel);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pictures = 0;
    while Instant::now() < deadline {
        for generation in frames_rx.try_iter() {
            if generation == 1 { pictures += 1; }
        }
        if pictures == 2 && state.lock().unwrap().completed > 0 { break; }
        std::thread::sleep(POLL);
    }
    let restored = control.audio_time().is_some_and(|time| time > 0.0);
    control.cancelled.store(true, Ordering::Release);
    worker.join().unwrap();
    output.join().unwrap().unwrap();
    assert_eq!(first_pin.unwrap(), Some(1.25));
    assert!(released, "seek past the audio endpoint must release startup pacing");
    assert!(!disabled);
    assert!(!preroll_submitted, "pre-seek PCM must not reach the output device");
    assert_eq!(pictures, 2);
    assert!(restored, "seeking back must restore the completion-driven audio clock");
    let state = state.lock().unwrap();
    assert!(state.samples.iter().all(|sample| sample.is_finite()));
    assert!(state.samples.iter().any(|sample| sample.abs() > 1e-6));
}

#[test]
#[ignore = "set WEBCORE_AAC_MP4 to an audiovisual AAC/AVC fixture"]
fn mp4_parallel_startup_delivers_pcm_and_picture_from_one_reader() {
    use std::sync::atomic::AtomicUsize;
    let path = std::env::var("WEBCORE_AAC_MP4").unwrap();
    let control = frozen_control();
    let state = Arc::new(Mutex::new(DeviceState {
        hold: true,
        ..DeviceState::default()
    }));
    let (tx, rx) = mpsc::sync_channel(8);
    let output_control = control.clone();
    let output_state = state.clone();
    let output = std::thread::spawn(move || {
        run_output(output_control.clone(), rx, |rate, channels| {
            Ok(BoundedOutput {
                control: output_control.clone(),
                state: output_state.clone(),
                rate,
                channels: usize::from(channels),
            })
        })
    });
    let opens = Arc::new(AtomicUsize::new(0));
    let decode_opens = opens.clone();
    let decode_control = control.clone();
    let (frames_tx, frames_rx) = mpsc::channel();
    let decode = std::thread::spawn(move || {
        decode_mp4(
            decode_control.clone(),
            PcmSender {
                control: decode_control,
                tx,
            },
            || {
                decode_opens.fetch_add(1, Ordering::AcqRel);
                Some(Box::new(std::fs::File::open(&path).unwrap()) as Box<dyn std::io::Read + Send>)
            },
            |update, _stop| frames_tx.send(update).is_ok(),
        )
    });
    let startup = Instant::now();
    let mut metadata = None;
    let mut first_frame = None;
    while startup.elapsed() < Duration::from_secs(10) {
        if let Ok(update) = frames_rx.recv_timeout(Duration::from_millis(5)) {
            match update {
                VideoUpdate::Metadata(value) => metadata = Some(value),
                VideoUpdate::Frame { frame, .. } => {
                    first_frame.get_or_insert(frame);
                }
            }
        }
        if first_frame.is_some() && !state.lock().unwrap().samples.is_empty() {
            break;
        }
    }
    control.cancelled.store(true, Ordering::Release);
    decode.join().unwrap();
    output.join().unwrap().unwrap();
    assert_eq!(opens.load(Ordering::Acquire), 1);
    let metadata = metadata.expect("MP4 metadata");
    assert_eq!(metadata.sample_rate, Some(44100));
    assert_eq!(metadata.channels, Some(2));
    assert!(
        first_frame.is_some(),
        "video must start while the audio device is held"
    );
    let state = state.lock().unwrap();
    assert!(
        !state.samples.is_empty(),
        "audio must start independently of video"
    );
    assert!(state.samples.iter().all(|s| s.is_finite()));
    assert!(state.samples.iter().any(|s| s.abs() > 1e-6));
    eprintln!(
        "MP4 parallel startup_ms={:.1}, PCM samples={}, one reader",
        startup.elapsed().as_secs_f64() * 1000.0,
        state.samples.len()
    );
}

#[derive(Default)]
struct DeviceState {
    samples: Vec<f32>,
    queued: usize,
    completed: u64,
    submissions: usize,
    blocked: usize,
    resets: usize,
    volume: f32,
    paused: bool,
    hold: bool,
    accelerate: bool,
}

struct BoundedOutput {
    state: Arc<Mutex<DeviceState>>,
    control: Arc<Control>,
    rate: u32,
    channels: usize,
}

impl Output for BoundedOutput {
    fn submit(&mut self, samples: &[f32]) -> Result<usize, PcmOutputError> {
        let mut state = self.state.lock().unwrap();
        if state.queued == 4 {
            state.blocked += 1;
            return Err(PcmOutputError::WouldBlock);
        }
        // Deliberate partial acceptance, always on an interleaved frame boundary.
        let count = samples.len().min(137 * self.channels);
        assert!(count > 0 && count % self.channels == 0);
        state.samples.extend_from_slice(&samples[..count]);
        state.submissions += 1;
        state.queued += 1;
        Ok(count)
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), PcmOutputError> {
        self.state.lock().unwrap().volume = volume;
        Ok(())
    }

    fn set_paused(&mut self, paused: bool) -> Result<(), PcmOutputError> {
        self.state.lock().unwrap().paused = paused;
        Ok(())
    }

    fn wait(&self) {
        let mut state = self.state.lock().unwrap();
        if !state.paused && !state.hold {
            state.queued = 0;
            state.completed = (state.samples.len() / self.channels) as u64;
            if state.accelerate {
                // Device progress drives a frozen test clock, with 40 ms lead
                // protecting packet boundaries from millisecond timestamp rounding.
                let time = (state.completed as f32 / self.rate as f32 - 0.04).max(0.0);
                self.control.time.store(time.to_bits(), Ordering::Release);
            }
        }
        let held = state.hold;
        drop(state);
        if held {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn drained(&self) -> bool {
        self.wait();
        self.state.lock().unwrap().queued == 0
    }

    fn reset(&mut self) -> Result<(), PcmOutputError> {
        let mut state = self.state.lock().unwrap();
        state.queued = 0;
        state.completed = 0;
        state.resets += 1;
        Ok(())
    }

    fn completed_frames(&self) -> u64 {
        self.state.lock().unwrap().completed
    }
}

fn spawn_output(
    control: &Arc<Control>,
    state: &Arc<Mutex<DeviceState>>,
) -> (
    mpsc::SyncSender<Packet>,
    std::thread::JoinHandle<Result<(), PcmOutputError>>,
) {
    let (tx, rx) = mpsc::sync_channel(8);
    let control = control.clone();
    let state = state.clone();
    let worker = std::thread::spawn(move || {
        run_output(control.clone(), rx, |rate, channels| {
            Ok(BoundedOutput {
                state: state.clone(),
                control: control.clone(),
                rate,
                channels: usize::from(channels),
            })
        })
    });
    (tx, worker)
}

fn until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "worker did not reach expected state"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn packet(generation: u64, timestamp: f64, samples: Vec<f32>) -> Packet {
    Packet {
        generation,
        timestamp,
        samples: AudioSamples {
            sample_rate: 48000,
            channels: 2,
            samples,
        },
    }
}

fn handle(control: &Arc<Control>) -> Playback {
    Playback {
        control: control.clone(),
        last_seek_revision: 0,
        last_rate: 1.0,
    }
}

struct FirstSubmitBarrier {
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    completed: Arc<AtomicU64>,
    samples: Arc<Mutex<Vec<f32>>>,
    submitted_frames: u64,
}

impl Output for FirstSubmitBarrier {
    fn submit(&mut self, samples: &[f32]) -> Result<usize, PcmOutputError> {
        assert_eq!(self.submitted_frames, 0);
        self.entered
            .send(())
            .map_err(|_| PcmOutputError::InvalidData)?;
        self.release
            .recv()
            .map_err(|_| PcmOutputError::InvalidData)?;
        self.samples.lock().unwrap().extend_from_slice(samples);
        self.submitted_frames = (samples.len() / 2) as u64;
        Ok(samples.len())
    }
    fn set_volume(&mut self, _: f32) -> Result<(), PcmOutputError> {
        Ok(())
    }
    fn set_paused(&mut self, _: bool) -> Result<(), PcmOutputError> {
        Ok(())
    }
    fn wait(&self) {
        std::thread::yield_now();
    }
    fn drained(&self) -> bool {
        self.completed_frames() == self.submitted_frames
    }
    fn reset(&mut self) -> Result<(), PcmOutputError> {
        self.completed.store(0, Ordering::Release);
        self.submitted_frames = 0;
        Ok(())
    }
    fn completed_frames(&self) -> u64 {
        self.completed.load(Ordering::Acquire)
    }
}

fn startup_control(wall_age: Duration) -> Arc<Control> {
    let mut control = frozen_control();
    let value = Arc::get_mut(&mut control).unwrap();
    value.origin = Instant::now().checked_sub(wall_age).unwrap();
    value.rate.store(1.0f32.to_bits(), Ordering::Release);
    value.volume.store(0.0f32.to_bits(), Ordering::Release);
    control
}

fn first_submit_worker(
    control: &Arc<Control>,
) -> (
    mpsc::Receiver<()>,
    mpsc::SyncSender<()>,
    Arc<AtomicU64>,
    Arc<Mutex<Vec<f32>>>,
    std::thread::JoinHandle<Result<(), PcmOutputError>>,
) {
    let (tx, rx) = mpsc::sync_channel(1);
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (release_tx, release_rx) = mpsc::sync_channel(1);
    let completed = Arc::new(AtomicU64::new(0));
    let samples = Arc::new(Mutex::new(Vec::new()));
    let output = FirstSubmitBarrier {
        entered: entered_tx,
        release: release_rx,
        completed: completed.clone(),
        samples: samples.clone(),
        submitted_frames: 0,
    };
    tx.send(packet(0, 0.0, vec![0.25; 1920])).unwrap();
    drop(tx);
    let worker_control = control.clone();
    let mut output = Some(output);
    let worker = std::thread::spawn(move || {
        run_output(worker_control, rx, |rate, channels| {
            assert_eq!((rate, channels), (48000, 2));
            Ok(output.take().unwrap())
        })
    });
    (entered_rx, release_tx, completed, samples, worker)
}

#[test]
fn first_submit_cold_start_pins_clock_and_released_completion_advances_monotonically() {
    let control = startup_control(Duration::ZERO);
    // The OS start stall occurs after this valid-PCM clock pin. Synthetic
    // future UI ticks must not advance the clock or display future pictures.
    let mut doc = crate::html::parse_html("<video id=movie src=fixture.webm muted></video>");
    let id = doc.get_element_by_id("movie").unwrap();
    doc.media_apply_video_metadata(
        id,
        super::super::MediaMetadata {
            presentation_size: None,
            duration: Some(10.0),
            width: Some(2),
            height: Some(2),
            sample_rate: Some(48000),
            channels: Some(2),
        },
    );
    assert!(doc.media_play(id));
    let frames = [0.0, 0.02, 1.0]
        .into_iter()
        .enumerate()
        .map(|(index, timestamp)| super::super::VideoFrame {
            presentation_size: None,
            width: 2,
            height: 2,
            timestamp,
            rgba: Arc::new(vec![index as u8 * 80, 0, 0, 255].repeat(4)),
        })
        .collect();
    assert!(doc.media_queue_video_frames(id, frames));
    let now = Instant::now();
    doc.media_states.get_mut(&id).unwrap().last_tick = Some(now);
    let (entered, release, completed, samples, worker) = first_submit_worker(&control);
    let handshake = entered.recv_timeout(Duration::from_secs(3));
    let initial = (
        control.audio_time(),
        control.time(),
        completed.load(Ordering::Acquire),
        samples.lock().unwrap().len(),
    );
    let mut held = Vec::new();
    for seconds in [1, 2, 3] {
        doc.tick_media_with_external_clocks(
            now + Duration::from_secs(seconds),
            &[(id, control.time())],
        );
        held.push((
            control.time(),
            doc.media_current_time(id),
            doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0],
        ));
    }
    let released = release.send(());
    completed.store(960, Ordering::Release);
    let joined = worker.join();
    assert!(handshake.is_ok());
    assert!(released.is_ok());
    joined.unwrap().unwrap();
    assert_eq!(initial, (Some(0.0), 0.0, 0, 0));
    assert_eq!(held, vec![(0.0, Some(0.0), 0); 3]);
    assert_eq!(*samples.lock().unwrap(), vec![0.25; 1920]);
    assert_eq!(control.completed.load(Ordering::Acquire), 960);
    assert!((control.time() - 0.02).abs() < 1e-6);
    assert!(control.time() >= 0.0);
    doc.tick_media_with_external_clocks(now + Duration::from_secs(4), &[(id, control.time())]);
    assert_eq!(
        doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0],
        80
    );
}

#[test]
#[ignore = "known late-first-PCM wall-to-audio handoff regression; explicit red diagnostic"]
fn late_first_pcm_handoff_must_not_rewind_an_already_presented_future_picture() {
    let control = startup_control(Duration::from_secs(3));
    let before = control.time();
    assert!(before >= 3.0);
    let mut doc = crate::html::parse_html("<video id=movie src=fixture.webm muted></video>");
    let id = doc.get_element_by_id("movie").unwrap();
    doc.media_apply_video_metadata(
        id,
        super::super::MediaMetadata {
            presentation_size: None,
            duration: Some(10.0),
            width: Some(2),
            height: Some(2),
            sample_rate: Some(48000),
            channels: Some(2),
        },
    );
    assert!(doc.media_play(id));
    let frames = [0.0, 1.0, 2.0, 4.0]
        .into_iter()
        .enumerate()
        .map(|(index, timestamp)| super::super::VideoFrame {
            presentation_size: None,
            width: 2,
            height: 2,
            timestamp,
            rgba: Arc::new(vec![index as u8 * 80, 0, 0, 255].repeat(4)),
        })
        .collect();
    assert!(doc.media_queue_video_frames(id, frames));
    let now = Instant::now();
    doc.media_states.get_mut(&id).unwrap().last_tick = Some(now);
    doc.tick_media_with_external_clocks(now + Duration::from_secs(3), &[]);
    assert!(doc.media_current_time(id).unwrap() >= 2.0);
    assert_eq!(
        doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0],
        160
    );
    let (entered, release, completed, samples, worker) = first_submit_worker(&control);
    let handshake = entered.recv_timeout(Duration::from_secs(3));
    let after_pin = control.time();
    doc.tick_media_with_external_clocks(now + Duration::from_secs(4), &[(id, after_pin)]);
    let presented = doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0];
    let media_time = doc.media_current_time(id).unwrap();
    let released = release.send(());
    completed.store(960, Ordering::Release);
    let joined = worker.join();
    assert!(handshake.is_ok());
    assert!(released.is_ok());
    joined.unwrap().unwrap();
    assert_eq!(*samples.lock().unwrap(), vec![0.25; 1920]);
    eprintln!(
        "late PCM handoff: fallback={before:.6}, pinned={after_pin:.6}, media_time={media_time:.6}, displayed_pts=2.0, displayed_pixel={presented}, completed_clock={:.6}",
        control.time()
    );
    assert_eq!(
        presented, 160,
        "the future picture remains presented after handoff"
    );
    assert!(
        after_pin >= before,
        "clock continuity violated before native start: {before} -> {after_pin}"
    );
}

#[test]
fn backpressure_pause_mute_resume_and_cancel_keep_partial_packet_bounded() {
    let control = frozen_control();
    let state = Arc::new(Mutex::new(DeviceState {
        hold: true,
        accelerate: true,
        ..Default::default()
    }));
    let playback = handle(&control);
    let (tx, worker) = spawn_output(&control, &state);
    let samples: Vec<f32> = (0..96000).map(|i| (i % 251) as f32 / 251.0).collect();
    tx.send(packet(0, 0.0, samples.clone())).unwrap();
    until(|| state.lock().unwrap().blocked > 0);
    control.paused.store(true, Ordering::Release);
    control.volume.store(0.0f32.to_bits(), Ordering::Release);
    until(|| {
        let state = state.lock().unwrap();
        state.paused && state.volume == 0.0
    });
    let paused_samples = state.lock().unwrap().samples.len();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(state.lock().unwrap().samples.len(), paused_samples);
    state.lock().unwrap().hold = false;
    control.paused.store(false, Ordering::Release);
    until(|| state.lock().unwrap().samples.len() == samples.len());
    assert_eq!(state.lock().unwrap().samples, samples);
    assert_eq!(state.lock().unwrap().volume, 0.0);
    control.volume.store(0.35f32.to_bits(), Ordering::Release);
    until(|| state.lock().unwrap().volume == 0.35);
    // Cancel with another packet held behind full device buffers.
    state.lock().unwrap().hold = true;
    tx.send(packet(0, 0.0, vec![0.125; 96000])).unwrap();
    until(|| state.lock().unwrap().queued == 4);
    drop(playback);
    until(|| worker.is_finished());
    worker.join().unwrap().unwrap();
    drop(tx);
}

#[test]
fn seek_during_device_backpressure_resets_and_rejects_stale_pcm() {
    let control = frozen_control();
    let state = Arc::new(Mutex::new(DeviceState {
        hold: true,
        ..Default::default()
    }));
    let (tx, worker) = spawn_output(&control, &state);
    tx.send(packet(0, 0.0, vec![0.75; 96000])).unwrap();
    until(|| state.lock().unwrap().blocked > 0);
    let before = state.lock().unwrap().samples.len();
    control.time.store(10.005f32.to_bits(), Ordering::Release);
    control.generation.store(1, Ordering::Release);
    until(|| state.lock().unwrap().resets == 1);
    tx.send(packet(0, 10.0, vec![0.9; 960])).unwrap();
    tx.send(packet(1, 10.0, vec![0.25; 960])).unwrap();
    state.lock().unwrap().hold = false;
    drop(tx);
    until(|| worker.is_finished());
    worker.join().unwrap().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.resets, 1);
    assert!((478..=482).contains(&(state.samples.len() - before)));
    assert!(state.samples[before..].iter().all(|sample| *sample == 0.25));
}

#[test]
fn clock_advance_during_backpressure_does_not_trim_continuous_pcm() {
    let control = frozen_control();
    let state = Arc::new(Mutex::new(DeviceState {
        hold: true,
        ..Default::default()
    }));
    let (tx, worker) = spawn_output(&control, &state);
    let samples: Vec<f32> = (0..288000).map(|i| (i % 251) as f32 / 251.0).collect();
    tx.send(packet(0, 0.0, samples[..144000].to_vec())).unwrap();
    until(|| state.lock().unwrap().blocked > 0);
    // Simulate startup/device delay, not a seek: generation and its original
    // seek anchor remain unchanged while the scheduling clock advances.
    control.time.store(3.0f32.to_bits(), Ordering::Release);
    tx.send(packet(0, 1.5, samples[144000..].to_vec())).unwrap();
    state.lock().unwrap().hold = false;
    drop(tx);
    until(|| worker.is_finished());
    worker.join().unwrap().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(
        state.samples, samples,
        "wall-clock lateness cannot discard PCM"
    );
    assert_eq!(state.completed, 144000);
    assert_eq!(control.completed.load(Ordering::Acquire), 144000);
    assert_eq!(state.resets, 0);
    assert_eq!(control.generation(), 0);
}

#[test]
fn ui_independent_clock_freezes_for_pause_and_resumes_at_changed_rate() {
    let control = frozen_control();
    control.paused.store(true, Ordering::Release);
    let mut playback = handle(&control);
    playback.update(0.0, false, false, 0.5, false, 1.0, 0);
    std::thread::sleep(Duration::from_millis(60));
    let advanced = control.time();
    assert!(advanced >= 0.05);
    playback.update(advanced, true, true, 0.5, false, 1.0, 0);
    let paused = control.time();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(control.time(), paused);
    assert_eq!(f32::from_bits(control.volume.load(Ordering::Acquire)), 0.0);
    playback.update(paused, false, false, 0.5, false, 2.0, 0);
    std::thread::sleep(Duration::from_millis(60));
    assert!(control.time() >= paused + 0.10);
    assert_eq!(control.generation(), 0);
}

#[test]
fn seek_unblocks_full_decoder_queue_and_drop_cancels_its_next_send() {
    let control = frozen_control();
    let playback = handle(&control);
    let (tx, _rx) = mpsc::sync_channel(8);
    for _ in 0..8 {
        tx.send(packet(0, 0.0, vec![0.0; 960])).unwrap();
    }
    let sender = PcmSender {
        control: control.clone(),
        tx,
    };
    let worker = std::thread::spawn(move || {
        let stale = sender.send(0, 0.0, packet(0, 0.0, vec![0.1; 960]).samples);
        let cancelled = sender.send(1, 1.0, packet(1, 1.0, vec![0.2; 960]).samples);
        (stale, cancelled)
    });
    control.generation.store(1, Ordering::Release);
    std::thread::sleep(Duration::from_millis(15));
    drop(playback);
    until(|| worker.is_finished());
    assert_eq!(worker.join().unwrap(), (true, false));
}

fn supplied_vorbis() -> Vec<f32> {
    use std::io::Read;
    use webmedia::audio::vorbis::{Headers, decoder::Decoder};
    use webmedia::audio::webm::WebmAudioCodec;
    use webmedia::video::webm::{WebmPacket, WebmStream};
    let path = std::env::var_os("WEBCORE_AUDIO_WEBM").expect("WEBCORE_AUDIO_WEBM");
    let reference = std::env::var_os("WEBCORE_AUDIO_REFERENCE").expect("WEBCORE_AUDIO_REFERENCE");
    let mut source = std::fs::File::open(path).unwrap();
    let mut stream = WebmStream::new();
    let mut decoder = None;
    let mut pcm = Vec::new();
    let mut bytes = [0u8; 4093];
    let mut video_packets = 0;
    let mut last_timestamp = None;
    loop {
        let count = source.read(&mut bytes).unwrap();
        if count == 0 {
            break;
        }
        for packet in stream.push_packets(&bytes[..count]).unwrap() {
            match packet {
                WebmPacket::Video(_) => video_packets += 1,
                WebmPacket::Audio(block) => {
                    assert!(last_timestamp.is_none_or(|last| block.timestamp_ns >= last));
                    last_timestamp = Some(block.timestamp_ns);
                    if decoder.is_none() {
                        let track = stream.audio_track().unwrap();
                        assert_eq!(track.codec, WebmAudioCodec::Vorbis);
                        assert_eq!((track.sampling_frequency, track.channels), (48000.0, 2));
                        let headers = Headers::from_webm(&track.codec_private).unwrap();
                        decoder = Some(Decoder::new(&headers, 1 << 20, 1 << 20).unwrap());
                    }
                    if let Some(audio) = decoder.as_mut().unwrap().decode_block(&block).unwrap() {
                        assert_eq!((audio.sample_rate, audio.channels), (48000, 2));
                        assert!(audio.samples.iter().all(|sample| sample.is_finite()));
                        pcm.extend(audio.samples);
                    }
                }
            }
        }
    }
    stream.finish().unwrap();
    assert!(video_packets > 9000, "whole 60 fps fixture must be demuxed");
    assert!(last_timestamp.unwrap() > 154_000_000_000);
    let reference = std::fs::read(reference).unwrap();
    assert_eq!(reference.len() % 4, 0);
    assert_eq!(pcm.len(), reference.len() / 4, "whole-clip sample count");
    assert!(pcm.len() / 2 > 154 * 48000);
    let mut peak = 0.0f64;
    let mut squared = 0.0f64;
    for (&actual, bytes) in pcm.iter().zip(reference.chunks_exact(4)) {
        let expected = f32::from_le_bytes(bytes.try_into().unwrap());
        assert!(expected.is_finite());
        let error = f64::from(actual) - f64::from(expected);
        peak = peak.max(error.abs());
        squared += error * error;
    }
    let rms = (squared / pcm.len() as f64).sqrt();
    eprintln!(
        "whole Vorbis derivative: {} frames, peak error {peak:.9}, RMS error {rms:.9}",
        pcm.len() / 2
    );
    assert!(peak < 0.0001 && rms < 0.00001);
    pcm
}

#[test]
#[ignore = "explicit whole Vorbis derivative and f32 reference, entirely silent"]
fn whole_vorbis_reference_and_two_pass_fake_output_preserve_every_sample() {
    let pcm = supplied_vorbis();
    let frames = pcm.len() / 2;
    let control = frozen_control();
    control.looping.store(true, Ordering::Release);
    let state = Arc::new(Mutex::new(DeviceState {
        accelerate: true,
        ..Default::default()
    }));
    let (tx, worker) = spawn_output(&control, &state);
    let start = Instant::now();
    // Exercise continuous loop timestamps through the real bounded worker.
    // This verifies output looping, not decode_webm's file reopen path.
    for pass in 0..2 {
        for (index, samples) in pcm.chunks(1920).enumerate() {
            let timestamp = (pass * frames + index * 960) as f64 / 48000.0;
            tx.send(packet(0, timestamp, samples.to_vec())).unwrap();
        }
    }
    drop(tx);
    until(|| worker.is_finished());
    worker.join().unwrap().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.samples.len(), pcm.len() * 2);
    assert_eq!(&state.samples[..pcm.len()], pcm.as_slice());
    assert_eq!(&state.samples[pcm.len()..], pcm.as_slice());
    assert_eq!(state.completed, (frames * 2) as u64);
    assert!(state.blocked > 10000);
    assert_eq!(state.resets, 0);
    assert_eq!(control.generation(), 0);
    eprintln!(
        "two full fake-device passes: {} frames in {:?}, {} backpressure retries",
        frames * 2,
        start.elapsed(),
        state.blocked
    );
}

#[test]
fn late_frames_are_emitted_and_presentation_drops_preserve_decoder_references() {
    use super::super::{StreamingMediaDecoder, webm::WebmMediaDecoder};
    let bytes = include_bytes!("../../../webmedia/tests/fixtures/vp8-altref.webm");
    let mut oracle = WebmMediaDecoder::new();
    let mut expected = Vec::new();
    let mut input = bytes.as_slice();
    loop {
        for sample in oracle.push_media(input).unwrap() {
            if let super::super::MediaSample::Video(frame) = sample {
                expected.push(frame);
            }
        }
        if !oracle.has_buffered_samples() {
            break;
        }
        input = &[];
    }
    oracle.finish().unwrap();
    assert!(
        expected.len() > 2,
        "fixture must include reference-dependent frames"
    );
    let control = frozen_control();
    control.publish_audio_time(0, 1000.0);
    let (tx, rx) = mpsc::sync_channel(8);
    let sender = PcmSender {
        control: control.clone(),
        tx,
    };
    let mut count = 0;
    let mut final_frame = None;
    decode_webm(
        control,
        sender,
        || Some(Box::new(std::io::Cursor::new(bytes.as_slice()))),
        |update, _stop| {
            if let VideoUpdate::Frame { generation, frame } = update {
                assert_eq!(generation, 0);
                assert!(frame.timestamp < 1000.0);
                count += 1;
                // Earlier frames are intentionally not retained/presented.
                if count == expected.len() {
                    final_frame = Some(frame);
                    return false;
                }
            }
            true
        },
    );
    assert_eq!(
        count,
        expected.len(),
        "late-frame publication must not be gated by the clock"
    );
    let actual = final_frame.unwrap();
    let expected = expected.last().unwrap();
    assert_eq!(actual.timestamp, expected.timestamp);
    assert_eq!(actual.rgba, expected.rgba);
    assert!(
        rx.try_recv().is_err(),
        "video-only fixture cannot invent PCM"
    );
}

#[test]
#[ignore = "explicit full-duration audio-only Vorbis stream-copy remux; silent"]
fn whole_audio_only_decode_pauses_resumes_and_reopens_for_loop() {
    verify_audio_only_loop("WEBCORE_AUDIO_ONLY_WEBM", true);
}

#[test]
#[ignore = "explicit full-duration live Vorbis remux without duration; silent"]
fn unknown_duration_audio_only_decode_uses_pcm_endpoint_and_loops() {
    verify_audio_only_loop("WEBCORE_AUDIO_LIVE_WEBM", false);
}

fn verify_audio_only_loop(path_variable: &str, has_duration: bool) {
    use super::super::{MediaSample, StreamingMediaDecoder, webm::WebmMediaDecoder};
    use std::io::Read;
    let path = std::env::var_os(path_variable).expect(path_variable);
    let reference = std::env::var_os("WEBCORE_AUDIO_REFERENCE").expect("WEBCORE_AUDIO_REFERENCE");
    let reference = std::fs::read(reference).unwrap();
    let mut inspect = std::fs::File::open(&path).unwrap();
    let mut initial_decoder = WebmMediaDecoder::new();
    let mut header = [0u8; 4093];
    let first_timestamp = 'first: loop {
        let count = inspect.read(&mut header).unwrap();
        assert!(count > 0);
        let mut input = &header[..count];
        loop {
            for sample in initial_decoder.push_media(input).unwrap() {
                if let MediaSample::Audio { timestamp_ns, .. } = sample {
                    break 'first timestamp_ns;
                }
            }
            if !initial_decoder.has_buffered_samples() {
                break;
            }
            input = &[];
        }
    };
    // The reference includes negative-time preroll. The actual browser worker
    // trims it at time zero, independently of later pause/mute/loop behavior.
    let trim_frames = ((-(first_timestamp as f64)).max(0.0) * 48000.0 / 1e9).floor() as usize;
    let whole_reference = reference.as_slice();
    let reference = &whole_reference[trim_frames * 2 * 4..];
    let expected_samples = reference.len() / 4;
    eprintln!(
        "negative-time preroll trim: {trim_frames} stereo frames, first PCM timestamp {first_timestamp} ns"
    );
    assert!(expected_samples / 2 > 154 * 48000);
    let control = frozen_control();
    control.looping.store(true, Ordering::Release);
    let playback = handle(&control);
    let state = Arc::new(Mutex::new(DeviceState {
        accelerate: true,
        ..Default::default()
    }));
    let (tx, output) = spawn_output(&control, &state);
    let sender = PcmSender {
        control: control.clone(),
        tx,
    };
    let opens = Arc::new(AtomicU64::new(0));
    let worker_opens = opens.clone();
    let worker_control = control.clone();
    let worker_state = state.clone();
    let metadata_count = Arc::new(AtomicU64::new(0));
    let worker_metadata = metadata_count.clone();
    let decode = std::thread::spawn(move || {
        decode_webm(
            worker_control.clone(),
            sender,
            || {
                let pass = worker_opens.fetch_add(1, Ordering::AcqRel);
                if pass == 1 {
                    // Opening a second pass proves the real EOF/loop path ran.
                    // Let its last packets reach output before starting pass two.
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while worker_state.lock().unwrap().samples.len() != expected_samples
                        && Instant::now() < deadline
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    eprintln!(
                        "loop reopen: submitted {} samples, expected {expected_samples}, clock {:.6}",
                        worker_state.lock().unwrap().samples.len(),
                        worker_control.time()
                    );
                }
                Some(Box::new(std::fs::File::open(&path).unwrap()))
            },
            |update, _stop| {
                match update {
                    VideoUpdate::Metadata(metadata) => {
                        worker_metadata.fetch_add(1, Ordering::AcqRel);
                        if has_duration {
                            assert!(metadata.duration.unwrap() > 154.0);
                        } else {
                            assert_eq!(metadata.duration, None, "live fixture must lack duration");
                        }
                    }
                    VideoUpdate::Frame { .. } => panic!("audio-only remux invented video"),
                }
                true
            },
        );
    });
    until(|| state.lock().unwrap().samples.len() > 9600);
    control.paused.store(true, Ordering::Release);
    control.volume.store(0.0f32.to_bits(), Ordering::Release);
    until(|| {
        let state = state.lock().unwrap();
        state.paused && state.volume == 0.0
    });
    let paused_samples = state.lock().unwrap().samples.len();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(state.lock().unwrap().samples.len(), paused_samples);
    control.paused.store(false, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !decode.is_finished() {
        if state.lock().unwrap().samples.len() >= expected_samples + 9600 {
            control.cancelled.store(true, Ordering::Release);
        }
        if Instant::now() > deadline {
            drop(playback);
            decode.join().unwrap();
            output.join().unwrap().unwrap();
            panic!("whole audio-only loop did not reopen");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    decode.join().unwrap();
    output.join().unwrap().unwrap();
    drop(playback);
    assert_eq!(opens.load(Ordering::Acquire), 2);
    assert_eq!(metadata_count.load(Ordering::Acquire), 1);
    let state = state.lock().unwrap();
    assert!(
        state.samples.len() >= expected_samples + 9600,
        "second loop must deliver actual PCM"
    );
    for (&actual, bytes) in state.samples[..expected_samples]
        .iter()
        .zip(reference.chunks_exact(4))
    {
        let expected = f32::from_le_bytes(bytes.try_into().unwrap());
        assert!((actual - expected).abs() < 0.0001);
    }
    for (&actual, bytes) in state.samples[expected_samples..]
        .iter()
        .zip(whole_reference.chunks_exact(4))
    {
        let expected = f32::from_le_bytes(bytes.try_into().unwrap());
        assert!(
            (actual - expected).abs() < 0.0001,
            "second-pass preroll/prefix must match the source"
        );
    }
    assert_eq!(state.resets, 0, "loop reopening is not a seek");
    assert_eq!(state.volume, 0.0, "muting must preserve PCM submission");
    eprintln!(
        "actual decode_webm: full {} frame pass, pause/mute/resume, {} second-pass frames, duration present: {has_duration}",
        expected_samples / 2,
        (state.samples.len() - expected_samples) / 2
    );
}
