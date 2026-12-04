//! Phase 138.6 — per-platform cmake-module smoke test matrix.
//!
//! Verifies that each per-platform module under `cmake/platform/`
//! conforms to the §A contract: configuring a minimal user project that
//! picks `NROS_PLATFORM=<plat>` includes the right module, surfaces
//! `NanoRos::Platform`, defines `nros_platform_link_app(target)`, and
//! (for platforms where the toolchain is present) links a tiny binary
//! against `NanoRos::NanoRos`.
//!
//! Coverage:
//! - POSIX dispatch (configure + build + `nros_platform_link_app`) lives in
//!   `cmake_add_subdirectory::cmake_add_subdirectory_smoke` — Phase 182.2
//!   merged the near-identical ~~`cmake_platform_posix`~~ cell into it (same
//!   clean configure+build of the same stack). This file keeps only the
//!   non-overlapping bare-metal FATAL_ERROR check below.
//! - Cross-compile platforms (zephyr, freertos, nuttx, threadx) are NOT
//!   smoke-tested here. Their `cmake/platform/<plat>.cmake` modules are
//!   exercised end-to-end by the real C/C++ example builds + `rtos_e2e`
//!   (each example configures `add_subdirectory(<root>) +
//!   NROS_PLATFORM=<plat>` with the board paths a minimal smoke can't
//!   supply) and the Phase 139 `integrations/<rtos>/` shells. The
//!   placeholder matrix cells (which only ever `skip!`ed, deferred to a
//!   never-tracked "Phase 139") were removed. POSIX guards the dispatch path.
//! - `safety` on an RMW with no E2E integrity path is refused at configure
//!   (issue 2487), from the `cmake_safety_unsupported_rmw_refused` verdict row.
//! - bare-metal exercises the FATAL_ERROR path in
//!   `nros-baremetal.cmake` (missing `NROS_BOARD`) via a configure-
//!   only check; the rest of the link is board-specific and lives in
//!   the per-board overlays under `cmake/board/`.
//!
//! ## The configure runs in the BUILD stage (issue 1620)
//!
//! This file used to configure at test time, as the labelled exception to "No
//! compilation inside tests": the configure must FAIL, and "a fixture whose
//! configure fails fails the BUILD". That is true only of a fixture whose
//! artifact is the configured tree. The fixture here is a VERDICT — the
//! `cmake_platform_threadx_requires_board` row (`builder =
//! "cmake-configure-verdict"`, project in `fixtures/cmake_platform_requires_board/`)
//! configures, records the exit status and stderr, and succeeds whatever cmake
//! said; the test asserts the recorded verdict. Running it here had also made
//! this file fail in a full-crate parallel run while passing alone.

use nros_tests::{TestResult, fixtures::require_compile_verdict};

// POSIX dispatch + cross-compile platforms intentionally have no smoke cell
// here — see the module header. The one remaining cell is the
// non-overlapping FATAL_ERROR check.

#[test]
fn cmake_platform_threadx_requires_board() -> TestResult<()> {
    // Phase 150.D — rewritten from the original
    // ~~`cmake_platform_baremetal_requires_board`~~ after Phase 138
    // collapsed "baremetal" into per-board platform values
    // (`freertos_armcm3`, `threadx_linux`, `threadx_riscv64`,
    // `threadx`+board, …). The only platform whose CMakeLists.txt
    // still requires a separate `NROS_BOARD` value today is
    // `threadx`, which disambiguates the std-vs-no_std split between
    // `threadx-linux` (host libc) and `rv-virt-threadx` (bare-metal).
    //
    // Verifies: `NROS_PLATFORM=threadx` without `NROS_BOARD`
    // FATAL_ERRORs at configure time and the error message mentions
    // NROS_BOARD.
    let v = require_compile_verdict("cmake_platform_threadx_requires_board")?.outcome;
    assert!(
        !v.success(),
        "expected NROS_PLATFORM=threadx without NROS_BOARD to FATAL_ERROR at \
         configure time, but cmake exited 0.\nstdout:\n{}\nstderr:\n{}",
        v.stdout,
        v.stderr
    );
    assert!(
        v.stderr.contains("NROS_BOARD"),
        "expected the FATAL_ERROR message to mention NROS_BOARD; got:\n{}",
        v.stderr
    );
    Ok(())
}

