---
rfc: 0097
title: "Release composition: four version axes, and which artifact carries each"
status: Stable
area: build-toolchain-codegen
since: 2026-09
last-reviewed: 2026-11
implements-tracked-by: [phase-443, phase-447, phase-541]
amends: [0090]
supersedes: []
superseded-by: null
---

# RFC-0097 — Release composition: four version axes, and which artifact carries each

**Status:** Stable (2026-11-14, phase-555 W3: phases 443 and 541 landed it; Draft since 2026-09-10)

Home phase: [phase-443](../roadmap/archived/phase-443-release-composition.md).

Amends RFC-0090 (which anticipated this: *"a future refactor may split the 'CLI
version' from the 'runtime ABI version' […]; the call sites here would not
change"*) and builds on RFC-0095 (the store is the root) + phase-440 W7 (the
per-project pin). Supersedes nothing.

## The defect, in one ratio

Four things carry a version, and **one artifact carries all four**, so any of
them moving forces a release of the whole. Measured on `main`, 2026-09-10:

| axis | changes | over |
| --- | --- | --- |
| `packages/cli` (orchestration, provisioning, build driving) | **710** | 60 days |
| runtime crates the CLI compiles (`cli-source-dirs.txt`) | **248** | 60 days |
| `nros-sdk-index.toml` (the prereq table) | **70** | 60 days |
| **`NROS_CODEGEN_VERSION`** | **2** | **all time** |
| union that would force a CLI re-release | **893** of 5217 commits | 60 days |

> **The axis with compatibility meaning moves twice, ever. The artifact carrying
> it would move ~450 times as often.**

`NROS_CODEGEN_VERSION` is the only one of the four that can make a user's
existing generated code wrong (RFC-0090). The other three cannot: an
orchestration fix, a QEMU bump and a board-table edit are all invisible to
already-emitted code. Yet today they ship in the same artifact and under the
same version, so a user cannot take one without taking all.

`release-nros.yml` does not merely bundle them — it **asserts they are equal**,
checking the release version against `NROS_CODEGEN_VERSION` and against
`[tool.nros] version` in the index. The coupling is mechanised, which is why it
has not drifted; it is also why nothing can move alone.

## What is already decomposed, and better than expected

**`NEWSLabNTU/nano-ros-sdk` is already the prereq artifact repo.** It holds only
`.github` + `scripts` and publishes **per-tool** releases —
`qemu-11.0.0-nros6`, `arm-none-eabi-gcc-13.2-nros4`, `openocd-0.12.0-nros2`,
`xrce-agent-2.4.3-nros1`, twelve-plus of them, each on its own cadence with no
reference to any nano-ros version.

So the prereq axis needs **no work**. `nros-sdk-index.toml` is not a versioned
artifact; it is a **manifest of pointers** into a stream that already exists.
An earlier draft of this RFC proposed giving the index its own version — that
was wrong, and worse than what the tree already does: per-tool is finer than
per-index, and already live.

Two of the last twenty index commits touched a `version =` line at all. The
other eighteen were structural — board tables, `[source.*]` entries, prereq
mappings. So the index churns because it is a **live data file**, which is the
argument for not shipping it inside a binary rather than for versioning it.

## `nano-ros` has no releases, so this is greenfield

`gh release list` on `nano-ros-project/nano-ros` is **empty**. `scripts/install.sh`
resolves assets from a release stream that has never been published.

There is therefore no installed base, no migration and no compatibility promise
to break. The decomposition can be chosen once, freely — which is the cheapest
this decision will ever be.

## D1 — The fault line is compatibility, not lifetime

The rustup analogy suggests splitting installer from toolchain, on the grounds
that they have different LIFETIMES. The measurements say nano-ros's fault line
is elsewhere: `packages/cli` churns hardest (710) and carries **no**
compatibility promise, while `NROS_CODEGEN_VERSION` barely moves and carries all
of it.

So the split is **the compatibility-bearing part vs everything else**. A CLI
that churns 710 times in 60 days is fine, as long as a user may take any of
those 710 without re-emitting code.

## D2 — Measured: the ABI-bearing crates are codegen-side

Whether codegen can be extracted is a question about who consumes what. Counted
across `packages/cli/*/src`:

