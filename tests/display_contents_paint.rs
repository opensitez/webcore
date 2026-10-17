use webcore::Renderer;

#[test]
fn boxless_opacity_preserves_flattened_and_absolute_descendants() {
    for scale in [1.0, 2.0] {
        let mut reference: Option<Vec<u8>> = None;
        for opacity in ["1", "0.5", "0"] {
            let html = format!(
                "<style>body{{margin:0;background:white}}\
                 #row{{display:flex;gap:8px}}\
                 #contents{{display:contents;opacity:{opacity};position:relative;z-index:40;color:#207040}}\
                 #contents::before{{content:'';display:block;width:12px;height:24px;background:yellow}}\
                 #nested{{display:contents;opacity:0}}\
                 #label{{width:70px;height:24px;background:currentColor}}\
                 #relative{{position:relative;z-index:2;width:30px;height:24px;background:blue}}\
                 #absolute{{position:absolute;left:110px;top:40px;width:30px;height:20px;background:blue}}\
                 #hidden{{width:20px;height:24px;background:red;visibility:hidden}}\
                 #transparent{{width:20px;height:24px;background:red;opacity:0}}</style>\
                 <div id=row><div id=contents><div id=nested><div id=label></div></div>\
                 <div id=relative></div><div id=absolute></div><div id=hidden></div>\
                 <div id=transparent></div></div></div>"
            );
            let mut renderer = Renderer::new();
            let mut document = renderer.load_html_vp(&html, 200.0, 100.0);
            let mut image = tiny_skia::Pixmap::new((200.0 * scale) as u32,
                (100.0 * scale) as u32).unwrap();
            renderer.render(&mut document, &mut image, scale);
            if let Some(reference) = &reference {
                assert_eq!(image.data(), reference.as_slice(), "opacity={opacity} DPR={scale}");
            } else {
                reference = Some(image.data().to_vec());
            }
            let green = image.pixel((25.0 * scale) as u32,
                (5.0 * scale) as u32).unwrap().demultiply();
            assert_eq!((green.red(), green.green(), green.blue(), green.alpha()), (32, 112, 64, 255));
            let absolute = image.pixel((115.0 * scale) as u32,
                (45.0 * scale) as u32).unwrap().demultiply();
            assert_eq!((absolute.red(), absolute.green(), absolute.blue(), absolute.alpha()), (0, 0, 255, 255));
            assert!(!image.pixels().iter().any(|p| p.red() == 255 && p.green() == 0 && p.blue() == 0));
        }
    }
}
