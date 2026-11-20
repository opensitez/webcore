//! Highlight inheritance and paired defaults for highlight pseudo-elements
//! (css-pseudo-4 §3.5, §3.6).
//!
//! A highlight pseudo (`::selection`) inherits from the same highlight of the
//! parent element, every property counting as inherited, so `unset` means
//! `inherit`. Custom properties and `var()` still come from the originating
//! element (WPT `highlight-cascade-008`). The UA default colours apply as a
//! pair: once a highlight's rules give `color` or `background-color` a value,
//! the other does not take the UA default (paired cascade); `color` then
//! keeps the originating element's colour and `background-color` is
//! `transparent` (WPT `highlight-paired-cascade-001`/`-002`).
use super::*;
use crate::types::*;
use std::sync::Arc;

/// UA highlight colours for `::selection`: the `Highlight`/`HighlightText`
/// system colours, opaque, as the form controls' selection and the WPT
/// references (`active-selection-014`) have them.
pub(crate) const UA_SELECTION_BACKGROUND: Color = Color::rgb(0, 120, 215);
pub(crate) const UA_SELECTION_FOREGROUND: Color = Color::rgb(255, 255, 255);
/// `Mark`/`MarkText`, the UA colours of `::target-text` (Chrome 156).
pub(crate) const UA_TARGET_TEXT_BACKGROUND: Color = Color::rgb(255, 255, 0);
pub(crate) const UA_TARGET_TEXT_FOREGROUND: Color = Color::rgb(0, 0, 0);
/// The interned name `::target-text` rules and paint use. It is not an
/// identifier, so no `::highlight()` name can take it.
pub(crate) const TARGET_TEXT: &str = "::target-text";

/// The UA colour pair `(foreground, background)` of a highlight by name.
pub(crate) fn ua_colors(name: u32) -> Option<(Color, Color)> {
    (lookup(TARGET_TEXT) == Some(name)).then_some((UA_TARGET_TEXT_FOREGROUND, UA_TARGET_TEXT_BACKGROUND))
}

/// The style a highlight with UA colours paints with on an element no rule
/// for it reached.
pub(crate) fn ua_style(colors: (Color, Color)) -> Arc<ComputedStyle> {
    let mut style = ComputedStyle::default();
    style.text.color = colors.0;
    style.background.background_color = colors.1;
    Arc::new(style)
}

/// Which highlight colours a highlight's rules set to something other than
/// `inherit`/`unset` (both of which inherit from the parent highlight).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Declared {
    pub color: bool,
    /// `color: currentcolor`: the colour of the next active highlight below,
    /// or the originating text's (css-pseudo-4 §3.6; WPT `target-text-004`).
    pub color_current: bool,
    pub background: bool,
    /// `background-color: currentcolor`: the highlight's used text colour,
    /// which may come from the highlight below (WPT
    /// `highlight-painting-currentcolor-002`).
    pub background_current: bool,
    /// Either was declared, `inherit`/`unset` included (not `revert`): what
    /// the paired cascade looks at (WPT `highlight-paired-cascade-005`).
    pub paired: bool,
    /// `text-decoration`/`text-decoration-line` was declared: the lines are
    /// the highlight's own, painted over the originating ones even when
    /// they are the same lines (css-pseudo-4 §3.6.2; WPT
    /// `custom-highlight-painting-019`).
    pub lines: bool,
    /// `text-decoration-color` (or the shorthand, which resets it) was
    /// declared; without it, declared lines take `currentcolor`, not the
    /// originating element's decoration colour.
    pub decoration_color: bool,
}

impl Declared {
    /// The flags of `over`'s rules cascaded after `self`'s: a colour `over`
    /// declares decides `currentcolor`, otherwise `self`'s does.
    pub(crate) fn then(self, over: Declared) -> Declared {
        Declared {
            color: self.color || over.color,
            color_current: if over.color { over.color_current } else { self.color_current },
            background: self.background || over.background,
            background_current: if over.background { over.background_current } else { self.background_current },
            paired: self.paired || over.paired,
            lines: self.lines || over.lines,
            decoration_color: self.decoration_color || over.decoration_color,
        }
    }
}

fn inherits(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("inherit") || value.eq_ignore_ascii_case("unset")
}

