//! CSSOM rule objects for the at-rules this engine keeps in per-kind lists
//! rather than in the style rule list: `CSSPageRule` / `CSSMarginRule`
//! (css-page-3 §8, cssom-1 §6.4.6) and `CSSCounterStyleRule`
//! (css-counter-styles-3 §9.2), and `CSSPositionTryRule`
//! (css-anchor-position-1 §5.3.1), `CSSFontFeatureValuesRule` (css-fonts-4
//! §6.9.4) and `CSSKeyframesRule` (css-animations-1 §6.2). `CssomRuleRef` and
//! `CssomSlot` give them a place in the sheet's `cssRules` order.
//!
//! There is no script engine, so these are the Rust-level shapes of those
//! interfaces: getters return the CSSOM serialization and setters ignore
//! invalid values the way the IDL setters do. Values are Chrome 155's where
//! the specs leave serialization open.

use super::rule::{CounterStyleRule, Declarations, PageMarginRule, PageRule};

/// `CSSRule.type` constants (cssom-1 §6.4.2).
pub const PAGE_RULE: u16 = 6;
pub const MARGIN_RULE: u16 = 9;
pub const COUNTER_STYLE_RULE: u16 = 11;

/// Normalizes a declared value for a CSSOM getter: component values joined
/// by single spaces, with no space before a comma. Strings stay intact.
fn normalize_value(value: &str) -> String {
    let mut out = String::new();
    for token in super::syntax::split_component_tokens(value.trim()) {
        if token == "," {
            out.push(',');
            continue;
        }
        if !out.is_empty() { out.push(' '); }
        out.push_str(token);
    }
    out
}

// ── Declaration blocks shared by @page and margin rules ─────────────────────

fn declaration_block(normal: &Declarations, important: &Declarations) -> crate::dom::style_declaration::Block {
    crate::dom::style_declaration::Block::parse(&block_css_text(normal, important))
}

fn block_property(normal: &Declarations, important: &Declarations, name: &str) -> String {
    declaration_block(normal, important).get(&name.to_ascii_lowercase()).unwrap_or_default()
}

fn block_priority(normal: &Declarations, important: &Declarations, name: &str) -> &'static str {
    if declaration_block(normal, important).priority(&name.to_ascii_lowercase()) == Some(true) {
        "important"
    } else {
        ""
    }
}

/// Whether `value` is valid for `name` in a page context: the page
/// descriptors use the page grammars, anything else its property grammar.
fn page_value_valid(name: &str, value: &str) -> bool {
    match name {
        "size" => super::page::parse_page_size(value).is_some(),
        "page-orientation" => ["upright", "rotate-left", "rotate-right"]
            .iter().any(|keyword| super::syntax::keyword_eq(value, keyword)),
        "margin" => {
            let parts = super::syntax::split_component_tokens(value);
            (1..=4).contains(&parts.len())
                && parts.iter().all(|part| super::value_parse::parse_length_checked(part).is_some())
        }
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" =>
            super::value_parse::parse_length_checked(value).is_some(),
        "content" => super::rule::css_wide_keyword(value).is_some()
            || super::content_value_for_source(value).is_some(),
        _ => {
            let id = super::properties::resolve(name);
            id != super::properties::PropertyId::Unknown
                && (super::rule::css_wide_keyword(value).is_some()
                    || super::apply::declaration_grammar_memo(id, value))
        }
    }
}

/// `CSSStyleDeclaration.setProperty()` on a rule's block. An empty value
/// removes the property; an invalid value or priority changes nothing.
fn block_set(normal: &mut Declarations, important: &mut Declarations, name: &str, value: &str, priority: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    let value = value.trim();
    let mut block = declaration_block(normal, important);
    if value.is_empty() {
        if !block.remove(&name) { return false; }
    } else {
        let important_priority = match priority {
            "" => false,
            priority if priority.eq_ignore_ascii_case("important") => true,
            _ => return false,
        };
        if !page_value_valid(&name, value) { return false; }
        block.set(&name, value, important_priority);
    }
    (*normal, *important) = super::parser::parse_declarations_important(&block.storage_text());
    true
}

fn block_replace(normal: &mut Declarations, important: &mut Declarations, text: &str) -> bool {
    let mut block = crate::dom::style_declaration::Block::parse(text);
    let invalid: Vec<_> = (0..block.len())
        .filter_map(|index| block.item(index))
        .filter(|name| block.get(name).is_some_and(|value| !page_value_valid(name, &value)))
        .collect();
    for name in invalid {
        block.remove(&name);
    }
    let (next_normal, next_important) = super::parser::parse_declarations_important(&block.storage_text());
    if block_css_text(normal, important) == block_css_text(&next_normal, &next_important) {
        return false;
    }
    (*normal, *important) = (next_normal, next_important);
    true
}

/// `name: value;` declarations, as a rule block's `cssText` lists them.
pub(crate) fn declarations_css_text(normal: &Declarations, important: &Declarations) -> String {
    block_css_text(normal, important)
}

fn block_css_text(normal: &Declarations, important: &Declarations) -> String {
    let mut out = Vec::new();
    for (name, value) in normal.iter() {
        if !important.contains_key(name) { out.push(format!("{name}: {};", value.trim())); }
    }
    for (name, value) in important.iter() {
        out.push(format!("{name}: {} !important;", value.trim()));
    }
    out.join(" ")
}

