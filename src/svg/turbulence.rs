//! `feTurbulence` (Filter Effects 1 §feTurbulenceElement): the spec's
//! reference Perlin-noise implementation, ported as written (lattice setup,
//! `noise2`, octave sum and tile stitching).

use tiny_skia::{Pixmap, PremultipliedColorU8, Transform};

const B_SIZE: usize = 0x100;
const BM: i64 = 0xff;
const PERLIN_N: f64 = 4096.0;
const RAND_M: i64 = 2147483647;
const RAND_A: i64 = 16807;
const RAND_Q: i64 = 127773;
const RAND_R: i64 = 2836;

struct Lattice {
    selector: [usize; B_SIZE + B_SIZE + 2],
    gradient: [[[f64; 2]; B_SIZE + B_SIZE + 2]; 4],
}

fn setup_seed(mut seed: i64) -> i64 {
    if seed <= 0 { seed = -(seed % (RAND_M - 1)) + 1; }
    if seed > RAND_M - 1 { seed = RAND_M - 1; }
    seed
}

fn random(seed: i64) -> i64 {
    let mut result = RAND_A * (seed % RAND_Q) - RAND_R * (seed / RAND_Q);
    if result <= 0 { result += RAND_M; }
    result
}

impl Lattice {
    fn new(seed: i64) -> Box<Self> {
        let mut lattice = Box::new(Self {
            selector: [0; B_SIZE + B_SIZE + 2],
            gradient: [[[0.0; 2]; B_SIZE + B_SIZE + 2]; 4],
        });
        let mut seed = setup_seed(seed);
        for k in 0..4 {
            for i in 0..B_SIZE {
                lattice.selector[i] = i;
                for j in 0..2 {
                    seed = random(seed);
                    lattice.gradient[k][i][j] =
                        ((seed % (B_SIZE as i64 + B_SIZE as i64)) - B_SIZE as i64) as f64 / B_SIZE as f64;
                }
                let g = lattice.gradient[k][i];
                let s = (g[0] * g[0] + g[1] * g[1]).sqrt();
                if s > 0.0 {
                    lattice.gradient[k][i][0] /= s;
                    lattice.gradient[k][i][1] /= s;
                }
            }
        }
        let mut i = B_SIZE - 1;
        while i > 0 {
            let k = lattice.selector[i];
            seed = random(seed);
            let j = (seed % B_SIZE as i64) as usize;
            lattice.selector[i] = lattice.selector[j];
            lattice.selector[j] = k;
            i -= 1;
        }
        for i in 0..B_SIZE + 2 {
            lattice.selector[B_SIZE + i] = lattice.selector[i];
            for k in 0..4 {
                lattice.gradient[k][B_SIZE + i] = lattice.gradient[k][i];
            }
        }
        lattice
    }

    fn noise2(&self, channel: usize, vec: [f64; 2], stitch: Option<&Stitch>) -> f64 {
        let setup = |value: f64| {
            let t = value + PERLIN_N;
            let b0 = t as i64;
            (b0, b0 + 1, t - b0 as f64, t - b0 as f64 - 1.0)
        };
        let (mut bx0, mut bx1, rx0, rx1) = setup(vec[0]);
        let (mut by0, mut by1, ry0, ry1) = setup(vec[1]);
        bx0 &= BM; bx1 &= BM; by0 &= BM; by1 &= BM;
        // Like Skia, stitching compares the unmasked lattice position with
        // the wrap point (which carries the PerlinN offset), then masks.
        let (bx0, bx1, by0, by1) = if let Some(stitch) = stitch {
            let (rawx0, rawy0) = ((vec[0] + PERLIN_N) as i64, (vec[1] + PERLIN_N) as i64);
            let wrap = |raw: i64, wrap: i64, size: i64| if raw >= wrap { raw - size } else { raw };
            (wrap(rawx0, stitch.wrap_x, stitch.width) & BM, wrap(rawx0 + 1, stitch.wrap_x, stitch.width) & BM,
                wrap(rawy0, stitch.wrap_y, stitch.height) & BM, wrap(rawy0 + 1, stitch.wrap_y, stitch.height) & BM)
        } else { (bx0, bx1, by0, by1) };
        let i = self.selector[bx0 as usize];
        let j = self.selector[bx1 as usize];
        let b00 = self.selector[i + by0 as usize];
        let b10 = self.selector[j + by0 as usize];
        let b01 = self.selector[i + by1 as usize];
        let b11 = self.selector[j + by1 as usize];
        let s_curve = |t: f64| t * t * (3.0 - 2.0 * t);
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let (sx, sy) = (s_curve(rx0), s_curve(ry0));
        let g = &self.gradient[channel];
        let u = rx0 * g[b00][0] + ry0 * g[b00][1];
        let v = rx1 * g[b10][0] + ry0 * g[b10][1];
        let a = lerp(sx, u, v);
        let u = rx0 * g[b01][0] + ry1 * g[b01][1];
        let v = rx1 * g[b11][0] + ry1 * g[b11][1];
        let b = lerp(sx, u, v);
        lerp(sy, a, b)
    }
}

