//! Ordinary-property boolean style features (CSS Conditional 5, style-container).
//!
//! Support here is narrower than CSSOM serialization: a string is not evidence
//! that the reader retained enough computed-value information for comparison.

use super::{properties, property_defs, syntax};
use crate::dom::computed_style::{ComputedPropertyContext, computed_property_value};
use crate::types::{BorderStyle, ComputedStyle, CssLength};

thread_local! {
    static INITIAL: ComputedStyle = ComputedStyle::default();
}

/// `None` is unknown, not an initial value and not a failed comparison.
pub(super) fn feature_is_noninitial(
    property: &str,
    style: &ComputedStyle,
    context: ComputedPropertyContext<'_>,
) -> Option<bool> {
    let name = syntax::keyword_token(property)?;
    let id = properties::resolve(&name.to_ascii_lowercase());
    if matches!(
        id,
        properties::PropertyId::Unknown | properties::PropertyId::Font
    ) {
        // Font's reset-only longhands are not completely described by metadata.
        return None;
    }
    INITIAL.with(|initial| compare(id, style, initial, context))
}

fn compare(
    id: properties::PropertyId,
    actual: &ComputedStyle,
    initial: &ComputedStyle,
    context: ComputedPropertyContext<'_>,
) -> Option<bool> {
    if id == properties::PropertyId::Font {
        return None;
    }
    // The supported white-space axes omit white-space-trim; the shorthand's
    // complete initial/noninitial identity cannot yet be represented.
    if id == properties::PropertyId::WhiteSpace {
        return None;
    }
    let def = property_defs::get(id);
    if !def.longhands.is_empty() {
        let mut changed = false;
        for &leaf in def.longhands {
            // Do not short-circuit on `true`: every leaf must be comparable,
            // including reset-only leaves such as border-image in border.
            changed |= compare(leaf, actual, initial, context)?;
        }
        return Some(changed);
    }
    let (mode, direction) = actual.logical_property_axes();
    let physical = properties::physical_longhand(id, mode, direction);
    // These computed keywords retain their complete identity; no serialization
    // or temporary computed-style copy is needed to test the initial value.
    match physical {
        properties::PropertyId::WordBreak => return Some(actual.text.word_break != initial.text.word_break),
        properties::PropertyId::OverflowWrap => return Some(actual.text.overflow_wrap != initial.text.overflow_wrap),
        properties::PropertyId::Hyphens => return Some(actual.text.hyphens != initial.text.hyphens),
        // CSS Text 4: the initial number and every computed length have
        // distinct identities, even if they produce the same used tab width.
        // No font metrics, length resolution, or CSSOM readback is needed.
        properties::PropertyId::TabSize => {
            return Some(actual.text.tab_size != initial.text.tab_size);
        }
        properties::PropertyId::WhiteSpaceCollapse => {
            return Some(actual.text.white_space.collapse != initial.text.white_space.collapse);
        }
        properties::PropertyId::TextWrapMode => {
            return Some(actual.text.white_space.wrap_mode != initial.text.white_space.wrap_mode);
        }
        properties::PropertyId::TextWrapStyle => {
            return Some(actual.text.text_wrap_style != initial.text.text_wrap_style);
        }
        _ => {},
    }
    let name = property_defs::get(physical).name;
    if !faithful_reader(name, actual) {
        return None;
    }

    // The computed width is zero for none/hidden, even though the cascade
    // stores the specified width and the no-layout CSSOM reader exposes it.
    // Otherwise initial medium is computed in the actual border-style context.
    if let Some(border_style) = width_style(name, actual) {
        if matches!(border_style, BorderStyle::None | BorderStyle::Hidden) {
            return Some(false);
        }
        let value = computed_property_value(actual, name, context)?;
        let baseline = computed_property_value(initial, name, context)?;
        return Some(value != baseline);
    }

    let value = computed_property_value(actual, name, context)?;
    let baseline = match name {
        "color" => {
            // Force the actual winning scheme, not an enclosing parsing scope.
            let _scheme = super::value_parse::enter_color_scheme(&actual.text.color_scheme, true);
            let mut baseline = initial.clone();
            baseline.text.color = super::value_parse::parse_color("CanvasText")?;
            computed_property_value(&baseline, name, context)?
        }
        _ => computed_property_value(initial, name, context)?,
    };
    // In particular, do not finalize_overflow on an actual-style clone: an
    // initial visible axis must not become auto because its other axis scrolls.
    Some(value != baseline)
}