impl PageMarginRule {
    pub fn rule_type(&self) -> u16 { MARGIN_RULE }
    /// `CSSMarginRule.name`, such as `top-left`.
    pub fn margin_name(&self) -> &str { &self.name }
    pub fn style_property_value(&self, name: &str) -> String {
        block_property(&self.declarations, &self.important_declarations, name)
    }
    pub fn style_property_priority(&self, name: &str) -> &'static str {
        block_priority(&self.declarations, &self.important_declarations, name)
    }
    pub fn set_style_property(&mut self, name: &str, value: &str, priority: &str) -> bool {
        block_set(&mut self.declarations, &mut self.important_declarations, name, value, priority)
    }
    pub fn style_length(&self) -> usize {
        declaration_block(&self.declarations, &self.important_declarations).len()
    }
    pub fn style_item(&self, index: usize) -> Option<String> {
        declaration_block(&self.declarations, &self.important_declarations).item(index)
    }
    pub fn style_css_text(&self) -> String {
        block_css_text(&self.declarations, &self.important_declarations)
    }
    pub(crate) fn set_style_css_text(&mut self, text: &str) -> bool {
        block_replace(&mut self.declarations, &mut self.important_declarations, text)
    }
    /// `@top-left { content: "x"; }`.
    pub fn css_text(&self) -> String {
        let block = self.style_css_text();
        if block.is_empty() { format!("@{} {{ }}", self.name) } else { format!("@{} {{ {block} }}", self.name) }
    }
}

impl PageRule {
    pub fn rule_type(&self) -> u16 { PAGE_RULE }
    /// `CSSPageRule.selectorText`.
    pub fn selector_text(&self) -> &str { &self.selector }
    /// Setting `selectorText`: an invalid `<page-selector-list>` is ignored.
    /// The spec allows lists and several pseudo-classes, which Chrome 155
    /// rejects (`:first, :left`); this follows the spec.
    pub fn set_selector_text(&mut self, text: &str) -> bool {
        let Some((selectors, selector)) = super::page::parse_page_selector_list_with_text(text) else { return false };
        self.selector = selector;
        self.selectors = selectors;
        true
    }
    pub fn style_property_value(&self, name: &str) -> String {
        block_property(&self.declarations, &self.important_declarations, name)
    }
    pub fn style_property_priority(&self, name: &str) -> &'static str {
        block_priority(&self.declarations, &self.important_declarations, name)
    }
    /// `style.setProperty()`. Page descriptors (`size`, `page-orientation`,
    /// `margin*`) validate against their page grammars, as in Chrome
    /// (`size: bogus` is ignored); other properties against theirs.
    pub fn set_style_property(&mut self, name: &str, value: &str, priority: &str) -> bool {
        block_set(&mut self.declarations, &mut self.important_declarations, name, value, priority)
    }
    pub fn remove_style_property(&mut self, name: &str) -> String {
        let old = self.style_property_value(name);
        self.set_style_property(name, "", "");
        old
    }
    pub fn style_length(&self) -> usize {
        declaration_block(&self.declarations, &self.important_declarations).len()
    }
    pub fn style_item(&self, index: usize) -> Option<String> {
        declaration_block(&self.declarations, &self.important_declarations).item(index)
    }
    pub fn style_css_text(&self) -> String {
        block_css_text(&self.declarations, &self.important_declarations)
    }
    pub(crate) fn set_style_css_text(&mut self, text: &str) -> bool {
        block_replace(&mut self.declarations, &mut self.important_declarations, text)
    }
    /// `CSSPageRule.cssRules`: the margin rules.
    pub fn css_rules(&self) -> &[PageMarginRule] { &self.margin_rules }
    pub fn css_rules_mut(&mut self) -> &mut [PageMarginRule] { &mut self.margin_rules }
    /// `@page :first { margin: 1in; @top-left { content: "x"; } }`; an empty
    /// rule is `@page { }`.
    pub fn css_text(&self) -> String {
        let mut parts = Vec::new();
        let block = self.style_css_text();
        if !block.is_empty() { parts.push(block); }
        parts.extend(self.margin_rules.iter().map(PageMarginRule::css_text));
        let head = if self.selector.is_empty() { "@page".to_owned() } else { format!("@page {}", self.selector) };
        if parts.is_empty() { format!("{head} {{ }}") } else { format!("{head} {{ {} }}", parts.join(" ")) }
    }
}

// ── @counter-style ──────────────────────────────────────────────────────────

/// The descriptors in `CSSCounterStyleRule` attribute order, which is also
/// Chrome's `cssText` order.
pub const COUNTER_STYLE_DESCRIPTORS: [&str; 10] = ["system", "symbols", "additive-symbols",
    "negative", "prefix", "suffix", "range", "pad", "speak-as", "fallback"];

/// Names a counter style rule cannot take (css-counter-styles-3 §3, §9.2).
const NON_OVERRIDABLE: [&str; 6] = ["decimal", "disc", "square", "circle", "disclosure-open", "disclosure-closed"];
const CSS_WIDE: [&str; 6] = ["initial", "inherit", "unset", "revert", "revert-layer", "default"];

/// `<counter-style-name>`: one `<custom-ident>` other than `none`.
fn counter_style_name(value: &str) -> Option<String> {
    let value = value.trim();
    let (name, end) = super::syntax::consume_identifier(value)?;
    (end == value.len()
        && !std::iter::once("none").chain(CSS_WIDE).any(|keyword| name.eq_ignore_ascii_case(keyword)))
        .then_some(name)
}

/// The algorithm family of a `system` value, and the value normalized the
/// way Chrome serializes it (`fixed` → `fixed 1`). `None` when invalid.
fn parse_system(value: &str) -> Option<(&'static str, String)> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    let keyword = super::syntax::keyword_token(tokens.first()?)?.to_ascii_lowercase();
    match (keyword.as_str(), tokens.len()) {
        ("cyclic", 1) => Some(("cyclic", keyword)),
        ("numeric", 1) => Some(("numeric", keyword)),
        ("alphabetic", 1) => Some(("alphabetic", keyword)),
        ("symbolic", 1) => Some(("symbolic", keyword)),
        ("additive", 1) => Some(("additive", keyword)),
        ("fixed", 1) => Some(("fixed", "fixed 1".into())),
        ("fixed", 2) => {
            let first = super::calc::parse_descriptor_integer(tokens[1])
                .or_else(|| tokens[1].parse::<i32>().ok())?;
            Some(("fixed", format!("fixed {first}")))
        }
        ("extends", 2) => {
            let name = counter_style_name(tokens[1])?;
            Some(("extends", format!("extends {}", super::syntax::serialize_identifier(&name))))
        }
        _ => None,
    }
}

