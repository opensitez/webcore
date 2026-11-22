use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
};

use baby_js::{
    Context, Control, ScopedHost, Value,
    module::{ModuleContents, ModuleGraph, ModulePhase, ModuleRequest, ModuleSource},
};

use crate::{
    dom::paint_worklet::{PaintCanvas, PaintHost, PaintWork, ReplayPaintModule, ReplayPaintModules},
    renderer::Renderer,
    types::Document,
};

use super::{MAX_JOBS, TEST_RANDOM_SEED, canvas, canvas_filter, load_module};

#[derive(Default)]
pub(in crate::replay_runner) struct PaintWorklets {
    realm: Option<PaintRealm>,
    root: PathBuf,
    page_dir: PathBuf,
    loaded: HashSet<String>,
    oracle_modules: Vec<ReplayPaintModule>,
}

struct PaintRealm {
    context: Context,
    host: ScopedHost,
    paint: Value,
    finish_paint: Value,
}

impl PaintRealm {
    fn new(ratio: f32) -> Result<Self, String> {
        let mut context = Context::new();
        context.set_math_random_seed(TEST_RANDOM_SEED);
        let host = ScopedHost::default();
        let initialize = context
            .eval_ecmascript(include_str!("replay_context_paint.js"))
            .map_err(|error| error.to_string())?;
        let native = host.function(&context, "paintWorklet", 1, "paint worklet");
        let bindings = context
            .call(&initialize, vec![native, Value::Number(f64::from(ratio))])
            .map_err(|error| error.to_string())?;
        let Value::Object(bindings) = bindings else {
            return Err("Invalid paint worklet bindings".into());
        };
        Ok(Self {
            context,
            host,
            paint: bindings.get("paint").expect("paint worklet callback"),
            finish_paint: bindings.get("finishPaint").expect("paint worklet cleanup"),
        })
    }
}

impl PaintWorklets {
    pub(super) fn set_base(&mut self, root: &Path, page_dir: &Path) {
        self.root = root.to_path_buf();
        self.page_dir = page_dir.to_path_buf();
    }

    pub(super) fn add_module(
        &mut self,
        document: &mut Document,
        url: &str,
        blob: Option<String>,
    ) -> Result<(), String> {
        let inline_source = blob.clone();
        let source = if let Some(text) = blob {
            let key = url
                .strip_prefix("blob:webcore/")
                .ok_or("Invalid worklet object URL")?;
            if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("Invalid worklet object URL".into());
            }
            ModuleSource {
                id: self
                    .page_dir
                    .join(format!(".webcore-paint-{key}.js"))
                    .to_string_lossy()
                    .into_owned(),
                contents: ModuleContents::JavaScript(text),
            }
        } else {
            let specifier = if url.starts_with(['.', '/']) {
                url.to_owned()
            } else {
                format!("./{url}")
            };
            if url.contains(':') || url.starts_with("//") {
                return Err("Unsupported worklet module URL".into());
            }
            let request = ModuleRequest {
                specifier: specifier.encode_utf16().collect(),
                attributes: Vec::new(),
                phase: ModulePhase::Evaluation,
            };
            load_module(&self.root, &self.page_dir, None, &request)
                .map_err(|error| error.to_string())?
        };
        let id = source.id.clone();
        if self.loaded.contains(&id) {
            return Ok(());
        }
        let root = self.root.clone();
        let page_dir = self.page_dir.clone();
        let graph = ModuleGraph::link(source, |referrer, request| {
            load_module(&root, &page_dir, Some(referrer), request)
        })
        .map_err(|error| error.to_string())?;
        if self.realm.is_none() {
            self.realm = Some(PaintRealm::new(document.device_pixel_ratio)?);
        }
        let realm = self.realm.as_mut().expect("paint realm initialized");
        let document = RefCell::new(document);
        let result = realm.host.with_dispatch(
            |_, _, _, args| {
                let [
                    Value::String(operation),
                    Value::String(name),
                    Value::String(metadata),
                ] = args.as_slice()
                else {
                    return Err(Control::Bail("invalid paint worklet registration".into()));
                };
                if &**operation != "register" {
                    return Err(Control::Bail("paint context outside a callback".into()));
                }
                let metadata: serde_json::Value = serde_json::from_str(metadata)
                    .map_err(|error| Control::Bail(error.to_string()))?;
                let list = |key: &str| {
                    metadata[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|value| value.as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                };
                let result = document.borrow_mut().register_paint(
                    name,
                    &list("properties"),
                    &list("arguments"),
                    metadata["alpha"].as_bool().unwrap_or(true),
                );
                Ok(result
                    .err()
                    .map_or(Value::Null, |error| Value::String(error.name().into())))
            },
            || {
                let evaluation = realm
                    .context
                    .evaluate_module_async(&graph)
                    .map_err(|error| error.to_string())?;
                realm
                    .context
                    .run_jobs(MAX_JOBS)
                    .map_err(|error| error.to_string())?;
                evaluation
                    .completion
                    .result()
                    .ok_or_else(|| "Paint worklet module did not settle".to_string())?
                    .map(|_| ())
                    .map_err(|value| value.to_string())
            },
        );
        self.oracle_modules.push(ReplayPaintModule {
            url: url.to_owned(),
            inline_source,
            error: result.as_ref().err().cloned(),
        });
        result?;
        self.loaded.insert(id);
        Ok(())
    }

