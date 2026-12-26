//! phase-329 W2 — THE realtime-dim matrix consumer (RFC-0051 §6a).
//!
//! Consolidates the ten hand-written `*_applied.rs` files — `{zephyr,nuttx,
//! threadx,freertos,posix}_core_pin_applied`, ~~`zephyr_edf_deadline_applied`~~
//! (×3 langs), `nuttx_{sporadic_budget,sched_task_priority}_applied`,
//! `threadx_{preempt_threshold,time_slice}_applied` — into ONE parametrized test
//! over `matrix::SCHED_CELLS`. Each cell boots a `ws-realtime-*` fixture (the
//! SAME images `realtime_sched_tasks_e2e` uses) and asserts its scheduler dim is
//! HONORED at boot, per the RFC-0052 fail-loud contract: silence is the failure.
//!
//! The per-cell markers, boot mechanism, router, and assert SHAPE are the
//! execution data ([`exec_for`]); the neutral `(dim, platform, lang)` coordinate
//! lives in `matrix::SCHED_CELLS`. Four assert shapes, preserved 1:1 from the
//! per-file originals:
//! - **AcceptOrFallback { expect }** — the kernel-accept marker OR the honest
//!   fallback note (core-pin on zephyr/nuttx/threadx/freertos; nuttx sporadic),
//!   AND it is the arm that fixture is known to take. Issue 0260 / phase-356 W3
//!   added `expect`: asserting only "one of the two happened" makes the cell
//!   pass identically whichever arm runs, so an accept path that regresses to
//!   the fallback stays green — which is how #260 stayed invisible. The arm is
//!   a property of the IMAGE (SMP? `CONFIG_SCHED_SPORADIC`?), so it is knowable
//!   up front and belongs beside the markers. Every cell also PRINTS its arm
//!   (`sched-dim arm: …`), so a sweep answers "is the accept path exercised
//!   anywhere?" without reading defconfigs.
//! - **AcceptOnly** — the accept marker must be present (linux core-pin, the #260
//!   runtime proof: `sched_setaffinity(cpu 0)` succeeds on any LINUX host —
//!   the call does not exist on macOS, which is why the board is `linux`).
//! - **StrictCountOne** — exactly one accept marker (zephyr EDF; threadx
//!   preempt-threshold / time-slice — the fixture bakes exactly one such sched task).
//! - **EachSchedTaskOrFailNote** — accept marker OR loud failure note, per DECLARING
//!   SCHED TASK and per DECLARED VALUE (nuttx sched-task-priority). Phase-358 W4 replaced
//!   the whole-log ~~`AcceptOrFailNote`~~ with this: one sched task's line satisfied it
//!   for the entire image, so the cell stayed green through issue 0579 while
//!   the boot sched task's declared priority was dropped. A per-sched-task dim needs a
//!   per-sched-task assert.
//! - **ReportSilent** (issue 1537) — the INVERSE shape: a line that must NOT
//!   appear. The derived-sched-task cell boots the one Rust Zephyr image whose sched tasks
//!   `nros::main!` derives, on a lowered transport band, and asserts the Zephyr
//!   boot report stays silent. Absence is only evidence with positives beside
//!   it, and the shape asserts them: the BUILT `.config` carries the lowered
//!   band (else the image cannot tell the two allocations apart), the image
//!   runs the MULTI-SCHED-TASK entry with the expected sched task count (a single-executor
//!   image never calls the report — the first build of this fixture was one,
//!   and a silence-only assert passed it), every node's sched task dispatched, and
//!   the report's "NOT checked" line is absent (so a band WAS recorded to judge
//!   against).
//!
//! Run with: `cargo nextest run -p nros-tests --test sched_dims_applied_e2e`.

use nros_tests::{
    TestResult,
    alloc::port_of,
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, ZenohRouter, ZephyrPlatform, ZephyrProcess,
        build_freertos_posix_workspace_c_zenoh_entry, build_freertos_workspace_c_realtime_entry,
        build_freertos_workspace_cpp_realtime_entry, build_freertos_workspace_rust_realtime_entry,
        build_native_workspace_rust_realtime_entry, build_nuttx_riscv_workspace_c_realtime_entry,
        build_nuttx_riscv_workspace_cpp_realtime_entry,
        build_nuttx_riscv_workspace_rust_realtime_entry, build_nuttx_workspace_c_realtime_entry,
        build_nuttx_workspace_cpp_realtime_entry, build_nuttx_workspace_rust_realtime_entry,
        build_threadx_riscv64_workspace_c_entry, build_threadx_workspace_rust_realtime_entry,
        build_zephyr_workspace_c_realtime_entry, build_zephyr_workspace_c_realtime_entry_smp,
        build_zephyr_workspace_cpp_realtime_entry,
        build_zephyr_workspace_rust_realtime_derived_entry,
        build_zephyr_workspace_rust_realtime_entry,
    },
    matrix::{
        Lang as ML, PlatformId as MP, SchedCell, SchedDim as SD, Workload as MW,
        sched_runtime_cells,
    },
    output::{
        FREERTOS_CORE_PIN_FALLBACK_MARKER, FREERTOS_CORE_PIN_MARKER,
        FREERTOS_SCHED_TASK_PRIORITY_FAILED_MARKER, FREERTOS_SCHED_TASK_PRIORITY_MARKER,
        LINUX_CORE_PIN_FALLBACK_MARKER, LINUX_CORE_PIN_MARKER, NUTTX_CORE_PIN_FALLBACK_MARKER,
        NUTTX_CORE_PIN_MARKER, NUTTX_SCHED_TASK_PRIORITY_FAILED_MARKER,
        NUTTX_SCHED_TASK_PRIORITY_MARKER, NUTTX_SPORADIC_FALLBACK_MARKER, NUTTX_SPORADIC_MARKER,
        THREADX_CORE_PIN_FALLBACK_MARKER, THREADX_CORE_PIN_MARKER, THREADX_PREEMPT_MARKER,
        THREADX_TIME_SLICE_MARKER, ZEPHYR_CORE_PIN_FALLBACK_MARKER, ZEPHYR_CORE_PIN_MARKER,
        ZEPHYR_CORE_PIN_OBSERVED_CPU1, ZEPHYR_EDF_DEADLINE_MARKER,
        ZEPHYR_SCHED_TASK_MEETS_TRANSPORT_MARKER, ZEPHYR_SCHED_TASK_NOT_CHECKED_MARKER,
        sched_task_dispatch_marker, zephyr_multi_sched_task_entry_up_line,
    },
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

type Resolver = fn() -> TestResult<PathBuf>;

/// Env for a native (host-process) boot.
enum NativeEnv {
    /// Hosted-spin client (posix): full session env on an ephemeral router.
    SpinClient { spin_ms: u32, step_ms: u32 },
    /// ThreadX host sim: the locator is COMPILE-baked, so only `RUST_LOG`.
    RustLogOnly,
}

/// How the cell's guest boots.
enum Boot {
    Native(NativeEnv),
    Zephyr,
    /// issue 0260 — the multi-core Zephyr target. A separate variant from
    /// `Zephyr` because that one direct-execs a host `zephyr.exe`; this is an
    /// aarch64 ELF under qemu-system-aarch64 with two cpus.
    ZephyrQemuA53Smp,
    NuttxQemu,
    FreertosQemu,
}

/// Where the zenoh router runs.
enum Router {
    /// Ephemeral (linux core-pin — the entry dials `router.locator()`).
    Ephemeral,
    /// The allocator's baked port on `host` (`0.0.0.0` for slirp guests,
    /// `127.0.0.1` for native_sim / host-sim).
    Baked(&'static str),
}

/// Which arm of a two-mode (fail-loud) dim a fixture is EXPECTED to take on
/// TODAY's images — issue 0260 / phase-356 W3.
///
/// RFC-0052 consumers are two-mode by design: honor the declaration, or say
/// loudly that the kernel could not. `AcceptOrFallback` used to assert only
/// that ONE of the two happened, which means the cell passed identically
/// whichever arm ran — and that is precisely why #260 went unnoticed for as
/// long as it did. The arm a fixture takes is a property of the IMAGE (is it
/// SMP? does the defconfig carry `CONFIG_SCHED_SPORADIC`?), so it is knowable
/// ahead of the run and belongs in the table beside the markers.
///
/// Declaring it buys two things the old shape could not:
///   * a silent REGRESSION on an accept arm (the kernel stops honoring a dim
///     and the consumer dutifully falls back) now FAILS instead of passing;
///   * a fixture that silently GAINS the capability is caught too, so the
///     accept path cannot start being exercised without anyone noticing —
///     which is the state #260 wants to reach deliberately, via its own cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    /// The kernel honored the declaration.
    Accept,
    /// The kernel could not, and the consumer said so loudly.
    Fallback,
}

