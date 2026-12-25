//! GitHub #7706 -- the FreeRTOS heap is nano-ros's TLSF arena, and the
//! platform allocation funnel answers every refusal with NULL and a verdict.
//!
//! The image (workspace `fixtures/freertos_heap_tlsf`) drives
//! `nros_platform_alloc` / `_realloc` / `_dealloc` on mps2-an385 and prints
//! `HEAP_PROBE <name>=<value>` lines; the funnel's own refusal lines
//! (`HEAP EXHAUSTED (<verdict>): ...`) land between them.
//!
//! - **arena**: the heap total is `configTOTAL_HEAP_SIZE` plus the arena's
//!   512-byte slab. heap_4's total is `configTOTAL_HEAP_SIZE` alone, so this is
//!   what fails if the kernel is built with heap_4 again.
//! - **too small / fragmented**: both refusals return NULL and the image runs
//!   on; each is named with its verdict.
//!
//! Fixture must be prebuilt (`just build freertos`).

use nros_tests::{
    fixtures::{
        self, QemuProcess, RequireFixture, Rmw, is_qemu_available, migrated_leaf::LeafVariant,
    },
    matrix::PlatformId,
    output::PLATFORM_HEAP_EXHAUSTED,
};
use std::time::Duration;

const WORKSPACE: &str = "packages/testing/nros-tests/fixtures/freertos_heap_tlsf";
const DONE: &str = "HEAP_PROBE done";

/// The value of the probe's `HEAP_PROBE <name>=<value>` line.
fn value(output: &str, name: &str) -> u64 {
    let key = format!("HEAP_PROBE {name}=");
    output
        .lines()
        .find_map(|l| l.trim().strip_prefix(&key)?.trim().parse().ok())
        .unwrap_or_else(|| panic!("the probe printed no `{key}<n>` line:\n{output}"))
}

/// The first funnel refusal line printed after the probe's `phase=<name>`
/// marker and before its next line.
fn refusal_after<'a>(output: &'a str, phase: &str) -> &'a str {
    let marker = format!("HEAP_PROBE phase={phase}");
    let start = output
        .find(&marker)
        .unwrap_or_else(|| panic!("the probe never reached phase `{phase}`:\n{output}"));
    output[start + marker.len()..]
        .lines()
        .take_while(|l| !l.contains("HEAP_PROBE phase="))
        .find(|l| l.contains(PLATFORM_HEAP_EXHAUSTED))
        .unwrap_or_else(|| {
            panic!("phase `{phase}` was refused without the funnel's report line:\n{output}")
        })
}

#[test]
fn freertos_heap_is_the_tlsf_arena_and_answers_refusals_on_mps2() {
    fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the FreeRTOS TLSF heap probe",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }

    let binary = fixtures::migrated_leaf_binary_named(
        WORKSPACE,
        Rmw::Zenoh,
        LeafVariant::Plain,
        "heap_tlsf",
    )
    .unwrap_or_else(|| panic!("{WORKSPACE} is no workspace fixture"))
    .require("freertos-cpp-zenoh-heap-tlsf -- run `just build freertos`");
    let mut qemu = QemuProcess::start_mps2_an385_networked(&binary)
        .expect("start QEMU for the FreeRTOS TLSF heap probe");
    let output = qemu.collect_until(DONE, Duration::from_secs(60));
    qemu.kill();
    assert!(
        output.contains(DONE),
        "the heap probe never finished (a refusal that halts is exactly what \
         this guards against):\n{output}"
    );

    assert_eq!(
        value(&output, "total"),
        value(&output, "configured") + value(&output, "slab"),
        "the heap total is not `ucHeap` plus the arena's slab: the kernel's heap is not \
         nano-ros's TLSF arena (nros-platform-freertos/src/heap_tlsf.c):\n{output}"
    );
    assert_eq!(
        value(&output, "align"),
        1,
        "a block was misaligned:\n{output}"
    );
    assert_eq!(
        value(&output, "realloc"),
        1,
        "realloc lost the old bytes:\n{output}"
    );

    assert_eq!(
        value(&output, "too_small_null"),
        1,
        "a request larger than the heap was not refused:\n{output}"
    );
    let line = refusal_after(&output, "too_small");
    assert!(
        line.contains("(TOO SMALL)"),
        "the oversized request was not named TOO SMALL: {line}\n{output}"
    );

    assert!(
        value(&output, "filled") >= 8,
        "the heap took too few blocks for the fragmentation phase to mean anything:\n{output}"
    );
    assert!(
        value(&output, "holes_free") >= 4 * 8 * 1024,
        "the control: the holes must hold more free bytes than the wide request asks, \
         or its refusal would be TOO SMALL, not fragmentation:\n{output}"
    );
    assert_eq!(
        value(&output, "fragmented_null"),
        1,
        "a request no hole could hold was served:\n{output}"
    );
    let line = refusal_after(&output, "fragmented");
    assert!(
        line.contains("(FRAGMENTED)"),
        "the request refused for fragmentation was not named FRAGMENTED: {line}\n{output}"
    );
    assert_eq!(
        value(&output, "recovered"),
        1,
        "freeing every block did not give the heap back:\n{output}"
    );
}
