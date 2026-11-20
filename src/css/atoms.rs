//! Interned names. Each distinct name maps to one `Atom` for the life of the
//! process, so selector matching compares integers instead of strings.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Atom(u32);

static TABLE: LazyLock<RwLock<HashMap<Box<str>, u32>>> = LazyLock::new(Default::default);

pub(crate) fn intern(name: &str) -> Atom {
    if let Some(&atom) = TABLE.read().unwrap_or_else(|poisoned| poisoned.into_inner()).get(name) {
        return Atom(atom);
    }
    let mut table = TABLE.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    let next = table.len() as u32;
    Atom(*table.entry(name.into()).or_insert(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_names_share_an_atom_and_distinct_names_do_not() {
        assert_eq!(intern("atom-test-a"), intern(&String::from("atom-test-a")));
        assert_ne!(intern("atom-test-a"), intern("atom-test-b"));
        assert_ne!(intern("atom-test-a"), intern("Atom-test-a"));
    }
}
