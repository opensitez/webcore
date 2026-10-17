//! Live playlist scheduling and bounded resource reads, used only by media workers.

use super::{Control, POLL, parallel};
use std::io::{Read, Seek};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use webmedia::video::hls::{ByteRange, MasterPlaylist, MediaPlaylist, Playlist, RenditionType, Segment};

const MAX_SEGMENT_BYTES: u64 = 64 * 1024 * 1024;
const INITIAL_BANDWIDTH: u64 = 2_000_000;

pub(super) struct SegmentInput {
    pub reader: Box<dyn Read + Send>,
    pub duration: f64,
    pub discontinuity: bool,
}

pub(super) struct HlsSource {
    url: String,
    playlist: MediaPlaylist,
    next_sequence: Option<u64>,
    discontinuity_sequence: Option<u64>,
    reload_at: Instant,
}

fn compatible_variant(master: &MasterPlaylist, variant: &webmedia::video::hls::Variant) -> bool {
    variant.codecs.iter().all(|codec| {
        codec.starts_with("avc1") || codec.starts_with("avc3") || codec == "mp4a.40.2"
    }) && !variant.external_audio && !master.renditions.iter().any(|rendition| rendition.uri.is_some()
        && ((rendition.kind == RenditionType::Audio && variant.audio.as_ref() == Some(&rendition.group_id))
            || (rendition.kind == RenditionType::Video && variant.video.as_ref() == Some(&rendition.group_id))))
}

fn resolve_reference(reference: &str, base: &str) -> Result<String, String> {
    let base = reqwest::Url::parse(base).map_err(|error| error.to_string())?;
    let resolved = base.join(reference).map_err(|error| error.to_string())?;
    match resolved.scheme() {
        "http" | "https" => Ok(resolved.into()),
        "file" if base.scheme() == "file" => Ok(resolved.into()),
        _ => Err("HLS reference is not permitted for this origin".into()),
    }
}

fn reload_deadline(seconds: f64) -> Result<Instant, String> {
    let duration = Duration::try_from_secs_f64(seconds).map_err(|_| "HLS reload duration exceeds bound")?;
    Instant::now().checked_add(duration).ok_or_else(|| "HLS reload deadline exceeds bound".into())
}

fn variant_uri(master: &MasterPlaylist) -> Result<&str, String> {
    let compatible: Vec<_> = master.variants.iter()
        .filter(|variant| compatible_variant(master, variant)).collect();
    compatible.iter().filter(|variant| variant.bandwidth <= INITIAL_BANDWIDTH)
        .max_by_key(|variant| variant.bandwidth)
        .or_else(|| compatible.iter().min_by_key(|variant| variant.bandwidth))
        .map(|variant| variant.uri.as_str())
        .ok_or_else(|| "HLS has no supported muxed H.264/AAC variant".into())
}

fn playlist(url: &str) -> Result<(String, Playlist), String> {
    let (final_url, mut reader) = resource(url, None)?;
    let mut bytes = Vec::new();
    reader.by_ref().take(webmedia::video::hls::MAX_PLAYLIST_BYTES as u64 + 1)
        .read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let parsed = webmedia::video::hls::parse_playlist(text).map_err(|error| format!("{error:?}"))?;
    Ok((final_url, parsed))
}

impl HlsSource {
    pub fn open(url: &str, control: &Control, generation: u64, stop: &AtomicBool) -> Result<Self, String> {
        let mut url = url.to_string();
        for _ in 0..5 {
            if !parallel::active(control, generation, stop) { return Err("HLS load cancelled".into()); }
            let (final_url, parsed) = playlist(&url)?;
            if !parallel::active(control, generation, stop) { return Err("HLS load cancelled".into()); }
            match parsed {
                Playlist::Master(master) => {
                    url = resolve_reference(variant_uri(&master)?, &final_url)?;
                }
                Playlist::Media(playlist) => {
                    let next_sequence = Some(initial_sequence(&playlist));
                    return Ok(Self { url: final_url, playlist, next_sequence,
                        discontinuity_sequence: None, reload_at: Instant::now() });
                }
            }
        }
        Err("HLS master nesting exceeds limit".into())
    }

    pub fn duration(&self) -> Option<f32> {
        self.playlist.end_list.then(|| self.playlist.segments.iter()
            .map(|segment| segment.duration).sum::<f64>() as f32)
    }

    pub fn seek(&mut self, time: f64) -> f64 {
        if !self.playlist.end_list { return time.max(0.0); }
        let mut offset = 0.0;
        for segment in &self.playlist.segments {
            if offset + segment.duration > time {
                self.next_sequence = Some(segment.sequence);
                return offset;
            }
            offset += segment.duration;
        }
        self.next_sequence = self.playlist.segments.last()
            .and_then(|segment| segment.sequence.checked_add(1));
        offset
    }

