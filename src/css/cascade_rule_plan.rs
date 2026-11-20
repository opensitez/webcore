//! Pass-local preparation only; computed values still use the canonical cascade.

use super::*;
use std::sync::Arc;

type RuleMatch = (u32, usize, Option<u32>);
const MAX_PLAN_RULES: usize = 65_536;
const MAX_PLANS: usize = 4096;
// Retained Vec/String backing capacity only; excludes Arc and allocator overhead.
const MAX_CONTEXT_PAYLOAD_BYTES: usize = 8 * 1024;

fn context_payload_backing_bytes(values: &Vec<(String, String)>) -> Option<usize> {
    values.iter().try_fold(
        values.capacity().checked_mul(std::mem::size_of::<(String, String)>())?,
        |bytes, (name, value)| bytes.checked_add(name.capacity())?.checked_add(value.capacity()),
    )
}
type CompiledDeclarations = super::super::rule::SharedCssPreparation<Vec<(properties::PropertyId, CssValue)>>;

#[derive(Clone)]
pub(super) enum ContextValues {
    Owned(Vec<(String, String)>),
    Shared(Arc<Vec<(String, String)>>),
}

impl ContextValues {
    pub(super) fn as_slice(&self) -> &[(String, String)] {
        match self { Self::Owned(values) => values, Self::Shared(values) => values }
    }

    #[cfg(test)]
    fn as_ref(&self) -> &Vec<(String, String)> {
        match self { Self::Owned(values) => values, Self::Shared(values) => values }
    }

    #[cfg(test)]
    pub(super) fn make_mut(&mut self) -> &mut Vec<(String, String)> {
        match self { Self::Owned(values) => values, Self::Shared(values) => Arc::make_mut(values) }
    }
}

impl PartialEq for ContextValues {
    fn eq(&self, other: &Self) -> bool { self.as_slice() == other.as_slice() }
}
impl Eq for ContextValues {}
impl std::hash::Hash for ContextValues {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(self.as_slice(), state);
    }
}

#[cfg(test)]
thread_local! {
    static REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PREPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static REPLAY_SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static SOURCE_SLOTS_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Preparation scans, slot/inline visits, old-path scans.
    pub(super) static SOURCE_SLOT_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    static APPLICATION_MAPPING_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static APPLICATION_MAPPING_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    pub(super) static PSEUDO_UNCACHED_ORDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static COLOR_SCHEME_PREPARATION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Canonical source iteration and first-compiled declaration search visits.
    pub(super) static COLOR_SCHEME_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    pub(super) static PSEUDO_CONTENT_FACTS_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Source-presence scans and compiled declaration visits.
    pub(super) static PSEUDO_CONTENT_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(super) fn record_pseudo_content_work(index: usize) {
    let mut work = PSEUDO_CONTENT_WORK.get();
    work[index] += 1;
    PSEUDO_CONTENT_WORK.set(work);
}

#[cfg(test)]
pub(super) fn record_source_slot_work(index: usize, count: usize) {
    if !CONTEXT_PAYLOAD_COUNTING.get() { return; }
    SOURCE_SLOT_WORK.with(|work| {
        let mut value = work.get();
        value[index] += count;
        work.set(value);
    });
}

pub(super) fn replay_snapshot(style: &ComputedStyle, needed: bool) -> Option<ComputedStyle> {
    #[cfg(test)]
    let needed = needed || REUSE_DISABLED.with(|flag| flag.get());
    needed.then(|| {
        #[cfg(test)]
        REPLAY_SNAPSHOTS.with(|count| count.set(count.get() + 1));
        style.clone()
    })
}

struct SourceFacts {
    normal: Declarations,
    important: Declarations,
    layer: u32,
    flags: [bool; 4],
    compiled: CompiledDeclarations,
    compiled_important: CompiledDeclarations,
}

struct PseudoContentFacts {
    normal: Declarations,
    important: Declarations,
    compiled: CompiledDeclarations,
    compiled_important: CompiledDeclarations,
    present: bool,
}

impl PseudoContentFacts {
    fn matches(&self, rule: &CssRule) -> bool {
        self.normal.shares_source(&rule.declarations)
            && self.important.shares_source(&rule.important_declarations)
            && self.compiled.shares_preparation(&rule.compiled_decls)
            && self.compiled_important.shares_preparation(&rule.compiled_important)
    }
}

impl SourceFacts {
    fn flags(rule: &CssRule) -> [bool; 4] {
        [
            rule.has_custom_properties,
            rule.has_revert_value,
            rule.has_var_refs,
            !rule.compiled_important.is_empty(),
        ]
    }

    fn matches(&self, rule: &CssRule) -> bool {
        self.layer == rule.layer_rank
            && self.flags == Self::flags(rule)
            && self.normal.shares_source(&rule.declarations)
            && self.important.shares_source(&rule.important_declarations)
            && self.compiled.shares_preparation(&rule.compiled_decls)
            && self.compiled_important.shares_preparation(&rule.compiled_important)
    }
}

pub(super) struct PreparedRulePlan {
    pub normal: Vec<RuleMatch>,
    pub important: Vec<RuleMatch>,
    pub important_custom: Vec<RuleMatch>,
    pub has_custom: bool,
    pub has_revert: bool,
    pub has_vars: bool,
    pub has_explicit_display: bool,
    /// Author rules' effect on widget fallback (css-ui-4 §7.2), in cascade
    /// order: normal declarations, then `!important` ones. `None` = no
    /// relevant declaration; see `cascade::appearance_disabling_effect`.
    pub author_appearance_effect: (Option<bool>, Option<bool>),
    sources: Vec<SourceFacts>,
    variable_sources: std::sync::OnceLock<Option<VariableSources>>,
    context_payload: std::sync::OnceLock<Option<ContextValues>>,
    // Offsets borrow current canonical storage; SourceFacts authenticates both
    // authored and compiled COW owners before a cached plan can be reused.
    application_sources: std::sync::OnceLock<Option<HashMap<(usize, bool), Vec<ApplicationSlot>>>>,
    pseudo_application_sources: std::sync::OnceLock<Option<HashMap<(usize, bool), Vec<ApplicationSlot>>>>,
    color_scheme_sources: std::sync::OnceLock<Option<ColorSchemeSources>>,
}

struct ColorSchemeSources {
    present: bool,
    first_normal_compiled: Vec<Option<usize>>,
}

struct ApplicationSlot {
    authored: usize,
    id: properties::PropertyId,
    compiled: Option<usize>,
}

pub(super) struct ApplicationDeclarations<'a> {
    authored: &'a [(String, String)],
    compiled: &'a [(properties::PropertyId, CssValue)],
    slots: Option<std::slice::Iter<'a, ApplicationSlot>>,
    next_authored: usize,
    next_compiled: usize,
}

impl<'a> ApplicationDeclarations<'a> {
    pub(super) fn uncached(rule: &'a CssRule, important: bool) -> Self {
        Self {
            authored: if important { rule.important_declarations.iter().as_slice() }
                else { rule.declarations.iter().as_slice() },
            compiled: if important { &rule.compiled_important } else { &rule.compiled_decls },
            slots: None, next_authored: 0, next_compiled: 0,
        }
    }
}

impl<'a> Iterator for ApplicationDeclarations<'a> {
    type Item = (&'a String, &'a String, properties::PropertyId,
        Option<&'a (properties::PropertyId, CssValue)>);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(slots) = &mut self.slots {
            let slot = slots.next()?;
            let (name, value) = &self.authored[slot.authored];
            return Some((name, value, slot.id, slot.compiled.and_then(|index| self.compiled.get(index))));
        }
        while let Some((name, value)) = self.authored.get(self.next_authored) {
            self.next_authored += 1;
            if name.starts_with("--") { continue; }
            #[cfg(test)]
            APPLICATION_MAPPING_WORK.with(|work| {
                let mut counts = work.get(); counts[1] += 1; work.set(counts);
            });
            let id = properties::resolve(name);
            let compiled = if id == properties::PropertyId::Unknown { None } else {
                let value = self.compiled.get(self.next_compiled);
                self.next_compiled += 1;
                value
            };
            return Some((name, value, id, compiled));
        }
        None
    }
}

struct SourceSlot {
    specificity: u32,
    rule: usize,
    offset: usize,
}

#[derive(Default)]
struct VariableSources {
    normal_custom: Vec<SourceSlot>,
    important_custom: Vec<SourceSlot>,
    normal_context: Vec<SourceSlot>,
    important_context: Vec<SourceSlot>,
}

impl PreparedRulePlan {
    fn color_scheme_sources(&self, rules: &[CssRule]) -> Option<&ColorSchemeSources> {
        #[cfg(test)]
        if COLOR_SCHEME_PREPARATION_DISABLED.with(|flag| flag.get()) { return None; }
        self.color_scheme_sources.get_or_init(|| {
            if self.normal.len() > 4096 { return None; }
            let mut present = false;
            let mut first_normal_compiled = Vec::with_capacity(self.normal.len());
            for &(_, index, _) in &self.normal {
                let rule = &rules[index];
                if !present {
                    present = rule_color_schemes(rule, false).next().is_some()
                        || rule_color_schemes(rule, true).next().is_some();
                }
                first_normal_compiled.push(first_compiled_color_scheme(rule));
            }
            Some(ColorSchemeSources { present, first_normal_compiled })
        }).as_ref()
    }

    pub(super) fn has_color_scheme_sources(&self, rules: &[CssRule]) -> Option<bool> {
        self.color_scheme_sources(rules).map(|sources| sources.present)
    }

