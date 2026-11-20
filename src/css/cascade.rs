//! The cascade: the public entry points AND the core walk they run.
//!
//! ⛔ `apply_cascade_inner` used to live in `cascade_incremental.rs`, which
//! left this file as three wrappers and put the actual cascade behind a name
//! that said "incremental". The incremental HOVER path is the other file's
//! subject; the walk is this one's.

#![allow(unused_imports)]
use super::*;
use super::view_transition::{INACTIVE_SELECTOR_STATE, ViewTransitionSelectorState};
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Cascade ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct CustomDeclaration<'a> {
    name: &'a str,
    value: &'a str,
    author_origin: bool,
    layer_rank: u32,
    inline: bool,
    important: bool,
}

impl<'a> CustomDeclaration<'a> {
    pub(super) fn rule(
        name: &'a str,
        value: &'a str,
        rule: &CssRule,
        specificity: u32,
        important: bool,
    ) -> Self {
        Self {
            name,
            value,
            author_origin: is_author_origin(specificity),
            layer_rank: rule.layer_rank,
            inline: false,
            important,
        }
    }

    fn inline(name: &'a str, value: &'a str, important: bool) -> Self {
        Self {
            name,
            value,
            author_origin: true,
            layer_rank: u32::MAX,
            inline: true,
            important,
        }
    }

    fn same_layer(self, other: Self) -> bool {
        self.author_origin == other.author_origin
            && self.inline == other.inline
            && (self.inline || self.layer_rank == other.layer_rank)
    }
}

#[cfg(test)]
fn custom_declaration_value<'a>(
    declarations: &'a [CustomDeclaration<'a>],
    index: usize,
) -> Option<&'a str> {
    let mut index = index;
    loop {
        let current = declarations[index];
        let keyword = super::rule::css_wide_keyword(current.value).unwrap_or_else(|| current.value.trim());
        let layer_only = if keyword.eq_ignore_ascii_case("revert") {
            false
        } else if keyword.eq_ignore_ascii_case("revert-layer") {
            true
        } else {
            return Some(current.value);
        };
        index = previous_custom_declaration(declarations, index, layer_only)?;
    }
}

fn previous_custom_declaration(
    declarations: &[CustomDeclaration<'_>],
    index: usize,
    layer_only: bool,
) -> Option<usize> {
    let current = declarations[index];
    (0..index).rev().find(|&candidate_index| {
        let candidate = declarations[candidate_index];
        candidate.name == current.name
            && if layer_only {
                !candidate.same_layer(current)
            } else {
                candidate.author_origin != current.author_origin
            }
    })
}

struct CascadedCustomProperties<'a> {
    declarations: &'a [CustomDeclaration<'a>],
    inherited: &'a crate::types::var_map::VarMap,
    defaults: &'a crate::types::var_map::VarMap,
    lookup_scope: &'a crate::types::var_map::VarMap,
    registrations: Option<&'a super::PropertyRegistrations>,
    winners: HashMap<&'a str, usize, crate::layout::fast_hash::FastBuildHasher>,
    memo: HashMap<String, Option<String>, crate::layout::fast_hash::FastBuildHasher>,
    stack: Vec<String>,
    cyclic: HashSet<String, crate::layout::fast_hash::FastBuildHasher>,
    context: super::registered_properties::RegisteredValueContext,
    context_values: &'a [(String, String)],
    parent_style: Option<&'a ComputedStyle>,
    font_cache: Option<f32>,
    color_cache: Option<Color>,
    axes_cache: Option<ViewportAxes>,
    root_element: bool,
    /// Names whose resolved value is attr()-tainted (css-values-5 §7.7.1):
    /// from `attr()`, a tainted variable, or an `if()` condition reading one.
    tainted: HashSet<String, crate::layout::fast_hash::FastBuildHasher>,
}

impl CascadedCustomProperties<'_> {
    /// The name being resolved (the top of `stack`) read a tainted value.
    fn taint_current(&mut self) {
        if let Some(current) = self.stack.last() { self.tainted.insert(current.clone()); }
    }
    fn context_axes(&mut self) -> ViewportAxes {
        if let Some(axes) = self.axes_cache { return axes; }
        let marker = "@writing-mode";
        if self.stack.iter().any(|entry| entry == marker) {
            self.cyclic.extend(self.stack.iter().cloned());
            return self.context.axes;
        }
        self.stack.push(marker.into());
        let mut style = ComputedStyle::default();
        if let Some(parent) = self.parent_style { style.text.writing_mode = parent.text.writing_mode; }
        for (name, value) in self.context_values.to_vec() {
            if name != "writing-mode" { continue; }
            if let Some(value) = super::animation::substitute_custom_value_with_lookup(
                &value, &mut |name| self.resolve(name), 0) {
                apply_resolved_property_with_cascade_context(&mut style, &name,
                    properties::PropertyId::WritingMode, &value, self.parent_style,
                    None, &ComputedStyle::default());
            }
        }
        self.stack.pop();
        let axes = ViewportAxes::from(style.text.writing_mode);
        self.axes_cache = Some(axes);
        axes
    }

    fn context_property(&mut self, font: bool) {
        let marker = if font { "@font-size" } else { "@color" };
        if self.stack.iter().any(|entry| entry == marker) {
            self.cyclic.extend(self.stack.iter().cloned());
            return;
        }
        self.stack.push(marker.into());
        let mut style = ComputedStyle::default();
        if let Some(parent) = self.parent_style { style.inherit_from(parent); }
        style.font.font_size = CssLength::Px(self.context.font);
        style.text.color = self.context.color;
        for (name, value) in self.context_values.to_vec() {
            if (font && name != "font" && name != "font-size") || (!font && name != "color") { continue; }
            let Some(value) = super::animation::substitute_custom_value_with_lookup(
                &value, &mut |name| self.resolve(name), 0) else {
                reset_substituted_property(&mut style, properties::resolve(&name), self.parent_style);
                continue;
            };
            apply_resolved_property_with_cascade_context(&mut style, &name,
                properties::resolve(&name), &value, self.parent_style, None, &ComputedStyle::default());
        }
        self.stack.pop();
        if font {
            let axes = self.context_axes();
            let value = if self.cyclic.contains(marker) { self.context.font }
                else { style.font.font_size.resolve_query_vp_in(self.context.font, self.context.font,
                    self.context.root_font, self.context.width, self.context.height, self.context.query, axes).max(0.0) };
            self.font_cache = Some(value);
        } else {
            self.color_cache = Some(if self.cyclic.contains(marker) { self.context.color } else { style.text.color });
        }
    }

    fn resolve(&mut self, name: &str) -> Option<String> {
        if let Some(value) = self.memo.get(name) {
            let value = value.clone();
            if value.is_some() && !self.tainted.is_empty() && self.tainted.contains(name) { self.taint_current(); }
            return value;
        }
        let Some(&index) = self.winners.get(name) else {
            let value = self.lookup_scope.get(name).cloned();
            if value.is_some() && self.lookup_scope.is_tainted(name) { self.taint_current(); }
            return value;
        };
        if let Some(first) = self.stack.iter().position(|entry| entry == name) {
            self.cyclic.extend(self.stack[first..].iter().cloned());
            return None;
        }
        if self.stack.len() >= 128 {
            return None;
        }
        self.stack.push(name.to_string());
        let value = self.resolve_candidate(index);
        self.stack.pop();
        let value = if self.cyclic.contains(name) {
            None
        } else {
            value
        };
        let value = value.or_else(|| {
            self.tainted.remove(name);
            let value = self.registrations.and_then(|r| r.get(name))
                .filter(|registration| registration.syntax != "*")
                .and_then(|_| self.defaults.get(name).cloned());
            if value.is_some() && self.defaults.is_tainted(name) { self.tainted.insert(name.to_string()); }
            value
        });
        self.memo.insert(name.to_string(), value.clone());
        if value.is_some() && !self.tainted.is_empty() && self.tainted.contains(name) { self.taint_current(); }
        value
    }

    fn resolve_candidate(&mut self, mut index: usize) -> Option<String> {
        loop {
            let declaration = self.declarations[index];
            // css-values-5 §7–8: `attr()`/`if()` walk with `var()` in one
            // pass; cycles still surface through `resolve`.
            let value = if super::arbitrary_substitution::contains_attr_or_if(declaration.value) {
                let inherited = self.inherited;
                let (registrations, context) = (self.registrations, self.context);
                let (value, tainted) = super::arbitrary_substitution::substitute_custom_value_tainted(declaration.value,
                    &mut |name| self.resolve(name), &|name| inherited.get(name).cloned(), registrations, context)?;
                if tainted { self.taint_current(); }
                value
            } else if contains_var_function(declaration.value) {
                super::animation::substitute_custom_value_with_lookup(
                    declaration.value,
                    &mut |name| self.resolve(name),
                    0,
                )?
            } else {
                declaration.value.to_string()
            };
            // css-env-1 §2: `env()` substitutes at computed-value time like
            // `var()`; an unknown name without a fallback makes the value
            // invalid at computed-value time.
            let value = if contains_env_function(&value) {
                super::value_parse::resolve_environment_functions(&value)?
            } else {
                value
            };
            let keyword = super::rule::css_wide_keyword(&value).unwrap_or_else(|| value.trim());
            // A CSS-wide keyword replaces the value, and its taint.
            if super::rule::css_wide_keyword(&value).is_some() {
                self.tainted.remove(declaration.name);
                let from = if keyword.eq_ignore_ascii_case("inherit") { Some(self.inherited) }
                    else if keyword.eq_ignore_ascii_case("unset") { Some(self.defaults) } else { None };
                if from.is_some_and(|vars| vars.is_tainted(declaration.name)) {
                    self.tainted.insert(declaration.name.to_string());
                }
            }
            if keyword.eq_ignore_ascii_case("initial") {
                return self.registrations.and_then(|r| r.get(declaration.name))
                    .and_then(|r| r.computed_initial(self.context));
            }
            if keyword.eq_ignore_ascii_case("inherit") {
                return self.inherited.get(declaration.name).cloned();
            }
            if keyword.eq_ignore_ascii_case("unset") {
                return self.defaults.get(declaration.name).cloned();
            }
            if keyword.eq_ignore_ascii_case("revert") {
                let Some(previous) = previous_custom_declaration(self.declarations, index, false)
                else {
                    return self.defaults.get(declaration.name).cloned();
                };
                index = previous;
            } else if keyword.eq_ignore_ascii_case("revert-rule") {
                // css-cascade-6 §7.4: the previous declaration in cascade
                // order (same-block duplicates were dropped at parse time).
                let Some(previous) = (0..index).rev()
                    .find(|&candidate| self.declarations[candidate].name == declaration.name)
                else {
                    return self.defaults.get(declaration.name).cloned();
                };
                index = previous;
            } else if keyword.eq_ignore_ascii_case("revert-layer") {
                let Some(previous) = previous_custom_declaration(self.declarations, index, true)
                else {
                    return self.defaults.get(declaration.name).cloned();
                };
                index = previous;
            } else {
                if let Some(registration) = self.registrations.and_then(|r| r.get(declaration.name)) {
                    let needs_font = super::syntax::numeric_components(&value).iter()
                        .any(|token| token.unit.eq_ignore_ascii_case("em")
                            || self.root_element && token.unit.eq_ignore_ascii_case("rem"));
                    let needs_color = super::syntax::contains_identifier(&value, &["currentcolor"]);
                    let axes = if registration.syntax != "*"
                        && super::stylesheet::viewport_value_axes(&value) & 4 != 0 {
                        self.context_axes()
                    } else { self.context.axes };
                    if registration.syntax != "*" && needs_font && self.font_cache.is_none() {
                        self.context_property(true);
                    }
                    if registration.syntax != "*" && needs_color && self.color_cache.is_none() {
                        self.context_property(false);
                    }
                    let mut context = self.context;
                    context.axes = axes;
                    context.font = self.font_cache.unwrap_or(context.font);
                    if self.root_element { context.root_font = context.font; }
                    context.color = self.color_cache.unwrap_or(context.color);
                    // `light-dark()` in a registered value follows the element's
                    // own `color-scheme` (WPT registered-color-style-queries).
                    let _scope = (registration.syntax != "*"
                        && super::syntax::find_function(&value, "light-dark").is_some())
                        .then(|| registered_light_dark_scheme(self.context_values, self.parent_style))
                        .flatten()
                        .map(|scheme| super::value_parse::enter_color_scheme(scheme, true));
                    return registration.compute(&value, context);
                }
                return Some(value);
            }
        }
    }
}

/// The `color-scheme` that `light-dark()` in a registered value computes
/// with: the element's own winning `color-scheme` (a context value), else
/// its parent's. `VariableScopeInputs::light_dark_scheme` keys on the same
/// result, so cached scopes never cross schemes.
fn registered_light_dark_scheme<'a>(
    context_values: &'a [(String, String)],
    parent_style: Option<&'a ComputedStyle>,
) -> Option<&'a str> {
    context_values.iter().rev().find(|(name, _)| name == "color-scheme").map(|(_, value)| value.as_str())
        .or_else(|| parent_style.map(|parent| parent.text.color_scheme.as_str()))
}

pub(super) fn resolve_cascaded_custom_properties(
    declarations: &[CustomDeclaration<'_>],
    inherited: &crate::types::var_map::VarMap,
    vars: &mut crate::types::var_map::VarMap,
) {
    resolve_registered_custom_properties(declarations, inherited, inherited, None, vars,
        super::registered_properties::RegisteredValueContext::default(), &[], None, false);
}

fn resolve_registered_custom_properties(
    declarations: &[CustomDeclaration<'_>],
    inherited: &crate::types::var_map::VarMap,
    defaults: &crate::types::var_map::VarMap,
    registrations: Option<&super::PropertyRegistrations>,
    vars: &mut crate::types::var_map::VarMap,
    context: super::registered_properties::RegisteredValueContext,
    context_values: &[(String, String)],
    parent_style: Option<&ComputedStyle>,
    root_element: bool,
) -> bool {
    resolve_registered_custom_properties_from_scope(declarations, inherited, defaults,
        defaults, registrations, vars, context, context_values, parent_style, root_element)
}

fn resolve_registered_custom_properties_from_scope(
    declarations: &[CustomDeclaration<'_>],
    inherited: &crate::types::var_map::VarMap,
    defaults: &crate::types::var_map::VarMap,
    lookup_scope: &crate::types::var_map::VarMap,
    registrations: Option<&super::PropertyRegistrations>,
    vars: &mut crate::types::var_map::VarMap,
    context: super::registered_properties::RegisteredValueContext,
    context_values: &[(String, String)],
    parent_style: Option<&ComputedStyle>,
    root_element: bool,
) -> bool {
    let mut winners = HashMap::with_capacity_and_hasher(declarations.len(), Default::default());
    for (index, declaration) in declarations.iter().enumerate() {
        winners.insert(declaration.name, index);
    }
    let names: Vec<_> = winners.keys().copied().collect();
    let mut resolver = CascadedCustomProperties {
        declarations,
        inherited,
        defaults,
        lookup_scope,
        registrations,
        winners,
        memo: HashMap::default(),
        stack: Vec::new(),
        cyclic: HashSet::default(),
        context, context_values, parent_style, root_element,
        font_cache: None, color_cache: None, axes_cache: None,
        tainted: HashSet::default(),
    };
    let mut changed = false;
    // Each winning name is written once. Compare its canonical result, not raw
    // declarations: substitution, cycles and rollback must all finish first.
    for name in names {
        if let Some(value) = resolver.resolve(name) {
            let tainted = !resolver.tainted.is_empty() && resolver.tainted.contains(name);
            if vars.get(name) != Some(&value) || tainted != vars.is_tainted(name) {
                vars.insert_with_taint(name.to_string(), value, tainted);
                changed = true;
            }
        } else {
            changed |= vars.remove(name).is_some();
        }
    }
    changed
}

/// css-animations-1 §3, css-transitions-1 §3: the animation and transition
/// origins outrank normal declarations (a transition outranks `!important`
/// too), so an element's sampled custom properties replace its declared ones,
/// and its own custom properties that read one through `var()` resolve
/// against the sample. `base` is the scope without samples; each sampled
/// name's value there is recorded for the transition's after-change style
/// (`animated_custom::record_base`).
#[allow(clippy::too_many_arguments)]
fn inject_animated_custom_properties(
    node_id: u32,
    samples: &[super::animated_custom::AnimatedCustomValue],
    declarations: &[CustomDeclaration<'_>],
    base: &crate::types::var_map::VarMap,
    inherited: &crate::types::var_map::VarMap,
    defaults: &crate::types::var_map::VarMap,
    registrations: Option<&super::PropertyRegistrations>,
    context: super::registered_properties::RegisteredValueContext,
    context_values: &[(String, String)],
    parent_style: Option<&ComputedStyle>,
    root_element: bool,
) -> crate::types::var_map::VarMap {
    let mut winners = HashMap::with_capacity_and_hasher(declarations.len(), Default::default());
    for (index, declaration) in declarations.iter().enumerate() {
        winners.insert(declaration.name, index);
    }
    let mut memo: HashMap<String, Option<String>, crate::layout::fast_hash::FastBuildHasher> = HashMap::default();
    let mut tainted: HashSet<String, crate::layout::fast_hash::FastBuildHasher> = HashSet::default();
    for sample in samples {
        super::animated_custom::record_base(node_id, &sample.name,
            (base.get(&sample.name).cloned(), base.is_tainted(&sample.name)));
        // css-cascade-5 §6.1: `!important` outranks a CSS animation, not a transition.
        if !sample.transition
            && winners.get(sample.name.as_str()).is_some_and(|&index| declarations[index].important)
        {
            continue;
        }
        winners.remove(sample.name.as_str());
        if sample.tainted { tainted.insert(sample.name.clone()); }
        memo.insert(sample.name.clone(), sample.value.clone());
    }
    let sampled: Vec<(String, Option<String>)> = memo.iter().map(|(name, value)| (name.clone(), value.clone())).collect();
    let names: Vec<_> = winners.keys().copied().collect();
    let mut resolver = CascadedCustomProperties {
        declarations,
        inherited,
        defaults,
        lookup_scope: defaults,
        registrations,
        winners,
        memo,
        stack: Vec::new(),
        cyclic: HashSet::default(),
        context, context_values, parent_style, root_element,
        font_cache: None, color_cache: None, axes_cache: None,
        tainted,
    };
    let mut vars = base.clone();
    for (name, value) in sampled {
        let tainted = resolver.tainted.contains(&name);
        match value {
            Some(value) => { vars.insert_with_taint(name, value, tainted); }
            None => { vars.remove(&name); }
        }
    }
    for name in names {
        match resolver.resolve(name) {
            Some(value) => {
                let tainted = !resolver.tainted.is_empty() && resolver.tainted.contains(name);
                if vars.get(name) != Some(&value) || tainted != vars.is_tainted(name) {
                    vars.insert_with_taint(name.to_string(), value, tainted);
                }
            }
            None => { vars.remove(name); }
        }
    }
    vars
}

fn registered_context_values(
    matched: &[(u32, usize, Option<u32>)],
    rules: &[CssRule],
    inline: Option<&(Declarations, Declarations)>,
) -> Vec<(String, String)> {
    let mut values = Vec::new();
    let mut append = |declarations: &Declarations| {
        #[cfg(test)]
        rule_plan::record_source_slot_work(2, declarations.len());
        values.extend(declarations.iter().filter(|(name, _)|
            matches!(name.as_str(), "font" | "font-size" | "color" | "writing-mode" | "color-scheme"))
            .map(|(name, value)| (name.clone(), value.clone())));
    };
    for &(_, index, _) in matched { append(&rules[index].declarations); }
    if let Some((normal, _)) = inline { append(normal); }
    let mut important = matched.to_vec();
    important.sort_by(|a, b| important_cascade_cmp(&rules, *a, *b));
    for author in [true, false] {
        for &(specificity, index, _) in &important {
            if is_author_origin(specificity) == author { append(&rules[index].important_declarations); }
        }
        if author { if let Some((_, important)) = inline { append(important); } }
    }
    values
}

#[cfg(test)]
#[test]
fn custom_property_rollback_crosses_many_layers_without_recursion() {
    let mut declarations = vec![CustomDeclaration {
        name: "--ink",
        value: "red",
        author_origin: true,
        layer_rank: 0,
        inline: false,
        important: false,
    }];
    declarations.extend((1..=2048).map(|layer_rank| CustomDeclaration {
        name: "--ink",
        value: "revert-layer",
        author_origin: true,
        layer_rank,
        inline: false,
        important: false,
    }));
    assert_eq!(custom_declaration_value(&declarations, 2048), Some("red"));
}

pub(super) fn normal_cascade_cmp(
    rules: &[CssRule],
    a: (u32, usize, Option<u32>),
    b: (u32, usize, Option<u32>),
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (sp_a, idx_a, prox_a) = a;
    let (sp_b, idx_b, prox_b) = b;

    let origin_a = if is_author_origin(sp_a) { 1 } else { 0 };
    let origin_b = if is_author_origin(sp_b) { 1 } else { 0 };
    match origin_a.cmp(&origin_b) {
        Ordering::Equal => {}
        other => return other,
    }

    match rules[idx_a].layer_rank.cmp(&rules[idx_b].layer_rank) {
        Ordering::Equal => {}
        other => return other,
    }

    match sp_a.cmp(&sp_b) {
        Ordering::Equal => {}
        other => return other,
    }

    // CSS Cascade 6 §4.2: Scope Proximity
    // For scoped declarations with equal specificity, the declaration with
    // the shorter proximity from the scoping root to the scoped element wins.
    if let (Some(dist_a), Some(dist_b)) = (prox_a, prox_b) {
        match dist_b.cmp(&dist_a) {
            Ordering::Equal => {}
            other => return other,
        }
    }

    // Tie-break by stylesheet source order
    idx_a.cmp(&idx_b)
}

pub(super) fn important_cascade_cmp(
    rules: &[CssRule],
    a: (u32, usize, Option<u32>),
    b: (u32, usize, Option<u32>),
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (sp_a, idx_a, prox_a) = a;
    let (sp_b, idx_b, prox_b) = b;

    let layer_a = rules[idx_a].layer_rank;
    let rev_layer_a = if layer_a == u32::MAX {
        0
    } else {
        u32::MAX - layer_a
    };
    let layer_b = rules[idx_b].layer_rank;
    let rev_layer_b = if layer_b == u32::MAX {
        0
    } else {
        u32::MAX - layer_b
    };
    match rev_layer_a.cmp(&rev_layer_b) {
        Ordering::Equal => {}
        other => return other,
    }

    match sp_a.cmp(&sp_b) {
        Ordering::Equal => {}
        other => return other,
    }

    if let (Some(dist_a), Some(dist_b)) = (prox_a, prox_b) {
        match dist_b.cmp(&dist_a) {
            Ordering::Equal => {}
            other => return other,
        }
    }

    idx_a.cmp(&idx_b)
}

fn apply_inherit_at_cascade_position(
    style: &mut ComputedStyle,
    parent: Option<&ComputedStyle>,
    id: properties::PropertyId,
) {
    if let Some(parent) = parent {
        copy_property_from_parent(style, parent, property_defs::get(id).name);
        if !property_defs::get(id).inherited {
            if !style.rare().inherits_reset_property { style.rare_mut().inherits_reset_property = true; }
            super::zoom::note_inherited_reset(id);
        }
        // css-anchor-position-1 §5.1: layout hands this style the parent's
        // chosen `@position-try` values (`anchor_position::inherit_try_values`).
        let try_bit = super::anchor::try_inherit_bit(id);
        if try_bit != 0 { style.rare_mut().position_try_inherits |= try_bit; }
    } else {
        apply_css_value(style, id, &crate::types::CssValue::Initial);
    }
    super::fill_stroke::mark_explicit(style, id);
}

fn apply_initial_after_rollback(style: &mut ComputedStyle, id: properties::PropertyId) {
    apply_css_value(style, id, &crate::types::CssValue::Initial);
    super::fill_stroke::clear_provenance(style, id);
}

fn reset_substituted_property(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    parent: Option<&ComputedStyle>,
) {
    let def = property_defs::get(id);
    if matches!(id, properties::PropertyId::Fill | properties::PropertyId::Stroke) {
        if let Some(parent) = parent {
            super::fill_stroke::copy_legacy(style, parent, id);
        } else {
            super::fill_stroke::copy_legacy(style, &ComputedStyle::default(), id);
        }
    }
    if !def.longhands.is_empty() {
        for &longhand in def.longhands {
            reset_substituted_property(style, longhand, parent);
        }
    } else if let Some(parent) = parent.filter(|_| def.inherited) {
        copy_property_from_parent(style, parent, def.name);
    } else {
        apply_css_value(style, id, &crate::types::CssValue::Initial);
    }
}

/// How often declaration substitution repeats the same value in the same
/// scope and colour scheme.
#[cfg(test)]
pub(crate) mod substitution_census {
    use std::sync::Mutex;
    type Seen = std::collections::HashSet<(String, usize, String)>;
    static CENSUS: Mutex<Option<(usize, Seen)>> = Mutex::new(None);
    static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub(crate) fn start() {
        *CENSUS.lock().unwrap() = Some((0, Seen::new()));
        ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub(super) fn note(value: &str, vars: &crate::types::var_map::VarMap, scheme: &str) {
        if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) { return; }
        if let Some((calls, seen)) = CENSUS.lock().unwrap().as_mut() {
            *calls += 1;
            seen.insert((value.to_string(), vars.identity(), scheme.to_string()));
        }
    }
    /// Bypasses `SubstitutionCache`, for parity with substituting every time.
    pub(crate) static CACHE_DISABLED: AtomicBool = AtomicBool::new(false);
    /// Drops the scope from the cache key, so the fixture can show its parity
    /// check failing.
    pub(crate) static KEY_WITHOUT_SCOPE: AtomicBool = AtomicBool::new(false);
    static CACHED: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    pub(super) fn cache_disabled() -> bool { CACHE_DISABLED.load(Relaxed) }
    pub(super) fn key_without_scope() -> bool { KEY_WITHOUT_SCOPE.load(Relaxed) }
    pub(super) fn cached(hit: bool) { CACHED[usize::from(!hit)].fetch_add(1, Relaxed); }
    /// Cache hits and misses since the last call.
    pub(crate) fn take_cached() -> [usize; 2] { std::array::from_fn(|index| CACHED[index].swap(0, Relaxed)) }
    /// Calls and distinct (value, scope, colour scheme) triples since `start`.
    pub(crate) fn take() -> (usize, usize) {
        ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
        CENSUS.lock().unwrap().take().map_or((0, 0), |(calls, seen)| (calls, seen.len()))
    }
}

/// What substituting a declaration value yields; it depends only on the value,
/// the variable scope, the colour-scheme inputs and the environment.
#[derive(Clone)]
struct Substitution {
    /// The value held `var()` or `env()`, so the declaration resets first.
    substituted: bool,
    /// The value to apply; `unset` when substitution failed.
    resolved: String,
    /// `viewport_value_axes` of a substituted result.
    source_axes: u8,
}

fn substitute_declaration(value: &str, vars: &crate::types::var_map::VarMap, color_scheme: &str) -> Substitution {
    let first = super::apply::first_var_function(value);
    let resolved = super::apply::resolve_substitutions_for_color_scheme(value, first, vars, color_scheme);
    if !(first.is_some() || contains_env_function(value)) {
        return Substitution { substituted: false, resolved, source_axes: 0 };
    }
    if resolved.trim().is_empty() || contains_var_function(&resolved) {
        return Substitution { substituted: true, resolved: "unset".to_string(), source_axes: 0 };
    }
    let source_axes = super::stylesheet::viewport_value_axes(&resolved);
    Substitution { substituted: true, resolved, source_axes }
}

/// css-values-5 §7–8: a value with `attr()` or `if()`; invalid at
/// computed-value time is `unset`.
fn substitute_arbitrary_declaration(value: &str, vars: &crate::types::var_map::VarMap, color_scheme: &str,
    content: bool) -> Substitution {
    let Some(expanded) = super::arbitrary_substitution::substitute_declaration_value(value, vars, content) else {
        return Substitution { substituted: true, resolved: "unset".to_string(), source_axes: 0 };
    };
    let mut substitution = substitute_declaration(&expanded, vars, color_scheme);
    if !substitution.substituted {
        substitution.source_axes = super::stylesheet::viewport_value_axes(&substitution.resolved);
    }
    substitution.substituted = true;
    if substitution.resolved.trim().is_empty() { substitution.resolved = "unset".to_string(); }
    substitution
}

/// Substitutions already made in one cascade task, by value, scope and
/// colour-scheme inputs. Each entry holds its scope, so the scope's address
/// cannot be reused while the entry names it.
#[derive(Default)]
pub(crate) struct SubstitutionCache {
    entries: HashMap<u64, Vec<SubstitutionEntry>, crate::layout::fast_hash::FastBuildHasher>,
    count: usize,
}

struct SubstitutionEntry {
    value: Box<str>,
    scope: crate::types::var_map::VarMap,
    color_scheme: Box<str>,
    scheme_context: Option<bool>,
    preference: super::ColorSchemePreference,
    substitution: Substitution,
}

const MAX_CACHED_SUBSTITUTIONS: usize = 4096;

impl SubstitutionCache {
    fn substitute(&mut self, value: &str, vars: &crate::types::var_map::VarMap, color_scheme: &str) -> Substitution {
        #[cfg(test)]
        if substitution_census::cache_disabled() { return substitute_declaration(value, vars, color_scheme); }
        use std::hash::{Hash, Hasher};
        let scheme_context = super::value_parse::color_scheme_context();
        let preference = crate::css::color_scheme_preference();
        #[cfg(test)]
        let key_scope = if substitution_census::key_without_scope() { 0 } else { vars.identity() };
        #[cfg(not(test))]
        let key_scope = vars.identity();
        let mut hasher = crate::layout::fast_hash::FastHasher::default();
        (value, key_scope, color_scheme, scheme_context).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(entry) = self.entries.get(&key).and_then(|bucket| bucket.iter().find(|entry|
            &*entry.value == value && (key_scope == 0 || entry.scope.ptr_eq(vars))
                && &*entry.color_scheme == color_scheme && entry.scheme_context == scheme_context
                && entry.preference == preference)) {
            #[cfg(test)]
            substitution_census::cached(true);
            return entry.substitution.clone();
        }
        #[cfg(test)]
        substitution_census::cached(false);
        let substitution = substitute_declaration(value, vars, color_scheme);
        if self.count < MAX_CACHED_SUBSTITUTIONS {
            self.count += 1;
            self.entries.entry(key).or_default().push(SubstitutionEntry {
                value: value.into(), scope: vars.clone(), color_scheme: color_scheme.into(), scheme_context,
                preference, substitution: substitution.clone(),
            });
        }
        substitution
    }
}

/// A winning variable declaration cannot fall back to an earlier declaration
/// when substitution fails. Parsers that discard invalid values start at unset.
fn resolve_cascade_declaration(
    value: &str,
    vars: &crate::types::var_map::VarMap,
    style: &mut ComputedStyle,
    parent: Option<&ComputedStyle>,
    prop: &str,
) -> String {
    resolve_cascade_declaration_in(None, value, vars, style, parent, prop)
}

/// `resolve_cascade_declaration`, reusing `cache`'s substitutions.
fn resolve_cascade_declaration_in(
    cache: Option<&mut SubstitutionCache>,
    value: &str,
    vars: &crate::types::var_map::VarMap,
    style: &mut ComputedStyle,
    parent: Option<&ComputedStyle>,
    prop: &str,
) -> String {
    #[cfg(test)]
    substitution_census::note(value, vars, &style.text.color_scheme);
    let substitution = match cache {
        // Per element (attributes), so never cached.
        // A `var()` of an attr()-tainted custom property walks too (§7.7.1).
        _ if super::arbitrary_substitution::declaration_needs_walk(value, prop == "content")
            || super::arbitrary_substitution::needs_taint_walk(value, vars) =>
            substitute_arbitrary_declaration(value, vars, &style.text.color_scheme, prop == "content"),
        Some(cache) => cache.substitute(value, vars, &style.text.color_scheme),
        None => substitute_declaration(value, vars, &style.text.color_scheme),
    };
    // A `light-dark()` is resolved before the declaration's grammar sees it,
    // but the grammar models it (`parse_color`, the cursor image list), so a
    // value whose unresolved form it rejects (`cursor: light-dark(url(a),
    // linear-gradient(red)), pointer`, WPT `cursor-invalid`; `color:
    // light-dark(red, bogus)`) is invalid at parse time: the unresolved value
    // goes to the applier, whose checked grammar drops it and keeps the
    // earlier declaration. Custom properties keep their tokens as written.
    let id = properties::resolve(prop);
    if !substitution.substituted && id != properties::PropertyId::Unknown
        && super::apply::contains_light_dark_function(value)
        && !super::apply::declaration_grammar_memo(id, value.trim())
    {
        return value.to_string();
    }
    // css-cascade-6 §7.4: a substitution that yields `revert-rule` keeps the
    // value the earlier rules left, so the property is not reset first.
    if substitution.substituted
        && super::rule::css_wide_keyword(&substitution.resolved) != Some("revert-rule") {
        reset_substituted_property(style, properties::resolve(prop), parent);
        let source_axes = substitution.source_axes;
        let axes = if super::stylesheet::viewport_computed_property(prop) { source_axes } else { source_axes & 4 };
        if axes != 0 { style.rare_mut().viewport_style_axes |= axes; }
    }
    substitution.resolved
}

fn apply_css_value_with_cascade_context(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    val: &crate::types::CssValue,
    local_vars: &crate::types::var_map::VarMap,
    parent_style: Option<&ComputedStyle>,
    revert_base: Option<&ComputedStyle>,
    revert_layer_base: &ComputedStyle,
) {
    apply_css_value_with_cascade_context_in(None, style, id, val, local_vars, parent_style, revert_base,
        revert_layer_base);
}

/// `apply_css_value_with_cascade_context`, reusing `substitutions`.
fn apply_css_value_with_cascade_context_in(
    substitutions: Option<&mut SubstitutionCache>,
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    val: &crate::types::CssValue,
    local_vars: &crate::types::var_map::VarMap,
    parent_style: Option<&ComputedStyle>,
    revert_base: Option<&ComputedStyle>,
    revert_layer_base: &ComputedStyle,
) {
    use crate::types::CssValue;
    let name = property_defs::get(id).name;
    match val {
        CssValue::Inherit => apply_inherit_at_cascade_position(style, parent_style, id),
        CssValue::Unset if properties::is_inherited(id) => {
            if let Some(parent) = parent_style {
                copy_property_from_parent(style, parent, name);
            } else {
                apply_css_value(style, id, &CssValue::Initial);
                super::apply::note_local_inherited_property(style, id, false);
            }
            super::fill_stroke::mark_explicit(style, id);
        }
        CssValue::RevertLayer => copy_property_from_style(style, revert_layer_base, name),
        CssValue::Revert => {
            if let Some(base) = revert_base {
                copy_property_from_style(style, base, name);
            } else {
                apply_initial_after_rollback(style, id);
            }
        }
        CssValue::Raw(s) => {
            // An invalid substitution resolves to `unset`.
            let resolved = resolve_cascade_declaration_in(substitutions, s, local_vars, style, parent_style, name);
            apply_resolved_property_with_cascade_context(
                style,
                name,
                id,
                &resolved,
                parent_style,
                revert_base,
                revert_layer_base,
            );
        }
        _ => apply_css_value(style, id, val),
    }
}

#[cfg(test)]
thread_local! {
    static DECLARATION_LOCAL_COMPILED_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DECLARATION_LOCAL_COMPILED_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DECLARATION_LOCAL_STATIC_RAW_APPLICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn try_apply_static_compiled_declaration(
    style: &mut ComputedStyle,
    id: properties::PropertyId,
    compiled: Option<&(properties::PropertyId, crate::types::CssValue)>,
) -> bool {
    use crate::types::CssValue;
    let Some((compiled_id, value)) = compiled else { return false; };
    // Contextual values and CSS-wide keywords retain the original raw path.
    if *compiled_id != id || matches!(value, CssValue::Raw(_) | CssValue::Inherit
        | CssValue::Initial | CssValue::Unset | CssValue::Revert | CssValue::RevertLayer)
    {
        return false;
    }
    #[cfg(test)]
    if DECLARATION_LOCAL_COMPILED_DISABLED.with(|disabled| disabled.get()) {
        DECLARATION_LOCAL_STATIC_RAW_APPLICATIONS.with(|count| count.set(count.get() + 1));
        return false;
    }
    #[cfg(test)]
    DECLARATION_LOCAL_COMPILED_REUSES.with(|count| count.set(count.get() + 1));
    apply_css_value(style, id, value);
    true
}

#[cfg(test)]
mod declaration_local_compiled_tests {
    use super::*;

    fn tree(items: usize) -> WebCore {
        let mut root = WebCore::new("main");
        root.node_id = 1;
        for index in 0..items {
            let mut item = WebCore::new("a");
            item.node_id = index as u32 + 2;
            item.attributes.insert("id", format!("item-{index}"));
            item.attributes.insert("class", "item");
            item.attributes.insert("href", format!("/item-{index}"));
            root.children.push(item);
        }
        root
    }

    fn cascade(input: &WebCore, sheet: &Stylesheet, disabled: bool) -> (WebCore, usize, usize) {
        struct Reset(bool);
        impl Drop for Reset {
            fn drop(&mut self) {
                DECLARATION_LOCAL_COMPILED_DISABLED.with(|disabled| disabled.set(self.0));
            }
        }
        let _reset = Reset(DECLARATION_LOCAL_COMPILED_DISABLED.with(|flag| flag.replace(disabled)));
        DECLARATION_LOCAL_COMPILED_REUSES.with(|count| count.set(0));
        DECLARATION_LOCAL_STATIC_RAW_APPLICATIONS.with(|count| count.set(0));
        let mut output = input.clone();
        apply_cascade(&mut output, sheet, None, 16.0);
        (output,
            DECLARATION_LOCAL_COMPILED_REUSES.with(|count| count.get()),
            DECLARATION_LOCAL_STATIC_RAW_APPLICATIONS.with(|count| count.get()))
    }

    fn assert_styles_equal(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.attributes, expected.attributes);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}",
            actual.tag, actual.attributes.get("id"));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles_equal(actual, expected);
        }
    }


    fn assert_parity(input: &WebCore, sheet: &Stylesheet) -> WebCore {
        let (actual, reuses, raw) = cascade(input, sheet, false);
        let (expected, disabled_reuses, expected_raw) = cascade(input, sheet, true);
        assert_styles_equal(&actual, &expected);
        assert!(reuses > 0, "fixture must exercise declaration-local reuse");
        assert_eq!(disabled_reuses, 0);
        assert_eq!(raw, 0);
        assert_eq!(reuses, expected_raw, "each reuse replaces one eligible static raw application");
        actual
    }

    #[test]
    fn pseudo_declaration_local_compiled_reuse_counts_both_tiers() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            main { --size: 17px }
            .item::before {
                unknown-property: ignored; --local: .6; content: '';
                display: block; width: 4px; width: var(--size); height: 6px; opacity: .5;
                color: currentColor; font-size: inherit; color-scheme: light;
                unknown-property: ignored !important; --important: 1 !important;
                content: 'prefix' !important; width: 7px !important; height: 8px !important;
                opacity: var(--local) !important;
            }
        "#);
        sheet.rebuild_index();
        let input = tree(32);
        let (actual, reuses, raw) = cascade(&input, &sheet, false);
        let (expected, disabled_reuses, baseline_raw) = cascade(&input, &sheet, true);
        assert_styles_equal(&actual, &expected);
        assert_eq!(reuses, 32 * 6, "six static pseudo declarations per originating element");
        assert_eq!(raw, 0);
        assert_eq!(disabled_reuses, 0);
        assert_eq!(baseline_raw, reuses);
        for item in &actual.children {
            let pseudo = item.style.before_style.as_ref().unwrap();
            assert_eq!(pseudo.box_.width, CssLength::Px(7.0));
            assert_eq!(pseudo.box_.height, CssLength::Px(8.0));
            let rendered = item.children.iter().find(|child| child.tag == "::before")
                .expect("block before pseudo must be materialized");
            assert_eq!(rendered.text, "prefix");
            assert!(item.style.before_content.is_empty(), "materialization consumes staged text");
        }
    }

    #[test]
    fn pseudo_declaration_local_compiled_reuse_preserves_counters_content_and_reverts() {
        for value in ["var(--size)", "var(--absent)", "var(--absent, inherit)",
            "var(--absent, initial)", "var(--absent, revert-layer)"]
        {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(r#".item::before { height: 13px !important }"#);
            sheet.parse_and_add_author(&format!(r#"
                @layer base, theme;
                main {{ --size:17px; color:#123456; counter-reset:section }}
                @layer base {{ .item::before {{ width:31px; border:2px solid red; color:blue }} }}
                @layer theme {{ .item::before {{
                    content:attr(id) counter(section); counter-increment:section;
                    --local:var(--size); unknown-property:ignored;
                    width:23px; width:{value}; height:9px; opacity:.7;
                    border-top-width:4px; border:var(--absent);
                    color:currentColor; font-size:inherit; display:unset;
                    min-width:initial; max-width:revert-layer;
                    height:8px !important; padding-left:2px !important;
                }} }}
                .item::after {{ content:'tail'; display:block; width:6px; color:currentColor }}
            "#));
            sheet.rebuild_index();
            let actual = assert_parity(&tree(4), &sheet);
            for (index, item) in actual.children.iter().enumerate() {
                let pseudo = item.style.before_style.as_ref().unwrap();
                assert_eq!(pseudo.box_.height, CssLength::Px(13.0), "UA important wins on pseudos");
                assert_eq!(item.style.before_content, format!("item-{index}{}", index + 1));
                let rendered = item.children.iter().find(|child| child.tag == "::after")
                    .expect("block after pseudo must be materialized");
                assert_eq!(rendered.text, "tail");
                assert!(item.style.after_content.is_empty(), "materialization consumes staged text");
            }
        }
    }

    #[test]
    fn declaration_local_compiled_reuse_counts_static_normal_and_important_applications() {
        for (normal_opacity, important_opacity, static_per_item) in [
            ("var(--alpha)", "var(--alpha)", 5),
            (".5", "var(--alpha)", 6),
            ("var(--alpha)", ".5", 6),
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(r#"
                main {{ --alpha: .5 }}
                .item {{
                    --local: 1; unknown-property: ignored; color-scheme: light;
                    width: 4px; height: 6px; display: block; opacity: {normal_opacity};
                    width: 7px !important; height: 8px !important;
                    opacity: {important_opacity} !important;
                }}
            "#));
            sheet.rebuild_index();
            let input = tree(32);
            let (actual, reuses, raw) = cascade(&input, &sheet, false);
            let (expected, disabled_reuses, expected_raw) = cascade(&input, &sheet, true);
            assert_styles_equal(&actual, &expected);
            assert_eq!((reuses, raw), (32 * static_per_item, 0));
            assert_eq!((disabled_reuses, expected_raw), (0, 32 * static_per_item));
            for item in &actual.children {
                assert_eq!(item.style.box_.width, CssLength::Px(7.0));
                assert_eq!(item.style.box_.height, CssLength::Px(8.0));
                assert_eq!(item.style.effects.opacity, 0.5);
            }
        }
    }

    #[test]
    fn declaration_local_compiled_reuse_preserves_order_and_contextual_values() {
        for scheme in ["light", "dark"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(r#"
                main {{ --alpha: .6; color: #123456; direction: rtl; text-align: end }}
                .item {{
                    --local: 1; unknown-property: ignored;
                    color-scheme: light; color-scheme: dark;
                    width: 11px; width: nonsense; height: 9px;
                    margin: 12px; margin-top: 3px; margin: 7px; margin-left: 2px;
                    border-top-width: 2px; border: 4px solid; border-left-width: 1px;
                    color: red; color: currentColor; background-color: Canvas;
                    text-align-last: match-parent; font-size: 1.25em;
                    opacity: var(--alpha); max-width: env(safe-area-inset-top);
                }}
            "#));
            sheet.rebuild_index();
            let mut input = tree(1);
            input.children[0].attributes.insert("style", format!("color-scheme:{scheme}"));
            let actual = assert_parity(&input, &sheet);
            assert_eq!(actual.children[0].style.box_.width, CssLength::Px(11.0));
            assert_eq!(actual.children[0].style.text.color, actual.style.text.color);
        }
    }

    #[test]
    fn declaration_local_compiled_reuse_preserves_invalid_substitution_and_layer_reverts() {
        for value in ["var(--size)", "var(--absent)", "var(--cycle)",
            "var(--absent, nonsense)", "var(--absent, inherit)",
            "var(--absent, initial)", "var(--absent, unset)",
            "var(--absent, revert)", "var(--absent, revert-layer)"]
        {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!(r#"
                @layer base, theme;
                main {{ --size: 17px; --cycle: var(--cycle); width: 41px; color: #123456 }}
                @layer base {{ .item {{ width: 31px; height: 32px; margin: 20px }} }}
                @layer theme {{ .item {{
                    width: 23px; width: {value}; height: 9px; opacity: .7;
                    margin-top: 3px; margin: var(--absent); padding-left: 2px;
                    color: currentColor; font-size: inherit; display: unset;
                    min-width: initial; max-width: revert-layer;
                }} }}
            "#));
            sheet.rebuild_index();
            let actual = assert_parity(&tree(1), &sheet);
            if value == "var(--absent)" || value == "var(--absent, nonsense)" {
                assert_eq!(actual.children[0].style.box_.width, CssLength::Auto,
                    "invalid substituted winner must not revive the earlier width");
            }
        }
    }

    #[test]
    fn declaration_local_compiled_reuse_preserves_important_origins_inline_and_state() {
        for value in ["var(--size)", "var(--absent)", "var(--absent, revert-layer)"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(r#"
                .item { height: 13px !important; opacity: var(--alpha) !important;
                    color: currentColor !important }
            "#);
            sheet.parse_and_add_author(&format!(r#"
                @layer base, theme;
                main {{ --size: 17px; --alpha: .6; color: #123456 }}
                @layer base {{ .item {{ width: 31px !important; opacity: .8 !important }} }}
                @layer theme {{ .item {{
                    unknown-property: ignored; --local: 1; color-scheme: dark !important;
                    width: 23px !important; width: {value} !important;
                    height: 9px !important; margin: 12px !important; margin-top: 3px !important;
                    color: currentColor; padding-left: 2px;
                }} }}
                .item:hover {{ --state: 19px; width: var(--state); height: 14px; color: currentColor }}
                .item:visited {{ color: var(--visited, #228822); opacity: .7 }}
                .item::before {{ content: 'prefix'; width: var(--size); height: 2px; color: currentColor }}
            "#));
            sheet.rebuild_index();
            let mut input = tree(1);
            input.children[0].attributes.insert("style",
                "width:29px; height:30px !important; color:var(--missing, currentColor) !important");
            let actual = assert_parity(&input, &sheet);
            let item = &actual.children[0];
            assert_eq!(item.style.box_.height, CssLength::Px(13.0), "UA important must beat inline important");
            assert!(item.style.hover_style.is_some());
            assert!(item.style.visited_style.is_some());
            assert!(item.style.before_style.is_some());
        }
    }
}

fn resolved_value_inherits(id: properties::PropertyId, keyword: &str) -> bool {
    keyword.eq_ignore_ascii_case("inherit")
        || (keyword.eq_ignore_ascii_case("unset") && properties::is_inherited(id))
        // On `color` only, currentColor resolves to the parent's color rather
        // than an earlier declaration on the same element (CSS Color 4).
        || (id == properties::PropertyId::Color
            && super::syntax::keyword_eq(keyword, "currentcolor"))
}

fn apply_resolved_property_with_cascade_context(
    style: &mut ComputedStyle,
    prop: &str,
    id: properties::PropertyId,
    value: &str,
    parent_style: Option<&ComputedStyle>,
    revert_base: Option<&ComputedStyle>,
    revert_layer_base: &ComputedStyle,
) {
    let trimmed = super::rule::css_wide_keyword(value).unwrap_or_else(|| value.trim());
    if id == properties::PropertyId::All {
        if super::rule::css_wide_keyword(value).is_some() {
            for legacy in [properties::PropertyId::Fill, properties::PropertyId::Stroke] {
                apply_resolved_property_with_cascade_context(style,
                    property_defs::get(legacy).name, legacy, value,
                    parent_style, revert_base, revert_layer_base);
            }
            for &longhand in property_defs::get(id).longhands {
                apply_resolved_property_with_cascade_context(style,
                    property_defs::get(longhand).name, longhand, value,
                    parent_style, revert_base, revert_layer_base);
            }
        }
        return;
    }
    if resolved_value_inherits(id, trimmed) {
        apply_inherit_at_cascade_position(style, parent_style, id);
    } else if trimmed.eq_ignore_ascii_case("revert-layer") {
        copy_property_from_style(style, revert_layer_base, prop);
    } else if trimmed.eq_ignore_ascii_case("revert") {
        if let Some(base) = revert_base {
            copy_property_from_style(style, base, prop);
        } else {
            apply_initial_after_rollback(style, id);
        }
    } else if id == properties::PropertyId::TextAlign && trimmed.eq_ignore_ascii_case("match-parent") {
        // css-text-3 §7.1: `match-parent` inherits the parent's value with
        // `start` and `end` resolved against the parent's direction (WPT
        // `text-align-match-parent-*`).
        super::apply::note_local_inherited_property(style, id, false);
        // On the root element it computes to `start` (WPT
        // `text-align-match-parent-root-rtl`).
        let align = parent_style.map_or(TextAlign::Start, |parent| match parent.text.text_align {
            TextAlign::Start => if parent.text.direction == Direction::RTL { TextAlign::Right } else { TextAlign::Left },
            TextAlign::End => if parent.text.direction == Direction::RTL { TextAlign::Left } else { TextAlign::Right },
            value => value,
        });
        if style.text.text_align != align {
            style.text.text_align = align;
        }
    } else if id == properties::PropertyId::TextAlignLast && trimmed.eq_ignore_ascii_case("match-parent") {
        super::apply::note_local_inherited_property(style, id, false);
        let align = parent_style.and_then(|parent| parent.rare().text_align_last.map(|align| match align {
            TextAlign::Start => if parent.text.direction == Direction::RTL { TextAlign::Right } else { TextAlign::Left },
            TextAlign::End => if parent.text.direction == Direction::RTL { TextAlign::Left } else { TextAlign::Right },
            value => value,
        }));
        if style.rare().text_align_last != align {
            style.rare_mut().text_align_last = align;
        }
    } else {
        apply_property_by_id_str(style, id, value);
    }
}

fn rule_color_schemes(rule: &CssRule, important: bool) -> impl Iterator<Item = (bool, &str)> {
    use crate::types::CssValue;
    let (declarations, compiled) = if important {
        (&rule.important_declarations, &rule.compiled_important)
    } else {
        (&rule.declarations, &rule.compiled_decls)
    };
    let use_compiled = !declarations.contains_key("color-scheme") && !declarations.contains_key("all");
    declarations.iter().inspect(|_| {
        #[cfg(test)]
        rule_plan::COLOR_SCHEME_WORK.with(|work| {
            let mut counts = work.get(); counts[0] += 1; work.set(counts);
        });
    }).filter_map(|(name, value)| {
        (name == "color-scheme" || name == "all").then_some((name == "all", value.as_str()))
    }).chain(compiled.iter().inspect(|_| {
        #[cfg(test)]
        rule_plan::COLOR_SCHEME_WORK.with(|work| {
            let mut counts = work.get(); counts[0] += 1; work.set(counts);
        });
    }).filter_map(move |(id, value)| {
        if !use_compiled || !matches!(id, properties::PropertyId::ColorScheme | properties::PropertyId::All) { return None; }
        let value = match value {
            CssValue::Raw(value) => Some(value.as_str()),
            CssValue::Inherit => Some("inherit"),
            CssValue::Initial => Some("initial"),
            CssValue::Unset => Some("unset"),
            CssValue::Revert => Some("revert"),
            CssValue::RevertLayer => Some("revert-layer"),
            _ => None,
        }?;
        Some((*id == properties::PropertyId::All, value))
    }))
}

fn first_compiled_color_scheme(rule: &CssRule) -> Option<usize> {
    rule.compiled_decls.iter().position(|(id, _)| {
        #[cfg(test)]
        rule_plan::COLOR_SCHEME_WORK.with(|work| {
            let mut counts = work.get(); counts[1] += 1; work.set(counts);
        });
        *id == properties::PropertyId::ColorScheme
    })
}

fn apply_scanned_color_scheme(
    scheme: &mut String,
    all: bool,
    value: &str,
    vars: &crate::types::var_map::VarMap,
    inherited: &str,
    revert: &str,
    layer: &str,
) {
    let substituted = value_needs_substitution(value);
    if all && !substituted && super::rule::css_wide_keyword(value).is_none() { return; }
    if contains_var_function(value) || contains_env_function(value) {
        *scheme = inherited.into();
    }
    let resolved = resolve_var_references_for_color_scheme(value, vars, scheme);
    let value = super::rule::css_wide_keyword(&resolved).unwrap_or_else(|| resolved.trim());
    if all && super::rule::css_wide_keyword(value).is_none() {
        *scheme = inherited.into();
        return;
    }
    if value.is_empty() || contains_var_function(value) || matches!(value, "inherit" | "unset") {
        *scheme = inherited.into();
    } else if value == "initial" {
        *scheme = "normal".into();
    } else if value == "revert" {
        *scheme = revert.into();
    } else if value == "revert-layer" {
        *scheme = layer.into();
    } else {
        let mut probe = ComputedStyle::default();
        probe.text.color_scheme = scheme.clone();
        apply_property(&mut probe, "color-scheme", value);
        *scheme = std::mem::take(&mut probe.text.color_scheme);
    }
}

// Resolve only the scheme before any color grammar runs. In particular, an
// inline or important scheme must also govern lower-priority winning colors.
fn winning_color_scheme(
    base: &ComputedStyle,
    parent: Option<&ComputedStyle>,
    rules: &[CssRule],
    matched: &[(u32, usize, Option<u32>)],
    vars: &crate::types::var_map::VarMap,
    inline: Option<&(Declarations, Declarations)>,
) -> String {
    winning_color_scheme_prepared(base, parent, rules, matched, vars, inline, None)
}

fn winning_color_scheme_prepared(
    base: &ComputedStyle,
    parent: Option<&ComputedStyle>,
    rules: &[CssRule],
    matched: &[(u32, usize, Option<u32>)],
    vars: &crate::types::var_map::VarMap,
    inline: Option<&(Declarations, Declarations)>,
    prepared: Option<&rule_plan::PreparedRulePlan>,
) -> String {
    winning_color_scheme_with_hint(base, parent, rules, matched, vars, inline, prepared, None)
}

/// The winning `color-scheme`, with an HTML presentational `hint` (the page's
/// `<meta name=color-scheme>` on the document element) between the UA and
/// author origins; author `revert` rolls back past it, like any hint.
#[allow(clippy::too_many_arguments)]
fn winning_color_scheme_with_hint(
    base: &ComputedStyle,
    parent: Option<&ComputedStyle>,
    rules: &[CssRule],
    matched: &[(u32, usize, Option<u32>)],
    vars: &crate::types::var_map::VarMap,
    inline: Option<&(Declarations, Declarations)>,
    prepared: Option<&rule_plan::PreparedRulePlan>,
    hint: Option<&str>,
) -> String {
    let has_rule_sources = prepared.and_then(|plan| plan.has_color_scheme_sources(rules))
        .unwrap_or_else(|| matched.iter().any(|(_, ri, _)|
            rule_color_schemes(&rules[*ri], false).next().is_some()
                || rule_color_schemes(&rules[*ri], true).next().is_some()));
    if !has_rule_sources
        && !inline.is_some_and(|(n, i)| [n,i].iter().any(|declarations|
            declarations.contains_key("color-scheme") || declarations.contains_key("all")))
    {
        return hint.map_or_else(|| base.text.color_scheme.clone(), str::to_owned);
    }
    let inherited = parent.map_or("normal", |parent| parent.text.color_scheme.as_str());
    let mut scheme = base.text.color_scheme.clone();
    let mut ua_scheme = scheme.clone();
    let mut origin = false;
    let mut layer_key = None;
    let mut layer_scheme = scheme.clone();
    for &(sp, ri, _) in matched {
        let author = is_author_origin(sp);
        if author && !origin {
            ua_scheme = scheme.clone();
            if let Some(hint) = hint { scheme = hint.to_owned(); }
        }
        origin = author;
        let key = (author, rules[ri].layer_rank);
        if layer_key != Some(key) {
            layer_scheme = scheme.clone();
            layer_key = Some(key);
        }
        for (all, value) in rule_color_schemes(&rules[ri], false) {
            apply_scanned_color_scheme(&mut scheme, all, value, vars, inherited,
                if author { &ua_scheme } else { inherited }, &layer_scheme);
        }
    }
    if !origin {
        ua_scheme = scheme.clone();
        if let Some(hint) = hint { scheme = hint.to_owned(); }
    }
    if let Some((normal, _)) = inline {
        for (name, value) in normal.iter().filter(|(name, _)| name == "color-scheme" || name == "all") {
            apply_scanned_color_scheme(&mut scheme, name == "all", value, vars, inherited, &ua_scheme, &ua_scheme);
        }
    }
    let mut important: Vec<_> = matched.iter().copied()
        .filter(|(_, ri, _)| rule_color_schemes(&rules[*ri], true).next().is_some()).collect();
    important.sort_by(|&a, &b| important_cascade_cmp(rules, a, b));
    for author in [true, false] {
        layer_key = None;
        for &(sp, ri, _) in &important {
            if is_author_origin(sp) != author { continue; }
            let key = (author, rules[ri].layer_rank);
            if layer_key != Some(key) {
                layer_scheme = scheme.clone();
                layer_key = Some(key);
            }
            for (all, value) in rule_color_schemes(&rules[ri], true) {
                apply_scanned_color_scheme(&mut scheme, all, value, vars, inherited,
                    if author { &ua_scheme } else { inherited }, &layer_scheme);
            }
        }
        if author {
            let inline_layer = scheme.clone();
            if let Some((_, important)) = inline {
                for (name, value) in important.iter().filter(|(name, _)| name == "color-scheme" || name == "all") {
                    apply_scanned_color_scheme(&mut scheme, name == "all", value, vars, inherited, &ua_scheme, &inline_layer);
                }
            }
        }
    }
    scheme
}

/// Longhands a state-variant pass has written, by physical side, so a later
/// declaration of the same longhand (through any shorthand or logical name)
/// is re-applied over them.
struct WrittenProperties {
    bits: Vec<u64>,
    writing_mode: crate::types::WritingMode,
    direction: crate::types::Direction,
}

impl WrittenProperties {
    fn new(writing_mode: crate::types::WritingMode, direction: crate::types::Direction) -> Self {
        Self { bits: vec![0; (properties::PropertyId::Unknown as usize + 64) / 64], writing_mode, direction }
    }

    /// Properties whose value other declarations are computed against.
    /// `color` is not among them: its readers are marked written with it.
    fn read_by_others(id: properties::PropertyId) -> bool {
        let name = property_defs::get(id).name;
        name.starts_with("font") || matches!(name, "color-scheme" | "line-height" | "writing-mode"
            | "direction" | "text-orientation" | "zoom" | "math-depth" | "math-style" | "all")
    }

    /// Properties that may resolve `currentcolor` against `color` when
    /// applied, rather than when the style is finalized.
    fn color_readers() -> &'static [properties::PropertyId] {
        static READERS: std::sync::LazyLock<Vec<properties::PropertyId>> = std::sync::LazyLock::new(||
            properties::PROPERTY_IDS.iter().copied().filter(|&id| {
                let name = property_defs::get(id).name;
                name != "color" && (name.ends_with("color") || name.ends_with("shadow")
                    || matches!(name, "filter" | "backdrop-filter" | "fill" | "stroke"))
            }).collect());
        &READERS
    }

    fn physical(&self, id: properties::PropertyId) -> properties::PropertyId {
        properties::physical_longhand(id, self.writing_mode, self.direction)
    }

    fn bit(&self, id: properties::PropertyId) -> bool {
        self.bits[id as usize / 64] & (1 << (id as usize % 64)) != 0
    }

    fn mark(&mut self, id: properties::PropertyId) {
        if self.bit(id) { return; }
        for id in [id, self.physical(id)] { self.bits[id as usize / 64] |= 1 << (id as usize % 64); }
        for &longhand in property_defs::get(id).longhands { self.mark(longhand); }
        if id == properties::PropertyId::Color {
            for &reader in Self::color_readers() { self.mark(reader); }
        }
    }

    fn touches(&self, id: properties::PropertyId) -> bool {
        self.bit(id) || self.bit(self.physical(id))
            || property_defs::get(id).longhands.iter().any(|&longhand| self.touches(longhand))
    }
}

/// The properties a visited link's variant may change (selectors-4 §9.1
/// privacy: colours only; the set Chrome and Firefox paint from it).
pub(crate) const VISITED_SAFE_PROPERTIES: [&str; 15] = ["color", "background-color", "border-top-color",
    "border-right-color", "border-bottom-color", "border-left-color", "outline-color",
    "column-rule-color", "text-decoration-color", "text-emphasis-color", "caret-color", "fill",
    "stroke", "-webkit-text-fill-color", "-webkit-text-stroke-color"];

fn apply_state_matched_rules(
    state: &mut ComputedStyle,
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    stylesheet: &Stylesheet,
    local_vars: &crate::types::var_map::VarMap,
    parent_style: Option<&ComputedStyle>,
    revert_base: Option<&ComputedStyle>,
    parent_vars: &crate::types::var_map::VarMap,
    context: super::registered_properties::RegisteredValueContext,
    root_element: bool,
    inline_decls: Option<&(Declarations, Declarations)>,
    // Whether `local_vars` mentions a rollback keyword, if the caller knows.
    local_vars_mention_revert: Option<bool>,
    // Whether the state-only rules declare custom properties, if the caller
    // knows. `local_vars` already resolves every other declaration in `matched`
    // in the same context, so without state declarations it is the result.
    state_rules_declare_vars: Option<bool>,
    // The state-only rules within `matched`, when `state` is the element's
    // final style: it already holds every normal declaration that precedes
    // the first of them, so the normal pass starts there.
    state_rules: Option<&[(u32, usize, Option<u32>)]>,
    mut substitutions: Option<&mut SubstitutionCache>,
) {
    matched.sort_by(|&a, &b| normal_cascade_cmp(&stylesheet.rules, a, b));
    matched.dedup();
    let has_state_vars = state_rules_declare_vars.unwrap_or_else(|| matched
        .iter()
        .any(|(_, ri, _)| stylesheet.rules[*ri].has_custom_properties));
    let mut state_vars_owned = has_state_vars.then(|| local_vars.clone());
    if let Some(vars) = state_vars_owned.as_mut() {
        let defaults = super::registered_properties::initialize_registered_scope_with_context(
            parent_vars, &stylesheet.registered_properties, context,
        );
        let defaults = defaults.as_ref().unwrap_or(parent_vars);
        // State declarations overlay this element, but invalid registered winners
        // default against its parent, not against the pre-state local winner.
        let mut context_values = vec![("font-size".into(), format!("{}px",
            state.font.font_size.resolve_query_vp(context.font, context.font, context.root_font,
                context.width, context.height, context.query).max(0.0)))];
        context_values.extend(registered_context_values(matched, &stylesheet.rules, inline_decls));
        let mut declarations = Vec::new();
        for &(sp, ri, _) in matched.iter() {
            let rule = &stylesheet.rules[ri];
            for (prop, value) in &rule.declarations {
                if prop.starts_with("--") {
                    declarations.push(CustomDeclaration::rule(prop, value, rule, sp, false));
                }
            }
        }
        if let Some((normal, _)) = inline_decls {
            for (prop, value) in normal {
                if prop.starts_with("--") {
                    declarations.push(CustomDeclaration::inline(prop, value, false));
                }
            }
        }
        matched.sort_by(|&a, &b| important_cascade_cmp(&stylesheet.rules, a, b));
        for author_pass in [true, false] {
            for &(sp, ri, _) in matched.iter() {
                if is_author_origin(sp) != author_pass {
                    continue;
                }
                let rule = &stylesheet.rules[ri];
                for (prop, value) in &rule.important_declarations {
                    if prop.starts_with("--") {
                        declarations.push(CustomDeclaration::rule(prop, value, rule, sp, true));
                    }
                }
            }
            if author_pass && let Some((_, important)) = inline_decls {
                for (prop, value) in important {
                    if prop.starts_with("--") {
                        declarations.push(CustomDeclaration::inline(prop, value, true));
                    }
                }
            }
        }
        resolve_registered_custom_properties_from_scope(&declarations, parent_vars, defaults, local_vars,
            Some(&stylesheet.registered_properties), vars,
            super::registered_properties::RegisteredValueContext { color: state.text.color, ..context },
            &context_values, parent_style, root_element);
        matched.sort_by(|&a, &b| normal_cascade_cmp(&stylesheet.rules, a, b));
    }
    let local_vars = state_vars_owned.as_ref().unwrap_or(local_vars);
    let scheme = winning_color_scheme(state, parent_style, &stylesheet.rules, matched, local_vars, inline_decls);
    let _color_context = super::value_parse::enter_color_scheme(&scheme, true);
    let needs_layer_snapshot = matched
        .iter()
        .any(|(_, ri, _)| stylesheet.rules[*ri].has_revert_value)
        || (matched
            .iter()
            .any(|(_, ri, _)| stylesheet.rules[*ri].has_var_refs)
            && match (&state_vars_owned, local_vars_mention_revert) {
                (None, Some(known)) => known,
                _ => local_vars.values().any(|value| value_mentions_revert(value)),
            });
    // `revert-layer` reads the style at its layer's start, which only a full
    // pass rebuilds.
    #[cfg(test)]
    let state_rules = state_rules.filter(|_| !state_variants::FULL_PASS.load(std::sync::atomic::Ordering::Relaxed));
    let first_state_rule = state_rules.filter(|_| !needs_layer_snapshot).map_or(0, |state_rules|
        matched.iter().position(|entry| state_rules.contains(entry)).unwrap_or(matched.len()));
    let is_state_rule = |ri: usize| state_rules.is_some_and(|rules| rules.iter().any(|entry| entry.1 == ri));
    // `state` already holds every normal declaration, so after the state
    // rules a later normal declaration needs re-applying only where this pass
    // has written its property. That holds while no declaration here reads
    // what a state rule changed: not with state variables, rollback, or a
    // state rule that writes a property other values are computed against.
    let narrow = first_state_rule < matched.len() && !needs_layer_snapshot && !has_state_vars
        && state_rules.is_some_and(|rules| rules.iter().all(|&(_, ri, _)| stylesheet.rules[ri].compiled_decls
            .iter().all(|&(id, _)| !WrittenProperties::read_by_others(id))));
    #[cfg(test)]
    if !narrow && first_state_rule < matched.len() && let Some(rules) = state_rules {
        let read = rules.iter().flat_map(|&(_, ri, _)| stylesheet.rules[ri].compiled_decls.iter())
            .find(|&&(id, _)| WrittenProperties::read_by_others(id));
        state_variants::note_wide(&match (needs_layer_snapshot, has_state_vars, read) {
            (true, _, _) => "layer snapshot".to_string(),
            (_, true, _) => "state variables".to_string(),
            (_, _, Some(&(id, _))) => format!("writes {}", property_defs::get(id).name),
            _ => "other".to_string(),
        });
    }
    let mut written = narrow.then(|| {
        let (mode, direction) = state.logical_property_axes();
        WrittenProperties::new(mode, direction)
    });
    let mut current_layer: Option<(bool, u32)> = None;
    let mut layer_start_style = state.clone();
    for &(sp, ri, _) in &matched[first_state_rule..] {
        let rule = &stylesheet.rules[ri];
        let state_rule = is_state_rule(ri);
        if let Some(written) = &written && !state_rule
            && !rule.compiled_decls.iter().any(|&(id, _)| written.touches(id)) {
            continue;
        }
        #[cfg(test)]
        if state_rules.is_some() {
            use std::sync::atomic::Ordering::Relaxed;
            state_variants::APPLIED[0].fetch_add(1, Relaxed);
            if state_rule { state_variants::APPLIED[1].fetch_add(1, Relaxed); }
        }
        let layer_key = (is_author_origin(sp), rule.layer_rank);
        if current_layer != Some(layer_key) {
            current_layer = Some(layer_key);
            if needs_layer_snapshot {
                layer_start_style = state.clone();
            }
        }
        for &(id, ref val) in &rule.compiled_decls {
            if let Some(written) = written.as_mut() { written.mark(id); }
            apply_css_value_with_cascade_context_in(
                substitutions.as_deref_mut(),
                state,
                id,
                val,
                local_vars,
                parent_style,
                revert_base,
                &layer_start_style,
            );
        }
    }

    // Inline normal declarations outrank stylesheet normal declarations, but
    // remain below every important declaration, including state-only rules.
    let apply_inline = |state: &mut ComputedStyle, declarations: &Declarations| {
        let layer_start = state.clone();
        for (prop, value) in declarations {
            if prop.starts_with("--") || prop.starts_with("hover-") { continue; }
            let resolved = resolve_cascade_declaration(value, local_vars, state, parent_style, prop);
            apply_resolved_property_with_cascade_context(state, prop, properties::resolve(prop),
                &resolved, parent_style, revert_base, &layer_start);
        }
    };
    if let Some((normal, _)) = inline_decls { apply_inline(state, normal); }

    matched.sort_by(|&a, &b| important_cascade_cmp(&stylesheet.rules, a, b));
    for author_pass in [true, false] {
        let mut current_layer: Option<(bool, u32)> = None;
        for &(sp, ri, _) in matched.iter() {
            if is_author_origin(sp) != author_pass {
                continue;
            }
            let rule = &stylesheet.rules[ri];
            let layer_key = (is_author_origin(sp), rule.layer_rank);
            if current_layer != Some(layer_key) {
                current_layer = Some(layer_key);
                if needs_layer_snapshot {
                    layer_start_style = state.clone();
                }
            }
            for &(id, ref val) in &rule.compiled_important {
                apply_css_value_with_cascade_context(
                    state,
                    id,
                    val,
                    local_vars,
                    parent_style,
                    revert_base,
                    &layer_start_style,
                );
            }
        }
        if author_pass && let Some((_, important)) = inline_decls {
            apply_inline(state, important);
        }
    }
    if let Some(vars) = state_vars_owned {
        state.custom_props = std::sync::Arc::new(vars);
    }
    state.text.color_scheme = scheme;
}

fn projected_rule_targets_assigned_node(sel: &CssSelector) -> bool {
    fn part_has_slot_attr(part: &SelectorPart) -> bool {
        match part {
            SelectorPart::Attribute { name, .. } => name.eq_ignore_ascii_case("slot"),
            SelectorPart::Not(sel) => sel.parts.iter().any(part_has_slot_attr),
            SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list) | SelectorPart::NthFiltered { selectors: list, .. } => list
                .iter()
                .any(|sel| sel.parts.iter().any(part_has_slot_attr)),
            _ => false,
        }
    }

    sel.parts
        .iter()
        .any(|part| matches!(part, SelectorPart::Combinator(_)))
        && sel.parts.iter().any(part_has_slot_attr)
}

pub(crate) fn projected_ancestor_info(node: &WebCore) -> AncestorInfo {
    AncestorInfo { shadow_host: false, focus_host: false,
        tag: node.tag.clone(),
        namespaces: node.namespaces.clone(),
        attributes: std::sync::Arc::new(node.attributes.clone()),
        auto_direction: super::matching::auto_direction(node),
        child_index: 0,
        sibling_count: 1,
        type_child_index: 0,
        type_sibling_count: 1,
        node_id: node.node_id,
        siblings: Default::default(),
        prev_siblings: std::sync::Arc::new(Vec::new()),
    }
}

pub(crate) fn apply_host_projected_rules_to_projected(
    node: &mut crate::types::WebCore,
    host_node: Option<&AncestorInfo>,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    vw: f32,
    vh: f32,
    candidates_buf: &mut Vec<usize>,
) {
    let Some(host_node) = host_node else {
        return;
    };
    if !node.is_element() || !crate::types::is_projected_slot_subtree(node) {
        return;
    }

    let empty_hover = std::collections::HashSet::new();
    let empty_focus = std::collections::HashSet::new();
    apply_host_projected_rules_with_ancestors(
        node,
        std::slice::from_ref(host_node),
        stylesheet,
        parent_style,
        vw,
        vh,
        0,
        false,
        &empty_hover,
        &empty_focus,
        &empty_focus,
        "",
        candidates_buf,
        &INACTIVE_SELECTOR_STATE,
    );
}

#[allow(clippy::too_many_arguments)]
fn apply_host_projected_rules_with_ancestors(
    node: &mut crate::types::WebCore,
    ancestors: &[AncestorInfo],
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    document_url: &str,
    candidates_buf: &mut Vec<usize>,
    view_transition_state: &ViewTransitionSelectorState,
) {
    if ancestors.is_empty() || !node.is_element() || !crate::types::is_projected_slot_subtree(node)
    {
        return;
    }

    let id = node.attributes.get("id").map(|s| s.as_str());
    let class_attr = node
        .attributes
        .get("class")
        .map(|s| s.as_str())
        .unwrap_or("");
    stylesheet.candidate_rules(&node.tag, id, class_attr.split_ascii_whitespace(), candidates_buf);
    for (rule_idx, rule) in stylesheet.rules.iter().enumerate() {
        if rule
            .selectors
            .iter()
            .any(projected_rule_targets_assigned_node)
            && !candidates_buf.contains(&rule_idx)
        {
            candidates_buf.push(rule_idx);
        }
    }

    let ctx = MatchContext {
        focused_box,
        keyboard_focus,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain,
        focus_within_chain,
        active_chain,
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url,
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    let mut matched = Vec::new();
    for &rule_idx in candidates_buf.iter() {
        let rule = &stylesheet.rules[rule_idx];
        if rule.is_slotted || rule.pseudo_element != PseudoElement::None {
            continue;
        }
        if !stylesheet.media_matches(&rule.media_condition, vw, vh) {
            continue;
        }
        if !rule.container_condition.is_empty() {
            continue;
        }
        let Some(scope_proximity) = rule_matches_scope(rule, node, &ancestors, 0, 1, &ctx, view_transition_state) else {
            continue;
        };
        if rule.selectors.iter().any(|sel| {
            projected_rule_targets_assigned_node(sel)
                && super::matching::matches_selector_with_view_transition(&sel.parts, &node.tag,
                    &node.attributes, 0, 1, ancestors, &ctx, super::matching::SelectorTreeView::Raw,
                    view_transition_state)
        }) {
            matched.push((rule.specificity, rule_idx, scope_proximity));
        }
    }
    candidates_buf.clear();
    if matched.is_empty() {
        return;
    }

    matched.sort_by(|&a, &b| normal_cascade_cmp(&stylesheet.rules, a, b));
    let mut style = (*node.style).clone();
    let mut local_vars = stylesheet.variables.clone();
    local_vars.extend(
        style
            .custom_props
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    let has_vars = !local_vars.is_empty();
    let mut current_layer: Option<(bool, u32)> = None;
    let mut layer_start_style = style.clone();
    for &(sp, ri, _) in &matched {
        let rule = &stylesheet.rules[ri];
        let layer_key = (is_author_origin(sp), rule.layer_rank);
        if current_layer != Some(layer_key) {
            current_layer = Some(layer_key);
            layer_start_style = style.clone();
        }
        if has_vars && rule.has_var_refs {
            for (prop, val) in &rule.declarations {
                if prop.starts_with("--") {
                    continue;
                }
                let resolved =
                    resolve_cascade_declaration(val, &local_vars, &mut style, parent_style, prop);
                let id = properties::resolve(prop);
                apply_resolved_property_with_cascade_context(
                    &mut style,
                    prop,
                    id,
                    &resolved,
                    parent_style,
                    None,
                    &layer_start_style,
                );
            }
        } else {
            for &(id, ref val) in &rule.compiled_decls {
                apply_css_value_with_cascade_context(
                    &mut style,
                    id,
                    val,
                    &local_vars,
                    parent_style,
                    None,
                    &layer_start_style,
                );
            }
        }
    }

    let mut important = matched;
    important.sort_by(|&a, &b| important_cascade_cmp(&stylesheet.rules, a, b));
    for author_pass in [true, false] {
        let mut current_layer: Option<(bool, u32)> = None;
        let mut layer_start_style = style.clone();
        for &(sp, ri, _) in &important {
            if is_author_origin(sp) != author_pass {
                continue;
            }
            let rule = &stylesheet.rules[ri];
            let layer_key = (is_author_origin(sp), rule.layer_rank);
            if current_layer != Some(layer_key) {
                current_layer = Some(layer_key);
                layer_start_style = style.clone();
            }
            if has_vars && rule.has_var_refs {
                for (prop, val) in &rule.important_declarations {
                    if prop.starts_with("--") {
                        continue;
                    }
                    let resolved = resolve_cascade_declaration(
                        val,
                        &local_vars,
                        &mut style,
                        parent_style,
                        prop,
                    );
                    let id = properties::resolve(prop);
                    apply_resolved_property_with_cascade_context(
                        &mut style,
                        prop,
                        id,
                        &resolved,
                        parent_style,
                        None,
                        &layer_start_style,
                    );
                }
            } else {
                for &(id, ref val) in &rule.compiled_important {
                    apply_css_value_with_cascade_context(
                        &mut style,
                        id,
                        val,
                        &local_vars,
                        parent_style,
                        None,
                        &layer_start_style,
                    );
                }
            }
        }
    }

    let old_display = node.style.box_.display;
    let new_display = style.box_.display;
    node.style = std::sync::Arc::new(style);
    node.layout.layout_dirty = true;
    if old_display != new_display
        && matches!(old_display, Display::None) != matches!(new_display, Display::None)
    {
        mark_layout_subtree_dirty(node);
    }
}

pub(crate) fn apply_slotted_rules_to_projected(
    node: &mut crate::types::WebCore,
    slot_node: Option<&crate::types::WebCore>,
    slot_ancestors: &[AncestorInfo],
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    vw: f32,
    vh: f32,
    candidates_buf: &mut Vec<usize>,
) {
    apply_slotted_rules_to_projected_phase(node, slot_node, slot_ancestors, stylesheet, parent_style,
        vw, vh, candidates_buf, false);
}

/// `apply_slotted_rules_to_projected`; with `important_only`, only the
/// important declarations of matching element-level rules (the second pass
/// across re-projection levels, `types/slots.rs`: css-cascade-5 §6.1 context
/// order reverses for important declarations). Rules without important
/// declarations are not matched in that pass.
pub(crate) fn apply_slotted_rules_to_projected_phase(
    node: &mut crate::types::WebCore,
    slot_node: Option<&crate::types::WebCore>,
    slot_ancestors: &[AncestorInfo],
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    vw: f32,
    vh: f32,
    candidates_buf: &mut Vec<usize>,
    important_only: bool,
) {
    if !node.is_element() || !crate::types::is_projected_slot_subtree(node) {
        return;
    }
    // A re-projected copy counts its light siblings (`slots::light_position`).
    let position = crate::types::slots::light_position(node);
    apply_slotted_rules_phase(node, slot_node, slot_ancestors, stylesheet, parent_style, vw, vh,
        candidates_buf, important_only, None, &|_| false, position);
}

/// css-scoping-1 §3.2.2, §3.1: a slotted light child takes its slot's
/// `::slotted()` rules in its own cascade, before its children inherit from
/// it, so its descendants and getComputedStyle see them (WPT css-shadow
/// `css-scoping-shadow-slotted-rule`). `slotted` is the slot it is assigned
/// to (`details_slot::SlottedScope`). In css-cascade-5 §6.1 context order a
/// normal declaration of the element's own tree (`document_sheet`'s rules,
/// its `style` attribute) beats a normal `::slotted()` one, and an important
/// `::slotted()` declaration beats them. Re-projection through further
/// slots is applied at projection (`types/slots.rs`).
pub(crate) fn apply_slotted_rules_to_light(
    node: &mut crate::types::WebCore,
    slotted: &super::details_slot::SlottedFor<'_>,
    document_sheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    vw: f32,
    vh: f32,
    candidates_buf: &mut Vec<usize>,
    // Which `@container` rules of the slot's sheet hold for this element
    // (css-conditional-5 §2.2: its flat-tree ancestors, the slot included):
    // the container pass answers (`container.rs` `finish_candidate`); the
    // base cascade, without layout, applies none.
    container_ok: &dyn Fn(usize) -> bool,
) {
    if !node.is_element() {
        return;
    }
    let outer = super::ua_sheet::outer_declared_longhands(node, document_sheet, ancestors, child_index,
        sibling_count, vw, vh);
    // The element's own values keep its tree; the slot's rules name the
    // slot's (css-scoping-1 §3.5; WPT css-anchor-position `position-anchor-002`).
    super::tree_scope::settle(&mut node.style, document_sheet.tree_scope);
    // css-values-5 §9: `sibling-index()`/`sibling-count()` in a `::slotted()`
    // rule count the element's own DOM siblings, the light tree's (WPT
    // css-values `calc-sibling-function-in-shadow-dom`).
    apply_slotted_rules_phase(node, Some(slotted.slot), slotted.slot_ancestors, slotted.sheet, parent_style,
        vw, vh, candidates_buf, false, Some(&outer), container_ok, Some((child_index, sibling_count)));
    super::tree_scope::settle(&mut node.style, slotted.sheet.tree_scope);
}

#[allow(clippy::too_many_arguments)]
fn apply_slotted_rules_phase(
    node: &mut crate::types::WebCore,
    slot_node: Option<&crate::types::WebCore>,
    slot_ancestors: &[AncestorInfo],
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    vw: f32,
    vh: f32,
    candidates_buf: &mut Vec<usize>,
    important_only: bool,
    outer: Option<&std::collections::HashSet<super::properties::PropertyId>>,
    container_ok: &dyn Fn(usize) -> bool,
    // The element's 0-based index among its element siblings and their
    // count, for tree-counting functions; `None` reads 0.
    position: Option<(usize, usize)>,
) {
    let id = node.attributes.get("id").map(|s| s.as_str());
    let class_attr = node
        .attributes
        .get("class")
        .map(|s| s.as_str())
        .unwrap_or("");
    stylesheet.candidate_rules(&node.tag, id, class_attr.split_ascii_whitespace(), candidates_buf);

    let empty_hover = std::collections::HashSet::new();
    let empty_focus = std::collections::HashSet::new();
    let ctx = MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain: &empty_hover,
        focus_within_chain: &empty_focus,
        active_chain: &empty_focus,
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url: "",
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    let mut matched = Vec::new();
    for &rule_idx in candidates_buf.iter() {
        let rule = &stylesheet.rules[rule_idx];
        if !rule.is_slotted {
            continue;
        }
        if important_only && ((rule.important_declarations.is_empty() && rule.compiled_important.is_empty()) || rule.pseudo_element != PseudoElement::None) {
            continue;
        }
        if let Some(slot_selector) = &rule.slotted_slot_selector {
            let Some(slot_node) = slot_node else {
                continue;
            };
            let slot_ctx = MatchContext {
                focused_box: 0,
                keyboard_focus: false,
                type_child_index: 0,
                type_sibling_count: 1,
                html_box: Some(slot_node),
                namespaces: Some(&slot_node.namespaces),
                ancestor_nodes: &[],
                hover_chain: &empty_hover,
                focus_within_chain: &empty_focus,
                active_chain: &empty_focus,
                element_id: slot_node.node_id,
                scope_root_id: 0,
                anonymous_scope_anchor: None,
                target_id: 0,
                document_url: "",
                prev_siblings: &[],
                siblings: &[],
                next_siblings: &[],
                next_sibling_nodes: &[],
            };
            if !slot_selector.matches_with_ancestors_ctx(slot_node, 0, 1, slot_ancestors, &slot_ctx) {
                continue;
            }
        }
        if !stylesheet.media_matches(&rule.media_condition, vw, vh) {
            continue;
        }
        if !rule.container_condition.is_empty() && !container_ok(rule_idx) {
            continue;
        }
        if rule
            .selectors
            .iter()
            .any(|sel| sel.matches_with_ancestors_ctx(node, 0, 1, &[], &ctx))
        {
            matched.push((rule.specificity, rule_idx, None));
        }
    }
    candidates_buf.clear();
    if matched.is_empty() {
        return;
    }

    // css-scoping-1 §3.2.2: a tree-abiding pseudo-element may follow
    // `::slotted()`; `::placeholder` styles the slotted control's placeholder.
    let rules = &stylesheet.rules;
    let pseudo_rules: Vec<_> = matched.iter().copied()
        .filter(|&(_, ri, _)| rules[ri].pseudo_element != PseudoElement::None).collect();
    matched.retain(|&(_, ri, _)| rules[ri].pseudo_element == PseudoElement::None);
    // css-values-5 `attr()` in a `::slotted()` rule reads the slotted element.
    let _arbitrary_scope = super::arbitrary_substitution::enter_for_element_at(node, stylesheet, parent_style, vw, vh,
        position);
    let mut style = (*node.style).clone();
    if !matched.is_empty() {
        apply_slotted_matched_phase(&mut style, matched, stylesheet, parent_style, important_only, outer);
    }
    if !pseudo_rules.is_empty() {
        super::shadow_parts::apply_slotted_pseudo_elements(&mut style, pseudo_rules, stylesheet, &node.attributes);
    }
    // Flow-relative declarations (`inline-size: fit-content`) queue until
    // the writing mode is known; map them now, as the cascade does (WPT
    // css-anchor-position `pseudo-element-with-slotted-anchor`).
    crate::css::finalize_logical(&mut style);

    let old_display = node.style.box_.display;
    let new_display = style.box_.display;
    node.style = std::sync::Arc::new(style);
    // The element's own text inherits the restyled values (a slotted
    // `color: white`).
    let parent = node.style.clone();
    // A details' slotted text inherits from its `::details-content` (HTML
    // §15.3.8; WPT css-shadow slotted-details-content).
    let details_slot = super::details_slot::FlatTreeParents::of(node);
    // Text nodes only: generated `::before`/`::after` children are not
    // elements either, but carry their own pseudo styles.
    for (index, child) in node.children.iter_mut().enumerate().filter(|(_, child)| child.is_text_node()) {
        let parent = super::details_slot::FlatTreeParents::parent_style(details_slot.as_ref(), &parent, index, child);
        inherit_non_element_style(child, Some(parent));
    }
    node.layout.layout_dirty = true;
    if old_display != new_display
        && matches!(old_display, Display::None) != matches!(new_display, Display::None)
    {
        mark_layout_subtree_dirty(node);
    }
}

/// The text of a `<style>`, `<title>` or `<noframes>` that is not
/// rendered (`display: none`, as the UA sheet makes it) shares the
/// element's style instead of holding a ComputedStyle of its own: it is
/// never laid out or painted. A displayed one (`style { display: block }`)
/// keeps the ordinary text path.
fn share_never_rendered_text_style(root: &mut crate::types::WebCore) {
    if !matches!(root.tag.as_str(), "style" | "title" | "noframes") || root.style.box_.display != Display::None {
        return;
    }
    for child in root.children.iter_mut().filter(|child| child.tag == "#text") {
        child.style = root.style.clone();
    }
}

/// A text or comment node's style: its parent's inherited values, with a
/// text node `inline` and a comment keeping its display. Shared by the
/// cascade and the `::slotted()` restyle of projected nodes
/// (`apply_slotted_rules_to_projected_phase`), so the two cannot drift.
pub(crate) fn inherit_non_element_style(root: &mut crate::types::WebCore, parent_style: Option<&ComputedStyle>) {
    // The text of a never-rendered raw-text element already holds that
    // element's current style (`share_never_rendered_text_style`).
    if root.tag == "#text" && parent_style.is_some_and(|parent| std::ptr::eq(std::sync::Arc::as_ptr(&root.style), parent)) {
        return;
    }
    let saved_display = root.style.box_.display;
    if let Some(p) = parent_style {
        // A shared style (a worker snapshot shares every Arc with the live
        // document) would be copied whole only for inherit_from to
        // overwrite it; take the parent-derived values onto a fresh style.
        if std::sync::Arc::get_mut(&mut root.style).is_some() {
            std::sync::Arc::make_mut(&mut root.style).inherit_from(p);
        } else {
            let mut style = ComputedStyle::default();
            style.inherit_from(p);
            root.style = std::sync::Arc::new(style);
        }
    }
    let display = if root.tag == "#text" {
        Display::Inline
    } else {
        saved_display
    };
    if root.style.box_.display != display {
        std::sync::Arc::make_mut(&mut root.style).box_.display = display;
    }
}

/// Cascade matched `::slotted()` rules onto `style`: normal declarations,
/// then important ones.
pub(crate) fn apply_slotted_matched(
    style: &mut ComputedStyle,
    matched: Vec<(u32, usize, Option<u32>)>,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
) {
    apply_slotted_matched_phase(style, matched, stylesheet, parent_style, false, None);
}

/// `apply_slotted_matched`; `important_only` skips the normal declarations.
/// `outer`: the longhands the element's own (outer-tree) rules declare,
/// whose normal `::slotted()` declarations lose (css-cascade-5 §6.1 context
/// order, `ua_sheet::outer_declared_longhands`); important ones still win.
pub(crate) fn apply_slotted_matched_phase(
    style: &mut ComputedStyle,
    mut matched: Vec<(u32, usize, Option<u32>)>,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    important_only: bool,
    outer: Option<&std::collections::HashSet<super::properties::PropertyId>>,
) {
    let declared_outside = |id: super::properties::PropertyId| outer.is_some_and(|outer|
        super::ua_sheet::declared_in(outer, id));
    matched.sort_by(|&a, &b| normal_cascade_cmp(&stylesheet.rules, a, b));
    let mut style = style;
    let local_vars = style.custom_props.clone();
    let has_vars = !local_vars.is_empty();
    let mut current_layer: Option<(bool, u32)> = None;
    let mut layer_start_style = style.clone();
    for &(sp, ri, _) in matched.iter().filter(|_| !important_only) {
        let rule = &stylesheet.rules[ri];
        let layer_key = (is_author_origin(sp), rule.layer_rank);
        if current_layer != Some(layer_key) {
            current_layer = Some(layer_key);
            layer_start_style = style.clone();
        }
        if has_vars && rule.has_var_refs {
            for (prop, val) in &rule.declarations {
                if prop.starts_with("--") {
                    continue;
                }
                let id = properties::resolve(prop);
                if declared_outside(id) {
                    continue;
                }
                let resolved =
                    resolve_cascade_declaration(val, &local_vars, &mut style, parent_style, prop);
                apply_resolved_property_with_cascade_context(
                    &mut style,
                    prop,
                    id,
                    &resolved,
                    parent_style,
                    None,
                    &layer_start_style,
                );
            }
        } else {
            for &(id, ref val) in &rule.compiled_decls {
                if declared_outside(id) {
                    continue;
                }
                apply_css_value_with_cascade_context(
                    &mut style,
                    id,
                    val,
                    &local_vars,
                    parent_style,
                    None,
                    &layer_start_style,
                );
            }
        }
    }

    let mut important = matched;
    important.sort_by(|&a, &b| important_cascade_cmp(&stylesheet.rules, a, b));
    for author_pass in [true, false] {
        let mut current_layer: Option<(bool, u32)> = None;
        let mut layer_start_style = style.clone();
        for &(sp, ri, _) in &important {
            if is_author_origin(sp) != author_pass {
                continue;
            }
            let rule = &stylesheet.rules[ri];
            let layer_key = (is_author_origin(sp), rule.layer_rank);
            if current_layer != Some(layer_key) {
                current_layer = Some(layer_key);
                layer_start_style = style.clone();
            }
            if has_vars && rule.has_var_refs {
                for (prop, val) in &rule.important_declarations {
                    if prop.starts_with("--") {
                        continue;
                    }
                    let resolved = resolve_cascade_declaration(
                        val,
                        &local_vars,
                        &mut style,
                        parent_style,
                        prop,
                    );
                    let id = properties::resolve(prop);
                    apply_resolved_property_with_cascade_context(
                        &mut style,
                        prop,
                        id,
                        &resolved,
                        parent_style,
                        None,
                        &layer_start_style,
                    );
                }
            } else {
                for &(id, ref val) in &rule.compiled_important {
                    apply_css_value_with_cascade_context(
                        &mut style,
                        id,
                        val,
                        &local_vars,
                        parent_style,
                        None,
                        &layer_start_style,
                    );
                }
            }
        }
    }
}

/// Apply a stylesheet to all boxes in the tree (cascade + inheritance).
pub fn apply_cascade(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
) {
    apply_cascade_vp(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        0.0,
        0.0,
        0,
        false,
    );
}

/// Apply a stylesheet with viewport size and focused element for media queries and :focus selectors.
///
/// `keyboard_focus` controls whether `:focus-visible` matches: pass `true` only when
/// focus was moved by keyboard (Tab/Shift+Tab), `false` for mouse-click focus.
///
/// **Note**: call `stylesheet.rebuild_index()` before this if rules were added since last cascade.
pub fn apply_cascade_vp(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
) {
    let empty_hover = std::collections::HashSet::new();
    apply_cascade_vp_hover(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        &empty_hover,
    );
}

/// Cascade with hover chain: elements in hover_chain will match :hover pseudo-class.
///
/// When the stylesheet has more than 1000 rules, automatically uses a parallel
/// selector-matching pass (via Rayon) to speed up large pages.
pub fn apply_cascade_vp_hover(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
) {
    apply_cascade_vp_hover_target(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        0,
    );
}

pub fn apply_cascade_vp_hover_target(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    target_id: u32,
) {
    apply_cascade_vp_hover_target_url(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        target_id,
        "",
    );
}

pub fn apply_cascade_vp_hover_target_url(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
) {
    apply_cascade_vp_hover_target_url_with_active(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        target_id,
        document_url,
        0,
    );
}

pub fn apply_cascade_vp_hover_target_url_with_active(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    active_box: u32,
) {
    apply_cascade_with_document_state(root, stylesheet, parent_style, root_font_px,
        vw, vh, focused_box, keyboard_focus, hover_chain, target_id, document_url,
        active_box, &INACTIVE_SELECTOR_STATE);
}

pub(crate) fn apply_cascade_with_document_state(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    active_box: u32,
    view_transition_state: &ViewTransitionSelectorState,
) {
    let focus_within_chain = crate::css::build_hover_chain(root, focused_box);
    let active_chain = crate::css::build_hover_chain(root, active_box);
    // Compact serial ancestor/sibling records do not carry live control values
    // or descendant identity. Reuse the full-context matcher when those are
    // required, even for small sheets; the property application stays shared.
    let needs_live_context = target_id != 0
        || (stylesheet.has_sibling_sensitive_rules
            && (stylesheet.has_value_state_rules
                || !stylesheet.native_state_rules[NativeSelectorState::Checked.index()].is_empty()));
    // Use parallel cascade when the stylesheet is large enough to justify the overhead.
    if (stylesheet.rules.len() > 1000
        && std::env::var_os("WEBCORE_DISABLE_PARALLEL_CASCADE").is_none()
        || stylesheet.has_ancestor_has_rules || needs_live_context)
        && !tree_has_duplicate_node_ids(root)
    {
        super::cascade_parallel::apply_cascade_parallel_with_document_state(
            root,
            stylesheet,
            parent_style,
            root_font_px,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            hover_chain,
            &focus_within_chain,
            &active_chain,
            target_id,
            document_url,
            view_transition_state,
        );
        return;
    }
    let apply_profile = crate::profile::span(crate::profile::Phase::CascadeApply);
    let serial_profile = crate::profile::span(crate::profile::Phase::CascadeApplySerial);
    // A single Vec is reused for the entire tree traversal (push/pop per node)
    // instead of cloning the ancestor list at every level — O(depth) allocations
    // instead of O(nodes × depth).
    let mut ancestors: Vec<AncestorInfo> = Vec::new();
    let mut candidates_buf: Vec<usize> = Vec::new();
    let mut counters = CounterState::default();
    let mut share_cache = ShareCache::new();
    share_cache.view_transition_state = view_transition_state.clone();
    apply_cascade_inner(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        &mut ancestors,
        0,
        1,
        0,
        1,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        target_id,
        document_url,
        &stylesheet.variables,
        &mut candidates_buf,
        &mut counters,
        hover_chain,
        &focus_within_chain,
        &active_chain,
        &[],
        &Default::default(),
        &[],
        &[],
        &mut share_cache,
        None, None,
    );
    drop(serial_profile);
    drop(apply_profile);
    resolve_document_generated_content(root, stylesheet);
}

/// Build a ComputedStyle for a ::before/::after pseudo-element.
/// Inherits inherited properties from `base` (the originating element's style),
/// resets non-inherited properties to CSS initial values, then applies matched declarations.
/// The generated text of a `content` declaration, or `None` when it names no
/// pseudo-element at all. `content: ""` returns `Some("")`.
fn pseudo_content_value(value: &str) -> Option<String> {
    let keyword = super::syntax::keyword_token(value);
    if ["none", "normal", "initial", "unset"]
        .iter()
        .any(|name| keyword.as_deref().is_some_and(|value| value.eq_ignore_ascii_case(name)))
    {
        return None;
    }
    Some(value.to_string())
}

const MAX_ANONYMOUS_COUNTER_CACHE_ENTRIES: usize = 128;
const MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct CounterStyleResolver {
    anonymous: HashMap<String, Option<std::sync::Arc<CounterStyleRule>>>,
    source_bytes: usize,
    #[cfg(test)]
    parses: usize,
}

impl CounterStyleResolver {
    fn anonymous_rule(&mut self, source: &str) -> Option<std::sync::Arc<CounterStyleRule>> {
        if let Some(rule) = self.anonymous.get(source) { return rule.clone(); }
        #[cfg(test)]
        { self.parses += 1; }
        let rule = super::value_parse::parse_symbols_counter_style(source).map(std::sync::Arc::new);
        // Oversized authored values still format, but cannot grow retained cache memory.
        if source.len() <= MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES {
            if self.anonymous.len() >= MAX_ANONYMOUS_COUNTER_CACHE_ENTRIES
                || self.source_bytes + source.len() > MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES
            {
                self.anonymous.clear();
                self.source_bytes = 0;
            }
            self.source_bytes += source.len();
            self.anonymous.insert(source.to_string(), rule.clone());
        }
        rule
    }
}

#[cfg(test)]
fn resolve_list_style_marker(
    stylesheet: &Stylesheet,
    style: &ComputedStyle,
    value: i32,
    resolver: &mut CounterStyleResolver,
) -> Option<String> {
    resolve_list_style_marker_parts(stylesheet, style, value, resolver).map(|parts| parts.text_content())
}

fn resolve_list_style_marker_parts(
    stylesheet: &Stylesheet,
    style: &ComputedStyle,
    value: i32,
    resolver: &mut CounterStyleResolver,
) -> Option<CounterRepresentation> {
    if style.marker_style.as_ref().is_some_and(|marker| {
        !matches!(marker.rare().content.trim(), "" | "normal" | "initial" | "unset")
    }) {
        return None;
    }
    if style.text.list_style_type == ListStyleType::String {
        Some(CounterRepresentation::text(&style.text.custom_list_style_type))
    } else {
        let name = if !style.text.custom_list_style_type.is_empty() {
            style.text.custom_list_style_type.as_str()
        } else {
            if matches!(style.text.list_style_type, ListStyleType::None | ListStyleType::Decimal
                | ListStyleType::Disc | ListStyleType::Circle | ListStyleType::Square
                | ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed) {
                return None;
            }
            style.text.list_style_type.css_keyword()?
        };
        let custom = !style.text.custom_list_style_type.is_empty();
        let scope = usize::from(style.text.counter_style_scope);
        with_disclosure_context(style, || resolve_counter_style_marker_parts(stylesheet, name, value, resolver, scope))
            // css-counter-styles-3 §3: a name that defines no counter style
            // (unknown, or a rule invalid for its system) is `decimal` (WPT
            // `counter-style-at-rule/system-*-invalid`).
            .or_else(|| custom.then(|| CounterRepresentation::text(format!("{value}. "))))
    }
}

#[cfg(test)]
fn resolve_custom_counter_style_marker(
    stylesheet: &Stylesheet,
    name: &str,
    index: i32,
) -> Option<String> {
    resolve_counter_style_marker_with_resolver(stylesheet, name, index, &mut CounterStyleResolver::default())
}

#[cfg(test)]
fn resolve_counter_style_marker_with_resolver(
    stylesheet: &Stylesheet,
    name: &str,
    index: i32,
    resolver: &mut CounterStyleResolver,
) -> Option<String> {
    resolve_counter_style_marker_parts(stylesheet, name, index, resolver, 0)
        .map(|parts| parts.text_content())
}

/// `scope` is the tree scope the name was declared in: 0 for `stylesheet`'s
/// own tree, `k` for the `k`th enclosing scope (css-scoping-1 §3.5).
fn resolve_counter_style_marker_parts(
    stylesheet: &Stylesheet,
    name: &str,
    index: i32,
    resolver: &mut CounterStyleResolver,
    scope: usize,
) -> Option<CounterRepresentation> {
    if let Some(rule) = resolver.anonymous_rule(name) {
        let mut body = resolve_counter_style_body(stylesheet, &rule, &[&rule], index, &mut Vec::new(), scope)?;
        body.0.push(CounterSymbol::text(" "));
        return Some(body);
    }
    resolve_custom_counter_style_marker_inner(stylesheet, name, index, &mut Vec::new(), scope)
}

#[cfg(test)]
fn resolve_styled_counters_in_content(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
) -> String {
    resolve_styled_counters_with_resolver(content, counters, stylesheet, &mut CounterStyleResolver::default())
}

#[cfg(test)]
fn resolve_styled_counters_with_resolver(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
    resolver: &mut CounterStyleResolver,
) -> String {
    resolved_parts_text(&resolve_styled_counter_parts(content, counters, stylesheet, resolver))
}

fn resolved_parts_text(parts: &[crate::types::GeneratedContentPart]) -> String {
    parts.iter().filter_map(|part| match part {
        crate::types::GeneratedContentPart::Text(text) => Some(text.as_str()),
        _ => None,
    }).collect()
}

fn retained_counter_image_parts(parts: Vec<crate::types::GeneratedContentPart>) -> Vec<crate::types::GeneratedContentPart> {
    if parts.iter().any(|part| matches!(part, crate::types::GeneratedContentPart::CounterImage(_))) {
        parts
    } else { Vec::new() }
}

fn publish_counter_marker(style: &mut std::sync::Arc<ComputedStyle>, parts: Option<CounterRepresentation>) -> bool {
    let (text, parts) = match parts {
        Some(parts) => (Some(parts.text_content()), if parts.has_images() { parts.content_parts() } else { Vec::new() }),
        None => (None, Vec::new()),
    };
    if text.as_ref().is_none_or(|text| *text == style.marker_content)
        && parts == style.rare().resolved_counter_parts { return false; }
    let style = std::sync::Arc::make_mut(style);
    if let Some(text) = text { style.marker_content = text; }
    style.rare_mut().resolved_counter_parts = parts;
    true
}

fn resolve_styled_counter_parts(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
    resolver: &mut CounterStyleResolver,
) -> Vec<crate::types::GeneratedContentPart> {
    super::apply::resolve_counters_in_content_parts_with(content, counters, |value, style| {
        if let Some(rule) = resolver.anonymous_rule(style) {
            return resolve_counter_style_body(stylesheet, &rule, &[&rule], value, &mut Vec::new(), 0)
                .unwrap_or_else(|| CounterRepresentation::text(value.to_string())).content_parts();
        }
        super::syntax::keyword_token(style)
            .and_then(|name| resolve_custom_counter_style_representation_inner(
                stylesheet, &name, value, &mut Vec::new(), 0,
            ))
            .unwrap_or_else(|| CounterRepresentation::text(format_counter_value(value, style))).content_parts()
    })
}

/// Resolves the `counter()`/`counters()` placeholders of generated text
/// against `counters` with the document's `@counter-style` rules, for
/// generated content outside the element cascade (page-margin boxes,
/// css-page-3 §4.1).
pub(crate) fn resolve_counters_with_counter_styles(
    content: &str,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
) -> Vec<crate::types::GeneratedContentPart> {
    resolve_styled_counter_parts(content, counters, stylesheet, &mut CounterStyleResolver::default())
}

/// The rule `name` resolves to in `stylesheet`'s own tree scope.
fn find_counter_style<'a>(
    stylesheet: &'a Stylesheet,
    name: &str,
) -> Option<&'a crate::css::CounterStyleRule> {
    find_counter_style_from(stylesheet, name, 0).map(|(rule, _)| rule)
}

/// The rule `name` resolves to from tree scope `from` outward (css-scoping-1
/// §3.5): scope 0 is `stylesheet`'s own tree, scope `k` its `k`th enclosing
/// scope (`Stylesheet::enclosing_counter_styles`), then the predefined
/// styles. Returns the rule with the scope it was found in, so its own
/// `fallback`/`extends` names resolve from there.
fn find_counter_style_from<'a>(
    stylesheet: &'a Stylesheet,
    name: &str,
    from: usize,
) -> Option<(&'a crate::css::CounterStyleRule, usize)> {
    if name.is_empty() { return None; }
    let catalogue = predefined_counter_styles();
    let predefined = catalogue.get(name).or_else(|| {
        name.bytes().any(|byte| byte.is_ascii_uppercase())
            .then(|| name.to_ascii_lowercase()).and_then(|name| catalogue.get(&name))
    });
    let non_overridable = predefined.is_some_and(|rule| matches!(rule.name.as_str(),
        "decimal" | "disc" | "circle" | "square" | "disclosure-open" | "disclosure-closed"));
    if non_overridable { return predefined.map(|rule| (rule, from)); }
    let named = |rule: &crate::css::CounterStyleRule|
        rule.name == name || (predefined.is_some() && rule.name.eq_ignore_ascii_case(name));
    if from == 0 {
        let (vw, vh) = stylesheet.counter_style_viewport;
        let own = stylesheet
            .counter_styles
            .iter()
            .enumerate()
            .filter(|(_, rule)| named(rule) && stylesheet.media_matches(&rule.media_condition, vw, vh))
            .max_by_key(|(source_order, rule)| {
                (
                    rule.author_origin,
                    stylesheet.layer_rank(&rule.layer),
                    *source_order,
                )
            })
            .map(|(_, rule)| rule);
        if let Some(rule) = own { return Some((rule, 0)); }
    }
    for (index, scope) in stylesheet.enclosing_counter_styles.iter().enumerate().skip(from.saturating_sub(1)) {
        // Each scope is stored in cascade order, so the last match wins.
        if let Some(rule) = scope.iter().rev().find(|rule| named(rule)) { return Some((rule, index + 1)); }
    }
    predefined.map(|rule| (rule, from))
}

/// The counter-style scopes a shadow tree sees beyond its own sheet: `outer`'s
/// rules that match its media, in cascade order, then `outer`'s own enclosing
/// scopes. `outer`'s scope is kept even when empty so that scope depths stay
/// the distance in tree scopes (`TextGroup::counter_style_scope`).
fn enclosing_counter_style_scopes(outer: &Stylesheet) -> Vec<std::sync::Arc<Vec<crate::css::CounterStyleRule>>> {
    if outer.counter_styles.is_empty() && outer.enclosing_counter_styles.is_empty() { return Vec::new(); }
    let (vw, vh) = outer.counter_style_viewport;
    let mut own: Vec<((bool, u32, usize), &crate::css::CounterStyleRule)> = outer.counter_styles.iter().enumerate()
        .filter(|(_, rule)| outer.media_matches(&rule.media_condition, vw, vh))
        .map(|(order, rule)| ((rule.author_origin, outer.layer_rank(&rule.layer), order), rule))
        .collect();
    own.sort_by_key(|(key, _)| *key);
    let mut scopes = Vec::with_capacity(outer.enclosing_counter_styles.len() + 1);
    scopes.push(std::sync::Arc::new(own.into_iter().map(|(_, rule)| rule.clone()).collect()));
    scopes.extend(outer.enclosing_counter_styles.iter().cloned());
    scopes
}

// CSS Counter Styles 3 permits fallback for representations longer than 60 codepoints.
const MAX_COUNTER_REPRESENTATION_CODEPOINTS: usize = 60;

#[path = "predefined_counter_algorithms.rs"]
mod predefined_counter_algorithms;

fn resolve_custom_counter_style_marker_inner(
    stylesheet: &Stylesheet,
    name: &str,
    index: i32,
    resolving: &mut Vec<(String, usize)>,
    scope: usize,
) -> Option<CounterRepresentation> {
    let (rule, scope) = find_counter_style_from(stylesheet, name, scope)?;
    let lineage = counter_style_lineage(stylesheet, rule, scope);
    let lineage = lineage.as_slice();
    let prefix = counter_style_descriptor(&lineage, |rule| rule.prefix.as_ref())
        .map(|value| (**value).clone()).unwrap_or_else(|| CounterSymbol::text(""));
    let suffix = counter_style_descriptor(&lineage, |rule| rule.suffix.as_ref())
        .map(|value| (**value).clone()).unwrap_or_else(|| CounterSymbol::text(". "));
    let mut parts = vec![prefix];
    parts.extend(resolve_counter_style_body(stylesheet, rule, &lineage, index, resolving, scope)?.0);
    parts.push(suffix);
    Some(CounterRepresentation(parts))
}

fn resolve_custom_counter_style_representation_inner(
    stylesheet: &Stylesheet,
    name: &str,
    index: i32,
    resolving: &mut Vec<(String, usize)>,
    scope: usize,
) -> Option<CounterRepresentation> {
    let (rule, scope) = find_counter_style_from(stylesheet, name, scope)?;
    let lineage = counter_style_lineage(stylesheet, rule, scope);
    let lineage = lineage.as_slice();
    resolve_counter_style_body(stylesheet, rule, &lineage, index, resolving, scope)
}

thread_local! {
    /// The writing mode and direction of the element whose counter is being
    /// formatted, for the directional `disclosure-open`/`disclosure-closed`
    /// symbols (css-counter-styles-3 §6.1: they "must respond to the writing
    /// mode of the element").
    static DISCLOSURE_CONTEXT: std::cell::Cell<(crate::types::WritingMode, crate::types::Direction)> =
        std::cell::Cell::new((crate::types::WritingMode::HorizontalTB, crate::types::Direction::LTR));
}

/// Run `format` with `style`'s writing mode and direction as the disclosure
/// symbol context.
fn with_disclosure_context<R>(style: &ComputedStyle, format: impl FnOnce() -> R) -> R {
    let previous = DISCLOSURE_CONTEXT.with(|context| context.replace((style.text.writing_mode, style.text.direction)));
    let result = format();
    DISCLOSURE_CONTEXT.with(|context| context.set(previous));
    result
}

/// The disclosure triangle for a writing mode and direction, as Chrome 155
/// and WPT `disclosure-styles` draw them: closed points along the inline
/// direction (▸ ◂ in horizontal text, ▾ ▴ in vertical), open points toward
/// the block end (▾ horizontally, ▸ in `vertical-lr`, ◂ in `vertical-rl`).
pub(crate) fn disclosure_symbol(open: bool, writing_mode: crate::types::WritingMode,
    direction: crate::types::Direction) -> &'static str {
    use crate::types::WritingMode as W;
    let ltr = direction != crate::types::Direction::RTL;
    match (open, writing_mode) {
        (true, W::HorizontalTB) => "\u{25be}",
        (true, W::VerticalLR | W::SidewaysLR) => "\u{25b8}",
        (true, W::VerticalRL | W::SidewaysRL) => "\u{25c2}",
        (false, W::HorizontalTB) => if ltr { "\u{25b8}" } else { "\u{25c2}" },
        (false, _) => if ltr { "\u{25be}" } else { "\u{25b4}" },
    }
}

/// `scope` is the tree scope `rule` was found in; `resolving` holds the
/// (name, scope) pairs on the resolution stack, so a shadow tree's `foo`
/// falling back to its host tree's `foo` is not a cycle.
fn resolve_counter_style_body(
    stylesheet: &Stylesheet,
    rule: &crate::css::CounterStyleRule,
    lineage: &[&crate::css::CounterStyleRule],
    index: i32,
    resolving: &mut Vec<(String, usize)>,
    scope: usize,
) -> Option<CounterRepresentation> {
    if resolving.iter().any(|(seen, seen_scope)| seen == &rule.name && *seen_scope == scope) {
        return None;
    }
    if std::ptr::eq(rule, decimal_counter_style()) {
        return Some(CounterRepresentation::text(index.to_string()));
    }
    resolving.push((rule.name.clone(), scope));
    let system_rule = lineage.last().copied().unwrap_or(rule);
    let predefined_algorithm = system_rule.predefined_algorithm;
    let system = system_rule.declarations.get("system")
        .map(|value| value.trim().to_ascii_lowercase()).unwrap_or_else(|| "symbolic".into());
    // The predefined disclosure styles take a triangle for the element's
    // writing mode and direction instead of fixed symbols.
    let oriented = (matches!(system_rule.name.as_str(), "disclosure-open" | "disclosure-closed")
        && predefined_counter_styles().get(system_rule.name.as_str())
            .is_some_and(|predefined| std::ptr::eq(system_rule, predefined)))
        .then(|| {
            let (writing_mode, direction) = DISCLOSURE_CONTEXT.with(|context| context.get());
            [std::sync::Arc::new(CounterSymbol::text(
                disclosure_symbol(system_rule.name == "disclosure-open", writing_mode, direction)))]
        });
    let symbols: &[std::sync::Arc<CounterSymbol>] = if system.starts_with("additive") {
        // §3.1.7: an additive rule without additive symbols defines no
        // counter style (WPT `system-additive-invalid`).
        if predefined_algorithm.is_none()
            && counter_style_descriptor(lineage, |rule| rule.additive_symbols.as_ref())
                .is_none_or(|symbols| symbols.is_empty())
        {
            resolving.pop();
            return None;
        }
        &[]
    } else {
        let symbols: Option<&[std::sync::Arc<CounterSymbol>]> = if let Some(oriented) = &oriented {
            Some(&oriented[..])
        } else if predefined_algorithm.is_some() {
            system_rule.symbols.as_ref().map(|symbols| &symbols[..])
        } else {
            counter_style_descriptor(lineage, |rule| rule.symbols.as_ref()).map(|symbols| &symbols[..])
        };
        let Some(symbols) = symbols else {
            resolving.pop();
            return None;
        };
        // §3.1.3/§3.1.4: alphabetic and numeric need two symbols, or the
        // rule defines no counter style.
        if symbols.is_empty() || (symbols.len() < 2
            && (system.starts_with("alphabetic") || system.starts_with("numeric")))
        {
            resolving.pop();
            return None;
        }
        symbols
    };
    let uses_negative_sign = index < 0
        && (predefined_algorithm.is_some()
            || system.starts_with("symbolic")
            || system.starts_with("alphabetic")
            || system.starts_with("numeric")
            || system.starts_with("additive"));
    let algorithm_value = if uses_negative_sign {
        i64::from(index).abs()
    } else {
        i64::from(index)
    };
    let mut range = counter_style_descriptor(lineage, |rule| rule.range.as_ref());
    if predefined_algorithm.is_some() && matches!(range, None | Some(CounterStyleRange::Auto)) {
        // An extends rule's auto range uses the complex predefined style's bounds.
        range = system_rule.range.as_ref();
    }
    let representation = if !counter_style_range_contains(
        range,
        &system,
        index,
    ) {
        None
    } else if let Some(algorithm) = predefined_algorithm {
        predefined_counter_algorithms::format(algorithm, algorithm_value, symbols)
    } else if system.starts_with("cyclic") {
        let idx = (i64::from(index) - 1).rem_euclid(symbols.len() as i64) as usize;
        bounded_counter_symbols(&[symbols[idx].as_ref()])
    } else if system.starts_with("fixed") {
        let first = fixed_counter_first_value(&system);
        let offset = i64::from(index) - i64::from(first);
        if offset < 0 || offset as usize >= symbols.len() {
            None
        } else {
            bounded_counter_symbols(&[symbols[offset as usize].as_ref()])
        }
    } else if system.starts_with("numeric") && symbols.len() >= 2 {
        numeric_counter_symbols(algorithm_value, symbols)
    } else if system.starts_with("alphabetic") && symbols.len() >= 2 {
        alphabetic_counter_symbols(algorithm_value, symbols)
    } else if system.starts_with("additive") {
        counter_style_additive_body(
            counter_style_descriptor(lineage, |rule| rule.additive_symbols.as_ref())
                .map(|symbols| symbols.as_ref()),
            algorithm_value,
        )
    } else {
        usize::try_from(algorithm_value).ok().filter(|value| *value > 0).and_then(|value| {
            let symbol = &symbols[(value - 1) % symbols.len()];
            let repeats = 1 + (value - 1) / symbols.len();
            repeat_counter_symbol(symbol, repeats)
        })
    };
    let representation = representation.and_then(|mut body| {
        let negative = uses_negative_sign.then(|| {
            let descriptor = counter_style_descriptor(lineage, |rule| rule.negative.as_ref());
            (descriptor.map(|negative| (*negative.before).clone()).unwrap_or_else(|| CounterSymbol::text("-")),
                descriptor.map(|negative| (*negative.after).clone()).unwrap_or_else(|| CounterSymbol::text("")))
        });
        match counter_style_padded_body(
            counter_style_descriptor(lineage, |rule| rule.pad.as_ref()),
            &body,
            negative.as_ref().map(|(before, after)| (before, after)),
        ) {
            Ok(Some(padded)) => body = padded,
            Ok(None) => {}
            Err(()) => return None,
        }
        if let Some((before, after)) = negative {
            let mut wrapped = vec![before];
            wrapped.extend(body.0);
            wrapped.push(after);
            body = bounded_counter_representation(wrapped)?;
        }
        Some(body)
    });
    let Some(body) = representation else {
        let fallback = counter_style_fallback_body(stylesheet, lineage, index, resolving, scope)
            .unwrap_or_else(|| CounterRepresentation::text(crate::css::format_counter_value(index, "decimal")));
        resolving.pop();
        return Some(fallback);
    };
    resolving.pop();
    Some(body)
}

fn counter_style_descriptor<'a, T>(
    lineage: &[&'a crate::css::CounterStyleRule],
    descriptor: impl Fn(&'a crate::css::CounterStyleRule) -> Option<&'a T> + Copy,
) -> Option<&'a T> {
    lineage.iter().find_map(|rule| descriptor(rule))
}

enum CounterStyleLineage<'a> {
    Single(&'a crate::css::CounterStyleRule),
    Extended(Vec<&'a crate::css::CounterStyleRule>),
}

impl<'a> CounterStyleLineage<'a> {
    fn as_slice(&self) -> &[&'a crate::css::CounterStyleRule] {
        match self {
            Self::Single(rule) => std::slice::from_ref(rule),
            Self::Extended(rules) => rules,
        }
    }
}

/// `scope` is the tree scope `rule` was found in; each `extends` name
/// resolves from the scope of the rule naming it.
fn counter_style_lineage<'a>(
    stylesheet: &'a Stylesheet, mut rule: &'a crate::css::CounterStyleRule, mut scope: usize,
) -> CounterStyleLineage<'a> {
    if rule.declarations.get("system")
        .and_then(|system| counter_style_extends_name(system.trim())).is_none() {
        return CounterStyleLineage::Single(rule);
    }
    let mut lineage: Vec<&crate::css::CounterStyleRule> = Vec::new();
    loop {
        if let Some(position) = lineage.iter().position(|seen| std::ptr::eq(*seen, rule)) {
            // Each cycle member extends decimal, not the next member's descriptors.
            lineage.truncate(position + 1);
            lineage.push(decimal_counter_style());
            break;
        }
        lineage.push(rule);
        let Some(base) = rule.declarations.get("system")
            .and_then(|system| counter_style_extends_name(system.trim())) else { break };
        let Some((next, next_scope)) = find_counter_style_from(stylesheet, base, scope) else {
            lineage.push(decimal_counter_style());
            break;
        };
        rule = next;
        scope = next_scope;
    }
    CounterStyleLineage::Extended(lineage)
}

fn decimal_counter_style() -> &'static crate::css::CounterStyleRule {
    &predefined_counter_styles()["decimal"]
}

pub(super) fn predefined_counter_styles() -> &'static HashMap<String, crate::css::CounterStyleRule> {
    static RULES: std::sync::OnceLock<HashMap<String, crate::css::CounterStyleRule>> = std::sync::OnceLock::new();
    RULES.get_or_init(|| {
        let mut stylesheet = Stylesheet::default();
        stylesheet.parse_and_add(include_str!("predefined_counter_styles.css"));
        stylesheet.counter_styles.into_iter().map(|mut rule| {
            rule.predefined_algorithm = match rule.name.as_str() {
                "simp-chinese-informal" | "trad-chinese-informal" =>
                    Some(PredefinedCounterAlgorithm::ChineseInformal),
                "simp-chinese-formal" | "trad-chinese-formal" =>
                    Some(PredefinedCounterAlgorithm::ChineseFormal),
                "japanese-informal" => Some(PredefinedCounterAlgorithm::JapaneseInformal),
                "japanese-formal" => Some(PredefinedCounterAlgorithm::JapaneseFormal),
                "korean-hanja-informal" => Some(PredefinedCounterAlgorithm::KoreanInformal),
                "korean-hangul-formal" | "korean-hanja-formal" =>
                    Some(PredefinedCounterAlgorithm::KoreanFormal),
                "ethiopic-numeric" => Some(PredefinedCounterAlgorithm::EthiopicNumeric),
                _ => None,
            };
            (rule.name.clone(), rule)
        }).collect()
    })
}

fn counter_style_extends_name(system: &str) -> Option<&str> {
    let mut parts = super::syntax::split_component_values(system).into_iter();
    if !parts.next()?.eq_ignore_ascii_case("extends") {
        return None;
    }
    parts.next().filter(|name| !name.is_empty())
}

fn counter_style_additive_body(additive: Option<&[(i64, std::sync::Arc<CounterSymbol>)]>, index: i64) -> Option<CounterRepresentation> {
    if index < 0 {
        return None;
    }
    let additive = additive?;
    if index == 0 {
        return additive.iter().find(|(weight, _)| *weight == 0)
            .and_then(|(_, symbol)| bounded_counter_symbols(&[symbol.as_ref()]));
    }
    let mut remaining = index;
    let mut out = Vec::new();
    let mut codepoints = 0usize;
    for (weight, symbol) in additive {
        if *weight == 0 {
            continue;
        }
        let repeats = usize::try_from(remaining / weight).ok()?;
        if repeats == 0 { continue; }
        codepoints = codepoints.saturating_add(counter_symbol_length(symbol)?.saturating_mul(repeats));
        if codepoints > MAX_COUNTER_REPRESENTATION_CODEPOINTS {
            return None;
        }
        out.extend(repeat_counter_symbol(symbol, repeats)?.0);
        remaining %= weight;
    }
    (remaining == 0).then_some(CounterRepresentation(out))
}

fn fixed_counter_first_value(system: &str) -> i32 {
    super::syntax::split_component_values(system)
        .into_iter()
        .nth(1)
        .and_then(|part| super::calc::parse_descriptor_integer(&part))
        .unwrap_or(1)
}

/// The `fallback` name resolves from `scope`, the tree scope of the lineage's
/// own rule (a fallback declared on an extended rule from an enclosing scope
/// is resolved from the extending rule's scope, a simplification).
fn counter_style_fallback_body(
    stylesheet: &Stylesheet,
    lineage: &[&crate::css::CounterStyleRule],
    index: i32,
    resolving: &mut Vec<(String, usize)>,
    scope: usize,
) -> Option<CounterRepresentation> {
    let fallback = counter_style_descriptor(lineage, |rule| rule.declarations.get("fallback"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or("decimal");
    if fallback == "decimal" {
        Some(CounterRepresentation::text(crate::css::format_counter_value(index, "decimal")))
    } else if find_counter_style_from(stylesheet, fallback, scope).is_some() {
        resolve_custom_counter_style_representation_inner(stylesheet, fallback, index, resolving, scope)
    } else {
        Some(CounterRepresentation::text(crate::css::format_counter_value(index, fallback)))
    }
}

fn counter_style_range_contains(range: Option<&CounterStyleRange>, system: &str, index: i32) -> bool {
    match range {
        Some(CounterStyleRange::Bounds(bounds)) =>
            bounds.iter().any(|&(start, end)| index >= start && index <= end),
        Some(CounterStyleRange::Auto) | None => counter_style_auto_range_contains(system, index),
    }
}

fn counter_style_auto_range_contains(system: &str, index: i32) -> bool {
    if system.starts_with("alphabetic") || system.starts_with("symbolic") {
        index >= 1
    } else if system.starts_with("additive") {
        index >= 0
    } else {
        true
    }
}

fn counter_style_padded_body(
    pad: Option<&CounterStylePad>, body: &CounterRepresentation, negative: Option<(&CounterSymbol, &CounterSymbol)>,
) -> Result<Option<CounterRepresentation>, ()> {
    use unicode_segmentation::UnicodeSegmentation;
    let Some(pad) = pad else { return Ok(None) };
    let width = pad.width;
    let symbol = &pad.symbol;
    let body_len = counter_representation_length(body).ok_or(())?;
    if symbol.as_text() == Some("") { return Ok(None); }
    let mut occupied = counter_representation_graphemes(body);
    if let Some((before, after)) = negative {
        counter_symbol_length(before).ok_or(())?;
        counter_symbol_length(after).ok_or(())?;
        occupied += counter_representation_graphemes(&CounterRepresentation(vec![before.clone(), after.clone()]));
    }
    let repeats = width.saturating_sub(occupied);
    if repeats == 0 {
        return Ok(None);
    }
    if counter_symbol_length(symbol).ok_or(())?
        .saturating_mul(repeats)
        .saturating_add(body_len)
        > MAX_COUNTER_REPRESENTATION_CODEPOINTS
    {
        return Err(());
    }
    let mut padded = repeat_counter_symbol(symbol, repeats).ok_or(())?;
    padded.0.extend(body.0.iter().cloned());
    Ok(Some(padded))
}

fn bounded_counter_symbol_length(symbol: &str) -> Option<usize> {
    let count = symbol.chars().take(MAX_COUNTER_REPRESENTATION_CODEPOINTS + 1).count();
    (count <= MAX_COUNTER_REPRESENTATION_CODEPOINTS).then_some(count)
}

fn counter_symbol_length(symbol: &CounterSymbol) -> Option<usize> {
    match symbol {
        CounterSymbol::Text(text) => bounded_counter_symbol_length(text),
        CounterSymbol::Image(_) => Some(1),
    }
}

fn counter_representation_length(body: &CounterRepresentation) -> Option<usize> {
    let mut length = 0;
    for symbol in &body.0 {
        length += counter_symbol_length(symbol)?;
        if length > MAX_COUNTER_REPRESENTATION_CODEPOINTS { return None; }
    }
    Some(length)
}

fn counter_representation_graphemes(body: &CounterRepresentation) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let mut text = String::new();
    let mut length = 0;
    for symbol in &body.0 {
        match symbol {
            CounterSymbol::Text(part) => text.push_str(part),
            CounterSymbol::Image(_) => {
                length += text.graphemes(true).count() + 1;
                text.clear();
            }
        }
    }
    length + text.graphemes(true).count()
}

fn bounded_counter_representation(parts: Vec<CounterSymbol>) -> Option<CounterRepresentation> {
    let body = CounterRepresentation(parts);
    counter_representation_length(&body)?;
    Some(body)
}

fn bounded_counter_symbols(parts: &[&CounterSymbol]) -> Option<CounterRepresentation> {
    bounded_counter_representation(parts.iter().map(|part| (*part).clone()).collect())
}

fn repeat_counter_symbol(symbol: &CounterSymbol, repeats: usize) -> Option<CounterRepresentation> {
    if counter_symbol_length(symbol)?.saturating_mul(repeats) > MAX_COUNTER_REPRESENTATION_CODEPOINTS {
        return None;
    }
    match symbol {
        CounterSymbol::Text(text) => Some(CounterRepresentation::text(text.repeat(repeats))),
        CounterSymbol::Image(_) => Some(CounterRepresentation(vec![symbol.clone(); repeats])),
    }
}

fn numeric_counter_symbols(value: i64, symbols: &[std::sync::Arc<CounterSymbol>]) -> Option<CounterRepresentation> {
    if symbols.len() < 2 || value < 0 { return None; }
    if value == 0 {
        return bounded_counter_symbols(&[symbols[0].as_ref()]);
    }
    let mut n = value;
    let base = symbols.len() as i64;
    let mut parts = Vec::new();
    while n > 0 {
        parts.push(symbols[(n % base) as usize].as_ref());
        n /= base;
    }
    parts.reverse();
    bounded_counter_symbols(&parts)
}

fn alphabetic_counter_symbols(mut value: i64, symbols: &[std::sync::Arc<CounterSymbol>]) -> Option<CounterRepresentation> {
    if value <= 0 || symbols.len() < 2 {
        return None;
    }
    let base = symbols.len() as i64;
    let mut parts = Vec::new();
    while value > 0 {
        value -= 1;
        parts.push(symbols[(value % base) as usize].as_ref());
        value /= base;
    }
    parts.reverse();
    bounded_counter_symbols(&parts)
}

#[cfg(test)]
#[path = "counter_image_tests.rs"]
mod counter_image_tests;

#[cfg(test)]
#[path = "counter_catalogue_tests.rs"]
mod counter_catalogue_tests;

#[cfg(test)]
#[path = "counter_conformance_tests.rs"]
mod counter_conformance_tests;

#[cfg(test)]
mod counter_style_tests {
    use super::*;

    #[test]
    fn explicit_marker_replay_preserves_unchanged_style_allocation() {
        let css = "#item {list-style-type:upper-roman} #item::marker {content:'!'}";
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.load_html(&format!("<style>{css}</style><ol><li id=item>Entry</li></ol>"));
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        let previous = frame.doc.get_box_by_id(id).unwrap().style.clone();
        assert_eq!(previous.marker_content, "!");
        let mut stylesheet = Stylesheet::default();
        stylesheet.parse_and_add(css);
        resolve_document_generated_content(&mut frame.doc.root, &stylesheet);
        let current = &frame.doc.get_box_by_id(id).unwrap().style;
        assert!(std::sync::Arc::ptr_eq(&previous, current));
        assert_eq!(current.marker_content, "!");
    }

    #[test]
    fn direct_predefined_list_types_apply_and_remove_conditional_overrides() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.load_html(r#"<style>
            @media(min-width:600px) {
                @counter-style upper-roman { system:cyclic; symbols:X; prefix:'['; suffix:']' }
                @counter-style lower-alpha { system:cyclic; symbols:Y; suffix:'!' }
                @counter-style arabic-indic { system:cyclic; symbols:Z; suffix:'?' }
            }
            ol { list-style-position:inside }
            #roman, #explicit { list-style-type:upper-roman }
            #alias { list-style-type:lower-latin }
            #numeric { list-style-type:arabic-indic }
            #kana { list-style-type:hiragana }
            #explicit::marker { content:'!' }
            </style><ol start=9><li id=roman>Roman</li><li id=alias value=1>Alias</li>
            <li id=numeric value=2>Numeric</li><li id=kana value=1>Kana</li>
            <li id=explicit value=9>Explicit marker</li></ol>"#);
        for width in [700.0, 300.0, 700.0] {
            frame.resize(width, 500.0);
            frame.update_frame();
            for (id, expected) in [
                ("roman", if width >= 600.0 { "[X]" } else { "IX. " }),
                ("alias", if width >= 600.0 { "Y!" } else { "a. " }),
                ("numeric", if width >= 600.0 { "Z?" } else { "\u{662}. " }),
                ("kana", "\u{3042}\u{3001}"), ("explicit", "!"),
            ] {
                let node_id = frame.doc.get_element_by_id(id).unwrap();
                assert_eq!(frame.doc.get_box_by_id(node_id).unwrap().style.marker_content, expected,
                    "{id} at {width}");
            }
        }
    }

    #[test]
    fn streamed_direct_predefined_override_updates_clean_list_items() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>ol {list-style:upper-roman inside}</style>
            <ol start=9><li id=item>Entry</li>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.marker_content, "IX. ");
        frame.feed_html_chunk(br#"<style>@counter-style upper-roman {
            system:cyclic; symbols:X; prefix:'['; suffix:']'; }</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.marker_content, "[X]");
    }

    #[test]
    fn anonymous_symbols_resolver_reuses_rules_across_markers_and_content() {
        let sheet = Stylesheet::default();
        let source = r#"symbols(numeric "0" "1")"#;
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "list-style-type", source);
        let mut counters = CounterState::default();
        let first = counters.styles.anonymous_rule(source).unwrap();
        for value in 0..200 {
            assert_eq!(resolve_list_style_marker(&sheet, &style, value, &mut counters.styles),
                Some(format!("{value:b} ")));
            counters.values.insert("n".into(), vec![value]);
            assert_eq!(resolve_styled_counters_with_resolver(
                &format!("\x01counter(n,{source})\x01"), &counters.values, &sheet, &mut counters.styles),
                format!("{value:b}"));
        }
        assert_eq!(counters.styles.parses, 1);
        assert!(std::sync::Arc::ptr_eq(&first, &counters.styles.anonymous_rule(source).unwrap()));
        crate::css::apply_property(&mut style, "list-style-type", "symbols(cyclic 'A' 'B')");
        assert_eq!(resolve_list_style_marker(&sheet, &style, 2, &mut counters.styles), Some("B ".into()));
        assert_eq!(counters.styles.parses, 2);
        crate::css::apply_property(&mut style, "list-style-type", "none");
        assert_eq!(resolve_list_style_marker(&sheet, &style, 2, &mut counters.styles), None);
        let mut next_cascade = CounterState::default();
        let next = next_cascade.styles.anonymous_rule(source).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first, &next));
        assert_eq!(next_cascade.styles.parses, 1);
    }

    #[test]
    fn anonymous_symbols_resolver_bounds_cache_and_preserves_evicted_outputs() {
        let sheet = Stylesheet::default();
        let mut resolver = CounterStyleResolver::default();
        let source = "symbols(cyclic 'A')";
        let first = resolver.anonymous_rule(source).unwrap();
        for i in 0..MAX_ANONYMOUS_COUNTER_CACHE_ENTRIES {
            let source = format!("symbols(cyclic '{i}')");
            assert_eq!(resolve_counter_style_marker_with_resolver(&sheet, &source, 1, &mut resolver),
                Some(format!("{i} ")));
            assert!(resolver.anonymous.len() <= MAX_ANONYMOUS_COUNTER_CACHE_ENTRIES);
            assert!(resolver.source_bytes <= MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES);
        }
        let replacement = resolver.anonymous_rule(source).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first, &replacement));
        assert_eq!(resolve_counter_style_marker_with_resolver(&sheet, source, 1, &mut resolver), Some("A ".into()));
        let oversized = format!("symbols('{}')", "x".repeat(MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES));
        assert_eq!(resolve_counter_style_marker_with_resolver(&sheet, &oversized, 1, &mut resolver), Some("1 ".into()));
        assert!(!resolver.anonymous.contains_key(&oversized));
        assert!(resolver.source_bytes <= MAX_ANONYMOUS_COUNTER_CACHE_SOURCE_BYTES);
    }

    #[test]
    fn anonymous_symbols_share_all_five_algorithms_and_decimal_fallback() {
        let sheet = Stylesheet::default();
        for (style, value, expected) in [
            ("symbols('A' 'B')", 5, "AAA"),
            ("symbols('A' 'B')", 0, "0"),
            ("symbols('A' 'B')", -3, "-3"),
            ("symbols(cyclic 'A' 'B')", -2, "B"),
            ("symbols(cyclic 'A' 'B')", 0, "B"),
            ("symbols(numeric '0' '1')", 5, "101"),
            ("symbols(numeric '0' '1')", -5, "-101"),
            ("symbols(numeric '0' '1')", i32::MIN, "-10000000000000000000000000000000"),
            ("symbols(alphabetic 'a' 'b')", 5, "ba"),
            ("symbols(alphabetic 'a' 'b')", -1, "-1"),
            ("symbols(fixed 'A' 'B')", 2, "B"),
            ("symbols(fixed 'A' 'B')", 3, "3"),
            ("symbols('')", 2, ""),
            ("symbols('X')", 61, "61"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, style, value),
                Some(format!("{expected} ")), "{style} / {value}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            let content = format!("\x01counter(n,{style})\x01");
            assert_eq!(resolve_styled_counters_in_content(&content, &counters, &sheet), expected);
        }
        let counters = HashMap::from([("n".to_string(), vec![1, 2, 3])]);
        let source = r#"counters(n, '.', symbols(cyclic 'a,b)' 'c'))"#;
        let template = crate::css::resolve_content_value(source);
        assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), "a,b).c.a,b)");
    }

    #[test]
    fn predefined_counter_rules_share_parsing_inheritance_and_fallback() {
        let catalogue = predefined_counter_styles();
        assert_eq!(catalogue.len(), 55);
        assert!(std::ptr::eq(catalogue, predefined_counter_styles()));
        for rule in catalogue.values() {
            let system = rule.declarations.get("system").unwrap();
            if system.starts_with("extends") || rule.name.starts_with("disclosure-") { continue; }
            if system == "additive" {
                assert!(!rule.additive_symbols.as_ref().unwrap().is_empty(), "{}", rule.name);
            } else {
                assert!(!rule.symbols.as_ref().unwrap().is_empty(), "{}", rule.name);
            }
        }
        let mut sheet = Stylesheet::default();
        let counters = HashMap::from([("n".to_string(), vec![2])]);
        assert_eq!(resolve_styled_counters_in_content("\x01counter(n,disc)\x01", &counters, &sheet), "\u{2022}");
        assert_eq!(resolve_styled_counters_in_content("\x01counter(n,UPPER-ROMAN)\x01", &counters, &sheet), "II");
        for (base, value, expected, suffix) in [
            ("lower-latin", 27, "aa", ". "),
            ("UPPER-LATIN", 27, "AA", ". "),
            ("upper-roman", 944, "CMXLIV", ". "),
            ("upper-roman", 4000, "4000", ". "),
            ("upper-armenian", 1, "\u{531}", ". "),
            ("lower-armenian", 1, "\u{561}", ". "),
            ("georgian", 1, "\u{10d0}", ". "),
            ("hebrew", 15, "\u{5d8}\u{5d5}", ". "),
            ("cjk-decimal", 12, "\u{4e00}\u{4e8c}", "\u{3001}"),
            ("katakana", 48, "\u{30f3}", "\u{3001}"),
            ("cjk-earthly-branch", 13, "\u{4e00}\u{4e09}", "\u{3001}"),
            ("cjk-heavenly-stem", 11, "\u{4e00}\u{4e00}", "\u{3001}"),
            ("disc", 2, "\u{2022}", " "),
        ] {
            sheet.parse_and_add(&format!("@counter-style inherited {{ system:extends {base}; prefix:'['; }}"));
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", value),
                Some(format!("[{expected}{suffix}")), "{base}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            assert_eq!(resolve_styled_counters_in_content("\x01counter(n,inherited)\x01",
                &counters, &sheet), expected, "{base}");
        }
        for name in ["arabic-indic", "bengali", "cambodian", "khmer", "devanagari",
            "gujarati", "gurmukhi", "kannada", "lao", "malayalam", "mongolian",
            "myanmar", "oriya", "persian", "tamil", "telugu", "thai", "tibetan"] {
            sheet.parse_and_add(&format!("@counter-style inherited {{ system:extends {name}; }}"));
            for value in [-10, 0, 123] {
                let expected = format_counter_value(value, name);
                assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", value),
                    Some(format!("{expected}. ")), "{name}: {value}");
            }
        }
        sheet.parse_and_add("@media(max-width:300px) { @counter-style lower-alpha { system:cyclic; symbols:X; } }");
        sheet.counter_style_viewport = (700.0, 500.0);
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "lower-latin", 27).as_deref(), Some("aa. "));
        sheet.counter_style_viewport = (200.0, 500.0);
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "lower-latin", 27).as_deref(), Some("X. "));
        sheet.parse_and_add("@counter-style LOWER-ALPHA { system:cyclic; symbols:Y; }");
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "lower-latin", 27).as_deref(), Some("Y. "));
        sheet.parse_and_add("@counter-style Badge { system:cyclic; symbols:Z; }");
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "badge", 27), None);
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "Badge", 27).as_deref(), Some("Z. "));
        for name in ["decimal", "disc", "circle", "square", "disclosure-open", "disclosure-closed"] {
            sheet.parse_and_add(&format!("@counter-style {} {{ system:cyclic; symbols:wrong; }}", name.to_ascii_uppercase()));
            assert!(std::ptr::eq(find_counter_style(&sheet, name).unwrap(), &catalogue[name]));
        }
    }

    /// css-counter-styles-3 §6.1: the disclosure styles respond to the
    /// element's writing mode and direction, through `extends` and
    /// `counter()` too (WPT `disclosure-styles`, `disclosure-*-direction-*`).
    #[test]
    fn disclosure_counter_styles_follow_writing_mode_and_direction() {
        use crate::types::{Direction, WritingMode};
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@counter-style closed-ext { system: extends disclosure-closed; }
            @counter-style open-ext { system: extends disclosure-open; }");
        let counters = HashMap::from([("x".to_string(), vec![0])]);
        for (writing_mode, direction, closed, open) in [
            (WritingMode::HorizontalTB, Direction::LTR, "\u{25b8}", "\u{25be}"),
            (WritingMode::HorizontalTB, Direction::RTL, "\u{25c2}", "\u{25be}"),
            (WritingMode::VerticalLR, Direction::LTR, "\u{25be}", "\u{25b8}"),
            (WritingMode::VerticalLR, Direction::RTL, "\u{25b4}", "\u{25b8}"),
            (WritingMode::VerticalRL, Direction::LTR, "\u{25be}", "\u{25c2}"),
            (WritingMode::VerticalRL, Direction::RTL, "\u{25b4}", "\u{25c2}"),
        ] {
            let mut style = ComputedStyle::default();
            style.text.writing_mode = writing_mode;
            style.text.direction = direction;
            let text = |name: &str| with_disclosure_context(&style, ||
                resolve_styled_counters_in_content(&format!("\x01counter(x,{name})\x01"), &counters, &sheet));
            assert_eq!(text("closed-ext"), closed, "{writing_mode:?} {direction:?}");
            assert_eq!(text("disclosure-closed"), closed, "{writing_mode:?} {direction:?}");
            assert_eq!(text("open-ext"), open, "{writing_mode:?} {direction:?}");
            assert_eq!(disclosure_symbol(false, writing_mode, direction), closed);
        }
    }

    /// An invalid descriptor value does not replace an earlier valid one
    /// (WPT `descriptor-fallback-invalid`).
    #[test]
    fn invalid_counter_style_descriptors_keep_earlier_valid_values() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@counter-style a { system: extends upper-alpha; fallback: decimal-leading-zero;
            fallback: decimal cjk-decimal; fallback: \"*\"; suffix: '-'; suffix: a b; }");
        let rule = sheet.counter_styles.last().unwrap();
        assert_eq!(rule.declarations.get("fallback").map(String::as_str), Some("decimal-leading-zero"));
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "a", 0).as_deref(), Some("00-"));
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "a", 2).as_deref(), Some("B-"));
        sheet.parse_and_add("@counter-style no-weights { system: additive; suffix: ':'; }");
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "no-weights", 2), None,
            "an additive rule without additive-symbols defines no counter style");
    }

    #[test]
    fn streamed_predefined_counter_base_override_updates_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>
            @counter-style inherited { system:extends upper-roman; prefix:"["; suffix:"]" }
            ol { list-style:inherited inside }
            li::before { content:counter(list-item,inherited) }
            </style><ol start=9><li id=item>Entry</li>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
            node.children.iter().find(|child| child.tag == "::before").unwrap());
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.marker_content, "[IX]");
        assert_eq!(generated(item), "IX");
        frame.feed_html_chunk(br#"<style>
            @counter-style upper-roman { system:cyclic; symbols:"X" }
            </style>"#);
        frame.update_frame();
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.marker_content, "[X]");
        assert_eq!(generated(item), "X");
    }

    #[test]
    fn counter_extends_cycles_and_missing_bases_use_decimal_lineages() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style entry { system:extends cycle-b }
            @counter-style cycle-b { system:extends cycle-c; prefix:"["; suffix:"]" }
            @counter-style cycle-c { system:extends cycle-b; prefix:"{"; suffix:"}"; pad:4 "0" }
            @counter-style self-cycle { system:extends self-cycle; prefix:"<"; suffix:">"; pad:3 "0" }
            @counter-style missing { system:extends not-defined; prefix:"("; suffix:")"; pad:3 "0" }
            @counter-style explicit { system:extends decimal; suffix:")" }
        "#);
        for (name, value, expected, body) in [
            ("entry", 12, "[12]", "12"),
            ("cycle-b", 12, "[12]", "12"),
            ("cycle-c", 12, "{0012}", "0012"),
            ("self-cycle", -1, "<-01>", "-01"),
            ("missing", 2, "(002)", "002"),
            ("explicit", 2, "2)", "2"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(),
                Some(expected), "{name}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            assert_eq!(resolve_styled_counters_in_content(
                &format!("\x01counter(n,{name})\x01"), &counters, &sheet), body, "{name}");
        }
        for i in 0..128 {
            sheet.parse_and_add(&format!("@counter-style link-{i} {{ system:extends {}; }}",
                if i == 127 { "cycle-b".to_string() } else { format!("link-{}", i + 1) }));
        }
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "link-0", 12).as_deref(), Some("[12]"));
    }

    #[test]
    fn streamed_counter_extends_cycle_replacement_updates_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>
            @counter-style entry { system:extends loop }
            @counter-style loop { system:extends loop; prefix:"["; suffix:"]" }
            ol { list-style:entry inside }
            li::before { content:counter(list-item,entry) }
            </style><ol start=2><li id=item>Entry</li>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        let generated = |node: &WebCore| crate::layout::inline_layout::collect_flat_text(
            node.children.iter().find(|child| child.tag == "::before").unwrap());
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.marker_content, "[2]");
        assert_eq!(generated(item), "2");
        frame.feed_html_chunk(br#"<style>
            @counter-style loop { system:cyclic; symbols:"X"; prefix:"<"; suffix:">" }
            </style>"#);
        frame.update_frame();
        let item = frame.doc.get_box_by_id(id).unwrap();
        assert_eq!(item.style.marker_content, "<X>");
        assert_eq!(generated(item), "X");
    }

    #[test]
    fn counter_padding_counts_graphemes_and_negative_symbols() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style signed { system:numeric; symbols:"0" "1"; pad:3 "0"; prefix:"["; suffix:"]" }
            @counter-style wrapped { system:extends signed; negative:"(" ")" }
            @counter-style combined { system:cyclic; symbols:"e\301"; pad:4 "0"; prefix:"["; suffix:"]" }
            @counter-style combined-sign { system:extends signed; negative:"e\301" }
            @counter-style boundary { system:extends signed; pad:60 "0" }
            @counter-style grapheme-boundary { system:extends combined; pad:60 "0" }
        "#);
        for (name, value, expected) in [
            ("signed", -1, "-01".to_string()),
            ("wrapped", -1, "(1)".to_string()),
            ("combined", 1, "000e\u{301}".to_string()),
            ("combined-sign", -1, "e\u{301}01".to_string()),
            ("boundary", -1, format!("-{}1", "0".repeat(58))),
            ("grapheme-boundary", 1, "1".to_string()),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value),
                Some(format!("[{expected}]")), "{name}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            assert_eq!(resolve_styled_counters_in_content(
                &format!("\x01counter(n,{name})\x01"), &counters, &sheet), expected);
        }
    }

    #[test]
    fn streamed_counter_symbols_apply_bounded_fallback_before_html_completion() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>
            @counter-style digits { system:numeric; symbols:"0" "1"; prefix:"["; suffix:"]" }
            ol { list-style:digits inside }
            li::before { content:counter(list-item,digits) }
            </style><ol start=7><li id=item>Entry</li>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("item").unwrap();
        assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.marker_content, "[111]");
        let generated_text = |node: &WebCore| {
            let pseudo = node.children.iter().find(|child| child.tag == "::before").unwrap();
            crate::layout::inline_layout::collect_flat_text(pseudo)
        };
        assert_eq!(generated_text(frame.doc.get_box_by_id(id).unwrap()), "111");
        let oversized = "x".repeat(61);
        frame.feed_html_chunk(format!(r#"<style>
            @counter-style digits {{ system:numeric; symbols:"0" "{oversized}"; prefix:"["; suffix:"]" }}
            </style>"#).as_bytes());
        frame.update_frame();
        let style = &frame.doc.get_box_by_id(id).unwrap().style;
        assert_eq!(style.marker_content, "[7]");
        assert_eq!(style.list_index, 7);
        assert_eq!(generated_text(frame.doc.get_box_by_id(id).unwrap()), "7");
    }

    #[test]
    fn counter_representation_limits_cover_numeric_alphabetic_and_single_symbols() {
        let half = "\u{e9}".repeat(30);
        let oversized = "\u{1f680}".repeat(61);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(&format!(r#"
            @counter-style digits {{ system:numeric; symbols:"0" "{half}"; prefix:"["; suffix:"]" }}
            @counter-style letters {{ system:alphabetic; symbols:"a" "{half}"; prefix:"["; suffix:"]" }}
            @counter-style zero {{ system:numeric; symbols:"{oversized}" "1"; prefix:"["; suffix:"]" }}
            @counter-style cycle {{ system:cyclic; symbols:"{oversized}"; prefix:"["; suffix:"]" }}
            @counter-style fixed {{ system:fixed; symbols:"{oversized}"; prefix:"["; suffix:"]" }}
            @counter-style additive-zero {{ system:additive; additive-symbols:0 "{oversized}"; prefix:"["; suffix:"]" }}
        "#));
        for (name, value, expected) in [
            ("digits", 3, half.repeat(2)), ("digits", 7, "7".into()),
            ("digits", -3, "-3".into()), ("digits", -1, format!("-{half}")),
            ("letters", 6, half.repeat(2)), ("letters", 14, "14".into()),
            ("zero", 0, "0".into()), ("cycle", 1, "1".into()),
            ("fixed", 1, "1".into()), ("additive-zero", 0, "0".into()),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value),
                Some(format!("[{expected}]")), "{name}: {value}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            assert_eq!(resolve_styled_counters_in_content(
                &format!("\x01counter(n,{name})\x01"), &counters, &sheet), expected);
        }
        let huge = "x".repeat(1_000_000);
        assert_eq!(bounded_counter_symbol_length(&huge), None);
        let symbols = [std::sync::Arc::new(CounterSymbol::text("0")), std::sync::Arc::new(CounterSymbol::text(huge))];
        assert_eq!(numeric_counter_symbols(i64::MAX, &symbols), None);
        assert_eq!(alphabetic_counter_symbols(i64::MAX, &symbols), None);
    }

    #[test]
    fn symbol_descriptors_accept_identifiers_and_recover_last_valid_grammar() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style identifiers { system:cyclic; symbols:A B; prefix:L; suffix:R; pad:"0" 3 }
            @counter-style recovered {
                system:numeric; symbols:"a" "b"; symbols:"x" "y" 12;
                negative:"(" ")"; negative:"<" ">" "!";
                pad:2 "0"; pad:-1 "x";
                prefix:"["; prefix:"<" ">"; suffix:"]"; suffix:12;
            }
            @counter-style inherited { system:extends recovered; negative:12; prefix:inherit }
        "#);
        for (name, value, expected) in [
            ("identifiers", 2, "L00BR"), ("recovered", -2, "[(ba)]"),
            ("inherited", -2, "[(ba)]"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value).as_deref(),
                Some(expected), "{name} {value}");
        }
    }

    #[test]
    fn compiled_symbol_descriptors_are_reused_and_empty_values_override_inheritance() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style base { system:numeric; symbols:a b; pad:3 "0"; negative:"(" ")"; prefix:"["; suffix:"]" }
            @counter-style inherited { system:extends base }
            @counter-style cleared { system:extends base; pad:0 ""; negative:"" ""; prefix:""; suffix:"" }
        "#);
        let mut clone = sheet.clone();
        assert!(std::sync::Arc::ptr_eq(sheet.counter_styles[0].symbols.as_ref().unwrap(),
            clone.counter_styles[0].symbols.as_ref().unwrap()));
        for descriptor in ["symbols", "pad", "negative", "prefix", "suffix"] {
            clone.counter_styles[0].declarations.insert(descriptor.to_string(), "invalid(12)".to_string());
        }
        let counters = HashMap::from([("n".to_string(), vec![1, 2])]);
        for _ in 0..16 {
            assert_eq!(resolve_custom_counter_style_marker(&clone, "inherited", 2).as_deref(), Some("[0ba]"));
            assert_eq!(resolve_styled_counters_in_content("\x01counters(n,\"/\",inherited)\x01", &counters, &clone), "00b/0ba");
            assert_eq!(resolve_custom_counter_style_marker(&clone, "cleared", -2).as_deref(), Some("ba"));
        }
    }

    #[test]
    fn additive_symbol_metadata_preserves_valid_order_and_bounds_empty_representations() {
        for invalid in ["1 X, 2 Y", "2 X, 2 Y", "-1 X", "1 X Y", "1 2", "1 inherit", "1 X,"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(&format!(r#"
                @counter-style tally {{ system:additive; additive-symbols:5 V, I 1, 0 Z; additive-symbols:{invalid}; prefix:"["; suffix:"]" }}
                @counter-style no-zero {{ system:additive; additive-symbols:1 I }}
                @counter-style empty {{ system:additive; additive-symbols:1 "", 0 ""; prefix:"["; suffix:"]" }}
            "#));
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "tally", 6).as_deref(), Some("[VI]"), "{invalid}");
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "tally", 0).as_deref(), Some("[Z]"), "{invalid}");
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "no-zero", 0).as_deref(), Some("0. "));
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "empty", i32::MAX).as_deref(), Some("[]"));
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "empty", 0).as_deref(), Some("[]"));
        }
    }

    #[test]
    fn compiled_counter_style_ranges_are_shared_and_not_reparsed_during_resolution() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style bounded { system:cyclic; symbols:"A"; range:1 2, 4 5; prefix:"["; suffix:"]" }
            @counter-style inherited { system:extends bounded }
        "#);
        let Some(CounterStyleRange::Bounds(bounds)) = &sheet.counter_styles[0].range else {
            panic!("stylesheet parsing should compile bounds");
        };
        assert_eq!(&**bounds, &[(1, 2), (4, 5)]);
        let mut cloned = sheet.clone();
        let Some(CounterStyleRange::Bounds(cloned_bounds)) = &cloned.counter_styles[0].range else {
            panic!("stylesheet clones should preserve compiled metadata");
        };
        assert!(std::sync::Arc::ptr_eq(bounds, cloned_bounds));
        // Rendering consumes immutable metadata, never the retained source descriptor.
        cloned.counter_styles[0].declarations.insert("range".to_string(), "auto".to_string());
        let counters = HashMap::from([("n".to_string(), vec![1, 3, 5])]);
        for _ in 0..16 {
            assert_eq!(resolve_custom_counter_style_marker(&cloned, "inherited", 3).as_deref(), Some("[3]"));
            assert_eq!(resolve_custom_counter_style_marker(&cloned, "inherited", 4).as_deref(), Some("[A]"));
            assert_eq!(resolve_styled_counters_in_content("\x01counters(n,\"/\",inherited)\x01", &counters, &cloned), "A/3/A");
        }
    }

    #[test]
    fn counter_style_range_source_order_preserves_last_valid_and_distinct_auto() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style base { system:cyclic; symbols:"A"; range:1 2; prefix:"["; suffix:"]" }
            @counter-style retained { system:extends base; range:4 5; range:3 1 }
            @counter-style own-auto { system:extends base; range:auto; range:3 1 }
            @counter-style missing { system:extends base; range:3 1 }
            @counter-style replaced { system:extends base; range:1 2; range:4 5 }
        "#);
        for (name, value, expected) in [
            ("retained", 4, "A"), ("retained", 2, "2"),
            ("own-auto", 4, "A"), ("missing", 4, "4"),
            ("replaced", 4, "A"), ("replaced", 1, "1"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value),
                Some(format!("[{expected}]")), "{name} {value}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            let template = format!("\x01counter(n,{name})\x01");
            assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet), expected);
        }
    }

    #[test]
    fn counter_style_infinite_range_bounds_depend_on_endpoint_position() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style all { system:cyclic; symbols:"A"; range:infinite infinite; prefix:"["; suffix:"]" }
            @counter-style lower { system:extends all; range:infinite -2 }
            @counter-style upper { system:extends all; range:2 infinite }
            @counter-style union { system:extends all; range:infinite -2, 2 infinite }
        "#);
        for (name, value, expected) in [
            ("all", i32::MIN, "A"), ("all", -1, "A"), ("all", 0, "A"), ("all", i32::MAX, "A"),
            ("lower", -2, "A"), ("lower", -1, "-1"),
            ("upper", 1, "1"), ("upper", 2, "A"),
            ("union", -2, "A"), ("union", 0, "0"), ("union", 2, "A"),
        ] {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value),
                Some(format!("[{expected}]")), "{name} {value}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            let template = format!("\x01counter(n,{name})\x01");
            assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
                expected, "{name} {value}");
        }
    }

    #[test]
    fn invalid_counter_style_ranges_are_ignored_wholly_and_preserve_extends() {
        for range in ["3 1", "1 2, 5 4", "1 2 3", "1", "1 2,", "1 2, nope 3",
            "-infinite infinite", "1e2 200", "1.0 2", "\"infinite\" infinite",
            "999999999999999999999x infinite"]
        {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(&format!(r#"
                @counter-style base {{ system:cyclic; symbols:"A"; range:1 2; prefix:"["; suffix:"]" }}
                @counter-style invalid {{ system:cyclic; symbols:"I"; range:{range}; prefix:"<"; suffix:">" }}
                @counter-style inherited {{ system:extends base; range:{range} }}
            "#));
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "invalid", 3).as_deref(),
                Some("<I>"), "{range}");
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "inherited", 3).as_deref(),
                Some("[3]"), "{range}");
            let counters = HashMap::from([("n".to_string(), vec![1, 3])]);
            assert_eq!(resolve_styled_counters_in_content("\x01counters(n,\"/\",invalid)\x01", &counters, &sheet),
                "I/I", "{range}");
            assert_eq!(resolve_styled_counters_in_content("\x01counters(n,\"/\",inherited)\x01", &counters, &sheet),
                "A/3", "{range}");
        }
    }

    #[test]
    fn counter_style_ranges_share_escaped_keyword_math_and_clamped_integer_parsing() {
        for (range, inside, outside) in [
            (r"\69 nfinite \69 nfinite", vec![i32::MIN, 0, i32::MAX], vec![]),
            (r"\61 uto", vec![i32::MIN, 0, i32::MAX], vec![]),
            ("calc(1 + 1) max(2, 3)", vec![2, 3], vec![1, 4]),
            ("-99999999999999999999999 99999999999999999999999", vec![i32::MIN, 0, i32::MAX], vec![]),
            ("99999999999999999999999 infinite", vec![i32::MAX], vec![i32::MAX - 1]),
            ("infinite -99999999999999999999999", vec![i32::MIN], vec![i32::MIN + 1]),
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(&format!(r#"
                @counter-style bounded {{ system:cyclic; symbols:"A"; range:{range}; prefix:"["; suffix:"]" }}
            "#));
            for value in inside {
                assert_eq!(resolve_custom_counter_style_marker(&sheet, "bounded", value).as_deref(),
                    Some("[A]"), "{range} {value}");
            }
            for value in outside {
                assert_eq!(resolve_custom_counter_style_marker(&sheet, "bounded", value),
                    Some(format!("[{value}]")), "{range} {value}");
            }
        }
    }

    #[test]
    fn incremental_generated_counters_recheck_ranges_and_fallbacks_in_order() {
        let mut root = crate::types::WebCore::new("main");
        root.node_id = 1;
        for (tag, id) in [("div", 2), ("b", 3)] {
            let mut node = crate::types::WebCore::new(tag);
            node.node_id = id;
            root.children.push(node);
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style bounded { system:cyclic; symbols:"A"; range:infinite -1; fallback:upper-roman; prefix:"["; suffix:"]" }
            main { display:block; counter-reset:n -2 }
            div,b { counter-increment:n }
            div:hover { counter-increment:n 3 }
            div::before,div::after { content:counter(n,bounded) }
            b::before { content:counters(n,"/",bounded) }
        "#);
        sheet.rebuild_index();
        crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
        assert_eq!(root.children[0].style.before_content, "A");
        assert_eq!(root.children[0].style.after_content, "A");
        assert_eq!(root.children[1].style.before_content, "0");
        crate::css::clear_cascade_dirty(&mut root);
        root.children[0].cascade_dirty = true;
        root.has_dirty_descendant = true;
        crate::css::apply_cascade_incremental(&mut root, &sheet, None, 16.0,
            800.0, 600.0, 0, false, &HashSet::from([2]));
        assert_eq!(root.children[0].style.before_content, "I");
        assert_eq!(root.children[0].style.after_content, "I");
        assert_eq!(root.children[1].style.before_content, "II");
    }

    #[test]
    fn symbolic_counter_styles_rotate_symbols_before_repeating() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style footnote { system:symbolic; symbols:"*" "ab" "!"; prefix:"["; suffix:"]" }
            @counter-style inherited { system:extends footnote; prefix:"<"; suffix:">" }
        "#);
        for (value, expected) in [(1, "*"), (2, "ab"), (3, "!"),
            (4, "**"), (5, "abab"), (6, "!!"), (7, "***")]
        {
            for (name, prefix, suffix) in [("footnote", "[", "]"), ("inherited", "<", ">")] {
                assert_eq!(resolve_custom_counter_style_marker(&sheet, name, value),
                    Some(format!("{prefix}{expected}{suffix}")), "{name} {value}");
                let counters = HashMap::from([("n".to_string(), vec![1, value])]);
                let template = format!("\x01counters(n,\"/\",{name})\x01");
                assert_eq!(resolve_styled_counters_in_content(&template, &counters, &sheet),
                    format!("*/{expected}"), "{name} {value}");
            }
        }
    }

    #[test]
    fn symbolic_counter_bounds_and_negative_padding_use_selected_symbol() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style bounded { system:symbolic; symbols:"*" "ab" "!"; prefix:"["; suffix:"]" }
            @counter-style signed { system:extends bounded; range:-10 10; pad:3 "0"; negative:"(" ")" }
        "#);
        for (value, expected) in [(0, "0".to_string()), (-2, "-2".to_string()),
            (89, "ab".repeat(30)), (92, "92".to_string()),
            (180, "!".repeat(60)), (181, "181".to_string()),
            (i32::MAX, i32::MAX.to_string()), (i32::MIN, i32::MIN.to_string())]
        {
            assert_eq!(resolve_custom_counter_style_marker(&sheet, "bounded", value),
                Some(format!("[{expected}]")), "{value}");
            let counters = HashMap::from([("n".to_string(), vec![value])]);
            assert_eq!(resolve_styled_counters_in_content("\x01counter(n,bounded)\x01", &counters, &sheet), expected);
        }
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "signed", -2).as_deref(), Some("[(ab)]"));
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "signed", -5).as_deref(), Some("[(abab)]"));
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "signed", 0).as_deref(), Some("[0]"));
    }

    #[test]
    fn symbolic_markers_and_generated_counters_replay_incremental_order() {
        let mut root = crate::types::WebCore::new("ol");
        root.node_id = 1;
        for id in 2..=4 {
            let mut item = crate::types::WebCore::new("li");
            item.node_id = id;
            root.children.push(item);
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style footnote { system:symbolic; symbols:"*" "ab" "!"; prefix:"["; suffix:"]" }
            ol { display:block; counter-reset:list-item }
            li { display:list-item; list-style-type:footnote }
            li:hover { counter-increment:list-item 2 }
            li::before { content:counter(list-item,footnote) }
            li::after { content:counters(list-item,"/",footnote) }
        "#);
        sheet.rebuild_index();
        crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
        for (item, expected) in root.children.iter().zip(["*", "ab", "!"]) {
            assert_eq!(item.style.marker_content, format!("[{expected}]"));
            assert_eq!(item.style.before_content, expected);
            assert_eq!(item.style.after_content, expected);
        }
        crate::css::clear_cascade_dirty(&mut root);
        root.children[0].cascade_dirty = true;
        root.has_dirty_descendant = true;
        crate::css::apply_cascade_incremental(&mut root, &sheet, None, 16.0,
            800.0, 600.0, 0, false, &HashSet::from([2]));
        for (item, expected) in root.children.iter().zip(["ab", "!", "**"]) {
            assert_eq!(item.style.marker_content, format!("[{expected}]"));
            assert_eq!(item.style.before_content, expected);
            assert_eq!(item.style.after_content, expected);
        }
    }

    #[test]
    fn generated_custom_counters_use_representations_without_marker_wrappers() {
        let doc = crate::parse_html(r#"<style>
            @counter-style Badge { system:numeric; symbols:"a" "b"; prefix:"a"; suffix:"b"; pad:3 "a"; negative:"(" ")" }
            body { counter-reset:n 2 }
            #scope { counter-reset:n -1 }
            #scope::before { content:counter(n, Badge) "|" counters(n,"/",Badge) "|" counter(missing,Badge) }
            #scope::after { content:counter(n,Badge) }
            #tail { counter-reset:n 2 }
            #tail::before { content:counter(n,Badge) "|" counter(n,badge) }
            </style><div id='scope'></div><span id='tail'></span>"#);
        let scope = doc.get_node(doc.get_element_by_id("scope").unwrap()).unwrap();
        assert_eq!(scope.style.before_content, "(b)|aba/(b)|aaa");
        assert_eq!(scope.style.after_content, "(b)");
        let tail = doc.get_node(doc.get_element_by_id("tail").unwrap()).unwrap();
        assert_eq!(tail.style.before_content, "aba|2");
    }

    #[test]
    fn generated_custom_counter_fallback_extends_and_cycles_share_marker_engine() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style Base { system:numeric; symbols:"a" "b"; prefix:"a"; suffix:"b"; pad:3 "a"; negative:"(" ")" }
            @counter-style Extended { system:extends Base; prefix:"<"; suffix:">" }
            @counter-style Limited { system:fixed; symbols:"Q"; fallback:Extended; prefix:"["; suffix:"]" }
            @counter-style CycleA { system:fixed; symbols:"A"; fallback:CycleB }
            @counter-style CycleB { system:fixed; symbols:"B"; fallback:CycleA }
            @counter-style ExtA { system:extends ExtB }
            @counter-style ExtB { system:extends ExtA }
        "#);
        let counters = HashMap::from([("n".to_string(), vec![2, -1])]);
        for (style, expected) in [
            ("Base", "aba/(b)"), (r"B\61se", "aba/(b)"),
            ("Extended", "aba/(b)"), ("Limited", "aba/(b)"),
            ("CycleA", "2/-1"), ("ExtA", "2/-1"),
            ("missing", "2/-1"), ("base", "2/-1"),
            ("upper-roman", "II/-1"),
        ] {
            let source = format!("counters(n,\"/\",{style})");
            let mut computed = ComputedStyle::default();
            assert_eq!(resolve_generated_content(&source, &crate::dom::attrs::AttrMap::new(),
                &mut computed, &counters, &sheet), expected, "{style}");
        }
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "Base", 2).as_deref(), Some("aabab"));
        assert_eq!(resolve_custom_counter_style_marker(&sheet, "Limited", 2).as_deref(), Some("[aba]"));
    }

    #[test]
    fn incremental_custom_counters_replay_templates_in_document_order() {
        let mut root = crate::types::WebCore::new("main");
        root.node_id = 1;
        let mut scope = crate::types::WebCore::new("div");
        scope.node_id = 2;
        let mut inner = crate::types::WebCore::new("i");
        inner.node_id = 3;
        scope.children.push(inner);
        let mut tail = crate::types::WebCore::new("b");
        tail.node_id = 4;
        root.children.extend([scope, tail]);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(r#"
            @counter-style Badge { system:numeric; symbols:a b; symbols:x y 12; pad:a 3; pad:-1 "x"; prefix:"["; suffix:"]" }
            main { display:block; counter-reset:n }
            div { display:list-item }
            div,i,b { counter-increment:n }
            i:hover { counter-increment:n 4 }
            div::marker,div::before,i::before,b::before,div::after { content:counter(n,Badge) }
        "#);
        sheet.rebuild_index();
        crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
        assert_eq!(root.children[0].style.marker_content, "aab");
        assert_eq!(root.children[0].children.iter().find(|child| child.tag == "i").unwrap().style.before_content, "aba");
        assert_eq!(root.children[0].style.after_content, "aba");
        assert_eq!(root.children[1].style.before_content, "abb");
        crate::css::clear_cascade_dirty(&mut root);
        // The outside `::marker` box is the div's first child.
        root.children[0].children.iter_mut().find(|child| child.tag == "i").unwrap().cascade_dirty = true;
        root.children[0].has_dirty_descendant = true;
        root.has_dirty_descendant = true;
        crate::css::apply_cascade_incremental(&mut root, &sheet, None, 16.0,
            800.0, 600.0, 0, false, &HashSet::from([3]));
        assert_eq!(root.children[0].style.marker_content, "aab");
        assert_eq!(root.children[0].children.iter().find(|child| child.tag == "i").unwrap().style.before_content, "bab");
        assert_eq!(root.children[0].style.after_content, "bab");
        assert_eq!(root.children[1].style.before_content, "bba");
    }

    #[test]
    fn conditional_and_layered_counter_styles_follow_the_cascade() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(
            r#"
            @layer early, late;
            @layer late {
                @counter-style badge { system: cyclic; symbols: "L"; suffix: "."; }
            }
            @layer early {
                @counter-style badge { system: cyclic; symbols: "E"; suffix: "."; }
            }
            @supports (unknown-property: impossible) {
                @counter-style badge { system: cyclic; symbols: "X"; suffix: "."; }
            }
            @media (min-width: 700px) {
                @layer late {
                    @counter-style badge { system: cyclic; symbols: "W"; suffix: "."; }
                }
            }
            "#,
        );
        sheet.resolve_variables_for_viewport(600.0, 800.0);
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("L.")
        );
        sheet.resolve_variables_for_viewport(800.0, 800.0);
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("W.")
        );

        sheet.parse_and_add_author(
            "@counter-style badge { system: cyclic; symbols: 'U'; suffix: '.'; }",
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("U.")
        );
    }

    #[test]
    fn linked_counter_styles_keep_link_media_and_author_origin() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@counter-style badge { system: cyclic; symbols: 'UA'; }");
        sheet.parse_and_add_with_base_media_conditions(
            "@layer linked { @counter-style badge { system: cyclic; symbols: 'LINK'; } }",
            "https://example.test/site.css",
            &crate::css::MediaConditions::default().with_query("(min-width: 700px)"),
        );
        sheet.resolve_variables_for_viewport(600.0, 800.0);
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("UA. ")
        );
        sheet.resolve_variables_for_viewport(800.0, 800.0);
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("LINK. ")
        );
    }

    #[test]
    fn custom_names_are_case_sensitive_and_later_definitions_replace_earlier_ones() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(
            r##"
            @counter-style Badge { system: cyclic; symbols: "A"; suffix: "!"; }
            @counter-style badge { system: cyclic; symbols: "b"; suffix: "?"; }
            @counter-style Badge { system: cyclic; symbols: "C"; suffix: "#"; }
            @counter-style limited {
                system: fixed 2;
                symbols: "L";
                fallback: badge;
                suffix: ")";
            }
        "##,
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "Badge", 1).as_deref(),
            Some("C#")
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "badge", 1).as_deref(),
            Some("b?")
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "BADGE", 1),
            None
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "limited", 1).as_deref(),
            Some("b)")
        );
    }

    #[test]
    fn negative_minimum_zero_and_large_repetitions_use_bounded_representations() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(
            r#"
            @counter-style binary { system: numeric; symbols: "0" "1"; suffix: " "; }
            @counter-style tally { system: additive; additive-symbols: 5 "V", 1 "I", 0 "Z"; }
            @counter-style repeated { system: symbolic; symbols: "R"; }
            @counter-style padded { system: cyclic; symbols: "X"; pad: 1000000000 "0"; }
        "#,
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "binary", i32::MIN),
            Some(format!("-{:b} ", i32::MIN.unsigned_abs()))
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "tally", 0).as_deref(),
            Some("Z. ")
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "repeated", 60),
            Some(format!("{}. ", "R".repeat(60)))
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "repeated", 61).as_deref(),
            Some("61. ")
        );
        assert_eq!(
            resolve_custom_counter_style_marker(&sheet, "padded", 1).as_deref(),
            Some("1. ")
        );
    }
}

/// The last word on `display`, run once every declaration has been applied.
///
/// ⛔ COMPUTED-VALUE TIME, not declaration time (CSS Display 3 §2.7). A
/// blockification done inside `float`'s own applier depends on where `float`
/// sits among the declarations, so `float:left; display:inline` and
/// `display:inline; float:left` came out different — and the two cascade
/// implementations, which order matched rules differently, disagreed about the
/// same element on a re-cascade.
pub(crate) fn finalize_display(style: &mut ComputedStyle, tag: &str, has_explicit_display: bool,
    parent: Option<&ComputedStyle>) {
    if style.box_.display == Display::Contents && !tag.starts_with("::") && !tag.starts_with('#')
        && crate::css::content_image_value_for_style(style).is_some()
    {
        style.box_.display = Display::None;
    }
    // css-display-3 §2.7: the root element is blockified, so a root
    // `display: ruby` computes to `block ruby` (WPT css-ruby `root-ruby`).
    if style.box_.display == Display::Ruby && tag.eq_ignore_ascii_case("html") {
        style.box_.block_ruby = true;
        style.box_.display = Display::Block;
    }
    // A block-level element left Inline by nothing but the default takes Block.
    if matches!(style.box_.display, Display::Inline) && !has_explicit_display {
        let should_be_block = matches!(
            tag,
            "anonymous-block"
                | "div"
                | "p"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "ul"
                | "ol"
                | "dl"
                | "dt"
                | "dd"
                | "pre"
                | "blockquote"
                | "hr"
                | "section"
                | "article"
                | "aside"
                | "nav"
                | "header"
                | "footer"
                | "main"
                | "address"
                | "figure"
                | "figcaption"
                | "details"
                | "center"
                | "form"
                | "fieldset"
                | "legend"
                | "hgroup"
                | "search"
        );
        if should_be_block {
            style.box_.display = Display::Block;
        }
    }
    // css-anchor-position-1 §3.2/§4.1: anchor functions outside an
    // absolutely positioned box resolve to their fallbacks.
    if !matches!(style.box_.position, crate::types::Position::Absolute | crate::types::Position::Fixed) {
        crate::css::anchor::resolve_outside_absolute_positioning(style);
    }
    // An HTML `<table>` never keeps the legacy `-webkit-*` alignment, inherited
    // or authored (Chrome StyleAdjuster, Servo `adjust_for_table_text_align`):
    // a `<center>`ed table's cells start-align (Chrome 157, standards mode
    // too; sitesr2/chr_align2.html). The spec's "align descendants" would
    // leave `center` inherited; both engines differ and we follow them.
    // `display: table` on other elements keeps it, as in Chrome.
    if tag == "table" && style.text.text_align_legacy {
        style.text.text_align = TextAlign::Start;
        style.text.text_align_legacy = false;
    }
    finalize_box_display(style, parent);
}

pub(crate) fn finalize_box_display(style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
    // The parent stands in for the containing block whose direction picks
    // the side `float: inline-start` names.
    super::apply::resolve_logical_float_clear(style,
        parent.map_or(style.text.direction, |parent| parent.text.direction));
    style.box_parent_writing_mode = parent.map(ComputedStyle::child_box_writing_mode)
        .unwrap_or(style.text.writing_mode);
    // css-ruby-1 §3.2: an inter-character annotation in horizontal text is
    // set vertically to the right of its base; its `writing-mode` computes
    // to `vertical-rl`, which its content inherits.
    if style.box_.display == Display::RubyText && style.text.ruby_position == "inter-character"
        && style.box_parent_writing_mode == WritingMode::HorizontalTB
        && style.text.writing_mode == WritingMode::HorizontalTB
    {
        style.text.writing_mode = WritingMode::VerticalRL;
    }
    // `writing-mode` does not apply to table rows, row groups, columns and
    // column groups (css-writing-modes-4 §2.1): they take their parent's, so
    // their cells inherit the table's (Blink's style adjuster does the same;
    // WPT css-writing-modes `table-progression-*`).
    // Their computed value still inherits (§2.1 "does not apply" is about the
    // used value): cells of a vertical-rl `tr` in a horizontal table are
    // vertical-rl (WPT `ch-units-vrl-*`, `block-flow-direction-*-0xx` table
    // cells). The row keeps its own value for inheritance in
    // `RareStyle::root_own_writing`, as the root does (`root_writing.rs`).
    if matches!(style.box_.display, Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup
        | Display::TableFooterGroup | Display::TableColumn | Display::TableColumnGroup)
    {
        // A value differing from the parent's is freshly cascaded; an equal
        // one may be this function's earlier override, whose source is kept.
        let own = if style.text.writing_mode != style.box_parent_writing_mode { style.text.writing_mode }
            else { style.rare().root_own_writing.map_or(style.text.writing_mode, |(mode, _)| mode) };
        let marker = (own != style.box_parent_writing_mode).then_some((own, style.text.direction));
        if style.rare().root_own_writing != marker { style.rare_mut().root_own_writing = marker; }
        style.text.writing_mode = style.box_parent_writing_mode;
    }
    // Recompute adjustments from their authored display when a state or parent
    // context changes; authored display application clears this saved value.
    if let Some(display) = style.box_.normal_flow_display.take() { style.box_.display = display; }
    // css-overflow-4 §5.5.1 / Compat: a vertical `-webkit-box` with a
    // `-webkit-legacy` clamp is a block container, computed `flow-root`
    // (Chrome 155; WPT `webkit-line-clamp-045`, `-048`), not a flexbox.
    let legacy_clamp = style.box_.line_clamp.is_some()
        && style.rare().overflow_continue == crate::types::OverflowContinue::WebkitLegacy
        && style.is_legacy_line_clamp_box();
    if style.box_.webkit_legacy_clamp != legacy_clamp { style.box_.webkit_legacy_clamp = legacy_clamp; }
    if legacy_clamp && style.box_.display == Display::Block {
        style.box_.normal_flow_display = Some(Display::Block);
        style.box_.display = Display::FlowRoot;
    }
    // Compat: a horizontal `-webkit-box` is laid out as a single-line row
    // flexbox (Blink runs the flex algorithm with `-webkit-box-*` inputs):
    // `flex-wrap` (and so `balance`), `align-items`, `justify-content` and the
    // items' `flex`/`align-self` give way to `-webkit-box-align`/`-pack`/
    // `-direction`/`-flex` (WPT `webkit-box-no-balance`,
    // `flexbox-safe-overflow-position-006`, `webkit-box-vertical-writing-mode`).
    // A vertical one is a column flexbox (Compat; WPT compat
    // `webkit-box-item-shrink-002`), unless a line clamp applies: a
    // `-webkit-legacy` one makes it the block container above, and
    // `line-clamp` keeps it one too (WPT css-overflow `line-clamp-016`…`-018`).
    let vertical_clamp = style.box_.webkit_box_orient_vertical && style.box_.line_clamp.is_some();
    if style.box_.webkit_box && !legacy_clamp && !vertical_clamp
        && !style.box_.list_item
        && matches!(style.box_.display, Display::Block | Display::InlineBlock)
    {
        let display = style.box_.display;
        style.box_.normal_flow_display = Some(display);
        style.box_.display = if display == Display::Block { Display::Flex } else { Display::InlineFlex };
        let direction = match (style.box_.webkit_box_orient_vertical, style.box_.webkit_box_reverse) {
            (false, false) => crate::types::FlexDirection::Row,
            (false, true) => crate::types::FlexDirection::RowReverse,
            (true, false) => crate::types::FlexDirection::Column,
            (true, true) => crate::types::FlexDirection::ColumnReverse,
        };
        let (align, pack) = (style.box_.webkit_box_align, style.box_.webkit_box_pack);
        crate::set_if_changed!(style.layout.flex_direction, direction);
        crate::set_if_changed!(style.layout.flex_wrap, crate::types::FlexWrap::Nowrap);
        crate::set_if_changed!(style.layout.align_items, align);
        crate::set_if_changed!(style.layout.justify_content, pack);
        crate::set_if_changed!(style.layout.align_safety, 0);
    }
    if parent.is_some_and(|parent| parent.box_.webkit_box && !parent.box_.webkit_legacy_clamp
        && matches!(parent.box_.display, Display::Flex | Display::InlineFlex))
    {
        let flex = style.box_.webkit_box_flex;
        crate::set_if_changed!(style.layout.flex_grow, flex);
        crate::set_if_changed!(style.layout.flex_shrink, flex);
        crate::set_if_changed!(style.layout.flex_basis, CssLength::Auto);
        crate::set_if_changed!(style.layout.align_self, crate::types::AlignSelf::Auto);
    }
    let out_of_flow = !matches!(style.box_.float, Float::None)
        || matches!(style.box_.position, Position::Absolute | Position::Fixed);
    if out_of_flow {
        blockify_out_of_flow(style);
    } else if parent.is_some_and(|parent| is_ruby_box_style(parent) || parent.rare().ruby_inline_context) {
        inlinify_ruby_child(style);
    }
    if !out_of_flow && style.box_.display == Display::Inline && style.text.writing_mode != style.box_parent_writing_mode {
        style.box_.normal_flow_display = Some(Display::Inline);
        style.box_.display = Display::InlineBlock;
    }
    // A `display: contents` element generates no box: its children are the
    // ruby box's children (css-display-3 §2.5; WPT css-ruby `root-ruby`).
    let ruby_inline_context = matches!(style.box_.display, Display::Inline | Display::Contents)
        && style.box_.ruby_part == RubyPart::None
        && !out_of_flow
        && parent.is_some_and(|parent| is_ruby_box_style(parent) || parent.rare().ruby_inline_context);
    if style.rare().ruby_inline_context != ruby_inline_context {
        style.rare_mut().ruby_inline_context = ruby_inline_context;
    }
    // css-ruby-1 §3: margins, padding and borders do not apply to ruby base
    // and annotation containers (WPT `ruby-box-model-001`).
    if style.box_.display == Display::Inline
        && matches!(style.box_.ruby_part, RubyPart::BaseContainer | RubyPart::TextContainer)
    {
        let zero = |length: &CssLength| matches!(length, CssLength::Zero) || *length == CssLength::Px(0.0);
        let spacing = &style.spacing;
        if ![&spacing.margin_top, &spacing.margin_right, &spacing.margin_bottom, &spacing.margin_left,
            &spacing.padding_top, &spacing.padding_right, &spacing.padding_bottom, &spacing.padding_left]
            .into_iter().all(zero)
        {
            style.spacing.margin_top = CssLength::Zero; style.spacing.margin_right = CssLength::Zero;
            style.spacing.margin_bottom = CssLength::Zero; style.spacing.margin_left = CssLength::Zero;
            style.spacing.padding_top = CssLength::Zero; style.spacing.padding_right = CssLength::Zero;
            style.spacing.padding_bottom = CssLength::Zero; style.spacing.padding_left = CssLength::Zero;
        }
        let border = &style.border;
        if [border.border_top_style, border.border_right_style, border.border_bottom_style, border.border_left_style]
            .iter().any(|style| *style != BorderStyle::None)
        {
            style.border.border_top_style = BorderStyle::None; style.border.border_right_style = BorderStyle::None;
            style.border.border_bottom_style = BorderStyle::None; style.border.border_left_style = BorderStyle::None;
        }
    }
}

/// css-ui-4 §7.2 appearance-disabling properties: the background and border
/// longhands (and their shorthands and logical forms), except
/// `background-repeat`, `background-blend-mode`, `border-collapse` and
/// `border-spacing`.
pub(crate) fn is_appearance_disabling_property(name: &str) -> bool {
    (name.starts_with("background") || name.starts_with("border"))
        && !matches!(name, "background-repeat" | "background-repeat-x" | "background-repeat-y"
            | "background-blend-mode" | "border-collapse" | "border-spacing" | "border-shape")
}

/// The last word a declaration block has on widget fallback, in source
/// order: `Some(true)` when it sets an appearance-disabling property (or
/// `all`), `Some(false)` when it rolls one back to the UA value with
/// `revert`/`revert-layer` (so `all: revert` after `background-color: red`
/// keeps native appearance, WPT `appearance-revert-001`), `None` otherwise.
pub(crate) fn appearance_disabling_effect(declarations: &Declarations) -> Option<bool> {
    let mut effect = None;
    for (name, value) in declarations.iter() {
        if name != "all" && !is_appearance_disabling_property(name) { continue; }
        let keyword = super::rule::css_wide_keyword(value).unwrap_or_else(|| value.trim());
        effect = Some(!(keyword.eq_ignore_ascii_case("revert") || keyword.eq_ignore_ascii_case("revert-layer")));
    }
    effect
}

/// The widgets whose native appearance falls back to primitive rendering when
/// author CSS restyles them (css-ui-4 §7.2, HTML §15.5 "widgets"): buttons,
/// text fields, colour wells, textareas, list boxes, meters and progress
/// bars. Checkboxes, radios and range sliders keep native appearance (the
/// WPT `compute-kind-widget-fallback-*` references agree with Chrome). A
/// drop-down `<select>` devolves to `menulist-button`, which keeps its arrow
/// and paints as `auto` here, so it is left out.
pub(crate) fn devolvable_widget(node: &WebCore) -> bool {
    match node.tag.as_str() {
        "button" | "textarea" | "meter" | "progress" => true,
        "select" => crate::html::forms::is_list_box(node),
        "input" => {
            let kind = crate::html::forms::normalized_input_type(
                node.attributes.get("type").map_or("", String::as_str));
            matches!(kind, "button" | "submit" | "reset" | "color")
                || crate::types::is_text_input(node)
        }
        _ => false,
    }
}


/// Blink's `LayoutTheme::AdjustCheckboxStyle`/`AdjustRadioStyle`: a themed
/// checkbox or radio honours neither padding nor border, and its computed
/// style says so (Chrome reports `0px` padding and `none` borders).
pub(crate) fn adjust_themed_toggle_style(style: &mut ComputedStyle, node: &WebCore) {
    if node.tag != "input" || style.appearance == "none"
        || !matches!(crate::html::forms::normalized_input_type(
            node.attributes.get("type").map_or("", String::as_str)), "checkbox" | "radio")
    {
        return;
    }
    let initial = CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX);
    style.spacing.padding_top = CssLength::Zero; style.spacing.padding_right = CssLength::Zero;
    style.spacing.padding_bottom = CssLength::Zero; style.spacing.padding_left = CssLength::Zero;
    style.border.border_top_width = initial.clone(); style.border.border_right_width = initial.clone();
    style.border.border_bottom_width = initial.clone(); style.border.border_left_width = initial;
    style.border.border_top_style = BorderStyle::None; style.border.border_right_style = BorderStyle::None;
    style.border.border_bottom_style = BorderStyle::None; style.border.border_left_style = BorderStyle::None;
}

/// A ruby container (`ruby` or `block ruby`) or an internal ruby box
/// (`rb`, `rt`, `rbc`, `rtc` and their `display` keywords).
fn is_ruby_box_style(style: &ComputedStyle) -> bool {
    matches!(style.box_.display, Display::Ruby | Display::RubyText)
        || style.is_block_ruby()
        || (style.box_.display == Display::Inline && style.box_.ruby_part != RubyPart::None)
}

/// css-ruby-1 §2.2.1 (css-display-3 §2.7 inlinify): an in-flow block-level
/// box directly inside a ruby container or internal ruby box becomes
/// inline-level, keeping its inner display type, and computes so
/// (`block` → `inline-block`, `flex` → `inline-flex`, `block ruby` →
/// `ruby`; WPT `ruby-inlinize-blocks-001/002/005`, `block-ruby-002`).
fn inlinify_ruby_child(style: &mut ComputedStyle) {
    let display = style.box_.display;
    let inline = match display {
        Display::Block if style.box_.block_ruby => Display::Ruby,
        Display::Block | Display::FlowRoot if !style.box_.list_item => Display::InlineBlock,
        Display::Flex => Display::InlineFlex,
        Display::Grid => Display::InlineGrid,
        // Tables stay block-level: WPT `ruby-layout-internal-boxes` lays a
        // table (and an anonymous one around table parts) inside an `rb`
        // out as it would inside a `span` in the `rb`, which conflicts with
        // `ruby-inlinize-blocks-003` (an inline table around table cells).
        _ => return,
    };
    style.box_.normal_flow_display = Some(display);
    style.box_.display = inline;
}

fn blockify_out_of_flow(style: &mut ComputedStyle) {
    let display = style.box_.display;
    style.box_.normal_flow_display.get_or_insert(display);
    style.box_.display = match style.box_.display {
        // css-display-3 §2.7: blockifying keeps the inner type and the
        // `list-item` keyword, so `inline list-item` becomes `list-item`,
        // `inline flow-root list-item` `flow-root list-item` (Chrome 155
        // agrees) and `ruby` `block ruby`.
        Display::Inline if style.box_.list_item => Display::ListItem,
        Display::InlineBlock if style.box_.list_item => Display::FlowRoot,
        Display::Ruby => { style.box_.block_ruby = true; Display::Block }
        Display::Inline | Display::InlineBlock => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        Display::TableRow
        | Display::TableCell
        | Display::TableHeaderCell
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableColumn
        | Display::TableColumnGroup
        | Display::TableCaption
        | Display::RubyText => Display::Block,
        other => other,
    };
}

fn blockify_flex_or_grid_item(style: &mut ComputedStyle) {
    style.is_flex_or_grid_item = !matches!(style.box_.display, Display::None | Display::Contents)
        && !matches!(style.box_.position, Position::Absolute | Position::Fixed);
    blockify_item_display(style);
}

/// css-display-3 §2.7: the blockified display of a flex/grid item or of a
/// `layout()` box's child.
fn blockify_item_display(style: &mut ComputedStyle) {
    let display = match style.box_.display {
        Display::Inline if style.box_.list_item => Display::ListItem,
        Display::InlineBlock if style.box_.list_item => Display::FlowRoot,
        Display::Ruby => {
            crate::set_if_changed!(style.box_.block_ruby, true);
            Display::Block
        }
        Display::Inline | Display::InlineBlock => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        Display::TableRow
        | Display::TableCell
        | Display::TableHeaderCell
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableColumn
        | Display::TableColumnGroup
        | Display::TableCaption
        | Display::RubyText => Display::Block,
        other => other,
    };
    crate::set_if_changed!(style.box_.display, display);
}

/// A style the child blockification rule writes through: a style being
/// built, or a shared one, cloned only when the rule applies.
trait BlockifyTarget {
    fn style_mut(&mut self) -> &mut ComputedStyle;
}

impl BlockifyTarget for ComputedStyle {
    #[inline]
    fn style_mut(&mut self) -> &mut ComputedStyle { self }
}

impl BlockifyTarget for std::sync::Arc<ComputedStyle> {
    #[inline]
    fn style_mut(&mut self) -> &mut ComputedStyle { std::sync::Arc::make_mut(self) }
}

#[inline]
fn flex_or_grid_container(parent: &ComputedStyle) -> bool {
    matches!(parent.box_.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid)
}

/// css-layout-api-1 §3.1: a `layout()` box (computed display, registered
/// or not; Chrome's `BlockifiesChildren` keys on the display too).
#[inline]
fn layout_api_container(parent: &ComputedStyle) -> bool {
    parent.rare.as_deref().is_some_and(|rare| rare.layout_name != 0)
}

/// Whether a box with style `parent` blockifies its in-flow children: a
/// flex or grid container (css-display-3 §2.7) or a `layout()` box
/// (css-layout-api-1 §3.1).
#[inline]
fn blockifies_children(parent: &ComputedStyle) -> bool {
    flex_or_grid_container(parent) || layout_api_container(parent)
}

/// The child blockification rule, in one place: every cascade path calls
/// it with the child's parent style. Children of a flex/grid container
/// become flex/grid items; children of a `layout()` box are blockified
/// only (they are not flex/grid items).
#[inline]
fn blockify_for_parent(parent: &ComputedStyle, style: &mut impl BlockifyTarget) {
    if flex_or_grid_container(parent) {
        blockify_flex_or_grid_item(style.style_mut());
    } else if layout_api_container(parent) {
        blockify_item_display(style.style_mut());
    }
}

fn generated_content_has_style_containment(node: &crate::types::WebCore) -> bool {
    let style = &node.style;
    if matches!(style.box_.display, Display::None | Display::Contents) {
        return false;
    }
    if style.box_.contain_style {
        return true;
    }
    // css-anchor-position-2: an anchored query container has style containment.
    if style.rare().container_anchored {
        return true;
    }
    // Content visibility forces used containment only where size containment applies.
    style.box_.content_visibility != crate::types::ContentVisibility::Visible
        && node.content_visibility_applies()
}

#[derive(Clone)]
enum EffectiveQuoteSystem<'a> {
    Automatic(Option<&'a str>),
    None,
    Pairs(std::sync::Arc<[String]>),
}

impl<'a> EffectiveQuoteSystem<'a> {
    fn resolve(quotes: &CssQuotes, parent: Option<&Self>, automatic_language: Option<&'a str>) -> Self {
        match quotes {
            CssQuotes::Auto => Self::Automatic(automatic_language),
            CssQuotes::None => Self::None,
            CssQuotes::MatchParent => parent.cloned().unwrap_or(Self::Automatic(automatic_language)),
            CssQuotes::Pairs(pairs) => Self::Pairs(pairs.clone()),
        }
    }

    fn pairs(&self) -> &[String] {
        match self {
            Self::Automatic(language) => super::quote_locale::automatic_quotes(*language),
            Self::None => &[],
            Self::Pairs(pairs) => pairs,
        }
    }
}

/// Counters and quotes follow document order independently of style matching.
/// Clean siblings can change when an earlier element's counter operations change.
pub(crate) fn resolve_document_generated_content(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
) {
    // Every cascade path finishes here, so the root's used writing mode is
    // refreshed from the body after each one.
    super::root_writing::propagate_body_writing_mode(root);
    let _profile = crate::profile::is_enabled()
        .then(|| crate::profile::span(crate::profile::Phase::CascadeGeneratedContent));
    let automatic = document_has_automatic_counters(root);
    let initial_values = if automatic {
        replay_document_generated_content(root, stylesheet, Vec::new(), true, None)
    } else {
        Vec::new()
    };
    replay_document_generated_content(root, stylesheet, initial_values, false, None);
}

pub(crate) type PageCounterValues = HashMap<String, Vec<i32>>;

fn document_has_automatic_counters(root: &crate::types::WebCore) -> bool {
    let mut pending = vec![root];
    let mut automatic = false;
    while let Some(node) = pending.pop() {
        if node.style.box_.display == Display::None {
            continue;
        }
        automatic = std::iter::once(&*node.style)
            .chain(node.style.before_style.as_deref())
            .chain(node.style.after_style.as_deref())
            .chain(node.style.marker_style.as_deref())
            .any(|style| {
                style
                    .counter_reset
                    .iter()
                    .any(|reset| reset.value.is_none() && !reset.html_list_start)
            });
        if automatic {
            break;
        }
        if node.has_css_replacement_image() { continue; }
        pending.extend(node.children.iter());
        if let Some(shadow) = &node.shadow_root {
            pending.extend(shadow.children.iter());
        }
    }
    automatic
}

struct PageCounterSamples {
    points: HashMap<(u32, bool), Vec<usize>>,
    values: Vec<PageCounterValues>,
}

impl PageCounterSamples {
    fn record(&mut self, node: u32, leaving: bool, values: &PageCounterValues) {
        if let Some(indices) = self.points.remove(&(node, leaving)) {
            for index in indices {
                self.values[index].clone_from(values);
            }
        }
    }
}

/// Sample the ordinary counter stacks at layout-selected document positions.
/// A false phase is before an element; a true phase is inside it at its end.
pub(crate) fn sample_page_counters(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    positions: &[Option<(u32, bool)>],
) -> Vec<PageCounterValues> {
    let mut snapshots = PageCounterSamples {
        points: HashMap::new(),
        values: vec![HashMap::new(); positions.len()],
    };
    for (index, position) in positions.iter().enumerate() {
        if let Some(position) = position {
            snapshots.points.entry(*position).or_default().push(index);
        }
    }
    let initial_values = if document_has_automatic_counters(root) {
        replay_document_generated_content(root, stylesheet, Vec::new(), true, None)
    } else {
        Vec::new()
    };
    replay_document_generated_content(root, stylesheet, initial_values, false, Some(&mut snapshots));
    snapshots.values
}

fn replay_document_generated_content(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    initial_values: Vec<i32>,
    collecting: bool,
    mut snapshots: Option<&mut PageCounterSamples>,
) -> Vec<i32> {
    let emit_content = !collecting && snapshots.is_none();
    fn html_list_initial(node: &crate::types::WebCore) -> Option<i32> {
        if !node
            .style
            .counter_reset
            .iter()
            .any(|reset| reset.html_list_start)
        {
            return None;
        }
        let mut count = 0i32;
        let mut pending: Vec<_> = if node.has_css_replacement_image() { Vec::new() }
            else { node.children.iter().collect() };
        while let Some(child) = pending.pop() {
            if child.style.box_.display == Display::None {
                continue;
            }
            if matches!(child.tag.as_str(), "ol" | "ul" | "menu") {
                continue;
            }
            if child.tag == "li" {
                count = count.saturating_add(1);
            }
            // css-contain-2 §3.2: items inside a style-containment boundary
            // increment a contained `list-item` instance, not this list's
            // (WPT contain-style-ol-ordinal-reversed).
            if generated_content_has_style_containment(child) { continue; }
            if !child.has_css_replacement_image() { pending.extend(child.children.iter()); }
        }
        // The shared counter machinery decrements before painting the first item.
        Some(count.saturating_add(1))
    }
    fn dirty(layout: &mut crate::types::LayoutBox, descendants: &mut bool) {
        layout.layout_dirty = true;
        layout.intrinsic_dirty = true;
        layout.paint_dirty = true;
        layout.line_cache.clear();
        layout.cached_intrinsic_w.set(f32::NAN);
        *descendants = true;
    }
    fn expand(
        owner: &mut std::sync::Arc<ComputedStyle>,
        pseudo: &str,
        language: Option<&str>,
        parent_quotes: &EffectiveQuoteSystem<'_>,
        depth: &mut usize,
        counters: &mut CounterState,
        stylesheet: &Stylesheet,
        emit_content: bool,
    ) -> bool {
        let style = match pseudo {
            "::before" => owner.before_style.as_deref(),
            "::after" => owner.after_style.as_deref(),
            _ => owner.marker_style.as_deref(),
        };
        let Some(style) = style else {
            return false;
        };
        if style.box_.display == Display::None {
            return false;
        }
        if pseudo == "::marker" { counters.apply_marker(style); } else { counters.apply_element(style); }
        if !emit_content {
            return false;
        }
        if style.rare().content_template.is_empty() {
            return false;
        }
        let quotes = EffectiveQuoteSystem::resolve(&style.rare().quotes, Some(parent_quotes), language);
        let rendered = with_disclosure_context(style, || render_counter_parts(
            &style.rare().content_template,
            Some(quotes.pairs()),
            depth,
            &counters.values,
            stylesheet,
            &mut counters.styles,
        ));
        let text = resolved_parts_text(&rendered);
        let image_parts = retained_counter_image_parts(rendered);
        {
            let current = match pseudo {
                "::before" => &owner.before_content,
                "::after" => &owner.after_content,
                _ => &owner.marker_content,
            };
            if *current == text && style.rare().resolved_counter_parts == image_parts {
                return false;
            }
            let style = std::sync::Arc::make_mut(owner);
            let pseudo_style = match pseudo {
                "::before" => style.before_style.as_mut().map(std::sync::Arc::make_mut),
                "::after" => style.after_style.as_mut().map(std::sync::Arc::make_mut),
                _ => style.marker_style.as_mut().map(std::sync::Arc::make_mut),
            };
            if let Some(pseudo_style) = pseudo_style {
                pseudo_style.rare_mut().resolved_counter_parts = image_parts;
            }
            match pseudo {
                "::before" => style.before_content = text,
                "::after" => style.after_content = text,
                _ => style.marker_content = text,
            }
        }
        true
    }
    fn anonymous(node: &crate::types::WebCore) -> bool {
        matches!(
            node.tag.as_str(),
            "anonymous-block" | "anonymous-table" | "anonymous-table-row" | "anonymous-table-cell"
        )
    }
    fn materialized_pseudos(node: &crate::types::WebCore) -> (bool, bool) {
        let mut found = (false, false);
        if node.style.before_style.is_none() && node.style.after_style.is_none() {
            return found;
        }
        let mut pending: Vec<_> = node.children.iter().collect();
        while let Some(child) = pending.pop() {
            match child.tag.as_str() {
                "::before" => found.0 = true,
                "::after" => found.1 = true,
                _ if anonymous(child) => pending.extend(child.children.iter()),
                _ => {}
            }
        }
        found
    }
    // Each visit carries the stylesheet of its tree scope: counter-style
    // names resolve in the scope of the declaration naming them
    // (css-scoping-1 §3.5), so a shadow tree's markers use its own sheet,
    // whose `enclosing_counter_styles` lead outward.
    enum Visit<'a> {
        Enter(&'a mut crate::types::WebCore, Option<&'a str>, Option<EffectiveQuoteSystem<'a>>, &'a Stylesheet),
        Exit {
            node_id: u32,
            style: &'a mut std::sync::Arc<ComputedStyle>,
            layout: &'a mut crate::types::LayoutBox,
            descendants: &'a mut bool,
            materialized_after: bool,
            revision: usize,
            contained_depth: Option<usize>,
            anonymous: bool,
            language: Option<&'a str>,
            quotes: Option<EffectiveQuoteSystem<'a>>,
            stylesheet: &'a Stylesheet,
        },
    }
    // Elements with no `lang` take the pragma-set default language.
    let document_language = root.namespaces.document_language().map(str::to_owned);
    let mut work = vec![Visit::Enter(root, document_language.as_deref(), None, stylesheet)];
    let mut depth = 0;
    let mut revision = 0;
    let mut counters = CounterState {
        collecting,
        initial_values,
        ..CounterState::default()
    };
    // Counters and quotes follow the flat tree (css-lists-3 §4.5,
    // css-scoping-1 §2.1): a host's light children are visited in place of
    // the slot they are assigned to (`types/slots.rs` `assigned_slot`), in
    // tree order, with their own tree's sheet and language. Keyed by slot id.
    let mut slotted: HashMap<u32, Vec<(&mut crate::types::WebCore, Option<&str>, &Stylesheet)>> = HashMap::new();
    while let Some(visit) = work.pop() {
        match visit {
            Visit::Enter(node, parent_language, parent_quotes, stylesheet) => {
                let node_id = node.node_id;
                if let Some(snapshots) = snapshots.as_deref_mut() {
                    snapshots.record(node_id, false, &counters.values);
                }
                if node.style.box_.display == Display::None {
                    continue;
                }
                if node.tag == "::marker" { continue; }
                if matches!(node.tag.as_str(), "::before" | "::after") {
                    counters.apply_element(&node.style);
                    let template = &node.style.rare().content_template;
                    if emit_content && !template.is_empty() {
                        let quotes = EffectiveQuoteSystem::resolve(&node.style.rare().quotes,
                            parent_quotes.as_ref(), parent_language);
                        let rendered = with_disclosure_context(&node.style, || render_counter_parts(
                            template,
                            Some(quotes.pairs()),
                            &mut depth,
                            &counters.values,
                            stylesheet,
                            &mut counters.styles,
                        ));
                        let text = resolved_parts_text(&rendered);
                        let image_parts = retained_counter_image_parts(rendered.clone());
                        if image_parts != node.style.rare().resolved_counter_parts {
                            let previous = std::mem::take(&mut node.children);
                            node.children = generated_content_children(&rendered, &node.style, &previous);
                            node.text.clear();
                            std::sync::Arc::make_mut(&mut node.style).rare_mut().resolved_counter_parts = image_parts;
                            dirty(&mut node.layout, &mut node.has_dirty_layout_descendant);
                            revision += 1;
                            continue;
                        }
                        if !image_parts.is_empty() { continue; }
                        // Materialized image/gradient parts: the text parts are
                        // children beside them, so the pseudo keeps no text of its
                        // own (inline layout skips the children of a pseudo whose
                        // generated text is set) and each text child takes its own
                        // resolved part.
                        if !node.children.is_empty() && parts_have_images(&node.style.rare().content_template) {
                            let previous = std::mem::take(&mut node.children);
                            let children = generated_content_children(&rendered, &node.style, &previous);
                            let same = children.len() == previous.len()
                                && children.iter().zip(&previous).all(|(new, old)| new.tag == old.tag
                                    && new.text == old.text && new.attributes == old.attributes
                                    && new.style == old.style);
                            node.children = if same { previous } else { children };
                            if !same || !node.text.is_empty() {
                                node.text.clear();
                                dirty(&mut node.layout, &mut node.has_dirty_layout_descendant);
                                revision += 1;
                            }
                            continue;
                        }
                        // Flex/grid pseudo-elements own an anonymous text item.
                        let target = if node.text.is_empty()
                            && node.children.first().is_some_and(|c| c.tag == "#text")
                        {
                            &mut node.children[0]
                        } else {
                            &mut *node
                        };
                        if target.text != text {
                            target.text = text;
                            dirty(&mut target.layout, &mut target.has_dirty_layout_descendant);
                            dirty(&mut node.layout, &mut node.has_dirty_layout_descendant);
                            revision += 1;
                        }
                    }
                    continue;
                }
                let initial_revision = revision;
                let anonymous = anonymous(node);
                let contents_replaced = node.has_css_replacement_image();
                // An empty language declaration stops inheritance. Anonymous
                // layout wrappers do not introduce a content-language scope.
                let language = if anonymous {
                    parent_language
                } else {
                    super::language::element_language(&node.namespaces, &node.attributes)
                        .or(parent_language)
                };
                // `quotes: auto` takes its marks from the language of the
                // element's parent, for the element and for its own
                // `::before`/`::after`/`::marker` (WPT quotes-030; Chrome 156
                // and Firefox agree): a `<q lang=ja>` inside English text gets
                // English marks. The root has no parent and takes its own.
                let quote_language = if parent_quotes.is_none() { language } else { parent_language };
                let quotes = if anonymous { parent_quotes.clone() } else {
                    Some(EffectiveQuoteSystem::resolve(&node.style.rare().quotes,
                        parent_quotes.as_ref(), quote_language))
                };
                let (materialized_before, materialized_after) = if contents_replaced {
                    (true, true)
                } else if anonymous {
                    (false, false)
                } else {
                    materialized_pseudos(node)
                };
                if !anonymous {
                    counters.apply_element_with_list_start(&node.style, html_list_initial(node));
                }
                if emit_content && !anonymous && node.style.is_list_item() {
                    let value = counters
                        .values
                        .get("list-item")
                        .and_then(|v| v.last())
                        .copied()
                        .unwrap_or(0);
                    let marker = resolve_list_style_marker_parts(stylesheet, &node.style, value, &mut counters.styles);
                    let changed = publish_counter_marker(&mut node.style, marker);
                    if node.style.list_index != value {
                        std::sync::Arc::make_mut(&mut node.style).list_index = value;
                        revision += 1;
                    } else if changed { revision += 1; }
                }
                let contained_depth = (!anonymous
                    && generated_content_has_style_containment(node))
                    .then_some(depth);
                if !anonymous {
                    counters.enter_children();
                }
                if contained_depth.is_some() {
                    counters.enter_containment();
                }
                if !anonymous {
                    revision += usize::from(expand(
                        &mut node.style,
                        "::marker",
                        quote_language,
                        quotes.as_ref().unwrap(),
                        &mut depth,
                        &mut counters,
                        stylesheet,
                        emit_content,
                    ));
                }
                if !anonymous && !materialized_before {
                    revision += usize::from(expand(
                        &mut node.style,
                        "::before",
                        quote_language,
                        quotes.as_ref().unwrap(),
                        &mut depth,
                        &mut counters,
                        stylesheet,
                        emit_content,
                    ));
                }
                drop(quotes);
                if emit_content && !anonymous {
                    revision += usize::from(sync_inside_text_marker(node));
                }
                let language = if anonymous {
                    parent_language
                } else {
                    super::language::element_language(&node.namespaces, &node.attributes)
                        .or(parent_language)
                };
                let quote_language = if parent_quotes.is_none() { language } else { parent_language };
                let quotes = if anonymous { parent_quotes } else {
                    Some(EffectiveQuoteSystem::resolve(&node.style.rare().quotes,
                        parent_quotes.as_ref(), quote_language))
                };
                let base = work.len();
                let mut before_shadow = None;
                // A slot showing assigned nodes stands for them; its own
                // children (fallback, or the last layout's projected
                // copies) are not in the flat tree.
                let assigned = if node.tag == "slot" { slotted.remove(&node.node_id) } else { None };
                // One assignment walk per host (`types/slots.rs`), by child
                // index, manual assignment included.
                let assignment = match node.shadow_root.as_deref() {
                    Some(shadow) if !contents_replaced =>
                        crate::types::slots::slot_assignment(shadow, &node.children),
                    _ => Vec::new(),
                };
                if !contents_replaced {
                    let host = node.shadow_root.is_some();
                    // A host's children by index (pseudo boxes as `None`),
                    // handed to their slots below.
                    let mut light: Vec<Option<&mut crate::types::WebCore>> = Vec::new();
                    for child in node.children.iter_mut().rev() {
                        let pseudo = matches!(child.tag.as_str(), "::before" | "::after");
                        let child_language = if pseudo { quote_language } else { language };
                        if (host || assigned.is_some()) && child.tag == "::before" {
                            before_shadow = Some(child);
                            light.push(None);
                        } else if (!host && assigned.is_none()) || child.tag == "::after" {
                            work.push(Visit::Enter(child, child_language, quotes.clone(), stylesheet));
                            light.push(None);
                        } else if host {
                            light.push((!pseudo).then_some(child));
                        }
                    }
                    if host {
                        light.reverse();
                        for (slot, indices) in assignment {
                            // Reverse order, so pushing in this order visits
                            // them in the slot's order.
                            let nodes = indices.iter().rev().filter_map(|&index| light.get_mut(index).and_then(Option::take))
                                .map(|child| (child, language, stylesheet)).collect();
                            slotted.insert(slot, nodes);
                        }
                    }
                }
                for (child, child_language, child_sheet) in assigned.into_iter().flatten() {
                    work.push(Visit::Enter(child, child_language, quotes.clone(), child_sheet));
                }
                if let Some(shadow) = node.shadow_root.as_deref_mut() && !contents_replaced {
                    let crate::types::ShadowRoot { children, stylesheet: shadow_sheet, .. } = shadow;
                    for child in children.iter_mut().rev() {
                        work.push(Visit::Enter(child, language, quotes.clone(), shadow_sheet));
                    }
                }
                if let Some(before) = before_shadow {
                    work.push(Visit::Enter(before, quote_language, quotes.clone(), stylesheet));
                }
                // Keep the owner's exit below its children without retaining a
                // recursive stack frame or borrowing the whole owner twice.
                work.insert(
                    base,
                    Visit::Exit {
                        node_id,
                        style: &mut node.style,
                        layout: &mut node.layout,
                        descendants: &mut node.has_dirty_layout_descendant,
                        materialized_after,
                        revision: initial_revision,
                        contained_depth,
                        anonymous,
                        language: quote_language,
                        quotes,
                        stylesheet,
                    },
                );
            }
            Visit::Exit {
                node_id,
                style,
                layout,
                descendants,
                materialized_after,
                revision: initial_revision,
                contained_depth,
                anonymous,
                language,
                quotes,
                stylesheet,
            } => {
                if let Some(snapshots) = snapshots.as_deref_mut() {
                    snapshots.record(node_id, true, &counters.values);
                }
                if !anonymous {
                    if !materialized_after {
                        revision += usize::from(expand(
                            style,
                            "::after",
                            language,
                            quotes.as_ref().unwrap(),
                            &mut depth,
                            &mut counters,
                            stylesheet,
                            emit_content,
                        ));
                    }
                    counters.exit_children();
                }
                if let Some(entry_depth) = contained_depth {
                    depth = entry_depth;
                    counters.exit_containment();
                }
                if revision != initial_revision {
                    dirty(layout, descendants);
                }
            }
        }
    }
    counters
        .automatic
        .iter()
        .map(|initial| {
            initial
                .total
                .saturating_add(initial.last_increment_negated)
                .clamp(i32::MIN as i64, i32::MAX as i64) as i32
        })
        .collect()
}

#[cfg(test)]
fn resolve_generated_content(
    text: &str,
    attrs: &crate::dom::attrs::AttrMap,
    style: &mut ComputedStyle,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
) -> String {
    resolve_generated_content_with_resolver(text, attrs, style, counters, stylesheet,
        &mut CounterStyleResolver::default())
}

fn resolve_generated_content_with_resolver(
    text: &str,
    attrs: &crate::dom::attrs::AttrMap,
    style: &mut ComputedStyle,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
    resolver: &mut CounterStyleResolver,
) -> String {
    let parts = parse_content_parts(text, Some(attrs));
    let rendered = with_disclosure_context(style, ||
        render_counter_parts(&parts, style.rare().quotes.pairs(), &mut 0, counters, stylesheet, resolver));
    let resolved = resolved_parts_text(&rendered);
    style.rare_mut().resolved_counter_parts = retained_counter_image_parts(rendered);
    if parts.iter().any(|part| match part {
        crate::types::GeneratedContentPart::Quote { .. } => true,
        crate::types::GeneratedContentPart::Image(_) | crate::types::GeneratedContentPart::Gradient(_)
            | crate::types::GeneratedContentPart::CounterImage(_) => true,
        crate::types::GeneratedContentPart::Text(text) => text.contains('\x01'),
    }) {
        style.rare_mut().content_template = parts;
    }
    resolved
}

/// Generated text for an outer `::part(x)::before`/`::after` `content`
/// value; counter-dependent content keeps its template on the style.
pub(crate) fn prepare_part_generated_content(
    text: &str, attrs: &crate::dom::attrs::AttrMap, style: &mut ComputedStyle,
) -> String {
    prepare_candidate_generated_content(text, attrs, style).unwrap_or_default()
}

fn prepare_candidate_generated_content(
    text: &str, attrs: &crate::dom::attrs::AttrMap, style: &mut ComputedStyle,
) -> Option<String> {
    let parts = parse_content_parts(text, Some(attrs));
    let contextual = parts.iter().any(|part| match part {
        crate::types::GeneratedContentPart::Text(text) => text.contains('\x01'),
        _ => true,
    });
    if contextual {
        style.rare_mut().content_template = parts;
        None
    } else {
        Some(resolved_parts_text(&parts))
    }
}

// These are document-order used outputs, not declarations to evaluate with an
// isolated CounterState. The document replay recomputes them after publication.
fn retain_candidate_used_content(style: &mut ComputedStyle, previous: &ComputedStyle) {
    if style.is_list_item() {
        if style.marker_style.as_deref().is_none_or(|marker|
            marker.rare().content.is_empty() || pseudo_content_value(&marker.rare().content).is_none()) {
            style.marker_content.clone_from(&previous.marker_content);
        }
        if !previous.rare().resolved_counter_parts.is_empty() {
            style.rare_mut().resolved_counter_parts.clone_from(&previous.rare().resolved_counter_parts);
        }
    }
    for (current, old, used, previous_used) in [
        (&mut style.before_style, &previous.before_style, &mut style.before_content, &previous.before_content),
        (&mut style.after_style, &previous.after_style, &mut style.after_content, &previous.after_content),
        (&mut style.marker_style, &previous.marker_style, &mut style.marker_content, &previous.marker_content),
    ] {
        let Some(current) = current else { continue; };
        if current.rare().content_template.is_empty() { continue; }
        used.clone_from(previous_used);
        if let Some(old) = old {
            if current.rare().content_template == old.rare().content_template
                && !old.rare().resolved_counter_parts.is_empty() {
                std::sync::Arc::make_mut(current).rare_mut().resolved_counter_parts
                    .clone_from(&old.rare().resolved_counter_parts);
            }
        }
    }
}

fn render_counter_parts(
    template: &[crate::types::GeneratedContentPart],
    quotes: Option<&[String]>,
    depth: &mut usize,
    counters: &HashMap<String, Vec<i32>>,
    stylesheet: &Stylesheet,
    resolver: &mut CounterStyleResolver,
) -> Vec<crate::types::GeneratedContentPart> {
    let mut out = Vec::new();
    for part in template {
        match part {
            crate::types::GeneratedContentPart::Text(text) if text.contains('\x01') => {
                super::apply::append_generated_parts(&mut out, resolve_styled_counter_parts(text, counters, stylesheet, resolver));
            }
            crate::types::GeneratedContentPart::Text(text) => super::apply::append_generated_text(&mut out, text),
            crate::types::GeneratedContentPart::Image(_) | crate::types::GeneratedContentPart::Gradient(_)
                | crate::types::GeneratedContentPart::CounterImage(_) => out.push(part.clone()),
            crate::types::GeneratedContentPart::Quote { .. } => {
                super::apply::append_generated_text(&mut out, &render_content_parts(
                    std::slice::from_ref(part),
                    quotes,
                    depth,
                ));
            }
        }
    }
    out
}

#[cfg(test)]
fn generated_pseudo_may_have_content(
    matched: &[(u32, usize, Option<u32>)],
    rules: &[CssRule],
) -> bool {
    matched.iter().any(|(_, index, _)| generated_pseudo_rule_may_have_content(&rules[*index]))
}

fn generated_pseudo_rule_may_have_content(rule: &CssRule) -> bool {
    #[cfg(test)]
    rule_plan::record_pseudo_content_work(0);
    rule.declarations.contains_key("content")
            || rule.important_declarations.contains_key("content")
            || rule.declarations.contains_key("all")
            || rule.important_declarations.contains_key("all")
            || rule.compiled_decls.iter().chain(&rule.compiled_important)
                .any(|(id, _)| {
                    #[cfg(test)]
                    rule_plan::record_pseudo_content_work(1);
                    *id == properties::PropertyId::Content
                })
}

#[cfg(test)]
fn build_generated_pseudo_style(
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    base: &ComputedStyle,
    vars: &crate::types::var_map::VarMap,
    attrs: &crate::dom::attrs::AttrMap,
    rules: &[CssRule],
    registration_context: &PseudoRegistrationContext<'_>,
    plans: &mut rule_plan::RulePlanCache,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    // Universal pseudo resets do not generate a box. Keep any authored
    // content or all/reset declaration on the existing cascade path.
    if !plans.generated_pseudo_may_have_content(matched, rules) {
        return None;
    }
    build_prepared_pseudo_style(matched, base, vars, attrs, rules, false, registration_context, plans)
}

pub(crate) struct PseudoRegistrationContext<'a> {
    registrations: &'a super::PropertyRegistrations,
    values: super::registered_properties::RegisteredValueContext,
}

#[cfg(test)]
pub(crate) fn build_pseudo_style_shared(
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    base: &ComputedStyle,
    vars: &crate::types::var_map::VarMap,
    attrs: &crate::dom::attrs::AttrMap,
    rules: &[CssRule],
    registration_context: &PseudoRegistrationContext<'_>,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    build_pseudo_style_with_content_source(matched, base, vars, attrs, rules, false, registration_context, None)
}

/// A view transition pseudo-element's style (css-view-transitions-1 §3)
/// through the pseudo-element cascade: `matched` are the rules
/// `css::view_transition` matched for it in `rules`, and it inherits from
/// `parent`, its parent in the pseudo-element tree (the root element for
/// `::view-transition`). `None` when nothing matched.
pub(crate) fn view_transition_pseudo_style(
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    parent: &ComputedStyle,
    rules: &[CssRule],
    sheet: &Stylesheet,
    root_font_px: f32,
    viewport: (f32, f32),
) -> Option<Box<ComputedStyle>> {
    let context = PseudoRegistrationContext {
        registrations: &sheet.registered_properties,
        values: super::registered_properties::RegisteredValueContext {
            font: parent.font_size_px(root_font_px, root_font_px), root_font: root_font_px,
            width: viewport.0, height: viewport.1, query: Default::default(), color: parent.text.color,
            axes: ViewportAxes::from(parent.text.writing_mode),
        },
    };
    build_pseudo_style_with_content_source_impl(matched, parent, &parent.custom_props,
        Some(&parent.custom_props), rules, false, &context, None, None).map(|(_, style)| style)
}

#[cfg(test)]
fn build_prepared_pseudo_style(
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    base: &ComputedStyle,
    vars: &crate::types::var_map::VarMap,
    attrs: &crate::dom::attrs::AttrMap,
    rules: &[CssRule],
    retain_content_source: bool,
    registration_context: &PseudoRegistrationContext<'_>,
    plans: &mut rule_plan::RulePlanCache,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    if matched.is_empty() { return None; }
    let plan = plans.prepare(rules, std::mem::take(matched));
    build_pseudo_style_with_content_source(matched, base, vars, attrs, rules,
        retain_content_source, registration_context, Some(&plan))
}

fn build_generated_pseudo_style_cached(
    matched: &mut Vec<(u32, usize, Option<u32>)>, base: &std::sync::Arc<ComputedStyle>,
    vars: &crate::types::var_map::VarMap, attrs: &crate::dom::attrs::AttrMap, rules: &[CssRule],
    context: &PseudoRegistrationContext<'_>, sharing: &mut ShareCache,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    if !sharing.rule_plans.generated_pseudo_may_have_content(matched, rules) { return None; }
    build_prepared_pseudo_style_cached(matched, base, vars, attrs, rules, false, context, sharing)
}

fn build_prepared_pseudo_style_cached(
    matched: &mut Vec<(u32, usize, Option<u32>)>, base: &std::sync::Arc<ComputedStyle>,
    vars: &crate::types::var_map::VarMap, _attrs: &crate::dom::attrs::AttrMap, rules: &[CssRule],
    retain_content_source: bool, context: &PseudoRegistrationContext<'_>, sharing: &mut ShareCache,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    if matched.is_empty() { return None; }
    let plan = sharing.rule_plans.prepare(rules, std::mem::take(matched));
    build_pseudo_style_with_content_source_impl(matched, base, vars, None, rules,
        retain_content_source, context, Some(&plan), Some((sharing, base)))
}

// Admission only: unfamiliar functions retain the canonical uncached resolver.
fn pseudo_scope_functions_supported(mut value: &str) -> bool {
    // Without `(` there is no function token, and without a quote no string.
    if !value.bytes().any(|byte| matches!(byte, b'(' | b'\'' | b'"')) { return true; }
    while !value.is_empty() {
        // A comment contributes no tokens, so nothing in it reads context.
        if let Some(comment) = value.strip_prefix("/*") {
            value = comment.find("*/").map_or("", |end| &comment[end + 2..]);
            continue;
        }
        if value.starts_with('\'') || value.starts_with('"') {
            let Some((_, consumed)) = super::syntax::string_token(value) else { return false; };
            value = &value[consumed..];
        } else if let Some((name, consumed, function)) = super::syntax::name_token(value) {
            // `light-dark()` reads the colour-scheme context, which the scope key holds.
            if function && !["var", "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch",
                "oklab", "oklch", "color", "color-mix", "light-dark", "calc", "min", "max", "clamp", "round",
                "cubic-bezier", "steps", "translate", "translatex", "translatey", "translatez", "translate3d",
                "scale", "scalex", "scaley", "scalez", "scale3d", "rotate", "rotatex", "rotatey", "rotatez",
                "rotate3d", "skew", "skewx", "skewy", "matrix", "matrix3d", "perspective",
                "blur", "drop-shadow", "brightness", "contrast", "grayscale", "hue-rotate",
                "invert", "opacity", "saturate", "sepia", "linear-gradient", "radial-gradient",
                "conic-gradient", "repeating-linear-gradient", "repeating-radial-gradient",
                "repeating-conic-gradient", "url"]
                .iter().any(|known| name.eq_ignore_ascii_case(known)) { return false; }
            value = &value[consumed..];
        } else {
            value = &value[value.chars().next().unwrap().len_utf8()..];
        }
    }
    true
}

#[cfg(test)]
pub(crate) mod pseudo_scope_reuse_tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    thread_local! {
        static DISABLED: Cell<bool> = const { Cell::new(false) };
        static WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    }
    /// Process-wide switches: parallel subtrees build pseudo styles on worker threads.
    pub(crate) static DISABLED_EVERYWHERE: AtomicBool = AtomicBool::new(false);
    /// Drops the font size and colour from the scope key, so the fixture can
    /// show its equality check failing.
    pub(crate) static KEY_WITHOUT_FONT_AND_COLOR: AtomicBool = AtomicBool::new(false);
    pub(super) fn disabled() -> bool { DISABLED.with(Cell::get) || DISABLED_EVERYWHERE.load(Relaxed) }
    /// Variables whose values refuse pseudo scope reuse.
    pub(crate) fn unsupported_variables(vars: &crate::types::var_map::VarMap) -> Vec<(String, String)> {
        vars.iter().filter(|(_, value)| !pseudo_scope_functions_supported(value))
            .map(|(name, value)| (name.to_string(), value.chars().take(120).collect())).collect()
    }
    pub(super) fn key_without_font_and_color() -> bool { KEY_WITHOUT_FONT_AND_COLOR.load(Relaxed) }
    pub(crate) const OUTCOMES: [&str; 8] = ["hit", "no cache", "no owner", "miss",
        "refused: scope budget", "refused: declaration functions", "refused: scope variables",
        "refused: registration initial values"];
    pub(crate) static OUTCOME_COUNTS: [std::sync::atomic::AtomicUsize; 8] =
        [const { std::sync::atomic::AtomicUsize::new(0) }; 8];
    pub(super) fn outcome(index: usize) { OUTCOME_COUNTS[index].fetch_add(1, Relaxed); }
    pub(crate) fn take_outcomes() -> Vec<(&'static str, usize)> {
        OUTCOMES.iter().zip(&OUTCOME_COUNTS).map(|(name, count)| (*name, count.swap(0, Relaxed)))
            .filter(|(_, count)| *count > 0).collect()
    }

    #[test]
    fn comments_do_not_refuse_a_pseudo_scope_but_unknown_functions_after_them_do() {
        assert!(pseudo_scope_functions_supported("/*!*/ /*!*/"));
        assert!(pseudo_scope_functions_supported("/* env(x) */ rgb(1 2 3)"));
        assert!(!pseudo_scope_functions_supported("/**/ env(safe-area-inset-top)"));
        assert!(pseudo_scope_functions_supported("light-dark(var(--a), #000)"));
        // An unterminated comment runs to the end of the value.
        assert!(pseudo_scope_functions_supported("/* unterminated env(x)"));
    }
    pub(super) fn record(index: usize) {
        WORK.with(|work| { let mut counts = work.get(); counts[index] += 1; work.set(counts); });
    }
    fn measured<T>(enabled: bool, run: impl FnOnce() -> T) -> (T, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                DISABLED.with(|flag| flag.set(self.0));
                WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(DISABLED.with(|flag| flag.replace(!enabled)),
            WORK.with(|work| work.replace([0; 2])));
        let value = run();
        (value, WORK.with(Cell::get))
    }

    #[test]
    fn pseudo_scope_reuse_universal_resets_preserve_full_styles_geometry_and_pixels() {
        let inherited = (0..512).map(|i| format!("--theme-{i}:{i}px;")).collect::<String>();
        let resets = (0..51).map(|i| format!("--reset-{i}:rgb(var(--ink)/.5);")).collect::<String>();
        let source = format!("<style>:root{{{inherited}--ink:20 40 60}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}*{{{resets}}}::backdrop{{{resets}color:var(--reset-0)}}.item{{height:24px;color:#234}}</style><main>{}</main>",
            "<div class=item><span>Neutral text</span></div>".repeat(96));
        // Equal repeated items would share one style and skip the scopes measured here.
        super::style_cache::counts::DISABLED_HERE.set(true);
        for scale in [1.0, 2.0] {
            let run = |enabled| measured(enabled, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::html::parse_html_with_hooks_defer_cascade(&source, "", |_, _| {});
                // The measured scopes are ordinary elements' backdrops.
                doc.stylesheet.eager_backdrops = true;
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 240.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                engine.layout(&mut doc, 640.0);
                let mut records = Vec::new();
                Document::walk_all(&doc.root, &mut |node| records.push((node.tag.clone(),
                    node.text.clone(), node.style.clone(), node.children.len(),
                    node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect,
                    node.layout.margin_rect, node.layout.baseline)));
                let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (records, pixels.data().to_vec())
            });
            let actual = run(true);
            let expected = run(false);
            assert_eq!(actual.0.0, expected.0.0, "full styles/topology/geometry DPR={scale}");
            assert_eq!(actual.0.1.len(), expected.0.1.len());
            if let Some(index) = actual.0.1.iter().zip(&expected.0.1).position(|(a, b)| a != b) {
                panic!("exact pixel byte {index}, DPR={scale}: {} != {}", actual.0.1[index], expected.0.1[index]);
            }
            assert!(expected.1[0] >= 192, "oracle must clone ordinary pseudo scopes: {:?}", expected.1);
            assert!(actual.1[0] * 16 < expected.1[0], "scope clones {:?} -> {:?}", expected.1, actual.1);
            assert_eq!(actual.1[0], actual.1[1]);
            assert_eq!(expected.1[0], expected.1[1]);
        }
    }

    fn sample(sheet: &Stylesheet, base: &std::sync::Arc<ComputedStyle>,
        vars: &crate::types::var_map::VarMap, context: super::super::registered_properties::RegisteredValueContext,
        sharing: &mut ShareCache,
    ) -> Box<ComputedStyle> {
        let mut matched = sheet.rules.iter().enumerate().map(|(index, rule)|
            (rule.specificity, index, None)).collect();
        build_prepared_pseudo_style_cached(&mut matched, base, vars,
            &crate::dom::attrs::AttrMap::new(), &sheet.rules, false,
            &PseudoRegistrationContext { registrations: &sheet.registered_properties, values: context },
            sharing).unwrap().1
    }

    #[test]
    fn pseudo_inherited_preparation_reuses_canonical_parent_and_cow_values() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("::backdrop{color:inherit;font-size:inherit}");
        let mut base = std::sync::Arc::new(ComputedStyle::default());
        let context = super::super::registered_properties::RegisteredValueContext::default();
        let mut sharing = ShareCache::new();
        super::super::inherit::INHERITED_STYLE_INITIALIZATIONS.with(|count| count.set(0));
        for turn in 0..64 {
            if turn == 32 {
                std::sync::Arc::make_mut(&mut base).font.font_weight = crate::types::FontWeight::Value(700);
            }
            let actual = measured(true, || sample(&sheet, &base, &base.custom_props, context, &mut sharing)).0;
            let before = super::super::inherit::INHERITED_STYLE_INITIALIZATIONS.with(Cell::get);
            let expected = measured(false, || sample(&sheet, &base, &base.custom_props, context, &mut ShareCache::new())).0;
            assert_eq!(actual, expected, "canonical inherited pseudo turn={turn}");
            assert_eq!(super::super::inherit::INHERITED_STYLE_INITIALIZATIONS.with(Cell::get), before);
        }
        // Pseudo styles inherit directly from their element: retaining the
        // element's style in the shared cache would force its next edit to copy.
        assert_eq!(super::super::inherit::INHERITED_STYLE_INITIALIZATIONS.with(Cell::get), 0);
    }

    #[test]
    fn pseudo_inherited_preparation_preserves_relative_weights_and_capacity_fallback() {
        let context = super::super::registered_properties::RegisteredValueContext::default();
        for declarations in [
            "font-weight:bolder;color-scheme:inherit",
            "font:lighter 18px serif;color-scheme:dark",
            "font-weight:revert;color-scheme:revert",
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("::backdrop{{{declarations}}}"));
            let mut sharing = ShareCache::new();
            let parents: Vec<_> = (0..280).map(|turn| {
                let mut style = ComputedStyle::default();
                style.font.font_weight = crate::types::FontWeight::Value(if turn % 2 == 0 { 400 } else { 700 });
                std::sync::Arc::new(style)
            }).collect();
            for (turn, base) in parents.iter().enumerate() {
                let actual = measured(true, || sample(&sheet, base, &base.custom_props, context, &mut sharing)).0;
                let expected = measured(false, || sample(&sheet, base, &base.custom_props, context, &mut ShareCache::new())).0;
                assert_eq!(actual, expected, "declarations={declarations} parent={turn}");
            }
        }
    }

    #[test]
    fn pseudo_scope_reuse_exact_context_sources_defaults_and_bounded_fallbacks() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@property --size{syntax:'<length>';inherits:false;initial-value:3px}@layer first{::backdrop{--size:2em;--local:var(--seed);color:var(--local)}}@layer last{::backdrop{--local:revert-layer}}");
        let mut base = std::sync::Arc::new(ComputedStyle::default());
        std::sync::Arc::make_mut(&mut base).custom_props = std::sync::Arc::new(crate::types::var_map::VarMap::from([
            ("--seed".into(), "blue".into()), ("--size".into(), "99px".into()),
        ]));
        let mut context = super::super::registered_properties::RegisteredValueContext::default();
        context.font = 16.0;
        context.root_font = 16.0;
        context.width = 640.0;
        context.height = 240.0;
        let mut sharing = ShareCache::new();
        for turn in 0..9 {
            match turn {
                2 => sheet.rules[0].declarations.insert("--local".into(), "red".into()),
                3 => {
                    sheet.rules.reverse();
                    sheet.rules[1].declarations.insert("--size".into(), "2em".into());
                },
                4 => { std::sync::Arc::make_mut(&mut base).font.font_weight = crate::types::FontWeight::Value(700); },
                5 => context.font = 20.0,
                6 => { std::sync::Arc::make_mut(&mut sheet.registered_properties)
                    .get_mut("--size").unwrap().initial_value = Some("7px".into()); },
                7 => { std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut base).custom_props)
                    .insert("--seed".into(), "green".into()); },
                8 => sheet.rules[0].declarations.insert("--local".into(), "revert".into()),
                _ => {}
            }
            let actual = measured(true, || sample(&sheet, &base, &base.custom_props, context, &mut sharing));
            let expected = measured(false, || sample(&sheet, &base, &base.custom_props, context, &mut ShareCache::new()));
            assert_eq!(actual.0, expected.0, "canonical pseudo turn={turn}");
            assert_eq!(actual.1, if turn == 1 { [0, 0] } else { [1, 1] }, "turn={turn}");
            let repeat = measured(true, || sample(&sheet, &base, &base.custom_props, context, &mut sharing));
            assert_eq!(repeat.0, expected.0);
            assert_eq!(repeat.1, [0, 0], "authenticated repeat turn={turn}");
        }
        for fallback in ["unowned", "unknown", "scope-budget", "registration-budget"] {
            let mut sharing = ShareCache::new();
            if fallback == "scope-budget" { sharing.variable_scope_count = MAX_CACHED_VARIABLE_SCOPES; }
            if fallback == "registration-budget" {
                for index in 0..MAX_CACHED_REGISTRATION_TABLES {
                    let mut registrations = sheet.registered_properties.as_ref().clone();
                    registrations.insert(format!("--budget-{index}"), registrations["--size"].clone());
                    sharing.registration_tables.push(std::sync::Arc::new(registrations));
                }
            }
            let mut source = sheet.clone();
            if fallback == "unknown" { source.rules[0].declarations.insert("--unknown".into(), "mystery(var(--seed))".into()); }
            for _ in 0..8 {
                let mut parent = base.clone();
                if fallback == "registration-budget" {
                    let weight = parent.font.font_weight.value();
                    std::sync::Arc::make_mut(&mut parent).font.font_weight = crate::types::FontWeight::Value(weight + 1);
                }
                let unowned = parent.custom_props.as_ref().clone();
                let vars = if fallback == "unowned" { &unowned } else { parent.custom_props.as_ref() };
                let actual = measured(true, || sample(&source, &parent, vars, context, &mut sharing));
                let expected = measured(false, || sample(&source, &parent, vars, context, &mut ShareCache::new()));
                assert_eq!(actual.0, expected.0, "fallback={fallback}");
                assert_eq!(actual.1, [1, 1], "fallback={fallback}");
            }
            assert_eq!(sharing.parent_styles.len(), 0, "failed admission cannot retain parents: {fallback}");
            assert!(sharing.variable_scopes.is_empty(), "fallback={fallback}");
        }
    }
}

#[cfg(test)]
fn build_pseudo_style_with_content_source(
    matched: &mut Vec<(u32, usize, Option<u32>)>,
    base: &ComputedStyle,
    vars: &crate::types::var_map::VarMap,
    _attrs: &crate::dom::attrs::AttrMap,
    rules: &[CssRule],
    retain_content_source: bool,
    registration_context: &PseudoRegistrationContext<'_>,
    prepared: Option<&rule_plan::PreparedRulePlan>,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    build_pseudo_style_with_content_source_impl(matched, base, vars, None, rules,
        retain_content_source, registration_context, prepared, None)
}

/// CSSOM §9 getComputedStyle of a `::before`/`::after` that generates no
/// box (css-pseudo-4 §2; `css::pseudo_on_demand`): `matched` cascaded over
/// the originating element's `origin` style as the generated-pseudo path
/// does, without its `content` gate. Only the CSSOM read calls it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pseudo_style_without_box(
    matched: &mut Vec<(u32, usize, Option<u32>)>, origin: &ComputedStyle, _attrs: &crate::dom::attrs::AttrMap,
    stylesheet: &Stylesheet, font_px: f32, root_font_px: f32, vw: f32, vh: f32,
) -> Option<ComputedStyle> {
    let context = PseudoRegistrationContext {
        registrations: &stylesheet.registered_properties,
        values: super::registered_properties::RegisteredValueContext {
            font: font_px, root_font: root_font_px, width: vw, height: vh,
            query: Default::default(), color: origin.text.color,
            axes: ViewportAxes::from(origin.text.writing_mode),
        },
    };
    build_pseudo_style_with_content_source_impl(matched, origin, &origin.custom_props, None, &stylesheet.rules,
        false, &context, None, None).map(|(_, style)| *style)
}

fn build_pseudo_style_with_content_source_impl(
    matched: &mut Vec<(u32, usize, Option<u32>)>, base: &ComputedStyle,
    vars: &crate::types::var_map::VarMap,
    inherited_scope: Option<&std::sync::Arc<crate::types::var_map::VarMap>>,
    rules: &[CssRule], retain_content_source: bool, registration_context: &PseudoRegistrationContext<'_>,
    prepared: Option<&rule_plan::PreparedRulePlan>,
    mut cache: Option<(&mut ShareCache, &std::sync::Arc<ComputedStyle>)>,
) -> Option<(Option<String>, Box<ComputedStyle>)> {
    if prepared.map_or(matched.is_empty(), |plan| plan.normal.is_empty()) {
        return None;
    }
    // CSS Cascade order for normal declarations is origin, then layer, then
    // specificity/scope proximity/source order. Keeping origin first prevents a UA unlayered
    // rule from beating a layered author rule.
    let important_owned;
    let matched = if let Some(plan) = prepared {
        important_owned = Vec::new();
        plan.normal.as_slice()
    } else {
        #[cfg(test)]
        rule_plan::PSEUDO_UNCACHED_ORDERS.with(|count| count.set(count.get() + 1));
        matched.sort_by(|&a, &b| normal_cascade_cmp(rules, a, b));
        important_owned = {
            let mut important: Vec<_> = matched.iter().copied()
                .filter(|(_, ri, _)| !rules[*ri].important_declarations.is_empty()
                    || !rules[*ri].compiled_important.is_empty()).collect();
            important.sort_by(|&a, &b| important_cascade_cmp(rules, a, b));
            important
        };
        matched.as_slice()
    };
    let important_matched = prepared.map(|plan| plan.important.as_slice())
        .unwrap_or(important_owned.as_slice());
    #[cfg(test)]
    if pseudo_scope_reuse_tests::disabled() { cache = None; }
    let owner = cache.as_ref().map(|(_, base)| base.custom_props.clone())
        .filter(|owner| std::ptr::eq(owner.as_ref(), vars));
    let mut defaults_owned = None;
    let defaults = if owner.is_some() && let Some((sharing, _)) = cache.as_mut() {
        sharing.registered_scope_with_context(vars, owner.as_ref(), registration_context.registrations,
            registration_context.values)
    } else {
        defaults_owned = super::registered_properties::initialize_registered_scope_with_context(
            vars, registration_context.registrations, registration_context.values);
        None
    };
    // The originating element is the pseudo's parent, including for explicit
    // inherit; non-inherited registrations start a fresh scope here.
    let needs_scope = defaults.is_some() || defaults_owned.is_some() || matched
        .iter()
        .any(|(_, ri, _)| rules[*ri].has_custom_properties);
    let mut pseudo_vars_owned = None;
    if needs_scope {
        let declarations = if let Some(plan) = prepared {
            plan.custom_declarations(rules, None)
        } else {
            let mut declarations = Vec::new();
            for &(sp, ri, _) in matched.iter() {
                let rule = &rules[ri];
                for (prop, value) in &rule.declarations {
                    if prop.starts_with("--") {
                        declarations.push(CustomDeclaration::rule(prop, value, rule, sp, false));
                    }
                }
            }
            for author_pass in [true, false] {
                for &(sp, ri, _) in important_matched {
                    if is_author_origin(sp) != author_pass {
                        continue;
                    }
                    let rule = &rules[ri];
                    for (prop, value) in &rule.important_declarations {
                        if prop.starts_with("--") {
                            declarations.push(CustomDeclaration::rule(prop, value, rule, sp, true));
                        }
                    }
                }
            }
            declarations
        };
        let context_values = prepared.map(|plan| plan.shared_context_values(rules, None))
            .unwrap_or_else(|| rule_plan::ContextValues::Owned(registered_context_values(matched, rules, None)));
        let mut inputs = VariableScopeInputs::new_shared(registration_context.values, false, context_values);
        inputs.pseudo_scope = true;
        let typed = registration_context.registrations.values().any(|registration| registration.syntax != "*");
        if typed && cache.is_some() {
            inputs.pseudo_parent = Some(PseudoScopeParent::of(base));
        }
        #[cfg(test)]
        if pseudo_scope_reuse_tests::key_without_font_and_color() {
            inputs.dimensions[0] = 0;
            inputs.color = [0; 4];
        }
        let key = if let (Some(owner), Some(_)) = (owner.as_ref(), cache.as_ref()) {
            Some(ShareCache::variable_scope_key(owner, &declarations, Some(&inputs)))
        } else { None };
        let retained = key.and_then(|key| cache.as_ref().and_then(|(sharing, _)|
            sharing.find_variable_scope(key, &declarations, Some(&inputs), registration_context.registrations)));
        #[cfg(test)]
        pseudo_scope_reuse_tests::outcome(if retained.is_some() { 0 } else if cache.is_none() { 1 }
            else if owner.is_none() { 2 } else { 3 });
        let scope = if let Some(scope) = retained {
            // Additional var-scope samples count authenticated pseudo hits;
            // the ordinary node samples remain the baseline count.
            if crate::profile::is_enabled() {
                crate::profile::record_count(crate::profile::Phase::CascadeApplyVarScope, 1);
            }
            scope
        } else {
            let admit = if let (Some(owner), Some((sharing, _))) = (owner.as_ref(), cache.as_mut()) {
                sharing.variable_scope_count < MAX_CACHED_VARIABLE_SCOPES
                    && declarations.iter().all(|declaration| pseudo_scope_functions_supported(declaration.value))
                    && sharing.variables_support_pseudo_scope(vars, owner)
                    && registration_context.registrations.values().all(|registration|
                        registration.initial_value.as_ref().is_none_or(|value| pseudo_scope_functions_supported(value)))
            } else { false };
            #[cfg(test)]
            if let (Some(owner), Some((sharing, _))) = (owner.as_ref(), cache.as_mut()) && !admit {
                pseudo_scope_reuse_tests::outcome(
                    if sharing.variable_scope_count >= MAX_CACHED_VARIABLE_SCOPES { 4 }
                    else if !declarations.iter().all(|declaration| pseudo_scope_functions_supported(declaration.value)) { 5 }
                    else if !sharing.variables_support_pseudo_scope(vars, owner) { 6 }
                    else { 7 });
            }
            if crate::profile::is_enabled() && let Some((sharing, _)) = cache.as_ref() {
                crate::profile::record_count(sharing.variable_scope_miss_phase(
                    if admit { key } else { None }, false), 1);
            }
            #[cfg(test)]
            pseudo_scope_reuse_tests::record(0);
            let clone_started = crate::profile::is_enabled().then(std::time::Instant::now);
            let initial = defaults.as_deref().or(defaults_owned.as_ref()).unwrap_or(vars);
            let mut working = initial.clone();
            if let Some(started) = clone_started {
                crate::profile::record(crate::profile::Phase::CascadeApplyVarClone, started.elapsed());
            }
            #[cfg(test)]
            pseudo_scope_reuse_tests::record(1);
            let resolve_started = crate::profile::is_enabled().then(std::time::Instant::now);
            resolve_registered_custom_properties(&declarations, vars, initial,
                Some(registration_context.registrations), &mut working, registration_context.values,
                inputs.context_values.as_slice(), Some(base), false);
            if let Some(started) = resolve_started {
                crate::profile::record(crate::profile::Phase::CascadeApplyVarResolve, started.elapsed());
            }
            let scope = std::sync::Arc::new(working);
            if admit && let (Some(key), Some(owner), Some((sharing, _))) = (key, owner.as_ref(), cache.as_mut()) {
                sharing.insert_variable_scope(key, &declarations, Some(inputs), owner.clone(),
                    scope.clone(), registration_context.registrations);
            }
            scope
        };
        pseudo_vars_owned = Some(scope);
    }
    let vars = pseudo_vars_owned.as_deref().unwrap_or(vars);
    // Not through the retained inherited-style cache: retaining the element's
    // own style there forces the pseudo publication that follows to copy the
    // whole style, and the evicted original to be freed later.
    let mut ps = {
        let mut style = ComputedStyle::default();
        style.inherit_from(base);
        style
    };
    let scheme = winning_color_scheme(&ps, Some(base), rules, matched, vars, None);
    let _color_context = super::value_parse::enter_color_scheme(&scheme, true);
    ps.relative_font_weight_base = Some(base.font.font_weight);
    if ps.href.is_empty() && !base.href.is_empty() {
        ps.href = base.href.clone();
    }
    if base.box_.text_decoration.underline {
        crate::set_if_changed!(ps.box_.text_decoration.underline, true);
    }
    if ps.box_.text_decoration_color.is_none() {
        crate::set_if_changed!(ps.box_.text_decoration_color, base.box_.text_decoration_color);
    }
    if ps.box_.text_decoration_thickness.is_auto() {
        super::decoration_thickness::copy_result(&mut ps, base);
    }
    // **`content` decides whether the pseudo-element exists at all**
    // (css-pseudo-4 §2.1): `none` — which is what `normal` computes to here,
    // and what an absent declaration leaves — generates nothing. `""` is a
    // real, empty pseudo-element, so the two cannot collapse to one string.
    // Resolve the pseudo's own variable/registration scope before deciding:
    // substitution can introduce rollback keywords absent from the rule text.
    let needs_revert_snapshot = matched.iter().any(|(_, ri, _)| rules[*ri].has_revert_value)
        || (matched.iter().any(|(_, ri, _)| rules[*ri].has_var_refs)
            && if let Some((sharing, _)) = cache.as_mut() {
                sharing.variables_mention_revert(vars, pseudo_vars_owned.as_ref()
                    .or(owner.as_ref()))
            } else { vars.values().any(|value| value_mentions_revert(value)) });
    let ua_revert_base = needs_revert_snapshot.then(|| ps.clone());
    let mut author_revert_base = None;
    let mut author_started = false;
    let mut current_normal_layer: Option<(bool, u32)> = None;
    let mut normal_layer_start_style = needs_revert_snapshot.then(|| ps.clone());
    for &(sp, ri, _) in matched.iter() {
        if is_author_origin(sp) && !author_started {
            author_started = true;
            author_revert_base = needs_revert_snapshot.then(|| ps.clone());
        }
        let rule = &rules[ri];
        let layer_key = (is_author_origin(sp), rule.layer_rank);
        if current_normal_layer != Some(layer_key) {
            current_normal_layer = Some(layer_key);
            if needs_revert_snapshot {
                normal_layer_start_style = Some(ps.clone());
            }
        }
        let declarations = prepared.map(|plan| plan.pseudo_application_declarations(rules, ri, false))
            .unwrap_or_else(|| rule_plan::ApplicationDeclarations::uncached(rule, false));
        for (prop, val, id, compiled_value) in declarations {
            // Content keeps its source identity/validation; contextual values
            // stay on the existing path through the declaration-local helper.
            if prop != "content" && prop != "color-scheme"
                && try_apply_static_compiled_declaration(&mut ps, id, compiled_value)
            {
                continue;
            }
            let resolved = resolve_cascade_declaration(val, vars, &mut ps, Some(base), prop);
            if prop != "content" || content_value_is_valid(&resolved)
                || super::rule::css_wide_keyword(&resolved).is_some() {
                apply_resolved_property_with_cascade_context(
                    &mut ps,
                    prop,
                    id,
                    &resolved,
                    Some(base),
                    if is_author_origin(sp) { author_revert_base.as_ref() }
                        else { ua_revert_base.as_ref() },
                    normal_layer_start_style.as_ref().unwrap_or(base),
                );
            }
        }
    }
    // `!important` reverses the origin order (CSS Cascade §6.3): author first,
    // then UA, so a UA `!important` on a pseudo-element still wins.
    if !author_started {
        author_revert_base = needs_revert_snapshot.then(|| ps.clone());
    }
    for author_pass in [true, false] {
        if !important_matched.iter().any(|(sp, _, _)| is_author_origin(*sp) == author_pass) {
            continue;
        }
        let mut current_important_layer: Option<(bool, u32)> = None;
        let mut important_layer_start_style = needs_revert_snapshot.then(|| ps.clone());
        for &(sp, ri, _) in important_matched.iter() {
            if is_author_origin(sp) != author_pass {
                continue;
            }
            let rule = &rules[ri];
            let layer_key = (is_author_origin(sp), rule.layer_rank);
            if current_important_layer != Some(layer_key) {
                current_important_layer = Some(layer_key);
                if needs_revert_snapshot {
                    important_layer_start_style = Some(ps.clone());
                }
            }
            let declarations = prepared.map(|plan| plan.pseudo_application_declarations(rules, ri, true))
                .unwrap_or_else(|| rule_plan::ApplicationDeclarations::uncached(rule, true));
            for (prop, val, id, compiled_value) in declarations {
                if prop != "content" && prop != "color-scheme"
                    && try_apply_static_compiled_declaration(&mut ps, id, compiled_value)
                {
                    continue;
                }
                let resolved = resolve_cascade_declaration(val, vars, &mut ps, Some(base), prop);
                if prop != "content" || content_value_is_valid(&resolved)
                    || super::rule::css_wide_keyword(&resolved).is_some() {
                    apply_resolved_property_with_cascade_context(
                        &mut ps,
                        prop,
                        id,
                        &resolved,
                        Some(base),
                        if author_pass { author_revert_base.as_ref() }
                            else { ua_revert_base.as_ref() },
                        important_layer_start_style.as_ref().unwrap_or(base),
                    );
                }
            }
        }
    }
    // Pseudo-elements use this detached cascade path, so they need the same
    // post-cascade fixups normal elements receive below. Without this,
    // `background-color: currentColor` on generated mask icons computes as
    // transparent, leaving menus/search controls with empty icon boxes until a
    // later recascade happens to repaint them.
    crate::css::finalize_current_color(&mut ps);
    // Keyword font sizes follow the family's default, 13px for a bare
    // `monospace`, as elements' do (`keyword_px` in the element cascade;
    // WPT css-pseudo `marker-content-010`: `::marker { font-size: xx-large }`
    // under `font: 16px monospace` is 26px, Chrome 158). An inherited
    // keyword size already carries its family's base.
    if let (CssLength::Px(px), Some(keyword)) = (&ps.font.font_size, ps.font.font_size_keyword)
        && (keyword * 16.0 - px).abs() < 0.01 && super::font::is_bare_monospace(&ps.font.font_family)
    {
        ps.font.font_size = CssLength::Px(keyword * 13.0);
    }
    finalize_box_display(&mut ps, Some(base));
    crate::css::finalize_logical(&mut ps);
    super::box_alignment::finalize(&mut ps, Some(base));
    crate::css::finalize_overflow_axes(&mut ps);
    ps.prepare_shaping_font_features();
    // A View Transition pseudo passes its computed variable scope down
    // its pseudo tree and reads it again when sampling its keyframes.
    if let Some(vars) = pseudo_vars_owned.or_else(|| inherited_scope.cloned()) {
        ps.custom_props = vars;
    }
    crate::set_if_changed!(ps.text.color_scheme, scheme);
    let content_value = if ps.rare().content.is_empty() { None }
        else { pseudo_content_value(&ps.rare().content) };
    if !retain_content_source && !ps.rare().content.is_empty() {
        let content = std::mem::take(&mut ps.rare_mut().content);
        if content.contains("filter(") { ps.rare_mut().content_image_filters = Some(content.into()); }
    }
    Some((content_value, Box::new(ps)))
}

#[cfg(test)]
mod match_parent_quotes_tests {
    use super::*;

    fn quoted(id: &str, language: &str, quotes: CssQuotes, materialized: bool) -> WebCore {
        let mut node = WebCore::new("q");
        node.attributes.insert("id", id);
        node.attributes.insert("lang", language);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.display = Display::Inline;
        style.rare_mut().quotes = quotes.clone();
        for (name, content) in [("::before", "open-quote"), ("::after", "close-quote")] {
            let mut pseudo = ComputedStyle::default();
            pseudo.box_.display = Display::Inline;
            pseudo.rare_mut().quotes = quotes.clone();
            pseudo.rare_mut().content_template = parse_content_parts(content, None);
            if materialized {
                let mut child = WebCore::new(name);
                child.style = std::sync::Arc::new(pseudo.clone());
                node.children.push(child);
            }
            if name == "::before" { style.before_style = Some(std::sync::Arc::new(pseudo)); }
            else { style.after_style = Some(std::sync::Arc::new(pseudo)); }
        }
        node
    }

    fn find<'a>(root: &'a WebCore, id: &str) -> &'a WebCore {
        let mut work = vec![root];
        while let Some(node) = work.pop() {
            if node.attributes.get("id").is_some_and(|value| value == id) { return node; }
            work.extend(node.children.iter());
            if let Some(shadow) = &node.shadow_root { work.extend(shadow.children.iter()); }
        }
        panic!("missing quote owner {id}");
    }

    fn quote_text<'a>(node: &'a WebCore, name: &str) -> &'a str {
        let mut work: Vec<_> = node.children.iter().collect();
        while let Some(child) = work.pop() {
            if child.tag == name { return &child.text; }
            if child.tag.starts_with("anonymous-") { work.extend(child.children.iter()); }
        }
        if name == "::before" { &node.style.before_content } else { &node.style.after_content }
    }

    #[test]
    fn match_parent_binds_parent_auto_language_through_inherited_chains_and_wrappers() {
        for materialized in [false, true] {
            let mut root = WebCore::new("main");
            root.attributes.insert("lang", "de");
            let mut parent = WebCore::new("section");
            parent.attributes.insert("lang", "ja");
            let mut outer = quoted("outer", "fr", CssQuotes::MatchParent, materialized);
            let inner = quoted("inner", "ja", CssQuotes::MatchParent, materialized);
            let index = usize::from(materialized);
            outer.children.insert(index, inner);
            let mut wrapper = WebCore::new("anonymous-block");
            wrapper.attributes.insert("lang", "en");
            std::sync::Arc::make_mut(&mut wrapper.style).rare_mut().quotes = CssQuotes::None;
            wrapper.children.push(outer);
            parent.children.push(wrapper);
            root.children.push(parent);
            let sheet = Stylesheet::default();
            for language in ["de", "en"] {
                root.attributes.insert("lang", language);
                resolve_document_generated_content(&mut root, &sheet);
                let pairs = super::super::quote_locale::automatic_quotes(Some(language));
                for (id, level) in [("outer", 0), ("inner", 1)] {
                    let node = find(&root, id);
                    assert_eq!(quote_text(node, "::before"), pairs[level * 2]);
                    assert_eq!(quote_text(node, "::after"), pairs[level * 2 + 1]);
                    assert_eq!(node.style.rare().quotes, CssQuotes::MatchParent);
                }
            }
        }
    }

    #[test]
    fn match_parent_reuses_explicit_pairs_none_and_preserves_plain_auto_semantics() {
        let pairs: std::sync::Arc<[String]> = ["[", "]", "{", "}"].map(String::from).into();
        let system = EffectiveQuoteSystem::resolve(&CssQuotes::Pairs(pairs.clone()), None, Some("de"));
        let inherited = EffectiveQuoteSystem::resolve(&CssQuotes::MatchParent, Some(&system), Some("ja"));
        let EffectiveQuoteSystem::Pairs(shared) = inherited else { panic!("lost explicit pair system"); };
        assert!(std::sync::Arc::ptr_eq(&pairs, &shared));
        for materialized in [false, true] {
            let mut root = WebCore::new("main");
            root.attributes.insert("lang", "de");
            root.children.push(quoted("bound", "ja", CssQuotes::MatchParent, materialized));
            root.children.push(quoted("auto", "ja", CssQuotes::Auto, materialized));
            let sheet = Stylesheet::default();
            for quotes in [CssQuotes::Pairs(pairs.clone()), CssQuotes::None, CssQuotes::Auto] {
                std::sync::Arc::make_mut(&mut root.style).rare_mut().quotes = quotes.clone();
                resolve_document_generated_content(&mut root, &sheet);
                let expected = match &quotes {
                    CssQuotes::Pairs(pairs) => pairs.as_ref(),
                    CssQuotes::None => &[],
                    _ => super::super::quote_locale::automatic_quotes(Some("de")),
                };
                let bound = find(&root, "bound");
                assert_eq!(quote_text(bound, "::before"), expected.first().map_or("", String::as_str));
                assert_eq!(quote_text(bound, "::after"), expected.get(1).map_or("", String::as_str));
                // Plain `auto` takes the parent's language (WPT quotes-030):
                // the `lang=ja` quote inside German text gets German marks.
                let auto = find(&root, "auto");
                let german = super::super::quote_locale::automatic_quotes(Some("de"));
                assert_eq!(quote_text(auto, "::before"), german[0]);
                assert_eq!(quote_text(auto, "::after"), german[1]);
            }
        }
    }

    #[test]
    fn match_parent_shadow_marker_and_containment_reuse_effective_owner_system() {
        for materialized in [false, true] {
            let mut root = WebCore::new("main");
            root.attributes.insert("lang", "de");
            let mut host = WebCore::new("section");
            host.attributes.insert("lang", "ja");
            host.attach_shadow(ShadowMode::Open, "");
            let mut outer = quoted("outer", "fr", CssQuotes::MatchParent, materialized);
            let mut contained = WebCore::new("span");
            let contained_style = std::sync::Arc::make_mut(&mut contained.style);
            contained_style.box_.contain_style = true;
            contained_style.rare_mut().quotes = CssQuotes::MatchParent;
            let mut item = quoted("item", "en", CssQuotes::MatchParent, materialized);
            let item_style = std::sync::Arc::make_mut(&mut item.style);
            item_style.box_.display = Display::ListItem;
            let mut marker = ComputedStyle::default();
            marker.box_.display = Display::Inline;
            marker.rare_mut().quotes = CssQuotes::MatchParent;
            marker.rare_mut().content_template = parse_content_parts("open-quote close-quote", None);
            item_style.marker_style = Some(std::sync::Arc::new(marker));
            contained.children.push(item);
            let at = usize::from(materialized);
            outer.children.insert(at, contained);
            outer.children.insert(at + 1, quoted("tail", "ja", CssQuotes::MatchParent, materialized));
            host.shadow_root.as_mut().unwrap().children.push(outer);
            root.children.push(host);
            resolve_document_generated_content(&mut root, &Stylesheet::default());
            let pairs = super::super::quote_locale::automatic_quotes(Some("de"));
            assert_eq!(quote_text(find(&root, "outer"), "::before"), pairs[0]);
            assert_eq!(quote_text(find(&root, "outer"), "::after"), pairs[1]);
            for id in ["item", "tail"] {
                assert_eq!(quote_text(find(&root, id), "::before"), pairs[2]);
                assert_eq!(quote_text(find(&root, id), "::after"), pairs[3]);
            }
            assert_eq!(find(&root, "item").style.marker_content, format!("{}{}", pairs[2], pairs[3]));
        }
    }
}

#[cfg(test)]
mod content_visibility_generated_containment_tests {
    use super::*;

    #[test]
    fn implicit_containment_uses_originating_inline_node_context() {
        use crate::types::{ContentVisibility, Float, Position, WebCore};

        for visibility in [ContentVisibility::Hidden, ContentVisibility::Auto] {
            for (tag, float, position, expected) in [
                ("span", Float::None, Position::Static, false),
                ("span", Float::None, Position::Relative, false),
                ("img", Float::None, Position::Static, true),
                ("input", Float::None, Position::Static, true),
                ("span", Float::Left, Position::Static, true),
                ("span", Float::Right, Position::Static, true),
                ("span", Float::None, Position::Absolute, true),
                ("span", Float::None, Position::Fixed, true),
            ] {
                let mut node = WebCore::new(tag);
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.box_.display = Display::Inline;
                style.box_.content_visibility = visibility;
                style.box_.float = float;
                style.box_.position = position;
                assert_eq!(node.content_visibility_applies(), expected);
                assert_eq!(generated_content_has_style_containment(&node), expected,
                    "{visibility:?} {tag} {float:?} {position:?}");
                std::sync::Arc::make_mut(&mut node.style).box_.content_visibility = ContentVisibility::Visible;
                assert!(!generated_content_has_style_containment(&node));
                std::sync::Arc::make_mut(&mut node.style).box_.contain_style = true;
                assert!(generated_content_has_style_containment(&node));
                for display in [Display::None, Display::Contents] {
                    std::sync::Arc::make_mut(&mut node.style).box_.display = display;
                    assert!(!generated_content_has_style_containment(&node));
                }
            }
        }
    }

    #[test]
    fn inline_counter_boundaries_agree_in_full_cascade_and_generation_replay() {
        use crate::types::WebCore;

        for visibility in ["hidden", "auto"] {
            for (context, contained) in [
                ("", false), ("position:relative", false),
                ("float:left", true), ("float:right", true),
                ("position:absolute", true), ("position:fixed", true),
            ] {
                let mut root = WebCore::new("main");
                root.node_id = 1;
                let mut scope = WebCore::new("span");
                scope.node_id = 2;
                let mut inner = WebCore::new("i");
                inner.node_id = 3;
                scope.children.push(inner);
                let mut tail = WebCore::new("b");
                tail.node_id = 4;
                root.children.extend([scope, tail]);
                let mut sheet = Stylesheet::default();
                sheet.parse_and_add(&format!(r#"
                    main {{ display:block; counter-reset:n 7 }}
                    span {{ display:inline; content-visibility:{visibility}; counter-increment:n; {context} }}
                    i,b {{ counter-increment:n }}
                    span::before,i::before,b::before,span::after {{ content:counters(n,".") }}"#));
                sheet.rebuild_index();
                crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
                for replay in [false, true] {
                    if replay {
                        resolve_document_generated_content(&mut root, &sheet);
                    }
                    assert_eq!(root.children[0].style.before_content, "8");
                    assert_eq!(root.children[0].children[0].style.before_content,
                        if contained { "8.1" } else { "9" }, "{visibility} {context} replay={replay}");
                    assert_eq!(root.children[0].style.after_content,
                        if contained { "8.1" } else { "9" }, "{visibility} {context} replay={replay}");
                    assert_eq!(root.children[1].style.before_content,
                        if contained { "9" } else { "10" }, "{visibility} {context} replay={replay}");
                }
            }
        }
    }

    #[test]
    fn hidden_and_auto_scope_counter_writes_but_not_the_owners_increment() {
        for visibility in ["hidden", "auto"] {
            let doc = crate::parse_html(&format!(r#"<style>
                body {{ counter-reset:n 7 }}
                #scope {{ content-visibility:{visibility}; counter-increment:n }}
                #inner, #tail {{ counter-increment:n }}
                .read::before, #scope::after {{ content:counters(n,".") "|" }}
                </style><div id='scope' class='read'><span id='inner' class='read'></span></div>
                <span id='tail' class='read'></span>"#));
            for (id, expected) in [("scope", "8|"), ("inner", "8.1|"), ("tail", "9|")] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                assert_eq!(node.style.before_content, expected, "{visibility}: {id}");
            }
            let scope = doc.get_node(doc.get_element_by_id("scope").unwrap()).unwrap();
            assert_eq!(scope.style.after_content, "8.1|", "{visibility}");
            assert!(!scope.style.box_.contain_style, "implicit containment is a used effect");
            assert!(scope.style.rare().contain.is_empty());
        }
    }

    #[test]
    fn hidden_and_auto_restore_quote_depth_without_resetting_entry_depth() {
        for visibility in ["hidden", "auto"] {
            let doc = crate::parse_html(&format!(r#"<style>
                body {{ quotes:"[" "]" "{{" "}}" }}
                #scope {{ content-visibility:{visibility} }}
                #first::before, #scope::before, #inner::before {{ content:open-quote }}
                #scope::after, #tail::before {{ content:close-quote }}
                </style><span id='first'></span><div id='scope'><span id='inner'></span></div>
                <span id='tail'></span>"#));
            for (id, expected) in [("first", "["), ("scope", "{"), ("inner", "{"), ("tail", "]")] {
                let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
                assert_eq!(node.style.before_content, expected, "{visibility}: {id}");
            }
            let scope = doc.get_node(doc.get_element_by_id("scope").unwrap()).unwrap();
            assert_eq!(scope.style.after_content, "}", "{visibility}");
        }
    }

    #[test]
    fn implicit_containment_respects_applicability_and_explicit_style_containment() {
        for visibility in [crate::types::ContentVisibility::Hidden, crate::types::ContentVisibility::Auto] {
            for display in [Display::Block, Display::InlineBlock, Display::FlowRoot,
                Display::Flex, Display::InlineFlex, Display::Grid, Display::InlineGrid,
                Display::ListItem, Display::TableCaption]
            {
                let mut node = crate::types::WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.box_.display = display;
                style.box_.content_visibility = visibility;
                assert!(generated_content_has_style_containment(&node), "{visibility:?} {display:?}");
                std::sync::Arc::make_mut(&mut node.style).box_.content_visibility = crate::types::ContentVisibility::Visible;
                assert!(!generated_content_has_style_containment(&node));
                std::sync::Arc::make_mut(&mut node.style).box_.contain_style = true;
                assert!(generated_content_has_style_containment(&node));
            }
            for display in [Display::None, Display::Contents, Display::Inline, Display::Ruby,
                Display::RubyText, Display::Table, Display::TableRow, Display::TableCell,
                Display::TableHeaderCell, Display::TableRowGroup, Display::TableHeaderGroup,
                Display::TableFooterGroup, Display::TableColumn, Display::TableColumnGroup]
            {
                let mut node = crate::types::WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.box_.display = display;
                style.box_.content_visibility = visibility;
                assert!(!generated_content_has_style_containment(&node), "{visibility:?} {display:?}");
                std::sync::Arc::make_mut(&mut node.style).box_.contain_style = true;
                assert_eq!(generated_content_has_style_containment(&node),
                    !matches!(display, Display::None | Display::Contents));
            }
        }
    }

    #[test]
    fn content_visibility_does_not_scope_elements_without_a_principal_box() {
        for visibility in ["hidden", "auto"] {
            // css-lists-3 §4.5: neither a `display: contents` nor a
            // `display: none` scope generates a box, so its own increment
            // does nothing (WPT counter-reset-increment-set-display-contents;
            // Chrome 156); the contents scope's child still counts.
            for (display, expected) in [("contents", "9"), ("none", "8")] {
                let doc = crate::parse_html(&format!(r#"<style>
                    body {{ counter-reset:n 7 }}
                    #scope {{ content-visibility:{visibility}; display:{display}; counter-increment:n }}
                    #inner, #tail {{ counter-increment:n }}
                    #tail::before {{ content:counter(n) }}
                    </style><div id='scope'><span id='inner'></span></div><span id='tail'></span>"#));
                let tail = doc.get_node(doc.get_element_by_id("tail").unwrap()).unwrap();
                assert_eq!(tail.style.before_content, expected, "{visibility} {display}");
            }
        }
    }

    #[test]
    fn nested_visibility_boundaries_scope_marker_counters_and_quotes() {
        let doc = crate::parse_html(r#"<style>
            body { counter-reset:n 5; quotes:"[" "]" "{" "}" }
            .read { display:list-item; counter-increment:n }
            .read::marker { content:counters(n,".") open-quote }
            #scope { content-visibility:auto }
            #nested { content-visibility:hidden }
            </style><div id='scope' class='read'><div id='nested' class='read'>
            <div id='deep' class='read'></div></div><div id='second' class='read'></div></div>
            <div id='tail' class='read'></div>"#);
        for (id, expected) in [("scope", "6["), ("nested", "6.1{"),
            ("deep", "6.1.1{"), ("second", "6.2{"), ("tail", "7[")]
        {
            let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(node.style.marker_content, expected, "{id}");
        }
    }

    #[test]
    fn incremental_visibility_containment_replays_clean_siblings_and_visibility_changes() {
        for visibility in ["hidden", "auto"] {
            let mut root = crate::types::WebCore::new("main");
            root.node_id = 1;
            let mut scope = crate::types::WebCore::new("div");
            scope.node_id = 2;
            let mut inner = crate::types::WebCore::new("i");
            inner.node_id = 3;
            scope.children.push(inner);
            let mut tail = crate::types::WebCore::new("b");
            tail.node_id = 4;
            root.children.extend([scope, tail]);
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add(&format!(r#"
                main {{ display:block; counter-reset:n 7 }}
                div {{ display:block; content-visibility:{visibility}; counter-increment:n }}
                i,b {{ counter-increment:n }} i:hover {{ counter-increment:n 4 }}
                div::before,i::before,b::before,div::after {{ content:counters(n,".") }}"#));
            sheet.rebuild_index();
            crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
            assert_eq!(root.children[0].children[0].style.before_content, "8.1");
            assert_eq!(root.children[1].style.before_content, "9");
            crate::css::clear_cascade_dirty(&mut root);
            root.children[0].children[0].cascade_dirty = true;
            root.children[0].has_dirty_descendant = true;
            root.has_dirty_descendant = true;
            crate::css::apply_cascade_incremental(&mut root, &sheet, None, 16.0,
                800.0, 600.0, 0, false, &std::collections::HashSet::from([3]));
            assert_eq!(root.children[0].children[0].style.before_content, "8.4", "{visibility}");
            assert_eq!(root.children[0].style.after_content, "8.4", "{visibility}");
            assert_eq!(root.children[1].style.before_content, "9", "{visibility}");
            std::sync::Arc::make_mut(&mut root.children[0].style).box_.content_visibility =
                crate::types::ContentVisibility::Visible;
            resolve_document_generated_content(&mut root, &sheet);
            assert_eq!(root.children[0].children[0].style.before_content, "12");
            assert_eq!(root.children[1].style.before_content, "13");
        }
    }
}

#[cfg(test)]
mod generated_pseudo_preflight_tests {
    use super::*;

    #[test]
    fn typed_registration_state_and_pseudo_use_supplied_viewport_and_query_context() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @property --space { syntax: "<length>"; inherits: false; initial-value: 3px; }
            .target { content: "x"; font-size: 30px;
                --space: calc(1em + 1rem + 1vw + 1cqw); width: var(--space); }
        "#);
        sheet.rebuild_index();
        assert!(sheet.rules.iter().any(|rule| rule.compiled_decls.iter()
            .any(|(id, _)| *id == properties::PropertyId::Width)));
        let context = super::super::registered_properties::RegisteredValueContext {
            font: 20.0, root_font: 10.0, width: 900.0, height: 600.0,
            query: QueryContainerSizes { width: Some(400.0), ..Default::default() },
            axes: ViewportAxes::Horizontal,
            color: Color::BLACK,
        };
        let mut base = ComputedStyle::default();
        base.font.font_size = CssLength::Px(20.0);
        let vars = crate::types::var_map::VarMap::new();
        let mut state = base.clone();
        apply_state_matched_rules(&mut state, &mut matches(&sheet), &sheet, &vars,
            Some(&base), None, &vars, context, false, None, None, None, None, None);
        assert_eq!(state.box_.width, CssLength::Px(53.0));
        let (_, pseudo) = build_pseudo_style_shared(&mut matches(&sheet), &base, &vars,
            &crate::dom::attrs::AttrMap::new(), &sheet.rules,
            &PseudoRegistrationContext { registrations: &sheet.registered_properties, values: context },
        ).unwrap();
        assert_eq!(pseudo.box_.width, CssLength::Px(53.0));
        assert_eq!(pseudo.custom_props.get("--space").map(String::as_str), Some("53px"));
    }

    #[test]
    fn marker_content_keywords_survive_variables_and_layer_rollback() {
        let doc = crate::parse_html(r#"<style>
            @layer base, top;
            section { display:list-item; list-style-position:inside; --marker:none }
            #none::marker { content:none }
            #normal::marker { content:NORMAL }
            #variable::marker { content:var(--marker) }
            #empty::marker { content:"" }
            @layer base { #rollback::marker { content:none } }
            @layer top { #rollback::marker { content:revert-layer } }
            section::before { content:none }
            section::after { content:normal }
            </style><section id=none>child</section><section id=normal>child</section>
            <section id=variable>child</section><section id=empty>child</section>
            <section id=rollback>child</section>"#);
        for (id, source) in [("none", "none"), ("normal", "normal"), ("variable", "none"),
            ("empty", "\"\""), ("rollback", "none")]
        {
            let item = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(item.style.marker_style.as_ref().unwrap().rare().content, source, "{id}");
            assert!(item.style.before_style.is_none() && item.style.after_style.is_none(),
                "none/normal must not generate before/after boxes");
            if source == "none" {
                assert!(!item.children.iter().any(|node| node.tag == "::marker"),
                    "explicit none must not fall back to the default marker");
            }
        }
    }

    #[test]
    fn marker_content_keywords_on_originating_element_keep_default_marker() {
        let doc = crate::parse_html(r#"<style>
            section { display:list-item; list-style-position:inside; list-style-type:disc }
            #none { content:none } #normal { content:normal }
            </style><section id=baseline>child</section><section id=none>child</section>
            <section id=normal>child</section>"#);
        let baseline = doc.get_node(doc.get_element_by_id("baseline").unwrap()).unwrap();
        let marker = baseline.children.iter().find(|node| node.tag == "::marker").unwrap();
        assert!(!marker.text.is_empty());
        for id in ["none", "normal"] {
            let item = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
            let actual = item.children.iter().find(|node| node.tag == "::marker").unwrap();
            assert_eq!(actual.text, marker.text, "{id}");
        }
    }

    #[test]
    fn marker_source_is_separate_from_materialized_generated_text_and_templates() {
        let doc = crate::parse_html(r#"<style>
            section { display:list-item; counter-reset:n 4; quotes:"[" "]" }
            section::marker { content:none }
            section::before { content:open-quote counter(n) ":" attr(data-label) }
            section::after { content:close-quote }
            </style><section id='item' data-label='X'><p>child</p></section>"#);
        let item = doc.get_node(doc.get_element_by_id("item").unwrap()).unwrap();
        assert_eq!(item.style.marker_style.as_ref().unwrap().rare().content, "none");
        let mut pending = vec![item];
        let mut pseudos = Vec::new();
        while let Some(node) = pending.pop() {
            if matches!(node.tag.as_str(), "::before" | "::after") {
                pseudos.push(node);
            }
            pending.extend(node.children.iter().rev());
        }
        assert_eq!(pseudos.len(), 2);
        assert_eq!(pseudos[0].text, "[4:X");
        assert_eq!(pseudos[1].text, "]");
        for pseudo in pseudos {
            assert!(pseudo.style.rare().content.is_empty(), "{} leaked source", pseudo.tag);
            assert!(!pseudo.style.rare().content_template.is_empty(),
                "{} lost its dynamic template", pseudo.tag);
        }
    }

    #[test]
    fn generated_url_content_uses_image_children_and_preserves_only_matching_sources() {
        use crate::types::GeneratedContentPart::Image;
        let url = "data:image/svg+xml,%3Csvg%20width='20'%20height='20'/%3E";
        let authored = format!("url(\"{url}\") / \"Profile\"");
        assert_eq!(parse_content_parts(&authored, None), vec![Image(url.to_string())]);
        let mut pseudo_style = ComputedStyle::default();
        assert!(resolve_generated_content(&authored,
            &crate::dom::attrs::AttrMap::new(), &mut pseudo_style, &HashMap::new(), &Stylesheet::default()).is_empty());
        let mut root = crate::types::WebCore::new("i");
        let style = std::sync::Arc::make_mut(&mut root.style);
        style.before_style = Some(std::sync::Arc::new(pseudo_style.clone()));
        style.after_style = Some(std::sync::Arc::new(pseudo_style));
        build_pseudo_element_boxes(&mut root);
        assert_eq!(root.children.len(), 2);
        for pseudo in &root.children {
            assert!(matches!(pseudo.tag.as_str(), "::before" | "::after"));
            assert_eq!(pseudo.children.len(), 1);
            let image = &pseudo.children[0];
            assert_eq!(image.tag, "img");
            assert!(image.generated_content_image);
            assert_eq!(image.attributes.get("src").map(String::as_str), Some(url));
            assert_ne!(image.node_id, 0);
            assert!(pseudo.text.is_empty());
        }
        let original_id = root.children[0].children[0].node_id;
        let pixels = std::sync::Arc::new(vec![255u8; 16]);
        root.children[0].children[0].image_data = Some(pixels.clone());
        root.children[0].children[0].image_width = 2;
        root.children[0].children[0].image_height = 2;
        build_pseudo_element_boxes(&mut root);
        let image = &root.children[0].children[0];
        assert_eq!(image.node_id, original_id);
        assert!(image.generated_content_image);
        assert!(std::sync::Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
        std::sync::Arc::make_mut(&mut root.style).before_style.as_mut().map(std::sync::Arc::make_mut).unwrap()
            .rare_mut().content_template = vec![Image("other.svg".to_string())];
        build_pseudo_element_boxes(&mut root);
        let changed = &root.children[0].children[0];
        assert_ne!(changed.node_id, original_id);
        assert!(changed.image_data.is_none());
        assert_eq!(changed.image_width, 0);
    }

    fn matches(sheet: &Stylesheet) -> Vec<(u32, usize, Option<u32>)> {
        sheet.rules.iter().enumerate()
            .map(|(index, rule)| (rule.specificity, index, None))
            .collect()
    }

    #[test]
    fn pseudo_rollback_snapshots_keep_substituted_keywords_and_registration_defaults() {
        for important in [false, true] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(r#"@property --space {syntax:"<length>";inherits:false;initial-value:3px}"#);
            if important {
                sheet.parse_and_add_author(".target{width:30px!important;color:red!important}@layer rollback{.target{width:var(--rollback)!important;color:var(--rollback)!important}}");
            } else {
                sheet.parse_and_add_author("@layer first,rollback;@layer first{.target{width:var(--space);color:red}}@layer rollback{.target{width:var(--rollback);color:var(--rollback)}}");
            }
            sheet.rebuild_index();
            let mut base = ComputedStyle::default();
            base.box_.width = CssLength::Px(999.0);
            base.text.color = Color::rgb(0, 0, 255);
            let vars = crate::types::var_map::VarMap::from([
                ("--rollback".into(), "revert-layer".into()),
                ("--space".into(), "20px".into()),
            ]);
            let (_, pseudo) = build_pseudo_style_shared(&mut matches(&sheet), &base, &vars,
                &crate::dom::attrs::AttrMap::new(), &sheet.rules,
                &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                    values: super::super::registered_properties::RegisteredValueContext::default() },
            ).unwrap();
            assert_eq!(pseudo.text.color, Color::rgb(255, 0, 0), "important={important}");
            assert_eq!(pseudo.box_.width, CssLength::Px(if important {30.0} else {3.0}));
            assert_eq!(pseudo.custom_props.get("--space").map(String::as_str), Some("3px"));
        }
    }

    #[test]
    fn pseudo_filtered_important_matches_preserve_origin_layer_and_custom_property_order() {
        for ua_important in [false, true] {
            let mut sheet = Stylesheet::default();
            if ua_important {
                sheet.parse_and_add(".target{color:purple!important}");
            }
            sheet.parse_and_add_author("@layer first,second;@layer first{.target{--ink:green!important}}@layer second{.target{--ink:red!important}}.target{color:var(--ink);background:blue}");
            sheet.rebuild_index();
            let base = ComputedStyle::default();
            let vars = crate::types::var_map::VarMap::new();
            let (_, pseudo) = build_pseudo_style_shared(&mut matches(&sheet), &base, &vars,
                &crate::dom::attrs::AttrMap::new(), &sheet.rules,
                &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                    values: super::super::registered_properties::RegisteredValueContext::default() },
            ).unwrap();
            assert_eq!(pseudo.text.color, if ua_important { Color::rgb(128, 0, 128) }
                else { Color::rgb(0, 128, 0) });
            assert_eq!(pseudo.background.background_color, Color::rgb(0, 0, 255));
        }
    }

    #[test]
    fn generated_pseudo_skips_tailwind_reset_without_content() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            *::before, *::after {
                --tw-content: "";
                --tw-ring-color: rgb(var(--ink) / 0.5);
                --tw-shadow: 0 0 #0000;
                border-width: 0;
                box-sizing: border-box;
                counter-increment: unused;
            }
        "#);
        let base = ComputedStyle::default();
        let vars = crate::types::var_map::VarMap::from([("--ink".to_string(), "30 60 90".to_string())]);
        let attrs = crate::dom::attrs::AttrMap::new();
        let mut matched = matches(&sheet);
        assert!(!matched.is_empty());
        let original = matched.clone();
        let legacy = build_pseudo_style_shared(
            &mut matched.clone(), &base, &vars, &attrs, &sheet.rules,
            &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                values: super::super::registered_properties::RegisteredValueContext::default() },
        ).expect("unconditional builder constructs the reset style");
        assert!(legacy.0.is_none());
        assert!(build_generated_pseudo_style(
            &mut matched, &base, &vars, &attrs, &sheet.rules,
            &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                values: super::super::registered_properties::RegisteredValueContext::default() },
            &mut rule_plan::RulePlanCache::default(),
        ).is_none());
        assert_eq!(matched, original, "skip must precede sorting and construction");
    }

    #[test]
    fn generated_pseudo_authored_content_matches_shared_builder() {
        for (declarations, expected) in [
            (r#"content: var(--label);"#, Some("variable")),
            (r#"content: "";"#, Some("")),
            (r#"content: attr(data-label);"#, Some("attribute")),
            (r#"content: none; content: "important" !important;"#, Some("important")),
            ("content: initial;", None),
            ("content: unset;", None),
            ("content: inherit;", None),
            ("content: revert;", None),
            ("content: revert-layer;", None),
            ("all: initial;", None),
            ("all: unset !important;", None),
        ] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("*::before {{ {declarations} }}"));
            let base = ComputedStyle::default();
            let vars = crate::types::var_map::VarMap::from([("--label".to_string(), "\"variable\"".to_string())]);
            let mut attrs = crate::dom::attrs::AttrMap::new();
            attrs.insert("data-label", "attribute");
            let matched = matches(&sheet);
            assert!(generated_pseudo_may_have_content(&matched, &sheet.rules),
                "authored declaration must not be skipped: {declarations}");
            let legacy = build_pseudo_style_shared(
                &mut matched.clone(), &base, &vars, &attrs, &sheet.rules,
                &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                    values: super::super::registered_properties::RegisteredValueContext::default() },
            );
            let actual = build_generated_pseudo_style(
                &mut matched.clone(), &base, &vars, &attrs, &sheet.rules,
                &PseudoRegistrationContext { registrations: &sheet.registered_properties,
                    values: super::super::registered_properties::RegisteredValueContext::default() },
                &mut rule_plan::RulePlanCache::default(),
            );
            assert!(actual == legacy, "preflight changed cascade: {declarations}");
            if let Some(expected) = expected {
                let (content, mut style) = actual.expect("authored content style");
                let resolved = resolve_generated_content(
                    &content.expect("authored content"), &attrs, &mut style, &HashMap::new(),
                    &sheet,
                );
                assert_eq!(resolved, expected, "{declarations}");
            }
        }
    }

    #[test]
    fn generated_pseudo_preflight_keeps_compiled_content_in_both_tiers() {
        for important in [false, true] {
            let mut rule = CssRule::default();
            let tier = if important { &mut rule.compiled_important } else { &mut rule.compiled_decls };
            tier.push((properties::PropertyId::Content, crate::types::CssValue::Initial));
            assert!(generated_pseudo_may_have_content(&[(0, 0, None)], &[rule]));
        }
    }
}

/// Generated replacements share ordinary element image loading and decoding.
fn generated_content_image(
    url: &str,
    parent_style: &ComputedStyle,
    previous: Option<&crate::types::WebCore>,
) -> crate::types::WebCore {
    let previous = previous.filter(|child| child.tag == "img"
        && child.attributes.get("src").is_some_and(|src| src == url));
    let mut image = previous.cloned()
        .unwrap_or_else(|| crate::types::WebCore::new("img"));
    image.attributes.insert("src".to_string(), url.to_string());
    image.generated_content_image = true;
    if image.node_id == 0 {
        image.node_id = crate::dom::arena::next_shadow_node_id();
    }
    let mut style = ComputedStyle::default();
    style.inherit_from(parent_style);
    image.style = std::sync::Arc::new(style);
    image
}

/// The resolution of the `image-set()` token of a `content` list that chose
/// `url`, or 1.0 for a plain image (css-images-4 §5.1).
fn generated_image_set_density(style: &ComputedStyle, url: &str) -> f32 {
    let rare = style.rare();
    // A lone image keeps its option's resolution on the parsed value.
    if let Some(image) = rare.content_value.as_ref().and_then(|value| value.image.as_ref())
        && !image.gradient && &*image.url == url
    {
        return image.resolution();
    }
    super::property_defs::split_top_level_whitespace(&rare.content).into_iter()
        .take_while(|token| *token != "/")
        .filter_map(super::property_defs::content_image_set_choice)
        .find(|(part, _)| matches!(part, crate::types::GeneratedContentPart::Image(chosen) if chosen == url))
        .map(|(_, resolution)| if resolution.is_finite() && resolution > 0.0 { resolution } else { 1.0 })
        .unwrap_or(1.0)
}

/// Filter Effects 1 §FilterCSSImageValue: the `filter(url(…), <filters>)`
/// token of a `content` list whose image is `url`. The first such token
/// wins when two filter the same URL.
fn generated_image_filter(content: &str, url: &str) -> Option<String> {
    use super::property_defs::{filter_image_source, parse_background_image_layer, ParsedBackgroundImage};
    super::property_defs::split_top_level_whitespace(content).into_iter()
        .take_while(|token| *token != "/")
        .filter(|token| filter_image_source(token))
        .find(|token| matches!(parse_background_image_layer(token),
            Some(ParsedBackgroundImage::ImageSet { url: ref image, .. }) if image == url))
        .map(str::to_string)
}

/// A generated image from a `filter()` keeps that whole source in its own
/// `content`, where the image painter reads it
/// (`display_list_builder::filter_image_chain`). The content does not
/// replace the image: `checked_content_image` skips generated images.
fn set_generated_image_filter(image: &mut crate::types::WebCore, content: &str, url: &str) {
    if let Some(source) = generated_image_filter(content, url) {
        std::sync::Arc::make_mut(&mut image.style).rare_mut().content = source;
    }
}

/// css-content-3 §content: each `<image>` of a content list is an inline
/// anonymous replaced element. A gradient among other parts becomes one, an
/// element replaced by that gradient (`checked_content_image` through its own
/// `content`); with no natural size it takes CSS 2.1's 300×150 default, as a
/// lone unsized gradient pseudo does. Chrome 154 paints nothing for it.
fn generated_content_gradient(
    source: &str,
    parent_style: &ComputedStyle,
    previous: Option<&crate::types::WebCore>,
) -> crate::types::WebCore {
    let mut child = previous.filter(|child| child.tag == GENERATED_GRADIENT_TAG).cloned()
        .unwrap_or_else(|| crate::types::WebCore::new(GENERATED_GRADIENT_TAG));
    if child.node_id == 0 { child.node_id = crate::dom::arena::next_shadow_node_id(); }
    child.text.clear();
    let mut style = ComputedStyle::default();
    style.inherit_from(parent_style);
    style.rare_mut().content = source.to_string();
    child.style = std::sync::Arc::new(style);
    child
}

/// The element a content-list gradient part materializes as.
pub(crate) const GENERATED_GRADIENT_TAG: &str = "span";

fn generated_content_children(
    parts: &[crate::types::GeneratedContentPart],
    style: &ComputedStyle,
    previous: &[crate::types::WebCore],
) -> Vec<crate::types::WebCore> {
    use crate::types::GeneratedContentPart::{Text, Image, CounterImage};
    let mut children = Vec::new();
    let mut merged = Vec::new();
    super::apply::append_generated_parts(&mut merged, parts.to_vec());
    for (index, part) in merged.iter().enumerate() {
        let old = previous.get(index);
        let child = match part {
            Image(url) | CounterImage(url) => {
                let mut image = generated_content_image(url, style, old);
                image.counter_symbol_image = matches!(part, CounterImage(_));
                if matches!(part, Image(_)) {
                    let rare = style.rare();
                    let content = if rare.content.is_empty() {
                        rare.content_image_filters.as_deref().unwrap_or_default()
                    } else { rare.content.as_str() };
                    set_generated_image_filter(&mut image, content, url);
                    // css-images-4 §5.1: an `image-set()` option's resolution
                    // divides the generated image's natural size, as it does
                    // for an element replaced by `content` (WPT
                    // `image-set-resolution-001` for `::before`).
                    image.image_source_density = generated_image_set_density(style, url);
                }
                image
            }
            crate::types::GeneratedContentPart::Gradient(source) => generated_content_gradient(source, style, old),
            Text(text) => {
                let mut child = old.filter(|child| child.tag == "#text").cloned()
                    .unwrap_or_else(|| crate::types::WebCore::new("#text"));
                if child.node_id == 0 { child.node_id = crate::dom::arena::next_shadow_node_id(); }
                child.text = text.clone();
                let mut inherited = ComputedStyle::default();
                inherited.inherit_from(style);
                child.style = std::sync::Arc::new(inherited);
                child
            }
            _ => continue,
        };
        children.push(child);
    }
    children
}

fn generated_image_parts(style: &ComputedStyle) -> &[crate::types::GeneratedContentPart] {
    if !style.rare().resolved_counter_parts.is_empty() {
        &style.rare().resolved_counter_parts
    } else { &style.rare().content_template }
}

fn parts_have_images(parts: &[crate::types::GeneratedContentPart]) -> bool {
    use crate::types::GeneratedContentPart::{Image, CounterImage, Gradient};
    // A lone gradient replaces the pseudo itself (`checked_content_image`).
    parts.iter().any(|part| matches!(part, Image(_) | CounterImage(_)))
        || parts.len() > 1 && parts.iter().any(|part| matches!(part, Gradient(_)))
}

/// Keep pseudo construction outside the recursive cascade's stack frame.
/// Whether a `::first-letter` style needs a generated box rather than a
/// styled text run: it floats, or it paints a box of its own.
/// Whether any `background-image` layer is not `none` (css-backgrounds-3
/// §3.3): a `url()`, a gradient or a `paint()` image (css-paint-api-1 §5),
/// in the first layer or a later one.
fn has_background_image_layer(style: &ComputedStyle) -> bool {
    use crate::css::paint_function::is_paint_source;
    let background = &style.background;
    !background.background_image_url.is_empty()
        || background.gradient_type != crate::types::GradientType::None
        || is_paint_source(style.rare().background_image_source.as_deref())
        || style.rare().additional_background_layers.iter().any(|layer| !layer.image_url.is_empty()
            || layer.gradient_type != crate::types::GradientType::None
            || is_paint_source(layer.image_source.as_deref()))
}

pub(crate) fn first_letter_needs_box(style: &ComputedStyle) -> bool {
    // `CssLength::Zero` is the initial margin/padding: a letter with only
    // colour or font values stays an inline run, not a box.
    let nonzero = |length: &CssLength| !length.is_auto() && !matches!(length, CssLength::Zero)
        && !matches!(length, CssLength::Px(v) if *v == 0.0);
    let border = &style.border;
    let spacing = &style.spacing;
    style.box_.float != Float::None
        // Opacity groups the letter's box (WPT `first-letter-opacity-001`).
        || style.effects.opacity < 1.0
        || style.background.background_color.a > 0
        || has_background_image_layer(style)
        || [(&border.border_top_width, border.border_top_style), (&border.border_right_width, border.border_right_style),
            (&border.border_bottom_width, border.border_bottom_style), (&border.border_left_width, border.border_left_style)]
            .into_iter().any(|(width, style)| nonzero(width) && !matches!(style, BorderStyle::None | BorderStyle::Hidden))
        || [&spacing.padding_top, &spacing.padding_right, &spacing.padding_bottom, &spacing.padding_left,
            &spacing.margin_top, &spacing.margin_right, &spacing.margin_bottom, &spacing.margin_left]
            .into_iter().any(nonzero)
}

pub(crate) fn build_pseudo_element_boxes(root: &mut crate::types::WebCore) {
    fn has_content_image(style: Option<&std::sync::Arc<ComputedStyle>>) -> bool {
        // A lone gradient or `cross-fade()` makes the pseudo itself a replaced
        // box (`checked_content_image`), sized by its natural size or the
        // 300×150 default object size (css-images-3 §5.2) even when inline.
        style.is_some_and(|style| parts_have_images(generated_image_parts(style))
            || matches!(generated_image_parts(style), [crate::types::GeneratedContentPart::Gradient(_)]))
    }

    /// CSS animations and transitions target a pseudo-element's own box
    /// (css-animations-1 §3, css-transitions-1 §3), so a pseudo-element with
    /// either materializes as a node the effect runtime can sample.
    fn has_effects(style: Option<&std::sync::Arc<ComputedStyle>>) -> bool {
        style.is_some_and(|style| style.rare().animations.iter().any(|a| !a.name.is_empty() && a.name != "none")
            || style.rare().transitions.iter().any(|t| t.property != "none"
                && t.duration_ms.max(0.0) + t.delay_ms > 0.0))
    }

    fn populate_content_images(
        pseudo_box: &mut crate::types::WebCore,
        existing: Option<&crate::types::WebCore>,
    ) {
        let parts = generated_image_parts(&pseudo_box.style);
        if !parts_have_images(parts) { return; }
        let children = generated_content_children(parts, &pseudo_box.style,
            existing.map(|node| node.children.as_slice()).unwrap_or(&[]));
        pseudo_box.text.clear();
        pseudo_box.children = children;
    }

    fn wrap_layout_item_pseudo_text(pseudo_box: &mut crate::types::WebCore) {
        if (pseudo_box.text.is_empty() && pseudo_box.style.rare().content_template.is_empty())
            || !matches!(
                pseudo_box.style.box_.display,
                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
            )
        {
            return;
        }
        let mut text_box = crate::types::WebCore::new("#text");
        text_box.node_id = crate::dom::arena::next_shadow_node_id();
        text_box.text = std::mem::take(&mut pseudo_box.text);
        let mut text_style = ComputedStyle::default();
        text_style.inherit_from(&pseudo_box.style);
        text_box.style = std::sync::Arc::new(text_style);
        pseudo_box.children.push(text_box);
    }

    fn mark_pseudo_layout_dirty(node: &mut crate::types::WebCore) {
        mark_cascade_structure_dirty(node);
    }

    /// css-lists-3 §3: a `::before`/`::after` with `display: list-item`
    /// is a list item, so an inside marker is an inline box ahead of its
    /// content, as for an element (Chrome 156; WPT
    /// `css-lists/nested-marker-styling.html` without the nested rules).
    /// Without this the marker painted at the box origin over the text.
    /// An outside text marker is a marker box too, as for an element
    /// (`outside_text_marker`; WPT css-lists `nested-marker`: the
    /// `::before::marker` and the item's own marker paint alike).
    fn add_pseudo_list_item_marker(pseudo_box: &mut crate::types::WebCore) {
        if !pseudo_box.style.is_list_item()
            || (pseudo_box.style.used_list_style_position() != ListStylePosition::Inside
                && !outside_text_marker(pseudo_box))
        {
            return;
        }
        if !pseudo_box.text.is_empty() {
            let mut text_box = crate::types::WebCore::new("#text");
            text_box.node_id = crate::dom::arena::next_shadow_node_id();
            text_box.text = std::mem::take(&mut pseudo_box.text);
            let mut text_style = ComputedStyle::default();
            text_style.inherit_from(&pseudo_box.style);
            text_box.style = std::sync::Arc::new(text_style);
            pseudo_box.children.push(text_box);
        }
        sync_inside_text_marker(pseudo_box);
    }

    fn preserve_unchanged_pseudo_layout(
        pseudo_box: &mut crate::types::WebCore,
        existing: &mut crate::types::WebCore,
    ) {
        preserve_cascade_pseudo_layout(pseudo_box, existing);
    }

    fn preserve_loaded_pseudo_resources(
        pseudo_box: &mut crate::types::WebCore,
        existing: Option<&crate::types::WebCore>,
    ) {
        let Some(existing) = existing else {
            return;
        };
        fn background_layer_urls_match(
            a: &[crate::types::BackgroundLayer],
            b: &[crate::types::BackgroundLayer],
        ) -> bool {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(left, right)| left.image_url == right.image_url)
        }
        if pseudo_box.style.background.background_image_url == existing.style.background.background_image_url {
            pseudo_box.bg_image_data = existing.bg_image_data.clone();
            pseudo_box.bg_image_width = existing.bg_image_width;
            pseudo_box.bg_image_height = existing.bg_image_height;
            pseudo_box.bg_image_ratio_only = existing.bg_image_ratio_only;
            pseudo_box.bg_image_resolution = existing.bg_image_resolution;
        }
        if background_layer_urls_match(
            &pseudo_box.style.rare().additional_background_layers,
            &existing.style.rare().additional_background_layers,
        ) {
            pseudo_box.additional_bg_images = existing.additional_bg_images.clone();
        }
        pseudo_box.svg_background_sources = existing.svg_background_sources.iter()
            .filter(|source| source.matches_source(&pseudo_box.style)).cloned().collect();
        if pseudo_box.style.rare().mask_image_url == existing.style.rare().mask_image_url
            && pseudo_box.style.rare().additional_mask_images
                == existing.style.rare().additional_mask_images
        {
            pseudo_box.mask_images = existing.mask_images.clone();
        }
    }

    /// A pseudo-element whose `unicode-bidi` brackets its content needs its
    /// own inline box: the line's UAX #9 controls open and close at inline
    /// boxes (css-writing-modes-4 §2.4.2), and owner-level generated text has
    /// none, so `::before { unicode-bidi: isolate }` reordered with the
    /// owner's text (WPT css-lists/list-style-type-string-006 reference).
    fn has_bidi_bracket(style: Option<&std::sync::Arc<ComputedStyle>>) -> bool {
        style.is_some_and(|style| style.box_.unicode_bidi != crate::types::UnicodeBidi::Normal)
    }

    /// A `paint()` image (css-paint-api-1 §5) in the generated box's
    /// background, border image or mask: the worklet paints it per box
    /// (keyed by the box's id, its input properties read from the box's
    /// own style), so the pseudo-element needs a box of its own; the
    /// owner's line items carry no id for it (WPT css-paint-api
    /// `style-before-pseudo`).
    fn has_paint_image(style: Option<&std::sync::Arc<ComputedStyle>>) -> bool {
        use crate::css::paint_function::is_paint_source;
        style.is_some_and(|style| {
            let rare = style.rare();
            is_paint_source(rare.background_image_source.as_deref())
                || rare.additional_background_layers.iter().any(|layer| is_paint_source(layer.image_source.as_deref()))
                || rare.mask_gradient.as_deref().is_some_and(|image| image.is_paint())
                || rare.additional_mask_images.iter().any(|layer| layer.gradient.as_deref().is_some_and(|image| image.is_paint()))
                || is_paint_source(Some(style.border.border_image_source.trim()))
        })
    }

    // The children of a flex/grid container or a `layout()` box are
    // blockified, so a generated ::before/::after is a box of its own
    // (css-layout-api-1 §3.1: WPT `layout-child/before-after`).
    let blockifies_children = blockifies_children(&root.style);
    let has_block_children = (root.style.before_style.is_some()
        || root.style.after_style.is_some())
        && crate::layout::inline_layout::has_in_flow_block_children(root);
    let pseudo_needs_inline_box = |style: Option<&std::sync::Arc<ComputedStyle>>| {
        style.as_ref().is_some_and(|ps| {
            matches!(
                ps.box_.display,
                Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            )
        })
    };
    let pseudo_needs_block_box =
        |style: Option<&std::sync::Arc<ComputedStyle>>| style.as_ref().is_some_and(|ps| ps.is_block_level());
    // css-ruby-1 §2.1: a pseudo-element displayed as a ruby box (a base, an
    // annotation, a container or a ruby) is a box of its own in the ruby's
    // pairing, not generated text of its owner (WPT css-ruby
    // `ruby-intra-level-whitespace-003`: `rbc::before { display: ruby-base }`).
    let pseudo_needs_ruby_box = |style: Option<&std::sync::Arc<ComputedStyle>>| style.as_ref().is_some_and(|ps|
        matches!(ps.box_.display, Display::Ruby | Display::RubyText)
            || ps.box_.ruby_part != crate::types::RubyPart::None);
    // Any positioned pseudo-element is a box of its own: relative/sticky
    // offsets move the generated box, not the owner's text (CSS 2.1 §9.3.1;
    // WPT css-contain contain-paint-008 `rt::after { position: relative }`).
    let before_is_positioned = root.style.before_style.as_ref()
        .is_some_and(|ps| ps.box_.position != Position::Static);
    let before_is_block = pseudo_needs_block_box(root.style.before_style.as_ref());
    let before_is_float = root.style.before_style.as_ref()
        .is_some_and(|ps| ps.box_.float != Float::None);
    // `before_style` is Some only when `content` generated the pseudo-element,
    // so it — not the generated TEXT, which is empty for `content: ""` — is
    // what says the box may exist.
    let before_generated = root.style.before_style.is_some();
    let before_is_atomic_inline = pseudo_needs_inline_box(root.style.before_style.as_ref());
    if before_generated
        && (blockifies_children
            || has_block_children
            || before_is_positioned
            || before_is_block
            || before_is_float
            || before_is_atomic_inline
            || pseudo_needs_ruby_box(root.style.before_style.as_ref())
            || (root.style.is_list_item()
                && root.style.used_list_style_position() == ListStylePosition::Inside)
            || has_content_image(root.style.before_style.as_ref())
            || has_effects(root.style.before_style.as_ref())
            || has_bidi_bracket(root.style.before_style.as_ref())
            || has_paint_image(root.style.before_style.as_ref()))
    {
        let existing = root.children.iter().position(|c| c.tag == "::before");
        let existing_node = existing.and_then(|idx| root.children.get(idx));
        let existing_node_id = existing_node.map(|node| node.node_id).filter(|id| *id != 0);
        let mut pseudo_box = crate::types::WebCore::new("::before");
        pseudo_box.node_id =
            existing_node_id.unwrap_or_else(crate::dom::arena::next_shadow_node_id);
        pseudo_box.text = root.style.before_content.clone();
        pseudo_box.tag = "::before".to_string();
        if let Some(ref ps) = root.style.before_style {
            pseudo_box.style = ps.clone();
        }
        if matches!(
            pseudo_box.style.box_.position,
            Position::Absolute | Position::Fixed
        ) || pseudo_box.style.box_.float != Float::None {
            blockify_out_of_flow(std::sync::Arc::make_mut(&mut pseudo_box.style));
        }
        // Compare retained geometry in the same computed display state
        // that cascade_children gives existing flex/grid items.
        blockify_for_parent(&root.style, &mut pseudo_box.style);
        wrap_layout_item_pseudo_text(&mut pseudo_box);
        populate_content_images(&mut pseudo_box, existing_node);
        add_pseudo_list_item_marker(&mut pseudo_box);
        preserve_loaded_pseudo_resources(&mut pseudo_box, existing_node);
        if let Some(idx) = existing {
            let mut previous = root.children.remove(idx);
            preserve_unchanged_pseudo_layout(&mut pseudo_box, &mut previous);
        }
        mark_pseudo_layout_dirty(&mut pseudo_box);
        root.children.insert(0, pseudo_box);
        mark_pseudo_layout_dirty(root);
        std::sync::Arc::make_mut(&mut root.style).before_content = String::new();
    } else {
        if let Some(idx) = root.children.iter().position(|c| c.tag == "::before") {
            root.children.remove(idx);
            mark_pseudo_layout_dirty(root);
        }
    }
    // Any positioned pseudo-element is a box of its own: relative/sticky
    // offsets move the generated box, not the owner's text (CSS 2.1 §9.3.1;
    // WPT css-contain contain-paint-008 `rt::after { position: relative }`).
    let after_is_positioned = root.style.after_style.as_ref()
        .is_some_and(|ps| ps.box_.position != Position::Static);
    let after_is_block = pseudo_needs_block_box(root.style.after_style.as_ref());
    let after_is_float = root.style.after_style.as_ref()
        .is_some_and(|ps| ps.box_.float != Float::None);
    let after_generated = root.style.after_style.is_some();
    let after_is_atomic_inline = pseudo_needs_inline_box(root.style.after_style.as_ref());
    if after_generated
        && (blockifies_children
            || has_block_children
            || after_is_positioned
            || after_is_block
            || after_is_float
            || after_is_atomic_inline
            || pseudo_needs_ruby_box(root.style.after_style.as_ref())
            || has_content_image(root.style.after_style.as_ref())
            || has_effects(root.style.after_style.as_ref())
            || has_bidi_bracket(root.style.after_style.as_ref())
            || has_paint_image(root.style.after_style.as_ref()))
    {
        let existing = root.children.iter().position(|c| c.tag == "::after");
        let existing_node = existing.and_then(|idx| root.children.get(idx));
        let existing_node_id = existing_node.map(|node| node.node_id).filter(|id| *id != 0);
        let mut pseudo_box = crate::types::WebCore::new("::after");
        pseudo_box.node_id =
            existing_node_id.unwrap_or_else(crate::dom::arena::next_shadow_node_id);
        pseudo_box.text = root.style.after_content.clone();
        pseudo_box.tag = "::after".to_string();
        if let Some(ref ps) = root.style.after_style {
            pseudo_box.style = ps.clone();
        }
        if matches!(
            pseudo_box.style.box_.position,
            Position::Absolute | Position::Fixed
        ) || pseudo_box.style.box_.float != Float::None {
            blockify_out_of_flow(std::sync::Arc::make_mut(&mut pseudo_box.style));
        }
        blockify_for_parent(&root.style, &mut pseudo_box.style);
        wrap_layout_item_pseudo_text(&mut pseudo_box);
        populate_content_images(&mut pseudo_box, existing_node);
        add_pseudo_list_item_marker(&mut pseudo_box);
        preserve_loaded_pseudo_resources(&mut pseudo_box, existing_node);
        if let Some(idx) = existing {
            let mut previous = root.children.remove(idx);
            preserve_unchanged_pseudo_layout(&mut pseudo_box, &mut previous);
        }
        mark_pseudo_layout_dirty(&mut pseudo_box);
        root.children.push(pseudo_box);
        mark_pseudo_layout_dirty(root);
        std::sync::Arc::make_mut(&mut root.style).after_content = String::new();
    } else {
        if let Some(idx) = root.children.iter().position(|c| c.tag == "::after") {
            root.children.remove(idx);
            mark_pseudo_layout_dirty(root);
        }
    }
    /// css-pseudo-4 §3.2: a floated `::first-letter` (a drop cap) is a float box
    /// holding the letter, and a letter with its own background, border,
    /// padding or margin an inline box; the paragraph's inline text then skips those bytes
    /// (`FirstLetterScope`). Covered: a block whose letter is in its first direct
    /// text, with no `::before`; with block-level children after that text,
    /// the box joins the anonymous block holding the first line
    /// (`wrap_mixed_children_in_anonymous_blocks`; WPT
    /// `first-letter-opacity-float-001`).
    fn build_floated_first_letter_box(root: &mut crate::types::WebCore) {
        let existing = root.children.iter().position(|c| c.tag == "::first-letter");
        let letter = root.style.first_letter_style.as_ref()
            .filter(|style| first_letter_needs_box(style))
            .filter(|_| !root.is_text_node() && root.style.before_style.is_none()
                && !root.children.iter().any(|c| c.tag == "::before"))
            .and_then(|style| {
                // As `first_letter_end`: white space, but not a C0 control
                // such as U+000B, which is the letter itself (WPT
                // first-letter-c0.tentative) although `str::trim` drops it.
                let space = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{C}')
                    || ch.is_whitespace() && !ch.is_control();
                // Comments generate no box (WPT `first-letter-and-whitespace`).
                let text = root.children.iter().filter(|c| c.tag != "::first-letter" && c.tag != "#comment")
                    .find(|c| !(c.is_text_node() && c.text.trim_matches(space).is_empty()))
                    .filter(|c| c.is_text_node())?;
                if crate::layout::inline_layout::preserved_break_before_first_letter(&text.text, text.style.text.white_space) {
                    return None;
                }
                let end = crate::layout::inline_layout::first_letter_end_in(&text.text,
                    text.style.font.content_dutch)?;
                Some((text.text[..end].trim_start_matches(space).to_string(), style.clone()))
            });
        let Some((letter, style)) = letter else {
            if let Some(idx) = existing {
                root.children.remove(idx);
                mark_pseudo_layout_dirty(root);
            }
            return;
        };
        let previous = existing.map(|idx| root.children.remove(idx));
        let mut letter_box = crate::types::WebCore::new("::first-letter");
        letter_box.node_id = previous.as_ref().map(|node| node.node_id).filter(|id| *id != 0)
            .unwrap_or_else(crate::dom::arena::next_shadow_node_id);
        letter_box.style = style;
        if letter_box.style.box_.float != Float::None {
            blockify_out_of_flow(std::sync::Arc::make_mut(&mut letter_box.style));
            letter_box.text = letter;
        } else {
            // An inline box records its fragments from its text children.
            let mut text = previous.as_ref().and_then(|node| node.children.first())
                .filter(|child| child.is_text_node()).cloned()
                .unwrap_or_else(|| crate::types::WebCore::new("#text"));
            if text.node_id == 0 { text.node_id = crate::dom::arena::next_shadow_node_id(); }
            text.text = letter;
            let mut inherited = ComputedStyle::default();
            inherited.inherit_from(&letter_box.style);
            text.style = std::sync::Arc::new(inherited);
            letter_box.children = vec![text];
        }
        mark_pseudo_layout_dirty(&mut letter_box);
        // An inline letter box sits where its letter is: after leading white
        // space and comments, which then collapse at the line start instead
        // of between the letter and the rest of its text (WPT
        // `first-letter-and-whitespace`, `<div>  <!---->AAB</div>`). A float
        // is out of flow, so its place does not matter.
        let at = if letter_box.style.box_.float != Float::None { 0 } else {
            let space = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{C}')
                || ch.is_whitespace() && !ch.is_control();
            root.children.iter().position(|c| c.tag != "#comment"
                && !(c.is_text_node() && c.text.trim_matches(space).is_empty())).unwrap_or(0)
        };
        root.children.insert(at, letter_box);
        mark_pseudo_layout_dirty(root);
    }
    build_floated_first_letter_box(root);
    sync_inside_text_marker(root);
}


fn sync_counter_image_marker(root: &mut crate::types::WebCore) -> Option<bool> {
    if let Some(changed) = sync_list_image_marker(root) { return Some(changed); }
    let marker_style = root.style.marker_style.as_deref().unwrap_or(&root.style);
    let source = root.style.marker_style.as_deref()
        .map_or("", |style| style.rare().content.trim());
    let authored = root.style.marker_style.is_some()
        && !matches!(source, "" | "normal" | "initial" | "unset");
    let parts = if authored { &marker_style.rare().resolved_counter_parts }
        else { &root.style.rare().resolved_counter_parts };
    if !root.style.is_list_item() || source == "none" || parts.is_empty()
        || (!authored && !root.style.text.list_style_image.is_empty()) { return None; }
    let mut style = ComputedStyle::default();
    style.inherit_from(marker_style);
    style.box_.display = Display::Inline;
    style.box_.unicode_bidi = marker_style.box_.unicode_bidi;
    style.rare_mut().resolved_counter_parts = parts.clone();
    if root.style.used_list_style_position() == ListStylePosition::Outside {
        style.box_.display = Display::Block;
        style.box_.position = Position::Absolute;
    }
    let existing = root.children.iter().position(|child| child.tag == "::marker");
    if let Some(index) = existing {
        if index == 0 && *root.children[index].style == style { return Some(false); }
    }
    let old = existing.map(|index| root.children.remove(index));
    let mut marker = crate::types::WebCore::new("::marker");
    marker.node_id = old.as_ref().map(|node| node.node_id).filter(|id| *id != 0)
        .unwrap_or_else(crate::dom::arena::next_shadow_node_id);
    marker.children = generated_content_children(parts, &style,
        old.as_ref().map(|node| node.children.as_slice()).unwrap_or(&[]));
    marker.style = std::sync::Arc::new(style);
    root.children.insert(0, marker);
    root.layout.layout_dirty = true;
    root.layout.intrinsic_dirty = true;
    root.layout.paint_dirty = true;
    root.layout.cached_intrinsic_w.set(f32::NAN);
    root.has_dirty_layout_descendant = true;
    Some(true)
}

pub(crate) fn default_marker_text(root: &crate::types::WebCore) -> String {
    if !root.style.marker_content.is_empty() { return root.style.marker_content.clone(); }
    let mut text = match root.style.text.list_style_type {
        ListStyleType::Disc => "\u{2022}".into(),
        ListStyleType::Circle => "\u{25e6}".into(),
        ListStyleType::Square => "\u{25aa}".into(),
        kind @ (ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed) => disclosure_symbol(
            kind == ListStyleType::DisclosureOpen, root.style.text.writing_mode, root.style.text.direction).into(),
        other => super::format_list_marker(other, root.style.list_index),
    };
    if matches!(root.style.text.list_style_type, ListStyleType::Disc | ListStyleType::Circle
        | ListStyleType::Square | ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed)
        && !text.is_empty() { text.push(' '); }
    text
}

/// Blink's `kCMarkerPaddingPx`: the gap between a `list-style-image` marker
/// and the list item's content, inside and outside, at every font size.
pub(crate) const LIST_IMAGE_MARKER_GAP_PX: f32 = 7.0;

/// The canonical `list-style-image` marker content. A loaded (or loading)
/// image is followed by a fixed 7px inline-end margin on the marker, as in
/// Chrome, rather than a font-dependent space; css-lists-3 §3.1 leaves the
/// spacing UA-defined. A failed image falls back to the `list-style-type`
/// marker text and takes no gap.
pub(crate) fn list_image_marker_parts(
    owner: &crate::types::WebCore, url: &str, failed: bool, style: &mut ComputedStyle,
) -> Vec<crate::types::GeneratedContentPart> {
    use crate::types::{GeneratedContentPart as Part, WritingMode};
    let gradient = super::value_parse::is_gradient_image_source(url);
    if failed && !gradient {
        return vec![Part::CounterImage(url.to_string()), Part::Text(default_marker_text(owner))];
    }
    let rtl = style.text.direction == crate::types::Direction::RTL;
    let gap = CssLength::Px(LIST_IMAGE_MARKER_GAP_PX);
    match (style.text.writing_mode, rtl) {
        (WritingMode::HorizontalTB, false) => style.spacing.margin_right = gap,
        (WritingMode::HorizontalTB, true) => style.spacing.margin_left = gap,
        (WritingMode::SidewaysLR, false) | (WritingMode::VerticalRL | WritingMode::VerticalLR | WritingMode::SidewaysRL, true)
            => style.spacing.margin_top = gap,
        _ => style.spacing.margin_bottom = gap,
    }
    if gradient { return vec![Part::Gradient(url.to_string())]; }
    vec![Part::CounterImage(url.to_string())]
}

/// css-lists-3 §3.1 / css-images-3 §4.3: a marker image is sized as a
/// counter symbol, by default sizing against a 1em square. A gradient has
/// no natural size or ratio, so a `list-style-image` gradient is 1em × 1em
/// (WPT css-lists/list-style-image-gradients; Chrome 156 paints an
/// ascent/2 square instead). Its generated child carries that size.
pub(crate) fn size_gradient_marker_child(child: &mut ComputedStyle) {
    child.box_.width = CssLength::Em(1.0);
    child.box_.height = CssLength::Em(1.0);
}

fn sync_list_image_marker(root: &mut crate::types::WebCore) -> Option<bool> {
    let marker_style = root.style.marker_style.as_deref().unwrap_or(&root.style);
    let source = root.style.marker_style.as_deref()
        .map_or("", |style| style.rare().content.trim());
    if !root.style.is_list_item()
        || root.style.text.list_style_image.is_empty()
        || (root.style.marker_style.is_some() && !matches!(source, "" | "normal" | "initial" | "unset"))
    { return None; }
    // `image-set()` keeps its source text in the computed value; the marker
    // uses the 1x choice and its resolution (css-images-4 §5.1).
    let (source, density) = super::value_parse::list_style_image_source(&root.style.text.list_style_image);
    let url: &str = source.as_ref();
    let gradient = super::value_parse::is_gradient_image_source(url);
    let existing = root.children.iter().position(|child| child.tag == "::marker");
    let old_image = existing.and_then(|index| root.children[index].children.first())
        .filter(|image| if gradient {
            image.tag == GENERATED_GRADIENT_TAG && image.style.rare().content == *url
        } else { image.tag == "img" && image.attributes.get("src").is_some_and(|src| src == url) });
    let failed = !gradient && old_image.is_some_and(|image| image.image_load_failed);
    let mut style = ComputedStyle::default();
    style.inherit_from(marker_style);
    style.box_.display = Display::Inline;
    style.box_.unicode_bidi = marker_style.box_.unicode_bidi;
    style.text.white_space = WhiteSpace::Pre;
    if root.style.used_list_style_position() == ListStylePosition::Outside {
        style.box_.display = Display::Block;
        style.box_.position = Position::Absolute;
    }
    let parts = list_image_marker_parts(root, url, failed, &mut style);
    style.rare_mut().resolved_counter_parts = parts.clone();
    let geometry_changed = existing.is_none_or(|index| {
        let marker = &root.children[index];
        index != 0 || !marker.style.reuses_geometry_from_with_paint_color(&style)
            || marker.style.rare().resolved_counter_parts != parts
            || old_image.is_none()
            || (marker.children[0].style.box_.display == Display::None) != failed
    });
    if let Some(index) = existing {
        let marker = &root.children[index];
        if index == 0 && *marker.style == style && old_image.is_some()
            && marker.children.len() == if failed { 2 } else { 1 }
            && (marker.children[0].style.box_.display == Display::None) == failed
        { return Some(false); }
        let reuse_empty = true;
        #[cfg(test)]
        let reuse_empty = reuse_empty && !pseudo_hover_geometry_tests::force_empty_marker_rebuild();
        if reuse_empty && index == 0 && failed && *marker.style == style
            && marker.children.len() == 1 && marker.node_id != 0
            && marker.text.is_empty() && marker.attributes.is_empty() && marker.shadow_root.is_none()
            && !marker.counter_symbol_image && !marker.generated_content_image
            && matches!(parts.last(), Some(crate::types::GeneratedContentPart::Text(text)) if text.is_empty())
        {
            let image = &marker.children[0];
            let mut image_style = ComputedStyle::default();
            image_style.inherit_from(&style);
            image_style.box_.display = Display::None;
            if old_image.is_some() && image.node_id != 0 && image.text.is_empty()
                && image.attributes.len() == 1 && image.counter_symbol_image && image.generated_content_image
                && image.children.is_empty() && image.shadow_root.is_none() && *image.style == image_style
            { return Some(false); }
        }
    }
    #[cfg(test)]
    pseudo_hover_geometry_tests::record_list_image_rebuild();
    let mut old = existing.map(|index| root.children.remove(index));
    let mut marker = crate::types::WebCore::new("::marker");
    marker.node_id = old.as_ref().map(|node| node.node_id).filter(|id| *id != 0)
        .unwrap_or_else(crate::dom::arena::next_shadow_node_id);
    marker.children = generated_content_children(&parts, &style,
        old.as_ref().map(|node| node.children.as_slice()).unwrap_or(&[]));
    if failed {
        std::sync::Arc::make_mut(&mut marker.children[0].style).box_.display = Display::None;
    }
    if gradient && let Some(child) = marker.children.first_mut() {
        size_gradient_marker_child(std::sync::Arc::make_mut(&mut child.style));
    }
    if !gradient && let Some(child) = marker.children.first_mut() {
        child.image_source_density = density;
    }
    marker.style = std::sync::Arc::new(style);
    if let Some(old) = old.as_mut() {
        marker.layout = std::mem::take(&mut old.layout);
    }
    marker.layout.layout_dirty |= geometry_changed;
    marker.layout.intrinsic_dirty |= geometry_changed;
    marker.layout.paint_dirty = true;
    root.children.insert(0, marker);
    root.layout.layout_dirty |= geometry_changed;
    root.layout.intrinsic_dirty |= geometry_changed;
    root.layout.paint_dirty = true;
    if geometry_changed { root.layout.cached_intrinsic_w.set(f32::NAN); }
    root.has_dirty_layout_descendant |= geometry_changed;
    Some(true)
}

/// The `::marker`'s `content` source, trimmed, and whether it is authored
/// content rather than `normal` (or a CSS-wide keyword that yields it).
/// Keywords match ASCII case-insensitively (CSS keywords are).
pub(crate) fn marker_content_source(owner: &ComputedStyle) -> (&str, bool) {
    let source = owner.marker_style.as_deref().map_or("", |style| style.rare().content.trim());
    let normal = source.is_empty() || ["normal", "initial", "unset"].iter().any(|word| source.eq_ignore_ascii_case(word));
    (source, owner.marker_style.is_some() && !normal)
}

/// The `::marker` values that do not come from the cascade, as
/// `getComputedStyle(li, '::marker')` reports them.
/// - `text-align` and `text-indent` are not `::marker` properties
///   (css-pseudo-4 §3.2 lists the ones that apply), so they compute to their
///   initial `start` and `0px`, whatever the item or a marker rule says
///   (Chrome 157). How an outside marker's lines are aligned is a used value,
///   set in `sync_inside_text_marker`.
/// - An outside marker's `white-space` is `pre` unless a `::marker` rule sets
///   it (css-lists-3 §3.1 UA sheet `::marker { white-space: pre }`, which an
///   author rule overrides; WPT css-pseudo `marker-supported-properties`
///   reads an authored `nowrap` back). Chrome 157 reports `pre` even then; the
///   spec and WPT win. An inside marker, an `inline list-item`'s too,
///   inherits the item's, as in Chrome and WPT css-pseudo
///   `marker-line-break`/`marker-word-break`.
pub(crate) fn force_marker_computed_values(owner: &ComputedStyle, marker: &mut ComputedStyle) {
    marker.text.text_align = TextAlign::Start;
    marker.text.text_align_legacy = false;
    if marker.rare().text_align_last.is_some() { marker.rare_mut().text_align_last = None; }
    marker.text.text_indent = CssLength::Zero;
    marker.text.text_indent_flags = 0;
    let authored_white_space = marker.local_inherited_properties
        & super::property_defs::inherited_property_mask(super::properties::PropertyId::WhiteSpace) != 0;
    if owner.used_list_style_position() == ListStylePosition::Outside && !authored_white_space {
        marker.text.white_space = WhiteSpace::Pre;
    }
}

/// css-lists-3 §3.1 / css-pseudo-4 §3.1.1: the outside marker of a
/// horizontal list item whose content is text (a counter style, a `<string>`
/// type, or `::marker { content }` text) is a marker box laid out by the
/// inline text path, so the marker's own `letter-spacing`, `word-spacing`,
/// `tab-size`, `text-emphasis` and font properties apply (WPT css-pseudo
/// `marker-letter-spacing`, `-word-spacing`, `-tab-size`). It is placed by
/// `block::OutsideMarkerPlacement::place`, like the outside image and
/// counter-parts markers. Symbol markers (disc, circle, square, disclosure
/// triangles) keep their painted shapes (`build_list_marker`), which Blink
/// draws as images too. A vertical item's outside marker keeps the turned
/// list-marker paint (`push_combined_outside_marker`).
pub(crate) fn outside_text_marker(root: &crate::types::WebCore) -> bool {
    use crate::types::GeneratedContentPart as Part;
    use ListStyleType as T;
    let (source, authored) = marker_content_source(&root.style);
    root.style.is_list_item()
        && root.style.used_list_style_position() == ListStylePosition::Outside
        && root.style.text.writing_mode == WritingMode::HorizontalTB
        && !source.eq_ignore_ascii_case("none")
        && if authored {
            !root.style.marker_content.is_empty()
                && !root.style.marker_style.as_deref().is_some_and(|style| style.rare().content_template.iter()
                    .any(|part| matches!(part, Part::Image(_) | Part::Gradient(_))))
        } else {
            root.style.text.list_style_image.is_empty()
                && (!root.style.marker_content.is_empty()
                    || !matches!(root.style.text.list_style_type, T::Disc | T::Circle | T::Square | T::None
                        | T::String | T::DisclosureOpen | T::DisclosureClosed))
        }
}

pub(crate) fn sync_inside_text_marker(root: &mut crate::types::WebCore) -> bool {
    if let Some(changed) = sync_counter_image_marker(root) { return changed; }
    let marker_style = root.style.marker_style.as_deref().unwrap_or(&root.style);
    let (source, authored) = marker_content_source(&root.style);
    let source = if source.eq_ignore_ascii_case("none") { "none" } else { source };
    let content_image = if authored {
        match marker_style.rare().content_template.as_slice() {
            [crate::types::GeneratedContentPart::Image(url)] => Some(url.as_str()),
            _ => None,
        }
    } else { None };
    let has_image = !root.style.text.list_style_image.is_empty() && !authored;
    let retained_outside_image = content_image.is_some()
        && root.style.used_list_style_position() == ListStylePosition::Outside;
    let outside_text = outside_text_marker(root);
    let marker_effects = root.style.marker_style.as_deref().filter(|style|
        !style.rare().animations.is_empty() || !style.rare().transitions.is_empty());
    // Retain the effect target of an explicitly empty outside marker. Its
    // generated box stays out of normal flow and has no visible content.
    let outside_empty_effect = root.style.used_list_style_position() == ListStylePosition::Outside
        && matches!(source, "\"\"" | "''") && marker_effects.is_some();
    let eligible = root.style.is_list_item()
        && (root.style.used_list_style_position() == ListStylePosition::Inside
            || retained_outside_image || outside_text || outside_empty_effect)
        && !has_image && source != "none";
    let text = if !eligible
    { String::new() } else if authored || !root.style.marker_content.is_empty() {
        root.style.marker_content.clone()
    } else {
        default_marker_text(root)
    };
    // css-animations-1 §4.2 / css-transitions-1 §6.1: a `::marker` with
    // animations or transitions keeps a node even with empty text, so the
    // runtime samples it and its events carry `pseudoElement: "::marker"`
    // (WPT css-animations `animationevent-marker-pseudoelement`). An empty
    // inline adds no line box. ⛔ Outside symbol markers and the outside
    // text markers of vertical items paint from `marker_style` without a
    // node and stay unanimated.
    let mut existing = root.children.iter().position(|child| child.tag == "::marker");
    if text.is_empty() && !(eligible && (content_image.is_some() || marker_effects.is_some())) {
        if let Some(index) = existing {
            root.children.remove(index);
            root.layout.layout_dirty = true;
            root.layout.intrinsic_dirty = true;
            root.layout.cached_intrinsic_w.set(f32::NAN);
            root.has_dirty_layout_descendant = true;
            return true;
        }
        return false;
    }
    let mut style = ComputedStyle::default();
    style.inherit_from(marker_style);
    style.box_.unicode_bidi = marker_style.box_.unicode_bidi;
    style.box_.display = Display::Inline;
    if let Some(effects) = marker_effects {
        // The effect lists are reset properties `inherit_from` leaves out.
        style.rare_mut().animations = effects.rare().animations.clone();
        style.rare_mut().transitions = effects.rare().transitions.clone();
        style.rare_mut().animation_range = effects.rare().animation_range.clone();
        style.animation_timeline = effects.animation_timeline.clone();
    }
    if retained_outside_image || outside_text || outside_empty_effect {
        style.box_.display = Display::Block;
        style.box_.position = Position::Absolute;
    }
    // An outside marker's white space is preserved whatever the cascade says
    // (Chrome 157: `li::marker { white-space: normal }` on an outside item
    // computes `pre`); an inside one inherits it (see `ua_sheet.rs`).
    // Nor does the item's `text-indent` move it (Chrome 157: a 100px
    // indent leaves an outside marker where it was; WPT css-pseudo
    // `marker-content-023`).
    // `pre` follows the computed `list-style-position`: an `inline
    // list-item`'s marker is used inside but keeps `pre`, so it does not
    // break from the item's first word (WPT css-lists `inline-list-marker`).
    if root.style.text.list_style_position == ListStylePosition::Outside {
        style.text.white_space = WhiteSpace::Pre;
    }
    if outside_text {
        style.text.text_indent = CssLength::Zero;
        style.text.text_indent_flags = 0;
        // A multi-line outside marker's lines align to its end, whatever
        // `text-align` says (WPT css-pseudo `marker-text-align-001`: the
        // item's and the marker's own `text-align` have no effect).
        style.text.text_align = TextAlign::End;
        style.text.text_align_legacy = false;
        if style.rare().text_align_last.is_some() { style.rare_mut().text_align_last = None; }
    }
    // Chrome draws inside symbol markers (disc, circle, square,
    // disclosure triangles) as images, so no letter or word spacing
    // widens them (WPT css-pseudo `marker-letter-spacing`,
    // `marker-word-spacing`: the disc keeps its unspaced advance).
    if !outside_text && !authored && root.style.marker_content.is_empty()
        && matches!(root.style.text.list_style_type, ListStyleType::Disc | ListStyleType::Circle
            | ListStyleType::Square | ListStyleType::DisclosureOpen | ListStyleType::DisclosureClosed)
    {
        style.font.letter_spacing = CssLength::Zero;
        style.font.word_spacing = CssLength::Zero;
    }
    // An outside text marker's line ends after its last character, whose
    // letter-spacing a line end gives back (css-text-3 §8.2,
    // `inline_layout::mark_line_end_tracking`). The marker is followed by
    // the item's content, so Chrome keeps it (WPT css-pseudo
    // `marker-letter-spacing-ref-002`): it comes back as the box's
    // inline-end margin. A trailing space keeps its own spacing already.
    if outside_text && text.chars().next_back().is_some_and(|ch| !ch.is_whitespace()) {
        let trailing = match style.font.letter_spacing {
            CssLength::Px(px) if px != 0.0 => Some(CssLength::Px(px)),
            CssLength::Em(em) if em != 0.0 => Some(CssLength::Em(em)),
            CssLength::Percent(percent) if percent != 0.0 => Some(CssLength::Em(percent / 100.0)),
            _ => None,
        };
        if let Some(trailing) = trailing {
            if style.text.direction == Direction::RTL { style.spacing.margin_left = trailing; }
            else { style.spacing.margin_right = trailing; }
        }
    }
    let content_image = eligible.then_some(content_image).flatten();
    let image_changed = match existing.and_then(|index| root.children[index].children.first()) {
        Some(image) => content_image.is_none_or(|url|
            image.tag != "img" || image.attributes.get("src").is_none_or(|src| src != url)),
        None => content_image.is_some(),
    };
    let replacement_image = if image_changed {
        content_image.map(|url| {
            let mut image = generated_content_image(url, &style, None);
            set_generated_image_filter(&mut image, source, url);
            image
        })
    } else { None };
    let reordered = existing.is_some_and(|index| index != 0);
    if let Some(index) = existing.filter(|&index| index != 0) {
        let marker = root.children.remove(index);
        root.children.insert(0, marker);
        existing = Some(0);
    }
    let geometry_changed = if let Some(index) = existing {
        let node = &mut root.children[index];
        if !reordered && !image_changed && node.text == text && *node.style == style { return false; }
        let geometry_changed = reordered || image_changed || node.text != text || !style.reuses_geometry_from_with_paint_color(&node.style);
        if image_changed {
            node.children.clear();
            node.children.extend(replacement_image);
        } else if let Some(image) = node.children.first_mut() {
            let mut image_style = ComputedStyle::default();
            image_style.inherit_from(&style);
            image.style = std::sync::Arc::new(image_style);
            if let Some(url) = content_image { set_generated_image_filter(image, source, url); }
            image.layout.paint_dirty = true;
            image.layout.layout_dirty |= geometry_changed;
            image.layout.intrinsic_dirty |= geometry_changed;
        }
        node.text = text;
        node.style = std::sync::Arc::new(style);
        node.layout.paint_dirty = true;
        node.layout.layout_dirty |= geometry_changed;
        node.layout.intrinsic_dirty |= geometry_changed;
        if geometry_changed {
            node.layout.cached_intrinsic_w.set(f32::NAN);
        }
        geometry_changed
    } else {
        let mut node = crate::types::WebCore::new("::marker");
        node.node_id = crate::dom::arena::next_shadow_node_id();
        node.text = text;
        node.style = std::sync::Arc::new(style);
        node.children.extend(replacement_image);
        root.children.insert(0, node);
        true
    };
    root.layout.paint_dirty = true;
    root.layout.layout_dirty |= geometry_changed;
    root.layout.intrinsic_dirty |= geometry_changed;
    if geometry_changed {
        root.layout.cached_intrinsic_w.set(f32::NAN);
    }
    root.has_dirty_layout_descendant |= geometry_changed;
    true
}

#[cfg(test)]
mod pseudo_hover_geometry_tests {
    use crate::types::{Display, ListStylePosition, ListStyleType, WhiteSpace};

    thread_local! {
        static FORCE_EMPTY_REBUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static LIST_IMAGE_REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub(super) fn force_empty_marker_rebuild() -> bool { FORCE_EMPTY_REBUILD.with(std::cell::Cell::get) }
    pub(super) fn record_list_image_rebuild() { LIST_IMAGE_REBUILDS.with(|count| count.set(count.get() + 1)); }

    struct EmptyMarkerProbe(bool, usize);
    impl EmptyMarkerProbe {
        fn new(force: bool) -> Self {
            Self(FORCE_EMPTY_REBUILD.with(|value| value.replace(force)),
                LIST_IMAGE_REBUILDS.with(|value| value.replace(0)))
        }
    }
    impl Drop for EmptyMarkerProbe {
        fn drop(&mut self) {
            FORCE_EMPTY_REBUILD.with(|value| value.set(self.0));
            LIST_IMAGE_REBUILDS.with(|value| value.set(self.1));
        }
    }
    fn empty_marker_fixture(position: ListStylePosition) -> crate::types::WebCore {
        let mut node = crate::types::WebCore::new("li");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.display = Display::ListItem; style.text.list_style_position = position;
        style.text.list_style_type = ListStyleType::None; style.text.list_style_image = "memory:marker-A".into();
        style.list_index = 1;
        assert_eq!(super::sync_list_image_marker(&mut node), Some(true));
        assert_eq!(node.children[0].children.len(), 1, "image plus 7px gap");
        node.children[0].children[0].image_load_failed = true;
        assert_eq!(super::sync_list_image_marker(&mut node), Some(true));
        assert_eq!(node.children[0].children.len(), 1);
        let image = &mut node.children[0].children[0];
        image.image_data = Some(std::sync::Arc::new(vec![10, 20, 30, 255]));
        image.image_width = 1; image.image_height = 1;
        image.image_data_width = 1; image.image_data_height = 1;
        clean_empty_marker(&mut node);
        node
    }
    fn clean_empty_marker(node: &mut crate::types::WebCore) {
        node.layout.layout_dirty = false; node.layout.intrinsic_dirty = false; node.layout.paint_dirty = false;
        node.has_dirty_layout_descendant = false; node.layout.cached_intrinsic_w.set(42.0);
        for child in &mut node.children { clean_empty_marker(child); }
    }
    fn assert_empty_marker_clean(node: &crate::types::WebCore) {
        assert!(!node.layout.layout_dirty && !node.layout.intrinsic_dirty && !node.layout.paint_dirty);
        assert!(!node.has_dirty_layout_descendant);
        assert_eq!(node.layout.cached_intrinsic_w.get(), 42.0);
        for child in &node.children { assert_empty_marker_clean(child); }
    }

    #[test]
    fn empty_list_image_failure_reuses_exact_shape_payload_ids_and_zero_rebuilds() {
        for position in [ListStylePosition::Inside, ListStylePosition::Outside] {
            let original = empty_marker_fixture(position);
            let run = |force| {
                let _probe = EmptyMarkerProbe::new(force);
                let mut node = original.clone();
                let marker_id = node.children[0].node_id;
                let image_id = node.children[0].children[0].node_id;
                let marker_style = node.children[0].style.clone();
                let image_style = node.children[0].children[0].style.clone();
                let payload = node.children[0].children[0].image_data.as_ref().unwrap().clone();
                let child_storage = node.children[0].children.as_ptr();
                for _ in 0..16 {
                    assert_eq!(super::sync_list_image_marker(&mut node), Some(force));
                    let marker = &node.children[0]; let image = &marker.children[0];
                    assert_eq!((marker.node_id, image.node_id), (marker_id, image_id));
                    assert_eq!(marker.children.len(), 1);
                    assert!(std::sync::Arc::ptr_eq(image.image_data.as_ref().unwrap(), &payload));
                    assert_eq!((image.image_width, image.image_height, image.image_data_width, image.image_data_height), (1, 1, 1, 1));
                    if !force {
                        assert!(std::sync::Arc::ptr_eq(&marker.style, &marker_style));
                        assert!(std::sync::Arc::ptr_eq(&image.style, &image_style));
                        assert_eq!(marker.children.as_ptr(), child_storage);
                        assert_empty_marker_clean(&node);
                    } else { assert!(node.layout.paint_dirty && marker.layout.paint_dirty); }
                }
                assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), if force { 16 } else { 0 });
                node
            };
            let old = run(true); let new = run(false);
            assert_eq!(old.children[0].style, new.children[0].style);
            assert_eq!(old.children[0].children[0].style, new.children[0].children[0].style);
            assert_eq!(old.children[0].children[0].attributes, new.children[0].children[0].attributes);
        }
    }

    #[test]
    fn empty_list_image_failure_transitions_nonempty_fallback_and_source_change_still_rebuild() {
        let mut node = empty_marker_fixture(ListStylePosition::Outside);
        let image_id = node.children[0].children[0].node_id;
        let marker_id = node.children[0].node_id;
        let _probe = EmptyMarkerProbe::new(false);
        std::sync::Arc::make_mut(&mut node.style).text.list_style_type = ListStyleType::Decimal;
        assert_eq!(super::sync_list_image_marker(&mut node), Some(true));
        assert_eq!(node.children[0].children.len(), 2);
        assert_eq!(node.children[0].children[1].text, "1. ");
        assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), 1);
        assert_eq!(super::sync_list_image_marker(&mut node), Some(false), "existing two-child reuse is unchanged");
        std::sync::Arc::make_mut(&mut node.style).text.list_style_type = ListStyleType::None;
        assert_eq!(super::sync_list_image_marker(&mut node), Some(true));
        assert_eq!(node.children[0].children.len(), 1);
        assert_eq!(super::sync_list_image_marker(&mut node), Some(false));
        std::sync::Arc::make_mut(&mut node.style).text.list_style_image = "memory:marker-B".into();
        assert_eq!(super::sync_list_image_marker(&mut node), Some(true));
        let marker = &node.children[0]; let image = &marker.children[0];
        assert_eq!(marker.node_id, marker_id);
        assert_ne!(image.node_id, image_id);
        assert_eq!(image.attributes.get("src").map(String::as_str), Some("memory:marker-B"));
        assert!(!image.image_load_failed && image.image_data.is_none());
        assert_eq!(marker.children.len(), 1);
        assert_eq!(marker.style.spacing.margin_right, crate::types::CssLength::Px(super::LIST_IMAGE_MARKER_GAP_PX));
        assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), 3);
    }

    #[test]
    fn empty_list_image_failure_only_reuses_canonical_flags_styles_and_identity() {
        for case in ["counter", "generated", "image-style", "marker-text", "marker-attrs", "image-id", "marker-id"] {
            let mut node = empty_marker_fixture(ListStylePosition::Inside);
            let _probe = EmptyMarkerProbe::new(false);
            match case {
                "counter" => node.children[0].children[0].counter_symbol_image = false,
                "generated" => node.children[0].children[0].generated_content_image = false,
                "image-style" => std::sync::Arc::make_mut(&mut node.children[0].children[0].style).box_.position = crate::types::Position::Fixed,
                "marker-text" => node.children[0].text = "bad".into(),
                "marker-attrs" => { node.children[0].attributes.insert("id", "bad"); }
                "image-id" => node.children[0].children[0].node_id = 0,
                "marker-id" => node.children[0].node_id = 0,
                _ => unreachable!(),
            }
            assert_eq!(super::sync_list_image_marker(&mut node), Some(true), "case={case}");
            assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), 1);
            assert_eq!(super::sync_list_image_marker(&mut node), Some(false));
        }
    }

    #[test]
    fn empty_list_image_failure_real_completion_rebuilds_once_then_stays_clean() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let source = "https://empty-marker.test/marker.png";
        let mut doc = crate::parse_html(&format!("<style>li{{list-style-type:none;list-style-position:outside;list-style-image:url('{source}')}}</style><ul><li id=item>Item</li></ul>"));
        doc.base_url = "https://empty-marker.test/".into();
        let mut engine = crate::layout::LayoutEngine::new(); engine.layout(&mut doc, 500.0);
        doc.rebuild_node_index();
        let id = doc.get_element_by_id("item").unwrap();
        let marker_id = doc.find_webcore(id).unwrap().children[0].node_id;
        let image_id = doc.find_webcore(id).unwrap().children[0].children[0].node_id;
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        tx.send(PendingImageResult::Failed { node_id: image_id, path: vec![], target: PendingImageTarget::Element,
            url: source.into(), error: "test failure".into() }).unwrap();
        let _probe = EmptyMarkerProbe::new(false);
        assert!(doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO).needs_relayout);
        assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), 1);
        let owner = doc.find_webcore_mut(id).unwrap();
        assert_eq!(owner.children[0].node_id, marker_id);
        assert_eq!(owner.children[0].children[0].node_id, image_id);
        assert_eq!(owner.children[0].children.len(), 1);
        clean_empty_marker(owner);
        for _ in 0..16 { assert!(!super::sync_inside_text_marker(owner)); assert_empty_marker_clean(owner); }
        assert_eq!(LIST_IMAGE_REBUILDS.with(std::cell::Cell::get), 1);
    }
    #[test]
    fn inside_marker_preserves_builtin_and_custom_suffixes() {
        let mut doc = crate::html::parse_html(r#"<style>
            @counter-style bracket { system:cyclic; symbols:'A'; suffix:']'; }
            li { list-style-position:inside; }
            #cjk { list-style-type:cjk-decimal; }
            #custom { list-style-type:bracket; }
            </style><ol><li id=cjk>Text</li><li id=custom>Text</li></ol>"#);
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        for (selector, expected) in [("#cjk", "一、"), ("#custom", "A]")] {
            let item = crate::dom::query_selector(&doc.root, selector).unwrap();
            assert_eq!(item.children[0].tag, "::marker");
            assert_eq!(item.children[0].text, expected);
        }
    }

    #[test]
    fn inside_marker_is_a_retained_inline_box_before_authored_content() {
        let mut doc = crate::html::parse_html("<style>li{list-style:decimal inside}li::before{content:'prefix '}</style><ol><li id=item>Text</li></ol>");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let marker = &item.children[0];
        assert_eq!(marker.tag, "::marker");
        assert_eq!(marker.text, "1. ");
        // An inside marker inherits its white space (WPT css-pseudo
        // `marker-line-break`, Chrome 157; see `ua_sheet.rs`).
        assert_eq!(marker.style.text.white_space, WhiteSpace::Normal);
        assert_eq!(item.children[1].tag, "::before");
        assert_eq!(crate::layout::inline_layout::collect_flat_text(item), "1. prefix Text");
        let id = marker.node_id;
        engine.layout(&mut doc, 400.0);
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        assert_eq!(item.children[0].node_id, id);
        assert_eq!(crate::dom::query_selector_all(&doc.root, "li:first-child").len(), 1);
    }

    #[test]
    fn inside_marker_geometry_changes_invalidate_intrinsics() {
        let mut node = crate::types::WebCore::new("li");
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.box_.display = Display::ListItem;
        style.text.list_style_position = ListStylePosition::Inside;
        style.text.list_style_type = ListStyleType::Decimal;
        style.list_index = 1;
        assert!(super::sync_inside_text_marker(&mut node));
        let id = node.children[0].node_id;
        assert!(!super::sync_inside_text_marker(&mut node));
        node.layout.cached_intrinsic_w.set(42.0);
        std::sync::Arc::make_mut(&mut node.style).list_index = 100;
        assert!(super::sync_inside_text_marker(&mut node));
        assert_eq!(node.children[0].text, "100. ");
        assert_eq!(node.children[0].node_id, id);
        assert!(node.layout.cached_intrinsic_w.get().is_nan());
        std::sync::Arc::make_mut(&mut node.style).text.list_style_type = ListStyleType::None;
        assert!(super::sync_inside_text_marker(&mut node));
        assert!(node.children.is_empty());
    }

    #[test]
    fn inside_marker_advance_participates_in_line_wrapping() {
        let html = |width| format!("<style>li{{width:{width}px;font:16px/20px monospace;list-style:decimal inside}}#plain{{list-style-type:none}}</style><ol><li id=item>word word word</li><li id=plain>word word word</li></ol>");
        let mut doc = crate::html::parse_html(&html(400.0));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let plain = crate::dom::query_selector(&doc.root, "#plain").unwrap();
        assert_eq!(crate::layout::inline_layout::collect_flat_text(item), "1. word word word");
        assert_eq!(plain.layout.line_cache.len(), 1);
        let marked_width = item.layout.line_cache[0].width;
        let plain_width = plain.layout.line_cache[0].width;
        assert!(marked_width > plain_width, "marker must reserve advance: {marked_width} vs {plain_width}");
        let mut doc = crate::html::parse_html(&html((marked_width + plain_width) / 2.0));
        engine.layout(&mut doc, 400.0);
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let plain = crate::dom::query_selector(&doc.root, "#plain").unwrap();
        assert!(item.layout.line_cache.len() > plain.layout.line_cache.len());
    }

    #[test]
    fn empty_masked_atomic_pseudo_keeps_geometry_on_paint_only_hover() {
        let mut doc = crate::html::parse_html("<style>body{margin:0}#host{position:relative}\
            #trigger{position:absolute;inset:0;width:100%;height:100%;opacity:0;z-index:1}\
            #label{display:inline-flex;align-items:center;height:32px;color:#3366cc}\
            #trigger:hover+#label{background:#e8eeff}\
            #label::after{content:'';display:inline-block;width:12px;height:12px;\
            background:currentColor;mask-image:linear-gradient(black,black)}</style>\
            <div id=host><input id=trigger type=checkbox><label id=label>Languages</label></div>");
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 400.0);
        let pseudo_rect = |doc: &crate::Document| {
            crate::dom::query_selector(&doc.root, "#label").unwrap().children.iter()
                .find(|child| child.tag == "::after").unwrap().layout.border_rect
        };
        let initial = pseudo_rect(&doc);
        assert_eq!((initial.w, initial.h), (12.0, 12.0));
        for point in [(10.0, 10.0), (390.0, 290.0), (10.0, 10.0), (390.0, 290.0)] {
            engine.reset_layout_call_count();
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            engine.layout(&mut doc, 400.0);
            assert_eq!(pseudo_rect(&doc), initial, "{point:?}");
            assert_eq!(engine.layout_call_count(), 0, "paint-only hover {point:?}");
            let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
            assert!(list.commands.iter().any(|command| matches!(command,
                crate::renderer::display_list::PaintCmd::PushMaskGroup { layers }
                    if layers.iter().any(|layer| layer.rect == initial && layer.gradient.is_some()))));
        }
    }
}

/// A style-sharing cache for one cascade run, spanning the WHOLE document.
///
/// ⛔ The cache used to live inside `cascade_children`, so it only ever shared
/// between SIBLINGS — which is why the measured sharing on demo.html was 2.9%
/// while `arenaplan.md` quotes a 5-12x DOCUMENT-WIDE distinct-style ratio. The
/// two are different questions.
///
/// The key is `(parent style identity, tag, attributes)`. The parent's identity
/// is what makes a document-wide cache SOUND: two elements share only if their
/// parents already shared a style, which by induction means their whole
/// ancestor chains are selector-equivalent — so a descendant selector cannot
/// tell them apart. The base case is the root, whose style is unique.
///
/// Item 1 is what made this cheap: a parent style is an `Arc` now, so its
/// identity is a pointer rather than a deep comparison.
const MAX_CACHED_VARIABLE_SCOPES: usize = 4096;
const MAX_CACHED_REGISTRATION_TABLES: usize = 16;

#[cfg(test)]
thread_local! {
    static REGISTERED_SCOPE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) struct ShareCache {
    rule_plans: rule_plan::RulePlanCache,
    inherited_styles: super::inherit::InheritedStyleCache,
    styles: HashMap<(usize, String, String), std::sync::Arc<ComputedStyle>, crate::layout::fast_hash::FastBuildHasher>,
    // Prevent address reuse while parent identities remain in style keys.
    parent_styles: HashMap<usize, std::sync::Arc<ComputedStyle>, crate::layout::fast_hash::FastBuildHasher>,
    variable_scopes: HashMap<(usize, u64), Vec<VariableScopeEntry>, crate::layout::fast_hash::FastBuildHasher>,
    variable_scope_count: usize,
    variable_owner_samples: u8,
    registered_scopes: HashMap<usize, Vec<RegisteredScopeEntry>, crate::layout::fast_hash::FastBuildHasher>,
    registered_scope_count: usize,
    registration_tables: Vec<std::sync::Arc<super::PropertyRegistrations>>,
    inline_declarations: HashMap<String, std::sync::Arc<ParsedInlineDeclarations>, crate::layout::fast_hash::FastBuildHasher>,
    rule_styles: style_cache::StyleCache,
    substitutions: SubstitutionCache,
    quirks_inline_declarations: HashMap<String, std::sync::Arc<ParsedInlineDeclarations>, crate::layout::fast_hash::FastBuildHasher>,
    /// Each rule's `@media` truth for the elements the parallel pass did not
    /// match (the serial pass, shadow trees' scoped sheets), by stylesheet
    /// address, rule count, viewport and device pixel ratio
    /// ([`ShareCache::media_table`]). Built and dropped with the cache: one
    /// pass, whose stylesheets outlive it, so an address is never reused.
    media_tables: HashMap<(usize, usize, u32, u32, u32), std::sync::Arc<[bool]>, crate::layout::fast_hash::FastBuildHasher>,
    #[cfg(test)]
    registered_scope_initializations: usize,
    #[cfg(test)]
    inline_declaration_parses: usize,
    variable_revert_facts: HashMap<usize, VariableRevertFact, crate::layout::fast_hash::FastBuildHasher>,
    #[cfg(test)]
    variable_revert_scans: usize,
    /// `::selection` styles shared between elements, by `SharedSelectionKey::hash`.
    selection_styles: HashMap<u64, Vec<(highlight::SharedSelectionKey, std::sync::Arc<ComputedStyle>)>, crate::layout::fast_hash::FastBuildHasher>,
    query_font: Option<QueryContainerSizes>,
    pseudo_query_font: Option<QueryContainerSizes>,
    /// Incremental pass after custom properties flipped: elements that are not
    /// cascade-dirty only take their parent's new variables (see
    /// `refresh_inherited_variables`) while no restyled ancestor changed an
    /// ordinary inherited value.
    pub(crate) variable_refresh: bool,
    variable_refresh_full: bool,
    /// The refresh follows viewport-dependent subjects rather than flipped
    /// variables, whose users were not marked: a subject that changes its
    /// variables restyles its whole subtree.
    pub(crate) viewport_refresh: bool,
    /// Active selector input for this immutable cascade pass.
    pub(super) view_transition_state: ViewTransitionSelectorState,
}

struct VariableRevertFact {
    scope: std::sync::Arc<crate::types::var_map::VarMap>,
    mentions_revert: bool,
    pseudo_functions_supported: Option<bool>,
}

struct VariableScopeEntry {
    declarations: Vec<OwnedCustomDeclaration>,
    inputs: Option<VariableScopeInputs>,
    _parent_scope: std::sync::Arc<crate::types::var_map::VarMap>,
    scope: std::sync::Arc<crate::types::var_map::VarMap>,
    registrations: std::sync::Arc<super::PropertyRegistrations>,
}

struct RegisteredScopeEntry {
    parent: std::sync::Arc<crate::types::var_map::VarMap>,
    registrations: std::sync::Arc<super::PropertyRegistrations>,
    initial_viewport: Option<[u32; 2]>,
    // Cache no-op initialization too: registrations may all inherit unchanged.
    scope: Option<std::sync::Arc<crate::types::var_map::VarMap>>,
}

#[derive(Clone)]
struct ParsedInlineDeclarations {
    declarations: (Declarations, Declarations),
    has_custom_properties: bool,
    mentions_revert: bool,
    viewport_axes: u8,
}

#[derive(PartialEq, Eq, Hash)]
struct VariableScopeInputs {
    dimensions: [u32; 4],
    query: [Option<u32>; 4],
    fallback_vertical: bool,
    viewport_axes: ViewportAxes,
    color: [u8; 4],
    root_element: bool,
    context_values: rule_plan::ContextValues,
    pseudo_scope: bool,
    pseudo_parent: Option<PseudoScopeParent>,
    /// Whether `light-dark()` resolves dark, from the scope's colour-scheme context.
    color_scheme: Option<bool>,
    /// Whether a registered value's `light-dark()` resolves dark, from
    /// `registered_light_dark_scheme` (which falls back to the parent's scheme).
    light_dark_scheme: Option<bool>,
}

impl VariableScopeInputs {
    #[cfg(test)]
    fn new(context: super::registered_properties::RegisteredValueContext,
        root_element: bool, context_values: Vec<(String, String)>) -> Self {
        Self::new_shared(context, root_element, rule_plan::ContextValues::Owned(context_values))
    }

    fn new_shared(context: super::registered_properties::RegisteredValueContext,
        root_element: bool, context_values: rule_plan::ContextValues) -> Self {
        Self {
            dimensions: [context.font, context.root_font, context.width, context.height].map(f32::to_bits),
            query: [context.query.width, context.query.height, context.query.inline, context.query.block]
                .map(|value| value.map(f32::to_bits)),
            fallback_vertical: context.query.fallback_vertical,
            viewport_axes: context.axes,
            color: [context.color.r, context.color.g, context.color.b, context.color.a],
            root_element,
            context_values,
            pseudo_scope: false,
            pseudo_parent: None,
            color_scheme: super::value_parse::color_scheme_context(),
            light_dark_scheme: None,
        }
    }
}

/// What a typed pseudo scope reads from its originating element: the context
/// font, colour and writing mode inherit from it (`CascadedCustomProperties::
/// context_property` and `context_axes`). Compared, not hashed, so equal
/// values held in different allocations share a bucket.
struct PseudoScopeParent {
    font: crate::types::style_group::StyleGroup<crate::types::computed_style::FontGroup>,
    color: crate::types::Color,
    writing_mode: crate::types::WritingMode,
}

impl PseudoScopeParent {
    fn of(parent: &ComputedStyle) -> Self {
        Self { font: parent.font.clone(), color: parent.text.color, writing_mode: parent.text.writing_mode }
    }
}

impl PartialEq for PseudoScopeParent {
    fn eq(&self, other: &Self) -> bool {
        self.color == other.color && self.writing_mode == other.writing_mode
            && (self.font.ptr_eq(&other.font) || *self.font == *other.font)
    }
}

impl Eq for PseudoScopeParent {}

impl std::hash::Hash for PseudoScopeParent {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

#[derive(PartialEq, Eq)]
struct OwnedCustomDeclaration {
    name: String,
    value: String,
    author_origin: bool,
    layer_rank: u32,
    inline: bool,
    important: bool,
}

impl OwnedCustomDeclaration {
    fn from_borrowed(declaration: &CustomDeclaration<'_>) -> Self {
        Self {
            name: declaration.name.to_owned(),
            value: declaration.value.to_owned(),
            author_origin: declaration.author_origin,
            layer_rank: declaration.layer_rank,
            inline: declaration.inline,
            important: declaration.important,
        }
    }

    fn matches(&self, declaration: &CustomDeclaration<'_>) -> bool {
        self.name == declaration.name
            && self.value == declaration.value
            && self.author_origin == declaration.author_origin
            && self.layer_rank == declaration.layer_rank
            && self.inline == declaration.inline
            && self.important == declaration.important
    }
}

impl ShareCache {
    pub(super) fn inherited_values_changed(
        &mut self,
        old: &std::sync::Arc<ComputedStyle>,
        new: &std::sync::Arc<ComputedStyle>,
    ) -> bool {
        if std::sync::Arc::ptr_eq(old, new) { return false; }
        self.inherited_styles.register_parent(old);
        self.inherited_styles.register_parent(new);
        self.inherited_styles.initial_style(Some(old.as_ref()))
            != self.inherited_styles.initial_style(Some(new.as_ref()))
    }

    /// `sheet`'s per-rule `@media` truth in this viewport, built once per
    /// sheet with [`Stylesheet::rule_media_matches`] instead of parsing the
    /// condition text per element.
    fn media_table(&mut self, sheet: &Stylesheet, vw: f32, vh: f32) -> std::sync::Arc<[bool]> {
        let key = (sheet as *const Stylesheet as usize, sheet.rules.len(), vw.to_bits(), vh.to_bits(),
            sheet.device_pixel_ratio().to_bits());
        self.media_tables.entry(key).or_insert_with(|| sheet.rule_media_matches(vw, vh).into()).clone()
    }

    pub(crate) fn new() -> Self {
        Self {
            rule_plans: rule_plan::RulePlanCache::default(),
            inherited_styles: super::inherit::InheritedStyleCache::default(),
            styles: HashMap::default(),
            parent_styles: HashMap::default(),
            variable_scopes: HashMap::default(),
            variable_scope_count: 0,
            variable_owner_samples: 0,
            registered_scopes: HashMap::default(),
            registered_scope_count: 0,
            registration_tables: Vec::new(),
            inline_declarations: HashMap::default(),
            quirks_inline_declarations: HashMap::default(),
            media_tables: HashMap::default(),
            #[cfg(test)]
            registered_scope_initializations: 0,
            #[cfg(test)]
            inline_declaration_parses: 0,
            variable_revert_facts: HashMap::default(),
            selection_styles: HashMap::default(),
            rule_styles: Default::default(),
            substitutions: SubstitutionCache::default(),
            #[cfg(test)]
            variable_revert_scans: 0,
            query_font: None,
            pseudo_query_font: None,
            variable_refresh: false,
            variable_refresh_full: false,
            viewport_refresh: false,
            view_transition_state: ViewTransitionSelectorState::default(),
        }
    }

    fn get(&self, key: &(usize, String, String)) -> Option<&std::sync::Arc<ComputedStyle>> {
        self.styles.get(key)
    }

    fn contains_key(&self, key: &(usize, String, String)) -> bool {
        self.styles.contains_key(key)
    }

    fn insert(&mut self, key: (usize, String, String), style: std::sync::Arc<ComputedStyle>) {
        self.styles.insert(key, style);
    }

    fn variable_scope_key(
        inherited: &crate::types::var_map::VarMap,
        declarations: &[CustomDeclaration<'_>],
        inputs: Option<&VariableScopeInputs>,
    ) -> (usize, u64) {
        use std::hash::{Hash, Hasher};
        let mut hasher = crate::layout::fast_hash::FastHasher::default();
        declarations.hash(&mut hasher);
        inputs.hash(&mut hasher);
        (inherited as *const _ as usize, hasher.finish())
    }

    fn find_variable_scope(
        &self,
        key: (usize, u64),
        declarations: &[CustomDeclaration<'_>],
        inputs: Option<&VariableScopeInputs>,
        registrations: &super::PropertyRegistrations,
    ) -> Option<std::sync::Arc<crate::types::var_map::VarMap>> {
        self.variable_scopes.get(&key)?.iter().find_map(|entry| {
            (entry.registrations.as_ref() == registrations
                && entry.inputs.as_ref() == inputs
                && entry.declarations.len() == declarations.len()
                && entry
                    .declarations
                    .iter()
                    .zip(declarations)
                    .all(|(owned, borrowed)| owned.matches(borrowed)))
            .then(|| entry.scope.clone())
        })
    }

    // Called only after canonical lookup failed, inside the existing profiling branch.
    fn variable_scope_miss_phase(&self, key: Option<(usize, u64)>, parentless: bool)
        -> crate::profile::Phase {
        use crate::profile::Phase;
        match key {
            None if parentless => Phase::CascadeVariableScopeMissParentless,
            None => Phase::CascadeVariableScopeMissOwner,
            Some(key) if self.variable_scopes.contains_key(&key) =>
                Phase::CascadeVariableScopeMissRejected,
            Some(_) => Phase::CascadeVariableScopeMissAbsent,
        }
    }

    fn variable_owner_miss_sample(&mut self, node: &WebCore, parent: &ComputedStyle,
        ancestors: &[AncestorInfo], inherited: &crate::types::var_map::VarMap,
        declarations: &[CustomDeclaration<'_>]) -> Option<String> {
        if self.variable_owner_samples == 8 { return None; }
        self.variable_owner_samples += 1;
        use std::fmt::Write;
        let tag: String = node.tag.chars().take(32).collect();
        let parent_id = ancestors.last().map_or(0, |ancestor| ancestor.node_id);
        let mut label = format!(
            "node:{} tag:{tag} parent_node:{parent_id} inherited_vars:{} published_vars:{} same_allocation:{} exact_contents_equal:{} declarations:{} sampled:{}",
            node.node_id, inherited.len(), parent.custom_props.len(),
            std::ptr::eq(inherited, parent.custom_props.as_ref()),
            inherited == parent.custom_props.as_ref(), declarations.len(), declarations.len().min(4));
        for declaration in declarations.iter().take(4) {
            let name: String = declaration.name.chars().take(96).collect();
            let value: String = declaration.value.chars().take(192).collect();
            let _ = write!(label, " [{name}={value:?} author:{} layer:{} inline:{} important:{} truncated:{}]",
                declaration.author_origin, declaration.layer_rank, declaration.inline,
                declaration.important, declaration.name.chars().take(97).count() > 96
                    || declaration.value.chars().take(193).count() > 192);
        }
        Some(label)
    }

    fn insert_variable_scope(
        &mut self,
        key: (usize, u64),
        declarations: &[CustomDeclaration<'_>],
        inputs: Option<VariableScopeInputs>,
        parent_scope: std::sync::Arc<crate::types::var_map::VarMap>,
        scope: std::sync::Arc<crate::types::var_map::VarMap>,
        registrations: &super::PropertyRegistrations,
    ) {
        if self.variable_scope_count >= MAX_CACHED_VARIABLE_SCOPES {
            return;
        }
        // `attr()` reads the element, so such scopes are never shared.
        if declarations.iter().any(|declaration| super::arbitrary_substitution::contains_attr_or_if(declaration.value)) {
            return;
        }
        let Some(registrations) = self.registration_snapshot(registrations) else { return; };
        self.variable_scopes
            .entry(key)
            .or_default()
            .push(VariableScopeEntry {
                declarations: declarations
                    .iter()
                    .map(OwnedCustomDeclaration::from_borrowed)
                    .collect(),
                inputs,
                _parent_scope: parent_scope,
                scope,
                registrations,
            });
        self.variable_scope_count += 1;
    }

    fn registration_snapshot(&mut self, registrations: &super::PropertyRegistrations)
        -> Option<std::sync::Arc<super::PropertyRegistrations>> {
        if let Some(table) = self.registration_tables.iter()
            .find(|table| table.as_ref() == registrations) {
            return Some(table.clone());
        }
        if self.registration_tables.len() == MAX_CACHED_REGISTRATION_TABLES { return None; }
        let table = std::sync::Arc::new(registrations.clone());
        self.registration_tables.push(table.clone());
        Some(table)
    }

    fn inline_declarations(&mut self, source: &str, quirks: bool) -> std::sync::Arc<ParsedInlineDeclarations> {
        if quirks {
            // Quirks-mode parses differ from standards-mode ones for the same
            // source text, so they are cached separately.
            if let Some(declarations) = self.quirks_inline_declarations.get(source) { return declarations.clone(); }
            let mut parsed = (*self.standard_inline_declarations(source)).clone();
            let normal = super::quirks::apply_unitless_lengths(&mut parsed.declarations.0);
            let important = super::quirks::apply_unitless_lengths(&mut parsed.declarations.1);
            let declarations = if normal || important { std::sync::Arc::new(parsed) }
                else { self.standard_inline_declarations(source) };
            if self.quirks_inline_declarations.len() < MAX_CACHED_VARIABLE_SCOPES && source.len() <= 16_384 {
                self.quirks_inline_declarations.insert(source.to_owned(), declarations.clone());
            }
            return declarations;
        }
        self.standard_inline_declarations(source)
    }

    fn standard_inline_declarations(&mut self, source: &str) -> std::sync::Arc<ParsedInlineDeclarations> {
        // Parsing retains source tokens only. Resolve variables, environment
        // functions, colors and inheritance independently for every element.
        #[cfg(test)]
        let reuse = !REGISTERED_SCOPE_REUSE_DISABLED.with(|disabled| disabled.get());
        #[cfg(not(test))]
        let reuse = true;
        if reuse && let Some(declarations) = self.inline_declarations.get(source) {
            return declarations.clone();
        }
        #[cfg(test)]
        { self.inline_declaration_parses += 1; }
        let (mut normal, mut important) = parse_declarations_important(source);
        // A `style` attribute declares no namespace prefixes (css-values-5
        // attr()); only the cascade copy is rewritten, `element.style` reads
        // the attribute text.
        if source.contains("attr(") {
            super::parser::neutralize_inline_attr_names(&mut normal);
            super::parser::neutralize_inline_attr_names(&mut important);
        }
        let has_custom_properties = normal.keys().chain(important.keys())
            .any(|name| name.starts_with("--"));
        let mentions_revert = normal.values().chain(important.values())
            .any(|value| value_mentions_revert(value));
        let viewport_axes = super::stylesheet::viewport_declaration_axes(
            normal.iter().chain(important.iter()).map(|(name, value)| (name, value)));
        let declarations = std::sync::Arc::new(ParsedInlineDeclarations {
            declarations: (normal, important), has_custom_properties, mentions_revert, viewport_axes,
        });
        if reuse && self.inline_declarations.len() < MAX_CACHED_VARIABLE_SCOPES
            && source.len() <= 16_384 {
            self.inline_declarations.insert(source.to_owned(), declarations.clone());
        }
        declarations
    }

    #[cfg(test)]
    fn registered_scope(&mut self, inherited: &crate::types::var_map::VarMap,
        owner: Option<&std::sync::Arc<crate::types::var_map::VarMap>>,
        registrations: &super::PropertyRegistrations)
        -> Option<std::sync::Arc<crate::types::var_map::VarMap>> {
        self.registered_scope_with_context(inherited, owner, registrations,
            super::registered_properties::RegisteredValueContext::default())
    }

    fn registered_scope_with_context(&mut self, inherited: &crate::types::var_map::VarMap,
        owner: Option<&std::sync::Arc<crate::types::var_map::VarMap>>,
        registrations: &super::PropertyRegistrations,
        context: super::registered_properties::RegisteredValueContext)
        -> Option<std::sync::Arc<crate::types::var_map::VarMap>> {
        if registrations.is_empty() { return None; }
        let initial_viewport = registrations.values().any(|registration|
            registration.syntax != "*" && registration.initial_viewport_axes() != 0)
            .then_some([context.width.to_bits(), context.height.to_bits()]);
        let owner = owner.filter(|scope| std::ptr::eq(scope.as_ref(), inherited));
        #[cfg(test)]
        let owner = owner.filter(|_| !REGISTERED_SCOPE_REUSE_DISABLED.with(|disabled| disabled.get()));
        if let Some(owner) = owner {
            let identity = std::sync::Arc::as_ptr(owner) as usize;
            if let Some(entry) = self.registered_scopes.get(&identity)
                .and_then(|entries| entries.iter().find(|entry|
                    std::sync::Arc::ptr_eq(&entry.parent, owner)
                        && entry.initial_viewport == initial_viewport
                        && entry.registrations.as_ref() == registrations)) {
                return entry.scope.clone();
            }
        }
        #[cfg(test)]
        { self.registered_scope_initializations += 1; }
        let scope = super::registered_properties::initialize_registered_scope_with_context(inherited, registrations, context)
            .map(std::sync::Arc::new);
        if let Some(owner) = owner
            && self.registered_scope_count < MAX_CACHED_VARIABLE_SCOPES
            && let Some(table) = self.registration_snapshot(registrations) {
            // Retain both exact inputs. COW mutations acquire a new identity;
            // changed registration tables miss even if their address is reused.
            self.registered_scopes.entry(std::sync::Arc::as_ptr(owner) as usize)
                .or_default().push(RegisteredScopeEntry {
                    parent: owner.clone(), registrations: table, initial_viewport, scope: scope.clone(),
                });
            self.registered_scope_count += 1;
        }
        scope
    }

    fn variables_mention_revert(&mut self, vars: &crate::types::var_map::VarMap,
        scope: Option<&std::sync::Arc<crate::types::var_map::VarMap>>) -> bool {
        let scope = scope.filter(|scope| std::ptr::eq(scope.as_ref(), vars));
        let key = scope.map(|scope| std::sync::Arc::as_ptr(scope) as usize);
        if let (Some(key), Some(scope)) = (key, scope)
            && let Some(fact) = self.variable_revert_facts.get(&key)
            && std::sync::Arc::ptr_eq(&fact.scope, scope) {
            return fact.mentions_revert;
        }
        #[cfg(test)]
        { self.variable_revert_scans += 1; }
        let mentions_revert = vars.stored_value_fact(crate::types::var_map::StoredValueFact::MentionsRevert,
                value_mentions_revert)
            && vars.values().any(|value| value_mentions_revert(value));
        if let (Some(key), Some(scope)) = (key, scope)
            && self.variable_revert_facts.len() < MAX_CACHED_VARIABLE_SCOPES {
            // Retaining the immutable Arc prevents address reuse and makes any
            // later Arc::make_mut write acquire a distinct scope identity.
            self.variable_revert_facts.insert(key, VariableRevertFact {
                scope: scope.clone(), mentions_revert, pseudo_functions_supported: None,
            });
        }
        mentions_revert
    }

    fn variables_support_pseudo_scope(&mut self, vars: &crate::types::var_map::VarMap,
        owner: &std::sync::Arc<crate::types::var_map::VarMap>,
    ) -> bool {
        let key = std::sync::Arc::as_ptr(owner) as usize;
        if let Some(fact) = self.variable_revert_facts.get(&key)
            && std::sync::Arc::ptr_eq(&fact.scope, owner)
            && let Some(supported) = fact.pseudo_functions_supported { return supported; }
        self.variables_mention_revert(vars, Some(owner));
        let supported = !vars.stored_value_fact(crate::types::var_map::StoredValueFact::RefusesPseudoScope,
                |value| !pseudo_scope_functions_supported(value))
            || vars.values().all(|value| pseudo_scope_functions_supported(value));
        if let Some(fact) = self.variable_revert_facts.get_mut(&key)
            && std::sync::Arc::ptr_eq(&fact.scope, owner) {
            fact.pseudo_functions_supported = Some(supported);
        }
        supported
    }
}

#[cfg(test)]
mod variable_scope_miss_diagnostics_tests {
    use super::*;
    use crate::profile::Phase;
    use std::sync::Arc;

    #[test]
    fn variable_scope_miss_diagnostics_classifies_unowned_and_absent_inputs() {
        let cache = ShareCache::new();
        let parent = Arc::new(crate::types::var_map::VarMap::from([("--base".into(), "12px".into())]));
        let declarations = [CustomDeclaration::inline("--local", "var(--base)", false)];
        let key = ShareCache::variable_scope_key(&parent, &declarations, None);
        assert!(cache.find_variable_scope(key, &declarations, None, &Default::default()).is_none());
        for (key, parentless, expected) in [
            (None, true, Phase::CascadeVariableScopeMissParentless),
            (None, false, Phase::CascadeVariableScopeMissOwner),
            (Some(key), false, Phase::CascadeVariableScopeMissAbsent),
            (Some(key), true, Phase::CascadeVariableScopeMissAbsent),
        ] {
            assert_eq!(cache.variable_scope_miss_phase(key, parentless), expected);
        }
        assert_eq!(cache.variable_scope_count, 0);
        assert!(cache.variable_scopes.is_empty());
        assert!(cache.registration_tables.is_empty());
    }

    #[test]
    fn variable_scope_miss_diagnostics_rejected_bucket_requires_failed_exact_proof() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @property --local { syntax:"<length>";inherits:true;initial-value:3px; }
        "#);
        sheet.set_media_environment(800.0, 600.0, 1.0);
        let registrations = sheet.registered_properties.as_ref();
        assert!(registrations.contains_key("--local"));
        let parent = Arc::new(crate::types::var_map::VarMap::from([("--base".into(), "12px".into())]));
        let scope = Arc::new(crate::types::var_map::VarMap::from([
            ("--base".into(), "12px".into()), ("--local".into(), "12px".into()),
        ]));
        let declarations = [CustomDeclaration::inline("--local", "var(--base)", false)];
        let key = ShareCache::variable_scope_key(&parent, &declarations, None);
        let mut cache = ShareCache::new();
        cache.insert_variable_scope(key, &declarations, None, parent, scope.clone(), registrations);
        assert!(Arc::ptr_eq(&scope, &cache.find_variable_scope(
            key, &declarations, None, registrations).expect("canonical exact hit")));

        let important = [CustomDeclaration::inline("--local", "var(--base)", true)];
        let context = VariableScopeInputs::new(
            super::super::registered_properties::RegisteredValueContext::default(), false, Vec::new());
        let mut changed_registration = registrations.clone();
        changed_registration.get_mut("--local").unwrap().inherits = false;
        // Supply the existing key deliberately, as with a hash collision. The
        // canonical exact guards must reject every independently changed input.
        assert!(cache.find_variable_scope(key, &important, None, registrations).is_none());
        assert_eq!(cache.variable_scope_miss_phase(Some(key), false),
            Phase::CascadeVariableScopeMissRejected);
        assert!(cache.find_variable_scope(key, &declarations, Some(&context), registrations).is_none());
        assert_eq!(cache.variable_scope_miss_phase(Some(key), false),
            Phase::CascadeVariableScopeMissRejected);
        assert!(cache.find_variable_scope(key, &declarations, None, &changed_registration).is_none());
        assert_eq!(cache.variable_scope_miss_phase(Some(key), false),
            Phase::CascadeVariableScopeMissRejected);
        assert_eq!(cache.variable_scope_count, 1, "classification cannot admit or evict entries");
        assert!(Arc::ptr_eq(&scope, &cache.find_variable_scope(
            key, &declarations, None, registrations).expect("original proof remains valid")));
    }

    #[test]
    fn variable_scope_owner_samples_are_bounded_and_report_exact_payload_not_identity() {
        let mut cache = ShareCache::new();
        let mut parent = WebCore::new("main");
        parent.node_id = 72;
        Arc::make_mut(&mut parent.style).custom_props = Arc::new(crate::types::var_map::VarMap::from([
            ("--base".into(), "12px".into()),
        ]));
        let mut node = WebCore::new("section");
        node.node_id = 73;
        let ancestors = [projected_ancestor_info(&parent)];
        let mut inherited = parent.style.custom_props.as_ref().clone();
        let long = "x".repeat(1024);
        let declarations = [CustomDeclaration::inline("--local", &long, true); 5];
        let equal = cache.variable_owner_miss_sample(&node, &parent.style, &ancestors,
            &inherited, &declarations).unwrap();
        assert!(equal.contains("node:73 tag:section parent_node:72"));
        assert!(equal.contains("same_allocation:false exact_contents_equal:true"));
        assert!(equal.contains("declarations:5 sampled:4"));
        assert!(equal.contains("inline:true important:true truncated:true"));
        assert!(!equal.contains(&"x".repeat(193)));
        assert!(equal.len() < 2048);
        inherited.insert("--base".into(), "20px".into());
        let changed = cache.variable_owner_miss_sample(&node, &parent.style, &ancestors,
            &inherited, &declarations).unwrap();
        assert!(changed.contains("same_allocation:false exact_contents_equal:false"));
        for _ in 2..8 {
            assert!(cache.variable_owner_miss_sample(&node, &parent.style, &ancestors,
                &inherited, &declarations).is_some());
        }
        assert!(cache.variable_owner_miss_sample(&node, &parent.style, &ancestors,
            &inherited, &declarations).is_none());
        assert_eq!(cache.variable_owner_samples, 8);
        assert_eq!(cache.variable_scope_count, 0);
        assert!(cache.variable_scopes.is_empty());
    }
}

#[cfg(test)]
mod registered_initial_viewport_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn initial_scope_cache_keys_actual_viewport_and_reuses_prior_context() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("@property --w{syntax:'<length>';inherits:false;initial-value:1vw}@property --h{syntax:'<length>';inherits:false;initial-value:1vh}");
        let inherited = Arc::new(crate::types::var_map::VarMap::new());
        let mut cache = ShareCache::new();
        let mut first = None;
        for (index, (width, height, w, h)) in [(800.0, 600.0, "8px", "6px"),
            (1200.0, 400.0, "12px", "4px"), (800.0, 600.0, "8px", "6px")].into_iter().enumerate() {
            let context = super::super::registered_properties::RegisteredValueContext {
                width, height, ..Default::default()
            };
            let actual = cache.registered_scope_with_context(&inherited, Some(&inherited),
                &sheet.registered_properties, context).unwrap();
            let cold = super::super::registered_properties::initialize_registered_scope_with_context(
                &inherited, &sheet.registered_properties, context).unwrap();
            assert_eq!(actual.as_ref(), &cold);
            assert_eq!(actual.get("--w").map(String::as_str), Some(w));
            assert_eq!(actual.get("--h").map(String::as_str), Some(h));
            let repeat = cache.registered_scope_with_context(&inherited, Some(&inherited),
                &sheet.registered_properties, context).unwrap();
            assert!(Arc::ptr_eq(&actual, &repeat));
            if index == 0 { first = Some(actual); }
            else if index == 2 { assert!(Arc::ptr_eq(first.as_ref().unwrap(), &actual)); }
        }
        assert_eq!(cache.registered_scope_initializations, 2);
    }
}

#[cfg(test)]
mod registered_scope_reuse_tests {
    use super::*;
    use std::sync::Arc;

    fn registrations(css: &str) -> super::super::PropertyRegistrations {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(css);
        Arc::unwrap_or_clone(sheet.registered_properties)
    }

    #[test]
    fn registration_defaults_reuse_exact_parent_scope_and_cache_no_op_results() {
        let registrations = registrations(r#"
            @property --local { syntax: "<length>"; inherits: false; initial-value: 3px; }
            @property --inherited { syntax: "*"; inherits: true; }
        "#);
        let parent = Arc::new(crate::types::var_map::VarMap::from([
            ("--local".into(), "20px".into()), ("--inherited".into(), "blue".into()),
        ]));
        let mut cache = ShareCache::new();
        let first = cache.registered_scope(&parent, Some(&parent), &registrations).unwrap();
        let expected = super::super::registered_properties::initialize_registered_scope(&parent, &registrations)
            .unwrap();
        assert_eq!(first.as_ref(), &expected);
        for _ in 0..20 {
            let again = cache.registered_scope(&parent, Some(&parent), &registrations).unwrap();
            assert!(Arc::ptr_eq(&first, &again));
        }
        for _ in 0..20 {
            assert!(cache.registered_scope(&first, Some(&first), &registrations).is_none());
        }
        assert_eq!(cache.registered_scope_initializations, 2);
        assert_eq!(cache.registration_tables.len(), 1);
    }

    #[test]
    fn registration_scope_mutations_and_unowned_root_inputs_match_direct_initialization() {
        let mut registrations = registrations(r#"
            @property --local { syntax: "<length>"; inherits: false; initial-value: 3px; }
        "#);
        let mut parent = Arc::new(crate::types::var_map::VarMap::from([("--local".into(), "20px".into())]));
        let mut cache = ShareCache::new();
        let original = parent.clone();
        cache.registered_scope(&parent, Some(&parent), &registrations);
        Arc::make_mut(&mut parent).insert("--extra".into(), "changed".into());
        for owned in [true, false] {
            for inherits in [false, true] {
                let registration = registrations.get_mut("--local").unwrap();
                registration.inherits = inherits;
                registration.initial_value = Some("7px".into());
                let expected = super::super::registered_properties::initialize_registered_scope(&parent, &registrations);
                let actual = cache.registered_scope(&parent,
                    Some(if owned { &parent } else { &original }), &registrations);
                assert_eq!(actual.as_deref(), expected.as_ref());
            }
        }
        // An unowned/root map can change in place; it must never get a pointer-only hit.
        let mut root_vars = parent.as_ref().clone();
        cache.registered_scope(&root_vars, None, &registrations);
        root_vars.insert("--local".into(), "91px".into());
        let expected = super::super::registered_properties::initialize_registered_scope(&root_vars, &registrations);
        assert_eq!(cache.registered_scope(&root_vars, None, &registrations).as_deref(), expected.as_ref());
    }

    #[test]
    fn equal_registered_defaults_do_not_alias_explicit_inheritance_from_distinct_parents() {
        let registrations = registrations(r#"
            @property --local { syntax: "<length>"; inherits: false; initial-value: 3px; }
        "#);
        let parents = [
            Arc::new(crate::types::var_map::VarMap::from([("--local".into(), "20px".into())])),
            Arc::new(crate::types::var_map::VarMap::from([("--local".into(), "40px".into())])),
        ];
        let declarations = [CustomDeclaration::inline("--local", "inherit", false)];
        let context = super::super::registered_properties::RegisteredValueContext::default();
        let mut cache = ShareCache::new();
        let defaults = parents.each_ref().map(|parent|
            cache.registered_scope(parent, Some(parent), &registrations).unwrap());
        assert_eq!(defaults[0].as_ref(), defaults[1].as_ref());
        assert!(!Arc::ptr_eq(&defaults[0], &defaults[1]),
            "equal reset defaults must retain their distinct inheritance dependencies");
        for index in [0, 1, 0, 1] {
            let inputs = VariableScopeInputs::new(context, false, Vec::new());
            let key = ShareCache::variable_scope_key(&defaults[index], &declarations, Some(&inputs));
            let mut expected = defaults[index].as_ref().clone();
            resolve_registered_custom_properties(&declarations, &parents[index], &defaults[index],
                Some(&registrations), &mut expected, context, &[], None, false);
            let actual = if let Some(scope) = cache.find_variable_scope(key, &declarations,
                Some(&inputs), &registrations) {
                scope
            } else {
                let scope = Arc::new(expected.clone());
                cache.insert_variable_scope(key, &declarations, Some(inputs),
                    defaults[index].clone(), scope.clone(), &registrations);
                scope
            };
            assert_eq!(actual.as_ref(), &expected);
            assert_eq!(actual.get("--local"), parents[index].get("--local"));
        }
        assert_eq!(cache.variable_scope_count, 2);
    }

    #[test]
    fn declaration_scope_hits_require_registration_origin_layer_and_context_parity() {
        let registrations = registrations(r#"
            @property --size { syntax: "<length>"; inherits: false; initial-value: 3px; }
        "#);
        let parent = Arc::new(crate::types::var_map::VarMap::new());
        let declarations = [CustomDeclaration::inline("--size", "calc(1em + 1vw)", false)];
        let context = super::super::registered_properties::RegisteredValueContext::default();
        let inputs = VariableScopeInputs::new(context, false, vec![("font-size".into(), "20px".into())]);
        let key = ShareCache::variable_scope_key(&parent, &declarations, Some(&inputs));
        let scope = Arc::new(crate::types::var_map::VarMap::from([("--size".into(), "20px".into())]));
        let mut cache = ShareCache::new();
        cache.insert_variable_scope(key, &declarations, Some(inputs), parent.clone(), scope.clone(), &registrations);
        let inputs = VariableScopeInputs::new(context, false, vec![("font-size".into(), "20px".into())]);
        assert!(Arc::ptr_eq(&scope, &cache.find_variable_scope(key, &declarations, Some(&inputs), &registrations).unwrap()));
        let mut changed_registrations = registrations.clone();
        changed_registrations.get_mut("--size").unwrap().inherits = true;
        assert!(cache.find_variable_scope(key, &declarations, Some(&inputs), &changed_registrations).is_none());
        changed_registrations = registrations.clone();
        changed_registrations.get_mut("--size").unwrap().initial_value = Some("7px".into());
        assert!(cache.find_variable_scope(key, &declarations, Some(&inputs), &changed_registrations).is_none());
        let mut changed_sheet = Stylesheet::default();
        changed_sheet.parse_and_add_author(r#"
            @property --size { syntax: "<number>"; inherits: false; initial-value: 3; }
        "#);
        assert!(cache.find_variable_scope(key, &declarations, Some(&inputs),
            &changed_sheet.registered_properties).is_none());
        changed_registrations.clear();
        assert!(cache.find_variable_scope(key, &declarations, Some(&inputs), &changed_registrations).is_none());
        for field in 0..4 {
            let mut changed = declarations;
            match field {
                0 => changed[0].author_origin = false,
                1 => changed[0].layer_rank = 1,
                2 => changed[0].inline = false,
                _ => changed[0].important = true,
            }
            assert!(cache.find_variable_scope(key, &changed, Some(&inputs), &registrations).is_none());
        }
        for field in 0..5 {
            let mut changed = VariableScopeInputs::new(context, false,
                vec![("font-size".into(), "20px".into())]);
            match field {
                0 => changed.dimensions[2] = 800.0f32.to_bits(),
                1 => changed.query[0] = Some(400.0f32.to_bits()),
                2 => changed.color[0] = 255,
                3 => changed.root_element = true,
                _ => changed.context_values.make_mut()[0].1 = "30px".into(),
            }
            assert!(cache.find_variable_scope(key, &declarations, Some(&changed), &registrations).is_none());
        }
    }

    #[test]
    fn inline_declaration_reuse_is_exact_text_and_keeps_normal_important_maps() {
        let mut cache = ShareCache::new();
        for source in ["--x: 3px; width:var(--x); color:red !important",
            "--x: 7px; width:var(--x); color:blue !important", "", "width: ; bogus",
            "--x: revert-layer; color: revert !important"] {
            let expected = parse_declarations_important(source);
            let first = cache.inline_declarations(source, false);
            assert_eq!(&first.declarations, &expected);
            assert_eq!(first.has_custom_properties, expected.0.keys().chain(expected.1.keys())
                .any(|name| name.starts_with("--")));
            assert_eq!(first.mentions_revert, expected.0.values().chain(expected.1.values())
                .any(|value| value_mentions_revert(value)));
            assert!(Arc::ptr_eq(&first, &cache.inline_declarations(source, false)));
        }
        assert_eq!(cache.inline_declaration_parses, 5);
        let oversized = " ".repeat(16_385);
        cache.inline_declarations(&oversized, false);
        cache.inline_declarations(&oversized, false);
        assert_eq!(cache.inline_declaration_parses, 7);
        assert_eq!(cache.inline_declarations.len(), 5);
    }

    #[test]
    fn registration_scope_capacity_falls_back_without_changing_results() {
        let registrations = registrations(r#"
            @property --local { syntax: "<length>"; inherits: false; initial-value: 3px; }
        "#);
        let parent = Arc::new(crate::types::var_map::VarMap::from([("--local".into(), "20px".into())]));
        let mut cache = ShareCache::new();
        cache.registered_scope_count = MAX_CACHED_VARIABLE_SCOPES;
        for _ in 0..2 {
            let expected = super::super::registered_properties::initialize_registered_scope(&parent, &registrations);
            assert_eq!(cache.registered_scope(&parent, Some(&parent), &registrations).as_deref(), expected.as_ref());
        }
        assert!(cache.registered_scopes.is_empty());
        assert_eq!(cache.registered_scope_initializations, 2);
        cache.registered_scope_count = 0;
        for index in 0..MAX_CACHED_REGISTRATION_TABLES {
            let mut changed = registrations.clone();
            changed.get_mut("--local").unwrap().initial_value = Some(format!("{index}px"));
            cache.registered_scope(&parent, Some(&parent), &changed);
        }
        let mut changed = registrations.clone();
        changed.get_mut("--local").unwrap().initial_value = Some("99px".into());
        for _ in 0..2 {
            let expected = super::super::registered_properties::initialize_registered_scope(&parent, &changed);
            assert_eq!(cache.registered_scope(&parent, Some(&parent), &changed).as_deref(), expected.as_ref());
        }
        assert_eq!(cache.registration_tables.len(), MAX_CACHED_REGISTRATION_TABLES);
        assert_eq!(cache.registered_scope_count, MAX_CACHED_REGISTRATION_TABLES);
    }

    fn assert_styles_equal(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{}", actual.tag);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles_equal(actual, expected);
        }
    }

    #[test]
    fn registered_and_inline_scope_reuse_matches_uncached_cascade_with_pseudos_and_state() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                REGISTERED_SCOPE_REUSE_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        for value in ["inherit", "initial", "revert", "revert-layer", "calc(1em + 1rem + 1vw)", "var(--fallback)"] {
            let html = format!(r#"<style>
                @property --space {{ syntax: "<length>"; inherits: false; initial-value: 3px; }}
                @property --ink {{ syntax: "<color>"; inherits: true; initial-value: blue; }}
                :root {{ --fallback: 7px; --label: "root"; font-size: 20px; }}
                section {{ --space: 40px; --ink: green; font-size: 12px; }}
                @layer base, top;
                @layer base {{ .item {{ --space: 10px; color: var(--ink); width: var(--space); }} }}
                @layer top {{ .item {{ --space: {value}; --label: "child"; }} }}
                .item:hover {{ --ink: red; color:var(--ink); }}
                .item:visited {{ --ink: purple; color:var(--ink); }}
                .item::before {{ content:var(--label); width:var(--space); }}
                .item::after {{ --space:inherit; content:"after"; width:var(--space); }}
                </style><section>
                <a id=a class=item href="/a" style="--label:'inline'; height:env(safe-area-inset-top); color:var(--ink) !important">A</a>
                <a id=b class=item href="/b" style="--label:'inline'; height:env(safe-area-inset-top); color:var(--ink) !important">B</a>
                <div class=item style="--space:initial; width:var(--space)">C</div>
                </section>"#);
            REGISTERED_SCOPE_REUSE_DISABLED.with(|disabled| disabled.set(false));
            let actual = crate::parse_html(&html);
            REGISTERED_SCOPE_REUSE_DISABLED.with(|disabled| disabled.set(true));
            let expected = crate::parse_html(&html);
            assert_styles_equal(&actual.root, &expected.root);
        }
    }
}

#[cfg(test)]
mod custom_scope_noop_tests {
    use super::*;
    use std::sync::Arc;

    thread_local! {
        static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static ROOT_PUBLICATION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // [scope map clones, canonical resolutions, preserved scope identities].
        static WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    }
    pub(super) fn disabled() -> bool { DISABLED.with(|flag| flag.get()) }
    pub(super) fn root_publication_disabled() -> bool {
        ROOT_PUBLICATION_DISABLED.with(|flag| flag.get())
    }
    pub(super) fn record(index: usize) {
        if ACTIVE.with(|flag| flag.get()) {
            WORK.with(|work| { let mut value = work.get(); value[index] += 1; work.set(value); });
        }
    }
    struct Scope(bool, bool);
    impl Scope {
        fn enter(old: bool) -> Self {
            WORK.with(|work| work.set([0; 3]));
            Self(DISABLED.with(|flag| flag.replace(old)), ACTIVE.with(|flag| flag.replace(true)))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            DISABLED.with(|flag| flag.set(self.0));
            ACTIVE.with(|flag| flag.set(self.1));
        }
    }

    fn cascade(html: &str, old: bool) -> (WebCore, [usize; 3]) {
        let _scope = Scope::enter(old);
        let doc = crate::parse_html(html);
        (doc.root, WORK.with(|work| work.get()))
    }

    fn assert_styles_equal(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{} {:?}",
            actual.tag, actual.attributes.get("id"));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles_equal(actual, expected);
        }
    }

    struct RootPublicationScope(bool);
    impl RootPublicationScope {
        fn enter(old: bool) -> Self {
            Self(ROOT_PUBLICATION_DISABLED.with(|flag| flag.replace(old)))
        }
    }
    impl Drop for RootPublicationScope {
        fn drop(&mut self) {
            ROOT_PUBLICATION_DISABLED.with(|flag| flag.set(self.0));
        }
    }

    fn root_publication_pass(root: &WebCore, sheet: &Stylesheet, old: bool,
        width: f32, height: f32) -> (WebCore, [usize; 3], ShareCache) {
        let _publication = RootPublicationScope::enter(old);
        let _work = Scope::enter(false);
        let mut root = root.clone();
        let mut cache = ShareCache::new();
        apply_cascade_inner(&mut root, sheet, None, 16.0, &mut Vec::new(),
            0, 1, 0, 1, width, height, 0, false, 0, "",
            &sheet.variables, &mut Vec::new(), &mut CounterState::default(),
            &HashSet::new(), &HashSet::new(), &HashSet::new(), &[],
            &Default::default(), &[], &[], &mut cache, None, None);
        (root, WORK.with(|work| work.get()), cache)
    }

    fn root_publication_fixture(css: &str) -> (WebCore, Stylesheet) {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(css);
        // This is the loader's seeded root map, including unrelated inherited tokens.
        for index in 0..2048 {
            sheet.variables.insert(format!("--seed-{index}"), format!("value-{index}"));
        }
        sheet.variables.insert("--base".into(), "12px".into());
        sheet.variables.insert("--tone".into(), "blue".into());
        sheet.rebuild_index();
        let mut root = WebCore::new("html");
        for index in 0..96 {
            for class in ["read", "repeat"] {
                let mut child = WebCore::new("div");
                child.attributes.insert("class", class);
                // Different attributes keep the ordinary complete-style cache out of this oracle.
                child.attributes.insert("id", format!("{class}-{index}"));
                root.children.push(child);
            }
        }
        (root, sheet)
    }

    #[test]
    fn retained_scope_publication_inherited_only_retention_reduces_owner_gap() {
        let (mut root, sheet) = root_publication_fixture(r#"
            :root { box-shadow:0 0 1vh blue; }
            .read { color:var(--tone); }
            .repeat { --local:var(--base); width:var(--local); color:var(--tone); }
        "#);
        root.attributes.insert("style", "--vh:963px");
        let mut wrapper = WebCore::new("section");
        wrapper.children = std::mem::take(&mut root.children);
        root.children.push(wrapper);
        let (warm, _, _) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let published_wrapper = warm.children[0].style.clone();
        let (actual, work, cache) = root_publication_pass(&warm, &sheet, false, 800.0, 400.0);
        let (expected, old_work, old_cache) = root_publication_pass(&warm, &sheet, true, 800.0, 400.0);
        assert_styles_equal(&actual, &expected);
        assert!(!Arc::ptr_eq(&actual.style, &warm.style), "viewport shadow must change the root style");
        assert!(Arc::ptr_eq(&actual.children[0].style, &published_wrapper),
            "the inherited-only wrapper must retain its unchanged style");
        // The root style changed, but its unchanged variable scope keeps the
        // published Arc, so inheriting descendants compare it by pointer.
        assert!(Arc::ptr_eq(&actual.style.custom_props, &published_wrapper.custom_props));
        assert_eq!(work[0], 2, "one root preparation plus one authenticated local preparation");
        assert_eq!(work[1], 2);
        assert_eq!(old_work[0], 97);
        assert_eq!(old_work[1], 97);
        assert_eq!(cache.variable_scope_count, 1);
        assert_eq!(cache.variable_revert_scans, 2);
        assert_eq!(old_cache.variable_revert_scans, 192);
        for child in &actual.children[0].children {
            assert_eq!(child.style.text.color, Color::rgb(0, 0, 255));
            if child.attributes.get("class").is_some_and(|class| class == "repeat") {
                assert_eq!(child.style.box_.width, CssLength::Px(12.0));
            }
        }
    }

    #[test]
    fn retained_scope_publication_inherited_only_nested_scope_and_mutations_are_exact() {
        let (mut root, sheet) = root_publication_fixture(r#"
            :root { box-shadow:0 0 1vh blue; }
            .owner { --base:20px; }
            .read { color:var(--tone); }
            .repeat { --local:var(--base);width:var(--local);color:var(--tone); }
        "#);
        root.attributes.insert("style", "--vh:963px");
        let mut inner = WebCore::new("div");
        inner.children = std::mem::take(&mut root.children);
        let mut owner = WebCore::new("section");
        owner.attributes.insert("class", "owner");
        owner.children.push(inner);
        let mut wrapper = WebCore::new("article");
        wrapper.children.push(owner);
        root.children.push(wrapper);
        let (warm, _, _) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let retained_wrapper = warm.children[0].style.clone();
        let retained_owner = warm.children[0].children[0].style.clone();
        let (actual, work, cache) = root_publication_pass(&warm, &sheet, false, 800.0, 400.0);
        let (expected, old_work, old_cache) = root_publication_pass(&warm, &sheet, true, 800.0, 400.0);
        assert_styles_equal(&actual, &expected);
        assert!(Arc::ptr_eq(&actual.children[0].style, &retained_wrapper));
        assert!(Arc::ptr_eq(&actual.children[0].children[0].style, &retained_owner));
        assert!(!Arc::ptr_eq(&retained_wrapper.custom_props, &retained_owner.custom_props));
        assert_eq!(work[0], 3, "root, real nested scope, and one shared leaf scope");
        assert_eq!(work[1], 3);
        assert_eq!(old_work[0], 98);
        assert_eq!(old_work[1], 98);
        assert_eq!(cache.variable_scope_count, 2);
        assert_eq!(cache.variable_revert_scans, 2);
        assert_eq!(old_cache.variable_revert_scans, 192);
        root = actual;
        for (turn, height, color, width) in [
            (0, 500.0, Color::rgb(36, 104, 172), 20.0),
            (1, 350.0, Color::rgb(36, 104, 172), 28.0),
            (2, 600.0, Color::rgb(0, 0, 255), 28.0),
        ] {
            match turn {
                0 => { root.children[0].attributes.insert("style", "--tone:#2468ac"); }
                1 => {
                    root.children[0].children[0].attributes.insert("style", "--base:28px");
                    let mut stale = retained_owner.custom_props.clone();
                    Arc::make_mut(&mut stale).insert("--base".into(), "99px".into());
                    Arc::make_mut(&mut root.children[0].children[0].style).custom_props = stale;
                }
                _ => { root.children[0].attributes.remove("style"); }
            }
            let (actual, _, _) = root_publication_pass(&root, &sheet, false, 800.0, height);
            let (expected, _, _) = root_publication_pass(&root, &sheet, true, 800.0, height);
            assert_styles_equal(&actual, &expected);
            for child in &actual.children[0].children[0].children[0].children {
                assert_eq!(child.style.text.color, color, "turn {turn}");
                if child.attributes.get("class").is_some_and(|class| class == "repeat") {
                    assert_eq!(child.style.box_.width, CssLength::Px(width), "turn {turn}");
                }
            }
            assert_eq!(retained_owner.custom_props.get("--base").map(String::as_str), Some("20px"));
            assert_eq!(retained_owner.custom_props.get("--tone").map(String::as_str), Some("blue"));
            root = actual;
        }
    }

    #[test]
    fn retained_scope_publication_inherited_only_typed_registration_and_rollback_are_exact() {
        for value in ["calc(1em + 1vw)", "inherit", "initial", "revert", "revert-layer", "var(--missing)"] {
            let css = format!(r#"
                @property --branch {{ syntax:"<length>";inherits:true;initial-value:3px; }}
                :root {{ box-shadow:0 0 1vh blue; }}
                @layer base,top;
                @layer base {{ .owner {{ --branch:20px; }} }}
                @layer top {{ .owner {{ --branch:{value};font-size:20px; }} }}
                .read {{ color:var(--tone);width:var(--branch); }}
                .repeat {{ --local:var(--branch,9px);width:var(--local); }}
                .read::before {{ content:"neutral";width:var(--branch); }}
            "#);
            let (mut root, mut sheet) = root_publication_fixture(&css);
            root.attributes.insert("style", "--vh:963px");
            let mut owner = WebCore::new("section");
            owner.attributes.insert("class", "owner");
            owner.children = std::mem::take(&mut root.children);
            let mut wrapper = WebCore::new("article");
            wrapper.children.push(owner);
            root.children.push(wrapper);
            sheet.set_media_environment(320.0, 600.0, 1.0);
            let (warm, _, _) = root_publication_pass(&root, &sheet, false, 320.0, 600.0);
            let retained_wrapper = warm.children[0].style.clone();
            let retained_owner = warm.children[0].children[0].style.clone();
            sheet.set_media_environment(320.0, 400.0, 1.0);
            let (actual, _, _) = root_publication_pass(&warm, &sheet, false, 320.0, 400.0);
            let (expected, _, _) = root_publication_pass(&warm, &sheet, true, 320.0, 400.0);
            assert_styles_equal(&actual, &expected);
            assert!(Arc::ptr_eq(&actual.children[0].style, &retained_wrapper), "{value}");
            assert!(Arc::ptr_eq(&actual.children[0].children[0].style, &retained_owner), "{value}");
            assert!(actual.children[0].children[0].children[0].style.before_style.is_some());
            root = actual;
            for (width, height, inherits) in [(900.0, 450.0, true), (900.0, 550.0, false), (320.0, 600.0, true)] {
                sheet.set_media_environment(width, height, 1.0);
                Arc::make_mut(&mut sheet.registered_properties).get_mut("--branch")
                    .expect("active typed registration").inherits = inherits;
                let (actual, _, _) = root_publication_pass(&root, &sheet, false, width, height);
                let (expected, _, _) = root_publication_pass(&root, &sheet, true, width, height);
                assert_styles_equal(&actual, &expected);
                assert_eq!(retained_wrapper.custom_props.get("--tone").map(String::as_str), Some("blue"));
                root = actual;
            }
        }
    }

    #[test]
    fn retained_scope_publication_inline_root_second_cascade_reuses_exact_owner() {
        let (mut root, sheet) = root_publication_fixture(r#"
            .read { color:var(--tone); }
            .repeat { --local:var(--base); width:var(--local); color:var(--tone); }
        "#);
        root.attributes.insert("style", "--vh:963px");
        let (warm, _, _) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let published = warm.style.clone();
        let (actual, work, cache) = root_publication_pass(&warm, &sheet, false, 800.0, 600.0);
        let (expected, old_work, old_cache) = root_publication_pass(&warm, &sheet, true, 800.0, 600.0);
        assert_styles_equal(&actual, &expected);
        assert!(Arc::ptr_eq(&actual.style, &published), "must retain the full root style");
        assert!(Arc::ptr_eq(&expected.style, &published), "old path must exercise the same retention");
        assert_eq!(work[0], 2, "one root scope and one shared functional local scope");
        assert_eq!(work[1], 2);
        assert_eq!(old_work[0], 97);
        assert_eq!(old_work[1], 97);
        assert_eq!(cache.variable_revert_scans, 2);
        assert_eq!(old_cache.variable_revert_scans, 192);
        assert_eq!(actual.style.custom_props.get("--vh").map(String::as_str), Some("963px"));
        for child in actual.children.iter().filter(|child|
            child.attributes.get("class").is_some_and(|class| class == "read")) {
            assert!(Arc::ptr_eq(&child.style.custom_props, &published.custom_props));
            assert_eq!(child.style.text.color, Color::rgb(0, 0, 255));
        }
    }

    #[test]
    fn retained_scope_publication_nonroot_second_cascade_reuses_exact_owner() {
        let (mut root, sheet) = root_publication_fixture(r#"
            .owner { --branch:var(--base); }
            .read { color:var(--tone); }
            .repeat { --local:var(--branch); width:var(--local); color:var(--tone); }
        "#);
        let mut owner = WebCore::new("section");
        owner.attributes.insert("class", "owner");
        owner.children = std::mem::take(&mut root.children);
        root.children.push(owner);
        let (warm, _, _) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let published = warm.children[0].style.clone();
        let (actual, work, cache) = root_publication_pass(&warm, &sheet, false, 800.0, 600.0);
        let (expected, old_work, old_cache) = root_publication_pass(&warm, &sheet, true, 800.0, 600.0);
        assert_styles_equal(&actual, &expected);
        assert!(Arc::ptr_eq(&actual.children[0].style, &published));
        assert!(Arc::ptr_eq(&expected.children[0].style, &published));
        assert_eq!(work[0], 2);
        assert_eq!(work[1], 2);
        assert_eq!(old_work[0], 97);
        assert_eq!(old_work[1], 97);
        // The owner's unchanged scope keeps its Arc, so the shared leaf scope
        // is found by identity without another revert scan.
        assert_eq!(cache.variable_revert_scans, 2);
        assert_eq!(old_cache.variable_revert_scans, 193);
        for child in &actual.children[0].children {
            if child.attributes.get("class").is_some_and(|class| class == "read") {
                assert!(Arc::ptr_eq(&child.style.custom_props, &published.custom_props));
            } else {
                assert_eq!(child.style.box_.width, CssLength::Px(12.0));
            }
        }
    }

    #[test]
    fn retained_scope_publication_registered_context_mutation_and_rollback_are_exact() {
        for declaration in ["calc(1em + 1vw)", "inherit", "revert-layer", "var(--missing)"] {
            let css = format!(r#"
                @property --branch {{ syntax:"<length>";inherits:true;initial-value:3px; }}
                @layer base,top;
                @layer base {{ .owner {{ --branch:20px; }} }}
                @layer top {{ .owner {{ --branch:{declaration};font-size:20px; }} }}
                .read {{ width:var(--branch);color:var(--tone); }}
                .repeat {{ --local:var(--branch,9px);width:var(--local); }}
                .read::before {{ content:"neutral";width:var(--branch); }}
            "#);
            let (mut root, mut sheet) = root_publication_fixture(&css);
            let mut owner = WebCore::new("section");
            owner.attributes.insert("class", "owner");
            owner.children = std::mem::take(&mut root.children);
            root.children.push(owner);
            sheet.set_media_environment(320.0, 600.0, 1.0);
            let (warm, _, _) = root_publication_pass(&root, &sheet, false, 320.0, 600.0);
            let published = warm.children[0].style.clone();
            let (actual, _, _) = root_publication_pass(&warm, &sheet, false, 320.0, 600.0);
            let (expected, _, _) = root_publication_pass(&warm, &sheet, true, 320.0, 600.0);
            assert_styles_equal(&actual, &expected);
            assert!(Arc::ptr_eq(&actual.children[0].style, &published), "{declaration}");
            assert!(actual.children[0].children[0].style.before_style.is_some());
            root = actual;
            for (width, inherits, tone) in [(900.0, true, "red"), (900.0, false, "blue"), (320.0, true, "revert-layer")] {
                sheet.set_media_environment(width, 600.0, 1.0);
                Arc::make_mut(&mut sheet.registered_properties)
                    .get_mut("--branch").expect("active typed registration").inherits = inherits;
                sheet.variables.insert("--tone".into(), tone.into());
                let (actual, _, _) = root_publication_pass(&root, &sheet, false, width, 600.0);
                let (expected, _, _) = root_publication_pass(&root, &sheet, true, width, 600.0);
                assert_styles_equal(&actual, &expected);
                assert_eq!(published.custom_props.get("--tone").map(String::as_str), Some("blue"));
                root = actual;
            }
        }
    }

    #[test]
    fn root_scope_publication_seeded_noop_reduces_scans_clones_and_resolutions() {
        let (root, sheet) = root_publication_fixture(r#"
            :root { --base:12px; --tone:blue; }
            .read { color:var(--tone); }
            .repeat { --local:var(--base); width:var(--local); color:var(--tone); }
        "#);
        let (actual, work, cache) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let (expected, old_work, old_cache) = root_publication_pass(&root, &sheet, true, 800.0, 600.0);
        assert_styles_equal(&actual, &expected);
        assert_eq!(old_work[0], 96);
        assert_eq!(old_work[1], 96);
        assert_eq!(work[0], 1);
        assert_eq!(work[1], 1);
        assert_eq!(old_cache.variable_revert_scans, 192);
        assert_eq!(cache.variable_revert_scans, 2);
        assert_eq!(cache.variable_scope_count, 1);
        for child in &actual.children {
            assert_eq!(child.style.text.color, Color::rgb(0, 0, 255));
            if child.attributes.get("class").is_some_and(|class| class == "read") {
                assert!(Arc::ptr_eq(&child.style.custom_props, &actual.style.custom_props));
            } else {
                assert_eq!(child.style.box_.width, CssLength::Px(12.0));
                assert!(!Arc::ptr_eq(&child.style.custom_props, &actual.style.custom_props));
                assert!(Arc::ptr_eq(&child.style.custom_props, &actual.children[1].style.custom_props));
            }
        }
    }

    #[test]
    fn root_scope_publication_same_count_cow_and_revert_keep_exact_styles() {
        let (mut root, mut sheet) = root_publication_fixture(r#"
            .read { color:var(--tone); }
            .repeat { --local:var(--base); width:var(--local); color:var(--tone); }
        "#);
        let count = sheet.variables.len();
        let (first, _, _) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
        let retained = first.style.custom_props.clone();
        root = first;
        Arc::make_mut(&mut root.style).custom_props = {
            let mut scope = retained.clone();
            Arc::make_mut(&mut scope).insert("--tone".into(), "red".into());
            scope
        };
        for (base, tone) in [("20px", "red"), ("7px", "revert-layer"), ("12px", "blue")] {
            sheet.variables.insert("--base".into(), base.into());
            sheet.variables.insert("--tone".into(), tone.into());
            assert_eq!(sheet.variables.len(), count);
            let (actual, work, cache) = root_publication_pass(&root, &sheet, false, 800.0, 600.0);
            let (expected, _, _) = root_publication_pass(&root, &sheet, true, 800.0, 600.0);
            assert_styles_equal(&actual, &expected);
            assert_eq!(actual.style.custom_props.as_ref(), &sheet.variables);
            assert_eq!(work[0], 1);
            assert_eq!(work[1], 1);
            assert_eq!(cache.variable_revert_scans, 2);
            assert_eq!(retained.get("--base").map(String::as_str), Some("12px"));
            assert_eq!(retained.get("--tone").map(String::as_str), Some("blue"));
            root = actual;
        }
    }

    #[test]
    fn root_scope_publication_registered_context_and_changed_root_match_old_path() {
        for css in [
            ":root{--base:var(--missing,20px)}.repeat{--local:var(--base);width:var(--local)}",
            ":root{--base:initial}.repeat{--local:var(--base,9px);width:var(--local)}",
            r#"@property --base{syntax:"<length>";inherits:false;initial-value:3px}
                :root{font-size:20px;--base:calc(1em + 1vw)}
                .repeat{--base:calc(1em + 1vw);--local:var(--base);width:var(--local)}
                .read::before{content:"neutral";width:var(--base)}"#,
            r#"@property --base{syntax:"<length>";inherits:true;initial-value:3px}
                @layer base,top;
                @layer base{:root{--base:20px}}
                @layer top{:root{--base:revert-layer}}
                .repeat{--local:var(--base);width:var(--local)}"#,
        ] {
            let (root, mut sheet) = root_publication_fixture(css);
            for width in [320.0, 900.0, 320.0] {
                sheet.set_media_environment(width, 600.0, 1.0);
                let (actual, _, _) = root_publication_pass(&root, &sheet, false, width, 600.0);
                let (expected, _, _) = root_publication_pass(&root, &sheet, true, width, 600.0);
                assert_styles_equal(&actual, &expected);
                let vars = &actual.style.custom_props;
                assert_eq!(vars.get("--seed-2047"), sheet.variables.get("--seed-2047"));
            }
        }
    }

    #[test]
    fn custom_scope_noop_functional_declarations_preserve_identity_and_reduce_work() {
        let mut html = String::from(r#"<style>
            :root { --base:12px; --tone:rgb(10,20,30); --space:var(--base); }
            .repeat { --tone:rgb(10,20,30); --space:var(--base);
                      color:var(--tone); width:var(--space); }
            .changed { --tone:rgb(40,50,60); }
            </style>"#);
        for branch in 0..3 {
            // Distinct inherited scopes prevent the existing cache from reusing
            // the first branch's entire depth chain in the old-path oracle.
            let spacing = 12 + branch;
            html.push_str(&format!("<section style='--base:{spacing}px;--space:{spacing}px'>"));
            for depth in 0..48 {
                html.push_str(&format!("<div class=repeat id=b{branch}d{depth}>"));
            }
            html.push_str(&format!("<div class='repeat changed' id=changed{branch}><div id=leaf{branch}>Neutral</div></div>"));
            for _ in 0..48 { html.push_str("</div>"); }
            html.push_str("</section>");
        }
        let (actual, work) = cascade(&html, false);
        let (expected, old_work) = cascade(&html, true);
        assert_styles_equal(&actual, &expected);
        assert!(old_work[0] >= 144, "old scope clones: {old_work:?}");
        for index in [0, 1] {
            assert!(work[index] * 8 < old_work[index],
                "canonical no-op reuse must reduce clones and resolutions: {work:?} / {old_work:?}");
        }
        assert!(work[2] > 0, "the canonical no-op path must actually be admitted");
        for branch in 0..3 {
            let first = crate::dom::query_selector(&actual, &format!("#b{branch}d0")).unwrap();
            let last = crate::dom::query_selector(&actual, &format!("#b{branch}d47")).unwrap();
            let changed = crate::dom::query_selector(&actual, &format!("#changed{branch}")).unwrap();
            let leaf = crate::dom::query_selector(&actual, &format!("#leaf{branch}")).unwrap();
            assert!(Arc::ptr_eq(&first.style.custom_props, &last.style.custom_props));
            assert_eq!(last.style.custom_props.get("--space"), Some(&format!("{}px", 12 + branch)));
            assert!(!Arc::ptr_eq(&last.style.custom_props, &changed.style.custom_props));
            assert!(Arc::ptr_eq(&changed.style.custom_props, &leaf.style.custom_props));
            assert_eq!(changed.style.text.color, Color::rgb(40, 50, 60));
        }
    }

    #[test]
    fn custom_scope_noop_change_report_matches_exact_canonical_map() {
        let inherited = crate::types::var_map::VarMap::from([
            ("--base".into(), "12px".into()),
            ("--space".into(), "12px".into()),
            ("--tone".into(), "rgb(10,20,30)".into()),
        ]);
        for (name, value, should_change) in [
            ("--tone", "rgb(10,20,30)", false),
            ("--space", "var(--base)", false),
            ("--space", "var(--missing)", true),
            ("--absent", "var(--missing)", false),
            ("--space", "var(--space)", true),
            ("--space", "inherit", false),
            ("--space", "unset", false),
            ("--space", "initial", true),
            ("--space", "revert", false),
            ("--space", "revert-layer", false),
            ("--space", "13px", true),
        ] {
            let declarations = [CustomDeclaration::inline(name, value, false)];
            let mut vars = inherited.clone();
            let changed = resolve_registered_custom_properties(&declarations,
                &inherited, &inherited, None, &mut vars,
                super::super::registered_properties::RegisteredValueContext::default(),
                &[], None, false);
            assert_eq!(changed, vars != inherited, "{name}:{value}");
            assert_eq!(changed, should_change, "{name}:{value}: {vars:?}");
        }
        // Winner order and dependency resolution must not expose intermediate writes.
        let declarations = [
            CustomDeclaration::inline("--space", "99px", false),
            CustomDeclaration::inline("--space", "var(--base)", false),
            CustomDeclaration::inline("--base", "var(--space)", false),
        ];
        let mut vars = inherited.clone();
        let changed = resolve_registered_custom_properties(&declarations,
            &inherited, &inherited, None, &mut vars,
            super::super::registered_properties::RegisteredValueContext::default(),
            &[], None, false);
        assert!(changed);
        assert!(!vars.contains_key("--space"));
        assert!(!vars.contains_key("--base"));
        assert_eq!(vars.get("--tone"), inherited.get("--tone"));
    }

    #[test]
    fn custom_scope_noop_registered_context_rollback_and_state_styles_match_old_path() {
        for (parent, value, initial) in [
            ("20px", "inherit", "3px"),
            ("40px", "initial", "7px"),
            ("20px", "unset", "3px"),
            ("40px", "revert", "7px"),
            ("20px", "revert-layer", "3px"),
            ("40px", "calc(1em + 1rem + 1vw)", "7px"),
            ("20px", "var(--fallback)", "3px"),
            ("40px", "var(--missing)", "7px"),
            ("20px", "var(--space)", "3px"),
        ] {
            let html = format!(r#"<style>
                @property --space {{ syntax:"<length>"; inherits:false; initial-value:{initial}; }}
                @property --ink {{ syntax:"<color>"; inherits:true; initial-value:blue; }}
                :root {{ --fallback:7px; --label:"neutral"; font-size:20px; }}
                section {{ --space:{parent}; --ink:rgb(10,20,30); font-size:12px; }}
                @layer base, top;
                @layer base {{ .repeat {{ --space:10px; color:var(--ink); width:var(--space); }} }}
                @layer top {{ .repeat {{ --space:{value}; --ink:rgb(10,20,30); }} }}
                .repeat:hover {{ --ink:red; color:var(--ink); }}
                .repeat:visited {{ --ink:purple; color:var(--ink); }}
                .repeat::before {{ content:var(--label); width:var(--space); }}
                .repeat::after {{ --space:inherit; content:"after"; width:var(--space); }}
                </style><section><a id=a class=repeat href='/a'>A
                <span id=b class=repeat style="--label:'inline';color:var(--ink)!important">B</span>
                </a><div id=c class=repeat style="--space:initial;width:var(--space)">C</div></section>"#);
            let (actual, _) = cascade(&html, false);
            let (expected, _) = cascade(&html, true);
            assert_styles_equal(&actual, &expected);
        }
    }
}

#[cfg(test)]
mod variable_revert_fact_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn inherited_immutable_variable_scope_scans_once() {
        let scope = Arc::new(crate::types::var_map::VarMap::from([("--ink".into(), "blue".into())]));
        let mut cache = ShareCache::new();
        for _ in 0..100 {
            assert!(!cache.variables_mention_revert(&scope, Some(&scope)));
        }
        assert_eq!(cache.variable_revert_scans, 1);
        assert_eq!(cache.variable_revert_facts.len(), 1);
    }

    #[test]
    fn new_or_mutated_variable_scopes_do_not_reuse_inherited_revert_fact() {
        let mut scope = Arc::new(crate::types::var_map::VarMap::from([("--ink".into(), "blue".into())]));
        let inherited = scope.clone();
        let mut cache = ShareCache::new();
        assert!(!cache.variables_mention_revert(&scope, Some(&scope)));
        Arc::make_mut(&mut scope).insert("--rollback".into(), "REVERT-layer".into());
        assert!(!Arc::ptr_eq(&scope, &inherited));
        assert!(cache.variables_mention_revert(&scope, Some(&scope)));
        assert!(!cache.variables_mention_revert(&inherited, Some(&inherited)));
        assert_eq!(cache.variable_revert_scans, 2);
    }

    #[test]
    fn non_revert_values_and_state_modified_unowned_scopes_keep_direct_scan_parity() {
        let scope = Arc::new(crate::types::var_map::VarMap::from([
            ("--ink".into(), "blue".into()),
            ("--label".into(), "preview reverse direction".into()),
        ]));
        let mut cache = ShareCache::new();
        assert!(!cache.variables_mention_revert(&scope, Some(&scope)));
        let mut state_vars = scope.as_ref().clone();
        state_vars.insert("--ink".into(), "revert-layer".into());
        // State overlays own a mutable map, not the inherited immutable Arc.
        assert!(cache.variables_mention_revert(&state_vars, None));
        assert!(cache.variables_mention_revert(&state_vars, Some(&scope)),
            "a mismatched owner must also fall back to a direct scan");
        state_vars.insert("--ink".into(), "red".into());
        assert!(!cache.variables_mention_revert(&state_vars, None));
        assert_eq!(cache.variable_revert_scans, 4);
        assert_eq!(cache.variable_revert_facts.len(), 1);
    }

    #[test]
    fn inherited_variable_fact_does_not_replace_hover_state_custom_properties() {
        let doc = crate::parse_html(
            "<style>:root{--ink:blue}button{color:var(--ink)}\
             button:hover{--ink:red;color:var(--ink)}</style><button id=b>Text</button>"
        );
        let button = crate::dom::query_selector(&doc.root, "#b").unwrap();
        assert_eq!(button.style.text.color, Color::rgb(0, 0, 255));
        assert_eq!(button.style.hover_style.as_ref().expect("hover variant").text.color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn variable_revert_fact_capacity_preserves_direct_scan_results() {
        let mut cache = ShareCache::new();
        for _ in 0..MAX_CACHED_VARIABLE_SCOPES {
            let scope = Arc::new(crate::types::var_map::VarMap::from([("--ink".into(), "blue".into())]));
            assert!(!cache.variables_mention_revert(&scope, Some(&scope)));
        }
        let scope = Arc::new(crate::types::var_map::VarMap::from([("--ink".into(), "revert-layer".into())]));
        for _ in 0..2 { assert!(cache.variables_mention_revert(&scope, Some(&scope))); }
        assert_eq!(cache.variable_revert_facts.len(), MAX_CACHED_VARIABLE_SCOPES);
        assert_eq!(cache.variable_revert_scans, MAX_CACHED_VARIABLE_SCOPES + 2);
    }

    #[test]
    fn a_shadowed_revert_value_is_not_a_visible_mention() {
        let mut parent = crate::types::var_map::VarMap::from([("--ink".into(), "revert".into())]);
        for index in 0..64 { parent.insert(format!("--token-{index}"), "0".into()); }
        let mut child = parent.clone();
        child.insert("--ink".into(), "blue".into());
        assert!(child.any_stored_value(|value| value == "revert"), "the parent layer still holds the shadowed value");
        let mut cache = ShareCache::new();
        assert!(!cache.variables_mention_revert(&child, None));
        assert!(cache.variables_mention_revert(&parent, None));
    }
}

/// Every rule that matched one element, bucketed by what it styles.
///
/// ⛔ ONE shape for both cascades. The parallel pass computes these off-thread
/// and hands them to `apply_cascade_inner`, which otherwise computes them
/// itself — so there is a single matcher, a single set of buckets, and no way
/// for the two paths to disagree about which rules apply to an element.
#[derive(Clone, Default, PartialEq, Hash)]
pub(crate) struct MatchSets {
    pub matched: Vec<(u32, usize, Option<u32>)>,
    pub hover_matched: Vec<(u32, usize, Option<u32>)>,
    pub active_matched: Vec<(u32, usize, Option<u32>)>,
    pub visited_matched: Vec<(u32, usize, Option<u32>)>,
    /// `:visited` rules for `::selection`/`::highlight()`/`::target-text`
    /// (matched without the `:visited`, on links): cascaded into the visited
    /// variant's highlight styles.
    pub visited_selection_matched: Vec<(u32, usize, Option<u32>)>,
    pub before_matched: Vec<(u32, usize, Option<u32>)>,
    pub after_matched: Vec<(u32, usize, Option<u32>)>,
    pub selection_matched: Vec<(u32, usize, Option<u32>)>,
    pub placeholder_matched: Vec<(u32, usize, Option<u32>)>,
    pub marker_matched: Vec<(u32, usize, Option<u32>)>,
    pub backdrop_matched: Vec<(u32, usize, Option<u32>)>,
    pub file_selector_button_matched: Vec<(u32, usize, Option<u32>)>,
    pub details_content_matched: Vec<(u32, usize, Option<u32>)>,
    pub spelling_error_matched: Vec<(u32, usize, Option<u32>)>,
    pub grammar_error_matched: Vec<(u32, usize, Option<u32>)>,
    pub first_line_matched: Vec<(u32, usize, Option<u32>)>,
    pub first_letter_matched: Vec<(u32, usize, Option<u32>)>,
    /// The element is a link or inside one. Read by the visited variant's
    /// `::selection` rollback (`a:link span::selection`, selectors-4 §9.1);
    /// set from the match pass's lazy `inside_link` only when a link-state
    /// `::selection` rule matched, so other elements never walk ancestors.
    pub in_link: bool,
}

impl MatchSets {
    /// Adds matched `@container` rules, each to the bucket of the
    /// pseudo-element its selector targets (css-conditional-5 §2: rules for
    /// a pseudo-element query the containers of its originating element).
    pub(crate) fn extend_container_matches(&mut self, stylesheet: &Stylesheet,
        rules: &[(u32, usize, Option<u32>)]) {
        for &entry in rules {
            let bucket = match stylesheet.rules[entry.1].pseudo_element {
                PseudoElement::None => &mut self.matched,
                PseudoElement::Before => &mut self.before_matched,
                PseudoElement::After => &mut self.after_matched,
                // Custom highlights share the selection bucket; the cascade
                // splits them by name (`highlight::split`).
                PseudoElement::Selection | PseudoElement::Highlight(_) => &mut self.selection_matched,
                PseudoElement::Placeholder => &mut self.placeholder_matched,
                PseudoElement::Marker => &mut self.marker_matched,
                PseudoElement::Backdrop => &mut self.backdrop_matched,
                PseudoElement::FileSelectorButton => &mut self.file_selector_button_matched,
                PseudoElement::DetailsContent => &mut self.details_content_matched,
                PseudoElement::SpellingError => &mut self.spelling_error_matched,
                PseudoElement::GrammarError => &mut self.grammar_error_matched,
                PseudoElement::FirstLine => &mut self.first_line_matched,
                PseudoElement::FirstLetter => &mut self.first_letter_matched,
                PseudoElement::Ignored | PseudoElement::ViewTransition(_) => continue,
            };
            bucket.push(entry);
        }
    }
}

#[cfg(test)]
impl MatchSets {
    /// Matches in every list, for per-rule match accounting.
    pub(crate) fn total_len(&self) -> usize {
        [&self.matched, &self.hover_matched, &self.active_matched, &self.visited_matched,
            &self.visited_selection_matched, &self.before_matched,
            &self.after_matched, &self.selection_matched, &self.placeholder_matched, &self.marker_matched,
            &self.backdrop_matched, &self.file_selector_button_matched, &self.details_content_matched,
            &self.spelling_error_matched, &self.grammar_error_matched, &self.first_line_matched,
            &self.first_letter_matched].iter().map(|list| list.len()).sum()
    }
}

/// Precomputed match results, keyed by `node_id`.
///
/// ⛔ `node_id`, not a path through `children`. A path is invalidated the moment
/// `build_pseudo_element_boxes` inserts a `::before` at index 0 during the apply
/// walk: every later sibling then reads its neighbour's rules, and the last one
/// reads none at all. `node_id` is stable across that insertion.
pub(crate) type MatchMap = HashMap<u32, MatchSets>;

/// Debug-only view of what the cascade matcher sees for one live element.
///
/// This deliberately calls the same `match_rules` entry point used by both the
/// serial and parallel cascades, so browser inspection can distinguish "selector
/// matching failed" from "the matched declarations were not applied" without
/// reimplementing selector behavior in the example app.
#[derive(Clone, Debug, Default)]
pub struct CssMatchDebugReport {
    pub node_id: u32,
    pub tag: String,
    pub id: String,
    pub class_attr: String,
    pub candidate_rule_indices: Vec<usize>,
    pub matched_rule_indices: Vec<usize>,
    pub hover_rule_indices: Vec<usize>,
    pub active_rule_indices: Vec<usize>,
    pub visited_rule_indices: Vec<usize>,
    pub before_rule_indices: Vec<usize>,
    pub after_rule_indices: Vec<usize>,
}

/// Run the normal cascade matcher against the element with `target_node_id`.
pub fn debug_match_report_for_node(
    root: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    target_node_id: u32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    fragment_target_id: u32,
    document_url: &str,
) -> Option<CssMatchDebugReport> {
    debug_match_report_for_node_with_active(
        root,
        stylesheet,
        target_node_id,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        fragment_target_id,
        document_url,
        0,
    )
}

pub fn debug_match_report_for_node_with_active(
    root: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    target_node_id: u32,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    fragment_target_id: u32,
    document_url: &str,
    active_box: u32,
) -> Option<CssMatchDebugReport> {
    fn walk(
        node: &crate::types::WebCore,
        stylesheet: &Stylesheet,
        target_node_id: u32,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        hover_chain: &std::collections::HashSet<u32>,
        focus_within_chain: &std::collections::HashSet<u32>,
        active_chain: &std::collections::HashSet<u32>,
        fragment_target_id: u32,
        document_url: &str,
        ancestors: &mut Vec<AncestorInfo>,
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
        prev_siblings: &[SiblingInfo],
        siblings: &std::sync::Arc<Vec<SiblingInfo>>,
        next_siblings: &[SiblingInfo],
        next_sibling_nodes: &[&crate::types::WebCore],
    ) -> Option<CssMatchDebugReport> {
        if node.node_id == target_node_id {
            let id = node.attributes.get("id").map(|s| s.as_str());
            let class_attr = node
                .attributes
                .get("class")
                .map(|s| s.as_str())
                .unwrap_or("");
            let mut candidates = Vec::new();
            stylesheet.candidate_rules(
                &node.tag,
                id,
                class_attr.split_ascii_whitespace(),
                &mut candidates,
            );
            let mut scratch = Vec::new();
            let sets = match_rules(
                node,
                stylesheet,
                ancestors,
                &[],
                child_index,
                sibling_count,
                type_child_index,
                type_sibling_count,
                vw,
                vh,
                focused_box,
                keyboard_focus,
                hover_chain,
                focus_within_chain,
                active_chain,
                fragment_target_id,
                document_url,
                prev_siblings,
                siblings,
                next_siblings,
                next_sibling_nodes,
                &mut scratch,
                None,
            );
            return Some(CssMatchDebugReport {
                node_id: node.node_id,
                tag: node.tag.clone(),
                id: id.unwrap_or("").to_string(),
                class_attr: class_attr.to_string(),
                candidate_rule_indices: candidates,
                matched_rule_indices: sets.matched.iter().map(|(_, idx, _)| *idx).collect(),
                hover_rule_indices: sets.hover_matched.iter().map(|(_, idx, _)| *idx).collect(),
                active_rule_indices: sets.active_matched.iter().map(|(_, idx, _)| *idx).collect(),
                visited_rule_indices: sets
                    .visited_matched
                    .iter()
                    .map(|(_, idx, _)| *idx)
                    .collect(),
                before_rule_indices: sets.before_matched.iter().map(|(_, idx, _)| *idx).collect(),
                after_rule_indices: sets.after_matched.iter().map(|(_, idx, _)| *idx).collect(),
            });
        }
        if !crate::layout::stack_guard::cascade_depth_allows(ancestors.len()) || !node.is_element() {
            return None;
        }

        ancestors.push(AncestorInfo { shadow_host: false,
            focus_host: super::matching::is_focus_host(node, focused_box, focus_within_chain),
            tag: node.tag.clone(),
            namespaces: node.namespaces.clone(),
            attributes: std::sync::Arc::new(node.attributes.clone()),
            auto_direction: super::matching::auto_direction(node),
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            node_id: node.node_id,
            siblings: siblings.clone(),
            prev_siblings: super::matching::ancestor_sibling_fallback(siblings, child_index, prev_siblings),
        });

        let children = node.effective_children();
        let n_children = children.len();
        let type_positions = super::matching::expanded_name_positions(children.iter());
        let n_elem_children = children.iter().filter(|c| c.is_element()).count();
        let mut elem_pos = 0usize;
        let elem_indices: Vec<usize> = children
            .iter()
            .map(|c| {
                if !c.is_element() {
                    0
                } else {
                    let p = elem_pos;
                    elem_pos += 1;
                    p
                }
            })
            .collect();
        let child_siblings = std::sync::Arc::new(children
            .iter()
            .filter(|c| c.is_element())
            .map(SiblingInfo::from_node)
            .collect::<Vec<_>>());
        let child_nodes = children.iter().collect::<Vec<_>>();
        for (i, child) in children.iter().enumerate() {
            let (ci, ns) = if !child.is_element() {
                (i, n_children)
            } else {
                (elem_indices[i], n_elem_children)
            };
            let prev_elem = if child.is_element() {
                &child_siblings[..elem_indices[i]]
            } else {
                &[]
            };
            let next_elem = if child.is_element() {
                &child_siblings[elem_indices[i].saturating_add(1)..]
            } else {
                &[]
            };
            let next_nodes = if i + 1 < child_nodes.len() {
                &child_nodes[i + 1..]
            } else {
                &[]
            };
            if let Some(report) = walk(
                child,
                stylesheet,
                target_node_id,
                vw,
                vh,
                focused_box,
                keyboard_focus,
                hover_chain,
                focus_within_chain,
                active_chain,
                fragment_target_id,
                document_url,
                ancestors,
                ci,
                ns,
                type_positions[i].0,
                type_positions[i].1,
                prev_elem,
                &child_siblings,
                next_elem,
                next_nodes,
            ) {
                ancestors.pop();
                return Some(report);
            }
        }
        ancestors.pop();
        None
    }

    let mut ancestors = Vec::new();
    let focus_within_chain = crate::css::build_hover_chain(root, focused_box);
    let active_chain = crate::css::build_hover_chain(root, active_box);
    walk(
        root,
        stylesheet,
        target_node_id,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        hover_chain,
        &focus_within_chain,
        &active_chain,
        fragment_target_id,
        document_url,
        &mut ancestors,
        0,
        1,
        0,
        1,
        &[],
        &Default::default(),
        &[],
        &[],
    )
}

/// Opt-in diagnostics track a bounded rule prefix, not DOM nodes or match results.
/// Counts are candidate attempts after media/container rejection; timings include
/// scope tests, selector/base-state tests and match-bucket insertion, not indexing.
pub(crate) const RULE_MATCH_DIAGNOSTIC_LIMIT: usize = 65_536;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct RuleMatchCost {
    count: u64,
    total_ns: u64,
}

pub(crate) struct RuleMatchDiagnostics {
    costs: Vec<RuleMatchCost>,
}

impl RuleMatchDiagnostics {
    pub(crate) fn new(rule_count: usize) -> Self {
        Self { costs: vec![RuleMatchCost::default(); rule_count.min(RULE_MATCH_DIAGNOSTIC_LIMIT)] }
    }

    fn timer(&mut self, rule_idx: usize) -> Option<RuleMatchTimer<'_>> {
        self.costs.get_mut(rule_idx).map(|cost| RuleMatchTimer {
            cost,
            started: std::time::Instant::now(),
        })
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        debug_assert_eq!(self.costs.len(), other.costs.len());
        for (cost, other) in self.costs.iter_mut().zip(&other.costs) {
            cost.count = cost.count.saturating_add(other.count);
            cost.total_ns = cost.total_ns.saturating_add(other.total_ns);
        }
    }

    #[cfg(test)]
    pub(crate) fn counts(&self) -> Vec<u64> {
        self.costs.iter().map(|cost| cost.count).collect()
    }

    /// `(rule, attempts, total ns)`, most expensive first.
    #[cfg(test)]
    pub(crate) fn ranked(&self) -> Vec<(usize, u64, u64)> {
        self.ranked_costs().into_iter().map(|(idx, cost)| (idx, cost.count, cost.total_ns)).collect()
    }

    fn ranked_costs(&self) -> Vec<(usize, &RuleMatchCost)> {
        let mut ranked: Vec<_> = self.costs.iter().enumerate()
            .filter(|(_, cost)| cost.count != 0).collect();
        ranked.sort_unstable_by_key(|(idx, cost)| (std::cmp::Reverse(cost.total_ns), *idx));
        ranked.truncate(128);
        ranked
    }

    pub(crate) fn record(&self, epoch: u64, document_url: &str, stylesheet: &Stylesheet) {
        // Rule costs are summed across jobs, not parallel-pass wall time. The
        // profile recorder also competes these entries with other resource kinds.
        // Retain the pass epoch: a reset during matching must reject old samples.
        // Labels are bounded to 1,024 URL and 512 original-selector characters.
        let document: String = document_url.chars().take(1024).collect();
        for (idx, cost) in self.ranked_costs() {
            let selector: String = stylesheet.rules[idx].original_selector.chars().take(512).collect();
            crate::profile::record_resource_for(
                epoch,
                "cascade-rule",
                &format!("{document} rule:{idx} count:{} tracked_rules:{}/{} selector:{selector}",
                    cost.count, self.costs.len(), stylesheet.rules.len()),
                "parallel-rule-match",
                0,
                std::time::Duration::from_nanos(cost.total_ns),
            );
        }
    }
}

struct RuleMatchTimer<'a> {
    cost: &'a mut RuleMatchCost,
    started: std::time::Instant,
}

impl Drop for RuleMatchTimer<'_> {
    fn drop(&mut self) {
        let ns = self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.cost.count = self.cost.count.saturating_add(1);
        self.cost.total_ns = self.cost.total_ns.saturating_add(ns);
    }
}

#[cfg(test)]
mod rule_match_diagnostic_tests {
    use super::*;

    #[test]
    fn rule_match_diagnostics_bound_prefix_and_drop_counts() {
        let mut stats = RuleMatchDiagnostics::new(RULE_MATCH_DIAGNOSTIC_LIMIT + 1);
        assert_eq!(stats.costs.len(), RULE_MATCH_DIAGNOSTIC_LIMIT);
        assert!(stats.timer(RULE_MATCH_DIAGNOSTIC_LIMIT).is_none());
        assert_eq!(stats.costs[0].count, 0);
        drop(stats.timer(0));
        drop(stats.timer(0));
        drop(stats.timer(RULE_MATCH_DIAGNOSTIC_LIMIT - 1));
        assert_eq!(stats.costs[0].count, 2);
        assert_eq!(stats.costs[RULE_MATCH_DIAGNOSTIC_LIMIT - 1].count, 1);
        assert!(RuleMatchDiagnostics::new(0).timer(0).is_none());
    }

    #[test]
    fn rule_match_diagnostics_merge_saturates_without_retaining_previous_pass() {
        let mut first = RuleMatchDiagnostics::new(2);
        first.costs[0] = RuleMatchCost { count: u64::MAX - 1, total_ns: u64::MAX - 1 };
        let mut second = RuleMatchDiagnostics::new(2);
        second.costs[0] = RuleMatchCost { count: 2, total_ns: 3 };
        second.costs[1] = RuleMatchCost { count: 4, total_ns: 5 };
        first.merge(&second);
        assert_eq!(first.costs[0], RuleMatchCost { count: u64::MAX, total_ns: u64::MAX });
        assert_eq!(first.costs[1], second.costs[1]);
        assert_eq!(RuleMatchDiagnostics::new(2).counts(), vec![0, 0]);
    }

    #[test]
    fn rule_match_diagnostics_rank_aggregate_submillisecond_work_and_bound_reports() {
        let mut stats = RuleMatchDiagnostics::new(130);
        stats.costs[0] = RuleMatchCost { count: 100, total_ns: 100_000 };
        stats.costs[1] = RuleMatchCost { count: 1, total_ns: 90_000 };
        for cost in &mut stats.costs[2..129] {
            *cost = RuleMatchCost { count: 1, total_ns: 1 };
        }
        let ranked = stats.ranked_costs();
        assert_eq!(ranked.len(), 128);
        assert_eq!(ranked[0].0, 0, "rank accumulated work, without a 1ms sample threshold");
        assert_eq!(ranked[1].0, 1);
        assert_eq!(ranked[127].0, 127, "equal costs have deterministic rule-index order");
        assert!(ranked.iter().all(|(idx, _)| *idx != 129), "omit zero-attempt rules");
    }
}

/// Run the selectors of `stylesheet` against one element.
///
/// The only place a selector is tested during a cascade. `candidates_buf` is a
/// scratch Vec the caller owns so the walk allocates once, not once per node.
#[inline]
pub(crate) fn match_rules(
    node: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    ancestor_nodes: &[&crate::types::WebCore],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    candidates_buf: &mut Vec<usize>,
    media_matches: Option<&[bool]>,
) -> MatchSets {
    match_rules_for_document(
        node, stylesheet, ancestors, ancestor_nodes, child_index, sibling_count,
        type_child_index, type_sibling_count, vw, vh, focused_box, keyboard_focus,
        hover_chain, focus_within_chain, active_chain, target_id, document_url,
        prev_siblings, siblings, next_siblings, next_sibling_nodes, candidates_buf,
        media_matches, &INACTIVE_SELECTOR_STATE,
    )
}

pub(crate) fn match_rules_for_document(
    node: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    ancestor_nodes: &[&crate::types::WebCore],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    candidates_buf: &mut Vec<usize>,
    media_matches: Option<&[bool]>,
    view_transition_state: &ViewTransitionSelectorState,
) -> MatchSets {
    match_rules_with_diagnostics_in_view::<false>(
        node, stylesheet, ancestors, None, ancestor_nodes, child_index, sibling_count,
        type_child_index, type_sibling_count, vw, vh, focused_box, keyboard_focus,
        hover_chain, focus_within_chain, active_chain, target_id, document_url,
        prev_siblings, siblings, next_siblings, next_sibling_nodes, candidates_buf,
        media_matches, None, None, None, crate::css::matching::SelectorTreeView::Raw,
        view_transition_state,
    )
}

pub(crate) fn match_rules_with_diagnostics<const DIAGNOSTICS: bool>(
    node: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    ancestor_nodes: &[&crate::types::WebCore],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    candidates_buf: &mut Vec<usize>,
    media_matches: Option<&[bool]>,
    diagnostics: Option<&mut RuleMatchDiagnostics>,
    rule_filter: Option<&(dyn Fn(usize, u32) -> bool + Sync)>,
) -> MatchSets {
    match_rules_with_diagnostics_in_view::<DIAGNOSTICS>(
        node, stylesheet, ancestors, None, ancestor_nodes, child_index, sibling_count, type_child_index, type_sibling_count, vw, vh, focused_box, keyboard_focus, hover_chain, focus_within_chain, active_chain, target_id, document_url, prev_siblings, siblings, next_siblings, next_sibling_nodes, candidates_buf, media_matches, None, diagnostics, rule_filter, crate::css::matching::SelectorTreeView::Raw, &INACTIVE_SELECTOR_STATE)
}

#[cfg(test)]
thread_local! {
    /// Matches without rule gates, for gate timing and parity checks.
    pub(crate) static RULE_GATES_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What one pass knows about a rule before reading it: whether the rule is in
/// this cascade at all, and the keys every one of its selectors requires.
pub(crate) struct RuleGate {
    admitted: bool,
    ancestors: crate::css::matching::AncestorBloom,
    subject_attributes: u64,
    subject_states: u8,
    /// Class atoms every selector's subject requires.
    subject_classes: Box<[crate::css::atoms::Atom]>,
}

impl RuleGate {
    /// `tree`: the attribute values of the whole tree being matched, when known.
    pub(crate) fn new(rule: &CssRule, media_matches: bool,
        tree: Option<&crate::css::matching::TreeAttributeValues<'_>>) -> Self {
        let admitted = media_matches && !rule.is_slotted && rule.container_condition.is_empty()
            && tree.is_none_or(|tree| rule.selectors.iter().any(|selector| tree.admit(&selector.parts)));
        let mut selectors = rule.selectors.iter();
        let Some(first) = selectors.next() else {
            return Self { admitted, ancestors: Default::default(), subject_attributes: 0, subject_states: 0,
                subject_classes: Box::default() };
        };
        use crate::css::matching::{subject_attribute_mask, subject_class_atoms, subject_state_mask};
        let (ancestors, subject_attributes, subject_states, subject_classes) = selectors.fold(
            (first.required_ancestors.clone(), subject_attribute_mask(&first.parts), subject_state_mask(&first.parts),
                subject_class_atoms(&first.parts)),
            |(ancestors, attributes, states, mut classes), sel| {
                let other = subject_class_atoms(&sel.parts);
                classes.retain(|atom| other.contains(atom));
                (ancestors.intersection(&sel.required_ancestors), attributes & subject_attribute_mask(&sel.parts),
                    states & subject_state_mask(&sel.parts), classes)
            });
        Self { admitted, ancestors, subject_attributes, subject_states, subject_classes: subject_classes.into() }
    }

    /// False only when no selector of the rule can match this element.
    /// `element_classes` is `None` when the element's class atoms are not what
    /// `.class` matching reads; the class requirement then admits.
    pub(crate) fn admits(&self, ancestors: &crate::css::matching::AncestorBloom, element_attributes: u64,
        element_states: u8, element_classes: Option<&[crate::css::atoms::Atom]>) -> bool {
        self.admitted && self.subject_attributes & !element_attributes == 0
            && self.subject_states & !element_states == 0
            && element_classes.is_none_or(|classes| self.subject_classes.iter().all(|atom| classes.contains(atom)))
            && ancestors.contains_filter(&self.ancestors)
    }

    #[cfg(test)]
    pub(crate) fn admitted(&self) -> bool { self.admitted }
}

pub(crate) fn match_rules_with_diagnostics_in_view<const DIAGNOSTICS: bool>(
    node: &crate::types::WebCore,
    stylesheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    // The keys of `ancestors`, when the caller maintains them incrementally.
    ancestor_bloom: Option<&super::matching::AncestorBloom>,
    ancestor_nodes: &[&crate::types::WebCore],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    target_id: u32,
    document_url: &str,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    candidates_buf: &mut Vec<usize>,
    media_matches: Option<&[bool]>,
    rule_gates: Option<&[RuleGate]>,
    mut diagnostics: Option<&mut RuleMatchDiagnostics>,
    rule_filter: Option<&(dyn Fn(usize, u32) -> bool + Sync)>,
    tree_view: crate::css::matching::SelectorTreeView,
    view_transition_state: &ViewTransitionSelectorState,
) -> MatchSets {
    // ⛔ `html_box` is the element itself, always. `:has()`, `:empty`, `:focus`,
    // `:focus-within`, `:modal`, `:popover-open`, `:checked`, `:indeterminate`
    // and `:placeholder-shown` all read the BOX; without one they answer false
    // or fall back to the content attribute, which is a different page.
    let match_ctx = MatchContext {
        focused_box,
        keyboard_focus,
        type_child_index,
        type_sibling_count,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes,
        hover_chain,
        focus_within_chain,
        active_chain,
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id,
        document_url,
        prev_siblings,
        siblings,
        next_siblings,
        next_sibling_nodes,
    };

    let mut sets = MatchSets::default();
    // selectors-4 §9.1: only a link has a visited variant to match for.
    let link_subject = crate::css::matching::is_link(&node.tag, &node.attributes);
    // An element inside a link gets a visited variant too, for rules that
    // name the link's state through a combinator (`a:visited > span`).
    let inside_link = std::cell::OnceCell::new();

    // The selector index narrows the candidates instead of scanning every rule.
    let id = node.attributes.get("id").map(|s| s.as_str());
    let class_attr = node
        .attributes
        .get("class")
        .map(|s| s.as_str())
        .unwrap_or("");
    stylesheet.candidate_rules_with_attributes(&node.tag, id, class_attr.split_ascii_whitespace(),
        node.attributes.keys(), candidates_buf);
    #[cfg(test)]
    let mut funnel = [1, candidates_buf.len() as u64, 0, 0, 0, 0, 0];

    let ancestor_bloom = ancestor_bloom.cloned().unwrap_or_else(|| super::matching::AncestorBloom::from_ancestors(ancestors));
    // Gates reject most candidates from one compact row; diagnostics keep
    // timing every admitted rule instead.
    let rule_gates = rule_gates.filter(|_| !DIAGNOSTICS);
    #[cfg(test)]
    let rule_gates = rule_gates.filter(|_| !RULE_GATES_REFERENCE.get());
    let (element_attributes, element_states, element_classes) = if rule_gates.is_some() {
        (super::matching::element_attribute_mask(&node.attributes, &node.namespaces),
            super::matching::element_state_mask(node, focused_box), super::matching::element_class_atoms(node))
    } else {
        (u64::MAX, u8::MAX, None)
    };
    for &rule_idx in candidates_buf.iter() {
        if rule_gates.is_some_and(|gates| !gates[rule_idx].admits(&ancestor_bloom, element_attributes, element_states, element_classes)) {
            #[cfg(test)]
            { funnel[2] += 1; }
            continue;
        }
        // Delta probes exclude only pairs known unchanged in both state passes.
        if rule_filter.is_some_and(|allows| !allows(rule_idx, node.node_id)) {
            continue;
        }
        let rule = &stylesheet.rules[rule_idx];
        // Assigned nodes are styled by the shadow slot cascade, never by
        // treating ::slotted()'s argument as an ordinary document selector.
        if rule.is_slotted {
            continue;
        }
        // Rules whose @media condition does not match the viewport are not in
        // the cascade at all.
        if !media_matches.map_or_else(
            || stylesheet.media_matches(&rule.media_condition, vw, vh),
            |matches| matches[rule_idx],
        ) {
            #[cfg(test)]
            { funnel[3] += 1; }
            continue;
        }
        // Container rules need layout context — a post-layout pass applies them.
        if !rule.container_condition.is_empty() {
            #[cfg(test)]
            { funnel[3] += 1; }
            continue;
        }
        // The guard includes scope rejection and every selector-loop exit.
        // DIAGNOSTICS=false removes clocks and accounting from the normal path.
        let _rule_timer = if DIAGNOSTICS {
            diagnostics.as_deref_mut().and_then(|stats| stats.timer(rule_idx))
        } else {
            None
        };
        let Some(scope_proximity) = rule_matches_scope(
            rule,
            node,
            ancestors,
            child_index,
            sibling_count,
            &match_ctx,
            view_transition_state,
        ) else {
            continue;
        };
        // css-cascade-6 §2.5: inside `@scope`, `:scope` (and a top-level `&`)
        // is the scoping root this element was found under.
        let match_ctx = match scope_proximity {
            Some(distance) if rule_mentions_scope(rule) => MatchContext {
                scope_root_id: scope_node_id(node, ancestors, ancestors.len() - distance as usize),
                ..match_ctx
            },
            _ => match_ctx,
        };
        // selectors-4 §9.1: a link's visited variant cascades the rules that
        // match it as visited (`:link` false, `:visited` true); its normal
        // style, matched below, sees it unvisited. So does an element inside
        // a link (`a:visited > span`): its normal style sees every link
        // unvisited, and paint reads its variant only while the link is in
        // history.
        if rule.selectors.iter().any(|sel| (sel.has_link || sel.has_visited) && !sel.has_hover && !sel.has_active)
            && (link_subject || *inside_link.get_or_init(|| ancestors.iter()
                .any(|ancestor| crate::css::matching::is_link(&ancestor.tag, &ancestor.attributes))))
            && crate::css::matching::with_subject_visited(|| rule.selectors.iter().any(|sel|
                ancestor_bloom.contains_filter(&sel.required_ancestors)
                    && crate::css::matching::matches_selector_with_view_transition(&sel.parts, &node.tag,
                        &node.attributes, child_index, sibling_count, ancestors, &match_ctx, tree_view, view_transition_state)))
        {
            match rule.pseudo_element {
                PseudoElement::None => sets.visited_matched.push((rule.specificity, rule_idx, scope_proximity)),
                PseudoElement::Selection | PseudoElement::Highlight(_) =>
                    sets.visited_selection_matched.push((rule.specificity, rule_idx, scope_proximity)),
                _ => {}
            }
        }
        #[cfg(test)]
        let tried = (funnel[5], sets.total_len());
        for sel in &rule.selectors {
            if !ancestor_bloom.contains_filter(&sel.required_ancestors) {
                #[cfg(test)]
                { funnel[4] += 1; }
                continue;
            }
            #[cfg(test)]
            { funnel[5] += 1; }
            // Per-selector state flags are precomputed; nothing is scanned here.
            let has_hover = sel.has_hover;
            let has_active = sel.has_active;
            let has_visited = sel.has_visited;

            // selectors-4 §9.1 with css-pseudo-4 §3.3: `a:visited::selection`
            // (also `::target-text`, `::highlight()`) rules reach a link's
            // visited variant through the visited-mode match above; here the
            // link is unvisited, like any other subject.
            if (has_hover || has_active || has_visited)
                && rule.pseudo_element == PseudoElement::None
            {
                if crate::css::matching::matches_selector_with_view_transition(&sel.base_parts, &node.tag, &node.attributes, child_index, sibling_count, ancestors, &match_ctx, tree_view, view_transition_state) {
                    if has_hover && !sel.has_negated_hover {
                        sets.hover_matched
                            .push((rule.specificity, rule_idx, scope_proximity));
                    }
                    if has_active {
                        sets.active_matched
                            .push((rule.specificity, rule_idx, scope_proximity));
                    }
                    // `:visited` with `:hover`/`:active` keeps its old filing;
                    // plain `:visited`/`:link` rules use the visited-mode match.
                    let visited_link = has_visited && (has_hover || has_active) && link_subject;
                    if visited_link {
                        sets.visited_matched
                            .push((rule.specificity, rule_idx, scope_proximity));
                    }
                    // Test the full selector even without a hover chain:
                    // :not(:hover) matches the initial unhovered state, and
                    // :not(:visited) matches a non-link. `:visited` is false
                    // for every link here (matching.rs, so visited styling
                    // stays in the variant above), and another branch of a
                    // `:is()` list may match the link normally (WPT
                    // `is-where-visited`: `:is(.a + :visited, .e:link)`).
                    if crate::css::matching::matches_selector_with_view_transition(&sel.parts, &node.tag, &node.attributes, child_index, sibling_count, ancestors, &match_ctx, tree_view, view_transition_state)
                    {
                        sets.matched
                            .push((rule.specificity, rule_idx, scope_proximity));
                        break;
                    }
                }
                continue;
            }
            if crate::css::matching::matches_selector_with_view_transition(&sel.parts, &node.tag, &node.attributes, child_index, sibling_count, ancestors, &match_ctx, tree_view, view_transition_state) {
                match rule.pseudo_element {
                    PseudoElement::Before => {
                        sets.before_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::After => {
                        sets.after_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::Selection | PseudoElement::Highlight(_) => {
                        sets.selection_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::Placeholder => {
                        sets.placeholder_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::Marker => {
                        sets.marker_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::Backdrop => {
                        sets.backdrop_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::FileSelectorButton => sets.file_selector_button_matched.push((
                        rule.specificity,
                        rule_idx,
                        scope_proximity,
                    )),
                    PseudoElement::DetailsContent => sets.details_content_matched.push((
                        rule.specificity,
                        rule_idx,
                        scope_proximity,
                    )),
                    PseudoElement::SpellingError => sets.spelling_error_matched.push((
                        rule.specificity,
                        rule_idx,
                        scope_proximity,
                    )),
                    PseudoElement::GrammarError => sets.grammar_error_matched.push((
                        rule.specificity,
                        rule_idx,
                        scope_proximity,
                    )),
                    PseudoElement::FirstLine => {
                        sets.first_line_matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::FirstLetter => sets.first_letter_matched.push((
                        rule.specificity,
                        rule_idx,
                        scope_proximity,
                    )),
                    PseudoElement::None => {
                        sets.matched
                            .push((rule.specificity, rule_idx, scope_proximity))
                    }
                    PseudoElement::Ignored | PseudoElement::ViewTransition(_) => {}
                }
                break;
            }
        }
        #[cfg(test)]
        if funnel[5] > tried.0 && match_funnel::RULES_ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
            let matched = sets.total_len() > tried.1;
            let subject = matched || super::cascade_parallel::subject_may_match(rule, node);
            match_funnel::record(rule_idx, matched, subject);
        }
    }
    #[cfg(test)]
    {
        funnel[6] = (sets.matched.len() + sets.before_matched.len() + sets.after_matched.len()
            + sets.hover_matched.len() + sets.active_matched.len()) as u64;
        match_funnel::publish(funnel);
    }
    if sets.selection_matched.iter().any(|&(_, index, _)| stylesheet.rules[index].selectors.iter()
        .any(|sel| sel.has_link || sel.has_visited))
    {
        sets.in_link = link_subject || *inside_link.get_or_init(|| ancestors.iter()
            .any(|ancestor| crate::css::matching::is_link(&ancestor.tag, &ancestor.attributes)));
    }
    sets
}

/// Where per-element candidate rules go, summed over a cascade.
#[cfg(test)]
pub(crate) mod state_variants {
    /// Re-applies every matched rule to hover and visited variants, for
    /// parity with the pass that starts at the first state rule.
    pub(crate) static FULL_PASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// Normal-pass rules re-applied to variants, and how many of them are
    /// state rules.
    pub(crate) static APPLIED: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
    pub(crate) fn take_applied() -> [usize; 2] {
        std::array::from_fn(|index| APPLIED[index].swap(0, std::sync::atomic::Ordering::Relaxed))
    }
    /// Why variant passes re-applied every normal rule after the first state
    /// rule, by reason.
    pub(crate) static WIDE: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
    pub(crate) fn note_wide(reason: &str) {
        let mut wide = WIDE.lock().unwrap();
        match wide.iter_mut().find(|(name, _)| name == reason) {
            Some((_, count)) => *count += 1,
            None => wide.push((reason.to_string(), 1)),
        }
    }
    pub(crate) fn take_wide() -> Vec<(String, usize)> {
        let mut wide = std::mem::take(&mut *WIDE.lock().unwrap());
        wide.sort_by(|a, b| b.1.cmp(&a.1));
        wide
    }
}

#[cfg(test)]
pub(crate) mod match_funnel {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    pub(crate) const NAMES: [&str; 7] = ["elements", "candidates", "gated out",
        "outside media/container", "ancestor bloom rejected", "selectors tried", "matched"];
    static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
    pub(crate) static ENABLED: AtomicBool = AtomicBool::new(false);
    /// Drops every element's `::selection` rules after matching, so a fixture
    /// can price the selection style builds on their own.
    pub(crate) static WITHOUT_SELECTION: AtomicBool = AtomicBool::new(false);

    pub(super) fn publish(funnel: [u64; 7]) {
        if !ENABLED.load(Relaxed) { return; }
        for (count, value) in COUNTS.iter().zip(funnel) { count.fetch_add(value, Relaxed); }
    }

    pub(crate) fn take() -> [u64; 7] {
        std::array::from_fn(|index| COUNTS[index].swap(0, Relaxed))
    }

    /// Per rule: selector attempts, attempts that matched, and failed
    /// attempts whose subject compound's class, id and attribute selectors
    /// held (so an ancestor, sibling or pseudo-class part failed).
    pub(crate) static RULES_ENABLED: AtomicBool = AtomicBool::new(false);
    static RULES: std::sync::Mutex<Vec<[u64; 3]>> = std::sync::Mutex::new(Vec::new());

    pub(super) fn record(rule: usize, matched: bool, subject_held: bool) {
        let mut rules = RULES.lock().unwrap();
        if rules.len() <= rule { rules.resize(rule + 1, [0; 3]); }
        rules[rule][0] += 1;
        rules[rule][1] += u64::from(matched);
        rules[rule][2] += u64::from(!matched && subject_held);
    }

    pub(crate) fn take_rules() -> Vec<[u64; 3]> { std::mem::take(&mut *RULES.lock().unwrap()) }
}

fn element_matches_scope_selector(
    sel: &CssSelector,
    idx: usize,
    node: &WebCore,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    match_ctx: &MatchContext<'_>,
    view_transition_state: &ViewTransitionSelectorState,
) -> bool {
    if idx == ancestors.len() {
        let ctx = MatchContext { namespaces: Some(&node.namespaces), ..*match_ctx };
        super::matching::matches_selector_with_view_transition(
            &sel.parts, &node.tag, &node.attributes, child_index, sibling_count, ancestors,
            &ctx, super::matching::SelectorTreeView::Raw, view_transition_state,
        )
    } else {
        selector_matches_ancestor(sel, &ancestors[idx], &ancestors[..idx], match_ctx,
            view_transition_state)
    }
}

fn limit_matches_between(
    limit_sel: &CssSelector,
    from_idx: usize,
    to_node: bool,
    node: &WebCore,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    match_ctx: &MatchContext<'_>,
    view_transition_state: &ViewTransitionSelectorState,
) -> bool {
    (from_idx + 1..ancestors.len() + usize::from(to_node)).any(|idx| {
        element_matches_scope_selector(limit_sel, idx, node, ancestors, child_index,
            sibling_count, match_ctx, view_transition_state)
    })
}

/// Whether a scoped rule's selectors name the scoping root (`:scope`, or a
/// top-level `&`, which parses to `:scope`), at any depth.
fn rule_mentions_scope(rule: &CssRule) -> bool {
    fn mentions(parts: &[SelectorPart]) -> bool {
        parts.iter().any(|part| match part {
            SelectorPart::PseudoClass(name) => name == "scope",
            SelectorPart::Not(inner) => mentions(&inner.parts),
            SelectorPart::Is(list) | SelectorPart::Where(list) | SelectorPart::Has(list)
                | SelectorPart::NthFiltered { selectors: list, .. } => list.iter().any(|sel| mentions(&sel.parts)),
            _ => false,
        })
    }
    rule.selectors.iter().any(|selector| mentions(&selector.parts))
}

/// The node id at `idx` of a scope walk: an ancestor, or the element itself
/// at `ancestors.len()`.
fn scope_node_id(node: &WebCore, ancestors: &[AncestorInfo], idx: usize) -> u32 {
    ancestors.get(idx).map_or(node.node_id, |ancestor| ancestor.node_id)
}

/// `ctx` for matching `rule`'s selectors against `node` (with `ancestors`)
/// inside its `@scope` (css-cascade-6 §2.5): `:scope` names the scoping
/// root `node` was found under. `None` when no scoping root applies; `ctx`
/// unchanged for an unscoped rule. For applicators outside the element
/// cascade (the `::part()` host side, `shadow_parts::enter_shadow`).
pub(crate) fn scoped_match_ctx<'a>(rule: &CssRule, node: &WebCore, ancestors: &[AncestorInfo],
    ctx: MatchContext<'a>, view_transition_state: &ViewTransitionSelectorState) -> Option<MatchContext<'a>>
{
    match rule_matches_scope(rule, node, ancestors, 0, 1, &ctx, view_transition_state)? {
        Some(distance) if rule_mentions_scope(rule) => Some(MatchContext {
            scope_root_id: scope_node_id(node, ancestors, ancestors.len() - distance as usize), ..ctx }),
        _ => Some(ctx),
    }
}

fn rule_matches_scope(
    rule: &CssRule,
    node: &WebCore,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    match_ctx: &MatchContext<'_>,
    view_transition_state: &ViewTransitionSelectorState,
) -> Option<Option<u32>> {
    use crate::css::rule::ScopeFrame;

    let scopes: Vec<ScopeFrame> = if !rule.scopes.is_empty() {
        rule.scopes.clone()
    } else if rule.scope_selector.is_some() {
        vec![ScopeFrame {
            root: rule.scope_selector.clone(),
            limit: rule.scope_limit_selector.clone(),
            implicit_root: None,
        }]
    } else {
        return Some(None);
    };

    let n = scopes.len();
    let innermost = &scopes[n - 1];

    // css-cascade-6 §2.5: a scoped selector without `:scope` or `&` is
    // implicitly prefixed with `:where(:scope)` and a descendant combinator,
    // so the scoping root itself only matches through `:scope` (WPT
    // css-cascade `scope-evaluation` "Scope can not match its own root
    // without :scope", `scope-shadow-sharing`).
    let root_may_be_subject = rule_mentions_scope(rule);
    for idx in (0..=ancestors.len()).rev() {
        if idx == ancestors.len() && !root_may_be_subject {
            continue;
        }
        let root_matches = match &innermost.root {
            Some(sel) => element_matches_scope_selector(
                sel,
                idx,
                node,
                ancestors,
                child_index,
                sibling_count,
                match_ctx,
                view_transition_state,
            ),
            // A prelude-less `@scope`: its owner's parent element (or shadow
            // host), when the sheet's owner is known.
            None => innermost.implicit_root.is_none_or(|id| scope_node_id(node, ancestors, idx) == id),
        };
        if !root_matches {
            continue;
        }

        if let Some(limit_sel) = &innermost.limit {
            if limit_matches_between(
                limit_sel,
                idx,
                true,
                node,
                ancestors,
                child_index,
                sibling_count,
                match_ctx,
                view_transition_state,
            ) {
                continue;
            }
        }

        let mut curr_idx = idx;
        let mut outer_ok = true;
        for k in (0..n - 1).rev() {
            let outer_frame = &scopes[k];
            let mut found_outer = None;
            for parent_idx in (0..=curr_idx).rev() {
                let m = match &outer_frame.root {
                    Some(sel) => element_matches_scope_selector(
                        sel,
                        parent_idx,
                        node,
                        ancestors,
                        child_index,
                        sibling_count,
                        match_ctx,
                        view_transition_state,
                    ),
                    None => outer_frame.implicit_root
                        .is_none_or(|id| scope_node_id(node, ancestors, parent_idx) == id),
                };
                if m {
                    if let Some(limit_sel) = &outer_frame.limit {
                        if limit_matches_between(
                            limit_sel,
                            parent_idx,
                            true,
                            node,
                            ancestors,
                            child_index,
                            sibling_count,
                            match_ctx,
                            view_transition_state,
                        ) {
                            continue;
                        }
                    }
                    found_outer = Some(parent_idx);
                    break;
                }
            }
            if let Some(p_idx) = found_outer {
                curr_idx = p_idx;
            } else {
                outer_ok = false;
                break;
            }
        }

        if outer_ok {
            let distance = (ancestors.len() - idx) as u32;
            return Some(Some(distance));
        }
    }

    None
}

fn selector_matches_ancestor(
    selector: &CssSelector,
    ancestor: &AncestorInfo,
    ancestors_above: &[AncestorInfo],
    match_ctx: &MatchContext<'_>,
    view_transition_state: &ViewTransitionSelectorState,
) -> bool {
    let ancestor_ctx = MatchContext {
        focused_box: match_ctx.focused_box,
        keyboard_focus: match_ctx.keyboard_focus,
        type_child_index: ancestor.type_child_index,
        type_sibling_count: ancestor.type_sibling_count,
        html_box: None,
        namespaces: Some(&ancestor.namespaces),
        ancestor_nodes: &[],
        hover_chain: match_ctx.hover_chain,
        focus_within_chain: match_ctx.focus_within_chain,
        active_chain: match_ctx.active_chain,
        element_id: ancestor.node_id,
        scope_root_id: match_ctx.scope_root_id,
        anonymous_scope_anchor: match_ctx.anonymous_scope_anchor,
        target_id: match_ctx.target_id,
        document_url: match_ctx.document_url,
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    super::matching::matches_selector_with_view_transition(
        &selector.parts,
        &ancestor.tag,
        &ancestor.attributes,
        ancestor.child_index,
        ancestor.sibling_count,
        ancestors_above,
        &ancestor_ctx,
        super::matching::SelectorTreeView::Raw,
        view_transition_state,
    )
}

fn layout_affecting_style_changed(old: &ComputedStyle, new: &ComputedStyle) -> bool {
    old.box_.display != new.box_.display
        || old.text.writing_mode != new.text.writing_mode
        || old.box_parent_writing_mode != new.box_parent_writing_mode
        || old.box_.position != new.box_.position
        || old.box_.float != new.box_.float
        || old.box_.clear != new.box_.clear
        || old.overflow_clip_margin != new.overflow_clip_margin
        || old.rare().overflow_clip_margin_sides != new.rare().overflow_clip_margin_sides
        || old.box_.box_sizing != new.box_.box_sizing
        || old.rare().box_decoration_break != new.rare().box_decoration_break
        || old.rare().text_box_trim != new.rare().text_box_trim
        || old.rare().text_box_edge != new.rare().text_box_edge
        || old.rare().text_fit != new.rare().text_fit
        || old.box_.width != new.box_.width
        || old.box_.height != new.box_.height
        || old.box_.min_width != new.box_.min_width
        || old.box_.max_width != new.box_.max_width
        || old.box_.min_height != new.box_.min_height
        || old.box_.max_height != new.box_.max_height
        || old.spacing.margin_top != new.spacing.margin_top
        || old.spacing.margin_right != new.spacing.margin_right
        || old.spacing.margin_bottom != new.spacing.margin_bottom
        || old.spacing.margin_left != new.spacing.margin_left
        || old.spacing.padding_top != new.spacing.padding_top
        || old.spacing.padding_right != new.spacing.padding_right
        || old.spacing.padding_bottom != new.spacing.padding_bottom
        || old.spacing.padding_left != new.spacing.padding_left
        || old.border.border_top_width != new.border.border_top_width
        || old.border.border_right_width != new.border.border_right_width
        || old.border.border_bottom_width != new.border.border_bottom_width
        || old.border.border_left_width != new.border.border_left_width
        || old.border.border_top_style != new.border.border_top_style
        || old.border.border_right_style != new.border.border_right_style
        || old.border.border_bottom_style != new.border.border_bottom_style
        || old.border.border_left_style != new.border.border_left_style
        || old.box_.top != new.box_.top
        || old.box_.right != new.box_.right
        || old.box_.bottom != new.box_.bottom
        || old.box_.left != new.box_.left
        || old.font.font_family != new.font.font_family
        || old.font.font_size != new.font.font_size
        || old.font.font_weight != new.font.font_weight
        || old.font.font_style != new.font.font_style
        || old.rare().font_feature_settings != new.rare().font_feature_settings
        || old.font.font_variant_ligatures != new.font.font_variant_ligatures
        || old.font.font_kerning != new.font.font_kerning
        || old.rare().font_size_adjust != new.rare().font_size_adjust
        || old.font.font_variant_numeric != new.font.font_variant_numeric
        || old.font.font_variant_east_asian != new.font.font_variant_east_asian
        || old.font.font_variant_caps != new.font.font_variant_caps
        || old.font.font_variant_position != new.font.font_variant_position
        || old.font.line_height != new.font.line_height
        || old.font.letter_spacing != new.font.letter_spacing
        || old.font.word_spacing != new.font.word_spacing
        || old.text.text_align != new.text.text_align
        || old.box_.vertical_align != new.box_.vertical_align
        || old.text.text_indent != new.text.text_indent
        || old.text.white_space != new.text.white_space
        || old.text.text_wrap_style != new.text.text_wrap_style
        || old.text.text_transform != new.text.text_transform
        || old.text.word_break != new.text.word_break
        || old.text.overflow_wrap != new.text.overflow_wrap
        || old.text.direction != new.text.direction
        || old.layout.flex_direction != new.layout.flex_direction
        || old.layout.flex_wrap != new.layout.flex_wrap
        || old.layout.flex_line_count != new.layout.flex_line_count
        || old.layout.justify_content != new.layout.justify_content
        || old.layout.align_items != new.layout.align_items
        || old.layout.align_self != new.layout.align_self
        || old.layout.align_content != new.layout.align_content
        || old.layout.align_safety != new.layout.align_safety
        || old.layout.flex_grow != new.layout.flex_grow
        || old.layout.flex_shrink != new.layout.flex_shrink
        || old.layout.flex_basis != new.layout.flex_basis
        || old.layout.order != new.layout.order
        || old.layout.gap != new.layout.gap
        || old.layout.row_gap != new.layout.row_gap
        || old.layout.column_gap != new.layout.column_gap
        || old.layout.row_rule_width != new.layout.row_rule_width
        || matches!(new.box_.display, Display::Grid | Display::InlineGrid | Display::Flex | Display::InlineFlex)
            && (old.layout.column_rule_width != new.layout.column_rule_width
                || old.layout.column_rule_style != new.layout.column_rule_style
                || old.layout.row_rule_style != new.layout.row_rule_style)
        || old.layout.grid_column_start != new.layout.grid_column_start
        || old.layout.grid_column_end != new.layout.grid_column_end
        || old.layout.grid_row_start != new.layout.grid_row_start
        || old.layout.grid_row_end != new.layout.grid_row_end
        || old.layout.justify_items != new.layout.justify_items
        || old.layout.justify_self != new.layout.justify_self
        || old.text.visibility != new.text.visibility
        || old.text.visibility_collapse != new.text.visibility_collapse
        || old.clamp_lines() != new.clamp_lines()
        || old.clamps_by_height() != new.clamps_by_height()
}

#[cfg(test)]
#[test]
fn restored_font_features_are_layout_affecting_but_metadata_identity_is_not() {
    let original = ComputedStyle::default();
    let mut changed = original.clone();
    super::apply_property(&mut changed, "font-feature-settings", "\"liga\" off");
    assert!(layout_affecting_style_changed(&original, &changed));
    let mut equivalent = changed.clone();
    equivalent.rare_mut().compiled_font_feature_settings = None;
    assert!(!layout_affecting_style_changed(&changed, &equivalent));
    for (property, value) in [
        ("font-variant-ligatures", "none"),
        ("font-kerning", "none"),
        ("font-variant-numeric", "tabular-nums"),
        ("font-variant-east-asian", "ruby"),
        ("font-variant-caps", "titling-caps"),
        ("font-variant-position", "super"),
    ] {
        let mut changed = original.clone();
        super::apply_property(&mut changed, property, value);
        changed.prepare_shaping_font_features();
        assert!(layout_affecting_style_changed(&original, &changed), "{property}");
        let mut equivalent = changed.clone();
        equivalent.rare_mut().compiled_variant_features = None;
        assert!(!layout_affecting_style_changed(&changed, &equivalent), "{property} metadata");
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static SUBTREE_INVALIDATION_NODE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static COUNT_SUBTREE_INVALIDATION_NODES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

pub(super) fn mark_layout_node_dirty(node: &mut WebCore) {
    mark_layout_node_dirty_with_lines(node, false);
}

#[inline]
fn mark_layout_node_dirty_with_lines(node: &mut WebCore, preserve_lines: bool) {
    #[cfg(test)]
    if COUNT_SUBTREE_INVALIDATION_NODES.get() {
        SUBTREE_INVALIDATION_NODE_VISITS.with(|count| count.set(count.get() + 1));
    }
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
    if !preserve_lines { node.layout.line_cache.clear(); }
    node.layout.cached_intrinsic_w.set(f32::NAN);
    node.has_dirty_layout_descendant = true;
}

pub(crate) fn mark_layout_subtree_dirty(node: &mut crate::types::WebCore) {
    mark_layout_subtree_dirty_with_lines(node, false);
}

// A resize changes constraints, not text. Keep the last published line geometry
// paintable while private replacement geometry is pending; dirty flags still
// force every affected layout to recompute before it can be committed.
pub(crate) fn mark_resize_layout_subtree_dirty(node: &mut WebCore) {
    mark_layout_subtree_dirty_with_lines(node, true);
}

// Boxes whose constraints change are relaid out by their parents' layout;
// only boxes that read the viewport directly are marked here: the root chain,
// boxes whose lengths resolved against it, fixed boxes, and absolute boxes
// whose containing block is the initial one.
pub(crate) fn mark_resize_layout_subjects(node: &mut WebCore) {
    fn mark(node: &mut WebCore, root_chain: bool, positioned_ancestor: bool) -> bool {
        let subject = mark_resize_subject(node, root_chain, positioned_ancestor);
        let positioned = positions_descendants(node, positioned_ancestor);
        let mut below = false;
        for child in &mut node.children { below |= mark(child, false, positioned); }
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children { below |= mark(child, false, positioned); }
        }
        if below { node.has_dirty_layout_descendant = true; }
        subject || below
    }
    mark(node, true, false);
}

/// Marks `node` when a resize changes its layout through the viewport
/// rather than through its constraints; returns whether it did.
pub(crate) fn mark_resize_subject(node: &mut WebCore, root_chain: bool, positioned_ancestor: bool) -> bool {
    let position = node.style.box_.position;
    let subject = root_chain || node.layout.viewport_read
        || matches!(node.tag.as_str(), "html" | "body")
        || position == crate::types::Position::Fixed
        || (position == crate::types::Position::Absolute && !positioned_ancestor);
    if subject { mark_layout_node_dirty_with_lines(node, true); }
    subject
}

/// Whether absolutely positioned descendants of `node` have a containing
/// block other than the initial one.
pub(crate) fn positions_descendants(node: &WebCore, positioned_ancestor: bool) -> bool {
    positioned_ancestor || node.style.box_.position != crate::types::Position::Static
        || crate::layout::establishes_positioned_containing_block(node)
}

fn mark_layout_subtree_dirty_with_lines(node: &mut WebCore, preserve_lines: bool) {
    mark_layout_node_dirty_with_lines(node, preserve_lines);
    for child in &mut node.children {
        mark_layout_subtree_dirty_with_lines(child, preserve_lines);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            mark_layout_subtree_dirty_with_lines(child, preserve_lines);
        }
    }
}

fn tree_has_duplicate_node_ids(root: &crate::types::WebCore) -> bool {
    fn walk(node: &crate::types::WebCore, seen: &mut HashSet<u32>) -> bool {
        if node.node_id != 0 && !seen.insert(node.node_id) {
            return true;
        }
        for child in &node.children {
            if walk(child, seen) {
                return true;
            }
        }
        if let Some(shadow) = node.shadow_root.as_ref() {
            for child in &shadow.children {
                if walk(child, seen) {
                    return true;
                }
            }
        }
        false
    }

    let mut seen = HashSet::new();
    walk(root, &mut seen)
}

/// css-lists-3 §4 lets UAs limit counter values. An increment that would leave
/// the 32-bit range is dropped, keeping the previous value (WPT
/// counter-reset-increment-overflow-underflow; Chrome 156 renders the same),
/// where the spec text says to clamp.
fn checked_counter_add(value: i32, delta: i32) -> i32 {
    value.checked_add(delta).unwrap_or(value)
}

#[derive(Default)]
struct AutomaticCounterInitial {
    total: i64,
    last_increment_negated: i64,
    stopped: bool,
}

#[derive(Clone, Copy, Default)]
struct CounterScope {
    reversed: bool,
    automatic: Option<usize>,
}

#[derive(Default)]
pub(crate) struct CounterState {
    values: HashMap<String, Vec<i32>>,
    styles: CounterStyleResolver,
    // Outer instances remain readable; only instances above this depth may
    // be changed by descendants of a style-containment boundary.
    boundaries: Vec<HashMap<String, usize>>,
    sibling_scopes: Vec<HashMap<String, CounterScope>>,
    // Parallel to the child levels pushed by `enter_children`: whether that
    // level belongs to a `display: contents` element.
    transparent_scopes: Vec<bool>,
    next_children_transparent: bool,
    // Conservative within this traversal: after any reversed list instance,
    // retain the canonical nearest-scope lookup even if that instance exits.
    reversed_list_item_seen: bool,
    collecting: bool,
    next_automatic: usize,
    initial_values: Vec<i32>,
    automatic: Vec<AutomaticCounterInitial>,
}

impl CounterState {
    fn enter_containment(&mut self) {
        self.boundaries.push(
            self.values
                .iter()
                .map(|(name, stack)| (name.clone(), stack.len()))
                .collect(),
        );
    }

    fn exit_containment(&mut self) {
        self.boundaries.pop().expect("balanced counter containment");
    }

    fn ensure_scope(&mut self) {
        if self.sibling_scopes.is_empty() {
            self.sibling_scopes.push(HashMap::new());
        }
    }

    fn enter_children(&mut self) {
        self.ensure_scope();
        self.sibling_scopes.push(HashMap::new());
        self.transparent_scopes.push(std::mem::take(&mut self.next_children_transparent));
    }

    fn exit_children(&mut self) {
        let names = self.sibling_scopes.pop().expect("balanced counter scope");
        if self.transparent_scopes.pop().unwrap_or(false) && let Some(parent) = self.sibling_scopes.last_mut() {
            // The children of a `display: contents` element are siblings of
            // its own siblings in the box tree (WPT
            // counter-order-display-contents; Chrome 156 agrees), so
            // their instances outlive it and replace a same-level instance.
            for (name, scope) in names {
                if parent.insert(name.clone(), scope).is_some()
                    && let Some(stack) = self.values.get_mut(&name)
                    && stack.len() >= 2
                {
                    stack.remove(stack.len() - 2);
                }
            }
            return;
        }
        for (name, _) in names {
            if let Some(stack) = self.values.get_mut(&name) {
                stack.pop();
                if stack.is_empty() {
                    self.values.remove(&name);
                }
            }
        }
    }

    fn reset(&mut self, name: &str, value: Option<i32>, reversed: bool) {
        self.reversed_list_item_seen |= reversed && name == "list-item";
        self.ensure_scope();
        let automatic = value.is_none().then(|| {
            let id = self.next_automatic;
            self.next_automatic += 1;
            if self.collecting {
                self.automatic.push(AutomaticCounterInitial::default());
            }
            id
        });
        let value = value.unwrap_or_else(|| {
            automatic
                .and_then(|id| self.initial_values.get(id).copied())
                .unwrap_or(0)
        });
        let fresh = self
            .sibling_scopes
            .last_mut()
            .unwrap()
            .insert(
                name.to_owned(),
                CounterScope {
                    reversed,
                    automatic,
                },
            )
            .is_none();
        let stack = self.values.entry(name.to_owned()).or_default();
        // Same-level resets replace a sibling's instance, not an ancestor's.
        if !fresh {
            stack.pop();
        }
        stack.push(value);
    }

    fn writable_counter(&mut self, name: &str) -> (&mut i32, bool) {
        self.ensure_scope();
        let boundary_depth = self
            .boundaries
            .last()
            .and_then(|b| b.get(name))
            .copied()
            .unwrap_or(0);
        let stack = self.values.entry(name.to_owned()).or_default();
        let created = stack.len() <= boundary_depth;
        if created {
            stack.push(0);
            self.sibling_scopes
                .last_mut()
                .unwrap()
                .insert(name.to_owned(), CounterScope::default());
        }
        (stack.last_mut().expect("counter instantiated"), created)
    }

    fn list_item_is_reversed(&self) -> bool {
        let may_reverse = self.reversed_list_item_seen;
        #[cfg(test)]
        let may_reverse = may_reverse || counter_direction_scan_tests::reference_enabled();
        if !may_reverse { return false; }
        self.sibling_scopes.iter().rev().inspect(|_| {
            #[cfg(test)]
            counter_direction_scan_tests::record_visit();
        }).find_map(|scope| scope.get("list-item"))
            .is_some_and(|scope| scope.reversed)
    }

    fn record_initial_operation(&mut self, name: &str, increment: i64, set: Option<i32>) {
        if !self.collecting {
            return;
        }
        let Some(id) = self
            .sibling_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .and_then(|scope| scope.automatic)
        else {
            return;
        };
        let initial = &mut self.automatic[id];
        if initial.stopped {
            return;
        }
        if increment != 0 {
            initial.last_increment_negated = -increment;
        }
        if let Some(value) = set {
            initial.total = initial.total.saturating_add(i64::from(value));
            initial.stopped = true;
        } else {
            initial.total = initial.total.saturating_sub(increment);
        }
    }

    fn apply_element(&mut self, style: &ComputedStyle) {
        self.apply_element_with_list_start(style, None);
    }

    /// A `::marker`'s `counter-reset` instantiates the counter on its list
    /// item, so it covers the item's later children but not the following
    /// items (w3c/csswg-drafts#5265; WPT css-lists/marker-counter, where the
    /// item's `::after` reads `12:2` and the next item `13`; Firefox 159).
    /// Called right after the item's child level opens, before any child.
    fn apply_marker(&mut self, style: &ComputedStyle) {
        if style.counter_reset.is_empty() || self.sibling_scopes.len() < 2 {
            return self.apply_element(style);
        }
        let children = self.sibling_scopes.pop().expect("item child level");
        for reset in &style.counter_reset {
            self.reset(&reset.name, reset.value, reset.reversed);
        }
        self.sibling_scopes.push(children);
        let mut rest = style.clone();
        rest.counter_reset.clear();
        self.apply_element(&rest);
    }

    fn apply_element_with_list_start(
        &mut self,
        style: &ComputedStyle,
        html_list_start: Option<i32>,
    ) {
        // css-lists-3 §4.5: an element that generates no box cannot set, reset
        // or increment a counter. `display: contents` children join this
        // element's sibling level (see `enter_children`).
        self.next_children_transparent = style.box_.display == Display::Contents;
        if self.next_children_transparent {
            return;
        }
        // Published CSS Lists 3 inheritance: parent counters take priority over
        // same-name instances from a sibling. Containment-local instances are
        // the writable scope root, so they continue through that subtree.
        // The editor's draft takes the preceding sibling's counters first
        // (Firefox 159 follows it; WPT counter-reset-reversed-siblings-003),
        // but WPT counter-001, counters-001..004 and counters-scope-001..004
        // still assert this rule, as Chrome 156 renders.
        if let Some(scope) = self.sibling_scopes.last_mut() {
            scope.retain(|name, _| {
                let Some(stack) = self.values.get_mut(name) else {
                    return false;
                };
                let contained_root = self
                    .boundaries
                    .last()
                    .and_then(|b| b.get(name))
                    .is_some_and(|depth| *depth + 1 == stack.len());
                if stack.len() > 1 && !contained_root {
                    stack.pop();
                    false
                } else {
                    true
                }
            });
        }
        for reset in &style.counter_reset {
            let value = if reset.html_list_start {
                html_list_start.or(reset.value)
            } else {
                reset.value
            };
            self.reset(&reset.name, value, reset.reversed);
        }
        for (name, delta) in &style.counter_increment {
            let (value, _) = self.writable_counter(name);
            *value = checked_counter_add(*value, *delta);
        }
        if self.collecting {
            for (index, (name, _)) in style.counter_increment.iter().enumerate() {
                if style.counter_increment[..index]
                    .iter()
                    .any(|(previous, _)| previous == name)
                {
                    continue;
                }
                let increment = style
                    .counter_increment
                    .iter()
                    .filter(|(other, _)| other == name)
                    .fold(0i64, |sum, (_, delta)| {
                        sum.saturating_add(i64::from(*delta))
                    });
                let set = style
                    .counter_set
                    .iter()
                    .rev()
                    .find(|(other, _)| other == name)
                    .map(|(_, value)| *value);
                self.record_initial_operation(name, increment, set);
            }
        }
        if style.is_list_item()
            && !style
                .counter_increment
                .iter()
                .any(|(name, _)| name == "list-item")
        {
            let reversed = self.list_item_is_reversed();
            let (value, created) = self.writable_counter("list-item");
            let increment = if reversed && !created { -1 } else { 1 };
            *value = checked_counter_add(*value, increment);
            let set = style
                .counter_set
                .iter()
                .rev()
                .find(|(name, _)| name == "list-item")
                .map(|(_, value)| *value);
            self.record_initial_operation("list-item", i64::from(increment), set);
        }
        for (name, new_value) in &style.counter_set {
            *self.writable_counter(name).0 = *new_value;
        }
        if self.collecting {
            for (index, (name, value)) in style.counter_set.iter().enumerate() {
                if style.counter_set[index + 1..]
                    .iter()
                    .any(|(other, _)| other == name)
                    || style
                        .counter_increment
                        .iter()
                        .any(|(other, _)| other == name)
                    || (name == "list-item" && style.is_list_item())
                {
                    continue;
                }
                self.record_initial_operation(name, 0, Some(*value));
            }
        }
    }
}

#[cfg(test)]
mod counter_direction_scan_tests {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        static REFERENCE: Cell<bool> = const { Cell::new(false) };
        static VISITS: Cell<usize> = const { Cell::new(0) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
    pub(super) fn record_visit() { VISITS.with(|count| count.set(count.get() + 1)); }
    struct Scope(bool, usize);
    impl Scope {
        fn enter(reference: bool) -> Self {
            Self(REFERENCE.with(|flag| flag.replace(reference)), VISITS.with(|count| count.replace(0)))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) { REFERENCE.with(|flag| flag.set(self.0)); VISITS.with(|count| count.set(self.1)); }
    }
    fn state(state: &CounterState) -> String {
        let mut values: Vec<_> = state.values.iter().collect(); values.sort_by_key(|(name, _)| *name);
        let scopes: Vec<_> = state.sibling_scopes.iter().map(|scope| {
            let mut entries: Vec<_> = scope.iter().map(|(name, value)| (name, value.reversed, value.automatic)).collect();
            entries.sort_by_key(|(name, _, _)| *name); entries
        }).collect();
        let boundaries: Vec<_> = state.boundaries.iter().map(|scope| {
            let mut entries: Vec<_> = scope.iter().collect(); entries.sort_by_key(|(name, _)| *name); entries
        }).collect();
        format!("{:?}", (values, scopes, boundaries, state.collecting, state.next_automatic,
            &state.initial_values, state.automatic.iter().map(|value|
                (value.total, value.last_increment_negated, value.stopped)).collect::<Vec<_>>(),
            state.reversed_list_item_seen))
    }
    #[test]
    fn counter_direction_scan_normal_scopes_exact_values_and_zero_ancestor_visits() {
        for depth in [0, 1, 32, 256] {
            let run = |reference| {
                let _scope = Scope::enter(reference);
                let mut counters = CounterState::default(); counters.reset("list-item", Some(0), false);
                for _ in 0..depth { counters.enter_children(); }
                let mut style = ComputedStyle::default(); style.box_.display = Display::ListItem;
                let mut snapshots = Vec::new();
                for _ in 0..64 { counters.apply_element(&style); snapshots.push(state(&counters)); }
                assert_eq!(counters.values["list-item"], vec![64]);
                (snapshots, VISITS.with(Cell::get))
            };
            let old = run(true); let actual = run(false);
            assert_eq!(actual.0, old.0); assert_eq!(old.1, 64 * (depth + 1)); assert_eq!(actual.1, 0);
        }
    }
    #[test]
    fn counter_direction_scan_reversed_containment_collecting_exit_and_reset_parity() {
        for collecting in [false, true] {
            let run = |reference| {
                let _scope = Scope::enter(reference);
                let mut counters = CounterState { collecting, ..Default::default() };
                let mut list = ComputedStyle::default(); list.box_.display = Display::ListItem;
                counters.reset("list-item", Some(0), false);
                for _ in 0..12 { counters.enter_children(); }
                let mut snapshots = Vec::new();
                for _ in 0..3 { counters.apply_element(&list); snapshots.push(state(&counters)); }
                let before_reverse = VISITS.with(|count| count.replace(0));
                counters.enter_containment(); counters.reset("list-item", None, true);
                counters.enter_children();
                let mut set = list.clone(); crate::css::apply_property(&mut set, "counter-set", "list-item 7");
                for style in [&list, &set, &list] { counters.apply_element(style); snapshots.push(state(&counters)); }
                counters.exit_children(); counters.exit_containment();
                counters.reset("list-item", Some(20), false);
                for _ in 0..3 { counters.apply_element(&list); snapshots.push(state(&counters)); }
                for _ in 0..12 { counters.exit_children(); snapshots.push(state(&counters)); }
                counters.apply_element(&list); snapshots.push(state(&counters));
                assert!(counters.reversed_list_item_seen, "scope exit must not incorrectly re-enable shortcut");
                (snapshots, before_reverse, VISITS.with(Cell::get))
            };
            let old = run(true); let actual = run(false);
            assert_eq!(actual.0, old.0); assert!(old.1 > 0); assert_eq!(actual.1, 0);
            assert!(actual.2 > 0); assert_eq!(actual.2, old.2, "all post-reversed lookups stay canonical");
        }
    }
    fn compare(a: &WebCore, b: &WebCore, geometry: bool) {
        assert_eq!((&a.tag, &a.text, &a.style), (&b.tag, &b.text, &b.style));
        if !matches!(a.tag.as_str(), "::before" | "::after" | "::marker") {
            assert_eq!(a.node_id, b.node_id, "authored identities stay exact");
        }
        if geometry {
            let numeric = |node: &WebCore| {
                let l = &node.layout;
                (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect, l.box_fragments.clone(),
                    [l.baseline, l.scroll_width, l.scroll_height, l.scroll_left, l.scroll_top].map(f32::to_bits),
                    l.line_cache.iter().map(|line| (line.text_start, line.text_length,
                        [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                            line.extra_space_per_word, line.text_x_offset].map(f32::to_bits), line.word_justify_from,
                        line.char_x.iter().copied().map(f32::to_bits).collect::<Vec<_>>())).collect::<Vec<_>>())
            };
            assert_eq!(numeric(a), numeric(b), "geometry {}", a.tag);
        }
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { compare(a, b, geometry); }
        assert_eq!(a.shadow_root.is_some(), b.shadow_root.is_some());
        if let (Some(a), Some(b)) = (&a.shadow_root, &b.shadow_root) {
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b, geometry); }
        }
    }
    #[test]
    fn counter_direction_scan_cursor_full_replay_generated_styles_and_exact_pixels() {
        for reversed in [false, true] { for shadow in [false, true] {
            let html = format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:12px/16px 'Rune Cache Fixture'}}\
                li::before{{content:counter(list-item) ': ';counter-increment:extra}}li::after{{content:' / ' counter(extra)}}\
                .contained{{contain:style;counter-reset:extra 4}}.hidden{{display:none}}\
                </style><ol {}><li>First</li><li class=hidden>Hidden</li><li value=8>Reset</li>\
                <li class=contained>Contained<ol><li>Nested</li><li>Nested again</li></ol></li><li>Last</li></ol>{}",
                if reversed { "reversed" } else { "" }, if shadow {
                    "<x-host><template shadowrootmode=open><ol><li>Shadow</li></ol></template></x-host>"
                } else { "" });
            let mut seed = crate::parse_html(&html); seed.viewport_w = 400.0; seed.viewport_h = 240.0;
            for scale in [1.0, 2.0] { for tiles in [false, true] { for step in [1, 7] {
                let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiles;
                let mut run = |reference| {
                    let _scope = Scope::enter(reference);
                    let mut cursor = CascadeCursor::new(seed.clone());
                    assert_eq!(cursor.uses_whole_pass_fallback(), shadow);
                    while !cursor.is_complete() { cursor.step(step, std::time::Duration::ZERO); }
                    let mut doc = cursor.into_document().unwrap();
                    let before_layout = doc.root.clone();
                    let mut engine = crate::layout::LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
                    engine.viewport_h = 240.0; engine.scale = scale; engine.layout(&mut doc, 400.0);
                    let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                    (before_layout, doc.root, pixels.data().to_vec(), VISITS.with(Cell::get))
                };
                let old = run(true); let actual = run(false);
                compare(&actual.0, &old.0, false); compare(&actual.1, &old.1, true);
                assert!(actual.2 == old.2, "exact pixels reversed{reversed}/shadow{shadow}/DPR{scale}/tiles{tiles}/step{step}");
                if !reversed { assert!(old.3 > 0); assert_eq!(actual.3, 0); }
            } } }
        } }
    }
}

pub(super) struct CascadedNodeState {
    pub(super) previous_style: std::sync::Arc<ComputedStyle>,
    pub(super) root_font_px: f32,
    pub(super) local_vars: Option<std::sync::Arc<crate::types::var_map::VarMap>>,
    pub(super) counter_containment: bool,
    pub(super) pending_after: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CascadeEvaluation {
    DocumentOrder,
    ComputedCandidate,
}

#[path = "cascade_cursor.rs"]
mod cursor;
#[path = "cascade_style_cache.rs"]
pub(crate) mod style_cache;
#[path = "cascade_highlight.rs"]
pub(crate) mod highlight;
#[path = "cascade_rule_plan.rs"]
mod rule_plan;
pub use cursor::{CascadeCursor, CascadeCursorProgress};

fn cascade_child_share_key(
    child: &WebCore,
    stylesheet: &Stylesheet,
    parent_node_id: u32,
    parent_style: &std::sync::Arc<ComputedStyle>,
    focused_box: u32,
    hover_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    candidates: &mut Vec<usize>,
    cache: &mut ShareCache,
) -> Option<(usize, String, String)> {
    cascade_child_share_key_with_candidate_admission(child, stylesheet, parent_node_id,
        parent_style, focused_box, hover_chain, active_chain, candidates, cache, None)
}

pub(super) fn candidate_rules_allow_child_sharing(stylesheet: &Stylesheet, candidates: &[usize]) -> bool {
    stylesheet.candidate_rules_allow_child_sharing(candidates)
}

pub(super) fn child_can_request_sharing(child: &WebCore, parent_node_id: u32,
    hover_chain: &HashSet<u32>, active_chain: &HashSet<u32>,
) -> bool {
    child.is_element() && child.children.is_empty() && child.shadow_root.is_none()
        && !crate::types::is_projected_slot_subtree(child) && parent_node_id != 0
        // Cell hints depend on the nearest table, not only the immediate
        // parent's style identity represented by this sharing key.
        && !matches!(child.tag.as_str(), "td" | "th")
        && !child.attributes.contains_key("id") && !child.attributes.contains_key("style")
        && !hover_chain.contains(&child.node_id) && !active_chain.contains(&child.node_id)
        && !super::animated_custom::is_animated(child.node_id)
}

#[cfg(test)]
thread_local! {
    static CHILD_SHARE_CANDIDATE_COLLECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CHILD_SHARE_TRACKED_PARENT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn cascade_child_share_key_with_candidate_admission(
    child: &WebCore,
    stylesheet: &Stylesheet,
    parent_node_id: u32,
    parent_style: &std::sync::Arc<ComputedStyle>,
    focused_box: u32,
    hover_chain: &HashSet<u32>,
    active_chain: &HashSet<u32>,
    candidates: &mut Vec<usize>,
    cache: &mut ShareCache,
    candidate_admission: Option<bool>,
) -> Option<(usize, String, String)> {
    if !child_can_request_sharing(child, parent_node_id, hover_chain, active_chain) {
        return None;
    }
    let candidate_admission = candidate_admission.unwrap_or_else(|| {
        let class = child.attributes.get("class").map(String::as_str).unwrap_or("");
        #[cfg(test)]
        if CHILD_SHARE_TRACKED_PARENT.get() == parent_node_id {
            CHILD_SHARE_CANDIDATE_COLLECTIONS.set(CHILD_SHARE_CANDIDATE_COLLECTIONS.get() + 1);
        }
        stylesheet.candidate_rules(&child.tag, None, class.split_ascii_whitespace(), candidates);
        candidate_rules_allow_child_sharing(stylesheet, candidates)
    });
    if !candidate_admission {
        return None;
    }
    let mut parts: Vec<_> = child.attributes.iter().map(|(k, v)| format!("{k}={v}")).collect();
    parts.sort();
    parts.push(child.selector_state_key(focused_box));
    // `svg|*`/`[xml|space]` are local inputs only while the key carries
    // expanded names; plain HTML keeps its key and allocates nothing more.
    let ns = &child.namespaces;
    if *ns.namespace() != crate::types::Namespace::Html || ns.local_name(&child.tag) != child.tag {
        parts.push(format!("\u{2}{:?}:{}", ns.namespace(), ns.local_name(&child.tag)));
    }
    if ns.has_namespaced_attributes() {
        parts.extend(ns.attributes_expanded(&child.attributes)
            .map(|(uri, local, value)| format!("\u{3}{}|{local}={value}", uri.unwrap_or(""))));
    }
    let identity = std::sync::Arc::as_ptr(parent_style) as usize;
    cache.parent_styles.entry(identity).or_insert_with(|| parent_style.clone());
    Some((identity, child.tag.clone(), parts.join("\u{1}")))
}

fn reuse_cascade_child_style(
    child: &mut WebCore,
    key: &(usize, String, String),
    cache: &ShareCache,
) -> bool {
    let Some(cached) = cache.get(key) else { return false; };
    let old_display = child.style.box_.display;
    if layout_affecting_style_changed(&child.style, cached) {
        child.layout.layout_dirty = true;
        child.layout.intrinsic_dirty = true;
        child.layout.line_cache.clear();
    }
    child.style = cached.clone();
    if old_display != cached.box_.display
        && matches!(old_display, Display::None) != matches!(cached.box_.display, Display::None)
    {
        mark_layout_subtree_dirty(child);
    }
    true
}

fn cache_cascaded_child_style(
    child: &WebCore,
    key: Option<(usize, String, String)>,
    cache: &mut ShareCache,
) {
    if let Some(key) = key
        && !cache.contains_key(&key)
        && child.style.counter_reset.is_empty()
        && child.style.counter_increment.is_empty()
        && child.style.counter_set.is_empty()
        && !child.style.is_list_item()
        && child.style.before_style.is_none()
        && child.style.after_style.is_none()
    {
        cache.insert(key, child.style.clone());
    }
}

// Keep the per-element style temporaries out of the recursive traversal frame.
#[inline(never)]
/// css-values-4 §6.1.1: `lh` inside `font-size` and `line-height` refers to
/// the parent's computed line height, and on the root to the initial one
/// (the initial font with `line-height: normal`). `rlh` refers to the root's
/// computed line height (`root`, published on the stylesheet when the root
/// was cascaded), and on the root to the initial one. A `normal` line height
/// is the first available font's line spacing (`Stylesheet::normal_line_heights`,
/// measured through layout's font system); `uses` (from `line_height_units`)
/// says which units the element consumes, so only those look fonts up, and a
/// font that cannot be measured on this thread takes the fontless 1.2.
fn parent_line_height_metrics(stylesheet: &Stylesheet, parent: Option<&ComputedStyle>, parent_font_px: f32,
    parent_zoom: f32, root: Option<LineHeightBasis>, uses: (bool, bool)) -> FontRelativeMetrics {
    let (uses_lh, uses_rlh) = uses;
    let initial;
    let (line_height_owner, normal_needed) = match parent {
        Some(parent) => (parent, uses_lh),
        None => {
            initial = ComputedStyle::default();
            (&initial, uses_lh || uses_rlh)
        }
    };
    let px = match LineHeightBasis::of_computed(&line_height_owner.font.line_height) {
        // `parent_font_px` is unzoomed; a px line height carries the
        // parent's zoom (css-viewport-1 §5, `css::zoom`).
        Some(basis) if parent.is_some() => basis.per_em * parent_font_px + basis.px / parent_zoom,
        _ => (normal_needed && line_height_owner.font.line_height.is_auto())
            .then(|| stylesheet.normal_line_heights.lookup(line_height_owner, parent_font_px, true))
            .flatten()
            .unwrap_or(1.2 * parent_font_px),
    };
    if parent.is_some() && uses_rlh { stylesheet.normal_line_heights.record_root_consumer(); }
    let basis = Some(LineHeightBasis { per_em: 0.0, px });
    FontRelativeMetrics {
        line_height: basis,
        root_line_height: if parent.is_none() { basis } else { root },
        ..Default::default()
    }
}

/// Whether `style`'s specified `font-size`/`line-height` hold `lh` and `rlh`.
fn line_height_units(style: &ComputedStyle) -> (bool, bool) {
    let uses = |unit| style.font.font_size.has_font_relative_unit(unit)
        || style.font.line_height.has_font_relative_unit(unit);
    (uses(FontRelativeUnit::Lh), uses(FontRelativeUnit::Rlh))
}

/// The `lh`/`rlh` basis of `style`'s own line height for its `tab-size`
/// (`parent_line_height_metrics` with the element as the owner), built
/// only when the tab size holds those units.
///
/// It runs before the zoom step, in unzoomed space (`css::zoom`, step 1):
/// a local px `line-height` is still unzoomed, while one taken from the
/// parent carries `parent_zoom`, which is divided out.
fn own_line_height_metrics_for_tab_size(stylesheet: &Stylesheet, style: &ComputedStyle, font_px: f32,
    parent_zoom: f32) -> FontRelativeMetrics {
    let crate::types::TabSize::Length(length) = &style.text.tab_size else { return FontRelativeMetrics::default() };
    let uses = (length.has_font_relative_unit(FontRelativeUnit::Lh), length.has_font_relative_unit(FontRelativeUnit::Rlh));
    if uses == (false, false) { return FontRelativeMetrics::default(); }
    let local = style.local_inherited_properties
        & super::property_defs::inherited_property_mask(super::properties::PropertyId::LineHeight) != 0;
    let carried_zoom = if local { 1.0 } else { parent_zoom };
    parent_line_height_metrics(stylesheet, Some(style), font_px, carried_zoom, stylesheet.root_line_height.get(), uses)
}

/// The `rlh` basis a root's computed `line-height` gives its descendants;
/// `normal` is its first available font's line spacing at `font_px` when it
/// can be measured (a consumer records it otherwise), else the fontless 1.2.
fn root_line_height_basis(stylesheet: &Stylesheet, style: &ComputedStyle, font_px: f32) -> LineHeightBasis {
    let normal = stylesheet.normal_line_heights.lookup_root(style, font_px);
    LineHeightBasis::of_computed(&style.font.line_height).unwrap_or_else(||
        normal.map_or(LineHeightBasis { per_em: 1.2, px: 0.0 }, |px| LineHeightBasis { per_em: 0.0, px }))
}

/// A `line-height` holding `lh`/`rlh` resolves here against the parent's line
/// height (css-values-4 §6.1.1), since the element's own line height would be
/// circular in layout, and one holding `ex`/`ch`/`ic`/`cap` against the
/// element's (or root's) measured font. Other forms stay symbolic: numbers and `em`
/// lengths share `Em`, and the container-query font pass rescales relative
/// lengths after cascade. Values needing unmeasured fonts or query-container
/// sizes stay symbolic for layout.
fn absolutize_line_height(
    stylesheet: &Stylesheet, style: &mut ComputedStyle, font_px: f32, root_font_px: f32, vw: f32, vh: f32,
    query: QueryContainerSizes, parent_lh: &FontRelativeMetrics,
) {
    let line_height = &style.font.line_height;
    // Container units stay symbolic too: container sizes are only known
    // after layout, and controls re-resolve them against the final query.
    if !line_height.has_font_relative()
        || super::container::length_has_container_units(line_height) {
        return;
    }
    // `ex`/`ch`/`ic`/`cap` take the element's own first available font and
    // the root forms the root's (css-values-4 §6.1.1), measured through
    // layout's font system; when one cannot be measured here the value stays
    // symbolic for layout (and the miss makes layout cascade again).
    let mut metrics = *parent_lh;
    if line_height.has_font_metric_relative() {
        use FontRelativeUnit::{Cap, Ch, Ex, Ic, Rcap, Rch, Ric, Rex};
        if [Ex, Ch, Ic, Cap].into_iter().any(|unit| line_height.has_font_relative_unit(unit)) {
            let Some(measured) = stylesheet.normal_line_heights.measure(style, font_px, true) else { return; };
            metrics.current = measured.ratios;
        }
        if [Rex, Rch, Ric, Rcap].into_iter().any(|unit| line_height.has_font_relative_unit(unit)) {
            let Some(root) = stylesheet.normal_line_heights.root_ratios() else { return; };
            metrics.root = root;
        }
    }
    let line_height = &style.font.line_height;
    let axes = ViewportAxes::from(style.text.writing_mode);
    let px = line_height.resolve_font_query_vp_in(font_px, font_px, root_font_px, vw, vh, query, &metrics, axes);
    if px.is_finite() {
        crate::set_if_changed!(style.font.line_height, CssLength::Px(px.max(0.0)));
    }
}

/// css-cascade-5 §6.1: `!important` declarations (author, inline, UA)
/// outrank the animation origin. An element running CSS animations keeps
/// the longhands its winning important declarations set, so sampling
/// skips them (`Document::drop_important_animation_samples`). An element
/// with `position-try-fallbacks` records them too: css-anchor-position-1
/// §5.1 puts the position-try origin below author `!important`
/// (`anchor_position::try_candidate`). Other elements record nothing.
fn record_important_animated_properties<'a>(
    style: &mut ComputedStyle,
    stylesheet: &Stylesheet,
    important_matched: &[(u32, usize, Option<u32>)],
    inline_important: Option<impl Iterator<Item = &'a str>>,
) {
    if style.rare().animations.is_empty() && style.rare().position_try_fallbacks.is_none() {
        if !style.rare().important_properties.is_empty() { style.rare_mut().important_properties.clear(); }
        return;
    }
    let mut ids: Vec<properties::PropertyId> = Vec::new();
    let mut add = |id: properties::PropertyId| {
        if id == properties::PropertyId::Unknown { return; }
        let longhands = super::property_defs::get(id).longhands;
        for id in std::iter::once(id).chain(longhands.iter().copied()) {
            if !ids.contains(&id) { ids.push(id); }
        }
    };
    for &(_, ri, _) in important_matched {
        let rule = &stylesheet.rules[ri];
        for &(id, _) in rule.compiled_important.iter() { add(id); }
        for name in rule.important_declarations.keys() { add(properties::resolve(name)); }
    }
    if let Some(inline) = inline_important {
        for name in inline { add(properties::resolve(name)); }
    }
    if style.rare().important_properties != ids { style.rare_mut().important_properties = ids; }
}

/// css-pseudo-4 §3.5 in the visited variant: the `::selection` a child's
/// variant inherits, when the parent's variant has one of its own (a
/// visited link whose `a:link::selection` was rolled back, and below it).
/// `None` when the variant shares the parent's normal selection.
#[inline(never)]
fn visited_parent_selection(parent: Option<&ComputedStyle>) -> Option<std::sync::Arc<ComputedStyle>> {
    let parent = parent?;
    let visited = parent.visited_style.as_deref()?.selection_style.as_ref()?;
    (!parent.selection_style.as_ref().is_some_and(|own| std::sync::Arc::ptr_eq(own, visited)))
        .then(|| visited.clone())
}

pub(super) fn apply_cascade_node(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    // The recursive/cursor caller owns ancestor push/pop; this node only reads.
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    target_id: u32,
    document_url: &str,
    inherited_vars: &crate::types::var_map::VarMap,
    candidates_buf: &mut Vec<usize>,
    counters: &mut CounterState,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    share_cache: &mut ShareCache,
    // Selector matches computed off-thread by the parallel pass, keyed by
    // `node_id`. `None`, or a miss, means match inline — never "no rules".
    precomputed: Option<&mut MatchMap>,
    hint_source: Option<&WebCore>,
    evaluation: CascadeEvaluation,
) -> Option<CascadedNodeState> {
    // `inherit` on reset properties is recorded for this element's zoom step
    // (`css::zoom`); the scope ends with this call. Zero-sized.
    let _zoom_resets = super::zoom::ResetScope::open();
    // The cascade stops at the depth every pass shares
    // (`stack_guard::MAX_TREE_DEPTH`, 600; debug builds also stop when the
    // stack runs low). Past it, nodes only inherit.
    if !crate::layout::stack_guard::cascade_depth_allows(ancestors.len()) {
        // Just inherit from parent and stop — the page may render slightly wrong
        // at extreme depth, but won't crash.
        if let Some(p) = parent_style {
            std::sync::Arc::make_mut(&mut root.style).inherit_from(p);
        }
        return None;
    }

    // Text and comment nodes are not elements — they inherit from their
    // parent but must never match CSS selectors (including `*`).
    if !root.is_element() {
        inherit_non_element_style(root, parent_style);
        return None;
    }

    if root.parser_suppressed {
        std::sync::Arc::make_mut(&mut root.style).box_.display = Display::None;
        return None;
    }

    // Synthetic ::before/::after children already have their computed pseudo
    // style set from the originating element. Recascading them as normal
    // children would overwrite pseudo-specific font/color/content rules.
    if root.tag == "::before" || root.tag == "::after" || root.tag == "::first-letter" {
        return None;
    }

    let profile_style_started = crate::profile::is_enabled().then(std::time::Instant::now);
    let previous_style = root.style.clone();
    // css-values-5 `attr()`/`if()` read this element (pseudo-elements too);
    // `sibling-index()`/`sibling-count()` read the position the child loop
    // already computed for `:nth-child()`.
    let _arbitrary_scope = super::arbitrary_substitution::enter_for_element_at(root, stylesheet, parent_style, vw, vh,
        Some((child_index, sibling_count)));

    // ⚠ A style-sharing stub stood here: four bindings feeding an EMPTY `if`,
    // whose own comment said the sharing "actually happens in cascade_children
    // where we have access to the sibling WebCore objects". It computed a class
    // string and a hover lookup on every element and did nothing with them.
    // Removed rather than annotated — a reader greps `class_attr` and lands on
    // machinery that never ran.

    // Start with default style and inherit from parent
    let mut style = share_cache.inherited_styles.initial_style(parent_style);
    // The content language inherits; an element's own `lang` replaces it.
    // The document element without one takes the pragma-set default
    // language (`<meta http-equiv=content-language>`, HTML §3.2.6.2).
    // HTML §3.2.6.2: `xml:lang` in the XML namespace wins over `lang`
    // (`setAttributeNS`; WPT `first-letter-digraph-dynamic`), through
    // `super::language::element_language`, the one rule `:lang()` uses.
    if let Some(language) = super::language::element_language(&root.namespaces, &root.attributes)
        .or_else(|| root.namespaces.document_language()) {
        let locale = crate::types::CjkLocale::from_language(language);
        let dutch = language.trim().split(['-', '_']).next()
            .is_some_and(|primary| primary.eq_ignore_ascii_case("nl"));
        if style.font.content_dutch != dutch {
            style.font.content_dutch = dutch;
        }
        let case = crate::css::case_mapping::CaseLanguage::from_language(language);
        if style.font.content_case != case {
            style.font.content_case = case;
        }
        let ot_language = crate::fonts::face_variants::opentype_language(language);
        if style.font.content_ot_language != ot_language {
            style.font.content_ot_language = ot_language;
        }
        let hyphenation = crate::layout::inline_layout::hyphenation::language_key(language);
        if style.font.content_hyphenation != hyphenation {
            style.font.content_hyphenation = hyphenation;
        }
        if style.font.content_locale != locale {
            style.font.content_locale = locale;
            // The inherited stack is tagged with the parent's language.
            style.font.sync_family_locale();
        }
    }
    if let Some(started) = profile_style_started {
        crate::profile::record(crate::profile::Phase::CascadeApplyInit, started.elapsed());
    }
    let profile_matches_started = crate::profile::is_enabled().then(std::time::Instant::now);
    // Selector matching — the SAME function the parallel pass runs, so a
    // precomputed result and an inline one can never disagree.
    let precomputed_here = precomputed
        .filter(|_| root.node_id != 0)
        .and_then(|m| m.remove(&root.node_id));
    let sets = match precomputed_here {
        Some(sets) => sets,
        // ⛔ A miss MATCHES, it does not mean "no rules". An element the parallel
        // pass never saw — a box with no DOM node behind it, or a shadow subtree,
        // which is matched against its own scoped sheet — has to be cascaded, and
        // handing it an empty result renders it unstyled with nothing to show for it.
        None => match_rules_for_document(
            root,
            stylesheet,
            ancestors,
            &[],
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            hover_chain,
            focus_within_chain,
            active_chain,
            target_id,
            document_url,
            prev_siblings,
            siblings,
            next_siblings,
            next_sibling_nodes,
            candidates_buf,
            Some(&share_cache.media_table(stylesheet, vw, vh)),
            &share_cache.view_transition_state,
        ),
    };
    // Custom-property samples of this flush (`animated_custom`): an element
    // with any never takes or publishes a cached rule style.
    let animated_custom = super::animated_custom::for_element(root.node_id);
    let mut cache_probe = if animated_custom.is_some() { None } else {
        style_cache::probe(root, stylesheet, parent_style, inherited_vars, share_cache,
            hint_source.is_some(), evaluation == CascadeEvaluation::DocumentOrder, focused_box,
            root_font_px, [vw, vh], &sets)
    };
    if let Some(probe) = cache_probe.as_mut()
        && let Some((style, local_vars)) = share_cache.rule_styles.lookup(probe, root, &sets)
    {
        root.style = style;
        counters.apply_element(&root.style);
        let counter_containment = generated_content_has_style_containment(root);
        counters.enter_children();
        if counter_containment { counters.enter_containment(); }
        share_never_rendered_text_style(root);
        return Some(CascadedNodeState { previous_style, root_font_px, local_vars, counter_containment,
            pending_after: None });
    }
    let viewport_axes = [
        &sets.matched, &sets.hover_matched, &sets.active_matched, &sets.visited_matched,
        &sets.visited_selection_matched,
        &sets.before_matched, &sets.after_matched, &sets.selection_matched,
        &sets.placeholder_matched, &sets.marker_matched, &sets.backdrop_matched,
        &sets.file_selector_button_matched, &sets.details_content_matched,
        &sets.spelling_error_matched, &sets.grammar_error_matched,
        &sets.first_line_matched, &sets.first_letter_matched,
    ].into_iter().flatten().fold(0, |axes, (_, index, _)| {
        axes | stylesheet.rule_viewport_axes(*index)
    });
    if viewport_axes != 0 { style.rare_mut().viewport_style_axes |= viewport_axes; }
    let MatchSets {
        matched,
        mut hover_matched,
        active_matched: _,
        mut visited_matched,
        visited_selection_matched,
        mut before_matched,
        mut after_matched,
        mut selection_matched,
        mut placeholder_matched,
        mut marker_matched,
        mut backdrop_matched,
        mut file_selector_button_matched,
        mut details_content_matched,
        mut spelling_error_matched,
        mut grammar_error_matched,
        mut first_line_matched,
        mut first_letter_matched,
        in_link,
    } = sets;
    let rule_plan = share_cache.rule_plans.prepare(&stylesheet.rules, matched);
    let matched = &rule_plan.normal;
    if let Some(started) = profile_matches_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyMatches,
            started.elapsed(),
        );
    }
    let profile_variables_started = crate::profile::is_enabled().then(std::time::Instant::now);
    // Build variable scope: inherited from parent + any --custom-properties from matched rules.
    // Only clone the map when new custom properties are actually defined — most elements
    // don't define any, so we avoid O(vars) cloning at every node.
    let has_new_vars = rule_plan.has_custom;
    let has_revert_rule = rule_plan.has_revert;
    let has_var_ref_rule = rule_plan.has_vars;
    // Also check inline style for custom properties — these must be available
    // during var() resolution of stylesheet rules on the same element.
    let profile_inline_parse_started = crate::profile::is_enabled().then(std::time::Instant::now);
    let inline_decls_owned = root
        .attributes
        .get("style")
        .map(|s| share_cache.inline_declarations(s, stylesheet.quirks_unitless_lengths));
    let inline_decls = inline_decls_owned.as_ref().map(|parsed| &parsed.declarations);
    if let Some(parsed) = &inline_decls_owned {
        if parsed.viewport_axes != 0 { style.rare_mut().viewport_style_axes |= parsed.viewport_axes; }
    }
    if parent_style.is_none() {
        // Global/programmatic variables and registered initial values may have
        // no declaring element. Their source is the document root.
        let axes = stylesheet.variables.values().map(|value|
            super::stylesheet::viewport_value_axes(value))
            .chain(stylesheet.property_registrations.iter().map(|registration|
                registration.initial_viewport_axes()))
            .fold(0, |axes, value| axes | value);
        if axes != 0 { style.rare_mut().viewport_style_axes |= axes; }
    }
    if let Some(started) = profile_inline_parse_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyInlineParse,
            started.elapsed(),
        );
    }
    let has_inline_vars = inline_decls_owned.as_ref().is_some_and(|parsed| parsed.has_custom_properties);

    let parent_vars = inherited_vars;
    let context = super::registered_properties::RegisteredValueContext {
        font: parent_style.map_or(root_font_px, |parent| parent.font_size_px(root_font_px, root_font_px)),
        root_font: root_font_px, width: vw, height: vh,
        query: share_cache.query_font.unwrap_or_default(),
        axes: ViewportAxes::from(style.text.writing_mode),
        color: parent_style.map_or(Color::BLACK, |parent| parent.text.color),
    };
    let registered_scope = share_cache.registered_scope_with_context(
        inherited_vars, parent_style.map(|parent| &parent.custom_props),
        &stylesheet.registered_properties, context,
    );
    let inherited_vars = registered_scope.as_deref().unwrap_or(parent_vars);
    let local_vars_owned = if has_new_vars || has_inline_vars {
        let declarations = rule_plan.custom_declarations(&stylesheet.rules, inline_decls);
        let inherited_scope = registered_scope.as_ref().or_else(|| parent_style
            .map(|parent| &parent.custom_props))
            .filter(|scope| std::ptr::eq(std::sync::Arc::as_ref(*scope), inherited_vars));
        let root_element = root.tag.eq_ignore_ascii_case("html");
        let inputs = declarations.iter().any(|declaration| {
            stylesheet.registered_properties.get(declaration.name)
                .is_some_and(|registration| registration.syntax != "*")
        }).then(|| {
            let mut inputs = VariableScopeInputs::new_shared(context, root_element,
                rule_plan.shared_context_values(&stylesheet.rules, inline_decls));
            inputs.light_dark_scheme = registered_light_dark_scheme(inputs.context_values.as_slice(), parent_style)
                .map(|scheme| super::value_parse::used_dark_scheme(scheme, crate::css::color_scheme_preference()));
            inputs
        });
        let scope_key =
            inherited_scope.map(|_| ShareCache::variable_scope_key(inherited_vars, &declarations, inputs.as_ref()));
        // An unregistered property's value without a substitution function is
        // stored verbatim, so a declaration equal to the inherited value
        // changes nothing; registered ones store a computed form.
        let verbatim = |declaration: &CustomDeclaration<'_>| !declaration.value.contains('(')
            || !super::apply::value_needs_substitution(declaration.value)
                && !declaration.value.as_bytes().windows(5).any(|part| part.eq_ignore_ascii_case(b"attr("))
                && stylesheet.registered_properties.get(declaration.name)
                    .is_none_or(|registration| registration.syntax == "*");
        if declarations.iter().all(|declaration| {
            verbatim(declaration)
                && inherited_vars
                    .get(declaration.name)
                    .is_some_and(|inherited| inherited == declaration.value)
                // An attr()-tainted inherited value differs (css-values-5 §7.7.1).
                && !inherited_vars.is_tainted(declaration.name)
        }) {
            None
        } else if let Some(scope) =
            scope_key.and_then(|key| share_cache.find_variable_scope(key, &declarations, inputs.as_ref(),
                &stylesheet.registered_properties))
        {
            Some(scope)
        } else {
            let profile_var_clone_started =
                crate::profile::is_enabled().then(std::time::Instant::now);
            let mut vars = inherited_vars.clone();
            #[cfg(test)]
            custom_scope_noop_tests::record(0);
            if let Some(started) = profile_var_clone_started {
                let clone_duration = started.elapsed();
                crate::profile::record(
                    crate::profile::Phase::CascadeApplyVarClone,
                    clone_duration,
                );
                crate::profile::record_count(
                    share_cache.variable_scope_miss_phase(scope_key, parent_style.is_none()), 1);
                if scope_key.is_none()
                    && let Some(parent) = parent_style
                    && let Some(sample) = share_cache.variable_owner_miss_sample(
                        root, parent, ancestors, inherited_vars, &declarations)
                {
                    crate::profile::record_resource_for(crate::profile::epoch(),
                        "cascade-variable-owner", &sample, "owner-mismatch", 0, clone_duration);
                }
            }
            let profile_var_resolve_started =
                crate::profile::is_enabled().then(std::time::Instant::now);
            let context_values = inputs.as_ref().map_or(&[][..], |inputs| inputs.context_values.as_slice());
            let scope_changed = resolve_registered_custom_properties(&declarations, parent_vars, inherited_vars,
                Some(&stylesheet.registered_properties), &mut vars, context, context_values,
                parent_style, root_element);
            #[cfg(test)]
            custom_scope_noop_tests::record(1);
            if let Some(started) = profile_var_resolve_started {
                crate::profile::record(
                    crate::profile::Phase::CascadeApplyVarResolve,
                    started.elapsed(),
                );
            }
            #[cfg(test)]
            let scope_changed = scope_changed || custom_scope_noop_tests::disabled();
            #[cfg(not(test))]
            let previous_scope_reusable = true;
            #[cfg(test)]
            let previous_scope_reusable = !custom_scope_noop_tests::root_publication_disabled();
            let scope = if !scope_changed && let Some(parent_scope) = inherited_scope {
                #[cfg(test)]
                custom_scope_noop_tests::record(2);
                parent_scope.clone()
            } else if previous_scope_reusable && previous_style.custom_props.as_ref() == &vars {
                // An unchanged scope keeps its published Arc, so every inheriting
                // descendant's style comparison sees the same pointer instead of
                // comparing the whole variable map entry by entry.
                previous_style.custom_props.clone()
            } else {
                std::sync::Arc::new(vars)
            };
            if let (Some(key), Some(parent_scope)) = (scope_key, inherited_scope) {
                share_cache.insert_variable_scope(
                    key,
                    &declarations,
                    inputs,
                    parent_scope.clone(),
                    scope.clone(),
                    &stylesheet.registered_properties,
                );
            }
            Some(scope)
        }
    } else {
        None
    };
    // Sampled custom properties win over declared ones; descendants inherit them.
    let local_vars_owned = match &animated_custom {
        Some(samples) => {
            let declarations = rule_plan.custom_declarations(&stylesheet.rules, inline_decls);
            let context_values = rule_plan.shared_context_values(&stylesheet.rules, inline_decls);
            Some(std::sync::Arc::new(inject_animated_custom_properties(root.node_id, samples, &declarations,
                local_vars_owned.as_deref().unwrap_or(inherited_vars), parent_vars, inherited_vars,
                Some(&stylesheet.registered_properties), context, context_values.as_slice(), parent_style,
                root.tag.eq_ignore_ascii_case("html"))))
        }
        None => local_vars_owned,
    };
    let local_vars: &crate::types::var_map::VarMap =
        local_vars_owned.as_deref().unwrap_or(inherited_vars);
    if let Some(started) = profile_variables_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyVarScope,
            started.elapsed(),
        );
    }
    let profile_var_checks_started = crate::profile::is_enabled().then(std::time::Instant::now);
    let has_vars = !local_vars.is_empty();
    let needs_revert_snapshot = has_revert_rule
        || inline_decls_owned.as_ref().is_some_and(|parsed| parsed.mentions_revert)
        || (has_vars
            && has_var_ref_rule
            && share_cache.variables_mention_revert(local_vars,
                local_vars_owned.as_ref().or(registered_scope.as_ref())
                    .or_else(|| parent_style.map(|parent| &parent.custom_props))));
    let mut pre_author_normal_style: Option<ComputedStyle> = None;
    let mut current_normal_layer: Option<(bool, u32)> = None;
    let mut normal_layer_start_style = needs_revert_snapshot.then(|| style.clone());
    let mut hints_applied = false;
    if let Some(started) = profile_var_checks_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyVarChecks,
            started.elapsed(),
        );
    }
    let profile_color_scheme_started = crate::profile::is_enabled().then(std::time::Instant::now);
    let scheme = winning_color_scheme_with_hint(&style, parent_style, &stylesheet.rules, &matched,
        local_vars, inline_decls, Some(&rule_plan), root.namespaces.page_color_scheme());
    let _color_context = super::value_parse::enter_color_scheme(&scheme, true);
    crate::set_if_changed!(style.text.color_scheme, scheme.clone());
    if let Some(started) = profile_color_scheme_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyColorScheme,
            started.elapsed(),
        );
    }
    if let Some(started) = profile_variables_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyVariables,
            started.elapsed(),
        );
    }
    if let Some(started) = profile_style_started {
        crate::profile::record(crate::profile::Phase::CascadeApplySetup, started.elapsed());
    }
    let profile_rules_started = crate::profile::is_enabled().then(std::time::Instant::now);
    for (normal_position, &(sp, ri, _)) in matched.iter().enumerate() {
        if is_author_origin(sp) && !hints_applied {
            // Hints are author-level (css-cascade §6.1), so `revert` rolls
            // back past them to the UA result, as Chrome does.
            pre_author_normal_style = needs_revert_snapshot.then(|| style.clone());
            apply_presentational_hints(&mut style, hint_source.unwrap_or(root), ancestors, local_vars);
            hints_applied = true;
        }
        let rule = &stylesheet.rules[ri];
        let layer_key = (is_author_origin(sp), rule.layer_rank);
        if current_normal_layer != Some(layer_key) {
            current_normal_layer = Some(layer_key);
            if needs_revert_snapshot {
                normal_layer_start_style = Some(style.clone());
            }
        }
        let revert_base = if is_author_origin(sp) {
            pre_author_normal_style.as_ref()
        } else {
            None
        };
        let revert_layer_base = normal_layer_start_style
            .as_ref()
            .unwrap_or(root.style.as_ref());
        // Variable-bearing rules retain staged/contextual handling, but their
        // static typed declarations can still reuse stylesheet compilation.
        if has_vars && rule.has_var_refs {
            if let Some(val) = rule.declarations.get("color-scheme") {
                let resolved = if value_needs_substitution(val) {
                    std::borrow::Cow::Owned(resolve_cascade_declaration(
                        val,
                        local_vars,
                        &mut style,
                        parent_style,
                        "color-scheme",
                    ))
                } else {
                    std::borrow::Cow::Borrowed(val.as_str())
                };
                if !resolved.trim().is_empty() && !contains_var_function(&resolved) {
                    apply_property(&mut style, "color-scheme", &resolved);
                }
            }
            // Compilation skips unknown/custom properties but retains source order
            // and duplicates. Consume color-scheme too, although it is staged above.
            for (prop, val, id, compiled_value) in
                rule_plan.application_declarations(&stylesheet.rules, ri, false)
            {
                if prop == "color-scheme" {
                    continue;
                }
                if try_apply_static_compiled_declaration(&mut style, id, compiled_value) {
                    continue;
                }
                let resolved = if value_needs_substitution(val) {
                    std::borrow::Cow::Owned(resolve_cascade_declaration_in(
                        Some(&mut share_cache.substitutions),
                        val,
                        local_vars,
                        &mut style,
                        parent_style,
                        prop,
                    ))
                } else {
                    std::borrow::Cow::Borrowed(val.as_str())
                };
                let trimmed = super::rule::css_wide_keyword(&resolved).unwrap_or_else(|| resolved.trim());
                if resolved_value_inherits(id, trimmed) {
                    apply_inherit_at_cascade_position(
                        &mut style,
                        parent_style,
                        id,
                    );
                } else if trimmed.eq_ignore_ascii_case("revert-layer") {
                    copy_property_from_style(&mut style, revert_layer_base, prop);
                } else if trimmed.eq_ignore_ascii_case("revert") {
                    if let Some(base) = revert_base {
                        copy_property_from_style(&mut style, base, prop);
                    } else {
                        apply_initial_after_rollback(&mut style, id);
                    }
                } else {
                    apply_resolved_property_with_cascade_context(
                        &mut style, prop, id, &resolved,
                        parent_style, revert_base, revert_layer_base,
                    );
                }
            }
        } else {
            // Fast path: no var() — use compiled declarations directly
            if let Some(&(id, ref val)) = rule_plan
                .first_color_scheme_declaration(&stylesheet.rules, normal_position)
            {
                apply_css_value_with_cascade_context(
                    &mut style,
                    id,
                    val,
                    local_vars,
                    parent_style,
                    revert_base,
                    revert_layer_base,
                );
            }
            for &(id, ref val) in &rule.compiled_decls {
                if id == properties::PropertyId::ColorScheme {
                    continue;
                }
                if matches!(val, crate::types::CssValue::Inherit)
                    || (matches!(val, crate::types::CssValue::Unset) && properties::is_inherited(id)) {
                    apply_inherit_at_cascade_position(&mut style, parent_style, id);
                } else if matches!(val, crate::types::CssValue::RevertLayer) {
                    let name = property_defs::get(id).name;
                    copy_property_from_style(&mut style, revert_layer_base, name);
                } else if matches!(val, crate::types::CssValue::Revert) {
                    let name = property_defs::get(id).name;
                    if let Some(base) = revert_base {
                        copy_property_from_style(&mut style, base, name);
                    } else {
                        apply_initial_after_rollback(&mut style, id);
                    }
                } else if let crate::types::CssValue::Raw(s) = val {
                    // Raw values may contain var() even when has_vars is false
                    // (the rule has var refs but no variables are defined in scope).
                    // Resolve var() with empty vars — triggers fallback values.
                    if value_needs_substitution(s) {
                        let resolved = resolve_cascade_declaration(
                            s,
                            local_vars,
                            &mut style,
                            parent_style,
                            property_defs::get(id).name,
                        );
                        if !resolved.trim().is_empty() && !contains_var_function(&resolved) {
                            let trimmed = super::rule::css_wide_keyword(&resolved).unwrap_or_else(|| resolved.trim());
                            let name = property_defs::get(id).name;
                            if resolved_value_inherits(id, trimmed) {
                                apply_inherit_at_cascade_position(&mut style, parent_style, id);
                            } else if trimmed.eq_ignore_ascii_case("revert-layer") {
                                copy_property_from_style(&mut style, revert_layer_base, name);
                            } else if trimmed.eq_ignore_ascii_case("revert") {
                                if let Some(base) = revert_base {
                                    copy_property_from_style(&mut style, base, name);
                                } else {
                                    apply_css_value(
                                        &mut style,
                                        id,
                                        &crate::types::CssValue::Initial,
                                    );
                                }
                            } else {
                                apply_resolved_property_with_cascade_context(
                                    &mut style, name, id, &resolved,
                                    parent_style, revert_base, revert_layer_base,
                                );
                            }
                        }
                    } else {
                        let trimmed = super::rule::css_wide_keyword(s).unwrap_or_else(|| s.trim());
                        if resolved_value_inherits(id, trimmed) {
                            apply_inherit_at_cascade_position(&mut style, parent_style, id);
                        } else if trimmed.eq_ignore_ascii_case("revert-layer") {
                            let name = property_defs::get(id).name;
                            copy_property_from_style(&mut style, revert_layer_base, name);
                        } else if trimmed.eq_ignore_ascii_case("revert") {
                            let name = property_defs::get(id).name;
                            if let Some(base) = revert_base {
                                copy_property_from_style(&mut style, base, name);
                            } else {
                                apply_initial_after_rollback(&mut style, id);
                            }
                        } else {
                            apply_css_value_with_cascade_context(
                                &mut style, id, val, local_vars, parent_style,
                                revert_base, revert_layer_base,
                            );
                        }
                    }
                } else {
                    apply_css_value(&mut style, id, val);
                }
            }
        }
    }
    if !hints_applied {
        pre_author_normal_style = needs_revert_snapshot.then(|| style.clone());
        apply_presentational_hints(&mut style, hint_source.unwrap_or(root), ancestors, local_vars);
    }

    // Second pass: `!important`, in CSS Cascade §6.3 order — which REVERSES the
    // origin ranking. A UA `!important` beats an author `!important`, so the UA
    // rules are applied LAST here even though they were applied first above.
    // `matched` is sorted by boosted specificity, so filtering on origin keeps
    // specificity order within each pass.
    //
    // Applying `matched` in one sweep let a page write
    // `input[type=hidden] { display: block !important }` and reveal a hidden
    // field — Chrome answers `display: none` there, and now so does this.
    let important_matched = &rule_plan.important;
    if !important_matched.is_empty() {
        for author_pass in [true, false] {
            let mut current_important_layer: Option<(bool, u32)> = None;
            let mut important_layer_start_style = needs_revert_snapshot.then(|| style.clone());
            for &(sp, ri, _) in important_matched {
                if is_author_origin(sp) != author_pass {
                    continue;
                }
                let rule = &stylesheet.rules[ri];
                let layer_key = (is_author_origin(sp), rule.layer_rank);
                if current_important_layer != Some(layer_key) {
                    current_important_layer = Some(layer_key);
                    if needs_revert_snapshot {
                        important_layer_start_style = Some(style.clone());
                    }
                }
                let important_layer_base = important_layer_start_style
                    .as_ref()
                    .unwrap_or(root.style.as_ref());
                let revert_base = if is_author_origin(sp) {
                    pre_author_normal_style.as_ref()
                } else {
                    None
                };
                if has_vars && rule.has_var_refs {
                    if let Some(val) = rule.important_declarations.get("color-scheme") {
                        let resolved = resolve_cascade_declaration(
                            val,
                            local_vars,
                            &mut style,
                            parent_style,
                            "color-scheme",
                        );
                        if !resolved.trim().is_empty() && !contains_var_function(&resolved) {
                            apply_resolved_property_with_cascade_context(
                                &mut style,
                                "color-scheme",
                                properties::PropertyId::ColorScheme,
                                &resolved,
                                parent_style,
                                revert_base,
                                important_layer_base,
                            );
                        }
                    }
                    for (prop, val, id, compiled_value) in
                        rule_plan.application_declarations(&stylesheet.rules, ri, true)
                    {
                        if prop == "color-scheme" {
                            continue;
                        }
                        if try_apply_static_compiled_declaration(&mut style, id, compiled_value) {
                            continue;
                        }
                        let resolved = resolve_cascade_declaration(
                            val,
                            local_vars,
                            &mut style,
                            parent_style,
                            prop,
                        );
                        apply_resolved_property_with_cascade_context(
                            &mut style,
                            prop,
                            id,
                            &resolved,
                            parent_style,
                            revert_base,
                            important_layer_base,
                        );
                    }
                } else {
                    for &(id, ref val) in &rule.compiled_important {
                        apply_css_value_with_cascade_context(
                            &mut style,
                            id,
                            val,
                            &local_vars,
                            parent_style,
                            revert_base,
                            important_layer_base,
                        );
                    }
                }
            }
        }
    }
    // State variants replay normal and state rules in one cascade order;
    // overlaying just state rules would let UA state rules beat author normals.
    let mut state_font_overrides = [false; 3];
    let state_registration_context = super::registered_properties::RegisteredValueContext {
        font: parent_style.map_or(root_font_px, |parent| parent.font_size_px(root_font_px, root_font_px)),
        root_font: root_font_px, width: vw, height: vh,
        query: share_cache.query_font.unwrap_or_default(),
        axes: ViewportAxes::from(style.text.writing_mode),
        color: parent_style.map_or(Color::BLACK, |parent| parent.text.color),
    };
    // One cached scan of this element's scope serves both state variants.
    let local_vars_mention_revert = (!hover_matched.is_empty() || !visited_matched.is_empty())
        .then(|| share_cache.variables_mention_revert(&local_vars,
            local_vars_owned.as_ref().or(registered_scope.as_ref())
                .or(parent_style.map(|parent| &parent.custom_props))));
    if !hover_matched.is_empty() {
        let mut hs = style.clone();
        let state_rules_declare_vars = hover_matched.iter()
            .any(|(_, ri, _)| stylesheet.rules[*ri].has_custom_properties);
        let state_rules = hover_matched.clone();
        hover_matched.extend_from_slice(matched);
        apply_state_matched_rules(
            &mut hs,
            &mut hover_matched,
            stylesheet,
            &local_vars,
            parent_style,
            pre_author_normal_style.as_ref(),
            parent_vars,
            state_registration_context,
            root.tag.eq_ignore_ascii_case("html"),
            inline_decls,
            local_vars_mention_revert,
            Some(state_rules_declare_vars),
            Some(&state_rules),
            Some(&mut share_cache.substitutions),
        );
        state_font_overrides[0] = hs.rare().calculated_opacity.is_some() && hs.font.font_size != style.font.font_size;
        // Prevent infinite nesting: state styles don't carry their own state overrides.
        hs.hover_style = None;
        hs.active_style = None;
        hs.visited_style = None;
        style.hover_style = Some(Box::new(hs));
    }
    // Active selectors already participate in `matched`; no separate active
    // variant is constructed. Keep the same ordering for stored visited styles.
    if !visited_matched.is_empty() {
        let mut vs = style.clone();
        let state_rules_declare_vars = visited_matched.iter()
            .any(|(_, ri, _)| stylesheet.rules[*ri].has_custom_properties);
        let state_rules = visited_matched.clone();
        // selectors-4 §9.1: a rule that matched only because the link is
        // unvisited (`a:link`, `:not(:visited)`) is not in the visited
        // variant. The variant then replays its own rule list from scratch
        // for the visited-safe colours, which are all it may change.
        let link_sensitive = |entry: &(u32, usize, Option<u32>)| stylesheet.rules[entry.1].selectors.iter()
            .any(|sel| sel.has_link || sel.has_visited);
        let unvisited_only = matched.iter().any(|entry| link_sensitive(entry) && !state_rules.contains(entry));
        if unvisited_only {
            visited_matched.extend(matched.iter().filter(|entry| !link_sensitive(entry)).copied());
            for name in VISITED_SAFE_PROPERTIES {
                reset_substituted_property(&mut vs, properties::resolve(name), parent_style);
            }
        } else {
            visited_matched.extend_from_slice(matched);
        }
        apply_state_matched_rules(
            &mut vs,
            &mut visited_matched,
            stylesheet,
            &local_vars,
            parent_style,
            pre_author_normal_style.as_ref(),
            parent_vars,
            state_registration_context,
            root.tag.eq_ignore_ascii_case("html"),
            inline_decls,
            local_vars_mention_revert,
            Some(state_rules_declare_vars),
            (!unvisited_only).then_some(&state_rules[..]),
            Some(&mut share_cache.substitutions),
        );
        if unvisited_only {
            let mut variant = style.clone();
            for name in VISITED_SAFE_PROPERTIES {
                super::inherit::copy_property_from_style(&mut variant, &vs, name);
            }
            vs = variant;
        }
        // selectors-4 §9.1: the variant differs from the normal style in the
        // visited-safe colours only (Chrome paints no `a:visited { outline }`).
        // A `:visited` rule declaring anything else takes the colours-only copy.
        let declares_unsafe = !unvisited_only && state_rules.iter().any(|&(_, ri, _)| {
            let rule = &stylesheet.rules[ri];
            rule.declarations.keys().chain(rule.important_declarations.keys())
                .any(|name| !name.starts_with("--") && !VISITED_SAFE_PROPERTIES.contains(&name.as_str()))
        });
        if declares_unsafe {
            let mut variant = style.clone();
            for name in VISITED_SAFE_PROPERTIES {
                super::inherit::copy_property_from_style(&mut variant, &vs, name);
            }
            vs = variant;
        }
        // css-cascade-5 §6.1 for the variant: its winning `!important`
        // declarations outrank a CSS animation, which
        // `inherit::apply_animation_overrides_scoped` samples into it
        // (WPT css-animations `animation-important-002`).
        if !style.rare().animations.is_empty() {
            let mut ids: Vec<properties::PropertyId> = Vec::new();
            let mut add = |id: properties::PropertyId| {
                if id == properties::PropertyId::Unknown { return; }
                for id in std::iter::once(id).chain(super::property_defs::get(id).longhands.iter().copied()) {
                    if !ids.contains(&id) { ids.push(id); }
                }
            };
            for &(_, ri, _) in visited_matched.iter() {
                let rule = &stylesheet.rules[ri];
                for &(id, _) in rule.compiled_important.iter() { add(id); }
                for name in rule.important_declarations.keys() { add(properties::resolve(name)); }
            }
            if let Some((_, important)) = inline_decls {
                for (name, _) in important.iter() { add(properties::resolve(name)); }
            }
            if vs.rare().important_properties != ids { vs.rare_mut().important_properties = ids; }
        }
        state_font_overrides[2] = vs.rare().calculated_opacity.is_some() && vs.font.font_size != style.font.font_size;
        vs.hover_style = None;
        vs.active_style = None;
        vs.visited_style = None;
        style.visited_style = Some(Box::new(vs));
    }

    // Apply inline style attribute (normal declarations).
    // Custom properties were already merged into local_vars above.
    // Also collect inline hover-* properties for building hover_style.
    let mut inline_hover_props: Vec<(String, String)> = Vec::new();
    // `revert-layer` in the style attribute rolls back to the author rules
    // (and hints) beneath it; `revert` rolls back to the UA result.
    let inline_layer_base = inline_decls
        .filter(|_| needs_revert_snapshot)
        .map(|_| style.clone());
    if let Some((n, _)) = inline_decls {
        for (prop, val) in n {
            if prop.starts_with("--") {
                continue;
            }
            // Inline hover-* properties: hover-background-color → background-color on hover
            if let Some(real_prop) = prop.strip_prefix("hover-") {
                let resolved =
                    resolve_var_references_for_color_scheme(val, local_vars, &style.text.color_scheme);
                if contains_var_function(val) && contains_var_function(&resolved) {
                    continue;
                }
                inline_hover_props.push((real_prop.to_string(), resolved));
                continue;
            }
            let resolved =
                resolve_cascade_declaration(val, local_vars, &mut style, parent_style, prop);
            let keyword = super::rule::css_wide_keyword(&resolved).unwrap_or_else(|| resolved.trim());
            if resolved_value_inherits(properties::resolve(prop), keyword) {
                apply_inherit_at_cascade_position(&mut style, parent_style, properties::resolve(prop));
            } else if properties::resolve(prop) == properties::PropertyId::All
                && keyword.eq_ignore_ascii_case("unset") {
                reset_substituted_property(&mut style, properties::PropertyId::All, parent_style);
            } else if keyword.eq_ignore_ascii_case("revert-layer")
                && inline_layer_base.is_some()
            {
                copy_property_from_style(&mut style, inline_layer_base.as_ref().unwrap(), prop);
            } else if keyword.eq_ignore_ascii_case("revert")
                || keyword.eq_ignore_ascii_case("revert-layer")
            {
                if let Some(base) = &pre_author_normal_style {
                    copy_property_from_style(&mut style, base, prop);
                } else {
                    apply_initial_after_rollback(&mut style, properties::resolve(prop));
                }
            } else {
                apply_property(&mut style, prop, &resolved);
            }
        }
    }
    // Merge inline hover-* properties into hover_style
    if !inline_hover_props.is_empty() {
        let mut hs = if let Some(existing) = style.hover_style.take() {
            *existing
        } else {
            style.clone()
        };
        for (prop, val) in &inline_hover_props {
            apply_property(&mut hs, prop, val);
        }
        if inline_hover_props.iter().any(|(prop, _)| matches!(prop.as_str(), "font" | "font-size")) {
            state_font_overrides[0] = hs.font.font_size != style.font.font_size;
        }
        hs.hover_style = None;
        hs.active_style = None;
        hs.visited_style = None;
        style.hover_style = Some(Box::new(hs));
    }

    // `!important`, in CSS Cascade §6.4.1 order — bottom to top:
    //   author sheet important → inline important → UA important.
    // The style attribute is author origin, so it outranks author RULES but
    // still loses to the UA sheet's `!important`; the UA pass therefore comes
    // last, not first.
    if !important_matched.is_empty() {
        let mut current_author_important_layer: Option<u32> = None;
        let mut author_important_layer_start_style = None;
        for &(sp, ri, _) in important_matched {
            if !is_author_origin(sp) {
                continue;
            }
            let rule = &stylesheet.rules[ri];
            if current_author_important_layer != Some(rule.layer_rank) {
                current_author_important_layer = Some(rule.layer_rank);
                author_important_layer_start_style = rule_plan::replay_snapshot(&style, needs_revert_snapshot);
            }
            let revert_base = pre_author_normal_style.as_ref();
            for &(id, ref val) in &stylesheet.rules[ri].compiled_important {
                apply_css_value_with_cascade_context(
                    &mut style,
                    id,
                    val,
                    &local_vars,
                    parent_style,
                    revert_base,
                    author_important_layer_start_style.as_ref().unwrap_or(root.style.as_ref()),
                );
            }
        }
    }
    if let Some((_, inline_important)) = inline_decls.filter(|(_, important)| !important.is_empty()) {
        let inline_important_start_style = rule_plan::replay_snapshot(&style, needs_revert_snapshot);
        for (prop, val) in inline_important {
            let resolved =
                resolve_cascade_declaration(val, local_vars, &mut style, parent_style, prop);
            let id = properties::resolve(prop);
            apply_resolved_property_with_cascade_context(
                &mut style,
                prop,
                id,
                &resolved,
                parent_style,
                pre_author_normal_style.as_ref(),
                inline_important_start_style.as_ref().unwrap_or(root.style.as_ref()),
            );
        }
    }
    if !important_matched.is_empty() {
        let mut current_ua_important_layer: Option<u32> = None;
        let mut ua_important_layer_start_style = None;
        for &(sp, ri, _) in important_matched {
            if is_author_origin(sp) {
                continue;
            }
            let rule = &stylesheet.rules[ri];
            if current_ua_important_layer != Some(rule.layer_rank) {
                current_ua_important_layer = Some(rule.layer_rank);
                ua_important_layer_start_style = rule_plan::replay_snapshot(&style, needs_revert_snapshot);
            }
            for &(id, ref val) in &stylesheet.rules[ri].compiled_important {
                apply_css_value_with_cascade_context(
                    &mut style,
                    id,
                    val,
                    &local_vars,
                    parent_style,
                    None,
                    ua_important_layer_start_style.as_ref().unwrap_or(root.style.as_ref()),
                );
            }
        }
    }
    record_important_animated_properties(&mut style, stylesheet, important_matched,
        inline_decls.map(|(_, important)| important.iter().map(|(prop, _)| prop.as_str())));
    if let Some(started) = profile_rules_started {
        crate::profile::record(crate::profile::Phase::CascadeApplyRules, started.elapsed());
    }
    let profile_finalize_started = crate::profile::is_enabled().then(std::time::Instant::now);
    crate::set_if_changed!(style.text.color_scheme, scheme);
    // Capture href from attributes (non-standard CSS, but useful for our editor)
    if let Some(href) = root.attributes.get("href") {
        style.href = href.clone();
    }

    // css-viewport-1 §5: this element is cascaded in UNZOOMED space (the font
    // basis is divided by the parent's and root's zoom) and its lengths are
    // zoomed once, by `zoom::apply_effective_zoom` below (`css::zoom`).
    let parent_zoom = parent_style.map_or(1.0, super::zoom::effective);
    let zoom = super::zoom::begin(&mut style, parent_zoom);
    let is_root_element = root.tag.eq_ignore_ascii_case("html");
    if is_root_element { stylesheet.root_zoom.set(zoom); }
    let root_zoom = stylesheet.root_zoom.get();
    // Resolve relative font size to absolute Px for inheritance parity
    let parent_font_px = parent_style
        .map(|p| p.font_size_px(root_font_px, root_font_px) / parent_zoom)
        .unwrap_or(root_font_px);
    let root_font_px = if is_root_element { root_font_px } else { root_font_px / root_zoom };
    if parent_zoom != 1.0 && style.local_inherited_properties
        & super::property_defs::inherited_property_mask(properties::PropertyId::FontSize) == 0 {
        crate::set_if_changed!(style.font.font_size, CssLength::Px(parent_font_px));
    }
    let viewport_axes = ViewportAxes::from(style.text.writing_mode);
    let parent_lh_metrics = parent_line_height_metrics(stylesheet, parent_style, parent_font_px, parent_zoom,
        stylesheet.root_line_height.get(), line_height_units(&style));
    let inherited_math_depth = parent_style.map_or(0, |parent| parent.font.math_depth);
    if let Some(rule) = style.font.math_depth_specified.take() {
        style.font.math_depth = match rule {
            crate::types::MathDepthRule::AutoAdd => {
                if parent_style.is_some_and(|parent| parent.font.math_style == crate::types::MathStyle::Compact) {
                    inherited_math_depth.saturating_add(1)
                } else { inherited_math_depth }
            }
            crate::types::MathDepthRule::Add(delta) => inherited_math_depth.saturating_add(delta),
            crate::types::MathDepthRule::Absolute(depth) => depth,
        };
    }
    let font_px = if style.font.font_size_math {
        // MathML Core §4.5: when the inherited first available font has no
        // OpenType MATH table, the scale is 0.71 per math-depth step.
        let delta = style.font.math_depth.saturating_sub(inherited_math_depth);
        parent_font_px * 0.71_f32.powi(delta)
    } else {
        style.font.font_size.resolve_font_query_vp_in(
            parent_font_px, parent_font_px, root_font_px, vw, vh,
            share_cache.query_font.unwrap_or_default(), &parent_lh_metrics, viewport_axes,
        ).max(0.0)
    };
    style.font.font_size_math = false;
    // Keyword-derived sizes follow the family's default: 13px for a bare
    // `monospace` (so UA `pre`/`code` text is 13px), 16px otherwise.
    // A recorded multiple is trusted only while it still explains the px
    // value, so other writers of `font_size` fall back to ordinary sizes.
    let keyword_px = |keyword: f32, families: &str|
        keyword * if super::font::is_bare_monospace(families) { 13.0 } else { 16.0 };
    let parent_keyword = match parent_style {
        None => Some(1.0),
        Some(parent) => parent.font.font_size_keyword
            .filter(|&keyword| (keyword_px(keyword, &parent.font.font_family) - parent_font_px).abs() < 0.01),
    };
    let font_size_keyword = match (&style.font.font_size, style.font.font_size_keyword) {
        (CssLength::Px(px), Some(keyword)) if (keyword * 16.0 - px).abs() < 0.01 => Some(keyword),
        (CssLength::Px(px), Some(keyword)) if (px - parent_font_px).abs() < 0.01
            && parent_keyword == Some(keyword) => Some(keyword),
        (CssLength::Em(factor), None) => parent_keyword.map(|keyword| keyword * factor),
        (CssLength::Percent(percent), None) => parent_keyword.map(|keyword| keyword * percent / 100.0),
        _ => None,
    };
    crate::set_if_changed!(style.font.font_size_keyword, font_size_keyword);
    let font_px = style.font.font_size_keyword.map_or(font_px, |keyword| keyword_px(keyword, &style.font.font_family));
    // The one place font-size is zoomed; the zoom step skips it.
    crate::set_if_changed!(style.font.font_size, CssLength::Px(font_px * zoom));

    // If this is the root element (<html>), its computed font-size becomes the
    // new root font-size used for `rem` resolution in all descendants.
    // e.g. `html { font-size: 62.5% }` → 1rem = 10px instead of 16px.
    let root_font_px = if root.tag.eq_ignore_ascii_case("html") {
        font_px
    } else {
        root_font_px
    };

    absolutize_line_height(stylesheet, &mut style, font_px, root_font_px, vw, vh,
        share_cache.query_font.unwrap_or_default(), &parent_lh_metrics);
    if root.tag.eq_ignore_ascii_case("html") {
        stylesheet.root_line_height.set(Some(root_line_height_basis(stylesheet, &style, font_px)));
    }
    // `rlh` in owner contexts (border-spacing, paint, decoration thickness).
    let _owner_root_line_height =
        crate::layout::inline_layout::OwnerRootLineHeight::install(stylesheet.root_line_height.get());
    let mut integer_query = share_cache.query_font.unwrap_or_default();
    integer_query.fallback_vertical = style.text.writing_mode != WritingMode::HorizontalTB;
    super::apply::finalize_calculated_scalars(
        &mut style, font_px, root_font_px, vw, vh, integer_query,
    );
    let device_pixel_ratio = stylesheet.device_pixel_ratio();
    for (state, font_override) in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().zip(state_font_overrides) {
        let Some(state) = state else { continue; };
        super::calc::bind_computed_viewport_axes(state);
        if !matches!(state.font.line_height, CssLength::Em(_) | CssLength::Auto | CssLength::Px(_)) {
            let state_font = if !font_override { font_px } else {
                state.font.font_size.resolve_font_query_vp_in(parent_font_px, parent_font_px, root_font_px,
                    vw, vh, integer_query, &parent_lh_metrics, ViewportAxes::from(state.text.writing_mode)).max(0.0)
            };
            absolutize_line_height(stylesheet, state, state_font, root_font_px, vw, vh, integer_query, &parent_lh_metrics);
        }
        if state.rare().calculated_opacity.is_none()
            && state.rare().fill_stroke.is_none()
            && !super::table_spacing::needs_binding(state)
            && !super::decoration_thickness::needs_binding(state)
            && !super::property_defs::decoration_thickness_needs_computation(state)
            && (matches!(state.rare().text_stroke_width, CssLength::Zero)
                || matches!(&state.rare().text_stroke_width, CssLength::Px(value) if *value >= 0.0)) { continue; }
        let mut state_query = integer_query;
        state_query.fallback_vertical = state.text.writing_mode != WritingMode::HorizontalTB;
        let state_font = if !font_override { font_px } else {
            state.font.font_size.resolve_query_vp_in(parent_font_px, parent_font_px,
            if root.tag.eq_ignore_ascii_case("html") { ComputedStyle::INITIAL_FONT_SIZE_PX }
            else { root_font_px }, vw, vh, state_query, ViewportAxes::from(state.text.writing_mode)).max(0.0)
        };
        let state_root_font = if root.tag.eq_ignore_ascii_case("html") { state_font } else { root_font_px };
        super::apply::finalize_calculated_scalars(
            state, state_font, state_root_font, vw, vh, state_query,
        );
        let state_axes = ViewportAxes::from(state.text.writing_mode);
        super::property_defs::finalize_decoration_thickness(state, &|length| {
            length.resolve_query_vp_in(state_font, 0.0, state_root_font,
                vw, vh, state_query, state_axes)
        });
        super::property_defs::finalize_decoration_inset(state, &|length| {
            length.resolve_query_vp_in(state_font, 0.0, state_root_font,
                vw, vh, state_query, state_axes)
        });
        super::text_stroke::finalize(state, &|length| {
            length.resolve_query_vp_in(state_font, 0.0, state_root_font,
                vw, vh, state_query, state_axes)
        });
        super::fill_stroke::bind_owner_context(state, state_font, state_root_font, [vw, vh], state_query);
        super::table_spacing::bind_owner_context(state, state_font, state_root_font, [vw, vh], state_query);
        super::decoration_thickness::bind_owner_context(state, state_font, state_root_font, [vw, vh], state_query);
    }
    super::property_defs::finalize_inset_em(&mut style, font_px);
    // `lh` in `tab-size` is the element's own line height (css-values-4
    // §6.1.1), through the same basis every `lh` consumer uses.
    let tab_lh_metrics = own_line_height_metrics_for_tab_size(stylesheet, &style, font_px, parent_zoom);
    super::property_defs::finalize_tab_size(&mut style, &|length| {
        length.resolve_font_query_vp_in(font_px, 0.0, root_font_px, vw, vh,
            QueryContainerSizes::default(), &tab_lh_metrics, viewport_axes)
    });
    super::property_defs::finalize_underline_offset(&mut style, &|length| {
        length.resolve_vp_in(font_px, 0.0, root_font_px, vw, vh, viewport_axes)
    });
    super::property_defs::finalize_decoration_inset(&mut style, &|length| {
        length.resolve_query_vp_in(font_px, 0.0, root_font_px, vw, vh, integer_query, viewport_axes)
    });
    super::property_defs::finalize_decoration_thickness(&mut style, &|length| {
        length.resolve_query_vp_in(font_px, 0.0, root_font_px, vw, vh, integer_query, viewport_axes)
    });
    super::text_stroke::finalize(&mut style, &|length| {
        length.resolve_query_vp_in(font_px, 0.0, root_font_px, vw, vh, integer_query, viewport_axes)
    });
    super::fill_stroke::bind_owner_context(&mut style, font_px, root_font_px, [vw, vh], integer_query);
    super::table_spacing::bind_owner_context(&mut style, font_px, root_font_px, [vw, vh], integer_query);
    super::decoration_thickness::bind_owner_context(&mut style, font_px, root_font_px, [vw, vh], integer_query);
    super::svg_stroke::finalize(&mut style, &|length| {
        length.resolve_vp_in(font_px, 0.0, root_font_px, vw, vh, viewport_axes)
    });
    super::svg_props::finalize_path_length(&mut style, &|length| {
        length.resolve_query_vp_in(font_px, 0.0, root_font_px, vw, vh, integer_query, viewport_axes)
    });

    // Preserve list_index: set by the HTML parser (ol counter), not by CSS.
    // The fresh ComputedStyle defaults list_index=0, so carry the old value forward.
    style.list_index = root.style.list_index;
    // Preserve the resolved custom-property scope on computed style. Paint-time
    // consumers such as inline SVG need these inherited variables after cascade.
    style.custom_props = local_vars_owned
        .as_ref()
        .cloned()
        .or_else(|| registered_scope.clone())
        .or_else(|| parent_style.map(|parent| parent.custom_props.clone()))
        .unwrap_or_else(|| std::sync::Arc::new(inherited_vars.clone()));
    let local_vars = local_vars_owned.as_deref().unwrap_or(inherited_vars);
    finalize_display(&mut style, &root.tag, rule_plan.has_explicit_display, parent_style);
    if let Some(parent) = parent_style {
        blockify_for_parent(parent, &mut style);
    }
    // An opted-out element inherits the unforced color (forced colors mode).
    super::forced_colors::restore_unforced_color(&mut style, parent_style);
    // `currentColor` resolves against this element's own `color`, which is only
    // final now — css-color-4 §6.2.
    crate::css::finalize_current_color(&mut style);
    // State variants were cloned before finalization. In particular, painting
    // a newly visited link must not expose the shorthand's unresolved black
    // border placeholder while the ordinary computed style has the right ink.
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten()
    {
        crate::css::finalize_current_color(state);
        finalize_box_display(state, parent_style);
        if let Some(parent) = parent_style {
            blockify_for_parent(parent, &mut **state);
        }
        super::box_alignment::finalize(state, parent_style);
    }
    // Filter lengths and currentColor depend on the final element context.
    // Keep the computed text too: explicit inheritance copies computed values.
    crate::css::finalize_filter_values(&mut style, &|length| {
        length.resolve_vp_in(font_px, 0.0, root_font_px, vw, vh, viewport_axes)
    });
    crate::css::shadow::finalize_box_shadows(&mut style, &|length| {
        length.resolve_vp_in(font_px, 0.0, root_font_px, vw, vh, viewport_axes)
    });
    crate::css::shadow::finalize_text_shadows(&mut style, &|length| {
        length.resolve_vp_in(font_px, 0.0, root_font_px, vw, vh, viewport_axes)
    });
    super::forced_colors::force_colors(&mut style, root, parent_style);
    // Flow-relative box properties map onto physical sides using the FINAL
    // `direction` and `writing-mode` — css-logical-1 §4.
    crate::css::finalize_logical(&mut style);
    adjust_themed_toggle_style(&mut style, root);
    let devolved = devolvable_widget(root) && {
        // Cascade order: author rules, inline style, then the same for
        // `!important` declarations.
        let (rules_normal, rules_important) = rule_plan.author_appearance_effect;
        let (inline_normal, inline_important) = inline_decls.map_or((None, None),
            |(normal, important)| (appearance_disabling_effect(normal), appearance_disabling_effect(important)));
        inline_important.or(rules_important).or(inline_normal).or(rules_normal).unwrap_or(false)
    };
    style.appearance_devolved = devolved && style.appearance != "none";
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten()
    {
        adjust_themed_toggle_style(state, root);
        state.appearance_devolved = devolved && state.appearance != "none";
    }
    super::box_alignment::finalize(&mut style, parent_style);
    super::calc::bind_computed_viewport_axes(&mut style);
    // Zoom, then snap line widths to device pixels in zoomed space.
    super::zoom::apply_effective_zoom(&mut style, parent_zoom, root_zoom);
    let (zoomed_font_px, zoomed_root_font_px) = (font_px * zoom, root_font_px * root_zoom);
    super::apply::snap_line_widths(&mut style, device_pixel_ratio, &|length| {
        length.resolve_vp_in(zoomed_font_px, 0.0, zoomed_root_font_px, vw, vh, viewport_axes)
    });
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten() {
        let state_zoom = super::zoom::begin(state, parent_zoom);
        super::zoom::apply_effective_zoom(state, parent_zoom, root_zoom);
        let snap_axes = ViewportAxes::from(state.text.writing_mode);
        super::apply::snap_line_widths(state, device_pixel_ratio, &|length| {
            length.resolve_vp_in(font_px * state_zoom, 0.0, zoomed_root_font_px, vw, vh, snap_axes)
        });
    }
    super::zoom::clear_inherited_resets();
    crate::css::finalize_overflow_axes(&mut style);
    style.prepare_shaping_font_features();
    // ⛔ MOVED, not cloned. This was a full 2.3 KB `ComputedStyle` copy per
    // element — and it kept the local alive across the recursive call below,
    // where it is the single biggest thing in the stack frame.
    //
    // ⛔ NOT interned. Giving byte-identical styles the same `Arc` was built
    // and MEASURED: it took demo.html from 1,099 distinct styles to 979 (11%)
    // and more than doubled cascade+layout time, 2.46 s to 5.80 s. The
    // `arenaplan.md` 5-12x figure is a measurement artifact — that plan's own
    // footnote says the serializer it counted with "emits a subset of
    // properties, so styles differing in an unserialized property collide".
    // Compared losslessly the styles on a real page are nearly all distinct.
    // `style` carries no pseudo-element styles yet; they are published below.
    // A previous style that has any cannot equal it, so skip the comparison.
    let previous = root.style.as_ref();
    let previous_has_pseudo = [&previous.before_style, &previous.after_style,
        &previous.selection_style, &previous.placeholder_style, &previous.marker_style,
        &previous.backdrop_style, &previous.file_selector_button_style,
        &previous.details_content_style, &previous.spelling_error_style,
        &previous.grammar_error_style, &previous.first_line_style, &previous.first_letter_style]
        .into_iter().any(Option::is_some);
    let retained_scope = if previous_has_pseudo || root.style.as_ref() != &style {
        root.style = std::sync::Arc::new(style);
        None
    } else {
        // Equality already proved the canonical scope contents. Keep forwarding
        // the published owner when an equal style retains its previous Arc.
        let canonical_scope = local_vars_owned.as_ref().or(registered_scope.as_ref())
            .or_else(|| parent_style.and_then(|parent|
                std::ptr::eq(parent.custom_props.as_ref(), inherited_vars)
                    .then_some(&parent.custom_props)));
        canonical_scope.is_some_and(|scope|
            !std::sync::Arc::ptr_eq(scope, &root.style.custom_props))
            .then(|| root.style.custom_props.clone())
    };
    #[cfg(test)]
    let retained_scope = retained_scope
        .filter(|_| !custom_scope_noop_tests::root_publication_disabled());
    // Store matched CSS rules for inspector (only when enabled).
    if stylesheet.inspect_mode {
        root.matched_rules.clear();
        for &(sp, ri, _) in matched {
            let rule = &stylesheet.rules[ri];
            root.matched_rules.push(crate::types::MatchedRule {
                selector: rule.original_selector.clone(),
                declarations: rule
                    .declarations
                    .iter()
                    .map(|(k, v)| (k.clone(), resolve_var_references(v, &local_vars)))
                    .collect(),
                specificity: sp,
                source: if ri < 50 {
                    "ua".to_string()
                } else {
                    rule.media_condition.label()
                },
                layer: rule.layer.clone(),
                layer_rank: rule.layer_rank,
            });
        }
    }
    // <form> inside table elements: browsers treat it as transparent (display:contents)
    // so it doesn't break table row grouping. Check if any ancestor is a table element.
    if root.tag == "form" {
        let in_table = ancestors
            .iter()
            .any(|a| matches!(a.tag.as_str(), "table" | "thead" | "tbody" | "tfoot" | "tr"));
        if in_table {
            std::sync::Arc::make_mut(&mut root.style).box_.display = Display::Contents;
        }
    }

    // Build full ComputedStyle for ::before / ::after pseudo-elements.
    // Each inherits from the element's computed style, then has its own declarations applied.
    // ── CSS counters: reset, increment, then resolve counter() in content ──
    // Element-created instances live through following siblings. Descendant
    // instances are removed when this element's child scope finishes.
    if let Some(started) = profile_style_started {
        crate::profile::record(crate::profile::Phase::CascadeApplyStyle, started.elapsed());
    }
    if let Some(started) = profile_finalize_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyFinalize,
            started.elapsed(),
        );
    }
    let profile_counters_started = crate::profile::is_enabled().then(std::time::Instant::now);
    let document_order = evaluation == CascadeEvaluation::DocumentOrder;
    if document_order { counters.apply_element(&root.style); }
    if document_order && root.style.is_list_item() {
        if let Some(value) = counters
            .values
            .get("list-item")
            .and_then(|stack| stack.last())
            .copied()
        {
            std::sync::Arc::make_mut(&mut root.style).list_index = value;
        }
        let marker = resolve_list_style_marker_parts(stylesheet, &root.style, root.style.list_index, &mut counters.styles);
        publish_counter_marker(&mut root.style, marker);
    }

    let counter_containment = generated_content_has_style_containment(root);
    if document_order {
        counters.enter_children();
        if counter_containment { counters.enter_containment(); }
    }

    let mut pseudo_query = share_cache.pseudo_query_font.or(share_cache.query_font).unwrap_or_default();
    pseudo_query.fallback_vertical = root.style.text.writing_mode != WritingMode::HorizontalTB;
    let pseudo_registration_context = PseudoRegistrationContext {
        registrations: &stylesheet.registered_properties,
        values: super::registered_properties::RegisteredValueContext {
            font: font_px, root_font: root_font_px, width: vw, height: vh,
            query: pseudo_query, color: root.style.text.color,
            axes: ViewportAxes::from(root.style.text.writing_mode),
        },
    };
    // A `::before::marker`/`::after::marker` is a `::marker` too: the UA
    // sheet's universal `::marker` rule reaches it, cascaded with the nested
    // author rules by origin and specificity (`ua_universal_marker_rules`).
    // An author `li::marker` does not: its compound attaches to the
    // originating `li` (Selectors 4 §3.6), not to `li::before`.
    let ua_marker = ua_universal_marker_rules(&marker_matched, &stylesheet.rules);
    let mut before_marker_matched = take_nested_marker_rules(&mut before_matched, &stylesheet.rules);
    let mut after_marker_matched = take_nested_marker_rules(&mut after_matched, &stylesheet.rules);
    for nested in [&mut before_marker_matched, &mut after_marker_matched] {
        if !ua_marker.is_empty() { nested.splice(0..0, ua_marker.iter().copied()); }
    }
    if let Some((Some(txt), mut ps)) = build_generated_pseudo_style_cached(
        &mut before_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        &pseudo_registration_context,
        share_cache,
    ) {
        if document_order {
            counters.apply_element(&ps);
            number_pseudo_list_item(&mut ps, stylesheet, counters);
            let resolved_content = resolve_generated_content_with_resolver(
                &txt, &root.attributes, &mut ps, &counters.values, stylesheet, &mut counters.styles);
            std::sync::Arc::make_mut(&mut root.style).before_content = resolved_content;
        } else if let Some(content) = prepare_candidate_generated_content(&txt, &root.attributes, &mut ps) {
            std::sync::Arc::make_mut(&mut root.style).before_content = content;
        }
        apply_nested_marker_style(&mut ps, &mut before_marker_matched, &local_vars, &root.attributes,
            stylesheet, &pseudo_registration_context, share_cache, document_order.then_some(&mut *counters));
        std::sync::Arc::make_mut(&mut root.style).before_style = Some(std::sync::Arc::from(ps));
    }
    let mut pending_after = None;
    if let Some((Some(txt), mut ps)) = build_generated_pseudo_style_cached(
        &mut after_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        &pseudo_registration_context,
        share_cache,
    ) {
        apply_nested_marker_style(&mut ps, &mut after_marker_matched, &local_vars, &root.attributes,
            stylesheet, &pseudo_registration_context, share_cache, document_order.then_some(&mut *counters));
        if document_order { pending_after = Some(txt); }
        else if let Some(content) = prepare_candidate_generated_content(&txt, &root.attributes, &mut ps) {
            std::sync::Arc::make_mut(&mut root.style).after_content = content;
        }
        std::sync::Arc::make_mut(&mut root.style).after_style = Some(std::sync::Arc::from(ps));
    }
    #[cfg(test)]
    if match_funnel::WITHOUT_SELECTION.load(std::sync::atomic::Ordering::Relaxed) { selection_matched.clear(); }
    // css-pseudo-4 §3.5 highlight inheritance: `::selection` inherits from
    // the parent element's `::selection`, not from its originating element.
    let mut parent_selection = parent_style.and_then(|parent| parent.selection_style.clone());
    // Taken whole across a zoom boundary, it moves to this element's zoom.
    if zoom != parent_zoom { parent_selection = parent_selection.map(|style| super::zoom::rezoomed(style, zoom)); }
    // The visited variant's highlights cascade the ordinary rules and the
    // `:visited` ones together (built after the element's own, below).
    // selectors-4 §9.1: `a:link::selection` is not the visited variant's.
    let link_sensitive_selection = |entry: &(u32, usize, Option<u32>)| stylesheet.rules[entry.1].selectors.iter()
        .any(|sel| sel.has_link || sel.has_visited);
    // An element inside a link rolls `a:link span::selection` back too.
    let unvisited_selection = selection_matched.iter().any(|entry| link_sensitive_selection(entry)
            && !visited_selection_matched.contains(entry))
        && in_link;
    // css-pseudo-4 §3.5 in the visited variant: an element whose parent's
    // variant has a `::selection` of its own inherits that one.
    let parent_visited_selection = root.is_element().then(|| visited_parent_selection(parent_style)).flatten();
    let visited_selection_source = (!visited_selection_matched.is_empty() || unvisited_selection
        || parent_visited_selection.is_some()).then(|| {
        let mut all: Vec<_> = selection_matched.iter()
            .filter(|entry| !link_sensitive_selection(entry) || visited_selection_matched.contains(entry))
            .copied().collect();
        all.extend(visited_selection_matched.iter().copied());
        all.sort_by_key(|entry| entry.1);
        all.dedup();
        all
    });
    // `::highlight(name)` rules share the bucket; take them out by name.
    let highlight_groups = highlight::split(&mut selection_matched, &stylesheet.rules);
    let shared_selection = (!stylesheet.unshared_selections).then(|| highlight::SharedSelectionKey::admit(
        &selection_matched, &stylesheet.rules, &root.style, local_vars, parent_selection.as_ref(), [font_px, root_font_px, vw, vh]))
        .flatten().map(|key| (key.hash(), key));
    let shared_hit = shared_selection.as_ref().and_then(|(hash, key)| share_cache.selection_styles.get(hash)
        .and_then(|entries| entries.iter().find(|(known, _)| known.same(key)))
        .map(|(_, style)| style.clone()));
    let selection_declared = highlight::declared(&selection_matched, &stylesheet.rules);
    let mut inherited_selection = None;
    let mut pending_shared_selection = None;
    if let Some(style) = shared_hit {
        // Final already; published after the pseudo finalization below.
        selection_matched.clear();
        inherited_selection = Some(style);
    } else if let Some((_, mut ps)) = build_prepared_pseudo_style_cached(
        &mut selection_matched,
        &highlight::base(&root.style, parent_selection.as_deref()),
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        highlight::finish(&mut ps, parent_selection.as_deref(), selection_declared);
        if shared_selection.is_some() { ps.rare_mut().highlight_shared = true; }
        pending_shared_selection = shared_selection;
        std::sync::Arc::make_mut(&mut root.style).selection_style = Some(std::sync::Arc::from(ps));
    } else if parent_selection.is_some() {
        // Shared, and published after the pseudo finalization below so the
        // parent's already-final style is not copied per element.
        inherited_selection = parent_selection.clone();
    }
    // Custom highlights (CSS Custom Highlight API §3.2) inherit the same way.
    // `::highlight(*)` (tentative) is the base a named highlight's own rules
    // cascade over: it is computed first, a named declaration beats it
    // whatever the order or specificity, and a named highlight without a
    // parent one inherits its colours from it (WPT
    // `custom-highlight-universal-*`).
    let mut parent_highlights = parent_style.and_then(|parent| parent.rare().highlight_styles.clone());
    // Taken whole across a zoom boundary, they move to this element's zoom.
    if zoom != parent_zoom { parent_highlights = super::zoom::rezoomed_highlights(parent_highlights, zoom); }
    let custom_highlights = if highlight_groups.is_empty() {
        parent_highlights
    } else {
        let universal = highlight::universal();
        let mut names: Vec<u32> = parent_highlights.iter().flat_map(|list| list.iter().map(|(name, _)| *name)).collect();
        for (name, _) in &highlight_groups {
            if !names.contains(name) { names.push(*name); }
        }
        if let Some(index) = names.iter().position(|&name| name == universal) && index != 0 {
            names.remove(index);
            names.insert(0, universal);
        }
        let mut groups = highlight_groups;
        let universal_group = groups.iter().find(|(known, _)| *known == universal).map(|(_, group)| group.clone());
        let mut styles: Vec<(u32, std::sync::Arc<ComputedStyle>)> = Vec::with_capacity(names.len());
        for name in names {
            let parent_highlight = parent_highlights.iter().flat_map(|list| list.iter())
                .find(|(known, _)| *known == name).map(|(_, style)| style.clone());
            if let Some((_, group)) = groups.iter_mut().find(|(known, _)| *known == name) {
                let declared = highlight::declared(group, &stylesheet.rules);
                let universal_style = if name == universal { None } else {
                    styles.iter().find(|(known, _)| *known == universal).map(|(_, style)| style.clone())
                };
                let mut inherit_from = parent_highlight.clone().or(universal_style);
                // Over inherited named colours, the element's own universal
                // rules apply again, as the style the named ones inherit from.
                if name != universal && parent_highlight.is_some() && let Some(universal_group) = &universal_group {
                    let mut again = universal_group.clone();
                    let base = highlight::base(&root.style, inherit_from.as_deref());
                    if let Some((_, mut over)) = build_prepared_pseudo_style_cached(&mut again, &base, &local_vars,
                        &root.attributes, &stylesheet.rules, false, &pseudo_registration_context, share_cache)
                    {
                        highlight::finish_custom(&mut over, inherit_from.as_deref(),
                            highlight::declared(universal_group, &stylesheet.rules), None);
                        inherit_from = Some(std::sync::Arc::from(over));
                    }
                }
                let base = highlight::base(&root.style, inherit_from.as_deref());
                if let Some((_, mut ps)) = build_prepared_pseudo_style_cached(group, &base, &local_vars,
                    &root.attributes, &stylesheet.rules, false, &pseudo_registration_context, share_cache)
                {
                    highlight::finish_custom(&mut ps, inherit_from.as_deref(), declared,
                        highlight::ua_colors(name));
                    // Its logical viewport units bind to the originating
                    // element's axes, as the other pseudo styles' do below
                    // (WPT css-highlight-api `custom-highlight-logical-metrics-002`).
                    if root.style.rare().viewport_style_axes & 4 != 0 {
                        ps.rare_mut().viewport_style_axes |= 4;
                        super::calc::bind_computed_viewport_axes(&mut ps);
                    }
                    // css-viewport-1 §5: a highlight style built for this
                    // element zooms like its other pseudos; one taken from
                    // the parent highlight keeps its own (`css::zoom`).
                    super::zoom::begin(&mut ps, zoom);
                    super::zoom::apply_effective_zoom(&mut ps, zoom, root_zoom);
                    styles.push((name, std::sync::Arc::from(ps)));
                    continue;
                }
            }
            if let Some(style) = parent_highlight { styles.push((name, style)); }
        }
        (!styles.is_empty()).then(|| std::sync::Arc::from(styles))
    };
    if custom_highlights.is_some() || root.style.rare().highlight_styles.is_some() {
        std::sync::Arc::make_mut(&mut root.style).rare_mut().highlight_styles = custom_highlights;
    }
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut placeholder_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).placeholder_style = Some(std::sync::Arc::from(ps));
    }
    // Marker paint needs normal/none/empty source identity. Materialized
    // before/after boxes instead use resolved text and content_template.
    if root.style.is_list_item() && let Some((txt, mut ps)) = build_prepared_pseudo_style_cached(
        &mut marker_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        true,
        &pseudo_registration_context,
        share_cache,
    ) {
        if let Some(txt) = txt {
            // `quotes` applies to `::marker` (CSSWG resolution on
            // csswg-drafts#5265, WPT css-lists `marker-quotes`); it inherits
            // from the originating element unless a marker rule sets it.
            if document_order {
                let resolved_content = resolve_generated_content_with_resolver(
                    &txt, &root.attributes, &mut ps, &counters.values, stylesheet, &mut counters.styles);
                std::sync::Arc::make_mut(&mut root.style).marker_content = resolved_content;
            } else if let Some(content) = prepare_candidate_generated_content(&txt, &root.attributes, &mut ps) {
                std::sync::Arc::make_mut(&mut root.style).marker_content = content;
            }
        }
        force_marker_computed_values(&root.style, &mut ps);
        std::sync::Arc::make_mut(&mut root.style).marker_style = Some(std::sync::Arc::from(ps));
    }
    if root.top_layer_kind.is_none() && !stylesheet.eager_backdrops { backdrop_matched.clear(); }
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut backdrop_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).backdrop_style = Some(std::sync::Arc::from(ps));
    }
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut file_selector_button_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).file_selector_button_style = Some(std::sync::Arc::from(ps));
    }
    let mut details_content_nested = take_details_content_nested_rules(&mut details_content_matched, &stylesheet.rules);
    if let Some((_, mut ps)) = build_prepared_pseudo_style_cached(
        &mut details_content_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        apply_details_content_nested_styles(&mut ps, &mut details_content_nested, &local_vars, &root.attributes,
            stylesheet, &pseudo_registration_context, share_cache);
        std::sync::Arc::make_mut(&mut root.style).details_content_style = Some(std::sync::Arc::from(ps));
    }
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut spelling_error_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).spelling_error_style = Some(std::sync::Arc::from(ps));
    }
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut grammar_error_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).grammar_error_style = Some(std::sync::Arc::from(ps));
    }
    // css-pseudo-4 §3.1: `::first-line` applies to block containers; a ruby
    // container or annotation is not one, whatever box it lays out as (WPT
    // css-ruby `pseudo-first-line`: `rt::first-line` colours nothing).
    if !matches!(root.style.box_.display, Display::Ruby | Display::RubyText)
        && let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut first_line_matched,
        &root.style,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).first_line_style = Some(std::sync::Arc::from(ps));
    }
    // css-pseudo-4 §3.2: a letter taken from a leading inline `::before`
    // is that pseudo-element's child, so `::first-letter` inherits from it
    // (WPT CSS2 `before-first-letter-selector-001`: the letter keeps the
    // `::before` colour).
    let letter_parent = root.style.before_style.clone()
        .filter(|before| !root.style.before_content.trim().is_empty()
            && before.box_.display == Display::Inline && before.box_.float == Float::None
            && matches!(before.box_.position, Position::Static | Position::Relative))
        // css-pseudo-4 §3.1.1: otherwise the letter sits in the first line,
        // so it inherits from `::first-line` (WPT details-pseudo-elements-005).
        .or_else(|| root.style.first_line_style.clone())
        .unwrap_or_else(|| root.style.clone());
    if let Some((_, ps)) = build_prepared_pseudo_style_cached(
        &mut first_letter_matched,
        &letter_parent,
        &local_vars,
        &root.attributes,
        &stylesheet.rules,
        false,
        &pseudo_registration_context,
        share_cache,
    ) {
        std::sync::Arc::make_mut(&mut root.style).first_letter_style = Some(std::sync::Arc::from(ps));
    }

    if !document_order {
        retain_candidate_used_content(std::sync::Arc::make_mut(&mut root.style), &previous_style);
    }

    // Ordinary elements retain their content value. Text/quote lists are used
    // only by pseudo-elements; image replacement consumes the image source.

    if [
        &root.style.before_style, &root.style.after_style,
        &root.style.selection_style, &root.style.placeholder_style,
        &root.style.marker_style, &root.style.backdrop_style,
        &root.style.file_selector_button_style, &root.style.details_content_style,
        &root.style.spelling_error_style, &root.style.grammar_error_style,
        &root.style.first_line_style, &root.style.first_letter_style,
    ].iter().any(|pseudo| pseudo.is_some()) {
        let style = std::sync::Arc::make_mut(&mut root.style);
        let forced_element_color = style.text.color;
        let logical_viewport_source = style.rare().viewport_style_axes & 4;
        let pseudo_units = [
            &style.before_style, &style.after_style, &style.selection_style, &style.placeholder_style,
            &style.marker_style, &style.backdrop_style, &style.file_selector_button_style,
            &style.details_content_style, &style.spelling_error_style, &style.grammar_error_style,
            &style.first_line_style, &style.first_letter_style,
        ].into_iter().flatten().fold((false, false), |(lh, rlh), pseudo| {
            let (pseudo_lh, pseudo_rlh) = line_height_units(pseudo);
            (lh || pseudo_lh, rlh || pseudo_rlh)
        });
        let element_lh_metrics = parent_line_height_metrics(stylesheet, Some(&*style), font_px, zoom,
            stylesheet.root_line_height.get(), pseudo_units);
        // Pseudo styles inherit before the element's font is final; a length
        // line-height they copied still inherits as px (CSS 2 §10.8.1).
        let element_line_height = style.font.line_height.clone();
        let inherited_line_height = element_line_height.inherited_line_height(font_px);
        let line_height_mask = super::property_defs::inherited_property_mask(properties::PropertyId::LineHeight);
        let font_size_mask = super::property_defs::inherited_property_mask(properties::PropertyId::FontSize);
        let mut pseudo_viewport_axes = 0;
        for pseudo in [
            &mut style.before_style,
            &mut style.after_style,
            &mut style.selection_style,
            &mut style.placeholder_style,
            &mut style.marker_style,
            &mut style.backdrop_style,
            &mut style.file_selector_button_style,
            &mut style.details_content_style,
            &mut style.spelling_error_style,
            &mut style.grammar_error_style,
            &mut style.first_line_style,
            &mut style.first_letter_style,
        ]
        .into_iter()
        .flatten()
        {
            let pseudo = std::sync::Arc::make_mut(pseudo);
            if let Some(inherited) = &inherited_line_height
                && pseudo.local_inherited_properties & line_height_mask == 0
                && pseudo.font.line_height == element_line_height
            {
                pseudo.font.line_height = inherited.clone();
            }
            if logical_viewport_source != 0 { pseudo.rare_mut().viewport_style_axes |= logical_viewport_source; }
            pseudo_viewport_axes |= pseudo.rare().viewport_style_axes;
            let viewport_axes = ViewportAxes::from(pseudo.text.writing_mode);
            let pseudo_font = if let Some(mut query) =
                share_cache.pseudo_query_font.or(share_cache.query_font)
            {
                query.fallback_vertical = pseudo.text.writing_mode != WritingMode::HorizontalTB;
                pseudo.font.font_size.resolve_font_query_vp_in(font_px, font_px, root_font_px, vw, vh, query,
                    &element_lh_metrics, viewport_axes)
            } else {
                pseudo.font.font_size.resolve_font_query_vp_in(font_px, font_px, root_font_px, vw, vh,
                    QueryContainerSizes::default(), &element_lh_metrics, viewport_axes)
            };
            // Zoomed pseudo styles inherit the element's unzoomed font (`css::zoom`).
            let pseudo_font = if (zoom != 1.0 || parent_zoom != 1.0)
                && pseudo.local_inherited_properties & font_size_mask == 0 { font_px } else { pseudo_font };
            let pseudo_zoom = super::zoom::begin(pseudo, zoom);
            crate::set_if_changed!(pseudo.font.font_size, CssLength::Px(pseudo_font.max(0.0) * pseudo_zoom));
            let mut integer_query = share_cache.pseudo_query_font
                .or(share_cache.query_font).unwrap_or_default();
            integer_query.fallback_vertical = pseudo.text.writing_mode != WritingMode::HorizontalTB;
            absolutize_line_height(stylesheet, pseudo, pseudo_font.max(0.0), root_font_px, vw, vh, integer_query,
                &element_lh_metrics);
            super::apply::finalize_calculated_scalars(
                pseudo, pseudo_font.max(0.0), root_font_px, vw, vh, integer_query,
            );
            crate::css::finalize_filter_values(pseudo, &|length| {
                length.resolve_vp_in(pseudo_font, 0.0, root_font_px, vw, vh, viewport_axes)
            });
            crate::css::shadow::finalize_box_shadows(pseudo, &|length| {
                length.resolve_vp_in(pseudo_font, 0.0, root_font_px, vw, vh, viewport_axes)
            });
            crate::css::shadow::finalize_text_shadows(pseudo, &|length| {
                length.resolve_vp_in(pseudo_font, 0.0, root_font_px, vw, vh, viewport_axes)
            });
            super::forced_colors::force_pseudo_colors(pseudo, forced_element_color, false);
            let tab_lh_metrics = own_line_height_metrics_for_tab_size(stylesheet, pseudo, pseudo_font.max(0.0), zoom);
            super::property_defs::finalize_tab_size(pseudo, &|length| {
                length.resolve_font_query_vp_in(pseudo_font, 0.0, root_font_px, vw, vh,
                    QueryContainerSizes::default(), &tab_lh_metrics, viewport_axes)
            });
            super::property_defs::finalize_underline_offset(pseudo, &|length| {
                length.resolve_vp_in(pseudo_font, 0.0, root_font_px, vw, vh, viewport_axes)
            });
            super::property_defs::finalize_decoration_inset(pseudo, &|length| {
                length.resolve_query_vp_in(pseudo_font, 0.0, root_font_px, vw, vh, integer_query, viewport_axes)
            });
            super::property_defs::finalize_decoration_thickness(pseudo, &|length| {
                length.resolve_query_vp_in(pseudo_font, 0.0, root_font_px,
                    vw, vh, integer_query, viewport_axes)
            });
            super::text_stroke::finalize(pseudo, &|length| {
                length.resolve_query_vp_in(pseudo_font, 0.0, root_font_px,
                    vw, vh, integer_query, viewport_axes)
            });
            super::fill_stroke::bind_owner_context(pseudo, pseudo_font.max(0.0), root_font_px,
                [vw, vh], integer_query);
            super::table_spacing::bind_owner_context(pseudo, pseudo_font.max(0.0), root_font_px,
                [vw, vh], integer_query);
            super::decoration_thickness::bind_owner_context(pseudo, pseudo_font.max(0.0), root_font_px,
                [vw, vh], integer_query);
            super::calc::bind_computed_viewport_axes(pseudo);
            super::zoom::apply_effective_zoom(pseudo, zoom, root_zoom);
            super::apply::snap_line_widths(pseudo, stylesheet.device_pixel_ratio(), &|length| {
                length.resolve_vp_in(pseudo_font * pseudo_zoom, 0.0, root_font_px * root_zoom, vw, vh, viewport_axes)
            });
        }
        if let Some(selection) = style.selection_style.as_mut() {
            super::forced_colors::force_pseudo_colors(std::sync::Arc::make_mut(selection),
                forced_element_color, true);
        }
        if pseudo_viewport_axes != 0 { style.rare_mut().viewport_style_axes |= pseudo_viewport_axes; }
    }
    if let Some(selection) = inherited_selection {
        std::sync::Arc::make_mut(&mut root.style).selection_style = Some(selection);
    }
    // selectors-4 §9.1: `:visited` highlight rules cascade, with the
    // ordinary ones, into the visited variant's `::selection` and custom
    // highlights (the variant is the element's style when no `:visited`
    // rule styled the element itself).
    if let Some(mut visited_all) = visited_selection_source {
        let visited_groups = highlight::split(&mut visited_all, &stylesheet.rules);
        let snapshot = (*root.style).clone();
        let mut variant = std::sync::Arc::make_mut(&mut root.style).visited_style.take()
            .unwrap_or_else(|| {
                let mut variant = Box::new(snapshot);
                variant.hover_style = None;
                variant.active_style = None;
                variant.visited_style = None;
                variant
            });
        let visited_parent = parent_visited_selection.or_else(|| parent_selection.clone());
        let declared = highlight::declared(&visited_all, &stylesheet.rules);
        if let Some((_, mut ps)) = build_prepared_pseudo_style_cached(
            &mut visited_all,
            &highlight::base(&root.style, visited_parent.as_deref()),
            &local_vars,
            &root.attributes,
            &stylesheet.rules,
            false,
            &pseudo_registration_context,
            share_cache,
        ) {
            highlight::finish(&mut ps, visited_parent.as_deref(), declared);
            variant.selection_style = Some(std::sync::Arc::from(ps));
        } else {
            // No `::selection` rule of its own: the parent's highlight, or
            // the UA pair (paint would otherwise fall back to the element's
            // unvisited `a:link::selection`; WPT selection-link-002).
            variant.selection_style = visited_parent.or_else(|| {
                let mut ps = (*highlight::base(&root.style, None)).clone();
                highlight::finish(&mut ps, None, highlight::declared(&[], &stylesheet.rules));
                Some(std::sync::Arc::new(ps))
            });
        }
        if !visited_groups.is_empty() {
            let mut styles: Vec<(u32, std::sync::Arc<ComputedStyle>)> =
                variant.rare().highlight_styles.as_ref().map(|list| list.to_vec()).unwrap_or_default();
            for (name, mut group) in visited_groups {
                let parent_highlight = parent_style.and_then(|parent| parent.rare().highlight_styles.as_ref()
                    .and_then(|list| list.iter().find(|(known, _)| *known == name).map(|(_, style)| style.clone())));
                let declared = highlight::declared(&group, &stylesheet.rules);
                let base = highlight::base(&root.style, parent_highlight.as_deref());
                if let Some((_, mut ps)) = build_prepared_pseudo_style_cached(&mut group, &base, &local_vars,
                    &root.attributes, &stylesheet.rules, false, &pseudo_registration_context, share_cache)
                {
                    highlight::finish_custom(&mut ps, parent_highlight.as_deref(), declared,
                        highlight::ua_colors(name));
                    if root.style.rare().viewport_style_axes & 4 != 0 {
                        ps.rare_mut().viewport_style_axes |= 4;
                        super::calc::bind_computed_viewport_axes(&mut ps);
                    }
                    super::zoom::begin(&mut ps, zoom);
                    super::zoom::apply_effective_zoom(&mut ps, zoom, root_zoom);
                    let style = std::sync::Arc::from(ps);
                    match styles.iter_mut().find(|(known, _)| *known == name) {
                        Some(entry) => entry.1 = style,
                        None => styles.push((name, style)),
                    }
                }
            }
            variant.rare_mut().highlight_styles = Some(std::sync::Arc::from(styles));
        }
        std::sync::Arc::make_mut(&mut root.style).visited_style = Some(variant);
    }
    // A sharer skips the finalization, which ORs its pseudo styles' viewport
    // dependencies into the element; only a style without any is shared.
    if let Some((hash, key)) = pending_shared_selection
        && let Some(selection) = &root.style.selection_style
        && selection.rare().viewport_style_axes == 0
    {
        share_cache.selection_styles.entry(hash).or_default().push((key, selection.clone()));
    }
    if let Some(started) = profile_counters_started {
        crate::profile::record(
            crate::profile::Phase::CascadeApplyCounters,
            started.elapsed(),
        );
    }
    share_never_rendered_text_style(root);
    let state = CascadedNodeState {
        previous_style,
        // Children receive the root's zoomed font, as layout reads it.
        root_font_px: root_font_px * root_zoom,
        local_vars: retained_scope.or(local_vars_owned).or(registered_scope).or_else(|| {
            // The parentless no-op path published an exact copy of inherited_vars.
            // Forward its retained owner instead of leaving descendants on the raw map.
            #[cfg(test)]
            if custom_scope_noop_tests::root_publication_disabled() { return None; }
            parent_style.is_none().then(|| root.style.custom_props.clone())
        }),
        counter_containment,
        pending_after,
    };
    // `revert` rolls back to the previous style, which is not an input of the key.
    if let Some(probe) = cache_probe {
        share_cache.rule_styles.store(probe, root, &state.local_vars,
            needs_revert_snapshot || state.pending_after.is_some());
    }
    Some(state)
}

pub(super) fn container_cascade_candidate(
    node: &WebCore,
    stylesheet: &Stylesheet,
    matches: MatchSets,
    parent: Option<&std::sync::Arc<ComputedStyle>>,
    ancestors: &[AncestorInfo],
    query: QueryContainerSizes,
    pseudo_query: QueryContainerSizes,
    root_font_px: f32,
    vw: f32,
    vh: f32,
    sharing: &mut ShareCache,
) -> std::sync::Arc<ComputedStyle> {
    #[cfg(test)]
    let mut fresh = ShareCache::new();
    #[cfg(test)]
    let sharing = if container_preparation_tests::fresh_enabled() { &mut fresh } else { sharing };
    #[cfg(test)]
    let before = [sharing.rule_plans.preparations, sharing.inline_declaration_parses];
    // Reuse the normal cascade, but never clone or mutate the live subtree,
    // counter state, or generated content. Callers can consume the full result
    // or only the query-dependent font properties.
    let mut probe = WebCore::new(&node.tag);
    probe.node_id = node.node_id.max(1);
    probe.attributes = node.attributes.clone();
    probe.style = node.style.clone();
    probe.parser_suppressed = node.parser_suppressed;
    // A top-layer element keeps its `::backdrop` matches (they are dropped
    // for other elements), so a query rule on it applies (WPT
    // `dialog-backdrop-create`).
    probe.top_layer_kind = node.top_layer_kind;
    let mut precomputed = HashMap::from([(probe.node_id, matches)]);
    #[cfg(test)]
    let copied_ancestors = container_preparation_tests::copy_ancestors_for_oracle(ancestors);
    #[cfg(test)]
    let ancestors = copied_ancestors.as_deref().unwrap_or(ancestors);
    let mut candidates = Vec::new();
    let mut counters = CounterState::default();
    sharing.query_font = Some(query);
    sharing.pseudo_query_font = Some(pseudo_query);
    if let Some(parent) = parent {
        sharing.inherited_styles.register_parent(parent);
    }
    let parent = parent.map(std::sync::Arc::as_ref);
    let empty = HashSet::new();
    let vars = parent.map_or(&stylesheet.variables, |style| &*style.custom_props);
    let state = apply_cascade_node(
        &mut probe, stylesheet, parent, root_font_px, ancestors,
        0, 1, 0, 1, vw, vh, 0, false, 0, "", vars,
        &mut candidates, &mut counters, &empty, &empty, &empty,
        &[], &Default::default(), &[], &[], sharing, Some(&mut precomputed), Some(node),
        CascadeEvaluation::ComputedCandidate,
    );
    debug_assert!(state.is_none_or(|state| state.pending_after.is_none()));
    #[cfg(test)]
    container_preparation_tests::record([
        sharing.rule_plans.preparations - before[0],
        sharing.inline_declaration_parses - before[1],
        1,
    ]);
    probe.style
}

#[cfg(test)]
mod candidate_counter_phase_tests {
    use super::*;

    #[test]
    fn computed_candidate_retains_document_ordinals_and_contextual_content() {
        let source = "<style>li{counter-increment:chapter 2}li::before{content:counter(chapter) ' ';display:block}li::after{content:open-quote 'end' close-quote}</style><ol start=8><li>First</li><li id=target>Second</li></ol>";
        let mut doc = crate::parse_html(source);
        crate::layout::LayoutEngine::new().layout(&mut doc, 640.0);
        let id = doc.get_element_by_id("target").unwrap();
        let empty = HashSet::new();
        let mut matches = super::super::cascade_incremental::match_normalized_tree(
            &doc.root, &doc.stylesheet, 640.0, 400.0, 0, false,
            &empty, &empty, &empty, 0, "", None, true);
        let node = doc.find_webcore(id).unwrap();
        let prior = node.style.clone();
        assert_eq!(prior.list_index, 9);
        let candidate = container_cascade_candidate(node, &doc.stylesheet,
            matches.remove(&id).unwrap(), None, &[], QueryContainerSizes::default(),
            QueryContainerSizes::default(), 16.0, 640.0, 400.0, &mut ShareCache::new());
        assert_eq!(candidate.list_index, prior.list_index);
        assert_eq!(candidate.marker_content, prior.marker_content);
        assert_eq!(candidate.before_content, prior.before_content);
        assert_eq!(candidate.after_content, prior.after_content);
        for (actual, expected) in [(&candidate.before_style, &prior.before_style),
            (&candidate.after_style, &prior.after_style)] {
            assert_eq!(actual.as_ref().unwrap().rare().content_template,
                expected.as_ref().unwrap().rare().content_template);
        }
        assert!(std::sync::Arc::ptr_eq(&node.style, &prior));
    }

    #[test]
    fn computed_candidate_keeps_new_literal_marker_and_attribute_text() {
        let source = "<style>li::marker{content:'old'}li::before{content:attr(data-label);display:block}</style><ol><li id=target data-label=before>Item</li></ol>";
        let mut doc = crate::parse_html(source);
        crate::layout::LayoutEngine::new().layout(&mut doc, 640.0);
        let id = doc.get_element_by_id("target").unwrap();
        doc.set_attribute(id, "data-label", "after");
        doc.stylesheet.parse_and_add_author("li::marker{content:'new'}");
        doc.stylesheet.resolve_variables_for_viewport(640.0, 400.0);
        let empty = HashSet::new();
        let mut matches = super::super::cascade_incremental::match_normalized_tree(
            &doc.root, &doc.stylesheet, 640.0, 400.0, 0, false,
            &empty, &empty, &empty, 0, "", None, true);
        let node = doc.find_webcore(id).unwrap();
        let candidate = container_cascade_candidate(node, &doc.stylesheet,
            matches.remove(&id).unwrap(), None, &[], QueryContainerSizes::default(),
            QueryContainerSizes::default(), 16.0, 640.0, 400.0, &mut ShareCache::new());
        assert_eq!(candidate.marker_content, "new");
        assert_eq!(candidate.before_content, "after");
    }

    #[test]
    fn computed_candidate_document_replay_matches_cold_hover_resize_and_pixels() {
        let source = r#"<style>
            body{margin:0;background:white;font:14px/20px 'Rune Cache Fixture'}
            #panel{container-type:inline-size;width:80%}
            ol{counter-reset:chapter 0}li{counter-increment:chapter 2}
            li:hover{background:#def}li::before{content:counter(chapter) ' ';display:block}
            li::after{content:open-quote 'end' close-quote}
            li::marker{content:counter(list-item) ') '}
            @container(min-width:300px){li{counter-increment:chapter 3}}
            </style><div id=panel><ol start=8><li>First</li><li id=target>Second</li></ol>
            <ol reversed><li>Reverse first</li><li>Reverse last</li></ol></div>"#;
        fn snapshot(node: &WebCore, out: &mut Vec<(String, String, std::sync::Arc<ComputedStyle>, Rect)>) {
            out.push((node.tag.clone(), node.text.clone(), node.style.clone(), node.layout.border_rect));
            for child in &node.children { snapshot(child, out); }
        }
        for scale in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            renderer.set_scale(scale);
            let mut warm = renderer.load_html_vp(source, 600.0, 400.0);
            for (width, hovered) in [(600.0, true), (280.0, false), (600.0, false)] {
                warm.hovered_box = if hovered { warm.get_element_by_id("target").unwrap() } else { 0 };
                warm.hover_changed = true;
                renderer.layout_engine().layout(&mut warm, width);
                let mut cold_renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                cold_renderer.set_scale(scale);
                let mut cold = crate::parse_html(source);
                cold.hovered_box = if hovered { cold.get_element_by_id("target").unwrap() } else { 0 };
                let engine = cold_renderer.layout_engine();
                engine.viewport_h = 400.0;
                engine.layout(&mut cold, width);
                let mut actual = Vec::new();
                let mut expected = Vec::new();
                snapshot(&warm.root, &mut actual);
                snapshot(&cold.root, &mut expected);
                if actual != expected {
                    let first = actual.iter().zip(&expected).enumerate().find(|(_, (a, b))| a != b)
                        .map(|(index, (a, b))| format!("node:{index} tag:{} text:{:?}/{:?} rect:{:?}/{:?} {}",
                            a.0, a.1, b.1, a.3, b.3, crate::layout::hover_reuse_style_difference(&a.2, &b.2)));
                    panic!("width={width}, hovered={hovered}, DPR={scale}: {first:?}; nodes={}/{}",
                        actual.len(), expected.len());
                }
                let mut warm_pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                let mut cold_pixels = warm_pixels.clone();
                renderer.render(&mut warm, &mut warm_pixels, scale);
                cold_renderer.render(&mut cold, &mut cold_pixels, scale);
                if warm_pixels.data() != cold_pixels.data() {
                    let first = warm_pixels.data().iter().zip(cold_pixels.data()).enumerate()
                        .find(|(_, (a, b))| a != b);
                    panic!("pixels width={width}, hovered={hovered}, DPR={scale}: first byte {first:?}");
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod container_preparation_tests {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        static FRESH: Cell<bool> = const { Cell::new(false) };
        static WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
        static COPY_ANCESTORS: Cell<bool> = const { Cell::new(false) };
        // Candidate calls, borrowed input entries, entries actually cloned.
        static ANCESTOR_WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    }
    pub(super) fn copy_ancestors_for_oracle(ancestors: &[AncestorInfo]) -> Option<Vec<AncestorInfo>> {
        let copy = COPY_ANCESTORS.with(Cell::get).then(|| ancestors.to_vec());
        ANCESTOR_WORK.with(|work| {
            let [calls, inputs, clones] = work.get();
            work.set([calls + 1, inputs + ancestors.len(), clones + copy.as_ref().map_or(0, Vec::len)]);
        });
        copy
    }

    fn with_ancestor_copy<T>(copy: bool, run: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool, [usize; 3]);
        impl Drop for Restore {
            fn drop(&mut self) {
                COPY_ANCESTORS.with(|flag| flag.set(self.0));
                ANCESTOR_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(COPY_ANCESTORS.with(|flag| flag.replace(copy)),
            ANCESTOR_WORK.with(|work| work.replace([0; 3])));
        let result = run();
        (result, ANCESTOR_WORK.with(Cell::get))
    }
    pub(super) fn fresh_enabled() -> bool { FRESH.with(Cell::get) }
    pub(super) fn record(work: [usize; 3]) {
        WORK.with(|total| total.set(std::array::from_fn(|i| total.get()[i] + work[i])));
    }
    pub(crate) fn with_fresh<T>(fresh: bool, run: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool, [usize; 3]);
        impl Drop for Restore {
            fn drop(&mut self) {
                FRESH.with(|flag| flag.set(self.0));
                WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(FRESH.with(|flag| flag.replace(fresh)), WORK.with(|work| work.replace([0; 3])));
        let result = run();
        (result, WORK.with(Cell::get))
    }

    fn assert_borrowed_geometry(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.node_id, expected.node_id);
        assert_eq!(actual.attributes, expected.attributes);
        assert_eq!(actual.text, expected.text);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{}", actual.tag);
        let a = &actual.layout;
        let b = &expected.layout;
        assert_eq!((a.content_rect, a.padding_rect, a.border_rect, a.margin_rect,
            a.baseline, a.scroll_width, a.scroll_height, a.collapsed_margin_top, a.collapsed_margin_bottom),
            (b.content_rect, b.padding_rect, b.border_rect, b.margin_rect,
            b.baseline, b.scroll_width, b.scroll_height, b.collapsed_margin_top, b.collapsed_margin_bottom),
            "{} {:?}", actual.tag, actual.attributes.get("id"));
        assert_eq!(a.box_fragments, b.box_fragments);
        assert_eq!(a.line_cache.len(), b.line_cache.len());
        for (a, b) in a.line_cache.iter().zip(&b.line_cache) {
            assert_eq!((a.text_start, a.text_length, a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset, a.has_clamped_continuation),
                (b.text_start, b.text_length, b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset, b.has_clamped_continuation));
            assert_eq!(a.word_justify_from, b.word_justify_from);
            assert_eq!(a.char_x, b.char_x);
            assert_eq!(a.visual_segments.iter().map(|segment|
                (segment.logical_start, segment.length, segment.level, segment.x, segment.width)).collect::<Vec<_>>(),
                b.visual_segments.iter().map(|segment|
                (segment.logical_start, segment.length, segment.level, segment.x, segment.width)).collect::<Vec<_>>());
        }
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_borrowed_geometry(actual, expected);
        }
    }

    #[test]
    fn container_borrowed_ancestors_active_queries_resize_mutation_geometry_and_pixels_exact() {
        let mut source = String::from(r#"<style>
            @property --space { syntax:'<length>'; inherits:true; initial-value:2px }
            body { margin:0;background:white;font:14px/20px 'Rune Cache Fixture' }
            .outer { container-type:inline-size;container-name:outer;width:90%;--space:2px }
            .scope { --space:4px }
            .inner { container-type:inline-size;container-name:inner;width:80% }
            .row { padding-left:var(--space);font-size:calc(12px + 1cqw) }
            .row + .row { border-top:1px solid }
            .scope:has(.badge) .row:is(.row,[data-row]) { color:#234 }
            .row::before { content:'prefix ';font-size:2cqw }
            @container outer (min-width:300px) {
                .scope { --space:8px } .inner { width:70% } .row { background:#def }
            }
            @container inner (min-width:200px) {
                .row { font-size:calc(14px + 1cqw) }
                .row::before { font-size:3cqw;color:#753 }
            }
            </style><main class=outer><section class=scope><div class=inner>"#);
        for index in 0..16 {
            source.push_str(&format!("<div class=row id=row-{index}><span class=badge>Neutral row {index}</span></div>"));
        }
        source.push_str("</div></section></main>");
        for scale in [1.0, 2.0] {
            let run = |copy| with_ancestor_copy(copy, || {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut doc = crate::parse_html(&source);
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 240.0;
                engine.scale = scale;
                engine.font_system = Some(&mut renderer.font_system);
                let mut frames = Vec::new();
                for (turn, width) in [240.0, 600.0, 280.0].into_iter().enumerate() {
                    if turn == 2 {
                        let rule = doc.stylesheet.rules.iter_mut().find(|rule|
                            rule.original_selector == ".scope").unwrap();
                        let count = rule.declarations.len();
                        rule.declarations.insert("--space".into(), "5px".into());
                        rule.compile_declarations();
                        assert_eq!(rule.declarations.len(), count);
                        doc.stylesheet.rebuild_index();
                        doc.style_dirty = true;
                        engine.invalidate_cascade();
                    }
                    engine.viewport_h = 240.0;
                    engine.layout(&mut doc, width);
                    let row = doc.get_element_by_id("row-0").unwrap();
                    assert_eq!(doc.find_webcore(row).unwrap().style.spacing.padding_left,
                        CssLength::Px(if turn == 0 { 4.0 } else if turn == 1 { 8.0 } else { 5.0 }));
                    frames.push(doc.root.clone());
                }
                drop(engine);
                let mut pixels = tiny_skia::Pixmap::new((280.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut doc, &mut pixels, scale);
                (frames, doc.root.clone(), pixels.data().to_vec())
            });
            let (actual, work) = run(false);
            let (expected, old_work) = run(true);
            for (actual, expected) in actual.0.iter().zip(&expected.0) {
                assert_borrowed_geometry(actual, expected);
            }
            assert_borrowed_geometry(&actual.1, &expected.1);
            assert_eq!(actual.2, expected.2, "cold pixels DPR={scale}");
            assert_eq!(work[..2], old_work[..2], "same candidate calls and input depths");
            assert!(work[0] >= 16 && old_work[2] >= 128, "{work:?} / {old_work:?}");
            assert_eq!(work[2], 0);
            assert_eq!(old_work[2], old_work[1], "every old candidate copied its full context");
        }
    }

    #[test]
    fn container_borrowed_ancestors_deep_context_exact_and_strict_clone_work() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".leaf{color:inherit;width:var(--size);font-size:2cqw}.leaf::before{content:'neutral';font-size:3cqw}");
        sheet.rebuild_index();
        let mut node = WebCore::new("td");
        node.node_id = 100;
        node.attributes.insert("class", "leaf");
        node.attributes.insert("align", "right");
        let mut parent_style = ComputedStyle::default();
        parent_style.custom_props = std::sync::Arc::new(crate::types::var_map::VarMap::from([("--size".into(), "12px".into())]));
        let parent = std::sync::Arc::new(parent_style);
        let ancestors: Vec<_> = (0..16).map(|index| AncestorInfo { shadow_host: false, focus_host: false,
            tag: if index == 7 { "table".into() } else { format!("neutral-{index}") },
            node_id: index + 1,
            attributes: std::sync::Arc::new(crate::dom::attrs::AttrMap::new()),
            ..Default::default()
        }).collect();
        let original_tags: Vec<_> = ancestors.iter().map(|ancestor| ancestor.tag.clone()).collect();
        let run = |copy| with_ancestor_copy(copy, || {
            let mut sharing = ShareCache::new();
            let mut output = Vec::new();
            for turn in 0..64 {
                let query = QueryContainerSizes { width: Some(100.0 + turn as f32), ..Default::default() };
                let matches = MatchSets {
                    matched: sheet.rules.iter().enumerate().filter(|(_, rule)| rule.pseudo_element == PseudoElement::None)
                        .map(|(index, rule)| (rule.specificity, index, None)).collect(),
                    before_matched: sheet.rules.iter().enumerate().filter(|(_, rule)| rule.pseudo_element == PseudoElement::Before)
                        .map(|(index, rule)| (rule.specificity, index, None)).collect(),
                    ..Default::default()
                };
                output.push(container_cascade_candidate(&node, &sheet, matches, Some(&parent),
                    &ancestors, query, query, 16.0, 400.0, 240.0, &mut sharing));
            }
            output
        });
        let (actual, work) = run(false);
        let (expected, old_work) = run(true);
        assert_eq!(actual, expected);
        assert!(actual.iter().all(|style| style.before_style.is_some()));
        assert!(actual.iter().all(|style| style.box_.width == CssLength::Px(12.0)));
        assert_eq!(work, [64, 1024, 0]);
        assert_eq!(old_work, [64, 1024, 1024]);
        assert_eq!(ancestors.iter().map(|ancestor| ancestor.tag.clone()).collect::<Vec<_>>(), original_tags);
    }

    #[test]
    fn container_transaction_preparation_candidate_context_and_source_cow_exact() {
        let mut doc = crate::parse_html(r#"<style>
            @property --size { syntax:'<length>'; inherits:true; initial-value:2px }
            div { --size:calc(1cqw + 1px); width:var(--size); font-size:2cqw; color:red }
            div::before { content:'neutral'; font-size:3cqw }
            </style><div style='padding:var(--size)'></div>"#);
        let index = doc.stylesheet.rules.iter().position(|rule|
            rule.declarations.contains_key("--size")).unwrap();
        let pseudo = doc.stylesheet.rules.iter().position(|rule|
            rule.pseudo_element == PseudoElement::Before).unwrap();
        let mut node = WebCore::new("div");
        node.node_id = 1;
        node.attributes.insert("style", "padding:var(--size)");
        let mut parent = std::sync::Arc::new(ComputedStyle::default());
        let mut sharing = ShareCache::new();
        for turn in 0..6 {
            if turn == 3 {
                let previous = parent.clone();
                std::sync::Arc::make_mut(&mut parent).font.font_size = CssLength::Px(24.0);
                assert!(!std::sync::Arc::ptr_eq(&previous, &parent));
            }
            if turn == 4 {
                let rule = &mut doc.stylesheet.rules[index];
                let count = rule.declarations.len();
                rule.declarations.insert("--size".into(), "calc(2cqw + 1px)".into());
                rule.compile_declarations();
                assert_eq!(rule.declarations.len(), count);
            }
            let query = QueryContainerSizes {
                width: Some(if turn == 1 { 200.0 } else { 100.0 }),
                height: Some(80.0), inline: Some(100.0), block: Some(80.0),
                fallback_vertical: false,
            };
            let pseudo_query = QueryContainerSizes { width: Some(50.0 + turn as f32 * 10.0), ..query };
            let (vw, root) = if turn == 2 { (900.0, 20.0) } else { (800.0, 16.0) };
            let matches = MatchSets {
                matched: vec![(doc.stylesheet.rules[index].specificity, index, None)],
                before_matched: vec![(doc.stylesheet.rules[pseudo].specificity, pseudo, None)],
                ..MatchSets::default()
            };
            let actual = container_cascade_candidate(&node, &doc.stylesheet, matches.clone(),
                Some(&parent), &[], query, pseudo_query, root, vw, 400.0, &mut sharing);
            let expected = container_cascade_candidate(&node, &doc.stylesheet, matches,
                Some(&parent), &[], query, pseudo_query, root, vw, 400.0, &mut ShareCache::new());
            assert_eq!(actual, expected, "complete candidate turn {turn}");
            assert!(actual.before_style.is_some(), "must exercise pseudo preparation");
            node.style = actual;
        }
        assert_eq!(sharing.inline_declaration_parses, 1);
        assert_eq!(sharing.rule_plans.preparations, 3, "element COW prepares twice; unchanged pseudo prepares once");
    }
}

/// Compute early canvas inputs with real selector context, without cascading
/// descendants or publishing geometry. The later body pass remains mandatory.
pub(crate) fn prepare_canvas_root(doc: &mut Document, vw: f32, vh: f32) -> Option<WebCore> {
    let root_id = doc.root.node_id;
    let body = (doc.root.tag == "html").then(||
        doc.root.children.iter().position(|node| node.tag == "body")).flatten();
    if doc.root.tag != "html" || root_id == 0 || doc.root.shadow_root.is_some()
        || body.is_some_and(|index| doc.root.children[index].node_id == 0
            || doc.root.children[index].shadow_root.is_some())
        || doc.stylesheet.rules.iter().any(|rule| !rule.container_condition.is_empty()
            || !rule.nested_container_conditions.is_empty() || !rule.scopes.is_empty())
    {
        return None;
    }
    doc.stylesheet.set_media_environment(vw, vh, doc.device_pixel_ratio);
    doc.stylesheet.resolve_variables_for_viewport(vw, vh);
    let mut selected = HashSet::from([root_id]);
    if let Some(index) = body { selected.insert(doc.root.children[index].node_id); }
    let hover = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
    let focus = crate::css::build_hover_chain(&doc.root, doc.focused_box);
    let active = crate::css::build_hover_chain(&doc.root, doc.active_box);
    let target = doc.fragment_target_id();
    let mut matches = super::cascade_parallel::match_tree_with_ancestor_nodes_filtered(
        &doc.root, &doc.stylesheet, vw, vh, doc.focused_box, doc.keyboard_focus,
        &hover, &focus, &active, target, &doc.base_url, Some(&selected), false,
    );
    fn candidate(node: &WebCore, parent: Option<&ComputedStyle>, root_font: f32,
        doc: &Document, matches: &mut MatchMap, vw: f32, vh: f32,
        hover: &HashSet<u32>, focus: &HashSet<u32>, active: &HashSet<u32>, target: u32,
    ) -> (std::sync::Arc<ComputedStyle>, f32) {
        let mut probe = WebCore::new(&node.tag);
        probe.node_id = node.node_id;
        probe.attributes = node.attributes.clone();
        probe.style = node.style.clone();
        probe.parser_suppressed = node.parser_suppressed;
        let mut ancestors = if parent.is_some() {
            vec![projected_ancestor_info(&doc.root)]
        } else { Vec::new() };
        let mut candidates = Vec::new();
        let mut counters = CounterState::default();
        let mut sharing = ShareCache::new();
        let vars = parent.map_or(&doc.stylesheet.variables, |style| &*style.custom_props);
        let state = apply_cascade_node(
            &mut probe, &doc.stylesheet, parent, root_font, &mut ancestors,
            0, 1, 0, 1, vw, vh, doc.focused_box, doc.keyboard_focus, target,
            &doc.base_url, vars, &mut candidates, &mut counters, hover, focus, active,
            &[], &Default::default(), &[], &[], &mut sharing, Some(matches), Some(node),
            CascadeEvaluation::ComputedCandidate,
        );
        (probe.style, state.map_or(root_font, |state| state.root_font_px))
    }
    let (root_style, root_font) = candidate(&doc.root, None,
        ComputedStyle::INITIAL_FONT_SIZE_PX, doc, &mut matches, vw, vh,
        &hover, &focus, &active, target);
    let body_style = body.map(|index| candidate(&doc.root.children[index],
        Some(&root_style), root_font, doc, &mut matches, vw, vh,
        &hover, &focus, &active, target).0);
    let mut canvas = WebCore::new(&doc.root.tag);
    canvas.node_id = root_id;
    canvas.style = root_style;
    if let Some(index) = body {
        let mut node = WebCore::new("body");
        node.node_id = doc.root.children[index].node_id;
        node.style = body_style.unwrap();
        canvas.children.push(node);
    }
    Some(canvas)
}

#[cfg(test)]
mod canvas_preparation_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn canvas_candidates_match_full_cascade_context_and_propagation() {
        for css in [
            "html{--paint:#123456;font-size:20px}body{background:var(--paint)}",
            "html:has(#probe){background:#123456}head+body{background:red}",
            "html[lang=en]{color:blue}body:nth-child(2){background:currentColor}",
            "html{background:white}body{background:red}",
            "html{background:linear-gradient(red,blue)}body{background:red}",
            "html{contain:paint}body{background:red}",
            "body{contain:paint;background:red}",
            "body{display:none;background:red}",
            "@media(min-width:300px){body{background:#123456}}",
            "html{--paint:red}body{--paint:#123456;background:var(--paint)}",
        ] {
            let source = format!("<html lang=en><head><style>{css}</style></head><body><div id=probe>Ready</div></body></html>");
            let mut prepared = crate::parse_html(&source);
            let previous = prepared.root.style.clone();
            let canvas = prepare_canvas_root(&mut prepared, 320.0, 200.0).unwrap();
            assert!(Arc::ptr_eq(&previous, &prepared.root.style));
            assert_eq!(prepared.layout_generation, 0);
            let mut full = crate::parse_html(&source);
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 200.0;
            engine.layout(&mut full, 320.0);
            assert_eq!(crate::renderer::Renderer::canvas_background_color(&canvas),
                crate::renderer::Renderer::canvas_background_color(&full.root), "{css}");
            assert_eq!(canvas.style.background.background_color, full.root.style.background.background_color, "{css}");
            assert_eq!(canvas.style.font.font_size, full.root.style.font.font_size, "{css}");
            let actual = canvas.children.iter().find(|node| node.tag == "body").unwrap();
            let expected = full.root.children.iter().find(|node| node.tag == "body").unwrap();
            assert_eq!(actual.style.background.background_color, expected.style.background.background_color, "{css}");
            assert_eq!(actual.style.custom_props, expected.style.custom_props, "{css}");
        }
    }

    #[test]
    fn canvas_preparation_keeps_unsupported_context_on_canonical_fallback() {
        for css in ["@container(width>10px){body{background:red}}",
            "@scope(html){body{background:red}}"] {
            let mut doc = crate::parse_html(&format!("<style>{css}</style><p>Ready</p>"));
            let original = doc.root.style.clone();
            assert!(prepare_canvas_root(&mut doc, 320.0, 200.0).is_none());
            assert!(Arc::ptr_eq(&original, &doc.root.style));
            assert_eq!(doc.layout_generation, 0);
        }
    }
}

pub(crate) fn apply_cascade_inner(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    parent_style: Option<&ComputedStyle>,
    root_font_px: f32,
    ancestors: &mut Vec<AncestorInfo>,
    child_index: usize,
    sibling_count: usize,
    type_child_index: usize,
    type_sibling_count: usize,
    vw: f32,
    vh: f32,
    focused_box: u32,
    keyboard_focus: bool,
    target_id: u32,
    document_url: &str,
    inherited_vars: &crate::types::var_map::VarMap,
    candidates_buf: &mut Vec<usize>,
    counters: &mut CounterState,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    prev_siblings: &[SiblingInfo],
    siblings: &std::sync::Arc<Vec<SiblingInfo>>,
    next_siblings: &[SiblingInfo],
    next_sibling_nodes: &[&crate::types::WebCore],
    share_cache: &mut ShareCache,
    mut precomputed: Option<&mut MatchMap>,
    // A slotted light child's slot: its `::slotted()` rules apply after its
    // own cascade, before its children inherit (`apply_slotted_rules_to_light`).
    slotted: Option<&super::details_slot::SlottedFor<'_>>,
) {
    // Only variables changed above this element, and it declares none of its
    // own: take the parent's scope and continue to any dirty descendants.
    // Generated boxes and shadow trees take the ordinary path.
    let refresh_only = share_cache.variable_refresh && !share_cache.variable_refresh_full
        && root.is_element() && !root.cascade_dirty && !root.tag.starts_with("::")
        && root.shadow_root.is_none() && !crate::types::is_projected_slot_subtree(root)
        && slotted.is_none()
        && !root.style.rare().inherits_reset_property
        && !root.children.iter().any(|child| child.tag.starts_with("::"));
    if refresh_only && let Some(parent) = parent_style {
        let changed = refresh_inherited_variables(root, parent);
        // `refresh_children` skips text; a never-rendered raw-text element's
        // text shares its style and must follow the refreshed one.
        if changed { share_never_rendered_text_style(root); }
        if !changed && !root.has_dirty_descendant { return; }
        refresh_children(root, stylesheet, root_font_px, ancestors, child_index, sibling_count,
            type_child_index, type_sibling_count, vw, vh, focused_box, keyboard_focus, target_id,
            document_url, candidates_buf, counters, hover_chain, focus_within_chain, active_chain,
            siblings, prev_siblings, share_cache, precomputed);
        return;
    }
    let Some(state) = apply_cascade_node(
        root,
        stylesheet,
        parent_style,
        root_font_px,
        ancestors,
        child_index,
        sibling_count,
        type_child_index,
        type_sibling_count,
        vw,
        vh,
        focused_box,
        keyboard_focus,
        target_id,
        document_url,
        inherited_vars,
        candidates_buf,
        counters,
        hover_chain,
        focus_within_chain,
        active_chain,
        prev_siblings,
        siblings,
        next_siblings,
        next_sibling_nodes,
        share_cache,
        precomputed.as_deref_mut(),
        None,
        CascadeEvaluation::DocumentOrder,
    ) else {
        return;
    };
    // Tree-scoped names (css-scoping-1 §3.5): a shadow tree's values name
    // its scope. The document's stay unstamped, which reads as the document.
    if stylesheet.tree_scope != 0 {
        super::tree_scope::settle(&mut root.style, stylesheet.tree_scope);
    }
    if let Some(slotted) = slotted {
        apply_slotted_rules_to_light(root, slotted, stylesheet, parent_style, ancestors, child_index,
            sibling_count, vw, vh, candidates_buf, &|_| false);
    }
    let root_font_px = state.root_font_px;
    let local_vars = state.local_vars.as_deref().unwrap_or(inherited_vars);
    // A restyled element whose ordinary inherited values changed passes them
    // to its whole subtree, so its descendants restyle rather than refresh.
    let restore_refresh_full = (share_cache.variable_refresh && !share_cache.variable_refresh_full
        && (inherited_values_differ(&state.previous_style, &root.style)
            || (share_cache.viewport_refresh && state.previous_style.custom_props != root.style.custom_props)))
        .then(|| std::mem::replace(&mut share_cache.variable_refresh_full, true));
    // Equal variables keep their identity, so clean descendants see no change.
    if share_cache.variable_refresh
        && !std::sync::Arc::ptr_eq(&state.previous_style.custom_props, &root.style.custom_props)
        && state.previous_style.custom_props == root.style.custom_props
    {
        std::sync::Arc::make_mut(&mut root.style).custom_props = state.previous_style.custom_props.clone();
    }

    let has_descendants = !root.children.is_empty() || root.shadow_root.is_some();
    if has_descendants {
        push_element_ancestor(ancestors, root, child_index, sibling_count, type_child_index,
            type_sibling_count, siblings, prev_siblings,
            super::matching::is_focus_host(root, focused_box, focus_within_chain));
    }

    // The out-of-line helpers below keep cold or large locals out of this
    // frame, which recurses once per element level (debug builds give every
    // local and temporary its own slot).
    #[inline(never)]
    fn push_element_ancestor(
        ancestors: &mut Vec<AncestorInfo>,
        root: &crate::types::WebCore,
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
        siblings: &std::sync::Arc<Vec<SiblingInfo>>,
        prev_siblings: &[SiblingInfo],
        focus_host: bool,
    ) {
        ancestors.push(AncestorInfo { shadow_host: false, focus_host,
            tag: root.tag.clone(),
            namespaces: root.namespaces.clone(),
            attributes: std::sync::Arc::new(root.attributes.clone()),
            auto_direction: super::matching::auto_direction(root),
            child_index,
            sibling_count,
            type_child_index,
            type_sibling_count,
            node_id: root.node_id,
            siblings: siblings.clone(),
            prev_siblings: super::matching::ancestor_sibling_fallback(siblings, child_index, prev_siblings),
        });
    }

    // Helper: cascade a list of children with a given stylesheet
    fn cascade_children(
        children: &mut [crate::types::WebCore],
        stylesheet: &Stylesheet,
        // ⛔ The `Arc`, not a `&ComputedStyle`: the share key needs the
        // parent's IDENTITY, and that is the pointer.
        parent_style: &std::sync::Arc<ComputedStyle>,
        root_font_px: f32,
        ancestors: &mut Vec<AncestorInfo>,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        target_id: u32,
        document_url: &str,
        inherited_vars: &crate::types::var_map::VarMap,
        candidates_buf: &mut Vec<usize>,
        counters: &mut CounterState,
        hover_chain: &std::collections::HashSet<u32>,
        focus_within_chain: &std::collections::HashSet<u32>,
        active_chain: &std::collections::HashSet<u32>,
        share_cache: &mut ShareCache,
        mut precomputed: Option<&mut MatchMap>,
        projected_document_stylesheet: Option<&Stylesheet>,
        details_slot: Option<&super::details_slot::FlatTreeParents>,
        // A host's light pass: each slotted child's `::slotted()` rules.
        slotted_scope: Option<&super::details_slot::SlottedScope<'_>>,
    ) {
        let n_children = children.len();
        if n_children == 0 {
            return;
        }
        #[cfg(not(test))]
        let register_each_child = true;
        #[cfg(test)]
        let register_each_child = !super::inherit::inherited_style_fifo_disabled();
        if !register_each_child && children.iter().any(|child| child.is_element() && !child.parser_suppressed
            && !matches!(child.tag.as_str(), "::before" | "::after"))
        {
            share_cache.inherited_styles.register_parent(parent_style);
        }
        let type_positions = super::matching::expanded_name_positions(children.iter());
        let n_elem_children = children.iter().filter(|c| c.is_element()).count();
        let mut elem_pos = 0usize;
        let elem_indices: Vec<usize> = children
            .iter()
            .map(|c| {
                if !c.is_element() {
                    0
                } else {
                    let p = elem_pos;
                    elem_pos += 1;
                    p
                }
            })
            .collect();
        // One sibling row feeds both left-looking combinators and
        // right-looking `:nth-last-child(... of S)`.
        let sibling_records = std::sync::Arc::new(children
            .iter()
            .filter(|c| c.is_element())
            .map(SiblingInfo::from_node)
            .collect::<Vec<SiblingInfo>>());
        // ⛔ The cache is the caller's now, spanning the whole document —
        // see `ShareCache`. A per-parent one could only ever share between
        // siblings, which measured 2.9% on demo.html.
        // Scope sharing to the actual parent node, not to the parent's computed
        // style pointer. Different parents can legitimately share the same
        // ComputedStyle Arc while living under different ancestor chains; a
        // descendant selector such as `.section .item` can then match under one
        // parent and not the other. Sharing across those parents hands later
        // nodes a cached style from the wrong selector context, which makes
        // loaded CSS appear to vanish on large streamed pages.
        let parent_node_id = ancestors
            .last()
            .map(|ancestor| ancestor.node_id)
            .unwrap_or(0);
        for i in 0..n_children {
            let (_before, rest) = children.split_at_mut(i);
            let (child, after) = rest.split_first_mut().unwrap();
            // css-scoping-1 §3.1: a slotted child inherits from its slot (a
            // shadow host's light child; HTML §15.3.8 `::details-content`).
            let parent_style = super::details_slot::FlatTreeParents::parent_style(details_slot, parent_style, i, child);
            let inherited_vars = super::details_slot::FlatTreeParents::parent_vars(details_slot, inherited_vars, i, child);
            let slotted = slotted_scope.and_then(|scope| scope.for_child(i));
            let is_projected_child = crate::types::is_projected_slot_subtree(child);
            let cascade_stylesheet = if is_projected_child {
                projected_document_stylesheet.unwrap_or(stylesheet)
            } else {
                stylesheet
            };
            if matches!(child.tag.as_str(), "::before" | "::after") {
                blockify_for_parent(parent_style, &mut child.style);
                child.layout.layout_dirty = true;
                continue;
            }

            let (ci, ns) = if !child.is_element() {
                (i, n_children)
            } else {
                (elem_indices[i], n_elem_children)
            };
            let sibling_pos = elem_indices[i];
            let (prev_for_child, next_for_child) = if child.is_element() {
                (
                    &sibling_records[..sibling_pos],
                    &sibling_records[sibling_pos.saturating_add(1)..],
                )
            } else {
                (&[][..], &[][..])
            };

            // Try style sharing before full cascade.
            //
            // ⛔ The key is the element's WHOLE attribute list, not just its
            // class. `i[data-x] { … }` was silently dropped: the two `<i>`
            // hashed the same and the second took the first one's style.
            // Confirmed to be sharing, not missing attribute-selector support,
            // by running the fixture with `can_share` forced false.
            //
            // The attributes ARE the element as far as a selector is concerned
            // — anything else is a hole waiting for the next selector form.
            // ⛔ …and the element's BOX STATE, which no attribute records.
            // `:modal`, `:checked`, `:focus`, `:indeterminate` and `:in-range`
            // all match on it, so two elements with the same tag and the same
            // attributes are still not interchangeable. Two `<dialog open>`s,
            // one `show()`n and one `showModal()`ed, hashed the same and the
            // modal took the plain one's `position`.
            let share_key = cascade_child_share_key(
                child, cascade_stylesheet, parent_node_id, parent_style, focused_box,
                hover_chain, active_chain, candidates_buf, share_cache,
            );

            if let Some(share_key) = share_key.as_ref() {
                if reuse_cascade_child_style(child, share_key, share_cache) {
                    continue;
                }
            }

            // Parallel matching already captured the sibling context for this
            // node. Only misses need a fresh list of following sibling nodes.
            let has_precomputed_match = !is_projected_child
                && child.node_id != 0
                && precomputed
                    .as_ref()
                    .is_some_and(|matches| matches.contains_key(&child.node_id));
            let after_nodes: Vec<&crate::types::WebCore> = if has_precomputed_match {
                Vec::new()
            } else {
                after.iter().collect()
            };
            if register_each_child && child.is_element() && !child.parser_suppressed
                && !matches!(child.tag.as_str(), "::before" | "::after")
            {
                share_cache.inherited_styles.register_parent(parent_style);
            }
            apply_cascade_inner(
                child,
                cascade_stylesheet,
                Some(parent_style),
                root_font_px,
                ancestors,
                ci,
                ns,
                type_positions[i].0,
                type_positions[i].1,
                vw,
                vh,
                focused_box,
                keyboard_focus,
                target_id,
                document_url,
                inherited_vars,
                candidates_buf,
                counters,
                hover_chain,
                focus_within_chain,
                active_chain,
                prev_for_child,
                &sibling_records,
                next_for_child,
                &after_nodes,
                share_cache,
                if is_projected_child {
                    None
                } else {
                    precomputed.as_deref_mut()
                }, slotted.as_ref(),
            );
            blockify_for_parent(parent_style, &mut child.style);
            if is_projected_child {
                apply_projected_child_rules(child, ancestors, stylesheet, parent_style, vw, vh,
                    focused_box, keyboard_focus, hover_chain, focus_within_chain, active_chain,
                    document_url, candidates_buf, &share_cache.view_transition_state);
            }
            // Cache style for sharing with future siblings
            cache_cascaded_child_style(child, share_key, share_cache);
        }
    }

    #[inline(never)]
    fn apply_projected_child_rules(
        child: &mut crate::types::WebCore,
        ancestors: &mut Vec<AncestorInfo>,
        stylesheet: &Stylesheet,
        parent_style: &std::sync::Arc<ComputedStyle>,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        hover_chain: &std::collections::HashSet<u32>,
        focus_within_chain: &std::collections::HashSet<u32>,
        active_chain: &std::collections::HashSet<u32>,
        document_url: &str,
        candidates_buf: &mut Vec<usize>,
        view_transition_state: &ViewTransitionSelectorState,
    ) {
        apply_host_projected_rules_with_ancestors(
            child,
            ancestors,
            stylesheet,
            Some(parent_style),
            vw,
            vh,
            focused_box,
            keyboard_focus,
            hover_chain,
            focus_within_chain,
            active_chain,
            document_url,
            candidates_buf,
            view_transition_state,
        );
        apply_slotted_rules_to_projected(
            child,
            None,
            &[],
            stylesheet,
            Some(parent_style),
            vw,
            vh,
            candidates_buf,
        );
    }

    /// The shadow-host branch: its match context, scoped ancestor copy and
    /// part scopes stay out of the recursive frame.
    #[inline(never)]
    fn cascade_shadow_host(
        root: &mut crate::types::WebCore,
        stylesheet: &Stylesheet,
        root_font_px: f32,
        ancestors: &mut Vec<AncestorInfo>,
        child_index: usize,
        sibling_count: usize,
        type_child_index: usize,
        type_sibling_count: usize,
        vw: f32,
        vh: f32,
        focused_box: u32,
        keyboard_focus: bool,
        target_id: u32,
        document_url: &str,
        local_vars: &crate::types::var_map::VarMap,
        candidates_buf: &mut Vec<usize>,
        counters: &mut CounterState,
        hover_chain: &std::collections::HashSet<u32>,
        focus_within_chain: &std::collections::HashSet<u32>,
        active_chain: &std::collections::HashSet<u32>,
        share_cache: &mut ShareCache,
        precomputed: Option<&mut MatchMap>,
    ) {
        // `:host:has()` searches the shadow tree, which is detached below.
        let _host_has = {
            let host: &crate::types::WebCore = root;
            let ctx = MatchContext {
                focused_box, keyboard_focus, type_child_index, type_sibling_count,
                html_box: Some(host), namespaces: Some(&host.namespaces), ancestor_nodes: &[],
                hover_chain, focus_within_chain, active_chain, element_id: host.node_id,
                scope_root_id: 0, anonymous_scope_anchor: None, target_id, document_url,
                prev_siblings: &[], siblings: &[], next_siblings: &[], next_sibling_nodes: &[],
            };
            let rules = &host.shadow_root.as_ref().unwrap().stylesheet.rules;
            super::matching::enter_host_has_scope(host, rules.iter().flat_map(|rule| rule.selectors.iter()),
                ancestors, &ctx)
        };
        // Take shadow root temporarily to satisfy borrow checker
        let mut sr = root.shadow_root.take().unwrap();
        sr.stylesheet.inspect_mode = stylesheet.inspect_mode;
        sr.stylesheet.set_print_media_size(stylesheet.print_media_size());
        sr.stylesheet.set_media_environment(vw, vh, stylesheet.device_pixel_ratio());
        // Counter-style names are tree-scoped (css-scoping-1 §3.5): the shadow
        // sheet's own rules first, then the enclosing scopes'.
        sr.stylesheet.enclosing_counter_styles = enclosing_counter_style_scopes(stylesheet);
        sr.stylesheet.tree_scope = root.node_id;
        sr.stylesheet.rebuild_index();
        // `:host` — the shadow stylesheet styling its own host. The matcher
        // cannot answer it (it has no idea whose shadow tree a rule came from),
        // so it is applied HERE, where the host and its shadow stylesheet are
        // both in hand. `:host` rules were returning false unconditionally,
        // which made the single most common shadow-CSS rule inert.
        apply_host_rules(root, &sr.stylesheet, stylesheet, &local_vars, ancestors, child_index, sibling_count, vw, vh,
            &|_| false);
        // The host's children inherit from it AFTER its `:host` rules: a
        // `:host { color: green !important }` reaches the slotted light
        // children and the shadow tree alike (css-scoping-1 §3.1; WPT
        // css-shadow `shadow-host-with-before-after`).
        let parent_for_children = root.style.clone();
        root.shadow_root = Some(sr);
        let focus_host = super::matching::is_focus_host(root, focused_box, focus_within_chain);
        // The shadow tree first: a slotted light child inherits from its slot
        // (css-scoping-1 §3.1, the flat tree), so the slots need their styles
        // before the light children cascade below.
        let mut sr = root.shadow_root.take().unwrap();
        {
            // ⛔ `None`, not the map: the map is keyed globally by `node_id`
            // and was matched against the LIGHT tree with the document sheet.
            // A shadow child that happened to carry an id from the light pass
            // would be handed rules matched against the DOCUMENT sheet
            // instead of its own scoped one.
            let mut shadow_ancestors = ancestors.clone();
            shadow_ancestors.push(AncestorInfo { shadow_host: true, focus_host, ..projected_ancestor_info(root) });
            // The part scope ends with the shadow pass: the light children
            // are not in this tree.
            let _parts = super::shadow_parts::enter_shadow(root, stylesheet, &sr.stylesheet, ancestors, vw, vh,
                super::shadow_parts::ElementState { focused_box, keyboard_focus, hover_chain, focus_within_chain,
                    active_chain, target_id, document_url, view_transition_state: &share_cache.view_transition_state }, false);
            cascade_children(
                &mut sr.children,
                &sr.stylesheet,
                &parent_for_children,
                root_font_px,
                &mut shadow_ancestors,
                vw,
                vh,
                focused_box,
                keyboard_focus,
                target_id,
                document_url,
                &local_vars,
                candidates_buf,
                counters,
                hover_chain,
                focus_within_chain,
                active_chain,
                share_cache,
                None,
                Some(stylesheet),
                None, None,
            );
        }
        // The light children cascade with the shadow root attached, each
        // inheriting from its assigned slot (`FlatTreeParents`), an
        // unassigned one from the host.
        root.shadow_root = Some(sr);
        let slots = super::details_slot::FlatTreeParents::of(root);
        let host_info = projected_ancestor_info(root);
        let slotted_scope = root.shadow_root.as_deref().and_then(|shadow|
            super::details_slot::SlottedScope::of(shadow, &root.children, host_info));
        cascade_children(
            &mut root.children,
            stylesheet,
            &parent_for_children,
            root_font_px,
            ancestors,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            target_id,
            document_url,
            &local_vars,
            candidates_buf,
            counters,
            hover_chain,
            focus_within_chain,
            active_chain,
            share_cache,
            precomputed,
            None,
            slots.as_ref(), slotted_scope.as_ref(),
        );
    }

    // Shadow DOM: cascade light DOM children with the document stylesheet, then
    // cascade shadow children with the shadow's scoped stylesheet.
    //
    // Slot projection clones light DOM children into shadow `<slot>` nodes
    // before layout. Those projected nodes must carry their document-cascaded
    // styles; otherwise slotted dropdown/menu content has matched author rules
    // in the light tree but zero/default boxes in the composed tree.
    // CSS custom properties cross the shadow boundary via inherited_vars.
    // ⛔ The parent style for the children comes from the ARC now, not from a
    // 2.3 KB local held alive across the recursion. This is the frame shrink:
    // what crosses the recursive call is a pointer.
    if root.attributes.contains_key("part") {
        let own_ancestors = &ancestors[..ancestors.len() - usize::from(has_descendants)];
        super::shadow_parts::apply_part_rules(root, &local_vars, stylesheet, own_ancestors, vw, vh,
            super::shadow_parts::ElementState { focused_box, keyboard_focus, hover_chain, focus_within_chain,
                active_chain, target_id, document_url, view_transition_state: &share_cache.view_transition_state }, &[]);
    }
    if root.shadow_root.is_some() {
        cascade_shadow_host(root, stylesheet, root_font_px, ancestors, child_index, sibling_count,
            type_child_index, type_sibling_count, vw, vh, focused_box, keyboard_focus, target_id,
            document_url, local_vars, candidates_buf, counters, hover_chain, focus_within_chain,
            active_chain, share_cache, precomputed);
    } else {
        let parent_for_children = root.style.clone();
        let details_slot = super::details_slot::FlatTreeParents::of(root);
        cascade_children(
            &mut root.children,
            stylesheet,
            &parent_for_children,
            root_font_px,
            ancestors,
            vw,
            vh,
            focused_box,
            keyboard_focus,
            target_id,
            document_url,
            &local_vars,
            candidates_buf,
            counters,
            hover_chain,
            focus_within_chain,
            active_chain,
            share_cache,
            precomputed,
            None,
            details_slot.as_ref(), None,
        );
    }

    if has_descendants {
        ancestors.pop();
    }

    finish_cascade_node(root, stylesheet, counters, state);
    if let Some(restore) = restore_refresh_full { share_cache.variable_refresh_full = restore; }
}

/// Whether two styles pass different ordinary (non-custom) inherited values.
/// Out of line: its two `ComputedStyle` locals (about 2.2 KB) would otherwise
/// sit in `apply_cascade_inner`, which recurses once per element level.
#[inline(never)]
fn inherited_values_differ(old: &ComputedStyle, new: &ComputedStyle) -> bool {
    let mut before = ComputedStyle::default();
    before.inherit_from(old);
    let mut after = ComputedStyle::default();
    after.inherit_from(new);
    before != after
}

/// Give an element that declares no custom properties its parent's variable
/// scope, on the element and on every derived style it carries. Returns
/// whether the scope changed. Callers guarantee the element has no own
/// custom-property declarations, so its scope equals its parent's.
fn refresh_inherited_variables(root: &mut WebCore, parent: &ComputedStyle) -> bool {
    if std::sync::Arc::ptr_eq(&root.style.custom_props, &parent.custom_props)
        || root.style.custom_props == parent.custom_props { return false; }
    let vars = parent.custom_props.clone();
    let mut style = (*root.style).clone();
    style.custom_props = vars.clone();
    for pseudo in [&mut style.before_style, &mut style.after_style, &mut style.selection_style,
        &mut style.placeholder_style, &mut style.marker_style, &mut style.backdrop_style,
        &mut style.file_selector_button_style, &mut style.details_content_style,
        &mut style.spelling_error_style, &mut style.grammar_error_style,
        &mut style.first_line_style, &mut style.first_letter_style].into_iter().flatten()
    {
        let mut refreshed = (**pseudo).clone();
        refreshed.custom_props = vars.clone();
        *pseudo = std::sync::Arc::new(refreshed);
    }
    for state in [&mut style.hover_style, &mut style.active_style, &mut style.visited_style]
        .into_iter().flatten()
    {
        state.custom_props = vars.clone();
    }
    root.style = std::sync::Arc::new(style);
    true
}

/// Continue a variable refresh below `root` through the ordinary per-child
/// cascade entry, which re-decides refresh versus restyle for each child.
#[allow(clippy::too_many_arguments)]
fn refresh_children(
    root: &mut WebCore, stylesheet: &Stylesheet, root_font_px: f32,
    ancestors: &mut Vec<AncestorInfo>, child_index: usize, sibling_count: usize,
    type_child_index: usize, type_sibling_count: usize, vw: f32, vh: f32,
    focused_box: u32, keyboard_focus: bool, target_id: u32, document_url: &str,
    candidates_buf: &mut Vec<usize>, counters: &mut CounterState,
    hover_chain: &std::collections::HashSet<u32>,
    focus_within_chain: &std::collections::HashSet<u32>,
    active_chain: &std::collections::HashSet<u32>,
    siblings: &std::sync::Arc<Vec<SiblingInfo>>, prev_siblings: &[SiblingInfo],
    share_cache: &mut ShareCache, mut precomputed: Option<&mut MatchMap>,
) {
    if root.children.is_empty() { return; }
    ancestors.push(AncestorInfo { shadow_host: false,
        focus_host: super::matching::is_focus_host(root, focused_box, focus_within_chain),
        tag: root.tag.clone(),
        namespaces: root.namespaces.clone(),
        attributes: std::sync::Arc::new(root.attributes.clone()),
        auto_direction: super::matching::auto_direction(root),
        child_index, sibling_count, type_child_index, type_sibling_count,
        node_id: root.node_id,
        siblings: siblings.clone(),
        prev_siblings: super::matching::ancestor_sibling_fallback(siblings, child_index, prev_siblings),
    });
    let parent = root.style.clone();
    let type_positions = super::matching::expanded_name_positions(root.children.iter());
    let n_children = root.children.len();
    let n_elements = root.children.iter().filter(|child| child.is_element()).count();
    let records = std::sync::Arc::new(root.children.iter().filter(|child| child.is_element())
        .map(SiblingInfo::from_node).collect::<Vec<_>>());
    let mut element_position = 0usize;
    for i in 0..n_children {
        let (_, rest) = root.children.split_at_mut(i);
        let (child, after) = rest.split_first_mut().unwrap();
        let is_element = child.is_element();
        let position = element_position;
        if is_element { element_position += 1; }
        if !child.cascade_dirty && !child.has_dirty_descendant
            && (!is_element || std::sync::Arc::ptr_eq(&child.style.custom_props, &parent.custom_props))
        { continue; }
        let (ci, ns) = if is_element { (position, n_elements) } else { (i, n_children) };
        let (previous, next) = if is_element {
            (&records[..position], &records[position.saturating_add(1)..])
        } else { (&[][..], &[][..]) };
        let after_nodes: Vec<&WebCore> = if precomputed.as_ref()
            .is_some_and(|matches| child.node_id != 0 && matches.contains_key(&child.node_id))
        { Vec::new() } else { after.iter().collect() };
        apply_cascade_inner(child, stylesheet, Some(&parent), root_font_px, ancestors, ci, ns,
            type_positions[i].0, type_positions[i].1, vw, vh, focused_box, keyboard_focus,
            target_id, document_url, &parent.custom_props, candidates_buf, counters, hover_chain,
            focus_within_chain, active_chain, previous, &records, next, &after_nodes, share_cache,
            precomputed.as_deref_mut(), None);
        blockify_for_parent(&parent, &mut child.style);
    }
    ancestors.pop();
}

/// css-lists-3 §4.4: a `::before`/`::after` with `display: list-item`
/// increments `list-item` (done by `apply_element`) and its marker shows
/// that value. Chrome 156 numbers `ol > div::after` list items in sequence
/// with the `li` siblings and a lone `div::before` list item `1.`.
/// Move the `::before::marker`/`::after::marker` rules out of a pseudo's
/// bucket: they style the pseudo's own marker, not the pseudo.
/// css-pseudo-4 §4 / css-lists-3 UA sheet: a `::before::marker` or
/// `::after::marker` is a `::marker` too, so the UA sheet's universal
/// `::marker` rule (`unicode-bidi: isolate; font-variant-numeric:
/// tabular-nums; text-transform: none`) applies to it as to an element's
/// marker; it is cascaded with the nested author rules in the usual origin
/// and specificity order (`apply_nested_marker_style`). The entries are the
/// originating element's own matches of that rule. An author `li::marker`
/// selects the marker of the `li`, not of its pseudo-elements, so only the
/// universal UA rule is taken (Chrome 157 agrees; WPT css-pseudo
/// `marker-font-variant-numeric-default`).
fn ua_universal_marker_rules(marker_matched: &[(u32, usize, Option<u32>)], rules: &[CssRule])
    -> Vec<(u32, usize, Option<u32>)> {
    marker_matched.iter().copied().filter(|&(specificity, index, _)| !is_author_origin(specificity)
        && matches!(rules[index].original_selector.trim(), "::marker" | "*::marker")).collect()
}

fn take_nested_marker_rules(matched: &mut Vec<(u32, usize, Option<u32>)>, rules: &[CssRule])
    -> Vec<(u32, usize, Option<u32>)> {
    if !matched.iter().any(|(_, index, _)| rules[*index].nested_marker) { return Vec::new(); }
    let (nested, own) = std::mem::take(matched).into_iter()
        .partition(|(_, index, _)| rules[*index].nested_marker);
    *matched = own;
    nested
}

/// css-pseudo-4 §4: a `::before`/`::after` list item has a `::marker` of its
/// own, styled by `::before::marker`/`::after::marker` rules and inheriting
/// from that pseudo-element (WPT css-lists/nested-marker-styling; Chrome 156).
#[allow(clippy::too_many_arguments)]
fn apply_nested_marker_style(
    ps: &mut ComputedStyle, matched: &mut Vec<(u32, usize, Option<u32>)>,
    vars: &crate::types::var_map::VarMap, attrs: &crate::dom::attrs::AttrMap, stylesheet: &Stylesheet,
    context: &PseudoRegistrationContext<'_>, sharing: &mut ShareCache, counters: Option<&mut CounterState>,
) {
    if matched.is_empty() || !ps.is_list_item() { return; }
    let base = std::sync::Arc::new(ps.clone());
    let Some((txt, mut marker)) = build_prepared_pseudo_style_cached(matched, &base, vars, attrs,
        &stylesheet.rules, true, context, sharing) else { return; };
    if let Some(txt) = txt {
        let content = match counters {
            Some(counters) => Some(resolve_generated_content_with_resolver(
                &txt, attrs, &mut marker, &counters.values, stylesheet, &mut counters.styles)),
            None => prepare_candidate_generated_content(&txt, attrs, &mut marker),
        };
        if let Some(content) = content { ps.marker_content = content; }
    }
    force_marker_computed_values(ps, &mut marker);
    ps.marker_style = Some(std::sync::Arc::from(marker));
}

/// Move the `::details-content::before`/`::after`/`::first-letter`/
/// `::first-line` rules out of the `::details-content` bucket: they style the
/// slot box's own pseudo-elements, not the box.
fn take_details_content_nested_rules(matched: &mut Vec<(u32, usize, Option<u32>)>, rules: &[CssRule])
    -> Vec<(u32, usize, Option<u32>)> {
    let nested = |index: usize| rules[index].details_content_pseudo != super::rule::DetailsContentPseudo::None;
    if !matched.iter().any(|(_, index, _)| nested(*index)) { return Vec::new(); }
    let (inner, own) = std::mem::take(matched).into_iter().partition(|(_, index, _)| nested(*index));
    *matched = own;
    inner
}

/// css-pseudo-4 §11: `::details-content` is element-backed, so its box has a
/// `::before`, `::after`, `::first-letter` and `::first-line` of its own,
/// inheriting from it (WPT html/rendering details-pseudo-elements-004/005).
/// `attr()` in their `content` reads the details' attributes (WPT
/// details-content-pseudo-attr). They are stored on the slot style's own
/// pseudo fields, which layout reads off the slot box as off any element.
#[allow(clippy::too_many_arguments)]
fn apply_details_content_nested_styles(
    ps: &mut ComputedStyle, nested: &mut Vec<(u32, usize, Option<u32>)>,
    vars: &crate::types::var_map::VarMap, attrs: &crate::dom::attrs::AttrMap, stylesheet: &Stylesheet,
    context: &PseudoRegistrationContext<'_>, sharing: &mut ShareCache,
) {
    if nested.is_empty() { return; }
    let base = std::sync::Arc::new(ps.clone());
    let of = |kind: super::rule::DetailsContentPseudo| -> Vec<(u32, usize, Option<u32>)> {
        nested.iter().filter(|(_, index, _)| stylesheet.rules[*index].details_content_pseudo == kind).copied().collect()
    };
    let (mut before, mut after) = (of(super::rule::DetailsContentPseudo::Before), of(super::rule::DetailsContentPseudo::After));
    let (mut line, mut letter) = (of(super::rule::DetailsContentPseudo::FirstLine), of(super::rule::DetailsContentPseudo::FirstLetter));
    nested.clear();
    if let Some((Some(txt), mut style)) = build_generated_pseudo_style_cached(&mut before, &base, vars, attrs,
        &stylesheet.rules, context, sharing) {
        ps.before_content = prepare_candidate_generated_content(&txt, attrs, &mut style).unwrap_or_default();
        ps.before_style = Some(std::sync::Arc::from(style));
    }
    if let Some((Some(txt), mut style)) = build_generated_pseudo_style_cached(&mut after, &base, vars, attrs,
        &stylesheet.rules, context, sharing) {
        ps.after_content = prepare_candidate_generated_content(&txt, attrs, &mut style).unwrap_or_default();
        ps.after_style = Some(std::sync::Arc::from(style));
    }
    if let Some((_, style)) = build_prepared_pseudo_style_cached(&mut line, &base, vars, attrs,
        &stylesheet.rules, false, context, sharing) {
        ps.first_line_style = Some(std::sync::Arc::from(style));
    }
    // As for an element: a letter taken from a leading inline `::before`
    // inherits from it, else from the `::first-line` it sits in
    // (css-pseudo-4 §3.2, §3.1.1).
    let letter_parent = ps.before_style.clone()
        .filter(|before| !ps.before_content.trim().is_empty()
            && before.box_.display == Display::Inline && before.box_.float == Float::None
            && matches!(before.box_.position, Position::Static | Position::Relative))
        .or_else(|| ps.first_line_style.clone())
        .unwrap_or(base);
    if let Some((_, style)) = build_prepared_pseudo_style_cached(&mut letter, &letter_parent, vars, attrs,
        &stylesheet.rules, false, context, sharing) {
        ps.first_letter_style = Some(std::sync::Arc::from(style));
    }
}

fn number_pseudo_list_item(ps: &mut ComputedStyle, stylesheet: &Stylesheet, counters: &mut CounterState) {
    if !ps.is_list_item() { return; }
    if let Some(value) = counters.values.get("list-item").and_then(|stack| stack.last()).copied() {
        ps.list_index = value;
    }
    // An authored nested `::marker` content keeps its own text.
    if ps.marker_style.as_deref().is_some_and(|marker|
        !matches!(marker.rare().content.trim(), "" | "normal" | "initial" | "unset")) { return; }
    // Image counter symbols would need the pseudo's own content-part slot.
    if let Some(parts) = resolve_list_style_marker_parts(stylesheet, ps, ps.list_index, &mut counters.styles)
        .filter(|parts| !parts.has_images())
    {
        ps.marker_content = parts.text_content();
    }
}

fn resolve_cascade_after_content(
    root: &mut WebCore,
    stylesheet: &Stylesheet,
    counters: &mut CounterState,
    pending_after: Option<String>,
) {
    if let Some(content) = pending_after {
        let style = std::sync::Arc::make_mut(&mut root.style);
        if let Some(ps) = style.after_style.as_mut().map(std::sync::Arc::make_mut) {
            counters.apply_element(ps);
            number_pseudo_list_item(ps, stylesheet, counters);
            style.after_content =
                resolve_generated_content_with_resolver(&content, &root.attributes, ps, &counters.values, stylesheet, &mut counters.styles);
        }
    }
}

/// Complete a node after its children, balancing the counter scopes opened on entry.
pub(super) fn finish_cascade_node(
    root: &mut crate::types::WebCore,
    stylesheet: &Stylesheet,
    counters: &mut CounterState,
    state: CascadedNodeState,
) {
    let CascadedNodeState {
        previous_style,
        counter_containment,
        pending_after,
        ..
    } = state;
    resolve_cascade_after_content(root, stylesheet, counters, pending_after);

    // Child display values must be resolved before choosing whether generated
    // inline content needs anonymous line boxes around block children.
    build_pseudo_element_boxes(root);

    // Compare final computed styles, not a pseudo-free intermediate against
    // the retained final style. Structural/pseudo dirtiness is never cleared.
    finish_cascade_style(root, previous_style);

    counters.exit_children();
    if counter_containment {
        counters.exit_containment();
    }
}

pub(super) fn mark_cascade_structure_dirty(node: &mut WebCore) {
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
    node.layout.paint_dirty = true;
    node.has_dirty_layout_descendant = true;
    node.layout.cached_intrinsic_w.set(f32::NAN);
}

pub(super) fn cascade_style_invalidates_subtree(previous_style: &ComputedStyle, style: &ComputedStyle) -> bool {
    let display_visibility_changed = matches!(previous_style.box_.display, Display::None)
        != matches!(style.box_.display, Display::None);
    // Box decorations are propagated into descendant inline runs by layout,
    // not inherited into their computed styles. Reusing an unchanged block
    // child's runs would retain the old decoration after its source changes.
    let decorated = |style: &ComputedStyle| style.box_.text_decoration.has_lines();
    let decoration_changed = (decorated(previous_style) || decorated(style))
        && (previous_style.box_.text_decoration != style.box_.text_decoration
            || previous_style.box_.text_decoration_color != style.box_.text_decoration_color
            || previous_style.box_.text_decoration_color.unwrap_or(previous_style.text.color)
                != style.box_.text_decoration_color.unwrap_or(style.text.color)
            || previous_style.box_.text_decoration_style != style.box_.text_decoration_style
            || previous_style.box_.text_decoration_thickness != style.box_.text_decoration_thickness);
    display_visibility_changed || decoration_changed
}

pub(super) fn finish_cascade_style_local(root: &mut WebCore, previous_style: std::sync::Arc<ComputedStyle>) -> bool {
    let style_changed = !std::sync::Arc::ptr_eq(&root.style, &previous_style)
        && root.style.as_ref() != previous_style.as_ref();
    if style_changed || root.layout.last_containing_width <= 0.0 {
        root.layout.layout_dirty = true;
    }
    if !style_changed {
        root.style = previous_style;
    } else if let Some(style) = std::sync::Arc::get_mut(&mut root.style) {
        style.adopt_equal_groups(&previous_style);
    }
    style_changed
}

pub(super) fn finish_cascade_style(root: &mut WebCore, previous_style: std::sync::Arc<ComputedStyle>) -> bool {
    let invalidate = cascade_style_invalidates_subtree(&previous_style, &root.style);
    // CSS Overflow 3 §3.3: the root's `overflow` decides whether the body's
    // propagates to the viewport, so the body's own box (a scroll container
    // that keeps its margins apart, or not) changes with the root's value
    // (WPT css-pseudo `first-letter-width-2` sets the root's overflow).
    if root.tag == "html" && (previous_style.box_.overflow_x != root.style.box_.overflow_x
        || previous_style.box_.overflow_y != root.style.box_.overflow_y)
    {
        for child in root.children.iter_mut().filter(|child| child.tag == "body") {
            mark_layout_node_dirty(child);
        }
    }
    let changed = finish_cascade_style_local(root, previous_style);
    if invalidate { mark_layout_subtree_dirty(root); }
    changed
}

pub(super) fn preserve_cascade_pseudo_layout(pseudo_box: &mut WebCore, existing: &mut WebCore) -> bool {
    if pseudo_box.text != existing.text || !pseudo_box.children.is_empty() || !existing.children.is_empty()
        || !pseudo_box.style.reuses_geometry_from_with_paint_color(&existing.style)
        || !existing.layout.inline_runs.iter().all(|run|
            (run.path.is_empty() || run.path.as_slice() == [0]) && run.metrics.is_some()
                && run.style == *existing.style && run.style.local_inherited_properties == 0
                && run.style.first_line_style.is_none() && run.style.first_letter_style.is_none())
    { return false; }
    pseudo_box.layout = std::mem::take(&mut existing.layout);
    for run in &mut pseudo_box.layout.inline_runs {
        macro_rules! refresh_paint {
            ($($($field:ident).+ => $property:literal),+) => {
                $(if run.style.$($field).+ == existing.style.$($field).+
                    && existing.style.$($field).+ != pseudo_box.style.$($field).+ {
                    super::inherit::copy_property_from_style(&mut run.style, &pseudo_box.style, $property);
                })+
            };
        }
        refresh_paint!(text.color => "color", background.background_color => "background-color",
            border.border_top_color => "border-top-color", border.border_right_color => "border-right-color",
            border.border_bottom_color => "border-bottom-color", border.border_left_color => "border-left-color",
            layout.column_rule_color => "column-rule-color",
            border.outline_color => "outline-color", border.outline_width => "outline-width",
            border.outline_style => "outline-style", border.outline_offset => "outline-offset",
            effects.opacity => "opacity", text.cursor => "cursor", effects.box_shadow => "box-shadow",
            box_.z_index => "z-index", svg_fill => "fill", svg_stroke => "stroke",
            box_.text_decoration_color => "text-decoration-color");
        run.style.border.box_current_color_props = pseudo_box.style.border.box_current_color_props;
    }
    true
}

#[cfg(test)]
mod cascade_node_finish_tests {
    use super::*;

    #[test]
    fn state_variants_order_normal_and_state_rules_by_origin_layer_and_importance() {
        let ink = Color::rgb(33, 36, 39);
        let red = Color::rgb(255, 0, 0);
        for pseudo in ["visited", "hover", "active"] {
            for (css, inline, expected) in [
                (".pill{color:inherit}", "", ink),
                // Keep specificity equal to .pill without changing ancestor
                // colors: global :active also matches the active ancestry.
                (".pill{color:inherit}:where(a):STATE{color:red}", "", red),
                (":where(a):STATE{color:red}.pill{color:inherit}", "", ink),
                ("a:STATE{color:red}.pill{color:inherit}", "", red),
                ("a:STATE{color:red}#film{color:inherit}", "", ink),
                ("@layer low,high;@layer low{#film:STATE{color:red}}@layer high{.pill{color:inherit}}", "", ink),
                ("@layer low,high;@layer low{#film:STATE{color:red!important}}@layer high{.pill{color:inherit!important}}", "", red),
                (".pill{color:inherit!important}a:STATE{color:red}", "", ink),
                (".pill{color:inherit}a:STATE{color:red!important}", "", red),
                ("a:STATE{color:red}", "color:inherit", ink),
                ("a:STATE{color:red!important}", "color:inherit", red),
                ("a:STATE{color:red!important}", "color:inherit!important", ink),
            ] {
                let css = css.replace("STATE", pseudo);
                let html = format!("<!doctype html><style>body{{color:#212427}}\
                    .pill{{display:block;width:80px;border:1px solid}}{css}</style>\
                    <a id=film class=pill href='#film' style='{inline}'>Film</a>");
                let mut renderer = crate::Renderer::new();
                let mut doc = renderer.load_html_vp(&html, 400.0, 160.0);
                let id = doc.get_element_by_id("film").unwrap();
                if pseudo == "active" {
                    doc.active_box = id;
                    doc.style_dirty = true;
                    renderer.layout_engine().layout(&mut doc, 400.0);
                }
                let node = doc.get_node(id).unwrap();
                let state = match pseudo {
                    "visited" => node.style.visited_style.as_deref().expect("visited variant"),
                    "hover" => node.style.hover_style.as_deref().unwrap_or(&node.style),
                    _ => &node.style,
                };
                assert_eq!(state.text.color, expected, "{pseudo}, {css}, inline={inline}");
                for border in [state.border.border_top_color, state.border.border_right_color,
                    state.border.border_bottom_color, state.border.border_left_color] {
                    assert_eq!(border, expected, "state currentColor: {pseudo}, {css}, inline={inline}");
                }
            }
        }
    }

    #[test]
    fn state_active_ancestor_color_inherits_and_restores_without_overlay() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp("<!doctype html><style>\
            body{color:#212427}:active{color:red}\
            .pill{display:block;width:80px;border:1px solid;color:inherit}\
            </style><a id=film class=pill href='#film'>Film</a>", 400.0, 160.0);
        let id = doc.get_element_by_id("film").unwrap();
        let body = doc.query_selector("body").unwrap();
        for active in [true, false, true, false] {
            doc.set_active_target(if active { id } else { 0 });
            renderer.layout_engine().layout(&mut doc, 400.0);
            let expected = if active { Color::rgb(255, 0, 0) } else { Color::rgb(33, 36, 39) };
            assert_eq!(doc.get_node(body).unwrap().style.text.color, expected,
                "global :active must match ancestors, active={active}");
            let style = &doc.get_node(id).unwrap().style;
            assert_eq!(style.text.color, expected, "link inherits active ancestor ink");
            for border in [style.border.border_top_color, style.border.border_right_color,
                style.border.border_bottom_color, style.border.border_left_color] {
                assert_eq!(border, expected, "active ancestor currentColor, active={active}");
            }
        }
    }

    #[test]
    fn state_current_color_borders_survive_click_hover_and_leave() {
        use crate::dom::HtmlEventType;
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp("<!doctype html><style>\
            body{margin:0;color:#212427}nav{display:flex;gap:16px;padding:16px}\
            .pill{display:flex;width:100px;padding:8px;border:1px solid;color:inherit}\
            .pill p{margin:0}.pill:hover{background:#defef6}\
            #explicit{border-right-color:red;border-bottom-color:transparent}\
            </style><nav><a id=film class=pill href='#film'><p>Film</p></a>\
            <a id=science class=pill href='#science'><p>Science</p></a>\
            <a id=explicit class=pill href='#explicit'><p>Explicit</p></a></nav>\
            <div id=off style='height:60px'></div>", 640.0, 160.0);
        let mut frame = crate::frame::EngineFrame::new(doc, 640.0, 160.0);
        frame.update_frame();
        for (target, event) in [
            ("film", HtmlEventType::MouseMove),
            ("film", HtmlEventType::MouseDown),
            ("film", HtmlEventType::MouseUp),
            ("science", HtmlEventType::MouseMove),
            ("off", HtmlEventType::MouseMove),
        ] {
            let node = frame.doc.get_node(frame.doc.get_element_by_id(target).unwrap()).unwrap();
            let rect = node.layout.border_rect;
            frame.doc.process_mouse_event(event, (rect.x + 4.0, rect.y + 4.0), 0);
            frame.update_frame();
            for name in ["film", "science", "explicit"] {
                let node = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
                assert!(node.style.hover_style.is_some());
                assert!(node.style.visited_style.is_some());
                for (variant, style) in [
                    ("normal", Some(node.style.as_ref())),
                    ("hover", node.style.hover_style.as_deref()),
                    ("active", node.style.active_style.as_deref()),
                    ("visited", node.style.visited_style.as_deref()),
                ] {
                    let Some(style) = style else { continue; };
                    let ink = Color::rgb(33, 36, 39);
                    assert_eq!(style.text.color, ink, "{target}/{event:?}: {name} {variant}");
                    assert_eq!(style.border.border_top_color, ink, "{target}/{event:?}: {name} {variant}");
                    assert_eq!(style.border.border_left_color, ink, "{target}/{event:?}: {name} {variant}");
                    assert_eq!(style.border.border_right_color, if name == "explicit" {
                        Color::rgb(255, 0, 0)
                    } else { ink }, "{target}/{event:?}: {name} {variant}");
                    assert_eq!(style.border.border_bottom_color, if name == "explicit" {
                        Color::TRANSPARENT
                    } else { ink }, "{target}/{event:?}: {name} {variant}");
                }
            }
        }
        assert!(frame.doc.visited_urls.contains("#film"), "must exercise click-to-visited publication");
    }

    fn state(previous_style: std::sync::Arc<ComputedStyle>) -> CascadedNodeState {
        CascadedNodeState {
            previous_style,
            root_font_px: 16.0,
            local_vars: None,
            counter_containment: false,
            pending_after: None,
        }
    }

    #[test]
    fn sharing_key_keeps_parent_identity_alive_until_cache_drop() {
        let parent = std::sync::Arc::new(ComputedStyle::default());
        let weak = std::sync::Arc::downgrade(&parent);
        let child = WebCore::new("span");
        let mut cache = ShareCache::new();
        let key = cascade_child_share_key(&child, &Stylesheet::default(), 1, &parent,
            0, &HashSet::new(), &HashSet::new(), &mut Vec::new(), &mut cache).unwrap();
        drop(parent);
        assert!(weak.upgrade().is_some());
        assert_eq!(cache.parent_styles.len(), 1);
        assert!(cache.parent_styles.contains_key(&key.0));
        drop(cache);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn finish_retains_equal_style_identity_and_existing_layout_dirtiness() {
        for dirty in [false, true] {
            let mut node = WebCore::new("div");
            let previous = node.style.clone();
            node.style = std::sync::Arc::new((*previous).clone());
            node.layout.last_containing_width = 100.0;
            node.layout.layout_dirty = dirty;
            let mut counters = CounterState::default();
            counters.enter_children();
            finish_cascade_node(&mut node, &Stylesheet::default(), &mut counters,
                state(previous.clone()));
            assert!(std::sync::Arc::ptr_eq(&node.style, &previous));
            assert_eq!(node.layout.layout_dirty, dirty);
        }
    }

    #[test]
    fn finish_display_visibility_change_dirties_descendant_layout() {
        let mut node = WebCore::new("div");
        let previous = node.style.clone();
        std::sync::Arc::make_mut(&mut node.style).box_.display = Display::None;
        node.layout.last_containing_width = 100.0;
        node.layout.layout_dirty = false;
        let mut child = WebCore::new("span");
        child.layout.layout_dirty = false;
        node.children.push(child);
        let mut counters = CounterState::default();
        counters.enter_children();
        finish_cascade_node(&mut node, &Stylesheet::default(), &mut counters, state(previous));
        assert!(node.layout.layout_dirty);
        assert!(node.children[0].layout.layout_dirty);
    }
}

#[cfg(test)]
mod container_probe_source_inputs_tests {
    use super::*;

    fn source(html: &str) -> WebCore {
        let doc = crate::html::parse_html_with_hooks_defer_cascade(html, "", |_, _| {});
        crate::dom::query_selector(&doc.root, "#case").unwrap().clone()
    }

    // Same node-entry machinery and complete MatchSets as the candidate, but
    // preserve all real source fields on the isolated oracle node. No child
    // cascading, synthetic text flattening, or post-cascade direction repair.
    fn full_source_entry(node: &WebCore, stylesheet: &Stylesheet,
        matches: MatchSets, parent: &std::sync::Arc<ComputedStyle>) -> std::sync::Arc<ComputedStyle>
    {
        let mut node = node.clone();
        let mut matches = HashMap::from([(node.node_id, matches)]);
        let query = QueryContainerSizes { width: Some(320.0), height: Some(160.0),
            inline: Some(320.0), block: Some(160.0), fallback_vertical: false };
        let mut sharing = ShareCache::new();
        sharing.query_font = Some(query);
        sharing.pseudo_query_font = Some(query);
        sharing.inherited_styles.register_parent(parent);
        let mut candidates = Vec::new();
        let mut counters = CounterState::default();
        let empty = HashSet::new();
        apply_cascade_node(&mut node, stylesheet, Some(parent.as_ref()), 16.0, &[],
            0, 1, 0, 1, 640.0, 400.0, 0, false, 0, "", &parent.custom_props,
            &mut candidates, &mut counters, &empty, &empty, &empty,
            &[], &Default::default(), &[], &[], &mut sharing, Some(&mut matches), None,
            CascadeEvaluation::DocumentOrder);
        node.style
    }

    fn check(node: &WebCore, expected_direction: Direction) {
        let sheet = Stylesheet::default();
        let parent = std::sync::Arc::new(ComputedStyle::default());
        let expected = full_source_entry(node, &sheet, MatchSets::default(), &parent);
        assert_eq!(expected.text.direction, expected_direction, "canonical source oracle {}", node.tag);
        let query = QueryContainerSizes { width: Some(320.0), height: Some(160.0),
            inline: Some(320.0), block: Some(160.0), fallback_vertical: false };
        let actual = container_cascade_candidate(node, &sheet, MatchSets::default(),
            Some(&parent), &[], query, query, 16.0, 640.0, 400.0, &mut ShareCache::new());
        assert_eq!(actual.as_ref(), expected.as_ref(), "full candidate {} {:?}", node.tag, node.attributes);
    }

    #[test]
    fn container_probe_source_inputs_auto_direction_uses_actual_text_and_raw_descendants() {
        for (html, direction) in [
            ("<p id=case dir=auto>\u{05d0}\u{05d1} text</p>", Direction::RTL),
            ("<p id=case dir=auto><span>\u{0627}\u{0644}</span></p>", Direction::RTL),
            ("<p id=case dir=auto><!--Latin--><script>Latin</script><style>Latin</style><span>\u{05d0}</span></p>", Direction::RTL),
            ("<p id=case dir=auto><bdi>Latin</bdi><textarea>Latin</textarea><span dir=ltr>Latin</span><b>\u{05d0}</b></p>", Direction::RTL),
            ("<p id=case dir=auto><span>Latin</span><span>\u{05d0}</span></p>", Direction::LTR),
            ("<bdi id=case><span>\u{05d0}</span></bdi>", Direction::RTL),
            ("<bdi id=case dir=invalid><span>\u{05d0}</span></bdi>", Direction::RTL),
            ("<bdi id=case dir=ltr><span>\u{05d0}</span></bdi>", Direction::LTR),
        ] { check(&source(html), direction); }
    }

    #[test]
    fn container_probe_source_inputs_live_value_is_not_the_authored_value_or_descendant_text() {
        for html in ["<input id=case dir=auto type=text value=Latin>",
            "<textarea id=case dir=auto>Latin</textarea>"] {
            let mut node = source(html);
            node.value_state = Some("\u{05d0}\u{05d1}".into());
            check(&node, Direction::RTL);
            node.value_state = Some(String::new());
            check(&node, Direction::LTR);
        }
        for html in ["<input id=case dir=auto type=text value='\u{05d0}'>",
            "<textarea id=case dir=auto>\u{05d0}</textarea>"] {
            let mut node = source(html);
            node.value_state = None;
            check(&node, Direction::RTL);
            node.value_state = Some(String::new());
            check(&node, Direction::LTR);
        }
        let mut checkbox = source("<input id=case dir=auto type=checkbox value=Latin>");
        checkbox.value_state = Some("\u{05d0}".into());
        check(&checkbox, Direction::LTR);
    }

    #[test]
    fn container_probe_source_inputs_direction_hint_does_not_rewrite_attributes_or_author_priority() {
        let node = source("<p id=case class=subject dir=auto>\u{05d0}</p>");
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(".subject{direction:ltr}.subject::before{content:attr(dir)}");
        sheet.rebuild_index();
        let mut sets = MatchSets::default();
        for (index, rule) in sheet.rules.iter().enumerate() {
            match rule.pseudo_element {
                PseudoElement::None => sets.matched.push((rule.specificity, index, None)),
                PseudoElement::Before => sets.before_matched.push((rule.specificity, index, None)),
                _ => {}
            }
        }
        let parent = std::sync::Arc::new(ComputedStyle::default());
        let expected = full_source_entry(&node, &sheet, sets.clone(), &parent);
        assert_eq!(expected.text.direction, Direction::LTR, "author declaration overrides the HTML hint");
        assert_eq!(expected.before_content, "auto", "attr() sees authored source, not computed direction");
        let query = QueryContainerSizes { width: Some(320.0), height: Some(160.0),
            inline: Some(320.0), block: Some(160.0), fallback_vertical: false };
        let actual = container_cascade_candidate(&node, &sheet, sets, Some(&parent),
            &[], query, query, 16.0, 640.0, 400.0, &mut ShareCache::new());
        assert_eq!(actual.as_ref(), expected.as_ref());
    }

    #[test]
    fn container_probe_source_inputs_parser_suppression_preserves_the_canonical_entry_guard() {
        let mut node = source("<div id=case>source payload</div>");
        node.parser_suppressed = true;
        let sheet = Stylesheet::default();
        let parent = std::sync::Arc::new(ComputedStyle::default());
        let expected = full_source_entry(&node, &sheet, MatchSets::default(), &parent);
        assert_eq!(expected.box_.display, Display::None);
        let actual = container_cascade_candidate(&node, &sheet, MatchSets::default(), Some(&parent),
            &[], QueryContainerSizes::default(), QueryContainerSizes::default(),
            16.0, 640.0, 400.0, &mut ShareCache::new());
        assert_eq!(actual.as_ref(), expected.as_ref());
    }
}

#[cfg(test)]
mod presentational_hint_dependency_tests {
    use super::*;

    #[test]
    fn table_cellpadding_hint_html_integer_grammar_and_nearest_table() {
        let cell = WebCore::new("td");
        assert!(cell.attributes.is_empty());
        for (source, expected) in [("0", Some(0.0)), ("-0", Some(0.0)),
            (" \t+4tail", Some(4.0)), ("7%", Some(7.0)), ("3.5", Some(3.0)),
            ("1e2", Some(1.0)), ("1px", Some(1.0)), ("", None), ("-1", None),
            ("auto", None), ("var(--pad)", None), ("calc(2 + 3)", None)] {
            let mut table = WebCore::new("table");
            table.attributes.insert("cellpadding", source);
            let mut style = ComputedStyle::default();
            apply_property(&mut style, "padding", "1px");
            apply_presentational_hints(&mut style, &cell, &[projected_ancestor_info(&table)], &crate::types::var_map::VarMap::new());
            for padding in [&style.spacing.padding_top, &style.spacing.padding_right, &style.spacing.padding_bottom, &style.spacing.padding_left] {
                assert_eq!(*padding, CssLength::Px(expected.unwrap_or(1.0)), "{source:?}");
            }
        }
        let mut outer = WebCore::new("table");
        outer.attributes.insert("cellpadding", "9");
        for inner_value in [None, Some("invalid"), Some("4")] {
            let mut inner = WebCore::new("table");
            if let Some(value) = inner_value { inner.attributes.insert("cellpadding", value); }
            let ancestors = [projected_ancestor_info(&outer), projected_ancestor_info(&inner)];
            for tag in ["td", "th", "div"] {
                let mut style = ComputedStyle::default();
                apply_property(&mut style, "padding", "1px");
                apply_presentational_hints(&mut style, &WebCore::new(tag), &ancestors, &crate::types::var_map::VarMap::new());
                assert_eq!(style.spacing.padding_top, CssLength::Px(
                    if tag != "div" && inner_value == Some("4") { 4.0 } else { 1.0 }));
            }
        }
    }

    #[test]
    fn table_cellpadding_hint_computed_candidate_and_normal_source_agree() {
        let mut table = WebCore::new("table");
        table.attributes.insert("cellpadding", "6");
        let ancestors = [projected_ancestor_info(&table)];
        let mut source = WebCore::new("td");
        source.node_id = 42;
        assert!(source.attributes.is_empty());
        let sheet = Stylesheet::default();
        let parent = std::sync::Arc::new(ComputedStyle::default());
        let mut normal = source.clone();
        let mut precomputed = HashMap::from([(42, MatchSets::default())]);
        let mut candidates = Vec::new();
        let mut counters = CounterState::default();
        let mut sharing = ShareCache::new();
        let empty = HashSet::new();
        apply_cascade_node(&mut normal, &sheet, Some(&parent), 16.0, &ancestors,
            0, 1, 0, 1, 800.0, 600.0, 0, false, 0, "", &crate::types::var_map::VarMap::new(),
            &mut candidates, &mut counters, &empty, &empty, &empty,
            &[], &Default::default(), &[], &[], &mut sharing,
            Some(&mut precomputed), None, CascadeEvaluation::DocumentOrder);
        let candidate = container_cascade_candidate(&source, &sheet, MatchSets::default(),
            Some(&parent), &ancestors, QueryContainerSizes::default(), QueryContainerSizes::default(),
            16.0, 800.0, 600.0, &mut ShareCache::new());
        assert_eq!(candidate.spacing.padding_top, CssLength::Px(6.0));
        assert_eq!(candidate.as_ref(), normal.style.as_ref());
        assert!(source.attributes.is_empty());
    }

    #[test]
    fn table_cellpadding_hint_leaf_sharing_requires_ancestor_provenance() {
        let empty = HashSet::new();
        for tag in ["td", "th"] {
            let cell = WebCore::new(tag);
            assert!(!child_can_request_sharing(&cell, 1, &empty, &empty));
        }
        assert!(child_can_request_sharing(&WebCore::new("span"), 1, &empty, &empty),
            "ordinary attribute-less leaves keep their sharing admission");
    }

    #[test]
    fn presentational_hint_dependency_uses_canonical_declaration_classifier() {
        for (name, value, axes) in [
            ("font-size", "2vw", 1), ("font-size", "calc(2vw + 1vh)", 3),
            ("font-size", "2vi", 7), ("font-size", "2cqw", 1),
            ("stroke-dasharray", "2vw 1vh", 3), ("stroke-dashoffset", "3vh", 2),
            ("font-size", "20", 0), ("font-size", "150%", 0),
            ("stroke-dasharray", "2px 3px", 0),
        ] {
            let mut node = WebCore::new("svg");
            node.attributes.insert(name, value);
            let mut style = ComputedStyle::default();
            apply_presentational_hints(&mut style, &node, &[], &crate::types::var_map::VarMap::new());
            assert_eq!(style.rare().viewport_style_axes, axes, "{name}: {value}");
            assert_eq!(axes, super::super::stylesheet::viewport_declaration_axes(node.attributes.iter()));
        }
    }

    #[test]
    fn presentational_hint_dependency_selected_picture_dimensions_stay_deferred() {
        let mut node = WebCore::new("img");
        node.attributes.insert("width", "12");
        node.attributes.insert("height", "13");
        node.selected_source_dimensions = Some(std::sync::Arc::new(crate::types::ImageDimensionHints {
            width: Some(CssLength::Percent(50.0)), height: Some(CssLength::Px(40.0)),
        }));
        let mut style = ComputedStyle::default();
        apply_presentational_hints(&mut style, &node, &[], &crate::types::var_map::VarMap::new());
        assert_eq!(style.box_.width, CssLength::Percent(50.0));
        assert_eq!(style.box_.height, CssLength::Px(40.0));
        assert_eq!(style.rare().viewport_style_axes, 0);
    }

    #[test]
    fn presentational_hint_dependency_resolves_vars_without_admitting_html_svg_hints() {
        let vars = crate::types::var_map::VarMap::from([("--size".into(), "2vw".into()),
            ("--dash".into(), "3vh".into())]);
        for (tag, expected) in [("svg", 3), ("div", 0)] {
            let mut node = WebCore::new(tag);
            node.attributes.insert("font-size", "var(--size)");
            node.attributes.insert("stroke-dashoffset", "var(--dash)");
            let mut style = ComputedStyle::default();
            apply_presentational_hints(&mut style, &node, &[], &vars);
            assert_eq!(style.rare().viewport_style_axes, expected, "{tag}");
        }
    }

    #[test]
    fn svg_whitespace_presentation_hint_uses_shared_cascade_and_namespace_boundary() {
        let vars = crate::types::var_map::VarMap::from([("--policy".into(), "pre".into())]);
        for (tag, projected, expected) in [
            ("svg", false, WhiteSpace::Pre),
            ("text", true, WhiteSpace::Pre),
            ("div", false, WhiteSpace::Normal),
        ] {
            let mut node = WebCore::new(tag);
            if projected { node.svg_tree_path = Some(vec![0]); }
            node.attributes.insert("white-space", "var(--policy)");
            let mut style = ComputedStyle::default();
            apply_presentational_hints(&mut style, &node, &[], &vars);
            assert_eq!(style.text.white_space, expected, "{tag}");
            apply_property(&mut style, "white-space", "normal");
            assert_eq!(style.text.white_space, WhiteSpace::Normal, "author value wins");
        }
        let mut projected = WebCore::new("text");
        projected.svg_tree_path = Some(vec![0]);
        projected.attributes.insert("white-space", "pre !important");
        let mut style = ComputedStyle::default();
        apply_presentational_hints(&mut style, &projected, &[], &vars);
        assert_eq!(style.text.white_space, WhiteSpace::Normal, "hints parse values, not declarations");
        projected.attributes.remove("white-space");
        projected.attributes.insert("white-space-collapse", "preserve");
        apply_presentational_hints(&mut style, &projected, &[], &vars);
        assert_eq!(style.text.white_space, WhiteSpace::Normal,
            "SVG 2 does not define a white-space-collapse presentation attribute");
    }
}

pub(super) fn svg_hint_integration_boundary(tag: &str) -> bool {
    matches!(tag, "svg" | "foreignobject" | "foreignObject" | "desc" | "title")
}

pub(super) fn accepts_svg_presentational_hints(
    node: &WebCore, nearest_boundary: Option<&str>,
) -> bool {
    node.tag == "svg" || (node.svg_tree_path.is_some()
        && nearest_boundary.is_none_or(|tag| tag == "svg"))
}

fn apply_presentational_hints(
    style: &mut ComputedStyle,
    root: &crate::types::WebCore,
    ancestors: &[AncestorInfo],
    vars: &crate::types::var_map::VarMap,
) {
    crate::html::apply_replaced_dimension_hints(style, root);
    // HTML §15.3.10: a `th` whose parent's `text-align` is the initial value
    // is centred; otherwise it inherits (WPT css-tables `th-text-align`). The
    // UA rule cannot see the parent's value, so this runs as the first hint,
    // where `text-align` still holds the inherited value; the `align`
    // attribute and author rules apply after it.
    if root.tag == "th" && style.text.text_align == TextAlign::Start {
        apply_property(style, "text-align", "center");
    }
    // HTML rendering §15.3.3 (The page): the body element's margins, from
    // its own attributes, else its container frame's (child documents).
    if root.tag == "body" && let Some(html) = ancestors.last().filter(|parent| parent.tag == "html") {
        crate::html::apply_body_margin_hints(style, root, html.namespaces.container_frame_margins());
    }
    // HTML rendering: cellpadding maps to pixel padding on cells belonging
    // to this table. It is a pre-author hint, not a layout-time override of
    // values that happen to equal the UA's 1px default. Stop at the nearest
    // table even when its attribute is absent or invalid.
    if matches!(root.tag.as_str(), "td" | "th") {
        if let Some(padding) = ancestors.iter().rev().find(|ancestor| ancestor.tag == "table")
            .and_then(|table| table.attributes.get("cellpadding"))
            .and_then(|value| crate::html::forms::parse_non_negative_integer(value))
        {
            let padding = CssLength::Px(padding as f32);
            style.spacing.padding_top = padding.clone();
            style.spacing.padding_right = padding.clone();
            style.spacing.padding_bottom = padding.clone();
            style.spacing.padding_left = padding;
        }
    }
    // Projected foreignObject HTML also carries a native-tree path. The nearest
    // integration boundary, not that path alone, determines SVG presentation hints.
    let svg_hints = accepts_svg_presentational_hints(root,
        ancestors.iter().rev().map(|ancestor| ancestor.tag.as_str())
            .find(|tag| svg_hint_integration_boundary(tag)));
    for (attr, val) in root.attributes.iter() {
        match attr.as_str() {
            "pathlength" | "pathLength" if svg_hints
                && matches!(root.tag.as_str(), "path" | "circle" | "ellipse" | "line" | "polygon" | "polyline" | "rect") =>
            {
                if let Some(length) = super::svg_props::path_length_hint(val) {
                    apply_property(style, "path-length", &format!("{length}px"));
                }
            }
            "fill" | "stroke" | "fill-opacity" | "stroke-opacity" | "mask-type" | "vector-effect" | "flood-color" | "flood-opacity" | "stop-color" | "stop-opacity" | "lighting-color" | "color-interpolation-filters" | "color-interpolation" | "stroke-dasharray" | "stroke-dashoffset"
                | "stroke-width" | "stroke-linecap" | "stroke-linejoin" | "stroke-miterlimit" | "fill-rule" | "opacity"
                | "clip-rule" | "paint-order" | "text-anchor" | "dominant-baseline" | "marker-start" | "marker-mid" | "marker-end"
                | "font-family" | "font-weight" | "font-style" | "white-space" | "direction" | "unicode-bidi"
                // SVG 2 §6.6 lists `overflow` as a presentation attribute: it
                // must beat the UA `overflow: hidden` on nested viewports.
                | "overflow"
                // SVG 2 §6.6 also lists `text-overflow` (it applies to a
                // foreignObject's lines: WPT svg/styling
                // `text-overflow-presentation-attribute-foreignobject`).
                | "text-overflow"
                // The rest of SVG 2 §6.6's straight mappings for supported
                // properties (`color` is the unguarded arm below).
                // `shape-rendering`, `alignment-baseline`, `baseline-shift`
                // and `color-rendering` are not supported properties, so
                // they map no attribute either.
                | "cursor" | "letter-spacing" | "word-spacing" | "text-decoration" | "text-rendering"
                | "image-rendering" | "font-stretch" | "font-variant" | "pointer-events" | "visibility"
                | "display" | "font-size-adjust" if svg_hints => {
                let mut value = resolve_var_references(val, vars);
                // SVG 2 §6.6: a presentation attribute takes a unitless
                // number where its property takes a `<length>` (WPT
                // `presentation-attributes-relevant`: `word-spacing="1"`).
                if matches!(attr.as_str(), "letter-spacing" | "word-spacing")
                    && value.trim().parse::<f32>().is_ok_and(f32::is_finite)
                {
                    value = format!("{}px", value.trim());
                }
                let axes = super::stylesheet::viewport_declaration_axes(std::iter::once((attr, &value)));
                if axes != 0 { style.rare_mut().viewport_style_axes |= axes; }
                apply_property(style, attr, &value);
            }
            // SVG 2 §11.7.2: `writing-mode` is a presentation attribute of
            // `<text>` (SVG 1.1 `tb`/`tb-rl`/`lr` included; Chrome 157 turns
            // `<text writing-mode=tb>`).
            "writing-mode" if svg_hints && root.tag == "text" => {
                apply_property(style, attr, &resolve_var_references(val, vars));
            }
            "font-size" if svg_hints => {
                let value = resolve_var_references(val, vars);
                // Like declarations, eager hint values need their source dependency
                // before font/stroke finalization replaces lengths with pixels.
                let axes = super::stylesheet::viewport_declaration_axes(std::iter::once((attr, &value)));
                if axes != 0 { style.rare_mut().viewport_style_axes |= axes; }
                if let Some(size) = super::calc::parse_nonnegative_number(&value) {
                    apply_css_value(style, properties::PropertyId::FontSize,
                        &crate::types::CssValue::Length(CssLength::Px(size)));
                } else {
                    apply_property(style, attr, &value);
                }
            }
            "value" if root.tag == "li" => {
                if let Some(value) = crate::html::forms::parse_integer(val) {
                    let value = value.clamp(i32::MIN as i64, i32::MAX as i64);
                    apply_property(style, "counter-set", &format!("list-item {value}"));
                }
            }
            "start" if root.tag == "ol" => {
                if let Some(value) = crate::html::forms::parse_integer(val) {
                    let reversed = root.attributes.contains_key("reversed");
                    let value = if reversed {
                        value.saturating_add(1)
                    } else {
                        value.saturating_sub(1)
                    }
                    .clamp(i32::MIN as i64, i32::MAX as i64);
                    let name = if reversed {
                        "reversed(list-item)"
                    } else {
                        "list-item"
                    };
                    apply_property(style, "counter-reset", &format!("{name} {value}"));
                }
            }
            "reversed" if root.tag == "ol" => {
                let start = root
                    .attributes
                    .get("start")
                    .and_then(|value| crate::html::forms::parse_integer(value));
                if start.is_none() {
                    apply_property(style, "counter-reset", "reversed(list-item)");
                    if let Some(reset) = style.counter_reset.first_mut() {
                        reset.html_list_start = true;
                    }
                }
            }
            "align" => {
                if let Some((property, value)) = crate::html::presentational_align_property(root, val) {
                    apply_property(style, property, value);
                }
            }
            "valign" => apply_property(style, "vertical-align", val),
            "bgcolor" => apply_property(style, "background-color", val),
            "color" | "text" => {
                let resolved = resolve_var_references_for_color_scheme(
                    val, vars, &style.text.color_scheme,
                );
                apply_property(style, "color", &resolved);
            }
            "face" => apply_property(style, "font-family", val),
            "size" => match root.tag.as_str() {
                "font" => {
                    let px: f32 = match val.trim() {
                        "1" => 10.0,
                        "2" => 13.0,
                        "3" => 16.0,
                        "4" => 18.0,
                        "5" => 24.0,
                        "6" => 32.0,
                        "7" => 48.0,
                        v => v.parse::<f32>().unwrap_or(16.0),
                    };
                    apply_property(style, "font-size", &format!("{}px", px));
                }
                _ => {}
            },
            "width" | "height" if svg_hints && root.tag == "image" => {
                let value = resolve_var_references(val, vars);
                if let Some(value) = crate::html::presentational::svg_dimension_value(value.trim()) {
                    apply_property(style, attr, &value);
                }
            }
            "width" if crate::html::supports_dimension_presentational_hint(&root.tag, "width") && !crate::html::uses_replaced_dimension_hints(root) => {
                let clean = val.trim().trim_end_matches(';').trim();
                if let Some(value) = crate::html::svg_dimension_hint(&root.tag, clean) {
                    apply_property(style, "width", &value);
                } else if clean.ends_with('%') {
                    apply_property(style, "width", clean);
                } else {
                    let num = clean.strip_suffix("px").unwrap_or(clean).trim();
                    if let Ok(n) = num.parse::<f32>() {
                        apply_property(style, "width", &format!("{}px", n));
                    }
                }
            }
            "height"
                if crate::html::supports_dimension_presentational_hint(&root.tag, "height") && !crate::html::uses_replaced_dimension_hints(root) =>
            {
                let clean = val.trim().trim_end_matches(';').trim();
                if let Some(value) = crate::html::svg_dimension_hint(&root.tag, clean) {
                    apply_property(style, "height", &value);
                } else if clean.ends_with('%') {
                    apply_property(style, "height", clean);
                } else {
                    let num = clean.strip_suffix("px").unwrap_or(clean).trim();
                    if let Ok(n) = num.parse::<f32>() {
                        apply_property(style, "height", &format!("{}px", n));
                    }
                }
            }
            "frameborder" if root.tag == "iframe" => {
                // HTML rendering §15.4.1 (Embedded content): a `frameborder`
                // that parses (rules for parsing integers) to zero or an
                // error sets the four border widths to zero; the UA
                // `border: 2px inset` stays otherwise.
                if crate::html::forms::parse_integer(val).is_none_or(|n| n == 0) {
                    apply_property(style, "border-width", "0");
                }
            }
            "border" if root.tag == "table" => {
                // HTML rendering §15.3.10: an outset border of that many
                // pixels (1px when unparsable) in the separated border model.
                match table_border_attribute_width(val) {
                    0 => apply_property(style, "border", "0px solid transparent"),
                    width => apply_property(style, "border", &format!("{width}px outset")),
                }
            }
            "nowrap" if matches!(root.tag.as_str(), "td" | "th") => {
                apply_property(style, "white-space", "nowrap");
            }
            "cellspacing" => {
                if let Ok(n) = val.parse::<f32>() {
                    apply_property(style, "border-spacing", &format!("{}px", n));
                } else if val.ends_with("px") {
                    apply_property(style, "border-spacing", val);
                }
            }
            "cellpadding" => apply_property(style, "cellpadding", val),
            // HTML §15.3.1: `[dir=ltr i], [dir=rtl i], [dir=auto i]` also
            // get `unicode-bidi: isolate`, so an inline `dir` box reorders
            // as a bidi isolate (WPT css-ruby `ruby-bidi-004`: `<ruby
            // dir=rtl>` holding Arabic-Indic digits).
            "dir" => {
                let value = val.to_ascii_lowercase();
                match value.as_str() {
                    "rtl" => apply_property(style, "direction", "rtl"),
                    "ltr" => apply_property(style, "direction", "ltr"),
                    "auto" => match crate::layout::text::html_auto_direction(root) {
                        Direction::RTL => apply_property(style, "direction", "rtl"),
                        Direction::LTR => apply_property(style, "direction", "ltr"),
                    },
                    _ => {}
                }
                // `bdo[dir]` is `isolate-override`; `textarea[dir=auto]` and
                // `pre[dir=auto]` are `plaintext`.
                if matches!(value.as_str(), "rtl" | "ltr" | "auto") {
                    let bidi = if root.tag == "bdo" { "isolate-override" }
                        else if value == "auto" && matches!(root.tag.as_str(), "textarea" | "pre") { "plaintext" }
                        else { "isolate" };
                    apply_property(style, "unicode-bidi", bidi);
                }
            }
            _ => {}
        }
    }

    if root.tag == "bdi"
        && !root.attributes.get("dir").is_some_and(|dir| {
            dir.eq_ignore_ascii_case("ltr")
                || dir.eq_ignore_ascii_case("rtl")
                || dir.eq_ignore_ascii_case("auto")
        })
    {
        match super::matching::auto_direction(root).unwrap_or(Direction::LTR) {
            Direction::RTL => apply_property(style, "direction", "rtl"),
            Direction::LTR => apply_property(style, "direction", "ltr"),
        }
    }
    if super::matching::default_ltr_telephone(&root.tag, &root.attributes) {
        apply_property(style, "direction", "ltr");
    }

    if matches!(root.tag.as_str(), "td" | "th") {
        // Cells of the nearest table with a non-zero border get 1px inset.
        let has_table_border = ancestors.iter().rev().find(|a| a.tag == "table")
            .and_then(|table| table.attributes.get("border"))
            .is_some_and(|value| table_border_attribute_width(value) > 0);
        if has_table_border {
            apply_property(style, "border", "1px inset");
        }
    }
}

/// HTML `table[border]`: a non-negative integer, or 1 when it does not parse.
fn table_border_attribute_width(value: &str) -> u32 {
    crate::html::forms::parse_non_negative_integer(value).unwrap_or(1)
}

#[cfg(test)]
mod svg_font_presentation_tests {
    #[test]
    fn svg_font_attributes_use_common_cascade_and_relative_inheritance() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp("<!doctype html><style>html{font-size:20px}#override{font-size:18px;font-weight:400;font-style:normal;font-family:serif}</style><svg font-size='26' font-family='monospace' font-weight='550' font-style='italic'><text id='base'>Base</text><g font-size='150%'><text id='relative'>Relative</text><text id='em' font-size='2em'>Em</text></g><text id='rem' font-size='2rem'>Rem</text><text id='override' font-size='40' font-weight='800' font-style='italic' font-family='monospace'>Override</text><text id='inline' font-size='40' style='font-size:22px'>Inline</text></svg>", 500.0, 300.0);
        for (id, size) in [("base", "26px"), ("relative", "39px"), ("em", "78px"),
            ("rem", "40px"), ("override", "18px"), ("inline", "22px")] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property_current(node, "font-size"), size, "{id}");
        }
        let base = doc.get_element_by_id("base").unwrap();
        for (property, expected) in [("font-family", "monospace"), ("font-weight", "550"),
            ("font-style", "italic")] {
            assert_eq!(doc.computed_style_property_current(base, property), expected);
        }
        let override_node = doc.get_element_by_id("override").unwrap();
        for (property, expected) in [("font-family", "serif"), ("font-weight", "400"),
            ("font-style", "normal")] {
            assert_eq!(doc.computed_style_property_current(override_node, property), expected);
        }
    }

    #[test]
    fn svg_font_hints_do_not_leak_into_html_integration_points() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp("<!doctype html><style>body{font-size:20px}</style><div id='outside' font-size='99' font-weight='900'>HTML</div><svg font-size='26'><foreignObject><div id='foreign' font-size='99' font-weight='900'>HTML<svg><text id='nested' font-size='32'>SVG</text></svg></div></foreignObject></svg>", 500.0, 300.0);
        for (id, size) in [("outside", "20px"), ("foreign", "26px"), ("nested", "32px")] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property_current(node, "font-size"), size, "{id}");
        }
        for id in ["outside", "foreign"] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property_current(node, "font-weight"), "400", "{id}");
        }
    }

    #[test]
    fn svg_font_size_hints_reject_invalid_css_and_accept_unitless_user_lengths() {
        let mut renderer = crate::Renderer::new();
        for (value, size) in [("26", "26px"), ("2.6e1", "26px"), ("26px", "26px"),
            ("calc(20px + 6px)", "26px"), ("0", "0px"), ("-26", "20px"),
            ("-26px", "20px"), ("-10%", "20px"), ("26 !important", "20px"),
            ("26px trailing", "20px"), ("auto", "20px"), ("NaN", "20px")] {
            let doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{font-size:20px}}</style><svg><text id='t' font-size='{value}'>Text</text></svg>"), 300.0, 100.0);
            let id = doc.get_element_by_id("t").unwrap();
            assert_eq!(doc.computed_style_property_current(id, "font-size"), size, "{value}");
        }
        for invalid in ["26", "-26px", "-10%", "auto", "none", "fit-content(20px)"] {
            assert!(crate::css::parse_font_size_checked(invalid).is_none(), "{invalid}");
        }
    }
}
