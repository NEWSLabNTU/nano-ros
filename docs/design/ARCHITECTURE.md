# nano-ros architecture

The finalized whole-system design. This narrates how the pieces fit; each section links the
RFC(s) that own the detail. When an RFC flips to `Stable`, update the matching section here in
the same commit (the drift rule in [README](README.md)).

Scope: this is the **developer/agent** synthesis. The **user-facing** workflow synthesis lives
in the [book](../../book/src/). Where they overlap (the `nros new → build → deploy` flow), the
book is authoritative for *how to run it* and this doc is authoritative for *why it is shaped
that way*.

---

## 1. Layered crate stack

nano-ros is a `no_std` ROS 2 client. Crates live under `packages/{api,boards,cli,core,drivers,
interfaces,platform,reference,rmw,runners,testing,tooling,verification}/` — what each directory holds is
RFC-0001 §"Directory map". The stack layers, bottom-up:

1. **Platform layer** — sync/timer/yield ABI per RTOS (`nros-platform-*` in `packages/platform/`;
   six of the ports are pure C with no `Cargo.toml`), exposed as a stable `nros_platform_*` C ABI
   so transports link against one interface.
2. **RMW layer** — pluggable middleware backends behind one interface (`packages/rmw/`).
3. **Node/executor layer** — `nros-node`: `Executor`, `Node`, typed entities, spin model.
4. **Language surfaces** — Rust (mirrors rclrs), C (mirrors rclc), C++ (mirrors rclcpp), all
   three in `packages/api/`.

The directory list above is GATED against `ls packages/` by `check-package-directories`. Issue
1211: it named `zpico`/`xrce`/`dds`/`codegen` for two consolidations after those directories were
gone, and pointed a reader away from `packages/platform/` one line above the paragraph describing
the platform layer.

→ RFC-0001 (architecture-overview) is the canonical layer/crate map.

## 2. Three orthogonal axes

Every build is a point in a 3-axis space, compile-time mutually exclusive within each axis,
never cross-implied:

- **RMW**: `rmw-{zenoh,xrce,cyclonedds,uorb}` (uorb is the PX4 C++-only port; dust-dds retired).
- **Platform**: `platform-{posix,zephyr,bare-metal,freertos,nuttx,threadx}`. ESP32 is
  `bare-metal` (esp-hal); the esp-idf platform integration was retired in
  phase-468 W2 and its build road by RFC-0065 D3 (a cross-language esp32 image refuses).
  Remaining ESP-IDF claims in RFC-0014/0072 (and the now-archived RFC-0003) were issue 1526.
- **ROS edition**: `ros-{humble,iron,jazzy}` (`jazzy` is the delivered default —
  `just ros_editions ci`; `rolling` planned). What is CLAIMED (phase-555 C10,
  2026-11-14): Humble is verified by the host lanes; Jazzy is codegen-checked
  until a Humble+Jazzy edition lane is green (issue 2558); Iron is not claimed.
  An edition is a per-distro **interop profile**
  (type hash, wire encoding/extensibility, interface set), RFC-0056. Unlike
  RMW/platform, edition is a *functional* feature ordinary crates may branch on
  (e.g. `nros-rmw-zenoh::keyexpr` selects the type-hash tail). Edition is a
  PER-RUN global (`NROS_ROS_EDITION`), not a per-cell test-matrix axis (issue
  0327; see `nros-tests::matrix::Cell`). The zenoh interop
  lane runs on any edition whose ROS install has `rmw_zenoh_cpp` — probed per
  host, never assumed (`ros_env::HostRosEnv::available`). Humble ships it as
  `ros-humble-rmw-zenoh-cpp` (0.1.x on jammy, checked 2026-11-07); this line
  used to say humble had none, which was never re-checked once it did.

