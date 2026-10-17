//! The HTML tokenizer.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;

// ─── Tokenizer ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) enum Token {
    Text(String),
    OpenTag {
        tag: String,
        attrs: crate::dom::attrs::AttrMap,
        self_closing: bool,
    },
    CloseTag {
        tag: String,
    },
    /// Comment DATA, `<!--` and `-->` already stripped.
    Comment(String),
    Doctype(crate::html::doctype::Doctype),
}

pub(crate) struct CompleteToken {
    pub(crate) token: Token,
    pub(crate) end: usize,
    /// Syntactic slash, retained separately from HTML's void-element handling.
    pub(crate) self_closing_syntax: bool,
}

/// Retains delimiter state while the caller appends to an incomplete token.
/// Reset after consumption; offsets are relative to the unconsumed suffix.
#[derive(Default)]
pub(crate) struct TokenScan {
    cursor: usize,
    quote: Option<u8>,
    prev_meaningful: u8,
    comment_cursor: usize,
}

#[cfg(test)]
thread_local! {
    // Conservative work bound: bytes offered to each delimiter search.
    static COMMENT_SEARCH_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl TokenScan {
    fn comment_end(&mut self, html: &str) -> Option<usize> {
        let mut start = self.comment_cursor.max(4).min(html.len());
        while !html.is_char_boundary(start) { start -= 1; }
        let suffix = &html[start..];
        #[cfg(test)]
        COMMENT_SEARCH_BYTES.with(|count| count.set(count.get() + suffix.len()));
        if let Some(end) = suffix.find("-->") {
            return Some(start + end + 3);
        }
        // Only the final two bytes can begin a delimiter completed next feed.
        self.comment_cursor = html.len().saturating_sub(2).max(4);
        while !html.is_char_boundary(self.comment_cursor) { self.comment_cursor -= 1; }
        None
    }

    fn tag_end(&mut self, html: &str) -> Option<usize> {
        let bytes = html.as_bytes();
        self.cursor = self.cursor.max(1);
        while self.cursor < bytes.len() {
            if let Some(quote) = self.quote {
                // Quoted data cannot end a tag. Search the delimiter in bulk,
                // retaining the quote state if the value spans feeds.
                let Some(end) = html[self.cursor..].find(char::from(quote)) else {
                    self.cursor = bytes.len();
                    return None;
                };
                self.cursor += end + 1;
                self.quote = None;
                self.prev_meaningful = quote;
                continue;
            }
            let b = bytes[self.cursor];
            self.cursor += 1;
            if matches!(b, b'\"' | b'\'') && self.prev_meaningful == b'=' {
                self.quote = Some(b);
            } else if b == b'>' {
                return Some(self.cursor);
            }
            if !b.is_ascii_whitespace() {
                self.prev_meaningful = b;
            }
        }
        None
    }
}

/// `html[start..end]`, clamped so a truncated tag cannot build a range that
/// runs backwards.
///
/// `<` and `</` at end-of-input are the cases that bite: the tag "ends" at the
/// end of the string, so `end - 1` lands BEFORE the start of the name and the
/// slice panicked. A browser meets a document cut off mid-tag constantly and
/// must simply stop tokenizing there.
fn tag_slice(html: &str, start: usize, end: usize) -> &str {
    let start = start.min(html.len());
    let end = end.max(start).min(html.len());
    // Both ends must sit on a char boundary or the slice panics on UTF-8.
    let mut s = start;
    while s < html.len() && !html.is_char_boundary(s) {
        s += 1;
    }
    let mut e = end.max(s);
    while e < html.len() && !html.is_char_boundary(e) {
        e += 1;
    }
    &html[s..e]
}

pub(crate) fn tokenize(html: &str) -> Vec<Token> {
    tokenize_with_noscript_policy(html, NoscriptTokenization::Markup)
}

#[derive(Clone, Copy)]
pub(crate) enum NoscriptTokenization {
    Markup,
    /// Compatibility for the opt-in host API that receives untouched source.
    LegacyRawCallback,
}

pub(crate) fn tokenize_with_noscript_policy(html: &str, noscript: NoscriptTokenization) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut i = 0;
    let bytes = html.as_bytes();

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if html[i..].starts_with("<!--") {
                // Carry the DATA. It used to be dropped at the token, which is
                // why no comment could ever reach the tree however the parser
                // was fixed downstream.
                // Search AFTER the `<!--`. Searching the whole slice found the
                // `-->` INSIDE the opener for `<!-->` — the `-` `-` `>` at
                // offset 2 — and built a byte range that ran backwards, which
                // panicked the tokenizer on markup a browser accepts.
                //
                // `<!-->` and `<!--->` are empty comments: §13.2.5.43-45 end
                // the comment on a `>` met in the comment-start states rather
                // than treating it as data.
                let rest = &html[i + 4..];
                let (data, end) = if let Some(r) = rest.strip_prefix('>') {
                    let _ = r;
                    (String::new(), i + 5)
                } else if rest.starts_with("->") {
                    (String::new(), i + 6)
                } else {
                    match rest.find("-->") {
                        Some(e) => (rest[..e].to_string(), i + 4 + e + 3),
                        None => (rest.to_string(), html.len()),
                    }
                };
                tokens.push(Token::Comment(data));
                i = end;
                continue;
            }
            if i + 9 <= bytes.len() && bytes[i..i + 9].eq_ignore_ascii_case(b"<!doctype") {
                let found = html[i..].find('>').map(|e| i + e + 1);
                let end = found.unwrap_or(html.len());
                // The token used to be a unit variant — the name and the two
                // identifiers were read and dropped, which is why `doctype`
                // and `compatMode` had nothing to answer from.
                let inner_end = if found.is_some() { end - 1 } else { end };
                let inner = crate::html::doctype::parse_doctype(&html[i + 9..inner_end]);
                tokens.push(Token::Doctype(inner));
                i = end;
                continue;
            }
            // BOGUS COMMENT (§13.2.5.41). `<!` that is not a comment or a
            // doctype, and `<?`, are comments — not tags. They used to fall
            // through to the generic open-tag path, so `<div><!bogus><p>x</p>`
            // built an ELEMENT named `!bogus` that then swallowed the `<p>` as
            // its child. Everything after a stray `<!` was reparented.
            if i + 1 < bytes.len() && (bytes[i + 1] == b'!' || bytes[i + 1] == b'?') {
                let found = html[i..].find('>').map(|e| i + e + 1);
                let end = found.unwrap_or(html.len());
                // `<!` drops both bytes, `<?` keeps the `?` as data, per spec.
                let data_start = if bytes[i + 1] == b'!' { i + 2 } else { i + 1 };
                let data_end = if found.is_some() { end - 1 } else { end };
                tokens.push(Token::Comment(html[data_start..data_end].to_string()));
                i = end;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                let end = html[i..].find('>').map(|e| i + e + 1).unwrap_or(html.len());
                let inner = tag_slice(html, i + 2, end.saturating_sub(1));
                let tag = inner.trim().to_ascii_lowercase();
                // `</br>` is a `<br>` (HTML §13.2.6.4.7 spells this out: the end
                // tag is a parse error and is HANDLED as the start tag). Pages
                // in the wild write it, and dropping it lost the line break.
                if tag == "br" {
                    tokens.push(Token::OpenTag {
                        tag,
                        attrs: crate::dom::attrs::AttrMap::new(),
                        self_closing: true,
                    });
                } else {
                    tokens.push(Token::CloseTag { tag });
                }
                i = end;
                continue;
            }
            let end = find_tag_end(html, i);
            let tag_src = tag_slice(html, i + 1, end.saturating_sub(1));
            let (tag_src, had_slash) = split_incremental_self_closing_syntax(tag_src.trim());
            let (tag, attrs) = parse_tag_attrs(tag_src);
            // HTML §13.2.6.4.7 in full: "A start tag whose tag name is
            // 'image' — change the token's tag name to 'img' and reprocess."
            // It is not an alias, it is a rename, and pages rely on it.
            let tag = if tag == "image" {
                "img".to_string()
            } else {
                tag
            };
            let is_void = is_void_element(&tag);
            // A trailing `/` on a non-void HTML element is IGNORED — `<div/>x`
            // opens a div and `x` goes INSIDE it. Only foreign content (SVG,
            // MathML) honours self-closing syntax, and only a void element is
            // self-closing on its own. Treating the slash as authoritative made
            // `<div/>` an empty element and put the rest of the document beside
            // it instead of within.
            let self_closing = is_void || (had_slash && is_foreign_content_tag(&tag));
            tokens.push(Token::OpenTag {
                tag: tag.clone(),
                attrs,
                self_closing,
            });
            i = end;
            // Raw text / foreign content elements: content must not be parsed as HTML.
            // <svg> is foreign content — collect everything until </svg> as raw text
            // so inner SVG elements (path, circle, etc.) don't interfere with HTML parsing.
            // RAWTEXT and RCDATA elements: the content is TEXT. `<title>a<b>c`
            // has no `<b>` element in it, and `<textarea><p>x</p>` holds the
            // literal markup as its value — parsing them as HTML built elements
            // no browser has and lost the characters that made up the tags.
            if (matches!(
                tag.as_str(),
                "style" | "script" | "noframes" | "svg" | "title" | "textarea"
            ) || tag == "noscript" && matches!(noscript, NoscriptTokenization::LegacyRawCallback)
            ) && !(self_closing || is_void)
            {
                let close_pat = format!("</{}", tag);
                let raw_end = crate::css::find_case_insensitive(&html[i..], &close_pat)
                    .map(|e| i + e)
                    .unwrap_or(html.len());
                let raw_text = &html[i..raw_end];
                if !raw_text.is_empty() {
                    tokens.push(Token::Text(raw_text.to_string()));
                }
                // Consume the close tag too
                i = raw_end;
                if i < html.len() {
                    let close_end = html[i..].find('>').map(|e| i + e + 1).unwrap_or(html.len());
                    let close_inner = &html[i + 2..close_end.saturating_sub(1)];
                    let close_tag = close_inner.trim().to_ascii_lowercase();
                    tokens.push(Token::CloseTag { tag: close_tag });
                    i = close_end;
                }
            }
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            let text = &html[start..i];
            if !text.is_empty() {
                tokens.push(Token::Text(decode_entities(text)));
            }
        }
    }
    tokens
}

