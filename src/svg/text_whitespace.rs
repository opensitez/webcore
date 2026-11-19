//! One pass-local text stream for SVG measurement and painting.
//!
//! This resolves whitespace, not SVG automatic wrapping/inline-size layout.
//! Preserved segment breaks remain in the stream; the existing SVG canvas
//! backend does not implement SVG multi-line chunk layout.

use super::*;
use crate::types::WhiteSpaceCollapse;
use std::ops::Range;

#[derive(Clone, Copy)]
pub(super) enum Policy {
    LegacyDefault,
    Css(WhiteSpaceCollapse),
}

#[derive(Debug)]
pub(super) struct SourceCharacter {
    pub(super) source: Range<usize>,
    pub(super) output: Range<usize>,
}

#[derive(Default)]
pub(super) struct Run {
    pub(super) text: String,
    pub(super) source: Vec<SourceCharacter>,
    addressable: usize,
}

impl Run {
    pub(super) fn addressable_len(&self) -> usize {
        self.addressable
    }
}

#[derive(Default)]
pub(super) struct Text<'fonts> {
    runs: Vec<Run>,
    nodes: HashMap<usize, Vec<usize>>,
    states: HashMap<usize, PaintState<'fonts>>,
}

impl<'fonts> Text<'fonts> {
    pub(super) fn new<'a>(node: &'a SvgNode, state: &PaintState<'fonts>, styles: &[CssRule],
        ancestors: &mut Vec<&'a SvgNode>, dom: Option<&WebCore>) -> Self {
        let mut text = Self::default();
        let mut raw = Vec::new();
        fn collect<'a, 'fonts>(node: &'a SvgNode, state: PaintState<'fonts>, styles: &[CssRule],
            ancestors: &mut Vec<&'a SvgNode>, dom: Option<&WebCore>,
            text: &mut Text<'fonts>, raw: &mut Vec<RawRun<'a>>) {
            let policy = if state.css_white_space {
                Policy::Css(state.white_space.collapse)
            } else { Policy::LegacyDefault };
            ancestors.push(node);
            for part in node.content() {
                match part {
                    SvgContent::Text(run) => {
                        let index = raw.len();
                        let offset = run.as_ptr() as usize - node.text.as_ptr() as usize;
                        raw.push((run, policy, offset, state.text_transform));
                        text.runs.push(Run::default());
                        text.nodes.entry(node as *const _ as usize).or_default().push(index);
                    }
                    SvgContent::Element(index, child) if text_element(child) => {
                        let child_dom = dom.and_then(|dom| svg_dom_child(dom, index));
                        let child_state = state_for_node(child, state.clone(), styles, ancestors, child_dom);
                        collect(child, child_state, styles, ancestors, child_dom, text, raw);
                    }
                    _ => {}
                }
            }
            ancestors.pop();
            text.states.insert(node as *const _ as usize, state);
        }
        collect(node, state.clone(), styles, ancestors, dom, &mut text, &mut raw);
        text.normalize(&raw);
        text
    }

    /// Every text content element's paint state.
    pub(super) fn states(&self) -> impl Iterator<Item = &PaintState<'fonts>> {
        self.states.values()
    }

    pub(super) fn state(&self, node: &SvgNode) -> &PaintState<'fonts> {
        self.state_if_present(node).expect("prepared SVG text state")
    }

    pub(super) fn state_if_present(&self, node: &SvgNode) -> Option<&PaintState<'fonts>> {
        self.states.get(&(node as *const _ as usize))
    }

    pub(super) fn runs<'a>(&'a self, node: &SvgNode) -> impl Iterator<Item = &'a Run> {
        self.nodes.get(&(node as *const _ as usize)).into_iter().flatten()
            .map(|&index| &self.runs[index])
    }

    pub(super) fn direct(&self, node: &SvgNode) -> Cow<'_, str> {
        let mut runs = self.runs(node);
        let Some(first) = runs.next() else { return Cow::Borrowed(""); };
        let Some(second) = runs.next() else { return Cow::Borrowed(&first.text); };
        let mut text = String::with_capacity(first.text.len() + second.text.len());
        text.push_str(&first.text);
        text.push_str(&second.text);
        for run in runs { text.push_str(&run.text); }
        Cow::Owned(text)
    }

    pub(super) fn subtree(&self, node: &SvgNode) -> String {
        let mut out = String::new();
        self.append(node, &mut out);
        out
    }

    fn append(&self, node: &SvgNode, out: &mut String) {
        let mut runs = self.runs(node);
        for part in node.content() {
            match part {
                SvgContent::Text(_) => out.push_str(&runs.next().expect("normalized source run").text),
                SvgContent::Element(_, child) if text_element(child) => self.append(child, out),
                _ => {}
            }
        }
    }

    fn emit(&mut self, run: usize, source: usize, ch: char) {
        let out = &mut self.runs[run];
        debug_assert!(out.source[source].source.start < out.source[source].source.end);
        debug_assert!(out.source[source].output.is_empty());
        let start = out.text.len();
        out.text.push(ch);
        out.source[source].output = start..out.text.len();
        out.addressable += 1;
    }

    fn normalize(&mut self, raw: &[RawRun<'_>]) {
        self.collapse(raw);
        self.transform(raw);
    }

    /// `text-transform` (css-text-3 §2.1) over the collapsed text, through
    /// the HTML case mapping (`case_mapping::transform_pieces`), so
    /// one-to-many (`ß` → `SS`) and contextual (Greek final sigma,
    /// `capitalize` word starts across `<tspan>`s) mappings match HTML.
    /// Each source character keeps its one addressable character; its
    /// output range covers whatever it maps to.
    fn transform(&mut self, raw: &[RawRun<'_>]) {
        let mut previous = None;
        for (run, &(_, _, _, spec)) in raw.iter().enumerate() {
            let out = &mut self.runs[run];
            let last = out.text.chars().next_back();
            if !spec.is_none() && !out.text.is_empty() {
                // New byte range of each old character start.
                let mut mapped: HashMap<usize, Range<usize>> = HashMap::new();
                let mut text = String::with_capacity(out.text.len() + 4);
                crate::css::case_mapping::transform_pieces(&out.text, spec, previous, |offset, piece| {
                    let start = text.len();
                    text.push_str(piece);
                    mapped.insert(offset, start..text.len());
                });
                for character in &mut out.source {
                    if character.output.is_empty() { continue; }
                    if let Some(range) = mapped.get(&character.output.start) {
                        character.output = range.clone();
                    }
                }
                out.text = text;
            }
            if last.is_some() { previous = last; }
        }
    }

    fn collapse(&mut self, raw: &[RawRun<'_>]) {
        let mut pending = None;
        // Whether the pending collapsed run holds a CSS segment break, and the
        // character before it (css-text-3 §4.1.3 segment break transformation).
        let mut pending_break = false;
        let mut previous = None;
        let mut line_start = true;
        let mut previous_cr = false;
        for (run, &(text, policy, offset, _)) in raw.iter().enumerate() {
            for (byte, mut ch) in text.char_indices() {
                let source = self.runs[run].source.len();
                let end = self.runs[run].text.len();
                self.runs[run].source.push(SourceCharacter {
                    source: offset + byte..offset + byte + ch.len_utf8(), output: end..end,
                });
                let cr = ch == '\r';
                if ch == '\n' && previous_cr { previous_cr = false; continue; }
                previous_cr = cr;
                if cr { ch = '\n'; }
                let segment_break = ch == '\n';
                let collapsible = match policy {
                    Policy::LegacyDefault => {
                        if ch == '\n' { continue; }
                        if ch == '\t' { ch = ' '; }
                        ch == ' '
                    }
                    Policy::Css(WhiteSpaceCollapse::Collapse) => {
                        if matches!(ch, '\n' | '\t') { ch = ' '; }
                        ch == ' '
                    }
                    Policy::Css(WhiteSpaceCollapse::PreserveBreaks) => {
                        if ch == '\t' { ch = ' '; }
                        ch == ' '
                    }
                    Policy::Css(WhiteSpaceCollapse::PreserveSpaces) => {
                        if matches!(ch, '\n' | '\t') { ch = ' '; }
                        false
                    }
                    Policy::Css(_) => false,
                };
                if collapsible {
                    if !line_start && pending.is_none() { pending = Some((run, source)); }
                    pending_break |= pending.is_some() && segment_break
                        && matches!(policy, Policy::Css(WhiteSpaceCollapse::Collapse));
                    continue;
                }
                if ch == '\n' {
                    pending = None;
                    pending_break = false;
                    self.emit(run, source, ch);
                    line_start = true;
                    previous = None;
                    continue;
                }
                if let Some((run, source)) = pending.take()
                    && !(pending_break && crate::layout::collapsed_segment_break_removed(previous, Some(ch)))
                {
                    self.emit(run, source, ' ');
                }
                pending_break = false;
                self.emit(run, source, ch);
                previous = Some(ch);
                line_start = false;
            }
        }
    }
}

/// A source text run: its text, white-space policy, byte offset in the
/// element's text, and `text-transform`.
type RawRun<'a> = (&'a str, Policy, usize, crate::css::case_mapping::TextTransformSpec);

fn text_element(node: &SvgNode) -> bool {
    matches!(node.kind, SvgElementKind::Text | SvgElementKind::Tspan | SvgElementKind::TextPath)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(markup: &str) -> String {
        let document = parse_svg_document(markup).unwrap();
        let root = &document.root;
        let state = state_for_node(root, PaintState::default(), &[], &[], None);
        Text::new(root, &state, &[], &mut Vec::new(), None).subtree(root)
    }

    #[test]
    fn css_segment_breaks_between_east_asian_characters_are_removed() {
        for (markup, expected) in [
            ("<svg><text style='white-space:normal'>日本\n語</text></svg>", "日本語"),
            ("<svg><text style='white-space:normal'>日本 \n <tspan>語</tspan></text></svg>", "日本語"),
            ("<svg><text style='white-space:normal'>ab\ncd 日\nab 한\n국</text></svg>", "ab cd 日 ab 한 국"),
            ("<svg><text style='white-space:normal'>a\u{200B}\nb</text></svg>", "a\u{200B}b"),
            ("<svg><text style='white-space:normal'>日本  語</text></svg>", "日本 語"),
        ] {
            assert_eq!(normalized(markup), expected, "{markup}");
        }
    }

    #[test]
    fn legacy_and_css_segment_breaks_are_distinct_and_nbsp_is_not_collapsed() {
        assert_eq!(normalized("<svg><text white-space='pre'> A  B </text></svg>"), " A  B ");
        assert_eq!(normalized("<svg><text white-space-collapse='preserve-spaces'> A  B </text></svg>"), "A B");
        assert_eq!(normalized("<svg><text style='white-space-collapse:preserve-spaces'> A  B </text></svg>"), " A  B ");
        for (attrs, input, expected) in [
            ("", " A\nB\t  C ", "AB C"),
            ("xml:space='preserve'", " A\r\nB\t  C ", " A B   C "),
            ("style='white-space:normal'", " A\nB\t  C ", "A B C"),
            ("style='white-space:pre'", " A\nB\t  C ", " A\nB\t  C "),
            ("style='white-space:pre-line'", " A  \n  B ", "A\nB"),
            ("style='white-space-collapse:preserve-spaces'", " A\nB\t  C ", " A B   C "),
            ("style='white-space:normal'", " &#160; A  &#160; ", "\u{a0} A \u{a0}"),
        ] {
            assert_eq!(normalized(&format!("<svg><text {attrs}>{input}</text></svg>")), expected,
                "{attrs}: {input:?}");
        }
    }

    #[test]
    fn collapse_and_policy_inheritance_cross_tspan_boundaries() {
        assert_eq!(normalized("<svg><text>  A <tspan>  B </tspan> C  </text></svg>"), "A B C");
        assert_eq!(normalized("<svg xml:space='preserve'><text> A <tspan> B </tspan> C </text></svg>"), " A  B  C ");
        assert_eq!(normalized("<svg><text>A<tspan xml:space='preserve'>  B  </tspan>C</text></svg>"), "A  B  C");
    }

    #[test]
    fn svg_xml_preserve_ua_hint_has_local_cascade_precedence() {
        assert_eq!(normalized("<svg style='white-space:normal'><text>A<tspan xml:space='preserve'>  B  </tspan>C</text></svg>"), "A  B  C");
        assert_eq!(normalized("<svg xml:space='preserve'><text>A<tspan xml:space='default'>  B  </tspan>C</text></svg>"), "A  B  C");
        assert_eq!(normalized("<svg><text>A<tspan xml:space='preserve' style='white-space:normal'>  B  </tspan>C</text></svg>"), "A B C");
    }

    #[test]
    fn xml_space_requires_xml_namespace_and_exact_values() {
        for attrs in ["space='preserve'", "other:space='preserve' xmlns:other='urn:not-xml'",
            "xml:space='PRESERVE'", "xmlns:xml='urn:not-xml' xml:space='preserve'"] {
            assert_eq!(normalized(&format!("<svg {attrs}><text> A  B </text></svg>")), "A B", "{attrs}");
        }
        assert_eq!(normalized("<svg xmlns:p='http://www.w3.org/XML/1998/namespace' p:space='preserve'><text> A  B </text></svg>"), " A  B ");
    }

    #[test]
    fn normalized_runs_retain_original_byte_ranges_and_addressability() {
        let document = parse_svg_document("<svg><text style='white-space:normal'>  A  <tspan> B</tspan>&#160;</text></svg>").unwrap();
        let root = &document.root;
        let state = state_for_node(root, PaintState::default(), &[], &[], None);
        let text = Text::new(root, &state, &[], &mut Vec::new(), None);
        let node = &root.children[0];
        assert!(matches!(text.direct(root), Cow::Borrowed("")));
        assert!(matches!(text.direct(&node.children[0]), Cow::Borrowed("B")));
        assert!(matches!(text.direct(node), Cow::Owned(_)));
        let first = text.runs(node).next().unwrap();
        assert_eq!(first.text, "A ");
        assert_eq!(first.source.len(), 5);
        assert_eq!(first.source[0].output, 0..0);
        assert_eq!(first.source[2].source, 2..3);
        assert_eq!(first.source[2].output, 0..1);
        assert_eq!(first.source[3].output, 1..2);
        assert!(first.source[4].output.is_empty());
        let last = text.runs(node).last().unwrap();
        assert_eq!(last.source[0].source, 5..7);
        assert_eq!(last.source[0].output, 0..2);
        assert_eq!(text.subtree(node), "A B\u{a0}");
        assert_eq!(node.text, "  A  \u{a0}", "normalization must not rewrite the source");
    }

    fn render(body: &str) -> Vec<u8> {
        let pixels = rasterize_svg_to_rgba(&format!(
            "<svg width='240' height='56' font-family='monospace' font-size='22' fill='black'>{body}</svg>"
        ), 240, 56).unwrap();
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0), "nonblank font-backed oracle: {body}");
        pixels
    }

    #[test]
    fn positioned_characters_consume_only_normalized_addressable_indices() {
        let reference = render("<text x='4 44 84 124' y='30' style='white-space:normal'>A B</text>");
        assert_eq!(render("<text x='4 44 84 124' y='30' style='white-space:normal'> \n A <tspan>  B </tspan> </text>"), reference);
        let preserved = render("<text x='4 44 84 124' y='30' xml:space='preserve'>A  B</text>");
        assert_eq!(preserved, render("<text x='4 44 84 124' y='30' style='white-space:pre'>A  B</text>"));
        assert_ne!(preserved, reference, "preserved spaces must consume position entries");
        let alpha_in = |pixels: &[u8], left: usize, right: usize| (8usize..34).any(|y|
            (left..right).any(|x| pixels[(y * 240 + x) * 4 + 3] != 0));
        assert!(alpha_in(&reference, 84, 104));
        assert!(!alpha_in(&reference, 124, 144));
        assert!(alpha_in(&preserved, 124, 144));
    }

    #[test]
    fn normalized_text_is_shared_by_anchor_length_and_path_consumers() {
        for attrs in ["x='120' text-anchor='middle'", "x='4' textLength='130'"] {
            let reference = render(&format!("<text {attrs} y='30' style='white-space:normal'>A B</text>"));
            let actual = render(&format!("<text {attrs} y='30' style='white-space:normal'> A  <tspan/> B </text>"));
            let bounds = |pixels: &[u8]| {
                pixels.chunks_exact(4).enumerate().filter(|(_, pixel)| pixel[3] != 0)
                    .fold(None, |bounds, (index, _)| {
                        let (x, y) = (index % 240, index / 240);
                        Some(bounds.map_or((x, y, x, y), |(l, t, r, b): (usize, usize, usize, usize)|
                            (l.min(x), t.min(y), r.max(x), b.max(y))))
                    })
            };
            assert!(actual == reference, "{attrs}: actual={:?} expected={:?}, first differing pixel={:?}",
                bounds(&actual), bounds(&reference), actual.chunks_exact(4)
                    .zip(reference.chunks_exact(4)).position(|(a, b)| a != b)
                    .map(|index| (index % 240, index / 240)));
        }
        let path = |content| render(&format!("<defs><path id='p' d='M4 30H230'/></defs><text style='white-space:normal'><textPath href='#p'>{content}</textPath></text>"));
        assert_eq!(path(" A <tspan>  B </tspan> "), path("A B"));
        assert_ne!(render("<text x='4' y='30' xml:space='preserve'> A  B </text>"),
            render("<text x='4' y='30' style='white-space:normal'> A  B </text>"));
    }

    #[test]
    fn empty_nonpositioning_spans_keep_one_shaping_run() {
        for attrs in ["x='4'", "x='120' text-anchor='middle'", "x='4' textLength='160'"] {
            for (plain, split) in [
                ("office", "of<tspan/>fice"),
                ("AV AV", "A<tspan><tspan/></tspan>V A<tspan/>V"),
                ("A B", "A <tspan/>B"),
            ] {
                let reference = render(&format!("<text {attrs} y='30'>{plain}</text>"));
                let actual = render(&format!("<text {attrs} y='30'>{split}</text>"));
                assert!(actual == reference, "{attrs}: {split}");
            }
        }
    }

    #[test]
    fn projected_explicit_normal_ownership_overrides_xml_and_raw_svg_declarations() {
        let document = parse_svg_document("<svg width='240' height='56' xml:space='preserve'><text x='4' y='30' style='white-space:pre'> A   B </text></svg>").unwrap();
        let mut dom = WebCore::new("svg");
        dom.children.push(WebCore::new("text"));
        crate::css::apply_property_by_id_str(Arc::make_mut(&mut dom.style),
            crate::css::properties::PropertyId::WhiteSpace, "normal");
        let mask = crate::css::property_defs::inherited_property_mask(
            crate::css::properties::PropertyId::WhiteSpaceCollapse);
        assert_ne!(dom.style.local_inherited_properties & mask, 0);
        let draw = |dom: &WebCore| {
            let pixels = rasterize_svg_document_to_rgba_with_dom(&document, 240, 56,
                (240.0, 56.0), Color::BLACK, Some(Color::BLACK), None,
                &crate::types::var_map::VarMap::new(), Some(dom), None).unwrap();
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
            pixels
        };
        let collapsed = draw(&dom);
        let root_state = state_for_node(&document.root, PaintState::default(), &[], &[], Some(&dom));
        assert!(root_state.css_white_space);
        assert_eq!(Text::new(&document.root, &root_state, &[], &mut Vec::new(), Some(&dom))
            .subtree(&document.root), "A B");
        // With a DOM, the shared cascade owns the SVG UA xml:space rule; model its
        // result rather than expecting paint to reapply the XML hint itself.
        // The hand-built child does not inherit, so give it the inherited value.
        let set = |dom: &mut WebCore, id, value| {
            for style in [&mut dom.style, &mut dom.children[0].style] {
                crate::css::apply_property_by_id_str(Arc::make_mut(style), id, value);
            }
            let child = Arc::make_mut(&mut dom.children[0].style);
            child.local_inherited_properties &= !mask;
        };
        set(&mut dom, crate::css::properties::PropertyId::WhiteSpaceCollapse, "preserve-spaces");
        let preserved = draw(&dom);
        assert_ne!(collapsed, preserved, "cascaded UA preserve-spaces must reach projected text");
        set(&mut dom, crate::css::properties::PropertyId::WhiteSpace, "normal");
        assert_eq!(draw(&dom), collapsed);
        assert_eq!(document.root.children[0].text, " A   B ");
    }
}
#[cfg(test)]
mod tab_size_tests {
    use super::*;

