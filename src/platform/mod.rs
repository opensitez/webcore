use softbuffer::{Context, Surface};
use std::sync::Arc;
use tiny_skia::Pixmap;
use winit::window::Window;

pub use crate::gpu::{ForegroundLayer as VideoForeground, LayerFrame as VideoLayerFrame};
use crate::gpu::tinted_pixels as tinted_video_pixels;

fn paint_video_layer_for_capture(pixmap: &mut Pixmap, frame: &VideoLayerFrame, scale: f32) {
    use crate::renderer::display_list::{DisplayList, ImageRef, PaintCmd};
    use crate::types::Rect;

    let rect = Rect::new(frame.x, frame.y, frame.width, frame.height);
    let (crop_x, crop_y, crop_width, crop_height) = frame.contents_rect();
    let width = frame.width / crop_width as f32;
    let height = frame.height / crop_height as f32;
    let x = frame.x - crop_x as f32 * width;
    let y = frame.y - crop_y as f32 * height;
    let mut list = DisplayList::new();
    list.push(PaintCmd::PushClip {
        rect,
        radius: [frame.corner_radius; 4],
        radius_y: [frame.corner_radius; 4],
    });
    list.push(PaintCmd::Image {
        rect: Rect::new(x, y, width, height),
        data: ImageRef::Shared(
            tinted_video_pixels(&frame.rgba, frame.tint),
            frame.source_width,
            frame.source_height,
        ),
    });
    list.push(PaintCmd::PopClip);
    if let Some(foreground) = &frame.foreground {
        list.push(PaintCmd::Image {
            rect: Rect::new(foreground.x, foreground.y, foreground.width, foreground.height),
            data: ImageRef::Shared(
                foreground.rgba.clone(),
                foreground.source_width,
                foreground.source_height,
            ),
        });
    }
    crate::renderer::display_list_replay::replay(&list, pixmap, scale);
}

pub mod dialogs;

