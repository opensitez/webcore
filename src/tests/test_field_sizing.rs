//! css-ui-4 §field-sizing. Expectations are Chrome 155's on macOS for the
//! same page (`scratchpad/mt/fs.html`).

const PAGE: &str = r#"<!doctype html><style>body{margin:0;font:16px Arial}*{field-sizing:content}
input,select,textarea{font:16px Arial}</style>
<input id=a><input id=b value="hello"><input id=c placeholder="placeholder here"><input id=d size=5 value=x>
<input id=n type=number value=12345><input id=e type=email value="a@b.c">
<textarea id=t></textarea><textarea id=t2 rows=5 cols=40>ab
cdef</textarea>
<select id=s><option>short</option><option selected>a much longer label</option></select>
<select id=s2><option>a much longer label</option><option selected>x</option></select>
<select id=s3 size=4><option>one</option><option>two</option><option>three three three</option></select>
<input id=m style="min-width:100px"><input id=mx style="max-width:20px" value="long long value">"#;

#[test]
fn content_sized_controls_fit_their_values_like_chrome() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 1280.0);
    let size = |id: &str| {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (rect.w, rect.h)
    };
    for (id, width, height) in [
        ("a", 9.0, None), ("b", 41.81, None), ("c", 127.20, None), ("d", 16.0, None),
        ("n", 63.5, None), ("e", 54.48, None), ("t", 7.0, Some(24.0)), ("t2", 36.25, Some(42.0)),
        ("s", 157.64, None), ("s2", 26.0, None), ("m", 108.0, None), ("mx", 28.0, None),
    ] {
        let (w, h) = size(id);
        assert!((w - width).abs() < 1.0, "#{id} width {w} != {width}");
        if let Some(height) = height {
            assert!((h - height).abs() < 1.5, "#{id} height {h} != {height}");
        }
    }
    // A content-sized list box shows every option, whatever `size` says.
    let (_, listbox) = size("s3");
    assert!((listbox - 62.56).abs() < 2.0, "list box height {listbox}");
}

#[test]
fn content_sized_password_fields_measure_their_mask() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>input{font:16px Arial;field-sizing:content;padding:0;border:0}</style>\
        <input id=p type=password value=WWWW><input id=q type=password value=iiii>", 800.0);
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    assert!((width("p") - width("q")).abs() < 0.01, "masked widths differ: {} {}", width("p"), width("q"));
}
