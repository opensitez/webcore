use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use baby_js::{Context, Value, Vm};
use reqwest::{Url, blocking::Client, redirect::Policy};

use crate::{
    css::{FontFaceDecl, FontFaceSourceKind},
    renderer::Renderer,
    types::Document,
};

// Replay's ArrayBuffer backing store has this same byte-length limit. Do
// not read more I/O data than the receiving buffer can hold.
const MAX_RESOURCE_BYTES: u64 = 256 * 1024 * 1024;

struct Resource {
    status: u16,
    url: Url,
    bytes: Vec<u8>,
}

#[derive(Debug)]
enum ResourceBase {
    Checkout {
        directory: PathBuf,
        root_url: Url,
        page: Url,
    },
    Served(Url),
}

impl ResourceBase {
    fn new(wpt_root: &Path, page_dir: &Path, page_url: Option<&str>) -> Option<Self> {
        let directory = wpt_root.canonicalize().ok()?;
        let canonical_page_dir = page_dir.canonicalize().ok()?;
        if !canonical_page_dir.starts_with(&directory) {
            return None;
        }
        if let Some(page) = page_url.and_then(|url| Url::parse(url).ok())
            && crate::replay_runner::is_wpt_http_url(&page)
        {
            return Some(Self::Served(page));
        }
        let root_url = Url::from_directory_path(&directory).ok()?;
        let page = Url::from_directory_path(&canonical_page_dir).ok()?;
        Some(Self::Checkout {
            directory,
            root_url,
            page,
        })
    }

    fn fetch(&self, source: &str) -> Option<Resource> {
        match self {
            Self::Checkout {
                directory,
                root_url,
                page,
            } => {
                let url = match source.strip_prefix('/') {
                    Some(relative) if !relative.starts_with('/') => root_url.join(relative),
                    _ => page.join(source),
                }
                .ok()?;
                let resolved = url.to_file_path().ok()?;
                // Reject a resolved location outside the permitted root
                // before opening it, including paths through symlinks.
                let path = match resolved.canonicalize() {
                    Ok(path) if path.starts_with(directory) => path,
                    Ok(_) => return None,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            && resolved.starts_with(directory) =>
                    {
                        return Some(Resource {
                            status: 404,
                            url,
                            bytes: Vec::new(),
                        });
                    }
                    Err(_) => return None,
                };
                let metadata = std::fs::metadata(&path).ok()?;
                if !metadata.is_file() || metadata.len() > MAX_RESOURCE_BYTES {
                    return None;
                }
                let file = File::open(path).ok()?;
                Some(Resource {
                    status: 200,
                    url,
                    bytes: read_resource(file)?,
                })
            }
            Self::Served(page) => {
                let url = page.join(source).ok()?;
                if !crate::replay_runner::is_wpt_http_url(&url) || url.origin() != page.origin() {
                    return None;
                }
                let response = wpt_binary_client()?.get(url).send().ok()?;
                Some(Resource {
                    status: response.status().as_u16(),
                    url: response.url().clone(),
                    bytes: read_resource(response)?,
                })
            }
        }
    }
}

pub(super) fn read_resource(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_RESOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_RESOURCE_BYTES).then_some(bytes)
}

pub(super) fn wpt_binary_client() -> Option<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let policy = Policy::custom(|attempt| {
                if attempt.previous().len() >= 10
                    || !crate::replay_runner::is_wpt_http_url(attempt.url())
                {
                    return attempt.error("invalid resource redirect");
                }
                let Some(initial) = attempt.previous().first() else {
                    return attempt.stop();
                };
                if initial.origin() != attempt.url().origin() {
                    return attempt.error("resource redirect changed origin");
                }
                attempt.follow()
            });
            crate::replay_runner::configure_wpt_http_client(
                Client::builder()
                    .redirect(policy)
                    .timeout(Duration::from_secs(30)),
            )
            .build()
            .ok()
        })
        .as_ref()
}

#[derive(Default)]
pub(super) struct FontLoading {
    resources: Option<ResourceBase>,
    faces: Vec<Face>,
}

struct Face {
    declaration: FontFaceDecl,
    input: Option<Input>,
    loaded: Option<Arc<Vec<u8>>>,
    in_set: bool,
}

enum Input {
    Binary(Vec<u8>),
    Url,
}

