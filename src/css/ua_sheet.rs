//! The user-agent stylesheet.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

// ─── User-Agent Stylesheet ───────────────────────────────────────────────────

static PARSED_UA: LazyLock<Stylesheet> = LazyLock::new(|| {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(UA_CSS);
    sheet.rebuild_index();
    sheet
});

static PARSED_QUIRKS_UA: LazyLock<Stylesheet> = LazyLock::new(|| {
    let mut sheet = PARSED_UA.clone();
    sheet.parse_and_add("input:not([type=image i]), textarea { box-sizing: border-box; }");
    sheet.rebuild_index();
    sheet
});

pub(crate) fn initialize_ua_stylesheet() {
    super::cascade::predefined_counter_styles();
    LazyLock::force(&PARSED_UA);
    LazyLock::force(&PARSED_QUIRKS_UA);
}

pub fn ua_stylesheet() -> Stylesheet {
    PARSED_UA.clone()
}

pub(crate) fn ua_stylesheet_for_mode(mode: crate::html::doctype::QuirksMode) -> Stylesheet {
    match mode {
        crate::html::doctype::QuirksMode::Quirks => PARSED_QUIRKS_UA.clone(),
        _ => PARSED_UA.clone(),
    }
}

pub(crate) fn ua_rule_count(mode: crate::html::doctype::QuirksMode) -> usize {
    match mode {
        crate::html::doctype::QuirksMode::Quirks => PARSED_QUIRKS_UA.rules.len(),
        _ => PARSED_UA.rules.len(),
    }
}

#[cfg(test)]
#[path = "../tests/test_ua_inline_replaced.rs"]
mod inline_replaced_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn ua_sheet_template_is_reused_without_sharing_document_mutations() {
        let mut first = super::ua_stylesheet();
        let original_rules = first.rules.len();
        first.add_rule(first.rules[0].clone());
        let second = super::ua_stylesheet();
        assert_eq!(second.rules.len(), original_rules);
    }

    #[test]
    fn ua_templates_publish_ready_indexes_and_compiled_declarations() {
        for mode in [crate::html::doctype::QuirksMode::NoQuirks,
            crate::html::doctype::QuirksMode::Quirks]
        {
            let mut sheet = super::ua_stylesheet_for_mode(mode);
            let mut before = Vec::new();
            sheet.candidate_rules("input", None, std::iter::empty::<&str>(), &mut before);
            assert!(!before.is_empty());
            assert!(sheet.rules.iter().any(|rule| !rule.compiled_decls.is_empty()));
            sheet.rebuild_index();
            let mut after = Vec::new();
            sheet.candidate_rules("input", None, std::iter::empty::<&str>(), &mut after);
            assert_eq!(before, after);
            sheet.parse_and_add("#author { color: red }");
            sheet.rebuild_index();
            sheet.candidate_rules("input", Some("author"), std::iter::empty::<&str>(), &mut after);
            assert!(after.contains(&(sheet.rules.len() - 1)));
        }
    }
}

const UA_CSS: &str = r##"
/* HTML §15.3.1 — hidden elements. */
head, link, meta, script, style, title { display: none; }
area, base, basefont, datalist, noembed, noframes, param, rp, source, track, template { display: none; }
/* `<slot>` is a projection point, not a box: its assigned nodes lay out as if
   they were children of the slot's parent. Without this it defaulted to
   `inline` and wrapped every projected block in an inline box. */
slot { display: contents; }
/* `hidden` hides everything EXCEPT `hidden=until-found`, which stays in the
   layout so find-in-page can reveal it, and `<embed>`, which the spec keeps
   loaded at zero size because plugins historically had side effects. */