#[cfg(test)]
pub(crate) fn next_complete_token(html: &str) -> Option<CompleteToken> {
    next_complete_token_with_scan(html, &mut TokenScan::default())
}

pub(crate) fn next_complete_token_with_scan(
    html: &str,
    scan: &mut TokenScan,
) -> Option<CompleteToken> {
    let complete = scan_complete_token(html, scan);
    if complete.is_some() {
        *scan = TokenScan::default();
    }
    complete
}

fn scan_complete_token(html: &str, scan: &mut TokenScan) -> Option<CompleteToken> {
    if html.is_empty() {
        return None;
    }
    let bytes = html.as_bytes();
    if bytes[0] != b'<' {
        let end = html.find('<').unwrap_or(html.len());
        if end == 0 {
            return None;
        }
        return Some(CompleteToken {
            token: Token::Text(decode_entities(&html[..end])),
            end,
            self_closing_syntax: false,
        });
    }

    if html.starts_with("<!--") {
        return complete_comment_token(html, scan);
    }
    if html.len() >= 9 && bytes[..9].eq_ignore_ascii_case(b"<!doctype") {
        let end = html.find('>')? + 1;
        let inner = crate::html::doctype::parse_doctype(&html[9..end - 1]);
        return Some(CompleteToken {
            token: Token::Doctype(inner),
            end,
            self_closing_syntax: false,
        });
    }
    if html.len() > 1 && (bytes[1] == b'!' || bytes[1] == b'?') {
        let end = html.find('>')? + 1;
        let data_start = if bytes[1] == b'!' { 2 } else { 1 };
        return Some(CompleteToken {
            token: Token::Comment(html[data_start..end - 1].to_string()),
            end,
            self_closing_syntax: false,
        });
    }
    if html.len() > 1 && bytes[1] == b'/' {
        let end = html.find('>')? + 1;
        let inner = tag_slice(html, 2, end.saturating_sub(1));
        let tag = inner.trim().to_ascii_lowercase();
        if tag == "br" {
            return Some(CompleteToken {
                token: Token::OpenTag {
                    tag,
                    attrs: crate::dom::attrs::AttrMap::new(),
                    self_closing: true,
                },
                end,
                self_closing_syntax: false,
            });
        }
        return Some(CompleteToken {
            token: Token::CloseTag { tag },
            end,
            self_closing_syntax: false,
        });
    }

    let end = scan.tag_end(html)?;
    let tag_src = tag_slice(html, 1, end.saturating_sub(1));
    let (tag_src, had_slash) = split_incremental_self_closing_syntax(tag_src);
    let (tag, attrs) = parse_tag_attrs(tag_src);
    let is_void = is_void_element(&tag);
    let self_closing = is_void || (had_slash && is_foreign_content_tag(&tag));
    Some(CompleteToken {
        token: Token::OpenTag {
            tag,
            attrs,
            self_closing,
        },
        end,
        self_closing_syntax: had_slash,
    })
}

