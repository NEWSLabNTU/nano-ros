//! Stage 2 of the ENTRY pipeline: the facts every language pack renders from.
//!
//! RFC-0091 §4 / phase-432 W2.2. The entry emitters each derived these
//! independently — and the `nros::main!()` proc-macro derived them a third
//! time, because it cannot depend on `nros-cli-core` (issue 0083: that pulled
//! the whole planner into every USER's entry build).
//!
//! ## The dependency budget is the design constraint
//!
//! This crate exists to be adoptable by that proc-macro. Its dependency list
//! is `serde` today and may grow only to what the macro already accepts
//! (`nros-pkg-index`, `nros-launch-parser`, `nros-orchestration-ir`). A heavy
//! dependency here lands in every downstream user's build, which is the force
//! that produced the duplication this crate removes. `eyre` in particular
//! stays out: a leaf carries a plain error type, as `nros-lang` does.
//!
//! ## What belongs here, and what does not
//!
//! COMPUTATION belongs here: which family a board key names, which boot shape
//! that family has, the encodings the ABI fixes. SPELLING does not — RFC-0091
//! §8b found the first draft leaking C++ into this stage as a `board_path`
//! like `::nros::board::LinuxBoard`, which a pure-C or Zig pack cannot use.
//! The neutral fact is the board's IDENTITY; how that becomes a call is the
//! pack's business.

#![forbid(unsafe_code)]
#![no_std]

extern crate alloc;

pub mod image;
mod node;
pub mod zephyr_image;

pub use image::{
    AgeRow, ComponentKind, ComponentSeam, FactoryClass, GroupBind, HazardMember, HazardMonitor,
    HazardRow, HazardRung, LoweredBoot, LoweredBootConfig, LoweredProbe, LoweredRunners,
    LoweredSched, LoweredSchedTasks, LoweredServices, LoweredTaskMemory, MissWindowRow, ModeAgeRow,
    ModeDeadlineRow, ModeName, ModeRow, ModeVariantRows, MonitorRow, MonitorTable, NodeBind,
    SchedContext, SchedTaskRow, SchedTaskSetup, SetupNode, TaskStackRow, family_from_str,
};
pub use node::{LoweredEntry, LoweredNode, NodeIdentity, QosOverride, sanitize_pkg};

/// The board families the entry pipeline distinguishes.
///
/// Every key in [`BOARD_KEYS`] collapses onto one of six families. The KEY is
/// what a user writes and what cmake passes; the FAMILY is what the lowering
/// reasons about, and what a pack turns into a call.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BoardFamily {
    /// The host board (`linux`) — phase-500: the host board is Linux-only,
    /// so its family is named for it.
    Linux,
    Zephyr,
    Nuttx,
    Freertos,
    Threadx,
    /// A board with no RTOS (phase-553 W4, RFC-0130): the board crate's
    /// Rust startup (cortex-m-rt) owns reset, and its C-ABI start hands
    /// control to the entry's `app_main`. One executor, no sched tasks.
    Baremetal,
}

/// The boot wrapper a generated entry gets.
///
/// Derived from the family, once. It used to be spelled separately in the
/// per-sched-task and single-executor paths of `emit_cpp`, and the two spellings
/// tested DIFFERENT predicates — they agreed only because a condition seventy
/// lines away excluded the one board they disagree about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootShape {
    /// The kernel calls `main(void)` directly (Zephyr).
    Kernel,
    /// The board's `startup.c` owns `main` and dispatches to `nros_app_main`.
    App,
    /// A host process keeping the POSIX `int main(argc, argv)`.
    Host,
}

impl BoardFamily {
    /// Every family, in a stable order — so a consumer that must handle all of
    /// them iterates rather than lists, and cannot go stale.
    pub const ALL: [BoardFamily; 6] = [
        BoardFamily::Linux,
        BoardFamily::Zephyr,
        BoardFamily::Nuttx,
        BoardFamily::Freertos,
        BoardFamily::Threadx,
        BoardFamily::Baremetal,
    ];

    /// Does this family boot through the board's own `startup.c`?
    ///
    /// Everything except the host: the board owns `main` and dispatches to the
    /// entry's `app_main`, so a generated `int main` would be a second `main`
    /// in an image whose board already defines one. Zephyr is embedded but the
    /// KERNEL calls `main(void)`, which is why boot shape is three-valued and
    /// not this predicate.
    pub fn is_embedded(self) -> bool {
        self != BoardFamily::Linux
    }

    /// Does this family's boards honor the per-entry executor sizing an entry
    /// bake emits?
    ///
    /// Only the hosted boards override `BoardEntry::run_with_deploy_sized`
    /// (phase-271 / issue 0110); every firmware board takes the default trait
    /// body, which drops the sizing and opens at the build-time `MAX_CBS`. So
    /// this is a property of the FAMILY, and it lives here because two
    /// namespaces ask it — the entry board keys
    /// (`executor_sizing::board_honors_entry_sizing`, which the `nros::main!`
    /// bake reads) and the board catalog's platform kinds (which the CLI bake
    /// reads). Issue 1397: those two used to be one string doing both jobs,
    /// and the string was neither.
    pub fn honors_entry_sizing(self) -> bool {
        self == BoardFamily::Linux
    }

