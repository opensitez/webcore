//! css-values-5 typed `attr()` (§7.7) and `if()` (§8): assertions mirrored
//! from WPT css-values `attr-*`/`if-*` testharness tests (row "css-values-5
//! attr() and if()").
use crate::tests::harness::{find_box, parse_and_layout};
use crate::types::{Color, CssLength, Document, WebCore};

fn by_id<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    find_box(&doc.root, &|b| b.attributes.get("id").is_some_and(|value| value == id))
        .unwrap_or_else(|| panic!("#{id}"))
}

fn var(doc: &Document, id: &str, name: &str) -> Option<String> {
    by_id(doc, id).style.custom_props.get(name).map(|value| value.trim().to_string())
}

fn width(doc: &Document, id: &str) -> CssLength {
    by_id(doc, id).style.box_.width.clone()
}

const GREEN: Color = Color::rgb(0, 128, 0);

#[test]
fn parse_time_validity_and_detection() {
    use super::{contains_attr_or_if, parse_time_validity};
    assert!(contains_attr_or_if("attr(data-x px)"));
    assert!(contains_attr_or_if("calc(if(style(--x): 1px; else: 2px) + 1px)"));
    assert!(!contains_attr_or_if("gif(x) diff(y)"));
    assert!(!contains_attr_or_if("var(--x)"));
    assert_eq!(parse_time_validity("attr(data-x type(<length>), 3px)"), Some(true));
    assert_eq!(parse_time_validity("attr(data-x xx, 3px)"), Some(true));
    assert_eq!(parse_time_validity("attr(())"), Some(false));
    assert_eq!(parse_time_validity("attr(data-x type(<number>)) !"), Some(false));
    assert_eq!(parse_time_validity("attr(data-x &, 3px)"), Some(false));
    assert_eq!(parse_time_validity("attr(data-x type(<length>) | <percentage>)"), Some(false));
    assert_eq!(parse_time_validity("red"), None);
    assert!(crate::css::parser::declaration_is_valid("color", "attr(data-unknown, revert-rule)"));
    assert!(crate::css::parser::declaration_is_valid("width", "if(media(width > 1px): 1px; else: 2px)"));
}

#[test]
fn typed_attr_substitutes_in_ordinary_properties() {
    let doc = parse_and_layout("<style>\
        #a{width:attr(data-w type(<length>))}\
        #b{width:attr(data-w px)}\
        #c{width:calc(attr(data-w px) + 1px)}\
        #d{width:attr(data-w type(<length>), 42px)}\
        #e{width:attr(missing px, 3px)}\
        #f{width:attr(data-w xx, 7px)}\
        #g{width:5px;width:attr(data-w px)}\
        #h{color:attr(data-c type(<color>))}\
        #i{color:attr(data-c type(<color>), green)}\
        </style>\
        <div id=a data-w=10px></div><div id=b data-w=10></div><div id=c data-w=10></div>\
        <div id=d data-w='calc(1px + 3px)'></div><div id=e data-w=10></div><div id=f data-w=10></div>\
        <div id=g data-w=abc></div><p id=h data-c=green>x</p><p id=i data-c=10px>x</p>", 800.0);
    assert_eq!(width(&doc, "a"), CssLength::Px(10.0));
    assert_eq!(width(&doc, "b"), CssLength::Px(10.0));
    assert_eq!(by_id(&doc, "c").layout.border_rect.w, 11.0);
    assert_eq!(by_id(&doc, "d").layout.border_rect.w, 4.0);
    assert_eq!(width(&doc, "e"), CssLength::Px(3.0));
    assert_eq!(width(&doc, "f"), CssLength::Px(7.0));
    // Invalid at computed-value time: `unset`, not the earlier 5px.
    assert_eq!(width(&doc, "g"), CssLength::Auto);
    assert_eq!(by_id(&doc, "h").style.text.color, GREEN);
    assert_eq!(by_id(&doc, "i").style.text.color, GREEN);
}

