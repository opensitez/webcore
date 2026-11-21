//! CSSOM declaration-block model behind an element's inline `style`.
//!
//! The `style` attribute string remains the storage the cascade parses, so
//! nothing here is retained per element: every CSSOM call parses the attribute
//! into a [`Block`], answers or mutates, and (for mutations) writes the block
//! back. The block follows CSSOM-1 §6.7:
//!
//! * shorthands expand into their longhands when parsed or set;
//! * a shorthand containing `var()`/`env()` stays one *pending* declaration
//!   whose longhands read back as the empty string;
//! * `all` stays one declaration covering every longhand except `direction`,
//!   `unicode-bidi` and custom properties (it is not expanded into ~400
//!   longhands; see the deviations below);
//! * `getPropertyValue(shorthand)` serializes only when every longhand is set
//!   with the same priority and the shorthand can represent the values;
//! * `cssText` uses "serialize a CSS declaration block", preferring the
//!   shortest shorthand whose longhands are all present.
//!
//! Two serializations exist because the attribute is re-parsed by the
//! cascade: [`Block::css_text`] is the exact CSSOM text (pending longhands
//! serialize as `name: ;`), while [`Block::storage_text`] keeps pending
//! shorthands as their authored source so substitution still happens.
//! Legacy shorthands (`page-break-*`) are never used for serialization
//! (css-cascade-5 §legacy shorthand).
//!
//! Deviations: `all` is not expanded, so `length` counts it once and a
//! longhand removed after `all` keeps its `all` value; removing one longhand
//! of a pending shorthand removes the whole pending declaration.

use super::api::InlineStyleDecl;
use std::collections::HashMap;
use std::sync::LazyLock;

const BORDER_IMAGE_INITIAL: &str = "none";

fn generic_longhands(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "border-width" => &["border-top-width", "border-right-width", "border-bottom-width", "border-left-width"],
        "border-style" => &["border-top-style", "border-right-style", "border-bottom-style", "border-left-style"],
        "border-color" => &["border-top-color", "border-right-color", "border-bottom-color", "border-left-color"],
        "border-radius" => &["border-top-left-radius", "border-top-right-radius",
            "border-bottom-right-radius", "border-bottom-left-radius"],
        "scroll-padding" => &["scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left"],
        "scroll-margin" => &["scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left"],
        "overflow" => &["overflow-x", "overflow-y"],
        "overflow-clip-margin" => &["overflow-clip-margin-top", "overflow-clip-margin-right",
            "overflow-clip-margin-bottom", "overflow-clip-margin-left"],
        "overflow-clip-margin-block" => &["overflow-clip-margin-block-start", "overflow-clip-margin-block-end"],
        "overflow-clip-margin-inline" => &["overflow-clip-margin-inline-start", "overflow-clip-margin-inline-end"],
        "overscroll-behavior" => &["overscroll-behavior-x", "overscroll-behavior-y"],
        "flex" => &["flex-grow", "flex-shrink", "flex-basis"],
        "flex-flow" => &["flex-direction", "flex-wrap"],
        "margin-block" => &["margin-block-start", "margin-block-end"],
        "margin-inline" => &["margin-inline-start", "margin-inline-end"],
        "padding-block" => &["padding-block-start", "padding-block-end"],
        "padding-inline" => &["padding-inline-start", "padding-inline-end"],
        "inset-block" => &["inset-block-start", "inset-block-end"],
        "inset-inline" => &["inset-inline-start", "inset-inline-end"],
        "border-block-width" => &["border-block-start-width", "border-block-end-width"],
        "border-block-style" => &["border-block-start-style", "border-block-end-style"],
        "border-block-color" => &["border-block-start-color", "border-block-end-color"],
        "border-inline-width" => &["border-inline-start-width", "border-inline-end-width"],
        "border-inline-style" => &["border-inline-start-style", "border-inline-end-style"],
        "border-inline-color" => &["border-inline-start-color", "border-inline-end-color"],
        "border-block" => &["border-block-start-width", "border-block-end-width", "border-block-start-style",
            "border-block-end-style", "border-block-start-color", "border-block-end-color"],
        "border-inline" => &["border-inline-start-width", "border-inline-end-width", "border-inline-start-style",
            "border-inline-end-style", "border-inline-start-color", "border-inline-end-color"],
        "border-block-start" => &["border-block-start-width", "border-block-start-style", "border-block-start-color"],
        "border-block-end" => &["border-block-end-width", "border-block-end-style", "border-block-end-color"],
        "border-inline-start" => &["border-inline-start-width", "border-inline-start-style", "border-inline-start-color"],
        "border-inline-end" => &["border-inline-end-width", "border-inline-end-style", "border-inline-end-color"],
        "page-break-before" => &["break-before"],
        "page-break-after" => &["break-after"],
        "page-break-inside" => &["break-inside"],
        _ => return None,
    })
}