    /// The C-ABI runners this family exports, or `None` when it has no C
    /// board surface at all.
    ///
    /// Issue 1285. This is the ONE record of which symbol a C entry calls.
    /// The runner names used to live in `emit_c`'s own table, while this
    /// predicate lived here, and nothing tied the two. The table's ThreadX arm
    /// named `nros_board_threadx_run_sched_tasks`, a symbol that exists nowhere (in
    /// neither the pre- nor the post-1442 spelling). Now
    /// the predicate is derived from the names, so the two cannot disagree.
    ///
    /// The names are carried, not assembled from a prefix. The C ABI does not
    /// name them uniformly: `native` keeps the `_named` suffix its
    /// two-overload history left behind, and the RTOS runners have no such
    /// pair. EVERY name here carries the `_ns` suffix that the
    /// launch-declared NAMESPACE added when it became a runner argument —
    /// issue 1434 for the `run_components` half, issue 1442 for the
    /// `run_sched_tasks` half — and all six are additive symbols, because an entry
    /// TU generated before either change still calls the older spelling and
    /// those are what it must keep resolving to. Where each is DEFINED:
    ///
    /// - `Native` — `nros_board_native_run_components_named_in` and
    ///   `nros_board_native_run_sched_tasks_in`, both `extern "C"` in Rust
    ///   (`packages/api/nros-cpp/src/lib.rs`). They took the executor storage
    ///   from the entry last (issue 1597); the `_ns` spellings stay defined for
    ///   a TU generated before that.
    /// - `Freertos`, `Zephyr`, `Nuttx` — ONE `run_components`,
    ///   `nros_board_rtos_run_components_in`
    ///   (`packages/boards/nros-board-common/c/nros_rtos_run_components.c`),
    ///   because the single-executor path differs only in a per-tick yield.
    ///   `run_sched_tasks` is per-board: a FreeRTOS task, a Zephyr `k_thread` and a
    ///   NuttX pthread are three different things. The three are
    ///   `nros_board_{freertos,zephyr,nuttx}_run_sched_tasks_in`, in each board
    ///   crate's `c/<rtos>_run_sched_tasks.c`. Every RTOS runner is the `_in` twin
    ///   (Zephyr's sched tasks in issue 1551, the rest in issue 1568): it takes the
    ///   executor storage from the entry rather than the heap — see
    ///   [`CAbiRunners::takes_executor_storage`]. The `_ns` spellings stay
    ///   defined for a TU generated before that.
    /// - `Threadx` — the same shared `nros_board_rtos_run_components_in`, and NO
    ///   `run_sched_tasks` (issue 1286). ThreadX's C++ `run_components` is the
    ///   FreeRTOS one line for line, and the shared runner already has no
    ///   per-tick yield off Zephyr, so there was nothing ThreadX-specific to
    ///   write. The CMake lane compiles the TU into the app target (both
    ///   `cmake/board/nano-ros-board-*threadx*.cmake`). The cargo lane does
    ///   not: `nros-board-threadx-linux`'s glue is `+whole-archive`
    ///   (issue 0582), so the runner there would pull `nros_cpp_*` into every
    ///   Rust ThreadX image.
    ///
    /// Each half is its own `Option` because the two land independently.
    /// ThreadX is the family that uses that: a `Some` with one `None` in it.
    /// A multi-sched-task ThreadX plan therefore takes the single-executor
    /// sched-context path in the C pack, exactly as it does in the C++ one
    /// (`Plan::executor_shape` reads the `run_sched_tasks` half).
    ///
    /// `nros-cli-core/tests/board_key_table.rs` checks that every name here is
    /// defined in the tree.
    pub fn c_abi_runners(self) -> Option<CAbiRunners> {
        match self {
            BoardFamily::Linux => Some(CAbiRunners {
                run_components: Some("nros_board_native_run_components_named_in"),
                run_sched_tasks: Some("nros_board_native_run_sched_tasks_in"),
                run_sched_tasks_backed: None,
                // phase-509 P10 -- one worker thread per level over the
                // core's one executor (nros-cpp).
                run_levels: Some("nros_board_native_run_levels_in"),
                // Issue 1597 — the host too. Its runners are Rust and used to
                // build each `CppContext` on a stack (`size_of`-exact, but
                // priced by nothing and a second road beside the shared one);
                // now they take the entry's `.bss` like every RTOS runner.
                takes_executor_storage: true,
                // A host thread's stack is the process's to map.
                sched_task_memory: None,
            }),
            BoardFamily::Freertos => Some(CAbiRunners {
                run_components: Some("nros_board_rtos_run_components_in"),
                run_sched_tasks: Some("nros_board_freertos_run_sched_tasks_memory_in"),
                run_sched_tasks_backed: None,
                // phase-509 P10 -- one worker task per level over the core's
                // one executor, whose scheduler the entry owns.
                run_levels: Some("nros_board_freertos_run_levels_in"),
                takes_executor_storage: true,
                // Issue 1598 — each spawned sched task's stack + TCB are the entry's
                // statics (`xTaskCreateStatic`), not heap_4 blocks. The
                // runner boots the LEAST urgent sched task, the last of the table.
                // 256 KiB is issue 0126's verified sched task stack (64 KiB
                // HardFaults at the first context switch); it moved here
                // from the runner so the number sits where it is reserved.
                sched_task_memory: Some(SchedTaskMemory {
                    header: "rclc/detail/sched_task_memory_freertos.h",
                    boot_sched_task: BootSchedTask::Last,
                    default_stack_bytes: 262_144,
                    // phase-509 P10 -- a level that declares no stack gets
                    // `NROS_LEVEL_STACK_BYTES`: its largest member's stack
                    // plus the worker frame.
                    derives_level_stacks: true,
                }),
            }),
            BoardFamily::Zephyr => Some(CAbiRunners {
                run_components: Some("nros_board_rtos_run_components_in"),
                run_sched_tasks: Some("nros_board_zephyr_run_sched_tasks_memory_in"),
                // Issue 1970 -- and its per-sched-task-sized twin.
                run_sched_tasks_backed: Some("nros_board_zephyr_run_sched_tasks_backed_in"),
                // phase-509 P9 -- the levels runner every generated Zephyr
                // entry calls: one worker per level over the core's
                // scheduler, whose backing the entry owns.
                run_levels: Some("nros_board_zephyr_run_levels_in"),
                takes_executor_storage: true,
                // Issue 1232 — each spawned sched task's thread + stack are the
                // entry's `K_THREAD_STACK_DEFINE`, sized from the sched task's own
                // `stack_bytes`; the fixed pool slot ignored it. The runner
                // boots `sched_tasks[0]` (Zephyr is lower-number-wins and the table
                // is descending, issue 0251). 0 = the header's default,
                // CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES, which keeps that knob's
                // meaning for a sched task that declares nothing.
                sched_task_memory: Some(SchedTaskMemory {
                    header: "rclc/detail/sched_task_memory_zephyr.h",
                    boot_sched_task: BootSchedTask::First,
                    default_stack_bytes: 0,
                    // phase-509 P9 -- a level that declares no stack gets
                    // `NROS_LEVEL_STACK_BYTES`: its largest member's stack
                    // plus the worker frame.
                    derives_level_stacks: true,
                }),
            }),
            BoardFamily::Nuttx => Some(CAbiRunners {
                run_components: Some("nros_board_rtos_run_components_in"),
                run_sched_tasks: Some("nros_board_nuttx_run_sched_tasks_in"),
                run_sched_tasks_backed: None,
                // phase-509 P10 -- one SCHED_FIFO pthread per level over the
                // core's one executor, whose scheduler the entry owns.
                run_levels: Some("nros_board_nuttx_run_levels_in"),
                takes_executor_storage: true,
                // phase-509 P10 -- each spawned level's stack is the entry's
                // static (`pthread_attr_setstack`), sized from its members
                // when it declares none; the boot level runs on `app_main`'s
                // thread, the last row. 16 KiB is the stack every sched task pthread
                // got before (`NROS_NUTTX_SCHED_TASK_STACK_BYTES`).
                sched_task_memory: Some(SchedTaskMemory {
                    header: "rclc/detail/sched_task_memory_nuttx.h",
                    boot_sched_task: BootSchedTask::Last,
                    default_stack_bytes: 16_384,
                    derives_level_stacks: true,
                }),
            }),
            // phase-553 W4 -- bare metal takes ThreadX's shape: the shared
            // runner (its per-tick yield is Zephyr-only), and nothing per
            // task, because there is no scheduler to spawn one on. The
            // board's cmake overlay compiles the runner TU into the app.
            BoardFamily::Threadx | BoardFamily::Baremetal => Some(CAbiRunners {
                run_components: Some("nros_board_rtos_run_components_in"),
                run_sched_tasks: None,
                run_sched_tasks_backed: None,
                run_levels: None,
                takes_executor_storage: true,
                sched_task_memory: None,
            }),
        }
    }

    /// Whether this family ships a C-ABI `run_components`, i.e. whether a
    /// `--lang c` entry can be rendered by the C pack instead of being routed
    /// to the C++ one.
    ///
    /// phase-432 W3.1. This is the predicate the routing rule needs, and it is
    /// NOT `is_embedded()`, which is what it used to ask. The two agreed only
    /// while `native` was the sole family with a C runner. They are different
    /// questions, and conflating them made a family-wide assumption out of a
    /// per-board fact.
    ///
    /// One home, because four sites consume it: the pack router
    /// (`entry_pack_for`), the emitter's own refusal, the CLI's emit dispatch,
    /// and the CMake extension/`LANGUAGES` decision. It is DERIVED from
    /// [`c_abi_runners`](Self::c_abi_runners) (issue 1285), so the routing
    /// and the symbol the C pack names come from one record.
    ///
    /// The benefit is RMW-CONDITIONAL and this predicate does not encode that.
    /// A C runner drops the C++ toolchain requirement for zenoh and XRCE, but
    /// not for cyclonedds or uORB, whose RMW libraries are themselves C++. The
    /// entry language and the RMW's own language are separate facts, so the
    /// routing answers only the first.
    pub fn has_c_run_components(self) -> bool {
        self.c_abi_runners()
            .is_some_and(|r| r.run_components.is_some())
    }

