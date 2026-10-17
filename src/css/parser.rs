//! The CSS parser — tokenizing a stylesheet into rules.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Parser ──────────────────────────────────────────────────────────────

/// Parse a full stylesheet text into rules.
pub fn parse_stylesheet(css: &str) -> Option<Vec<CssRule>> {
    let cleaned = strip_css_comments(css);
    parse_stylesheet_cleaned(&cleaned)
}

pub(crate) fn parse_stylesheet_cleaned(css: &str) -> Option<Vec<CssRule>> {
    parse_stylesheet_with_counter_styles_cleaned(css).0
}

pub(crate) fn parse_stylesheet_with_counter_styles_cleaned(
    css: &str,
) -> (Option<Vec<CssRule>>, Vec<CounterStyleRule>) {
    let mut counter_styles = Vec::new();
    let rules = parse_stylesheet_inner(
        css,
        &MediaConditions::default(),
        "",
        &mut counter_styles,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    (rules, counter_styles)
}

pub(crate) fn parse_stylesheet_definitions_in_context_cleaned(
    css: &str,
    groups: &[GroupRule],
) -> (
    Option<Vec<CssRule>>,
    Vec<CounterStyleRule>,
    Vec<super::keyframes::KeyframeRule>,
    Vec<super::PropertyRegistration>,
) {
    let mut counters = Vec::new();
    let mut keyframes = Vec::new();
    let mut registrations = Vec::new();
    if groups.iter().any(|group| !group.enabled()) {
        return (Some(Vec::new()), counters, keyframes, registrations);
    }
    let media = groups.iter().fold(MediaConditions::default(), |media, group| group.media(&media));
    let layer = groups.iter().fold("", |layer, group| group.layer(layer));
    let mut rules = parse_stylesheet_inner(
        css,
        &media,
        layer,
        &mut counters,
        &mut keyframes,
        &mut registrations,
    );
    if let Some(rules) = &mut rules {
        for group in groups.iter().rev() { group.apply_rules(rules); }
    }
    (rules, counters, keyframes, registrations)
}

#[cfg(test)]
pub(crate) fn extract_page_rules_cleaned(css: &str) -> Vec<PageRule> {
    let mut rules = Vec::new();
    for rule in global_rule_blocks(css) {
        append_global_page_rule(&rule, &mut rules);
    }
    rules
}

fn append_global_page_rule(rule: &RuleBlock<'_>, rules: &mut Vec<PageRule>) {
    if !rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("page")) { return; }
    let (declarations, important_declarations, margin_rules) = parse_page_block(rule.body);
    if !declarations.is_empty() || !important_declarations.is_empty() || !margin_rules.is_empty() {
        rules.push(PageRule {
            selector: rule.prelude.to_owned(), declarations, important_declarations, margin_rules,
        });
    }
}

pub(crate) fn extract_font_and_page_rules_cleaned(
    css: &str, faces: &mut Vec<FontFaceDecl>, pages: &mut Vec<PageRule>,
) {
    #[cfg(test)]
    if GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.get()) {
        super::animation::extract_font_faces_cleaned(css, faces);
        pages.extend(extract_page_rules_cleaned(css));
        return;
    }
    for rule in global_rule_blocks(css) {
        super::animation::append_global_font_face(&rule, faces);
        append_global_page_rule(&rule, pages);
    }
}

#[cfg(test)]
thread_local! {
    static GLOBAL_DEFINITIONS_LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Global walks and yielded definition/style blocks.
    static GLOBAL_DEFINITIONS_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
mod global_definitions_fused_tests {
    use super::*;

    fn run<T>(legacy: bool, action: impl FnOnce() -> T) -> (T, [usize; 2]) {
        struct Restore(bool, [usize; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.set(self.0));
                GLOBAL_DEFINITIONS_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(GLOBAL_DEFINITIONS_LEGACY.with(|flag| flag.replace(legacy)),
            GLOBAL_DEFINITIONS_WORK.with(|work| work.replace([0; 2])));
        let result = action();
        (result, GLOBAL_DEFINITIONS_WORK.with(|work| work.get()))
    }

    const SOURCE: &str = r#"@FONT-FACE{font-family:First;src:url(file:///nonexistent-first.woff2);font-weight:400}
        @page :first{size:A4;margin:1cm;@top-left{content:'Page';color:red!important}}
        @media (min-width:300px){@layer theme{@scope (.owner){@container missing (width > 9999px){
            @font-face{font-family:Second;src:url(file:///nonexistent-second.woff2)}@page :left{margin:2cm}
        }}}}
        @supports (unknown-property:no){@font-face{font-family:Absent;src:url(absent.woff2)}@page{margin:99cm}}
        @f\6f nt-face{font-family:Third;src:url(file:///nonexistent-third.woff2)}@p\61 ge :right{margin:3cm}
        @font-face invalid{font-family:Invalid;src:url(invalid.woff2)}@font-face{}@page{}
        .item{color:green;padding:4px}.item::before{content:'Badge ';color:blue}"#;

    fn definitions(source: &str, legacy: bool) -> ((Vec<FontFaceDecl>, Vec<PageRule>), [usize; 2]) {
        run(legacy, || {
            let mut faces = Vec::new();
            let mut pages = Vec::new();
            extract_font_and_page_rules_cleaned(source, &mut faces, &mut pages);
            (faces, pages)
        })
    }

    #[test]
    fn global_definitions_fused_halves_walks_with_exact_qualifiers_and_order() {
        let mut source = String::from(SOURCE);
        for index in 0..512 { source.push_str(&format!(".item-{index}{{color:red;width:17px}}")); }
        let (expected, old_work) = definitions(&source, true);
        let (actual, work) = definitions(&source, false);
        assert_eq!(actual, expected);
        assert_eq!(old_work[0], 2);
        assert_eq!(work[0], 1);
        assert_eq!(old_work[1], work[1] * 2);
        assert!(work[1] > 512);
        assert_eq!(actual.0.iter().map(|face| face.family.as_str()).collect::<Vec<_>>(),
            ["First", "Second", "Third"]);
        assert_eq!(actual.1.iter().map(|page| page.selector.as_str()).collect::<Vec<_>>(),
            [":first", ":left", ":right"]);
        assert_eq!(actual.1[0].margin_rules.len(), 1);
    }

    #[test]
    fn global_definitions_fused_malformed_unicode_and_opaque_blocks_match_two_walks() {
        for source in [
            "", ".item{content:'@font-face{} @page{}'}",
            "@supports(display:grid){@font-face{font-family:Unicode;src:url('caf\u{e9}.woff2')}@page{margin:1cm}}",
            "@media screen{@layer{@page :first{@bottom-right{content:'x;y'}}}}",
            "@font-face bad{font-family:Invalid;src:url(x)}@page{}",
            "@font-face{font-family:Broken;src:url('unterminated",
            "@page{margin:1cm;@top-left{content:'unterminated",
            "@supports(unknown-property:no){@page{margin:9cm}@font-face{src:url(x)}}",
            "@container unknown(width>1px){@scope (.missing){@page{margin:1cm}}}",
        ] {
            assert_eq!(definitions(source, false).0, definitions(source, true).0, "{source:?}");
        }
    }

    fn signature(sheet: &Stylesheet) -> Vec<String> {
        sheet.rules.iter().map(|rule| format!("{:?}", (
            &rule.selectors, &rule.declarations, &rule.important_declarations,
            rule.specificity, &rule.media_condition, &rule.layer, &rule.scopes,
            &rule.container_condition, &rule.nested_container_conditions, &rule.pseudo_element,
        ))).collect()
    }

    fn sheet(legacy: bool, split: Option<usize>) -> Stylesheet {
        run(legacy, || {
            let mut result = Stylesheet::default();
            if let Some(split) = split {
                let mut buffer = crate::CssStreamBuffer::default();
                for (text, eof) in [(&SOURCE[..split], false), (&SOURCE[split..], true)] {
                    result.append_fragment(buffer.push_batch(text, eof).parse(
                        "https://stream.test/main.css", &MediaConditions::default()));
                }
            } else { result.parse_and_add_with_base(SOURCE, "https://stream.test/main.css"); }
            result
        }).0
    }

    #[test]
    fn global_definitions_fused_streamed_metadata_matches_two_walks_every_split() {
        let whole = sheet(true, None);
        for split in SOURCE.char_indices().map(|(i, _)| i).chain([SOURCE.len()]) {
            let actual = sheet(false, Some(split));
            let expected = sheet(true, Some(split));
            assert_eq!(actual.font_faces, expected.font_faces, "split={split}");
            assert_eq!(actual.page_rules, expected.page_rules, "split={split}");
            assert_eq!(actual.font_faces, whole.font_faces, "split={split}");
            assert_eq!(actual.page_rules, whole.page_rules, "split={split}");
            assert_eq!(signature(&actual), signature(&expected), "split={split}");
            assert_eq!(actual.variables, expected.variables);
            assert_eq!(actual.layer_declarations, expected.layer_declarations);
            assert_eq!(actual.source_count, expected.source_count);
        }
    }

    #[test]
    fn global_definitions_fused_styles_geometry_pixels_match_two_walks_dpr_1_2() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text), (&b.tag, &b.text));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for width in [240.0, 420.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut paint = |legacy, split| run(legacy, || {
                        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
                            "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}</style><body><main class=owner><p class=item>Ready text</p><a class=item href='/next'>Next</a></main>",
                            "about:fused-definitions", |_, _| {});
                        doc.stylesheet.append_fragment(sheet(legacy, split));
                        doc.device_pixel_ratio = scale;
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    }).0;
                    let expected = paint(true, None);
                    for split in [None, Some(1), Some(SOURCE.len() / 2), Some(SOURCE.len())] {
                        let actual = paint(false, split);
                        compare(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "width={width} DPR={scale} tiled={tiled} split={split:?}");
                    }
                }
            }
        }
    }
}

fn parse_page_block(block: &str) -> (Declarations, Declarations, Vec<PageMarginRule>) {
    let (declarations_css, nested) = split_nested_style_rules(block);
    let mut margin_rules = Vec::new();
    for (header, body) in nested {
        let Some((name, end)) = super::syntax::at_keyword(header) else { continue; };
        if header[end..].trim().is_empty() && is_page_margin_at_rule(&name) {
            let (declarations, important_declarations) = parse_declarations_important(body);
            margin_rules.push(PageMarginRule {
                name: name.to_ascii_lowercase(), declarations, important_declarations,
            });
        }
    }

    let (declarations, important_declarations) = parse_declarations_important(&declarations_css);
    (declarations, important_declarations, margin_rules)
}

fn is_page_margin_at_rule(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "top-left-corner"
            | "top-left"
            | "top-center"
            | "top-right"
            | "top-right-corner"
            | "bottom-left-corner"
            | "bottom-left"
            | "bottom-center"
            | "bottom-right"
            | "bottom-right-corner"
            | "left-top"
            | "left-middle"
            | "left-bottom"
            | "right-top"
            | "right-middle"
            | "right-bottom"
    )
}

pub(crate) fn supports_condition_matches(condition: &str) -> bool {
    let stripped = strip_css_comments(condition);
    parse_and_eval_supports_condition(stripped.trim()).unwrap_or(false)
}

enum SupportsLogicalOp<'a> {
    None,
    And(Vec<&'a str>),
    Or(Vec<&'a str>),
}

fn parse_and_eval_supports_condition(cond: &str) -> Option<bool> {
    let cond = cond.trim();
    if cond.is_empty() {
        return None;
    }

    if let Some(end) = keyword_token_end(cond, "not") {
        let rest = cond[end..].trim_start();
        // Mixing 'not' with top-level 'and' or 'or' without parens is invalid syntax
        if matches!(
            scan_supports_operators_outside_parens(rest),
            Ok(SupportsLogicalOp::And(_)) | Ok(SupportsLogicalOp::Or(_))
        ) {
            return None;
        }
        let inner_val = parse_and_eval_supports_in_parens(rest)?;
        return Some(!inner_val);
    }

    match scan_supports_operators_outside_parens(cond) {
        Err(_) => None, // Mixed 'and' and 'or' without parens is a syntax error
        Ok(SupportsLogicalOp::And(parts)) => {
            let mut result = true;
            for part in parts {
                let part_val = parse_and_eval_supports_in_parens(part.trim())?;
                result = result && part_val;
            }
            Some(result)
        }
        Ok(SupportsLogicalOp::Or(parts)) => {
            let mut result = false;
            for part in parts {
                let part_val = parse_and_eval_supports_in_parens(part.trim())?;
                result = result || part_val;
            }
            Some(result)
        }
        Ok(SupportsLogicalOp::None) => parse_and_eval_supports_in_parens(cond),
    }
}

fn parse_and_eval_supports_in_parens(s: &str) -> Option<bool> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    if s.starts_with('(') && s.ends_with(')') && outer_parens_enclose(s) {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            // General enclosed empty parentheses: valid syntax, does not match
            return Some(false);
        }

        // Check if inner is a nested condition
        if keyword_token_end(inner, "not").is_some()
            || matches!(
                scan_supports_operators_outside_parens(inner),
                Ok(SupportsLogicalOp::And(_)) | Ok(SupportsLogicalOp::Or(_))
            )
            || (inner.starts_with('(') && inner.ends_with(')') && outer_parens_enclose(inner))
        {
            return parse_and_eval_supports_condition(inner);
        }

        // Check for function token inside parens, e.g. (selector(p))
        if let Some((ident, args)) = parse_functional_token(inner) {
            return Some(eval_functional_token(&ident, args));
        }

        // Check for declaration inside parens: (prop: value)
        if let Some((prop, raw_val)) = declaration_parts(inner) {
            if let Some((clean_val, _important)) = strip_important_flag(raw_val) {
                return Some(supports_declaration_matches(&prop, clean_val));
            } else {
                // Invalid exclamation flag like !bad
                return Some(false);
            }
        }

        // Any other parenthesized content is <general-enclosed>
        return Some(false);
    }

    // Top-level functional token, e.g. selector(...), font-format(...), font-tech(...)
    if let Some((ident, args)) = parse_functional_token(s) {
        return Some(eval_functional_token(&ident, args));
    }

    // Neither enclosed in parens nor a valid functional token -> syntax error
    None
}