/// `font` minus the nested `font-variant` shorthand its expander also emits.
static FONT_LONGHANDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    super::api::inline_shorthand_longhands("font").unwrap_or(&[]).iter().copied()
        .filter(|name| super::api::inline_shorthand_longhands(name).is_none())
        .collect()
});

/// The longhands a CSSOM shorthand maps to, in canonical order. `None` for
/// longhands, custom properties, `all`, and the SVG `fill`/`stroke` bridge
/// (which keeps its legacy declaration beside its longhands).
pub(super) fn cssom_longhands(name: &str) -> Option<&'static [&'static str]> {
    if matches!(name, "fill" | "stroke" | "all") || name.starts_with("--") { return None; }
    if let Some(names) = generic_longhands(name) { return Some(names); }
    if name == "font" { return Some(FONT_LONGHANDS.as_slice()); }
    super::api::inline_shorthand_longhands(name)
}

fn is_shorthand(name: &str) -> bool { name == "all" || cssom_longhands(name).is_some() }

fn is_legacy_shorthand(name: &str) -> bool { name.starts_with("page-break-") }

/// Canonical supported longhands in computed declaration order (CSSOM §9).
pub(crate) fn computed_longhand_names() -> &'static [&'static str] {
    use crate::css::{properties, property_defs};
    static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
        let mut names: Vec<_> = properties::PROPERTY_IDS.iter().copied().filter_map(|id| {
            let name = property_defs::get(id).name;
            (!name.is_empty() && !is_shorthand(name) && !properties::is_shorthand(id)
                && !is_legacy_shorthand(name) && properties::resolve(name) == id).then_some(name)
        }).collect();
        names.sort_unstable_by_key(|name| (name.starts_with('-'), *name));
        names.dedup();
        names
    });
    &NAMES
}

/// css-cascade-5 §all: every longhand except `direction`, `unicode-bidi` and
/// custom properties.
fn all_covers(longhand: &str) -> bool {
    !longhand.starts_with("--") && !matches!(longhand, "direction" | "unicode-bidi")
}

fn covers_longhand(declaration: &str, longhand: &str) -> bool {
    declaration == longhand
        || (declaration == "all" && all_covers(longhand))
        || cssom_longhands(declaration).is_some_and(|names| names.contains(&longhand))
}

/// Whether declaration `inner` is entirely overridden by declaration `outer`.
fn covered_by(inner: &str, outer: &str) -> bool {
    if outer == "all" { return inner == "all" || cssom_longhands(inner).is_some() || all_covers(inner); }
    if inner == "all" { return false; }
    let outer_names = cssom_longhands(outer).unwrap_or(std::slice::from_ref(&outer));
    cssom_longhands(inner).unwrap_or(std::slice::from_ref(&inner)).iter()
        .all(|name| outer_names.contains(name))
}

