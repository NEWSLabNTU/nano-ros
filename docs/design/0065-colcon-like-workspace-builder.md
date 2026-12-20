---
rfc: 0065
title: "A colcon-like builder: `nros build`, and the entry stops being hand-written"
status: Stable
area: build-toolchain-codegen
since: 2026-08
last-reviewed: 2026-11
implements-tracked-by: [phase-383, phase-588]
amends: [0024, 0026, 0048, 0070]
supersedes: []
superseded-by: null
---

# RFC-0065 — A colcon-like builder: `nros build`, and the entry stops being hand-written

**Amends:** [RFC-0026](0026-example-directory-layout.md) (a copied-out
*workspace* now requires `nros build`; single-package leaves are unchanged — since
retired by [RFC-0121](0121-workspace-first-project-layout.md) D6, under which every
image builds through the generated entry, a single-package project included),
[RFC-0024](0024-multi-node-workspace-layout.md) §2.4 + §9 (the
`nros build` rejection — see *Reconciliation* below), RFC-0048 (ament/CMake
integration + presets), RFC-0026 (examples are standalone copy-out projects),
[RFC-0070](0070-build-cache-layout.md) R1 (`install/` → `dist/`).
**Amended by:** [RFC-0085](0085-zephyr-workspace-and-west-handoff.md) (D5's
framework-entry escape, the west driver),
[RFC-0090](0090-codegen-version-is-the-compatibility-token.md) (`nros build`
refuses before emitting), [RFC-0094](0094-resolve-before-configure.md) (D1
gains stage 3.5, resolve), [RFC-0098](0098-generated-leaf-build-config.md) (D3:
no cargo workspace root), [RFC-0104](0104-dependency-pinning-and-project-lock.md)
(D1: stage 5 waits instead of `exec`), and [RFC-0130](0130-one-ros-cmake-build.md)
(D3, for boards whose startup is Rust: CMake owns the link when a C/C++ package
is in the image).
**Amended 2026-11-23** (D1: stage 5 proxies through a pty and keeps a log;
[phase-588](../roadmap/phase-588-build-output-pty-proxy.md)).
**Relates to:** [RFC-0063](0063-system-model-is-a-build-artifact.md) — that RFC
says the resolved model belongs in `build/`; this one decides who *owns*
`build/`.

## Problem

A nano-ros workspace user maintains build-system files that carry no decision of
theirs, and then repeats a six-command ritual to use them.

**The root file.** `examples/workspaces/c/CMakeLists.txt` is ~70 lines doing four
jobs — mapping board to toolchain before `project()`, listing packages by hand,
filtering entries by platform by hand, and promoting `NUTTX_DIR` out of a cmake
scope. **Every one of those four is derivable, and none is user intent.** Nine
workspace roots and eight root `Cargo.toml` files carry variations of it. A
workspace that gains a package but forgets the `SUBDIRS` line simply does not
build it — silently, because an absent subdir is not an error.

**The ritual.** `examples/workspaces/rust/README.md` tells a user to type:

```bash
nros setup linux
nros configure
nros dev codegen system --bringup demo_bringup
nros check --bringup src/demo_bringup
nros check --workspace .
cargo build -p linux_entry
```

`colcon build` is one command. The root file is what a *maintainer* feels; the
ritual is what a *user* feels. Both are this RFC's problem.

**The entry packages.** A workspace carries one entry package per (system,
board) pairing — `examples/workspaces/rust` has fifteen. Measured, they contain
almost nothing:

| what | measurement |
| --- | --- |
| every Rust entry source | ≤ 6 non-comment lines |
| every **embedded** C/C++ entry | **zero source files** — `CMakeLists.txt` + `package.xml` only |
| native C/C++ entry source | **2 lines** |

```c
/* examples/workspaces/c/src/linux_entry/src/main.c — the whole file */
#include <rclc/detail/main.h>
NROS_MAIN_C(nros_board_native, "demo_bringup:system.launch.xml");
```

That is `(board, launch)`. The C path has already reduced the entry to a
declaration; the Rust path has not.

## What we are NOT

Worth stating plainly, because the analogy misleads if taken too far. `colcon
build` walks a package tree and builds each package into its own artifact,
producing `build/` + `install/` with per-package shared libraries composed at
runtime.

nano-ros reads the **launch tree** and performs **one whole-system bake per
(bringup, board)**. There is no per-package shared library, no `install/` to
source, no runtime composition. Packages are inputs to that bake, not
independently deployable units.

The bake's product is a **set of artifacts, usually of size one** — see D8. A
bare-metal or host target yields a single executable; a production Zephyr target
yields the application plus its bootloader, sharing a signing key and partition
table. Treating the singleton as the general case is what would need undoing
later, so it is not assumed here.

So the borrowing is the FRONT of colcon (discover packages by walking the tree;
require no hand-maintained root manifest; put output under `build/`), not the
back.

### Why not reuse colcon itself

colcon is a real candidate — it is pip-installable without ROS, and
`packages/cli/colcon-cargo-ros2/` already registers fourteen
`ros.nros.<lang>.<platform>` build tasks. It is rejected for four reasons, the
first decisive:

1. **Per-package isolation fragments the cargo tree.** colcon gives each package
   its own cmake configure. RFC-0070 measured the consequence: of 182.3 GiB in
   cmake binary dirs, **151.7 GiB (83.2 %) was corrosion's own cargo tree**, and
   the 80.6 GB that phase-340 actually saved came from **one invocation over
   many packages**. colcon's model is the shape that measurement rejects.
   Avoiding it under colcon means making a single package build everything — at
   which point colcon contributes only a tree-walk we already own.
2. **We already have the parts it would give us.** Discovery is
   `nros-pkg-index`'s `package.xml` walk; ordering is `nros dev ws order` (phase-348
   W4), already called by `nano_ros_workspace(ORDER_FROM_DEPENDS)`.
3. **No target concept.** The existing `task/nros/build.py` shows the strain in
   its own comment: it reads `NANO_ROS_RMW` (a since-retired name) from an env var because *"the
   standalone per-package colcon task has no system config in scope"*.
4. **A second implementation to keep in sync.** Discovery and ordering in Python
   beside the Rust ones is the "second spelling instead of a shared helper"
   class this repository names as its recurring bug source.

colcon keeps the role RFC-0024 §2.2 already gave it: an **outer** seam for
Autoware-style integration, never the inner loop. A nano-ros workspace and a
ROS 2 workspace are separate trees on different OS and ROS layers; they are not
built together.

## Reconciliation with RFC-0024 §2.4

RFC-0024 constraint 4 reads *"nros never a build verb. No `nros build` / `nros
test` / `nros flash`"*, and §9 rejects the verb as *"re-creates colcon's
wrapping anti-pattern; hides cargo/cmake diagnostics."* Phase-222 deleted the
verb; `nros doctor` still warns on it.

**That objection is to wrapping the compiler, not to deriving the root.** This
RFC's builder does not wrap:

* **Stage 5 hands off; it never pipes.** The native tool's stdio is the
  terminal's. A rustc error is byte-identical to `cargo build`'s, because
  nothing is capturing it. This is also precisely what colcon cannot do — its
  per-package task model must capture output in order to attribute it. (Until
  phase-485 W3 the handoff was an `exec`. It is now a child with INHERITED
  stdio, so `nros` can record the project lock after the build (RFC-0104 D4).
  Nothing is captured, and `nros build` exits with the child's own status.
  Since 2026-11-23 (D1's amendment, phase-588) the child runs on a pty that
  `nros build` holds. The bytes reach the terminal unchanged and a copy goes
  to `<tool>.log` in the image's build directory (the cargo target dir, the cmake binary dir, the west build dir), read only after a failure. Nothing is
  rewritten or filtered, which is what this reconciliation rests on.)
* **The generated root is a real build tree.** `build/<coord>/CMakeLists.txt` is
  an ordinary cmake project; `cmake --build build/<coord>` works by hand
  forever after. RFC-0024 §2.3 ("cargo / cmake stay user-facing") holds
  literally.

So §2.4 is amended in scope, not overturned in principle: **`nros build` writes
the root and hands off; it does not own the build.** `nros test` and `nros
flash` remain rejected — they have no derivation to perform, so they would be
pure wrapping.

## Decision

### D1 — `nros build` is a five-stage pipeline that ends in `exec`

> **Amended (2026-11-23, user ruling; phase-588, issue 2836).** Stage 5 runs
> the native command on a pseudo-terminal that `nros build` holds, instead of
> handing it the terminal by inheritance. `nros build` copies every byte the
> tool writes to its own stdout unchanged and to `<tool>.log` in the image's build directory (the cargo target dir, the cmake binary dir, the west build dir).
> The tool still sees a TTY of the caller's size, so colour, progress bars
> and line buffering are as under a bare `cargo build`. Where `nros build`'s
> stdout is not a terminal, the tool gets none either, as before.
> SIGINT and SIGTERM are forwarded to the tool's process group and SIGWINCH
> resizes the pty, so a Ctrl-C still stops the compiler. The exit status is
> still the tool's own, unmapped.
>
> What changes is "nothing is captured". The bytes still reach the terminal
> untouched, but a copy is kept, so that after a FAILED build `nros build`
> can read the log and say what the build already knows. The first reading
> is a memory-region overflow at link: the image's main stack and its
> stack-floor row, the heap, and the knob to move. A successful build prints
> nothing new.

> **Amended (phase-485 W3, RFC-0104 D4).** Stage 5 hands the native command
> stdio by INHERITANCE and waits, instead of `exec`ing. A build's record of
> what it READ exists only once it has run, and a process that has become the
> build can record nothing. The two guarantees `exec` was chosen for still
> hold. Output is never captured, so diagnostics are byte-identical. The exit
> status is the native tool's own: a failing child's code becomes `nros
> build`'s code, and a signal becomes 128 + signal.

```
nros build [<image>] [--board <board>] [-- <native build args>]

  1. DISCOVER   walk package.xml → pkg index → topological order
  2. RESOLVE    the image: argument > [system] default_images > list and fail
  3. PREFLIGHT  toolchains / SDKs / sources present?
  4. GENERATE   msg bindings + system model + the ROOT BUILD FILE → build/<coord>/
  5. EXEC       cmake --build / cargo build / west build — stderr untouched