fn eval_functional_token(ident: &str, args: &str) -> bool {
    let ident_lower = ident.to_ascii_lowercase();
    match ident_lower.as_str() {
        "selector" => {
            let selector = args.trim();
            if selector.is_empty() {
                return false;
            }
            let selectors = split_selectors(selector);
            if selectors.len() != 1 {
                return false;
            }
            if !parse_selector_for_support(selector).valid {
                return false;
            }
            let (base, pseudo, _, _) = strip_pseudo_element(selectors[0].trim());
            pseudo != PseudoElement::Ignored && parse_selector_for_support(&base).valid
        }
        "font-format" => feature_keyword(args).is_some_and(|format| {
            matches!(format.to_ascii_lowercase().as_str(),
                "collection" | "embedded-opentype" | "opentype" | "svg"
                    | "truetype" | "woff" | "woff2")
                && super::font_face::supports_font_format(&format)
        }),
        "font-tech" => feature_keyword(args).is_some_and(|tech| {
            matches!(tech.to_ascii_lowercase().as_str(),
                "features-opentype" | "features-aat" | "features-graphite"
                    | "color-colrv0" | "color-colrv1" | "color-svg" | "color-sbix"
                    | "color-cbdt" | "variations" | "palettes" | "incremental")
                && super::font_face::supports_font_tech(&tech)
        }),
        _ => false, // <general-enclosed> unknown function: valid syntax, returns false
    }
}

fn strip_important_flag(val: &str) -> Option<(&str, bool)> {
    if let Some(idx) = super::syntax::declaration_priority(val)? {
        let flag = val[idx + 1..].trim();
        let mut chars = flag.chars().peekable();
        if starts_css_ident(&chars)
            && read_ident(&mut chars).eq_ignore_ascii_case("important")
            && chars.next().is_none()
        {
            Some((val[..idx].trim(), true))
        } else {
            None // invalid exclamation flag
        }
    } else {
        Some((val.trim(), false))
    }
}

fn scan_supports_operators_outside_parens(s: &str) -> Result<SupportsLogicalOp<'_>, ()> {
    let mut has_and = false;
    let mut has_or = false;
    let mut parts = Vec::new();
    let mut prev_end = 0;
    super::syntax::visit_top_level_idents(s, |start, end, name| {
        let and = name.eq_ignore_ascii_case("and");
        let or = name.eq_ignore_ascii_case("or");
        if and || or {
            has_and |= and;
            has_or |= or;
            parts.push(&s[prev_end..start]);
            prev_end = end;
        }
    })
    .ok_or(())?;

    if has_and && has_or {
        return Err(());
    }

    if parts.is_empty() {
        return Ok(SupportsLogicalOp::None);
    }
    parts.push(&s[prev_end..]);

    if has_and {
        Ok(SupportsLogicalOp::And(parts))
    } else {
        Ok(SupportsLogicalOp::Or(parts))
    }
}

fn parse_functional_token(s: &str) -> Option<(std::borrow::Cow<'_, str>, &str)> {
    let s = s.trim();
    let (ident, body_start, function) = super::syntax::name_token(s)?;
    if !function {
        return None;
    }
    let (body, end) = super::syntax::function_body(s, body_start)?;
    if end != s.len() {
        return None;
    }
    Some((ident, body))
}