/// Shorthands serialization may use for a longhand, in CSSOM preferred order.
static SERIALIZATION_SHORTHANDS: LazyLock<HashMap<&'static str, Vec<&'static str>>> = LazyLock::new(|| {
    let mut names = crate::css::properties::PROPERTY_IDS.iter()
        .map(|id| crate::css::property_defs::get(*id).name)
        .filter(|name| !name.is_empty() && !is_legacy_shorthand(name) && cssom_longhands(name).is_some())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    // CSSOM §preferred order: lexicographic, "-"-prefixed last (non-webkit
    // after webkit), then by longhand count, greatest first (stable).
    names.sort_by_key(|name| (name.starts_with('-'), name.starts_with('-') && !name.starts_with("-webkit-")));
    names.sort_by_key(|name| std::cmp::Reverse(cssom_longhands(name).map_or(0, <[_]>::len)));
    let mut map: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
    for name in names {
        for longhand in cssom_longhands(name).unwrap_or(&[]) { map.entry(longhand).or_default().push(name); }
    }
    map
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind { Plain, Pending, All }

/// One CSSOM-visible declaration, borrowing from the block.
#[derive(Clone, Copy)]
struct Item<'a> { name: &'a str, value: &'a str, important: bool, owner: usize, kind: Kind }

#[derive(Clone, Debug)]
pub(crate) struct Block {
    pub(super) decls: Vec<InlineStyleDecl>,
    /// Index into `raw` of the declaration each entry of `decls` came from.
    sources: Vec<usize>,
    /// Whether each entry of `decls` is a longhand `setProperty()` replaced in
    /// place over the pending shorthand that owned it; CSSOM lists it in that
    /// shorthand's longhand slot.
    in_slot: Vec<bool>,
    /// Authored (or set) source declarations: name and value without priority.
    raw: Vec<(String, String)>,
}

impl Block {
    pub(crate) fn parse(style: &str) -> Self {
        let mut block = Block { decls: Vec::new(), sources: Vec::new(), in_slot: Vec::new(), raw: Vec::new() };
        for declaration in super::api::raw_inline_declarations(style) {
            let source = block.raw.len();
            block.raw.push((declaration.name.clone(), declaration.value.clone()));
            for expanded in super::api::expand_inline_declaration(declaration) {
                block.fold_in(expanded, source);
            }
        }
        block
    }

    fn remove_at(&mut self, index: usize) {
        self.decls.remove(index);
        self.sources.remove(index);
        self.in_slot.remove(index);
    }

    fn push(&mut self, declaration: InlineStyleDecl, source: usize) {
        self.decls.push(declaration);
        self.sources.push(source);
        self.in_slot.push(false);
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&InlineStyleDecl) -> bool) {
        let mut index = 0;
        while index < self.decls.len() {
            if keep(&self.decls[index]) { index += 1; } else { self.remove_at(index); }
        }
    }

    /// Parse-time cascade within one block: a later declaration replaces the
    /// earlier ones it fully covers unless they are important and it is not.
    fn fold_in(&mut self, mut declaration: InlineStyleDecl, source: usize) {
        if !is_shorthand(&declaration.name) {
            declaration.value = specified_longhand_value(&declaration.name, &declaration.value);
        }
        let important = declaration.important;
        self.retain(|existing| !(covered_by(&existing.name, &declaration.name) && (important || !existing.important)));
        if !is_shorthand(&declaration.name) {
            if self.decls.iter().any(|existing| existing.name == declaration.name) { return; }
            // `width: 1px; all: inherit; height: inherit` is `all: inherit`.
            if let Some(all) = self.decls.iter().rposition(|existing| existing.name == "all")
                && all_covers(&declaration.name)
                && self.decls[all].important == important
                && crate::css::css_wide_keyword(&declaration.value) == crate::css::css_wide_keyword(&self.decls[all].value)
                && !self.decls[all + 1..].iter().any(|later| covers_longhand(&later.name, &declaration.name))
            {
                return;
            }
        }
        self.push(declaration, source);
    }

    /// The declaration that currently determines `longhand`.
    fn winner(&self, longhand: &str) -> Option<usize> {
        let mut winner: Option<usize> = None;
        for (index, declaration) in self.decls.iter().enumerate() {
            if covers_longhand(&declaration.name, longhand)
                && winner.is_none_or(|current| declaration.important || !self.decls[current].important)
            {
                winner = Some(index);
            }
        }
        winner
    }

    fn item_for<'a>(&'a self, longhand: &'a str, owner: usize) -> Item<'a> {
        let declaration = &self.decls[owner];
        let kind = if declaration.name == longhand { Kind::Plain }
            else if declaration.name == "all" { Kind::All } else { Kind::Pending };
        let value = if kind == Kind::Pending { "" } else { declaration.value.as_str() };
        Item { name: longhand, value, important: declaration.important, owner, kind }
    }

    /// The CSSOM declarations: pending shorthands contribute the longhands
    /// they still determine; `all` stays a single entry.
    fn items(&self) -> Vec<Item<'_>> {
        let mut items = Vec::new();
        let mut slotted = vec![false; self.decls.len()];
        for (index, declaration) in self.decls.iter().enumerate() {
            if declaration.name == "all" {
                items.push(Item { name: "all", value: &declaration.value, important: declaration.important,
                    owner: index, kind: Kind::All });
            } else if let Some(names) = cssom_longhands(&declaration.name) {
                for name in names {
                    match self.winner(name) {
                        Some(owner) if owner == index => items.push(self.item_for(name, index)),
                        // A longhand set in place over this pending shorthand.
                        Some(owner) if owner > index && self.in_slot[owner] && self.decls[owner].name == *name
                            && !slotted[owner] =>
                        {
                            slotted[owner] = true;
                            items.push(self.item_for(name, owner));
                        }
                        _ => {}
                    }
                }
            } else if !slotted[index] && self.winner(&declaration.name) == Some(index) {
                items.push(self.item_for(&declaration.name, index));
            }
        }
        items
    }

    /// Storage view: every retained declaration, pending shorthands opaque.
    fn stored_items(&self) -> Vec<Item<'_>> {
        self.decls.iter().enumerate().map(|(index, declaration)| Item {
            name: &declaration.name, value: &declaration.value, important: declaration.important, owner: index,
            kind: if is_shorthand(&declaration.name) { Kind::All } else { Kind::Plain },
        }).collect()
    }

    pub(crate) fn len(&self) -> usize { self.items().len() }

    pub(crate) fn item(&self, index: usize) -> Option<String> {
        self.items().get(index).map(|item| item.name.to_owned())
    }

    /// `getPropertyValue()`; `None` when nothing in the block sets `property`.
    pub(crate) fn get(&self, property: &str) -> Option<String> {
        if property == "all" { return self.all_value(); }
        if let Some(names) = cssom_longhands(property) { return self.shorthand_get(property, names); }
        let owner = self.winner(property)?;
        Some(self.item_for(property, owner).value.to_owned())
    }

    /// `getPropertyPriority()`; `None` when nothing in the block sets `property`.
    pub(crate) fn priority(&self, property: &str) -> Option<bool> {
        if property == "all" {
            let all = self.decls.iter().rposition(|declaration| declaration.name == "all")?;
            return Some(self.decls[all].important && self.decls.iter().all(|declaration|
                !all_covers(&declaration.name) || declaration.important));
        }
        let names = cssom_longhands(property).unwrap_or(std::slice::from_ref(&property));
        let owners = names.iter().map(|name| self.winner(name)).collect::<Vec<_>>();
        if owners.iter().all(Option::is_none) { return None; }
        Some(owners.iter().all(|owner| owner.is_some_and(|owner| self.decls[owner].important)))
    }

    fn all_value(&self) -> Option<String> {
        let all = self.decls.iter().rposition(|declaration| declaration.name == "all")?;
        let important = self.decls[all].important;
        let overridden = self.decls.iter().enumerate().any(|(index, declaration)| index != all
            && (cssom_longhands(&declaration.name).is_some() || all_covers(&declaration.name))
            && (index > all || declaration.important != important));
        Some(if overridden { String::new() } else { self.decls[all].value.clone() })
    }

    fn shorthand_get(&self, shorthand: &str, names: &'static [&'static str]) -> Option<String> {
        let parts = names.iter().map(|name| self.winner(name).map(|owner| self.item_for(name, owner)))
            .collect::<Option<Vec<_>>>()?;
        if parts.iter().any(|part| part.important != parts[0].important) { return Some(String::new()); }
        Some(self.shorthand_value(shorthand, &parts))
    }

    /// CSSOM "serialize a CSS value" of a list of longhands for `shorthand`.
    fn shorthand_value(&self, shorthand: &str, parts: &[Item<'_>]) -> String {
        if parts.iter().any(|part| part.kind == Kind::Pending) {
            let owner = parts[0].owner;
            return if parts.iter().all(|part| part.kind == Kind::Pending && part.owner == owner)
                && self.decls[owner].name == shorthand
            { self.decls[owner].value.clone() } else { String::new() };
        }
        let values = parts.iter().map(|part| part.value.trim().to_owned()).collect::<Vec<_>>();
        if let Some(keyword) = crate::css::css_wide_keyword(&values[0]) {
            return if values.iter().all(|value| crate::css::css_wide_keyword(value) == Some(keyword)) {
                keyword.to_owned()
            } else { String::new() };
        }
        if values.iter().any(|value| value.is_empty() || crate::css::css_wide_keyword(value).is_some()) {
            return String::new();
        }
        if let Some(value) = serialize_shorthand(shorthand, &values) { return value; }
        // No canonical serializer: an untouched expansion keeps its source.
        let source = self.sources[parts[0].owner];
        if parts.iter().all(|part| part.kind == Kind::Plain && self.sources[part.owner] == source)
            && self.raw[source].0 == shorthand
        {
            return self.raw[source].1.trim().to_owned();
        }
        String::new()
    }

    /// `cssText`: CSSOM "serialize a CSS declaration block".
    pub(crate) fn css_text(&self) -> String { self.serialize(self.items()) }

    /// The attribute text written back after a mutation. Equal to
    /// [`Self::css_text`] except that pending shorthands keep their source.
    pub(crate) fn storage_text(&self) -> String { self.serialize(self.stored_items()) }

    fn serialize(&self, mut items: Vec<Item<'_>>) -> String {
        // The legacy stroke shorthand is stored alongside generated
        // longhands. Serializing its synthetic transparent color as a
        // separate author declaration would change `none` on SVG.
        if let Some(stroke) = self.winner("stroke")
            && self.decls[stroke].name == "stroke"
            && crate::css::syntax::keyword_eq(&self.decls[stroke].value, "none")
        {
            let source = self.sources[stroke];
            items.retain(|item| item.name != "stroke-color" || self.sources[item.owner] != source);
        }
        let mut done = vec![false; items.len()];
        let mut list = Vec::new();
        'declarations: for index in 0..items.len() {
            if done[index] { continue; }
            let item = &items[index];
            if item.kind != Kind::All {
                for shorthand in SERIALIZATION_SHORTHANDS.get(item.name).map_or(&[][..], Vec::as_slice) {
                    let names = cssom_longhands(shorthand).unwrap_or(&[]);
                    let Some(positions) = names.iter().map(|name| (0..items.len()).find(|&other|
                        !done[other] && items[other].kind != Kind::All && items[other].name == *name))
                        .collect::<Option<Vec<_>>>() else { continue; };
                    if positions.iter().any(|&other| items[other].important != item.important) { continue; }
                    // Never hoist a longhand across an opaque declaration that
                    // also sets it (pending shorthand or `all`).
                    let (first, last) = (*positions.iter().min().unwrap(), *positions.iter().max().unwrap());
                    if items[first..=last].iter().any(|between| between.kind == Kind::All
                        && names.iter().any(|name| covers_longhand(between.name, name))) { continue; }
                    let parts = positions.iter().map(|&other| items[other]).collect::<Vec<_>>();
                    let value = self.shorthand_value(shorthand, &parts);
                    if value.is_empty() { continue; }
                    list.push(declaration_text(shorthand, &value, item.important));
                    for other in positions { done[other] = true; }
                    continue 'declarations;
                }
            }
            list.push(declaration_text(item.name, item.value, item.important));
            done[index] = true;
        }
        list.join(" ")
    }

    /// `setProperty()` after validation. `value` excludes the priority.
    pub(crate) fn set(&mut self, property: &str, value: &str, important: bool) {
        let source = self.raw.len();
        self.raw.push((property.to_owned(), value.to_owned()));
        let declaration = |name: &str, value: &str| InlineStyleDecl { name: name.to_owned(), value: value.to_owned(), important };
        if property == "all" {
            self.retain(|existing| !covered_by(&existing.name, "all"));
            self.push(declaration(property, value), source);
            return;
        }
        if let Some(names) = cssom_longhands(property) {
            // Every longhand is replaced, so an opaque (pending) shorthand the
            // new value fully covers stops owning any of them, even when it
            // was important.
            self.retain(|existing| !(is_shorthand(&existing.name) && covered_by(&existing.name, property)));
            if let Some(keyword) = crate::css::css_wide_keyword(value) {
                for name in names { self.set_longhand(declaration(name, keyword), source); }
            } else if let Some(expanded) = (!crate::css::apply::value_needs_substitution(value))
                .then(|| expand_shorthand(property, value)).flatten()
            {
                for longhand in expanded { self.set_longhand(InlineStyleDecl { important, ..longhand }, source); }
            } else {
                // Pending substitution (or a grammar no expander handles yet):
                // one declaration that owns every longhand.
                self.retain(|existing| !covered_by(&existing.name, property));
                self.push(declaration(property, value), source);
            }
        } else if let Some(expanded) = matches!(property, "fill" | "stroke")
            .then(|| super::api::expand_inline_shorthand(property, value)).flatten()
        {
            for longhand in expanded { self.set_longhand(InlineStyleDecl { important, ..longhand }, source); }
        } else {
            self.set_longhand(declaration(property, value), source);
        }
        self.prune_dead_shorthands();
    }

    /// CSSOM "set a CSS declaration": update in place unless a later
    /// declaration would still override it, otherwise append.
    fn set_longhand(&mut self, mut declaration: InlineStyleDecl, source: usize) {
        declaration.value = specified_longhand_value(&declaration.name, &declaration.value);
        if let Some(index) = self.decls.iter().position(|existing| existing.name == declaration.name) {
            if !self.decls[index + 1..].iter().any(|later| covers_longhand(&later.name, &declaration.name)) {
                self.decls[index] = declaration;
                self.sources[index] = source;
                return;
            }
            self.remove_at(index);
        }
        // CSSOM replaces the pending longhand in place: remember its slot.
        let over_pending = self.winner(&declaration.name).is_some_and(|owner| {
            let owner = &self.decls[owner];
            owner.name != declaration.name && owner.name != "all" && cssom_longhands(&owner.name).is_some()
        });
        self.push(declaration, source);
        *self.in_slot.last_mut().unwrap() = over_pending;
    }

    /// Drop pending shorthands that no longer determine any longhand.
    fn prune_dead_shorthands(&mut self) {
        let mut index = 0;
        while index < self.decls.len() {
            let dead = cssom_longhands(&self.decls[index].name)
                .is_some_and(|names| names.iter().all(|name| self.winner(name) != Some(index)));
            if dead { self.remove_at(index); } else { index += 1; }
        }
    }

    /// `removeProperty()`; returns whether anything was removed.
    pub(crate) fn remove(&mut self, property: &str) -> bool {
        let before = self.decls.len();
        if property == "all" {
            self.retain(|existing| !covered_by(&existing.name, "all"));
        } else if let Some(names) = cssom_longhands(property) {
            self.retain(|existing| existing.name != property && !names.iter().any(|name|
                covers_longhand(&existing.name, name) && existing.name != "all"));
        } else {
            self.retain(|existing| existing.name == "all" || !covers_longhand(&existing.name, property));
        }
        self.decls.len() != before
    }
}

