//! phase-295 W3.b — THE realtime-sched-tasks matrix consumer (RFC-0051).
//!
//! Consolidates the 15 per-cell `realtime_sched_tasks_*` files into one
//! parametrized test over the `Workload::RealtimeSchedTasks` cells of the test
//! matrix (`nros_tests::matrix`): every cell deploys a `ws-realtime-*`
//! workspace whose `system.toml` maps two callback groups onto two priority
//! sched tasks (`[tasks.high]` 10 ms `/ctrl` timer, `[tasks.low]` 100 ms `/telem`
//! timer — RFC-0015 Model 1, `run_sched_tasks`), then proves BOTH sched tasks are
//! scheduled at their declared cadences.
//!
//! Two observation styles, preserved from the per-cell files:
//! - **Observer cells** (native / zephyr / nuttx): two `int32-sink`
//!   subscribers on `/ctrl` + `/telem` receive cross-process through a
//!   zenoh router (issue 0096 — an entry's own nodes can't observe each
//!   other in-image). Anchor on the SLOW sched task (5 telem receives ≈ 0.5 s+
//!   elapsed), then require the 10 ms sched task to have outrun the 100 ms sched task.
//!   The per-cell [`Proof`] keeps each lane's historical assertion:
//!   `CounterRatio3x` (#158 deterministic payload-counter proof, robust to
//!   delivery batching), `CountRatio3x` (native C/C++ sample-count ≥3×),
//!   `CountStrict` (zephyr strictly-more margin).
//! - **Serial-tick cells** (freertos/mps2-an385): no host observers — each
//!   sched task node prints `[<sched_task>] tick=N` on the QEMU serial console ONLY
//!   when its publish succeeds. The C++ cell runs a THIRD `[aux]` mid sched task
//!   (50 ms) spawned BY a spawned sched task: its tick is the #144 chained-spawn
//!   regression signal (the pre-fix loop-spawn race left aux's publisher
//!   write filter closed).
//!
//! Cell nuances carried over (see each case's `note`): the native
//! cpp_rclcpp cell is the issue-0124 proof that IS-A-node rclcpp-shape
//! components land on their sched task via the phase-272 `node_name →
//! sched_context` table; the nuttx cells pin `NuttxBoard::run_sched_tasks`
//! (pthread per sched task, phase-281/285/#199); the zephyr cells pin
//! `ZephyrBoard::run_sched_tasks` (k_thread per sched task, phase-276/281).
//!
//! Sched task *priority* preemption is advisory on native — the assertions prove
//! per-sched-task scheduling at the declared periods, not preemption.
//!
//! Isolation (phase-295 W4): every embedded cell's `port` is the ONE
//! allocator's `RealtimeSchedTasks` number (`nros_tests::alloc::port_of`) — the
//! SAME formula the fixture bakers use (`examples/fixtures.toml` rows, the
//! west lane) — so router and baked locator can never disagree by hand.
//! `None` = native ephemeral isolation.
//!
//! Run with: `cargo nextest run -p nros-tests --test realtime_sched_tasks_e2e`
//! (filter one platform: `-E 'binary(realtime_sched_tasks_e2e) and test(zephyr)'`).
//!
//! Build first, or every cell is an `[UNMET PRECONDITION]`. The one test walks
//! EVERY cell, so it needs every platform's realtime rows, and the native
//! cells need more than their own workspace rows: the `int32-sink` observer
//! bin and the native c, cpp, cpp-rclcpp and derived realtime entries, which
//! `just build-test-fixtures lane=linux` builds. The RTOS rows come from their
//! platform's own builder (`just zephyr build-fixtures`, `just nuttx
//! build-fixtures`, `scripts/build/workspace-fixtures-build.sh` for freertos
//! and threadx-linux). Building only the `*-realtime` workspace rows by id
//! leaves the native observers out.

use nros_tests::{
    TestResult,
    alloc::port_of,
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, ZenohRouter, ZephyrPlatform, ZephyrProcess,
        build_freertos_workspace_c_realtime_entry, build_freertos_workspace_cpp_realtime_entry,
        build_freertos_workspace_rust_realtime_entry, build_native_workspace_c_realtime_entry,
        build_native_workspace_cpp_derived_sched_tasks_entry,
        build_native_workspace_cpp_levels_entry, build_native_workspace_cpp_rclcpp_realtime_entry,
        build_native_workspace_cpp_realtime_entry,
        build_native_workspace_rust_realtime_derived_entry,
        build_native_workspace_rust_realtime_entry, build_nuttx_riscv_workspace_c_realtime_entry,
        build_nuttx_riscv_workspace_cpp_realtime_entry,
        build_nuttx_riscv_workspace_rust_realtime_entry, build_nuttx_workspace_c_realtime_entry,
        build_nuttx_workspace_cpp_realtime_entry, build_nuttx_workspace_rust_realtime_entry,
        build_threadx_workspace_rust_realtime_entry, build_zephyr_workspace_c_realtime_entry,
        build_zephyr_workspace_cpp_derived_sched_tasks_entry,
        build_zephyr_workspace_cpp_levels_entry, build_zephyr_workspace_cpp_realtime_entry,
        build_zephyr_workspace_rust_realtime_entry, build_zephyr_workspace_rust_realtime_entry_a53,
        build_zephyr_workspace_rust_realtime_entry_a53_debug,
        build_zephyr_workspace_rust_realtime_entry_mps2, freertos, is_qemu_available,
        require_zenohd,
    },
    levels::{activations, level_order_verdict, preemption_counts, release_grid_verdict},
    matrix::{
        Cell as MCell, Consumer, Lang as ML, PlatformId as MP, Tier as MT, Workload as MW,
        consumer_of,
    },
};
use std::{path::PathBuf, process::Command, time::Duration};

// =============================================================================
// Cell table types
// =============================================================================

/// How the cell's guest boots (and which skip preconditions apply).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Boot {
    /// Host-native entry process (`nros::main!` hosted spin, ephemeral router).
    Native,
    /// Zephyr native_sim image (west-lane fixture; skips when absent).
    ZephyrNativeSim,
    /// GitHub #6753 -- a Zephyr image on a QEMU target with an MPU stack guard
    /// (slirp gateway 10.0.2.2 -> host router), where a Rust level runs on the
    /// shim's pool slot: `qemu_cortex_a53/smp` (64-bit) or `mps2/an385`
    /// (32-bit). Observed on the serial console.
    ZephyrQemu(ZephyrQemuTarget),
    /// NuttX QEMU arm-virt guest (slirp gateway 10.0.2.2 → host router).
    NuttxArm,
    /// NuttX QEMU rv-virt riscv32 guest (slirp, `-icount`).
    NuttxRiscv,
    /// FreeRTOS QEMU mps2-an385 guest (static lwIP on QEMU's own SLIRP
    /// network; observed via serial ticks, no host subscribers).
    FreertosMps2,
    /// ThreadX-Linux hosted simulation (phase-297 W5): a host process like
    /// [`Boot::Native`] (pthread-backed ThreadX, NSOS host sockets), but the
    /// fixture bakes the allocator locator, so the router runs on the cell's
    /// `port` instead of an ephemeral one.
    ThreadxLinux,
    /// GitHub #7064 -- the FreeRTOS POSIX simulator: a host process whose
    /// tasks are pthreads the FreeRTOS scheduler runs one at a time, on the
    /// image's baked loopback locator. Observed on its own output.
    FreertosPosix,
    /// GitHub #7064 -- FreeRTOS on QEMU mps3-an536 (Cortex-R52), on QEMU's
    /// user network (the guest dials the router at 10.0.2.2). Observed on its
    /// serial console.
    FreertosAn536,
}

/// GitHub #6753 -- which QEMU target a [`Boot::ZephyrQemu`] row boots.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ZephyrQemuTarget {
    A53Smp,
    Mps2An385,
}