[hidden]:not([hidden=until-found i]):not(embed) { display: none; }
[hidden=until-found i]:not(embed) { content-visibility: hidden; }
embed[hidden] { display: inline; height: 0; width: 0; }
html { display: block; }
body { display: block; margin: 8px; }
input::selection, textarea::selection { background-color: Highlight; color: HighlightText; text-shadow: none; }
/* Placeholder appearance is UA-defined; author declarations still cascade normally. */
input::placeholder, textarea::placeholder { color: GrayText; }
article, aside, nav, section { display: block; }
h1 { display: block; font-size: 2em; font-weight: bold; margin-top: 0.67em; margin-bottom: 0.67em; break-after: avoid; break-inside: avoid; }
article h1, aside h1, nav h1, section h1 { font-size: 1.5em; margin-top: 0.83em; margin-bottom: 0.83em; }
article article h1, article aside h1, article nav h1, article section h1, aside article h1, aside aside h1, aside nav h1, aside section h1, nav article h1, nav aside h1, nav nav h1, nav section h1, section article h1, section aside h1, section nav h1, section section h1 { font-size: 1.17em; margin-top: 1em; margin-bottom: 1em; }
h2 { display: block; font-size: 1.5em; font-weight: bold; margin-top: 0.83em; margin-bottom: 0.83em; break-after: avoid; break-inside: avoid; }
h3 { display: block; font-size: 1.17em; font-weight: bold; margin-top: 1em; margin-bottom: 1em; break-after: avoid; break-inside: avoid; }
h4 { display: block; font-size: 1em; font-weight: bold; margin-top: 1.33em; margin-bottom: 1.33em; break-after: avoid; break-inside: avoid; }
h5 { display: block; font-size: 0.83em; font-weight: bold; margin-top: 1.67em; margin-bottom: 1.67em; break-after: avoid; break-inside: avoid; }
h6 { display: block; font-size: 0.67em; font-weight: bold; margin-top: 2.33em; margin-bottom: 2.33em; break-after: avoid; break-inside: avoid; }
hgroup { display: block; }
div, header, footer, main, search { display: block; }
form { display: block; }
p  { display: block; margin-top: 1em; margin-bottom: 1em; }
address { display: block; font-style: italic; }
blockquote { display: block; margin-top: 1em; margin-bottom: 1em; margin-left: 40px; margin-right: 40px; }
center { display: block; text-align: center; }
figure { display: block; margin-top: 1em; margin-bottom: 1em; margin-left: 40px; margin-right: 40px; }
figcaption { display: block; }
details { display: block; }
summary { display: block; }
details > summary:first-of-type { display: list-item; list-style-type: disclosure-closed; }
details[open] > summary:first-of-type { list-style-type: disclosure-open; }
/* HTML §15.3.3 — `<dialog>`.
   A dialog is a block that is HIDDEN until it is open, and it is the UA sheet
   that says so. `show()`/`close()` used to write `display` as an INLINE style
   to compensate for this rule being absent; that made a closed dialog render
   in flow whenever it had never been opened, and made an opened one immune to
   the author's own `display`. The rule below is the whole mechanism, so those
   two writes are gone from `show_dialog`/`close_dialog`. */
dialog:not([open]) { display: none; }
dialog {
  display: block;
  position: absolute;
  left: 0; right: 0;
  width: fit-content;
  height: fit-content;
  margin: auto;
  border-width: 1px; border-style: solid; border-color: black;
  padding: 1em;
  background-color: white;
  color: black;
}
/* A MODAL is laid out against the viewport. This used to be an INLINE style
   written by `show_dialog`, which made an author's own `position` on a modal
   unbeatable — the exact bug the comment above describes fixing for the
   non-modal case. It is a rule now because `:modal` finally has an answer. */
dialog:modal { position: fixed; }
/* Popovers (HTML §6.12). Same shape as `dialog`: the UA sheet owns `display`
   and the positioning, so `showPopover`/`hidePopover` only move the element in
   and out of the top layer. Values measured off Chrome's own computed style. */