`nros` declares an EMPTY `default`; the user picks each axis explicitly, and the standard
library with it (see the `std`/`alloc` contract below). **RMW is a
declared, language-agnostic selection** (`system.toml` / deploy override / CLI flag), *lowered* by
the toolchain to a Rust cargo feature or a CMake `-DNROS_RMW`. Scope is per-deploy-binary
(nodes inherit; in-process multi-RMW only via `[[bridge]]`); the cargo feature is the lowering
target, not the user-facing knob.

### What "core" means (issue 1212)

Normative, and the noun the contract below is about.

**A core crate is one that must compile for a target with no operating system and no standard
library.** Its home is `packages/core/`, so the set is DERIVED and not listed: every directory
under `packages/core/` holding a `Cargo.toml` is core unless it classifies itself out, and there
are exactly two ways out, both readable from the crate's own manifest — `proc-macro = true`
(structural: it runs on the build host) and `[package.metadata.nros] host-only = true` with its
`host-only-reason` (the marker issue 0287 already established, and the same one that excludes a
member from `check workspace-embedded`). A crate that has NOT declared it is already being
compiled for `thumbv7em-none-eabihf` by that lane, so the obligation is one it already lives
under. `scripts/lib/core_crates.py` is the single implementation; `check-core-crates-are-no-std`
and `just check no-std` both read it, and it prints the current answer when run directly.

Three placements are ruled on rather than left ambiguous:

- **`packages/core/nros-rmw-abi` holds no Rust and belongs there.** It is the RMW C ABI SSoT
  (RFC-0054) — headers plus a `CMakeLists.txt` — and `packages/core` is the FOUNDATIONAL layer,
  not "the Rust crates directory". A contract two languages meet at is as core as anything here.
  It carries no `#![no_std]` obligation, and the derivation skips it structurally (no
  `Cargo.toml`), never by name.
- **`nros-macros` is core API and host code, and both are true.** This section already rules that
  entry macros emitting per-target boot code "legitimately live in `nros`/`nros-macros`";
  `proc-macro = true` classifies where its code RUNS without anyone maintaining a list.
- **`nros-orchestration-ir` is the `system.toml` schema shared by the CLI's codegen and
  `nros::main!`** — it exists to be shared by the host halves of the core, so `packages/tooling`
  (build-support for this repo) would misfile it. It declares `host-only`.

Before this was written down, five places each answered "what is core" differently and no two
agreed — the declaration gate said 6, the census said `packages/core` + `packages/api` minus a
hand-written 2, the build lane said 12, RFC-0001's dependency graph drew 8 (two of them in
directories that are not `packages/core`), and the agnosticism contract below named 6 including
`nros-orchestration`, a crate that has never existed under that spelling. `nros-executor-layout`
was in none of them.

### The `std` / `alloc` contract (phase-361 W1)

Normative. Every crate feature table points here rather than restating it.

**Read the direction first, because it decides how the rules below are applied.**
The terminal state of the core crates is **`core` and `core+alloc`**, and since
phase-359 W10 stage C it is the current state: none of the nine has a `std`
feature. `std` was DELETED from them rather than managed: it is not a convenience
layer over the platform but a second implementation of one, and
`nros-platform-posix` already provides every primitive it was used for. So
`alloc` is a permanent axis and **`std` was a transitional one, and its end came
at stage C**. Three consequences that come up constantly:

