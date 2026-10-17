//! Registered custom-property metadata, separate from selector rules.

use std::collections::HashMap;
use super::media_query::MediaConditions;
use crate::types::{CssLength, Color, QueryContainerSizes, ViewportAxes};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
enum SyntaxType {
    Length, LengthPercentage, Percentage, Number, Integer, Angle, Time, Resolution,
    Color, String, Ident, Literal(String), TransformFunction, TransformList, Image, Url,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Multiplier { Single, Space, Comma }

#[derive(Clone, Debug, PartialEq)]
struct SyntaxComponent { ty: SyntaxType, multiplier: Multiplier }

#[derive(Clone, Copy)]
pub(super) struct RegisteredValueContext {
    pub font: f32,
    pub root_font: f32,
    pub width: f32,
    pub height: f32,
    pub query: QueryContainerSizes,
    pub axes: ViewportAxes,
    pub color: Color,
}

impl Default for RegisteredValueContext {
    fn default() -> Self {
        Self { font: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX,
            root_font: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX, width: 0.0, height: 0.0,
            query: QueryContainerSizes::default(), axes: ViewportAxes::Horizontal, color: Color::BLACK }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyRegistration {
    pub name: String,
    pub syntax: String,
    pub inherits: bool,
    pub initial_value: Option<String>,
    pub media_condition: MediaConditions,
    components: Arc<[SyntaxComponent]>,
    initial_program: Option<Arc<InitialValueProgram>>,
}

#[derive(Clone, Debug, PartialEq)]
struct InitialValueProgram {
    source: String,
    parts: Vec<InitialValuePart>,
    viewport_axes: u8,
}

#[derive(Clone, Debug, PartialEq)]
enum InitialValuePart { Text(String), Length(CssLength) }

impl InitialValueProgram {
    fn evaluate(&self, context: RegisteredValueContext) -> String {
        use std::fmt::Write;
        let mut value = String::with_capacity(self.source.len() + self.parts.len() * 8);
        for part in &self.parts {
            match part {
                InitialValuePart::Text(text) => value.push_str(text),
                InitialValuePart::Length(length) if !length.has_percentage() => {
                    let resolved = length.resolve_query_vp_in(context.font, 0.0, context.root_font,
                        context.width, context.height, context.query, context.axes);
                    let _ = write!(value, "{resolved}px");
                }
                InitialValuePart::Length(length) => value.push_str(&compute_length(length, context)),
            }
        }
        value
    }
}

pub(crate) fn parse_universal_registration(
    name: &str,
    block: &str,
    media: &MediaConditions,
) -> Option<PropertyRegistration> {
    let mut chars = name.trim().chars().peekable();
    if !super::parser::starts_css_ident(&chars) { return None; }
    let name = super::parser::read_ident(&mut chars);
    if !name.starts_with("--") || name == "--" || chars.next().is_some() { return None; }
    let (descriptors, _) = super::parse_declarations_important(block);
    let syntax = super::syntax::split_component_tokens(descriptors.get("syntax")?);
    let [syntax] = syntax.as_slice() else { return None; };
    let (syntax_value, consumed) = super::syntax::string_token(syntax)?;
    if consumed != syntax.len() { return None; }
    let syntax_value = syntax_value.trim_matches([' ', '\t', '\n', '\r', '\x0c']);
    let components = parse_syntax(syntax_value)?;
    let inherits = super::syntax::keyword_token(descriptors.get("inherits")?)?;
    let inherits = if inherits.eq_ignore_ascii_case("true") {
        true
    } else if inherits.eq_ignore_ascii_case("false") {
        false
    } else {
        return None;
    };
    let initial_value = descriptors.get("initial-value").cloned();
    let mut registration = PropertyRegistration {
        name,
        syntax: syntax_value.into(),
        inherits,
        initial_value,
        media_condition: media.clone(),
        components: components.into(),
        initial_program: None,
    };
    if syntax_value != "*" {
        let initial = registration.initial_value.as_deref()?;
        if !registration.independent(initial) { return None; }
        let computed = registration.compute(initial, RegisteredValueContext::default())?;
        let viewport_axes = super::stylesheet::viewport_value_axes(initial);
        let parts = if viewport_axes == 0 { Vec::new() }
            else { registration.compile_initial(initial)? };
        let source = if viewport_axes == 0 { computed } else { initial.to_owned() };
        registration.initial_program = Some(Arc::new(InitialValueProgram {
            source: source.clone(), parts, viewport_axes,
        }));
        registration.initial_value = Some(source);
    }
    Some(registration)
}

impl PropertyRegistration {
    pub(super) fn initial_viewport_axes(&self) -> u8 {
        let Some(source) = self.initial_value.as_deref() else { return 0; };
        if self.syntax == "*" { return super::stylesheet::viewport_value_axes(source); }
        self.initial_program.as_ref().filter(|program| program.source == source)
            .map_or_else(|| super::stylesheet::viewport_value_axes(source), |program| program.viewport_axes)
    }

    pub(super) fn computed_initial(&self, context: RegisteredValueContext) -> Option<String> {
        let source = self.initial_value.as_deref()?;
        if let Some(program) = self.initial_program.as_ref().filter(|program| program.source == source) {
            return Some(if program.viewport_axes == 0 { source.to_owned() } else { program.evaluate(context) });
        }
        // Public registration metadata can be replaced in place. Never reuse
        // a compiled initial whose exact source no longer matches.
        self.compute(source, context)
    }

    fn compile_initial(&self, source: &str) -> Option<Vec<InitialValuePart>> {
        for component in self.components.iter() {
            let parts = match component.multiplier {
                Multiplier::Single => vec![source.trim()],
                Multiplier::Space => super::syntax::split_component_values(source),
                Multiplier::Comma => super::value_parse::split_top_level_commas(source),
            };
            if parts.is_empty() { continue; }
            let mut program = Vec::new();
            let mut valid = true;
            for (index, part) in parts.iter().enumerate() {
                let Some(computed) = compute_atom(&component.ty, part.trim(), RegisteredValueContext::default())
                    else { valid = false; break; };
                if index != 0 {
                    program.push(InitialValuePart::Text(if component.multiplier == Multiplier::Comma {
                        ", ".into()
                    } else { " ".into() }));
                }
                match &component.ty {
                    SyntaxType::Length | SyntaxType::LengthPercentage => {
                        program.push(InitialValuePart::Length(parse_registered_length(part.trim())?));
                    }
                    SyntaxType::Image | SyntaxType::TransformFunction | SyntaxType::TransformList => {
                        let mut end = 0;
                        for token in super::syntax::numeric_components(part) {
                            program.push(InitialValuePart::Text(part[end..token.range.start].to_owned()));
                            let literal = &part[token.range.clone()];
                            if !token.unit.is_empty() && token.unit != "%"
                                && let Some(length) = parse_registered_length(literal) {
                                program.push(InitialValuePart::Length(length));
                            } else {
                                program.push(InitialValuePart::Text(compute_dimensions(literal,
                                    RegisteredValueContext::default())));
                            }
                            end = token.range.end;
                        }
                        program.push(InitialValuePart::Text(part[end..].to_owned()));
                    }
                    _ => program.push(InitialValuePart::Text(computed)),
                }
            }
            if valid { return Some(program); }
        }
        None
    }

    pub(super) fn compute(&self, value: &str, context: RegisteredValueContext) -> Option<String> {
        if self.syntax == "*" { return Some(value.to_string()); }
        for component in self.components.iter() {
            let parts = match component.multiplier {
                Multiplier::Single => vec![value.trim()],
                Multiplier::Space => super::syntax::split_component_values(value),
                Multiplier::Comma => super::value_parse::split_top_level_commas(value),
            };
            if parts.is_empty() { continue; }
            if let Some(values) = parts.iter().map(|part| compute_atom(&component.ty, part.trim(), context))
                .collect::<Option<Vec<_>>>() {
                return Some(values.join(if component.multiplier == Multiplier::Comma { ", " } else { " " }));
            }
        }
        None
    }

    fn independent(&self, value: &str) -> bool {
        if contains_context(value) { return false; }
        super::syntax::numeric_components(value).iter().all(|token| {
            let source = &value[token.range.clone()];
            parse_registered_length(source).is_none_or(|length| independent_length(&length))
        })
    }
}

fn parse_syntax(source: &str) -> Option<Vec<SyntaxComponent>> {
    if source == "*" { return Some(Vec::new()); }
    let mut rest = source;
    let mut components = Vec::new();
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n', '\x0c']);
        let ty;
        if let Some(after) = rest.strip_prefix('<') {
            let end = after.find('>')?;
            ty = match &after[..end] {
                "length" => SyntaxType::Length, "length-percentage" => SyntaxType::LengthPercentage,
                "percentage" => SyntaxType::Percentage, "number" => SyntaxType::Number,
                "integer" => SyntaxType::Integer, "angle" => SyntaxType::Angle,
                "time" => SyntaxType::Time, "resolution" => SyntaxType::Resolution,
                "color" => SyntaxType::Color, "string" => SyntaxType::String,
                "custom-ident" => SyntaxType::Ident, "transform-function" => SyntaxType::TransformFunction,
                "transform-list" => SyntaxType::TransformList, "image" => SyntaxType::Image,
                "url" => SyntaxType::Url, _ => return None,
            };
            rest = &after[end + 1..];
        } else {
            let (name, end, function) = super::syntax::name_token(rest)?;
            if function || !custom_ident(&name) { return None; }
            ty = SyntaxType::Literal(name.into_owned());
            rest = &rest[end..];
        }
        let multiplier = match rest.as_bytes().first() {
            Some(b'+') => Multiplier::Space, Some(b'#') => Multiplier::Comma,
            _ => Multiplier::Single,
        };
        if multiplier != Multiplier::Single {
            if ty == SyntaxType::TransformList { return None; }
            rest = &rest[1..];
        }
        components.push(SyntaxComponent { ty, multiplier });
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n', '\x0c']);
        if rest.is_empty() { return Some(components); }
        rest = rest.strip_prefix('|')?;
    }
}

fn custom_ident(value: &str) -> bool {
    !["initial", "inherit", "unset", "revert", "revert-layer", "default"]
        .iter().any(|keyword| value.eq_ignore_ascii_case(keyword))
}

fn contains_context(value: &str) -> bool {
    ["var", "env", "attr", "light-dark"].iter().any(|name| super::syntax::find_function(value, name).is_some())
        || super::syntax::contains_identifier(value, &["currentcolor", "canvas", "canvastext", "linktext",
            "visitedtext", "activetext", "buttonface", "buttontext", "field", "fieldtext", "highlight", "highlighttext"])
}

fn compute_atom(ty: &SyntaxType, value: &str, context: RegisteredValueContext) -> Option<String> {
    use SyntaxType::*;
    let number = |value: f32, unit: &str| value.is_finite().then(|| format!("{value}{unit}"));
    match ty {
        Length | LengthPercentage => {
            let length = parse_registered_length(value)?;
            if *ty == Length && length.has_percentage() { return None; }
            Some(compute_length(&length, context))
        }
        Percentage => number(super::calc::parse_css_percentage(value)?, "%"),
        Number => number(super::calc::parse_css_number(value)?, ""),
        Integer => Some(super::calc::parse_css_integer(value)?.to_string()),
        Angle => number(super::calc::parse_css_angle_deg(value)?, "deg"),
        Time => {
            if let Some(value) = super::calc::parse_math_time_ms(value) { return number(value / 1000.0, "s"); }
            let (value, unit) = super::syntax::number_and_unit(value)?;
            if unit.eq_ignore_ascii_case("s") { number(value, "s") }
            else if unit.eq_ignore_ascii_case("ms") { number(value / 1000.0, "s") } else { None }
        }
        Resolution => number(super::calc::parse_css_resolution_dppx(value)?, "dppx"),
        Color => {
            let color = if super::syntax::keyword_eq(value, "currentcolor") { context.color }
                else { super::value_parse::parse_color(value)? };
            Some(format!("rgba({}, {}, {}, {})", color.r, color.g, color.b, color.a as f32 / 255.0))
        }
        String => {
            let (_, end) = super::syntax::string_token(value)?;
            (end == value.len()).then(|| value.to_string())
        }
        Ident | Literal(_) => {
            let name = super::syntax::keyword_token(value)?;
            if !custom_ident(&name) { return None; }
            if let Literal(expected) = ty { if name != expected.as_str() { return None; } }
            Some(value.to_string())
        }
        Url => {
            let (_, end) = super::apply::parse_url_function(value)?;
            (end == value.len()).then(|| value.to_string())
        }
        Image => {
            if super::syntax::keyword_eq(value, "none")
                || super::value_parse::split_top_level_commas(value).len() != 1
                || !super::property_defs::background_image_is_valid(value) { return None; }
            Some(compute_dimensions(value, context))
        }
        TransformFunction | TransformList => {
            if super::syntax::keyword_eq(value, "none") { return None; }
            let transform = super::transform_parse::parse_css_transform_checked(value)?;
            if *ty == TransformFunction && super::syntax::split_component_tokens(value).len() != 1 { return None; }
            if transform.ops.is_empty() { return None; }
            Some(compute_dimensions(value, context))
        }
    }
}

fn compute_dimensions(source: &str, context: RegisteredValueContext) -> String {
    let mut result = String::new();
    let mut end = 0;
    for token in super::syntax::numeric_components(source) {
        result.push_str(&source[end..token.range.start]);
        let original = &source[token.range.clone()];
        if !token.unit.is_empty() && token.unit != "%" {
            if let Some(length) = parse_registered_length(original) {
                result.push_str(&compute_length(&length, context));
            } else if let Some(angle) = super::calc::parse_css_angle_deg(original) {
                result.push_str(&format!("{angle}deg"));
            } else { result.push_str(original); }
        } else { result.push_str(original); }
        end = token.range.end;
    }
    result.push_str(&source[end..]);
    result
}

fn compute_length(value: &CssLength, context: RegisteredValueContext) -> String {
    let resolve = |value: &CssLength| value.resolve_query_vp_in(
        context.font, 0.0, context.root_font, context.width, context.height, context.query, context.axes);
    match value {
        CssLength::Percent(value) => format!("{value}%"),
        CssLength::Calc(terms) if terms[0] != 0.0 => {
            let absolute = resolve(value);
            format!("calc({}% {} {}px)", terms[0], if absolute < 0.0 { "-" } else { "+" }, absolute.abs())
        }
        CssLength::CalcExpr(node) if value.has_percentage() => format!("calc({})",
            super::calc::serialize_calculation(node, &|length| compute_length(length, context))),
        CssLength::Min(args) | CssLength::Max(args) if value.has_percentage() => format!("{}({})",
            if matches!(value, CssLength::Min(_)) { "min" } else { "max" },
            args.iter().map(|value| compute_length(value, context)).collect::<Vec<_>>().join(", ")),
        CssLength::Clamp(args) if value.has_percentage() => format!("clamp({})",
            args.iter().map(|value| compute_length(value, context)).collect::<Vec<_>>().join(", ")),
        _ => format!("{}px", resolve(value)),
    }
}

fn parse_registered_length(value: &str) -> Option<crate::types::CssLength> {
    let value = super::value_parse::parse_box_length(
        value, super::value_parse::BoxLengthGrammar::Offset)?;
    (!value.is_auto()).then_some(value)
}

fn independent_length(value: &crate::types::CssLength) -> bool {
    use crate::types::CssLength;
    match value {
        CssLength::Px(_) | CssLength::Percent(_) | CssLength::Zero
        | CssLength::Vw(_) | CssLength::Vh(_) | CssLength::Vmin(_) | CssLength::Vmax(_) => true,
        CssLength::Calc(terms) => terms[2] == 0.0 && terms[3] == 0.0,
        CssLength::CalcExpr(node) => independent_calculation(node),
        CssLength::Min(args) | CssLength::Max(args) => args.iter().all(independent_length),
        CssLength::Clamp(args) => args.iter().all(independent_length),
        _ => false,
    }
}

fn independent_calculation(node: &crate::types::CalcNode) -> bool {
    use crate::types::CalcNode;
    match node {
        CalcNode::Value(value) => independent_length(value),
        CalcNode::Scalar(_, _) => true,
        CalcNode::Add(a, b) | CalcNode::Sub(a, b) | CalcNode::Product(a, b)
        | CalcNode::Quotient(a, b) => independent_calculation(a) && independent_calculation(b),
        CalcNode::Mul(a, _) | CalcNode::Div(a, _) => independent_calculation(a),
        CalcNode::Function(_, args) => args.iter().all(independent_calculation),
    }
}

#[cfg(test)]
pub(crate) fn initialize_registered_scope(
    inherited: &HashMap<String, String>,
    registrations: &HashMap<String, PropertyRegistration>,
) -> Option<HashMap<String, String>> {
    initialize_registered_scope_with_context(inherited, registrations, RegisteredValueContext::default())
}

pub(crate) fn initialize_registered_scope_with_context(
    inherited: &HashMap<String, String>,
    registrations: &HashMap<String, PropertyRegistration>,
    context: RegisteredValueContext,
) -> Option<HashMap<String, String>> {
    let mut scope = None;
    for (name, registration) in registrations {
        let current = inherited.get(name);
        let computed;
        let expected = if registration.inherits && current.is_some() {
            current
        } else {
            computed = registration.computed_initial(context);
            computed.as_ref()
        };
        if current == expected { continue; }
        let values = scope.get_or_insert_with(|| inherited.clone());
        if let Some(value) = expected {
            values.insert(name.clone(), value.clone());
        } else {
            values.remove(name);
        }
    }
    scope
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_initial_programs_reuse_typed_lengths_across_actual_contexts() {
        for (syntax, initial, first, second) in [
            ("<length>", "1vw", "8px", "12px"),
            ("<length>+", "1vw 1vh", "8px 6px", "12px 4px"),
            ("<length>#", "1vw, 1vh", "8px, 6px", "12px, 4px"),
            ("<length-percentage>", "calc(25% + 1vw)", "calc(25% + 8px)", "calc(25% + 12px)"),
            ("<transform-function>", "translateX(1vw)", "translateX(8px)", "translateX(12px)"),
        ] {
            let registration = parse_universal_registration("--vp", &format!(
                "syntax:'{syntax}';inherits:false;initial-value:{initial}"),
                &MediaConditions::default()).unwrap();
            assert_eq!(registration.initial_value.as_deref(), Some(initial));
            let program = registration.initial_program.as_ref().unwrap().clone();
            for (width, height, expected) in [(800.0, 600.0, first),
                (1200.0, 400.0, second), (800.0, 600.0, first)] {
                let context = RegisteredValueContext { width, height, ..Default::default() };
                assert_eq!(registration.computed_initial(context).as_deref(), Some(expected), "{syntax}: {initial}");
                assert!(Arc::ptr_eq(&program, registration.initial_program.as_ref().unwrap()));
            }
        }
    }

    #[test]
    fn viewport_initial_public_source_edits_cannot_reuse_stale_program() {
        let mut registration = parse_universal_registration("--vp",
            "syntax:'<length>';inherits:false;initial-value:1vw", &MediaConditions::default()).unwrap();
        registration.initial_value = Some("2vh".into());
        assert_eq!(registration.initial_viewport_axes(), 2);
        assert_eq!(registration.computed_initial(RegisteredValueContext {
            width:800.0, height:400.0, ..Default::default()
        }).as_deref(), Some("8px"));
        registration.initial_value = Some("invalid".into());
        assert!(registration.computed_initial(RegisteredValueContext::default()).is_none());
    }

    #[test]
    fn typed_registration_syntax_alternatives_and_lists_use_checked_values() {
        for (syntax, initial, valid, invalid) in [
            ("<length> | auto", "1px", "auto", "10%"),
            ("<length> | <percentage>", "1px", "25%", "calc(1px + 25%)"),
            ("<length-percentage>", "1px", "calc(1px + 25%)", "auto"),
            ("<length>+", "1px 2px", "3px calc(1px + 2px)", "3px, 4px"),
            ("<number>#", "1, 2", "calc(1 + 2), 4", "1 2"),
            ("<color># | <integer>", "red, blue", "3", "red,"),
            ("Big | <custom-ident>", "Big", "Other", "default"),
            ("Big | small", "Big", "small", "big"),
            ("<string>", "'hello'", "\"world\"", "hello"),
        ] {
            let block = format!("syntax: '{syntax}'; inherits: false; initial-value: {initial};");
            let registration = parse_universal_registration("--typed", &block, &MediaConditions::default())
                .unwrap_or_else(|| panic!("valid syntax {syntax}"));
            assert!(registration.compute(valid, RegisteredValueContext::default()).is_some(), "{syntax}: {valid}");
            assert!(registration.compute(invalid, RegisteredValueContext::default()).is_none(), "{syntax}: {invalid}");
        }
        for syntax in ["<length> +", "<length> |", "| <length>", "<length> || <number>",
            "<length> <number>", "<unknown>", "<transform-list>+", "* | red", "<number>##"] {
            let block = format!("syntax:'{syntax}'; inherits:false; initial-value:1px;");
            assert!(parse_universal_registration("--bad", &block, &MediaConditions::default()).is_none(), "{syntax}");
        }
    }

    #[test]
    fn typed_registration_initial_values_require_independent_checked_values() {
        for (syntax, initial, computed) in [
            ("<length>", "1in", "96px"), ("<number>", "calc(2 + 3)", "5"),
            ("<integer>", "calc(2.5)", "3"), ("<angle>", "0.5turn", "180deg"),
            ("<time>", "250ms", "0.25s"), ("<resolution>", "96dpi", "1dppx"),
            ("<length-percentage>", "calc(25% + 2px)", "calc(25% + 2px)"),
        ] {
            let block = format!("syntax:'{syntax}'; inherits:true; initial-value:{initial};");
            let registration = parse_universal_registration("--typed", &block, &MediaConditions::default()).unwrap();
            assert_eq!(registration.initial_value.as_deref(), Some(computed), "{syntax}");
        }
        for (syntax, initial) in [("<length>", "1em"), ("<length>", "1rem"),
            ("<length>", "calc(1px + 1em)"), ("<length>", "var(--other)"),
            ("<number>", "1px"), ("<color>", "currentColor"), ("<length>", "auto")] {
            let block = format!("syntax:'{syntax}'; inherits:false; initial-value:{initial};");
            assert!(parse_universal_registration("--bad", &block, &MediaConditions::default()).is_none(), "{syntax}: {initial}");
        }
        assert!(parse_universal_registration("--bad", "syntax:'<length>'; inherits:false;",
            &MediaConditions::default()).is_none());
    }

    #[test]
    fn universal_registration_decodes_css_descriptor_tokens() {
        for syntax in [r#""*""#, r#"'\2a '"#, r#""\*""#, r#"" \2a \9 ""#] {
            let block = format!(r#"syntax: /* before */ {syntax} /* after */;
                inherits: f\61lse; initial-value: solid;"#);
            let registration = parse_universal_registration(
                r"--ed\67 e", &block, &MediaConditions::default()).unwrap();
            assert_eq!(registration.name, "--edge");
            assert!(!registration.inherits);
            assert_eq!(registration.initial_value.as_deref(), Some("solid"));
            let inherited = HashMap::from([("--edge".into(), "dotted".into())]);
            let registrations = HashMap::from([("--edge".into(), registration)]);
            assert_eq!(initialize_registered_scope(&inherited, &registrations)
                .unwrap()["--edge"], "solid");
        }
    }

    #[test]
    fn universal_registration_rejects_extra_and_wrong_kind_tokens() {
        for syntax in ["*", r#""*" "*""#, r#""*" junk"#, r#""<length>""#,
            r#""\a0 *""#, r#""*#""#, r#""* | red""#] {
            let block = format!("syntax:{syntax}; inherits:false;");
            assert!(parse_universal_registration("--edge", &block,
                &MediaConditions::default()).is_none(), "{syntax}");
        }
        for inherits in ["true false", "false()", "fal/**/se", "'false'"] {
            let block = format!(r#"syntax:"*"; inherits:{inherits};"#);
            assert!(parse_universal_registration("--edge", &block,
                &MediaConditions::default()).is_none(), "{inherits}");
        }
    }
}
