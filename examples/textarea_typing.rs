//! Typing cost in a large textarea (text r11): 200 single-character inserts
//! into a 100 KB / 2,000-line textarea, each followed by a 1280x900 frame,
//! the same scenario as `tests::test_text_r11::textarea_typing_timing_100kb`.
//! Run: `cargo run --release --example textarea_typing` (at low load).

use webcore::dom::HtmlEventType;

fn main() {
    let line = "The quick brown fox jumps over the lazy dog again";
    let value: String = (0..2000).map(|_| format!("{line}\n")).collect();
    let doc = webcore::parse_html(&format!(
        "<body style='margin:0'><textarea id=t style='width:400px;height:300px;font:16px/20px sans-serif'>{value}</textarea></body>"));
    let mut view = webcore::browser_view::BrowserView::new(1280.0, 900.0, webcore::loading::PageLoadOptions::default());
    view.attach_document(webcore::browser::BrowserDocument::new(doc));
    let mut target = tiny_skia::Pixmap::new(1280, 900).unwrap();
    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
        view.handle_mouse_button(kind, 30.0, 8.0, 0);
    }
    let first = std::time::Instant::now();
    view.paint_into(&mut target, 0, 0, 1.0);
    let first = first.elapsed();
    let mut worst = std::time::Duration::ZERO;
    let start = std::time::Instant::now();
    for index in 0..200u32 {
        let ch = (b'a' + (index % 26) as u8) as char;
        let key = std::time::Instant::now();
        view.handle_key(HtmlEventType::KeyDown, ch.to_ascii_uppercase() as u32, Some(ch), false, false, false, false);
        view.paint_into(&mut target, 0, 0, 1.0);
        worst = worst.max(key.elapsed());
    }
    let total = start.elapsed().as_secs_f64() * 1000.0;
    println!("textarea_typing: first frame {:.1} ms; 200 inserts {:.1} ms, {:.2} ms/keystroke, worst {:.2} ms",
        first.as_secs_f64() * 1000.0, total, total / 200.0, worst.as_secs_f64() * 1000.0);
}
