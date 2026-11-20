//! Specified-value canonicalization of `radial-gradient()` preludes
//! (css-images-4 §3.2, CSSOM "serialize a CSS value"), as Chrome 154 stores
//! them for `element.style` and rule declarations (`$S/paint4/rg2.html`):
//!
//! * `ellipse` and `farthest-corner` (the defaults) are dropped, and so is
//!   `circle` when a single length already implies it;
//! * the shape comes before the size (`closest-side circle` → `circle closest-side`);
//! * a centred position (`center`, `50%`, `center center`, `50% 50%`) is
//!   dropped; one keyword or length gains its `center` partner (`top` →
//!   `center top`, `10px` → `10px center`) and keyword pairs are written
//!   horizontal first (`bottom left` → `left bottom`);
//! * the colour interpolation method moves last; keywords are lowercased.
//!
//! Difference: Chrome also drops `in srgb`; that is kept here, since the
//! default interpolation space depends on the stop colours (css-images-4 §3.1).
//! Unrecognised preludes, `-webkit-` gradients and colour stops are untouched.

fn is_length(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if ["calc(", "min(", "max(", "clamp("].iter().any(|prefix| lower.starts_with(prefix)) { return true; }
    if lower == "0" { return true; }
    lower.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        && crate::css::parse_length_checked(token).is_some()
}

fn canonical_position(tokens: &[String]) -> Option<Option<String>> {
    let centred = |token: &str| token == "center" || token == "50%";
    let vertical = |token: &str| matches!(token, "top" | "bottom");
    let horizontal = |token: &str| matches!(token, "left" | "right");
    let valid = |token: &str| centred(token) || vertical(token) || horizontal(token) || is_length(token);
    if !tokens.iter().all(|token| valid(token)) { return None; }
    Some(match tokens {
        [one] if centred(one) => None,
        [one] if vertical(one) => Some(format!("center {one}")),
        [one] => Some(format!("{one} center")),
        [a, b] if centred(a) && centred(b) => None,
        [a, b] if vertical(a) && !vertical(b) && !is_length(b) || horizontal(b) && !horizontal(a) && !is_length(a) =>
            Some(format!("{b} {a}")),
        [_, _] | [_, _, _] | [_, _, _, _] => Some(tokens.join(" ")),
        _ => return None,
    })
}

/// The canonical prelude, `Some("")` when every component is a default, or
/// `None` when `part` is not a prelude this recognises.
fn canonical_prelude(part: &str) -> Option<String> {
    let tokens: Vec<String> = crate::css::property_defs::split_top_level_whitespace(part.trim()).into_iter()
        .map(|token| if is_length(token) { token.to_owned() } else { token.to_ascii_lowercase() })
        .collect();
    if tokens.is_empty() { return None; }
    let (mut shape, mut extent, mut lengths) = (None, None, Vec::new());
    let (mut position, mut interpolation) = (None::<Vec<String>>, None::<Vec<String>>);
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        match token {
            "at" if position.is_none() => {
                let end = tokens[index + 1..].iter().position(|token| token == "in")
                    .map_or(tokens.len(), |offset| index + 1 + offset);
                if end == index + 1 { return None; }
                position = Some(tokens[index + 1..end].to_vec());
                index = end;
                continue;
            }
            // `<color-interpolation-method>` leads or trails the whole
            // shape/size/position group (Chrome rejects `circle in oklab at top`).
            "in" if interpolation.is_none() => {
                tokens.get(index + 1)?;
                let hue = matches!(tokens.get(index + 2).map(String::as_str),
                    Some("shorter" | "longer" | "increasing" | "decreasing"))
                    && tokens.get(index + 3).is_some_and(|token| token == "hue");
                let end = index + if hue { 4 } else { 2 };
                if index != 0 && end != tokens.len() { return None; }
                interpolation = Some(tokens[index..end].to_vec());
                index = end;
                continue;
            }
            "circle" | "ellipse" if shape.is_none() && position.is_none() => shape = Some(token),
            "closest-side" | "farthest-side" | "closest-corner" | "farthest-corner"
                if extent.is_none() && lengths.is_empty() && position.is_none() => extent = Some(token),
            _ if is_length(token) && extent.is_none() && lengths.len() < 2 && position.is_none() =>
                lengths.push(token),
            _ => return None,
        }
        index += 1;
    }
    let mut out = Vec::new();
    match (shape, lengths.as_slice()) {
        (Some("ellipse"), [_]) | (Some("circle"), [_, _]) => return None,
        (_, [one]) => out.push((*one).to_owned()),
        (_, [x, y]) => out.push(format!("{x} {y}")),
        (shape, _) => {
            if shape == Some("circle") { out.push("circle".to_owned()); }
            if let Some(extent) = extent.filter(|extent| *extent != "farthest-corner") {
                out.push(extent.to_owned());
            }
        }
    }
    if let Some(position) = position {
        if let Some(position) = canonical_position(&position)? { out.push(format!("at {position}")); }
    }
    if let Some(interpolation) = interpolation { out.push(interpolation.join(" ")); }
    Some(out.join(" "))
}

