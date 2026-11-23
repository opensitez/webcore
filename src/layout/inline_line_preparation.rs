//! Pass-local preparation shared by auto layout and speculative line plans.

use super::*;
use super::balance_plan::{LinePlan, PlanEntry};
use super::line_step::*;
use crate::layout::preparation::{InlineVariantSource, MeasuredInlineVariant};
use std::collections::HashMap;

#[cfg(test)]
#[path = "inline_line_preparation_reuse_tests.rs"]
mod reuse_tests;

#[derive(Clone, Copy)]
pub(super) struct LineConfig<'a> {
    pub(super) continuations: Option<ClonePlanView<'a>>,
    pub(super) source_end: usize,
    pub(super) content_x: f32,
    pub(super) content_width: f32,
    pub(super) font_px: f32,
    pub(super) root_font_px: f32,
    pub(super) text_indent: f32,
    pub(super) is_rtl: bool,
    pub(super) allows_wrap: bool,
    pub(super) strut: (f32, f32),
    /// The strut's font ascent and descent (its content area), for the
    /// leading ruby annotations of a neighbouring line may overlap.
    pub(super) strut_content: (f32, f32),
    /// css-text-5 §3 `text-fit`, when the block scales its lines.
    pub(super) text_fit: Option<TextFitStep<'a>>,
}

pub(super) struct LinePreparation<'engine> {
    prepared: Vec<PreparedItem>,
    has_tabs: bool,
    sources: HashMap<usize, InlineVariantSource<'engine>>,
    variants: HashMap<(usize, u32), MeasuredInlineVariant>,
    pub(super) first_line_edge: Option<EdgeSubtree<'static>>,
}

impl<'engine> LinePreparation<'engine> {
    pub(super) fn new(engine: &LayoutEngine, root: &WebCore, items: &[InlineItem],
        font: f32, root_font: f32, width: f32, has_floats: bool) -> Self {
        let mut prepared = Vec::new();
        if has_floats {
            for (index, item) in items.iter().enumerate() {
                let entry = match &item.kind {
                    InlineItemKind::Float { path } => {
                        let Some(child) = resolve_path(root, path) else { continue; };
                        let font = child.style.font_size_px(font, root_font);
                        // In a vertical flow the slot is transposed; its area
                        // comes from the physical box (no image raster here).
                        let logical_shape = super::vertical::logical_float_shape_for(child);
                        let _image_shape = logical_shape.is_none()
                            .then(|| crate::layout::FloatImageShapeScope::enter(child));
                        let mut float = crate::layout::PreparedFloat::new(engine,
                            font, child.layout.border_rect.w + child.layout.resolved_margin_left
                                + child.layout.resolved_margin_right,
                            super::super::float_margin_box_height(child),
                            if child.style.box_.float == Float::Right { FloatSide::Right } else { FloatSide::Left },
                            &child.style.shape_outside,
                            engine.res_len_for_style(&child.style, &child.style.shape_margin, font, width, root_font),
                            super::super::float_shape_reference(&child.style, &child.layout, root_font));
                        if let Some(shape) = logical_shape { float.set_shape(shape); }
                        // CSS 2.1 §9.5.2: a cleared float among inline content
                        // goes below the floats it clears (WPT CSS2
                        // `floats-placement-008`).
                        float.set_clear(child.style.box_.clear);
                        // A float a column flow pushed down (`block::float_floor`).
                        if let Some(floor) = crate::layout::block::float_floor(child.node_id) { float.set_floor(floor); }
                        PreparedItem { float: Some(float), atomic: None }
                    }
                    InlineItemKind::Atomic { path, .. } => {
                        let Some(child) = resolve_path(root, path) else { continue; };
                        if child.used_display() != Display::Inline || !child.style.box_.width.is_auto()
                            || !has_in_flow_block_children(child) { continue; }
                        let measured_at = (!child.layout.layout_dirty
                            && child.layout.last_containing_width.is_finite())
                            .then_some(child.layout.last_containing_width);
                        PreparedItem { float: None, atomic: Some(AtomicPreparation {
                            measured_at, ..AtomicPreparation::default()
                        }) }
                    }
                    _ => continue,
                };
                prepared.resize_with(index + 1, PreparedItem::default);
                prepared[index] = entry;
            }
        }
        let has_tabs = items.iter().any(|item|
            matches!(item.kind, InlineItemKind::Text { tab_stop: Some(_), .. }));
        Self { prepared, has_tabs, sources: HashMap::new(), variants: HashMap::new(), first_line_edge: None }
    }