[popover] {
  position: fixed;
  inset: 0;
  width: fit-content;
  height: fit-content;
  margin: auto;
  border-width: 1px; border-style: solid; border-color: black;
  padding: 0.25em;
  overflow: auto;
  background-color: white;
  color: black;
}
[popover]:not(:popover-open) { display: none; }
pre, listing, plaintext, xmp { display: block; font-family: monospace; white-space: pre; margin-top: 1em; margin-bottom: 1em; }
hr  { display: block; margin-top: 0.5em; margin-bottom: 0.5em; margin-left: auto; margin-right: auto; height: 0; border-top-width: 1px; border-top-style: solid; border-top-color: silver; overflow: hidden; }
dl, ol, ul, menu, dir { display: block; margin-top: 1em; margin-bottom: 1em; }
ol, ul, menu { padding-inline-start: 40px; }
ol, ul, menu { counter-reset: list-item; }
menu { list-style-type: disc; }
dir  { list-style-type: disc; padding-inline-start: 40px; }
dd, dt { display: block; }
dd { margin-inline-start: 40px; }
li { display: list-item; }
::marker {
    unicode-bidi: isolate;
    font-variant-numeric: tabular-nums;
    white-space: pre;
    text-transform: none;
}
ol { list-style-type: decimal; }
ul { list-style-type: disc; }
ul ul, ul ol, ul menu, ol ul, ol ol, ol menu, menu ul, menu ol, menu menu,
dir ul, dir ol, dir menu, dir dir { margin-top: 0; margin-bottom: 0; }
ul ul, ol ul, menu ul { list-style-type: circle; }
ul ul ul, ul ol ul, ol ul ul, ol ol ul, menu ul ul { list-style-type: square; }
cite, dfn, em, i, var { font-style: italic; }
b, strong { font-weight: bold; }
code, kbd, samp, tt { font-family: monospace; }
small { font-size: 0.83em; }
big  { font-size: 1.17em; }
sub  { vertical-align: sub; font-size: 0.83em; line-height: normal; }
sup  { vertical-align: super; font-size: 0.83em; line-height: normal; }
mark { background-color: yellow; color: black; }
a:any-link { color: #0000ee; text-decoration: underline; cursor: pointer; }
:visited { color: #551a8b; }
u, ins { text-decoration: underline; }
s, strike, del { text-decoration: line-through; }
abbr[title], acronym[title] { text-decoration: underline dotted; }
q::before { content: open-quote; }
q::after  { content: close-quote; }
nobr { white-space: nowrap; }
wbr  { display: inline; }
br { display: inline; }
img, svg { display: inline; break-inside: avoid; }
svg:not(:root) { overflow: hidden; }
canvas, video, audio { display: inline-block; }
audio:not([controls]) { display: none; }
img, video, canvas { overflow: clip; overflow-clip-margin: content-box; }
iframe { display: inline-block; border: 2px inset; }
frameset, frame { display: block; }
output { display: inline; }
table { display: table; border-collapse: separate; border-spacing: 2px; box-sizing: border-box; }
caption { display: table-caption; text-align: center; }
colgroup { display: table-column-group; }
col { display: table-column; }
thead { display: table-header-group; }
tbody { display: table-row-group; }
tfoot { display: table-footer-group; }
tr    { display: table-row; }
td, th { display: table-cell; padding: 1px; vertical-align: middle; }
/* ⛔ ON THE CELL, not only on the row. Browsers write `vertical-align:
   middle` on `tr` and `vertical-align: inherit` on the cell, but
   `vertical-align` is NOT an inherited property, so a rule on the row
   alone never reaches `td`/`th` and every cell in a row taller than its
   own content sat flush to the top. */
th { font-weight: bold; text-align: center; }
thead, tbody, tfoot, tr { vertical-align: middle; }
/* A `<form>` that the tree builder left sitting between table rows is not
   rendered at all (HTML §15.3.9). The form is still in the DOM and still owns
   its controls — it just has no box, which is why this is `display` and not a
   parser rule. */
:is(table, thead, tbody, tfoot, tr) > form { display: none !important; }
/* `hidden` on a table part has to beat that part's own `display`. `[hidden]`
   is one class-level higher than a bare tag, so the general rule already wins;
   these exist because `!important` on the table `display` values in some
   sheets does not lose to it. Kept explicit so the intent survives. */
tbody[hidden], thead[hidden], tfoot[hidden], tr[hidden], col[hidden], colgroup[hidden] { display: none; }
input, select, textarea, button { font-weight: initial; appearance: auto; }
input, select, textarea { text-align: initial; }
button, input[type=submit i], input[type=button i], input[type=reset i] { text-align: center; }
button, input[type=submit], input[type=button], input[type=reset] {
  vertical-align: baseline;
  padding: 1px 6px; cursor: default; background-color: ButtonFace; color: ButtonText; border: 1px solid ButtonBorder;
  border-radius: 3px; box-sizing: border-box;
}
button { display: inline-block; white-space: normal; align-content: center; }
input[type=submit], input[type=button], input[type=reset] { display: inline-flex; align-items: center; justify-content: center; }
input[type=submit], input[type=button], input[type=reset] { white-space: nowrap; }
button:hover, input[type=submit]:hover, input[type=button]:hover, input[type=reset]:hover {
  background-color: color-mix(in srgb, ButtonFace 96%, ButtonText); border-color: ButtonBorder;
}
button:active:not(:disabled), input[type=submit]:active:not(:disabled), input[type=button]:active:not(:disabled), input[type=reset]:active:not(:disabled) {
  background-color: color-mix(in srgb, ButtonFace 90%, ButtonText); border-color: ButtonBorder; border-style: inset;
}
input:focus, select:focus, textarea:focus {
  border-color: #4285f4;
}
input:disabled, select:disabled, textarea:disabled, button:disabled {
  opacity: 0.6; cursor: default;
}
input[type=hidden i] { display: none !important; }
/* An image button IS an image (HTML §4.10.5.1.19), so it takes the box an
   `<img>` takes — not the 200px text-field default the bare `input` rule
   gives it, which squashed every image into a field-shaped strip. `width`
   and `height` on the element still win, as they do on an `<img>`. */
input[type=image] { display: inline-block; width: auto; height: auto; border: none; padding: 0; background-color: transparent; }
input[type=radio], input[type=checkbox] { display: inline-block; width: 16px; height: 16px; min-height: 0; vertical-align: middle; margin: 0 6px 0 2px; border: none; padding: 0; background: transparent; flex-shrink: 0; }
label { display: inline; }
input { display: inline-block; padding: 0 6px; border: 1px solid #ababab; border-radius: 3px; vertical-align: middle; background-color: Field; color: FieldText; }
input[type=radio i], input[type=checkbox i], input[type=reset i], input[type=button i], input[type=submit i], input[type=color i], input[type=search i] { box-sizing: border-box; }
/* Button inputs get their label normalized into an internal text node, so auto
   height can follow the line-height + padding just like `<button>`. Do not pin
   height here: author styles such as Bootstrap's `.btn` must be able to size
   the control from their own line-height and padding. */
input[type=submit], input[type=button], input[type=reset] { width: auto; border: 1px solid ButtonBorder; padding: 3px 8px; background-color: ButtonFace; color: ButtonText; }
select { display: inline-block; overflow: auto; padding: 0 6px; border: 1px solid #ababab; border-radius: 3px; box-sizing: border-box; vertical-align: middle; background-color: Field; color: FieldText; }
/* Closed selects keep automatic dimensions: layout measures their option
   labels and lets flex/grid stretch the block axis. Multi-row list boxes
   receive their row-dependent height from the size/multiple hint. */
option, optgroup { display: none; }
textarea { display: inline-block; overflow: auto; white-space: pre-wrap; overflow-wrap: break-word; padding: 2px; border: 1px solid #767676; background-color: Field; color: FieldText; }
textarea[wrap="off" i] { white-space: pre; }
input[type=range] { width: 160px; height: 1.2em; border: none; padding: 0; }
input[type=color] { width: 44px; height: 23px; padding: 1px 2px; border: 1px solid #767676; box-sizing: border-box; }
input[type=file] { width: 240px; height: 1.6em; border: none; padding: 0; }
input[type=date], input[type=time], input[type=datetime-local], input[type=month], input[type=week] {
  width: 160px; height: 1.4em; padding: 1px 2px; border: 1px solid #767676; box-sizing: border-box;
}
progress { appearance: auto; display: inline-block; inline-size: 10em; block-size: 1em; vertical-align: -0.2em; }
meter { appearance: auto; display: inline-block; inline-size: 5em; block-size: 1em; vertical-align: -0.2em; }
output { display: inline; }
fieldset { display: block; margin-left: 2px; margin-right: 2px; padding-top: 0.35em; padding-bottom: 0.625em; padding-left: 0.75em; padding-right: 0.75em; border: 2px groove #ccc; }
legend { padding-left: 2px; padding-right: 2px; }
bdo { unicode-bidi: bidi-override; }
bdi { unicode-bidi: isolate; }
ruby { display: ruby; }
rt   { display: ruby-text; font-size: 0.5em; }
:focus-visible {
  outline-width: 2px;
  outline-style: solid;
  outline-color: #005fcc;
  outline-offset: 2px;
}
"##;

/// Apply a shadow stylesheet's `:host`, `:host(sel)` and `:host-context(sel)`
/// rules to the host element.
///
/// Specificity order is preserved; these land on top of the document's own
/// cascade for the host, which is where the spec puts them — a shadow tree's
/// `:host` rule is weaker than an author rule targeting the host from outside
/// only by origin, and both are author origin here, so later wins.
pub(crate) fn apply_host_rules(
    host: &mut WebCore,
    shadow_sheet: &Stylesheet,
    vars: &HashMap<String, String>,
    ancestors: &[AncestorInfo],
) {
    let mut matched: Vec<(u32, usize)> = Vec::new();
    for (ri, rule) in shadow_sheet.rules.iter().enumerate() {
        if rule.pseudo_element != PseudoElement::None {
            continue;
        }
        for sel in &rule.selectors {
            let Some(inner) = host_selector_argument(sel) else {
                continue;
            };
            // `:host` alone matches unconditionally; `:host(sel)` and
            // `:host-context(sel)` match when the host itself matches `sel`.
            let hit = match inner {
                HostArg::Bare => true,
                HostArg::Host(arg) => matches_bare(arg, &host.tag, &host.attributes, Some(host)),
                // `:host-context(sel)` matches when the host OR ANY ANCESTOR
                // matches `sel` — that is the whole point of it, and matching
                // only the host made `:host-context(.dark)` inside
                // `<body class=dark>` do nothing.
                HostArg::Context(arg) => {
                    matches_bare(arg, &host.tag, &host.attributes, Some(host))
                        || ancestors
                            .iter()
                            .any(|a| matches_bare(arg, &a.tag, &a.attributes, None))
                }
            };
            if hit {
                matched.push((rule.specificity, ri));
                break;
            }
        }
    }
    if matched.is_empty() {
        return;
    }
    matched.sort_by_key(|(sp, _)| *sp);
    for (_, ri) in &matched {
        for (prop, val) in &shadow_sheet.rules[*ri].declarations {
            let resolved = resolve_var_references(val, vars);
            apply_property(std::sync::Arc::make_mut(&mut host.style), prop, &resolved);
        }
    }
    for (_, ri) in &matched {
        for (prop, val) in &shadow_sheet.rules[*ri].important_declarations {
            let resolved = resolve_var_references(val, vars);
            apply_property(std::sync::Arc::make_mut(&mut host.style), prop, &resolved);
        }
    }
}

/// If `sel` is a `:host` form, return its argument: `None` for bare `:host`,
/// `Some(arg)` for `:host(arg)` / `:host-context(arg)`. `None` overall when the
/// selector is not a host selector at all.
fn host_selector_argument(sel: &CssSelector) -> Option<HostArg<'_>> {
    if sel
        .parts
        .iter()
        .any(|part| matches!(part, SelectorPart::Combinator(_)))
    {
        return None;
    }
    for part in &sel.parts {
        if let SelectorPart::PseudoClass(name) = part {
            if name == "host" {
                return Some(HostArg::Bare);
            }
            if let Some(rest) = name.strip_prefix("host(") {
                return Some(HostArg::Host(rest.trim_end_matches(')')));
            }
            if let Some(rest) = name.strip_prefix("host-context(") {
                return Some(HostArg::Context(rest.trim_end_matches(')')));
            }
        }
    }
    None
}

/// Which `:host` form a selector uses, and its argument.
enum HostArg<'a> {
    /// `:host`
    Bare,
    /// `:host(sel)` — the host itself must match `sel`.
    Host(&'a str),
    /// `:host-context(sel)` — the host OR AN ANCESTOR must match `sel`.
    Context(&'a str),
}

/// Match a bare compound selector against one element's tag and attributes.
fn matches_bare(
    sel: &str,
    tag: &str,
    attrs: &crate::dom::attrs::AttrMap,
    node: Option<&WebCore>,
) -> bool {
    let parsed = parse_selector(sel);
    if parsed.parts.is_empty() {
        return false;
    }
    let empty = std::collections::HashSet::new();
    let ctx = MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: node,
        ancestor_nodes: &[],
        hover_chain: &empty,
        focus_within_chain: &empty,
        active_chain: &empty,
        element_id: node.map(|n| n.node_id).unwrap_or(0),
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url: "",
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    parsed
        .parts
        .iter()
        .all(|p| matches_part_with_context(p, tag, attrs, 0, 1, &[], &ctx))
}
