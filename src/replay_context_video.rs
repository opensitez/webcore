//! Present the initial decoded video frame when Replay has no browser frame pump.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use reqwest::Url;

use crate::types::Document;
use crate::video::{self, SourceContainer, StreamingVideoDecoder, VideoFrame};

pub(crate) fn present_initial_frames(document: &mut Document, corpus: &Path, page: &str) -> bool {
    let ids: Vec<_> = document.media_states.keys().copied().collect();
    let mut presented = false;
    for id in ids {
        let Some(node) = document.find_webcore(id).filter(|node| node.tag == "video") else {
            continue;
        };
        let paused = document.media_states[&id].paused;
        if paused && (crate::html::image_fallback_source(node).is_some()
            || document.media_preload(id).as_deref() == Some("none"))
        {
            continue;
        }
        let Some(sources) = video::candidate_sources(node, &document.base_url) else { continue };
        let candidates: Vec<_> = sources.enumerate().filter_map(|(index, source)| {
            let container = video::source_container(node, &source, &document.base_url)?;
            Some((index, source, container))
        }).collect();
        for (index, source, container) in candidates {
            let Some(mut decoder) = video_decoder(container) else { continue };
            let Some(reader) = open_source(corpus, page, &source) else { continue };
            if let Some(frame) = first_frame(reader, decoder.as_mut())
                && document.media_present_video_frame(id, frame)
            {
                document.record_presented_media_source(id, (index != 0).then_some(source));
                presented = true;
                break;
            }
        }
    }
    presented
}

fn video_decoder(container: SourceContainer) -> Option<Box<dyn StreamingVideoDecoder>> {
    match container {
        SourceContainer::Mp4 => Some(Box::new(video::mp4_video::Mp4VideoDecoder::new())),
        SourceContainer::Webm => Some(Box::new(video::webm::WebmVideoDecoder::new())),
        SourceContainer::Y4m => Some(Box::new(video::y4m::Y4mStream::new())),
        SourceContainer::Wav | SourceContainer::Hls => None,
    }
}

fn open_source(corpus: &Path, page: &str, source: &str) -> Option<Box<dyn Read>> {
    let page = Url::parse(page).ok()?;
    if crate::replay_runner::is_wpt_http_url(&page) {
        let source = Url::parse(source).ok()?;
        if !crate::replay_runner::is_wpt_http_url(&source) || page.origin() != source.origin() {
            return None;
        }
        let response = super::font_loading::wpt_binary_client()?.get(source)
            .header("Sec-Fetch-Dest", "video")
            .send().ok()?.error_for_status().ok()?;
        return Some(Box::new(response));
    }

    let directory = page.to_file_path().ok()?.canonicalize().ok()?;
    let path = crate::loading::local_resource_path(source).ok()?;
    if !path.is_absolute() { return None; }
    let path = path.canonicalize().ok()?;
    let in_corpus = corpus.canonicalize().is_ok_and(|root| path.starts_with(root));
    if !(in_corpus || path.starts_with(&directory)) || !path.is_file() {
        return None;
    }
    Some(Box::new(File::open(path).ok()?))
}

fn first_frame(reader: impl Read, decoder: &mut dyn StreamingVideoDecoder) -> Option<VideoFrame> {
    // Use the same input bound as Replay's binary resource path, while
    // decoding incrementally and stopping at the first presented picture.
    let mut reader = reader.take(256 * 1024 * 1024);
    let mut buffer = [0; 16 * 1024];
    loop {
        let n = reader.read(&mut buffer).ok()?;
        if n == 0 {
            return None;
        }
        let mut input = &buffer[..n];
        loop {
            let frames = decoder.push(input).inspect_err(|error| {
                if std::env::var_os("WEBCORE_TRACE_VIDEO_DELIVERY").is_some() {
                    eprintln!("Replay video decode: {error:?}");
                }
            }).ok()?;
            if let Some(frame) = frames.into_iter().next() {
                return Some(frame);
            }
            if !decoder.has_buffered_samples() {
                break;
            }
            input = &[];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_video_source_fallback_presents_native_video_dimensions() {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
        let base = Url::from_directory_path(&corpus).unwrap();
        let mut renderer = crate::renderer::Renderer::new();
        let mut document = renderer.load_html_with_base(
            "<video id=clip autoplay><source src=media/missing.webm type=video/webm>
             <source src=media/white.mp4 type=video/mp4></video>",
            base.as_str(), 800.0, 600.0,
        );
        let clip = document.get_element_by_id("clip").expect("authored video");
        assert_eq!(document.media_states.get(&clip).map(|state| state.paused), Some(false));
        assert!(document.media_current_src(clip).unwrap().ends_with("/media/missing.webm"));
        assert!(present_initial_frames(&mut document, &corpus, base.as_str()));
        assert!(document.media_current_src(clip).unwrap().ends_with("/media/white.mp4"));
        renderer.layout_engine().layout(&mut document, 800.0);
        let node = document.find_webcore(clip).unwrap();
        assert_eq!((node.image_width, node.image_height), (320, 240));
        let rect = document.get_bounding_client_rect(clip).unwrap();
        assert_eq!((rect.w, rect.h), (320.0, 240.0));
        assert!(document.media_load(clip));
        assert!(document.media_current_src(clip).unwrap().ends_with("/media/missing.webm"));
    }
}
