//! Standalone native browser runtime. Page work remains in BrowserView.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, mpsc};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::Window;

use tiny_skia::{Pixmap, PixmapPaint, Transform};

use crate::dom::{self, HtmlEventType};
use crate::platform::{ChromeOnlyPresentation, Platform, VideoForeground, VideoLayerFrame};
use crate::renderer::display_list::{DisplayList, ImageRef, PaintCmd};
use crate::renderer::display_list_builder::{
    build_display_list_full_with_font_system, build_display_list_viewport,
};
use crate::types::{CssLength, Display, ObjectFit, Overflow, Position, Rect, WebCore};
use crate::{Document, Renderer, parse_html_with_hooks};

#[path = "debug.rs"]
mod debug;
#[path = "inspector.rs"]
mod inspector;
#[path = "presentation.rs"]
mod presentation;
#[path = "chrome.rs"]
mod chrome;
#[path = "settings.rs"]
mod settings;
use super::{BrowserOptions, history, address_suggestions};
use debug::*;
use inspector::*;
use presentation::*;

fn chrome_certificate_profile_phase(rejected: [bool; 11]) -> crate::profile::Phase {
    use crate::profile::Phase::*;
    let reasons = [BrowserChromeRejectInspector, BrowserChromeRejectLinkPreview,
        BrowserChromeRejectMenu, BrowserChromeRejectSuggestions, BrowserChromeRejectVideo,
        BrowserChromeRejectPictures, BrowserChromeRejectBase, BrowserChromeRejectScrollLayer,
        BrowserChromeRejectMediaTokens, BrowserChromeRejectInputToken, BrowserChromeRejectPageProof];
    rejected.into_iter().zip(reasons).find_map(|(rejected, phase)| rejected.then_some(phase))
        .unwrap_or(BrowserChromeCertificateAdmitted)
}