fn declaration_text(name: &str, value: &str, important: bool) -> String {
    if important { format!("{name}: {value} !important;") } else { format!("{name}: {value};") }
}

/// Parse-time expansion of an authored shorthand declaration. Pending
/// substitution and grammars without an expander keep the declaration whole.
pub(super) fn expand_authored(declaration: InlineStyleDecl) -> Vec<InlineStyleDecl> {
    let Some(names) = cssom_longhands(&declaration.name) else {
        return vec![declaration];
    };
    let important = declaration.important;
    if let Some(keyword) = crate::css::css_wide_keyword(&declaration.value) {
        return names.iter().map(|name| InlineStyleDecl { name: (*name).to_owned(), value: keyword.to_owned(), important })
            .collect();
    }
    if crate::css::apply::value_needs_substitution(&declaration.value)
        || !crate::css::parser::declaration_is_valid(&declaration.name, &declaration.value)
    {
        return vec![declaration];
    }
    match expand_shorthand(&declaration.name, &declaration.value) {
        Some(expanded) => expanded.into_iter().map(|longhand| InlineStyleDecl { important, ..longhand }).collect(),
        None => vec![declaration],
    }
}

/// A longhand's specified value as CSSOM stores it: `flex-basis` only takes
/// lengths, so a bare `0` is the length `0px` (as `flex` expands it).
/// CSSOM stores a specified bare `0` of a length-only longhand as the length
/// `0px` (Blink: `margin-top: 0` reads back `0px`). A longhand that also takes
/// a plain number (`line-height`, `z-index`, `flex-grow`) keeps the number.
fn specified_longhand_value(name: &str, value: &str) -> String {
    if name == "display"
        && let Some(keyword) = crate::css::display_value::canonical_specified_display(value)
    {
        return keyword.to_owned();
    }
    if name == "pointer-events" && let Some(pointer) = crate::types::PointerEvents::parse(value) {
        return pointer.css_keyword().to_owned();
    }
    if matches!(name, "translate" | "rotate" | "scale")
        && let Some(canonical) = crate::css::transform_parse::canonical_individual_transform(name, value)
    {
        return canonical;
    }
    // Gradient preludes keep Chrome's shortest specified form (css-images-4 §3.2).
    if matches!(name, "background-image" | "mask-image" | "-webkit-mask-image" | "border-image-source"
        | "list-style-image")
        && let Some(canonical) = crate::css::gradient_specified::specified_image_value(value)
    {
        return canonical;
    }
    if !name.starts_with("--") && let Some(canonical) = crate::css::color_layers::specified_value(value) {
        return canonical;
    }
    let length_only = || crate::css::parser::declaration_is_valid(name, "1px")
        && !crate::css::parser::declaration_is_valid(name, "1");
    if value.trim() == "0" && !name.starts_with("--") && length_only() { "0px".into() } else { value.to_owned() }
}