fn matching_paren(value: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in value[open..].char_indices() {
        if escaped { escaped = false; continue; }
        match (quote, ch) {
            (_, '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 { return Some(open + index); }
            }
            _ => {}
        }
    }
    None
}

/// Rewrite every `radial-gradient()` / `repeating-radial-gradient()` prelude
/// in a declaration value; `None` when nothing changes.
pub(crate) fn canonical_radial_gradients(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if !lower.contains("radial-gradient(") { return None; }
    let mut out = String::with_capacity(value.len());
    let mut cursor = 0;
    let mut changed = false;
    let mut search = 0;
    while let Some(offset) = lower[search..].find("radial-gradient(") {
        let start = search + offset;
        let open = start + "radial-gradient".len();
        search = open + 1;
        let prefix = &lower[..start];
        // Only a standard function name: `radial-gradient` or `repeating-radial-gradient`.
        let name_start = if prefix.ends_with("repeating-") { start - "repeating-".len() } else { start };
        if lower[..name_start].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_') { continue; }
        let Some(close) = matching_paren(value, open) else { break };
        let inner = &value[open + 1..close];
        let parts = crate::css::value_parse::split_top_level_commas(inner);
        if parts.len() < 3 { continue; }
        let Some(prelude) = canonical_prelude(parts[0]) else { continue; };
        let rest_start = inner.find(',').map_or(inner.len(), |comma| comma + 1);
        let rest = inner[rest_start..].trim_start();
        let replacement = if prelude.is_empty() { rest.to_owned() } else { format!("{prelude}, {rest}") };
        if replacement != inner {
            out.push_str(&value[cursor..open + 1]);
            out.push_str(&replacement);
            cursor = close;
            changed = true;
        }
        search = close;
    }
    if !changed { return None; }
    out.push_str(&value[cursor..]);
    Some(out)
}

