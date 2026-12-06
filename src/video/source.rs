//! HTML media source selection and conservative type support.

use crate::types::WebCore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaKind {
    Audio,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceContainer {
    Hls,
    Mp4,
    Webm,
    Y4m,
    Wav,
}

fn container_from_mime(media_type: &str) -> Option<SourceContainer> {
    if is_hls_mime(media_type) {
        return Some(SourceContainer::Hls);
    }
    let mime: mime::Mime = media_type.parse().ok()?;
    match mime.essence_str() {
        "video/mp4" | "audio/mp4" | "application/mp4" | "video/x-m4v" | "audio/x-m4a"
        | "video/quicktime" => {
            Some(SourceContainer::Mp4)
        }
        "video/webm" | "audio/webm" | "video/x-matroska" | "audio/x-matroska" =>
            Some(SourceContainer::Webm),
        "video/x-yuv4mpeg2" => Some(SourceContainer::Y4m),
        "audio/wav" | "audio/x-wav" | "audio/xwav" | "audio/wave" | "audio/vnd.wave" => {
            Some(SourceContainer::Wav)
        }
        _ => None,
    }
}

pub(crate) fn source_container(
    node: &WebCore,
    url: &str,
    base_url: &str,
) -> Option<SourceContainer> {
    media_kind(&node.tag)?;
    let declared_type = node.attributes.get("data-media-type").or_else(|| {
        node.children.iter().find_map(|source| {
            if source.tag == "source"
                && source.attributes.get("src").is_some_and(|src| {
                    crate::html::resolve_url(src, base_url) == url
                })
            {
                source.attributes.get("type")
            } else {
                None
            }
        })
    });
    if let Some(media_type) = declared_type {
        if let Some(container) = container_from_mime(media_type) {
            return Some(container);
        }
        // Explicit non-container types must not silently choose a decoder by suffix.
        if media_type.parse::<mime::Mime>().is_ok_and(|mime| {
            mime.essence_str() != "application/octet-stream"
        }) {
            return None;
        }
    }
    let path = url.split(['?', '#']).next()?.to_ascii_lowercase();
    match path.rsplit('.').next()? {
        "m3u8" => Some(SourceContainer::Hls),
        "mp4" | "m4a" | "m4v" | "mov" => Some(SourceContainer::Mp4),
        "webm" | "weba" | "mkv" | "mka" => Some(SourceContainer::Webm),
        "y4m" => Some(SourceContainer::Y4m),
        "wav" | "wave" => Some(SourceContainer::Wav),
        _ => None,
    }
}

fn media_kind(tag: &str) -> Option<MediaKind> {
    match tag {
        "audio" => Some(MediaKind::Audio),
        "video" => Some(MediaKind::Video),
        _ => None,
    }
}

pub(crate) fn is_hls_mime(media_type: &str) -> bool {
    matches!(media_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(),
        "application/vnd.apple.mpegurl" | "application/x-mpegurl" | "audio/mpegurl" | "audio/x-mpegurl")
}

#[cfg(test)]
fn is_hls_source(node: &WebCore, url: &str, base_url: &str) -> bool {
    source_container(node, url, base_url) == Some(SourceContainer::Hls)
}

pub(crate) fn current_src(node: &WebCore, base_url: &str) -> Option<String> {
    Some(candidate_sources(node, base_url)?.next().unwrap_or_default())
}

/// The eligible resource URLs in author order, before loading or decoding.
pub(crate) fn candidate_sources<'a>(
    node: &'a WebCore,
    base_url: &'a str,
) -> Option<impl Iterator<Item = String> + 'a> {
    let kind = media_kind(&node.tag)?;
    let direct = node.attributes.get("src");
    let nested = node.children.iter().filter_map(move |child| {
        if direct.is_some() || child.tag != "source"
            || child.attributes.get("type").is_some_and(|media_type|
                can_play_type_for_kind(kind, media_type).is_empty())
        {
            return None;
        }
        child.attributes.get("src")
    });
    Some(direct.into_iter().chain(nested).map(move |src| crate::html::resolve_url(src, base_url)))
}

