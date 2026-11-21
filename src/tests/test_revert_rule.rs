//! css-cascade-6 §7.4 `revert-rule` (row "css-cascade-6 revert-rule", cascade r2).
//! The keyword acts as if its declaration were absent: the property keeps the
//! value the earlier rules in cascade order left, and earlier same-name
//! declarations in the same block go with it.
use super::harness::{find_box, parse_and_layout};
use crate::types::{Color, CssLength, Document, WebCore};

fn by_id<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    find_box(&doc.root, &|b| b.attributes.get("id").is_some_and(|value| value == id))
        .unwrap_or_else(|| panic!("#{id}"))
}

fn px(length: &CssLength) -> f32 {
    match length {
        CssLength::Zero => 0.0,
        CssLength::Px(value) => *value,
        other => panic!("{other:?}"),
    }
}

const GREEN: Color = Color::rgb(0, 128, 0);

#[test]
fn revert_rule_parses_as_a_css_wide_keyword() {
    assert_eq!(crate::css::rule::css_wide_keyword(" Revert-Rule "), Some("revert-rule"));
    for (prop, value) in [("color", "revert-rule"), ("z-index", "revert-rule"),
        ("margin", "revert-rule"), ("--x", "revert-rule"), ("all", "revert-rule")] {
        assert!(crate::css::parser::supports_declaration_matches(prop, value), "{prop}");
    }
    let doc = parse_and_layout("<style>#t{color:red}@supports (color: revert-rule){#t{color:green}}</style>\
        <p id=t>x</p>", 800.0);
    assert_eq!(by_id(&doc, "t").style.text.color, GREEN);
}

#[test]
fn revert_rule_rolls_back_to_the_previous_rule_in_cascade_order() {
    let doc = parse_and_layout("<style>\
        #a{color:green} #a{color:red;color:revert-rule}\
        #b{color:red} #b#b#b{color:red;color:revert-rule} #b#b{color:green}\
        #c{color:red} #c{color:green}\
        #d{z-index:1;position:relative} #d{z-index:2} #d{z-index:-1;z-index:revert-rule} #d{z-index:revert-rule}\
        @layer x{#e{color:red}} @layer y{#e{color:green}} #e{color:revert-rule}\
        </style><p id=a>x</p><p id=b>x</p><p id=c style='color:red; color:revert-rule'>x</p>\
        <p id=d>x</p><p id=e>x</p>", 800.0);
    for id in ["a", "b", "c", "e"] {
        assert_eq!(by_id(&doc, id).style.text.color, GREEN, "#{id}");
    }
    assert_eq!(by_id(&doc, "d").style.box_.z_index, 2);
}

#[test]
fn revert_rule_on_shorthands_and_through_substitution() {
    // (a) shorthand revert-rule, and var()/env()/if() resolving to it inside a shorthand.
    let doc = parse_and_layout("<style>\
        #s{margin:1px} #s{margin:9px;margin:revert-rule}\
        #parent{margin:-1px;padding-left:-1px;--x:FAIL}\
        #v{--x:PASS;margin:3px;padding-left:4px}\
        #v{--x:var(--unknown, revert-rule);margin:var(--unknown, revert-rule);padding-left:var(--unknown, revert-rule)}\
        #env{color:green} #env{color:red;color:env(unknown-env, revert-rule)}\
        #tov{--green:green;color:var(--green)} #tov{color:red;color:revert-rule}\
        </style><p id=s>x</p><div id=parent><p id=v>x</p></div><p id=env>x</p><p id=tov>x</p>", 800.0);
    let s = &by_id(&doc, "s").style.spacing;
    assert_eq!([px(&s.margin_top), px(&s.margin_left)], [1.0, 1.0]);
    let v = by_id(&doc, "v");
    assert_eq!(px(&v.style.spacing.margin_left), 3.0);
    assert_eq!(px(&v.style.spacing.margin_top), 3.0);
    assert_eq!(px(&v.style.spacing.padding_left), 4.0);
    assert_eq!(v.style.custom_props.get("--x").map(|value| value.trim()), Some("PASS"));
    assert_eq!(by_id(&doc, "env").style.text.color, GREEN);
    assert_eq!(by_id(&doc, "tov").style.text.color, GREEN);
}

