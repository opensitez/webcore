//! `parse_html` and the other public entry points.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;

// ─── Public API ─────────────────────────────────────────────────────────────

/// Parse an HTML string into a Document.
/// Always produces: root = `html` with `body` child.
/// `base_url` is used to resolve relative image paths (pass "" for embedded HTML).
pub fn parse_html(html: &str) -> Document {
    parse_html_with_base(html, "")
}

/// Like `parse_html` but also accepts a base URL/path for resolving relative resources.
pub fn parse_html_with_base(html: &str, base_url: &str) -> Document {
    parse_html_with_hooks(html, base_url, |_, _| {})
}

/// Parse HTML with a host-registered tag hook.
///
/// `hook` is called for **every open tag** as it is parsed, receiving the tag
/// name (lowercase) and its attribute map.  The hook fires before the engine
/// processes the tag, so it is safe to kick off background work (e.g. fetching
/// a stylesheet referenced by a `<link>` tag) while the rest of the document
/// continues to parse.
///
/// ```ignore
/// let doc = parse_html_with_hooks(html, base_url, |tag, attrs| {
///     if tag == "link" && attrs.get("rel").map(|s| s == "stylesheet").unwrap_or(false) {
///         if let Some(href) = attrs.get("href") {
///             start_css_fetch(href);
///         }
///     }
/// });
/// ```
pub fn parse_html_with_hooks<F>(html: &str, base_url: &str, hook: F) -> Document
where
    F: FnMut(&str, &crate::dom::attrs::AttrMap) + 'static,
{
    parse_html_full(html, base_url, Some(Box::new(hook)), None, true, None)
}

pub(crate) fn parse_html_with_hooks_defer_cascade<F>(
    html: &str,
    base_url: &str,
    hook: F,
) -> Document
where
    F: FnMut(&str, &crate::dom::attrs::AttrMap) + 'static,
{
    parse_html_full(html, base_url, Some(Box::new(hook)), None, false, None)
}

pub(crate) fn parse_html_with_resource_hooks_defer_cascade<F>(
    html: &str,
    base_url: &str,
    resource_base: std::rc::Rc<std::cell::RefCell<String>>,
    hook: F,
) -> Document
where
    F: FnMut(&str, &crate::dom::attrs::AttrMap) + 'static,
{
    parse_html_full(html, base_url, Some(Box::new(hook)), None, false, Some(resource_base))
}

/// Parse HTML with both a tag hook and a script/noscript callback.
///
/// `on_script` is called for every `<script>` and `<noscript>` tag with
/// `(tag_name, attrs, raw_content)`.  Return `true` if your host handled it
/// (e.g. executed the script).  Return `false` to let the engine apply the
/// default: `<noscript>` fallback content is parsed as HTML. `<script>`
/// elements and their source text stay in the document regardless.
///
/// ```ignore
/// let doc = parse_html_with_scripts(html, base_url,
///     |tag, attrs| { /* open-tag hook */ },
///     |tag, attrs, content| {
///         if tag == "script" { my_js_engine.eval(content); true }
///         else { false } // let engine show noscript fallback
///     },
/// );
/// ```
pub fn parse_html_with_scripts<F, S>(html: &str, base_url: &str, hook: F, on_script: S) -> Document
where
    F: FnMut(&str, &crate::dom::attrs::AttrMap) + 'static,
    S: FnMut(&str, &crate::dom::attrs::AttrMap, &str) -> bool + 'static,
{
    parse_html_full(
        html,
        base_url,
        Some(Box::new(hook)),
        Some(Box::new(on_script)),
        true,
        None,
    )
}