fn split_incremental_self_closing_syntax(source: &str) -> (&str, bool) {
    let bytes = source.as_bytes();
    // Only a final slash can be syntactic. Most tags need no attribute-state
    // pass here; slashes inside quoted values or URLs are handled below.
    if bytes.last() != Some(&b'/') {
        return (source, false);
    }
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == bytes.len() {
            break;
        }
        if bytes[i] == b'/' {
            if i + 1 == bytes.len() {
                return (source[..i].trim_end(), true);
            }
            i += 1;
            continue;
        }
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'/')
        {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
        } else {
            // HTML's unquoted-value state treats '/' as value data, even before '>'.
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
    }
    (source, false)
}

fn complete_comment_token(html: &str, scan: &mut TokenScan) -> Option<CompleteToken> {
    let rest = &html[4..];
    if rest.starts_with('>') {
        Some(CompleteToken {
            token: Token::Comment(String::new()),
            end: 5,
            self_closing_syntax: false,
        })
    } else if rest.starts_with("->") {
        Some(CompleteToken {
            token: Token::Comment(String::new()),
            end: 6,
            self_closing_syntax: false,
        })
    } else {
        scan.comment_end(html).map(|end| CompleteToken {
            token: Token::Comment(html[4..end - 3].to_string()),
            end,
            self_closing_syntax: false,
        })
    }
}