/// The per-cell assertion, preserved 1:1 from the pre-consolidation files.
#[derive(Copy, Clone, Debug)]
enum Proof {
    /// #158 deterministic proof: each sched task publishes a MONOTONIC counter,
    /// so its highest delivered value = how many times ITS OWN timer fired
    /// (robust to zenoh delivery batching/drops). Assert `telem_max > 0`
    /// and `ctrl_max ≥ 3 × telem_max` (10 ms vs 100 ms ⇒ ~10×).
    CounterRatio3x,
    /// Sample-count proof (native C/C++/rclcpp historical form): after the
    /// 5-sample telem anchor, `ctrl_n ≥ 3 × telem_n`.
    CountRatio3x,
    /// Zephyr strictly-more margin: `ctrl_n > telem_n` — proves the high
    /// sched task runs FASTER while staying robust to native_sim NSOS jitter and
    /// zenoh delivery batching (the anchor already proves the low sched task).
    CountStrict,
    /// FreeRTOS serial proof: each listed sched task's `[<sched_task>] tick=` marker
    /// must appear on the QEMU serial console (publish-gated prints).
    SerialTicks(&'static [&'static str]),
    /// issue 0636 gap 2 — serial-console proof for a RUST cell on a lane with
    /// no host observers. Each named sched task must print its dispatch marker
    /// (`nros_tests::output::sched_task_dispatch_marker`), which the Rust realtime
    /// nodes emit on their first successful publish. `SerialTicks` cannot be
    /// reused: those nodes deliberately print no per-tick line (issue 0572 —
    /// the 10 ms sched task would swamp the console).
    SerialDispatch(&'static [&'static str]),
    /// issue 1575 — native_sim CONSOLE proof for a DERIVED-sched-task image whose
    /// nodes publish no `/ctrl`/`/telem` pair for observers to count: each
    /// named node must print its `[<node>] tick=` marker at least twice
    /// (`tick=1`), under a router, so every derived sched task was spawned AND keeps
    /// running. Order-independent — [`ZephyrProcess::wait_for_pattern`]
    /// returns the whole accumulated console, so no marker can be consumed.
    ///
    /// Issue 1733 — on [`Boot::Native`] too: the entry runs to its
    /// `NROS_ENTRY_SPIN_MS` bound and the whole output is read, and a native
    /// row also fails on any `setup FAILED` line, because a sched task that lost its
    /// setup is exactly what this image did on every boot.
    ConsoleTicks(&'static [&'static str]),
    /// phase-509 P9 (RFC-0108 D3) -- native_sim CONSOLE proof of the
    /// PREEMPTION ORDER of a three-level image (`levels-cpp`): a more urgent
    /// level's marker prints inside a less urgent level's `begin=`/`end=`
    /// pair (its worker preempted that callback mid-run), never the reverse,
    /// and each spawned level's worker runs on the derived stack.
    LevelOrder,
    /// phase-509 P10 -- a level image on a multi-core HOST (`levels-cpp`'s
    /// linux image): the levels' threads run in parallel there, so the
    /// preemption ORDER is not observable; the bounded run's whole output
    /// must show every level's node running (its `[<node>] tick=` or
    /// `begin=` marker, twice), each node's own launch parameter, the runner
    /// opening one executor for all three levels, and no level failing the
    /// boot.
    LevelsRun,
}

type Resolver = fn() -> TestResult<PathBuf>;

/// `derived-sched-tasks-cpp`'s four components, one derived sched task each — the nodes
/// whose `[<node>] tick=` markers both of its cells read.
const DERIVED_SCHED_TASKS_CPP_NODES: &[&str] = &[
    "mrm_emergency_stop_operator",
    "mrm_comfortable_stop_operator",
    "stop_mode_operator",
    "mrm_handler",
];

/// phase-509 P9 -- `levels-cpp`'s spawned levels (the boot level runs on
/// `main()`): their derived sched task names, most urgent first.
const LEVELS_CPP_SPAWNED: &[&str] = &["derived-urgent", "derived-middle"];

/// phase-509 P9b -- the launch parameter each level's node carries
/// (`levels-cpp`'s system.launch.xml) and prints as it reads it.
const LEVELS_CPP_PARAMS: &[(&str, i64)] = &[("urgent", 100), ("middle", 101), ("lazy", 102)];

/// phase-509 P9 -- the stack a `levels-cpp` level derives with the Kconfig
/// defaults: no member states one, so `NROS_LEVEL_STACK_BYTES(0)` is the
/// per-callback default (16384 - 13312) plus the worker frame (13312).
const LEVELS_CPP_DERIVED_STACK: u32 = 16_384;

/// The per-cell EXECUTION data for one realtime-sched-tasks matrix cell. The
/// coordinate lives in `matrix::Cell`; this carries the boot/resolver/proof.
/// A coordinate may yield MORE than one `Exec` — the `(Linux, Cpp)` cell runs
/// both the component-shape and the #124 rclcpp-shape entry, a sub-variant the
/// matrix's `(platform, lang)` axes cannot distinguish (hence [`exec_for`]
/// returns a `Vec`). `label` is the display lang, so failure messages tell the
/// two `cpp` variants apart.
struct Exec {
    label: &'static str,
    resolver: Resolver,
    /// Baked router port — the allocator's number for the cell's coordinate.
    /// `None` = ephemeral (native).
    port: Option<u16>,
    boot: Boot,
    proof: Proof,
    /// Provenance / nuance — folded into failure messages so a red cell
    /// still names the seam it pins.
    note: &'static str,
}

