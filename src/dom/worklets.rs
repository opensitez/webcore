//! The document's worklet registries (HTML §Worklets), behind one
//! `Option<Box<_>>` on `Document` (`worklets`): created when a worklet
//! first registers something, so a page without worklets pays 8 bytes.
//!
//! Each worklet kind keeps its own state: paint worklets
//! (css-paint-api-1, `dom/paint_worklet.rs`). webcore has no script
//! engine; the script host evaluates a worklet's module and registers its
//! classes through the per-kind `Document` methods.

/// Every worklet kind's registry for one document.
#[derive(Default)]
pub struct Worklets {
    /// `CSS.paintWorklet` (css-paint-api-1).
    pub paint: crate::dom::paint_worklet::PaintWorkletState,
    /// `CSS.layoutWorklet` (css-layout-api-1, `dom/layout_worklet.rs`).
    pub layout: crate::dom::layout_worklet::LayoutWorkletState,
}