fn outer_parens_enclose(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return false;
    }
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        match quote {
            Some(q) => {
                if bytes[i] == q {
                    quote = None;
                }
            }
            None => match bytes[i] {
                b'"' | b'\'' => quote = Some(bytes[i]),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && i != bytes.len() - 1 {
                        return false;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    depth == 0 && quote.is_none()
}

pub(crate) fn supports_declaration_matches(prop: &str, value: &str) -> bool {
    let id = crate::css::properties::resolve(prop);
    if super::fill_stroke::is_property(id) {
        // Storing a value is not evidence of paint support.
        if super::rule::css_wide_keyword(value).is_some() {
            return matches!(id, super::properties::PropertyId::Fill | super::properties::PropertyId::Stroke
                | super::properties::PropertyId::StrokeWidth | super::properties::PropertyId::StrokeDasharray
                | super::properties::PropertyId::StrokeDashoffset);
        }
        return super::fill_stroke::legacy_value_valid(id, value);
    }
    declaration_is_valid(prop, value)
}

/// Storage validation is independent of whether paint support is advertised.
pub(crate) fn declaration_is_valid(prop: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if prop.starts_with("--") {
        return true;
    }

    let id = crate::css::properties::resolve(prop);
    if matches!(id, crate::css::properties::PropertyId::Unknown) {
        return false;
    }

    let value = value.trim();
    if super::rule::css_wide_keyword(value).is_some() {
        return true;
    }
    match contains_valid_var_function(value) {
        Ok(true) => return true,
        Err(()) => return false,
        Ok(false) => {}
    }

    if matches!(id, crate::css::properties::PropertyId::Content) {
        return supports_content_value(value);
    }

    super::supports::declaration_grammar(id, value)
}

fn contains_valid_var_function(value: &str) -> Result<bool, ()> {
    if super::syntax::find_function(value, "var").is_none() { return Ok(false); }
    let value = if let Some(priority) = super::syntax::declaration_priority(value).ok_or(())? {
        if !super::syntax::keyword_eq(&value[priority + 1..], "important") { return Err(()); }
        value[..priority].trim()
    } else { value };
    let mut pending = vec![(value, true)];
    let mut found = false;
    while let Some((source, declaration_value)) = pending.pop() {
        // Enclosing declaration validation already checks nested lexical errors.
        // Ordinary block/function bodies allow punctuation forbidden at declaration level.
        if declaration_value && super::syntax::declaration_priority(source) != Some(None) {
            return Err(());
        }
        for component in super::syntax::split_component_tokens(source) {
            if let Some((name, body_start, true)) = super::syntax::name_token(component) {
                // CSS Syntax closes otherwise valid component blocks at EOF.
                let body = super::syntax::function_body(component, body_start)
                    .map_or(&component[body_start..], |(body, _)| body);
                if name.eq_ignore_ascii_case("var") {
                    let (name, fallback) = super::apply::split_top_level_comma(body)
                        .map_or((body, None), |(name, fallback)| (name, Some(fallback)));
                    if super::apply::variable_name(name).is_none() { return Err(()); }
                    found = true;
                    if let Some(fallback) = fallback { pending.push((fallback, true)); }
                } else {
                    pending.push((body, false));
                }
            } else if matches!(component.as_bytes().first(), Some(b'(' | b'[' | b'{')) {
                let closed = super::syntax::visit_top_level_idents(component, |_, _, _| {}).is_some();
                let end = component.len() - usize::from(closed);
                pending.push((&component[1..end], false));
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "../tests/test_supports_var_grammar.rs"]
mod supports_var_grammar_tests;

fn feature_keyword(value: &str) -> Option<std::borrow::Cow<'_, str>> {
    let value = value.trim();
    let (name, end, function) = super::syntax::name_token(value)?;
    (!function && end == value.len()).then_some(name)
}

fn supports_content_value(value: &str) -> bool {
    super::content_value_for_source(value).is_some()
}

fn keyword_token_end(s: &str, keyword: &str) -> Option<usize> {
    let (name, end, function) = super::syntax::name_token(s)?;
    (!function && name.eq_ignore_ascii_case(keyword)).then_some(end)
}

#[derive(Clone, Debug)]
pub(crate) enum GroupRule {
    Media(String),
    Supports(bool),
    Container { condition: String, name: String },
    Scope(crate::css::rule::ScopeFrame),
    Layer(String),
}

impl GroupRule {
    pub(crate) fn parse(header: &str, parent_layer: &str) -> Option<Self> {
        let cleaned = strip_css_comments(header);
        let header = cleaned.trim();
        let (name, end) = super::syntax::at_keyword(header)?;
        let argument = header[end..].trim();
        if name.eq_ignore_ascii_case("media") {
            Some(Self::Media(argument.to_owned()))
        } else if name.eq_ignore_ascii_case("supports") {
            Some(Self::Supports(supports_condition_matches(argument)))
        } else if name.eq_ignore_ascii_case("container") {
            let first = crate::css::value_parse::split_top_level_commas(argument)
                .into_iter().next().unwrap_or(argument);
            let (name, _) = crate::css::container::parse_container_branch_header(first);
            Some(Self::Container { condition: argument.to_owned(), name: name.to_owned() })
        } else if name.eq_ignore_ascii_case("scope") {
            let (root, limit) = extract_scope_selectors(argument);
            Some(Self::Scope(crate::css::rule::ScopeFrame { root, limit }))
        } else if name.eq_ignore_ascii_case("layer") {
            Some(Self::Layer(if argument.is_empty() { next_anonymous_layer_name() }
                else { qualify_layer_name(parent_layer, argument) }))
        } else { None }
    }

    pub(crate) fn media(&self, parent: &MediaConditions) -> MediaConditions {
        if let Self::Media(condition) = self { parent.with_query(condition) }
        else { parent.clone() }
    }

    pub(crate) fn layer<'a>(&'a self, parent: &'a str) -> &'a str {
        if let Self::Layer(name) = self { name } else { parent }
    }

    pub(crate) fn enabled(&self) -> bool { !matches!(self, Self::Supports(false)) }

    pub(crate) fn apply_rules(&self, rules: &mut [CssRule]) {
        for rule in rules {
            match self {
                Self::Container { condition, name } => {
                    let inner = std::mem::replace(&mut rule.container_condition, condition.clone());
                    if !inner.is_empty() { rule.nested_container_conditions.insert(0, inner); }
                    rule.container_name = name.clone();
                }
                Self::Scope(frame) => {
                    rule.scopes.insert(0, frame.clone());
                    if rule.scope_selector.is_none() { rule.scope_selector = frame.root.clone(); }
                    if rule.scope_limit_selector.is_none() { rule.scope_limit_selector = frame.limit.clone(); }
                }
                Self::Layer(name) if rule.layer.is_empty() => rule.layer = name.clone(),
                _ => {}
            }
        }
    }
}

fn parse_stylesheet_inner(
    css: &str,
    parent_media: &MediaConditions,
    parent_layer: &str,
    counter_styles: &mut Vec<CounterStyleRule>,
    keyframes: &mut Vec<super::keyframes::KeyframeRule>,
    registrations: &mut Vec<super::PropertyRegistration>,
) -> Option<Vec<CssRule>> {
    let mut rules = Vec::new();
    let mut s = css.trim();

    while !s.is_empty() {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }

        // @rules
        if s.starts_with('@')
            && let Some((at_name, name_end)) = super::syntax::at_keyword(s)
        {
            let (end, delimiter) = super::syntax::rule_prelude_end(s).unwrap_or((s.len(), b';'));
            // EOF terminates statement at-rules; punctuation inside components does not.
            if delimiter == b';' {
                if at_name.eq_ignore_ascii_case("layer") {
                    for name in s[name_end..end].split(',') {
                        let n = name.trim();
                        if !n.is_empty() {
                            let qualified = qualify_layer_name(parent_layer, n);
                            declare_layer(&qualified, parent_media);
                        }
                    }
                }
                s = &s[(end + usize::from(end < s.len()))..];
                continue;
            }
            let brace = end;
            let at_header = s[..brace].trim();
            let rest_from_brace = &s[brace..];
            let (inner_block, after_block) = consume_block(rest_from_brace);

            let group = GroupRule::parse(at_header, parent_layer);
            if let Some(group) = group {
                if group.enabled() {
                    let media = group.media(parent_media);
                    let layer = group.layer(parent_layer);
                    if let GroupRule::Layer(name) = &group { declare_layer(name, parent_media); }
                    if let Some(mut inner_rules) = parse_stylesheet_inner(inner_block, &media, layer,
                        counter_styles, keyframes, registrations) {
                        group.apply_rules(&mut inner_rules);
                        rules.extend(inner_rules);
                    }
                }
            } else if at_name.eq_ignore_ascii_case("property") {
                if let Some(registration) = super::registered_properties::parse_universal_registration(
                    at_header[name_end..].trim(), inner_block, parent_media,
                ) {
                    registrations.push(registration);
                }
            } else if at_name.eq_ignore_ascii_case("keyframes")
                || at_name.eq_ignore_ascii_case("-webkit-keyframes")
            {
                if let Some(name) = super::keyframes::keyframes_name(at_header[name_end..].trim()) {
                    keyframes.push(super::keyframes::KeyframeRule {
                        name,
                        stops: std::sync::Arc::new(super::keyframes::parse_keyframe_stops(
                            inner_block,
                        )),
                        media_condition: parent_media.clone(),
                        layer: parent_layer.to_string(),
                        author_origin: false,
                    });
                }
            } else if at_name.eq_ignore_ascii_case("counter-style") {
                let name = at_header[name_end..].trim();
                let (declarations, important_declarations) =
                    parse_declarations_important(inner_block);
                if !name.is_empty()
                    && (!declarations.is_empty() || !important_declarations.is_empty())
                {
                    let mut rule = CounterStyleRule {
                        name: name.to_string(),
                        declarations,
                        important_declarations,
                        media_condition: parent_media.clone(),
                        layer: parent_layer.to_string(),
                        author_origin: false,
                        ..CounterStyleRule::default()
                    };
                    compile_counter_style_descriptors(&mut rule);
                    counter_styles.push(rule);
                }
            }
            // else: @keyframes, @font-face, etc. — skip the block

            s = after_block;
            continue;
        }

        // Selector(s) { declarations }
        let brace_pos = match find_next_top_level_open_brace(s) {
            Some(p) => p,
            None => break,
        };

        let selector_text = s[..brace_pos].trim();
        let (decl_block, rest) = consume_block(&s[brace_pos..]);
        s = rest;

        let (decl_text, nested_rules) = split_nested_style_rules(decl_block);
        let (declarations, important_declarations) = parse_declarations_important(&decl_text);

        // A rule's selector list is NOT forgiving (Selectors §3.1): if any one
        // selector in it is invalid, the entire rule is dropped — `div,
        // p:bogus { color: red }` leaves `div` unstyled too. Checked over the
        // whole list before a single rule is built, because the loop below
        // emits one `CssRule` per comma-separated selector and would otherwise
        // keep the good half.
        let mut selectors = Vec::new();
        let mut list_is_valid = true;
        for sel_str in split_selectors(selector_text) {
            let sel_str = sel_str.trim();
            if sel_str.is_empty() {
                continue;
            }
            let (sel_for_match, pseudo_elem, is_slotted, slotted_slot_selector) =
                strip_pseudo_element(sel_str);
            let original = parse_selector(sel_str);
            if !original.valid {
                list_is_valid = false;
                break;
            }
            let slotted_specificity = is_slotted.then(|| original.specificity());
            let sel = if sel_for_match == sel_str { original } else { parse_selector(&sel_for_match) };
            if !sel.valid {
                list_is_valid = false;
                break;
            }
            let specificity = slotted_specificity.unwrap_or_else(|| sel.specificity());
            selectors.push((sel_str, sel, pseudo_elem, is_slotted, slotted_slot_selector, specificity));
        }
        if !list_is_valid {
            continue;
        }

        if !declarations.is_empty() || !important_declarations.is_empty() {
            for (sel_str, sel, pseudo_elem, is_slotted, slotted_slot_selector, sp) in selectors {
                let original_selector = sel_str.to_string();

                let is_hover = sel.has_hover;

                let mut rule = CssRule::default();
                rule.selectors = vec![sel];
                const SCROLLBAR_SUFFIX: &str = "::-webkit-scrollbar";
                if sel_str
                    .get(sel_str.len().saturating_sub(SCROLLBAR_SUFFIX.len())..)
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(SCROLLBAR_SUFFIX))
                {
                    if declarations.get("display").map(String::as_str) == Some("none") {
                        rule.declarations
                            .insert("scrollbar-width".into(), "none".into());
                    }
                    if important_declarations.get("display").map(String::as_str) == Some("none") {
                        rule.important_declarations
                            .insert("scrollbar-width".into(), "none".into());
                    }
                } else {
                    rule.declarations = declarations.clone();
                    rule.important_declarations = important_declarations.clone();
                }
                rule.specificity = sp;
                rule.media_condition = parent_media.clone();
                rule.original_selector = original_selector;
                rule.is_hover = is_hover;
                rule.pseudo_element = pseudo_elem;
                rule.is_slotted = is_slotted;
                rule.slotted_slot_selector = slotted_slot_selector;
                rules.push(rule);
            }
        }

        for (nested_selector, nested_block) in nested_rules {
            let nested_css = if nested_selector.trim_start().starts_with('@') {
                format!(
                    "{} {{ {} {{{}}} }}",
                    nested_selector, selector_text, nested_block
                )
            } else {
                let expanded = expand_nested_selectors(selector_text, &nested_selector);
                if expanded.trim().is_empty() {
                    continue;
                }
                format!("{} {{{}}}", expanded, nested_block)
            };
            if let Some(inner_rules) = parse_stylesheet_inner(
                &nested_css,
                parent_media,
                parent_layer,
                &mut Vec::new(),
                &mut Vec::new(),
                &mut Vec::new(),
            ) {
                rules.extend(inner_rules);
            }
        }
    }

    Some(rules)
}

fn split_nested_style_rules(block: &str) -> (std::borrow::Cow<'_, str>, Vec<(&str, &str)>) {
    let mut declarations: Option<String> = None;
    let mut nested = Vec::new();
    let mut cursor = 0usize;
    while let Some(relative_brace) = find_next_top_level_open_brace(&block[cursor..]) {
        let brace = cursor + relative_brace;
        let before = &block[cursor..brace];
        let selector_start = cursor
            + super::syntax::top_level_delimiters(before, b';')
                .last()
                .map_or(0, |end| end + 1);

        let selector = block[selector_start..brace].trim();
        let (nested_block, after) = consume_block(&block[brace..]);
        let after_idx = block.len() - after.len();
        let declarations = declarations.get_or_insert_with(String::new);
        if declaration_parts(selector).is_some_and(|(name, _)| name.starts_with("--")) {
            declarations.push_str(&block[cursor..after_idx]);
            cursor = after_idx;
            continue;
        }
        declarations.push_str(&block[cursor..selector_start]);
        if !selector.is_empty() {
            nested.push((selector, nested_block));
        }
        cursor = after_idx;
    }
    let declarations = match declarations {
        Some(mut declarations) => {
            declarations.push_str(&block[cursor..]);
            std::borrow::Cow::Owned(declarations)
        }
        None => std::borrow::Cow::Borrowed(block),
    };
    (declarations, nested)
}

fn find_next_top_level_open_brace(s: &str) -> Option<usize> {
    super::syntax::top_level_delimiters(s, b'{').next()
}

fn expand_nested_selectors(parent: &str, nested: &str) -> String {
    let mut out = Vec::new();
    for parent_sel in split_selectors(parent) {
        let parent_sel = parent_sel.trim();
        if parent_sel.is_empty() {
            continue;
        }
        for nested_sel in split_selectors(nested) {
            let nested_sel = nested_sel.trim();
            if nested_sel.is_empty() {
                continue;
            }
            if nested_sel.contains('&') {
                out.push(nested_sel.replace('&', parent_sel));
            } else {
                out.push(format!("{} {}", parent_sel, nested_sel));
            }
        }
    }
    out.join(", ")
}

pub(crate) fn strip_css_comments(css: &str) -> String {
    super::syntax::normalize_comments(css)
}

#[cfg(test)]
mod counter_style_metadata_tests {
    use super::*;

    #[test]
    fn counter_style_symbol_metadata_validates_full_tokens_and_shares_decoded_storage() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style badge {
                system:numeric; symbols:A "B"; symbols:"x" "y" 12;
                negative:open close; negative:"<" ">" "!";
                pad:"0" calc(1 + 2); pad:4 "x" "y";
                prefix:"["; prefix:inherit; suffix:close; suffix:12;
            }
            @counter-style additive { system:additive; additive-symbols:5 V, I 1, 0 ""; additive-symbols:1 X, 2 Y }
        "#);
        let rule = &rules[0];
        let symbols = rule.symbols.as_ref().unwrap();
        assert_eq!(symbols.iter().map(|symbol| symbol.as_text().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        let negative = rule.negative.as_ref().unwrap();
        assert_eq!(negative.before.as_text(), Some("open"));
        assert_eq!(negative.after.as_text(), Some("close"));
        let pad = rule.pad.as_ref().unwrap();
        assert_eq!(pad.width, 3);
        assert_eq!(pad.symbol.as_text(), Some("0"));
        assert_eq!(rule.prefix.as_ref().and_then(|symbol| symbol.as_text()), Some("["));
        assert_eq!(rule.suffix.as_ref().and_then(|symbol| symbol.as_text()), Some("close"));
        let clone = rule.clone();
        assert!(std::sync::Arc::ptr_eq(symbols, clone.symbols.as_ref().unwrap()));
        assert!(std::sync::Arc::ptr_eq(&negative.before, &clone.negative.as_ref().unwrap().before));
        assert!(std::sync::Arc::ptr_eq(&negative.after, &clone.negative.as_ref().unwrap().after));
        assert!(std::sync::Arc::ptr_eq(&pad.symbol, &clone.pad.as_ref().unwrap().symbol));
        assert!(std::sync::Arc::ptr_eq(rule.prefix.as_ref().unwrap(), clone.prefix.as_ref().unwrap()));
        assert!(std::sync::Arc::ptr_eq(rule.suffix.as_ref().unwrap(), clone.suffix.as_ref().unwrap()));
        let additive = rules[1].additive_symbols.as_ref().unwrap();
        assert_eq!(additive.iter().map(|(weight, symbol)| (*weight, symbol.as_text().unwrap())).collect::<Vec<_>>(),
            [(5, "V"), (1, "I"), (0, "")]);
        assert!(std::sync::Arc::ptr_eq(additive, rules[1].clone().additive_symbols.as_ref().unwrap()));
    }

    #[test]
    fn counter_style_symbol_metadata_keeps_empty_values_distinct_from_missing() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style empty { system:extends base; prefix:""; suffix:""; negative:"" ""; pad:0 "" }
            @counter-style missing { system:extends base; prefix:initial; suffix:12; negative:12; pad:-1 "x" }
            @counter-style escaped { system:cyclic; symbols:\41  \42 ; prefix:"\5b "; suffix:"\5d " }
            @counter-style math-zero { system:extends base; pad:calc(-1) X }
        "#);
        assert_eq!(rules[0].prefix.as_ref().and_then(|symbol| symbol.as_text()), Some(""));
        assert_eq!(rules[0].suffix.as_ref().and_then(|symbol| symbol.as_text()), Some(""));
        assert_eq!(rules[0].negative.as_ref().unwrap().before.as_text(), Some(""));
        assert_eq!(rules[0].negative.as_ref().unwrap().after.as_text(), Some(""));
        assert_eq!(rules[0].pad.as_ref().unwrap().width, 0);
        assert_eq!(rules[0].pad.as_ref().unwrap().symbol.as_text(), Some(""));
        assert!(rules[1].prefix.is_none() && rules[1].suffix.is_none()
            && rules[1].negative.is_none() && rules[1].pad.is_none());
        assert_eq!(rules[2].symbols.as_ref().unwrap().iter().map(|symbol| symbol.as_text().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(rules[2].prefix.as_ref().and_then(|symbol| symbol.as_text()), Some("["));
        assert_eq!(rules[2].suffix.as_ref().and_then(|symbol| symbol.as_text()), Some("]"));
        assert_eq!(rules[3].pad.as_ref().unwrap().width, 0);
        assert_eq!(rules[3].pad.as_ref().unwrap().symbol.as_text(), Some("X"));
        assert_eq!(parse_counter_style_symbol(" /* leading */ \"X\" /* trailing */ ").as_ref().and_then(|symbol| symbol.as_text()), Some("X"));
        assert!(parse_counter_style_symbol("\"X\" /* trailing */ \"Y\"").is_none());
    }

    #[test]
    fn counter_style_ranges_compile_last_valid_descriptor_in_source_order() {
        let (_, rules) = parse_stylesheet_with_counter_styles_cleaned(r#"
            @counter-style retained { system:cyclic; symbols:"A"; range:1 2; range:4 5; range:3 1 }
            @counter-style own-auto { system:extends retained; range:1 2; range:auto; range:3 1 }
            @counter-style missing { system:extends retained; range:3 1 }
            @counter-style inherited { system:extends retained }
            @counter-style important { system:extends retained; range:4 5; range:auto !important }
        "#);
        assert_eq!(rules.len(), 5);
        let Some(CounterStyleRange::Bounds(bounds)) = &rules[0].range else {
            panic!("last valid range should be compiled");
        };
        assert_eq!(&**bounds, &[(4, 5)]);
        assert_eq!(rules[1].range, Some(CounterStyleRange::Auto));
        assert_eq!(rules[2].range, None);
        assert_eq!(rules[3].range, None);
        assert_eq!(rules[4].range, rules[0].range);
        let cloned = rules[0].clone();
        let Some(CounterStyleRange::Bounds(cloned_bounds)) = &cloned.range else {
            panic!("cloned metadata should retain bounds");
        };
        assert!(std::sync::Arc::ptr_eq(bounds, cloned_bounds));
    }
}

#[cfg(test)]
mod parse_reuse_tests {
    use super::*;

    #[test]
    fn flat_declaration_blocks_borrow_raw_source() {
        for block in [
            "",
            "color:red; font:20px/30px sans-serif",
            r#"content:"Unicode \00e9 {;} /*literal*/";--label:'café';background:url("data:image/svg+xml,{x}")"#,
            r"--escaped: \{; color:blue;",
            "/* {ignored} */ color:red;",
            r#"content:"unterminated { ;"#,
        ] {
            let (declarations, nested) = split_nested_style_rules(block);
            assert!(matches!(declarations, std::borrow::Cow::Borrowed(_)), "{block:?}");
            assert_eq!(declarations.as_ref(), block);
            assert!(nested.is_empty(), "{block:?}");
        }
    }

    #[test]
    fn borrowed_nested_rules_preserve_custom_blocks_at_rules_and_recovery() {
        let block = r#"color:red;--payload:{label:"café;{}"}; & .child {content:"raw;{}"} @media (min-width:1px) {&:hover {color:blue}} opacity:1;"#;
        let (declarations, nested) = split_nested_style_rules(block);
        assert_eq!(declarations.as_ref(), r#"color:red;--payload:{label:"café;{}"}; opacity:1;"#);
        assert_eq!(nested, vec![
            ("& .child", r#"content:"raw;{}""#),
            ("@media (min-width:1px)", "&:hover {color:blue}"),
        ]);
        for (selector, body) in &nested {
            let source = block.as_ptr() as usize..block.as_ptr() as usize + block.len();
            assert!(source.contains(&(selector.as_ptr() as usize)));
            assert!(source.contains(&(body.as_ptr() as usize)));
        }
        let (declarations, nested) = split_nested_style_rules("color:red;& .tail {color:blue");
        assert_eq!(declarations.as_ref(), "color:red;");
        assert_eq!(nested, vec![("& .tail", "color:blue")]);
    }

    #[test]
    fn allocation_free_scrollbar_suffix_preserves_ascii_case_and_unicode() {
        let rules = parse_stylesheet(
            ".café::-WEBKIT-scrollbar{display:none!important}\
             .café{content:'/*literal*/ {;}';color:red}\
             .bad:unknown-pseudo{color:blue}\
             @media (min-width:1px){.tail{color:green}}"
        ).unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].original_selector, ".café::-WEBKIT-scrollbar");
        assert_eq!(rules[0].important_declarations.get("scrollbar-width").map(String::as_str), Some("none"));
        assert_eq!(rules[1].declarations.get("content").map(String::as_str), Some("'/*literal*/ {;}'"));
        assert_eq!(rules[2].original_selector, ".tail");
    }

    #[test]
    #[ignore = "manual CSS parser timing; optionally set WEBCORE_CSS_PARSE_FIXTURE to extracted Gmail CSS"]
    fn benchmark_gmail_sized_css_parser() {
        let css = match std::env::var("WEBCORE_CSS_PARSE_FIXTURE") {
            Ok(path) => std::fs::read_to_string(path).expect("read UTF-8 CSS fixture"),
            Err(std::env::VarError::NotPresent) => {
                let mut css = String::with_capacity(8 * 1024 * 1024);
                for index in 0..35_000 {
                    use std::fmt::Write;
                    writeln!(css,
                        ".gmail-{index}[data-state=\"active\"]:hover{{color:var(--mail-foreground,#202124);\
                         padding:4px 8px;display:flex;font:14px/20px sans-serif;\
                         content:\"café {{;}} /*literal*/\";background:url(\"data:image/svg+xml,{{icon}}\");}}"
                    ).unwrap();
                }
                css
            }
            Err(error) => panic!("CSS fixture environment: {error}"),
        };
        let started = std::time::Instant::now();
        let mut count = 0;
        for _ in 0..10 {
            let rules = parse_stylesheet(std::hint::black_box(&css)).unwrap();
            count = rules.len();
            assert!(count > 0, "fixture must contain style rules");
            std::hint::black_box(rules);
        }
        eprintln!("CSS bytes={}, rules={}, ten parses={:?}", css.len(), count, started.elapsed());
    }

    #[test]
    fn parsed_selector_list_preserves_pseudo_elements_and_source_order() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add("@layer first, second; @layer second { :root { --tone: red } .x, .x:hover, .x::before { color: var(--tone) } } .last { color: blue }");
        assert_eq!(sheet.layer_order, vec!["first", "second"]);
        assert_eq!(sheet.variables["--tone"], "red");
        let selectors: Vec<_> = sheet.rules.iter().map(|rule| rule.original_selector.as_str()).collect();
        assert_eq!(selectors, vec![":root", ".x", ".x:hover", ".x::before", ".last"]);
        assert!(sheet.rules[2].is_hover);
        assert_eq!(sheet.rules[3].pseudo_element, PseudoElement::Before);
        assert_eq!(sheet.rules[3].layer, "second");
        assert!(sheet.rules[4].layer.is_empty());
    }

    #[test]
    fn invalid_selector_rejects_whole_list_after_valid_selector() {
        let rules = parse_stylesheet(".good, .bad:unknown-pseudo { color: red } .last { color: blue }").unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].original_selector, ".last");
    }

    #[test]
    fn structural_page_walk_preserves_mixed_case_and_utf8_offsets() {
        let rules = extract_page_rules_cleaned(".x { content: '\u{20ac}' } @PaGe :first { margin: 1px } @PAGE :left { size: A4 }");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].selector, ":first");
        assert_eq!(rules[0].declarations.get("margin").map(String::as_str), Some("1px"));
        assert_eq!(rules[1].selector, ":left");
    }
}

