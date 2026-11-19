//! SVG conditional processing helpers.

use super::SvgNode;

/// Whether an element's conditional processing attributes evaluate to true
/// (SVG 2 §5.8.4). They apply to every element, not only `<switch>`
/// children: a false one is not rendered.
pub(crate) fn switch_accepts(node: &SvgNode) -> bool {
    required_features_match(node.attr_ascii_case_insensitive("requiredFeatures"))
        && required_extensions_match(node.attr_ascii_case_insensitive("requiredExtensions"))
        && system_language_matches(node.attr_ascii_case_insensitive("systemLanguage"))
}

/// `requiredExtensions` (SVG 2 §5.8.5): true when every listed URL names a
/// supported extension; an empty list is false. The one extension is
/// HTML in `<foreignObject>`, named by the XHTML namespace (SVG 2's
/// non-normative suggestion; Chrome accepts it, WPT
/// `requiredextensions-xhtml.tentative`).
fn required_extensions_match(value: Option<&str>) -> bool {
    let Some(value) = value else { return true; };
    let mut extensions = value.split_ascii_whitespace().peekable();
    extensions.peek().is_some()
        && extensions.all(|extension| extension == "http://www.w3.org/1999/xhtml")
}

fn required_features_match(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    let features: Vec<_> = value.split_ascii_whitespace().collect();
    if features.is_empty() {
        return true;
    }
    features.iter().all(|feature| {
        matches!(
            feature.rsplit('#').next().unwrap_or(feature),
            "SVG"
                | "CoreAttribute"
                | "Structure"
                | "BasicStructure"
                | "ContainerAttribute"
                | "ConditionalProcessing"
                | "Shape"
                | "BasicText"
                | "BasicPaintAttribute"
                | "OpacityAttribute"
                | "GraphicsAttribute"
                | "Gradient"
                | "Pattern"
                | "Clip"
                | "Mask"
                | "Filter"
                | "Marker"
        )
    })
}

fn system_language_matches(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return true;
    };
    // An empty `systemLanguage` evaluates to false (SVG 2 §5.8.5).
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    value
        .split(',')
        .map(str::trim)
        .any(|lang| lang.eq_ignore_ascii_case("en") || lang.to_ascii_lowercase().starts_with("en-"))
}