pub(crate) fn can_play_type(tag: &str, media_type: &str) -> Option<&'static str> {
    Some(can_play_type_for_kind(media_kind(tag)?, media_type))
}

fn can_play_type_for_kind(kind: MediaKind, media_type: &str) -> &'static str {
    if is_hls_mime(media_type) { return "maybe"; }
    let lower = media_type.to_ascii_lowercase();
    let mime = lower.split(';').next().unwrap_or("").trim();
    let playable = match kind {
        MediaKind::Video => match mime {
            "video/mp4" | "video/x-m4v" | "video/quicktime" | "application/mp4" => {
                !lower.contains("hvc1") && !lower.contains("hev1")
                    && (!lower.contains("codecs=") || lower.contains("avc1") || lower.contains("avc3")
                        || lower.contains("vp08") || lower.contains("vp09"))
            }
            "video/x-yuv4mpeg2" => true,
            "video/x-matroska" => !lower.contains("codecs="),
            "video/webm" => !lower.contains("codecs=") || lower.contains("vp8")
                || lower.contains("vp9") || lower.contains("vp09") || lower.contains("av01"),
            _ => false,
        },
        MediaKind::Audio => matches!(
            mime,
            "audio/mp4"
                | "audio/x-m4a"
                | "application/mp4"
                | "audio/webm"
                | "audio/x-matroska"
                | "audio/wav"
                | "audio/x-wav"
                | "audio/xwav"
                | "audio/wave"
                | "audio/vnd.wave"
        ),
    };
    if playable { "maybe" } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_dispatch_case_folds_extensions_and_uses_viewer_mime() {
        let doc = crate::html::parse_html("<video id=v></video>");
        let mut node = doc.find_webcore(doc.get_element_by_id("v").unwrap()).unwrap().clone();
        for (url, expected) in [
            ("https://example.test/MOVIE.MP4?name=.webm#play", SourceContainer::Mp4),
            ("file:///music/TRACK.M4A", SourceContainer::Mp4),
            ("https://example.test/MOVIE.M4V", SourceContainer::Mp4),
            ("https://example.test/MOVIE.MOV?token=1", SourceContainer::Mp4),
            ("https://example.test/MOVIE.WEBM", SourceContainer::Webm),
            ("https://example.test/TRACK.WEBA", SourceContainer::Webm),
            ("file:///music/TRACK.MKA", SourceContainer::Webm),
            ("file:///MOVIE.MKV", SourceContainer::Webm),
            ("file:///MOVIE.Y4M", SourceContainer::Y4m),
            ("https://example.test/LIVE.M3U8", SourceContainer::Hls),
            ("https://example.test/TRACK.WAV?token=1#play", SourceContainer::Wav),
            ("file:///music/TRACK.WAVE", SourceContainer::Wav),
        ] {
            assert_eq!(source_container(&node, url, ""), Some(expected));
        }
        for (mime, expected) in [
            ("Video/MP4; codecs=\"avc1.640028\"", SourceContainer::Mp4),
            ("audio/mp4", SourceContainer::Mp4),
            ("application/mp4", SourceContainer::Mp4),
            ("audio/x-m4a", SourceContainer::Mp4),
            ("Video/QuickTime; codecs=\"avc1.42E01E\"", SourceContainer::Mp4),
            ("VIDEO/WEBM", SourceContainer::Webm),
            ("audio/webm", SourceContainer::Webm),
            ("audio/x-matroska", SourceContainer::Webm),
            ("video/x-matroska", SourceContainer::Webm),
            ("video/x-yuv4mpeg2", SourceContainer::Y4m),
            ("Application/X-MpegURL", SourceContainer::Hls),
            ("AUDIO/WAV", SourceContainer::Wav),
            ("audio/x-wav", SourceContainer::Wav),
            ("audio/xwav", SourceContainer::Wav),
            ("audio/wave", SourceContainer::Wav),
            ("audio/vnd.wave", SourceContainer::Wav),
        ] {
            node.attributes.insert("data-media-type", mime);
            assert_eq!(source_container(&node, "https://example.test/resource", ""), Some(expected));
        }
        node.attributes.insert("data-media-type", "video/webm");
        assert_eq!(source_container(&node, "https://example.test/WRONG.MP4", ""), Some(SourceContainer::Webm));
        node.attributes.insert("data-media-type", "text/html");
        assert_eq!(source_container(&node, "https://example.test/MOVIE.MP4", ""), None);
        node.attributes.insert("data-media-type", "application/octet-stream");
        assert_eq!(source_container(&node, "https://example.test/MOVIE.MP4", ""), Some(SourceContainer::Mp4));
    }

    #[test]
    fn container_dispatch_uses_only_the_matching_source_mime() {
        let doc = crate::html::parse_html(
            "<audio id=a><source src=other type=video/webm><source src=track type='AUDIO/MP4; codecs=&quot;mp4a.40.2&quot;'></audio>"
        );
        let node = doc.find_webcore(doc.get_element_by_id("a").unwrap()).unwrap();
        let base = "https://example.test/music/";
        let url = current_src(node, base).unwrap();
        assert_eq!(url, "https://example.test/music/track");
        assert_eq!(source_container(node, &url, base), Some(SourceContainer::Mp4));
        assert_eq!(source_container(node, "https://example.test/music/untyped", base), None);
        assert_eq!(can_play_type("audio", "AUDIO/MP4; codecs=\"mp4a.40.2\""), Some("maybe"));
        assert_eq!(can_play_type("video", "VIDEO/WEBM; codecs=\"vp9\""), Some("maybe"));
    }

    #[test]
    fn wav_source_selection_accepts_aliases_without_advertising_missing_decoders() {
        for mime in ["audio/wav", "AUDIO/X-WAV", "audio/xwav", "audio/wave", "audio/vnd.wave"] {
            let doc = crate::html::parse_html(&format!(
                "<audio id=a><source src=track type='{mime}'></audio>"
            ));
            let node = doc.find_webcore(doc.get_element_by_id("a").unwrap()).unwrap();
            let base = "https://example.test/";
            let url = current_src(node, base).unwrap();
            assert_eq!(url, "https://example.test/track");
            assert_eq!(source_container(node, &url, base), Some(SourceContainer::Wav));
            assert_eq!(can_play_type("audio", mime), Some("maybe"));
        }
        for mime in ["audio/mpeg", "audio/mp3", "audio/aac", "audio/ogg", "application/ogg", "audio/flac"] {
            assert_eq!(can_play_type("audio", mime), Some(""));
        }
    }

    #[test]
    fn mp4_aliases_select_native_containers_but_quicktime_hevc_is_skipped() {
        for mime in ["audio/x-m4a", "application/mp4"] {
            let doc = crate::html::parse_html(&format!(
                "<audio id=a><source src=track type='{mime}'></audio>"
            ));
            let node = doc.find_webcore(doc.get_element_by_id("a").unwrap()).unwrap();
            let base = "https://example.test/";
            let url = current_src(node, base).unwrap();
            assert_eq!(url, "https://example.test/track");
            assert_eq!(source_container(node, &url, base), Some(SourceContainer::Mp4));
            assert_eq!(can_play_type("audio", mime), Some("maybe"));
        }
        let doc = crate::html::parse_html(
            "<video id=v><source src=hevc.MOV type='video/quicktime; codecs=&quot;hvc1&quot;'><source src=clip type='video/quicktime; codecs=&quot;avc1.42E01E&quot;'></video>"
        );
        let node = doc.find_webcore(doc.get_element_by_id("v").unwrap()).unwrap();
        let base = "https://example.test/";
        let url = current_src(node, base).unwrap();
        assert_eq!(url, "https://example.test/clip");
        assert_eq!(source_container(node, &url, base), Some(SourceContainer::Mp4));
        for mime in ["video/mp4", "video/quicktime", "video/x-m4v", "application/mp4"] {
            assert_eq!(can_play_type("video", &format!("{mime}; codecs=\"hvc1\"")), Some(""));
            assert_eq!(can_play_type("video", &format!("{mime}; codecs=\"hev1,avc1\"")), Some(""));
        }
    }

    #[test]
    fn hls_source_selection_uses_mime_without_a_playlist_extension() {
        let doc = crate::html::parse_html("<video id=v><source src=live type='application/vnd.apple.mpegurl'></video>");
        let node = doc.find_webcore(doc.get_element_by_id("v").unwrap()).unwrap();
        let url = current_src(node, "https://example.com/").unwrap();
        assert_eq!(url, "https://example.com/live");
        assert!(is_hls_source(node, &url, "https://example.com/"));
        assert!(!is_hls_source(node, "https://example.com/other", "https://example.com/"));
        assert_eq!(can_play_type("audio", "Application/X-MpegURL"), Some("maybe"));
        assert!(is_hls_source(node, "https://example.com/LIVE.M3U8?token=a", ""));
    }

    #[test]
    fn source_selection_skips_hevc_and_accepts_vp8() {
        let doc = crate::html::parse_html(
            "<video id=v><source src=a.mp4 type='video/mp4; codecs=&quot;hvc1&quot;'><source src=b.webm type=video/webm>Video not supported.</video>",
        );
        let node = doc
            .find_webcore(doc.get_element_by_id("v").unwrap())
            .unwrap();
        assert_eq!(current_src(node, "http://localhost/"), Some("http://localhost/b.webm".into()));
        assert_eq!(
            can_play_type("video", "video/mp4; codecs=\"hvc1\""),
            Some("")
        );
        assert_eq!(can_play_type("video", "video/webm"), Some("maybe"));
        assert_eq!(can_play_type("video", "video/webm; codecs=\"vp8\""), Some("maybe"));
        assert_eq!(can_play_type("video", "video/webm; codecs=\"vp9\""), Some("maybe"));
        assert_eq!(
            can_play_type("video", "video/mp4; codecs=\"avc1.640028\""),
            Some("maybe")
        );
    }

    #[test]
    fn selects_typed_vp9_source_and_recognizes_vp_sample_entries() {
        let doc = crate::html::parse_html(
            "<video id=v><source src=movie.webm type='video/webm; codecs=&quot;vp9&quot;'></video>",
        );
        let node = doc.find_webcore(doc.get_element_by_id("v").unwrap()).unwrap();
        assert_eq!(current_src(node, "http://localhost/websites/video/video_vp9.html"),
            Some("http://localhost/websites/video/movie.webm".into()));
        for media_type in ["video/webm; codecs=\"vp09.00.10.08\"",
            "video/mp4; codecs=\"vp09.00.10.08\"", "video/mp4; codecs=\"vp08\""] {
            assert_eq!(can_play_type("video", media_type), Some("maybe"));
        }
        assert_eq!(can_play_type("video", "video/webm; codecs=\"av01\""), Some("maybe"));
    }

    #[test]
    fn selects_typed_av1_webm_source() {
        let doc = crate::html::parse_html(
            "<video id=v><source src=spacewalk_av1.webm type='video/webm; codecs=&quot;av01&quot;'></video>",
        );
        let node = doc.find_webcore(doc.get_element_by_id("v").unwrap()).unwrap();
        assert_eq!(current_src(node, "http://localhost/websites/video/video_av1.html"),
            Some("http://localhost/websites/video/spacewalk_av1.webm".into()));
        assert_eq!(can_play_type("video", "video/webm; codecs=\"av01.0.08M.08\""), Some("maybe"));
        assert_eq!(can_play_type("video", "video/mp4; codecs=\"av01\""), Some(""));
    }
}