/// Map a RealtimeSchedTasks coordinate to its execution row(s). Non-native cells
/// carry the allocator's baked port; `(Linux, Cpp)` returns two rows, the
/// component and rclcpp shapes. An unmapped coordinate is a HARD panic
/// (phase-329 W1: a new RealtimeSchedTasks cell must wire its boot here).
fn exec_for(platform: MP, lang: ML) -> Vec<Exec> {
    let port = if matches!(platform, MP::Linux) {
        None
    } else {
        Some(port_of(platform, lang, MW::RealtimeSchedTasks))
    };
    match (platform, lang) {
        (MP::Linux, ML::Rust) => vec![
            Exec {
                label: "rust",
                resolver: linux_rust_entry,
                port,
                boot: Boot::Native,
                proof: Proof::CounterRatio3x,
                note: "phase-263 B2 `nros::main!` run_sched_tasks (RFC-0032 §5); #158 counter proof",
            },
            Exec {
                label: "rust-derived",
                resolver: linux_rust_derived_entry,
                port,
                boot: Boot::Native,
                proof: Proof::CounterRatio3x,
                note: "issue 1733: derived_bringup — two sched tasks DERIVED from the contract, each \
                       arming a /diagnostics reporter; a pool sized for one reporter lost the \
                       control sched task (`/ctrl` silent) on every boot",
            },
        ],
        (MP::Linux, ML::C) => vec![Exec {
            label: "c",
            resolver: linux_c_entry,
            port,
            boot: Boot::Native,
            proof: Proof::CountRatio3x,
            note: "phase-269 W4 C sched-context (nros_cpp_create_sched_context + node_create_ex)",
        }],
        (MP::Linux, ML::Cpp) => vec![
            Exec {
                label: "cpp",
                resolver: linux_cpp_entry,
                port,
                boot: Boot::Native,
                proof: Proof::CountRatio3x,
                note: "phase-269 W4 C++ configure-shape sched-context (NodeBuilder::sched())",
            },
            Exec {
                label: "cpp-rclcpp",
                resolver: linux_cpp_rclcpp_entry,
                port,
                boot: Boot::Native,
                proof: Proof::CountRatio3x,
                note: "issue 0124 / phase-272 W3: IS-A-node rclcpp-shape components bind via the \
                       node_name → sched_context table at Executor::node_builder — a miss here \
                       means rclcpp-shape nodes lost their sched task again",
            },
            Exec {
                label: "cpp-levels",
                resolver: linux_cpp_levels_entry,
                port,
                boot: Boot::Native,
                proof: Proof::LevelsRun,
                note: "phase-509 P10: levels-cpp on the host — three levels, worker threads \
                       over one executor (nros_board_native_run_levels_in)",
            },
            Exec {
                label: "cpp-derived",
                resolver: linux_cpp_derived_entry,
                port,
                boot: Boot::Native,
                proof: Proof::ConsoleTicks(DERIVED_SCHED_TASKS_CPP_NODES),
                note: "issue 1733: derived-sched-tasks-cpp — four DERIVED sched tasks, three spawned at once \
                       over one session, each arming a /diagnostics reporter: lost 2-3 sched tasks \
                       per boot to NROS_ZENOH_MAX_PUBLISHERS sized for one reporter",
            },
        ],
        (MP::ZephyrNativeSim, ML::Rust) => vec![
            Exec {
                label: "rust",
                resolver: build_zephyr_workspace_rust_realtime_entry,
                port,
                boot: Boot::ZephyrNativeSim,
                proof: Proof::CountStrict,
                note: "phase-276 W2 / #128 half 2: ZephyrBoard::run_sched_tasks (RFC-0015 Model 1)",
            },
            // GitHub #6753 -- the same image where the level thread runs on the
            // shim's pool slot, which must hold the Rust runner's frame. Both
            // overflowed the old 16 KiB slot during setup.
            Exec {
                label: "rust-a53",
                resolver: build_zephyr_workspace_rust_realtime_entry_a53,
                port,
                boot: Boot::ZephyrQemu(ZephyrQemuTarget::A53Smp),
                proof: Proof::SerialDispatch(&["high", "low"]),
                note: "#6753: a 64-bit Rust level on the pool slot (frame 78,840 B)",
            },
            // GitHub #6785 -- the same board built from the native_sim
            // image's configuration (connection manager, net shell,
            // CONFIG_DEBUG): Zephyr stacks sized for 32-bit overflowed, and
            // the shell owning the UART hid the fault.
            Exec {
                label: "rust-a53-debug",
                resolver: build_zephyr_workspace_rust_realtime_entry_a53_debug,
                port,
                boot: Boot::ZephyrQemu(ZephyrQemuTarget::A53Smp),
                proof: Proof::SerialDispatch(&["high", "low"]),
                note: "#6785: 64-bit Zephyr stacks at -Og behind a shell (main 43,536 B)",
            },
            Exec {
                label: "rust-mps2",
                resolver: build_zephyr_workspace_rust_realtime_entry_mps2,
                port,
                boot: Boot::ZephyrQemu(ZephyrQemuTarget::Mps2An385),
                proof: Proof::SerialDispatch(&["high", "low"]),
                note: "#6753: a 32-bit Rust level on the pool slot (frame 56,072 B)",
            },
        ],
        (MP::ZephyrNativeSim, ML::Cpp) => vec![
            Exec {
                label: "cpp",
                resolver: build_zephyr_workspace_cpp_realtime_entry,
                port,
                boot: Boot::ZephyrNativeSim,
                proof: Proof::CountStrict,
                note: "phase-281 W3b: first full west link + runtime proof of the run_sched_tasks seam",
            },
            Exec {
                label: "cpp-derived",
                resolver: build_zephyr_workspace_cpp_derived_sched_tasks_entry,
                port,
                boot: Boot::ZephyrNativeSim,
                proof: Proof::ConsoleTicks(DERIVED_SCHED_TASKS_CPP_NODES),
                note: "issue 1575: derived-sched-tasks-cpp — four sched tasks DERIVED from the contract \
                       (no authored [tasks.*]); the image issue 1551 ran the heap dry on",
            },
            Exec {
                label: "cpp-levels",
                resolver: build_zephyr_workspace_cpp_levels_entry,
                port,
                boot: Boot::ZephyrNativeSim,
                proof: Proof::LevelOrder,
                note: "phase-509 P9: levels-cpp — three preemption levels, one worker each \
                       over the core's scheduler, on derived stacks",
            },
        ],
        (MP::ZephyrNativeSim, ML::C) => vec![Exec {
            label: "c",
            resolver: build_zephyr_workspace_c_realtime_entry,
            port,
            boot: Boot::ZephyrNativeSim,
            proof: Proof::CountStrict,
            note: "phase-281 W3c: C nodes over the shared ZephyrBoard::run_sched_tasks glue",
        }],
        (MP::NuttxArm, ML::Cpp) => vec![Exec {
            label: "cpp",
            resolver: nuttx_cpp_entry,
            port,
            boot: Boot::NuttxArm,
            proof: Proof::CounterRatio3x,
            note: "phase-281 W3-nuttx: NuttxBoard::run_sched_tasks (commit 37cfaf728)",
        }],
        (MP::NuttxArm, ML::C) => vec![Exec {
            label: "c",
            resolver: nuttx_c_entry,
            port,
            boot: Boot::NuttxArm,
            proof: Proof::CounterRatio3x,
            note: "phase-281 W3-nuttx: pure-C lane over NuttxBoard::run_sched_tasks",
        }],
        (MP::NuttxArm, ML::Rust) => vec![Exec {
            label: "rust",
            resolver: nuttx_rust_entry,
            port,
            boot: Boot::NuttxArm,
            proof: Proof::CounterRatio3x,
            note: "phase-281 W3-nuttx: QemuArmVirt::run_sched_tasks (a level worker per sched task, issue 2016), \
                   the cell that completed the 12-cell Model-1 matrix",
        }],
        (MP::NuttxRiscv, ML::Rust) => vec![Exec {
            label: "rust",
            resolver: nuttx_riscv_rust_entry,
            port,
            boot: Boot::NuttxRiscv,
            proof: Proof::CounterRatio3x,
            note: "phase-285 W6 / #165: QemuRvVirt::run_sched_tasks",
        }],
        (MP::NuttxRiscv, ML::C) => vec![Exec {
            label: "c",
            resolver: nuttx_riscv_c_entry,
            port,
            boot: Boot::NuttxRiscv,
            proof: Proof::CounterRatio3x,
            note: "#199 follow-up: C riscv_nuttx_entry over NuttxBoard::run_sched_tasks",
        }],
        (MP::NuttxRiscv, ML::Cpp) => vec![Exec {
            label: "cpp",
            resolver: nuttx_riscv_cpp_entry,
            port,
            boot: Boot::NuttxRiscv,
            proof: Proof::CounterRatio3x,
            note: "#199 follow-up: C++ riscv_nuttx_entry over NuttxBoard::run_sched_tasks",
        }],
        (MP::FreertosMps2, ML::Cpp) => vec![
            Exec {
                label: "cpp",
                resolver: freertos_cpp_entry,
                port,
                boot: Boot::FreertosMps2,
                proof: Proof::SerialTicks(&["ctrl", "aux", "telem"]),
                note: "phase-274 W3 (#126) + #144 chained sched task spawn: ctrl(10ms)/aux(50ms)/telem(100ms)",
            },
            // GitHub #7064 -- levels-cpp on mps3-an536. The board has no matrix
            // axis (#6439), so it is a second row of this cell, on its port.
            Exec {
                label: "cpp-levels-an536",
                resolver: freertos_an536_cpp_levels_entry,
                port,
                boot: Boot::FreertosAn536,
                proof: Proof::LevelOrder,
                note: "#7064: levels-cpp on QEMU mps3-an536 — three levels, one FreeRTOS task each, \
                   preemption read off the serial console",
            },
        ],
        (MP::FreertosMps2, ML::C) => vec![Exec {
            label: "c",
            resolver: freertos_c_entry,
            port,
            boot: Boot::FreertosMps2,
            proof: Proof::SerialTicks(&["ctrl", "telem"]),
            note: "phase-281 W2: C nodes over the SHARED nros_board_freertos_run_sched_tasks glue \
                   (codegen routes embedded-C via the C++ emitter + RCLC_C_COMPONENT seam)",
        }],
        // issue 0636 gap 2 — the Rust arm of the FreeRTOS multi-sched-task path, which
        // was exported from `nros-board-freertos`, reachable from the macro, and
        // called by NOTHING: every FreeRTOS realtime fixture was C or C++, and
        // the only Rust FreeRTOS entry is single-sched-task `run_entry`. That is the
        // arm #0636's fix had to be reasoned onto rather than measured.
        //
        // `SerialDispatch`, not `SerialTicks` like the C/C++ siblings: the Rust
        // nodes print no per-tick line by decision (issue 0572). Both sched tasks
        // dispatching IS the property this issue is about — a sched task that never
        // runs is the defect.
        (MP::FreertosMps2, ML::Rust) => vec![Exec {
            label: "rust",
            resolver: freertos_rust_entry,
            port,
            boot: Boot::FreertosMps2,
            proof: Proof::SerialDispatch(&["low", "high"]),
            note: "issue 0636 gap 2: Mps2An385Freertos::run_sched_tasks — boot sched task is `low` \
                   (least urgent, bigger-is-more-urgent kernel), `high` chain-spawned",
        }],
        (MP::FreertosPosix, ML::Cpp) => vec![Exec {
            label: "cpp-levels",
            resolver: freertos_posix_cpp_levels_entry,
            port,
            boot: Boot::FreertosPosix,
            proof: Proof::LevelOrder,
            note: "#7064: levels-cpp on the FreeRTOS POSIX simulator — three levels, one \
                   FreeRTOS task each, preemption read off the console",
        }],
        (MP::ThreadxLinux, ML::Rust) => vec![Exec {
            label: "rust",
            resolver: threadx_linux_rust_entry,
            port,
            boot: Boot::ThreadxLinux,
            proof: Proof::CounterRatio3x,
            note: "phase-297 W4/W5: ThreadxLinux::run_sched_tasks over nros_threadx_create_task \
                   (RFC-0053 byte-pool stacks); also the W2 shim's two-threads-run proof. \
                   NOTE resolve_sched_tasks sorts descending by raw number, so on ThreadX the \
                   BOOT sched task is `low` (telem) and `high` (ctrl) is chain-spawned",
        }],
        (p, l) => panic!(
            "realtime_sched_tasks_e2e: no execution mapping for matrix cell {p:?}/{l:?} — add an \
             `exec_for` arm (phase-329 W1)"
        ),
    }
}

fn plat_str(p: MP) -> &'static str {
    match p {
        MP::Linux => "native",
        MP::ZephyrNativeSim => "zephyr",
        MP::NuttxArm => "nuttx-arm",
        MP::NuttxRiscv => "nuttx-riscv",
        MP::FreertosMps2 => "freertos",
        MP::ThreadxLinux => "threadx-linux",
        MP::FreertosPosix => "freertos-posix",
        _ => "?",
    }
}