/// `speak-as`: `auto | bullets | numbers | words | spell-out | <counter-style-name>`.
fn speak_as_valid(value: &str) -> bool {
    ["auto", "bullets", "numbers", "words", "spell-out"].iter().any(|keyword| super::syntax::keyword_eq(value.trim(), keyword))
        || counter_style_name(value).is_some()
}

/// Whether `value` is valid for the counter-style descriptor `name`.
pub(crate) fn counter_style_descriptor_valid(name: &str, value: &str) -> bool {
    use super::parser as p;
    match name {
        "system" => parse_system(value).is_some(),
        "symbols" => p::parse_counter_style_symbols(value).is_some(),
        "additive-symbols" => p::parse_counter_style_additive_symbols(value).is_some(),
        "negative" => p::parse_counter_style_negative(value).is_some(),
        "prefix" | "suffix" => p::parse_counter_style_symbol(value).is_some(),
        "range" => p::parse_counter_style_range(value).is_some(),
        "pad" => p::parse_counter_style_weighted_symbol(value).is_some_and(|(width, _)| width >= 0),
        "speak-as" => speak_as_valid(value),
        "fallback" => counter_style_name(value).is_some(),
        _ => false,
    }
}

impl CounterStyleRule {
    pub fn rule_type(&self) -> u16 { COUNTER_STYLE_RULE }

    /// `CSSCounterStyleRule.name`.
    pub fn counter_style_name(&self) -> String { super::syntax::serialize_identifier(&self.name) }

    /// Setting `name`: ignored unless the value is a `<counter-style-name>`
    /// other than a non-overridable name. A predefined name is lowercased
    /// (Chrome 155: `Lower-Roman` → `lower-roman`, `DISC` ignored).
    pub fn set_counter_style_name(&mut self, value: &str) -> bool {
        let Some(mut name) = counter_style_name(value) else { return false };
        if NON_OVERRIDABLE.iter().any(|reserved| name.eq_ignore_ascii_case(reserved)) {
            return false;
        }
        if super::cascade::predefined_counter_styles().keys().any(|known| known.eq_ignore_ascii_case(&name)) {
            name.make_ascii_lowercase();
        }
        self.name = name;
        true
    }

    /// A descriptor attribute (`system`, `symbols`, `additive-symbols`, …):
    /// the last valid declared value, serialized, or `""` when absent.
    pub fn descriptor(&self, name: &str) -> String {
        let name = name.to_ascii_lowercase();
        let Some(value) = self.declarations.iter().rev()
            .find(|(key, value)| *key == name && counter_style_descriptor_valid(&name, value))
            .map(|(_, value)| value.as_str())
        else { return String::new() };
        if name == "system" {
            return parse_system(value).map(|(_, text)| text).unwrap_or_default();
        }
        normalize_value(value)
    }

    fn system_family(&self) -> &'static str {
        let system = self.descriptor("system");
        if system.is_empty() { "symbolic" } else { parse_system(&system).map_or("symbolic", |(family, _)| family) }
    }

    /// Setting a descriptor attribute. Ignored when the value does not match
    /// the descriptor's grammar, when it would leave the rule defining no
    /// counter style, or (for `system`) when it changes the algorithm family;
    /// `fixed 1` → `fixed 3` and `extends a` → `extends b` are allowed (WPT
    /// `cssom-system-setter-*`).
    pub fn set_descriptor(&mut self, name: &str, value: &str) -> bool {
        let name = name.to_ascii_lowercase();
        if !COUNTER_STYLE_DESCRIPTORS.contains(&name.as_str()) || !counter_style_descriptor_valid(&name, value) {
            return false;
        }
        let family = self.system_family();
        let symbol_count = |symbols: &str| super::parser::parse_counter_style_symbols(symbols).map_or(0, |list| list.len());
        let ok = match name.as_str() {
            "system" => parse_system(value).is_some_and(|(next, _)| next == family),
            "symbols" => match family {
                "extends" | "additive" => false,
                "alphabetic" | "numeric" => symbol_count(value) >= 2,
                _ => symbol_count(value) >= 1,
            },
            "additive-symbols" => family == "additive",
            _ => true,
        };
        if !ok {
            return false;
        }
        let stored = if name == "system" { parse_system(value).map(|(_, text)| text).unwrap_or_default() } else { value.trim().to_owned() };
        self.declarations.insert(name, stored);
        self.range = None;
        self.symbols = None;
        self.additive_symbols = None;
        self.negative = None;
        self.pad = None;
        self.prefix = None;
        self.suffix = None;
        super::parser::compile_counter_style_descriptors(self);
        true
    }

    /// `@counter-style foo { system: fixed 3; symbols: A "B" C; }`, with the
    /// descriptors in attribute order (Chrome 155's).
    pub fn css_text(&self) -> String {
        let block: Vec<String> = COUNTER_STYLE_DESCRIPTORS.iter().filter_map(|name| {
            let value = self.descriptor(name);
            (!value.is_empty()).then(|| format!("{name}: {value};"))
        }).collect();
        let name = self.counter_style_name();
        if block.is_empty() { format!("@counter-style {name} {{ }}") } else { format!("@counter-style {name} {{ {} }}", block.join(" ")) }
    }
}

impl super::Stylesheet {
    /// The sheet's `@counter-style` rules in source order — its
    /// `CSSCounterStyleRule`s. The predefined catalogue lives elsewhere.
    pub fn author_counter_style_rules(&self) -> impl Iterator<Item = &CounterStyleRule> {
        self.counter_styles.iter()
    }

    pub(crate) fn author_counter_style_rule_mut(&mut self, index: usize) -> Option<&mut CounterStyleRule> {
        self.counter_styles.get_mut(index)
    }
}

/// `CSSRule.type` of rules defined after the constants were frozen
/// (cssom-1 §6.4.2), such as `CSSPositionTryRule`.
pub const UNTYPED_RULE: u16 = 0;

