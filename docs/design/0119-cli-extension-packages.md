---
rfc: 0119
title: "CLI extension packages: `runner` and `command` provider kinds, built for the host like any workspace package, with nano-ros's own runners and commands following the same convention"
status: Draft
area: build-toolchain-codegen
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-527, phase-528, phase-529, phase-533]
amends: [0040, 0087, 0097]
supersedes: []
superseded-by: null
---

# RFC-0119 — CLI extension packages

**Status:** Draft (2026-11-01). Written from the maintainer discussion of
2026-11-01 on how a user adds support for a new board, a new emulator or a new
flasher, and how the result is distributed. Siblings:
[RFC-0117](0117-cli-command-tiers.md) (the command tree) and
[RFC-0118](0118-target-execution-model.md) (what a runner is asked to do).
Implemented by [phase-527](../roadmap/archived/phase-527-cli-extension-packages.md)
(the kinds, the build role, dispatch, the first command packages), with the
first-party runners in [phase-528](../roadmap/archived/phase-528-run-on-host-and-emulator.md)
and [phase-529](../roadmap/archived/phase-529-flash-monitor-bench.md).

## Summary

RFC-0087's provider kinds gain two members: `runner` (drives a launcher,
flasher or console for RFC-0118's verbs) and `command` (adds a verb to
`nros`). A package that provides one is an ordinary package. It has a
`package.xml` announcement and a small descriptor, lives in a workspace or on
the package search path, and is built by `nros build` with everything else.
The difference is that it is built for the host, which follows from its kind.
nros invokes it as an executable through a small versioned contract.
**nano-ros's own runners and commands are packages of exactly this shape**,
under `packages/runners/` and beside the domain they serve. They ship prebuilt
in the toolchain release, and nros has no built-in runner and no in-process
shortcut a user's package lacks.

## Problem

### Adding support means editing nros

A new board is already a package (`nros board new --out-of-tree`, RFC-0064
R5 D1). A new way of running one is not. QEMU invocation lives in
`nros-qemu-ladder` and the descriptor's `runner` string, the FVP is a special
case in `build_next.rs`, the ESP32 launcher lives in `nros-tests`, and a
Renode twin (phase-524) has nowhere to go but another special case.
A user with a vendor flasher can only fork the tree.

### First-party code would be privileged

If our runners were compiled into `nros`, they would differ from a user's in
discovery, in build, in what they may call and in how they are tested. Every
gap between the two is a place where a user's runner fails and ours does not,
found by the user. The maintainers' rule for this RFC: **our runners and
commands follow the same convention users do.**

### Prior art

- **ROS 2:** `ros2 bag` is not part of ros2cli. The `ros2bag` package
  registers a `ros2cli.command` entry point and is built by colcon with the
  rest of the workspace. The verb appears once the workspace is built. A
  package adds CLI capability by being built.
- **Zephyr modules and west:** a module's `zephyr/module.yml` can list
  runner files (`runners: [{file: scripts/my_runner.py}]`). Each listed file
  is imported when `west flash` or `west debug` runs, and its
  `ZephyrBinaryRunner` subclasses become runners. New `west` verbs are
  declared elsewhere: a project entry in the west manifest names a
  `west-commands:` file (`west-commands.yml` by convention). Either way the
  code arrives with `west update` like any other project. (Checked in
  phase-527 W1 against Zephyr's `scripts/schemas/module-schema.yaml`, which
  has a `runners` key and no `west-commands` key, and against west's
  extension-commands documentation. The first draft of this paragraph put
  both keys in `module.yml`.)
- **cargo and git:** an executable named `cargo-foo` or `git-foo` on `PATH`
  becomes a subcommand. This is cheap, but discovery is `PATH`, so which
  binary runs depends on the shell.
- **colcon:** extensions are Python entry points installed by pip, outside
  the workspace.

## Design

### D1 — Two new kinds

```xml
<!-- packages/runners/nros_runner_qemu/package.xml -->
<export>
  <build_type>nros_cargo</build_type>
  <nano_ros_provides kind="runner" name="qemu"/>
</export>
```

