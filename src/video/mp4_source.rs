//! Seekable, bounded MP4 startup. Media data is never retained to reach `moov`.

use super::{Control, Mp4Demux};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;
use webmedia::video::mp4_demux::MAX_MOVIE_BYTES;

const WINDOW: u64 = 64 * 1024;
const MAX_BOXES: usize = 4096;

pub(super) struct Source {
    pub reader: Box<dyn Read + Send>,
    pub demux: Mp4Demux,
}

trait ReadSeek: Read + Seek + Send + 'static {
    fn media(mut self: Box<Self>, first: u64, last: u64) -> io::Result<Box<dyn Read + Send>> {
        let length = last.checked_sub(first).ok_or_else(|| invalid("invalid MP4 media extent"))?;
        self.seek(SeekFrom::Start(first))?;
        Ok(Box::new(self.take(length)))
    }
}
impl ReadSeek for std::fs::File {}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn content_range(value: &str, start: u64, requested_end: u64) -> Option<(u64, u64)> {
    if requested_end < start { return None; }
    let (bounds, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = bounds.split_once('-')?;
    let integer = |value: &str| -> Option<u64> {
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
        value.parse().ok()
    };
    let (first, last, total) = (integer(first)?, integer(last)?, integer(total)?);
    if first != start || total <= start || last != requested_end.min(total - 1) { return None; }
    Some((last.checked_sub(first)?.checked_add(1)?, total))
}

fn validate_range(response: &reqwest::blocking::Response, start: u64, end: u64)
    -> io::Result<(u64, u64)>
{
    response.error_for_status_ref().map_err(invalid)?;
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
        || response.headers().get(reqwest::header::CONTENT_ENCODING)
            .is_some_and(|value| value != "identity")
    { return Err(invalid("MP4 server did not honor an identity byte range")); }
    let (length, total) = response.headers().get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok()).and_then(|value| content_range(value, start, end))
        .ok_or_else(|| invalid("invalid MP4 Content-Range"))?;
    if response.content_length().is_some_and(|value| value != length) {
        return Err(invalid("invalid MP4 range length"));
    }
    Ok((length, total))
}

fn range_body(mut response: reqwest::blocking::Response, start: u64, end: u64)
    -> io::Result<(Vec<u8>, u64)>
{
    let (length, total) = validate_range(&response, start, end)?;
    if length > WINDOW { return Err(invalid("MP4 metadata range exceeds bound")); }
    let mut bytes = Vec::with_capacity(length as usize);
    response.by_ref().take(length + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length { return Err(invalid("truncated or oversized MP4 byte range")); }
    Ok((bytes, total))
}

struct HttpReader {
    url: String,
    total: u64,
    position: u64,
    cache_start: u64,
    cache: Vec<u8>,
    validator: Option<(reqwest::header::HeaderName, reqwest::header::HeaderValue)>,
    control: Arc<Control>,
    generation: u64,
}

impl HttpReader {
    fn check(&self) -> io::Result<()> {
        if self.control.cancelled() || self.control.generation() != self.generation {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "MP4 range load cancelled"));
        }
        Ok(())
    }

    fn response(&self, start: u64, end: u64, streaming: bool) -> io::Result<reqwest::blocking::Response> {
        self.check()?;
        let mut request = range_request(&self.url, start, end);
        if !streaming { request = request.timeout(Duration::from_secs(10)); }
        if let Some((header, value)) = &self.validator {
            request = request.header(header.clone(), value.clone());
        }
        let response = request.send().map_err(invalid)?;
        response.error_for_status_ref().map_err(invalid)?;
        if response.url().as_str() != self.url { return Err(invalid("MP4 range origin changed")); }
        if let Some((header, expected)) = &self.validator {
            let response_header = if *header == reqwest::header::IF_MATCH {
                reqwest::header::ETAG
            } else { reqwest::header::LAST_MODIFIED };
            if response.headers().get(response_header) != Some(expected) {
                return Err(invalid("MP4 representation changed during range loading"));
            }
        }
        let (_, total) = validate_range(&response, start, end)?;
        self.check()?;
        if total != self.total { return Err(invalid("MP4 resource size changed")); }
        Ok(response)
    }

    fn fetch(&mut self) -> io::Result<()> {
        let end = self.position.saturating_add(WINDOW - 1).min(self.total - 1);
        let response = self.response(self.position, end, false)?;
        let (cache, _) = range_body(response, self.position, end)?;
        self.check()?;
        self.cache_start = self.position;
        self.cache = cache;
        Ok(())
    }
}