    fn take_segment(&mut self) -> Option<(Segment, bool)> {
        let next_sequence = self.next_sequence?;
        let segment = self.playlist.segments.iter()
            .find(|segment| segment.sequence >= next_sequence)?.clone();
        let gap = segment.sequence != next_sequence;
        let discontinuity = segment.discontinuity || gap || self.discontinuity_sequence
            .is_some_and(|sequence| sequence != segment.discontinuity_sequence);
        self.next_sequence = segment.sequence.checked_add(1);
        self.discontinuity_sequence = Some(segment.discontinuity_sequence);
        Some((segment, discontinuity))
    }

    pub fn next(&mut self, control: &Control, generation: u64, stop: &AtomicBool)
        -> Result<Option<SegmentInput>, String>
    {
        while parallel::active(control, generation, stop) {
            if let Some((segment, discontinuity)) = self.take_segment() {
                if segment.map.is_some() {
                    return Err("HLS fragmented-MP4 segments are not yet wired".into());
                }
                let url = resolve_reference(&segment.uri, &self.url)?;
                let (_, reader) = resource(&url, segment.byte_range)?;
                return Ok(Some(SegmentInput { reader, duration: segment.duration, discontinuity }));
            }
            if self.playlist.end_list { return Ok(None); }
            if self.next_sequence.is_none() { return Err("HLS sequence space exhausted".into()); }
            while Instant::now() < self.reload_at && parallel::active(control, generation, stop) {
                std::thread::sleep(POLL);
            }
            if !parallel::active(control, generation, stop) { return Ok(None); }
            let (url, parsed) = playlist(&self.url)?;
            let Playlist::Media(next) = parsed else {
                return Err("HLS media playlist changed into a master playlist".into());
            };
            if next.media_sequence < self.playlist.media_sequence {
                return Err("HLS media sequence moved backwards".into());
            }
            let changed = next.segments.last().map(|segment| segment.sequence)
                != self.playlist.segments.last().map(|segment| segment.sequence);
            self.reload_at = reload_deadline(next.target_duration * if changed { 1.0 } else { 0.5 })?;
            self.url = url;
            self.playlist = next;
        }
        Ok(None)
    }
}

fn initial_sequence(playlist: &MediaPlaylist) -> u64 {
    if playlist.end_list { return playlist.media_sequence; }
    let mut duration = 0.0;
    let mut sequence = playlist.media_sequence;
    for segment in playlist.segments.iter().rev() {
        sequence = segment.sequence;
        duration += segment.duration;
        if duration >= 3.0 * playlist.target_duration { break; }
    }
    sequence
}

struct BoundedReader {
    reader: Box<dyn Read + Send>,
    remaining: u64,
    exact: bool,
}

impl Read for BoundedReader {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if bytes.is_empty() { return Ok(0); }
        if self.remaining == 0 {
            let mut extra = [0];
            return match self.reader.read(&mut extra)? {
                0 => Ok(0),
                _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "HLS resource exceeds bound")),
            };
        }
        let capacity = bytes.len().min(self.remaining as usize);
        let count = self.reader.read(&mut bytes[..capacity])?;
        if count == 0 && self.exact {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated HLS byte range"));
        }
        self.remaining -= count as u64;
        Ok(count)
    }
}

fn resource(url: &str, range: Option<ByteRange>) -> Result<(String, Box<dyn Read + Send>), String> {
    let limit = range.map_or(MAX_SEGMENT_BYTES, |range| range.length);
    if limit == 0 || limit > MAX_SEGMENT_BYTES { return Err("HLS byte range exceeds bound".into()); }
    if url.starts_with("http://") || url.starts_with("https://") {
        let mut request = crate::http_client().get(url)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .header(reqwest::header::CACHE_CONTROL, "no-cache");
        if let Some(range) = range {
            let end = range.offset.checked_add(range.length - 1).ok_or("HLS range overflow")?;
            request = request.header(reqwest::header::RANGE, format!("bytes={}-{}", range.offset, end));
        }
        let response = request.send().map_err(|error| error.to_string())?;
        if !response.status().is_success() { return Err(format!("HLS HTTP {}", response.status())); }
        if let Some(range) = range {
            if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
                || !response.headers().get(reqwest::header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok()).is_some_and(|value| valid_content_range(value, range))
                || response.headers().get(reqwest::header::CONTENT_ENCODING)
                    .is_some_and(|value| value != "identity")
            { return Err("HLS server did not honor byte range".into()); }
        }
        let final_url = response.url().as_str().to_string();
        return Ok((final_url, Box::new(BoundedReader { reader: Box::new(response), remaining: limit, exact: range.is_some() })));
    }
    if let Ok(parsed) = reqwest::Url::parse(url) {
        if parsed.scheme() != "file" { return Err("unsupported HLS resource scheme".into()); }
    }
    let path = crate::loading::local_resource_path(url)?;
    let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    if let Some(range) = range {
        file.seek(std::io::SeekFrom::Start(range.offset)).map_err(|error| error.to_string())?;
    }
    // A local byte range is a view, not a separate file ending at that offset.
    let reader: Box<dyn Read + Send> = if range.is_some() { Box::new(file.take(limit)) } else { Box::new(file) };
    let final_url = reqwest::Url::from_file_path(std::fs::canonicalize(path).map_err(|error| error.to_string())?)
        .map_err(|_| "invalid HLS local path")?.to_string();
    Ok((final_url, Box::new(BoundedReader { reader, remaining: limit, exact: range.is_some() })))
}