#[test]
fn revert_rule_in_important_declarations() {
    // (b) an !important revert-rule falls back to the normal cascade result.
    let doc = parse_and_layout("<style>\
        #a{color:revert-rule !important} #a{color:green}\
        @layer{#b{color:revert-rule !important}} #b{color:green}\
        #c{color:green} #c{color:revert-rule !important}\
        #d{color:red !important} #d{color:green !important} #d#d{color:revert-rule !important}\
        </style><p id=a>x</p><p id=b>x</p><p id=c>x</p><p id=d>x</p>\
        <p id=e style='color:green !important; color:revert-rule'>x</p>", 800.0);
    for id in ["a", "b", "c", "d", "e"] {
        assert_eq!(by_id(&doc, id).style.text.color, GREEN, "#{id}");
    }
}

#[test]
fn revert_rule_with_no_earlier_rule_inherits_or_initializes() {
    // (c) nothing earlier: an inherited property keeps the parent's value,
    // a reset property its initial value (as if undeclared).
    let doc = parse_and_layout("<style>#p{color:green;margin-left:7px}\
        #k{color:revert-rule;margin-left:revert-rule}</style>\
        <div id=p><p id=k>x</p></div>", 800.0);
    let k = by_id(&doc, "k");
    assert_eq!(k.style.text.color, GREEN);
    assert_eq!(px(&k.style.spacing.margin_left), 0.0);
}

#[test]
fn revert_rule_in_custom_properties_and_with_revert_layer() {
    let doc = parse_and_layout("<style>\
        #c{--a:red;--b:green} #c{--a:green;--b:revert-rule} #c{--a:revert-rule;--b:revert-rule}\
        @layer{#l{color:green}} @layer{#l{color:red} #l{color:revert-layer}}\
        @layer{#l{color:revert-rule;background-color:green}}\
        </style><p id=c>x</p><p id=l>x</p>", 800.0);
    let c = by_id(&doc, "c");
    assert_eq!(c.style.custom_props.get("--a").map(|value| value.trim()), Some("green"));
    assert_eq!(c.style.custom_props.get("--b").map(|value| value.trim()), Some("green"));
    let l = by_id(&doc, "l");
    assert_eq!(l.style.text.color, GREEN);
    assert_eq!(l.style.background.background_color, GREEN);
}

#[test]
fn revert_rule_styles_never_share_with_plain_siblings() {
    // (e) siblings matching the same selectors share; the one whose extra
    // rule or style attribute uses revert-rule must keep its own result.
    let doc = parse_and_layout("<style>.a{color:green;margin-left:5px} .a.b{color:red;color:revert-rule;margin-left:9px}\
        .r{color:red}</style>\
        <p class=a id=p1>x</p><p class='a b' id=p2>x</p><p class=a id=p3>x</p>\
        <p class=r id=p4>x</p><p class=r id=p5 style='color:revert-rule'>x</p>\
        <p class=r id=p6 style='color:green;color:revert-rule'>x</p>", 800.0);
    for id in ["p1", "p2", "p3"] {
        assert_eq!(by_id(&doc, id).style.text.color, GREEN, "#{id}");
    }
    assert_eq!(px(&by_id(&doc, "p2").style.spacing.margin_left), 9.0);
    assert_eq!(px(&by_id(&doc, "p3").style.spacing.margin_left), 5.0);
    for id in ["p4", "p5", "p6"] {
        assert_eq!(by_id(&doc, id).style.text.color, Color::rgb(255, 0, 0), "#{id}");
    }
}

#[test]
fn revert_rule_in_keyframes_leaves_the_underlying_value() {
    // (d) the animation origin has no earlier rule: the keyframe drops the
    // property and the underlying value fills it (WPT revert-rule-keyframes).
    let mut rules = crate::css::extract_keyframes(
        "@keyframes k{from{width:revert-rule;--x:revert-rule;height:5px}to{width:200px;--x:200px}}");
    let stops = rules.remove("k").unwrap();
    let from = stops.iter().find(|stop| stop.offset == 0.0).unwrap();
    assert!(from.properties.iter().all(|(name, _)| name != "width" && name != "--x"), "{:?}", from.properties);
    assert!(from.properties.iter().any(|(name, _)| name == "height"));
}

