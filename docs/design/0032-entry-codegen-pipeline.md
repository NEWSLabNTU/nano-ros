---
rfc: 0032
title: "Entry-Codegen Pipeline — main() emission across frameworks + sched tasks"
status: Stable
area: build-toolchain-codegen
since: 2026-06
last-reviewed: 2026-11
implements-tracked-by: [phase-212, phase-228, phase-236]
amends: [0015]
supersedes: []
superseded-by: null
---

# Entry-Codegen Pipeline — `main()` emission across frameworks + sched tasks

> **Current shape (2026-11-14, phase-555 W3).** This RFC is now the record of
> the **sched-task contract** (§4-§7), which is live: `run_sched_tasks` on every
> RTOS board family, `SchedTaskSpec`, and the per-sched-task executor filter.
> Four other things it described have moved:
>
> - **The input.** An entry names its bringup's launch file
>   (`nros::main!(launch = "bringup[:file]")`, `nano_ros_entry(BRINGUP … LAUNCH …)`),
>   and the build resolves the SystemModel into `build/` (RFC-0063). The
>   committed `system_model.yaml` and `model =` that an earlier banner here called
>   canonical are the reverse of today's rule: `model =` is a deprecated expert
>   override (`main_macro.rs`).
> - **The emitters (§2)** are [RFC-0091](0091-one-entry-codegen-producer-many-language-packs.md)'s
>   one producer with per-language packs.
> - **The boot scaffold (§3)** takes its board from the bringup's
>   `[image.<id>] board` ([RFC-0098](0098-generated-leaf-build-config.md)), not
>   from `nros::main!(board = X)` or an entry's `deploy =`.
> - **§8a's binding point** is superseded by
>   [RFC-0043](0043-entry-real-callback-binding.md): the executor callback
>   registration, not the recording op set.
>
> §8's open items are closed (see there). The last one the code answered, the
> spin-period bound check, closed with
> [issue 2527](../issues/archived/2527-sched-task-spin-period-bound-not-checked.md).

**Status:** Stable (2026-11-14): the sched-task contract, landed (phases 212, 228
and 236, archived).

**Scope boundary.** This RFC is the **how-`main()`-is-emitted** doc. It is the
companion to:

- **RFC-0015** (RTOS orchestration) — the *execution model* (priority sched tasks, one
  `Executor` per sched task, one shared session). RFC-0015 says *what* runs; this RFC
  says *how the entry TU is generated* to make it run. RFC-0015 §3/§11 sketch a
  `cargo nano-ros generate-main` template pipeline that **predates** the
  proc-macro entry codegen and is superseded by this RFC (see the RFC-0015
  banner).