| crate | consumers | verdict |
| --- | --- | --- |
| `nros_core` | `generator/` ×2, `types.rs`, `templates.rs`, `lib.rs` | codegen |
| `nros_serdes` | `generator/` ×3, `templates.rs`, `schema_value.rs`, + 1 | codegen |
| `nros_rmw` | `templates.rs`, `generator.rs`, `config.rs` | codegen |
| `nros_orchestration_ir` | orchestration ×6, codegen ×5, cmd ×5 | **everywhere** |
| `nros_board_common` | cmd ×2, orchestration ×1 | not codegen |

The three ABI-bearing crates are **almost entirely codegen-side**. Extracting
codegen moves them out of the CLI.

**The one apparent crossover is not one.** `orchestration/bridge_gen.rs` is the
only orchestration file naming `nros_serdes`, and what it does is emit
`::nros_serdes::Field` **as a string into generated code**. It is a generator
filed under `orchestration/`, not a dependency — the line holds.

**`nros_orchestration_ir` does not move, and does not need to.** Its own header:
*"the small set of `system.toml` types that describe sched tasks […]
depended on by BOTH"*. It is build-time IR, not something user firmware links
against, so it has no bearing on whether emitted code matches a runtime.

## D3 — Four artifacts, and what each may promise

| artifact | contents | version means | cadence |
| --- | --- | --- | --- |
| **launcher** (`$NROS_STORE/bin/nros`) | read pin → ensure toolchain → `exec` | nothing; it is a proxy | ~never |
| **CLI** (`toolchains/<ver>/bin/nros`) | orchestration, provisioning, build driving, `orchestration_ir`, `board_common` | "these features exist" | fast (710/60d) |
| **codegen** (`toolchains/<ver>/bin/nros-codegen`) | the emitter + `nros_core`, `nros_serdes`, `nros_rmw`, and `NROS_CODEGEN_VERSION` | **"code emitted before this still compiles"** | rare (2 ever) |
| **prereq tools** (`nano-ros-sdk` releases) | per-tool tarballs | that tool's own version | per tool, already live |

The promise column is the point. Only one row makes a claim about the user's
existing artifacts, and it is the row that almost never moves.

## D4 — The launcher must be a SEPARATE binary, which it is not today

phase-440 W7 put dispatch in `packages/cli/nros-cli/src/main.rs`, before clap —
correct for "must keep working when older", and it does dispatch. But it means
the fronted `nros` **is** the full CLI, so the launcher's lifetime is the CLI's
lifetime and "the launcher never changes" is not true of it.

For the launcher to be stable it has to be its own small binary, whose only
inputs are the pin file and the store layout. Everything else belongs behind the
`exec`. W7's `dispatch.rs` is already that logic, isolated; what remains is a
second bin target that contains only it.

This is the one place where rustup's shape is right for the same reason it is
right there: a proxy that outlives what it proxies cannot share a release with
it.

## D5 — Stop shipping the index inside the binary

> **Amended (maintainer, 2026-11-06; issue 2257):** a RELEASED `nros` reads the
> index it ships, and fetches one only from a mirror the operator names
> (`$NROS_INDEX_URL`). D5's premise was that the index is pointers with no
> ABI. It also pins the SOURCES the release's own SDK root compiles, and every
> reader except `nros setup` took its pins from that root. Phase-523's round-one
> adoption probes measured the split on `nros-0.6.0-nros6`: setup installed
> QEMU `-nros8` from `main`'s index while the build asked for the release's
> `-nros7`, a zenoh-pico store dir was labelled `c78dbffd` and held `8d5ac2fe`,
> a committed `nros-sdk.lock` was rewritten, and each remedy the CLI printed
> looped (issues 2256–2258). One index per CLI is the release model the book
> already states ("a release fixes the whole surface at once"). The cost is the
> one this section named: an index fix reaches users with the next release.
> The fetch path stays for a binary with no shipped copy.

`shipped_index()` resolves `<prefix>/share/nros/nros-sdk-index.toml` from the
release asset. That is why 70 index commits per 60 days would each be a CLI
release.

The index is a manifest of pointers into `nano-ros-sdk`, so it belongs with the
**toolchain**, fetched, not compiled in — and a newer index may be used with an
older CLI, because a pointer table has no ABI. This is the cheapest of the
changes here and removes the second-largest release trigger.

## D8 — The product is BINARIES. Running them is the user's, and is documented