    /// The key a sched task's per-RTOS sub-table is read under:
    /// `[tasks.<name>.<rtos>]`, rlm's `SchedTaskDef::platform`, and
    /// `nros-orchestration-ir`'s `rtos_spec`.
    ///
    /// This is `as_str()` for every family but the host, which is spelled
    /// `posix` there. That is the platform the host build runs on, not the
    /// board it names.
    pub fn sched_task_rtos_key(self) -> &'static str {
        match self {
            BoardFamily::Linux => "posix",
            // phase-553 W4 -- a board with no RTOS has no
            // `[tasks.<name>.<rtos>]` sub-table. Giving it a family for its
            // C/C++ entry must not change what a Rust image on the same key
            // resolves, which was this key before the family existed.
            BoardFamily::Baremetal => NO_RTOS_SCHED_TASK_KEY,
            other => other.as_str(),
        }
    }

    /// The boot wrapper this family's entry needs.
    pub fn boot_shape(self) -> BootShape {
        match self {
            BoardFamily::Zephyr => BootShape::Kernel,
            BoardFamily::Linux => BootShape::Host,
            // Bare metal: the board's start (`nros_board_<board>_start`,
            // called from the board overlay's `main`) dispatches to
            // `app_main` like an RTOS `startup.c` does.
            BoardFamily::Nuttx
            | BoardFamily::Freertos
            | BoardFamily::Threadx
            | BoardFamily::Baremetal => BootShape::App,
        }
    }

    /// The family's canonical name — the same string the serde repr uses.
    pub fn as_str(self) -> &'static str {
        match self {
            BoardFamily::Linux => "linux",
            BoardFamily::Zephyr => "zephyr",
            BoardFamily::Nuttx => "nuttx",
            BoardFamily::Freertos => "freertos",
            BoardFamily::Threadx => "threadx",
            BoardFamily::Baremetal => "baremetal",
        }
    }
}

/// The C-ABI runners a board family exports. See
/// [`BoardFamily::c_abi_runners`].
///
/// Each half is independently optional. A family may ship `run_components`
/// without `run_sched_tasks`: ThreadX does (issue 1286).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CAbiRunners {
    /// The single-executor runner: `(…, setup) -> int32_t`, or
    /// `(…, setup, storage, bytes) -> int32_t` when
    /// [`takes_executor_storage`](Self::takes_executor_storage).
    pub run_components: Option<&'static str>,
    /// The one-task-per-sched-task runner: `(…, sched_tasks, n_sched_tasks) -> int32_t`, or
    /// `(…, sched_tasks, n_sched_tasks, storage, stride) -> int32_t` when
    /// [`takes_executor_storage`](Self::takes_executor_storage).
    pub run_sched_tasks: Option<&'static str>,
    /// Issue 1970 -- the sched task runner for a PER-SCHED-TASK-SIZED image:
    /// `(…, sched_tasks, n_sched_tasks, storage, stride, backings, task_memory) -> int32_t`,
    /// where `backings[i]` is sched task `i`'s own executor backing, sized by the
    /// per-build header's `NROS_CPP_SCHED_TASK_BACKING_SIZE_<i>`. The entry calls it
    /// when that header publishes `NROS_CPP_SCHED_TASK_COUNT` equal to its own sched task
    /// count, and [`run_sched_tasks`](Self::run_sched_tasks) otherwise. `None` for a family
    /// whose runner has no such twin (its sched tasks keep one whole-image executor
    /// each).
    pub run_sched_tasks_backed: Option<&'static str>,
    /// phase-509 P9 (RFC-0108) -- the LEVELS runner:
    /// `(…, sched tasks, n_sched_tasks, storage, stride, backings, task_memory,
    /// scheduler_backing, scheduler_bytes) -> int32_t`. Each row of the sched task
    /// table is one level; the core's scheduler lives in the entry's
    /// `NROS_CPP_SCHEDULER_BACKING_SIZE_0` static, and `backings` is the
    /// [`run_sched_tasks_backed`](Self::run_sched_tasks_backed) array or NULL. When a
    /// family has one, the entry calls it in place of both sched task runners.
    pub run_levels: Option<&'static str>,
    /// Issues 1551 + 1568 — this family's runners take the executor storage
    /// from the CALLER, and the entry emits it as ONE file-scope static: `n`
    /// blocks of `NROS_CPP_EXECUTOR_STORAGE_SIZE` rounded to 8, one per sched task
    /// (`__nros_sched_task_executor_storage`) or one for the single executor
    /// (`__nros_executor_storage`). The runner asks the linked library whether
    /// the block is big enough (`nros_cpp_executor_storage_check`) and refuses
    /// one that is not.
    ///
    /// ONE flag for both runners, because it is one method: the runners that
    /// did not take storage took it out of the platform heap, per sched task, at a
    /// size compiled from a `__has_include` fallback wherever the per-build
    /// header was out of reach — 81,920 bytes on NuttX against an 88,560-byte
    /// executor. As `.bss` the same bytes are sized by the build, placed by
    /// the linker and named by `mem-report`. Every family is `true`: `native`
    /// was the last exception (its Rust runners built the context on a stack)
    /// and took the same method in issue 1597.
    pub takes_executor_storage: bool,
    /// Issues 1598 + 1232 — the sched task runner also takes each SPAWNED sched task's
    /// task memory (stack + control block) from the entry, which declares
    /// them as statics sized from the sched task's `stack_bytes`: `run_sched_tasks` is
    /// then `(…, storage, stride, task_memory) -> int32_t`. `None` keeps the
    /// kernel allocating the stack.
    pub sched_task_memory: Option<SchedTaskMemory>,
}

/// How a family's generated entry declares its sched tasks' memory. See
/// [`CAbiRunners::sched_task_memory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SchedTaskMemory {
    /// The header the entry includes for the per-RTOS spelling
    /// (`NROS_SCHED_TASK_MEMORY_DEFINE` / `NROS_SCHED_TASK_MEMORY` /
    /// `NROS_SCHED_TASK_MEMORY_NONE`).
    pub header: &'static str,
    /// Which sched task the runner runs on the CALLER's task, which therefore gets
    /// no memory. The runner REFUSES an entry that disagrees, so a drift here
    /// is a boot-time refusal naming the cause, never a sched task with no stack.
    pub boot_sched_task: BootSchedTask,
    /// The stack a sched task that declares no `stack_bytes` gets, stated where it
    /// is reserved. The port's floor is applied on top by the header's macro
    /// (issue 0667: a task size is a floor the port raises). `0` hands the
    /// choice to the header, which names the board's own knob (Zephyr:
    /// CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES).
    pub default_stack_bytes: u64,
    /// phase-509 P9 (RFC-0108 D3) -- a spawned level that declares no
    /// `stack_bytes` gets a stack DERIVED from its members (the header's
    /// `NROS_LEVEL_STACK_BYTES(member)`: the largest member's stack, or the
    /// port's per-callback default for a member that states none, plus the
    /// worker's own frame), never the platform's thread default. `false`
    /// keeps [`default_stack_bytes`](Self::default_stack_bytes).
    pub derives_level_stacks: bool,
}

