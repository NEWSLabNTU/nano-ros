// GitHub #6820 -- RFC-0150 P-lock: the executor states how it holds its lock
// across a pass's tail, so the analysis can bound the blocking a more urgent
// level suffers. The metadata probe copies the statement into its sidecar,
// beside the wake sources.
//! How the executor holds its lock across the tail of a pass.
//!
//! A pass ends with work that runs user code while the executor's lock is
//! held: each component's tick, each parameter or lifecycle request. Each of
//! those is one **piece**. Between two pieces the executor gives the lock up
//! for an instant, so a more urgent level that waits for it can run after one
//! piece rather than after the whole tail.
//!
//! Whether that waiter actually gets the lock at the release is the port's
//! mutex's to decide, not the executor's: the port states it, and the
//! analysis reads both facts together.
//!
//! The image knob `executor.measure_whole_tail` turns the release off, so an
//! image can be measured both ways from one source. An image built with it
//! states [`TailLock::WholeTail`], which is true of it, and is for measurement
//! only.

/// How the executor holds its lock across the pieces of a pass's tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailLock {
    /// The lock is given up for an instant between two pieces: one hold is one
    /// piece.
    PerPiece,
    /// The lock is held from the first piece to the last.
    WholeTail,
}

/// How this build of the executor holds its lock across a pass's tail.
pub const TAIL_LOCK: TailLock = if cfg!(nros_measure_whole_tail) {
    TailLock::WholeTail
} else {
    TailLock::PerPiece
};
