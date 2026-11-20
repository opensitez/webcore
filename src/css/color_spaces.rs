//! The colour spaces CSS Color 4 §7-§10 and CSS Color 5 §3 define, and the
//! conversions from each into the sRGB bytes the painter needs.
//!
//! Every matrix here is the one printed in css-color-4 §17 ("Sample code for
//! colour conversions"). Numbers are carried in `f64`: the round trip through
//! Lab is a cube root followed by a 3x3 matrix and a gamma curve, and in `f32`
//! that drifts by more than a byte on saturated colours.

/// Linear-light sRGB to a gamma-encoded sRGB byte. css-color-4 §17.
fn srgb_encode(c: f64) -> u8 {
    (srgb_encode_unit(c) * 255.0).round() as u8
}

fn srgb_encode_unit(c: f64) -> f64 {
    srgb_encode_extended(c).clamp(0.0, 1.0)
}

fn srgb_encode_extended(c: f64) -> f64 {
    if c.abs() <= 0.0031308 {
        12.92 * c
    } else {
        (1.055 * c.abs().powf(1.0 / 2.4) - 0.055).copysign(c)
    }
}

/// A gamma-encoded sRGB channel (0-1) to linear light. The inverse of
/// `srgb_encode`, needed by any space that mixes in linear light. Extended-range
/// negative channels use the reflected transfer curve, not just the linear toe.
pub fn srgb_decode(c: f64) -> f64 {
    if c.abs() <= 0.04045 {
        c / 12.92
    } else {
        ((c.abs() + 0.055) / 1.055).powf(2.4).copysign(c)
    }
}

/// ProPhoto RGB's signed transfer curve, CSS Color 4 conversions.js.
fn prophoto_decode(c: f64) -> f64 {
    if c.abs() <= PROPHOTO_ENCODED_KNEE {
        c / PROPHOTO_LINEAR_SLOPE
    } else {
        c.abs().powf(PROPHOTO_TRANSFER_EXPONENT).copysign(c)
    }
}

