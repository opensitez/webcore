use crate::renderer::raster_guard::CheckedInvert;
use super::display_list::ImageRef;
use crate::types::{ImageRendering, Rect};
use tiny_skia::{FilterQuality, Mask, Pixmap, PixmapPaint, PixmapRef, Point, Transform};

const SAMPLING_TILE_SIZE: u32 = 256;

/// Default replay retains its existing fast paths. Explicit policies use this
/// common sampler, including a virtual nearest-neighbor intermediate grid for
/// CSS Images' two-stage pixelated scaling.
pub(crate) fn draw_image(
    target: &mut Pixmap,
    data: &ImageRef,
    rect: Rect,
    transform: Transform,
    mask: Option<&Mask>,
) {
    draw_image_with_paint(target, data, rect, transform, mask, PixmapPaint::default());
}

pub(crate) fn draw_image_with_paint(
    target: &mut Pixmap, data: &ImageRef, rect: Rect, transform: Transform,
    mask: Option<&Mask>, base_paint: PixmapPaint,
) {
    let (width, height) = data.dimensions();
    draw_image_region(target, data, Rect::new(0.0,0.0,width as f32,height as f32),
        rect, transform, mask, base_paint);
}

pub(crate) fn draw_image_region(
    target: &mut Pixmap, data: &ImageRef, region: Rect, rect: Rect, transform: Transform,
    mask: Option<&Mask>, base_paint: PixmapPaint,
) {
    let (rgba, width, height) = data.parts();
    let Some(source) = PixmapRef::from_bytes(rgba, width, height) else { return };
    if rect.w <= 0.0 || rect.h <= 0.0 || region.w <= 0.0 || region.h <= 0.0 { return; }
    let mapping = transform.pre_translate(rect.x, rect.y)
        .pre_scale(rect.w / region.w, rect.h / region.h).pre_translate(-region.x,-region.y);
    let mode = data.rendering();
    if mode != ImageRendering::Pixelated {
        let quality = match mode {
            ImageRendering::CrispEdges | ImageRendering::WebkitOptimizeContrast | ImageRendering::OptimizeSpeed => FilterQuality::Nearest,
            ImageRendering::HighQuality | ImageRendering::OptimizeQuality => FilterQuality::Bicubic,
            _ => FilterQuality::Bilinear,
        };
        if region == Rect::new(0.0,0.0,width as f32,height as f32) {
            target.draw_pixmap(0, 0, source, &PixmapPaint { quality, ..base_paint }, mapping, mask);
        } else if let Some(bounds) = tiny_skia::Rect::from_xywh(region.x,region.y,region.w,region.h) {
            let paint = tiny_skia::Paint {
                shader: tiny_skia::Pattern::new(source,tiny_skia::SpreadMode::Pad,quality,base_paint.opacity,Transform::identity()),
                blend_mode: base_paint.blend_mode, anti_alias: false, ..Default::default()
            };
            target.fill_rect(bounds,&paint,mapping,mask);
        }
        return;
    }
    let Some(inverse) = mapping.checked_invert() else { return };
    let scale_x = mapping.sx.hypot(mapping.ky);
    let scale_y = mapping.kx.hypot(mapping.sy);
    let factors = (scale_x.round().max(1.0), scale_y.round().max(1.0));
    if !scale_x.is_finite() || !scale_y.is_finite() { return; }
    let mut corners = [Point::from_xy(region.x,region.y),Point::from_xy(region.x+region.w,region.y),
        Point::from_xy(region.x,region.y+region.h),Point::from_xy(region.x+region.w,region.y+region.h)];
    mapping.map_points(&mut corners);
    if corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) { return; }
    let left = corners.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor().max(0.0) as u32;
    let top = corners.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor().max(0.0) as u32;
    let right = (corners.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil().max(0.0) as u32).min(target.width());
    let bottom = (corners.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil().max(0.0) as u32).min(target.height());
    if left >= right || top >= bottom { return; }
    let Some(mut tile) = Pixmap::new(SAMPLING_TILE_SIZE.min(right-left), SAMPLING_TILE_SIZE.min(bottom-top)) else { return };
    for y in (top..bottom).step_by(tile.height() as usize) {
        for x in (left..right).step_by(tile.width() as usize) {
            tile.fill(tiny_skia::Color::TRANSPARENT);
            for row in 0..tile.height().min(bottom-y) {
                let mut p = Point::from_xy(x as f32 + 0.5, (y+row) as f32 + 0.5);
                inverse.map_point(&mut p);
                for col in 0..tile.width().min(right-x) {
                    if p.x >= region.x && p.x < region.x+region.w && p.y >= region.y && p.y < region.y+region.h {
                        let pixel = pixelated_sample(rgba, width, height, p.x, p.y, factors);
                        let offset = ((row * tile.width() + col) * 4) as usize;
                        tile.data_mut()[offset..offset+4].copy_from_slice(&pixel);
                    }
                    p.x += inverse.sx;
                    p.y += inverse.ky;
                }
            }
            target.draw_pixmap(x as i32, y as i32, tile.as_ref(), &base_paint, Transform::identity(), mask);
        }
    }
}