/// Composite the chrome strip over the window's top rows. An opaque strip
/// replaces those rows exactly, so it is copied instead of blended.
fn composite_chrome_rows(target: &mut Pixmap, chrome: &Pixmap) {
    let bytes = chrome.data().len();
    if chrome.width() == target.width() && chrome.height() <= target.height()
        && chrome.data().chunks_exact(4).all(|pixel| pixel[3] == 255)
    {
        target.data_mut()[..bytes].copy_from_slice(chrome.data());
    } else {
        target.draw_pixmap(0, 0, chrome.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }
}

fn paint_page_or_reuse_rgba<C: Copy + PartialEq>(
    previous: Option<(C, u32)>, current: Option<C>, chrome_rows: u32,
    paint: impl FnOnce() -> Option<C>,
) -> Option<C> {
    if let Some(current) = current
        && previous == Some((current, chrome_rows)) { return Some(current); }
    paint()
}

#[cfg(test)]
thread_local! {
    static PERSISTENT_RGBA_PAGE_PAINT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn paint_page_with_persistent_rgba(
    view: &mut crate::browser_view::BrowserView, pixmap: &mut Pixmap,
    chrome_rows: u32, scale: f32, previous: Option<ChromeOnlyPresentation>, eligible: bool,
    exposed_width: u32,
) -> Option<crate::browser_view::CompletedViewportPresentationKey> {
    let width = pixmap.width();
    let height = pixmap.height().saturating_sub(chrome_rows);
    view.paint_exposed_scroll_canvas(pixmap, 0, chrome_rows, exposed_width, height, scale);
    let current = previous.filter(|_| eligible)
        .and_then(|_| view.completed_viewport_presentation_key(scale))
        .filter(|page| page.physical_dimensions() == (width, height));
    paint_page_or_reuse_rgba(previous.map(|proof| (proof.page, proof.chrome_rows)),
        current, chrome_rows, || {
            #[cfg(test)]
            PERSISTENT_RGBA_PAGE_PAINT_CALLS.with(|calls| calls.set(calls.get() + 1));
            view.paint_into_with_presentation_key(pixmap, 0, chrome_rows as i32, scale)
        })
}

#[cfg(test)]
mod chrome_composite_tests {
    use super::*;

    #[test]
    fn chrome_rows_copy_matches_blend_for_opaque_and_blends_translucent() {
        for alpha in [255u8, 128] {
            let mut chrome = Pixmap::new(5, 2).unwrap();
            for (index, pixel) in chrome.data_mut().chunks_exact_mut(4).enumerate() {
                let value = (index * 23) as u8;
                pixel.copy_from_slice(&[value.min(alpha), (value / 2).min(alpha), 7.min(alpha), alpha]);
            }
            let mut base = Pixmap::new(5, 4).unwrap();
            base.fill(tiny_skia::Color::from_rgba8(10, 200, 30, 255));
            let mut expected = base.clone();
            expected.draw_pixmap(0, 0, chrome.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            composite_chrome_rows(&mut base, &chrome);
            assert_eq!(base.data(), expected.data(), "alpha={alpha}");
        }
    }
}

#[cfg(test)]
mod persistent_rgba_page_tests {
    use super::*;

    #[test]
    fn persistent_rgba_page_real_completed_publication_exact_pixels_and_invalidation() {
        crate::browser_view::BrowserView::assert_persistent_rgba_completed_publication(
            |view, pixels, rows, scale, previous, eligible| {
                let before = PERSISTENT_RGBA_PAGE_PAINT_CALLS.with(std::cell::Cell::get);
                let width = pixels.width();
                let key = paint_page_with_persistent_rgba(view, pixels, rows, scale,
                    previous.map(|(page, chrome_rows)| ChromeOnlyPresentation { page, chrome_rows }), eligible, width);
                (key, PERSISTENT_RGBA_PAGE_PAINT_CALLS.with(std::cell::Cell::get) - before)
            });
    }

    #[test]
    fn persistent_rgba_page_exact_cold_pixels_dpr_1_2_and_zero_page_copy_work() {
        for scale in [1_u32, 2] {
            let (width, height, rows) = (17 * scale, 13 * scale, 3 * scale);
            let mut current = Pixmap::new(width, height).unwrap();
            for (index, pixel) in current.data_mut().chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(&[(index * 7) as u8, (index * 11) as u8, index as u8, 255]);
            }
            let page = current.data()[width as usize * rows as usize * 4..].to_vec();
            let mut copied = 0;
            let mut paints = 0;
            for sample in 0..24 {
                let mut cold = current.clone();
                for pixels in [&mut current, &mut cold] {
                    let mut paint = tiny_skia::Paint::default();
                    paint.set_color_rgba8(20 + sample, 140, 60, 255);
                    let clip = tiny_skia::Rect::from_xywh(0.0, 0.0, width as f32, rows as f32).unwrap();
                    pixels.fill_rect(clip, &paint, Transform::identity(), None);
                }
                cold.data_mut()[width as usize * rows as usize * 4..].copy_from_slice(&page);
                assert_eq!(paint_page_or_reuse_rgba(Some((7_u64, rows)), Some(7), rows, || {
                    paints += 1; copied += page.len();
                    current.data_mut()[width as usize * rows as usize * 4..].copy_from_slice(&page);
                    Some(7)
                }), Some(7));
                assert!(current.data() == cold.data(), "DPR={scale} sample={sample}");
                assert_eq!(&current.data()[width as usize * rows as usize * 4..], page.as_slice());
            }
            assert_eq!((paints, copied), (0, 0));
            let changed = [30, 60, 90, 255].repeat(page.len() / 4);
            assert_eq!(paint_page_or_reuse_rgba(Some((7_u64, rows)), Some(8), rows, || {
                paints += 1; copied += changed.len();
                current.data_mut()[width as usize * rows as usize * 4..].copy_from_slice(&changed);
                Some(8)
            }), Some(8));
            assert_eq!((paints, copied), (1, changed.len()));
            assert_eq!(&current.data()[width as usize * rows as usize * 4..], changed.as_slice());
        }
    }

    #[test]
    fn persistent_rgba_page_missing_changed_or_obscured_proof_paints_exactly_once() {
        for (previous, current, rows, expected) in [
            (None, Some(7_u64), 3, false),
            (Some((7, 3)), None, 3, false), // live owner/font/input/overlay proof rejected
            (Some((7, 3)), Some(8), 3, false),
            (Some((7, 3)), Some(7), 4, false),
            (Some((7, 3)), Some(7), 3, true),
        ] {
            let mut paints = 0;
            let key = paint_page_or_reuse_rgba(previous, current, rows, || {
                paints += 1; Some(99)
            });
            assert_eq!(paints, usize::from(!expected));
            assert_eq!(key, if expected { Some(7) } else { Some(99) });
        }
    }
}

#[cfg(test)]
mod chrome_certificate_profile_tests {
    #[test]
    fn chrome_certificate_profile_first_reason_matches_admission_for_all_guards() {
        let names = ["browser_chrome_reject_inspector", "browser_chrome_reject_link_preview",
            "browser_chrome_reject_menu", "browser_chrome_reject_suggestions", "browser_chrome_reject_video",
            "browser_chrome_reject_pictures", "browser_chrome_reject_base", "browser_chrome_reject_scroll_layer",
            "browser_chrome_reject_media_tokens", "browser_chrome_reject_input_token", "browser_chrome_reject_page_proof"];
        for flags in 0u32..(1 << 11) {
            let rejected = std::array::from_fn(|index| flags & (1 << index) != 0);
            let phase = super::chrome_certificate_profile_phase(rejected);
            let admitted = !rejected[0] && !rejected[1] && !rejected[2] && !rejected[3]
                && !rejected[4] && !rejected[5] && !rejected[6] && !rejected[7]
                && !rejected[8] && !rejected[9] && !rejected[10];
            assert_eq!(phase == crate::profile::Phase::BrowserChromeCertificateAdmitted, admitted);
            let expected = if flags == 0 { "browser_chrome_certificate_admitted" }
                else { names[flags.trailing_zeros() as usize] };
            assert_eq!(phase.name(), expected, "guards={flags:011b}");
            assert!(crate::profile::Phase::ALL.contains(&phase));
        }
    }
}

// ─── Layout constants ─────────────────────────────────────────────────────────

const TAB_BAR_HEIGHT: f32 = chrome::COMFORTABLE.tabs;
const NAV_BAR_HEIGHT: f32 = chrome::COMFORTABLE.navigation;
const TAB_MAX_W: f32 = 220.0;
const TAB_MIN_W: f32 = 80.0;

// ─── New-tab page ─────────────────────────────────────────────────────────────

const NEW_TAB_URL: &str = "about:newtab";

fn chrome_height(chrome: super::BrowserChrome) -> f32 {
    (if chrome.tabs { TAB_BAR_HEIGHT } else { 0.0 })
        + if chrome.address_bar || chrome.navigation_buttons {
            NAV_BAR_HEIGHT
        } else {
            0.0
        }
}

fn update_address_from_navigation(address: &mut String, url: &str, focused: bool) {
    // A navigation updates the committed URL, not an in-progress address edit.
    if !focused {
        address.clear();
        address.push_str(url);
    }
}

fn address_click_selects_all(last: &mut Option<(std::time::Instant, (f32, f32))>,
    focused: bool, now: std::time::Instant, point: (f32, f32)) -> bool {
    const DOUBLE_CLICK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
    const DOUBLE_CLICK_DISTANCE: f32 = 4.0;
    // The initial focus click must not consume the next caret-placement click.
    if !focused { *last = None; return true; }
    let double = last.is_some_and(|(previous, position)| now.duration_since(previous) <= DOUBLE_CLICK_INTERVAL
        && (position.0 - point.0).abs() <= DOUBLE_CLICK_DISTANCE
        && (position.1 - point.1).abs() <= DOUBLE_CLICK_DISTANCE);
    *last = if double { None } else { Some((now, point)) };
    double
}

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[test]
    fn address_focus_caret_and_double_click_selection_are_distinct() {
        let mut last = None;
        let start = std::time::Instant::now();
        let point = (100.0, 20.0);
        assert!(address_click_selects_all(&mut last, false, start, point));
        assert!(!address_click_selects_all(&mut last, true, start, point));
        assert!(address_click_selects_all(&mut last, true, start + std::time::Duration::from_millis(100), point));
        assert!(!address_click_selects_all(&mut last, true, start + std::time::Duration::from_millis(200), point));
        assert!(!address_click_selects_all(&mut last, true, start + std::time::Duration::from_secs(1), point));
        assert!(!address_click_selects_all(&mut last, true, start + std::time::Duration::from_millis(1100), (200.0,20.0)));
    }

    #[test]
    fn prepared_presentation_gets_a_turn_without_stalling_hidden_windows() {
        let prepared = std::time::Instant::now();
        let deadline = prepared + std::time::Duration::from_millis(16);
        assert_eq!(pending_presentation_deadline(None, prepared), None);
        assert_eq!(pending_presentation_deadline(Some(prepared), prepared), Some(deadline));
        assert_eq!(pending_presentation_deadline(Some(prepared), deadline), None);
        assert_eq!(pending_presentation_deadline(
            Some(prepared), deadline + std::time::Duration::from_secs(1),
        ), None, "a suppressed redraw must not prevent later preparation");
        assert_eq!(pending_presentation_deadline(None, deadline), None,
            "clearing the presented frame releases preparation immediately");
    }

    #[test]
    fn resize_paint_keeps_logical_viewport_at_fractional_scale() {
        let viewport = logical_page_viewport(1201.0, 820.8, 80.3, Some(0.35));
        assert!((viewport.0 - 780.65).abs() < 0.01);
        assert!((viewport.1 - 740.5).abs() < 0.01);
        for scale in [1.0, 1.25, 2.0] {
            let mut view = crate::BrowserView::new(viewport.0, viewport.1, Default::default());
            let doc = crate::parse_html("<!doctype html><style>body{margin:0}#target{width:100%;height:20px;background:red}</style><div id=target></div>");
            let target = doc.get_element_by_id("target").unwrap();
            view.attach_document(crate::browser::BrowserDocument::new(doc));
            let mut pixels = tiny_skia::Pixmap::new(
                (1201.0_f32 * scale).ceil() as u32,
                (820.8_f32 * scale).ceil() as u32).unwrap();
            view.paint_into(&mut pixels, 0, (80.3 * scale) as i32, scale);
            let generation = view.document().unwrap().layout_generation;
            for _ in 0..3 {
                view.resize(viewport.0, viewport.1);
                view.paint_into(&mut pixels, 0, (80.3 * scale) as i32, scale);
                assert_eq!(view.viewport_size(), viewport);
                assert_eq!(view.document().unwrap().layout_generation, generation,
                    "painting rounded pixels must not change CSS geometry at {scale}x");
            }
            view.resize(viewport.0 + 100.0, viewport.1);
            let doc = view.document().unwrap();
            assert!((doc.get_node(target).unwrap().layout.content_rect.w - viewport.0 - 100.0).abs() < 0.1,
                "public resize must still commit geometry synchronously");
        }
    }

    fn history_tab() -> Tab {
        Tab {
            context_id: None,
            url: "about:requested".into(),
            title: String::new(),
            history: vec![
                "about:first".into(),
                "about:requested".into(),
                "about:later".into(),
            ],
            history_ids: vec![1, 2, 3],
            next_history_id: 4,
            hist_i: 1,
            view: crate::BrowserView::new(320.0, 200.0, Default::default()),
            loading: false,
            page_icon: Default::default(),
            icon_override: None,
            icon_needs_refresh: true,
        }
    }

    #[test]
    fn idle_tab_metadata_preserves_unchanged_title_storage_and_change_signals() {
        let mut tab = history_tab();
        let mut doc = crate::parse_html("<!doctype html><title>Stable title</title><p>Page</p>");
        doc.base_url = "https://example.test/page".into();
        tab.view.attach_document(crate::browser::BrowserDocument::new(doc));
        tab.loading = true;
        assert!(tab.refresh_metadata());
        assert!(!tab.loading);
        assert_eq!(tab.title, "Stable title");
        let storage = (tab.title.as_ptr(), tab.title.capacity());
        let record = tab.changed_history_record(None).unwrap();
        assert_eq!(record, ("https://example.test/page".into(), "Stable title".into()));
        for _ in 0..128 {
            assert!(!tab.refresh_metadata());
            assert_eq!((tab.title.as_ptr(), tab.title.capacity()), storage);
            assert_eq!(tab.changed_history_record(Some(&record)), None);
        }
        tab.title = "Previous title".into();
        assert!(tab.refresh_metadata());
        assert_eq!(tab.title, "Stable title");
        tab.loading = true;
        assert!(tab.refresh_metadata(), "loading-only changes still update chrome");
        assert!(!tab.refresh_metadata());
    }

    #[test]
    fn idle_tab_metadata_empty_titles_and_history_changes_keep_existing_semantics() {
        let mut tab = history_tab();
        tab.title = "Retained title".into();
        assert!(!tab.refresh_metadata(), "an empty view title must not erase the tab title");
        assert_eq!(tab.title, "Retained title");
        let record = tab.changed_history_record(None).unwrap();
        assert_eq!(tab.changed_history_record(Some(&record)), None);
        let different_url = ("https://example.test/old".into(), record.1.clone());
        assert_eq!(tab.changed_history_record(Some(&different_url)), Some(record.clone()));
        let different_title = (record.0.clone(), "Old title".into());
        assert_eq!(tab.changed_history_record(Some(&different_title)), Some(record));
    }

    #[test]
    fn redirect_replaces_entry_and_preserves_back_forward_history() {
        let mut tab = history_tab();
        tab.commit_navigation_url("about:hop".into(), false);
        tab.commit_navigation_url("about:final".into(), false);
        assert_eq!(tab.history, ["about:first", "about:final", "about:later"]);
        assert_eq!(tab.history_ids, [1, 2, 3]);
        assert_eq!(tab.next_history_id, 4);
        assert!(tab.can_back() && tab.can_forward());
        tab.hist_i -= 1;
        assert_eq!(tab.history[tab.hist_i], "about:first");
        tab.hist_i += 1;
        assert_eq!(tab.history[tab.hist_i], "about:final");
        tab.hist_i += 1;
        assert_eq!(tab.history[tab.hist_i], "about:later");
    }

    #[test]
    fn document_navigation_pushes_once_even_when_redirect_arrives_in_same_poll() {
        let mut tab = history_tab();
        tab.commit_navigation_url("about:destination".into(), true);
        assert_eq!(
            tab.history,
            ["about:first", "about:requested", "about:destination"]
        );
        assert_eq!(tab.history_ids, [1, 2, 4]);
        tab.commit_navigation_url("about:final".into(), false);
        assert_eq!(
            tab.history,
            ["about:first", "about:requested", "about:final"]
        );
        assert_eq!(tab.history_ids, [1, 2, 4]);
        tab.commit_navigation_url("about:final#section".into(), true);
        assert_eq!(tab.history[tab.hist_i - 1], "about:final");
        assert_eq!(tab.history_ids, [1, 2, 4, 5]);
    }

    #[test]
    fn http_redirect_chain_commits_one_history_entry() {
        use std::time::{Duration, Instant};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let responses = [
                "HTTP/1.1 302 Found\r\nLocation: /hop\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                {
                    let html = "<html><head><title>Destination</title></head><body>Final page</body></html>";
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len())
                },
            ];
            for response in responses {
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "redirect request timed out");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = BufReader::new(socket.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    assert!(request.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                socket.write_all(response.as_bytes()).unwrap();
            }
        });
        let mut tab = history_tab();
        let requested = format!("{origin}/start");
        tab.url = requested.clone();
        tab.history[1] = requested.clone();
        tab.view.navigate_history(requested, 2, false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while tab.view.is_loading() && Instant::now() < deadline {
            tab.view.poll();
            if tab.url != tab.view.url() {
                let url = tab.view.url().to_string();
                let new_navigation = tab.view.take_document_navigation();
                tab.commit_navigation_url(url, new_navigation);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        server.join().unwrap();
        assert!(!tab.view.is_loading());
        assert_eq!(
            tab.history,
            [
                "about:first".to_string(),
                format!("{origin}/final"),
                "about:later".to_string()
            ]
        );
        assert_eq!(tab.history_ids, [1, 2, 3]);
        assert_eq!(tab.view.url(), format!("{origin}/final"));
        assert!(tab.view.document().is_some());
    }

    #[test]
    fn navigation_updates_address_without_replacing_an_edit() {
        let mut address = "http://localhost/old".to_string();
        update_address_from_navigation(&mut address, "http://localhost/new", false);
        assert_eq!(address, "http://localhost/new");
        address = "http://localhost/draft".to_string();
        update_address_from_navigation(&mut address, "http://localhost/redirect", true);
        assert_eq!(address, "http://localhost/draft");
    }

    #[test]
    fn address_normalization_preserves_urls_and_encodes_searches() {
        assert_eq!(
            normalize_url(" localhost:8080/page?q=1 ".into()),
            "http://localhost:8080/page?q=1"
        );
        assert_eq!(
            normalize_url("127.0.0.1/page".into()),
            "http://127.0.0.1/page"
        );
        assert_eq!(
            normalize_url("[::1]:8080/page".into()),
            "http://[::1]:8080/page"
        );
        assert_eq!(
            normalize_url("example.com/page".into()),
            "https://example.com/page"
        );
        assert_eq!(normalize_url("about:blank".into()), "about:blank");
        let search = reqwest::Url::parse(&normalize_url("cats & dogs #photos".into())).unwrap();
        assert_eq!(
            search.query_pairs().collect::<Vec<_>>(),
            vec![("q".into(), "cats & dogs #photos".into())]
        );
        assert!(search.fragment().is_none());
    }

    #[test]
    fn new_tab_override_uses_host_url_or_builtin_default() {
        let mut overrides = super::super::BrowserUrlOverrides::default();
        assert_eq!(overrides.new_tab_url(), NEW_TAB_URL);
        overrides.newtab = Some("http://localhost/start.html".into());
        assert_eq!(overrides.new_tab_url(), "http://localhost/start.html");
        overrides.newtab = Some(" ".into());
        assert_eq!(overrides.new_tab_url(), NEW_TAB_URL);
    }

    #[test]
    fn native_controls_reserve_only_visible_rows() {
        use crate::browser::BrowserChrome;
        assert_eq!(
            chrome_height(BrowserChrome::default()),
            TAB_BAR_HEIGHT + NAV_BAR_HEIGHT
        );
        assert_eq!(chrome_height(BrowserChrome::NONE), 0.0);
        assert_eq!(
            chrome_height(BrowserChrome {
                tabs: true,
                ..BrowserChrome::NONE
            }),
            TAB_BAR_HEIGHT
        );
        assert_eq!(
            chrome_height(BrowserChrome {
                address_bar: true,
                ..BrowserChrome::NONE
            }),
            NAV_BAR_HEIGHT
        );
        assert_eq!(
            chrome_height(BrowserChrome {
                navigation_buttons: true,
                ..BrowserChrome::NONE
            }),
            NAV_BAR_HEIGHT
        );
    }

    #[test]
    fn embedded_inspection_cannot_exit_host() {
        let mut view = crate::BrowserView::new(320.0, 240.0, crate::PageLoadOptions::default());
        let response = crate::inspection::command(&mut view, r#"{"cmd":"quit"}"#);
        assert!(response.contains(r#""ok":false"#));
        assert!(response.contains("owning context"));
    }

    #[test]
    fn address_input_replaces_selection_and_edits_at_caret() {
        let mut doc = parse_html_with_hooks(
            r#"<input id="url-input" value="https://old.example/">"#,
            "",
            |_, _| {},
        );
        let id = doc.query_selector("#url-input").unwrap();
        doc.focus(id);
        doc.select(id);
        for ch in "http://localhost/".chars() {
            doc.process_key_event(
                HtmlEventType::KeyDown,
                0,
                Some(ch),
                false,
                false,
                false,
                false,
            );
        }
        assert_eq!(doc.value(id), "http://localhost/");
        doc.process_key_event(HtmlEventType::KeyDown, 37, None, false, false, false, false);
        doc.process_key_event(HtmlEventType::KeyDown, 8, None, false, false, false, false);
        assert_eq!(doc.value(id), "http://localhos/");
        doc.process_key_event(
            HtmlEventType::KeyDown,
            65,
            Some('a'),
            true,
            false,
            false,
            false,
        );
        doc.process_key_event(HtmlEventType::KeyDown, 46, None, false, false, false, false);
        assert_eq!(doc.value(id), "");
    }

    #[test]
    fn focused_address_pointer_places_and_drags_native_caret() {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(
            "<style>body{margin:0}input{width:400px;height:32px;font:16px sans-serif}</style><input id=url-input value='https://example.test/draft'>",
            500.0, 80.0,
        );
        let id = doc.get_element_by_id("url-input").unwrap();
        doc.focus(id);
        doc.select(id);
        let mut pixels = Pixmap::new(500,80).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        doc.process_mouse_event(HtmlEventType::MouseDown, (70.0,16.0), 0);
        renderer.place_native_control_caret(&mut doc, (70.0,16.0), None);
        doc.process_mouse_event(HtmlEventType::MouseUp, (70.0,16.0), 0);
        renderer.place_native_control_caret(&mut doc, (70.0,16.0), None);
        let caret = doc.selection_start(id).unwrap();
        assert!(caret > 0 && caret < doc.value(id).encode_utf16().count() as u32,
            "caret {caret}, focus {}, input {id}, rect {:?}", doc.focused_box, doc.get_node(id).unwrap().layout.border_rect);
        assert_eq!(doc.selection_end(id), Some(caret));
        doc.process_mouse_event(HtmlEventType::MouseDown, (70.0,16.0), 0);
        renderer.place_native_control_caret(&mut doc, (70.0,16.0), None);
        let anchor = doc.get_node(id).unwrap().input_sel_anchor;
        doc.process_pointer_motion((140.0,16.0));
        renderer.place_native_control_caret(&mut doc, (140.0,16.0), Some(anchor));
        doc.process_mouse_event(HtmlEventType::MouseUp, (140.0,16.0), 0);
        renderer.place_native_control_caret(&mut doc, (140.0,16.0), Some(anchor));
        assert!(doc.selection_end(id).unwrap() > doc.selection_start(id).unwrap());
        assert_eq!(doc.value(id), "https://example.test/draft");
    }
}

pub(super) struct BrowserRuntime {
    event_loop: EventLoop<()>,
    app: BrowserApp,
    debug: super::BrowserDebugOptions,
    handle: super::BrowserHandle,
}

impl BrowserRuntime {
    pub(super) fn new(options: BrowserOptions) -> Result<Self, winit::error::EventLoopError> {
        let event_loop = EventLoop::<()>::with_user_event().build()?;
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut app = BrowserApp::new(event_loop.create_proxy(), &options);
        let (sender, receiver) = mpsc::channel();
        app.commands = Some(receiver);
        let handle = super::BrowserHandle {
            sender,
            wake: event_loop.create_proxy(),
        };
        app.cache_dir = options.loading.cache_dir.clone();
        app.no_images = !options.loading.load_images;
        app.initial_width = options.width.max(1.0);
        app.initial_height = options.height.max(1.0);
        app.width = app.initial_width;
        app.height = app.initial_height;
        Ok(Self {
            event_loop,
            app,
            debug: options.debug,
            handle,
        })
    }

    pub(super) fn navigate(&mut self, url: String) {
        self.app.navigate(url);
    }

    pub(super) fn attach_document(
        &mut self,
        document: super::BrowserDocument,
    ) -> crate::window::WindowId {
        let document_id = crate::dom::registry::register_document(document.clone());
        let context_id = crate::window::adopt(document_id, "");
        if let Some(pending) = self.app.pending_startup.as_mut() {
            pending.actions.push_back(StartupAction::Attach(PendingStartupDocument {
                document, context_id, attached: false,
            }));
        } else {
            self.app.attach_ready_document(document, context_id);
        }
        context_id
    }

    pub(super) fn set_guest(&mut self, guest: Box<dyn super::BrowserGuest>) {
        self.app.guest = Some(guest);
    }

    pub(super) fn handle(&self) -> super::BrowserHandle {
        self.handle.clone()
    }
    pub(super) fn show_inspector(&mut self, visible: bool) {
        self.app.set_inspector(visible);
    }
    pub(super) fn set_window_icon(&mut self, icon: Option<super::BrowserIcon>) {
        self.app.window_icon = icon;
        self.app.sync_window_icon();
    }

    pub(super) fn run(mut self) -> Result<(), winit::error::EventLoopError> {
        crate::prewarm_http_clients();
        if self.debug.chrome_port > 0 {
            self.app.chrome_port = self.debug.chrome_port;
            if let Some(path) = find_chrome() {
                let url = self.app.tabs.get(self.app.active)
                    .map(|tab| tab.url.as_str())
                    .filter(|url| !url.is_empty())
                    .unwrap_or_else(|| if self.app.url_text.is_empty() { "about:blank" } else { &self.app.url_text });
                match std::process::Command::new(path)
                    .arg(format!(
                        "--remote-debugging-port={}",
                        self.debug.chrome_port
                    ))
                    .args(
                        self.debug
                            .chrome_srgb
                            .then_some("--force-color-profile=srgb"),
                    )
                    .arg(format!(
                        "--window-size={},{}",
                        self.app.width as u32, self.app.height as u32
                    ))
                    .arg("--disable-extensions")
                    .arg("--blink-settings=scriptEnabled=false")
                    .arg("--no-first-run")
                    .arg("--no-default-browser-check")
                    .arg(format!(
                        "--user-data-dir=/tmp/browser-chrome-{}",
                        self.debug.chrome_port
                    ))
                    .arg(format!("--app={url}"))
                    .spawn()
                {
                    Ok(child) => self.app.chrome_process = Some(child),
                    Err(error) => eprintln!("[browser] Chrome launch failed: {error}"),
                }
            } else {
                eprintln!("[browser] Chrome not found");
            }
        }
        let _debug_server = if let Some(port) = self.debug.port {
            let (cmd_tx, cmd_rx) = mpsc::channel::<QueuedDebugCommand>();
            self.app.debug_cmd_rx = Some(cmd_rx);
            match browser_debug_spawn_tcp(port, cmd_tx, self.event_loop.create_proxy()) {
                Ok(server) => Some(server),
                Err(error) => {
                    eprintln!("[debug] Failed to bind port {port}: {error}");
                    None
                }
            }
        } else {
            None
        };
        let debug_commands = self.app.debug_cmd_rx.take();
        let mut session = BrowserSession { windows: vec![self.app], next_id: 1, debug_commands,
            idle_events_pending: true };
        let result = self.event_loop.run_app(&mut session);
        crate::embedded_window::set_active_window(None);
        for app in &mut session.windows { app.close_contexts(); }
        result
    }
}

/// All native browser windows share one OS event loop, not nested loops or demos.
struct BrowserSession {
    windows: Vec<BrowserApp>,
    next_id: u64,
    debug_commands: Option<mpsc::Receiver<QueuedDebugCommand>>,
    idle_events_pending: bool,
}

impl BrowserSession {
    fn drain_debug_commands(&mut self) {
        let commands: Vec<_> = self.debug_commands.as_ref()
            .map(|receiver| receiver.try_iter().collect()).unwrap_or_default();
        for (queued_at, line, reply) in commands {
            let request = serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default();
            let response = if request["cmd"] == "browser-windows" {
                serde_json::json!({"ok":true,"windows":self.windows.iter().map(|app|
                    serde_json::json!({"id":app.browser_window_id,"address":app.url_text,
                        "tabs":app.tabs.len(),"width":app.width,"height":app.height}))
                    .collect::<Vec<_>>()}).to_string()
            } else {
                let target = request.get("window_id").and_then(serde_json::Value::as_u64);
                if let Some(app) = self.windows.iter_mut().find(|app|
                    target.is_none_or(|target| app.browser_window_id == target)) {
                    let command = request["cmd"].as_str().unwrap_or_default();
                    app.commit_window_resize();
                    app.trace_input_timeline("debug_dispatch", debug_input_source(command),
                        None, None, queued_at.map(|at| at.elapsed()));
                    let response = app.handle_debug_command(&line);
                    app.trace_input_timeline("redraw_decision", debug_input_source(command),
                        None, Some(debug_result_requests_redraw(command, &response)), None);
                    if debug_result_requests_redraw(command, &response) {
                        if let Some(window) = &app.window { window.request_redraw(); }
                    }
                    response
                } else { r#"{"ok":false,"error":"browser window not found"}"#.into() }
            };
            let _ = reply.send(response);
        }
    }

    fn settle(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        let changed = self.windows.iter_mut().filter_map(|app| {
            std::mem::take(&mut app.appearance_changed).then(|| (app.browser_window_id,
                app.chrome_appearance, app.no_images, app.cache_dir.clone(), app.new_tab_url.clone(),
                app.chrome_settings.navigation_buttons))
        }).last();
        if let Some((source, appearance, no_images, cache, newtab, navigation)) = changed {
            for app in &mut self.windows {
                if app.browser_window_id == source { continue; }
                app.chrome_appearance = appearance;
                app.no_images = no_images;
                app.cache_dir = cache.clone();
                app.new_tab_url = newtab.clone();
                app.chrome_settings.navigation_buttons = navigation;
                app.loading_options.cache_dir = cache.clone();
                app.loading_options.load_images = !no_images;
                app.apply_appearance();
                app.sync_settings_pages();
            }
        }
        let mut additions = Vec::new();
        for app in &mut self.windows {
            if std::mem::take(&mut app.new_window_requested) {
                let mut options = app.window_options.clone();
                options.chrome = app.chrome_settings;
                options.loading = app.loading_options.clone();
                options.loading.cache_dir = app.cache_dir.clone();
                options.loading.load_images = !app.no_images;
                options.url_overrides.newtab = Some(app.new_tab_url.clone());
                let mut child = BrowserApp::with_history(app.proxy.clone(), &options, app.visited_history.clone());
                child.browser_window_id = self.next_id;
                self.next_id += 1;
                child.width = options.width;
                child.height = options.height;
                child.initial_width = options.width;
                child.initial_height = options.height;
                child.cache_dir = options.loading.cache_dir.clone();
                child.no_images = !options.loading.load_images;
                child.chrome_appearance = app.chrome_appearance;
                child.chrome_height = child.appearance_chrome_height();
                child.resumed(el);
                additions.push(child);
            }
        }
        self.windows.extend(additions);
        let closing_history = self.windows.first().map(|app| app.visited_history.clone());
        self.windows.retain_mut(|app| {
            if app.close_requested { app.close_contexts(); false } else { true }
        });
        if self.windows.is_empty() {
            if let Some(history) = closing_history { history.flush_on_exit(); }
            el.exit();
        }
    }
}

impl ApplicationHandler<()> for BrowserSession {
    fn new_events(&mut self, el: &winit::event_loop::ActiveEventLoop, cause: winit::event::StartCause) {
        self.idle_events_pending |= !matches!(cause, winit::event::StartCause::WaitCancelled { .. });
        if let Some(app) = self.windows.first_mut() {
            app.new_events(el, cause);
        }
    }
    fn resumed(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        self.idle_events_pending = true;
        for app in &mut self.windows {
            if app.window.is_none() { app.resumed(el); }
        }
        self.settle(el);
    }
    fn window_event(&mut self, el: &winit::event_loop::ActiveEventLoop, id: winit::window::WindowId, event: WindowEvent) {
        self.idle_events_pending = true;
        if let Some(app) = self.windows.iter_mut().find(|app| app.window.as_ref().is_some_and(|window| window.id() == id)) {
            crate::embedded_window::set_active_window(app.window.clone());
            app.window_event(el, id, event);
        }
        self.settle(el);
    }
    fn user_event(&mut self, el: &winit::event_loop::ActiveEventLoop, _: ()) {
        self.idle_events_pending = true;
        self.drain_debug_commands();
        for app in &mut self.windows { app.user_event(el, ()); }
        self.settle(el);
    }
    fn about_to_wait(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        // Native run-loop notifications need not contain a Rust input event.
        // Preserve the selected timer instead of polling every document again.
        // Legacy guests may poll their own queues without advertising wakeups.
        // Preserve that contract until a guest explicitly provides one.
        if self.windows.iter().all(|app| app.guest.is_none())
            && !crate::scheduling::idle_turn_due(self.idle_events_pending,
            el.control_flow(), std::time::Instant::now()) { return; }
        self.idle_events_pending = false;
        self.drain_debug_commands();
        let mut flow = ControlFlow::Wait;
        for app in &mut self.windows {
            let mut window_flow = ControlFlow::Wait;
            app.collect_idle_flow(&mut window_flow);
            app.poll_tooltip(&mut window_flow);
            flow = crate::scheduling::merge_idle_control_flow(flow, window_flow);
        }
        el.set_control_flow(flow);
        self.settle(el);
    }
}

impl BrowserApp {
    fn close_contexts(&mut self) {
        if let Some(guest) = self.guest.as_mut() {
            guest.context_closed();
        }
        for tab in &self.tabs {
            if let Some(context) = tab.context_id {
                crate::window::close(context);
            }
        }
        if let Some(mut child) = self.chrome_process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn run_debug_server(url: Option<String>, options: BrowserOptions) {
    run_headless(
        url,
        options.debug.port.unwrap_or(9222),
        options.width,
        options.height,
        options.loading.cache_dir,
        !options.loading.load_images,
        options.debug.chrome_port,
    );
}

pub(super) fn inspect_view(view: &mut crate::BrowserView, request: &str) -> String {
    if dbg_json_str(request, "cmd").as_deref() == Some("quit") {
        return r#"{"ok":false,"error":"close the owning context through its handle"}"#.into();
    }
    let (width, height) = view.viewport_size();
    dispatch_view_command(view, width, height, request, &None, 0)
}

// ─── Tab ──────────────────────────────────────────────────────────────────────

struct Tab {
    context_id: Option<crate::window::WindowId>,
    url: String,
    title: String,
    history: Vec<String>,
    history_ids: Vec<u64>,
    next_history_id: u64,
    hist_i: usize,
    view: crate::BrowserView,
    loading: bool,
    page_icon: super::icons::PageIconLoader,
    icon_needs_refresh: bool,
    icon_override: Option<super::BrowserIcon>,
}

impl Tab {
    fn new_streaming_fonts(
        proxy: EventLoopProxy<()>,
        width: f32,
        height: f32,
        options: crate::PageLoadOptions,
    ) -> Self {
        let mut view = crate::BrowserView::new_streaming_fonts(width, height, options);
        view.set_wake_callback(move || {
            let _ = proxy.send_event(());
        });
        Self::with_view(view)
    }

    fn new(proxy: EventLoopProxy<()>) -> Self {
        let mut view = crate::BrowserView::new_streaming_fonts(1280.0, 720.0, Default::default());
        view.set_wake_callback(move || {
            let _ = proxy.send_event(());
        });
        Self::with_view(view)
    }

    fn with_view(mut view: crate::BrowserView) -> Self {
        view.set_background_geometry_preparation(true);
        view.set_viewport_first_layout(true);
        view.set_media_presentation_gating(true);
        Self {
            context_id: None,
            url: String::new(),
            title: "New Tab".into(),
            history: vec![],
            history_ids: vec![],
            next_history_id: 1,
            hist_i: 0,
            view,
            loading: false,
            page_icon: Default::default(),
            icon_needs_refresh: true,
            icon_override: None,
        }
    }
    fn can_back(&self) -> bool {
        self.hist_i > 0
    }
    fn icon<'a>(&'a self, fallback: Option<&'a super::BrowserIcon>) -> Option<&'a super::BrowserIcon> {
        self.icon_override.as_ref().or_else(|| self.page_icon.icon()).or(fallback)
    }
    fn can_forward(&self) -> bool {
        self.hist_i + 1 < self.history.len()
    }
    fn refresh_metadata(&mut self) -> bool {
        let loading = self.view.is_loading();
        let title = self.view.title();
        let title_changed = !title.is_empty() && self.title != title;
        let changed = self.loading != loading || title_changed;
        self.loading = loading;
        if title_changed {
            self.title.clear();
            self.title.push_str(title);
        }
        changed
    }

    fn changed_history_record(&self, previous: Option<&(String, String)>) -> Option<(String, String)> {
        let url = self.view.url();
        if previous.is_some_and(|(old_url, old_title)| old_url == url && old_title == &self.title) {
            None
        } else {
            Some((url.to_owned(), self.title.clone()))
        }
    }

    fn commit_navigation_url(&mut self, url: String, new_navigation: bool) {
        if self.history.get(self.hist_i) != Some(&url) || new_navigation {
            if !new_navigation && !self.history.is_empty() {
                // Redirects belong to the current navigation, including history traversal.
                self.history[self.hist_i] = url.clone();
            } else {
                self.history.truncate(self.hist_i + 1);
                self.history_ids.truncate(self.hist_i + 1);
                self.history.push(url.clone());
                let entry_id = self.next_history_id;
                self.next_history_id = self.next_history_id.wrapping_add(1);
                self.history_ids.push(entry_id);
                self.hist_i = self.history.len() - 1;
                self.view.set_history_entry(entry_id);
            }
        }
        self.url = url;
    }
    fn short_title(&self) -> String {
        let t = self.title.trim();
        let chars: Vec<char> = t.chars().collect();
        if chars.len() > 22 {
            format!("{}…", chars[..22].iter().collect::<String>())
        } else {
            chars.iter().collect()
        }
    }
}

struct PendingStartupDocument {
    document: super::BrowserDocument,
    context_id: crate::window::WindowId,
    attached: bool,
}

impl Drop for PendingStartupDocument {
    fn drop(&mut self) {
        if !self.attached {
            crate::window::close(self.context_id);
        }
    }
}

enum StartupAction {
    Navigate {
        url: String,
        prepared: crate::browser_view::PreparedBrowserNavigation,
    },
    Attach(PendingStartupDocument),
    Command(super::BrowserCommand),
}

struct FontPreparationWake {
    sender: mpsc::Sender<()>,
    wake: Arc<dyn Fn() + Send + Sync>,
    _profile: crate::profile::Span,
}

impl Drop for FontPreparationWake {
    fn drop(&mut self) {
        // Also wakes on worker panic or spawn failure; readiness is checked separately.
        let _ = self.sender.send(());
        (self.wake)();
    }
}

struct PendingBrowserStartup {
    actions: std::collections::VecDeque<StartupAction>,
    font_completion: Option<mpsc::Receiver<()>>,
    font_retry: Option<std::time::Instant>,
    fonts_ready: bool,
}

impl PendingBrowserStartup {
    fn new(proxy: &EventLoopProxy<()>) -> Self {
        let mut pending = Self {
            actions: std::collections::VecDeque::new(),
            font_completion: None,
            font_retry: None,
            fonts_ready: webcanvas::fonts::system_fonts_ready(),
        };
        if !pending.fonts_ready {
            pending.prepare_fonts(proxy);
        }
        pending
    }

    fn prepare_fonts(&mut self, proxy: &EventLoopProxy<()>) {
        let (sender, receiver) = mpsc::channel();
        let proxy = proxy.clone();
        let completion = FontPreparationWake {
            sender,
            wake: Arc::new(move || { let _ = proxy.send_event(()); }),
            _profile: crate::profile::span(crate::profile::Phase::FontSystemPrepare),
        };
        self.font_completion = Some(receiver);
        self.font_retry = None;
        if let Err(error) = webcanvas::fonts::prewarm_system_fonts(move || drop(completion)) {
            eprintln!("System font preparation could not start: {error}");
            self.font_completion = None;
            self.font_retry = Some(std::time::Instant::now() + std::time::Duration::from_millis(100));
        }
    }

    fn poll_fonts(&mut self, proxy: &EventLoopProxy<()>) -> bool {
        if self.consume_font_completion(webcanvas::fonts::system_fonts_ready()) {
            return true;
        }
        if self.font_retry.is_some_and(|deadline| deadline <= std::time::Instant::now()) {
            if webcanvas::fonts::system_fonts_ready() {
                self.fonts_ready = true;
                return true;
            }
            self.prepare_fonts(proxy);
        }
        false
    }

    fn consume_font_completion(&mut self, baseline_ready: bool) -> bool {
        if self.fonts_ready {
            return true;
        }
        if let Some(receiver) = self.font_completion.as_ref() {
            match receiver.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return false,
                _ => {
                    self.font_completion = None;
                    self.fonts_ready = baseline_ready;
                    if self.fonts_ready {
                        return true;
                    }
                    eprintln!("System font preparation ended before publication; retrying");
                    self.font_retry = Some(std::time::Instant::now() + std::time::Duration::from_millis(100));
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    fn waiting(receiver: mpsc::Receiver<()>) -> PendingBrowserStartup {
        PendingBrowserStartup {
            actions: std::collections::VecDeque::new(),
            font_completion: Some(receiver),
            font_retry: None,
            fonts_ready: false,
        }
    }

    #[test]
    fn background_font_completion_does_not_wait_or_consume_partial_publication() {
        let (sender, receiver) = mpsc::channel();
        let mut pending = waiting(receiver);
        assert!(!pending.consume_font_completion(true));
        assert!(pending.font_completion.is_some());
        sender.send(()).unwrap();
        assert!(pending.consume_font_completion(true));
        assert!(pending.font_completion.is_none());
        assert!(pending.fonts_ready);
    }

    #[test]
    fn startup_font_failure_schedules_retry_without_synchronous_discovery() {
        let (sender, receiver) = mpsc::channel();
        let mut pending = waiting(receiver);
        drop(sender);
        let before = std::time::Instant::now();
        assert!(!pending.consume_font_completion(false));
        assert!(pending.font_completion.is_none());
        assert!(pending.font_retry.unwrap() >= before + std::time::Duration::from_millis(100));
        assert!(!pending.fonts_ready);
    }

    #[test]
    fn startup_font_completion_wakes_even_when_callback_is_abandoned() {
        let (sender, receiver) = mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        let completion = FontPreparationWake {
            sender,
            wake: Arc::new(move || { count.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }),
            _profile: crate::profile::span(crate::profile::Phase::FontSystemPrepare),
        };
        drop(completion);
        assert_eq!(receiver.try_recv(), Ok(()));
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn startup_abandoned_attachment_closes_context_without_changing_live_document() {
        let document = super::super::BrowserDocument::new(crate::parse_html("<p id='live'>Before</p>"));
        let id = crate::dom::registry::register_document(document.clone());
        let context_id = crate::window::adopt(id, "");
        let pending = PendingStartupDocument { document: document.clone(), context_id, attached: false };
        let node = document.read().get_element_by_id("live").unwrap();
        document.write().set_text_content(node, "After");
        drop(pending);
        assert!(crate::window::closed(context_id));
        assert_eq!(document.read().text_content(node), "After");
    }

    #[test]
    fn startup_attached_context_survives_guard_drop() {
        let document = super::super::BrowserDocument::new(crate::parse_html("<p>Live</p>"));
        let id = crate::dom::registry::register_document(document.clone());
        let context_id = crate::window::adopt(id, "");
        drop(PendingStartupDocument { document, context_id, attached: true });
        assert!(!crate::window::closed(context_id));
        crate::window::close(context_id);
    }
}

// ─── Chrome click regions ─────────────────────────────────────────────────────

#[derive(Debug)]
enum ChromeHit {
    None,
    Back,
    Forward,
    Reload,
    UrlBar,
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Menu,
    Minimize,
    Maximize,
    CloseWindow,
}

// ─── App ──────────────────────────────────────────────────────────────────────

struct RetainedWindowBase {
    page: Arc<Pixmap>,
    frame: Arc<Pixmap>,
    chrome_epoch: u64,
    scale: f32,
    chrome_px: u32,
}

impl RetainedWindowBase {
    fn update(
        cache: &mut Option<Self>,
        page: Arc<Pixmap>,
        frame: &Pixmap,
        chrome_epoch: u64,
        scale: f32,
        chrome_px: u32,
    ) -> Option<Arc<Pixmap>> {
        if let Some(old) = cache.as_ref().filter(|old| {
            Arc::ptr_eq(&old.page, &page)
                && old.chrome_epoch == chrome_epoch
                && old.scale == scale
                && old.chrome_px == chrome_px
                && old.frame.width() == frame.width()
                && old.frame.height() == frame.height()
        }) {
            return Some(old.frame.clone());
        }
        // The page Arc shares the renderer's existing bounded prefix cache.
        if frame.data().len() > crate::gpu::MAX_PICTURE_BYTES {
            *cache = None;
            return None;
        }
        let mut image = Pixmap::new(frame.width(), frame.height())?;
        image.data_mut().copy_from_slice(frame.data());
        let image = Arc::new(image);
        *cache = Some(Self { page, frame: image.clone(), chrome_epoch, scale, chrome_px });
        Some(image)
    }
}

#[cfg(test)]
mod retained_window_base_tests {
    use super::*;

    #[test]
    fn immutable_window_base_reuses_identity_only_for_unchanged_page_and_chrome() {
        let mut cache = None;
        let page = Arc::new(Pixmap::new(8, 6).unwrap());
        let mut frame = Pixmap::new(8, 8).unwrap();
        frame.fill(tiny_skia::Color::WHITE);
        let first = RetainedWindowBase::update(&mut cache, page.clone(), &frame, 1, 1.0, 2).unwrap();
        let same = RetainedWindowBase::update(&mut cache, page.clone(), &frame, 1, 1.0, 2).unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        frame.fill(tiny_skia::Color::BLACK);
        let chrome = RetainedWindowBase::update(&mut cache, page.clone(), &frame, 2, 1.0, 2).unwrap();
        assert!(!Arc::ptr_eq(&same, &chrome));
        assert_eq!(chrome.data(), frame.data());
        let replaced = RetainedWindowBase::update(&mut cache, Arc::new((*page).clone()), &frame, 2, 1.0, 2).unwrap();
        assert!(!Arc::ptr_eq(&chrome, &replaced));
        let scale = RetainedWindowBase::update(&mut cache, page.clone(), &frame, 2, 2.0, 2).unwrap();
        assert!(!Arc::ptr_eq(&replaced, &scale));
        let offset = RetainedWindowBase::update(&mut cache, page.clone(), &frame, 2, 2.0, 1).unwrap();
        assert!(!Arc::ptr_eq(&scale, &offset));
        let resized = Pixmap::new(10, 8).unwrap();
        let size = RetainedWindowBase::update(&mut cache, page, &resized, 2, 2.0, 1).unwrap();
        assert!(!Arc::ptr_eq(&offset, &size));
        assert_eq!(size.width(), 10);
    }
}

fn sample_chrome_pixels(
    current: &mut Option<Pixmap>,
    scratch: &mut Option<Pixmap>,
    width: u32,
    height: u32,
    render: impl FnOnce(&mut Pixmap),
) -> Option<bool> {
    if scratch.as_ref().is_none_or(|pixels|
        pixels.width() != width || pixels.height() != height)
    {
        *scratch = Pixmap::new(width, height);
    }
    let candidate = scratch.as_mut()?;
    candidate.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
    render(candidate);
    let changed = current.as_ref().is_none_or(|pixels|
        pixels.width() != width || pixels.height() != height
            || pixels.data() != candidate.data());
    if changed {
        std::mem::swap(current, scratch);
    }
    Some(changed)
}

#[cfg(test)]
mod chrome_idle_pixel_tests {
    use super::*;

    fn assert_chrome_pixel_bytes(actual: &[u8], expected: &[u8], width: u32, context: &str) {
        assert_eq!(actual.len(), expected.len(), "{context}");
        if actual == expected { return; }
        let mut count = 0;
        let mut bounds = (u32::MAX, u32::MAX, 0, 0);
        let mut first = Vec::new();
        for (index, (actual, expected)) in actual.chunks_exact(4)
            .zip(expected.chunks_exact(4)).enumerate()
        {
            if actual == expected { continue; }
            let (x, y) = (index as u32 % width, index as u32 / width);
            count += 1;
            bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
            if first.len() < 3 {
                first.push((x, y, actual.to_vec(), expected.to_vec()));
            }
        }
        panic!("{context}: different_pixels={count} bounds={bounds:?} first={first:?}");
    }

    #[test]
    fn chrome_idle_pixels_identical_samples_retain_storage_and_changed_samples_publish() {
        let mut current = None;
        let mut scratch = None;
        let paint = |pixels: &mut Pixmap| pixels.fill(tiny_skia::Color::WHITE);
        assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, 32, 16, paint), Some(true));
        let original = current.as_ref().unwrap().data().as_ptr();
        for _ in 0..20 {
            assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, 32, 16, paint), Some(false));
            assert_eq!(current.as_ref().unwrap().data().as_ptr(), original);
        }
        let scratch_storage = scratch.as_ref().unwrap().data().as_ptr();
        assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, 32, 16,
            |pixels| pixels.data_mut()[0] = 27), Some(true));
        assert_eq!(current.as_ref().unwrap().data().as_ptr(), scratch_storage);
        assert_eq!(scratch.as_ref().unwrap().data().as_ptr(), original);
        assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, 32, 16,
            |pixels| pixels.data_mut()[0] = 27), Some(false));
    }

    #[test]
    fn chrome_idle_pixels_resize_and_allocation_failure_keep_canonical_fallback() {
        let mut current = None;
        let mut scratch = None;
        let paint = |pixels: &mut Pixmap| pixels.fill(tiny_skia::Color::WHITE);
        for (width, height) in [(32, 16), (64, 32), (48, 20)] {
            assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, width, height, paint), Some(true));
            assert_eq!((current.as_ref().unwrap().width(), current.as_ref().unwrap().height()),
                (width, height));
            assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, width, height, paint), Some(false));
        }
        let before = current.as_ref().unwrap().clone();
        assert_eq!(sample_chrome_pixels(&mut current, &mut scratch, 0, 20,
            |_| panic!("failed allocation must not render")), None);
        assert_eq!(current.as_ref().unwrap().data(), before.data());
    }

    #[test]
    fn chrome_idle_pixels_svg_samples_match_canonical_raster_at_each_dpr() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut current = None;
                let mut scratch = None;
                let mut renderer = Renderer::new();
                renderer.use_tiles = tiled;
                let width = (128.0 * scale) as u32;
                let height = (48.0 * scale) as u32;
                let mut previous: Option<Vec<u8>> = None;
                let mut changes = 0;
                for (step, opacity) in ["0.5", "0.5", "0.75", "0.75", "0.2", "0.2"]
                    .into_iter().enumerate()
                {
                    let html = format!("<style>body{{margin:0}}svg{{width:32px;height:32px}}</style>\
                        <svg viewBox='0 0 32 32'><rect x='2' y='2' width='28' height='28' \
                        fill='#40b68c' opacity='{opacity}'/></svg>");
                    let mut doc = parse_html_with_hooks(&html, "about:chrome-pixels", |_, _| {});
                    doc.device_pixel_ratio = scale;
                    renderer.set_scale(scale);
                    {
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 48.0;
                        engine.layout(&mut doc, 128.0);
                    }
                    assert_eq!(doc.viewport_h, 48.0, "every sample must use the same geometry viewport");
                    renderer.invalidate_display_list();
                    let mut canonical_renderer = Renderer::new();
                    canonical_renderer.use_tiles = tiled;
                    let mut canonical_doc = doc.clone_for_geometry();
                    let mut canonical = Pixmap::new(width, height).unwrap();
                    canonical.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
                    canonical_renderer.render(&mut canonical_doc, &mut canonical, scale);
                    let context = format!("DPR={scale} tiled={tiled} step={step} opacity={opacity} \
                        viewport=({}, {}) root={:?} scroll=({}, {})",
                        doc.viewport_w, doc.viewport_h, doc.root.layout.border_rect,
                        doc.scroll_x, doc.scroll_y);
                    let retained_source = canonical_doc.clone_for_geometry();
                    let mut repeated = Pixmap::new(width, height).unwrap();
                    repeated.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
                    canonical_renderer.render(&mut canonical_doc, &mut repeated, scale);
                    assert_chrome_pixel_bytes(repeated.data(), canonical.data(), width,
                        &format!("same retained document/renderer: {context}"));
                    let mut fresh_renderer = Renderer::new();
                    fresh_renderer.use_tiles = tiled;
                    let mut retained_source = retained_source;
                    repeated.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
                    fresh_renderer.render(&mut retained_source, &mut repeated, scale);
                    assert_chrome_pixel_bytes(repeated.data(), canonical.data(), width,
                        &format!("same retained document/fresh renderer: {context}"));
                    let expected_changed = previous.as_deref() != Some(canonical.data());
                    let changed = sample_chrome_pixels(&mut current, &mut scratch, width, height,
                        |pixels| renderer.render(&mut doc, pixels, scale));
                    assert_eq!(changed, Some(expected_changed), "{context}");
                    assert_chrome_pixel_bytes(current.as_ref().unwrap().data(), canonical.data(), width,
                        &format!("sample versus canonical: {context}"));
                    if step % 2 == 1 {
                        assert_chrome_pixel_bytes(canonical.data(), previous.as_deref().unwrap(), width,
                            &format!("recreated repeated document: {context}"));
                    }
                    assert_eq!(expected_changed, step % 2 == 0,
                        "canonical repeated sample must be identical: DPR={scale} tiled={tiled} step={step} opacity={opacity}");
                    changes += usize::from(changed == Some(true));
                    previous = Some(canonical.data().to_vec());
                }
                assert_eq!(changes, 3, "identical samples must not request another page draw");
            }
        }
    }
}

