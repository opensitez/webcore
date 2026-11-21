#[cfg(test)]
mod tests {
    use super::super::*;

    fn run(html: &str, script: &str) -> (Renderer, Document, ReplayInfo) {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(html, 200.0, 150.0);
        let info = replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
        (renderer, doc, info)
    }

    fn text(doc: &Document, id: &str) -> String {
        doc.text_content(doc.get_element_by_id(id).unwrap())
    }

    fn bails(html: &str, script: &str) -> String {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(html, 200.0, 150.0);
        replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap_err()
    }

    #[test]
    fn script_replay_tree_walker_uses_native_traversal() {
        let (_, doc, info) = run("<section id=tree><span id=first>alpha<!--metadata--></span>\
            <b id=last>beta</b></section><p id=o></p>", r#"
            const walker = document.createTreeWalker(tree, window.NodeFilter.SHOW_TEXT, null);
            const startsAtRoot = walker.currentNode === tree && walker.root === tree;
            const alpha = walker.nextNode();
            const beta = walker.nextNode();
            const end = walker.nextNode() === null && walker.currentNode === beta;
            const back = walker.previousNode() === alpha;
            walker.currentNode = beta;
            const elements = document.createTreeWalker(tree, NodeFilter.SHOW_ELEMENT);
            const directions = [elements.firstChild() === first, elements.nextSibling() === last,
                elements.previousSibling() === first, elements.parentNode() === tree,
                elements.lastChild() === last].join(',');
            const all = document.createTreeWalker(document);
            o.textContent = [startsAtRoot, alpha.nodeValue, beta.nodeValue, end, back,
                walker.currentNode === beta, walker.filter === null, walker.whatToShow,
                all.root === document, all.whatToShow === NodeFilter.SHOW_ALL, directions].join('|');
        "#);
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "o"), "true|alpha|beta|true|true|true|true|4|true|true|true,true,true,true,true");
    }

    #[test]
    fn script_replay_tree_walker_keeps_its_frame_document() {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp("<iframe id=f></iframe><p id=o>page</p>", 200.0, 150.0);
        let mut frame_renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let frame_doc = frame_renderer.load_html_vp("<span id=s>frame</span>", 200.0, 150.0);
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![FrameDoc { iframe, source: String::new(), doc: frame_doc, renderer: frame_renderer }];
        let script = r#"
            const fd = f.contentDocument;
            const body = fd.body;
            const walker = fd.createTreeWalker(body, NodeFilter.SHOW_TEXT);
            const pageWalker = document.createTreeWalker(o, NodeFilter.SHOW_TEXT);
            const node = walker.nextNode();
            walker.currentNode = fd.getElementById('s').firstChild;
            o.textContent = [walker !== pageWalker, walker.root === body,
                walker.currentNode === node, node.ownerDocument === fd, node.nodeValue,
                pageWalker.nextNode().nodeValue].join('|');
        "#;
        let info = replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, script)], true, &mut frames).unwrap();
        assert_eq!(info.uncaught, 0);
        assert_eq!(text(&doc, "o"), "true|true|true|true|frame|page");

        let cross_document = r#"
            const fd = f.contentDocument;
            const walker = fd.createTreeWalker(fd.body);
            walker.currentNode = o;
        "#;
        let why = replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, cross_document)], true, &mut frames).unwrap_err();
        assert!(why.contains("TreeWalker.currentNode with a node of another document"), "{why}");
    }

    #[test]
    fn script_replay_tree_walker_rejects_script_filters_explicitly() {
        let why = bails("<p></p>", "document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, () => NodeFilter.FILTER_ACCEPT);");
        assert!(why.contains("JavaScript NodeFilter callback"), "{why}");
    }

    /// Replay r11: `ctx.filter = new CanvasFilter(list)` draws as the CSS
    /// filter list the engine translates it to; a primitive it cannot
    /// express bails.
    #[test]
    fn script_replay_canvas_filter_object_sets_the_context_filter() {
        let (_, doc, _) = run("<canvas id=a width=40 height=40></canvas><canvas id=b width=40 height=40></canvas>\
            <canvas id=c width=40 height=40></canvas><p id=o></p>", r##"
            function paint(id, filter) {
                const ctx = document.getElementById(id).getContext('2d');
                if (filter !== undefined) ctx.filter = filter;
                ctx.fillStyle = 'red';
                ctx.fillRect(10, 10, 20, 20);
                return document.getElementById(id).toDataURL();
            }
            const viaObject = paint('a', new CanvasFilter([{filter: 'gaussianBlur', stdDeviation: 3},
                {filter: 'colorMatrix', type: 'hueRotate', values: 90}]));
            const viaString = paint('b', 'blur(3px) hue-rotate(90deg)');
            const plain = paint('c');
            o.textContent = [viaObject === viaString, viaObject !== plain].join();
        "##);
        assert_eq!(text(&doc, "o"), "true,true");
        let why = bails("<p></p>", "new CanvasFilter([{filter: 'turbulence', baseFrequency: 1}]);");
        assert!(why.contains("CanvasFilter"), "{why}");
    }

    /// Replay r11: `CSSContainerRule` members on a document sheet's rule and
    /// on a constructed sheet's (css-conditional-5 §6.1).
    #[test]
    fn script_replay_container_rule_members() {
        let (_, doc, _) = run("<style>@container Name (width > 300px) { div { color: red } }\
            @container (width > 1px), Other (width < 9px) { div { color: blue } }@media print { div { color: red } }</style><p id=o></p>", r##"
            const rules = document.styleSheets[0].cssRules;
            const one = rules[0], two = rules[1];
            const sheet = new CSSStyleSheet();
            sheet.replaceSync('@container STYLE(--foo: bar) { div { color: red } } @media print { div { color: red } }');
            o.textContent = [one.containerName, one.containerQuery, one.conditions.length, one.conditions[0].name,
                one.conditions[0].query, two.containerName === '', two.containerQuery === '', two.conditions.length,
                two.conditions[1].name, two.conditions[1].query, rules[2].containerName,
                sheet.cssRules[0].containerQuery, sheet.cssRules[0].conditions[0].query, sheet.cssRules[1].containerQuery].join('|');
        "##);
        assert_eq!(text(&doc, "o"),
            "Name|(width > 300px)|1|Name|(width > 300px)|true|true|2|Other|(width < 9px)||style(--foo: bar)|style(--foo: bar)|");
    }

    /// Replay r11: an `onload` content attribute on an SVG element runs at
    /// load with the element as `this` (an HTML `<img onload>` is not run).
    #[test]
    fn script_replay_svg_onload_content_attribute() {
        let (_, doc, _) = run("<svg width=10 height=10 onload=\"o.textContent += 'svg:' + event.type + ':' + this.tagName.toLowerCase() + ';'\">\
            <image id=i width=5 height=5 onload=\"o.textContent += 'image;'\"/></svg><p id=o></p>", "");
        assert_eq!(text(&doc, "o"), "image;svg:load:svg;");
    }

    /// Replay r11: `removeAttributeNS(ns, local)` removes only the attribute
    /// of that namespace (DOM §4.9.2); a null namespace removes `href`.
    #[test]
    fn script_replay_remove_attribute_ns_keeps_other_namespaces() {
        let (_, doc, _) = run("<svg><image id=i href=a xlink:href=b /></svg><p id=o></p>", r##"
            const XLINK = 'http://www.w3.org/1999/xlink';
            i.removeAttributeNS(XLINK, 'href');
            const first = [i.getAttribute('href'), i.hasAttribute('xlink:href')].join();
            i.setAttributeNS(XLINK, 'xlink:href', 'c');
            i.removeAttributeNS(null, 'href');
            o.textContent = first + ';' + [i.hasAttribute('href'), i.getAttribute('xlink:href')].join();
        "##);
        assert_eq!(text(&doc, "o"), "a,false;false,c");
    }

    /// Replay r11: `createDocument(ns, name)` gives a root, `adoptNode`
    /// moves a node into the page, and `DOMParser` parses an SVG string.
    #[test]
    fn script_replay_create_document_adopt_node_and_dom_parser() {
        let (_, doc, _) = run("<svg id=s xmlns='http://www.w3.org/2000/svg'></svg><p id=o></p>", r##"
            const NS = 'http://www.w3.org/2000/svg';
            const other = document.implementation.createDocument(NS, 'svg');
            const image = other.createElementNS(NS, 'image');
            other.documentElement.appendChild(image);
            const inside = other.documentElement.childNodes.length;
            document.documentElement.appendChild(document.adoptNode(image));
            const parsed = new DOMParser().parseFromString('<svg xmlns="http://www.w3.org/2000/svg"><rect id="r"/></svg>', 'image/svg+xml');
            document.getElementById('s').appendChild(parsed.documentElement);
            o.textContent = [inside, other.documentElement.childNodes.length, image.parentNode === document.documentElement,
                parsed.documentElement.tagName.toLowerCase(), document.getElementById('r') !== null].join();
        "##);
        assert_eq!(text(&doc, "o"), "1,0,true,svg,true");
        let why = bails("<p></p>", "new DOMParser().parseFromString('<a/>', 'text/html');");
        assert!(why.contains("DOMParser"), "{why}");
    }

    #[test]
    fn script_replay_wraps_native_view_transition_rules() {
        let (_, doc, _) = run("<style>p { color: red }</style><p id=o></p>", r##"
            const attached = document.styleSheets[0];
            attached.insertRule('@view-transition { navigation: auto; }', 1);
            const sheet = new CSSStyleSheet();
            sheet.replaceSync('@view-transition { types: forward; }');
            const invalid = new CSSStyleSheet();
            invalid.replaceSync('@view-transition foo {}');
            const direct = attached.cssRules[1];
            const constructed = sheet.rules[0];
            const author = { cssText: direct.cssText, navigation: 'auto', types: [] };
            o.textContent = [direct instanceof CSSViewTransitionRule, direct.type, direct.navigation,
                attached.cssRules[0] instanceof CSSViewTransitionRule, constructed instanceof CSSViewTransitionRule,
                constructed.type, constructed.types[0], constructed.parentStyleSheet === sheet,
                author instanceof CSSViewTransitionRule, invalid.cssRules.length].join();
        "##);
        assert_eq!(text(&doc, "o"), "true,0,auto,false,true,0,forward,true,false,0");
    }

    /// Replay r11: `property in declaration` for computed, inline and rule
    /// styles, and `instanceof ViewTransitionTypeSet`.
    #[test]
    fn script_replay_in_on_style_declarations_and_the_types_interface() {
        let (_, doc, _) = run("<style>#t { color: red }</style><div id=t></div><p id=o></p>", r##"
            const computed = getComputedStyle(t);
            const rule = document.styleSheets[0].cssRules[0].style;
            const transition = document.startViewTransition();
            o.textContent = ['font' in computed, 'font-family' in computed, 'fontFamily' in computed, 'nonsense' in computed,
                'color' in t.style, 'getPropertyValue' in rule, '--x' in computed, 'cssText' in computed,
                transition.types instanceof ViewTransitionTypeSet].join();
        "##);
        assert_eq!(text(&doc, "o"), "true,true,true,false,true,true,false,true,true");
    }
}