// Resolver adapters: normalize the `&'static Path` builders onto the
// `PathBuf`-returning zephyr shape so one fn-pointer column fits all.
fn linux_rust_entry() -> TestResult<PathBuf> {
    build_native_workspace_rust_realtime_entry().map(|p| p.to_path_buf())
}
fn linux_c_entry() -> TestResult<PathBuf> {
    build_native_workspace_c_realtime_entry().map(|p| p.to_path_buf())
}
fn linux_cpp_entry() -> TestResult<PathBuf> {
    build_native_workspace_cpp_realtime_entry().map(|p| p.to_path_buf())
}
fn linux_cpp_rclcpp_entry() -> TestResult<PathBuf> {
    build_native_workspace_cpp_rclcpp_realtime_entry().map(|p| p.to_path_buf())
}
fn linux_rust_derived_entry() -> TestResult<PathBuf> {
    build_native_workspace_rust_realtime_derived_entry().map(|p| p.to_path_buf())
}
fn freertos_an536_cpp_levels_entry() -> TestResult<PathBuf> {
    nros_tests::fixtures::build_freertos_an536_workspace_cpp_levels_entry().map(|p| p.to_path_buf())
}

fn freertos_posix_cpp_levels_entry() -> TestResult<PathBuf> {
    nros_tests::fixtures::build_freertos_posix_workspace_cpp_levels_entry().map(|p| p.to_path_buf())
}

fn linux_cpp_levels_entry() -> TestResult<PathBuf> {
    build_native_workspace_cpp_levels_entry().map(|p| p.to_path_buf())
}
fn linux_cpp_derived_entry() -> TestResult<PathBuf> {
    build_native_workspace_cpp_derived_sched_tasks_entry().map(|p| p.to_path_buf())
}
fn nuttx_rust_entry() -> TestResult<PathBuf> {
    build_nuttx_workspace_rust_realtime_entry().map(|p| p.to_path_buf())
}
fn nuttx_c_entry() -> TestResult<PathBuf> {
    build_nuttx_workspace_c_realtime_entry().map(|p| p.to_path_buf())
}
fn nuttx_cpp_entry() -> TestResult<PathBuf> {
    build_nuttx_workspace_cpp_realtime_entry().map(|p| p.to_path_buf())
}
fn nuttx_riscv_rust_entry() -> TestResult<PathBuf> {
    build_nuttx_riscv_workspace_rust_realtime_entry().map(|p| p.to_path_buf())
}
fn nuttx_riscv_c_entry() -> TestResult<PathBuf> {
    build_nuttx_riscv_workspace_c_realtime_entry().map(|p| p.to_path_buf())
}
fn nuttx_riscv_cpp_entry() -> TestResult<PathBuf> {
    build_nuttx_riscv_workspace_cpp_realtime_entry().map(|p| p.to_path_buf())
}
fn freertos_c_entry() -> TestResult<PathBuf> {
    build_freertos_workspace_c_realtime_entry().map(|p| p.to_path_buf())
}
fn threadx_linux_rust_entry() -> TestResult<PathBuf> {
    build_threadx_workspace_rust_realtime_entry().map(|p| p.to_path_buf())
}
fn freertos_rust_entry() -> TestResult<PathBuf> {
    build_freertos_workspace_rust_realtime_entry().map(|p| p.to_path_buf())
}
fn freertos_cpp_entry() -> TestResult<PathBuf> {
    build_freertos_workspace_cpp_realtime_entry().map(|p| p.to_path_buf())
}

// =============================================================================
// Guest process — one kill() over the three process kinds
// =============================================================================

enum Guest {
    Managed(ManagedProcess),
    Zephyr(ZephyrProcess),
    Qemu(QemuProcess),
}

impl Guest {
    fn kill(&mut self) {
        match self {
            Guest::Managed(p) => p.kill(),
            Guest::Zephyr(p) => p.kill(),
            Guest::Qemu(p) => p.kill(),
        }
    }

    /// Whatever the guest has printed so far — issue 0565.
    ///
    /// The sched task failures report "the low sched task was not scheduled", and the guest
    /// is the only thing that knows WHICH of the two that is: it prints
    /// `nros: FAILED to spawn sched_task <name> after N attempts — sched_task will not run`
    /// (and a per-attempt line carrying the OS error) when the spawn is what
    /// failed, and nothing at all when it never reached the entry banner.
    /// Killing it unread threw that away, so the two were indistinguishable
    /// from the verdict. Same rule as issue 0445: a verdict states what it
    /// examined.
    ///
    /// Best-effort by construction — a guest that is wedged returns what it has
    /// buffered, and an empty string is itself the diagnosis.
    fn drain(&mut self, timeout: Duration) -> String {
        match self {
            Guest::Managed(p) => p.wait_for_all_output(timeout).unwrap_or_default(),
            Guest::Zephyr(p) => p.wait_for_output(timeout).unwrap_or_default(),
            Guest::Qemu(p) => p.wait_for_output(timeout).unwrap_or_default(),
        }
    }
}

// =============================================================================
// Shared helpers
// =============================================================================

/// The guest's console, drained BEFORE it is killed, formatted for a panic
/// message.
///
/// phase-351 — issue 0565 added this reasoning to the ONE arm where the
/// symptom was noticed (the low-sched-task anchor) and left the others killing the
/// guest first, which by construction destroys the evidence. Issue 0572 is what
/// that costs: `/ctrl` counter 0 with a healthy `/telem`, and no guest console
/// to say whether the high sched task failed to spawn, failed to open a session, or
/// published into a closed writer. Every verdict path calls this now, so the
/// gap cannot reopen in a third arm.
///
/// Best-effort by construction — a wedged guest returns what it buffered, and
/// an empty string is itself the diagnosis.
/// Issue 2780 -- echo a PASSING Zephyr row's heap peak.
///
/// The image prints its own `nros: heap peak` line, but on a pass this harness
/// keeps the guest console to itself, and the line is the measurement every
/// heap default is sized from. So each Zephyr row says it on stderr whether it
/// passes or not. `console` is what the row already read; when the line is not
/// in it yet, the guest gets up to 3 s more to print it. Never a verdict: an
/// image without the line says so here and the row stands on its own proof.
fn echo_heap_peak(platform: &str, lang: &str, guest: &mut ZephyrProcess, console: &str) {
    use nros_tests::output::ZEPHYR_HEAP_PEAK;
    let last = |text: &str| {
        text.lines()
            .rfind(|l| l.contains(ZEPHYR_HEAP_PEAK))
            .map(str::to_string)
    };
    let line = last(console)
        .or_else(|| last(&guest.wait_for_pattern(ZEPHYR_HEAP_PEAK, Duration::from_secs(3))));
    match line {
        Some(l) => eprintln!("[{platform} {lang}] {}", l.trim()),
        None => eprintln!("[{platform} {lang}] no `{ZEPHYR_HEAP_PEAK}` line within 3 s"),
    }
}

fn guest_console(guest: &mut Guest) -> String {
    let console = guest.drain(Duration::from_secs(3));
    // Issue 2780 -- an excerpt can elide the heap peak line, so a Zephyr
    // guest's is echoed from the whole drain (see `echo_heap_peak`).
    if matches!(guest, Guest::Zephyr(_)) {
        let line = console
            .lines()
            .rfind(|l| l.contains(nros_tests::output::ZEPHYR_HEAP_PEAK));
        match line {
            Some(l) => eprintln!("[zephyr] {}", l.trim()),
            None => eprintln!(
                "[zephyr] no `{}` line in the drained console",
                nros_tests::output::ZEPHYR_HEAP_PEAK
            ),
        }
    }
    console_excerpt(&console)
}

/// Excerpt a guest console: the first [`HEAD`] lines, then the last [`TAIL`].
///
/// Issue 0570 — the first cut printed only the LAST 25 lines, which is right for
/// a guest that simply stopped producing and WRONG for one that crashed: a NuttX
/// assertion dump is hundreds of lines ("stack_dump:" hex pages, then
/// "dump_tasks:"), so a 25-line tail lands in the middle of the hex and the line
/// that names the cause — the assertion, its file:line, the exception — has
/// scrolled off the top. That cost a whole diagnosis: 0570 was filed as a stack
/// overflow read off the task table in the tail, and the 8x stack raise that
/// followed left the crash untouched, because the actual reason was never in the
/// window. (It was `pthread_attr_destroy` smashing a saved `ra`.)
///
/// So show BOTH ends. The head carries why it died; the tail carries the state
/// it died in.
fn console_excerpt(console: &str) -> String {
    const HEAD: usize = 30;
    const TAIL: usize = 20;
    const SEP: &str = "\n           ";

    let lines: Vec<&str> = console.lines().collect();
    if lines.is_empty() {
        return "<the guest printed NOTHING — it did not reach the entry banner>".to_string();
    }
    if lines.len() <= HEAD + TAIL {
        return lines.join(SEP);
    }
    let elided = lines.len() - HEAD - TAIL;
    let mut out: Vec<String> = lines[..HEAD].iter().map(|l| l.to_string()).collect();
    out.push(format!("… {elided} line(s) elided …"));
    out.extend(lines[lines.len() - TAIL..].iter().map(|l| l.to_string()));
    out.join(SEP)
}