#[test]
fn attr_in_custom_properties_types_strings_and_cycles() {
    let doc = parse_and_layout("<style>\
        #t{--s:attr(data-a); --n:attr(data-b type(<number>)) 11; --p:attr(data-b %);\
           --star:attr(data-v type(*)); --missing:attr(nope); --bad:attr(data-a type(<number>), fb);\
           --cyc:attr(data-cyc type(<length>)); --cycfb:attr(data-self type(<length>), 11px);\
           --unused:attr(data-b type(*), var(--unused)); --x:attr(data-a type(<number>), 3px)}\
        </style><div id=t data-a=abc data-b=10 data-v='var(--n)' data-cyc='var(--cyc)'\
          data-self='attr(data-self type(<length>), 3px)'></div>", 800.0);
    assert_eq!(var(&doc, "t", "--s").as_deref(), Some("\"abc\""));
    assert_eq!(var(&doc, "t", "--n").as_deref(), Some("10 11"));
    assert_eq!(var(&doc, "t", "--p").as_deref(), Some("10%"));
    assert_eq!(var(&doc, "t", "--star").as_deref(), Some("10 11"));
    assert_eq!(var(&doc, "t", "--missing").as_deref(), Some("\"\""));
    assert_eq!(var(&doc, "t", "--bad").as_deref(), Some("fb"));
    assert_eq!(var(&doc, "t", "--cyc"), None, "a var() cycle through an attribute");
    assert_eq!(var(&doc, "t", "--cycfb").as_deref(), Some("11px"), "an attr() self-cycle takes the fallback");
    assert_eq!(var(&doc, "t", "--unused").as_deref(), Some("10"), "an unused fallback is no cycle");
    assert_eq!(var(&doc, "t", "--x").as_deref(), Some("3px"));
}

#[test]
fn attr_revert_rule_fallback_keeps_the_previous_rule() {
    // WPT attr-revert-rule (nested under :root).
    let doc = parse_and_layout("<style>:root{#t{color:green}#t{color:red;color:attr(data-unknown, revert-rule)}}</style>\
        <p id=t>x</p>", 800.0);
    assert_eq!(by_id(&doc, "t").style.text.color, GREEN);
    assert!(crate::css::parser::supports_declaration_matches("color", "attr(data-unknown, revert-rule)"));
}

#[test]
fn if_function_revert_rule_branches() {
    // WPT if-function-revert-rule.
    let doc = parse_and_layout("<style>\
        #a{color:green} #a{color:red;--x:3;color:if(style(--x:1000):red; else:revert-rule)}\
        #b{color:green} #b{color:red;--x:1000;color:if(style(--x:1000):revert-rule; else:red)}\
        </style><p id=a>x</p><p id=b>x</p>", 800.0);
    assert_eq!(by_id(&doc, "a").style.text.color, GREEN);
    assert_eq!(by_id(&doc, "b").style.text.color, GREEN);
}