    fn render(body: &str) -> Vec<u8> {
        let pixels = rasterize_svg_to_rgba(&format!(
            "<svg width='400' height='56' font-family='monospace' font-size='20' fill='black'>{body}</svg>"), 400, 56).unwrap();
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0), "nonblank font-backed oracle: {body}");
        pixels
    }

    fn text(style: &str, content: &str) -> String {
        format!("<text x='4' y='30' style='{style}'>{content}</text>")
    }

    #[test]
    fn preserved_tabs_advance_to_css_tab_stops() {
        for (style, tabbed, spaced) in [
            ("white-space:pre", "A\tB", "A       B"),
            ("white-space:pre;tab-size:2", "A\tB", "A B"),
            ("white-space:pre;tab-size:3", "AA\tB\tC", "AA B  C"),
            ("white-space:pre-wrap;tab-size:4", "\tA", "    A"),
            ("white-space:normal;tab-size:2", "A\t\tB", "A B"),
            ("white-space:pre;tab-size:0", "A\tB", "AB"),
        ] {
            assert!(render(&text(style, tabbed)) == render(&text(style, spaced)), "{style}: {tabbed:?}");
        }
        let anchored = |content| render(&format!(
            "<text x='200' y='30' text-anchor='middle' style='white-space:pre;tab-size:2'>{content}</text>"));
        assert!(anchored("A\tB") == anchored("A B"), "anchoring uses the tab-stop advance");
        let inherited = render("<g style='white-space:pre;tab-size:2'><text x='4' y='30'>A\tB</text></g>");
        assert!(inherited == render(&text("white-space:pre", "A B")), "tab-size inherits");
        assert!(render("<text x='4' y='30' style='white-space:pre' tab-size='2'>A\tB</text>")
            == render(&text("white-space:pre", "A\tB")), "tab-size is not a presentation attribute");
    }

    #[test]
    fn length_tab_size_skips_stops_closer_than_half_ch() {
        // One monospace advance is about 12px here: a 48px stop places B at 52,
        // while a 16px stop is under 0.5ch past A, so B moves to the 32px stop.
        for (size, x) in [(48, 52), (16, 36)] {
            assert!(render(&text(&format!("white-space:pre;tab-size:{size}px"), "A\tB"))
                == render(&format!("<text x='4' y='30'>A</text><text x='{x}' y='30'>B</text>")), "{size}px");
        }
    }
}
