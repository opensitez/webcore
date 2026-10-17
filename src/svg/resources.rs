//! SVG-related external resource loading.

use crate::types::WebCore;

/// Post-cascade pass: load background and mask images referenced by CSS.
pub fn load_background_images(node: &mut WebCore, base_url: &str) {
    if !node.has_background_image(None) && !node.style.background_image_url.is_empty() {
        let url = node.style.background_image_url.clone();
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            crate::html::set_decoded_bg_image_on_node(node, decoded);
        }
    }
    let layers: Vec<(usize, String)> = node
        .style
        .rare()
        .additional_background_layers
        .iter()
        .enumerate()
        .filter_map(|(idx, layer)| {
            (!layer.image_url.is_empty()).then(|| (idx, layer.image_url.clone()))
        })
        .collect();
    for (layer_index, url) in layers {
        let loaded = node.has_background_image(Some(layer_index));
        if !loaded && let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            crate::html::set_decoded_bg_image_layer_on_node(node, layer_index, decoded);
        }
    }
    if node
        .mask_images
        .as_ref()
        .and_then(|images| images.has_for_source(0, node.style.mask_source_key(0)?).then_some(()))
        .is_none()
        && !node.style.rare().mask_image_url.is_empty()
        && (node.style.rare().mask_image_set_source.is_some()
            || crate::images::same_document_mask_fragment(&node.style.rare().mask_image_url, base_url).is_none())
    {
        let url = node.style.rare().mask_image_url.clone();
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            let _ = crate::html::set_decoded_mask_image_for_url_on_node(node, decoded, &url, base_url);
        }
    }
    for (index, source) in node
        .style
        .rare()
        .additional_mask_images
        .clone()
        .into_iter()
        .enumerate()
    {
        if source.url.is_empty()
            || (source.image_set_source.is_none()
                && crate::images::same_document_mask_fragment(&source.url, base_url).is_some())
            || node
                .mask_images
                .as_ref()
                .and_then(|images| {
                    images.has_for_source(index + 1, node.style.mask_source_key(index + 1)?).then_some(())
                })
                .is_some()
        {
            continue;
        }
        let url = source.url_for_dpr(1.0);
        if let Some(decoded) = crate::html::load_decoded_image_from_src(&url, base_url) {
            let _ = crate::html::set_decoded_mask_image_layer_for_url_on_node(
                node,
                index + 1,
                decoded,
                &url,
                base_url,
            );
        }
    }
    for child in &mut node.children {
        load_background_images(child, base_url);
    }
}