/// Issue 2732 -- what a Rust entry spawns its sched tasks on
/// ([`BoardFamily::rust_spawned_task_stacks`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpawnedTaskStacks {
    /// The sum of the spawned tasks' stated stacks.
    pub stated_bytes: u64,
    /// How many spawned tasks state none, so take the port's default.
    pub on_app_stack: usize,
}

/// Which sched task of a highest-priority-first table a runner boots on the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BootSchedTask {
    /// `sched_tasks[0]` — Zephyr, whose table is in descending RAW priority number
    /// and lower-number-wins, so index 0 is the least urgent.
    First,
    /// `sched_tasks[n - 1]` — FreeRTOS, bigger-number-wins (issue 0636).
    Last,
}

impl SchedTaskMemory {
    /// The stack each sched task of an `n`-sched task table gets, by sched task index: `None`
    /// for the boot sched task, the declared `stack_bytes` (or the default) for
    /// every spawned one.
    pub fn stacks(&self, declared: &[Option<u64>]) -> alloc::vec::Vec<Option<u64>> {
        let boot = match self.boot_sched_task {
            BootSchedTask::First => 0,
            BootSchedTask::Last => declared.len().saturating_sub(1),
        };
        declared
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (i != boot).then_some(match d {
                    Some(b) if *b > 0 => *b,
                    _ => self.default_stack_bytes,
                })
            })
            .collect()
    }
}

impl BoardFamily {
    /// The stack of each sched task a RUST entry (`nros::main!`) reserves as an
    /// entry-owned static, in sched-task order: `Some(bytes)` for a spawned
    /// task (`0` = the port's default, which gets no static: Zephyr's pool
    /// slot, sized by a Kconfig knob the cargo lane cannot read), `None` for the
    /// boot task, which runs on the caller's. `None` overall for a family whose
    /// Rust runner takes no entry memory.
    ///
    /// The ONE rule: `nros::main!` reserves exactly these, and `nros build`
    /// states them to the stack-floor check (issue 2784), so the check and the
    /// reservation cannot disagree.
    pub fn rust_entry_task_stacks(
        &self,
        declared: &[Option<u64>],
    ) -> Option<alloc::vec::Vec<Option<u64>>> {
        if !matches!(self, BoardFamily::Freertos | BoardFamily::Zephyr) {
            return None;
        }
        Some(self.c_abi_runners()?.sched_task_memory?.stacks(declared))
    }

    /// Which task of a highest-priority-first table a RUST entry's runner
    /// runs on the caller's thread (the boot task); every other task is
    /// spawned. `None` for a family whose Rust entry runs no sched tasks.
    ///
    /// The C runners' rule where the family has one (FreeRTOS, Zephyr,
    /// NuttX: the Rust runners boot the same task). ThreadX's C runner runs no
    /// sched tasks, and its Rust runner (`nros_board_threadx`'s
    /// `run_sched_tasks_entry`) boots `sched_tasks[0]` on the
    /// `tx_application_define` app thread and spawns the rest from the byte
    /// pool. Issue 2732 counts the spawned ones in that pool, and issue 2784
    /// checks each.
    /// Issue 2732 -- the stacks a RUST entry's runner spawns its sched tasks
    /// on, from each task's `declared` stack (authored, or derived from its
    /// members), in sched-task order: every task but
    /// [`rust_boot_sched_task`](Self::rust_boot_sched_task)'s. A spawned task
    /// that states a stack adds it to `stated_bytes`; one that states none
    /// (`None` or `0`) is counted in `on_app_stack`, the port's default.
    /// `None` for a family whose Rust entry runs no sched tasks.
    ///
    /// The ONE rule: `nros build` states it in the image's sizing descriptor,
    /// and `nros::main!` refuses an image whose own table disagrees with it.
    pub fn rust_spawned_task_stacks(&self, declared: &[Option<u64>]) -> Option<SpawnedTaskStacks> {
        let boot = match self.rust_boot_sched_task()? {
            BootSchedTask::First => 0,
            BootSchedTask::Last => declared.len().saturating_sub(1),
        };
        let mut out = SpawnedTaskStacks::default();
        for (i, d) in declared.iter().enumerate() {
            if i == boot {
                continue;
            }
            match d {
                Some(b) if *b > 0 => out.stated_bytes += *b,
                _ => out.on_app_stack += 1,
            }
        }
        Some(out)
    }

    pub fn rust_boot_sched_task(&self) -> Option<BootSchedTask> {
        match self {
            BoardFamily::Threadx => Some(BootSchedTask::First),
            _ => self
                .c_abi_runners()?
                .sched_task_memory
                .map(|m| m.boot_sched_task),
        }
    }
}

impl CAbiRunners {
    /// Whether a sched-task entry must emit the sched tasks' executor storage for its
    /// runner — `run_sched_tasks` exists and takes it. The one reading both entry
    /// packs use.
    pub fn sched_tasks_take_static_storage(&self) -> bool {
        self.run_sched_tasks.is_some() && self.takes_executor_storage
    }

    /// Whether a single-executor C entry must emit its executor's storage for
    /// `run_components` — the runner exists and takes it. The C++ pack does
    /// not ask: its `Board::run_components` reaches the same `.bss` shape
    /// through `Node::GlobalStorageHolder<0>::storage`.
    pub fn components_take_static_storage(&self) -> bool {
        self.run_components.is_some() && self.takes_executor_storage
    }
}

