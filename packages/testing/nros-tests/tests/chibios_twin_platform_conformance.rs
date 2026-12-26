//! GitHub #7726 — the platform ABI conformance checks, run on ChibiOS/RT on the
//! Nucleo-H753ZI in its Renode twin.
//!
//! The image (`bins/chibios-platform-conformance`) boots the kernel with its
//! system time five seconds before the 32-bit wrap and runs
//! `nros-platform-conformance` through the `nros_platform_*` ABI the board
//! links, printing one line per check on its console. This boots it through
//! `nros run --plan` (the `renode` runner, with the board descriptor's twin
//! settings) and reads those lines: every check passes, in order, within
//! 120 s of emulated time.
//!
//! The kernel config is the one a host flight firmware runs ChibiOS with (no
//! condvars, 32-bit system time at 1 MHz, timestamps on), so the condvar checks
//! exercise the port's condvar built from a mutex and semaphores, and the clock
//! check crosses a real wrap of the kernel's own system time.
//!
//! ChibiOS is GPLv3: this image runs in its own job and is never published
//! (`check-chibios-images-never-published`). Fixture: `just chibios
//! build-conformance`.

use nros_tests::{
    fixtures::{RequireFixture, build_chibios_platform_conformance},
    matrix::PlatformId,
    output::{
        PLATFORM_CONFORMANCE_CHECKS, PLATFORM_CONFORMANCE_FAIL, PLATFORM_CONFORMANCE_OK,
        PLATFORM_CONFORMANCE_PASS,
    },
    run,
};

/// The board package whose descriptor names the twin.
const BOARD: &str = "nros-board-nucleo-h753zi-chibios";

/// Emulated seconds the image gets: the clock check alone samples 10 s.
const TIMEOUT_S: &str = "120";

#[test]
fn chibios_twin_platform_conformance() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::ChibiosNucleoH753zi],
        "the ChibiOS platform conformance image on the Nucleo-H753ZI twin",
    );
    let elf = build_chibios_platform_conformance()
        .require("chibios-platform-conformance — run `just chibios build-conformance`");
    let mut plan = run::renode_image(elf, BOARD).expect("writing the plan");
    let out = plan
        .take_command()
        .args(["--expect", PLATFORM_CONFORMANCE_OK, "--timeout", TIMEOUT_S])
        // A failing check ends the run at once, with its line on the console,
        // instead of running out the timeout.
        .args(["--forbid", PLATFORM_CONFORMANCE_FAIL])
        .output()
        .expect("spawning `nros run --plan`");
    let console = String::from_utf8_lossy(&out.stdout);
    let failures: Vec<&str> = console
        .lines()
        .filter(|l| l.starts_with(PLATFORM_CONFORMANCE_FAIL))
        .collect();
    assert!(
        failures.is_empty(),
        "conformance checks failed on {}:\n{}\nconsole:\n{console}",
        plan.image_line,
        failures.join("\n")
    );
    assert!(
        out.status.success(),
        "`nros run --plan` on {} never saw `{PLATFORM_CONFORMANCE_OK}` within {TIMEOUT_S} s \
         ({}):\nconsole:\n{console}\nstderr:\n{}",
        plan.image_line,
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    // Every check, once, in the order the image runs them.
    let passed: Vec<&str> = console
        .lines()
        .filter_map(|l| l.strip_prefix(PLATFORM_CONFORMANCE_PASS))
        .map(str::trim_end)
        .collect();
    assert_eq!(
        passed, PLATFORM_CONFORMANCE_CHECKS,
        "the PASS lines are not every check in order; console:\n{console}"
    );
}