```

Stages 1–3 exist today (`nros-pkg-index`, `nros dev ws order`, `nros setup`, `nros
doctor`, `nros configure`). Stage 4's root emitter and the driver that sequences them
are the new code.

**Bare `nros build` never guesses and never surprises.** `[system]
default_images` names the default set; absent it, a workspace with several
images lists them and fails. `--all` builds every image.

```
$ nros build
error: this workspace declares 8 images and no default.

  native   zephyr    freertos    nuttx
  robot1   robot2    esp32-qemu  threadx-linux

  build one:   nros build linux
  build all:   nros build --all
  or declare:  [system] default_images = ["linux"]
```

PlatformIO's `default_envs` is the model, with one deliberate divergence: `pio
run` builds **every** environment when none is named, and that is wrong here.
`examples/workspaces/rust` declares eight images across three cross toolchains,
so an accidental bare invocation would be a very expensive way to learn the
default. One declaration per multi-image workspace is the cheaper trade.

### D2 — Provisioning asks once, and never in CI

Stage 3 auto-fetches what the index can fetch, **after prompting with the
download size**. `--yes` skips the prompt. **A non-TTY behaves as verify-only**:
it never fetches and never blocks, failing instead with the exact `nros setup`
line. License-gated packages are never auto-fetched in any mode — they fail
naming the package and the manual step.

### D3 — The road is chosen by the board, not by the language mix

*Rewritten 2026-11-14 (phase-555 W3) as one current table. The layers it
replaces (the 2026-08-26 cargo-root correction, its 2026-09-10 supersession by
RFC-0098 D9, the 2026-09-28 `idf.py` deletion, and the 2026-11 exceptions note)
are in the changelog: the first three condensed, the `idf.py` amendment in full.*

| image | road | stage 4 emits | stage 5 runs |
| --- | --- | --- | --- |
| every package in the image is Rust | **cargo** | the generated entry `build/<coord>/<entry>/Cargo.toml`, its own cargo root (no workspace root anywhere), and `build/<coord>/nros-cargo.toml` | `cargo build --manifest-path <entry>/Cargo.toml --config <coord>/nros-cargo.toml` |
| any C or C++ package in the image, on any board, bare metal included | **cmake** | `build/<coord>/CMakeLists.txt` calling `nano_ros_workspace(…)`; CMake owns the final link, and the Rust runtime (plus, on a board whose startup is Rust, the board crate) arrives as a Corrosion staticlib ([RFC-0130](0130-one-ros-cmake-build.md) D2) | `cmake` + `ninja` in `build/<coord>/cmake` |
| a Zephyr board | **west** | the image's application, generated per image at `build/<coord>/<image>_entry/` ([RFC-0085](0085-zephyr-workspace-and-west-handoff.md) D4) | `west build -b <board>` |
| an esp32 board whose image crosses languages | **none** | nothing: the choice refuses, naming issue 1525 | — |

`plan::driver_for` / `driver_for_board` (`packages/cli/nros-cli-core/src/builder/plan.rs`)
is the one implementation, and its third outcome is `Err(NoRoad)`.

- **Mixed is not a fourth road.** RFC-0024 §6.3: cargo can be consumed as a
  CMake target (Corrosion), CMake cannot be consumed as a cargo target, so when
  the graph crosses languages CMake wins. One configure per coordinate keeps the
  single Corrosion cargo tree.
- **The esp32 refusal is about the board, not the chip.** Pure Rust on a
  `board-run` esp32 board (the esp-hal esp32-c3) is a cargo image, decided by the
  board descriptor's kind. Only a cross-language esp32 image has no road: there
  is no ESP-IDF component, no knob carrier and no `[tool.esp-idf]` index entry.
  Issue 1525 states what re-adding one would need.
- **Stage 4 writes no root a user would otherwise write.** The cargo entry needs
  no `[workspace]` root (RFC-0098 D9: one would make cargo refuse the entry). A
  hand-written Zephyr application stays the user's, named by the escape in
  RFC-0085 D4.
- **Copy-out projects (ruled 2026-11-14, phase-555 W3).** A C or C++ package is
  an ordinary ROS 2 CMake package (RFC-0130 D1), so its promise stays: it
  configures and builds with plain `cmake` against `find_package(nano_ros)`.
  A Rust package does not keep a "plain `cargo build`" promise: its build
  configuration is generated (RFC-0098 D1/D2), so it builds through `nros build`
  or after `nros configure`. Either way its output stays native, beside the
  source ([RFC-0070](0070-build-cache-layout.md) R1's copy-out row).

### D4 — Entry × board → image. The entry is generated.

An entry package does not *have* a `main`; it *gives* one to a board.

| board | who owns `main` | what the entry supplies |
| --- | --- | --- |
| native / Linux | the entry — real `fn main` | `<LinuxBoard as BoardEntry>::run(…)` |
| Zephyr | Zephyr's C `main` | a **staticlib** exporting `rust_main` |
| FreeRTOS (C) | board startup | generated TU carrying `nros_app_main` |
| ~~ESP-IDF~~ | ~~idf's `app_main`~~ | ~~the component registration~~ — retired: the component shell went in phase-468 W2, the driver in D3's 2026-09-28 amendment |

So entry and board are **independent axes that get paired**, not one implying
the other. The C/C++ side already encodes this: `nano_ros_entry` takes `DEPLOY
<board1> [<board2> …]`, a **list** of supported boards, gated by
`if("${NROS_BOARD}" IN_LIST _NRA_DEPLOY)`. phase-372 W2 made one C++ leaf
serve two boards with `BOARD ${NROS_BOARD}`.

**Therefore the entry is derivable from `(launch, args, board)` and is
generated into `build/<coord>/`.** A workspace contains no entry packages.

What is *not* derivable, and where each thing goes:

| not derivable | home |
| --- | --- |
| RTOS config overlays — `prj.conf`, `prj-<rmw>.conf`, `boards/*.overlay`, `sdkconfig.defaults` | the **bringup package**, under `boards/<board>/` |
| panic handler, `[profile.release]` | **declarations on the image** — D5 |
| a genuinely unforeseen hand-written entry | `nros materialize` — D5, shape-stamped |
| third-party code that must be linked | a **support package** — D12 |

Overlays are indexed by board × RMW (`prj-zenoh.conf`, `prj-cyclonedds.conf`),
never by entry — evidence they were never entry property. They move to the
bringup package, which already owns `system.toml` and `launch/`, matching the
nav2/Autoware convention of a bringup package carrying `config/`.

### D5 — Declarative escapes first; materialising is the last resort

**An earlier draft of this RFC made `nros eject` the primary escape hatch. The
closest prior art ran that experiment and abandoned it.** Expo shipped `eject`,
found it was *"a one-way door for most projects"*, and replaced it with
Continuous Native Generation — where `eject` is now *"historical vocabulary"*.
Their stated reason is the one that applies to us directly: *"If you modify the
generated directories manually then you risk losing your changes the next time
you run `prebuild --clean`. **Instead, use config plugins.**"*

So the escapes that are **known** become declarations on the image, and never
leave generation:

```toml
[image.freertos]
kind  = "embedded"
board = "mps2-an385-freertos"
panic = "halt"                 # RFC-0077 policy, forwarded to nros::main!

[image.esp32-qemu]
kind    = "embedded"
board   = "esp32-qemu"
panic   = "own"                # a support package carries the handler — D12
profile = { opt-level = "z", lto = true }
```

**`panic` is not a new vocabulary — it is the existing one, forwarded.**
`nros::main!` already takes `panic = "platform" | "halt" | "own"`
([RFC-0077](0077-image-runtime-is-the-images-choice.md), phase-366 W7.a): a
**policy**, not a crate name. Routing to `nros_platform_panic`, parking the
core, or declaring that this image supplies its own `#[panic_handler]`. An
earlier draft of this RFC wrote `panic = "semihosting"` / `"esp-backtrace"`,
which is a category error — those are the crates an entry pulls in *under* the
`own` policy, and inventing a second spelling for a shipped key is precisely the
"second spelling instead of a shared helper" defect this repository keeps
paying for.

The composition matters: under D4 the entry is generated, so `panic = "own"`
means *something else in the image* must carry the handler — and D12's support
package is exactly that slot. The two escapes meet rather than duplicating.

RFC-0077's own title, "The image runtime is the image's choice", is independent
support for D6: the runtime policy was already understood as a property of the
**image**, before this RFC named the table.

That covers every escape the survey found (D4): the panic policy and the
per-board build profile. The custom spin loop already has its own supported
seam, RFC-0024 §11.8.

**Amended 2026-10-24 (issue 1511): a pre-boot step is a declaration too.**

```toml
[image.linux]
board       = "linux"
before_boot = "my_pkg::open_can"   # fn() -> Result<(), &'static str>
```

`nros build` forwards it as `nros::main!(before_boot = my_pkg::open_can, …)`.
The macro emits the call as the first statement of the boot, before the board
does anything:

- in the OwnedSpin entry (hosted, NuttX, FreeRTOS, bare metal) it runs before
  `setup_transport`;
- on Zephyr it runs after `rust_main` has set up the log sinks and before
  `wait_network`;
- on esp-hal it runs before `run_with_deploy`.

An `Err` becomes `RuntimeError::BeforeBoot(reason)` and the board's failure
exit. The binding is typed against the documented signature, so a wrong
function is a type mismatch naming that signature rather than an error deep
in the expansion.

Why this is a declaration and not a reason to materialise: running one step
before the runtime starts was the commonest case that pushed a user towards
`nros materialize`, and materialising for it handed them everything the macro
does, which is far more than the step. The hook leaves the entry generated,
so the launch file still reaches it.

Its reach is deliberately limited:

- **Rust entries only.** It is a `nros::main!` argument. The C/C++ roads
  refuse it, naming the image, rather than dropping the step silently.
- **Not on RTIC or Embassy**, whose framework owns the first statement and
  has its own init. The macro refuses it there.
- **Nothing has booted when it runs.** On a bare-metal board that includes
  the board's own hardware init. Hardware every image on a board needs
  (clocks, DMA, flash unlock) still belongs in the board's `init_hardware`
  (D11).

The order of escapes is now: an `[image.*]` key, then `before_boot`, then a
board package, and `nros materialize` last, for customisation extensive enough
to replace the macro.

`nros materialize <image>` remains for the genuinely unforeseen. It writes the
generated entry into `src/<name>_entry/` as a real, owned package, and the
builder afterwards uses that package rather than regenerating it.

**What materialising does and does not freeze — this is narrower than it
looks.** A materialised entry is a one-line `nros::main!(launch = "…")`, and
that macro reads the launch XML **at expansion time** (its tracked inputs are
"launch.xml, every `package.xml` the pkg-index walked"). The RMW and capability
selection likewise flows through the owned entry's adapter crate,
`<entry>_nros_derived` (RFC-0071 D13; `*_nros_selection` before 2026-11-05),
which `nros configure` regenerates. So adding a node to a launch file reaches a materialised entry on
the next compile: **the derivation stays live.**

What freezes is the *shell* — `#![no_std]` / `#![no_main]`, the panic handler,
board boilerplate like `esp_app_desc!()`, `[profile.release]`, and
`[[bin]]`-vs-`[lib]`. If nano-ros later changes what an entry for a given board
must *look like*, a materialised one silently keeps the old shape. That is issue
0798's class one layer up — a hardcoded entry while the system around it moved.

So materialising needs a **shape stamp, not a second mode**: the materialised
package records the generator version and the board shape it was cut for, and
`nros build` warns when that shape has since moved. It also **requires a test
proving a materialised entry still builds** — a decorative escape silently
deletes capability.

> **Considered and rejected: a third "vendored" mode** (committed generated
> output with a freshness gate, the `nros-rmw-cffi/src/generated.rs` +
> `check-abi-bindings` pattern). It was proposed for the safety-critical case,
> on the reasoning that ISO 26262 / IEC 61508 treat code generators like
> compilers ("the procedure applies to compilers and code generators", "each new
> version of an off-line support tool shall be qualified") and therefore want the
> emitted code under configuration control. But materialising **already** places
> the entry package under version control, and — per the paragraph above — the
> part a safety argument actually cares about is not frozen by it. A third mode
> would add a gate, a command and a doc section to cover a gap the second mode
> does not leave.

### D5.1 — `[image]` is a base section

Following PlatformIO's `[env]` / `[env:NAME]` split, a bare `[image]` table
carries keys shared by every image, and `[image.<id>]` overrides them. Without
it, an eight-image workspace repeats its RMW, edition and profile eight times —
and eight copies of one fact is how they start disagreeing.

### D6 — `[image.<id>]` is a NEW table; `[deploy.<id>]` keeps placement

**Corrected 2026-08-26 on first contact with the code.** An earlier draft made
this a *rename*. It is a **split**, and the reason is ownership:

```rust
pub use ros_launch_manifest_model::system_config::DeployBlock as DeployTarget;
```

`[deploy.*]` is not ours. It is an upstream `#[serde(deny_unknown_fields)]` type
from `nano-ros-project/ros-launch-manifest` (git tag v0.1.11), so a field added there
must land in another repository first — the wall RFC-0078 already hit and
documented in `cargo_metadata_schema.rs`.

**The two are independent concepts, N:M, and upstream has already paid for the
merge.** Its placement resolver filters our half out:

```rust
let partitioning: Vec<(&String, &DeployBlock)> = self.deploy.iter()
    .filter(|(_, b)| b.applies_to_launch(launch_file))
    .filter(|(_, b)| b.kind.as_deref() != Some("embedded"))   // <- excluded
```

…with the comment *"placement counting blocks it was never meant to govern …
**this one is a conflated axis**"*, and *"With SEVERAL [embedded blocks], the
fallback asks which of N whole-system board builds runs a given node, and the
answer is 'all of them' — a node→target map cannot say that."*

Upstream has also ruled the build half is not its vocabulary: *"This crate
models launch and system STRUCTURE. A consumer's site configuration — where its
RTOS SDK lives, which network stack it chose … is not that vocabulary."*

The cardinality test settles it — all three cells are populated in **one**
`system.toml` (`examples/workspaces/rust/src/demo_bringup/`):

| case | example | why |
| --- | --- | --- |
| **placement, no image** | `[deploy.robot1]`, `[deploy.robot2]` | declared, and **no entry package points at either** |
| **image, no placement** | every `kind = "embedded"` block | upstream excludes these from placement by design |
| **both** | `[deploy.native]` | a machine that is also a host build; 7 entries claim it |

So:

```toml
[deploy.robot1]              # ros-launch-manifest — PLACEMENT
kind   = "self"
nodes  = ["/talker"]

[image.robot1]               # nano-ros — BUILD
board  = "linux-x86_64"
launch = "multihost.launch.xml"
args   = { host = "robot1" }

[image.freertos]             # no deploy block needed:
board  = "mps2-an385-freertos"   # embedded was never a placement
panic  = "halt"
```

`kind` stays upstream's, meaning what it always meant. An `[image.<id>]` needs
no `[deploy.<id>]`, and a `[deploy.<id>]` needs no `[image.<id>]`.

**Consequences.** No upstream release is in the critical path. The `kind =
"embedded"` deploy blocks that exist only to name a board become deletable once
their `[image.*]` lands. And the deprecation window (D1's phase-222 pattern)
covers only the **build fields inside `[deploy.*]`**, never the table — the
placement half is upstream's and is not being retired.

### D7 — Vocabulary: there is no `--target`

"target" already means four things here — the Rust triple
(`DeployTargetMetadata.target`), cargo's `--target`, a cmake build target, and
the old `[deploy.<id>]` id. A fifth meaning on our own flag would collide with
the `--target` users pass through to cargo. **Board** and **image** are the two
nouns; `--target` is not a flag `nros build` defines.

```
nros build                    # sole image, or list and fail
nros build robot1             # one declared image
nros build --board <b>        # every image on that board
nros materialize robot1       # own the generated entry (one-way)
```

### D8 — Output layout

Build trees live at `build/<coordinate>/`, coordinate in RFC-0070 R2's existing
vocabulary (platform, rmw, feature-sig) — **never a new ad-hoc suffix**. One
configure per coordinate, so switching board or RMW selects a different tree
rather than thrashing one.

**Amended 2026-11-07 (issue 2287).** A CMake workspace's coordinate also names
the BRINGUP, last: `build/<platform>-<rmw>[-<board>][-cfg<hash>]-<bringup>/`.
The generated root is per bringup (`nano_ros_workspace(SYSTEM <bringup>)` and
that bringup's entries), so is the shared runtime's sizing descriptor, and two
bringups on one board took turns rewriting one tree, recompiling the Rust
runtime on every switch. The cargo coordinate is unchanged.

**Amended 2026-11-22 (issue 2702, RFC-0100 D12 amended).** And then the IMAGE:
`build/<platform>-<rmw>[-<board>][-cfg<hash>]-<bringup>-<image>/`. Every C/C++
workspace image has a configure and a runtime of its own, sized for exactly
that image; a shared runtime was sized for its images' envelope.

Finished artifacts land in **`dist/<image>/`**, and that directory holds a
**set** plus a manifest naming which member is flashable:

```
dist/zephyr-nrf52840/          dist/native/
  manifest.toml                  manifest.toml
  app.signed.hex                 demo          # a set of one — same shape
  mcuboot.hex
  merged.hex
```

The singleton is not a special case; it is a set of one. This falls out of
Zephyr **sysbuild**, whose most common configuration is "build my app and an
MCUboot bootloader, same key, same partition table" — so on any board with a
bootloader the product is ≥2 artifacts with config that must stay in sync. A
`dist/` layout assuming one file would have to be re-cut the first time anyone
ships a signed image.

**Who declares that a board wants a bootloader: Zephyr already decided.** An
application asks for one with a `sysbuild.conf` carrying
`SB_CONFIG_BOOTLOADER_MCUBOOT=y`, optionally with a `sysbuild/mcuboot.conf`
merge fragment. So the presence of that file in the board's config directory
**is** the declaration, and `nros build` passes `--sysbuild` when it is there.
We invent no key of our own.

**Verified in Zephyr's source, because its documentation does not say.** The
docs describe `APPLICATION_CONFIG_DIR` as covering Kconfig fragments and
devicetree overlays and are silent on sysbuild, so this was read from
`share/sysbuild/cmake/modules/sysbuild_kconfig.cmake` (Zephyr v3.7.0,
`36940db938a`):

```cmake
zephyr_get(APPLICATION_CONFIG_DIR)        # sysbuild honours it, and caches it
                                          # "in order for the setting to
                                          #  propagate to images"
zephyr_get(SB_APPLICATION_CONFIG_DIR)     # sysbuild-specific override
if(DEFINED SB_APPLICATION_CONFIG_DIR)
  set(APPLICATION_CONFIG_DIR ${SB_APPLICATION_CONFIG_DIR})
endif()
set_ifndef(APPLICATION_CONFIG_DIR ${APP_DIR})
...
# "sysbuild.conf is an optional file, because sysbuild is an opt-in feature."
zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR} KCONF SB_CONF_FILE
            NAMES "sysbuild.conf" SUFFIX ${FILE_SUFFIX})
```

Three facts follow, all favourable:

* `sysbuild.conf` **is** looked up in `APPLICATION_CONFIG_DIR`, so D10's
  external config directory carries the sysbuild declaration with no extra
  machinery;
* one `APPLICATION_CONFIG_DIR` reaches **both** sysbuild and the images beneath
  it, because sysbuild forces it into the cache;
* presence-based detection is Zephyr's own model, not our inference — the file
  is optional precisely because sysbuild is opt-in.

`SB_APPLICATION_CONFIG_DIR` and `SB_CONF_FILE` remain as escape hatches if
sysbuild config ever needs to live apart from the app's.

**`manifest.toml` must be consumed, never globbed, and must be complete.**
ESP-IDF's `flasher_args.json` is the precedent — "project flash information in
JSON format, used by `idf.py` and other tools" — alongside `flash_project_args`,
consumable directly as `esptool @build/flash_project_args`. It also supplies the
cautionary tale: a filed bug reads *"flasher_args.json is missing entry for
`bootloader` when built with secure boot v2"*. The manifest silently fell behind
the artifacts when a feature was added. So the invariant is a **gate**: every
file in `dist/<image>/` is named by that image's manifest, and an unnamed
artifact fails the build rather than being flashed by a glob that guessed.

`dist/` is deliberately not `install/`: that name promises an environment to
source, which nano-ros will never have, and a ROS user's first move would be a
`source dist/setup.bash` that cannot exist. This amends RFC-0070 R1, which
names `install/` for workspace scope.

### D9 — A board is a (machine, platform) pair, and the registry resolves it

Two platforms on one SoC are **two boards**. The tree already encodes this and
already paid for it: `PlatformId` in `matrix.rs` enumerates `Linux`,
`ZephyrNativeSim`, `ZephyrQemuCortexM`, `FreertosMps2`, `FreertosPosix`,
`QemuBaremetal`, `NuttxArm`, `NuttxRiscv`, `ThreadxLinux`, `ThreadxRiscv64`,
`Esp32Qemu`, `Fvp` — (machine, platform) pairs under a name that says
"platform". mps2-an385 alone appears three times, as `QemuBaremetal`,
`FreertosMps2` and `ZephyrQemuCortexM`. `matrix.rs` records the cost of learning
this:

> phase-337 W2 added this because "Zephyr" previously meant exactly one config:
> `native_sim/native/64` … **That is a board, not a platform** — and the
> difference is not academic.

Bringing that one witness up surfaced **five real defects**, every one invisible
to native_sim. micro-ROS reached the same conclusion independently: its entry
point is `create_firmware_ws.sh [RTOS] [Platform]`, with per-pair config
folders (`config/freertos/crazyflie21`).

Board **identity** therefore splits per platform always. Board **crate** count
does not have to follow: `nros-board-zephyr` serves three boards and
`nros-board-nuttx-qemu` two, because Zephyr and NuttX own their own board
abstractions and our crate is a shim over theirs, while baremetal and FreeRTOS
have no such tree so we carry it. Identity is user-facing; crate count is
implementation.

**One vocabulary at the surface.** `[image.*].board` today mixes seven nano-ros
keys with one raw Zephyr string (`native_sim/native/64`) — the same conflation
phase-337 W2 removed from `PlatformId`, still live one layer up. The user always
writes a nano-ros board id; `board-support.toml` carries the framework's own
board string for platforms that have one, and the builder resolves it. Nothing
authored in a bringup is a framework's private vocabulary.

### D10 — Overlays reach the framework through its own external-config knob

nano-ros knows **no overlay filenames**. Per platform it knows one thing: which
knob receives an external config directory.

| framework | knob |
| --- | --- |
| Zephyr / west | `APPLICATION_CONFIG_DIR`, plus `EXTRA_CONF_FILE` / `EXTRA_DTC_OVERLAY_FILE` for absolute paths |
| ESP-IDF | `SDKCONFIG_DEFAULTS` (a list; env var or CMake var) |
| NuttX | `CONFIG_APPS_DIR` |
| FreeRTOS / ThreadX / baremetal | none — the board crate owns the config header |

Zephyr's `APPLICATION_CONFIG_DIR` takes configuration files from the named
directory — but **the builder must pass overlays as `EXTRA_CONF_FILE`, never
`CONF_FILE`.** `configuration_files.cmake` puts every auto-discovery inside a
guard:

```cmake
zephyr_get(CONF_FILE SYSBUILD LOCAL)
if(NOT DEFINED CONF_FILE)                       # <- only when UNSET
  zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}        KCONF CONF_FILE NAMES "prj.conf" … REQUIRED)
  zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}/socs   KCONF CONF_FILE QUALIFIERS …)
  zephyr_file(CONF_FILES ${APPLICATION_CONFIG_DIR}/boards KCONF CONF_FILE …)
```

Setting `CONF_FILE` explicitly **suppresses `boards/` and `socs/` discovery
entirely**. An earlier draft of this RFC claimed the opposite. Both of our own
downstream projects had already hit it — `nano-ros-rt-eval`'s justfile carries
the note *"boards/<board>.conf does not automerge under explicit -DCONF_FILE;
pass the NSOS … overlay explicitly"* — and our own zephyr entries pass
`-DCONF_FILE="prj.conf;prj-zenoh.conf"`, so they are suppressing it today.

Note also `socs/` beside `boards/`, and Zephyr's own **variant** mechanism:
`prj_<buildtype>.conf` sets `CONF_FILE_BUILD_TYPE`, which then selects
`boards/<board>_<buildtype>.conf`. An image's variant maps onto that rather than
inventing a parallel axis — ASI's `prj_actuation.conf` is already this shape.

**Conf fragments are per-IMAGE, not per-board.** `nano-ros-rt-eval` builds one
app on one board twice — `build-zephyr-edf` with `prj-edf.conf`,
`build-zephyr-backfill` without — and ASI carries `tracing.conf`,
`tracing_stats.conf` and `nano_ros_overlay.conf`, named by concern. So the
overlay set is declared on `[image.<id>]`, and `boards/<board>/` is only the
default location for the board-keyed ones.

**A path whitelist is explicitly rejected.** Zephyr's overlay surface is open
and grows with releases — `.conf`, `.overlay`, `dts/bindings/`, `snippets/`,
`Kconfig` — so a whitelist would silently drop a file the user added. That is
the silent-drop class this repository keeps paying for; the framework, not
nano-ros, decides what a file in its config directory means.

Note the split by **author**, which is what makes this small: the board's
*baseline* config is nano-ros's and already ships in the board crate
(`nros-board-freertos-posix/config/FreeRTOSConfig.h`, the NuttX `defconfig`,
`cmake/zephyr/<board>.conf`). The overlay is a user **delta** on top, and today
only Zephyr has a non-empty one. The other platforms' knobs stay unused until
something needs them.

### D11 — A custom board is a board crate, not an overlay

Vendor SDKs generate per-board **source**, not just config: MCUXpresso Config
Tools emit `pin_mux.c/h` and `clock_config.c/h` into a project `board/` folder
("if you don't structure this correctly, your project won't work correctly with
the Config tools"), and note that pin-mux files are *"always customized for each
application"*. STM32CubeMX has the same shape via `.ioc`. An out-of-tree NuttX
board needs `Kconfig` + `defconfig` + `Make.defs` + `Makefile`.

None of that is configuration, so none of it belongs in
`src/<bringup>/boards/<board>/`. **A custom board is authored as a board crate**,
exactly like the in-tree ones, and the authoring story belongs to
[RFC-0012](0012-board-bsp-integration-architecture.md), not here. This RFC states the
boundary explicitly because an overlay directory otherwise reads as covering it,
and someone will try.

### D13 — Migration is a third wave, and the old paths are retired

The builder ships first and proves itself on new workspaces; **all nine of the
repository's own workspace roots migrate once the feature is complete**; the
hand-written paths are then **retired**, not left as a second supported shape.

Ordering matters more than speed here. Migrating during development would mean
re-migrating on every design change, and leaving the old paths alive
indefinitely is how a tree ends up with two ways to build — the thing this RFC
exists to remove. Yocto multiconfig settles that one-tree-many-boards is
feasible, so the risk is sequencing, not design.

### D14 — `--offline` is a scoped, honest guarantee

A production build wants to state that it performed **no network I/O**: its
inputs were what was on disk, and nothing was fetched while it ran. Three
distinct needs sit behind that — SBOM correctness (a fetched dependency appears
in no lockfile, so the SBOM describes the lockfile faithfully while the ghost
never shows), reproducibility (a remote input can change between builds), and
air-gapped environments (which need a loud failure, not a DNS timeout).

**Five paths in this build can reach the network, not one:**

| path | status |
| --- | --- |
| `nros setup` in stage 3 | what D2 governs |
| `cargo` | mitigated — `scripts/bin/cargo` injects `--locked` project-wide; `--frozen` is `--locked --offline` (2026-11: the shim is retired, RFC-0104 D9; a leaf lock is checked against the pin set after resolution) |
| cmake `FetchContent` for Corrosion | **live hole** — see below |
| `west update` | not `west build`, but a stale workspace triggers it |
| git submodules | provisioning-time |

The Corrosion fallback is the one that matters, because it fires **inside stage
5**, after the builder has handed off. `NanoRosCorrosion.cmake` describes itself:

```cmake
# the caller falls through to FetchContent, which is the offline-hostile but …
FetchContent_Declare(Corrosion
    GIT_REPOSITORY https://github.com/corrosion-rs/corrosion.git
```

A configure with no matching prefix in the SDK store silently becomes a git
clone, and issue 0500 already records that both provisioning paths "print
success either way".

**So the flag promises exactly two things**: stages 1–4 perform no network I/O,
and stage 5 is invoked with the native tool's own offline spelling where one
exists — `cargo --frozen`, and Corrosion resolved from the store or a **named
failure** rather than a clone. It does **not** promise that an arbitrary user
`CMakeLists.txt` refrains from fetching; a guarantee that cannot be kept is
worse than none.

The value is therefore not the flag but what it converts: **silent fallbacks
become loud failures.** Vocabulary reuses what exists rather than minting a
third word — `nros setup --check` is already "verify, name what is missing,
fetch nothing", and issue 0676 records the `--offline`-vs-`--frozen` ruling for
cargo.

### D12 — Third-party code enters through a package, and force-linking is a keyword

Three shapes, and they do not want the same answer:

| what | where | works today |
| --- | --- | --- |
| an app-level library a node uses (sensor lib, CAN stack) | a **node package** dependency — flows transitively into the image | yes, unchanged |
| an SoC/board-level vendor layer (NXP RTD/MCAL) | a **board crate** (D11) | yes |
| code with **no referencing symbol** — vectors, driver init tables, a `.a` needing whole-archive | a **support package**, below | new |

The third row is the one the design must answer, because dead-code elimination
drops it and — under D4 — there is no entry `CMakeLists.txt` for a user to add a
link line to.

**The code lives in an ordinary package; force-linking is a declared keyword the
builder implements.**

```cmake
# src/rtd_mcal_pkg/CMakeLists.txt
nano_ros_support_library(rtd_mcal
    SRCS     generated/*.c
    INCLUDES include
    WHOLE_ARCHIVE)
```

**Why a keyword and not a flag the user writes.** We whole-archive today through
a raw `-Wl,--whole-archive,$<TARGET_FILE:…>` (`NanoRosLink.cmake`), and issue
0475 records what that costs: CMake cannot see a file inside a flag string, so
the construct carries **no rebuild edge** — a backend edit relinked the old
object, and the only cure was `rm -rf` on the build dir. Asking users to
hand-write it is asking them to reproduce a defect we have already paid for.
Behind the keyword the builder emits the flag **and** the `LINK_DEPENDS` that
gives it an edge.

Owning the spelling also buys a migration for free. Our CMake floor is **3.22**,
so the portable `$<LINK_LIBRARY:WHOLE_ARCHIVE,…>` generator expression (3.24+,
which CMake's own docs say projects should prefer "instead of manual
implementations") is out of reach today. When the floor rises, the keyword's
implementation changes and **no user file does**.

ESP-IDF reached the same conclusion independently:
`idf_component_register(SRCS … WHOLE_ARCHIVE)` is a declared keyword on the
component, not a flag its author writes. Zephyr, which has no equivalent, has an
open issue asking for a way into its whole-archive group and a bug report titled
*"Linking static library with use of `zephyr_link_libraries` may end with
undefined symbol error"*.

**A vendor tool's output is committed, never invoked by us.** NXP RTD is
configured in EB tresos Studio / S32CT, which generates MCAL C from `.xdm`
config *before* the build, across GCC/IAR/DIAB/GHS. `nros build` does not run
it. The `.xdm` is user intent and the generated C is their tool's artifact;
both live in the support package and both are committed. This is the same
per-(board, application) generated-source shape D11 found in MCUXpresso Config
Tools, so the two decisions share one answer: **a package, authored by the user,
holding what a vendor tool emitted.**

## What the user authors

```
src/
  talker_pkg/            # Node pkg — code
  listener_pkg/          # Node pkg — code
  demo_bringup/          # Bringup pkg — the system declaration
    package.xml
    system.toml          #   components + [image.*]
    launch/*.launch.xml  #   topology
    boards/<board>/      #   prj.conf, prj-<rmw>.conf, *.overlay, sdkconfig.defaults
```

Three authored things: **node code, the launch tree, the per-board overlay.** No
entry packages, no root `CMakeLists.txt`, no root `[workspace] members`.

For `examples/workspaces/rust` that is 15 entry packages plus one 19-member root
manifest — 16 files — becoming derived.

## Error handling

Three classes, three behaviours:

* **Missing prerequisite** — fails in stage 3 with the exact `nros setup` line,
  never mid-compile.
* **Declaration error** — a dependency cycle, an unknown image, an image naming
  a board with no overlay — fails in stages 1–2 naming the file and package,
  before anything is generated.
* **Compile error** — the native tool's, reaching the terminal unmodified,
  because stage 5 is an `exec`.

## Consequences

**The builder owns `build/`.** RFC-0063 moves the resolved SystemModel there and
leaves the layout open; this RFC answers it — `build/` is a builder output tree,
so the model lands in it for the same reason object files do.

**`generated/` and `metadata/` follow.** Already gitignored-in-source
(phase-330 W3.a); once a builder owns `build/`, leaving derived msg crates under
`src/` has no defence. Sequencing matters: the msg-crate redirects in each leaf's
`.cargo/config.toml` are RELATIVE paths, and issue 0378 is the live reminder
that a wrong redirect resolves to a stranger's crate on crates.io.

**Fixture rows become invocations.** `examples/fixtures.toml` declares itself the
SSoT for per-fixture build options; a builder taking `(image, board)` is exactly
what a row already describes, so the row becomes an invocation rather than a
description of one.

**Two duplicate-declaration hazards must be resolved, not inherited.**
`freertos_entry/Cargo.toml` carries `[package.metadata.nros.deploy.freertos]`
with the same `rmw`/`domain_id`/`locator` facts as the bringup's block, with no
stated precedence; and the machine axis is spelled both as `nodes = [...]` and
as a launch argument. The builder must resolve each in one documented order.

## Validation cases

**Issue 0798** — `examples/workspaces/c`'s root routes `s32z270-freertos` to an
entry hardcoding `mps2-an385-freertos`, so all three arms of `_nra_board_active`
are false and the image links without its platform glue or locator. It is
latent only because the sole s32z270 fixture row targets the C++ workspace. A
generated entry cannot disagree with the board it was generated for, so this
class ceases to exist — making 0798 the sharpest acceptance test for D4.

**Phase-331** folded 18 themed workspaces into four, moving node packages
between them. Every move edited a hand-maintained `SUBDIRS` list or `[workspace]
members`. If a tree-walking builder would have made that fold `git mv` plus a
bringup edit, the design holds.

## Users this must serve

Three personas, walked end to end. Each found something the decisions above did
not cover.

### Newcomer — clones, builds, runs, reads

The six-command ritual becomes one, and there is no root manifest to understand
before anything compiles. That is the whole win and it is real.

**The loss is pedagogical, not technical.** Today a newcomer opens
`src/linux_entry/src/main.rs`, sees one line — `nros::main!(launch =
"demo_bringup:system.launch.xml")` — and has the model. Under D4 that file is in
`build/<coord>/` instead. Mitigation is documentation, not design: the generated
entry is a readable file and the book should point at it by path.

**One tested contract changes meaning and must say so.** RFC-0026 makes each
example a standalone copy-out template with "its own `Cargo.toml` +
`.cargo/config.toml` + `CMakeLists.txt`, no workspace walk-up", and the contract
is CI-checked (`just zephyr check-copy-out`). Under D4 a copied-out **workspace**
has neither a root manifest nor entry packages, so `cargo build -p linux_entry`
stops resolving and `nros build` becomes required. **Single-package leaves are
unaffected** — they keep their own root per D3, and still build with plain
cargo/cmake. RFC-0065 amends RFC-0026 to state that split explicitly, because a
CI-checked contract must not quietly change what it promises.

### Production — reproducible, auditable, offline

**Generated output must be deterministic, and nothing above said so.** A
reproducible build needs bit-identical output across machines, and generated
files depending on host state is the classic breaker — timestamps, absolute
paths, unstable ordering. The generated root and entry must carry none of them.
There is in-tree precedent for the discipline: issue 0320 made model paths
content-addressed and added `check-no-absolute-model-paths`, and the same gate
shape applies here.

**`dist/manifest.toml` is the natural SBOM anchor.** Current guidance is that
the authoritative SBOM should be immutable and linked to the exact artifact
shipped, and generated from the final artifact rather than from a manifest
alone. Ours should therefore carry the generator version and input hashes
alongside the artifact list D8 already requires.

**Offline is not yet stated as a guarantee.** D2 gives verify-only behaviour on
a non-TTY, which covers CI *by inference from how the build was invoked*. A
production build wants a property it can state — see Open questions.

### Safety-critical — everything in the safety argument under configuration control

ISO 26262 and IEC 61508 treat a code generator the way they treat a compiler:
tool qualification "applies to compilers and code generators as much as to
modelling, test and analysis tools", and "each new version of an off-line
support tool shall be qualified".

The conclusion this persona forced was **not** a new mode — see the rejected
"vendored" note under D5. `nros materialize` already places the entry package
under version control, and the derivation it appears to freeze is in fact still
live. What the persona did buy is the **shape stamp** in D5: without it, a
materialised entry drifts from the generator silently, which is exactly the
thing a safety argument cannot tolerate.

Note also that this repository's `examples/workspaces/safety/` is about **E2E
message integrity** (a CRC on `/chatter`), not certification. The
safety-critical persona here is the downstream consumer — the autoware safety
island work — not that workspace.

## Migration simulation

Walked the nine in-tree workspaces plus two downstream projects — **`autoware-safety-island`**
(branch `nano-ros`) and **`nano-ros-rt-eval`** — against D1–D14 before committing
to the design. Ten findings; F1 corrected a decision, and the rest are
requirements the waves must carry.

| # | finding | where it bites |
| --- | --- | --- |
| **F1** | `CONF_FILE` suppresses `boards/` + `socs/` auto-discovery; overlays must go through `EXTRA_CONF_FILE` | D10 — **corrected above** |
| **F2** | Zephyr's `prj_<buildtype>.conf` → `CONF_FILE_BUILD_TYPE` is already a variant axis | D10 — map onto it, don't invent one |
| **F3** | conf fragments are per-image, not per-board | D10 — **corrected above** |
| **F4** | a cargo member with **no `package.xml`** is invisible to the walk | D1 stage 1 |
| **F5** | a real root carries a preamble (`find_package(Eigen3)`) and **conditional** packages | D3 |
| **F6** | a project may own its `main` permanently, plus `.ld` fragments and `.S` | D5, D12 — **evidence moved upstream, see below** |
| **F7** | a workspace may declare **several bringups** | D1, D6 |
| **F8** | a bringup may have **variant system configs** | D6 |
| **F9** | a vendored nano-ros checkout inside the workspace needs `.nros-ignore` honoured | D1 stage 1 |
| **F10** | building **N images at once** is routine | D1 |

**F4 — packages without `package.xml`.** `nano-ros-rt-eval/src/island_clock/`
is `Cargo.toml` + `src/` and nothing else: a plain helper crate, not a ROS
package. D1 stage 1 walks `package.xml`, so a synthesized `[workspace] members`
would drop it and the build would fail on an unresolved path dependency. **The
cargo root must union the `package.xml` walk with the cargo members it can
already see**, rather than deriving membership from the walk alone.

**F5 — the generated root is not the whole root.** ASI's workspace root calls
`find_package(Eigen3 REQUIRED)` and adds `src/s32z2_board_glue` only when the
NXP SDK is provisioned ("the pkg's own CMakeLists gates and reports"). Neither
is derivable. The generated root therefore needs a **user preamble hook** and
must treat a package's own self-gating as normal — a package that excludes
itself is not an error.

**F6 — `materialize` is a steady state, not an escape.** When observed (ASI
`1b71a84`), `actuation_module/freertos_s32z2/` carried `freertos_main.cpp`,
`board_init.c`, `lwip_bringup.c`, `newlib_stubs.c`, `operator_new.cpp`,
`cp15_arm.S` and four `.ld` fragments. Two consequences follow: D5's shape stamp
must WARN rather than error, because such a project carries a materialised entry
forever by design; and **D12 covers libraries but not linker fragments**, so
`nano_ros_support_library` needs a `LINKER_FRAGMENTS` seam.

> **Evidence moved, 2026-08-26.** By ASI `3ad3cdb` that directory is **gone** —
> the lane was restructured upstream and the hand-written entry with it. So "a
> downstream will own its entry forever" is no longer supported by the example
> that produced it, and this finding is weaker than first recorded.
>
> What survives argues the same way: ASI keeps `prj_actuation.conf`,
> `tracing.conf`, `tracing_stats.conf` and `nano_ros_overlay.conf` — F3's
> concern-named, per-image conf sets, unchanged. And both design consequences
> are independently justified and cheap: a stamp that warns costs nothing if
> nobody needs it, and linker fragments are needed by any vendor BSP, not only
> by ASI. Neither should be revisited on this news; both should stop citing a
> file list that no longer exists.

**F7/F8 — bringups are plural, and have variants.** `nano-ros-rt-eval` declares
`demo_bringup` **and** `load_bringup`, each with its own `system.toml`; and
`demo_bringup/ablation/{baseline,no_contract,prio_inverted}.toml` are whole
alternate system configs selected per experiment. So `[system] default_images`
cannot live in "the" `system.toml` — there may be several — and D6 needs a slot
for a variant config. This is the same shape as F3 one level up: **the image,
not the bringup and not the board, is where a variant is named.**

> **Amended 2026-09-29 (issue 1582).** Two bringups may DECLARE one image id —
> `bringup:id` qualifies which to build — but they may not both GENERATE it.
> The generated entry (`build/<platform>-<rmw>/<id>_entry/`, which on the west
> road is the Zephyr application itself), its selection facade and its cmake
> target are keyed on the id, not the bringup, so the second build overwrote
> the first: `realtime-rust`'s authored-sched-task and derived-sched-task Zephyr images
> both carried whichever `lib.rs` was written last. `nros build` refuses the
> pair before generating anything (`cmd::build::generated_outputs`, per road;
> a hand-written application claims nothing), and
> `check-generated-output-collisions` holds the in-tree workspaces and the
> west leaves to it. Keying the path on the bringup instead was rejected: it
> moves every user-facing generated path (the book's
> `build/posix-zenoh/linux_entry/target/…`) for a case one distinct id solves.

**F10 confirms D1's default.** `just build` in `nano-ros-rt-eval` is `cargo
build -p linux_entry -p peer_entry`, and its root manifest warns that a bare
workspace-wide build "would try [the cross-target member] for the host and
fail". Both halves of D1 — name your images, and do not build everything by
accident — are answering a problem that project already has.

## Related work

Surveyed 2026-08-25. Each row changed or confirmed a decision; none is cited
decoratively.

| system | what it does | effect here |
| --- | --- | --- |
| **PlatformIO** | `[env]` base + `[env:NAME]` sections + `default_envs`; `pio run` builds all when none named | shape of D6/D5.1/D1. Adopted the base section and `default_images`; **rejected** build-all-by-default (eight images over three cross toolchains is too expensive an accident) |
| **Expo** (prebuild / CNG) | shipped `eject`, found it a one-way door, replaced it with always-generate + config plugins; `eject` is now "historical vocabulary" | **reversed D5.** Declarative escapes first; materialising is last resort and marked one-way |
| **micro-ROS** | `create_firmware_ws.sh [RTOS] [Platform]`, per-pair config dirs, `configure_firmware.sh` pre-build step | confirms D9's pairing and the generate-then-handoff shape; differs by making one workspace per target |
| **Yocto** multiconfig | many MACHINEs from one tree; "separate TMPDIR for the different multiconfigs is strongly recommended" | confirms D8's per-coordinate build tree, and that one-tree-many-boards is a solved shape |
| **Buildroot** | one defconfig per board; `BR2_EXTERNAL` limited to one at a time | the pole we are not choosing. Efficient "when the product definition is stable"; nano-ros systems span boards |
| **ESP-IDF** | `flasher_args.json` + `flash_project_args`; `SDKCONFIG_DEFAULTS` list | precedent for D8's manifest, including its failure mode (manifest fell behind artifacts under secure boot v2) and D10's knob |
| **Zephyr** sysbuild | `sysbuild.conf` with `SB_CONFIG_BOOTLOADER_MCUBOOT=y` | the bootloader declaration is Zephyr's own file, so D8 adds no key of ours |
| **ESP-IDF** components | `idf_component_register(SRCS … WHOLE_ARCHIVE)` — force-linking is a declared keyword, not an author-written flag | shape of D12 |
| **CMake ≥ 3.24** | `$<LINK_LIBRARY:WHOLE_ARCHIVE,…>`; docs prefer it "instead of manual implementations" | D12's future implementation. Out of reach at our 3.22 floor, which is why the keyword must own the spelling |
| **NXP RTD / EB tresos** | `.xdm` config → generated MCAL C, produced *before* the build, across GCC/IAR/DIAB/GHS | D12's "vendor tool output is committed, never invoked by us"; same shape as MCUXpresso in D11 |
| **ISO 26262 / IEC 61508** | tool qualification "applies to compilers and code generators"; "each new version … shall be qualified" | motivated the rejected third D5 mode, and kept the shape stamp that replaced it |
| **Arduino CLI** | FQBN `VENDOR:ARCHITECTURE:BOARD_ID[:MENU_ID=OPTION_ID]` | a board id can carry **options**, which D9's opaque key cannot. Not adopted — no in-tree board needs it yet, and it is additive later |

## Fit against real frameworks

Checked 2026-08-25 against upstream documentation rather than against our own
ports, because our ports are the thing under test.

**Fits.** Every framework we target already has a first-class knob for "config
lives outside the source tree" — Zephyr's `APPLICATION_CONFIG_DIR`, ESP-IDF's
`SDKCONFIG_DEFAULTS` list, NuttX's `CONFIG_APPS_DIR`. So D10 uses upstream
features, not workarounds, and the single-bringup design does not fight the
per-framework principle.

**Precedent.** micro-ROS keys on `[RTOS] [Platform]` and configures firmware in
a pre-build step before handing off — the same pairing and the same
generate-then-handoff shape. It differs in creating **one firmware workspace per
target**, where this RFC keeps one workspace spanning targets. That is the
harder road, taken deliberately: a nano-ros system spans boards (the multi-host
case), and per-target workspaces cannot express it.

**Does not fit, and is answered above.** Zephyr sysbuild makes the product a set
(D8). Vendor-generated board init is per-(board, application) source, not config
(D11).

**Unresolved.** Nothing found yet contradicts D1–D11, but only three frameworks
were checked in depth. ThreadX and the FreeRTOS vendor distributions
(MCUXpresso, STM32Cube) were checked only for their board-init shape.

## Open questions

**None.** Every question the drafts raised is now either a decision or a
finding. This section is kept as the record of how each was closed, because two
of them were closed by correcting a mistake rather than by choosing.

### Closed

- ~~What `panic` accepts~~ — it is the **existing** RFC-0077 policy enum
  (`platform` / `halt` / `own`), forwarded rather than redefined. See D5.
- ~~Deprecation window for `[deploy.*]` → `[image.*]`~~ — phase-222 already
  ran this migration and its pattern is reused verbatim: a `--help` suffix
  naming the replacement and the removal version, a one-line stderr warning on
  every invocation that still delegates, `NROS_SUPPRESS_DEPRECATION=1` for CI
  lanes, `nros doctor` flagging it in config files, integration tests covering
  all three surfaces, and deletion at the next minor version — **a version
  boundary, not a time period**.
- ~~How `nros materialize` names what it writes~~ — D6 made the **image** the
  named unit, so `nros materialize robot1` writes `src/robot1_entry/`. The
  question presupposed a launch-file-derived name, which D6 superseded.
- ~~Does `APPLICATION_CONFIG_DIR` reach `sysbuild.conf`~~ — yes; read from
  Zephyr v3.7.0's `sysbuild_kconfig.cmake`. See D8.
- ~~Whether the repo's nine workspace roots migrate~~ — yes, as a third wave
  after the feature is complete, and the old paths are then retired. **D13**.
- ~~Whether `--offline` becomes a flag~~ — yes, as a deliberately scoped
  guarantee, and its value is converting silent fallbacks into loud failures.
  **D14**.
- ~~Whether an `install/` tree exists~~ — no; `dist/<image>/` holding a set plus
  a manifest. **D8**.
- ~~How the per-package build is driven~~ — by the board, not the language mix.
  **D3**.
- ~~Where the target is declared~~ — `[image.<id>]` in the bringup's
  `system.toml`, which already carried the triple. **D6**.
- ~~Incremental behaviour~~ — one build tree per coordinate, never per package.
  **D8**.

## Non-goals

Per-package shared libraries, an `install/` tree to source, or runtime
composition of independently built packages — colcon's model, explicitly not
nano-ros's. `nros test` and `nros flash`: rejected by RFC-0024 §9 and still
rejected here, because neither has a derivation to perform.

## Changelog

- **2026-11-20** — A generated CMake root adds only its bringup's closure
  (issue 2754, [phase-583 W0](../roadmap/archived/phase-583-owned-entry-executables.md)).
  That is the bringup package, the packages its configure's images reach (launch
  nodes, owned entries, `[[component]]` rows) and their workspace `<depend>`s,
  transitively. It used to add every workspace package except framework entries
  and other boards' entries, so another bringup's package was configured too, and
  could fail this build. A kept package that uses a left-out one without
  declaring it is refused with the `<depend>` to add.

- **2026-11-14** — D3 rewritten as one current table (phase-555 W3): the cmake
  road covers every board, bare metal included (RFC-0130), west applications are
  generated per image (RFC-0085 D4), and the copy-out ruling is stated once (plain
  `cmake` for a C/C++ package; no plain-`cargo` promise for Rust). Status Draft →
  Stable: phase-383 is archived complete and every open question is closed. The
  layers the rewrite replaced (the first condensed, the `idf.py` amendment in full):

  > **D3 as of 2026-11-13.** *Correction, 2026-08-26 (phase-383 W3.a): the
  > CARGO root cannot live under `build/`.* Cargo rejects a generated
  > `[workspace]` root there (a package belongs to one workspace, found by walking
  > up, and members must sit below the root), so the cargo root was
  > `<ws>/Cargo.toml`, never overwritten when hand-written, with stage 5 run from
  > the workspace root. *Superseded, 2026-09-10 (RFC-0098 D1/D9): there is no
  > cargo workspace root at all.* With no `[workspace]` manifest anywhere, the
  > entry under `build/<coord>/` is its own root and reaches `src/*` as path
  > dependencies (measured: adding a root `[workspace]` made cargo fail with
  > `current package believes it's in a workspace when it's not`). *The rule that
  > covered every exception:* stage 4 emits a root only where a root would
  > otherwise be hand-written; a west application kept its own files (Kconfig
  > overlays), and a copy-out example kept its root because it must build with
  > plain cargo/cmake and no `nros`. *Note (2026-11 review):* both exceptions had
  > moved, west applications to per-image generation (RFC-0085 D4) and the plain
  > `cargo build --manifest-path <leaf>` flow to retirement (RFC-0121 D6).

  > **Amendment, 2026-09-28: `idf.py` is not a road, and choosing can FAIL.**
  >
  > `Driver::IdfPy` is deleted. The esp32 row above used to name it, and it has been
  > unreachable-in-practice and unbuildable-in-principle since phase-468 W2 retired
  > the ESP-IDF port. Several things are decided at once, so each is separated
  > below.
  >
  > *What it was reachable through.* Not nothing — that is the part worth being
  > precise about, because "dead code" would be the wrong reason. `driver_for_board`
  > answers `IdfPy` for `platform = "esp32"` whenever the image's graph crosses
  > languages, and an out-of-tree user reaches that with the board nano-ros SHIPS:
  > `nros-board-esp32-qemu` declares `names = [… "esp32", "esp32dev",
  > "esp32-c3-baremetal"]`, so adding one C or C++ node package to an esp32 image is
  > the whole recipe. In-tree nothing does it — both esp32 board descriptors are
  > `entry_kind = "board-run"` and both esp32 example leaves are pure Rust — but the
  > path was open, and a user could walk it.
  >
  > *Why walking it could not work.* Four independent reasons, each measured on
  > `main` at the time of writing:
  >
  > 1. **No project to build.** Stage 5 exec'd `idf.py build` in the BRINGUP package
  >    directory. For that to mean anything the bringup would have to BE an ESP-IDF
  >    project — `include($ENV{IDF_PATH}/tools/cmake/project.cmake)`, a `main/`
  >    component, an sdkconfig — and nothing in this RFC, the book or the board
  >    descriptor ever said so. The road had an undocumented precondition on a
  >    directory whose contents nano-ros generates.
  > 2. **Nothing to register.** phase-468 W2 deleted `integrations/nano-ros/`, the
  >    IDF component shell (`083d2c10d`). There is no `idf_component.yml`, no
  >    `idf_component_register`, no `Kconfig.projbuild` and no `partitions.csv`
  >    anywhere in the tree. Even a correctly shaped IDF project had nothing of
  >    nano-ros to pull in.
  > 3. **No carrier.** `book-internals/src/pipeline/canonical-build-path.md` gives each road the
  >    mechanism that delivers a resolved knob to the compiler. This road's cell was
  >    EMPTY, and `native_handoff` attached no environment: every pool size, QoS
  >    policy, entity fact and executor budget would have arrived at its compiled-in
  >    default. That is issue 0460's defect promoted from one lane of one road to a
  >    whole road.
  > 4. **No tool.** `nros-sdk-index.toml` has no ESP-IDF entry — `[tool.esp32-qemu]`
  >    and `[tool.espflash]` are the bare-metal esp-hal chain — and stage 3 preflight
  >    never probes for `idf.py`. So the failure a user actually got was `execvp`, at
  >    the end of a pipeline that had reported every earlier stage green.
  >
  > *Why the board that reaches it is the wrong board anyway.* `platform = "esp32"`
  > resolves to bare metal (`config/bare-metal/nros-platform.toml`), and the
  > descriptor's own `cargo_config` is `riscv32imc-unknown-none-elf`, `-Tlinkall.x`
  > and `build-std` — esp-hal, not ESP-IDF. The only esp32 board a user can name is
  > one an IDF project cannot use.
  >
  > *Why cmake is not the answer either, and why this is a REFUSAL.* `idf.py` is a
  > Python wrapper over cmake + ninja, so "can cmake do it" is the wrong question:
  > the component system, the sdkconfig generation and the partition/flash-args
  > targets all live in IDF's own `project.cmake` and belong to any cmake that
  > configures an IDF project, not to `idf.py`. What `idf.py` uniquely adds to a
  > BUILD is `set-target` — writing `sdkconfig` and selecting
  > `toolchain-<chip>.cmake` — plus the flash/monitor/menuconfig verbs and a
  > reconfigure-on-sdkconfig-change wrapper. Reproducing the build half is roughly
  > two `-D` flags. **That is not the gap.** The gap is that `Driver::CMake` *emits
  > a generated root*, and an ESP-IDF project root is a specific hand-written file;
  > letting esp32 fall through to cmake would answer with a road that is equally
  > absent, in a tool whose failure message would be about CMake rather than about
  > ESP32. So `driver_for` gained a third outcome: an esp32 image whose graph
  > crosses languages returns `Err(NoRoad)`, and `nros build` prints what is
  > missing, what does work, and issue 1525.
  >
  > *Why not west or cargo.* West is Zephyr's meta-tool, driven by a west manifest
  > and `ZEPHYR_BASE`, and knows nothing of IDF — and Zephyr-on-ESP32 already has a
  > road, `platform = "zephyr"`, which is `West` today (unsupported for a separate
  > reason, issue 1282). Cargo cannot build C components, and the esp32 arm is by
  > construction the cross-language one; the Rust-on-IDF story that *would* be
  > cargo-shaped is `esp-idf-sys`/`embuild`, a different stack from the esp-hal
  > `no_std` board this tree ships.
  >
  > *The honest argument for keeping it, and why it loses.* ESP-IDF is Espressif's
  > official build system and is very widely known; a driver for a user-owned IDF
  > project is a real capability, and the code was six lines. phase-468 W2 kept it
  > deliberately three days before this amendment, on a stated reason ("an esp32
  > image that crosses languages still hands off to `idf.py`, against a project that
  > is now necessarily the user's own"), and it kept the `IDF_TARGET` reader in
  > `nros-platform-freertos/CMakeLists.txt` on the same reasoning. **The two are not
  > the same kind of thing, and measuring them apart is what decided this.** The
  > `IDF_TARGET` reader is a PASSIVE accommodation: guarded on a symbol only IDF
  > defines, free to every other build, and correct when reached. `Driver::IdfPy` is
  > an ACTIVE routing decision — it is chosen FOR a user and it execs a program —
  > and it could not be correct when reached. They are also on different platform
  > tokens and can never meet: the FreeRTOS shim a user vendors into an IDF project
  > is `platform = "freertos"`, whose driver is `CMake`; only `platform = "esp32"`
  > reached `IdfPy`, and that token is bare metal. So W2 kept two halves of a bridge
  > that do not touch.
  >
  > The repository had already made this call once, in `library.json`, about the
  > same framework and for the same reason: *"espidf removed on the same precedent
  > (no PIO/IDF test lane). Re-add only alongside a real integration."*
  >
  > *What stays.* Passive accommodations that are correct when reached:
  > `nros-platform-freertos`'s `IDF_TARGET` branch, `nros-build-profile`'s
  > `Backend::NinjaIdf` (it profiles a ninja log an out-of-tree IDF build produced),
  > `check-just-recipe-paths`'s `idf.py → CMakeLists.txt` row (it guards a recipe
  > shape, and would be right if one were written) and D12's citation of
  > `idf_component_register` as prior art. The rule is *passive accommodation stays,
  > active routing goes* — not *delete every mention*.
  >
  > *What a user who wants ESP-IDF does.* Nothing here forbids an out-of-tree
  > integration, and `book/src/migrating/from-older-releases.md` says how the
  > shape would look. What nano-ros offers on ESP32 today is the esp-hal bare-metal
  > Rust road (`book/src/migrating/from-older-releases.md`). C or C++ on an ESP32 has no
  > in-tree path: that is issue 1525, which also states what re-adding one would
  > need — an IDF component, a knob carrier for the road, a `[tool.esp-idf]` index
  > entry, and a lane that builds it.

- **2026-11-07** — D8 amended (issue 2287): the cmake coordinate names the
  bringup, so each bringup has its own build dir and runtime.
- **2026-11-05** — D5 names the owned entry's adapter crate,
  `<entry>_nros_derived` (RFC-0071 D13, phase-531 W5). A generated entry
  states its features itself; a materialised one keeps the adapter, so its
  derivation stays live as D5 says. Nothing else in D5 changes.
- **2026-10-24** — D5 amended (issue 1511): `[image.<id>] before_boot`, a
  pre-boot step declared on the image and forwarded to `nros::main!`. It is
  Rust only; the C/C++ roads, RTIC and Embassy refuse it. Materialising stays
  the last resort, for customisation that replaces the macro.
- **2026-10-11** — D1 amended (phase-485 W3): stage 5 waits on the native
  command with inherited stdio instead of `exec`ing it, so `nros build` can
  record `nros-sdk.lock` after the build (RFC-0104 D4). Diagnostics and the
  exit status are unchanged.
- **2026-09-28** — **D3 amended: `Driver::IdfPy` is deleted and the driver
  choice gained a third outcome.** There are three roads, not four. An esp32
  image whose package graph crosses languages now REFUSES rather than exec'ing
  `idf.py` against a project that could not exist, or falling through to a cmake
  road that is equally absent; the refusal names issue 1525. The evidence, the
  keep argument and the rule that decided it (*passive accommodation stays,
  active routing goes*) are in D3. D4's ESP-IDF entry row is struck for the same
  reason.

- **2026-09-11** — phase-445 W5 (RFC-0098 amendment). D4/D13: every
  hand-written CARGO workspace entry is gone (`examples/workspaces/rust`'s
  `esp32_entry` was the last; its `esp-hal` dependency is the esp32
  descriptor's `[board.entry] crate_root_deps`, its locator the image's), and
  the C/C++ templates' `robot_entry` packages with them. What stays
  hand-written is D5's hold-out, the west applications (issue 1288), whose
  deployment is now read from the claiming image too
  (`leaf_system::for_entry`). D1: a workspace with NO bringup is built package
  by package — colcon's shape — instead of being refused for declaring no
  `[image.*]`.

- **2026-08-02** — created as Draft; problem statement + the "front of colcon,
  not the back" framing; four open questions.
- **2026-08-26 (f)** — **D3 corrected while implementing it** (phase-383 W3.a):
  the cargo root cannot live under `build/`. Cargo resolves a package's
  workspace by walking UP and requires members to sit BELOW the root, so the
  cargo root is `<ws>/Cargo.toml` while the cmake root stays under `build/`.
  Consequences recorded in D3: an existing `[workspace]` root is used and never
  overwritten (so D13's migration is a deletion), and stage 5 runs from the
  workspace root so `.cargo/config.toml` is still found.
- **2026-08-26 (e)** — **D6 corrected on first contact with the code**: the
  `[deploy.*]` → `[image.*]` move is a SPLIT, not a rename. `[deploy.*]` is an
  upstream `deny_unknown_fields` type (ros-launch-manifest v0.1.11) whose own
  placement resolver already filters `kind="embedded"` out and calls the merge
  "a conflated axis", and whose docs rule build/site config out of its
  vocabulary. All three cardinality cells are populated in one `system.toml`, so
  the concepts are N:M. `[image.*]` is therefore a new nano-ros-owned table with
  no upstream dependency, and the deprecation covers only the build FIELDS, not
  the table.
- **2026-08-26 (d)** — migration simulation against the nine in-tree
  workspaces and two downstream projects (`autoware-safety-island`,
  `nano-ros-rt-eval`). **D10 corrected**: `CONF_FILE` suppresses `boards/` and
  `socs/` auto-discovery, so overlays must go through `EXTRA_CONF_FILE` — both
  projects had already hit this, and our own zephyr entries suppress it today.
  Records nine further findings (F2–F10) as wave requirements: Zephyr's
  `prj_<buildtype>.conf` variant axis, per-image rather than per-board conf
  sets, cargo members without `package.xml`, root preambles and self-gating
  packages, permanently-materialised entries with linker fragments, plural
  bringups with variant configs, and N-image builds.
- **2026-08-26 (c)** — last two open questions become decisions. **D13**:
  migration is a third wave — builder first, then all nine repository
  workspaces, then the hand-written paths are RETIRED rather than kept as a
  second supported shape. **D14**: `--offline` is a deliberately scoped
  guarantee covering stages 1–4 plus the native tool's own offline spelling,
  after finding that Corrosion's `FetchContent` fallback fires inside stage 5
  and turns a missing store prefix into a silent git clone.
- **2026-08-26 (b)** — open-question audit. Closed three from evidence already
  in the tree: `panic` is the **existing** RFC-0077 policy enum and D5's
  `"semihosting"` example was a category error (corrected); the deprecation
  window reuses phase-222's shipped pattern, keyed to a version boundary; and
  materialize naming was already answered by D6 making the image the named unit.
  Narrowed the offline question against `nros setup --check` and issue 0676's
  `--offline`-vs-`--frozen` ruling. One scope call left open.
- **2026-08-26** — persona pass (newcomer / production / safety-critical).
  **Third D5 mode proposed and rejected**: materialising already puts the entry
  package under version control, and `nros::main!` derives at EXPANSION time, so
  the derivation is not frozen — only the shell is. Replaced by a **shape
  stamp** so that drift warns instead of passing silently (issue 0798's class).
  Adds **D12** — third-party code enters through a package, and force-linking is
  a declared keyword rather than a user-written `-Wl,--whole-archive`, because
  that construct has no rebuild edge (issue 0475) and our 3.22 CMake floor rules
  out the portable genex. Amends RFC-0026 for copied-out workspaces; records the
  determinism requirement production needs; adds the offline question.
- **2026-08-25 (d)** — closed the sysbuild open question by reading Zephyr
  v3.7.0's `sysbuild_kconfig.cmake` rather than its docs: `sysbuild.conf` IS
  resolved through `APPLICATION_CONFIG_DIR`, sysbuild caches that variable so
  one setting reaches the images too, and presence-based opt-in is Zephyr's own
  model. D10's sysbuild half is now evidence, not assumption.
- **2026-08-25 (c)** — related-work pass; two decisions reconsidered. **D5
  reversed**: Expo shipped `eject`, found it a one-way door, and replaced it
  with always-generate + declarative plugins, so known escapes (`panic`,
  `profile`) become image keys and `nros materialize` is the marked-one-way last
  resort. **D1 refined**: `[system] default_images` after PlatformIO's
  `default_envs`, but list-and-fail rather than its build-everything default.
  Adds D5.1 (`[image]` base section). Answers the sysbuild-declaration question
  from Zephyr's own `sysbuild.conf`, and the manifest question from ESP-IDF's
  `flasher_args.json` — including a completeness gate, since that manifest is on
  record falling behind its artifacts. New *Related work* table.
- **2026-08-25 (b)** — framework-fit research pass. `dist/` becomes a SET plus a
  manifest (D8) because Zephyr sysbuild's standard case is app + MCUboot with
  shared key and partition table; "one unified image" retired from the framing.
  Adds D9 (board = (machine, platform), registry-resolved, one surface
  vocabulary), D10 (overlays reach a framework through its own
  external-config knob; a path whitelist is rejected), D11 (a custom board is a
  board crate — vendor tools generate board SOURCE, which is RFC-0012's
  territory). New *Fit against real frameworks* section.
- **2026-08-25** — rewritten with the decisions D1–D8. Adds the RFC-0024 §2.4
  reconciliation (exec, not wrap), the colcon-reuse rejection with the RFC-0070
  measurement, the entry×board pairing and entry synthesis (D4/D5), the
  `[deploy.*]` → `[image.*]` rename (D6), `dist/` over `install/` (D8). Closes
  the original open questions on driver, `install/`, incremental layout and
  target declaration. Files issue 0798 as the validation case.
