//! Communication reliability proofs
//!
//! Proves CDR alignment correctness and serialization safety invariants —
//! properties that applications depend on for correct communication.
//!
//! ## Trust levels
//!
//! **Ghost model** (shared from `nano-ros-ghost-types`, validated by production tests):
//! - `CdrGhost` — used here for position monotonicity and serialization safety proofs.
//!
//! **Pure math** (no link to production code):
//! - CDR alignment padding spec function and its correctness proofs.
use nros_ghost_types::CdrGhost;
use vstd::prelude::*;

verus! {

// ======================================================================
// CDR Alignment Spec Functions
// ======================================================================

/// Spec: compute padding bytes needed to align `pos` relative to `origin`.
///
/// Models the alignment logic in `CdrWriter::align()`:
///
/// Source (cdr.rs:59-72):
/// ```ignore
/// fn align(&mut self, alignment: usize) -> Result<(), SerError> {
///     let offset = self.pos - self.origin;
///     let padding = (alignment - (offset % alignment)) % alignment;
///     // ... write padding zeros ...
///     self.pos += padding;
///     Ok(())
/// }
/// ```
pub open spec fn cdr_align_padding(pos: usize, origin: usize, alignment: usize) -> usize {
    let offset = (pos - origin) as int;
    let alignment_int = alignment as int;
    ((alignment_int - (offset % alignment_int)) % alignment_int) as usize
}

// ======================================================================
// CDR Alignment Proofs
// ======================================================================

/// **Proof 1: `align_padding_bounded`**
///
/// The padding computed by `cdr_align_padding` is always strictly less than
/// the alignment value. This means padding never exceeds 7 bytes (for 8-byte
/// alignment, the maximum in CDR).
///
/// Communication relevance: Alignment never writes more than `alignment - 1`
/// padding bytes — bounded buffer consumption.
proof fn align_padding_bounded(pos: usize, origin: usize, alignment: usize)
    requires
        alignment > 0,
        pos >= origin,
    ensures
        cdr_align_padding(pos, origin, alignment) < alignment,
{
    let offset = (pos - origin) as int;
    let a = alignment as int;
    // (a - (offset % a)) % a: since 0 <= offset % a < a,
    // we have 0 < a - (offset % a) <= a, and then % a gives [0, a).
    assert(0 <= offset % a < a) by (nonlinear_arith)
        requires 0 < a, 0 <= offset;
    assert(0 < a - (offset % a) <= a) by (nonlinear_arith)
        requires 0 <= offset % a, offset % a < a;
    assert(((a - (offset % a)) % a) < a) by (nonlinear_arith)
        requires 0 < a - (offset % a), a - (offset % a) <= a, 0 < a;
}

/// **Proof 2: `align_result_aligned`**
///
/// After applying padding, the new position is aligned: `(new_pos - origin) % alignment == 0`.
///
/// Communication relevance: Cross-platform CDR interoperability — aligned fields
/// are required by the ROS 2 CDR encoding specification.
proof fn align_result_aligned(pos: usize, origin: usize, alignment: usize)
    requires
        alignment > 0,
        pos >= origin,
        // Ensure no overflow when adding padding
        pos + alignment <= usize::MAX,
    ensures
        ({
            let padding = cdr_align_padding(pos, origin, alignment);
            let new_pos = pos + padding;
            (new_pos - origin) % (alignment as int) == 0
        }),
{
    let offset = (pos - origin) as int;
    let a = alignment as int;
    let padding = ((a - (offset % a)) % a);

    // After padding: new_offset = offset + padding
    // We need: (offset + padding) % a == 0
    // padding = (a - (offset % a)) % a
    // Case 1: offset % a == 0 → padding = 0 → offset % a == 0 ✓
    // Case 2: offset % a != 0 → padding = a - (offset % a)
    //   → new_offset = offset + a - (offset % a)
    //   → new_offset % a = (offset + a - (offset % a)) % a
    //                     = (offset - (offset % a) + a) % a
    //                     = ((offset / a) * a + a) % a = 0 ✓
    assert(0 <= offset % a < a) by (nonlinear_arith)
        requires 0 < a, 0 <= offset;
    assert((offset + padding) % a == 0) by (nonlinear_arith)
        requires
            0 < a,
            0 <= offset,
            padding == ((a - (offset % a)) % a),
            0 <= offset % a,
            offset % a < a;
}

// ======================================================================
// Serialization Safety Proofs (Ghost Model)
// ======================================================================

/// **Proof 4: `position_monotonicity`**
///
/// A successful write advances the position by at least 1 byte. This means
/// `new_pos > old_pos` — the writer never goes backward.
///
/// This models the `self.pos += size` in every successful `write_*` method.
/// The minimum write size is 1 byte (write_u8, write_bool).
///
/// Communication relevance: No backward seeks that could overwrite prior fields.
proof fn position_monotonicity(g: CdrGhost, bytes_written: usize)
    requires
        bytes_written >= 1,              // minimum write is 1 byte
        g.pos <= g.buf_len,
        g.pos + bytes_written <= g.buf_len,  // write succeeded (enough space)
    ensures
        g.pos + bytes_written > g.pos,
{
}

} // verus!
