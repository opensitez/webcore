//! `CSSContainerRule.conditionText` (css-conditional-5 §6.1, cssom-1
//! serialization): `@container` preludes in canonical form. Known parts
//! serialize canonically (keywords and feature names lowercase, one space
//! around range operators and after `:`/`,`); `<general-enclosed>` keeps
//! its source text verbatim, as Chrome 156 does (WPT
//! `container-queries/at-container-serialization`,
//! `css-anchor-position/container-queries/at-container-anchored-serialization`).
//! `style()` and `scroll-state()` keep their collapsed source text.

/// The canonical text of a whole `@container` prelude (its comma branches).
pub(crate) fn serialize_container_prelude(raw: &str) -> String {
    let collapsed = || raw.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    let branches = super::value_parse::split_top_level_commas(raw);
    let mut out = Vec::with_capacity(branches.len());
    for branch in branches {
        let tokens = super::syntax::split_component_tokens(branch);
        if tokens.is_empty() { return collapsed(); }
        out.push(branch_text(&tokens).unwrap_or_else(|| tokens.join(" ")));
    }
    out.join(", ")
}

/// `[<container-name>]? <container-query>?`.
fn branch_text(tokens: &[&str]) -> Option<String> {
    let first = tokens[0];
    let named = super::syntax::keyword_token(first).is_some_and(|word|
        !matches!(word.to_ascii_lowercase().as_str(), "not" | "and" | "or"));
    if named {
        if tokens.len() == 1 { return Some(first.to_string()); }
        return Some(format!("{first} {}", query_text(&tokens[1..])?));
    }
    query_text(tokens)
}

/// `not <query-in-parens>` or `<query-in-parens> [and|or <query-in-parens>]*`.
fn query_text(tokens: &[&str]) -> Option<String> {
    let keyword = |token: &str| super::syntax::keyword_token(token).map(|word| word.to_ascii_lowercase());
    if keyword(tokens[0]).as_deref() == Some("not") {
        return (tokens.len() == 2).then(|| Some(format!("not {}", in_parens_text(tokens[1])?))).flatten();
    }
    if tokens.len() % 2 == 0 { return None; }
    let mut out = in_parens_text(tokens[0])?;
    for pair in tokens[1..].chunks(2) {
        let combinator = keyword(pair[0]).filter(|word| word == "and" || word == "or")?;
        out.push_str(&format!(" {combinator} {}", in_parens_text(pair[1])?));
    }
    Some(out)
}

/// One `<query-in-parens>`: a nested query, a size feature, a known function
/// or `<general-enclosed>` (verbatim).
fn in_parens_text(token: &str) -> Option<String> {
    if let Some(inner) = token.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) {
        let tokens = super::syntax::split_component_tokens(inner);
        if tokens.is_empty() { return Some(token.to_string()); }
        if let Some(query) = query_text(&tokens).filter(|_| tokens[0].starts_with('(')
            || super::syntax::keyword_token(tokens[0]).is_some_and(|word| word.eq_ignore_ascii_case("not")))
        {
            return Some(format!("({query})"));
        }
        return Some(size_feature_text(inner).map_or_else(|| token.to_string(), |feature| format!("({feature})")));
    }
    let open = token.find('(')?;
    let name = token[..open].to_ascii_lowercase();
    let body = token[open + 1..].strip_suffix(')')?;
    match name.as_str() {
        "anchored" => Some(anchored_text(body).map_or_else(|| token.to_string(), |query| format!("anchored({query})"))),
        // A known `style()` serializes canonically, its name lowercase (the
        // `assert_implements_style_container_queries` feature test of WPT
        // `cq-testcommon.js` reads `STYLE(--foo: bar)` back as
        // `style(--foo: bar)`; `at-container-style-serialization`). One
        // that does not parse is `<general-enclosed>`, kept verbatim.
        "style" => Some(style_query_text(body).map_or_else(|| token.to_string(), |query| format!("style({query})"))),
        "scroll-state" => Some(token.split_ascii_whitespace().collect::<Vec<_>>().join(" ")),
        _ => Some(token.to_string()),
    }
}