fn mat3(m: [f64; 9], v: [f64; 3]) -> [f64; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

const XYZ_D65_TO_LINEAR_SRGB: [f64; 9] = [
    3.2409699419045226,
    -1.5373831775700939,
    -0.4986107602930034,
    -0.9692436362808796,
    1.8759675015077204,
    0.04155505740717559,
    0.05563007969699366,
    -0.20397695888897652,
    1.0569715142428786,
];

const LINEAR_SRGB_TO_XYZ_D65: [f64; 9] = [
    506752.0 / 1228815.0, 87881.0 / 245763.0, 12673.0 / 70218.0,
    87098.0 / 409605.0, 175762.0 / 245763.0, 12673.0 / 175545.0,
    7918.0 / 409605.0, 87881.0 / 737289.0, 1001167.0 / 1053270.0,
];

const D65_TO_D50: [f64; 9] = [
    1.0479297925449969, 0.022946870601609652, -0.05019226628920524,
    0.02962780877005599, 0.9904344267538799, -0.017073799063418826,
    -0.009243040646204504, 0.015055191490298152, 0.7518742814281371,
];

/// Bradford-adapted D50 to D65, css-color-4 §17.
const D50_TO_D65: [f64; 9] = [
    0.9554734527042182,
    -0.023098536874261423,
    0.0632593086610217,
    -0.028369706963208136,
    1.0099954580058226,
    0.021041398966943008,
    0.012314001688319899,
    -0.020507696433477912,
    1.3303659366080753,
];

const LINEAR_P3_TO_XYZ_D65: [f64; 9] = [
    0.4865709486482162,
    0.26566769316909306,
    0.1982172852343625,
    0.2289745640697488,
    0.6917385218365064,
    0.079286914093745,
    0.0000000000000000,
    0.04511338185890264,
    1.043944368900976,
];

/// CSS Color 4 conversions.js, lin_a98rgb_to_XYZ.
const LINEAR_A98_TO_XYZ_D65: [f64; 9] = [
    573536.0 / 994567.0,
    263643.0 / 1420810.0,
    187206.0 / 994567.0,
    591459.0 / 1989134.0,
    6239551.0 / 9945670.0,
    374412.0 / 4972835.0,
    53769.0 / 1989134.0,
    351524.0 / 4972835.0,
    4929758.0 / 4972835.0,
];

/// CSS Color 4 conversions.js, lin_ProPhoto_to_XYZ (D50, not D65).
const LINEAR_PROPHOTO_TO_XYZ_D50: [f64; 9] = [
    0.79776664490064230,
    0.13518129740053308,
    0.03134773412839220,
    0.28807482881940130,
    0.71183523424187300,
    0.00008993693872564,
    0.00000000000000000,
    0.00000000000000000,
    0.82510460251046020,
];

// CSS Color 4 conversions.js inverse RGB matrices and Rec.2020 primaries.
const XYZ_D65_TO_LINEAR_P3: [f64; 9] = [
    446124.0 / 178915.0, -333277.0 / 357830.0, -72051.0 / 178915.0,
    -14852.0 / 17905.0, 63121.0 / 35810.0, 423.0 / 17905.0,
    11844.0 / 330415.0, -50337.0 / 660830.0, 316169.0 / 330415.0,
];
const XYZ_D65_TO_LINEAR_A98: [f64; 9] = [
    1829569.0 / 896150.0, -506331.0 / 896150.0, -308931.0 / 896150.0,
    -851781.0 / 878810.0, 1648619.0 / 878810.0, 36519.0 / 878810.0,
    16779.0 / 1248040.0, -147721.0 / 1248040.0, 1266979.0 / 1248040.0,
];
const XYZ_D50_TO_LINEAR_PROPHOTO: [f64; 9] = [
    1.34578688164715830, -0.25557208737979464, -0.05110186497554526,
    -0.54463070512490190, 1.50824774284514680, 0.02052744743642139,
    0.0, 0.0, 1.21196754563894520,
];
const LINEAR_REC2020_TO_XYZ_D65: [f64; 9] = [
    63426534.0 / 99577255.0, 20160776.0 / 139408157.0, 47086771.0 / 278816314.0,
    26158966.0 / 99577255.0, 472592308.0 / 697040785.0, 8267143.0 / 139408157.0,
    0.0, 19567812.0 / 697040785.0, 295819943.0 / 278816314.0,
];
const XYZ_D65_TO_LINEAR_REC2020: [f64; 9] = [
    30757411.0 / 17917100.0, -6372589.0 / 17917100.0, -4539589.0 / 17917100.0,
    -19765991.0 / 29648200.0, 47925759.0 / 29648200.0, 467509.0 / 29648200.0,
    792561.0 / 44930125.0, -1921689.0 / 44930125.0, 42328811.0 / 44930125.0,
];

#[derive(Clone, Copy, Debug)]
pub(crate) enum RgbSpace {
    DisplayP3,
    DisplayP3Linear,
    A98,
    ProPhoto,
    Rec2020,
}

const A98_TRANSFER_EXPONENT: f64 = 563.0 / 256.0;
const REC2020_TRANSFER_EXPONENT: f64 = 2.4;
const PROPHOTO_TRANSFER_EXPONENT: f64 = 1.8;
const PROPHOTO_LINEAR_KNEE: f64 = 1.0 / 512.0;
const PROPHOTO_LINEAR_SLOPE: f64 = 16.0;
const PROPHOTO_ENCODED_KNEE: f64 = PROPHOTO_LINEAR_KNEE * PROPHOTO_LINEAR_SLOPE;

impl RgbSpace {
    pub(crate) fn from_linear_srgb(self, rgb: [f64; 3]) -> [f64; 3] {
        let xyz = mat3(LINEAR_SRGB_TO_XYZ_D65, rgb);
        match self {
            Self::DisplayP3 => mat3(XYZ_D65_TO_LINEAR_P3, xyz).map(srgb_encode_extended),
            Self::DisplayP3Linear => mat3(XYZ_D65_TO_LINEAR_P3, xyz),
            Self::A98 => mat3(XYZ_D65_TO_LINEAR_A98, xyz)
                .map(|c| c.abs().powf(1.0 / A98_TRANSFER_EXPONENT).copysign(c)),
            Self::ProPhoto => mat3(XYZ_D50_TO_LINEAR_PROPHOTO, mat3(D65_TO_D50, xyz))
                .map(|c| if c.abs() < PROPHOTO_LINEAR_KNEE { c * PROPHOTO_LINEAR_SLOPE }
                    else { c.abs().powf(1.0 / PROPHOTO_TRANSFER_EXPONENT).copysign(c) }),
            Self::Rec2020 => mat3(XYZ_D65_TO_LINEAR_REC2020, xyz)
                .map(|c| c.abs().powf(1.0 / REC2020_TRANSFER_EXPONENT).copysign(c)),
        }
    }

    pub(crate) fn to_linear_srgb(self, coordinates: [f64; 3]) -> [f64; 3] {
        let xyz = match self {
            Self::DisplayP3 => mat3(LINEAR_P3_TO_XYZ_D65, coordinates.map(srgb_decode)),
            Self::DisplayP3Linear => mat3(LINEAR_P3_TO_XYZ_D65, coordinates),
            Self::A98 => mat3(LINEAR_A98_TO_XYZ_D65, coordinates
                .map(|c| c.abs().powf(A98_TRANSFER_EXPONENT).copysign(c))),
            Self::ProPhoto => mat3(D50_TO_D65,
                mat3(LINEAR_PROPHOTO_TO_XYZ_D50, coordinates.map(prophoto_decode))),
            Self::Rec2020 => mat3(LINEAR_REC2020_TO_XYZ_D65, coordinates
                .map(|c| c.abs().powf(REC2020_TRANSFER_EXPONENT).copysign(c))),
        };
        mat3(XYZ_D65_TO_LINEAR_SRGB, xyz)
    }
}

/// Linear-light sRGB triple to bytes.
pub(crate) fn linear_srgb_to_bytes(rgb: [f64; 3]) -> (u8, u8, u8) {
    (
        srgb_encode(rgb[0]),
        srgb_encode(rgb[1]),
        srgb_encode(rgb[2]),
    )
}

pub(crate) fn linear_srgb_to_srgb(rgb: [f64; 3]) -> [f64; 3] {
    gamut_map_linear_srgb(rgb).map(srgb_encode_unit)
}

// CSS Color 4 binary-search local-MINDE thresholds, in Oklab units.
const GAMUT_JUST_NOTICEABLE_DIFFERENCE: f64 = 0.02;
const GAMUT_SEARCH_EPSILON: f64 = 0.0001;
const MAX_GAMUT_SEARCH_ITERATIONS: usize = 512;

/// Map final interpolated colors to the painter's sRGB gamut. Keep conversion
/// and interpolation extended-range; reduce chroma only at the output boundary.
fn gamut_map_linear_srgb(rgb: [f64; 3]) -> [f64; 3] {
    let in_gamut = |color: [f64; 3]| color.iter().all(|channel| (0.0..=1.0).contains(channel));
    if in_gamut(rgb) { return rgb; }
    let clip = |color: [f64; 3]| color.map(|channel| channel.clamp(0.0, 1.0));
    let mut clipped = clip(rgb);
    if !rgb.iter().all(|channel| channel.is_finite()) { return clipped; }
    let [lightness, a, b] = linear_srgb_to_oklab(rgb);
    if lightness >= 1.0 { return [1.0; 3]; }
    if lightness <= 0.0 { return [0.0; 3]; }
    let chroma = a.hypot(b);
    if !chroma.is_finite() || chroma == 0.0 { return clipped; }
    let delta = |color: [f64; 3], current: [f64; 3]| {
        let lab = linear_srgb_to_oklab(color);
        (lab[0] - current[0]).hypot(lab[1] - current[1]).hypot(lab[2] - current[2])
    };
    if delta(clipped, [lightness, a, b]) < GAMUT_JUST_NOTICEABLE_DIFFERENCE {
        return clipped;
    }
    let direction = [a / chroma, b / chroma];
    let mut minimum = 0.0;
    let mut maximum = chroma;
    let mut minimum_in_gamut = true;
    for _ in 0..MAX_GAMUT_SEARCH_ITERATIONS {
        if maximum - minimum <= GAMUT_SEARCH_EPSILON { break; }
        let current_chroma = minimum + (maximum - minimum) * 0.5;
        let current = [lightness, direction[0] * current_chroma, direction[1] * current_chroma];
        let candidate = oklab_to_linear_srgb(current[0], current[1], current[2]);
        if minimum_in_gamut && in_gamut(candidate) {
            minimum = current_chroma;
            continue;
        }
        clipped = clip(candidate);
        let error = delta(clipped, current);
        if error < GAMUT_JUST_NOTICEABLE_DIFFERENCE {
            if GAMUT_JUST_NOTICEABLE_DIFFERENCE - error < GAMUT_SEARCH_EPSILON {
                return clipped;
            }
            minimum_in_gamut = false;
            minimum = current_chroma;
        } else {
            maximum = current_chroma;
        }
    }
    clipped
}

#[cfg(test)]
mod gamut_output_tests {
    use super::*;

    #[test]
    fn gamut_output_preserves_in_gamut_values_and_is_idempotent() {
        for rgb in [[0.0; 3], [1.0; 3], [0.15, 0.7, 0.25], [1.0, 0.0, 0.0]] {
            assert_eq!(gamut_map_linear_srgb(rgb), rgb);
        }
        for hue in (0..360).step_by(15) {
            let (a, b) = polar_to_rect(0.4, f64::from(hue));
            let source = oklab_to_linear_srgb(0.65, a, b);
            let mapped = gamut_map_linear_srgb(source);
            assert!(mapped.iter().all(|c| (0.0..=1.0).contains(c)), "{hue}: {mapped:?}");
            assert_eq!(gamut_map_linear_srgb(mapped), mapped);
        }
    }

    #[test]
    fn gamut_output_maps_sdr_lightness_extremes_to_black_and_white() {
        assert_eq!(gamut_map_linear_srgb(oklab_to_linear_srgb(-0.1, 0.3, -0.2)), [0.0; 3]);
        assert_eq!(gamut_map_linear_srgb(oklab_to_linear_srgb(1.1, 0.3, -0.2)), [1.0; 3]);
    }

    #[test]
    fn gamut_output_reduces_chroma_instead_of_hard_clipping() {
        // Independently generated with the local spec's conversions.js matrices
        // and its binary-search/local-MINDE pseudocode, retaining linear RGB.
        for (p3, expected) in [
            ([1.0, 0.0, 0.0], [1.0, 0.044569516204190716, 0.04593161114017414]),
            ([0.0, 1.0, 0.0], [0.0, 0.9857637107710325, 0.15974244397343879]),
            ([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]),
        ] {
            let mapped = linear_srgb_to_srgb(RgbSpace::DisplayP3.to_linear_srgb(p3));
            for (actual, reference) in mapped.into_iter().zip(expected) {
                assert!((actual - reference).abs() < 1e-5, "{p3:?}: {mapped:?}");
            }
        }
        let source = RgbSpace::DisplayP3.to_linear_srgb([1.0, 0.0, 0.0]);
        let mapped = linear_srgb_to_srgb(source);
        assert!((mapped[0] - 1.0).abs() < 1e-12);
        // Local-MINDE keeps the perceptual lightness/hue by adding some green
        // and blue; independent channel clipping would instead return pure red.
        assert!(mapped[1] > 0.0 && mapped[2] > 0.0);
        let lab = linear_srgb_to_oklab(gamut_map_linear_srgb(source));
        let origin = linear_srgb_to_oklab(source);
        assert!((lab[0] - origin[0]).abs() < GAMUT_JUST_NOTICEABLE_DIFFERENCE);
    }

    #[test]
    fn gamut_output_is_shared_by_polar_interpolation_without_changing_alpha() {
        use crate::css::color_interpolation::ColorInterpolationMethod;
        use crate::types::Color;
        let method = ColorInterpolationMethod::parse_tokens(&["in", "oklch"]).unwrap();
        let prepared = method.prepare(Color::rgba(0, 255, 0, 128), Color::rgba(0, 0, 255, 128));
        let (color, premultiplied) = prepared.sample_with_premultiplied(0.5);
        assert_eq!(color.a, 128);
        assert_eq!(premultiplied[3], 128.0);
        let first = PolarSpace::Oklch.from_bytes(0, 255, 0);
        let second = PolarSpace::Oklch.from_bytes(0, 0, 255);
        let hue = crate::css::color_interpolation::HueInterpolation::Shorter.interpolate(
            first.hue.unwrap(), second.hue.unwrap(), 0.5);
        let (a, b) = polar_to_rect((first.coordinates[1] + second.coordinates[1]) * 0.5, hue);
        let linear = oklab_to_linear_srgb((first.coordinates[0] + second.coordinates[0]) * 0.5, a, b);
        let mapped = linear_srgb_to_srgb(linear);
        assert_eq!([color.r, color.g, color.b], mapped.map(|c| (c * 255.0).round() as u8));
        assert_ne!([color.r, color.g, color.b], linear.map(srgb_encode));
    }
}

/// Oklab to linear-light sRGB. css-color-4 §9.2.
pub fn oklab_to_linear_srgb(l: f64, a: f64, b: f64) -> [f64; 3] {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
    ]
}

