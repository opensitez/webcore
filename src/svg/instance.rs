//! SVG 2 §5.6.2 `<use>` element instances: the one rule for what an instance
//! element inherits, shared by the native painter
//! (`paint::apply_dom_computed_style`) and the animation sampler
//! (`types::animation_runtime`, per-instance keyframe effects), so the two
//! never disagree.

use crate::css::properties::PropertyId;
use crate::types::ComputedStyle;

/// Whether an instance element keeps its own value of the inherited property
/// `id`: only when the element declares it (its corresponding element's
/// cascade set it locally). Every other inherited value comes down the
/// instance tree from the `<use>`.
pub(crate) fn instance_owns(style: &ComputedStyle, id: PropertyId) -> bool {
    style.local_inherited_properties & crate::css::property_defs::inherited_property_mask(id) != 0
}

/// The computed style of an instance element: its corresponding element's
/// style with every inherited property it does not own
/// ([`instance_owns`]) taken from `instance_parent` (the `<use>`, or the
/// instance of the element's parent).
pub(crate) fn instance_style(corresponding: &ComputedStyle, instance_parent: &ComputedStyle) -> ComputedStyle {
    let mut style = corresponding.clone();
    for &id in crate::css::property_defs::INHERITED_IDS {
        if !instance_owns(corresponding, id) {
            crate::css::inherit::copy_property_from_style(&mut style, instance_parent,
                crate::css::property_defs::get(id).name);
        }
    }
    style.local_inherited_properties = corresponding.local_inherited_properties;
    style
}

/// A fingerprint of the inherited values of an instance style (their
/// serialized computed values), for sharing equal instances.
pub(crate) fn inherited_fingerprint(style: &ComputedStyle) -> u64 {
    use std::hash::{Hash, Hasher};
    let values = crate::types::animation_helpers::extract_keyframe_style_for(style, |name|
        crate::css::property_defs::inherited_property_mask(crate::css::properties::resolve(name)) != 0);
    let mut entries: Vec<_> = values.iter().collect();
    entries.sort_unstable();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut hash);
    hash.finish()
}

// ---------------------------------------------------------------------------
// SVG 2 §5.6.2 use-element shadow trees.
//
// Each `<use>` gets a detached clone of its referenced subtree (tag,
// namespaces, attributes, text, the `svg_tree_path` the painter maps native
// nodes by, and the corresponding node ids). The clone is styled by the
// shared cascade (`css::apply_cascade_vp_hover_target_url_with_active`) as
// its own tree: selectors see only the instance's ancestors and siblings
// (the instance root has no parent element, and it is not `:root`), and the
// root inherits from the `<use>`'s computed style. The painter paints the
// instance with these styles (`svg::paint::paint_use`).
//
// Hover matching uses the corresponding IDs in each scope of the visual
// pointer path. Event retargeting keeps the separate virtual element IDs.

use std::collections::HashMap;
use std::sync::Arc;

use crate::types::WebCore;

/// One boundary crossed to reach the hit shape, from the real outer host
/// toward the innermost referenced root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SvgUseStep {
    pub(crate) host: u32,
    pub(crate) root: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SvgUseHit {
    pub(crate) steps: Vec<SvgUseStep>,
    pub(crate) leaf: u32,
}

/// Read-only event identity in the SVG use-element shadow tree (SVG 2
/// §5.5.5). A shadow root has no corresponding element or DOM parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SvgUseEventHandle {
    pub(crate) id: u32,
    pub(crate) corresponding: Option<u32>,
    pub(crate) scope_host: u32,
    pub(crate) outer_host: u32,
    pub(crate) parent: Option<u32>,
    pub(crate) root: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EventNodeKey {
    ShadowRoot { host: u32, reference: u32 },
    Element { parent: u32, source: u32 },
}