impl Arm {
    fn as_str(self) -> &'static str {
        match self {
            Arm::Accept => "ACCEPT",
            Arm::Fallback => "FALLBACK",
        }
    }
}

/// The per-cell assertion shape.
enum Shape {
    /// Accept marker OR fallback note present (fail-loud two-mode), AND it is
    /// the arm this fixture is known to take (`expect`) — see [`Arm`].
    AcceptOrFallback { expect: Arm },
    /// Accept marker present (the fallback is a real degrade we don't expect).
    AcceptOnly,
    /// Exactly one accept marker (the fixture bakes exactly one such sched task).
    StrictCountOne,
    /// issue 0579 / phase-358 W4 — EVERY listed `(sched_task, declared priority)`
    /// adopted its OWN declared value, or said loudly why not.
    ///
    /// Replaces ~~`AcceptOrFailNote`~~, which asked only whether the accept marker
    /// or the failure note appeared ANYWHERE in the log, so on a fixture with
    /// several declaring sched tasks it only ever proved that SOME sched task adopted
    /// SOMETHING. That is how #579 lived: the spawned `low`
    /// sched task printed the marker while the boot sched task's declared 110 was parsed,
    /// carried to the board and dropped, with this cell green throughout. A
    /// per-sched-task dim needs a per-sched-task assert (the issue-0196 class — gate
    /// coverage narrower than the rule it enforces).
    EachSchedTaskOrFailNote {
        sched_tasks: &'static [(&'static str, u32)],
        fail_marker: &'static str,
    },
    /// issue 1537 — `ex.accept` must be ABSENT, and three things must be true
    /// for that absence to mean anything (see the module docs):
    ///
    /// * the built image's `.config` carries `dotconfig_line` verbatim — the
    ///   Kconfig that makes this image's priority plan differ from the defaults
    ///   projection. A fragment that stopped applying would leave a default
    ///   band, where the two allocations agree and silence proves nothing;
    /// * the image ran `ZephyrBoard::run_sched_tasks` over `sched_tasks` sched tasks
    ///   ([`zephyr_multi_sched_task_entry_up_line`], printed AFTER the report) — a
    ///   single-executor image never reaches the report, so without this its
    ///   silence is indistinguishable from a pass;
    /// * every node in `dispatching` printed its dispatch line
    ///   ([`sched_task_dispatch_marker`]), so each node's sched task ran;
    /// * `not_checked` is absent, so the report had a transport band to judge
    ///   against rather than skipping the judgement.
    ReportSilent {
        sched_tasks: usize,
        dispatching: &'static [&'static str],
        dotconfig_line: &'static str,
        not_checked: &'static str,
    },
}

struct Exec {
    resolver: Resolver,
    boot: Boot,
    router: Router,
    timeout_secs: u64,
    /// The pattern to wait on: the common accept/fallback STEM, or (for
    /// `StrictCountOne`) the accept marker itself.
    stem: &'static str,
    accept: &'static str,
    fallback: Option<&'static str>,
    shape: Shape,
    note: &'static str,
}