#[derive(Clone, Copy)]
struct Stitch { width: i64, height: i64, wrap_x: i64, wrap_y: i64 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Turbulence {
    pub base_frequency: (f64, f64),
    pub octaves: u32,
    pub seed: f64,
    pub fractal_noise: bool,
    /// `stitchTiles="stitch"`: the tile (primitive subregion) in user space.
    pub stitch_tile: Option<(f64, f64, f64, f64)>,
}

impl Turbulence {
    fn sample(&self, lattice: &Lattice, channel: usize, point: (f64, f64)) -> f64 {
        let (mut fx, mut fy) = self.base_frequency;
        let mut stitch = self.stitch_tile.map(|(tile_x, tile_y, tile_w, tile_h)| {
            let adjust = |frequency: f64, size: f64| {
                if frequency == 0.0 || size <= 0.0 { return frequency; }
                let low = (size * frequency).floor() / size;
                let high = (size * frequency).ceil() / size;
                if low > 0.0 && frequency / low < high / frequency { low } else { high }
            };
            fx = adjust(fx, tile_w);
            fy = adjust(fy, tile_h);
            let width = (tile_w * fx + 0.5) as i64;
            let height = (tile_h * fy + 0.5) as i64;
            Stitch {
                width,
                height,
                wrap_x: (tile_x * fx + PERLIN_N + width as f64) as i64,
                wrap_y: (tile_y * fy + PERLIN_N + height as f64) as i64,
            }
        });
        let mut vec = [point.0 * fx, point.1 * fy];
        let (mut sum, mut ratio) = (0.0, 1.0);
        for _ in 0..self.octaves {
            let noise = lattice.noise2(channel, vec, stitch.as_ref());
            sum += if self.fractal_noise { noise } else { noise.abs() } / ratio;
            vec = [vec[0] * 2.0, vec[1] * 2.0];
            ratio *= 2.0;
            if let Some(stitch) = &mut stitch {
                stitch.width *= 2;
                stitch.wrap_x = 2 * stitch.wrap_x - PERLIN_N as i64;
                stitch.height *= 2;
                stitch.wrap_y = 2 * stitch.wrap_y - PERLIN_N as i64;
            }
        }
        sum
    }

    /// Renders device pixels inside `bounds` (`[left, top, right, bottom)`);
    /// `user_from_device` maps a device pixel to the filtered element's user
    /// space, where the noise is defined.
    pub(super) fn render(&self, width: u32, height: u32, user_from_device: Transform,
        bounds: [usize; 4]) -> Option<Pixmap> {
        let mut out = Pixmap::new(width, height)?;
        let lattice = Lattice::new(self.seed.round().clamp(-(RAND_M as f64), RAND_M as f64) as i64);
        let [left, top, right, bottom] = bounds;
        let (right, bottom) = (right.min(width as usize), bottom.min(height as usize));
        let pixels = out.pixels_mut();
        for y in top..bottom {
            for x in left..right {
                let mut point = [tiny_skia::Point::from_xy(x as f32, y as f32)];
                user_from_device.map_points(&mut point);
                let point = (point[0].x as f64, point[0].y as f64);
                let mut rgba = [0u8; 4];
                for (channel, value) in rgba.iter_mut().enumerate() {
                    let sum = self.sample(&lattice, channel, point);
                    let unit = if self.fractal_noise { (sum + 1.0) / 2.0 } else { sum };
                    *value = (unit * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                let alpha = rgba[3] as u32;
                let premultiply = |c: u8| ((c as u32 * alpha + 127) / 255) as u8;
                if let Some(px) = PremultipliedColorU8::from_rgba(premultiply(rgba[0]), premultiply(rgba[1]),
                    premultiply(rgba[2]), rgba[3]) {
                    pixels[y * width as usize + x] = px;
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(fractal_noise: bool) -> Turbulence {
        Turbulence { base_frequency: (0.05, 0.05), octaves: 2, seed: 0.0, fractal_noise, stitch_tile: None }
    }

    #[test]
    fn filter_turbulence_is_deterministic_and_varies() {
        let a = noise(false).render(32, 32, Transform::identity(), [0, 0, 32, 32]).unwrap();
        let b = noise(false).render(32, 32, Transform::identity(), [0, 0, 32, 32]).unwrap();
        assert_eq!(a.data(), b.data());
        let distinct: std::collections::HashSet<_> = a.pixels().iter().map(|px| px.red()).collect();
        assert!(distinct.len() > 8);
    }

    #[test]
    fn filter_turbulence_fractal_noise_centres_on_half() {
        // At lattice points the noise is zero: fractal noise gives 128,
        // turbulence 0.
        let lattice = Lattice::new(0);
        let fractal = noise(true);
        assert!(fractal.sample(&lattice, 0, (0.0, 0.0)).abs() < 1e-9);
        let out = fractal.render(1, 1, Transform::identity(), [0, 0, 1, 1]).unwrap();
        assert_eq!(out.pixels()[0].alpha(), 128);
    }

    #[test]
    fn filter_turbulence_respects_bounds() {
        let out = noise(true).render(8, 8, Transform::identity(), [2, 2, 4, 4]).unwrap();
        assert_eq!(out.pixels()[0].alpha(), 0);
        assert!(out.pixels()[2 * 8 + 2].alpha() > 0);
    }
}
