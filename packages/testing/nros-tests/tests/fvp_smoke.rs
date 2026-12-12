//! Phase 215.G — end-to-end FVP smoke through the board-crate IMPORT
//! surface.
//!
//! This is the canonical "is the board crate import surface healthy?"
//! gate (215.G.2). Unlike the retired ~~`phase217_c_fvp_runtime`~~ (which
//! drove an example carve-out talker), this test exercises the minimal
//! ASI-shaped fixture at
//! `packages/testing/nros-tests/fixtures/board_import_fvp/` — whose
//! `CMakeLists.txt` carries ONLY `nano_ros_use_board(fvp-aemv8r-smp)`
//! with `find_package(Zephyr)` and a trivial `printk` app. A green run
//! proves the single-call import path (`board.cmake` → `BOARD` /
//! `EXTRA_CONF_FILE` / `DTC_OVERLAY_FILE` / `NROS_RMW` /
//! `NROS_BOARD_RUNNER`) boots to the application on real FVP hardware.
//!
//! The test is a thin invoker + UART scraper over the
//! `just zephyr build-fvp-board-import` / `run-fvp-board-import`
//! recipes (Phase 215.G.1), which own the env wiring (workspace `cd`,
//! pinned make/ninja, `ZEPHYR_SDK_INSTALL_DIR`, `NROS_REPO_DIR`,
//! `west fvp run` resolver). Re-implementing that surface here would
//! drift.
//!
//! Preconditions (each an `nros_tests::unmet!` red, issue 1758; NEVER a
//! bare `eprintln!`+`return`, which would report a false PASS):
//!   1. ARM FVP not resolvable via `scripts/zephyr/resolve-fvp-bin.sh`
//!      (the FVP is user-provided, issue 2802: installed from Arm and
//!      found through ARMFVP_BIN_PATH / ARM_FVP_DIR / PATH).
//!   2. `west` not on PATH (Zephyr SDK absent).
//!   3. Zephyr workspace not set up.
//!   4. The fixture ELF missing — hint at `build-fvp-board-import`.
//!
//! On a hit the FVP process group is killed (`ManagedProcess::Drop`
//! closes the loop on timeout / panic / nextest SIGKILL).

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use nros_tests::{fixtures::RequireFixture, process::ManagedProcess, project_root, unmet};

fn have(cmd: &str) -> bool {
    Command::new("which")
        .arg(cmd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Resolve the FVP binary directory via `scripts/zephyr/resolve-fvp-bin.sh`.
/// `Some(dir)` on a hit, `None` if the resolver exited non-zero (no
/// `ARMFVP_BIN_PATH` / `ARM_FVP_DIR` / `PATH` hit).
fn resolve_fvp_dir(root: &Path) -> Option<String> {
    let script = root.join("scripts/zephyr/resolve-fvp-bin.sh");
    let out = Command::new("bash").arg(&script).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// THE ladder (`nros_tests::zephyr::zephyr_workspace_path`), not a local copy —
/// the copy had no store arm (issue 1700's measurement). `Some(canonical)` only
/// when the resolved tree carries a `zephyr/` subdir.
fn resolve_zephyr_workspace(_root: &Path) -> Option<PathBuf> {
    nros_tests::zephyr::zephyr_workspace_path()
}

#[test]
fn fvp_board_import_fixture_boots() {
    // Issue 1685's ordering — a lane holding no FVP coordinate deselects
    // before the FVP/ELF probes (measured: a tier-1 run on a host WITH an FVP
    // reported the absent ELF as an undeclared capability skip).
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::Fvp],
        "the FVP board-import image",
    );
    let root = project_root();

    // 1. FVP installed?
    if resolve_fvp_dir(&root).is_none() {
        unmet!(
            "ARM FVP not resolvable — the FVP is user-provided: install the AEMv8-R \
             FVP from Arm (https://developer.arm.com/Tools%20and%20Software/Fixed%20Virtual%20Platforms/Arm%20Architecture%20FVPs), \
             then set ARMFVP_BIN_PATH (or ARM_FVP_DIR); the model needs libatomic1"
        );
    }

    // 2. west on PATH?
    if !have("west") {
        unmet!("west not on PATH (Zephyr SDK not provisioned)");
    }

    // 3. Zephyr workspace set up?
    if resolve_zephyr_workspace(&root).is_none() {
        unmet!(
            "Zephyr workspace not set up (run `just zephyr setup` or set NROS_ZEPHYR_WORKSPACE)"
        );
    }

    // 4. Fixture ELF prebuilt? `build-fvp-board-import/zephyr/zephyr.elf`
    // matches `just zephyr build-fvp-board-import` (215.G.1 build dir).
    // issue 1596 — the image is in THIS checkout's build root; the workspace
    // above is only the precondition that a build could have happened.
    // #6499 -- a west row now, resolved through the Zephyr freshness probe:
    // an image older than its sources fails STALE instead of booting.
    nros_tests::fixtures::build_fvp_board_import().require("FVP board-import fixture ELF");

    // Drive the canonical recipe — it owns the env wiring + `west fvp
    // run` delegation (Phase 215.D / 215.G.1).
    let mut cmd = Command::new("just");
    cmd.current_dir(&root)
        .args(["zephyr", "run-fvp-board-import"]);

    let mut proc = ManagedProcess::spawn_command(cmd, "fvp-board-import")
        .expect("spawn just zephyr run-fvp-board-import");

    // FVP cold-boots in ~30 s (Cortex-A SMP + Zephyr 3.7). Budget 120 s
    // to the fixture's `nros: smoke ok` line. Drop kills the FVP group
    // if we exceed the budget or the harness aborts.
    let timeout = Duration::from_secs(120);
    let output =
        match proc.wait_for_output_pattern(nros_tests::output::BOARD_IMPORT_SMOKE_OK, timeout) {
            Ok(o) => o,
            Err(e) => {
                panic!(
                    "FVP board-import fixture did not reach `nros: smoke ok` within {:?}: {}",
                    timeout, e,
                );
            }
        };

    // Assert: Zephyr booted (banner stable across 3.7..4.x) AND the
    // fixture's `main()` ran through the import surface.
    assert!(
        output.contains("Booting Zephyr OS"),
        "missing Zephyr boot banner in FVP UART output:\n{output}"
    );
    assert!(
        output.contains(nros_tests::output::BOARD_IMPORT_SMOKE_OK),
        "missing fixture `nros: smoke ok` line in FVP UART output:\n{output}"
    );

    drop(proc);
}

/// #6499 -- the board-import image is the Gated (Fvp, C, Cyclonedds,
/// BoardImport, Example) cell's fixture; this test is that cell's consumer.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::FvpSmoke,
        &[(P::Fvp, L::C, R::Cyclonedds, W::BoardImport, K::Example)],
    );
}
