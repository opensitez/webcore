//! Streaming HTML Parser — parses HTML in chunks as data arrives from the network.
//!
//! Instead of waiting for the full document, the parser processes chunks of HTML
//! bytes as they arrive. After each chunk, it produces DOM mutations that can be
//! applied incrementally. This enables:
//! - First paint within ~100ms of first byte
//! - Progressive rendering as content loads
//! - Background resource discovery (CSS, images, fonts)
//!
//! # Usage
//! ```ignore
//! let mut parser = StreamingParser::new("https://example.com");
//!
//! // As network data arrives:
//! while let Some(chunk) = network.read_chunk().await {
//!     let mutations = parser.feed(&chunk);
//!     for mutation in mutations {
//!         doc.apply_mutation(mutation);
//!     }
//!     if parser.can_paint() {
//!         engine.layout(&mut doc, viewport_w);
//!         renderer.render(&mut doc, &mut pixmap, scale);
//!     }
//! }
//!
//! // Finalize
//! let final_mutations = parser.finish();
//! ```

use crate::dom::attrs::AttrMap;

/// A DOM mutation produced by the streaming parser.
#[derive(Clone, Debug)]
pub enum DomMutation {
    /// Rendering mode selected by the initial insertion mode, before content.
    SetDocumentMode {
        doctype: Option<crate::html::doctype::Doctype>,
    },
    /// The first HTML base href changed the document's resource base.
    SetBaseUrl { url: String },
    /// Attributes from the document element when an incoming `<html>` tag is
    /// adopted into the existing root.
    SetRootAttributes { attributes: AttrMap },
    /// A later body token adds missing attributes to the existing body.
    MergeBodyAttributes { attributes: AttrMap },
    /// A new element was parsed and should be inserted.
    InsertElement {
        parent_path: Vec<usize>,
        path: Vec<usize>,
        tag: String,
        attributes: AttrMap,
        /// Its CSS is installed by AddStylesheet, not DOM dynamic discovery.
        parser_owned_stylesheet: bool,
    },
    /// Text content was parsed.
    AppendText {
        parent_path: Vec<usize>,
        text: String,
    },
    /// Continue the current text node without consuming another child index.
    AppendTextContinuation { parent_path: Vec<usize>, text: String },
    AppendComment { parent_path: Vec<usize>, text: String },
    /// A stylesheet was encountered (inline <style> or <link>).
    AddStylesheet {
        css: String,
        url: String,
        media: String,
        owner_path: Option<Vec<usize>>,
    },
    /// A linked stylesheet, including its media condition.
    StylesheetHint { url: String, media: String },
    /// An element was closed.
    CloseElement,
    /// A resource was discovered that should be fetched.
    ResourceHint { kind: ResourceKind, url: String },
    /// Document title changed.
    TitleChanged { title: String },
}

/// Kind of resource discovered during parsing.
#[derive(Clone, Debug)]
pub enum ResourceKind {
    Stylesheet,
    Image,
    Font,
    Script,
    Preconnect,
}

/// Streaming HTML parser — processes chunks of HTML as they arrive.
#[derive(Clone, Debug)]
struct OpenElement {
    tag: String,
    path: Vec<usize>,
    child_count: usize,
    in_svg: bool,
    last_child_is_text: bool,
}

pub struct StreamingParser {
    mode_determined: bool,
    /// Accumulated buffer of unparsed HTML (incomplete tags carry over).
    buffer: String,
    /// Consumed prefix retained while the caller handles a script checkpoint.
    buffer_start: usize,
    /// Reuse delimiter state when an attribute-bearing tag spans chunks.
    token_scan: crate::html::tokenizer::TokenScan,
    /// Base URL for resolving relative links.
    pub(crate) base_url: String,
    base_href_seen: bool,
    /// Current element stack (for tracking insertion point).
    stack: Vec<OpenElement>,
    /// Number of root-level nodes emitted so far.
    root_child_count: usize,
    /// Whether body insertion has started, explicitly or by the implied-body
    /// rule for content after the head.
    body_started: bool,
    root_attributes: AttrMap,
    body_attributes: AttrMap,
    /// Whether we've seen </head> (render-blocking CSS should be loaded by then).
    pub(crate) head_closed: bool,
    /// Render-blocking resources that must load before first paint.
    render_blocking: Vec<String>,
    /// Resources that have been loaded.
    loaded_resources: Vec<String>,
    /// Whether the parser has finished (received all data).
    finished: bool,
    /// Discovered resource URLs (for preload scanner).
    discovered_resources: Vec<(ResourceKind, String)>,
    /// Current <title> content.
    pub(crate) title: String,
    /// Whether we're inside a <title> tag.
    in_title: bool,
    /// Whether we're inside a <style> tag.
    in_style: bool,
    /// Accumulated style content.
    style_buffer: String,
    style_media: String,
    /// A `<style>` inside `<template>` is shadow-scoped markup, not a document
    /// stylesheet. Keep its emitted node path so the raw CSS can be attached to
    /// the template fragment for declarative shadow DOM finalization.
    style_node_path: Option<Vec<usize>>,
    style_document_node: bool,
    /// Whether we're inside a <script> raw-text element.
    in_script: bool,
    /// Inside a RAWTEXT, RCDATA or PLAINTEXT element other than script,
    /// style and title (`tokenizer::html_content_model`): its text gathers
    /// in `raw_buffer` and is emitted at the end tag (RCDATA decoded), never
    /// parsed as markup.
    raw_element: Option<(&'static str, super::tokenizer::ContentModel)>,
    raw_buffer: String,
    /// HTML §13.2.6.4.7 ("in body", start tag `pre`/`listing`, and
    /// `textarea`): a U+000A LINE FEED that is the very next token is
    /// ignored. Carried across `feed` calls so a chunk boundary right after
    /// the start tag cannot hide the line feed.
    leading_line_feed: LeadingLineFeed,
    /// The last chunk ended in a CR, already fed as an LF: an LF opening the
    /// next chunk is the rest of that CR LF pair (HTML §13.2.3.5).
    pending_carriage_return: bool,
}

/// Progress of the one-shot leading line feed drop after a `pre`, `listing`
/// or `textarea` start tag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LeadingLineFeed {
    None,
    /// The previous token was the start tag: a leading LF goes.
    AfterStartTag,
}

/// Drops the line feed the tree builder ignores after a `pre`, `listing` or
/// `textarea` start tag. CR LF and lone CRs are already one LF (`feed`).
fn strip_leading_line_feed(state: LeadingLineFeed, text: &str) -> &str {
    match state {
        LeadingLineFeed::None => text,
        LeadingLineFeed::AfterStartTag => text.strip_prefix('\n').unwrap_or(text),
    }
}

impl StreamingParser {
    /// Create a new streaming parser with a base URL.
    pub fn new(base_url: &str) -> Self {
        Self {
            mode_determined: false,
            buffer: String::new(),
            buffer_start: 0,
            token_scan: crate::html::tokenizer::TokenScan::default(),
            base_url: base_url.to_string(),
            base_href_seen: false,
            stack: Vec::new(),
            root_child_count: 0,
            body_started: false,
            root_attributes: AttrMap::new(),
            body_attributes: AttrMap::new(),
            head_closed: false,
            render_blocking: Vec::new(),
            loaded_resources: Vec::new(),
            finished: false,
            discovered_resources: Vec::new(),
            title: String::new(),
            in_title: false,
            in_style: false,
            style_buffer: String::new(),
            style_media: String::new(),
            style_node_path: None,
            style_document_node: false,
            in_script: false,
            raw_element: None,
            raw_buffer: String::new(),
            leading_line_feed: LeadingLineFeed::None,
            pending_carriage_return: false,
        }
    }

    /// Seed the insertion cursor when streaming into an existing skeleton
    /// document instead of an empty root.
    pub fn set_root_child_count(&mut self, count: usize) {
        self.root_child_count = count;
    }

    fn in_document_or_html(&self) -> bool {
        self.stack.is_empty()
            || (self.stack.len() == 1
                && self
                    .stack
                    .last()
                    .is_some_and(|open| open.tag.eq_ignore_ascii_case("html")))
    }

    fn ensure_body_open(&mut self, mutations: &mut Vec<DomMutation>) {
        if self.body_started
            || self
                .stack
                .last()
                .is_some_and(|open| open.tag.eq_ignore_ascii_case("body"))
        {
            return;
        }
        let parent_path = self
            .stack
            .last()
            .filter(|open| open.tag.eq_ignore_ascii_case("html"))
            .map(|open| open.path.clone())
            .unwrap_or_default();
        let child_index = self.next_child_index();
        let mut body_path = parent_path.clone();
        body_path.push(child_index);
        mutations.push(DomMutation::InsertElement {
            parent_path,
            path: body_path.clone(),
            tag: "body".to_string(),
            attributes: AttrMap::new(),
            parser_owned_stylesheet: false,
        });
        self.bump_child_count();
        self.stack.push(OpenElement {
            tag: "body".to_string(),
            path: body_path,
            child_count: 0,
            in_svg: false,
            last_child_is_text: false,
        });
        self.body_started = true;
        self.head_closed = true;
    }

    fn prepare_head_token(
        &mut self,
        token: &mut super::tokenizer::Token,
        mutations: &mut Vec<DomMutation>,
        include_implied_head: bool,
    ) -> bool {
        use super::head::{HeadAction, HeadMode, head_action, html_space_prefix};
        use super::tokenizer::Token;
        if !self.head_closed && self.in_document_or_html()
            && (matches!(token, Token::OpenTag { tag, .. } if tag == "noscript")
                || include_implied_head && match token {
                    Token::OpenTag { tag, .. } => !matches!(tag.as_str(), "html" | "head"),
                    Token::CloseTag { tag } => matches!(tag.as_str(), "head" | "body" | "html" | "br"),
                    Token::Text(text) => html_space_prefix(text) != text.len(),
                    Token::Comment(_) | Token::Doctype(_) => false,
                })
        {
            let parent_path = self.current_parent_path();
            let mut path = parent_path.clone(); path.push(self.next_child_index());
            mutations.push(DomMutation::InsertElement { parent_path, path: path.clone(),
                tag: "head".into(), attributes: AttrMap::new(), parser_owned_stylesheet: false });
            self.bump_child_count();
            self.stack.push(OpenElement { tag: "head".into(), path, child_count: 0, in_svg: false,
                last_child_is_text: false });
        }
        loop {
            let mode = match self.stack.last().map(|open| open.tag.as_str()) {
                Some("head") => HeadMode::Head,
                Some("noscript") if self.stack.iter().rev().nth(1).is_some_and(|open| open.tag == "head")
                    => HeadMode::Noscript,
                _ => return true,
            };
            if let Token::Text(text) = token {
                let prefix = html_space_prefix(text);
                if prefix > 0 {
                    self.emit_text_mutation(mutations, text[..prefix].to_owned());
                    text.drain(..prefix);
                    if text.is_empty() { return false; }
                }
            }
            match head_action(mode, token) {
                HeadAction::Process => return true,
                HeadAction::Ignore => return false,
                action => {
                    if matches!(action, HeadAction::LeaveNoscript | HeadAction::LeaveHead) {
                        super::head::reprocess_head_br(token);
                    }
                    self.stack.pop();
                    mutations.push(DomMutation::CloseElement);
                    if matches!(action, HeadAction::EndHead | HeadAction::LeaveHead) {
                        self.head_closed = true;
                    }
                    if matches!(action, HeadAction::EndHead | HeadAction::EndNoscript) { return false; }
                }
            }
        }
    }

    fn emit_text_mutation(&mut self, mutations: &mut Vec<DomMutation>, text: String) {
        if text.is_empty() { return; }
        // Text goes into the CURRENT node even past the depth cap: Blink
        // reparents only what `AttachLater` inserts (see `attach_index`).
        let parent_path = self.text_parent_path();
        if self.stack.last().is_some_and(|open| open.last_child_is_text) {
            mutations.push(DomMutation::AppendTextContinuation { parent_path, text });
        } else {
            mutations.push(DomMutation::AppendText { parent_path, text });
            match self.stack.last_mut() {
                Some(open) => { open.child_count += 1; open.last_child_is_text = true; }
                None => self.root_child_count += 1,
            }
        }
    }

    fn publish_style(&mut self, mutations: &mut Vec<DomMutation>) {
        let css = std::mem::take(&mut self.style_buffer);
        let node = self.style_node_path.take();
        if let Some(parent_path) = node.as_ref() {
            mutations.push(DomMutation::AppendText { parent_path: parent_path.clone(), text: css.clone() });
        }
        if node.is_none() || self.style_document_node {
            mutations.push(DomMutation::AddStylesheet { css, url: String::new(),
                media: std::mem::take(&mut self.style_media), owner_path: node });
        }
        self.style_document_node = false;
    }