impl super::anchor::PositionTryRule {
    pub fn rule_type(&self) -> u16 { UNTYPED_RULE }
    /// `CSSPositionTryRule.name`, serialized as an identifier
    /// (`@position-try --\{` gives `--\{`, WPT at-position-try-cssom).
    pub fn rule_name(&self) -> String { super::syntax::serialize_identifier(&self.name) }
    /// `style.getPropertyValue()`: the declared value of an accepted
    /// property, or empty. Shorthands are not split into longhands.
    pub fn style_property_value(&self, name: &str) -> String {
        let name = name.trim().to_ascii_lowercase();
        self.declarations.iter().rev().find(|(property, _)| *property == name)
            .map(|(_, value)| normalize_value(value)).unwrap_or_default()
    }
    /// `style.length`: the declarations, in order.
    pub fn style_length(&self) -> usize { self.declarations.len() }
    /// `style.item(index)`.
    pub fn style_item(&self, index: usize) -> Option<&str> {
        self.declarations.get(index).map(|(property, _)| property.as_str())
    }
    /// `style.setProperty()` on `CSSPositionTryDescriptors`: only the
    /// properties §5.3 accepts, with valid values; an empty value removes the
    /// property. `!important` is invalid in the rule (WPT
    /// at-position-try-allowed-declarations), so an `important` priority is
    /// rejected; Chrome 155 keeps it through CSSOM.
    pub fn set_style_property(&mut self, name: &str, value: &str, priority: &str) -> bool {
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if !super::anchor::position_try_accepts(&name) || !priority.is_empty() { return false; }
        if value.is_empty() {
            let before = self.declarations.len();
            self.declarations.retain(|(property, _)| *property != name);
            return before != self.declarations.len();
        }
        if value.contains('!') || !super::parser::declaration_is_valid(&name, value) { return false; }
        match self.declarations.iter_mut().find(|(property, _)| *property == name) {
            Some((_, old)) => *old = value.to_owned(),
            None => self.declarations.push((name, value.to_owned())),
        }
        true
    }
    pub fn remove_style_property(&mut self, name: &str) -> String {
        let old = self.style_property_value(name);
        self.set_style_property(name, "", "");
        old
    }
    /// `style.cssText`: `top: anchor(bottom); margin: 1px 2px;`.
    pub fn style_css_text(&self) -> String {
        self.declarations.iter().map(|(property, value)| format!("{property}: {};", normalize_value(value)))
            .collect::<Vec<_>>().join(" ")
    }
    /// Setting `style.cssText` replaces the block, keeping only accepted
    /// declarations (WPT: `color:red;top:10px;` leaves one).
    pub fn set_style_css_text(&mut self, text: &str) {
        if let Some(parsed) = super::anchor::parse_position_try_rule("--placeholder", text) {
            self.declarations = parsed.declarations;
        }
    }
    /// `@position-try --a { top: anchor(bottom); }`; an empty rule is
    /// `@position-try --a { }`.
    pub fn css_text(&self) -> String {
        let block = self.style_css_text();
        if block.is_empty() { format!("@position-try {} {{ }}", self.rule_name()) }
        else { format!("@position-try {} {{ {block} }}", self.rule_name()) }
    }
}

impl crate::types::Document {
    /// The document's `CSSPositionTryRule`s, in source order.
    pub fn position_try_rules(&self) -> &[super::anchor::PositionTryRule] { &self.stylesheet.position_try }

    /// Mutate one `CSSPositionTryRule`, then restyle, so anchored boxes
    /// that use it as a fallback are placed again. Returns `None` for an
    /// out-of-range index.
    pub fn with_position_try_rule<R>(&mut self, index: usize,
        edit: impl FnOnce(&mut super::anchor::PositionTryRule) -> R) -> Option<R> {
        self.sync_author_aggregate_for_edit();
        let rule = self.stylesheet.position_try.get_mut(index)?;
        let result = edit(rule);
        self.persist_aggregate_kind_rule(CssomRuleKind::PositionTry, index);
        self.style_dirty = true;
        Some(result)
    }

    /// The document's `CSSPageRule`s, in source order.
    pub fn page_rules(&self) -> &[PageRule] { &self.stylesheet.page_rules }

    /// The named pages of the root flow (css-page-3 §5.1.1): the first
    /// page's name and the forced breaks that `page` changes introduce.
    pub fn named_page_flow(&self) -> super::page::NamedPageFlow { super::page::named_page_flow(&self.root) }

    /// Resolves the page context of page `index` whose used page name is
    /// `name` (`@page` rules matched by that name, `:first` and side).
    pub fn resolve_named_page(&self, index: usize, name: Option<&str>) -> super::page::ResolvedPage {
        let root_rtl = self.root.style.text.direction == crate::types::Direction::RTL;
        let info = super::page::PageInfo { name, ..super::page::PageInfo::nth(index, root_rtl) };
        self.stylesheet.resolve_page(&info)
    }

    /// Mutate one `CSSPageRule` (selector, style or margin rules), then
    /// restyle. Returns `None` for an out-of-range index.
    pub fn with_page_rule<R>(&mut self, index: usize, edit: impl FnOnce(&mut PageRule) -> R) -> Option<R> {
        self.sync_author_aggregate_for_edit();
        let rule = self.stylesheet.page_rules.get_mut(index)?;
        let result = edit(rule);
        self.persist_aggregate_kind_rule(CssomRuleKind::Page, index);
        self.style_dirty = true;
        Some(result)
    }

    /// The document's `CSSKeyframesRule`s, in source order.
    pub(crate) fn keyframes_rules(&self) -> &[super::keyframes::KeyframeRule] { &self.stylesheet.keyframe_rules }

    /// Mutate one `CSSKeyframesRule`, then re-resolve keyframes and restyle.
    /// Returns `None` for an out-of-range index.
    pub(crate) fn with_keyframes_rule<R>(&mut self, index: usize,
        edit: impl FnOnce(&mut super::keyframes::KeyframeRule) -> R) -> Option<R> {
        self.sync_author_aggregate_for_edit();
        let result = self.stylesheet.with_keyframes_rule(index, edit)?;
        self.persist_aggregate_kind_rule(CssomRuleKind::Keyframes, index);
        self.style_dirty = true;
        Some(result)
    }

