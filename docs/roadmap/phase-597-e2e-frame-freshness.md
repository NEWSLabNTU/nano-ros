# Phase 597 — E2E per-frame freshness

**Tracking:** #6031

Progress: see the tracking issue #6031

> **Renamed 2026-12-17 (nano-ros #6880).** ros-launch-manifest v0.3.48 retired the contract's
> `max_age`. The per-frame bound this phase names `max_age` (`.max_age(ms)`, `max_age_ms`,
> `set_max_age`) is now `max_latency` (`.max_latency(ms)`, `max_latency_ms`, `set_max_latency`),
> and the verdict `stale` is `late`; RFC-0028 §7 carries the amendment. The text below keeps the
> names it shipped with.

Implements the
"Per-frame freshness" amendment of
[RFC-0028](../design/0028-e2e-safety-protocol-integration.md) §7 (2026-12-03). The first
of three pieces split from GitHub #5310 (E2E protection gaps for safety consumers);
the Data ID and header coverage, and a carrier on Cyclone DDS, follow as their own phases.

## Why

A safety consumer (the L4 safety island) needs a per-frame freshness verdict: "this
message is older than I accept". nano-ros had none. The RMW attachment has always carried
the publisher's source timestamp, and the contract `max_age` monitor (`nros-node`
`executor/monitor.rs`) reads message ages, but only per window and only into
`/diagnostics`. It never judges a single frame, and node code cannot read the bound.
RFC-0028 deferred freshness for want of a clock abstraction; the platform wall clock
(`nros_platform_time_now_ns`) has existed since, and the attachment stamp is on it.

## Rulings (2026-12-03)

- **(a)** A per-frame age verdict only. It assumes the publisher's and the receiver's
  wall clocks are synced, and says so. Arrival timeouts ("nothing arrived for N ms")
  stay with the deadline QoS event.
- **(b)** A publisher with no wall clock stamps a counter. Its stamps are detected by a
  fixed time floor, with no wire change.

## Work items

### W1 — The age, the verdict and the mirrors


- `nros-rmw`: `frame_age_ms(stamp_ns, now_ns)` and `FRESHNESS_STAMP_FLOOR_NS`
  (2020-01-01T00:00:00Z). `IntegrityStatus` gains `age_ms: Option<u32>` and
  `stale: bool`. `SafetyValidator::set_max_age` states the bound, and
  `validate_frame` judges against it: stale when older, or of unknown age while a bound
  is stated. `is_valid()` folds in `!stale`; with no bound stated nothing is stale, so a
  subscription that states none is judged exactly as before.
- `nros-rmw-zenoh`: one attachment parser, `validate_attachment`, shared by
  `take_validated` and the unit tests (the tests used to restate it). It ages the
  attachment's source timestamp against the receiver's wall clock.
- C and C++: `rclc_integrity_status_t` and `nros_cpp_integrity_status_t` gain
  `age_ms` (`int64_t`, `-1` when unknown) and `stale`, appended. The C++ typed handler's
  internal callback carries both; the C callback keeps its six arguments.
- Verification: the ghost `IntegrityStatusGhost` gains `stale`, the Verus
  `integrity_is_valid` folds it in, and proof 5 states `stale ==> !valid`.

Acceptance: unit tests in `nros-rmw` (the floor, a stamp from the future, saturation, no
bound, a stated bound per frame, unknown age under a bound) and through real attachment
bytes in `nros-rmw-zenoh`; the executor dispatch test checks the C++ callback sees
`age_ms` and `stale`; the ghost correspondence test covers `stale`.

### W2 — Stating the bound


The executor holds the bound and judges each sample's `age_ms` against it
(`IntegrityStatus::judged_against`, the one rule `SafetyValidator` uses too). The backend
needs no new method, because W1 already reports the age, and every validated callback
path judges the same way: Rust typed, Rust raw (the declarative `nros` API), and the
C/C++ callback.

- Rust: the typed safety builder takes `.max_age(ms)`.
- The endpoint's contract `max_age` (its age-monitor row), when it has one, is the
  default on every validated callback path, so a contracted endpoint refuses per frame
  what its monitor reports per window. A bound the subscription states wins.

Acceptance: executor tests for a stated bound, for no bound and no contract (nothing
stale), and for the contract default on the C callback path and a stated bound
overriding it; the contract test fails when the C entry skips the judgement.

### W2b — An explicit bound from C and C++


C and C++ state the bound in the subscription options, as the typed Rust builder does
with `.max_age(ms)`. Both options structs gain `max_age_ms` (`uint32_t`, `0` = no bound
of its own, so the contract default from W2 applies), appended after the last field:
`rcl_subscription_options_t` grows from 4 to 8 bytes and
`nros_cpp_subscription_options_t` by one trailing word, and no earlier field moves. The C
registration (`rclc_executor_add_subscription_raw_validated`) reads it from the
subscription's options; C++ fills it from `rclcpp::SubscriptionOptions::max_age_ms` in
`create_subscription_with_safety`. Only the validated paths read it.

The polling takes (`rclc_polling_subscription_take_validated`,
`PollSubscription::take_validated`) have no executor and so no contract row; they report
`age_ms`, and the caller compares it.

Acceptance: the executor test states a C-path bound over a contract and sees it win (and
fails when the entry ignores the stated bound); the C and C++ compile probes pin
`max_age_ms` after the fields it follows, and fail against the headers without it.

### W3 — Docs and a live check


- The book's safety page: what `age_ms` and `stale` mean, the clock-sync assumption, and
  the deadline event for arrival timeouts.
- A two-process check on native: a stated bound, then a publisher whose stamps are
  older than it, and the subscriber reports `stale`.
