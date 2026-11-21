//! `getComputedStyle` — CSSOM §6.6.
//!
//! ⛔ ONE unit on purpose, and moved as one. The resolution has an ORDERING
//! dependency that no signature expresses: the layout-rect path must be tried
//! before the cascaded-style path, because a box with a used size answers from
//! its rect and one without answers from its computed value. A mutation
//! proved the order is load-bearing, so splitting these across modules would
//! put a silent constraint across a file boundary.
//!
//! The serializers are free functions BELOW the `impl`, not interleaved with
//! it — which is how they came to be stranded at the bottom of `api.rs` under
//! a second `impl Document` block.

use crate::css::syntax::serialize_identifier;
use crate::types::Document;

#[derive(Clone, Copy)]
pub(crate) struct ComputedPropertyContext<'a> {
    pub font_px: f32,
    pub root_font_px: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub base_url: Option<&'a str>,
}

struct ResolvedPropertyContext {
    is_flex_item: bool,
    reference_box: (f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropertyValueStage { Computed, Resolved }

/// Computed values only: percentages stay unresolved and no DOM/layout is read.
pub(crate) fn computed_property_value(
    style: &crate::types::ComputedStyle,
    property: &str,
    context: ComputedPropertyContext<'_>,
) -> Option<String> {
    Document::property_value_from_cascade(style, property, context, None, PropertyValueStage::Computed)
}

impl Document {
    /// Whether `id` sits below a shadow-tree slot that shows assigned nodes
    /// (its fallback is not rendered).
    fn in_hidden_slot_fallback(&self, id: u32) -> bool {
        let mut current = self.parent_node(id);
        while current != 0 && !crate::dom::events::is_document_target(current) {
            if let Some(node) = self.find_webcore(current)
                && node.tag == "slot"
                && crate::types::is_slot_showing_assigned_nodes(node)
            {
                return true;
            }
            current = self.parent_node(current);
        }
        false
    }

    fn sampled_computed_style(
        &self,
        id: u32,
    ) -> Option<std::borrow::Cow<'_, crate::types::ComputedStyle>> {
        // A slotted node's computed style is its flat-tree style (it
        // inherits from its slot, css-scoping-1 §3.1; WPT html
        // `dir-shadow-06`: a `dir=auto` slot's direction reaches the slotted
        // paragraph). The projected copy holds that style.
        // An element in a slot's fallback while the slot shows assigned
        // nodes is outside the flat tree and has no computed style (WPT html
        // `dir-shadow-39`, Chrome: every property reads "").
        if self.in_hidden_slot_fallback(id) { return None; }
        let base = match self.projected_render_copy(id) {
            Some(copy) => copy.style.as_ref(),
            None => self.get_computed_style(id)?,
        };
        let try_option = base.rare().position_try_chosen.is_some();
        if self.animation_overrides.is_empty() {
            if !try_option { return Some(std::borrow::Cow::Borrowed(base)); }
            let mut style = base.clone();
            crate::layout::anchor_position::take_chosen_try_values(&mut style);
            return Some(std::borrow::Cow::Owned(style));
        }
        let mut inherited = Vec::new();
        let mut blocked = base.local_inherited_properties;
        let mut parent = self.parent_element(id);
        while let Some(parent_id) = parent {
            if let Some(samples) = self.animation_overrides_for(parent_id) {
                for (property, value) in samples {
                    let mask = crate::css::property_defs::inherited_property_mask(
                        crate::css::properties::resolve(property),
                    );
                    if mask != 0 && blocked & mask == 0 {
                        inherited.push((property, value));
                        blocked |= mask;
                    }
                }
            }
            if let Some(style) = self.get_computed_style(parent_id) {
                blocked |= style.local_inherited_properties;
            }
            parent = self.parent_element(parent_id);
        }
        let samples = self.animation_overrides_for(id);
        if inherited.is_empty() && samples.is_none() && !try_option {
            return Some(std::borrow::Cow::Borrowed(base));
        }
        let mut style = base.clone();
        // The position-try origin sits below animations (css-anchor-position-1 §5.1).
        crate::layout::anchor_position::take_chosen_try_values(&mut style);
        for (property, value) in inherited {
            crate::css::apply_property(&mut style, property, value);
        }
        for (property, value) in samples.into_iter().flatten() {
            crate::css::apply_property(&mut style, property, value);
        }
        let root_font = self.root_font_px();
        let font = style.font_size_px(root_font, root_font);
        let length = |value: &crate::types::CssLength| {
            value.resolve_vp(font, 0.0, root_font, self.viewport_w, self.viewport_h)
        };
        crate::css::finalize_current_color(&mut style);
        crate::css::fill_stroke::finalize(&mut style, &length);
        crate::css::finalize_filter_values(&mut style, &length);
        crate::css::shadow::finalize_box_shadows(&mut style, &length);
        crate::css::shadow::finalize_text_shadows(&mut style, &length);
        crate::css::finalize_logical(&mut style);
        Some(std::borrow::Cow::Owned(style))
    }

    fn computed_font_px(&self, id: u32) -> f32 {
        let root = self.root_font_px();
        self.sampled_computed_style(id)
            .map(|style| {
                style
                    .font.font_size
                    .resolve_vp(root, root, root, self.viewport_w, self.viewport_h)
            })
            .unwrap_or(root)
    }

    /// `getComputedStyle(element).getPropertyValue(property)` — the RESOLVED
    /// value, in used units.
    ///
    /// Reading this FORCES LAYOUT, as it does in a browser: a document built
    /// but never laid out has no geometry, and `0px` is the absence of an
    /// answer rather than an answer. Everything that is not geometry falls back
    /// to the declared value — an honest floor, since fully resolving every
    /// property against the cascade is a larger job than this.
    pub fn computed_style_property(&mut self, id: u32, property: &str) -> String {
        self.flush_standalone_computed_style();
        self.computed_style_property_current(id, property)
    }

    pub(crate) fn needs_computed_style_update(&self) -> bool {
        self.layout_generation == 0
            || self.style_dirty
            || self.hover_changed
            || self.has_dirty_layout()
            // A scroll moved an anchored box's anchor (§2.5): `layout`
            // re-places it.
            || (!self.anchor_scroll_deps.is_empty() && crate::css::anchor::any_live()
                && !crate::layout::anchor_position::stale_scroll_queries(self, &self.anchor_scroll_deps).is_empty())
    }

    /// Flush a dirty document with its owner's font/resource-aware layout engine.
    /// A batch of CSSOM reads can then use the read-only current snapshot.
    pub fn update_computed_style(&mut self, engine: &mut crate::layout::LayoutEngine) {
        if self.needs_computed_style_update() {
            engine.viewport_h = self.viewport_h;
            let width = self.viewport_w;
            engine.layout(self, width);
        }
    }

    pub(crate) fn flush_standalone_computed_style(&mut self) {
        if self.needs_computed_style_update() {
            let mut engine = crate::layout::LayoutEngine::new();
            self.update_computed_style(&mut engine);
        }
    }

    /// Serialize the last completed style/layout snapshot without changing it.
    /// Owners must call `update_computed_style` before a dirty-document read.
    pub fn computed_style_property_current(&self, id: u32, property: &str) -> String {
        let Some(style) = self.sampled_computed_style(id) else {
            return String::new();
        };
        self.computed_style_property_with_style(id, property, &style)
    }

    /// CSS Typed OM §3.1 reads computed values before layout resolves
    /// percentages, intrinsic sizes, or positioning keywords.
    pub(crate) fn typed_computed_property_current(&self, id: u32, property: &str) -> Option<String> {
        let style = self.sampled_computed_style(id)?;
        if property.starts_with("--") {
            return style.custom_props.get(property).map(|value| value.trim().to_owned());
        }
        let root_font_px = self.root_font_px();
        let context = ComputedPropertyContext {
            font_px: style.font_size_px(root_font_px, root_font_px),
            root_font_px,
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            base_url: Some(&self.base_url),
        };
        let value = computed_property_value(&style, property, context)?;
        Some(crate::css::zoom::unzoom_serialized(property, value, crate::css::zoom::effective(&style)))
    }

    /// Read a property batch from one immutable sampled style snapshot.
    pub fn computed_style_properties_current(&self, id: u32, properties: &[&str]) -> Vec<String> {
        let Some(style) = self.sampled_computed_style(id) else {
            return vec![String::new(); properties.len()];
        };
        properties
            .iter()
            .map(|property| self.computed_style_property_with_style(id, property, &style))
            .collect()
    }

    /// The used `left`/`top`/`right`/`bottom` of an absolute or fixed box:
    /// from its containing block's padding edge to its margin edge, in
    /// layout coordinates. The block is the nearest positioned ancestor's
    /// padding box (absolute), else the initial containing block / viewport.
    fn out_of_flow_used_inset(&self, id: u32, property: &str, style: &crate::types::ComputedStyle) -> Option<String> {
        let layout = &self.get_node(id)?.layout;
        let viewport = crate::types::Rect::new(0.0, 0.0, self.viewport_w, self.viewport_h);
        let mut cb = viewport;
        if matches!(style.box_.position, crate::types::Position::Absolute) {
            let mut current = self.parent_node(id);
            while current != 0 {
                if let Some(node) = self.get_node(current)
                    .filter(|n| !matches!(n.style.box_.position, crate::types::Position::Static))
                {
                    // A scroll container's scrollport: its bars are outside
                    // the containing block (`layout::positioned_scrollport_rect`).
                    cb = if matches!(node.used_overflow(), (crate::types::Overflow::Visible | crate::types::Overflow::Clip,
                        crate::types::Overflow::Visible | crate::types::Overflow::Clip)) || node.layout.is_document_element {
                        node.layout.padding_rect
                    } else { node.scrollport_rect() };
                    break;
                }
                current = self.parent_node(current);
            }
        }
        let r = layout.border_rect;
        let used = match property {
            "left" => r.x - cb.x - layout.resolved_margin_left,
            "top" => r.y - cb.y - layout.resolved_margin_top,
            "right" => cb.x + cb.w - (r.x + r.w) - layout.resolved_margin_right,
            _ => cb.y + cb.h - (r.y + r.h) - layout.resolved_margin_bottom,
        };
        Some(format!("{used}px"))
    }

    /// css-viewport-1 §5: values read back unzoomed (`css::zoom`); this is the
    /// one place getComputedStyle divides by the effective zoom.
    pub(crate) fn computed_style_property_with_style(
        &self,
        id: u32,
        property: &str,
        style: &crate::types::ComputedStyle,
    ) -> String {
        let value = self.computed_style_property_with_zoomed_style(id, property, style);
        crate::css::zoom::unzoom_serialized(property, value, crate::css::zoom::effective(style))
    }

    fn computed_style_property_with_zoomed_style(
        &self,
        id: u32,
        property: &str,
        style: &crate::types::ComputedStyle,
    ) -> String {
        // css-variables-1 §2: a custom property's computed value is its
        // specified value with substitution functions replaced; names are
        // case-sensitive and an absent or guaranteed-invalid value is "".
        if property.starts_with("--") {
            return style.custom_props.get(property).map_or_else(String::new, |value| value.trim().to_string());
        }
        // css-position-4 §3.4: `overlay` is the running transition's sample,
        // else the UA value (`auto` only while in the top layer and not
        // pending removal); author declarations never apply.
        if property.eq_ignore_ascii_case("overlay") {
            if let Some((_, value)) = self.animation_overrides.get(&id)
                .and_then(|samples| samples.iter().rev().find(|(name, _)| name == "overlay"))
            {
                return value.trim().to_ascii_lowercase();
            }
            let auto = self.find_webcore(id)
                .and_then(|node| node.top_layer_kind).is_some_and(|kind| !kind.is_closing());
            return if auto { "auto" } else { "none" }.to_string();
        }
        // HTML §15.3.1 maps `[inert]` to `interactivity: inert`, inherited.
        // The attribute is honoured directly, so it is reported here.
        if property.eq_ignore_ascii_case("interactivity") && !style.text.interactivity_inert {
            let mut cur = id;
            while cur != 0 && !crate::dom::events::is_document_target(cur) {
                if self.has_attribute(cur, "inert") { return "inert".to_string(); }
                cur = self.parent_node(cur);
            }
        }
        let rect = self.get_bounding_client_rect(id);
        let property = property.to_ascii_lowercase();
        let logical = crate::css::properties::resolve(&property);
        let (mode, direction) = style.logical_property_axes();
        let physical = crate::css::properties::physical_longhand(logical, mode, direction);
        let property = if physical == logical {
            property.as_str()
        } else {
            crate::css::property_defs::get(physical).name
        };
        // **An inset is the used value only when the element is POSITIONED**
        // (CSSOM §6.6.1). For a static box `top` has no effect at all, so its
        // resolved value is the COMPUTED one — `1em` on a 16px font is `16px`,
        // wherever the box happens to sit on the page.
        //
        // Answering the bounding rect for every element made `top` mean "how
        // far down the page you are", so a static box inside a body with the
        // UA's 8px margin reported `8px` for a declared `1em` — and moving the
        // box changed a value the box never set.
        let inset = matches!(property, "left" | "top" | "right" | "bottom");
        let positioned = !matches!(style.box_.position, crate::types::Position::Static);
        // ⛔ RELATIVE is its own case, not "positioned, so use the rect". A
        // relative box's inset is the OFFSET it was shifted by, which is 0
        // when unset — the rect path answers where the box sits on the page
        // instead (measured: Chrome says `0px`, this said `27.2px`). The two
        // edges also mirror: `bottom` is `-top` and `right` is `-left`
        // (CSS 2.1 §9.4.3), so `top: 10px` makes `bottom` answer `-10px`.
        if inset && matches!(style.box_.position, crate::types::Position::Relative) {
            let font_px = style.font_size_px(self.root_font_px(), self.root_font_px());
            let Some(node) = self.get_node(id) else {
                return String::new();
            };
            let resolve = |l: &crate::types::CssLength, basis: Option<f32>| -> Option<f32> {
                if l.has_percentage() && basis.is_none() {
                    return None;
                }
                match l {
                    crate::types::CssLength::Auto | crate::types::CssLength::None => None,
                    other => Some(other.resolve_vp(
                        font_px,
                        basis.unwrap_or(0.0),
                        self.root_font_px(),
                        self.viewport_w,
                        self.viewport_h,
                    )),
                }
            };
            let width = Some(node.layout.last_containing_width);
            let height = node.layout.last_containing_height;
            let top = resolve(&style.box_.top, height);
            let bottom = resolve(&style.box_.bottom, height);
            let left = resolve(&style.box_.left, width);
            let right = resolve(&style.box_.right, width);
            // CSSOM preserves declared opposing offsets; only an auto edge
            // takes the negated value of its opposite edge.
            let (edge, opposite) = match property {
                "top" => (top, bottom),
                "bottom" => (bottom, top),
                "left" => (left, right),
                _ => (right, left),
            };
            return px(edge.or_else(|| opposite.map(|v| -v)).unwrap_or(0.0));
        }
        if inset && !positioned {
            let declared = match property {
                "left" => style.box_.left.clone(),
                "top" => style.box_.top.clone(),
                "right" => style.box_.right.clone(),
                _ => style.box_.bottom.clone(),
            };
            let font_px = style.font_size_px(self.root_font_px(), self.root_font_px());
            // `auto` is the initial value and stays the word — it is not a
            // length and serialising it as `0px` would claim the box was
            // placed. Percentages stay percentages, as the spec's computed
            // value for an inset does.
            return serialize_computed_length(&declared, &|value| {
                value.resolve_vp(
                    font_px,
                    0.0,
                    self.root_font_px(),
                    self.viewport_w,
                    self.viewport_h,
                )
            });
        }
        if matches!(
            property,
            "margin"
                | "padding"
                | "border"
                | "outline"
                | "overflow"
                | "flex"
                | "inset"
                | "gap"
                | "columns"
                | "column-rule"
                | "rule-color"
                | "caret"
        ) || logical_shorthand_kind(logical).is_some()
        {
            return self.resolved_shorthand(id, &property, style);
        }
        // A `position-area` box's auto insets compute to 0 (css-anchor-position-1
        // §3.1); Chrome reports `0px` whether or not an anchor applies.
        if inset && !style.rare().position_area.is_none()
            && matches!(style.box_.position, crate::types::Position::Absolute | crate::types::Position::Fixed)
        {
            let declared = match property {
                "left" => &style.box_.left, "top" => &style.box_.top, "right" => &style.box_.right, _ => &style.box_.bottom,
            };
            if matches!(declared, crate::types::CssLength::Auto) { return "0px".to_owned(); }
        }
        let resolved = match (property, rect) {
            // A positioned box's inset IS its used value — the offset from the
            // containing block, not from the page. Same number whenever that
            // block is the initial one, which is why this went unnoticed.
            // For an absolute/fixed box all four insets are used values
            // (cssom-1 §9 resolved values): the distance from the containing
            // block's PADDING edge to the box's MARGIN edge (CSS 2.1 §10.3.7).
            (_, Some(_)) if inset && matches!(style.box_.position,
                crate::types::Position::Absolute | crate::types::Position::Fixed) =>
                self.out_of_flow_used_inset(id, property, style),
            ("left", Some(r)) => Some(format!("{}px", r.x - self.containing_origin(id).0)),
            ("top", Some(r)) => Some(format!("{}px", r.y - self.containing_origin(id).1)),
            // ⛔ A box only HAS a used width if it generates one. A
            // non-replaced `display: inline` box does not, and neither does a
            // `display: none` box — Chrome answers `"auto"` for both, and this
            // answered the rect (`"8.8px"` for a bare `<span>`). A replaced
            // inline is the exception: `<img width=30>` is `"30px"`.
            ("width" | "height", _) if self.has_a_used_size(id, style) => {
                self.get_node(id).map(|node| {
                    let rect = if style.box_.box_sizing == crate::types::BoxSizing::BorderBox {
                        node.layout.border_rect
                    } else {
                        node.layout.content_rect
                    };
                    px(if property == "width" { rect.w } else { rect.h })
                })
            }
            // A flex item's `auto` margins resolve to the space flex
            // alignment gave them (css-flexbox-1 §8.1; WPT `auto-margins-001`).
            ("margin-top" | "margin-right" | "margin-bottom" | "margin-left", _) => self.get_node(id).map(|n| {
                let (side, resolved, auto) = match property {
                    "margin-top" => (0, n.layout.resolved_margin_top, style.spacing.margin_top.is_auto()),
                    "margin-right" => (1, n.layout.resolved_margin_right, style.spacing.margin_right.is_auto()),
                    "margin-bottom" => (2, n.layout.resolved_margin_bottom, style.spacing.margin_bottom.is_auto()),
                    _ => (3, n.layout.resolved_margin_left, style.spacing.margin_left.is_auto()),
                };
                let in_flex = self.get_node(self.parent_node(id)).is_some_and(|parent|
                    matches!(parent.used_display(), crate::types::Display::Flex | crate::types::Display::InlineFlex));
                px(n.layout.flex_auto_margins().filter(|_| auto && in_flex).map_or(resolved, |used| used[side]))
            }),
            ("padding-top", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_top)),
            ("padding-right", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_right)),
            ("padding-bottom", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_bottom)),
            ("padding-left", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_left)),
            ("grid-template-columns" | "grid-template-rows", _) => self.get_node(id)
                .and_then(|node| resolved_grid_template(node, style, property == "grid-template-rows")),
            _ => None,
        };
        match resolved {
            Some(v) => v,
            // The CASCADED value, before the inline fallback. Without this
            // step `getComputedStyle(el).position` answered `""` for a value
            // that came from a stylesheet — the accessor read the inline style
            // and nothing else, while the right answer sat in `ComputedStyle`
            // the whole time.
            None => match self.resolved_from_cascade(id, &property, style) {
                Some(v) => v,
                None => self.get_style_property(id, &property).unwrap_or_default(),
            },
        }
    }

    /// `getComputedStyle(element, pseudo).getPropertyValue(property)` for
    /// generated pseudo-elements whose styles are already cascaded onto the
    /// originating element.
    pub fn computed_style_pseudo_property(
        &mut self,
        id: u32,
        pseudo: &str,
        property: &str,
    ) -> String {
        self.flush_standalone_computed_style();
        // Backdrops are built for top-layer elements only; another element's
        // `::backdrop` is computed by restyling with every backdrop built.
        if pseudo.trim().trim_start_matches(':') == "backdrop" && !self.stylesheet.eager_backdrops
            && self.find_webcore(id).is_some_and(|node| node.style.backdrop_style.is_none())
        {
            self.stylesheet.eager_backdrops = true;
            self.style_dirty = true;
            self.flush_standalone_computed_style();
        }
        // A shared `::selection` holds only its paint values exactly; the
        // others are computed by restyling with every selection unshared.
        if pseudo.trim().trim_start_matches(':') == "selection" && !self.stylesheet.unshared_selections
            && self.find_webcore(id).and_then(|node| node.style.selection_style.as_ref())
                .is_some_and(|selection| selection.rare().highlight_shared)
        {
            self.stylesheet.unshared_selections = true;
            self.style_dirty = true;
            self.flush_standalone_computed_style();
        }
        self.computed_style_pseudo_property_current(id, pseudo, property)
    }

    /// Read pseudo-element CSSOM values from an already-updated snapshot.
    pub fn computed_style_pseudo_property_current(
        &self,
        id: u32,
        pseudo: &str,
        property: &str,
    ) -> String {
        let Some(node) = self.get_node(id).or_else(|| self.find_webcore(id)) else {
            return String::new();
        };
        let pseudo = pseudo.trim().trim_start_matches(':');
        let property = if property.starts_with("--") { property.to_owned() } else { property.to_ascii_lowercase() };
        if property != "content" && matches!(pseudo, "before" | "after") {
            let tag = if pseudo == "before" {
                "::before"
            } else {
                "::after"
            };
            if let Some(generated) = node.children.iter().find(|child| child.tag == tag) {
                return self.computed_style_property_current(generated.node_id, &property);
            }
        }
        self.with_computed_pseudo_style(id, node, pseudo, |style, content| {
            if property.starts_with("--") {
                return style.custom_props.get(&property).map_or_else(String::new, |value| value.trim().to_owned());
            }
            if let Some(value) = grid_placement_computed_css(style, &property) { return value; }
            // css-viewport-1 §5: pseudo-element values read back unzoomed too.
            let value = match property.as_str() {
                "content" => {
                    if content.is_empty() {
                        "none".to_string()
                    } else if content.starts_with('"') || content.starts_with('\'') {
                        content.to_owned()
                    } else {
                        format!("\"{}\"", content.replace('"', "\\\""))
                    }
                }
                "display" => crate::css::display_value::computed_display_text(style).into_owned(),
                // A highlight that keeps the text colour (no `color`, or
                // `currentcolor`) reads the originating element's (css-pseudo-4
                // §3.6; WPT `highlight-currentcolor-root-implicit-default-001`).
                "color" => serialize_color(if style.rare().highlight_keeps_text_color {
                    node.style.text.color
                } else {
                    style.text.color
                }),
                "background-color" => serialize_color(style.background.background_color),
                "font-size" => {
                    let origin_font = self.computed_font_px(id);
                    px(style.font.font_size.resolve_vp(
                        origin_font,
                        origin_font,
                        self.root_font_px(),
                        self.viewport_w,
                        self.viewport_h,
                    ))
                }
                "math-depth" => style.font.math_depth.to_string(),
                "math-style" => match style.font.math_style {
                    crate::types::MathStyle::Normal => "normal".into(),
                    crate::types::MathStyle::Compact => "compact".into(),
                },
                "font-weight" => style.font.font_weight.value().to_string(),
                "text-decoration-line" => serialize_text_decoration_line(style),
                "text-decoration-color" => serialize_color(style.box_.text_decoration_color.unwrap_or(style.text.color)),
                "text-decoration-style" => serialize_text_decoration_style(style.box_.text_decoration_style).to_string(),
                "text-decoration-thickness" => if style.rare().text_decoration_from_font { "from-font".into() } else {
                    serialize_computed_length(&style.box_.text_decoration_thickness, &|value|
                        value.resolve_vp(self.computed_font_px(id), 0.0, self.root_font_px(), self.viewport_w, self.viewport_h)) },
                "text-decoration" => decoration_computed_shorthand(style, serialize_computed_length(
                    &style.box_.text_decoration_thickness, &|value| value.resolve_vp(
                        self.computed_font_px(id), 0.0, self.root_font_px(), self.viewport_w, self.viewport_h))),
                "font-width" | "font-stretch" => format!("{}%", style.font.font_stretch),
                "font-style" => serialize_font_style(&style.font),
                "font-family" => serialize_font_family_list(&style.font.font_family),
                "font-feature-settings" => serialize_font_feature_settings(&style.rare().font_feature_settings),
                "font-variation-settings" => serialize_font_variation_settings(&style.rare().font_variation_settings),
                "font-size-adjust" | "font-optical-sizing" | "font-language-override" =>
                    crate::css::font_adjust::computed_css(style, &property).unwrap_or_default(),
                "quotes" => serialize_quotes(&style.rare().quotes),
                // A pseudo without its own box (inline generated text, or not
                // generated) has no used geometry: resolved values are the
                // computed ones (`width: auto`), as for a non-replaced inline.
                _ => self.resolved_from_cascade(id, &property, style).unwrap_or_default(),
            };
            crate::css::zoom::unzoom_serialized(&property, value, crate::css::zoom::effective(style))
        }).unwrap_or_default()
    }

    fn with_computed_pseudo_style<R>(
        &self,
        id: u32,
        node: &crate::types::WebCore,
        pseudo: &str,
        read: impl FnOnce(&crate::types::ComputedStyle, &str) -> R,
    ) -> Option<R> {
        // `::details-content` reads its cascaded style: the UA sheet's
        // `details::details-content` rules give `display: block` and, while
        // closed, `content-visibility: hidden` (HTML §15.3.8; Chrome 155).
        let empty_content = "";
        // A transition pseudo-element belongs to its active document or
        // element origin (css-view-transitions-2 §5.2).
        let vt_style: Option<std::sync::Arc<crate::types::ComputedStyle>>;
        let (style, content): (Option<&crate::types::ComputedStyle>, &str) = match pseudo {
            vt if vt.starts_with("view-transition") => {
                vt_style = crate::css::view_transition::pseudo_style_for_origin(self, id, vt);
                (vt_style.as_deref(), empty_content)
            }
            "before" => (
                node.style.before_style.as_deref(),
                &node.style.before_content,
            ),
            "after" => (node.style.after_style.as_deref(), &node.style.after_content),
            "marker" => (
                node.style.marker_style.as_deref(),
                &node.style.marker_content,
            ),
            "placeholder" => (node.style.placeholder_style.as_deref(), empty_content),
            "selection" => (node.style.selection_style.as_deref(), empty_content),
            "backdrop" => (node.style.backdrop_style.as_deref(), empty_content),
            "file-selector-button" => (
                node.style.file_selector_button_style.as_deref(),
                empty_content,
            ),
            "details-content" => (node.style.details_content_style.as_deref(), empty_content),
            "spelling-error" => (node.style.spelling_error_style.as_deref(), empty_content),
            "grammar-error" => (node.style.grammar_error_style.as_deref(), empty_content),
            "first-line" => (node.style.first_line_style.as_deref(), empty_content),
            "first-letter" => (node.style.first_letter_style.as_deref(), empty_content),
            // `::highlight(name)`: the element's custom highlight style.
            other => (other.strip_prefix("highlight(").and_then(|rest| rest.strip_suffix(')'))
                .and_then(|name| crate::css::cascade::highlight::lookup(name.trim()))
                .and_then(|id| node.style.rare().highlight_styles.as_ref()
                    .and_then(|styles| styles.iter().find(|(known, _)| *known == id).map(|(_, style)| &**style))),
                empty_content),
        };
        // css-pseudo-4 §2 / CSSOM §9: a `::before`/`::after` that generates
        // no box still has computed values; the cascade builds none, so they
        // are computed for this read (`css::pseudo_on_demand`).
        let on_demand;
        let style = match style {
            Some(style) => style,
            None => {
                on_demand = crate::css::pseudo_on_demand::style(self, id, pseudo);
                on_demand.as_ref()?
            }
        };
        Some(read(style, content))
    }

    /// Custom names on an exposed computed declaration, or no declaration for
    /// an element outside the flat tree or an unavailable pseudo-element.
    pub(crate) fn computed_style_custom_names_current(&self, id: u32, pseudo: &str) -> Option<Vec<String>> {
        if !self.is_connected(id) || self.in_hidden_slot_fallback(id) { return None; }
        let names = |style: &crate::types::ComputedStyle| {
            let mut names: Vec<_> = style.custom_props.keys().cloned().collect();
            names.sort_unstable();
            names
        };
        if pseudo.is_empty() {
            return self.sampled_computed_style(id).map(|style| names(&style));
        }
        let pseudo = pseudo.trim().trim_start_matches(':');
        let node = self.get_node(id).or_else(|| self.find_webcore(id))?;
        self.with_computed_pseudo_style(id, node, pseudo, |style, _| names(style))
    }

    /// Serialize a property from the CASCADED style, Chrome's way.
    ///
    /// `None` means "not in the covered set", and the caller falls back to the
    /// inline style — which is what every property did before this existed.
    /// The set is deliberately explicit rather than open-ended, because a
    /// property that falls through fails SILENTLY: it answers the inline value
    /// or the empty string and looks no different from one that is handled.
    ///
    /// **Not covered, on purpose:**
    ///
    /// * `float` — CSS 2.1 §9.7 computes it to `none` on an absolutely
    ///   positioned box, and Chrome duly answers `"none"` for a `float: left`
    ///   that is also `position: fixed`. That is a COMPUTED-VALUE rule and the
    ///   cascade does not apply it, so answering `"none"` here would leave
    ///   `get_computed_style(id).float` saying `Left` while this said
    ///   `"none"` — two readers of one fact disagreeing. It belongs in the
    ///   cascade.
    /// * the shorthands (`margin`, `border`, `font`, …), which serialize from
    ///   several longhands at once.
    fn resolved_from_cascade(
        &self,
        id: u32,
        property: &str,
        s: &crate::types::ComputedStyle,
    ) -> Option<String> {
        let root_font_px = self.root_font_px();
        let context = ComputedPropertyContext {
            font_px: s.font_size_px(root_font_px, root_font_px),
            root_font_px,
            viewport_w: self.viewport_w,
            viewport_h: self.viewport_h,
            base_url: Some(&self.base_url),
        };
        let is_flex_item = self.parent_element(id)
            .and_then(|parent| self.get_computed_style(parent))
            .is_some_and(|parent| matches!(parent.box_.display,
                crate::types::Display::Flex | crate::types::Display::InlineFlex));
        let reference_box = if matches!(property, "transform" | "transform-origin" | "perspective-origin") {
            self.get_node(id).or_else(|| self.find_webcore(id))
                .map(|node| (node.layout.border_rect.w, node.layout.border_rect.h))
                .unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };
        Self::property_value_from_cascade(s, property, context,
            Some(ResolvedPropertyContext { is_flex_item, reference_box }), PropertyValueStage::Resolved)
    }

    fn property_value_from_cascade(
        s: &crate::types::ComputedStyle,
        property: &str,
        context: ComputedPropertyContext<'_>,
        resolved: Option<ResolvedPropertyContext>,
        stage: PropertyValueStage,
    ) -> Option<String> {
        use crate::types::*;
        let logical = crate::css::properties::resolve(property);
        let (mode, direction) = s.logical_property_axes();
        let physical = crate::css::properties::physical_longhand(logical, mode, direction);
        let property = if physical == logical {
            property
        } else {
            crate::css::property_defs::get(physical).name
        };
        if let Some(value) = discrete_style_value(s, property) {
            return Some(value);
        }
        if let Some(value) = grid_placement_computed_css(s, property) { return Some(value); }
        if let Some(value) = crate::css::box_alignment::computed_value(s, logical) {
            return Some(value);
        }
        let font_px = context.font_px;
        let vw = context.viewport_w;
        let root_px = context.root_font_px;
        let base_url = context.base_url.unwrap_or("");
        let box_color = |color, bit| {
            if stage == PropertyValueStage::Computed && s.border.box_current_color_props & bit != 0 {
                "currentcolor".to_string()
            } else { serialize_color(color) }
        };
        let known_lengths = std::cell::Cell::new(true);
        let len = |l: &CssLength| {
            if resolved.is_none() && (crate::css::length_needs_container_context(l)
                || l.has_font_relative() || l.has_logical_viewport())
            {
                known_lengths.set(false);
            }
            serialize_computed_length(l, &|value: &CssLength| {
                value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h)
            })
        };
        let origin_xy = |x: &CssLength, y: &CssLength| {
            if let Some(resolved) = &resolved {
                let (width, height) = resolved.reference_box;
                (format!("{}px", trim_f32(x.resolve_vp(font_px, width, root_px, vw, context.viewport_h))),
                 format!("{}px", trim_f32(y.resolve_vp(font_px, height, root_px, vw, context.viewport_h))))
            } else {
                (len(x), len(y))
            }
        };
        let border_width = |width: &CssLength, style| {
            if resolved.is_some() { used_border(width, style) } else { width.clone() }
        };
        let sizing_len = |value: &CssLength| {
            if resolved.is_none() && (crate::css::length_needs_container_context(value)
                || value.has_font_relative() || value.has_logical_viewport())
            {
                known_lengths.set(false);
            }
            serialize_computed_nonnegative_size(value, &|value| {
                value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h)
            })
        };
        let border_image_len = |value: &CssLength| {
            if value.has_percentage() || crate::css::length_needs_container_context(value)
                || value.has_font_relative() || value.has_logical_viewport()
            {
                len(value)
            } else {
                px(value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0))
            }
        };
        if let Some(value) = crate::css::fill_stroke::computed_css(s, logical, &len, context.base_url) {
            return known_lengths.get().then_some(value);
        }
        if let Some(value) = crate::css::corner_shape::computed_css(s, property, &len) {
            return known_lengths.get().then_some(value);
        }
        if property == "path-length" {
            let value = crate::css::svg_props::path_length(s).map_or_else(|| "none".to_owned(), &len);
            return known_lengths.get().then_some(value);
        }
        if let Some(value) = crate::css::svg_props::serialize(s, property) {
            return Some(value);
        }
        if property == "zoom" {
            return Some(crate::css::zoom::serialize(s));
        }
        // SVG 2 geometry properties (`x` … `ry`): the computed value is the
        // stored length made absolute, not the inline declaration fallback.
        if let Some(slot) = crate::css::property_defs::SVG_GEOMETRY_NAMES.iter().position(|name| *name == property) {
            let value = match s.rare().svg_geometry[slot].as_deref() {
                None => if slot >= 5 { "auto".to_owned() } else { "0px".to_owned() },
                Some(v) if v.eq_ignore_ascii_case("auto") => "auto".to_owned(),
                Some(v) => len(&crate::css::parse_length(v)),
            };
            return known_lengths.get().then_some(value);
        }
        if let Some(value) = grid_style_value(s, property, &len) {
            return known_lengths.get().then_some(value);
        }
        let value = match property {
            // ⛔ EVERY variant. A `_ => return None` arm here sent the
            // uncovered ones to the inline fallback, so `<button>` — which
            // this crate lays out as a flex box — answered `""` rather than a
            // display at all.
            "display" => crate::css::display_value::computed_display_text(s).into_owned(),
            "position" => match s.box_.position {
                Position::Static => "static",
                Position::Relative => "relative",
                Position::Absolute => "absolute",
                Position::Fixed => "fixed",
                Position::Sticky => "sticky",
            }
            .to_string(),
            "color" => serialize_color(s.text.color),
            "paint-order" => s.paint_order().to_css(),
            "background-color" => serialize_color(s.background.background_color),
            "flood-color" => serialize_color(s.rare().svg_flood_color),
            "flood-opacity" => s.rare().svg_flood_opacity.to_string(),
            "stop-color" => serialize_color(s.rare().svg_stop_color),
            "stop-opacity" => s.rare().svg_stop_opacity.to_string(),
            "lighting-color" => serialize_color(s.rare().svg_lighting_color),
            "color-interpolation-filters" => s.rare().svg_filter_color_interpolation.as_css().to_string(),
            "color-interpolation" => s.rare().svg_color_interpolation.as_css().to_string(),
            "fill" => s.rare().svg_fill_paint.clone().unwrap_or_else(|| {
                s.svg_fill
                    .map(serialize_color)
                    .unwrap_or_else(|| "none".to_string())
            }),
            "stroke" => s.rare().svg_stroke_paint.clone().unwrap_or_else(|| {
                s.svg_stroke
                    .map(serialize_color)
                    .unwrap_or_else(|| "none".to_string())
            }),
            "stroke-width" => s
                .rare()
                .svg_stroke_width
                .as_ref()
                .map(len)
                .unwrap_or_else(|| "1px".to_string()),
            "stroke-dasharray" => s.rare().svg_stroke_dasharray.as_ref()
                .map(|values| values.iter().map(len).collect::<Vec<_>>().join(", "))
                .unwrap_or_else(|| "none".to_string()),
            "stroke-dashoffset" => s.rare().svg_stroke_dashoffset.as_ref()
                .map(len).unwrap_or_else(|| "0px".to_string()),
            "font-size" => {
                if resolved.is_some() {
                    px(font_px)
                } else if s.font.font_size.has_percentage() {
                    // This percentage needs the container's parent font size.
                    return None;
                } else {
                    len(&s.font.font_size)
                }
            },
            "math-depth" => s.font.math_depth.to_string(),
            "math-style" => match s.font.math_style {
                crate::types::MathStyle::Normal => "normal".into(),
                crate::types::MathStyle::Compact => "compact".into(),
            },
            // ⛔ A NUMBER, not the keyword: `font-weight: bold` serializes as
            // `"700"` (measured).
            "font-weight" => s.font.font_weight.value().to_string(),
            "text-decoration-line" => serialize_text_decoration_line(s),
            "text-decoration-color" => {
                if stage == PropertyValueStage::Computed && (s.box_.text_decoration_color.is_none()
                    || s.rare().text_decoration_current_color)
                { "currentcolor".into() }
                else { serialize_color(s.box_.text_decoration_color.unwrap_or(s.text.color)) }
            },
            "text-decoration-style" => serialize_text_decoration_style(s.box_.text_decoration_style).to_string(),
            "text-decoration-thickness" => if s.rare().text_decoration_from_font { "from-font".into() }
                else { len(&s.box_.text_decoration_thickness) },
            "text-decoration" => decoration_computed_shorthand(s, len(&s.box_.text_decoration_thickness)),
            "font-width" | "font-stretch" => format!("{}%", s.font.font_stretch),
            "font-style" => serialize_font_style(&s.font),
            "font-family" => serialize_font_family_list(&s.font.font_family),
            "font-feature-settings" => serialize_font_feature_settings(&s.rare().font_feature_settings),
            "font-variation-settings" => serialize_font_variation_settings(&s.rare().font_variation_settings),
            "quotes" => serialize_quotes(&s.rare().quotes),
            "visibility" => {
                // Chrome 155 reports a box hidden by `position-visibility`
                // as visible.
                if s.text.visibility || s.rare().position_visibility_hidden {
                    "visible".to_string()
                } else if s.text.visibility_collapse {
                    "collapse".to_string()
                } else {
                    "hidden".to_string()
                }
            }
            "line-height" => {
                if s.font.line_height.is_auto() {
                    "normal".to_string()
                } else if resolved.is_none() {
                    // ComputedStyle currently merges numbers and em lengths.
                    return None;
                } else {
                    len(&s.font.line_height)
                }
            }
            // `normal` is stored as `auto`: it computes to `normal` for
            // letter-spacing and to `0px` for word-spacing (css-text-3 §8).
            "letter-spacing" => if s.font.letter_spacing.is_auto() { "normal".into() } else { len(&s.font.letter_spacing) },
            "word-spacing" => if s.font.word_spacing.is_auto() { "0px".into() } else { len(&s.font.word_spacing) },
            "text-indent" => {
                let mut out = len(&s.text.text_indent);
                if s.text.text_indent_flags & crate::css::property_defs::TEXT_INDENT_HANGING != 0 { out.push_str(" hanging"); }
                if s.text.text_indent_flags & crate::css::property_defs::TEXT_INDENT_EACH_LINE != 0 { out.push_str(" each-line"); }
                out
            }
            "text-underline-offset" => len(&s.text.text_underline_offset),
            "direction" => match crate::css::root_writing::own_writing(s).1 {
                Direction::LTR => "ltr",
                Direction::RTL => "rtl",
            }
            .to_string(),
            "text-orientation" => match s.text.text_orientation {
                TextOrientation::Mixed => "mixed",
                TextOrientation::Upright => "upright",
                TextOrientation::Sideways => "sideways",
            }
            .to_string(),
            "text-combine-upright" => s.text.text_combine_upright.clone(),
            "cursor" => serialize_cursor(s.text.cursor),
            "margin-top" => len(&s.spacing.margin_top),
            "margin-right" => len(&s.spacing.margin_right),
            "margin-bottom" => len(&s.spacing.margin_bottom),
            "margin-left" => len(&s.spacing.margin_left),
            "padding-top" => len(&s.spacing.padding_top),
            "padding-right" => len(&s.spacing.padding_right),
            "padding-bottom" => len(&s.spacing.padding_bottom),
            "padding-left" => len(&s.spacing.padding_left),
            // ⛔ The USED width, which is 0 whenever the matching style is
            // `none` — CSSOM resolves border-width to the used value, and the
            // initial COMPUTED width is `medium` (3px), not 0. Answering the
            // computed value here reported 3px for every element that had
            // never mentioned a border. Measured in Chrome: a bare `<div>` is
            // `0px`/`none`, a `<div style="border-style:solid">` is `3px`.
            "border-width" => shorthand_box_values([
                len(&border_width(&s.border.border_top_width, s.border.border_top_style)),
                len(&border_width(&s.border.border_right_width, s.border.border_right_style)),
                len(&border_width(&s.border.border_bottom_width, s.border.border_bottom_style)),
                len(&border_width(&s.border.border_left_width, s.border.border_left_style)),
            ]),
            "border-top-width" => len(&border_width(&s.border.border_top_width, s.border.border_top_style)),
            "border-right-width" => len(&border_width(&s.border.border_right_width, s.border.border_right_style)),
            "border-bottom-width" => {
                len(&border_width(&s.border.border_bottom_width, s.border.border_bottom_style))
            }
            "border-left-width" => len(&border_width(&s.border.border_left_width, s.border.border_left_style)),
            "border-top-color" => box_color(s.border.border_top_color, CURRENT_COLOR_BORDER_TOP),
            "border-right-color" => box_color(s.border.border_right_color, CURRENT_COLOR_BORDER_RIGHT),
            "border-bottom-color" => box_color(s.border.border_bottom_color, CURRENT_COLOR_BORDER_BOTTOM),
            "border-left-color" => box_color(s.border.border_left_color, CURRENT_COLOR_BORDER_LEFT),
            "border-radius" => {
                let x = shorthand_box_values([
                    len(&s.border.border_top_left_radius), len(&s.border.border_top_right_radius),
                    len(&s.border.border_bottom_right_radius), len(&s.border.border_bottom_left_radius),
                ]);
                let y = shorthand_box_values([
                    len(&s.border.border_top_left_radius_y), len(&s.border.border_top_right_radius_y),
                    len(&s.border.border_bottom_right_radius_y), len(&s.border.border_bottom_left_radius_y),
                ]);
                if x == y { x } else { format!("{x} / {y}") }
            }
            "border-top-left-radius" => {
                radius_pair(&len, &s.border.border_top_left_radius, &s.border.border_top_left_radius_y)
            }
            "border-top-right-radius" => radius_pair(
                &len,
                &s.border.border_top_right_radius,
                &s.border.border_top_right_radius_y,
            ),
            "border-bottom-right-radius" => radius_pair(
                &len,
                &s.border.border_bottom_right_radius,
                &s.border.border_bottom_right_radius_y,
            ),
            "border-bottom-left-radius" => radius_pair(
                &len,
                &s.border.border_bottom_left_radius,
                &s.border.border_bottom_left_radius_y,
            ),
            "border-image-source" => serialize_border_image_source(s, &len, context.base_url),
            "border-image-slice" => serialize_border_image_slice(&s.border.border_image_slice),
            "border-image-width" | "border-image-outset" => serialize_border_image_sides(
                if property == "border-image-width" { &s.border.border_image_width } else { &s.border.border_image_outset },
                property == "border-image-width",
                &border_image_len,
            ),
            "border-image-repeat" => s.border.border_image_repeat.clone(),
            "border-image" => format!(
                "{} {} / {} / {} {}",
                serialize_border_image_source(s, &len, context.base_url),
                serialize_border_image_slice(&s.border.border_image_slice),
                serialize_border_image_sides(&s.border.border_image_width, true, &border_image_len),
                serialize_border_image_sides(&s.border.border_image_outset, false, &border_image_len),
                s.border.border_image_repeat
            ),
            "outline-width" => if s.border.outline_style == crate::types::BorderStyle::None {
                "0px".into()
            } else { sizing_len(&s.border.outline_width) },
            "outline-style" => if s.border.outline_auto { "auto".into() }
                else { serialize_border_style(s.border.outline_style) },
            "outline-color" => serialize_color(s.border.outline_color),
            "outline-offset" => if s.border.outline_offset_inset { "inset".into() }
                else { len(&s.border.outline_offset) },
            "box-shadow" => serialize_box_shadows(&s.effects.box_shadow),
            "text-shadow" => serialize_text_shadows(&s.text_shadow),
            "box-sizing" => match s.box_.box_sizing {
                BoxSizing::ContentBox => "content-box",
                BoxSizing::BorderBox => "border-box",
            }
            .to_string(),
            "clear" => match match (s.box_.clear, s.box_.specified_clear) {
                (Clear::Left | Clear::Right, specified @ (Clear::InlineStart | Clear::InlineEnd)) => specified,
                (used, _) => used,
            } {
                Clear::None => "none",
                Clear::Left => "left",
                Clear::Right => "right",
                Clear::Both => "both",
                Clear::InlineStart => "inline-start",
                Clear::InlineEnd => "inline-end",
            }
            .to_string(),
            "width" => sizing_len(&s.box_.width),
            "height" => sizing_len(&s.box_.height),
            "aspect-ratio" => {
                match s.rare().aspect_ratio_components
                    .or_else(|| s.box_.aspect_ratio.map(|ratio| (ratio, 1.0)))
                {
                    Some((numerator, denominator)) => {
                        let numerator = if numerator == 0.0 { 0.0 } else { numerator };
                        let denominator = if denominator == 0.0 { 0.0 } else { denominator };
                        format!("{}{numerator} / {denominator}",
                            if s.box_.aspect_ratio_auto { "auto " } else { "" })
                    }
                    None => "auto".to_string(),
                }
            }
            "top" => len(&s.box_.top),
            "right" => len(&s.box_.right),
            "bottom" => len(&s.box_.bottom),
            "left" => len(&s.box_.left),
            "inset" => shorthand_box_values([
                len(&s.box_.top), len(&s.box_.right), len(&s.box_.bottom), len(&s.box_.left),
            ]),
            "min-width" => match &resolved {
                Some(resolved) => serialize_min(&s.box_.min_width, resolved.is_flex_item, &sizing_len),
                None => sizing_len(&s.box_.min_width),
            },
            "min-height" => match &resolved {
                Some(resolved) => serialize_min(&s.box_.min_height, resolved.is_flex_item, &sizing_len),
                None => sizing_len(&s.box_.min_height),
            },
            // `max-*` has `none` where the others have `auto`.
            "max-width" => sizing_len(&s.box_.max_width),
            "max-height" => sizing_len(&s.box_.max_height),
            "-webkit-box-orient" => if s.box_.webkit_box_orient_vertical { "vertical" } else { "horizontal" }.to_owned(),
            "-webkit-box-align" => match s.box_.webkit_box_align {
                crate::types::AlignItems::FlexStart => "start", crate::types::AlignItems::FlexEnd => "end",
                crate::types::AlignItems::Center => "center", crate::types::AlignItems::Baseline => "baseline",
                _ => "stretch",
            }.to_owned(),
            "-webkit-box-pack" => match s.box_.webkit_box_pack {
                crate::types::JustifyContent::FlexEnd => "end", crate::types::JustifyContent::Center => "center",
                crate::types::JustifyContent::SpaceBetween => "justify", _ => "start",
            }.to_owned(),
            "-webkit-box-direction" => if s.box_.webkit_box_reverse { "reverse" } else { "normal" }.to_owned(),
            "-webkit-box-flex" => trim_f32(s.box_.webkit_box_flex),
            "-webkit-line-clamp" | "max-lines" => s
                .box_.line_clamp
                .map(|lines| lines.to_string())
                .unwrap_or_else(|| "none".to_string()),
            "block-ellipsis" => match &s.rare().block_ellipsis {
                crate::types::BlockEllipsis::Auto => "ellipsis".to_owned(),
                other => serialize_block_ellipsis(other),
            },
            "continue" => s.rare().overflow_continue.as_css_str().to_owned(),
            "line-clamp" => {
                use crate::types::{BlockEllipsis, OverflowContinue};
                let rare = s.rare();
                match (s.box_.line_clamp, &rare.block_ellipsis, rare.overflow_continue) {
                    (None, BlockEllipsis::NoEllipsis, OverflowContinue::Auto) => "none".to_owned(),
                    (lines, ellipsis, continuation @ (OverflowContinue::Collapse | OverflowContinue::WebkitLegacy))
                        if lines.is_some() || *ellipsis != BlockEllipsis::NoEllipsis => {
                        let mut parts = Vec::new();
                        if let Some(lines) = lines { parts.push(lines.to_string()); }
                        if *ellipsis != BlockEllipsis::Auto || lines.is_none() { parts.push(serialize_block_ellipsis(ellipsis)); }
                        if continuation == OverflowContinue::WebkitLegacy { parts.push("-webkit-legacy".to_owned()); }
                        parts.join(" ")
                    }
                    // Not expressible by the shorthand.
                    _ => String::new(),
                }
            }
            "opacity" => format!("{}", s.effects.opacity),
            "filter" | "backdrop-filter" => {
                let value = if property == "filter" {
                    &s.rare().filter
                } else {
                    &s.rare().backdrop_filter
                };
                if value.is_empty() {
                    "none".into()
                } else {
                    value.clone()
                }
            }
            // `transform` serializes as the resolved 2D matrix, never as the
            // author's function list — CSSOM. `none` when there is no
            // transform, which is what Chrome answers for an untransformed
            // element. This returned the empty string for everything, so a
            // page could not read back a transform it had set.
            "transform" => {
                if s.effects.transform.is_empty() {
                    "none".to_string()
                } else {
                    // ⛔ The RAW matrix — CSSOM serializes M itself, with no
                    // `transform-origin` baked in: the origin is a separate
                    // property. Chrome answers `matrix(1, 0, 0, 1, 32, 0)` for
                    // `translateX(2rem)` however the origin is set.
                    //
                    // The reference box IS passed, so a percentage translation
                    // resolves — `translateX(50%)` on a 100px box serializes
                    // as 50, which is what a script reading it back expects.
                    // The reference box is the element's BORDER box, not its
                    // bounding client rect: the latter is the box AFTER the
                    // transform, which would make the percentage depend on its
                    // own result.
                    // Without a box (the Computed stage) the computed value
                    // is the function list, absolute lengths, percentages
                    // kept (css-transforms-2 §6), which implicit keyframes
                    // interpolate from (web-animations-1 §5.3.4). Returning
                    // nothing here froze every animation whose `to` is the
                    // underlying transform at its `from`.
                    let Some(resolved) = resolved.as_ref() else {
                        let absolute = |l: &CssLength| if l.has_percentage() { l.clone() } else {
                            CssLength::Px(l.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h))
                        };
                        let mut list = s.effects.css_transform.clone();
                        for op in &mut list.ops {
                            use crate::types::TransformOp as Op;
                            match op {
                                Op::Translate(x, y) => { *x = absolute(x); *y = absolute(y); }
                                Op::TranslateX(l) | Op::TranslateY(l) | Op::TranslateZ(l) | Op::Perspective(l) =>
                                    *l = absolute(l),
                                _ => {}
                            }
                        }
                        return Some(list.computed_source());
                    };
                    let (rw, rh) = resolved.reference_box;
                    let transform_ctx = crate::types::TransformCtx {
                        font_px,
                        root_font_px: root_px,
                        viewport_w: vw,
                        viewport_h: context.viewport_h,
                    };
                    // CSSOM: a 3D matrix serializes as matrix3d(), column-major;
                    // one that is still 2D (`translateZ(0)`, `rotateX(0deg)`)
                    // serializes as matrix(), as in Chrome 154.
                    if crate::renderer::transform_3d::has_depth_ops(&s) {
                        let m = crate::renderer::display_list_builder::transform_matrix4(&s, rw, rh, &transform_ctx);
                        let planar = [2, 3, 6, 7, 8, 9, 11, 14].iter().all(|&index| m[index] == 0.0)
                            && m[10] == 1.0 && m[15] == 1.0;
                        return Some(if planar {
                            format!("matrix({})", [m[0], m[1], m[4], m[5], m[12], m[13]].iter()
                                .map(|&value| trim_f32(value)).collect::<Vec<_>>().join(", "))
                        } else {
                            format!("matrix3d({})", m.iter().map(|&value| trim_f32(value)).collect::<Vec<_>>().join(", "))
                        });
                    }
                    let m = crate::renderer::display_list_builder::compute_transform_matrix_raw(
                        &s,
                        rw,
                        rh,
                        &transform_ctx,
                    );
                    format!(
                        "matrix({}, {}, {}, {}, {}, {})",
                        trim_f32(m[0]),
                        trim_f32(m[1]),
                        trim_f32(m[2]),
                        trim_f32(m[3]),
                        trim_f32(m[4]),
                        trim_f32(m[5])
                    )
                }
            }
            "transform-origin" => {
                let half = CssLength::Percent(50.0);
                let zero = CssLength::Zero;
                let (x, y, z) = s.rare().transform_origin.as_ref()
                    .map(|origin| (&origin.x, &origin.y, &origin.z))
                    .unwrap_or((&half, &half, &zero));
                let (x, y) = origin_xy(x, y);
                let z = z.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h);
                if z == 0.0 { format!("{x} {y}") }
                else { format!("{x} {y} {}px", trim_f32(z)) }
            }
            // css-transforms-2 §6: computed values, trailing identity
            // components omitted.
            "translate" => match s.effects.css_translate.ops.as_slice() {
                [crate::types::TransformOp::Translate(x, y), crate::types::TransformOp::TranslateZ(z)] =>
                    format!("{} {} {}", len(x), len(y), len(z)),
                [crate::types::TransformOp::Translate(x, y), ..] => {
                    let (x, y) = (len(x), len(y));
                    if y == "0px" { x } else { format!("{x} {y}") }
                }
                _ => "none".to_string(),
            },
            "rotate" => match s.effects.css_rotate.ops.first() {
                Some(crate::types::TransformOp::Rotate(angle)) => format!("{}deg", trim_f32(*angle)),
                Some(crate::types::TransformOp::Rotate3d(x, y, z, angle)) =>
                    crate::css::transform_parse::serialize_rotate_axis(*x, *y, *z, &format!("{}deg", trim_f32(*angle))),
                _ => "none".to_string(),
            },
            "scale" => match s.effects.css_scale.ops.as_slice() {
                [crate::types::TransformOp::Scale(x, y), crate::types::TransformOp::Matrix3d(m)] =>
                    format!("{} {} {}", trim_f32(*x), trim_f32(*y), trim_f32(m[10])),
                [crate::types::TransformOp::Scale(x, y), ..] if x == y => trim_f32(*x),
                [crate::types::TransformOp::Scale(x, y), ..] => format!("{} {}", trim_f32(*x), trim_f32(*y)),
                _ => "none".to_string(),
            },
            "transform-box" => s.effects.transform_box.clone(),
            "transform-style" => s.transform_style_3d.clone(),
            "perspective" => s.effects.perspective.clone(),
            "perspective-origin" => {
                let half = CssLength::Percent(50.0);
                let (x, y) = s.rare().perspective_origin.as_ref()
                    .map(|pair| (&pair[0], &pair[1]))
                    .unwrap_or((&half, &half));
                let (x, y) = origin_xy(x, y);
                format!("{x} {y}")
            }
            "backface-visibility" => s.effects.backface_visibility.clone(),
            "z-index" => {
                if s.box_.z_index_is_auto {
                    "auto".to_string()
                } else {
                    s.box_.z_index.to_string()
                }
            }
            "font-variant" => serialize_font_variant(s),
            "font-variant-alternates" => s.font.font_variant_alternates.clone(),
            "font-variant-caps" => s.font.font_variant_caps.clone(),
            "font-variant-east-asian" => s.font.font_variant_east_asian.clone(),
            "font-variant-emoji" => s.font.font_variant_emoji.clone(),
            "font-palette" => s.font.font_palette.clone(),
            "font-variant-ligatures" => s.font.font_variant_ligatures.clone(),
            "font-kerning" => s.font.font_kerning.as_str().to_owned(),
            "font-size-adjust" | "font-optical-sizing" | "font-language-override" =>
                crate::css::font_adjust::computed_css(s, property)?,
            "font-variant-numeric" => s.font.font_variant_numeric.clone(),
            "font-variant-position" => s.font.font_variant_position.clone(),
            "font-synthesis" => serialize_font_synthesis(s),
            "font-synthesis-weight" => serialize_font_synthesis_longhand(s.font.font_synthesis_weight),
            "font-synthesis-style" => serialize_font_synthesis_style(s.font.font_synthesis_style),
            "font-synthesis-small-caps" => {
                serialize_font_synthesis_longhand(s.font.font_synthesis_small_caps)
            }
            "font-synthesis-position" => {
                serialize_font_synthesis_longhand(s.font.font_synthesis_position)
            }
            "text-decoration-skip-ink" => s.text.text_decoration_skip_ink.clone(),
            "text-decoration-fill" => decoration_paint_css(&s.rare().text_decoration_fill),
            "text-decoration-stroke" => decoration_paint_css(&s.rare().text_decoration_stroke),
            "text-decoration-skip-spaces" => match s.rare().text_decoration_skip_spaces {
                0 => "none".to_string(),
                crate::types::SKIP_SPACES_ALL => "all".to_string(),
                crate::types::SKIP_SPACES_START => "start".to_string(),
                crate::types::SKIP_SPACES_END => "end".to_string(),
                _ => "start end".to_string(),
            },
            "text-group-align" => s.rare().text_group_align.as_str().to_string(),
            "text-box-trim" => crate::css::text_box::trim_css(s.rare().text_box_trim).to_string(),
            "text-box-edge" => s.rare().text_box_edge.as_css(),
            "text-box" => crate::css::text_box::shorthand_css_from(s.rare().text_box_trim, s.rare().text_box_edge),
            "text-decoration-inset" => match s.rare().text_decoration_inset.as_deref() {
                None => "0px".to_string(),
                Some(crate::types::TextDecorationInset::Auto) => "auto".to_string(),
                Some(crate::types::TextDecorationInset::Lengths(start, end)) => {
                    let (start, end) = (len(start), len(end));
                    if start == end { start } else { format!("{start} {end}") }
                }
            },
            "text-overflow" => serialize_text_overflow(&s.box_.text_overflow),
            // css-writing-modes-4 §2.2 (WPT html `slot-no-isolate-001`).
            "unicode-bidi" => match s.box_.unicode_bidi {
                crate::types::UnicodeBidi::Normal => "normal",
                crate::types::UnicodeBidi::Embed => "embed",
                crate::types::UnicodeBidi::Override => "bidi-override",
                crate::types::UnicodeBidi::Isolate => "isolate",
                crate::types::UnicodeBidi::IsolateOverride => "isolate-override",
                crate::types::UnicodeBidi::Plaintext => "plaintext",
            }.to_string(),
            "-webkit-text-stroke-width" => px(s.rare().text_stroke_width
                .resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)),
            "-webkit-text-stroke-color" => serialize_color(s.rare().text_stroke_color.unwrap_or(s.text.color)),
            "-webkit-text-fill-color" => serialize_color(s.rare().text_fill_color.unwrap_or(s.text.color)),
            "-webkit-text-stroke" => format!("{} {}",
                px(s.rare().text_stroke_width.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)),
                serialize_color(s.rare().text_stroke_color.unwrap_or(s.text.color))),
            "text-emphasis-style" => serialize_text_emphasis_style(s),
            "text-emphasis-color" => s
                .text.text_emphasis_color
                .map(serialize_color)
                .unwrap_or_else(|| "currentcolor".to_string()),
            "text-emphasis-position" => s.text.text_emphasis_position.clone(),
            "ruby-position" => s.text.ruby_position.clone(),
            "ruby-align" => s.text.ruby_align.clone(),
            "ruby-overhang" => s.text.ruby_overhang.clone(),
            "text-justify" => s.text.text_justify.clone(),
            "line-break" => s.text.line_break.as_css_str().to_owned(),
            "text-rendering" => s.text.text_rendering.as_css_str().to_owned(),
            "touch-action" => s.rare().touch_action.to_css(),
            "text-autospace" => s.text.text_autospace.clone(),
            "text-spacing-trim" => s.text.text_spacing_trim.clone(),
            "hanging-punctuation" => crate::css::text_spacing::serialize_hanging_punctuation(s.text.hanging_punctuation),
            "word-space-transform" => crate::css::text_spacing::serialize_word_space_transform(s.text.word_space_transform),
            "text-fit" => crate::css::text_spacing::serialize_text_fit(s.rare().text_fit, true),
            "hyphenate-limit-chars" => {
                let values = s.rare().hyphenate_limit_chars;
                let mut keep = if values[2] != values[1] { 3 } else { 2 };
                if keep == 2 && values[1] == 0 { keep = 1; }
                values[..keep].iter().map(|&value| if value == 0 { "auto".to_owned() } else { value.to_string() })
                    .collect::<Vec<_>>().join(" ")
            }
            "hyphenate-character" => match &s.text.hyphenate_character {
                None => "auto".to_owned(),
                // A quoted string, as every other string value (Chrome 156).
                Some(text) => format!("\"{}\"", serialize_css_string(text)),
            },
            "text-emphasis" => {
                let color = s
                    .text.text_emphasis_color
                    .map(serialize_color)
                    .unwrap_or_else(|| "currentcolor".to_string());
                format!("{} {}", serialize_text_emphasis_style(s), color)
            }
            "list-style-type" => serialize_list_style_type(s),
            "list-style-position" => serialize_list_style_position(s.text.list_style_position),
            "list-style-image" => serialize_list_style_image(&s.text.list_style_image),
            "counter-reset" => {
                if s.counter_reset.is_empty() {
                    "none".to_owned()
                } else {
                    s.counter_reset
                        .iter()
                        .map(|reset| {
                            let name = serialize_identifier(&reset.name);
                            let name = if reset.reversed {
                                format!("reversed({name})")
                            } else {
                                name
                            };
                            match reset.value {
                                Some(value) => format!("{name} {value}"),
                                None => name,
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            }
            "counter-increment" => serialize_counters(&s.counter_increment),
            "counter-set" => serialize_counters(&s.counter_set),
            "break-before" => s.break_before.as_css_str().into(),
            "page" => s.rare().page_name.clone().unwrap_or_else(|| "auto".into()),
            "break-after" => s.break_after.as_css_str().into(),
            "break-inside" => s.break_inside.as_css_str().into(),
            "page-break-before" => s.break_before.as_legacy_css_str().into(),
            "page-break-after" => s.break_after.as_legacy_css_str().into(),
            "page-break-inside" => s.break_inside.as_legacy_css_str().into(),
            "mask-image" => serialize_mask_images_with_base(s, context.base_url, &len),
            "mask-mode" => rare_or(&s.rare().mask_mode, "match-source"),
            "mask-repeat" => rare_or(&s.rare().mask_repeat, "repeat"),
            "mask-position" => serialize_mask_positions(&s.rare().mask_position, &len),
            "mask-size" => serialize_mask_sizes(&s.rare().mask_size, &len),
            "mask-clip" => rare_or(&s.rare().mask_clip, "border-box"),
            "mask-origin" => rare_or(&s.rare().mask_origin, "border-box"),
            "mask-composite" => rare_or(&s.rare().mask_composite, "add"),
            "mask" => serialize_mask(s, context.base_url, &len),
            "vertical-align" => serialize_vertical_align(&s.box_.vertical_align, &len),
            // The logical keyword survives side resolution; a physical or
            // unresolved used value (e.g. set directly by an animation
            // sample) is its own computed value.
            "float" => serialize_float(match (s.box_.float, s.box_.specified_float) {
                (crate::types::Float::Left | crate::types::Float::Right,
                    specified @ (crate::types::Float::InlineStart | crate::types::Float::InlineEnd)) => specified,
                (used, _) => used,
            }),
            "justify-content" => serialize_justify_content(s.layout.justify_content),
            "align-items" => serialize_align_items(s.layout.align_items),
            "align-content" => serialize_align_content(s.layout.align_content),
            "align-self" => serialize_align_self(s.layout.align_self),
            "justify-items" => serialize_align_items(s.layout.justify_items),
            "justify-self" => serialize_align_self(s.layout.justify_self),
            "row-gap" => if s.layout.row_gap.is_auto() { "normal".into() } else { len(&s.layout.row_gap) },
            "column-gap" => if s.layout.column_gap.is_auto() { "normal".into() } else { len(&s.layout.column_gap) },
            "flex-grow" => if resolved.is_none() { s.layout.flex_grow.to_string() } else { trim_f32(s.layout.flex_grow) },
            "flex-shrink" => if resolved.is_none() { s.layout.flex_shrink.to_string() } else { trim_f32(s.layout.flex_shrink) },
            "flex-basis" => {
                if resolved.is_none() && crate::css::length_needs_container_context(&s.layout.flex_basis) {
                    return None;
                }
                sizing_len(&s.layout.flex_basis)
            },
            "flex-wrap" => s.layout.flex_wrap.as_css().into(),
            "flex-line-count" => s.layout.flex_line_count.to_string(),
            "order" => s.layout.order.to_string(),
            "contain" => {
                if s.rare().contain.is_empty() {
                    "none".to_string()
                } else {
                    s.rare().contain.clone()
                }
            }
            "content-visibility" => match s.box_.content_visibility {
                ContentVisibility::Visible => "visible",
                ContentVisibility::Auto => "auto",
                ContentVisibility::Hidden => "hidden",
            }
            .to_string(),
            "contain-intrinsic-size" => {
                let axis = |length, auto| {
                    let value = len(length);
                    if auto { format!("auto {value}") } else { value }
                };
                shorthand_pair_values(
                    axis(
                        &s.box_.contain_intrinsic_width,
                        s.rare().contain_intrinsic_width_auto,
                    ),
                    axis(
                        &s.box_.contain_intrinsic_height,
                        s.rare().contain_intrinsic_height_auto,
                    ),
                )
            }
            "contain-intrinsic-width" | "contain-intrinsic-height" => {
                let axis = if property == "contain-intrinsic-width" {
                    LogicalSizeAxis::Width
                } else {
                    LogicalSizeAxis::Height
                };
                let (length, auto) = crate::css::property_defs::contain_intrinsic_axis(s, axis);
                let value = len(length);
                if auto { format!("auto {value}") } else { value }
            }
            "color-scheme" => s.text.color_scheme.clone(),
            "isolation" => if s.effects.isolation { "isolate" } else { "auto" }.into(),
            "mix-blend-mode" => {
                use crate::types::MixBlendMode::*;
                match s.effects.mix_blend_mode {
                    Normal => "normal",
                    Multiply => "multiply",
                    Screen => "screen",
                    Overlay => "overlay",
                    Darken => "darken",
                    Lighten => "lighten",
                    ColorDodge => "color-dodge",
                    ColorBurn => "color-burn",
                    HardLight => "hard-light",
                    SoftLight => "soft-light",
                    Difference => "difference",
                    Exclusion => "exclusion",
                    Hue => "hue",
                    Saturation => "saturation",
                    Color => "color",
                    Luminosity => "luminosity",
                    PlusLighter => "plus-lighter",
                }.into()
            },
            "forced-color-adjust" => s.text.forced_color_adjust.clone(),
            "background-image" => serialize_background_image(s, &len, base_url),
            "content" => serialize_element_content(&s.rare().content, &len, base_url),
            "background-position" => format!(
                "{} {}",
                len(&s.background.background_position_x),
                len(&s.background.background_position_y)
            ),
            "background-position-x" if s.rare().additional_background_layers.is_empty() => len(&s.background.background_position_x),
            "background-position-y" if s.rare().additional_background_layers.is_empty() => len(&s.background.background_position_y),
            "background-size" => serialize_background_size(s, &len),
            "background-repeat" => serialize_background_repeat(s.background.background_repeat),
            "background-attachment" => serialize_background_attachment(s.background.background_attachment),
            "background-origin" => serialize_background_clip(s.background.background_origin),
            "background-clip" => serialize_background_clip(s.background.background_clip),
            "background-blend-mode" => s.background.background_blend_mode.clone(),
            "transition" => serialize_transition_shorthand(s),
            "will-change" => {
                let mut names = Vec::new();
                if crate::css::property_defs::for_each_will_change_name(&s.effects.will_change, |name| {
                    names.push(serialize_identifier(name));
                })
                .is_some()
                {
                    names.join(", ")
                } else {
                    "auto".to_string()
                }
            }
            "transition-property" => serialize_transition_property(s),
            "transition-duration" => serialize_transition_duration(s),
            "transition-timing-function" => serialize_transition_timing_function(s),
            "transition-delay" => serialize_transition_delay(s),
            "transition-behavior" => serialize_transition_behavior(s),
            "animation" => serialize_animation_shorthand(s),
            "animation-name" => serialize_animation_name(s),
            "animation-duration" => serialize_animation_duration(s),
            "animation-timing-function" => serialize_animation_timing_function(s),
            "animation-delay" => serialize_animation_delay(s),
            "animation-iteration-count" => serialize_animation_iteration_count(s),
            "animation-direction" => serialize_animation_direction(s),
            "animation-fill-mode" => serialize_animation_fill_mode(s),
            "animation-play-state" => serialize_animation_play_state(s),
            "animation-composition" => serialize_animation_composition(s),
            "overflow-anchor" => s.overflow_anchor.clone(),
            "overflow-clip-margin" | "overflow-clip-margin-inline" | "overflow-clip-margin-block"
            | "overflow-clip-margin-top" | "overflow-clip-margin-right" | "overflow-clip-margin-bottom"
            | "overflow-clip-margin-left" | "overflow-clip-margin-block-start"
            | "overflow-clip-margin-block-end" | "overflow-clip-margin-inline-start"
            | "overflow-clip-margin-inline-end" => {
                // css-overflow-4 §3.2: a shorthand serializes only when its
                // sides agree (by computed value).
                let id = crate::css::properties::resolve(property);
                let ids = crate::css::clip_margin_shorthand_sides(id).unwrap_or(std::slice::from_ref(&id));
                let mut serialized = ids.iter().map(|&side| {
                    let source = crate::css::clip_margin_longhand_value(s, side)
                        .unwrap_or(s.overflow_clip_margin.as_str());
                    serialize_clip_margin(source, &len)
                });
                let first = serialized.next().unwrap_or_default();
                if serialized.all(|other| other == first) { first } else { String::new() }
            }
            "container-type" => crate::css::scroll_state::serialize_container_type(
                s.container_type, s.rare().container_scroll_state, s.rare().container_anchored),
            "container-name" => if s.container_name.trim().is_empty() { "none".to_owned() }
                else { s.container_name.trim().to_owned() },
            "container" => {
                let name = if s.container_name.trim().is_empty() { "none" } else { s.container_name.trim() };
                let kind = crate::css::scroll_state::serialize_container_type(
                    s.container_type, s.rare().container_scroll_state, s.rare().container_anchored);
                if kind == "normal" { name.to_owned() } else { format!("{name} / {kind}") }
            }
            "anchor-name" => s.anchor_name.clone(),
            "anchor-scope" => s.rare().anchor_scope.as_str().to_owned(),
            "position-anchor" => s.position_anchor.clone(),
            "position-area" => s.rare().position_area.as_str().to_owned(),
            "position-try-fallbacks" => s.rare().position_try_fallbacks.as_str().to_owned(),
            "position-try-order" => s.rare().position_try_order.as_css_str().to_owned(),
            "position-visibility" => if s.rare().position_visibility.is_none() { "anchors-visible".to_owned() }
                else { s.rare().position_visibility.as_str().to_owned() },
            "view-transition-name" => s.view_transition_name.clone(),
            "view-transition-class" => s.rare().view_transition_class()
                .map_or_else(|| "none".to_owned(), |classes| classes.0.join(" ")),
            "view-transition-scope" => if s.rare().view_transition_scope_all() { "all" } else { "none" }.to_owned(),
            "view-transition-group" => s.rare().view_transition_group().css_text(),
            "animation-timeline" => s.animation_timeline.clone(),
            "scroll-timeline" => s.scroll_timeline.clone(),
            "scroll-timeline-name" => crate::css::property_defs::serialize_scroll_timeline_part(s, false),
            "scroll-timeline-axis" => crate::css::property_defs::serialize_scroll_timeline_part(s, true),
            "animation-range" => match s.rare().animation_range.as_deref() {
                None => "normal".to_owned(),
                Some((starts, ends)) => match (crate::types::TimelineRangeEdge::parse_list(starts),
                    crate::types::TimelineRangeEdge::parse_list(ends)) {
                    (Some(starts), Some(ends)) if starts.len() == ends.len() =>
                        crate::types::serialize_animation_range(&starts, &ends),
                    _ => String::new(),
                },
            },
            "animation-range-start" => s.rare().animation_range.as_deref().map_or("normal".to_owned(), |range| range.0.clone()),
            "animation-range-end" => s.rare().animation_range.as_deref().map_or("normal".to_owned(), |range| range.1.clone()),
            "view-timeline" => s.rare().view_timeline.as_deref().unwrap_or("none").to_owned(),
            "view-timeline-name" => crate::types::serialize_view_timeline_part(&crate::css::property_defs::view_timeline_entries(s), "name"),
            "view-timeline-axis" => crate::types::serialize_view_timeline_part(&crate::css::property_defs::view_timeline_entries(s), "axis"),
            "view-timeline-inset" => crate::types::serialize_view_timeline_part(&crate::css::property_defs::view_timeline_entries(s), "inset"),
            "timeline-scope" => s.rare().timeline_scope.as_deref().unwrap_or("none").to_owned(),
            "offset-path" => s.offset_path.clone(),
            "offset-distance" => crate::types::motion::serialize_offset_distance(s),
            "offset-rotate" => crate::types::motion::serialize_offset_rotate(s),
            "offset-anchor" => crate::types::motion::serialize_offset_anchor(s),
            "offset-position" => crate::types::motion::serialize_offset_position(s),
            "shape-outside" => s.shape_outside.clone(),
            "clip-path" => crate::css::clip_path_value::computed_css(s, crate::css::clip_path_value::Lengths {
                font_px, root_font_px: root_px, viewport: Some((vw, context.viewport_h)) }),
            "shape-margin" => len(&s.shape_margin),
            "shape-image-threshold" => format!("{}", s.shape_image_threshold),
            "object-position" => format!("{} {}",
                len(&s.box_.object_position_x), len(&s.box_.object_position_y)),
            "scrollbar-width" => s.scrollbar_width.clone(),
            "scrollbar-gutter" => s.scrollbar_gutter.clone(),
            "scrollbar-color" => serialize_scrollbar_color(s),
            // CSSOM resolved value: the used colour, so `auto` and
            // `currentcolor` read back as this element's `color` (WPT
            // css-ui/parsing/caret-color-computed.html, Chrome 155).
            // Computed values keep `auto` and `currentcolor` for style queries.
            // The optional second component (the colour of the character
            // under a block caret) is omitted when `auto`.
            "caret-color" => {
                let component = |color: Option<crate::types::Color>, current: bool| match (stage, color) {
                    (PropertyValueStage::Computed, None) => "auto".to_string(),
                    (PropertyValueStage::Computed, Some(_)) if current => "currentcolor".to_string(),
                    (_, color) => serialize_color(color.unwrap_or(s.text.color)),
                };
                let first = component(s.text.caret_color, s.text.caret_current_color);
                match s.text.caret_text_color {
                    Some(_) => format!("{first} {}", component(s.text.caret_text_color, s.text.caret_text_current_color)),
                    None => first,
                }
            }
            "caret-shape" => s.text.caret_shape.as_css_str().to_string(),
            "caret-animation" => if s.text.caret_animation_manual { "manual" } else { "auto" }.to_string(),
            "accent-color" => s
                .rare()
                .accent_color
                .map(serialize_color)
                .unwrap_or_else(|| "auto".to_string()),
            "pointer-events" => serialize_pointer_events(s.text.pointer_events),
            "image-rendering" => s.rare().image_rendering.as_css_str().to_owned(),
            "mask-type" => s.rare().svg_mask_type.as_css_str().to_owned(),
            "vector-effect" => if s.rare().svg_non_scaling_stroke { "non-scaling-stroke" } else { "none" }.to_owned(),
            "box-decoration-break" | "-webkit-box-decoration-break" =>
                s.rare().box_decoration_break.as_css_str().to_owned(),
            "user-select" => serialize_user_select(s.user_select),
            "resize" => serialize_resize(s.resize),
            "tab-size" => match &s.text.tab_size {
                TabSize::Number(number) => number.to_string(),
                TabSize::Length(length) => px(length
                    .resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h)
                    .max(0.0)),
            },
            "scroll-snap-stop" => s.scroll_snap_stop.clone(),
            "scroll-margin-top" => len(&s.scroll_margin_top),
            "scroll-padding-top" => len(&s.scroll_padding_top),
            "scroll-padding-right" => len(&s.scroll_padding_right),
            "scroll-padding-bottom" => len(&s.scroll_padding_bottom),
            "scroll-padding-left" => len(&s.scroll_padding_left),
            "scroll-padding" => shorthand_box_values([
                len(&s.scroll_padding_top), len(&s.scroll_padding_right),
                len(&s.scroll_padding_bottom), len(&s.scroll_padding_left),
            ]),
            "scroll-margin-right" => len(&s.scroll_margin_right),
            "scroll-margin-bottom" => len(&s.scroll_margin_bottom),
            "scroll-margin-left" => len(&s.scroll_margin_left),
            "scroll-margin" => shorthand_box_values([
                len(&s.scroll_margin_top),
                len(&s.scroll_margin_right),
                len(&s.scroll_margin_bottom),
                len(&s.scroll_margin_left),
            ]),
            "appearance" => s.appearance.clone(),
            "slider-orientation" => s.rare().slider_orientation.as_str().to_string(),
            "field-sizing" => s.field_sizing.clone(),
            // css-grid-3 §4.2: a negative `calc()` clamps to 0 (WPT
            // `grid-lanes/tentative/parsing/flow-tolerance-computed.html`).
            "flow-tolerance" | "fit-tolerance" => match &s.rare().flow_tolerance {
                crate::types::FlowTolerance::Normal => "normal".into(),
                crate::types::FlowTolerance::Infinite => "infinite".into(),
                crate::types::FlowTolerance::Length(length) => {
                    let out = len(length);
                    if out.starts_with('-') && out.ends_with("px") { "0px".into() } else { out }
                }
            },
            "grid-lanes-direction" => s.rare().grid_lanes_direction.css(),
            "grid-lanes-pack" => if s.rare().grid_lanes_pack_dense { "dense" } else { "normal" }.into(),
            // css-rhythm-1 §2.1: an absolute length; a negative `calc()`
            // clamps to 0 (WPT css-rhythm `parsing/block-step-size-computed`).
            "block-step-size" | "block-step" => {
                let size = s.rare().block_step_size.as_ref().map(|length| {
                    let out = len(length);
                    if out.starts_with('-') && out.ends_with("px") { "0px".into() } else { out }
                });
                let keywords = s.rare().block_step;
                if property == "block-step" { crate::css::rhythm::shorthand_css_from(size, keywords) }
                else { size.unwrap_or_else(|| "none".into()) }
            }
            "block-step-insert" => crate::css::rhythm::insert_css(s.rare().block_step.insert()).into(),
            "block-step-align" => crate::css::rhythm::align_css(s.rare().block_step.align()).into(),
            "block-step-round" => crate::css::rhythm::round_css(s.rare().block_step.round()).into(),
            "interpolate-size" => s.text.interpolate_size.clone(),
            "interactivity" => if s.text.interactivity_inert { "inert" } else { "auto" }.to_string(),
            "margin-trim" => s.margin_trim.clone(),
            "border-spacing" => shorthand_pair_values(
                len(&s.border_spacing_h), len(&s.border_spacing_v)),
            "caption-side" => s.text.caption_side.as_css_str().to_string(),
            "border-collapse" => if s.text.border_collapse { "collapse" } else { "separate" }.to_string(),
            "empty-cells" => if s.text.empty_cells_hide { "hide" } else { "show" }.to_string(),
            "table-layout" => if s.table_layout_fixed { "fixed" } else { "auto" }.to_string(),
            "text-underline-position" => match s.text.text_underline_position {
                TextUnderlinePosition::Auto => "auto",
                TextUnderlinePosition::FromFont => "from-font",
                TextUnderlinePosition::Under => "under",
                TextUnderlinePosition::Left => "left",
                TextUnderlinePosition::Right => "right",
                TextUnderlinePosition::FromFontLeft => "from-font left",
                TextUnderlinePosition::FromFontRight => "from-font right",
                TextUnderlinePosition::UnderLeft => "under left",
                TextUnderlinePosition::UnderRight => "under right",
            }
            .to_string(),
            "column-count" => s
                .layout.column_count
                .map(|count| count.to_string())
                .unwrap_or_else(|| "auto".to_string()),
            "column-width" => {
                if resolved.is_none() && (crate::css::length_needs_container_context(&s.layout.column_width)
                    || s.layout.column_width.has_font_relative() || s.layout.column_width.has_logical_viewport())
                {
                    return None;
                }
                serialize_computed_length(&s.layout.column_width, &|value| {
                    value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)
                })
            },
            "column-height" => {
                if resolved.is_none() && (crate::css::length_needs_container_context(&s.layout.column_height)
                    || s.layout.column_height.has_font_relative() || s.layout.column_height.has_logical_viewport())
                {
                    return None;
                }
                serialize_computed_length(&s.layout.column_height, &|value| {
                    value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)
                })
            },
            "column-rule-width" => len(&s.layout.column_rule_width),
            "column-rule-style" => serialize_border_style(s.layout.column_rule_style),
            "column-rule-color" => s.layout.gap_rule_colors[0].as_deref()
                .map_or_else(|| box_color(s.layout.column_rule_color, CURRENT_COLOR_COLUMN_RULE),
                    |list| list.css_text()),
            "row-rule-width" => len(&s.layout.row_rule_width),
            "row-rule-style" => serialize_border_style(s.layout.row_rule_style),
            "row-rule-color" => {
                if let Some(list) = s.layout.gap_rule_colors[1].as_deref() {
                    list.css_text()
                } else if stage == PropertyValueStage::Computed && s.layout.row_rule_color.is_none()
                    && s.layout.row_rule_color_function.is_none()
                {
                    "currentcolor".into()
                } else { serialize_color(s.layout.resolved_row_rule_color(s.text.color)) }
            },
            "column-span" => { if s.layout.column_span_all { "all" } else { "none" } }.to_string(),
            _ => return None,
        };
        known_lengths.get().then_some(value)
    }
}

