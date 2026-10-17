//! Selectors language-range grammar and RFC 4647 extended filtering.

fn ranges(mut input: &str, mut visit: impl FnMut(&str)) -> bool {
    loop {
        input = &input[super::syntax::trivia_prefix(input).0..];
        let token = if input.starts_with(['\'', '"']) {
            super::syntax::string_token(input)
        } else {
            super::syntax::name_token(input)
                .and_then(|(name, end, function)| (!function).then_some((name, end)))
        };
        let Some((value, end)) = token else {
            return false;
        };
        visit(&value);
        input = &input[end..];
        input = &input[super::syntax::trivia_prefix(input).0..];
        if input.is_empty() {
            return true;
        }
        let Some(tail) = input.strip_prefix(',') else {
            return false;
        };
        input = tail;
    }
}

pub(super) fn valid_arguments(input: &str) -> bool {
    ranges(input, |_| {})
}

pub(super) fn matches(language: Option<&str>, input: &str) -> bool {
    let mut found = false;
    let valid = ranges(input, |range| {
        found |= extended_filter(language.unwrap_or(""), range);
    });
    valid && found
}

fn well_formed(value: &str, wildcard: bool) -> bool {
    value.split('-').enumerate().all(|(index, part)| {
        (wildcard && part == "*")
            || (!part.is_empty()
                && part.len() <= 8
                && part.bytes().all(|b| {
                    if index == 0 {
                        b.is_ascii_alphabetic()
                    } else {
                        b.is_ascii_alphanumeric()
                    }
                }))
    })
}

fn extended_filter(language: &str, range: &str) -> bool {
    if range.is_empty() {
        return language.is_empty();
    }
    if !well_formed(language, false) || !well_formed(range, true) {
        return false;
    }
    let mut tag = language.split('-');
    let mut wanted = range.split('-');
    let first = wanted.next().unwrap();
    if first != "*" && !first.eq_ignore_ascii_case(tag.next().unwrap()) {
        return false;
    }
    if first == "*" {
        tag.next();
    }
    for subtag in wanted {
        if subtag == "*" {
            continue;
        }
        loop {
            let Some(actual) = tag.next() else {
                return false;
            };
            if actual.eq_ignore_ascii_case(subtag) {
                break;
            }
            // Extension/private-use singleton boundaries must not be skipped.
            if actual.len() == 1 {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_ranges_follow_subtag_and_singleton_boundaries() {
        for tag in ["de", "de-DE", "de-Latn-DE", "de-Latf-DE", "de-Latn-DE-1996"] {
            assert!(matches(Some(tag), "de"));
        }
        assert!(matches(Some("DE-latn-de"), "fr, \"de-*-DE\""));
        assert!(matches(Some("de-Latn-DE"), r"\*-Latn"));
        assert!(matches(Some("de-DE"), "\"de-*-DE\""));
        assert!(!matches(Some("de-x-DE"), "\"de-*-DE\""));
        assert!(!matches(Some("deva"), "de"));
        assert!(!matches(Some("en_US"), "\"*\""));
        assert!(matches(Some("und"), "\"*\""));
        assert!(!matches(None, "\"*\""));
        assert!(matches(None, "\"\""));
        assert!(matches(Some(""), "\"\""));
        assert!(!matches(Some("en"), "\"\""));
        assert!(matches(Some("fr"), r"en, \66 r"));
        assert!(!matches(Some("en"), "en,"));
        assert!(!matches(Some("en"), "en, *"));
        assert!(!matches(Some("en"), "en fr"));
        assert!(!matches(Some("aa"), "\"\u{00e5}\u{00e5}\""));
    }
}
