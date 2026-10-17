//! Color-space boundaries for the existing premultiplied RGBA8 filter kernels.
//! Linear-space byte quantization remains a fidelity limit; these are not float surfaces.

use crate::types::Color;
use std::sync::OnceLock;
use tiny_skia::{Pixmap, PremultipliedColorU8};

const CHANNEL_COUNT: usize = u8::MAX as usize + 1;
const ALPHA_STRIDE: usize = CHANNEL_COUNT;
const TRANSFER_TABLE_SIZE: usize = CHANNEL_COUNT * ALPHA_STRIDE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FilterColorSpace {
    Srgb,
    #[default]
    LinearRgb,
}

impl From<crate::types::SvgFilterColorInterpolation> for FilterColorSpace {
    fn from(value: crate::types::SvgFilterColorInterpolation) -> Self {
        match value {
            crate::types::SvgFilterColorInterpolation::Srgb => Self::Srgb,
            crate::types::SvgFilterColorInterpolation::Auto
                | crate::types::SvgFilterColorInterpolation::LinearRgb => Self::LinearRgb,
        }
    }
}

impl FilterColorSpace {
    fn channel(self, value: f32) -> f32 {
        match self {
            Self::LinearRgb if value <= 0.04045 => value / 12.92,
            Self::LinearRgb => ((value + 0.055) / 1.055).powf(2.4),
            Self::Srgb if value <= 0.0031308 => value * 12.92,
            Self::Srgb => 1.055 * value.powf(1.0 / 2.4) - 0.055,
        }
    }

    pub(super) fn color_from_srgb(self, color: Color) -> Color {
        if self == Self::Srgb { return color; }
        let table = self.transfer_table();
        let channel = |value: u8| table[u8::MAX as usize * ALPHA_STRIDE + value as usize];
        Color::rgba(channel(color.r), channel(color.g), channel(color.b), color.a)
    }

    fn premultiplied_channel(self, value: u8, alpha: u8) -> u8 {
        if alpha == 0 { return 0; }
        (self.channel(value as f32 / alpha as f32) * alpha as f32)
            .round().clamp(0.0, alpha as f32) as u8
    }

    fn transfer_table(self) -> &'static [u8] {
        static TO_LINEAR: OnceLock<Box<[u8]>> = OnceLock::new();
        static TO_SRGB: OnceLock<Box<[u8]>> = OnceLock::new();
        let table = match self { Self::LinearRgb => &TO_LINEAR, Self::Srgb => &TO_SRGB };
        table.get_or_init(|| {
            let _profile = crate::profile::span(crate::profile::Phase::SvgFilterColorTableInit);
            let mut entries = vec![0; TRANSFER_TABLE_SIZE];
            for alpha in 1..=u8::MAX {
                for value in 0..=alpha {
                    entries[alpha as usize * ALPHA_STRIDE + value as usize] =
                        self.premultiplied_channel(value, alpha);
                }
            }
            entries.into_boxed_slice()
        })
    }

    pub(super) fn convert(self, pixmap: &mut Pixmap) {
        let _profile = crate::profile::span(crate::profile::Phase::SvgFilterColorConvert);
        let table = self.transfer_table();
        for pixel in pixmap.pixels_mut() {
            let alpha = pixel.alpha();
            if alpha == 0 { continue; }
            // Transfer functions operate on straight RGB, never on alpha.
            let channel = |value: u8| table[alpha as usize * ALPHA_STRIDE + value as usize];
            *pixel = PremultipliedColorU8::from_rgba(
                channel(pixel.red()), channel(pixel.green()), channel(pixel.blue()), alpha,
            ).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_curves_match_standard_endpoints_and_midpoint() {
        assert_eq!(FilterColorSpace::LinearRgb.channel(0.0), 0.0);
        assert_eq!(FilterColorSpace::Srgb.channel(0.0), 0.0);
        assert!((FilterColorSpace::LinearRgb.channel(0.5) - 0.21404114).abs() < 0.000001);
        assert!((FilterColorSpace::Srgb.channel(0.5) - 0.7353569).abs() < 0.000001);
        for space in [FilterColorSpace::Srgb, FilterColorSpace::LinearRgb] {
            assert!((space.channel(1.0) - 1.0).abs() < 0.000001);
        }
    }

    #[test]
    fn conversion_preserves_every_alpha_and_premultiplied_bounds() {
        let mut image = Pixmap::new(CHANNEL_COUNT as u32, 1).unwrap();
        for (alpha, pixel) in image.pixels_mut().iter_mut().enumerate() {
            let a = alpha as u8;
            *pixel = PremultipliedColorU8::from_rgba(a / 2, a / 3, a, a).unwrap();
        }
        for space in [FilterColorSpace::LinearRgb, FilterColorSpace::Srgb] {
            space.convert(&mut image);
            for (alpha, pixel) in image.pixels().iter().enumerate() {
                assert_eq!(pixel.alpha(), alpha as u8);
                assert!(pixel.red() <= pixel.alpha() && pixel.green() <= pixel.alpha());
                assert_eq!(pixel.blue(), pixel.alpha());
            }
        }
    }

    #[test]
    fn transfer_tables_match_scalar_for_every_valid_premultiplied_byte_pair() {
        for space in [FilterColorSpace::Srgb, FilterColorSpace::LinearRgb] {
            let table = space.transfer_table();
            assert_eq!(table.len(), TRANSFER_TABLE_SIZE);
            for alpha in 0..=u8::MAX {
                for value in 0..=alpha {
                    assert_eq!(table[alpha as usize * ALPHA_STRIDE + value as usize],
                        space.premultiplied_channel(value, alpha), "{space:?}: {value}/{alpha}");
                }
            }
            assert!(std::ptr::eq(table, space.transfer_table()));
        }
    }
}