> **New code writes `core::` and `alloc::`, never `std::`.** In the nine core
> crates a `std::` path no longer compiles outside a test build (`cfg(test)`,
> or `nros-c`/`nros-cpp`'s `test-harness`), and neither does a
> `cfg(feature = "std")`: the feature is undeclared, so `unexpected_cfgs` refuses
> it under `-D warnings` (measured on `nros-serdes`, 2026-10-23), wrapped by
> rustfmt or not. `check-std-census` stays at zero as the readable record. In a
> crate that still declares `std` (below), a new `std::` path is new debt.
>
> **A capability needs what its FACILITY needs, and that is rarely `std`.**
> `env` is the process environment, which belongs to the PROCESS, not to the
> Rust standard library: since phase-359 W10 stage B it reads through the C
> library's `getenv` (`nros::env`, the hosted edge), builds wherever a C library
> is linked (`target_os = "linux"` on this tree) and is a `compile_error!`
> elsewhere. It is the one reader for the `std` Linux board AND the `no_std`
> host simulators (threadx-linux, freertos-posix — issue 1763), so a no_std
> image inside a process honours `$ROS_DOMAIN_ID` like its std sibling. The
> core still takes resolved values (`ExecutorConfig::resolve_with` + `EnvRung`,
> issue 0687): a capability whose facility exists on one platform family
> belongs at the edge, not behind a per-port ABI stub.
>
> **A capability REQUIRES what it needs; it does not grant it.** `env` needs
> `alloc` and says so with a `compile_error!`; `env = ["alloc"]` would put a
> heap into an image through a door nobody declared. The `std` of a hosted
> image is its BINARY's: a `main` crate, or a board crate whose root is not
> `#![no_std]` (`nros-board-linux`). `metadata-mode` needs only the heap
> (issue 0687 follow-up: a portable mutex, `String`, `format!`).
>
> **A C/C++ image has no `std` at all** (phase-359 W10 stage C). Its Rust root
> — the generated image crate, the workspace runtime umbrella, or `nros-c` /
> `nros-cpp` itself — is `#![no_std]` on every platform, posix and Zephyr
> native_sim included, like threadx-linux and freertos-posix before them. The
> hosted extras (census, metadata and profile files, `--params-file`, `exit`)
> go through the C library with the environment (`nros::env`), and the image
> runtime is the image's: `panic-platform` (the default ending) supplies the
> handler and, on a Linux target, the `rust_eh_personality` the prebuilt
> `alloc` references; `platform-<rtos>` supplies the allocator. Before, a
> library feature (`nros-c/std`) decided all four at once, which is why
> `PANIC halt` was refused on posix (issue 1742) and a posix panic never
> reached `nros_platform_panic`. The one libstd root left is a Rust TEST
> binary, and it says so (`nros-c/test-harness`).

**Corollary worth remembering.** A capability that grants what it needs can never
reach its own guard. `metadata-mode` WAS the example: it was `["std"]` because
`metadata_mode.rs` used `std::sync::Mutex`, `Box::leak` and `format!`, and it
carried a `compile_error!` for two phases that could not fire, because the
manifest edge satisfied the condition it tested. Issue 0669/0687 moved it to a
portable mutex and `alloc`, and made it require rather than grant. **No
capability in the tree grants `std` today**; `python3 scripts/check-std-census.py
--check-guards` is what holds that, and anyone can re-run it (issue 1210).

The manifest clauses below now bind the crates that still declare `std`, all
outside the nine: `nros-platform`, `nros-rmw-cffi`, the bridge, and the RMW
backends with their staticlibs and `-sys` crates. Each is a backend or platform
crate whose `std` arm is a hosted implementation of its own seam, not a flavour
of the core.

> **`alloc` is the heap axis, and it is the only spelling of it.** Every
> heap-gated item is `#[cfg(feature = "alloc")]`. `cfg(any(feature = "alloc",
> feature = "std"))` is not an alternative spelling — see below.
>
> **`std` implies `alloc`, in one manifest line per crate** (`std = ["alloc",
> …]`) and nowhere else. A hosted consumer therefore never has to name `alloc`;
> an embedded one never acquires a heap without asking.
>
> **No feature other than `std` may enable `alloc`, and none may enable `std`.**
> A capability, backend or platform feature that needs the heap says so with
> `compile_error!` naming the feature the user must add — it does not turn it on
> for them. Selecting a BACKEND or a PLATFORM must not change whether the image
> has a heap.
>
> **No `no_std`-capable crate declares a non-empty `default` containing `std` or
> `alloc`.**
>
> Orthogonally: **`malloc` is unified per platform; `panic` is the image's.**
> Exactly one `#[global_allocator]` and exactly one `#[panic_handler]` per image
> — chosen by different layers, which phase-366 separated.
>
> The **allocator** is selected by the `platform-<rtos>` feature, which selects
> the provider and nothing else. Not a convention: the Rust heap and the C side
> (`z_malloc`, `ddsrt_malloc`) must reach ONE arena, so the port owns it and an
> image gets no knob that could split it (RFC-0034 D6/D7).
>
> The **panic handler** is the image's, because an ending is a policy and the
> platform knows only the mechanism. The port implements `nros_platform_panic`;
> the image decides whether to reach it, halt, or bring its own — said as
> `nros::main!(panic = "platform" | "halt" | "own")` in a Rust entry, or
> `nano_ros_entry(… PANIC …)` for a C/C++ one, whose whole Rust surface is the
> `nros-c`/`nros-cpp` staticlib. Saying nothing gets `platform`.
>
> Which surface carries the choice depends on **who links the final image**, and
> that is the question, because rustc's notion of a final artifact is not the
> system's: rustc demands the lang item wherever it emits a `staticlib`, even
> when west or CMake will link that archive into an ELF it does not own. Where
> another build system brings its own runtime the ending is already supplied —
> Zephyr's, per `zephyr-lang-rust` — and the image says `own` (RFC-0077).
>
> Libraries never provide one. Node packages in a workspace never provide one:
> a node cannot know which image it lands in.

**Why the implication lives in the manifest and not in `cfg`s.** The one-line
form was briefly replaced by independent axes, with the implication respelled at
the use sites as `cfg(any(feature = "alloc", feature = "std"))`. The semantics
were identical — a `std` build has a heap either way — but it put one fact in 123
places and added 88 `std`-mentioning branches for phase-359 (which DELETES `std`
from these crates) to unwind, 66 of them in `nros-node`, its largest target. A
rule the code must route around is not a contract. With the manifest edge, every
heap gate is already in its final form: dropping `std` needs no `cfg` edit.

**What this is not.** It does not say a `std` consumer should think about
`alloc`; it says the crate author writes the implication once. Nor does it
survive on trust — `check-feature-contract` (W4) asserts each clause, and until
that gate exists each is a measurement rather than an invariant.

**Where a consumer gets `std` from is not uniform, and that hides sweeps.** The
seventeen `examples/linux/rust/*` reach `nros` through `nros-board-linux`,
which names `std`; the `nros-tests/bins/*` depend on `nros` directly and must
name it themselves. A sweep that only READS leaf feature lists therefore looks
complete while half the tree is red — when `env` became require-not-grant, six
bins broke and the seventeen examples did not. Build the candidates.

→ issue 0598 (the defect that produced the rule), issue 0594 (the 34 implicit
enables), phase-361, phase-359 (the campaign that removes `std` entirely).

**Agnosticism contract.** The `platform-*` / `rmw-*` axis features are lowering targets that
belong ONLY to (a) **board crates** — the selection point that brings the concrete backend +
platform impl into the link graph (carrying the backend force-link), and (b) the backend/platform
crates themselves. Codegen lowers `system.toml` `[system].rmw` to the **board's** `rmw-X` feature
(RFC-0031). The `nros` umbrella is itself agnostic — it consumes only the `nros-rmw-cffi` /
`nros-platform-cffi` vtable shims (phase-248 C5, decided 2026-06-14). These features must NOT be
declared on, nor `#[cfg]`-branched inside:
- **core packages** — every crate under `packages/core/`, no exceptions and no list here
  (see "What core means" below),
- **user-facing libraries** (`nros`, `nros-c`, `nros-cpp` — the umbrella included, all in
  `packages/api/`),
- **user node/component packages**.

Those crates carry only *functional* features (`std`/`alloc`/`no_std`, `param-services`, `lending`,
ROS edition) and reach platform/RMW exclusively through the **vtable seams**: `nros-rmw` +
`nros-rmw-cffi` (RMW) and `nros-platform-api` + `nros-platform-cffi` (platform). Workspace
selection is config-file-driven (`system.toml` `[system].rmw` / `[deploy.<id>]` rmw+board); a user
never edits a `platform-*`/`rmw-*` cargo feature on their node package. (Convergence to this
contract is tracked by issue #60 / phase-248; a `just`-level grep guard over core/user-lib
`Cargo.toml`s can enforce it once converged.)

**Entry macros are framework API, not platform-impl (phase-248 C7, RESOLVED 2026-06-14).** `nros`
carries NO `platform-*` feature — `platform-zephyr` was the last one and is now deleted (C7). One
nuance the contract should make explicit: **entry macros that emit per-target boot code are
framework API and legitimately live in `nros`/`nros-macros`**, NOT platform-impl. `nros::main!`
(nros-macros) already emits the Zephyr `rust_main` entry, gated on the `Framework` enum resolved
from board/deploy metadata (not a feature); the single-node `nros::zephyr_component_main!` macro
(nros/lib.rs) is the same category, gated only on `rmw-cffi` (it needs `Executor`). The platform
*impl* they call — `nros_platform::zephyr::wait_network` — lives in `nros-platform`, and the
concrete platform/RMW still enter via deps, not `nros` features. So the "no platform code in core
src" rule means no platform-IMPL (`#[cfg(platform-*)]` wake/alloc/socket branches), which `nros`
has none of. (Long-term ideal — fold the single-node zephyr entry into `nros::main!` for one
uniform entry macro — is impractical today: `zephyr_component_main!` is a `macro_rules!` that
can't move into the `main!` proc-macro crate, and zephyr examples are lib-only `staticlib` crates
that don't fit `main!`'s bin-based Form-1. Tracked as a future entry-macro unification, not a
blocker.)

→ RFC-0005 (rmw-layer-design), RFC-0006 (portable-rmw-platform-interface), RFC-0031 (RMW
selection & lowering), RFC-0004 (config home), issue #60 / phase-248 (agnosticism convergence).

## 3. RMW & data plane

The RMW layer is a Rust trait with a parallel C vtable (`nros_rmw_vtable_t`); backends register
explicitly (no constructor/linker-set assumption on Zephyr/native_sim). Slots that a backend
cannot implement fall back in the runtime or return `RET_UNSUPPORTED` — no obligation creep.

- QoS for services/actions: RFC-0007 (its gap analysis, RFC-0008, is archived).
- In-binary cross-session topic relay → RFC-0009 (bridge-topic-forwarding).
- Zero-copy loan/commit/borrow/release with arena fallback: RFC-0010. Native lending is
  zenoh-pico's, and any C backend's that fills the vtable loan slots; XRCE and Cyclone DDS
  leave them NULL and take the arena path. A DDS lending path, the raw-bytes examples and the
  bench are not planned until someone needs measured zero-copy on a DDS backend.
- PX4 uORB backend → RFC-0011.
- **Single-copy receive** → RFC-0038 (zero-copy-data-transport). The executor's arena
  dispatches subscription callbacks **in-place** from the backend's receive slot via the
  `process_raw_in_place` vtable slot (eliminating the arena staging copy); backends without
  the slot keep the buffered fallback. zenoh-pico routes each subscription to a **size-class**
  receive buffer (small/large by the `rx_buffer_hint` that flows `TopicInfo`→`rmw_subscription_options_t`, phase-301), so
  receive RAM stops scaling `MAX_SUBS × DEPTH × largest_slot`. Live on zenoh-pico + XRCE.

- **Callback by default; poll is an opt-in, not an RMW requirement** → RFC-0041
  (Principle). Every callback-capable entity — subscription, timer, service
  server/client, action server/client — is callback-driven: the executor pumps
  the transport once per `spin_once` and dispatches the user callback. The pump is
  **per-session, not per-entity**, so a poll-backend (XRCE `uxr_run_session_time`)
  and a wake-backend (zenoh-pico MT, Cyclone) converge at the same dispatch path —
  poll-vs-wake only changes *when* `drive_io` returns, never the user API. Poll
  (`take_*`, `Promise`, `polling_action_*`) is for **user-owned scheduling**
  (RTIC / Embassy / task-per-entity), not an RMW constraint. To be callback-driven
  an entity must be **arena-registered** (`spin_once` runs its `try_process`); a
  merely-created entity has no pump (the action-client trap → issue-0047).

Backend host-language policy: a backend's host language matches its underlying library's native
language unless overridden (cyclonedds=C++, XRCE=Rust→C, zenoh-pico=Rust).

## 4. Platform, board & toolchain

A board crate composes a transport bridge + driver(s) + platform; platform crates stay free of
networking code. Vendor BSP × board × SDK-variant integration is structured so out-of-tree
boards self-describe their dependencies.

- Vendor BSP integration shape → RFC-0012, finished by RFC-0064 (Stable): board support is
  not a nano-ros concept; nano-ros owns the platform ABI, a capability declaration, the build
  system and one ≤200-line integration shell per host ecosystem. A board is a package found by
  `provider_scan`, and its descriptor holds primitives only (RFC-0064 Revision 5).
- RTOS integration: nano-ros is a library the RTOS's own build imports, through that vendor's
  external-code hook (Zephyr module, NuttX `apps/external/`, PX4 `EXTERNAL_MODULES`, PlatformIO
  `library.json`, a CMake `add_subdirectory`); codegen runs at the vendor's configure phase, or
  ahead of the vendor tool where there is no hook → RFC-0072 (Draft), which absorbed RFC-0003
  (archived).
- Out-of-tree board provisioning: a board is an ordinary `package.xml` package, its deps are
  its `<depend>` entries → RFC-0087 / RFC-0062 (they superseded RFC-0013, archived).
- `nros_platform_*` is the sole system boundary: scalar services (alloc, sleep, clock, random)
  route through it on every platform, opaque-struct services may stay vendored, and the port
  owns the heap, with one Rust `#[global_allocator]` per image → RFC-0034 (Stable; the
  remaining single-bridge item is issue 2534). The ABI's caller asks and never assumes (object
  sizes, task attributes, specific return codes, a normalised priority band) → RFC-0076
  (Stable). The clock is one nanosecond symbol plus a resolution query → RFC-0073 (Stable).
