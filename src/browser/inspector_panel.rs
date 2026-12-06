use super::*;
use std::collections::{HashSet, VecDeque};

const ROW_HEIGHT: f32 = 20.0;
const HEADER_HEIGHT: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind { Open, Close, Text }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TreeRow { node: u32, depth: usize, kind: RowKind, expandable: bool }

fn tree_rows(root: &WebCore, collapsed: &HashSet<u32>) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    let mut pending = vec![(root, 0, false)];
    while let Some((node, depth, closing)) = pending.pop() {
        if node.tag == "#text" && node.text.trim().is_empty() { continue; }
        if closing {
            rows.push(TreeRow { node: node.node_id, depth, kind: RowKind::Close, expandable: false });
            continue;
        }
        let children = || node.children.iter().chain(node.shadow_root.iter().flat_map(|root| root.children.iter()));
        let expandable = children().any(|child| child.tag != "#text" || !child.text.trim().is_empty());
        if node.node_id != 0 {
            rows.push(TreeRow { node: node.node_id, depth,
                kind: if node.tag == "#text" { RowKind::Text } else { RowKind::Open }, expandable });
        }
        if expandable && !collapsed.contains(&node.node_id) {
            if node.node_id != 0 { pending.push((node, depth, true)); }
            pending.extend(children().rev().map(|child| (child, depth + 1, false)));
        }
    }
    rows
}

struct Surface {
    renderer: Renderer,
    document: Option<Document>,
    html: String,
    pixels: Option<Pixmap>,
    dimensions: (u32, u32, u32),
    scroll: f32,
    dirty: bool,
    #[cfg(test)]
    builds: usize,
}

impl Surface {
    fn new() -> Self {
        Self { renderer: Renderer::new_streaming_fonts(), document: None, html: String::new(),
            pixels: None, dimensions: (0, 0, 0), scroll: 0.0, dirty: true,
            #[cfg(test)] builds: 0 }
    }

    fn prepare(&mut self, html: String, width: u32, height: u32, scale: f32) {
        let dimensions = (width, height, scale.to_bits());
        if self.html != html || self.dimensions != dimensions || self.document.is_none() {
            self.renderer.invalidate_display_list();
            self.renderer.set_scale(scale);
            self.document = Some(self.renderer.load_html_vp(&html, width as f32 / scale, height as f32 / scale));
            self.html = html;
            self.dimensions = dimensions;
            self.pixels = Pixmap::new(width.max(1), height.max(1));
            self.dirty = true;
            #[cfg(test)] { self.builds += 1; }
        }
        if let Some(document) = self.document.as_mut() {
            let max = (document.cached_scroll_height() - height as f32 / scale).max(0.0);
            self.scroll = self.scroll.clamp(0.0, max);
            if document.scroll_y != self.scroll {
                document.scroll_y = self.scroll;
                self.renderer.invalidate_display_list();
                self.dirty = true;
            }
            if self.dirty && let Some(pixels) = self.pixels.as_mut() {
                pixels.fill(tiny_skia::Color::from_rgba8(30, 30, 30, 255));
                self.renderer.render(document, pixels, scale);
                self.dirty = false;
            }
        }
    }

    fn control_at(&self, x: f32, y: f32) -> Option<String> {
        let doc = self.document.as_ref()?;
        let hit = crate::layout::hit_test::point_to_hit_scrolled(&doc.root,
            (x, y + doc.scroll_y), (0.0, doc.scroll_y), 0)?;
        crate::dom::events::EventTargetMap::propagation_path(&doc.root, hit.node_id).into_iter().rev()
            .find_map(|(id, _)| doc.get_box_by_id(id)?.attributes.get("id")
                .filter(|id| id.starts_with("inspect-")).map(|id| id.to_string()))
    }
}

pub(crate) enum InspectorAction {
    Select(u32), Tab(u8), Close, Changed, Reveal(u32), Command(String),
    Edit { node: u32, name: String, value: String, attribute: bool, remove: bool },
}

struct Editor { name: String, value: String, attribute: bool }

pub(crate) struct InspectorPanel {
    tree: Surface,
    properties: Surface,
    rows: Vec<TreeRow>,
    collapsed: HashSet<u32>,
    scroll: f32,
    selected: u32,
    tab: u8,
    tree_height: f32,
    tool: u8,
    owns_recording: bool,
    recording: Option<crate::profile::Snapshot>,
    network_token: Option<u64>,
    network: Option<crate::network_log::Snapshot>,
    network_page: usize,
    network_selected: Option<u64>,
    editor: Option<Editor>,
    pub(crate) edit_error: Option<String>,
    picking: bool,
    pick_preview: Option<u32>,
    pick_release: bool,
    console: VecDeque<(String, String)>,
    console_cursor: usize,
    console_error_start: usize,
    console_error_count: usize,
}

impl InspectorPanel {
    pub(crate) fn new() -> Self {
        Self { tree: Surface::new(), properties: Surface::new(), rows: Vec::new(),
            collapsed: HashSet::new(), scroll: 0.0, selected: 0, tab: 0, tree_height: 0.0,
            tool: 0, owns_recording: false, recording: None,
            network_token: None, network: None, network_page: 0, network_selected: None,
            editor: None, edit_error: None, picking: false, pick_preview: None, pick_release: false,
            console: VecDeque::new(), console_cursor: 0, console_error_start: 0, console_error_count: 0 }
    }

