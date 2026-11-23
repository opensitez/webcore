//! CSS replacement resources, independent of the element's native content.
use super::{CssContentValue, WebCore};
use crate::html::{AnimatedImage, DecodedImage};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentImageStatus { Pending, Ready, Failed }

#[derive(Clone, Debug)]
pub struct ContentImageState {
    pub descriptor: Arc<CssContentValue>,
    pub source: Arc<str>,
    pub status: ContentImageStatus,
    pub image_width: u32,
    pub image_height: u32,
    pub image_data: Option<Arc<Vec<u8>>>,
    pub image_data_width: u32,
    pub image_data_height: u32,
    pub svg_document: Option<Arc<crate::svg::SvgDocument>>,
    pub svg_viewbox_w: f32,
    pub svg_viewbox_h: f32,
    pub svg_animation_start_time: Option<Instant>,
    pub svg_animation_overrides: Arc<[(Vec<usize>, String, String)]>,
    pub animated_image: Option<Arc<AnimatedImage>>,
    pub animated_image_frame: usize,
    pub animated_image_last_tick: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentImageInput {
    descriptor: Arc<str>,
    source: Arc<str>,
    failed: bool,
    ratio_only: bool,
    dimensions: [u32; 2],
}

impl ContentImageState {
    fn pending(descriptor: Arc<CssContentValue>, source: Arc<str>) -> Self {
        let status = if source.is_empty() { ContentImageStatus::Failed } else { ContentImageStatus::Pending };
        Self { descriptor, source, status, image_width: 0, image_height: 0,
            image_data: None, image_data_width: 0, image_data_height: 0,
            svg_document: None, svg_viewbox_w: 0.0, svg_viewbox_h: 0.0,
            svg_animation_start_time: None, svg_animation_overrides: Arc::from([]),
            animated_image: None, animated_image_frame: 0, animated_image_last_tick: None }
    }

    pub fn has_pixels(&self) -> bool { self.image_data.is_some() || self.svg_document.is_some() }

    pub fn natural_dimensions(&self) -> (f32, f32) {
        let (width, height) = if self.svg_document.is_some() { (self.svg_viewbox_w, self.svg_viewbox_h) }
            else { (self.image_width as f32, self.image_height as f32) };
        // css-images-4 §5.1: an `image-set()` option's resolution divides
        // its natural dimensions (a 0.5x image is drawn at twice its size).
        let resolution = self.descriptor.image.as_ref().map_or(1.0, |image| image.resolution());
        if resolution == 1.0 { (width, height) } else { (width / resolution, height / resolution) }
    }

    pub(crate) fn input_key(&self) -> ContentImageInput {
        ContentImageInput {
            descriptor: self.descriptor.source.clone(), source: self.source.clone(),
            failed: self.status == ContentImageStatus::Failed,
            ratio_only: self.svg_document.as_deref().is_some_and(crate::svg::has_ratio_only),
            dimensions: [self.natural_dimensions().0.to_bits(), self.natural_dimensions().1.to_bits()],
        }
    }

    pub(crate) fn fail(&mut self) {
        self.status = ContentImageStatus::Failed;
        self.image_width = 0; self.image_height = 0;
        self.image_data = None; self.image_data_width = 0; self.image_data_height = 0;
        self.svg_document = None; self.svg_viewbox_w = 0.0; self.svg_viewbox_h = 0.0;
        self.svg_animation_start_time = None; self.svg_animation_overrides = Arc::from([]);
        self.animated_image = None; self.animated_image_frame = 0; self.animated_image_last_tick = None;
    }

    pub(crate) fn set_decoded(&mut self, decoded: DecodedImage) {
        self.fail();
        match decoded {
            DecodedImage::Raster(data, w, h) => {
                self.image_data = Some(data); self.image_data_width = w; self.image_data_height = h;
                self.image_width = w; self.image_height = h;
            }
            DecodedImage::Animated(image) => {
                self.image_data = image.frames.first().map(|frame| frame.pixels.clone());
                self.image_data_width = image.width; self.image_data_height = image.height;
                self.image_width = image.intrinsic_width; self.image_height = image.intrinsic_height;
                self.animated_image = Some(Arc::new(image));
                self.animated_image_last_tick = Some(Instant::now());
            }
            DecodedImage::Svg(markup, w, h) => {
                self.svg_document = crate::svg::parse_svg_document(&markup).ok().map(Arc::new);
                self.svg_viewbox_w = w; self.svg_viewbox_h = h;
                self.image_width = w.ceil() as u32; self.image_height = h.ceil() as u32;
            }
            DecodedImage::SvgDocument(document, w, h) => {
                self.svg_document = Some(document);
                self.svg_viewbox_w = w; self.svg_viewbox_h = h;
                self.image_width = w.ceil() as u32; self.image_height = h.ceil() as u32;
            }
        }
        if let Some(document) = self.svg_document.as_mut() {
            // A decoder's base may be the final response URL after redirects.
            // Supply only missing context; geometry clones keep the shared Arc.
            if !document.image_document || document.resource_base.is_none() {
                let document = Arc::make_mut(document);
                document.image_document = true;
                if document.resource_base.is_none() {
                    document.resource_base = Some(self.source.to_string());
                }
            }
        }
        if self.has_pixels() { self.status = ContentImageStatus::Ready; } else { self.fail(); }
    }

