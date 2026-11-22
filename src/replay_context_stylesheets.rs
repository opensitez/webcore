use std::{path::{Path, PathBuf}, sync::Arc};

use crate::{css::{MediaConditions, Stylesheet}, StylesheetLoader};
use reqwest::Url;

pub(super) fn load(requested: &str, root: Option<PathBuf>, origin: Option<String>) -> Option<(String, Stylesheet)> {
    let (text, url) = read(requested, root.as_deref(), origin.as_deref())?;
    let imports: StylesheetLoader = Arc::new(move |source| {
        read(source, root.as_deref(), origin.as_deref()).map(|(text, _)| text)
            .ok_or_else(|| format!("could not load stylesheet {source}"))
    });
    let sheet = crate::parse_complete_stylesheet(&text, &url, &MediaConditions::default(), &imports);
    Some((url, sheet))
}

fn read(source: &str, root: Option<&Path>, origin: Option<&str>) -> Option<(String, String)> {
    if source.starts_with("data:") {
        let text = crate::loading::fetch_text_resource(source, None).ok()?;
        return Some((text, source.to_owned()));
    }
    if let Ok(url) = Url::parse(source) && crate::replay_runner::is_wpt_http_url(&url) {
        // Script can inspect the installed sheet through CSSOM. Share the
        // strict, same-origin replay transport until sheets carry CORS state.
        if origin? != url.origin().ascii_serialization() { return None; }
        let response = super::font_loading::wpt_binary_client()?.get(url)
            .header("Accept", "text/css,*/*;q=0.1")
            .header("Sec-Fetch-Dest", "style")
            .send().ok()?.error_for_status().ok()?;
        let final_url = response.url().as_str().to_owned();
        let content_type = response.headers().get(reqwest::header::CONTENT_TYPE)?
            .to_str().ok()?.parse::<mime::Mime>().ok()?;
        if content_type.essence_str() != "text/css" { return None; }
        let encoding = content_type.get_param(mime::CHARSET)
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_str().as_bytes()));
        let bytes = super::font_loading::read_resource(response)?;
        return Some((crate::loading::decode_replay_stylesheet(&bytes, encoding), final_url));
    }

    let path = match Url::parse(source) {
        Ok(url) => url.to_file_path().ok()?,
        Err(_) => PathBuf::from(source.split(['?', '#']).next()?),
    }.canonicalize().ok()?;
    if !path.starts_with(root?) || !path.is_file() { return None; }
    let file = std::fs::File::open(path).ok()?;
    let bytes = super::font_loading::read_resource(file)?;
    Some((crate::loading::decode_replay_stylesheet(&bytes, None), source.to_owned()))
}