/// Styles may be shared by equal references. DOM event identities are
/// instead keyed by the scoped parent and corresponding source.
#[derive(Default)]
pub(crate) struct SvgUseEventNodes {
    by_key: HashMap<EventNodeKey, u32>,
    by_id: HashMap<u32, (EventNodeKey, SvgUseEventHandle)>,
    hover_path: Option<Vec<SvgUseEventHandle>>,
    press_path: Option<Vec<SvgUseEventHandle>>,
}

impl SvgUseEventNodes {
    fn intern(&mut self, key: EventNodeKey, outer_host: u32, scope_host: u32, root: u32)
        -> SvgUseEventHandle {
        if let Some(id) = self.by_key.get(&key) { return self.by_id[id].1; }
        let id = crate::dom::arena::next_shadow_node_id();
        let (corresponding, parent, root) = match key {
            EventNodeKey::ShadowRoot { .. } => (None, None, id),
            EventNodeKey::Element { parent, source } => (Some(source), Some(parent), root),
        };
        let handle = SvgUseEventHandle { id, corresponding, scope_host, outer_host, parent, root };
        self.by_key.insert(key, id);
        self.by_id.insert(id, (key, handle));
        handle
    }

    /// Validate the current corresponding tree and each reference boundary,
    /// including when an earlier listener has mutated the source document.
    fn live_handle(&self, document: &crate::types::Document, id: u32) -> Option<SvgUseEventHandle> {
        let (_, result) = self.by_id.get(&id)?;
        let mut current = id;
        loop {
            match self.by_id.get(&current)?.0 {
                EventNodeKey::Element { parent, source } => {
                    let attached = match self.by_id.get(&parent)?.0 {
                        EventNodeKey::ShadowRoot { reference, .. } => source == reference,
                        EventNodeKey::Element { source: parent_source, .. } =>
                            document.parent_element(source) == Some(parent_source),
                    };
                    if !attached { return None; }
                    current = parent;
                }
                EventNodeKey::ShadowRoot { host, reference } => {
                    let source = if host == result.outer_host { host }
                        else { self.by_id.get(&host)?.1.corresponding? };
                    if document.svg_hit_use_target(source) != Some(reference) { return None; }
                    if host == result.outer_host {
                        return document.is_connected(host).then_some(*result);
                    }
                    current = host;
                }
            }
        }
    }
}

impl crate::types::Document {
    /// Resolve a painted hit into its root-first shadow dispatch suffix.
    /// The corresponding element ancestry stops at each referenced root.
    pub(crate) fn resolve_svg_use_event_path(&mut self, hit: &SvgUseHit) -> Option<Vec<SvgUseEventHandle>> {
        let outer_host = hit.steps.first()?.host;
        if !self.is_connected(outer_host) { return None; }
        let mut segments = Vec::with_capacity(hit.steps.len());
        for (index, step) in hit.steps.iter().enumerate() {
            if !self.tag_name(step.host).is_some_and(|tag| tag.eq_ignore_ascii_case("use"))
                || self.svg_hit_use_target(step.host) != Some(step.root)
            {
                return None;
            }
            let mut source = hit.steps.get(index + 1).map_or(hit.leaf, |inner| inner.host);
            let mut ancestors = vec![source];
            while source != step.root {
                source = self.parent_element(source)?;
                ancestors.push(source);
            }
            segments.push((step.root, ancestors));
        }

        let nodes = self.use_instance_cache.event_nodes.get_or_insert_with(Default::default);
        let mut path = Vec::new();
        let mut host = outer_host;
        for (reference, ancestors) in segments {
            let root = nodes.intern(EventNodeKey::ShadowRoot { host, reference }, outer_host, host, 0);
            path.push(root);
            let mut parent = root.id;
            for source in ancestors.into_iter().rev() {
                let node = nodes.intern(EventNodeKey::Element { parent, source }, outer_host, host, root.id);
                parent = node.id;
                path.push(node);
            }
            host = parent;
        }
        Some(path)
    }

