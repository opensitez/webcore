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
        self.prepare_authored([(first, None), (second, None)])
    }

    /// css-color-4 §12.2. An endpoint's authored missing components are
    /// carried into this space and take the other endpoint's value; one
    /// authored in this space keeps its exact, unclipped values, and its
    /// specified powerless hue stays (only conversion makes it missing, §4.4.1).
    pub(crate) fn prepare_authored(
        self,
        endpoints: [(Color, Option<AuthoredColor>); 2],
    ) -> PreparedColorInterpolation {
        let space = self.space;
        let ends = endpoints.map(|(color, authored)| {
            let direct = authored.filter(|authored| authored.space == space);
            let (slots, hue) = match direct {
                Some(authored) => (authored.slots, Some(authored.slots[2])),
                None => self.byte_slots(color),
            };
            let missing = authored.map_or([false; 4], |authored| {
                let [a, b, c] = if authored.space == space {
                    [authored.missing[0], authored.missing[1], authored.missing[2]]
                } else {
                    carried_components(authored.space.analogs(), authored.missing, space.analogs())
                };
                [a, b, c, authored.missing[3]]
            });
            let alpha = authored.and_then(|authored| authored.alpha).unwrap_or(color.a as f64);
            (slots, hue, alpha, missing)
        });
        let polar = space.polar();
        let mut slots = [ends[0].0, ends[1].0];
        let mut hues = [ends[0].1, ends[1].1];
        let mut alpha = [ends[0].2, ends[1].2];
        for (end, other) in [(0, 1), (1, 0)] {
            let (missing, other_missing) = (ends[end].3, ends[other].3);
            for slot in 0..3 {
                if !missing[slot] { continue; }
                let value = (!other_missing[slot]).then_some(ends[other].0[slot]);
                if polar.is_some() && slot == 2 {
                    hues[end] = None;
                } else {
                    slots[end][slot] = value.unwrap_or(0.0);
                }
            }
            if missing[3] {
                alpha[end] = if other_missing[3] { 0.0 } else { ends[other].2 };
            }
        }
        let coordinates = slots.map(|slots| space.internal_from_slots(slots));
        // css-color-4 §12.2: a component missing from both endpoints stays
        // missing in the result.
        let mut missing: [bool; 4] = std::array::from_fn(|i| ends[0].3[i] && ends[1].3[i]);
        if polar.is_some() { missing[2] = hues[0].is_none() && hues[1].is_none(); }
        PreparedColorInterpolation {
            method: self,
            first: std::array::from_fn(|i| coordinates[0][i] * alpha[0]),
            second: std::array::from_fn(|i| coordinates[1][i] * alpha[1]),
            alpha,
            hues: [hues[0].or(hues[1]).unwrap_or(0.0), hues[1].or(hues[0]).unwrap_or(0.0)],
            missing,
        }
    }

    /// An sRGB color's components in slot order and units, with its hue
    /// (`None` when powerless) for polar spaces.
    fn byte_slots(self, color: Color) -> ([f64; 3], Option<f64>) {
        if let Some(space) = self.space.polar() {
            let color = space.from_bytes(color.r, color.g, color.b);
            return ([color.coordinates[0], color.coordinates[1], 0.0], color.hue);
        }
        if let Some(space) = self.space.rgb() {
            return (space.from_linear_srgb(cs::bytes_to_linear_srgb(color.r, color.g, color.b)), None);
        }
        let linear = cs::bytes_to_linear_srgb(color.r, color.g, color.b);
        let slots = match self.space {
            ColorInterpolationSpace::Srgb => [color.r, color.g, color.b].map(f64::from),
            ColorInterpolationSpace::Lab => cs::linear_srgb_to_lab(linear),
            ColorInterpolationSpace::Oklab => cs::linear_srgb_to_oklab(linear),
            _ => self.space.slots_from_linear(linear),
        };
        (slots, None)
    }
}

impl ColorInterpolationSpace {
    /// css-color-5 §4.1: an origin color's components in this space's slot
    /// order and units, with missing and powerless components as zero. An
    /// origin authored in this space keeps its exact, unclipped values.
    pub(crate) fn origin_slots(self, color: Color, authored: Option<AuthoredColor>) -> [f64; 3] {
        if let Some(authored) = authored.filter(|authored| authored.space == self) {
            return std::array::from_fn(|i| if authored.missing[i] { 0.0 } else { authored.slots[i] });
        }
        let (mut slots, hue) = ColorInterpolationMethod { space: self, hue: HueInterpolation::Shorter }
            .byte_slots(color);
        if self.polar().is_some() { slots[2] = hue.unwrap_or(0.0); }
        slots
    }