/// `expand_shorthand` as `(longhand, value)` pairs, for the parser's
/// `revert-rule` split of a partly reverted shorthand
/// (`css::rule::split_partly_reverted_shorthand`).
pub(crate) fn expand_shorthand_pairs(property: &str, value: &str) -> Option<Vec<(String, String)>> {
    Some(expand_shorthand(property, value)?.into_iter().map(|longhand| (longhand.name, longhand.value)).collect())
}

/// Expand a non-pending, non-keyword shorthand value into its longhands.
pub(super) fn expand_shorthand(property: &str, value: &str) -> Option<Vec<InlineStyleDecl>> {
    let make = |names: &[&str], values: Vec<String>| names.iter().zip(values)
        .map(|(name, value)| InlineStyleDecl { name: (*name).to_owned(), value, important: false }).collect::<Vec<_>>();
    let names = generic_longhands(property);
    if let Some(names) = names {
        let tokens = crate::css::syntax::split_component_tokens(value);
        let values = match names.len() {
            _ if property == "border-radius" => expand_radius(value)?,
            _ if property == "flex" => expand_flex(&tokens)?,
            _ if property == "flex-flow" => expand_flex_flow(&tokens)?,
            _ if property.starts_with("page-break-") => return None,
            // css-overflow-4: one `<visual-box> || <length>` for every side.
            _ if property.starts_with("overflow-clip-margin") => {
                vec![specified_longhand_value(names[0], value.trim()); names.len()]
            }
            3 | 6 => {
                let (width, style, color) = super::api::parse_inline_border_components(&tokens);
                if names.len() == 3 { vec![width.into(), style.into(), color.into()] }
                else { [width, width, style, style, color, color].map(str::to_owned).to_vec() }
            }
            4 => box_values(&tokens, 4)?,
            2 => box_values(&tokens, 2)?,
            _ => return None,
        };
        return Some(make(names, values));
    }
    let expanded = super::api::expand_inline_shorthand(property, value)?;
    Some(expanded.into_iter().filter(|longhand| !is_shorthand(&longhand.name)).collect())
}

