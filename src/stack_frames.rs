//! Keeping recursive frames lean.
//!
//! Every local of a function, and in debug builds every temporary, holds
//! its own stack slot for the whole call. A recursive pass therefore pays,
//! at each nesting level, for all of its per-node work, not only for what
//! is live across the recursive call. `own_frame` moves a block of that
//! work into a frame of its own, popped before the recursion continues.

/// Runs `f` in a frame of its own: `f`'s locals and temporaries live in
/// this (never inlined) function's frame instead of the caller's. Wrap a
/// heavy block of a recursive function in it when the block does not
/// recurse, or recurses only rarely; the caller keeps just the closure's
/// captures.
#[inline(never)]
pub(crate) fn own_frame<R>(f: impl FnOnce() -> R) -> R {
    f()
}