    pub(super) fn first_color_scheme_declaration<'a>(&self, rules: &'a [CssRule], position: usize)
        -> Option<&'a (properties::PropertyId, CssValue)>
    {
        let rule = &rules[self.normal[position].1];
        let offset = if let Some(sources) = self.color_scheme_sources(rules) {
            sources.first_normal_compiled[position]
        } else {
            first_compiled_color_scheme(rule)
        };
        offset.and_then(|offset| rule.compiled_decls.get(offset))
    }

    pub(super) fn application_declarations<'a>(&'a self, rules: &'a [CssRule],
        index: usize, important: bool) -> ApplicationDeclarations<'a> {
        self.application_declarations_for(rules, index, important, false)
    }

    pub(super) fn pseudo_application_declarations<'a>(&'a self, rules: &'a [CssRule],
        index: usize, important: bool) -> ApplicationDeclarations<'a> {
        self.application_declarations_for(rules, index, important, true)
    }

    fn application_declarations_for<'a>(&'a self, rules: &'a [CssRule],
        index: usize, important: bool, pseudo: bool) -> ApplicationDeclarations<'a> {
        #[cfg(not(test))]
        let enabled = true;
        #[cfg(test)]
        let enabled = !APPLICATION_MAPPING_DISABLED.with(|flag| flag.get());
        let storage = if pseudo { &self.pseudo_application_sources } else { &self.application_sources };
        let slots = enabled.then(|| storage.get_or_init(|| {
            let limit = self.normal.len().saturating_mul(8).clamp(64, 4096);
            let mut sources = HashMap::new();
            let mut count = 0;
            for &(_, index, _) in &self.normal {
                let rule = &rules[index];
                if !pseudo && !rule.has_var_refs { continue; }
                for important in [false, true] {
                    if sources.contains_key(&(index, important)) { continue; }
                    let declarations = if important { &rule.important_declarations } else { &rule.declarations };
                    let mut compiled = 0;
                    let mut slots = Vec::new();
                    for (authored, (name, _)) in declarations.iter().enumerate() {
                        if name.starts_with("--") { continue; }
                        count += 1;
                        if count > limit { return None; }
                        #[cfg(test)]
                        APPLICATION_MAPPING_WORK.with(|work| {
                            let mut counts = work.get(); counts[0] += 1; work.set(counts);
                        });
                        let id = properties::resolve(name);
                        let offset = if id == properties::PropertyId::Unknown { None } else {
                            let offset = compiled; compiled += 1; Some(offset)
                        };
                        slots.push(ApplicationSlot { authored, id, compiled: offset });
                    }
                    sources.insert((index, important), slots);
                }
            }
            Some(sources)
        })).and_then(|sources| sources.as_ref())
            .and_then(|sources| sources.get(&(index, important)));
        let rule = &rules[index];
        ApplicationDeclarations {
            authored: if important { rule.important_declarations.iter().as_slice() }
                else { rule.declarations.iter().as_slice() },
            compiled: if important { &rule.compiled_important } else { &rule.compiled_decls },
            slots: slots.map(|slots| slots.iter()), next_authored: 0, next_compiled: 0,
        }
    }

    fn variable_sources(&self, rules: &[CssRule]) -> Option<&VariableSources> {
        // Ordinary plans do not allocate or scan variable metadata. Bound the
        // extra retained offsets relative to the existing retained-rule budget.
        self.variable_sources.get_or_init(|| {
            let limit = self.normal.len().saturating_mul(8).clamp(64, 4096);
            let mut count = 0;
            let mut sources = VariableSources::default();
            for important in [false, true] {
                let order = if important { &self.important } else { &self.normal };
                for &(specificity, index, _) in order {
                    let declarations = if important { &rules[index].important_declarations }
                        else { &rules[index].declarations };
                    for (offset, (name, _)) in declarations.iter().enumerate() {
                        #[cfg(test)]
                        record_source_slot_work(0, 1);
                        let custom = name.starts_with("--");
                        let context = matches!(name.as_str(), "font" | "font-size" | "color" | "writing-mode" | "color-scheme");
                        if !custom && !context { continue; }
                        count += 1;
                        if count > limit { return None; }
                        let slot = SourceSlot { specificity, rule: index, offset };
                        match (important, custom) {
                            (false, true) => sources.normal_custom.push(slot),
                            (true, true) => sources.important_custom.push(slot),
                            (false, false) => sources.normal_context.push(slot),
                            (true, false) => sources.important_context.push(slot),
                        }
                    }
                }
            }
            Some(sources)
        }).as_ref()
    }

    pub(super) fn custom_declarations<'a>(&self, rules: &'a [CssRule],
        inline: Option<&'a (Declarations, Declarations)>) -> Vec<CustomDeclaration<'a>> {
        #[cfg(test)]
        if SOURCE_SLOTS_DISABLED.with(|flag| flag.get()) {
            return collect_custom_declarations(&self.normal, &self.important_custom, rules, inline);
        }
        let Some(sources) = self.variable_sources(rules) else {
            return collect_custom_declarations(&self.normal, &self.important_custom, rules, inline);
        };
        let mut declarations = Vec::new();
        for slot in &sources.normal_custom {
            let rule = &rules[slot.rule];
            let (name, value) = &rule.declarations.iter().as_slice()[slot.offset];
            #[cfg(test)]
            record_source_slot_work(1, 1);
            declarations.push(CustomDeclaration::rule(name, value, rule, slot.specificity, false));
        }
        if let Some((normal, _)) = inline {
            append_inline_custom(&mut declarations, normal, false);
        }
        for author in [true, false] {
            for slot in &sources.important_custom {
                if is_author_origin(slot.specificity) != author { continue; }
                let rule = &rules[slot.rule];
                let (name, value) = &rule.important_declarations.iter().as_slice()[slot.offset];
                #[cfg(test)]
                record_source_slot_work(1, 1);
                declarations.push(CustomDeclaration::rule(name, value, rule, slot.specificity, true));
            }
            if author { if let Some((_, important)) = inline {
                append_inline_custom(&mut declarations, important, true);
            } }
        }
        declarations
    }

    pub(super) fn context_values(&self, rules: &[CssRule],
        inline: Option<&(Declarations, Declarations)>) -> Vec<(String, String)> {
        #[cfg(test)]
        if SOURCE_SLOTS_DISABLED.with(|flag| flag.get()) {
            return registered_context_values(&self.normal, rules, inline);
        }
        let Some(sources) = self.variable_sources(rules) else {
            return registered_context_values(&self.normal, rules, inline);
        };
        let mut values = Vec::new();
        for slot in &sources.normal_context {
            let entry = &rules[slot.rule].declarations.iter().as_slice()[slot.offset];
            #[cfg(test)]
            record_source_slot_work(1, 1);
            values.push(entry.clone());
        }
        if let Some((normal, _)) = inline { append_inline_context(&mut values, normal); }
        for author in [true, false] {
            for slot in &sources.important_context {
                if is_author_origin(slot.specificity) != author { continue; }
                let entry = &rules[slot.rule].important_declarations.iter().as_slice()[slot.offset];
                #[cfg(test)]
                record_source_slot_work(1, 1);
                values.push(entry.clone());
            }
            if author { if let Some((_, important)) = inline {
                append_inline_context(&mut values, important);
            } }
        }
        values
    }

    pub(super) fn shared_context_values(&self, rules: &[CssRule],
        inline: Option<&(Declarations, Declarations)>) -> ContextValues {
        #[cfg(test)]
        if CONTEXT_PAYLOAD_COUNTING.get() { CONTEXT_PAYLOAD_WORK.with(|work| {
            let mut value = work.get(); value[0] += 1; work.set(value);
        }); }
        let fallback = || {
            let values = self.context_values(rules, inline);
            #[cfg(test)]
            {
                record_context_payload_copy(&values);
                if CONTEXT_PAYLOAD_COUNTING.get() { CONTEXT_PAYLOAD_WORK.with(|work| {
                    let mut value = work.get(); value[4] += 1; work.set(value);
                }); }
            }
            ContextValues::Owned(values)
        };
        #[cfg(test)]
        if CONTEXT_PAYLOAD_DISABLED.with(|flag| flag.get())
            || SOURCE_SLOTS_DISABLED.with(|flag| flag.get())
        { return fallback(); }
        // Inline declarations retain their existing origin/importance merge.
        if inline.is_some() { return fallback(); }
        #[cfg(test)]
        let warm = self.context_payload.get().is_some_and(Option::is_some);
        let mut rejected_values = None;
        let payload = self.context_payload.get_or_init(|| {
            let sources = self.variable_sources(rules)?;
            let mut bytes = 0usize;
            for (slots, important) in [(&sources.normal_context, false), (&sources.important_context, true)] {
                for slot in slots {
                    let rule = &rules[slot.rule];
                    let entries = if important { &rule.important_declarations } else { &rule.declarations };
                    let (name, value) = &entries.iter().as_slice()[slot.offset];
                    bytes = bytes.checked_add(std::mem::size_of::<(String, String)>())?
                        .checked_add(name.len())?.checked_add(value.len())?;
                    if bytes > MAX_CONTEXT_PAYLOAD_BYTES { return None; }
                }
            }
            let values = self.context_values(rules, None);
            #[cfg(test)]
            record_context_payload_copy(&values);
            if !context_payload_backing_bytes(&values)
                .is_some_and(|bytes| bytes <= MAX_CONTEXT_PAYLOAD_BYTES)
            {
                rejected_values = Some(values);
                return None;
            }
            if values.is_empty() { return Some(ContextValues::Owned(values)); }
            #[cfg(test)]
            if CONTEXT_PAYLOAD_COUNTING.get() {
                CONTEXT_PAYLOAD_ALLOCATIONS.with(|count| count.set(count.get() + 1));
            }
            Some(ContextValues::Shared(Arc::new(values)))
        });
        match payload {
            Some(payload) => {
                #[cfg(test)]
                if warm && CONTEXT_PAYLOAD_COUNTING.get() { CONTEXT_PAYLOAD_WORK.with(|work| {
                    let mut value = work.get(); value[1] += 1; work.set(value);
                }); }
                payload.clone()
            }
            None => match rejected_values {
                Some(values) => {
                    #[cfg(test)]
                    if CONTEXT_PAYLOAD_COUNTING.get() { CONTEXT_PAYLOAD_WORK.with(|work| {
                        let mut value = work.get(); value[4] += 1; work.set(value);
                    }); }
                    ContextValues::Owned(values)
                }
                None => fallback(),
            },
        }
    }
}

#[cfg(test)]
thread_local! {
    static CONTEXT_PAYLOAD_COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static CONTEXT_PAYLOAD_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Requests, warm reuses, owned pairs, copied string bytes, fallbacks.
    static CONTEXT_PAYLOAD_WORK: std::cell::Cell<[usize; 5]> = const { std::cell::Cell::new([0; 5]) };
    static CONTEXT_PAYLOAD_ALLOCATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_context_payload_copy(values: &[(String, String)]) {
    if !CONTEXT_PAYLOAD_COUNTING.get() { return; }
    CONTEXT_PAYLOAD_WORK.with(|work| {
        let mut value = work.get();
        value[2] += values.len();
        value[3] += values.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>();
        work.set(value);
    });
}

fn append_inline_custom<'a>(output: &mut Vec<CustomDeclaration<'a>>, block: &'a Declarations, important: bool) {
    for (name, value) in block {
        #[cfg(test)]
        record_source_slot_work(1, 1);
        if name.starts_with("--") { output.push(CustomDeclaration::inline(name, value, important)); }
    }
}

fn append_inline_context(output: &mut Vec<(String, String)>, block: &Declarations) {
    for (name, value) in block {
        #[cfg(test)]
        record_source_slot_work(1, 1);
        if matches!(name.as_str(), "font" | "font-size" | "color" | "writing-mode" | "color-scheme") {
            output.push((name.clone(), value.clone()));
        }
    }
}

fn collect_custom_declarations<'a>(normal: &[RuleMatch], important: &[RuleMatch], rules: &'a [CssRule],
    inline: Option<&'a (Declarations, Declarations)>) -> Vec<CustomDeclaration<'a>> {
    let mut declarations = Vec::new();
    for &(specificity, index, _) in normal {
        let rule = &rules[index];
        for (name, value) in &rule.declarations {
            #[cfg(test)]
            record_source_slot_work(2, 1);
            if name.starts_with("--") {
                declarations.push(CustomDeclaration::rule(name, value, rule, specificity, false));
            }
        }
    }
    if let Some((normal, _)) = inline { append_inline_custom(&mut declarations, normal, false); }
    for author in [true, false] {
        for &(specificity, index, _) in important {
            if is_author_origin(specificity) != author { continue; }
            let rule = &rules[index];
            for (name, value) in &rule.important_declarations {
                #[cfg(test)]
                record_source_slot_work(2, 1);
                if name.starts_with("--") {
                    declarations.push(CustomDeclaration::rule(name, value, rule, specificity, true));
                }
            }
        }
        if author { if let Some((_, important)) = inline {
            append_inline_custom(&mut declarations, important, true);
        } }
    }
    declarations
}

#[derive(Default)]
pub(super) struct RulePlanCache {
    plans: HashMap<Vec<RuleMatch>, Arc<PreparedRulePlan>, crate::layout::fast_hash::FastBuildHasher>,
    pseudo_content_facts: HashMap<usize, PseudoContentFacts, crate::layout::fast_hash::FastBuildHasher>,
    retained_rules: usize,
    #[cfg(test)]
    pub preparations: usize,
}