/// Skip-precondition gate per boot mechanism (identical semantics to the
/// pre-consolidation files: missing fixture / west image / qemu → skip).
fn require_cell_env(boot: Boot) {
    match boot {
        Boot::Native
        | Boot::NuttxArm
        | Boot::NuttxRiscv
        | Boot::FreertosMps2
        | Boot::ThreadxLinux
        | Boot::FreertosPosix
        | Boot::FreertosAn536 => {
            require_zenohd();
        }
        // The zephyr cells historically gate on the router START (below)
        // rather than a zenohd probe — keep that shape.
        Boot::ZephyrNativeSim | Boot::ZephyrQemu(_) => {}
    }
    match boot {
        Boot::NuttxArm => {
            if !is_qemu_available() {
                nros_tests::unmet!("qemu-system-arm not found");
            }
        }
        Boot::NuttxRiscv => {
            // Issue 1884 — the probe the boot needs (`-M virt`), not ESP32's.
            if !nros_tests::qemu::is_qemu_riscv32_virt_available() {
                nros_tests::unmet!("qemu-system-riscv32 with the `virt` machine not found");
            }
        }
        Boot::FreertosMps2 => {
            if !freertos::is_freertos_available() {
                nros_tests::unmet!(
                    "no FreeRTOS kernel tree provisioned — run `just freertos setup`, or set FREERTOS_DIR"
                );
            }
            if !freertos::is_lwip_available() {
                nros_tests::unmet!(
                    "no lwIP tree provisioned — run `just freertos setup`, or set LWIP_DIR"
                );
            }
            if !freertos::is_arm_gcc_available() {
                nros_tests::unmet!("arm-none-eabi-gcc not found");
            }
            if !is_qemu_available() {
                nros_tests::unmet!("qemu-system-arm not found");
            }
        }
        Boot::ZephyrQemu(ZephyrQemuTarget::A53Smp) => {
            if !nros_tests::qemu::is_qemu_aarch64_virt_available() {
                nros_tests::unmet!("qemu-system-aarch64 with the `virt` machine not found");
            }
        }
        Boot::ZephyrQemu(ZephyrQemuTarget::Mps2An385) => {
            if !is_qemu_available() {
                nros_tests::unmet!("qemu-system-arm not found");
            }
        }
        Boot::FreertosAn536 => {
            if !freertos::is_freertos_available() {
                nros_tests::unmet!(
                    "no FreeRTOS kernel tree provisioned — run `just freertos setup`, or set FREERTOS_DIR"
                );
            }
            if !is_qemu_available() {
                nros_tests::unmet!("qemu-system-arm not found");
            }
        }
        Boot::FreertosPosix => {
            if !freertos::is_freertos_available() {
                nros_tests::unmet!(
                    "no FreeRTOS kernel tree provisioned — run `just freertos setup`, or set FREERTOS_DIR"
                );
            }
        }
        Boot::Native | Boot::ZephyrNativeSim | Boot::ThreadxLinux => {}
    }
}

/// GitHub #7064 -- how many runs of the 5 Hz level a FreeRTOS level image
/// gets (about 4 s), so every ordering has occurred many times. The run is
/// ended by the test: the FreeRTOS level runner does not read
/// `NROS_ENTRY_SPIN_MS` (GitHub #7106).
const FREERTOS_LAZY_RUNS: u64 = 20;

/// The urgent level's declared period, in microseconds (levels-cpp's
/// `urgent` timer, 20 ms).
const URGENT_PERIOD_US: u64 = 20_000;

/// GitHub #7064 -- `levels-cpp` on FreeRTOS: the POSIX simulator, or QEMU
/// mps3-an536. The proof is
/// the zephyr cell's preemption ORDER plus the urgent level's activations:
/// none missing, and at least half of what its period allows while the lazy
/// level ran [`FREERTOS_LAZY_RUNS`] times (200 ms each), which ties the
/// floor to the image's own clock rather than the host's. The
/// period it kept and how often each level was preempted are REPORTED, never
/// asserted, so a loaded host cannot make them a flake.
fn freertos_level_order(entry: &std::path::Path, platform: &str, lang: &str, cell: &Exec) {
    let last = format!("[lazy] end={}", FREERTOS_LAZY_RUNS - 1);
    let console = match cell.boot {
        Boot::FreertosPosix => {
            let mut guest =
                ManagedProcess::spawn_image(Command::new(entry), "freertos-posix-levels")
                    .unwrap_or_else(|e| panic!("spawn the freertos-posix levels image: {e}"));
            let out = guest.wait_for_output_pattern(&last, Duration::from_secs(60));
            guest.kill();
            out
        }
        Boot::FreertosAn536 => {
            let mut guest = QemuProcess::start_mps3_an536_user(entry)
                .unwrap_or_else(|e| panic!("boot the mps3-an536 levels image: {e}"));
            // Cold boot and the zenoh handshake under `-icount` first.
            let out = guest.wait_for_output_pattern(&last, Duration::from_secs(180));
            guest.kill();
            out
        }
        other => unreachable!("{other:?} is not a FreeRTOS level row"),
    }
    .unwrap_or_else(|e| {
        panic!(
            "[{platform} {lang}] the lazy level never reached `{last}` -- {}: {e}",
            cell.note
        )
    });
    let urgent = activations(&console, "urgent");
    let (u_in_m, u_in_l, m_in_l) = preemption_counts(&console);
    let period = urgent
        .period_us
        .map(|(min, mean, max)| format!("min {min} us, mean {mean} us, max {max} us"))
        .unwrap_or_else(|| "not measured".into());
    eprintln!(
        "[{platform} {lang}] urgent: {} activation(s), period {period}; preempted: middle by \
         urgent {u_in_m}, lazy by urgent {u_in_l}, lazy by middle {m_in_l}",
        urgent.count
    );
    let verdict = (|| {
        if !console.contains("level(s) over one executor") {
            return Err("the level runner never ran".to_string());
        }
        if let Some(l) = console
            .lines()
            .find(|l| l.contains("failing the boot") || l.contains("FAILED"))
        {
            return Err(format!("a level failed: {l}"));
        }
        for (node, tag) in LEVELS_CPP_PARAMS {
            let line = format!("[{node}] level_tag={tag}");
            if !console.contains(&line) {
                return Err(format!(
                    "node `{node}` did not read its launch parameter (`{line}` absent)"
                ));
            }
        }
        level_order_verdict(&console)?;
        // GitHub #7236 / #7246 -- a missed release, read off what is
        // reliable. The `tick=` number counts EXECUTIONS, printed on each, so
        // a gap in the numbers is a lost console line, never a missed
        // release. A missed release shows as a lasting step in lateness
        // against the release grid; one long gap between two executions is
        // jitter, which under `-icount shift=auto` reaches a period on
        // mps3-an536 (the urgent level's own publish plus the transport band
        // above it, on a slow emulated CPU). The lateness is reported only.
        let grid = release_grid_verdict(&urgent.timed, URGENT_PERIOD_US)?;
        eprintln!(
            "[{platform} {lang}] urgent release grid: {} execution(s), lateness max {} us, \
             p99 {} us, floor step {} us",
            grid.executions, grid.max_lateness_us, grid.p99_lateness_us, grid.step_us
        );
        if !urgent.missing.is_empty() {
            eprintln!(
                "[{platform} {lang}] {} urgent console line(s) lost: tick(s) {:?} (not a \
                 missed release: the count is of executions)",
                urgent.missing.len(),
                urgent.missing
            );
        }
        // 20 ms against 200 ms: ten urgent releases per lazy one. Half of
        // that, so only a level that stopped running fails this.
        let floor = FREERTOS_LAZY_RUNS * 10 / 2;
        if urgent.count < floor {
            return Err(format!(
                "the urgent level ran {} time(s) over {FREERTOS_LAZY_RUNS} lazy runs, \
                 under the floor of {floor}",
                urgent.count
            ));
        }
        Ok(())
    })();
    if let Err(why) = verdict {
        panic!(
            "[{platform} {lang}] {why} ({})\n         console:\n           {}",
            cell.note,
            console_excerpt(&console)
        );
    }
}

/// How long the slow-tier 5-sample anchor may take: QEMU guests need a
/// cold-boot + zenoh-discovery budget; native connects in seconds.
fn anchor_timeout(boot: Boot) -> Duration {
    match boot {
        // ThreadX-Linux is a host process (no QEMU) but boots the ThreadX
        // kernel + chain-spawns the second sched task — give it the middle budget.
        Boot::Native | Boot::ThreadxLinux | Boot::FreertosPosix => Duration::from_secs(20),
        Boot::ZephyrNativeSim => Duration::from_secs(60),
        // Freertos cells never take this path (serial proof).
        Boot::NuttxArm
        | Boot::NuttxRiscv
        | Boot::FreertosMps2
        | Boot::FreertosAn536
        | Boot::ZephyrQemu(_) => Duration::from_secs(90),
    }
}

// =============================================================================
// The parametrized matrix consumer
// =============================================================================