    #[inline]
    pub(crate) fn svg_use_event_handle(&self, id: u32) -> Option<SvgUseEventHandle> {
        if !crate::dom::arena::is_shadow_node_id(id) { return None; }
        self.use_instance_cache.event_nodes.as_deref()?.live_handle(self, id)
    }

    /// Retire handles when a reference changes or a node leaves its source
    /// tree. If the same source is later reinserted, it gets a new instance.
    pub(crate) fn prune_svg_use_event_handles(&mut self) {
        let Some(mut nodes) = self.use_instance_cache.event_nodes.take() else { return; };
        let removed: Vec<_> = nodes.by_id.keys().copied()
            .filter(|id| nodes.live_handle(self, *id).is_none()).collect();
        for id in removed {
            if let Some((key, _)) = nodes.by_id.remove(&id) { nodes.by_key.remove(&key); }
        }
        self.use_instance_cache.event_nodes = Some(nodes);
    }

    pub(crate) fn svg_use_hover_path(&self) -> &[SvgUseEventHandle] {
        let Some(nodes) = self.use_instance_cache.event_nodes.as_deref() else { return &[] };
        let Some(path) = nodes.hover_path.as_deref() else { return &[] };
        let Some(leaf) = path.last() else { return &[] };
        if leaf.outer_host == self.hovered_box && nodes.live_handle(self, leaf.id).is_some() {
            path
        } else {
            &[]
        }
    }

    pub(crate) fn take_svg_use_hover_path(&mut self) -> Option<Vec<SvgUseEventHandle>> {
        self.use_instance_cache.event_nodes.as_mut()?.hover_path.take()
    }

    pub(crate) fn set_svg_use_hover_path(&mut self, path: Option<Vec<SvgUseEventHandle>>) {
        if let Some(nodes) = self.use_instance_cache.event_nodes.as_mut() { nodes.hover_path = path; }
    }

    pub(crate) fn take_svg_use_press_path(&mut self) -> Option<Vec<SvgUseEventHandle>> {
        self.use_instance_cache.event_nodes.as_mut()?.press_path.take()
    }

    pub(crate) fn set_svg_use_press_path(&mut self, path: Option<Vec<SvgUseEventHandle>>) {
        if let Some(nodes) = self.use_instance_cache.event_nodes.as_mut() { nodes.press_path = path; }
    }
}

/// A styled use-element shadow tree: the computed style of every node of
/// the instance, in the referenced subtree's preorder (`clone_structure`),
/// by corresponding node id. A `<use>` inside it carries its own tree in
/// its style (`RareStyle::use_instance`). Styles only (no `WebCore`), so it
/// can ride in a `ComputedStyle`; the painter rebuilds the node view from
/// the referenced subtree ([`instance_view`]).
pub(crate) struct InstanceTree {
    pub(crate) styles: Vec<(u32, Arc<crate::types::ComputedStyle>)>,
    /// The cache key it was built for (hashed into the raster cache key).
    pub(crate) key: u64,
}

/// What an SVG `<use>` carries during paint (`RareStyle::use_instance`,
/// set and restored with the scoped animation overrides): this frame's
/// animation samples of its instance elements, by corresponding element id
/// (each sampled against the instance's own underlying style), and its
/// styled shadow tree.
#[derive(Clone, Default)]
pub struct UseInstancePaint {
    pub(crate) samples: Option<Arc<Vec<(u32, Vec<(String, String)>)>>>,
    pub(crate) tree: Option<Arc<InstanceTree>>,
}

impl InstanceTree {
    /// The instance style of the element whose corresponding node is `id`.
    pub(crate) fn style_of(&self, id: u32) -> Option<&crate::types::ComputedStyle> {
        self.styles.iter().find(|(node, _)| *node == id).map(|(_, style)| style.as_ref())
    }
}

impl UseInstancePaint {
    pub(crate) fn tree_key(&self) -> u64 { self.tree.as_ref().map_or(0, |tree| tree.key) }
}