    /// Feed a chunk of HTML bytes. Returns DOM mutations to apply.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<DomMutation> {
        let text = String::from_utf8_lossy(chunk);
        let text = self.preprocess_chunk(&text);
        self.buffer.push_str(&text);
        self.process_buffer()
    }

    /// Feed a string chunk.
    pub fn feed_str(&mut self, chunk: &str) -> Vec<DomMutation> {
        let chunk = self.preprocess_chunk(chunk);
        self.buffer.push_str(&chunk);
        self.process_buffer()
    }

    /// Return after closing the next HTML script. The caller applies the whole
    /// batch before handling the returned path, then feeds an empty chunk to
    /// continue through any buffered suffix.
    pub(crate) fn feed_until_html_script(
        &mut self,
        chunk: &str,
    ) -> (Vec<DomMutation>, Option<Vec<usize>>) {
        let chunk = self.preprocess_chunk(chunk);
        self.buffer.push_str(&chunk);
        self.process_buffer_until_script(true)
    }

    pub(crate) fn feed_owned(&mut self, chunk: String) -> Vec<DomMutation> {
        let chunk = match self.preprocess_chunk(&chunk) {
            std::borrow::Cow::Borrowed(_) => chunk,
            std::borrow::Cow::Owned(normalized) => normalized,
        };
        if self.buffer.is_empty() {
            self.buffer = chunk;
        } else {
            self.buffer.push_str(&chunk);
        }
        self.process_buffer()
    }

    /// HTML §13.2.3.5 across chunk boundaries: CR LF and lone CR become one
    /// LF; a CR ending this chunk pairs with an LF opening the next.
    fn preprocess_chunk<'a>(&mut self, chunk: &'a str) -> std::borrow::Cow<'a, str> {
        if chunk.is_empty() { return std::borrow::Cow::Borrowed(chunk); }
        let chunk = if std::mem::take(&mut self.pending_carriage_return) {
            chunk.strip_prefix('\n').unwrap_or(chunk)
        } else { chunk };
        self.pending_carriage_return = chunk.ends_with('\r');
        super::tokenizer::normalize_newlines(chunk)
    }

    /// A raw element's text: RCDATA decodes character references; the LF
    /// right after a `textarea` start tag goes (HTML §13.2.6.4.7).
    fn raw_element_text(&mut self, model: super::tokenizer::ContentModel, raw: String) -> String {
        let state = std::mem::replace(&mut self.leading_line_feed, LeadingLineFeed::None);
        let text = if model == super::tokenizer::ContentModel::RcData {
            crate::html::decode_entities(&raw)
        } else { raw };
        strip_leading_line_feed(state, &text).to_owned()
    }

    /// Signal that all data has been received. Returns final mutations.
    pub fn finish(&mut self) -> Vec<DomMutation> {
        self.finished = true;
        let mut mutations = self.process_buffer();
        let text = std::mem::take(&mut self.buffer);
        if self.in_script && self.raw_element.is_none() {
            self.in_script = false;
        } else if let Some((tag, model)) = self.raw_element.take() {
            self.in_script = false;
            self.raw_buffer.push_str(&text);
            let text = std::mem::take(&mut self.raw_buffer);
            let text = self.raw_element_text(model, text);
            if !text.is_empty() {
                mutations.push(DomMutation::AppendText { parent_path: self.text_parent_path(), text });
            }
            if self.stack.last().is_some_and(|open| open.tag == tag) {
                self.stack.pop();
                mutations.push(DomMutation::CloseElement);
            }
        } else if self.in_style {
            self.style_buffer.push_str(&text);
            self.publish_style(&mut mutations);
            self.in_style = false;
        } else if self.in_title {
            self.title.push_str(&crate::html::decode_entities(&text));
        } else if text.starts_with("<!") || text.starts_with("<?") {
            // EOF inside a comment or bogus comment emits the comment token
            // (HTML §13.2.5.41/.45-.50), exactly as the whole-input tokenizer does.
            if let Some(super::tokenizer::Token::Comment(data)) =
                super::tokenizer::tokenize(&text).into_iter().next()
                && !self.in_document_or_html()
            {
                mutations.push(DomMutation::AppendComment { parent_path: self.current_parent_path(), text: data });
                self.bump_child_count();
            }
        } else if !text.is_empty() {
            let mut token = super::tokenizer::Token::Text(crate::html::decode_entities(&text));
            if self.prepare_head_token(&mut token, &mut mutations, false)
                && let super::tokenizer::Token::Text(text) = token
            { self.push_text_mutation(&mut mutations, text); }
        }
        if self.in_title {
            mutations.push(DomMutation::TitleChanged {
                title: self.title.clone(),
            });
            self.in_title = false;
        }
        if self.stack.last().is_some_and(|open| matches!(open.tag.as_str(), "script" | "style")) {
            self.stack.pop();
            mutations.push(DomMutation::CloseElement);
        }
        while self.stack.last().is_some_and(|open| open.tag == "head"
            || open.tag == "noscript" && self.stack.iter().rev().nth(1).is_some_and(|parent| parent.tag == "head"))
        {
            if self.stack.pop().unwrap().tag == "head" { self.head_closed = true; }
            mutations.push(DomMutation::CloseElement);
        }
        if self.head_closed && !self.body_started { self.ensure_body_open(&mut mutations); }
        mutations
    }

    /// Can we paint? True when all render-blocking CSS has loaded.
    pub fn can_paint(&self) -> bool {
        self.render_blocking
            .iter()
            .all(|url| self.loaded_resources.contains(url))
    }

    /// Mark a resource as loaded.
    pub fn resource_loaded(&mut self, url: &str) {
        self.loaded_resources.push(url.to_string());
    }

    /// Is the parser done (all data received)?
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Get discovered resources for preloading.
    pub fn take_resource_hints(&mut self) -> Vec<(ResourceKind, String)> {
        std::mem::take(&mut self.discovered_resources)
    }

    /// Get the document title (if parsed).
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Process the buffer — extract complete tags and text nodes.
    fn process_buffer(&mut self) -> Vec<DomMutation> {
        self.process_buffer_until_script(false).0
    }

    fn process_buffer_until_script(
        &mut self,
        stop_at_html_script: bool,
    ) -> (Vec<DomMutation>, Option<Vec<usize>>) {
        let mut mutations = Vec::new();
        let mut script_path = None;
        // Walk one owned chunk, retaining the consumed prefix across script
        // stops so a run with many scripts does not repeatedly move its suffix.
        let mut buffer = std::mem::take(&mut self.buffer);
        let mut buf = &buffer[self.buffer_start..];

        loop {
            if buf.is_empty() {
                break;
            }

            if self.in_style {
                // Accumulate content until </style>
                if let Some(end) = crate::css::find_case_insensitive(buf, "</style>") {
                    self.style_buffer.push_str(&buf[..end]);
                    self.publish_style(&mut mutations);
                    self.in_style = false;
                    if self
                        .stack
                        .last()
                        .is_some_and(|open| open.tag.eq_ignore_ascii_case("style"))
                    {
                        self.stack.pop();
                        mutations.push(DomMutation::CloseElement);
                    }
                    buf = &buf[end + 8..];
                    continue;
                } else {
                    // Need more data
                    let (ready, pending) = split_raw_text_pending_close(buf, "</style>");
                    self.style_buffer.push_str(ready);
                    buf = pending;
                    break;
                }
            }

            if let Some((_, super::tokenizer::ContentModel::PlainText)) = self.raw_element {
                // HTML §13.2.5.5: PLAINTEXT never ends; the text is emitted at EOF.
                self.raw_buffer.push_str(buf);
                buf = "";
                break;
            }
            if self.in_script || self.raw_element.is_some() {
                let close_owned;
                let (tag, close) = match self.raw_element {
                    Some((tag, _)) => { close_owned = format!("</{tag}>"); (tag, close_owned.as_str()) }
                    None => ("script", "</script>"),
                };
                if let Some(end) = crate::css::find_case_insensitive(buf, close) {
                    if let Some((_, model)) = self.raw_element.take() {
                        self.raw_buffer.push_str(&buf[..end]);
                        let text = std::mem::take(&mut self.raw_buffer);
                        let text = self.raw_element_text(model, text);
                        if !text.is_empty() {
                            mutations.push(DomMutation::AppendText { parent_path: self.text_parent_path(), text });
                        }
                    }
                    self.in_script = false;
                    if self.stack.last().is_some_and(|open| open.tag == tag) {
                        let closed = self.stack.pop().unwrap();
                        if stop_at_html_script && tag == "script" && !closed.in_svg {
                            script_path = Some(closed.path);
                        }
                    }
                    mutations.push(DomMutation::CloseElement);
                    buf = &buf[end + close.len()..];
                    if script_path.is_some() {
                        break;
                    }
                    continue;
                } else {
                    let (ready, pending) = split_raw_text_pending_close(buf, close);
                    if self.raw_element.is_some() { self.raw_buffer.push_str(ready); }
                    buf = pending;
                    break;
                }
            }

            if self.in_title {
                if let Some(end) = crate::css::find_case_insensitive(buf, "</title>") {
                    self.title
                        .push_str(&crate::html::decode_entities(&buf[..end]));
                    mutations.push(DomMutation::TitleChanged {
                        title: self.title.clone(),
                    });
                    self.in_title = false;
                    buf = &buf[end + 8..];
                    continue;
                } else {
                    let (ready, pending) = split_raw_text_pending_close(buf, "</title>");
                    let ready_len = if !self.finished && pending.is_empty() {
                        split_text_pending_reference(ready).0.len()
                    } else {
                        ready.len()
                    };
                    self.title.push_str(&crate::html::decode_entities(&buf[..ready_len]));
                    buf = &buf[ready_len..];
                    break;
                }
            }

            let token_input = if !self.finished && !buf.starts_with('<') && !buf.contains('<') {
                let (ready, _) = split_text_pending_reference(buf);
                if ready.is_empty() { break; }
                ready
            } else {
                buf
            };
            let Some(complete) =
                crate::html::tokenizer::next_complete_token_with_scan(token_input, &mut self.token_scan)
            else {
                break;
            };
            buf = &buf[complete.end..];
            let self_closing_syntax = complete.self_closing_syntax;
            // Any token ends the one-shot leading line feed window.
            let leading_line_feed = std::mem::replace(&mut self.leading_line_feed, LeadingLineFeed::None);
            if !self.mode_determined {
                let doctype = match &complete.token {
                    crate::html::tokenizer::Token::Comment(_) => None,
                    crate::html::tokenizer::Token::Text(text)
                        if text
                            .chars()
                            .all(|ch| matches!(ch, '\t' | '\n' | '\u{000c}' | '\r' | ' ')) =>
                    {
                        None
                    }
                    crate::html::tokenizer::Token::Doctype(doctype) => Some(Some(doctype.clone())),
                    _ => Some(None),
                };
                if let Some(doctype) = doctype {
                    mutations.push(DomMutation::SetDocumentMode { doctype });
                    self.mode_determined = true;
                }
            }
            let mut token = complete.token;
            if !self.prepare_head_token(&mut token, &mut mutations, stop_at_html_script) { continue; }
            match token {
                crate::html::tokenizer::Token::Text(text) => {
                    let kept = strip_leading_line_feed(leading_line_feed, &text);
                    let text = if kept.len() == text.len() { text } else { kept.to_owned() };
                    self.push_text_mutation(&mut mutations, text);
                }
                crate::html::tokenizer::Token::Comment(text) => {
                    if !self.in_document_or_html() {
                        mutations.push(DomMutation::AppendComment { parent_path: self.current_parent_path(), text });
                        self.bump_child_count();
                    }
                }
                crate::html::tokenizer::Token::Doctype(_) => {}
                crate::html::tokenizer::Token::CloseTag { tag } => {
                    // HTML §13.2.6.5: `</br>` and `</p>` in foreign content
                    // pop the foreign elements and are reprocessed as HTML.
                    if matches!(tag.as_str(), "br" | "p") { self.break_out_of_foreign_content(&mut mutations); }
                    // In-body document end tags switch insertion modes, not
                    // the open-element stack. Later body tokens resume at the
                    // same insertion point (HTML 13.2.6.4.7/.17/.20).
                    if self.body_started && !self.in_svg_foreign_content()
                        && matches!(tag.as_str(), "body" | "html")
                    { continue; }
                    if tag == "head" {
                        self.head_closed = true;
                    }
                    if tag == "body" {
                        self.body_started = true;
                    }
                    if self.close_matching_element(&tag) {
                        mutations.push(DomMutation::CloseElement);
                    }
                }
                crate::html::tokenizer::Token::OpenTag {
                    tag,
                    attrs,
                    self_closing,
                } => {
                    // HTML §13.2.6.5: an HTML-only start tag in foreign
                    // content pops the foreign elements and is reprocessed
                    // as HTML (`<svg><b>` puts the `b` beside the svg).
                    if self.in_svg_foreign_content() && super::tokenizer::breaks_out_of_foreign_content(
                        &tag.to_ascii_lowercase(), |attr| attrs.contains_key(attr))
                    {
                        self.break_out_of_foreign_content(&mut mutations);
                    }
                    let in_svg = tag == "svg" || self.in_svg_foreign_content();
                    // The HTML image alias does not apply to SVG foreign content.
                    let tag = if !in_svg && tag == "image" { "img".to_owned() } else { tag };
                    if !in_svg && self.body_started && tag == "head" { continue; }
                    // HTML foreign-content insertion acknowledges the slash only in SVG.
                    let self_closing = if in_svg {
                        self_closing_syntax
                    } else {
                        self_closing || super::tokenizer::is_void_element(&tag)
                    };
                    if tag == "style" && !self_closing {
                        self.style_media = attrs.get("media").cloned().unwrap_or_default();
                        // Parser scripts can observe both the Style node
                        // and the sheet with that owner before parsing resumes.
                        let in_noscript = self.stack.last().is_some_and(|open| open.tag == "noscript");
                        let in_template = self.stack.iter().any(|open| !open.in_svg && open.tag == "template");
                        let retain_owner = stop_at_html_script && !in_svg && !in_template;
                        if retain_owner || in_noscript || in_template {
                            self.style_document_node = retain_owner || in_noscript;
                            let parent_path = self.current_parent_path();
                            let child_index = self.next_child_index();
                            let mut element_path = parent_path.clone();
                            element_path.push(child_index);
                            mutations.push(DomMutation::InsertElement {
                                parent_path,
                                path: element_path.clone(),
                                tag: tag.clone(),
                                attributes: attrs,
                                parser_owned_stylesheet: self.style_document_node,
                            });
                            self.bump_child_count();
                            self.stack.push(OpenElement {
                                tag,
                                path: element_path.clone(),
                                child_count: 0,
                                in_svg,
                                last_child_is_text: false,
                            });
                            self.style_node_path = Some(element_path);
                            self.in_style = true;
                            self.style_buffer.clear();
                            continue;
                        }
                        self.in_style = true;
                        self.style_buffer.clear();
                        continue;
                    }
                    if tag == "title" && !in_svg && !self_closing {
                        self.in_title = true;
                        self.title.clear();
                        continue;
                    }

                    if tag == "html" {
                        let mut missing = AttrMap::new();
                        for (name, value) in &attrs {
                            if !self.root_attributes.contains_key(name) {
                                self.root_attributes.insert(name.clone(), value.clone());
                                missing.insert(name.clone(), value.clone());
                            }
                        }
                        if !missing.is_empty() {
                            mutations.push(DomMutation::SetRootAttributes { attributes: missing });
                        }
                        if self.stack.is_empty() && !self_closing {
                            self.stack.push(OpenElement {
                                tag,
                                path: Vec::new(),
                                child_count: self.root_child_count,
                                in_svg: false,
                                last_child_is_text: false,
                            });
                        }
                        continue;
                    }

                    // Template contents are inert (HTML §4.12.3): nothing in
                    // them loads, applies or sets the document base.
                    if !self.stack.iter().any(|open| !open.in_svg && open.tag == "template") {
                        self.discover_resources(&tag, &attrs, &mut mutations);
                    }

                    if tag.eq_ignore_ascii_case("body") {
                        if self.body_started {
                            let mut missing = AttrMap::new();
                            for (name, value) in &attrs {
                                if !self.body_attributes.contains_key(name) {
                                    self.body_attributes.insert(name.clone(), value.clone());
                                    missing.insert(name.clone(), value.clone());
                                }
                            }
                            if !missing.is_empty() {
                                mutations.push(DomMutation::MergeBodyAttributes { attributes: missing });
                            }
                            continue;
                        }
                        self.body_attributes = attrs.clone();
                        self.body_started = true;
                        self.head_closed = true;
                    } else if self.in_document_or_html()
                        && !tag.eq_ignore_ascii_case("head")
                        && !crate::html::is_head_content_tag(&tag)
                    {
                        self.ensure_body_open(&mut mutations);
                    }

                    while !in_svg
                        && self.stack.len() > 1
                        && self.stack.last().is_some_and(|open| {
                            crate::html::tokenizer::should_auto_close(&open.tag, &tag)
                        })
                    {
                        self.stack.pop();
                        mutations.push(DomMutation::CloseElement);
                    }

                    if !in_svg {
                        self.prepare_table_insertion(&tag, &mut mutations);
                    }

                    let parent_path = self.current_parent_path();
                    let child_index = self.next_child_index();
                    let mut element_path = parent_path.clone();
                    element_path.push(child_index);
                    mutations.push(DomMutation::InsertElement {
                        parent_path,
                        path: element_path.clone(),
                        tag: tag.clone(),
                        attributes: attrs,
                        parser_owned_stylesheet: false,
                    });
                    self.bump_child_count();

                    let is_void = self_closing || (!in_svg && is_html_void_element(&tag));
                    if !is_void && !in_svg && matches!(tag.as_str(), "pre" | "listing" | "textarea") {
                        self.leading_line_feed = LeadingLineFeed::AfterStartTag;
                    }
                    if !is_void {
                        self.stack.push(OpenElement {
                            tag: tag.clone(),
                            path: element_path,
                            child_count: 0,
                            in_svg,
                            last_child_is_text: false,
                        });
                        if tag == "script" {
                            // Raw text whose content is the element's Text
                            // child (HTML §13.2.6.4.4), as for the others.
                            self.in_script = true;
                            self.raw_element = Some(("script", super::tokenizer::ContentModel::RawText));
                            self.raw_buffer.clear();
                        } else if !in_svg && let Some(model) = super::tokenizer::html_content_model(&tag) {
                            // style and title are handled above.
                            let name = match tag.as_str() {
                                "textarea" => "textarea", "xmp" => "xmp", "iframe" => "iframe",
                                "noembed" => "noembed", "noframes" => "noframes", _ => "plaintext",
                            };
                            self.raw_element = Some((name, model));
                            self.raw_buffer.clear();
                        }
                    }
                }
            }
        }

        let consumed = buffer.len() - buf.len();
        self.buffer_start = if script_path.is_some() {
            consumed
        } else {
            buffer.drain(..consumed);
            0
        };
        self.buffer = buffer;
        (mutations, script_path)
    }

    /// Pops the open foreign (SVG) elements down to an HTML element or an
    /// HTML integration point (HTML §13.2.6.5, "in foreign content").
    fn break_out_of_foreign_content(&mut self, mutations: &mut Vec<DomMutation>) {
        if !self.in_svg_foreign_content() { return; }
        while self.in_svg_foreign_content() { self.stack.pop(); }
        mutations.push(DomMutation::CloseElement);
    }

    fn in_svg_foreign_content(&self) -> bool {
        self.stack.last().is_some_and(|open| {
            open.in_svg && !matches!(open.tag.as_str(), "foreignobject" | "desc" | "title")
        })
    }

    fn prepare_table_insertion(&mut self, incoming: &str, mutations: &mut Vec<DomMutation>) {
        if !matches!(incoming, "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "caption" | "colgroup" | "col") {
            return;
        }
        let Some(table) = self.html_table_context() else { return; };
        let close_from = match incoming {
            "td" | "th" => self.stack[table + 1..].iter()
                .position(|open| matches!(open.tag.as_str(), "td" | "th"))
                .map(|index| table + 1 + index),
            "tr" => self.stack[table + 1..].iter()
                .position(|open| matches!(open.tag.as_str(), "tr" | "caption" | "colgroup"))
                .map(|index| table + 1 + index),
            "col" if self.stack.last().is_some_and(|open| open.tag == "colgroup") => None,
            _ => Some(table + 1),
        };
        if let Some(index) = close_from {
            while self.stack.len() > index {
                self.stack.pop();
                mutations.push(DomMutation::CloseElement);
            }
        }
        while let Some(parent) = self.stack.last()
            .and_then(|open| super::table_normalize::implied_table_parent(&open.tag, incoming))
        {
            let parent_path = self.current_parent_path();
            let mut path = parent_path.clone();
            path.push(self.next_child_index());
            mutations.push(DomMutation::InsertElement {
                parent_path,
                path: path.clone(),
                tag: parent.into(),
                attributes: AttrMap::new(),
                parser_owned_stylesheet: false,
            });
            self.bump_child_count();
            self.stack.push(OpenElement {
                tag: parent.into(), path, child_count: 0, in_svg: false, last_child_is_text: false,
            });
        }
    }

    fn push_text_mutation(&mut self, mutations: &mut Vec<DomMutation>, text: String) {
        if text.is_empty() {
            return;
        }

        if text.trim_matches(['\t', '\n', '\u{c}', '\r', ' ']).is_empty() && self.is_structural_whitespace_context() {
            return;
        }

        // Text kept as written (HTML §13.2.6), except that before the body
        // exists its leading white space is not body content: "before
        // head" / "after head" ignore it or give it to `<html>`.
        let text = if self.in_document_or_html() {
            self.ensure_body_open(mutations);
            match text.trim_start_matches(['\t', '\n', '\u{c}', '\r', ' ']) {
                content if content.len() == text.len() => text,
                content => content.to_string(),
            }
        } else {
            text
        };

        self.emit_text_mutation(mutations, text);
    }

    fn is_structural_whitespace_context(&self) -> bool {
        let Some(parent) = self.stack.last() else {
            return true;
        };
        matches!(
            parent.tag.as_str(),
            "html" | "head" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "colgroup"
        )
    }

    fn close_matching_element(&mut self, tag: &str) -> bool {
        let first = if !self.in_svg_foreign_content()
            && matches!(tag, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "caption" | "colgroup")
        {
            let Some(table) = self.html_table_context() else { return false; };
            table + usize::from(tag != "table")
        } else { 0 };
        let Some(pos) = self.stack[first..].iter()
            .rposition(|open| open.tag.eq_ignore_ascii_case(tag))
            .map(|index| first + index) else {
            return false;
        };
        self.stack.truncate(pos);
        true
    }

    fn html_table_context(&self) -> Option<usize> {
        let table = self.stack.iter().rposition(|open| open.tag == "table" && !open.in_svg)?;
        // Kept: a `template` on the stack of open elements is a table-scope
        // boundary (parsing §13.2.4.2), a parser rule, not a content one.
        (!self.stack[table + 1..].iter().any(|open| open.in_svg || open.tag == "template"))
            .then_some(table)
    }

    /// The open element that new elements and comments attach to: the current
    /// node, or, past Blink's parser depth cap, the element at depth 512.
    ///
    /// Chrome interop, beyond the HTML spec: Blink's `HTMLConstructionSite::
    /// AttachLater` checks `open_elements_.StackDepth() >
    /// kMaximumHTMLParserDOMTreeDepth` (512) and, when it is exceeded, inserts
    /// the node into the current node's PARENT instead. Every node opened that
    /// deep therefore lands in the depth-512 element as a sibling of the one
    /// before it, so the DOM never gets deeper than 513 and nothing is lost;
    /// the stack of open elements is unchanged, so end tags match as usual.
    /// Text is not reparented (it is not inserted through `AttachLater`).
    /// `<html>` is depth 1, and it is always the root (path `[]`) even when
    /// the source never opened it, so it may be missing from `stack`.
    fn attach_index(&self) -> Option<usize> {
        let html_open = self.stack.first().is_some_and(|open| open.tag.eq_ignore_ascii_case("html"));
        let depth = self.stack.len() + usize::from(!html_open);
        if depth > crate::html::MAX_PARSER_DOM_DEPTH {
            // Stack index of the element at depth 512.
            Some(crate::html::MAX_PARSER_DOM_DEPTH - 1 - usize::from(!html_open))
        } else {
            self.stack.len().checked_sub(1)
        }
    }

    /// Text always goes into the current node, whatever the depth.
    fn text_parent_path(&self) -> Vec<usize> {
        self.stack.last().map(|open| open.path.clone()).unwrap_or_default()
    }

    fn current_parent_path(&self) -> Vec<usize> {
        self.attach_index()
            .map(|at| self.stack[at].path.clone())
            .unwrap_or_default()
    }

    fn next_child_index(&self) -> usize {
        self.attach_index()
            .map(|at| self.stack[at].child_count)
            .unwrap_or(self.root_child_count)
    }

    fn bump_child_count(&mut self) {
        if let Some(at) = self.attach_index() {
            let open = &mut self.stack[at];
            open.child_count += 1;
            open.last_child_is_text = false;
        } else {
            self.root_child_count += 1;
        }
    }

    /// Discover resources in a tag for preloading.
    fn discover_resources(&mut self, tag: &str, attrs: &AttrMap, mutations: &mut Vec<DomMutation>) {
        match tag {
            "base" if !self.base_href_seen
                && !self.stack.iter().any(|open| open.in_svg) => {
                if let Some(href) = attrs.get("href") {
                    self.base_href_seen = true;
                    self.base_url = crate::html::head::resolve_document_base(href, &self.base_url);
                    mutations.push(DomMutation::SetBaseUrl { url: self.base_url.clone() });
                }
            }
            "link" => {
                let rel = attrs
                    .get("rel")
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if rel
                    .split_ascii_whitespace()
                    .any(|part| part == "stylesheet")
                {
                    if attrs.contains_key("disabled") {
                        return;
                    }
                    if let Some(href) = attrs.get("href") {
                        let url = crate::html::resolve_url(href, &self.base_url);
                        // Stylesheets in <head> are render-blocking
                        if !self.head_closed {
                            self.render_blocking.push(url.clone());
                        }
                        self.discovered_resources
                            .push((ResourceKind::Stylesheet, url.clone()));
                        mutations.push(DomMutation::StylesheetHint {
                            url,
                            media: attrs.get("media").cloned().unwrap_or_default(),
                        });
                    }
                } else if rel.split_ascii_whitespace().any(|part| part == "preload") {
                    if let Some(href) = attrs.get("href") {
                        let as_kind = attrs
                            .get("as")
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let kind = match as_kind.as_str() {
                            "style" => Some(ResourceKind::Stylesheet),
                            "image" => Some(ResourceKind::Image),
                            "font" => Some(ResourceKind::Font),
                            "script" => Some(ResourceKind::Script),
                            _ => None,
                        };
                        if let Some(kind) = kind {
                            if matches!(kind, ResourceKind::Image)
                                && attrs.contains_key("imagesrcset")
                            {
                                // The frame resolves this preload against its
                                // viewport as soon as the link is inserted.
                                return;
                            }
                            let url = crate::html::resolve_url(href, &self.base_url);
                            self.discovered_resources.push((kind.clone(), url.clone()));
                            mutations.push(DomMutation::ResourceHint { kind, url });
                        }
                    }
                } else if rel
                    .split_ascii_whitespace()
                    .any(|part| part == "preconnect")
                {
                    if let Some(href) = attrs.get("href") {
                        self.discovered_resources
                            .push((ResourceKind::Preconnect, href.clone()));
                    }
                }
            }
            "input"
                if attrs
                    .get("type")
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("image")) =>
            {
                if let Some(src) = attrs.get("src").filter(|src| !src.trim().is_empty()) {
                    let url = crate::html::resolve_url(src, &self.base_url);
                    self.discovered_resources
                        .push((ResourceKind::Image, url.clone()));
                    mutations.push(DomMutation::ResourceHint {
                        kind: ResourceKind::Image,
                        url,
                    });
                }
            }
            "img" => {
                // Responsive selection needs the frame's viewport/DPR and the
                // picture's ordered sources. The streamed insertion schedules
                // that selected source; speculating every alternative wastes
                // network and decoder capacity before visible images can load.
                if crate::html::image_srcset_source_attrs(attrs).is_some()
                    || self.stack.iter().any(|element| element.tag == "picture")
                {
                    return;
                }
                if let Some(src) = crate::html::image_fallback_source_attrs(attrs) {
                    let url = crate::html::resolve_url(src, &self.base_url);
                    self.discovered_resources
                        .push((ResourceKind::Image, url.clone()));
                    mutations.push(DomMutation::ResourceHint {
                        kind: ResourceKind::Image,
                        url,
                    });
                }
            }
            "script" => {
                if let Some(src) = attrs.get("src") {
                    let url = crate::html::resolve_url(src, &self.base_url);
                    self.discovered_resources.push((ResourceKind::Script, url));
                }
            }
            "video" => {
                if let Some(poster) = attrs.get("poster") {
                    let url = crate::html::resolve_url(poster, &self.base_url);
                    self.discovered_resources
                        .push((ResourceKind::Image, url.clone()));
                    mutations.push(DomMutation::ResourceHint {
                        kind: ResourceKind::Image,
                        url,
                    });
                }
            }
            _ => {}
        }
    }
}