pub(crate) fn declared(matched: &[(u32, usize, Option<u32>)], rules: &[CssRule]) -> Declared {
    let mut found = Declared::default();
    for &(_, index, _) in matched {
        let Some(rule) = rules.get(index) else { continue };
        // Within a rule the last valid declaration of a property wins
        // (`background-color: red; background-color: revert` reverts; WPT
        // `selection-background-color-revert`).
        let mut color: Option<&str> = None;
        let mut background: Option<&str> = None;
        for (property, value) in rule.declarations.into_iter().chain(&rule.important_declarations) {
            // An invalid declaration (`color: foo`) is dropped at parse
            // time and declares nothing (css-syntax-3 §8.1;
            // WPT css-pseudo/active-selection-053).
            let is_color = property.eq_ignore_ascii_case("color")
                || property.eq_ignore_ascii_case("background-color");
            if is_color && !valid_color_value(value) { continue; }
            if property.eq_ignore_ascii_case("color") {
                color = Some(value);
            } else if property.eq_ignore_ascii_case("background-color")
                || property.eq_ignore_ascii_case("background") {
                background = Some(value);
            } else if property.eq_ignore_ascii_case("all") {
                color = Some(value);
                background = Some(value);
            } else if property.eq_ignore_ascii_case("text-decoration")
                || property.eq_ignore_ascii_case("text-decoration-line") {
                found.lines |= !inherits(value) && !reverts(value);
                found.decoration_color |= property.eq_ignore_ascii_case("text-decoration")
                    && !inherits(value) && !reverts(value);
            } else if property.eq_ignore_ascii_case("text-decoration-color") {
                found.decoration_color |= !inherits(value) && !reverts(value);
            }
        }
        // `revert` rolls back to the UA highlight colours, which the
        // parent highlight (or the UA pair at the root) supplies: it
        // declares nothing. `inherit`/`unset` count for the paired cascade
        // (WPT `highlight-paired-cascade-005`) but set no colour.
        if let Some(value) = color.filter(|value| !reverts(value)) {
            found.paired = true;
            found.color |= !inherits(value);
            found.color_current = !inherits(value) && value.trim().eq_ignore_ascii_case("currentcolor");
        }
        if let Some(value) = background.filter(|value| !reverts(value)) {
            found.paired = true;
            found.background |= !inherits(value);
            found.background_current = !inherits(value) && value.trim().eq_ignore_ascii_case("currentcolor");
        }
    }
    found
}

/// A rollback keyword: the declaration declares nothing for the highlight
/// (`revert-rule`, css-cascade-6 §7.4, acts as if absent).
fn reverts(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("revert") || value.eq_ignore_ascii_case("revert-layer")
        || value.eq_ignore_ascii_case("revert-rule")
}

fn valid_color_value(value: &str) -> bool {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    lower.contains("var(") || lower.contains("env(") || lower.contains("attr(")
        || matches!(lower.as_str(), "initial" | "inherit" | "unset" | "revert" | "revert-layer")
        || super::value_parse::is_color_component(value)
}

/// The style a highlight inherits from: the originating element (for its
/// variables, fonts and context), carrying the parent highlight's colours.
pub(crate) fn base(origin: &Arc<ComputedStyle>, parent: Option<&ComputedStyle>) -> Arc<ComputedStyle> {
    let Some(parent) = parent else { return origin.clone() };
    if origin.text.color == parent.text.color
        && origin.background.background_color == parent.background.background_color {
        return origin.clone();
    }
    let mut base = (**origin).clone();
    base.text.color = parent.text.color;
    base.background.background_color = parent.background.background_color;
    Arc::new(base)
}

/// Inherit the non-inherited highlight colours the rules left unset, and
/// apply the UA pair when they set neither and nothing above did.
pub(crate) fn finish(style: &mut ComputedStyle, parent: Option<&ComputedStyle>, declared: Declared) {
    finish_custom(style, parent, declared, Some((UA_SELECTION_FOREGROUND, UA_SELECTION_BACKGROUND)));
}