fn pixelated_sample(rgba: &[u8], width: u32, height: u32, x: f32, y: f32, factors: (f32, f32)) -> [u8; 4] {
    fn axis(position: f32, factor: f32, size: u32) -> (usize, usize, f32) {
        let virtual_position = position * factor - 0.5;
        let start = virtual_position.floor();
        let index = |v: f32| (v / factor).floor().clamp(0.0, (size-1) as f32) as usize;
        (index(start), index(start+1.0), virtual_position-start)
    }
    let (x0, x1, fx) = axis(x, factors.0, width);
    let (y0, y1, fy) = axis(y, factors.1, height);
    let at = |x, y, channel| rgba[(y * width as usize + x)*4 + channel] as f32;
    std::array::from_fn(|channel| {
        let a = at(x0, y0, channel)*(1.0-fx) + at(x1, y0, channel)*fx;
        let b = at(x0, y1, channel)*(1.0-fx) + at(x1, y1, channel)*fx;
        (a*(1.0-fy)+b*fy).round().clamp(0.0,255.0) as u8
    })
}

/// Allocation-free counterpart of draw_image's source filters. Callers retain
/// the source bounds and apply geometric coverage separately, exactly once.
pub(crate) fn sample_background_pixel(rgba: &[u8], width: u32, height: u32,
    x: f32, y: f32, scale: (f32, f32), mode: ImageRendering) -> [u8; 4] {
    let at = |x: f32, y: f32, channel: usize| {
        let x = x.floor().clamp(0.0, (width - 1) as f32) as usize;
        let y = y.floor().clamp(0.0, (height - 1) as f32) as usize;
        rgba[(y * width as usize + x) * 4 + channel] as f32
    };
    match mode {
        ImageRendering::CrispEdges | ImageRendering::WebkitOptimizeContrast | ImageRendering::OptimizeSpeed =>
            std::array::from_fn(|channel| at(x, y, channel) as u8),
        ImageRendering::Pixelated => pixelated_sample(rgba, width, height, x, y,
            (scale.0.round().max(1.0), scale.1.round().max(1.0))),
        ImageRendering::HighQuality | ImageRendering::OptimizeQuality => {
            // The same Mitchell kernel and channel clamp as tiny-skia.
            let weights = |t: f32| {
                let near = |t: f32| t * (t * (-21.0 / 18.0 * t + 27.0 / 18.0) + 9.0 / 18.0) + 1.0 / 18.0;
                let far = |t: f32| t * t * (7.0 / 18.0 * t - 6.0 / 18.0);
                [far(1.0 - t), near(1.0 - t), near(t), far(t)]
            };
            let wx = weights((x + 0.5).fract());
            let wy = weights((y + 0.5).fract());
            let mut sum = [0.0_f32; 4];
            for (j, wy) in wy.into_iter().enumerate() {
                for (i, wx) in wx.into_iter().enumerate() {
                    for (channel, sum) in sum.iter_mut().enumerate() {
                        *sum += at(x - 1.5 + i as f32, y - 1.5 + j as f32, channel) * wx * wy;
                    }
                }
            }
            std::array::from_fn(|channel| sum[channel].clamp(0.0, 255.0).round() as u8)
        }
        _ => pixelated_sample(rgba, width, height, x, y, (1.0, 1.0)),
    }
}

/// Borrowed, validated once per bitmap-mask layer; sampling never allocates.
pub(crate) struct MaskSampler<'a> {
    rgba: &'a [u8],
    width: u32,
    height: u32,
    scale: (f32, f32),
    mode: ImageRendering,
}

impl<'a> MaskSampler<'a> {
    pub(crate) fn new(data: &'a ImageRef, scale: (f32, f32)) -> Option<Self> {
        let (rgba, width, height) = data.parts();
        if width == 0 || height == 0 { return None; }
        PixmapRef::from_bytes(rgba, width, height)?;
        let mode = data.rendering();
        let scale = if mode == ImageRendering::Pixelated {
            (scale.0.round().max(1.0), scale.1.round().max(1.0))
        } else { scale };
        Some(Self { rgba, width, height, scale, mode })
    }

