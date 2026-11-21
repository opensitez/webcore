#[cfg(test)]
mod tests {
    use super::super::*;

    const TESTDRIVER: &str = "<script src='/resources/testdriver.js'></script>\
        <script src='/resources/testdriver-actions.js'></script><script src='/resources/testdriver-vendor.js'></script>";

    fn page(html: &str) -> (Renderer, Document) {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let doc = renderer.load_html_vp(html, 200.0, 150.0);
        (renderer, doc)
    }

    fn run(html: &str, script: &str) -> Document {
        let (mut renderer, mut doc) = page(html);
        replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
        doc
    }

    fn text(doc: &Document, id: &str) -> String {
        doc.text_content(doc.get_element_by_id(id).unwrap())
    }

    fn frame_doc(iframe: u32, html: &str) -> FrameDoc {
        let mut renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let doc = renderer.load_html_vp(html, 100.0, 50.0);
        FrameDoc { iframe, source: String::new(), doc, renderer }
    }

    /// `test_driver.send_keys` focuses the element, puts the caret at the
    /// end and types through the engine's key path: keydown listeners see
    /// each key, a shifted character holds Shift, "\n" is Enter and the
    /// characters land in the input (WebDriver §12.5.3).
    #[test]
    fn replay_input_send_keys_focuses_and_types() {
        let html = format!("{TESTDRIVER}<input id=i value=ab><p id=out></p>");
        let doc = run(&html, r##"
            i.addEventListener("focus", () => { out.textContent += "focus;"; });
            i.addEventListener("keydown", (e) => { out.textContent += e.key + (e.shiftKey ? "+s" : "") + ";"; });
            test_driver.send_keys(i, "cD").then(() => { out.textContent += "done:" + document.activeElement.id; });
        "##);
        assert_eq!(text(&doc, "out"), "focus;c;Shift+s;D+s;done:i");
        let i = doc.get_element_by_id("i").unwrap();
        assert_eq!(doc.value(i), "abcD");
    }

    /// A literal "\t" key is Tab (as chromedriver types it): sequential
    /// focus moves (css-grid `grid-layout-stale-001`).
    #[test]
    fn replay_input_tab_character_moves_focus() {
        let html = format!("{TESTDRIVER}<input id=a><input id=b><p id=out></p>");
        let doc = run(&html, r##"
            a.focus();
            new test_driver.Actions().keyDown("\t").keyUp("\t").send()
                .then(() => { out.textContent = document.activeElement.id; });
        "##);
        assert_eq!(text(&doc, "out"), "b");
    }

    /// `test_driver.action_sequence` takes WebDriver's raw sources: a
    /// pointer source's move, press and release click the element, and a
    /// key source types into the focused input in the same ticks.
    #[test]
    fn replay_input_action_sequence_dispatches_sources_by_tick() {
        let html = format!("{TESTDRIVER}<style>body{{margin:0}} #t{{width:50px;height:40px}}</style><div id=t></div><p id=out></p>");
        let doc = run(&html, r##"
            t.addEventListener("click", (e) => { out.textContent += "click@" + e.clientX + "," + e.clientY + ";"; });
            test_driver.action_sequence([
                {type: "pointer", id: "m", parameters: {pointerType: "mouse"}, actions: [
                    {type: "pointerMove", x: 10, y: 12}, {type: "pointerDown", button: 0}, {type: "pointerUp", button: 0}]},
                {type: "none", actions: [{type: "pause", duration: 0}]},
            ]).then(() => { out.textContent += "sent"; });
        "##);
        assert_eq!(text(&doc, "out"), "click@10,12;sent");
        let (mut renderer, mut doc) = page(&html);
        let bad = "test_driver.action_sequence([{type: 'pointer', parameters: {pointerType: 'touch'}, actions: []}]);";
        assert!(replay_scripts(&mut doc, &mut renderer, &[bad.to_string()], true).is_err());
    }

    /// Input event handler content attributes run in the engine's
    /// dispatch of driver actions, with the element as `this` (svg
    /// `use-event-handler-no-loss-of-events`); one that cancels bails.
    #[test]
    fn replay_input_handler_attributes_run_for_driver_actions() {
        let html = format!("{TESTDRIVER}<style>body{{margin:0}}</style>\
            <div id=t style='width:50px;height:40px' onmouseover='out.textContent += \"over;\"' \
            onclick='out.textContent += \"click:\" + this.id + \":\" + event.type + \";\"'></div><p id=out></p>");
        let doc = run(&html, "new test_driver.Actions().pointerMove(5, 5).pointerDown().pointerUp().send()\
            .then(() => { out.textContent += 'sent;'; t.click(); });");
        assert_eq!(text(&doc, "out"), "over;click:t:click;sent;click:t:click;",
            "the handlers leave the engine after the actions, so click() runs onclick once");
        let (mut renderer, mut doc) = page(&format!("{TESTDRIVER}<div id=t style='width:50px;height:40px' onclick='return false'></div>"));
        let script = "new test_driver.Actions().pointerMove(5, 5).pointerDown().pointerUp().send();";
        assert!(replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).is_err());
    }

    /// `ui-helper.js` is native: its helpers drive the same input path,
    /// and a helper it does not define bails.
    #[test]
    fn replay_input_ui_helper_activates_and_waits_frames() {
        let html = "<script src='../../resources/ui-helper.js'></script><style>body{margin:0}</style>\
            <button id=b style='width:60px;height:30px'>b</button><p id=out></p>";
        let doc = run(html, r##"
            b.addEventListener("click", () => { out.textContent += "click;"; });
            UIHelper.activateAt(10, 10)
                .then(() => UIHelper.renderingUpdate())
                .then(() => UIHelper.keyDown("\t"))
                .then(() => { out.textContent += UIHelper.isIOSFamily() + ";" + document.activeElement.tagName; });
        "##);
        assert!(text(&doc, "out").starts_with("click;false;"), "{}", text(&doc, "out"));
        let (mut renderer, mut doc) = page(html);
        assert!(replay_scripts(&mut doc, &mut renderer, &["UIHelper.tapAt(1, 1);".to_string()], true).is_err());
        let sources = page_scripts(html, Path::new("/tmp"), Path::new("/tmp")).unwrap();
        assert!(sources.iter().all(|s| !s.contains("UIHelper")), "ui-helper.js is not read from disk");
    }

    /// A window `scroll` listener runs after a root scroll at the next
    /// rendering opportunity, even with no animation frame queued
    /// (css-view-transitions `new-content-root-scrollbar-with-fixed-background`);
    /// `once` listeners run once, document listeners before the window's
    /// bubble listeners.
    #[test]
    fn replay_input_window_scroll_listeners_see_viewport_scrolls() {
        let html = "<html class=reftest-wait><body style='margin:0'><div style='height:1000px'></div><p id=out></p></body></html>";
        let doc = run(html, r##"
            addEventListener("scroll", () => { out.textContent += "win-capture;"; }, { once: true, capture: true });
            document.addEventListener("scroll", (e) => { out.textContent += "doc:" + (e.target === document) + ";"; });
            window.addEventListener("scroll", () => { out.textContent += "win;"; });
            (async () => {
                await new Promise((resolve) => {
                    addEventListener("scrollend", () => resolve(), { once: true });
                    document.documentElement.scrollTop = 100;
                });
                out.textContent += "ended;";
                document.documentElement.scrollTop = 200;
                await new Promise((resolve) => requestAnimationFrame(resolve));
                await new Promise((resolve) => requestAnimationFrame(resolve));
                document.documentElement.classList.remove("reftest-wait");
            })();
        "##);
        assert_eq!(text(&doc, "out"), "win-capture;doc:true;win;ended;doc:true;win;");
    }

    /// `removeEventListener` stops an element's scroll listener
    /// (`scroll_support.js` cleans up this way; css-overflow
    /// `scroll-marker-group-keeps-active-in-view`).
    #[test]
    fn replay_input_element_scroll_listener_removal() {
        let doc = run("<div id=s style='height:50px;overflow:scroll'><div style='height:500px'></div></div><p id=out></p>", r##"
            const kept = () => { out.textContent += "kept;"; };
            const gone = () => { out.textContent += "gone;"; };
            s.addEventListener("scroll", kept);
            s.addEventListener("scroll", gone);
            s.removeEventListener("scroll", gone);
            s.scrollTop = 30;
            requestAnimationFrame(() => { out.textContent += "raf"; });
        "##);
        assert_eq!(text(&doc, "out"), "kept;raf");
    }

    /// Input handlers on an element a `<use>` instantiates would run on
    /// its instances (SVG 2 §5.6.6), which the engine's hit testing never
    /// targets: driver actions bail rather than skip them.
    #[test]
    fn replay_input_use_instance_handlers_bail() {
        let html = format!("{TESTDRIVER}<svg><defs><rect id=r width=50 height=50 onclick='x()'/></defs><use href='#r'/></svg>");
        let (mut renderer, mut doc) = page(&html);
        let script = "new test_driver.Actions().pointerMove(10, 10).pointerDown().pointerUp().send();";
        let err = replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap_err();
        assert!(err.contains("<use>"), "{err}");
    }

    /// An input listener added to a frame's document runs, with the
    /// frame's nodes as the page sees them (css-position
    /// `position-sticky-fixed-ancestor-iframe` registers one).
    #[test]
    fn replay_input_listener_in_a_frame_document() {
        let (mut renderer, mut doc) = page("<iframe id=f></iframe><p id=out></p>");
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![frame_doc(iframe, "<button id=b>x</button>")];
        let src = r##"
            const b = f.contentDocument.getElementById("b");
            b.addEventListener("click", function (e) {
                out.textContent += (this === b) + ":" + (e.target === b) + ":" + (e.currentTarget === b) + ";";
            });
            b.click();
            out.textContent += "after";
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames).unwrap();
        assert_eq!(text(&doc, "out"), "true:true:true;after");
    }

    /// Driver input over a frame goes to the frame's document, as the
    /// browser routes it to an embedded view: the press and release click
    /// the frame's element at frame coordinates, the keys then go to the
    /// frame's focused input, and moving out makes the frame's element
    /// leave.
    #[test]
    fn replay_input_routes_pointer_and_keys_into_a_frame() {
        let html = format!("{TESTDRIVER}<style>body{{margin:0}} iframe{{border:0;width:100px;height:50px;display:block}}</style>\
            <iframe id=f></iframe><p id=out></p>");
        let (mut renderer, mut doc) = page(&html);
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![frame_doc(iframe, "<style>body{margin:0}</style><input id=i style='display:block;width:90px;height:40px;border:0;padding:0'>")];
        let src = r##"
            const i = f.contentDocument.getElementById("i");
            i.addEventListener("click", (e) => { out.textContent += "click@" + e.clientX + "," + e.clientY + ";"; });
            i.addEventListener("mouseleave", () => { out.textContent += "leave;"; });
            new test_driver.Actions().pointerMove(10, 20).pointerDown().pointerUp().keyDown("q").keyUp("q")
                .pointerMove(10, 120).send()
                .then(() => { out.textContent += "value:" + i.value; });
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames).unwrap();
        assert_eq!(text(&doc, "out"), "click@10,20;leave;value:q");
    }

    /// A frame's node appended into the page (and a page node into the
    /// frame) is adopted: it leaves the old document, the copy keeps its
    /// text and attributes, and the script's handle follows it
    /// (css-writing-modes `bidi-dynamic-iframe-001`, filter-effects
    /// `svg-relative-urls-001`).
    #[test]
    fn replay_input_adopts_nodes_across_documents() {
        let (mut renderer, mut doc) = page("<iframe id=f></iframe><div id=o></div><span id=p>page</span>");
        let iframe = doc.get_element_by_id("f").unwrap();
        let mut frames = vec![frame_doc(iframe, "<div id=d class=c><b>abc</b></div>")];
        let src = r##"
            const fd = f.contentDocument;
            const n = fd.createTextNode("");
            fd.body.appendChild(n);
            n.appendData("xyz");
            o.appendChild(n);
            const d = fd.querySelector("#d");
            o.append(d);
            d.setAttribute("title", "moved");
            fd.body.appendChild(p);
            o.setAttribute("data-log", fd.body.childNodes.length + ":" + o.textContent + ":" + fd.querySelector("#p").textContent);
            f.remove();
        "##;
        replay_scripts_indexed(&mut doc, &mut renderer, &[PageScript::classic(0, src)], true, &mut frames).unwrap();
        let o = doc.get_element_by_id("o").unwrap();
        assert_eq!(doc.get_attribute(o, "data-log").as_deref(), Some("1:xyzabc:page"));
        let d = doc.get_element_by_id("d").unwrap();
        assert_eq!(doc.get_attribute(d, "title").as_deref(), Some("moved"), "the handle follows the copy");
        assert!(doc.get_element_by_id("p").is_none(), "the page's span moved into the frame");
        assert!(frames[0].doc.get_element_by_id("d").is_none());
    }
}
