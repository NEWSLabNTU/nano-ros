//! A thread that overflows its stack is a fatal error that names the thread
//! (#6484).
//!
//! Without a guard an overflowing thread dies silently and corrupts what lies
//! below its stack. The island lost two CI round trips to exactly that: a CAN
//! driver's TX thread overflowed on aarch64, nothing was reported, and every
//! receive simply timed out. The nros Zephyr module now turns a guard on for
//! every image (`zephyr/Kconfig`, `menuconfig NROS`): the hardware one
//! (`CONFIG_HW_STACK_PROTECTION`) where the architecture has it, the stack sentinel
//! (`CONFIG_STACK_SENTINEL`) where it does not, and thread names so the report can say
//! which thread.
//!
//! The image (`bins/stack-overflow-zephyr`) enables NO guard itself: what it
//! tests is the module's default. It starts a thread named `overflower` on a
//! 2 KiB stack that recurses with 128-byte frames. Two boards, one per guard:
//! - `mps2/an385` (Cortex-M3 with an MPU): the hardware guard;
//! - `qemu_cortex_a53/smp` (Cortex-A, which has no hardware guard here): the
//!   sentinel.
//!
//! - `qemu_cortex_a53/smp` again, under DEFERRED logging, the default for
//!   every image (GitHub #6829): the sentinel's fault is raised under the
//!   scheduler lock, and the fatal report woke the log thread there, which
//!   took that lock again. The image hung with nothing on the console. A
//!   carried Zephyr patch (`scripts/zephyr/sentinel-log-panic-patch.sh`)
//!   enters log panic mode first.
//!
//! Each cell asserts the guard the image says it built with, a fatal error
//! whose reason is a stack overflow, a `Current thread` line naming
//! `overflower`, and that the image never printed `survived`.
//!
//! ## Prerequisites
//! - `NROS_ZEPHYR_FIXTURE_FILTER=stack-overflow just zephyr build-fixtures`
//!
//! Run with: `cargo nextest run -p nros-tests --test stack_overflow_guard`

use nros_tests::{
    fixtures::{
        RequireFixture, build_stack_overflow_mpu, build_stack_overflow_sentinel_deferred_smp,
        build_stack_overflow_sentinel_smp,
    },
    qemu::{MPS2_AN385_ZEPHYR, QemuProcess},
    zephyr::{ZephyrPlatform, ZephyrProcess},
};
use std::time::Duration;

const BOOT: Duration = Duration::from_secs(60);
/// The fatal error's reason, as Zephyr's fatal report spells a stack overflow.
const OVERFLOW: &str = "Stack overflow";
const THREAD: &str = "(overflower)";
const SURVIVED: &str = "stack-overflow: survived";

/// The report, held to what #6484 asks of it: a stack overflow, the thread
/// named, and nothing after it.
fn assert_reported(out: &str, guard: &str) {
    assert!(
        out.contains(&format!("stack-overflow: guard={guard}")),
        "the image did not build with the {guard} guard the nros module turns on \
         for this board:\n{out}"
    );
    assert!(
        out.contains("stack-overflow: digging"),
        "the overflowing thread never started:\n{out}"
    );
    let fatal = out
        .lines()
        .find(|l| l.contains("ZEPHYR FATAL ERROR"))
        .unwrap_or_else(|| panic!("no fatal error: the overflow was silent:\n{out}"));
    assert!(
        fatal.contains(OVERFLOW),
        "the fatal error is not a stack overflow: `{fatal}`\n{out}"
    );
    let current = out
        .lines()
        .find(|l| l.contains("Current thread"))
        .unwrap_or_else(|| panic!("the fatal report names no thread:\n{out}"));
    assert!(
        current.contains(THREAD),
        "the fatal report does not name the overflowing thread: `{current}`\n{out}"
    );
    assert!(
        !out.contains(SURVIVED),
        "the image ran on past its own overflow:\n{out}"
    );
}

/// The fatal report's last line: everything before it has been printed.
const HALTED: &str = "Halting system";

#[test]
fn a_stack_overflow_on_the_mpu_guard_names_the_thread() {
    let binary = build_stack_overflow_mpu().require("the mps2/an385 overflow image");
    let mut proc =
        QemuProcess::start_zephyr_networked(MPS2_AN385_ZEPHYR, binary).expect("mps2/an385 boots");
    // The error carries what the image printed, so a silent overflow
    // fails here with the console in the message.
    let out = proc
        .wait_for_output_pattern(HALTED, BOOT)
        .expect("the overflow is reported and the system halts");
    assert_reported(&out, "hardware");
}

#[test]
fn a_stack_overflow_on_the_sentinel_names_the_thread() {
    let binary = build_stack_overflow_sentinel_smp().require("the qemu_cortex_a53 overflow image");
    let proc = ZephyrProcess::start(binary, ZephyrPlatform::QemuCortexA53Smp)
        .expect("qemu_cortex_a53/smp boots");
    let out = proc.wait_for_pattern(HALTED, BOOT);
    assert!(
        out.contains(HALTED),
        "the system never halted: the overflow was not reported:\n{out}"
    );
    assert_reported(&out, "sentinel");
}

#[test]
fn a_stack_overflow_on_the_sentinel_is_reported_under_deferred_logging() {
    let binary = build_stack_overflow_sentinel_deferred_smp()
        .require("the qemu_cortex_a53 overflow image, deferred logging");
    let proc = ZephyrProcess::start(binary, ZephyrPlatform::QemuCortexA53Smp)
        .expect("qemu_cortex_a53/smp boots");
    // Shorter than nextest's 60 s limit, so a hang fails here with the
    // console in the message rather than as a bare timeout.
    let out = proc.wait_for_pattern(HALTED, Duration::from_secs(40));
    assert!(
        out.contains(HALTED),
        "the system never halted: under deferred logging the overflow was not \
         reported (the sentinel's fault deadlocked on the scheduler lock):\n{out}"
    );
    // Not `assert_reported`: the panic flush prints the queued boot lines on
    // one CPU while the other prints its own, so the early lines (the guard
    // banner among them) can interleave character by character. The fatal
    // report is logged after the flush, one line at a time, and is whole.
    let fatal = out
        .lines()
        .find(|l| l.contains("ZEPHYR FATAL ERROR"))
        .unwrap_or_else(|| panic!("no fatal error: the overflow was silent:\n{out}"));
    assert!(
        fatal.contains(OVERFLOW),
        "the fatal error is not a stack overflow: `{fatal}`\n{out}"
    );
    let current = out
        .lines()
        .find(|l| l.contains("Current thread"))
        .unwrap_or_else(|| panic!("the fatal report names no thread:\n{out}"));
    assert!(
        current.contains(THREAD),
        "the fatal report does not name the overflowing thread: `{current}`\n{out}"
    );
    assert!(
        !out.contains(SURVIVED),
        "the image ran on past its own overflow:\n{out}"
    );
}