fn is_html_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            // HTML "in frameset": insert a frame, then immediately pop it.
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn split_text_pending_reference(text: &str) -> (&str, &str) {
    let Some(start) = text.rfind('&') else { return (text, ""); };
    let suffix = &text[start + 1..];
    let pending = if let Some(number) = suffix.strip_prefix('#') {
        if let Some(hex) = number.strip_prefix('x').or_else(|| number.strip_prefix('X')) {
            hex.bytes().all(|byte| byte.is_ascii_hexdigit())
        } else {
            number.bytes().all(|byte| byte.is_ascii_digit())
        }
    } else {
        suffix.len() < crate::html::entities::MAX_NAME_LEN
            && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    };
    if pending { text.split_at(start) } else { (text, "") }
}

#[cfg(test)]
thread_local! {
    static RAW_TEXT_CLOSE_CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn split_raw_text_pending_close<'a>(text: &'a str, close: &str) -> (&'a str, &'a str) {
    let mut keep_start = text.len();
    let mut tail_start = text.len().saturating_sub(close.len().saturating_sub(1));
    while !text.is_char_boundary(tail_start) { tail_start += 1; }
    for (offset, _) in text[tail_start..].char_indices() {
        #[cfg(test)]
        RAW_TEXT_CLOSE_CANDIDATES.with(|count| count.set(count.get() + 1));
        let start = tail_start + offset;
        let suffix = &text[start..];
        if ascii_prefix_eq_ignore_case(close, suffix) {
            keep_start = start;
            break;
        }
    }
    text.split_at(keep_start)
}

