//! css-transitions-2 §3: stored discrete keyword longhands without a CSSOM
//! serializer of their own (`scroll-snap-type`, `scroll-snap-align`,
//! `overscroll-behavior-x/-y`, css-scroll-snap-1 §5-6 and css-overscroll-1
//! §2, "Animation type: discrete") snapshot from storage and flip at eased
//! halfway only under `allow-discrete`; a `normal` transition starts nothing.

use std::time::{Duration, Instant};

const CASES: [(&str, &str, &str); 5] = [
    ("scroll-snap-type", "none", "x mandatory"),
    ("scroll-snap-type", "y", "both"),
    ("scroll-snap-align", "start", "end center"),
    ("overscroll-behavior-x", "auto", "contain"),
    ("overscroll-behavior-y", "contain", "none"),
];

fn read(doc: &crate::types::Document, id: u32, property: &str) -> String {
    doc.animation_overrides.get(&id)
        .and_then(|values| values.iter().find(|(name, _)| name == property))
        .map(|(_, value)| value.clone())
        .or_else(|| crate::types::animation_helpers::transition_before_change_value(
            doc.get_computed_style(id)?, property))
        .unwrap_or_default()
}

#[test]
fn scroll_snap_and_overscroll_keywords_flip_halfway_only_with_allow_discrete() {
    for behavior in ["allow-discrete", "normal"] {
        let mut html = format!("<style>.d{{transition:all 1s linear {behavior}}}</style>");
        for (index, (property, from, _)) in CASES.iter().enumerate() {
            html.push_str(&format!("<div id=d{index} class=d style=\"{property}:{from}\">x</div>"));
        }
        let mut doc = crate::parse_html(&html);
        crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        let ids: Vec<u32> = (0..CASES.len()).map(|i| doc.get_element_by_id(&format!("d{i}")).unwrap()).collect();
        for (index, (property, from, _)) in CASES.iter().enumerate() {
            assert_eq!(read(&doc, ids[index], property), *from, "{property} computed");
        }
        for (index, (property, _, to)) in CASES.iter().enumerate() {
            crate::css::apply_property(std::sync::Arc::make_mut(
                &mut doc.get_box_by_id_mut(ids[index]).unwrap().style), property, to);
        }
        doc.sync_transitions(start);
        let running = ids.iter().filter(|id| doc.transition_states.contains_key(id)).count();
        if behavior == "normal" {
            assert_eq!(running, 0, "normal transitions skip discrete properties");
            continue;
        }
        assert_eq!(running, CASES.len());
        doc.tick_animations(start + Duration::from_millis(300));
        for (index, (property, from, _)) in CASES.iter().enumerate() {
            assert_eq!(read(&doc, ids[index], property), *from, "{property} at 30%");
        }
        doc.tick_animations(start + Duration::from_millis(600));
        for (index, (property, _, to)) in CASES.iter().enumerate() {
            assert_eq!(read(&doc, ids[index], property), *to, "{property} at 60%");
        }
    }
}
