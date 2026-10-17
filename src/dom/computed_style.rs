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

/// Computed values only: percentages stay unresolved and no DOM/layout is read.
pub(crate) fn computed_property_value(
    style: &crate::types::ComputedStyle,
    property: &str,
    context: ComputedPropertyContext<'_>,
) -> Option<String> {
    Document::property_value_from_cascade(style, property, context, None)
}

impl Document {
    fn sampled_computed_style(
        &self,
        id: u32,
    ) -> Option<std::borrow::Cow<'_, crate::types::ComputedStyle>> {
        let base = self.get_computed_style(id)?;
        if self.animation_overrides.is_empty() {
            return Some(std::borrow::Cow::Borrowed(base));
        }
        let mut inherited = Vec::new();
        let mut blocked = base.local_inherited_properties;
        let mut parent = self.parent_element(id);
        while let Some(parent_id) = parent {
            if let Some(samples) = self.animation_overrides.get(&parent_id) {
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
        let samples = self.animation_overrides.get(&id);
        if inherited.is_empty() && samples.is_none_or(Vec::is_empty) {
            return Some(std::borrow::Cow::Borrowed(base));
        }
        let mut style = base.clone();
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
                    .font_size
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

    fn needs_computed_style_update(&self) -> bool {
        self.layout_generation == 0
            || self.style_dirty
            || self.hover_changed
            || self.has_dirty_layout()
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

    fn flush_standalone_computed_style(&mut self) {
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

    fn computed_style_property_with_style(
        &self,
        id: u32,
        property: &str,
        style: &crate::types::ComputedStyle,
    ) -> String {
        let rect = self.get_bounding_client_rect(id);
        let property = property.to_ascii_lowercase();
        let logical = crate::css::properties::resolve(&property);
        let physical =
            crate::css::properties::physical_longhand(logical, style.writing_mode, style.direction);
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
        let positioned = !matches!(style.position, crate::types::Position::Static);
        // ⛔ RELATIVE is its own case, not "positioned, so use the rect". A
        // relative box's inset is the OFFSET it was shifted by, which is 0
        // when unset — the rect path answers where the box sits on the page
        // instead (measured: Chrome says `0px`, this said `27.2px`). The two
        // edges also mirror: `bottom` is `-top` and `right` is `-left`
        // (CSS 2.1 §9.4.3), so `top: 10px` makes `bottom` answer `-10px`.
        if inset && matches!(style.position, crate::types::Position::Relative) {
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
            let top = resolve(&style.top, height);
            let bottom = resolve(&style.bottom, height);
            let left = resolve(&style.left, width);
            let right = resolve(&style.right, width);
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
                "left" => style.left.clone(),
                "top" => style.top.clone(),
                "right" => style.right.clone(),
                _ => style.bottom.clone(),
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
        ) || logical_shorthand_kind(logical).is_some()
        {
            return self.resolved_shorthand(id, &property, style);
        }
        let resolved = match (property, rect) {
            // A positioned box's inset IS its used value — the offset from the
            // containing block, not from the page. Same number whenever that
            // block is the initial one, which is why this went unnoticed.
            ("left", Some(r)) => Some(format!("{}px", r.x - self.containing_origin(id).0)),
            ("top", Some(r)) => Some(format!("{}px", r.y - self.containing_origin(id).1)),
            // ⛔ A box only HAS a used width if it generates one. A
            // non-replaced `display: inline` box does not, and neither does a
            // `display: none` box — Chrome answers `"auto"` for both, and this
            // answered the rect (`"8.8px"` for a bare `<span>`). A replaced
            // inline is the exception: `<img width=30>` is `"30px"`.
            ("width" | "height", _) if self.has_a_used_size(id, style) => {
                self.get_node(id).map(|node| {
                    let rect = if style.box_sizing == crate::types::BoxSizing::BorderBox {
                        node.layout.border_rect
                    } else {
                        node.layout.content_rect
                    };
                    px(if property == "width" { rect.w } else { rect.h })
                })
            }
            ("margin-top", _) => self.get_node(id).map(|n| px(n.layout.resolved_margin_top)),
            ("margin-right", _) => self
                .get_node(id)
                .map(|n| px(n.layout.resolved_margin_right)),
            ("margin-bottom", _) => self
                .get_node(id)
                .map(|n| px(n.layout.resolved_margin_bottom)),
            ("margin-left", _) => self.get_node(id).map(|n| px(n.layout.resolved_margin_left)),
            ("padding-top", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_top)),
            ("padding-right", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_right)),
            ("padding-bottom", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_bottom)),
            ("padding-left", _) => self.get_node(id).map(|n| px(n.layout.resolved_pad_left)),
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
        let property = property.to_ascii_lowercase();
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
        let empty_content = String::new();
        let (style, content) = match pseudo {
            "before" => (
                node.style.before_style.as_deref(),
                &node.style.before_content,
            ),
            "after" => (node.style.after_style.as_deref(), &node.style.after_content),
            "marker" => (
                node.style.marker_style.as_deref(),
                &node.style.marker_content,
            ),
            "placeholder" => (node.style.placeholder_style.as_deref(), &empty_content),
            "selection" => (node.style.selection_style.as_deref(), &empty_content),
            "backdrop" => (node.style.backdrop_style.as_deref(), &empty_content),
            "file-selector-button" => (
                node.style.file_selector_button_style.as_deref(),
                &empty_content,
            ),
            "details-content" => (node.style.details_content_style.as_deref(), &empty_content),
            "spelling-error" => (node.style.spelling_error_style.as_deref(), &empty_content),
            "grammar-error" => (node.style.grammar_error_style.as_deref(), &empty_content),
            "first-line" => (node.style.first_line_style.as_deref(), &empty_content),
            "first-letter" => (node.style.first_letter_style.as_deref(), &empty_content),
            _ => (None, &empty_content),
        };
        let Some(style) = style else {
            return String::new();
        };
        match property.as_str() {
            "content" => {
                if content.is_empty() {
                    "none".to_string()
                } else if content.starts_with('"') || content.starts_with('\'') {
                    content.clone()
                } else {
                    format!("\"{}\"", content.replace('"', "\\\""))
                }
            }
            "display" => serialize_display(style.display),
            "color" => serialize_color(style.color),
            "background-color" => serialize_color(style.background_color),
            "font-size" => {
                let origin_font = self.computed_font_px(id);
                px(style.font_size.resolve_vp(
                    origin_font,
                    origin_font,
                    self.root_font_px(),
                    self.viewport_w,
                    self.viewport_h,
                ))
            }
            "font-weight" => style.font_weight.value().to_string(),
            "text-decoration-line" => serialize_text_decoration_line(style),
            "text-decoration-color" => serialize_color(style.text_decoration_color.unwrap_or(style.color)),
            "text-decoration-style" => serialize_text_decoration_style(style.text_decoration_style).to_string(),
            "text-decoration-thickness" => if style.rare().text_decoration_from_font { "from-font".into() } else {
                serialize_computed_length(&style.text_decoration_thickness, &|value|
                    value.resolve_vp(self.computed_font_px(id), 0.0, self.root_font_px(), self.viewport_w, self.viewport_h)) },
            "text-decoration" => decoration_computed_shorthand(style, serialize_computed_length(
                &style.text_decoration_thickness, &|value| value.resolve_vp(
                    self.computed_font_px(id), 0.0, self.root_font_px(), self.viewport_w, self.viewport_h))),
            "font-width" | "font-stretch" => format!("{}%", style.font_stretch),
            "font-style" => match style.font_style {
                crate::types::FontStyle::Normal => "normal",
                crate::types::FontStyle::Italic => "italic",
                crate::types::FontStyle::Oblique => "oblique",
            }
            .to_string(),
            "font-family" => serialize_font_family_list(&style.font_family),
            "font-feature-settings" => serialize_font_feature_settings(&style.rare().font_feature_settings),
            "font-variation-settings" => serialize_font_variation_settings(&style.rare().font_variation_settings),
            "quotes" => serialize_quotes(&style.rare().quotes),
            _ => String::new(),
        }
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
            .is_some_and(|parent| matches!(parent.display,
                crate::types::Display::Flex | crate::types::Display::InlineFlex));
        let reference_box = if matches!(property, "transform" | "transform-origin" | "perspective-origin") {
            self.get_node(id).or_else(|| self.find_webcore(id))
                .map(|node| (node.layout.border_rect.w, node.layout.border_rect.h))
                .unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };
        Self::property_value_from_cascade(s, property, context,
            Some(ResolvedPropertyContext { is_flex_item, reference_box }))
    }

    fn property_value_from_cascade(
        s: &crate::types::ComputedStyle,
        property: &str,
        context: ComputedPropertyContext<'_>,
        resolved: Option<ResolvedPropertyContext>,
    ) -> Option<String> {
        use crate::types::*;
        let logical = crate::css::properties::resolve(property);
        let physical =
            crate::css::properties::physical_longhand(logical, s.writing_mode, s.direction);
        let property = if physical == logical {
            property
        } else {
            crate::css::property_defs::get(physical).name
        };
        if let Some(value) = discrete_style_value(s, property) {
            return Some(value);
        }
        if let Some(value) = crate::css::box_alignment::computed_value(s, logical) {
            return Some(value);
        }
        let font_px = context.font_px;
        let vw = context.viewport_w;
        let root_px = context.root_font_px;
        let base_url = context.base_url.unwrap_or("");
        let known_lengths = std::cell::Cell::new(true);
        let len = |l: &CssLength| {
            if resolved.is_none() && crate::css::length_needs_container_context(l) {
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
            if resolved.is_none() && crate::css::length_needs_container_context(value) {
                known_lengths.set(false);
            }
            serialize_computed_nonnegative_size(value, &|value| {
                value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h)
            })
        };
        let border_image_len = |value: &CssLength| {
            if value.has_percentage() || crate::css::length_needs_container_context(value) {
                len(value)
            } else {
                px(value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0))
            }
        };
        if let Some(value) = crate::css::fill_stroke::computed_css(s, logical, &len, context.base_url) {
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
            "display" => match s.display {
                Display::None => "none",
                Display::Block => "block",
                Display::Inline => "inline",
                Display::InlineBlock => "inline-block",
                Display::Flex => "flex",
                Display::InlineFlex => "inline-flex",
                Display::Grid => "grid",
                Display::InlineGrid => "inline-grid",
                Display::Table => "table",
                Display::TableRow => "table-row",
                Display::TableCell => "table-cell",
                Display::TableHeaderCell => "table-cell",
                Display::TableRowGroup => "table-row-group",
                Display::TableHeaderGroup => "table-header-group",
                Display::TableFooterGroup => "table-footer-group",
                Display::TableColumnGroup => "table-column-group",
                Display::TableColumn => "table-column",
                Display::TableCaption => "table-caption",
                Display::ListItem => "list-item",
                Display::Ruby => "ruby",
                Display::RubyText => "ruby-text",
                Display::FlowRoot => "flow-root",
                Display::Contents => "contents",
            }
            .to_string(),
            "position" => match s.position {
                Position::Static => "static",
                Position::Relative => "relative",
                Position::Absolute => "absolute",
                Position::Fixed => "fixed",
                Position::Sticky => "sticky",
            }
            .to_string(),
            "color" => serialize_color(s.color),
            "paint-order" => s.paint_order().to_css(),
            "background-color" => serialize_color(s.background_color),
            "flood-color" => serialize_color(s.rare().svg_flood_color),
            "flood-opacity" => s.rare().svg_flood_opacity.to_string(),
            "color-interpolation-filters" => s.rare().svg_filter_color_interpolation.as_css().to_string(),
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
                } else if s.font_size.has_percentage() {
                    // This percentage needs the container's parent font size.
                    return None;
                } else {
                    len(&s.font_size)
                }
            },
            // ⛔ A NUMBER, not the keyword: `font-weight: bold` serializes as
            // `"700"` (measured).
            "font-weight" => s.font_weight.value().to_string(),
            "text-decoration-line" => serialize_text_decoration_line(s),
            "text-decoration-color" => serialize_color(s.text_decoration_color.unwrap_or(s.color)),
            "text-decoration-style" => serialize_text_decoration_style(s.text_decoration_style).to_string(),
            "text-decoration-thickness" => if s.rare().text_decoration_from_font { "from-font".into() }
                else { len(&s.text_decoration_thickness) },
            "text-decoration" => decoration_computed_shorthand(s, len(&s.text_decoration_thickness)),
            "font-width" | "font-stretch" => format!("{}%", s.font_stretch),
            "font-style" => match s.font_style {
                FontStyle::Normal => "normal",
                FontStyle::Italic => "italic",
                FontStyle::Oblique if resolved.is_none() => return None,
                FontStyle::Oblique => "oblique",
            }
            .to_string(),
            "font-family" => serialize_font_family_list(&s.font_family),
            "font-feature-settings" => serialize_font_feature_settings(&s.rare().font_feature_settings),
            "font-variation-settings" => serialize_font_variation_settings(&s.rare().font_variation_settings),
            "quotes" => serialize_quotes(&s.rare().quotes),
            "visibility" => {
                if s.visibility {
                    "visible".to_string()
                } else {
                    "hidden".to_string()
                }
            }
            "line-height" => {
                if s.line_height.is_auto() {
                    "normal".to_string()
                } else if resolved.is_none() {
                    // ComputedStyle currently merges numbers and em lengths.
                    return None;
                } else {
                    len(&s.line_height)
                }
            }
            "letter-spacing" => len(&s.letter_spacing),
            "text-underline-offset" => len(&s.text_underline_offset),
            "direction" => match s.direction {
                Direction::LTR => "ltr",
                Direction::RTL => "rtl",
            }
            .to_string(),
            "text-orientation" => match s.text_orientation {
                TextOrientation::Mixed => "mixed",
                TextOrientation::Upright => "upright",
                TextOrientation::Sideways => "sideways",
            }
            .to_string(),
            "text-combine-upright" => s.text_combine_upright.clone(),
            "cursor" => serialize_cursor(s.cursor),
            "margin-top" => len(&s.margin_top),
            "margin-right" => len(&s.margin_right),
            "margin-bottom" => len(&s.margin_bottom),
            "margin-left" => len(&s.margin_left),
            "padding-top" => len(&s.padding_top),
            "padding-right" => len(&s.padding_right),
            "padding-bottom" => len(&s.padding_bottom),
            "padding-left" => len(&s.padding_left),
            // ⛔ The USED width, which is 0 whenever the matching style is
            // `none` — CSSOM resolves border-width to the used value, and the
            // initial COMPUTED width is `medium` (3px), not 0. Answering the
            // computed value here reported 3px for every element that had
            // never mentioned a border. Measured in Chrome: a bare `<div>` is
            // `0px`/`none`, a `<div style="border-style:solid">` is `3px`.
            "border-top-width" => len(&border_width(&s.border_top_width, s.border_top_style)),
            "border-right-width" => len(&border_width(&s.border_right_width, s.border_right_style)),
            "border-bottom-width" => {
                len(&border_width(&s.border_bottom_width, s.border_bottom_style))
            }
            "border-left-width" => len(&border_width(&s.border_left_width, s.border_left_style)),
            "border-top-color" => serialize_color(s.border_top_color),
            "border-right-color" => serialize_color(s.border_right_color),
            "border-bottom-color" => serialize_color(s.border_bottom_color),
            "border-left-color" => serialize_color(s.border_left_color),
            "border-top-left-radius" => {
                radius_pair(&len, &s.border_top_left_radius, &s.border_top_left_radius_y)
            }
            "border-top-right-radius" => radius_pair(
                &len,
                &s.border_top_right_radius,
                &s.border_top_right_radius_y,
            ),
            "border-bottom-right-radius" => radius_pair(
                &len,
                &s.border_bottom_right_radius,
                &s.border_bottom_right_radius_y,
            ),
            "border-bottom-left-radius" => radius_pair(
                &len,
                &s.border_bottom_left_radius,
                &s.border_bottom_left_radius_y,
            ),
            "border-image-source" => serialize_border_image_source(s, &len, context.base_url),
            "border-image-slice" => serialize_border_image_slice(&s.border_image_slice),
            "border-image-width" | "border-image-outset" => serialize_border_image_sides(
                if property == "border-image-width" { &s.border_image_width } else { &s.border_image_outset },
                property == "border-image-width",
                &border_image_len,
            ),
            "border-image-repeat" => s.border_image_repeat.clone(),
            "border-image" => format!(
                "{} {} / {} / {} {}",
                serialize_border_image_source(s, &len, context.base_url),
                serialize_border_image_slice(&s.border_image_slice),
                serialize_border_image_sides(&s.border_image_width, true, &border_image_len),
                serialize_border_image_sides(&s.border_image_outset, false, &border_image_len),
                s.border_image_repeat
            ),
            "outline-width" => if s.outline_style == crate::types::BorderStyle::None {
                "0px".into()
            } else { sizing_len(&s.outline_width) },
            "outline-style" => serialize_border_style(s.outline_style),
            "outline-color" => serialize_color(s.outline_color),
            "outline-offset" => len(&s.outline_offset),
            "box-shadow" => serialize_box_shadows(&s.box_shadow),
            "text-shadow" => serialize_text_shadows(&s.text_shadow),
            "box-sizing" => match s.box_sizing {
                BoxSizing::ContentBox => "content-box",
                BoxSizing::BorderBox => "border-box",
            }
            .to_string(),
            "clear" => match s.clear {
                Clear::None => "none",
                Clear::Left => "left",
                Clear::Right => "right",
                Clear::Both => "both",
                Clear::InlineStart => "inline-start",
                Clear::InlineEnd => "inline-end",
            }
            .to_string(),
            "width" => sizing_len(&s.width),
            "height" => sizing_len(&s.height),
            "aspect-ratio" => {
                match s.rare().aspect_ratio_components
                    .or_else(|| s.aspect_ratio.map(|ratio| (ratio, 1.0)))
                {
                    Some((numerator, denominator)) => {
                        let numerator = if numerator == 0.0 { 0.0 } else { numerator };
                        let denominator = if denominator == 0.0 { 0.0 } else { denominator };
                        format!("{}{numerator} / {denominator}",
                            if s.aspect_ratio_auto { "auto " } else { "" })
                    }
                    None => "auto".to_string(),
                }
            }
            "top" => len(&s.top),
            "right" => len(&s.right),
            "bottom" => len(&s.bottom),
            "left" => len(&s.left),
            "min-width" => match &resolved {
                Some(resolved) => serialize_min(&s.min_width, resolved.is_flex_item, &sizing_len),
                None => sizing_len(&s.min_width),
            },
            "min-height" => match &resolved {
                Some(resolved) => serialize_min(&s.min_height, resolved.is_flex_item, &sizing_len),
                None => sizing_len(&s.min_height),
            },
            // `max-*` has `none` where the others have `auto`.
            "max-width" => sizing_len(&s.max_width),
            "max-height" => sizing_len(&s.max_height),
            "line-clamp" | "-webkit-line-clamp" => s
                .line_clamp
                .map(|lines| lines.to_string())
                .unwrap_or_else(|| "none".to_string()),
            "opacity" => format!("{}", s.opacity),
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
                if s.transform.is_empty() {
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
                    let (rw, rh) = resolved.as_ref()?.reference_box;
                    let m = crate::renderer::display_list_builder::compute_transform_matrix_raw(
                        &s,
                        rw,
                        rh,
                        &crate::types::TransformCtx {
                            font_px,
                            root_font_px: root_px,
                            viewport_w: vw,
                            viewport_h: context.viewport_h,
                        },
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
            "transform-box" => s.transform_box.clone(),
            "transform-style" => s.transform_style_3d.clone(),
            "perspective" => s.perspective.clone(),
            "perspective-origin" => {
                let half = CssLength::Percent(50.0);
                let (x, y) = s.rare().perspective_origin.as_ref()
                    .map(|pair| (&pair[0], &pair[1]))
                    .unwrap_or((&half, &half));
                let (x, y) = origin_xy(x, y);
                format!("{x} {y}")
            }
            "backface-visibility" => s.backface_visibility.clone(),
            "z-index" => {
                if s.z_index_is_auto {
                    "auto".to_string()
                } else {
                    s.z_index.to_string()
                }
            }
            "font-variant" => serialize_font_variant(s),
            "font-variant-alternates" => s.font_variant_alternates.clone(),
            "font-variant-caps" => s.font_variant_caps.clone(),
            "font-variant-east-asian" => s.font_variant_east_asian.clone(),
            "font-variant-emoji" => s.font_variant_emoji.clone(),
            "font-variant-ligatures" => s.font_variant_ligatures.clone(),
            "font-kerning" => s.font_kerning.as_str().to_owned(),
            "font-variant-numeric" => s.font_variant_numeric.clone(),
            "font-variant-position" => s.font_variant_position.clone(),
            "font-synthesis" => serialize_font_synthesis(s),
            "font-synthesis-weight" => serialize_font_synthesis_longhand(s.font_synthesis_weight),
            "font-synthesis-style" => serialize_font_synthesis_style(s.font_synthesis_style),
            "font-synthesis-small-caps" => {
                serialize_font_synthesis_longhand(s.font_synthesis_small_caps)
            }
            "font-synthesis-position" => {
                serialize_font_synthesis_longhand(s.font_synthesis_position)
            }
            "text-decoration-skip-ink" => s.text_decoration_skip_ink.clone(),
            "text-overflow" => serialize_text_overflow(&s.text_overflow),
            "-webkit-text-stroke-width" => px(s.rare().text_stroke_width
                .resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)),
            "-webkit-text-stroke-color" => serialize_color(s.rare().text_stroke_color.unwrap_or(s.color)),
            "-webkit-text-fill-color" => serialize_color(s.rare().text_fill_color.unwrap_or(s.color)),
            "-webkit-text-stroke" => format!("{} {}",
                px(s.rare().text_stroke_width.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)),
                serialize_color(s.rare().text_stroke_color.unwrap_or(s.color))),
            "text-emphasis-style" => s.text_emphasis_style.clone(),
            "text-emphasis-color" => s
                .text_emphasis_color
                .map(serialize_color)
                .unwrap_or_else(|| "currentcolor".to_string()),
            "text-emphasis-position" => s.text_emphasis_position.clone(),
            "text-emphasis" => {
                let color = s
                    .text_emphasis_color
                    .map(serialize_color)
                    .unwrap_or_else(|| "currentcolor".to_string());
                format!("{} {}", s.text_emphasis_style, color)
            }
            "text-wrap" => s.text_wrap.clone(),
            "list-style-type" => serialize_list_style_type(s),
            "list-style-position" => serialize_list_style_position(s.list_style_position),
            "list-style-image" => serialize_list_style_image(&s.list_style_image),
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
            "vertical-align" => serialize_vertical_align(&s.vertical_align, &len),
            "float" => serialize_float(s.float),
            "justify-content" => serialize_justify_content(s.justify_content),
            "align-items" => serialize_align_items(s.align_items),
            "align-content" => serialize_align_content(s.align_content),
            "align-self" => serialize_align_self(s.align_self),
            "justify-items" => serialize_align_items(s.justify_items),
            "justify-self" => serialize_align_self(s.justify_self),
            "row-gap" => if s.row_gap.is_auto() { "normal".into() } else { len(&s.row_gap) },
            "column-gap" => if s.column_gap.is_auto() { "normal".into() } else { len(&s.column_gap) },
            "flex-grow" => if resolved.is_none() { s.flex_grow.to_string() } else { trim_f32(s.flex_grow) },
            "flex-shrink" => if resolved.is_none() { s.flex_shrink.to_string() } else { trim_f32(s.flex_shrink) },
            "flex-basis" => {
                if resolved.is_none() && crate::css::length_needs_container_context(&s.flex_basis) {
                    return None;
                }
                sizing_len(&s.flex_basis)
            },
            "flex-wrap" => match s.flex_wrap {
                FlexWrap::Nowrap => "nowrap",
                FlexWrap::Wrap => "wrap",
                FlexWrap::WrapReverse => "wrap-reverse",
            }.into(),
            "order" => s.order.to_string(),
            "contain" => {
                if s.rare().contain.is_empty() {
                    "none".to_string()
                } else {
                    s.rare().contain.clone()
                }
            }
            "content-visibility" => match s.content_visibility {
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
                        &s.contain_intrinsic_width,
                        s.rare().contain_intrinsic_width_auto,
                    ),
                    axis(
                        &s.contain_intrinsic_height,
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
            "color-scheme" => s.color_scheme.clone(),
            "forced-color-adjust" => s.forced_color_adjust.clone(),
            "background-image" => serialize_background_image(s, &len, base_url),
            "background-position" => format!(
                "{} {}",
                len(&s.background_position_x),
                len(&s.background_position_y)
            ),
            "background-position-x" if s.rare().additional_background_layers.is_empty() => len(&s.background_position_x),
            "background-position-y" if s.rare().additional_background_layers.is_empty() => len(&s.background_position_y),
            "background-size" => serialize_background_size(s, &len),
            "background-repeat" => serialize_background_repeat(s.background_repeat),
            "background-attachment" => serialize_background_attachment(s.background_attachment),
            "background-origin" => serialize_background_clip(s.background_origin),
            "background-clip" => serialize_background_clip(s.background_clip),
            "background-blend-mode" => s.background_blend_mode.clone(),
            "transition" => serialize_transition_shorthand(s),
            "will-change" => {
                let mut names = Vec::new();
                if crate::css::property_defs::for_each_will_change_name(&s.will_change, |name| {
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
            "overflow-clip-margin" => {
                if let Some((edge, offset)) =
                    crate::css::parse_overflow_clip_margin(&s.overflow_clip_margin)
                {
                    let value = len(&offset);
                    match edge {
                        crate::css::OverflowClipBox::Padding => value,
                        crate::css::OverflowClipBox::Content
                        | crate::css::OverflowClipBox::Border => {
                            let box_name = if edge == crate::css::OverflowClipBox::Content {
                                "content-box"
                            } else {
                                "border-box"
                            };
                            if value == "0px" {
                                box_name.to_string()
                            } else {
                                format!("{box_name} {value}")
                            }
                        }
                    }
                } else {
                    s.overflow_clip_margin.clone()
                }
            }
            "anchor-name" => s.anchor_name.clone(),
            "position-anchor" => s.position_anchor.clone(),
            "view-transition-name" => s.view_transition_name.clone(),
            "animation-timeline" => s.animation_timeline.clone(),
            "scroll-timeline" => s.scroll_timeline.clone(),
            "offset-path" => s.offset_path.clone(),
            "shape-outside" => s.shape_outside.clone(),
            "shape-margin" => len(&s.shape_margin),
            "scrollbar-width" => s.scrollbar_width.clone(),
            "scrollbar-gutter" => s.scrollbar_gutter.clone(),
            "scrollbar-color" => serialize_scrollbar_color(s),
            "caret-color" => s
                .caret_color
                .map(serialize_color)
                .unwrap_or_else(|| "auto".to_string()),
            "accent-color" => s
                .rare()
                .accent_color
                .map(serialize_color)
                .unwrap_or_else(|| "auto".to_string()),
            "pointer-events" => serialize_pointer_events(s.pointer_events),
            "image-rendering" => s.rare().image_rendering.as_css_str().to_owned(),
            "mask-type" => s.rare().svg_mask_type.as_css_str().to_owned(),
            "box-decoration-break" | "-webkit-box-decoration-break" =>
                s.rare().box_decoration_break.as_css_str().to_owned(),
            "user-select" => serialize_user_select(s.user_select),
            "resize" => serialize_resize(s.resize),
            "tab-size" => match &s.rare().tab_size {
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
            "interpolate-size" => s.interpolate_size.clone(),
            "margin-trim" => s.margin_trim.clone(),
            "border-spacing" => shorthand_pair_values(
                len(&s.border_spacing_h), len(&s.border_spacing_v)),
            "caption-side" => s.caption_side.as_css_str().to_string(),
            "text-underline-position" => match s.text_underline_position {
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
                .column_count
                .map(|count| count.to_string())
                .unwrap_or_else(|| "auto".to_string()),
            "column-width" => {
                if resolved.is_none() && crate::css::length_needs_container_context(&s.column_width) {
                    return None;
                }
                serialize_computed_length(&s.column_width, &|value| {
                    value.resolve_vp(font_px, 0.0, root_px, vw, context.viewport_h).max(0.0)
                })
            },
            "column-rule-width" => len(&s.column_rule_width),
            "column-rule-style" => serialize_border_style(s.column_rule_style),
            "column-rule-color" => serialize_color(s.column_rule_color),
            "column-fill" => { if s.column_fill { "balance" } else { "auto" } }.to_string(),
            "column-span" => { if s.column_span_all { "all" } else { "none" } }.to_string(),
            _ => return None,
        };
        known_lengths.get().then_some(value)
    }
}

/// Zero with the sign stripped. Negating `0.0` yields `-0.0`, which formats
/// as `"-0"` — and a relative box with no offsets answered `"-0px"` for its
/// mirrored edge.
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

pub(crate) fn grid_shorthand_longhands(property: &str) -> Option<&'static [&'static str]> {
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

fn grid_tracks_css(tracks: &[crate::types::GridTrackSize],
    names: &std::collections::HashMap<String, Vec<usize>>, repeat: &[crate::types::GridTrackSize],
    auto_fit: bool, subgrid: bool, length: &impl Fn(&crate::types::CssLength) -> String) -> String {
    if subgrid {
        let mut parts = vec!["subgrid".to_owned()];
        for position in 0..=names.values().flatten().copied().max().unwrap_or(0) {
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
            parts.push(format!("repeat({}, {})", if auto_fit { "auto-fit" } else { "auto-fill" },
                repeat.iter().map(|track| grid_track_css(track, length)).collect::<Vec<_>>().join(" ")));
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
    grid_tracks_css(tracks, &list.line_names, &list.auto_repeat, list.auto_fit, subgrid,
        &crate::html::serializer::serialize_length)
}

/// Shared checked expansion for CSSOM and cached keyframe preparation.
pub(crate) fn expand_grid_shorthand(property: &str, source: &str) -> Option<Vec<(&'static str, String)>> {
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
        "grid-template-rows" => grid_tracks_css(&rare.grid_template_rows, &style.grid_row_line_names,
            &[], false, style.subgrid_rows, length),
        "grid-template-columns" => grid_tracks_css(&rare.grid_template_columns, &style.grid_col_line_names,
            &rare.auto_repeat_columns, rare.auto_fit_columns, style.subgrid_columns, length),
        "grid-template-areas" => grid_areas_css(&rare.grid_template_areas),
        "grid-auto-rows" => auto(&style.grid_auto_rows, &rare.grid_auto_rows_tail),
        "grid-auto-columns" => auto(&style.grid_auto_columns, &rare.grid_auto_columns_tail),
        "grid-auto-flow" => grid_flow_css(style.grid_auto_flow).into(),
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
            assert_eq!(style.gap, crate::types::CssLength::Px(9.0));
            let auto_rows = style.grid_auto_rows.clone();
            let flow = style.grid_auto_flow;
            crate::css::apply_property(&mut style, "grid-template", "none");
            assert_eq!(style.grid_auto_rows, auto_rows);
            assert_eq!(style.grid_auto_flow, flow);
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
    if style.text_decoration.underline { lines.push("underline"); }
    if style.text_decoration.overline { lines.push("overline"); }
    if style.text_decoration.strikethrough { lines.push("line-through"); }
    if style.text_decoration.blink { lines.push("blink"); }
    if lines.is_empty() { "none".to_string() } else { lines.join(" ") }
}

fn decoration_computed_shorthand(style: &crate::types::ComputedStyle, thickness: String) -> String {
    let thickness = if style.rare().text_decoration_from_font { "from-font".into() } else { thickness };
    crate::css::value_parse::decoration_shorthand_css(&[
        serialize_text_decoration_line(style),
        serialize_text_decoration_style(style.text_decoration_style).into(),
        if style.rare().text_decoration_current_color
            && style.text_decoration_color.unwrap_or(style.color) == style.color { "currentcolor".into() }
            else { serialize_color(style.text_decoration_color.unwrap_or(style.color)) }, thickness,
    ])
}

fn serialize_text_decoration_style(style: crate::types::TextDecorationStyle) -> &'static str {
    use crate::types::TextDecorationStyle::*;
    match style { Solid => "solid", Double => "double", Dotted => "dotted", Dashed => "dashed", Wavy => "wavy" }
}

fn serialize_color(c: crate::types::Color) -> String {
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
            url: &s.background_image_url,
            image_set: s.rare().background_image_set_source.as_deref(),
            kind: s.gradient_type,
            direction: s.gradient_direction,
            shape: s.gradient_radial_shape,
            size: s.gradient_radial_size,
            radii: [&s.gradient_radial_radius_x, &s.gradient_radial_radius_y],
            position: [&s.gradient_radial_position_x, &s.gradient_radial_position_y],
            stops: &s.rare().gradient_stops,
            interpolation: s.rare().gradient_interpolation,
        }
    }
}

impl<'a> From<&'a crate::types::BackgroundLayer> for BackgroundImageReadback<'a> {
    fn from(s: &'a crate::types::BackgroundLayer) -> Self {
        Self {
            url: &s.image_url,
            image_set: s.image_set_source.as_deref(),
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
        if !self.url.is_empty() {
            return serialize_image_url(self.url, base_url);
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
            if stop.current_color {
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
    if let Some(gradient) = crate::css::property_defs::border_image_gradient(s) {
        return BackgroundImageReadback::from(&gradient.image).serialize(len, &|stop| {
            serialize_color(if stop.current_color { s.color } else { stop.color })
        }, base_url);
    }
    if let Some(url) = crate::css::extract_url(&s.border_image_source) {
        return serialize_image_url(&url, base_url);
    }
    if s.border_image_source.eq_ignore_ascii_case("none") {
        "none".into()
    } else {
        serialize_image_set(&s.border_image_source, base_url)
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
        CssLength::Percent(p) => format!("{p}%"),
        CssLength::Calc(terms) if terms[0] != 0.0 => {
            let absolute = resolve(value);
            let sign = if absolute < 0.0 { "-" } else { "+" };
            format!("calc({}% {sign} {})", terms[0], px(absolute.abs()))
        }
        CssLength::CalcExpr(node) if value.has_percentage() => format!(
            "calc({})",
            crate::css::serialize_calculation(node, &|value| serialize_computed_length(
                value, resolve
            ))
        ),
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
        | CssLength::MaxContent | CssLength::FitContent | CssLength::Stretch => {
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
        s.background_size,
        &s.background_size_w,
        &s.background_size_h,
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

fn serialize_display(display: crate::types::Display) -> String {
    match display {
        crate::types::Display::None => "none",
        crate::types::Display::Block => "block",
        crate::types::Display::Inline => "inline",
        crate::types::Display::InlineBlock => "inline-block",
        crate::types::Display::Flex => "flex",
        crate::types::Display::InlineFlex => "inline-flex",
        crate::types::Display::Grid => "grid",
        crate::types::Display::InlineGrid => "inline-grid",
        crate::types::Display::Table => "table",
        crate::types::Display::TableRow => "table-row",
        crate::types::Display::TableCell | crate::types::Display::TableHeaderCell => "table-cell",
        crate::types::Display::TableRowGroup => "table-row-group",
        crate::types::Display::TableHeaderGroup => "table-header-group",
        crate::types::Display::TableFooterGroup => "table-footer-group",
        crate::types::Display::TableColumnGroup => "table-column-group",
        crate::types::Display::TableColumn => "table-column",
        crate::types::Display::TableCaption => "table-caption",
        crate::types::Display::ListItem => "list-item",
        crate::types::Display::Ruby => "ruby",
        crate::types::Display::RubyText => "ruby-text",
        crate::types::Display::FlowRoot => "flow-root",
        crate::types::Display::Contents => "contents",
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

pub(crate) fn serialize_font_family_list(value: &str) -> String {
    crate::css::font::font_families_for_render(value)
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
    let values = [&style.font_variant_ligatures, &style.font_variant_caps,
        &style.font_variant_alternates, &style.font_variant_numeric,
        &style.font_variant_east_asian, &style.font_variant_position, &style.font_variant_emoji];
    if style.font_variant_ligatures == "none" {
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
    // No shorthand token combination can express oblique-only losslessly.
    if s.font_synthesis_style == FontSynthesisStyle::ObliqueOnly { return String::new(); }
    if s.font_synthesis_weight
        && s.font_synthesis_style == FontSynthesisStyle::Auto
        && s.font_synthesis_small_caps
        && s.font_synthesis_position
    {
        return "auto".to_string();
    }
    if !s.font_synthesis_weight
        && s.font_synthesis_style == FontSynthesisStyle::None
        && !s.font_synthesis_small_caps
        && !s.font_synthesis_position
    {
        return "none".to_string();
    }
    let mut parts = Vec::new();
    if s.font_synthesis_weight {
        parts.push("weight");
    }
    if s.font_synthesis_style == FontSynthesisStyle::Auto {
        parts.push("style");
    }
    if s.font_synthesis_small_caps {
        parts.push("small-caps");
    }
    if s.font_synthesis_position {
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
        if let Some(gradient) = gradient {
            return if base_url.is_some() {
                BackgroundImageReadback::from(&gradient.image).serialize(
                    len,
                    &|stop| {
                        serialize_color(if stop.current_color {
                            s.color
                        } else {
                            stop.color
                        })
                    },
                    base_url,
                )
            } else {
                gradient.source.clone()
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
        return format!("{} {} {} {} {}", serialize_transition_property(s),
            serialize_transition_duration(s), serialize_transition_timing_function(s),
            serialize_transition_delay(s), serialize_transition_behavior(s));
    }
    s.rare()
        .transitions
        .iter()
        .map(|tr| {
            format!(
                "{} {} {} {} {}",
                tr.property,
                serialize_time_ms(tr.duration_ms),
                serialize_easing(&tr.timing_fn),
                serialize_time_ms(tr.delay_ms),
                if tr.allow_discrete {
                    "allow-discrete"
                } else {
                    "normal"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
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
                serialize_time_ms(anim.duration_ms),
                serialize_easing(&anim.timing_fn),
                serialize_time_ms(anim.delay_ms),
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
    join_animation_values(s, crate::types::AnimationLonghand::Duration, |anim| serialize_time_ms(anim.duration_ms), "0s")
}

fn serialize_animation_timing_function(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::TimingFunction, |anim| serialize_easing(&anim.timing_fn), "ease")
}

fn serialize_animation_delay(s: &crate::types::ComputedStyle) -> String {
    join_animation_values(s, crate::types::AnimationLonghand::Delay, |anim| serialize_time_ms(anim.delay_ms), "0s")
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
    "hyphens",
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
        "writing-mode" => {
            use crate::types::WritingMode;
            match style.writing_mode {
                WritingMode::HorizontalTB => "horizontal-tb",
                WritingMode::VerticalRL => "vertical-rl",
                WritingMode::VerticalLR => "vertical-lr",
                WritingMode::SidewaysRL => "sideways-rl",
                WritingMode::SidewaysLR => "sideways-lr",
            }
            .to_string()
        }
        "border-top-style" => serialize_border_style(style.border_top_style),
        "border-right-style" => serialize_border_style(style.border_right_style),
        "border-bottom-style" => serialize_border_style(style.border_bottom_style),
        "border-left-style" => serialize_border_style(style.border_left_style),
        "overflow-x" => serialize_overflow(style.overflow_x),
        "overflow-y" => serialize_overflow(style.overflow_y),
        "text-align" => serialize_text_align(style.text_align),
        "text-align-last" => style.rare().text_align_last.map(serialize_text_align).unwrap_or_else(|| "auto".into()),
        "text-transform" => serialize_text_transform(style.text_transform),
        "white-space" => serialize_white_space(style.white_space),
        "hyphens" => serialize_hyphens(style.hyphens),
        "flex-direction" => serialize_flex_direction(style.flex_direction),
        "grid-auto-flow" => {
            use crate::types::GridAutoFlow;
            match style.grid_auto_flow {
                GridAutoFlow::Row => "row",
                GridAutoFlow::Column => "column",
                GridAutoFlow::RowDense => "dense",
                GridAutoFlow::ColumnDense => "column dense",
            }.into()
        }
        "object-fit" => {
            use crate::types::ObjectFit;
            match style.object_fit {
                ObjectFit::Fill => "fill",
                ObjectFit::Contain => "contain",
                ObjectFit::Cover => "cover",
                ObjectFit::None => "none",
                ObjectFit::ScaleDown => "scale-down",
            }
            .to_string()
        }
        "image-rendering" => style.rare().image_rendering.as_css_str().to_owned(),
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

fn serialize_text_transform(v: crate::types::TextTransform) -> String {
    use crate::types::TextTransform as T;
    match v {
        T::None => "none",
        T::Uppercase => "uppercase",
        T::Lowercase => "lowercase",
        T::Capitalize => "capitalize",
        T::FullWidth => "full-width",
        T::FullSizeKana => "full-size-kana",
        T::MathAuto => "math-auto",
    }
    .to_string()
}

fn serialize_white_space(v: crate::types::WhiteSpace) -> String {
    use crate::types::WhiteSpace as W;
    match v {
        W::Normal => "normal",
        W::Nowrap => "nowrap",
        W::Pre => "pre",
        W::PreWrap => "pre-wrap",
        W::BreakSpaces => "break-spaces",
        W::PreLine => "pre-line",
    }
    .to_string()
}

fn serialize_vertical_align(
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
    if style.list_style_type != L::String && !style.custom_list_style_type.is_empty() {
        return style.custom_list_style_type.clone();
    }
    style.list_style_type.css_keyword().map(str::to_string)
        .unwrap_or_else(|| format!("\"{}\"", serialize_css_string(&style.custom_list_style_type)))
}

fn serialize_list_style_position(v: crate::types::ListStylePosition) -> String {
    match v {
        crate::types::ListStylePosition::Outside => "outside",
        crate::types::ListStylePosition::Inside => "inside",
    }
    .to_string()
}

fn serialize_list_style_image(url: &str) -> String {
    if url.is_empty() {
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
    use crate::types::PointerEvents as P;
    match v {
        P::Auto => "auto",
        P::None => "none",
        P::VisiblePainted => "visiblePainted",
        P::VisibleFill => "visibleFill",
        P::VisibleStroke => "visibleStroke",
        P::Visible => "visible",
        P::Painted => "painted",
        P::Fill => "fill",
        P::Stroke => "stroke",
        P::All => "all",
    }
    .to_string()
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
        match style.display {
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
            "columns" => shorthand_pair_values(read("column-width"), read("column-count")),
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
        style.color = Color::rgb(0, 128, 0);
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
        style.border_image_source = "linear-gradient(blue)".into();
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
        style.font_size = CssLength::Px(24.0);
        style.flex_basis = CssLength::Px(40.0);
        for invalid in ["-1px", "-1%", "-1", "none", "banana", "fit-content(-1px)", "auto auto"] {
            let parsed = crate::css::pre_parse_value(PropertyId::FlexBasis, invalid);
            assert!(matches!(parsed, CssValue::Raw(_)), "{invalid} must not compile as a length");
            crate::css::apply_css_value(&mut style, PropertyId::FlexBasis, &parsed);
            assert_eq!(style.flex_basis, CssLength::Px(40.0), "{invalid}");
            crate::css::apply_property(&mut style, "flex-basis", invalid);
            assert_eq!(style.flex_basis, CssLength::Px(40.0), "{invalid}");
        }
        style.flex_basis = CssLength::Zero;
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
            assert_eq!(crate::dom::query_selector(&doc.root, id).unwrap().style.color,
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
        assert_eq!(crate::dom::query_selector(&doc.root, "#target").unwrap().style.color,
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
        unresolved.margin_left = crate::types::CssLength::Cqw(1.0);
        assert!(computed_property_value(&unresolved, "margin-left", context).is_none());
    }
}