- A board name states the reach of its build (`<where>-<stack>`, never the emulator) →
  RFC-0093 (Stable). Board support status is three authored primitives per registry row
  (`runs`, `cadence`, breadth), from which the book's support pages are generated → RFC-0114
  (Stable).
- A cross Linux board (`linux-aarch64-musl`) builds a static image by default, and a dynamic
  one when the image states `link = "dynamic"` (both roads together). C and C++ nodes on it
  compile with the provisioned zig, or a vendor gcc as the override. A vendor's shared
  libraries are named only in the node's own CMake, and resolve against a user-provided
  sysroot found on the locate ladder; the build checks every dynamic symbol against that
  sysroot before the device ever loads it → RFC-0144 (Stable).
- A test is an image that states what its console must show (`[image.<id>.test]`, the same
  grading as `nros run --expect`). `nros test` builds and runs every such image whose board
  runs on this machine, real silicon only when named, and an absent named board fails rather
  than skips → RFC-0146 (Stable).
- ThreadX runs one executor per sched task over one shared session, stacks from a byte pool,
  preemption threshold set at creation → RFC-0053 (Stable).
- `nros setup` as the single toolchain/SDK entrypoint, index-driven from `nros-sdk-index.toml`
  → RFC-0014. (`just <module> setup` recipes are thin callers.)