/// Case-insensitive substring search without allocating a lowercased copy.
pub fn find_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let needle_bytes = needle.as_bytes();
    let nlen = needle_bytes.len();
    if nlen == 0 {
        return Some(0);
    }
    let hbytes = haystack.as_bytes();
    if hbytes.len() < nlen {
        return None;
    }
    let mut start = 0;
    if needle_bytes[0].is_ascii_punctuation() {
        let last_start = hbytes.len() - nlen;
        let mut previous = 0;
        let mut dense_candidates = 0;
        let mut dense_start = None;
        for (i, _) in haystack.match_indices(char::from(needle_bytes[0])) {
            if i > last_start {
                break;
            }
            // Dense punctuation favors the byte loop over repeated candidate searches.
            dense_candidates = if i - previous < 8 {
                dense_candidates + 1
            } else {
                0
            };
            previous = i;
            if dense_candidates == 4 {
                dense_start = Some(i);
                break;
            }
            if hbytes[i..i + nlen].eq_ignore_ascii_case(needle_bytes) {
                return Some(i);
            }
        }
        match dense_start {
            Some(i) => start = i,
            None => return None,
        }
    }
    'outer: for i in start..=(hbytes.len() - nlen) {
        for j in 0..nlen {
            if hbytes[i + j].to_ascii_lowercase() != needle_bytes[j].to_ascii_lowercase() {
                continue 'outer;
            }
        }
        return Some(i);
    }
    None
}

#[cfg(test)]
mod case_insensitive_search_tests {
    use super::find_case_insensitive;

    fn naive(haystack: &str, needle: &str) -> Option<usize> {
        let needle = needle.as_bytes();
        if needle.is_empty() {
            return Some(0);
        }
        haystack
            .as_bytes()
            .windows(needle.len())
            .position(|window| {
                window
                    .iter()
                    .zip(needle)
                    .all(|(a, b)| a.to_ascii_lowercase() == b.to_ascii_lowercase())
            })
    }

    #[test]
    fn candidate_search_matches_naive_byte_windows() {
        let atoms = ["a", "A", "<", "/", "\u{130}", "\u{20ac}"];
        let needles = [
            "",
            "a",
            "A",
            "<a",
            "/A",
            "</script>",
            "\u{130}",
            "\u{20ac}",
            "<\u{130}",
            "<\u{20ac}",
            "0a",
            "\n",
            "\0",
        ];
        for length in 0..=4 {
            for mut code in 0..atoms.len().pow(length) {
                let mut haystack = String::new();
                for _ in 0..length {
                    haystack.push_str(atoms[code % atoms.len()]);
                    code /= atoms.len();
                }
                for needle in needles {
                    assert_eq!(
                        find_case_insensitive(&haystack, needle),
                        naive(&haystack, needle),
                        "{haystack:?} / {needle:?}"
                    );
                }
            }
        }
        for byte in 0u8..=127 {
            if !byte.is_ascii_punctuation() {
                continue;
            }
            let needle = format!("{}Ab\u{130}", char::from(byte));
            let haystack = format!(
                "\u{20ac}\u{130}{}wrong{}",
                char::from(byte),
                needle.to_ascii_uppercase()
            );
            assert_eq!(
                find_case_insensitive(&haystack, &needle),
                naive(&haystack, &needle)
            );
        }
    }

    #[test]
    fn dense_candidate_fallback_preserves_first_match_and_offsets() {
        for prefix in ["", "\u{130}\u{20ac}", "long candidate-free prefix"] {
            for unit in ["<", "<x", "<abcdef", "<abcdefghijklmno"] {
                let haystack = format!("{prefix}{}\u{130}</ScRiPt></script>", unit.repeat(100));
                assert_eq!(
                    find_case_insensitive(&haystack, "</script>"),
                    naive(&haystack, "</script>")
                );
                assert_eq!(find_case_insensitive(&haystack, "</style>"), None);
                assert_eq!(find_case_insensitive(&haystack, "<"), naive(&haystack, "<"));
            }
        }
    }
}

/// Detect and strip pseudo-elements from a selector string.
/// Returns (cleaned_selector, PseudoElement, is_slotted, slotted_slot_selector).
fn pseudo_name_matches(source: &str, name: &str) -> bool {
    source
        .strip_prefix(name)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(':'))
}

fn simple_pseudo_element(source: &str) -> Option<(usize, PseudoElement)> {
    for (name, kind) in [
        ("before", PseudoElement::Before),
        ("after", PseudoElement::After),
        ("selection", PseudoElement::Selection),
        ("marker", PseudoElement::Marker),
        ("first-line", PseudoElement::FirstLine),
        ("first-letter", PseudoElement::FirstLetter),
        ("placeholder", PseudoElement::Placeholder),
        ("file-selector-button", PseudoElement::FileSelectorButton),
        ("details-content", PseudoElement::DetailsContent),
        ("spelling-error", PseudoElement::SpellingError),
        ("grammar-error", PseudoElement::GrammarError),
        ("backdrop", PseudoElement::Backdrop),
    ] {
        if pseudo_name_matches(source, name) {
            return Some((name.len(), kind));
        }
    }
    None
}

fn part_arguments_valid(source: &str) -> bool {
    let names = super::syntax::split_component_tokens(source);
    !names.is_empty() && names.iter().all(|name| super::syntax::keyword_token(name).is_some())
}

fn strip_pseudo_element(sel: &str) -> (String, PseudoElement, bool, Option<CssSelector>) {
    // Only top-level colon tokens can introduce a rule's pseudo-element.
    // Attribute strings and nested functional lists are opaque here.
    for pos in super::syntax::top_level_delimiters(sel, b':') {
        let double = sel[pos..].starts_with("::");
        let start = pos + if double { 2 } else { 1 };
        let Some((name, consumed, function)) = super::syntax::name_token(&sel[start..]) else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        if !double && !matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter") {
            continue;
        }
        if function {
            let Some((inner, end)) = super::syntax::function_body(&sel[start..], consumed) else {
                return (String::new(), PseudoElement::Ignored, false, None);
            };
            if name == "part" && part_arguments_valid(inner) {
                let clean = format!("{}{}", &sel[..pos], &sel[start + end..]);
                let clean = if clean.trim().is_empty() { "*".into() } else { clean };
                return (clean, PseudoElement::Ignored, false, None);
            }
            if name != "slotted" {
                return (String::new(), PseudoElement::Ignored, false, None);
            }
            let clean = format!("{}{}", inner.trim(), &sel[start + end..]);
            let prefix = sel[..pos].trim();
            let slot_selector = if prefix.is_empty() {
                None
            } else {
                let parsed = parse_selector(prefix);
                if parsed.valid { Some(parsed) } else { None }
            };
            return (clean, PseudoElement::None, true, slot_selector);
        }
        let pe = if let Some((_, pe)) = simple_pseudo_element(&name) {
            pe
        } else if name == "-webkit-scrollbar" {
            PseudoElement::None
        } else {
            return (String::new(), PseudoElement::Ignored, false, None);
        };
        let clean = format!("{}{}", &sel[..pos], &sel[start + consumed..])
            .trim()
            .to_string();
        let clean = if clean.is_empty() {
            "*".to_string()
        } else {
            clean
        };
        return (clean, pe, false, None);
    }
    (sel.to_string(), PseudoElement::None, false, None)
}

pub(crate) fn consume_block(s: &str) -> (&str, &str) {
    if let Some(contents) = s.strip_prefix('{') {
        if let Some(end) = super::syntax::top_level_delimiters(contents, b'}').next() {
            return (&contents[..end], &contents[end + 1..]);
        }
        return (contents, "");
    }
    (s, "")
}

pub(crate) struct RuleBlock<'a> {
    pub name: Option<std::borrow::Cow<'a, str>>,
    pub prelude: &'a str,
    pub body: &'a str,
}

pub(crate) fn rule_blocks(mut source: &str) -> impl Iterator<Item = RuleBlock<'_>> {
    std::iter::from_fn(move || {
        loop {
            source = source.trim_start();
            if source.is_empty() {
                return None;
            }
            let at = super::syntax::at_keyword(source);
            let (end, delimiter) = if at.is_some() {
                super::syntax::rule_prelude_end(source)?
            } else {
                (find_next_top_level_open_brace(source)?, b'{')
            };
            if delimiter == b';' {
                source = &source[end + 1..];
                continue;
            }
            let (name, prelude_start) = match at {
                Some((name, consumed)) => (Some(name), consumed),
                None => (None, 0),
            };
            let prelude = source[prelude_start..end].trim();
            let (body, remaining) = consume_block(&source[end..]);
            source = remaining;
            return Some(RuleBlock {
                name,
                prelude,
                body,
            });
        }
    })
}