fn box_values(tokens: &[&str], count: usize) -> Option<Vec<String>> {
    if tokens.is_empty() || tokens.len() > count { return None; }
    let at = |index: usize| tokens[index].to_owned();
    Some(if count == 2 {
        vec![at(0), tokens.get(1).map_or_else(|| at(0), |value| (*value).to_owned())]
    } else {
        let right = tokens.get(1).copied().unwrap_or(tokens[0]);
        vec![at(0), right.to_owned(), tokens.get(2).copied().unwrap_or(tokens[0]).to_owned(),
            tokens.get(3).copied().unwrap_or(right).to_owned()]
    })
}

fn expand_radius(value: &str) -> Option<Vec<String>> {
    let tokens = crate::css::syntax::split_component_tokens(value);
    let (horizontal, vertical) = match tokens.iter().position(|token| *token == "/") {
        Some(slash) => (&tokens[..slash], Some(&tokens[slash + 1..])),
        None => (&tokens[..], None),
    };
    let horizontal = box_values(horizontal, 4)?;
    let vertical = match vertical {
        Some(vertical) => box_values(vertical, 4)?,
        None => horizontal.clone(),
    };
    Some(horizontal.into_iter().zip(vertical).map(|(horizontal, vertical)|
        if horizontal == vertical { horizontal } else { format!("{horizontal} {vertical}") }).collect())
}

