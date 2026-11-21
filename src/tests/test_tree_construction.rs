//! Tree-construction conformance — OUR OWN suite.
//!
//! Each case is a fragment of markup and the DOM a browser builds from it. The
//! expectations were generated from `Chrome --headless --dump-dom` by
//! `/tmp/webcore-html/gen/gen.py`; the `<noscript>` case below also records
//! the scripting-disabled tree used by webcore's default parser.
//!
//! The comparison is a CANONICAL TREE: one line per node, two spaces of indent
//! per level, `tag[attr=value,…]` with attributes sorted, `"text"` for a text
//! run, `<!--data-->` for a comment. Whitespace-only text is dropped and text
//! runs are collapsed — webcore collapses whitespace at PARSE time and a
//! browser does it at layout time, so comparing it verbatim would fail on a
//! difference that is not a defect. Structure, attributes and visible text are
//! what this pins down, which is exactly where the tree-construction bugs live.
//!
//! An external suite (html5lib-tests) is the eventual goal; this is ours until
//! then, and it stays useful afterwards because it is small enough to read.

use crate::types::WebCore;
use crate::{parse_html, parse_html_with_scripts};
use std::cell::RefCell;
use std::rc::Rc;

/// Render one node in the canonical form described above.
fn canon_into(doc: &crate::types::Document, node: &WebCore, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    if node.is_pseudo_element() {
        return;
    } // generated content is not a node
    if node.tag == "#text" {
        let t: Vec<&str> = node.text.split_whitespace().collect();
        if !t.is_empty() {
            out.push_str(&format!("{}\"{}\"\n", pad, t.join(" ")));
        }
        return;
    }
    if node.tag == "#comment" {
        let t: Vec<&str> = node.text.split_whitespace().collect();
        out.push_str(&format!("{}<!--{}-->\n", pad, t.join(" ")));
        return;
    }
    let mut attrs: Vec<(&String, &String)> = node.attributes.iter().collect();
    attrs.sort_by(|a, b| a.0.cmp(b.0));
    let a = if attrs.is_empty() {
        String::new()
    } else {
        format!(
            "[{}]",
            attrs
                .iter()
                .map(|(k, v)| format!("{}={}", k, v))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    out.push_str(&format!("{}{}{}\n", pad, node.tag, a));
    // An element's OWN text is emitted as a text child. webcore keeps the
    // content of `<style>`, `<title>` and `<textarea>` on the element rather
    // than in a child node — an internal choice — but the DOM those elements
    // present has one text child, and that is what a browser reports. Modelling
    // it here keeps this suite about TREE CONSTRUCTION; that `childNodes` does
    // not yet report it is an interface gap tracked separately.
    if !node.text.is_empty() && node.tag != "#text" {
        let t: Vec<&str> = node.text.split_whitespace().collect();
        if !t.is_empty() {
            out.push_str(&format!("{}  \"{}\"\n", pad, t.join(" ")));
        }
    }
    for c in &node.children {
        canon_into(doc, c, depth + 1, out);
    }
    // A template's parsed children are its CONTENT (HTML §4.12.3), written
    // as html5lib's tree-construction format does: a `content` line.
    if let Some(content) = doc.template_content_box(node.node_id) {
        out.push_str(&format!("{}  content\n", pad));
        for c in &content.children {
            canon_into(doc, c, depth + 2, out);
        }
    }
}

fn canon(html: &str) -> String {
    let doc = parse_html(html);
    let mut s = String::new();
    canon_into(&doc, &doc.root, 0, &mut s);
    s
}

fn find_tag<'a>(node: &'a WebCore, tag: &str) -> Option<&'a WebCore> {
    if node.tag == tag {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_tag(child, tag))
}

#[test]
fn inline_svg_projects_native_children_into_the_tree() {
    let doc = parse_html(
        r##"<svg width="16" height="16"><g id="icon"><path xlink:href="#p" d="M0 0h10v10z"/></g></svg>"##,
    );
    let svg = find_tag(&doc.root, "svg").expect("svg node");
    let group = svg
        .children
        .iter()
        .find(|child| child.tag == "g")
        .expect("g child");
    let path = group
        .children
        .iter()
        .find(|child| child.tag == "path")
        .expect("path child");
    assert!(svg.svg_document.is_some());
    assert_eq!(group.attributes.get("id").map(String::as_str), Some("icon"));
    assert_eq!(
        path.attributes.get("xlink:href").map(String::as_str),
        Some("#p")
    );
}

#[test]
fn inline_svg_script_uses_script_hook() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let seen_for_hook = seen.clone();
    let _doc = parse_html_with_scripts(
        r#"<svg><script type="application/ecmascript">window.__svg = 1;</script></svg>"#,
        "",
        |_, _| {},
        move |tag, attrs, text| {
            seen_for_hook.borrow_mut().push((
                tag.to_string(),
                attrs.get("type").cloned(),
                text.trim().to_string(),
            ));
            true
        },
    );
    assert_eq!(
        seen.borrow().as_slice(),
        &[(
            "script".to_string(),
            Some("application/ecmascript".to_string()),
            "window.__svg = 1;".to_string()
        )]
    );
}

