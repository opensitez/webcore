//! WPT `css/*/parsing/*.html` declaration validity: every literal
//! `test_invalid_value(prop, value)` must be rejected by the declaration
//! grammar the stylesheet parser, `@supports` and CSSOM share, and every
//! literal `test_valid_value(prop, value)` accepted. Properties this engine
//! does not know are skipped.
//!
//! `wpt_parsing_validity_report` and `wpt_invalid_values_overwrite_report`
//! (ignored) print every mismatch for triage, the latter for invalid values
//! that still overwrite an earlier valid declaration in a style sheet.

use std::path::{Path, PathBuf};

fn css_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/css")
}

/// Parse one JS string literal (`'…'`, `"…"` or a template without `${}`)
/// at the start of `src`; returns the value and the rest.
fn js_string(src: &str) -> Option<(String, &str)> {
    let src = src.trim_start();
    let quote = src.chars().next().filter(|c| matches!(c, '\'' | '"' | '`'))?;
    let mut out = String::new();
    let mut chars = src[1..].char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, e) = chars.next()?;
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'f' => out.push('\x0c'),
                    '0' => out.push('\0'),
                    'u' => {
                        let rest = &src[1 + i + 2..];
                        let (hex, len) = if let Some(braced) = rest.strip_prefix('{') {
                            let end = braced.find('}')?;
                            (&braced[..end], end + 2)
                        } else { (rest.get(..4)?, 4) };
                        out.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
                        for _ in 0..len { chars.next(); }
                    }
                    '\n' => {}
                    other => out.push(other),
                }
            }
            '$' if quote == '`' && src[1 + i..].starts_with("${") => return None,
            c if c == quote => return Some((out, &src[1 + i + 1..])),
            c => out.push(c),
        }
    }
    None
}

/// `(file, property, value)` for every literal call of `function`, plus the
/// `image-set-parsing.html` helper `<function>_variants`, which also tests
/// the `-webkit-` prefixed value.
fn calls(function: &str) -> Vec<(String, String, String)> {
    let mut found = literal_calls(function);
    for (file, property, value) in literal_calls(&format!("{function}_variants")) {
        found.push((file.clone(), property.clone(), format!("-webkit-{value}")));
        found.push((file, property, value));
    }
    found
}

fn literal_calls(function: &str) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    let Ok(dirs) = std::fs::read_dir(css_root()) else { return found };
    let mut dirs: Vec<PathBuf> = dirs.filter_map(|e| e.ok().map(|e| e.path().join("parsing"))).collect();
    // `image-set()` parsing tests live beside its rendering tests.
    dirs.push(css_root().join("css-images/image-set"));
    dirs.sort();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "html")).collect();
        files.sort();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let needle = format!("{function}(");
            let mut rest = text.as_str();
            while let Some(at) = rest.find(&needle) {
                rest = &rest[at + needle.len()..];
                let Some((property, after)) = js_string(rest) else { continue };
                let Some(after) = after.trim_start().strip_prefix(',') else { continue };
                let Some((value, _)) = js_string(after) else { continue };
                found.push((short(&file), property, value));
            }
        }
    }
    found
}

fn short(file: &Path) -> String {
    file.strip_prefix(css_root()).unwrap_or(file).display().to_string()
}

fn known(property: &str) -> bool {
    property.starts_with("--")
        || crate::css::properties::resolve(&property.to_ascii_lowercase()) != crate::css::properties::PropertyId::Unknown
}

/// Invalid values this engine accepts and valid values it rejects.
fn mismatches() -> (Vec<String>, Vec<String>, usize, usize) {
    let mut accepted = Vec::new();
    let mut checked_invalid = 0;
    for (file, property, value) in calls("test_invalid_value") {
        if !known(&property) { continue; }
        checked_invalid += 1;
        if crate::css::parser::declaration_is_valid(&property.to_ascii_lowercase(), &value) {
            accepted.push(format!("{file}: {property}: {value:?}"));
        }
    }
    let mut rejected = Vec::new();
    let mut checked_valid = 0;
    for (file, property, value) in calls("test_valid_value") {
        if !known(&property) { continue; }
        checked_valid += 1;
        if !crate::css::parser::declaration_is_valid(&property.to_ascii_lowercase(), &value) {
            rejected.push(format!("{file}: {property}: {value:?}"));
        }
    }
    (accepted, rejected, checked_invalid, checked_valid)
}

#[test]
#[ignore = "triage report over the WPT corpus"]
fn wpt_parsing_validity_report() {
    let (accepted, rejected, invalid, valid) = mismatches();
    for line in &accepted { println!("ACCEPTS-INVALID {line}"); }
    for line in &rejected { println!("REJECTS-VALID {line}"); }
    println!("invalid accepted: {}/{invalid}; valid rejected: {}/{valid}", accepted.len(), rejected.len());
}