> **Amended by [RFC-0118](0118-target-execution-model.md) (2026-11):** `nros run`,
> `nros flash` and `nros monitor` exist. They are a contract over runner
> packages ([RFC-0119](0119-cli-extension-packages.md)), not a runner per
> board inside the CLI, and the device story is the user's own `bench.toml`.
> RFC-0118's Problem section answers this section's objection point by point.
> The documentation obligation stands, met by the printed RunPlan. RFC-0119
> also adds the first-party runner and command packages to the toolchain
> artifact, under `share/nros/packages/`.

`nros build` ends at an artifact and stops. That is the shape, not a gap: how an
image is flashed or started is a property of the BOARD and of the user's bench —
a probe, a bootloader, a QEMU line, a CI fixture — and nano-ros cannot know it
without inventing a device inventory nobody asked for.

So there is no `nros run` and no `nros flash`. What is owed instead is
DOCUMENTATION: what `nros build` produces per board, where it lands, and the
common ways to run it. A missing verb is a design decision; an undocumented
artifact is a defect.

(An earlier draft of this RFC proposed `nros run`. Rejected: it would have to
grow a runner per board and a device story per user, to save a command the user
can write once.)

## D9 — One build verb: `nros build` generates AND compiles

There is no separate `nros sync` (now `nros configure`) step in the user flow. `nros build` is
"discover packages, resolve the image, preflight, generate the root, and hand
off to the native tool" — colcon's shape, with codegen inside it. `nros configure`
remains for editing `.msg` files between builds, not as a step anyone is told to
run first.

## D10 — Never `--recurse-submodules`, for contributors either

The submodules are large and most are irrelevant to any one task. `scripts/
bootstrap.sh` initialises only what the in-tree CLI build needs, scoped, and
`[source.*]` carries `shallow = true` so `nros setup --source <name>` fetches
`--depth 1` rather than deepening to reach a pin. Recursive checkout would also
drag in play_launch's layer-3 runtime submodules, which nano-ros never builds.

A document or scaffold that says `git clone --recurse-submodules` is wrong, and
that includes this RFC's own earlier draft.

## Workflows

### The user — Linux target, ROS 2 present

```console
$ curl -fsSL .../install.sh | sh          # the LAUNCHER only
$ nros new talker --name demo && cd demo
$ nros build                              # codegen + compile, one verb (D9)
  info: nano-ros 0.7.9  codegen 7
  → build/demo
```

The binary is the deliverable. Running it is `./build/demo` (D8), and that is
what the docs must say per board.

### The user — no ROS 2 on the host

Message discovery has no ament install to read, so the vendored `rosidl_adapter`
is the ladder's last rung. `nros setup --check` reports it (D12) rather than
letting a build be the discovery:

```console
$ nros setup --check
  [MISSING] rosidl (no ROS install found)   → nros setup --source rosidl
```

### The user — embedded board

```console
$ nros build
  error: missing prerequisites for this build:
    - Zephyr SDK 0.16.8   (board `mps2-an385`)
        run: nros setup mps2-an385
  nothing was built.
$ nros setup mps2-an385      # per-tool assets from nano-ros-sdk, each with sha256
$ nros build
  → build/zephyr/zephyr.elf
```

Then the user flashes or emulates it themselves (D8). The docs carry the common
lines per board; the CLI does not.

### The user — a teammate, and CI

```console
$ git clone …/demo && cd demo && nros build
  info: nano-ros 0.7.9 (nros-toolchain.toml)
```

Reproducible: the pin names the toolchain, the toolchain carries the index, the
index pins each tool with a checksum.

On an UNPINNED project, CI must refuse rather than pin (D11):

```console
$ nros build
  error: no nros-toolchain.toml, and this is not an interactive session.
         A pin is a source edit. Run `nros pin <version>` and commit it.
```

### The user — upgrading

```console
$ nros pin 0.7.9 ; nros build
  info: codegen 7 unchanged — nothing re-emitted
$ nros pin 0.8.0 ; nros build
  warn: codegen 7 -> 8. Bindings re-emitted; commit the result.
```

### The contributor

```console
$ git clone https://github.com/nano-ros-project/nano-ros    # NOT --recurse-submodules
$ cd nano-ros && ./scripts/bootstrap.sh               # scoped, shallow (D10)
$ direnv allow && just ci gate
```

`bootstrap.sh` initialises the CLI's own submodule closure, builds the in-tree
CLI, and prints the next step. Wider platform work is `just setup <platform>` /
`nros setup --source <name>`, each shallow.