#[test]
fn inline_svg_projects_mixed_text_in_order_with_stable_element_paths() {
    for (markup, leading, inner, trailing) in [
        ("<text>A<tspan>B</tspan>C</text>", "A", "B", "C"),
        ("<text>\u{e9}<![CDATA[<&]]><tspan>\u{3b2}</tspan><![CDATA[>]]>\u{4e2d}</text>",
            "\u{e9}<&", "\u{3b2}", ">\u{4e2d}"),
        ("<text> <tspan>B</tspan> </text>", " ", "B", " "),
    ] {
        let doc = parse_html(&format!("<svg>{markup}</svg>"));
        let text = find_tag(&doc.root, "text").unwrap();
        assert_eq!(text.svg_tree_path.as_deref(), Some(&[0][..]));
        assert_eq!(text.children.len(), 3, "{markup}");
        assert_eq!(text.children[0].tag, "#text");
        assert_eq!(text.children[0].text, leading);
        assert_eq!(text.children[1].tag, "tspan");
        assert_eq!(text.children[1].svg_tree_path.as_deref(), Some(&[0, 0][..]));
        assert_eq!(text.children[1].children[0].text, inner);
        assert_eq!(text.children[2].tag, "#text");
        assert_eq!(text.children[2].text, trailing);
        assert!(text.children[0].svg_tree_path.is_none());
        assert!(text.children[2].svg_tree_path.is_none());
    }
}

#[test]
fn inline_svg_mixed_text_projection_roundtrips_through_dom_source() {
    let original = "<svg> <text>A<![CDATA[<&]]><tspan>\u{3b2}</tspan>C\u{4e2d}</text> <g/> </svg>";
    let doc = parse_html(original);
    let svg = find_tag(&doc.root, "svg").unwrap();
    assert_eq!(svg.children.len(), 5);
    assert_eq!(svg.children[0].text, " ");
    assert_eq!(svg.children[2].text, " ");
    assert_eq!(svg.children[4].text, " ");
    assert_eq!(svg.children[3].svg_tree_path.as_deref(), Some(&[1][..]));
    let source = crate::svg::build_inline_svg_source_from_node(svg);
    let reparsed = crate::svg::parse_svg_document(&source.markup).unwrap();
    let native = svg.svg_document.as_deref().unwrap();
    assert_eq!(reparsed.root.children, native.root.children);
    assert_eq!(reparsed.root.text, native.root.text);
    assert_eq!(reparsed.root.text_runs, native.root.text_runs);

    let roundtrip = parse_html(&source.markup);
    let projected = find_tag(&roundtrip.root, "svg").unwrap();
    fn ordered_nodes(node: &WebCore, out: &mut Vec<(String, String, Option<Vec<usize>>)>) {
        out.push((node.tag.clone(), node.text.clone(), node.svg_tree_path.clone()));
        for child in &node.children {
            ordered_nodes(child, out);
        }
    }
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    ordered_nodes(svg, &mut expected);
    ordered_nodes(projected, &mut actual);
    assert_eq!(actual, expected);
}