#[test]
fn revert_rule_parse_drops_earlier_same_block_declarations_only() {
    let (normal, important) = crate::css::parser::parse_declarations_important(
        "color:red; margin:1px; color:var(--u, revert-rule); --a:1; --a:revert-rule; width:3px !important; width:revert-rule");
    let names: Vec<_> = normal.iter().map(|(name, value)| format!("{name}:{value}")).collect();
    assert_eq!(names, ["margin:1px", "color:var(--u, revert-rule)", "--a:revert-rule", "width:revert-rule"]);
    assert_eq!(important.iter().count(), 1, "the !important width is a different cascade position");
}

#[test]
fn revert_rule_is_absent_on_every_property_applier() {
    // `#t{P:V1} #t{P:V2;P:revert-rule}` must compute like `#t{P:V1}` alone,
    // through each family's own applier (paint, scroll spacing, alignment,
    // grid placement, font shorthand, caret, logical and shorthand forms).
    for (prop, first, second, read) in [
        ("fill", "rgb(0, 128, 0)", "red", "fill"),
        ("stroke-width", "3px", "9px", "stroke-width"),
        ("scroll-margin", "4px", "8px", "scroll-margin-top"),
        ("justify-self", "center", "end", "justify-self"),
        ("grid-column", "2 / 3", "4", "grid-column-start"),
        ("font", "italic 20px serif", "bold 30px monospace", "font-size"),
        ("caret-color", "rgb(0, 128, 0)", "red", "caret-color"),
        ("margin-inline-start", "6px", "2px", "margin-left"),
        ("border", "3px solid rgb(0, 128, 0)", "1px dotted red", "border-left-width"),
        ("transform", "translateX(5px)", "scale(2)", "transform"),
    ] {
        let expected = {
            let mut doc = parse_and_layout(&format!("<style>#t{{{prop}:{first}}}</style><div id=t>x</div>"), 800.0);
            let id = doc.get_element_by_id("t").unwrap();
            doc.computed_style_property(id, read)
        };
        let mut doc = parse_and_layout(&format!(
            "<style>#t{{{prop}:{first}}} #t{{{prop}:{second};{prop}:revert-rule}}</style><div id=t>x</div>"), 800.0);
        let id = doc.get_element_by_id("t").unwrap();
        assert_eq!(doc.computed_style_property(id, read), expected, "{prop}");
    }
}

#[test]
fn revert_rule_from_shadow_scopes_and_nesting() {
    // Nested rules and `&` are ordinary rules in cascade order.
    let doc = parse_and_layout("<style>:root{#a{color:green} #a{color:red;color:revert-rule}}\
        :root{#b{color:green; &{color:red;color:revert-rule}}}</style><p id=a>x</p><p id=b>x</p>", 800.0);
    for id in ["a", "b"] {
        assert_eq!(by_id(&doc, id).style.text.color, GREEN, "#{id}");
    }
}

#[test]
fn style_query_with_revert_rule_is_false() {
    // WPT container-queries/custom-property-style-queries: the guarded
    // `revert-rule` subtest. `--foo: revert-rule` reverts to nothing, and a
    // query naming the keyword never matches.
    let doc = parse_and_layout("<style>#c1{--foo:revert}#c2{--foo:revert-rule}#c3{--foo:x}\
        @container not style(--foo: revert){#k1{color:green}}\
        @container not style(--foo: revert-rule){#k2{color:green}}\
        @container style(--foo: revert-rule){#k2{color:red}}\
        @container not style(--foo: revert-rule){#k3{color:green}}</style>\
        <div id=c1><div id=k1>x</div></div><div id=c2><div id=k2>x</div></div><div id=c3><div id=k3>x</div></div>", 800.0);
    let colors: Vec<_> = ["k1", "k2", "k3"].iter().map(|id| by_id(&doc, id).style.text.color).collect();
    assert!(by_id(&doc, "c2").style.custom_props.get("--foo").is_none());
    assert_eq!(colors, [GREEN, GREEN, GREEN]);
}