/// Walk global definitions in supported grouping rules without copying bodies
/// or recursively entering ordinary style rules and opaque token contents.
pub(crate) fn global_rule_blocks(css: &str) -> impl Iterator<Item = RuleBlock<'_>> {
    #[cfg(test)]
    GLOBAL_DEFINITIONS_WORK.with(|work| {
        let mut value = work.get(); value[0] += 1; work.set(value);
    });
    let mut stack = vec![rule_blocks(css)];
    std::iter::from_fn(move || {
        loop {
            let Some(rule) = stack.last_mut()?.next() else {
                stack.pop();
                continue;
            };
            if let Some(name) = &rule.name {
                if name.eq_ignore_ascii_case("supports") {
                    if supports_condition_matches(rule.prelude) {
                        stack.push(rule_blocks(rule.body));
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("media")
                    || name.eq_ignore_ascii_case("container")
                    || name.eq_ignore_ascii_case("layer")
                    || name.eq_ignore_ascii_case("scope")
                {
                    stack.push(rule_blocks(rule.body));
                    continue;
                }
            }
            #[cfg(test)]
            GLOBAL_DEFINITIONS_WORK.with(|work| {
                let mut value = work.get(); value[1] += 1; work.set(value);
            });
            return Some(rule);
        }
    })
}

fn extract_scope_selectors(prelude: &str) -> (Option<CssSelector>, Option<CssSelector>) {
    let rest = prelude.trim();
    let Some(open) = rest.find('(') else {
        return (None, None);
    };
    let Some(close) = matching_paren(rest, open) else {
        return (None, None);
    };
    let root_selector = parse_scope_selector(&rest[open + 1..close]);
    let tail = rest[close + 1..].trim_start();
    let limit_selector = tail
        .strip_prefix("to")
        .and_then(|tail| {
            let tail = tail.trim_start();
            let open = tail.find('(')?;
            let close = matching_paren(tail, open)?;
            Some(&tail[open + 1..close])
        })
        .and_then(parse_scope_selector);
    (root_selector, limit_selector)
}

fn parse_scope_selector(selector: &str) -> Option<CssSelector> {
    let selector = selector.trim();
    if selector.is_empty() {
        return None;
    }
    let parsed = parse_selector(selector);
    parsed.valid.then_some(parsed)
}

fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = open;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Split a declaration block on the semicolons that actually terminate a
/// declaration — those at the top level, outside any string or bracket.
///
/// ⛔ A `;` inside a string or `url(…)` is ordinary content (css-syntax-3
/// §5.4.4, and the custom-property "preserve the original text" rule). Splitting
/// on every `;` truncated `--sep: ";"` to a stray quote and cut
/// `url(http://x/img;v=2.png)` in half.
pub(crate) fn split_declarations(block: &str) -> Vec<&str> {
    let plain = !block.bytes().any(|byte| !byte.is_ascii()
        || matches!(byte, b'\\' | b'\'' | b'"' | b'/' | b'(' | b')'
            | b'[' | b']' | b'{' | b'}' | b'\r' | 0x0c | 0));
    #[cfg(test)]
    let plain = plain && !PLAIN_DECLARATION_SPLIT_DISABLED.with(|disabled| disabled.get());
    if plain {
        #[cfg(test)]
        PLAIN_DECLARATION_SPLIT_WORK.with(|work| {
            let mut value = work.get(); value[0] += 1; work.set(value);
        });
        return block.split(';').collect();
    }
    split_declarations_canonical(block)
}

fn split_declarations_canonical(block: &str) -> Vec<&str> {
    #[cfg(test)]
    PLAIN_DECLARATION_SPLIT_WORK.with(|work| {
        let mut value = work.get(); value[1] += 1; value[2] += block.len(); work.set(value);
    });
    let mut out = Vec::new();
    let mut start = 0;
    for end in super::syntax::top_level_delimiters(block, b';') {
        out.push(&block[start..end]);
        start = end + 1;
    }
    out.push(&block[start..]);
    out
}

#[cfg(test)]
mod plain_declaration_split_tests {
    use super::*;

    fn run<T>(disabled: bool, work: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool, [usize; 3]);
        impl Drop for Restore {
            fn drop(&mut self) {
                PLAIN_DECLARATION_SPLIT_DISABLED.with(|flag| flag.set(self.0));
                PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.set(self.1));
            }
        }
        let _restore = Restore(
            PLAIN_DECLARATION_SPLIT_DISABLED.with(|flag| flag.replace(disabled)),
            PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.replace([0; 3])));
        let result = work();
        (result, PLAIN_DECLARATION_SPLIT_WORK.with(|work| work.get()))
    }

    #[test]
    fn plain_declaration_split_removes_tokenizer_passes_and_preserves_order() {
        let block = "COLOR:red;color:blue!important;--Case: 17px;--Case: 19px!important;padding-top:4px;opacity:.5;color:invalid;width:40%;border-top-width:2px;";
        let parse = || (0..1024).map(|_| parse_declarations_important(block)).collect::<Vec<_>>();
        let (expected, old_work) = run(true, parse);
        let (actual, work) = run(false, parse);
        assert_eq!(actual, expected);
        assert_eq!(old_work, [0, 1024, block.len() * 1024]);
        assert_eq!(work, [1024, 0, 0]);
        assert_eq!(actual[0].0.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["color", "--Case", "padding-top", "opacity", "color", "width", "border-top-width"]);
        let source = block.as_ptr() as usize..=block.as_ptr() as usize + block.len();
        for part in split_declarations(block) {
            assert!(source.contains(&(part.as_ptr() as usize)), "split must borrow original source");
        }
    }

    #[test]
    fn plain_declaration_split_complex_and_malformed_sources_keep_canonical_fallback() {
        for source in [
            "--label:caf\u{e9};color:red", "--\u{05d0}:value;color:blue",
            "c\\6flor:red;--escaped:a\\;b", "color:red/*;*/;width:1px",
            "content:'a;b';color:red", "content:\"unterminated;\ncolor:red",
            "background:url(data:image/png;a);color:red", "width:calc(1px + 2%);color:red",
            "--payload:{x:y;a:b};color:red", "--tokens:[a;b];color:red",
            "--bad:(a;b;color:red", "color:red);width:1px", "color:red};width:1px",
            "--slash:a/b;color:red", "color:red;\r\nwidth:1px", "color:red;\x0cwidth:1px",
            "color:red;\0width:1px", "--newline:a\\\n;color:blue",
        ] {
            let (actual, work) = run(false, || split_declarations(source));
            let (expected, _) = run(true, || split_declarations(source));
            assert_eq!(actual, expected, "{source:?}");
            assert_eq!(work, [0, 1, source.len()], "{source:?}");
            assert_eq!(run(false, || parse_declarations_important(source)).0,
                run(true, || parse_declarations_important(source)).0, "{source:?}");
            assert_eq!(run(false, || parse_declarations(source)).0,
                run(true, || parse_declarations(source)).0, "{source:?}");
        }
        for source in ["", ";", "color:red;;", "broken;COLOR:blue!important;", "--x:;color:red"] {
            assert_eq!(run(false, || parse_declarations_important(source)).0,
                run(true, || parse_declarations_important(source)).0);
            assert_eq!(run(false, || split_declarations(source)).0,
                run(true, || split_declarations(source)).0);
        }
    }

    const SOURCE: &str = "@layer base,theme;body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}@layer base{.item{color:red;padding:3px;--ink:blue}}@media (min-width:300px){@layer theme{.item{color:var(--ink);border-top:2px solid green}}}.item::before{content:'Badge; ';color:blue}.item{width:70%;min-height:20px;color:purple!important;color:invalid}";

    fn sheet(disabled: bool, split: Option<usize>) -> Stylesheet {
        run(disabled, || {
            let mut sheet = Stylesheet::default();
            if let Some(split) = split {
                let mut buffer = crate::CssStreamBuffer::default();
                for (text, eof) in [(&SOURCE[..split], false), (&SOURCE[split..], true)] {
                    sheet.append_fragment(buffer.push_batch(text, eof)
                        .parse("about:plain-declarations", &MediaConditions::default()));
                }
            } else { sheet.parse_and_add_author(SOURCE); }
            sheet
        }).0
    }

    fn signature(sheet: &Stylesheet) -> Vec<String> {
        sheet.rules.iter().map(|rule| format!("{:?}", (
            &rule.selectors, &rule.declarations, &rule.important_declarations,
            rule.specificity, &rule.media_condition, &rule.layer, &rule.pseudo_element,
        ))).collect()
    }

    #[test]
    fn plain_declaration_split_streamed_and_whole_rule_sources_match_every_split() {
        let whole = sheet(true, None);
        assert_eq!(signature(&sheet(false, None)), signature(&whole));
        for split in 0..=SOURCE.len() {
            let actual = sheet(false, Some(split));
            let expected = sheet(true, Some(split));
            assert_eq!(signature(&actual), signature(&expected), "split={split}");
            assert_eq!(signature(&actual), signature(&whole), "split={split}");
            assert_eq!(actual.layer_declarations, expected.layer_declarations);
            assert_eq!(actual.layer_order, expected.layer_order);
            assert_eq!(actual.source_count, expected.source_count);
        }
    }

    #[test]
    fn plain_declaration_split_styles_geometry_pixels_match_canonical_dpr_1_2() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, &a.text), (&b.tag, &b.text));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for width in [240.0, 420.0] {
                    let mut renderer = crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false));
                    renderer.use_tiles = tiled;
                    let mut paint = |disabled, split| run(disabled, || {
                        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
                            "<!doctype html><body><main><p class=item>Ready text</p><a class=item href='/next'>Next</a><svg width=20 height=20><rect width='12' height='12' fill='red'/></svg></main>",
                            "about:plain-declarations", |_, _| {});
                        doc.stylesheet.append_fragment(sheet(disabled, split));
                        doc.device_pixel_ratio = scale;
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 180.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        engine.layout(&mut doc, width);
                        drop(engine);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (180.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        (doc, pixels.data().to_vec())
                    }).0;
                    let expected = paint(true, None);
                    for split in [None, Some(1), Some(SOURCE.len() / 2), Some(SOURCE.len())] {
                        let actual = paint(false, split);
                        compare(&actual.0.root, &expected.0.root);
                        assert_eq!(actual.1, expected.1, "width={width} DPR={scale} tiled={tiled} split={split:?}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static PLAIN_DECLARATION_SPLIT_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Plain splits, canonical tokenizer passes, source bytes sent to that tokenizer.
    static PLAIN_DECLARATION_SPLIT_WORK: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
}

fn declaration_parts(declaration: &str) -> Option<(String, &str)> {
    let mut escaped = false;
    let colon = declaration.char_indices().find_map(|(index, ch)| {
        if escaped {
            escaped = false;
            return None;
        }
        if ch == '\\' {
            escaped = true;
            return None;
        }
        (ch == ':').then_some(index)
    })?;
    let mut chars = declaration[..colon].trim().chars().peekable();
    if !starts_css_ident(&chars) {
        return None;
    }
    let mut name = read_ident(&mut chars);
    if name == "--" || chars.next().is_some() {
        return None;
    }
    if !name.starts_with("--") {
        name.make_ascii_lowercase();
    }
    // Trimming before tokenization can turn a bad newline-terminated string
    // into a valid EOF-terminated string.
    Some((name, &declaration[colon + 1..]))
}

/// Parse "prop: value; prop: value; ..." into a map.
/// Strips `!important` from values.
pub fn parse_declarations(block: &str) -> HashMap<String, String> {
    let cleaned = super::syntax::normalize_input(block);
    let block = cleaned.as_ref();
    let mut map = HashMap::new();
    for decl in split_declarations(block) {
        let decl = decl.trim_start();
        if decl.is_empty() {
            continue;
        }
        if let Some((prop, raw_value)) = declaration_parts(decl) {
            let Some((value, _)) = strip_important_flag(raw_value) else {
                continue;
            };
            if !prop.is_empty() && (!value.is_empty() || prop.starts_with("--")) {
                map.insert(prop, value.to_string());
            }
        }
    }
    map
}

/// Parse declarations, splitting into (normal, important) maps.
/// Properties with `!important` go into the second map.
pub fn parse_declarations_important(block: &str) -> (Declarations, Declarations) {
    let cleaned = super::syntax::normalize_input(block);
    let block = cleaned.as_ref();
    let mut normal = Declarations::new();
    let mut important = Declarations::new();
    for decl in split_declarations(block) {
        let decl = decl.trim_start();
        if decl.is_empty() {
            continue;
        }
        if let Some((prop, raw_value)) = declaration_parts(decl) {
            let Some((value, is_important)) = strip_important_flag(raw_value) else {
                continue;
            };
            if !prop.is_empty() && (!value.is_empty() || prop.starts_with("--")) {
                if is_important {
                    important.append_source(prop, value.to_string());
                } else {
                    normal.append_source(prop, value.to_string());
                }
            }
        }
    }
    (normal, important)
}

fn compile_counter_style_descriptors(rule: &mut CounterStyleRule) {
    for (name, value) in &rule.declarations {
        match name.as_str() {
            "range" => {
                if let Some(range) = parse_counter_style_range(value) { rule.range = Some(range); }
            }
            "symbols" => {
                if let Some(symbols) = parse_counter_style_symbols(value) { rule.symbols = Some(symbols); }
            }
            "additive-symbols" => {
                if let Some(symbols) = parse_counter_style_additive_symbols(value) { rule.additive_symbols = Some(symbols); }
            }
            "negative" => {
                if let Some(negative) = parse_counter_style_negative(value) { rule.negative = Some(negative); }
            }
            "pad" => {
                if let Some((width, symbol)) = parse_counter_style_weighted_symbol(value)
                    && let Ok(width) = usize::try_from(width)
                { rule.pad = Some(CounterStylePad { width, symbol }); }
            }
            "prefix" => {
                if let Some(symbol) = parse_counter_style_symbol(value) { rule.prefix = Some(symbol); }
            }
            "suffix" => {
                if let Some(symbol) = parse_counter_style_symbol(value) { rule.suffix = Some(symbol); }
            }
            _ => {}
        }
    }
}

pub(super) fn parse_counter_style_symbol(value: &str) -> Option<std::sync::Arc<CounterSymbol>> {
    let (leading, _) = super::syntax::trivia_prefix(value);
    let value = &value[leading..];
    if let Some((url, end)) = super::apply::parse_url_function(value)
        && end + super::syntax::trivia_prefix(&value[end..]).0 == value.len()
    {
        return Some(std::sync::Arc::new(CounterSymbol::Image(std::sync::Arc::from(url))));
    }
    if let Some((text, end)) = super::syntax::string_token(value)
        && end + super::syntax::trivia_prefix(&value[end..]).0 == value.len()
    {
        return Some(std::sync::Arc::new(CounterSymbol::text(text)));
    }
    let text = super::syntax::keyword_token(value)?;
    if ["initial", "inherit", "unset", "revert", "revert-layer", "default"]
        .iter().any(|keyword| text.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(std::sync::Arc::new(CounterSymbol::text(text)))
}

fn parse_counter_style_symbols(value: &str) -> Option<std::sync::Arc<[std::sync::Arc<CounterSymbol>]>> {
    let parts = super::syntax::split_component_tokens(value);
    if parts.is_empty() { return None; }
    let symbols: Option<Vec<_>> = parts.into_iter().map(parse_counter_style_symbol).collect();
    Some(symbols?.into())
}

fn parse_counter_style_negative(value: &str) -> Option<CounterStyleNegative> {
    let parts = super::syntax::split_component_tokens(value);
    let (before, after) = match parts.as_slice() {
        [before] => (parse_counter_style_symbol(before)?, std::sync::Arc::new(CounterSymbol::text(""))),
        [before, after] => (parse_counter_style_symbol(before)?, parse_counter_style_symbol(after)?),
        _ => return None,
    };
    Some(CounterStyleNegative { before, after })
}

fn parse_counter_style_weighted_symbol(value: &str) -> Option<(i64, std::sync::Arc<CounterSymbol>)> {
    let parts = super::syntax::split_component_tokens(value);
    let [first, second] = parts.as_slice() else { return None };
    let (weight, symbol, integer) = if let Some(weight) = counter_style_integer(first) {
        (weight, parse_counter_style_symbol(second)?, first)
    } else {
        (counter_style_integer(second)?, parse_counter_style_symbol(first)?, second)
    };
    (weight >= 0 || super::calc::is_math_function(integer)).then_some((weight.max(0), symbol))
}

fn parse_counter_style_additive_symbols(value: &str) -> Option<std::sync::Arc<[(i64, std::sync::Arc<CounterSymbol>)]>> {
    let mut symbols = Vec::new();
    let mut start = 0;
    let mut previous = None;
    for end in super::syntax::top_level_delimiters(value, b',').into_iter()
        .chain(std::iter::once(value.len()))
    {
        let (weight, symbol) = parse_counter_style_weighted_symbol(&value[start..end])?;
        if previous.is_some_and(|previous| weight >= previous) { return None; }
        previous = Some(weight);
        symbols.push((weight, symbol));
        start = end + 1;
    }
    Some(symbols.into())
}

fn parse_counter_style_range(value: &str) -> Option<CounterStyleRange> {
    if super::syntax::keyword_token(value).is_some_and(|name| name.eq_ignore_ascii_case("auto")) {
        return Some(CounterStyleRange::Auto);
    }
    let mut bounds = Vec::new();
    let mut start = 0;
    for end in super::syntax::top_level_delimiters(value, b',').into_iter()
        .chain(std::iter::once(value.len()))
    {
        let parts = super::syntax::split_component_tokens(&value[start..end]);
        let [lower, upper] = parts.as_slice() else { return None };
        let lower = counter_range_bound(lower, true)?;
        let upper = counter_range_bound(upper, false)?;
        if lower > upper {
            return None;
        }
        bounds.push((lower, upper));
        start = end + 1;
    }
    Some(CounterStyleRange::Bounds(bounds.into()))
}

fn counter_range_bound(value: &str, lower: bool) -> Option<i32> {
    if super::syntax::keyword_token(value).is_some_and(|name| name.eq_ignore_ascii_case("infinite")) {
        return Some(if lower { i32::MIN } else { i32::MAX });
    }
    Some(counter_style_integer(value)?.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

fn counter_style_integer(value: &str) -> Option<i64> {
    if let Ok(integer) = value.parse::<i64>() { return Some(integer); }
    if let Some(integer) = super::calc::parse_css_integer(value) { return Some(i64::from(integer)); }
    let digits = value.strip_prefix('+').or_else(|| value.strip_prefix('-')).unwrap_or(value);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(if value.starts_with('-') { i64::MIN } else { i64::MAX })
}

/// Parse a single CSS selector string into a CssSelector.
pub fn parse_selector(s: &str) -> CssSelector {
    parse_selector_impl(s, false, false, false)
}

pub(super) fn parse_selector_for_support(s: &str) -> CssSelector {
    parse_selector_impl(s, true, false, false)
}

fn parse_selector_impl(s: &str, strict_support: bool, inside_has: bool, relative: bool) -> CssSelector {
    let normalized = super::syntax::normalize_input(s);
    let s = normalized.trim();
    let mut parts = Vec::new();
    // Selectors §3.1 — an unrecognised simple selector makes the whole complex
    // selector invalid. Recorded rather than acted on here: whether that kills
    // the rule depends on where the selector sits, and only the caller knows.
    let mut valid = !s.trim().is_empty();
    let mut chars = s.chars().peekable();

    while let Some(&ch) = chars.peek() {
        match ch {
            '/' if chars.clone().nth(1) == Some('*') => {
                chars.next();
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            ' ' | '\t' | '\n' => {
                // Consume all leading whitespace
                skip_selector_trivia(&mut chars);
                // Determine combinator based on the next non-whitespace character
                let next_non_ws = chars.peek().copied();
                match next_non_ws {
                    Some('>') => {
                        chars.next();
                        // Skip any whitespace after the '>'
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::Child));
                    }
                    Some('+') => {
                        chars.next();
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::AdjacentSibling));
                    }
                    Some('~') => {
                        chars.next();
                        skip_selector_trivia(&mut chars);
                        parts.push(SelectorPart::Combinator(Combinator::GeneralSibling));
                    }
                    Some('|') => {
                        chars.next();
                        if chars.peek() == Some(&'|') {
                            chars.next();
                            skip_selector_trivia(&mut chars);
                            parts.push(SelectorPart::Combinator(Combinator::Column));
                            valid &= !strict_support; // Recognized, but no column-association matcher.
                        } else {
                            valid = false;
                        }
                    }
                    Some(_) if !parts.is_empty() => {
                        parts.push(SelectorPart::Combinator(Combinator::Descendant));
                    }
                    _ => {}
                }
            }
            // ⛔ Skip the whitespace AFTER the combinator. Without this the
            // space in `"> em"` reaches the whitespace arm below and pushes a
            // SECOND, descendant combinator — `[Child, Descendant, em]` — which
            // matches nothing. It only bit selectors starting with a
            // combinator, because in `div > em` the whitespace arm sees the
            // `>` first and already skips past it; a RELATIVE selector like a
            // `:has(> em)` argument starts with one.
            '>' | '+' | '~' => {
                let c = match ch {
                    '>' => Combinator::Child,
                    '+' => Combinator::AdjacentSibling,
                    _ => Combinator::GeneralSibling,
                };
                chars.next();
                skip_selector_trivia(&mut chars);
                parts.push(SelectorPart::Combinator(c));
            }
            '|' => {
                chars.next();
                if chars.peek() == Some(&'|') {
                    chars.next();
                    skip_selector_trivia(&mut chars);
                    parts.push(SelectorPart::Combinator(Combinator::Column));
                    valid &= !strict_support;
                } else {
                    valid = false;
                }
            }
            '#' => {
                chars.next();
                valid &= starts_css_ident(&chars);
                let id = read_ident(&mut chars);
                parts.push(SelectorPart::Id(id));
            }
            '.' => {
                chars.next();
                valid &= starts_css_ident(&chars);
                let cls = read_ident(&mut chars);
                parts.push(SelectorPart::Class(cls));
            }
            ':' => {
                chars.next();
                let is_elem = chars.peek() == Some(&':');
                if is_elem {
                    chars.next();
                }
                // No current pseudo-element is allowed in :has() arguments.
                valid &= !(inside_has && is_elem);
                valid &= starts_css_ident(&chars);
                let mut name = read_ident(&mut chars).to_ascii_lowercase();
                if !is_elem && name == "-webkit-any-link" && chars.peek() != Some(&'(') {
                    name = "any-link".into();
                }
                // consume optional (...)
                if chars.peek() == Some(&'(') {
                    // Collect balanced args (respecting nested parens)
                    chars.next(); // consume '('
                    let args = read_balanced_parens(&mut chars).unwrap_or_else(|| {
                        valid = false;
                        String::new()
                    });
                    if is_elem && !matches!(name.as_str(), "slotted" | "part") {
                        valid = false;
                    }
                    if !is_elem {
                        match name.as_str() {
                            // `:not()` and `:has()` take a NON-forgiving list —
                            // one unrecognised branch invalidates the selector
                            // that contains them.
                            "not" => {
                                // ⛔ TOP-LEVEL commas only. A plain `split(',')`
                                // tears a nested list apart at its inner commas,
                                // so `:not(iframe, canvas, img)` inside a
                                // `:where(...)` — the modern-reset idiom — parsed
                                // as something far weaker than written.
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has))
                                    .collect();
                                if selectors.is_empty() || selectors.iter().any(|s| !s.valid) {
                                    valid = false;
                                }
                                if selectors.len() == 1 {
                                    parts.push(SelectorPart::Not(Box::new(
                                        selectors.into_iter().next().unwrap(),
                                    )));
                                } else {
                                    // Negate the union while retaining the maximum
                                    // branch specificity, not the sum of branches.
                                    parts.push(SelectorPart::Not(Box::new(CssSelector::new(
                                        vec![SelectorPart::Is(selectors)],
                                    ))));
                                }
                            }
                            // `:is()` and `:where()` take a FORGIVING list
                            // (Selectors §3.5): an unrecognised branch drops
                            // itself and the rest of the list still matches.
                            // That is the whole point of them — `:is(a, :bogus)`
                            // is how a page targets a selector some engines do
                            // not have yet.
                            "is" => {
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has))
                                    .filter(|s| s.valid || strict_support)
                                    .collect();
                                if strict_support && (selectors.is_empty() || selectors.iter().any(|s| !s.valid))
                                {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Is(selectors));
                            }
                            "where" => {
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_real_selector(s, strict_support, inside_has))
                                    .filter(|s| s.valid || strict_support)
                                    .collect();
                                if strict_support && (selectors.is_empty() || selectors.iter().any(|s| !s.valid))
                                {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Where(selectors));
                            }
                            "has" => {
                                valid &= !inside_has;
                                // ⛔ A LIST, split on top-level commas.
                                // `:has(h1, h2)` is "has an h1 OR an h2"; parsing
                                // the argument as one selector turned the comma
                                // into a descendant combinator, so it read as
                                // "has an h1 that contains an h2".
                                let selectors: Vec<CssSelector> = split_selectors(&args)
                                    .into_iter()
                                    .map(|s| parse_selector_impl(s, strict_support, true, true))
                                    .collect();
                                if selectors.is_empty() || selectors.iter().any(|s| !s.valid) {
                                    valid = false;
                                }
                                parts.push(SelectorPart::Has(selectors));
                            }
                            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type"
                                if super::matching::split_nth_of(&args).is_none() =>
                            {
                                if let Some((a, b)) = super::syntax::an_plus_b(&args) {
                                    parts.push(SelectorPart::Nth {
                                        a,
                                        b,
                                        from_end: name.starts_with("nth-last-"),
                                        of_type: name.ends_with("of-type"),
                                    });
                                } else {
                                    valid = false;
                                }
                            }
                            "nth-child" | "nth-last-child" => {
                                if let Some((formula, filter)) = super::matching::split_nth_of(&args) {
                                    let selectors: Vec<_> = split_selectors(filter).into_iter()
                                        .map(|source| parse_real_selector(source, strict_support, inside_has)).collect();
                                    valid &= !selectors.is_empty() && selectors.iter().all(|selector|
                                        selector.valid && !selector.parts.iter().any(|part|
                                            matches!(part, SelectorPart::PseudoElement(_))));
                                    if let Some((a, b)) = super::syntax::an_plus_b(formula) {
                                        parts.push(SelectorPart::NthFiltered {
                                            a, b,
                                            from_end: name == "nth-last-child",
                                            selectors,
                                        });
                                    } else {
                                        valid = false;
                                    }
                                } else {
                                    valid = false;
                                }
                            }
                            _ => {
                                let mut args = args;
                                if matches!(name.as_str(), "host" | "host-context") {
                                    let selectors: Vec<_> = split_selectors(&args).into_iter()
                                        .map(|source| parse_real_selector(source, strict_support, inside_has))
                                        .collect();
                                    valid &= selectors.len() == 1 && selectors.iter().all(|selector|
                                        selector.valid && !selector.parts.iter().any(|part|
                                            matches!(part, SelectorPart::Combinator(_))));
                                    // These arguments are reparsed by the matcher; retain the
                                    // forgiving-list pruning performed in the enclosing context.
                                    args = selectors.iter().map(crate::html::serializer::serialize_selector)
                                        .collect::<Vec<_>>().join(", ");
                                } else if name == "dir" {
                                    if let Some(direction) = super::syntax::keyword_token(&args) {
                                        args = direction.into_owned();
                                        // Other identifiers are valid, with defined never-match
                                        // behavior, rather than an unimplemented selector feature.
                                    } else {
                                        valid = false;
                                    }
                                }
                                if !matches!(name.as_str(), "lang" | "dir" | "host" | "host-context")
                                    || (name == "lang" && !super::language::valid_arguments(&args))
                                    || (matches!(name.as_str(), "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type")
                                        && !super::matching::nth_arguments_valid(&name, &args, strict_support))
                                {
                                    valid = false;
                                }
                                let full_name = format!("{}({})", name, args);
                                parts.push(SelectorPart::PseudoClass(full_name));
                            }
                        }
                    } else if name == "part" {
                        valid &= !strict_support && part_arguments_valid(&args);
                        parts.push(SelectorPart::PseudoElement(format!("part({args})")));
                    } else {
                        let argument = parse_real_selector(&args, strict_support, inside_has);
                        valid &= name == "slotted" && argument.valid
                            && !argument.parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_)))
                            && split_selectors(&args).len() == 1;
                        let full_name = format!("{}({})", name, args);
                        parts.push(SelectorPart::PseudoElement(full_name));
                    }
                } else if is_elem || matches!(name.as_str(), "before" | "after" | "first-line" | "first-letter") {
                    valid &= !inside_has;
                    if simple_pseudo_element(&name).is_none() && name != "-webkit-scrollbar" {
                        valid = false;
                    }
                    parts.push(SelectorPart::PseudoElement(name));
                } else {
                    if !is_known_pseudo_class(&name)
                        || matches!(name.as_str(), "lang" | "dir" | "not" | "is" | "where" | "has"
                            | "host-context" | "state" | "slotted" | "nth-child" | "nth-last-child"
                            | "nth-of-type" | "nth-last-of-type" | "nth-col" | "nth-last-col")
                        || (strict_support && !super::selector::pseudo_class_has_matching_support(&name))
                    {
                        valid = false;
                    }
                    parts.push(SelectorPart::PseudoClass(name));
                }
            }
            '[' => {
                chars.next();
                let mut attr_str = String::new();
                let mut quote = None;
                let mut escaped = false;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if Some(c) == quote {
                        quote = None;
                    } else if quote.is_none() {
                        if c == '/' && chars.peek() == Some(&'*') {
                            attr_str.push_str("/*");
                            chars.next();
                            while let Some(comment) = chars.next() {
                                attr_str.push(comment);
                                if comment == '*' && chars.peek() == Some(&'/') {
                                    attr_str.push('/');
                                    chars.next();
                                    break;
                                }
                            }
                            continue;
                        } else if c == '\'' || c == '"' {
                            quote = Some(c);
                        } else if c == ']' {
                            closed = true;
                            break;
                        }
                    }
                    attr_str.push(c);
                }
                if !closed || quote.is_some() {
                    valid = false;
                }
                if let Some((name, op, value, case_sensitive)) = parse_attr_selector(&attr_str) {
                    parts.push(SelectorPart::Attribute { name, op, value, case_sensitive });
                } else {
                    valid = false;
                }
            }
            '*' => {
                chars.next();
                valid &=
                    parts.is_empty() || matches!(parts.last(), Some(SelectorPart::Combinator(_)));
                // Any-namespace type selectors have exactly the existing tag
                // matcher's semantics. Other namespace constraints do not.
                if chars.peek() == Some(&'|') && chars.clone().nth(1) != Some('|') {
                    chars.next();
                    if chars.peek() == Some(&'*') {
                        chars.next();
                        parts.push(SelectorPart::Universal);
                    } else {
                        valid &= starts_css_ident(&chars);
                        let tag = read_ident(&mut chars);
                        parts.push(SelectorPart::Tag(tag.to_ascii_lowercase()));
                    }
                } else {
                    parts.push(SelectorPart::Universal);
                }
            }
            _ => {
                valid &= starts_css_ident(&chars);
                let tag = read_ident(&mut chars);
                if !tag.is_empty() {
                    valid &= parts.is_empty()
                        || matches!(parts.last(), Some(SelectorPart::Combinator(_)));
                    parts.push(SelectorPart::Tag(tag.to_ascii_lowercase()));
                } else {
                    chars.next(); // skip unknown
                }
            }
        }
    }

    valid &= !parts.is_empty()
        && (relative || !matches!(parts.first(), Some(SelectorPart::Combinator(_))))
        && !matches!(parts.last(), Some(SelectorPart::Combinator(_)))
        && !parts.windows(2).any(|pair| pair.iter().all(|part| matches!(part, SelectorPart::Combinator(_))));
    if let Some(index) = parts.iter().position(|part| matches!(part, SelectorPart::PseudoElement(_))) {
        // The current pseudo rule representation cannot match descendants or
        // additional compound selectors following a pseudo-element.
        valid &= parts[index + 1..].iter().all(|part| matches!(part, SelectorPart::PseudoClass(_)));
    }
    CssSelector::new_checked(parts, valid)
}