/// THE realtime-sched-tasks matrix consumer (phase-329 W1). Iterates every cell
/// `consumer_of` assigns to `RealtimeSchedTasks`, expands each to its execution
/// row(s) via [`exec_for`] (the `(Linux, Cpp)` cell yields two — component +
/// #124 rclcpp), and runs each in one process, catching per-row skips/failures
/// so one missing fixture never aborts the rest.
#[test]
fn realtime_sched_tasks() {
    let cells: Vec<&MCell> = nros_tests::matrix::CELLS
        .iter()
        .filter(|c| {
            consumer_of(c) == Some(Consumer::RealtimeSchedTasks) && matches!(c.tier, MT::Runtime)
        })
        .collect();
    assert!(
        !cells.is_empty(),
        "matrix regression: no RealtimeSchedTasks runtime cells for this consumer"
    );

    // issue 2171 — one tally for every consolidated matrix test. A row is
    // EXECUTED only when it ran; a `[SKIPPED:lane]` raised by the fixture
    // resolver for an admitted platform's out-of-lane row is OUT OF LANE, the
    // same as a platform the lane refuses here. Counting it as "ran" printed
    // `22 row(s) ran` for four.
    let mut tally = nros_tests::matrix_tally::Tally::new("realtime_sched_tasks", "row");
    for c in &cells {
        // issue 0571 — narrow by LANE here, because no name filter can reach
        // inside one test. `lane-filter.sh linux` excludes platform tokens in
        // binary and test NAMES; this binary has neither, so without this a
        // tier-1 host boots every QEMU image it happens to have lying around.
        if !nros_tests::lane_scope::admits(c.platform) {
            for exec in exec_for(c.platform, c.lang) {
                tally.out_of_lane(nros_tests::lane_scope::skip_note(c.platform, exec.label));
            }
            continue;
        }
        for exec in exec_for(c.platform, c.lang) {
            let label = format!("{}/{}", plat_str(c.platform), exec.label);
            tally.run(&label, || run_one(c, &exec));
        }
    }
    // issue 0571 — say what was NOT run, always: "1 of 16 ran" and "16 of 16
    // passed" must not print the same thing (issue 0572 sat behind that).
    tally.finish();
}

/// Issue 2067 -- a FreeRTOS level image's kernel does not time-slice
/// (`configUSE_TIME_SLICING 0`, RFC-0108 D6). Both level runners print the
/// kernel's setting once the levels are spawned; read it from the console
/// (`seen` plus whatever is still unread) and require OFF. Waits for either
/// spelling, so an ON kernel fails here naming the line rather than timing out.
fn require_kernel_slicing_off(
    qemu: &mut QemuProcess,
    seen: &mut String,
    platform: &str,
    lang: &str,
    note: &str,
) {
    use nros_tests::output::{KERNEL_TIME_SLICING_OFF as OFF, KERNEL_TIME_SLICING_ON as ON};
    if !seen.contains(OFF) && !seen.contains(ON) {
        let out = qemu
            .wait_for_output_each(
                &[vec![OFF.to_string(), ON.to_string()]],
                Duration::from_secs(90),
            )
            .unwrap_or_else(|e| {
                qemu.kill();
                panic!(
                    "[{platform} {lang}] the level runner never printed the kernel's time \
                     slicing (`{OFF}` / `{ON}` absent) -- {note}.\nerr: {e:?}\n\
                     --- guest console so far ---\n{seen}"
                )
            });
        seen.push_str(&out);
    }
    if !seen.contains(OFF) || seen.contains(ON) {
        qemu.kill();
        panic!(
            "[{platform} {lang}] a FreeRTOS level image's kernel must not time-slice: \
             expected `{OFF}` (NROS_FREERTOS_LEVEL_IMAGE -> configUSE_TIME_SLICING 0; \
             the Rust road through nros-board-freertos's `level-image` feature, issue 2017) \
             -- {note}.\n--- guest console ---\n{seen}"
        );
    }
}