struct BrowserApp {
    browser_window_id: u64,
    window_options: BrowserOptions,
    new_window_requested: bool,
    window: Option<Arc<Window>>,
    platform: Option<Platform>,

    chrome_renderer: Option<Renderer>,
    chrome_settings: super::BrowserChrome,
    chrome_appearance: chrome::Appearance,
    settings_tx: mpsc::Sender<settings::Change>,
    settings_rx: mpsc::Receiver<settings::Change>,
    settings_previous_url: String,
    appearance_changed: bool,
    page_glow_color: Option<crate::types::Color>,
    last_color_mode: crate::css::ColorSchemePreference,
    chrome_height: f32,
    window_title: String,
    window_icon: Option<super::BrowserIcon>,
    tab_icon: Option<super::BrowserIcon>,
    applied_window_icon: Option<super::BrowserIcon>,
    loading_options: crate::PageLoadOptions,
    chrome_pixmap: Option<Pixmap>,
    chrome_sample_pixmap: Option<Pixmap>,
    chrome_pixmap_dirty: bool,
    pending_window_resize: bool,
    chrome_paint_epoch: u64,
    retained_window_base: Option<RetainedWindowBase>,
    prepared_frame_pending: Option<std::time::Instant>,

    tabs: Vec<Tab>,
    active: usize,
    pending_startup: Option<PendingBrowserStartup>,
    system_font_preparation: Option<PendingBrowserStartup>,

    chrome_doc: Option<Document>,
    chrome_menu: Option<chrome::BrowserMenu>,
    chrome_menu_pressed: Option<chrome::MenuAction>,
    chrome_menu_pointer_capture: bool,

    // URL bar state
    url_text: String,
    url_focused: bool,
    visited_history: history::History,
    history_revision: u64,
    last_history_record: Option<(String,String)>,
    address_suggestions: Option<address_suggestions::Suggestions>,
    suggestion_pressed: Option<usize>,
    suggestion_pointer_capture: bool,
    address_pointer_capture: bool,
    address_select_all_click: bool,
    address_selection_anchor: Option<usize>,
    address_last_click: Option<(std::time::Instant, (f32, f32))>,
    link_preview: Option<super::link_preview::LinkPreview>,
    /// The shown hover tooltip, and the text waiting out its delay.
    tooltip: Option<super::tooltip::Tooltip>,
    tooltip_pending: Option<(String, std::time::Instant)>,

    mouse_pos: (f32, f32),
    mouse_physical: (f32, f32),
    width: f32,
    height: f32,
    initial_width: f32,
    initial_height: f32,

    /// Platform cursors made from CSS `cursor` images, most recent last,
    /// keyed by pixel buffer, size and hotspot (at most `CUSTOM_CURSOR_CACHE`).
    custom_cursors: std::collections::VecDeque<((usize, u32, u32, (u32, u32), u32), winit::window::CustomCursor)>,

    // Inspector state
    inspect_mode: bool,
    inspect_node: u32,
    inspect_panel_pct: f32,  // panel WIDTH as fraction of window (0.3 = 30%)
    inspect_dragging: bool,  // true while dragging the vertical splitter
    inspect_tab: u8,         // 0=Styles, 1=Computed, 2=Box Model
    inspect_close_pressed: bool,
    inspect_dom_split: f32,  // fraction of panel height for DOM tree (top), rest for tabs (bottom)
    inspector_panel: Option<InspectorPanel>,

    proxy: EventLoopProxy<()>,
    initial_url: Option<String>,
    new_tab_url: String,
    cache_dir: Option<String>, // Some("snapshot_cache") when --cached
    no_images: bool,

    // Remote debug server (--debug-port)
    debug_cmd_rx: Option<mpsc::Receiver<QueuedDebugCommand>>,
    chrome_port: u16,
    chrome_process: Option<std::process::Child>,
    last_memory_trace: Option<std::time::Instant>,
    last_profile_trace: Option<std::time::Instant>,
    profile_navigation_started: bool,
    native_video_composition: Option<NativeVideoComposition>,
    native_video_opacity: Option<(Arc<Vec<u8>>, bool)>,
    commands: Option<mpsc::Receiver<super::BrowserCommand>>,
    downloads: super::newdownloads::Downloads,
    close_requested: bool,
    modifiers: ModifiersState,
    pressed_modifiers: u8,
    guest: Option<Box<dyn super::BrowserGuest>>,
}

fn dispatch_debug_queue(
    commands: Vec<QueuedDebugCommand>,
    mut handle: impl FnMut(Option<std::time::Instant>, &str) -> String,
) -> bool {
    let mut redraw = false;
    for (queued_at, line, reply) in commands {
        let cmd = dbg_json_str(&line, "cmd").unwrap_or_default();
        let response = handle(queued_at, &line);
        redraw |= debug_result_requests_redraw(&cmd, &response);
        let _ = reply.send(response);
    }
    redraw
}