fn find_tag_end_streaming(html: &str, start: usize) -> Option<usize> {
    TokenScan {
        cursor: start + 1,
        ..TokenScan::default()
    }
    .tag_end(html)
}

fn find_tag_end(html: &str, start: usize) -> usize {
    find_tag_end_streaming(html, start).unwrap_or(html.len())
}

fn parse_tag_attrs(s: &str) -> (String, crate::dom::attrs::AttrMap) {
    let mut iter = s.splitn(2, |c: char| c.is_whitespace());
    let tag = iter.next().unwrap_or("").to_ascii_lowercase();
    let rest = iter.next().unwrap_or("").trim();
    let attrs = parse_attrs(rest);
    (tag, attrs)
}

fn parse_attrs(s: &str) -> crate::dom::attrs::AttrMap {
    let mut map = crate::dom::attrs::AttrMap::new();
    let mut i = 0;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && bytes[i] != b'='
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = s[name_start..i].to_ascii_lowercase();
        if name.is_empty() {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            // FIRST occurrence wins. The tokenizer's attribute-name state drops
            // a duplicate rather than overwriting, so `<div CLASS=x class=y>`
            // is `class="x"`. `insert` gave the last one, which is the opposite.
            map.entry_or_default(name);
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let q = bytes[i];
            i += 1;
            let start = i;
            i = s[start..]
                .find(char::from(q))
                .map(|end| start + end)
                .unwrap_or(bytes.len());
            let v = decode_entities_attr(&s[start..i]);
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            decode_entities_attr(&s[start..i])
        };
        map.or_insert(name, value);
    }
    map
}

pub(crate) fn is_void_element(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            // HTML "in frameset": insert a frame, then immediately pop it.
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Elements whose content should be completely suppressed (no box, no text)
/// HTML implicit closing rules (HTML spec §12.2.6.4).
/// Returns true if seeing `new_tag` as an open tag should auto-close `current`.
/// The formatting elements of HTML §13.2.4.3.
///
/// What sets them apart is that closing an ANCESTOR does not end them: when
/// `</b>` in `<b>1<i>2</b>3` implicitly closes the `<i>`, the `<i>` is
/// reconstructed afterwards so `3` is still italic. Nothing else in the parser
/// behaves that way — `<section><span>x</section>y` leaves `y` unwrapped,
/// because `span` is not on this list.
pub(crate) fn is_formatting_element(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "b"
            | "big"
            | "code"
            | "em"
            | "font"
            | "i"
            | "nobr"
            | "s"
            | "small"
            | "strike"
            | "strong"
            | "tt"
            | "u"
    )
}

/// HTML §13.2.4.2's "special" category — the elements that break out of a
/// formatting element rather than nest inside it. Used to find the adoption
/// agency's furthest block.
pub(crate) fn is_special_element(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "applet"
            | "area"
            | "article"
            | "aside"
            | "base"
            | "basefont"
            | "bgsound"
            | "blockquote"
            | "body"
            | "br"
            | "button"
            | "caption"
            | "center"
            | "col"
            | "colgroup"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "embed"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "frame"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "iframe"
            | "img"
            | "input"
            | "keygen"
            | "li"
            | "link"
            | "listing"
            | "main"
            | "marquee"
            | "menu"
            | "meta"
            | "nav"
            | "noembed"
            | "noframes"
            | "noscript"
            | "object"
            | "ol"
            | "p"
            | "param"
            | "plaintext"
            | "pre"
            | "script"
            | "search"
            | "section"
            | "select"
            | "source"
            | "style"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "template"
            | "textarea"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "tr"
            | "track"
            | "ul"
            | "wbr"
            | "xmp"
    )
}