fn width_style(name: &str, style: &ComputedStyle) -> Option<BorderStyle> {
    Some(match name {
        "border-top-width" => style.border.border_top_style,
        "border-right-width" => style.border.border_right_style,
        "border-bottom-width" => style.border.border_bottom_style,
        "border-left-width" => style.border.border_left_style,
        _ => return None,
    })
}

/// Audited readers, not a declaration grammar or an arbitrary feature subset.
/// Keep new CSSOM readers opt-in until their initial and contextual values have
/// been checked. Logical leaves arrive here as their physical storage property.
fn faithful_reader(name: &str, style: &ComputedStyle) -> bool {
    match name {
        // Initial inline can be blockified. The caller supplies neither root
        // status nor all parent-box context; reject known blockification.
        // Root blockification cannot be identified by this API: its caller
        // must exclude root queries if it requires that contextual baseline.
        "display" => style.box_.normal_flow_display.is_none()
            && !style.is_flex_or_grid_item
            && matches!(style.box_.position, crate::types::Position::Static | crate::types::Position::Relative
                | crate::types::Position::Sticky)
            && style.box_.float == crate::types::Float::None,
        "float" => !matches!(style.box_.position, crate::types::Position::Absolute | crate::types::Position::Fixed),
        // Relative font sizes need the parent font, not context.font_px (self).
        "font-size" => matches!(style.font.font_size, CssLength::Px(_) | CssLength::Zero),
        // This CSSOM arm resolves outside its shared known_lengths guard.
        // These readers explicitly return None for values they cannot compute.
        "font-style" | "line-height" | "transform" => true,
        // No multi-layer longhand readback for these background components.
        "background-position-x" | "background-position-y" | "background-position"
        | "background-size" | "background-repeat" | "background-attachment"
        | "background-origin" | "background-clip" => {
            style.rare().additional_background_layers.is_empty()
                && style.rare().background_image_count <= 1
                && style.rare().background_list_lengths.iter().all(|&count| count <= 1)
        }
        // Typed lengths retain percentages; the reader rejects missing
        // container-unit context rather than consulting layout.
        "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height"
        | "top" | "right" | "bottom" | "left"
        | "margin-top" | "margin-right" | "margin-bottom" | "margin-left"
        | "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
        | "scroll-margin-top" | "scroll-margin-right" | "scroll-margin-bottom" | "scroll-margin-left"
        | "scroll-padding-top" | "scroll-padding-right" | "scroll-padding-bottom" | "scroll-padding-left"
        | "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width"
        | "border-top-left-radius" | "border-top-right-radius"
        | "border-bottom-left-radius" | "border-bottom-right-radius"
        | "column-width" | "column-height" | "column-rule-width" | "row-gap" | "column-gap" | "flex-basis"
        | "border-spacing" | "outline-offset" | "text-underline-offset"
        | "text-decoration-thickness" | "shape-margin"
        | "contain-intrinsic-width" | "contain-intrinsic-height" | "overflow-clip-margin"
        // Colors and discrete typed fields preserve initial/noninitial identity.
        | "color" | "background-color" | "border-top-color" | "border-right-color"
        | "border-bottom-color" | "border-left-color" | "column-rule-color" | "text-decoration-color"
        | "caret-color" | "accent-color" | "scrollbar-color" | "caret-shape" | "caret-animation"
        | "position" | "clear" | "box-sizing" | "aspect-ratio" | "z-index" | "opacity"
        | "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style"
        | "column-rule-style" | "column-count" | "column-fill" | "column-wrap" | "column-span"
        | "overflow-x" | "overflow-y" | "direction" | "writing-mode" | "text-orientation"
        | "visibility" | "text-align" | "text-align-last" | "text-transform" | "hyphens"
        | "vertical-align" | "text-decoration-line" | "text-decoration-style"
        | "text-underline-position" | "text-decoration-skip-ink" | "text-overflow"
        | "flex-direction" | "flex-wrap" | "flex-grow" | "flex-shrink" | "order"
        | "object-fit" | "image-rendering" | "mask-type" | "box-decoration-break"
        | "pointer-events" | "resize" | "caption-side" | "content-visibility"
        | "font-family" | "font-width" | "font-stretch" | "font-kerning"
        | "font-synthesis-weight" | "font-synthesis-style"
        | "font-synthesis-small-caps" | "font-synthesis-position"
        | "list-style-type" | "list-style-position" | "list-style-image"
        | "counter-reset" | "counter-increment" | "counter-set"
        | "break-before" | "break-after" | "break-inside"
        // These serializers canonicalize typed components, including reset-only
        // border-image leaves and implicit grid tracks/placement.
        | "border-image-source" | "border-image-slice" | "border-image-width"
        | "border-image-outset" | "border-image-repeat"
        | "grid-template-rows" | "grid-template-columns" | "grid-template-areas"
        | "grid-auto-rows" | "grid-auto-columns" | "grid-auto-flow"
        | "grid-row-start" | "grid-row-end" | "grid-column-start" | "grid-column-end"
        | "align-items" | "align-self" | "align-content" | "justify-self" | "justify-content"
        | "background-image" => true,
        // outline-style loses auto (mapped to none), and outline-width uses
        // that lossy style to return zero. outline-color also loses auto.
        // letter-spacing loses normal vs 0; font-weight loses fractional
        // weights; cursor loses URL alternatives; user-select loses computed
        // auto vs used behavior. Raw filter/perspective/path strings are not
        // computed readback. justify-items:legacy needs parent context.
        // SVG paint, mask lists, and unaudited new readers remain unavailable.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ComputedPropertyContext<'static> {
        ComputedPropertyContext {
            font_px: 16.0,
            root_font_px: 16.0,
            viewport_w: 800.0,
            viewport_h: 600.0,
            base_url: None,
        }
    }

    fn query(name: &str, style: &ComputedStyle) -> Option<bool> {
        feature_is_noninitial(name, style, context())
    }

    #[test]
    fn tab_size_boolean_preserves_number_and_length_identity() {
        for (value, expected) in [
            ("8", false), ("8.0", false), ("0", true), ("4", true),
            ("2.5", true), ("0px", true), ("8px", true), ("1em", true),
            ("1cqw", true),
        ] {
            let mut style = ComputedStyle::default();
            assert_eq!(query("tab-size", &style), Some(false));
            assert!(super::super::supports::declaration_value(properties::PropertyId::TabSize, value));
            super::super::apply_property(&mut style, "tab-size", value);
            assert_eq!(query("tab-size", &style), Some(expected), "{value}");
            for invalid in ["-1", "-1px", "10%", "normal", "4 8"] {
                assert!(!super::super::supports::declaration_value(properties::PropertyId::TabSize, invalid));
                super::super::apply_property(&mut style, "tab-size", invalid);
                assert_eq!(query("tab-size", &style), Some(expected), "after {invalid}");
            }
            for name in ["TAB-SIZE", r"tab-\73 ize", "/**/tab-size/**/"] {
                assert_eq!(query(name, &style), Some(expected));
            }
            super::super::apply_property(&mut style, "tab-size", "initial");
            assert_eq!(query("tab-size", &style), Some(false));
        }
    }

    #[test]
    fn tab_size_boolean_metadata_copy_and_reset_preserve_identity() {
        let id = properties::PropertyId::TabSize;
        let def = property_defs::get(id);
        assert!(def.inherited);
        assert!(def.longhands.is_empty());
        let mut parent = ComputedStyle::default();
        let mut child = ComputedStyle::default();
        for (value, expected) in [("4", true), ("0px", true), ("8", false)] {
            super::super::apply_property(&mut parent, "tab-size", value);
            (def.copy)(&mut child, &parent);
            assert_eq!(query("tab-size", &child), Some(expected), "inherited {value}");
            super::super::apply::reset_to_initial(&mut child, id);
            assert_eq!(query("tab-size", &child), Some(false));
            assert_eq!(query("tab-size", &parent), Some(expected));
        }
    }

    #[test]
    fn whitespace_shorthand_remains_unknown_without_trim() {
        let def = property_defs::get(properties::PropertyId::WhiteSpace);
        assert!(def.inherited);
        assert_eq!(def.longhands, &[
            properties::PropertyId::WhiteSpaceCollapse,
            properties::PropertyId::TextWrapMode,
        ]);
        for value in ["normal", "nowrap", "pre", "pre-wrap", "pre-line", "break-spaces", "preserve-breaks nowrap", "preserve-spaces", "preserve-spaces nowrap"] {
            let mut style = ComputedStyle::default();
            assert!(super::super::supports::declaration_value(def.id, value));
            super::super::apply_property(&mut style, "white-space", value);
            assert_eq!(query("white-space", &style), None);
            let mut inherited = ComputedStyle::default();
            (def.copy)(&mut inherited, &style);
            assert_eq!(inherited.text.white_space, style.text.white_space);
            assert_eq!(query("white-space", &inherited), None);
            super::super::apply::reset_to_initial(&mut inherited, def.id);
            assert_eq!(query("white-space", &inherited), None);
        }
        assert_eq!(properties::resolve("white-space-trim"), properties::PropertyId::Unknown);
        assert_eq!(query("white-space-trim", &ComputedStyle::default()), None);
    }

    #[test]
    fn whitespace_independent_axes_are_typed_boolean_evidence() {
        use crate::types::{TextWrapStyle, WhiteSpace};
        let mut style = ComputedStyle::default();
        for property in ["white-space-collapse", "text-wrap-mode", "text-wrap-style", "text-wrap"] {
            assert_eq!(query(property, &style), Some(false));
        }
        super::super::apply_property(&mut style, "white-space", "pre");
        assert_eq!(style.text.text_wrap_style, TextWrapStyle::Auto);
        assert_eq!(query("text-wrap", &style), Some(true));
        assert_eq!(query("white-space-collapse", &style), Some(true));
        assert_eq!(query("text-wrap-mode", &style), Some(true));
        super::super::apply_property(&mut style, "text-wrap", "nowrap");
        super::super::apply_property(&mut style, "text-wrap", "wrap");
        assert_eq!(style.text.white_space, WhiteSpace::PreWrap);
        assert_eq!(style.text.text_wrap_style, TextWrapStyle::Auto);
        assert_eq!(query("text-wrap", &style), Some(false));
        assert_eq!(query("white-space", &style), None);

        super::super::apply_property(&mut style, "text-wrap", "balance nowrap");
        assert_eq!(query("text-wrap-style", &style), Some(true));
        super::super::apply::reset_to_initial(&mut style, properties::PropertyId::TextWrap);
        assert_eq!(style.text.text_wrap_style, TextWrapStyle::Auto);
        assert_eq!(style.text.white_space, WhiteSpace::PreWrap);
        assert_eq!(query("white-space", &style), None);
        assert_eq!(query("text-wrap", &style), Some(false));
    }

    #[test]
    fn preserve_spaces_boolean_copy_and_reset_keep_axes_independent() {
        use crate::types::{TextWrapMode, TextWrapStyle, WhiteSpaceCollapse};
        let id = properties::PropertyId::WhiteSpaceCollapse;
        let def = property_defs::get(id);
        assert!(def.inherited);
        assert!(def.longhands.is_empty());
        let mut parent = ComputedStyle::default();
        super::super::apply_property(&mut parent, "white-space-collapse", "preserve-spaces");
        assert_eq!(parent.text.white_space.collapse, WhiteSpaceCollapse::PreserveSpaces);
        assert_eq!(query("white-space-collapse", &parent), Some(true));
        assert_eq!(query("text-wrap", &parent), Some(false));
        assert_eq!(query("white-space", &parent), None);
        assert_eq!(computed_property_value(&parent, "white-space", context()).as_deref(), Some("preserve-spaces"));
        let mut child = ComputedStyle::default();
        super::super::apply_property(&mut child, "text-wrap", "nowrap balance");
        (def.copy)(&mut child, &parent);
        assert_eq!(child.text.white_space.collapse, WhiteSpaceCollapse::PreserveSpaces);
        assert_eq!(child.text.white_space.wrap_mode, TextWrapMode::Nowrap);
        assert_eq!(child.text.text_wrap_style, TextWrapStyle::Balance);
        assert_eq!(query("white-space-collapse", &child), Some(true));
        assert_eq!(computed_property_value(&child, "white-space", context()).as_deref(), Some("preserve-spaces nowrap"));
        super::super::apply::reset_to_initial(&mut child, id);
        assert_eq!(query("white-space-collapse", &child), Some(false));
        assert_eq!(query("text-wrap-mode", &child), Some(true));
        assert_eq!(query("text-wrap-style", &child), Some(true));
        assert_eq!(child.text.white_space.wrap_mode, TextWrapMode::Nowrap);
        assert_eq!(child.text.text_wrap_style, TextWrapStyle::Balance);
        assert_eq!(parent.text.white_space.collapse, WhiteSpaceCollapse::PreserveSpaces);
    }

    #[test]
    fn column_fill_boolean_preserves_three_computed_keywords() {
        for (value, expected) in [("balance", false), ("auto", true), ("balance-all", true)] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "column-fill", value);
            assert_eq!(query("column-fill", &style), Some(expected), "{value}");
            assert_eq!(computed_property_value(&style, "column-fill", context()).as_deref(), Some(value));
        }
    }

    #[test]
    fn text_break_boolean_queries_preserve_every_keyword_and_alias() {
        for (property, initial, values) in [
            ("hyphens", "manual", &["none", "manual", "auto"][..]),
            ("word-break", "normal", &["normal", "break-all", "keep-all", "break-word"][..]),
            ("overflow-wrap", "normal", &["normal", "break-word", "anywhere"][..]),
            ("word-wrap", "normal", &["normal", "break-word", "anywhere"][..]),
        ] {
            for value in values {
                let mut style = ComputedStyle::default();
                assert_eq!(query(property, &style), Some(false), "initial {property}");
                super::super::apply_property(&mut style, property, value);
                assert_eq!(query(property, &style), Some(*value != initial), "{property}: {value}");
                assert_eq!(computed_property_value(&style, property, context()).as_deref(), Some(*value));
                super::super::apply_property(&mut style, property, "invalid-keyword");
                assert_eq!(query(property, &style), Some(*value != initial), "invalid later {property}");
                if property.ends_with("wrap") {
                    assert_eq!(query("word-wrap", &style), query("overflow-wrap", &style));
                }
            }
        }
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "word-wrap", "anywhere");
        for property in ["WORD-WRAP", r"overflow-\77 rap", "/**/word-wrap/**/"] {
            assert_eq!(query(property, &style), Some(true), "{property}");
        }
    }

    #[test]
    fn initial_and_changed_longhands_across_property_families() {
        for (name, value) in [
            ("display", "block"),
            ("position", "relative"),
            ("opacity", ".5"),
            ("width", "20px"),
            ("height", "25%"),
            ("margin-left", "2em"),
            ("padding-top", "3px"),
            ("overflow-x", "hidden"),
            ("direction", "rtl"),
            ("writing-mode", "vertical-rl"),
            ("text-transform", "uppercase"),
            ("font-family", "serif"),
            ("font-size", "20px"),
            ("flex-grow", "2"),
            ("column-count", "2"),
            ("column-gap", "0px"),
            ("text-decoration-line", "underline"),
            ("border-image-slice", "50%"),
            ("grid-auto-flow", "column"),
            ("scroll-padding-left", "0px"),
            ("outline-offset", "2px"),
        ] {
            let mut style = ComputedStyle::default();
            assert_eq!(query(name, &style), Some(false), "initial {name}");
            super::super::apply_property(&mut style, name, value);
            assert_eq!(query(name, &style), Some(true), "{name}: {value}");
        }
    }

    #[test]
    fn exact_identifier_tokens_decode_escapes_and_fold_ordinary_names() {
        let style = ComputedStyle::default();
        for name in ["width", "WIDTH", r"w\69 dth", "/**/width/**/"] {
            assert_eq!(query(name, &style), Some(false), "{name}");
        }
        for name in [
            "",
            "unknown-property",
            "--width",
            "width height",
            "width:",
            "width()",
            "width;",
            "1width",
            "wid/**/th",
            "'width'",
            "width !important",
        ] {
            assert_eq!(query(name, &style), None, "{name}");
        }
    }

    #[test]
    fn shorthands_compare_all_leaves_including_border_reset_only_leaves() {
        for (name, leaf, value) in [
            ("margin", "margin-right", "1px"),
            ("padding", "padding-bottom", "1px"),
            ("flex", "flex-grow", "1"),
            ("gap", "column-gap", "0px"),
            ("border", "border-image-source", "url(edge.png)"),
            ("border", "border-image-slice", "40%"),
            ("border", "border-image-width", "2"),
            ("border", "border-image-outset", "1"),
            ("border", "border-image-repeat", "round"),
            ("border-image", "border-image-width", "2"),
            ("text-decoration", "text-decoration-style", "dotted"),
            ("grid-template", "grid-template-rows", "20px"),
        ] {
            let mut style = ComputedStyle::default();
            assert_eq!(query(name, &style), Some(false), "initial {name}");
            super::super::apply_property(&mut style, leaf, value);
            assert_eq!(query(name, &style), Some(true), "{name} via {leaf}");
        }
    }

    #[test]
    fn unavailable_shorthand_leaf_is_not_hidden_by_changed_sibling() {
        let mut style = ComputedStyle::default();
        style.spacing.margin_top = CssLength::Px(10.0);
        style.spacing.margin_left = CssLength::Cqw(2.0);
        assert_eq!(query("margin-top", &style), Some(true));
        assert_eq!(query("margin-left", &style), None);
        assert_eq!(query("margin", &style), None);
        style.spacing.margin_top = CssLength::Cqw(2.0);
        style.spacing.margin_left = CssLength::Px(10.0);
        assert_eq!(query("margin", &style), None);
        style.font.font_family = "serif".into();
        assert_eq!(query("font", &style), None);
    }

    #[test]
    fn currentcolor_initial_baselines_use_actual_inherited_color() {
        let mut style = ComputedStyle::default();
        style.text.color = crate::types::Color::rgb(30, 70, 110);
        for name in [
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
            "column-rule-color",
            "text-decoration-color",
        ] {
            super::super::apply_property(&mut style, name, "currentcolor");
        }
        super::super::finalize_current_color(&mut style);
        assert_eq!(query("color", &style), Some(true));
        for name in ["border-color", "column-rule-color", "text-decoration-color"] {
            assert_eq!(query(name, &style), Some(false), "{name}");
        }
        super::super::apply_property(&mut style, "border-left-color", "black");
        assert_eq!(query("border-color", &style), Some(true));
        assert_eq!(query("border", &style), Some(true));
        super::super::apply_property(&mut style, "text-decoration-color", "black");
        assert_eq!(query("text-decoration-color", &style), Some(true));
    }

    #[test]
    fn concrete_color_equal_to_currentcolor_is_still_noninitial() {
        for property in ["border-top-color", "column-rule-color", "text-decoration-color"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "color", "red");
            super::super::apply_property(&mut style, property, "currentcolor");
            super::super::finalize_current_color(&mut style);
            assert_eq!(query(property, &style), Some(false), "keyword {property}");
            super::super::apply_property(&mut style, property, "red");
            super::super::finalize_current_color(&mut style);
            assert_eq!(query(property, &style), Some(true), "concrete {property}");
        }
    }

    #[test]
    fn canvastext_uses_actual_scheme_and_restores_ambient_scope() {
        let mut style = ComputedStyle::default();
        style.text.color_scheme = "dark".into();
        style.text.color = crate::types::Color::WHITE;
        let _light = super::super::value_parse::enter_color_scheme("light", true);
        assert_eq!(query("color", &style), Some(false));
        assert_eq!(
            super::super::value_parse::color_scheme_context(),
            Some(false)
        );
        style.text.color = crate::types::Color::BLACK;
        assert_eq!(query("color", &style), Some(true));
        style.text.color_scheme = "light".into();
        assert_eq!(query("color", &style), Some(false));
    }

    #[test]
    fn overflow_compared_with_initial_visible_not_recomputed_auto() {
        let mut style = ComputedStyle::default();
        style.box_.overflow_x = crate::types::Overflow::Hidden;
        super::super::overflow_clip::finalize_overflow_axes(&mut style);
        assert_eq!(style.box_.overflow_y, crate::types::Overflow::Auto);
        assert_eq!(query("overflow-y", &style), Some(true));
        assert_eq!(query("overflow", &style), Some(true));
        style.box_.overflow_x = crate::types::Overflow::Clip;
        style.box_.overflow_y = crate::types::Overflow::Visible;
        super::super::overflow_clip::finalize_overflow_axes(&mut style);
        assert_eq!(query("overflow-y", &style), Some(false));
    }

    #[test]
    fn widths_compute_initial_medium_in_the_actual_style_context() {
        let mut style = ComputedStyle::default();
        for border_style in [BorderStyle::None, BorderStyle::Hidden, BorderStyle::Solid] {
            style.border.border_top_style = border_style;
            style.border.border_top_width = super::super::apply::initial_border_width();
            assert_eq!(query("border-top-width", &style), Some(false));
            style.border.border_top_width = CssLength::Px(9.0);
            assert_eq!(
                query("border-top-width", &style),
                Some(border_style == BorderStyle::Solid)
            );
        }
        style.layout.column_rule_style = BorderStyle::Solid;
        style.layout.column_rule_width = super::super::apply::initial_border_width();
        assert_eq!(query("column-rule-width", &style), Some(false));
        style.layout.column_rule_width = CssLength::Px(0.0);
        assert_eq!(query("column-rule-width", &style), Some(true));
    }

    #[test]
    fn unavailable_and_lossy_readers_are_unknown_even_when_serializable() {
        let mut style = ComputedStyle::default();
        for name in [
            "font",
            "font-weight",
            "outline",
            "outline-width",
            "outline-style",
            "outline-color",
            "letter-spacing",
            "cursor",
            "user-select",
            "perspective",
            "filter",
            "justify-items",
            "fill",
            "mask",
            "not-a-property",
        ] {
            assert_eq!(query(name, &style), None, "{name}");
        }
        super::super::apply_property(&mut style, "outline", "auto");
        assert!(computed_property_value(&style, "outline-style", context()).is_some());
        assert_eq!(query("outline-style", &style), None);
        assert_eq!(query("outline-width", &style), None);
        style.font.line_height = CssLength::Em(1.5);
        assert_eq!(query("line-height", &style), None);
        style.font.font_size = CssLength::Percent(120.0);
        assert_eq!(query("font-size", &style), None);
        // The computed transform is its function list (css-transforms-1
        // §computed value; no box is needed), so the reader is complete.
        style.effects.transform = "translateX(20px)".into();
        assert_eq!(query("transform", &style), Some(true));
    }

    #[test]
    fn logical_names_follow_actual_writing_mode_and_direction() {
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "writing-mode", "vertical-rl");
        style.spacing.margin_top = CssLength::Px(4.0);
        assert_eq!(query("margin-inline-start", &style), Some(true));
        assert_eq!(query("margin-block-start", &style), Some(false));
        super::super::apply_property(&mut style, "direction", "rtl");
        assert_eq!(query("margin-inline-start", &style), Some(false));
        assert_eq!(query("margin-inline-end", &style), Some(true));
    }

    #[test]
    fn ua_and_inherited_values_compare_against_css_initial_not_cascade_origin() {
        let doc = crate::tests::harness::parse_and_layout(
            "<!doctype html><style>#parent{color:red}span{border-color:currentcolor}</style>\
             <div id=parent><div id=block></div><span id=inline></span></div>",
            800.0,
        );
        let block = doc
            .get_computed_style(doc.get_element_by_id("block").unwrap())
            .unwrap();
        let inline = doc
            .get_computed_style(doc.get_element_by_id("inline").unwrap())
            .unwrap();
        assert_eq!(query("display", block), Some(true));
        assert_eq!(query("display", inline), Some(false));
        assert_eq!(query("color", inline), Some(true));
        assert_eq!(query("border-color", inline), Some(false));
    }

    #[test]
    fn list_style_uses_css_initial_disc_and_preserves_explicit_none() {
        let mut style = ComputedStyle::default();
        assert_eq!(query("list-style-type", &style), Some(false));
        super::super::apply_property(&mut style, "list-style-type", "none");
        assert_eq!(query("list-style-type", &style), Some(true));
        super::super::apply_property(&mut style, "list-style-type", "disc");
        assert_eq!(query("list-style-type", &style), Some(false));
        assert_eq!(query("list-style", &style), Some(false));
    }

    #[test]
    fn explicit_css_initials_do_not_assume_renderer_defaults() {
        let mut style = ComputedStyle::default();
        assert_eq!(query("background-position", &style), Some(false));
        super::super::apply_property(&mut style, "background-position", "0% 0%");
        assert_eq!(query("background-position", &style), Some(false));
        super::super::apply_property(&mut style, "background-position", "0px 0px");
        assert_eq!(query("background-position", &style), Some(true));

        // Column rule style affects used width, not its computed value.
        style.layout.column_rule_style = BorderStyle::Solid;
        assert_eq!(query("column-rule-width", &style), Some(false));
        style.layout.column_rule_width = super::super::apply::initial_border_width();
        assert_eq!(query("column-rule-width", &style), Some(false));
        for border_style in [BorderStyle::None, BorderStyle::Hidden] {
            style.layout.column_rule_style = border_style;
            style.layout.column_rule_width = CssLength::Px(9.0);
            assert_eq!(query("column-rule-width", &style), Some(true));
        }

        for (name, value) in [
            ("display", "inline"),
            ("font-family", "sans-serif"),
            ("font-size", "16px"),
            ("align-items", "normal"),
            ("align-content", "normal"),
            ("justify-content", "normal"),
            ("row-gap", "normal"),
            ("column-gap", "normal"),
            ("text-decoration-thickness", "auto"),
            ("background-size", "auto auto"),
            ("background-repeat", "repeat"),
            ("background-attachment", "scroll"),
            ("background-origin", "padding-box"),
            ("background-clip", "border-box"),
        ] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, name, value);
            assert_eq!(
                query(name, &style),
                Some(false),
                "explicit initial {name}: {value}"
            );
        }
    }

    #[test]
    fn measured_units_are_unavailable_through_direct_and_shorthand_readers() {
        for value in [
            "1ch",
            "2ex",
            "1rch",
            "calc(1ch + 2px)",
            "min(1ex, 5px)",
            "clamp(1px, 1ch, 9px)",
        ] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "padding-left", value);
            style.spacing.padding_top = CssLength::Px(5.0);
            assert_eq!(query("padding-left", &style), None, "{value}");
            assert_eq!(query("padding", &style), None, "{value}");
            super::super::apply_property(&mut style, "border-image-width", value);
            assert_eq!(query("border-image-width", &style), None, "{value}");
            assert_eq!(query("border", &style), None, "{value}");
            style.layout.column_width = super::super::parse_length(value);
            assert_eq!(query("column-width", &style), None, "{value}");
        }
        for value in ["1em", "1rem"] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, "padding-left", value);
            assert_eq!(query("padding-left", &style), Some(true), "{value}");
        }
    }
}