/// Boot the workspace entry, observe both sched tasks, assert the 10 ms high sched task
/// outruns the 100 ms low sched task per the row's [`Proof`]. Panics with
/// `[SKIPPED] …` on an unmet precondition; the caller classifies.
fn run_one(pcell: &MCell, cell: &Exec) {
    let platform = plat_str(pcell.platform);
    let lang = cell.label;
    require_cell_env(cell.boot);

    // issue 1729 — see `sched_dims_applied_e2e::run_cell`.
    let entry = (cell.resolver)().require(&format!("{platform} {lang} realtime workspace entry"));

    // Router: ephemeral on native; otherwise the EXACT port the fixture's
    // locator was baked with (0.0.0.0 for slirp guests, whose gateway maps
    // to the host; 127.0.0.1 suffices for native_sim NSOS sockets).
    let router = match (cell.boot, cell.port) {
        (Boot::Native, _) => ZenohRouter::start_unique()
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start: {e}")),
        // Loopback suffices for native_sim NSOS sockets and the ThreadX-Linux
        // host process (both dial 127.0.0.1 directly — no slirp gateway).
        (Boot::ZephyrNativeSim | Boot::ThreadxLinux | Boot::FreertosPosix, Some(port)) => {
            ZenohRouter::start_on("127.0.0.1", port)
                .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"))
        }
        (_, Some(port)) => ZenohRouter::start_on("0.0.0.0", port)
            .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}")),
        (_, None) => unreachable!("non-native cells carry a baked port"),
    };
    // Observers always dial the host loopback (the guest side dials the
    // slirp gateway / native_sim host address baked into the fixture).
    let observer_locator = format!("tcp/127.0.0.1:{}", router.port());

    // GitHub #6753 -- a Zephyr QEMU guest: each level's dispatch marker on the
    // serial console, and no level failing the boot or overflowing its stack.
    if let (Proof::SerialDispatch(sched_tasks), Boot::ZephyrQemu(target)) = (cell.proof, cell.boot)
    {
        let mut z = match target {
            ZephyrQemuTarget::A53Smp => {
                ZephyrProcess::start(&entry, ZephyrPlatform::QemuCortexA53Smp).map(Guest::Zephyr)
            }
            ZephyrQemuTarget::Mps2An385 => {
                QemuProcess::start_zephyr_networked(nros_tests::qemu::MPS2_AN385_ZEPHYR, &entry)
                    .map(Guest::Qemu)
            }
        }
        .unwrap_or_else(|e| panic!("boot {platform} {lang} QEMU: {e}"));
        let markers: Vec<String> = sched_tasks
            .iter()
            .map(nros_tests::output::sched_task_dispatch_marker)
            .collect();
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        let mut seen = String::new();
        while std::time::Instant::now() < deadline && !markers.iter().all(|m| seen.contains(m)) {
            seen.push_str(&z.drain(Duration::from_secs(5)));
            if seen.contains("FATAL") || seen.contains("failing the boot") {
                break;
            }
        }
        z.kill();
        for m in &markers {
            assert!(
                seen.contains(m),
                "[{platform} {lang}] `{m}` absent -- {}\n         console:\n           {}",
                cell.note,
                console_excerpt(&seen)
            );
        }
        for bad in ["FATAL", "failing the boot", "Stack overflow"] {
            assert!(
                !seen.contains(bad),
                "[{platform} {lang}] `{bad}` on the console -- {}\n         console:\n           {}",
                cell.note,
                console_excerpt(&seen)
            );
        }
        return;
    }

    // FreeRTOS: serial-tick proof, no host observers.
    if let Proof::SerialDispatch(sched_tasks) = cell.proof {
        let mut qemu = QemuProcess::start_mps2_an385_networked(&entry)
            .unwrap_or_else(|e| panic!("boot {} {} QEMU: {e}", platform, lang));
        // ORDER-INDEPENDENT, unlike `SerialTicks` above, and that is not
        // fussiness: `wait_for_output_pattern` CONSUMES the stream, so a
        // sequential wait silently misses a marker that already went past. The
        // boot sched task here is `low` (100 ms) while `high` is 10 ms, so once both
        // are set up `high` publishes FIRST — waiting for `low` first ate
        // `high`'s line and the cell reported a sched task that had in fact
        // dispatched. Accumulate instead, and only wait for what is not yet
        // seen; the assertion is "every sched task dispatched", which says nothing
        // about the order they got there in.
        let mut seen = String::new();
        require_kernel_slicing_off(&mut qemu, &mut seen, platform, lang, cell.note);
        let mut timeout = Duration::from_secs(90);
        for sched_task in sched_tasks {
            let marker = nros_tests::output::sched_task_dispatch_marker(sched_task);
            if seen.contains(&marker) {
                continue;
            }
            let out = qemu
                .wait_for_output_pattern(&marker, timeout)
                .unwrap_or_else(|e| {
                    qemu.kill();
                    panic!(
                        "[{} {}] sched task `{sched_task}` never dispatched (`{marker}` absent) — \
                         {}.\nerr: {e:?}\n--- guest console so far ---\n{seen}",
                        platform, lang, cell.note
                    )
                });
            seen.push_str(&out);
            assert!(seen.contains(&marker));
            // The first marker carries the cold-boot budget (session open +
            // zenoh handshake); the rest only need their own period.
            timeout = Duration::from_secs(30);
        }
        qemu.kill();
        return;
    }
    if let Proof::SerialTicks(sched_tasks) = cell.proof {
        let mut qemu = QemuProcess::start_mps2_an385_networked(&entry)
            .unwrap_or_else(|e| panic!("boot {} {} QEMU: {e}", platform, lang));
        // phase-509 P10 -- every C/C++ FreeRTOS sched task table runs on the level
        // runner (`nros_board_freertos_run_levels_in`): one executor, one
        // worker task per level. Its line comes first; the stream is consumed
        // as it is read, so the ticks are then checked against everything
        // seen (a level spawned at a higher priority may tick before the boot
        // level prints).
        let levels = "level(s) over one executor";
        let mut seen = qemu
            .wait_for_output_pattern(levels, Duration::from_secs(90))
            .unwrap_or_else(|e| {
                qemu.kill();
                panic!(
                    "[{} {}] the level runner never ran (`{levels}` absent) — {}.\nerr: {e:?}",
                    platform, lang, cell.note
                )
            });
        assert!(
            !seen.contains("failing the boot"),
            "[{} {}] a level failed the boot:\n{seen}",
            platform,
            lang
        );
        require_kernel_slicing_off(&mut qemu, &mut seen, platform, lang, cell.note);
        // The boot sched task connects + publishes first (its tick proves the
        // run_sched_tasks boot session reached the host zenohd), so it gets the
        // cold-boot budget; each subsequent sched task only needs its own period.
        let mut timeout = Duration::from_secs(90);
        for sched_task in sched_tasks {
            let marker = nros_tests::output::sched_task_tick_marker(sched_task);
            if seen.contains(&marker) {
                continue;
            }
            let out = qemu
                .wait_for_output_pattern(&marker, timeout)
                .unwrap_or_else(|e| {
                    qemu.kill();
                    panic!(
                        "[{} {}] sched task `{sched_task}` never published (`{marker}` absent) — \
                         {}.\nerr: {e:?}\n--- guest console so far ---\n{seen}",
                        platform, lang, cell.note
                    )
                });
            seen.push_str(&out);
            assert!(seen.contains(&marker));
            timeout = Duration::from_secs(30);
        }
        qemu.kill();
        return;
    }

    if let (Proof::LevelsRun, Boot::Native) = (cell.proof, cell.boot) {
        let mut cmd = Command::new(&entry);
        cmd.env("NROS_LOCATOR", router.locator())
            .env("NROS_SESSION_MODE", "client")
            .env("NROS_ENTRY_SPIN_MS", "4000");
        let mut guest = ManagedProcess::spawn_image(cmd, "levels-entry")
            .unwrap_or_else(|e| panic!("spawn native levels entry: {e}"));
        let console = guest
            .wait_for_all_output(Duration::from_secs(20))
            .unwrap_or_else(|e| format!("<no output: {e}>"));
        guest.kill();
        let verdict = (|| {
            if let Some(l) = console
                .lines()
                .find(|l| l.contains("failing the boot") || l.contains("setup failed"))
            {
                return Err(format!("a level failed the boot: {l}"));
            }
            if !console.contains("level(s) over one executor") {
                return Err("the runner did not run its levels over one executor".to_string());
            }
            for (node, run) in [
                ("urgent", "tick="),
                ("middle", "begin="),
                ("lazy", "begin="),
            ] {
                let marker = format!("[{node}] {run}1");
                if !console.contains(&marker) {
                    return Err(format!(
                        "node `{node}`'s level did not run (`{marker}` absent)"
                    ));
                }
            }
            for (node, tag) in LEVELS_CPP_PARAMS {
                let line = format!("[{node}] level_tag={tag}");
                if !console.contains(&line) {
                    return Err(format!(
                        "node `{node}` did not read its launch parameter (`{line}` absent)"
                    ));
                }
            }
            Ok(())
        })();
        if let Err(why) = verdict {
            panic!(
                "[{} {}] {why} ({})\n         console:\n           {}",
                platform,
                lang,
                cell.note,
                console_excerpt(&console)
            );
        }
        return;
    }

    if let (Proof::ConsoleTicks(nodes), Boot::Native) = (cell.proof, cell.boot) {
        // Issue 1733 — a bounded run, then the WHOLE output: no marker can be
        // consumed by an earlier wait, and a `setup FAILED` line printed before
        // the first tick is still in what is read.
        let mut cmd = Command::new(&entry);
        cmd.env("NROS_LOCATOR", router.locator())
            .env("NROS_SESSION_MODE", "client")
            .env("NROS_ENTRY_SPIN_MS", "4000");
        let mut guest = ManagedProcess::spawn_image(cmd, "derived-sched-tasks-entry")
            .unwrap_or_else(|e| panic!("spawn native derived-sched-tasks entry: {e}"));
        let console = guest
            .wait_for_all_output(Duration::from_secs(20))
            .unwrap_or_else(|e| format!("<no output: {e}>"));
        guest.kill();
        let lost: Vec<&str> = console
            .lines()
            .filter(|l| l.contains("setup FAILED") || l.contains("failed to construct"))
            .collect();
        assert!(
            lost.is_empty(),
            "[{} {}] a sched task lost its setup ({})\n         {}\n         console:\n           {}",
            platform,
            lang,
            cell.note,
            lost.join("\n         "),
            console_excerpt(&console)
        );
        for node in nodes {
            let marker = format!("{}1", nros_tests::output::sched_task_tick_marker(node));
            assert!(
                console.contains(&marker),
                "[{} {}] node `{node}` never ticked twice (`{marker}` absent) — its derived \
                 sched task did not run ({})\n         console:\n           {}",
                platform,
                lang,
                cell.note,
                console_excerpt(&console)
            );
        }
        return;
    }
    if let (Proof::LevelOrder, Boot::FreertosPosix | Boot::FreertosAn536) = (cell.proof, cell.boot)
    {
        freertos_level_order(&entry, platform, lang, cell);
        return;
    }
    if let Proof::LevelOrder = cell.proof {
        let mut guest = ZephyrProcess::start(&entry, ZephyrPlatform::NativeSim)
            .unwrap_or_else(|e| panic!("boot zephyr native_sim: {e}"));
        // Cold boot, then four complete runs of the 5 Hz level: enough pairs
        // for every ordering to have occurred.
        let console = guest.wait_for_pattern("[lazy] end=4", anchor_timeout(cell.boot));
        echo_heap_peak(platform, lang, &mut guest, &console);
        guest.kill();
        let verdict = (|| {
            if !console.contains("nros: scheduler core=0 levels=3") {
                return Err("the runner did not open one scheduler of three levels".to_string());
            }
            if let Some(l) = console.lines().find(|l| l.contains("failing the boot")) {
                return Err(format!("a level failed the boot: {l}"));
            }
            // phase-509 P9b -- each level's node carries a launch
            // parameter, seeded by that level's setup on the core's ONE
            // executor. A seed keyed by a per-sched-task index named node 0 in
            // every level and failed the second level's setup.
            for (node, tag) in LEVELS_CPP_PARAMS {
                let line = format!("[{node}] level_tag={tag}");
                if !console.contains(&line) {
                    return Err(format!(
                        "node `{node}` did not read its launch parameter (`{line}` absent)"
                    ));
                }
            }
            for level in LEVELS_CPP_SPAWNED {
                let line = format!(
                    "nros: sched task stack sched_task=`{level}` bytes={LEVELS_CPP_DERIVED_STACK} "
                );
                if !console.contains(&line) {
                    return Err(format!(
                        "level `{level}` did not run on its derived stack (`{line}` absent)"
                    ));
                }
            }
            level_order_verdict(&console)?;
            // RFC-0108 D4 rule 7 -- the cost report's numbers are the
            // generated sizes: each level's stack the derived one, each
            // backing and the scheduler the generated size.
            let report = Command::new("python3")
                .arg(nros_tests::project_root().join("scripts/nros-mem-report.py"))
                .arg(&entry)
                .args(["--levels", "--check"])
                .output()
                .map_err(|e| format!("could not run the level cost report: {e}"))?;
            if !report.status.success() {
                return Err(format!(
                    "the level cost report disagrees with the generated sizes:\n{}",
                    String::from_utf8_lossy(&report.stdout)
                ));
            }
            Ok(())
        })();
        if let Err(why) = verdict {
            panic!(
                "[{} {}] {why} ({})\n         guest console:\n           {}",
                platform,
                lang,
                cell.note,
                console_excerpt(&console)
            );
        }
        return;
    }
    if let Proof::ConsoleTicks(nodes) = cell.proof {
        assert!(
            matches!(cell.boot, Boot::ZephyrNativeSim),
            "[{} {}] ConsoleTicks reads a native_sim or native console; boot {:?} has none",
            platform,
            lang,
            cell.boot
        );
        let mut guest = ZephyrProcess::start(&entry, ZephyrPlatform::NativeSim)
            .unwrap_or_else(|e| panic!("boot zephyr native_sim: {e}"));
        // The first node carries the cold-boot budget (session open + zenoh
        // handshake); the rest only need their own period.
        let mut timeout = anchor_timeout(cell.boot);
        let mut seen = String::new();
        for node in nodes {
            let marker = format!("{}1", nros_tests::output::sched_task_tick_marker(node));
            let console = guest.wait_for_pattern(&marker, timeout);
            if !console.contains(&marker) {
                guest.kill();
                panic!(
                    "[{} {}] node `{node}` never ticked twice (`{marker}` absent) — its \
                     derived sched task did not run ({})\n         guest console:\n           {}",
                    platform,
                    lang,
                    cell.note,
                    console_excerpt(&console)
                );
            }
            seen.push_str(&console);
            timeout = Duration::from_secs(30);
        }
        echo_heap_peak(platform, lang, &mut guest, &seen);
        guest.kill();
        return;
    }

    // Observer cells: subscriptions live BEFORE the guest publishes.
    let mut ctrl = nros_tests::fixtures::spawn_int32_sink(Some("/ctrl"), &observer_locator);
    let mut telem = nros_tests::fixtures::spawn_int32_sink(Some("/telem"), &observer_locator);

    let mut guest = match cell.boot {
        Boot::Native => {
            let mut cmd = Command::new(&entry);
            cmd.env("RUST_LOG", "info")
                .env("NROS_LOCATOR", router.locator())
                .env("NROS_SESSION_MODE", "client")
                .env("NROS_ENTRY_SPIN_MS", "12000")
                .env("NROS_ENTRY_SPIN_STEP_MS", "5");
            Guest::Managed(
                ManagedProcess::spawn_image(cmd, "realtime-entry")
                    .unwrap_or_else(|e| panic!("spawn native realtime entry: {e}")),
            )
        }
        Boot::ZephyrNativeSim => Guest::Zephyr(
            ZephyrProcess::start(&entry, ZephyrPlatform::NativeSim)
                .unwrap_or_else(|e| panic!("boot zephyr native_sim: {e}")),
        ),
        Boot::NuttxArm => Guest::Qemu(
            QemuProcess::start_nuttx_virt(&entry, true)
                .unwrap_or_else(|e| panic!("boot NuttX arm-virt QEMU: {e}")),
        ),
        Boot::NuttxRiscv => Guest::Qemu(
            QemuProcess::start_nuttx_riscv(&entry, true)
                .unwrap_or_else(|e| panic!("boot NuttX rv-virt QEMU: {e}")),
        ),
        // Host process like Native, but on the baked allocator locator (the
        // ThreadX kernel never returns from tx_kernel_enter — killed below).
        Boot::ThreadxLinux => {
            let mut cmd = Command::new(&entry);
            cmd.env("RUST_LOG", "info");
            Guest::Managed(
                ManagedProcess::spawn_image(cmd, "realtime-threadx-entry")
                    .unwrap_or_else(|e| panic!("spawn threadx-linux realtime entry: {e}")),
            )
        }
        Boot::FreertosMps2 => unreachable!("freertos cells use SerialTicks"),
        Boot::FreertosPosix | Boot::FreertosAn536 => {
            unreachable!("the FreeRTOS level rows use LevelOrder")
        }
        Boot::ZephyrQemu(_) => unreachable!("zephyr QEMU cells use SerialDispatch"),
    };

    // Anchor on the SLOW sched task: once telem (100 ms) has delivered 5 samples,
    // enough wall time (~0.5 s+) has elapsed that the 10 ms ctrl sched task must
    // have published many more — both sched tasks live, high runs faster.
    let prefix = nros_tests::output::INT32_LISTENER_LOG_PREFIX;
    let telem_out = telem
        .wait_for_output_count(prefix, 5, anchor_timeout(cell.boot))
        .unwrap_or_else(|_| {
            // issue 0565 — this verdict used to throw away the ONE artifact that
            // says WHY. The guest prints its own diagnosis on this path
            // (`nros: FAILED to spawn sched task <name> after N attempts — sched task will
            // not run`, or the per-attempt `spawn sched task … failed (… os error …)`),
            // and killing the guest unread meant "the low sched task was not
            // scheduled" could not be told apart from "the sched task never spawned".
            // Same rule as issue 0445: a verdict states what it examined.
            // Drain BEFORE killing: a live guest still has its console open.
            let tail = guest_console(&mut guest);
            guest.kill();
            ctrl.kill();
            telem.kill();
            panic!(
                "[{} {}] low-sched-task /telem never reached 5 deliveries — the low sched task was \
                 not scheduled ({})\n         guest console:\n           {}",
                platform, lang, cell.note, tail
            )
        });

    match cell.proof {
        Proof::CounterRatio3x => {
            // #158 — stop the guest, then drain everything each observer
            // received; the deterministic proof reads the MONOTONIC payload
            // counter, not raw sample counts (delivery batching/drops under
            // scheduler/QEMU jitter distort counts, never the counter).
            // phase-351 — BEFORE the kill (issue 0565's rule, applied to this
            // arm too): #572 failed here with no guest evidence at all.
            let tail = guest_console(&mut guest);
            guest.kill();
            let ctrl_all = ctrl
                .wait_for_all_output(Duration::from_secs(3))
                .unwrap_or_default();
            let telem_all = format!(
                "{telem_out}{}",
                telem
                    .wait_for_all_output(Duration::from_secs(3))
                    .unwrap_or_default()
            );
            ctrl.kill();
            telem.kill();

            let telem_max = nros_tests::max_int_after(&telem_all, prefix).unwrap_or(0);
            let ctrl_max = nros_tests::max_int_after(&ctrl_all, prefix).unwrap_or(0);
            // The anchor already proved 5 low-sched-task samples; this guards
            // against a parse failure making the ratio vacuous (0-indexed
            // counter ⇒ 5 samples = max value 4 — assert advancement).
            assert!(
                telem_max > 0,
                "[{} {}] low-sched-task /telem counter never advanced (max {telem_max}) — the \
                 low sched task did not run ({})\n         guest console:\n           {}",
                platform,
                lang,
                cell.note,
                tail
            );
            // Issue 0447 — dump the raw observer text, not just the counters.
            // `ctrl_max` is an `unwrap_or(0)`, so 0 means "nothing parsed",
            // which is equally consistent with the sched task never publishing and
            // with the observer printing something `max_int_after` can't read.
            // The counters alone cannot tell those apart; one run of this can.
            assert!(
                ctrl_max >= 3 * telem_max,
                "[{} {}] high-sched-task /ctrl counter {ctrl_max} is not ≥3× the low-sched-task \
                 /telem counter {telem_max} — the 10 ms sched task is not outrunning the \
                 100 ms sched task ({})\n\
                 --- /ctrl observer output (empty ⇒ nothing was received at all) ---\n{}\n\
                 --- /telem observer output ---\n{}\n\
                 --- guest console ---\n           {}",
                platform,
                lang,
                cell.note,
                ctrl_all,
                telem_all,
                tail
            );
        }
        Proof::CountRatio3x | Proof::CountStrict => {
            let ctrl_out = ctrl
                .wait_for_output_count(prefix, 1, Duration::from_secs(2))
                .unwrap_or_else(|_| {
                    let tail = guest_console(&mut guest);
                    guest.kill();
                    ctrl.kill();
                    telem.kill();
                    panic!(
                        "[{} {}] high-sched-task /ctrl produced nothing — the high sched task was \
                         not scheduled ({})\n         guest console:\n           {}",
                        platform, lang, cell.note, tail
                    )
                });
            let tail = guest_console(&mut guest);
            guest.kill();
            ctrl.kill();
            telem.kill();

            let telem_n = nros_tests::count_pattern(&telem_out, prefix);
            let ctrl_n = nros_tests::count_pattern(&ctrl_out, prefix);
            assert!(
                telem_n >= 5,
                "[{} {}] expected ≥5 low-sched-task /telem deliveries, got {telem_n} ({})\n\
                 --- guest console ---\n           {}",
                platform,
                lang,
                cell.note,
                tail
            );
            if matches!(cell.proof, Proof::CountRatio3x) {
                // 10 ms vs 100 ms ⇒ ~10×; a clear ≥3× margin stays robust
                // against native timer jitter and zenoh delivery batching.
                assert!(
                    ctrl_n >= telem_n * 3,
                    "[{} {}] expected the high sched task (/ctrl, 10 ms) to deliver ≥3× the \
                     low sched task (/telem, 100 ms): ctrl={ctrl_n} telem={telem_n} ({})\n\
                     --- guest console ---\n           {}",
                    platform,
                    lang,
                    cell.note,
                    tail
                );
            } else {
                assert!(
                    ctrl_n > telem_n,
                    "[{} {}] ctrl (10 ms sched task) delivered {ctrl_n} ≤ telem's {telem_n} — \
                     the high sched task is not outrunning the low sched task ({})\n\
                     --- guest console ---\n           {}",
                    platform,
                    lang,
                    cell.note,
                    tail
                );
            }
        }
        Proof::SerialTicks(_)
        | Proof::SerialDispatch(_)
        | Proof::ConsoleTicks(_)
        | Proof::LevelOrder
        | Proof::LevelsRun => {
            unreachable!("handled above")
        }
    }
}