fn range_request(url: &str, start: u64, end: u64) -> reqwest::blocking::RequestBuilder {
    crate::http_client().get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
}

struct MediaReader {
    response: reqwest::blocking::Response,
    remaining: u64,
    control: Arc<Control>,
    generation: u64,
}

impl Read for MediaReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.control.cancelled() || self.control.generation() != self.generation {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "MP4 media load cancelled"));
        }
        if output.is_empty() { return Ok(0); }
        if self.remaining == 0 {
            let mut extra = [0];
            return if self.response.read(&mut extra)? == 0 { Ok(0) }
                else { Err(invalid("MP4 media range exceeds bound")) };
        }
        let capacity = output.len().min(self.remaining.min(usize::MAX as u64) as usize);
        let count = self.response.read(&mut output[..capacity])?;
        if self.control.cancelled() || self.control.generation() != self.generation {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "MP4 media load cancelled"));
        }
        if count == 0 { return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated MP4 media range")); }
        self.remaining -= count as u64;
        Ok(count)
    }
}

impl ReadSeek for HttpReader {
    fn media(self: Box<Self>, first: u64, last: u64) -> io::Result<Box<dyn Read + Send>> {
        let length = last.checked_sub(first).filter(|_| last <= self.total)
            .ok_or_else(|| invalid("invalid MP4 media extent"))?;
        self.check()?;
        if length == 0 { return Ok(Box::new(io::empty())); }
        let response = self.response(first, last - 1, true)?;
        Ok(Box::new(MediaReader { response, remaining: length,
            control: self.control.clone(), generation: self.generation }))
    }
}

impl Read for HttpReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        if output.is_empty() || self.position == self.total { return Ok(0); }
        if self.position < self.cache_start || self.position >= self.cache_start + self.cache.len() as u64 {
            self.fetch()?;
        }
        let at = (self.position - self.cache_start) as usize;
        let count = output.len().min(self.cache.len() - at);
        output[..count].copy_from_slice(&self.cache[at..at + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for HttpReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.check()?;
        let next = match position {
            SeekFrom::Start(value) => Some(value),
            SeekFrom::Current(value) => self.position.checked_add_signed(value),
            SeekFrom::End(value) => self.total.checked_add_signed(value),
        }.filter(|value| *value <= self.total).ok_or_else(|| invalid("invalid MP4 range seek"))?;
        self.position = next;
        Ok(next)
    }
}

fn indexed(mut reader: Box<dyn ReadSeek>, length: u64, seconds: f64) -> io::Result<Source> {
    let mut offset = 0u64;
    for _ in 0..MAX_BOXES {
        if length.saturating_sub(offset) < 8 { return Err(invalid("MP4 movie box missing")); }
        reader.seek(SeekFrom::Start(offset))?;
        let mut header = [0; 16];
        reader.read_exact(&mut header[..8])?;
        let short = u32::from_be_bytes(header[..4].try_into().unwrap());
        let header_length = if short == 1 { 16 } else { 8 };
        let size = match short {
            0 => length - offset,
            1 => {
                reader.read_exact(&mut header[8..])?;
                u64::from_be_bytes(header[8..].try_into().unwrap())
            }
            value => u64::from(value),
        };
        let end = offset.checked_add(size).filter(|end| *end <= length)
            .ok_or_else(|| invalid("MP4 box extends outside resource"))?;
        if size < header_length as u64 { return Err(invalid("invalid MP4 box size")); }
        if &header[4..8] == b"moov" {
            if size > MAX_MOVIE_BYTES as u64 { return Err(invalid("MP4 movie box exceeds bound")); }
            let mut movie = vec![0; size as usize];
            movie[..header_length].copy_from_slice(&header[..header_length]);
            reader.read_exact(&mut movie[header_length..])?;
            // An open-ended box is made explicit when parsing it without the file prefix.
            if short == 0 { movie[..4].copy_from_slice(&(size as u32).to_be_bytes()); }
            let demux = Mp4Demux::from_movie_box(&movie, length, seconds).map_err(|error| invalid(format!("{error:?}")))?;
            if let Some(demux) = demux {
                let first = demux.input_offset();
                let last = demux.media_end().unwrap_or(first);
                return Ok(Source { reader: reader.media(first, last)?, demux });
            }
            return Ok(Source { reader: reader.media(0, length)?,
                demux: Mp4Demux::with_start_time(seconds).map_err(|error| invalid(format!("{error:?}")))? });
        }
        offset = end;
    }
    Err(invalid("MP4 top-level box count exceeds bound"))
}