impl FontLoading {
    pub(super) fn call(
        &mut self,
        context: &Context,
        doc: &mut Document,
        renderer: Option<&mut Renderer>,
        operation: &str,
        args: &[Value],
    ) -> Value {
        let text = |index| match args.get(index) {
            Some(Value::String(value)) => Some(value.to_string()),
            Some(Value::Utf16String(value)) => Some(String::from_utf16_lossy(value)),
            _ => None,
        };
        let id = match args.first() {
            Some(Value::Number(value)) if *value >= 0.0 && value.fract() == 0.0 => {
                Some(*value as usize)
            }
            _ => None,
        };
        match operation {
            "fontFetchResource" => text(0).map_or(Value::Null, |url| self.fetch(context, &url)),
            "fontFaceCreate" => {
                let (
                    Some(family),
                    Some(source),
                    Some(weight),
                    Some(style),
                    Some(stretch),
                    Some(range),
                ) = (text(0), args.get(1), text(2), text(3), text(4), text(5))
                else {
                    return Value::Null;
                };
                self.create(context, &family, source, &weight, &style, &stretch, &range)
                    .map_or(Value::Null, |id| Value::Number(id as f64))
            }
            "fontFaceLoad" | "fontFaceAdd" => {
                let Some(id) = id else {
                    return Value::String("InvalidStateError".into());
                };
                let result = if operation == "fontFaceLoad" {
                    self.load(id, doc, renderer)
                } else {
                    self.add(id, doc, renderer)
                };
                result
                    .err()
                    .map_or(Value::Null, |label| Value::String(label.into()))
            }
            _ => Value::Null,
        }
    }

    pub(super) fn set_base(&mut self, wpt_root: &Path, page_dir: &Path, page_url: Option<&str>) {
        self.resources = ResourceBase::new(wpt_root, page_dir, page_url);
    }

    pub(super) fn fetch(&self, context: &Context, source: &str) -> Value {
        let Some(resource) = self.resources.as_ref().and_then(|base| base.fetch(source)) else {
            return Value::Null;
        };
        let Ok(bytes) = context.array_buffer_from_bytes(resource.bytes) else {
            return Value::Null;
        };
        context.create_array(vec![
            Value::Number(f64::from(resource.status)),
            Value::String(resource.url.as_str().into()),
            bytes,
        ])
    }

    pub(super) fn create(
        &mut self,
        context: &Context,
        family: &str,
        source: &Value,
        weight: &str,
        style: &str,
        stretch: &str,
        unicode_range: &str,
    ) -> Option<usize> {
        let family = crate::css::font_face::parse_font_face_family(family)?;
        let mut declaration = FontFaceDecl {
            family,
            weight: Some(weight.to_owned()),
            style: Some(crate::css::font_face::normalize_font_style(style, true)?),
            stretch: Some(stretch.to_owned()),
            unicode_range: Some(unicode_range.to_owned()),
            ..FontFaceDecl::default()
        };
        let input = match source {
            Value::String(text) => Self::url_input(text.to_string(), &mut declaration)?,
            Value::Utf16String(text) => {
                Self::url_input(String::from_utf16_lossy(text), &mut declaration)?
            }
            _ => Input::Binary(context.copy_array_buffer_bytes(source).ok()?),
        };
        let id = self.faces.len();
        self.faces.push(Face {
            declaration,
            input: Some(input),
            loaded: None,
            in_set: false,
        });
        Some(id)
    }

    fn url_input(src: String, declaration: &mut FontFaceDecl) -> Option<Input> {
        let sources = crate::css::parse_font_face_sources(&src);
        if sources.is_empty() {
            return None;
        }
        declaration.src = src;
        declaration.sources = sources;
        Some(Input::Url)
    }

    pub(super) fn add(
        &mut self,
        id: usize,
        doc: &mut Document,
        renderer: Option<&mut Renderer>,
    ) -> Result<(), &'static str> {
        let face = self.faces.get_mut(id).ok_or("InvalidStateError")?;
        if !face.in_set {
            if let Some(bytes) = &face.loaded {
                install_face(&face.declaration, bytes, doc, renderer)?;
            }
            face.in_set = true;
        }
        Ok(())
    }

    pub(super) fn load(
        &mut self,
        id: usize,
        doc: &mut Document,
        renderer: Option<&mut Renderer>,
    ) -> Result<(), &'static str> {
        let face = self.faces.get_mut(id).ok_or("InvalidStateError")?;
        if face.loaded.is_some() {
            return Ok(());
        }
        let page_url = doc.base_url.clone();
        let bytes = match face.input.take().ok_or("InvalidStateError")? {
            Input::Binary(bytes) => prepare_font(bytes, &page_url).ok_or("SyntaxError")?,
            Input::Url => {
                let resources = self.resources.as_ref().ok_or("NetworkError")?;
                face.declaration
                    .sources
                    .iter()
                    .find_map(|source| {
                        let FontFaceSourceKind::Url(url) = &source.kind else {
                            return None;
                        };
                        let result = resources.fetch(url)?;
                        if !(200..=299).contains(&result.status) {
                            return None;
                        }
                        prepare_font(result.bytes, &page_url)
                    })
                    .ok_or("NetworkError")?
            }
        };
        if face.in_set {
            install_face(&face.declaration, &bytes, doc, renderer)?;
        }
        face.loaded = Some(bytes);
        Ok(())
    }
}