    pub(crate) fn sample_svg_animation(&mut self, now: Instant) -> (bool, bool) {
        let Some(document) = self.svg_document.as_deref() else { return (false, false); };
        if !crate::svg::animation::document_has_svg_animations(document) { return (false, false); }
        let start = *self.svg_animation_start_time.get_or_insert(now);
        let mut running = false;
        let sampled = crate::svg::animation::sample_svg_animation_overrides_with_controls(
            document, now.saturating_duration_since(start).as_secs_f32(), &[], &mut running);
        let changed = self.svg_animation_overrides.as_ref() != sampled.as_slice();
        if changed { self.svg_animation_overrides = sampled.into(); }
        (running, changed)
    }
}

pub(crate) fn checked_content_image(node: &WebCore) -> Option<Arc<CssContentValue>> {
    if node.node_id == 0 || node.generated_content_image || node.counter_symbol_image
        || node.tag.starts_with('#') {
        return None;
    }
    if node.tag.starts_with("::") {
        // `::before`/`::after` whose content is one gradient are replaced by
        // it, sized by the pseudo's box (Chrome 154: `display:block;
        // width:50px;height:20px` paints 50×20). Their content lives in the
        // template; URL images stay generated children.
        if !matches!(node.tag.as_str(), "::before" | "::after") { return None; }
        let [crate::types::GeneratedContentPart::Gradient(source)] = node.style.rare().content_template.as_slice()
            else { return None; };
        return crate::css::content_value_for_source(source)
            .filter(|value| value.image.as_ref().is_some_and(|image| image.gradient));
    }
    crate::css::content_image_value_for_style(&node.style)
}

/// Per-poll render reachability. Physical copies are tracked independently so
/// hidden source nodes can install resources without contributing damage.
pub(crate) struct RenderedResourceParticipation {
    flags: Vec<(usize, u8)>,
    duplicate_ids: Vec<u32>,
    #[cfg(test)]
    work: [usize; 3], // physical visits, address records, nonzero ID records
}

impl RenderedResourceParticipation {
    pub(crate) fn collect(root: &WebCore) -> Self {
        let mut result = Self { flags: Vec::new(), duplicate_ids: Vec::new(),
            #[cfg(test)]
            work: [0; 3],
        };
        let mut pending = vec![(root, true)];
        while let Some((node, ancestors_rendered)) = pending.pop() {
            #[cfg(test)]
            { result.work[0] += 1; result.work[2] += usize::from(node.node_id != 0); }
            if node.node_id != 0 { result.duplicate_ids.push(node.node_id); }
            let rendered = ancestors_rendered && node.used_display() != super::Display::None;
            let css_replaced = rendered && node.has_css_replacement_image();
            if rendered && node.style.text.visibility {
                let identity = node as *const WebCore as usize;
                result.flags.push((identity, if css_replaced { 1 } else { 3 }));
                #[cfg(test)]
                { result.work[1] += 1; }
            }
            let children_rendered = rendered && !css_replaced;
            if let Some(shadow) = &node.shadow_root {
                pending.extend(shadow.children.iter().map(|child| (child, children_rendered)));
            }
            pending.extend(node.children.iter().map(|child|
                (child, children_rendered && node.shadow_root.is_none())));
        }
        result.flags.sort_unstable_by_key(|entry| entry.0);
        result.duplicate_ids.sort_unstable();
        // Keep only repeated identities; anonymous nodes never participate in
        // identity routing. Compact in place without another allocation.
        let mut read = 0;
        let mut write = 0;
        while read < result.duplicate_ids.len() {
            let start = read;
            let id = result.duplicate_ids[read];
            read += 1;
            while read < result.duplicate_ids.len() && result.duplicate_ids[read] == id {
                read += 1;
            }
            if read - start > 1 {
                result.duplicate_ids[write] = id;
                write += 1;
            }
        }
        result.duplicate_ids.truncate(write);
        result
    }

    pub(crate) fn contains(&self, node: &WebCore, native: bool) -> bool {
        let identity = node as *const WebCore as usize;
        let required = if native { 2 } else { 1 };
        self.flags.binary_search_by_key(&identity, |entry| entry.0)
            .is_ok_and(|index| self.flags[index].1 & required != 0)
    }

    pub(crate) fn has_multiple_copies(&self, id: u32) -> bool {
        self.duplicate_ids.binary_search(&id).is_ok()
    }

    #[cfg(test)]
    pub(crate) fn test_work_counts(&self) -> [usize; 3] { self.work }
}

#[cfg(test)]
mod participation_flags_tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct Reference {
        rendered: HashSet<usize>, native: HashSet<usize>, copies: HashMap<u32, usize>,
        work: [usize; 3],
    }

    impl Reference {
        fn collect(root: &WebCore) -> Self {
            let mut result = Self { rendered: HashSet::new(), native: HashSet::new(),
                copies: HashMap::new(), work: [0; 3] };
            let mut pending = vec![(root, true)];
            while let Some((node, ancestors_rendered)) = pending.pop() {
                result.work[0] += 1;
                if node.node_id != 0 {
                    *result.copies.entry(node.node_id).or_default() += 1;
                    result.work[2] += 1;
                }
                let rendered = ancestors_rendered && node.used_display() != crate::types::Display::None;
                let css_replaced = rendered && node.has_css_replacement_image();
                if rendered && node.style.text.visibility {
                    let identity = node as *const WebCore as usize;
                    result.rendered.insert(identity); result.work[1] += 1;
                    if !css_replaced { result.native.insert(identity); result.work[1] += 1; }
                }
                let children_rendered = rendered && !css_replaced;
                if let Some(shadow) = &node.shadow_root {
                    pending.extend(shadow.children.iter().map(|child| (child, children_rendered)));
                }
                pending.extend(node.children.iter().map(|child|
                    (child, children_rendered && node.shadow_root.is_none())));
            }
            result
        }
    }

    // Reference variant retaining hashed ID counts for container comparisons.
    struct Sorted {
        flags: Vec<(usize, u8)>, copies: HashMap<u32, usize>, work: [usize; 3],
    }

    impl Sorted {
        fn collect(root: &WebCore) -> Self {
            let mut result = Self { flags: Vec::new(), copies: HashMap::new(), work: [0; 3] };
            let mut pending = vec![(root, true)];
            while let Some((node, ancestors_rendered)) = pending.pop() {
                result.work[0] += 1;
                if node.node_id != 0 {
                    *result.copies.entry(node.node_id).or_default() += 1;
                    result.work[2] += 1;
                }
                let rendered = ancestors_rendered && node.used_display() != crate::types::Display::None;
                let css_replaced = rendered && node.has_css_replacement_image();
                if rendered && node.style.text.visibility {
                    result.flags.push((node as *const WebCore as usize, if css_replaced { 1 } else { 3 }));
                    result.work[1] += 1;
                }
                let children_rendered = rendered && !css_replaced;
                if let Some(shadow) = &node.shadow_root {
                    pending.extend(shadow.children.iter().map(|child| (child, children_rendered)));
                }
                pending.extend(node.children.iter().map(|child|
                    (child, children_rendered && node.shadow_root.is_none())));
            }
            result.flags.sort_unstable_by_key(|entry| entry.0);
            result
        }

