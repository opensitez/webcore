use super::{Read, Samples, VideoFrame};
use std::time::{Duration, Instant};
use webmedia::audio::mp4::Mp4AacDecoder;
use webmedia::video::mp4_demux::{Mp4Demux, Track};
use webmedia::video::mp4_video::Mp4VideoPackets;

fn accept_video(samples: &mut Samples, frames: Vec<VideoFrame>) -> Result<(), String> {
    samples.accept(frames.into_iter().map(webcore::video::MediaSample::Video).collect())
}

pub(super) fn decode(path: &str, chunk_bytes: usize, frame_output: Option<&str>,
    max_video_packets: Option<usize>) -> Result<serde_json::Value, String> {
    let start = Instant::now();
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = vec![0; chunk_bytes];
    let mut demux = Mp4Demux::new();
    let (mut video_decoder, mut audio_decoder) = (None, None);
    let (mut video, mut audio) = (Samples::default(), Samples::default());
    let (mut read_time, mut demux_time) = (Duration::ZERO, Duration::ZERO);
    let (mut delivered_bytes, mut video_packets, mut audio_packets) = (0, 0, 0);
    let (mut complete, mut video_error_packet, mut audio_error_packet) = (false, None, None);
    'read: loop {
        let read = Instant::now();
        let count = file.read(&mut bytes).map_err(|error| error.to_string())?;
        read_time += read.elapsed();
        delivered_bytes += count;
        let parse = Instant::now();
        let mut packets = demux.push(&bytes[..count]).map_err(|error| format!("{error:?}"))?;
        demux_time += parse.elapsed();
        loop {
            for packet in packets {
                match packet.track {
                    Track::Video => {
                        video_packets += 1;
                        if video.error.is_none() {
                            let decode = Instant::now();
                            let result = (|| {
                                if video_decoder.is_none() {
                                    let index = demux.video_index().ok_or("missing video index")?.clone();
                                    video_decoder = Some(if packet.fragmented {
                                        Mp4VideoPackets::new_fragmented(index, packet.sample_number)
                                    } else { Mp4VideoPackets::new(index, packet.sample_number) }
                                        .map_err(|error| format!("{error:?}"))?);
                                }
                                let decoder = video_decoder.as_mut().unwrap();
                                let frames = if packet.fragmented {
                                    decoder.push_sample(packet.sample_number, packet.sample, &packet.data)
                                } else { decoder.push(packet.sample_number, &packet.data) }
                                    .map_err(|error| format!("{error:?}"))?;
                                accept_video(&mut video, frames)
                            })();
                            video.timings.push(decode.elapsed());
                            if let Err(error) = result {
                                video.error = Some(error);
                                video_error_packet = Some(packet.sample_number);
                            }
                        }
                        if max_video_packets.is_some_and(|limit| video_packets >= limit) { break 'read; }
                    }
                    Track::Audio => {
                        audio_packets += 1;
                        if audio.error.is_none() {
                            let decode = Instant::now();
                            let result = (|| {
                                if audio_decoder.is_none() {
                                    let index = demux.audio_index().ok_or("missing audio index")?;
                                    audio_decoder = Some(Mp4AacDecoder::new(index).map_err(|error| format!("{error:?}"))?);
                                }
                                if let Some(packet) = audio_decoder.as_mut().unwrap()
                                    .decode(packet.presentation_time, &packet.data).map_err(|error| format!("{error:?}"))? {
                                    audio.audio_frames += packet.samples.samples.len() / usize::from(packet.samples.channels.max(1));
                                }
                                Ok::<(), String>(())
                            })();
                            audio.timings.push(decode.elapsed());
                            if let Err(error) = result {
                                audio.error = Some(error);
                                audio_error_packet = Some(packet.sample_number);
                            }
                        }
                    }
                }
            }
            let parse = Instant::now();
            packets = demux.push(&[]).map_err(|error| format!("{error:?}"))?;
            demux_time += parse.elapsed();
            if packets.is_empty() { break; }
        }
        if count == 0 {
            demux.finish().map_err(|error| format!("{error:?}"))?;
            if video.error.is_none() && let Some(decoder) = video_decoder.as_mut() {
                loop {
                    let decode = Instant::now();
                    let result = decoder.finish_input().map_err(|error| format!("{error:?}"))
                        .and_then(|frames| {
                            let empty = frames.is_empty();
                            accept_video(&mut video, frames)?;
                            Ok(empty)
                        });
                    video.timings.push(decode.elapsed());
                    match result {
                        Ok(true) => break,
                        Ok(false) => {},
                        Err(error) => { video.error = Some(error); break; }
                    }
                }
            }
            complete = true;
            break;
        }
    }
    if let Some(path) = frame_output && let Some(frame) = &video.last_video {
        image::save_buffer(path, frame.rgba.as_ref(), frame.width, frame.height, image::ColorType::Rgba8)
            .map_err(|error| error.to_string())?;
    }
    Ok(serde_json::json!({
        "bytes": delivered_bytes, "complete_input": complete,
        "video_output_observed": video.video_frames > 0,
        "video_output_absent_at_eof": complete && video_packets > 0 && video.video_frames == 0,
        "frame_output_written": frame_output.is_some() && video.last_video.is_some(),
        "wall_ms": start.elapsed().as_secs_f64() * 1000.0,
        "file_read_ms": read_time.as_secs_f64() * 1000.0,
        "demux_ms": demux_time.as_secs_f64() * 1000.0,
        "video_packets": video_packets, "audio_packets": audio_packets,
        "video_error_packet": video_error_packet, "audio_error_packet": audio_error_packet,
        "video_codec": demux.video_index().map(|index| format!("{:?}", index.codec)),
        "video": video.report(), "audio": audio.report(),
    }))
}