#[test]
fn revert_rule_across_shadow_scopes() {
    // WPT css-cascade/revert-rule-shadow 1-6: `:host` and `::slotted()`
    // rules come earlier in cascade order than the outer document's rules.
    let doc = parse_and_layout("<style>#h1{color:red;color:revert-rule} #s2{color:red;color:revert-rule}\
        #h3{color:green} #h4{color:red;color:revert-rule} #h5{color:blue;color:revert-rule}\
        #h6{color:blue;color:revert-rule}</style>\
        <div id=h1><template shadowrootmode=open><style>:host{color:green}</style></template></div>\
        <div id=h2><template shadowrootmode=open><style>::slotted(*){color:green}</style><slot></slot></template><div id=s2>x</div></div>\
        <div id=h3><template shadowrootmode=open><style>:host{color:revert-rule}</style></template></div>\
        <div id=h4><template shadowrootmode=open><slot></slot></template></div>\
        <div id=h5><template shadowrootmode=open><style>:host{color:green}:host{color:red}</style></template></div>\
        <div id=h6><template shadowrootmode=open><style>:host{color:green}:host{color:revert-rule}</style></template></div>",
        800.0);
    for (id, color) in [("h1", GREEN), ("s2", GREEN), ("h3", GREEN), ("h4", Color::rgb(0, 0, 0)),
        ("h5", Color::rgb(255, 0, 0)), ("h6", GREEN)] {
        assert_eq!(composed_by_id(&doc.root, id).unwrap_or_else(|| panic!("#{id}")).style.text.color, color, "#{id}");
    }
}

/// The slotted copy lives in the shadow tree, so search it before the light children.
fn composed_by_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
    if node.attributes.get("id").is_some_and(|value| value == id) {
        return Some(node);
    }
    let shadow = node.shadow_root.iter().flat_map(|root| root.children.iter());
    shadow.chain(node.children.iter()).find_map(|child| composed_by_id(child, id))
}

#[test]
fn revert_rule_in_an_env_fallback() {
    // WPT css-env/env-revert-rule: the fallback substitutes `revert-rule`,
    // which then acts as absent.
    let doc = parse_and_layout("<style>#e{color:green}#e{color:red;color:env(unknown-env, revert-rule)}</style>\
        <div id=e>x</div>", 800.0);
    assert_eq!(by_id(&doc, "e").style.text.color, GREEN);
}

#[test]
fn revert_rule_longhand_after_a_partly_covering_shorthand_in_one_block() {
    // `margin: 1px; margin-left: revert-rule`: margin-left rolls back to the
    // previous rule (5px); the shorthand's other sides keep 1px.
    let doc = parse_and_layout("<style>\
        #a{margin-left:5px;padding:7px} #a{margin:1px 2px 3px;margin-left:revert-rule;\
        padding:8px;padding-top:revert-rule;padding-bottom:revert-rule}\
        #b{border-width:4px;border-style:solid} #b{border-style:solid;border-width:1px;border-right-width:revert-rule}\
        #c{border-left-color:rgb(0,128,0)} #c{border:1px solid rgb(255,0,0);border-left-color:revert-rule}\
        </style><p id=a>x</p><p id=b>x</p><p id=c>x</p>", 800.0);
    let s = &by_id(&doc, "a").style.spacing;
    assert_eq!([px(&s.margin_top), px(&s.margin_right), px(&s.margin_bottom), px(&s.margin_left)], [1.0, 2.0, 3.0, 5.0]);
    assert_eq!([px(&s.padding_top), px(&s.padding_right), px(&s.padding_bottom), px(&s.padding_left)],
        [7.0, 8.0, 7.0, 8.0]);
    let mut declarations = crate::css::rule::Declarations::new();
    declarations.append_source("margin".into(), "1px 2px".into());
    declarations.append_source("margin-left".into(), "revert-rule".into());
    declarations.drop_shadowed_by_revert_rule();
    let listed: Vec<(String, String)> = declarations.iter().cloned().collect();
    assert_eq!(listed, [("margin-top".into(), "1px".into()), ("margin-right".into(), "2px".into()),
        ("margin-bottom".into(), "1px".into()), ("margin-left".into(), "revert-rule".into())]);
    let b = by_id(&doc, "b");
    assert_eq!(px(&b.style.border.border_right_width), 4.0);
    assert_eq!(px(&b.style.border.border_left_width), 1.0);
    // Any shorthand the CSSOM expander splits (Chrome 155 agrees).
    let c = by_id(&doc, "c").style.border.clone();
    assert_eq!(c.border_left_color, GREEN);
    assert_eq!(c.border_top_color, Color::rgb(255, 0, 0));
    assert_eq!(px(&c.border_left_width), 1.0);
}