/// Zero with the sign stripped. Negating `0.0` yields `-0.0`, which formats
/// as `"-0"` — and a relative box with no offsets answered `"-0px"` for its
/// mirrored edge.
/// `[<visual-box>] [<length>]`, omitting `padding-box` and a zero offset
/// beside a box (Chrome 154 agrees for the shorthand).
fn serialize_clip_margin(source: &str, len: &impl Fn(&crate::types::CssLength) -> String) -> String {
    let Some((edge, offset)) = crate::css::parse_overflow_clip_margin(source) else {
        return source.to_owned();
    };
    let value = len(&offset);
    let box_name = match edge {
        crate::css::OverflowClipBox::Padding => return value,
        crate::css::OverflowClipBox::Content => "content-box",
        crate::css::OverflowClipBox::Border => "border-box",
    };
    if value == "0px" { box_name.to_owned() } else { format!("{box_name} {value}") }
}

/// css-grid-1 §7.2.6, css-grid-2 §7.2.6: the resolved value of a grid
/// container's `grid-template-columns`/`-rows` is its used track list: every
/// track in px (implicit and collapsed ones included, no `repeat()`), with
/// each line's names, or `none` without tracks. A subgridded axis lists
/// `subgrid` and the names of each line of its span. Other boxes keep the
/// computed value (`None`).
fn resolved_grid_template(node: &crate::types::WebCore, style: &crate::types::ComputedStyle, rows: bool)
    -> Option<String> {
    use crate::types::Display;
    if !matches!(style.box_.display, Display::Grid | Display::InlineGrid) { return None; }
    let axis = &node.layout.rare_geometry.as_ref()?.grid_tracks.as_ref()?[rows as usize];
    let names = |line: &Vec<String>| format!("[{}]", line.iter().map(|name| serialize_identifier(name))
        .collect::<Vec<_>>().join(" "));
    if axis.subgrid {
        let mut parts = vec!["subgrid".to_owned()];
        parts.extend(axis.names.iter().map(names));
        return Some(parts.join(" "));
    }
    if axis.sizes.is_empty() { return Some("none".to_owned()); }
    let mut parts = Vec::new();
    for (line, size) in axis.sizes.iter().enumerate() {
        if let Some(line) = axis.names.get(line).filter(|line| !line.is_empty()) { parts.push(names(line)); }
        parts.push(px(*size));
    }
    if let Some(line) = axis.names.last().filter(|line| !line.is_empty() && axis.names.len() > axis.sizes.len()) {
        parts.push(names(line));
    }
    Some(parts.join(" "))
}