#[test]
fn if_conditions_in_custom_properties() {
    // From WPT if-conditionals (unregistered and registered conditions).
    let cases: &[(&str, &str, Option<&str>)] = &[
        ("--x:3", "if(style(--x: 3): true_value)", Some("true_value")),
        ("--x:3", "if(style(--x): true_value;)", Some("true_value")),
        // An empty branch is an empty (valid) custom property value.
        ("--x:0", "if(style(--x: 0): ;)", Some("")),
        ("--x:3", "if(style(--x: 0): true_value; else: false_value)", Some("false_value")),
        ("", "if(style(--non-existent: var(--non-existent)): true_value; else: false_value)", Some("false_value")),
        ("", "if(style(--non-existent: initial): true_value; else: false_value)", Some("true_value")),
        ("--x:initial", "if(style(--x: initial): true_value; else: false_value)", Some("true_value")),
        ("--x:3", "if(style(--x: initial): true_value; else: false_value)", Some("false_value")),
        ("--inherited:inherit", "if(style(--inherited: inherit): true_value; else: false_value)", Some("true_value")),
        ("--inherited:inner_value", "if(style(--inherited: inherit): true_value; else: false_value)", Some("false_value")),
        ("--x:3", "if(style(--x: calc(1 + 2)): true_value; else: false_value)", Some("false_value")),
        ("--x:3", "if(style(not (--unknown)): true_value;)", Some("true_value")),
        ("--x:3", "if(style(--x!): true_value; else: false_value)", Some("false_value")),
        ("", "if(style(color: green): true_value; else: false_value)", Some("false_value")),
        ("--x:3", "if(not style(--x: 0): true_value; else: false_value)", Some("true_value")),
        ("--x:3;--y:3", "if(style(--x: 0) and style(--y: 3): true_value; else: false_value)", Some("false_value")),
        ("--x:3;--y:3;--z:3", "if(style(--x: 0) or (style(--y: 3) and style(--z: 3)): true_value; else: false_value)",
            Some("true_value")),
        ("--x:3;--y:green;--z:11px",
            "if(style((--x: 3) and (not (--y: red) or (--z: 10px))): true_value; else: false_value;)", Some("false_value")),
        ("--x:3", "if(style(--x: 1): value1; else: value2; style(--x: 3): value3)", Some("value2")),
        ("--x:3", "if(style(--x):a)if(style(--x):b)", Some("a/**/b")),
        ("--number:1", "if(style(--number: 1): true_value; else: false_value)", Some("true_value")),
        ("--number:3", "if(style(--number: calc(1 + 2)): true_value; else: false_value)", Some("true_value")),
        ("--length:30px", "if(style(--length: 1em): true_value; else: false_value)", Some("true_value")),
        ("", "if(style(--length: initial): true_value; else: false_value)", Some("true_value")),
        ("", "if(style(--length-inherited: inherit): true_value; else: false_value)", Some("true_value")),
        ("--x:3", "if(style(--x: 3): var(--prop); else: value)", None),
        ("--x:3", "if(style(--x: 3): value; else: var(--prop))", Some("value")),
        ("--x:3", "if(style(--prop): true_value; else: false_value)", None),
        ("", "if(supports(display: grid): yes; else: no)", Some("yes")),
        ("", "if(supports(display: no-such-value): yes; else: no)", Some("no")),
        ("", "if(media(width > 100px): wide; else: narrow)", Some("wide")),
        ("", "if(media(width > 10000px): wide; else: narrow)", Some("narrow")),
        ("", "if(style(--nope): a; unknown(x): b; else: c)", Some("c")),
    ];
    for (setup, value, expected) in cases {
        let html = format!("<style>\
            @property --number{{syntax:'<number>';inherits:true;initial-value:3}}\
            @property --length{{syntax:'<length>';inherits:false;initial-value:3px}}\
            @property --length-inherited{{syntax:'<length>';inherits:true;initial-value:3px}}\
            div{{font-size:30px}} .outer{{--inherited:outer_value;--length-inherited:30px}}\
            .inner{{--inherited:inner_value}}</style>\
            <div class=outer><div id=t class=inner style='{setup}; --prop: {value}'></div></div>");
        let doc = parse_and_layout(&html, 800.0);
        assert_eq!(var(&doc, "t", "--prop").as_deref(), expected.map(|e| e.trim()), "{setup} | {value}");
    }
}

#[test]
fn if_in_ordinary_properties() {
    let doc = parse_and_layout("<style>\
        #a{--m:1; width:if(style(--m: 1): 10px; else: 20px)}\
        #b{width:if(style(--m: 1): 10px; else: 20px)}\
        #c{--m:1; width:5px; width:if(style(--m: 1): var(--missing); else: 20px)}\
        #d{width:if(style(--m: 1): 10px; else: var(--missing))}\
        #g{width:if(style(--m: 1): 10px)}\
        #e{width:if(media(width > 100px): 30px)}\
        </style><div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=g></div>\
        <div id=e></div><div id=f style='--m:1; width:if(style(--m:1): 8px)'></div>", 800.0);
    assert_eq!(width(&doc, "a"), CssLength::Px(10.0));
    assert_eq!(width(&doc, "b"), CssLength::Px(20.0));
    assert_eq!(width(&doc, "c"), CssLength::Auto, "the taken branch is invalid at computed-value time");
    assert_eq!(width(&doc, "d"), CssLength::Auto, "the taken else branch is invalid");
    assert_eq!(width(&doc, "g"), CssLength::Auto, "no branch matches: empty, so invalid");
    assert_eq!(width(&doc, "e"), CssLength::Px(30.0));
    assert_eq!(width(&doc, "f"), CssLength::Px(8.0), "inline style alone installs the scope");
}