fn parse_html_full(
    html: &str,
    base_url: &str,
    on_open_tag: Option<Box<dyn FnMut(&str, &crate::dom::attrs::AttrMap) + 'static>>,
    on_script: Option<Box<dyn FnMut(&str, &crate::dom::attrs::AttrMap, &str) -> bool + 'static>>,
    initial_cascade: bool,
    base_url_observer: Option<std::rc::Rc<std::cell::RefCell<String>>>,
) -> Document {
    // SVG blocks are now handled inline by the tokenizer/parser — no pre-pass needed.
    // This opt-in policy preserves the legacy raw callback contract. It does
    // not enable scripting: a declined noscript still follows disabled rules.
    let legacy_raw_noscript = on_script.is_some();
    let tokens = tokenize_with_noscript_policy(html, if legacy_raw_noscript {
        NoscriptTokenization::LegacyRawCallback
    } else { NoscriptTokenization::Markup });
    let mut parser = HtmlParser::new(tokens);
    parser.document_attributes = Some(DocumentAttributes::default());
    parser.legacy_raw_noscript = legacy_raw_noscript;
    parser.base_url = base_url.to_string();
    parser.base_url_observer = base_url_observer;
    parser.on_open_tag = on_open_tag;
    parser.on_script = on_script;

    // Always create html > body structure
    let mut html_box = parser.new_box("html");
    apply_property(
        std::sync::Arc::make_mut(&mut html_box.style),
        "display",
        "block",
    );

    let mut body_box = parser.new_box("body");
    apply_property(
        std::sync::Arc::make_mut(&mut body_box.style),
        "display",
        "block",
    );

    let mut body_children: Vec<WebCore> = Vec::new();
    let mut ol_counter = 0i32;

    while parser.pos < parser.tokens.len() {
        match parser.tokens.get(parser.pos).cloned() {
            None => break,
            Some(Token::Doctype(dt)) => {
                // ⛔ THIS is the loop a real document's doctype reaches — it
                // sits before `<html>`, so the element-level arm never sees
                // it. Only the FIRST counts; a second anywhere is a parse
                // error the spec ignores.
                if parser.doctype.is_none() {
                    parser.doctype = Some(dt);
                }
                parser.pos += 1;
            }
            Some(Token::Comment(data)) => {
                // A comment at document level is a NODE like any other. It was
                // dropped here even after comments became nodes elsewhere, so
                // `<p>x</p><!--c-->` lost its trailing comment.
                parser.pos += 1;
                // A comment BEFORE `<html>` is a child of the Document, not of
                // the body — and this tree has no document node to hold it, so
                // it is dropped rather than moved somewhere it does not belong.
                if parser.head_closed {
                    let mut node = parser.new_box("#comment");
                    node.text = data;
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "display", "none");
                    body_children.push(node);
                }
            }
            Some(Token::Text(t)) => {
                parser.pos += 1;
                insert_document_level_text(&mut parser, t, &mut body_children);
            }
            Some(Token::CloseTag { tag }) => {
                parser.pos += 1;
                if tag == "html" || tag == "body" {
                    if parser.on_script.is_none() {
                        break;
                    }
                    // The callback path still needs tokens after the document
                    // end tags. HTML's after-body modes reprocess later script
                    // tags in the body, including after an implied body.
                    parser.head_closed = true;
                    continue;
                }
                // `</p>` with nothing open inserts an empty paragraph — the
                // same rule as inside an element, and documents hit it at top
                // level too (`<p>a</p></p>` ends with an empty `<p>`).
                if tag == "p" {
                    parser.head_closed = true;
                    let mut node = parser.new_box("p");
                    apply_property(
                        std::sync::Arc::make_mut(&mut node.style),
                        "display",
                        default_display("p"),
                    );
                    body_children.push(node);
                }
            }
            Some(Token::OpenTag {
                tag,
                attrs,
                self_closing,
            }) => {
                parser.pos += 1;
                match tag.as_str() {
                    "html" => {
                        // Apply attrs to html box
                        parser.merge_document_attributes("html", &attrs);
                        apply_property(
                            std::sync::Arc::make_mut(&mut html_box.style),
                            "display",
                            "block",
                        );
                        apply_presentational_attrs(&mut html_box);
                        // Continue parsing html children
                        if !self_closing {
                            parse_html_children(
                                &mut parser,
                                &mut html_box,
                                &mut body_box,
                                &mut body_children,
                                &mut ol_counter,
                            );
                        }
                    }
                    "head" => {
                        if !parser.head_closed {
                            if !self_closing {
                                parse_head_content(&mut parser);
                            }
                            parser.head_closed = true;
                        }
                        // else: parse error, token ignored. Whatever follows
                        // is body content and falls through to the arms below
                        // on the next iteration.
                    }
                    "body" => {
                        parser.head_closed = true;
                        // Apply attrs to body box
                        parser.merge_document_attributes("body", &attrs);
                        apply_property(
                            std::sync::Arc::make_mut(&mut body_box.style),
                            "display",
                            "block",
                        );
                        apply_presentational_attrs(&mut body_box);
                        // Parse body children
                        if !self_closing {
                            parser.parse_children_into("body", &mut body_children, &mut ol_counter);
                        }
                    }
                    // Head content before any body content belongs to the
                    // IMPLIED head — see the matching arm in
                    // `parse_html_children`. Most of the example pages open
                    // with a bare `<style>` and no `<head>` at all, and it was
                    // landing in the body.
                    _ if !parser.head_closed && is_head_content_tag(&tag) => {
                        handle_head_tag(&mut parser, &tag, attrs, self_closing);
                    }
                    _ => {
                        // Content outside html/body goes into body, and ends
                        // the implied head.
                        parser.head_closed = true;
                        let had_pending = !parser.pending_format.is_empty();
                        let from = body_children.len();
                        parser.handle_tag(
                            tag,
                            attrs,
                            self_closing,
                            &mut body_children,
                            &mut ol_counter,
                        );
                        parser.reconstruct_into(&mut body_children, from, had_pending);
                    }
                }
            }
        }
    }

    body_box.children = body_children;
    if let Some(attributes) = parser.document_attributes.take() {
        html_box.attributes = attributes.html;
        body_box.attributes = attributes.body;
        apply_presentational_attrs(&mut html_box);
        apply_presentational_attrs(&mut body_box);
    }

    // `<head>` is optional in the MARKUP and mandatory in the TREE. HTML
    // §13.2.6's "before head" insertion mode inserts one whether or not the
    // source wrote it, which is why `document.head` always answers an element
    // in a browser — and why it answered `None` here for every document.
    //
    // It takes its display from the UA table like every other element — head
    // is already listed there as `none`, so nothing new is being decided here.
    // The element exists so the DOM can name it; the box draws nothing and
    // takes no space. Its CONTENTS are still consumed by the parser as before
    // — the title is lifted into `Document.title`, stylesheets into the
    // cascade — so this adds the container the spec requires without changing
    // what is rendered.
    let mut head_box = parser.new_box("head");
    apply_property(
        std::sync::Arc::make_mut(&mut head_box.style),
        "display",
        default_display("head"),
    );
    head_box.children = std::mem::take(&mut parser.head_children);

    // §13.2.6.4.19 "in frameset" — a `<frameset>` REPLACES the body: the
    // document element gets `head` and `frameset`, and there is no body at all.
    // The frameset was landing inside a body, so `document.body` answered an
    // element a frameset document does not have and the frames were nested a
    // level too deep.
    let frameset = body_box.children.iter().position(|c| c.tag == "frameset");
    if let Some(at) = frameset {
        let mut fs = body_box.children.remove(at);
        apply_property(std::sync::Arc::make_mut(&mut fs.style), "display", "block");
        html_box.children = vec![head_box, fs];
    } else {
        html_box.children = vec![head_box, body_box];
    }

    finish_parsed_document(parser, html_box, base_url, initial_cascade, crate::types::DocumentKind::Html)
}