    /// The document's `CSSCounterStyleRule`s, in source order.
    pub fn counter_style_rules(&self) -> Vec<&CounterStyleRule> {
        self.stylesheet.author_counter_style_rules().collect()
    }

    /// Mutate one `CSSCounterStyleRule`, then restyle, so markers
    /// that use it re-render. Returns `None` for an out-of-range index.
    pub fn with_counter_style_rule<R>(&mut self, index: usize, edit: impl FnOnce(&mut CounterStyleRule) -> R) -> Option<R> {
        self.sync_author_aggregate_for_edit();
        let rule = self.stylesheet.author_counter_style_rule_mut(index)?;
        let result = edit(rule);
        self.persist_aggregate_kind_rule(CssomRuleKind::CounterStyle, index);
        self.style_dirty = true;
        Some(result)
    }
}

// ── The shared rule list ────────────────────────────────────────────────────

/// The at-rules this engine keeps outside `Stylesheet::rules`, each in its
/// own list, that the CSSOM rule list interleaves with the style rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CssomRuleKind {
    Page,
    CounterStyle,
    PositionTry,
    FontFeatureValues,
    /// `@font-palette-values` (css-fonts-4 §9.2).
    FontPaletteValues,
    Keyframes,
    FontFace,
    /// An `@font-face` inside a feature-free `@media` that never matches
    /// (`print`, `not all`): listed by the CSSOM (cssom-1 §6.4.7), never
    /// loaded (css-conditional-3 §3; `Stylesheet::inert_font_faces`).
    InertFontFace,
    Property,
    /// `@import`, `@namespace` and `@layer` statements (`StatementRule`).
    Statement,
    /// `@view-transition` (css-view-transitions-2 §5.4, `CSSViewTransitionRule`).
    ViewTransition,
}

impl CssomRuleKind {
    pub(crate) const ALL: [Self; 11] = [Self::Page, Self::CounterStyle, Self::PositionTry, Self::FontFeatureValues,
        Self::FontPaletteValues,
        Self::Keyframes, Self::FontFace, Self::InertFontFace, Self::Property, Self::Statement, Self::ViewTransition];

    /// The kind an `insertRule()` text starts with, if it is one of these.
    pub(crate) fn of_rule_text(text: &str) -> Option<Self> {
        let (name, _) = super::syntax::at_keyword(text.trim_start())?;
        Some(match name.to_ascii_lowercase().as_str() {
            "page" => Self::Page,
            "counter-style" => Self::CounterStyle,
            "position-try" => Self::PositionTry,
            "font-feature-values" => Self::FontFeatureValues,
            "font-palette-values" => Self::FontPaletteValues,
            "view-transition" => Self::ViewTransition,
            "keyframes" | "-webkit-keyframes" => Self::Keyframes,
            "font-face" => Self::FontFace,
            "property" => Self::Property,
            "import" | "namespace" => Self::Statement,
            // `@layer a;` is a statement; `@layer a { … }` is a block whose
            // style rules list flat.
            "layer" if super::syntax::rule_prelude_end(text.trim_start())
                .is_none_or(|(_, delimiter)| delimiter == b';') => Self::Statement,
            _ => return None,
        })
    }
}

// ── Statement at-rules: CSSImportRule (cssom-1 §6.4.4), CSSNamespaceRule
// (§6.4.11) and CSSLayerStatementRule (css-cascade-5 §7.2) ──────────────────

pub const IMPORT_RULE: u16 = 3;
pub const NAMESPACE_RULE: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementKind { Import, Namespace, Layer }

/// One top-level statement at-rule, kept for the CSSOM rule list. Its
/// effect lives elsewhere: imported sheets are spliced in by the loader,
/// namespace prefixes resolve at parse time, layer names join `layer_order`.
#[derive(Clone, Debug, PartialEq)]
pub struct StatementRule {
    pub kind: StatementKind,
    /// `@import`: the URL; `@namespace`: the namespace URI.
    pub href: String,
    /// `@namespace`: the prefix (`""` for the default namespace).
    pub prefix: String,
    /// `@layer`: the names; `@import`: the media/supports/layer tail.
    pub names: Vec<String>,
    /// From an author sheet (the UA sheet declares `@namespace svg`/`xml`).
    pub author_origin: bool,
}

impl StatementRule {
    /// Parse one statement (`@layer a, b;`), as the parser accepts it; `None`
    /// for an invalid one or another at-rule.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (name, end) = super::syntax::at_keyword(text)?;
        let prelude = text[end..].trim().trim_end_matches(';').trim();
        match name.to_ascii_lowercase().as_str() {
            "layer" => {
                let names: Vec<String> = prelude.split(',').map(|name| name.trim().to_owned()).collect();
                names.iter().all(|name| !name.is_empty() && name.split('.').all(|part|
                    super::syntax::keyword_token(part).is_some_and(|ident| ident.len() == part.len())))
                    .then_some(Self { kind: StatementKind::Layer, href: String::new(), prefix: String::new(), names, author_origin: false })
            }
            "namespace" => {
                let (prefix, uri) = super::namespace::declaration(prelude)?;
                Some(Self { kind: StatementKind::Namespace, href: uri, prefix: prefix.unwrap_or_default(), names: Vec::new(), author_origin: false })
            }
            "import" => {
                let (href, rest) = if prelude.starts_with(['\'', '"']) {
                    let (value, end) = super::syntax::string_token(prelude)?;
                    (value.into_owned(), &prelude[end..])
                } else {
                    let (body, end, quoted) = super::syntax::url_body(prelude)?;
                    let body = body.trim();
                    let href = if quoted { super::syntax::string_token(body)?.0.into_owned() }
                        else { super::apply::unescape_css_string(body) };
                    (href, &prelude[end..])
                };
                let tail: Vec<String> = super::syntax::split_component_values(rest.trim())
                    .into_iter().map(str::to_owned).collect();
                Some(Self { kind: StatementKind::Import, href, prefix: String::new(), names: tail, author_origin: false })
            }
            _ => None,
        }
    }

    /// `CSSRule.type`: 3 for `@import`, 10 for `@namespace`, 0 for a layer
    /// statement (newer rule kinds have no type constant).
    pub fn rule_type(&self) -> u16 {
        match self.kind { StatementKind::Import => IMPORT_RULE, StatementKind::Namespace => NAMESPACE_RULE,
            StatementKind::Layer => 0 }
    }

    /// `CSSLayerStatementRule.nameList`.
    pub fn name_list(&self) -> &[String] {
        if self.kind == StatementKind::Layer { &self.names } else { &[] }
    }

    /// `cssText`, Chrome 155's forms: `@layer a, b;`,
    /// `@namespace svg url("http://www.w3.org/2000/svg");`,
    /// `@import url("a.css") screen;`.
    pub fn css_text(&self) -> String {
        let url = |href: &str| format!("url(\"{}\")", crate::dom::computed_style::serialize_css_string(href));
        match self.kind {
            StatementKind::Layer => format!("@layer {};", self.names.join(", ")),
            StatementKind::Namespace if self.prefix.is_empty() => format!("@namespace {};", url(&self.href)),
            StatementKind::Namespace => format!("@namespace {} {};",
                super::syntax::serialize_identifier(&self.prefix), url(&self.href)),
            StatementKind::Import if self.names.is_empty() => format!("@import {};", url(&self.href)),
            StatementKind::Import => format!("@import {} {};", url(&self.href), self.names.join(" ")),
        }
    }
}