#[test]
fn attr_is_tainted_in_urls() {
    // WPT attr-security: attribute text must not become a URL.
    let doc = parse_and_layout("<style>\
        #a{--x:image-set(attr(data-u))}\
        #b{background-image:image-set(attr(data-u))}\
        #c{background-image:attr(data-g type(*))}\
        #d{background-image:attr(data-u2 type(*))}\
        </style><div id=a data-u='https://x.test/a.png'></div>\
        <div id=b data-u='https://x.test/a.png'></div>\
        <div id=c data-g='linear-gradient(black, white)'></div>\
        <div id=d data-u2='linear-gradient(black, white), url(https://x.test/a.png)'></div>", 800.0);
    assert_eq!(var(&doc, "a", "--x").as_deref(), Some("image-set(\"https://x.test/a.png\")"));
    let computed = |id: &str| {
        let node = by_id(&doc, id).node_id;
        doc.computed_style_property_current(node, "background-image")
    };
    assert_eq!(computed("b"), "none");
    assert_ne!(computed("c"), "none");
    assert_eq!(computed("d"), "none");
}

#[test]
fn pseudo_elements_read_the_originating_element_and_siblings_do_not_share() {
    let doc = parse_and_layout("<style>\
        p::before{content:'x';display:inline-block;width:attr(data-w px)}\
        p{width:attr(data-w px)}\
        </style><div><p id=a data-w=10>a</p><p id=b data-w=20>b</p><p id=c data-w=30>c</p></div>", 800.0);
    for (id, px) in [("a", 10.0), ("b", 20.0), ("c", 30.0)] {
        assert_eq!(width(&doc, id), CssLength::Px(px), "#{id}");
        let before = by_id(&doc, id).children.iter().find(|child| child.tag == "::before")
            .unwrap_or_else(|| panic!("#{id}::before"));
        assert_eq!(before.style.box_.width, CssLength::Px(px), "#{id}::before");
    }
}

#[test]
fn untyped_attr_in_content_keeps_its_path() {
    let doc = crate::parse_html("<style>p::after{content:attr(data-x)} \
        div::after{content:attr(data-x type(<string>)) attr(data-y)}</style>\
        <p data-x=hello>a</p><div data-x='\"typed\"' data-y=plain>b</div>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text.contains("hello")), "{texts:?}");
    assert!(texts.iter().any(|text| text.contains("typedplain")), "{texts:?}");
}

#[test]
fn pages_without_attr_or_if_do_not_flag_the_sheet() {
    let doc = parse_and_layout("<style>p{color:red;width:var(--w, 3px)} p::after{content:attr(x)}</style><p>x</p>", 800.0);
    assert!(!doc.stylesheet.has_arbitrary_substitution, "content's untyped attr() needs no scope");
    let typed = parse_and_layout("<style>p{width:attr(data-w px)}</style><p>x</p>", 800.0);
    assert!(typed.stylesheet.has_arbitrary_substitution);
    let plain = parse_and_layout("<style>p{color:red;width:var(--w, 3px)}</style><p>x</p>", 800.0);
    assert!(!plain.stylesheet.has_arbitrary_substitution);
}

fn find_composed<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
    node.shadow_root.iter().flat_map(|root| root.children.iter()).chain(&node.children)
        .find_map(|child| find_composed(child, id))
}