#[cfg(test)]
#[test]
fn debug_queue_unchanged_pointer_and_scroll_do_not_request_redraw() {
    for changed in [false, true] {
        let (tx, rx) = mpsc::channel();
        let mut replies = Vec::new();
        for cmd in ["hover", "scroll", "scroll-request"] {
            let (reply_tx, reply_rx) = mpsc::channel();
            tx.send((None, format!(r#"{{"cmd":"{cmd}"}}"#), reply_tx))
                .unwrap();
            replies.push(reply_rx);
        }
        let commands = rx.try_iter().collect();
        let redraw = dispatch_debug_queue(commands, |_, _| {
            format!(r#"{{"ok":true,"changed":{changed}}}"#)
        });
        assert_eq!(redraw, changed);
        for reply in replies {
            assert!(reply.try_recv().unwrap().contains(r#""ok":true"#));
        }
    }
}

impl BrowserApp {
    fn new(proxy: EventLoopProxy<()>, options: &BrowserOptions) -> Self {
        let wake = proxy.clone();
        let path = if options.chrome.address_bar { options.history_path.clone() } else { None };
        let history = history::History::new(path, move || { let _ = wake.send_event(()); });
        Self::with_history(proxy, options, history)
    }

    fn with_history(proxy: EventLoopProxy<()>, options: &BrowserOptions, visited_history: history::History) -> Self {
        let chrome_height = chrome_height(options.chrome);
        let pending_startup = PendingBrowserStartup::new(&proxy);
        let mut loading_options = options.loading.clone();
        crate::browser_view::ensure_cookie_jar(&mut loading_options);
        let (settings_tx, settings_rx) = mpsc::channel();
        Self {
            browser_window_id: 0,
            window_options: options.clone(),
            new_window_requested: false,
            window: None,
            platform: None,
            chrome_renderer: None,
            chrome_settings: options.chrome,
            chrome_appearance: chrome::Appearance::default(),
            settings_tx, settings_rx,
            settings_previous_url: String::new(),
            appearance_changed: false,
            page_glow_color: None,
            last_color_mode: crate::css::ColorSchemePreference::Light,
            chrome_height,
            window_title: options.title.clone(),
            window_icon: options.window_icon.clone(),
            tab_icon: options.tab_icon.clone(),
            applied_window_icon: None,
            loading_options,
            chrome_pixmap: None,
            chrome_sample_pixmap: None,
            chrome_pixmap_dirty: true,
            pending_window_resize: false,
            chrome_paint_epoch: 0,
            retained_window_base: None,
            prepared_frame_pending: None,
            tabs: Vec::new(),
            active: 0,
            pending_startup: Some(pending_startup),
            system_font_preparation: None,
            chrome_doc: None,
            chrome_menu: None,
            chrome_menu_pressed: None,
            chrome_menu_pointer_capture: false,
            url_text: String::new(),
            url_focused: false,
            visited_history,
            history_revision: 0,
            last_history_record: None,
            address_suggestions: None,
            suggestion_pressed: None,
            suggestion_pointer_capture: false,
            address_pointer_capture: false,
            address_select_all_click: false,
            address_selection_anchor: None,
            address_last_click: None,
            link_preview: None,
            tooltip: None,
            tooltip_pending: None,
            mouse_pos: (0.0, 0.0),
            mouse_physical: (0.0, 0.0),
            width: 1280.0,
            height: 800.0,
            initial_width: 1280.0,
            initial_height: 800.0,
            custom_cursors: std::collections::VecDeque::new(),
            inspect_mode: false,
            inspect_node: 0,
            inspect_panel_pct: 0.0,
            inspect_dragging: false,
            inspect_tab: 0,
            inspect_close_pressed: false,
            inspect_dom_split: 0.5,
            inspector_panel: None,
            proxy,
            initial_url: None,
            new_tab_url: options.url_overrides.new_tab_url().to_string(),
            cache_dir: None,
            no_images: false,
            debug_cmd_rx: None,
            chrome_port: 0,
            chrome_process: None,
            last_memory_trace: None,
            last_profile_trace: None,
            profile_navigation_started: false,
            native_video_composition: None,
            native_video_opacity: None,
            commands: None,
            downloads: super::newdownloads::Downloads::new(),
            close_requested: false,
            modifiers: ModifiersState::empty(),
            pressed_modifiers: 0,
            guest: None,
        }
    }

    fn content_h(&self) -> f32 {
        self.page_viewport().1
    }
    fn page_width(&self) -> f32 {
        self.page_viewport().0
    }
    fn page_viewport(&self) -> (f32, f32) {
        logical_page_viewport(self.width, self.height, self.chrome_height,
            self.inspect_mode.then_some(self.inspect_panel_pct))
    }

    fn finish_pending_startup(&mut self) -> bool {
        if self.pending_startup.is_none() {
            self.refresh_background_fonts();
            return true;
        }
        if self.window.is_none() {
            return false;
        }
        let tab = Tab::new_streaming_fonts(
            self.proxy.clone(), self.page_width(), self.content_h(), self.loading_options.clone(),
        );
        if self.chrome_height > 0.0 || self.inspect_mode {
            self.chrome_renderer = Some(Renderer::new_streaming_fonts());
        }
        self.tabs.push(tab);
        self.tabs[self.active].view.set_inspect_mode(self.inspect_mode);
        let mut pending = self.pending_startup.take().unwrap();
        let mut requested_attachment = false;
        while let Some(action) = pending.actions.pop_front() {
            match action {
                StartupAction::Navigate { url, prepared } => self.navigate_ready(url, Some(prepared)),
                StartupAction::Attach(mut document) => {
                    requested_attachment = true;
                    document.attached = self.attach_ready_document(document.document.clone(), document.context_id);
                }
                StartupAction::Command(command) => { self.execute_command(command); }
            }
        if self.close_requested { return true; }
        }
        if requested_attachment && self.tabs[self.active].history.is_empty() {
            self.close_requested = true;
            return true;
        }
        if self.tabs[self.active].history.is_empty() {
            let url = self.initial_url.take().unwrap_or_else(|| self.new_tab_url.clone());
            self.navigate(url);
        } else {
            self.rebuild_chrome();
        }
        if let Some(guest) = self.guest.as_mut() { guest.context_ready(); }
        if self.guest.is_some() { self.tabs[self.active].view.relayout(); }
        self.system_font_preparation = Some(pending);
        self.refresh_background_fonts();
        if let Some(window) = &self.window { window.request_redraw(); }
        true
    }

    fn refresh_background_fonts(&mut self) {
        let Some(preparation) = self.system_font_preparation.as_mut() else { return; };
        if !preparation.poll_fonts(&self.proxy) { return; }
        self.system_font_preparation = None;
        let mut changed = false;
        for tab in &mut self.tabs {
            changed |= tab.view.refresh_system_fonts();
        }
        if let Some(renderer) = self.chrome_renderer.as_mut() {
            if renderer.refresh_system_fonts() {
                self.rebuild_chrome();
                changed = true;
            }
        }
        if changed {
            if let Some(window) = &self.window { window.request_redraw(); }
        }
    }

    fn attach_ready_document(&mut self, document: super::BrowserDocument, context_id: crate::window::WindowId) -> bool {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.page_icon.reset();
            tab.icon_needs_refresh = true;
        }
        if crate::window::closed(context_id) { return false; }
        crate::window::update_viewport(context_id, self.page_width() as f64, self.content_h() as f64);
        if let Some(platform) = self.platform.as_ref() {
            crate::window::set_device_pixel_ratio(context_id, platform.scale_factor() as f64);
        }
        let tab = &mut self.tabs[self.active];
        if let Some(previous) = tab.context_id.filter(|id| *id != context_id) {
            crate::window::close(previous);
        }
        tab.context_id = Some(context_id);
        tab.view.attach_document(document);
        tab.url = tab.view.url().to_string();
        tab.title = tab.view.title().to_string();
        tab.history = vec![tab.url.clone()];
        tab.history_ids = vec![tab.next_history_id];
        tab.next_history_id += 1;
        tab.hist_i = 0;
        tab.loading = false;
        self.url_text = tab.url.clone();
        true
    }

    fn start_view_navigation(&mut self, index: usize, url: String, entry_id: u64, restore: bool) {
        if index == self.active {
            self.inspect_node = 0;
            if let Some(panel) = self.inspector_panel.as_mut() { panel.document_changed(); }
        }
        self.last_history_record = None;
        self.link_preview = None;
        self.clear_tooltip();
        self.address_suggestions = None;
        self.tabs[index].page_icon.reset();
        self.tabs[index].icon_needs_refresh = true;
        if url == super::newdownloads::URL {
            self.attach_downloads_page(index);
            return;
        }
        if settings::is_url(&url) { self.attach_settings_page(index); return; }
        // The first page includes process startup; later pages get their own profile.
        if self.profile_navigation_started {
            crate::profile::reset();
        }
        self.profile_navigation_started = true;
        self.last_profile_trace = None;
        let page_w = self.page_width();
        let content_h = self.content_h();
        let cache_dir = self.cache_dir.clone();
        let load_images = !self.no_images;
        let tab = &mut self.tabs[index];
        tab.view.resize(page_w, content_h);
        tab.view.set_options(crate::PageLoadOptions {
            cache_dir,
            load_images,
            ..self.loading_options.clone()
        });
        tab.view.navigate_history(url, entry_id, restore);
    }

    // ── Navigation ────────────────────────────────────────────────────────────

    fn attach_downloads_page(&mut self, index: usize) {
        let scroll = self.tabs[index].view.document()
            .map(|doc| (doc.scroll_x, doc.scroll_y)).unwrap_or_default();
        let mut document = crate::parse_html(&self.downloads.html());
        document.base_url = super::newdownloads::URL.into();
        document.title = "Downloads".into();
        document.scroll_x = scroll.0;
        document.scroll_y = scroll.1;
        self.tabs[index].view.attach_document(super::BrowserDocument::new(document));
        self.tabs[index].title = "Downloads".into();
        self.tabs[index].loading = false;
    }

    fn refresh_downloads(&mut self) {
        if !self.downloads.poll() { return; }
        self.refresh_visible_downloads();
    }

    fn refresh_visible_downloads(&mut self) {
        if self.tabs[self.active].url != super::newdownloads::URL { return; }
        self.attach_downloads_page(self.active);
        if let Some(window) = &self.window { window.request_redraw(); }
    }

    fn start_download(&mut self, url: String, name: Option<String>, bytes: Option<Vec<u8>>) {
        self.downloads.start(url, name, bytes, self.loading_options.clone(), self.proxy.clone());
        self.refresh_visible_downloads();
    }

    fn save_as(&mut self) {
        let url = self.tabs[self.active].url.clone();
        if url.starts_with("about:") {
            let bytes = self.tabs[self.active].view.document()
                .map(|doc| crate::html::serialize_html(&doc).into_bytes());
            if let Some(bytes) = bytes {
                self.start_download(url, Some("page.html".into()), Some(bytes));
            }
        } else {
            self.start_download(url, None, None);
        }
    }

    fn show_downloads(&mut self) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.url == super::newdownloads::URL) {
            self.switch_tab(index);
        } else {
            if self.chrome_settings.tabs {
                self.tabs.push(Tab::new(self.proxy.clone()));
                self.active = self.tabs.len() - 1;
            }
            self.navigate(super::newdownloads::URL.into());
        }
    }

    fn navigate(&mut self, url: String) {
        let url = normalize_url(url);
        if self.pending_startup.is_some() {
            let proxy = self.proxy.clone();
            let prepared = crate::browser_view::prepare_browser_navigation(
                url.clone(), self.loading_options.clone(),
                Some(Arc::new(move || { let _ = proxy.send_event(()); })),
            );
            self.url_text = url.clone();
            self.pending_startup.as_mut().unwrap().actions.push_back(StartupAction::Navigate { url, prepared });
            return;
        }
        self.navigate_ready(url, None);
    }

    fn navigate_ready(&mut self, url: String, prepared: Option<crate::browser_view::PreparedBrowserNavigation>) {
        let tab = &mut self.tabs[self.active];
        tab.page_icon.reset();
        tab.icon_needs_refresh = true;
        if !tab.history.is_empty() {
            tab.history.truncate(tab.hist_i + 1);
            tab.history_ids.truncate(tab.hist_i + 1);
        }
        tab.history.push(url.clone());
        let entry_id = tab.next_history_id;
        tab.next_history_id = tab.next_history_id.wrapping_add(1);
        tab.history_ids.push(entry_id);
        tab.hist_i = tab.history.len() - 1;
        tab.url = url.clone();
        tab.title = "Loading…".into();
        tab.loading = true;
        self.url_text = url.clone();
        self.url_focused = false;
        if url == super::newdownloads::URL {
            self.attach_downloads_page(self.active);
        } else if settings::is_url(&url) {
            self.attach_settings_page(self.active);
        } else if let Some(prepared) = prepared {
            self.tabs[self.active].view.adopt_prepared_navigation(prepared, Some(entry_id));
            self.profile_navigation_started = true;
        } else {
            self.start_view_navigation(self.active, url, entry_id, false);
        }
        self.rebuild_chrome();
    }

    fn go_back(&mut self) {
        let tab = &mut self.tabs[self.active];
        if !tab.can_back() {
            return;
        }
        tab.hist_i -= 1;
        let url = tab.history[tab.hist_i].clone();
        let entry_id = tab.history_ids[tab.hist_i];
        tab.url = url.clone();
        tab.loading = true;
        self.url_text = url.clone();
        self.rebuild_chrome();
        self.start_view_navigation(self.active, url, entry_id, true);
    }

    fn go_forward(&mut self) {
        let tab = &mut self.tabs[self.active];
        if !tab.can_forward() {
            return;
        }
        tab.hist_i += 1;
        let url = tab.history[tab.hist_i].clone();
        let entry_id = tab.history_ids[tab.hist_i];
        tab.url = url.clone();
        tab.loading = true;
        self.url_text = url.clone();
        self.rebuild_chrome();
        self.start_view_navigation(self.active, url, entry_id, true);
    }

    fn reload(&mut self) {
        let url = self.tabs[self.active].url.clone();
        if url.is_empty() {
            return;
        }
        let Some(&entry_id) = self.tabs[self.active]
            .history_ids
            .get(self.tabs[self.active].hist_i)
        else {
            self.navigate(url);
            return;
        };
        self.tabs[self.active].loading = true;
        self.rebuild_chrome();
        self.start_view_navigation(self.active, url, entry_id, false);
    }

    fn new_tab(&mut self) {
        self.tabs.push(Tab::new(self.proxy.clone()));
        self.active = self.tabs.len() - 1;
        self.navigate(self.new_tab_url.clone());
        self.focus_address();
    }

    fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.active = i;
        self.inspect_node = 0;
        if let Some(panel) = self.inspector_panel.as_mut() { panel.document_changed(); }
        self.tabs[i].view.set_inspect_mode_deferred(self.inspect_mode);
        self.link_preview = None;
        self.clear_tooltip();
        self.address_suggestions = None;
        self.refresh_visible_downloads();
        self.url_text = self.tabs[i].url.clone();
        self.url_focused = false;
        self.tabs[self.active].view.invalidate_display();
        self.rebuild_chrome();
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            self.tabs[0] = Tab::new(self.proxy.clone());
            self.navigate(self.new_tab_url.clone());
            return;
        }
        let active_closed = i == self.active;
        self.tabs.remove(i);
        if i < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.url_text = self.tabs[self.active].url.clone();
        self.url_focused = false;
        if active_closed {
            self.inspect_node = 0;
            if let Some(panel) = self.inspector_panel.as_mut() { panel.document_changed(); }
            self.tabs[self.active].view.set_inspect_mode_deferred(self.inspect_mode);
        }
        self.refresh_visible_downloads();
        self.tabs[self.active].view.invalidate_display();
        self.rebuild_chrome();
    }

    fn relayout_active(&mut self) {
        let ch = self.content_h();
        let page_w = self.page_width();
        if let Some(context) = self.tabs.get(self.active).and_then(|tab| tab.context_id) {
            crate::window::update_viewport(context, page_w as f64, ch as f64);
            if let Some(platform) = self.platform.as_ref() {
                crate::window::set_device_pixel_ratio(context, platform.scale_factor() as f64);
            }
        }
        // resize() already lays out a changed viewport and wakes the view.
        if let Some(tab) = self.tabs.get_mut(self.active) { tab.view.resize(page_w, ch); }
    }

    fn commit_window_resize(&mut self) {
        if self.pending_startup.is_some()
            || self.tabs.get(self.active).is_some_and(|tab| tab.view.scroll_presentation_pending())
            || !std::mem::take(&mut self.pending_window_resize)
        {
            return;
        }
        // Native resize bursts share one commitment of the latest shell size.
        let _profile = crate::profile::span(crate::profile::Phase::BrowserResizeCommit);
        self.rebuild_chrome();
        self.relayout_active();
    }

    // ── Chrome ────────────────────────────────────────────────────────────────

    fn sync_window_icon(&mut self) {
        let Some(window) = &self.window else { return; };
        let desired = self.window_icon.as_ref().or_else(||
            self.tabs.get(self.active).and_then(|tab| tab.icon(self.tab_icon.as_ref())));
        let unchanged = match (&self.applied_window_icon, desired) {
            (None, None) => true,
            (Some(previous), Some(next)) => previous.width() == next.width()
                && previous.height() == next.height() && Arc::ptr_eq(previous.pixels(), next.pixels()),
            _ => false,
        };
        if unchanged { return; }
        let native = desired.and_then(|icon|
            winit::window::Icon::from_rgba(icon.pixels().as_ref().clone(), icon.width(), icon.height()).ok());
        window.set_window_icon(native);
        self.applied_window_icon = desired.cloned();
    }

    fn icon_for_tab(&self, tab: &Tab) -> Option<super::BrowserIcon> {
        tab.icon_override.as_ref().or_else(|| tab.page_icon.icon()).cloned()
            .or_else(|| self.visited_history.icon(&tab.url))
            .or_else(|| self.tab_icon.clone())
    }

    fn rebuild_chrome(&mut self) {
        self.sync_window_icon();
        if self.pending_startup.is_some() { return; }
        if self.chrome_height == 0.0 {
            self.chrome_doc = None;
            self.chrome_pixmap = None;
            return;
        }
        let html = self.chrome_html();
        let selection = self.chrome_doc.as_ref().and_then(|doc| {
            let id = doc.query_selector("#url-input")?;
            Some((doc.selection_start(id)?, doc.selection_end(id)?))
        });
        let mut doc = parse_html_with_hooks(&html, "", |_, _| {});
        if let Some(icon) = self.icon_for_tab(&self.tabs[self.active])
            && let Some(id) = doc.get_element_by_id("address-icon")
            && let Some(node) = doc.find_webcore_mut(id) {
            crate::images::set_decoded_image_on_node(node, crate::html::DecodedImage::Raster(
                icon.paint_pixels().clone(), icon.width(), icon.height()));
        }
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(icon) = self.icon_for_tab(tab)
                && let Some(id) = doc.get_element_by_id(&format!("tab-icon-{index}"))
                && let Some(node) = doc.find_webcore_mut(id)
            {
                crate::images::set_decoded_image_on_node(node, crate::html::DecodedImage::Raster(
                    icon.paint_pixels().clone(), icon.width(), icon.height()));
            }
        }
        if self.url_focused {
            if let Some(id) = doc.query_selector("#url-input") {
                doc.focus(id);
                if let Some((start, end)) = selection {
                    doc.set_selection_range(id, start, end, None);
                }
            }
        }
        let w = self.width;
        let eng = self
            .chrome_renderer
            .get_or_insert_with(Renderer::new_streaming_fonts)
            .layout_engine();
        eng.viewport_h = self.chrome_height;
        eng.layout(&mut doc, w);
        self.chrome_renderer
            .as_mut()
            .expect("chrome renderer")
            .acknowledge_system_font_reflow();
        self.chrome_renderer
            .as_mut()
            .expect("chrome renderer")
            .invalidate_display_list();
        self.chrome_doc = Some(doc);
        self.chrome_pixmap_dirty = true;
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn chrome_html(&self) -> String {
        let chrome_height = self.chrome_height;
        let tabs_display = if self.chrome_settings.tabs {
            "flex"
        } else {
            "none"
        };
        let nav_display =
            if self.chrome_settings.address_bar || self.chrome_settings.navigation_buttons {
                "flex"
            } else {
                "none"
            };
        let address_display = if self.chrome_settings.address_bar {
            "flex"
        } else {
            "none"
        };
        let buttons_display = if self.chrome_settings.navigation_buttons {
            "flex"
        } else {
            "none"
        };
        let n = self.tabs.len();
        // Give tabs a fair share, capped at max, but reserve space for new-tab button
        let tab_inset = if cfg!(target_os = "macos") { 84.0 } else { 8.0 };
        let window_controls = if cfg!(target_os = "macos") { "" } else {
            "<div id='window-controls'><div class='window-btn' id='window-min' title='Minimize'>−</div><div class='window-btn' id='window-max' title='Maximize'>□</div><div class='window-btn' id='window-close' title='Close window'>×</div></div>"
        };
        let brand = chrome::brand(self.chrome_appearance.motion);
        let appearance_css = self.chrome_appearance.css(self.system_dark(), self.page_glow_color);
        let avail = self.width - tab_inset - if cfg!(target_os = "macos") { 40.0 } else { 140.0 };
        let tab_w = (avail / n as f32).min(TAB_MAX_W).max(TAB_MIN_W);

        let mut tabs_html = String::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = i == self.active;
            let cls = if active { "tab active" } else { "tab" };
            let x_cls = if active { "tab-x ax" } else { "tab-x" };
            let title = escape_html(&tab.short_title());
            let fav_bg = domain_color(&tab.url);
            let fav_ch = domain_letter(&tab.url);
            let favicon = if self.icon_for_tab(tab).is_some() {
                format!(r#"<img class="fav" id="tab-icon-{i}" width="15" height="15" style="object-fit:contain">"#)
            } else {
                format!(r#"<div class="fav" style="background:{fav_bg}">{fav_ch}</div>"#)
            };
            let spinner = if tab.loading { "↻ " } else { "" };
            tabs_html.push_str(&format!(
                r#"<div class="{cls}" id="tab-{i}" style="max-width:{tab_w:.0}px;min-width:{TAB_MIN_W}px">{favicon}<span class="tab-t">{spinner}{title}</span><span class="{x_cls}" id="tab-x-{i}">&#215;</span></div>"#
            ));
        }

        let tab = &self.tabs[self.active];
        let sec = if tab.url.starts_with("https://") {
            "<span class='lock' title='Secure connection'>&#9675;</span>"
        } else if tab.url.starts_with("http://") {
            "<span class='warn'>&#9888;</span>"
        } else {
            ""
        };
        let url_txt = if self.url_focused {
            escape_html(&self.url_text)
        } else {
            let address = pretty_url(&tab.url);
            if tab.title.is_empty() || tab.title == tab.url { address }
            else { format!("{address} ({})", escape_html(&tab.title)) }
        };
        let address_icon = if self.icon_for_tab(tab).is_some() {
            "<img id='address-icon' width='16' height='16' style='width:16px;height:16px;object-fit:contain;flex-shrink:0'>".to_string()
        } else {
            format!("<span class='fav' style='background:{}'>{}</span>", domain_color(&tab.url), domain_letter(&tab.url))
        };
        let url_cls = if self.url_focused {
            "urlbar focused"
        } else {
            "urlbar"
        };
        let bd = if tab.can_back() { "btn" } else { "btn dis" };
        let fd = if tab.can_forward() { "btn" } else { "btn dis" };

        format!(
            r#"<!DOCTYPE html><html><head><style>
*{{box-sizing:border-box;margin:0;padding:0}}
body{{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;
      background:#f2f4f6;display:flex;flex-direction:column;height:{chrome_height}px;overflow:hidden}}
#tab-bar{{display:{tabs_display};align-items:center;height:36px;background:#e9edf1;
          padding:0 8px 0 {tab_inset}px;gap:4px;overflow:hidden;flex-shrink:0}}
#tabs-strip{{display:flex;align-items:center;gap:4px;min-width:0;overflow-x:auto;overflow-y:hidden;scrollbar-width:none}}
.tab{{display:flex;align-items:center;height:30px;padding:0 10px;
      border-radius:7px;background:transparent;color:#63707d;
      font-size:12px;cursor:pointer;gap:6px;flex-shrink:0;
      border:1px solid transparent;overflow:hidden}}
.tab:hover{{background:#e0e5ea}}.tab.active{{background:#fff;color:#25313e;border-color:#d7dde3}}
.fav{{width:15px;height:15px;border-radius:4px;flex-shrink:0;
      font-size:9px;font-weight:800;color:#fff;
      display:flex;align-items:center;justify-content:center}}
.tab-t{{flex:1;overflow:hidden;white-space:nowrap;min-width:0}}
.tab-x{{color:transparent;font-size:13px;width:18px;height:18px;flex-shrink:0;
        border-radius:4px;display:flex;align-items:center;justify-content:center}}
.tab:hover .tab-x,.ax{{color:#687583}}.tab-x:hover{{background:#e3e8ed;color:#202a35}}
#btn-new-tab{{width:28px;height:28px;border-radius:6px;color:#63707d;font-size:20px;
              display:flex;align-items:center;justify-content:center;cursor:pointer;
              flex-shrink:0;margin-left:2px}}
#nav-bar{{display:{nav_display};align-items:center;height:44px;background:#f2f4f6;padding:0 10px;gap:4px;
          border-bottom:1px solid #dce1e6;flex-shrink:0}}
.btn{{width:30px;height:30px;border-radius:6px;color:#4b5968;font-size:18px;
      display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0}}
.btn:hover,#btn-new-tab:hover,#ext-btn:hover{{background:#e0e6eb}}
.dis,.dis:hover{{color:#b0bac4;cursor:default;background:transparent}}
.urlbar{{flex:1;height:32px;background:#fff;border:1px solid #d5dde4;
         border-radius:7px;color:#25313e;font-size:13px;padding:0 12px;
         display:flex;align-items:center;overflow:hidden;cursor:text;margin:0 8px;gap:6px}}
.urlbar.focused{{border-color:#138b88;background:#fff;box-shadow:0 0 0 2px #138b8820}}
.lock{{color:#16867d;font-size:16px;flex-shrink:0}}
.warn{{color:#9a7733;font-size:11px;flex-shrink:0}}
.url-t{{flex:1;min-width:0;width:100%;height:24px;border:0;padding:0;margin:0;background:transparent;
        font:inherit;color:#465462;outline:none;appearance:none;border-radius:0}}
.url-t:focus,.url-t:focus-visible{{border:0;outline:none;box-shadow:none}}
.urlbar.focused .url-t{{color:#25313e}}
#ext-btn{{width:32px;height:32px;border-radius:7px;
          display:flex;align-items:center;justify-content:center;cursor:pointer;flex-shrink:0}}
#ext-btn svg{{width:24px;height:24px;display:block}}
#window-controls{{display:flex;margin-left:auto;flex-shrink:0}}.window-btn{{width:32px;height:28px;display:flex;align-items:center;justify-content:center;color:#52616f;border-radius:4px;cursor:pointer}}
.window-btn:hover{{background:#d5dce3}}#window-close:hover{{background:#df4655;color:white}}
#url-bar{{display:{address_display}}}
#btn-back,#btn-fwd,#btn-reload{{display:{buttons_display}}}
{appearance_css}
</style></head><body>
<div id="tab-bar"><div id="tabs-strip">{tabs_html}</div><div id="btn-new-tab" title="New tab">+</div>{window_controls}</div>
<div id="nav-bar">
  <div class="{bd}" id="btn-back" title="Back">&#8592;</div>
  <div class="{fd}" id="btn-fwd" title="Forward">&#8594;</div>
  <div class="btn" id="btn-reload" title="Reload">&#8635;</div>
  <div class="{url_cls}" id="url-bar">{address_icon}{sec}<input class="url-t" id="url-input" type="text" value="{url_txt}"></div>
  <div id="ext-btn" role="button" aria-label="Webcore menu" title="Webcore menu">{brand}</div>
</div></body></html>"#
        )
    }

    fn chrome_hit(&self, x: f32, y: f32) -> ChromeHit {
        let Some(doc) = &self.chrome_doc else {
            return ChromeHit::None;
        };
        let pt_in = |id: &str| -> bool {
            if let Some(b) = dom::query_selector(&doc.root, &format!("#{id}")) {
                let r = &b.layout.border_rect;
                x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
            } else {
                false
            }
        };
        // Close buttons first (smaller, inside tab)
        for i in 0..self.tabs.len() {
            if pt_in(&format!("tab-x-{i}")) {
                return ChromeHit::CloseTab(i);
            }
        }
        if pt_in("btn-back") {
            return ChromeHit::Back;
        }
        if pt_in("btn-fwd") {
            return ChromeHit::Forward;
        }
        if pt_in("btn-reload") {
            return ChromeHit::Reload;
        }
        if pt_in("url-bar") {
            return ChromeHit::UrlBar;
        }
        if pt_in("btn-new-tab") {
            return ChromeHit::NewTab;
        }
        if pt_in("ext-btn") { return ChromeHit::Menu; }
        if pt_in("window-min") { return ChromeHit::Minimize; }
        if pt_in("window-max") { return ChromeHit::Maximize; }
        if pt_in("window-close") { return ChromeHit::CloseWindow; }
        for i in 0..self.tabs.len() {
            if pt_in(&format!("tab-{i}")) {
                return ChromeHit::Tab(i);
            }
        }
        ChromeHit::None
    }

    // ── Render ────────────────────────────────────────────────────────────────

    fn draw(&mut self) {
        self.prepared_frame_pending = None;
        if self.close_requested { return; }
        if self.pending_startup.is_some() {
            let _profile = crate::profile::span(crate::profile::Phase::BrowserDraw);
            if let Some(platform) = self.platform.as_mut() {
                platform.render_full(|_, image| image.fill(tiny_skia::Color::from_rgba8(24, 24, 24, 255)));
            }
            return;
        }
        let profile_draw = crate::profile::span(crate::profile::Phase::BrowserDraw);
        self.commit_window_resize();
        self.refresh_link_preview();
        self.trace_input_timeline("paint_begin", "frame", Some(self.mouse_pos), None, None);
        if self.inspect_mode && self.chrome_renderer.is_none() {
            self.chrome_renderer = Some(Renderer::new_streaming_fonts());
        }
        let page_viewport = self.page_viewport();
        let page_unobscured = !self.inspect_mode && self.link_preview.is_none() && self.tooltip.is_none()
            && self.chrome_menu.is_none()
            && (!self.url_focused || self.address_suggestions.is_none())
            && self.native_video_opacity.is_none();
        let Some(platform) = self.platform.as_mut() else {
            return;
        };

        let chrome_renderer = &mut self.chrome_renderer;
        let inspector_panel = &mut self.inspector_panel;
        let chrome_doc = self.chrome_doc.as_mut();

        let t_draw = std::env::var_os("WEBCORE_TRACE_RENDER")
            .is_some().then(std::time::Instant::now);
        let retained_native = platform.supports_retained_scroll_layers() && !self.inspect_mode;
        let retained_pictures = platform.supports_retained_pictures()
            && !self.inspect_mode
            && std::env::var("WEBCORE_RETAINED_PICTURES").as_deref() == Ok("1");
        let retained_software = !retained_pictures && !self.inspect_mode
            && std::env::var("WEBCORE_RETAINED_CPU_PICTURES").as_deref() == Ok("1");
        let mut retained_scroll_layer = None;
        let mut media_presentations = Vec::new();
        let mut input_presentation = None;
        let presented = platform.render_with_chrome_damage(|scale, pixmap, previous_rgba| {
            let w_px = pixmap.width();
            let h_px = pixmap.height();
            let chrome_px  = ((self.chrome_height * scale) as u32).min(h_px);
            let content_px = h_px.saturating_sub(chrome_px);

            // Page painting replaces its entire viewport, including placeholders.
            // Keep the full clear for inspector panels that may fail to allocate.
            let background = tiny_skia::Color::from_rgba8(28, 28, 31, 255);
            if self.inspect_mode {
                pixmap.fill(background);
            } else if let Some(rect) = tiny_skia::Rect::from_xywh(
                0.0, 0.0, w_px as f32, chrome_px as f32,
            ) {
                let mut paint = tiny_skia::Paint::default();
                paint.set_color(background);
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }

            // Page content in sub-pixmap, blitted below chrome
            let inspect_on = self.inspect_mode;
            let inspect_tab = self.inspect_tab;
            let inspect_nid = self.inspect_node;
            let inspect_dom_split = self.inspect_dom_split;
            let page_w = if inspect_on {
                ((page_viewport.0 * scale).ceil() as u32).min(w_px)
            } else {
                w_px
            };
            if !self.tabs[self.active].view.scroll_presentation_pending() {
                self.tabs[self.active].view.resize(page_viewport.0, page_viewport.1);
            }
            self.tabs[self.active].view.set_retained_scroll_native(retained_native);
            self.tabs[self.active].view.set_retained_pictures_native(retained_pictures);
            self.tabs[self.active].view.set_retained_pictures_software(retained_software);
            let page_presentation = paint_page_with_persistent_rgba(&mut self.tabs[self.active].view,
                pixmap, chrome_px, scale, previous_rgba, page_unobscured
                    && !retained_pictures && !retained_software && !retained_native, page_w);
            media_presentations = self.tabs[self.active].view.video_startup_presentation_tokens();
            input_presentation = self.tabs[self.active].view.visible_input_presentation_token();
            retained_scroll_layer = self.tabs[self.active].view.take_retained_scroll_layer(self.chrome_height);

            if inspect_on && let Some(doc) = self.tabs[self.active].view.document().as_deref() {
                let highlight = inspector_panel.as_ref().map_or(inspect_nid, |panel| panel.highlight_node(inspect_nid));
                paint_inspector_highlight(doc, highlight, pixmap, self.chrome_height, scale);
                inspector_panel.get_or_insert_with(InspectorPanel::new).paint(doc, pixmap,
                    page_w, chrome_px, w_px.saturating_sub(page_w).max(1), content_px,
                    inspect_dom_split, scale, inspect_nid, inspect_tab);
            }

            // Chrome rendered on top
            if let Some(doc) = chrome_doc {
                let chrome_h = chrome_px.max(1);
                let needs_chrome_pm = self.chrome_pixmap.as_ref().is_none_or(|pm| {
                    pm.width() != w_px || pm.height() != chrome_h
                });
                if needs_chrome_pm {
                    self.chrome_pixmap = Pixmap::new(w_px, chrome_h);
                    self.chrome_pixmap_dirty = true;
                }
                if let Some(pm) = self.chrome_pixmap.as_mut() {
                    if self.chrome_pixmap_dirty {
                        let _profile = crate::profile::span(crate::profile::Phase::BrowserChromeRender);
                        pm.fill(tiny_skia::Color::from_rgba8(28, 28, 31, 255));
                        chrome_renderer.as_mut().expect("chrome renderer").render(doc, pm, scale);
                        self.chrome_pixmap_dirty = false;
                        self.chrome_paint_epoch = self.chrome_paint_epoch.wrapping_add(1);
                    }
                    composite_chrome_rows(pixmap, pm);
                }
            }

            if let Some(preview) = self.link_preview.as_mut() { preview.paint(pixmap, scale); }
            if let Some(tooltip) = self.tooltip.as_mut() { tooltip.paint(pixmap, scale); }
            if let Some(menu) = self.chrome_menu.as_mut() {
                menu.paint(pixmap, scale, self.width, self.chrome_height);
            }
            if self.url_focused && let Some(suggestions) = self.address_suggestions.as_mut() {
                suggestions.paint(pixmap,scale);
            }
            let pictures = self.tabs[self.active].view.take_retained_pictures(chrome_px as f32 / scale);
            let base = if !pictures.is_empty()
                && let Some(page) = self.tabs[self.active].view.retained_picture_base()
            {
                RetainedWindowBase::update(&mut self.retained_window_base, page, pixmap,
                    self.chrome_paint_epoch, scale, chrome_px)
            } else {
                self.retained_window_base = None;
                None
            };
            if crate::profile::is_enabled() {
                crate::profile::record_count(chrome_certificate_profile_phase([
                    self.inspect_mode, self.link_preview.is_some(), self.chrome_menu.is_some(),
                    self.url_focused && self.address_suggestions.is_some(),
                    self.native_video_opacity.is_some(), !pictures.is_empty(), base.is_some(),
                    retained_scroll_layer.is_some(), !media_presentations.is_empty(),
                    input_presentation.is_some(), page_presentation.is_none(),
                ]), 1);
            }
            let chrome_only = if page_unobscured && pictures.is_empty() && base.is_none()
                && retained_scroll_layer.is_none() && media_presentations.is_empty()
                && input_presentation.is_none()
            {
                page_presentation.map(|page| ChromeOnlyPresentation { page, chrome_rows: chrome_px })
            } else { None };
            (pictures, base, chrome_only)
        });
        platform.present_retained_scroll_layer(retained_scroll_layer.as_ref());
        if presented {
            if let Some(token) = input_presentation {
                self.tabs[self.active].view.acknowledge_visible_input_presentation(token);
            }
            for token in media_presentations.iter().filter(|token| !token.external_video_overlay) {
                self.tabs[self.active].view.acknowledge_video_startup_presentation(token);
            }
        }
        if let Some(started) = t_draw {
            let draw_ms = started.elapsed().as_millis();
            if draw_ms > 5 {
                eprintln!("[browser] Draw total: {draw_ms}ms");
            }
        }
        drop(profile_draw);
        self.trace_input_timeline("paint_end", "frame", Some(self.mouse_pos), None, None);
        self.trace_memory_if_requested();
        if crate::profile::is_enabled() {
            let now = std::time::Instant::now();
            if self.last_profile_trace.is_none_or(|last| {
                now.saturating_duration_since(last) >= std::time::Duration::from_secs(5)
            }) {
                self.last_profile_trace = Some(now);
                eprintln!("{}", crate::profile::summary());
            }
        }
    }

    fn trace_memory_if_requested(&mut self) {
        if std::env::var_os("WEBCORE_TRACE_MEMORY").is_none() {
            return;
        }
        let now = std::time::Instant::now();
        if self.last_memory_trace.is_some_and(|last| {
            now.saturating_duration_since(last) < std::time::Duration::from_secs(2)
        }) {
            return;
        }
        self.last_memory_trace = Some(now);
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let stats = tab.view.memory_stats();
        let process = process_memory_stats();
        let rss = process.map(|p| p.rss_bytes).unwrap_or(0);
        let vsz = process.map(|p| p.vsz_bytes).unwrap_or(0);
        eprintln!(
            concat!(
                "[browser][mem] rss={}MiB vsz={}MiB ",
                "viewport={}MiB surfaces={}MiB tiles={}MiB ",
                "display={}MiB dl_img={}MiB raw_cache={}MiB css_cache={}MiB decoded_cache={}MiB ",
                "dom_img={}MiB dom={}MiB layout={}MiB style={}MiB sheets={}MiB ",
                "nodes={} images={} styles={}"
            ),
            rss / 1024 / 1024,
            vsz / 1024 / 1024,
            stats.viewport_surface_bytes / 1024 / 1024,
            (stats.renderer_cached_content_surface_bytes + stats.renderer_cached_surface_bytes)
                / 1024
                / 1024,
            stats.tile_surface_bytes / 1024 / 1024,
            stats.display_list_estimated_bytes / 1024 / 1024,
            stats.display_list_image_bytes / 1024 / 1024,
            stats.raw_resource_cache_bytes / 1024 / 1024,
            stats.parsed_css_cache_bytes / 1024 / 1024,
            stats.decoded_image_cache_bytes / 1024 / 1024,
            stats.decoded_dom_image_bytes / 1024 / 1024,
            stats.dom_estimated_bytes / 1024 / 1024,
            stats.layout_estimated_bytes / 1024 / 1024,
            stats.style_estimated_bytes / 1024 / 1024,
            stats.stylesheet_estimated_bytes / 1024 / 1024,
            stats.dom_nodes,
            stats.image_nodes,
            stats.unique_styles,
        );
    }
}

// ─── winit application handler ────────────────────────────────────────────────

impl BrowserApp {
    fn collect_idle_flow(&mut self, flow: &mut ControlFlow) {
        *flow = ControlFlow::Wait;
        let _idle_profile = crate::profile::span(crate::profile::Phase::BrowserIdle);
        self.apply_settings_changes();
        let revision = self.visited_history.revision();
        if revision != self.history_revision {
            self.history_revision = revision;
            if self.url_focused { self.refresh_address_suggestions(); }
            self.rebuild_chrome();
            if let Some(window) = &self.window { window.request_redraw(); }
        }
        self.drain_commands();
        self.refresh_downloads();
        if self.close_requested {
            return;
        }
        if !self.finish_pending_startup() {
            crate::profile::record_count(crate::profile::Phase::IdlePendingStartup, 1);
            if let Some(deadline) = self.pending_startup.as_ref().and_then(|pending| pending.font_retry) {
                crate::profile::record_count(crate::profile::Phase::IdlePendingStartupFontRetry, 1);
                *flow = ControlFlow::WaitUntil(deadline);
            } else {
                *flow = ControlFlow::Wait;
            }
            return;
        }
        if self.close_requested { return; }
        // Present committed geometry before another resource/HTML batch can
        // replace it. Input, navigation and close commands still run normally.
        if self.native_video_opacity.is_none()
            && let Some(deadline) = pending_presentation_deadline(
                self.prepared_frame_pending, std::time::Instant::now(),
            )
        {
            if let Some(window) = &self.window {
                if !window.is_minimized().unwrap_or(false) {
                    crate::profile::record_count(crate::profile::Phase::IdleNativePresentationWait, 1);
                    // Publishing the pending frame already queued its redraw.
                    // Re-requesting here can wake the loop while presentation waits.
                    *flow = ControlFlow::WaitUntil(deadline);
                    return;
                }
            }
        }
        self.commit_window_resize();
        let page_w = self.page_width();
        let content_h = self.content_h();
        if !self.tabs[self.active].view.scroll_presentation_pending() {
            self.tabs[self.active].view.resize(page_w, content_h);
        }
        if let Some(context) = self.tabs[self.active].context_id {
            if crate::window::inner_width(context) != page_w as f64
                || crate::window::inner_height(context) != content_h as f64
            {
                crate::window::update_viewport(context, page_w as f64, content_h as f64);
            }
            if let Some(platform) = self.platform.as_ref() {
                crate::window::set_device_pixel_ratio(context, platform.scale_factor() as f64);
            }
        }
        let guest_changed = self
            .guest
            .as_mut()
            .is_some_and(|guest| guest.dispatch_pending());
        if self.tabs[self.active]
            .context_id
            .is_some_and(crate::window::closed)
        {
            self.close_requested = true;
            return;
        }
        if guest_changed {
            self.tabs[self.active].view.relayout();
        }
        let needs_redraw = self.tabs[self.active].view.collect_idle_flow(flow) || guest_changed;
        self.update_page_glow();
        let mut icon_removed = false;
        if needs_redraw || self.tabs[self.active].loading || self.tabs[self.active].icon_needs_refresh {
            let tab = &mut self.tabs[self.active];
            if let Some(doc) = tab.view.document() {
                let proxy = self.proxy.clone();
                icon_removed = tab.page_icon.refresh_with_url(&doc, tab.view.url(), &self.loading_options,
                    (page_w, content_h), Arc::new(move || { let _ = proxy.send_event(()); }));
                tab.icon_needs_refresh = false;
            }
        }
        let icons_changed = self.tabs.iter_mut().fold(false, |changed, tab| tab.page_icon.poll() || changed);
        if icons_changed || icon_removed {
            for tab in &self.tabs {
                if let Some(icon) = tab.page_icon.icon() {
                    self.visited_history.set_icon(tab.view.url(), icon);
                }
            }
            self.rebuild_chrome();
        }
        if let Some(deadline) = self.system_font_preparation.as_ref().and_then(|pending| pending.font_retry) {
            match *flow {
                ControlFlow::Poll => {}
                ControlFlow::WaitUntil(current) if current <= deadline => {}
                _ => *flow = ControlFlow::WaitUntil(deadline),
            }
        }
        if needs_redraw {
            self.trace_input_timeline(
                "redraw_request",
                "idle",
                Some(self.mouse_pos),
                Some(true),
                None,
            );
        }
        if let Some(delay) = self.guest.as_ref().and_then(|guest| guest.next_wakeup()) {
            let deadline = std::time::Instant::now() + delay;
            match *flow {
                ControlFlow::Poll => {}
                ControlFlow::WaitUntil(current) if current <= deadline => {}
                _ => *flow = ControlFlow::WaitUntil(deadline),
            }
        }
        let selection_profile = crate::profile::span(crate::profile::Phase::BrowserVideoSelection);
        let mut candidate = self
            .platform
            .as_ref()
            .filter(|_| self.tabs[self.active].view.visual_zoom() == 1.0)
            .filter(|p| p.supports_video_layer())
            .and_then(|_| {
                self.tabs[self.active]
                    .view
                    .document()
                    .as_deref()
                    .and_then(|doc| {
                        composited_video_candidate(doc, page_w, content_h, self.chrome_height)
                    })
            });
        if let Some((_, frame)) = &candidate {
            let opaque = if let Some((last, opaque)) = &self.native_video_opacity {
                if Arc::ptr_eq(last, &frame.rgba) {
                    *opaque
                } else {
                    frame.is_opaque()
                }
            } else {
                frame.is_opaque()
            };
            self.native_video_opacity = Some((frame.rgba.clone(), opaque));
            if !opaque {
                candidate = None;
            }
        } else {
            self.native_video_opacity = None;
        }
        if let Some((id, frame)) = candidate.as_mut() {
            let unobstructed = self.tabs[self.active]
                .view
                .document()
                .as_deref()
                .and_then(|doc| {
                    find_node(&doc.root, *id).map(|video| {
                        video_is_unobstructed(&doc.root, *id, video.layout.content_rect)
                    })
                })
                .unwrap_or(false);
            if unobstructed {
                self.native_video_composition = None;
            } else {
                let scale = self.platform.as_ref().unwrap().scale_factor();
                let valid = self
                    .native_video_composition
                    .as_ref()
                    .is_some_and(|cached| {
                        cached.tab == self.active
                            && cached.video_id == *id
                            && cached.page_w == page_w
                            && cached.page_h == content_h
                            && cached.scale == scale
                    });
                if needs_redraw || !valid {
                    self.native_video_composition = build_native_video_composition(
                        &mut self.tabs[self.active].view,
                        self.active,
                        *id,
                        Rect::new(
                            frame.x,
                            frame.y - self.chrome_height,
                            frame.width,
                            frame.height,
                        ),
                        page_w,
                        content_h,
                        scale,
                        self.chrome_height,
                    );
                }
                if let Some(composition) = &self.native_video_composition {
                    frame.tint = Some(composition.tint);
                    frame.foreground = Some(composition.foreground.clone());
                } else {
                    candidate = None;
                }
            }
        } else {
            self.native_video_composition = None;
        }
        let candidate_id = candidate.as_ref().map(|(id, _)| *id);
        let old_overlay_ids = self.tabs[self.active].view.external_video_overlay_ids();
        let candidate_already_overlaid =
            candidate_id.is_some_and(|id| old_overlay_ids.contains(&id));
        let mut overlay_changed = false;
        for id in old_overlay_ids {
            if Some(id) != candidate_id {
                overlay_changed |= self.tabs[self.active]
                    .view
                    .set_external_video_overlay(id, false);
            }
        }
        if let Some(id) = candidate_id.filter(|_| !candidate_already_overlaid) {
            overlay_changed |= self.tabs[self.active]
                .view
                .set_external_video_overlay(id, true);
        }
        if let Some(platform) = self.platform.as_mut() {
            let tokens = self.tabs[self.active].view.video_startup_presentation_tokens();
            if platform.present_video_layer(candidate.as_ref().map(|(_, frame)| frame)) {
                if let Some((node_id, frame)) = &candidate {
                    for token in tokens.iter().filter(|token| token.node_id == *node_id
                        && std::sync::Arc::ptr_eq(&token.pixels, &frame.rgba))
                    {
                        self.tabs[self.active].view.acknowledge_video_startup_presentation(token);
                    }
                }
            }
        }
        drop(selection_profile);
        let chrome_changed = self.tabs[self.active].refresh_metadata();
        if !self.tabs[self.active].loading {
            let tab = &self.tabs[self.active];
            if let Some(record) = tab.changed_history_record(self.last_history_record.as_ref()) {
                self.visited_history.visit(&record.0,&record.1);
                if let Some(icon) = tab.page_icon.icon() {
                    self.visited_history.set_icon(&record.0, icon);
                }
                self.last_history_record = Some(record);
            }
        }
        let new_navigation = self.tabs[self.active].view.take_document_navigation();
        if new_navigation {
            self.tabs[self.active].page_icon.reset();
            self.tabs[self.active].icon_needs_refresh = true;
        }
        if self.tabs[self.active].url != self.tabs[self.active].view.url() || new_navigation {
            let url = self.tabs[self.active].view.url().to_string();
            {
                let tab = &mut self.tabs[self.active];
                tab.commit_navigation_url(url, new_navigation);
                tab.title = tab.view.title().to_string();
                tab.loading = tab.view.is_loading();
            }
            update_address_from_navigation(
                &mut self.url_text,
                &self.tabs[self.active].url,
                self.url_focused,
            );
            self.rebuild_chrome();
        } else if chrome_changed {
            self.rebuild_chrome();
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        if needs_redraw || overlay_changed {
            if let Some(w) = &self.window {
                self.prepared_frame_pending.get_or_insert_with(std::time::Instant::now);
                crate::profile::record_count(crate::profile::Phase::RedrawNativePresentationRequest, 1);
                w.request_redraw();
            }
        }
        let mut auxiliary = Vec::new();
        if let (Some(renderer), Some(document)) = (&mut self.chrome_renderer, &mut self.chrome_doc) {
            let page_flow = *flow;
            let chrome_changed = renderer.collect_document_idle_flow(flow, Some(document), self.width, self.chrome_height);
            // Chrome and the page share one scheduler. Neither may postpone
            // the other's animation, caret, or resource deadline.
            *flow = crate::scheduling::merge_idle_control_flow(page_flow, *flow);
            if chrome_changed {
                self.chrome_pixmap_dirty = true;
                // Idle animation samples can produce identical raster pixels.
                // Prepare chrome once; page publication remains independently scheduled.
                let pixels_changed = if let (Some(platform), Some(window)) =
                    (&self.platform, &self.window)
                {
                    let scale = platform.scale_factor();
                    let size = window.inner_size();
                    let height = ((self.chrome_height * scale) as u32).min(size.height).max(1);
                    sample_chrome_pixels(&mut self.chrome_pixmap, &mut self.chrome_sample_pixmap,
                        size.width, height, |pixels| renderer.render(document, pixels, scale))
                } else { None };
                if let Some(changed) = pixels_changed {
                    self.chrome_pixmap_dirty = false;
                    if changed { self.chrome_paint_epoch = self.chrome_paint_epoch.wrapping_add(1); }
                }
                if pixels_changed != Some(false)
                    && let Some(window) = &self.window { window.request_redraw(); }
            }
        }
        let mut downloads = Vec::new();
        for tab in &mut self.tabs {
            while let Some(request) = tab.view.take_download_request() {
                downloads.push(request);
            }
        }
        for (url, name) in downloads {
            self.start_download(url, name, None);
        }
        while let Some(request) = self.tabs[self.active].view.take_auxiliary_request() {
            auxiliary.push(request);
        }
        for (url, options) in auxiliary {
            self.tabs.push(Tab::new(self.proxy.clone()));
            self.active = self.tabs.len() - 1;
            let mut defaults = options.clone();
            defaults.request_method = "GET".into();
            defaults.request_body = None;
            defaults.request_content_type = None;
            self.tabs[self.active].view.set_options(options);
            self.navigate(url);
            self.tabs[self.active].view.set_options(defaults);
        }
    }
}

impl ApplicationHandler<()> for BrowserApp {
    fn new_events(&mut self, _: &winit::event_loop::ActiveEventLoop, cause: winit::event::StartCause) {
        if !crate::profile::is_enabled() { return; }
        let phase = match cause {
            winit::event::StartCause::ResumeTimeReached { .. } => crate::profile::Phase::EventLoopTimerWake,
            winit::event::StartCause::WaitCancelled { .. } => crate::profile::Phase::EventLoopCancelledWait,
            winit::event::StartCause::Poll => crate::profile::Phase::EventLoopPollWake,
            winit::event::StartCause::Init => return,
        };
        crate::profile::record_count(phase, 1);
    }
    fn resumed(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title(&self.window_title)
            .with_inner_size(winit::dpi::LogicalSize::new(
                        self.initial_width.max(1.0),
                        self.initial_height.max(1.0),
                    ));
        #[cfg(target_os = "macos")]
        let attributes = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attributes.with_title_hidden(self.chrome_settings.tabs)
                .with_titlebar_transparent(self.chrome_settings.tabs)
                .with_fullsize_content_view(self.chrome_settings.tabs)
        };
        #[cfg(not(target_os = "macos"))]
        let attributes = attributes.with_decorations(!self.chrome_settings.tabs);
        let win = Arc::new(el.create_window(attributes).unwrap());
        let platform = Platform::new_windowed(win.clone());
        crate::embedded_window::set_active_window(Some(win.clone()));
        self.width = platform.logical_width();
        self.height = platform.logical_height();
        self.window = Some(win);
        crate::css::set_color_scheme_preference(if self.chrome_appearance.is_dark(self.system_dark()) {
            crate::css::ColorSchemePreference::Dark
        } else { crate::css::ColorSchemePreference::Light });
        let (thumb, track) = self.chrome_appearance.scrollbar_colors(self.system_dark());
        crate::types::scrollbar_hit::set_default_scrollbar_colors(thumb, track);
        self.applied_window_icon = None;
        self.sync_window_icon();
        self.platform = Some(platform);
        if self.pending_startup.is_some() {
            self.finish_pending_startup();
        } else {
            if self.tabs[self.active].history.is_empty() {
                let start_url = self.initial_url.take().unwrap_or_else(|| self.new_tab_url.clone());
                self.navigate(start_url);
            } else {
                let page_width = self.page_width();
                let content_height = self.content_h();
                self.tabs[self.active].view.resize(page_width, content_height);
                self.rebuild_chrome();
            }
            if let Some(guest) = self.guest.as_mut() { guest.context_ready(); }
            if self.guest.is_some() { self.tabs[self.active].view.relayout(); }
        }
        if self.close_requested { return; }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn user_event(&mut self, _el: &winit::event_loop::ActiveEventLoop, _: ()) {
        crate::profile::record_count(crate::profile::Phase::EventLoopUserEvent, 1);
        self.drain_commands();
        self.refresh_downloads();
        if self.close_requested {
            return;
        }
        self.finish_pending_startup();
        if self.close_requested { return; }
        let debug_redraw = self.drain_debug_commands();
        if debug_redraw {
            self.trace_input_timeline("redraw_request", "debug_queue", None, Some(true), None);
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, el: &winit::event_loop::ActiveEventLoop) {
        let mut flow = ControlFlow::Wait;
        self.collect_idle_flow(&mut flow);
        el.set_control_flow(flow);
    }

    fn window_event(
        &mut self,
        el: &winit::event_loop::ActiveEventLoop,
        _wid: winit::window::WindowId,
        event: WindowEvent,
    ) {
        crate::profile::record_count(crate::profile::Phase::EventLoopWindowEvent, 1);
        if self.close_requested { return; }
        if self.pending_startup.is_some() {
            match event {
                WindowEvent::CloseRequested => {
                    self.close_requested = true;
                    self.pending_startup = None;
                    crate::embedded_window::set_active_window(None);
                }
                WindowEvent::Resized(size) => {
                    if let Some(platform) = self.platform.as_mut() {
                        platform.resize(size.width, size.height);
                        self.width = platform.logical_width();
                        self.height = platform.logical_height();
                    }
                    if let Some(window) = &self.window { window.request_redraw(); }
                }
                WindowEvent::ScaleFactorChanged { .. } => {
                    if let (Some(window), Some(platform)) = (&self.window, self.platform.as_mut()) {
                        let size = window.inner_size();
                        platform.resize(size.width, size.height);
                        self.width = platform.logical_width();
                        self.height = platform.logical_height();
                        window.request_redraw();
                    }
                }
                WindowEvent::RedrawRequested => self.draw(),
                WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
                WindowEvent::Focused(false) => self.modifiers = ModifiersState::empty(),
                WindowEvent::CursorMoved { position, .. } => {
                    self.mouse_physical = (position.x as f32, position.y as f32);
                    let scale = self.platform.as_ref().map_or(1.0, Platform::scale_factor);
                    self.mouse_pos = (self.mouse_physical.0 / scale, self.mouse_physical.1 / scale);
                }
                _ => {}
            }
            return;
        }
        let tracing_input = crate::profile::input_timeline_enabled();
        let native_input = if tracing_input {
            match &event {
                WindowEvent::CursorMoved { .. } => Some("cursor_move"),
                WindowEvent::CursorLeft { .. } => Some("cursor_leave"),
                WindowEvent::MouseWheel { .. } => Some("wheel"),
                WindowEvent::Resized(_) => Some("resize"),
                _ => None,
            }
        } else {
            None
        };
        let position = match &event {
            WindowEvent::CursorMoved { position, .. } if tracing_input => {
                let dpr = self.platform.as_ref().map_or(1.0, Platform::scale_factor);
                Some((position.x as f32 / dpr, position.y as f32 / dpr))
            }
            WindowEvent::CursorLeft { .. } => None,
            _ => Some(self.mouse_pos),
        };
        if let Some(kind) = native_input {
            self.trace_input_timeline(kind, "native", position, None, None);
        }
        let redraw = self.on_event(el, event);
        if native_input.is_some() {
            self.trace_input_timeline("redraw_decision", "native", position, Some(redraw), None);
        }
        if redraw {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
    }
}

impl BrowserApp {
    fn trace_input_timeline(
        &self,
        kind: &'static str,
        source: &'static str,
        position: Option<(f32, f32)>,
        redraw: Option<bool>,
        queue_delay: Option<std::time::Duration>,
    ) {
        if !crate::profile::input_timeline_enabled() {
            return;
        }
        let size = self.window.as_ref().map(|window| window.inner_size());
        let physical_size = size.map_or((0, 0), |size| (size.width, size.height));
        let dpr = self.platform.as_ref().map_or(1.0, Platform::scale_factor);
        crate::profile::record_input_timeline(
            kind,
            source,
            position,
            redraw,
            physical_size,
            dpr,
            queue_delay,
        );
    }
    fn focus_address(&mut self) {
        if !self.chrome_settings.address_bar {
            return;
        }
        self.url_focused = true;
        self.url_text = self.tabs[self.active].url.clone();
        self.rebuild_chrome();
        if let Some(doc) = self.chrome_doc.as_mut() {
            if let Some(id) = doc.query_selector("#url-input") {
                doc.focus(id);
                doc.select(id);
            }
        }
        self.chrome_pixmap_dirty = true;
        self.refresh_address_suggestions();
    }

    fn clear_tooltip(&mut self) -> bool {
        self.tooltip_pending = None;
        if self.tooltip.take().is_some() { self.retained_window_base = None; true } else { false }
    }

    /// Track the hovered element's advisory text. A new text waits out the
    /// delay in `poll_tooltip`; moving off it hides the shown tooltip.
    fn refresh_tooltip(&mut self) -> bool {
        let text = if self.mouse_pos.1 >= self.chrome_height && self.chrome_menu.is_none()
            && !self.url_focused && !self.inspect_mode {
            self.tabs[self.active].view.hovered_tooltip()
        } else { None };
        let dark = self.chrome_appearance.is_dark(self.system_dark());
        let Some(text) = text else { return self.clear_tooltip(); };
        if self.tooltip.as_ref().is_some_and(|tooltip| tooltip.matches(&text, dark)) { return false; }
        if self.tooltip_pending.as_ref().is_some_and(|(pending, _)| *pending == text) { return false; }
        let changed = self.clear_tooltip();
        self.tooltip_pending = Some((text, std::time::Instant::now() + super::tooltip::TOOLTIP_DELAY));
        changed
    }

    /// Show a pending tooltip once its delay has passed, or wake for it.
    fn poll_tooltip(&mut self, flow: &mut ControlFlow) {
        let Some((_, deadline)) = self.tooltip_pending.as_ref() else { return; };
        let deadline = *deadline;
        if std::time::Instant::now() >= deadline {
            let (text, _) = self.tooltip_pending.take().unwrap();
            let dark = self.chrome_appearance.is_dark(self.system_dark());
            self.tooltip = Some(super::tooltip::Tooltip::new(text, self.mouse_pos, dark));
            self.retained_window_base = None;
            if let Some(window) = &self.window { window.request_redraw(); }
        } else {
            match *flow {
                ControlFlow::Poll => {}
                ControlFlow::WaitUntil(current) if current <= deadline => {}
                _ => *flow = ControlFlow::WaitUntil(deadline),
            }
        }
    }

    fn refresh_link_preview(&mut self) -> bool {
        let url = if self.mouse_pos.1 >= self.chrome_height && self.chrome_menu.is_none()
            && !self.url_focused {
            self.tabs[self.active].view.hovered_link_url()
        } else { None };
        let width = self.page_width();
        let dark = self.chrome_appearance.is_dark(self.system_dark());
        if match (&self.link_preview, &url) {
            (None, None) => true,
            (Some(preview), Some(url)) => preview.matches(url, width, dark),
            _ => false,
        } { return false; }
        self.retained_window_base = None;
        self.link_preview = url.map(|url| super::link_preview::LinkPreview::new(url,
            width, dark));
        true
    }

    fn address_pointer_button(&mut self, pressed: bool, point: (f32, f32)) {
        if pressed {
            self.chrome_menu = None;
            self.address_pointer_capture = true;
            self.address_select_all_click = if self.modifiers.shift_key() {
                self.address_last_click = None;
                !self.url_focused
            } else { address_click_selects_all(&mut self.address_last_click,
                self.url_focused, std::time::Instant::now(), point) };
            if self.address_select_all_click {
                if !self.url_focused { self.focus_address(); }
                else if let Some(doc) = self.chrome_doc.as_mut()
                    && let Some(id) = doc.query_selector("#url-input") {
                    doc.select(id);
                    if let Some(renderer) = self.chrome_renderer.as_mut() {
                        renderer.invalidate_display_list();
                    }
                    self.chrome_pixmap_dirty = true;
                }
                return;
            }
        }
        // The release of the initial focus click must preserve select-all.
        if !self.address_select_all_click {
            if let Some(doc) = self.chrome_doc.as_mut() {
                let anchor = self.address_selection_anchor.or_else(|| self.modifiers.shift_key()
                    .then(|| doc.get_node(doc.focused_box).map(|node| node.input_sel_anchor)).flatten());
                doc.process_mouse_event_with_modifiers(
                    if pressed { HtmlEventType::MouseDown } else { HtmlEventType::MouseUp },
                    point, 0, self.modifiers.control_key(), self.modifiers.shift_key(),
                    self.modifiers.alt_key(), self.modifiers.super_key(),
                );
                if let Some(renderer) = self.chrome_renderer.as_mut() {
                    let placed = renderer.place_native_control_caret(doc, point, anchor);
                    if pressed && placed {
                        self.address_selection_anchor = doc.get_node(doc.focused_box).map(|node| node.input_sel_anchor);
                    }
                }
            }
            if let Some(renderer) = self.chrome_renderer.as_mut() {
                renderer.invalidate_display_list();
            }
            self.chrome_pixmap_dirty = true;
        }
        if !pressed {
            self.address_pointer_capture = false;
            self.address_select_all_click = false;
            self.address_selection_anchor = None;
        }
    }

    fn edit_address(
        &mut self,
        key: u32,
        ch: Option<char>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) {
        self.address_last_click = None;
        if let Some(doc) = self.chrome_doc.as_mut() {
            if let Some(id) = doc.query_selector("#url-input") {
                doc.process_key_event(
                    HtmlEventType::KeyDown,
                    key,
                    ch,
                    ctrl || meta,
                    shift,
                    alt,
                    meta,
                );
                self.url_text = doc.value(id);
                self.chrome_renderer
                    .as_mut()
                    .expect("chrome renderer")
                    .invalidate_display_list();
                self.chrome_pixmap_dirty = true;
            }
        }
        self.refresh_address_suggestions();
    }

    fn refresh_address_suggestions(&mut self) {
        let anchor = self.chrome_doc.as_ref().and_then(|doc| doc.query_selector("#url-bar")
            .and_then(|id| doc.find_webcore(id)).map(|node| node.layout.border_rect));
        let mut entries = self.visited_history.suggestions(&self.url_text);
        let rows = ((self.height-self.chrome_height-20.0)/48.0).floor().max(1.0) as usize;
        entries.truncate(rows);
        self.address_suggestions = if self.url_focused && !entries.is_empty() {
            anchor.map(|anchor| address_suggestions::Suggestions::new(entries,anchor,
                self.chrome_height+4.0,self.chrome_appearance.is_dark(self.system_dark())))
        } else { None };
        if let Some(window)=&self.window { window.request_redraw(); }
    }

    fn navigate_address(&mut self) {
        let url = self.address_suggestions.as_ref().and_then(|suggestions|suggestions.selected_url())
            .unwrap_or_else(||self.url_text.clone());
        self.address_suggestions = None;
        self.last_history_record = None;
        self.navigate(url);
    }

    fn address_completion_key(&mut self,key:&str) -> bool {
        match key {
            "ArrowDown" | "ArrowUp" if self.address_suggestions.is_some() => {
                self.address_suggestions.as_mut().unwrap().move_selection(key=="ArrowDown");
                true
            }
            "Escape" if self.address_suggestions.is_some() => {self.address_suggestions=None;true}
            "Tab" if self.address_suggestions.as_ref().and_then(|s|s.selected_url()).is_some() => {
                let url=self.address_suggestions.take().unwrap().selected_url().unwrap();
                self.url_text=url.clone();
                if let Some(doc)=self.chrome_doc.as_mut() && let Some(id)=doc.get_element_by_id("url-input") {
                    doc.set_value(id,&url);
                    let len=url.encode_utf16().count() as u32;
                    doc.set_selection_range(id,len,len,None);
                    self.chrome_renderer.as_mut().unwrap().invalidate_display_list();
                    self.chrome_pixmap_dirty=true;
                }
                true
            }
            _=>false,
        }
    }

    fn activate_chrome_hit(&mut self, hit: ChromeHit) {
        if !matches!(hit, ChromeHit::Menu) { self.chrome_menu = None; }
        if !matches!(hit, ChromeHit::UrlBar) && self.url_focused {
            self.url_focused = false;
            self.url_text = self.tabs[self.active].url.clone();
            self.rebuild_chrome();
        }
        match hit {
            ChromeHit::Back => self.go_back(),
            ChromeHit::Forward => self.go_forward(),
            ChromeHit::Reload => self.reload(),
            ChromeHit::NewTab => self.new_tab(),
            ChromeHit::Tab(index) => self.switch_tab(index),
            ChromeHit::CloseTab(index) => self.close_tab(index),
            ChromeHit::UrlBar => self.focus_address(),
            ChromeHit::Menu => {
                self.tabs[self.active].view.handle_mouse_leave();
                self.chrome_menu = if self.chrome_menu.is_some() { None } else { Some(chrome::BrowserMenu::new()) };
            }
            ChromeHit::Minimize => { if let Some(window) = &self.window { window.set_minimized(true); } }
            ChromeHit::Maximize => { if let Some(window) = &self.window { window.set_maximized(!window.is_maximized()); } }
            ChromeHit::CloseWindow => self.close_requested = true,
            ChromeHit::None => {
                if self.chrome_settings.tabs && self.mouse_pos.1 < self.chrome_appearance.metrics().tabs {
                    if let Some(window) = &self.window { let _ = window.drag_window(); }
                }
            }
        }
    }

    fn activate_menu_action(&mut self, action: chrome::MenuAction) {
        self.chrome_menu = None;
        match action {
            chrome::MenuAction::Back => self.go_back(),
            chrome::MenuAction::Forward => self.go_forward(),
            chrome::MenuAction::InspectElement(target) => {
                self.inspect_node = target;
                self.set_inspector(true);
            }
            chrome::MenuAction::NewTab => self.new_tab(),
            chrome::MenuAction::NewWindow => self.new_window_requested = true,
            chrome::MenuAction::Settings => self.open_settings(),
            chrome::MenuAction::Reload => self.reload(),
            chrome::MenuAction::Downloads => self.show_downloads(),
            chrome::MenuAction::SavePage => self.save_as(),
            chrome::MenuAction::CopyAddress => {
                self.focus_address();
                if let Some(doc) = self.chrome_doc.as_mut() { doc.clipboard_shortcut('c'); }
                self.url_focused = false;
                self.rebuild_chrome();
            }
            chrome::MenuAction::Inspector => self.set_inspector(!self.inspect_mode),
            chrome::MenuAction::Fullscreen => {
                if let Some(window) = &self.window {
                    window.set_fullscreen(if window.fullscreen().is_some() { None }
                        else { Some(winit::window::Fullscreen::Borderless(None)) });
                }
            }
            chrome::MenuAction::CloseTab => self.close_tab(self.active),
        }
    }

    fn open_settings(&mut self) {
        if !settings::is_url(&self.tabs[self.active].url) {
            self.settings_previous_url = self.tabs[self.active].url.clone();
        }
        if let Some(index) = self.tabs.iter().position(|tab| settings::is_url(&tab.url)) {
            self.switch_tab(index);
            self.sync_settings_pages();
            return;
        }
        if self.chrome_settings.tabs {
            self.tabs.push(Tab::new(self.proxy.clone()));
            self.active = self.tabs.len()-1;
        }
        self.navigate(settings::URL.into());
    }

    fn settings_state(&self) -> settings::State<'_> {
        settings::State { appearance:self.chrome_appearance, images:!self.no_images,
            cache:self.cache_dir.is_some(), navigation:self.chrome_settings.navigation_buttons,
            newtab:&self.new_tab_url }
    }

    fn attach_settings_page(&mut self, index: usize) {
        let proxy = self.proxy.clone();
        let document = settings::document(&self.settings_state(), self.settings_tx.clone(), move || { let _ = proxy.send_event(()); });
        self.tabs[index].view.attach_document(super::BrowserDocument::new(document));
        self.tabs[index].title = "Settings".into();
        self.tabs[index].loading = false;
    }

    fn sync_settings_pages(&mut self) {
        let newtab = self.new_tab_url.clone();
        let state = settings::State { appearance:self.chrome_appearance, images:!self.no_images,
            cache:self.cache_dir.is_some(), navigation:self.chrome_settings.navigation_buttons, newtab:&newtab };
        for tab in &mut self.tabs {
            if !settings::is_url(&tab.url) { continue; }
            if let Some(mut document) = tab.view.document_mut() { settings::sync(&mut document, &state); }
            tab.view.invalidate_display();
        }
    }

    fn apply_settings_changes(&mut self) {
        let changes: Vec<_> = self.settings_rx.try_iter().collect();
        if changes.is_empty() { return; }
        for change in changes {
            match change {
                settings::Change::Theme(value) => self.chrome_appearance.theme = value,
                settings::Change::Scheme(value) => self.chrome_appearance.scheme = value,
                settings::Change::PageGlow(value) => self.chrome_appearance.page_glow = value,
                settings::Change::Compact(value) => self.chrome_appearance.compact = value,
                settings::Change::Motion(value) => self.chrome_appearance.motion = value,
                settings::Change::Images(value) => { self.no_images = !value; self.loading_options.load_images = value; }
                settings::Change::Cache(value) => {
                    self.cache_dir = value.then(|| self.window_options.loading.cache_dir.clone().unwrap_or_else(|| "snapshot_cache".into()));
                    self.loading_options.cache_dir = self.cache_dir.clone();
                }
                settings::Change::Navigation(value) => self.chrome_settings.navigation_buttons = value,
                settings::Change::NewTab(value) => self.new_tab_url = if value.trim().is_empty() { NEW_TAB_URL.into() } else { normalize_url(value) },
                settings::Change::UseCurrent => { if !self.settings_previous_url.is_empty() { self.new_tab_url = self.settings_previous_url.clone(); } }
                settings::Change::ResetNewTab => self.new_tab_url = self.window_options.url_overrides.new_tab_url().into(),
            }
        }
        self.apply_appearance();
        self.sync_settings_pages();
        self.appearance_changed = true;
    }

    fn appearance_chrome_height(&self) -> f32 {
        let metrics = self.chrome_appearance.metrics();
        (if self.chrome_settings.tabs { metrics.tabs } else { 0.0 })
            + if self.chrome_settings.address_bar || self.chrome_settings.navigation_buttons { metrics.navigation } else { 0.0 }
    }

    fn apply_appearance(&mut self) {
        let old_height = self.chrome_height;
        self.chrome_height = self.appearance_chrome_height();
        self.rebuild_chrome();
        if old_height != self.chrome_height { self.relayout_active(); }
        let preference = if self.chrome_appearance.is_dark(self.system_dark()) {
            crate::css::ColorSchemePreference::Dark
        } else { crate::css::ColorSchemePreference::Light };
        let media_changed = self.last_color_mode != preference;
        self.last_color_mode = preference;
        crate::css::set_color_scheme_preference(preference);
        let (thumb, track) = self.chrome_appearance.scrollbar_colors(self.system_dark());
        crate::types::scrollbar_hit::set_default_scrollbar_colors(thumb, track);
        for tab in &mut self.tabs {
            if media_changed {
                tab.view.media_preferences_changed();
            }
            tab.view.invalidate_display();
        }
    }

    fn system_dark(&self) -> bool {
        self.window.as_ref().and_then(|window| window.theme()) == Some(winit::window::Theme::Dark)
    }

    fn update_page_glow(&mut self) {
        let color = if self.chrome_appearance.page_glow {
            self.tabs.get(self.active).and_then(|tab| tab.view.document()).and_then(|document| {
                if document.base_url.starts_with("about:") { return None; }
                let canvas = Renderer::canvas_background_color(&document.root).unwrap_or(crate::types::Color::WHITE);
                let html = if document.root.tag == "html" { Some(&document.root) }
                    else { document.root.children.iter().find(|node| node.tag == "html") };
                let head = document.root.children.iter().find(|node| node.tag == "head")
                    .or_else(|| html.and_then(|html| html.children.iter().find(|node| node.tag == "head")));
                for node in head.into_iter().flat_map(|head| head.children.iter()) {
                    if node.tag != "meta" || !node.attributes.get("name").is_some_and(|value| value.eq_ignore_ascii_case("theme-color")) { continue; }
                    let media = node.attributes.get("media").map(|value| value.as_str()).unwrap_or("");
                    if !media.is_empty() && !crate::css::evaluate_media(&media, self.width, self.content_h()) { continue; }
                    if let Some(color) = node.attributes.get("content").and_then(|value| crate::css::parse_color(value)) {
                        return Some(crate::types::Color::rgb(
                            ((color.r as u16*color.a as u16+canvas.r as u16*(255-color.a as u16))/255) as u8,
                            ((color.g as u16*color.a as u16+canvas.g as u16*(255-color.a as u16))/255) as u8,
                            ((color.b as u16*color.a as u16+canvas.b as u16*(255-color.a as u16))/255) as u8));
                    }
                }
                Some(canvas)
            })
        } else { None };
        if self.page_glow_color != color { self.page_glow_color = color; self.rebuild_chrome(); }
    }

    fn set_inspector(&mut self, visible: bool) {
        self.inspect_mode = visible;
        self.inspect_panel_pct = if visible { 0.35 } else { 0.0 };
        if !visible {
            self.inspect_node = 0;
            if let Some(panel) = self.inspector_panel.as_mut() { panel.deactivate(); }
        }
        if self.pending_startup.is_some() { return; }
        self.tabs[self.active].view.set_inspect_mode_deferred(visible);
        let (width, height) = (self.page_width(), self.content_h());
        self.tabs[self.active].view.resize_deferred(width, height);
        self.relayout_active();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn inspect_close_hit(&self, x: f32, y: f32) -> bool {
        self.inspect_mode && x >= self.width - 28.0 && x < self.width - 4.0
            && y >= self.chrome_height + 4.0 && y < self.chrome_height + 28.0
    }

    fn inspector_click(&mut self, x: f32, y: f32) {
        let action = self.inspector_panel.as_mut().and_then(|panel| panel.click(x, y));
        self.inspector_action(action);
    }

    fn pick_inspector_element(&mut self, x: f32, y: f32) -> bool {
        if !self.inspect_mode || !self.inspector_panel.as_ref().is_some_and(InspectorPanel::picking) { return false; }
        let node = self.tabs[self.active].view.inspector_node_at(x, y);
        if let Some(node) = node {
            if let Some(panel) = self.inspector_panel.as_mut() { panel.picked(); }
            self.inspector_action(Some(InspectorAction::Select(node)));
        }
        true
    }

    fn inspector_action(&mut self, action: Option<InspectorAction>) {
        match action {
            Some(InspectorAction::Select(node)) => {
                self.inspect_node = node;
                if let Some(panel) = self.inspector_panel.as_mut() { panel.cancel_editor(); }
            }
            Some(InspectorAction::Tab(tab)) => {
                self.inspect_tab = tab;
                if let Some(panel) = self.inspector_panel.as_mut() { panel.cancel_editor(); }
            }
            Some(InspectorAction::Close) => self.set_inspector(false),
            Some(InspectorAction::Edit { node, name, value, attribute, remove }) => {
                let error = self.tabs[self.active].view.edit_inspected_node(node, &name, &value, attribute, remove).err();
                if let Some(panel) = self.inspector_panel.as_mut() { panel.edit_completed(error); }
            }
            Some(InspectorAction::Reveal(node)) => {
                if let Some(mut doc) = self.tabs[self.active].view.document_mut() { doc.scroll_into_view(node); }
                self.tabs[self.active].view.invalidate_display();
            }
            Some(InspectorAction::Command(command)) => {
                let result = if inspector_command_allowed(&command) { self.handle_debug_command(&command) }
                    else { r#"{"ok":false,"error":"Use a JSON DOM/CSS inspection command; application/window commands are not allowed here"}"#.into() };
                if let Some(panel) = self.inspector_panel.as_mut() { panel.console_result(&command, &result); }
            }
            _ => {}
        }
    }

    fn open_page_context_menu(&mut self) {
        if let Some(request) = self.tabs[self.active].view.take_context_menu_request() {
            if !self.window_options.default_context_menu {
                return;
            }
            self.chrome_menu = Some(chrome::BrowserMenu::context(
                request.x, request.y + self.chrome_height, request.target, self.height,
            ));
        }
    }

    fn drain_commands(&mut self) {
        let commands: Vec<_> = self
            .commands
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        if commands.is_empty() {
            return;
        }
        let mut redraw = false;
        for command in commands {
            redraw |= self.execute_command(command);
        }
        if redraw {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn execute_command(&mut self, command: super::BrowserCommand) -> bool {
        if self.close_requested {
            if let super::BrowserCommand::Debug(_, reply) = command {
                let _ = reply.send(r#"{"ok":false,"error":"browser closed"}"#.into());
            }
            return false;
        }
        if self.pending_startup.is_some() {
            match command {
                super::BrowserCommand::Navigate(url) => self.navigate(url),
                super::BrowserCommand::Close => {
                    self.close_requested = true;
                    self.pending_startup = None;
                }
                super::BrowserCommand::Debug(request, reply) => {
                    let _ = reply.send(self.handle_debug_command(&request));
                }
                command => self.pending_startup.as_mut().unwrap().actions.push_back(StartupAction::Command(command)),
            }
            return false;
        }
        self.commit_window_resize();
        let redraw = !matches!(command, super::BrowserCommand::Debug(..) | super::BrowserCommand::Close);
        match command {
            super::BrowserCommand::Navigate(url) => self.navigate(url),
            super::BrowserCommand::Back => self.go_back(),
            super::BrowserCommand::Forward => self.go_forward(),
            super::BrowserCommand::Reload => self.reload(),
            super::BrowserCommand::Download(url, name) => self.start_download(url, name, None),
            super::BrowserCommand::SaveAs => self.save_as(),
            super::BrowserCommand::Downloads => self.show_downloads(),
            super::BrowserCommand::NewTab => self.new_tab(),
            super::BrowserCommand::NewWindow => self.new_window_requested = true,
            super::BrowserCommand::ActivateTab(index) => self.switch_tab(index),
            super::BrowserCommand::CloseTab(index) => self.close_tab(index),
            super::BrowserCommand::WindowIcon(icon) => {
                self.window_icon = icon;
                self.sync_window_icon();
            }
            super::BrowserCommand::TabIcon(index, icon) => {
                if let Some(tab) = self.tabs.get_mut(index) {
                    tab.icon_override = icon;
                    self.rebuild_chrome();
                }
            }
            super::BrowserCommand::Inspector(visible) => self.set_inspector(visible),
            super::BrowserCommand::Debug(request, reply) => {
                let response = self.handle_debug_command(&request);
                let changed = debug_result_requests_redraw(
                    &dbg_json_str(&request, "cmd").unwrap_or_default(), &response,
                );
                let _ = reply.send(response);
                return changed;
            }
            super::BrowserCommand::Close => self.close_requested = true,
        }
        redraw
    }

    fn drain_debug_commands(&mut self) -> bool {
        let Some(rx) = &self.debug_cmd_rx else {
            return false;
        };
        let mut cmds: Vec<QueuedDebugCommand> = Vec::new();
        while let Ok(pair) = rx.try_recv() {
            cmds.push(pair);
        }
        if !cmds.is_empty() {
            self.commit_window_resize();
        }
        dispatch_debug_queue(cmds, |queued_at, line| {
            let cmd = dbg_json_str(&line, "cmd").unwrap_or_default();
            self.trace_input_timeline(
                "debug_dispatch",
                debug_input_source(&cmd),
                None,
                None,
                queued_at.map(|at| at.elapsed()),
            );
            let resp = self.handle_debug_command(line);
            let command_redraw = debug_result_requests_redraw(&cmd, &resp);
            self.trace_input_timeline(
                "redraw_decision",
                debug_input_source(&cmd),
                None,
                Some(command_redraw),
                None,
            );
            resp
        })
    }

    /// The platform cursor for a CSS cursor image, from a small cache
    /// (a page cycling cursor images reuses or evicts entries). `None` when
    /// the platform cannot make custom cursors or the image is too large, so
    /// the caller falls back to the keyword.
    fn custom_cursor(&mut self, el: &winit::event_loop::ActiveEventLoop, image: &crate::browser_view::CursorImage)
        -> Option<winit::window::CustomCursor> {
        const CUSTOM_CURSOR_CACHE: usize = 8;
        /// Larger cursor bitmaps fall back to the keyword (css-ui-4 §6.1
        /// lets UAs limit cursor size; Chrome uses 128 CSS px).
        const MAX_CURSOR_CSS_PX: f32 = 128.0;
        let resolution = image.resolution.max(f32::MIN_POSITIVE);
        if image.width as f32 / resolution > MAX_CURSOR_CSS_PX || image.height as f32 / resolution > MAX_CURSOR_CSS_PX {
            return None;
        }
        // winit 0.30 makes macOS cursors in points (the RGBA size becomes the
        // NSImage size); other platforms take device pixels.
        let units_per_css_px = if cfg!(target_os = "macos") { 1.0 }
            else { self.window.as_ref().map_or(1.0, |window| window.scale_factor() as f32) };
        let key = (std::sync::Arc::as_ptr(&image.rgba) as usize, image.width, image.height, image.hotspot,
            units_per_css_px.to_bits());
        if let Some(index) = self.custom_cursors.iter().position(|(cached, _)| *cached == key) {
            let entry = self.custom_cursors.remove(index)?;
            let cursor = entry.1.clone();
            self.custom_cursors.push_back(entry);
            return Some(cursor);
        }
        let (rgba, width, height, (hotspot_x, hotspot_y)) = image.for_platform_units(units_per_css_px);
        let source = winit::window::CustomCursor::from_rgba(rgba.into_owned(),
            u16::try_from(width).ok()?, u16::try_from(height).ok()?,
            u16::try_from(hotspot_x).ok()?, u16::try_from(hotspot_y).ok()?).ok()?;
        let cursor = el.create_custom_cursor(source);
        if self.custom_cursors.len() >= CUSTOM_CURSOR_CACHE { self.custom_cursors.pop_front(); }
        self.custom_cursors.push_back((key, cursor.clone()));
        Some(cursor)
    }

    fn on_event(&mut self, el: &winit::event_loop::ActiveEventLoop, event: WindowEvent) -> bool {
        if !matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::CloseRequested | WindowEvent::MouseWheel { .. }) {
            // Input publication and hit testing must observe committed geometry.
            // Wheel delivery uses the last committed scrollports; a queued
            // resize must not block it before scroll priority can be recorded.
            self.commit_window_resize();
        }
        let scale = self
            .platform
            .as_ref()
            .map(Platform::scale_factor)
            .unwrap_or(1.0);
        let position = match &event {
            WindowEvent::CursorMoved { position, .. } => {
                (position.x as f32 / scale, position.y as f32 / scale)
            }
            _ => self.mouse_pos,
        };
        let keyboard = matches!(event, WindowEvent::KeyboardInput { .. });
        if let WindowEvent::KeyboardInput { event, .. } = &event {
            self.modifiers = crate::embedded_window::update_native_modifiers(
                event.physical_key, event.state, self.modifiers, &mut self.pressed_modifiers);
        } else if matches!(event, WindowEvent::Focused(false)) {
            self.pressed_modifiers = 0;
        }
        let suggestion_input = self.url_focused && (self.suggestion_pointer_capture
            || self.address_suggestions.as_ref().is_some_and(|s|s.contains(position.0,position.1)));
        if !suggestion_input && ((keyboard && !self.url_focused)
            || (!keyboard && position.1 >= self.chrome_height && position.0 < self.page_width()))
        {
            super::input::publish(
                &event,
                (position.0, position.1 - self.chrome_height),
                scale,
                self.modifiers,
            );
        }
        // Track modifier keys (Shift, Ctrl) via the renderer
        if matches!(
            event,
            WindowEvent::ModifiersChanged(_) | WindowEvent::Focused(_)
        ) {
            self.tabs[self.active].view.handle_window_event(&event);
        }
        match event {
            WindowEvent::PinchGesture { delta, .. } => {
                let anchor = (self.mouse_pos.0, self.mouse_pos.1 - self.chrome_height);
                let view = &mut self.tabs[self.active].view;
                view.set_visual_zoom(view.visual_zoom() * (1.0 + delta as f32), Some(anchor))
            }
            WindowEvent::PanGesture { .. } if self.tabs[self.active].view.visual_zoom() > 1.0 => {
                self.tabs[self.active].view.handle_window_event(&event);
                true
            }
            WindowEvent::ThemeChanged(_) if self.chrome_appearance.theme == chrome::Theme::System => {
                self.apply_appearance();
                self.sync_settings_pages();
                self.appearance_changed = true;
                true
            }
            WindowEvent::Focused(false) => {
                let menu_closed = self.chrome_menu.take().is_some();
                let suggestions_closed = self.address_suggestions.take().is_some();
                self.suggestion_pointer_capture = false;
                self.address_pointer_capture = false;
                self.address_select_all_click = false;
                self.address_selection_anchor = None;
                self.suggestion_pressed = None;
                self.chrome_menu_pressed = None;
                self.chrome_menu_pointer_capture = false;
                self.modifiers = ModifiersState::empty();
                self.inspect_dragging = false;
                self.inspect_close_pressed = false;
                let changed = self.chrome_renderer.as_mut().is_some_and(|renderer| {
                    renderer
                        .handle_window_event(&WindowEvent::Focused(false), self.chrome_doc.as_mut())
                });
                self.chrome_pixmap_dirty |= changed;
                changed || menu_closed || suggestions_closed
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                false
            }
            WindowEvent::CloseRequested => {
                crate::embedded_window::set_active_window(None);
                self.close_requested = true;
                false
            }

            WindowEvent::Resized(sz) => {
                if let Some(p) = self.platform.as_mut() {
                    p.resize(sz.width, sz.height);
                }
                if let Some(p) = self.platform.as_ref() {
                    self.width = p.logical_width();
                    self.height = p.logical_height();
                }
                self.pending_window_resize = true;
                true
            }

            WindowEvent::ScaleFactorChanged { .. } => {
                if let (Some(window), Some(platform)) = (&self.window, self.platform.as_mut()) {
                    let size = window.inner_size();
                    platform.resize(size.width, size.height);
                    self.width = platform.logical_width();
                    self.height = platform.logical_height();
                }
                self.mouse_pos = (self.mouse_physical.0 / scale, self.mouse_physical.1 / scale);
                self.pending_window_resize = true;
                self.commit_window_resize();
                if self.mouse_pos.1 >= self.chrome_height {
                    self.tabs[self.active]
                        .view
                        .handle_mouse_move(self.mouse_pos.0, self.mouse_pos.1 - self.chrome_height);
                } else {
                    self.tabs[self.active].view.handle_mouse_leave();
                }
                true
            }

            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_physical = (position.x as f32, position.y as f32);
                let sf = self
                    .platform
                    .as_ref()
                    .map(|p| p.scale_factor())
                    .unwrap_or(1.0);
                let (sx, sy) = (position.x as f32 / sf, position.y as f32 / sf);
                self.mouse_pos = (sx, sy);
                if self.address_pointer_capture {
                    if !self.address_select_all_click {
                        if let Some(doc) = self.chrome_doc.as_mut() {
                            doc.process_pointer_motion((sx, sy));
                            if let Some(renderer) = self.chrome_renderer.as_mut() {
                                renderer.place_native_control_caret(doc, (sx, sy), self.address_selection_anchor);
                                renderer.invalidate_display_list();
                            }
                        }
                        self.chrome_pixmap_dirty = true;
                    }
                    return true;
                }
                if self.url_focused && let Some(suggestions)=self.address_suggestions.as_mut()
                    && suggestions.contains(sx,sy) {
                    let hit=suggestions.hit(sx,sy);
                    let changed=suggestions.select(hit);
                    if let Some(window)=&self.window {window.set_cursor(winit::window::CursorIcon::Pointer);}
                    return changed;
                }
                if let Some(menu) = self.chrome_menu.as_mut() {
                    let action = menu.hit(sx, sy, self.width, self.chrome_height);
                    let changed = menu.hover(action);
                    if let Some(window) = &self.window { window.set_cursor(winit::window::CursorIcon::Default); }
                    return changed;
                }
                // Inspector vertical splitter drag
                if self.inspect_dragging {
                    self.inspect_panel_pct = (1.0 - sx / self.width).clamp(0.15, 0.7);
                    // Re-layout page at new width
                    let pw = self.page_width();
                    let ch = self.content_h();
                    self.tabs[self.active].view.resize(pw, ch);
                    return true;
                }
                if self.inspect_mode && sx >= self.page_width() && sy >= self.chrome_height {
                    if let Some(window) = &self.window { window.set_cursor(winit::window::CursorIcon::Default); }
                    return self.tabs[self.active].view.handle_mouse_leave();
                }
                if self.inspect_mode && sy >= self.chrome_height && sx < self.page_width()
                    && self.inspector_panel.as_ref().is_some_and(InspectorPanel::picking) {
                    let node = self.tabs[self.active].view.inspector_node_at(sx, sy - self.chrome_height);
                    if let Some(window) = &self.window { window.set_cursor(winit::window::CursorIcon::Crosshair); }
                    return self.inspector_panel.as_mut().is_some_and(|panel| panel.preview_pick(node));
                }
                if sy >= self.chrome_height {
                    let csy = sy - self.chrome_height;
                    let dpr = self.window.as_ref().map_or(1.0, |window| window.scale_factor() as f32);
                    let (changed, ci, image) = self.tabs[self.active].view
                        .handle_mouse_move_with_cursor_image(sx, csy, Some(dpr));
                    // css-ui-4 §6.1: a loaded cursor image replaces the keyword.
                    let custom = image.and_then(|image| self.custom_cursor(el, &image));
                    if let (Some(w), Some(cursor)) = (&self.window, custom) {
                        w.set_cursor(cursor);
                    } else if let Some(w) = &self.window {
                        use winit::window::CursorIcon;
                        let icon = match ci {
                            crate::CSSCursor::Pointer => CursorIcon::Pointer,
                            crate::CSSCursor::Text => CursorIcon::Text,
                            crate::CSSCursor::Move => CursorIcon::Move,
                            crate::CSSCursor::NotAllowed => CursorIcon::NotAllowed,
                            crate::CSSCursor::Grab => CursorIcon::Grab,
                            crate::CSSCursor::Grabbing => CursorIcon::Grabbing,
                            crate::CSSCursor::ColResize => CursorIcon::ColResize,
                            crate::CSSCursor::RowResize => CursorIcon::RowResize,
                            crate::CSSCursor::Crosshair => CursorIcon::Crosshair,
                            crate::CSSCursor::Help => CursorIcon::Help,
                            crate::CSSCursor::Wait => CursorIcon::Wait,
                            _ => CursorIcon::Default,
                        };
                        w.set_cursor(winit::window::Cursor::Icon(icon));
                    }
                    return changed | self.refresh_link_preview() | self.refresh_tooltip();
                }
                let preview_changed = self.refresh_link_preview() | self.refresh_tooltip();
                let page_changed = self.tabs[self.active].view.handle_mouse_leave();
                if let Some(window) = &self.window {
                    window.set_cursor(if matches!(self.chrome_hit(sx, sy), ChromeHit::UrlBar) {
                        winit::window::CursorIcon::Text
                    } else { winit::window::CursorIcon::Default });
                }
                let chrome_changed = self.chrome_doc.as_mut()
                    .is_some_and(|document| document.process_pointer_motion((sx, sy)));
                if chrome_changed { self.chrome_pixmap_dirty = true; }
                page_changed || chrome_changed || preview_changed
            }

            WindowEvent::CursorLeft { .. } => {
                self.mouse_pos = (-1.0, -1.0);
                self.mouse_physical = (-1.0, -1.0);
                let changed = self.refresh_link_preview() | self.clear_tooltip();
                self.tabs[self.active].view.handle_mouse_leave() || changed
            }

            WindowEvent::MouseInput { state, button, .. } => {
                if self.clear_tooltip() { if let Some(window) = &self.window { window.request_redraw(); } }
                let bt: u8 = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    _ => 0,
                };
                let (sx, sy) = self.mouse_pos;

                if bt == 0 && state == ElementState::Released
                    && self.inspector_panel.as_mut().is_some_and(InspectorPanel::take_pick_release) { return true; }
                if bt == 0 && state == ElementState::Pressed && sy >= self.chrome_height
                    && sx < self.page_width() && self.pick_inspector_element(sx, sy - self.chrome_height) { return true; }

                if state == ElementState::Pressed && sx < self.page_width()
                    && let Some(panel) = self.inspector_panel.as_mut() { panel.blur_editor(); }

                if bt == 0 && self.inspect_close_pressed && state == ElementState::Released {
                    self.inspect_close_pressed = false;
                    if self.inspect_close_hit(sx, sy) { self.set_inspector(false); }
                    return true;
                }
                if bt == 0 && state == ElementState::Pressed && self.chrome_menu.is_none()
                    && self.inspect_close_hit(sx, sy) {
                    self.inspect_close_pressed = true;
                    return true;
                }

                if bt == 0 && (self.address_pointer_capture
                    || (state == ElementState::Pressed && matches!(self.chrome_hit(sx, sy), ChromeHit::UrlBar))) {
                    self.address_pointer_button(state == ElementState::Pressed, (sx, sy));
                    return true;
                }

                if state==ElementState::Pressed && bt==0 && self.url_focused
                    && self.address_suggestions.as_ref().is_some_and(|s|s.contains(sx,sy)) {
                    self.suggestion_pressed=self.address_suggestions.as_ref().and_then(|s|s.hit(sx,sy));
                    self.suggestion_pointer_capture=true;
                    return true;
                }
                if state==ElementState::Released && self.suggestion_pointer_capture {
                    self.suggestion_pointer_capture=false;
                    let pressed=self.suggestion_pressed.take();
                    let released=self.address_suggestions.as_ref().and_then(|s|s.hit(sx,sy));
                    if let Some(index)=pressed.filter(|_|pressed==released) {
                        let url=self.address_suggestions.as_ref().unwrap().url(index).to_string();
                        self.address_suggestions=None;
                        self.navigate(url);
                    }
                    return true;
                }

                if state == ElementState::Pressed && bt == 0 && self.chrome_menu.is_some() {
                    self.chrome_menu_pressed = self.chrome_menu.as_ref()
                        .and_then(|menu| menu.hit(sx, sy, self.width, self.chrome_height));
                    self.chrome_menu_pointer_capture = true;
                    if self.chrome_menu_pressed.is_none() { self.chrome_menu = None; }
                    return true;
                }
                if state == ElementState::Released && self.chrome_menu_pointer_capture {
                    self.chrome_menu_pointer_capture = false;
                    let pressed = self.chrome_menu_pressed.take();
                    let released = self.chrome_menu.as_ref()
                        .and_then(|menu| menu.hit(sx, sy, self.width, self.chrome_height));
                    if let Some(action) = pressed.filter(|_| pressed == released) {
                        self.activate_menu_action(action);
                    }
                    return true;
                }

                if state == ElementState::Pressed {
                    if bt == 2 { self.chrome_menu = None; }
                    // Inspector vertical splitter drag start
                    if self.inspect_mode && bt == 0 {
                        let splitter_x = self.page_width();
                        if (sx - splitter_x).abs() < 5.0 && sy >= self.chrome_height {
                            self.inspect_dragging = true;
                            return true;
                        }
                    }
                    if sy < self.chrome_height {
                        let hit = self.chrome_hit(sx, sy);
                        if bt == 0 {
                            self.activate_chrome_hit(hit);
                        }
                    } else {
                        // Content area
                        if self.url_focused {
                            self.url_focused = false;
                            self.url_text = self.tabs[self.active].url.clone();
                            self.rebuild_chrome();
                        }
                        // If clicking in the inspector panel (right of page)
                        let pw = self.page_width();
                        if self.inspect_mode && sx > pw + 5.0 {
                            let panel_y = sy - self.chrome_height;
                            let panel_x = sx - pw;

                            if bt == 0 { self.inspector_click(panel_x, panel_y); }
                            return true;
                        }
                        let csy = sy - self.chrome_height;
                        if self.tabs[self.active]
                                .view
                                .handle_mouse_button_with_modifiers(
                                    HtmlEventType::MouseDown,
                                    sx,
                                    csy,
                                    bt,
                                    self.modifiers.control_key(),
                                    self.modifiers.shift_key(),
                                    self.modifiers.alt_key(),
                                    self.modifiers.super_key(),
                                )
                        {
                            return true;
                        }
                    }
                    return true;
                } else {
                    // Released
                    if self.inspect_dragging {
                        self.inspect_dragging = false;
                        return true;
                    }
                    if sy >= self.chrome_height && sx <= self.page_width() {
                        let csy = sy - self.chrome_height;
                        self.tabs[self.active]
                            .view
                            .handle_mouse_button_with_modifiers(
                                HtmlEventType::MouseUp,
                                sx,
                                csy,
                                bt,
                                self.modifiers.control_key(),
                                self.modifiers.shift_key(),
                                self.modifiers.alt_key(),
                                self.modifiers.super_key(),
                            );
                        self.open_page_context_menu();
                    }
                    return true;
                }
            }

            WindowEvent::MouseWheel { delta, device_id, phase } => {
                if self.clear_tooltip() { if let Some(window) = &self.window { window.request_redraw(); } }
                if self.chrome_menu.is_some() { return false; }
                if self.address_suggestions.as_ref().is_some_and(|s| s.contains(self.mouse_pos.0, self.mouse_pos.1)) {
                    return false;
                }
                let (_, sy) = self.mouse_pos;
                if sy >= self.chrome_height {
                    let sf = self
                        .platform
                        .as_ref()
                        .map(|p| p.scale_factor())
                        .unwrap_or(1.0);
                    let (dx, dy) = match delta {
                        winit::event::MouseScrollDelta::LineDelta(x, y) => (
                            -x * super::input::WHEEL_LINE_SCROLL_PIXELS,
                            -y * super::input::WHEEL_LINE_SCROLL_PIXELS,
                        ),
                        winit::event::MouseScrollDelta::PixelDelta(p) => {
                            (-(p.x as f32) / sf, -(p.y as f32) / sf)
                        }
                    };
                    if self.inspect_mode && self.mouse_pos.0 >= self.page_width() {
                        return self.inspector_panel.as_mut().is_some_and(|panel|
                            panel.scroll(sy - self.chrome_height, dy));
                    }
                    return self.tabs[self.active].view.handle_wheel(dx, dy);
                }
                let changed = self.chrome_renderer.as_mut().is_some_and(|renderer|
                    renderer.handle_window_event(&WindowEvent::MouseWheel {
                        device_id,
                        delta,
                        phase,
                    }, self.chrome_doc.as_mut()));
                self.chrome_pixmap_dirty |= changed;
                changed
            }

            WindowEvent::KeyboardInput { event, .. } => {
                if self.clear_tooltip() { if let Some(window) = &self.window { window.request_redraw(); } }
                if event.state == ElementState::Pressed && matches!(event.logical_key, Key::Named(NamedKey::Escape))
                    && self.inspector_panel.as_ref().is_some_and(InspectorPanel::picking) {
                    if let Some(panel) = self.inspector_panel.as_mut() { panel.cancel_pick(); }
                    return true;
                }
                if self.chrome_menu.is_some() {
                    if event.state == ElementState::Pressed {
                        match event.logical_key {
                            Key::Named(NamedKey::Escape) | Key::Named(NamedKey::Tab) => self.chrome_menu = None,
                            Key::Named(NamedKey::ArrowDown) => self.chrome_menu.as_mut().unwrap().move_selection(true),
                            Key::Named(NamedKey::ArrowUp) => self.chrome_menu.as_mut().unwrap().move_selection(false),
                            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                                if let Some(action) = self.chrome_menu.as_ref().and_then(chrome::BrowserMenu::selected_action) {
                                    self.activate_menu_action(action);
                                }
                            }
                            _ => {}
                        }
                    }
                    return true;
                }
                if event.state != ElementState::Pressed {
                    if self.inspect_mode && !self.url_focused && self.inspector_panel.as_ref().is_some_and(InspectorPanel::editor_focused) {
                        let action = self.inspector_panel.as_mut().and_then(|panel| panel.keyboard(
                            crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers)));
                        self.inspector_action(action);
                        return true;
                    }
                    if self.url_focused {
                        return false;
                    }
                    return self.tabs[self.active].view.handle_keyboard_event(
                        crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers));
                }
                if self.inspect_mode && !self.url_focused
                    && !matches!(event.logical_key, Key::Named(NamedKey::F12))
                    && self.inspector_panel.as_ref().is_some_and(InspectorPanel::editor_focused) {
                    let action = self.inspector_panel.as_mut().and_then(|panel| panel.keyboard(
                        crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers)));
                    self.inspector_action(action);
                    if let Key::Character(_) = &event.logical_key
                        && !self.modifiers.control_key() && !self.modifiers.super_key()
                    {
                        let mut payload = crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers);
                        payload.event_type = "keypress".into();
                        let action = self.inspector_panel.as_mut().and_then(|panel| panel.keyboard(payload));
                        self.inspector_action(action);
                    }
                    return true;
                }
                if let Some(shortcut) = super::input::download_shortcut(&event.logical_key, self.modifiers) {
                    if !event.repeat {
                        match shortcut {
                            super::input::DownloadShortcut::SaveAs => self.save_as(),
                            super::input::DownloadShortcut::Manager => self.show_downloads(),
                        }
                    }
                    return true;
                }
                if self.modifiers.control_key() || self.modifiers.super_key() {
                    if let Key::Character(ch) = &event.logical_key {
                        if ch.eq_ignore_ascii_case("n") {
                            if !event.repeat { self.new_window_requested = true; }
                            return true;
                        }
                        if ch.eq_ignore_ascii_case("l") {
                            self.focus_address();
                            return true;
                        }
                        if ch.eq_ignore_ascii_case("t") && self.chrome_settings.tabs {
                            self.new_tab();
                            return true;
                        }
                        if ch.eq_ignore_ascii_case("w") && self.chrome_settings.tabs {
                            self.close_tab(self.active);
                            return true;
                        }
                    }
                }
                if self.url_focused {
                    if let Key::Named(key)=&event.logical_key {
                        let name=match key {NamedKey::ArrowDown=>"ArrowDown",NamedKey::ArrowUp=>"ArrowUp",
                            NamedKey::Escape=>"Escape",NamedKey::Tab=>"Tab",_=>""};
                        if self.address_completion_key(name) {return true;}
                    }
                    match &event.logical_key {
                        Key::Named(NamedKey::Enter) => {
                            self.navigate_address();
                        }
                        Key::Named(NamedKey::Escape) => {
                            self.url_focused = false;
                            self.url_text = self.tabs[self.active].url.clone();
                            self.rebuild_chrome();
                        }
                        key => {
                            let code = match key {
                                Key::Named(NamedKey::Backspace) => 8,
                                Key::Named(NamedKey::Delete) => 46,
                                Key::Named(NamedKey::ArrowLeft) => 37,
                                Key::Named(NamedKey::ArrowRight) => 39,
                                Key::Named(NamedKey::Home) => 36,
                                Key::Named(NamedKey::End) => 35,
                                _ => 0,
                            };
                            let text = match key {
                                Key::Character(text) => Some(text.as_str()),
                                _ => None,
                            };
                            if let Some(text) = text {
                                for ch in text.chars() {
                                    self.edit_address(
                                        code,
                                        Some(ch),
                                        self.modifiers.control_key(),
                                        self.modifiers.shift_key(),
                                        self.modifiers.alt_key(),
                                        self.modifiers.super_key(),
                                    );
                                }
                            } else {
                                self.edit_address(
                                    code,
                                    None,
                                    self.modifiers.control_key(),
                                    self.modifiers.shift_key(),
                                    self.modifiers.alt_key(),
                                    self.modifiers.super_key(),
                                );
                            }
                        }
                    }
                    return true;
                }
                // Global shortcuts
                match &event.logical_key {
                    Key::Named(NamedKey::BrowserBack) => {
                        self.go_back();
                        return true;
                    }
                    Key::Named(NamedKey::BrowserForward) => {
                        self.go_forward();
                        return true;
                    }
                    Key::Named(NamedKey::BrowserRefresh) => {
                        self.reload();
                        return true;
                    }
                    Key::Named(NamedKey::F12) => {
                        self.set_inspector(!self.inspect_mode);
                        return true;
                    }
                    Key::Named(NamedKey::Escape) if self.inspect_mode => {
                        self.set_inspector(false);
                        return true;
                    }
                    _ => {}
                }
                // Route keyboard input through the browser view. The shell
                // translates platform keys; webcore owns focused controls.
                let ch = match &event.logical_key {
                    Key::Character(s) => s.chars().next(),
                    Key::Named(NamedKey::Space) => Some(' '),
                    Key::Named(NamedKey::Tab) => Some('\t'),
                    _ => None,
                };
                let (_, _, kc) = crate::embedded_window::physical_key_fields(&event.logical_key, event.physical_key);
                let kc = kc as u32;
                if kc != 0 || ch.is_some() {
                    let effective_kc = if kc != 0 {
                        kc
                    } else {
                        ch.unwrap_or(' ') as u32
                    };
                    let mut payload = crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers);
                    payload.key_code = effective_kc;
                    let mut changed = self.tabs[self.active].view.handle_keyboard_event(payload);
                    if ch.is_some_and(|ch| !ch.is_control())
                        && !self.modifiers.control_key()
                        && !self.modifiers.super_key()
                    {
                        let mut payload = crate::embedded_window::native_keyboard_dom_event(&event, self.modifiers);
                        payload.key_code = effective_kc;
                        payload.event_type = "keypress".into();
                        changed |= self.tabs[self.active].view.handle_keyboard_event(payload);
                    }
                    return changed;
                }
                false
            }

            WindowEvent::RedrawRequested => {
                self.draw();
                false
            }

            _ => false,
        }
    }
}

// ─── Helper functions ─────────────────────────────────────────────────────────

/// Return a deterministic accent color for a domain from a curated palette.
pub(super) fn domain_color(url: &str) -> &'static str {
    const PALETTE: &[&str] = &[
        "#4285F4", "#EA4335", "#34A853", "#FBBC05", "#FF6D00", "#7C4DFF", "#00BCD4", "#E91E63",
        "#795548", "#5E81AC", "#3F51B5", "#009688", "#FF5722", "#8BC34A", "#CE422B",
    ];
    let d = extract_domain(url);
    let h = d.bytes().fold(5381usize, |a, b| {
        a.wrapping_mul(33).wrapping_add(b as usize)
    });
    PALETTE[h % PALETTE.len()]
}

/// First letter of the domain, uppercased — used as a favicon substitute.
pub(super) fn domain_letter(url: &str) -> String {
    if url == NEW_TAB_URL || url.starts_with("about:") || url.is_empty() {
        return "+".to_string();
    }
    extract_domain(url)
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

/// Generate a small color swatch if the value looks like a color.
fn extract_domain(url: &str) -> &str {
    let s = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("file://");
    s.split('/').next().unwrap_or(s)
}

fn logical_page_viewport(width: f32, height: f32, chrome: f32, inspector: Option<f32>) -> (f32, f32) {
    let width = inspector.map_or(width, |panel| (width * (1.0 - panel)).max(100.0));
    (width, (height - chrome).max(0.0))
}

fn pending_presentation_deadline(
    prepared: Option<std::time::Instant>, now: std::time::Instant,
) -> Option<std::time::Instant> {
    let deadline = prepared? + std::time::Duration::from_millis(16);
    (now < deadline).then_some(deadline)
}

/// Strip scheme for display; return empty string for new-tab / about pages.
fn pretty_url(url: &str) -> String {
    if url == NEW_TAB_URL || url.starts_with("about:") || url.is_empty() {
        return String::new();
    }
    let s = url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    escape_html(s.trim_end_matches('/'))
}

/// Normalise a user-typed string into a full URL.
fn normalize_url(s: String) -> String {
    let s = s.trim().to_string();
    if s.is_empty() {
        return NEW_TAB_URL.to_string();
    }
    if s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("file://")
        || s.starts_with("about:")
    {
        return s;
    }
    if !s.chars().any(char::is_whitespace) {
        if let Ok(local) = reqwest::Url::parse(&format!("http://{s}")) {
            let loopback = local.host_str().is_some_and(|host| {
                host == "localhost"
                    || host.ends_with(".localhost")
                    || host
                        .trim_matches(['[', ']'])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|address| address.is_loopback())
            });
            if loopback {
                return format!("http://{s}");
            }
        }
    }
    // Looks like a hostname?
    if !s.chars().any(char::is_whitespace) && s.contains('.') {
        return format!("https://{s}");
    }
    // Search query
    let mut search = reqwest::Url::parse("https://duckduckgo.com/").expect("valid search URL");
    search.query_pairs_mut().append_pair("q", &s);
    search.into()
}

pub(super) fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