/// Highlight inheritance for every highlight pseudo. `ua` is its UA colour
/// pair (`::selection`, `::target-text`), or `None` for a custom highlight.
///
/// The UA pair holds down a chain of highlights until one of them declares
/// `color` or `background-color` (`inherit`/`unset` included); from there
/// the undeclared one is the originating text colour or `transparent`
/// (paired cascade, WPT `highlight-paired-cascade-*`). Such a UA-coloured
/// style is marked `highlight_ua_pair`, so a descendant that declares one
/// colour does not inherit the UA value of the other (WPT
/// `highlight-cascade-008`, where `:root::selection` only sets variables).
pub(crate) fn finish_custom(style: &mut ComputedStyle, parent: Option<&ComputedStyle>, declared: Declared,
    ua: Option<(Color, Color)>) {
    let ua_level = ua.is_some() && parent.is_none_or(|parent| parent.rare().highlight_ua_pair);
    // An inherited `background-color` keeps being `currentcolor`.
    let background_current = declared.background_current
        || (!declared.background && parent.is_some_and(|parent| parent.rare().highlight_background_current));
    if background_current != style.rare().highlight_background_current {
        style.rare_mut().highlight_background_current = background_current;
    }
    let (keeps_text_color, ua_pair) = match ua {
        Some((foreground, background)) if ua_level && !declared.paired => {
            style.text.color = foreground;
            style.background.background_color = background;
            (false, true)
        }
        _ if ua_level => {
            if !declared.background { style.background.background_color = Color::TRANSPARENT; }
            (!declared.color || declared.color_current, false)
        }
        _ => {
            if let Some(parent) = parent && !declared.background {
                style.background.background_color = parent.background.background_color;
            }
            (parent.is_none_or(|parent| parent.rare().highlight_keeps_text_color) && !declared.color
                || declared.color_current, false)
        }
    };
    if keeps_text_color != style.rare().highlight_keeps_text_color {
        style.rare_mut().highlight_keeps_text_color = keeps_text_color;
    }
    if ua_pair != style.rare().highlight_ua_pair {
        style.rare_mut().highlight_ua_pair = ua_pair;
    }
    let declared_lines = declared.lines || parent.is_some_and(|parent| parent.rare().highlight_declared_lines);
    if declared_lines != style.rare().highlight_declared_lines {
        style.rare_mut().highlight_declared_lines = declared_lines;
    }
    // Highlights inherit from their parent highlight, not from the
    // originating element: lines declared without a colour are
    // `currentcolor` (WPT `custom-highlight-painting-019`).
    if declared.lines && !declared.decoration_color && style.box_.text_decoration_color.is_some() {
        style.box_.text_decoration_color = None;
        if style.rare().text_decoration_current_color { style.rare_mut().text_decoration_current_color = false; }
    }
    drop_nested_highlights(style);
}

/// A highlight style is built over a clone of its originating element's
/// style, which carries the parent element's highlight list and selection
/// (`ComputedStyle::inherit_from`). Kept, each level would hold the level
/// above, a chain as deep as the tree that a style comparison walks
/// `names^depth` times. A highlight paints no highlights of its own, so it
/// holds none.
pub(crate) fn drop_nested_highlights(style: &mut ComputedStyle) {
    if style.rare().highlight_styles.is_some() { style.rare_mut().highlight_styles = None; }
    style.selection_style = None;
}

/// Take the `::highlight(name)` rules out of a matched list, grouped by name
/// in first-match order.
pub(crate) fn split(matched: &mut Vec<(u32, usize, Option<u32>)>, rules: &[CssRule])
    -> Vec<(u32, Vec<(u32, usize, Option<u32>)>)> {
    let mut groups: Vec<(u32, Vec<(u32, usize, Option<u32>)>)> = Vec::new();
    if !matched.iter().any(|entry| matches!(rules.get(entry.1).map(|rule| rule.pseudo_element),
        Some(PseudoElement::Highlight(_)))) {
        return groups;
    }
    matched.retain(|&entry| match rules.get(entry.1).map(|rule| rule.pseudo_element) {
        Some(PseudoElement::Highlight(name)) => {
            match groups.iter_mut().find(|(known, _)| *known == name) {
                Some((_, group)) => group.push(entry),
                None => groups.push((name, vec![entry])),
            }
            false
        }
        _ => true,
    });
    groups
}

