//! A run of inline content sharing one style.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Inline Run ───────────────────────────────────────────────────────────────

/// Used typography retained from inline layout for painting a text run.
#[derive(Clone, Copy, Debug)]
pub struct InlineRunMetrics {
    pub font_size: f32,
    /// Half-leading-adjusted ascent, including the run's vertical alignment.
    pub ascent: f32,
    pub line_height: f32,
    pub letter_spacing: f32,
    pub word_spacing: f32,
}

/// A styled run of text within a box's text content.
#[derive(Clone, Debug)]
pub struct InlineRun {
    pub text_offset: usize,
    pub length: usize,
    pub style: ComputedStyle,
    pub path: Vec<usize>,
    /// Populated by inline layout; absent for editing/Markdown seeds before layout.
    pub metrics: Option<InlineRunMetrics>,
}

impl InlineRun {
    pub(crate) fn used_font_size(&self, parent_font_px: f32, root_font_px: f32) -> f32 {
        self.metrics.map_or_else(|| self.style.font_size_px(parent_font_px, root_font_px),
            |metrics| metrics.font_size)
    }

    pub(crate) fn used_spacings(&self, parent_font_px: f32, root_font_px: f32) -> (f32, f32) {
        self.metrics.map_or_else(|| {
            let size = self.style.font_size_px(parent_font_px, root_font_px);
            // Percentages are of the font size (css-text-4 §8.2/§8.3).
            (self.style.font.letter_spacing.resolve(size, size, root_font_px),
                self.style.font.word_spacing.resolve(size, size, root_font_px))
        }, |metrics| (metrics.letter_spacing, metrics.word_spacing))
    }
}