/// Linear-light sRGB to Oklab — the inverse used by `color-mix(in oklab, …)`.
pub fn linear_srgb_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    let l = 0.4122214708 * rgb[0] + 0.5363325363 * rgb[1] + 0.0514459929 * rgb[2];
    let m = 0.2119034982 * rgb[0] + 0.6806995451 * rgb[1] + 0.1073969566 * rgb[2];
    let s = 0.0883024619 * rgb[0] + 0.2817188376 * rgb[1] + 0.6299787005 * rgb[2];
    let (l_, m_, s_) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
    ]
}

pub fn oklab_to_bytes(l: f64, a: f64, b: f64) -> (u8, u8, u8) {
    linear_srgb_to_bytes(oklab_to_linear_srgb(l, a, b))
}

/// CIE Lab (D50 white, as CSS specifies) to linear-light sRGB.
/// css-color-4 §8.2 plus the D50 to D65 adaptation.
pub fn lab_to_bytes(l: f64, a: f64, b: f64) -> (u8, u8, u8) {
    linear_srgb_to_bytes(lab_to_linear_srgb(l, a, b))
}

pub(crate) fn lab_to_linear_srgb(l: f64, a: f64, b: f64) -> [f64; 3] {
    const KAPPA: f64 = 24389.0 / 27.0;
    const EPSILON: f64 = 216.0 / 24389.0;
    // The D50 reference white css-color-4 §17 uses.
    const WHITE_D50: [f64; 3] = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];

    let fy = (l + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b / 200.0;
    let x = if fx.powi(3) > EPSILON {
        fx.powi(3)
    } else {
        (116.0 * fx - 16.0) / KAPPA
    };
    let y = if l > KAPPA * EPSILON {
        ((l + 16.0) / 116.0).powi(3)
    } else {
        l / KAPPA
    };
    let z = if fz.powi(3) > EPSILON {
        fz.powi(3)
    } else {
        (116.0 * fz - 16.0) / KAPPA
    };
    let xyz_d50 = [x * WHITE_D50[0], y * WHITE_D50[1], z * WHITE_D50[2]];
    let xyz_d65 = mat3(D50_TO_D65, xyz_d50);
    mat3(XYZ_D65_TO_LINEAR_SRGB, xyz_d65)
}

