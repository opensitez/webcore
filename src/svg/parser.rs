//! Native SVG document parser.
//!
//! This parser intentionally starts with SVG document/tree concerns only. CSS
//! cascade, layout, and paint are separate phases in this module.

use super::animation::{SvgAnimationKind, parse_animation_element};
use super::tree::{SvgAttribute, SvgDocument, SvgNode};

/// Element nesting stops at the depth every pass shares
/// (`stack_guard::MAX_TREE_DEPTH`); the parse itself is iterative.
const MAX_ELEMENT_DEPTH: usize = crate::layout::stack_guard::MAX_TREE_DEPTH;
const MAX_ENTITY_DEPTH: usize = 32;
const MAX_ENTITY_DECLARATIONS: usize = 1024;
const MAX_ENTITY_EXPANSION_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgParseError {
    pub message: String,
    pub offset: usize,
}

pub fn parse_svg_document(input: &str) -> Result<SvgDocument, SvgParseError> {
    parse_svg_document_mode(input, false)
}

/// Inline `<svg>` in an HTML document is foreign content: the HTML parser
/// matches an end tag against the open elements by ASCII-lowercased name
/// (`</clippath>` closes `<clipPath>`), popping up to the match, and ignores
/// an end tag that matches none (HTML §13.2.6.5), where XML would reject it.
pub fn parse_inline_svg_document(input: &str) -> Result<SvgDocument, SvgParseError> {
    parse_svg_document_mode(input, true)
}

fn parse_svg_document_mode(input: &str, html: bool) -> Result<SvgDocument, SvgParseError> {
    let mut parser = Parser { input, pos: 0, entities: Default::default(),
        entity_budget: MAX_ENTITY_EXPANSION_BYTES, html, has_class_timeline: false };
    parser.skip_misc()?;
    let root = parser.parse_element()?;
    parser.skip_misc()?;
    Ok(SvgDocument { root, has_class_timeline: parser.has_class_timeline, timing_sample: Default::default(), target_id: None, external_documents: Default::default(), cors_gradient_documents: None, external_images: Default::default(), resource_base: None, image_document: false, image_fonts: None, link_source: None, text_lines: Default::default(), projected_text_geometry: None, current_view: None, quirks: false })
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    entities: std::collections::HashMap<&'a str, &'a str>,
    entity_budget: usize,
    html: bool,
    has_class_timeline: bool,
}

impl<'a> Parser<'a> {
    fn finalize_animation(&mut self, node: &mut SvgNode) {
        node.animation = parse_animation_element(node);
        self.has_class_timeline |= node.animation.as_ref().is_some_and(|animation| {
            animation.kind != SvgAnimationKind::AnimateMotion
                && animation.target_attribute.as_deref() == Some("class")
        });
    }

    fn parse_open_element(&mut self) -> Result<(SvgNode, bool, String), SvgParseError> {
        self.expect("<")?;
        if self.starts_with("/") {
            return Err(self.error("unexpected closing tag"));
        }
        let name = self.parse_name()?;
        let mut node = SvgNode::new(name);

        loop {
            self.skip_ws();
            if self.consume("/>") {
                self.finalize_animation(&mut node);
                return Ok((node, true, name.to_string()));
            }
            if self.consume(">") {
                break;
            }
            node.attributes.push(self.parse_attribute()?);
        }
        Ok((node, false, name.to_string()))
    }

