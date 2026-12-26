//! GitHub #7726 -- the platform ABI conformance checks, run on ChibiOS/RT on
//! the Nucleo-H753ZI, in its Renode twin.
//!
//! Boots the kernel with its system time five seconds before the 32-bit wrap
//! (so `clock_monotonic_across_wrap` crosses it), runs
//! `nros_platform_conformance::run` on the main thread and prints one line per
//! check on the console (USART3), then `CONFORMANCE OK` if every check passed.
//! The host test reads those lines from the twin's console.
//!
//! The kernel config is the board's, with the options a host flight firmware
//! runs ChibiOS with (no condvars, 32-bit system time at 1 MHz, timestamps on).

#![no_std]
#![no_main]

use nros_board_nucleo_h753zi_chibios::{NucleoH753zi, console_line};
use nros_platform_conformance::{ALL_PASSED, FAIL_PREFIX, Hooks, PASS_PREFIX};

extern crate nros_platform as _;

/// 1 MHz system time: five seconds before it wraps.
const SYSTIME_START: u32 = u32::MAX - 5_000_000 + 1;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    console_line(format_args!("FAIL panic: {info}"));
    loop {
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    NucleoH753zi::run_from_systime(SYSTIME_START, || {
        let hooks = Hooks {
            raw_ticks: Some(NucleoH753zi::raw_ticks),
        };
        let mut report = |name: &str, r: Result<(), &str>| match r {
            Ok(()) => console_line(format_args!("{PASS_PREFIX}{name}")),
            Err(detail) => console_line(format_args!("{FAIL_PREFIX}{name}: {detail}")),
        };
        if nros_platform_conformance::run(&mut report, &hooks) {
            console_line(format_args!("{ALL_PASSED}"));
        }
    })
}