/// A polar space (`lch`/`oklch`) to its rectangular pair. Hue is in degrees.
pub fn polar_to_rect(c: f64, h_deg: f64) -> (f64, f64) {
    let h = h_deg.to_radians();
    (c * h.cos(), c * h.sin())
}

/// sRGB to D50 Lab, using the inverse conversion and Bradford adaptation in
/// CSS Color 4's sample conversion code.
pub(crate) fn linear_srgb_to_lab(rgb: [f64; 3]) -> [f64; 3] {
    let xyz = mat3(D65_TO_D50, mat3(LINEAR_SRGB_TO_XYZ_D65, rgb));
    let white = [0.3457 / 0.3585, 1.0, (1.0 - 0.3457 - 0.3585) / 0.3585];
    let f: [f64; 3] = std::array::from_fn(|i| {
        let value = xyz[i] / white[i];
        if value > 216.0 / 24389.0 { value.cbrt() }
        else { ((24389.0 / 27.0) * value + 16.0) / 116.0 }
    });
    [116.0 * f[1] - 16.0, 500.0 * (f[0] - f[1]), 200.0 * (f[1] - f[2])]
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PolarSpace { Hsl, Hwb, Lch, Oklch }

pub(crate) struct PolarColor {
    pub coordinates: [f64; 2],
    pub hue: Option<f64>,
}

fn rgb_to_hsl(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let light = (max + min) * 0.5;
    if delta == 0.0 { return [0.0, 0.0, light]; }
    let saturation = delta / (1.0 - (2.0 * light - 1.0).abs());
    let hue = if max == r { (g - b) / delta }
        else if max == g { (b - r) / delta + 2.0 }
        else { (r - g) / delta + 4.0 };
    [(hue * 60.0).rem_euclid(360.0), saturation, light]
}

pub(super) fn hsl_to_srgb(hue: f64, saturation: f64, light: f64) -> [f64; 3] {
    let hue = hue.rem_euclid(360.0) / 30.0;
    let a = saturation * light.min(1.0 - light);
    let channel = |n: f64| {
        let k = (n + hue).rem_euclid(12.0);
        light - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}

impl PolarSpace {
    #[cfg(test)]
    fn to_bytes(self, coordinates: [f64; 2], hue: f64) -> (u8, u8, u8) {
        let [r,g,b] = self.to_srgb(coordinates,hue).map(|c| (c*255.0).round() as u8);
        (r,g,b)
    }
    pub(crate) fn from_bytes(self, r: u8, g: u8, b: u8) -> PolarColor {
        match self {
            Self::Hsl | Self::Hwb => {
                let rgb = [r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0];
                let [hue, saturation, light] = rgb_to_hsl(rgb);
                if matches!(self, Self::Hsl) {
                    // CSS Color 4 epsilon: S <= 0.001%, in normalized units.
                    let powerless = saturation <= 0.00001;
                    PolarColor { coordinates: [if powerless { 0.0 } else { saturation }, light],
                        hue: (!powerless).then_some(hue) }
                } else {
                    let white = rgb[0].min(rgb[1]).min(rgb[2]);
                    let black = 1.0 - rgb[0].max(rgb[1]).max(rgb[2]);
                    // W + B >= 99.999%, in normalized units.
                    let powerless = white + black >= 0.99999;
                    PolarColor { coordinates: [white, if powerless { 1.0 - white } else { black }],
                        hue: (!powerless).then_some(hue) }
                }
            }
            Self::Lch | Self::Oklch => {
                let linear = bytes_to_linear_srgb(r, g, b);
                let lab = if matches!(self, Self::Lch) { linear_srgb_to_lab(linear) }
                    else { linear_srgb_to_oklab(linear) };
                let chroma = lab[1].hypot(lab[2]);
                // CSS Color 4's Lch and Oklch chroma epsilons.
                let epsilon = if matches!(self, Self::Lch) { 0.0015 } else { 0.000004 };
                let powerless = chroma <= epsilon;
                PolarColor { coordinates: [lab[0], if powerless { 0.0 } else { chroma }],
                    hue: (!powerless).then(|| lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0)) }
            }
        }
    }

    pub(crate) fn to_srgb(self, coordinates: [f64; 2], hue: f64) -> [f64; 3] {
        let [first, second] = coordinates;
        let rgb = match self {
            Self::Hsl => hsl_to_srgb(hue, first, second),
            Self::Hwb => {
                if first + second >= 1.0 { [first / (first + second); 3] }
                else { hsl_to_srgb(hue, 1.0, 0.5).map(|c| c * (1.0 - first - second) + first) }
            }
            Self::Lch | Self::Oklch => {
                let (a, b) = polar_to_rect(second, hue);
                return linear_srgb_to_srgb(if matches!(self, Self::Lch) { lab_to_linear_srgb(first, a, b) }
                    else { oklab_to_linear_srgb(first, a, b) });
            }
        };
        rgb.map(|c| c.clamp(0.0, 1.0))
    }
}

/// One of the predefined spaces `color()` names, css-color-4 §10.
/// Returns the sRGB bytes for the three coordinates given.
pub fn predefined_space_to_bytes(space: &str, c: [f64; 3]) -> Option<(u8, u8, u8)> {
    let linear = match space {
        "srgb" => [srgb_decode(c[0]), srgb_decode(c[1]), srgb_decode(c[2])],
        "srgb-linear" => c,
        "display-p3" => RgbSpace::DisplayP3.to_linear_srgb(c),
        "display-p3-linear" => RgbSpace::DisplayP3Linear.to_linear_srgb(c),
        "a98-rgb" => RgbSpace::A98.to_linear_srgb(c),
        "prophoto-rgb" => RgbSpace::ProPhoto.to_linear_srgb(c),
        "rec2020" => RgbSpace::Rec2020.to_linear_srgb(c),
        "xyz" | "xyz-d65" => mat3(XYZ_D65_TO_LINEAR_SRGB, c),
        "xyz-d50" => mat3(XYZ_D65_TO_LINEAR_SRGB, mat3(D50_TO_D65, c)),
        _ => return None,
    };
    Some(linear_srgb_to_bytes(linear))
}

/// Linear sRGB to CIE XYZ, D65 or Bradford-adapted D50.
pub(crate) fn linear_srgb_to_xyz(rgb: [f64; 3], d50: bool) -> [f64; 3] {
    let xyz = mat3(LINEAR_SRGB_TO_XYZ_D65, rgb);
    if d50 { mat3(D65_TO_D50, xyz) } else { xyz }
}

pub(crate) fn xyz_to_linear_srgb(xyz: [f64; 3], d50: bool) -> [f64; 3] {
    mat3(XYZ_D65_TO_LINEAR_SRGB, if d50 { mat3(D50_TO_D65, xyz) } else { xyz })
}

/// sRGB bytes to linear light — the entry point for mixing.
pub fn bytes_to_linear_srgb(r: u8, g: u8, b: u8) -> [f64; 3] {
    [
        srgb_decode(r as f64 / 255.0),
        srgb_decode(g as f64 / 255.0),
        srgb_decode(b as f64 / 255.0),
    ]
}

#[cfg(test)]
mod rectangular_rgb_conversion_tests {
    use super::*;

    #[test]
    fn predefined_rgb_conversions_match_local_specification_vectors() {
        // Evaluated with CSS Color 4 conversions.js, before output clipping.
        for (name, expected) in [
            ("display-p3", (95, 128, 156)),
            ("display-p3-linear", (165, 188, 205)),
            ("a98-rgb", (89, 129, 155)),
            ("prophoto-rgb", (69, 151, 173)),
            ("rec2020", (64, 123, 151)),
        ] {
            assert_eq!(predefined_space_to_bytes(name, [0.4, 0.5, 0.6]), Some(expected), "{name}");
        }
    }

    #[test]
    fn predefined_rgb_roundtrips_keep_signed_extended_channels() {
        for space in [RgbSpace::DisplayP3, RgbSpace::DisplayP3Linear, RgbSpace::A98,
            RgbSpace::ProPhoto, RgbSpace::Rec2020] {
            for linear in [[-0.1, 0.2, 1.3], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0],
                [-0.003, 0.001, 0.0], [0.2, 0.4, 0.6]] {
                let actual = space.to_linear_srgb(space.from_linear_srgb(linear));
                for (a,b) in actual.into_iter().zip(linear) {
                    assert!((a-b).abs() < 1e-6, "{space:?}: {linear:?} != {actual:?}");
                }
            }
        }
    }
}