/// Map a `(dim, platform, lang)` coordinate to its execution data. An unmapped
/// coordinate is a HARD panic (phase-329 W2: a new `SCHED_CELLS` row must wire
/// its boot here).
fn exec_for(dim: SD, platform: MP, lang: ML) -> Exec {
    use Boot::*;
    use Shape::*;
    match (dim, platform, lang) {
        (SD::CorePin, MP::ZephyrNativeSim, ML::Rust) => Exec {
            resolver: || build_zephyr_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: Zephyr,
            router: Router::Baked("127.0.0.1"),
            timeout_secs: 30,
            stem: "nros: core pin",
            accept: ZEPHYR_CORE_PIN_MARKER,
            fallback: Some(ZEPHYR_CORE_PIN_FALLBACK_MARKER),
            // issue 0655 — flipped Fallback -> Accept, which is exactly the
            // deliberate edit this field exists to force. The arm changed
            // because the BUG was fixed, not because the assert was loosened:
            // the board now pins a spawned sched task in its `k_thread_create` ->
            // `k_thread_start` window (Zephyr refuses a cpu mask on a started
            // thread), the image sets CONFIG_SCHED_CPU_MASK, and the fixture
            // declares the `core` on the SPAWNED `high` sched task rather than the
            // boot sched task, which has no such window. Still uniprocessor: this
            // proves the API is used CORRECTLY, not multi-core placement,
            // which is #260's remaining SMP-fixture item.
            shape: AcceptOrFallback {
                expect: Arm::Accept,
            },
            note: "spawned sched task pinned before start (#655); uniprocessor, so this proves the \
                   call is correct, not SMP placement",
        },
        (SD::CorePinPlacement, MP::ZephyrNativeSim, ML::C) => Exec {
            resolver: || build_zephyr_workspace_c_realtime_entry_smp(),
            boot: ZephyrQemuA53Smp,
            // "0.0.0.0" is the BIND address for the router on the HOST, which
            // is why every slirp-guest cell uses it — 10.0.2.2 is the guest's
            // view of the host and cannot be bound here (`zenohd exited before
            // listening on tcp/10.0.2.2:7591`). The guest still DIALS 10.0.2.2;
            // that half lives in the fixture's baked locator.
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            // The OBSERVED marker, not the acceptance one. That is the whole
            // difference between this cell and the CorePin cells: they assert
            // the kernel took the pin, this asserts the sched task RAN where it asked.
            stem: "nros: core pin observed",
            // The EXACT line, not the marker prefix: the prefix matches
            // `running_on=0` too, and 0 is where an unpinned sched task lands anyway,
            // so asserting the prefix would assert nothing.
            accept: ZEPHYR_CORE_PIN_OBSERVED_CPU1,
            fallback: None,
            // No fallback arm: on an image that cannot answer, the board prints
            // NOTHING rather than a fabricated cpu 0, so "absent" is a failure
            // here rather than a second arm to tolerate.
            shape: AcceptOnly,
            note: "core = 1 on a 2-cpu image; asserts PLACEMENT (running_on=1), not acceptance",
        },
        (SD::CorePin, MP::NuttxArm, ML::Rust) => Exec {
            resolver: || build_nuttx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: NuttxQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: core pin",
            accept: NUTTX_CORE_PIN_MARKER,
            fallback: Some(NUTTX_CORE_PIN_FALLBACK_MARKER),
            // #260: qemu-arm-virt is single-core and the defconfig has no
            // CONFIG_SMP, so the affinity call is not compiled in.
            shape: AcceptOrFallback {
                expect: Arm::Fallback,
            },
            note: "uniprocessor image (no CONFIG_SMP): expect the loud fallback",
        },
        (SD::CorePin, MP::ThreadxLinux, ML::Rust) => Exec {
            resolver: || build_threadx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: Native(NativeEnv::RustLogOnly),
            router: Router::Baked("127.0.0.1"),
            timeout_secs: 30,
            stem: "nros: core pin",
            accept: THREADX_CORE_PIN_MARKER,
            fallback: Some(THREADX_CORE_PIN_FALLBACK_MARKER),
            // #260: the ThreadX POSIX-sim build carries no TX_THREAD_SMP, so
            // tx_thread_smp_core_exclude is absent.
            shape: AcceptOrFallback {
                expect: Arm::Fallback,
            },
            note: "no TX_THREAD_SMP in the POSIX-sim build: expect the loud fallback",
        },
        (SD::CorePin, MP::FreertosMps2, ML::Cpp) => Exec {
            resolver: || build_freertos_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            boot: FreertosQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: core pin",
            accept: FREERTOS_CORE_PIN_MARKER,
            fallback: Some(FREERTOS_CORE_PIN_FALLBACK_MARKER),
            // #260: mps2-an385 is uniprocessor, so configUSE_CORE_AFFINITY is
            // off and vTaskCoreAffinitySet is not built (W5.11 made this loud
            // where it had been a silent `(void)task`).
            shape: AcceptOrFallback {
                expect: Arm::Fallback,
            },
            note: "uniprocessor mps2-an385: expect the loud fallback (W5.11)",
        },
        (SD::CorePin, MP::Linux, ML::Rust) => Exec {
            resolver: || build_native_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: Native(NativeEnv::SpinClient {
                spin_ms: 8000,
                step_ms: 5,
            }),
            router: Router::Ephemeral,
            timeout_secs: 20,
            stem: "nros: core pin",
            accept: LINUX_CORE_PIN_MARKER,
            fallback: Some(LINUX_CORE_PIN_FALLBACK_MARKER),
            shape: AcceptOnly,
            note: "#260: sched_setaffinity(cpu 0) succeeds on any multi-core LINUX host",
        },
        (SD::EdfDeadline, MP::ZephyrNativeSim, ML::Rust) => {
            edf(build_zephyr_workspace_rust_realtime_entry)
        }
        (SD::EdfDeadline, MP::ZephyrNativeSim, ML::Cpp) => {
            edf(build_zephyr_workspace_cpp_realtime_entry)
        }
        (SD::EdfDeadline, MP::ZephyrNativeSim, ML::C) => {
            edf(build_zephyr_workspace_c_realtime_entry)
        }
        (SD::SporadicBudget, MP::NuttxArm, ML::Cpp) => Exec {
            resolver: || build_nuttx_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            boot: NuttxQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: sporadic budget",
            accept: NUTTX_SPORADIC_MARKER,
            fallback: Some(NUTTX_SPORADIC_FALLBACK_MARKER),
            // #260, and the reason declaring the arm is worth doing: the
            // arm/riscv defconfigs gained CONFIG_SCHED_SPORADIC=y in W5.9b, so
            // this cell measures a KERNEL-ACCEPTED budget. Asserting only
            // "accept OR fallback" let a regression to the fallback arm pass
            // green while #260 recorded the dim as covered.
            shape: AcceptOrFallback {
                expect: Arm::Accept,
            },
            note: "W5.9b defconfigs carry CONFIG_SCHED_SPORADIC=y: the kernel must ACCEPT",
        },
        (SD::SchedTaskPriority, MP::NuttxArm, ML::Rust) => Exec {
            resolver: || build_nuttx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: NuttxQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: sched task priority",
            accept: NUTTX_SCHED_TASK_PRIORITY_MARKER,
            fallback: None,
            // issue 0579 — BOTH sched tasks, named, with the priority each one
            // declares in `realtime-rust/src/demo_bringup/system.toml`:
            // `high` is sched_tasks[0] (the boot sched task, 110) and `low` is spawned
            // (100). Before W4 only `low` ever printed.
            shape: EachSchedTaskOrFailNote {
                sched_tasks: &[("high", 99), ("low", 98)],
                fail_marker: NUTTX_SCHED_TASK_PRIORITY_FAILED_MARKER,
            },
            note: "per-sched-task SCHED_FIFO priority applied for EVERY declaring sched task, \
                   boot sched task included (#579)",
        },
        (SD::SchedTaskPriority, MP::NuttxArm, ML::Cpp) => Exec {
            // Same bringup and the same two sched tasks as the Rust cell above — the
            // C/C++ arm of one board, so the expectations are identical by
            // construction rather than by a second table. If these ever have to
            // differ, the arms have diverged and that is the finding.
            resolver: || build_nuttx_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            boot: NuttxQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: sched task priority",
            accept: NUTTX_SCHED_TASK_PRIORITY_MARKER,
            fallback: None,
            shape: EachSchedTaskOrFailNote {
                sched_tasks: &[("high", 99), ("low", 98)],
                fail_marker: NUTTX_SCHED_TASK_PRIORITY_FAILED_MARKER,
            },
            note: "issue 0636 — the C arm reports per-sched-task priority too, boot sched task \
                   included; it applied them at pthread_create and printed nothing",
        },
        // issue 0636 — the FreeRTOS arm of the same rule, added WITH the seam
        // that made it assertable. Until then this kernel printed no
        // sched-task-priority marker in either language, so #579 was enforced on
        // NuttX alone and the boot task's missing adopt had nothing watching
        // it. Three sched tasks here, not two: `mid` declares a
        // `[tasks.mid.freertos] priority` where it declares no NuttX one, so
        // the FreeRTOS projection keeps all three.
        (SD::SchedTaskPriority, MP::FreertosMps2, ML::Cpp) => Exec {
            resolver: || build_freertos_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            boot: FreertosQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: sched task priority",
            accept: FREERTOS_SCHED_TASK_PRIORITY_MARKER,
            fallback: None,
            shape: EachSchedTaskOrFailNote {
                sched_tasks: &[("high", 3), ("mid", 2), ("low", 1)],
                fail_marker: FREERTOS_SCHED_TASK_PRIORITY_FAILED_MARKER,
            },
            note: "issue 0636 — every declaring sched task reports its RAW FreeRTOS priority, \
                   boot sched task included; the boot task adopted none at all before this",
        },
        (SD::SchedTaskPriority, MP::FreertosMps2, ML::C) => Exec {
            // Same seam TU (freertos_run_sched_tasks.c serves the C and C++ entries
            // alike) but a DIFFERENT bringup, and the sched task list follows the
            // bringup, not the seam: `realtime-c/src/demo_bringup` declares
            // only `high` and `low` — there is no `[tasks.mid]` there at all,
            // where `realtime-cpp` has one. Asserting the C++ cell's three
            // sched tasks here fails on a `mid` that was never emitted, which is a
            // broken expectation and not a dropped dim. Read the emitted
            // `__nros_sched_tasks[]` before changing either list.
            resolver: || build_freertos_workspace_c_realtime_entry().map(|p| p.to_path_buf()),
            boot: FreertosQemu,
            router: Router::Baked("0.0.0.0"),
            timeout_secs: 90,
            stem: "nros: sched task priority",
            accept: FREERTOS_SCHED_TASK_PRIORITY_MARKER,
            fallback: None,
            shape: EachSchedTaskOrFailNote {
                sched_tasks: &[("high", 3), ("low", 2)],
                fail_marker: FREERTOS_SCHED_TASK_PRIORITY_FAILED_MARKER,
            },
            note: "issue 0636 — the C entry shares the C++ entry's seam TU; its bringup \
                   declares two sched tasks, so two is the whole rule here",
        },
        (SD::PreemptThreshold, MP::ThreadxLinux, ML::Rust) => Exec {
            resolver: || build_threadx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: Native(NativeEnv::RustLogOnly),
            router: Router::Baked("127.0.0.1"),
            timeout_secs: 30,
            stem: THREADX_PREEMPT_MARKER,
            accept: THREADX_PREEMPT_MARKER,
            fallback: None,
            shape: StrictCountOne,
            note: "tx_thread_preemption_change applied for the one declaring sched task",
        },
        (SD::TimeSlice, MP::ThreadxLinux, ML::Rust) => Exec {
            resolver: || build_threadx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            boot: Native(NativeEnv::RustLogOnly),
            router: Router::Baked("127.0.0.1"),
            timeout_secs: 30,
            stem: THREADX_TIME_SLICE_MARKER,
            accept: THREADX_TIME_SLICE_MARKER,
            fallback: None,
            shape: StrictCountOne,
            note: "tx_thread_time_slice_change applied for the one declaring sched task",
        },
        // issue 1537 — the derived-sched-task Rust image on a lowered transport band
        // (`realtime-rust/src/derived_bringup`, `[image.zephyr_derived] env`).
        //
        // WHAT THIS CATCHES, MEASURED: with `nros::main!` reverted to the
        // Kconfig defaults projection, this image derives its sched tasks at 5 / 6 —
        // inside the transport band [4, 9] — and the boot report fires. Allocated
        // out of the image's own `.config` they land at 10 / 11 and the report
        // is silent. A default-band image would pass either way, which is why
        // the band is lowered.
        (SD::DerivedSchedTaskBelowTransport, MP::ZephyrNativeSim, ML::Rust) => Exec {
            resolver: build_zephyr_workspace_rust_realtime_derived_entry,
            boot: Zephyr,
            router: Router::Baked("127.0.0.1"),
            timeout_secs: 30,
            // The report's header: here the line whose ABSENCE is asserted.
            stem: ZEPHYR_SCHED_TASK_MEETS_TRANSPORT_MARKER,
            accept: ZEPHYR_SCHED_TASK_MEETS_TRANSPORT_MARKER,
            fallback: None,
            shape: ReportSilent {
                // One derived sched task per node: `derived-control_node` (100 Hz)
                // and `derived-telem_node` (10 Hz).
                sched_tasks: 2,
                // The node packages' OWN dispatch lines: ctrl_pkg names `high`
                // and telem_pkg `low` in their log text. Those are literals in
                // the node code, not the derived sched task names — which is fine,
                // because the claim is only that each node's sched task RAN.
                dispatching: &["high", "low"],
                dotconfig_line: "CONFIG_NROS_ZENOH_READ_PRIORITY=100",
                not_checked: ZEPHYR_SCHED_TASK_NOT_CHECKED_MARKER,
            },
            note: "issue 1537 — a DERIVED sched task on a lowered-band image must be allocated out \
                   of the image's .config (10/11), not the Kconfig defaults projection (5/6, \
                   inside the transport); a regression makes the boot report fire",
        },
        (d, p, l) => panic!(
            "sched_dims_applied_e2e: no execution mapping for {d:?}/{p:?}/{l:?} — add an \
             `exec_for` arm (phase-329 W2)"
        ),
    }
}

