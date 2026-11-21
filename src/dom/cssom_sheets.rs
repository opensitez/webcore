//! Per-sheet CSSOM: `document.styleSheets` (cssom-1 §6.2 `StyleSheetList`)
//! and the `CSSStyleSheet` rule-list operations on one sheet (§6.1.2).
//!
//! The cascade consumes one aggregate sheet (`Document::stylesheet`: the UA
//! rules, then every active author sheet in slot order). That aggregate is
//! rebuilt from the per-slot SOURCE sheets (`inline_stylesheet_cache` for a
//! `<style>`, `loaded_stylesheet_slots` for a `<link>`) on a resize that
//! flips a media query, a doctype change, a `<style>` text change, a late
//! linked sheet, and more. A CSSOM edit made only on the aggregate was lost
//! on the next rebuild. Every edit here is written into the source sheet of
//! the slot that owns it and mirrored onto the aggregate at that slot's
//! offset, so a rebuild replays it; when the mirror cannot be placed, the
//! aggregate is rebuilt from the edited sources instead. Changing a
//! `<style>`'s text replaces the source (a new sheet, as in a browser), so
//! the edits made to the old one go with it.

use crate::css::cssom_rules::{CssomEntry, CssomRuleKind, CssomRuleRef};
use crate::css::Stylesheet;
use crate::types::document::{CachedInlineStylesheet, DocumentStylesheet};
use crate::types::Document;
use std::collections::HashMap;
use std::sync::Arc;

/// A constructed `CSSStyleSheet` (CSSOM §6.1.2 `new CSSStyleSheet()`,
/// constructed flag set): one engine object, named by its id in
/// `Document::constructed_sheets`. `adoptedStyleSheets` lists hold ids, so
/// assigning a list replaces the set, and a change to the sheet restyles
/// every tree that adopted it.
#[derive(Clone, Default)]
pub struct ConstructedSheet {
    /// The parsed rules (`replaceSync`, `insertRule`, `deleteRule` edit it).
    pub sheet: Stylesheet,
    /// The sheet's base URL (the document's at construction, or the
    /// `baseURL` option): relative URLs in its rules resolve against it.
    pub base_url: String,
    /// The CSSOM disabled flag.
    pub disabled: bool,
}

/// Every constructed sheet of a document, the document's own
/// `adoptedStyleSheets` list (ids into the table; shadow roots keep theirs
/// in `ShadowRoot::adopted_stylesheets`), and the registrations made by
/// `CSS.registerProperty()`. Boxed and absent until a script makes one, so
/// a document that never does pays one pointer.
#[derive(Clone, Default)]
pub struct ConstructedSheets(Option<Box<ConstructedSheetsInner>>);

#[derive(Clone, Default)]
struct ConstructedSheetsInner {
    sheets: Vec<ConstructedSheet>,
    document_adopted: Vec<u32>,
    // A slot enters this map when a wrapper is exposed. Once detached, the
    // wrapper keeps the retired source while the owner receives a new slot.
    author_handles: HashMap<usize, Option<Arc<Stylesheet>>>,
    /// `CSS.registerProperty()` registrations (css-properties-values-api-1
    /// §3.1), held as `@property` rules of a sheet that is the aggregate's
    /// last: the last registration of a name wins, so they win over every
    /// `@property` rule, as the spec orders them.
    script_registrations: Stylesheet,
}

impl ConstructedSheets {
    pub(crate) fn retain_author_handle(&mut self, slot: usize) {
        self.0.get_or_insert_with(Default::default).author_handles.entry(slot).or_default();
    }

    fn is_attached_author_handle(&self, slot: usize) -> bool {
        self.0.as_ref().and_then(|inner| inner.author_handles.get(&slot)).is_some_and(Option::is_none)
    }

    fn detached_author_sheet(&self, slot: usize) -> Option<&Stylesheet> {
        self.0.as_ref()?.author_handles.get(&slot)?.as_deref()
    }

    pub(crate) fn detached_author_sheet_mut(&mut self, slot: usize) -> Option<&mut Stylesheet> {
        let sheet = self.0.as_mut()?.author_handles.get_mut(&slot)?.as_mut()?;
        Some(Arc::make_mut(sheet))
    }

    /// The sheet table, by id.
    pub fn sheets(&self) -> &[ConstructedSheet] {
        self.0.as_ref().map_or(&[], |inner| &inner.sheets)
    }

    fn sheets_mut(&mut self) -> &mut Vec<ConstructedSheet> {
        &mut self.0.get_or_insert_with(Default::default).sheets
    }

    pub fn get(&self, id: u32) -> Option<&ConstructedSheet> {
        self.sheets().get(id as usize)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut ConstructedSheet> {
        self.0.as_mut().and_then(|inner| inner.sheets.get_mut(id as usize))
    }

    /// `document.adoptedStyleSheets`, as ids.
    pub fn document_adopted(&self) -> &[u32] {
        self.0.as_ref().map_or(&[], |inner| &inner.document_adopted)
    }

    /// The sheets that follow the document's own sheets in the aggregate:
    /// its adopted sheets that apply (not disabled), in list order, then the
    /// script property registrations. Empty unless a script made them.
    pub(crate) fn document_tail(&self) -> impl Iterator<Item = &Stylesheet> + '_ {
        let registrations = self.0.as_ref().map(|inner| &inner.script_registrations)
            .filter(|sheet| !sheet.property_registrations.is_empty());
        self.document_adopted().iter().filter_map(|id| self.get(*id)).filter(|sheet| !sheet.disabled).map(|sheet| &sheet.sheet)
            .chain(registrations)
    }

    /// Whether the aggregate has a tail (`document_tail`).
    pub(crate) fn has_document_tail(&self) -> bool {
        self.0.as_ref().is_some_and(|inner| !inner.document_adopted.is_empty()
            || !inner.script_registrations.property_registrations.is_empty())
    }
}

/// One `CSSStyleSheet` of `document.styleSheets`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleSheetEntry {
    /// The author-sheet slot (`Document::document_stylesheets` index).
    pub slot: usize,
    /// `ownerNode`: the `<style>` or `<link>` element, when known (a sheet
    /// added through `EngineFrame::add_stylesheet` has none).
    pub owner: Option<u32>,
    /// `href` of a linked sheet, resolved against the document base; `None`
    /// for an inline sheet.
    pub href: Option<String>,
    /// The owner's `media` text (`sheet.media.mediaText`).
    pub media: String,
}

/// Where one slot's rules start in the aggregate: its first `cssRules`
/// index, and its first index in each at-rule kind's list.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SheetOffsets {
    pub cssom: usize,
    pub kinds: [usize; crate::css::cssom_rules::CssomRuleKind::ALL.len()],
}

fn kind_slot(kind: CssomRuleKind) -> usize {
    CssomRuleKind::ALL.iter().position(|other| *other == kind).unwrap_or(0)
}

/// The shape of a rule list: style rule or at-rule kind, entry by entry.
fn ref_shape(entry: &CssomRuleRef) -> Option<CssomRuleKind> {
    match entry {
        CssomRuleRef::Style(_) => None,
        CssomRuleRef::Other(kind, _) => Some(*kind),
    }
}