/// Chrome stores a hex colour stop as `rgb()`/`rgba()` in a specified
/// gradient (`#f00 10%` → `rgb(255, 0, 0) 10%`) and keeps named colours.
/// Only hex tokens inside a `…gradient(` function change; `url(#id)` and
/// strings are left alone. `None` when nothing changes.
pub(crate) fn specified_gradient_hex_colors(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    if !lower.contains("gradient(") || !value.contains('#') { return None; }
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    // Open functions, innermost last: whether each is a gradient.
    let mut stack: Vec<bool> = Vec::new();
    let (mut quote, mut cursor, mut index, mut changed) = (None::<u8>, 0, 0, false);
    while index < bytes.len() {
        let byte = bytes[index];
        match (quote, byte) {
            (Some(q), b) if b == q => quote = None,
            (Some(_), b'\\') => index += 1,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'(') => {
                let name_start = lower[..index].rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).map_or(0, |i| i + 1);
                let name = &lower[name_start..index];
                if name == "url" {
                    // Skip an unquoted or quoted url() whole.
                    let close = lower[index..].find(')').map_or(bytes.len(), |offset| index + offset);
                    index = close + 1;
                    continue;
                }
                stack.push(name.ends_with("gradient"));
            }
            (None, b')') => { stack.pop(); }
            (None, b'#') if stack.last() == Some(&true)
                && index > 0 && matches!(bytes[index - 1], b' ' | b',' | b'(' | b'\t' | b'\n') => {
                let end = bytes[index + 1..].iter().position(|b| !b.is_ascii_alphanumeric())
                    .map_or(bytes.len(), |offset| index + 1 + offset);
                if let Some(color) = crate::css::value_parse::parse_color(&value[index..end]) {
                    out.push_str(&value[cursor..index]);
                    out.push_str(&if color.a == 255 { format!("rgb({}, {}, {})", color.r, color.g, color.b) } else {
                        // Blink: two decimals when they round-trip the byte, else three.
                        let exact = color.a as f32 / 255.0;
                        let two = (exact * 100.0).round() / 100.0;
                        let alpha = if (two * 255.0).round() as u8 == color.a { two } else { (exact * 1000.0).round() / 1000.0 };
                        format!("rgba({}, {}, {}, {alpha})", color.r, color.g, color.b)
                    });
                    cursor = end;
                    changed = true;
                }
                index = end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    if !changed { return None; }
    out.push_str(&value[cursor..]);
    Some(out)
}

/// The specified form of an image value: Chrome's radial prelude and hex
/// stop canonicalization. `None` when nothing changes.
pub(crate) fn specified_image_value(value: &str) -> Option<String> {
    let radial = canonical_radial_gradients(value);
    let base = radial.as_deref().unwrap_or(value);
    specified_gradient_hex_colors(base).or(radial)
}

#[cfg(test)]
mod tests {
    use super::canonical_radial_gradients as canon;

    #[test]
    fn radial_preludes_canonicalize_like_chrome() {
        for (prelude, expected) in [
            ("ellipse farthest-corner at center", ""), ("circle", "circle"), ("circle farthest-corner", "circle"),
            ("ellipse", ""), ("farthest-corner", ""), ("at center", ""), ("at 50% 50%", ""), ("at 50%", ""),
            ("at left top", "at left top"), ("closest-side circle at 10px 20px", "circle closest-side at 10px 20px"),
            ("10px", "10px"), ("circle 10px", "10px"), ("10px 20px", "10px 20px"),
            ("ellipse 10px 20px at right", "10px 20px at right center"), ("in oklab", "in oklab"),
            ("at left 50%", "at left 50%"), ("at 50% top", "at 50% top"), ("at center top", "at center top"),
            ("at top", "at center top"), ("at bottom left", "at left bottom"), ("at left", "at left center"),
            ("at 10px", "at 10px center"), ("at center 30%", "at center 30%"), ("at top center", "at center top"),
            ("at 0% 0%", "at 0% 0%"), ("circle at center", "circle"), ("ellipse closest-side", "closest-side"),
            ("farthest-side ellipse", "farthest-side"), ("circle farthest-side at center", "circle farthest-side"),
            ("ellipse 10% 20% at center", "10% 20%"), ("circle closest-corner", "circle closest-corner"),
            ("ellipse in oklab", "in oklab"), ("in oklab ellipse", "in oklab"),
            ("circle at top in oklab", "circle at center top in oklab"), ("in hsl longer hue", "in hsl longer hue"),
            ("farthest-corner at 50% 50% in oklab", "in oklab"), ("at right 0% bottom 0%", "at right 0% bottom 0%"),
            ("AT CENTER", ""), ("Circle", "circle"),
        ] {
            let expected = if expected.is_empty() { "radial-gradient(red, blue)".to_owned() }
                else { format!("radial-gradient({expected}, red, blue)") };
            let source = format!("radial-gradient({prelude}, red, blue)");
            assert_eq!(canon(&source).unwrap_or(source.clone()), expected, "{prelude}");
        }
        assert_eq!(canon("repeating-radial-gradient(circle farthest-corner at center, red, blue 10px), radial-gradient(at center, red, blue)").as_deref(),
            Some("repeating-radial-gradient(circle, red, blue 10px), radial-gradient(red, blue)"));
        assert_eq!(canon("radial-gradient(ellipse farthest-corner at center, red, blue) no-repeat").as_deref(),
            Some("radial-gradient(red, blue) no-repeat"));
        for untouched in ["-webkit-radial-gradient(center, ellipse cover, red, blue)", "radial-gradient(red, blue)",
            "radial-gradient(red 10%, blue)", "url(a.png)", "radial-gradient(circle in oklab at top, red, blue) x"] {
            assert_eq!(canon(untouched), None, "{untouched}");
        }
    }
}