        fn contains(&self, node: &WebCore, native: bool) -> bool {
            let address = node as *const WebCore as usize;
            let required = if native { 2 } else { 1 };
            self.flags.binary_search_by_key(&address, |entry| entry.0)
                .is_ok_and(|index| self.flags[index].1 & required != 0)
        }
    }

    fn assert_exact(root: &WebCore) -> ([usize; 3], [usize; 3]) {
        let old = Reference::collect(root);
        let new = RenderedResourceParticipation::collect(root);
        let sorted = Sorted::collect(root);
        let mut duplicate_ids: Vec<u32> = old.copies.iter()
            .filter_map(|(&id, &count)| (count > 1).then_some(id)).collect();
        duplicate_ids.sort_unstable();
        assert_eq!(new.duplicate_ids, duplicate_ids);
        assert_eq!(sorted.copies, old.copies);
        assert_eq!(sorted.work, new.work);
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            let address = node as *const WebCore as usize;
            assert_eq!(sorted.contains(node, false), old.rendered.contains(&address));
            assert_eq!(sorted.contains(node, true), old.native.contains(&address));
            assert_eq!(new.contains(node, false), old.rendered.contains(&address), "rendered id={} tag={}", node.node_id, node.tag);
            assert_eq!(new.contains(node, true), old.native.contains(&address), "native id={} tag={}", node.node_id, node.tag);
            assert_eq!(new.has_multiple_copies(node.node_id), old.copies.get(&node.node_id).is_some_and(|n| *n > 1));
            if let Some(shadow) = &node.shadow_root { pending.extend(&shadow.children); }
            pending.extend(&node.children);
        }
        assert_eq!(new.has_multiple_copies(u32::MAX), old.copies.get(&u32::MAX).is_some_and(|n| *n > 1));
        assert_eq!(new.work[0], old.work[0]);
        assert_eq!(new.work[2], old.work[2]);
        assert_eq!(new.work[1], old.rendered.len());
        assert_eq!(old.work[1], old.rendered.len() + old.native.len());
        (old.work, new.work)
    }

    fn fixture(rows: usize, dense: bool) -> WebCore {
        let mut root = WebCore::new("main"); root.node_id = 1;
        for index in 0..rows {
            // Editorial branches, nested text/links, tables, sparse or dense images.
            let html = format!("<section><header><h2>Neutral article {index}</h2><a href='/local'>Section</a></header><p>Independent neutral text <em>with emphasis</em> and <span>inline details</span>.</p><table><tbody><tr><th>Metric</th><td>42</td><td><span>Units</span></td></tr><tr><td>Other</td><td>17</td><td>Value</td></tr></tbody></table>{}</section>",
                if dense || index % 37 == 0 { "<img src='memory:article'><video poster='memory:poster'></video>" } else { "" });
            let mut branch = crate::parse_html(&html).root;
            // Parser instances allocate overlapping IDs; assign fresh IDs below.
            if index % 13 == 0 { Arc::make_mut(&mut branch.style).box_.display = crate::types::Display::None; }
            root.children.push(branch);
        }
        fn ids(node: &mut WebCore, next: &mut u32) {
            node.node_id = *next; *next += 1;
            for child in &mut node.children { ids(child, next); }
        }
        ids(&mut root, &mut 1);
        root
    }

    #[test]
    fn participation_flags_exact_all_nodes_and_strict_insertions() {
        for dense in [false, true] {
            let root = fixture(128, dense);
            let (old, new) = assert_exact(&root);
            assert!(new[0] > 2048);
            assert!(old[1] > new[1]);
            assert_eq!(old[1], 2 * new[1]);
        }
    }

    #[test]
    fn participation_sorted_records_preserve_anonymous_extreme_hidden_and_duplicate_ids() {
        for hidden in [false, true] {
            let mut root = WebCore::new("main");
            for id in [0, 8, u32::MAX, 7, 8, 0, u32::MAX, 8] {
                let mut child = WebCore::new("img"); child.node_id = id;
                root.children.push(child);
            }
            if hidden { Arc::make_mut(&mut root.style).box_.display = crate::types::Display::None; }
            assert_exact(&root);
            let sample = RenderedResourceParticipation::collect(&root);
            assert_eq!(sample.duplicate_ids, [8, u32::MAX]);
            assert!(!sample.has_multiple_copies(0));
            assert!(!sample.has_multiple_copies(7));
            assert!(!sample.contains(&WebCore::new("absent"), false));
            assert!(sample.flags.windows(2).all(|pair| pair[0].0 < pair[1].0));
            assert_eq!(sample.flags.is_empty(), hidden);
        }
        let mut anonymous = WebCore::new("main");
        anonymous.children = vec![WebCore::new("img"), WebCore::new("img")];
        assert_exact(&anonymous);
        assert!(RenderedResourceParticipation::collect(&anonymous).duplicate_ids.is_empty());
    }

    #[test]
    fn participation_flags_replacement_shadow_light_zero_duplicate_and_mutation() {
        let mut root = crate::parse_html("<div id='host'><template shadowrootmode='open'><span></span></template></div>").root;
        fn host(node: &mut WebCore) -> Option<&mut WebCore> {
            if node.shadow_root.is_some() { return Some(node); }
            node.children.iter_mut().find_map(host)
        }
        let host = host(&mut root).expect("declarative shadow host");
        let mut source = WebCore::new("img"); source.node_id = 914;
        source.resolved_src = "memory:source".into();
        let mut projection = source.clone();
        projection.layout.border_rect = crate::types::Rect::new(-200.0, 9000.0, 0.0, 0.0);
        host.children = vec![source];
        host.shadow_root.as_mut().unwrap().children = vec![projection];
        let mut replacement = WebCore::new("div"); replacement.node_id = 915;
        crate::css::apply_property(Arc::make_mut(&mut replacement.style), "content", "url(memory:replacement)");
        assert!(replacement.has_css_replacement_image());
        replacement.children.push(WebCore::new("img")); // zero-ID anonymous physical copy
        root.children.push(replacement);
        let mut hidden = WebCore::new("div"); hidden.node_id = 916;
        Arc::make_mut(&mut hidden.style).text.visibility = false;
        let mut visible_child = WebCore::new("img"); visible_child.node_id = 914;
        Arc::make_mut(&mut visible_child.style).text.visibility = true;
        hidden.children.push(visible_child); root.children.push(hidden);
        assert_exact(&root);
        let participation = RenderedResourceParticipation::collect(&root);
        assert!(participation.has_multiple_copies(914));
        let replacement = &root.children[root.children.len() - 2];
        assert!(participation.contains(replacement, false));
        assert!(!participation.contains(replacement, true));
        assert!(!participation.contains(&replacement.children[0], false));
        Arc::make_mut(&mut root.children.last_mut().unwrap().style).box_.display = crate::types::Display::None;
        assert_exact(&root); // fresh decision after topology/style mutation, no retained cache
    }

    #[test]
    fn participation_flags_all_target_lanes_and_sources() {
        use crate::types::PendingImageTarget as Target;
        let mut root = WebCore::new("main");
        let targets = [Target::Element, Target::ElementFallback, Target::ContentImage,
            Target::SvgReference, Target::Background, Target::BackgroundLayer(0),
            Target::Mask, Target::MaskLayer(0)];
        for (index, target) in targets.iter().enumerate() {
            let mut node = WebCore::new("div"); node.node_id = index as u32 + 1;
            node.resolved_src = "memory:preferred".into();
            node.attributes.insert("src", "memory:fallback");
            match target {
                Target::ContentImage => {
                    crate::css::apply_property(Arc::make_mut(&mut node.style), "content", "url(memory:content)");
                    reconcile_content_image(&mut node, "https://neutral.test/");
                }
                Target::Background | Target::BackgroundLayer(_) => {
                    crate::css::apply_property(Arc::make_mut(&mut node.style), "background-image", "url(memory:first),url(memory:second)");
                }
                Target::Mask | Target::MaskLayer(_) => {
                    crate::css::apply_property(Arc::make_mut(&mut node.style), "mask-image", "url(memory:first),url(memory:second)");
                }
                Target::SvgReference => {
                    node.svg_document = Some(Box::new(crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg'><image href='memory:external'/></svg>").unwrap()));
                }
                _ => {}
            }
            root.children.push(node);
        }
        let mut generated = WebCore::new("img"); generated.node_id = 99;
        generated.generated_content_image = true; generated.attributes.insert("src", "memory:generated");
        root.children.push(generated);
        let mut counter = WebCore::new("img"); counter.node_id = 100;
        counter.counter_symbol_image = true; counter.resolved_src = "memory:counter".into();
        root.children.push(counter);
        assert_exact(&root);
        for node in &mut root.children {
            node.resolved_src = "memory:changed".into();
            node.attributes.insert("src", "memory:changed-fallback");
            Arc::make_mut(&mut node.style).text.visibility = false;
        }
        assert_exact(&root);
    }

    #[test]
    #[ignore = "manual release alternating collector benchmark; no timing threshold"]
    fn participation_flags_alternating_retained_dom_benchmark() {
        use std::hint::black_box;
        use std::time::{Duration, Instant};
        for dense in [false, true] {
            let root = fixture(700, dense);
            let (old_work, new_work) = assert_exact(&root);
            let mut old_time = Duration::ZERO;
            let mut new_time = Duration::ZERO;
            let mut sorted_time = Duration::ZERO;
            for round in 0..48 {
                let mut old = || {
                    let start = Instant::now();
                    let value = Reference::collect(black_box(&root));
                    black_box(&value);
                    old_time += start.elapsed();
                    drop(value);
                };
                let mut new = || {
                    let start = Instant::now();
                    let value = RenderedResourceParticipation::collect(black_box(&root));
                    black_box(&value);
                    new_time += start.elapsed();
                    drop(value);
                };
                let mut sorted = || {
                    let start = Instant::now();
                    let value = Sorted::collect(black_box(&root));
                    black_box(&value);
                    sorted_time += start.elapsed();
                    drop(value);
                };
                match round % 6 {
                    0 => { old(); new(); sorted(); }
                    1 => { new(); sorted(); old(); }
                    2 => { sorted(); old(); new(); }
                    3 => { sorted(); new(); old(); }
                    4 => { new(); old(); sorted(); }
                    _ => { old(); sorted(); new(); }
                }
            }
            // Separate lookup cost from construction. Identical queries include
            // nonmembers and both lanes; no collection or allocation is timed here.
            let old = Reference::collect(&root);
            let new = RenderedResourceParticipation::collect(&root);
            let sorted = Sorted::collect(&root);
            let absent = WebCore::new("absent");
            let mut queries = vec![&absent];
            let mut pending = vec![&root];
            while let Some(node) = pending.pop() {
                queries.push(node);
                if let Some(shadow) = &node.shadow_root { pending.extend(&shadow.children); }
                pending.extend(&node.children);
            }
            let mut lookup = [Duration::ZERO; 3];
            let mut sums = [0usize; 3];
            for round in 0..48 {
                let orders = [[0, 1, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0], [1, 0, 2], [0, 2, 1]];
                for which in orders[round % 6] {
                    let start = Instant::now();
                    let mut sum = 0;
                    for &node in black_box(&queries) {
                        for native in [false, true] {
                            sum += usize::from(match which {
                                0 => {
                                    let address = node as *const WebCore as usize;
                                    if native { old.native.contains(&address) } else { old.rendered.contains(&address) }
                                }
                                1 => new.contains(node, native),
                                _ => sorted.contains(node, native),
                            });
                        }
                    }
                    sums[which] += black_box(sum);
                    lookup[which] += start.elapsed();
                }
            }
            assert_eq!(sums[0], sums[1]); assert_eq!(sums[1], sums[2]);
            eprintln!("participation dense={dense} old_work={old_work:?} new_work={new_work:?} rounds=48 build_old={old_time:?} build_current={new_time:?} build_sorted_flags={sorted_time:?} lookup_old_current_sorted_flags={lookup:?} sorted_len={} sorted_capacity={} current_flags_capacity={} old_set_capacities={:?}", sorted.flags.len(), sorted.flags.capacity(), new.flags.capacity(), [old.rendered.capacity(), old.native.capacity()]);
        }
    }
}

pub(crate) fn rendered_native_resource_rect(root: &WebCore, id: u32, band: super::Rect) -> Option<super::Rect> {
    let mut extent = None;
    find_rendered_native_resource(root, id, |node| {
        let rect = native_resource_paint_rect(root, node);
        let in_band = rect.w > 0.0 && rect.h > 0.0 && rect.x < band.right() && rect.right() > band.x
            && rect.y < band.bottom() && rect.bottom() > band.y;
        extent = in_band.then_some(rect);
        in_band
    })?;
    extent
}

fn native_resource_paint_rect(root: &WebCore, node: &WebCore) -> super::Rect {
    let border = node.layout.border_rect;
    if node.tag != "video" || node.external_video_overlay || node.skips_contents() {
        return border;
    }
    let visible_x = node.style.box_.overflow_x == super::Overflow::Visible;
    let visible_y = node.style.box_.overflow_y == super::Overflow::Visible;
    if !visible_x && !visible_y { return border; }
    let root_font_px = crate::renderer::display_list_builder::root_font_size_px(root);
    let Some(picture) = crate::video::video_picture_rect(node, root_font_px) else { return border; };
    let (left, right) = if visible_x {
        (border.x.min(picture.x), border.right().max(picture.right()))
    } else {
        (border.x, border.right())
    };
    let (top, bottom) = if visible_y {
        (border.y.min(picture.y), border.bottom().max(picture.bottom()))
    } else {
        (border.y, border.bottom())
    };
    super::Rect::new(left, top, right - left, bottom - top)
}

pub(crate) fn native_resource_is_rendered(root: &WebCore, id: u32) -> bool {
    find_rendered_native_resource(root, id, |_| true).is_some()
}

fn find_rendered_native_resource(root: &WebCore, id: u32, mut accepts: impl FnMut(&WebCore) -> bool) -> Option<&WebCore> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.used_display() == super::Display::None { continue; }
        if node.node_id == id && node.style.text.visibility && !node.has_css_replacement_image()
            && accepts(node) { return Some(node); }
        pending.extend(node.rendered_children());
    }
    None
}