- **RFC-0003** (RTOS integration pattern) — the *embedded host-time C baking*
  path (`nros dev codegen system` → `system_config.h` + `system_main.c`, consumed at
  the vendor's configure phase). That is the **C/vendor** entry scaffold; this
  RFC's proc-macro is the **Rust** entry scaffold. Both consume the same
  node-set source of truth (launch tree + `system.toml`).
- **RFC-0031** (RMW selection + lowering), **RFC-0023/0024/0025** (workspace +
  codegen discovery), **RFC-0016** (per-RTOS scheduling).

Non-goals: the executor internals, the RMW vtable, message codegen.

---

## 1. Problem

A nano-ros binary needs a `main()` (or the framework's boot symbol) that:

1. brings up the board (HW init, transport, network-wait),
2. opens the RMW session,
3. registers every Node package the launch tree names, and
4. spins.

On Linux this is a hand-written `main.rs`. nano-ros generates it from the launch
tree + `system.toml` so the ROS 2 mental model survives onto RTOS (RFC-0015 §1).
The generation must cover **five framework shapes** (the boot symbol differs per
framework) **and** the single-vs-multi-sched-task execution model — without forking
into N bespoke generators, and without the multi-sched-task path perturbing the
single-sched-task output that ships today.

---

## 2. Two emitters, one node-set source of truth

The Rust entry TU is produced by **two** code paths that resolve the same launch
tree the same way:

| Emitter | Where | When | Why it exists |
| --- | --- | --- | --- |
| **`nros::main!()` proc-macro** | `packages/core/nros-macros/src/main_macro.rs` | the consumer's `cargo build` (compile time) | **Canonical.** Has `proc_macro::Span` for diagnostics a shell-out can't match; expands directly into the Entry crate. |
| **`nros dev codegen entry --lang rust\|cpp\|c`** | `packages/cli/nros-cli-core/src/codegen/entry/` (`emit_rust.rs` + the language packs under `packs/entry/{rust,cpp,c}`) | host-time CLI invocation | **Mirror.** Pre-bakes the macro expansion for byte-level diffing, inspection outside a cargo build, and the C/C++ entry TUs. |

Both consult the workspace pkg-index + launch parser (`nros_build::pkg_index` /
`launch_parser`) and lower to a per-node register list. The CLI path lowers into
the shared `codegen::entry::Plan` IR (`board`, `nodes[]`, `bringup`,
`launch_file`, `depfile_paths`); the proc-macro keeps its own in-place walk
because it additionally needs `Span` per node. **The launch tree + `system.toml`
are the single source of truth for the node set** — neither emitter invents
nodes.

The **embedded-C path** (RFC-0003) is a third emitter for a *different language*
(`nros dev codegen system` → `system_main.c`), not a competitor: it bakes the same
node set into C for vendors whose build owns `main`. This RFC governs the Rust
emitters; RFC-0003 governs the C bake. They share the node-set inputs, not the
output.

---

## 3. Boot scaffolds — one per framework

`nros::main!` resolves a `Framework` from the Entry pkg's
`[package.metadata.nros.entry] deploy = "<board>"` (or an explicit `board = X`),
then emits the matching boot scaffold. All five register the **same**
launch-resolved `<pkg>::register(runtime)?` calls; only the boot/spin envelope
differs.

| `Framework` | Boot symbol | Spin owner | Notes |
| --- | --- | --- | --- |
| `OwnedSpin` | `fn main` (hosted) + `extern "C" fn main` (`target_os = "none"`) | `BoardEntry::run` | Native/POSIX, FreeRTOS, NuttX, ThreadX. Default for any board key not routed below. |
| `Zephyr` | `extern "C" fn rust_main` (staticlib export) | in-body loop | RTOS owns boot + C `main`; no Rust `fn main`. Gates on `wait_link_up`. |
| start/stop (`[image.<id>] entry_shape = "start-stop"`, GitHub #7640) | `extern "C" fn nros_app_start` / `nros_app_stop` (staticlib exports) | `StartStopBoardEntry::start` / `stop` | An entry shape the IMAGE chooses (`IMAGE_ENTRY_SHAPES`), beside the board-imposed `ENTRY_SHAPES`; composes with `owned-spin` only; refused unless the board descriptor's `entry_shapes` lists it (`linux` does). A host process owns `main`, exit and signals; nano-ros spawns every sched task's thread (RFC-0113 D1 Shape A). The board's `run_sched_tasks` and `start` share one lifecycle body: `run` = start, wait (the boot level's spin on the caller's thread), stop, exit. A GENERATED entry for such an image (GitHub #7649) is a `[lib] crate-type = ["staticlib"]` package with the macro in `src/lib.rs` and no hosted spin; the shape is resolved for it by the same `image_entry_shape` the macro asks, and the build records `BuildOutput::CargoStaticlib`, so the next step names the archive and offers nothing to run. A generated start/stop entry is hosted only; another entry kind is refused, naming the hand-written road. |
| `Rtic` | `#[rtic::app]` module + `#[init]` | RTIC tasks | Per-Node `<pkg>::register(&mut RuntimeCtx)` (phase-289); callbacks run inline in the `__nros_run` task. The phase-216 `register_dispatch` dispatch-slot table was never filled or drained and is retired (issue 2161). |
| `Embassy` | `#[embassy_executor::main] async fn main` | Embassy tasks | Arm deleted (issue 2134); an Embassy host drives the executor by hand (RFC-0112 Tier 0). |
| `Esp32` | `#[esp_hal::main] fn main -> !` | `BoardEntry::run` | esp-hal `_start` requires the hal entry; delegates to the real-runtime `run`. |

The `BoardEntry` trait (`nros-platform`) is the portable seam: codegen names a
per-board ZST and calls `<Board>::run(setup)` without knowing the family; the
family driver crate (`nros-board-linux`, `nros-board-freertos`, …) owns the
lifecycle body (`init_hardware` → open executor → build `RuntimeCtx` → `setup` →
spin/exit).

### 3.1 Embedded panic handler + Node-pkg crate-type (boot-scaffold completeness)

A no_std firmware needs **exactly one** `#[panic_handler]` in its crate graph,
and the `OwnedSpin`-RTOS split (Entry pkg + Node pkg + board crate) must guarantee
it without collision. Two boot-scaffold rules close this (design-of-record;
surfaced by FreeRTOS Entry-pkg bring-up, [issue 0045](../issues/archived/0045-freertos-entry-component-staticlib-panic-handler.md)):

1. **The embedded panic handler is board-owned, cfg-gated.** The per-board family
   crate (e.g. `nros-board-mps2-an385-freertos`) carries
   `#[cfg(target_os = "none")] use panic_semihosting as _;` at its crate root and
   deps the panic crate. Linking the board rlib — which every Entry pkg does —
   brings the `panic_impl` lang item to the firmware bin; the **Entry pkg stays
   untouched** (no panic dep, no macro injection). The `cfg(target_os = "none")`
   gate keeps the board crate host-compatible. This **replaces** the legacy
   board-descriptor `crate_root_extra = "use panic_semihosting as _;"` injection:
   that string was emitted into the generated Entry main by the old
   `nros dev codegen system` path (RFC-0003), which `nros::main!()` does **not**
   consume — so under the macro emitter the bin had no handler. Board-ownership
   is emitter-independent (works for both the macro and the CLI mirror) and is the
   single source; `crate_root_extra` is retired for Rust Entry panic.

2. **Node-pkg crate-type is deployment-path-specific, not universal.** The
   pure-cargo Entry path links the Node pkg as an **rlib** only; its `staticlib`
   output is never consumed there, yet rustc still demands a `#[panic_handler]`
   for any no_std `staticlib` it emits — which the rlib must **not** carry (it
   would duplicate the board's). Therefore:
   - **Pure-cargo Entry path** (Rust-native FreeRTOS/NuttX/ThreadX) → Node pkg
     declares `crate-type = ["rlib"]`.
   - **cmake / Corrosion path** (C-owned firmware, the RFC-0003 bake) → Node pkg
     declares `crate-type = ["staticlib"]`; the staticlib's panic comes from the
     vendor/host link (host-linked sims use std; embedded C firmware owns abort).
     Corrosion 0.5 `CRATE_TYPES` only *selects from declared* types, so the path
     that needs a staticlib must declare it.

   This corrects RFC-0024's earlier "irreducible `["rlib", "staticlib"]`" Node-pkg
   shape, which conflated the two paths. See RFC-0024 §6.4.

The boot scaffold is only "complete" when both hold: every `OwnedSpin` firmware
links a board rlib that owns panic, and its Node pkgs are rlib-only on the
pure-cargo path. The linker script is the third leg — the Entry pkg's
`.cargo/config.toml` `link-arg=-T<board>.ld` must track the board descriptor's
`cargo_config` (the board build.rs emits the script to `OUT_DIR`); a stale pin
(`-Tlink.x`) is a config-sync bug, not a codegen one.

> **Amendment (2026-08-07) — "must track" is being replaced by "is generated".**
> Making the leaf mirror the descriptor by hand is the mirror-drift class, and it
> fired as issue 0440: phase-338 W2 kept a node package's config, the NuttX
> entries lost their kernel-archive group, and the result was ~3680 undefined
> references visible only at link time. Measured 2026-08-07: 59 tracked leaf
> configs carry a `[target.*]` block, **23 distinct**, and 54 of 56 in-scope are
> their board's block verbatim or a superset (three extra args exist in total,
> `--gc-sections` accounting for 32 of them). `check-board-cargo-config-applied`
> guards 8 of those 59 and is representative rather than exhaustive by design.
> [phase-341](../roadmap/archived/phase-341-board-cargo-config-is-generated.md) moves the
> block to a generated projection of the descriptor — COMMITTED and gated in the
> `check-abi-bindings` mould, so a clone still links while drift becomes
> uncommittable rather than merely detectable. (A gitignored projection was
> considered and rejected: it would make the IMAGE depend on `nros configure`, which
> is issue 0463's failure aimed at a worse target.) The hoisting it depends on
> has landed; this paragraph's "config-sync bug" stops naming a live class when
> W2-W4 do.

---

## 4. The single-sched-task contract (today)

`BoardEntry::run<F>(setup: F)` where `F: FnOnce(&mut RuntimeCtx) -> Result<(),E>`.
The board opens **one** `Executor`, wraps it in `ExecutorNodeRuntime`, hands the
`setup` closure a `RuntimeCtx`, and the closure registers every Node pkg. **The
spin is owned by `setup`** on hosted targets (the macro emits a bounded
`NROS_ENTRY_SPIN_MS` loop for the E2E harness; embedded loops forever inside the
board body). This is the shape Phases 94/126/212.N shipped and what every example
builds today.

---

## 5. The multi-sched-task contract (Phase 228)

When the system declares sched tasks, codegen emits **one RTOS task +
`Executor` per sched task over one shared session** (RFC-0015 §2.2/§2.3). The board
seam for this is a sibling entry point:

```
<Board>::run_sched_tasks(sched tasks: &[SchedTaskSpec], setup: F)
    where F: Fn(&mut RuntimeCtx) -> Result<(),E> + Sync
```

Contract differences from `run` (and *why*):

- **`setup` is `Fn`, not `FnOnce`, and register-only.** It is invoked **once per
  sched task executor** (each sched task registers the whole node set; the executor's
  `active_groups` filter admits only that sched task's callbacks). The closure must
  *register only* — **the board owns the per-sched-task spin** so it can install the
  group filter (`set_active_groups`) before spinning. (In `run`, by contrast,
  `setup` owns the spin.)
- **One shared session.** The boot task opens the session once; sched tasks borrow
  it via `Executor::open_with_session(session_ptr)` (the RMW session is a
  process-wide singleton — opening twice fails, RFC-0015 §2.3). The boot task
  runs the highest-priority sched task; the rest are spawned with the platform's task
  primitive (`nros_platform_task_init` / `nros_freertos_create_task` / …).
- **`SchedTaskSpec`** (`nros-platform`) carries `{name, groups: &[&str], priority:
  i64, stack_bytes, spin_period_us}`. `priority` is the **raw per-RTOS** value
  the author wrote in `[tasks.<name>.<rtos>].priority` (already in the kernel's
  scale; `i64` admits Zephyr negative coop) — passed straight to the spawn call.
  The RFC-0016 `*_priority_for` mappers are a separate utility for authors who
  prefer a normalized 0–31 scale; the codegen path uses the raw value.

### 5.0 Platform applicability — multi-sched-task ⟹ MT=1, satisfied by every RTOS

`run_sched_tasks` runs N preemptive spin tasks on one shared zenoh-pico session, which
requires the session's **internal mutexes** (`Z_FEATURE_MULTI_THREAD=1`). A 2026-06
study (vs `zenoh_platforms.toml` + the `system/*` backends) established:

- **Every RTOS target already builds MT=1** — POSIX, Zephyr, FreeRTOS, NuttX
  (`system/unix` pthreads), ThreadX (`system/threadx`), ESP-IDF/Orin-SPE
  (`system/freertos`). So multi-sched-task needs **no MT change** and adds no
  session-MT cost (MT=1 is already paid by the single-session model). The 228.F
  two-executor result generalizes to these.
- **Bare-metal forces MT=0** (no RTOS / no threading backend). Multi-sched-task is
  inherently N/A there — there are no preemptive tasks. Bare-metal is
  `Framework::Rtic`/`Esp32`-bare; its "sched tasks" are RTIC `#[task(priority)]`
  interrupt priorities (framework-owned, §8 item 3), not `run_sched_tasks`.

So the emitter never needs an MT-flip or an MT error gate: the `OwnedSpin`-RTOS
boards that take the `run_sched_tasks` path are exactly the MT=1 platforms. (This
corrected RFC-0015 §2.3/§7.1, which had claimed MT=0 for FreeRTOS/NuttX/ThreadX.)

### 5.1 Degenerate gate — single-sched-task stays byte-identical

The emitter chooses the path on **sched task presence**:

- system has no `[tasks.*]` **or** the resolved table `is_single_sched_task()` (one
  synthesized `default` sched task) → emit the **unchanged `BoardEntry::run`** path.
  Every example today takes this branch; output is byte-identical to pre-228.
- otherwise → emit `run_sched_tasks(&[SchedTaskSpec{…}, …], run_plan)` with a register-only
  `run_plan`.

This keeps the multi-sched-task blast radius to systems that opt in (none today): a
bug in the new path cannot affect a single-sched-task build.

---

## 6. Where sched task data enters the emitter — the shared resolver

The proc-macro must resolve the sched task table **at expansion time**, and it must
resolve it **identically** to the CLI's `codegen-system` bake (else a binary's
compile-time entry and its baked `nros-plan.json` disagree). Three sources were
considered (Phase 228):

1. **Re-read + re-implement in the macro** — duplicates `resolve_sched_tasks`; drifts.
2. **Read the baked `nros-plan.json`** — true SSoT, but native builds use plain
   `cargo build` with no prior bake step → ordering dependency.
3. **Shared resolver crate** *(chosen)* — extract the sched task schema + `resolve_sched_tasks`
   into a leaf crate both consumers depend on.

**Decision: a shared leaf crate `nros-orchestration-ir`** (runtime workspace,
serde + thiserror only) owns the sched task schema (`SchedTaskDef`, `SchedTaskRtosSpec`,
`CallbackGroupDecl`, `NodeOverride`, `CallbackGroupOverride`) + `resolve_sched_tasks`.
- `nros-cli-core` path-deps it (re-exports the types; `codegen-system` calls it).
- `nros-macros` path-deps it (same workspace) and calls the *same* function at
  expansion. The archived GitHub `nros-build` git-dep is untouched — the macro
  reads `system.toml` (`[[component]] group_tasks`, RFC-0047) itself and feeds
  the shared resolver. (The node manifest's `[package.metadata.nros.node]
  callback_groups`, the binding's original home, is retired and refused at
  parse.)

`resolve_sched_tasks` takes the **decomposed** inputs `(sched tasks, node_overrides,
component_names, callback_groups, target_rtos)` rather than a whole `SystemToml`,
so the leaf crate stays free of the full CLI config type. The macro derives
`target_rtos` from the resolved board (`linux` → `posix`, `freertos*` →
`freertos`, …).

```
launch tree + system.toml (sched tasks + group_tasks)
        │
        ├── nros dev codegen system ──► resolve_sched_tasks ──► nros-plan.json (bake / RFC-0003)
        └── nros::main! (expand) ──► resolve_sched_tasks ──► run / run_sched_tasks emit
                                        ▲
                              nros-orchestration-ir  (one definition, no drift)
```

---

## 7. Invariants

- **Single-sched-task byte-identical.** No `[tasks.*]` ⇒ the `run` emit is unchanged.
  (Phase 228 keeps a parity check.)
- **One node-set SSoT.** Both Rust emitters + the C bake resolve the launch tree
  identically; none invents nodes.
- **One resolver.** Compile-time (macro) and bake-time (CLI) sched task resolution call
  the same `nros-orchestration-ir::resolve_sched_tasks`.
- **Node-pinned-to-sched-task (v1).** A node's callback groups must all resolve to one
  sched task (enforced in the resolver). Cross-sched-task data is `[[shared_state]]`
  (RFC-0015 §8). v2 relaxes with multi-task state-sync.
- **Raw per-RTOS priority.** Authored in `[tasks.<name>.<rtos>].priority`, emitted
  verbatim into the spawn call; codegen does not auto-flip direction.
- **Instance identity.** Group → sched task bindings are per-*instance*
  (`system.toml [[component]] group_tasks`, RFC-0047 — they were per-*package*
  manifest metadata until phase-273, a form now refused at parse); sched tasks +
  `[[node_overrides]]` key by node *instance* name too. The emitter applies
  bindings and overrides by name, and **requires the launch `<node name=…>` to
  equal the `system.toml [[component]].name`** — mismatch is a hard error at emit
  (matches `codegen-system`). Two instances of one pkg each carry their own
  `[[component]]` row, so they can be bound independently.

---

## 8. Status, decisions, open items

**Landed (Phase 228):** the runtime mechanism — the `active_groups` registration
gate, the `.callback_group()` label, `Executor::session_ptr` /
`open_with_session` / `set_active_groups`, `SchedTaskSpec` + RFC-0016 maps,
`LinuxBoard::run_sched_tasks`, and the `nros-orchestration-ir` extraction. Validated by
`sched_task_filter.rs` (two executors, one shared session, off-sched-task callbacks
gated to zero) against real zenohd.

**Decided (2026-06 design discussion):**

- **MT model** — multi-sched-task ⟹ MT=1, satisfied by every RTOS target with no
  change; bare-metal (MT=0) has no `run_sched_tasks` (§5.0). No MT-flip or error gate.
- **Testing the emitted multi-sched-task example** — use an **external-observer E2E**
  (spawn the binary, observe topic output, kill it — matches the existing
  Zephyr/FreeRTOS workspace E2E). Do **not** add a bounded-spin mode to
  `run_sched_tasks`. The runtime *mechanism* is already covered by
  `sched_task_filter.rs`.
- **Native multi-sched-task is advisory-priority** — `LinuxBoard::run_sched_tasks` uses
  `std::thread` (default scheduler, no strict preemption); it validates the
  task-per-sched-task + filter shape + serves dev ergonomics. Real preemption is
  FreeRTOS/embedded. `SCHED_FIFO` via libc is a later optional add.
- **Node-pinned-to-sched-task (v1) accepted** — a node's groups all resolve to one
  sched task; mixed-criticality within one node splits the package or routes through
  `[[shared_state]]`. v2 relaxes (§7, RFC-0015 §8).
- **RTIC / Embassy multi-sched-task is a non-goal v1** — those frameworks express
  priority via `#[task(priority)]` / Embassy executors; sched tasks there map to
  framework priorities, not `run_sched_tasks`. `run_sched_tasks` applies only to
  `OwnedSpin`-RTOS boards.

**Decided (2026-06-12 design discussion — FreeRTOS Entry-pkg bring-up, issue 0045):**

- **Embedded panic handler is board-owned, cfg-gated** (§3.1 rule 1). The board
  family crate carries `#[cfg(target_os = "none")] use panic_semihosting as _;`;
  the Entry pkg stays panic-free. Retires the board-descriptor `crate_root_extra`
  panic injection (which `nros::main!()` never consumed → the macro-emitted bin
  had no handler).
- **Node-pkg crate-type is deployment-path-specific** (§3.1 rule 2): `["rlib"]` on the
  pure-cargo Entry path, `["staticlib"]` on the cmake/Corrosion path. Corrects
  RFC-0024's "irreducible `["rlib","staticlib"]`".
- **Validated end-to-end:** with both rules + the linker-script sync,
  `freertos_rs_talker_entry` (`thumbv7m-none-eabi`) compiles, links, and boots
  through the board lifecycle under QEMU.

**Open items, closed 2026-11-14 (phase-555 W3).** The list as it stood is kept
for the record, each with its outcome:

- *Proc-macro emit of `run_sched_tasks`* — landed (`main_macro.rs`).
- *FreeRTOS `run_sched_tasks`* — landed, with every other RTOS family
  (`nros-board-freertos/src/entry.rs`, NuttX, ThreadX, Zephyr).
- *Spin-period bound check* — built: both entry roads refuse a `spin_period` longer than the task's tightest member timer and derive an unset one from it (`nros_orchestration_ir::spin_period`, RFC-0079), [issue 2527](../issues/archived/2527-sched-task-spin-period-bound-not-checked.md).
- *§3.1 boot-scaffold fixes (phase-212 O.1, issue 0045)* — overtaken: the panic
  provider is the image's RFC-0077 policy (`panic = "platform" | "halt" | "own"`),
  and a board states its own provider in its descriptor
  (`own_panic_root_extra`), so no board crate imports one unconditionally.
- *O.1 runtime residual* — closed: `freertos_run_plan_runtime` runs (its cell is
  answered by `rtos_e2e`), and backend selection is the image's `rmw`.

## 8a. Embedded board adapter + NodeContext runtime binding (C++ Entry path)

The C++ Entry path (Phase 219) emits the launch tree → register sequence →
`NodeContext` dispatch, but only against `nros::board::LinuxBoard` and only
with a **recording** `NodeContextOps` (every op a no-op — see
`packages/api/nros-cpp/include/rclcpp/detail/main.hpp`, since moved to
`packages/api/nros-cpp/include/rclcpp/detail/main.hpp`; the recording op set is
retired). So a generated C++ `main()`
exercises codegen + symbol resolution + launch-order dispatch end-to-end, but
constructs **no** live publishers/subscriptions, on native or embedded.

**Decided (2026-06-11 design discussion, ASI as driving consumer):**

- **The `NodeContextOps` seam is the runtime binding point.** The recorded
  op set is replaced with a real one that maps each entity to an `nros-cpp`
  construction call (`create_node`, pub/sub/service/client/timer create,
  callback→poll wiring). No new IR; identity stays codegen-resolved (RFC-0024).
- **Embedded gets a sibling `Board::run()`** to `LinuxBoard`, owning the
  Zephyr + Cyclone `init → network-wait → register → spin → shutdown` ritual.
  It is selected through the **Phase 215** `nano_ros_use_board(<name>)` import
  (`board.cmake` feeds default RMW + runner).
- **ASI's working imperative runtime is the reference implementation.** The
  `actuation_module` `common/node` shim (`node_nros.hpp`
  `SubscriptionHandler<T>` + `create_publisher`/`create_subscription` over
  `nros::Node`) and its hand-written `main.cpp` boot ARE, respectively, the
  real `NodeContextOps` and the embedded `Board::run()`. This phase lifts that
  proven code under the seam rather than designing a runtime from scratch.
- **Tracked by Phase 236** (`docs/roadmap/archived/phase-236-cpp-entry-embedded-runtime.md`),
  native-first (235.A) then embedded Zephyr (235.B), validated by ASI (235.C).

**Open (decide during Phase 236 impl):**

- **Callback bodies — RESOLVED by [RFC-0043](0043-entry-real-callback-binding.md)
  (`→` Phase 236.D).** The 236.A/B runtime constructs entities and *synthesizes* a
  `std_msgs/Int32` counter for a timer-`Publishes` binding; it runs **no real user
  callback bodies** (the talker/listener demo passes on the counter, but ASI's
  MPC/PID `Controller` cannot be driven). RFC-0043 resolves this **against** the
  first sub-decision of this section ("the `NodeContextOps` seam is the runtime
  binding point"): the type-erased string-descriptor register cannot carry a
  body, so the binding point is the **executor callback registration**, not the
  recording op set. The Entry path routes real callbacks to the Rust executor
  (RFC-0041); the component becomes a stateful object binding callbacks **by
  identity** (no naming, RFC-0019 thin wrapper); the synthesizing
  `EntryNodeRuntime` + `DeclaredNode`/`record_callback_effect` string layer are
  retired. Surfaced 2026-06-11 by ASI; the NuttX executor-callback path was
  spike-validated 2026-06-12. Board granularity resolved:
- **Board granularity** — RESOLVED (236.B): one `ZephyrBoard` parameterized by
  `board.cmake`, not per-board adapters — everything board-specific comes from
  the Phase 215 import + Kconfig at build time.
- **Entity handle storage** — ASI uses `std::shared_ptr<Publisher<M>>`; the
  `no_std` C++ Entry runtime needs an `alloc`-free equivalent (executor-owned
  arena, sized via the Phase 118.B opaque-size probe).
- **Parameter arrays** — ASI keeps `std::vector<double>` MPC weights in a local
  map because `nros::ParameterServer` is scalar-only; the Entry runtime inherits
  this gap until the parameter API grows sequences (separate phase).

---

## 9. References

- Execution model: RFC-0015 (esp. §2.2, §2.3, §3, §10).
- Embedded C bake: RFC-0003 §1.
- Per-RTOS scheduling: RFC-0016.
- Proc-macro: `packages/core/nros-macros/src/main_macro.rs`.
- CLI mirror + Plan IR: `packages/cli/nros-cli-core/src/codegen/entry/`.
- BoardEntry seam: `packages/platform/nros-platform/src/board/entry.rs`.
- `run_sched_tasks` + `SchedTaskSpec`: `packages/boards/nros-board-linux/src/lib.rs`,
  `packages/platform/nros-platform/src/board/sched_task.rs`.
- Shared resolver: `packages/core/nros-orchestration-ir/`.
- Phase tracking: `docs/roadmap/archived/phase-228-per-tier-orchestration-codegen.md`
  (multi-sched-task emit); `docs/roadmap/archived/phase-236-cpp-entry-embedded-runtime.md`
  (C++ embedded board adapter + NodeContext runtime, §8a);
  `docs/roadmap/archived/phase-212-ux-cargo-native-and-file-consolidation.md` §212.O.1
  (embedded panic + Node-pkg crate-type, §3.1).
- Embedded panic / crate-type: `docs/issues/archived/0045-freertos-entry-component-staticlib-panic-handler.md`,
  RFC-0024 §6.4, RFC-0031 (rmw selection — the O.1 dual-backend residual).