- That index is the SSoT for EVERY dependency class, not just toolchains: `[prereq.<key>]` over
  four providers, setup and doctor both deriving from it so remedies are computed rather than
  hand-written, and a `[tool.*]`'s dist declaring the host libraries it needs — measured from the
  dist, not listed by hand → RFC-0062. rosdep is not consulted anywhere.
- WHERE a tool comes from follows from what it does, not from whether we patched it
  (RFC-0062 amendment 2): a build input is pinned whatever the host has, a tool that
  must match something the host already runs comes from the system — shipping our own
  is the drift RFC-0075 removed for the zenoh router — and the remainder prefers the
  system once a version constraint can say "good enough" (phase-404).
- A prebuilt board library (zenoh-pico and the Rust image crate first) is named by the
  digest of every input that shapes its object code and is used only on an exact match;
  otherwise the build compiles it and names the first input that differed. Its bytes are
  trusted by SHA-256 and by a reproducibility rebuild, and it replaces its source download,
  the source being fetched only when a build needs it → RFC-0137.
- Cross-RTOS launch tree + manifest codegen → RFC-0015; per-RTOS scheduling survey → RFC-0016.
- Real-time timer primitive: RFC-0017; the RT executor model: RFC-0002 (Draft; its settled
  parts are carried by RFC-0084, RFC-0106, RFC-0108 and RFC-0113).
