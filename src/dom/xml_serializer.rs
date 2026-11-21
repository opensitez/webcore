//! `XMLSerializer.serializeToString(node)` — DOM Parsing §3.2, the XML
//! serialization algorithm with "require well-formed" off.

use crate::dom::arena::NodeId;
use crate::types::Document;

const HTML_NS: &str = "http://www.w3.org/1999/xhtml";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// HTML §13.1.2 void elements: serialized as `<x />` in the HTML namespace.
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input", "keygen", "link",
    "meta", "param", "source", "track", "wbr",
];

/// The in-scope namespace prefix map (DOM Parsing §3.2.1.1): prefix →
/// namespace, innermost last.
type PrefixMap = Vec<(String, Option<String>)>;

fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// §3.2.1.1.1 "serializing an attribute value".
fn escape_attr(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn lookup(map: &PrefixMap, prefix: &str) -> Option<Option<String>> {
    map.iter().rev().find(|(p, _)| p == prefix).map(|(_, ns)| ns.clone())
}

impl Document {
    /// The XML serialization of `id` and its subtree (DOM Parsing §3.2 with
    /// a null context namespace and the `xml` prefix in scope). `Err` names
    /// a node this serializer does not model (a document, a doctype, or a
    /// node outside the arena such as a shadow tree's).
    pub fn xml_serialize(&self, id: u32) -> Result<String, &'static str> {
        let mut out = String::new();
        let mut map: PrefixMap = vec![("xml".into(), Some(XML_NS.into()))];
        self.xml_node(id, None, &mut map, &mut out)?;
        Ok(out)
    }

    fn xml_node(&self, id: u32, context_ns: Option<&str>, map: &mut PrefixMap, out: &mut String)
        -> Result<(), &'static str> {
        if !self.arena.is_alive(NodeId(id)) { return Err("a node outside the document arena"); }
        match self.node_type(id) {
            1 => self.xml_element(id, context_ns, map, out),
            3 => { escape_text(&self.text_data(id), out); Ok(()) }
            4 => { out.push_str("<![CDATA["); out.push_str(&self.text_data(id)); out.push_str("]]>"); Ok(()) }
            7 => {
                out.push_str("<?");
                out.push_str(&self.node_name(id));
                out.push(' ');
                out.push_str(&self.text_data(id));
                out.push_str("?>");
                Ok(())
            }
            8 => { out.push_str("<!--"); out.push_str(&self.text_data(id)); out.push_str("-->"); Ok(()) }
            11 => {
                for child in self.child_nodes(id) { self.xml_node(child, context_ns, map, out)?; }
                Ok(())
            }
            _ => Err("a document or doctype node"),
        }
    }

    /// §3.2.1.1 "XML serialization of an Element node".
    fn xml_element(&self, id: u32, context_ns: Option<&str>, map: &mut PrefixMap, out: &mut String)
        -> Result<(), &'static str> {
        let ns = self.namespace_uri(id);
        let local = self.local_name(id);
        let prefix = self.prefix(id);
        let attrs = self.attributes(id);
        let depth = map.len();
        let mut declarations = String::new();
        // Namespace declarations written as attributes stay as they are;
        // the element's own declaration is added only when one is missing.
        let declared_default = attrs.iter().find(|a| a.namespace.as_deref() == Some(XMLNS_NS) && a.name == "xmlns")
            .map(|a| a.value.clone());
        for a in &attrs {
            if a.namespace.as_deref() == Some(XMLNS_NS) && let Some(p) = a.name.strip_prefix("xmlns:") {
                map.push((p.to_string(), Some(a.value.clone()).filter(|v| !v.is_empty())));
            }
        }
        let qualified = match (&prefix, &ns) {
            (Some(p), Some(n)) => {
                if lookup(map, p).flatten().as_deref() != Some(n.as_str()) {
                    declarations.push_str(&format!(" xmlns:{p}=\""));
                    escape_attr(n, &mut declarations);
                    declarations.push('"');
                    map.push((p.clone(), Some(n.clone())));
                }
                format!("{p}:{local}")
            }
            _ => {
                if ns.as_deref() != context_ns && declared_default.as_deref() != Some(ns.as_deref().unwrap_or("")) {
                    declarations.push_str(" xmlns=\"");
                    escape_attr(ns.as_deref().unwrap_or(""), &mut declarations);
                    declarations.push('"');
                }
                local.clone()
            }
        };
        let inherited_ns = if prefix.is_some() { context_ns.map(str::to_owned) } else { ns.clone() };
        out.push('<');
        out.push_str(&qualified);
        out.push_str(&declarations);
        for a in &attrs {
            let name = match a.namespace.as_deref() {
                None => a.local_name().to_string(),
                Some(XMLNS_NS) => a.name.clone(),
                Some(XML_NS) => format!("xml:{}", a.local_name()),
                Some(attr_ns) => {
                    let p = a.prefix().unwrap_or("ns1").to_string();
                    if lookup(map, &p).flatten().as_deref() != Some(attr_ns) {
                        out.push_str(&format!(" xmlns:{p}=\""));
                        escape_attr(attr_ns, out);
                        out.push('"');
                        map.push((p.clone(), Some(attr_ns.to_string())));
                    }
                    format!("{p}:{}", a.local_name())
                }
            };
            out.push(' ');
            out.push_str(&name);
            out.push_str("=\"");
            escape_attr(&a.value, out);
            out.push('"');
        }
        let html = ns.as_deref() == Some(HTML_NS);
        let children = match self.arena.template_content_of(NodeId(id)) {
            Some(content) if html && local == "template" => self.child_nodes(content.0),
            _ => self.child_nodes(id),
        };
        if html && VOID.contains(&local.as_str()) {
            out.push_str(" />");
        } else if children.is_empty() && !html {
            out.push_str("/>");
        } else {
            out.push('>');
            for child in children {
                self.xml_node(child, inherited_ns.as_deref(), map, out)?;
            }
            out.push_str("</");
            out.push_str(&qualified);
            out.push('>');
        }
        map.truncate(depth);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn serializes_inline_svg_as_xml() {
        let doc = crate::parse_html("<svg id=s viewBox='0 0 10 10'><rect width=10 height=10 fill='a&quot;b'/>\
            <text>1 &lt; 2</text><a xlink:href='#x'></a></svg><p id=p>a<br>b</p>");
        let svg = doc.get_element_by_id("s").unwrap();
        assert_eq!(doc.xml_serialize(svg).unwrap(),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" id=\"s\" viewBox=\"0 0 10 10\">\
            <rect width=\"10\" height=\"10\" fill=\"a&quot;b\"/><text>1 &lt; 2</text>\
            <a xmlns:xlink=\"http://www.w3.org/1999/xlink\" xlink:href=\"#x\"/></svg>");
        let p = doc.get_element_by_id("p").unwrap();
        assert_eq!(doc.xml_serialize(p).unwrap(), "<p xmlns=\"http://www.w3.org/1999/xhtml\" id=\"p\">a<br />b</p>");
    }
}