fn px(v: f32) -> String {
    format!("{}px", if v == 0.0 { 0.0 } else { v })
}

fn serialize_counters(counters: &[(String, i32)]) -> String {
    if counters.is_empty() {
        return "none".to_owned();
    }
    counters
        .iter()
        .map(|(name, value)| format!("{} {value}", serialize_identifier(name)))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) const GRID_LONGHANDS: &[&str] = &[
    "grid-template-rows", "grid-template-columns", "grid-template-areas",
    "grid-auto-rows", "grid-auto-columns", "grid-auto-flow",
];

fn grid_placement_computed_css(style: &crate::types::ComputedStyle, property: &str) -> Option<String> {
    let indices = crate::css::grid_parse::placement_indices(crate::css::properties::resolve(property))?;
    Some(indices.iter().map(|index| crate::css::grid_parse::computed_grid_line(style, *index).css())
        .collect::<Vec<_>>().join(" / "))
}

pub(crate) fn grid_shorthand_longhands(property: &str) -> Option<&'static [&'static str]> {
    if let Some(names) = crate::css::grid_parse::placement_shorthand_longhands(property) { return Some(names); }
    match property {
        "grid" => Some(GRID_LONGHANDS),
        "grid-template" => Some(&GRID_LONGHANDS[..3]),
        _ => None,
    }
}