pub(crate) fn content_image_result_is_current(node: &WebCore, url: &str, base_url: &str) -> bool {
    let Some(descriptor) = checked_content_image(node) else { return false; };
    let image = descriptor.image.as_ref().unwrap();
    let raw = image.url.as_ref();
    !raw.is_empty() && !image.gradient && node.content_image.as_ref().is_some_and(|state|
        state.source.as_ref() == url && crate::html::resolve_url(raw, base_url) == url)
}

pub(crate) fn reconcile_content_image(node: &mut WebCore, base_url: &str) -> bool {
    let descriptor = checked_content_image(node);
    // A gradient is painted from the descriptor; there is nothing to fetch.
    let descriptor = descriptor.filter(|descriptor| !descriptor.image.as_ref().unwrap().gradient);
    let changed = if let Some(descriptor) = descriptor {
        let raw = descriptor.image.as_ref().unwrap().url.as_ref();
        let source: Arc<str> = if raw.is_empty() { "".into() } else { crate::html::resolve_url(raw, base_url).into() };
        if let Some(state) = node.content_image.as_mut().filter(|state| state.source == source) {
            let changed = state.descriptor.source != descriptor.source;
            state.descriptor = descriptor;
            changed
        } else {
            node.content_image = Some(Box::new(ContentImageState::pending(descriptor, source)));
            true
        }
    } else { node.content_image.take().is_some() };
    if changed { crate::css::cascade::mark_layout_subtree_dirty(node); node.layout.paint_dirty = true; }
    changed
}