    pub(super) fn step(&self, engine: &LayoutEngine, root: &WebCore, items: &[InlineItem],
        config: LineConfig<'_>, state: &mut StepState, floats: Option<&mut FloatContext>,
        constraint: LineConstraint, scratch: &mut StepScratch, owners: &mut InlineOwnerMetricsCache,
    ) -> Result<StepOutcome, StepError> {
        let cancel = || engine.check_geometry_cancellation();
        let input = StepInputs { items, prepared: &self.prepared,
            continuations: config.continuations, source_end: config.source_end,
            content_x: config.content_x, content_width: config.content_width,
            estimated_line_height: config.strut.0 + config.strut.1, text_indent: config.text_indent,
            is_rtl: config.is_rtl, allows_wrap: config.allows_wrap,
            has_tabs: self.has_tabs, cancellation: Some(&cancel), text_fit: config.text_fit };
        let first_line_edge = if state.is_first_line { self.first_line_edge } else { None };
        next_line_step(&input, state, floats, constraint, scratch, &mut |request| {
            // css-text-5 §3: the root inline box's text scales too, and its
            // strut with it.
            let (factor, fixed) = request.text_fit;
            let (strut, strut_content) = if factor == 1.0 { (config.strut, config.strut_content) } else {
                let (ascent, descent, _) = text_fit_metrics(config.strut.0, config.strut.1,
                    config.strut.0 + config.strut.1, factor, fixed);
                ((ascent, descent), (config.strut_content.0 * factor, config.strut_content.1 * factor))
            };
            let (height, ascent, descent, ruby, edge_subtrees) = measure_metrics(engine, root,
                (request.start..request.end).map(|index| {
                    let metrics = request.metrics(index);
                    (&request.items[index], metrics.ascent, metrics.descent, metrics.height)
                }), strut.0, strut.1, strut_content, config.font_px, config.root_font_px, owners, factor,
                first_line_edge.map(|edge| edge.fitted(factor, fixed)));
            LineMetrics { height, ascent, descent, ruby, edge_subtrees }
        })
    }

    fn remember(&mut self, index: usize, available: f32, metrics: ItemMetrics) {
        let variants = &mut self.prepared[index].atomic.as_mut()
            .expect("prepared atomic request").variants;
        if let Some(known) = variants.iter_mut()
            .find(|variant| variant.available.to_bits() == available.to_bits()) {
            known.metrics = metrics;
        } else {
            variants.push(AtomicVariant { available, metrics });
        }
    }

    pub(super) fn prepare_live(&mut self, engine: &'engine LayoutEngine, root: &mut WebCore,
        items: &[InlineItem], index: usize, available: f32, config: LineConfig<'_>) {
        if self.prepare_private(engine, root, items, index, available, config).is_some() {
            return;
        }
        let InlineItemKind::Atomic { path, .. } = &items[index].kind else { unreachable!(); };
        let child = resolve_path_mut(root, path).expect("prepared atomic source");
        engine.layout_box(child, &Constraints::new(available, 0.0, 0.0,
            config.font_px, config.root_font_px));
        let height = child.layout.margin_rect.h;
        self.remember(index, available, ItemMetrics {
            advance: child.layout.border_rect.w + child.layout.resolved_margin_left
                + child.layout.resolved_margin_right,
            height, ascent: height, descent: 0.0,
        });
        self.prepared[index].atomic.as_mut().unwrap().live_width = Some(available);
    }

    fn prepare_private(&mut self, engine: &'engine LayoutEngine, root: &WebCore,
        items: &[InlineItem], index: usize, available: f32, config: LineConfig<'_>) -> Option<()> {
        if !self.sources.contains_key(&index) {
            let InlineItemKind::Atomic { path, .. } = &items[index].kind else { return None; };
            self.sources.insert(index, InlineVariantSource::capture(engine, resolve_path(root, path)?).ok()?);
        }
        let variant = self.sources.get_mut(&index)?.measure(engine, available,
            config.font_px, config.root_font_px).ok()?;
        self.remember(index, available, ItemMetrics { advance: variant.advance(),
            height: variant.height(), ascent: variant.ascent(), descent: variant.descent() });
        self.variants.insert((index, available.to_bits()), variant);
        Some(())
    }