```xml
<!-- packages/rmw/zenoh/nros_zenoh_tools/package.xml -->
<export>
  <build_type>nros_cargo</build_type>
  <nano_ros_provides kind="command" name="router"/>
</export>
```

This amends RFC-0087 D3's kind list: `rmw`, `board`, `platform`, `serdes`,
`runner`, `command`. The tags, the parser and the comment-stripping rules are
unchanged, so the new kinds cost no new parser.

`nros_cmake` is allowed as the build type too. A runner written in C++ or
wrapping a vendor C library builds through the CMake road.

### D2 — Descriptors

Per RFC-0087 D4, a descriptor holds only what cannot be derived.

```toml
# nros-runner.toml
protocol = 1
verbs    = ["run", "console"]     # any of run, flash, console
needs    = ["elf", "nic"]         # plan placeholders it consumes (RFC-0118 D5)
bin      = "nros-runner-qemu"     # default: the package's single bin target
```

```toml
# nros-command.toml
protocol = 1
summary  = "Print or deploy the zenoh router configuration for a bringup"
tier     = "user"                 # user | dev  (dev places it under `nros dev`)
bin      = "nros-zenoh-tools"
```

The verb name is the announced `name`. The cargo feature, crate and C token
derivations of RFC-0087 D4 do not apply to these kinds, because nothing links
against them.

### D3 — The build role follows from the kind

A `runner` or `command` package is a **host tool**. `nros build` compiles it
for the host triple into `<ws>/build/nros/host/<package>/`, whatever board the
images in the same workspace target. Nothing in the descriptor says so.

All the kinds one package announces must agree on host or target. A board
vendor ships a board package and a runner package, two packages in one
repository, as ROS repositories hold several packages. `check-provider-announcements`
refuses a package that mixes them.

Build order uses ordinary dependency edges:

- An image depends on the package providing the runner its plan resolves to
  (RFC-0118 D3), so `nros build --packages-up-to <bringup>` builds the runner.
- `nros run` builds the image if stale (RFC-0116 D7), and that build covers
  the runner package.
- A command package builds with the workspace like any other package.
  `nros <verb>` with an unbuilt command package refuses and names
  `nros build --packages-select <package>`.

How the build does it (phase-527 W2):

- A cargo host tool builds with `--release --target <host triple>` and
  `--target-dir <ws>/build/nros/host/<package>/target`, so a `[build] target`
  in a `.cargo/config.toml` above it cannot make it a cross build. A CMake
  host tool configures its own `CMakeLists.txt` into
  `<ws>/build/nros/host/<package>/cmake`.
- The place is fixed: `--build-base` does not move it, because dispatch and
  `nros run` find the executable there from the workspace alone.
- The image edge is resolved on the provider search path (RFC-0087 D6). Only
  a runner whose winning provider is a package of this workspace adds an
  edge; one provided from the nano-ros root or a released toolchain is
  already built. A dependency on a host tool is exempt from the selection's
  closure check, since leaving one out cannot break the image's root.
- That resolution is a resolution in D4's sense: a workspace runner that
  replaces one of ours without a `[workspace.overrides]` entry (or
  `--allow-overriding`) refuses the build, and a declared one gains its edge.
- With no selection, every host tool in the workspace builds. A selection
  that keeps only host tools builds no image.

### D4 — Where packages come from, and which one wins

Discovery is RFC-0087 D1 and D6, unchanged: a directory with a `package.xml`,
searched over the ordered roots. The roots are, earliest first, the nano-ros
root (a checkout or a released toolchain), the workspace,
`[workspace] package_paths`, then `NROS_PACKAGE_PATH`. They form three tiers,
and colcon's rules decide each boundary:

- **The nano-ros root is the underlay.** A package above it that announces
  the same kind and name overlays it, as a colcon overlay does its underlay.
- **The workspace and its `package_paths` entries are source roots**, peers
  in the way colcon's base paths are. The same `(kind, name)` provided in two
  of them (the workspace and an entry, or two entries) is **refused, for
  every kind**: colcon refuses duplicate package names among its base paths,
  and a workspace that builds one package per name has no order to appeal
  to. A declaration (rule 1) settles it by picking the pinned package,
  wherever it sits; `--allow-overriding <name>` settles it for one invocation
  by letting the later root win. The error names both paths and prints the
  line to add.