/// The body of `style()`: a `<style-query>` (css-conditional-5 §5.2):
/// `not <style-in-parens>`, `<style-in-parens> [and|or <style-in-parens>]*`
/// or one `<style-feature>`. `None` makes the function `<general-enclosed>`.
fn style_query_text(body: &str) -> Option<String> {
    let tokens = super::syntax::split_component_tokens(body);
    if tokens.is_empty() { return None; }
    let keyword = |token: &str| super::syntax::keyword_token(token).map(|word| word.to_ascii_lowercase());
    if tokens[0].starts_with('(') || keyword(tokens[0]).as_deref() == Some("not") {
        if keyword(tokens[0]).as_deref() == Some("not") {
            return (tokens.len() == 2 && tokens[1].starts_with('('))
                .then(|| format!("not {}", style_in_parens_text(tokens[1])));
        }
        if tokens.len() % 2 == 0 { return None; }
        let mut out = style_in_parens_text(tokens[0]);
        // `and` and `or` do not mix without parentheses.
        let first = tokens.get(1).and_then(|token| keyword(token));
        for pair in tokens[1..].chunks(2) {
            let combinator = keyword(pair[0]).filter(|word| (word == "and" || word == "or")
                && Some(word) == first.as_ref())?;
            if !pair[1].starts_with('(') { return None; }
            out.push_str(&format!(" {combinator} {}", style_in_parens_text(pair[1])));
        }
        return Some(out);
    }
    style_feature_text(body)
}

/// `( <style-query> )`, `( <style-feature> )` or `<general-enclosed>`
/// (verbatim, as WPT `at-container-style-serialization` expects for
/// `( prop: val  )` with an unknown property).
fn style_in_parens_text(token: &str) -> String {
    let Some(inner) = token.strip_prefix('(').and_then(|rest| rest.strip_suffix(')')) else {
        return token.to_string();
    };
    let tokens = super::syntax::split_component_tokens(inner);
    let nested = tokens.first().is_some_and(|first| first.starts_with('(')
        || super::syntax::keyword_token(first).is_some_and(|word| word.eq_ignore_ascii_case("not")));
    let text = if nested { style_query_text(inner) } else { style_feature_text(inner) };
    text.map_or_else(|| token.to_string(), |text| format!("({text})"))
}