/// Elements whose subtree is FOREIGN content, where XML self-closing syntax
/// (`<circle/>`) is real. HTML elements ignore a trailing slash.
/// Start tags that "in select" handles as `</select>` (HTML §13.2.6.4.16).
/// Everything else stays inside the select.
pub(crate) fn closes_select(tag: &str) -> bool {
    matches!(tag, "input" | "keygen" | "textarea" | "select")
}

fn is_foreign_content_tag(tag: &str) -> bool {
    matches!(tag, "svg" | "math")
}

pub(crate) fn should_auto_close(current: &str, new_tag: &str) -> bool {
    match current {
        // <p> closes when a block-level element opens
        "p" => matches!(
            new_tag,
            "address"
                | "article"
                | "aside"
                | "blockquote"
                | "center"
                | "details"
                | "dialog"
                | "dir"
                | "div"
                | "dl"
                | "fieldset"
                | "figcaption"
                | "figure"
                | "footer"
                | "form"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "header"
                | "hgroup"
                | "hr"
                | "li"
                | "listing"
                | "main"
                | "menu"
                | "nav"
                | "ol"
                | "p"
                | "plaintext"
                | "pre"
                | "search"
                | "section"
                | "summary"
                | "table"
                | "ul"
                | "xmp"
        ),
        // A heading closes on another heading (HTML §13.2.6.4.7: an h1-h6 start
        // tag while one is open is a parse error that pops it).
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            matches!(new_tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
        }
        // <li> closes on another <li>
        "li" => new_tag == "li",
        // <dt> closes on <dt> or <dd>
        "dt" => matches!(new_tag, "dt" | "dd"),
        // <dd> closes on <dt> or <dd>
        "dd" => matches!(new_tag, "dt" | "dd"),
        // <td> closes on <td>, <th>, or end-of-row tags
        "td" => matches!(new_tag, "td" | "th"),
        // <th> closes on <td>, <th>
        "th" => matches!(new_tag, "td" | "th"),
        // <tr> closes on <tr>
        "tr" => new_tag == "tr",
        // <thead>/<tbody>/<tfoot> close on each other
        "thead" | "tbody" | "tfoot" => matches!(new_tag, "thead" | "tbody" | "tfoot"),
        // <option> closes on <option> or <optgroup>
        "option" => matches!(new_tag, "option" | "optgroup"),
        // <optgroup> closes on <optgroup>
        "optgroup" => new_tag == "optgroup",
        // <rt>/<rp> close on <rt>/<rp>
        "rt" | "rp" => matches!(new_tag, "rt" | "rp"),
        // <colgroup> closes on non-col content
        "colgroup" => new_tag != "col",
        // <head> closes when <body> opens
        "head" => new_tag == "body",
        _ => false,
    }
}

pub(crate) fn is_non_visual(tag: &str) -> bool {
    // script/noscript are handled separately (content passed to host hook).
    matches!(tag, "head" | "meta" | "link")
}

#[cfg(test)]
mod incremental_self_closing_tests {
    use super::*;

    fn original_comment_token(html: &str) -> Option<(String, usize)> {
        let rest = html.strip_prefix("<!--")?;
        if rest.starts_with('>') {
            Some((String::new(), 5))
        } else if rest.starts_with("->") {
            Some((String::new(), 6))
        } else {
            rest.find("-->").map(|end| (rest[..end].to_string(), end + 7))
        }
    }

    fn assert_comment_token(actual: Option<CompleteToken>, expected: Option<(String, usize)>) {
        match (actual, expected) {
            (None, None) => {}
            (Some(actual), Some((data, end))) => {
                assert_eq!(actual.end, end);
                assert!(!actual.self_closing_syntax);
                let Token::Comment(actual) = actual.token else { panic!("expected comment"); };
                assert_eq!(actual, data);
            }
            _ => panic!("comment completion differs from the original scanner"),
        }
    }