// ── CSSFontFaceRule (css-fonts-4 §4.1) and CSSPropertyRule (css-properties-values-api-1 §2.3) ──

pub const FONT_FACE_RULE: u16 = 5;

impl super::font_face::FontFaceDecl {
    pub fn rule_type(&self) -> u16 { FONT_FACE_RULE }

    /// `cssText`. The descriptors are kept as typed fields, so they serialize
    /// in a fixed order (family, src, then the others); Chrome 155 keeps the
    /// source order.
    pub fn css_text(&self) -> String {
        let mut parts = vec![format!("font-family: {};", serialize_family_name(&self.family))];
        if !self.src.is_empty() { parts.push(format!("src: {};", self.src)); }
        for (name, value) in [
            ("font-style", &self.style), ("font-weight", &self.weight), ("font-stretch", &self.stretch),
            ("unicode-range", &self.unicode_range), ("font-display", &self.display),
            ("ascent-override", &self.ascent_override), ("descent-override", &self.descent_override),
            ("line-gap-override", &self.line_gap_override), ("size-adjust", &self.size_adjust),
            ("font-feature-settings", &self.feature_settings), ("font-variation-settings", &self.variation_settings),
            ("font-language-override", &self.language_override),
        ] {
            if let Some(value) = value { parts.push(format!("{name}: {value};")); }
        }
        format!("@font-face {{ {} }}", parts.join(" "))
    }
}

impl super::PropertyRegistration {
    /// `cssText` (Chrome 155: `@property --x { syntax: "<length>"; inherits: false; initial-value: 0px; }`).
    pub fn css_text(&self) -> String {
        let mut text = format!("@property {} {{ syntax: \"{}\"; inherits: {};",
            self.name, crate::dom::computed_style::serialize_css_string(&self.syntax), self.inherits);
        if let Some(initial) = &self.initial_value { text.push_str(&format!(" initial-value: {initial};")); }
        text.push_str(" }");
        text
    }
}

/// One entry of the CSSOM rule list: a style rule (an index into
/// `Stylesheet::rules`) or an at-rule (an index into its kind's list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssomRuleRef {
    Style(usize),
    Other(CssomRuleKind, usize),
}

/// Where a non-style rule sits: before style rule `anchor` (or at the end
/// when `anchor` is the style rule count). Slots are kept in list order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CssomSlot {
    pub kind: CssomRuleKind,
    pub index: usize,
    pub anchor: usize,
}

// ── Grouping rules: CSSGroupingRule (cssom-1 §6.4.7) ────────────────────────

pub const STYLE_RULE: u16 = 1;
pub const MEDIA_RULE: u16 = 4;
pub const SUPPORTS_RULE: u16 = 12;

/// Which grouping at-rule a `CssomGroup` is: `CSSMediaRule`,
/// `CSSSupportsRule` (css-conditional-3 §7), `CSSLayerBlockRule`
/// (css-cascade-5 §7.1), `CSSContainerRule` (css-conditional-5 §6),
/// `CSSScopeRule` (css-cascade-6 §2.6) or `CSSStartingStyleRule`
/// (css-transitions-2 §4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupingKind {
    Media, Supports, Layer, Container, Scope, StartingStyle,
    /// A style rule holding nested rules (css-nesting-1 §2): a
    /// `CSSStyleRule` with `cssRules`, listed from its source
    /// (`CssomGroup::nested_block`).
    Style,
}

impl GroupingKind {
    pub(crate) fn of_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "media" => Self::Media,
            "supports" => Self::Supports,
            "layer" => Self::Layer,
            "container" => Self::Container,
            "scope" => Self::Scope,
            "starting-style" => Self::StartingStyle,
            _ => return None,
        })
    }

    pub fn keyword(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Supports => "supports",
            Self::Layer => "layer",
            Self::Container => "container",
            Self::Scope => "scope",
            Self::StartingStyle => "starting-style",
            Self::Style => "",
        }
    }

    /// `CSSRule.type`: the legacy constants exist only for media and
    /// supports rules; the newer interfaces are 0 (Chrome 155 agrees).
    pub fn rule_type(self) -> u16 {
        match self {
            Self::Media => MEDIA_RULE,
            Self::Supports => SUPPORTS_RULE,
            Self::Style => STYLE_RULE,
            _ => 0,
        }
    }
}