fn valid_content_range(value: &str, range: ByteRange) -> bool {
    let Some(value) = value.strip_prefix("bytes ") else { return false; };
    let Some((bounds, total)) = value.split_once('/') else { return false; };
    let Some((start, end)) = bounds.split_once('-') else { return false; };
    let integer = |value: &str| -> Option<u64> {
        (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| value.parse().ok()).flatten()
    };
    let (Some(start), Some(end)) = (integer(start), integer(end)) else { return false; };
    start == range.offset && range.length.checked_sub(1)
        .and_then(|length| start.checked_add(length)) == Some(end)
        && (total == "*" || integer(total).is_some_and(|total| total > end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(text: &str) -> MediaPlaylist {
        let Playlist::Media(media) = webmedia::video::hls::parse_playlist(text).unwrap() else { panic!() };
        media
    }

    #[test]
    fn live_window_deduplicates_segments_and_marks_missing_sequences() {
        let first = media("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:40\n#EXTINF:2,\na.ts\n#EXTINF:2,\nb.ts\n");
        let mut source = HlsSource { url: "https://example.com/live/".into(),
            next_sequence: Some(initial_sequence(&first)), playlist: first,
            discontinuity_sequence: None, reload_at: Instant::now() };
        assert_eq!(source.take_segment().unwrap().0.sequence, 40);
        assert_eq!(source.take_segment().unwrap().0.sequence, 41);
        assert!(source.take_segment().is_none());
        source.playlist = media("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:41\n#EXTINF:2,\nb.ts\n#EXTINF:2,\nc.ts\n");
        let (segment, reset) = source.take_segment().unwrap();
        assert_eq!(segment.sequence, 42);
        assert!(!reset);
        source.playlist = media("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:45\n#EXTINF:2,\nf.ts\n");
        assert!(source.take_segment().unwrap().1);
    }

    #[test]
    fn live_start_keeps_three_target_durations_and_vod_starts_at_beginning() {
        let mut text = "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:20\n".to_string();
        for index in 0..6 { text.push_str(&format!("#EXTINF:2,\n{index}.ts\n")); }
        assert_eq!(initial_sequence(&media(&text)), 23);
        text.push_str("#EXT-X-ENDLIST\n");
        assert_eq!(initial_sequence(&media(&text)), 20);
    }

    #[test]
    fn resource_reader_rejects_excess_and_truncated_ranges() {
        for (data, exact, limit, fails) in [(vec![1, 2, 3], false, 2, true),
            (vec![1], true, 2, true), (vec![1, 2], true, 2, false)] {
            let mut reader = BoundedReader { reader: Box::new(std::io::Cursor::new(data)), remaining: limit, exact };
            assert_eq!(reader.read_to_end(&mut Vec::new()).is_err(), fails);
        }
    }

    #[test]
    fn remote_playlists_cannot_read_local_files_or_non_media_schemes() {
        for uri in ["file:///etc/passwd", "data:text/plain,x", "javascript:alert(1)", "ftp://example.com/a.ts"] {
            assert!(resolve_reference(uri, "https://example.com/live/index.m3u8").is_err());
        }
        assert_eq!(resolve_reference("../clip.ts?q=1", "https://example.com/live/index.m3u8").unwrap(),
            "https://example.com/clip.ts?q=1");
        assert_eq!(resolve_reference("clip.ts", "file:///tmp/index.m3u8").unwrap(), "file:///tmp/clip.ts");
    }

    #[test]
    fn untrusted_reload_duration_cannot_panic() {
        for seconds in [f64::NAN, f64::INFINITY, -1.0, u64::MAX as f64] {
            assert!(reload_deadline(seconds).is_err());
        }
        assert!(reload_deadline(0.5).is_ok());
    }

    #[test]
    fn terminal_sequence_is_delivered_once_without_wrap_or_replay() {
        let playlist = media("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:18446744073709551615\n#EXTINF:2,\na.ts\n#EXT-X-ENDLIST\n");
        let mut source = HlsSource { url: "file:///tmp/index.m3u8".into(),
            next_sequence: Some(u64::MAX), playlist,
            discontinuity_sequence: None, reload_at: Instant::now() };
        assert_eq!(source.take_segment().unwrap().0.sequence, u64::MAX);
        assert!(source.take_segment().is_none());
        source.seek(10.0);
        assert!(source.take_segment().is_none());
    }

    #[test]
    fn content_range_requires_exact_bounds_and_a_valid_total() {
        let range = ByteRange { offset: 10, length: 20 };
        for good in ["bytes 10-29/30", "bytes 10-29/*"] { assert!(valid_content_range(good, range)); }
        for bad in ["bytes 10-29/garbage", "bytes 10-29/29", "bytes 10-30/40", "bytes 0-29/40", "bytes 10-29/40junk"] {
            assert!(!valid_content_range(bad, range));
        }
    }
}