Inside a checkout the launcher is not involved: the ownership guard requires
that clone's own build and dispatch declines at its own seam (RFC-0095 D5).

### The contributor — in a container or VM

Clone INSIDE it and work there; never build on the host and run in the box
(issue 1248). The one knob is the store split, because a distrobox shares
`$HOME`.

## D11 — A pin is a source edit, so CI refuses rather than writes one

phase-440 W7's pin-on-first-build (RFC-0095 D9) is right interactively and wrong
in CI: silently pinning to whatever is latest produces a green build against an
unrecorded toolchain, which is the reproducibility bug the pin exists to
prevent.

Write only when the session is interactive; otherwise refuse and name
`nros pin <version>`. Same rule as a lockfile — it changes when a developer
means it (issues 0359/0378).

## D12 — `nros setup --check` covers the build stage, not only the board

`rosidl` is pulled in by a target build rather than by a board, so
`nros setup <board>` cannot pre-empt it and a no-ROS host meets it as a build
failure. The failure text is already good — `msg_to_cyclone_idl.py` names
`nros setup --source rosidl` — but the TIMING is wrong: a setup check should
report what a build will need.

And `nros doctor` with no workspace should verify the INSTALL — launcher, store,
pin resolution — rather than requiring a workspace it does not have.

## D13 — Build inputs a user build LINKS ship prebuilt: the PX4 POSIX archives

*Added 2026-11-06 (phase-541, issue 2289). Maintainer decision: option A,
ship them prebuilt; a user build verb (`nros px4 deps`) was rejected.*