/// A `<style-feature>`: `name: value` (an empty value serializes as
/// `name: `), a bare name, or a style range. A custom property's value keeps
/// its inner white space (WPT: `style(--foo: bar   baz)`); a name must be a
/// custom property or a known one, else the feature is `<general-enclosed>`.
fn style_feature_text(source: &str) -> Option<String> {
    let tokens = super::syntax::split_component_tokens(source);
    let name_text = |token: &str| -> Option<String> {
        let name = super::syntax::keyword_token(token)?;
        if name.starts_with("--") { return Some(token.trim().to_string()); }
        let lower = name.to_ascii_lowercase();
        (super::properties::resolve(&lower) != super::properties::PropertyId::Unknown).then_some(lower)
    };
    if let Some(colon) = tokens.iter().position(|token| *token == ":") {
        if colon != 1 { return None; }
        let name = name_text(tokens[0])?;
        let after = tokens[colon].as_ptr() as usize - source.as_ptr() as usize + 1;
        let value = source[after..].trim_matches(|ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{C}'));
        let value = if name.starts_with("--") { value.to_string() }
            else { value.split_ascii_whitespace().collect::<Vec<_>>().join(" ") };
        return Some(format!("{name}: {value}"));
    }
    if tokens.iter().any(|token| matches!(*token, "<" | ">" | "=")) {
        let mut parts: Vec<String> = Vec::new();
        let mut pending_op = String::new();
        for token in tokens {
            if matches!(token, "<" | ">" | "=") { pending_op.push_str(token); continue; }
            if !pending_op.is_empty() {
                if !matches!(pending_op.as_str(), "<" | "<=" | ">" | ">=" | "=") || parts.is_empty() { return None; }
                parts.push(std::mem::take(&mut pending_op));
            } else if !parts.is_empty() {
                return None;
            }
            parts.push(token.to_string());
        }
        return (pending_op.is_empty() && parts.len() >= 3).then(|| parts.join(" "));
    }
    match tokens.as_slice() {
        [single] => name_text(single),
        _ => None,
    }
}

/// `CSSContainerRule.conditions` (css-conditional-5 §6.1): each comma
/// branch of an `@container` prelude as (`name`, `query`), in canonical
/// form; an absent part is the empty string.
pub(crate) fn container_conditions(prelude: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for branch in super::value_parse::split_top_level_commas(prelude) {
        let tokens = super::syntax::split_component_tokens(branch);
        if tokens.is_empty() { continue; }
        let named = super::syntax::keyword_token(tokens[0]).is_some_and(|word|
            !matches!(word.to_ascii_lowercase().as_str(), "not" | "and" | "or"));
        let (name, query) = if named { (tokens[0].to_string(), &tokens[1..]) } else { (String::new(), &tokens[..]) };
        let query = if query.is_empty() { String::new() }
            else { query_text(query).unwrap_or_else(|| query.join(" ")) };
        out.push((name, query));
    }
    out
}

/// `CSSContainerRule.containerName` and `.containerQuery` (css-conditional-5
/// §6.1): the single condition's parts; empty for a list of several
/// (WPT `container-rule-cssom` "multiple conditions").
pub(crate) fn container_name_and_query(prelude: &str) -> (String, String) {
    let mut conditions = container_conditions(prelude);
    if conditions.len() == 1 { conditions.pop().unwrap_or_default() } else { (String::new(), String::new()) }
}

/// A `<size-feature>`: boolean, `name: value`, or a range.
fn size_feature_text(inner: &str) -> Option<String> {
    let inner = inner.trim();
    if let Some(word) = super::syntax::keyword_token(inner) { return Some(word.to_ascii_lowercase()); }
    if let Some((name, value)) = inner.split_once(':') {
        let name = super::syntax::keyword_token(name)?.to_ascii_lowercase();
        let value = value.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        return (!value.is_empty()).then(|| format!("{name}: {value}"));
    }
    // A range: operands and `<`, `<=`, `>`, `>=`, `=` operators.
    let mut parts: Vec<String> = Vec::new();
    let mut pending_op = String::new();
    for token in super::syntax::split_component_tokens(inner) {
        if matches!(token, "<" | ">" | "=") {
            pending_op.push_str(token);
            continue;
        }
        if !pending_op.is_empty() {
            if !matches!(pending_op.as_str(), "<" | "<=" | ">" | ">=" | "=") || parts.is_empty() { return None; }
            parts.push(std::mem::take(&mut pending_op));
        }
        let operand = super::syntax::keyword_token(token).map_or_else(|| token.to_string(), |word| word.to_ascii_lowercase());
        if parts.last().is_some_and(|last| !matches!(last.as_str(), "<" | "<=" | ">" | ">=" | "=")) {
            // Two operands in a row: one operand spanning several tokens.
            let last = parts.last_mut()?;
            last.push(' ');
            last.push_str(&operand);
        } else {
            parts.push(operand);
        }
    }
    (pending_op.is_empty() && parts.len() >= 3).then(|| parts.join(" "))
}

/// The body of a known `anchored()`; `None` makes it `<general-enclosed>`.
fn anchored_text(body: &str) -> Option<String> {
    let tokens = super::syntax::split_component_tokens(body);
    if tokens.is_empty() { return None; }
    if tokens[0].starts_with('(') || super::syntax::keyword_token(tokens[0]).is_some_and(|word| word.eq_ignore_ascii_case("not")) {
        return anchored_query_text(&tokens);
    }
    anchored_feature_text(body)
}

fn anchored_query_text(tokens: &[&str]) -> Option<String> {
    let keyword = |token: &str| super::syntax::keyword_token(token).map(|word| word.to_ascii_lowercase());
    let in_parens = |token: &str| -> Option<String> {
        let inner = token.strip_prefix('(')?.strip_suffix(')')?;
        Some(format!("({})", anchored_text(inner)?))
    };
    if keyword(tokens[0]).as_deref() == Some("not") {
        return (tokens.len() == 2).then(|| Some(format!("not {}", in_parens(tokens[1])?))).flatten();
    }
    if tokens.len() % 2 == 0 { return None; }
    let mut out = in_parens(tokens[0])?;
    for pair in tokens[1..].chunks(2) {
        let combinator = keyword(pair[0]).filter(|word| word == "and" || word == "or")?;
        out.push_str(&format!(" {combinator} {}", in_parens(pair[1])?));
    }
    Some(out)
}

/// `fallback` or `fallback: <value>`, with the value in canonical form.
fn anchored_feature_text(source: &str) -> Option<String> {
    let (name, value) = match source.split_once(':') {
        Some((name, value)) => (name, Some(value)),
        None => (source, None),
    };
    if !super::syntax::keyword_token(name)?.eq_ignore_ascii_case("fallback") { return None; }
    let Some(value) = value else { return Some("fallback".into()) };
    if !super::scroll_state::anchored_fallback_value_is_known(value.trim()) { return None; }
    let words: Vec<String> = super::syntax::split_component_tokens(value).iter().map(|token|
        if token.starts_with("--") { token.to_string() } else { token.to_ascii_lowercase() }).collect();
    Some(format!("fallback: {}", words.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::serialize_container_prelude as text;

    #[test]
    fn size_queries_serialize_like_wpt() {
        for (raw, expected) in [
            ("(  wiDTh  )", "(width)"), ("(width:100px)", "(width: 100px)"), ("(min-width:  100px)", "(min-width: 100px)"),
            ("(   MAX-WIDTH:100px  )", "(max-width: 100px)"), ("(widTH >= 100px)", "(width >= 100px)"),
            ("(10px <=  width  <=  100px)", "(10px <= width <= 100px)"), ("(100px>WIDTH>10px)", "(100px > width > 10px)"),
            ("(  100px >= width >= 10px  )", "(100px >= width >= 10px)"),
            ("(calc(1em + 1px) >= width >= max(10em, 10px))", "(calc(1em + 1px) >= width >= max(10em, 10px))"),
            ("(width),(height) ,--foo ,--bar", "(width), (height), --foo, --bar"), ("  --NAMe   ", "--NAMe"),
            ("NAMe   (inline-sizE  < 1300px )", "NAMe (inline-size < 1300px)"), ("(width=100px)", "(width = 100px)"),
            ("\\!-name (inline-size > 200px    )", "\\!-name (inline-size > 200px)"),
            ("foo (width > 1px)", "foo (width > 1px)"), ("not (width)", "not (width)"),
            ("((width) AND (height))", "((width) and (height))"),
        ] {
            assert_eq!(text(raw), expected, "{raw}");
        }
    }

    /// WPT `container-queries/at-container-style-serialization` and the
    /// `cq-testcommon.js` feature test (`STYLE(--foo: bar)`).
    #[test]
    fn style_queries_serialize_like_wpt() {
        for (raw, expected) in [
            ("STYLE(--foo: bar)", "style(--foo: bar)"),
            ("style(        --foo:bar)", "style(--foo: bar)"),
            ("STyle(--foo:    )", "style(--foo: )"),
            ("STyle(--foo:)", "style(--foo: )"),
            ("STyle(--foo)", "style(--foo)"),
            (" style(  ( --FOO: BAR) OR ( prop: val  ) )", "style((--FOO: BAR) or ( prop: val  ))"),
            ("style (--foo: bar)", "style (--foo: bar)"),
            ("style(--foo: bar   baz)", "style(--foo: bar   baz)"),
            ("style(--foo:2.100  )", "style(--foo: 2.100)"),
            ("style((--foo: bar))", "style((--foo: bar))"),
            ("style(((--foo: bar)))", "style(((--foo: bar)))"),
            ("style(( (  (( (--foo )) )  )))", "style((((((--foo))))))"),
            ("style((not ((--foo: BAR))))", "style((not ((--foo: BAR))))"),
            ("style(((--FOO: BAR)) and (--bar: foo))", "style(((--FOO: BAR)) and (--bar: foo))"),
            ("style((((--foo) or ((--bar)))) and ((--baz)) and ((not ((--xyzzy)))))",
                "style((((--foo) or ((--bar)))) and ((--baz)) and ((not ((--xyzzy)))))"),
            ("style((((--a: b) or ((b: a)))) and ((--baz)) and ((not ((x: y)))))",
                "style((((--a: b) or ((b: a)))) and ((--baz)) and ((not ((x: y)))))"),
            ("style(--\\{foo  : bar)", "style(--\\{foo: bar)"),
            ("style(100px  > --\\{foo >10px)", "style(100px > --\\{foo > 10px)"),
            ("STYLE(Color: green)", "style(color: green)"),
            ("STYLE(nonsense: 1)", "STYLE(nonsense: 1)"),
        ] {
            assert_eq!(text(raw), expected, "{raw}");
        }
    }

    /// WPT `container-queries/container-rule-cssom`.
    #[test]
    fn container_rule_name_query_and_conditions() {
        use super::{container_conditions, container_name_and_query};
        let pair = |name: &str, query: &str| (name.to_string(), query.to_string());
        assert_eq!(container_name_and_query(&text("Name")), pair("Name", ""));
        assert_eq!(container_name_and_query(&text("(width > 300px)")), pair("", "(width > 300px)"));
        assert_eq!(container_name_and_query(&text("Name (width > 300px)")), pair("Name", "(width > 300px)"));
        assert_eq!(container_name_and_query(&text("style(--x > 0)")), pair("", "style(--x > 0)"));
        assert_eq!(container_name_and_query(&text("STYLE(--foo: bar)")), pair("", "style(--foo: bar)"));
        let several = text("(width > 300px), Name (width < 1000px)");
        assert_eq!(container_name_and_query(&several), pair("", ""));
        assert_eq!(container_conditions(&several),
            vec![pair("", "(width > 300px)"), pair("Name", "(width < 1000px)")]);
    }

    #[test]
    fn anchored_queries_serialize_canonically_or_verbatim() {
        for (raw, expected) in [
            ("anchored(        fallback:--foo)", "anchored(fallback: --foo)"),
            ("ANChoreD(fallback:    )", "ANChoreD(fallback:    )"),
            ("anchoRed(fallback)", "anchored(fallback)"),
            (" anchored(  ( fallback: flip-INLINE) OR ( FALLBACK : --bar  ) )", "anchored((fallback: flip-inline) or (fallback: --bar))"),
            ("anchored (fallback: top right)", "anchored (fallback: top right)"),
        ] {
            assert_eq!(text(raw), expected, "{raw}");
        }
    }
}