impl RulePlanCache {
    pub(super) fn generated_pseudo_may_have_content(&mut self, matched: &[RuleMatch], rules: &[CssRule]) -> bool {
        #[cfg(test)]
        if PSEUDO_CONTENT_FACTS_DISABLED.get() {
            return super::generated_pseudo_may_have_content(matched, rules);
        }
        matched.iter().any(|(_, index, _)| {
            let rule = &rules[*index];
            if let Some(facts) = self.pseudo_content_facts.get(index).filter(|facts| facts.matches(rule)) {
                return facts.present;
            }
            let present = super::generated_pseudo_rule_may_have_content(rule);
            if self.pseudo_content_facts.len() < MAX_PLANS || self.pseudo_content_facts.contains_key(index) {
                self.pseudo_content_facts.insert(*index, PseudoContentFacts {
                    normal: rule.declarations.clone(), important: rule.important_declarations.clone(),
                    compiled: rule.compiled_decls.clone(), compiled_important: rule.compiled_important.clone(),
                    present,
                });
            }
            present
        })
    }

    pub fn prepare(&mut self, rules: &[CssRule], matched: Vec<RuleMatch>) -> Arc<PreparedRulePlan> {
        #[cfg(not(test))]
        let reuse = true;
        #[cfg(test)]
        let reuse = !REUSE_DISABLED.with(|flag| flag.get());
        if let Some(plan) = self.plans.get(matched.as_slice()).filter(|_| reuse) {
            // Match order, specificity and scope proximity are the map key.
            // Retained declaration storage prevents address reuse and detects
            // same-length replacements/reorders without rescanning values.
            if matched
                .iter()
                .zip(&plan.sources)
                .all(|((_, index, _), source)| source.matches(&rules[*index]))
            {
                return plan.clone();
            }
        }
        #[cfg(test)]
        {
            self.preparations += 1;
            PREPARATIONS.with(|count| count.set(count.get() + 1));
        }
        let sources = matched
            .iter()
            .map(|(_, index, _)| {
                let rule = &rules[*index];
                SourceFacts {
                    normal: rule.declarations.clone(),
                    important: rule.important_declarations.clone(),
                    layer: rule.layer_rank,
                    flags: SourceFacts::flags(rule),
                    compiled: rule.compiled_decls.clone(),
                    compiled_important: rule.compiled_important.clone(),
                }
            })
            .collect();
        let mut normal = matched.clone();
        normal.sort_by(|&a, &b| normal_cascade_cmp(rules, a, b));
        let mut important: Vec<_> = normal
            .iter()
            .copied()
            .filter(|(_, index, _)| {
                let rule = &rules[*index];
                !rule.compiled_important.is_empty() || !rule.important_declarations.is_empty()
            })
            .collect();
        important.sort_by(|&a, &b| important_cascade_cmp(rules, a, b));
        let mut important_custom: Vec<_> = normal
            .iter()
            .copied()
            .filter(|(_, index, _)| {
                rules[*index]
                    .important_declarations
                    .keys()
                    .any(|name| name.starts_with("--"))
            })
            .collect();
        important_custom.sort_by(|&a, &b| important_cascade_cmp(rules, a, b));
        let mut plan = PreparedRulePlan {
            normal,
            important,
            important_custom,
            has_custom: false,
            has_revert: false,
            has_vars: false,
            has_explicit_display: false,
            author_appearance_effect: (None, None),
            sources,
            variable_sources: std::sync::OnceLock::new(),
            context_payload: std::sync::OnceLock::new(),
            application_sources: std::sync::OnceLock::new(),
            pseudo_application_sources: std::sync::OnceLock::new(),
            color_scheme_sources: std::sync::OnceLock::new(),
        };
        for &(specificity, index, _) in &matched {
            let rule = &rules[index];
            plan.has_custom |= rule.has_custom_properties;
            plan.has_revert |= rule.has_revert_value;
            plan.has_vars |= rule.has_var_refs;
            plan.has_explicit_display |= rule.declarations.contains_key("display");
        }
        for &(specificity, index, _) in &plan.normal {
            if !is_author_origin(specificity) { continue; }
            if let Some(effect) = super::cascade::appearance_disabling_effect(&rules[index].declarations) {
                plan.author_appearance_effect.0 = Some(effect);
            }
        }
        for &(specificity, index, _) in &plan.important {
            if !is_author_origin(specificity) { continue; }
            if let Some(effect) = super::cascade::appearance_disabling_effect(&rules[index].important_declarations) {
                plan.author_appearance_effect.1 = Some(effect);
            }
        }
        let plan = Arc::new(plan);
        if let Some(previous) = self.plans.remove(matched.as_slice()) {
            self.retained_rules -= previous.sources.len();
        }
        if self.plans.len() < MAX_PLANS && self.retained_rules + matched.len() <= MAX_PLAN_RULES {
            self.retained_rules += matched.len();
            self.plans.insert(matched, plan.clone());
        }
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct WithoutContextCounting(bool);
    impl WithoutContextCounting {
        fn enter() -> Self { Self(CONTEXT_PAYLOAD_COUNTING.replace(false)) }
    }
    impl Drop for WithoutContextCounting {
        fn drop(&mut self) { CONTEXT_PAYLOAD_COUNTING.set(self.0); }
    }
    struct ContextPayloadScope(bool, [usize; 5], usize);
    impl ContextPayloadScope {
        fn enter(disabled: bool) -> Self {
            Self(CONTEXT_PAYLOAD_DISABLED.with(|flag| flag.replace(disabled)),
                CONTEXT_PAYLOAD_WORK.with(|work| work.replace([0; 5])),
                CONTEXT_PAYLOAD_ALLOCATIONS.with(|count| count.replace(0)))
        }
    }
    impl Drop for ContextPayloadScope {
        fn drop(&mut self) {
            CONTEXT_PAYLOAD_DISABLED.with(|flag| flag.set(self.0));
            CONTEXT_PAYLOAD_WORK.with(|work| work.set(self.1));
            CONTEXT_PAYLOAD_ALLOCATIONS.with(|count| count.set(self.2));
        }
    }

    #[test]
    fn context_payload_inline_and_empty_paths_preserve_canonical_allocation_shape() {
        for empty in [false, true] {
            for inline in [false, true] {
                for disabled in [false, true] {
                    let _scope = ContextPayloadScope::enter(disabled);
                    let mut rule = CssRule::default();
                    rule.declarations.insert((if empty { "width" } else { "font-size" }).into(), "17px".into());
                    let rules = vec![rule];
                    let inline_values = (
                        [((if empty { "height" } else { "color" }).into(), "inherit".into())].into_iter().collect(),
                        Declarations::new(),
                    );
                    let inline_values = inline.then_some(&inline_values);
                    let mut cache = RulePlanCache::default();
                    let plan = cache.prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
                    for _ in 0..1024 {
                        let actual = plan.shared_context_values(&rules, inline_values);
                        assert_eq!(actual.as_ref(), &plan.context_values(&rules, inline_values));
                        if inline || disabled || empty {
                            let ContextValues::Owned(values) = actual else {
                                panic!("fallbacks and empty payloads must not require an Arc");
                            };
                            if empty { assert_eq!(values.capacity(), 0, "empty values need no backing allocation"); }
                        }
                    }
                    assert_eq!(CONTEXT_PAYLOAD_ALLOCATIONS.with(|count| count.get()),
                        usize::from(!empty && !inline && !disabled));
                    let work = CONTEXT_PAYLOAD_WORK.with(|work| work.get());
                    assert_eq!(work[4], if inline || disabled { 1024 } else { 0 });
                    if empty { assert_eq!(work[2..4], [0, 0]); }
                }
            }
        }
    }

    #[test]
    fn context_payload_owned_and_shared_keep_exact_vec_equality_and_hash() {
        use std::hash::{Hash, Hasher};
        fn hash(value: &impl Hash) -> u64 {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            value.hash(&mut hash);
            hash.finish()
        }
        for values in [Vec::new(), vec![("font-size".into(), "17px".into()), ("color".into(), "inherit".into())]] {
            let owned = ContextValues::Owned(values.clone());
            let shared = ContextValues::Shared(Arc::new(values.clone()));
            assert!(owned == shared);
            assert_eq!(hash(&owned), hash(&values));
            assert_eq!(hash(&shared), hash(&values));
        }
    }

    #[test]
    #[ignore = "manual same-binary context payload timing; no walltime threshold"]
    fn context_payload_inline_empty_and_shared_timing_benchmark() {
        for empty in [false, true] {
            for inline in [false, true] {
                let mut rule = CssRule::default();
                rule.declarations.insert((if empty { "width" } else { "font-size" }).into(), "17px".into());
                let rules = vec![rule];
                let inline_values = ([("width".into(), "19px".into())].into_iter().collect(), Declarations::new());
                let inline_values = inline.then_some(&inline_values);
                let mut probes = Vec::new();
                for canonical in [true, false] {
                    let _scope = ContextPayloadScope::enter(canonical);
                    let mut cache = RulePlanCache::default();
                    let plan = cache.prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
                    let expected = plan.context_values(&rules, inline_values);
                    for _ in 0..1024 {
                        assert_eq!(plan.shared_context_values(&rules, inline_values).as_slice(), expected.as_slice());
                    }
                    let work = CONTEXT_PAYLOAD_WORK.get();
                    let copies = if canonical || inline { 1024 } else { 1 };
                    let bytes = expected.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>();
                    assert_eq!(work, [1024, if !canonical && !inline { 1023 } else { 0 },
                        expected.len() * copies, bytes * copies, if canonical || inline { 1024 } else { 0 }]);
                    assert_eq!(CONTEXT_PAYLOAD_ALLOCATIONS.get(), usize::from(!canonical && !inline && !empty));
                    probes.push(work);
                }
                eprintln!("untimed context payload empty={empty} inline={inline} canonical/candidate={probes:?}");
                for canonical in [true, false, false, true] {
                    let _scope = ContextPayloadScope::enter(false);
                    let mut cache = RulePlanCache::default();
                    let plan = cache.prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
                    let source_work = SOURCE_SLOT_WORK.get();
                    let _without_counting = WithoutContextCounting::enter();
                    let started = std::time::Instant::now();
                    for _ in 0..100_000 {
                        if canonical { std::hint::black_box(plan.context_values(&rules, inline_values)); }
                        else { std::hint::black_box(plan.shared_context_values(&rules, inline_values)); }
                    }
                    let elapsed = started.elapsed();
                    assert_eq!(CONTEXT_PAYLOAD_WORK.get(), [0; 5]);
                    assert_eq!(CONTEXT_PAYLOAD_ALLOCATIONS.get(), 0);
                    assert_eq!(SOURCE_SLOT_WORK.get(), source_work);
                    eprintln!("uncounted context payload empty={empty} inline={inline} canonical={canonical} elapsed={elapsed:?}");
                }
            }
        }
    }

    #[test]
    fn context_payload_reuses_exact_stylesheet_strings_with_strict_copy_counts() {
        let (rules, matched) = variable_rules();
        let expected = registered_context_values(&matched, &rules, None);
        let pairs = expected.len();
        let bytes = expected.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>();
        assert!(pairs > 0 && bytes > 0);
        let run = |disabled| {
            let _scope = ContextPayloadScope::enter(disabled);
            let mut cache = RulePlanCache::default();
            for _ in 0..1024 {
                let plan = cache.prepare(&rules, matched.clone());
                assert_eq!(plan.shared_context_values(&rules, None).as_ref(),
                    &registered_context_values(&plan.normal, &rules, None));
            }
            CONTEXT_PAYLOAD_WORK.with(|work| work.get())
        };
        assert_eq!(run(true), [1024, 0, pairs * 1024, bytes * 1024, 1024]);
        assert_eq!(run(false), [1024, 1023, pairs, bytes, 0]);
    }

    #[test]
    fn context_payload_actual_capacity_rejects_logically_bounded_values_without_rebuilding() {
        let _scope = ContextPayloadScope::enter(false);
        let rules: Vec<_> = (0..130).map(|_| {
            let mut rule = CssRule::default();
            rule.declarations.insert("color".into(), "red".into());
            rule
        }).collect();
        let matched = (0..rules.len()).map(|index| (AUTHOR_ORIGIN_BOOST, index, None)).collect();
        let mut cache = RulePlanCache::default();
        let plan = cache.prepare(&rules, matched);
        let expected = plan.context_values(&rules, None);
        assert_eq!(expected.len(), 130);
        let logical_bytes = expected.iter().map(|(name, value)|
            std::mem::size_of::<(String, String)>() + name.len() + value.len()).sum::<usize>();
        assert!(logical_bytes <= MAX_CONTEXT_PAYLOAD_BYTES);
        assert!(context_payload_backing_bytes(&expected).unwrap() > MAX_CONTEXT_PAYLOAD_BYTES);
        let string_bytes = expected.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>();
        for calls in 1..=2 {
            let actual = plan.shared_context_values(&rules, None);
            assert_eq!(actual.as_slice(), expected.as_slice());
            assert!(matches!(actual, ContextValues::Owned(_)));
            assert!(plan.context_payload.get().unwrap().is_none());
            assert_eq!(CONTEXT_PAYLOAD_ALLOCATIONS.get(), 0);
            assert_eq!(CONTEXT_PAYLOAD_WORK.get(),
                [calls, 0, 130 * calls, string_bytes * calls, calls]);
        }
    }

    #[test]
    fn context_payload_preserves_inline_order_cow_refresh_and_bounded_fallback() {
        let _scope = ContextPayloadScope::enter(false);
        let (mut rules, matched) = variable_rules();
        let retained = rules.clone();
        let mut cache = RulePlanCache::default();
        let original_plan = cache.prepare(&rules, matched.clone());
        let old = original_plan.shared_context_values(&rules, None);
        let count = rules[0].declarations.len();
        rules[0].declarations.insert("font-size".into(), "13px".into());
        rules[0].compile_declarations();
        assert_eq!(rules[0].declarations.len(), count);
        let plan = cache.prepare(&rules, matched.clone());
        let fresh = plan.shared_context_values(&rules, None);
        let (ContextValues::Shared(old_owner), ContextValues::Shared(fresh_owner)) = (&old, &fresh)
            else { panic!("bounded stylesheet payloads must be shared"); };
        assert!(!Arc::ptr_eq(old_owner, fresh_owner));
        assert_eq!(old.as_ref(), &registered_context_values(&original_plan.normal, &retained, None));
        assert_eq!(fresh.as_ref(), &registered_context_values(&plan.normal, &rules, None));
        let inline = (
            [("color".into(), "green".into()), ("font-size".into(), "18px".into())].into_iter().collect(),
            [("color".into(), "revert-layer".into()), ("font".into(), "inherit".into())].into_iter().collect(),
        );
        let before = CONTEXT_PAYLOAD_WORK.with(|work| work.get()[4]);
        for _ in 0..2 {
            assert_eq!(plan.shared_context_values(&rules, Some(&inline)).as_ref(),
                &registered_context_values(&plan.normal, &rules, Some(&inline)));
        }
        assert_eq!(CONTEXT_PAYLOAD_WORK.with(|work| work.get()[4]), before + 2);
        let mut rule = CssRule::default();
        rule.declarations.insert("font".into(), "x".repeat(MAX_CONTEXT_PAYLOAD_BYTES + 1));
        let rules = vec![rule];
        let plan = cache.prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
        for _ in 0..2 {
            assert_eq!(plan.shared_context_values(&rules, None).as_ref(),
                &registered_context_values(&plan.normal, &rules, None));
        }
        assert!(plan.context_payload.get().unwrap().is_none(), "oversize must fall back, never truncate");
    }

    #[test]
    fn context_payload_eligibility_and_copy_count_benchmark() {
        for typed in [false, true] {
            for inline in [false, true] {
                let registrations = if typed {
                    "@property --space{syntax:'<length>';inherits:false;initial-value:3px}"
                } else { "" };
                let mut html = format!("<style>{registrations}main{{font-size:19px}}.item{{--space:calc(1em + 1vw);width:var(--space);font-size:17px;color:green}}</style><main>");
                for index in 0..128 {
                    let attr = if inline { "style='font-size:18px;color:blue'" } else { "" };
                    html.push_str(&format!("<span id=item-{index} class=item {attr}>Text</span>"));
                }
                html.push_str("</main>");
                let source = crate::html::parse_html_with_hooks_defer_cascade(&html, "", |_, _| {});
                let run = |disabled| {
                    let _scope = ContextPayloadScope::enter(disabled);
                    let mut doc = source.clone();
                    doc.stylesheet.set_media_environment(420.0, 240.0, 1.0);
                    doc.stylesheet.resolve_variables_for_viewport(420.0, 240.0);
                    apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 420.0, 240.0, 0, false);
                    (doc.root, CONTEXT_PAYLOAD_WORK.with(|work| work.get()))
                };
                let expected = run(true);
                let actual = run(false);
                assert_styles_equal(&actual.0, &expected.0);
                if !typed {
                    assert_eq!(actual.1[0], 0, "ordinary unregistered scopes must not request payloads");
                } else if inline {
                    assert!(actual.1[4] >= 128, "inline context must retain exact merge fallback");
                    assert_eq!(actual.1[2], expected.1[2]);
                } else {
                    assert!(actual.1[0] >= 128 && actual.1[1] > 0);
                    assert!(actual.1[2] < expected.1[2], "strict pair-copy reduction");
                    assert!(actual.1[3] < expected.1[3], "strict copied-byte reduction");
                }
                eprintln!("context payload eligibility typed={typed} inline={inline}: old={:?} new={:?}",
                    expected.1, actual.1);
            }
        }
    }