/// The three Zephyr EDF language arms share everything but the resolver.
fn edf(resolver: Resolver) -> Exec {
    Exec {
        resolver,
        boot: Boot::Zephyr,
        router: Router::Baked("127.0.0.1"),
        timeout_secs: 30,
        stem: ZEPHYR_EDF_DEADLINE_MARKER,
        accept: ZEPHYR_EDF_DEADLINE_MARKER,
        fallback: None,
        shape: Shape::StrictCountOne,
        note: "k_thread_deadline_set for exactly the one real_time deadline sched task (W5.5/W5.8)",
    }
}

/// The platform's canonical token, from the ONE place that owns the mapping.
///
/// This was a local `plat_str` match — a second spelling of
/// `PlatformId::fixture_tokens`, and it disagreed with it: `MP::Linux` printed
/// `posix` here while the SSoT says `linux`. `matrix.rs`'s own comment beside
/// that mapping warns about exactly this, calling a duplicate "two spellings of
/// one fact" (phase-401 W3).
///
/// Display-only — these labels feed `format!` and `unmet!` messages, never
/// fixture resolution — but a label that names a platform differently from
/// every other lane is how a reader learns the wrong token. Delegating also
/// makes a new `PlatformId` variant a compile error here rather than a silent
/// `"?"`.
fn plat_str(p: MP) -> &'static str {
    p.fixture_tokens()[0]
}
/// THE realtime-dim matrix consumer. Iterates every Runtime `SchedCell` and runs
/// each in one process, catching per-cell skips/failures so one missing fixture
/// never aborts the rest.
#[test]
fn sched_dims_applied() {
    let cells: Vec<&SchedCell> = sched_runtime_cells().collect();
    assert!(
        !cells.is_empty(),
        "matrix regression: no Runtime sched-dim cells"
    );

    // issue 2171 — one tally for every consolidated matrix test; a cell is
    // EXECUTED only when it ran, and a resolver's `[SKIPPED:lane]` is OUT OF
    // LANE. This file printed `17 cell(s) ran` for one.
    let mut tally = nros_tests::matrix_tally::Tally::new("sched_dims", "cell");
    for c in &cells {
        let label = format!("{:?}/{}/{}", c.dim, plat_str(c.platform), c.lang.as_str());
        // issue 0630 — narrow by LANE here, because no name filter can reach
        // inside one test. This is issue 0571's fix at its fifth site: that
        // issue found four consolidated matrix consumers that escape both
        // halves of `lane-filter.sh linux`, and phase-329 W2 had already
        // folded ten `*_applied.rs` files into this one, making it a fifth
        // nobody listed. Without this, a tier-1 host reaches the zephyr cells,
        // finds no west-built image, and — because `NROS_TEST_SCOPE` is set —
        // takes the gated-run branch and PANICS, so `just ci` cannot go green
        // on a host with no Zephyr workspace at all.
        //
        // The skip is keyed on the CELL'S PLATFORM, never on "the artifact is
        // missing" (issue 0445): an admitted platform whose fixture is absent
        // still fails exactly as hard.
        if !nros_tests::lane_scope::admits(c.platform) {
            tally.out_of_lane(
                &label,
                nros_tests::lane_scope::skip_note(c.platform, c.lang.as_str()),
            );
            continue;
        }
        tally.run(&label, || run_cell(c));
    }
    // issue 0571's other half: say what did NOT run, always.
    tally.finish();
}

/// issue 0260 / phase-356 W3 — say which arm the dim actually took.
///
/// The assertions above make the arm LOAD-BEARING; this makes it READABLE. A
/// reviewer asking "is the accept path exercised anywhere?" could previously
/// only answer by reading each consumer's `#ifdef`s and each fixture's
/// defconfig. One grep over a sweep now answers it:
///
/// ```text
/// cargo nextest run --success-output final -E 'test(sched_dims_applied)' \
///     | grep 'sched-dim arm:'
/// ```
///
/// Deliberately a plain `println!` on the SUCCESS path: nextest captures it and
/// shows it on failure always, on success with `--success-output`. The arm is
/// context for a human, not a second channel a gate should parse — the gate is
/// the `expect:` field.
fn report_arm(platform: &str, lang: &str, dim: SD, arm: &str) {
    println!("sched-dim arm: [{platform} {lang} {dim:?}] {arm}");
}

