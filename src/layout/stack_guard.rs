//! The one depth limit every recursive pass shares, and the debug-only stack
//! check.
//!
//! [`MAX_TREE_DEPTH`] (600) is a fixed, documented hostile-input limit. The
//! HTML parser caps a parsed DOM at depth 513 like Blink does
//! (`crate::html::depth_cap`), so a parsed page never reaches it; only
//! script-built trees can. Cascade, layout (including intrinsic sizing),
//! paint, hit-testing, SVG paint and accessibility all stop at the same
//! depth, so what happens past it is deterministic: nothing deeper is
//! styled, laid out, painted or hit. Release frames are sized for it: every
//! layout chain on the 2 MiB load thread is at most about 3.3 KB a level
//! (about 2 MB at 600). Measured with lldb on the release browser
//! (2026-11-19, stack r4): inline-block about 3.3 KB, flex column 3.27 KB,
//! grid 3.16 KB, table 3.15 KB (6.3 KB per table/cell nest), block 2.7 KB,
//! flex row 2.6 KB; cascade about 3.2 KB. Paint (about 10 KB a level) runs
//! on the 8 MiB main thread.
//!
//! RELEASE BUILDS NEVER CHECK THE STACK. [`debug_stack_has_room`] is a real
//! check only under `debug_assertions`: unoptimised frames are about 3x
//! larger (block layout about 8.5 KB a level), so a 2 MiB debug test thread
//! holds about 200 levels, not 600, and a deep test document would otherwise
//! overflow and abort the whole test process. In release it is `true` and
//! compiles away.

// The stack-bounds machinery below serves only `debug_stack_has_room`.
#![cfg_attr(not(debug_assertions), allow(dead_code))]

use std::cell::Cell;

/// Below this much stack, layout stops descending (each block level takes
/// tens of KiB in debug builds).
const RESERVE: usize = 512 * 1024;

thread_local! {
    /// Lowest usable stack address for this thread; `usize::MAX` if unknown.
    static STACK_LOW: Cell<Option<usize>> = const { Cell::new(None) };
}

#[cfg(target_os = "macos")]
fn stack_low() -> usize {
    unsafe extern "C" {
        fn pthread_self() -> *mut std::ffi::c_void;
        fn pthread_get_stackaddr_np(thread: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
        fn pthread_get_stacksize_np(thread: *mut std::ffi::c_void) -> usize;
    }
    // The address is the stack's top; it grows down from there.
    unsafe {
        let thread = pthread_self();
        (pthread_get_stackaddr_np(thread) as usize).saturating_sub(pthread_get_stacksize_np(thread))
    }
}

// glibc, musl and bionic all provide `pthread_getattr_np`; the buffer is
// larger than each `pthread_attr_t`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn stack_low() -> usize {
    unsafe extern "C" {
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut [u64; 16]) -> i32;
        fn pthread_attr_getstack(attr: *const [u64; 16], addr: *mut *mut std::ffi::c_void, size: *mut usize) -> i32;
        fn pthread_attr_destroy(attr: *mut [u64; 16]) -> i32;
    }
    unsafe {
        let mut attr = [0u64; 16];
        if pthread_getattr_np(pthread_self(), &mut attr) != 0 { return 0; }
        let (mut addr, mut size) = (std::ptr::null_mut(), 0usize);
        let ok = pthread_attr_getstack(&attr, &mut addr, &mut size) == 0;
        pthread_attr_destroy(&mut attr);
        if ok { addr as usize } else { 0 }
    }
}

