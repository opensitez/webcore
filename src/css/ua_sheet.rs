//! The user-agent stylesheet.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use crate::css::properties::PropertyId;

// ─── User-Agent Stylesheet ───────────────────────────────────────────────────

static PARSED_UA: LazyLock<Stylesheet> = LazyLock::new(|| {
    let mut sheet = PARSED_SVG_UA.clone();
    sheet.parse_and_add(UA_CSS);
    sheet.rebuild_index();
    sheet
});

static PARSED_SVG_UA: LazyLock<Stylesheet> = LazyLock::new(|| {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(SVG_UA_CSS);
    sheet.rebuild_index();
    sheet
});

pub(crate) fn svg_ua_rules() -> &'static [CssRule] {
    &PARSED_SVG_UA.rules
}

static PARSED_QUIRKS_UA: LazyLock<Stylesheet> = LazyLock::new(|| {
    let mut sheet = PARSED_UA.clone();
    sheet.parse_and_add("input:not([type=image i]), textarea { box-sizing: border-box; }");
    // HTML §15.3.7 (quirks mode): tables do not inherit these from the
    // page (Chrome's quirks.css agrees, color aside). Hacker News relies on
    // it: a `<center>`ed table whose title cells are start-aligned.
    sheet.parse_and_add("table { font-weight: initial; font-style: initial; font-variant: initial; \
        font-size: initial; line-height: initial; white-space: initial; text-align: initial; }");
    sheet.rebuild_index();
    // Author rules admitted to a quirks document's sheet take the unitless
    // length quirk; the UA rules above are written with units.
    sheet.quirks_unitless_lengths = true;
    sheet
});

pub(crate) fn initialize_ua_stylesheet() {
    super::cascade::predefined_counter_styles();
    LazyLock::force(&PARSED_UA);
    LazyLock::force(&PARSED_QUIRKS_UA);
}

pub fn ua_stylesheet() -> Stylesheet {
    fresh_document_sheet(&PARSED_UA)
}

pub(crate) fn ua_stylesheet_for_mode(mode: crate::html::doctype::QuirksMode) -> Stylesheet {
    match mode {
        crate::html::doctype::QuirksMode::Quirks => fresh_document_sheet(&PARSED_QUIRKS_UA),
        _ => fresh_document_sheet(&PARSED_UA),
    }
}