impl PartialEq for UseInstancePaint {
    fn eq(&self, other: &Self) -> bool {
        self.samples == other.samples && match (&self.tree, &other.tree) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl std::fmt::Debug for UseInstancePaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UseInstancePaint {{ samples: {:?}, tree: {:x} }}", self.samples, self.tree_key())
    }
}

/// The instance's node view for the painter: a clone of the referenced
/// subtree `original` carrying the instance styles of `tree`. `None` when
/// the subtree no longer has the shape the tree was built from.
pub(crate) fn instance_view(original: &WebCore, tree: &InstanceTree) -> Option<Box<WebCore>> {
    fn assign(node: &mut WebCore, styles: &mut std::slice::Iter<'_, (u32, Arc<crate::types::ComputedStyle>)>) -> bool {
        let Some((id, style)) = styles.next() else { return false; };
        if *id != node.node_id { return false; }
        node.style = style.clone();
        node.children.iter_mut().all(|child| assign(child, styles))
    }
    let mut root = Box::new(clone_structure(original));
    if root.namespaces.is_standalone_svg_root() {
        root.namespaces = crate::types::NamespaceMetadata::without_standalone_svg_root(&root.namespaces);
    }
    let mut styles = tree.styles.iter();
    (assign(&mut root, &mut styles) && styles.next().is_none()).then_some(root)
}

/// The inputs every instance tree of one pass shares.
pub(crate) struct InstanceEnv<'a> {
    pub(crate) stylesheet: &'a crate::css::Stylesheet,
    pub(crate) viewport: [f32; 2],
    pub(crate) root_font_px: f32,
    pub(crate) base_url: &'a str,
}

impl InstanceEnv<'_> {
    fn hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (self.stylesheet.generation, self.viewport[0].to_bits(), self.viewport[1].to_bits(),
            self.root_font_px.to_bits(), self.base_url).hash(&mut hash);
        hash.finish()
    }
}

/// One cached tree, with what confirms a key hit: the `<use>` style it was
/// built under (exactness is checked on the inherited groups, or on the
/// whole style when the tree reads a non-inherited value of the `<use>`).
struct BuiltTree {
    parent: Arc<crate::types::ComputedStyle>,
    /// [`inherited_projection`] of `parent`.
    projection: Arc<crate::types::ComputedStyle>,
    tree: Arc<InstanceTree>,
}

impl BuiltTree {
    /// Whether this tree is also the tree of a `<use>` styled `parent`
    /// (whose [`inherited_projection`] is `projection`): every inherited
    /// value must be equal. An instance root that takes a non-inherited
    /// property through an explicit `inherit`
    /// (`RareStyle::inherits_reset_property`) reads that value of the
    /// `<use>` too, so only an equal `<use>` style shares that tree.
    fn serves(&self, parent: &Arc<crate::types::ComputedStyle>, projection: &Arc<crate::types::ComputedStyle>) -> bool {
        if Arc::ptr_eq(&self.parent, parent) { return true; }
        // Projections are interned per key (`trees`), so equal ones are
        // usually one `Arc`.
        if !Arc::ptr_eq(&self.projection, projection) && *self.projection != **projection { return false; }
        let reads_reset = self.tree.styles.first().is_some_and(|(_, root)| root.rare().inherits_reset_property);
        !reads_reset || *self.parent == **parent
    }
}

/// The values of `style` an instance root inherits: every inherited
/// property ([`INHERITED_IDS`](crate::css::property_defs::INHERITED_IDS),
/// the same copy [`instance_style`] makes) and the custom properties, over
/// initial values elsewhere. Two `<use>`s with equal projections give their
/// instances equal inherited values (the fingerprint key alone misses
/// properties it does not serialize, such as `paint-order` or `marker`).
fn inherited_projection(style: &crate::types::ComputedStyle) -> crate::types::ComputedStyle {
    let mut projection = crate::types::ComputedStyle::default();
    for &id in crate::css::property_defs::INHERITED_IDS {
        crate::css::inherit::copy_property_from_style(&mut projection, style, crate::css::property_defs::get(id).name);
    }
    projection.custom_props = style.custom_props.clone();
    projection
}