#[cfg(windows)]
fn stack_low() -> usize {
    unsafe extern "system" {
        fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    }
    // The low limit is the bottom of the reserved region; the guard pages
    // above it fall inside `RESERVE`.
    let (mut low, mut high) = (0usize, 0usize);
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    low
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android", windows)))]
fn stack_low() -> usize { 0 }

fn cached_stack_low() -> usize {
    STACK_LOW.with(|cell| match cell.get() {
        Some(low) => low,
        None => { let low = stack_low(); cell.set(Some(low)); low }
    })
}

/// The depth at which every recursive pass stops descending. See the module
/// docs; `crate::layout::MAX_LAYOUT_DEPTH` and `crate::css::MAX_CASCADE_DEPTH`
/// are this value.
pub(crate) const MAX_TREE_DEPTH: usize = 600;

#[cfg(test)]
thread_local! {
    static TEST_DEPTH_LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// [`MAX_TREE_DEPTH`], or, inside [`with_test_depth_limit`], the test's
/// smaller limit, so the cut-off can be tested in a debug build.
#[inline]
pub(crate) fn max_tree_depth() -> usize {
    #[cfg(test)]
    if let Some(limit) = TEST_DEPTH_LIMIT.with(|cell| cell.get()) { return limit; }
    MAX_TREE_DEPTH
}

/// Run `f` with every pass limited to `limit` levels on this thread.
#[cfg(test)]
pub(crate) fn with_test_depth_limit<R>(limit: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) { TEST_DEPTH_LIMIT.with(|cell| cell.set(self.0)); }
    }
    let _restore = Restore(TEST_DEPTH_LIMIT.with(|cell| cell.replace(Some(limit))));
    f()
}

/// DEBUG BUILDS ONLY: whether this thread still has `RESERVE` of stack. In
/// release this is always `true`; the fixed [`MAX_TREE_DEPTH`] is the only
/// bound there (see the module docs for why debug needs more).
#[inline]
pub(crate) fn debug_stack_has_room() -> bool {
    #[cfg(debug_assertions)]
    {
        let low = cached_stack_low();
        if low == 0 { return true; }
        let marker = 0u8;
        let here = std::hint::black_box(&marker) as *const u8 as usize;
        here.saturating_sub(low) > RESERVE
    }
    #[cfg(not(debug_assertions))]
    { true }
}

/// Whether the cascade may descend to an element `depth` ancestors deep.
pub(crate) fn cascade_depth_allows(depth: usize) -> bool {
    depth < max_tree_depth() && debug_stack_has_room()
}

/// A recursive pass that counts its own depth on this thread.
#[derive(Clone, Copy)]
pub(crate) enum Pass { Paint = 0, HitTest = 1, SvgPaint = 2, Accessibility = 3 }

thread_local! {
    static PASS_DEPTH: [Cell<usize>; 4] = const { [Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(0)] };
}

/// One level of a [`Pass`]; dropping it leaves the level.
pub(crate) struct PassLevel(Pass);

impl Drop for PassLevel {
    fn drop(&mut self) {
        PASS_DEPTH.with(|depths| { let cell = &depths[self.0 as usize]; cell.set(cell.get() - 1) });
    }
}

/// Enter one more level of `pass`, or `None` at [`MAX_TREE_DEPTH`] (or, in
/// debug builds, when the stack is low): the caller then does not descend.
#[inline]
pub(crate) fn enter(pass: Pass) -> Option<PassLevel> {
    let depth = PASS_DEPTH.with(|depths| depths[pass as usize].get());
    if depth >= max_tree_depth() || !debug_stack_has_room() { return None; }
    PASS_DEPTH.with(|depths| depths[pass as usize].set(depth + 1));
    Some(PassLevel(pass))
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(debug_assertions)]
    fn a_fresh_thread_has_room_and_a_nearly_full_one_does_not() {
        assert!(super::debug_stack_has_room());
        // Fill a 1 MiB thread stack until the check trips; it must trip
        // before the thread overflows.
        let tripped = std::thread::Builder::new().stack_size(1024 * 1024).spawn(|| {
            fn descend(level: usize) -> usize {
                if !super::debug_stack_has_room() { return level; }
                let pad = std::hint::black_box([0u8; 4096]);
                descend(level + 1) + pad[0] as usize
            }
            descend(0)
        }).unwrap().join().unwrap();
        assert!(tripped > 0 && tripped < 256, "{tripped}");
    }

    /// Every pass stops at the shared limit, and leaving a level unwinds it.
    #[test]
    fn pass_levels_stop_at_the_shared_limit_and_unwind() {
        super::with_test_depth_limit(5, || {
            fn descend(level: usize) -> usize {
                let Some(_level) = super::enter(super::Pass::Paint) else { return level };
                descend(level + 1)
            }
            assert_eq!(descend(0), 5);
            assert_eq!(descend(0), 5, "levels unwound");
            assert!(super::cascade_depth_allows(4) && !super::cascade_depth_allows(5));
        });
        assert_eq!(super::max_tree_depth(), super::MAX_TREE_DEPTH);
    }
}