/// Boot one sched-dim cell and assert its dim is honored per the [`Shape`].
/// Panics with `[SKIPPED] …` on an unmet precondition; the caller classifies.
fn run_cell(cell: &SchedCell) {
    let platform = plat_str(cell.platform);
    let lang = cell.lang.as_str();
    let ex = exec_for(cell.dim, cell.platform, cell.lang);

    // issue 1729 — `require`, never a local `skip!`: an out-of-lane coordinate
    // already skips INSIDE the resolver (`[SKIPPED:lane]`), so an `Err` that
    // reaches here is about an IN-LANE fixture, and a STALE one laundered into
    // a skip let this test pass with the derived-sched-task cell never booted.
    let entry = (ex.resolver)().require(&format!("{platform} {lang} {:?} realtime", cell.dim));

    // Router: ephemeral (posix) or the allocator's baked RealtimeSchedTasks port.
    let router = match ex.router {
        Router::Ephemeral => ZenohRouter::start_unique()
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start: {e}")),
        Router::Baked(host) => {
            let port = port_of(cell.platform, cell.lang, MW::RealtimeSchedTasks);
            ZenohRouter::start_on(host, port)
                .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"))
        }
    };
    let timeout = Duration::from_secs(ex.timeout_secs);

    let fail_loud = || -> String {
        match ex.fallback {
            Some(fb) => format!(
                "[{platform} {lang} {:?}] boot produced NEITHER the accept marker (`{}`) NOR the \
                 fallback note (`{fb}`) — the dim was silently dropped (RFC-0052 fail-loud). {}",
                cell.dim, ex.accept, ex.note
            ),
            None => format!(
                "[{platform} {lang} {:?}] boot produced no `{}` marker — the dim was silently \
                 dropped (RFC-0052 fail-loud). {}",
                cell.dim, ex.accept, ex.note
            ),
        }
    };

    // Boot the guest and collect the log up to the wait target (`ex.stem`).
    // issue 0636 — what this cell must WAIT for is its assert shape, not the
    // stem. `wait_for_output_pattern` returns at the FIRST match and the arms
    // below then kill QEMU, so a per-sched-task rule ("each declaring sched task reports")
    // was reading a log cut right after tier one; later tiers appeared only
    // when they happened to land in the same buffer flush. Measured on the
    // freertos/cpp cell: `mid` missing in 2 of 8 runs with the sched task itself
    // perfectly healthy. A short read that reads as a dropped dim is the most
    // expensive kind of wrong, so the wait now names every marker it needs —
    // either arm per sched task, since a loud failure IS a report.
    let wait_groups: Vec<Vec<String>> = match ex.shape {
        Shape::EachSchedTaskOrFailNote {
            sched_tasks,
            fail_marker,
        } => sched_tasks
            .iter()
            .map(|(sched_task, prio)| {
                vec![
                    nros_tests::output::sched_task_priority_line(ex.accept, sched_task, *prio),
                    nros_tests::output::sched_task_priority_line(fail_marker, sched_task, *prio),
                ]
            })
            .collect(),
        // issue 1537 — wait for the sched tasks to RUN, not for the report: the
        // report is the line that must not appear, so waiting on it would
        // always time out on a passing image.
        Shape::ReportSilent {
            sched_tasks,
            dispatching,
            ..
        } => std::iter::once(vec![zephyr_multi_sched_task_entry_up_line(sched_tasks)])
            .chain(
                dispatching
                    .iter()
                    .map(|sched_task| vec![sched_task_dispatch_marker(sched_task)]),
            )
            .collect(),
        _ => vec![vec![ex.stem.to_string()]],
    };

    let log: String = match ex.boot {
        Boot::ZephyrQemuA53Smp => {
            // Issue 2113 -- ask for the emulator before booting, so a host
            // without one names the missing tool rather than failing the
            // spawn with a bare `No such file or directory`.
            if !nros_tests::qemu::is_qemu_aarch64_virt_available() {
                nros_tests::unmet!(
                    "[{platform} {lang}] qemu-system-aarch64 with the `virt` machine is not \
                     available, so the Zephyr qemu_cortex_a53 SMP image cannot boot. The \
                     `[tool.qemu]` store build has no aarch64 target; install the \
                     `qemu-system-aarch64` prereq (apt `qemu-system-arm`), or point \
                     QEMU_SYSTEM_AARCH64 at one (issue 2113)."
                );
            }
            let mut z = ZephyrProcess::start(&entry, ZephyrPlatform::QemuCortexA53Smp)
                .unwrap_or_else(|e| panic!("[{platform} {lang}] boot zephyr a53 smp: {e}"));
            let l = z.wait_for_pattern(ex.stem, timeout);
            z.kill();
            l
        }
        Boot::Zephyr => {
            let mut z = ZephyrProcess::start(&entry, ZephyrPlatform::NativeSim)
                .unwrap_or_else(|e| panic!("[{platform} {lang}] boot zephyr native_sim: {e}"));
            let l = if matches!(ex.shape, Shape::ReportSilent { .. }) {
                zephyr_wait_each(&mut z, &wait_groups, timeout)
            } else {
                z.wait_for_pattern(ex.stem, timeout)
            };
            z.kill();
            l
        }
        Boot::Native(ref env) => {
            let mut cmd = Command::new(&entry);
            match env {
                NativeEnv::SpinClient { spin_ms, step_ms } => {
                    cmd.env("RUST_LOG", "info")
                        .env("NROS_LOCATOR", router.locator())
                        .env("NROS_SESSION_MODE", "client")
                        .env("NROS_ENTRY_SPIN_MS", spin_ms.to_string())
                        .env("NROS_ENTRY_SPIN_STEP_MS", step_ms.to_string());
                }
                NativeEnv::RustLogOnly => {
                    cmd.env("RUST_LOG", "info");
                }
            }
            let mut g = ManagedProcess::spawn_image(cmd, "sched-dim-entry")
                .unwrap_or_else(|e| panic!("[{platform} {lang}] spawn entry: {e}"));
            let l = g.wait_for_output_pattern(ex.stem, timeout);
            g.kill();
            l.unwrap_or_else(|_| panic!("{}", fail_loud()))
        }
        Boot::NuttxQemu => {
            let mut q = QemuProcess::start_nuttx_virt(&entry, true)
                .unwrap_or_else(|e| panic!("[{platform} {lang}] boot NuttX QEMU: {e}"));
            let l = q.wait_for_output_each(&wait_groups, timeout);
            q.kill();
            l.unwrap_or_else(|_| panic!("{}", fail_loud()))
        }
        Boot::FreertosQemu => {
            let mut q = QemuProcess::start_mps2_an385_networked(&entry)
                .unwrap_or_else(|e| panic!("[{platform} {lang}] boot FreeRTOS QEMU: {e}"));
            let l = q.wait_for_output_each(&wait_groups, timeout);
            q.kill();
            l.unwrap_or_else(|_| panic!("{}", fail_loud()))
        }
    };

    // issues 0459/0460 — if the image never reached application code, say THAT
    // first. Every shape below names a missing marker, and a missing marker is
    // only evidence when something was running to emit it. Issue 0459 was
    // reported as a missing EDF marker for an image that produced four lines
    // total, which sent the investigation to the scheduler.
    let silence = nros_tests::output::runtime_silence_note(&log)
        .map(|n| format!("{n}\n  "))
        .unwrap_or_default();

    // Classify per the cell's assert shape.
    let accepted = log.contains(ex.accept);
    match ex.shape {
        Shape::AcceptOrFallback { expect } => {
            let fb = ex.fallback.map(|f| log.contains(f)).unwrap_or(false);

            // The RFC-0052 fail-loud contract first: SOMETHING must be said.
            // Kept as its own assert because "silently dropped" and "took the
            // wrong arm" are different bugs and want different messages.
            assert!(accepted || fb, "{silence}{}\nlog:\n{log}", fail_loud());

            // issue 0260 / phase-356 W3 — then WHICH arm. A cell that passes
            // identically under both arms cannot notice the accept path
            // regressing to the fallback, which is the hole this closes.
            let observed = match (accepted, fb) {
                (true, false) => Arm::Accept,
                (false, true) => Arm::Fallback,
                // Both arms in one log: some declaring sched task was honored and
                // another was not. Every fixture here is uniformly capable or
                // uniformly not, so this is not a state any current image can
                // reach — and if one does, it is a finding, not a pass.
                (true, true) => panic!(
                    "{silence}[{platform} {lang} {:?}] BOTH the accept marker (`{}`) and the \
                     fallback note (`{}`) appear — this image honored the dim for some sched tasks \
                     and not others, which no current fixture should do. Expected a uniform \
                     {}. {}\nlog:\n{log}",
                    cell.dim,
                    ex.accept,
                    ex.fallback.unwrap_or("<none>"),
                    expect.as_str(),
                    ex.note
                ),
                (false, false) => unreachable!("guarded by the fail-loud assert above"),
            };

            assert_eq!(
                observed,
                expect,
                "{silence}[{platform} {lang} {:?}] took the {} arm, expected {}. {}\n\
                 If this is a DELIBERATE capability change to the image (e.g. it gained SMP, \
                 or a defconfig knob moved), update this cell's `expect:` — do not widen the \
                 assert back to \"either arm\", which is what issue 0260 is about.\nlog:\n{log}",
                cell.dim,
                observed.as_str(),
                expect.as_str(),
                ex.note
            );

            report_arm(platform, lang, cell.dim, observed.as_str());
        }
        Shape::AcceptOnly => {
            assert!(
                accepted,
                "{silence}[{platform} {lang} {:?}] expected the ACCEPT marker (`{}`); saw \
                 fallback? {}\nlog:\n{log}",
                cell.dim, ex.accept, ex.note
            );
            report_arm(platform, lang, cell.dim, Arm::Accept.as_str());
        }
        Shape::StrictCountOne => {
            let hits = nros_tests::count_pattern(&log, ex.accept);
            assert_eq!(
                hits, 1,
                "{silence}[{platform} {lang} {:?}] expected exactly 1 `{}` (the single \
                 declaring sched task), saw {hits}. {}\nlog:\n{log}",
                cell.dim, ex.accept, ex.note
            );
            report_arm(platform, lang, cell.dim, Arm::Accept.as_str());
        }
        Shape::EachSchedTaskOrFailNote {
            sched_tasks,
            fail_marker,
        } => {
            // issue 0579 — assert per DECLARING SCHED TASK. Each sched task must produce
            // its own line naming its own declared priority, so neither a
            // sibling sched task's line nor a right-sched-task/wrong-value line satisfies
            // it.
            let missing: Vec<String> = sched_tasks
                .iter()
                .filter(|(sched_task, prio)| {
                    let ok =
                        nros_tests::output::sched_task_priority_line(ex.accept, sched_task, *prio);
                    let loud = nros_tests::output::sched_task_priority_line(
                        fail_marker,
                        sched_task,
                        *prio,
                    );
                    !log.contains(&ok) && !log.contains(&loud)
                })
                .map(|(sched_task, prio)| format!("`{sched_task}` prio={prio}"))
                .collect();
            assert!(
                missing.is_empty(),
                "{silence}[{platform} {lang} {:?}] {} of {} declaring sched tasks produced NEITHER \
                 `{}` NOR `{fail_marker}` with their own declared priority: {} — accepted and \
                 dropped (RFC-0052 fail-loud). {}\nlog:\n{log}",
                cell.dim,
                missing.len(),
                sched_tasks.len(),
                ex.accept,
                missing.join(", "),
                ex.note
            );

            // Per-SCHED-TASK dim, so there is no single arm: report the split. A
            // sweep where every sched task silently moved to the fail-note arm is a
            // real degrade that the assert above tolerates by design (it is
            // the fail-loud contract), and this is what makes it visible.
            let honored = sched_tasks
                .iter()
                .filter(|(sched_task, prio)| {
                    log.contains(&nros_tests::output::sched_task_priority_line(
                        ex.accept, sched_task, *prio,
                    ))
                })
                .count();
            report_arm(
                platform,
                lang,
                cell.dim,
                &format!(
                    "{honored}/{} sched tasks ACCEPT, {} FALLBACK",
                    sched_tasks.len(),
                    sched_tasks.len() - honored
                ),
            );
        }
        Shape::ReportSilent {
            sched_tasks,
            dispatching,
            dotconfig_line,
            not_checked,
        } => {
            // 1. The image is the one this cell claims. Read back from the
            //    BUILT `.config`, beside the image, not from the fragment: a
            //    fragment can be shadowed by a later one (Kconfig is last-wins,
            //    issue 0876), and only the merged file says what applied.
            let dotconfig = entry
                .parent()
                .map(|zephyr_dir| zephyr_dir.join(".config"))
                .unwrap_or_else(|| panic!("[{platform} {lang}] image path has no parent"));
            assert!(
                dotconfig_has_line(&dotconfig, dotconfig_line),
                "[{platform} {lang} {:?}] the built `{}` does not carry `{dotconfig_line}` — \
                 the image's transport band is NOT lowered, so its priority plan equals the \
                 Kconfig defaults projection and a silent report would prove nothing. Check \
                 the build's `Merged configuration` lines for the fragment. {}",
                cell.dim,
                dotconfig.display(),
                ex.note
            );

            // 2. The MULTI-SCHED-TASK entry ran, so the report was called — it runs
            //    in `run_sched_tasks` after the session opens and before this line.
            let up = zephyr_multi_sched_task_entry_up_line(sched_tasks);
            assert!(
                log.contains(&up),
                "{silence}[{platform} {lang} {:?}] no `{up}` line — the image did not run \
                 `ZephyrBoard::run_sched_tasks` over {sched_tasks} DERIVED sched tasks, so the transport report \
                 was never called and its silence proves nothing. Did `nros::main!` derive a \
                 table (it needs the contract AND each node's callback group), and did \
                 `nros build` enable nros-board-zephyr's `sched_tasks` feature for it? {}\nlog:\n{log}",
                cell.dim,
                ex.note
            );

            // 3. Every node's sched task dispatched.
            let not_run: Vec<&str> = dispatching
                .iter()
                .copied()
                .filter(|sched_task| !log.contains(&sched_task_dispatch_marker(sched_task)))
                .collect();
            assert!(
                not_run.is_empty(),
                "{silence}[{platform} {lang} {:?}] sched task(s) {not_run:?} never dispatched \
                 (no `{}` line) — the report is judged before any sched task runs, so an image \
                 that did not reach its sched tasks says nothing about it. {}\nlog:\n{log}",
                cell.dim,
                sched_task_dispatch_marker("<sched task>"),
                ex.note
            );

            // 4. The report had a band to judge against.
            assert!(
                !log.contains(not_checked),
                "{silence}[{platform} {lang} {:?}] the boot report says it did NOT check the \
                 sched tasks (`{not_checked}`): no transport task was recorded at an explicit \
                 priority, so its silence below would be vacuous. {}\nlog:\n{log}",
                cell.dim,
                ex.note
            );

            // 5. THE assertion.
            assert!(
                !accepted,
                "{silence}[{platform} {lang} {:?}] the Zephyr boot report FIRED \
                 (`{}`): a derived sched task ties or outranks this image's transport band. On \
                 this lowered-band image that is exactly what `nros::main!` produces when it \
                 allocates out of the Kconfig DEFAULTS projection instead of the image's own \
                 `.config` — issue 1537 regressed (see `zephyr_image_plan_from_env` in \
                 nros-macros). {}\nlog:\n{log}",
                cell.dim, ex.accept, ex.note
            );
            report_arm(
                platform,
                lang,
                cell.dim,
                "SILENT (derived sched tasks below the transport)",
            );
        }
    }
}