/// Per-document use-element shadow trees (`UseInstanceCache::trees`).
/// A tree is shared by every `<use>` whose
/// referenced subtree (structure, attributes, text, and every subtree it
/// references in turn), document style sheet generation, viewport and
/// inherited style are equal.
#[derive(Default)]
pub(crate) struct InstanceTrees {
    by_use: HashMap<u32, Arc<InstanceTree>>,
    /// Per `<use>`: the style its key was computed from (held, so the
    /// pointer comparison cannot see a reused address), the content hash,
    /// the key and the style's [`inherited_projection`].
    use_keys: HashMap<u32, UseKey>,
    built: HashMap<u64, Vec<BuiltTree>>,
    #[cfg(test)]
    pub(crate) cascades: usize,
}

struct UseKey {
    style: Arc<crate::types::ComputedStyle>,
    content: u64,
    key: u64,
    projection: Arc<crate::types::ComputedStyle>,
}

/// The id-addressable elements of one outermost `<svg>`, and its `<use>`s.
struct SvgScope<'a> {
    ids: HashMap<&'a str, &'a WebCore>,
    uses: Vec<&'a WebCore>,
}

fn use_href(node: &WebCore) -> Option<&str> {
    node.attributes.get("href").or_else(|| node.attributes.get("xlink:href")).map(|href| href.trim())
}

/// The element a same-document `<use>` references in `scope`.
fn use_target<'a>(scope: &HashMap<&'a str, &'a WebCore>, node: &WebCore) -> Option<&'a WebCore> {
    let id = use_href(node)?.strip_prefix('#')?;
    let target = scope.get(id).copied().or_else(|| scope.get(&*crate::svg::paint::decode_fragment(id)).copied())?;
    // Text content children have no instance (`paint_use`).
    (!matches!(target.tag.as_str(), "tspan" | "textPath")).then_some(target)
}

fn collect_scopes<'a>(node: &'a WebCore, scopes: &mut Vec<SvgScope<'a>>, inside: bool) {
    let starts = !inside && node.svg_tree_path.is_some();
    if starts { scopes.push(SvgScope { ids: HashMap::new(), uses: Vec::new() }); }
    let inside = inside || starts;
    if inside {
        let scope = scopes.last_mut().expect("an svg scope is open");
        if let Some(id) = node.attributes.get("id") { scope.ids.entry(id.as_str()).or_insert(node); }
        if node.tag == "use" && use_href(node).is_some_and(|href| href.starts_with('#')) { scope.uses.push(node); }
    }
    for child in &node.children { collect_scopes(child, scopes, inside); }
}

/// A hash of a referenced subtree's content and of every subtree its
/// `<use>`s reference in turn (cycles stop).
fn content_hash(node: &WebCore, scope: &HashMap<&str, &WebCore>, stack: &mut Vec<u32>,
    hash: &mut std::collections::hash_map::DefaultHasher)
{
    use std::hash::Hash;
    (node.node_id, &node.tag, &node.text, node.children.len()).hash(hash);
    for (name, value) in node.attributes.iter() { (name, value).hash(hash); }
    if node.tag == "use" && !stack.contains(&node.node_id) && stack.len() < 32
        && let Some(target) = use_target(scope, node)
    {
        stack.push(node.node_id);
        content_hash(target, scope, stack, hash);
        stack.pop();
    }
    for child in &node.children { content_hash(child, scope, stack, hash); }
}

/// The unstyled clone of a referenced subtree.
fn clone_structure(node: &WebCore) -> WebCore {
    let mut clone = WebCore::new(node.tag.clone());
    clone.node_id = node.node_id;
    clone.namespaces = node.namespaces.clone();
    clone.attributes = node.attributes.clone();
    clone.text = node.text.clone();
    clone.svg_tree_path = node.svg_tree_path.clone();
    clone.children = node.children.iter().filter(|child| !child.is_pseudo_element()).map(clone_structure).collect();
    clone
}

