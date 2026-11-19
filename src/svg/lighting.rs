//! `feDiffuseLighting` / `feSpecularLighting` pixel kernels
//! (Filter Effects 1 §feDiffuseLighting, §feSpecularLighting).
//!
//! The surface is the input's alpha channel scaled by `surfaceScale`; its
//! normals come from the spec's Sobel kernels, whose edge and corner forms
//! all equal `2 / (weight sum * column distance)` times the available taps.
//! Light positions arrive already mapped to the pixmap's device pixels.

use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LightSource {
    /// Unit vector towards the light.
    Distant { direction: [f32; 3] },
    Point { position: [f32; 3] },
    Spot {
        position: [f32; 3],
        /// Unit vector from the light towards `pointsAt`.
        axis: [f32; 3],
        specular_exponent: f32,
        /// Cosine of the limiting cone angle, when there is one.
        cos_cone: Option<f32>,
    },
}

impl LightSource {
    pub(super) fn distant(azimuth_deg: f32, elevation_deg: f32) -> Self {
        let (azimuth, elevation) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
        Self::Distant {
            direction: [azimuth.cos() * elevation.cos(), azimuth.sin() * elevation.cos(), elevation.sin()],
        }
    }

    pub(super) fn spot(position: [f32; 3], points_at: [f32; 3], specular_exponent: f32,
        limiting_cone_angle: Option<f32>) -> Self {
        let axis = normalize(sub(points_at, position));
        Self::Spot {
            position,
            axis,
            specular_exponent,
            // A negative angle is the same cone (Filter Effects 1: the
            // absolute value is used); angles beyond 90 degrees still cut.
            cos_cone: limiting_cone_angle.filter(|angle| angle.is_finite())
                .map(|angle| angle.abs().min(180.0).to_radians().cos()),
        }
    }