fn is_number_token(token: &str) -> bool {
    token.parse::<f64>().is_ok()
}

/// css-flexbox-1 §flex: `none | [ <'flex-grow'> <'flex-shrink'>? || <'flex-basis'> ]`.
/// A unitless zero not preceded by two flex factors is a flex factor; an
/// omitted basis is `0%` (WPT flex-shorthand.html and Blink; css-flexbox-1
/// §7.1's text says `0`), the same value the cascade's `parse_flex`
/// computes, so CSSOM text written back to `style` re-cascades identically.
fn expand_flex(tokens: &[&str]) -> Option<Vec<String>> {
    if tokens.len() == 1 {
        match tokens[0].to_ascii_lowercase().as_str() {
            "none" => return Some(vec!["0".into(), "0".into(), "auto".into()]),
            "auto" => return Some(vec!["1".into(), "1".into(), "auto".into()]),
            _ => {}
        }
    }
    let (mut factors, mut basis) = (Vec::new(), None::<&str>);
    let mut previous_factor = false;
    for token in tokens {
        if is_number_token(token) && factors.len() < 2 && (factors.is_empty() || previous_factor) {
            factors.push(*token);
            previous_factor = true;
        } else if basis.is_none() {
            basis = Some(token);
            previous_factor = false;
        } else { return None; }
    }
    if factors.is_empty() && basis.is_none() { return None; }
    let basis = match basis { Some("0") => "0px", Some(basis) => basis, None => "0%" };
    Some(vec![factors.first().copied().unwrap_or("1").into(), factors.get(1).copied().unwrap_or("1").into(), basis.into()])
}

fn expand_flex_flow(tokens: &[&str]) -> Option<Vec<String>> {
    let (mut direction, mut wrap) = (None, None);
    for token in tokens {
        let lower = token.to_ascii_lowercase();
        if direction.is_none() && matches!(lower.as_str(), "row" | "row-reverse" | "column" | "column-reverse") {
            direction = Some(lower);
        } else if wrap.is_none() && matches!(lower.as_str(), "nowrap" | "wrap" | "wrap-reverse") {
            wrap = Some(lower);
        } else { return None; }
    }
    Some(vec![direction.unwrap_or_else(|| "row".into()), wrap.unwrap_or_else(|| "nowrap".into())])
}

fn minimal_box(values: &[String]) -> String {
    let [top, right, bottom, left] = values else { return String::new(); };
    if left != right { format!("{top} {right} {bottom} {left}") }
    else if bottom != top { format!("{top} {right} {bottom}") }
    else if right != top { format!("{top} {right}") }
    else { top.clone() }
}

fn minimal_pair(values: &[String]) -> String {
    let [first, second] = values else { return String::new(); };
    if first == second { first.clone() } else { format!("{first} {second}") }
}

/// `<line-width> || <line-style> || <color>` in `order`, omitting initial parts.
fn line_value(width: &str, style: &str, color: &str, color_first: bool) -> String {
    let width = (!width.eq_ignore_ascii_case("medium")).then_some(width);
    let style_part = (!style.eq_ignore_ascii_case("none")).then_some(style);
    let color = (!color.eq_ignore_ascii_case("currentcolor")).then_some(color);
    let parts = if color_first { [color, style_part, width] } else { [width, style_part, color] };
    let parts = parts.into_iter().flatten().collect::<Vec<_>>();
    if parts.is_empty() { "none".into() } else { parts.join(" ") }
}

static BORDER_IMAGE_INITIALS: LazyLock<Vec<String>> = LazyLock::new(|| {
    expand_shorthand("border-image", BORDER_IMAGE_INITIAL).unwrap_or_default().into_iter()
        .map(|declaration| declaration.value).collect()
});

fn border_image_value(values: &[String]) -> Option<String> {
    let [source, slice, width, outset, repeat] = values else { return Some(String::new()); };
    let initial = BORDER_IMAGE_INITIALS.as_slice();
    if initial.len() != 5 { return None; }
    if values == initial { return Some("none".into()); }
    let mut parts = Vec::new();
    if *source != initial[0] { parts.push(source.clone()); }
    let (slice_set, width_set, outset_set) = (*slice != initial[1], *width != initial[2], *outset != initial[3]);
    if slice_set || width_set || outset_set {
        let mut geometry = slice.clone();
        if width_set || outset_set { geometry.push_str(" / "); if width_set { geometry.push_str(width); } }
        if outset_set { geometry.push_str(if width_set { " / " } else { "/ " }); geometry.push_str(outset); }
        parts.push(geometry);
    }
    if *repeat != initial[4] { parts.push(repeat.clone()); }
    Some(parts.join(" "))
}