#[cfg(test)]
mod prophoto_conversion_tests {
    use super::*;
    use crate::types::{Color, ComputedStyle};

    #[test]
    fn prophoto_transfer_matches_local_spec_on_both_sides_of_signed_knee() {
        for (encoded, linear) in [
            (0.03124, 0.0019525),
            (0.03125, 0.001953125),
            (0.03126, 0.0019542501439969284),
            (0.5, 0.2871745887492587),
        ] {
            assert!((prophoto_decode(encoded) - linear).abs() < 1e-14, "{encoded}");
            assert!((prophoto_decode(-encoded) + linear).abs() < 1e-14, "{encoded}");
        }
    }

    #[test]
    fn prophoto_conversion_matches_local_spec_vectors() {
        // conversions.js: lin_ProPhoto -> lin_ProPhoto_to_XYZ -> D50_to_D65
        // -> XYZ_to_lin_sRGB -> gam_sRGB, then existing byte clipping.
        for (channels, expected) in [
            ([0.4, 0.5, 0.6], (69, 151, 173)),
            ([0.0, 0.0, 0.0], (0, 0, 0)),
            ([1.0, 1.0, 1.0], (255, 255, 255)),
            ([0.5, 0.5, 0.5], (146, 146, 146)),
            ([0.02, 0.03, 0.04], (1, 7, 11)),
            ([0.03124, 0.03125, 0.03126], (6, 6, 6)),
            ([-0.5, 0.5, 0.5], (0, 173, 147)),
            ([0.5, -0.5, 0.5], (219, 0, 165)),
            ([1.2, 0.2, 0.4], (255, 0, 124)),
            ([0.4, 0.0, 0.6], (142, 0, 181)),
        ] {
            assert_eq!(predefined_space_to_bytes("prophoto-rgb", channels), Some(expected),
                "{channels:?}");
        }
    }