    /// The unit surface-to-light vector and the light colour scale there.
    fn at(&self, surface: [f32; 3]) -> ([f32; 3], f32) {
        match *self {
            Self::Distant { direction } => (direction, 1.0),
            Self::Point { position } => (normalize(sub(position, surface)), 1.0),
            Self::Spot { position, axis, specular_exponent, cos_cone } => {
                let to_light = normalize(sub(position, surface));
                let cos_angle = -dot(to_light, axis);
                if cos_angle <= 0.0 { return (to_light, 0.0); }
                // Skia's anti-aliased cone edge, which Chrome and the WPT
                // references share: a 0.016 cosine ramp inside the cone.
                const RAMP: f32 = 0.016;
                let mut scale = cos_angle.powf(specular_exponent);
                if let Some(cos_cone) = cos_cone {
                    if cos_angle < cos_cone { return (to_light, 0.0); }
                    if cos_angle < cos_cone + RAMP { scale *= (cos_angle - cos_cone) / RAMP; }
                }
                (to_light, scale)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LightingKind {
    Diffuse { constant: f32 },
    Specular { constant: f32, exponent: f32 },
}

/// Lights `input`'s alpha surface. `color` is the lighting colour (RGB
/// 0..=1, already in the primitive's operating colour space). Pixels
/// outside `bounds` (device `[left, top, right, bottom)`) stay transparent.
pub(super) fn lighting_pixmap(input: &Pixmap, kind: LightingKind, light: &LightSource,
    surface_scale: f32, color: [f32; 3], bounds: Option<[usize; 4]>) -> Pixmap {
    let (width, height) = (input.width() as usize, input.height() as usize);
    let mut output = Pixmap::new(input.width(), input.height()).expect("valid filter dimensions");
    let [left, top, right, bottom] = bounds.unwrap_or([0, 0, width, height]);
    let (right, bottom) = (right.min(width), bottom.min(height));
    let alpha: Vec<f32> = input.pixels().iter().map(|px| px.alpha() as f32 / 255.0).collect();
    let at = |x: usize, y: usize| alpha[y * width + x];
    let pixels = output.pixels_mut();
    for y in top..bottom {
        let (y0, y1) = (y.saturating_sub(1), (y + 1).min(height - 1));
        for x in left..right {
            let (x0, x1) = (x.saturating_sub(1), (x + 1).min(width - 1));
            // d/dx: columns x0 and x1, rows y0..=y1 weighted 1-2-1.
            let (mut gx, mut wx) = (0.0, 0.0);
            let (mut gy, mut wy) = (0.0, 0.0);
            for row in y0..=y1 {
                let weight = if row == y { 2.0 } else { 1.0 };
                gx += weight * (at(x1, row) - at(x0, row));
                wx += weight;
            }
            for column in x0..=x1 {
                let weight = if column == x { 2.0 } else { 1.0 };
                gy += weight * (at(column, y1) - at(column, y0));
                wy += weight;
            }
            let nx = if x1 > x0 { -surface_scale * 2.0 / (wx * (x1 - x0) as f32) * gx } else { 0.0 };
            let ny = if y1 > y0 { -surface_scale * 2.0 / (wy * (y1 - y0) as f32) * gy } else { 0.0 };
            let normal = normalize([nx, ny, 1.0]);
            let surface = [x as f32, y as f32, surface_scale * at(x, y)];
            let (to_light, scale) = light.at(surface);
            let channel = |factor: f32, c: f32| (factor * scale * c * 255.0).clamp(0.0, 255.0);
            let px = match kind {
                LightingKind::Diffuse { constant } => {
                    let factor = constant * dot(normal, to_light).max(0.0);
                    let (r, g, b) = (channel(factor, color[0]), channel(factor, color[1]), channel(factor, color[2]));
                    PremultipliedColorU8::from_rgba(r.round() as u8, g.round() as u8, b.round() as u8, 255)
                }
                LightingKind::Specular { constant, exponent } => {
                    let half = normalize([to_light[0], to_light[1], to_light[2] + 1.0]);
                    let n_dot_h = dot(normal, half).max(0.0);
                    let factor = constant * if n_dot_h > 0.0 { n_dot_h.powf(exponent) } else { 0.0 };
                    let (r, g, b) = (channel(factor, color[0]).round() as u8,
                        channel(factor, color[1]).round() as u8, channel(factor, color[2]).round() as u8);
                    // Alpha is the largest channel, so the colour is
                    // already premultiplied.
                    PremultipliedColorU8::from_rgba(r, g, b, r.max(g).max(b))
                }
            };
            if let Some(px) = px { pixels[y * width + x] = px; }
        }
    }
    output
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length > 0.0 && length.is_finite() { [v[0] / length, v[1] / length, v[2] / length] } else { [0.0, 0.0, 0.0] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque(width: u32, height: u32) -> Pixmap {
        let mut pixmap = Pixmap::new(width, height).unwrap();
        pixmap.fill(tiny_skia::Color::BLACK);
        pixmap
    }

    #[test]
    fn filter_lighting_flat_surface_overhead_distant_light_is_the_light_colour() {
        let light = LightSource::distant(0.0, 90.0);
        let out = lighting_pixmap(&opaque(4, 4), LightingKind::Diffuse { constant: 1.0 }, &light,
            1.0, [0.0, 1.0, 0.5], None);
        let px = out.pixels()[5];
        assert_eq!((px.red(), px.green(), px.blue(), px.alpha()), (0, 255, 128, 255));
    }

    #[test]
    fn filter_lighting_elevation_scales_diffuse_by_cosine() {
        // elevation 30 on a flat surface: N.L = sin(30) = 0.5.
        let light = LightSource::distant(315.0, 30.0);
        let out = lighting_pixmap(&opaque(3, 3), LightingKind::Diffuse { constant: 1.0 }, &light,
            1.0, [1.0, 1.0, 1.0], None);
        assert_eq!(out.pixels()[4].red(), 128);
        // Out-of-range angles wrap (WPT azimuth-and-elevation).
        let wrapped = LightSource::distant(-45.0, 390.0);
        let (a, b) = (wrapped, light);
        let (LightSource::Distant { direction: da }, LightSource::Distant { direction: db }) = (a, b) else { panic!() };
        for i in 0..3 { assert!((da[i] - db[i]).abs() < 1e-5); }
    }

    #[test]
    fn filter_lighting_specular_alpha_is_the_largest_channel() {
        let light = LightSource::distant(0.0, 90.0);
        let out = lighting_pixmap(&opaque(3, 3), LightingKind::Specular { constant: 1.0, exponent: 1.0 },
            &light, 1.0, [0.0, 1.0, 0.5], None);
        let px = out.pixels()[4];
        assert_eq!((px.red(), px.green(), px.blue(), px.alpha()), (0, 255, 128, 255));
        // A transparent input lights nothing outside `bounds`.
        let bounded = lighting_pixmap(&opaque(3, 3), LightingKind::Diffuse { constant: 1.0 }, &light,
            1.0, [1.0, 1.0, 1.0], Some([1, 1, 2, 2]));
        assert_eq!(bounded.pixels()[0].alpha(), 0);
        assert_eq!(bounded.pixels()[4].alpha(), 255);
    }

    #[test]
    fn filter_lighting_alpha_edges_tilt_the_normal() {
        // Left half opaque: the edge normal points away from the bump, so a
        // light from +x (azimuth 0) brightens the falling edge's right side.
        let mut input = Pixmap::new(6, 3).unwrap();
        for y in 0..3 { for x in 0..3 { input.pixels_mut()[y * 6 + x] = PremultipliedColorU8::from_rgba(0, 0, 0, 255).unwrap(); } }
        let light = LightSource::distant(0.0, 45.0);
        let out = lighting_pixmap(&input, LightingKind::Diffuse { constant: 1.0 }, &light, 5.0, [1.0; 3], None);
        let flat = out.pixels()[6 + 5].red();
        let edge = out.pixels()[6 + 2].red();
        assert!(edge > flat, "edge {edge} flat {flat}");
    }

    #[test]
    fn filter_lighting_spot_cone_sign_does_not_matter() {
        let a = LightSource::spot([5.0, 0.0, 30.0], [5.0, 5.0, 0.0], 1.0, Some(-5.0));
        let b = LightSource::spot([5.0, 0.0, 30.0], [5.0, 5.0, 0.0], 1.0, Some(5.0));
        assert_eq!(a, b);
        let out = lighting_pixmap(&opaque(10, 10), LightingKind::Diffuse { constant: 1.0 }, &a, 1.0, [1.0; 3], None);
        // Straight below the light is about 9.5 degrees off the axis: dark.
        assert_eq!(out.pixels()[5].red(), 0);
        // The point the light aims at is lit, inside the narrow cone's
        // anti-aliasing ramp.
        assert!(out.pixels()[5 * 10 + 5].red() > 0);
        // A wide cone lights its axis fully.
        let wide = LightSource::spot([5.0, 0.0, 30.0], [5.0, 5.0, 0.0], 1.0, Some(45.0));
        let out = lighting_pixmap(&opaque(10, 10), LightingKind::Diffuse { constant: 1.0 }, &wide, 1.0, [1.0; 3], None);
        assert!(out.pixels()[5 * 10 + 5].red() > 200);
    }
}
