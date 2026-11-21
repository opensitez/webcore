//! css-syntax-3 error recovery in style sheets: bad strings/URLs, unbalanced
//! blocks, stray at-rules, `!important` variants, EOF and preprocessed input.
//! Expected values are Chrome 155's computed `width`/`height`/`color` for the
//! same sheet (`None` = `auto`/unset).

use crate::types::{Color, CssLength};

fn px(length: &CssLength) -> Option<f32> {
    match length { CssLength::Px(value) => Some(*value), _ => None }
}

/// `(name, sheet, width, height, green)`; `green`: Some(true) = green,
/// Some(false) = red, None = initial black.
const CASES: &[(&str, &str, Option<f32>, Option<f32>, Option<bool>)] = &[
    ("badurl", "#t{color:red;background:url(a b);width:11px}", Some(11.0), None, Some(false)),
    ("badurl2", "#t{background:url(a\"b);width:12px;color:green}", Some(12.0), None, Some(true)),
    ("badstr", "#t{content:\"abc\nwidth:13px;color:green}", None, None, Some(true)),
    ("badstr2", "#t{font-family:'abc\n;width:14px}", Some(14.0), None, None),
    ("brace", "#t{color:red;width:{15px};height:15px}", None, Some(15.0), Some(false)),
    ("paren", "#t{width:calc(1px + (2px);height:16px}#t{color:green}", None, None, None),
    ("bracket", "#t{width:[16px];height:17px}", None, Some(17.0), None),
    ("semibracket", "#t{width:1px[;height:18px];color:green}", None, None, Some(true)),
    ("bangimp", "#t{width:19px ! important;height:19px!IMPORTANT}", Some(19.0), Some(19.0), None),
    ("bangjunk", "#t{width:20px !important junk;height:20px}", None, Some(20.0), None),
    ("doubleimp", "#t{width:21px !important !important;height:21px}", None, Some(21.0), None),
    ("cdo", "<!-- #t{width:22px} -->", Some(22.0), None, None),
    ("cdoinside", "#t{width:<!--23px;height:23px}", None, Some(23.0), None),
    ("atinblock", "#t{@foo bar; width:24px}", Some(24.0), None, None),
    ("atblockinblock", "#t{@foo {x:y} width:25px; height:25px}", Some(25.0), Some(25.0), None),
    ("nested", "#t{color:green; .x{color:red} width:26px}", Some(26.0), None, Some(true)),
    ("colon2", "#t{width::27px;height:27px}", None, Some(27.0), None),
    ("noval", "#t{width:;height:28px}", None, Some(28.0), None),
    ("ident", "#t{width 29px;height:29px}", None, Some(29.0), None),
    ("eofblock", "#t{width:30px;height:30px", Some(30.0), Some(30.0), None),
    ("eofstr", "#t{width:31px;content:'x", Some(31.0), None, None),
    ("escnl", "#t{wid\\\nth:33px;height:33px}", None, Some(33.0), None),
    ("bsend", "#t{width:34px\\;height:34px}", None, None, None),
    ("hashsel", "#t{width:35px} #{color:red} #t{height:35px}", Some(35.0), Some(35.0), None),
    ("badsel", "#t{width:36px} #t[{color:red} #t{height:36px}", Some(36.0), None, None),
    ("badselbrace", "#t{width:37px} #t[}]{color:red} #t{height:37px}", Some(37.0), Some(37.0), None),
    ("numsel", "#t{width:38px} 1{color:red} #t{height:38px}", Some(38.0), Some(38.0), None),
    ("charset", "@charset \"utf-8\"; #t{width:39px}", Some(39.0), None, None),
    ("import_late", "#t{width:40px} @import 'x.css'; #t{height:40px}", Some(40.0), Some(40.0), None),
    ("unicode_range_like", "#t{width:41px; --x: u+0-7f; height:41px}", Some(41.0), Some(41.0), None),
    ("customempty", "#t{--a:;width:42px}", Some(42.0), None, None),
    ("custombang", "#t{--a:!important;width:43px}", Some(43.0), None, None),
    ("nul", "#t{width:44px;height:4\u{0}4px}", Some(44.0), None, None),
    ("ffsep", "#t{width:45px;\x0cheight:45px}", Some(45.0), Some(45.0), None),
    ("cr", "#t{width:46px;\rheight:46px}", Some(46.0), Some(46.0), None),
    ("sciunit", "#t{width:4.7e1px;height:47E0px}", Some(47.0), Some(47.0), None),
    ("plusdot", "#t{width:+.48e2px;height:-0px}", Some(48.0), Some(0.0), None),
    ("dimdash", "#t{width:49px-1px;height:49px}", None, Some(49.0), None),
    ("percentsp", "#t{width:50 %;height:50px}", None, Some(50.0), None),
    ("hexcolor", "#t{color:#12g;width:51px}", Some(51.0), None, None),
];

#[test]
fn stylesheet_error_recovery_matches_chrome() {
    let mut failures = Vec::new();
    for &(name, sheet, width, height, green) in CASES {
        let doc = crate::tests::harness::parse_and_layout(
            &format!("<!doctype html><style>{sheet}</style><div id=t>x</div>"), 800.0);
        let node = crate::tests::harness::find_box(&doc.root,
            &|node| node.attributes.get("id").is_some_and(|id| id == "t")).unwrap();
        let style = &node.style;
        let color = match style.text.color {
            c if c == Color::rgb(0, 128, 0) => Some(true),
            c if c == Color::rgb(255, 0, 0) => Some(false),
            _ => None,
        };
        let got = (px(&style.box_.width), px(&style.box_.height), color);
        if got != (width, height, green) {
            failures.push(format!("{name}: got {got:?}, Chrome {:?}", (width, height, green)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