A PX4 external module does not compile nano-ros's runtime inside PX4's cmake
(PX4's warning set does not survive it, RFC-0039). `NanoRosPx4Module.cmake`
LINKS two archives and compiles against the config headers that came out of
the same cargo run. A checkout builds them; an installed SDK root has nothing to
build them with that is not a contributor step (cargo inside the SDK root,
RFC-0117). So the toolchain artifact carries them, built by the release job from
the commit it records, for the one host target the release has:

```text
share/nano-ros/prebuilt/px4-posix/
  lib/libnros_cpp.a              nros-cpp, uORB feature set, no networked backend
  lib/libnros_platform_posix.a   the C platform shim
  placed/nros-c-generated/rclc/detail/nros_config_generated.h
  placed/nros-cpp-generated/rclcpp/detail/nros_cpp_config_generated.h
  nros-px4-prebuilt.toml         nano_ros commit, target, features, rustc
```

Measured on x86_64-unknown-linux-gnu, rustc 1.99.0: `libnros_cpp.a`
14,954,910 B, `libnros_platform_posix.a` 56,198 B; the directory is 15.06 MB
uncompressed and adds 4.08 MB to the zstd asset.

The feature set has one spelling, `_NROS_PX4_UORB_FEATURES` in the module, which
`scripts/stage-px4-posix-archives.sh` reads. The module reads the prebuilt dir
only when its root is an SDK root (no `.git`), never in a checkout, so a stale
prebuilt dir cannot shadow a tree someone is editing.

**Why the archives cannot disagree with the toolchain.** Same job, same commit
as the SDK root. The stamp's `nano_ros` is copied from `share/nros/manifest.toml`
and the module compares the two at configure, so a prebuilt dir carried into
another prefix is refused naming both commits. The headers pair with the archive
by content (`nros_assert_archive_pairs_with_header`), checked at staging and at
every configure. The archives contain no PX4 code (the uORB backend compiles in
PX4's own build from the SDK root's sources), so they are tied to the host ABI
(glibc floor of the release runner), not to a PX4 version.

**Scope.** POSIX SITL only. A uORB-to-RMW bridge links a networked backend and
still builds its archive from a checkout; the module refuses a networked
`BACKENDS` against the shipped archive. Prebuilt NuttX archives for Pixhawk
boards are per-board cross builds and a separate question (issue 2289).

## Order of work

1. **D5** — index out of the binary. Smallest, removes 70/60d of release
   pressure, no new artifact.
2. **D4** — launcher as its own bin target over W7's existing `dispatch.rs`.
   Small, and required before any claim that the launcher is stable.
3. **D2/D3** — extract `nros-codegen`, carrying the three ABI crates. The
   largest change, and the one that gives `NROS_CODEGEN_VERSION` a version of
   its own.
4. Publish the first `nano-ros` release, once there is something whose
   composition is declared rather than asserted-equal.

Steps 1 and 2 are worth doing whether or not step 3 ever happens.

## What this does NOT claim

**Extracting codegen does not make codegen rare to REBUILD.** The 248
runtime-crate commits per 60 days are mostly `nros-core`/`nros-serdes` churn
that does not bump `NROS_CODEGEN_VERSION`. What the split changes is how often
that churn is a **compatibility event** for a user — from "every release" to
"twice, so far". Saying it the other way would over-promise, and the difference
is the whole value.

## D6 — No acceptance range. Codegen and the runtime stay ONE unit

Decided 2026-09-10. `NROS_CODEGEN_VERSION` remains an exact-match `u32`:
generated code must match the runtime that consumes it, exactly, and a range is
not introduced.

That is the cheap and honest choice — a range is a standing compatibility
commitment across every future emitter change, and nothing in the measurements
asks for one. Two codegen changes in the project's life do not justify a
promise that every later change must keep.

## D7 — Which REVERSES D3's binary split: declare the version, do not extract it

The extraction only pays if the CLI can then move without moving codegen. That
requires the CLI↔codegen seam to be stable. **It is not, and it is
accelerating:** `cmd/codegen.rs`, the `--args-file` interface described in its
own help as "the interface the cmake / build.rs consumers speak", changed **13
times in 60 days** — of **23 changes all time**. The JSON schema itself
(`CodegenArgs`) has never changed; every one of those is a new subcommand
(`entry`, `entry-node`, `entry-pack`, `resolve-deps`,
`cyclonedds-descriptors`), each phase-numbered.

So a newer CLI would routinely require a subcommand an older codegen lacks. The
two would ship together in practice, and the split would cost a binary boundary
while buying nothing.

**What the user actually needs is not two binaries. It is to know whether a CLI
upgrade forces them to re-emit generated code.** A declared field gives exactly
that, and is immune to the seam churning because the seam stays internal:

```toml
# share/nros/manifest.toml, inside the release asset
version  = "0.7.9"      # the toolchain: CLI + codegen + runtime
codegen  = 7            # the ONLY field that can invalidate existing output
index    = "2026-09-10"  # pointers into nano-ros-sdk
nano_ros = "abc1234"     # the runtime commit
```

`0.7.1` and `0.7.9` both declaring `codegen = 7` is the whole feature: the user
takes either, and nothing is re-emitted. `0.8.0` declaring `codegen = 8` is a
compatibility event, and says so before doing anything.

This also reframes the original complaint. "We rebuild the CLI over and over" is
a MAINTAINER cost — cutting releases — not a user cost, because a user downloads
rather than builds. The user's cost is re-emitting, and that is what the
declaration removes. Conflating the two is what made a binary split look
necessary.

`release-nros.yml` therefore stops ASSERTING the three versions equal and starts
RECORDING them. That is the whole change on the release side.

## Revised order of work

1. **D5** — the index leaves the binary. Removes 70/60d of release pressure and
   needs no new artifact.
2. **D7** — the release declares its components instead of asserting them
   equal. One file in the asset; unlocks every version claim above.
3. **D4** — the launcher becomes its own bin target over W7's `dispatch.rs`, so
   the thing users install stops sharing a lifetime with the thing that churns.
4. Publish the first `nano-ros` release, now that its composition is declared.

**D2/D3's extraction is NOT scheduled.** The dependency measurement that made it
look feasible still holds — the ABI crates really are codegen-side — but D7
delivers the user-visible benefit without it, and the seam measurement says the
split would not deliver independence today. Revisit only if that seam stabilises.

## Open

Moved to [issue 2532](../issues/2532-launcher-release-home-and-seam-undecided.md) when
this RFC became Stable (2026-11-14). D2/D3's extraction is recorded as declined
(above); the list as it stood:

* **Where the launcher's release lives.** `nano-ros` releases the toolchain; a
  launcher meant to outlive it may want its own repo, as `nano-ros-sdk` holds
  tools. Undecided, and D4 does not depend on the answer.
* **Whether the seam should be stabilised deliberately.** 13 changes in 60 days
  is a fast-moving internal interface, which is fine while it IS internal. It
  becomes a problem only if D3 is ever revisited, so the question is parked with
  D3 rather than open on its own.