pub(crate) fn grid_track_css(track: &crate::types::GridTrackSize,
    length: &impl Fn(&crate::types::CssLength) -> String) -> String {
    use crate::types::{CssLength, GridTrackKind};
    let breadth = |kind, value, calc: Option<&CssLength>| match kind {
        GridTrackKind::Fixed => length(&CssLength::Px(value)),
        GridTrackKind::Percent => format!("{value}%"),
        GridTrackKind::Fractional => format!("{value}fr"),
        GridTrackKind::MinContent => "min-content".into(),
        GridTrackKind::MaxContent => "max-content".into(),
        GridTrackKind::Calc => length(calc.expect("checked grid calculation has a length")),
        GridTrackKind::Subgrid => "subgrid".into(),
        _ => "auto".into(),
    };
    match track.kind {
        GridTrackKind::MinMax => format!("minmax({}, {})",
            breadth(track.min_kind, track.min_value, track.min_calc_length.as_ref()),
            breadth(track.max_kind, track.max_value, track.max_calc_length.as_ref())),
        GridTrackKind::FitContent => format!("fit-content({})",
            breadth(track.max_kind, track.max_value, track.max_calc_length.as_ref())),
        _ => breadth(track.kind, track.value, track.calc_length.as_ref()),
    }
}

fn grid_line_names_css(names: &std::collections::HashMap<String, Vec<usize>>, position: usize) -> Option<String> {
    let mut names = names.iter().filter(|(_, positions)| positions.contains(&position))
        .map(|(name, _)| serialize_identifier(name)).collect::<Vec<_>>();
    names.sort_unstable();
    (!names.is_empty()).then(|| format!("[{}]", names.join(" ")))
}

/// The auto-repeat pattern a subgrid axis serializes: `Subgrid` placeholders
/// for its `repeat(auto-fill, <line-names>+)`.
fn subgrid_fill_or(repeat: &[crate::types::GridTrackSize], fill: Option<(usize, usize, usize)>, subgrid: bool)
    -> std::borrow::Cow<'_, [crate::types::GridTrackSize]> {
    match fill.filter(|_| subgrid) {
        Some((at, count, fixed)) => std::borrow::Cow::Owned(vec![crate::types::GridTrackSize {
            value: at as f32, min_value: fixed as f32, ..crate::types::GridTrackSize::subgrid() }; count]),
        None => std::borrow::Cow::Borrowed(repeat),
    }
}

fn grid_tracks_css(tracks: &[crate::types::GridTrackSize],
    names: &std::collections::HashMap<String, Vec<usize>>, repeat: &[crate::types::GridTrackSize],
    repeat_names: Option<&std::collections::HashMap<String, Vec<usize>>>,
    auto_fit: bool, subgrid: bool, length: &impl Fn(&crate::types::CssLength) -> String) -> String {
    if subgrid {
        let mut parts = vec!["subgrid".to_owned()];
        // A `Subgrid` placeholder pattern is `repeat(auto-fill, ...)` at the
        // line its `value` names.
        let auto_fill = repeat.first().filter(|track| track.is_subgrid()).map(|track| track.value as usize);
        let last = names.values().flatten().copied().max();
        let lines = match (last, auto_fill) {
            (Some(last), Some(at)) => (last + 1).max(at),
            (Some(last), None) => last + 1,
            (None, Some(at)) => at,
            (None, None) => 0,
        };
        for position in 0..=lines {
            if auto_fill == Some(position) {
                let pattern = (0..repeat.len()).map(|index| repeat_names
                    .and_then(|names| grid_line_names_css(names, index)).unwrap_or_else(|| "[]".into()))
                    .collect::<Vec<_>>();
                parts.push(format!("repeat(auto-fill, {})", pattern.join(" ")));
            }
            if position == lines { break; }
            if let Some(names) = grid_line_names_css(names, position) { parts.push(names); }
            else if !names.is_empty() { parts.push("[]".into()); }
        }
        return parts.join(" ");
    }
    if tracks.is_empty() { return "none".into(); }
    let mut parts = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        if let Some(names) = grid_line_names_css(names, index) { parts.push(names); }
        if track.kind == crate::types::GridTrackKind::Auto && track.value == -1.0 && !repeat.is_empty() {
            let mut pattern = Vec::new();
            let pattern_names = |position| repeat_names.and_then(|names| grid_line_names_css(names, position));
            for (position, track) in repeat.iter().enumerate() {
                pattern.extend(pattern_names(position));
                pattern.push(grid_track_css(track, length));
            }
            pattern.extend(pattern_names(repeat.len()));
            parts.push(format!("repeat({}, {})", if auto_fit { "auto-fit" } else { "auto-fill" },
                pattern.join(" ")));
        } else { parts.push(grid_track_css(track, length)); }
    }
    if let Some(names) = grid_line_names_css(names, tracks.len()) { parts.push(names); }
    parts.join(" ")
}

fn grid_areas_css(areas: &[Vec<String>]) -> String {
    if areas.is_empty() { "none".into() } else {
        areas.iter().map(|row| format!("\"{}\"", serialize_css_string(&row.join(" "))))
            .collect::<Vec<_>>().join(" ")
    }
}

pub(crate) fn parsed_grid_tracks_css(list: &crate::css::grid_parse::ParsedTrackList) -> String {
    let subgrid = list.tracks.first().is_some_and(|track| track.is_subgrid());
    let tracks = if subgrid { &[][..] } else { list.tracks.as_slice() };
    grid_tracks_css(tracks, &list.line_names, &list.auto_repeat, Some(&list.auto_repeat_names), list.auto_fit, subgrid,
        &crate::html::serializer::serialize_length)
}

