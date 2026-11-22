use std::sync::{Arc, Mutex};

use baby_js::{Context, Value, Vm, VmResult};

use crate::types::{CustomElement, Document};

#[derive(Clone, Default)]
pub(super) struct Reactions(Arc<Mutex<Vec<Reaction>>>);

pub(super) struct Definition {
    pub(super) name: String,
    pub(super) observed: Vec<String>,
    pub(super) reactions: Reactions,
}

struct Reaction {
    phase: &'static str,
    id: u32,
    definition: String,
    attribute: Option<(String, Option<String>, Option<String>)>,
}

impl Definition {
    fn enqueue(&self, phase: &'static str, id: u32, attribute: Option<(String, Option<String>, Option<String>)>) {
        self.reactions.0.lock().unwrap().push(Reaction {
            phase,
            id,
            definition: self.name.clone(),
            attribute,
        });
    }
}

impl CustomElement for Definition {
    fn observed_attribute_names(&self) -> Vec<&str> {
        self.observed.iter().map(String::as_str).collect()
    }

    fn observes_attribute(&self, name: &str) -> bool {
        self.observed.iter().any(|observed| observed == name)
    }

    fn requires_upgrade_completion(&self) -> bool {
        true
    }

    fn construct(&self, _document: &mut Document, id: u32) {
        self.enqueue("upgrade", id, None);
    }

    fn connected_callback(&self, _document: &mut Document, id: u32) {
        self.enqueue("connected", id, None);
    }

    fn disconnected_callback(&self, _document: &mut Document, id: u32) {
        self.enqueue("disconnected", id, None);
    }

    fn attribute_changed_callback(
        &self, _document: &mut Document, id: u32, name: &str, old: Option<&str>, new: Option<&str>,
    ) {
        self.enqueue("attribute", id, Some((name.into(), old.map(str::to_owned), new.map(str::to_owned))));
    }
}

impl Reactions {
    pub(super) fn deliver(&self, context: &mut Context, lifecycle: &Value) -> VmResult<(), Value> {
        let reactions = std::mem::take(&mut *self.0.lock().unwrap());
        if reactions.is_empty() {
            return Ok(());
        }
        let value = context.create_array(reactions.into_iter().map(|reaction| {
            let mut values = vec![
                Value::String(reaction.phase.into()),
                Value::Number(f64::from(reaction.id)),
                Value::String(reaction.definition.into()),
            ];
            if let Some((name, old, new)) = reaction.attribute {
                values.extend([
                    Value::String(name.into()),
                    old.map_or(Value::Null, |value| Value::String(value.into())),
                    new.map_or(Value::Null, |value| Value::String(value.into())),
                ]);
            }
            context.create_array(values)
        }).collect());
        let result = Vm::call(context, lifecycle, Value::Undefined, vec![
            Value::String("custom-element-reactions".into()), value,
        ]);
        result.map(|_| ())
    }
}
