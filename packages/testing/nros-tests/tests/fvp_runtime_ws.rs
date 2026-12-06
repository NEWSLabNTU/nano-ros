//! phase-298 W3.2 (issue 0232) — FVP runtime gate over the realtime-cpp
//! workspace Entry, the in-tree mirror of the ASI consumption shape
//! (`nano_ros_use_board(fvp-aemv8r-smp)` + `find_package(nano_ros)` +
//! `nano_ros_add_executable(BOARD zephyr MODEL … TYPED DEPLOY zephyr)` driving
//! `ZephyrBoard::run_sched_tasks` — two tiers over one shared Cyclone DDS session).
//!
//! This is the maintainer pre-release gate (`just zephyr verify-fvp-runtime`
//! builds + runs it): no CI runner provisions the ARM FVP (user-provided,
//! issue 2802: installed from Arm, found through ARMFVP_BIN_PATH), so no scheduled lane
//! selects it (`test-all` excludes it by scope), it fails (`unmet!`) on a
//! host without the model, and a maintainer runs it before an ASI pin bump
//! or release. It replaces the retired false-green legacy talker
//! runtime tests (phase-298 W4) — those targeted build-only images with no
//! ethernet device, so they could never publish and always skipped.
//!
//! Assertion: SELF-CONTAINED publish. On the FVP alone (SLIRP userNetworking,
//! no host peer, no tap0/root), both tier components must reach their publish
//! loops. `Ctrl.cpp` / `Telem.cpp` print `[ctrl] tick=N` / `[telem] tick=N`
//! ONLY on `publish().ok()`, so the two markers prove participant creation +
//! descriptor registration + typed publish on BOTH tiers — the exact chain
//! the phase-292 walls (#4/#5/#8/#9) broke invisibly.
//!
//! Preconditions, each an `unmet!` red (same ladder as the legacy
//! fvp_runtime tests):
//!   1. ARM FVP not resolvable via `scripts/zephyr/resolve-fvp-bin.sh`.
//!   2. `west` not on PATH.
//!   3. Zephyr workspace not set up.
//!   4. `build-fvp-ws-entry/zephyr/zephyr.elf` missing (build recipe hint).

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use nros_tests::{fixtures::RequireFixture, process::ManagedProcess, project_root, unmet};

/// Publish-success markers — printed by the tier components ONLY when
/// `publish().ok()` (Ctrl.cpp:19 / Telem.cpp:18). NOT banner strings; do not
/// swap for `Publishing:`-style prose (issue 0157/0164 class).
const CTRL_MARKER: &str = "[ctrl] tick=";
const TELEM_MARKER: &str = "[telem] tick=";

fn have(cmd: &str) -> bool {
    Command::new("which")
        .arg(cmd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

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
/// the copy had no store arm (issue 1700's measurement).
fn resolve_zephyr_workspace(_root: &Path) -> Option<PathBuf> {
    nros_tests::zephyr::zephyr_workspace_path()
}

#[test]
fn fvp_ws_entry_two_sched_task_publishes() {
    // Issue 1685's ordering — see fvp_smoke.rs.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::Fvp],
        "the FVP workspace-entry image",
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

    // 4. ws-entry ELF prebuilt?
    // issue 1596 — the image is in THIS checkout's build root; the workspace
    // above is only the precondition that a build could have happened.
    let elf = nros_tests::zephyr::zephyr_build_root()
        .join("build-fvp-ws-entry")
        .join("zephyr")
        .join("zephyr.elf");
    nros_tests::fixtures::require_prebuilt_artifact(&elf, "just zephyr build-fvp-ws-entry")
        .require("FVP ws-entry ELF");

    // Drive the canonical recipe — it owns the env wiring (workspace cd,
    // pinned make/ninja, ZEPHYR_SDK_INSTALL_DIR, NROS_REPO_DIR for the
    // possible reconfigure, ARMFVP_EXTRA_FLAGS fast-sim) and delegates to
    // `west fvp run -d build-fvp-ws-entry`.
    let mut cmd = Command::new("just");
    cmd.current_dir(&root).args(["zephyr", "run-fvp-ws-entry"]);

    let mut proc = ManagedProcess::spawn_command(cmd, "fvp-ws-entry")
        .expect("spawn just zephyr run-fvp-ws-entry");

    // Budget 180 s to the first `[telem] tick=` — the SLOWER marker (100 ms
    // sched task), so by the time it prints the 10 ms ctrl sched task has ticked ~10x.
    // Covers a `west build -t run` reconfigure (~60 s warm) + FVP boot +
    // Cyclone participant/thread setup under fast-sim (publishes start
    // <1 s sim-time after boot). Drop kills the FVP process group on
    // timeout/panic/nextest SIGKILL.
    let timeout = Duration::from_secs(180);
    let output = match proc.wait_for_output_pattern(TELEM_MARKER, timeout) {
        Ok(o) => o,
        Err(e) => {
            panic!("FVP ws-entry did not print `{TELEM_MARKER}` within {timeout:?}: {e}");
        }
    };

    // Both tiers must have published. Telem gated the wait. Ctrl runs 10x
    // faster, but its line is not guaranteed to be on the console before
    // telem's (issue 3135: a cell that killed its guest at one marker and
    // assumed the other was already printed failed a healthy run), so wait for
    // it too rather than assume it.
    let output = if output.contains(CTRL_MARKER) {
        output
    } else {
        let rest = proc.collect_until(CTRL_MARKER, Duration::from_secs(10));
        format!("{output}{rest}")
    };
    assert!(
        output.contains(CTRL_MARKER),
        "telem published but ctrl marker `{CTRL_MARKER}` missing — high sched task \
         not publishing (run_sched_tasks/priority regression?):\n{output}"
    );

    drop(proc);
}

/// RFC-0051 §7c (phase-511) — the cases this file runs are exactly the
/// cells `matrix::consumer_of` assigns to it. Fixture-free: a cell added,
/// retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::FvpRuntimeWs,
        &[(
            P::Fvp,
            L::Cpp,
            R::Cyclonedds,
            W::RealtimeSchedTasks,
            K::Workspace,
        )],
    );
}