/// Every board key the entry pipeline knows, and the family it names. This is
/// the ONE table (issue 1285).
///
/// It used to be derived four times, and the four disagreed:
/// - `board_family` here was a `match` whose `_ => Native` turned any unknown
///   key into a host build.
/// - `nros-cli-core`'s `board_to_rtos` was a SUBSTRING match, so `s32z270`,
///   `an536`, `armfvp` and `fvp-aemv8r-smp` read as `posix`.
/// - The proc-macro's `known_boards_csv` was a hand-written list.
/// - The Rust pack's `board_path_for` had its own key set.
///
/// [`board_family`] and `board_to_rtos` now read this table. The Rust pack's
/// key set, `nros_orchestration_ir::BOARD_PATHS`, is Rust-pack-local spelling
/// and stays in its own crate. `nros-cli-core/tests/board_key_table.rs`
/// checks it against this table, and checks this table against the board
/// descriptors both ways (issue 1902): every descriptor `names` entry on an
/// RTOS platform is a row here with that platform's family, and every row
/// resolves in the board catalog.
///
/// Rows, by family:
/// - Zephyr: every Phase 215 board (FVP, qemu-zephyr, …) compiles with
///   `__ZEPHYR__` and shares the one metadata-driven adapter.
/// - NuttX (phase 238): the network is up at kernel boot, so these share the
///   lifecycle adapter. `nuttx-riscv` is the Rust spelling of `rv-virt-nuttx`
///   (phase-337 W3).
/// - FreeRTOS: phase 240.6 / phase-263 C2b, plus phase-370's
///   `freertos-posix` and phase-372/385's S32Z270 and MPS3-AN536.
///   `freertos-posix` is a HOST process whose nodes still run as FreeRTOS
///   TASKS, so it belongs here and not with `native`. It once fell through to
///   the host default, a silent wrong answer that surfaced only at link, when
///   `app_main` came up undefined.
/// - ThreadX (phase 246): the host sim and bare-metal qemu-riscv64.
///
/// - Bare metal (phase-553 W4, RFC-0130): every name of the mps2-an385
///   bare-metal descriptor, plus the bare `mps2-an385` Rust key. The family's
///   sched task key is still [`NO_RTOS_SCHED_TASK_KEY`], so a Rust image on
///   these keys resolves exactly what it did before they had a family.
pub const BOARD_KEYS: &[(&str, BoardFamily)] = &[
    // Issue 1109 / phase-500 — the host board's key is its descriptor's
    // `names` (`packages/boards/linux/nros-board.toml`), and nothing else:
    // `linux`, because the board is Linux-only. `native` was dropped
    // (phase-500 W1) and is refused with a hint by [`retired_board_key_hint`];
    // `posix` is the PLATFORM and no board's name. `board_key_table.rs` holds
    // this row, `HOST_BOARD_KEYS`, `BOARD_PATHS` and the descriptor together.
    ("linux", BoardFamily::Linux),
    // Issue 2852 — a Linux cross board: the same runtime, cross-built
    // (`nros_orchestration_ir::LINUX_CROSS_BOARD_KEYS`).
    ("linux-aarch64-musl", BoardFamily::Linux),
    // ONE key for the zephyr descriptor. `native_sim/native/64` was a second
    // from phase-445 W5 until issue 1519, because bringups authored it as an
    // image board; that is Zephyr's id, which `nros build` now refuses on an
    // image (naming `zephyr`), so a key here would accept what the CLI does
    // not.
    ("zephyr", BoardFamily::Zephyr),
    ("fvp-aemv8r-smp", BoardFamily::Zephyr),
    // Issue 2631 -- the S32Z270 RTU0 R52 on Zephyr (`s32z2xxdc2@D/s32z270/rtu0`).
    ("s32z270-rtu0-zephyr", BoardFamily::Zephyr),
    // Issue 1902 — every name a board descriptor publishes is a key here, with
    // its descriptor's family; `board_key_table.rs` derives that from the
    // catalog, so a new descriptor name with no row is red. These two are
    // `sched_task = "scaffold"` Zephyr boards, keyed like the scaffold an536 below.
    // `armfvp` was a row until then: it is Zephyr's FVP RUNNER, not a board's
    // name, and no catalog lookup could find it.
    ("mps2-an385-zephyr", BoardFamily::Zephyr),
    ("qemu-cortex-a53", BoardFamily::Zephyr),
    // phase-524 W3 — the Nucleo-F767ZI, the book's Renode-twinned board.
    ("nucleo-f767zi-zephyr", BoardFamily::Zephyr),
    // phase-524 W3 -- the Pico W, a hardware-only board.
    ("rpi-pico-w-zephyr", BoardFamily::Zephyr),
    ("nuttx", BoardFamily::Nuttx),
    ("qemu-armv7a-nuttx", BoardFamily::Nuttx),
    ("rv-virt-nuttx", BoardFamily::Nuttx),
    ("nuttx-riscv", BoardFamily::Nuttx),
    ("freertos", BoardFamily::Freertos),
    // `freertos-qemu-mps2-an385` (the retired `-bsp` crate's spelling of this
    // board) left with issue 1902: no descriptor names it.
    ("mps2-an385-freertos", BoardFamily::Freertos),
    ("freertos-posix", BoardFamily::Freertos),
    ("s32z270-freertos", BoardFamily::Freertos),
    ("s32z270", BoardFamily::Freertos),
    // Issue 2632 -- the NXP RTD variant of the same board.
    ("s32z270-freertos-rtd", BoardFamily::Freertos),
    ("mps3-an536-freertos", BoardFamily::Freertos),
    ("an536", BoardFamily::Freertos),
    ("threadx", BoardFamily::Threadx),
    ("threadx-linux", BoardFamily::Threadx),
    // Issue 1902 — `threadx-riscv64` is the qemu-riscv64 descriptor's own name;
    // the catalog accepted it and the typed entry refused it.
    ("threadx-riscv64", BoardFamily::Threadx),
    ("rv-virt-threadx", BoardFamily::Threadx),
    ("mps2-an385-baremetal", BoardFamily::Baremetal),
    ("baremetal", BoardFamily::Baremetal),
    ("bare-metal", BoardFamily::Baremetal),
    ("mps2-an385", BoardFamily::Baremetal),
    ("rtic-mps2-an385", BoardFamily::Baremetal),
];

/// A board key that is not in [`BOARD_KEYS`].
///
/// Its `Display` names every known key, so the person who wrote the key can
/// fix it without reading this crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownBoard {
    pub key: alloc::string::String,
}

impl core::fmt::Display for UnknownBoard {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(hint) = retired_board_key_hint(&self.key) {
            return f.write_str(&hint);
        }
        write!(
            f,
            "unknown board key `{}` — the entry pipeline knows: ",
            self.key
        )?;
        for (i, key) in known_board_keys().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(key)?;
        }
        Ok(())
    }
}

impl core::error::Error for UnknownBoard {}

/// Board keys that do not select a board, each with the key to write instead
/// and why the key is not a board's name.
///
/// phase-500 W1 — `native` selected the host board until the maintainer's
/// 2026-10-14 ruling: `native` names the whole class of general-purpose hosts
/// (Linux, macOS, Windows), while the board under every host image,
/// `nros-board-linux`, builds on Linux only (`apply_sched_task_affinity`'s
/// `cpu_set_t`/`sched_setaffinity` fail on darwin, windows and freebsd). So the
/// selector claimed more than the board delivers, and `linux` is the one name.
///
/// phase-500 W5 — `posix` is the PLATFORM (`nros-platform-posix`), and it once
/// reached the host board as a board key through the catalog's platform
/// fallback (`BoardCatalog::resolve_deploy`) and as a `nros new --platform`
/// alias. It is refused the same way now.
///
/// Every consumer that refuses an unknown board key asks
/// [`retired_board_key_hint`] first, so a retired key gets ONE message — the
/// replacement — wherever it is written, instead of a list of known keys to
/// search. This is a REFUSAL table: nothing maps a key through it.
///
/// Issue 2063 — `qemu-mps2-an385` named the EMULATOR (RFC-0093 R3) for the
/// board whose canonical name, index key and cmake module is
/// `mps2-an385-baremetal`. Refused the same way, never mapped: a silent alias
/// is how a reader learns a word the project retired. Each `why` carries its
/// own provenance, since the rows no longer share one.
///
/// Issue 2101 — `threadx-qemu-riscv64` named the emulator the same way for the
/// board whose RFC-0093 §4 name is `rv-virt-threadx`.
// user-surface: table
pub const RETIRED_BOARD_KEYS: &[(&str, &str, &str)] = &[
    // phase-500.
    (
        "native",
        "linux",
        "`native` names every general-purpose host, and the host board builds on Linux only",
    ),
    // phase-500.
    (
        "posix",
        "linux",
        "`posix` is the platform (`nros-platform-posix`), not a board",
    ),
    // RFC-0093 R3, issue 2063.
    (
        "qemu-mps2-an385",
        "mps2-an385-baremetal",
        "`qemu-mps2-an385` names the emulator, not the board: QEMU is how the AN385 image is \
         RUN, and the board's one name is its index key",
    ),
    // RFC-0093 R3, issue 2101.
    (
        "threadx-qemu-riscv64",
        "rv-virt-threadx",
        "`threadx-qemu-riscv64` names the emulator, not the board: QEMU is how the RISC-V \
         `virt` image is RUN, and the board's one name is its index key",
    ),
];