/// Shared checked expansion for CSSOM and cached keyframe preparation.
pub(crate) fn expand_grid_shorthand(property: &str, source: &str) -> Option<Vec<(&'static str, String)>> {
    if crate::css::grid_parse::placement_shorthand_longhands(property).is_some() {
        return crate::css::grid_parse::placement_inline_expansion(property, source);
    }
    let names = grid_shorthand_longhands(property)?;
    if let Some(keyword) = crate::css::css_wide_keyword(source) {
        return Some(names.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    if crate::css::apply::value_needs_substitution(source) { return None; }
    let (template, auto_rows, auto_columns, flow) = if property == "grid" {
        let parsed = crate::css::grid_parse::parse_grid_checked(source)?;
        (parsed.template, parsed.auto_rows, parsed.auto_columns, parsed.flow)
    } else {
        (crate::css::grid_parse::parse_grid_template_checked(source)?, Vec::new(), Vec::new(),
            crate::types::GridAutoFlow::Row)
    };
    let auto = |tracks: &[crate::types::GridTrackSize]| {
        if tracks.is_empty() { "auto".into() } else {
            tracks.iter().map(|track| grid_track_css(track, &crate::html::serializer::serialize_length))
                .collect::<Vec<_>>().join(" ")
        }
    };
    let values = [parsed_grid_tracks_css(&template.rows), parsed_grid_tracks_css(&template.columns),
        grid_areas_css(&template.areas), auto(&auto_rows), auto(&auto_columns), grid_flow_css(flow).into()];
    Some(names.iter().zip(values).map(|(name, value)| (*name, value)).collect())
}

fn grid_flow_css(flow: crate::types::GridAutoFlow) -> &'static str {
    use crate::types::GridAutoFlow;
    match flow { GridAutoFlow::Row => "row", GridAutoFlow::Column => "column",
        GridAutoFlow::RowDense => "dense", GridAutoFlow::ColumnDense => "column dense" }
}

pub(crate) fn grid_shorthand_css(property: &str, values: &[String]) -> String {
    if crate::css::grid_parse::placement_shorthand_longhands(property).is_some() {
        return crate::css::grid_parse::placement_shorthand_css(property, values);
    }
    let Some(names) = grid_shorthand_longhands(property) else { return String::new(); };
    if values.len() != names.len() || values.iter().any(String::is_empty) { return String::new(); }
    if let Some(keyword) = crate::css::css_wide_keyword(&values[0]) {
        return if values.iter().all(|value| crate::css::css_wide_keyword(value) == Some(keyword)) {
            keyword.into()
        } else { String::new() };
    }
    if values.iter().any(|value| crate::css::css_wide_keyword(value).is_some()) { return String::new(); }
    let template = || -> Option<String> {
        if values[2] == "none" {
            return Some(if values[0] == "none" && values[1] == "none" { "none".into() }
                else { format!("{} / {}", values[0], values[1]) });
        }
        let areas = crate::css::grid_parse::parse_grid_template_areas_checked(&values[2])?;
        let rows = crate::css::grid_parse::parse_track_list_checked(&values[0])?;
        if rows.tracks.len() != areas.len() || !rows.auto_repeat.is_empty()
            || rows.tracks.iter().any(|track| track.is_subgrid()) { return None; }
        let mut parts = Vec::new();
        for (index, (area, track)) in areas.iter().zip(&rows.tracks).enumerate() {
            if let Some(names) = grid_line_names_css(&rows.line_names, index) { parts.push(names); }
            parts.push(format!("\"{}\" {}", serialize_css_string(&area.join(" ")),
                grid_track_css(track, &crate::html::serializer::serialize_length)));
        }
        if let Some(names) = grid_line_names_css(&rows.line_names, areas.len()) { parts.push(names); }
        let mut result = parts.join(" ");
        if values[1] != "none" { result.push_str(&format!(" / {}", values[1])); }
        Some(result)
    };
    let candidate = if property == "grid-template" || values[3..] == ["auto", "auto", "row"] {
        template()
    } else if values[2] == "none" && values[0] == "none" && values[4] == "auto"
        && matches!(values[5].as_str(), "row" | "dense" | "row dense") {
        Some(format!("auto-flow{} {} / {}", if values[5] == "row" { "" } else { " dense" }, values[3], values[1]))
    } else if values[2] == "none" && values[1] == "none" && values[3] == "auto"
        && matches!(values[5].as_str(), "column" | "column dense") {
        Some(format!("{} / auto-flow{} {}", values[0],
            if values[5] == "column" { "" } else { " dense" }, values[4]))
    } else { None };
    candidate.filter(|value| if property == "grid" { crate::css::grid_parse::validate_grid(value) }
        else { crate::css::grid_parse::validate_grid_template(value) }).unwrap_or_default()
}

pub(crate) fn grid_style_value(style: &crate::types::ComputedStyle, property: &str,
    length: &impl Fn(&crate::types::CssLength) -> String) -> Option<String> {
    let rare = style.rare();
    let auto = |first, rest: &[crate::types::GridTrackSize]| std::iter::once(first).chain(rest)
        .map(|track| grid_track_css(track, length)).collect::<Vec<_>>().join(" ");
    Some(match property {
        "grid-template-rows" => grid_tracks_css(&rare.grid_template_rows, &style.layout.grid_row_line_names,
            &subgrid_fill_or(&rare.auto_repeat_rows, rare.subgrid_auto_fill[1], style.layout.subgrid_rows), rare.auto_repeat_line_names.as_ref().map(|names| &names[1]),
            rare.auto_fit_rows, style.layout.subgrid_rows, length),
        "grid-template-columns" => grid_tracks_css(&rare.grid_template_columns, &style.layout.grid_col_line_names,
            &subgrid_fill_or(&rare.auto_repeat_columns, rare.subgrid_auto_fill[0], style.layout.subgrid_columns), rare.auto_repeat_line_names.as_ref().map(|names| &names[0]),
            rare.auto_fit_columns, style.layout.subgrid_columns, length),
        "grid-template-areas" => grid_areas_css(&rare.grid_template_areas),
        "grid-auto-rows" => auto(&style.layout.grid_auto_rows, &rare.grid_auto_rows_tail),
        "grid-auto-columns" => auto(&style.layout.grid_auto_columns, &rare.grid_auto_columns_tail),
        "grid-auto-flow" => grid_flow_css(style.layout.grid_auto_flow).into(),
        "grid" | "grid-template" => grid_shorthand_css(property,
            &grid_shorthand_longhands(property)?.iter().map(|name| grid_style_value(style, name, length).unwrap())
                .collect::<Vec<_>>()),
        _ => return None,
    })
}

#[cfg(test)]
mod grid_computed_integration_tests {
    use super::*;

    #[test]
    fn grid_computed_six_longhands_roundtrip_and_template_preserves_implicit() {
        for source in ["none", "[top] 20px [bottom] / 80px 1fr",
            "auto-flow dense 12px 24px / 80px 1fr", "20px / auto-flow dense 30px 40px",
            "\"a a\" 20px \"b c\" 30px / 40px 1fr"]
        {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, "gap", "9px");
            crate::css::apply_property(&mut style, "grid", source);
            let expanded = expand_grid_shorthand("grid", source).unwrap();
            for (name, expected) in &expanded {
                assert_eq!(grid_style_value(&style, name, &crate::html::serializer::serialize_length).as_ref(),
                    Some(expected), "source={source} {name}");
            }
            let serialized = grid_style_value(&style, "grid", &crate::html::serializer::serialize_length).unwrap();
            assert!(!serialized.is_empty(), "{source}");
            assert_eq!(expand_grid_shorthand("grid", &serialized), Some(expanded));
            assert_eq!(style.layout.gap, crate::types::CssLength::Px(9.0));
            let auto_rows = style.layout.grid_auto_rows.clone();
            let flow = style.layout.grid_auto_flow;
            crate::css::apply_property(&mut style, "grid-template", "none");
            assert_eq!(style.layout.grid_auto_rows, auto_rows);
            assert_eq!(style.layout.grid_auto_flow, flow);
        }
    }

    #[test]
    fn grid_computed_lengths_and_areas_keep_typed_serialization() {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "grid", "\"a a\" 2em / minmax(20px, 1fr) 30%");
        let context = ComputedPropertyContext { font_px: 10.0, root_font_px: 16.0,
            viewport_w: 800.0, viewport_h: 600.0, base_url: None };
        assert_eq!(computed_property_value(&style, "grid-template-rows", context).as_deref(), Some("20px"));
        assert_eq!(computed_property_value(&style, "grid-template-columns", context).as_deref(),
            Some("minmax(20px, 1fr) 30%"));
        assert_eq!(computed_property_value(&style, "grid-template-areas", context).as_deref(), Some("\"a a\""));
    }
}

fn serialize_quotes(quotes: &crate::types::CssQuotes) -> String {
    match quotes {
        crate::types::CssQuotes::Auto => "auto".to_string(),
        crate::types::CssQuotes::None => "none".to_string(),
        crate::types::CssQuotes::MatchParent => "match-parent".to_string(),
        crate::types::CssQuotes::Pairs(pairs) => pairs
            .iter()
            .map(|s| format!("\"{}\"", serialize_css_string(s)))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// css-text-decor-4 §3.1: a bare `filled`/`open` computes to `circle` in a
/// horizontal typographic mode and `sesame` in a vertical one; a string is
/// re-quoted like every other string value (Chrome 156, WPT
/// `text-emphasis-style-computed`).
fn serialize_text_emphasis_style(s: &crate::types::ComputedStyle) -> String {
    let value = s.text.text_emphasis_style.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        return format!("\"{}\"", serialize_css_string(&value[1..value.len() - 1]));
    }
    // The same test paint applies (`text_emphasis_mark`).
    let vertical = s.text.writing_mode != crate::types::WritingMode::HorizontalTB;
    match value {
        "filled" => if vertical { "sesame".to_owned() } else { "circle".to_owned() },
        "open" => if vertical { "open sesame".to_owned() } else { "open circle".to_owned() },
        other => other.to_owned(),
    }
}

fn serialize_text_overflow(value: &crate::types::TextOverflow) -> String {
    use crate::types::TextOverflow;
    match value {
        TextOverflow::Clip => "clip".into(),
        TextOverflow::Ellipsis => "ellipsis".into(),
        TextOverflow::String(text) => format!("\"{}\"", serialize_css_string(text)),
        TextOverflow::Pair(edges) => format!(
            "{} {}",
            serialize_text_overflow(&edges[0]),
            serialize_text_overflow(&edges[1])
        ),
    }
}

fn serialize_block_ellipsis(value: &crate::types::BlockEllipsis) -> String {
    match value {
        crate::types::BlockEllipsis::NoEllipsis => "no-ellipsis".to_owned(),
        crate::types::BlockEllipsis::Auto => "auto".to_owned(),
        crate::types::BlockEllipsis::String(text) => format!("\"{}\"", serialize_css_string(text)),
    }
}

pub(crate) fn serialize_css_string(s: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for ch in s.chars() {
        match ch {
            '\0' => result.push('\u{fffd}'),
            '\x01'..='\x1f' | '\x7f' => {
                let _ = write!(result, "\\{:x} ", ch as u32);
            }
            '"' | '\\' => {
                result.push('\\');
                result.push(ch);
            }
            _ => result.push(ch),
        }
    }
    result
}

fn radius_pair<F>(len: &F, x: &crate::types::CssLength, y: &crate::types::CssLength) -> String
where
    F: Fn(&crate::types::CssLength) -> String,
{
    let x = len(x);
    let y = len(y);
    if x == y { x } else { format!("{x} {y}") }
}

/// `rgb(r, g, b)` when opaque, `rgba(r, g, b, a)` otherwise — CSSOM's own
/// serialization, and what Chrome answers. A fully transparent colour is
/// `"rgba(0, 0, 0, 0)"`, never the keyword `transparent` (measured).
fn serialize_text_decoration_line(style: &crate::types::ComputedStyle) -> String {
    let mut lines = Vec::with_capacity(3);
    if style.box_.text_decoration.underline { lines.push("underline"); }
    if style.box_.text_decoration.overline { lines.push("overline"); }
    if style.box_.text_decoration.strikethrough { lines.push("line-through"); }
    if style.box_.text_decoration.blink { lines.push("blink"); }
    if style.box_.text_decoration.spelling_error { lines.push("spelling-error"); }
    if style.box_.text_decoration.grammar_error { lines.push("grammar-error"); }
    if lines.is_empty() { "none".to_string() } else { lines.join(" ") }
}

fn decoration_computed_shorthand(style: &crate::types::ComputedStyle, thickness: String) -> String {
    let thickness = if style.rare().text_decoration_from_font { "from-font".into() } else { thickness };
    crate::css::value_parse::decoration_shorthand_css(&[
        serialize_text_decoration_line(style),
        serialize_text_decoration_style(style.box_.text_decoration_style).into(),
        if style.rare().text_decoration_current_color
            && style.box_.text_decoration_color.unwrap_or(style.text.color) == style.text.color { "currentcolor".into() }
            else { serialize_color(style.box_.text_decoration_color.unwrap_or(style.text.color)) }, thickness,
    ])
}

fn serialize_text_decoration_style(style: crate::types::TextDecorationStyle) -> &'static str {
    use crate::types::TextDecorationStyle::*;
    match style { Solid => "solid", Double => "double", Dotted => "dotted", Dashed => "dashed", Wavy => "wavy" }
}

/// fill-stroke-3 `text-decoration-fill`/`-stroke`: as specified, with the
/// colour in its computed form (WPT `text-decoration-fill-computed`).
fn decoration_paint_css(paint: &crate::types::DecorationPaint) -> String {
    use crate::types::DecorationPaint as P;
    match paint {
        P::MatchText => "match-text".to_string(),
        P::None => "none".to_string(),
        P::ContextFill => "context-fill".to_string(),
        P::ContextStroke => "context-stroke".to_string(),
        P::CurrentColor => "currentcolor".to_string(),
        P::Color(color) => serialize_color(*color),
        P::Url(url, fallback) => {
            let escaped: String = url.chars().flat_map(|c| match c {
                '"' | '\\' => vec!['\\', c],
                c => vec![c],
            }).collect();
            match fallback {
                None => format!("url(\"{escaped}\")"),
                Some(fallback) => format!("url(\"{escaped}\") {}", decoration_paint_css(fallback)),
            }
        }
    }
}

pub(crate) fn serialize_color(c: crate::types::Color) -> String {
    if c.a == 255 {
        format!("rgb({}, {}, {})", c.r, c.g, c.b)
    } else {
        let alpha = (c.a as f32 / 255.0 * 100.0).round() / 100.0;
        format!("rgba({}, {}, {}, {})", c.r, c.g, c.b, alpha)
    }
}