- **`NROS_PACKAGE_PATH` is the overlay**, above everything: the explicit
  escape hatch. It may shadow any root, and says so with a warning unless
  declared; a `runner` or `command` it provides still needs a declaration
  (rule 2).

**`--base-paths` names the source roots, and only those.** It is colcon's
flag with colcon's meaning, the same on every verb that takes it (`nros
build`, `nros list`, `nros configure`, `nros dev ws providers`, and the build and
runner lookup inside `nros run`, `flash` and `monitor`; RFC-0117 D4). Its
entries replace the workspace (default `.`) and its `package_paths`, relative
to the workspace; the nano-ros underlay and `NROS_PACKAGE_PATH` stay, with the
precedence above. colcon's underlay is `AMENT_PREFIX_PATH`, which its
`--base-paths` does not touch either. One function,
`provider_scan::source_roots` (read through `nros_cli_core::cmd::ws::source_roots`),
makes the list, and build discovery and the provider search path both use
it, so they cannot disagree about where the workspace's packages are. Within
it, as in colcon:

- the roots are peers and are walked recursively; their order carries no
  precedence;
- a root repeated, or inside another, counts once;
- a package NAME in two directories is an error for build discovery,
  whether the two sit in one source root or in two, naming both paths and the
  root each came from, with the fixes (rename one, put an ignore marker —
  `COLCON_IGNORE`, `AMENT_IGNORE` or `NROS_IGNORE` — in the copy that is not
  meant to build, drop one root, or for a provider pin one under rule 1 or
  pass `--allow-overriding`), which settle it the same way they settle a
  provider duplicate. There is no quieter case for two copies in one root: a
  copy that is harmless only while nothing names it is how a stray or planted
  `package.xml` gets in, and whether a duplicate is fatal must not depend on
  how the roots happen to be split;
- a `--base-paths` entry that does not exist is an error; one that holds no
  package is a warning;
- a root outside the workspace is allowed and shown: `nros dev ws providers`
  marks it, `nros doctor` lists it, `nros run --dry-run --why` names it, and
  the provider index records each root's origin beside its path.

A repeated root is one root, and one package reached through two roots (a
`package_paths` entry inside the workspace) is one package, not a duplicate.
Between tiers the order is fixed and deterministic, and
`provider_scan::resolve_unique` implements it;
`provider_overrides::resolve_provider`, the one lookup every resolution goes
through, applies the source-root rule and the rules below on top.

*(Amended in phase-527 W2b. The first text said the opposite: our packages
won and the user's copy was shadowed. The code had always let the overlay
win, and phase-527 W2's build edge follows the code, so the RFC now does
too. Amended again in phase-527 W2c: the source roots were ordered like the
others, so a `package_paths` entry silently beat the workspace. Amended in
phase-527 W2d: `nros sync --base-paths` (now `nros configure`) replaced the whole search path,
underlay included, while `nros build --base-paths` only narrowed discovery;
both now mean the source roots.)*

An override is allowed, and it is never silent:

1. **Declared overrides.** A workspace states which package answers a
   contested name, in `nros.toml`, beside `package_paths`:

   ```toml
   [workspace.overrides]
   qemu = "src/my_qemu"   # provider name -> the package path that answers it
   ```

   The path is relative to the workspace root, and the declaration is pinned
   to it, not to the name: a different package that later announces `qemu`
   does not inherit the approval. Overrides are workspace configuration, so
   they live in the workspace's file and never in a package's: a
   `src/*/system.toml` carrying `[overrides]` is refused, naming the file and
   the move, so a vendored package cannot grant itself an override. The one
   exception is a single-package leaf with no `nros.toml`, whose root
   `system.toml` `[overrides]` is read instead, with a note on stderr that
   the table belongs in `nros.toml` (the fallback is transitional; *retired by
   [RFC-0121](0121-workspace-first-project-layout.md), recorded 2026-11-14: a
   project is a workspace and overrides live only in
   `nros.toml [workspace.overrides]`; the code goes with phase-531*); a
   workspace with a `nros.toml`
   whose root `system.toml` also carries `[overrides]` is refused, and the
   `nros.toml` table is the one to keep.
2. **An undeclared override of a `runner` or `command` is refused**, because
   those kinds run host code and flash hardware, and which package does that
   must never be decided by search order alone. It is refused when the name
   is *resolved*: by `run`/`flash` plan resolution, by command dispatch, or by
   D3's image-to-runner build edge. A scan or a listing never refuses, so a
   stray copy nobody selects never gets in the way. The message is one line
   and the fix:

   ```
   src/my_qemu announces runner `qemu`, which nros_runner_qemu (<path>) also provides.
     To use yours, add to nros.toml:   [workspace.overrides] qemu = "src/my_qemu"
     or for this run only:   --allow-overriding qemu
   ```
3. **An undeclared override of any other kind** (`rmw`, `board`, `platform`,
   `serdes`) warns once at resolution and proceeds, as colcon does.
4. **`--allow-overriding <name>…`**, colcon's spelling, approves by name for
   one invocation. It is accepted by the verbs that resolve providers: `nros
   build` today, and `run`, `flash` and `monitor` as their runner resolution
   lands (phase-528, phase-529).
5. **A declared override is quiet.** Visibility comes from asking instead:
   `nros dev ws providers` and `nros doctor` list every override (name,
   winner, the path it shadows, declared or not) and the file the
   declarations were read from, and `--dry-run --why` on
   `run`/`flash` names the runner that won and why.
6. **Protocol.** An overriding runner or command must speak a protocol
   version the package it replaces speaks (D6; versions are whole numbers, so
   each is a major version). Otherwise it is refused, naming both lists, even
   when declared.
7. **Stale declarations.** A declared entry whose path no longer
   announces that name is an error at resolution, never a silent fall back to
   the underlay. An entry that overrides nothing (no other package provides
   the name) is a warning.
8. **Commands.** D7's rule stays: a built-in or reserved verb cannot be
   provided at all. Overriding a first-party command package follows rule 2.

**Prior art: colcon.** Measured with colcon-override-check 0.0.1 on Humble:
the overlay wins at runtime (an `AMENT_PREFIX_PATH` prepend). `colcon build`
prints a WARNING and builds anyway, and only when an underlay package
run-depends on the overridden one; overriding a leaf is silent.
`--allow-overriding <pkg>` silences the warning by name only, and the
extension's source says the warning "may be promoted to an error in a future
release". `colcon list` never warns. We keep the precedence and the flag, and
close the gaps:

| colcon | nano-ros |
| --- | --- |
| warns only when an underlay package depends on the overridden one | every override is found, leaf or not |
| a warning, then the build proceeds | refused for `runner` and `command`; a warning for the other kinds |
| duplicate package names among base paths are an error | the same: a name in two source roots is refused unless declared |
| approval by name, so a later package of that name inherits it | a declaration pins a path |
| no committed record of an intended override | `nros.toml [workspace.overrides]`, reviewed with the workspace; a package cannot declare one for itself |
| `colcon list` says nothing | `nros dev ws providers` and `nros doctor` list every override and whether it was declared |
| an approval for a package that is gone is ignored | a stale entry is an error; an unused one warns |
| no interface check | an overriding runner or command must share a protocol version |

What "the nano-ros packages" means depends on how nros was installed:

| Install | The nano-ros root holds | Built by |
| --- | --- | --- |
| a checkout | `packages/runners/*`, and command packages beside their domain (`packages/rmw/zenoh/nros_zenoh_tools`) | `just setup-cli` (the runners join the CLI build) |
| a released toolchain | `<prefix>/share/nros/packages/<package>/`: `package.xml`, descriptor (with `bin` stated), `bin/` | the release job (RFC-0097), prebuilt |

A prebuilt package is still found by the same rule. Its `bin/` already
exists, so it needs no build. In a released toolchain the nano-ros root is
two directories of the underlay tier, in this order: the SDK root
(`share/nano-ros`, which holds the message, board and platform packages) and
`share/nros/packages`. `provider_scan::search_path_over` derives the second
from the first, so every caller of the one root-list function gets it, and
the tiers and their order are unchanged. The release moves each runner and
command package OUT of the SDK root when it stages it prebuilt
(`nros toolchain stage-packages`), so the underlay announces each provider
once. The descriptor states `bin`, because a prebuilt package ships no
`Cargo.toml` to derive it from; the stated value is the one the source
derives. This amends RFC-0097's release composition: the
toolchain artifact carries the first-party runner and command packages. A
user's packages in `src/` or on `package_paths` are built by `nros build`.
That is the ROS underlay-and-overlay relation, kept at source time.

Execution resolves the executable by absolute path from the package, never
from `PATH`, which is the rule issue 0285 set for `nros-launch-resolve`.

### D5 — Where our packages live

- **Runners** live in `packages/runners/`, one package per method, as their
  own cargo workspace with its own lock (as `packages/cli` is), because they
  are host tools and must not share a target directory with an image root
  (issue 0616).
- **Commands** live beside the domain they serve, as a ROS tool package sits
  beside its library: `nros_zenoh_tools` under `packages/rmw/zenoh/`,
  `nros_px4_tools` beside the XRCE backend, whose PX4 companion path it
  serves (RFC-0039 Track B).
- **The SDK crate** `nros-extension` lives in `packages/runners/`. Runners,
  commands and the core CLI depend on it. It holds:
  - the RunPlan types and their JSON form;
  - the `describe` builder;
  - the console pump and the `link` line;
  - USB VID:PID and port lookup;
  - the exit codes.

  It is published to crates.io, so an out-of-tree Rust runner uses the same
  types. A runner in another language reads and writes the JSON. *(The one carve-out from
  [RFC-0095](0095-nros-store-is-the-root.md) D13, which publishes no `nros*`
  crate; ruled 2026-11-14.)*

### D6 — The runner contract, protocol 1

```
<bin> describe
    → stdout: {"protocol": 1, "verbs": [...], "needs": [...]}

<bin> run|flash|console --plan <plan.json>
    stdout  the target's console stream, unmodified
    stderr  diagnostics; once known, one line `nros-runner: link <endpoint>`
            (for example the pty a serial console was given)
    stdin   console input, forwarded (`nros monitor --send`)
    exit    0 success · 1 the target failed · 2 the runner failed
```

nros owns everything that must behave the same for every runner:

- `--expect` and `--timeout` grading over the runner's stdout;
- router start from the reported link;
- `prepare` steps and `--no-prompt`;
- console capture to `console.log`;
- the process group, and stopping it;
- `--dry-run` and `--why`.

A runner is asked one thing: start this, or flash this, and stream what it
says. The `command` runner that executes RFC-0118 D5's templates is a
first-party runner package too, not a special case.

`protocol` is versioned from the first release. A runner states the
versions it speaks, and nros refuses a runner whose protocol it does not
speak, naming both versions.

### D7 — The command contract

- `nros <verb> <args…>` with no built-in match looks up an announced
  `command` named `<verb>` and executes its `bin` with `<args…>` unchanged.
- The environment carries `NROS_WS_ROOT`, `NROS_TOOLCHAIN` (the version) and
  `NROS_CLI` (the absolute path of the running `nros`). A command asks
  `"$NROS_CLI" dev …` for facts instead of re-deriving them.
- Exit status passes through.
- A built-in or reserved verb cannot be provided. Announcing one is a refusal
  at discovery, not a shadow.
- `tier = "dev"` places the verb under `nros dev <verb>`.
- `nros help --all` lists extension verbs with their `summary` and package.

Dispatch happens in the toolchain's `nros`, not in the launcher
(RFC-0097 D4). The launcher only selects the toolchain.

How dispatch does it (phase-527 W4):

- Only a verb clap does not know is looked up, so a built-in always wins
  and a malformed built-in invocation keeps clap's error. When no package
  announces the verb, clap's "unrecognized subcommand" stands.
- The workspace is the current directory, as for every verb that takes no
  `--workspace`, and `NROS_WS_ROOT` is its canonical path. Its packages are
  walked only when it looks like a workspace (an `nros.toml`, a
  `system.toml`, a `package.xml` or a `src/` directory); elsewhere only the
  nano-ros underlay and `NROS_PACKAGE_PATH` answer, so a mistyped verb in
  `$HOME` does not walk `$HOME`. The arguments are
  the command's, so `nros <verb>` takes no `--allow-overriding` or
  `--base-paths` of its own: the default source roots and the declared
  overrides of `nros.toml [workspace.overrides]` apply.
- The provider is resolved as every provider is (D4), and the executable is
  found by the ladder runner lookup uses: a workspace package's host build
  (D3), a released toolchain's `bin/`, a checkout's `packages/runners`
  build, a prebuilt package's `bin/`. A package of the nano-ros tree reached
  from a directory holding the whole tree (the checkout's root) is the
  checkout's build, never a workspace host build.
- When nros cannot start the command (not built, an override refused, the
  verb asked for at the wrong tier, a built-in name) it prints why and exits
  3, RFC-0118 D2's code for nros itself. Otherwise it `exec`s the command
  on Unix, so its status and signals are the process's own.
- `nros fixture` for a `tier = "dev"` command is refused naming the
  spelling that works (`nros dev fixture`), and the other way round.

### D8 — First-party packages

Runners, in the order the phases build them:

| Package | Name | Verbs | Covers | Replaces |
| --- | --- | --- | --- | --- |
| `nros_runner_native` | `native` | run | Linux/POSIX native, `threadx-linux`, `freertos-posix`, Zephyr `native_sim` | ad-hoc spawns in `nros-tests` |
| `nros_runner_qemu` | `qemu` | run, console | every QEMU board, including NuttX and ThreadX on QEMU and ESP32 on QEMU | descriptor `runner = "qemu-system-…"` strings, `nros-qemu-ladder`'s run line, `nros ws qemu-nic`, `nros_tests::qemu`'s command builder |
| `nros_runner_fvp` | `fvp` | run | Arm FVP boards | the FVP special case in `build_next.rs` |
| `nros_runner_west` | `west` | run, flash | Zephyr: `west build -t run`, `west flash` with `--runner` passed through | `west_capabilities`'s reading of `runners.yaml` |
| `nros_runner_command` | `command` | run, flash | RFC-0118 D5 command templates | — |
| `nros_runner_espflash` | `espflash` | flash, console | ESP32 hardware (esp-hal) | the ESP32 flashing path in `nros-tests` |
| `nros_runner_serial` | `serial` | console | the default console for `monitor` and `flash --monitor` | — |

A runner package is written when an in-tree board needs it, not before. The
first is `renode`, for the Nucleo-F767ZI twin phase-524 W1 kept. That board
is a Zephyr board, so its hardware flash goes through `west`, and no probe
runner (`probe-rs`, `openocd`, `picotool`/UF2, `dfu-util`) is written until a
kept board needs one. That is RFC-0087 D5's rule: a package nothing uses is a
fixture, not a proof.

The first board whose silicon is programmed through a debug probe is
`s32z270-freertos-rtd`, on an S32Z280-400EVB through the
NXP S32 Debug Probe. That probe speaks only to NXP's own S32 Debugger servers
(CCS and gta, from the user's S32 Design Studio), which neither `probe-rs` nor
`openocd` drives, so no probe runner package is written for it. The board's
`[board.flash]` is a `command` template the `command` runner executes:

| Board | Method | Template | Probe | What it does |
| --- | --- | --- | --- | --- |
| `s32z270-freertos-rtd` | `command` | `{tool:s32z-jtag-load} {elf} {probe}` | NXP S32 Debug Probe (JTAG, over its USB network link) | NXP's RAM-debug start (reset, power RTU0, attach R52_0_0), `load` into the code RAM, PC to the ELF entry, detach. Nothing is written to QSPI. |

`{tool:<name>}` in a command template resolves a script nano-ros ships under
`scripts/runners/` (GitHub #5490), so the template names no path. Measured
on an S32Z280-400EVB:
- the script loads the in-tree `s32z270-freertos` image (1.3 MB at 129
  KB/s) and starts it in ARM state; it reaches `main` and the scheduler
  (three tasks, `xSchedulerRunning` 1, read back over JTAG), and gets no tick:
  that variant's port has no tick source on the SoC, so it is link-only and
  states no flash method (GitHub #7134);
- the same script loads a downstream Thumb-entry image (2 MB), which runs.

The console half (`--monitor` over the board's FTDI USB-UART) is not yet
measured.

Commands:

| Package | Verb | Was |
| --- | --- | --- |
| `nros_zenoh_tools` | `nros router config` | `nros ws router-config` |
| `nros_px4_tools` | `nros px4 msgs` | `nros generate-px4-msgs` |

### D9 — Trust

A workspace runner or command runs when `nros run` or `nros <verb>` reaches
it. That is the same trust the user already gives the package's `build.rs` or
CMake code when they build it, so this adds no new boundary.

### D10 — Checks

- `check-provider-announcements` covers the two kinds. It refuses a host and
  target mix, a command named like a built-in verb, and a stated descriptor
  field that differs from its derived value.
- `nros dev runner check <name>` and `nros dev command check <name>` build the
  package, call `describe`, check `protocol`, and resolve a dry-run plan.

  > **Amended 2026-11-07 (user ruling, issue 2294):** the user-tier spelling
  > is `nros check <name>`, which works out the package's kind and runs the
  > runner check or the command check above (or a board's check). The `nros
  > dev` spellings stay as silent aliases. An extension's author is this
  > RFC's audience, and the dev tier is hidden from them (RFC-0117 D1). See
  > RFC-0117's
  > [Amendment 2026-11-07](0117-cli-command-tiers.md#amendment-2026-11-07--one-user-tier-check-for-a-package).
- `check-board-runner-resolves`: every in-tree board's `[board.run]` and
  `[board.flash]` resolve to a runner package that exists and states every
  placeholder the board's facts need.

## Alternatives considered

- **Executables on `PATH` (cargo, git).** This was the first proposal, and
  it was rejected. It adds a second discovery rule beside the package. Which
  binary runs depends on the shell. And a runner on `PATH` has no version
  relation to the workspace that uses it.
- **Python entry points (ros2cli, colcon).** RFC-0087 D8 rules out a Python
  plugin ABI. An executable contract allows a runner in any language.
- **Built-in runners compiled into `nros`.** That would make ours privileged
  (Problem). The maintainers chose the user convention for ours too.
- **Dynamic libraries loaded by `nros`.** A Rust ABI across separately built
  binaries is not stable, and a C ABI pushes every runner author into FFI for
  what is a process launch.
- **One package carrying a board and its runner.** A package then has two
  build roles (target and host), and the build cannot give it one target
  directory. Two packages in one repository cost nothing.

## Open questions

1. Shell completions for extension verbs: does `describe` for a command
   return its argument shape, or does `nros completions` stop at the verb
   name?
2. Windows: the contract is process-based and portable. Does `bin` need an
   `.exe` rule, or does discovery append it?
3. Does a released toolchain's prebuilt runner need its own version beside
   the toolchain's, for a user who pins a toolchain but wants a newer QEMU
   runner? This RFC says no: a runner ships with the toolchain that speaks its
   protocol.

## Changelog

- 2026-11 — created, from the maintainer discussion of 2026-11-01. Amends
  RFC-0087 D3 (two kinds) and D8 (extension through announced executables),
  and RFC-0097 (the toolchain carries the first-party extension packages).
- 2026-11 — phase-527 W1: corrected the Zephyr prior-art paragraph
  (`module.yml` carries `runners`; `west-commands` belongs to the west
  manifest). Landed D1, D2 and the D10 refusals in `check-provider-announcements`
  (A6 host/target mix, A7 built-in verb, A8 stated `bin`).
- 2026-11 — phase-527 W2: D3's build role landed in `nros build`; D3 records
  the host build's place, profile and triple, and how the image edge
  resolves.
- 2026-11 — phase-528 W3: D8's `native`, `qemu`, `fvp`, `west` (run) and
  `command` runner packages landed under `packages/runners/`, speaking D6
  protocol 1 unchanged; `qemu` takes its executable from the plan's `tools`
  (filled by nros through the QEMU ladder) and never from `PATH`, and
  implements `run` only until `nros monitor` needs `console`. D10's
  `check-board-runner-resolves` landed for `[board.run]`; its `[board.flash]`
  half waits for the hardware runners (phase-529).
- 2026-11 — phase-527 W2b: D4 rewritten. Precedence is colcon's overlay rule
  (the workspace wins), as the code always did; the first text said nano-ros
  packages won. An override is now declared and path-pinned in `system.toml`
  `[overrides]`; an undeclared `runner` or `command` override is refused at
  resolution, other kinds warn; `--allow-overriding` is a one-off approval;
  an override must share the protocol of the package it replaces; stale
  entries error and unused ones warn. Adds the colcon prior art and the
  comparison table.
- 2026-11-03 — phase-527 W2c, two maintainer decisions on D4. (1) The
  workspace and its `package_paths` entries are source roots, and the same
  provider in two of them is refused for every kind unless a declaration
  pins one or `--allow-overriding` lets the later root win; the nano-ros root
  stays the underlay and `NROS_PACKAGE_PATH` the overlay, both ordered as
  before. This is colcon's rule: duplicate package names among base paths are
  an error, and only an underlay may be overlaid. (2) Declarations move to
  `nros.toml [workspace.overrides]`, with a single-package leaf's root
  `system.toml [overrides]` as the fallback when it has no `nros.toml`;
  `src/*/system.toml` is no longer read, and an `[overrides]` there is
  refused. Overrides are workspace configuration, as colcon's flags are the
  workspace's and never a package's, so a vendored package cannot grant
  itself an override.
- 2026-11-04 — phase-527 W2d, D4: `--base-paths` follows colcon's model and
  means the same thing on every verb. It replaces the source roots (the
  workspace and `package_paths`) and nothing else; build discovery and the
  provider scan share one root-list function; a package name in two source
  roots is an error naming both (it was a silent last-wins); a missing base
  path is an error and an empty one a warning; an out-of-workspace root is
  shown in the providers listing, `nros doctor`, `--why` and the provider
  index.
- 2026-11-04 — phase-527 W2e, D4: two copies of one package name inside ONE
  source root are refused like two copies in two roots, as colcon refuses
  them. W2d had let them warn, and refused only a selection or a `<depend>`
  naming them, to keep the in-tree template's two board roots building; those
  roots are now named apart (`ament_workspace_port_freertos`,
  `ament_workspace_port_zephyr`). The error names the ignore-marker fix.
- 2026-11-04 — phase-527 W4: D7's dispatch landed. D7 records how: only an
  unknown verb is looked up, the workspace is the current directory, the
  executable ladder is shared with runner lookup, a refusal exits 3, and a
  command reached at the wrong tier is refused naming the right spelling.
- 2026-11-04 — phase-527 W6, D4: the released nano-ros root is the SDK root
  plus `share/nros/packages`, both underlay; the release moves the runner and
  command packages out of the SDK root into the prebuilt directory, and the
  shipped descriptor states `bin`.
- 2026-11-05 — phase-527 W5: D8's two command packages landed,
  `nros_zenoh_tools` (`nros router config`) and `nros_px4_tools` (`nros px4
  msgs`), each its own cargo workspace beside its domain (D5). The old
  built-ins stay as hidden verbs that run the package with their arguments
  unchanged. A checkout's host tool is found in the target directory of the
  cargo workspace it belongs to, which covers `packages/runners/` and a
  command package alike.
- 2026-11-07 — D10: the runner and command checks are reached as the
  user-tier `nros check <name>`, which dispatches on the package kind; the
  `nros dev runner|command check` spellings stay as aliases. User ruling,
  issue 2294 (RFC-0117 Amendment 2026-11-07).
