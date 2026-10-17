use std::sync::Arc;
use webcore::browser::{BrowserIcon, BrowserOptions, PageIconLoader};

#[test]
fn host_icons_validate_storage_and_prepare_alpha_once() {
    assert!(BrowserIcon::from_rgba(Arc::new(vec![]), 0, 1).is_err());
    assert!(BrowserIcon::from_rgba(Arc::new(vec![0; 3]), 1, 1).is_err());
    assert!(BrowserIcon::from_rgba(Arc::new(vec![]), u32::MAX, u32::MAX).is_err());
    let pixels = Arc::new(vec![200, 100, 50, 128]);
    let icon = BrowserIcon::from_rgba(pixels.clone(), 1, 1).unwrap();
    assert!(Arc::ptr_eq(icon.pixels(), &pixels));
    assert_eq!(icon.paint_pixels().as_slice(), &[100, 50, 25, 128]);
    assert!(Arc::ptr_eq(icon.clone().paint_pixels(), icon.paint_pixels()));
    let opaque = Arc::new(vec![40, 80, 120, 255]);
    let icon = BrowserIcon::from_rgba(opaque.clone(), 1, 1).unwrap();
    assert!(Arc::ptr_eq(icon.pixels(), icon.paint_pixels()));
    let options = BrowserOptions { window_icon: Some(icon.clone()), tab_icon: Some(icon), ..Default::default() };
    assert_eq!(options.window_icon, options.tab_icon);
}

#[test]
fn ico_uses_the_shared_bitmap_decoder_without_a_mime_hint() {
    let image = image::RgbaImage::from_raw(2, 1,
        vec![200, 100, 50, 128, 40, 80, 120, 255]).unwrap();
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut encoded, image::ImageFormat::Ico).unwrap();
    let decoded = webmedia::bitmap::decode_raster(encoded.get_ref()).unwrap();
    assert_eq!(webmedia::bitmap::dimensions(encoded.get_ref()).unwrap(), (2, 1));
    assert_eq!((decoded.width, decoded.height), (2, 1));
    assert_eq!(decoded.rgba, [100, 50, 25, 128, 40, 80, 120, 255]);
    assert!(webmedia::bitmap::decode_raster(&encoded.get_ref()[..12]).is_err());
}

#[test]
fn shared_metadata_probe_covers_custom_bitmap_codecs() {
    for bytes in [
        include_bytes!("../../webmedia/tests/fixtures/jxl-alpha.jxl").as_slice(),
        include_bytes!("../../webmedia/tests/fixtures/avif-stream-red.avif").as_slice(),
    ] {
        let dimensions = webmedia::bitmap::dimensions(bytes).unwrap();
        let decoded = webmedia::bitmap::decode_raster(bytes).unwrap();
        assert_eq!(dimensions, (decoded.width, decoded.height));
    }
}

#[test]
fn page_icons_load_asynchronously_and_fall_through_invalid_candidates() {
    let doc = webcore::parse_html(include_str!("../examples/page_icon.html"));
    let mut loader = PageIconLoader::default();
    loader.refresh(&doc, &Default::default(), (800.0, 600.0), Arc::new(|| {}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while loader.icon().is_none() && std::time::Instant::now() < deadline {
        loader.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let icon = loader.icon().expect("SVG icon must arrive from the image worker");
    assert_eq!((icon.width(), icon.height()), (32, 32));
    assert!(icon.pixels().chunks_exact(4).any(|pixel| pixel[1] > 100 && pixel[2] > 100));
    let mut doc = doc;
    let head = doc.head().unwrap();
    let invalid = doc.create_element("link");
    doc.set_attribute(invalid, "rel", "icon");
    doc.set_attribute(invalid, "sizes", "any");
    doc.set_attribute(invalid, "href", "data:image/png;base64,bm90LWFuLWltYWdl");
    doc.append_child(head, invalid);
    loader.refresh(&doc, &Default::default(), (800.0, 600.0), Arc::new(|| {}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while loader.icon().is_none() && std::time::Instant::now() < deadline {
        loader.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(loader.icon().is_some(), "a bad preferred icon must fall through to the earlier SVG");
    loader.reset();
    assert!(loader.icon().is_none());
    assert!(!loader.poll());
}
