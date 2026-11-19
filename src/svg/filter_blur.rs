//! Per-axis `feGaussianBlur` (Filter Effects 1 §feGaussianBlurElement):
//! `stdDeviation="sx sy"` blurs each axis on its own, and a zero on one axis
//! blurs only along the other. Equal deviations keep the shared isotropic
//! blur; this path runs the spec's three box passes along each axis.

use tiny_skia::Pixmap;

/// The spec's box size `d` for a deviation, or `None` for no blur.
fn box_size(std_dev: f32) -> Option<usize> {
    if !std_dev.is_finite() || std_dev <= 0.0 { return None; }
    let d = (std_dev * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor();
    (d >= 1.0 && d < 1.0e6).then_some(d as usize)
}

/// Blurs `pixmap` (premultiplied) with deviations in device pixels.
pub(super) fn blur_axes(pixmap: &mut Pixmap, std_x: f32, std_y: f32) {
    let (sx, sy) = (std_x.max(0.0), std_y.max(0.0));
    // A deviation whose box size `d` is 0 on both axes leaves every pixel
    // as it is (a Gaussian under ~0.27 device px moves less than 1/1000
    // into a neighbour); blurring anyway pulled transparency in at the
    // raster edge (WPT css-masking `mask-with-filter`, stdDeviation 0.001).
    if box_size(sx).is_none() && box_size(sy).is_none() { return; }
    if sx > 0.0 && (sx - sy).abs() < 1e-6 {
        crate::canvas::effects::blur_pixmap(pixmap, sx);
        return;
    }
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    if width == 0 || height == 0 { return; }
    for (d, horizontal) in [(box_size(sx), true), (box_size(sy), false)] {
        let Some(d) = d else { continue; };
        // Odd d: three centred boxes of d. Even d: two boxes of d, offset
        // half a pixel left then right, and one centred box of d + 1.
        let passes: [(usize, usize); 3] = if d % 2 == 1 {
            [(d / 2, d / 2); 3]
        } else {
            [(d / 2, d / 2 - 1), (d / 2 - 1, d / 2), (d / 2, d / 2)]
        };
        let data = pixmap.data_mut();
        let (lines, length, stride, step) = if horizontal { (height, width, width * 4, 4) }
            else { (width, height, 4, width * 4) };
        let mut line = vec![0u8; length * 4];
        let mut out = vec![0u8; length * 4];
        for index in 0..lines {
            let start = index * stride;
            for i in 0..length {
                line[i * 4..i * 4 + 4].copy_from_slice(&data[start + i * step..start + i * step + 4]);
            }
            for &(before, after) in &passes {
                box_pass(&line, &mut out, length, before, after);
                std::mem::swap(&mut line, &mut out);
            }
            for i in 0..length {
                data[start + i * step..start + i * step + 4].copy_from_slice(&line[i * 4..i * 4 + 4]);
            }
        }
    }
}

/// One box pass over a line: output `i` averages inputs `i - before ..= i + after`,
/// with transparent pixels beyond the ends.
fn box_pass(input: &[u8], output: &mut [u8], length: usize, before: usize, after: usize) {
    let size = (before + after + 1) as u32;
    let mut sums = [0u32; 4];
    let at = |i: isize, c: usize| if i >= 0 && (i as usize) < length { input[i as usize * 4 + c] as u32 } else { 0 };
    for j in -(before as isize)..=(after as isize) {
        for (c, sum) in sums.iter_mut().enumerate() { *sum += at(j, c); }
    }
    for i in 0..length {
        for c in 0..4 { output[i * 4 + c] = ((sums[c] + size / 2) / size).min(255) as u8; }
        let (enter, leave) = (i as isize + after as isize + 1, i as isize - before as isize);
        for (c, sum) in sums.iter_mut().enumerate() { *sum = *sum + at(enter, c) - at(leave, c); }
    }
    // Premultiplied channels cannot exceed alpha after averaging; rounding
    // each channel independently can, by one.
    for px in output[..length * 4].chunks_exact_mut(4) {
        let alpha = px[3];
        for c in &mut px[..3] { *c = (*c).min(alpha); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Pixmap {
        let mut pixmap = Pixmap::new(40, 40).unwrap();
        for y in 15..25 { for x in 15..25 {
            pixmap.pixels_mut()[y * 40 + x] = tiny_skia::PremultipliedColorU8::from_rgba(0, 128, 0, 255).unwrap();
        } }
        pixmap
    }

    #[test]
    fn filter_blur_zero_axis_blurs_only_the_other_axis() {
        let mut pixmap = square();
        blur_axes(&mut pixmap, 0.0, 3.0);
        // Columns outside the square stay transparent: no horizontal spread.
        assert_eq!(pixmap.pixels()[20 * 40 + 14].alpha(), 0);
        // Rows above the square receive blur.
        assert!(pixmap.pixels()[13 * 40 + 20].alpha() > 0);
        // The vertical centre stays nearly opaque.
        assert!(pixmap.pixels()[20 * 40 + 20].alpha() > 200);
    }

    #[test]
    fn filter_blur_both_axes_zero_is_identity() {
        let mut pixmap = square();
        let before = pixmap.data().to_vec();
        blur_axes(&mut pixmap, 0.0, 0.0);
        assert_eq!(pixmap.data(), &before[..]);
    }

    #[test]
    fn filter_blur_box_pass_preserves_total_coverage() {
        let mut pixmap = square();
        blur_axes(&mut pixmap, 2.0, 0.0);
        let row: u32 = (0..40).map(|x| pixmap.pixels()[20 * 40 + x].alpha() as u32).sum();
        assert!((row as i32 - 2550).abs() <= 12, "row coverage {row}");
        for px in pixmap.pixels() { assert!(px.green() <= px.alpha()); }
    }
}