/// One grouping rule of a sheet's CSSOM tree. The rules it contains stay
/// in the sheet's flat lists (the cascade reads those); the group covers the
/// flat CSSOM leaves `start..end` (`Stylesheet::cssom_rule_refs` indices).
/// Groups are stored in preorder; `parent` is the enclosing group.
#[derive(Clone, Debug)]
pub struct CssomGroup {
    pub kind: GroupingKind,
    /// The prelude as written, whitespace collapsed: `conditionText` of a
    /// conditional rule, the name of a layer block (empty when anonymous),
    /// the scope prelude.
    pub prelude: String,
    /// The resolved group (an anonymous layer's generated name, the
    /// `@supports` verdict), so `insertRule` parses in the same context.
    pub(crate) context: super::parser::GroupRule,
    pub parent: Option<usize>,
    pub start: usize,
    pub end: usize,
    /// A false `@supports` block's text as parsed (cssom-1 lists its rules;
    /// the cascade never sees them, so a page with `@supports not …` hacks
    /// pays nothing). Read paths parse it on demand; an edit inside the
    /// group first splices its rules in, inert under `not all`
    /// (`Stylesheet::materialize_inert_groups`).
    pub(crate) inert_source: Option<Box<str>>,
    /// A `Style` group's block as written (`prelude` is its selector):
    /// `cssText` and `cssRules` serialize from it, as Chrome does
    /// (`parser::nested_style_rule_text`).
    pub(crate) nested_block: Option<Box<str>>,
}

impl CssomGroup {
    /// `conditionText` (media, supports, container), else `None`.
    pub fn condition_text(&self) -> Option<&str> {
        matches!(self.kind, GroupingKind::Media | GroupingKind::Supports | GroupingKind::Container)
            .then_some(self.prelude.as_str())
    }

    /// `CSSContainerRule.containerName` and `.containerQuery`
    /// (css-conditional-5 §6.1): the parts of a single condition, both
    /// empty for a list of several; `None` for another kind of group.
    pub fn container_name_and_query(&self) -> Option<(String, String)> {
        (self.kind == GroupingKind::Container)
            .then(|| super::container_text::container_name_and_query(&self.prelude))
    }

    /// `CSSContainerRule.conditions` (css-conditional-5 §6.1): each
    /// `(name, query)` of the prelude; `None` for another kind of group.
    pub fn container_conditions(&self) -> Option<Vec<(String, String)>> {
        (self.kind == GroupingKind::Container)
            .then(|| super::container_text::container_conditions(&self.prelude))
    }

    /// The `cssText` opening: `@media screen {`, `@layer {`.
    pub(crate) fn css_text_head(&self) -> String {
        if self.prelude.is_empty() { format!("@{} {{", self.kind.keyword()) }
        else { format!("@{} {} {{", self.kind.keyword(), self.prelude) }
    }
}

/// One entry of a CSSOM rule list in the tree view (a sheet's or a
/// grouping rule's `cssRules`): a rule (flat leaf `flat`) or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssomEntry {
    Rule { flat: usize, rule: CssomRuleRef },
    Group(usize),
}

// ── CSSFontFeatureValuesRule (css-fonts-4 §6.9.4) ───────────────────────────

pub const KEYFRAMES_RULE: u16 = 7;
pub const FONT_FEATURE_VALUES_RULE: u16 = 14;

use super::font_feature_values::{FeatureValueType, FontFeatureValuesRule};

/// Chrome 155's block order in `cssText`; it has no `@historical-forms`,
/// which comes last here.
const FEATURE_BLOCK_ORDER: [FeatureValueType; 7] = [FeatureValueType::Annotation, FeatureValueType::Ornaments,
    FeatureValueType::Stylistic, FeatureValueType::Swash, FeatureValueType::CharacterVariant,
    FeatureValueType::Styleset, FeatureValueType::HistoricalForms];

/// A family name that is one identifier needing no escapes stays bare;
/// anything else is a string (Chrome 155: `"A B", E`).
fn serialize_family_name(name: &str) -> String {
    if !name.is_empty() && super::syntax::serialize_identifier(name) == name { name.to_owned() }
    else { format!("\"{}\"", crate::dom::computed_style::serialize_css_string(name)) }
}

impl FontFeatureValuesRule {
    pub fn rule_type(&self) -> u16 { FONT_FEATURE_VALUES_RULE }

    /// `fontFamily`: the family list, a multi-word name quoted as Chrome 155
    /// does (`"A B", "C D", E`).
    pub fn font_family(&self) -> String {
        self.families.iter().map(|name| serialize_family_name(name)).collect::<Vec<_>>().join(", ")
    }

    /// Setting `fontFamily` parses a `<family-name>#`; a generic family or an
    /// invalid list leaves the rule unchanged (Chrome 155 stores any string).
    pub fn set_font_family(&mut self, text: &str) -> bool {
        let Some(families) = super::font::parse_font_families(text) else { return false; };
        if families.is_empty() || families.iter().any(|family| family.is_generic() || family.script_generic.is_some()) {
            return false;
        }
        self.families = families.into_iter().map(|family| family.name).collect();
        true
    }

    /// The `CSSFontFeatureValuesMap` of one block as `(name, values)` pairs:
    /// one entry per name at its first position, holding its last value.
    pub fn feature_map(&self, kind: FeatureValueType) -> Vec<(String, Vec<u32>)> {
        let mut entries: Vec<(String, Vec<u32>)> = Vec::new();
        for (value_kind, name, values) in &self.values {
            if *value_kind != kind { continue; }
            match entries.iter_mut().find(|(existing, _)| existing == name) {
                Some(entry) => entry.1.clone_from(values),
                None => entries.push((name.clone(), values.clone())),
            }
        }
        entries
    }

    /// `map.get(name)`.
    pub fn feature_get(&self, kind: FeatureValueType, name: &str) -> Option<Vec<u32>> {
        self.values.iter().rev().find(|(value_kind, value_name, _)| *value_kind == kind && value_name == name)
            .map(|(_, _, values)| values.clone())
    }

    /// `map.size`.
    pub fn feature_size(&self, kind: FeatureValueType) -> usize { self.feature_map(kind).len() }