    pub(super) fn plan(&mut self, engine: &'engine LayoutEngine, root: &WebCore,
        items: &[InlineItem], config: LineConfig<'_>, initial: StepState,
        initial_floats: Option<&FloatContext>, constraint: LineConstraint, max_lines: usize,
        owners: &mut InlineOwnerMetricsCache) -> Option<LinePlan> {
        self.plan_narrowed(engine, root, items, config, initial, initial_floats, constraint,
            max_lines, None, owners)
    }

    /// `plan`, with the plan's line `narrow.0` (0-based) laid out
    /// `narrow.1` narrower: the room a block ellipsis takes on the last line
    /// a line-clamp keeps (css-overflow-4 §5.3) while balancing chooses the
    /// kept lines' breaks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_narrowed(&mut self, engine: &'engine LayoutEngine, root: &WebCore,
        items: &[InlineItem], config: LineConfig<'_>, initial: StepState,
        initial_floats: Option<&FloatContext>, constraint: LineConstraint, max_lines: usize,
        narrow: Option<(usize, f32)>, owners: &mut InlineOwnerMetricsCache) -> Option<LinePlan> {
        let mut state = initial;
        let mut floats = initial_floats.cloned();
        let mut entries = Vec::new();
        let mut lines = 0;
        loop {
            engine.check_geometry_cancellation();
            let mut scratch = StepScratch::default();
            let mut config = config;
            if let Some((line, width)) = narrow && line == lines {
                config.content_width = (config.content_width - width).max(0.0);
            }
            let outcome = loop {
                match self.step(engine, root, items, config, &mut state,
                    floats.as_mut(), constraint, &mut scratch, owners) {
                    Ok(outcome) => break outcome,
                    Err(StepError::NeedsAtomicMeasurement { index, available }) => {
                        self.prepare_private(engine, root, items, index, available, config)?;
                    }
                    Err(StepError::InvalidInputs) => return None,
                }
            };
            let terminal = matches!(outcome, StepOutcome::End | StepOutcome::Block { .. });
            lines += usize::from(matches!(outcome, StepOutcome::Line(_)));
            entries.push(PlanEntry { outcome, scratch, state });
            let complete = state.item_index >= config.source_end || terminal;
            if complete || lines >= max_lines {
                return Some(LinePlan { entries, floats, source_end: config.source_end, complete });
            }
        }
    }

    pub(super) fn publish_plan(&mut self, root: &mut WebCore,
        items: &[InlineItem], plan: &mut LinePlan) -> bool {
        if !self.publish_selected(root, items, plan.entries.iter().map(|entry| &entry.scratch)) {
            return false;
        }
        for entry in &plan.entries {
            if let StepOutcome::Line(line) = &entry.outcome {
                self.release_consumed(line.start, line.end);
            }
            Self::publish_floats(root, items, &entry.scratch);
        }
        true
    }

    pub(super) fn publish_line(&mut self, root: &mut WebCore,
        items: &[InlineItem], scratch: &StepScratch) -> bool {
        self.publish_selected(root, items, std::iter::once(scratch))
    }

    fn publish_selected<'scratch>(&mut self, root: &mut WebCore, items: &[InlineItem],
        scratches: impl Iterator<Item = &'scratch StepScratch> + Clone) -> bool {
        for scratch in scratches.clone() {
            for &(index, width) in &scratch.atomic_uses {
                let Some(variant) = self.variants.get(&(index, width.to_bits())) else { continue; };
                let InlineItemKind::Atomic { path, .. } = &items[index].kind else { return false; };
                let Some(child) = resolve_path(root, path) else { return false; };
                if self.sources[&index].validate(child, variant).is_err() { return false; }
            }
        }
        for scratch in scratches {
            for &(index, width) in &scratch.atomic_uses {
                let Some(mut variant) = self.variants.remove(&(index, width.to_bits())) else { continue; };
                let InlineItemKind::Atomic { path, .. } = &items[index].kind else { unreachable!(); };
                let child = resolve_path_mut(root, path).expect("validated atomic source");
                if self.sources[&index].commit(child, &mut variant).is_err() { return false; }
                // An atomic item is consumed once. Release all rejected-width
                // geometry as soon as its selected measurement is published.
                self.sources.remove(&index);
                self.variants.retain(|&(owner, _), _| owner != index);
                self.prepared[index].atomic.as_mut().unwrap().variants.clear();
            }
        }
        true
    }

    pub(super) fn prune_private(&mut self, root: &WebCore, items: &[InlineItem]) {
        let invalid: Vec<_> = self.variants.iter().filter_map(|(&(index, _), variant)| {
            let live = match &items[index].kind {
                InlineItemKind::Atomic { path, .. } => resolve_path(root, path),
                _ => None,
            };
            (!live.is_some_and(|child| self.sources[&index].validate(child, variant).is_ok()))
                .then_some(index)
        }).collect();
        for index in invalid {
            self.sources.remove(&index);
            self.variants.retain(|&(owner, _), _| owner != index);
            self.prepared[index].atomic.as_mut().unwrap().variants.clear();
        }
    }

    pub(super) fn release_consumed(&mut self, start: usize, end: usize) {
        if self.sources.is_empty() { return; }
        // A chosen base measurement can consume an item without using any
        // speculative handle. Its rejected-width geometries must also retire.
        let consumed: Vec<_> = self.sources.keys().copied()
            .filter(|&index| index >= start && index < end).collect();
        for index in consumed {
            self.sources.remove(&index);
            self.variants.retain(|&(owner, _), _| owner != index);
            self.prepared[index].atomic.as_mut().unwrap().variants.clear();
        }
    }

    pub(super) fn publish_floats(root: &mut WebCore, items: &[InlineItem], scratch: &StepScratch) {
        for placed in &scratch.float_placements {
            let InlineItemKind::Float { path } = &items[placed.index].kind else { unreachable!(); };
            if let Some(child) = resolve_path_mut(root, path) {
                let dx = placed.margin_rect.x - child.layout.margin_rect.x;
                let dy = placed.margin_rect.y - child.layout.margin_rect.y;
                super::super::shift_rects(child, dx, dy);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_float_band_uses_computed_strut_not_a_font_size_multiplier() {
        let engine = LayoutEngine::new();
        let root = WebCore::new("div");
        let items: Vec<_> = (0..3).map(|_| InlineItem {
            kind: InlineItemKind::Atomic { path: Vec::new(), display: Display::InlineBlock },
            advance: 60.0, ascent: 16.0, descent: 4.0, height: 20.0,
            is_space: false, breakable: true, break_after: true, hang_at_line_end: false,
            inline_box_end: false, emergency_break: EmergencyBreak::None, edge_trim: Default::default(),
        }).collect();
        let preparation = LinePreparation::new(&engine, &root, &items, 16.0, 16.0, 180.0, true);
        let config = LineConfig { continuations: None, source_end: items.len(),
            content_x: 0.0, content_width: 180.0, font_px: 16.0, root_font_px: 16.0,
            text_indent: 0.0, is_rtl: false, allows_wrap: true, strut: (16.0, 4.0), strut_content: (16.0, 4.0), text_fit: None };
        for side in [FloatSide::Left, FloatSide::Right] {
            let mut floats = FloatContext { floats: vec![crate::layout::FloatItem {
                rect: Rect::new(if side == FloatSide::Left { 0.0 } else { 120.0 }, 19.5, 60.0, 20.0),
                side, clear: 39.5, shape: None, shape_margin: 0.0,
            }], origin_x: 0.0, origin_y: 0.0 };
            let mut state = StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true };
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = preparation.step(&engine, &root, &items, config,
                &mut state, Some(&mut floats), LineConstraint::Auto, &mut scratch,
                &mut InlineOwnerMetricsCache::new()).unwrap()
            else { panic!("expected a real line"); };
            assert_eq!((line.start, line.end, line.align_width, line.content_width), (0, 2, 120.0, 120.0));
            assert_eq!(line.metrics.height, 20.0);
        }
    }
}