fn rgba_to_argb_scalar(dst: &mut [u32], rgba: &[u8]) {
    for (dst, chunk) in dst.iter_mut().zip(rgba.chunks_exact(4)) {
        *dst = ((chunk[3] as u32) << 24)
            | ((chunk[0] as u32) << 16)
            | ((chunk[1] as u32) << 8)
            | (chunk[2] as u32);
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon")]
unsafe fn rgba_to_argb_neon(dst: &mut [u32], rgba: &[u8]) {
    use std::arch::aarch64::*;

    let count = dst.len().min(rgba.len() / 4);
    let mut index = 0;
    while index + 16 <= count {
        let channels = unsafe { vld4q_u8(rgba.as_ptr().add(index * 4)) };
        let swapped = uint8x16x4_t(channels.2, channels.1, channels.0, channels.3);
        unsafe { vst4q_u8(dst.as_mut_ptr().cast::<u8>().add(index * 4), swapped) };
        index += 16;
    }
    rgba_to_argb_scalar(&mut dst[index..count], &rgba[index * 4..count * 4]);
}

fn rgba_to_argb(dst: &mut [u32], rgba: &[u8]) {
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        unsafe { rgba_to_argb_neon(dst, rgba) };
        return;
    }
    #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
    rgba_to_argb_scalar(dst, rgba);
}

#[derive(Clone, Copy)]
pub(crate) struct ChromeOnlyPresentation {
    pub(crate) page: crate::browser_view::CompletedViewportPresentationKey,
    pub(crate) chrome_rows: u32,
}

fn chrome_page_covers_window(page: (u32, u32), width: u32, height: u32, chrome_rows: u32) -> bool {
    chrome_rows > 0 && chrome_rows < height
        && page == (width, height - chrome_rows)
}

#[derive(Clone, Copy, PartialEq)]
struct SoftwareConversionCertificate<C> {
    page: C,
    width: u32,
    height: u32,
    scale: f32,
    chrome_rows: u32,
}

#[cfg(any(target_os = "macos", test))]
struct RetainedSoftwarePage<C> {
    certificate: SoftwareConversionCertificate<C>,
    pixels: Arc<Pixmap>,
}

#[cfg(any(target_os = "macos", test))]
fn software_chrome_picture<C: PartialEq>(
    previous: Option<&RetainedSoftwarePage<C>>,
    current: Option<&SoftwareConversionCertificate<C>>,
    pixels: &Pixmap,
) -> Option<crate::gpu::PictureLayer> {
    let previous = previous?;
    let current = current?;
    if &previous.certificate != current
        || pixels.width() != current.width || pixels.height() != current.height
        || previous.pixels.width() != current.width || previous.pixels.height() != current.height
        || current.chrome_rows == 0 || current.chrome_rows >= current.height
        || !current.scale.is_finite() || current.scale <= 0.0
    { return None; }
    let bytes = (current.width as usize).checked_mul(current.chrome_rows as usize)?.checked_mul(4)?;
    if bytes > crate::gpu::MAX_PICTURE_BYTES { return None; }
    let chrome = pixels.data().get(..bytes)?;
    // Replacing an old header is exact only when the overlay hides it completely.
    if !chrome.chunks_exact(4).all(|pixel| pixel[3] == 255) { return None; }
    let mut snapshot = Vec::new();
    snapshot.try_reserve_exact(bytes).ok()?;
    snapshot.extend_from_slice(chrome);
    Some(crate::gpu::PictureLayer {
        surface: crate::gpu::RgbaSurface::new(Arc::new(snapshot), current.width, current.chrome_rows).ok()?,
        transform: [1.0 / current.scale, 0.0, 0.0, 1.0 / current.scale, 0.0, 0.0],
        opacity: 1.0,
        clip: None,
    })
}

fn persistent_rgba_certificate<C>(
    previous: Option<&SoftwareConversionCertificate<C>>, unchanged_storage: bool,
    software: bool, width: u32, height: u32, scale: f32,
) -> Option<&SoftwareConversionCertificate<C>> {
    previous.filter(|previous| unchanged_storage && software
        && width != 0 && height != 0 && scale.is_finite() && scale > 0.0
        && previous.width == width && previous.height == height && previous.scale == scale
        && previous.chrome_rows > 0 && previous.chrome_rows < height)
}

fn rgba_storage_is_current(pixmap: Option<&Arc<Pixmap>>, width: u32, height: u32) -> bool {
    pixmap.is_some_and(|pixmap| pixmap.width() == width && pixmap.height() == height
        && Arc::strong_count(pixmap) == 1)
}

#[derive(Debug, PartialEq)]
struct ArgbConversion {
    chrome_rows: Option<u32>,
    converted_pixels: usize,
}

fn chrome_conversion_rejection<C: PartialEq>(
    current: Option<&SoftwareConversionCertificate<C>>,
    previous: Option<&SoftwareConversionCertificate<C>>,
    age: u8, previous_present_succeeded: bool, software: bool,
    dst_len: usize, rgba_len: usize,
) -> Option<crate::profile::Phase> {
    use crate::profile::Phase::*;
    if !software { return Some(PlatformChromeRejectNonSoftware); }
    let Some(current) = current else { return Some(PlatformChromeRejectNoCurrent); };
    let Some(previous) = previous else { return Some(PlatformChromeRejectNoPrevious); };
    if !previous_present_succeeded { return Some(PlatformChromeRejectPresent); }
    if age != 1 { return Some(PlatformChromeRejectAge); }
    if previous != current { return Some(PlatformChromeRejectChanged); }
    if current.width == 0 || current.height == 0 { return Some(PlatformChromeRejectDimensions); }
    if !current.scale.is_finite() || current.scale <= 0.0 { return Some(PlatformChromeRejectScale); }
    if current.chrome_rows == 0 || current.chrome_rows >= current.height {
        return Some(PlatformChromeRejectRows);
    }
    if (current.width as usize).checked_mul(current.height as usize) != Some(dst_len)
        || dst_len.checked_mul(4) != Some(rgba_len)
    { return Some(PlatformChromeRejectStorage); }
    None
}

fn rgba_to_argb_with_chrome_damage<C: PartialEq>(
    dst: &mut [u32], rgba: &[u8],
    current: Option<&SoftwareConversionCertificate<C>>,
    previous: Option<&SoftwareConversionCertificate<C>>,
    age: u8, previous_present_succeeded: bool, software: bool,
) -> ArgbConversion {
    if crate::profile::is_enabled() {
        use crate::profile::Phase;
        crate::profile::record_count(match age {
            0 => Phase::PlatformBufferAgeZero,
            1 => Phase::PlatformBufferAgeOne,
            _ => Phase::PlatformBufferAgeMultiple,
        }, 1);
        if let Some(reason) = chrome_conversion_rejection(current, previous, age,
            previous_present_succeeded, software, dst.len(), rgba.len()) {
            crate::profile::record_count(reason, 1);
        }
    }
    let rows = current.filter(|current| {
        software && previous_present_succeeded && age == 1
            && previous == Some(*current)
            && current.width != 0 && current.height != 0
            && current.scale.is_finite() && current.scale > 0.0
            && current.chrome_rows > 0 && current.chrome_rows < current.height
            && (current.width as usize).checked_mul(current.height as usize) == Some(dst.len())
            && dst.len().checked_mul(4) == Some(rgba.len())
    }).and_then(|current| (current.width as usize).checked_mul(current.chrome_rows as usize)
        .map(|pixels| (current.chrome_rows, pixels)));
    if let Some((rows, pixels)) = rows {
        rgba_to_argb(&mut dst[..pixels], &rgba[..pixels * 4]);
        ArgbConversion { chrome_rows: Some(rows), converted_pixels: pixels }
    } else {
        rgba_to_argb(dst, rgba);
        ArgbConversion { chrome_rows: None, converted_pixels: dst.len().min(rgba.len() / 4) }
    }
}

fn recycle_framebuffer(previous: &Pixmap, pool: &mut Vec<Arc<Pixmap>>, preserve: bool) -> Option<Arc<Pixmap>> {
    let mut next = pool.iter().position(|p| Arc::strong_count(p) == 1)
        .map(|index| pool.swap_remove(index))
        .or_else(|| Pixmap::new(previous.width(), previous.height()).map(Arc::new))?;
    // Partial repaints need the latest frame, not the recycled buffer's contents.
    if preserve {
        Arc::get_mut(&mut next)?.data_mut().copy_from_slice(previous.data());
    }
    Some(next)
}

pub struct Platform {
    surface: Surface<Arc<Window>, Arc<Window>>,
    window: Arc<Window>,
    width: u32,
    height: u32,
    /// Reused across frames to avoid per-frame allocation (~10 MB on 2× Retina).
    pixmap: Option<Arc<Pixmap>>,
    framebuffer_pool: Vec<Arc<Pixmap>>,
    gpu_surface: crate::gpu::WindowSurface,
    #[cfg(target_os = "macos")]
    software_framebuffer: Option<crate::gpu::WindowSurface>,
    #[cfg(target_os = "macos")]
    software_page: Option<RetainedSoftwarePage<crate::browser_view::CompletedViewportPresentationKey>>,
    // RGBA storage ownership is independent of softbuffer's ARGB buffer age.
    #[cfg(target_os = "macos")]
    software_rgba: Option<SoftwareConversionCertificate<crate::browser_view::CompletedViewportPresentationKey>>,
    last_video_frame: Option<VideoLayerFrame>,
    last_scroll_layer: Option<crate::renderer::RetainedScrollLayer>,
    last_pictures: Vec<crate::gpu::PictureLayer>,
    picture_presentation_failed: bool,
    last_software_conversion: Option<SoftwareConversionCertificate<
        crate::browser_view::CompletedViewportPresentationKey>>,
}

impl Platform {
    /// Save the last frame presented by this browser window without drawing
    /// another frame. Useful when a repaint would hide a stale-surface bug.
    pub fn save_presented_png(&self, path: &str) -> Result<(u32, u32), String> {
        let pixmap = self.pixmap.as_ref().ok_or("no frame has been presented")?;
        if !self.last_pictures.is_empty() {
            let mut composite = pixmap.as_ref().clone();
            if let Some(layer) = &self.last_scroll_layer {
                layer.0.draw_software_masked(&mut composite, self.scale_factor(), layer.1.as_ref());
            } else if let Some(frame) = &self.last_video_frame {
                paint_video_layer_for_capture(&mut composite, frame, self.scale_factor());
            }
            if !crate::gpu::draw_pictures(&mut composite, &self.last_pictures, self.scale_factor()) {
                return Err("could not compose retained pictures for capture".into());
            }
            composite.save_png(path).map_err(|error| error.to_string())?;
            return Ok((composite.width(), composite.height()));
        }
        if let Some(layer) = &self.last_scroll_layer {
            let mut composite = pixmap.as_ref().clone();
            layer.0.draw_software_masked(&mut composite, self.scale_factor(), layer.1.as_ref());
            composite.save_png(path).map_err(|error| error.to_string())?;
            return Ok((composite.width(), composite.height()));
        }
        if let Some(frame) = &self.last_video_frame {
            if std::env::var_os("WEBCORE_TRACE_VIDEO_CAPTURE").is_some() {
                eprintln!(
                    "[video-capture] source={}x{} dest=({}, {}, {}, {}) scale={}",
                    frame.source_width, frame.source_height, frame.x, frame.y,
                    frame.width, frame.height, self.scale_factor(),
                );
            }
            let mut composite = pixmap.as_ref().clone();
            paint_video_layer_for_capture(&mut composite, frame, self.scale_factor());
            composite.save_png(path).map_err(|error| error.to_string())?;
            return Ok((composite.width(), composite.height()));
        }
        pixmap.save_png(path).map_err(|error| error.to_string())?;
        Ok((pixmap.width(), pixmap.height()))
    }

    pub fn new_windowed(window: Arc<Window>) -> Self {
        #[cfg(target_os = "macos")]
        use_srgb_window_color_space(&window);
        let setup = crate::profile::span(crate::profile::Phase::PlatformSoftwareSetup);
        let context = Context::new(window.clone()).expect("Failed to create softbuffer context");
        let surface = Surface::new(&context, window.clone()).expect("Failed to create surface");
        drop(setup);
        let size = window.inner_size();
        // Keep native presentation opt-in while comparing the scrolling regression.
        let preference = if std::env::var_os("WEBCORE_DISABLE_GPU").is_some()
            || std::env::var_os("WEBCORE_ENABLE_GPU").is_none()
        {
            crate::gpu::Preference::Software
        } else {
            crate::gpu::Preference::Auto
        };
        let setup = crate::profile::span(crate::profile::Phase::PlatformNativeSetup);
        let diagnostics = crate::gpu::Diagnostics {
            enabled: crate::profile::is_enabled,
            media_enabled: crate::profile::media_enabled,
            record: |phase, duration| {
                let phase = match phase {
                    crate::gpu::Phase::LayerPresent => crate::profile::Phase::VideoLayerPresent,
                    crate::gpu::Phase::ImageCreate => crate::profile::Phase::PlatformImageCreate,
                    crate::gpu::Phase::Upload => crate::profile::Phase::PlatformUpload,
                    crate::gpu::Phase::Commit => crate::profile::Phase::PlatformCommit,
                };
                crate::profile::record(phase, duration);
            },
        };
        let gpu_surface = crate::gpu::WindowSurface::new(window.clone(), preference)
            .with_diagnostics(diagnostics);
        // This submits CPU pixels only. It must not enable retained pictures,
        // native scrolling or video layers while testing the software renderer.
        // It replaces only changed framebuffer strips, so Core Animation does
        // not colour-match the whole window per frame. `=0` selects softbuffer.
        #[cfg(target_os = "macos")]
        let software_framebuffer = (preference == crate::gpu::Preference::Software
            && std::env::var("WEBCORE_SOFTWARE_FRAMEBUFFER_PRESENT").as_deref() != Ok("0"))
            .then(|| crate::gpu::WindowSurface::new(window.clone(), crate::gpu::Preference::Auto)
                .with_diagnostics(diagnostics))
            .filter(|presenter| presenter.backend() == crate::gpu::Backend::CoreAnimation);
        drop(setup);
        if crate::profile::is_enabled() || crate::profile::media_enabled() {
            eprintln!("[accel] backend={:?} fallback={:?}", gpu_surface.backend(), gpu_surface.fallback_reason());
            #[cfg(target_os = "macos")]
            eprintln!("[accel] software_framebuffer={:?}", software_framebuffer.as_ref().map(|presenter| presenter.backend()));
        }
        let mut platform = Self {
            surface,
            window,
            width: size.width,
            height: size.height,
            pixmap: None,
            framebuffer_pool: Vec::new(),
            gpu_surface,
            #[cfg(target_os = "macos")]
            software_framebuffer,
            #[cfg(target_os = "macos")]
            software_page: None,
            #[cfg(target_os = "macos")]
            software_rgba: None,
            last_video_frame: None,
            last_scroll_layer: None,
            last_pictures: Vec::new(),
            picture_presentation_failed: false,
            last_software_conversion: None,
        };
        platform.resize(size.width, size.height);
        platform
    }

    /// HiDPI scale factor (physical pixels per logical pixel).
    pub fn scale_factor(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    pub fn supports_video_layer(&self) -> bool {
        self.gpu_surface.supports_layers()
            && std::env::var_os("WEBCORE_DISABLE_NATIVE_VIDEO").is_none()
    }

    pub fn supports_retained_pictures(&self) -> bool {
        self.gpu_surface.supports_layers() && !self.picture_presentation_failed
    }

    pub fn present_video_layer(&mut self, frame: Option<&VideoLayerFrame>) -> bool {
        if frame.is_some() || self.last_video_frame.is_some() || self.gpu_surface.supports_layers() {
            self.last_software_conversion = None;
        }
        if frame.is_none() && self.last_scroll_layer.is_some() {
            return false;
        }
        if frame.is_some() {
            self.last_scroll_layer = None;
        }
        let was_native = self.gpu_surface.supports_layers();
        self.gpu_surface.resize(self.width, self.height, self.scale_factor());
        let presented = self.gpu_surface.present_layer(frame);
        if was_native && !presented { self.window.request_redraw(); }
        self.last_video_frame = if presented { frame.cloned() } else { None };
        presented
    }

    pub(crate) fn supports_retained_scroll_layers(&self) -> bool {
        self.gpu_surface.supports_layers() && self.last_video_frame.is_none()
    }

    pub(crate) fn present_retained_scroll_layer(&mut self, layer: Option<&crate::renderer::RetainedScrollLayer>) {
        if layer.is_none() && self.last_scroll_layer.is_none() {
            return;
        }
        self.last_software_conversion = None;
        self.gpu_surface.resize(self.width, self.height, self.scale_factor());
        if self.gpu_surface.present_masked_cropped_layer(layer.map(|layer| &layer.0),
            layer.and_then(|layer| layer.1.as_ref())) {
            self.last_scroll_layer = layer.cloned();
        } else {
            self.last_scroll_layer = None;
            if let Some(layer) = layer {
                self.render(|scale, pixels| { layer.0.draw_software_masked(pixels, scale, layer.1.as_ref()); });
                self.window.request_redraw();
            }
        }
    }

    /// Viewport width in logical pixels — use this for layout.
    pub fn logical_width(&self) -> f32 {
        self.width as f32 / self.scale_factor()
    }

    /// Viewport height in logical pixels.
    pub fn logical_height(&self) -> f32 {
        self.height as f32 / self.scale_factor()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.last_software_conversion = None;
        #[cfg(target_os = "macos")]
        { self.software_page = None; self.software_rgba = None; }
        self.width = width.max(1);
        self.height = height.max(1);
        self.gpu_surface.resize(self.width, self.height, self.scale_factor());
        #[cfg(target_os = "macos")]
        if let Some(presenter) = &mut self.software_framebuffer {
            presenter.resize(self.width, self.height, self.window.scale_factor() as f32);
        }
        // Discard cached pixmap so next render reallocates at the new size.
        self.pixmap = None;
        self.framebuffer_pool.clear();
        self.surface
            .resize(
                std::num::NonZeroU32::new(self.width).unwrap(),
                std::num::NonZeroU32::new(self.height).unwrap(),
            )
            .expect("Failed to resize surface");
    }

    /// Render a frame using a closure that calls `renderer.render(doc, pixmap, scale)`.
    /// If the renderer signals that hover state changed, a new redraw is automatically
    /// requested so hover transitions appear immediately without host app changes.
    /// The closure receives `(scale, pixmap)`.
    pub fn render<F: FnOnce(f32, &mut Pixmap)>(&mut self, draw: F) {
        self.render_frame(true, draw);
    }

    /// Draw every pixel of the frame, without preserving the previous buffer.
    pub fn render_full<F: FnOnce(f32, &mut Pixmap)>(&mut self, draw: F) {
        self.render_frame(false, draw);
    }

    fn render_frame<F: FnOnce(f32, &mut Pixmap)>(&mut self, preserve: bool, draw: F) {
        self.render_frame_with_pictures(preserve, |scale, pixmap| {
            draw(scale, pixmap);
            (Vec::new(), None)
        });
    }

    pub fn render_full_with_pictures<F>(&mut self, draw: F) -> bool
    where
        F: FnOnce(f32, &mut Pixmap) -> (Vec<crate::gpu::PictureLayer>, Option<Arc<Pixmap>>),
    {
        self.render_frame_with_pictures(false, draw)
    }

    /// The optional incoming proof covers the same uniquely owned RGBA storage,
    /// not an acquired softbuffer. The caller must reauthenticate the page and
    /// destination before omitting its copy. Outgoing conversion proof is unchanged.
    pub(crate) fn render_with_chrome_damage<F>(&mut self, draw: F) -> bool
    where
        F: FnOnce(f32, &mut Pixmap, Option<ChromeOnlyPresentation>) -> (Vec<crate::gpu::PictureLayer>, Option<Arc<Pixmap>>,
            Option<ChromeOnlyPresentation>),
    {
        self.render_frame_with_chrome_damage(false, draw)
    }

    fn render_frame_with_pictures<F>(&mut self, preserve: bool, draw: F) -> bool
    where
        F: FnOnce(f32, &mut Pixmap) -> (Vec<crate::gpu::PictureLayer>, Option<Arc<Pixmap>>),
    {
        self.render_frame_with_chrome_damage(preserve, |scale, pixmap, _| {
            let (pictures, base) = draw(scale, pixmap);
            (pictures, base, None)
        })
    }

    fn render_frame_with_chrome_damage<F>(&mut self, preserve: bool, draw: F) -> bool
    where
        F: FnOnce(f32, &mut Pixmap, Option<ChromeOnlyPresentation>) -> (Vec<crate::gpu::PictureLayer>, Option<Arc<Pixmap>>,
            Option<ChromeOnlyPresentation>),
    {
        let scale = self.scale_factor();
        let prepare = crate::profile::span(crate::profile::Phase::PlatformPrepare);

        // Reuse the pixmap across frames; only reallocate when dimensions change.
        // This avoids allocating+zeroing ~10 MB per frame on HiDPI displays.
        let need_new = self
            .pixmap
            .as_ref()
            .map(|p| p.width() != self.width || p.height() != self.height)
            .unwrap_or(true);
        let unchanged_storage = rgba_storage_is_current(self.pixmap.as_ref(), self.width, self.height);
        let previous_content = self.last_software_conversion.as_ref();
        #[cfg(target_os = "macos")]
        let previous_content = if self.software_framebuffer.is_some() {
            self.software_rgba.as_ref()
        } else { previous_content };
        let previous_rgba = persistent_rgba_certificate(previous_content,
            unchanged_storage, !self.gpu_surface.supports_layers()
                && self.last_pictures.is_empty() && self.last_video_frame.is_none()
                && self.last_scroll_layer.is_none(), self.width, self.height, scale)
            .map(|previous| ChromeOnlyPresentation {
                page: previous.page, chrome_rows: previous.chrome_rows,
            });
        if need_new {
            self.last_software_conversion = None;
            #[cfg(target_os = "macos")]
            { self.software_rgba = None; }
            self.pixmap = Pixmap::new(self.width, self.height).map(Arc::new);
        } else if self.pixmap.as_ref().is_some_and(|p| Arc::strong_count(p) != 1) {
            // Core Animation may still be reading a previous frame. Recycle only
            // buffers whose presentation owner has released them.
            let next = recycle_framebuffer(self.pixmap.as_ref().unwrap(), &mut self.framebuffer_pool, preserve);
            if let Some(previous) = self.pixmap.take() {
                if !self.framebuffer_pool.iter().any(|entry| Arc::ptr_eq(entry, &previous)) {
                    if self.framebuffer_pool.len() >= 3 {
                        self.framebuffer_pool.remove(0);
                    }
                    self.framebuffer_pool.push(previous);
                }
            }
            self.pixmap = next;
        }
        let pixmap = match self.pixmap.as_mut().and_then(Arc::get_mut) {
            Some(p) => p,
            None => {
                self.last_software_conversion = None;
                #[cfg(target_os = "macos")]
                { self.software_rgba = None; }
                return false;
            }
        };
        drop(prepare);

        let (pictures, retained_base, chrome_only) = {
            let _span = crate::profile::span(crate::profile::Phase::PlatformDraw);
            draw(scale, pixmap, previous_rgba)
        };
        // Native layers own their pixels independently of this framebuffer.
        // A native attempt/fallback never inherits a software certificate.
        let software = !self.gpu_surface.supports_layers() && pictures.is_empty()
            && retained_base.is_none() && self.last_pictures.is_empty()
            && self.last_video_frame.is_none() && self.last_scroll_layer.is_none();
        if !software { self.last_software_conversion = None; }
        #[cfg(target_os = "macos")]
        { self.software_rgba = None; }
        let current_conversion = software.then_some(chrome_only).flatten().filter(|proof| {
            let covered = chrome_page_covers_window(proof.page.physical_dimensions(),
                self.width, self.height, proof.chrome_rows);
            if !covered && crate::profile::is_enabled() {
                crate::profile::record_count(crate::profile::Phase::PlatformChromeRejectCoverage, 1);
            }
            covered
        }).map(|proof|
            SoftwareConversionCertificate {
                page: proof.page, width: self.width, height: self.height,
                scale, chrome_rows: proof.chrome_rows,
            });
        if self.gpu_surface.supports_layers()
            && !pictures.is_empty()
            && let Some(base) = retained_base.filter(|base| {
                base.width() == self.width && base.height() == self.height
            })
        {
            if let Some(scratch) = self.pixmap.replace(base)
                && !self.framebuffer_pool.iter().any(|entry| Arc::ptr_eq(entry, &scratch))
            {
                if self.framebuffer_pool.len() >= 3 {
                    self.framebuffer_pool.remove(0);
                }
                self.framebuffer_pool.push(scratch);
            }
        }

        if self.gpu_surface.supports_layers() {
            let _span = crate::profile::span(crate::profile::Phase::PlatformPresent);
            let has_pictures = !pictures.is_empty() || !self.last_pictures.is_empty();
            let presented = if has_pictures {
                self.gpu_surface.present_framebuffer_with_pictures(self.pixmap.as_ref().unwrap(), &pictures)
            } else {
                self.gpu_surface.present_framebuffer(self.pixmap.as_ref().unwrap())
            };
            if presented {
                self.last_pictures = pictures;
                return true;
            }
            self.picture_presentation_failed |= has_pictures;
            { self.last_video_frame = None; }
            // Repaint media that the previous native layer owned after fallback.
            self.window.request_redraw();
        }

        self.last_pictures.clear();
        if !pictures.is_empty() {
            self.picture_presentation_failed = true;
            let Some(pixmap) = self.pixmap.as_mut().and_then(Arc::get_mut) else {
                self.window.request_redraw();
                return false;
            };
            if !crate::gpu::draw_pictures(pixmap, &pictures, scale) {
                // Retry through original painting, with extraction disabled.
                self.window.request_redraw();
                return false;
            }
        }

        let pixmap = self.pixmap.as_ref().unwrap();

        #[cfg(target_os = "macos")]
        if let Some(presenter) = &mut self.software_framebuffer {
            self.last_software_conversion = None;
            let picture = software_chrome_picture(self.software_page.as_ref(), current_conversion.as_ref(), pixmap);
            let base = if picture.is_some() {
                &self.software_page.as_ref().unwrap().pixels
            } else { pixmap };
            let _span = crate::profile::span(crate::profile::Phase::PlatformPresent);
            // Empty pictures also clear a previous header after a page change.
            if presenter.present_framebuffer_with_pictures(base, picture.as_slice()) {
                self.software_rgba = current_conversion;
                if picture.is_none() {
                    self.software_page = current_conversion.map(|certificate|
                        RetainedSoftwarePage { certificate, pixels: pixmap.clone() });
                }
                return true;
            }
            // The existing presenter retires failed native resources. Resume
            // ordinary softbuffer acquisition/conversion in this same frame.
            self.software_framebuffer = None;
            self.software_page = None;
            self.software_rgba = None;
        }

        // Blit premultiplied RGBA bytes into softbuffer's 0xAARRGGBB pixels.
        // Consume the old certificate before fallible acquire/present; only a
        // successful software presentation publishes its replacement below.
        let previous_conversion = self.last_software_conversion.take();
        let mut buf = {
            let _span = crate::profile::span(crate::profile::Phase::PlatformBufferAcquire);
            self.surface
                .buffer_mut()
                .expect("Failed to get surface buffer")
        };
        let conversion = {
            let _span = crate::profile::span(crate::profile::Phase::PlatformConvert);
            let age = buf.age();
            rgba_to_argb_with_chrome_damage(&mut buf, pixmap.data(),
                current_conversion.as_ref(), previous_conversion.as_ref(),
                age, previous_conversion.is_some(), software)
        };
        crate::profile::record_count(crate::profile::Phase::PlatformConvertedPixels,
            conversion.converted_pixels as u64);
        if conversion.chrome_rows.is_some() {
            crate::profile::record_count(crate::profile::Phase::PlatformChromeConversions, 1);
        }
        let presented = {
            let _span = crate::profile::span(crate::profile::Phase::PlatformPresent);
            // Native exposure can request a redraw independently of our CSS
            // damage. Present all current pixels; only conversion is bounded.
            buf.present()
        };
        self.last_software_conversion = if presented.is_ok() { current_conversion } else { None };
        presented.expect("Failed to present buffer");
        true
    }
}


/// Frames are rendered in sRGB. An sRGB window lets the window server match
/// them to the display during composition instead of Core Animation
/// converting every committed image on the CPU.
#[cfg(target_os = "macos")]
fn use_srgb_window_color_space(window: &Window) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = window.window_handle() else { return; };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return; };
    let view: *mut AnyObject = handle.ns_view.as_ptr().cast();
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() { return; }
        let srgb: *mut AnyObject = msg_send![class!(NSColorSpace), sRGBColorSpace];
        let _: () = msg_send![ns_window, setColorSpace: srgb];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    struct SoftwarePageTestKey {
        owner: u64,
        publication: u64,
        scroll_y: u32,
    }

    fn software_page_test_certificate(scale: f32) -> SoftwareConversionCertificate<SoftwarePageTestKey> {
        SoftwareConversionCertificate {
            page: SoftwarePageTestKey { owner: 1, publication: 1, scroll_y: 0 },
            width: (16.0 * scale) as u32,
            height: (12.0 * scale) as u32,
            scale,
            chrome_rows: (4.0 * scale) as u32,
        }
    }

    fn software_page_test_frame(
        certificate: &SoftwareConversionCertificate<SoftwarePageTestKey>,
        header: [u8; 4], page_seed: u8,
    ) -> Pixmap {
        let mut pixels = Pixmap::new(certificate.width, certificate.height).unwrap();
        for (index, pixel) in pixels.data_mut().chunks_exact_mut(4).enumerate() {
            let x = index % certificate.width as usize;
            let y = index / certificate.width as usize;
            if y < certificate.chrome_rows as usize {
                pixel.copy_from_slice(&header);
            } else {
                pixel.copy_from_slice(&[
                    page_seed.wrapping_add(x as u8),
                    page_seed.wrapping_add(y as u8), 37, 255,
                ]);
            }
        }
        pixels
    }

    // Only flatten the helper-selected base and pictures. A full-frame fallback
    // is a pixel fixture here, not evidence that a native submission succeeded.
    fn assert_software_page_test_flattened(
        previous: Option<&RetainedSoftwarePage<SoftwarePageTestKey>>,
        certificate: &SoftwareConversionCertificate<SoftwarePageTestKey>,
        canonical: &Pixmap, expect_overlay: bool,
    ) {
        let picture = software_chrome_picture(previous, Some(certificate), canonical);
        assert_eq!(picture.is_some(), expect_overlay);
        let mut actual = if picture.is_some() {
            previous.unwrap().pixels.as_ref().clone()
        } else {
            canonical.clone()
        };
        assert!(crate::gpu::draw_pictures(&mut actual, picture.as_slice(), certificate.scale));
        assert_eq!((actual.width(), actual.height()), (canonical.width(), canonical.height()));
        assert_eq!(actual.data(), canonical.data());
    }

    #[test]
    fn software_chrome_picture_opaque_transparent_opaque_flattened_parity() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for transparent_header in [[0, 0, 0, 0], [20, 30, 40, 128]] {
                let certificate = software_page_test_certificate(scale);
                let initial = software_page_test_frame(&certificate, [180, 20, 10, 255], 50);
                let previous = RetainedSoftwarePage { certificate, pixels: Arc::new(initial.clone()) };
                let opaque = software_page_test_frame(&certificate, [30, 160, 80, 255], 50);
                assert_software_page_test_flattened(Some(&previous), &certificate, &opaque, true);
                let transparent = software_page_test_frame(&certificate, transparent_header, 50);
                assert_software_page_test_flattened(Some(&previous), &certificate, &transparent, false);
                assert_eq!(previous.pixels.data(), initial.data(), "the retained base is immutable");

                // Explicitly supply the full-frame fallback as the next base;
                // this does not execute Platform's presentation state machine.
                let rebased = RetainedSoftwarePage { certificate, pixels: Arc::new(transparent) };
                let next_opaque = software_page_test_frame(&certificate, [70, 90, 110, 255], 50);
                assert_software_page_test_flattened(Some(&rebased), &certificate, &next_opaque, true);
            }
        }
    }

    #[test]
    fn software_chrome_picture_page_owner_transition_flattened_parity() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let certificate = software_page_test_certificate(scale);
            let initial = software_page_test_frame(&certificate, [10, 20, 30, 255], 50);
            let previous = RetainedSoftwarePage { certificate, pixels: Arc::new(initial) };
            let changed = SoftwareConversionCertificate {
                page: SoftwarePageTestKey { owner: 2, ..certificate.page }, ..certificate
            };
            let canonical = software_page_test_frame(&changed, [40, 50, 60, 255], 100);
            let page_start = changed.width as usize * changed.chrome_rows as usize * 4;
            assert_ne!(&previous.pixels.data()[page_start..], &canonical.data()[page_start..]);
            assert_software_page_test_flattened(Some(&previous), &changed, &canonical, false);
            let rebased = RetainedSoftwarePage { certificate: changed, pixels: Arc::new(canonical) };
            let next = software_page_test_frame(&changed, [70, 80, 90, 255], 100);
            assert_software_page_test_flattened(Some(&rebased), &changed, &next, true);
        }
    }

    #[test]
    fn software_chrome_picture_scroll_publication_transition_flattened_parity() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let initial_certificate = software_page_test_certificate(scale);
            let initial = software_page_test_frame(&initial_certificate, [10, 20, 30, 255], 50);
            let original = RetainedSoftwarePage { certificate: initial_certificate, pixels: Arc::new(initial) };
            let mut previous = RetainedSoftwarePage {
                certificate: original.certificate, pixels: original.pixels.clone(),
            };
            // Abstract opaque BrowserView keys: publication changes even when
            // scrolling back to the original offset and identical page pixels.
            for (publication, scroll_y, seed) in [(2, 24, 100), (3, 0, 50)] {
                let changed = SoftwareConversionCertificate {
                    page: SoftwarePageTestKey { publication, scroll_y, ..initial_certificate.page },
                    ..initial_certificate
                };
                let canonical = software_page_test_frame(&changed, [40, 50, 60, 255], seed);
                assert_software_page_test_flattened(Some(&previous), &changed, &canonical, false);
                assert_software_page_test_flattened(Some(&original), &changed, &canonical, false);
                previous = RetainedSoftwarePage { certificate: changed, pixels: Arc::new(canonical) };
                let next = software_page_test_frame(&changed, [70, 80, 90, 255], seed);
                assert_software_page_test_flattened(Some(&previous), &changed, &next, true);
            }
        }
    }

    #[test]
    fn software_chrome_picture_resize_transition_flattened_parity() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let certificate = software_page_test_certificate(scale);
            let previous = RetainedSoftwarePage {
                certificate,
                pixels: Arc::new(software_page_test_frame(&certificate, [10, 20, 30, 255], 50)),
            };
            for case in 0..4 {
                let mut changed = certificate;
                match case {
                    0 => changed.width += 4,
                    1 => changed.height -= 2,
                    2 => changed.chrome_rows += 1,
                    _ => changed.scale *= 2.0,
                }
                let canonical = software_page_test_frame(&changed, [40, 50, 60, 255], 100);
                assert_software_page_test_flattened(Some(&previous), &changed, &canonical, false);
                // Resize clears software_page; test its absent-base input too.
                assert_software_page_test_flattened(None, &changed, &canonical, false);
                let rebased = RetainedSoftwarePage { certificate: changed, pixels: Arc::new(canonical) };
                let next = software_page_test_frame(&changed, [70, 80, 90, 255], 100);
                assert_software_page_test_flattened(Some(&rebased), &changed, &next, true);
            }
        }
    }

    #[test]
    fn software_chrome_picture_retains_page_with_exact_full_frame_pixels() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let width = (12.0 * scale) as u32;
            let height = (10.0 * scale) as u32;
            let rows = (4.0 * scale) as u32;
            let certificate = SoftwareConversionCertificate {
                page: 7_u64, width, height, scale, chrome_rows: rows,
            };
            let mut base = Pixmap::new(width, height).unwrap();
            base.fill(tiny_skia::Color::from_rgba8(10, 20, 180, 255));
            let bytes = width as usize * rows as usize * 4;
            for pixel in base.data_mut()[..bytes].chunks_exact_mut(4) {
                pixel.copy_from_slice(&[180, 20, 10, 255]);
            }
            let previous = RetainedSoftwarePage { certificate, pixels: Arc::new(base) };
            let mut current = previous.pixels.as_ref().clone();
            for pixel in current.data_mut()[..bytes].chunks_exact_mut(4) {
                pixel.copy_from_slice(&[30, 160, 80, 255]);
            }
            let picture = software_chrome_picture(Some(&previous), Some(&certificate), &current).unwrap();
            assert_eq!(picture.surface.pixels().len(), bytes);
            assert_eq!(picture.surface.dimensions(), (width, rows));
            assert!(picture.surface.pixels().len() < current.data().len());
            let mut actual = previous.pixels.as_ref().clone();
            assert!(crate::gpu::draw_pictures(&mut actual, &[picture.clone()], scale));
            assert_eq!(actual.data(), current.data(), "DPR={scale}");
            assert_eq!(&previous.pixels.data()[..4], &[180, 20, 10, 255]);
            current.data_mut()[..bytes].fill(0);
            let mut retained = previous.pixels.as_ref().clone();
            assert!(crate::gpu::draw_pictures(&mut retained, &[picture], scale));
            assert_eq!(retained.data(), actual.data(), "the header snapshot must own its bytes");
        }
    }

    #[test]
    fn software_chrome_picture_rejects_stale_geometry_owner_and_transparent_header() {
        let certificate = SoftwareConversionCertificate {
            page: 7_u64, width: 12, height: 10, scale: 2.0, chrome_rows: 4,
        };
        let mut pixels = Pixmap::new(12, 10).unwrap();
        pixels.fill(tiny_skia::Color::from_rgba8(20, 40, 60, 255));
        let previous = RetainedSoftwarePage { certificate, pixels: Arc::new(pixels.clone()) };
        assert!(software_chrome_picture(Some(&previous), Some(&certificate), &pixels).is_some());
        assert!(software_chrome_picture(None, Some(&certificate), &pixels).is_none());
        assert!(software_chrome_picture(Some(&previous), None, &pixels).is_none());
        for case in 0..7 {
            let mut changed = certificate;
            match case {
                0 => changed.page += 1,
                1 => changed.width += 1,
                2 => changed.height += 1,
                3 => changed.scale = 1.0,
                4 => changed.scale = f32::NAN,
                5 => changed.chrome_rows = 0,
                _ => changed.chrome_rows = changed.height,
            }
            assert!(software_chrome_picture(Some(&previous), Some(&changed), &pixels).is_none(), "case={case}");
        }
        let wrong_size = RetainedSoftwarePage {
            certificate, pixels: Arc::new(Pixmap::new(11, 10).unwrap()),
        };
        assert!(software_chrome_picture(Some(&wrong_size), Some(&certificate), &pixels).is_none());
        pixels.data_mut()[3] = 128;
        assert!(software_chrome_picture(Some(&previous), Some(&certificate), &pixels).is_none());
        pixels.data_mut()[3] = 255;
        pixels.data_mut()[12 * 4 * 4 + 3] = 128;
        assert!(software_chrome_picture(Some(&previous), Some(&certificate), &pixels).is_some(),
            "transparency in the retained page must not disqualify opaque chrome");
    }

    #[test]
    fn persistent_rgba_page_certificate_requires_same_storage_geometry_and_software_owner() {
        let good = SoftwareConversionCertificate { page: 7_u64, width: 17, height: 9,
            scale: 2.0, chrome_rows: 3 };
        for case in 0..10 {
            let mut previous = good;
            let mut storage = true;
            let mut software = true;
            let mut scale = 2.0;
            match case {
                0 => {}, 1 => storage = false, 2 => software = false,
                3 => previous.width += 1, 4 => previous.height += 1,
                5 => previous.scale = 1.0, 6 => previous.chrome_rows = 0,
                7 => previous.chrome_rows = previous.height,
                8 => scale = f32::NAN, _ => scale = 0.0,
            }
            let admitted = persistent_rgba_certificate(Some(&previous), storage, software, 17, 9, scale);
            assert_eq!(admitted.is_some(), case == 0, "case={case}");
        }
        assert!(persistent_rgba_certificate::<u64>(None, true, true, 17, 9, 2.0).is_none(),
            "failed/unpublished presentation has no previous certificate");
        let mut previous = Arc::new(Pixmap::new(17, 9).unwrap());
        assert!(persistent_rgba_certificate(Some(&good), rgba_storage_is_current(Some(&previous), 17, 9),
            true, 17, 9, 2.0).is_some());
        let live_presenter = previous.clone();
        let storage_before_recycle = rgba_storage_is_current(Some(&previous), 17, 9);
        assert!(persistent_rgba_certificate(Some(&good), storage_before_recycle,
            true, 17, 9, 2.0).is_none(), "native readers forbid in-place reuse");
        let mut pool = Vec::new();
        let replacement = recycle_framebuffer(&previous, &mut pool, false).unwrap();
        assert!(!Arc::ptr_eq(&previous, &replacement));
        assert!(rgba_storage_is_current(Some(&replacement), 17, 9), "replacement is uniquely owned");
        assert!(persistent_rgba_certificate(Some(&good), storage_before_recycle, true, 17, 9, 2.0).is_none(),
            "even a uniquely owned replacement does not contain the latest page");
        assert!(!rgba_storage_is_current(None, 17, 9));
        assert!(!rgba_storage_is_current(Some(&replacement), 18, 9));
        assert!(!rgba_storage_is_current(Some(&replacement), 17, 10));
        let mut last_successful = Some(good);
        let _consumed_before_fallible_present = last_successful.take();
        assert!(persistent_rgba_certificate(last_successful.as_ref(),
            rgba_storage_is_current(Some(&replacement), 17, 9), true, 17, 9, 2.0).is_none(),
            "failed presentation cannot publish the consumed certificate");
        drop(live_presenter);
        assert!(Arc::get_mut(&mut previous).is_some());
    }

    #[test]
    fn persistent_rgba_page_does_not_override_softbuffer_age_zero_or_conversion_pixels() {
        for scale in [1.0, 2.0] {
            let certificate = SoftwareConversionCertificate {
                page: 7_u64, width: 17, height: 9, scale, chrome_rows: 3,
            };
            assert!(persistent_rgba_certificate(Some(&certificate), true, true, 17, 9, scale).is_some());
            let rgba: Vec<u8> = (0..17 * 9).flat_map(|index|
                [(index * 13) as u8, (index * 7) as u8, index as u8, 255]).collect();
            let mut actual = vec![0xdeadbeef; 17 * 9];
            let mut expected = actual.clone();
            rgba_to_argb(&mut expected, &rgba);
            let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                Some(&certificate), Some(&certificate), 0, true, true);
            assert_eq!(work, ArgbConversion { chrome_rows: None, converted_pixels: 17 * 9 });
            assert_eq!(actual, expected, "age zero requires every output pixel");
        }
    }

    #[test]
    fn chrome_damage_conversion_diagnostics_match_unchanged_oracle() {
        for flags in 0_u32..1024 {
            for age in [0, 1, 2, 255] {
                let certificate = SoftwareConversionCertificate {
                    page: 7_u64, width: if flags & 1 == 0 { 17 } else { 0 },
                    height: 9, scale: if flags & 2 == 0 { 1.25 } else { f32::INFINITY },
                    chrome_rows: if flags & 4 == 0 { 3 } else { 9 },
                };
                let mut previous_certificate = certificate;
                if flags & 8 != 0 { previous_certificate.page += 1; }
                let current = (flags & 16 == 0).then_some(&certificate);
                let previous = (flags & 32 == 0).then_some(&previous_certificate);
                let succeeded = flags & 64 == 0;
                let software = flags & 128 == 0;
                let dst_len = if flags & 256 == 0 { 17 * 9 } else { 17 * 9 - 1 };
                let rgba_len = if flags & 512 == 0 { dst_len * 4 } else { dst_len * 4 - 1 };
                let expected = current.filter(|current| {
                    software && succeeded && age == 1 && previous == Some(*current)
                        && current.width != 0 && current.height != 0
                        && current.scale.is_finite() && current.scale > 0.0
                        && current.chrome_rows > 0 && current.chrome_rows < current.height
                        && (current.width as usize).checked_mul(current.height as usize) == Some(dst_len)
                        && dst_len.checked_mul(4) == Some(rgba_len)
                }).is_some();
                assert_eq!(chrome_conversion_rejection(current, previous, age, succeeded,
                    software, dst_len, rgba_len).is_none(), expected,
                    "flags={flags} age={age}");
                let rgba: Vec<_> = (0..rgba_len).map(|index| (index * 13) as u8).collect();
                let mut actual = vec![0x12345678; dst_len];
                let mut oracle = actual.clone();
                let pixels = if expected { 17 * 3 } else { dst_len.min(rgba_len / 4) };
                rgba_to_argb_scalar(&mut oracle[..pixels], &rgba[..pixels * 4]);
                let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                    current, previous, age, succeeded, software);
                assert_eq!(actual, oracle, "flags={flags} age={age}");
                assert_eq!(work.converted_pixels, pixels);
                assert_eq!(work.chrome_rows, expected.then_some(3));
            }
        }
    }

    #[test]
    fn chrome_damage_conversion_requires_exact_physical_page_coverage() {
        for (width, height, chrome) in [(1280, 900, 84), (1600, 1125, 105),
            (2560, 1800, 168), (1664, 1170, 109)] {
            assert!(chrome_page_covers_window((width, height - chrome), width, height, chrome));
            for page in [(width - 1, height - chrome), (width + 1, height - chrome),
                (width, height - chrome - 1), (width, height - chrome + 1)] {
                assert!(!chrome_page_covers_window(page, width, height, chrome));
            }
        }
        assert!(!chrome_page_covers_window((100, 100), 100, 100, 0));
        assert!(!chrome_page_covers_window((100, 0), 100, 100, 100));
        assert!(!chrome_page_covers_window((100, 1), 100, 100, u32::MAX));
    }

    fn conversion_fixture(width: u32, height: u32) -> Vec<u8> {
        (0..width as usize * height as usize).flat_map(|index|
            [(index * 13) as u8, (index * 7) as u8, (index * 3) as u8,
                (index * 11) as u8]).collect()
    }

    #[test]
    fn chrome_damage_conversion_age_one_matches_full_pixels_and_exact_work() {
        for scale in [1.0_f32, 1.25, 2.0] {
            for logical_width in [1.0_f32, 15.0, 16.0, 17.0, 31.0, 33.0] {
                let width = (logical_width * scale).ceil() as u32;
                let height = (19.0 * scale).ceil() as u32;
                let rows = (3.3 * scale).ceil() as u32;
                let certificate = SoftwareConversionCertificate {
                    page: (1_u64, 10_u64), width, height, scale, chrome_rows: rows,
                };
                let mut rgba = conversion_fixture(width, height);
                let mut actual = vec![0; (width * height) as usize];
                rgba_to_argb_scalar(&mut actual, &rgba);
                let before = actual.clone();
                for byte in &mut rgba[..(width * rows) as usize * 4] {
                    *byte = byte.wrapping_add(37);
                }
                let mut expected = vec![0; actual.len()];
                rgba_to_argb_scalar(&mut expected, &rgba);
                let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                    Some(&certificate), Some(&certificate), 1, true, true);
                assert_eq!(actual, expected);
                assert_eq!(work, ArgbConversion {
                    chrome_rows: Some(rows), converted_pixels: (width * rows) as usize,
                });
                assert!(work.converted_pixels < actual.len());
                assert_eq!(&actual[work.converted_pixels..], &before[work.converted_pixels..]);
            }
        }
    }

    #[test]
    fn chrome_damage_conversion_rejects_stale_age_owner_viewport_and_presentation() {
        let certificate = SoftwareConversionCertificate {
            page: (1_u64, 10_u64), width: 17, height: 9, scale: 1.25, chrome_rows: 3,
        };
        let rgba = conversion_fixture(certificate.width, certificate.height);
        let mut expected = vec![0; 17 * 9];
        rgba_to_argb_scalar(&mut expected, &rgba);
        for case in 0..17 {
            let mut previous = certificate;
            let mut current = certificate;
            let mut age = 1;
            let mut succeeded = true;
            let mut software = true;
            match case {
                0 => age = 0, 1 => age = 2, 2 => age = u8::MAX,
                3 => succeeded = false, 4 => software = false,
                5 => previous.page.0 += 1, 6 => previous.page.1 += 1,
                7 => previous.width += 1, 8 => previous.height += 1,
                9 => previous.scale = 2.0, 10 => previous.chrome_rows += 1,
                11 => current.scale = f32::NAN, 12 => current.scale = f32::INFINITY,
                13 => current.scale = 0.0, 14 => current.chrome_rows = 0,
                15 => current.chrome_rows = current.height,
                16 => current.chrome_rows = u32::MAX, _ => unreachable!(),
            }
            let mut actual = vec![0x12345678; expected.len()];
            let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                Some(&current), Some(&previous), age, succeeded, software);
            assert_eq!(actual, expected, "case {case}");
            assert_eq!(work, ArgbConversion { chrome_rows: None, converted_pixels: actual.len() },
                "case {case}");
        }
        for (current, previous) in [(None, Some(&certificate)), (Some(&certificate), None)] {
            let mut actual = vec![0; expected.len()];
            let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                current, previous, 1, true, true);
            assert_eq!(actual, expected);
            assert_eq!(work.chrome_rows, None);
            assert_eq!(work.converted_pixels, expected.len());
        }
    }

    #[test]
    fn chrome_damage_conversion_alternating_buffers_never_reuses_older_page_pixels() {
        let mut certificate = SoftwareConversionCertificate {
            page: (1_u64, 1_u64), width: 17, height: 9, scale: 1.0, chrome_rows: 3,
        };
        let mut buffers = [vec![0xdeadbeef; 17 * 9], vec![0x12345678; 17 * 9]];
        let mut previous = None;
        let mut rgba = conversion_fixture(17, 9);
        for turn in 0..8 {
            if turn == 3 {
                certificate.page.1 += 1;
                for byte in &mut rgba { *byte = byte.wrapping_add(79); }
            }
            for byte in &mut rgba[..17 * 3 * 4] { *byte = byte.wrapping_add(17); }
            let age = if turn < 2 { 0 } else if turn == 7 { 1 } else { 2 };
            let index = if turn == 7 { 0 } else { turn % 2 };
            let mut expected = vec![0; 17 * 9];
            rgba_to_argb_scalar(&mut expected, &rgba);
            let work = rgba_to_argb_with_chrome_damage(&mut buffers[index], &rgba,
                Some(&certificate), previous.as_ref(), age, previous.is_some(), true);
            assert_eq!(buffers[index], expected, "turn {turn}");
            assert_eq!(work.converted_pixels, if age == 1 { 17 * 3 } else { 17 * 9 });
            assert_eq!(work.chrome_rows, if age == 1 { Some(3) } else { None });
            previous = Some(certificate);
        }
    }

    #[test]
    fn chrome_damage_conversion_malformed_dimensions_and_lengths_use_full_safe_slices() {
        for (width, height, dst_len, rgba_len) in [
            (0, 9, 17, 68), (17, 0, 17, 68),
            (u32::MAX, u32::MAX, 17, 68),
            (17, 9, 152, 612), (17, 9, 154, 612), (17, 9, 153, 611),
        ] {
            let certificate = SoftwareConversionCertificate {
                page: 1_u64, width, height, scale: 1.0, chrome_rows: 3,
            };
            let rgba: Vec<_> = (0..rgba_len).map(|index| (index * 13) as u8).collect();
            let mut actual = vec![0xdeadbeef; dst_len];
            let mut expected = actual.clone();
            rgba_to_argb_scalar(&mut expected, &rgba);
            let work = rgba_to_argb_with_chrome_damage(&mut actual, &rgba,
                Some(&certificate), Some(&certificate), 1, true, true);
            assert_eq!(actual, expected);
            assert_eq!(work.chrome_rows, None);
            assert_eq!(work.converted_pixels, dst_len.min(rgba_len / 4));
        }
    }

    #[test]
    fn video_cover_crop_uses_presentation_aspect_not_coded_aspect() {
        let mut frame = VideoLayerFrame {
            rgba: Arc::new(vec![255; 4 * 4 * 4]), source_width: 4, source_height: 4,
            presentation_size: Some((8, 4)),
            x: 0.0, y: 0.0, width: 100.0, height: 100.0, cover: true,
            corner_radius: 0.0, tint: None, foreground: None,
        };
        assert!(frame.is_opaque());
        assert_eq!(frame.contents_rect(), (0.25, 0.0, 0.5, 1.0));
        frame.presentation_size = Some((4, 8));
        assert_eq!(frame.contents_rect(), (0.0, 0.25, 1.0, 0.5));
        frame.cover = false;
        assert_eq!(frame.contents_rect(), (0.0, 0.0, 1.0, 1.0));
        frame.cover = true;
        frame.presentation_size = None;
        assert_eq!(frame.contents_rect(), (0.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn video_layer_opacity_requires_complete_nonempty_frames() {
        let mut frame = VideoLayerFrame {
            presentation_size: None,
            rgba: Arc::new(vec![100, 50, 25, 255]),
            source_width: 1, source_height: 1,
            x: 0.0, y: 0.0, width: 1.0, height: 1.0,
            cover: false, corner_radius: 0.0, tint: None, foreground: None,
        };
        assert!(frame.is_opaque());
        for (width, height, pixels) in [
            (0, 0, vec![]), (2, 1, vec![255; 4]),
            (1, 1, vec![255; 5]), (1, 1, vec![100, 50, 25, 254]),
            (u32::MAX, u32::MAX, vec![]),
        ] {
            frame.source_width = width;
            frame.source_height = height;
            frame.rgba = Arc::new(pixels);
            assert!(!frame.is_opaque());
        }
    }

    #[test]
    fn framebuffer_recycling_preserves_partial_paints_and_live_presentations() {
        let mut previous = Pixmap::new(4, 3).unwrap();
        previous.fill(tiny_skia::Color::from_rgba8(30, 60, 90, 255));
        let held = Arc::new(Pixmap::new(4, 3).unwrap());
        let presentation = held.clone();
        let reusable = Arc::new(Pixmap::new(4, 3).unwrap());
        let address = reusable.data().as_ptr();
        let mut pool = vec![held, reusable];
        let mut next = recycle_framebuffer(&previous, &mut pool, true).unwrap();
        assert_eq!(next.data().as_ptr(), address);
        assert_eq!(next.data(), previous.data());
        Arc::get_mut(&mut next).unwrap().data_mut()[0] = 1;
        assert!(presentation.data().iter().all(|byte| *byte == 0));
        assert_eq!(previous.data()[0], 30);
        drop(presentation);
        let address = pool[0].data().as_ptr();
        let next = recycle_framebuffer(&previous, &mut pool, true).unwrap();
        assert_eq!(next.data().as_ptr(), address);
        assert_eq!(next.data(), previous.data());
        let reusable = Arc::new(Pixmap::new(4, 3).unwrap());
        let address = reusable.data().as_ptr();
        pool.push(reusable);
        let next = recycle_framebuffer(&previous, &mut pool, false).unwrap();
        assert_eq!(next.data().as_ptr(), address);
        assert!(next.data().iter().all(|byte| *byte == 0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn captured_frame_includes_native_video_layer() {
        let mut pixmap = Pixmap::new(8, 8).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
        let frame = VideoLayerFrame {
            presentation_size: None,
            rgba: Arc::new(vec![255, 0, 0, 255]),
            source_width: 1,
            source_height: 1,
            x: 2.0,
            y: 2.0,
            width: 4.0,
            height: 4.0,
            cover: false,
            corner_radius: 0.0,
            tint: None,
            foreground: Some(VideoForeground {
                rgba: Arc::new(vec![0, 255, 0, 255]),
                source_width: 1,
                source_height: 1,
                x: 3.0,
                y: 3.0,
                width: 1.0,
                height: 1.0,
            }),
        };
        assert!(frame.is_opaque());
        let mut invalid = frame.clone();
        invalid.source_width = 2;
        assert!(!invalid.is_opaque());
        invalid.source_width = 1;
        invalid.rgba = Arc::new(vec![255, 0, 0, 254]);
        assert!(!invalid.is_opaque());
        invalid.rgba = Arc::new(vec![255, 0, 0, 255, 0]);
        assert!(!invalid.is_opaque());
        paint_video_layer_for_capture(&mut pixmap, &frame, 1.0);
        assert_eq!(pixmap.pixel(3, 3).unwrap().green(), 255);
        assert_eq!(pixmap.pixel(4, 4).unwrap().red(), 255);
        assert_eq!(pixmap.pixel(0, 0).unwrap().red(), 0);
        assert_eq!(pixmap.pixel(0, 0).unwrap().blue(), 255);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn video_tint_multiplies_opaque_source_channels() {
        let source = Arc::new(vec![200, 100, 50, 255]);
        assert!(Arc::ptr_eq(&source, &tinted_video_pixels(&source, None)));
        assert_eq!(&*tinted_video_pixels(&source, Some([0, 255, 0, 128])), &[100, 100, 25, 255]);
    }

    #[test]
    fn argb_conversion_matches_scalar_for_vector_and_tail_pixels() {
        for count in [1, 15, 16, 17, 31, 32, 33] {
            let rgba: Vec<u8> = (0..count)
                .flat_map(|index| {
                    [
                        (index * 13) as u8,
                        (index * 7) as u8,
                        (index * 3) as u8,
                        (index * 11) as u8,
                    ]
                })
                .collect();
            let mut expected = vec![0u32; count];
            let mut actual = vec![0u32; count];
            rgba_to_argb_scalar(&mut expected, &rgba);
            rgba_to_argb(&mut actual, &rgba);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    #[ignore = "run explicitly when measuring fullscreen presentation"]
    fn benchmark_fullscreen_argb_conversion() {
        let count = 2560 * 1440;
        let rgba: Vec<u8> = (0..count)
            .flat_map(|index| {
                [
                    (index * 13) as u8,
                    (index * 7) as u8,
                    (index * 3) as u8,
                    255,
                ]
            })
            .collect();
        let mut dst = vec![0u32; count as usize];
        for vector in [false, true, true, false] {
            let start = std::time::Instant::now();
            for _ in 0..40 {
                if vector {
                    rgba_to_argb(&mut dst, &rgba);
                } else {
                    rgba_to_argb_scalar(&mut dst, &rgba);
                }
                std::hint::black_box(&dst);
            }
            eprintln!(
                "fullscreen RGBA to ARGB x40 vector={vector}: {:?}",
                start.elapsed()
            );
        }
    }
}