/// Styles a clone of `target` as the shadow tree of a `<use>` whose style
/// is `parent`, then the trees of the `<use>`s inside it (their own
/// shadow trees, inheriting from their instance styles).
fn build_tree(target: &WebCore, parent: &crate::types::ComputedStyle, scope: &HashMap<&str, &WebCore>,
    env: &InstanceEnv<'_>, stack: &mut Vec<u32>, key: u64,
    hover: &[SvgUseEventHandle]) -> InstanceTree
{
    let mut root = clone_structure(target);
    // The instance root is not the document element (SVG 2 §5.6.2: it has
    // no parent, but `:root` does not match it).
    if root.namespaces.is_standalone_svg_root() {
        root.namespaces = crate::types::NamespaceMetadata::without_standalone_svg_root(&root.namespaces);
    }
    let scope_end = hover.iter().position(|entry| entry.corresponding.is_none())
        .unwrap_or(hover.len());
    let (local_hover, nested_hover) = hover.split_at(scope_end);
    let hover_chain = local_hover.iter().filter_map(|entry| entry.corresponding).collect();
    let hovered_child = local_hover.last().and_then(|entry| entry.corresponding)
        .zip(nested_hover.get(1..));
    crate::css::apply_cascade_vp_hover_target_url_with_active(&mut root, env.stylesheet, Some(parent),
        env.root_font_px, env.viewport[0], env.viewport[1], 0, false, &hover_chain,
        0, env.base_url, 0);
    let mut styles = Vec::new();
    collect_styles(&mut root, scope, env, stack, &mut styles, hovered_child);
    InstanceTree { styles, key }
}

/// The instance styles in preorder; each `<use>` inside the instance gets
/// its own shadow tree, inheriting from its instance style.
fn collect_styles(node: &mut WebCore, scope: &HashMap<&str, &WebCore>, env: &InstanceEnv<'_>, stack: &mut Vec<u32>,
    styles: &mut Vec<(u32, Arc<crate::types::ComputedStyle>)>,
    hovered_child: Option<(u32, &[SvgUseEventHandle])>)
{
    if node.tag == "use" && !stack.contains(&node.node_id) && stack.len() < 32
        && let Some(target) = use_target(scope, node)
        && !contains_node(target, node.node_id)
    {
        stack.push(node.node_id);
        let hover = hovered_child.filter(|(host, _)| *host == node.node_id)
            .map_or(&[][..], |(_, hover)| hover);
        let tree = build_tree(target, &node.style, scope, env, stack, 0, hover);
        stack.pop();
        Arc::make_mut(&mut node.style).rare_mut().use_instance =
            Some(Arc::new(UseInstancePaint { samples: None, tree: Some(Arc::new(tree)) }));
    }
    styles.push((node.node_id, node.style.clone()));
    for child in &mut node.children { collect_styles(child, scope, env, stack, styles, hovered_child); }
}

impl InstanceTrees {
    /// The shadow tree the last [`Self::trees`] built for `<use>` `id`.
    pub(crate) fn tree_for(&self, id: u32) -> Option<&Arc<InstanceTree>> { self.by_use.get(&id) }

