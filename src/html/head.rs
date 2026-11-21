//! `<head>` content — title, base, meta, link, style, script.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;

// ─── Head content parser ─────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub(crate) enum HeadMode { Head, Noscript }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadAction {
    Process, Ignore, EndNoscript, LeaveNoscript, EndHead, LeaveHead,
}

pub(crate) fn html_space_prefix(text: &str) -> usize {
    text.bytes().take_while(|byte| matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')).count()
}

/// After leaving head, the in-body rule treats </br> as a br start tag.
pub(crate) fn reprocess_head_br(token: &mut Token) {
    if matches!(token, Token::CloseTag { tag } if tag == "br") {
        *token = Token::OpenTag { tag: "br".into(), attrs: Default::default(), self_closing: true };
    }
}

/// Reprocessing changes the insertion mode, never consumes/discovers the token.
pub(crate) fn head_action(mode: HeadMode, token: &Token) -> HeadAction {
    use HeadAction::*;
    match (mode, token) {
        (_, Token::Doctype(_)) => Ignore,
        (_, Token::Comment(_)) => Process,
        (_, Token::Text(text)) if html_space_prefix(text) == text.len() => Process,
        (HeadMode::Noscript, Token::CloseTag { tag }) if tag == "noscript" => EndNoscript,
        (HeadMode::Noscript, Token::OpenTag { tag, .. }) if tag == "head" || tag == "noscript" => Ignore,
        (HeadMode::Noscript, Token::OpenTag { tag, .. })
            if matches!(tag.as_str(), "html" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style") => Process,
        (HeadMode::Noscript, Token::CloseTag { tag }) if tag != "br" => Ignore,
        (HeadMode::Noscript, _) => LeaveNoscript,
        (HeadMode::Head, Token::CloseTag { tag }) if tag == "head" => EndHead,
        (HeadMode::Head, Token::CloseTag { tag }) if !matches!(tag.as_str(), "body" | "html" | "br") => Ignore,
        (HeadMode::Head, Token::OpenTag { tag, .. }) if tag == "head" => Ignore,
        (HeadMode::Head, Token::OpenTag { tag, .. })
            if tag == "html" || is_head_content_tag(tag) => Process,
        _ => LeaveHead,
    }
}

fn take_head_space(parser: &mut HtmlParser) -> Option<WebCore> {
    let Token::Text(text) = parser.tokens.get(parser.pos)? else { return None; };
    let prefix = html_space_prefix(text);
    if prefix == 0 { return None; }
    let space = text[..prefix].to_owned();
    if prefix == text.len() { parser.pos += 1; }
    else { parser.tokens[parser.pos] = Token::Text(text[prefix..].to_owned()); }
    let mut node = parser.new_box("#text");
    node.text = space;
    Some(node)
}

pub(crate) fn parse_head_content(parser: &mut HtmlParser) {
    loop {
        if let Some(space) = take_head_space(parser) {
            parser.head_children.push(space);
            continue;
        }
        let Some(token) = parser.tokens.get(parser.pos).cloned() else { break; };
        match head_action(HeadMode::Head, &token) {
            HeadAction::LeaveHead => {
                reprocess_head_br(&mut parser.tokens[parser.pos]);
                break;
            }
            HeadAction::EndHead => { parser.pos += 1; break; }
            HeadAction::Ignore => { parser.pos += 1; }
            _ => {
                parser.pos += 1;
                match token {
                    Token::OpenTag { tag, attrs, self_closing } => {
                        handle_head_tag(parser, &tag, attrs, self_closing);
                    }
                    Token::Comment(text) => {
                        let mut node = parser.new_box("#comment"); node.text = text;
                        parser.head_children.push(node);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn parse_head_noscript(parser: &mut HtmlParser, attrs: crate::dom::attrs::AttrMap) {
    parser.fire_hook("noscript", &attrs);
    let mut node = parser.new_box("noscript");
    node.attributes = attrs;
    if parser.legacy_raw_noscript {
        let content = parser.collect_raw_text_until("noscript");
        if parser.on_script.as_mut().is_some_and(|callback| callback("noscript", &node.attributes, &content)) {
            node.text = content;
            node.parser_suppressed = true;
            apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
            super::tokenizer::raw_text_into_child(&mut node, || parser.new_box("#text"));
            parser.head_children.push(node);
            return;
        }
        // Only the explicit raw-callback API buffers/re-tokenizes fallback.
        // Splice once so the same cursor reprocesses any token that exits head.
        let mut fallback = tokenize(&content);
        fallback.push(Token::CloseTag { tag: "noscript".into() });
        drop(parser.tokens.splice(parser.pos..parser.pos, fallback));
    }
    loop {
        if let Some(space) = take_head_space(parser) {
            node.children.push(space);
            continue;
        }
        let Some(token) = parser.tokens.get(parser.pos).cloned() else { break; };
        match head_action(HeadMode::Noscript, &token) {
            HeadAction::LeaveNoscript => {
                reprocess_head_br(&mut parser.tokens[parser.pos]);
                break;
            }
            HeadAction::EndNoscript => { parser.pos += 1; break; }
            HeadAction::Ignore => { parser.pos += 1; }
            _ => {
                parser.pos += 1;
                match token {
                    Token::OpenTag { tag, attrs, self_closing } => {
                        let start = parser.head_children.len();
                        handle_head_tag(parser, &tag, attrs, self_closing);
                        node.children.extend(parser.head_children.drain(start..));
                    }
                    Token::Comment(text) => {
                        let mut child = parser.new_box("#comment"); child.text = text;
                        node.children.push(child);
                    }
                    _ => {}
                }
            }
        }
    }
    parser.head_children.push(node);
}

/// Is this a tag the "in head" insertion mode owns?
///
/// Used both inside an explicit `<head>` and by the implied-head path — a
/// document that opens with a bare `<style>` and never writes `<head>` still
/// puts that style in the head, which is where `document.head.children` and
/// every browser expect to find it.
pub(crate) fn is_head_content_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "noscript" | "style" | "title" | "link" | "meta" | "base" | "template"
            | "basefont" | "bgsound" | "noframes"
    )
}

/// Process one "in head" start tag. Returns false if `tag` is not head content.
pub(crate) fn handle_head_tag(
    parser: &mut HtmlParser,
    tag: &str,
    attrs: crate::dom::attrs::AttrMap,
    self_closing: bool,
) -> bool {
    match tag {
        "html" => { parser.merge_document_attributes("html", &attrs); }
        "noscript" => parse_head_noscript(parser, attrs),
        "script" => {
            let content = if !self_closing {
                parser.collect_raw_text_until(tag)
            } else {
                String::new()
            };
            if let Some(callback) = parser.on_script.as_mut() {
                callback(tag, &attrs, &content);
            }
            // The script element stays in the head (HTML §13.2.6.4.4).
            // Its default display comes from the UA stylesheet.
            parser.push_head_node(tag, attrs, content);
        }
        "basefont" | "bgsound" => parser.push_head_node(tag, attrs, String::new()),
        "noframes" => {
            let content = parser.collect_raw_text_until("noframes");
            parser.push_head_node(tag, attrs, content);
        }
        "style" => {
            parser.fire_hook(tag, &attrs);
            let css = parser.collect_raw_text_until("style");
            let media = attrs.get("media").cloned().unwrap_or_default();
            if crate::css::evaluate_media(&media, 0.0, 0.0) {
                parser.add_inline_stylesheet(&css);
            }
            parser
                .document_stylesheets
                .push(DocumentStylesheet::Inline {
                    css: css.clone().into(),
                    media,
                });
            parser.push_head_node("style", attrs, css);
        }
        "title" => {
            parser.fire_hook(tag, &attrs);
            let text = parser.collect_raw_text_until("title");
            parser.title = text.trim().to_string();
            parser.push_head_node("title", attrs, text);
        }
        "link" => {
            let rel = attrs.get("rel").map(|s| s.as_str()).unwrap_or("");
            let media = attrs.get("media").map(|s| s.as_str()).unwrap_or("");
            let disabled = attrs.contains_key("disabled");
            let onload = attrs.get("onload").map(|s| s.as_str()).unwrap_or("");
            let is_async_screen =
                onload.contains("media") && (onload.contains("all") || onload.contains("screen"));
            let is_print_only = media.eq_ignore_ascii_case("print") && !is_async_screen;
            // Don't fire hook for print-only stylesheets — they
            // shouldn't be fetched/applied in screen rendering.
            if !(rel.eq_ignore_ascii_case("stylesheet") && (is_print_only || disabled)) {
                parser.fire_hook(tag, &attrs);
            }
            let href = attrs.get("href").cloned().unwrap_or_default();
            let effective_media = if is_async_screen { "all" } else { media };
            let media_owned = effective_media.to_string();
            let want_sheet =
                rel.eq_ignore_ascii_case("stylesheet") && !disabled && !href.is_empty();
            parser.push_head_node("link", attrs, String::new());
            if want_sheet {
                parser
                    .linked_stylesheets
                    .push((href.clone(), media_owned.clone()));
                parser
                    .document_stylesheets
                    .push(DocumentStylesheet::Linked {
                        href,
                        media: media_owned,
                    });
            }
        }
        "meta" => {
            parser.fire_hook(tag, &attrs);
            if let (Some(equiv), Some(content)) = (attrs.get("http-equiv"), attrs.get("content"))
                && equiv.eq_ignore_ascii_case("content-language")
                && let Some(language) = crate::html::content_language_pragma(content)
            {
                parser.pragma_default_language = Some(language);
            }
            if parser.meta_color_scheme.is_none() {
                if let (Some(name), Some(content)) = (attrs.get("name"), attrs.get("content")) {
                    if name.trim().eq_ignore_ascii_case("color-scheme") {
                        parser.meta_color_scheme = parse_meta_color_scheme(content);
                    }
                }
            }
            parser.push_head_node(tag, attrs, String::new());
        }
        "base" => {
            if !parser.base_href_seen && let Some(href) = attrs.get("href") {
                parser.base_href_seen = true;
                parser.base_url = resolve_document_base(href, &parser.base_url);
                if let Some(observer) = &parser.base_url_observer {
                    observer.borrow_mut().clone_from(&parser.base_url);
                }
            }
            parser.fire_hook(tag, &attrs);
            parser.push_head_node(tag, attrs, String::new());
        }
        "template" => {
            parser.fire_hook(tag, &attrs);
            // The content is parsed and KEPT. `<template>` is head content, and
            // its children are a staged fragment — skipping the subtree the way
            // an unknown head tag is skipped threw the fragment away and let its
            // contents leak into the body.
            let mut node = parser.new_box("template");
            node.attributes = attrs;
            apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
            if !self_closing {
                let mut children = Vec::new();
                let mut ol = 0i32;
                parser.parse_children_into("template", &mut children, &mut ol);
                node.children = children;
            }
            // `<head>` cannot host a shadow root, so this is always an
            // ordinary template: its children are its content.
            let siblings = std::mem::take(&mut parser.head_children);
            parser.finish_element(&mut node, Some(("head", &crate::types::Namespace::Html, &siblings)));
            parser.head_children = siblings;
            parser.head_children.push(node);
        }
        _ => return false,
    }
    true
}

pub(crate) fn resolve_document_base(href: &str, fallback: &str) -> String {
    let base = reqwest::Url::parse(fallback).ok();
    let resolved = base.as_ref().map_or_else(
        || reqwest::Url::parse(href),
        |base| base.join(href),
    );
    if let Ok(url) = resolved {
        if !matches!(url.scheme(), "data" | "javascript") {
            return url.to_string();
        }
    } else if base.is_none() && !href.contains(':') {
        return crate::html::resolve_url(href, fallback);
    }
    fallback.to_string()
}

pub(crate) fn parse_meta_color_scheme(content: &str) -> Option<String> {
    let tokens: Vec<String> = content
        .split_ascii_whitespace()
        .map(|token| token.to_ascii_lowercase())
        .collect();
    match tokens.as_slice() {
        [one] if matches!(one.as_str(), "normal" | "light" | "dark") => Some(one.clone()),
        [first, second]
            if matches!(first.as_str(), "light" | "dark")
                && matches!(second.as_str(), "light" | "dark")
                && first != second =>
        {
            Some(format!("{first} {second}"))
        }
        [only, scheme] if only == "only" && matches!(scheme.as_str(), "light" | "dark") => {
            Some(format!("only {scheme}"))
        }
        _ => None,
    }
}