#[test]
fn slotted_host_and_part_rules_read_their_own_elements_attributes() {
    let doc = parse_and_layout(r#"<style>#h2::part(p){width:attr(data-w px)}</style>
        <div id=h1 data-w=11><template shadowrootmode=open><style>
            ::slotted(span){display:block;width:attr(data-w px)}
            :host{display:block;width:attr(data-w px)}
        </style><slot></slot></template><span id=s data-w=22></span></div>
        <div id=h2 data-w=99><template shadowrootmode=open><div id=p part=p data-w=33></div></template></div>"#,
        800.0);
    let width = |id: &str| find_composed(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.box_.width.clone();
    assert_eq!(width("s"), CssLength::Px(22.0), "::slotted() reads the slotted element");
    assert_eq!(width("h1"), CssLength::Px(11.0), ":host reads the host");
    assert_eq!(width("p"), CssLength::Px(33.0), "::part() reads the part element");
}

#[test]
fn if_branch_keeps_trailing_whitespace() {
    // WPT if-conditionals: `if( style( --x : 3 ) : true_value )` is `true_value `.
    let doc = parse_and_layout("<div id=t style='--x:3; --prop: if( style( --x : 3 ) : true_value )'></div>", 800.0);
    assert_eq!(by_id(&doc, "t").style.custom_props.get("--prop").map(String::as_str), Some("true_value "));
}

#[test]
fn if_media_restyles_on_viewport_resize() {
    // WPT if-media-invalidation (the iframe's height drives the query).
    let doc = crate::parse_html("<style>#t{--actual: if(media((height < 100px) or \
        ((height >= 200px) and (height < 300px))): true_value; else: false_value;);\
        width: if(media(width > 500px): 50px; else: 20px)}</style><div id=t></div>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 50.0);
    frame.update_frame();
    let read = |frame: &crate::frame::EngineFrame| {
        let node = by_id(&frame.doc, "t");
        (node.style.custom_props.get("--actual").map(|value| value.trim().to_string()), node.style.box_.width.clone())
    };
    assert_eq!(read(&frame), (Some("true_value".into()), CssLength::Px(50.0)));
    for (width, height, expected, px) in [(800.0, 100.0, "false_value", 50.0), (400.0, 200.0, "true_value", 20.0),
        (400.0, 300.0, "false_value", 20.0)] {
        frame.set_viewport(width, height);
        frame.update_frame();
        assert_eq!(read(&frame), (Some(expected.into()), CssLength::Px(px)), "{width}x{height}");
    }
}

#[test]
fn if_media_axes_name_only_the_axes_read() {
    use super::if_media_axes;
    assert_eq!(if_media_axes("if(media(width > 1px): a; else: b)"), 1);
    assert_eq!(if_media_axes("if(media(height < 1px): a)"), 2);
    assert_eq!(if_media_axes("if(media(orientation: portrait): a)"), 3);
    assert_eq!(if_media_axes("if(media(prefers-color-scheme: dark): a)"), 0);
    assert_eq!(if_media_axes("calc(1px + 2px)"), 0);
}

#[test]
fn namespaced_attr_names_read_the_namespaced_attribute() {
    // WPT attr-namespace-case-sensitivity: `attr(foo|one)` names (URI, local
    // name); the prefix is case-sensitive and `content` takes this path too.
    let doc = crate::parse_html("<style>@namespace foo url(http://www.example.com/1);\
        @namespace Foo url(http://www.example.com/2);\
        #t{width:attr(foo|w px, 1px)} #u{width:attr(Foo|w px, 2px)} #v{width:attr(w px, 3px)}\
        #t::after{content:attr(foo|one) attr(Foo|one)}</style>\
        <div id=t>a</div><div id=u>b</div><div id=v>c</div>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    let ids: Vec<u32> = ["t", "u", "v"].iter().map(|id| frame.doc.get_element_by_id(id).unwrap()).collect();
    for &id in &ids {
        frame.doc.set_attribute_ns(id, "http://www.example.com/1", "p:w", "10");
        frame.doc.set_attribute_ns(id, "http://www.example.com/1", "p:one", "pass");
        frame.doc.set_attribute_ns(id, "http://www.example.com/3", "q:one", "fail");
    }
    frame.update_frame();
    assert_eq!(width(&frame.doc, "t"), CssLength::Px(10.0));
    assert_eq!(width(&frame.doc, "u"), CssLength::Px(2.0), "Foo is another namespace");
    assert_eq!(width(&frame.doc, "v"), CssLength::Px(3.0), "no null-namespace `w`");
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text.contains("pass")), "{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("fail")), "{texts:?}");
}

#[test]
fn an_author_string_cannot_forge_the_namespace_marker() {
    // The marker (`\1 <n>\1 `) is made only by the parser's namespace pass;
    // an author-written U+0001 name names no attribute (and is invalid where
    // declarations are validated: CSSOM, `@supports`).
    let marker = super::namespace_marker("http://www.example.com/forge", "f");
    let forged = format!("attr({marker}w px, 4px)");
    assert_eq!(super::parse_time_validity(&forged), Some(false));
    assert!(!crate::css::parser::declaration_is_valid("width", &forged));
    let doc = crate::parse_html(&format!("<style>#t{{width:{forged}}} #c::after{{content:attr({marker}w)}}</style>\
        <div id=t>a</div><div id=c>b</div>"));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    let t = frame.doc.get_element_by_id("t").unwrap();
    let c = frame.doc.get_element_by_id("c").unwrap();
    for id in [t, c] { frame.doc.set_attribute_ns(id, "http://www.example.com/forge", "p:w", "10"); }
    frame.update_frame();
    assert_eq!(width(&frame.doc, "t"), CssLength::Px(4.0), "the forged name reads nothing");
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    assert!(!list.commands.iter().any(|command| matches!(command,
        crate::renderer::display_list::PaintCmd::Text { text, .. } if text.contains("10"))));
}

#[test]
fn namespaced_attr_serializes_as_written_and_inline_style_cannot_reach_namespaces() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_author("@namespace foo url(http://www.example.com/1); \
        #t { width: attr(foo|w px, 1px); content: attr(foo|one) }");
    let rules = sheet.css_rules();
    assert!(rules.iter().any(|rule| rule.contains("attr(foo|w px, 1px)") && rule.contains("attr(foo|one)")), "{rules:?}");
    let index = rules.iter().position(|rule| rule.contains("#t")).unwrap();
    assert_eq!(sheet.style_rule_property(index, "width").map(|(value, _)| value).as_deref(), Some("attr(foo|w px, 1px)"));
    // A `style` attribute: a prefix is undeclared there, and a forged marker
    // (the sheet's own, so the URI is interned) names nothing.
    let marker = super::namespace_marker("http://www.example.com/1", "foo");
    let doc = crate::parse_html(&format!("<style>@namespace foo url(http://www.example.com/1);</style>\
        <div id=a style='width: attr(foo|w px, 5px)'>a</div>\
        <div id=b style='width: attr({marker}w px, 6px)'>b</div>"));
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    for id in ["a", "b"] {
        let node = frame.doc.get_element_by_id(id).unwrap();
        frame.doc.set_attribute_ns(node, "http://www.example.com/1", "p:w", "10");
    }
    frame.update_frame();
    assert_eq!(width(&frame.doc, "a"), CssLength::Px(5.0));
    assert_eq!(width(&frame.doc, "b"), CssLength::Px(6.0));
}

#[test]
fn inline_style_cssom_keeps_the_authors_attr_text() {
    let doc = crate::parse_html("<div id=a style='width: attr(foo|w px, 5px)'>a</div>");
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.get_attribute(a, "style").as_deref(), Some("width: attr(foo|w px, 5px)"));
    assert_eq!(doc.get_style_property(a, "width").as_deref(), Some("attr(foo|w px, 5px)"));
}