    fn parse_element(&mut self) -> Result<SvgNode, SvgParseError> {
        let (root, closed, name) = self.parse_open_element()?;
        if closed {
            return Ok(root);
        }
        let mut stack = vec![(root, name)];
        // Open elements closed early by the depth bound, whose end tags are
        // still to come (see the `<` arm).
        let mut flattened: Vec<String> = Vec::new();
        loop {
            if self.pos >= self.input.len() {
                while let Some((mut node, _)) = stack.pop() {
                    self.finalize_animation(&mut node);
                    if let Some(parent) = stack.last_mut() {
                        parent.0.children.push(node);
                    } else {
                        return Ok(node);
                    }
                }
                unreachable!("SVG parser retains its open root");
            }
            if self.starts_with("</") {
                self.pos += 2;
                let close = self.parse_name()?;
                self.skip_ws();
                self.expect(">")?;
                if let Some(last) = flattened.last()
                    && (if self.html { last.eq_ignore_ascii_case(&close) } else { *last == close })
                {
                    flattened.pop();
                    continue;
                }
                if self.html {
                    // Pop the elements above the lowercased match into their
                    // parents; an end tag naming no open element is ignored.
                    let Some(depth) = stack.iter().rposition(|(_, name)| name.eq_ignore_ascii_case(&close)) else {
                        continue;
                    };
                    while stack.len() > depth + 1 {
                        let (mut node, _) = stack.pop().expect("above the match");
                        self.finalize_animation(&mut node);
                        stack.last_mut().expect("match stays open").0.children.push(node);
                    }
                }
                let (mut node, name) = stack.pop().expect("SVG parser retains its open root");
                let name = if self.html { close.to_string() } else { name };
                if close != name {
                    return Err(self.error(&format!(
                        "mismatched closing tag: expected </{}>, got </{}>",
                        name, close
                    )));
                }
                self.finalize_animation(&mut node);
                if let Some(parent) = stack.last_mut() {
                    parent.0.children.push(node);
                    continue;
                }
                return Ok(node);
            }
            if self.starts_with("<!--") {
                self.skip_comment()?;
                continue;
            }
            if self.starts_with("<!") && !self.starts_with("<![CDATA[") {
                self.skip_declaration()?;
                continue;
            }
            if self.starts_with("<![CDATA[") {
                stack.last_mut().unwrap().0.append_text(self.parse_cdata()?);
                continue;
            }
            if self.starts_with("<") {
                let (child, closed, name) = self.parse_open_element()?;
                // Past the shared tree-depth bound, a new element becomes a
                // sibling of the deepest open one instead of its child, as
                // the HTML parser does (Blink's 512 rule): nothing is dropped.
                if stack.len() >= MAX_ELEMENT_DEPTH {
                    let (mut deepest, deepest_name) = stack.pop().expect("depth bound > 1");
                    self.finalize_animation(&mut deepest);
                    stack.last_mut().expect("depth bound > 1").0.children.push(deepest);
                    flattened.push(deepest_name);
                }
                if closed {
                    stack.last_mut().unwrap().0.children.push(child);
                } else {
                    stack.push((child, name));
                }
                continue;
            }
            let text = self.parse_text();
            if !text.is_empty() {
                if text.contains('&') {
                    let decoded = self.decode_entities(text)?;
                    stack
                        .last_mut()
                        .unwrap()
                        .0
                        .append_text(&decoded);
                } else {
                    stack.last_mut().unwrap().0.append_text(text);
                }
            } else if self.pos < self.input.len() {
                let ch = self.peek_char().expect("pos checked");
                self.pos += ch.len_utf8();
            }
        }
    }

    fn parse_attribute(&mut self) -> Result<SvgAttribute, SvgParseError> {
        let raw_name = self.parse_name()?;
        self.skip_ws();
        // HTML tokenization permits attributes with an omitted value,
        // including on descendants of a foreign-content integration point.
        let value = if self.html && !self.starts_with("=") {
            ""
        } else {
            self.expect("=")?;
            self.skip_ws();
            self.parse_quoted_or_unquoted_value()?
        };
        let (namespace, name) = match raw_name.split_once(':') {
            Some((ns, local)) => (Some(ns.to_string()), local.to_string()),
            None => (None, raw_name.to_string()),
        };
        Ok(SvgAttribute {
            namespace,
            name,
            value: self.decode_entities(value)?,
        })
    }

    fn parse_quoted_or_unquoted_value(&mut self) -> Result<&'a str, SvgParseError> {
        let Some(ch) = self.peek_char() else {
            return Err(self.error("expected attribute value"));
        };
        if ch == '"' || ch == '\'' {
            self.pos += ch.len_utf8();
            let start = self.pos;
            while let Some(next) = self.peek_char() {
                if next == ch {
                    let out = &self.input[start..self.pos];
                    self.pos += ch.len_utf8();
                    return Ok(out);
                }
                self.pos += next.len_utf8();
            }
            return Err(self.error("unterminated quoted attribute value"));
        }