static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A small process-wide id for a custom highlight name, so the
/// `PseudoElement::Highlight` a rule carries stays `Copy`. Names are
/// case-sensitive identifiers.
pub(crate) fn intern(name: &str) -> u32 {
    let mut names = NAMES.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(index) = names.iter().position(|known| known == name) { return index as u32; }
    names.push(name.to_owned());
    (names.len() - 1) as u32
}

/// The id of `::highlight(*)`, the universal custom highlight whose style
/// is the base of every named one on the element (CSS Custom Highlight API,
/// tentative; WPT `custom-highlight-universal-*`).
pub(crate) fn universal() -> u32 {
    static UNIVERSAL: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *UNIVERSAL.get_or_init(|| intern("*"))
}

/// The style a registered highlight paints with on an element: its own
/// named style, else the element's `::highlight(*)` style (a highlight with
/// UA colours, `::target-text`, never falls back to it).
pub(crate) fn style_for(styles: &[(u32, Arc<ComputedStyle>)], name: u32) -> Option<Arc<ComputedStyle>> {
    styles.iter().find(|(known, _)| *known == name)
        .or_else(|| if ua_colors(name).is_none() {
            styles.iter().find(|(known, _)| *known == universal())
        } else { None })
        .map(|(_, style)| {
            debug_assert!(!holds_nested_highlights(style), "a highlight style holds nested highlight styles");
            style.clone()
        })
}

/// Whether a highlight pseudo style holds highlight styles of its own, which
/// `finish_custom` drops (`drop_nested_highlights`).
pub(crate) fn holds_nested_highlights(style: &ComputedStyle) -> bool {
    style.rare().highlight_styles.is_some() || style.selection_style.is_some()
}

/// The id of an already interned name, without interning it.
pub(crate) fn lookup(name: &str) -> Option<u32> {
    let names = NAMES.lock().unwrap_or_else(|poison| poison.into_inner());
    names.iter().position(|known| known == name).map(|index| index as u32)
}

/// The inputs of a `::selection` style whose rules declare nothing but
/// `color`, `background-color` and `text-shadow`. Its colours and highlight
/// flags, all that paint reads, depend only on these, so elements with equal
/// inputs share one style. Its other values are the building element's; a
/// `getComputedStyle` read restyles with `Stylesheet::unshared_selections`.
pub(crate) struct SharedSelectionKey {
    parent: Option<ParentPaint>,
    vars: Arc<crate::types::var_map::VarMap>,
    rules: Vec<(u32, usize, Option<u32>)>,
    color: Color,
    background: Color,
    text_shadow: Arc<[TextShadow]>,
    writing_mode: WritingMode,
    /// The originating element's `color-scheme`: `light-dark()` and system
    /// colours in the rules follow it (WPT css-pseudo `highlight-styling-004`).
    color_scheme: Box<str>,
    /// Font size, root font size and viewport, as bits.
    context: [u32; 4],
}

/// What a selection takes from its parent element's selection: `base` reads
/// the colours, `finish_custom` the three highlight flags. Its other
/// inherited values come from the originating element.
#[derive(Clone, Copy, PartialEq)]
struct ParentPaint {
    color: Color,
    background: Color,
    ua_pair: bool,
    background_current: bool,
    keeps_text_color: bool,
}

impl ParentPaint {
    fn of(parent: &ComputedStyle) -> Self {
        let rare = parent.rare();
        Self {
            color: parent.text.color,
            background: parent.background.background_color,
            ua_pair: rare.highlight_ua_pair,
            background_current: rare.highlight_background_current,
            keeps_text_color: rare.highlight_keeps_text_color,
        }
    }
}