    /// css-color-4 §12.2 categories in slot order: rectangular channels, or
    /// a polar space's two coordinates followed by its hue.
    fn analogs(self) -> [Analog; 3] {
        use Analog::*;
        match self {
            Self::Lab | Self::Oklab => [Lightness, OpponentA, OpponentB],
            Self::Hsl => [Colorfulness, Lightness, Hue],
            Self::Hwb => [Whiteness, Blackness, Hue],
            Self::Lch | Self::Oklch => [Lightness, Colorfulness, Hue],
            _ => [Red, Green, Blue],
        }
    }

    /// Linear-light spaces interpolate as their equivalent linear sRGB, since
    /// the matrices commute with premultiplied interpolation.
    fn slots_from_linear(self, linear: [f64; 3]) -> [f64; 3] {
        match self {
            Self::XyzD50 => cs::linear_srgb_to_xyz(linear, true),
            Self::XyzD65 => cs::linear_srgb_to_xyz(linear, false),
            Self::DisplayP3Linear => cs::RgbSpace::DisplayP3Linear.from_linear_srgb(linear),
            _ => linear,
        }
    }

    /// Slot values to the coordinates premultiplied interpolation uses.
    fn internal_from_slots(self, slots: [f64; 3]) -> [f64; 3] {
        match self {
            Self::XyzD50 => cs::xyz_to_linear_srgb(slots, true),
            Self::XyzD65 => cs::xyz_to_linear_srgb(slots, false),
            Self::DisplayP3Linear => cs::RgbSpace::DisplayP3Linear.to_linear_srgb(slots),
            Self::Hsl | Self::Hwb | Self::Lch | Self::Oklch => [slots[0], slots[1], 0.0],
            _ => slots,
        }
    }
}

/// css-color-4 §12.2 component categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Analog {
    Red, Green, Blue, Lightness, Colorfulness, Hue, OpponentA, OpponentB, Whiteness, Blackness,
}

/// A color function's authored components: its space, values in that
/// space's slot order (hue last for polar spaces) and units (sRGB in
/// 0..255), and which of them, then alpha, were `none` (css-color-4 §4.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AuthoredColor {
    pub space: ColorInterpolationSpace,
    pub slots: [f64; 3],
    pub missing: [bool; 4],
    /// The unrounded alpha in 0..255, when it parsed.
    pub alpha: Option<f64>,
}

/// Missing analogous components carry individually. The components left
/// without analogs form an analogous set, carried when all are missing.
fn carried_components(source: [Analog; 3], missing: [bool; 4], target: [Analog; 3]) -> [bool; 3] {
    let source_missing = |category| (0..3).any(|i| source[i] == category && missing[i]);
    let unmatched: Vec<usize> = (0..3).filter(|&i| !target.contains(&source[i])).collect();
    let set_missing = !unmatched.is_empty() && unmatched.iter().all(|&i| missing[i]);
    target.map(|category| source_missing(category) || (set_missing && !source.contains(&category)))
}

/// Endpoint conversion and premultiplication happen once, not per sample.
pub(crate) struct PreparedColorInterpolation {
    method: ColorInterpolationMethod,
    first: [f64; 3],
    second: [f64; 3],
    alpha: [f64; 2],
    hues: [f64; 2],
    /// Components missing from both endpoints, then alpha.
    missing: [bool; 4],
}

impl PreparedColorInterpolation {
    /// css-color-5 §3: the mixed color in the interpolation space itself,
    /// unrounded and not gamut mapped, as `color-mix()` computes it. Weights
    /// are already normalized; `alpha_multiplier` scales only the alpha.
    pub(crate) fn mixed_authored(&self, first_weight: f64, second_weight: f64, alpha_multiplier: f64)
        -> AuthoredColor {
        let space = self.method.space;
        let alpha = self.alpha[0] * first_weight + self.alpha[1] * second_weight;
        let internal = std::array::from_fn::<_, 3, _>(|i| if alpha > 0.0 {
            (self.first[i] * first_weight + self.second[i] * second_weight) / alpha
        } else { 0.0 });
        let mut slots = match space {
            ColorInterpolationSpace::XyzD50 | ColorInterpolationSpace::XyzD65
            | ColorInterpolationSpace::DisplayP3Linear => space.slots_from_linear(internal),
            _ => internal,
        };
        if space.polar().is_some() {
            slots[2] = self.method.hue.interpolate(self.hues[0], self.hues[1], second_weight);
        }
        for (slot, missing) in slots.iter_mut().zip(self.missing) {
            if missing { *slot = 0.0; }
        }
        AuthoredColor { space, slots, missing: self.missing, alpha: Some(alpha * alpha_multiplier) }
    }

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