fn parse_real_selector(s: &str, strict_support: bool, inside_has: bool) -> CssSelector {
    let mut selector = parse_selector_impl(s, strict_support, inside_has, false);
    selector.valid &= !selector.parts.iter().any(|part| matches!(part, SelectorPart::PseudoElement(_)));
    selector
}

fn skip_selector_trivia(chars: &mut std::iter::Peekable<std::str::Chars>) {
    loop {
        while chars.peek().is_some_and(|ch| ch.is_ascii_whitespace()) {
            chars.next();
        }
        if chars.peek() != Some(&'/') || chars.clone().nth(1) != Some('*') {
            break;
        }
        chars.next();
        chars.next();
        while let Some(ch) = chars.next() {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                break;
            }
        }
    }
}

pub(super) fn starts_css_ident(chars: &std::iter::Peekable<std::str::Chars>) -> bool {
    let mut chars = chars.clone();
    let name_start = |c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
    let valid_escape = |c: Option<char>| c.is_some_and(|c| !matches!(c, '\n' | '\r' | '\x0c'));
    match chars.next() {
        Some('-') => match chars.next() {
            Some('\\') => valid_escape(chars.next()),
            Some(c) => c == '-' || name_start(c),
            None => false,
        },
        Some('\\') => valid_escape(chars.next()),
        Some(c) => name_start(c),
        None => false,
    }
}