/// Issue 2487 — a declared `safety` capability on an RMW that carries no E2E
/// integrity path is REFUSED at configure time, naming the RMW. It used to
/// warn and build on: the image kept the validated-subscription API, the
/// backend made no check, and every sample read as valid. Row
/// `cmake_safety_unsupported_rmw_refused` (`fixtures/cmake_safety_unsupported_rmw/`).
/// The refusal is a user-facing message, so it must carry no tracker id.
#[test]
fn safety_on_an_rmw_without_crc_is_refused_at_configure() -> TestResult<()> {
    let v = require_compile_verdict("cmake_safety_unsupported_rmw_refused")?.outcome;
    assert!(
        !v.success(),
        "expected `safety` with NROS_RMW=cyclonedds to FATAL_ERROR at configure \
         time, but cmake exited 0.\nstdout:\n{}\nstderr:\n{}",
        v.stdout,
        v.stderr
    );
    // cmake wraps a long message, so compare with whitespace collapsed.
    let err = v.stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        err.contains("capability 'safety' is declared, but the 'cyclonedds' RMW does not carry it"),
        "expected the refusal to name the capability and the RMW; got:\n{}",
        v.stderr
    );
    let refusal = &err[err.find("capability 'safety'").unwrap()..];
    let refusal = &refusal[..refusal.find("Call Stack").unwrap_or(refusal.len())];
    for id in ["issue", "RFC-", "phase-"] {
        assert!(
            !refusal.contains(id),
            "a user-facing refusal names `{id}`: {refusal}"
        );
    }
    Ok(())
}

/// GitHub #5419 — a hand-written workspace root that names no image, over a
/// bringup whose images are all on cross boards (`zephyr`, and a FreeRTOS one)
/// and that states per-image knob rows. That native configure is a host build
/// of the components: it must SUCCEED, say why the rows do not apply, and take
/// the host board's facts. The two images are on different boards, so asking
/// for either image's facts is ambiguous, and the configure used to stop there
/// one step after the note. Row `cmake_workspace_board_only_bringup_configures`
/// (`fixtures/board_only_bringup_ws/`, case `board_only/`).
#[test]
fn a_board_only_bringup_configures_natively_as_a_host_build() -> TestResult<()> {
    let v = require_compile_verdict("cmake_workspace_board_only_bringup_configures")?.outcome;
    assert!(
        v.success(),
        "expected the native configure of a board-only bringup to succeed.\nstdout:\n{}\nstderr:\n{}",
        v.stdout,
        v.stderr
    );
    let out = v.stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        out.contains("declares only board images (qemu, zephyr)"),
        "expected the note naming the board images; got:\n{}",
        v.stdout
    );
    Ok(())
}

/// GitHub #5419 — the same bringup with one HOST image (`[image.linux]`): the
/// per-image rows could now belong to the image this configure builds, so it
/// is refused, naming the host image and how to choose it. Row
/// `cmake_workspace_host_image_rows_refused` (case `with_host/`).
#[test]
fn a_bringup_with_a_host_image_refuses_an_unnamed_native_configure() -> TestResult<()> {
    let v = require_compile_verdict("cmake_workspace_host_image_rows_refused")?.outcome;
    assert!(
        !v.success(),
        "expected the configure to be refused, but cmake exited 0.\nstdout:\n{}\nstderr:\n{}",
        v.stdout,
        v.stderr
    );
    let err = v.stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        err.contains("-DNROS_IMAGE=<id> to build one of its host images (linux)"),
        "expected the refusal to name the host image; got:\n{}",
        v.stderr
    );
    Ok(())
}