#[cfg(test)]
/// Builds every `::selection` style per element, for parity fixtures.
pub(crate) static UNSHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl SharedSelectionKey {
    /// `None` when the selection must be built for this element alone.
    pub(crate) fn admit(matched: &[(u32, usize, Option<u32>)], rules: &[CssRule], origin: &ComputedStyle,
        vars: &crate::types::var_map::VarMap, parent: Option<&Arc<ComputedStyle>>, context: [f32; 4],
    ) -> Option<Self> {
        #[cfg(test)]
        if UNSHARED.load(std::sync::atomic::Ordering::Relaxed) { return None; }
        if matched.is_empty() || super::forced_colors::forced_colors()
            || !std::ptr::eq(origin.custom_props.as_ref(), vars) {
            return None;
        }
        let highlight_only = |declarations: &crate::css::rule::Declarations| declarations.iter()
            .all(|(property, _)| matches!(&**property, "color" | "background-color" | "text-shadow"));
        if !matched.iter().all(|&(_, index, _)| {
            let rule = &rules[index];
            rule.pseudo_element == PseudoElement::Selection && !rule.has_custom_properties
                && highlight_only(&rule.declarations) && highlight_only(&rule.important_declarations)
        }) {
            return None;
        }
        Some(Self {
            parent: parent.map(|parent| ParentPaint::of(parent)),
            vars: origin.custom_props.clone(),
            rules: matched.to_vec(),
            color: origin.text.color,
            background: origin.background.background_color,
            text_shadow: origin.text_shadow.clone(),
            writing_mode: origin.text.writing_mode,
            color_scheme: origin.text.color_scheme.as_str().into(),
            context: context.map(f32::to_bits),
        })
    }

    pub(crate) fn hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.parent.map(|parent| [parent.color, parent.background].map(|c| [c.r, c.g, c.b, c.a])).hash(&mut hasher);
        Arc::as_ptr(&self.vars).hash(&mut hasher);
        self.rules.hash(&mut hasher);
        self.context.hash(&mut hasher);
        hasher.finish()
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        self.parent == other.parent
            && Arc::ptr_eq(&self.vars, &other.vars) && self.rules == other.rules
            && self.same_color(other) && self.background == other.background
            && self.text_shadow == other.text_shadow && self.writing_mode == other.writing_mode
            && self.color_scheme == other.color_scheme && self.context == other.context
    }
}

impl SharedSelectionKey {
    #[cfg(not(test))]
    fn same_color(&self, other: &Self) -> bool { self.color == other.color }
    #[cfg(test)]
    fn same_color(&self, other: &Self) -> bool { self.color == other.color || parity::key_without_color() }
}

#[cfg(test)]
pub(crate) mod parity {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    /// Drops the originating colour from the shared-selection key, so a
    /// fixture can show the parity check failing.
    pub(crate) static KEY_WITHOUT_COLOR: AtomicBool = AtomicBool::new(false);
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    pub(super) fn key_without_color() -> bool { KEY_WITHOUT_COLOR.load(Relaxed) }

    pub(crate) struct Report {
        pub elements: usize,
        /// Elements whose `::selection` is a shared style.
        pub shared: usize,
        /// Distinct `::selection` styles, built per element and shared.
        pub distinct: [usize; 2],
        pub differing: Vec<String>,
    }

    /// Every element's `::selection` paint values (colours and highlight
    /// flags) as the cascade leaves them, then its `getComputedStyle` value
    /// for every property, with each selection built for its element alone
    /// and with shared selections. `stride` picks every stride-th element for
    /// the `getComputedStyle` comparison.
    pub(crate) fn compare(html: &str, stride: usize) -> Report {
        let _serial = SERIAL.lock().unwrap_or_else(|poison| poison.into_inner());
        let names: Vec<&str> = crate::css::properties::PROPERTY_IDS.iter()
            .map(|&id| crate::css::property_defs::get(id).name).filter(|name| !name.is_empty()).collect();
        type Paint = Option<(super::Color, super::Color, bool, bool)>;
        fn walk(node: &crate::types::WebCore, out: &mut Vec<(u32, String, Paint)>, shared: &mut usize,
            distinct: &mut std::collections::HashSet<usize>) {
            if node.is_element() {
                out.push((node.node_id, node.tag.to_string(), node.style.selection_style.as_ref().map(|style|
                    (style.text.color, style.background.background_color, style.rare().highlight_keeps_text_color,
                        style.rare().highlight_ua_pair))));
                if let Some(selection) = &node.style.selection_style {
                    distinct.insert(std::sync::Arc::as_ptr(selection) as usize);
                    *shared += selection.rare().highlight_shared as usize;
                }
            }
            for child in node.children.iter() { walk(child, out, shared, distinct); }
        }
        let run = |unshared: bool| {
            super::UNSHARED.store(unshared, Relaxed);
            let mut doc = crate::parse_html(html);
            doc.computed_style_pseudo_property(0, "::selection", "color");
            let (mut elements, mut shared, mut distinct) = (Vec::new(), 0, std::collections::HashSet::new());
            walk(&doc.root, &mut elements, &mut shared, &mut distinct);
            let answers: Vec<Vec<String>> = elements.iter().step_by(stride).map(|&(id, _, _)| names.iter()
                .map(|name| doc.computed_style_pseudo_property(id, "::selection", name)).collect()).collect();
            super::UNSHARED.store(false, Relaxed);
            (elements, shared, distinct.len(), answers)
        };
        let (elements, _, alone, expected) = run(true);
        let (shared_elements, shared, together, actual) = run(false);
        assert_eq!(elements.len(), shared_elements.len(), "both parses give the same elements");
        let mut differing = Vec::new();
        for ((id, tag, alone), (_, _, together)) in elements.iter().zip(&shared_elements) {
            if alone != together { differing.push(format!("<{tag}> #{id} paint {alone:?} became {together:?}")); }
        }
        for (((id, tag, _), expected), actual) in elements.iter().step_by(stride).zip(&expected).zip(&actual) {
            for ((name, old), new) in names.iter().zip(expected).zip(actual) {
                if old != new { differing.push(format!("<{tag}> #{id} {name}: {old:?} became {new:?}")); }
            }
        }
        Report { elements: elements.len(), shared, distinct: [alone, together], differing }
    }