/// issue 1537 — wait until every group has at least one of its patterns in the
/// log, the image exits, or `timeout` passes; return the log either way.
///
/// `ZephyrProcess::wait_for_pattern` returns at ONE pattern, and a
/// `ReportSilent` cell needs several (each sched task's dispatch line) before its
/// absence assertion is worth making.
fn zephyr_wait_each(z: &mut ZephyrProcess, groups: &[Vec<String>], timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        // A short poll: `wait_for_pattern` hands back the log so far and keeps
        // the reader running, so the pattern named here is only what it polls
        // for, not the condition.
        let log = z.wait_for_pattern(&groups[0][0], Duration::from_millis(200));
        let done = groups
            .iter()
            .all(|g| g.iter().any(|p| log.contains(p.as_str())));
        if done || Instant::now() >= deadline || !z.is_running() {
            return log;
        }
    }
}

/// Whether a Kconfig `.config` carries `line` as a whole line. A missing file is
/// `false`, which the caller reports as the image not being the one it claims.
fn dotconfig_has_line(dotconfig: &Path, line: &str) -> bool {
    std::fs::read_to_string(dotconfig)
        .map(|text| text.lines().any(|l| l.trim() == line))
        .unwrap_or(false)
}

/// Issue 2018 -- a NuttX level that overruns its declared budget is throttled
/// by the KERNEL, and only by the kernel.
///
/// The `ws-realtime-{cpp,rust}` images declare `[tasks.high.nuttx]` budget
/// 5 ms per 10 ms, and their `high` member runs one tick in fifty for 8 ms on
/// NuttX. The assertions, from the guest console:
///
/// - the runner lowered the level's budget onto the level's own sched
///   context and handed it to the kernel (`enforced by the KERNEL`);
/// - the overrun happened, and the kernel's sporadic server demoted the
///   level's thread to its floor priority (`throttled by the KERNEL`);
/// - the level kept dispatching afterwards (the SECOND overrun, tick 75);
/// - the executor never skipped the level for want of budget (its
///   `sporadic budget exhausted` report is absent): one enforcer, not two.
#[test]
fn nuttx_level_budget_overrun_is_throttled_by_the_kernel() {
    type Resolve = fn() -> TestResult<PathBuf>;
    let cells: [(ML, Resolve, &str); 2] = [
        (
            ML::Cpp,
            || build_nuttx_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            "[ctrl] overran the level budget at tick=75 (",
        ),
        (
            ML::Rust,
            || build_nuttx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            "on_ctrl: overran the level budget at tick 75 (",
        ),
    ];
    for (lang, resolve, second_overrun) in cells {
        if !nros_tests::lane_scope::admits(MP::NuttxArm) {
            continue;
        }
        let entry = resolve().require(&format!("nuttx-arm {} realtime", lang.as_str()));
        let port = port_of(MP::NuttxArm, lang, MW::RealtimeSchedTasks);
        let _router = ZenohRouter::start_on("0.0.0.0", port)
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
        let groups: Vec<Vec<String>> = vec![
            vec![
                "nros: level budget sched_task=`high` 5000us/10000us enforced by the KERNEL".into(),
            ],
            vec!["nros: sporadic budget throttled by the KERNEL sched_task=`high`".into()],
            vec![second_overrun.into()],
        ];
        let mut q = QemuProcess::start_nuttx_virt(&entry, true)
            .unwrap_or_else(|e| panic!("[nuttx-arm {}] boot NuttX QEMU: {e}", lang.as_str()));
        // The absence check below means the whole run, not the window up to
        // the last marker: a wait returns only through its satisfying line
        // (issue 2816), so read what came after it before stopping the guest.
        let log = q
            .wait_for_output_each(&groups, Duration::from_secs(120))
            .map(|mut log| {
                log.push_str(&q.read_pending());
                log
            });
        q.kill();
        let log = log.unwrap_or_else(|e| {
            panic!(
                "[nuttx-arm {}] the overrunning level was not shown throttled by the \
                 kernel: {e}",
                lang.as_str()
            )
        });
        assert!(
            !log.contains("sporadic budget exhausted for"),
            "[nuttx-arm {}] the executor skipped a level the kernel already throttles \
             (two enforcers):\n{log}",
            lang.as_str()
        );
    }
}

/// Every FreeRTOS task's priority, as the image's boot census states it
/// (`nros: task census name=`<name>` prio=<n>`), in boot order.
fn freertos_task_census(log: &str) -> Vec<(String, u32)> {
    log.lines()
        .filter_map(|l| {
            let rest = l.split("nros: task census name=`").nth(1)?;
            let (name, tail) = rest.split_once("` prio=")?;
            let prio = tail.trim().parse().ok()?;
            Some((name.to_string(), prio))
        })
        .collect()
}

/// Every task's priority, as an image's boot census states it
/// (`nros: task census name=`<name>` prio=<n>`), in boot order.
fn task_census(log: &str) -> Vec<(String, u32)> {
    freertos_task_census(log)
}

