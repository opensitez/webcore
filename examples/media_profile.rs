//! Decode local media without network, playback pacing, or GUI painting.

#[path = "media_profile/mp4.rs"]
mod mp4;

use std::io::Read;
use std::time::{Duration, Instant};
use webcore::video::{MediaSample, StreamingMediaDecoder, VideoFrame};
use webcore::video::webm::{WebmMediaDecoder, WebmPacket, WebmStream};

const DEFAULT_CHUNK_BYTES: usize = 64 * 1024;
const DEFAULT_ITERATIONS: usize = 3;

#[derive(Default)]
struct Samples {
    timings: Vec<Duration>,
    video_frames: usize,
    audio_frames: usize,
    last_video: Option<VideoFrame>,
    first_timestamp: Option<f32>,
    error: Option<String>,
}

impl Samples {
    fn accept(&mut self, samples: Vec<MediaSample>) -> Result<(), String> {
        for sample in samples {
            match sample {
                MediaSample::Video(frame) => {
                    if self.last_video.as_ref().is_some_and(|last| frame.timestamp < last.timestamp) {
                        return Err("video timestamps moved backwards".into());
                    }
                    self.first_timestamp.get_or_insert(frame.timestamp);
                    self.video_frames += 1;
                    self.last_video = Some(frame);
                }
                MediaSample::Audio { samples, .. } => {
                    self.audio_frames += samples.samples.len() / usize::from(samples.channels.max(1));
                }
                MediaSample::AudioError(error) => { self.error = Some(format!("{error:?}")); }
            }
        }
        Ok(())
    }

    fn decode(&mut self, decoder: &mut WebmMediaDecoder, packet: WebmPacket) -> Result<(), String> {
        if self.error.is_some() { return Ok(()); }
        let start = Instant::now();
        let samples = decoder.push_packet(packet);
        self.timings.push(start.elapsed());
        self.accept(samples.map_err(|error| format!("{error:?}"))?)?;
        while decoder.has_buffered_samples() && self.error.is_none() {
            let start = Instant::now();
            let samples = decoder.drain_packet();
            self.timings.push(start.elapsed());
            self.accept(samples.map_err(|error| format!("{error:?}"))?)?;
        }
        Ok(())
    }

    fn report(&mut self) -> serde_json::Value {
        self.timings.sort_unstable();
        let total = self.timings.iter().sum::<Duration>();
        let percentile = |percent: usize| self.timings.get(
            self.timings.len().saturating_sub(1) * percent / 100)
            .map_or(0.0, |value| value.as_secs_f64() * 1000.0);
        serde_json::json!({
            "decode_calls": self.timings.len(), "decode_ms": total.as_secs_f64() * 1000.0,
            "call_p50_ms": percentile(50), "call_p95_ms": percentile(95), "call_max_ms": percentile(100),
            "video_frames": self.video_frames, "audio_pcm_frames": self.audio_frames,
            "decode_frames_per_second": (total.as_secs_f64() > 0.0 && self.video_frames > 0)
                .then(|| self.video_frames as f64 / total.as_secs_f64()),
            "first_timestamp": self.first_timestamp,
            "last_timestamp": self.last_video.as_ref().map(|frame| frame.timestamp),
            "last_dimensions": self.last_video.as_ref().map(|frame| [frame.width, frame.height]),
            "error": self.error,
        })
    }
}

fn decode(path: &str, chunk_bytes: usize, frame_output: Option<&str>) -> Result<serde_json::Value, String> {
    let start = Instant::now();
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = vec![0; chunk_bytes];
    let mut stream = WebmStream::new();
    let mut video_decoder = None;
    let mut audio_decoder = None;
    let mut video = Samples::default();
    let mut audio = Samples::default();
    let mut read_time = Duration::ZERO;
    let mut demux_time = Duration::ZERO;
    let mut delivered_bytes = 0;
    loop {
        let read = Instant::now();
        let count = file.read(&mut bytes).map_err(|error| error.to_string())?;
        read_time += read.elapsed();
        if count == 0 { break; }
        delivered_bytes += count;
        let demux = Instant::now();
        let packets = stream.push_packets(&bytes[..count]).map_err(|error| format!("{error:?}"))?;
        demux_time += demux.elapsed();
        for packet in packets {
            match packet {
                WebmPacket::Video(packet) => video.decode(
                    video_decoder.get_or_insert_with(|| WebmMediaDecoder::from_tracks(&stream)),
                    WebmPacket::Video(packet))?,
                WebmPacket::Audio(packet) => audio.decode(
                    audio_decoder.get_or_insert_with(|| WebmMediaDecoder::from_tracks(&stream)),
                    WebmPacket::Audio(packet))?,
            }
        }
    }
    stream.finish().map_err(|error| format!("{error:?}"))?;
    let wall_time = start.elapsed();
    if let Some(path) = frame_output {
        let frame = video.last_video.as_ref().ok_or("no decoded video frame to save")?;
        image::save_buffer(path, frame.rgba.as_ref(), frame.width, frame.height, image::ColorType::Rgba8)
            .map_err(|error| error.to_string())?;
    }
    Ok(serde_json::json!({
        "bytes": delivered_bytes, "wall_ms": wall_time.as_secs_f64() * 1000.0,
        "file_read_ms": read_time.as_secs_f64() * 1000.0, "demux_ms": demux_time.as_secs_f64() * 1000.0,
        "video_codec": stream.video_codec().map(|codec| format!("{codec:?}")),
        "audio_track": stream.audio_track().map(|track| serde_json::json!({
            "codec": format!("{:?}", track.codec), "channels": track.channels,
            "sample_rate": track.sampling_frequency,
        })),
        "duration": stream.metadata().and_then(|metadata| metadata.duration),
        "video": video.report(), "audio": audio.report(),
    }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: media_profile FILE [--container webm|mp4] [--iterations N] [--chunk-bytes N] [--frame-output PNG] [--max-video-packets N]")?;
    let mut iterations = DEFAULT_ITERATIONS;
    let mut chunk_bytes = DEFAULT_CHUNK_BYTES;
    let mut frame_output = None;
    let mut container = String::from("webm");
    let mut max_video_packets = None;
    while let Some(option) = args.next() {
        let value = args.next().ok_or("missing option value")?;
        match option.as_str() {
            "--iterations" => iterations = value.parse()?,
            "--chunk-bytes" => chunk_bytes = value.parse()?,
            "--frame-output" => frame_output = Some(value),
            "--container" => container = value,
            "--max-video-packets" => max_video_packets = Some(value.parse::<usize>()?),
            _ => return Err(format!("unknown option: {option}").into()),
        }
    }
    if iterations == 0 || chunk_bytes == 0 { return Err("iterations and chunk size must be positive".into()); }
    if !matches!(container.as_str(), "webm" | "mp4") { return Err("container must be webm or mp4".into()); }
    if max_video_packets == Some(0) || (max_video_packets.is_some() && container != "mp4") {
        return Err("max-video-packets must be positive and requires --container mp4".into());
    }
    let runs = (0..iterations).map(|index| {
        let output = (index + 1 == iterations).then_some(frame_output.as_deref()).flatten();
        if container == "mp4" { mp4::decode(&path, chunk_bytes, output, max_video_packets) }
        else { decode(&path, chunk_bytes, output) }
    })
        .collect::<Result<Vec<_>, _>>()?;
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({"file": path, "container": container, "runs": runs}))?);
    Ok(())
}