// css-values-5 §7.7.1: attr() taint follows a value through custom
// properties (registered or not, inherited, in fallbacks) and through if()
// conditions, so a URL built from it is invalid (WPT attr-security,
// attr-security-if; Chrome 155 agrees, agent-tools/cv4/chrome/taint.html).
const U: &str = "https://does-not-exist.test/404.png";

fn background(doc: &Document, id: &str) -> String {
    doc.computed_style_property_current(by_id(doc, id).node_id, "background-image")
}

#[test]
fn attr_taint_crosses_custom_properties() {
    let html = format!(r#"<style>
        @property --some-string {{ syntax: "<string>"; inherits: false; initial-value: "empty"; }}
        @property --some-string-list {{ syntax: "<string>+"; inherits: false; initial-value: "empty"; }}
        div {{
            --some-string: attr(data-foo);
            --some-string-list: "https://does-not-exist-2.test/404.png" attr(data-foo);
            --some-other-url: attr(data-foo);
            --image-set-valid: url("https://does-not-exist.test/404.png") type(attr(data-foo));
            --url-after-gradients: linear-gradient(black, white), linear-gradient(black, white), image-set(attr(data-foo));
            --clean: "{U}";
        }}
        #a {{ background-image: image-set(var(--some-string)) }}
        #b {{ background-image: image-set(var(--some-string-list)) }}
        #c {{ background-image: image-set(var(--some-other-url)) }}
        #d {{ background-image: image-set(var(--y, attr(data-foo))) }}
        #e {{ background-image: var(--url-after-gradients) }}
        #f {{ background-image: var(--undefined, var(--url-after-gradients)) }}
        #ok {{ background-image: image-set(var(--clean)) }}
        #chain {{ --hop: var(--some-other-url); background-image: image-set(var(--hop)) }}
        #parent {{ --inh: attr(data-foo) }}
        #child {{ background-image: image-set(var(--inh)) }}
        #reset {{ --inh: "{U}"; background-image: image-set(var(--inh)) }}
        #kw {{ --some-other-url: initial; background-image: image-set(var(--some-other-url, "{U}")) }}
    </style>
    <div id=a data-foo="{U}"></div><div id=b data-foo="{U}"></div><div id=c data-foo="{U}"></div>
    <div id=d data-foo="{U}"></div><div id=e data-foo="{U}"></div><div id=f data-foo="{U}"></div>
    <div id=ok data-foo="{U}"></div><div id=chain data-foo="{U}"></div>
    <div id=g data-foo="image/jpeg" style="background-image: image-set(var(--image-set-valid))"></div>
    <section id=parent data-foo="{U}"><p id=child></p><p id=reset></p></section>
    <div id=kw data-foo="{U}"></div>"#);
    let doc = parse_and_layout(&html, 800.0);
    for id in ["a", "b", "c", "d", "e", "f", "g", "chain", "child"] {
        assert_eq!(background(&doc, id), "none", "#{id}");
    }
    // The custom properties themselves keep their values.
    assert_eq!(var(&doc, "c", "--some-other-url").as_deref(), Some(format!("\"{U}\"").as_str()));
    let clean = format!("image-set(url(\"{U}\") 1dppx)");
    assert_eq!(background(&doc, "ok"), clean, "an untainted string still works");
    assert_eq!(background(&doc, "reset"), clean, "a child's own value drops the inherited taint");
    assert_eq!(background(&doc, "kw"), clean, "a CSS-wide keyword drops the taint");
    // Only tainted scopes pay: a page without attr() records no taint.
    let plain = parse_and_layout("<style>p{--x:1px;width:var(--x)}</style><p id=p>x</p>", 800.0);
    assert!(!by_id(&plain, "p").style.custom_props.has_taint());
    assert!(by_id(&doc, "child").style.custom_props.is_tainted("--inh"));
    assert!(!by_id(&doc, "reset").style.custom_props.is_tainted("--inh"));
}

#[test]
fn if_conditions_reading_taint_taint_the_branch() {
    let html = format!(r#"<style>
        @property --some-string {{ syntax: "<string>"; inherits: false; initial-value: "empty"; }}
        div {{ --condition-val: 3; --str: text; --true: true; --some-string: attr(data-foo); }}
        #a {{ background-image: image-set(if(style(--true): attr(data-foo);)) }}
        #b {{ background-image: image-set(if(style(--true): url({U}); else: attr(data-foo);)) }}
        #c {{ background-image: image-set(if(style(--some-string): url({U});)) }}
        #d {{ background-image: image-set(if(style(--condition-val: attr(data-foo type(*))): url({U});)) }}
        #e {{ background-image: image-set(if(style(--condition-val: attr(data-foo type(*))): url({U});
                 style(--true): url({U}); else: url({U});)) }}
        #f {{ background-image: image-set(if(style(--true): url({U}); style(--condition-val): url({U}); else: url({U});)) }}
        #g {{ background-image: image-set(if(style(--condition-val: if(style(--true): attr(data-foo type(*));)): url({U});)) }}
        #h {{ --x: image-set(if(style(--condition-val: if(style(--true): attr(data-foo type(*));)): url({U});)) }}
        #i {{ --t: if(style(--some-string): "{U}"; else: "x"); background-image: image-set(var(--t)) }}
    </style>
    <div id=a data-foo="{U}"></div><div id=b data-foo="{U}"></div><div id=c data-foo="{U}"></div>
    <div id=d data-foo=3></div><div id=e data-foo=1></div><div id=f data-foo="attr(data-foo type(*))"></div>
    <div id=g data-foo=3></div><div id=h data-foo=3></div><div id=i data-foo="{U}"></div>"#);
    let doc = parse_and_layout(&html, 800.0);
    let clean = format!("image-set(url(\"{U}\") 1dppx)");
    for id in ["a", "c", "d", "e", "g", "i"] { assert_eq!(background(&doc, id), "none", "#{id}"); }
    assert_eq!(background(&doc, "b"), clean, "an untaken tainted branch does not taint");
    assert_eq!(background(&doc, "f"), clean, "untainted conditions");
    assert_eq!(var(&doc, "h", "--x").as_deref(), Some(format!("image-set(url({U}))").as_str()));
}