fn ascii_prefix_eq_ignore_case(whole: &str, prefix: &str) -> bool {
    whole
        .as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

#[cfg(test)]
mod tests {
    fn owned_chunk_mutations(mutations: Vec<super::DomMutation>) -> Vec<String> {
        mutations.into_iter().map(|mutation| match mutation {
            super::DomMutation::InsertElement { parent_path, path, tag, attributes, parser_owned_stylesheet } => {
                let mut attributes: Vec<_> = attributes.into_iter().collect();
                attributes.sort_by(|a, b| a.0.cmp(&b.0));
                format!("insert:{parent_path:?}:{path:?}:{tag}:{attributes:?}:{parser_owned_stylesheet}")
            }
            super::DomMutation::SetRootAttributes { attributes } => {
                let mut attributes: Vec<_> = attributes.into_iter().collect();
                attributes.sort_by(|a, b| a.0.cmp(&b.0));
                format!("root:{attributes:?}")
            }
            other => format!("{other:?}"),
        }).collect()
    }

    #[test]
    fn streaming_owned_chunks_match_borrowed_at_every_unicode_boundary() {
        let source = concat!(
            "<!doctype html><html lang=en><head><title>\u{20ac}&amp;\u{6f22}</title>",
            "<style>p{content:'\u{20ac}&amp;'}/*</wrong>*/</style>",
            "<script>const x='<p>&amp;\u{1f642}';</script></head>",
            "<body><!--\u{6f22}--><p title='a>b'>&amp;&#x1f642; &unfinished",
            "</p><textarea>\u{20ac}&lt;\u{6f22}</textarea><img src='hero.png'></body></html>"
        );
        let compare = |chunks: Vec<&str>| {
            let mut borrowed = super::StreamingParser::new("https://example.test/");
            let mut owned = super::StreamingParser::new("https://example.test/");
            for chunk in chunks {
                assert_eq!(owned_chunk_mutations(owned.feed_owned(chunk.to_string())),
                    owned_chunk_mutations(borrowed.feed_str(chunk)), "chunk={chunk:?}");
                assert_eq!(owned.buffer, borrowed.buffer);
            }
            assert_eq!(owned_chunk_mutations(owned.finish()), owned_chunk_mutations(borrowed.finish()));
            assert_eq!(format!("{:?}", owned.take_resource_hints()),
                format!("{:?}", borrowed.take_resource_hints()));
            assert_eq!(owned.buffer, borrowed.buffer);
        };
        for split in (0..=source.len()).filter(|&at| source.is_char_boundary(at)) {
            compare(vec![&source[..split], &source[split..]]);
        }
        let boundaries: Vec<_> = source.char_indices().map(|(at, _)| at)
            .chain(std::iter::once(source.len())).collect();
        compare(boundaries.windows(2).map(|pair| &source[pair[0]..pair[1]]).collect());
    }

    #[test]
    fn streaming_owned_chunks_adopt_empty_buffer_and_append_partial_tokens() {
        let mut parser = super::StreamingParser::new("");
        parser.buffer = String::with_capacity(128);
        let mut chunk = String::with_capacity(512);
        chunk.push_str("<p>\u{20ac}&amp;</p><img title='");
        let allocation = chunk.as_ptr();
        let capacity = chunk.capacity();
        parser.feed_owned(chunk);
        assert_eq!(parser.buffer.as_ptr(), allocation);
        assert_eq!(parser.buffer.capacity(), capacity);
        assert_eq!(parser.buffer, "<img title='");
        parser.feed_owned("\u{6f22}'>".into());
        assert_eq!(parser.buffer.as_ptr(), allocation,
            "pending tokens append into the retained allocation");
        assert!(parser.buffer.is_empty());
        let mut next = String::with_capacity(256);
        next.push_str("<script>\u{1f642}</scr");
        let next_allocation = next.as_ptr();
        parser.feed_owned(next);
        assert_eq!(parser.buffer.as_ptr(), next_allocation);
        assert_eq!(parser.buffer, "</scr");
        parser.feed_owned("ipt>".into());
        assert!(parser.buffer.is_empty());
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn raw_text_close_suffix_matches_full_scan_at_unicode_boundaries() {
        fn reference<'a>(text: &'a str, close: &str) -> (&'a str, &'a str) {
            let start = text.char_indices().find_map(|(start, _)| {
                let suffix = &text[start..];
                (suffix.len() < close.len() && super::ascii_prefix_eq_ignore_case(close, suffix))
                    .then_some(start)
            }).unwrap_or(text.len());
            text.split_at(start)
        }
        for close in ["</script>", "</style>", "</title>", ""] {
            for prefix in ["", "plain text", "é漢🙂", "</wrong>", "<<<<"] {
                let text = format!("{prefix}{}", close.to_ascii_uppercase());
                for end in (0..=text.len()).filter(|end| text.is_char_boundary(*end)) {
                    assert_eq!(super::split_raw_text_pending_close(&text[..end], close),
                        reference(&text[..end], close), "{close:?} at {end}");
                }
            }
        }
    }

    #[test]
    fn raw_text_close_suffix_work_is_bounded_by_delimiter_not_chunk_size() {
        let text = format!("{}é漢🙂</ScR", "x".repeat(1024 * 1024));
        super::RAW_TEXT_CLOSE_CANDIDATES.with(|count| count.set(0));
        let (ready, pending) = super::split_raw_text_pending_close(&text, "</script>");
        assert_eq!(pending, "</ScR");
        assert_eq!(ready.len() + pending.len(), text.len());
        let candidates = super::RAW_TEXT_CLOSE_CANDIDATES.with(std::cell::Cell::get);
        assert!(candidates <= "</script>".len() - 1, "visited {candidates} suffixes");
    }

    #[test]
    fn streamed_table_containers_publish_and_retain_ids_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(640.0, 480.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>table{border-spacing:0}#t>tbody>tr>td{padding:5px}</style><table id=t><tr><td id=a>A</td></tr>"#);
        frame.update_frame();
        let body = frame.doc.query_selector("#t > tbody").unwrap();
        let a = frame.doc.get_element_by_id("a").unwrap();
        assert_eq!(frame.doc.query_selector("#t > tbody > tr > td"), Some(a));
        assert_eq!(frame.doc.computed_style_property_current(a, "padding-top"), "5px");
        frame.feed_html_chunk(br#"<tr><td id=b>B</td></tr>"#);
        frame.update_frame();
        assert_eq!(frame.doc.query_selector("#t > tbody"), Some(body));
        assert_eq!(frame.doc.get_element_by_id("a"), Some(a));
        assert_eq!(frame.doc.query_selector_all("#t > tbody").len(), 1);
        assert_eq!(frame.doc.query_selector_all("#t > tbody > tr").len(), 2);
        frame.feed_html_chunk(br#"</table><table id=other><td id=c>C"#);
        frame.update_frame();
        assert_eq!(frame.doc.query_selector("#other > tbody > tr > td"), frame.doc.get_element_by_id("c"));
    }

    #[test]
    fn streamed_table_containers_handle_omitted_closes_and_group_boundaries() {
        let mut frame = crate::frame::EngineFrame::empty(640.0, 480.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<table id=t><thead><tr><th id=a>A<tbody><td id=b><b>B<tr><td id=c>C<tfoot><td id=d>D</table>"#);
        frame.update_frame();
        for (selector, id) in [
            ("#t > thead > tr > th", "a"),
            ("#t > tbody > tr:first-child > td", "b"),
            ("#t > tbody > tr:nth-child(2) > td", "c"),
            ("#t > tfoot > tr > td", "d"),
        ] {
            assert_eq!(frame.doc.query_selector(selector), frame.doc.get_element_by_id(id), "{selector}");
        }
        assert_eq!(frame.doc.query_selector_all("#t > tbody").len(), 1);
    }

    #[test]
    fn streamed_table_containers_group_columns_without_crossing_nested_tables() {
        let mut frame = crate::frame::EngineFrame::empty(640.0, 480.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<table id=outer><col id=one>"#);
        frame.update_frame();
        let group = frame.doc.query_selector("#outer > colgroup").unwrap();
        frame.feed_html_chunk(br#"<col id=two><tr><td id=cell><table id=inner><tr><td id=nested>N</td></tr></table></td></tr></table>"#);
        frame.update_frame();
        assert_eq!(frame.doc.query_selector("#outer > colgroup"), Some(group));
        assert_eq!(frame.doc.query_selector_all("#outer > colgroup > col").len(), 2);
        assert_eq!(frame.doc.query_selector("#outer > tbody > tr > td > #inner"), frame.doc.get_element_by_id("inner"));
        assert_eq!(frame.doc.query_selector("#inner > tbody > tr > td"), frame.doc.get_element_by_id("nested"));
        assert_eq!(frame.doc.query_selector_all("#outer > tbody").len(), 1);
    }

    #[test]
    fn streamed_table_containers_ignore_end_tags_outside_inner_table_scope() {
        let mut frame = crate::frame::EngineFrame::empty(640.0, 480.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<table id=outer><thead><tr><td><table id=inner></thead><tr><td id=nested>N</td></tr></table></td></tr></thead><tbody><tr><td id=after>A</td></tr></tbody></table>"#);
        frame.update_frame();
        assert_eq!(frame.doc.query_selector("#outer > thead > tr > td > #inner > tbody > tr > td"), frame.doc.get_element_by_id("nested"));
        assert_eq!(frame.doc.query_selector("#outer > tbody > tr > td"), frame.doc.get_element_by_id("after"));
    }

    #[test]
    fn document_base_changes_resource_discovery_at_every_chunk_boundary() {
        use super::{DomMutation, StreamingParser};
        let source = "<head><link rel=stylesheet href=before.css><base target=_blank><base href=/><base href=https://ignored.test/><link rel=stylesheet href=after.css></head>";
        for split in 0..=source.len() {
            let mut parser = StreamingParser::new("https://example.test/ar/details/page");
            let mut events = parser.feed_str(&source[..split]);
            events.extend(parser.feed_str(&source[split..]));
            events.extend(parser.finish());
            let urls: Vec<_> = events.iter().filter_map(|event| match event {
                DomMutation::StylesheetHint { url, .. } => Some(url.as_str()),
                _ => None,
            }).collect();
            assert_eq!(urls, ["https://example.test/ar/details/before.css", "https://example.test/after.css"], "split {split}");
            assert_eq!(events.iter().filter(|event| matches!(event, DomMutation::SetBaseUrl { .. })).count(), 1);
            assert_eq!(parser.base_url, "https://example.test/");
        }
    }

    #[test]
    fn document_base_ignores_inert_content_and_rejects_forbidden_schemes() {
        use super::{DomMutation, StreamingParser};
        for prefix in ["<template><base href=https://ignored.test/></template>",
            "<svg><base href=https://ignored.test/></svg>"] {
            let mut parser = StreamingParser::new("https://example.test/nested/page");
            let events = parser.feed_str(&format!("{prefix}<base href=/assets/><link rel=stylesheet href=site.css>"));
            assert!(events.iter().any(|event| matches!(event, DomMutation::StylesheetHint { url, .. } if url == "https://example.test/assets/site.css")));
        }
        for href in ["javascript:alert(1)", "data:text/html,blocked", "http://[invalid"] {
            let mut parser = StreamingParser::new("https://example.test/nested/page");
            parser.feed_str(&format!("<base href='{href}'><base href='/ignored/'>"));
            assert_eq!(parser.base_url, "https://example.test/nested/page");
        }
    }

    #[test]
    fn document_base_reaches_buffered_and_streamed_documents_without_changing_location() {
        let url = "https://example.test/ar/details/page";
        let source = "<head><base href=/assets/><base href=/ignored/></head><body><a id=next href=next.html>Next</a>";
        let doc = crate::parse_html_with_base(source, url);
        assert_eq!(doc.base_url, "https://example.test/assets/");
        assert_eq!(doc.navigation_url.as_deref(), Some(url));
        let mut frame = crate::frame::EngineFrame::empty(640.0, 480.0);
        frame.start_streaming(url);
        frame.feed_html_chunk(source.as_bytes());
        assert_eq!(frame.doc.base_url, doc.base_url);
        assert_eq!(frame.doc.navigation_url.as_deref(), Some(url));
        assert!(frame.doc.get_element_by_id("next").is_some());
    }

    #[test]
    fn document_base_resource_hook_observes_only_accepted_base() {
        let url = "https://example.test/nested/page";
        let base = std::rc::Rc::new(std::cell::RefCell::new(url.to_string()));
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hook_base = base.clone();
        let hook_observed = observed.clone();
        let doc = crate::html::public_api::parse_html_with_resource_hooks_defer_cascade(
            "<head><template><base href='/ignored/'></template><base href='/assets/'><base href='/later/'></head><body><img src='image.png'>",
            url, base, move |tag, _| {
                if tag == "img" { hook_observed.borrow_mut().push(hook_base.borrow().clone()); }
            },
        );
        assert_eq!(doc.base_url, "https://example.test/assets/");
        assert_eq!(&*observed.borrow(), &["https://example.test/assets/"]);
    }

    #[test]
    fn streaming_character_references_preserve_every_split_and_eof() {
        let text = "caf\u{e9} &amp; \u{20ac} &notin; &notit; &#169; &#x1F600; &#128 &#x80 &#00000000000000000000065; &unknown; &amp";
        let expected = crate::html::decode_entities(text);
        assert!(expected.starts_with("caf\u{e9} & \u{20ac}"));
        for tag in ["p", "title"] {
            for close in [false, true] {
                let html = format!("<{tag}>{text}{}", if close { format!("</{tag}>") } else { String::new() });
                for split in html.char_indices().map(|(index, _)| index).chain(std::iter::once(html.len())) {
                    let mut parser = super::StreamingParser::new("about:entities");
                    let mut mutations = parser.feed_str(&html[..split]);
                    mutations.extend(parser.feed_str(&html[split..]));
                    mutations.extend(parser.finish());
                    let actual = if tag == "title" {
                        mutations.iter().filter_map(|mutation| match mutation {
                            super::DomMutation::TitleChanged { title } => Some(title.clone()), _ => None,
                        }).last().unwrap()
                    } else {
                        mutations.iter().filter_map(|mutation| match mutation {
                            super::DomMutation::AppendText { text, .. }
                                | super::DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()), _ => None,
                        }).collect::<String>()
                    };
                    assert_eq!(actual, expected, "{tag}, close={close}, split={split}");
                }
            }
        }
    }

    #[test]
    fn streaming_character_references_do_not_delay_ready_text_or_decode_raw_css() {
        let mut parser = super::StreamingParser::new("about:entities");
        let early = parser.feed_str("<p>Ready &am");
        assert!(early.iter().any(|mutation| matches!(mutation, super::DomMutation::AppendText { text, .. } if text == "Ready ")));
        assert_eq!(parser.buffer, "&am");
        let later = parser.feed_str("p; now</p><style>p{content:'&am");
        assert!(later.iter().any(|mutation| matches!(mutation, super::DomMutation::AppendTextContinuation { text, .. } if text == "& now")));
        let css = parser.feed_str("p;'}</style>");
        assert!(css.iter().any(|mutation| matches!(mutation, super::DomMutation::AddStylesheet { css, .. } if css == "p{content:'&amp;'}")));
        assert!(parser.buffer.is_empty());
    }

    use super::*;

    #[test]
    fn streaming_resumed_attribute_keeps_early_content_and_later_raw_text() {
        let mut parser = StreamingParser::new("https://example.test/");
        let early =
            parser.feed_str("<html><head></head><body><p id=first>Ready</p><div data-payload='");
        assert!(early.iter().any(|mutation| matches!(
            mutation, DomMutation::AppendText { text, .. } if text == "Ready"
        )));
        assert!(parser.can_paint());
        let payload = "inbox>\u{130}\0/ &amp; quoted";
        for ch in payload.chars() {
            let mut encoded = [0; 4];
            let pending = parser.feed_str(ch.encode_utf8(&mut encoded));
            assert!(pending.is_empty());
        }
        let late = parser.feed_str(
            "' DATA-payload=ignored id=late><style>p{color:red}</StYlE><script>fake='<img src=bad>'</ScRiPt><img src='real.png'></div></body></html>",
        );
        assert!(late.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, attributes, .. }
                if tag == "div"
                    && attributes.get("id").is_some_and(|value| value == "late")
                    && attributes.get("data-payload").is_some_and(|value| value == "inbox>\u{130}\0/ & quoted")
        )));
        assert!(late.iter().any(|mutation| matches!(
            mutation, DomMutation::AddStylesheet { css, .. } if css == "p{color:red}"
        )));
        let images: Vec<_> = late
            .iter()
            .filter_map(|mutation| match mutation {
                DomMutation::ResourceHint {
                    kind: ResourceKind::Image,
                    url,
                } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(images, ["https://example.test/real.png"]);
        assert!(parser.buffer.is_empty());
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn streaming_raw_text_ascii_closes_preserve_unicode_byte_offsets_across_chunks() {
        for (tag, close, content) in [
            (
                "script",
                "ScRiPt",
                "const s='\u{130}\u{130}\u{130}'; const fake=\"<img src='fake.png'>\";",
            ),
            (
                "style",
                "StYlE",
                "/*\u{130}\u{130}\u{130}<img src='fake.png'>*/body{color:red}",
            ),
            ("title", "TiTlE", "\u{130}\u{130}\u{130} Inbox"),
        ] {
            let html = format!(
                "<html><head><{tag}>{content}</{close}><link rel='stylesheet' href='critical.css'></head><body><div id='useful'>Ready</div><img src='hero.png'></body></html>"
            );
            for split in (0..=html.len()).filter(|&split| html.is_char_boundary(split)) {
                let mut parser = StreamingParser::new("https://example.test/");
                let mut mutations = parser.feed_str(&html[..split]);
                mutations.extend(parser.feed_str(&html[split..]));
                mutations.extend(parser.finish());
                assert!(
                    mutations.iter().any(|mutation| matches!(
                        mutation,
                        DomMutation::InsertElement { tag, attributes, .. }
                            if tag == "div" && attributes.get("id").is_some_and(|id| id == "useful")
                    )),
                    "{tag} split {split}: following body element lost"
                );
                let hints: Vec<_> = mutations
                    .iter()
                    .filter_map(|mutation| match mutation {
                        DomMutation::StylesheetHint { url, .. }
                        | DomMutation::ResourceHint { url, .. } => Some(url.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    hints,
                    [
                        "https://example.test/critical.css",
                        "https://example.test/hero.png"
                    ],
                    "{tag} split {split}: raw-text boundary changed resource discovery"
                );
                if tag == "style" {
                    let css: Vec<_> = mutations
                        .iter()
                        .filter_map(|mutation| match mutation {
                            DomMutation::AddStylesheet { css, .. } => Some(css.as_str()),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(css, [content], "style split {split}: CSS payload changed");
                }
                if tag == "title" {
                    assert_eq!(
                        parser.title(),
                        content,
                        "title split {split}: title changed"
                    );
                    assert!(mutations.iter().any(|mutation| matches!(
                        mutation,
                        DomMutation::TitleChanged { title } if title == content
                    )));
                }
                assert!(parser.buffer.is_empty(), "{tag} split {split}");
                assert!(!parser.in_script && !parser.in_style && !parser.in_title);
            }
        }
    }

    #[test]
    fn streaming_dense_chunk_reuses_buffer_and_preserves_pending_tag() {
        let html = format!(
            "<html><head><link rel='stylesheet' href='critical.css'></head><body>{}<img src='",
            "<div>Inbox ready</div>".repeat(4096)
        );
        let mut parser = StreamingParser::new("https://example.test/");
        parser.buffer = String::with_capacity(html.len() + 64);
        let allocation = parser.buffer.as_ptr();
        let capacity = parser.buffer.capacity();
        let first = parser.feed_str(&html);
        assert_eq!(parser.buffer.as_ptr(), allocation);
        assert_eq!(parser.buffer.capacity(), capacity);
        assert_eq!(parser.buffer, "<img src='");
        assert_eq!(
            first
                .iter()
                .filter(|mutation| matches!(
                    mutation,
                    DomMutation::InsertElement { tag, .. } if tag == "div"
                ))
                .count(),
            4096
        );
        assert_eq!(
            first
                .iter()
                .filter(|mutation| matches!(
                    mutation,
                    DomMutation::AppendText { text, .. } if text == "Inbox ready"
                ))
                .count(),
            4096
        );
        assert!(first.iter().any(|mutation| matches!(
            mutation,
            DomMutation::StylesheetHint { url, .. }
                if url == "https://example.test/critical.css"
        )));
        let second = parser.feed_str("hero.png'></body></html>");
        assert!(second.iter().any(|mutation| matches!(
            mutation,
            DomMutation::ResourceHint { kind: ResourceKind::Image, url }
                if url == "https://example.test/hero.png"
        )));
        assert!(parser.buffer.is_empty());
        assert_eq!(parser.buffer.as_ptr(), allocation);
        assert_eq!(parser.buffer.capacity(), capacity);
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn streaming_buffer_cursor_preserves_raw_text_and_resources_at_chunk_boundaries() {
        fn relevant(mutations: Vec<DomMutation>) -> Vec<String> {
            mutations
                .into_iter()
                .filter_map(|mutation| match mutation {
                    DomMutation::AddStylesheet { .. }
                    | DomMutation::TitleChanged { .. }
                    | DomMutation::StylesheetHint { .. }
                    | DomMutation::ResourceHint { .. } => Some(format!("{mutation:?}")),
                    _ => None,
                })
                .collect()
        }

        let html = concat!(
            "<html><head><title>Inbox \u{20ac}</title>",
            "<style>body{color:red}/*\u{20ac}*/</style>",
            "<script>const fake=\"<img src='fake.png'>\";</script>",
            "<link rel='stylesheet' href='critical.css'></head>",
            "<body><!-- <img src='comment.png'> -->",
            "<img src='hero.png' title='a>b'></body></html>"
        );
        let mut whole = StreamingParser::new("https://example.test/");
        let mut mutations = whole.feed_str(html);
        mutations.extend(whole.finish());
        let expected = relevant(mutations);
        assert_eq!(expected.len(), 4);
        for split in (0..=html.len()).filter(|&split| html.is_char_boundary(split)) {
            let mut parser = StreamingParser::new("https://example.test/");
            let mut mutations = parser.feed_str(&html[..split]);
            mutations.extend(parser.feed_str(&html[split..]));
            mutations.extend(parser.finish());
            assert_eq!(relevant(mutations), expected, "split {split}");
            assert!(parser.buffer.is_empty());
        }
    }

    #[test]
    fn streaming_implicitly_closes_list_items_across_chunks() {
        let mut parser = StreamingParser::new("");
        let first = parser.feed_str("<ul><li>Facebook");
        let second = parser.feed_str("<li>X<li>YouTube</ul>");
        let items: Vec<_> = first
            .iter()
            .chain(second.iter())
            .filter_map(|mutation| match mutation {
                DomMutation::InsertElement {
                    tag,
                    parent_path,
                    path,
                    ..
                } if tag == "li" => Some((parent_path.clone(), path.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|item| item.0 == items[0].0));
        assert_eq!(items[0].1.last(), Some(&0));
        assert_eq!(items[1].1.last(), Some(&1));
        assert_eq!(items[2].1.last(), Some(&2));
    }

    #[test]
    fn streaming_svg_shapes_keep_animation_children() {
        let mut parser = StreamingParser::new("");
        let mut mutations = parser.feed_str("<svg><g><circle r='7'>");
        mutations.extend(parser.feed_str("<animateTransform type='scale' values='0;1;0' dur='1s'/></circle><path d='M0 0'/></g></svg>"));
        let path_for = |name: &str| {
            mutations
                .iter()
                .find_map(|m| match m {
                    DomMutation::InsertElement { tag, path, .. } if tag == name => {
                        Some(path.clone())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let parent_for = |name: &str| {
            mutations
                .iter()
                .find_map(|m| match m {
                    DomMutation::InsertElement {
                        tag, parent_path, ..
                    } if tag == name => Some(parent_path.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(parent_for("animatetransform"), path_for("circle"));
        assert_eq!(parent_for("path"), path_for("g"));
    }

    fn self_closing_element_paths(
        mutations: &[DomMutation],
    ) -> Vec<(String, Vec<usize>, Vec<usize>)> {
        mutations
            .iter()
            .filter_map(|mutation| match mutation {
                DomMutation::InsertElement {
                    parent_path,
                    path,
                    attributes,
                    ..
                } => attributes
                    .get("id")
                    .map(|id| (id.clone(), parent_path.clone(), path.clone())),
                _ => None,
            })
            .collect()
    }

    fn assert_self_closing_parent(
        elements: &[(String, Vec<usize>, Vec<usize>)],
        child: &str,
        parent: &str,
    ) {
        let child = elements.iter().find(|element| element.0 == child).unwrap();
        let parent = elements.iter().find(|element| element.0 == parent).unwrap();
        assert_eq!(child.1, parent.2, "wrong parent for {}", child.0);
    }

    /// HTML §13.2.6.5: `<b>` in SVG content pops the svg elements and
    /// lands beside the `<svg>`; inside `foreignObject` it stays, and a
    /// `font` without `color`/`face`/`size` stays an SVG child.
    #[test]
    fn streaming_html_tags_break_out_of_svg() {
        let html = "<div id='d'><svg id='s'><g id='g'><foreignObject id='fo'><span id='in'>i</span></foreignObject>\
            <font id='f'>f</font><b id='b'>x</b><rect id='r'/></g></svg></div>";
        let mut parser = StreamingParser::new("");
        let mut mutations = parser.feed_str(html);
        mutations.extend(parser.finish());
        let elements = self_closing_element_paths(&mutations);
        assert_self_closing_parent(&elements, "in", "fo");
        assert_self_closing_parent(&elements, "f", "g");
        assert_self_closing_parent(&elements, "b", "d");
    }

    #[test]
    fn streaming_svg_self_closing_siblings_survive_every_chunk_boundary() {
        let html = "<svg id='s'><rect id='a'/><rect id='b'/><path id='p'/><text id='t'>T</text><g id='g'><animate id='anim'/><circle id='c'/><circle id='container'><animate id='child'/></circle></g></svg><p id='after'>after</p>";
        let mut whole = StreamingParser::new("");
        let mut mutations = whole.feed_str(html);
        mutations.extend(whole.finish());
        let expected = self_closing_element_paths(&mutations);
        for child in ["a", "b", "p", "t", "g"] {
            assert_self_closing_parent(&expected, child, "s");
        }
        for child in ["anim", "c", "container"] {
            assert_self_closing_parent(&expected, child, "g");
        }
        assert_self_closing_parent(&expected, "child", "container");
        let svg = expected.iter().find(|element| element.0 == "s").unwrap();
        let after = expected
            .iter()
            .find(|element| element.0 == "after")
            .unwrap();
        assert_eq!(svg.1, after.1, "following HTML must be outside SVG");
        for split in 0..=html.len() {
            let mut parser = StreamingParser::new("");
            let mut mutations = parser.feed_str(&html[..split]);
            mutations.extend(parser.feed_str(&html[split..]));
            mutations.extend(parser.finish());
            assert_eq!(
                self_closing_element_paths(&mutations),
                expected,
                "split {split}"
            );
        }
        let mut parser = StreamingParser::new("");
        let mut mutations = Vec::new();
        for byte in html.as_bytes() {
            mutations.extend(parser.feed(&[*byte]));
        }
        mutations.extend(parser.finish());
        assert_eq!(self_closing_element_paths(&mutations), expected);
    }

    #[test]
    fn streaming_svg_image_keeps_foreign_name_but_html_alias_is_void() {
        let html = "<image id='html' src='a.png'><span id='after'>A</span><svg><image id='svg' href='b.png'/><rect id='next'/></svg>";
        for split in 0..=html.len() {
            let mut parser = StreamingParser::new("https://example.test/");
            let mut mutations = parser.feed_str(&html[..split]);
            mutations.extend(parser.feed_str(&html[split..]));
            mutations.extend(parser.finish());
            let tag = |id: &str| mutations.iter().find_map(|mutation| match mutation {
                DomMutation::InsertElement { tag, attributes, .. }
                    if attributes.get("id").is_some_and(|value| value == id) => Some(tag.as_str()),
                _ => None,
            }).unwrap();
            assert_eq!(tag("html"), "img");
            assert_eq!(tag("svg"), "image");
            let elements = self_closing_element_paths(&mutations);
            let parent = |id: &str| &elements.iter().find(|element| element.0 == id).unwrap().1;
            assert_eq!(parent("html"), parent("after"), "HTML img must not contain its next sibling");
            assert_eq!(parent("svg"), parent("next"));
        }
    }

    #[test]
    fn streaming_svg_integration_points_keep_html_slashes_ignored_and_allow_nested_svg() {
        for integration in ["foreignObject", "desc", "title"] {
            let html = format!(
                "<svg id='outer'><{integration} id='integration'><div id='html'/><span id='nested'>H</span><svg id='inner'><rect id='r1'/><rect id='r2'/></svg></div></{integration}><rect id='tail'/></svg><div id='plain'/><span id='plain-child'>P</span></div>"
            );
            for split in 0..=html.len() {
                let mut parser = StreamingParser::new("");
                let mut mutations = parser.feed_str(&html[..split]);
                mutations.extend(parser.feed_str(&html[split..]));
                mutations.extend(parser.finish());
                let elements = self_closing_element_paths(&mutations);
                for (child, parent) in [
                    ("integration", "outer"),
                    ("html", "integration"),
                    ("nested", "html"),
                    ("inner", "html"),
                    ("r1", "inner"),
                    ("r2", "inner"),
                    ("tail", "outer"),
                    ("plain-child", "plain"),
                ] {
                    assert_self_closing_parent(&elements, child, parent);
                }
                assert!(
                    !mutations
                        .iter()
                        .any(|mutation| matches!(mutation, DomMutation::TitleChanged { .. })),
                    "SVG title must not become the document title"
                );
            }
        }
    }

    #[test]
    fn streaming_svg_unquoted_slash_stays_in_value_at_every_chunk_boundary() {
        for (open, expected_value, self_closing) in [
            ("<g id='g' data-v=x/>", "x/", false),
            ("<g id='g' data-v=x//>", "x//", false),
            ("<g id='g' data-v=/>", "/", false),
            ("<g id='g' data-v=x/ >", "x/", false),
            ("<g id='g' data-v=x />", "x", true),
            ("<g id='g' data-v='x'/>", "x", true),
            ("<g id='g' data-v=\"x\"/>", "x", true),
            ("<g id='g' data-v='x/'/>", "x/", true),
        ] {
            let close = if self_closing { "" } else { "</g>" };
            let html = format!("<svg id='s'>{open}<rect id='r'/>{close}<rect id='tail'/></svg>");
            for split in 0..=html.len() {
                let mut parser = StreamingParser::new("");
                let mut mutations = parser.feed_str(&html[..split]);
                mutations.extend(parser.feed_str(&html[split..]));
                mutations.extend(parser.finish());
                let elements = self_closing_element_paths(&mutations);
                assert_self_closing_parent(&elements, "g", "s");
                assert_self_closing_parent(&elements, "r", if self_closing { "s" } else { "g" });
                assert_self_closing_parent(&elements, "tail", "s");
                let attrs = mutations
                    .iter()
                    .find_map(|mutation| match mutation {
                        DomMutation::InsertElement { attributes, .. }
                            if attributes.get("id").is_some_and(|id| id == "g") =>
                        {
                            Some(attributes)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(
                    attrs.get("data-v").map(String::as_str),
                    Some(expected_value),
                    "{open} split {split}"
                );
            }
        }
    }

    #[test]
    fn streaming_basic() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str("<html><head><title>Test</title></head>");
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::TitleChanged { title } if title == "Test"))
        );
    }

    #[test]
    fn streaming_chunked() {
        let mut parser = StreamingParser::new("");
        // Feed HTML in small chunks
        let m1 = parser.feed_str("<div cla");
        assert!(m1.is_empty()); // incomplete tag, buffered

        let m2 = parser.feed_str("ss='hello'>World</div>");
        assert!(
            m2.iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, .. } if tag == "div"))
        );
        assert!(
            m2.iter()
                .any(|m| matches!(m, DomMutation::AppendText { text, .. } if text == "World"))
        );
    }

    #[test]
    fn streaming_comment_with_gt_does_not_leak_tail_text() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str("<div>a<!--[if IE]>hidden<![endif]-->b</div>");
        let text: String = mutations
            .iter()
            .filter_map(|m| match m {
                DomMutation::AppendText { text, .. } | DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "ab");
        assert!(!text.contains("-->"));
    }

    #[test]
    fn streaming_preserves_inline_space_between_elements() {
        let mut parser = StreamingParser::new("");
        let mutations =
            parser.feed_str("<p><a href='/one'>Misti</a> is a <a href='/two'>volcano</a></p>");
        let text: String = mutations
            .iter()
            .filter_map(|m| match m {
                DomMutation::AppendText { text, .. } | DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(text, "Misti is a volcano");
    }

    #[test]
    fn streaming_preserves_inline_space_after_chunk_boundary() {
        let mut parser = StreamingParser::new("");
        let first = parser.feed_str("<p><a href='/one'>football</a>");
        let second = parser.feed_str(" <a href='/two'>defensive end</a></p>");
        let text: String = first
            .iter()
            .chain(second.iter())
            .filter_map(|m| match m {
                DomMutation::AppendText { text, .. } | DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(text, "football defensive end");
    }

    #[test]
    fn streaming_chunked_comment_waits_for_end_marker() {
        let mut parser = StreamingParser::new("");
        let first = parser.feed_str("<p>a<!--[if");
        assert!(
            first
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, .. } if tag == "p"))
        );
        assert!(
            first
                .iter()
                .any(|m| matches!(m, DomMutation::AppendText { text, .. } if text == "a"))
        );

        let second = parser.feed_str(" IE]>hidden<![endif]-->b</p>");
        let text: String = second
            .iter()
            .filter_map(|m| match m {
                DomMutation::AppendText { text, .. } | DomMutation::AppendTextContinuation { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "b");
        assert!(!text.contains("endif"));
        assert!(!text.contains("-->"));
    }

    #[test]
    fn streaming_resource_discovery() {
        let mut parser = StreamingParser::new("https://example.com");
        let mutations = parser.feed_str(
            r#"<head><link rel="stylesheet" href="/style.css"><img src="/logo.png"></head>"#,
        );
        let resources: Vec<_> = mutations
            .iter()
            .filter(|m| {
                matches!(
                    m,
                    DomMutation::ResourceHint { .. } | DomMutation::StylesheetHint { .. }
                )
            })
            .collect();
        assert!(resources.len() >= 2, "should discover stylesheet and image");
    }

    #[test]
    fn streaming_preserves_linked_stylesheet_media() {
        let mut parser = StreamingParser::new("https://example.com/");
        let mutations = parser.feed_str(
            r#"<link rel="stylesheet" href="dark.css" media="(prefers-color-scheme: dark)">"#,
        );
        assert!(mutations.iter().any(|mutation| matches!(
            mutation,
            DomMutation::StylesheetHint { url, media }
                if url == "https://example.com/dark.css"
                    && media == "(prefers-color-scheme: dark)"
        )));
    }

    #[test]
    fn streaming_image_submitter_discovers_src_before_document_completion() {
        let mut parser = StreamingParser::new("https://example.test/forms/");
        let mutations =
            parser.feed_str("<form><input type='IMAGE' src='../send.png' width=80 height=24>");
        assert!(!parser.is_finished());
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::ResourceHint { kind: ResourceKind::Image, url }
                if url == "https://example.test/send.png"
        )));
        let text = parser.feed_str("<input type=text src='../not-an-image.png'>");
        assert!(!text.iter().any(|mutation| matches!(
            mutation,
            DomMutation::ResourceHint {
                kind: ResourceKind::Image,
                ..
            }
        )));
    }

    #[test]
    fn streaming_disabled_stylesheets_do_not_become_active_resources() {
        for disabled in ["disabled", "disabled=\"\"", "disabled=\"false\""] {
            let mut parser = StreamingParser::new("https://example.com/");
            let mutations = parser.feed_str(&format!(
                "<head><link rel='stylesheet' href='dark.css' {disabled}></head>"
            ));
            assert!(
                !mutations
                    .iter()
                    .any(|mutation| matches!(mutation, DomMutation::StylesheetHint { .. }))
            );
            assert!(parser.discovered_resources.is_empty());
            assert!(parser.render_blocking.is_empty());
            assert!(
                mutations.iter().any(|mutation| matches!(
                    mutation,
                    DomMutation::InsertElement { tag, attributes, .. }
                        if tag == "link" && attributes.contains_key("disabled")
                )),
                "disabled links must remain in the DOM"
            );
        }
    }

    #[test]
    fn streaming_defers_responsive_image_selection_to_the_frame() {
        let mut parser = StreamingParser::new("https://example.com/news/");
        let mutations =
            parser.feed_str(r#"<img loading="lazy" data-src="post.webp" data-srcset="tiny.webp 320w, hero.webp 900w">"#);

        assert!(!mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::ResourceHint { kind: ResourceKind::Image, .. }
        )));
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::InsertElement { tag, attributes, .. }
                if tag == "img" && attributes.contains_key("data-srcset")
        )));
        let plain = parser.feed_str(r#"<img data-src="plain.webp">"#);
        assert!(plain.iter().any(|mutation| matches!(mutation,
            DomMutation::ResourceHint { kind: ResourceKind::Image, url }
                if url == "https://example.com/news/plain.webp"
        )));
    }

    #[test]
    fn streaming_does_not_speculate_unselected_picture_sources() {
        let mut parser = StreamingParser::new("https://example.com/news/");
        let mutations = parser.feed_str(
            r#"<picture><source type="image/webp" data-srcset="small.webp 320w, large.webp 900w"><img data-src="fallback.jpg"></picture>"#,
        );

        assert!(!mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::ResourceHint { kind: ResourceKind::Image, .. }
        )));
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::InsertElement { tag, attributes, .. }
                if tag == "source" && attributes.contains_key("data-srcset")
        )));
    }

    #[test]
    fn streaming_render_blocking() {
        let mut parser = StreamingParser::new("");
        parser.feed_str(r#"<head><link rel="stylesheet" href="/a.css">"#);
        assert!(!parser.can_paint(), "can't paint until CSS loads");
        parser.resource_loaded("https:///a.css"); // wrong URL
        assert!(!parser.can_paint());
        // The URL resolution makes this tricky — just verify the mechanism
    }

    #[test]
    fn streaming_inline_style() {
        let mut parser = StreamingParser::new("");
        let mutations =
            parser.feed_str("<style>.red { color: red; }</style><div class='red'>Hello</div>");
        assert!(
            mutations.iter().any(
                |m| matches!(m, DomMutation::AddStylesheet { css, .. } if css.contains("red"))
            )
        );
    }

    #[test]
    fn frame_void_streaming_preserves_siblings_across_chunk_boundaries() {
        let markup = "<frameset id=root><frame id=a><frameset id=nested><frame id=b><frame id=c></frameset><frame id=d></frameset>";
        for split in 0..=markup.len() {
            let mut parser = StreamingParser::new("");
            let mut mutations = parser.feed_str(&markup[..split]);
            mutations.extend(parser.feed_str(&markup[split..]));
            mutations.extend(parser.finish());
            let elements: Vec<_> = mutations.iter().filter_map(|mutation| {
                let DomMutation::InsertElement { tag, path, parent_path, attributes, .. } = mutation else { return None; };
                matches!(tag.as_str(), "frame" | "frameset")
                    .then(|| (attributes.get("id").unwrap().as_str(), path, parent_path))
            }).collect();
            assert_eq!(elements.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
                ["root", "a", "nested", "b", "c", "d"], "split {split}");
            for child in [1, 2, 5] {
                assert_eq!(elements[child].2, elements[0].1, "split {split}");
            }
            for child in [3, 4] {
                assert_eq!(elements[child].2, elements[2].1, "split {split}");
            }
            assert_ne!(elements[1].1, elements[2].1);
            assert_ne!(elements[3].1, elements[4].1);
        }
    }

    #[test]
    fn streaming_void_head_elements_do_not_swallow_body_content() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str(
            r#"<html><head><meta charset="utf-8"><link rel="stylesheet" href="/app.css"></head><body><main>Real</main></body></html>"#,
        );

        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, parent_path, .. } if tag == "body" && parent_path.is_empty())),
            "body should stay a root child, not become a child of meta/link"
        );
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, parent_path, .. } if tag == "main" && parent_path == &vec![1])),
            "main should be inserted under body after void head elements"
        );
    }

    #[test]
    fn streaming_unmatched_close_does_not_pop_body_or_head() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str(
            r#"<html><head><meta charset="utf-8"></span><title>T</title></head><body></span><main>Real</main></body></html>"#,
        );

        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, parent_path, .. } if tag == "main" && parent_path == &vec![1])),
            "an unmatched close tag must be ignored instead of popping body/html"
        );
    }

    #[test]
    fn streaming_script_raw_text_does_not_parse_fake_tags_before_body() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str(
            r#"<html><head><script>if (x < y) { document.write("<body>bad</body>"); }</script></head><body><main>Real</main></body></html>"#,
        );
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, parent_path, .. } if tag == "body" && parent_path.is_empty())),
            "the real body must remain a root child instead of being nested under script text"
        );
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, .. } if tag == "main")),
            "content after a script raw-text block should continue parsing normally"
        );
        // The source is the script's Text child (HTML §13.2.6.4.4), never
        // text of a rendered parent.
        let script = mutations.iter().find_map(|m| match m {
            DomMutation::InsertElement { tag, path, .. } if tag == "script" => Some(path.clone()),
            _ => None,
        }).expect("the script element");
        assert!(
            mutations.iter().all(|m| !matches!(
                m,
                DomMutation::AppendText { text, parent_path } if text.contains("document.write") && parent_path != &script
            )),
            "script raw text must not be emitted as visible DOM text"
        );
        assert!(mutations.iter().any(|m| matches!(m, DomMutation::AppendText { text, parent_path }
            if parent_path == &script && text == r#"if (x < y) { document.write("<body>bad</body>"); }"#)));
    }

    #[test]
    fn streaming_script_close_can_be_split_across_chunks() {
        let mut parser = StreamingParser::new("");
        parser.feed_str(r#"<html><head><script src="//cdn.example/app.js"></s"#);
        let mutations = parser.feed_str("cript></head><body><main>Real</main></body></html>");
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, parent_path, .. } if tag == "body" && parent_path.is_empty())),
            "a split script close must not trap body content under head/script"
        );
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, .. } if tag == "main"))
        );
    }

    #[test]
    fn streaming_script_checkpoints_preserve_source_and_buffer_order() {
        let mut parser = StreamingParser::new("");
        let (early, checkpoint) = parser.feed_until_html_script(
            "<!doctype html><script id=early>early = '<textarea>';</s",
        );
        assert!(checkpoint.is_none());
        let early_script = early.iter().find_map(|mutation| match mutation {
            DomMutation::InsertElement { tag, path, .. } if tag == "script" => Some(path),
            _ => None,
        }).unwrap();

        let (closed, checkpoint) = parser.feed_until_html_script(
            concat!(
                "cript><main id=later>Later</main><svg><script>foreign</script></svg>",
                "<script id=second>second();</script><script>unclosed",
            ),
        );
        assert_eq!(checkpoint.as_ref(), Some(early_script));
        assert!(matches!(
            closed.as_slice(),
            [DomMutation::AppendText { parent_path, text }, DomMutation::CloseElement]
                if parent_path == early_script && text == "early = '<textarea>';"
        ));
        assert!(!parser.body_started);
        assert!(parser.buffer_start > 0);

        let (body, checkpoint) = parser.feed_until_html_script("");
        let second = body.iter().find_map(|mutation| match mutation {
            DomMutation::InsertElement { path, attributes, .. }
                if attributes.get("id").is_some_and(|id| id == "second") => Some(path),
            _ => None,
        }).unwrap();
        assert_eq!(checkpoint.as_ref(), Some(second));
        assert!(body.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, .. } if tag == "body"
        )));
        assert!(body.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, .. } if tag == "main"
        )));
        assert!(matches!(body.last(), Some(DomMutation::CloseElement)));

        let (unclosed, checkpoint) = parser.feed_until_html_script("");
        assert!(checkpoint.is_none());
        assert_eq!(parser.buffer_start, 0);
        let unclosed = unclosed.iter().find_map(|mutation| match mutation {
            DomMutation::InsertElement { tag, path, .. } if tag == "script" => Some(path),
            _ => None,
        }).unwrap();
        assert!(parser.finish().iter().any(|mutation| matches!(
            mutation, DomMutation::AppendText { parent_path, text }
                if parent_path == unclosed && text == "unclosed"
        )));
    }

    #[test]
    fn streaming_script_checkpoint_implies_head_then_body_at_eof() {
        let source = "<html>
<meta charset=utf-8><style>body{color:green}</style><script>run();</script>";
        let mut parser = StreamingParser::new("");
        let (early, script) = parser.feed_until_html_script(source);
        let script = script.unwrap();
        let head = early.iter().find_map(|mutation| match mutation {
            DomMutation::InsertElement { tag, path, .. } if tag == "head" => Some(path),
            _ => None,
        }).unwrap();
        assert!(early.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, parent_path, path, .. }
                if tag == "script" && parent_path == head && path == &script
        )));
        assert!(early.iter().any(|mutation| matches!(
            mutation, DomMutation::AddStylesheet { css, .. } if css == "body{color:green}"
        )));
        assert!(!early.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, .. } if tag == "body"
        )));

        let (pending, checkpoint) = parser.feed_until_html_script("");
        assert!(pending.is_empty());
        assert!(checkpoint.is_none());
        let eof = parser.finish();
        assert!(eof.iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, parent_path, .. }
                if tag == "body" && parent_path.is_empty()
        )));

        let mut ordinary = StreamingParser::new("");
        assert!(!ordinary.feed_str(source).iter().any(|mutation| matches!(
            mutation, DomMutation::InsertElement { tag, .. } if tag == "head"
        )));
    }

    #[test]
    fn streaming_script_body_can_be_split_without_leaking_visible_text() {
        let mut parser = StreamingParser::new("");
        let first = parser.feed_str(r#"<body><script>window.__INITIAL_DATA__ = {"title":"#);
        let second = parser.feed_str(r#"Hello"}</script><main>Visible</main>"#);
        let script = first.iter().find_map(|m| match m {
            DomMutation::InsertElement { tag, path, .. } if tag == "script" => Some(path.clone()),
            _ => None,
        }).expect("the script element");
        // Only the script's own Text child carries the source, whole.
        assert!(second.iter().any(|m| matches!(m, DomMutation::AppendText { text, parent_path }
            if parent_path == &script && text == r#"window.__INITIAL_DATA__ = {"title":Hello"}"#)));
        assert!(
            first.iter().chain(second.iter()).all(|m| !matches!(
                m,
                DomMutation::AppendText { text, parent_path } if text.contains("__INITIAL_DATA__") && parent_path != &script
            )),
            "streamed script chunks must stay non-rendering"
        );
        assert!(
            second
                .iter()
                .any(|m| matches!(m, DomMutation::AppendText { text, .. } if text == "Visible"))
        );
    }

    #[test]
    fn streaming_style_close_can_be_split_across_chunks() {
        let mut parser = StreamingParser::new("");
        parser.feed_str("<style>body{color:green}</st");
        let mutations = parser.feed_str("yle><body><p>Styled</p></body>");
        assert!(mutations.iter().any(
            |m| matches!(m, DomMutation::AddStylesheet { css, .. } if css == "body{color:green}")
        ));
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::InsertElement { tag, .. } if tag == "body"))
        );
    }

    #[test]
    fn streaming_style_preserves_media_condition() {
        let mut parser = StreamingParser::new("");
        let mutations = parser
            .feed_str("<style media=\"(prefers-color-scheme: dark)\">body{color:white}</style>");
        assert!(mutations.iter().any(|mutation| matches!(
            mutation,
            DomMutation::AddStylesheet { media, .. }
                if media == "(prefers-color-scheme: dark)"
        )));
    }

    #[test]
    fn streaming_decodes_text_title_and_attribute_entities() {
        let mut parser = StreamingParser::new("");
        let mutations = parser
            .feed_str(r#"<title>A&#39;B</title><p title="C&#39;D">Tom &amp; Jerry &#x1F642;</p>"#);
        assert!(
            mutations
                .iter()
                .any(|m| matches!(m, DomMutation::TitleChanged { title } if title == "A'B")),
            "streaming title text should decode numeric entities"
        );
        assert!(mutations.iter().any(|m| {
            matches!(
                m,
                DomMutation::InsertElement { attributes, .. }
                    if attributes.get("title").is_some_and(|v| v == "C'D")
            )
        }));
        assert!(
            mutations.iter().any(
                |m| matches!(m, DomMutation::AppendText { text, .. } if text == "Tom & Jerry 🙂")
            ),
            "streaming visible text should use the same entity decoder as the full tokenizer"
        );
    }

    #[test]
    fn streaming_discovers_video_poster_as_image() {
        let mut parser = StreamingParser::new("https://example.com/watch/");
        let mutations = parser.feed_str(r#"<video poster="../hero.webp"></video>"#);
        assert!(mutations.iter().any(|m| {
            matches!(
                m,
                DomMutation::ResourceHint {
                    kind: ResourceKind::Image,
                    url
                } if url == "https://example.com/hero.webp"
            )
        }));
    }

    #[test]
    fn streaming_document_mode_is_published_once_before_elements() {
        let mut parser = StreamingParser::new("");
        assert!(
            parser
                .feed_str("<!-- lead --><!DOC")
                .iter()
                .all(|mutation| !matches!(mutation, DomMutation::SetDocumentMode { .. }))
        );
        let mutations = parser.feed_str("TYPE html><body><input></body><!DOCTYPE html>");
        assert!(matches!(
            mutations.first(),
            Some(DomMutation::SetDocumentMode { doctype: Some(_) })
        ));
        assert_eq!(
            mutations
                .iter()
                .filter(|mutation| matches!(mutation, DomMutation::SetDocumentMode { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn streaming_missing_doctype_selects_quirks_before_elements() {
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_str("<body><input><!DOCTYPE html>");
        assert!(matches!(
            mutations.first(),
            Some(DomMutation::SetDocumentMode { doctype: None })
        ));
        assert_eq!(
            mutations
                .iter()
                .filter(|mutation| matches!(mutation, DomMutation::SetDocumentMode { .. }))
                .count(),
            1
        );
    }

    /// Text the streamed `chunks` put inside the first `tag` element.
    fn streamed_element_text(chunks: &[&str], tag: &str) -> String {
        let mut parser = StreamingParser::new("");
        let mut mutations = Vec::new();
        for chunk in chunks { mutations.extend(parser.feed_str(chunk)); }
        mutations.extend(parser.finish());
        let path = mutations.iter().find_map(|mutation| match mutation {
            DomMutation::InsertElement { tag: inserted, path, .. } if inserted == tag => Some(path.clone()),
            _ => None,
        }).expect("element inserted");
        mutations.iter().filter_map(|mutation| match mutation {
            DomMutation::AppendText { parent_path, text }
                | DomMutation::AppendTextContinuation { parent_path, text } if *parent_path == path => Some(text.as_str()),
            _ => None,
        }).collect()
    }

    /// HTML §13.2.6.4.7: the line feed right after a `pre`, `listing` or
    /// `textarea` start tag is ignored, once, as the buffered parser does;
    /// CR LF and a lone CR stand for that LF (input preprocessing).
    #[test]
    fn streaming_drops_the_line_feed_after_pre_listing_and_textarea() {
        for tag in ["pre", "listing", "textarea"] {
            for (newline, kept) in [("\n", "a\nb"), ("\r\n", "a\nb"), ("\r", "a\nb")] {
                let html = format!("<body><{tag}>{newline}a\nb</{tag}>");
                assert_eq!(streamed_element_text(&[&html], tag), kept, "{tag} {newline:?}");
            }
            // Only one LF goes; a second one is content.
            assert_eq!(streamed_element_text(&[&format!("<{tag}>\n\nx</{tag}>")], tag), "\nx", "{tag}");
            // Not after other content.
            assert_eq!(streamed_element_text(&[&format!("<{tag}>x\ny</{tag}>")], tag), "x\ny", "{tag}");
        }
        assert_eq!(streamed_element_text(&["<pre><b>x</b>\ny</pre>"], "pre"), "\ny");
        assert_eq!(streamed_element_text(&["<div>\nx</div>"], "div"), "\nx");
    }

    /// Text reaches the tree as written (HTML §13.2.6); only the white space
    /// before the body starts is not body content.
    #[test]
    fn streaming_keeps_body_text_as_written() {
        let html = "<!doctype html>\n  lead\n  text<b>x</b>\n  <i>y</i>\t\n";
        assert_eq!(streamed_element_text(&[html], "body"), "lead\n  text\n  \t\n");
        assert_eq!(streamed_element_text(&["<!doctype html>\n ", " \n lead<b>x</b>"], "body"), "lead");
        assert_eq!(streamed_element_text(&["<b>x</b>\u{a0}<i>y</i>"], "body"), "\u{a0}");
    }

    /// The LF arriving in the next chunk (or split from its CR) is still the
    /// token right after the start tag.
    #[test]
    fn streaming_drops_the_pre_line_feed_across_chunk_boundaries() {
        for chunks in [&["<body><pre>", "\nab</pre>"][..], &["<body><pre>\n", "ab</pre>"],
            &["<body><pre>\r", "\nab</pre>"], &["<body><pre>", "\r\nab</pre>"],
            &["<body><pre>", "\n", "ab</pre>"], &["<body><pre", ">\nab</pre>"]] {
            assert_eq!(streamed_element_text(chunks, "pre"), "ab", "{chunks:?}");
        }
        // A CR LF split across chunks is one newline, not two.
        assert_eq!(streamed_element_text(&["<pre>\r", "\n\nab</pre>"], "pre"), "\nab");
        // After a split pair the window is closed.
        assert_eq!(streamed_element_text(&["<pre>a", "\nb</pre>"], "pre"), "a\nb");
        assert_eq!(streamed_element_text(&["<textarea>", "\nv</textarea>"], "textarea"), "v");
    }

    /// HTML §13.2.3.5: CR LF and lone CR reach the tree as one LF, in text
    /// and attribute values, also when a CR LF pair is split across chunks.
    #[test]
    fn streaming_normalizes_newlines_across_chunks() {
        assert_eq!(streamed_element_text(&["<div>a\r\nb\rc</div>"], "div"), "a\nb\nc");
        assert_eq!(streamed_element_text(&["<div>a\r", "\nb</div>"], "div"), "a\nb");
        assert_eq!(streamed_element_text(&["<div>a\r", "", "\nb</div>"], "div"), "a\nb");
        assert_eq!(streamed_element_text(&["<div>a\r", "\n\nb</div>"], "div"), "a\n\nb");
        assert_eq!(streamed_element_text(&["<div>a\r", "b</div>"], "div"), "a\nb");
        let mut parser = StreamingParser::new("");
        let mutations = parser.feed_owned("<p title='x\r\ny'>".into());
        assert!(mutations.iter().any(|mutation| matches!(mutation,
            DomMutation::InsertElement { attributes, .. } if attributes.get("title").map(String::as_str) == Some("x\ny"))));
    }

    /// HTML §13.2.5.2: `<textarea>` content is RCDATA: markup inside is
    /// text, character references decode, and the end tag may be split
    /// across chunks; the leading LF still goes.
    #[test]
    fn streaming_textarea_is_rcdata() {
        assert_eq!(streamed_element_text(&["<textarea><b>x</b> &amp; y</textarea>"], "textarea"), "<b>x</b> & y");
        assert_eq!(streamed_element_text(&["<textarea>\n<p>a", "</p></text", "area><p>after"], "textarea"), "<p>a</p>");
        assert_eq!(streamed_element_text(&["<textarea>", "\nv"], "textarea"), "v", "unclosed at EOF");
        let mut parser = StreamingParser::new("");
        let mut mutations = parser.feed_str("<textarea><i>t</i></textarea><i>after</i>");
        mutations.extend(parser.finish());
        let italics = mutations.iter().filter(|mutation|
            matches!(mutation, DomMutation::InsertElement { tag, .. } if tag == "i")).count();
        assert_eq!(italics, 1, "only the <i> after the textarea is an element");
    }

    /// HTML §13.2.6.4.7: `xmp`, `iframe`, `noembed` and `noframes` hold
    /// RAWTEXT (no markup, no character references); `plaintext` turns
    /// everything to the end of the input into text. Same table as the
    /// buffered tokenizer (`tokenizer::html_content_model`).
    #[test]
    fn streaming_raw_text_and_plaintext_content_models() {
        for tag in ["xmp", "iframe", "noembed", "noframes"] {
            assert_eq!(streamed_element_text(&[&format!("<body><{tag}><b>x</b>&amp;</{tag}>")], tag), "<b>x</b>&amp;", "{tag}");
            assert_eq!(streamed_element_text(&[&format!("<body><{tag}><i>a"), &format!("</i></{tag}")[..5], &format!("</i></{tag}>")[5..]], tag),
                "<i>a</i>", "{tag} split close");
        }
        assert_eq!(streamed_element_text(&["<body><xmp>\nx</xmp>"], "xmp"), "\nx", "no LF drop for xmp");
        assert_eq!(streamed_element_text(&["<body><plaintext><b>x", "</plaintext>&amp;</body>"], "plaintext"),
            "<b>x</plaintext>&amp;</body>");
        let mut parser = StreamingParser::new("");
        let mut mutations = parser.feed_str("<body><xmp><i>t</i></xmp><i>after</i>");
        mutations.extend(parser.finish());
        assert_eq!(mutations.iter().filter(|mutation|
            matches!(mutation, DomMutation::InsertElement { tag, .. } if tag == "i")).count(), 1);
    }

    #[test]
    fn streaming_finish() {
        let mut parser = StreamingParser::new("");
        parser.feed_str("<p>Partial");
        parser.finish();
        assert!(parser.is_finished());
    }
}
