//! Typed interpolation methods shared by CSS color consumers.

use super::color_spaces as cs;
use crate::types::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HueInterpolation {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

impl HueInterpolation {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(
            match super::syntax::keyword_token(value)?
                .to_ascii_lowercase()
                .as_str()
            {
                "shorter" => Self::Shorter,
                "longer" => Self::Longer,
                "increasing" => Self::Increasing,
                "decreasing" => Self::Decreasing,
                _ => return None,
            },
        )
    }

    pub(crate) fn interpolate(self, mut first: f64, mut second: f64, progress: f64) -> f64 {
        first = first.rem_euclid(360.0);
        second = second.rem_euclid(360.0);
        let delta = second - first;
        match self {
            Self::Shorter if delta > 180.0 => first += 360.0,
            Self::Shorter if delta < -180.0 => second += 360.0,
            Self::Longer if delta > 0.0 && delta < 180.0 => first += 360.0,
            Self::Longer if delta > -180.0 && delta <= 0.0 => second += 360.0,
            Self::Increasing if second < first => second += 360.0,
            Self::Decreasing if first < second => first += 360.0,
            _ => {}
        }
        (first + (second - first) * progress).rem_euclid(360.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorInterpolationSpace {
    Srgb,
    SrgbLinear,
    XyzD50,
    XyzD65,
    DisplayP3,
    DisplayP3Linear,
    A98Rgb,
    ProPhotoRgb,
    Rec2020,
    Lab,
    Oklab,
    Hsl,
    Hwb,
    Lch,
    Oklch,
}

impl ColorInterpolationSpace {
    fn rgb(self) -> Option<cs::RgbSpace> {
        Some(match self {
            Self::DisplayP3 => cs::RgbSpace::DisplayP3,
            Self::A98Rgb => cs::RgbSpace::A98,
            Self::ProPhotoRgb => cs::RgbSpace::ProPhoto,
            Self::Rec2020 => cs::RgbSpace::Rec2020,
            _ => return None,
        })
    }

    fn polar(self) -> Option<cs::PolarSpace> {
        Some(match self {
            Self::Hsl => cs::PolarSpace::Hsl,
            Self::Hwb => cs::PolarSpace::Hwb,
            Self::Lch => cs::PolarSpace::Lch,
            Self::Oklch => cs::PolarSpace::Oklch,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::SrgbLinear => "srgb-linear",
            Self::XyzD50 => "xyz-d50",
            Self::XyzD65 => "xyz-d65",
            Self::DisplayP3 => "display-p3",
            Self::DisplayP3Linear => "display-p3-linear",
            Self::A98Rgb => "a98-rgb",
            Self::ProPhotoRgb => "prophoto-rgb",
            Self::Rec2020 => "rec2020",
            Self::Lab => "lab",
            Self::Oklab => "oklab",
            Self::Hsl => "hsl",
            Self::Hwb => "hwb",
            Self::Lch => "lch",
            Self::Oklch => "oklch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorInterpolationMethod {
    pub space: ColorInterpolationSpace,
    pub hue: HueInterpolation,
}

impl ColorInterpolationMethod {
    pub(crate) fn css(self) -> String {
        let mut value = format!("in {}", self.space.name());
        let hue = match self.hue {
            HueInterpolation::Shorter => return value,
            HueInterpolation::Longer => "longer",
            HueInterpolation::Increasing => "increasing",
            HueInterpolation::Decreasing => "decreasing",
        };
        value.push_str(&format!(" {hue} hue"));
        value
    }
    pub(crate) fn parse_tokens(tokens: &[&str]) -> Option<Self> {
        let (intro, space, hue) = match tokens {
            [intro, space] => (*intro, *space, HueInterpolation::Shorter),
            [intro, space, method, hue] if super::syntax::keyword_eq(hue, "hue") => {
                (*intro, *space, HueInterpolation::parse(method)?)
            }
            _ => return None,
        };
        if !super::syntax::keyword_eq(intro, "in") {
            return None;
        }
        let space = match super::syntax::keyword_token(space)?
            .to_ascii_lowercase()
            .as_str()
        {
            "srgb" => ColorInterpolationSpace::Srgb,
            "srgb-linear" => ColorInterpolationSpace::SrgbLinear,
            "xyz-d50" => ColorInterpolationSpace::XyzD50,
            "xyz" | "xyz-d65" => ColorInterpolationSpace::XyzD65,
            "display-p3" => ColorInterpolationSpace::DisplayP3,
            "display-p3-linear" => ColorInterpolationSpace::DisplayP3Linear,
            "a98-rgb" => ColorInterpolationSpace::A98Rgb,
            "prophoto-rgb" => ColorInterpolationSpace::ProPhotoRgb,
            "rec2020" => ColorInterpolationSpace::Rec2020,
            "lab" => ColorInterpolationSpace::Lab,
            "oklab" => ColorInterpolationSpace::Oklab,
            "hsl" => ColorInterpolationSpace::Hsl,
            "hwb" => ColorInterpolationSpace::Hwb,
            "lch" => ColorInterpolationSpace::Lch,
            "oklch" => ColorInterpolationSpace::Oklch,
            _ => return None,
        };
        if tokens.len() > 2 && space.polar().is_none() {
            return None;
        }
        Some(Self { space, hue })
    }

    pub(crate) fn prepare(self, first: Color, second: Color) -> PreparedColorInterpolation {
        let coordinates = |color: Color| {
            if let Some(space) = self.space.polar() {
                let color = space.from_bytes(color.r, color.g, color.b);
                return ([color.coordinates[0], color.coordinates[1], 0.0], color.hue);
            }
            if let Some(space) = self.space.rgb() {
                return (space.from_linear_srgb(cs::bytes_to_linear_srgb(color.r, color.g, color.b)), None);
            }
            let rgb = match self.space {
                ColorInterpolationSpace::Srgb => [color.r as f64, color.g as f64, color.b as f64],
                // XYZ conversion and D50 adaptation are linear matrices, so
                // premultiplied interpolation commutes with both. Keep the
                // equivalent linear-sRGB coordinates and avoid round trips.
                ColorInterpolationSpace::SrgbLinear
                | ColorInterpolationSpace::DisplayP3Linear
                | ColorInterpolationSpace::XyzD50
                | ColorInterpolationSpace::XyzD65 => {
                    cs::bytes_to_linear_srgb(color.r, color.g, color.b)
                }
                ColorInterpolationSpace::Lab => {
                    cs::linear_srgb_to_lab(cs::bytes_to_linear_srgb(color.r, color.g, color.b))
                }
                ColorInterpolationSpace::Oklab => {
                    cs::linear_srgb_to_oklab(cs::bytes_to_linear_srgb(color.r, color.g, color.b))
                }
                _ => unreachable!(),
            };
            (rgb, None)
        };
        let (a, ah) = coordinates(first);
        let (b, bh) = coordinates(second);
        PreparedColorInterpolation {
            method: self,
            first: std::array::from_fn(|i| a[i] * first.a as f64),
            second: std::array::from_fn(|i| b[i] * second.a as f64),
            alpha: [first.a as f64, second.a as f64],
            hues: [ah.or(bh).unwrap_or(0.0), bh.or(ah).unwrap_or(0.0)],
        }
    }
}

/// Endpoint conversion and premultiplication happen once, not per sample.
pub(crate) struct PreparedColorInterpolation {
    method: ColorInterpolationMethod,
    first: [f64; 3],
    second: [f64; 3],
    alpha: [f64; 2],
    hues: [f64; 2],
}

impl PreparedColorInterpolation {
    #[cfg(test)]
    pub(crate) fn sample(&self, progress: f64, alpha_multiplier: f64) -> Color {
        self.sample_weights(1.0 - progress, progress, alpha_multiplier)
    }

    pub(crate) fn sample_weights(
        &self,
        first_weight: f64,
        second_weight: f64,
        alpha_multiplier: f64,
    ) -> Color {
        let (rgb, alpha) = self.unrounded_sample(first_weight, second_weight);
        let [r, g, b] = rgb.map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8);
        Color::rgba(
            r,
            g,
            b,
            (alpha * alpha_multiplier).round().clamp(0.0, 255.0) as u8,
        )
    }

    pub(crate) fn sample_with_premultiplied(&self, progress: f64) -> (Color, [f64; 4]) {
        let (rgb, alpha) = self.unrounded_sample(1.0 - progress, progress);
        let [r, g, b] = rgb.map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8);
        (
            Color::rgba(r, g, b, alpha.round().clamp(0.0, 255.0) as u8),
            [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha],
        )
    }

    fn unrounded_sample(&self, first_weight: f64, second_weight: f64) -> ([f64; 3], f64) {
        let alpha = self.alpha[0] * first_weight + self.alpha[1] * second_weight;
        let coordinates = std::array::from_fn::<_, 3, _>(|i| {
            if alpha > 0.0 {
                (self.first[i] * first_weight + self.second[i] * second_weight) / alpha
            } else {
                0.0
            }
        });
        let rgb = if let Some(space) = self.method.space.polar() {
            space.to_srgb(
                [coordinates[0], coordinates[1]],
                self.method
                    .hue
                    .interpolate(self.hues[0], self.hues[1], second_weight),
            )
        } else if let Some(space) = self.method.space.rgb() {
            cs::linear_srgb_to_srgb(space.to_linear_srgb(coordinates))
        } else {
            match self.method.space {
                ColorInterpolationSpace::Srgb => coordinates.map(|c| (c / 255.0).clamp(0.0, 1.0)),
                ColorInterpolationSpace::SrgbLinear
                | ColorInterpolationSpace::DisplayP3Linear
                | ColorInterpolationSpace::XyzD50
                | ColorInterpolationSpace::XyzD65 => cs::linear_srgb_to_srgb(coordinates),
                ColorInterpolationSpace::Lab => cs::linear_srgb_to_srgb(cs::lab_to_linear_srgb(
                    coordinates[0],
                    coordinates[1],
                    coordinates[2],
                )),
                ColorInterpolationSpace::Oklab => cs::linear_srgb_to_srgb(
                    cs::oklab_to_linear_srgb(coordinates[0], coordinates[1], coordinates[2]),
                ),
                _ => unreachable!(),
            }
        };
        (rgb, alpha)
    }
}