/// Board keys whose BOARD is gone, with no replacement to name: `(key, why)`.
///
/// [`RETIRED_BOARD_KEYS`] renames a board; this table removes one. The same
/// [`retired_board_key_hint`] answers both, so a removed key is refused with
/// its reason wherever it is written instead of as an unknown word.
///
/// phase-521 W6 — the ESP32-C3 under QEMU (`nros-board-esp32-qemu`, every name
/// it answered to) retired under RFC-0113 D5: it had no receive interrupt and
/// no one-shot timer behind a wake object, so its executor could not park and
/// nano-ros could not keep its real-time wait promise there.
// user-surface: table
pub const REMOVED_BOARD_KEYS: &[(&str, &str)] = &[
    ("esp32-c3-baremetal", ESP32_REMOVED),
    ("esp32-qemu", ESP32_REMOVED),
    ("esp32-c3", ESP32_REMOVED),
    ("esp32c3", ESP32_REMOVED),
    ("esp32", ESP32_REMOVED),
];

// RFC-0113 D5; issue 1525.
// user-surface: table
const ESP32_REMOVED: &str = "the ESP32-C3 board is retired with no replacement: it had \
     no receive interrupt and no one-shot timer behind a wake object, so an executor \
     on it could not park, and nano-ros does not support a board where it cannot keep \
     its real-time wait promise";

/// The refusal for a retired board key (see [`RETIRED_BOARD_KEYS`] and
/// [`REMOVED_BOARD_KEYS`]), naming its replacement or its reason; `None` for
/// any other key.
pub fn retired_board_key_hint(key: &str) -> Option<alloc::string::String> {
    if let Some((_, why)) = REMOVED_BOARD_KEYS.iter().find(|(old, _)| *old == key) {
        return Some(alloc::format!("board `{key}` is retired: {why}."));
    }
    let (_, now, why) = RETIRED_BOARD_KEYS.iter().find(|(old, _, _)| *old == key)?;
    Some(alloc::format!(
        "board `{key}` is retired: write `{now}`. {why}."
    ))
}

/// The keys of [`BOARD_KEYS`], in table order.
pub fn known_board_keys() -> impl Iterator<Item = &'static str> {
    BOARD_KEYS.iter().map(|(key, _)| *key)
}

/// Which family a board key names.
///
/// An unknown key is an ERROR that names the known keys (issue 1285). This
/// used to fall back to [`BoardFamily::Linux`], which made an embedded key
/// the table had not learned look exactly like a host build. The failure then
/// arrived minutes later, at link, as an undefined `app_main`.
pub fn board_family(board: &str) -> Result<BoardFamily, UnknownBoard> {
    BOARD_KEYS
        .iter()
        .find(|(key, _)| *key == board)
        .map(|(_, family)| *family)
        .ok_or_else(|| UnknownBoard { key: board.into() })
}

impl BoardFamily {
    /// The entry shape this family's platform imposes, if any (RFC-0112 D5,
    /// phase-562 W8): `zephyr` for Zephyr, which owns `main`, so the entry is
    /// a `rust_main` staticlib export. This is what `nros::main!` and the Rust
    /// entry pack pass to `nros_orchestration_ir::image_framework` as the
    /// board's `entry_shape`, since neither has the descriptor; the CLI reads
    /// the descriptor's `entry_kind = "zephyr-staticlib"` instead, and
    /// `nros-cli-core/tests/board_key_table.rs` holds the two to one answer for
    /// every descriptor name.
    #[must_use]
    pub fn entry_shape(self) -> Option<&'static str> {
        match self {
            BoardFamily::Zephyr => Some("zephyr"),
            BoardFamily::Linux
            | BoardFamily::Nuttx
            | BoardFamily::Freertos
            | BoardFamily::Threadx
            | BoardFamily::Baremetal => None,
        }
    }
}

/// The RTOS family of a board descriptor's `platform`, or `None` for a
/// platform this table does not know.
///
/// Issue 3049. The family used to come from [`BOARD_KEYS`] alone, so an
/// out-of-tree board (a descriptor on `NROS_EXTRA_BOARD_PATH`) had none: a
/// Zephyr one got the owned-spin entry and did not compile. The descriptor's
/// `platform` is the board's own statement, read the same way for every
/// board; `every_in_tree_descriptor_platform_agrees_with_its_key_family`
/// holds this table to [`BOARD_KEYS`] for the in-tree boards
/// (in nros-macros, which has the descriptors' parser).
#[must_use]
pub fn family_for_platform(platform: &str) -> Option<BoardFamily> {
    Some(match platform {
        "posix" => BoardFamily::Linux,
        "zephyr" => BoardFamily::Zephyr,
        "nuttx" => BoardFamily::Nuttx,
        "freertos" => BoardFamily::Freertos,
        "threadx-linux" | "threadx-riscv64" => BoardFamily::Threadx,
        "bare-metal" => BoardFamily::Baremetal,
        _ => return None,
    })
}

/// The entry shape the board `key` imposes ([`BoardFamily::entry_shape`]);
/// `None` for a key outside [`BOARD_KEYS`] (an out-of-tree board states its
/// own, through its crate's `[package.metadata.nros.board] framework`).
#[must_use]
pub fn entry_shape_for_key(key: &str) -> Option<&'static str> {
    board_family(key).ok().and_then(BoardFamily::entry_shape)
}

/// The sched task key a board with NO RTOS family resolves to: the empty string,
/// which names no `[tasks.<name>.<rtos>]` sub-table.
///
/// Issue 1285 follow-up. Each lenient caller used to spell its own fallback.
/// `plan_from_model` wrote `""`, while the proc-macro and the CLI's
/// `codegen-system` wrote `"posix"` from a SUBSTRING match. So an RTIC entry
/// read its sched tasks from the host's sub-table in one Rust producer and from none
/// in the other. What this key means downstream:
/// - `resolve_sched_tasks` refuses an AUTHORED sched task (`SchedTaskResolveError::NoRtosFamily`):
///   there is no sub-table to read and no task to run it. The degenerate
///   default sched task is unaffected.
/// - `sched_caps_for` answers the bare-metal caps.
/// - `derive_sched_tasks_from_contracts` derives no sched task, and records a degradation
///   for each node it would have placed.
pub const NO_RTOS_SCHED_TASK_KEY: &str = "";

/// The `[tasks.<name>.<rtos>]` key for an entry board key, for a caller where
/// an UNKNOWN key is legal.
///
/// Read from [`BOARD_KEYS`]. A key the table does not know gets
/// [`NO_RTOS_SCHED_TASK_KEY`], never a guess from how the key is spelled. That covers
/// an out-of-tree board. A bare-metal key (`mps2-an385-baremetal`, bare
/// `mps2-an385`) has a family since phase-553 W4, and that family's key is
/// this same empty string. The old substring match read `my-freertos-board`
/// as FreeRTOS and `s32z270` as the host.
///
/// Two callers are lenient because the issue documents that the key there is
/// any Rust or out-of-tree board: `plan_from_model` (shared with `nros build`'s
/// Rust entry generation) and the `nros::main!` proc-macro. A caller that
/// NEEDS the family asks [`board_family`] and refuses the key.
pub fn sched_task_rtos_key_for(board: &str) -> &'static str {
    board_family(board).map_or(NO_RTOS_SCHED_TASK_KEY, BoardFamily::sched_task_rtos_key)
}

/// The `[tasks.<name>.<rtos>]` key of an image that boots RTIC.
pub const RTIC_SCHED_TASK_KEY: &str = "rtic";

