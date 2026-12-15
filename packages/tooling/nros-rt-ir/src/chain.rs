//! End-to-end chains: what each source kind must state, and the verdict a
//! chain's input route gets once its segments are bounded.
//!
//! A chain is analysed once per input route (M1). Each step of a route is a
//! segment: the hop into the step, the wait before the step is released
//! (nothing for a triggering hop, one reader period for a sampled hop, the
//! wait for the set at a synchroniser), and the step's response time. The
//! route's bound is the sum of its segments' bounds, and it answers both
//! reaction time and data age (Günzel et al., ECRTS 2023), given the source
//! premises [`facts`] names.
//!
//! These types hold no realizer's terms: a missing fact names a contract key
//! or a fact to establish, never a build knob, so the module can move to the
//! runner-agnostic crate whole.

// RFC-0154 D1, D4 and D5 (#6650). Incubated here and moved to rlm once
// settled (D11; the move is #6655). Under D1's strict reading (ruled on
// #6710) a response time met on an unstated premise is no bound, so no real
// image reaches `Bounded` until the level road states its pass facts,
// interrupts and self-suspension (#6713) and zenoh its backend costs (#6456).

pub mod facts;
pub mod verdict;