pub(super) fn read_ident(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(&c) = chars.peek() {
        if c == '\\' {
            chars.next(); // consume '\'
            if let Some(escaped) = read_css_ident_escape(chars) {
                s.push(escaped);
            }
        } else if c.is_ascii_alphanumeric() || !c.is_ascii() || c == '-' || c == '_' {
            s.push(c);
            chars.next();
        } else {
            break;
        }
    }
    s
}

pub(crate) fn read_css_ident_escape(
    chars: &mut std::iter::Peekable<std::str::Chars>,
) -> Option<char> {
    let &first = chars.peek()?;
    if first == '\n' || first == '\r' || first == '\x0c' {
        return None;
    }

    if first.is_ascii_hexdigit() {
        let mut hex = String::new();
        while hex.len() < 6 {
            let Some(&c) = chars.peek() else {
                break;
            };
            if !c.is_ascii_hexdigit() {
                break;
            }
            hex.push(c);
            chars.next();
        }

        if matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r' | '\x0c')) {
            if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                chars.next();
            }
        }

        return u32::from_str_radix(&hex, 16)
            .ok()
            .filter(|value| *value != 0)
            .and_then(char::from_u32)
            .or(Some('\u{fffd}'));
    }

    chars.next()
}

/// Split a selector list at commas, respecting parentheses nesting.
/// e.g. "body:not(.a,.b) .c, div" → ["body:not(.a,.b) .c", " div"]
pub(crate) fn split_selectors(s: &str) -> Vec<&str> {
    super::syntax::selector_list(s)
}

/// Consume characters until the matching `)` for an already-consumed `(`.
/// Handles nested parens. Returns the content (without the outer parens).
fn read_balanced_parens(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
    let mut s = String::new();
    let mut depth = 1usize;
    let mut quote = None;
    while let Some(c) = chars.next() {
        if c == '\\' {
            s.push(c);
            s.push(chars.next()?);
            continue;
        }
        if Some(c) == quote {
            quote = None;
        } else if quote.is_none() {
            if c == '\'' || c == '"' {
                quote = Some(c);
            } else if c == '/' && chars.peek() == Some(&'*') {
                s.push_str("/*");
                chars.next();
                loop {
                    let c = chars.next()?;
                    s.push(c);
                    if c == '*' && chars.peek() == Some(&'/') {
                        s.push(chars.next()?);
                        break;
                    }
                }
                continue;
            }
        }
        if quote.is_some() || c == '\'' || c == '"' {
            s.push(c);
            continue;
        }
        match c {
            '(' => {
                depth += 1;
                s.push(c);
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(s);
                }
                s.push(c);
            }
            _ => {
                s.push(c);
            }
        }
    }
    None
}

fn parse_attr_selector(source: &str) -> Option<(String, AttrOp, String, Option<bool>)> {
    let skip_trivia = |s: &str| super::syntax::trivia_prefix(s).0;
    let source = &source[skip_trivia(source)..];
    // Unqualified attribute names already mean no namespace (Selectors 4
    // section 6.3.3); the explicit empty prefix is the same operation.
    let source = source.strip_prefix('|').unwrap_or(source);
    let (name, end, function) = super::syntax::name_token(source)?;
    if function { return None; }
    let mut rest = &source[end..];
    rest = &rest[skip_trivia(rest)..];
    if rest.is_empty() {
        return Some((name.into_owned(), AttrOp::Exists, String::new(), None));
    }
    let op = match rest.as_bytes().first()? {
        b'=' => AttrOp::Eq,
        b'~' => AttrOp::Includes,
        b'|' => AttrOp::DashMatch,
        b'^' => AttrOp::StartsWith,
        b'$' => AttrOp::EndsWith,
        b'*' => AttrOp::Contains,
        _ => return None,
    };
    if !matches!(op, AttrOp::Eq) {
        rest = &rest[1..];
    }
    rest = rest.strip_prefix('=')?;
    rest = &rest[skip_trivia(rest)..];
    let (value, end) = if matches!(rest.as_bytes().first(), Some(b'\'' | b'"')) {
        super::syntax::string_token(rest)?
    } else {
        let (value, end, function) = super::syntax::name_token(rest)?;
        if function { return None; }
        (value, end)
    };
    rest = &rest[end..];
    rest = &rest[skip_trivia(rest)..];
    let case_sensitive = if rest.is_empty() {
        None
    } else {
        let flag = super::syntax::keyword_token(rest)?;
        if flag.eq_ignore_ascii_case("i") { Some(false) }
        else if flag.eq_ignore_ascii_case("s") { Some(true) }
        else { return None; }
    };
    Some((name.into_owned(), op, value.into_owned(), case_sensitive))
}

thread_local! {
    /// Layer names in DECLARATION order, for the sheet currently being parsed.
    ///
    /// Order comes from whichever appears first: a `@layer a, b;` statement or
    /// the first `@layer a { … }` block. CSS Cascade 5 §6.4.4.
    static LAYER_ORDER: std::cell::RefCell<Vec<String>> =
        std::cell::RefCell::new(Vec::new());
    static LAYER_DECLARATIONS: std::cell::RefCell<Vec<(String, MediaConditions)>> =
        std::cell::RefCell::new(Vec::new());
}

pub(crate) fn reset_declared_layers() {
    LAYER_ORDER.with(|l| l.borrow_mut().clear());
    LAYER_DECLARATIONS.with(|l| l.borrow_mut().clear());
}

fn next_anonymous_layer_name() -> String {
    LAYER_ORDER.with(|l| format!("__webcore_anonymous_layer_{}", l.borrow().len()))
}

fn qualify_layer_name(parent_layer: &str, name: &str) -> String {
    let name = name.trim();
    if parent_layer.is_empty() || name.is_empty() {
        name.to_string()
    } else {
        format!("{parent_layer}.{name}")
    }
}

fn declare_layer(name: &str, media: &MediaConditions) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    LAYER_DECLARATIONS.with(|l| l.borrow_mut().push((name.to_string(), media.clone())));
    LAYER_ORDER.with(|l| {
        let mut l = l.borrow_mut();
        if !l.iter().any(|n| n == name) {
            l.push(name.to_string());
        }
    });
}

/// The layer names declared so far, in order.
pub fn declared_layers() -> Vec<String> {
    LAYER_ORDER.with(|l| l.borrow().clone())
}

pub(crate) fn declared_layer_events() -> Vec<(String, MediaConditions)> {
    LAYER_DECLARATIONS.with(|l| l.borrow().clone())
}

#[cfg(test)]
mod conditional_selector_follow_up_tests {
    use super::*;

