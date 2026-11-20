//! css-shadow-parts-1: `::part()` rules from a host's tree style the elements
//! of its shadow tree that carry a matching `part`, including names forwarded
//! through nested hosts' `exportparts`.
//!
//! The cascade enters a host's shadow tree through [`enter_shadow`], which
//! resolves the host-side selectors once and keeps the applicable rules on a
//! thread-local stack while that tree cascades; [`apply_part_rules`] then
//! applies them to each exposed element before its children inherit.
//!
//! Outer-tree normal declarations land after the element's own (shadow) rules,
//! as css-cascade-5's context step orders them.

use super::*;
use crate::types::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A `::part(...)` selector split at the pseudo-element: the names it
/// requires, the host-side selector before it and the pseudo-classes after it
/// that the part element itself must match (`::part(label):hover`).
pub(crate) struct PartSelector<'a> {
    pub(crate) names: Box<[String]>,
    pub(crate) host: &'a str,
    pub(crate) state: &'a str,
}

pub(crate) fn split_part_selector(selector: &str) -> Option<PartSelector<'_>> {
    for pos in super::syntax::top_level_delimiters(selector, b':') {
        if !selector[pos..].starts_with("::") { continue; }
        let start = pos + 2;
        let Some((name, consumed, true)) = super::syntax::name_token(&selector[start..]) else { continue; };
        if !name.eq_ignore_ascii_case("part") { continue; }
        let (inner, end) = super::syntax::function_body(&selector[start..], consumed)?;
        let names = super::syntax::split_component_tokens(inner).iter()
            .map(|token| super::syntax::keyword_token(token).map(|name| name.into_owned()))
            .collect::<Option<Vec<_>>>()?;
        if names.is_empty() { return None; }
        return Some(PartSelector { names: names.into_boxed_slice(), host: selector[..pos].trim(),
            state: selector[start + end..].trim() });
    }
    None
}

/// One `::part()` rule whose host-side selector matched the host.
struct PartRule {
    names: Box<[String]>,
    /// Pseudo-classes the part element must match, as `*:hover`.
    state: Option<CssSelector>,
    /// The part's pseudo-element this rule styles, or `None`.
    pseudo: PseudoElement,
    specificity: u32,
    order: usize,
    declarations: Declarations,
    important: Declarations,
    /// A `:host::part()` rule of the host's own shadow stylesheet: it sits
    /// in the shadow tree's context, one tree scope inside the host's.
    own_tree: bool,
    /// The declaring sheet's `Stylesheet::tree_scope`, for the tree-scoped
    /// values the rule sets (css-scoping-1 §3.5).
    tree_scope: u32,
    /// The rule's `@container` conditions (its own and enclosing ones);
    /// empty when it has none. Only the container pass keeps such rules
    /// ([`enter_shadow`] `with_container`); it decides which hold.
    container: Box<[String]>,
}

fn container_headers(rule: &CssRule) -> Box<[String]> {
    std::iter::once(&rule.container_condition).chain(&rule.nested_container_conditions)
        .filter(|header| !header.is_empty()).cloned().collect()
}

/// A rule plus the `exportparts` maps (innermost host first) that rename an
/// element's part names into the names the rule's tree sees.
type Entry = (Rc<PartRule>, Rc<[Rc<[(String, String)]>]>);

thread_local! {
    static CONTEXTS: RefCell<Vec<Rc<Vec<Entry>>>> = const { RefCell::new(Vec::new()) };
}

/// Pops the shadow tree's part context when its cascade ends.
pub(crate) struct ShadowPartScope(());

impl Drop for ShadowPartScope {
    fn drop(&mut self) {
        CONTEXTS.with(|contexts| { contexts.borrow_mut().pop(); });
    }
}