    #[test]
    fn resumed_comment_scan_preserves_every_split_and_malformed_prefix() {
        for html in [
            "<!-->", "<!--->", "<!---->", "<!--x-->", "<!--x---->",
            "<!--a>b<!--nested-->tail", "<!--a--!>b-->after", "<!--\u{130}\u{1f600}\u{fffd}-->",
            "<!--", "<!---", "<!--x--", "<!--x--!>", "<!--unterminated\u{1f600}",
        ] {
            for split in (0..=html.len()).filter(|&split| html.is_char_boundary(split)) {
                let mut scan = TokenScan::default();
                let first = next_complete_token_with_scan(&html[..split], &mut scan);
                let completed = first.is_some();
                assert_comment_token(first, original_comment_token(&html[..split]));
                if !completed {
                    assert_comment_token(next_complete_token_with_scan(html, &mut scan),
                        original_comment_token(html));
                }
                if completed || original_comment_token(html).is_some() {
                    assert_eq!(scan.comment_cursor, 0);
                    assert_eq!(scan.cursor, 0);
                    assert!(scan.quote.is_none());
                    let next = next_complete_token_with_scan("<div data-v='a>b'>", &mut scan).unwrap();
                    assert!(matches!(next.token, Token::OpenTag { .. }));
                }
            }
            let mut scan = TokenScan::default();
            for end in (0..=html.len()).filter(|&end| html.is_char_boundary(end)) {
                let actual = next_complete_token_with_scan(&html[..end], &mut scan);
                let complete = actual.is_some();
                assert_comment_token(actual, original_comment_token(&html[..end]));
                if complete { break; }
            }
        }
    }

    #[test]
    fn resumed_comment_scan_keeps_full_tokenizer_data_and_streaming_eof_behavior() {
        for body in ["x<y &amp; -- z", "\u{130}\u{1f600}\u{fffd}", "", "x--!>"] {
            for closed in [false, true] {
                let comment = format!("<!--{body}{}", if closed { "-->" } else { "" });
                let tokens = tokenize(&comment);
                assert!(matches!(&tokens[0], Token::Comment(data) if data == body));
                let html = format!("<p>before{comment}{}", if closed { "after</p>" } else { "" });
                let visible = |mutations: Vec<crate::DomMutation>| -> String {
                    mutations.into_iter().filter_map(|mutation| match mutation {
                        crate::DomMutation::AppendText { text, .. } => Some(text), _ => None,
                    }).collect()
                };
                let mut reference = crate::StreamingParser::new("about:comment-oracle");
                let mut expected = reference.feed_str(&html);
                expected.extend(reference.finish());
                let expected = visible(expected);
                for split in html.char_indices().map(|(index, _)| index).chain(std::iter::once(html.len())) {
                    let mut parser = crate::StreamingParser::new("about:comment-oracle");
                    let mut actual = parser.feed_str(&html[..split]);
                    actual.extend(parser.feed_str(&html[split..]));
                    actual.extend(parser.finish());
                    assert_eq!(visible(actual), expected, "closed={closed}, split={split}");
                }
            }
        }
    }

    #[test]
    fn resumed_comment_scan_is_linear_across_large_incremental_feeds() {
        let body = "text--\u{1f600}".repeat(800_000);
        let html = format!("<!--{body}-->");
        for chunk_size in [1024, 4096, 16384] {
            COMMENT_SEARCH_BYTES.with(|count| count.set(0));
            let mut scan = TokenScan::default();
            let mut end = 0;
            let mut feeds = 0;
            while end < html.len() {
                end = (end + chunk_size).min(html.len());
                while !html.is_char_boundary(end) { end -= 1; }
                feeds += 1;
                let complete = next_complete_token_with_scan(&html[..end], &mut scan);
                if end < html.len() {
                    assert!(complete.is_none());
                } else {
                    assert_comment_token(complete, Some((body.clone(), html.len())));
                }
            }
            let bytes = COMMENT_SEARCH_BYTES.with(|count| count.replace(0));
            assert!(bytes >= html.len() - 4, "counter must include the comment body");
            assert!(bytes <= html.len() - 4 + 5 * feeds,
                "{chunk_size}-byte feeds searched {bytes} bytes in {} input bytes", html.len());
            assert_eq!(scan.comment_cursor, 0);
            assert_eq!(scan.cursor, 0);
            assert!(scan.quote.is_none());
        }
    }

    fn scalar_tag_end(html: &str) -> Option<usize> {
        let mut quote = None;
        let mut previous = 0;
        for (i, &b) in html.as_bytes().iter().enumerate().skip(1) {
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if matches!(b, b'\"' | b'\'') && previous == b'=' {
                quote = Some(b);
            } else if b == b'>' {
                return Some(i + 1);
            }
            if !b.is_ascii_whitespace() {
                previous = b;
            }
        }
        None
    }

