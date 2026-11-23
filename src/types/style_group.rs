//! A shared group of computed-style fields.
//!
//! Most elements inherit their parent's inherited groups unchanged and leave
//! most reset groups at their initial values. A `StyleGroup` holds such a group
//! behind an `Arc`: cloning a style copies pointers, reading derefs through
//! the `Arc`, and the first write to a shared group copies it (`DerefMut` is
//! `Arc::make_mut`). Equal groups compare by pointer before comparing fields.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

pub struct StyleGroup<T>(Arc<T>);

/// Assign `value` to a style field only when it differs, so storing a value a
/// shared group already holds does not copy the group.
#[macro_export]
macro_rules! set_if_changed {
    ($place:expr, $value:expr) => {{
        let value = $value;
        if $place != value {
            $place = value;
        }
    }};
}

impl<T> StyleGroup<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: PartialEq> StyleGroup<T> {
    /// Point at `previous` when it holds the same fields, so later comparisons
    /// of the two styles stop at the pointer.
    pub fn adopt_if_equal(&mut self, previous: &Self) {
        if !self.ptr_eq(previous) && *self.0 == *previous.0 {
            self.0 = previous.0.clone();
        }
    }
}

impl<T> Clone for StyleGroup<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Deref for StyleGroup<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for StyleGroup<T> {
    #[cfg_attr(test, track_caller)]
    fn deref_mut(&mut self) -> &mut T {
        #[cfg(test)]
        if Arc::get_mut(&mut self.0).is_none() {
            copies::record(std::any::type_name::<T>(), std::panic::Location::caller());
        }
        Arc::make_mut(&mut self.0)
    }
}

/// Copy-on-write copies per group type, for fixtures that check a hot path
/// does not write shared groups unconditionally.
#[cfg(test)]
pub(crate) mod copies {
    use std::collections::HashMap;
    use std::sync::Mutex;

    type Site = (&'static str, &'static std::panic::Location<'static>);
    static COPIES: Mutex<Option<HashMap<Site, usize>>> = Mutex::new(None);

    pub(super) fn record(group: &'static str, site: &'static std::panic::Location<'static>) {
        if let Some(counts) = COPIES.lock().unwrap().as_mut() {
            *counts.entry((group, site)).or_default() += 1;
        }
    }

    /// Copies made while `run` executes, per group and per writing site.
    pub(crate) fn count<R>(run: impl FnOnce() -> R) -> (R, Vec<(Site, usize)>) {
        *COPIES.lock().unwrap() = Some(HashMap::new());
        let result = run();
        let counts = COPIES.lock().unwrap().take().unwrap_or_default().into_iter().collect();
        (result, counts)
    }
}

impl<T: PartialEq> PartialEq for StyleGroup<T> {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other) || *self.0 == *other.0
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for StyleGroup<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: Default> Default for StyleGroup<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_copy_a_shared_group_and_leave_the_other_unchanged() {
        let first = StyleGroup::new(vec![1, 2]);
        let mut second = first.clone();
        assert!(first.ptr_eq(&second));
        second.push(3);
        assert_eq!(*first, vec![1, 2]);
        assert_eq!(*second, vec![1, 2, 3]);
        assert!(!first.ptr_eq(&second));
    }

    #[test]
    fn equal_groups_adopt_the_previous_pointer() {
        let previous = StyleGroup::new(vec![1, 2]);
        let mut rebuilt = StyleGroup::new(vec![1, 2]);
        assert!(rebuilt == previous && !rebuilt.ptr_eq(&previous));
        rebuilt.adopt_if_equal(&previous);
        assert!(rebuilt.ptr_eq(&previous));
        let mut changed = StyleGroup::new(vec![3]);
        changed.adopt_if_equal(&previous);
        assert!(!changed.ptr_eq(&previous));
    }
}