    /// The shadow trees of the document's same-document `<use>` elements,
    /// by `<use>` node id. One walk of the tree per call (each display list
    /// build); a `<use>` whose style `Arc`, referenced content and
    /// environment are unchanged keeps its key without a fingerprint, and
    /// an equal key with equal inheritance keeps its tree without a cascade.
    pub(crate) fn trees(&mut self, root: &WebCore, env: &InstanceEnv<'_>,
        active_hover: &[SvgUseEventHandle]) -> &HashMap<u32, Arc<InstanceTree>> {
        let env_hash = env.hash();
        let mut scopes = Vec::new();
        collect_scopes(root, &mut scopes, false);
        let mut by_use = HashMap::new();
        let mut use_keys = HashMap::new();
        let mut built: HashMap<u64, Vec<BuiltTree>> = HashMap::new();
        for scope in &scopes {
            let mut content: HashMap<u32, u64> = HashMap::new();
            for &use_node in &scope.uses {
                let Some(target) = use_target(&scope.ids, use_node) else { continue; };
                // An instance inside its own referenced subtree is a cycle.
                if contains_node(target, use_node.node_id) { continue; }
                let content = *content.entry(target.node_id).or_insert_with(|| {
                    use std::hash::{Hash, Hasher};
                    let mut hash = std::collections::hash_map::DefaultHasher::new();
                    env_hash.hash(&mut hash);
                    content_hash(target, &scope.ids, &mut vec![use_node.node_id], &mut hash);
                    hash.finish()
                });
                let hover = if active_hover.first().is_some_and(|entry| entry.outer_host == use_node.node_id) {
                    &active_hover[1..]
                } else {
                    &[]
                };
                let content = hover.last().map_or(content, |leaf| {
                    use std::hash::{Hash, Hasher};
                    let mut hash = std::collections::hash_map::DefaultHasher::new();
                    (content, leaf.id).hash(&mut hash);
                    hash.finish()
                });
                let (key, projection) = match self.use_keys.get(&use_node.node_id) {
                    Some(known) if Arc::ptr_eq(&known.style, &use_node.style) && known.content == content =>
                        (known.key, known.projection.clone()),
                    Some(known) if Arc::ptr_eq(&known.style, &use_node.style) => {
                        use std::hash::{Hash, Hasher};
                        let mut hash = std::collections::hash_map::DefaultHasher::new();
                        (content, inherited_fingerprint(&use_node.style)).hash(&mut hash);
                        (hash.finish(), known.projection.clone())
                    }
                    _ => {
                        use std::hash::{Hash, Hasher};
                        let mut hash = std::collections::hash_map::DefaultHasher::new();
                        (content, inherited_fingerprint(&use_node.style)).hash(&mut hash);
                        let key = hash.finish();
                        let projection = inherited_projection(&use_node.style);
                        // Intern: an equal projection already under this key
                        // lets later builds confirm sharing by pointer.
                        let known = built.get(&key).into_iter().chain(self.built.get(&key)).flatten()
                            .find(|entry| *entry.projection == projection).map(|entry| entry.projection.clone());
                        (key, known.unwrap_or_else(|| Arc::new(projection)))
                    }
                };
                use_keys.insert(use_node.node_id, UseKey { style: use_node.style.clone(), content, key,
                    projection: projection.clone() });
                let reuse = |bucket: Option<&Vec<BuiltTree>>| bucket.and_then(|bucket| bucket.iter()
                    .find(|entry| entry.serves(&use_node.style, &projection)).map(|entry| entry.tree.clone()));
                let tree = match reuse(built.get(&key)).or_else(|| reuse(self.built.get(&key))) {
                    Some(tree) => tree,
                    None => {
                        #[cfg(test)]
                        { self.cascades += 1; }
                        Arc::new(build_tree(target, &use_node.style, &scope.ids, env,
                            &mut vec![use_node.node_id], key, hover))
                    }
                };
                let bucket = built.entry(key).or_default();
                if !bucket.iter().any(|entry| Arc::ptr_eq(&entry.tree, &tree)) {
                    bucket.push(BuiltTree { parent: use_node.style.clone(), projection: projection.clone(),
                        tree: tree.clone() });
                }
                by_use.insert(use_node.node_id, tree);
            }
        }
        self.by_use = by_use;
        self.use_keys = use_keys;
        self.built = built;
        &self.by_use
    }
}

fn contains_node(node: &WebCore, id: u32) -> bool {
    node.node_id == id || node.children.iter().any(|child| contains_node(child, id))
}