    pub(crate) fn alpha(&self, x: f32, y: f32, luminance: bool) -> u32 {
        let pixel = if self.mode == ImageRendering::Pixelated {
            pixelated_sample(self.rgba, self.width, self.height, x, y, self.scale)
        } else {
            sample_background_pixel(self.rgba, self.width, self.height,
                x, y, self.scale, self.mode)
        };
        if luminance {
            // Source RGB is premultiplied: do not apply alpha a second time.
            (u32::from(pixel[0]) * 2126 + u32::from(pixel[1]) * 7152
                + u32::from(pixel[2]) * 722 + 5000) / 10_000
        } else { u32::from(pixel[3]) }
    }

    pub(crate) fn normalized_alpha(&self, u: f32, v: f32, luminance: bool) -> u32 {
        self.alpha(u * self.width as f32, v * self.height as f32, luminance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_mask_sampling_auto_filters_premultiplied_alpha_and_luminance_once() {
        let data = ImageRef::Owned(vec![0, 0, 0, 0, 128, 64, 0, 128], 2, 1);
        let sampler = MaskSampler::new(&data, (4.0, 4.0)).unwrap();
        assert_eq!(sampler.alpha(0.5, 0.5, false), 0);
        assert_eq!(sampler.alpha(0.75, 0.5, false), 32);
        assert_eq!(sampler.alpha(1.0, 0.5, false), 64);
        assert_eq!(sampler.alpha(1.5, 0.5, false), 128);
        assert_eq!(sampler.alpha(1.0, 0.5, true), 36);
        for mode in [ImageRendering::CrispEdges, ImageRendering::WebkitOptimizeContrast,
            ImageRendering::OptimizeSpeed, ImageRendering::Pixelated] {
            let explicit = data.clone().with_rendering(mode);
            assert_eq!(MaskSampler::new(&explicit, (4.0, 4.0)).unwrap().alpha(0.75, 0.5, false), 0,
                "explicit sampling policy {mode:?}");
        }
    }

    #[test]
    fn bitmap_mask_sampling_uses_shared_policy_for_each_axis_and_retains_cow_source() {
        let bytes = std::sync::Arc::new(vec![0,0,0,0, 128,64,0,128, 0,64,32,64, 255,255,255,255]);
        for mode in [ImageRendering::Auto, ImageRendering::Smooth, ImageRendering::HighQuality,
            ImageRendering::OptimizeQuality, ImageRendering::CrispEdges, ImageRendering::Pixelated] {
            let data = ImageRef::Shared(bytes.clone(), 2, 2).with_rendering(mode);
            for scale in [(1.0, 1.0), (4.0, 2.5), (0.5, 0.75)] {
                let sampler = MaskSampler::new(&data, scale).unwrap();
                for (x, y) in [(0.5, 0.5), (0.75, 1.25), (1.0, 1.0), (1.5, 1.5)] {
                    let expected = sample_background_pixel(&bytes, 2, 2, x, y, scale, mode);
                    assert_eq!(sampler.alpha(x, y, false), u32::from(expected[3]));
                    assert_eq!(sampler.alpha(x, y, true),
                        (u32::from(expected[0])*2126 + u32::from(expected[1])*7152
                            + u32::from(expected[2])*722 + 5000) / 10_000);
                }
                let mut changed = data.clone();
                let (pixels, width, height) = changed.shared_parts_mut().unwrap();
                *pixels = std::sync::Arc::new(vec![255; 4]); *width = 1; *height = 1;
                assert_eq!(MaskSampler::new(&changed, scale).unwrap().alpha(0.5, 0.5, false), 255);
                assert_eq!(sampler.alpha(0.5, 0.5, false),
                    u32::from(sample_background_pixel(&bytes, 2, 2, 0.5, 0.5, scale, mode)[3]));
            }
        }
        assert!(MaskSampler::new(&ImageRef::Owned(vec![], 0, 0), (1.0, 1.0)).is_none());
        assert!(MaskSampler::new(&ImageRef::Owned(vec![0; 3], 1, 1), (1.0, 1.0)).is_none());
        assert_eq!(std::sync::Arc::strong_count(&bytes), 1);
    }

    #[test]
    fn virtual_pixelated_matches_explicit_two_stage_scaling_on_each_axis() {
        let bytes = vec![255,0,0,255, 0,0,255,255, 0,255,0,255, 0,0,0,0];
        let image = ImageRef::Owned(bytes,2,2).with_rendering(ImageRendering::Pixelated);
        let (rgba,w,h) = image.parts();
        for (out_w,out_h) in [(5,3),(8,6),(3,5),(1,1)] {
            let factor_x = (out_w as f32 / w as f32).round().max(1.0) as u32;
            let factor_y = (out_h as f32 / h as f32).round().max(1.0) as u32;
            let mut intermediate = Pixmap::new(w*factor_x,h*factor_y).unwrap();
            intermediate.draw_pixmap(0,0,PixmapRef::from_bytes(rgba,w,h).unwrap(),
                &PixmapPaint::default(),Transform::from_scale(factor_x as f32,factor_y as f32),None);
            let mut expected = Pixmap::new(out_w,out_h).unwrap();
            expected.draw_pixmap(0,0,intermediate.as_ref(),
                &PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() },
                Transform::from_scale(out_w as f32/intermediate.width() as f32,out_h as f32/intermediate.height() as f32),None);
            let mut actual = Pixmap::new(out_w,out_h).unwrap();
            draw_image(&mut actual,&image,Rect::new(0.0,0.0,out_w as f32,out_h as f32),Transform::identity(),None);
            for (index,(a,b)) in actual.data().iter().zip(expected.data()).enumerate() {
                assert!(a.abs_diff(*b)<=3,"{out_w}x{out_h} channel {index}: {a} != {b}");
            }
        }
    }

    #[test]
    fn integer_pixelated_preserves_edges_and_fractional_scaling_smooths_only_boundary() {
        let bytes = [255,0,0,255, 0,0,255,255];
        assert_eq!(pixelated_sample(&bytes,2,1,0.75,0.5,(2.0,1.0)), [255,0,0,255]);
        assert_eq!(pixelated_sample(&bytes,2,1,1.25,0.5,(2.0,1.0)), [0,0,255,255]);
        assert_eq!(pixelated_sample(&bytes,2,1,1.0,0.5,(2.0,1.0)), [128,0,128,255]);
    }

    #[test]
    fn enormous_pixelated_scale_is_viewport_bounded_and_obeys_clip() {
        let image = ImageRef::Owned(vec![255,0,0,255],1,1).with_rendering(ImageRendering::Pixelated);
        let mut target = Pixmap::new(8,8).unwrap();
        let mut mask = Mask::new(8,8).unwrap();
        mask.data_mut()[0] = 255;
        draw_image(&mut target,&image,Rect::new(0.0,0.0,1_000_000.0,1_000_000.0),Transform::identity(),Some(&mask));
        assert_eq!(&target.data()[0..4], &[255,0,0,255]);
        assert!(target.data()[4..].iter().all(|v| *v==0));
    }

    #[test]
    fn crisp_cropped_region_does_not_paint_neighboring_texels_or_lose_transform() {
        let image = ImageRef::Owned(vec![255,0,0,255, 0,0,255,255],2,1)
            .with_rendering(ImageRendering::CrispEdges);
        let mut target = Pixmap::new(12,6).unwrap();
        draw_image_region(&mut target,&image,Rect::new(1.0,0.0,1.0,1.0),
            Rect::new(1.0,1.0,3.0,2.0),Transform::from_scale(2.0,2.0),None,PixmapPaint::default());
        assert_eq!(target.pixel(3,3).unwrap().blue(),255);
        assert_eq!(target.pixel(1,3).unwrap().alpha(),0);
        assert_eq!(target.pixel(8,3).unwrap().alpha(),0);
        assert!(target.data().chunks_exact(4).all(|p|p[0]==0));
    }

    #[test]
    fn retained_sampling_policy_survives_streamed_shared_payload_replacement() {
        let pixels = std::sync::Arc::new(vec![255,0,0,255]);
        let mut image = ImageRef::Shared(pixels.clone(),1,1).with_rendering(ImageRendering::Pixelated);
        assert!(std::sync::Arc::ptr_eq(image.shared_parts().unwrap().0,&pixels));
        let (slot,width,height) = image.shared_parts_mut().unwrap();
        *slot = std::sync::Arc::new(vec![0,255,0,255, 0,0,255,255]);
        *width = 2;
        *height = 1;
        assert_eq!(image.rendering(),ImageRendering::Pixelated);
        assert_eq!(image.dimensions(),(2,1));
        assert_eq!(image.parts().0.len(),8);
        assert_eq!(image.with_rendering(ImageRendering::Auto).rendering(),ImageRendering::Auto);
    }
}