/// The ThreadX-linux realtime image prints a thread census once every level
/// is up, and every thread in it is placed by the board's priority plan.
#[test]
fn threadx_thread_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::ThreadxLinux) {
        return;
    }
    let entry = build_threadx_workspace_rust_realtime_entry()
        .map(|p| p.to_path_buf())
        .require("threadx-linux rust realtime");
    let plan = PlanBands::board("packages/boards/nros-board-threadx-linux/nros-board.toml");
    let port = port_of(MP::ThreadxLinux, ML::Rust, MW::RealtimeSchedTasks);
    let _router = ZenohRouter::start_on("127.0.0.1", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let mut cmd = Command::new(&entry);
    cmd.env("RUST_LOG", "info");
    let mut g = ManagedProcess::spawn_image(cmd, "threadx-census")
        .unwrap_or_else(|e| panic!("[threadx-linux rust] spawn entry: {e}"));
    let log = g.wait_for_output_pattern("nros: task census done tasks=", Duration::from_secs(60));
    g.kill();
    let log = log.unwrap_or_else(|e| panic!("[threadx-linux rust] no thread census: {e}"));
    let census = task_census(&log);
    eprintln!("[threadx-linux rust] census: {census:?}");
    assert!(
        !census.is_empty(),
        "[threadx-linux rust] empty census:\n{log}"
    );
    let prio_of = |name: &str| {
        census
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("[threadx-linux rust] no `{name}` in {census:?}"))
    };
    let (app_lo, app_hi) = plan.band("pool.app");
    // The nsos-netx receive notifier blocks in a host `poll()`, which starves
    // every thread at or below its priority, so it sits below the pool.
    let notifier = prio_of("nsos-rx-notify");
    assert!(
        notifier > app_hi,
        "[threadx-linux rust] `nsos-rx-notify` at {notifier} is inside pool.app \
         [{app_lo}, {app_hi}]: a level there would never run ({})",
        plan.source
    );
    let mut undeclared = Vec::new();
    for (name, prio) in &census {
        if name == "nsos-rx-notify" {
            continue;
        }
        if !plan
            .bands
            .iter()
            .any(|(_, (lo, hi))| lo <= prio && prio <= hi)
        {
            undeclared.push((name.clone(), *prio));
        }
    }
    assert!(
        undeclared.is_empty(),
        "[threadx-linux rust] thread(s) at a priority no band of the plan holds ({}): \
         {undeclared:?}",
        plan.source
    );
    let (flo, fhi) = plan.band("reserved.foreign");
    let timer = prio_of("System Timer Thread");
    assert!(
        flo <= timer && timer <= fhi,
        "[threadx-linux rust] the kernel's timer thread at {timer} is outside \
         reserved.foreign [{flo}, {fhi}] ({})",
        plan.source
    );
}

/// Classify a census against a plan: every task falls in a band of it (the
/// kernel idle task named `idle` aside, which must be at 0), and each task in
/// `foreign` falls in `reserved.foreign`.
fn assert_census_placed(
    tag: &str,
    census: &[(String, u32)],
    plan: &PlanBands,
    idle: &str,
    foreign: &[&str],
) {
    assert!(!census.is_empty(), "[{tag}] empty census");
    let mut undeclared = Vec::new();
    for (name, prio) in census {
        if name == idle {
            assert_eq!(*prio, 0, "[{tag}] `{idle}` is not at 0");
            continue;
        }
        if !plan
            .bands
            .iter()
            .any(|(_, (lo, hi))| lo <= prio && prio <= hi)
        {
            undeclared.push((name.clone(), *prio));
        }
    }
    assert!(
        undeclared.is_empty(),
        "[{tag}] task(s) at a priority no band of the plan holds ({}): {undeclared:?}",
        plan.source
    );
    let (flo, fhi) = plan.band("reserved.foreign");
    for f in foreign {
        let prio = census
            .iter()
            .find(|(n, _)| n == f)
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("[{tag}] no `{f}` in {census:?}"));
        assert!(
            flo <= prio && prio <= fhi,
            "[{tag}] `{f}` at {prio} is outside reserved.foreign [{flo}, {fhi}] ({})",
            plan.source
        );
    }
}

/// The FreeRTOS POSIX simulator board shares the FreeRTOS platform's plan.
/// Its single-executor image prints the census once setup returns (the
/// runner's optional board hook). Before this board took 8 priorities, it ran
/// zenoh-pico's read task at 5 and the timer task at 9, neither where the
/// plan puts them.
#[test]
fn freertos_posix_task_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::FreertosPosix) {
        return;
    }
    let entry = build_freertos_posix_workspace_c_zenoh_entry()
        .map(|p| p.to_path_buf())
        .require("freertos-posix c zenoh entry");
    let port = port_of(MP::FreertosPosix, ML::C, MW::EntryPubsub);
    let _router = ZenohRouter::start_on("127.0.0.1", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let mut g = ManagedProcess::spawn_image(Command::new(&entry), "posix-census")
        .unwrap_or_else(|e| panic!("[freertos-posix c] spawn entry: {e}"));
    let log = g.wait_for_output_pattern("nros: task census done tasks=", Duration::from_secs(60));
    g.kill();
    let log = log.unwrap_or_else(|e| panic!("[freertos-posix c] no census: {e}"));
    let census = task_census(&log);
    eprintln!("[freertos-posix c] census: {census:?}");
    assert_census_placed(
        "freertos-posix c",
        &census,
        &PlanBands::freertos(),
        "IDLE",
        &["Tmr Svc"],
    );
}

/// The ThreadX riscv64 QEMU board shares the ThreadX platform's plan, and is
/// the board that runs NetX Duo: its IP and BSD socket threads, and the
/// kernel's timer thread, sit in `reserved.foreign`.
#[test]
fn threadx_riscv64_thread_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::ThreadxRiscv64) {
        return;
    }
    let entry = build_threadx_riscv64_workspace_c_entry()
        .map(|p| p.to_path_buf())
        .require("threadx-riscv64 c entry");
    let port = port_of(MP::ThreadxRiscv64, ML::C, MW::EntryPubsub);
    let _router = ZenohRouter::start_on("0.0.0.0", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let groups: Vec<Vec<String>> = vec![vec!["nros: task census done tasks=".into()]];
    let mut q = QemuProcess::start_riscv64_virt(&entry, 0)
        .unwrap_or_else(|e| panic!("[threadx-riscv64 c] boot QEMU: {e}"));
    let log = q.wait_for_output_each(&groups, Duration::from_secs(120));
    q.kill();
    let log = log.unwrap_or_else(|e| panic!("[threadx-riscv64 c] no census: {e}"));
    let census = task_census(&log);
    eprintln!("[threadx-riscv64 c] census: {census:?}");
    let plan = PlanBands::board("packages/boards/nros-board-threadx-linux/nros-board.toml");
    assert_census_placed(
        "threadx-riscv64 c",
        &census,
        &plan,
        "",
        &["System Timer Thread", "nros_ip", "BSD thread task"],
    );
}

/// The NuttX realtime images print a thread census once every level is up,
/// and every thread in it is placed by the board's priority plan.
#[test]
fn nuttx_thread_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::NuttxArm) {
        return;
    }
    type Resolve = fn() -> TestResult<PathBuf>;
    let cells: [(ML, Resolve, &str); 3] = [
        (
            ML::Rust,
            || build_nuttx_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            "rust",
        ),
        (
            ML::Cpp,
            || build_nuttx_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            "cpp",
        ),
        (
            ML::C,
            || build_nuttx_workspace_c_realtime_entry().map(|p| p.to_path_buf()),
            "c",
        ),
    ];
    let plan = PlanBands::board("packages/boards/nros-board-nuttx-qemu/nros-board.toml");
    for (lang, resolve, tag) in cells {
        let entry = resolve().require(&format!("nuttx-arm {tag} realtime"));
        let port = port_of(MP::NuttxArm, lang, MW::RealtimeSchedTasks);
        let _router = ZenohRouter::start_on("0.0.0.0", port)
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
        let groups: Vec<Vec<String>> = vec![vec!["nros: task census done tasks=".into()]];
        let mut q = QemuProcess::start_nuttx_virt(&entry, true)
            .unwrap_or_else(|e| panic!("[nuttx-arm {tag}] boot QEMU: {e}"));
        let log = q.wait_for_output_each(&groups, Duration::from_secs(120));
        q.kill();
        let log = log.unwrap_or_else(|e| panic!("[nuttx-arm {tag}] no thread census: {e}"));
        let census = task_census(&log);
        eprintln!("[nuttx-arm {tag}] census: {census:?}");
        assert!(!census.is_empty(), "[nuttx-arm {tag}] empty census:\n{log}");
        let mut undeclared = Vec::new();
        for (name, prio) in &census {
            // The kernel's idle task sits at 0, below the plan's range.
            if name == "Idle_Task" {
                assert_eq!(*prio, 0, "[nuttx-arm {tag}] Idle_Task is not at 0");
                continue;
            }
            if !plan
                .bands
                .iter()
                .any(|(_, (lo, hi))| lo <= prio && prio <= hi)
            {
                undeclared.push((name.clone(), *prio));
            }
        }
        assert!(
            undeclared.is_empty(),
            "[nuttx-arm {tag}] thread(s) at a priority no band of the plan holds ({}): \
             {undeclared:?}",
            plan.source
        );
        // The kernel's work queues sit in the measured foreign band, never in
        // the pool a level is allocated from.
        let (flo, fhi) = plan.band("reserved.foreign");
        for foreign in ["lpwork", "hpwork"] {
            let prios: Vec<u32> = census
                .iter()
                .filter(|(n, _)| n == foreign)
                .map(|(_, p)| *p)
                .collect();
            assert!(
                !prios.is_empty(),
                "[nuttx-arm {tag}] no `{foreign}` in {census:?}"
            );
            for prio in prios {
                assert!(
                    flo <= prio && prio <= fhi,
                    "[nuttx-arm {tag}] `{foreign}` at {prio} is outside reserved.foreign \
                     [{flo}, {fhi}] ({})",
                    plan.source
                );
            }
        }
    }
}