#[test]
fn attr_in_keyframes_reads_the_element_and_stays_tainted() {
    use std::time::Duration;
    let html = format!(r#"<style>
        @keyframes grow {{ from {{ width: 0px }} to {{ width: attr(data-w type(<length>)) }} }}
        @keyframes leak {{ from {{ background-image: none }} to {{ background-image: image-set(attr(data-u)) }} }}
        @property --s {{ syntax: "<string>"; inherits: false; initial-value: "x"; }}
        @keyframes anim {{ from {{ --s: "x" }} to {{ --s: attr(href) }} }}
        #a {{ animation: grow 10s linear }}
        #b {{ animation: leak 10s linear }}
        #c {{ --s: attr(href); animation: anim 1s linear; background-image: image-set(var(--s)) }}
    </style><div id=a data-w=100px></div><div id=b data-u="{U}"></div><div id=c href="{U}">div</div>"#);
    let mut doc = parse_and_layout(&html, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(5000));
    // The samples (geometry reads used values, which this tick does not lay out).
    let sample = |doc: &Document, id: &str, property: &str| doc.animation_overrides.get(&by_id(doc, id).node_id)
        .and_then(|samples| samples.iter().find(|(name, _)| name == property)).map(|(_, value)| value.clone());
    assert_eq!(sample(&doc, "a", "width").as_deref(), Some("50px"), "attr() in a keyframe reads the element");
    assert_eq!(sample(&doc, "b", "background-image").as_deref(), Some("unset"), "a tainted URL keyframe is invalid");
    // attr-security-animation: during and after the animation.
    let c = by_id(&doc, "c").node_id;
    doc.tick_animations(start + Duration::from_millis(600));
    assert_eq!(doc.computed_style_property_current(c, "background-image"), "none");
    doc.tick_animations(start + Duration::from_millis(3000));
    assert_eq!(doc.computed_style_property_current(c, "background-image"), "none");
}

/// WPT `attr-security-transition-2`: an `allow-discrete` transition of a
/// custom property holds its tainted before-change value, so a `url` built
/// from it stays invalid (`none`) while the transition runs.
#[test]
fn custom_property_transition_keeps_the_before_change_taint() {
    use crate::frame::inset_animation_work_tests::Clock;
    use crate::layout::LayoutEngine;
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = crate::html::parse_html(&format!(r#"<style>
        #dut {{ --w: attr(data-leak type(<url>)); background-image: var(--w); transition: --w 100s allow-discrete; }}
        #dut.go {{ --w: url("data:,harmless"); }}
    </style><div id=dut data-leak='url("{U}")'>poc</div>"#));
    let id = doc.get_element_by_id("dut").unwrap();
    let mut engine = LayoutEngine::new();
    clock.set(start);
    engine.layout(&mut doc, 400.0);
    doc.sync_transitions(start);
    doc.set_attribute(id, "class", "go");
    clock.set(start + Duration::from_millis(10));
    engine.layout(&mut doc, 400.0);
    doc.sync_transitions(start + Duration::from_millis(10));
    let running = doc.transition_states.get(&id).is_some_and(|states| states.iter().any(|state| state.property == "--w"));
    assert!(running, "the --w transition starts");
    // The first frame samples the before-change (tainted) value, which the
    // cascade substitutes into `var(--w)`: the url stays invalid.
    let frame = start + Duration::from_millis(20);
    doc.tick_animations(frame);
    clock.set(frame);
    engine.layout(&mut doc, 400.0);
    doc.sync_transitions(frame);
    assert_eq!(doc.computed_style_property_current(id, "background-image"), "none");
    assert!(doc.transition_states.get(&id).is_some_and(|states| states.len() == 1),
        "the transition's own sample is not a new after-change value");
    // Past 50% the discrete sample is the untainted after-change value.
    let late = start + Duration::from_millis(60_000);
    doc.tick_animations(late);
    clock.set(late);
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "background-image"), r#"url("data:,harmless")"#);
}