- Readiness is PUSHED: the backend's arrival path names the entity and the executor that owns
  it (upstream's `*_set_on_new_*_callback` slots), so an arrival sets one bit and wakes one
  executor; a slot whose backend cannot attribute arrivals keeps its `has_data` probe: RFC-0084.
- The executor waits until the minimum of its declared deadlines, on ONE platform park on its
  own wake object, rounded up to the port's stated granularity; it parks only when data can
  end the park: RFC-0106, amended by RFC-0113 (a session states its readiness or is refused).
- An image with several sched tasks shares ONE executor core (node tables, sessions,
  parameters, scheduling contexts, the arena); launch remaps are one `const` table in
  flash, and the arena floor applies only where demand is unknown → RFC-0107. Per core,
  one ready set ordered by the contract's rank, run by N preemption levels → RFC-0108,
  which amends RFC-0107's per-tier dispatcher.
- What the executor and scheduler did is ONE trace stream: two-word events through one
  installed sink (callback start/end, takes, job release/complete, budget throttling), and a
  deadline miss or budget overrun is a monitor violation in it, never a separate event. Each
  platform records the stream its own way (Zephyr CTF, FreeRTOS Tonbandgeraet), and one
  host converter writes Perfetto from any of them, on the recorder's clock → RFC-0142.

## 5. Codegen, workspace & user workflow

Messages are generated from `package.xml` by the in-tree `nros` CLI (`packages/cli/`), never
hand-written. Unmodified ROS 2 message packages build against nano-ros via codegen workspace
discovery → RFC-0023.

The workspace shape (single vs multi-node, Rust/C++/mixed):

- Project shape (every project is a workspace; `system.toml` only in a bringup) and `nros new`
  scaffolding → RFC-0121, which superseded RFC-0025's per-case file trees.
- The rationale that layout rests on (bringup rules, cmake drives when the graph crosses
  languages, launch XML verbatim) → RFC-0024 (Stable).
- Canonical standalone-example layout → RFC-0026. Nested-sequence message handling → RFC-0030 (archived: landed in
  phase-212).

Configuration is **language-agnostic and scale-uniform**: `system.toml` (universal system
descriptor, optional for single-node) + per-language manifests (Cargo `[package.metadata.nros.*]`
/ CMake `nano_ros_*`) as native-idiom projections the toolchain lowers; `nros.toml` is narrowed to
the embedded direct-mode runtime file (`config.toml` retired; root `nros.toml` rejected). → RFC-0004
(config) + RFC-0031 (RMW selection).

**One owner per fact** → RFC-0103 (Stable). Every configuration fact and every
resource location has one authored home, chosen by who owns it, and every
other carrier is generated from it:

- **Selections** (board, RMW, domain, locator, IP, transport) live in the
  image's `system.toml`. The board's descriptor supplies network defaults
  (`[board.net]`), and every board family merges the image's deploy overlay
  over them.
- **Knobs** have one registry row each
  (`packages/tooling/nros-zephyr-build/knobs.toml`), from which the env
  spelling `NROS_<GROUP>_<NAME>`, the Kconfig symbol and the Zephyr knob
  section are generated. On Zephyr the symbols are prompt-less defaults
  rendered from `system.toml`, so a second source is a Kconfig error.
- **Locations** go through one ladder (`nros_build_paths::locate`, `nros
  locate --why`): override > project `[sources]` > local edit > the store
  (`$NROS_HOME`) > the checkout. Tooling exports no location, so a linked
  worktree cannot inherit another checkout's trees.

Which road an image takes is RFC-0065 D3: cargo when every package is Rust, CMake when any
C or C++ package is in the image, on every board including bare metal (RFC-0130: CMake owns
the link, the Rust runtime arrives as a Corrosion staticlib), and west on Zephyr. The map of
how this meets the three build roads is
[canonical-build-path.md](../../book-internals/src/pipeline/canonical-build-path.md).

## 6. Language API surfaces

- The user-facing names are upstream's (`rclcpp::`, `rclc_`/`rcl_`, rclrs's shape for Rust),
  under the compile-or-conform rule; the measured surface is the generated, gated
  `docs/reference/api-surface/` + `api-parity-ledger/`: RFC-0089 (it superseded RFC-0037's
  hand-written record). What differs from ROS 2 and why: RFC-0036. A node has the stock
  graph interfaces by default (parameter services, `/rosout`, `/parameter_events`), with a
  per-image `node_interfaces = "none"` off switch (ruled for phase-556 W13).