/// The HTML fragment parsing algorithm (HTML §13.4) for an HTML `context`
/// element (local name), as the `innerHTML` setter runs it. The nodes come
/// back as the children of the result's `<body>` (its `<head>` is empty),
/// the shape `Document::set_inner_html` reads.
///
/// The context decides the tokenizer's initial state (step 4): a raw text,
/// RCDATA or PLAINTEXT context (`style`, `script`, `textarea`, `title`, …;
/// `tokenizer::html_content_model`) makes the whole markup one Text node
/// (references decoded for RCDATA; no end tag is "appropriate" with no
/// start tag seen). Otherwise the markup is parsed "in body" with no
/// element open: text is kept as written (no head, so leading white space
/// is content), and a `pre` context does not drop a leading LF (that rule
/// belongs to a `<pre>` start tag the parser itself sees, §13.2.6.4.7).
/// Head elements: see below.
/// Not modelled (htmlgaps.md): table/select/template contexts' insertion
/// modes, foreign (SVG/MathML) contexts, the context's form owner.
pub(crate) fn parse_html_fragment(html: &str, context: &str) -> Document {
    let mut parser = HtmlParser::new(Vec::new());
    parser.head_closed = true;
    let mut body_children: Vec<WebCore> = Vec::new();
    match html_content_model(context) {
        Some(model) => {
            let source = normalize_newlines(html);
            let text = if matches!(model, ContentModel::RcData) {
                decode_entities(&source)
            } else {
                source.into_owned()
            };
            if !text.is_empty() {
                let mut node = parser.new_box("#text");
                node.text = text;
                body_children.push(node);
            }
        }
        None => {
            parser.tokens = tokenize(html);
            // In body, `<meta>`/`<link>`/`<base>`/`<style>`/`<title>` are
            // inserted in place. The element-level parser drops a body
            // `<meta>`/`<link>`/`<base>` and moves a `<title>` to the head
            // (htmlgaps.md), so the leading run of them (with the white
            // space between) goes through the head rules into
            // `head_children`, in source order; `set_inner_html` puts the
            // head's children first.
            loop {
                match parser.tokens.get(parser.pos).cloned() {
                    Some(Token::OpenTag { tag, attrs, self_closing }) if is_head_content_tag(&tag) => {
                        parser.pos += 1;
                        handle_head_tag(&mut parser, &tag, attrs, self_closing);
                    }
                    Some(Token::Text(text)) if text.bytes().all(|b| matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')) => {
                        parser.pos += 1;
                        let mut node = parser.new_box("#text");
                        node.text = text;
                        parser.head_children.push(node);
                    }
                    _ => break,
                }
            }
            let mut ol_counter = 0i32;
            parser.parse_children_into("", &mut body_children, &mut ol_counter);
        }
    }
    let mut html_box = parser.new_box("html");
    apply_property(std::sync::Arc::make_mut(&mut html_box.style), "display", "block");
    let mut head_box = parser.new_box("head");
    apply_property(std::sync::Arc::make_mut(&mut head_box.style), "display", default_display("head"));
    head_box.children = std::mem::take(&mut parser.head_children);
    let mut body_box = parser.new_box("body");
    apply_property(std::sync::Arc::make_mut(&mut body_box.style), "display", "block");
    body_box.children = body_children;
    html_box.children = vec![head_box, body_box];
    finish_parsed_document(parser, html_box, "", true, crate::types::DocumentKind::Html)
}

