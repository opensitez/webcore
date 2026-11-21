//! Generated `::before`/`::after` text that stays owner text (not
//! materialized as a node) paints in the pseudo-element's own `color`, as a
//! materialized one does (Chrome 155: `p::before{content:'AB ';color:#c00}`
//! paints "AB " red, the paragraph text black).

#[test]
fn owner_text_pseudo_elements_paint_their_own_color() {
    let html = "<style>body{margin:0;font:16px sans-serif}p{margin:0}\
        p::before{content:'AB ';color:#c00}p::after{content:' YZ';color:#00c}\
        span::before{content:'Q';color:#0a0}</style><p>middle <span>x</span></p>";
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 40).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let data = pixmap.data();
    let columns = |test: &dyn Fn(&[u8]) -> bool| {
        let xs: Vec<usize> = (0..40 * 300).filter(|i| test(&data[i * 4..i * 4 + 4])).map(|i| i % 300).collect();
        xs.iter().min().copied().zip(xs.iter().max().copied())
    };
    let red = columns(&|p| p[0] > 150 && p[1] < 80 && p[2] < 80).expect("red ::before text");
    let blue = columns(&|p| p[2] > 150 && p[0] < 80 && p[1] < 80).expect("blue ::after text");
    let green = columns(&|p| p[1] > 120 && p[0] < 80 && p[2] < 80).expect("green span::before text");
    let black = columns(&|p| p[0] < 60 && p[1] < 60 && p[2] < 60).expect("black owner text");
    assert!(red.1 < black.0, "red {red:?} precedes the black text {black:?}");
    assert!(green.0 > black.0 && blue.0 > green.1, "green {green:?} blue {blue:?}");
}

/// css-pseudo-4 §3.2: when `::first-letter` takes its letter from a leading
/// `::before`, the rest of the generated text still paints in the
/// `::before` colour, and the element's own text in its own.
#[test]
fn first_letter_split_before_keeps_the_before_color_for_its_rest() {
    let html = "<style>body{margin:0;font:16px sans-serif}p{margin:0}\
        p::before{content:'ABCD ';color:#c00}p::first-letter{color:#0a0}</style><p>middle</p>";
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    let mut pixmap = tiny_skia::Pixmap::new(300, 40).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let data = pixmap.data();
    let columns = |test: &dyn Fn(&[u8]) -> bool| {
        let xs: Vec<usize> = (0..40 * 300).filter(|i| test(&data[i * 4..i * 4 + 4])).map(|i| i % 300).collect();
        xs.iter().min().copied().zip(xs.iter().max().copied())
    };
    let green = columns(&|p| p[1] > 120 && p[0] < 80 && p[2] < 80).expect("green first letter");
    let red = columns(&|p| p[0] > 150 && p[1] < 80 && p[2] < 80).expect("red rest of ::before");
    let black = columns(&|p| p[0] < 60 && p[1] < 60 && p[2] < 60).expect("black owner text");
    assert!(green.1 < red.0 + 2 && red.1 < black.0, "green {green:?} red {red:?} black {black:?}");
}
