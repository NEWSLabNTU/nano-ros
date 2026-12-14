//! Kani harnesses on M4's window bound, [`window_bound`]: the arithmetic the
//! merge-semantics pass and the response-time fixed point rest on.
//!
//! Each proof is over every value Kani's bound allows, not a sample: up to
//! three inputs, whose periods and jitters are any `u64` where overflow is
//! the question, and below 2⁴⁰ µs (about 12 days) where the question is the
//! value, so a sum of three never reaches `u64::MAX` and a saturating step
//! cannot hide a wrong answer.

// RFC-0154 D8 layer L-b (#6653), over C1's arithmetic (#6648).

use super::window_bound;

/// The largest time the value proofs range over, µs.
const LIMIT: u64 = 1 << 40;

/// Any `(period, jitter)` below [`LIMIT`], with a period of at least 1 µs.
fn input() -> (u64, u64) {
    let t: u64 = kani::any();
    let j: u64 = kani::any();
    kani::assume(t >= 1 && t < LIMIT && j < LIMIT);
    (t, j)
}

/// Any `(period, jitter)`, unbounded.
fn any_input() -> (u64, u64) {
    (kani::any(), kani::any())
}

/// The bound needs no assumption to be computed: it never panics or
/// overflows, for one to three inputs of any value.
#[kani::proof]
#[kani::unwind(4)]
fn window_bound_is_total() {
    let n: usize = kani::any();
    kani::assume(n <= 3);
    let all = [any_input(), any_input(), any_input()];
    let got = window_bound(&all[..n]);
    assert_eq!(got.is_none(), n == 0);
    if let Some((s, _)) = got {
        assert!(s < n);
    }
}

/// The reference is the slowest input, the first of equals.
#[kani::proof]
#[kani::unwind(4)]
fn the_reference_is_the_slowest_and_first_of_equals() {
    let all = [any_input(), any_input(), any_input()];
    let (s, _) = window_bound(&all).expect("three inputs");
    for (k, &(t, _)) in all.iter().enumerate() {
        assert!(t <= all[s].0);
        if t == all[s].0 {
            assert!(s <= k);
        }
    }
}

/// For two inputs the n-input rule reduces to the two-input bound,
/// W ≥ ⌈T_fast/2⌉ + J_a + J_b, whichever input is the faster.
#[kani::proof]
#[kani::unwind(3)]
fn two_inputs_reduce_to_half_the_faster_period_plus_both_jitters() {
    let (a, b) = (input(), input());
    let (_, need) = window_bound(&[a, b]).expect("two inputs");
    let fast = a.0.min(b.0);
    assert_eq!(need, fast.div_ceil(2) + a.1 + b.1);
}

/// For three inputs the bound is exactly the larger of every hᵢ and every
/// hᵢ + hⱼ over the two inputs other than the reference, hᵢ = ⌈Tᵢ/2⌉ + Jᵢ +
/// Jₛ: no saturation in range, and no term left out.
#[kani::proof]
#[kani::unwind(4)]
fn three_inputs_need_each_reach_and_each_pair_of_reaches() {
    let all = [input(), input(), input()];
    let (s, need) = window_bound(&all).expect("three inputs");
    let j_s = all[s].1;
    let h = |k: usize| all[k].0.div_ceil(2) + all[k].1 + j_s;
    let (x, y) = match s {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    assert!(need >= h(x) && need >= h(y));
    assert_eq!(need, h(x) + h(y), "the pair dominates each reach");
}

/// Raising any input's jitter never lowers the bound: a looser input never
/// lets a narrower window pass. The fixed point moves only jitters, so this
/// is the monotonicity it relies on.
#[kani::proof]
#[kani::unwind(4)]
fn the_bound_is_monotone_in_every_jitter() {
    let mut all = [input(), input(), input()];
    let (_, before) = window_bound(&all).expect("three inputs");
    let k: usize = kani::any();
    kani::assume(k < 3);
    let more: u64 = kani::any();
    kani::assume(more < LIMIT);
    all[k].1 += more;
    let (_, after) = window_bound(&all).expect("three inputs");
    assert!(after >= before);
}

/// Raising a period that leaves the same input slowest never lowers the
/// bound.
#[kani::proof]
#[kani::unwind(4)]
fn the_bound_is_monotone_in_a_period_that_keeps_the_reference() {
    let mut all = [input(), input(), input()];
    let (s, before) = window_bound(&all).expect("three inputs");
    let k: usize = kani::any();
    kani::assume(k < 3);
    let more: u64 = kani::any();
    kani::assume(more < LIMIT);
    all[k].0 += more;
    let (s_after, after) = window_bound(&all).expect("three inputs");
    kani::assume(s_after == s);
    assert!(after >= before);
}

/// Raising a period that makes another input the slowest CAN lower the bound,
/// because every reach carries the reference's jitter: the reason the
/// monotonicity above is stated only for a kept reference. For example
/// (100 µs, J 50), (99, 0), (10, 0) needs 155 µs, and raising the second
/// period to 101 makes it the reference and needs 105 µs.
#[kani::proof]
#[kani::unwind(4)]
fn the_bound_can_fall_when_a_period_moves_the_reference() {
    let mut all = [input(), input(), input()];
    let (s, before) = window_bound(&all).expect("three inputs");
    let k: usize = kani::any();
    kani::assume(k < 3);
    let more: u64 = kani::any();
    kani::assume(more < LIMIT);
    all[k].0 += more;
    let (s_after, after) = window_bound(&all).expect("three inputs");
    kani::cover!(s_after != s && after < before);
}