/// Parse a standalone SVG document (an `image/svg+xml` resource): the whole
/// markup in XML mode (`HtmlParser::standalone_svg_root`), its outermost
/// `<svg>` the document element. No `<head>`, no `<body>`, no doctype node,
/// no-quirks. XML well-formedness errors are not reported: a resource that
/// fails to parse gives an empty root `<svg>`.
pub(crate) fn parse_svg_document_with_resource_hooks_defer_cascade<F>(
    markup: &str,
    base_url: &str,
    resource_base: std::rc::Rc<std::cell::RefCell<String>>,
    hook: F,
) -> Document
where
    F: FnMut(&str, &crate::dom::attrs::AttrMap) + 'static,
{
    let markup = markup.trim_start_matches('\u{feff}');
    let mut parser = HtmlParser::new(Vec::new());
    parser.base_url = base_url.to_string();
    parser.base_url_observer = Some(resource_base);
    parser.on_open_tag = Some(Box::new(hook));
    let root = parser.standalone_svg_root(markup);
    finish_parsed_document(parser, root, base_url, false, crate::types::DocumentKind::Xml)
}

/// The document over a finished tree: the passes that need the whole tree,
/// the arena wiring, the stylesheet, and the `Document` itself. `root` is
/// the document element (`<html>`, or an SVG document's `<svg>`).
fn finish_parsed_document(
    mut parser: HtmlParser,
    mut html_box: WebCore,
    document_url: &str,
    initial_cascade: bool,
    kind: crate::types::DocumentKind,
) -> Document {
    let xml = matches!(kind, crate::types::DocumentKind::Xml);
    // Blink's parser depth cap (see `depth_cap`): first, so that every pass
    // below sees a tree at most 513 deep.
    {
        let arena = &mut parser.arena;
        super::depth_cap::cap_parser_tree_depth(&mut html_box, 1, &mut |id| arena.free(crate::dom::arena::NodeId(id)));
    }

    // §13.2.6.4.9 — table structure. Runs on the finished tree rather than
    // inside the element stack because both halves need a table's PARENT:
    // foster parenting moves a node out to become the table's sibling, and it
    // has to happen before the rows are grouped or the stray content would be
    // sealed inside the `<tbody>` that grouping creates.
    // (HTML tree construction only: an XML document's tree is as written.)
    if !xml {
        normalize_tables(&mut html_box);
        unwrap_misplaced_table_parts(&mut html_box);
    }

    // Namespaces in XML §3: the `xml` prefix is bound to the XML namespace
    // in every XML document, so `xml:lang` declares the language there
    // (HTML §3.2.6.2). An XML tree built by the HTML parser (the probe's
    // XHTML mode, `xml_tree`) records that binding here.
    if xml_tree() {
        bind_xml_prefixed_attributes(&mut html_box);
    }

    // Wire arena parent-child relationships to mirror the WebCore tree.
    wire_arena_children(&mut parser.arena, &mut html_box);
    // Template contents (HTML §4.12.3), built beside the tree: wire each
    // fragment's subtree under its fragment node. A fragment whose template
    // was dropped (the depth cap above) went with it.
    let mut template_contents = std::collections::HashMap::new();
    for mut content in std::mem::take(&mut parser.template_contents) {
        if parser.arena.is_alive(crate::dom::arena::NodeId(content.node_id)) {
            wire_arena_children(&mut parser.arena, &mut content);
            template_contents.insert(content.node_id, content);
        }
    }
    if let Some(language) = parser.pragma_default_language.as_deref() {
        html_box.namespaces = crate::types::NamespaceMetadata::with_document_language(&html_box.namespaces, language);
    }
    if let Some(scheme) = parser.meta_color_scheme.as_deref() {
        html_box.namespaces = crate::types::NamespaceMetadata::with_page_color_scheme(&html_box.namespaces, scheme);
    }
    parser.arena.get_mut(crate::dom::arena::NodeId(html_box.node_id)).namespaces = html_box.namespaces.clone();

    // Build combined stylesheet (UA + document defaults + author)
    // An XML document is never in quirks mode (HTML §13.2 sets it only for
    // HTML documents), doctype or not.
    let quirks = if xml { crate::html::doctype::QuirksMode::NoQuirks }
        else { crate::html::doctype::quirks_mode(parser.doctype.as_ref()) };
    let mut stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(quirks);
    // Every at-rule travels with the rules (`Stylesheet::absorb_parsed_author`).
    stylesheet.absorb_parsed_author(std::mem::take(&mut parser.stylesheet));

    let title = parser.title.clone();
    let linked_stylesheets = parser.linked_stylesheets.clone();

    // The doctype becomes a real node so it has an id from the same space as
    // everything else, and `document.childNodes` can put it before `<html>`.
    let doctype_id = match &parser.doctype {
        Some(dt) => {
            parser
                .arena
                .create_doctype(&dt.name, &dt.public_id, &dt.system_id)
                .0
        }
        None => 0,
    };

    let mut doc = Document {
        root: html_box,
        stylesheet,
        title,
        base_url: parser.base_url.clone(),
        navigation_url: parser.base_href_seen.then(|| document_url.to_string()),
        document_hidden: false,
        arena: parser.arena,
        doctype: doctype_id,
        quirks,
        character_set: "UTF-8".to_string(),
        traversals: crate::dom::traversal::TraversalStore::new(),
        ranges: crate::dom::range::RangeStore::new(),
        highlights: Default::default(),
        top_layer: Vec::new(),
        view_transition: None,
        scoped_view_transitions: None,
        worklets: None,
        dialog_states: std::collections::HashMap::new(),
        listbox_anchors: std::collections::HashMap::new(),
        listbox_active_options: std::collections::HashMap::new(),
        suppress_range_updates: false,
        next_node_id: parser.next_node_id,
        node_index: std::collections::HashMap::new(),
        // The HTML parser's documents are HTML; an `image/svg+xml` one is XML.
        kind,
        layout_store: crate::layout::layout_box::LayoutStore::new(),
        pending_nodes: std::collections::HashMap::new(),
        template_contents,
        linked_stylesheets,
        document_stylesheets: parser.document_stylesheets,
        inline_stylesheet_cache: std::collections::HashMap::new(),
        async_inline_stylesheet_slots: std::collections::HashSet::new(),
        async_inline_stylesheet_requests: std::collections::HashMap::new(),
        dynamic_style_slots: std::collections::HashMap::new(),
        parser_style_slots: parser.inline_style_owners.iter().copied().collect(),
        disabled_style_slots: std::collections::HashSet::new(),
        resize_observers: None,
        disabled_shadow_style_owners: std::collections::HashMap::new(),
        constructed_sheets: Default::default(),
        style_slots_out_of_order: false,
        inline_declaration_blocks: Default::default(),
        media_query_lists: Default::default(),
        loaded_linked_stylesheets: std::collections::HashMap::new(),
        loaded_stylesheet_slots: std::collections::HashMap::new(),
        preserve_stylesheet_document_order: true,
        editor: crate::dom::Editor::new(),
        canvas_surfaces: crate::canvas::CanvasSurfaces::default(),
        media_states: crate::types::MediaStateMap::new(),
        event_targets: crate::dom::events::EventTargetMap::new(),
        custom_elements: crate::types::CustomElementRegistry::default(),
        scroll_x: 0.0,
        scroll_y: 0.0,
        scroll_action_serial: std::collections::HashMap::new(),
        anchor_scroll_deps: Vec::new(),
        popover_invokers: std::collections::HashMap::new(),
        timeline_scrolls: Vec::new(),
        scrollbar_drag: None,
        resize_drag: None,
        hovered_box: 0,
        hover_suppress_count: 0,
        active_box: 0,
        focused_box: 0,
        mousedown_target: 0,
        pointer_activation_target: None,
        pointer_snapshot: None,
        pointer_buttons: 0,
        touch_contacts: None,
        keyboard_activation_target: None,
        keyboard_space_target: 0,
        last_click_target: 0,
        last_click_time: None,
        drag_source: 0,
        drag_start_doc_pt: (0.0, 0.0),
        drag_active: false,
        visited_urls: std::collections::HashSet::new(),
        custom_validity: std::collections::HashMap::new(),
        validation_report: None,
        validation_report_dirty: false,
        validation_report_wake: None,
        viewport_w: 0.0,
        viewport_h: 0.0,
        device_pixel_ratio: 1.0,
        keyboard_focus: false,
        caret_blink_epoch: std::time::Instant::now(),
        open_select: 0,
        open_picker: 0,
        picker_calendar: None,
        picker_time: None,
        dropdown_hover_idx: -1,
        dropdown_scroll: 0.0,
        // Transient interaction state, like the two popups beside it: a freshly
        // parsed document is holding nothing.
        dragging_range: 0,
        range_drag_origin: String::new(),
        active_animations: Vec::new(),
        animation_sample_time: None,
        style_change_pending: (false, 0),
        finished_animations: Vec::new(),
        transition_states: std::collections::HashMap::new(),
        prev_styles: std::collections::HashMap::new(),
        transition_style_refs: std::collections::HashMap::new(),
        pseudo_effect_owners: std::collections::HashMap::new(),
        starting_style_rendered: Default::default(),
        animation_overrides: std::collections::HashMap::new(),
        custom_property_samples: Default::default(),
        custom_property_bases: std::collections::HashMap::new(),
        custom_property_cascaded: std::collections::HashMap::new(),
        animation_geometry_cache: Default::default(),
        animation_underlying_cache: Default::default(),
        use_instance_cache: Default::default(),
        use_instance_samples: Default::default(),
        needs_animation_frame: false,
        smooth_scrolls: Vec::new(),
        pending_scroll_events: Vec::new(),
        active_scroll_events: Vec::new(),
        running_scroll_steps: false,
        pending_scrollend_events: Vec::new(),
        tasks: std::collections::VecDeque::new(),
        user_scroll_end_deadlines: Vec::new(),
        scroll_state: Default::default(),
        scrollbar_drag_scrolled: false,
        content_visibility_auto_ids: Vec::new(),
        content_visibility_key: None,
        content_visibility_forced: 0,
        content_visibility_forced_nearest: false,
        content_visibility_smooth_target: 0,
        content_visibility_events: Vec::new(),
        hover_changed: false,
        hover_sensitive_nodes: std::collections::HashSet::new(),
        style_dirty: !initial_cascade,
        native_state_dirty: false,
        native_state_geometry_reusable: false,
        svg_structure_dirty: Vec::new(),
        prev_hovered_box: 0,
        pending_announcements: Vec::new(),
        live_region_snapshots: std::collections::HashMap::new(),
        live_regions_initialized: false,
        layout_generation: 0,
        document_serial: crate::types::document::next_document_serial(),
        font_usage_generation: 0,
        font_usage_wide_generation: 0,
        font_usage_changed_nodes: std::collections::HashMap::new(),
        scroll_height_cache: std::cell::Cell::new(None),
        scroll_width_cache: std::cell::Cell::new(None),
        paged_layout: None,
        pending_images: None,
        image_load_errors: Vec::new(),
        images_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        pending_stylesheets: None,
        stylesheet_publication: None,
        pending_stylesheet_base: None,
        on_form_event: None,
        on_navigate: None,
        on_title_change: None,
        on_dom_mutation: None,
        on_visibility_change: None,
    };

    // The parser's aggregate sheet shares parsed sheets by text; a
    // prelude-less `@scope` needs its owner's copy (css-cascade-6 §2.2.1,
    // `Document::scope_inline_slot_sheet`), so such a document assembles its
    // author sheet from the slots.
    if doc.stylesheet.has_implicit_scopes() {
        doc.rebuild_author_stylesheet_from_document_order();
    }

    // NOTE: External CSS fetching, cascade, layout, and image loading are
    // handled by the caller (lib.rs load_html_with_registry) which does
    // parallel CSS fetching and batch image loading. We only do a minimal
    // cascade here for the standalone parse_html / parse_html_with_base paths.
    //
    // Fetch local-only linked stylesheets (file:// paths).
    // Remote stylesheets are handled by lib.rs in parallel.
    // Each sheet is also kept as its slot's source, so an aggregate rebuild
    // (a media flip, a CSSOM edit) does not drop it.
    let linked_slots: Vec<(usize, String, String)> = doc.document_stylesheets.iter().enumerate()
        .filter_map(|(slot, sheet)| match sheet {
            crate::types::DocumentStylesheet::Linked { href, media } => Some((slot, href.clone(), media.clone())),
            crate::types::DocumentStylesheet::Inline { .. } => None,
        }).collect();
    for (slot, href, media) in &linked_slots {
        if !crate::css::media_query::evaluate_media_for_device_pixel_ratio(
            media, doc.viewport_w, doc.viewport_h, doc.device_pixel_ratio,
        ) {
            continue;
        }
        let url = resolve_url(href, &doc.base_url);
        if !url.starts_with("http://") && !url.starts_with("https://") && !url.is_empty() {
            if let Ok(css_text) = std::fs::read_to_string(&url) {
                // A local `<link>` is still an AUTHOR sheet.
                let mut sheet = crate::css::Stylesheet::default();
                sheet.parse_and_add_with_base(&css_text, &url);
                doc.stylesheet.append_fragment(sheet.clone());
                doc.loaded_stylesheet_slots.insert(*slot, sheet);
            }
        }
    }

    // Dimension-source hints participate in the first cascade, not a later
    // natural-size overwrite. Browser loading reselects for its actual viewport.
    resolve_picture_elements(&mut doc.root, &doc.base_url, 800.0, 600.0);
    if initial_cascade {
        // Apply cascade (basic pass — lib.rs re-runs with viewport dimensions)
        let root_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
        doc.stylesheet.rebuild_index();
        let target_id = doc.fragment_target_id();
        apply_cascade_vp_hover_target_url(
            &mut doc.root,
            &doc.stylesheet,
            None,
            root_font_px,
            0.0,
            0.0,
            0,
            false,
            &std::collections::HashSet::new(),
            target_id,
            &doc.base_url,
        );
    }

    number_lists(&mut doc.root);
    for details in parser.authored_open_details {
        if doc.is_connected(details) {
            doc.queue_details_toggle(details, true);
        }
    }
    doc.initialize_media_elements();
    doc.register_parser_style_owners();

    doc
}

/// Records each null-namespace `xml:`-prefixed attribute of an XML tree in
/// the XML namespace (see the caller). Iterative: the tree may be deep.
fn bind_xml_prefixed_attributes(root: &mut WebCore) {
    let mut stack: Vec<&mut WebCore> = vec![root];
    while let Some(node) = stack.pop() {
        let prefixed: Vec<(String, String)> = node.attributes.iter()
            .filter(|(name, _)| name.starts_with("xml:") && name.len() > 4)
            .filter(|(name, _)| node.namespaces.attribute_value(&node.attributes, None, name).is_some())
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        for (name, value) in prefixed {
            node.attributes.remove(&name);
            std::sync::Arc::make_mut(&mut node.namespaces).set_attribute(&mut node.attributes,
                crate::types::Namespace::Xml, &name, &value);
        }
        stack.extend(node.children.iter_mut());
    }
}