    #[test]
    fn prophoto_conversion_reaches_compiled_inline_variable_and_supports_paths() {
        for source in ["color(prophoto-rgb .4 .5 .6 / 40%)",
            "color(PROPHOTO-RGB 40% 50% 60% / .4)",
            "color(prophoto-rgb calc(40%) .5 .6 / 40%)"] {
            let expected = Color::rgba(69, 151, 173, 102);
            assert_eq!(crate::css::parse_color(source), Some(expected), "{source}");
            let doc = crate::parse_html(&format!("<!doctype html><style>
                #compiled {{color:{source}}}
                #variable {{--ink:{source};color:var(--ink)}}
                @supports (color:{source}) {{#supports {{color:{source}}}}}
                </style><div id='compiled'><span id='inherited'></span></div>
                <div id='inline' style='color:{source}'></div><div id='variable'></div>
                <div id='supports'></div>"));
            for id in ["compiled", "inherited", "inline", "variable", "supports"] {
                assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color,
                    expected, "{source}: {id}");
            }
        }
        assert_eq!(crate::css::parse_color("color(prophoto-rgb .4 none .6)"),
            Some(Color::rgb(142, 0, 181)));
        assert_eq!(crate::css::parse_color("color(prophoto-rgb .4 .5 .6 / none)"),
            Some(Color::rgba(69, 151, 173, 0)));
    }

    #[test]
    fn prophoto_invalid_declarations_keep_preceding_color() {
        let mut style = ComputedStyle::default();
        crate::css::apply::apply_property(&mut style, "background-color", "rgb(7 19 31)");
        let original = style.background.background_color;
        for source in [
            "color(prophoto-rgb bogus .5 .6)", "color(prophoto-rgb .4 .5)",
            "color(prophoto-rgb .4 .5 .6 .4)", "color(prophoto-rgb .4 .5 .6 / bogus)",
            "color(prophoto-rgb .4, .5, .6)", "color(prophoto-rgb .4 .5 .6 /)",
        ] {
            assert_eq!(crate::css::parse_color(source), None, "{source}");
            crate::css::apply::apply_property(&mut style, "background-color", source);
            assert_eq!(style.background.background_color, original, "{source}");
            assert!(!crate::css::supports::declaration_value(
                crate::css::properties::PropertyId::BackgroundColor, source), "{source}");
        }
    }
}

#[cfg(test)]
mod a98_conversion_tests {
    use super::*;
    use crate::types::{Color, ComputedStyle};

    #[test]
    fn a98_conversion_matches_local_spec_vectors() {
        // conversions.js: lin_a98rgb -> lin_a98rgb_to_XYZ -> XYZ_to_lin_sRGB
        // -> gam_sRGB, with the existing sRGB byte-output clipping policy.
        for (channels, expected) in [
            ([0.0, 0.0, 0.0], (0, 0, 0)),
            ([1.0, 1.0, 1.0], (255, 255, 255)),
            ([0.44, 0.5, 0.37], (106, 129, 92)),
            ([0.5, 0.5, 0.5], (129, 129, 129)),
            ([0.2, 0.4, 0.6], (0, 102, 156)),
            ([-0.5, 0.5, 0.5], (0, 129, 129)),
            ([0.5, -0.5, 0.5], (168, 0, 133)),
            ([1.2, 0.2, 0.4], (255, 48, 104)),
        ] {
            assert_eq!(predefined_space_to_bytes("a98-rgb", channels), Some(expected),
                "{channels:?}");
        }
    }

    #[test]
    fn a98_conversion_reaches_color_declarations_and_supports() {
        for (source, expected) in [
            ("color(a98-rgb 0.44 0.5 0.37)", Color::rgb(106, 129, 92)),
            ("color(A98-RGB 44% 50% 37%)", Color::rgb(106, 129, 92)),
            ("color(a98-rgb 0.44 0.5 0.37 / 40%)", Color::rgba(106, 129, 92, 102)),
            ("color(a98-rgb none 0 0)", Color::BLACK),
            (r"c\6flor(a\39 8-rgb .44 .5 .37)", Color::rgb(106, 129, 92)),
            ("color(a98-rgb calc(44%) .5 .37)", Color::rgb(106, 129, 92)),
        ] {
            assert_eq!(crate::css::parse_color(source), Some(expected), "{source}");
            let mut style = ComputedStyle::default();
            crate::css::apply::apply_property(&mut style, "background-color", source);
            assert_eq!(style.background.background_color, expected, "{source}");
            assert!(crate::css::supports::declaration_value(
                crate::css::properties::PropertyId::BackgroundColor, source), "{source}");
        }
    }

    #[test]
    fn a98_invalid_declarations_keep_preceding_color() {
        let mut style = ComputedStyle::default();
        crate::css::apply::apply_property(&mut style, "background-color", "rgb(7 19 31)");
        let original = style.background.background_color;
        for source in [
            "color(unknown 0.44 0.5 0.37)",
            "color(a98-rgb 0.44 0.5)",
            "color(a98-rgb bogus 0.5 0.37)",
            "color(a98-rgb 0.44 0.5 0.37 0.2)",
            "color(a98-rgb 0.44 0.5 0.37 / bogus)",
            "color(a98-rgb 0.44 0.5 0.37 /)",
            "color(a98-rgb 0.44 0.5 0.37 / 0.4 / 0.2)",
            "color(a98-rgb 0.44, 0.5, 0.37)",
            "color(a98-rgb 0.44px 0.5 0.37)",
            "color(a98-rgb calc(1px) 0.5 0.37)",
            "color(a98-rgb 0.44 0.5 0.37) trailing",
        ] {
            assert_eq!(crate::css::parse_color(source), None, "{source}");
            crate::css::apply::apply_property(&mut style, "background-color", source);
            assert_eq!(style.background.background_color, original, "{source}");
            assert!(!crate::css::supports::declaration_value(
                crate::css::properties::PropertyId::BackgroundColor, source), "{source}");
        }
    }

    #[test]
    fn predefined_color_validation_keeps_modern_channel_types_and_precision() {
        for (source, expected) in [
            ("color(srgb .5 none 50% / none)", Color::rgba(128, 0, 128, 0)),
            ("color(srgb 120% -0.1 .5 / 2)", Color::rgb(255, 0, 128)),
            ("color(srgb calc(50%) 0 min(.5, 1))", Color::rgb(128, 0, 128)),
            ("color(srgb .4999999999 0 0)", Color::rgb(127, 0, 0)),
            ("color(a98-rgb .44/**/ .5 .37 / -10%)", Color::rgba(106, 129, 92, 0)),
        ] {
            assert_eq!(crate::css::parse_color(source), Some(expected), "{source}");
        }
        for source in [
            "color(srgb 1 0 0 0.5)",
            "color(display-p3 1 0 0 / 50% junk)",
            "color(xyz-d65 bogus 0 0)",
            "color(srgb 1 0 0 /*)",
        ] {
            assert_eq!(crate::css::parse_color(source), None, "{source}");
        }
    }

    #[test]
    fn a98_conversion_reaches_compiled_inline_variable_and_inherited_colors() {
        let source = "color(a98-rgb .44 .5 .37 / 40%)";
        let expected = Color::rgba(106, 129, 92, 102);
        assert!(matches!(crate::css::rule::pre_parse_value(
            crate::css::properties::PropertyId::Color, source),
            crate::types::CssValue::Color(color) if color == expected));
        let doc = crate::parse_html(&format!("<!doctype html><style>
            #compiled {{color:{source}}}
            #variable {{--ink:{source};color:var(--ink)}}
            @supports (color:{source}) {{#supports {{color:{source}}}}}
            #invalid {{background-color:rgb(7 19 31);
                background-color:color(a98-rgb bogus .5 .37)}}
            </style><div id='compiled'><span id='inherited'></span></div>
            <div id='inline' style='color:{source}'></div><div id='variable'></div>
            <div id='supports'></div><div id='invalid'></div>"));
        for id in ["compiled", "inherited", "inline", "variable", "supports"] {
            assert_eq!(doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.text.color,
                expected, "{id}");
        }
        assert_eq!(doc.get_node(doc.get_element_by_id("invalid").unwrap()).unwrap()
            .style.background.background_color, Color::rgb(7, 19, 31));
    }
}

#[cfg(test)]
mod extended_srgb_conversion_tests {
    use super::*;
    use crate::types::{Color, ComputedStyle};

    #[test]
    fn extended_srgb_decode_matches_local_spec_vectors() {
        // CSS Color 4 conversions.js lin_sRGB, including both sides of the knee.
        for (encoded, linear) in [
            (-0.5, -0.21404114048223255),
            (-1.0, -1.0),
            (-0.04045, -0.0031308049535603713),
            (-0.04046, -0.003131594552688991),
        ] {
            assert!((srgb_decode(encoded) - linear).abs() < 1e-14,
                "{encoded}: {} != {linear}", srgb_decode(encoded));
        }
        for encoded in [0.0, 0.001, 0.04, 0.04045, 0.04046, 0.5, 1.0, 1.5] {
            assert_eq!(srgb_decode(-encoded), -srgb_decode(encoded));
        }
    }

    #[test]
    fn extended_p3_conversion_preserves_negative_channels_until_matrix_conversion() {
        // Local conversions.js: lin_P3 -> lin_P3_to_XYZ -> XYZ_to_lin_sRGB
        // -> gam_sRGB, then the existing byte-output clipping and rounding.
        for (source, channels, expected) in [
            ("color(display-p3 -0.5 0.5 0.5)", [-0.5, 0.5, 0.5], (0, 132, 130)),
            ("color(display-p3 0.5 -0.5 0.5)", [0.5, -0.5, 0.5], (151, 0, 136)),
            ("color(display-p3 -0.04 0.3 0.6)", [-0.04, 0.3, 0.6], (0, 78, 158)),
        ] {
            assert_eq!(predefined_space_to_bytes("display-p3", channels), Some(expected));
            assert_eq!(crate::css::parse_color(source),
                Some(Color::rgb(expected.0, expected.1, expected.2)), "{source}");
        }
        assert_eq!(crate::css::parse_color("color(display-p3 0.5 -0.5 0.5 / 40%)"),
            Some(Color::rgba(151, 0, 136, 102)));
        assert_eq!(crate::css::parse_color("color(display-p3 50% -50% 50%)"),
            Some(Color::rgb(151, 0, 136)));
    }

    #[test]
    fn extended_color_conversion_keeps_invalid_declaration_fallbacks() {
        let mut style = ComputedStyle::default();
        crate::css::apply::apply_property(&mut style, "background-color", "rgb(7 19 31)");
        let original = style.background.background_color;
        for source in ["color(unknown -0.5 0.5 0.5)", "color(display-p3 -0.5 0.5)"] {
            assert_eq!(crate::css::parse_color(source), None);
            crate::css::apply::apply_property(&mut style, "background-color", source);
            assert_eq!(style.background.background_color, original, "{source}");
        }
    }
}

#[cfg(test)]
mod polar_conversion_tests {
    use super::*;

    #[test]
    fn lab_inverse_matches_local_spec_conversion_vectors() {
        // Evaluated with the local CSS Color 4 conversions.js sample code.
        for (rgb, expected) in [([1.0,0.0,0.0], [54.29054140467193,80.80492817043522,69.89096476862429]),
            ([0.0,0.0,1.0], [29.56830197909668,68.28736460254686,-112.0297095251052])] {
            let actual = linear_srgb_to_lab(rgb);
            for i in 0..3 { assert!((actual[i]-expected[i]).abs() < 0.000001, "{actual:?}"); }
        }
    }

    #[test]
    fn polar_conversions_round_trip_srgb_bytes_and_remove_gray_hues() {
        for space in [PolarSpace::Hsl, PolarSpace::Hwb, PolarSpace::Lch, PolarSpace::Oklch] {
            for (r,g,b) in [(255,0,0), (0,255,0), (0,0,255), (43,91,133), (230,77,120)] {
                let color = space.from_bytes(r,g,b);
                assert!(color.hue.is_some(), "{space:?}");
                assert_eq!(space.to_bytes(color.coordinates, color.hue.unwrap()), (r,g,b), "{space:?}");
            }
            for gray in 0..=255 {
                let color = space.from_bytes(gray,gray,gray);
                assert!(color.hue.is_none(), "{space:?}: {gray}");
                assert_eq!(space.to_bytes(color.coordinates, 240.0), (gray,gray,gray), "{space:?}: {gray}");
            }
        }
    }
}