        let start = self.pos;
        while let Some(next) = self.peek_char() {
            if next.is_whitespace() || next == '>' || next == '/' {
                break;
            }
            self.pos += next.len_utf8();
        }
        if self.pos == start {
            Err(self.error("expected attribute value"))
        } else {
            Ok(&self.input[start..self.pos])
        }
    }

    fn parse_name(&mut self) -> Result<&'a str, SvgParseError> {
        let start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch.is_ascii_alphanumeric() || matches!(ch, ':' | '_' | '-' | '.') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            Err(self.error("expected name"))
        } else {
            Ok(&self.input[start..self.pos])
        }
    }

    fn parse_text(&mut self) -> &'a str {
        let start = self.pos;
        while self.pos < self.input.len() && !self.starts_with("<") {
            let ch = self.peek_char().expect("pos checked");
            self.pos += ch.len_utf8();
        }
        &self.input[start..self.pos]
    }

    fn parse_cdata(&mut self) -> Result<&'a str, SvgParseError> {
        self.expect("<![CDATA[")?;
        let start = self.pos;
        let Some(end_rel) = self.input[self.pos..].find("]]>") else {
            return Err(self.error("unterminated CDATA section"));
        };
        let end = self.pos + end_rel;
        self.pos = end + 3;
        Ok(&self.input[start..end])
    }

    fn skip_misc(&mut self) -> Result<(), SvgParseError> {
        loop {
            self.skip_ws();
            if self.starts_with("<?") {
                let Some(end_rel) = self.input[self.pos..].find("?>") else {
                    return Err(self.error("unterminated processing instruction"));
                };
                self.pos += end_rel + 2;
                continue;
            }
            if self.starts_with("<!--") {
                self.skip_comment()?;
                continue;
            }
            if self.starts_with("<!") {
                self.skip_declaration()?;
                continue;
            }
            break;
        }
        Ok(())
    }

    fn skip_comment(&mut self) -> Result<(), SvgParseError> {
        self.expect("<!--")?;
        let Some(end_rel) = self.input[self.pos..].find("-->") else {
            return Err(self.error("unterminated comment"));
        };
        self.pos += end_rel + 3;
        Ok(())
    }

    fn skip_declaration(&mut self) -> Result<(), SvgParseError> {
        let doctype = self.starts_with("<!DOCTYPE");
        self.expect("<!")?;
        let mut quote: Option<char> = None;
        let mut bracket_depth = 0usize;
        while let Some(ch) = self.peek_char() {
            if quote.is_none() && doctype && bracket_depth > 0 {
                if self.starts_with("<!--") {
                    self.skip_comment()?;
                    continue;
                }
                if self.starts_with("<!ENTITY") {
                    self.parse_entity_declaration()?;
                    continue;
                }
            }
            self.pos += ch.len_utf8();
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
                continue;
            }
            match ch {
                '"' | '\'' => quote = Some(ch),
                '[' => bracket_depth += 1,
                ']' => bracket_depth = bracket_depth.saturating_sub(1),
                '>' if bracket_depth == 0 => return Ok(()),
                _ => {}
            }
        }
        Err(self.error("unterminated declaration"))
    }

    fn parse_entity_declaration(&mut self) -> Result<(), SvgParseError> {
        let start = self.pos;
        self.expect("<!ENTITY")?;
        if !self.peek_char().is_some_and(char::is_whitespace) {
            return Err(self.error("expected whitespace after ENTITY"));
        }
        self.skip_ws();
        // External and parameter entities never initiate resource requests.
        if self.starts_with("%") {
            self.pos = start;
            return self.skip_declaration();
        }
        let name = self.parse_name()?;
        self.skip_ws();
        if !matches!(self.peek_char(), Some('\'' | '"')) {
            self.pos = start;
            return self.skip_declaration();
        }
        let value = self.parse_quoted_or_unquoted_value()?;
        self.skip_ws();
        self.expect(">")?;
        if self.entities.len() >= MAX_ENTITY_DECLARATIONS && !self.entities.contains_key(name) {
            return Err(self.error("SVG entity declaration limit exceeded"));
        }
        // XML uses the first declaration of a general entity.
        self.entities.entry(name).or_insert(value);
        Ok(())
    }

    fn decode_entities(&mut self, value: &str) -> Result<String, SvgParseError> {
        if self.entities.is_empty() {
            return Ok(decode_xml_entities(value));
        }
        let mut output = String::with_capacity(value.len());
        expand_internal_entities(value, &self.entities, &mut output, &mut self.entity_budget, 0)
            .map_err(|message| self.error(message))?;
        Ok(output)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek_char() {
            if !ch.is_whitespace() {
                break;
            }
            self.pos += ch.len_utf8();
        }
    }

    fn consume(&mut self, expected: &str) -> bool {
        if self.starts_with(expected) {
            self.pos += expected.len();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &str) -> Result<(), SvgParseError> {
        if self.consume(expected) {
            Ok(())
        } else {
            Err(self.error(&format!("expected `{}`", expected)))
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        self.input[self.pos..].starts_with(s)
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn error(&self, message: &str) -> SvgParseError {
        SvgParseError {
            message: message.to_string(),
            offset: self.pos,
        }
    }
}

fn expand_internal_entities(
    value: &str,
    entities: &std::collections::HashMap<&str, &str>,
    output: &mut String,
    budget: &mut usize,
    depth: usize,
) -> Result<(), &'static str> {
    if depth > MAX_ENTITY_DEPTH {
        return Err("SVG entity recursion limit exceeded");
    }
    let append = |output: &mut String, budget: &mut usize, text: &str| {
        if depth > 0 {
            *budget = budget.checked_sub(text.len()).ok_or("SVG entity expansion limit exceeded")?;
        }
        output.push_str(text);
        Ok(())
    };
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        append(output, budget, &rest[..amp])?;
        rest = &rest[amp..];
        let Some(semi) = rest.find(';') else { break; };
        let name = &rest[1..semi];
        // Predefined and numeric references are handled by the same XML decoder
        // as ordinary attributes; only declared general references recurse.
        if !matches!(name, "lt" | "gt" | "quot" | "apos" | "amp")
            && !name.starts_with('#') && let Some(replacement) = entities.get(name) {
            expand_internal_entities(replacement, entities, output, budget, depth + 1)?;
        } else {
            append(output, budget, &decode_xml_entities(&rest[..=semi]))?;
        }
        rest = &rest[semi + 1..];
    }
    append(output, budget, rest)
}

fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest.find(';') else {
            out.push_str(rest);
            return out;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "amp" => Some('&'),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
        } else {
            out.push_str(&rest[..=semi]);
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::super::tree::{SvgContent, SvgTextRun};
    use super::*;
    use crate::svg::{
        SvgAdditiveMode, SvgAnimateTransformType, SvgAnimationFillMode, SvgAnimationKind,
        SvgAnimationTime, SvgCalcMode, SvgElementKind, SvgRepeatCount,
    };

    #[test]
    fn internal_entities_supply_svg_styles_and_nested_text() {
        let doc = parse_svg_document(r##"<!DOCTYPE svg PUBLIC "unused" "https://invalid.example/svg.dtd" [
            <!ENTITY shade "fill:url(#paint);">
            <!ENTITY style "&shade;opacity:.5;">
            <!ENTITY caption "A &amp; B &#x00e9;">
            <!ENTITY style "fill:red;">
            <!-- <!ENTITY ignored "not a declaration"> -->
        ]><svg><path style="&style;"/><text>&caption;</text></svg>"##).unwrap();
        assert_eq!(doc.root.children[0].attributes[0].value, "fill:url(#paint);opacity:.5;");
        assert_eq!(doc.root.children[1].text, "A & B é");
    }

    #[test]
    fn internal_entity_expansion_is_bounded_and_external_entities_are_not_loaded() {
        assert!(parse_svg_document(r#"<!DOCTYPE svg [<!ENTITY a "&b;"><!ENTITY b "&a;">]><svg fill="&a;"/>"#).is_err());
        let doc = parse_svg_document(r#"<!DOCTYPE svg [<!ENTITY external SYSTEM "file:///private/secret"><!ENTITY % p SYSTEM "https://invalid.example/">]><svg fill="&external;"/>"#).unwrap();
        assert_eq!(doc.root.attributes[0].value, "&external;");
        let mut entities = std::collections::HashMap::new();
        entities.insert("a", "123456");
        let mut budget = 5;
        assert!(expand_internal_entities("&a;", &entities, &mut String::new(), &mut budget, 0).is_err());
    }

    #[test]
    fn entity_backed_gradient_style_paints_like_explicit_svg_style() {
        let document = r##"<!DOCTYPE svg [<!ENTITY paint "fill:url(#gradient);opacity:.5;">]>
            <svg viewBox="0 0 20 20"><defs><linearGradient id="gradient">
            <stop stop-color="red"/><stop offset="1" stop-color="blue"/>
            </linearGradient></defs><path style="&paint;" d="M0 0H20V20H0Z"/></svg>"##;
        let explicit = document.replace("style=\"&paint;\"", "style=\"fill:url(#gradient);opacity:.5;\"");
        for size in [20, 40] {
            let actual = crate::svg::rasterize_svg_to_rgba(document, size, size).unwrap();
            let expected = crate::svg::rasterize_svg_to_rgba(&explicit, size, size).unwrap();
            assert_eq!(actual, expected);
            assert!(actual.chunks_exact(4).any(|pixel| pixel[0] != pixel[2] && pixel[3] > 0));
        }
    }

    #[test]
    fn direct_text_stays_ordered_between_multiple_element_children() {
        let doc =
            parse_svg_document("<svg><text>A<tspan>B</tspan>C<textPath>D</textPath>E</text></svg>")
                .unwrap();
        let node = &doc.root.children[0];
        assert_eq!(node.text, "ACE");
        assert_eq!(node.children.len(), 2);
        assert_eq!(
            node.text_runs,
            vec![
                SvgTextRun {
                    range: 0..1,
                    before_child: 0
                },
                SvgTextRun {
                    range: 1..2,
                    before_child: 1
                },
                SvgTextRun {
                    range: 2..3,
                    before_child: 2
                },
            ]
        );
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("A"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("C"),
                SvgContent::Element(1, &node.children[1]),
                SvgContent::Text("E"),
            ]
        );
        assert_eq!(
            node.children[0].content().collect::<Vec<_>>(),
            vec![SvgContent::Text("B")]
        );
        assert_eq!(
            node.children[1].content().collect::<Vec<_>>(),
            vec![SvgContent::Text("D")]
        );
    }

    #[test]
    fn unicode_entities_and_cdata_keep_utf8_ranges_and_order() {
        let doc = parse_svg_document(
            "<svg><text>\u{e9}&#x1F642;<![CDATA[&\u{3bb}]]><tspan>\u{65e5}</tspan>&amp;\u{7d42}<![CDATA[<]]></text></svg>",
        ).unwrap();
        let node = &doc.root.children[0];
        let leading = "\u{e9}\u{1f642}&\u{3bb}";
        let trailing = "&\u{7d42}<";
        assert_eq!(node.text, format!("{leading}{trailing}"));
        assert_eq!(
            node.text_runs,
            vec![
                SvgTextRun {
                    range: 0..leading.len(),
                    before_child: 0
                },
                SvgTextRun {
                    range: leading.len()..node.text.len(),
                    before_child: 1
                },
            ]
        );
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text(leading),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text(trailing),
            ]
        );
        assert_eq!(node.children[0].text, "\u{65e5}");
        for run in &node.text_runs {
            assert!(node.text.is_char_boundary(run.range.start));
            assert!(node.text.is_char_boundary(run.range.end));
        }
    }

    #[test]
    fn comments_and_cdata_merge_without_creating_element_indices() {
        let doc = parse_svg_document(
            "<svg><text>a<!-- ignored --><![CDATA[b]]>&#99;<tspan/>d<!-- ignored --><![CDATA[e]]>f</text></svg>",
        ).unwrap();
        let node = &doc.root.children[0];
        assert_eq!(node.text, "abcdef");
        assert_eq!(node.children.len(), 1);
        assert_eq!(
            node.text_runs,
            vec![
                SvgTextRun {
                    range: 0..3,
                    before_child: 0
                },
                SvgTextRun {
                    range: 3..6,
                    before_child: 1
                },
            ]
        );
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("abc"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("def"),
            ]
        );
    }

    #[test]
    fn self_closing_children_keep_element_only_indices_without_leading_text() {
        let doc =
            parse_svg_document("<svg><text><tspan/>first<tspan/>second<tspan/>third</text></svg>")
                .unwrap();
        let node = &doc.root.children[0];
        assert_eq!(node.text, "firstsecondthird");
        assert_eq!(node.children.len(), 3);
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("first"),
                SvgContent::Element(1, &node.children[1]),
                SvgContent::Text("second"),
                SvgContent::Element(2, &node.children[2]),
                SvgContent::Text("third"),
            ]
        );
    }

    #[test]
    fn eof_completion_preserves_mixed_content() {
        let doc = parse_svg_document("<svg><text>a<tspan>b</tspan>c").unwrap();
        let node = &doc.root.children[0];
        assert_eq!(node.text, "ac");
        assert_eq!(
            node.content().collect::<Vec<_>>(),
            vec![
                SvgContent::Text("a"),
                SvgContent::Element(0, &node.children[0]),
                SvgContent::Text("c"),
            ]
        );
    }

    #[test]
    fn parses_nested_svg_elements() {
        let doc = parse_svg_document(
            r#"<svg viewBox="0 0 10 10"><g id="a"><rect width="10" height="10"/></g></svg>"#,
        )
        .unwrap();
        assert_eq!(doc.root.kind, SvgElementKind::Svg);
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Group);
        assert_eq!(doc.root.children[0].children[0].kind, SvgElementKind::Rect);
    }

    #[test]
    fn preserves_namespaced_attributes() {
        let doc = parse_svg_document(r##"<svg><use xlink:href="#icon" href="#fallback"/></svg>"##)
            .unwrap();
        let attrs = &doc.root.children[0].attributes;
        assert_eq!(attrs[0].namespace.as_deref(), Some("xlink"));
        assert_eq!(attrs[0].name, "href");
        assert_eq!(attrs[0].value, "#icon");
        assert_eq!(attrs[1].namespace, None);
        assert_eq!(attrs[1].name, "href");
    }

    #[test]
    fn parses_switch_and_view_as_typed_elements() {
        let doc =
            parse_svg_document(r#"<svg><switch><view id="v"/><cursor id="c"/><rect width="1" height="1"/></switch></svg>"#)
                .unwrap();
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Switch);
        assert_eq!(doc.root.children[0].children[0].kind, SvgElementKind::View);
        assert_eq!(
            doc.root.children[0].children[1].kind,
            SvgElementKind::Cursor
        );
    }

    #[test]
    fn parses_foreign_object_as_typed_element() {
        let doc = parse_svg_document(
            r#"<svg><foreignObject width="10" height="10"><div>HTML</div></foreignObject></svg>"#,
        )
        .unwrap();
        assert_eq!(doc.root.children[0].kind, SvgElementKind::ForeignObject);
        assert_eq!(
            doc.root.children[0].children[0].kind,
            SvgElementKind::Unknown("div".to_string())
        );
    }

    #[test]
    fn inline_svg_accepts_html_attributes_with_omitted_values() {
        let source = r#"<svg focusable><foreignObject width="10" height="10">
            <video autoplay id="v" src="/media/test.webm" loop></video>
        </foreignObject><rect width="3" height="4"/></svg>"#;
        let doc = parse_inline_svg_document(source).unwrap();
        assert_eq!(doc.root.attr("focusable"), Some(""));
        let video = &doc.root.children[0].children[0];
        assert_eq!(video.kind, SvgElementKind::Unknown("video".to_string()));
        assert_eq!(video.attr("autoplay"), Some(""));
        assert_eq!(video.attr("id"), Some("v"));
        assert_eq!(video.attr("src"), Some("/media/test.webm"));
        assert_eq!(video.attr("loop"), Some(""));
        assert_eq!(doc.root.children[1].kind, SvgElementKind::Rect);

        let xml = r#"<svg><foreignObject><video autoplay></video></foreignObject></svg>"#;
        assert!(parse_svg_document(xml).is_err());
    }

    #[test]
    fn parses_metadata_and_anchor_as_typed_elements() {
        let doc = parse_svg_document(
            r##"<svg><title>Name</title><desc>Desc</desc><metadata>m</metadata><a href="#x"><rect/></a></svg>"##,
        )
        .unwrap();
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Title);
        assert_eq!(doc.root.children[1].kind, SvgElementKind::Desc);
        assert_eq!(doc.root.children[2].kind, SvgElementKind::Metadata);
        assert_eq!(doc.root.children[3].kind, SvgElementKind::Anchor);
    }

    #[test]
    fn parses_filter_primitives_as_typed_elements() {
        let doc = parse_svg_document(
            r#"<svg><filter><feGaussianBlur/><feOffset/><feComponentTransfer><feFuncA/></feComponentTransfer><feMerge><feMergeNode/></feMerge></filter></svg>"#,
        )
        .unwrap();
        let filter = &doc.root.children[0];
        assert_eq!(filter.kind, SvgElementKind::Filter);
        assert_eq!(filter.children[0].kind, SvgElementKind::FeGaussianBlur);
        assert_eq!(filter.children[1].kind, SvgElementKind::FeOffset);
        assert_eq!(filter.children[2].kind, SvgElementKind::FeComponentTransfer);
        assert_eq!(filter.children[2].children[0].kind, SvgElementKind::FeFuncA);
        assert_eq!(filter.children[3].kind, SvgElementKind::FeMerge);
        assert_eq!(
            filter.children[3].children[0].kind,
            SvgElementKind::FeMergeNode
        );
    }

    #[test]
    fn parses_animation_elements_as_typed_metadata() {
        let doc = parse_svg_document(
            r##"<svg>
                <rect id="r" width="10" height="10">
                  <animate attributeName="fill" from="red" to="blue" dur="750ms" begin="click;2s" repeatCount="3" fill="freeze" calcMode="discrete"/>
                  <animateTransform attributeName="transform" type="rotate" values="0;90;180" keyTimes="0;0.5;1" additive="sum"/>
                </rect>
                <animateMotion xlink:href="#r" path="M0 0L10 0" rotate="auto"/>
                <set attributeName="visibility" to="hidden" begin="indefinite"/>
            </svg>"##,
        )
        .unwrap();

        let animate = doc.root.children[0].children[0]
            .animation
            .as_ref()
            .expect("animate metadata");
        assert_eq!(animate.kind, SvgAnimationKind::Animate);
        assert_eq!(animate.target_attribute.as_deref(), Some("fill"));
        assert_eq!(animate.values.from.as_deref(), Some("red"));
        assert_eq!(animate.values.to.as_deref(), Some("blue"));
        assert_eq!(animate.dur, Some(SvgAnimationTime::Seconds(0.75)));
        assert_eq!(
            animate.begin,
            vec![
                SvgAnimationTime::Event {
                    event: "click".to_string(),
                    offset: 0.0
                },
                SvgAnimationTime::Seconds(2.0)
            ]
        );
        assert_eq!(animate.repeat_count, SvgRepeatCount::Count(3.0));
        assert_eq!(animate.fill_mode, SvgAnimationFillMode::Freeze);
        assert_eq!(animate.calc_mode, SvgCalcMode::Discrete);

        let transform = doc.root.children[0].children[1]
            .animation
            .as_ref()
            .expect("animateTransform metadata");
        assert_eq!(transform.kind, SvgAnimationKind::AnimateTransform);
        assert_eq!(
            transform.transform_type,
            Some(SvgAnimateTransformType::Rotate)
        );
        assert_eq!(transform.values.values, vec!["0", "90", "180"]);
        assert_eq!(transform.key_times, vec![0.0, 0.5, 1.0]);
        assert_eq!(transform.additive, SvgAdditiveMode::Sum);

        let motion = doc.root.children[1]
            .animation
            .as_ref()
            .expect("animateMotion metadata");
        assert_eq!(motion.kind, SvgAnimationKind::AnimateMotion);
        assert_eq!(motion.href.as_deref(), Some("#r"));
        assert_eq!(motion.path.as_deref(), Some("M0 0L10 0"));

        let set = doc.root.children[2]
            .animation
            .as_ref()
            .expect("set metadata");
        assert_eq!(set.kind, SvgAnimationKind::Set);
        assert_eq!(set.begin, vec![SvgAnimationTime::Indefinite]);
    }

    #[test]
    fn skips_comments_and_preserves_cdata_text() {
        let doc = parse_svg_document(
            "<svg><!-- hidden --><style><![CDATA[path{fill:red}]]></style></svg>",
        )
        .unwrap();
        assert_eq!(doc.root.children.len(), 1);
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Style);
        assert_eq!(doc.root.children[0].text, "path{fill:red}");
    }

    #[test]
    fn skips_doctype_and_child_declarations() {
        let doc = parse_svg_document(
            r#"<?xml version="1.0"?>
               <!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [
                 <!ENTITY local "ignored">
               ]>
               <svg><!ENTITY child "ignored"><text>&#x41;&#66;&amp;</text></svg>"#,
        )
        .unwrap();
        assert_eq!(doc.root.kind, SvgElementKind::Svg);
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Text);
        assert_eq!(doc.root.children[0].text, "AB&");
    }

    #[test]
    fn reports_mismatched_closing_tag() {
        let err = parse_svg_document("<svg><g></svg>").unwrap_err();
        assert!(err.message.contains("mismatched closing tag"));
    }

    #[test]
    fn bounds_nested_elements_before_recursive_stack_exhaustion() {
        let at_limit = format!(
            "{}{}",
            "<g>".repeat(MAX_ELEMENT_DEPTH),
            "</g>".repeat(MAX_ELEMENT_DEPTH)
        );
        assert!(parse_svg_document(&at_limit).is_ok());
        fn depth_and_count(node: &SvgNode) -> (usize, usize) {
            node.children.iter().map(depth_and_count)
                .fold((1, 1), |(depth, count), (d, c)| (depth.max(d + 1), count + c))
        }
        for closed in [false, true] {
            let mut excessive = "<g>".repeat(20_000);
            if closed {
                excessive.push_str(&"</g>".repeat(20_000));
            }
            let doc = parse_svg_document(&excessive).expect("deep nesting is flattened, not an error");
            assert_eq!(depth_and_count(&doc.root), (MAX_ELEMENT_DEPTH, 20_000));
        }
        // MAX_TREE_DEPTH + 10: the ten extra levels and the innermost rect
        // become siblings at the bound; the closing tags still balance, so
        // the trailing circle lands back in the root.
        let extra = MAX_ELEMENT_DEPTH + 10;
        let source = format!("<svg>{}<rect id='leaf' width='1' height='1'/>{}<circle id='after' r='1'/></svg>",
            "<g>".repeat(extra - 1), "</g>".repeat(extra - 1));
        let doc = parse_svg_document(&source).expect("past the bound");
        assert_eq!(depth_and_count(&doc.root), (MAX_ELEMENT_DEPTH, extra + 2));
        assert_eq!(doc.root.children.last().and_then(|node| node.attr("id")), Some("after"));
        assert!(parse_svg_document("<svg><rect width='1' height='1'/></svg>").is_ok());
    }

    #[test]
    fn tolerates_unclosed_svg_at_eof() {
        let doc = parse_svg_document(r#"<svg viewBox="0 0 10 10"><path d="M0 0L10 10">"#)
            .expect("unclosed inline svg should not hang");
        assert_eq!(doc.root.kind, SvgElementKind::Svg);
        assert_eq!(doc.root.children[0].kind, SvgElementKind::Path);
    }
}