#[test]
fn js_string_literals_decode_escapes() {
    assert_eq!(js_string(r#""a\"b", x"#).map(|(s, r)| (s, r.to_owned())), Some(("a\"b".into(), ", x".into())));
    assert_eq!(js_string(r"'é\\'").map(|(s, _)| s), Some("é\\".into()));
    assert_eq!(js_string("`${x}`"), None);
}

/// Invalid WPT values that still overwrite an earlier valid declaration in a
/// style sheet: `#b { prop: V; prop: X }` must compute like `#a { prop: V }`,
/// where `V` is the first WPT valid value for the property.
fn overwrites() -> Vec<String> {
    let mut valid: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (_, property, value) in calls("test_valid_value") {
        if known(&property) && !value.contains(['{', '}', ';', '<']) {
            valid.entry(property.to_ascii_lowercase()).or_insert(value);
        }
    }
    let mut found = Vec::new();
    for (file, property, invalid) in calls("test_invalid_value") {
        let property = property.to_ascii_lowercase();
        if property.starts_with("--") || !known(&property) || invalid.contains(['{', '}', ';', '<']) { continue; }
        let Some(value) = valid.get(&property) else { continue };
        if !crate::css::parser::declaration_is_valid(&property, value) { continue; }
        // css-counter-styles-3 §4 takes `<image>` symbols in `symbols()`; WPT
        // `list-style-type-invalid` (`symbols(fixed url(…))`) encodes Chrome's
        // strings-only parser. The spec wins (cssgaps row 19712).
        if property == "list-style-type" && invalid.contains("url(") { continue; }
        let mut doc = crate::parse_html(&format!(
            "<!doctype html><style>#a{{{property}:{value}}}#b{{{property}:{value};{property}:{invalid}}}</style><div id=a></div><div id=b></div>"));
        let a = doc.get_element_by_id("a").unwrap();
        let b = doc.get_element_by_id("b").unwrap();
        let (expected, got) = (doc.computed_style_property(a, &property), doc.computed_style_property(b, &property));
        if expected != got {
            found.push(format!("{file}: {property}: {invalid:?} over {value:?}: {got:?} != {expected:?}"));
        }
    }
    found
}

/// css-color-5 §: `light-dark()` is a `<color>` in every colour position of
/// the checked declaration grammar, so the cascade may hold a declaration
/// against that grammar before resolving the function; a branch that is not
/// a colour (or, for `cursor`, not a cursor image) is invalid.
#[test]
fn light_dark_is_a_color_in_every_checked_grammar() {
    let valid = crate::css::parser::declaration_is_valid;
    for property in ["color", "background-color", "border-top-color", "border-color", "border-block-start-color",
        "outline-color", "text-decoration-color", "caret-color", "column-rule-color", "text-emphasis-color",
        "accent-color", "fill", "stroke", "flood-color", "lighting-color", "stop-color", "background",
        "-webkit-text-fill-color", "-webkit-text-stroke-color", "scrollbar-color"]
    {
        let value = if property == "scrollbar-color" { "light-dark(red, blue) light-dark(white, black)" }
            else { "light-dark(red, blue)" };
        assert!(valid(property, value), "{property}: {value}");
        assert!(!valid(property, "light-dark(red, bogus)"), "{property}: light-dark(red, bogus)");
    }
    for (property, value) in [("box-shadow", "1px 1px light-dark(red, blue)"),
        ("text-shadow", "1px 1px light-dark(red, blue)"), ("border", "1px solid light-dark(red, blue)"),
        ("outline", "1px solid light-dark(red, blue)"), ("column-rule", "1px solid light-dark(red, blue)"),
        ("background-image", "linear-gradient(light-dark(red, blue), green)"),
        ("background", "linear-gradient(light-dark(red, blue), green)"),
        ("text-decoration", "underline light-dark(red, blue)"),
        ("text-emphasis", "dot light-dark(red, blue)"),
        ("cursor", "light-dark(url(\"https://example.com/light\"), url(\"https://example.com/dark\")) 5 6, grab")]
    {
        assert!(valid(property, value), "{property}: {value}");
    }
    assert!(!valid("cursor", "light-dark(url(\"https://example.com/\"), linear-gradient(red)), pointer"));
    assert!(!valid("box-shadow", "1px 1px light-dark(red, bogus)"));
}

/// Every WPT-invalid value of a known property drops at parse time, so a
/// style sheet's `prop: valid; prop: invalid` keeps the valid one (css-syntax-3
/// §8). Runs over the local WPT corpus (about six seconds).
#[test]
fn wpt_invalid_values_never_overwrite_earlier_valid_declarations() {
    let found = overwrites();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
#[ignore = "triage report over the WPT corpus"]
fn wpt_invalid_values_overwrite_report() {
    let found = overwrites();
    for line in &found { println!("OVERWRITES {line}"); }
    println!("overwrites: {}", found.len());
}

/// Legacy keyword appliers used to map any unknown (or uppercase) value to
/// the initial keyword, so `position: absolute; position: bogus` came out
/// `static`. Invalid declarations are now dropped and keywords match ASCII
/// case-insensitively. Expected values: Chrome 155.
#[test]
fn legacy_keyword_declarations_drop_invalid_values() {
    let cases = [
        ("position:absolute;position:bogus", "position", "absolute"),
        ("position:ABSOLUTE", "position", "absolute"),
        ("visibility:hidden;visibility:x", "visibility", "hidden"),
        ("overflow:hidden;overflow:hidden junk", "overflow", "hidden"),
        ("overflow:HIDDEN Scroll", "overflow", "hidden scroll"),
        ("overflow:overlay", "overflow", "auto"),
        ("box-sizing:border-box;box-sizing:x", "box-sizing", "border-box"),
        ("writing-mode:tb", "writing-mode", "vertical-rl"),
        ("writing-mode:lr-tb", "writing-mode", "horizontal-tb"),
        ("float:left;float:middle", "float", "left"),
        ("direction:rtl;direction:x", "direction", "rtl"),
        ("text-transform:uppercase;text-transform:upper", "text-transform", "uppercase"),
        ("flex-direction:column;flex-direction:col", "flex-direction", "column"),
        ("text-align:center;text-align:middle", "text-align", "center"),
        ("clear:both;clear:x", "clear", "both"),
        ("pointer-events:none;pointer-events:x", "pointer-events", "none"),
        ("resize:both;resize:x;overflow:auto", "resize", "both"),
        ("object-fit:cover;object-fit:x", "object-fit", "cover"),
        ("user-select:none;user-select:x", "user-select", "none"),
        ("background-color:red;background-color:none", "background-color", "rgb(255, 0, 0)"),
        ("background-color:red;background-color:black white", "background-color", "rgb(255, 0, 0)"),
        ("column-gap:5px;column-gap:-1px", "column-gap", "5px"),
        ("row-gap:5px;row-gap:-10px", "row-gap", "5px"),
        ("animation-direction:reverse;animation-direction:reverse, initial", "animation-direction", "reverse"),
        ("animation-iteration-count:2;animation-iteration-count:-2", "animation-iteration-count", "2"),
        ("border-top-color:red;border-top-color:hsla(1,2,3,4,5)", "border-top-color", "rgb(255, 0, 0)"),
        ("color:red;color:hsla(1,2,3,4,5)", "color", "rgb(255, 0, 0)"),
        ("color:red;color:hsl(120, 30, 50)", "color", "rgb(255, 0, 0)"),
        ("color:hsl(120 30 50)", "color", "rgb(89, 166, 89)"),
        ("color:hsla(120, 30%, 50%, 0.5)", "color", "rgba(89, 166, 89, 0.5)"),
        ("color:hsl(calc(infinity) 100% 50%)", "color", "rgb(255, 0, 0)"),
        // A `<hue>` calculation must type as `<angle>` or `<number>`.
        ("color:red;color:hsl(calc(0.56turn * -0.43turn), 47%, 4884.6%)", "color", "rgb(255, 0, 0)"),
        ("color:red;color:hsl(calc(10px + 1deg) 100% 50%)", "color", "rgb(255, 0, 0)"),
        ("color:hsl(calc(0.25turn * 4 / 2) 100% 50%)", "color", "rgb(0, 255, 255)"),
        ("color:hsl(calc(60 * 2) 100% 50%)", "color", "rgb(0, 255, 0)"),
        ("backface-visibility:hidden;backface-visibility:visible hidden", "backface-visibility", "hidden"),
        ("letter-spacing:2px;letter-spacing:20", "letter-spacing", "2px"),
        ("word-spacing:2px;word-spacing:auto", "word-spacing", "2px"),
        ("text-indent:10px;text-indent:auto", "text-indent", "10px"),
        ("text-indent:10px;text-indent:each-line each-line", "text-indent", "10px"),
        ("text-indent:-5%", "text-indent", "-5%"),
        ("cursor:move;cursor:url(a.png) 1px 2px, copy", "cursor", "move"),
        ("cursor:move;cursor:linear-gradient(red), pointer", "cursor", "move"),
        ("cursor:move;cursor:url(a.png)", "cursor", "move"),
        ("cursor:url(a.png) 1 calc(2 + 0), copy", "cursor", "copy"),
        ("cursor:image-set(\"a.png\" 1x) 5 6, grab", "cursor", "grab"),
        ("cursor:light-dark(url(a.png), url(b.png)) 5 6, Pointer", "cursor", "pointer"),
        ("continue:discard;continue:auto", "continue", "discard"),
        ("block-ellipsis:\"x\";block-ellipsis:auto", "block-ellipsis", "\"x\""),
        ("block-ellipsis:ellipsis", "block-ellipsis", "ellipsis"),
        ("font-synthesis:none;font-synthesis:auto", "font-synthesis", "none"),
        ("clip-path:circle(10px);clip-path:ellipse(closest-side)", "clip-path", "circle(10px)"),
        ("offset-path:none;offset-path:path(nonzero, \"M 0 0 H 100\")", "offset-path", "none"),
        ("border-image-slice:3;border-image-slice:1% fill 2%", "border-image-slice", "3"),
        ("border-image-slice:fill 1% 2%", "border-image-slice", "1% 2% fill"),
        ("grid-row:3;grid-row:2 span first / last", "grid-row-start", "3"),
        ("grid-row-start:span 2 first", "grid-row-start", "span 2 first"),
        ("text-decoration-line:overline;text-decoration-line:underline;text-decoration:overline blue underline", "text-decoration-line", "underline"),
        ("background-image:none;background-image:radial-gradient(at center left 1px, red, blue)", "background-image", "none"),
        ("background-image:none;background-image:conic-gradient(at center left 1px, red, blue)", "background-image", "none"),
        ("font-synthesis:none;font-synthesis:style oblique-only", "font-synthesis", "none"),
        ("font-synthesis:none;font-synthesis:weight weight", "font-synthesis", "none"),
        ("font-synthesis:oblique-only Weight", "font-synthesis", "weight oblique-only"),
        ("font-synthesis:position small-caps style weight", "font-synthesis", "weight style small-caps position"),
        // The last three raw-string appliers that took an invalid value over
        // an earlier valid one (`wpt_invalid_values_overwrite_report`).
        // css-counter-styles-3 §4 (`<image>` symbols are valid; Chrome 155 and WPT
        // `list-style-type-invalid` take strings only).
        ("list-style-type:none;list-style-type:symbols(fixed url(\"https://example.com\"))", "list-style-type", "symbols(fixed url(\"https://example.com\"))"),
        ("list-style-type:symbols(fixed \"a\" \"b\")", "list-style-type", "symbols(fixed \"a\" \"b\")"),
        ("hyphenate-character:auto;hyphenate-character:\"-\" \"=\"", "hyphenate-character", "auto"),
        // A string value serializes quoted, as Chrome 156 returns it.
        ("hyphenate-character:\"\\2010\"", "hyphenate-character", "\"\u{2010}\""),
        ("hyphenate-character:\"-\"", "hyphenate-character", "\"-\""),
        ("cursor:auto;cursor:light-dark(url(\"https://example.com/\"), linear-gradient(red)), pointer", "cursor", "auto"),
        ("cursor:auto;cursor:light-dark(url(\"https://example.com/light\"), url(\"https://example.com/dark\")), pointer", "cursor", "pointer"),
    ];
    // `mix-blend-mode` and `unicode-bidi` have no computed serialization yet;
    // check their stored values.
    for (declarations, check) in [
        ("mix-blend-mode:multiply;mix-blend-mode:x",
            (|s: &crate::ComputedStyle| s.effects.mix_blend_mode == crate::types::MixBlendMode::Multiply) as fn(&crate::ComputedStyle) -> bool),
        ("unicode-bidi:embed;unicode-bidi:x", |s| s.box_.unicode_bidi == crate::types::UnicodeBidi::Embed),
        // The computed value is the decoded string (its serialization is the
        // computed-style owner's: Chrome 155 quotes it, we do not yet).
        ("hyphenate-character:\"\\2010\"", |s| s.text.hyphenate_character.as_deref() == Some("\u{2010}")),
        ("hyphenate-character:\"-\";hyphenate-character:\"-\" \"=\"", |s| s.text.hyphenate_character.as_deref() == Some("-")),
    ] {
        let mut style = crate::ComputedStyle::default();
        for declaration in declarations.split(';') {
            let (property, value) = declaration.split_once(':').unwrap();
            crate::css::apply_property(&mut style, property, value);
        }
        assert!(check(&style), "{declarations}");
    }
    for (declarations, property, expected) in cases {
        for html in [format!("<!doctype html><style>#t{{{declarations}}}</style><div id=t></div>"),
            format!("<!doctype html><div id=t style='{declarations}'></div>")]
        {
            let mut doc = crate::parse_html(&html);
            let t = doc.get_element_by_id("t").unwrap();
            assert_eq!(doc.computed_style_property(t, property), expected, "{html}");
        }
    }
}
