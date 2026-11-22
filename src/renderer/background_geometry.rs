//! Background positioning and painting areas, independent of image sampling.
//!
//! Principal boxes are untransformed layout-space rectangles. Offsets describe
//! scrolling already applied by ancestors; the viewport is in paint space.

use crate::types::{BackgroundAttachment, BackgroundClip, Rect};

#[derive(Clone, Copy, Debug)]
pub(crate) struct BackgroundGeometryInput {
    /// Content, padding, and border boxes, in that order.
    pub principal: (Rect, Rect, Rect),
    pub ancestor_offset: (f32, f32),
    /// Signed offsets, including negative scrollLeft in RTL scroll containers.
    pub own_scroll: (f32, f32),
    /// Content overflow dimensions, excluding padding and border.
    pub content_overflow: (f32, f32),
    /// Physical axes whose scroll origin is the right or bottom edge
    /// (`WebCore::scroll_origin_reversed`): overflow there grows toward the
    /// left or top, so a local background's overflow area does too.
    pub reversed: (bool, bool),
    /// Hidden/auto/scroll owners, not overflow:visible or overflow:clip.
    pub scroll_container: bool,
    pub viewport: Rect,
    pub attachment: BackgroundAttachment,
    pub origin: BackgroundClip,
    pub clip: BackgroundClip,
    /// A transform applies to the element itself or an ancestor.
    pub transform_capture: bool,
    /// Canvas coverage in layout space; principal boxes must be the root's
    /// boxes, also when the background properties came from the HTML body.
    pub canvas_area: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BackgroundGeometry {
    pub used_attachment: BackgroundAttachment,
    /// Positioning area for background-size, position, and repeat.
    pub origin: Rect,
    /// Painting area, distinct from both the positioning area and scrollport.
    /// Text clipping still requires the caller's glyph mask.
    pub painting_clip: Rect,
    /// Stationary padding-box clip for a local scrolling background. Its
    /// corner radii come from the principal padding box, not the overflow box.
    pub stationary_scrollport: Option<Rect>,
}

fn offset(rect: Rect, scroll: (f32, f32)) -> Rect {
    Rect::new(rect.x - scroll.0, rect.y - scroll.1, rect.w, rect.h)
}

fn area(boxes: (Rect, Rect, Rect), edge: BackgroundClip) -> Rect {
    match edge {
        BackgroundClip::ContentBox => boxes.0,
        BackgroundClip::PaddingBox => boxes.1,
        BackgroundClip::BorderBox | BackgroundClip::Text | BackgroundClip::BorderArea
            | BackgroundClip::BorderAreaText => boxes.2,
    }
}

fn overflow_boxes(input: &BackgroundGeometryInput) -> (Rect, Rect, Rect) {
    let (content, padding, border) = input.principal;
    let width = input.content_overflow.0.max(content.w);
    let height = input.content_overflow.1.max(content.h);
    // Preserve each physical edge: overflow grows toward the content end,
    // rather than scaling padding or borders with the background image.
    let padding_width = (content.x - padding.x).max(0.0)
        + (padding.right() - content.right()).max(0.0);
    let padding_height = (content.y - padding.y).max(0.0)
        + (padding.bottom() - content.bottom()).max(0.0);
    let border_width = (padding.x - border.x).max(0.0)
        + (border.right() - padding.right()).max(0.0);
    let border_height = (padding.y - border.y).max(0.0)
        + (border.bottom() - padding.bottom()).max(0.0);
    // A reversed scroll origin overflows toward the left or top (WPT
    // `local-attachment-rtl-scroll`): the far edge stays put instead.
    let grow_x = if input.reversed.0 { width - content.w } else { 0.0 };
    let grow_y = if input.reversed.1 { height - content.h } else { 0.0 };
    (
        Rect::new(content.x - grow_x, content.y - grow_y, width, height),
        Rect::new(padding.x - grow_x, padding.y - grow_y, width + padding_width, height + padding_height),
        Rect::new(border.x - grow_x, border.y - grow_y, width + padding_width + border_width,
            height + padding_height + border_height),
    )
}

pub(crate) fn resolve_background_geometry(input: BackgroundGeometryInput) -> BackgroundGeometry {
    // Transforms 1: transformed non-canvas fixed backgrounds use scroll;
    // propagated canvas backgrounds ignore root/source transforms.
    let used_attachment = if input.attachment == BackgroundAttachment::Fixed
        && input.transform_capture && input.canvas_area.is_none()
    {
        BackgroundAttachment::Scroll
    } else { input.attachment };
    let local = used_attachment == BackgroundAttachment::Local && input.scroll_container;
    let boxes = if local { overflow_boxes(&input) } else { input.principal };
    let image_offset = if local {
        (input.ancestor_offset.0 + input.own_scroll.0,
            input.ancestor_offset.1 + input.own_scroll.1)
    } else { input.ancestor_offset };
    // Backgrounds 3: fixed ignores background-origin and uses the ICB. It
    // does not change the element's physical background painting area.
    let origin = if used_attachment == BackgroundAttachment::Fixed {
        input.viewport
    } else { offset(area(boxes, input.origin), image_offset) };
    // Backgrounds 3 permits local border-box clipping to be padding-box
    // clipping, since scrollable overflow does not include the border area.
    let clip_edge = if local && input.clip == BackgroundClip::BorderBox {
        BackgroundClip::PaddingBox
    } else { input.clip };
    let painting_clip = if let Some(canvas) = input.canvas_area {
        offset(canvas, input.ancestor_offset)
    } else { offset(area(boxes, clip_edge), image_offset) };
    BackgroundGeometry {
        used_attachment,
        origin,
        painting_clip,
        stationary_scrollport: (local && input.canvas_area.is_none())
            .then(|| offset(input.principal.1, input.ancestor_offset)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> BackgroundGeometryInput {
        BackgroundGeometryInput {
            principal: (Rect::new(110.0, 220.0, 100.0, 50.0),
                Rect::new(100.0, 200.0, 130.0, 90.0),
                Rect::new(97.0, 196.0, 138.0, 100.0)),
            ancestor_offset: (7.0, 11.0),
            own_scroll: (9.0, 13.0),
            content_overflow: (300.0, 160.0),
            reversed: (false, false),
            scroll_container: true,
            viewport: Rect::new(0.0, 0.0, 640.0, 480.0),
            attachment: BackgroundAttachment::Scroll,
            origin: BackgroundClip::PaddingBox,
            clip: BackgroundClip::BorderBox,
            transform_capture: false,
            canvas_area: None,
        }
    }

    #[test]
    fn scroll_preserves_principal_boxes_independently_of_own_scroll_and_overflow() {
        for origin in [BackgroundClip::ContentBox, BackgroundClip::PaddingBox, BackgroundClip::BorderBox] {
            for clip in [BackgroundClip::ContentBox, BackgroundClip::PaddingBox, BackgroundClip::BorderBox, BackgroundClip::Text] {
                let source = BackgroundGeometryInput { origin, clip, ..input() };
                let actual = resolve_background_geometry(source);
                assert_eq!(actual.used_attachment, BackgroundAttachment::Scroll);
                assert_eq!(actual.origin, offset(area(source.principal, origin), source.ancestor_offset));
                assert_eq!(actual.painting_clip, offset(area(source.principal, clip), source.ancestor_offset));
                assert_eq!(actual.stationary_scrollport, None);
            }
        }
    }

    #[test]
    fn fixed_uses_viewport_icb_but_keeps_physical_element_clip() {
        for origin in [BackgroundClip::ContentBox, BackgroundClip::PaddingBox, BackgroundClip::BorderBox] {
            let source = BackgroundGeometryInput { attachment: BackgroundAttachment::Fixed, origin, ..input() };
            let actual = resolve_background_geometry(source);
            assert_eq!(actual.used_attachment, BackgroundAttachment::Fixed);
            assert_eq!(actual.origin, source.viewport);
            assert_eq!(actual.painting_clip, Rect::new(90.0, 185.0, 138.0, 100.0));
            assert_eq!(actual.stationary_scrollport, None);
        }
    }

    #[test]
    fn transformed_fixed_uses_scroll_without_changing_specified_attachment() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Fixed, transform_capture: true, ..input()
        };
        let actual = resolve_background_geometry(source);
        let reference = resolve_background_geometry(BackgroundGeometryInput {
            attachment: BackgroundAttachment::Scroll, ..source
        });
        assert_eq!(actual, reference);
        assert_eq!(source.attachment, BackgroundAttachment::Fixed);
    }

    #[test]
    fn canvas_fixed_ignores_transform_capture_and_uses_canvas_coverage() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Fixed, transform_capture: true,
            canvas_area: Some(Rect::new(0.0, 0.0, 1200.0, 1800.0)), ..input()
        };
        let actual = resolve_background_geometry(source);
        assert_eq!(actual.used_attachment, BackgroundAttachment::Fixed);
        assert_eq!(actual.origin, source.viewport);
        assert_eq!(actual.painting_clip, Rect::new(-7.0, -11.0, 1200.0, 1800.0));
        assert_eq!(actual.stationary_scrollport, None);
    }

    #[test]
    fn canvas_scroll_positions_against_root_box_not_canvas_extent() {
        let source = BackgroundGeometryInput {
            canvas_area: Some(Rect::new(0.0, 0.0, 1200.0, 1800.0)),
            transform_capture: true, ..input()
        };
        let actual = resolve_background_geometry(source);
        assert_eq!(actual.origin, Rect::new(93.0, 189.0, 130.0, 90.0));
        assert_eq!(actual.painting_clip, Rect::new(-7.0, -11.0, 1200.0, 1800.0));
    }

    #[test]
    fn local_expands_content_and_preserves_asymmetric_padding_and_border() {
        let expected_origins = [
            (BackgroundClip::ContentBox, Rect::new(94.0, 196.0, 300.0, 160.0)),
            (BackgroundClip::PaddingBox, Rect::new(84.0, 176.0, 330.0, 200.0)),
            (BackgroundClip::BorderBox, Rect::new(81.0, 172.0, 338.0, 210.0)),
        ];
        for (origin, expected) in expected_origins {
            let source = BackgroundGeometryInput { attachment: BackgroundAttachment::Local, origin, ..input() };
            let actual = resolve_background_geometry(source);
            assert_eq!(actual.used_attachment, BackgroundAttachment::Local);
            assert_eq!(actual.origin, expected);
            assert_eq!(actual.painting_clip, Rect::new(84.0, 176.0, 330.0, 200.0));
            assert_eq!(actual.stationary_scrollport, Some(Rect::new(93.0, 189.0, 130.0, 90.0)));
        }
    }

    #[test]
    fn local_content_clip_moves_but_scrollport_stays_stationary() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Local, clip: BackgroundClip::ContentBox, ..input()
        };
        let before = resolve_background_geometry(source);
        let after = resolve_background_geometry(BackgroundGeometryInput {
            own_scroll: (29.0, 43.0), ..source
        });
        assert_eq!(before.painting_clip, Rect::new(94.0, 196.0, 300.0, 160.0));
        assert_eq!(after.painting_clip, offset(before.painting_clip, (20.0, 30.0)));
        assert_eq!(after.origin, offset(before.origin, (20.0, 30.0)));
        assert_eq!(after.stationary_scrollport, before.stationary_scrollport);
    }

    #[test]
    fn local_small_overflow_and_negative_rtl_scroll_preserve_content_minimum() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Local, origin: BackgroundClip::ContentBox,
            content_overflow: (20.0, 10.0), own_scroll: (-5.0, -8.0), ..input()
        };
        let actual = resolve_background_geometry(source);
        assert_eq!(actual.origin, Rect::new(108.0, 217.0, 100.0, 50.0));
        assert_eq!(actual.painting_clip, Rect::new(98.0, 197.0, 130.0, 90.0));
        assert_eq!(actual.stationary_scrollport, Some(Rect::new(93.0, 189.0, 130.0, 90.0)));
    }

    #[test]
    fn local_without_scrolling_mechanism_does_not_expand_or_apply_own_offset() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Local, scroll_container: false, ..input()
        };
        let actual = resolve_background_geometry(source);
        let scroll = resolve_background_geometry(BackgroundGeometryInput {
            attachment: BackgroundAttachment::Scroll, ..source
        });
        assert_eq!(actual.used_attachment, BackgroundAttachment::Local);
        assert_eq!(actual.origin, scroll.origin);
        assert_eq!(actual.painting_clip, scroll.painting_clip);
        assert_eq!(actual.stationary_scrollport, None);
    }

    #[test]
    fn fractional_scroll_is_not_rounded_or_accumulated() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Local, ancestor_offset: (0.25, 0.5),
            own_scroll: (0.125, 0.75), ..input()
        };
        let actual = resolve_background_geometry(source);
        assert_eq!(actual.origin, Rect::new(99.625, 198.75, 330.0, 200.0));
        assert_eq!(actual.stationary_scrollport, Some(Rect::new(99.75, 199.5, 130.0, 90.0)));
        assert_eq!(resolve_background_geometry(source), actual);
    }

    /// An RTL scroller's overflow lies left of its content box and its
    /// `scrollLeft` runs over [-overflow, 0]: at 0 the local background shows
    /// its right end, at the minimum its left end.
    #[test]
    fn reversed_scroll_origin_grows_the_local_overflow_area_backwards() {
        let source = BackgroundGeometryInput {
            attachment: BackgroundAttachment::Local, reversed: (true, false),
            own_scroll: (0.0, 0.0), ancestor_offset: (0.0, 0.0), ..input()
        };
        let at_origin = resolve_background_geometry(source);
        // Padding box 130 wide, overflow 300 + 30 padding: 200 extra to the left.
        assert_eq!(at_origin.origin, Rect::new(-100.0, 200.0, 330.0, 90.0 + 110.0));
        let scrolled = resolve_background_geometry(BackgroundGeometryInput { own_scroll: (-200.0, 0.0), ..source });
        assert_eq!(scrolled.origin.x, 100.0);
        assert_eq!(scrolled.origin.right(), 430.0);
    }
}
