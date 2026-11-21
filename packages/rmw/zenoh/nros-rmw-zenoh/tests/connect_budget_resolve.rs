//! Issue 2207 -- the client connect budget, as the zenoh package resolves it
//! (`build_connect_budget.rs`, which `build.rs` includes). Pure: the two knob
//! values are what the ladder resolved.

#[path = "../build_connect_budget.rs"]
mod connect_budget;

use connect_budget::connect_timeout_ms;

#[test]
fn the_budget_is_one_attempt_unless_a_value_says_otherwise() {
    // The builtin `zenoh.connect_timeout_ms` (0): one attempt.
    assert_eq!(connect_timeout_ms(0, 0), 0);
    assert_eq!(connect_timeout_ms(0, 20_000), 20_000);
}

#[test]
fn forever_outranks_a_budget_stated_beside_it() {
    assert_eq!(connect_timeout_ms(1, 20_000), -1);
    assert_eq!(connect_timeout_ms(1, 0), -1);
}

#[test]
fn a_budget_past_int32_saturates() {
    assert_eq!(connect_timeout_ms(0, usize::MAX), i64::from(i32::MAX));
}