impl Document {
    /// Record each parser-inserted `<style>` as its sheet slot's owner, as
    /// the streaming loader does (`DomMutation::AddStylesheet`), so a change
    /// to its text or `media` re-parses that slot, and `ownerNode`/
    /// `element.sheet` can name it. Owners pair with the inline slots in
    /// tree order by their text; a `<style>` in a `<template>` is in its inert
    /// content, which `query_selector_all` never reaches, so it has no slot.
    pub(crate) fn register_parser_style_owners(&mut self) {
        let mut slots = self.document_stylesheets.iter().enumerate()
            .filter_map(|(slot, sheet)| match sheet {
                DocumentStylesheet::Inline { css, .. } => Some((slot, css.clone())),
                DocumentStylesheet::Linked { .. } => None,
            })
            .collect::<Vec<_>>().into_iter().peekable();
        for owner in self.query_selector_all("style") {
            let Some((slot, css)) = slots.peek().cloned() else { break; };
            if self.dynamic_style_slots.contains_key(&owner) {
                continue;
            }
            if self.text_content(owner) == css.as_ref() {
                self.dynamic_style_slots.insert(owner, Some(slot));
                slots.next();
            }
        }
        self.register_svg_style_owners();
    }

    /// HTML §4.2.6 / SVG 2 §6.3: a `<style>` inside inline `<svg>` (an SVG
    /// `style`, or an HTML one in `<foreignObject>`) is a document style
    /// sheet: it styles the whole document and appears in
    /// `document.styleSheets` in tree order. The parser captures the
    /// `<svg>` body raw, so these owners get no parser slot; they join the
    /// cascade as DOM-created owners (`sync_dynamic_style_sheets`), which
    /// orders them by tree position and re-reads them on mutation.
    pub(crate) fn register_svg_style_owners(&mut self) {
        let mut added = false;
        for owner in self.query_selector_all("svg style") {
            if self.dynamic_style_slots.contains_key(&owner) {
                continue;
            }
            self.dynamic_style_slots.insert(owner, None);
            added = true;
        }
        if added { self.sync_dynamic_style_sheets(); }
    }

