//! GitHub #6730 -- on FreeRTOS, no task runs inside another task's `malloc`.
//!
//! newlib's default `__malloc_lock` does nothing. Until
//! `nros-platform-freertos` defined the real one, two tasks allocating at once
//! corrupted the heap, and an image stopped minutes later without a message.
//!
//! The image (workspace `fixtures/freertos_malloc_lock`) does not race for it.
//! newlib's `malloc` calls `_sbrk` with the lock held, and the image's `_sbrk`
//! wakes a higher-priority task at that point, so each run takes the same
//! switch or the same refusal:
//!
//! - **locked**: the lock the image links. The task runs, but only after
//!   `malloc` has returned.
//! - **bypassed**: the negative control. The same image skips the lock, and
//!   the task must run inside `malloc`.
//!
//! Fixture must be prebuilt (`just build freertos`).

use nros_tests::{
    fixtures::{
        self, QemuProcess, RequireFixture, Rmw, is_qemu_available, migrated_leaf::LeafVariant,
    },
    matrix::PlatformId,
};
use std::time::Duration;

const WORKSPACE: &str = "packages/testing/nros-tests/fixtures/freertos_malloc_lock";
const DONE: &str = "MALLOC_PROBE done";

/// The value of the probe's `MALLOC_PROBE <phase> <name>=<value>` line.
fn value(output: &str, phase: &str, name: &str) -> u32 {
    let key = format!("MALLOC_PROBE {phase} {name}=");
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix(&key)?.parse().ok())
        .unwrap_or_else(|| panic!("the probe printed no `{key}<n>` line:\n{output}"))
}

#[test]
fn no_task_runs_inside_another_tasks_malloc_on_freertos_mps2() {
    fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the FreeRTOS malloc lock probe",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }

    let binary = fixtures::migrated_leaf_binary_named(
        WORKSPACE,
        Rmw::Zenoh,
        LeafVariant::Plain,
        "malloc_lock",
    )
    .unwrap_or_else(|| panic!("{WORKSPACE} is no workspace fixture"))
    .require("freertos-cpp-zenoh-malloc-lock -- run `just build freertos`");
    let mut qemu = QemuProcess::start_mps2_an385_networked(&binary)
        .expect("start QEMU for the FreeRTOS malloc lock probe");
    let output = qemu.collect_until(DONE, Duration::from_secs(60));
    qemu.kill();
    assert!(
        output.contains(DONE),
        "the malloc lock probe never finished:\n{output}"
    );

    for phase in ["locked", "bypassed"] {
        assert_eq!(
            value(&output, phase, "fired"),
            1,
            "{phase}: malloc never reached `_sbrk`, so nothing was tested:\n{output}"
        );
        assert_eq!(
            value(&output, phase, "ran"),
            1,
            "{phase}: the higher-priority task never ran:\n{output}"
        );
    }
    assert_eq!(
        value(&output, "bypassed", "ran_in_malloc"),
        1,
        "the control: with the lock skipped, the higher-priority task must run inside \
         malloc, or this test cannot see a missing lock:\n{output}"
    );
    assert_eq!(
        value(&output, "locked", "ran_in_malloc"),
        0,
        "a task ran inside another task's malloc: the image links no working \
         `__malloc_lock` (nros-platform-freertos/src/platform.c):\n{output}"
    );
}
