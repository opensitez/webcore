//! Automatic hyphenation for `hyphens: auto` (css-text-3 §5.4).
//!
//! "Correct automatic hyphenation requires a hyphenation resource appropriate
//! to the language of the text being broken. The UA must therefore only
//! automatically hyphenate text for which the content language is known and
//! for which it has an appropriate hyphenation resource."
//!
//! The resource is the platform's own: on macOS, CoreFoundation's
//! hyphenator (`CFStringGetHyphenationLocationBeforeIndex`, what Chrome uses
//! on Apple platforms). No crate and no data file; other platforms have no
//! resource, so `hyphens: auto` hyphenates nothing there, as the spec allows.

use std::collections::HashMap;

/// Chrome's `hyphenate-limit-chars: auto`: words of at least 5 characters,
/// at least 2 before and 2 after the break.
const MIN_WORD: usize = 5;
const MIN_BEFORE: usize = 2;
const MIN_AFTER: usize = 2;
/// Entries per thread; inserts stop at the cap.
const CACHE_CAP: usize = 8192;

/// What `hyphens: auto` hyphenates with: the language and css-text-4 §6.5
/// `hyphenate-limit-chars` (word, before, after; 0 is `auto`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Request {
    pub key: u32,
    pub limits: [u8; 3],
}

impl Request {
    pub(crate) fn of(style: &crate::types::ComputedStyle) -> Self {
        Request { key: style.font.content_hyphenation, limits: style.rare().hyphenate_limit_chars }
    }

    /// The minimum word, before and after lengths, `auto` resolved.
    fn minimums(self) -> (usize, usize, usize) {
        let pick = |value: u8, auto: usize| if value == 0 { auto } else { value as usize };
        (pick(self.limits[0], MIN_WORD), pick(self.limits[1], MIN_BEFORE), pick(self.limits[2], MIN_AFTER))
    }
}

/// The primary language subtag of a BCP 47 tag, lowercased and packed into a
/// `u32` (0: none or malformed). Tags compare case-insensitively (WPT
/// `lang-tag-case-insensitive`: `De-dE`).
pub(crate) fn language_key(tag: &str) -> u32 {
    let primary = tag.trim().split(['-', '_']).next().unwrap_or("");
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return 0;
    }
    primary.bytes().fold(0u32, |key, b| (key << 8) | u32::from(b.to_ascii_lowercase()))
}

fn language_name(key: u32) -> String {
    key.to_be_bytes().iter().filter(|b| **b != 0).map(|b| *b as char).collect()
}

/// A letter of a hyphenatable word: letters and the marks on them.
fn word_char(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch as u32, 0x0300..=0x036f)
}

thread_local! {
    static CACHE: std::cell::RefCell<HashMap<(u32, Box<str>), Box<[u32]>>> =
        std::cell::RefCell::new(HashMap::new());
    static AVAILABLE: std::cell::RefCell<HashMap<u32, bool>> = std::cell::RefCell::new(HashMap::new());
}

/// Whether the platform can hyphenate the language `key`.
pub(crate) fn available(key: u32) -> bool {
    if key == 0 { return false; }
    AVAILABLE.with(|cell| *cell.borrow_mut().entry(key).or_insert_with(|| platform::available(&language_name(key))))
}

/// The hyphenation opportunities in `word` (byte offsets of the character
/// a hyphenated line would start with) under language `key`. Each run of
/// letters is hyphenated on its own, so leading or trailing punctuation
/// (`(example`, `hyphenate!`) and digits do not hide the word inside.
pub(crate) fn opportunities(word: &str, request: Request) -> Vec<usize> {
    let mut out = Vec::new();
    let key = request.key;
    if !available(key) { return out; }
    let mut run_start = None;
    for (at, ch) in word.char_indices().chain(std::iter::once((word.len(), ' '))) {
        if word_char(ch) && at < word.len() {
            run_start.get_or_insert(at);
        } else if let Some(start) = run_start.take() {
            run_opportunities(&word[start..at], request, |rel| out.push(start + rel));
        }
    }
    out
}

/// The block whose items are being collected, for words that continue
/// across element boundaries (`high<span>way</span>`, WPT
/// `hyphens-span-002`): its rendered text, built only when such a word
/// meets `hyphens: auto`. `None` entries shield nested collections
/// (intrinsic measurement) from the enclosing block's text.
pub(crate) struct RootScope;