fn prepare_font(bytes: Vec<u8>, page_url: &str) -> Option<Arc<Vec<u8>>> {
    let decoded = crate::layout::decode_font_bytes_for_page(Arc::new(bytes), page_url)?;
    let mut database = fontdb::Database::new();
    let faces = database.load_font_source(fontdb::Source::Binary(decoded.clone()));
    (!faces.is_empty()).then_some(decoded)
}

fn install_face(
    face: &FontFaceDecl,
    bytes: &Arc<Vec<u8>>,
    doc: &mut Document,
    renderer: Option<&mut Renderer>,
) -> Result<(), &'static str> {
    if let Some(renderer) = renderer {
        if !crate::layout::load_font_face_bytes(&mut renderer.font_system, face, bytes.clone()) {
            return Err("SyntaxError");
        }
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        renderer.invalidate_display_list();
    }
    if !doc.canvas_surfaces.with_text_font_system(|fonts| {
        crate::layout::load_font_face_bytes(fonts, face, bytes.clone())
    }) {
        return Err("SyntaxError");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wpt_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt")
    }

    #[test]
    fn fetch_reads_the_actual_checkout_resource_and_rejects_outside_urls() {
        let root = wpt_root();
        let base = ResourceBase::new(&root, &root.join("css/css-font-loading"), None).unwrap();
        let ahem = std::fs::read(root.join("fonts/Ahem.ttf")).unwrap();
        let rooted = base.fetch("/fonts/Ahem.ttf?check").unwrap();
        let relative = base.fetch("../../fonts/Ahem.ttf").unwrap();
        assert_eq!(rooted.status, 200);
        assert_eq!(rooted.bytes, ahem);
        assert_eq!(relative.bytes, ahem);
        assert_eq!(
            base.fetch("/fonts/nonexistent-font-fixture.ttf")
                .unwrap()
                .status,
            404
        );
        assert!(base.fetch("../../../README.md").is_none());
        assert!(
            base.fetch("https://web-platform.test/fonts/Ahem.ttf")
                .is_none()
        );
    }

    #[test]
    fn binary_and_url_font_faces_register_real_canvas_metrics_and_ink() {
        let root = wpt_root();
        let page_dir = root.join("css/css-font-loading");
        let ahem = std::fs::read(root.join("fonts/Ahem.ttf")).unwrap();
        let context = Context::new();
        let render = |source: Value, add_before_load: bool| {
            let mut renderer = Renderer::new();
            let mut doc = renderer.load_html(
                "<!doctype html><canvas id=canvas width=110 height=80></canvas>",
                200.0,
            );
            let canvas_id = doc.get_element_by_id("canvas").unwrap();
            let mut loading = FontLoading::default();
            loading.set_base(&root, &page_dir, None);
            let face = loading
                .create(
                    &context,
                    "Replay Ahem Alias",
                    &source,
                    "normal",
                    "normal",
                    "normal",
                    "U+0-10FFFF",
                )
                .unwrap();
            let measure = |doc: &mut Document| {
                doc.with_canvas_2d(canvas_id, |canvas| {
                    canvas.set_font_css(r#"36px "Replay Ahem Alias""#);
                    canvas.measure_text("AB").width
                })
                .unwrap()
            };
            let fallback = measure(&mut doc);
            assert!(
                (fallback - 72.0).abs() > 1.0,
                "unregistered fallback was {fallback}"
            );
            if add_before_load {
                loading.add(face, &mut doc, Some(&mut renderer)).unwrap();
                assert_eq!(measure(&mut doc), fallback);
                loading.load(face, &mut doc, Some(&mut renderer)).unwrap();
            } else {
                loading.load(face, &mut doc, Some(&mut renderer)).unwrap();
                assert_eq!(measure(&mut doc), fallback);
                loading.add(face, &mut doc, Some(&mut renderer)).unwrap();
            }
            assert!((measure(&mut doc) - 72.0).abs() < 0.01);
            doc.with_canvas_2d(canvas_id, |canvas| canvas.fill_text("AB", 8.0, 50.0))
                .unwrap();
            let pixels = doc
                .find_webcore(canvas_id)
                .unwrap()
                .image_data
                .as_ref()
                .unwrap();
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
            pixels.clone()
        };
        let binary = context.array_buffer_from_bytes(ahem).unwrap();
        assert_eq!(
            render(binary, true),
            render(Value::String("url(/fonts/Ahem.ttf)".into()), false)
        );
    }
}
