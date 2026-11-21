//! Selectors-4 §17 specificity of `:nth-child(An+B of S)` and css-shadow-1
//! §3.3 `::slotted(<compound-selector>)` grammar and specificity. Values match
//! WPT `css/selectors/nth-child-of-specificity` and
//! `css/css-scoping/slotted-parsing.html`.

use crate::css::parser::parse_selector;

#[test]
fn nth_child_of_selector_specificity_adds_the_most_specific_argument() {
    for (source, specificity) in [
        (":nth-child(2n)", 10),
        (":nth-child(2n of .a)", 20),
        (":nth-child(2n of #a, .b)", 110),
        (":nth-last-child(1 of p.c)", 21),
        (":nth-child(odd of :not(#a))", 110),
        (":nth-child(1 of :where(#a))", 10),
        ("li:nth-child(even of li.done, #x li)", 112),
    ] {
        let selector = parse_selector(source);
        assert!(selector.valid, "{source}");
        assert_eq!(selector.specificity(), specificity, "{source}");
    }
    for invalid in [":nth-child(2n of)", ":nth-child(of .a)", ":nth-of-type(2n of .a)"] {
        assert!(!parse_selector(invalid).valid, "{invalid}");
    }
}

#[test]
fn slotted_takes_one_compound_selector() {
    for (source, specificity) in [
        ("::slotted(*)", 1),
        ("::slotted(div)", 2),
        ("::slotted(.a.b)", 21),
        ("::slotted([attr])", 11),
        ("::slotted(:not(#x))", 101),
        ("::slotted(:is(.a, #b))", 101),
    ] {
        let selector = parse_selector(source);
        assert!(selector.valid, "{source}");
        assert_eq!(selector.specificity(), specificity, "{source}");
    }
    for invalid in ["::slotted", "::slotted()", "::slotted(div p)", "::slotted(div > p)",
        "::slotted(div + p)", "::slotted(*):host", "::slotted(*):host(div)", "::slotted(*):first-child",
        "::slotted(div)::slotted(p)", "p::before:first-child", "p::before:nth-child(2)", "p::before:scope",
        "::part(x):first-child", "::part(x):host"]
    {
        assert!(!parse_selector(invalid).valid, "{invalid}");
    }
    for valid in ["::part(x):checked", "p::before:hover"] {
        assert!(parse_selector(valid).valid, "{valid}");
    }
}