/// The NuttX riscv realtime images share the NuttX board's plan.
#[test]
fn nuttx_riscv_thread_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::NuttxRiscv) {
        return;
    }
    type Resolve = fn() -> TestResult<PathBuf>;
    let cells: [(ML, Resolve, &str); 3] = [
        (
            ML::Rust,
            || build_nuttx_riscv_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            "rust",
        ),
        (
            ML::Cpp,
            || build_nuttx_riscv_workspace_cpp_realtime_entry().map(|p| p.to_path_buf()),
            "cpp",
        ),
        (
            ML::C,
            || build_nuttx_riscv_workspace_c_realtime_entry().map(|p| p.to_path_buf()),
            "c",
        ),
    ];
    let plan = PlanBands::board("packages/boards/nros-board-nuttx-qemu/nros-board.toml");
    for (lang, resolve, tag) in cells {
        let tag = format!("nuttx-riscv {tag}");
        let entry = resolve().require(&format!("{tag} realtime"));
        let port = port_of(MP::NuttxRiscv, lang, MW::RealtimeSchedTasks);
        let _router = ZenohRouter::start_on("0.0.0.0", port)
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
        let groups: Vec<Vec<String>> = vec![vec!["nros: task census done tasks=".into()]];
        let mut q = QemuProcess::start_nuttx_riscv(&entry, true)
            .unwrap_or_else(|e| panic!("[{tag}] boot QEMU: {e}"));
        let log = q.wait_for_output_each(&groups, Duration::from_secs(120));
        q.kill();
        let log = log.unwrap_or_else(|e| panic!("[{tag}] no thread census: {e}"));
        let census = task_census(&log);
        eprintln!("[{tag}] census: {census:?}");
        assert_census_placed(&tag, &census, &plan, "Idle_Task", &["lpwork", "hpwork"]);
    }
}

/// The FreeRTOS realtime images print a task census once every level is up,
/// and every task in it is placed by the FreeRTOS priority plan.
///
/// FreeRTOS has no procfs, so the image states its own tasks; this is the
/// measurement behind the plan's `reserved.foreign` band. Every task's
/// priority falls in a band of the plan (the kernel's IDLE task at 0 aside),
/// and the two tasks nano-ros does not create, lwIP's `tcpip_thread` and the
/// kernel's timer service task, fall in `reserved.foreign`. Before the band,
/// the timer service task sat at 2, inside the application pool.
#[test]
fn freertos_task_census_is_placed_by_the_priority_plan() {
    if !nros_tests::lane_scope::admits(MP::FreertosMps2) {
        return;
    }
    type Resolve = fn() -> TestResult<PathBuf>;
    let cells: [(ML, Resolve, &str); 2] = [
        (
            ML::Rust,
            || build_freertos_workspace_rust_realtime_entry().map(|p| p.to_path_buf()),
            "rust",
        ),
        (
            ML::C,
            || build_freertos_workspace_c_realtime_entry().map(|p| p.to_path_buf()),
            "c",
        ),
    ];
    let plan = PlanBands::freertos();
    for (lang, resolve, tag) in cells {
        let entry = resolve().require(&format!("freertos-mps2 {tag} realtime"));
        let port = port_of(MP::FreertosMps2, lang, MW::RealtimeSchedTasks);
        let _router = ZenohRouter::start_on("0.0.0.0", port)
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
        let groups: Vec<Vec<String>> = vec![vec!["nros: task census done tasks=".into()]];
        let mut q = QemuProcess::start_mps2_an385_networked(&entry)
            .unwrap_or_else(|e| panic!("[freertos-mps2 {tag}] boot QEMU: {e}"));
        let log = q.wait_for_output_each(&groups, Duration::from_secs(120));
        q.kill();
        let log = log.unwrap_or_else(|e| panic!("[freertos-mps2 {tag}] no task census: {e}"));
        let census = freertos_task_census(&log);
        eprintln!("[freertos-mps2 {tag}] census: {census:?}");
        assert!(
            !census.is_empty(),
            "[freertos-mps2 {tag}] empty census:\n{log}"
        );
        let mut undeclared = Vec::new();
        for (name, prio) in &census {
            // The kernel's idle task sits at 0, below every plan's range.
            if name == "IDLE" {
                assert_eq!(*prio, 0, "[freertos-mps2 {tag}] IDLE is not at 0");
                continue;
            }
            let in_band = plan
                .bands
                .iter()
                .any(|(_, (lo, hi))| lo <= prio && prio <= hi);
            if !in_band {
                undeclared.push((name.clone(), *prio));
            }
        }
        assert!(
            undeclared.is_empty(),
            "[freertos-mps2 {tag}] task(s) at a priority no band of the plan holds \
             ({}): {undeclared:?}",
            plan.source
        );
        // The tasks nano-ros does not create sit in the measured foreign band,
        // never in the pool an application level is allocated from.
        let (flo, fhi) = plan.band("reserved.foreign");
        for foreign in ["tcpip_thread", "Tmr Svc"] {
            let prio = census
                .iter()
                .find(|(n, _)| n == foreign)
                .map(|(_, p)| *p)
                .unwrap_or_else(|| panic!("[freertos-mps2 {tag}] no `{foreign}` in {census:?}"));
            assert!(
                flo <= prio && prio <= fhi,
                "[freertos-mps2 {tag}] `{foreign}` at {prio} is outside reserved.foreign \
                 [{flo}, {fhi}] ({})",
                plan.source
            );
        }
    }
}

/// A port's priority plan, read from its descriptor: every `reserved.*` and
/// `pool.*` band by its key.
struct PlanBands {
    source: &'static str,
    bands: Vec<(String, (u32, u32))>,
}

impl PlanBands {
    /// The FreeRTOS platform's plan (`[priority_plan]`).
    fn freertos() -> Self {
        Self::load(
            "packages/platform/nros-platform-freertos/nros-platform.toml",
            &["priority_plan"],
        )
    }

    /// A board's own plan (`[board.priority_plan]`).
    fn board(source: &'static str) -> Self {
        Self::load(source, &["board", "priority_plan"])
    }

    fn load(source: &'static str, path: &[&str]) -> Self {
        let text = std::fs::read_to_string(nros_tests::project_root().join(source))
            .unwrap_or_else(|e| panic!("read {source}: {e}"));
        let doc: toml::Table = text
            .parse()
            .unwrap_or_else(|e| panic!("parse {source}: {e}"));
        let mut plan = &doc;
        for key in path {
            // A board descriptor is `[[board]]`, an array of tables, and
            // `[board.priority_plan]` belongs to its (one) element.
            plan = plan
                .get(*key)
                .and_then(|v| match v {
                    toml::Value::Array(a) => a.last().and_then(|e| e.as_table()),
                    other => other.as_table(),
                })
                .unwrap_or_else(|| panic!("{source}: no [{}]", path.join(".")));
        }
        let mut bands = Vec::new();
        for group in ["reserved", "pool"] {
            let Some(t) = plan.get(group).and_then(|v| v.as_table()) else {
                continue;
            };
            for (k, v) in t {
                let pair = v
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some((a[0].as_integer()? as u32, a[1].as_integer()? as u32)));
                if let Some(p) = pair {
                    bands.push((format!("{group}.{k}"), p));
                }
            }
        }
        Self { source, bands }
    }

    fn band(&self, key: &str) -> (u32, u32) {
        self.bands
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, b)| *b)
            .unwrap_or_else(|| panic!("{}: no `{key}` band", self.source))
    }
}