    #[test]
    fn context_payload_exact_geometry_pixels_media_registration_and_mutation() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text), (&b.tag, &b.text));
            assert_eq!(a.style, b.style);
            assert_eq!(a.layout.content_rect, b.layout.content_rect);
            assert_eq!(a.layout.border_rect, b.layout.border_rect);
            assert_eq!(a.layout.baseline, b.layout.baseline);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) { assert_eq!(a.char_x, b.char_x); }
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        let source = crate::html::parse_html_with_hooks_defer_cascade(
            r#"<style>
            body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}
            @property --space{syntax:'<length>';inherits:false;initial-value:3px}
            @property --ink{syntax:'<color>';inherits:true;initial-value:green}
            :root{--base:12px;--ink:purple}main{font-size:18px;color:blue}
            @layer base,top;@layer base{.item{--space:calc(1em + 1vw);color:var(--ink);width:var(--space)}}
            @layer top{.item{--space:revert-layer;font-size:inherit}}
            .item::before{--space:inherit;content:'Badge ';color:var(--ink)}
            @media(min-width:300px){main{--base:17px;color:green}}
            </style><main><p class=item id=first>First</p>
            <p class=item style='--space:var(--base);font-size:13px;color:var(--ink)!important'>Second</p>
            <div><span class=item>Nested</span></div></main>"#, "", |_, _| {});
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiled;
                let mut input = source.clone();
                for (stage, width) in [(0, 240.0), (1, 420.0), (2, 260.0)] {
                    if stage == 1 {
                        let rule = input.stylesheet.rules.iter_mut()
                            .find(|rule| rule.declarations.contains_key("--base")).unwrap();
                        let count = rule.declarations.len();
                        rule.declarations.insert("--base".into(), "19px".into());
                        assert_eq!(rule.declarations.len(), count);
                    }
                    input.stylesheet.set_media_environment(width, 180.0, scale);
                    input.stylesheet.resolve_variables_for_viewport(width, 180.0);
                    if stage == 2 {
                        Arc::make_mut(&mut input.stylesheet.registered_properties)
                            .get_mut("--space").unwrap().inherits = true;
                    }
                    let mut paint = |disabled| {
                        let _scope = ContextPayloadScope::enter(disabled);
                        let mut doc = input.clone();
                        doc.device_pixel_ratio = scale;
                        apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, width, 180.0, 0, false);
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout_no_cascade(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    };
                    let expected = paint(true);
                    let actual = paint(false);
                    compare(&actual.0.root, &expected.0.root);
                    assert_eq!(actual.1, expected.1, "DPR={scale} tiled={tiled} stage={stage}");
                }
            }
        }
    }


    struct PseudoContentScope(bool, [usize; 2]);
    impl PseudoContentScope {
        fn enter(disabled: bool) -> Self {
            Self(PSEUDO_CONTENT_FACTS_DISABLED.replace(disabled), PSEUDO_CONTENT_WORK.replace([0; 2]))
        }
    }
    impl Drop for PseudoContentScope {
        fn drop(&mut self) {
            PSEUDO_CONTENT_FACTS_DISABLED.set(self.0);
            PSEUDO_CONTENT_WORK.set(self.1);
        }
    }

    #[test]
    fn pseudo_content_facts_repeated_reset_scans_once_without_full_plan_preparation() {
        let mut rule = CssRule::default();
        rule.compiled_decls.extend((0..48).map(|_| (properties::PropertyId::Width, CssValue::Initial)));
        rule.compiled_important.extend((0..48).map(|_| (properties::PropertyId::Height, CssValue::Initial)));
        let rules = vec![rule];
        let base = ComputedStyle::default();
        let vars = crate::types::var_map::VarMap::new();
        let attrs = crate::dom::attrs::AttrMap::new();
        let registrations = crate::css::PropertyRegistrations::default();
        let context = PseudoRegistrationContext { registrations: &registrations,
            values: super::super::super::registered_properties::RegisteredValueContext::default() };
        let mut work = Vec::new();
        for disabled in [true, false] {
            let _scope = PseudoContentScope::enter(disabled);
            let mut cache = RulePlanCache::default();
            for _ in 0..128 {
                let mut matched = vec![(AUTHOR_ORIGIN_BOOST, 0, None)];
                assert!(build_generated_pseudo_style(&mut matched, &base, &vars, &attrs,
                    &rules, &context, &mut cache).is_none());
                assert_eq!(matched, [(AUTHOR_ORIGIN_BOOST, 0, None)]);
            }
            assert_eq!(cache.preparations, 0);
            assert!(cache.plans.is_empty());
            work.push(PSEUDO_CONTENT_WORK.get());
        }
        assert_eq!(work, vec![[128, 128 * 96], [1, 96]]);
    }

    #[test]
    fn pseudo_content_facts_refresh_all_four_sources_and_isolate_cow_clones() {
        let _scope = PseudoContentScope::enter(false);
        let mut rules = vec![CssRule::default()];
        let matched = [(0, 0, None)];
        let mut cache = RulePlanCache::default();
        assert!(!cache.generated_pseudo_may_have_content(&matched, &rules));
        let original = rules[0].clone();
        for change in 0..8 {
            match change {
                0 => rules[0].declarations.insert("content".into(), "var(--label)".into()),
                1 => rules[0].declarations = Declarations::default(),
                2 => rules[0].important_declarations.insert("all".into(), "revert-layer".into()),
                3 => rules[0].important_declarations = Declarations::default(),
                4 => rules[0].compiled_decls.push((properties::PropertyId::Content, CssValue::Initial)),
                5 => rules[0].compiled_decls[0].0 = properties::PropertyId::Width,
                6 => rules[0].compiled_important.push((properties::PropertyId::Content, CssValue::Unset)),
                _ => rules[0].compiled_important[0].0 = properties::PropertyId::Height,
            }
            let before = PSEUDO_CONTENT_WORK.get()[0];
            let actual = cache.generated_pseudo_may_have_content(&matched, &rules);
            assert_eq!(PSEUDO_CONTENT_WORK.get()[0], before + 1, "refresh change={change}");
            assert_eq!(actual, super::super::generated_pseudo_may_have_content(&matched, &rules));
            let before = PSEUDO_CONTENT_WORK.get();
            assert_eq!(cache.generated_pseudo_may_have_content(&matched, &rules), actual);
            assert_eq!(PSEUDO_CONTENT_WORK.get(), before, "warm change={change}");
            assert!(!super::super::generated_pseudo_rule_may_have_content(&original));
        }
        let mut clone = rules[0].clone();
        clone.declarations.insert("all".into(), "initial".into());
        assert!(cache.generated_pseudo_may_have_content(&matched, &[clone]));
        assert!(!cache.generated_pseudo_may_have_content(&matched, &rules));
    }

    #[test]
    fn pseudo_content_facts_bounded_table_keeps_exact_uncached_fallback_and_refresh() {
        let _scope = PseudoContentScope::enter(false);
        let mut rules = vec![CssRule::default(); MAX_PLANS + 1];
        let mut cache = RulePlanCache::default();
        for index in 0..MAX_PLANS {
            assert!(!cache.generated_pseudo_may_have_content(&[(0, index, None)], &rules));
        }
        assert_eq!(cache.pseudo_content_facts.len(), MAX_PLANS);
        let before = PSEUDO_CONTENT_WORK.get()[0];
        for _ in 0..8 {
            assert!(!cache.generated_pseudo_may_have_content(&[(0, MAX_PLANS, None)], &rules));
        }
        assert_eq!(PSEUDO_CONTENT_WORK.get()[0], before + 8);
        rules[MAX_PLANS].compiled_important.push((properties::PropertyId::Content, CssValue::Initial));
        assert!(cache.generated_pseudo_may_have_content(&[(0, MAX_PLANS, None)], &rules));
        rules[0].important_declarations.insert("content".into(), "none".into());
        assert!(cache.generated_pseudo_may_have_content(&[(0, 0, None)], &rules));
        let before = PSEUDO_CONTENT_WORK.get();
        assert!(cache.generated_pseudo_may_have_content(&[(0, 0, None)], &rules));
        assert_eq!(PSEUDO_CONTENT_WORK.get(), before);
        assert_eq!(cache.pseudo_content_facts.len(), MAX_PLANS);
        assert_eq!(cache.preparations, 0);
    }

    #[test]
    fn pseudo_content_facts_keep_authored_keywords_variables_rollback_and_compiled_tiers() {
        let _scope = PseudoContentScope::enter(false);
        let base = ComputedStyle::default();
        let vars = crate::types::var_map::VarMap::from([("--label".into(), "\"variable\"".into()),
            ("--rollback".into(), "revert-layer".into())]);
        let mut attrs = crate::dom::attrs::AttrMap::new();
        attrs.insert("data-label", "attribute");
        let mut cache = RulePlanCache::default();
        for declarations in ["content:normal", "content:none", "content:''", "content:var(--label)",
            "content:attr(data-label)", "content:initial", "content:unset", "content:inherit",
            "content:revert", "content:revert-layer", "all:initial", "all:unset!important",
            "content:none;content:'important'!important", "content:var(--rollback)"] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(&format!("*::before{{{declarations}}}"));
            sheet.rebuild_index();
            let matched: Vec<_> = (0..sheet.rules.len()).map(|index| (AUTHOR_ORIGIN_BOOST, index, None)).collect();
            let context = PseudoRegistrationContext { registrations: &sheet.registered_properties,
                values: super::super::super::registered_properties::RegisteredValueContext::default() };
            for _ in 0..3 {
                let actual = build_generated_pseudo_style(&mut matched.clone(), &base, &vars, &attrs,
                    &sheet.rules, &context, &mut cache);
                let expected = build_pseudo_style_shared(&mut matched.clone(), &base, &vars, &attrs,
                    &sheet.rules, &context);
                assert!(actual == expected, "{declarations}");
            }
        }
        for important in [false, true] {
            let mut rule = CssRule::default();
            let tier = if important { &mut rule.compiled_important } else { &mut rule.compiled_decls };
            tier.push((properties::PropertyId::Content, CssValue::Initial));
            assert!(cache.generated_pseudo_may_have_content(&[(0, 0, None)], &[rule]));
        }
    }

    #[test]
    fn pseudo_content_facts_counter_topology_geometry_and_pixels_match_canonical_at_both_dprs() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!(a.tag, b.tag);
            assert_eq!(a.text, b.text);
            assert_eq!(a.attributes, b.attributes);
            assert_eq!(a.style.as_ref(), b.style.as_ref(), "{}", a.tag);
            assert_eq!((a.cascade_dirty, a.has_dirty_descendant, a.has_dirty_layout_descendant,
                a.layout.layout_dirty, a.layout.intrinsic_dirty, a.layout.paint_dirty),
                (b.cascade_dirty, b.has_dirty_descendant, b.has_dirty_layout_descendant,
                b.layout.layout_dirty, b.layout.intrinsic_dirty, b.layout.paint_dirty));
            assert_eq!((a.layout.content_rect, a.layout.padding_rect, a.layout.border_rect,
                a.layout.margin_rect, a.layout.baseline),
                (b.layout.content_rect, b.layout.padding_rect, b.layout.border_rect,
                b.layout.margin_rect, b.layout.baseline), "{}", a.tag);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length, a.x, a.y, a.width, a.height),
                    (b.text_start, b.text_length, b.x, b.y, b.width, b.height));
                assert_eq!(a.char_x, b.char_x);
            }
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        let rows = (0..16).map(|index| format!("<p class=entry data-label='row-{index}'>Text <b>bold</b></p>"))
            .collect::<String>();
        let source = crate::parse_html(&format!(r#"<style>
            body{{margin:0;font-family:monospace;font-size:14px}}main{{counter-reset:n;--tail:"tail"}}
            *::before,*::after{{--unused:"";box-sizing:border-box;counter-increment:unused}}
            .entry{{counter-increment:n}}.entry::before{{content:counter(n) ". "}}
            .entry::after{{content:attr(data-label);color:#245688}}main::after{{content:counter(n)}}
            .reset::before{{all:unset}}.reset::after{{content:var(--tail)!important}}
            @layer base,top;@layer base{{.reset::after{{content:'base'}}}}
            @layer top{{.reset::after{{content:revert-layer}}}}
            @media(max-width:300px){{.entry::after{{content:none}}}}
            </style><main>{rows}<p class=reset>Ordinary</p></main>"#));
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiled;
                for width in [420.0, 240.0] {
                    let mut outputs = Vec::new();
                    for disabled in [true, false] {
                        let _scope = PseudoContentScope::enter(disabled);
                        let mut doc = source.clone();
                        doc.viewport_w = width;
                        doc.viewport_h = 220.0;
                        doc.device_pixel_ratio = scale;
                        doc.stylesheet.set_media_environment(width, 220.0, scale);
                        doc.stylesheet.resolve_variables_for_viewport(width, 220.0);
                        let mut cursor = CascadeCursor::new(doc);
                        while !cursor.is_complete() { cursor.step(1, std::time::Duration::ZERO); }
                        let doc = cursor.into_document().unwrap();
                        let entries = crate::dom::query_selector_all(&doc.root, ".entry");
                        assert_eq!(entries.len(), 16);
                        for (index, entry) in entries.iter().enumerate() {
                            assert_eq!(entry.style.before_content, format!("{}. ", index + 1));
                        }
                        let main = crate::dom::query_selector(&doc.root, "main").unwrap();
                        assert!(main.style.after_content.is_empty(),
                            "block children materialize the footer and consume its owner text; uncached={disabled}");
                        let footers: Vec<_> = main.children.iter().filter(|node| node.tag == "::after").collect();
                        assert_eq!(footers.len(), 1, "uncached={disabled}");
                        assert_eq!(footers[0].text, "16", "materialized counter footer; uncached={disabled}");
                        assert_eq!(crate::layout::inline_layout::collect_flat_text(footers[0]), "16",
                            "painted counter source; uncached={disabled}");
                        outputs.push(doc);
                    }
                    compare(&outputs[1].root, &outputs[0].root);
                    for doc in &mut outputs {
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 220.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout_no_cascade(doc, width);
                    }
                    compare(&outputs[1].root, &outputs[0].root);
                    let mut reference = tiny_skia::Pixmap::new((width * scale) as u32, (220.0 * scale) as u32).unwrap();
                    let mut actual = tiny_skia::Pixmap::new(reference.width(), reference.height()).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut outputs[0], &mut reference, scale);
                    renderer.invalidate_display_list();
                    renderer.render(&mut outputs[1], &mut actual, scale);
                    assert_eq!(actual.data(), reference.data(), "width={width} DPR={scale} tiled={tiled}");
                }
            }
        }
    }

    struct ApplicationScope(bool);
    impl ApplicationScope {
        fn enter(disabled: bool) -> Self {
            APPLICATION_MAPPING_WORK.with(|work| work.set([0; 2]));
            Self(APPLICATION_MAPPING_DISABLED.with(|flag| flag.replace(disabled)))
        }
    }
    impl Drop for ApplicationScope {
        fn drop(&mut self) {
            APPLICATION_MAPPING_DISABLED.with(|flag| flag.set(self.0));
        }
    }

    struct ColorSchemeScope(bool);
    impl ColorSchemeScope {
        fn enter(disabled: bool) -> Self {
            COLOR_SCHEME_WORK.with(|work| work.set([0; 2]));
            Self(COLOR_SCHEME_PREPARATION_DISABLED.with(|flag| flag.replace(disabled)))
        }
    }
    impl Drop for ColorSchemeScope {
        fn drop(&mut self) { COLOR_SCHEME_PREPARATION_DISABLED.with(|flag| flag.set(self.0)); }
    }

    #[test]
    fn color_scheme_rule_preparation_absent_sources_exact_styles_and_strict_visits() {
        let mut input = WebCore::new("main");
        input.node_id = 1;
        for index in 0..128 {
            let mut child = WebCore::new("div");
            child.node_id = index + 2;
            child.attributes.insert("class", "item");
            child.attributes.insert("id", format!("neutral-{index}"));
            input.children.push(child);
        }
        let declarations = (0..32).map(|index| format!("width:{}px;", index + 1)).collect::<String>();
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(&format!("main{{--size:12px}}.item{{{declarations}color:blue;padding:2px}}.item{{height:var(--size)}}"));
        sheet.rebuild_index();
        let run = |disabled| {
            let _scope = ColorSchemeScope::enter(disabled);
            let output = cascade(&input, &sheet, false).0;
            (output, COLOR_SCHEME_WORK.with(|work| work.get()))
        };
        let (actual, work) = run(false);
        let (expected, old_work) = run(true);
        assert_styles_equal(&actual, &expected);
        for child in &actual.children {
            assert_eq!(child.style.box_.width, CssLength::Px(32.0));
            assert_eq!(child.style.box_.height, CssLength::Px(12.0));
        }
        assert!(work[0] > 0 && work[1] > 0);
        assert!(old_work[0] > work[0] * 64, "source visits {work:?} / {old_work:?}");
        assert!(old_work[1] > work[1] * 64, "compiled searches {work:?} / {old_work:?}");
    }

    #[test]
    fn color_scheme_rule_preparation_context_inline_layers_and_cow_exact() {
        let mut input = WebCore::new("main");
        input.node_id = 1;
        let mut child = WebCore::new("div");
        child.node_id = 2;
        child.attributes.insert("class", "item");
        input.children.push(child);
        for inline in ["", "color-scheme:dark", "all:inherit;color-scheme:light !important",
            "color-scheme:var(--scheme);all:revert-layer !important"] {
            input.children[0].attributes.insert("style", inline);
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(r#"
                @layer base, top;
                main { --scheme:dark; color-scheme:light }
                @layer base { .item { color-scheme:var(--scheme); color:light-dark(red,blue);
                    color-scheme:dark !important } }
                @layer top { .item { all:revert-layer; color-scheme:var(--absent,inherit);
                    color-scheme:revert-layer !important } }
                .item { color:light-dark(green,purple) }
            "#);
            sheet.rebuild_index();
            let run = |sheet: &Stylesheet, disabled| {
                let _scope = ColorSchemeScope::enter(disabled);
                cascade(&input, sheet, false).0
            };
            assert_styles_equal(&run(&sheet, false), &run(&sheet, true));

            let mut cache = RulePlanCache::default();
            let matched = pseudo_matches(&sheet.rules);
            let first = cache.prepare(&sheet.rules, matched.clone());
            assert_eq!(first.has_color_scheme_sources(&sheet.rules), Some(true));
            let mut previous = first;
            for change in 0..4 {
                let rule = &mut sheet.rules[1];
                match change {
                    0 => rule.declarations.insert("color-scheme".into(), "light".into()),
                    1 => rule.compiled_decls[0].1 = CssValue::Raw("inherit".into()),
                    2 => rule.important_declarations.insert("color-scheme".into(), "light".into()),
                    _ => rule.compiled_important[0].1 = CssValue::Revert,
                }
                let plan = cache.prepare(&sheet.rules, matched.clone());
                assert!(!Arc::ptr_eq(&previous, &plan));
                let base = ComputedStyle::default();
                let vars = crate::types::var_map::VarMap::from([("--scheme".into(), "dark".into())]);
                assert_eq!(winning_color_scheme_prepared(&base, None, &sheet.rules,
                    &plan.normal, &vars, None, Some(&plan)),
                    winning_color_scheme(&base, None, &sheet.rules, &plan.normal, &vars, None));
                for (position, &(_, index, _)) in plan.normal.iter().enumerate() {
                    let actual = plan.first_color_scheme_declaration(&sheet.rules, position)
                        .map(|value| value as *const _);
                    let expected = first_compiled_color_scheme(&sheet.rules[index])
                        .map(|offset| &sheet.rules[index].compiled_decls[offset] as *const _);
                    assert_eq!(actual, expected);
                }
                assert_styles_equal(&run(&sheet, false), &run(&sheet, true));
                previous = plan;
            }
        }
    }

    #[test]
    fn color_scheme_rule_preparation_compiled_only_keywords_and_budget_fallback() {
        let mut rule = CssRule::default();
        rule.compiled_decls.push((properties::PropertyId::ColorScheme, CssValue::Raw("dark".into())));
        let mut rules = vec![rule];
        let mut cache = RulePlanCache::default();
        let matched = vec![(AUTHOR_ORIGIN_BOOST, 0, None)];
        let mut previous = None;
        for value in [CssValue::Raw("dark".into()), CssValue::Inherit, CssValue::Initial,
            CssValue::Unset, CssValue::Revert, CssValue::RevertLayer, CssValue::Color(Color::BLACK)] {
            rules[0].compiled_decls[0].1 = value;
            let plan = cache.prepare(&rules, matched.clone());
            if let Some(previous) = previous { assert!(!Arc::ptr_eq(&previous, &plan)); }
            let base = ComputedStyle::default();
            let vars = crate::types::var_map::VarMap::new();
            assert_eq!(plan.has_color_scheme_sources(&rules), Some(
                rule_color_schemes(&rules[0], false).next().is_some()));
            assert_eq!(winning_color_scheme_prepared(&base, None, &rules, &plan.normal,
                &vars, None, Some(&plan)), winning_color_scheme(&base, None, &rules, &plan.normal, &vars, None));
            previous = Some(plan);
        }
        let matched = (0..4097).map(|scope| (AUTHOR_ORIGIN_BOOST, 0, Some(scope))).collect();
        let plan = cache.prepare(&rules, matched);
        assert!(plan.has_color_scheme_sources(&rules).is_none());
        assert!(plan.color_scheme_sources.get().unwrap().is_none());
        assert!(std::ptr::eq(plan.first_color_scheme_declaration(&rules, 4096).unwrap(),
            &rules[0].compiled_decls[0]));
    }

    fn application_tuples(plan: &PreparedRulePlan, rules: &[CssRule], important: bool)
        -> Vec<(String, String, properties::PropertyId, Option<(properties::PropertyId, usize)>)>
    {
        plan.application_declarations(rules, 0, important)
            .map(|(name, value, id, compiled)| (name.clone(), value.clone(), id,
                compiled.map(|(id, value)| (*id, value as *const CssValue as usize))))
            .collect()
    }

    fn pseudo_matches(rules: &[CssRule]) -> Vec<RuleMatch> {
        rules.iter().enumerate().rev().map(|(index, rule)|
            (AUTHOR_ORIGIN_BOOST + rule.specificity, index, Some(index as u32 % 2))).collect()
    }

    #[test]
    fn pseudo_preparation_static_selection_exact_different_parents_and_strict_work() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("::selection{background-color:#b3d4fc;color:#000;text-shadow:none}");
        sheet.rebuild_index();
        assert_eq!(sheet.rules.len(), 1);
        assert!(!sheet.rules[0].has_var_refs);
        let run = |prepared| {
            let _scope = ApplicationScope::enter(false);
            PSEUDO_UNCACHED_ORDERS.with(|count| count.set(0));
            let mut cache = RulePlanCache::default();
            let mut output = Vec::new();
            for turn in 0..128 {
                let mut base = ComputedStyle::default();
                base.font.font_size = CssLength::Px(12.0 + (turn % 7) as f32);
                base.font.font_weight = FontWeight::Value(400 + (turn % 4) * 100);
                base.text.direction = if turn % 2 == 0 { Direction::LTR } else { Direction::RTL };
                base.href = format!("/neutral-{turn}");
                base.box_.text_decoration.underline = turn % 3 == 0;
                let vars = crate::types::var_map::VarMap::from([("--parent".into(), format!("{turn}px"))]);
                let attrs = crate::dom::attrs::AttrMap::new();
                let context = PseudoRegistrationContext {
                    registrations: &sheet.registered_properties,
                    values: super::super::super::registered_properties::RegisteredValueContext {
                        font: 12.0 + (turn % 7) as f32, root_font: 16.0,
                        width: 300.0 + turn as f32, height: 200.0,
                        query: QueryContainerSizes { width: Some(100.0 + turn as f32), ..Default::default() },
                        axes: ViewportAxes::from(base.text.writing_mode),
                        color: base.text.color,
                    },
                };
                let mut matched = pseudo_matches(&sheet.rules);
                let style = if prepared {
                    build_prepared_pseudo_style(&mut matched, &base, &vars, &attrs,
                        &sheet.rules, false, &context, &mut cache)
                } else {
                    build_pseudo_style_shared(&mut matched, &base, &vars, &attrs, &sheet.rules, &context)
                }.unwrap();
                assert_eq!(style.1.font.font_size, base.font.font_size);
                assert_eq!(style.1.href, base.href);
                output.push(style);
            }
            (output, cache.preparations, APPLICATION_MAPPING_WORK.with(|work| work.get()),
                PSEUDO_UNCACHED_ORDERS.with(|count| count.get()))
        };
        let (actual, plans, work, orders) = run(true);
        let (expected, old_plans, old_work, old_orders) = run(false);
        assert_eq!(actual, expected);
        assert_eq!((plans, old_plans, orders, old_orders), (1, 0, 0, 128));
        assert_eq!(work, [3, 0]);
        assert_eq!(old_work, [0, 384]);
    }

    #[test]
    fn pseudo_preparation_registered_context_layers_and_source_mutations_exact() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @property --space { syntax:'<length>'; inherits:false; initial-value:3px }
            @layer base, top;
            @layer base { ::before { --space:calc(1em + 1rem + 1vw + 1cqw);
                width:var(--space); color:red; color:inherit;
                content:var(--label);
                height:var(--space) !important; background-color:blue !important } }
            @layer top { ::before { color:var(--absent,revert-layer);
                background-color:red !important; height:var(--absent,revert-layer) !important } }
            ::before { color:var(--tone); font-size:inherit }
        "#);
        sheet.rebuild_index();
        let mut cache = RulePlanCache::default();
        for turn in 0usize..8 {
            if turn == 3 {
                let rule = &mut sheet.rules[0];
                let count = rule.declarations.len();
                rule.declarations.insert("width".into(), "var(--space,9px)".into());
                rule.compile_declarations();
                assert_eq!(rule.declarations.len(), count);
            }
            if turn == 4 {
                sheet.rules[0].compiled_decls[0].1 = CssValue::Raw("changed-uncompiled-source".into());
            }
            if turn == 5 {
                sheet.rules[0].compiled_important[0].1 = CssValue::Raw("7px".into());
            }
            if turn == 6 {
                let rule = &mut sheet.rules[0];
                let count = rule.important_declarations.len();
                rule.important_declarations.insert("height".into(), "var(--space,8px)".into());
                rule.compile_declarations();
                assert_eq!(rule.important_declarations.len(), count);
            }
            if turn == 7 {
                let registration = Arc::make_mut(&mut sheet.registered_properties).get_mut("--space").unwrap();
                registration.inherits = true;
            }
            let mut base = ComputedStyle::default();
            base.font.font_size = CssLength::Px(15.0 + turn as f32);
            let vars = crate::types::var_map::VarMap::from([("--tone".into(), if turn % 2 == 0 { "green".into() } else { "purple".into() }),
                ("--space".into(), "19px".into()), ("--label".into(), format!("\"neutral-{turn}\""))]);
            let attrs = crate::dom::attrs::AttrMap::new();
            let context = PseudoRegistrationContext {
                registrations: &sheet.registered_properties,
                values: super::super::super::registered_properties::RegisteredValueContext {
                    font: 15.0 + turn as f32, root_font: 10.0 + turn as f32,
                    width: 600.0 + turn as f32 * 100.0, height: 200.0,
                    query: QueryContainerSizes { width: Some(100.0 + turn as f32 * 20.0), ..Default::default() },
                    axes: ViewportAxes::from(base.text.writing_mode),
                    color: base.text.color,
                },
            };
            for retain_source in [false, true] {
                let actual = build_prepared_pseudo_style(&mut pseudo_matches(&sheet.rules), &base, &vars,
                    &attrs, &sheet.rules, retain_source, &context, &mut cache);
                let expected = build_pseudo_style_with_content_source(&mut pseudo_matches(&sheet.rules),
                    &base, &vars, &attrs, &sheet.rules, retain_source, &context, None);
                assert_eq!(actual, expected, "complete pseudo turn {turn}, retention {retain_source}");
                let (content, style) = actual.unwrap();
                assert_eq!(content, Some(format!("\"neutral-{turn}\"")));
                assert_eq!(style.rare().content, if retain_source { format!("\"neutral-{turn}\"") } else { String::new() });
            }
            assert_eq!(cache.preparations, 1 + turn.saturating_sub(2).min(4));
        }
    }

    #[test]
    fn pseudo_preparation_static_mapping_does_not_expand_element_budget() {
        let mut rule = CssRule::default();
        for _ in 0..65 { rule.declarations.append_source("width".into(), "3px".into()); }
        rule.compile_declarations();
        let rules = vec![rule];
        let plan = RulePlanCache::default().prepare(&rules, pseudo_matches(&rules));
        assert_eq!(plan.application_declarations(&rules, 0, false).count(), 65);
        assert!(plan.application_sources.get().unwrap().as_ref().unwrap().is_empty());
        let actual: Vec<_> = plan.pseudo_application_declarations(&rules, 0, false)
            .map(|(name, value, id, compiled)| (name.clone(), value.clone(), id,
                compiled.map(|(id, value)| (*id, value as *const CssValue as usize)))).collect();
        assert!(plan.pseudo_application_sources.get().unwrap().is_none());
        let expected: Vec<_> = ApplicationDeclarations::uncached(&rules[0], false)
            .map(|(name, value, id, compiled)| (name.clone(), value.clone(), id,
                compiled.map(|(id, value)| (*id, value as *const CssValue as usize)))).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn declaration_application_mapping_exact_order_and_cow_guards() {
        let mut rule = CssRule::default();
        rule.has_var_refs = true;
        for important in [false, true] {
            let block = if important { &mut rule.important_declarations } else { &mut rule.declarations };
            for (name, value) in [("--width", "12px"), ("width", "var(--width)"),
                ("neutral-unknown", "none"), ("width", "7px"), ("color-scheme", "light"),
                ("color", "inherit"), ("color", "red")]
            {
                block.append_source(name.into(), value.into());
            }
        }
        rule.compile_declarations();
        let mut rules = vec![rule];
        let matched = vec![(AUTHOR_ORIGIN_BOOST, 0, None)];
        let mut cache = RulePlanCache::default();
        let mut previous = cache.prepare(&rules, matched.clone());
        for mutation in 0..6 {
            if mutation != 0 {
                match mutation {
                    1 => rules[0].declarations.insert("neutral-unknown".into(), "changed".into()),
                    2 => rules[0].important_declarations.insert("neutral-unknown".into(), "changed".into()),
                    3 => rules[0].compiled_decls[0].1 = CssValue::Raw("19px".into()),
                    4 => rules[0].compiled_important[0].1 = CssValue::Raw("23px".into()),
                    _ => rules[0].compiled_decls[0].0 = properties::PropertyId::Color,
                }
            }
            let plan = cache.prepare(&rules, matched.clone());
            if mutation != 0 { assert!(!Arc::ptr_eq(&previous, &plan)); }
            assert!(Arc::ptr_eq(&plan, &cache.prepare(&rules.clone(), matched.clone())));
            for important in [false, true] {
                let actual = application_tuples(&plan, &rules, important);
                let _scope = ApplicationScope::enter(true);
                assert_eq!(actual, application_tuples(&plan, &rules, important));
                assert_eq!(actual.len(), 6);
                assert_eq!(actual[0].0, "width");
                assert_eq!(actual.iter().filter(|value| value.0 == "width").count(), 2);
            }
            previous = plan;
        }
        assert_eq!(cache.preparations, 6);
    }

    #[test]
    fn declaration_application_mapping_full_styles_and_strict_resolution_reduction() {
        let mut input = WebCore::new("main");
        input.node_id = 1;
        for index in 0..128 {
            let mut child = WebCore::new("div");
            child.node_id = index + 2;
            child.attributes.insert("class", "item");
            child.attributes.insert("id", format!("item-{index}"));
            input.children.push(child);
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            @property --registered { syntax:'<length>'; inherits:true; initial-value:3px }
            @layer base, top;
            main { --width:12px; color:purple; font-size:18px }
            @layer base { .item { width:var(--width); width:7px; color:red;
                height:var(--registered); padding:var(--width); margin:2px;
                color:inherit; width:4px !important; height:var(--width) !important } }
            @layer top { .item { color:var(--missing,revert-layer);
                height:var(--missing,revert-layer) !important; width:9px !important } }
            .item { border:1px solid currentColor; font-size:var(--missing,inherit) }
        "#);
        sheet.rebuild_index();
        let run = |disabled| {
            let _scope = ApplicationScope::enter(disabled);
            let output = cascade(&input, &sheet, false).0;
            (output, APPLICATION_MAPPING_WORK.with(|work| work.get()))
        };
        let (actual, cached) = run(false);
        let (expected, uncached) = run(true);
        assert_styles_equal(&actual, &expected);
        for child in &actual.children {
            assert_eq!(child.style.box_.width, CssLength::Px(4.0));
            assert_eq!(child.style.text.color, actual.style.text.color);
        }
        assert!(cached[0] > 0);
        assert_eq!(cached[1], 0);
        assert_eq!(uncached[0], 0);
        assert!(uncached[1] > cached[0] * 64, "{cached:?} / {uncached:?}");
        let mut changed = sheet.clone();
        let rule = changed.rules.iter_mut().find(|rule| rule.declarations.contains_key("padding")).unwrap();
        rule.declarations.insert("padding".into(), "var(--width,5px)".into());
        rule.compile_declarations();
        changed.rebuild_index();
        let actual = { let _scope = ApplicationScope::enter(false); cascade(&actual, &changed, false).0 };
        let expected = { let _scope = ApplicationScope::enter(true); cascade(&expected, &changed, false).0 };
        assert_styles_equal(&actual, &expected);
    }

    #[test]
    fn declaration_application_mapping_budget_preserves_canonical_fallback() {
        let mut rule = CssRule::default();
        rule.has_var_refs = true;
        for index in 0..65 {
            rule.declarations.append_source(format!("neutral-unknown-{index}"), "none".into());
        }
        rule.declarations.append_source("width".into(), "var(--width,3px)".into());
        rule.compile_declarations();
        let rules = vec![rule];
        let plan = RulePlanCache::default().prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
        let actual = application_tuples(&plan, &rules, false);
        assert!(plan.application_sources.get().unwrap().is_none());
        let _scope = ApplicationScope::enter(true);
        assert_eq!(actual, application_tuples(&plan, &rules, false));
        assert_eq!(actual.len(), 66);
    }

    struct SourceSlotScope(bool);
    impl SourceSlotScope {
        fn enter(disabled: bool) -> Self {
            SOURCE_SLOT_WORK.with(|work| work.set([0; 3]));
            Self(SOURCE_SLOTS_DISABLED.with(|flag| flag.replace(disabled)))
        }
    }
    impl Drop for SourceSlotScope {
        fn drop(&mut self) {
            SOURCE_SLOTS_DISABLED.with(|flag| flag.set(self.0));
        }
    }

    fn variable_rules() -> (Vec<CssRule>, Vec<RuleMatch>) {
        let rules: Vec<_> = (0..6).map(|index| {
            let mut rule = CssRule::default();
            rule.layer_rank = index % 3;
            rule.has_custom_properties = true;
            rule.has_var_refs = true;
            for important in [false, true] {
                let block = if important { &mut rule.important_declarations } else { &mut rule.declarations };
                for noise in 0..64 {
                    block.append_source(format!("neutral-ignored-{noise}"), "none".into());
                }
                block.append_source("--space".into(), format!("{index}px"));
                block.append_source("color".into(), "red".into());
                block.append_source("--space".into(), "var(--base)".into());
                block.append_source("font-size".into(), "12px".into());
            }
            rule
        }).collect();
        let matched = (0..6).rev().map(|index|
            (if index % 2 == 0 { AUTHOR_ORIGIN_BOOST + 10 } else { 10 }, index, Some(index as u32 % 2)))
            .collect();
        (rules, matched)
    }

    fn assert_variable_sources(plan: &PreparedRulePlan, rules: &[CssRule], inline: Option<&(Declarations, Declarations)>) {
        let actual = plan.custom_declarations(rules, inline);
        let expected = collect_custom_declarations(&plan.normal, &plan.important_custom, rules, inline);
        assert_eq!(actual.len(), expected.len());
        for (index, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert!(actual == expected, "ordered custom declaration differs at {index}: {}:{} / {}:{}",
                actual.name, actual.value, expected.name, expected.value);
            assert!(std::ptr::eq(actual.name.as_ptr(), expected.name.as_ptr()));
            assert!(std::ptr::eq(actual.value.as_ptr(), expected.value.as_ptr()), "slot must borrow the canonical source");
        }
        assert_eq!(plan.context_values(rules, inline), registered_context_values(&plan.normal, rules, inline));
    }

    #[test]
    fn custom_property_source_slots_exact_order_and_strict_visit_reduction() {
        let (rules, matched) = variable_rules();
        let inline = (
            [("--space".into(), "var(--inline)".into()), ("color".into(), "green".into())].into_iter().collect(),
            [("--space".into(), "revert-layer".into()), ("font-size".into(), "14px".into())].into_iter().collect(),
        );
        let mut cache = RulePlanCache::default();
        let plan = cache.prepare(&rules, matched.clone());
        assert!(plan.variable_sources.get().is_none(), "plans without scope preparation must stay lazy");
        assert_variable_sources(&plan, &rules, Some(&inline));
        // Explicit origin/inline boundaries, not just matching final winners.
        let declarations = plan.custom_declarations(&rules, Some(&inline));
        let first_inline = declarations.iter().position(|value| value.inline).unwrap();
        assert_eq!(first_inline, 12);
        assert!(!declarations[first_inline].important);
        let important_inline = declarations.iter().position(|value| value.inline && value.important).unwrap();
        assert_eq!(important_inline, 19);
        assert!(declarations[first_inline + 1..important_inline].iter().all(|value| value.important && value.author_origin));
        assert!(declarations[important_inline + 1..].iter().all(|value| value.important && !value.author_origin));

        let run = |disabled| {
            let _scope = SourceSlotScope::enter(disabled);
            let mut cache = RulePlanCache::default();
            for _ in 0..128 {
                let plan = cache.prepare(&rules, matched.clone());
                assert_eq!(plan.custom_declarations(&rules, Some(&inline)).len(), 26);
                assert_eq!(plan.context_values(&rules, Some(&inline)).len(), 26);
            }
            assert_eq!(cache.preparations, 1);
            SOURCE_SLOT_WORK.with(|work| work.get())
        };
        let actual = run(false);
        let old = run(true);
        assert_eq!(actual[0], 6 * 2 * 68, "one source preparation, including unrelated declarations");
        assert_eq!(old[0], 0);
        assert_eq!(actual[2], 0, "no repeated canonical source scans");
        assert!(actual.iter().sum::<usize>() * 8 < old.iter().sum::<usize>(), "all setup visits: {actual:?} / {old:?}");
    }

    #[test]
    fn custom_property_source_slots_cow_same_count_order_and_metadata_guards() {
        let (mut rules, mut matched) = variable_rules();
        let mut cache = RulePlanCache::default();
        let mut prior = cache.prepare(&rules, matched.clone());
        assert_variable_sources(&prior, &rules, None);
        let retained = rules.clone();
        assert!(Arc::ptr_eq(&prior, &cache.prepare(&retained, matched.clone())));
        for change in 0..8 {
            match change {
                0 => {
                    let mut entries: Vec<_> = rules[0].declarations.iter().cloned().collect();
                    entries[66].1 = "var(--changed-base)".into();
                    let mut changed = Declarations::new();
                    for (name, value) in entries { changed.append_source(name, value); }
                    assert_eq!(rules[0].declarations.len(), changed.len());
                    rules[0].declarations = changed;
                }
                1 => {
                    let count = rules[0].declarations.len();
                    rules[0].declarations.insert("color".into(), "blue".into());
                    assert_eq!(rules[0].declarations.len(), count);
                }
                2 => rules[0].important_declarations.insert("font-size".into(), "18px".into()),
                3 => {
                    // Reorder without changing the ordered declaration multiset.
                    let mut entries: Vec<_> = rules[0].declarations.iter().cloned().collect();
                    entries.swap(0, 66);
                    let mut reordered = Declarations::new();
                    for (name, value) in entries { reordered.append_source(name, value); }
                    rules[0].declarations = reordered;
                }
                4 => rules[0].layer_rank = u32::MAX,
                5 => rules[0].has_revert_value = true,
                6 => matched[0].0 += AUTHOR_ORIGIN_BOOST,
                _ => matched[0].2 = Some(99),
            }
            let current = cache.prepare(&rules, matched.clone());
            assert!(!Arc::ptr_eq(&prior, &current), "change {change} must invalidate source offsets");
            assert_variable_sources(&current, &rules, None);
            prior = current;
        }
        // The old Arc and offsets remain paired with their original COW source.
        let original = cache.prepare(&retained, (0..6).rev().map(|index|
            (if index % 2 == 0 { AUTHOR_ORIGIN_BOOST + 10 } else { 10 }, index, Some(index as u32 % 2))).collect());
        assert_variable_sources(&original, &retained, None);
    }

    #[test]
    fn custom_property_source_slots_oversized_stream_keeps_canonical_fallback() {
        let mut rule = CssRule::default();
        rule.has_custom_properties = true;
        for index in 0..96 {
            rule.declarations.append_source(format!("--neutral-{index}"), "var(--base)".into());
        }
        rule.important_declarations.append_source("color".into(), "blue".into());
        let rules = vec![rule];
        let mut cache = RulePlanCache::default();
        let plan = cache.prepare(&rules, vec![(AUTHOR_ORIGIN_BOOST, 0, None)]);
        assert_variable_sources(&plan, &rules, None);
        assert!(plan.variable_sources.get().unwrap().is_none(), "offset budget must fall back, never truncate");
        let scans = SOURCE_SLOT_WORK.with(|work| work.get()[0]);
        for _ in 0..3 { assert_variable_sources(&plan, &rules, None); }
        assert_eq!(SOURCE_SLOT_WORK.with(|work| work.get()[0]), scans, "oversize preparation is attempted only once");
    }

    #[test]
    fn custom_property_source_slots_full_style_context_state_and_mutation_parity() {
        let static_values = "margin:1px;padding:2px;border:1px solid;display:block;opacity:0.9;\
            height:8px;min-height:2px;max-height:30px;position:relative;top:0;left:0;\
            text-align:start;white-space:normal;overflow:hidden;box-sizing:border-box;";
        for typed in [false, true] {
            let registration = if typed { r#"@property --space {syntax:"<length>";inherits:false;initial-value:3px;}
                @property --ink {syntax:"<color>";inherits:true;initial-value:blue;}"# } else { "" };
            let mut html = format!(r#"<style>{registration}
                :root {{ --base:12px;--ink:rgb(10,20,30);--label:"neutral";font-size:20px; }}
                @layer base, top;
                @layer base {{ .item {{ {static_values} --space:var(--base);width:var(--space);color:var(--ink); }} }}
                @layer top {{ .item {{ --space:calc(1em + 1rem + 1vw); }} }}
                .item:hover {{ --ink:red;color:var(--ink); }}
                .item:visited {{ --ink:purple;color:var(--ink); }}
                .item::before {{ content:var(--label);color:inherit;width:var(--space); }}
                </style><main>"#);
            for index in 0..32 {
                html.push_str(&format!("<a id=neutral{index} class=item href='/neutral{index}' style='--label:var(--base);font-size:13px;color:var(--ink)!important'>Neutral</a>"));
            }
            html.push_str("</main>");
            let doc = crate::parse_html(&html);
            let mut sheet = doc.stylesheet.clone();
            assert_eq!(sheet.property_registrations.len(), if typed { 2 } else { 0 },
                "the HTML fixture must retain its registration sources");
            for turn in 0..3 {
                if turn == 1 {
                    let rule = sheet.rules.iter_mut().find(|rule| rule.declarations.contains_key("--base")).unwrap();
                    let count = rule.declarations.len();
                    rule.declarations.insert("--base".into(), "17px".into());
                    assert_eq!(rule.declarations.len(), count);
                }
                let viewport_width = if turn == 0 { 320.0 } else { 640.0 };
                // parse_html retains at-rule sources but its basic cascade does
                // not activate registrations for a viewport. Use the canonical
                // preparation before exercising the active-table COW mutation.
                sheet.resolve_variables_for_viewport(viewport_width, 240.0);
                assert_eq!(sheet.registered_properties.len(), if typed { 2 } else { 0 });
                if turn == 2 && typed {
                    Arc::make_mut(&mut sheet.registered_properties).get_mut("--space")
                        .expect("viewport-activated --space registration").inherits = true;
                }
                if typed {
                    assert_eq!(sheet.registered_properties["--space"].inherits, turn == 2);
                    assert_eq!(sheet.registered_properties["--space"].syntax, "<length>");
                    assert_eq!(sheet.registered_properties["--ink"].syntax, "<color>");
                }
                let run = |disabled| {
                    let _scope = SourceSlotScope::enter(disabled);
                    let mut root = doc.root.clone();
                    let hovered = crate::dom::query_selector(&root, "#neutral0").unwrap().node_id;
                    apply_cascade_vp_hover(&mut root, &sheet, None, 16.0,
                        viewport_width, 240.0, 0, false,
                        &HashSet::from([hovered]));
                    (root, SOURCE_SLOT_WORK.with(|work| work.get()))
                };
                let (actual, work) = run(false);
                let (expected, _) = run(true);
                assert_styles_equal(&actual, &expected);
                assert!(work[1] > 0, "real cascade must use source slots");
            }
        }
    }

    fn fixture_rules() -> Vec<CssRule> {
        (0..64)
            .map(|index| {
                let mut rule = CssRule::default();
                rule.layer_rank = index % 4;
                rule.declarations.insert("color".into(), "red".into());
                rule.important_declarations
                    .insert("--tone".into(), "blue".into());
                rule.has_custom_properties = true;
                rule
            })
            .collect()
    }

    fn matches() -> Vec<RuleMatch> {
        (0..64)
            .rev()
            .map(|index| (index as u32, index, Some(index as u32 % 3)))
            .collect()
    }

    #[test]
    fn repeated_unshareable_nodes_prepare_once() {
        let rules = fixture_rules();
        let mut cache = RulePlanCache::default();
        let first = cache.prepare(&rules, matches());
        for _ in 0..1024 {
            assert!(Arc::ptr_eq(&first, &cache.prepare(&rules, matches())));
        }
        assert_eq!(cache.preparations, 1);
        let mut normal = matches();
        normal.sort_by(|&a, &b| normal_cascade_cmp(&rules, a, b));
        let mut important = normal.clone();
        important.sort_by(|&a, &b| important_cascade_cmp(&rules, a, b));
        assert_eq!(first.normal, normal);
        assert_eq!(first.important, important);
        assert_eq!(first.important_custom, important);
    }

    #[test]
    fn exact_source_and_scope_changes_invalidate() {
        let mut rules = fixture_rules();
        let mut cache = RulePlanCache::default();
        let mut previous = cache.prepare(&rules, matches());
        for change in 0..6 {
            match change {
                0 => rules[0].declarations.insert("color".into(), "green".into()),
                1 => rules[0]
                    .important_declarations
                    .insert("--tone".into(), "red".into()),
                2 => rules[0].layer_rank = u32::MAX,
                3 => rules[0].has_revert_value = true,
                4 => rules[0].has_var_refs = true,
                _ => rules[0].has_custom_properties = false,
            }
            let next = cache.prepare(&rules, matches());
            assert!(!Arc::ptr_eq(&previous, &next));
            previous = next;
        }
        let mut proximity = matches();
        proximity[0].2 = Some(500);
        assert!(!Arc::ptr_eq(&previous, &cache.prepare(&rules, proximity)));
        let mut reordered = matches();
        reordered.swap(0, 1);
        assert!(!Arc::ptr_eq(&previous, &cache.prepare(&rules, reordered)));
        let other_source = fixture_rules();
        assert!(!Arc::ptr_eq(
            &previous,
            &cache.prepare(&other_source, matches())
        ));
    }

    #[test]
    fn cow_clones_reuse_but_same_length_declaration_reorder_does_not() {
        let mut rules = fixture_rules();
        rules[0]
            .declarations
            .append_source("display".into(), "block".into());
        let mut cache = RulePlanCache::default();
        let first = cache.prepare(&rules, matches());
        assert!(first.has_explicit_display);
        assert!(Arc::ptr_eq(
            &first,
            &cache.prepare(&rules.clone(), matches())
        ));
        // Same property/value set, different order: never validate by a set/hash.
        rules[0].declarations.insert("color".into(), "red".into());
        assert_eq!(rules[0].declarations.len(), 2);
        let next = cache.prepare(&rules, matches());
        assert!(!Arc::ptr_eq(&first, &next));
        assert_eq!(cache.preparations, 2);
    }

    #[test]
    fn retention_is_bounded_and_overflow_still_prepares_correctly() {
        let rules = fixture_rules();
        let mut cache = RulePlanCache::default();
        for scope in 0..1100 {
            let mut matched = matches();
            matched[0].2 = Some(scope);
            let plan = cache.prepare(&rules, matched);
            assert_eq!(plan.normal.len(), 64);
        }
        assert_eq!(cache.retained_rules, MAX_PLAN_RULES);
        assert_eq!(cache.plans.len(), 1024);
    }

    fn cascade(input: &WebCore, sheet: &Stylesheet, disabled: bool) -> (WebCore, usize, usize) {
        struct Reset(bool);
        impl Drop for Reset {
            fn drop(&mut self) {
                REUSE_DISABLED.with(|flag| flag.set(self.0));
            }
        }
        let _reset = Reset(REUSE_DISABLED.with(|flag| flag.replace(disabled)));
        PREPARATIONS.with(|count| count.set(0));
        REPLAY_SNAPSHOTS.with(|count| count.set(0));
        let mut output = input.clone();
        apply_cascade(&mut output, sheet, None, 16.0);
        (
            output,
            PREPARATIONS.with(|count| count.get()),
            REPLAY_SNAPSHOTS.with(|count| count.get()),
        )
    }

    fn assert_styles_equal(actual: &WebCore, expected: &WebCore) {
        assert_eq!(
            actual.style.as_ref(),
            expected.style.as_ref(),
            "{:?}",
            actual.attributes.get("id")
        );
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_styles_equal(actual, expected);
        }
    }

    #[test]
    fn canonical_cold_cascade_parity_and_operation_savings() {
        let mut input = WebCore::new("main");
        input.node_id = 1;
        for index in 0..128 {
            let mut node = WebCore::new("a");
            node.node_id = index + 2;
            node.attributes.insert("id", format!("unique-{index}"));
            node.attributes.insert("class", "item");
            node.attributes.insert("href", format!("/unique-{index}"));
            if index % 2 == 0 {
                node.attributes
                    .insert("style", "color:green; width:9px !important");
            }
            input.children.push(node);
        }
        for contextual in [false, true] {
            let mut sheet = Stylesheet::default();
            sheet.parse_and_add_author(
                r#"
                @layer first, second;
                main { --width: 12px; color:purple }
                @layer first { .item { display:block; color:red; width:4px !important } }
                @layer second { .item { color:blue; width:7px !important } }
                .item { height:var(--width); border:1px solid currentColor }
                .item:hover { color:orange }
                .item::before { content:'prefix'; color:inherit }
            "#,
            );
            if contextual {
                sheet.parse_and_add_author(r#"
                    @layer second { .item { color:revert-layer; height:var(--absent, revert-layer) !important } }
                    .item { --local:var(--width); padding:var(--local); color-scheme:light }
                "#);
            }
            sheet.rebuild_index();
            let (actual, prepared, snapshots) = cascade(&input, &sheet, false);
            let (expected, baseline_prepared, baseline_snapshots) = cascade(&input, &sheet, true);
            assert_styles_equal(&actual, &expected);
            assert_eq!(prepared, 3, "root, element sequence, and shared before-pseudo sequence");
            assert_eq!(baseline_prepared, 257, "root plus element and pseudo per item");
            if !contextual {
                assert_eq!(snapshots, 0);
                assert!(baseline_snapshots >= 256, "two author layers per item");
            }
        }
    }
}