fn serialize_box_shadows(shadows: &[crate::types::BoxShadow]) -> String {
    if shadows.is_empty() {
        return "none".into();
    }
    shadows
        .iter()
        .map(|shadow| {
            format!(
                "{} {}px {}px {}px {}px{}",
                serialize_color(shadow.color),
                trim_f32(shadow.offset_x),
                trim_f32(shadow.offset_y),
                trim_f32(shadow.blur),
                trim_f32(shadow.spread),
                if shadow.inset { " inset" } else { "" },
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_text_shadows(shadows: &[crate::types::TextShadow]) -> String {
    if shadows.is_empty() {
        return "none".into();
    }
    shadows
        .iter()
        .map(|shadow| {
            format!(
                "{} {}px {}px {}px",
                serialize_color(shadow.color),
                trim_f32(shadow.offset_x),
                trim_f32(shadow.offset_y),
                trim_f32(shadow.blur)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_scrollbar_color(s: &crate::types::ComputedStyle) -> String {
    match (s.scrollbar_thumb_color, s.scrollbar_track_color) {
        (Some(thumb), Some(track)) => {
            format!("{} {}", serialize_color(thumb), serialize_color(track))
        }
        _ => "auto".to_string(),
    }
}

struct BackgroundImageReadback<'a> {
    url: &'a str,
    image_set: Option<&'a str>,
    solid_source: Option<&'a str>,
    kind: crate::types::GradientType,
    direction: crate::types::GradientDirection,
    shape: crate::types::GradientRadialShape,
    size: crate::types::GradientRadialSize,
    radii: [&'a crate::types::CssLength; 2],
    position: [&'a crate::types::CssLength; 2],
    stops: &'a [crate::types::GradientStop],
    interpolation: Option<crate::css::color_interpolation::ColorInterpolationMethod>,
}

impl<'a> From<&'a crate::types::ComputedStyle> for BackgroundImageReadback<'a> {
    fn from(s: &'a crate::types::ComputedStyle) -> Self {
        Self {
            url: &s.background.background_image_url,
            image_set: s.rare().background_image_set_source.as_deref()
                .or(s.rare().gradient_filter.as_deref()),
            solid_source: s.rare().background_image_source.as_deref(),
            kind: s.background.gradient_type,
            direction: s.background.gradient_direction,
            shape: s.background.gradient_radial_shape,
            size: s.background.gradient_radial_size,
            radii: [&s.background.gradient_radial_radius_x, &s.background.gradient_radial_radius_y],
            position: [&s.background.gradient_radial_position_x, &s.background.gradient_radial_position_y],
            stops: &s.rare().gradient_stops,
            interpolation: s.rare().gradient_interpolation,
        }
    }
}

impl<'a> From<&'a crate::types::BackgroundLayer> for BackgroundImageReadback<'a> {
    fn from(s: &'a crate::types::BackgroundLayer) -> Self {
        Self {
            url: &s.image_url,
            image_set: s.image_set_source.as_deref().or(s.gradient_filter.as_deref()),
            solid_source: s.image_source.as_deref(),
            kind: s.gradient_type,
            direction: s.gradient_direction,
            shape: s.gradient_radial_shape,
            size: s.gradient_radial_size,
            radii: [&s.gradient_radial_radius_x, &s.gradient_radial_radius_y],
            position: [&s.gradient_radial_position_x, &s.gradient_radial_position_y],
            stops: &s.gradient_stops,
            interpolation: s.gradient_interpolation,
        }
    }
}

impl BackgroundImageReadback<'_> {
    fn serialize(
        &self,
        len: &impl Fn(&crate::types::CssLength) -> String,
        color: &impl Fn(&crate::types::GradientStop) -> String,
        base_url: Option<&str>,
    ) -> String {
        use crate::types::{
            CssLength, GradientDirection, GradientRadialShape, GradientRadialSize, GradientType,
            GradientStopPosition,
        };
        if let Some(source) = self.image_set {
            return serialize_image_set(source, base_url);
        }
        // css-paint-api-1 §5: `paint()` computes as specified.
        if let Some(source) = self.solid_source
            && crate::css::paint_function::is_paint_source(Some(source))
        {
            return source.to_owned();
        }
        // css-images-5 §2.1: `image(<src>, <color>)` reads back whole, its
        // URL absolute.
        if !self.url.is_empty() && self.kind != GradientType::None
            && crate::css::property_defs::is_image_fallback_source(self.solid_source)
            && let Some(source) = self.solid_source
            && let Some((_, end)) = crate::css::apply::parse_url_function(&source["image(".len()..])
        {
            let color = source["image(".len() + end..].trim_start_matches([',', ' ']);
            let color = color.strip_suffix(')').unwrap_or(color);
            return format!("image({}, {color})", serialize_image_url(self.url, base_url));
        }
        if !self.url.is_empty() {
            return serialize_image_url(self.url, base_url);
        }
        // css-images-4: `image(<color>)` / colour `cross-fade()` keep their own
        // form; the gradient is only how they paint. A forced-colours `none`
        // (gradient type cleared) still reads `none`.
        if let Some(source) = self.solid_source && self.kind != GradientType::None {
            if !source.is_empty() { return source.to_owned(); }
            if let Some(stop) = self.stops.first() { return format!("image({})", color(stop)); }
        }
        let function = match self.kind {
            GradientType::Linear => "linear-gradient",
            GradientType::Radial => "radial-gradient",
            GradientType::RepeatingLinear => "repeating-linear-gradient",
            GradientType::RepeatingRadial => "repeating-radial-gradient",
            GradientType::Conic => "conic-gradient",
            GradientType::RepeatingConic => "repeating-conic-gradient",
            GradientType::None => return "none".into(),
        };
        let mut parts = Vec::with_capacity(self.stops.len() + 1);
        if self.kind.is_conic() {
            let angle = match self.direction { GradientDirection::Angle(angle) => angle, _ => 0.0 };
            let mut descriptor = Vec::new();
            if angle != 0.0 {
                descriptor.push(format!("from {}deg", trim_f32(angle)));
            }
            if self.position.iter().any(|p| **p != CssLength::Percent(50.0)) {
                descriptor.push(format!("at {} {}", len(self.position[0]), len(self.position[1])));
            }
            if !descriptor.is_empty() { parts.push(descriptor.join(" ")); }
        } else if self.kind.is_radial() {
            let mut descriptor = Vec::new();
            if self.shape == GradientRadialShape::Circle && matches!(self.radii[0], CssLength::Auto)
            {
                descriptor.push("circle".to_owned());
            }
            if !matches!(self.radii[0], CssLength::Auto) {
                descriptor.push(len(self.radii[0]));
                if self.shape == GradientRadialShape::Ellipse {
                    descriptor.push(len(self.radii[1]));
                }
            } else if self.size != GradientRadialSize::FarthestCorner {
                descriptor.push(
                    match self.size {
                        GradientRadialSize::ClosestSide => "closest-side",
                        GradientRadialSize::FarthestSide => "farthest-side",
                        GradientRadialSize::ClosestCorner => "closest-corner",
                        GradientRadialSize::FarthestCorner => "farthest-corner",
                    }
                    .into(),
                );
            }
            if self
                .position
                .iter()
                .any(|p| **p != CssLength::Percent(50.0))
            {
                descriptor.push(format!(
                    "at {} {}",
                    len(self.position[0]),
                    len(self.position[1])
                ));
            }
            if !descriptor.is_empty() {
                parts.push(descriptor.join(" "));
            }
        } else {
            match self.direction {
                GradientDirection::Angle(angle) if angle != 180.0 => {
                    parts.push(format!("{}deg", trim_f32(angle)));
                }
                GradientDirection::Corner { x, y } => parts.push(format!(
                    "to {} {}",
                    if x > 0 { "right" } else { "left" },
                    if y > 0 { "bottom" } else { "top" },
                )),
                _ => {}
            }
        }
        if let Some(method) = self.interpolation {
            let value = method.css();
            if let Some(descriptor) = parts.first_mut() {
                descriptor.push(' ');
                descriptor.push_str(&value);
            } else { parts.push(value); }
        }
        let serialize_position = |position: &GradientStopPosition| match position {
            GradientStopPosition::LengthPercentage(value) => len(value),
            GradientStopPosition::Angle(value) => format!("{}deg", trim_f32(*value)),
        };
        for (index, stop) in self.stops.iter().enumerate() {
            let position = stop.authored_position.as_ref();
            if stop.interpolation_hint {
                if let Some(position) = position {
                    parts.push(serialize_position(position));
                }
                continue;
            }
            let color = color(stop);
            let default_endpoint = match position {
                Some(GradientStopPosition::LengthPercentage(CssLength::Percent(value))) =>
                    (index == 0 && *value == 0.0) || (index + 1 == self.stops.len() && *value == 100.0),
                Some(GradientStopPosition::Angle(value)) =>
                    (index == 0 && *value == 0.0) || (index + 1 == self.stops.len() && *value == 360.0),
                _ => false,
            };
            parts.push(match position {
                Some(position) if !default_endpoint => format!("{color} {}", serialize_position(position)),
                _ => color,
            });
        }
        format!("{function}({})", parts.join(", "))
    }
}

/// css-content-3 computed `content` of an element, as Blink serializes it:
/// `normal`/`none`, strings double-quoted, URLs absolute, image functions in
/// their computed form, quote keywords and counter/attr functions kept, and
/// alternative text after ` / `.
fn serialize_element_content(
    content: &str,
    len: &impl Fn(&crate::types::CssLength) -> String,
    base_url: &str,
) -> String {
    let content = content.trim();
    if content.is_empty() || content.eq_ignore_ascii_case("normal") { return "normal".into(); }
    if content.eq_ignore_ascii_case("none") { return "none".into(); }
    let quote = |text: &str| {
        let mut out = String::from("\"");
        for ch in text.chars() {
            match ch {
                '"' | '\\' => { out.push('\\'); out.push(ch); }
                ch if ch.is_control() => out.push_str(&format!("\\{:x} ", ch as u32)),
                ch => out.push(ch),
            }
        }
        out.push('"');
        out
    };
    let mut parts = Vec::new();
    for token in crate::css::syntax::split_component_tokens(content) {
        if token == "/" { parts.push("/".to_string()); continue; }
        if let Some(text) = crate::css::content_string_token(token) { parts.push(quote(&text)); continue; }
        let lower = token.to_ascii_lowercase();
        let image = lower.starts_with("url(") || lower.contains("gradient(") || lower.starts_with("image-set(")
            || lower.starts_with("-webkit-image-set(");
        if image {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, "background-image", token);
            let serialized = serialize_background_image(&style, len, base_url);
            parts.push(if serialized == "none" { token.to_string() } else { serialized });
        } else {
            parts.push(token.to_string());
        }
    }
    parts.join(" ")
}

fn serialize_background_image(
    s: &crate::types::ComputedStyle,
    len: &impl Fn(&crate::types::CssLength) -> String,
    base_url: &str,
) -> String {
    serialize_background_images(s, len, &|stop| serialize_color(stop.color), Some(base_url))
}

pub(super) fn serialize_specified_background_image(s: &crate::types::ComputedStyle) -> String {
    serialize_background_images(
        s,
        &crate::html::serializer::serialize_length,
        &|stop| {
            if let Some(source) = &stop.current_source {
                source.to_string()
            } else if stop.current_color {
                "currentColor".into()
            } else {
                serialize_color(stop.color)
            }
        },
        None,
    )
}

fn serialize_background_images(
    s: &crate::types::ComputedStyle,
    len: &impl Fn(&crate::types::CssLength) -> String,
    color: &impl Fn(&crate::types::GradientStop) -> String,
    base_url: Option<&str>,
) -> String {
    let first = BackgroundImageReadback::from(s).serialize(len, color, base_url);
    if s.rare().background_image_count <= 1 {
        return first;
    }
    std::iter::once(first)
        .chain(
            s.rare()
                .additional_background_layers
                .iter()
                .take(s.rare().background_image_count - 1)
                .map(|layer| BackgroundImageReadback::from(layer).serialize(len, color, base_url)),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_border_image_source(s: &crate::types::ComputedStyle,
    len: &impl Fn(&crate::types::CssLength) -> String, base_url: Option<&str>) -> String
{
    if let Some(gradient) = crate::css::property_defs::border_image_gradient(s)
        && let Some(image) = gradient.gradient() {
        return BackgroundImageReadback::from(image).serialize(len, &|stop| {
            serialize_color(if stop.current_color { stop.current_color_value(s.text.color) } else { stop.color })
        }, base_url);
    }
    if let Some(url) = crate::css::extract_url(&s.border.border_image_source) {
        return serialize_image_url(&url, base_url);
    }
    if s.border.border_image_source.eq_ignore_ascii_case("none") {
        "none".into()
    } else {
        serialize_image_set(&s.border.border_image_source, base_url)
    }
}

fn compact_border_image_sides(mut values: Vec<String>) -> String {
    let Some(first) = values.first() else { return String::new(); };
    let second = values.get(1).unwrap_or(first);
    let third = values.get(2).unwrap_or(first);
    let fourth = values.get(3).unwrap_or(second);
    let count = if fourth != second { 4 } else if third != first { 3 }
        else if second != first { 2 } else { 1 };
    values.truncate(count);
    values.join(" ")
}

fn serialize_border_image_slice(value: &str) -> String {
    use crate::css::property_defs::{BorderImageSliceValue, parse_border_image_slice_value};
    let mut fill = false;
    let values = crate::css::property_defs::split_top_level_whitespace(value).into_iter()
        .filter_map(|token| {
            if token.eq_ignore_ascii_case("fill") { fill = true; return None; }
            match parse_border_image_slice_value(token)? {
                BorderImageSliceValue::Number(value) => Some(value.to_string()),
                BorderImageSliceValue::Percent(value) => Some(format!("{value}%")),
            }
        }).collect();
    let mut serialized = compact_border_image_sides(values);
    if fill { serialized.push_str(" fill"); }
    serialized
}

fn serialize_border_image_sides(value: &str, width: bool,
    length: &impl Fn(&crate::types::CssLength) -> String) -> String {
    use crate::css::property_defs::{BorderImageSideValue, parse_border_image_side_value};
    compact_border_image_sides(crate::css::property_defs::split_top_level_whitespace(value).into_iter()
        .filter_map(|token| Some(match parse_border_image_side_value(token, width)? {
            BorderImageSideValue::Number(value) => value.to_string(),
            BorderImageSideValue::Length(value) => length(&value),
            BorderImageSideValue::Auto => "auto".into(),
        })).collect())
}

// Computed lengths retain percentages; only a property's used-value path
// supplies a percentage basis. Resolving with zero isolates absolute terms.
fn serialize_computed_length(
    value: &crate::types::CssLength,
    resolve: &impl Fn(&crate::types::CssLength) -> f32,
) -> String {
    use crate::types::CssLength;
    match value {
        CssLength::Auto => "auto".into(),
        CssLength::None => "none".into(),
        CssLength::Content => "content".into(),
        CssLength::MinContent => "min-content".into(),
        CssLength::MaxContent => "max-content".into(),
        CssLength::FitContent => "fit-content".into(),
        CssLength::Stretch => "stretch".into(),
        CssLength::FitContentArg(arg) => {
            format!("fit-content({})", serialize_computed_length(arg, resolve))
        }
        CssLength::CalcSize(size) => crate::css::calc::serialize_calc_size(size,
            &|leaf| serialize_computed_length(leaf, resolve)),
        CssLength::Percent(p) => format!("{p}%"),
        CssLength::Calc(terms) if terms[0] != 0.0 => {
            let absolute = resolve(value);
            let sign = if absolute < 0.0 { "-" } else { "+" };
            format!("calc({}% {sign} {})", terms[0], px(absolute.abs()))
        }
        CssLength::CalcExpr(node) if value.has_percentage() => {
            // Axis binding can make a formerly noncompact logical-unit tree
            // linear. Serialize it like an equivalent compact computed value.
            if let Some(linear) = crate::css::calc::linear_length(node) {
                return serialize_computed_length(&linear, resolve);
            }
            format!("calc({})", crate::css::serialize_calculation(node,
                &|value| serialize_computed_length(value, resolve)))
        },
        CssLength::Min(args) | CssLength::Max(args) if value.has_percentage() => {
            let name = if matches!(value, CssLength::Min(_)) {
                "min"
            } else {
                "max"
            };
            let args: Vec<_> = args
                .iter()
                .map(|arg| serialize_computed_length(arg, resolve))
                .collect();
            format!("{name}({})", args.join(", "))
        }
        CssLength::Clamp(args) if value.has_percentage() => {
            let args: Vec<_> = args
                .iter()
                .enumerate()
                .map(|(i, arg)| {
                    if (i == 0 && matches!(arg, CssLength::Px(v) if *v == f32::NEG_INFINITY))
                        || (i == 2 && matches!(arg, CssLength::Px(v) if *v == f32::INFINITY))
                    {
                        "none".into()
                    } else {
                        serialize_computed_length(arg, resolve)
                    }
                })
                .collect();
            format!("clamp({})", args.join(", "))
        }
        _ => px(resolve(value)),
    }
}

fn serialize_computed_nonnegative_size(
    value: &crate::types::CssLength,
    resolve: &impl Fn(&crate::types::CssLength) -> f32,
) -> String {
    use crate::types::CssLength;
    match value {
        CssLength::Percent(percent) => format!("{}%", percent.max(0.0)),
        CssLength::FitContentArg(argument) => {
            format!("fit-content({})", serialize_computed_nonnegative_size(argument, resolve))
        }
        CssLength::Auto | CssLength::None | CssLength::Content | CssLength::MinContent
        | CssLength::MaxContent | CssLength::FitContent | CssLength::Stretch | CssLength::CalcSize(_) => {
            serialize_computed_length(value, resolve)
        }
        value if value.has_percentage() => serialize_computed_length(value, resolve),
        // Clamp the final calculation, not its leaves. Percentages require a
        // used-value basis and must not be resolved against zero here.
        value => px(resolve(value).max(0.0)),
    }
}

fn serialize_background_size(
    s: &crate::types::ComputedStyle,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    serialize_image_size(
        s.background.background_size,
        &s.background.background_size_w,
        &s.background.background_size_h,
        len,
    )
}

fn serialize_image_size(
    size: crate::types::BackgroundSize,
    width: &crate::types::CssLength,
    height: &crate::types::CssLength,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    match size {
        crate::types::BackgroundSize::Auto => "auto".to_string(),
        crate::types::BackgroundSize::Cover => "cover".to_string(),
        crate::types::BackgroundSize::Contain => "contain".to_string(),
        crate::types::BackgroundSize::Explicit => {
            let width = len(width);
            let height = len(height);
            if height == "auto" {
                width
            } else {
                format!("{width} {height}")
            }
        }
    }
}

fn serialize_background_repeat(repeat: crate::types::BackgroundRepeat) -> String {
    fn axis(axis: crate::types::BackgroundRepeatAxis) -> &'static str {
        match axis {
            crate::types::BackgroundRepeatAxis::Repeat => "repeat",
            crate::types::BackgroundRepeatAxis::NoRepeat => "no-repeat",
            crate::types::BackgroundRepeatAxis::Space => "space",
            crate::types::BackgroundRepeatAxis::Round => "round",
        }
    }

    match repeat {
        crate::types::BackgroundRepeat::Repeat => "repeat".to_string(),
        crate::types::BackgroundRepeat::RepeatX => "repeat-x".to_string(),
        crate::types::BackgroundRepeat::RepeatY => "repeat-y".to_string(),
        crate::types::BackgroundRepeat::NoRepeat => "no-repeat".to_string(),
        crate::types::BackgroundRepeat::Space => "space".to_string(),
        crate::types::BackgroundRepeat::Round => "round".to_string(),
        crate::types::BackgroundRepeat::TwoValue(x, y) => format!("{} {}", axis(x), axis(y)),
    }
}

fn serialize_background_clip(clip: crate::types::BackgroundClip) -> String {
    match clip {
        crate::types::BackgroundClip::BorderBox => "border-box",
        crate::types::BackgroundClip::PaddingBox => "padding-box",
        crate::types::BackgroundClip::ContentBox => "content-box",
        crate::types::BackgroundClip::Text => "text",
        crate::types::BackgroundClip::BorderArea => "border-area",
        crate::types::BackgroundClip::BorderAreaText => "border-area text",
    }
    .to_string()
}

fn serialize_background_attachment(attachment: crate::types::BackgroundAttachment) -> String {
    match attachment {
        crate::types::BackgroundAttachment::Scroll => "scroll",
        crate::types::BackgroundAttachment::Fixed => "fixed",
        crate::types::BackgroundAttachment::Local => "local",
    }
    .to_string()
}

fn serialize_border_style(v: crate::types::BorderStyle) -> String {
    use crate::types::BorderStyle as B;
    match v {
        B::None => "none",
        B::Hidden => "hidden",
        B::Solid => "solid",
        B::Dashed => "dashed",
        B::Dotted => "dotted",
        B::Double => "double",
        B::Groove => "groove",
        B::Ridge => "ridge",
        B::Inset => "inset",
        B::Outset => "outset",
    }
    .to_string()
}

/// css-fonts-4 §2.4: `oblique` keeps its authored angle, if any.
pub(crate) fn serialize_font_style(font: &crate::types::FontGroup) -> String {
    match (font.font_style, font.font_style_oblique_angle) {
        (crate::types::FontStyle::Normal, _) => "normal".into(),
        (crate::types::FontStyle::Italic, _) => "italic".into(),
        (crate::types::FontStyle::Oblique, None) => "oblique".into(),
        (crate::types::FontStyle::Oblique, Some(angle)) =>
            format!("oblique {}", crate::css::calc::serialize_math_literal(angle, "deg")),
    }
}

pub(crate) fn serialize_font_family_list(value: &str) -> String {
    crate::css::font::font_families_for_render(crate::types::CjkLocale::split_family(value).1)
        .iter()
        .map(|family| if family.quoted {
            format!("\"{}\"", serialize_css_string(&family.name))
        } else if family.script_generic.is_some() {
            family.name.clone()
        } else { serialize_font_family_name(&family.name) })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn serialize_font_variant(style: &crate::types::ComputedStyle) -> String {
    let values = [&style.font.font_variant_ligatures, &style.font.font_variant_caps,
        &style.font.font_variant_alternates, &style.font.font_variant_numeric,
        &style.font.font_variant_east_asian, &style.font.font_variant_position, &style.font.font_variant_emoji];
    if style.font.font_variant_ligatures == "none" {
        return if values[1..].iter().all(|value| value.as_str() == "normal") {
            "none".into()
        } else { String::new() };
    }
    let values: Vec<&str> = values.into_iter().map(String::as_str)
        .filter(|value| *value != "normal").collect();
    if values.is_empty() { "normal".into() } else { values.join(" ") }
}

pub(crate) fn serialize_font_feature_settings(settings: &[(String, u32)]) -> String {
    if settings.is_empty() { return String::from("normal"); }
    settings.iter().map(|(tag, value)| {
        let tag = format!("\"{}\"", serialize_css_string(tag));
        if *value == 1 { tag } else { format!("{tag} {value}") }
    }).collect::<Vec<_>>().join(", ")
}

pub(crate) fn serialize_font_variation_settings(settings: &[(String, f32)]) -> String {
    if settings.is_empty() { return String::from("normal"); }
    settings.iter().map(|(tag, value)| format!("\"{}\" {}", serialize_css_string(tag),
        crate::css::calc::serialize_math_literal(*value, "")))
        .collect::<Vec<_>>().join(", ")
}

fn serialize_font_family_name(name: &str) -> String {
    if is_css_family_identifier(name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn serialize_font_synthesis(s: &crate::types::ComputedStyle) -> String {
    use webcanvas::fonts::FontSynthesisStyle;
    // `auto` is not a shorthand value; every enabled longhand is listed
    // (WPT `font-synthesis-computed`).
    if !s.font.font_synthesis_weight
        && s.font.font_synthesis_style == FontSynthesisStyle::None
        && !s.font.font_synthesis_small_caps
        && !s.font.font_synthesis_position
    {
        return "none".to_string();
    }
    let mut parts = Vec::new();
    if s.font.font_synthesis_weight {
        parts.push("weight");
    }
    match s.font.font_synthesis_style {
        FontSynthesisStyle::Auto => parts.push("style"),
        FontSynthesisStyle::ObliqueOnly => parts.push("oblique-only"),
        FontSynthesisStyle::None => {}
    }
    if s.font.font_synthesis_small_caps {
        parts.push("small-caps");
    }
    if s.font.font_synthesis_position {
        parts.push("position");
    }
    parts.join(" ")
}

fn serialize_font_synthesis_longhand(enabled: bool) -> String {
    if enabled { "auto" } else { "none" }.to_string()
}

fn serialize_font_synthesis_style(style: webcanvas::fonts::FontSynthesisStyle) -> String {
    use webcanvas::fonts::FontSynthesisStyle;
    match style {
        FontSynthesisStyle::Auto => "auto",
        FontSynthesisStyle::None => "none",
        FontSynthesisStyle::ObliqueOnly => "oblique-only",
    }.to_string()
}

fn rare_or(value: &str, initial: &str) -> String {
    if value.is_empty() {
        initial.to_string()
    } else {
        value.to_string()
    }
}

fn serialize_mask_positions(
    value: &str,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    if value.is_empty() {
        return "0% 0%".into();
    }
    crate::css::value_parse::split_top_level_commas(value)
        .into_iter()
        .map(|layer| {
            crate::css::property_defs::parse_background_position_pair(layer)
                .map(|(x, y)| format!("{} {}", len(&x), len(&y)))
                .unwrap_or_else(|| layer.trim().to_string())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_mask_sizes(value: &str, len: &impl Fn(&crate::types::CssLength) -> String) -> String {
    if value.is_empty() {
        return "auto".into();
    }
    crate::css::value_parse::split_top_level_commas(value)
        .into_iter()
        .map(|layer| {
            crate::css::property_defs::parse_background_size_layer(layer)
                .map(|(size, width, height)| serialize_image_size(size, &width, &height, len))
                .unwrap_or_else(|| layer.trim().to_string())
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_mask(
    s: &crate::types::ComputedStyle,
    base_url: Option<&str>,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    let rare = s.rare();
    let images = serialize_mask_images_with_base(s, base_url, len);
    let images = crate::css::value_parse::split_top_level_commas(&images);
    let positions = serialize_mask_positions(&rare.mask_position, len);
    let sizes = serialize_mask_sizes(&rare.mask_size, len);
    let properties = [
        (&positions, "0% 0%"),
        (&sizes, "auto"),
        (&rare.mask_repeat, "repeat"),
        (&rare.mask_origin, "border-box"),
        (&rare.mask_clip, "border-box"),
        (&rare.mask_composite, "add"),
        (&rare.mask_mode, "match-source"),
    ];
    let lists: Vec<_> = properties
        .iter()
        .map(|(value, initial)| {
            let values = crate::css::value_parse::split_top_level_commas(value);
            (0..images.len())
                .map(|index| {
                    if values.is_empty() {
                        *initial
                    } else {
                        values[index % values.len()].trim()
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    images
        .iter()
        .enumerate()
        .map(|(index, image)| {
            format!(
                "{} {} / {} {} {} {} {} {}",
                image.trim(),
                lists[0][index],
                lists[1][index],
                lists[2][index],
                lists[3][index],
                lists[4][index],
                lists[5][index],
                lists[6][index],
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn serialize_mask_images(s: &crate::types::ComputedStyle) -> String {
    serialize_mask_images_with_base(s, None, &crate::html::serializer::serialize_length)
}

fn serialize_mask_images_with_base(
    s: &crate::types::ComputedStyle,
    base_url: Option<&str>,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    let rare = s.rare();
    std::iter::once((
        rare.mask_image_url.as_str(),
        rare.mask_image_set_source.as_deref(),
        rare.mask_gradient.as_deref(),
    ))
    .chain(rare.additional_mask_images.iter().map(|layer| {
        (
            layer.url.as_str(),
            layer.image_set_source.as_deref(),
            layer.gradient.as_deref(),
        )
    }))
    .map(|(url, image_set, gradient)| {
        // A `paint()` layer serializes as its canonical text.
        if let Some(gradient) = gradient.filter(|gradient| gradient.is_paint()) {
            return gradient.source.clone();
        }
        if let Some((generated, gradient)) = gradient.and_then(|generated| Some((generated, generated.gradient()?))) {
            return if base_url.is_some() {
                BackgroundImageReadback::from(gradient).serialize(
                    len,
                    &|stop| {
                        serialize_color(if stop.current_color {
                            stop.current_color_value(s.text.color)
                        } else {
                            stop.color
                        })
                    },
                    base_url,
                )
            } else {
                generated.source.clone()
            };
        }
        image_set
            .map(|source| serialize_image_set(source, base_url))
            .unwrap_or_else(|| {
                if url.is_empty() {
                    "none".to_string()
                } else {
                    serialize_image_url(url, base_url)
                }
            })
    })
    .collect::<Vec<_>>()
    .join(", ")
}

fn serialize_image_url(url: &str, base_url: Option<&str>) -> String {
    let resolved = base_url.map(|base| {
        crate::dom::url::parse(base, None)
            .and_then(|base| crate::dom::url::parse(url, Some(&base)))
            .map(|url| url.href())
            .unwrap_or_else(|| crate::html::resolve_url(url, base))
    });
    format!(
        "url(\"{}\")",
        serialize_css_string(resolved.as_deref().unwrap_or(url))
    )
}

fn serialize_image_set(source: &str, base_url: Option<&str>) -> String {
    let Some(base_url) = base_url else {
        return source.to_owned();
    };
    let Some(candidates) = crate::css::property_defs::parse_image_set_candidates(source) else {
        return source.to_owned();
    };
    let options = candidates
        .iter()
        .map(|candidate| {
            let mut option = format!(
                "{} {}dppx",
                serialize_image_url(&candidate.url, Some(base_url)),
                candidate.resolution
            );
            if let Some(mime) = &candidate.mime_type {
                option.push_str(&format!(" type(\"{}\")", serialize_css_string(mime)));
            }
            option
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("image-set({options})")
}

fn serialize_transition_property(s: &crate::types::ComputedStyle) -> String {
    join_transition_values(s, crate::types::TransitionLonghand::Property, |tr| tr.property.clone(), "all")
}

fn serialize_transition_shorthand(s: &crate::types::ComputedStyle) -> String {
    if s.rare().transitions.is_empty() {
        let parts = [serialize_transition_property(s), serialize_transition_duration(s),
            serialize_transition_timing_function(s), serialize_transition_delay(s), serialize_transition_behavior(s)];
        if parts.iter().any(|part| part.contains(',')) {
            return parts.join(" ");
        }
        let [property, duration, easing, delay, behavior] = parts;
        return shortest_transition_item(&property, &duration, &easing, &delay, &behavior);
    }
    s.rare()
        .transitions
        .iter()
        .map(|tr| shortest_transition_item(&tr.property, &serialize_time_ms(tr.duration_ms),
            &serialize_easing(&tr.timing_fn), &serialize_time_ms(tr.delay_ms),
            if tr.allow_discrete { "allow-discrete" } else { "normal" }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// One `<single-transition>` in Chrome 155's shortest form: initial
/// components are dropped, except a `0s` duration that a delay follows;
/// an all-initial item is `all` (`opacity 1s`, `width linear`, `1s`).
fn shortest_transition_item(property: &str, duration: &str, easing: &str, delay: &str, behavior: &str) -> String {
    let mut parts = Vec::with_capacity(5);
    if property != "all" { parts.push(property); }
    if duration != "0s" || delay != "0s" { parts.push(duration); }
    if easing != "ease" { parts.push(easing); }
    if delay != "0s" { parts.push(delay); }
    if behavior != "normal" { parts.push(behavior); }
    if parts.is_empty() { "all".to_string() } else { parts.join(" ") }
}

fn serialize_transition_duration(s: &crate::types::ComputedStyle) -> String {
    join_transition_values(s, crate::types::TransitionLonghand::Duration, |tr| serialize_time_ms(tr.duration_ms), "0s")
}

fn serialize_transition_timing_function(s: &crate::types::ComputedStyle) -> String {
    join_transition_values(s, crate::types::TransitionLonghand::TimingFunction, |tr| serialize_easing(&tr.timing_fn), "ease")
}

fn serialize_transition_delay(s: &crate::types::ComputedStyle) -> String {
    join_transition_values(s, crate::types::TransitionLonghand::Delay, |tr| serialize_time_ms(tr.delay_ms), "0s")
}

fn serialize_transition_behavior(s: &crate::types::ComputedStyle) -> String {
    join_transition_values(
        s,
        crate::types::TransitionLonghand::Behavior,
        |tr| {
            if tr.allow_discrete {
                "allow-discrete".to_string()
            } else {
                "normal".to_string()
            }
        },
        "normal",
    )
}

fn join_transition_values<F>(s: &crate::types::ComputedStyle, field: crate::types::TransitionLonghand, map: F, initial: &str) -> String
where
    F: Fn(&crate::types::ParsedTransition) -> String,
{
    let source = s.rare().transition_longhands.as_ref()
        .map(|longhands| longhands.values(field)).unwrap_or(&s.rare().transitions);
    let values: Vec<_> = source.iter().map(map).collect();
    if values.is_empty() {
        initial.to_string()
    } else {
        values.join(", ")
    }
}

fn serialize_animation_name(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::Name, |anim| serialize_animation_identifier(&anim.name), "none")
}

pub(crate) fn serialize_animation_identifier(name: &str) -> String {
    if name.is_empty() {
        "none".to_string()
    } else if [
        "none",
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "default",
    ]
    .iter()
    .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        format!("\"{}\"", serialize_css_string(name))
    } else {
        serialize_identifier(name)
    }
}

fn serialize_animation_shorthand_identifier(name: &str) -> String {
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "linear"
            | "ease"
            | "ease-in"
            | "ease-out"
            | "ease-in-out"
            | "step-start"
            | "step-end"
            | "normal"
            | "reverse"
            | "alternate"
            | "alternate-reverse"
            | "forwards"
            | "backwards"
            | "both"
            | "running"
            | "paused"
            | "infinite"
            | "replace"
            | "add"
            | "accumulate"
    ) {
        format!("\"{}\"", serialize_css_string(name))
    } else {
        serialize_animation_identifier(name)
    }
}

fn serialize_animation_shorthand(s: &crate::types::ComputedStyle) -> String {
    if s.rare().animations.is_empty() {
        return "none 0s ease 0s 1 normal none running".to_string();
    }
    s.rare()
        .animations
        .iter()
        .map(|anim| {
            format!(
                "{} {} {} {} {} {} {} {}",
                serialize_animation_shorthand_identifier(&anim.name),
                serialize_animation_time(anim.duration_ms),
                serialize_easing(&anim.timing_fn),
                serialize_animation_time(anim.delay_ms),
                if anim.iteration_count.is_infinite() {
                    "infinite".to_string()
                } else {
                    trim_f32(anim.iteration_count)
                },
                match anim.direction {
                    crate::types::AnimDirection::Normal => "normal",
                    crate::types::AnimDirection::Reverse => "reverse",
                    crate::types::AnimDirection::Alternate => "alternate",
                    crate::types::AnimDirection::AlternateReverse => "alternate-reverse",
                },
                match anim.fill_mode {
                    crate::types::FillMode::None => "none",
                    crate::types::FillMode::Forwards => "forwards",
                    crate::types::FillMode::Backwards => "backwards",
                    crate::types::FillMode::Both => "both",
                },
                if anim.play_state_paused {
                    "paused"
                } else {
                    "running"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn serialize_animation_duration(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::Duration, |anim| serialize_animation_time(anim.duration_ms), "0s")
}

fn serialize_animation_timing_function(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::TimingFunction, |anim| serialize_easing(&anim.timing_fn), "ease")
}

fn serialize_animation_delay(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::Delay, |anim| serialize_animation_time(anim.delay_ms), "0s")
}

fn serialize_animation_iteration_count(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(
        s,
        crate::types::AnimationLonghand::IterationCount,
        |anim| {
            if anim.iteration_count.is_infinite() {
                "infinite".to_string()
            } else {
                trim_f32(anim.iteration_count)
            }
        },
        "1",
    )
}

fn serialize_animation_direction(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(
        s,
        crate::types::AnimationLonghand::Direction,
        |anim| {
            match anim.direction {
                crate::types::AnimDirection::Normal => "normal",
                crate::types::AnimDirection::Reverse => "reverse",
                crate::types::AnimDirection::Alternate => "alternate",
                crate::types::AnimDirection::AlternateReverse => "alternate-reverse",
            }
            .to_string()
        },
        "normal",
    )
}

fn serialize_animation_fill_mode(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(
        s,
        crate::types::AnimationLonghand::FillMode,
        |anim| {
            match anim.fill_mode {
                crate::types::FillMode::None => "none",
                crate::types::FillMode::Forwards => "forwards",
                crate::types::FillMode::Backwards => "backwards",
                crate::types::FillMode::Both => "both",
            }
            .to_string()
        },
        "none",
    )
}

fn serialize_animation_play_state(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(
        s,
        crate::types::AnimationLonghand::PlayState,
        |anim| {
            if anim.play_state_paused {
                "paused".to_string()
            } else {
                "running".to_string()
            }
        },
        "running",
    )
}

fn serialize_animation_composition(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(
        s,
        crate::types::AnimationLonghand::Composition,
        |anim| {
            match anim.composition {
                crate::types::AnimationComposition::Replace => "replace",
                crate::types::AnimationComposition::Add => "add",
                crate::types::AnimationComposition::Accumulate => "accumulate",
            }
            .to_string()
        },
        "replace",
    )
}

fn join_animation_values<F>(s: &crate::types::ComputedStyle, field: crate::types::AnimationLonghand, map: F, initial: &str) -> String
where
    F: Fn(&crate::types::ParsedAnimation) -> String,
{
    let source = s.rare().animation_longhands.as_ref()
        .map_or(s.rare().animations.as_slice(), |longhands| longhands.values(field));
    let values: Vec<_> = source.iter().map(map).collect();
    if values.is_empty() {
        initial.to_string()
    } else {
        values.join(", ")
    }
}

fn serialize_time_ms(ms: f32) -> String {
    if (ms / 1000.0).fract().abs() < f32::EPSILON {
        format!("{}s", trim_f32(ms / 1000.0))
    } else {
        format!("{}ms", trim_f32(ms))
    }
}

fn serialize_animation_time(ms: f32) -> String {
    // Computed animation times serialize in seconds (CSS Values 4 §7.2).
    let seconds = ms / 1000.0;
    format!("{}s", if seconds == 0.0 { 0.0 } else { seconds })
}

pub(crate) fn serialize_easing(easing: &crate::types::EasingFn) -> String {
    match easing {
        crate::types::EasingFn::Linear => "linear".to_string(),
        crate::types::EasingFn::Ease => "ease".to_string(),
        crate::types::EasingFn::EaseIn => "ease-in".to_string(),
        crate::types::EasingFn::EaseOut => "ease-out".to_string(),
        crate::types::EasingFn::EaseInOut => "ease-in-out".to_string(),
        crate::types::EasingFn::CubicBezier(a, b, c, d) => format!(
            "cubic-bezier({}, {}, {}, {})",
            trim_f32(*a),
            trim_f32(*b),
            trim_f32(*c),
            trim_f32(*d)
        ),
        crate::types::EasingFn::StepStart => "step-start".to_string(),
        crate::types::EasingFn::StepEnd => "step-end".to_string(),
        crate::types::EasingFn::Steps(count, position) => {
            format!("steps({}, {})", count, serialize_step_position(*position))
        }
        crate::types::EasingFn::LinearPoints(points) => {
            let points = points
                .iter()
                .map(|point| if point.input_specified {
                    format!("{} {}%", trim_f32(point.output), trim_f32(point.input * 100.0))
                } else { trim_f32(point.output) })
                .collect::<Vec<_>>()
                .join(", ");
            format!("linear({points})")
        }
    }
}

fn serialize_step_position(position: crate::types::StepPosition) -> &'static str {
    match position {
        crate::types::StepPosition::JumpStart => "jump-start",
        crate::types::StepPosition::JumpEnd => "jump-end",
        crate::types::StepPosition::JumpNone => "jump-none",
        crate::types::StepPosition::JumpBoth => "jump-both",
    }
}

fn is_css_family_identifier(name: &str) -> bool {
    const GENERICS: &[&str] = &[
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
        "ui-serif",
        "ui-sans-serif",
        "ui-monospace",
        "ui-rounded",
        "emoji",
        "math",
        "fangsong",
    ];
    if GENERICS.contains(&name) {
        return true;
    }
    name.split('-').all(|part| {
        let mut chars = part.chars();
        matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
            && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
    })
}

/// Keyword properties shared by CSSOM and discrete animation snapshots.
pub(crate) const DISCRETE_STYLE_PROPERTIES: &[&str] = &[
    "column-fill",
    "column-wrap",
    "align-content", "justify-content", "align-items", "justify-items", "align-self", "justify-self",
    "border-top-style",
    "border-right-style",
    "border-bottom-style",
    "border-left-style",
    "overflow-x",
    "overflow-y",
    "text-align",
    "text-align-last",
    "text-transform",
    "white-space",
    "white-space-collapse",
    "text-wrap-mode",
    "text-wrap-style",
    "text-wrap",
    "hyphens",
    "word-break",
    "overflow-wrap",
    "flex-direction",
    "grid-auto-flow",
    "object-fit",
    "image-rendering",
    "box-decoration-break",
    "mask-type",
];

pub(crate) fn discrete_style_value(
    style: &crate::types::ComputedStyle,
    property: &str,
) -> Option<String> {
    if crate::css::box_alignment::AlignmentProperty::from_id(crate::css::properties::resolve(property)).is_some() {
        return crate::css::box_alignment::computed_value(style, crate::css::properties::resolve(property));
    }
    Some(match property {
        "column-fill" => style.layout.column_fill.as_css_str().to_string(),
        "column-wrap" => style.layout.column_wrap.as_css_str().to_string(),
        "writing-mode" => {
            use crate::types::WritingMode;
            match crate::css::root_writing::own_writing(style).0 {
                WritingMode::HorizontalTB => "horizontal-tb",
                WritingMode::VerticalRL => "vertical-rl",
                WritingMode::VerticalLR => "vertical-lr",
                WritingMode::SidewaysRL => "sideways-rl",
                WritingMode::SidewaysLR => "sideways-lr",
            }
            .to_string()
        }
        "border-top-style" => serialize_border_style(style.border.border_top_style),
        "border-right-style" => serialize_border_style(style.border.border_right_style),
        "border-bottom-style" => serialize_border_style(style.border.border_bottom_style),
        "border-left-style" => serialize_border_style(style.border.border_left_style),
        "overflow-x" => serialize_overflow(style.box_.overflow_x),
        "overflow-y" => serialize_overflow(style.box_.overflow_y),
        // Chrome serializes the legacy keywords as written (`-webkit-center`).
        "text-align" if style.text.text_align_legacy => format!("-webkit-{}", serialize_text_align(style.text.text_align)),
        "text-align" => serialize_text_align(style.text.text_align),
        "text-align-last" => style.rare().text_align_last.map(serialize_text_align).unwrap_or_else(|| "auto".into()),
        "text-transform" => crate::css::case_mapping::serialize_text_transform(style.text.text_transform,
            style.text.text_transform_extra),
        "white-space" => serialize_white_space(style.text.white_space),
        "white-space-collapse" => serialize_white_space_collapse(style.text.white_space.collapse).into(),
        "text-wrap-mode" => serialize_text_wrap_mode(style.text.white_space.wrap_mode).into(),
        "text-wrap-style" => serialize_text_wrap_style(style.text.text_wrap_style).into(),
        "text-wrap" => serialize_text_wrap(style),
        "hyphens" => serialize_hyphens(style.text.hyphens),
        "word-break" => serialize_word_break(style.text.word_break),
        "overflow-wrap" | "word-wrap" => serialize_overflow_wrap(style.text.overflow_wrap),
        "flex-direction" => serialize_flex_direction(style.layout.flex_direction),
        "grid-auto-flow" => {
            use crate::types::GridAutoFlow;
            match style.layout.grid_auto_flow {
                GridAutoFlow::Row => "row",
                GridAutoFlow::Column => "column",
                GridAutoFlow::RowDense => "dense",
                GridAutoFlow::ColumnDense => "column dense",
            }.into()
        }
        "object-fit" => {
            use crate::types::ObjectFit;
            match style.box_.object_fit {
                ObjectFit::Fill => "fill",
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            }
            .to_string()
        }
        "image-rendering" => style.rare().image_rendering.as_css_str().to_owned(),
        "link-parameters" => style.rare().link_parameters.as_ref().map_or_else(|| "none".to_owned(),
            |params| params.serialize()),
        "object-view-box" => style.rare().object_view_box.as_ref().map_or_else(|| "none".to_owned(),
            |view_box| view_box.text.to_string()),
        "box-decoration-break" => style.rare().box_decoration_break.as_css_str().to_owned(),
        "mask-type" => style.rare().svg_mask_type.as_css_str().to_owned(),
        _ => return None,
    })
}

fn serialize_text_align(v: crate::types::TextAlign) -> String {
    use crate::types::TextAlign as T;
    match v {
        T::Left => "left",
        T::Right => "right",
        T::Center => "center",
        T::Justify => "justify",
        T::Start => "start",
        T::End => "end",
    }
    .to_string()
}

pub(crate) fn serialize_white_space(v: crate::types::WhiteSpace) -> String {
    use crate::types::{TextWrapMode as M, WhiteSpaceCollapse as C};
    match (v.collapse, v.wrap_mode) {
        (C::Collapse, M::Wrap) => "normal",
        (C::Collapse, M::Nowrap) => "nowrap",
        (C::Preserve, M::Nowrap) => "pre",
        (C::Preserve, M::Wrap) => "pre-wrap",
        (C::BreakSpaces, M::Wrap) => "break-spaces",
        (C::PreserveBreaks, M::Wrap) => "pre-line",
        (C::PreserveBreaks, M::Nowrap) => "preserve-breaks nowrap",
        (C::PreserveSpaces, M::Wrap) => "preserve-spaces",
        (C::PreserveSpaces, M::Nowrap) => "preserve-spaces nowrap",
        (C::BreakSpaces, M::Nowrap) => "break-spaces nowrap",
    }
    .to_string()
}

pub(crate) fn serialize_white_space_collapse(v: crate::types::WhiteSpaceCollapse) -> &'static str {
    use crate::types::WhiteSpaceCollapse as C;
    match v {
        C::Collapse => "collapse",
        C::Preserve => "preserve",
        C::PreserveBreaks => "preserve-breaks",
        C::PreserveSpaces => "preserve-spaces",
        C::BreakSpaces => "break-spaces",
    }
}

pub(crate) fn serialize_text_wrap_mode(v: crate::types::TextWrapMode) -> &'static str {
    match v {
        crate::types::TextWrapMode::Wrap => "wrap",
        crate::types::TextWrapMode::Nowrap => "nowrap",
    }
}

pub(crate) fn serialize_text_wrap_style(v: crate::types::TextWrapStyle) -> &'static str {
    use crate::types::TextWrapStyle as S;
    match v {
        S::Auto => "auto",
        S::Balance => "balance",
        S::Stable => "stable",
        S::Pretty => "pretty",
    }
}

pub(crate) fn serialize_text_wrap(style: &crate::types::ComputedStyle) -> String {
    use crate::types::{TextWrapMode, TextWrapStyle};
    let mode = serialize_text_wrap_mode(style.text.white_space.wrap_mode);
    let strategy = serialize_text_wrap_style(style.text.text_wrap_style);
    if style.text.text_wrap_style == TextWrapStyle::Auto {
        mode.into()
    } else if style.text.white_space.wrap_mode == TextWrapMode::Wrap {
        strategy.into()
    } else {
        format!("{mode} {strategy}")
    }
}

pub(crate) fn serialize_vertical_align(
    v: &crate::types::VerticalAlign,
    len: &impl Fn(&crate::types::CssLength) -> String,
) -> String {
    use crate::types::VerticalAlign as V;
    match v {
        V::Baseline => "baseline".to_string(),
        V::Top => "top".to_string(),
        V::Middle => "middle".to_string(),
        V::Bottom => "bottom".to_string(),
        V::TextTop => "text-top".to_string(),
        V::TextBottom => "text-bottom".to_string(),
        V::Sub => "sub".to_string(),
        V::Super => "super".to_string(),
        V::Length(l) => len(l),
    }
}

fn serialize_float(v: crate::types::Float) -> String {
    use crate::types::Float as F;
    match v {
        F::None => "none",
        F::Left => "left",
        F::Right => "right",
        F::InlineStart => "inline-start",
        F::InlineEnd => "inline-end",
    }
    .to_string()
}

pub(crate) fn serialize_list_style_type(style: &crate::types::ComputedStyle) -> String {
    use crate::types::ListStyleType as L;
    if style.text.list_style_type != L::String && !style.text.custom_list_style_type.is_empty() {
        return style.text.custom_list_style_type.clone();
    }
    style.text.list_style_type.css_keyword().map(str::to_string)
        .unwrap_or_else(|| format!("\"{}\"", serialize_css_string(&style.text.custom_list_style_type)))
}

fn serialize_list_style_position(v: crate::types::ListStylePosition) -> String {
    match v {
        crate::types::ListStylePosition::Outside => "outside",
        crate::types::ListStylePosition::Inside => "inside",
    }
    .to_string()
}

fn serialize_list_style_image(url: &str) -> String {
    if crate::css::value_parse::is_gradient_image_source(url)
        || crate::css::value_parse::is_image_set_source(url) {
        url.to_string()
    } else if url.is_empty() {
        "none".to_string()
    } else {
        format!(
            "url(\"{}\")",
            url.replace('\\', "\\\\").replace('"', "\\\"")
        )
    }
}

fn serialize_flex_direction(v: crate::types::FlexDirection) -> String {
    use crate::types::FlexDirection as F;
    match v {
        F::Row => "row",
        F::RowReverse => "row-reverse",
        F::Column => "column",
        F::ColumnReverse => "column-reverse",
    }
    .to_string()
}

fn serialize_justify_content(v: crate::types::JustifyContent) -> String {
    use crate::types::JustifyContent as J;
    match v {
        J::Normal => "normal",
        J::FlexStart => "flex-start",
        J::FlexEnd => "flex-end",
        J::Center => "center",
        J::SpaceBetween => "space-between",
        J::SpaceAround => "space-around",
        J::SpaceEvenly => "space-evenly",
        J::Left => "left",
        J::Right => "right",
    }
    .to_string()
}

fn serialize_align_items(v: crate::types::AlignItems) -> String {
    use crate::types::AlignItems as A;
    match v {
        A::Stretch => "stretch",
        A::FlexStart => "flex-start",
        A::FlexEnd => "flex-end",
        A::Center => "center",
        A::Baseline => "baseline",
        A::LastBaseline => "last baseline",
    }
    .to_string()
}

fn serialize_align_self(v: crate::types::AlignSelf) -> String {
    use crate::types::AlignSelf as A;
    match v {
        A::Auto => "auto",
        A::Stretch => "stretch",
        A::FlexStart => "flex-start",
        A::FlexEnd => "flex-end",
        A::Center => "center",
        A::Baseline => "baseline",
        A::LastBaseline => "last baseline",
    }
    .to_string()
}

fn serialize_align_content(v: crate::types::AlignContent) -> String {
    use crate::types::AlignContent as A;
    match v {
        A::Stretch => "stretch",
        A::FlexStart => "flex-start",
        A::FlexEnd => "flex-end",
        A::Center => "center",
        A::SpaceBetween => "space-between",
        A::SpaceAround => "space-around",
        A::SpaceEvenly => "space-evenly",
    }
    .to_string()
}

fn serialize_pointer_events(v: crate::types::PointerEvents) -> String {
    v.css_keyword().to_owned()
}

fn serialize_user_select(v: crate::types::UserSelect) -> String {
    use crate::types::UserSelect as U;
    match v {
        U::Auto => "auto",
        U::None => "none",
        U::Text => "text",
        U::All => "all",
        U::Contain => "contain",
    }
    .to_string()
}

fn serialize_resize(v: crate::types::Resize) -> String {
    use crate::types::Resize as R;
    match v {
        R::None => "none",
        R::Both => "both",
        R::Horizontal => "horizontal",
        R::Vertical => "vertical",
        R::Block => "block",
        R::Inline => "inline",
    }
    .to_string()
}

fn serialize_hyphens(v: crate::types::Hyphens) -> String {
    use crate::types::Hyphens as H;
    match v {
        H::None => "none",
        H::Manual => "manual",
        H::Auto => "auto",
    }
    .to_string()
}

fn serialize_word_break(value: crate::types::WordBreak) -> String {
    use crate::types::WordBreak;
    match value {
        WordBreak::Normal => "normal",
        WordBreak::BreakAll => "break-all",
        WordBreak::KeepAll => "keep-all",
        WordBreak::BreakWord => "break-word",
        WordBreak::Manual => "manual",
        WordBreak::AutoPhrase => "auto-phrase",
    }.to_owned()
}

fn serialize_overflow_wrap(value: crate::types::OverflowWrap) -> String {
    use crate::types::OverflowWrap;
    match value {
        OverflowWrap::Normal => "normal",
        OverflowWrap::BreakWord => "break-word",
        OverflowWrap::Anywhere => "anywhere",
    }.to_owned()
}

fn serialize_cursor(v: crate::types::CSSCursor) -> String {
    use crate::types::CSSCursor as C;
    match v {
        C::Auto => "auto",
        C::Default => "default",
        C::Pointer => "pointer",
        C::Text => "text",
        C::Move => "move",
        C::Crosshair => "crosshair",
        C::Wait => "wait",
        C::Help => "help",
        C::NotAllowed => "not-allowed",
        C::Grab => "grab",
        C::Grabbing => "grabbing",
        C::Copy => "copy",
        C::Cell => "cell",
        C::ContextMenu => "context-menu",
        C::AllScroll => "all-scroll",
        C::ZoomIn => "zoom-in",
        C::ZoomOut => "zoom-out",
        C::ColResize => "col-resize",
        C::RowResize => "row-resize",
        C::NResize => "n-resize",
        C::EResize => "e-resize",
        C::SResize => "s-resize",
        C::WResize => "w-resize",
        C::NEResize => "ne-resize",
        C::NWResize => "nw-resize",
        C::SEResize => "se-resize",
        C::SWResize => "sw-resize",
        C::None => "none",
    }
    .to_string()
}

/// `min-width` / `min-height`: `auto` is zero outside a flex item.
fn serialize_min(
    l: &crate::types::CssLength,
    is_flex_item: bool,
    len: &dyn Fn(&crate::types::CssLength) -> String,
) -> String {
    match l {
        crate::types::CssLength::Auto | crate::types::CssLength::None if is_flex_item => {
            "auto".to_string()
        }
        crate::types::CssLength::Auto | crate::types::CssLength::None => "0px".to_string(),
        other => len(other),
    }
}

fn serialize_overflow(v: crate::types::Overflow) -> String {
    use crate::types::Overflow as O;
    match v {
        O::Visible => "visible",
        O::Hidden => "hidden",
        O::Clip => "clip",
        O::Scroll => "scroll",
        O::Auto => "auto",
    }
    .to_string()
}

impl Document {
    /// Does this element generate a box with a USED width and height?
    ///
    /// A non-replaced `display: inline` box does not — its width is whatever
    /// its content happens to occupy, and CSSOM resolves `width` to the
    /// computed value (`auto`) rather than to a measurement. A `display: none`
    /// box has no measurement at all. Replaced inlines DO have one, which is
    /// why `<img width=30>` answers `"30px"` while a `<span>` answers `"auto"`
    /// (both measured).
    fn has_a_used_size(&self, id: u32, style: &crate::types::ComputedStyle) -> bool {
        const REPLACED: &[&str] = &[
            "img", "video", "canvas", "iframe", "embed", "object", "input", "select", "textarea",
            "button", "svg",
        ];
        match style.box_.display {
            crate::types::Display::None => false,
            crate::types::Display::Inline => {
                self.tag_name(id).is_some_and(|t| REPLACED.contains(&t))
            }
            _ => true,
        }
    }

    fn resolved_shorthand(
        &self,
        id: u32,
        property: &str,
        sampled_style: &crate::types::ComputedStyle,
    ) -> String {
        let read =
            |property: &str| self.computed_style_property_with_style(id, property, sampled_style);
        let property_id = crate::css::properties::resolve(property);
        if let Some(kind) = logical_shorthand_kind(property_id) {
            let longhands = crate::css::property_defs::get(property_id).longhands;
            let read_id = |id| read(crate::css::property_defs::get(id).name);
            return match kind {
                LogicalShorthandKind::Pair => {
                    shorthand_pair_values(read_id(longhands[0]), read_id(longhands[1]))
                }
                LogicalShorthandKind::BorderSide => format!(
                    "{} {} {}",
                    read_id(longhands[0]),
                    read_id(longhands[1]),
                    read_id(longhands[2])
                ),
                LogicalShorthandKind::BorderAxis => {
                    let values = [
                        read_id(longhands[0]),
                        read_id(longhands[2]),
                        read_id(longhands[4]),
                    ];
                    if values[0] == read_id(longhands[1])
                        && values[1] == read_id(longhands[3])
                        && values[2] == read_id(longhands[5])
                    {
                        format!("{} {} {}", values[0], values[1], values[2])
                    } else {
                        String::new()
                    }
                }
            };
        }
        match property {
            "margin" => shorthand_box_values([
                read("margin-top"),
                read("margin-right"),
                read("margin-bottom"),
                read("margin-left"),
            ]),
            "padding" => shorthand_box_values([
                read("padding-top"),
                read("padding-right"),
                read("padding-bottom"),
                read("padding-left"),
            ]),
            "overflow" => shorthand_pair_values(read("overflow-x"), read("overflow-y")),
            "gap" => shorthand_pair_values(read("row-gap"), read("column-gap")),
            "rule-color" => {
                let column = read("column-rule-color");
                if column == read("row-rule-color") { column } else { String::new() }
            }
            "inset" => {
                shorthand_box_values([read("top"), read("right"), read("bottom"), read("left")])
            }
            "flex" => format!(
                "{} {} {}",
                read("flex-grow"),
                read("flex-shrink"),
                read("flex-basis")
            ),
            "border" => {
                let width = read("border-top-width");
                let style = read("border-top-style");
                let color = read("border-top-color");
                let same_width = ["right", "bottom", "left"]
                    .iter()
                    .all(|side| read(&format!("border-{side}-width")) == width);
                let same_style = ["right", "bottom", "left"]
                    .iter()
                    .all(|side| read(&format!("border-{side}-style")) == style);
                let same_color = ["right", "bottom", "left"]
                    .iter()
                    .all(|side| read(&format!("border-{side}-color")) == color);
                if same_width && same_style && same_color {
                    format!("{width} {style} {color}")
                } else {
                    String::new()
                }
            }
            "outline" => format!(
                "{} {} {}",
                read("outline-width"),
                read("outline-style"),
                read("outline-color")
            ),
            "columns" => {
                let head = shorthand_pair_values(read("column-width"), read("column-count"));
                match read("column-height") {
                    height if height == "auto" || height.is_empty() => head,
                    height => format!("{head} / {height}"),
                }
            }
            "caret" => crate::css::caret::shorthand_css(
                &[read("caret-color"), read("caret-animation"), read("caret-shape")]),
            "column-rule" => format!(
                "{} {} {}",
                read("column-rule-width"),
                read("column-rule-style"),
                read("column-rule-color")
            ),
            _ => String::new(),
        }
    }
}

enum LogicalShorthandKind {
    Pair,
    BorderSide,
    BorderAxis,
}

fn logical_shorthand_kind(id: crate::css::properties::PropertyId) -> Option<LogicalShorthandKind> {
    use crate::css::properties::PropertyId::*;
    Some(match id {
        MarginInline | MarginBlock | PaddingInline | PaddingBlock | InsetInline | InsetBlock
        | ScrollPaddingBlock | ScrollPaddingInline | ScrollMarginBlock | ScrollMarginInline
        | BorderBlockWidth | BorderInlineWidth | BorderBlockStyle | BorderInlineStyle
        | BorderBlockColor | BorderInlineColor => LogicalShorthandKind::Pair,
        BorderInlineStart | BorderInlineEnd | BorderBlockStart | BorderBlockEnd => {
            LogicalShorthandKind::BorderSide
        }
        BorderInline | BorderBlock => LogicalShorthandKind::BorderAxis,
        _ => return None,
    })
}

fn shorthand_box_values(values: [String; 4]) -> String {
    let [top, right, bottom, left] = values;
    if top == right && top == bottom && top == left {
        top
    } else if top == bottom && right == left {
        format!("{top} {right}")
    } else if right == left {
        format!("{top} {right} {bottom}")
    } else {
        format!("{top} {right} {bottom} {left}")
    }
}

fn shorthand_pair_values(first: String, second: String) -> String {
    if first == second {
        first
    } else {
        format!("{first} {second}")
    }
}

/// The used value of a border width: zero when the side draws nothing.
///
/// CSS Backgrounds 3 §4.3 — a border whose style is `none` or `hidden` has a
/// used width of zero however wide it computes.
fn used_border(
    w: &crate::types::CssLength,
    style: crate::types::BorderStyle,
) -> crate::types::CssLength {
    use crate::types::BorderStyle;
    match style {
        BorderStyle::None | BorderStyle::Hidden => crate::types::CssLength::Px(0.0),
        _ => w.clone(),
    }
}

/// A float as CSS serializes it — no trailing `.0`.
fn trim_f32(v: f32) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod computed_property_context_tests {
    use super::*;

    #[test]
    fn computed_cssom_serializes_time_and_mix_blend_mode() {
        let mut doc = crate::html::parse_html(
            "<div id=target style='animation-duration:200ms, 1.5s; animation-delay:-125ms, 0s;
                transition:opacity 250ms; mix-blend-mode:color-dodge; isolation:isolate'></div><div id=control></div>");
        let target = doc.get_element_by_id("target").unwrap();
        let control = doc.get_element_by_id("control").unwrap();
        assert_eq!(doc.computed_style_property(target, "animation-duration"), "0.2s, 1.5s");
        assert_eq!(doc.computed_style_property(target, "animation-delay"), "-0.125s, 0s");
        assert_eq!(doc.computed_style_property(target, "transition-duration"), "250ms");
        assert_eq!(doc.computed_style_property(target, "mix-blend-mode"), "color-dodge");
        assert_eq!(doc.computed_style_property(control, "mix-blend-mode"), "normal");
        assert_eq!(doc.computed_style_property(target, "isolation"), "isolate");
        assert_eq!(doc.computed_style_property(control, "isolation"), "auto");
    }

    #[test]
    fn logical_borders_use_upright_direction_for_cascade_and_cssom() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
            #upright, #sideways, #track {
                direction: rtl;
                text-orientation: upright;
                border: 2px solid;
                border-inline-start-color: red;
                border-inline-end-color: blue;
            }
            #upright, #track { writing-mode: vertical-rl; }
            #sideways { writing-mode: sideways-rl; }
            #child {
                writing-mode: horizontal-tb;
                border: 2px solid;
                border-inline-start-color: inherit;
            }
            </style><div id=upright><span id=child>Child</span></div>
            <div id=sideways>Sideways</div><table><tr id=track><td>Track</td></tr></table>
            "#, 400.0, 300.0);
        let red = "rgb(255, 0, 0)";
        let blue = "rgb(0, 0, 255)";
        for (id, top, bottom) in [("upright", red, blue), ("sideways", blue, red), ("track", blue, red)] {
            let node = doc.get_element_by_id(id).unwrap();
            for (property, expected) in [
                ("direction", "rtl"),
                ("border-top-color", top),
                ("border-bottom-color", bottom),
                ("border-inline-start-color", red),
                ("border-inline-end-color", blue),
            ] {
                assert_eq!(doc.computed_style_property(node, property), expected, "{id}/{property}");
            }
        }
        let child = doc.get_element_by_id("child").unwrap();
        assert_eq!(doc.computed_style_property(child, "border-right-color"), red);
    }

    #[test]
    fn computed_color_keywords_do_not_replace_resolved_cssom_colors() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
            #parent{color:red;border:3px solid;column-rule:3px solid currentcolor}
            #child{color:blue;border:3px solid;border-color:inherit;column-rule-color:inherit}
            </style><div id=parent><div id=child>Child</div></div>"#, 400.0, 300.0);
        let context = ComputedPropertyContext { font_px:16.0, root_font_px:16.0,
            viewport_w:400.0, viewport_h:300.0, base_url:None };
        for (id, rgb) in [("parent", "rgb(255, 0, 0)"), ("child", "rgb(0, 0, 255)")] {
            let node = doc.get_element_by_id(id).unwrap();
            for property in ["border-top-color", "column-rule-color"] {
                assert_eq!(computed_property_value(doc.get_computed_style(node).unwrap(), property, context).as_deref(),
                    Some("currentcolor"), "{id}/{property}");
                assert_eq!(doc.computed_style_property(node, property), rgb, "resolved {id}/{property}");
            }
        }
    }

    #[test]
    fn computed_only_reader_does_not_guess_measured_font_units() {
        let context = ComputedPropertyContext { font_px:24.0, root_font_px:20.0,
            viewport_w:800.0, viewport_h:400.0, base_url:None };
        for property in ["width", "padding-left", "border-top-left-radius",
            "outline-offset", "border-image-width", "grid-template-columns", "column-width"]
        {
            for unit in ["ch", "ex", "ic", "cap", "rch", "rex", "ric", "rcap"] {
                let mut style = crate::types::ComputedStyle::default();
                let source = format!("calc(2px + 1{unit})");
                crate::css::apply_property(&mut style, property, &source);
                assert_eq!(computed_property_value(&style, property, context), None,
                    "{property}:{source}");
            }
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, property, "calc(1em + 1rem)");
            assert!(computed_property_value(&style, property, context).is_some(),
                "known font-size bases still resolve {property}");
        }
    }

    #[test]
    fn computed_logical_percentage_math_uses_canonical_linear_serialization() {
        for mode in [crate::types::WritingMode::HorizontalTB, crate::types::WritingMode::VerticalRL] {
            for property in ["margin-left", "border-top-left-radius"] {
                let mut style = crate::types::ComputedStyle::default();
                style.text.writing_mode = mode;
                let mut length = crate::css::parse_length_checked("calc(5% + 2vi)").unwrap();
                length.bind_viewport_axes(mode.into());
                crate::css::apply_css_value(&mut style, crate::css::properties::resolve(property),
                    &crate::types::CssValue::Length(length));
                let context = ComputedPropertyContext { font_px:16.0, root_font_px:16.0,
                    viewport_w:1000.0, viewport_h:800.0, base_url:None };
                let absolute = if mode == crate::types::WritingMode::HorizontalTB { 20 } else { 16 };
                assert_eq!(computed_property_value(&style, property, context),
                    Some(format!("calc(5% + {absolute}px)")), "{mode:?}/{property}");
                let resized = ComputedPropertyContext { viewport_w:500.0, viewport_h:400.0, ..context };
                assert_eq!(computed_property_value(&style, property, resized),
                    Some(format!("calc(5% + {}px)", absolute / 2)), "resize {mode:?}/{property}");
            }
        }
    }

    #[test]
    fn aspect_ratio_cssom_preserves_computed_components_and_auto() {
        let context = ComputedPropertyContext {
            font_px: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX,
            root_font_px: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX,
            viewport_w: 800.0,
            viewport_h: 400.0,
            base_url: None,
        };
        let mut style = crate::types::ComputedStyle::default();
        assert_eq!(computed_property_value(&style, "aspect-ratio", context).as_deref(), Some("auto"));
        for (source, expected) in [
            ("auto 80 / 80", "auto 80 / 80"),
            ("16 / 9 auto", "auto 16 / 9"),
            ("2", "2 / 1"),
            ("0 / 2", "0 / 2"),
            ("2 / 0", "2 / 0"),
            ("-0 / 2", "0 / 2"),
            ("2 / -0", "2 / 0"),
            ("calc(8 / 2) / sqrt(4)", "4 / 2"),
            ("auto", "auto"),
        ] {
            crate::css::apply_property(&mut style, "aspect-ratio", source);
            assert_eq!(computed_property_value(&style, "aspect-ratio", context).as_deref(),
                Some(expected), "{source}");
            for invalid in ["auto auto", "-2 / 1", "2 / 3 / 4", "calc(2px) / 1"] {
                crate::css::apply_property(&mut style, "aspect-ratio", invalid);
                assert_eq!(computed_property_value(&style, "aspect-ratio", context).as_deref(),
                    Some(expected), "invalid {invalid} after {source}");
            }
        }
    }

    #[test]
    fn aspect_ratio_cssom_survives_compiled_inline_variable_and_inherit_paths() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(r#"<style>
            #parent { aspect-ratio:auto 80 / 80; }
            #inherited { aspect-ratio:3 / 4; aspect-ratio:inherit; }
            #initial { aspect-ratio:3 / 4; aspect-ratio:initial; }
            #variable { --ratio:calc(8 / 2) / sqrt(4); aspect-ratio:var(--ratio); }
            #degenerate { aspect-ratio:0 / 2; }
            </style><div id=parent><div id=inherited></div><div id=initial></div>
            <div id=ordinary></div></div><div id=variable></div><div id=degenerate></div>
            <div id=inline style='aspect-ratio:16 / 9 auto'></div>"#, 800.0);
        for (id, expected) in [
            ("parent", "auto 80 / 80"), ("inherited", "auto 80 / 80"),
            ("initial", "auto"), ("ordinary", "auto"),
            ("variable", "4 / 2"), ("degenerate", "0 / 2"),
            ("inline", "auto 16 / 9"),
        ] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property_current(node, "aspect-ratio"), expected, "{id}");
        }
    }

    #[test]
    fn sizing_computed_ranges_clamp_final_results_without_changing_offsets() {
        let context = ComputedPropertyContext {
            font_px:24.0, root_font_px:20.0, viewport_w:800.0,
            viewport_h:400.0, base_url:None,
        };
        for property in ["width", "height", "min-width", "min-height", "max-width", "max-height"] {
            for (value, expected) in [
                ("calc(-10px)", "0px"), ("calc(-1em + 1px)", "0px"),
                ("calc(-10%)", "0%"), ("min(-10px, 20px)", "0px"),
                ("calc(min(-20px, 2px) + 30px)", "10px"),
                ("calc(1em + 1rem + 1vw + 1vh)", "56px"),
                ("calc(50% - 10px)", "calc(50% - 10px)"),
                ("min(10%, -5px)", "min(10%, -5px)"),
                ("fit-content(calc(-10px))", "fit-content(0px)"),
            ] {
                let mut style = crate::types::ComputedStyle::default();
                crate::css::apply_property(&mut style, property, value);
                assert_eq!(computed_property_value(&style, property, context).as_deref(),
                    Some(expected), "{property}: {value}");
            }
        }
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "margin-left", "calc(-10px)");
        crate::css::apply_property(&mut style, "left", "calc(-10px)");
        for property in ["margin-left", "left"] {
            assert_eq!(computed_property_value(&style, property, context).as_deref(), Some("-10px"));
        }
    }

    #[test]
    fn border_image_source_retains_gradient_and_resolves_computed_readback() {
        use crate::types::{ComputedStyle, Color};
        let mut style = ComputedStyle::default();
        let context = ComputedPropertyContext {
            font_px: 24.0, root_font_px: 20.0, viewport_w: 800.0,
            viewport_h: 400.0, base_url: Some("https://example.org/page/"),
        };
        crate::css::apply_property(&mut style, "border-image-source", "none");
        assert!(style.rare.is_none(), "default source must not allocate rare style");
        style.text.color = Color::rgb(0, 128, 0);
        crate::css::apply_property(&mut style, "border-image",
            "linear-gradient(currentColor 1em, red 80%) 20 / 2");
        let retained = style.rare().border_image_gradient.clone().unwrap();
        assert!(matches!(crate::css::property_defs::border_image_gradient(&style),
            Some(std::borrow::Cow::Borrowed(_))));
        let cloned = style.clone();
        assert!(std::sync::Arc::ptr_eq(&retained,
            cloned.rare().border_image_gradient.as_ref().unwrap()));
        let expected = "linear-gradient(rgb(0, 128, 0) 24px, rgb(255, 0, 0) 80%)";
        assert_eq!(computed_property_value(&style, "border-image-source", context).as_deref(), Some(expected));
        assert!(computed_property_value(&style, "border-image", context).unwrap().starts_with(expected));
        crate::css::apply_property(&mut style, "border-image-source", "linear-gradient()");
        assert!(std::sync::Arc::ptr_eq(&retained,
            style.rare().border_image_gradient.as_ref().unwrap()));
        // Direct field mutation must not reuse stale parsed geometry.
        style.border.border_image_source = "linear-gradient(blue)".into();
        assert_eq!(computed_property_value(&style, "border-image-source", context).as_deref(),
            Some("linear-gradient(rgb(0, 0, 255))"));
        crate::css::apply_property(&mut style, "border-image-source", "url(../frame.png)");
        assert!(style.rare().border_image_gradient.is_none());
        assert_eq!(computed_property_value(&style, "border-image-source", context).as_deref(),
            Some("url(\"https://example.org/frame.png\")"));
    }

    #[test]
    fn flex_basis_checked_literals_cannot_match_computed_zero_or_mutate_style() {
        use crate::css::properties::PropertyId;
        use crate::types::{ComputedStyle, ContainerType, CssLength, CssValue};
        let mut style = ComputedStyle::default();
        style.font.font_size = CssLength::Px(24.0);
        style.layout.flex_basis = CssLength::Px(40.0);
        for invalid in ["-1px", "-1%", "-1", "none", "banana", "fit-content(-1px)", "auto auto"] {
            let parsed = crate::css::pre_parse_value(PropertyId::FlexBasis, invalid);
            assert!(matches!(parsed, CssValue::Raw(_)), "{invalid} must not compile as a length");
            crate::css::apply_css_value(&mut style, PropertyId::FlexBasis, &parsed);
            assert_eq!(style.layout.flex_basis, CssLength::Px(40.0), "{invalid}");
            crate::css::apply_property(&mut style, "flex-basis", invalid);
            assert_eq!(style.layout.flex_basis, CssLength::Px(40.0), "{invalid}");
        }
        style.layout.flex_basis = CssLength::Zero;
        let matches = |condition| crate::css::evaluate_container_with_context(
            condition, 100.0, 80.0, ContainerType::Normal, Some(&style), 800.0, 400.0, Some(20.0));
        assert!(!matches("style(flex-basis: -1px)"));
        assert!(!matches("style(flex-basis: -1%)"));
        assert!(matches("style(flex-basis: calc(-1px))"));
        assert!(matches("style(flex-basis: min(-1em, 2px))"));
    }

    #[test]
    fn flex_basis_checked_longhand_keeps_cascade_winners_and_valid_math() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            #positive { font-size: 24px; flex-basis: 40px; }
            #positive { flex-basis: -1px !important; }
            #zero { font-size: 24px; flex-basis: calc(-1em); }
            #percent { flex-basis: calc(-10%); }
            #zero-target, #positive-target { color: red; }
            @container style(flex-basis: 40px) { #positive-target { color: green; } }
            @container style(flex-basis: calc(-1px)) { #zero-target { color: green; } }
            @container style(flex-basis: -1px) { #zero-target { color: blue; } }
            @container style(flex-basis: -1%) { #zero-target { color: blue; } }
            </style><div id=positive><div id=positive-target>x</div></div>
            <div id=zero><div id=zero-target>x</div></div><div id=percent>x</div>"#, 800.0);
        for (id, expected) in [("positive", "40px"), ("zero", "0px"), ("percent", "0%")] {
            assert_eq!(doc.computed_style_property_current(doc.get_element_by_id(id).unwrap(), "flex-basis"), expected);
        }
        for id in ["#positive-target", "#zero-target"] {
            assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.text.color,
                crate::Color::rgb(0, 128, 0), "{id}");
        }
    }

    #[test]
    fn flex_basis_computed_range_does_not_resolve_percentage_or_clamp_nested_terms() {
        let mut style = crate::types::ComputedStyle::default();
        let context = ComputedPropertyContext {
            font_px: 24.0, root_font_px: 20.0, viewport_w: 800.0,
            viewport_h: 400.0, base_url: None,
        };
        for (value, expected) in [
            ("calc(-10px)", "0px"), ("calc(-1em + 1px)", "0px"),
            ("min(-10px, 20px)", "0px"), ("max(-10px, -5px)", "0px"),
            ("clamp(-20px, -10px, -5px)", "0px"),
            ("calc(min(-20px, 2px) + 30px)", "10px"),
            ("calc(1em + 1rem + 1vw + 1vh)", "56px"),
            ("calc(-10%)", "0%"), ("25%", "25%"),
            ("calc(50% - 10px)", "calc(50% - 10px)"),
            ("min(10%, -5px)", "min(10%, -5px)"),
            ("auto", "auto"), ("content", "content"),
            ("min-content", "min-content"), ("max-content", "max-content"),
            ("fit-content", "fit-content"), ("stretch", "stretch"),
            ("fit-content(calc(-10px))", "fit-content(0px)"),
        ] {
            crate::css::apply_property(&mut style, "flex", &format!("1 1 {value}"));
            assert_eq!(computed_property_value(&style, "flex-basis", context).as_deref(),
                Some(expected), "{value}");
        }
    }

    #[test]
    fn flex_basis_computed_clamp_is_shared_by_cssom_and_container_cascade() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            html { font-size: 20px; }
            #panel { font-size: 24px; flex: 1 1 calc(-1em - 1rem); }
            #percent { flex: 1 1 calc(50% - 10px); }
            #target { color: red; }
            @container style(flex: 1 1 0px) { #target { color: green; } }
            </style><div id=panel><div id=target>x</div></div><div id=percent>x</div>"#, 800.0);
        let panel = doc.get_element_by_id("panel").unwrap();
        let percent = doc.get_element_by_id("percent").unwrap();
        assert_eq!(doc.computed_style_property_current(panel, "flex-basis"), "0px");
        assert_eq!(doc.computed_style_property_current(percent, "flex-basis"), "calc(50% - 10px)");
        assert_eq!(crate::dom::query_selector(&doc.root, "#target").unwrap().style.text.color,
            crate::Color::rgb(0, 128, 0));
    }

    #[test]
    fn container_computed_reader_does_not_substitute_dom_used_values() {
        let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
            html { font-size: 20px; }
            #parent { width: 200px; }
            #target { font-size: 24px; margin-left: 50%; border-width: 3px; }
            </style><div id=parent><div id=target>x</div></div>"#, 800.0);
        let id = doc.get_element_by_id("target").unwrap();
        let style = doc.get_computed_style(id).unwrap();
        let context = ComputedPropertyContext {
            font_px: 24.0, root_font_px: 20.0,
            viewport_w: doc.viewport_w, viewport_h: doc.viewport_h, base_url: None,
        };
        assert_eq!(computed_property_value(style, "margin-left", context).as_deref(), Some("50%"));
        assert_eq!(doc.computed_style_property_current(id, "margin-left"), "100px");
        assert_eq!(computed_property_value(style, "border-top-width", context).as_deref(), Some("3px"));
        assert_eq!(doc.computed_style_property_current(id, "border-top-width"), "0px");
        assert_eq!(computed_property_value(style, "min-width", context).as_deref(), Some("auto"));
        assert_eq!(doc.computed_style_property_current(id, "min-width"), "0px");
        let mut unresolved = style.clone();
        unresolved.spacing.margin_left = crate::types::CssLength::Cqw(1.0);
        assert!(computed_property_value(&unresolved, "margin-left", context).is_none());
    }
}