    pub(crate) fn connected_stylesheet_link_url(&self, owner: u32) -> Option<String> {
        if self.tag_name(owner) != Some("link")
            || self.namespace_uri(owner).as_deref() != Some("http://www.w3.org/1999/xhtml")
            || !self.is_connected(owner) || !matches!(self.tree_slot(owner), crate::dom::api::TreeSlot::Arena)
            || self.get_attribute_ns(owner, "", "disabled").is_some()
            || !self.get_attribute_ns(owner, "", "rel").is_some_and(|rel|
                rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("stylesheet")))
        {
            return None;
        }
        let href = self.get_attribute_ns(owner, "", "href")?;
        let href = href.trim_matches(|ch: char| ch.is_ascii_whitespace());
        (!href.is_empty()).then(|| crate::html::resolve_url(href, &self.base_url))
    }

    /// Turn the parser's inferred owner into an explicit owner before an
    /// attribute mutation can change the URL used by parser-slot matching.
    pub(crate) fn track_existing_stylesheet_link(&mut self, owner: u32) {
        if self.dynamic_style_slots.contains_key(&owner) { return; }
        let slot = self.style_sheet_slot_owners().into_iter().find_map(|(slot, id)|
            (id == owner && matches!(self.document_stylesheets[slot], DocumentStylesheet::Linked { .. }))
                .then_some(slot));
        self.dynamic_style_slots.insert(owner, slot);
    }

    /// Publish a response only while the link still requests it. Keep each
    /// owner's slot distinct even when multiple links request the same URL.
    pub(crate) fn complete_dynamic_stylesheet_link(&mut self, owner: u32, requested_url: &str,
        response: Option<(String, Stylesheet)>) -> bool
    {
        if self.connected_stylesheet_link_url(owner).as_deref() != Some(requested_url) {
            return false;
        }
        let previous = self.dynamic_style_slots.insert(owner, None).flatten();
        let reusable = previous.filter(|&slot| self.retire_dynamic_link_slot(slot));
        let installed = response.is_some();
        if let Some((href, sheet)) = response {
            let media = self.get_attribute_ns(owner, "", "media").unwrap_or_default();
            let source = DocumentStylesheet::Linked { href, media };
            let slot = if let Some(slot) = reusable {
                self.document_stylesheets[slot] = source;
                slot
            } else {
                let slot = self.document_stylesheets.len();
                self.document_stylesheets.push(source);
                slot
            };
            self.dynamic_style_slots.insert(owner, Some(slot));
            self.loaded_stylesheet_slots.insert(slot, sheet);
            self.disabled_style_slots.remove(&slot);
        }
        if previous.is_some() || installed {
            self.style_slots_out_of_order = self.compute_author_slot_order().into_iter()
                .enumerate().any(|(position, slot)| position != slot);
            self.rebuild_author_aggregate_from_sources();
        }
        true
    }

    /// A previously exposed sheet keeps its detached CSSOM identity.
    pub(crate) fn retire_dynamic_link_slot(&mut self, slot: usize) -> bool {
        if self.detach_author_style_handle(slot) { return false; }
        self.document_stylesheets[slot] = DocumentStylesheet::Linked {
            href: String::new(), media: String::new(),
        };
        self.disabled_style_slots.insert(slot);
        self.loaded_stylesheet_slots.remove(&slot);
        true
    }

    /// cssom-1 §6.2: sheets cascade in tree order of their owners. After
    /// `child` was inserted (`append_child`/`insert_before`), a `<style>`
    /// owner in its subtree that already has a slot may have moved past
    /// another owner without any text or media change, which
    /// `sync_dynamic_style_sheets` alone does not notice; re-sort then. Pages
    /// that never move a `<style>` pay one walk over the owners' ancestors.
    pub(crate) fn resort_moved_style_owners(&mut self, child: u32) {
        let moved = self.dynamic_style_slots.iter().any(|(&owner, slot)| slot.is_some() && {
            let (mut at, mut steps) = (owner, 0usize);
            loop {
                if at == child { break true; }
                if at == 0 || steps > 4096 { break false; }
                at = self.parent_node(at);
                steps += 1;
            }
        });
        if !moved { return; }
        let order = self.compute_author_slot_order();
        let out_of_order = order.iter().enumerate().any(|(position, slot)| position != *slot);
        // In order before and after: the aggregate is already in slot order.
        // Otherwise the order it was built in is not recorded, so rebuild.
        if !out_of_order && !self.style_slots_out_of_order { return; }
        self.style_slots_out_of_order = out_of_order;
        self.rebuild_author_stylesheet_from_document_order();
        self.stylesheet.resolve_variables_for_viewport(self.viewport_w, self.viewport_h);
        self.stylesheet.rebuild_index();
        self.style_dirty = true;
    }

    /// Owner element of each slot: `<style>` owners from
    /// `dynamic_style_slots`, `<link rel=stylesheet>` owners paired with the
    /// linked slots in tree order by `href`.
    fn style_sheet_slot_owners(&self) -> HashMap<usize, u32> {
        let mut owners: HashMap<usize, u32> = self.dynamic_style_slots.iter()
            .filter_map(|(owner, slot)| slot.map(|slot| (slot, *owner))).collect();
        let mut linked = self.document_stylesheets.iter().enumerate()
            .filter_map(|(slot, sheet)| match sheet {
                DocumentStylesheet::Linked { href, .. } if !href.is_empty() && !owners.contains_key(&slot) => Some((slot, href)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .into_iter()
            .peekable();
        for link in self.query_selector_all("link[rel]") {
            if self.dynamic_style_slots.contains_key(&link) { continue; }
            let Some((slot, href)) = linked.peek() else { break; };
            let stylesheet = self.get_attribute(link, "rel")
                .is_some_and(|rel| rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("stylesheet")));
            if stylesheet && self.get_attribute(link, "href").as_deref() == Some(href.as_str()) {
                owners.insert(*slot, link);
                linked.next();
            }
        }
        owners
    }

    /// The author slots in cascade order: slot order, except that slots
    /// with an owner node take the positions of the owned slots in tree
    /// order of their owners (cssom-1 §6.2; a script-inserted `<style>`
    /// before a parser one cascades before it). Owner-less slots
    /// (`EngineFrame::add_stylesheet`) keep their slot positions, unlike
    /// `style_sheet_list`, which lists them last.
    pub(crate) fn author_slot_cascade_order(&self) -> Vec<usize> {
        if !self.style_slots_out_of_order { return (0..self.document_stylesheets.len()).collect(); }
        self.compute_author_slot_order()
    }

    pub(crate) fn compute_author_slot_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.document_stylesheets.len()).collect();
        let owners = self.style_sheet_slot_owners();
        let tree: HashMap<u32, usize> = self.query_selector_all("style, link").into_iter()
            .enumerate().map(|(position, id)| (id, position)).collect();
        let owned: Vec<(usize, usize)> = order.iter().filter_map(|slot| {
            let owner = owners.get(slot)?;
            Some((*slot, *tree.get(owner)?))
        }).collect();
        let mut by_tree = owned.clone();
        by_tree.sort_by_key(|(slot, position)| (*position, *slot));
        for ((position, _), (slot, _)) in owned.iter().zip(&by_tree) { order[*position] = *slot; }
        order
    }

    fn linked_slot_sheet(&self, slot: usize, href: &str) -> Option<&Stylesheet> {
        if href.is_empty() { return None; }
        self.loaded_stylesheet_slots.get(&slot).or_else(|| {
            self.loaded_linked_stylesheets.get(&crate::html::resolve_url(href, &self.base_url))
        })
    }

    /// `document.styleSheets`: the author sheets in tree order of their
    /// owner nodes (sheets without an owner last, in slot order), including
    /// those whose media does not match. A linked sheet is listed once it has
    /// loaded; a removed `<style>`'s sheet is not listed.
    pub fn style_sheet_list(&self) -> Vec<StyleSheetEntry> {
        let owners = self.style_sheet_slot_owners();
        let order: HashMap<u32, usize> = self.query_selector_all("style, link").into_iter()
            .enumerate().map(|(position, id)| (id, position)).collect();
        let mut entries = Vec::new();
        for (slot, sheet) in self.document_stylesheets.iter().enumerate() {
            if self.constructed_sheets.detached_author_sheet(slot).is_some() {
                continue;
            }
            let owner = owners.get(&slot).copied();
            if owner.is_some_and(|owner| !self.is_connected(owner)) {
                continue;
            }
            let (href, media) = match sheet {
                DocumentStylesheet::Inline { media, .. } => (None, media.clone()),
                DocumentStylesheet::Linked { href, media } => {
                    if self.linked_slot_sheet(slot, href).is_none() {
                        continue;
                    }
                    (Some(crate::html::resolve_url(href, &self.base_url)), media.clone())
                }
            };
            entries.push(StyleSheetEntry { slot, owner, href, media });
        }
        entries.sort_by_key(|entry| entry.owner.and_then(|owner| order.get(&owner).copied()).unwrap_or(usize::MAX));
        entries
    }

    /// `element.sheet`: the index in `document.styleSheets` of the sheet
    /// `owner` (a `<style>` or `<link>`) owns.
    pub fn style_sheet_index_for_owner(&self, owner: u32) -> Option<usize> {
        self.style_sheet_list().iter().position(|entry| entry.owner == Some(owner))
    }

    /// `sheet.ownerNode`.
    pub fn style_sheet_owner_node(&self, sheet: usize) -> Option<u32> {
        self.style_sheet_list().get(sheet)?.owner
    }

    /// `sheet.disabled` of `document.styleSheets[sheet]` (cssom-1 §6.1:
    /// the CSS style sheet's disabled flag); false for no such sheet.
    pub fn style_sheet_disabled(&self, sheet: usize) -> bool {
        self.style_sheet_slot(sheet).is_some_and(|slot| self.disabled_style_slots.contains(&slot))
    }

    /// Set `sheet.disabled` (cssom-1 §6.1; HTML §4.2.6 `style.disabled`
    /// sets its sheet's flag). A disabled sheet stays in
    /// `document.styleSheets` but leaves the cascade; flipping the flag
    /// rebuilds the author aggregate and restyles and relayouts, as a media
    /// query flip does. A no-op for the current value or no such sheet.
    pub fn set_style_sheet_disabled(&mut self, sheet: usize, disabled: bool) {
        let Some(slot) = self.style_sheet_slot(sheet) else { return; };
        let changed = if disabled { self.disabled_style_slots.insert(slot) } else { self.disabled_style_slots.remove(&slot) };
        if !changed { return; }
        self.rebuild_author_aggregate_from_sources();
        self.root.layout.layout_dirty = true;
    }

    /// `shadowRoot.styleSheets` (cssom-1 §6.2 for a `DocumentOrShadowRoot`):
    /// the owners of `host`'s shadow tree sheets in tree order (`<style>`,
    /// and `<link rel=stylesheet href>` without `disabled`), disabled
    /// ones included.
    pub fn shadow_style_sheet_owners(&self, host: u32) -> Vec<u32> {
        fn walk(nodes: &[crate::types::WebCore], out: &mut Vec<u32>) {
            for node in nodes {
                if crate::types::is_projected_slot_subtree(node) { continue; }
                let attr = |name: &str| node.attributes.get(name).map(String::as_str).unwrap_or("");
                match node.tag.as_str() {
                    "style" => out.push(node.node_id),
                    "link" if attr("rel").split_ascii_whitespace().any(|rel| rel.eq_ignore_ascii_case("stylesheet"))
                        && !node.attributes.contains_key("disabled") && !attr("href").is_empty() => out.push(node.node_id),
                    _ => walk(&node.children, out),
                }
            }
        }
        let mut out = Vec::new();
        if let Some(sr) = self.find_webcore(host).and_then(|node| node.shadow_root.as_deref()) {
            walk(&sr.children, &mut out);
        }
        out
    }

    /// Read an actual connected shadow-tree sheet without using document slots.
    pub(crate) fn with_shadow_style_sheet<T>(&self, owner: u32, read: impl FnOnce(&Stylesheet) -> T) -> Option<T> {
        let host = self.arena.shadow_host_of(crate::dom::arena::NodeId(owner))?;
        if !self.is_connected(host.0) {
            return None;
        }
        let element = self.find_webcore(owner)?;
        let attr = |name: &str| element.attributes.get(name).map(String::as_str).unwrap_or("");
        match element.tag.as_str() {
            "style" if attr("type").is_empty() || attr("type").eq_ignore_ascii_case("text/css") => {
                let css = self.text_content(owner);
                let sheet = crate::parsed_inline_stylesheet(&css, &self.base_url);
                Some(read(&sheet))
            }
            "link" if !attr("href").is_empty() && !element.attributes.contains_key("disabled")
                && attr("rel").split_ascii_whitespace().any(|value| value.eq_ignore_ascii_case("stylesheet")) =>
            {
                let href = attr("href");
                let url = crate::html::resolve_url(href, &self.base_url);
                self.loaded_linked_stylesheets.get(&url)
                    .or_else(|| self.loaded_linked_stylesheets.get(href))
                    .map(read)
            }
            _ => None,
        }
    }

    /// `sheet.disabled` of the sheet `owner` (a `<style>` or `<link>`, in
    /// the document or a shadow tree) owns; false when it owns none.
    pub fn style_owner_sheet_disabled(&self, owner: u32) -> bool {
        match self.arena.shadow_host_of(crate::dom::arena::NodeId(owner)) {
            Some(_) => self.disabled_shadow_style_owners.get(&owner).is_some_and(|(_, text)|
                self.tag_name(owner) != Some("style") || **text == *self.text_content(owner)),
            None => self.style_sheet_index_for_owner(owner).is_some_and(|sheet| self.style_sheet_disabled(sheet)),
        }
    }

    /// Set `sheet.disabled` of the sheet `owner` owns (cssom-1 §6.1;
    /// `style.disabled`, HTML §4.2.6). A shadow tree's sheet is restyled
    /// through its host's resync; a document sheet through
    /// `set_style_sheet_disabled`. A no-op for the current value or no sheet.
    pub fn set_style_owner_sheet_disabled(&mut self, owner: u32, disabled: bool) {
        let Some(host) = self.arena.shadow_host_of(crate::dom::arena::NodeId(owner)).map(|host| host.0) else {
            if let Some(sheet) = self.style_sheet_index_for_owner(owner) {
                self.set_style_sheet_disabled(sheet, disabled);
            }
            return;
        };
        if !self.shadow_style_sheet_owners(host).contains(&owner) { return; }
        if self.style_owner_sheet_disabled(owner) == disabled { return; }
        if disabled {
            let text: std::sync::Arc<str> = self.text_content(owner).into();
            self.disabled_shadow_style_owners.insert(owner, (host, text));
        } else {
            self.disabled_shadow_style_owners.remove(&owner);
        }
        self.resync_shadow_style_sources(host);
        self.root.layout.layout_dirty = true;
    }

    fn slot_active(&self, slot: usize) -> bool {
        match self.document_stylesheets.get(slot) {
            Some(DocumentStylesheet::Inline { media, .. } | DocumentStylesheet::Linked { media, .. }) =>
                self.author_slot_applies(slot, media),
            None => false,
        }
    }

    fn inline_cache_hit(&self, slot: usize, css: &Arc<str>) -> bool {
        self.inline_stylesheet_cache.get(&slot).is_some_and(|cached| cached.base_url == self.base_url
            && (Arc::ptr_eq(&cached.source, css) || cached.source.as_ref() == css.as_ref()))
    }

    /// The source sheet a slot contributes to the aggregate right now, if any.
    fn slot_present_sheet(&self, slot: usize) -> Option<&Stylesheet> {
        if !self.slot_active(slot) { return None; }
        match self.document_stylesheets.get(slot)? {
            DocumentStylesheet::Inline { css, .. } =>
                self.inline_cache_hit(slot, css).then(|| self.inline_stylesheet_cache[&slot].sheet.as_ref()),
            DocumentStylesheet::Linked { href, .. } => self.linked_slot_sheet(slot, href),
        }
    }

    /// The source sheet of a slot whether or not it is active (an inline
    /// slot is parsed on demand).
    fn slot_source_sheet(&self, slot: usize) -> Option<std::borrow::Cow<'_, Stylesheet>> {
        match self.document_stylesheets.get(slot)? {
            DocumentStylesheet::Inline { css, .. } => Some(if self.inline_cache_hit(slot, css) {
                std::borrow::Cow::Borrowed(self.inline_stylesheet_cache[&slot].sheet.as_ref())
            } else {
                std::borrow::Cow::Owned((*crate::parsed_inline_stylesheet(css, &self.base_url)).clone())
            }),
            DocumentStylesheet::Linked { href, .. } => self.linked_slot_sheet(slot, href).map(std::borrow::Cow::Borrowed),
        }
    }

    /// Read a CSSOM author handle from its current or detached source.
    pub(crate) fn with_author_style_sheet<R>(
        &self, slot: usize, read: impl FnOnce(&Stylesheet) -> R,
    ) -> Option<R> {
        if let Some(sheet) = self.constructed_sheets.detached_author_sheet(slot) {
            return Some(read(sheet));
        }
        self.slot_source_sheet(slot).map(|sheet| read(sheet.as_ref()))
    }

    /// Leave the source with its previously exposed CSSOM handle. The old slot
    /// becomes an inactive placeholder, so subsequent owners cannot reuse it.
    pub(crate) fn detach_author_style_handle(&mut self, slot: usize) -> bool {
        if !self.constructed_sheets.is_attached_author_handle(slot) {
            return false;
        }
        let Some(sheet) = self.slot_source_sheet(slot) else { return false; };
        let detached = Arc::new(sheet.into_owned());
        let handles = &mut self.constructed_sheets.0.as_mut().unwrap().author_handles;
        handles.insert(slot, Some(detached));
        self.document_stylesheets[slot] = DocumentStylesheet::Inline {
            css: Arc::from(""), media: String::new(),
        };
        self.disabled_style_slots.insert(slot);
        self.inline_stylesheet_cache.remove(&slot);
        self.loaded_stylesheet_slots.remove(&slot);
        self.async_inline_stylesheet_slots.remove(&slot);
        self.async_inline_stylesheet_requests.remove(&slot);
        self.parser_style_slots.remove(&slot);
        true
    }

    /// The slot's source sheet for writing. An inline slot's cached sheet is
    /// shared with the parse cache, so it is copied on first write; a slot
    /// still waiting for its worker parse is taken over, so a late worker
    /// result cannot replace the edited sheet.
    fn slot_source_sheet_mut(&mut self, slot: usize) -> Option<&mut Stylesheet> {
        match self.document_stylesheets.get(slot)?.clone() {
            DocumentStylesheet::Inline { css, .. } => {
                if !self.inline_cache_hit(slot, &css) {
                    let sheet = self.scope_inline_slot_sheet(slot, crate::parsed_inline_stylesheet(&css, &self.base_url));
                    self.inline_stylesheet_cache.insert(slot, CachedInlineStylesheet {
                        source: css, base_url: self.base_url.clone(), sheet,
                    });
                }
                self.async_inline_stylesheet_slots.remove(&slot);
                self.async_inline_stylesheet_requests.remove(&slot);
                Some(Arc::make_mut(&mut self.inline_stylesheet_cache.get_mut(&slot)?.sheet))
            }
            DocumentStylesheet::Linked { href, .. } => {
                if !self.loaded_stylesheet_slots.contains_key(&slot) {
                    let sheet = self.linked_slot_sheet(slot, &href)?.clone();
                    self.loaded_stylesheet_slots.insert(slot, sheet);
                }
                self.loaded_stylesheet_slots.get_mut(&slot)
            }
        }
    }

    /// Whether the aggregate is exactly the UA rules plus the present slot
    /// sheets. A `parse_html` document's aggregate comes straight from the
    /// parser with no per-slot sources yet.
    fn author_aggregate_synced(&self) -> bool {
        let mut rules = crate::css::ua_sheet::ua_rule_count(self.quirks);
        for (slot, sheet) in self.document_stylesheets.iter().enumerate() {
            if !self.slot_active(slot) { continue; }
            match sheet {
                DocumentStylesheet::Inline { css, .. } => {
                    if !self.inline_cache_hit(slot, css) {
                        if self.async_inline_stylesheet_slots.contains(&slot) { continue; }
                        return false;
                    }
                    rules += self.inline_stylesheet_cache[&slot].sheet.rules.len();
                }
                DocumentStylesheet::Linked { href, .. } => {
                    if let Some(sheet) = self.linked_slot_sheet(slot, href) { rules += sheet.rules.len(); }
                }
            }
        }
        rules + self.document_adopted_rule_count() == self.stylesheet.rules.len()
    }

    /// Before a document-wide `with_*_rule` edit: make the aggregate the
    /// UA rules plus the slot sources, so the edited rule can be traced to
    /// its sheet. A no-op once synced.
    pub(crate) fn sync_author_aggregate_for_edit(&mut self) {
        // A document with no author sheet slots (a sheet assembled by hand)
        // has nothing to rebuild from; it keeps aggregate-only edits.
        if !self.document_stylesheets.is_empty() && !self.author_aggregate_synced() {
            self.rebuild_author_aggregate_from_sources();
        }
    }

    /// Rebuild the aggregate from the slot sources (as a `<style>` change does).
    pub(crate) fn rebuild_author_aggregate_from_sources(&mut self) {
        self.rebuild_author_stylesheet_from_document_order();
        self.stylesheet.resolve_variables_for_viewport(self.viewport_w, self.viewport_h);
        self.stylesheet.rebuild_index();
        self.style_dirty = true;
    }

    /// Each present slot with its offsets in the aggregate and its rule-list
    /// length, in aggregate order. `None` when the aggregate's lists are not
    /// the UA's followed by the slots' in order (the mirror is then not
    /// placed and the aggregate is rebuilt instead).
    pub(crate) fn author_sheet_layout(&self) -> Option<Vec<(usize, SheetOffsets, usize)>> {
        let aggregate = self.stylesheet.cssom_rule_refs();
        let mut present = Vec::new();
        let mut cssom_total = 0;
        let mut kind_totals = [0usize; crate::css::cssom_rules::CssomRuleKind::ALL.len()];
        for slot in self.author_slot_cascade_order() {
            let Some(sheet) = self.slot_present_sheet(slot) else { continue; };
            let refs = sheet.cssom_rule_refs();
            cssom_total += refs.len();
            for (total, kind) in kind_totals.iter_mut().zip(CssomRuleKind::ALL) { *total += sheet.cssom_list_len(kind); }
            present.push((slot, refs));
        }
        // The document's adopted sheets follow the slots: count them in the
        // tail so the slot offsets land before them.
        for sheet in self.constructed_sheets.document_tail() {
            cssom_total += sheet.cssom_rule_refs().len();
            for (total, kind) in kind_totals.iter_mut().zip(CssomRuleKind::ALL) { *total += sheet.cssom_list_len(kind); }
        }
        let mut offsets = SheetOffsets { cssom: aggregate.len().checked_sub(cssom_total)?, kinds: [0; crate::css::cssom_rules::CssomRuleKind::ALL.len()] };
        for (index, kind) in CssomRuleKind::ALL.iter().enumerate() {
            offsets.kinds[index] = self.stylesheet.cssom_list_len(*kind).checked_sub(kind_totals[index])?;
        }
        let mut layout = Vec::with_capacity(present.len());
        for (slot, refs) in present {
            let range = aggregate.get(offsets.cssom..offsets.cssom + refs.len())?;
            if !range.iter().zip(&refs).all(|(a, b)| ref_shape(a) == ref_shape(b)) { return None; }
            let sheet = self.slot_present_sheet(slot)?;
            layout.push((slot, offsets, refs.len()));
            offsets.cssom += refs.len();
            for (index, kind) in CssomRuleKind::ALL.iter().enumerate() { offsets.kinds[index] += sheet.cssom_list_len(*kind); }
        }
        Some(layout)
    }

    /// Run `op` on the slot's source sheet (offsets zero) and, when that
    /// changed it and the slot is active, on the aggregate at the slot's
    /// offsets. `changed` says whether a result is a change.
    pub(crate) fn edit_style_sheet_slot<R>(&mut self, slot: usize, op: impl Fn(&mut Stylesheet, SheetOffsets) -> R,
        changed: impl Fn(&R) -> bool) -> Option<R> {
        let active = self.slot_active(slot);
        if active && !self.author_aggregate_synced() {
            self.rebuild_author_aggregate_from_sources();
        }
        let offsets = if active {
            self.author_sheet_layout().and_then(|layout| layout.into_iter().find(|entry| entry.0 == slot)).map(|entry| entry.1)
        } else { None };
        let result = op(self.slot_source_sheet_mut(slot)?, SheetOffsets::default());
        if !changed(&result) { return Some(result); }
        if active {
            let mirrored = offsets.is_some_and(|offsets| changed(&op(&mut self.stylesheet, offsets)));
            if !mirrored || !self.author_aggregate_synced() {
                self.rebuild_author_aggregate_from_sources();
            }
        }
        self.style_dirty = true;
        Some(result)
    }

    fn style_sheet_slot(&self, sheet: usize) -> Option<usize> {
        self.style_sheet_list().get(sheet).map(|entry| entry.slot)
    }

    /// `sheet.cssRules`, serialized (`CSSRule.cssText`). A grouping rule
    /// (`@media`, `@supports`, `@layer`, …) is one entry.
    pub fn sheet_css_rules(&self, sheet: usize) -> Option<Vec<String>> {
        self.slot_source_sheet(self.style_sheet_slot(sheet)?)?.grouped_css_rules(&[])
    }

    /// `cssRules` of the grouping rule at tree `path` of the sheet (child
    /// indices from the sheet's `cssRules` down), serialized.
    pub fn sheet_group_css_rules(&self, sheet: usize, path: &[usize]) -> Option<Vec<String>> {
        if path.is_empty() { return None; }
        self.slot_source_sheet(self.style_sheet_slot(sheet)?)?.grouped_css_rules(path)
    }

    /// `cssText` of the rule at tree `path` of the sheet.
    pub fn sheet_rule_text(&self, sheet: usize, path: &[usize]) -> Option<String> {
        self.slot_source_sheet(self.style_sheet_slot(sheet)?)?.cssom_text_at(path)
    }

    pub(crate) fn sheet_view_transition_descriptors(&self, slot: usize, path: &[usize])
        -> Option<(&'static str, Vec<String>)>
    {
        self.with_author_style_sheet(slot, |sheet| {
            let rule = sheet.cssom_view_transition_rule_at(path)?;
            Some((rule.navigation_text(), rule.types_list()))
        }).flatten()
    }

    /// The grouping rule at tree `path` (kind, `conditionText`, layer
    /// name); `None` for another rule. Its `parentRule` is `path` minus the
    /// last index (none at the top level).
    pub fn sheet_grouping_rule(&self, sheet: usize, path: &[usize]) -> Option<crate::css::cssom_rules::CssomGroup> {
        self.slot_source_sheet(self.style_sheet_slot(sheet)?)?.cssom_group_at(path).cloned()
    }

    /// `sheet.cssRules` in the tree view: each entry is a rule (with its
    /// reference into the sheet's lists, for `CSSRule.type`) or a group.
    pub fn sheet_rule_refs(&self, sheet: usize) -> Option<Vec<CssomEntry>> {
        Some(self.slot_source_sheet(self.style_sheet_slot(sheet)?)?.cssom_children(None))
    }

    /// The flat CSSOM index in the slot's source sheet of the rule at `path`.
    fn sheet_flat_rule(&self, slot: usize, path: &[usize]) -> Option<usize> {
        self.slot_source_sheet(slot)?.cssom_flat_index_at(path)
    }

    /// `sheet.insertRule(text, index)`.
    pub fn sheet_insert_rule(&mut self, sheet: usize, css_text: &str, index: usize) -> Result<usize, String> {
        self.sheet_insert_rule_in(sheet, &[], css_text, index)
    }

    /// `insertRule(text, index)` on the sheet (empty `path`) or on the
    /// grouping rule at `path`. A plain top-level insertion is mirrored onto
    /// the aggregate; any other edit rebuilds the aggregate from the sources.
    pub fn sheet_insert_rule_in(&mut self, sheet: usize, path: &[usize], css_text: &str, index: usize)
        -> Result<usize, String> {
        let slot = self.style_sheet_slot(sheet).ok_or_else(|| "IndexSizeError".to_string())?;
        // The flat point a top-level non-grouping insertion lands on.
        let flat_point = path.is_empty().then(|| self.slot_source_sheet(slot)).flatten().and_then(|source| {
            if Stylesheet::is_grouping_rule_text(css_text) { return None; }
            match source.cssom_children(None).get(index) {
                Some(CssomEntry::Rule { flat, .. }) => Some(*flat),
                Some(CssomEntry::Group(group)) => Some(source.cssom_groups[*group].start),
                None => Some(source.cssom_rule_refs().len()),
            }
        });
        self.edit_style_sheet_slot_tree(slot,
            |source| source.insert_rule_in(path, css_text, index, true),
            |aggregate, offsets| flat_point.is_some_and(|point|
                aggregate.insert_author_rule(css_text, point + offsets.cssom).is_ok()))
            .unwrap_or_else(|| Err("IndexSizeError".to_string()))
    }

    /// `sheet.deleteRule(index)`.
    pub fn sheet_delete_rule(&mut self, sheet: usize, index: usize) -> Result<(), String> {
        self.sheet_delete_rule_in(sheet, &[], index)
    }

    /// `deleteRule(index)` on the sheet (empty `path`) or the grouping rule
    /// at `path`.
    pub fn sheet_delete_rule_in(&mut self, sheet: usize, path: &[usize], index: usize) -> Result<(), String> {
        let slot = self.style_sheet_slot(sheet).ok_or_else(|| "IndexSizeError".to_string())?;
        let mut target = path.to_vec();
        target.push(index);
        // A style rule's own `cssRules` are its source children, not flat
        // rules: such an edit rebuilds the aggregate rather than mirroring.
        let flat = if self.slot_source_sheet(slot).is_some_and(|source| source.edits_style_rule_block(path)) { None }
            else { self.sheet_flat_rule(slot, &target) };
        self.edit_style_sheet_slot_tree(slot, |source| source.delete_rule_in(path, index),
            |aggregate, offsets| flat.is_some_and(|flat| aggregate.delete_rule(flat + offsets.cssom).is_ok()))
            .unwrap_or_else(|| Err("IndexSizeError".to_string()))
    }

    /// `edit_style_sheet_slot` for a tree edit: `op` edits the source sheet
    /// and `mirror` tries the same change on the aggregate at the slot's
    /// offsets; when it cannot, the aggregate is rebuilt from the sources.
    fn edit_style_sheet_slot_tree<T, E>(&mut self, slot: usize, op: impl FnOnce(&mut Stylesheet) -> Result<T, E>,
        mirror: impl FnOnce(&mut Stylesheet, SheetOffsets) -> bool) -> Option<Result<T, E>> {
        let active = self.slot_active(slot);
        if active && !self.author_aggregate_synced() {
            self.rebuild_author_aggregate_from_sources();
        }
        let offsets = if active {
            self.author_sheet_layout().and_then(|layout| layout.into_iter().find(|entry| entry.0 == slot)).map(|entry| entry.1)
        } else { None };
        let result = op(self.slot_source_sheet_mut(slot)?);
        if result.is_err() { return Some(result); }
        if active {
            let mirrored = offsets.is_some_and(|offsets| mirror(&mut self.stylesheet, offsets));
            if !mirrored || !self.author_aggregate_synced() {
                self.rebuild_author_aggregate_from_sources();
            }
        }
        self.style_dirty = true;
        Some(result)
    }

    /// `CSSStyleRule.selectorText = text` on rule `index` of the sheet.
    pub fn sheet_set_rule_selector_text(&mut self, sheet: usize, index: usize, text: &str) -> bool {
        self.sheet_set_rule_selector_text_at(sheet, &[index], text)
    }

    /// `selectorText = text` on the style rule at tree `path`.
    pub fn sheet_set_rule_selector_text_at(&mut self, sheet: usize, path: &[usize], text: &str) -> bool {
        let Some(slot) = self.style_sheet_slot(sheet) else { return false; };
        let Some(flat) = self.sheet_flat_rule(slot, path) else { return false; };
        self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.set_style_rule_selector_text(flat + offsets.cssom, text),
            |changed| *changed).unwrap_or(false)
    }

    /// `CSSStyleRule.style.getPropertyValue()`/`getPropertyPriority()`.
    pub fn sheet_rule_property(&self, sheet: usize, index: usize, name: &str) -> Option<(String, bool)> {
        self.sheet_rule_property_at(sheet, &[index], name)
    }

    /// The declared `name` of the style rule at tree `path`.
    pub fn sheet_rule_property_at(&self, sheet: usize, path: &[usize], name: &str) -> Option<(String, bool)> {
        let slot = self.style_sheet_slot(sheet)?;
        let flat = self.sheet_flat_rule(slot, path)?;
        self.slot_source_sheet(slot)?.style_rule_property(flat, name)
    }

    /// `CSSStyleRule.style.setProperty()`.
    pub fn sheet_set_rule_property(&mut self, sheet: usize, index: usize, name: &str, value: &str, priority: &str) -> bool {
        self.sheet_set_rule_property_at(sheet, &[index], name, value, priority)
    }

    /// `style.setProperty()` on the style rule at tree `path`.
    pub fn sheet_set_rule_property_at(&mut self, sheet: usize, path: &[usize], name: &str, value: &str, priority: &str)
        -> bool {
        let Some(slot) = self.style_sheet_slot(sheet) else { return false; };
        let Some(flat) = self.sheet_flat_rule(slot, path) else { return false; };
        self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.set_style_rule_property(flat + offsets.cssom, name, value, priority),
            |changed| *changed).unwrap_or(false)
    }

    /// `CSSStyleRule.style.removeProperty()`.
    pub fn sheet_remove_rule_property(&mut self, sheet: usize, index: usize, name: &str) -> Option<String> {
        let slot = self.style_sheet_slot(sheet)?;
        let flat = self.sheet_flat_rule(slot, &[index])?;
        self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.remove_style_rule_property(flat + offsets.cssom, name),
            Option::is_some).flatten()
    }

    /// The `CSSCounterStyleRule` at rule `index` of the sheet.
    pub fn sheet_counter_style_rule(&self, sheet: usize, index: usize) -> Option<crate::css::rule::CounterStyleRule> {
        let source = self.slot_source_sheet(self.style_sheet_slot(sheet)?)?;
        match source.cssom_children(None).get(index) {
            Some(CssomEntry::Rule { rule: CssomRuleRef::Other(CssomRuleKind::CounterStyle, k), .. }) =>
                source.author_counter_style_rules().nth(*k).cloned(),
            _ => None,
        }
    }

    /// Edit the `CSSCounterStyleRule` at rule `index` of the sheet (a
    /// `name` or descriptor setter); `edit` returns whether it changed.
    pub fn with_sheet_counter_style_rule(&mut self, sheet: usize, index: usize,
        edit: impl Fn(&mut crate::css::rule::CounterStyleRule) -> bool) -> Option<bool> {
        let slot = self.style_sheet_slot(sheet)?;
        let Some(CssomEntry::Rule { rule: CssomRuleRef::Other(CssomRuleKind::CounterStyle, k), .. }) =
            self.slot_source_sheet(slot)?.cssom_children(None).get(index).copied() else { return None; };
        let at = kind_slot(CssomRuleKind::CounterStyle);
        self.edit_style_sheet_slot(slot, |sheet, offsets| sheet.author_counter_style_rule_mut(k + offsets.kinds[at])
            .is_some_and(&edit), |changed| *changed)
    }

    /// The CSSPageRule at a tree path within the author sheet.
    pub(crate) fn sheet_page_rule_at(&self, sheet: usize, path: &[usize]) -> Option<crate::css::rule::PageRule> {
        let source = self.slot_source_sheet(self.style_sheet_slot(sheet)?)?;
        source.cssom_page_rule_at(path).cloned()
    }

    /// Edit the source PageRule and its active aggregate copy through the
    /// same sheet-slot transaction as other CSSOM changes.
    pub(crate) fn with_sheet_page_rule<R>(&mut self, sheet: usize, path: &[usize],
        edit: impl Fn(&mut crate::css::rule::PageRule) -> R, changed: impl Fn(&R) -> bool) -> Option<R> {
        let slot = self.style_sheet_slot(sheet)?;
        let source = self.slot_source_sheet(slot)?;
        let index = source.cssom_page_rule_index_at(path)?;
        let kind = kind_slot(CssomRuleKind::Page);
        self.edit_style_sheet_slot(slot, |sheet, offsets|
            sheet.page_rules.get_mut(index + offsets.kinds[kind]).map(&edit),
            |result| result.as_ref().is_some_and(&changed)).flatten()
    }

    pub(crate) fn with_constructed_page_rule<R>(
        &mut self,
        id: u32,
        path: &[usize],
        edit: impl FnOnce(&mut crate::css::rule::PageRule) -> R,
        changed: impl FnOnce(&R) -> bool,
    ) -> Option<R> {
        let source = &mut self.constructed_sheets.get_mut(id)?.sheet;
        let index = source.cssom_page_rule_index_at(path)?;
        let result = edit(source.page_rules.get_mut(index)?);
        if changed(&result) {
            self.constructed_sheet_changed(id);
        }
        Some(result)
    }

    /// After an edit of the aggregate's at-rule `k` of `kind` (the
    /// document-wide `with_*_rule` helpers), copy the edited rule into the
    /// source sheet of the slot that owns it, so a rebuild keeps the edit.
    pub(crate) fn persist_aggregate_kind_rule(&mut self, kind: CssomRuleKind, k: usize) {
        let at = kind_slot(kind);
        let Some(layout) = self.author_sheet_layout() else { return; };
        let lengths: Vec<(usize, usize, usize)> = layout.iter().filter_map(|(slot, offsets, _)| {
            Some((*slot, offsets.kinds[at], self.slot_present_sheet(*slot)?.cssom_list_len(kind)))
        }).collect();
        let Some(&(slot, start, _)) = lengths.iter().find(|(_, start, len)| *start <= k && k < start + len) else { return; };
        let local = k - start;
        let aggregate = &self.stylesheet;
        match kind {
            CssomRuleKind::CounterStyle => {
                let Some(rule) = aggregate.author_counter_style_rules().nth(k).cloned() else { return; };
                if let Some(target) = self.slot_source_sheet_mut(slot).and_then(|sheet| sheet.author_counter_style_rule_mut(local)) {
                    *target = rule;
                }
            }
            CssomRuleKind::Page => {
                let Some(rule) = aggregate.page_rules.get(k).cloned() else { return; };
                if let Some(target) = self.slot_source_sheet_mut(slot).and_then(|sheet| sheet.page_rules.get_mut(local)) {
                    *target = rule;
                }
            }
            CssomRuleKind::PositionTry => {
                let Some(rule) = aggregate.position_try.get(k).cloned() else { return; };
                if let Some(target) = self.slot_source_sheet_mut(slot).and_then(|sheet| sheet.position_try.get_mut(local)) {
                    *target = rule;
                }
            }
            CssomRuleKind::Keyframes => {
                let Some(rule) = aggregate.keyframe_rules.get(k).cloned() else { return; };
                if let Some(sheet) = self.slot_source_sheet_mut(slot) {
                    sheet.with_keyframes_rule(local, |target| *target = rule);
                }
            }
            CssomRuleKind::FontFeatureValues => {
                let Some(rule) = aggregate.font_feature_values.get(k).cloned() else { return; };
                if let Some(target) = self.slot_source_sheet_mut(slot).and_then(|sheet| sheet.font_feature_values.get_mut(local)) {
                    *target = rule;
                }
            }
            _ => {}
        }
    }

    /// The slot and slot-local index behind `cssRules[index]` of the legacy
    /// aggregate view (`style_sheet_css_rules(0)`). An insertion index at a
    /// boundary belongs to the later sheet, the end to the last one.
    pub(crate) fn aggregate_rule_owner(&mut self, index: usize, inserting: bool) -> Option<(usize, usize)> {
        self.sync_author_aggregate_for_edit();
        let layout = self.author_sheet_layout()?;
        let found = if inserting {
            layout.iter().rev().find(|(_, offsets, len)| offsets.cssom <= index && index <= offsets.cssom + len)
        } else {
            layout.iter().find(|(_, offsets, len)| offsets.cssom <= index && index < offsets.cssom + len)
        };
        found.map(|(slot, offsets, _)| (*slot, index - offsets.cssom))
    }

    /// `new CSSStyleSheet({baseURL})`: an empty constructed sheet; its id.
    pub fn create_constructed_sheet(&mut self, base_url: Option<&str>) -> u32 {
        let base_url = base_url.map_or_else(|| self.base_url.clone(), |base| crate::html::resolve_url(base, &self.base_url));
        let sheets = self.constructed_sheets.sheets_mut();
        sheets.push(ConstructedSheet { sheet: Stylesheet::default(), base_url, disabled: false });
        (sheets.len() - 1) as u32
    }

    /// `cssRules` of a constructed sheet, serialized.
    pub fn constructed_sheet_rules(&self, id: u32) -> Vec<String> {
        self.constructed_sheets.get(id).and_then(|sheet| sheet.sheet.grouped_css_rules(&[])).unwrap_or_default()
    }

    /// `replaceSync(text)` (CSSOM §6.1.2): the sheet's rules become those
    /// parsed from `text`.
    pub fn replace_constructed_sheet(&mut self, id: u32, css: &str) {
        let Some(entry) = self.constructed_sheets.get_mut(id) else { return };
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_with_base(css, &entry.base_url);
        entry.sheet = sheet;
        self.constructed_sheet_changed(id);
    }

    /// `insertRule(text, index)` on a constructed sheet.
    pub fn constructed_sheet_insert_rule(&mut self, id: u32, css_text: &str, index: usize) -> Result<usize, String> {
        self.constructed_sheet_insert_rule_in(id, &[], css_text, index)
    }

    pub(crate) fn constructed_sheet_insert_rule_in(
        &mut self, id: u32, path: &[usize], css_text: &str, index: usize,
    ) -> Result<usize, String> {
        let entry = self.constructed_sheets.get_mut(id).ok_or_else(|| "NotFoundError".to_string())?;
        let at = entry.sheet.insert_rule_in(path, css_text, index, true)?;
        self.constructed_sheet_changed(id);
        Ok(at)
    }

    /// `deleteRule(index)` on a constructed sheet.
    pub fn constructed_sheet_delete_rule(&mut self, id: u32, index: usize) -> Result<(), String> {
        self.constructed_sheet_delete_rule_in(id, &[], index)
    }

    pub(crate) fn constructed_sheet_delete_rule_in(
        &mut self, id: u32, path: &[usize], index: usize,
    ) -> Result<(), String> {
        let entry = self.constructed_sheets.get_mut(id).ok_or_else(|| "NotFoundError".to_string())?;
        entry.sheet.delete_rule_in(path, index)?;
        self.constructed_sheet_changed(id);
        Ok(())
    }

    /// `sheet.disabled = v` on a constructed sheet.
    pub fn set_constructed_sheet_disabled(&mut self, id: u32, disabled: bool) {
        let Some(entry) = self.constructed_sheets.get_mut(id) else { return };
        if entry.disabled != disabled {
            entry.disabled = disabled;
            self.constructed_sheet_changed(id);
        }
    }

    pub fn constructed_sheet_disabled(&self, id: u32) -> bool {
        self.constructed_sheets.get(id).is_some_and(|sheet| sheet.disabled)
    }

    /// `document.adoptedStyleSheets`: the document's adopted sheet ids.
    pub fn document_adopted_stylesheets(&self) -> Vec<u32> {
        self.constructed_sheets.document_adopted().to_vec()
    }

    /// Replace `document.adoptedStyleSheets` (CSSOM §6.1: the setter
    /// replaces the whole list; ids must name constructed sheets, which the
    /// binding checks). The aggregate is rebuilt: adopted sheets follow
    /// the document's own sheets.
    pub fn set_document_adopted_stylesheets(&mut self, sheets: Vec<u32>) {
        let sheets: Vec<u32> = sheets.into_iter().filter(|id| self.constructed_sheets.get(*id).is_some()).collect();
        if sheets.as_slice() == self.constructed_sheets.document_adopted() { return; }
        self.constructed_sheets.0.get_or_insert_with(Default::default).document_adopted = sheets;
        self.rebuild_author_aggregate_from_sources();
    }

    /// The rule count of the aggregate's tail after the author slots
    /// (`ConstructedSheets::document_tail`).
    pub(crate) fn document_adopted_rule_count(&self) -> usize {
        self.constructed_sheets.document_tail().map(|sheet| sheet.rules.len()).sum()
    }

    /// `CSS.registerProperty(definition)` (css-properties-values-api-1
    /// §3.1): a SyntaxError for an invalid definition, an
    /// InvalidModificationError for a name already registered by script;
    /// otherwise the registration applies document-wide.
    pub fn register_property(&mut self, name: &str, syntax: &str, inherits: bool, initial_value: Option<&str>) -> Result<(), String> {
        // The definition goes through the `@property` parser; text that
        // could close the rule is not a definition this path can carry.
        if [name, syntax, initial_value.unwrap_or("")].iter().any(|part| part.contains(['{', '}', ';', '"', '\\'])) {
            return Err("unsupported".into());
        }
        if !name.starts_with("--") || name.contains(char::is_whitespace) { return Err("SyntaxError".into()); }
        let initial = initial_value.map(|v| format!(" initial-value: {v};")).unwrap_or_default();
        let mut parsed = Stylesheet::default();
        parsed.parse_and_add_with_base(&format!("@property {name} {{ syntax: \"{syntax}\"; inherits: {inherits};{initial} }}"), &self.base_url);
        let [registration] = parsed.property_registrations.as_slice() else { return Err("SyntaxError".into()) };
        let registration = registration.clone();
        let inner = self.constructed_sheets.0.get_or_insert_with(Default::default);
        if inner.script_registrations.property_registrations.iter().any(|r| r.name == registration.name) {
            return Err("InvalidModificationError".into());
        }
        let mut sheet = Stylesheet::default();
        sheet.property_registrations.push(registration);
        inner.script_registrations.append_fragment(sheet);
        self.rebuild_author_aggregate_from_sources();
        self.refresh_shadow_linked_stylesheets();
        Ok(())
    }

    #[cfg(any(test, feature = "replay"))]
    pub(crate) fn script_property_registrations(&self) -> &[crate::css::PropertyRegistration] {
        self.constructed_sheets.0.as_ref().map_or(&[], |inner|
            inner.script_registrations.property_registrations.as_slice())
    }

    /// A constructed sheet changed: the document rebuilds its aggregate
    /// when it adopted the sheet, and every shadow root that adopted it
    /// rebuilds its scoped sheet (the rebuilds read the sheet by id).
    fn constructed_sheet_changed(&mut self, id: u32) {
        if self.constructed_sheets.document_adopted().contains(&id) {
            self.rebuild_author_aggregate_from_sources();
        }
        let mut adopted = false;
        Self::walk_all(&self.root, &mut |node| {
            adopted |= node.shadow_root.as_ref().is_some_and(|sr| sr.adopted_stylesheets.contains(&id));
        });
        if adopted {
            self.refresh_shadow_linked_stylesheets();
            self.style_dirty = true;
        }
    }

}