/// (markup, expected canonical tree) — cases webcore matches a browser on.
const CASES: &[(&str, &str)] = &[
    (
        "<table><thead><tr><th>H<tbody><td><b>F<tr><td>S<tfoot><td>T</table>",
        "html
  head
  body
    table
      thead
        tr
          th
            \"H\"
      tbody
        tr
          td
            b
              \"F\"
        tr
          td
            \"S\"
      tfoot
        tr
          td
            \"T\"",
    ),
    (
        "<table><tr><td>a</td></tr></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"",
    ),
    (
        "<table><caption>c</caption><tr><td>a</td></tr></table>",
        "html
  head
  body
    table
      caption
        \"c\"
      tbody
        tr
          td
            \"a\"",
    ),
    (
        "<table><thead><tr><td>h</td></tr></thead><tr><td>b</td></tr></table>",
        "html
  head
  body
    table
      thead
        tr
          td
            \"h\"
      tbody
        tr
          td
            \"b\"",
    ),
    (
        "<div><table>stray<tr><td>c</td></tr></table></div>",
        "html
  head
  body
    div
      \"stray\"
      table
        tbody
          tr
            td
              \"c\"",
    ),
    (
        "<table><tr><td>a</td></tr><tr><td>b</td></tr></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
        tr
          td
            \"b\"",
    ),
    (
        "<p><b>1<i>2</b>3</i></p>",
        "html
  head
  body
    p
      b
        \"1\"
        i
          \"2\"
      i
        \"3\"",
    ),
    (
        "<div><b>1<p>2</b>3</p></div>",
        "html
  head
  body
    div
      b
        \"1\"
      p
        b
          \"2\"
        \"3\"",
    ),
    (
        "<div><b><i><u>x</b>y</i>z</u></div>",
        "html
  head
  body
    div
      b
        i
          u
            \"x\"
      i
        u
          \"y\"
      u
        \"z\"",
    ),
    (
        "<div><a href=\"1\">1<a href=\"2\">2</a>3</div>",
        "html
  head
  body
    div
      a[href=1]
        \"1\"
      a[href=2]
        \"2\"
      \"3\"",
    ),
    (
        "<div><nobr>1<nobr>2</nobr></div>",
        "html
  head
  body
    div
      nobr
        \"1\"
      nobr
        \"2\"",
    ),
    (
        "<section><b>x</section>y",
        "html
  head
  body
    section
      b
        \"x\"
    b
      \"y\"",
    ),
    (
        "<section><span>x</section>y",
        "html
  head
  body
    section
      span
        \"x\"
    \"y\"",
    ),
    (
        "<b><section>x</section></b>",
        "html
  head
  body
    b
      section
        \"x\"",
    ),
    (
        "<em>1<div>2</div>3</em>",
        "html
  head
  body
    em
      \"1\"
      div
        \"2\"
      \"3\"",
    ),
    (
        "<p>a<div>b</div>",
        "html
  head
  body
    p
      \"a\"
    div
      \"b\"",
    ),
    (
        "<p>a<p>b",
        "html
  head
  body
    p
      \"a\"
    p
      \"b\"",
    ),
    (
        "<ul><li>a<li>b</ul>",
        "html
  head
  body
    ul
      li
        \"a\"
      li
        \"b\"",
    ),
    (
        "<dl><dt>a<dd>b</dl>",
        "html
  head
  body
    dl
      dt
        \"a\"
      dd
        \"b\"",
    ),
    (
        "<div CLASS=x class=y>t</div>",
        "html
  head
  body
    div[class=x]
      \"t\"",
    ),
    (
        "<div><!bogus><p>x</p></div>",
        "html
  head
  body
    div
      <!--bogus-->
      p
        \"x\"",
    ),
    (
        "<div>a<!--c-->b</div>",
        "html
  head
  body
    div
      \"a\"
      <!--c-->
      \"b\"",
    ),
    (
        "<style>a > b { color: red }</style><p>x</p>",
        "html
  head
    style
      \"a > b { color: red }\"
  body
    p
      \"x\"",
    ),
    (
        "<title>T</title><p>x</p>",
        "html
  head
    title
      \"T\"
  body
    p
      \"x\"",
    ),
    (
        "<select><option>A</option><option selected>B</option></select>",
        "html
  head
  body
    select
      option
        \"A\"
      option[selected=]
        \"B\"",
    ),
    (
        "<div>&amp;&copy;&notin;&#128;&#x1F600;&notit;</div>",
        "html
  head
  body
    div
      \"&©∉€😀¬it;\"",
    ),
    (
        "<p title=\"a&copy=1\">x</p>",
        "html
  head
  body
    p[title=a&copy=1]
      \"x\"",
    ),
    (
        "<div hidden>h</div>",
        "html
  head
  body
    div[hidden=]
      \"h\"",
    ),
    (
        "<input type=hidden><input type=checkbox checked>",
        "html
  head
  body
    input[type=hidden]
    input[checked=,type=checkbox]",
    ),
    (
        "<table><form><tr><td>x</td></tr></form></table>",
        "html
  head
  body
    table
      form
      tbody
        tr
          td
            \"x\"",
    ),
    (
        "<div><td>orphan</td></div>",
        "html
  head
  body
    div
      \"orphan\"",
    ),
    (
        "<li>orphan li",
        "html
  head
  body
    li
      \"orphan li\"",
    ),
    (
        "<dialog>closed</dialog><dialog open>open</dialog>",
        "html
  head
  body
    dialog
      \"closed\"
    dialog[open=]
      \"open\"",
    ),
    (
        "<div><span>a</span><span>b</span></div>",
        "html
  head
  body
    div
      span
        \"a\"
      span
        \"b\"",
    ),
    (
        "<p>x<b>y</b><i>z</i></p>",
        "html
  head
  body
    p
      \"x\"
      b
        \"y\"
      i
        \"z\"",
    ),
    (
        "<table><tbody><tr><td>explicit</td></tr></tbody></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"explicit\"",
    ),
    (
        "<div><p>a<p>b</div>",
        "html
  head
  body
    div
      p
        \"a\"
      p
        \"b\"",
    ),
    (
        "<div><p>a<ul><li>x</li></ul></div>",
        "html
  head
  body
    div
      p
        \"a\"
      ul
        li
          \"x\"",
    ),
    (
        "<ol><li>a<li>b<li>c</ol>",
        "html
  head
  body
    ol
      li
        \"a\"
      li
        \"b\"
      li
        \"c\"",
    ),
    (
        "<dl><dt>a<dt>b<dd>c</dl>",
        "html
  head
  body
    dl
      dt
        \"a\"
      dt
        \"b\"
      dd
        \"c\"",
    ),
    (
        "<select><option>A<option>B</select>",
        "html
  head
  body
    select
      option
        \"A\"
      option
        \"B\"",
    ),
    (
        "<select><optgroup label=\"g\"><option>A<optgroup label=\"h\"><option>B</select>",
        "html
  head
  body
    select
      optgroup[label=g]
        option
          \"A\"
      optgroup[label=h]
        option
          \"B\"",
    ),
    (
        "<table><colgroup><col><col></colgroup><tr><td>x</td></tr></table>",
        "html
  head
  body
    table
      colgroup
        col
        col
      tbody
        tr
          td
            \"x\"",
    ),
    (
        "<table><tr><td>a<td>b</table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
          td
            \"b\"",
    ),
    (
        "<table><thead><tr><th>h</table>",
        "html
  head
  body
    table
      thead
        tr
          th
            \"h\"",
    ),
    (
        "<table><tr><td>a</table><p>after</p>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
    p
      \"after\"",
    ),
    (
        "<table><tr><td><table><tr><td>deep</td></tr></table></td></tr></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            table
              tbody
                tr
                  td
                    \"deep\"",
    ),
    (
        "<div><button>a<button>b</div>",
        "html
  head
  body
    div
      button
        \"a\"
      button
        \"b\"",
    ),
    (
        "<div><a><div>block in a</div></a></div>",
        "html
  head
  body
    div
      a
        div
          \"block in a\"",
    ),
    (
        "<div><b><b>double</b></b></div>",
        "html
  head
  body
    div
      b
        b
          \"double\"",
    ),
    (
        "<div><i>a<b>b</i>c</b></div>",
        "html
  head
  body
    div
      i
        \"a\"
        b
          \"b\"
      b
        \"c\"",
    ),
    (
        "<p><em>x</p>y",
        "html
  head
  body
    p
      em
        \"x\"
    em
      \"y\"",
    ),
    (
        "<div>a<br>b</div>",
        "html
  head
  body
    div
      \"a\"
      br
      \"b\"",
    ),
    (
        "<div><img src=\"x.png\" alt=\"a\"></div>",
        "html
  head
  body
    div
      img[alt=a,src=x.png]",
    ),
    (
        "<div><input value=\"v\" disabled></div>",
        "html
  head
  body
    div
      input[disabled=,value=v]",
    ),
    (
        "<template><p>t</p></template>",
        "html
  head
    template
      content
        p
          \"t\"
  body",
    ),
    (
        "<div><template><td>x</td></template></div>",
        "html
  head
  body
    div
      template
        content
          td
            \"x\"",
    ),
    (
        "<div>&lt;&gt;&quot;&apos;&nbsp;</div>",
        "html
  head
  body
    div
      \"<>\"'\"",
    ),
    (
        "<div>&#38;&#x26;&unknownref;</div>",
        "html
  head
  body
    div
      \"&&&unknownref;\"",
    ),
    (
        "<div class=\"a b\" id=\"i\" data-x=\"1\">t</div>",
        "html
  head
  body
    div[class=a b,data-x=1,id=i]
      \"t\"",
    ),
    (
        "<div>&#x0;&#xD800;&#x110000;</div>",
        "html
  head
  body
    div
      \"���\"",
    ),
    (
        "<p>a<span>b<em>c</em>d</span>e</p>",
        "html
  head
  body
    p
      \"a\"
      span
        \"b\"
        em
          \"c\"
        \"d\"
      \"e\"",
    ),
    (
        "<h1>a</h1><h2>b</h2>",
        "html
  head
  body
    h1
      \"a\"
    h2
      \"b\"",
    ),
    (
        "<blockquote><p>q</p></blockquote>",
        "html
  head
  body
    blockquote
      p
        \"q\"",
    ),
    (
        "<figure><figcaption>c</figcaption><img src=\"i.png\"></figure>",
        "html
  head
  body
    figure
      figcaption
        \"c\"
      img[src=i.png]",
    ),
    (
        "<details><summary>s</summary><p>d</p></details>",
        "html
  head
  body
    details
      summary
        \"s\"
      p
        \"d\"",
    ),
    (
        "<div><span></span></div>",
        "html
  head
  body
    div
      span",
    ),
    (
        "<div></div>",
        "html
  head
  body
    div",
    ),
    (
        "<p>",
        "html
  head
  body
    p",
    ),
    (
        "<div><p></p></div>",
        "html
  head
  body
    div
      p",
    ),
    (
        "<span><div>block in span</div></span>",
        "html
  head
  body
    span
      div
        \"block in span\"",
    ),
    (
        "<div><label for=\"x\">L</label><input id=\"x\"></div>",
        "html
  head
  body
    div
      label[for=x]
        \"L\"
      input[id=x]",
    ),
    (
        "<fieldset><legend>l</legend><input></fieldset>",
        "html
  head
  body
    fieldset
      legend
        \"l\"
      input",
    ),
    (
        "<video controls><source src=\"a.mp4\"><track kind=\"subtitles\"></video>",
        "html
  head
  body
    video[controls=]
      source[src=a.mp4]
      track[kind=subtitles]",
    ),
    (
        "<picture><source srcset=\"a.webp\"><img src=\"a.png\"></picture>",
        "html
  head
  body
    picture
      source[srcset=a.webp]
      img[src=a.png]",
    ),
    (
        "<map name=\"m\"><area shape=\"rect\"></map>",
        "html
  head
  body
    map[name=m]
      area[shape=rect]",
    ),
    (
        "<ruby>base<rt>ann</rt></ruby>",
        "html
  head
  body
    ruby
      \"base\"
      rt
        \"ann\"",
    ),
    (
        "<div><wbr>x</div>",
        "html
  head
  body
    div
      wbr
      \"x\"",
    ),
    (
        "<div><bdi>a</bdi><bdo dir=\"rtl\">b</bdo></div>",
        "html
  head
  body
    div
      bdi
        \"a\"
      bdo[dir=rtl]
        \"b\"",
    ),
    (
        "<progress value=\"1\" max=\"2\"></progress><meter value=\"1\"></meter>",
        "html
  head
  body
    progress[max=2,value=1]
    meter[value=1]",
    ),
    (
        "<output>o</output><datalist><option value=\"a\"></datalist>",
        "html
  head
  body
    output
      \"o\"
    datalist
      option[value=a]",
    ),
    (
        "<div><ins>i</ins><del>d</del></div>",
        "html
  head
  body
    div
      ins
        \"i\"
      del
        \"d\"",
    ),
    (
        "<div><code>c</code><kbd>k</kbd><samp>s</samp><var>v</var></div>",
        "html
  head
  body
    div
      code
        \"c\"
      kbd
        \"k\"
      samp
        \"s\"
      var
        \"v\"",
    ),
    (
        "<div><sub>a</sub><sup>b</sup></div>",
        "html
  head
  body
    div
      sub
        \"a\"
      sup
        \"b\"",
    ),
    (
        "<div><small>s</small><mark>m</mark></div>",
        "html
  head
  body
    div
      small
        \"s\"
      mark
        \"m\"",
    ),
    (
        "<address>a</address><hr><main>m</main>",
        "html
  head
  body
    address
      \"a\"
    hr
    main
      \"m\"",
    ),
    (
        "<title>a<b>c</title><p>x</p>",
        "html
  head
    title
      \"a<b>c\"
  body
    p
      \"x\"",
    ),
    (
        "<textarea><p>x</p></textarea>",
        "html
  head
  body
    textarea
      \"<p>x</p>\"",
    ),
    (
        "<textarea>
first</textarea>",
        "html
  head
  body
    textarea
      \"first\"",
    ),
    (
        "<style><!--a{}--></style><p>x</p>",
        "html
  head
    style
      \"<!--a{}-->\"
  body
    p
      \"x\"",
    ),
    (
        "<xmp><b>x</b></xmp>",
        "html
  head
  body
    xmp
      \"<b>x</b>\"",
    ),
    (
        "<listing><b>x</b></listing>",
        "html
  head
  body
    listing
      b
        \"x\"",
    ),
    (
        "<plaintext><b>x</b>",
        "html
  head
  body
    plaintext
      \"<b>x</b>\"",
    ),
    (
        "<div>a</br>b</div>",
        "html
  head
  body
    div
      \"a\"
      br
      \"b\"",
    ),
    (
        "<div><div/>x</div>",
        "html
  head
  body
    div
      div
        \"x\"",
    ),
    (
        "<div a=1 b c=\"3\">t</div>",
        "html
  head
  body
    div[a=1,b=,c=3]
      \"t\"",
    ),
    (
        "<div a = 1>t</div>",
        "html
  head
  body
    div[a=1]
      \"t\"",
    ),
    (
        "<div a='q'>t</div>",
        "html
  head
  body
    div[a=q]
      \"t\"",
    ),
    (
        "<!DOCTYPE html><p>x</p>",
        "html
  head
  body
    p
      \"x\"",
    ),
    (
        "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\"><p>x</p>",
        "html
  head
  body
    p
      \"x\"",
    ),
    (
        "<p>x</p><!--after-->",
        "html
  head
  body
    p
      \"x\"
    <!--after-->",
    ),
    (
        "<!--before--><p>x</p>",
        "html
  head
  body
    p
      \"x\"",
    ),
    (
        "<body class=\"a\"><p>x</p><body class=\"b\">",
        "html
  head
  body[class=a]
    p
      \"x\"",
    ),
    (
        "<html lang=\"en\"><body><p>x</p>",
        "html[lang=en]
  head
  body
    p
      \"x\"",
    ),
    (
        "<div><form><form><input></form></div>",
        "html
  head
  body
    div
      form
        input",
    ),
    (
        "<table><tr><td>a</td></tr><caption>late</caption></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
      caption
        \"late\"",
    ),
    (
        "<a><table><a>x</a></table></a>",
        "html
  head
  body
    a
      a
        \"x\"
      table",
    ),
    (
        "<div><p><div>x</div></p></div>",
        "html
  head
  body
    div
      p
      div
        \"x\"
      p",
    ),
    (
        "<b>unclosed",
        "html
  head
  body
    b
      \"unclosed\"",
    ),
    (
        "<div><span><b>deep unclosed",
        "html
  head
  body
    div
      span
        b
          \"deep unclosed\"",
    ),
    (
        "<ul><li><ul><li>nested</ul></ul>",
        "html
  head
  body
    ul
      li
        ul
          li
            \"nested\"",
    ),
    (
        "<div>&#x41;&#65;&#X41;</div>",
        "html
  head
  body
    div
      \"AAA\"",
    ),
    (
        "<div>a&#65b</div>",
        "html
  head
  body
    div
      \"aAb\"",
    ),
    (
        "<div title=\"&#65;&amp;\">t</div>",
        "html
  head
  body
    div[title=A&]
      \"t\"",
    ),
    (
        "<div>&AMP;&Amp;</div>",
        "html
  head
  body
    div
      \"&&Amp;\"",
    ),
    (
        "<p>a<b>b<i>c</b>d</i>e</p>",
        "html
  head
  body
    p
      \"a\"
      b
        \"b\"
        i
          \"c\"
      i
        \"d\"
      \"e\"",
    ),
    (
        "<span><p>block in span</p></span>",
        "html
  head
  body
    span
      p
        \"block in span\"",
    ),
    (
        "<div><h1>a<h2>b</div>",
        "html
  head
  body
    div
      h1
        \"a\"
      h2
        \"b\"",
    ),
    (
        "<label><input type=checkbox>x</label>",
        "html
  head
  body
    label
      input[type=checkbox]
      \"x\"",
    ),
    (
        "<div hidden=\"until-found\">x</div>",
        "html
  head
  body
    div[hidden=until-found]
      \"x\"",
    ),
    (
        "<div><script>var a = \"<p>not markup</p>\";</script><p>real</p></div>",
        "html
  head
  body
    div
      script
        \"var a = \"<p>not markup</p>\";\"
      p
        \"real\"",
    ),
    // `parse_html` does not execute scripts, so body noscript is parsed markup.
    (
        "<div><noscript><p>fallback</p></noscript></div>",
        "html
  head
  body
    div
      noscript
        p
          \"fallback\"",
    ),
    (
        "<iframe><p>x</p></iframe>",
        "html
  head
  body
    iframe
      \"<p>x</p>\"",
    ),
    (
        "<div><object><param name=a value=b></object></div>",
        "html
  head
  body
    div
      object
        param[name=a,value=b]",
    ),
    (
        "<audio><source src=a.mp3></audio>",
        "html
  head
  body
    audio
      source[src=a.mp3]",
    ),
    (
        "<div contenteditable spellcheck=\"false\">t</div>",
        "html
  head
  body
    div[contenteditable=,spellcheck=false]
      \"t\"",
    ),
    (
        "<select><div>x</div><option>A</option></select>",
        "html
  head
  body
    select
      div
        \"x\"
      option
        \"A\"",
    ),
    (
        "<select><input><option>A</option></select>",
        "html
  head
  body
    select
    input
    option
      \"A\"",
    ),
    (
        "<table><select><option>A</option></select></table>",
        "html
  head
  body
    select
      option
        \"A\"
    table",
    ),
    (
        "<div><image src=\"i.png\"></div>",
        "html
  head
  body
    div
      img[src=i.png]",
    ),
    (
        "<div><isindex></div>",
        "html
  head
  body
    div
      isindex",
    ),
    (
        "<frameset><frame src=a></frameset>",
        "html
  head
  frameset
    frame[src=a]",
    ),
    (
        "<div><marquee>x</marquee></div>",
        "html
  head
  body
    div
      marquee
        \"x\"",
    ),
    (
        "<table><tr><td>a</td></tr></table><tr><td>stray</td></tr>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
    \"stray\"",
    ),
    (
        "<table><tbody><tr><td>a</td></tr></tbody><tbody><tr><td>b</td></tr></tbody></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"a\"
      tbody
        tr
          td
            \"b\"",
    ),
    (
        "<table><tr></tr><tr><td>x</td></tr></table>",
        "html
  head
  body
    table
      tbody
        tr
        tr
          td
            \"x\"",
    ),
    (
        "<table><td>no tr</td></table>",
        "html
  head
  body
    table
      tbody
        tr
          td
            \"no tr\"",
    ),
    (
        "<table><caption><p>c</p></caption><tr><td>x</td></tr></table>",
        "html
  head
  body
    table
      caption
        p
          \"c\"
      tbody
        tr
          td
            \"x\"",
    ),
    (
        "<ul><li>a<div>b</div></ul>",
        "html
  head
  body
    ul
      li
        \"a\"
        div
          \"b\"",
    ),
    (
        "<div><dt>a<dd>b</div>",
        "html
  head
  body
    div
      dt
        \"a\"
      dd
        \"b\"",
    ),
    (
        "<div a=\"&amp;&lt;&gt;\">t</div>",
        "html
  head
  body
    div[a=&<>]
      \"t\"",
    ),
    (
        "<div a=\"x&#38;y\">t</div>",
        "html
  head
  body
    div[a=x&y]
      \"t\"",
    ),
    (
        "<div>&notin</div>",
        "html
  head
  body
    div
      \"¬in\"",
    ),
    (
        "<div>&ampere;</div>",
        "html
  head
  body
    div
      \"&ere;\"",
    ),
    (
        "<div>a&#38;#38;b</div>",
        "html
  head
  body
    div
      \"a&#38;b\"",
    ),
    (
        "<p>a<wbr>b</p>",
        "html
  head
  body
    p
      \"a\"
      wbr
      \"b\"",
    ),
    (
        "<div><rb>x</rb><rtc>y</rtc></div>",
        "html
  head
  body
    div
      rb
        \"x\"
      rtc
        \"y\"",
    ),
    (
        "<div><data value=\"1\">d</data><time datetime=\"2020\">t</time></div>",
        "html
  head
  body
    div
      data[value=1]
        \"d\"
      time[datetime=2020]
        \"t\"",
    ),
    (
        "<div><abbr title=\"a\">A</abbr><dfn>d</dfn><q>q</q><cite>c</cite></div>",
        "html
  head
  body
    div
      abbr[title=a]
        \"A\"
      dfn
        \"d\"
      q
        \"q\"
      cite
        \"c\"",
    ),
    (
        "<div><s>s</s><u>u</u><strike>k</strike><big>b</big><tt>t</tt></div>",
        "html
  head
  body
    div
      s
        \"s\"
      u
        \"u\"
      strike
        \"k\"
      big
        \"b\"
      tt
        \"t\"",
    ),
    (
        "<div><center>c</center><font size=\"3\">f</font></div>",
        "html
  head
  body
    div
      center
        \"c\"
      font[size=3]
        \"f\"",
    ),
    (
        "<div><nobr>a</nobr><nobr>b</nobr></div>",
        "html
  head
  body
    div
      nobr
        \"a\"
      nobr
        \"b\"",
    ),
    (
        "<div><menu><li>m</li></menu><dir><li>d</li></dir></div>",
        "html
  head
  body
    div
      menu
        li
          \"m\"
      dir
        li
          \"d\"",
    ),
    (
        "<div><hgroup><h1>a</h1><p>b</p></hgroup></div>",
        "html
  head
  body
    div
      hgroup
        h1
          \"a\"
        p
          \"b\"",
    ),
    (
        "<div><search>s</search><aside>a</aside></div>",
        "html
  head
  body
    div
      search
        \"s\"
      aside
        \"a\"",
    ),
    (
        "<div><slot name=\"x\">fallback</slot></div>",
        "html
  head
  body
    div
      slot[name=x]
        \"fallback\"",
    ),
    (
        "<div><dialog open><p>d</p></dialog></div>",
        "html
  head
  body
    div
      dialog[open=]
        p
          \"d\"",
    ),
    (
        "<div><optgroup><option>A</option></optgroup></div>",
        "html
  head
  body
    div
      optgroup
        option
          \"A\"",
    ),
    (
        "<div><colgroup><col span=\"2\"></colgroup></div>",
        "html
  head
  body
    div",
    ),
    (
        "<p>a</p></p><p>b</p>",
        "html
  head
  body
    p
      \"a\"
    p
    p
      \"b\"",
    ),
    (
        "</div><p>x</p>",
        "html
  head
  body
    p
      \"x\"",
    ),
    (
        "<div><b></b></div>",
        "html
  head
  body
    div
      b",
    ),
    (
        "<a href=\"#\"><b>bold link</b></a>",
        "html
  head
  body
    a[href=#]
      b
        \"bold link\"",
    ),
    (
        "<div>text<div>nested</div>tail</div>",
        "html
  head
  body
    div
      \"text\"
      div
        \"nested\"
      \"tail\"",
    ),
    (
        "<div><table><tr><td><p>cell</p></td></tr></table></div>",
        "html
  head
  body
    div
      table
        tbody
          tr
            td
              p
                \"cell\"",
    ),
    (
        "<div><!--></div>",
        "html
  head
  body
    div
      <!---->",
    ),
    (
        "<div><!---></div>",
        "html
  head
  body
    div
      <!---->",
    ),
    (
        "<div><!-- a -- b --></div>",
        "html
  head
  body
    div
      <!--a -- b-->",
    ),
    (
        "<div a=\"1\"b=\"2\">t</div>",
        "html
  head
  body
    div[a=1,b=2]
      \"t\"",
    ),
    (
        "<div a>t</div>",
        "html
  head
  body
    div[a=]
      \"t\"",
    ),
    (
        "<DIV CLASS=\"X\">t</DIV>",
        "html
  head
  body
    div[class=X]
      \"t\"",
    ),
    (
        "<div
 a=\"1\"
 b=\"2\">t</div>",
        "html
  head
  body
    div[a=1,b=2]
      \"t\"",
    ),
    (
        "<div a=\"multi
line\">t</div>",
        "html
  head
  body
    div[a=multi
line]
      \"t\"",
    ),
    (
        "<p>a<!--c-->b</p>",
        "html
  head
  body
    p
      \"a\"
      <!--c-->
      \"b\"",
    ),
    (
        "<div>&#x;&#;</div>",
        "html
  head
  body
    div
      \"&#x;&#;\"",
    ),
    (
        "<div>&#xZZ;</div>",
        "html
  head
  body
    div
      \"&#xZZ;\"",
    ),
    (
        "<div title=\"a&#38;b&#38\">t</div>",
        "html
  head
  body
    div[title=a&b&]
      \"t\"",
    ),
    (
        "<div>&lt;div&gt;</div>",
        "html
  head
  body
    div
      \"<div>\"",
    ),
    (
        "<div>&Tab;&NewLine;x</div>",
        "html
  head
  body
    div
      \"x\"",
    ),
    (
        "<div>&#9;&#10;x</div>",
        "html
  head
  body
    div
      \"x\"",
    ),
    (
        "<ul><li>a<p>b</p><li>c</ul>",
        "html
  head
  body
    ul
      li
        \"a\"
        p
          \"b\"
      li
        \"c\"",
    ),
    (
        "<ol start=\"3\"><li>a</li></ol>",
        "html
  head
  body
    ol[start=3]
      li
        \"a\"",
    ),
    (
        "<table><tr><th>h</th><td>d</td></tr></table>",
        "html
  head
  body
    table
      tbody
        tr
          th
            \"h\"
          td
            \"d\"",
    ),
    (
        "<table><tfoot><tr><td>f</td></tr></tfoot><tbody><tr><td>b</td></tr></tbody></table>",
        "html
  head
  body
    table
      tfoot
        tr
          td
            \"f\"
      tbody
        tr
          td
            \"b\"",
    ),
    (
        "<div><span><span><span>deep</span></span></span></div>",
        "html
  head
  body
    div
      span
        span
          span
            \"deep\"",
    ),
    (
        "<div><em><strong>both</strong></em></div>",
        "html
  head
  body
    div
      em
        strong
          \"both\"",
    ),
    (
        "<a href=\"x\">a<div>d</div>b</a>",
        "html
  head
  body
    a[href=x]
      \"a\"
      div
        \"d\"
      \"b\"",
    ),
    (
        "<div><p>a<span>b</p>c</span></div>",
        "html
  head
  body
    div
      p
        \"a\"
        span
          \"b\"
      \"c\"",
    ),
    (
        "<button><span>x</span></button>",
        "html
  head
  body
    button
      span
        \"x\"",
    ),
    (
        "<label>a<input>b</label>",
        "html
  head
  body
    label
      \"a\"
      input
      \"b\"",
    ),
    (
        "<div><input type=\"radio\" name=\"r\" checked><input type=\"radio\" name=\"r\"></div>",
        "html
  head
  body
    div
      input[checked=,name=r,type=radio]
      input[name=r,type=radio]",
    ),
    (
        "<form action=\"/x\"><input name=\"a\"><button type=\"submit\">go</button></form>",
        "html
  head
  body
    form[action=/x]
      input[name=a]
      button[type=submit]
        \"go\"",
    ),
    (
        "<div><output for=\"a\">o</output></div>",
        "html
  head
  body
    div
      output[for=a]
        \"o\"",
    ),
    (
        "<div><fieldset disabled><legend>l</legend><input></fieldset></div>",
        "html
  head
  body
    div
      fieldset[disabled=]
        legend
          \"l\"
        input",
    ),
    (
        "<div><table><caption>c</caption><colgroup><col></colgroup><thead><tr><th>h</th></tr></thead><tbody><tr><td>d</td></tr></tbody><tfoot><tr><td>f</td></tr></tfoot></table></div>",
        "html
  head
  body
    div
      table
        caption
          \"c\"
        colgroup
          col
        thead
          tr
            th
              \"h\"
        tbody
          tr
            td
              \"d\"
        tfoot
          tr
            td
              \"f\"",
    ),
    (
        "<div><br><br></div>",
        "html
  head
  body
    div
      br
      br",
    ),
    (
        "<div><hr><hr></div>",
        "html
  head
  body
    div
      hr
      hr",
    ),
    (
        "<div>a<b>b</b><b>c</b>d</div>",
        "html
  head
  body
    div
      \"a\"
      b
        \"b\"
      b
        \"c\"
      \"d\"",
    ),
    (
        "<div><p></p><p></p></div>",
        "html
  head
  body
    div
      p
      p",
    ),
    (
        "<span>a<div>b</div>c</span>",
        "html
  head
  body
    span
      \"a\"
      div
        \"b\"
      \"c\"",
    ),
    (
        "<div><li>bare li</li></div>",
        "html
  head
  body
    div
      li
        \"bare li\"",
    ),
    (
        "<div><dd>bare dd</dd></div>",
        "html
  head
  body
    div
      dd
        \"bare dd\"",
    ),
    (
        "<div><option>bare option</option></div>",
        "html
  head
  body
    div
      option
        \"bare option\"",
    ),
    (
        "<div><caption>bare caption</caption></div>",
        "html
  head
  body
    div
      \"bare caption\"",
    ),
    (
        "<div><summary>bare summary</summary></div>",
        "html
  head
  body
    div
      summary
        \"bare summary\"",
    ),
];

/// Cases a browser and webcore still disagree on, with the browser's answer and
/// the reason. These are NOT excused: the test below asserts each one still
/// differs, so fixing a gap turns this suite red until the case is promoted to
/// `CASES`. A conformance list that quietly absorbs fixes stops measuring.
const KNOWN_GAPS: &[(&str, &str, &str)] = &[
    (
        "<table><table><tr><td>inner</td></tr></table></table>",
        "html
  head
  body
    table
    table
      tbody
        tr
          td
            \"inner\"",
        "a nested `<table>` start tag closes the open table (`in table` pops to it and REPROCESSES the token). We close it only when the open table is not the element the current parse call was started for; the mid-stack handback needs a token re-dispatch this parser does not model",
    ),
    (
        "<div><p>a<table><tr><td>b</td></tr></table></div>",
        "html
  head
  body
    div
      p
        \"a\"
        table
          tbody
            tr
              td
                \"b\"",
        "no quirks mode: with no DOCTYPE the document is in QUIRKS mode, where a `<table>` start tag does NOT close an open `<p>`. We always close it. Needs DOCTYPE-driven quirks tracking (which `document.compatMode` also reports)",
    ),
];

#[test]
fn tree_construction_matches_a_browser() {
    let mut failed = Vec::new();
    for (input, expected) in CASES {
        let got = canon(input);
        if got.trim_end() != expected.trim_end() {
            failed.push(format!(
                "\n--- input ---\n{}\n--- expected ---\n{}\n--- got ---\n{}",
                input,
                expected,
                got.trim_end()
            ));
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {} tree-construction cases differ from the browser:{}",
        failed.len(),
        CASES.len(),
        failed.join("\n")
    );
}

#[test]
fn handled_noscript_keeps_the_scripting_enabled_raw_text_tree() {
    let doc = parse_html_with_scripts(
        "<div><noscript><p>fallback</p></noscript></div>",
        "",
        |_, _| {},
        |tag, _, _| tag == "noscript",
    );
    let mut got = String::new();
    canon_into(&doc, &doc.root, 0, &mut got);
    assert_eq!(
        got.trim_end(),
        "html\n  head\n  body\n    div\n      noscript\n        \"<p>fallback</p>\""
    );
}

#[test]
fn known_tree_construction_gaps_still_differ() {
    let mut fixed = Vec::new();
    for (input, expected, why) in KNOWN_GAPS {
        if canon(input).trim_end() == expected.trim_end() {
            fixed.push(format!("\n  {:?}\n    was: {}", input, why));
        }
    }
    assert!(
        fixed.is_empty(),
        "{} known gap(s) now MATCH the browser — move them from KNOWN_GAPS to \
CASES so they stay covered:{}",
        fixed.len(),
        fixed.join("")
    );
}