/// Canonical value of `shorthand` from its longhand values (no CSS-wide
/// keywords, no pending values). `Some("")` means "not representable";
/// `None` means no canonical serializer exists for this shorthand.
fn serialize_shorthand(shorthand: &str, values: &[String]) -> Option<String> {
    use crate::dom::computed_style as computed;
    if computed::grid_shorthand_longhands(shorthand).is_some() {
        return Some(computed::grid_shorthand_css(shorthand, values));
    }
    if let Some(value) = super::api::definition_shorthand_css(shorthand, values) { return Some(value); }
    Some(match shorthand {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color"
        | "scroll-padding" | "scroll-margin" => minimal_box(values),
        "overflow" | "overscroll-behavior" | "gap" | "margin-block" | "margin-inline" | "padding-block"
        | "padding-inline" | "inset-block" | "inset-inline" | "border-block-width" | "border-block-style"
        | "border-block-color" | "border-inline-width" | "border-inline-style" | "border-inline-color" => minimal_pair(values),
        "rule-color" => if values[0] == values[1] { values[0].clone() } else { String::new() },
        "border-top" | "border-right" | "border-bottom" | "border-left" | "border-block-start" | "border-block-end"
        | "border-inline-start" | "border-inline-end" | "column-rule" => line_value(&values[0], &values[1], &values[2], false),
        "outline" => line_value(&values[0], &values[1], &values[2], true),
        "border-block" | "border-inline" => {
            if values[0] != values[1] || values[2] != values[3] || values[4] != values[5] { return Some(String::new()); }
            line_value(&values[0], &values[2], &values[4], false)
        }
        "border" => {
            let sides = (0..4).map(|side| (&values[side], &values[side + 4], &values[side + 8])).collect::<Vec<_>>();
            if sides.iter().any(|side| *side != sides[0]) { return Some(String::new()); }
            if border_image_value(&values[12..])? != "none" { return Some(String::new()); }
            line_value(&values[0], &values[4], &values[8], false)
        }
        "border-image" => border_image_value(values)?,
        "border-radius" => {
            let split = values.iter().map(|value| {
                let tokens = crate::css::syntax::split_component_tokens(value);
                (tokens.first().copied().unwrap_or("").to_owned(), tokens.get(1).copied().unwrap_or(tokens.first().copied().unwrap_or("")).to_owned())
            }).collect::<Vec<_>>();
            let horizontal = minimal_box(&split.iter().map(|(horizontal, _)| horizontal.clone()).collect::<Vec<_>>());
            let vertical = minimal_box(&split.iter().map(|(_, vertical)| vertical.clone()).collect::<Vec<_>>());
            if horizontal == vertical { horizontal } else { format!("{horizontal} / {vertical}") }
        }
        "flex" => values.join(" "),
        "overflow-clip-margin" | "overflow-clip-margin-block" | "overflow-clip-margin-inline" => {
            if values.iter().all(|value| *value == values[0]) { values[0].clone() } else { String::new() }
        }
        // css-fonts-4 §font-variant: `none` only resets ligatures with every
        // other subproperty `normal`.
        "font-variant" => {
            let others_normal = values[1..].iter().all(|value| value == "normal");
            if values[0] == "none" { if others_normal { "none".into() } else { String::new() } }
            else if values.iter().all(|value| value == "normal") { "normal".into() }
            else { values.iter().filter(|value| *value != "normal").cloned().collect::<Vec<_>>().join(" ") }
        }
        "flex-flow" => {
            let parts = [(values[0] != "row").then_some(&values[0]), (values[1] != "nowrap").then_some(&values[1])];
            let parts = parts.into_iter().flatten().cloned().collect::<Vec<_>>();
            if parts.is_empty() { "row".into() } else { parts.join(" ") }
        }
        "list-style" => {
            let [kind, position, image] = values else { return Some(String::new()); };
            let mut parts = Vec::new();
            if position != "outside" { parts.push(position.clone()); }
            let image_none = image == "none";
            if !image_none { parts.push(image.clone()); }
            if kind == "none" { parts.push("none".into()); }
            else if kind != "disc" { parts.push(kind.clone()); }
            if parts.is_empty() { "outside".into() } else { parts.join(" ") }
        }
        "caret" => crate::css::caret::shorthand_css(values),
        "text-box" => crate::css::text_box::shorthand_css(values),
        "block-step" => crate::css::rhythm::shorthand_css(values),
        "columns" => {
            // `column-wrap` is reset-only: a non-initial value cannot be
            // represented (css-multicol-2 §4.3).
            if values.get(3).is_some_and(|wrap| wrap != "auto") { return Some(String::new()); }
            let parts = values[..2.min(values.len())].iter().filter(|value| *value != "auto")
                .cloned().collect::<Vec<_>>();
            let head = if parts.is_empty() { "auto".into() } else { parts.join(" ") };
            match values.get(2).filter(|height| *height != "auto") {
                Some(height) => format!("{head} / {height}"),
                None => head,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
#[path = "../tests/test_cssom_shorthand.rs"]
mod cssom_shorthand_tests;