    /// `map.set(name, values)`: replaces the entry in place or appends it.
    /// A value count the block's grammar rejects (a `@swash` pair, three
    /// `@character-variant` values, an empty list) is refused, as the
    /// parser refuses it; Chrome 155 stores any list.
    pub fn feature_set(&mut self, kind: FeatureValueType, name: &str, values: &[u32]) -> bool {
        if !kind.accepts(values) { return false; }
        let mut first = true;
        self.values.retain_mut(|(value_kind, value_name, existing)| {
            if *value_kind != kind || value_name != name { return true; }
            if first { first = false; *existing = values.to_vec(); true } else { false }
        });
        if first { self.values.push((kind, name.to_owned(), values.to_vec())); }
        true
    }

    /// `map.delete(name)`.
    pub fn feature_delete(&mut self, kind: FeatureValueType, name: &str) -> bool {
        let before = self.values.len();
        self.values.retain(|(value_kind, value_name, _)| *value_kind != kind || value_name != name);
        before != self.values.len()
    }

    /// `map.clear()`.
    pub fn feature_clear(&mut self, kind: FeatureValueType) {
        self.values.retain(|(value_kind, _, _)| *value_kind != kind);
    }

    /// `@font-feature-values Foo { @annotation { circled: 1; } @styleset { a: 1 2; } }`:
    /// non-empty blocks in Chrome 155's order, entries in source order.
    pub fn css_text(&self) -> String {
        let mut out = format!("@font-feature-values {} {{", self.font_family());
        for kind in FEATURE_BLOCK_ORDER {
            let entries = self.feature_map(kind);
            if entries.is_empty() { continue; }
            out.push_str(&format!(" @{} {{", kind.css_name()));
            for (name, values) in entries {
                let values: Vec<String> = values.iter().map(u32::to_string).collect();
                out.push_str(&format!(" {}: {};", super::syntax::serialize_identifier(&name), values.join(" ")));
            }
            out.push_str(" }");
        }
        out.push_str(" }");
        out
    }
}

// ── CSSKeyframesRule (css-animations-1 §6.2) ────────────────────────────────

impl super::keyframes::KeyframeRule {
    pub fn rule_type(&self) -> u16 { KEYFRAMES_RULE }
    /// `name`.
    pub fn rule_name(&self) -> &str { &self.name }
    /// `cssText` in Chrome 155's layout, one keyframe block per line, as
    /// written (a key list stays one block; Chrome 155:
    /// `@keyframes k { \n  0% { opacity: 0; }\n  50%, 75% { color: red; }\n}`).
    pub fn css_text(&self) -> String {
        let mut out = format!("@keyframes {} {{ \n", super::syntax::serialize_identifier(&self.name));
        for block in self.blocks.iter() {
            out.push_str(&format!("  {}\n", block.css_text()));
        }
        out.push('}');
        out
    }

    /// `cssRules`: each keyframe block's `cssText`, in source order.
    pub fn css_rules(&self) -> Vec<String> {
        self.blocks.iter().map(super::keyframes::KeyframeBlock::css_text).collect()
    }

    /// `cssRules[index].keyText`.
    pub fn key_text(&self, index: usize) -> Option<String> {
        self.blocks.get(index).map(|block| block.key_text.clone())
    }

    fn refresh_stops(&mut self) {
        self.stops = std::sync::Arc::new(super::keyframes::keyframe_stops_from_blocks(&self.blocks));
    }

    /// `appendRule(text)` (css-animations-1 §6.2): parses one keyframe rule
    /// (`50% { opacity: 0 }`, or a key list) and appends it to the list;
    /// the animation's stops are derived again. `false` for an invalid rule.
    pub fn append_rule(&mut self, text: &str) -> bool {
        let text = super::parser::strip_css_comments(text);
        let mut parsed = super::keyframes::parse_keyframe_blocks(&text);
        if parsed.len() != 1 { return false; }
        std::sync::Arc::make_mut(&mut self.blocks).push(parsed.remove(0));
        self.refresh_stops();
        true
    }

    /// `deleteRule(select)`: removes the last keyframe block whose `keyText`
    /// is `select` normalized (`from`/`to`/percentages, a list matching a
    /// list). `false` when none matches.
    pub fn delete_rule(&mut self, select: &str) -> bool {
        let Some(index) = self.find_index(select) else { return false; };
        std::sync::Arc::make_mut(&mut self.blocks).remove(index);
        self.refresh_stops();
        true
    }

    /// `findRule(select)`: the `cssText` of the last keyframe block whose
    /// `keyText` is `select` normalized, or `None`.
    pub fn find_rule(&self, select: &str) -> Option<String> {
        self.find_index(select).map(|index| self.blocks[index].css_text())
    }

    fn find_index(&self, select: &str) -> Option<usize> {
        let key = super::keyframes::keyframe_key_list(select.trim())?;
        self.blocks.iter().rposition(|block| block.key_text == key)
    }
}

impl crate::types::Document {
    /// The document's `CSSFontFeatureValuesRule`s, in source order.
    pub fn font_feature_values_rules(&self) -> &[FontFeatureValuesRule] { &self.stylesheet.font_feature_values }

    /// The document's `CSSFontPaletteValuesRule`s (css-fonts-4 §9.2.1), in
    /// source order: `name`, `font_family_text()`, `base_palette_text()` and
    /// `override_colors_text()` are its read-only attributes.
    pub fn font_palette_values_rules(&self) -> &[super::font_palette::FontPaletteValuesRule] {
        &self.stylesheet.font_palette_values
    }

    /// Mutate one `CSSFontFeatureValuesRule` (its family or maps), then
    /// restyle, so text using the names reshapes. `None` when out of range.
    pub fn with_font_feature_values_rule<R>(&mut self, index: usize,
        edit: impl FnOnce(&mut FontFeatureValuesRule) -> R) -> Option<R> {
        self.sync_author_aggregate_for_edit();
        let rule = self.stylesheet.font_feature_values.get_mut(index)?;
        let result = edit(rule);
        self.persist_aggregate_kind_rule(CssomRuleKind::FontFeatureValues, index);
        self.style_dirty = true;
        Some(result)
    }
}