/// A document's copy of a parsed UA sheet. The root line-height cell
/// (`rlh`) is per document: clones of the shared static would otherwise
/// publish one document's root line height to every other one, on any
/// thread, mid-cascade.
fn fresh_document_sheet(parsed: &Stylesheet) -> Stylesheet {
    let mut sheet = parsed.clone();
    sheet.root_line_height = Default::default();
    sheet.normal_line_heights = Default::default();
    sheet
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
        let alias = first.clone();
        first.root_line_height.set(Some(crate::types::LineHeightBasis { per_em: 0.0, px: 18.0 }));
        let second = super::ua_stylesheet();
        assert_eq!(second.rules.len(), original_rules);
        assert!(second.root_line_height.get().is_none());
        second.root_line_height.set(Some(crate::types::LineHeightBasis { per_em: 0.0, px: 36.0 }));
        assert_eq!(alias.root_line_height.get().unwrap().px, 18.0);
        assert_eq!(first.root_line_height.get().unwrap().px, 18.0);
        assert_eq!(second.root_line_height.get().unwrap().px, 36.0);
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

// SVG 2 styling.html#UAStyleSheet. Namespace bindings belong to this sheet,
// independently of the HTML rules parsed into the combined UA sheet below.
const SVG_UA_CSS: &str = r#"
@namespace svg url(http://www.w3.org/2000/svg);
@namespace xml url(http://www.w3.org/XML/1998/namespace);
svg|*[xml|space=preserve] { white-space-collapse: preserve-spaces; }
/* css-color-adjust-1 §3.2. */
svg|svg { forced-color-adjust: preserve-parent-color; }
svg|foreignObject { forced-color-adjust: auto; }
/* A foreignObject clips its content to its viewport unless the author asks
   for `overflow: visible` (WPT css-masking `mask-clip-6`; Chrome's UA sheet
   lists foreignObject with the other viewport elements; SVG 2 §12.4). */
svg|foreignObject { overflow: hidden; }
"#;

const UA_CSS: &str = r##"
/* HTML §15.3.1 — hidden elements. */
head, link, meta, script, style, title { display: none; }
area, base, basefont, datalist, noembed, noframes, param, rp, source, track, template { display: none; }
/* `<slot>` is a projection point, not a box: its assigned nodes lay out as if
   they were children of the slot's parent. Without this it defaulted to
   `inline` and wrapped every projected block in an inline box. */
slot { display: contents; }
/* css-view-transitions-1 §6: the document element transitions as `root`. */
:root { view-transition-name: root; }
/* Scoped roots get the same default capture and contain their groups. */
:active-view-transition { view-transition-scope: all; }
:active-view-transition:not(:root) { view-transition-name: root; view-transition-group: contain; }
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
h1 { display: block; font-size: 2em; font-weight: bold; margin-block: 0.67em; break-after: avoid; break-inside: avoid; }
article h1, aside h1, nav h1, section h1 { font-size: 1.5em; margin-block: 0.83em; }
article article h1, article aside h1, article nav h1, article section h1, aside article h1, aside aside h1, aside nav h1, aside section h1, nav article h1, nav aside h1, nav nav h1, nav section h1, section article h1, section aside h1, section nav h1, section section h1 { font-size: 1.17em; margin-block: 1em; }
h2 { display: block; font-size: 1.5em; font-weight: bold; margin-block: 0.83em; break-after: avoid; break-inside: avoid; }
h3 { display: block; font-size: 1.17em; font-weight: bold; margin-block: 1em; break-after: avoid; break-inside: avoid; }
h4 { display: block; font-size: 1em; font-weight: bold; margin-block: 1.33em; break-after: avoid; break-inside: avoid; }
h5 { display: block; font-size: 0.83em; font-weight: bold; margin-block: 1.67em; break-after: avoid; break-inside: avoid; }
h6 { display: block; font-size: 0.67em; font-weight: bold; margin-block: 2.33em; break-after: avoid; break-inside: avoid; }
hgroup { display: block; }
div, header, footer, main, search { display: block; }
form { display: block; }
p  { display: block; margin-block: 1em; }
address { display: block; font-style: italic; }
blockquote { display: block; margin-block: 1em; margin-inline: 40px; }
center { display: block; text-align: -webkit-center; }
figure { display: block; margin-block: 1em; margin-inline: 40px; }
figcaption { display: block; }
details { display: block; }
summary { display: block; }
details > summary:first-of-type { display: list-item; counter-increment: list-item 0; list-style: disclosure-closed inside; }
details[open] > summary:first-of-type { list-style-type: disclosure-open; }
/* HTML §15.3.8: the second slot of the details shadow tree carries
   `display: block`, plus `content-visibility: hidden` while closed, in a
   style attribute inside the UA shadow tree. Author `::details-content` rules
   come from the outer tree, so they win over it as over the UA origin
   (WPT details-pseudo-elements-002; Chrome 155 reads block / hidden). */
details::details-content { display: block; }
details:not([open])::details-content { content-visibility: hidden; }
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
  /* HTML §15.3.3: `border: solid`, i.e. a medium (3px) black border. */
  border-width: 3px; border-style: solid; border-color: black;
  padding: 1em;
  background-color: white;
  color: black;
}
/* A MODAL is laid out against the viewport. This used to be an INLINE style
   written by `show_dialog`, which made an author's own `position` on a modal
   unbeatable — the exact bug the comment above describes fixing for the
   non-modal case. It is a rule now because `:modal` finally has an answer. */
/* HTML §15.3.3 `dialog:modal`: fixed, `inset-block: 0` with the auto
   margins of `dialog` centring it in the viewport, at most the viewport less
   its border and padding, scrolling its own overflow. Chrome 155 agrees (a
   short modal centred, a tall one exactly the viewport, `max-height:
   calc(100% - 38px)`). The geometry keys on the internal pseudo so a closing
   modal stays put while its `overlay` transition runs (Chrome's
   `:-internal-dialog-in-top-layer`); `overflow: auto` keys on `:modal`, so a
   closing modal's computes `visible`, as in Chrome 155. */
dialog:-webcore-modal-in-top-layer {
  position: fixed;
  inset-block: 0;
  max-width: calc(100% - 6px - 2em);
  max-height: calc(100% - 6px - 2em);
}
dialog:modal { overflow: auto; }
/* css-position-4 §3.2: a top-layer element's ::backdrop is a fixed box over
   the viewport; HTML §15.3.3 tints a modal dialog's. The spec's bare
   `::backdrop` would give every element a backdrop style; only `:modal`
   and `:popover-open` elements are in the top layer here.
   `-webcore-in-top-layer` also matches an element pending removal from the
   top layer (a closing dialog or popover whose `overlay` transition still
   runs), and `-webcore-modal-in-top-layer` a modal dialog until it leaves
   the top layer; Chrome keys the same rules on its internal
   `:-internal-dialog-in-top-layer`, where HTML §15.3.3 says `dialog:modal`
   (WPT `overlay-transition-dialog` follows Chrome: a closing modal keeps its
   layout and tinted backdrop while the transition runs). */
:-webcore-in-top-layer::backdrop { position: fixed; inset: 0; }
dialog:-webcore-modal-in-top-layer::backdrop { background-color: rgba(0, 0, 0, 0.1); }
/* Fullscreen §5 user-agent level style sheet defaults. The spec's
   `*|*:not(:root)` is `:not(html)` here: `:root` defeats style sharing for
   every element, and the root of an HTML document is always `html`. */
:fullscreen:not(html) {
  position: fixed !important; inset: 0 !important; margin: 0 !important;
  box-sizing: border-box !important; min-width: 0 !important; max-width: none !important;
  min-height: 0 !important; max-height: none !important; width: 100% !important;
  height: 100% !important; transform: none !important; object-fit: contain;
}
iframe:fullscreen { border: none !important; padding: 0 !important; }
:fullscreen::backdrop { position: fixed; inset: 0; }
:fullscreen:not(html)::backdrop { background: black; }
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
pre, listing, plaintext, xmp { display: block; font-family: monospace; white-space: pre; margin-block: 1em; }
pre, listing, plaintext, xmp, textarea, code, kbd, samp, tt { text-autospace: no-autospace; }
hr  { display: block; margin-block: 0.5em; margin-inline: auto; height: 0; border-top-width: 1px; border-top-style: solid; border-top-color: silver; overflow: hidden; }
dl, ol, ul, menu, dir { display: block; margin-block: 1em; }
ol, ul, menu { padding-inline-start: 40px; }
ol, ul, menu { counter-reset: list-item; }
menu { list-style-type: disc; }
dir  { list-style-type: disc; padding-inline-start: 40px; }
dd, dt { display: block; }
dd { margin-inline-start: 40px; }
li { display: list-item; }
/* css-lists-3 §3.1.1 lists `white-space: pre` here unconditionally. WPT
   css-pseudo `marker-line-break`, `-overflow-wrap`, `-word-break` and Chrome
   157 keep an inside marker's white space inherited (it wraps under
   `line-break: anywhere`) and force `pre` on outside markers only
   (`cascade::sync_inside_text_marker`). */
::marker {
    unicode-bidi: isolate;
    font-variant-numeric: tabular-nums;
    text-transform: none;
}
ol { list-style-type: decimal; }
ul { list-style-type: disc; }
ul ul, ul ol, ul menu, ol ul, ol ol, ol menu, menu ul, menu ol, menu menu,
dir ul, dir ol, dir menu, dir dir { margin-block: 0; }
ul ul, ol ul, menu ul { list-style-type: circle; }
ul ul ul, ul ol ul, ol ul ul, ol ol ul, menu ul ul { list-style-type: square; }
ol[type="1"], li[type="1"] { list-style-type: decimal; }
ol[type=a s], li[type=a s] { list-style-type: lower-alpha; }
ol[type=A s], li[type=A s] { list-style-type: upper-alpha; }
ol[type=i s], li[type=i s] { list-style-type: lower-roman; }
ol[type=I s], li[type=I s] { list-style-type: upper-roman; }
ul[type=none i], li[type=none i] { list-style-type: none; }
ul[type=disc i], li[type=disc i] { list-style-type: disc; }
ul[type=circle i], li[type=circle i] { list-style-type: circle; }
ul[type=square i], li[type=square i] { list-style-type: square; }
cite, dfn, em, i, var { font-style: italic; }
b, strong { font-weight: bold; }
code, kbd, samp, tt { font-family: monospace; }
small { font-size: 0.83em; }
big  { font-size: 1.17em; }
sub  { vertical-align: sub; font-size: 0.83em; line-height: normal; }
sup  { vertical-align: super; font-size: 0.83em; line-height: normal; }
mark { background-color: yellow; color: black; }
a:any-link { color: #0000ee; text-decoration: underline; cursor: pointer; }
a:visited { color: #551a8b; }
u, ins { text-decoration: underline; }
s, strike, del { text-decoration: line-through; }
abbr[title], acronym[title] { text-decoration: underline dotted; }
q::before { content: open-quote; }
q::after  { content: close-quote; }
nobr { white-space: nowrap; }
wbr  { display: inline; }
br { display: inline; }
/* HTML §15.3.3 (flow content): the br clear attribute. */
br[clear=left i] { clear: left; }
br[clear=right i] { clear: right; }
br[clear=all i], br[clear=both i] { clear: both; }
img, svg { display: inline; break-inside: avoid; }
svg:not(:root) { overflow: hidden; overflow-clip-margin: content-box; }
/* The outermost svg of a standalone SVG document (the only svg that is
   :root): SVG 2 §8.2 computes its auto width and height as 100%, and as
   the document element it is blockified (css-display-3 §2.7). Presentation
   attributes (width="…") are author-level and win. */
svg:root { display: block; width: 100%; height: 100%; }
canvas, video, audio { display: inline-block; }
audio:not([controls]) { display: none; }
/* css-overflow-4 §3.1 asks hosts to clip replaced elements at their
   content box; Chrome 155 computes this for embed, object and iframe too,
   and keeps it for an object showing fallback content (WPT
   css-overflow/overflow-replaced-element-002). */
img, video, canvas, embed, object, iframe, input[type=image i] { overflow: clip; overflow-clip-margin: content-box; }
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
thead, tbody, tfoot, tr { vertical-align: middle; }
td, th { display: table-cell; padding: 1px; vertical-align: inherit; }
/* ⛔ The cell must carry an explicit `vertical-align: inherit` (HTML
   §15.3.11): the property is not inherited, so a rule on the row alone
   leaves cells flush to the top. Through `inherit`, a `vertical-align` on
   the row or row group reaches its cells (WPT css-grid
   `grid-align-baseline-table-001`: `tr { vertical-align: baseline }`). */
/* `th` centring depends on the parent's text-align: a presentational hint
   (`cascade::apply_presentational_hints`). */
th { font-weight: bold; }
thead, tbody, tfoot, tr { vertical-align: middle; }
/* HTML §15.3.10: the legacy `rules` attribute (WPT css-tables `rules-groups`). */
table:is([rules=none i], [rules=groups i], [rules=rows i], [rules=cols i], [rules=all i]) {
  border-style: hidden; border-collapse: collapse;
}
table:is([rules=none i], [rules=groups i], [rules=rows i]) > tr > :is(td, th), table:is([rules=none i], [rules=groups i], [rules=rows i]) > :is(thead, tbody, tfoot) > tr > :is(td, th) { border-width: 1px; border-style: none; }
table[rules=cols i] > tr > :is(td, th), table[rules=cols i] > :is(thead, tbody, tfoot) > tr > :is(td, th) {
  border-width: 1px; border-block-style: none; border-inline-style: solid;
}
table[rules=all i] > tr > :is(td, th), table[rules=all i] > :is(thead, tbody, tfoot) > tr > :is(td, th) { border-width: 1px; border-style: solid; }
table[rules=groups i] > colgroup { border-inline-width: 1px; border-inline-style: solid; }
table[rules=groups i] > :is(thead, tbody, tfoot) { border-block-width: 1px; border-block-style: solid; }
table[rules=rows i] > tr, table[rules=rows i] > :is(thead, tbody, tfoot) > tr { border-block-width: 1px; border-block-style: solid; }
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
/* Controls do not inherit page typography (Chrome's `font: -webkit-small-control`
   plus resets; Chrome computes its family as Arial): a 13.333px Arial, `normal` spacing and line height, no
   transform or indent, monospace text areas. Author CSS still overrides. */
input, select, textarea, button {
  font-style: normal; font-variant: normal; font-weight: initial; font-stretch: normal;
  font-size: 13.333333px; font-family: Arial, sans-serif; line-height: normal;
  letter-spacing: normal; word-spacing: normal; text-transform: none; text-indent: 0;
  text-shadow: none; appearance: auto;
}
textarea { font-family: monospace; }
input, select, textarea { text-align: initial; }
button, input[type=submit i], input[type=button i], input[type=reset i] { text-align: center; }
button, input[type=submit], input[type=button], input[type=reset] {
  vertical-align: baseline;
  /* Chrome's UA values: 1px 6px padding inside a 2px border, so an author
     border or padding replaces exactly what it replaces in Chrome. */
  padding: 1px 6px; cursor: default; background-color: ButtonFace; color: ButtonText; border: 2px solid ButtonBorder;
  box-sizing: border-box;
  /* No border-radius: Chrome's rounded corners belong to the native look,
     painted (`display_list_builder::theme_corner_radius`), not computed. */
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
/* Chrome: 13px border-box controls on the baseline (their bottom border edge).
   The 13px is a natural size, not a computed width/height, so a flex item
   stretches (WPT css-flexbox `stretch-flex-item-checkbox-input`). */
input[type=radio i], input[type=checkbox i] { display: inline-block; min-height: 0; margin: 3px 3px 3px 4px; vertical-align: baseline; border: none; padding: 0; background: transparent; flex-shrink: 0; }
input[type=radio i] { margin: 3px 3px 0 5px; }
label { display: inline; }
/* Chrome's editing hosts wrap long words; plain-text editing preserves white space. */
[contenteditable=""], [contenteditable="true" i], [contenteditable="plaintext-only" i] { overflow-wrap: break-word; }
[contenteditable="plaintext-only" i] { white-space: pre-wrap; }
/* Text-entry padding follows the writing mode inside the 2px border. */
input { display: inline-block; padding-block: 1px; padding-inline: 2px; border: 2px solid #ababab; vertical-align: baseline; background-color: Field; color: FieldText; }
input[type=radio i], input[type=checkbox i], input[type=reset i], input[type=button i], input[type=submit i], input[type=color i], input[type=search i] { box-sizing: border-box; }
/* Button inputs get their label normalized into an internal text node, so auto
   height can follow the line-height + padding just like `<button>`. Do not pin
   height here: author styles such as Bootstrap's `.btn` must be able to size
   the control from their own line-height and padding. */
/* Same as <button> (Chrome's 1px 6px inside a 2px border). */
input[type=submit], input[type=button], input[type=reset] { width: auto; border: 2px solid ButtonBorder; padding: 1px 6px; background-color: ButtonFace; color: ButtonText; }
select { display: inline-block; padding: 0; border: 1px solid #ababab; box-sizing: border-box; vertical-align: baseline; background-color: Field; color: FieldText; }
/* Closed selects keep automatic dimensions: layout measures their option
   labels and lets flex/grid stretch the block axis. Multi-row list boxes
   receive their row-dependent height from the size/multiple hint. */
option, optgroup { display: none; }
/* Only a list box scrolls (Chrome's `select:-internal-list-box`); a closed
   drop-down keeps `overflow: visible`, so its automatic minimum size in a
   flex container is its content (WPT css-flexbox
   `select-element-zero-height-001/002`). A list box sits on the line by its
   bottom edge at the text bottom, as Chrome's list box does (computed
   `vertical-align: text-bottom` in Chrome 157; a 70px list box makes its
   100px block exactly 70px tall: WPT css-flexbox `select-element-multiple`). */
select[multiple], select[size]:not([size="0"]):not([size="1"]) { overflow: auto; vertical-align: text-bottom; }
textarea { display: inline-block; overflow: auto; white-space: pre-wrap; overflow-wrap: break-word; padding: 2px; border: 1px solid #767676; background-color: Field; color: FieldText; }
textarea[wrap="off" i] { white-space: pre; }
/* Chrome's fixed themed sizes, independent of font size. */
input[type=range i] { margin: 2px; border: none; padding: 0; }
input[type=color i] { width: 50px; height: 27px; padding: 1px 2px; border: 1px solid #767676; box-sizing: border-box; }
/* Sized intrinsically like Chrome: 34 "0" glyphs wide, one line plus the
   inner button's edges tall (layout). */
input[type=file] { border: none; padding: 0; }
/* Chrome's button font resets the label's line-height; `font: inherit` restores it.
   The box values are Chrome 155's computed ones; while the background and
   border stay, the button keeps the platform look (display-list builder). */
input[type=file]::file-selector-button {
  line-height: normal; padding: 1px 6px; border: 2px outset ButtonText; margin-inline-end: 4px;
  background-color: ButtonFace; color: ButtonText;
}
/* Chrome: monospace edit fields, sized intrinsically in layout. */
input[type=date i], input[type=time i], input[type=datetime-local i], input[type=month i], input[type=week i] {
  font-family: monospace; padding: 0 0 0 1px; box-sizing: content-box;
}
progress { appearance: auto; display: inline-block; inline-size: 10em; block-size: 1em; vertical-align: -0.2em; }
meter { appearance: auto; display: inline-block; inline-size: 5em; block-size: 1em; vertical-align: -0.2em; }
output { display: inline; }
/* HTML §15.3.13: logical, so a vertical fieldset rotates them (Chrome 155). */
fieldset { display: block; margin-inline: 2px; padding-block: 0.35em 0.625em; padding-inline: 0.75em; border: 2px groove #ccc; }
legend { padding-inline: 2px; }
/* HTML §15.3.13: the rendered legend shrinks to fit. */
fieldset > legend:first-of-type { inline-size: fit-content; }
bdo { unicode-bidi: bidi-override; }
bdi { unicode-bidi: isolate; }
ruby { display: ruby; }
/* css-ruby-1 Appendix A: annotations take no emphasis marks and do not wrap. */
/* `line-height: normal` as in Chromium's html.css (computed `normal` in Chrome 156), so an
   annotation's box is its own font's, not an inherited absolute line height. */
/* css-ruby-1 Appendix A gives `rb`, `rbc` and `rtc` their internal ruby types; HTML's rendering
   section and Chrome 156 leave them plain inlines (WPT ruby-box-generation-*, rb-display-001). An
   `rt` inside an `rtc` takes the container's half size, not half again. */
rb   { display: ruby-base; }
rbc  { display: ruby-base-container; }
rtc  { display: ruby-text-container; }
rt   { display: ruby-text; }
/* css-ruby-1 §3.3: bases and annotations are bidi-isolated, so a pair reorders as a unit
   (WPT ruby-bidi-*). */
rb, rbc, rt, rtc { unicode-bidi: isolate; }
/* Chrome 156 also resets `text-indent` on annotations (computed 0px under an indented block),
   so an inline-block inside an `rt` is not indented (WPT rt-text-indent-001). */
/* css-ruby-1 Appendix A also has `white-space: nowrap`; Chrome 156 does not (computed `normal`), and the
   WPT break-within-bases references break annotations at their own soft wrap opportunities when a pair
   breaks across lines (§3.4.2). An annotation still lays out on one line (its box takes its max-content
   width, `layout::inline_layout::keeps_one_line`). */
rtc, rt { line-height: normal; text-emphasis: none; text-indent: 0; }
rtc, :not(rtc) > rt { font-size: 50%; }
/* css-ruby-1 Appendix A: Chinese ruby is centred; Bopomofo (zh-TW) is smaller. Chrome 156 has
   neither (WPT ruby-lang-specific-style-001 follows the spec). */
rtc:lang(zh), rt:lang(zh) { ruby-align: center; }
rtc:lang(zh-TW), :not(rtc) > rt:lang(zh-TW) { font-size: 30%; }
:focus-visible {
  outline-width: 2px;
  outline-style: solid;
  outline-color: #005fcc;
  outline-offset: 2px;
}
"##;

/// The longhands an element's own tree declares for it: the declarations of
/// `document_sheet`'s rules that match it (with its real ancestors) and of
/// its `style` attribute. In css-cascade-5 §6.1 context order these beat a
/// normal declaration from an inner tree's rule that also styles the element
/// (`:host` rules on a host, `::slotted()` rules on a slotted element).
/// Only author declarations count: origin is compared before context.
/// css-cascade-6 `revert-rule` and `revert-layer` act as absent and declare
/// nothing (WPT revert-rule-shadow, revert-layer-014).
pub(crate) fn outer_declared_longhands(
    node: &WebCore,
    document_sheet: &Stylesheet,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    vw: f32,
    vh: f32,
) -> std::collections::HashSet<PropertyId> {
    let mut outer: std::collections::HashSet<PropertyId> = std::collections::HashSet::new();
    // `revert-rule` and `revert-layer` roll back to the cascade below them,
    // which holds the inner tree's declarations too (WPT css-cascade
    // revert-layer-014: an outer `revert-layer` keeps the `::slotted()`
    // value), so they declare nothing here.
    let rolls_back = |value: &str| matches!(crate::css::rule::css_wide_keyword(value),
        Some("revert-rule") | Some("revert-layer"));
    let declare = |outer: &mut std::collections::HashSet<PropertyId>, name: &str| {
        let id = properties::resolve(name);
        if id == PropertyId::Unknown { return; }
        let longhands = property_defs::get(id).longhands;
        if longhands.is_empty() { outer.insert(id); } else { outer.extend(longhands.iter().copied()); }
    };
    let empty = std::collections::HashSet::new();
    let ctx = MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain: &empty,
        focus_within_chain: &empty,
        active_chain: &empty,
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
    let id = node.attributes.get("id").map(|s| s.as_str());
    let class_attr = node.attributes.get("class").map(|s| s.as_str()).unwrap_or("");
    let mut candidates = Vec::new();
    document_sheet.candidate_rules(&node.tag, id, class_attr.split_ascii_whitespace(), &mut candidates);
    for ri in candidates {
        let rule = &document_sheet.rules[ri];
        // Context order ranks declarations of one origin: a UA declaration
        // loses to any author one whatever its tree.
        if !crate::css::rule::is_author_origin(rule.specificity)
            || rule.pseudo_element != PseudoElement::None || rule.is_slotted
            || !rule.container_condition.is_empty()
            || !document_sheet.media_matches(&rule.media_condition, vw, vh)
            || !rule.selectors.iter().any(|sel|
                sel.matches_with_ancestors_ctx(node, child_index, sibling_count, ancestors, &ctx))
        {
            continue;
        }
        for (prop, value) in rule.declarations.iter().chain(rule.important_declarations.iter()) {
            if rolls_back(value) { continue; }
            declare(&mut outer, prop);
        }
    }
    if let Some(inline) = node.attributes.get("style") {
        for declaration in inline.split(';') {
            if let Some((name, value)) = declaration.split_once(':') {
                if rolls_back(value.trim()) { continue; }
                declare(&mut outer, name.trim());
            }
        }
    }
    outer
}

/// Whether `id` (a longhand, or a shorthand through any of its longhands)
/// is in `outer` (`outer_declared_longhands`).
pub(crate) fn declared_in(outer: &std::collections::HashSet<PropertyId>, id: PropertyId) -> bool {
    let longhands = property_defs::get(id).longhands;
    if longhands.is_empty() { outer.contains(&id) } else { longhands.iter().any(|id| outer.contains(id)) }
}

/// Apply a shadow stylesheet's `:host`, `:host(sel)` and `:host-context(sel)`
/// rules to the host element, matched as the featureless host of its own
/// shadow tree (selectors-4 §3.6.1: `div:host`, `:host:not(div)` and
/// `:host:not(:hover)` never match; `:is(div, :host)` does). Pseudo-element
/// rules (`:host::before`) style the host's own pseudo-elements.
///
/// Specificity order is preserved. These land on the document's own cascade
/// for the host in css-cascade-5 §6.1 context order: a normal `:host`
/// declaration loses to any declaration the document's matching rules (or
/// the host's `style` attribute) make for the same longhand, as the outer
/// tree is earlier in shadow-including tree order, while an important one
/// beats them (WPT css-shadow `css-scoping-shadow-host-rule`).
pub(crate) fn apply_host_rules(
    host: &mut WebCore,
    shadow_sheet: &Stylesheet,
    document_sheet: &Stylesheet,
    vars: &crate::types::var_map::VarMap,
    ancestors: &[AncestorInfo],
    child_index: usize,
    sibling_count: usize,
    vw: f32,
    vh: f32,
    // Which of the shadow sheet's `@container` rules hold for the host
    // (css-conditional-5 §2.2: queried against the host's own ancestors,
    // and the host itself for its pseudo-elements): the container pass
    // answers (`container.rs` `finish_candidate`); the base cascade applies
    // none. They applied unconditionally before.
    container_ok: &dyn Fn(usize) -> bool,
) {
    let mut matched: Vec<(u32, usize)> = Vec::new();
    let mut pseudo_matched: Vec<(PseudoElement, u32, usize)> = Vec::new();
    {
        let host: &WebCore = host;
        let empty = std::collections::HashSet::new();
        let ctx = MatchContext {
            focused_box: 0,
            keyboard_focus: false,
            type_child_index: 0,
            type_sibling_count: 1,
            html_box: Some(host),
            namespaces: Some(&host.namespaces),
            ancestor_nodes: &[],
            hover_chain: &empty,
            focus_within_chain: &empty,
            active_chain: &empty,
            element_id: host.node_id,
            scope_root_id: 0,
            anonymous_scope_anchor: None,
            target_id: 0,
            document_url: "",
            prev_siblings: &[],
            siblings: &[],
            next_siblings: &[],
            next_sibling_nodes: &[],
        };
        for (ri, rule) in shadow_sheet.rules.iter().enumerate() {
            if rule.pseudo_element == PseudoElement::Ignored
                || (!rule.container_condition.is_empty() && !container_ok(ri)) {
                continue;
            }
            if !rule.selectors.iter().any(|sel|
                crate::css::matching::host_matches_shadow_selector(host, sel, ancestors, &ctx))
            {
                continue;
            }
            if rule.pseudo_element == PseudoElement::None {
                matched.push((rule.specificity, ri));
            } else {
                pseudo_matched.push((rule.pseudo_element, rule.specificity, ri));
            }
        }
    }
    // The host's own values keep its tree; `:host` rules name the shadow
    // tree (css-scoping-1 §3.5; WPT `anchor-name-cross-shadow`).
    if !matched.is_empty() || !pseudo_matched.is_empty() {
        crate::css::tree_scope::settle(&mut host.style, document_sheet.tree_scope);
    }
    if !matched.is_empty() {
        matched.sort_by_key(|(sp, _)| *sp);
        // The longhands the outer tree declares for the host.
        let outer = outer_declared_longhands(host, document_sheet, ancestors, child_index, sibling_count, vw, vh);
        let declared_outside = |prop: &str| declared_in(&outer, properties::resolve(prop));
        for (_, ri) in &matched {
            for (prop, val) in &shadow_sheet.rules[*ri].declarations {
                if declared_outside(prop) { continue; }
                let resolved = crate::css::arbitrary_substitution::resolve_value_for_element(prop, val, vars,
                    &host.attributes, &host.style.text.color_scheme).unwrap_or_else(|| resolve_var_references(val, vars));
                apply_property(std::sync::Arc::make_mut(&mut host.style), prop, &resolved);
            }
        }
        for (_, ri) in &matched {
            for (prop, val) in &shadow_sheet.rules[*ri].important_declarations {
                let resolved = crate::css::arbitrary_substitution::resolve_value_for_element(prop, val, vars,
                    &host.attributes, &host.style.text.color_scheme).unwrap_or_else(|| resolve_var_references(val, vars));
                apply_property(std::sync::Arc::make_mut(&mut host.style), prop, &resolved);
            }
        }
        crate::css::tree_scope::settle(&mut host.style, shadow_sheet.tree_scope);
    }
    if pseudo_matched.is_empty() {
        return;
    }
    pseudo_matched.sort_by_key(|(_, sp, _)| *sp);
    let mut pseudos: Vec<PseudoElement> = Vec::new();
    for (pseudo, _, _) in &pseudo_matched {
        if !pseudos.contains(pseudo) { pseudos.push(*pseudo); }
    }
    for pseudo in pseudos {
        let rules = pseudo_matched.iter().filter(move |(p, _, _)| *p == pseudo)
            .map(|(_, _, ri)| &shadow_sheet.rules[*ri]);
        crate::css::shadow_parts::apply_host_pseudo_rules(host, vars, pseudo, rules);
    }
    crate::css::tree_scope::settle(&mut host.style, shadow_sheet.tree_scope);
}