thread_local! {
    static ROOTS: std::cell::RefCell<Vec<(*const crate::types::WebCore, Option<std::rc::Rc<str>>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

impl RootScope {
    /// `root` must stay alive and unmodified while its items are collected.
    pub(crate) fn enter(root: Option<&crate::types::WebCore>) -> Self {
        ROOTS.with(|roots| roots.borrow_mut().push((root.map_or(std::ptr::null(), |root| root as *const _), None)));
        RootScope
    }
}

impl Drop for RootScope {
    fn drop(&mut self) {
        ROOTS.with(|roots| { roots.borrow_mut().pop(); });
    }
}

fn root_text() -> Option<std::rc::Rc<str>> {
    let (root, text) = ROOTS.with(|roots| roots.borrow().last().map(|(root, text)| (*root, text.clone())))?;
    if root.is_null() { return None; }
    if let Some(text) = text { return Some(text); }
    // SAFETY: `RootScope::enter` callers keep the root alive and unchanged
    // while the scope is active (item collection only reads the tree).
    let text: std::rc::Rc<str> = super::collect_flat_text(unsafe { &*root }).into();
    ROOTS.with(|roots| if let Some(entry) = roots.borrow_mut().last_mut() { entry.1 = Some(text.clone()); });
    Some(text)
}

/// `opportunities` for the word `text[start..end]`, a text node's rendered
/// text at `base` in its block's rendered text. A word whose letters run on
/// into the neighbouring text is hyphenated as the whole run; offset 0 in
/// the result is an opportunity at the element boundary before the word.
pub(crate) fn word_opportunities(text: &str, base: usize, start: usize, end: usize, key: Request) -> Vec<usize> {
    let word = &text[start..end];
    if !available(key.key) { return Vec::new(); }
    let touches_start = start == 0 && word.chars().next().is_some_and(word_char);
    let touches_end = end == text.len() && word.chars().next_back().is_some_and(word_char);
    if (touches_start || touches_end) && let Some(flat) = root_text()
        && flat.get(base..base + text.len()) == Some(text)
    {
        let letters = |chars: &mut dyn Iterator<Item = char>| chars.take_while(|ch| word_char(*ch))
            .map(char::len_utf8).sum::<usize>();
        let lo = base + start - if touches_start { letters(&mut flat[..base].chars().rev()) } else { 0 };
        let hi = base + end + if touches_end { letters(&mut flat[base + end..].chars()) } else { 0 };
        if lo < base + start || hi > base + end {
            return opportunities(&flat[lo..hi], key).into_iter()
                .filter_map(|at| (lo + at).checked_sub(base + start))
                .filter(|&rel| rel < word.len() && (rel > 0 || lo < base + start))
                .collect();
        }
    }
    opportunities(word, key)
}

fn run_opportunities(run: &str, request: Request, mut visit: impl FnMut(usize)) {
    let (min_word, min_before, min_after) = request.minimums();
    let key = request.key;
    let chars = run.chars().count();
    if chars < min_word { return; }
    let cached = CACHE.with(|cell| cell.borrow().get(&(key, Box::from(run))).cloned());
    let points = cached.unwrap_or_else(|| {
        let points: Box<[u32]> = platform::hyphenate(run, &language_name(key)).into_iter()
            .map(|at| at as u32).collect();
        CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.len() < CACHE_CAP { cache.insert((key, Box::from(run)), points.clone()); }
        });
        points
    });
    for &at in points.iter() {
        let at = at as usize;
        let before = run[..at].chars().count();
        if before >= min_before && chars - before >= min_after { visit(at); }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;

    type CFIndex = isize;
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CFRange { location: CFIndex, length: CFIndex }
    const K_CF_NOT_FOUND: CFIndex = -1;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCharacters(alloc: *const c_void, chars: *const u16, len: CFIndex) -> *const c_void;
        fn CFLocaleCreate(alloc: *const c_void, identifier: *const c_void) -> *const c_void;
        fn CFStringIsHyphenationAvailableForLocale(locale: *const c_void) -> u8;
        fn CFStringGetHyphenationLocationBeforeIndex(string: *const c_void, location: CFIndex, limit: CFRange,
            options: usize, locale: *const c_void, character: *mut u32) -> CFIndex;
        fn CFRelease(object: *const c_void);
    }

    /// An owned CoreFoundation object, released on drop.
    struct Owned(*const c_void);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a non-null object this module created (+1 retain).
            if !self.0.is_null() { unsafe { CFRelease(self.0) } }
        }
    }

    fn string(units: &[u16]) -> Owned {
        // SAFETY: `units` is a live UTF-16 buffer of the given length; the
        // string copies it.
        Owned(unsafe { CFStringCreateWithCharacters(std::ptr::null(), units.as_ptr(), units.len() as CFIndex) })
    }

    fn locale(name: &str) -> Owned {
        let id = string(&name.encode_utf16().collect::<Vec<_>>());
        if id.0.is_null() { return Owned(std::ptr::null()); }
        // SAFETY: `id` is a valid CFString; the locale copies what it needs.
        Owned(unsafe { CFLocaleCreate(std::ptr::null(), id.0) })
    }

    pub(super) fn available(name: &str) -> bool {
        let locale = locale(name);
        // SAFETY: a valid CFLocale.
        !locale.0.is_null() && unsafe { CFStringIsHyphenationAvailableForLocale(locale.0) } != 0
    }

    /// Byte offsets in `word` before which it may be hyphenated, ascending.
    pub(super) fn hyphenate(word: &str, name: &str) -> Vec<usize> {
        let units: Vec<u16> = word.encode_utf16().collect();
        let locale = locale(name);
        let text = string(&units);
        if locale.0.is_null() || text.0.is_null() { return Vec::new(); }
        let limit = CFRange { location: 0, length: units.len() as CFIndex };
        let mut found = Vec::new();
        let mut before = units.len() as CFIndex;
        loop {
            // SAFETY: valid string and locale; `before` and `limit` lie in
            // the string; a null character pointer is allowed.
            let at = unsafe { CFStringGetHyphenationLocationBeforeIndex(text.0, before, limit, 0, locale.0,
                std::ptr::null_mut()) };
            if at == K_CF_NOT_FOUND || at <= 0 || at >= before { break; }
            found.push(at as usize);
            before = at;
        }
        found.reverse();
        // UTF-16 offsets to byte offsets; an offset inside a surrogate pair
        // is no character boundary and is dropped.
        let mut out = Vec::with_capacity(found.len());
        let (mut unit, mut wanted) = (0usize, found.into_iter().peekable());
        for (byte, ch) in word.char_indices() {
            while wanted.peek().is_some_and(|&at| at < unit) { wanted.next(); }
            if wanted.peek() == Some(&unit) { out.push(byte); wanted.next(); }
            unit += ch.len_utf16();
        }
        out
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn available(_name: &str) -> bool { false }
    pub(super) fn hyphenate(_word: &str, _name: &str) -> Vec<usize> { Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_keys_ignore_case_and_subtags() {
        assert_eq!(language_key("De-dE"), language_key("de"));
        assert_eq!(language_key("en-US"), language_key("en"));
        assert_eq!(language_key(""), 0);
        assert_eq!(language_key("x"), 0);
        assert_eq!(language_name(language_key("EN")), "en");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn english_words_hyphenate_inside_letter_runs() {
        let en = Request { key: language_key("en"), limits: [0; 3] };
        assert!(available(en.key));
        let points = opportunities("example", en);
        assert!(!points.is_empty(), "example has opportunities");
        assert!(points.iter().all(|&at| at >= 2 && at <= 5));
        // Punctuation around the word does not hide it.
        assert_eq!(opportunities("(example", en), points.iter().map(|at| at + 1).collect::<Vec<_>>());
        assert_eq!(opportunities("example.", en), points);
        assert!(opportunities("1234", en).is_empty());
        assert!(opportunities("Test", en).is_empty(), "under 5 letters");
        assert!(opportunities("example", Request::default()).is_empty(), "no language, no hyphenation");
    }

    /// css-text-4 §6.5 `hyphenate-limit-chars` filters the opportunities
    /// (WPT `hyphenate-limit-chars-001`).
    #[cfg(target_os = "macos")]
    #[test]
    fn hyphenate_limit_chars_filters_opportunities() {
        let with = |limits| opportunities("example", Request { key: language_key("en"), limits });
        assert!(with([8, 0, 0]).is_empty(), "word shorter than 8");
        let auto = with([0; 3]);
        assert!(with([0, 5, 2]).iter().all(|&at| at >= 5));
        assert!(with([0, 2, 4]).iter().all(|&at| 7 - at >= 4));
        assert!(with([0, 2, 2]) == auto);
    }
}
