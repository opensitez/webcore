//! Off-screen element images decode in the background once fetched, behind
//! on-screen work, and never wait for a scroll to reach them.

use super::EngineFrame;

fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(width, height, image::Rgba(rgba)))
        .write_to(&mut encoded, image::ImageFormat::Png).unwrap();
    encoded.into_inner()
}

fn idle(frame: &EngineFrame) -> bool {
    frame.doc.pending_images.is_none() && !frame.needs_style && !frame.needs_layout
        && !frame.has_pending_style_or_resource_commit()
        && frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst) == 0
}

fn settle(frame: &mut EngineFrame) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        frame.update_frame();
        if idle(frame) { return; }
        assert!(std::time::Instant::now() < deadline, "images failed to settle");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Far-below-the-fold images decode without any scroll or paint, and
/// scrolling over the settled page afterwards starts no request or decode:
/// the pixels already on each node stay the same allocation.
#[test]
fn far_images_decode_in_background_and_scrolling_after_settle_does_no_image_work() {
    let cache = std::env::temp_dir().join(format!("webcore-image-background-{}", std::process::id()));
    std::fs::create_dir_all(&cache).unwrap();
    let cache = cache.to_string_lossy().into_owned();
    let mut html = String::from("<!doctype html><style>body{margin:0}img{display:block}\
        .gap{height:1500px}</style><body>");
    let mut urls = Vec::new();
    for index in 0..6 {
        let url = format!("http://background-decode.test/{index}.png");
        crate::loading::cache_fetched_bytes(&url, &cache,
            png(20 + index, 30, [40 * index as u8, 200, 30, 255]));
        html.push_str(&format!("<img id=i{index} src='{url}'><div class=gap></div>"));
        urls.push(url);
    }
    let mut frame = EngineFrame::new(crate::parse_html(&html), 400.0, 300.0);
    frame.set_cache_dir(Some(cache.clone()));
    settle(&mut frame);
    // No scroll and no paint happened: every image, the last one some 7500px
    // (25 viewports) below the fold, already has its pixels.
    let ids: Vec<u32> = (0..6).map(|index| frame.doc.get_element_by_id(&format!("i{index}")).unwrap()).collect();
    let far = frame.doc.find_webcore(ids[5]).unwrap();
    assert!(far.layout.border_rect.y > 20.0 * 300.0, "the last image is far below the fold");
    let pixels: Vec<_> = ids.iter().map(|id| {
        let node = frame.doc.find_webcore(*id).unwrap();
        let data = node.image_data.clone().unwrap_or_else(|| panic!("image #{id} decoded without a scroll"));
        assert!(node.native_image_request_is_complete(&node.resolved_src));
        data
    }).collect();
    let scheduled = frame.scheduled_images.len();
    for _ in 0..3 {
        for y in [0.0, 3000.0, 7000.0, 1500.0, 9000.0, 0.0] {
            frame.scroll_to(0.0, y);
            settle(&mut frame);
            assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
        }
    }
    assert_eq!(frame.scheduled_images.len(), scheduled, "no request is scheduled again on scroll");
    for (id, before) in ids.iter().zip(&pixels) {
        let after = frame.doc.find_webcore(*id).unwrap().image_data.clone().unwrap();
        assert!(std::sync::Arc::ptr_eq(before, &after), "image #{id} was not decoded again");
    }
    let _ = std::fs::remove_dir_all(&cache);
}

/// A visible request that arrives while 30 background decodes are queued is
/// admitted next, ahead of all of them, and a worker is free for it even
/// while background decodes run.
#[test]
fn late_visible_image_is_not_queued_behind_background_decodes() {
    use crate::{QueuedResourceTask, ResourceTaskPriority::{Background, Visible}, ResourceTaskQueue};
    let capacity = 4;
    let mut queue = ResourceTaskQueue::default();
    let push = |queue: &mut ResourceTaskQueue, id: u64, priority| {
        queue.pending.push_back(QueuedResourceTask { id, priority, run: Box::new(|| {}) });
    };
    for id in 0..30 { push(&mut queue, id, Background); }
    let mut running = Vec::new();
    while let Some(task) = queue.take_next(capacity) { running.push(task.id); }
    assert_eq!(running.len(), capacity - 1, "background decodes leave one worker free");
    push(&mut queue, 100, Visible);
    let admitted = queue.take_next(capacity).expect("the visible request starts at once");
    assert_eq!((admitted.id, admitted.priority), (100, Visible));
    assert_eq!(queue.pending.len(), 30 - (capacity - 1), "every background decode is still queued");
}
