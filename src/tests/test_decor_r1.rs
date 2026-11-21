//! decor r1 (2026-11-20): css-text-decor / css-fonts leftovers of the text
//! decoration row and the vertical highlights row.

use crate::css::apply_property;
use crate::css::font_adjust::font_size_adjust_factor;
use crate::types::ComputedStyle;

/// css-fonts-5 §3.3 with css-values-4 `ic`: a first available font without
/// U+6C34 measures `ic` as 1em, so `font-size-adjust: ic-width 1.5` makes
/// the text 1.5 times larger (WPT `font-size-adjust-011`). Before, the
/// missing metric left the size unadjusted.
#[test]
fn ic_width_adjust_of_a_font_without_the_water_ideograph_uses_one_em() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut style = ComputedStyle::default();
    style.font.font_family = "Rune Cache Fixture".into();
    let ratios = crate::layout::inline_layout::font_relative_ratios(&mut fonts, &style);
    assert!(ratios.ic.is_none() && ratios.cap.is_some(), "the Roboto Latin fixture has no 水");
    for (value, expected) in [("ic-width 1.0", 1.0), ("ic-width 1.5", 1.5), ("ic-height 0.75", 0.75)] {
        apply_property(&mut style, "font-size-adjust", value);
        let factor = font_size_adjust_factor(Some(&mut fonts), &style);
        assert!((factor - expected).abs() < 1e-6, "{value}: {factor}");
    }
    // No face at all: nothing to measure, so nothing is adjusted.
    let mut empty = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), Default::default());
    apply_property(&mut style, "font-size-adjust", "ic-width 1.5");
    assert_eq!(font_size_adjust_factor(Some(&mut empty), &style), 1.0);
}

/// css-fonts-4 §7.2 order (default < `@font-face` < `font-variant` <
/// letter-spacing < `font-feature-settings`) for optional ligatures: a
/// non-zero `letter-spacing` turns `dlig`/`hlig` off as it does
/// `liga`/`clig`, even under `font-variant-ligatures:
/// discretionary-ligatures`, while `font-feature-settings` still wins (WPT
/// `font-feature-resolution-002`). Zero letter-spacing changes nothing.
#[test]
fn letter_spacing_turns_discretionary_ligatures_off_below_feature_settings() {
    let value = |style: &mut ComputedStyle, tag: &[u8; 4]| {
        style.prepare_shaping_font_features();
        style.shaping_font_features().and_then(|features| features.features.iter()
            .find(|feature| feature.tag.as_bytes() == tag).map(|feature| feature.value))
    };
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "font-variant-ligatures", "discretionary-ligatures historical-ligatures");
    assert_eq!(value(&mut style, b"dlig"), Some(1));
    apply_property(&mut style, "letter-spacing", "0em");
    assert_eq!(value(&mut style, b"dlig"), Some(1), "zero spacing keeps the variant");
    apply_property(&mut style, "letter-spacing", "0.1em");
    for tag in [b"dlig", b"hlig", b"liga", b"clig"] {
        assert_eq!(value(&mut style, tag), Some(0), "{}", String::from_utf8_lossy(tag));
    }
    apply_property(&mut style, "font-feature-settings", "'dlig' on");
    assert_eq!(value(&mut style, b"dlig"), Some(1), "font-feature-settings beats letter-spacing");
    assert_eq!(value(&mut style, b"hlig"), Some(0));
}

fn render_page(html: &str) -> tiny_skia::Pixmap {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 800.0);
    renderer.layout_engine().layout(&mut doc, 800.0);
    let mut pixels = tiny_skia::Pixmap::new(800, 300).unwrap();
    pixels.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixels, 1.0);
    pixels
}

fn differing_pixels(a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap) -> usize {
    a.data().chunks_exact(4).zip(b.data().chunks_exact(4))
        .filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > 48)).count()
}

fn ink(pixels: &tiny_skia::Pixmap) -> usize {
    pixels.data().chunks_exact(4).filter(|px| px[0] < 128 && px[1] < 128 && px[2] < 128).count()
}

/// css-writing-modes-4 §9.1 on outside markers (css-pseudo
/// `marker-text-combine-upright`): in a vertical list item, `::marker {
/// text-combine-upright: all }` sets the outside marker's text upright as
/// one 1em composition (compressed when wider) ending at the item's
/// inline-start edge, centred on the first line, like an inline-block of
/// combined text placed there. Before, the outside marker (painted by the
/// list-marker command, not the inline text path) stayed sideways.
#[test]
fn an_outside_marker_combines_upright_in_a_vertical_list_item() {
    let style = "<!doctype html><meta charset=utf-8><style>body{margin:8px;writing-mode:vertical-lr;font:16px/1.25 sans-serif}\
        ol,ul{display:flow-root;margin:0;padding:0 0 0 0;margin-top:60px}";
    let test = format!("{style} ::marker{{all:unset;white-space:pre;text-combine-upright:all}}</style>\
        <ol><li>outside decimal</li></ol><ol style='list-style-type:\"2. \"'><li>outside string</li></ol>");
    let reference = format!("{style} ol{{list-style-type:none}} ol span{{display:inline-block;margin-top:-50px;\
        height:50px;text-align:end;white-space:pre;text-combine-upright:all}}</style>\
        <ol><li><span>1. </span>outside decimal</li></ol><ol><li><span>2. </span>outside string</li></ol>");
    // Control: the same markers left sideways must differ from the
    // reference by far more than the bound, so the bound tells them apart.
    let sideways = render_page(&test.replace("text-combine-upright:all", "text-combine-upright:none"));
    let (test, reference) = (render_page(&test), render_page(&reference));
    assert!(ink(&test) > 200 && ink(&reference) > 200, "both sides paint text");
    let control = differing_pixels(&sideways, &reference);
    assert!(control > 100, "sideways markers must not match the combined reference: {control}");
    let diff = differing_pixels(&test, &reference);
    assert!(diff < 20, "combined outside markers match the combined inline-blocks: {diff} pixels differ");
}