    pub(crate) fn click(&mut self, x: f32, y: f32) -> Option<InspectorAction> {
        let control = if y < self.tree_height { self.tree.control_at(x, y) }
            else { self.properties.control_at(x, y - self.tree_height) }?;
        if control == "inspect-close" { return Some(InspectorAction::Close); }
        if control == "inspect-console-clear" {
            self.clear_console();
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-pick" {
            self.cancel_editor();
            self.picking = !self.picking;
            self.pick_preview = None;
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-reveal" { return Some(InspectorAction::Reveal(self.selected)); }
        if control == "inspect-edit-apply" || control == "inspect-edit-remove" {
            return self.commit_edit(control.ends_with("remove"));
        }
        if control == "inspect-edit-cancel" { self.editor = None; return Some(InspectorAction::Changed); }
        if control == "inspect-edit-name" || control == "inspect-edit-value" || control == "inspect-console-input" {
            let doc = self.properties.document.as_mut()?;
            let pt = (x, y - self.tree_height + doc.scroll_y);
            doc.process_mouse_event(HtmlEventType::MouseDown, pt, 0);
            doc.process_mouse_event(HtmlEventType::MouseUp, pt, 0);
            self.properties.dirty = true;
            self.properties.renderer.invalidate_display_list();
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-add-style" || control == "inspect-add-attribute" {
            self.editor = Some(Editor { name: String::new(), value: String::new(), attribute: control.ends_with("attribute") });
            self.edit_error = None;
            self.properties.scroll = 0.0;
            return Some(InspectorAction::Changed);
        }
        if control.starts_with("inspect-declaration-") || control.starts_with("inspect-attribute-") {
            let doc = self.properties.document.as_ref()?;
            let node = doc.get_box_by_id(doc.get_element_by_id(&control)?)?;
            self.editor = Some(Editor { name: node.attributes.get("data-edit-name")?.to_string(),
                value: node.attributes.get("data-edit-value")?.to_string(), attribute: node.attributes.contains_key("data-edit-attribute") });
            self.edit_error = None;
            self.properties.scroll = 0.0;
            return Some(InspectorAction::Changed);
        }
        if let Some(tool) = control.strip_prefix("inspect-tool-").and_then(|v| v.parse::<u8>().ok()) {
            self.tool = tool.min(3);
            self.editor = None;
            self.properties.scroll = 0.0;
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-record" {
            if self.tool == 2 {
                if let Some(token) = self.network_token.take() { self.network = crate::network_log::stop(token); }
                else {
                    self.network_token = crate::network_log::start();
                    if self.network_token.is_some() { self.network = None; self.network_page = 0; }
                }
                return Some(InspectorAction::Changed);
            }
            if self.owns_recording { self.stop_recording(); }
            else if !crate::profile::is_enabled() {
                crate::profile::enable();
                self.owns_recording = true;
                self.recording = None;
            }
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-refresh" {
            if self.tool == 2 {
                if let Some(token) = self.network_token { self.network = crate::network_log::snapshot(token); }
            } else if crate::profile::is_enabled() { self.recording = Some(crate::profile::snapshot()); }
            return Some(InspectorAction::Changed);
        }
        if let Some(id) = control.strip_prefix("inspect-request-").and_then(|id| id.parse().ok()) {
            self.network_selected = Some(id);
            self.properties.scroll = 0.0;
            return Some(InspectorAction::Changed);
        }
        if control == "inspect-network-prev" || control == "inspect-network-next" {
            self.network_page = if control.ends_with("prev") { self.network_page.saturating_sub(1) }
                else { self.network_page.saturating_add(1) };
            self.properties.scroll = 0.0;
            return Some(InspectorAction::Changed);
        }
        if let Some(index) = control.strip_prefix("inspect-tab-").and_then(|v| v.parse::<u8>().ok()) {
            return Some(InspectorAction::Tab(index));
        }
        if let Some(index) = control.strip_prefix("inspect-toggle-").and_then(|v| v.parse::<usize>().ok()) {
            let row = self.rows.get(index)?;
            if !self.collapsed.insert(row.node) { self.collapsed.remove(&row.node); }
            return Some(InspectorAction::Changed);
        }
        let index = control.strip_prefix("inspect-row-")?.parse::<usize>().ok()?;
        Some(InspectorAction::Select(self.rows.get(index)?.node))
    }

    pub(crate) fn editor_focused(&self) -> bool {
        (self.editor.is_some() || self.tool == 1)
            && self.properties.document.as_ref().is_some_and(|doc| doc.focused_box != 0)
    }

    pub(crate) fn blur_editor(&mut self) {
        if let Some(doc) = self.properties.document.as_mut() { doc.blur(doc.focused_box); }
    }

    pub(crate) fn cancel_editor(&mut self) { self.blur_editor(); self.editor = None; self.edit_error = None; }

    pub(crate) fn document_changed(&mut self) {
        self.cancel_editor();
        self.selected = 0;
        self.rows.clear();
        self.collapsed.clear();
        self.scroll = 0.0;
        self.properties.scroll = 0.0;
        self.cancel_pick();
        self.console_error_start = 0;
        self.console_error_count = 0;
    }

    pub(crate) fn picking(&self) -> bool { self.picking }
    pub(crate) fn highlight_node(&self, selected: u32) -> u32 { self.pick_preview.unwrap_or(selected) }
    pub(crate) fn preview_pick(&mut self, node: Option<u32>) -> bool {
        let changed = self.pick_preview != node;
        self.pick_preview = node;
        changed
    }
    pub(crate) fn cancel_pick(&mut self) { self.picking = false; self.pick_preview = None; self.pick_release = false; }
    pub(crate) fn picked(&mut self) { self.cancel_pick(); self.pick_release = true; self.tool = 0; }
    pub(crate) fn take_pick_release(&mut self) -> bool { std::mem::take(&mut self.pick_release) }

    pub(crate) fn keyboard(&mut self, mut event: crate::dom::events::DomEvent) -> Option<InspectorAction> {
        if !self.editor_focused() { return None; }
        // Text is carried by char_code; its Unicode value is not a legacy keyCode.
        if matches!(event.event_type.as_str(), "keydown" | "keypress")
            && !event.ctrl_key && !event.meta_key && !event.alt_key
            && event.char_code.is_some_and(|character| !character.is_control())
            && self.properties.document.as_ref().is_some_and(|doc|
                doc.get_node(doc.focused_box).is_some_and(crate::types::is_text_input)) {
            event.key_code = 0;
        }
        if event.event_type == "keydown" && event.key_code == 13 {
            let focused = self.properties.document.as_ref().and_then(|doc| doc.get_node(doc.focused_box))
                .and_then(|node| node.attributes.get("id")).map(|id| id.to_string());
            match focused.as_deref() {
                Some("inspect-edit-remove") => return self.commit_edit(true),
                Some("inspect-edit-cancel") => { self.cancel_editor(); return Some(InspectorAction::Changed); }
                Some("inspect-console-clear") => { self.clear_console(); return Some(InspectorAction::Changed); }
                _ => {}
            }
        }
        if self.tool == 1 && event.event_type == "keydown" {
            let doc = self.properties.document.as_mut()?;
            let input = doc.get_element_by_id("inspect-console-input")?;
            if event.key_code == 13 {
                let command = doc.value(input);
                if command.trim().is_empty() { return Some(InspectorAction::Changed); }
                doc.set_value(input, "");
                self.console_cursor = 0;
                return Some(InspectorAction::Command(command));
            }
            if event.key_code == 27 { self.blur_editor(); return Some(InspectorAction::Changed); }
            if matches!(event.key_code, 38 | 40) {
                self.console_cursor = if event.key_code == 38 { (self.console_cursor + 1).min(self.console.len()) }
                    else { self.console_cursor.saturating_sub(1) };
                let command = if self.console_cursor == 0 { "" }
                    else { &self.console[self.console.len() - self.console_cursor].0 };
                doc.set_value(input, command);
                self.properties.dirty = true;
                self.properties.renderer.invalidate_display_list();
                return Some(InspectorAction::Changed);
            }
        }
        if event.event_type == "keydown" {
            if event.key_code == 13 { return self.commit_edit(false); }
            if event.key_code == 27 { self.editor = None; return Some(InspectorAction::Changed); }
        }
        let doc = self.properties.document.as_mut()?;
        doc.process_keyboard_event(event);
        self.properties.renderer.invalidate_display_list();
        self.properties.dirty = true;
        Some(InspectorAction::Changed)
    }

    pub(crate) fn console_result(&mut self, command: &str, result: &str) {
        if self.console.len() == 100 { self.console.pop_front(); }
        let bounded = |value: &str, limit: usize| {
            let mut chars = value.chars();
            let mut text = chars.by_ref().take(limit).collect::<String>();
            if chars.next().is_some() { text.push_str(" [truncated]"); }
            text
        };
        self.console.push_back((bounded(command, 2048), bounded(result, 4096)));
        self.console_cursor = 0;
        self.properties.scroll = f32::MAX;
    }

    fn clear_console(&mut self) {
        self.console.clear();
        self.console_cursor = 0;
        self.console_error_start = self.console_error_count;
    }

    fn commit_edit(&mut self, remove: bool) -> Option<InspectorAction> {
        let attribute = self.editor.as_ref()?.attribute;
        let doc = self.properties.document.as_ref()?;
        let name = doc.value(doc.get_element_by_id("inspect-edit-name")?).trim().to_owned();
        let value = doc.value(doc.get_element_by_id("inspect-edit-value")?);
        if name.is_empty() { self.edit_error = Some("Name is required".into()); return Some(InspectorAction::Changed); }
        self.editor = Some(Editor { name: name.clone(), value: value.clone(), attribute });
        Some(InspectorAction::Edit { node: self.selected, name, value, attribute, remove })
    }

    pub(crate) fn edit_completed(&mut self, error: Option<String>) {
        if error.is_none() { self.editor = None; }
        self.edit_error = error;
    }

    fn stop_recording(&mut self) {
        if self.owns_recording {
            self.recording = Some(crate::profile::snapshot());
            crate::profile::disable();
            self.owns_recording = false;
        }
    }

    pub(crate) fn deactivate(&mut self) {
        self.cancel_editor();
        self.cancel_pick();
        self.stop_recording();
        if let Some(token) = self.network_token.take() { self.network = crate::network_log::stop(token); }
    }

    pub(crate) fn control_point(&self, selector: &str) -> Option<(f32, f32)> {
        for (surface, top) in [(&self.tree, 0.0), (&self.properties, self.tree_height)] {
            let Some(doc) = surface.document.as_ref() else { continue; };
            if let Some(node) = dom::query_selector(&doc.root, selector) {
                let r = node.layout.border_rect;
                return Some((r.x + r.w / 2.0, top + r.y + r.h / 2.0 - doc.scroll_y));
            }
        }
        None
    }

    pub(crate) fn scroll(&mut self, y: f32, delta: f32) -> bool {
        if y < self.tree_height {
            let max = (self.rows.len() as f32 * ROW_HEIGHT - (self.tree_height - HEADER_HEIGHT)).max(0.0);
            let next = (self.scroll + delta).clamp(0.0, max);
            let changed = next != self.scroll;
            self.scroll = next;
            changed
        } else {
            let before = self.properties.scroll;
            let max = self.properties.document.as_ref().map_or(0.0, |doc|
                (doc.cached_scroll_height() - self.properties.dimensions.1 as f32
                    / f32::from_bits(self.properties.dimensions.2)).max(0.0));
            self.properties.scroll = (before + delta).clamp(0.0, max);
            self.properties.scroll != before
        }
    }

    pub(crate) fn paint(&mut self, doc: &Document, target: &mut Pixmap,
        left: u32, top: u32, width: u32, height: u32, split: f32, scale: f32, selected: u32, tab: u8,
    ) {
        let tree_height = if self.tool == 0 { ((height as f32 * split).round() as u32).min(height) }
            else { (HEADER_HEIGHT * scale).round() as u32 };
        self.tree_height = tree_height as f32 / scale;
        if self.tool == 0 && self.selected != selected {
            for (node, _) in crate::dom::events::EventTargetMap::propagation_path(&doc.root, selected) {
                self.collapsed.remove(&node);
            }
        }
        if self.tool == 0 { self.rows = tree_rows(&doc.root, &self.collapsed); }
        let visible_height = (self.tree_height - HEADER_HEIGHT).max(0.0);
        if self.selected != selected {
            self.editor = None;
            self.edit_error = None;
            if let Some(index) = self.rows.iter().position(|row| row.node == selected) {
                let y = index as f32 * ROW_HEIGHT;
                if y < self.scroll { self.scroll = y; }
                if y + ROW_HEIGHT > self.scroll + visible_height { self.scroll = y + ROW_HEIGHT - visible_height; }
            }
            self.properties.scroll = 0.0;
        }
        if self.tab != tab { self.properties.scroll = 0.0; self.editor = None; self.edit_error = None; }
        self.selected = selected;
        self.tab = tab;
        self.scroll = self.scroll.clamp(0.0, (self.rows.len() as f32 * ROW_HEIGHT - visible_height).max(0.0));
        let first = (self.scroll / ROW_HEIGHT).floor() as usize;
        let count = (visible_height / ROW_HEIGHT).ceil() as usize + 2;
        let mut html = format!("<style>html,body{{margin:0;padding:0;background:#1e1e1e;color:#d4d4d4;font:11px monospace;overflow:hidden}}header{{height:28px;background:#252526;padding-left:8px;line-height:28px}}#inspect-close{{position:fixed;right:4px;top:4px;width:24px;height:24px;border:0;background:#333;color:white;font:18px monospace}}.row{{height:20px;box-sizing:border-box;line-height:20px;white-space:nowrap;overflow:hidden;color:#9cdcfe}}.toggle{{display:inline-block;width:16px;color:#aaa}}</style><header>Elements<button id='inspect-close' title='Close inspector' aria-label='Close inspector'>&#215;</button></header><div style='position:absolute;top:28px;bottom:0;width:100%;overflow:hidden'><div style='position:relative;top:{}px'>", first as f32 * ROW_HEIGHT - self.scroll);
        let toolbar = ["Elements", "Console", "Network", "Performance"].into_iter().enumerate()
            .map(|(index, name)| format!("<span id='inspect-tool-{index}' style='display:inline-block;padding:0 5px;color:{}'>{name}</span>",
                if index == self.tool as usize { "#fff;border-bottom:2px solid #3794ff" } else { "#aaa" }))
            .collect::<String>();
        html = html.replace("<header>Elements", &format!("<header><button id='inspect-pick' title='Select element in page' aria-label='Select element in page' aria-pressed='{}' style='border:0;background:{};color:#ddd;width:22px;height:22px;padding:0'>&#8982;</button>{toolbar}",
            self.picking, if self.picking { "#264f78" } else { "#333" }));
        for (index, row) in self.rows.iter().enumerate().skip(first).take(if self.tool == 0 { count } else { 0 }) {
            let Some(node) = doc.get_box_by_id(row.node) else { continue; };
            let label = match row.kind {
                RowKind::Close => format!("&lt;/{}&gt;", escape_html(&node.tag)),
                RowKind::Text => escape_html(&node.text.trim().chars().take(120).collect::<String>()),
                RowKind::Open => {
                    let mut attributes = node.attributes.iter().collect::<Vec<_>>();
                    attributes.sort_by_key(|(name, _)| (match name.as_str() { "id" => 0, "class" => 1, "style" => 2, _ => 3 }, name.as_str()));
                    let attrs = attributes.into_iter().take(8).map(|(name, value)|
                        format!(" {}=\"{}\"", escape_html(name), escape_html(&value.chars().take(160).collect::<String>())))
                        .collect::<String>();
                    format!("&lt;{}{attrs}&gt;", escape_html(&node.tag))
                }
            };
            let toggle = if row.expandable && row.kind == RowKind::Open {
                format!("<span class='toggle' id='inspect-toggle-{index}'>{}</span>",
                    if self.collapsed.contains(&row.node) { "&#9654;" } else { "&#9660;" })
            } else { "<span class='toggle'></span>".into() };
            html.push_str(&format!("<div class='row' id='inspect-row-{index}' style='padding-left:{}px;{}'>{toggle}{label}</div>",
                row.depth * 14, if row.node == selected { "background:#264f78" } else { "" }));
        }
        html.push_str("</div></div>");
        self.tree.prepare(html, width, tree_height.max(1), scale);
        self.console_error_count = doc.image_load_errors.len();
        let mut properties = if self.tool == 0 {
            doc.get_box_by_id(selected).map(|node| super::build_inspect_panel_html(node, tab, Some(&doc.root)))
                .unwrap_or_else(|| "<body style='background:#1e1e1e;color:#aaa;font:12px sans-serif'>Select an element above</body>".into())
        } else { self.tool_html(doc) };
        if self.tool == 0 && doc.get_box_by_id(selected).is_some_and(|node| !node.tag.starts_with('#')) {
            let mut controls = String::from("<div style='padding:6px;background:#252526'><button id='inspect-add-style'>+ Style</button> <button id='inspect-add-attribute'>+ Attribute</button> <button id='inspect-reveal'>Scroll into view</button></div>");
            if let Some(editor) = &self.editor {
                controls.push_str(&format!("<div style='padding:6px;background:#333'><div>{}</div><input id='inspect-edit-name' aria-label='Property name' placeholder='Name' value=\"{}\" style='box-sizing:border-box;width:100%;min-width:0;margin:2px 0'><input id='inspect-edit-value' aria-label='Property value' placeholder='Value' value=\"{}\" style='box-sizing:border-box;width:100%;min-width:0;margin:2px 0'><button id='inspect-edit-apply'>Apply</button> <button id='inspect-edit-remove'>Remove</button> <button id='inspect-edit-cancel'>Cancel</button></div>",
                    if editor.attribute { "Attribute" } else { "element.style" }, escape_html(&editor.name), escape_html(&editor.value)));
            }
            if let Some(error) = &self.edit_error { controls.push_str(&format!("<div style='padding:6px;color:#f88'>{}</div>", escape_html(error))); }
            properties = properties.replacen("<div class='panel'>", &format!("{controls}<div class='panel'>"), 1);
        }
        let properties_changed = self.properties.html != properties;
        self.properties.prepare(properties, width, height.saturating_sub(tree_height).max(1), scale);
        let focus_input = if self.tool == 1 { Some("inspect-console-input") }
            else if self.editor.is_some() { Some("inspect-edit-value") } else { None };
        if properties_changed && let Some(input) = focus_input
            && let Some(doc) = self.properties.document.as_mut()
            && let Some(id) = doc.get_element_by_id(input) {
            doc.focus(id);
            if self.tool != 1 { doc.process_key_event(HtmlEventType::KeyDown, 65, Some('a'), true, false, false, false); }
            self.properties.renderer.invalidate_display_list();
            self.properties.dirty = true;
            self.properties.prepare(self.properties.html.clone(), width, height.saturating_sub(tree_height).max(1), scale);
        }
        for (surface, y) in [(&self.tree, top), (&self.properties, top + tree_height)] {
            if let Some(pixels) = &surface.pixels {
                target.draw_pixmap(left as i32, y as i32, pixels.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
        }
    }

    fn tool_html(&self, doc: &Document) -> String {
        let mut html = String::from("<style>body{margin:0;background:#1e1e1e;color:#ddd;font:11px monospace}header{position:sticky;top:0;background:#252526;padding:6px}button{background:#333;color:#ddd;border:1px solid #666;padding:4px}td,th{padding:5px;text-align:left;border-bottom:1px solid #333;overflow-wrap:anywhere}table{width:100%;border-collapse:collapse;table-layout:fixed}p{padding:8px}</style>");
        if self.tool == 1 {
            html.push_str("<style>body{padding-bottom:44px}pre{white-space:pre-wrap;overflow-wrap:anywhere;padding:4px;margin:0}#inspect-console-input{position:fixed;bottom:0;left:0;width:100%;box-sizing:border-box;padding:8px;border:1px solid #666;background:#252526;color:#eee;font:11px monospace}</style><header>Command console <button id='inspect-console-clear' title='Clear console'>Clear</button></header>");
            for (_, _, url, error) in doc.image_load_errors.iter().skip(self.console_error_start).rev().take(50) {
                html.push_str(&format!("<p style='color:#f88'>{}: {}</p>",
                    escape_html(&url.chars().take(1024).collect::<String>()), escape_html(&error.chars().take(2048).collect::<String>())));
            }
            html.push_str("<p>JSON inspector commands. JavaScript evaluation is not connected.</p>");
            for (command, result) in self.console.iter().skip(self.console.len().saturating_sub(20)) {
                html.push_str(&format!("<pre style='color:#9cdcfe'>&gt; {}</pre><pre>{}</pre>", escape_html(command), escape_html(result)));
            }
            html.push_str("<input id='inspect-console-input' aria-label='Inspector command' maxlength='32768' placeholder='{&quot;cmd&quot;:&quot;find&quot;,&quot;selector&quot;:&quot;h1&quot;}'>");
            return html;
        }
        if self.tool == 2 { self.network_html(&mut html); return html; }
        let external = crate::profile::is_enabled() && !self.owns_recording;
        html.push_str(&format!("<header><button id='inspect-record' {}>{}</button> <button id='inspect-refresh'>Refresh</button></header>",
            if external { "disabled" } else { "" }, if self.owns_recording { "Stop" } else if external { "CLI recording active" } else { "Record" }));
        let Some(snapshot) = self.recording.as_ref() else {
            html.push_str(if self.owns_recording || external { "<p>Recording. Refresh or stop to view results.</p>" } else { "<p>Recording stopped.</p>" });
            return html;
        };
        {
            html.push_str("<table><tr><th>Phase</th><th>Calls</th><th>Total / max ms</th></tr>");
            let mut phases = crate::profile::Phase::ALL.to_vec();
            phases.sort_unstable_by_key(|phase| std::cmp::Reverse(snapshot.timings[*phase as usize].total_ns));
            for phase in phases {
                let timing = snapshot.timings[phase as usize];
                if timing.count == 0 { continue; }
                html.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{:.2} / {:.2}</td></tr>", phase.name(), timing.count,
                    timing.total_ns as f64 / 1_000_000.0, timing.max_ns as f64 / 1_000_000.0));
            }
        }
        html.push_str("</table>");
        html
    }

    fn network_html(&self, html: &mut String) {
        html.push_str(&format!("<header><button id='inspect-record'>{}</button> <button id='inspect-refresh'>Refresh</button></header>",
            if self.network_token.is_some() { "Stop" } else { "Record" }));
        let Some(snapshot) = self.network.as_ref() else {
            html.push_str(if self.network_token.is_some() { "<p>Recording requests.</p>" } else { "<p>Recording stopped.</p>" });
            return;
        };
        if let Some(entry) = snapshot.entries.iter().find(|entry| Some(entry.id) == self.network_selected) {
            html.push_str(&format!("<section style='padding:8px;overflow-wrap:anywhere'><b>{}</b><br>Final URL: {}<br>Status: {}<br>Type: {}<br>Source: {}<br>MIME: {}<br>Size: {} bytes<br>Time: {:.2} ms{} </section>",
                escape_html(&entry.url), escape_html(&entry.final_url),
                entry.status.map_or_else(|| "-".into(), |status| status.to_string()), entry.kind, entry.source,
                escape_html(&entry.mime), entry.bytes, entry.end_ms.unwrap_or(snapshot.elapsed_ms) - entry.start_ms,
                entry.error.as_ref().map_or(String::new(), |error| format!("<br><span style='color:#f88'>{}</span>", escape_html(error)))));
        }
        const PAGE_SIZE: usize = 100;
        let page = self.network_page.min(snapshot.entries.len().saturating_sub(1) / PAGE_SIZE);
        html.push_str(&format!("<p>{} requests / {} evicted / page {} <button id='inspect-network-prev' title='Previous requests'>&#8592;</button> <button id='inspect-network-next' title='Next requests'>&#8594;</button></p><table><tr><th>Request</th><th style='width:50px'>Status</th><th>Waterfall</th></tr>",
            snapshot.entries.len(), snapshot.dropped, page + 1));
        let total = snapshot.elapsed_ms.max(1.0);
        for entry in snapshot.entries.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
            let name = reqwest::Url::parse(&entry.url).ok().map(|url|
                url.path_segments().and_then(|segments| segments.filter(|segment| !segment.is_empty()).last())
                    .filter(|name| !name.is_empty()).unwrap_or_else(|| url.host_str().unwrap_or("/")).to_owned())
                .unwrap_or_else(|| entry.url.clone());
            let end = entry.end_ms.unwrap_or(total);
            let headers = entry.headers_ms.unwrap_or(end);
            let status = entry.error.as_ref().map(|_| "Failed".into()).unwrap_or_else(|| entry.status.map(|s| s.to_string())
                .unwrap_or_else(|| if entry.end_ms.is_none() { "Pending" } else { entry.source }.into()));
            html.push_str(&format!("<tr id='inspect-request-{}' style='cursor:pointer'><td title=\"{}\" style='white-space:nowrap;overflow:hidden;text-overflow:ellipsis'>{}</td><td>{}</td><td title='{:.2} ms'><div style='position:relative;height:14px'><span style='position:absolute;top:2px;height:10px;background:#888;left:{:.3}%;width:{:.3}%'></span><span style='position:absolute;top:2px;height:10px;background:#3794ff;left:{:.3}%;width:{:.3}%;min-width:1px'></span></div></td></tr>",
                entry.id, escape_html(&entry.url), escape_html(&name), status, (end-entry.start_ms).max(0.0),
                entry.start_ms / total * 100.0, (headers-entry.start_ms).max(0.0) / total * 100.0,
                headers / total * 100.0, (end-headers).max(0.0) / total * 100.0));
        }
        html.push_str("</table>");
    }
}

impl Drop for InspectorPanel {
    fn drop(&mut self) { self.deactivate(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(surface: &Surface, id: &str) -> (f32, f32) {
        let doc = surface.document.as_ref().unwrap();
        let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        let rect = node.layout.border_rect;
        (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0 - doc.scroll_y)
    }

    #[test]
    fn inspector_panes_are_independent_cached_and_hit_tested() {
        for scale in [1.0, 2.0] {
            let mut source = Renderer::new_streaming_fonts();
            let doc = source.load_html_vp("<div id='alpha' style='color:red'>Alpha</div><p id='beta'>Beta</p>", 800.0, 600.0);
            let selected = doc.get_element_by_id("alpha").unwrap();
            let mut panel = InspectorPanel::new();
            let mut pixels = Pixmap::new((420.0 * scale) as u32, (600.0 * scale) as u32).unwrap();
            let mut paint = |panel: &mut InspectorPanel, tab| panel.paint(&doc, &mut pixels, 0, 0,
                (420.0 * scale) as u32, (600.0 * scale) as u32, 0.5, scale, selected, tab);
            paint(&mut panel, 0);
            assert!(panel.tree.html.contains("inspect-row-"));
            assert!(panel.properties.html.contains("inspect-tab-"));
            assert!(!panel.properties.html.contains("inspect-row-"));
            assert_ne!(panel.tree.pixels.as_ref().unwrap().data(), panel.properties.pixels.as_ref().unwrap().data());
            paint(&mut panel, 0);
            assert_eq!((panel.tree.builds, panel.properties.builds), (1, 1));
            let (x, y) = point(&panel.properties, "inspect-tab-1");
            assert!(matches!(panel.click(x, y + panel.tree_height), Some(InspectorAction::Tab(1))));
            paint(&mut panel, 1);
            assert_eq!((panel.tree.builds, panel.properties.builds), (1, 2));
            let (x, y) = point(&panel.tree, "inspect-tool-2");
            assert!(matches!(panel.click(x, y), Some(InspectorAction::Changed)));
            paint(&mut panel, 1);
            assert_eq!(panel.tool, 2);
            assert!(panel.properties.html.contains("Recording stopped"));
            let (x, y) = point(&panel.tree, "inspect-close");
            assert!(matches!(panel.click(x, y), Some(InspectorAction::Close)));
        }
    }

    #[test]
    fn inspector_large_tree_is_virtualized_and_scroll_survives_paint() {
        let html = (0..3000).map(|i| format!("<div id='n{i}'>Row {i}</div>")).collect::<String>();
        let mut source = Renderer::new_streaming_fonts();
        let doc = source.load_html_vp(&html, 800.0, 600.0);
        let selected = doc.get_element_by_id("n0").unwrap();
        let mut panel = InspectorPanel::new();
        let mut pixels = Pixmap::new(420, 600).unwrap();
        panel.paint(&doc, &mut pixels, 0, 0, 420, 600, 0.5, 1.0, selected, 0);
        assert!(panel.rows.len() > 6000);
        assert!(panel.tree.html.matches("class='row'").count() < 20);
        assert!(panel.scroll(100.0, 300.0));
        panel.paint(&doc, &mut pixels, 0, 0, 420, 600, 0.5, 1.0, selected, 0);
        assert_eq!(panel.scroll, 300.0);
        let first = panel.scroll as usize / ROW_HEIGHT as usize;
        let (x, y) = point(&panel.tree, &format!("inspect-row-{first}"));
        assert!(matches!(panel.click(x + 80.0, y), Some(InspectorAction::Select(_))));
        panel.paint(&doc, &mut pixels, 0, 0, 420, 600, 0.5, 1.0, selected, 0);
        assert_eq!(panel.scroll, 300.0);
        assert_eq!(panel.properties.builds, 1);
    }

    #[test]
    #[ignore = "process-global profiler: run alone"]
    fn inspector_recording_is_explicit_and_stops_on_close() {
        assert!(!crate::profile::is_enabled());
        let mut panel = InspectorPanel::new();
        assert!(!crate::profile::is_enabled());
        crate::profile::enable();
        panel.owns_recording = true;
        crate::profile::record_resource_for(crate::profile::epoch(), "image", "https://example.test/icon.png", "cache", 128,
            std::time::Duration::from_millis(2));
        panel.deactivate();
        assert!(!crate::profile::is_enabled());
        let doc = crate::parse_html("<div>Test</div>");
        panel.tool = 3;
        assert!(panel.tool_html(&doc).contains("Total / max ms"));
        crate::profile::enable();
        panel.deactivate();
        assert!(crate::profile::is_enabled(), "inspector must not stop an external recording");
        crate::profile::disable();
    }

    #[test]
    fn inspector_property_editor_uses_real_controls_and_keyboard() {
        let mut source = Renderer::new_streaming_fonts();
        let doc = source.load_html_vp("<div id='target' style='width:40px'>Target</div>", 800.0, 600.0);
        let selected = doc.get_element_by_id("target").unwrap();
        let mut panel = InspectorPanel::new();
        let mut pixels = Pixmap::new(420, 700).unwrap();
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.4, 1.0, selected, 0);
        assert!(panel.properties.html.contains("element.style"));
        let (x,y) = panel.control_point("#inspect-declaration-inline-0").unwrap();
        panel.click(x,y);
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.4, 1.0, selected, 0);
        assert!(panel.editor_focused());
        for (field, text) in [("#inspect-edit-name", "width"), ("#inspect-edit-value", "120.5px")] {
            let (x,y) = panel.control_point(field).unwrap();
            panel.click(x,y);
            let mut select_all = crate::dom::events::DomEvent::new("keydown", 0);
            select_all.key_code = 65;
            select_all.ctrl_key = true;
            panel.keyboard(select_all);
            for character in text.chars() {
                let mut event = crate::dom::events::DomEvent::new("keydown", 0);
                event.key_code = character as u32;
                event.char_code = Some(character);
                panel.keyboard(event);
                panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.4, 1.0, selected, 0);
            }
        }
        let mut enter = crate::dom::events::DomEvent::new("keydown", 0);
        enter.key_code = 13;
        assert!(matches!(panel.keyboard(enter), Some(InspectorAction::Edit { node, name, value, attribute: false, remove: false })
            if node == selected && name == "width" && value == "120.5px"));
        panel.edit_completed(Some("Test error".into()));
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.4, 1.0, selected, 0);
        assert!(panel.properties.html.contains("Test error"));
        let input = panel.properties.document.as_ref().unwrap();
        assert_eq!(input.value(input.get_element_by_id("inspect-edit-value").unwrap()), "120.5px");
        assert_eq!(doc.get_attribute(selected, "style").as_deref(), Some("width:40px"), "typing is not a source mutation");
    }

    #[test]
    fn inspector_console_has_real_input_bounded_history_and_safe_output() {
        let mut source = Renderer::new_streaming_fonts();
        let doc = source.load_html_vp("<h1>Title</h1>", 800.0, 600.0);
        let mut panel = InspectorPanel::new();
        let mut pixels = Pixmap::new(420, 700).unwrap();
        panel.tool = 1;
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.5, 1.0, 0, 0);
        assert!(panel.editor_focused());
        let builds = panel.properties.builds;
        let command = r##"{"cmd":"find","selector":"#title"}"##;
        for character in command.chars() {
            let mut event = crate::dom::events::DomEvent::new("keydown", 0);
            event.key_code = character as u32;
            event.char_code = Some(character);
            panel.keyboard(event);
        }
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.5, 1.0, 0, 0);
        assert_eq!(panel.properties.builds, builds, "typing must not reparse the console");
        let mut enter = crate::dom::events::DomEvent::new("keydown", 0);
        enter.key_code = 13;
        assert!(matches!(panel.keyboard(enter), Some(InspectorAction::Command(value)) if value == command));
        panel.console_result(command, "<img src=x onerror=bad>");
        panel.paint(&doc, &mut pixels, 0, 0, 420, 700, 0.5, 1.0, 0, 0);
        assert!(panel.properties.document.as_ref().unwrap().query_selector("img").is_none());
        let mut up = crate::dom::events::DomEvent::new("keydown", 0);
        up.key_code = 38;
        panel.keyboard(up);
        let input = panel.properties.document.as_ref().unwrap();
        assert_eq!(input.value(input.get_element_by_id("inspect-console-input").unwrap()), command);
        for _ in 0..110 { panel.console_result("query", "result"); }
        assert_eq!(panel.console.len(), 100);
        panel.clear_console();
        assert!(panel.console.is_empty());
        panel.picking = true;
        assert!(panel.preview_pick(Some(123)));
        assert_eq!(panel.highlight_node(1), 123);
        panel.picked();
        assert!(!panel.picking());
        assert!(panel.take_pick_release());
        assert!(!panel.take_pick_release());
    }
}