pub(crate) fn reconcile_content_images(node: &mut WebCore, base_url: &str) -> Vec<u32> {
    fn walk(node: &mut WebCore, base: &str, changed: &mut Vec<u32>) {
        if reconcile_content_image(node, base) { changed.push(node.node_id); }
        for child in &mut node.children { walk(child, base, changed); }
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children { walk(child, base, changed); }
        }
        if node.children.iter().any(|child| child.layout.layout_dirty || child.has_dirty_layout_descendant)
            || node.shadow_root.as_ref().is_some_and(|shadow| shadow.children.iter().any(|child|
                child.layout.layout_dirty || child.has_dirty_layout_descendant)) { node.has_dirty_layout_descendant = true; }
    }
    let mut changed = Vec::new(); walk(node, base_url, &mut changed); changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Document, PendingImageResult, PendingImageTarget};

    fn content(node: &mut WebCore, source: &str) {
        crate::css::apply_property(Arc::make_mut(&mut node.style), "content", source);
    }

    #[test]
    fn content_image_lane_source_changes_preserve_native_svg_and_authored_content() {
        let mut node = WebCore::new("svg");
        let native = crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='7' height='9'><rect width='7' height='9'/></svg>").unwrap();
        node.svg_document = Some(Box::new(native.clone())); node.resolved_src = "native.svg".into();
        node.text = "authored".into(); node.children.push(WebCore::new("path"));
        let pixels = Arc::new(vec![255; 8]); node.image_data = Some(pixels.clone());
        content(&mut node, "url(first.svg)");
        assert!(reconcile_content_image(&mut node, "https://example.test/assets/"));
        let replacement = Arc::new(crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'/>").unwrap());
        node.content_image.as_mut().unwrap().set_decoded(DecodedImage::SvgDocument(replacement, 20.0, 10.0));
        let clone = node.clone();
        assert!(Arc::ptr_eq(node.content_image.as_ref().unwrap().svg_document.as_ref().unwrap(),
            clone.content_image.as_ref().unwrap().svg_document.as_ref().unwrap()));
        assert!(!reconcile_content_image(&mut node, "https://example.test/assets/"));
        content(&mut node, "url(second.svg)"); reconcile_content_image(&mut node, "https://example.test/assets/");
        assert_eq!(node.content_image.as_ref().unwrap().status, ContentImageStatus::Pending);
        assert!(!node.content_image.as_ref().unwrap().has_pixels());
        content(&mut node, "normal"); assert!(reconcile_content_image(&mut node, "https://example.test/assets/"));
        assert!(node.content_image.is_none()); assert_eq!(node.svg_document.as_deref(), Some(&native));
        assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        assert_eq!(node.resolved_src, "native.svg"); assert_eq!(node.text, "authored"); assert_eq!(node.children[0].tag, "path");
    }

    #[test]
    fn content_image_lane_svg_preserves_authoritative_redirect_base_and_arc_identity() {
        let mut node = WebCore::new("div");
        content(&mut node, "url(requested.svg)"); reconcile_content_image(&mut node, "https://example.test/");
        let mut document = crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'/>").unwrap();
        document.image_document = true;
        document.resource_base = Some("https://cdn.example.test/final/art.svg".into());
        let document = Arc::new(document);
        node.content_image.as_mut().unwrap().set_decoded(DecodedImage::SvgDocument(document.clone(), 20.0, 10.0));
        let image = node.content_image.as_ref().unwrap();
        let installed = image.svg_document.as_ref().unwrap();
        assert!(Arc::ptr_eq(installed, &document));
        assert_eq!(installed.resource_base.as_deref(), Some("https://cdn.example.test/final/art.svg"));
        assert_eq!(image.source.as_ref(), "https://example.test/requested.svg");
        assert!(content_image_result_is_current(&node, "https://example.test/requested.svg", "https://example.test/"));
        assert!(!content_image_result_is_current(&node, "https://cdn.example.test/final/art.svg", "https://example.test/"));
    }

    #[test]
    fn content_image_lane_checked_provenance_and_empty_source_have_no_native_fallback() {
        let mut node = WebCore::new("div");
        content(&mut node, "url(old.svg)"); reconcile_content_image(&mut node, "https://example.test/");
        Arc::make_mut(&mut node.style).rare_mut().content = "url(new.svg)".into();
        assert!(!content_image_result_is_current(&node, "https://example.test/old.svg", "https://example.test/"));
        reconcile_content_image(&mut node, "https://example.test/");
        assert_eq!(node.content_image.as_ref().unwrap().source.as_ref(), "https://example.test/new.svg");
        content(&mut node, "url('')"); reconcile_content_image(&mut node, "https://example.test/");
        let state = node.content_image.as_ref().unwrap();
        assert_eq!(state.status, ContentImageStatus::Failed); assert_eq!(state.natural_dimensions(), (0.0, 0.0));
        assert!(!content_image_result_is_current(&node, "https://example.test/", "https://example.test/"));
        node.generated_content_image = true;
        assert!(checked_content_image(&node).is_none());
        node.generated_content_image = false; node.node_id = 0;
        assert!(checked_content_image(&node).is_none(), "anonymous owners cannot gain a replacement lane");
        assert!(reconcile_content_image(&mut node, "https://example.test/"));
        assert!(node.content_image.is_none());
    }

    #[test]
    fn content_image_lane_publication_rejects_stale_dimensions_pixels_and_failure() {
        let mut doc = Document::new(); doc.base_url = "https://example.test/".into();
        let mut node = WebCore::new("div"); node.node_id = 712;
        node.resolved_src = "native.png".into(); node.image_width = 7; node.image_height = 9;
        content(&mut node, "url(old.png)"); reconcile_content_image(&mut node, &doc.base_url);
        content(&mut node, "url(new.png)"); reconcile_content_image(&mut node, &doc.base_url);
        node.layout.layout_dirty = false; node.layout.intrinsic_dirty = false;
        doc.root.children.push(node);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        let send_dimensions = |url: &str, width, height| tx.send(PendingImageResult::Dimensions {
            node_id: 712, path: vec![0], target: PendingImageTarget::ContentImage,
            url: url.into(), width, height }).unwrap();
        send_dimensions("https://example.test/old.png", 80, 60);
        tx.send(PendingImageResult::Loaded { node_id: 712, path: vec![0], target: PendingImageTarget::ContentImage,
            url: "https://example.test/old.png".into(), decoded: DecodedImage::Raster(Arc::new(vec![1; 4]), 1, 1) }).unwrap();
        tx.send(PendingImageResult::Failed { node_id: 712, path: vec![0], target: PendingImageTarget::ContentImage,
            url: "https://example.test/old.png".into(), error: "obsolete".into() }).unwrap();
        assert!(!doc.poll_pending_images_detailed().loaded_any);
        assert!(doc.image_load_errors.is_empty(), "obsolete failures are not current lane errors");
        assert_eq!(doc.root.children[0].content_image.as_ref().unwrap().status, ContentImageStatus::Pending);
        send_dimensions("https://example.test/new.png", 20, 10);
        let poll = doc.poll_pending_images_detailed(); assert!(poll.needs_relayout);
        assert!(doc.root.children[0].layout.intrinsic_dirty);
        let pixels = Arc::new(vec![127; 800]);
        tx.send(PendingImageResult::Loaded { node_id: 712, path: vec![0], target: PendingImageTarget::ContentImage,
            url: "https://example.test/new.png".into(), decoded: DecodedImage::Raster(pixels.clone(), 20, 10) }).unwrap();
        assert!(doc.poll_pending_images_detailed().loaded_any);
        let node = &doc.root.children[0]; let image = node.content_image.as_ref().unwrap();
        assert!(Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
        assert_eq!((node.image_width, node.image_height), (7, 9)); assert_eq!(node.resolved_src, "native.png");
        content(&mut doc.root.children[0], "none"); reconcile_content_image(&mut doc.root.children[0], "https://example.test/");
        tx.send(PendingImageResult::Loaded { node_id: 712, path: vec![0], target: PendingImageTarget::ContentImage,
            url: "https://example.test/new.png".into(), decoded: DecodedImage::Raster(pixels, 20, 10) }).unwrap();
        assert!(!doc.poll_pending_images_detailed().loaded_any); assert!(doc.root.children[0].content_image.is_none());
    }

    #[test]
    fn content_image_lane_animation_shares_frames_and_updates_only_lane_pixels() {
        let mut doc = Document::new();
        let mut node = WebCore::new("canvas");
        content(&mut node, "url(animation.gif)"); reconcile_content_image(&mut node, "https://example.test/");
        let native = Arc::new(vec![1; 4]); node.image_data = Some(native.clone());
        let first = Arc::new(vec![127; 4]); let second = Arc::new(vec![255; 4]);
        node.content_image.as_mut().unwrap().set_decoded(DecodedImage::Animated(AnimatedImage {
            intrinsic_width: 1, intrinsic_height: 1, width: 1, height: 1,
            frames: vec![crate::html::AnimatedImageFrame { pixels: first, duration_ms: 20 },
                crate::html::AnimatedImageFrame { pixels: second.clone(), duration_ms: 20 }],
            source_bytes: None, fully_decoded: true, pending_decode: None, _live: Default::default(),
        }));
        let now = Instant::now();
        node.content_image.as_mut().unwrap().animated_image_last_tick = Some(now);
        node.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 10.0, 10.0);
        node.layout.margin_rect = node.layout.border_rect;
        let clone = node.clone();
        assert!(Arc::ptr_eq(node.content_image.as_ref().unwrap().animated_image.as_ref().unwrap(),
            clone.content_image.as_ref().unwrap().animated_image.as_ref().unwrap()));
        doc.root.children.push(node);
        assert!(doc.has_visible_animated_images(0.0, 100.0));
        assert!(doc.tick_animated_images_in_viewport(now + std::time::Duration::from_millis(21), 0.0, 100.0));
        let node = &doc.root.children[0];
        assert!(Arc::ptr_eq(node.content_image.as_ref().unwrap().image_data.as_ref().unwrap(), &second));
        assert!(Arc::ptr_eq(node.image_data.as_ref().unwrap(), &native));
    }

    #[test]
    fn content_image_lane_svg_uses_shared_tick_pipeline_and_preserves_native_runtime() {
        let markup = "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'><rect width='4' height='4'><animate attributeName='x' from='0' to='20' dur='1s' repeatCount='indefinite'/></rect></svg>";
        for tag in ["img", "svg", "div"] {
            let mut node = WebCore::new(tag);
            let native = crate::svg::parse_svg_document("<svg xmlns='http://www.w3.org/2000/svg' width='7' height='9'/>").unwrap();
            node.svg_document = Some(Box::new(native.clone())); node.resolved_src = "native.svg".into();
            let now = Instant::now(); let native_start = now - std::time::Duration::from_secs(2);
            node.svg_animation_start_time = Some(native_start);
            node.svg_animation_overrides = vec![(Vec::new(), "fill".into(), "red".into())];
            let native_overrides = node.svg_animation_overrides.clone();
            content(&mut node, "url(animation.svg)"); reconcile_content_image(&mut node, "https://example.test/");
            node.content_image.as_mut().unwrap().set_decoded(DecodedImage::SvgDocument(
                Arc::new(crate::svg::parse_svg_document(markup).unwrap()), 20.0, 10.0));
            node.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 20.0, 10.0);
            let band = Some(crate::types::Rect::new(0.0, 0.0, 100.0, 100.0));
            let (running, visible, _) = crate::svg::animation::tick_svg_animations_in_band(&mut node, now, band);
            assert!(running && visible, "{tag}");
            let baseline = node.content_image.as_ref().unwrap().svg_animation_overrides.clone();
            let (running, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(500), band);
            assert!(running && visible && !damage.is_empty(), "{tag}");
            assert_ne!(node.content_image.as_ref().unwrap().svg_animation_overrides.as_ref(), baseline.as_ref());
            let (_, _, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(500), band);
            assert!(damage.is_empty(), "same timestamp must not sample a second frame");
            let (running, visible, damage) = crate::svg::animation::tick_svg_animations_in_band(
                &mut node, now + std::time::Duration::from_millis(750),
                Some(crate::types::Rect::new(100.0, 100.0, 10.0, 10.0)));
            assert!(running && !visible && damage.is_empty());
            assert_eq!(node.svg_document.as_deref(), Some(&native));
            assert_eq!(node.svg_animation_start_time, Some(native_start));
            assert_eq!(node.svg_animation_overrides, native_overrides);
            assert_eq!(node.resolved_src, "native.svg");
        }
    }

    #[test]
    fn content_image_lane_hidden_native_async_installs_without_damage_and_restores_latest() {
        let mut doc = Document::new(); doc.base_url = "https://example.test/".into();
        let mut owner = WebCore::new("img"); owner.node_id = 912;
        owner.resolved_src = "https://example.test/native.svg".into();
        content(&mut owner, "url(css.png)");
        crate::css::apply_property(Arc::make_mut(&mut owner.style), "width", "40px");
        crate::css::apply_property(Arc::make_mut(&mut owner.style), "height", "20px");
        reconcile_content_image(&mut owner, &doc.base_url);
        owner.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 40.0, 20.0);
        owner.layout.layout_dirty = false; owner.layout.intrinsic_dirty = false; owner.layout.paint_dirty = false;
        owner.has_dirty_layout_descendant = false;
        doc.root.children.push(owner);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(PendingImageResult::Dimensions { node_id: 912, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/native.svg".into(), width: 21, height: 11 }).unwrap();
        let poll = doc.poll_pending_images_detailed();
        assert!(!poll.loaded_any && !poll.needs_relayout && poll.paint_rects.is_empty());
        let markup = "<svg xmlns='http://www.w3.org/2000/svg' width='21' height='11'><rect width='5' height='5'><animate attributeName='x' from='0' to='10' dur='1s' repeatCount='indefinite'/></rect></svg>";
        tx.send(PendingImageResult::Loaded { node_id: 912, path: vec![0], target: PendingImageTarget::Element,
            url: "https://example.test/native.svg".into(), decoded: DecodedImage::SvgDocument(
                Arc::new(crate::svg::parse_svg_document(markup).unwrap()), 21.0, 11.0) }).unwrap();
        let poll = doc.poll_pending_images_detailed();
        assert!(!poll.loaded_any && !poll.needs_relayout && poll.paint_rects.is_empty());
        assert!(!doc.needs_animation_frame);
        let owner = &doc.root.children[0];
        assert!(owner.svg_document.is_some()); assert_eq!((owner.image_width, owner.image_height), (21, 11));
        assert!(!owner.layout.layout_dirty && !owner.layout.intrinsic_dirty && !owner.layout.paint_dirty);
        assert!(owner.current_content_image().is_some());
        content(&mut doc.root.children[0], "normal"); reconcile_content_image(&mut doc.root.children[0], "https://example.test/");
        assert!(doc.root.children[0].content_image.is_none());
        assert_eq!((doc.root.children[0].image_width, doc.root.children[0].image_height), (21, 11));
        let (running, visible, _) = crate::svg::animation::tick_svg_animations_in_band(&mut doc.root, Instant::now(), None);
        assert!(running && visible, "latest native SVG becomes active on restoration");
    }

    #[test]
    fn content_image_lane_hidden_styled_descendant_async_is_quiet_until_restoration() {
        let mut doc = Document::new(); doc.base_url = "https://example.test/".into();
        let mut owner = WebCore::new("div"); content(&mut owner, "url(css.png)");
        reconcile_content_image(&mut owner, &doc.base_url);
        let mut child = WebCore::new("img"); child.node_id = 913;
        child.resolved_src = "https://example.test/child.png".into();
        child.layout.border_rect = crate::types::Rect::new(80.0, 0.0, 40.0, 20.0);
        crate::css::apply_property(Arc::make_mut(&mut child.style), "position", "absolute");
        child.layout.layout_dirty = false; child.layout.intrinsic_dirty = false; child.layout.paint_dirty = false;
        owner.children.push(child);
        owner.layout.layout_dirty = false; owner.layout.intrinsic_dirty = false; owner.layout.paint_dirty = false;
        owner.has_dirty_layout_descendant = false;
        doc.root.children.push(owner);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(PendingImageResult::Dimensions { node_id: 913, path: vec![0, 0], target: PendingImageTarget::Element,
            url: "https://example.test/child.png".into(), width: 20, height: 10 }).unwrap();
        let pixels = Arc::new(vec![127; 800]);
        tx.send(PendingImageResult::Loaded { node_id: 913, path: vec![0, 0], target: PendingImageTarget::Element,
            url: "https://example.test/child.png".into(), decoded: DecodedImage::Raster(pixels.clone(), 20, 10) }).unwrap();
        let poll = doc.poll_pending_images_detailed();
        assert!(!poll.loaded_any && !poll.needs_relayout && poll.paint_rects.is_empty());
        assert!(!doc.needs_animation_frame);
        let child = &doc.root.children[0].children[0];
        assert!(Arc::ptr_eq(child.image_data.as_ref().unwrap(), &pixels));
        assert!(!child.layout.layout_dirty && !child.layout.intrinsic_dirty && !child.layout.paint_dirty);
        assert!(!native_resource_is_rendered(&doc.root, 913));
        content(&mut doc.root.children[0], "none"); reconcile_content_image(&mut doc.root.children[0], "https://example.test/");
        assert!(native_resource_is_rendered(&doc.root, 913));
        let child = &doc.root.children[0].children[0];
        assert!(Arc::ptr_eq(child.image_data.as_ref().unwrap(), &pixels));
        assert_eq!((child.image_width, child.image_height), (20, 10));
    }

    #[test]
    fn content_image_lane_publication_updates_visible_shadow_projection_and_hidden_source() {
        let parsed = crate::parse_html("<div id=host><template shadowrootmode=open><span></span></template></div>");
        let mut host = parsed.get_node(parsed.get_element_by_id("host").unwrap()).unwrap().clone();
        let mut source = WebCore::new("img"); source.node_id = 914;
        source.resolved_src = "https://example.test/source.png".into();
        source.layout.layout_dirty = false; source.layout.intrinsic_dirty = false;
        let mut projection = source.clone();
        projection.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 40.0, 20.0);
        host.children = vec![source];
        host.shadow_root.as_mut().unwrap().children = vec![projection];
        let mut doc = Document::new(); doc.root.children.push(host);
        let pixels = Arc::new(vec![127; 800]);
        let (tx, rx) = std::sync::mpsc::channel(); doc.pending_images = Some(rx);
        doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(PendingImageResult::Loaded { node_id: 914, path: vec![0, 0], target: PendingImageTarget::Element,
            url: "https://example.test/source.png".into(), decoded: DecodedImage::Raster(pixels.clone(), 20, 10) }).unwrap();
        let poll = doc.poll_pending_images_detailed(); assert!(poll.loaded_any && poll.needs_relayout);
        let source = &doc.root.children[0].children[0];
        let projection = &doc.root.children[0].shadow_root.as_ref().unwrap().children[0];
        assert!(Arc::ptr_eq(source.image_data.as_ref().unwrap(), &pixels));
        assert!(Arc::ptr_eq(projection.image_data.as_ref().unwrap(), &pixels));
        assert!(projection.layout.layout_dirty && projection.layout.intrinsic_dirty);
        assert!(native_resource_is_rendered(&doc.root, 914));
    }
}
