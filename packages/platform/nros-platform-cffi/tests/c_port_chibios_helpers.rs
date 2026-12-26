//! GitHub #7725 -- the pure helpers of the ChibiOS RT port, on the host.
//!
//! `nros-platform-chibios` cannot run here: it calls the kernel. Two of its
//! decisions do not, and they are the ones a wrong answer hides best, so they
//! live in `src/chibios_context.h` as pure functions and are tested here:
//!
//! - the wrap extension that keeps the 64-bit clock monotonic across a 32-bit
//!   system-time wrap (71.6 minutes at ArduPilot's 1 MHz tick);
//! - the priority map from the normalised nano-ros band onto ChibiOS's range,
//!   which must never place a nano-ros task above the host's ceiling.
//!
//! The header compiles against a host stand-in for `<ch.h>`
//! (`tests/chibios_host/ch.h`), and `tests/chibios_host/helpers_shim.c` gives
//! the `static inline` helpers a linkable name.
//!
//! Run via:
//! ```bash
//! cargo test -p nros-platform-cffi --features chibios-helpers --test c_port_chibios_helpers
//! ```

#![cfg(feature = "chibios-helpers")]

// The shim is an archive bundled into this crate's rlib by its build script;
// naming the crate is what puts that archive on this test's link line.
extern crate nros_platform_cffi;

unsafe extern "C" {
    fn nros_chibios_test_extend_ticks(now: u32, last: *mut u32, high: *mut u64) -> u64;
    fn nros_chibios_test_map_priority(nros_prio: i32, host_ceiling: u32) -> u32;
    fn nros_chibios_test_lowprio() -> u32;
    fn nros_chibios_test_normalprio() -> u32;
}

/// One extension step, over state the caller owns.
fn extend(now: u32, last: &mut u32, high: &mut u64) -> u64 {
    // SAFETY: both pointers come from live `&mut` borrows, so they are valid,
    // aligned and unaliased for the duration of the call, and the helper keeps
    // neither.
    unsafe { nros_chibios_test_extend_ticks(now, last, high) }
}

fn map_priority(nros_prio: i32, host_ceiling: u32) -> u32 {
    // SAFETY: a pure function of two integers; it touches no memory.
    unsafe { nros_chibios_test_map_priority(nros_prio, host_ceiling) }
}

#[test]
fn extend_ticks_is_monotonic_across_32bit_wrap() {
    let (mut last, mut high) = (0u32, 0u64);
    let before = extend(0xFFFF_FFF0, &mut last, &mut high);
    let after = extend(0x0000_0010, &mut last, &mut high);
    assert!(
        after > before,
        "the extended clock went backwards across the wrap: {before:#x} -> {after:#x}"
    );
    assert_eq!(
        after - before,
        0x20,
        "the wrap must add exactly the 0x20 ticks that passed"
    );
}

#[test]
fn map_priority_never_exceeds_host_ceiling() {
    // SAFETY: two pure functions returning a ChibiOS constant each.
    let (lowprio, normalprio) =
        unsafe { (nros_chibios_test_lowprio(), nros_chibios_test_normalprio()) };
    let ceiling = normalprio + 10;
    for nros_prio in 0..=255 {
        let p = map_priority(nros_prio, ceiling);
        assert!(
            p <= ceiling,
            "nros priority {nros_prio} mapped to {p}, above the host ceiling {ceiling}"
        );
        assert!(
            p >= lowprio,
            "nros priority {nros_prio} mapped to {p}, below LOWPRIO {lowprio}"
        );
    }
}