- C++ constraints: freestanding, no exceptions, no heap, and a typed extern "C" FFI to
  `nros-node` that bypasses `nros-c`: RFC-0018 (RFC-0096 is the freestanding core).
- nros-c / nros-cpp hold no logic and no state machine, and delegate to Rust; mirrored
  registration fields are accepted: RFC-0019, which carries the review checklist (RFC-0020,
  archived); the periodic audit is category C1 of `docs/development/codebase-audit-checklist.md`.
- A C++ component IS-A `rclcpp::Node`, takes the executor-bound `rclcpp::NodeHandle` in its
  constructor and wires typed member callbacks there: RFC-0044; registered with upstream's
  `rclcpp_components_register_node` keywords: RFC-0057.
- One C parameter server, rclc's `rclc_parameter_server_t` shape, a handle over the executor's
  store with no allocator: RFC-0105.
- Logging is one implementation in `nros-log` behind all three surfaces (Rust `log_*!`, C
  `RCLC_LOG_*`, C++ `RCLCPP_*`), with loggers in a parent-pointer hierarchy: RFC-0102. An
  image may choose the compact format (`[knobs.log] format = "compact"`): format strings
  stay in a non-allocated `.nros_log` ELF section, the board sends an index and raw
  arguments as one ASCII-safe line, and `nros monitor` formats it from the ELF; `/rosout`
  is refused there: RFC-0145.
- Blocking helpers always take an executor handle (no hidden global) → RFC-0021.
- Entity constructors come in two tiers: convenient `fork` + customizable `clone` → RFC-0022.

## 7. Domain & safety

- Safety-critical platform integration analysis → RFC-0028.
- Zonal E/E vehicle architecture and where nano-ros fits → the survey
  [zonal-vehicle-architecture.md](../research/zonal-vehicle-architecture.md) (research, not an RFC).

---

## Open design fronts (today)

`Draft` RFCs are where the design is still moving, among them RFC-0072 (RTOS integration,
which absorbed the archived RFC-0003), RFC-0121 (the workspace-first layout) and, for
the build, RFC-0040 (distribution), RFC-0119 (CLI extension packages), RFC-0120
(`nros configure`) and RFC-0130 (one C/C++ build method). [docs/design/README.md](README.md)
holds each RFC's status; a `Stable` RFC changes by refinements tracked in its Changelog.