pub(super) fn open(url: &str, control: &Arc<Control>, generation: u64, seconds: f64)
    -> Result<Source, String>
{
    let result = (|| -> io::Result<Source> {
        if control.cancelled() || control.generation() != generation {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "MP4 startup cancelled"));
        }
        if url.starts_with("http://") || url.starts_with("https://") {
            let response = range_request(url, 0, WINDOW - 1).send().map_err(invalid)?;
            response.error_for_status_ref().map_err(invalid)?;
            if response.status() == reqwest::StatusCode::OK {
                // Non-range servers can still stream front-loaded/fragmented MP4.
                return Ok(Source { reader: Box::new(response),
                    demux: Mp4Demux::with_start_time(seconds).map_err(|error| invalid(format!("{error:?}")))? });
            }
            let final_url = response.url().as_str().to_string();
            let validator = response.headers().get(reqwest::header::ETAG)
                .filter(|value| !value.as_bytes().starts_with(b"W/"))
                .map(|value| (reqwest::header::IF_MATCH, value.clone()))
                .or_else(|| response.headers().get(reqwest::header::LAST_MODIFIED)
                    .map(|value| (reqwest::header::IF_UNMODIFIED_SINCE, value.clone())));
            let (cache, total) = range_body(response, 0, WINDOW - 1)?;
            indexed(Box::new(HttpReader { url: final_url, total, position: 0, cache_start: 0,
                cache, validator, control: control.clone(), generation }), total, seconds)
        } else {
            let path = crate::loading::local_resource_path(url).map_err(invalid)?;
            let file = std::fs::File::open(path)?;
            let length = file.metadata()?.len();
            indexed(Box::new(file), length, seconds)
        }
    })();
    result.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn atom(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = ((data.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(data);
        bytes
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_be_bytes()).collect()
    }

    fn movie(offset: u64) -> Vec<u8> {
        let mut entry = vec![0; 78];
        entry[24..26].copy_from_slice(&2u16.to_be_bytes());
        entry[26..28].copy_from_slice(&2u16.to_be_bytes());
        let mut description = words(&[0, 1]);
        description.extend(atom(b"vp08", &entry));
        let mut offsets = words(&[0, 1]);
        offsets.extend(offset.to_be_bytes());
        let mut tables = atom(b"stsd", &description);
        for (kind, data) in [(b"stsz", words(&[0, 0, 2, 6, 6])),
            (b"stsc", words(&[0, 1, 1, 2, 1])), (b"stts", words(&[0, 1, 2, 100]))] {
            tables.extend(atom(kind, &data));
        }
        tables.extend(atom(b"co64", &offsets));
        let mut media = atom(b"mdhd", &words(&[0, 0, 0, 1000]));
        let mut handler = words(&[0, 0]);
        handler.extend(b"vide");
        media.extend(atom(b"hdlr", &handler));
        media.extend(atom(b"minf", &atom(b"stbl", &tables)));
        atom(b"moov", &atom(b"trak", &atom(b"mdia", &media)))
    }

    // A 99 MB logical file, with only the headers, samples and movie allocated.
    struct SparseFile {
        length: u64,
        position: u64,
        chunks: Vec<(u64, Vec<u8>)>,
        read_bytes: Arc<AtomicUsize>,
        media_requests: Arc<AtomicUsize>,
    }

    impl Read for SparseFile {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let count = output.len().min((self.length - self.position) as usize);
            output[..count].fill(0);
            for (start, bytes) in &self.chunks {
                let first = self.position.max(*start);
                let last = (self.position + count as u64).min(*start + bytes.len() as u64);
                if first < last {
                    output[(first - self.position) as usize..(last - self.position) as usize]
                        .copy_from_slice(&bytes[(first - *start) as usize..(last - *start) as usize]);
                }
            }
            self.position += count as u64;
            self.read_bytes.fetch_add(count, Ordering::Relaxed);
            Ok(count)
        }
    }

    impl Seek for SparseFile {
        fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
            self.position = match from {
                SeekFrom::Start(value) => Some(value),
                SeekFrom::Current(value) => self.position.checked_add_signed(value),
                SeekFrom::End(value) => self.length.checked_add_signed(value),
            }.filter(|value| *value <= self.length).ok_or_else(|| invalid("invalid sparse seek"))?;
            Ok(self.position)
        }
    }

    impl ReadSeek for SparseFile {
        fn media(mut self: Box<Self>, first: u64, last: u64) -> io::Result<Box<dyn Read + Send>> {
            self.media_requests.fetch_add(1, Ordering::Relaxed);
            self.seek(SeekFrom::Start(first))?;
            Ok(Box::new(self.take(last - first)))
        }
    }

    #[test]
    fn trailing_movie_startup_skips_99mb_media_and_reads_selected_samples_only() {
        for seek in [0.0, 0.1] {
            let movie_offset = 99 * 1024 * 1024u64;
            let sample_offset = movie_offset - 12;
            let movie = movie(sample_offset);
            let mut header = words(&[movie_offset as u32]);
            header.extend(b"mdat");
            let length = movie_offset + movie.len() as u64;
            let read_bytes = Arc::new(AtomicUsize::new(0));
            let media_requests = Arc::new(AtomicUsize::new(0));
            let file = SparseFile { length, position: 0,
                chunks: vec![(0, header), (sample_offset, (1..=12).collect()), (movie_offset, movie)],
                read_bytes: read_bytes.clone(), media_requests: media_requests.clone() };
            let Source { mut reader, mut demux } = indexed(Box::new(file), length, seek).unwrap();
            assert_eq!(demux.input_offset(), sample_offset + if seek > 0.0 { 6 } else { 0 });
            let mut bytes = [0; 3];
            let mut packets = Vec::new();
            loop {
                let count = reader.read(&mut bytes).unwrap();
                if count == 0 { break; }
                packets.extend(demux.push(&bytes[..count]).unwrap());
            }
            demux.finish().unwrap();
            assert_eq!(packets.len(), if seek > 0.0 { 1 } else { 2 });
            assert_eq!(packets.last().unwrap().data, [7, 8, 9, 10, 11, 12]);
            assert!(read_bytes.load(Ordering::Relaxed) < 1024, "startup read the media prefix");
            assert_eq!(media_requests.load(Ordering::Relaxed), 1, "media must be one contiguous read");
        }
    }

    #[test]
    fn ordinary_mp4_ignoring_range_streams_first_packet_before_response_eof() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/ordinary.mp4", listener.local_addr().unwrap());
        let movie = movie(movie(0).len() as u64 + 8);
        let mut prefix = movie;
        prefix.extend(words(&[20]));
        prefix.extend(b"mdat");
        prefix.extend(1..=6);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            let count = socket.read(&mut request).unwrap();
            assert!(String::from_utf8_lossy(&request[..count]).to_ascii_lowercase().contains("range: bytes=0-65535"));
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", prefix.len() + 6).unwrap();
            socket.write_all(&prefix).unwrap();
            socket.flush().unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            socket.write_all(&[7, 8, 9, 10, 11, 12]).unwrap();
        });
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let Source { mut reader, mut demux } = open(&url, &playback.control, playback.control.generation(), 0.0).unwrap();
        let mut buffer = [0; 64];
        let first = loop {
            let count = reader.read(&mut buffer).unwrap();
            assert!(count > 0, "ordinary MP4 ended before its first sample");
            let packets = demux.push(&buffer[..count]).unwrap();
            if let Some(packet) = packets.into_iter().next() { break packet; }
        };
        assert_eq!(first.data, [1, 2, 3, 4, 5, 6]);
        release_tx.send(()).unwrap();
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).unwrap();
        let packets = demux.push(&tail).unwrap();
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].data, [7, 8, 9, 10, 11, 12]);
        demux.finish().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn missing_mp4_reports_http_status_and_url_not_range_failure() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/missing.mp4", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: 7\r\nConnection: close\r\n\r\nMissing").unwrap();
        });
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let error = match open(&url, &playback.control, playback.control.generation(), 0.0) {
            Ok(_) => panic!("a missing MP4 must not initialize playback"),
            Err(error) => error,
        };
        assert!(error.contains("404"), "{error}");
        assert!(error.contains(&url), "{error}");
        assert!(!error.contains("identity byte range"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn exact_ranges_reject_wrong_offsets_unknown_totals_and_oversized_responses() {
        assert_eq!(content_range("bytes 0-65535/98971743", 0, 65535), Some((65536, 98971743)));
        assert_eq!(content_range("bytes 0-31/32", 0, 65535), Some((32, 32)));
        for value in ["bytes 1-65535/98971743", "bytes 0-65536/98971743", "bytes 0-31/*",
            "bytes 0-31/31", "bytes +0-31/32", "bytes 0-30/32"] {
            assert!(content_range(value, 0, 65535).is_none(), "accepted {value}");
        }
        assert!(content_range("bytes 4-3/32", 4, 3).is_none());
        assert!(content_range("bytes 4-3/32", 4, 5).is_none());
        assert!(content_range("bytes 0-18446744073709551615/18446744073709551615", 0, u64::MAX).is_none());
    }
}