    #[test]
    fn resumed_tag_scan_matches_scalar_quote_rules_and_utf8_boundaries() {
        let alphabet = ["a", "=", " ", "\t", "\"", "'", ">", "/", "\0", "\u{130}"];
        for mut code in 0..alphabet.len().pow(4) {
            let mut html = String::from("<div ");
            for _ in 0..4 {
                html.push_str(alphabet[code % alphabet.len()]);
                code /= alphabet.len();
            }
            html.push('>');
            let mut scan = TokenScan::default();
            for end in (1..=html.len()).filter(|&end| html.is_char_boundary(end)) {
                let expected = scalar_tag_end(&html[..end]);
                assert_eq!(scan.tag_end(&html[..end]), expected, "{html:?} at {end}");
                assert_eq!(find_tag_end_streaming(&html[..end], 0), expected);
                if expected.is_some() {
                    break;
                }
                assert_eq!(scan.cursor, end);
            }
        }
        let binary = String::from_utf8_lossy(&(0..=255).collect::<Vec<u8>>()).into_owned();
        for quote in ['\"', '\''] {
            let html = format!("<div data-binary={quote}{binary}{quote}>after");
            assert_eq!(find_tag_end_streaming(&html, 0), scalar_tag_end(&html));
        }
    }

    #[test]
    fn resumed_tokens_match_fresh_tokens_and_reset_after_each_token() {
        for html in [
            "<div DATA-v = 'a>\u{130}\0/b&amp;c' data-v=ignored/>",
            "<g data-v=x/>",
            "<g data-v='x/'/>",
            "<div \" class='inbox'>",
            "<!-- inbox -->",
            "<!doctype html>",
            "<?bogus>",
            "</div>",
        ] {
            let expected = next_complete_token(html).unwrap();
            for split in (0..html.len()).filter(|&split| html.is_char_boundary(split)) {
                let mut scan = TokenScan::default();
                assert!(next_complete_token_with_scan(&html[..split], &mut scan).is_none());
                let actual = next_complete_token_with_scan(html, &mut scan).unwrap();
                assert_eq!(actual.end, expected.end);
                assert_eq!(actual.self_closing_syntax, expected.self_closing_syntax);
                assert_eq!(
                    format!("{:?}", actual.token),
                    format!("{:?}", expected.token)
                );
                assert_eq!(scan.cursor, 0);
                assert!(scan.quote.is_none());
                let following = next_complete_token_with_scan("<p id=next>", &mut scan).unwrap();
                assert!(matches!(following.token, Token::OpenTag { tag, .. } if tag == "p"));
            }
        }
    }

    #[test]
    fn resumed_long_attribute_scans_only_new_suffix() {
        let mut html = String::from("<div data-payload='>");
        let mut scan = TokenScan::default();
        assert!(next_complete_token_with_scan(&html, &mut scan).is_none());
        for _ in 0..128 {
            html.push_str(&"\u{130}x\0".repeat(256));
            assert!(next_complete_token_with_scan(&html, &mut scan).is_none());
            assert_eq!(scan.cursor, html.len());
            assert_eq!(scan.quote, Some(b'\''));
        }
        html.push_str("' id=ready>");
        let complete = next_complete_token_with_scan(&html, &mut scan).unwrap();
        let Token::OpenTag { attrs, .. } = complete.token else {
            panic!("expected tag")
        };
        assert_eq!(attrs.get("id").map(String::as_str), Some("ready"));
        assert_eq!(scan.cursor, 0);
    }

