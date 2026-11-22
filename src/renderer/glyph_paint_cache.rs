//! Recording-local sharing of immutable used glyph paint.

use super::display_list::GlyphPaint;
use crate::css::fill_stroke::ComputedPaint;
use crate::types::ComputedStyle;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    source: usize,
    selected: [bool; 2],
    color: [u8; 4],
    order: [u8; 4],
    font: [u32; 2],
    viewport: Option<[u32; 2]>,
}

impl Key {
    pub(super) fn new(style: &ComputedStyle, font: f32, root_font: f32,
        viewport: Option<[f32; 2]>) -> Self {
        let order = style.paint_order();
        let phases = order.phases();
        Self {
            source: style.rare().fill_stroke.as_ref().map_or(0, |paint| Arc::as_ptr(paint) as usize),
            selected: [style.uses_unprefixed_fill(), style.uses_unprefixed_stroke()],
            color: [style.text.color.r, style.text.color.g, style.text.color.b, style.text.color.a],
            order: [phases[0] as u8, phases[1] as u8, phases[2] as u8, order.specified_phases().len() as u8],
            font: [font.to_bits(), root_font.to_bits()],
            viewport: viewport.map(|viewport| viewport.map(f32::to_bits)),
        }
    }
}

struct Entry {
    // Retain the identity owner; allocator address reuse cannot create a hit.
    source: Option<Arc<ComputedPaint>>,
    paint: Arc<GlyphPaint>,
}

thread_local! {
    static RECORDING: RefCell<Option<HashMap<Key, Entry>>> = const { RefCell::new(None) };
}

pub(super) struct Recording(Option<HashMap<Key, Entry>>);

impl Recording {
    pub(super) fn begin() -> Self {
        Self(RECORDING.with(|cache| cache.replace(Some(HashMap::new()))))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        RECORDING.with(|cache| { cache.replace(self.0.take()); });
    }
}

pub(super) fn get(key: &Key) -> Option<Arc<GlyphPaint>> {
    RECORDING.with(|cache| {
        let cache = cache.borrow();
        let entry = cache.as_ref()?.get(key)?;
        let identity = entry.source.as_ref().map_or(0, |source| Arc::as_ptr(source) as usize);
        (identity == key.source).then(|| entry.paint.clone())
    })
}

pub(super) fn insert(key: Key, style: &ComputedStyle, paint: &Arc<GlyphPaint>) {
    const MAX_RECORDING_PAINTS: usize = 512;
    RECORDING.with(|cache| {
        let mut cache = cache.borrow_mut();
        let Some(cache) = cache.as_mut() else { return; };
        if cache.len() >= MAX_RECORDING_PAINTS { cache.clear(); }
        cache.insert(key, Entry { source: style.rare().fill_stroke.clone(), paint: paint.clone() });
    });
}