/// The element-state context the cascade matches with: hover, active and
/// focus chains for `::part(x):hover` and inner rules' state pseudo-classes.
#[derive(Clone, Copy)]
pub(crate) struct ElementState<'a> {
    pub(crate) focused_box: u32,
    pub(crate) keyboard_focus: bool,
    pub(crate) hover_chain: &'a std::collections::HashSet<u32>,
    pub(crate) focus_within_chain: &'a std::collections::HashSet<u32>,
    pub(crate) active_chain: &'a std::collections::HashSet<u32>,
    pub(crate) target_id: u32,
    pub(crate) document_url: &'a str,
    pub(crate) view_transition_state: &'a super::view_transition::ViewTransitionSelectorState,
}

/// Whether any selector matches `node` with its tree ancestors (no sibling
/// context: the `::part()` host side, the part state and the inner-importance
/// check need only the element, its ancestors and element state).
fn matches_element(selectors: &[CssSelector], node: &WebCore, ancestors: &[AncestorInfo],
    state: Option<ElementState<'_>>) -> bool
{
    matches_element_in(None, selectors, node, ancestors, state)
}

/// [`matches_element`] for `rule`'s selectors inside its `@scope`, if any
/// (css-cascade-6 §2.5: `:scope::part(x)` in a prelude-less `@scope` whose
/// `<style>` is the host's child matches that host; WPT css-cascade
/// `scope-part`).
fn rule_matches_element(rule: &CssRule, node: &WebCore, ancestors: &[AncestorInfo],
    state: Option<ElementState<'_>>) -> bool
{
    matches_element_in(Some(rule), &rule.selectors, node, ancestors, state)
}

fn matches_element_in(scoped: Option<&CssRule>, selectors: &[CssSelector], node: &WebCore,
    ancestors: &[AncestorInfo], state: Option<ElementState<'_>>) -> bool
{
    let no_chain = std::collections::HashSet::new();
    let view_transition_state = state.map_or(&super::view_transition::INACTIVE_SELECTOR_STATE,
        |state| state.view_transition_state);
    let ctx = MatchContext {
        focused_box: state.map_or(0, |state| state.focused_box),
        keyboard_focus: state.is_some_and(|state| state.keyboard_focus),
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain: state.map_or(&no_chain, |state| state.hover_chain),
        focus_within_chain: state.map_or(&no_chain, |state| state.focus_within_chain),
        active_chain: state.map_or(&no_chain, |state| state.active_chain),
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: state.map_or(0, |state| state.target_id),
        document_url: state.map_or("", |state| state.document_url),
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    let ctx = match scoped {
        Some(rule) if !rule.scopes.is_empty() || rule.scope_selector.is_some() =>
            match super::cascade::scoped_match_ctx(rule, node, ancestors, ctx, view_transition_state) {
                Some(ctx) => ctx,
                None => return false,
            },
        _ => ctx,
    };
    selectors.iter().any(|selector| super::matching::matches_selector_with_view_transition(
        &selector.parts, &node.tag, &node.attributes, 0, 1, ancestors, &ctx,
        super::matching::SelectorTreeView::Raw, view_transition_state,
    ))
}

/// `exportparts`: `inner` or `inner: outer`, comma separated.
fn export_map(host: &WebCore) -> Option<Rc<[(String, String)]>> {
    let value = host.attributes.get("exportparts")?;
    let map = value.split(',').filter_map(|item| {
        let (inner, outer) = item.split_once(':').unwrap_or((item, item));
        let (inner, outer) = (inner.trim(), outer.trim());
        (!inner.is_empty() && !outer.is_empty()
            && !inner.contains(char::is_whitespace) && !outer.contains(char::is_whitespace))
            .then(|| (inner.to_owned(), outer.to_owned()))
    }).collect::<Vec<_>>();
    Some(map.into())
}

/// Begin cascading `host`'s shadow tree: `outer` is the stylesheet of the
/// tree containing `host`, `own` its shadow tree's (the cascade has taken the
/// shadow root out of `host`), `ancestors` its ancestors there.
/// `with_container`: keep the rules inside `@container` too (the container
/// pass, `css/container.rs`, which evaluates them per part element against
/// its flat-tree ancestors, css-conditional-5 §2.2); the base cascade,
/// without layout, applies none of them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enter_shadow(host: &WebCore, outer: &Stylesheet, own: &Stylesheet, ancestors: &[AncestorInfo], vw: f32, vh: f32,
    state: ElementState<'_>, with_container: bool) -> ShadowPartScope
{
    let mut entries: Vec<Entry> = Vec::new();
    let empty: Rc<[Rc<[(String, String)]>]> = Rc::from(Vec::new());
    for (order, rule) in outer.rules.iter().enumerate() {
        let Some(names) = rule.part_names.as_ref() else { continue; };
        if (!with_container && !rule.container_condition.is_empty())
            || !outer.media_matches(&rule.media_condition, vw, vh) { continue; }
        if !rule_matches_element(rule, host, ancestors, Some(state)) {
            continue;
        }
        entries.push((Rc::new(PartRule {
            names: names.clone(),
            state: rule.part_state.clone(),
            pseudo: rule.part_pseudo,
            specificity: rule.specificity,
            order,
            declarations: rule.declarations.clone(),
            important: rule.important_declarations.clone(),
            own_tree: false,
            tree_scope: outer.tree_scope,
            container: container_headers(rule),
        }), empty.clone()));
    }
    // css-shadow-parts-1 §4.1: `:host::part(x)` in the host's own shadow
    // stylesheet styles that tree's parts (WPT `exportparts-layered`); the
    // host side matches the featureless host.
    {
        let sheet = own;
        let ctx = MatchContext {
            focused_box: state.focused_box,
            keyboard_focus: state.keyboard_focus,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(host),
            namespaces: Some(&host.namespaces),
            ancestor_nodes: &[],
            hover_chain: state.hover_chain,
            focus_within_chain: state.focus_within_chain,
            active_chain: state.active_chain,
            element_id: host.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: state.target_id,
            document_url: state.document_url,
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        for (order, rule) in sheet.rules.iter().enumerate() {
            let Some(names) = rule.part_names.as_ref() else { continue; };
            if (!with_container && !rule.container_condition.is_empty())
                || !sheet.media_matches(&rule.media_condition, vw, vh) { continue; }
            if !rule.selectors.iter().any(|selector|
                super::matching::host_matches_shadow_selector(host, selector, ancestors, &ctx)) {
                continue;
            }
            entries.push((Rc::new(PartRule {
                names: names.clone(),
                state: rule.part_state.clone(),
                pseudo: rule.part_pseudo,
                specificity: rule.specificity,
                order,
                declarations: rule.declarations.clone(),
                important: rule.important_declarations.clone(),
                own_tree: true,
                tree_scope: sheet.tree_scope,
                container: container_headers(rule),
            }), empty.clone()));
        }
    }
    // Parts exposed to the host's own tree are forwarded only through
    // `exportparts`; each forwarded rule renames through this host first.
    if let Some(map) = export_map(host) {
        CONTEXTS.with(|contexts| {
            if let Some(current) = contexts.borrow().last() {
                for (rule, maps) in current.iter() {
                    let chained = std::iter::once(map.clone()).chain(maps.iter().cloned()).collect::<Vec<_>>();
                    entries.push((rule.clone(), chained.into()));
                }
            }
        });
    }
    CONTEXTS.with(|contexts| contexts.borrow_mut().push(Rc::new(entries)));
    ShadowPartScope(())
}

/// The part names `node` exposes, if it is an element of a shadow tree whose
/// part context is active.
fn part_names(node: &WebCore) -> Option<(Vec<String>, Rc<Vec<Entry>>)> {
    if !node.is_element() || crate::types::is_projected_slot_subtree(node) { return None; }
    let own = node.attributes.get("part")?.split_ascii_whitespace().map(str::to_owned).collect::<Vec<_>>();
    if own.is_empty() { return None; }
    Some((own, CONTEXTS.with(|contexts| contexts.borrow().last().cloned())?))
}

/// Whether the context entry `(rule, maps)` applies to an element exposing
/// the part names `own` (renamed outward through `maps`).
fn entry_matches(rule: &PartRule, maps: &[Rc<[(String, String)]>], own: &[String], node: &WebCore,
    ancestors: &[AncestorInfo], state: ElementState<'_>) -> bool
{
    let names = maps.iter().fold(own.to_vec(), |names, map| map.iter()
        .filter(|(inner, _)| names.contains(inner)).map(|(_, outer)| outer.clone()).collect());
    rule.names.iter().all(|name| names.contains(name))
        && rule.state.as_ref().is_none_or(|selector|
            matches_element(std::slice::from_ref(selector), node, ancestors, Some(state)))
}

/// Whether `host`'s shadow tree may take `::part()` rules inside
/// `@container`: from `outer` (the host's tree), from `own` (`:host::part()`)
/// or forwarded through the host's `exportparts` from the active context.
pub(crate) fn may_hold_container_rules(host: &WebCore, outer: &Stylesheet, own: &Stylesheet) -> bool {
    let conditional = |sheet: &Stylesheet| sheet.rules.iter()
        .any(|rule| rule.part_names.is_some() && !rule.container_condition.is_empty());
    conditional(outer) || conditional(own)
        || (host.attributes.contains_key("exportparts") && context_has_container_rules())
}

/// Whether the active part context (the container pass's) holds any rule
/// inside `@container`.
pub(crate) fn context_has_container_rules() -> bool {
    CONTEXTS.with(|contexts| contexts.borrow().last()
        .is_some_and(|context| context.iter().any(|(rule, _)| !rule.container.is_empty())))
}

/// The active context's `@container` part rules that apply to `node` and
/// whose conditions hold, by context position (keys for
/// [`apply_part_rules`]' `holding`). `holds(headers, pseudo)` answers a
/// rule's conditions; `pseudo` for a `::part()::pseudo` rule, whose query
/// containers include the part element itself (css-conditional-5 §2.2).
pub(crate) fn holding_part_rules(node: &WebCore, ancestors: &[AncestorInfo], state: ElementState<'_>,
    holds: &mut dyn FnMut(&[String], bool) -> bool) -> Vec<usize>
{
    let Some((own, context)) = part_names(node) else { return Vec::new(); };
    context.iter().enumerate().filter(|(_, (rule, maps))| !rule.container.is_empty()
        && entry_matches(rule, maps, &own, node, ancestors, state)
        && holds(&rule.container, rule.pseudo != PseudoElement::None))
        .map(|(at, _)| at).collect()
}

/// Apply the active shadow tree's `::part()` rules to `node` if it exposes a
/// matching `part`. `shadow` is the stylesheet of `node`'s own (shadow) tree
/// and `ancestors` its ancestors there: an important declaration of that tree
/// beats an outer important part declaration (css-cascade-5 context order).
/// Rules inside `@container` apply only when their context position is in
/// `holding` ([`holding_part_rules`]; the base cascade passes none).
// Out of line: inlined, its style locals sat in `apply_cascade_inner`'s
// recursive frame.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_part_rules(node: &mut WebCore, vars: &crate::types::var_map::VarMap, shadow: &Stylesheet,
    ancestors: &[AncestorInfo], vw: f32, vh: f32, state: ElementState<'_>, holding: &[usize])
{
    let Some((own, context)) = part_names(node) else { return; };
    // Each match carries the rule's tree-scope distance: 1 for the host's
    // tree, one more per `exportparts` hop.
    let mut matched = context.iter().enumerate().filter_map(|(at, (rule, maps))| {
        ((rule.container.is_empty() || holding.contains(&at))
            && entry_matches(rule, maps, &own, node, ancestors, state))
            .then_some((rule, u8::try_from(maps.len() + usize::from(!rule.own_tree)).unwrap_or(u8::MAX)))
    }).collect::<Vec<_>>();
    if matched.is_empty() { return; }
    // css-cascade-5 §6.1 context: normal declarations of an outer tree scope
    // (larger distance) win, important ones of an inner scope win.
    matched.sort_by_key(|(rule, scope)| (*scope, rule.specificity, rule.order));
    // An inner important declaration beats every outer `::part()` one, normal
    // or important (css-cascade-5 §6.1; WPT css-view-transitions
    // `shadow-part-with-name-overridden-by-important`).
    let inner_important = if !matched.is_empty() {
        shadow.rules.iter()
            .filter(|rule| !rule.important_declarations.is_empty() && rule.part_names.is_none()
                && rule.pseudo_element == PseudoElement::None && !rule.is_slotted
                && rule.container_condition.is_empty() && shadow.media_matches(&rule.media_condition, vw, vh)
                && matches_element(&rule.selectors, node, ancestors, Some(state)))
            .flat_map(|rule| rule.important_declarations.iter().map(|(property, _)| property.clone()))
            // The element's own `style` attribute is in its tree too (WPT
            // css-view-transitions `shadow-part-with-class-inside-shadow-important`).
            .chain(node.attributes.get("style").into_iter().flat_map(|inline|
                super::parser::parse_declarations_important(inline).1.keys().cloned().collect::<Vec<_>>()))
            .collect::<std::collections::HashSet<_>>()
    } else { Default::default() };
    let node_attrs = node.attributes.clone();
    let devolvable = super::cascade::devolvable_widget(node);
    // The part's own values keep its tree; each rule's name its sheet's.
    super::tree_scope::settle(&mut node.style, shadow.tree_scope);
    let style = std::sync::Arc::make_mut(&mut node.style);
    let mut important_order: Vec<_> = matched.clone();
    important_order.sort_by_key(|(rule, scope)| (std::cmp::Reverse(*scope), rule.specificity, rule.order));
    for important in [false, true] {
        let order = if important { &important_order } else { &matched };
        for (rule, scope) in order.iter().filter(|(rule, _)| rule.pseudo == PseudoElement::None) {
            for (property, value) in if important { &rule.important } else { &rule.declarations } {
                if !rule.own_tree && inner_important.contains(property) { continue; }
                // The shared substitution also resolves env(), light-dark()
                // and identifier escapes reached through var().
                let value = super::arbitrary_substitution::resolve_value_for_element(property, value, vars,
                    &node_attrs, &style.text.color_scheme).unwrap_or_else(||
                    super::apply::resolve_var_references_for_color_scheme(value, vars, &style.text.color_scheme));
                apply_property(style, property, &value);
                // A counter-style name resolves in the tree scope of the
                // declaration naming it (css-scoping-1 §3.5).
                if property.eq_ignore_ascii_case("list-style-type") || property.eq_ignore_ascii_case("list-style") {
                    style.text.counter_style_scope = *scope;
                }
            }
            super::tree_scope::settle_owned(style, rule.tree_scope);
        }
    }
    // css-ui-4 §7.2: a `::part()` rule is author CSS too, so a border or
    // background it sets devolves the widget as the element's own rules do
    // (the cascade decided `appearance_devolved` before these rules
    // applied). An important part declaration wins, then a normal one,
    // which in the outer tree's context beats the element's own normal
    // rules (WPT css-shadow `part-nested-pseudo`: a `::part(input)` border
    // squares the input's native corners).
    if devolvable {
        let important = important_order.iter().filter(|(rule, _)| rule.pseudo == PseudoElement::None)
            .filter_map(|(rule, _)| super::cascade::appearance_disabling_effect(&rule.important)).last();
        let normal = matched.iter().filter(|(rule, _)| rule.pseudo == PseudoElement::None)
            .filter_map(|(rule, _)| super::cascade::appearance_disabling_effect(&rule.declarations)).last();
        if let Some(effect) = important.or(normal) {
            style.appearance_devolved = effect && style.appearance != "none";
        }
    }
    let mut pseudos: Vec<PseudoElement> = matched.iter().map(|(rule, _)| rule.pseudo)
        .filter(|pseudo| *pseudo != PseudoElement::None).collect();
    pseudos.dedup();
    for pseudo in pseudos {
        apply_part_pseudo(node, vars, pseudo,
            matched.iter().filter(|(rule, _)| rule.pseudo == pseudo).map(|(rule, _)| rule.as_ref()));
    }
}

/// The style slot a part pseudo-element rule writes, if supported.
fn pseudo_slot(style: &mut ComputedStyle, pseudo: PseudoElement) -> Option<&mut Option<std::sync::Arc<ComputedStyle>>> {
    Some(match pseudo {
        PseudoElement::Before => &mut style.before_style,
        PseudoElement::After => &mut style.after_style,
        PseudoElement::Selection => &mut style.selection_style,
        PseudoElement::Placeholder => &mut style.placeholder_style,
        PseudoElement::Marker => &mut style.marker_style,
        PseudoElement::Backdrop => &mut style.backdrop_style,
        PseudoElement::FileSelectorButton => &mut style.file_selector_button_style,
        PseudoElement::DetailsContent => &mut style.details_content_style,
        PseudoElement::SpellingError => &mut style.spelling_error_style,
        PseudoElement::GrammarError => &mut style.grammar_error_style,
        PseudoElement::FirstLine => &mut style.first_line_style,
        PseudoElement::FirstLetter => &mut style.first_letter_style,
        PseudoElement::None | PseudoElement::Ignored | PseudoElement::Highlight(_)
        | PseudoElement::ViewTransition(_) => return None,
    })
}

/// Apply outer-tree `::part(x)::pseudo` rules (in cascade order) on top of the
/// part's own pseudo-element style. `::before`/`::after` exist only while
/// their `content` generates a box.
/// Each rule's tree-scoped values take its sheet's scope (css-scoping-1
/// §3.5), as the part's own element-level ones do.
fn apply_part_pseudo<'a>(node: &mut WebCore, vars: &crate::types::var_map::VarMap, pseudo: PseudoElement,
    rules: impl Iterator<Item = &'a PartRule> + Clone)
{
    apply_pseudo_rule_declarations(node, vars, pseudo,
        rules.map(|rule| (&rule.declarations, &rule.important, Some(rule.tree_scope))));
}

/// Apply a shadow stylesheet's `:host::pseudo` rules (in cascade order) on
/// top of the host's own pseudo-element style, as `::part(x)::pseudo` rules
/// are applied to a part's.
pub(crate) fn apply_host_pseudo_rules<'a>(node: &mut WebCore, vars: &crate::types::var_map::VarMap,
    pseudo: PseudoElement, rules: impl Iterator<Item = &'a CssRule> + Clone)
{
    // `ua_sheet::apply_host_rules` stamps the host's pseudo styles after.
    apply_pseudo_rule_declarations(node, vars, pseudo,
        rules.map(|rule| (&rule.declarations, &rule.important_declarations, None)));
}

fn apply_pseudo_rule_declarations<'a>(node: &mut WebCore, vars: &crate::types::var_map::VarMap,
    pseudo: PseudoElement, rules: impl Iterator<Item = (&'a Declarations, &'a Declarations, Option<u32>)> + Clone)
{
    let base = node.style.clone();
    let generated = matches!(pseudo, PseudoElement::Before | PseudoElement::After);
    let content = [false, true].into_iter().flat_map(|important| rules.clone().flat_map(move |rule|
        if important { rule.1.iter() } else { rule.0.iter() }))
        .filter(|(property, _)| property.eq_ignore_ascii_case("content"))
        .map(|(_, value)| resolve_var_references(value, vars)).last();
    let style = std::sync::Arc::make_mut(&mut node.style);
    let Some(slot) = pseudo_slot(style, pseudo) else { return; };
    if generated && slot.is_none() && content.is_none() { return; }
    let mut pseudo_style = slot.as_deref().cloned().unwrap_or_else(|| {
        let mut fresh = ComputedStyle::default();
        fresh.inherit_from(&base);
        fresh
    });
    for important in [false, true] {
        for rule in rules.clone() {
            for (property, value) in if important { rule.1 } else { rule.0 } {
                let value = super::arbitrary_substitution::resolve_value_for_element(property, value, vars,
                    &node.attributes, &pseudo_style.text.color_scheme).unwrap_or_else(||
                    super::apply::resolve_var_references_for_color_scheme(value, vars, &pseudo_style.text.color_scheme));
                apply_property(&mut pseudo_style, property, &value);
            }
            if let Some(scope) = rule.2 { super::tree_scope::settle_owned(&mut pseudo_style, scope); }
        }
    }
    if !generated {
        *slot = Some(std::sync::Arc::new(pseudo_style));
        return;
    }
    let text = match content.as_deref().map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("normal") => {
            *slot = None;
            return;
        }
        Some(value) => Some(super::cascade::prepare_part_generated_content(value, &node.attributes, &mut pseudo_style)),
        None => None,
    };
    let style = std::sync::Arc::make_mut(&mut node.style);
    *pseudo_slot(style, pseudo).unwrap() = Some(std::sync::Arc::new(pseudo_style));
    if let Some(text) = text {
        if pseudo == PseudoElement::Before { style.before_content = text; } else { style.after_content = text; }
    }
}

/// css-scoping-1 §3.2.2: a tree-abiding pseudo-element may follow
/// `::slotted()`. Its rules, in slotted cascade order, style the slotted
/// element's own pseudo-element: `::placeholder`, `::marker`,
/// `::file-selector-button` and the other stored pseudo styles directly, and
/// `::before`/`::after`, which exist only while `content` generates a box.
/// The light tree already cascaded the element's own pseudo rules; where it
/// generated a `::before`/`::after`, its `content` is kept (the outer tree
/// wins normal declarations, css-cascade-5 §6.1 context) while the slotted
/// declarations land on top of it, as element-level `::slotted()`
/// declarations do.
pub(crate) fn apply_slotted_pseudo_elements(
    style: &mut ComputedStyle,
    matched: Vec<(u32, usize, Option<u32>)>,
    stylesheet: &Stylesheet,
    attrs: &crate::dom::attrs::AttrMap,
) {
    let rules = &stylesheet.rules;
    let mut pseudos: Vec<PseudoElement> = Vec::new();
    for &(_, ri, _) in &matched {
        let pseudo = rules[ri].pseudo_element;
        if !pseudos.contains(&pseudo) { pseudos.push(pseudo); }
    }
    for pseudo in pseudos {
        let own: Vec<_> = matched.iter().copied()
            .filter(|&(_, ri, _)| rules[ri].pseudo_element == pseudo).collect();
        let generated = matches!(pseudo, PseudoElement::Before | PseudoElement::After);
        let base = style.clone();
        let Some(slot) = pseudo_slot(style, pseudo) else { continue; };
        let existing = slot.as_deref().cloned();
        let mut pseudo_style = existing.clone().unwrap_or_else(|| {
            if generated {
                let mut fresh = ComputedStyle::default();
                fresh.inherit_from(&base);
                fresh
            } else {
                base.clone()
            }
        });
        super::cascade::apply_slotted_matched(&mut pseudo_style, own, stylesheet, Some(&base));
        if !generated {
            *pseudo_slot(style, pseudo).unwrap() = Some(std::sync::Arc::new(pseudo_style));
            continue;
        }
        let text = match &existing {
            Some(previous) => {
                pseudo_style.rare_mut().content = previous.rare().content.clone();
                pseudo_style.rare_mut().content_value = previous.rare().content_value.clone();
                None
            }
            None => {
                let source = pseudo_style.rare().content.clone();
                let value = source.trim();
                if value.is_empty()
                    || value.eq_ignore_ascii_case("none")
                    || value.eq_ignore_ascii_case("normal")
                {
                    continue;
                }
                Some(super::cascade::prepare_part_generated_content(value, attrs, &mut pseudo_style))
            }
        };
        *pseudo_slot(style, pseudo).unwrap() = Some(std::sync::Arc::new(pseudo_style));
        if let Some(text) = text {
            if pseudo == PseudoElement::Before { style.before_content = text; } else { style.after_content = text; }
        }
    }
}