    #[test]
    fn conditional_selector_follow_up_namespace_subset() {
        for source in ["*|p", "*|*", "*|p[|data-kind='yes' i]", ":is(*|p, [|title])"] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in ["svg|rect", "|p", "|*", "[svg|href]", "[*|href]", "*|", "*| p", "[| title]"] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        let rules = parse_stylesheet("@namespace s url(http://www.w3.org/2000/svg); @supports selector(s|rect) { .bad { color:red } } @supports selector(*|p) { .good { color:green } }").unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].original_selector, ".good");
    }

    #[test]
    fn conditional_selector_follow_up_namespace_token_boundaries() {
        for source in [
            "* /**/|p", "*| /**/p", "[| /**/title]", "[* /**/|title]",
            "*|p|q", "*|.probe", "*|#probe", "[|*]", "[|title|other]",
            r"\2a|p", r"[\2a|title]",
        ] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in [
            "*/**/|/**/p", "*/**/|/**/", "[|/**/title]",
            r"*|\70 ", r"[|\74 itle]", r"[\7c title]", r"[|\7c title]",
        ] {
            // A missing local name is still invalid after comments are removed.
            let expected = source != "*/**/|/**/";
            assert_eq!(parse_selector(source).valid, expected, "{source}");
            assert_eq!(supports_condition_matches(&format!("selector({source})")), expected, "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_namespace_forgiving_lists() {
        for unsupported in ["s|p", "|p", "[*|title]", "[s|title]"] {
            let source = format!(":is(.probe, {unsupported})");
            let selector = parse_selector(&source);
            assert!(selector.valid, "{source}");
            assert!(matches!(selector.parts.as_slice(), [SelectorPart::Is(branches)] if branches.len() == 1));
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
            for function in ["not", "has"] {
                let source = format!(":{function}(.probe, {unsupported})");
                assert!(!parse_selector(&source).valid, "{source}");
                assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
            }
            assert!(parse_stylesheet(&format!(".probe, {unsupported} {{ color:red }}")).unwrap().is_empty());
        }
    }

    #[test]
    fn conditional_selector_follow_up_namespace_tokens_control_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .probe { color:red; background-color:white; }
            @supports selector(*/**/|/**/p[|/**/\74 itle]) {
                */**/|/**/p[|/**/\74 itle] { color:green; }
            }
            @supports selector(*| p) { .probe { color:blue; } }
            @supports selector([*|title]) { .probe { color:blue; } }
            .probe:is(.probe, s|p) { background-color:yellow; }
            @supports selector(:is(.probe,s|p)) { .probe { color:blue; } }
            </style><p id=probe class=probe title=ok>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.style.color, Color::rgb(0, 128, 0));
        assert_eq!(node.style.background_color, Color::rgb(255, 255, 0));
        assert_eq!(frame.doc.query_selector_all(r"*/**/|/**/p[|/**/\74 itle]"), vec![id]);
    }

    #[test]
    fn recognized_inert_selectors_preserve_rules_without_claiming_support() {
        for source in ["col || td", "col||td", "x-card::part(button)", "::part(button label)"] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
            let rules = parse_stylesheet(&format!(".plain, {source} {{ color: red }}")).unwrap();
            assert_eq!(rules.len(), 2, "recognized syntax must not invalidate the selector list: {source}");
            if source.contains("::part") {
                assert_eq!(rules[1].pseudo_element, PseudoElement::Ignored);
            } else {
                assert!(rules[1].selectors[0].parts.iter().any(|part|
                    matches!(part, SelectorPart::Combinator(Combinator::Column))));
            }
        }
        for source in ["x-card::part()", "x-card::part(button,label)", "x-card::part(.button)", "x-card::part('button')"] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(parse_stylesheet(&format!(".plain, {source} {{ color: red }}")).unwrap().is_empty());
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("x-card::part(button){color:red}col || td{color:red}");
        sheet.rebuild_index();
        let mut root = WebCore::new("x-card");
        root.children.push(WebCore::new("td"));
        apply_cascade(&mut root, &sheet, None, 16.0);
        assert_ne!(root.style.color, Color::rgb(255, 0, 0));
        assert_ne!(root.children[0].style.color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn legacy_before_attribute_rules_parse_and_materialize_in_full_cascade() {
        for colons in [":", "::"] {
            for filler in [0, 1100] {
                let mut sheet = Stylesheet::default();
                for index in 0..filler {
                    sheet.parse_and_add_author(&format!(".unused-{index}{{color:red}}"));
                }
                sheet.parse_and_add_author(&format!(r#"
                    [class^="glyph-"]{colons}before, [class*=" glyph-"]{colons}before {{
                        font-family: glyphs; display:inline-block; width:1em;
                    }}
                    .glyph-test{colons}before {{content:"\e87a"}}
                "#));
                assert_eq!(sheet.rules.len(), filler + 3);
                sheet.rebuild_index();
                let content = sheet.rules[filler + 2].declarations.get("content")
                    .expect("generated content declaration retained");
                assert!(super::super::apply::content_value_is_valid(content),
                    "generated content must pass validation: {content:?}");
                let mut root = WebCore::new("span");
                root.node_id = 1;
                let mut icon = WebCore::new("i");
                icon.node_id = 2;
                icon.attributes.insert("class", "glyph-test");
                for rule in &sheet.rules[filler..] {
                    assert_eq!(rule.pseudo_element, PseudoElement::Before);
                    assert!(!rule.selectors[0].parts.iter().any(|part|
                        matches!(part, SelectorPart::PseudoElement(_))));
                }
                assert!(sheet.rules[filler].selectors[0].matches_box(&icon));
                root.children.push(icon);
                apply_cascade(&mut root, &sheet, None, 16.0);
                let icon = &root.children[0];
                let before = icon.style.before_style.as_ref().expect("matched pseudo style");
                assert_eq!(before.display, Display::InlineBlock, "{colons} filler={filler}");
                assert_eq!(before.font_family, "glyphs");
                let generated = icon.children.iter().find(|child| child.tag == "::before")
                    .expect("atomic inline pseudo must materialize");
                assert_eq!(generated.text, "\u{e87a}");
                assert_eq!(generated.style.width, CssLength::Em(1.0));
            }
        }
    }

    #[test]
    fn conditional_selector_follow_up_function_arguments() {
        for source in [
            r#":is([title=")"], [title="("])"#,
            r#":not([title="a\")b"])"#,
            r#":lang("en-*")"#,
            r":DIR(\72 tl)",
            ":dir(/* ) */rtl)",
            ":host(:is(.a, .b))", ":host-context(.a)", "slot::slotted(:is(.a,.b))",
            "p:has(> *|span)", "p:has(+ .a)", "p:has(~ .a)",
            "p:nth-child(2n + 1 of *|p, [|title])", "p:before", "p::before:hover",
            r#"p:is([title="::before"], .a)"#, r#"slot::slotted([title=")"] )"#,
            r"p::\62 efore", "p:first-line",
            " /* lead */ p /**/ > /**/ span /**/ ",
        ] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        for source in [
            ":hover(foo)", ":checked()", ":dir()", ":dir(ltr rtl)", ":dir('rtl')",
            ":state(active)", ":nth-col(2n)", ":current(.a)", ":local-link(0)",
            ":host(.a,.b)", ":host(.a > .b)", ":host-context()", ":host-context(.a,.b)",
            "slot::slotted(.a > .b)", "slot::slotted(.a,.b)", "slot::slotted(::before)",
            ":is", ":where", ":not", ":has", ":dir", ":host-context",
            ":not()", ":not(::before)", ":has(:before)", ":is(.a", ":lang('en)",
            "> p", "p >", "p > + span", ":not(> p)", ":nth-child(2 of > p)",
            "p::before > span", "p::before.extra",
        ] {
            assert!(!parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
        // Syntax recognition is retained for valid but unimplemented features.
        assert!(supports_condition_matches("selector(:defined)"));
        for source in [":heading", ":-vendor-probe"] {
            assert!(parse_selector(source).valid, "{source}");
            assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_forgiving_vs_strict() {
        for branch in ["svg|rect", "[*|href]", ":hover(foo)", ":state(active)", "::before", "> p"] {
            for function in ["is", "where"] {
                let source = format!(":{function}(.good, {branch})");
                let selector = parse_selector(&source);
                assert!(selector.valid, "{source}");
                let list = match &selector.parts[0] {
                    SelectorPart::Is(list) | SelectorPart::Where(list) => list,
                    _ => panic!("expected forgiving list"),
                };
                assert_eq!(list.len(), 1, "{source}");
                assert!(!supports_condition_matches(&format!("selector({source})")), "{source}");
                assert!(!parse_selector(&format!(":not(.good, {branch})")).valid);
            }
        }
        assert!(parse_selector(":is(::before)").valid);
        assert!(!supports_condition_matches("selector(:is(::before))"));
        assert!(!supports_condition_matches("selector(:host(:is(.good, :unknown)))"));
        assert!(!supports_condition_matches("selector(slot::slotted(:is(.good, :unknown)))"));
    }

    #[test]
    fn conditional_selector_follow_up_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .sample { color: red; background-color: white; }
            @supports selector(*|p[|title]) {
                *|p[|title]:DIR(\72 tl):is([title=")"], [title="("]) { color: green; }
            }
            .sample:where(.sample, :hover(foo)) { background-color: yellow; }
            @supports selector(:where(.sample, :hover(foo))) { .sample { color: blue; } }
            @supports selector(col || td) { .sample { color: blue; } }
            @namespace s url(http://www.w3.org/2000/svg);
            @supports selector(s|p) { .sample { color: blue; } }
            .sample:not(.missing,#missing) { border-top-color: green; }
            #sample.sample { border-top-color: red; }
            </style><p id=sample class=sample title=")" dir=rtl>Sample</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("sample").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.style.color, Color::rgb(0, 128, 0));
        assert_eq!(node.style.background_color, Color::rgb(255, 255, 0));
        assert_eq!(node.style.border_top_color, Color::rgb(255, 0, 0));
        assert_eq!(frame.doc.query_selector_all(r#"*|p[|title]:dir(\72 tl):is([title=")"] )"#), vec![id]);
    }

    #[test]
    fn conditional_selector_follow_up_unknown_direction_is_valid_and_never_matches() {
        for source in [":dir(sideways)", r":DIR(\73 ideways)", ":dir(/* unknown */future)"] {
            let selector = parse_selector(source);
            assert!(selector.valid, "{source}");
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
            for direction in ["ltr", "rtl", "auto"] {
                let mut node = WebCore::new("p");
                node.attributes.insert("dir", direction);
                assert!(!selector.matches_box(&node), "{source} must never match {direction}");
            }
        }
        for source in [":is(.probe,:dir(sideways))", ":where(:dir(sideways))", ":not(:dir(sideways))"] {
            assert!(supports_condition_matches(&format!("selector({source})")), "{source}");
        }
    }

    #[test]
    fn conditional_selector_follow_up_unknown_direction_query_controls_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            .probe { color: red; }
            @supports selector(:dir(sideways)) { .probe { color: green; } }
            .probe:dir(sideways) { color: blue; }
            @supports selector(:state(active)) { .probe { color: blue; } }
            </style><p id=probe class=probe dir=rtl>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.find_webcore(id).unwrap().style.color, Color::rgb(0, 128, 0));
        assert!(frame.doc.query_selector_all(":dir(sideways)").is_empty());
        assert_eq!(frame.doc.query_selector_all(".probe:not(:dir(sideways))"), vec![id]);
    }

    #[test]
    fn conditional_selector_follow_up_host_argument_specificity_controls_cascade() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            :host-context(#host) { background-color: green; }
            :host(.active) { color: green; background-color: red; }
            :host { color: red; }
        "#);
        let mut host = WebCore::new("x-panel");
        host.attributes.insert("id", "host");
        host.attributes.insert("class", "active");
        super::super::ua_sheet::apply_host_rules(&mut host, &sheet, &HashMap::new(), &[]);
        assert_eq!(host.style.color, Color::rgb(0, 128, 0));
        assert_eq!(host.style.background_color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn conditional_selector_follow_up_slotted_origin_specificity_controls_cascade() {
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author(r#"
            #primary::slotted(.active) { color: green; }
            ::slotted(#assigned) { color: red; }
        "#);
        assert_eq!(sheet.rules[0].specificity, AUTHOR_ORIGIN_BOOST + 111);
        assert_eq!(sheet.rules[1].specificity, AUTHOR_ORIGIN_BOOST + 101);
        sheet.rebuild_index();
        let mut slot = WebCore::new("slot");
        slot.attributes.insert("id", "primary");
        let mut assigned = WebCore::new("span");
        assigned.attributes.insert("id", "assigned");
        assigned.attributes.insert("class", "active");
        assigned.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
        super::super::cascade::apply_slotted_rules_to_projected(&mut assigned, Some(&slot),
            &sheet, None, 400.0, 300.0, &mut Vec::new());
        assert_eq!(assigned.style.color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn conditional_selector_follow_up_escaped_type_branch_controls_cascade() {
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(r#"<style>
            @supports selector(:is(\2a, *)) { :is(\2a, *)#probe { color: green; } }
            #probe { color: red; }
            </style><p id=probe>Probe</p>"#), 400.0, 300.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.find_webcore(id).unwrap().style.color, Color::rgb(0, 128, 0));
    }

    #[test]
    fn webkit_any_link_alias_compiles_to_canonical_parts_in_nested_selectors() {
        for source in [":-webkit-any-link", ":-WEBKIT-ANY-LINK", r":-webkit-any-\6c ink",
            ":not(:-webkit-any-link)", ":is(:-webkit-any-link,:visited,:hover,:active)",
            ":where(:-webkit-any-link)", "main:has(>a:-webkit-any-link)",
            "a:nth-child(2 of :-webkit-any-link)"] {
            let canonical_source = source.replace("-WEBKIT-ANY-LINK", "any-link")
                .replace(r"-webkit-any-\6c ink", "any-link").replace("-webkit-any-link", "any-link");
            let alias = parse_selector(source);
            let canonical = parse_selector(&canonical_source);
            assert!(alias.valid && canonical.valid, "{source}");
            assert_eq!(alias.parts, canonical.parts, "{source}");
            assert_eq!(alias.base_parts, canonical.base_parts, "{source}");
            assert_eq!(alias.specificity(), canonical.specificity(), "{source}");
            assert!(parse_selector_for_support(source).valid, "{source}");
        }
        assert!(!parse_selector("::-webkit-any-link").valid);
        assert!(!parse_selector(":-webkit-any-link(a)").valid);
    }

    #[test]
    fn webkit_any_link_alias_matches_links_negation_and_nonlinks() {
        for (tag, href, link) in [("a", Some("/next"), true), ("a", Some(""), true),
            ("area", Some("#fragment"), true), ("a", None, false),
            ("area", None, false), ("span", Some("/next"), false), ("span", None, false)] {
            let mut node = WebCore::new(tag);
            node.node_id = 1;
            if let Some(href) = href { node.attributes.insert("href", href); }
            for (source, expected) in [(":-webkit-any-link", link),
                (":not(:-webkit-any-link)", !link),
                (":is(:-webkit-any-link,:visited,:hover,:active)", link),
                (":not(:is(:-webkit-any-link,:visited,:hover,:active))", !link)] {
                let selector = parse_selector(source);
                assert!(selector.valid);
                assert_eq!(selector.matches_box(&node), expected, "tag={tag} href={href:?} selector={source}");
            }
        }
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add_author("a:-webkit-any-link{color:red}a:hover::-webkit-scrollbar-thumb{color:blue}a::-webkit-scrollbar-track:hover{color:blue}a:-webkit-any-link,a:hover::-webkit-scrollbar-thumb{color:purple}");
        assert_eq!(sheet.rules.len(), 1, "invalid scrollbar selectors still discard their entire rule lists");
        assert_eq!(sheet.rules[0].selectors[0].parts, parse_selector("a:any-link").parts);
    }
}