    const FIXTURE: &str = "<style>\
        ::selection{color:#000;background-color:#b3d4fc;text-shadow:none}\
        .v{--c:red} .v p::selection{color:var(--c, blue)}\
        .em::selection{text-shadow:0 0 .5em currentcolor}\
        .font::selection{font-size:30px;color:green}\
        .inh::selection{color:inherit}\
        .vw::selection{text-shadow:1vw 0 red}\
        a{color:red;border:1px solid;text-decoration:underline;caret-color:auto}\
        .big{font-size:2em;line-height:1.5em} .wm{writing-mode:vertical-rl} .sized{width:50vw}\
        </style><div class=v><p>var <span class=em>em <b>bold</b></span></p></div>\
        <a href=#>link<span class=inh>inh</span></a><div class=font>font <i>child</i></div>\
        <div class=big>big<span>x</span></div><div class=sized>sized<span class=vw>y</span></div>\
        <div class=wm>wm<span>z</span></div><input value=abc><textarea>t</textarea><ul><li>m</li></ul>";
    /// Selection rules leave `color` to the originating element.
    const BACKGROUND_ONLY: &str = "<style>\
        p::selection{background-color:yellow} .r{color:red} .g{color:green}</style>\
        <p>plain</p><p class=r>red</p><p class=g>green</p><p class=r>red again</p>";

    #[test]
    fn shared_selections_answer_like_selections_built_per_element() {
        for html in [FIXTURE, BACKGROUND_ONLY] {
            let report = compare(html, 1);
            assert!(report.differing.is_empty(), "{:#?}", &report.differing[..report.differing.len().min(20)]);
            assert!(report.shared > 0 && report.distinct[1] <= report.distinct[0],
                "sharing happened: {} shared, distinct {:?}", report.shared, report.distinct);
        }
    }

    #[test]
    #[ignore = "flips a process-wide switch; run alone"]
    fn selection_parity_fails_when_the_key_ignores_the_originating_color() {
        KEY_WITHOUT_COLOR.store(true, Relaxed);
        let report = compare(BACKGROUND_ONLY, 1);
        KEY_WITHOUT_COLOR.store(false, Relaxed);
        assert!(report.differing.iter().any(|line| line.contains(" paint ")), "{:#?}", report.differing);
    }
}

#[cfg(test)]
mod invalid_declaration_tests {
    #[test]
    fn an_invalid_highlight_color_declares_nothing() {
        assert!(super::reverts(" Revert-Rule ") && super::reverts("revert-layer") && !super::reverts("red"));
        assert!(!super::valid_color_value("foo"));
        assert!(super::valid_color_value("red"));
        assert!(super::valid_color_value("currentcolor"));
        assert!(super::valid_color_value("var(--c)"));
        assert!(super::valid_color_value("initial"));
        assert!(super::valid_color_value("unset"));
    }
}