/// The `[tasks.<name>.<rtos>]` key an image's levels live under, given the
/// framework the image boots and its board's own key (`board_key`, from
/// [`sched_task_rtos_key_for`] or the board's family).
///
/// An RTIC image's levels are RTIC software tasks, so its key is
/// [`RTIC_SCHED_TASK_KEY`] whatever family its board has: a bare-metal board
/// has no RTOS family, and its own key is empty. Every other image takes its
/// board's key. The CLI's entry plan and the `nros::main!` proc-macro both
/// decide the key here, so the two derive the same schedule for one image.
pub fn image_sched_task_key<'a>(framework: Option<&str>, board_key: &'a str) -> &'a str {
    if framework.map(str::trim) == Some(RTIC_SCHED_TASK_KEY) {
        RTIC_SCHED_TASK_KEY
    } else {
        board_key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 1285 follow-up: the lenient lookup is the table read one way. It
    /// is never the spelling of the key.
    #[test]
    fn sched_task_rtos_key_for_reads_the_table() {
        for (key, family) in BOARD_KEYS {
            assert_eq!(
                sched_task_rtos_key_for(key),
                family.sched_task_rtos_key(),
                "`{key}`"
            );
        }
        // The old substring match's victims: none contains its RTOS's name.
        for (key, rtos) in [
            ("s32z270", "freertos"),
            ("an536", "freertos"),
            ("fvp-aemv8r-smp", "zephyr"),
        ] {
            assert_eq!(sched_task_rtos_key_for(key), rtos, "`{key}`");
        }
    }

    /// An RTIC image's levels are RTIC software tasks, whatever the board's
    /// family; any other framework keeps the board's key.
    #[test]
    fn an_rtic_image_keys_its_levels_on_rtic_whatever_its_board() {
        let bare = sched_task_rtos_key_for("mps2-an385-baremetal");
        assert_eq!(bare, NO_RTOS_SCHED_TASK_KEY);
        assert_eq!(image_sched_task_key(Some("rtic"), bare), "rtic");
        assert_eq!(image_sched_task_key(Some("owned-spin"), bare), bare);
        assert_eq!(image_sched_task_key(None, bare), bare);
        let freertos = sched_task_rtos_key_for("mps2-an385-freertos");
        assert_eq!(image_sched_task_key(None, freertos), "freertos");
    }

    /// An unknown key names no RTOS, including one whose NAME contains an RTOS.
    /// The substring match read those as that RTOS, and every other key as the
    /// host. The two bare-metal keys are known (phase-553 W4) and still name
    /// none.
    #[test]
    fn an_unknown_key_names_no_rtos() {
        for key in [
            "my-freertos-board",
            "zephyr-custom",
            "nuttx-fork",
            "threadx-port",
            "mps2-an385-baremetal",
            "mps2-an385",
            "stm32f4",
        ] {
            assert_eq!(
                sched_task_rtos_key_for(key),
                NO_RTOS_SCHED_TASK_KEY,
                "`{key}`"
            );
        }
    }

    #[test]
    fn every_known_board_key_lands_in_its_family() {
        for (key, want) in BOARD_KEYS {
            assert_eq!(board_family(key), Ok(*want), "board key `{key}`");
        }
        // 19 keys the C++ emitter knew, plus the two RTOS keys only the Rust
        // pack knew (`nuttx-riscv`, `freertos-qemu-mps2-an385`, issue 1285),
        // plus `native_sim/native/64` (phase-445 W5), which issue 1519 retired
        // again; minus `native`, which phase-500 W1 retired (the host board's
        // one name is `linux`). Issue 1902: plus the three descriptor names it
        // lacked (`threadx-riscv64`, `mps2-an385-zephyr`, `qemu-cortex-a53`),
        // minus the two keys no descriptor names (`armfvp`,
        // `freertos-qemu-mps2-an385`). Issue 2101: minus `threadx-qemu-riscv64`,
        // which named the emulator (refused, naming `rv-virt-threadx`).
        // Phase-524 W3: plus `nucleo-f767zi-zephyr` and `rpi-pico-w-zephyr`.
        // Phase-553 W4: plus the four bare-metal descriptor names and the
        // bare `mps2-an385` Rust key. Issue 2631: plus `s32z270-rtu0-zephyr`.
        // Issue 2632: plus `s32z270-freertos-rtd`. Issue 2852: plus the Linux
        // cross board `linux-aarch64-musl`.
        assert_eq!(
            BOARD_KEYS.len(),
            30,
            "a key was added or removed without a row"
        );
    }

    /// Issue 2101 — the emulator-named RISC-V ThreadX key is refused naming
    /// the board's one name, and that name lands in the ThreadX family.
    #[test]
    fn the_emulator_named_threadx_riscv_key_is_refused_naming_the_board() {
        let err = board_family("threadx-qemu-riscv64").unwrap_err();
        assert!(
            alloc::format!("{err}").contains("write `rv-virt-threadx`"),
            "{err}"
        );
        assert_eq!(board_family("rv-virt-threadx"), Ok(BoardFamily::Threadx));
    }

    #[test]
    fn no_board_key_is_listed_twice() {
        for (i, (key, _)) in BOARD_KEYS.iter().enumerate() {
            assert!(
                !BOARD_KEYS[..i].iter().any(|(k, _)| k == key),
                "board key `{key}` has two rows — the first would shadow the second"
            );
        }
    }

    /// Each tier-key spelling is what rlm's `SchedTaskDef::platform` matches. The
    /// host is `posix` there, not `native`, and bare metal has no sub-table
    /// at all (phase-553 W4).
    #[test]
    fn sched_task_rtos_key_is_the_spelling_the_sched_task_tables_use() {
        assert_eq!(BoardFamily::Linux.sched_task_rtos_key(), "posix");
        assert_eq!(
            BoardFamily::Baremetal.sched_task_rtos_key(),
            NO_RTOS_SCHED_TASK_KEY
        );
        for f in BoardFamily::ALL {
            if f != BoardFamily::Linux && f != BoardFamily::Baremetal {
                assert_eq!(f.sched_task_rtos_key(), f.as_str());
            }
        }
    }

    /// The routing predicate is DERIVED from the runner names. The two used to
    /// be separate tables that agreed by accident.
    #[test]
    fn has_c_run_components_is_the_runner_table_read_one_way() {
        for f in BoardFamily::ALL {
            assert_eq!(
                f.has_c_run_components(),
                f.c_abi_runners().and_then(|r| r.run_components).is_some(),
                "{}",
                f.as_str()
            );
        }
    }

    /// Issue 1286. ThreadX has the shared `run_components` and NO `run_sched_tasks`.
    /// So a C entry renders as C, and a multi-sched-task plan takes the
    /// sched-context path, not `run_sched_tasks`. Both halves are pinned: a
    /// `run_sched_tasks` named here would be a symbol defined nowhere, which is the
    /// defect issue 1285 removed.
    #[test]
    fn threadx_has_run_components_and_no_run_sched_tasks() {
        assert_eq!(
            BoardFamily::Threadx.c_abi_runners(),
            Some(CAbiRunners {
                run_components: Some("nros_board_rtos_run_components_in"),
                run_sched_tasks: None,
                run_sched_tasks_backed: None,
                run_levels: None,
                takes_executor_storage: true,
                sched_task_memory: None,
            })
        );
        assert!(BoardFamily::Threadx.has_c_run_components());
    }

    /// Issues 1568 + 1597 — ONE way: every family's runners take the executor
    /// storage from the entry (a `.bss` static at the build's own size), and
    /// every one of them is an `_in` symbol. No exemptions — the host was the
    /// last (issue 1597). A family added with a heap or stack runner fails here.
    #[test]
    fn every_runner_takes_its_executor_storage_from_the_entry() {
        for f in BoardFamily::ALL {
            let r = f.c_abi_runners().expect("every family has runners");
            assert!(r.takes_executor_storage, "{}", f.as_str());
            assert!(r.components_take_static_storage(), "{}", f.as_str());
            for name in [r.run_components, r.run_sched_tasks].into_iter().flatten() {
                assert!(name.ends_with("_in"), "{}: {name}", f.as_str());
            }
        }
    }

    /// Issue 1598 — the boot sched task gets no task memory (it runs on the caller),
    /// a declared size is kept, and an undeclared one gets the stated default.
    #[test]
    fn sched_task_stacks_skip_the_boot_sched_task_and_default_the_undeclared() {
        let m = BoardFamily::Freertos
            .c_abi_runners()
            .and_then(|r| r.sched_task_memory)
            .expect("FreeRTOS takes sched task memory");
        assert_eq!(
            m.stacks(&[Some(65_536), None, Some(0)]),
            alloc::vec![Some(65_536), Some(262_144), None],
            "FreeRTOS boots the LAST sched task"
        );
        let first = SchedTaskMemory {
            boot_sched_task: BootSchedTask::First,
            ..m
        };
        assert_eq!(
            first.stacks(&[None, Some(8_192)]),
            alloc::vec![None, Some(8_192)]
        );
    }

    /// Issue 2784 -- the stacks a Rust entry reserves: FreeRTOS and Zephyr
    /// take entry memory (Zephyr's undeclared row is the pool default, 0), and
    /// a family whose Rust runner takes none states nothing.
    #[test]
    fn the_rust_boot_task_follows_each_runner() {
        assert_eq!(
            BoardFamily::Freertos.rust_boot_sched_task(),
            Some(BootSchedTask::Last)
        );
        assert_eq!(
            BoardFamily::Nuttx.rust_boot_sched_task(),
            Some(BootSchedTask::Last)
        );
        assert_eq!(
            BoardFamily::Zephyr.rust_boot_sched_task(),
            Some(BootSchedTask::First)
        );
        assert_eq!(
            BoardFamily::Threadx.rust_boot_sched_task(),
            Some(BootSchedTask::First)
        );
    }

    #[test]
    fn rust_entry_task_stacks_follow_the_reservation() {
        assert_eq!(
            BoardFamily::Freertos.rust_entry_task_stacks(&[Some(65_536), None]),
            Some(alloc::vec![Some(65_536), None])
        );
        assert_eq!(
            BoardFamily::Zephyr.rust_entry_task_stacks(&[None, None]),
            Some(alloc::vec![None, Some(0)]),
            "Zephyr boots the FIRST sched task; an undeclared one is the pool's"
        );
        assert!(
            BoardFamily::ALL
                .iter()
                .filter(|f| !matches!(f, BoardFamily::Freertos | BoardFamily::Zephyr))
                .all(|f| f.rust_entry_task_stacks(&[Some(1), None]).is_none())
        );
    }

    /// Every family now has a C-ABI `run_components` (issue 1286 closed the
    /// last one), so a `--lang c` entry renders as C on every board. A new
    /// family without one fails here and must decide, rather than silently
    /// routing to the C++ pack.
    #[test]
    fn every_family_has_a_c_run_components() {
        for f in BoardFamily::ALL {
            assert!(f.has_c_run_components(), "{}", f.as_str());
        }
    }

    /// `freertos-posix` is the trap this table exists to hold. It is a host
    /// PROCESS, so it reads like `native` — but its nodes run as FreeRTOS
    /// tasks and its `startup.c` owns `main`, so a host `int main` compiles
    /// and then fails at link on an undefined `app_main`.
    #[test]
    fn freertos_posix_is_freertos_not_native() {
        assert_eq!(board_family("freertos-posix"), Ok(BoardFamily::Freertos));
        assert_eq!(
            board_family("freertos-posix").unwrap().boot_shape(),
            BootShape::App,
            "a host `int main` here is a second main"
        );
    }

    /// The boot shape is three-valued for a reason: Zephyr is embedded AND
    /// takes the host-looking `main(void)`, so `is_embedded` cannot decide it.
    #[test]
    fn zephyr_is_embedded_but_boots_through_main() {
        assert!(BoardFamily::Zephyr.is_embedded());
        assert_eq!(BoardFamily::Zephyr.boot_shape(), BootShape::Kernel);
        assert_ne!(BoardFamily::Zephyr.boot_shape(), BootShape::Host);
    }

    /// ThreadX is the board the two former spellings in `emit_cpp` disagreed
    /// about — one tested `freertos || nuttx`, the other `is_embedded`. Pinned
    /// here so the one derivation stays right about it on its own terms.
    #[test]
    fn threadx_boots_through_the_board_not_a_host_main() {
        assert_eq!(BoardFamily::Threadx.boot_shape(), BootShape::App);
        assert_eq!(
            BoardFamily::Threadx.boot_shape(),
            BoardFamily::Nuttx.boot_shape()
        );
    }

    /// phase-521 W6 — every removed esp32 key is refused with RFC-0113 D5's
    /// reason (in words, no id: issue 2547), never offered a replacement and
    /// never mapped.
    #[test]
    fn a_removed_esp32_key_is_refused_naming_its_reason() {
        for key in [
            "esp32-c3-baremetal",
            "esp32-qemu",
            "esp32-c3",
            "esp32c3",
            "esp32",
        ] {
            let hint = retired_board_key_hint(key).expect(key);
            assert!(
                hint.contains("real-time wait promise")
                    && !hint.contains("RFC-")
                    && !hint.contains("write `"),
                "{hint}"
            );
            assert!(board_family(key).is_err(), "`{key}` still has a family");
        }
    }

    /// Issue 1285 — an unknown key is an error, never the host. The message
    /// names every known key, so the fix is visible from the failure.
    #[test]
    fn an_unknown_key_is_an_error_naming_the_known_keys() {
        use alloc::string::ToString;
        for key in ["zigos", "", "stm32f4", "NATIVE"] {
            let err = board_family(key).expect_err(key);
            assert_eq!(err.key, key);
            let msg = err.to_string();
            assert!(msg.contains(&alloc::format!("`{key}`")), "{msg}");
            for known in known_board_keys() {
                assert!(msg.contains(known), "message omits `{known}`: {msg}");
            }
        }
    }

    #[test]
    fn only_native_is_not_embedded() {
        for f in BoardFamily::ALL {
            assert_eq!(
                f.is_embedded(),
                f != BoardFamily::Linux,
                "{} embeddedness",
                f.as_str()
            );
        }
    }

    #[test]
    fn all_is_exhaustive() {
        for f in BoardFamily::ALL {
            // Exhaustive match: a new family fails to compile here first.
            let named = match f {
                BoardFamily::Linux => "linux",
                BoardFamily::Zephyr => "zephyr",
                BoardFamily::Nuttx => "nuttx",
                BoardFamily::Freertos => "freertos",
                BoardFamily::Threadx => "threadx",
                BoardFamily::Baremetal => "baremetal",
            };
            assert_eq!(named, f.as_str());
        }
        assert_eq!(BoardFamily::ALL.len(), 6);
    }
}
