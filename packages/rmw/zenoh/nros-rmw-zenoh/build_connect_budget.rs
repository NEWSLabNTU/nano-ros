// The zenoh client connect budget (issue 2207), as this package resolves it.
//
// phase-581 W15 (RFC-0140 D2): `zenoh.connect_timeout_ms` and
// `zenoh.connect_forever` are this package's rows, so the package resolves
// them; core `nros-platform-config` used to, and hand-written core code may
// not read a package-owned name. `build.rs` reads each knob through the
// ladder (`nros_zephyr_build::knob`) and hands the two values here. A build
// script carries no `#[cfg(test)]` that anything runs, so the rule is this
// file, which `build.rs` and `tests/connect_budget_resolve.rs` both include.

/// The connect budget in zenoh-pico's `Z_CONFIG_CONNECT_TIMEOUT_KEY` units:
/// `-1` retries until a router answers, `0` is one attempt, `N` is a budget of
/// N ms.
///
/// zenoh-pico owns the retry policy under that budget: it retries only a
/// transport failure (open, tx, rx, handshake deadline), never a config or
/// protocol one, sleeping 100 ms doubling to 1 s between attempts. Two knobs
/// because the ladder holds unsigned values only, and `-1` already means "not
/// stated" for a derivable Kconfig knob: `forever` (non-zero) outranks a
/// budget stated beside it. zenoh-pico reads the budget as an `int32_t`, so a
/// larger one saturates.
pub fn connect_timeout_ms(forever: usize, ms: usize) -> i64 {
    if forever != 0 {
        return -1;
    }
    i64::try_from(ms).map_or(i64::from(i32::MAX), |ms| ms.min(i64::from(i32::MAX)))
}