    /// Read the parent's existing Gmail HTML fixture; no network or CSS/layout.
    #[test]
    #[ignore = "local parser benchmark; set WEBCORE_HTML_BENCH_FIXTURE"]
    fn benchmark_local_gmail_html_parser() {
        use std::hint::black_box;
        use std::time::Instant;

        let path = std::env::var_os("WEBCORE_HTML_BENCH_FIXTURE")
            .expect("set WEBCORE_HTML_BENCH_FIXTURE to the existing local Gmail HTML page");
        let bytes = std::fs::read(path).expect("read local Gmail fixture");
        let html = String::from_utf8_lossy(&bytes);
        assert!(!html.is_empty());
        let iterations = 20;
        let started = Instant::now();
        for _ in 0..iterations {
            black_box(tokenize(black_box(&html)));
        }
        eprintln!(
            "batch tokenizer: {} bytes, {iterations} iterations, {:?}",
            bytes.len(),
            started.elapsed()
        );
        for chunk_size in [4096, 65536] {
            // String boundaries keep timing separate from the existing byte
            // decoder's handling of incomplete UTF-8 network sequences.
            let mut chunks = Vec::new();
            let mut start = 0;
            while start < html.len() {
                let mut end = (start + chunk_size).min(html.len());
                while !html.is_char_boundary(end) {
                    end -= 1;
                }
                chunks.push(&html[start..end]);
                start = end;
            }
            let started = Instant::now();
            let mut mutation_count = 0;
            for _ in 0..iterations {
                let mut parser = crate::html::streaming::StreamingParser::new("");
                for chunk in &chunks {
                    mutation_count += black_box(parser.feed_str(black_box(chunk))).len();
                }
                mutation_count += black_box(parser.finish()).len();
            }
            eprintln!("streaming parser: {chunk_size}-byte chunks, {iterations} iterations, {mutation_count} mutations, {:?}", started.elapsed());
        }
        let started = Instant::now();
        for _ in 0..5 {
            black_box(crate::html::parse_html_with_hooks_defer_cascade(
                black_box(&html),
                "",
                |_, _| {},
            ));
        }
        eprintln!(
            "full HTML tree parser (includes inline CSS, defers cascade): 5 iterations, {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn frame_void_batch_and_incremental_tokens() {
        for markup in ["<frame>", "<FRAME src='child.html'>", "<frame />"] {
            let tokens = tokenize(markup);
            assert!(matches!(&tokens[..], [Token::OpenTag { tag, self_closing: true, .. }] if tag == "frame"));
            assert!(matches!(next_complete_token(markup).unwrap().token,
                Token::OpenTag { tag, self_closing: true, .. } if tag == "frame"));
        }
        assert!(matches!(next_complete_token("<iframe>").unwrap().token,
            Token::OpenTag { self_closing: false, .. }));
    }

    #[test]
    fn frame_void_full_parser_keeps_frameset_siblings() {
        let doc = crate::html::parse_html(
            "<frameset id=root><frame id=a><frameset id=nested><frame id=b><frame id=c></frameset><frame id=d></frameset>",
        );
        let root = doc.root.children.iter().find(|node| node.tag == "frameset").unwrap();
        assert_eq!(root.children.iter().map(|node| node.tag.as_str()).collect::<Vec<_>>(),
            ["frame", "frameset", "frame"]);
        assert_eq!(root.children[1].children.iter().map(|node| node.tag.as_str()).collect::<Vec<_>>(),
            ["frame", "frame"]);
        for frame in [&root.children[0], &root.children[1].children[0], &root.children[1].children[1], &root.children[2]] {
            assert!(frame.children.is_empty());
        }
    }

    #[test]
    fn incremental_tokens_preserve_slash_without_changing_html_self_closing_rules() {
        for markup in ["<rect/>", "<path />", "<div/>"] {
            let complete = next_complete_token(markup).unwrap();
            assert_eq!(complete.end, markup.len());
            assert!(complete.self_closing_syntax);
            assert!(matches!(complete.token, Token::OpenTag { self_closing: false, .. }));
        }
        for markup in ["<rect>", "<rect data-note='/' >", "text", "<!-- / -->", "</rect>"] {
            assert!(!next_complete_token(markup).unwrap().self_closing_syntax);
        }
        assert!(next_complete_token("<rect /").is_none());
        let complete = next_complete_token("<rect />").unwrap();
        assert!(complete.self_closing_syntax);
        let complete = next_complete_token("<svg/>").unwrap();
        assert!(complete.self_closing_syntax);
        assert!(matches!(complete.token, Token::OpenTag { self_closing: true, .. }));
    }

    #[test]
    fn incremental_self_closing_slash_is_not_unquoted_attribute_data() {
        for (markup, expected_value, expected_syntax) in [
            ("<g data-v=x/>", "x/", false),
            ("<g data-v=x//>", "x//", false),
            ("<g data-v=/>", "/", false),
            ("<g data-v=x/ >", "x/", false),
            ("<g data-v=x />", "x", true),
            ("<g data-v=x / >", "x", false),
            ("<g data-v='x'/>", "x", true),
            ("<g data-v=\"x\"/>", "x", true),
            ("<g data-v='x/'/>", "x/", true),
            ("<g data-v='x/'>", "x/", false),
        ] {
            let complete = next_complete_token(markup).unwrap();
            assert_eq!(complete.self_closing_syntax, expected_syntax, "{markup}");
            let Token::OpenTag { attrs, .. } = complete.token else { panic!("expected start tag") };
            assert_eq!(attrs.get("data-v").map(String::as_str), Some(expected_value), "{markup}");
        }
    }
}