    pub(super) fn take_oracle_modules(&mut self) -> Option<ReplayPaintModules> {
        (!self.oracle_modules.is_empty()).then(|| ReplayPaintModules {
            root: self.root.clone(),
            page_dir: self.page_dir.clone(),
            entries: std::mem::take(&mut self.oracle_modules),
        })
    }

    pub(in crate::replay_runner) fn from_oracle(
        document: &mut Document,
        snapshot: &ReplayPaintModules,
    ) -> Result<Self, &'static str> {
        let mut host = Self::default();
        host.set_base(&snapshot.root, &snapshot.page_dir);
        for module in &snapshot.entries {
            let result = host.add_module(document, &module.url, module.inline_source.clone());
            if result.err() != module.error {
                return Err("paint worklet module replay");
            }
        }
        Ok(host)
    }

    pub(in crate::replay_runner) fn render(
        &mut self,
        document: &mut Document,
        renderer: &mut Renderer,
        pixmap: &mut tiny_skia::Pixmap,
    ) {
        renderer.render(document, pixmap, 1.0);
        for _ in 0..3 {
            let changed = document.run_paint_worklets(self);
            let damage = document.take_paint_damage();
            if !changed && damage.is_empty() {
                break;
            }
            renderer.invalidate_resource_paint_rects(&damage);
            renderer.invalidate_paint_only_display_list();
            renderer.render(document, pixmap, 1.0);
        }
    }
}

impl PaintHost for PaintWorklets {
    fn paint(&mut self, work: &PaintWork, bitmap: &mut PaintCanvas) -> bool {
        let Some(realm) = self.realm.as_mut() else {
            return false;
        };
        let bitmap = RefCell::new(bitmap);
        let values = |items: &[crate::css::ReifiedValue]| {
            items
                .iter()
                .map(|item| serde_json::json!([item.class, item.text]))
                .collect::<Vec<_>>()
        };
        let properties = work
            .properties
            .iter()
            .map(|(name, items)| serde_json::json!([name, values(items)]))
            .collect::<Vec<_>>();
        let arguments = work
            .arguments
            .iter()
            .map(|items| values(items).into_iter().next())
            .collect::<Vec<_>>();
        let metadata = serde_json::json!({ "properties": properties, "arguments": arguments });
        let args = vec![
            Value::String(work.name.clone().into()),
            Value::Number(f64::from(work.width)),
            Value::Number(f64::from(work.height)),
            Value::String(metadata.to_string().into()),
        ];
        let result = realm.host.with_dispatch(
            |_, _, _, args| {
                let Some(Value::String(operation)) = args.first() else {
                    return Err(Control::Bail("invalid paint canvas operation".into()));
                };
                if &**operation == "filter" {
                    return match args.get(1) {
                        Some(Value::String(input)) => canvas_filter(input),
                        _ => Err(Control::Bail("invalid paint filter".into())),
                    };
                }
                bitmap
                    .borrow_mut()
                    .with_context(|context| canvas::draw(context, operation, &args[1..]))
                    .unwrap_or(Ok(Value::Null))
            },
            || {
                let painted = realm.context.call(&realm.paint, args);
                // HTML Worklets §11.3.1.1 runs a checkpoint after invoking an
                // author method. Keep this invocation's bitmap available to
                // its jobs until the checkpoint finishes.
                let checkpoint = realm.context.run_jobs(MAX_JOBS);
                let finished = realm.context.call(&realm.finish_paint, vec![]);
                painted.and(checkpoint).and(finished)
            },
        );
        match result {
            Ok(_) => true,
            Err(error) => {
                crate::script_replay::replay_position::log_error(
                    crate::script_replay::replay_position::JsError {
                        kind: None,
                        message: error.to_string(),
                        at: None,
                        task: "paint worklet".into(),
                    },
                );
                false
            }
        }
    }
}
