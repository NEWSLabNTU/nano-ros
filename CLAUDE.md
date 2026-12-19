# nano-ros

Lightweight ROS 2 client for embedded RTOS (Zephyr, FreeRTOS, NuttX, ThreadX). `no_std`.

This file is a **router + agent practices + pitfall index**, kept short because it is loaded
every session. Design rationale lives in RFCs, operational detail in `AGENTS.md` and `docs/`.

**Docs convention — three numbered series, do not mix them:**
- **Design decision** → an RFC in [`docs/design/`](docs/design/README.md) (`NNNN-slug.md`,
  living docs; `Draft`→`Stable`→`Superseded`). Whole-system view = `ARCHITECTURE.md`.
- **Planned / in-flight work** → a GitHub `C-tracking` issue titled by the RFC, whose sub-issues
  are the work items, each with its own acceptance; the RFC names it in `tracked-by: ["#N"]`.
  `docs/roadmap/` phase docs are frozen history: no new phase docs or phase numbers.
- **Known bug / limitation / tech-debt** → a GitHub issue (`gh issue create`, with `A-`/`C-`/`P-` labels); `docs/issues/` is frozen history from before the migration
  (`NNNN-slug.md` + frontmatter; `status: open`→`resolved`/`wontfix`; resolved → `archived/`).
  Issues cross-link the RFCs/phases that inform or close them.

**When you learn something durable, file it in the right series above and add only a one-line
pointer here — never grow CLAUDE.md with design/impl detail.**

## Where things live

| You need… | Go to |
| --- | --- |
| Finalized whole-system design | [docs/design/ARCHITECTURE.md](docs/design/ARCHITECTURE.md) |
| A specific design decision (stable vs evolving) | [docs/design/](docs/design/README.md) — numbered RFCs |
| A known bug / limitation / tech-debt (troubleshooting) | GitHub issues, read offline from the issues mirror: `just issues [--area X] [--id N] [text]`; a phase's work with `just issues --phase N` or `--remaining N`. The files from before the migration are in [docs/issues/](docs/issues/README.md), frozen, with `MIGRATED.jsonl` mapping old ids to issue numbers |
| Build / test / SDK tiers / jobserver / zephyr versions | [AGENTS.md](AGENTS.md) + [docs/development/](docs/development/) + `just/*.just` |
| Dev utilities (towncrier, clang-format) | `just dev-tools [--install]` — checks the interpreter you chose and installs the repo's OWN tools into it; never creates a venv, never touches build groups (issue 0885) |
| Long-form practices + pitfalls (cmake, tests, multi-session) | AGENTS.md “Practices & Pitfalls” (this file keeps the one-liners) |
| `nros setup` / provisioning / `nros-sdk-index.toml` | RFC-0014 + AGENTS.md “Toolchain & SDK Provisioning” |
| ROS 2 on a host with no apt ROS (Arch, Fedora, NixOS) | [book-internals/src/dev-env/ros2-on-non-ubuntu.md](book-internals/src/dev-env/ros2-on-non-ubuntu.md) — a setup script for an Ubuntu distrobox, and nothing else. **The build system asks ONE question about an environment: are ROS 2 ament packages discoverable, so msg packages can be found? Whether that Linux is bare metal, a container or a VM is the operator's business and must not be encoded** (issue 1248). **BUILD WHERE YOU RUN** — clone nano-ros INSIDE the box and work there; never build on the host and run in the box, and never mirror one tree into the other. `ros2-box-sync.sh` did the latter and is RETIRED: every bug it had was a bug in the copy (#758, #1229, #0925, #1243), and its rules could not be right by construction because provisioned source and build output share directories. `$HOME` is SHARED with a distrobox, so `ros2-box-env.sh` gives the inner toolchain its own store — one knob, not a box concept |
| Feature axes (RMW × platform × ROS edition) | ARCHITECTURE §2 + RFC-0005, RFC-0006 |
| Platform/RMW impl notes + deep pitfalls | [book-internals/src/platform/implementation-notes.md](book-internals/src/platform/implementation-notes.md) |
| C/C++ integration shape | AGENTS.md “C/C++ Integration” + RFC-0018/0019 + [docs/reference/c-api-cmake.md](docs/reference/c-api-cmake.md) |
| User-facing workflow | [book/src/](book/src/) (`just book`). **Before writing or revising a page, read [writing-the-book.md](book-internals/src/orientation/writing-the-book.md)**: the charter checklist, word budgets, code-block rules (Terminal/Output/file/diff/tree fences, no sed/heredoc/`--expect` in Tutorial), page templates |
| Contributor narrative (how the tree is built, tested, generated) | [book-internals/src/](book-internals/src/) — nano-ros Internals, RFC-0123; which book a page belongs in is `book/page-map.toml`, moved with `scripts/book-move.py` |
| Phase history / current work items | current work: GitHub tracking issues and their sub-issues (the "nano-ros work" board); history: [docs/roadmap/](docs/roadmap/) + `archived/`, frozen |
| What do I type? | `just` with no args — the ~8 verbs, grouped by when you need them (phase-399). The gates live in `just/check/*.just` behind `mod check` — list and count them with `just check list [--topic X] [--tier X] [--counts]`, never a number here — so the verb is `just check <name>` and the recipe carries no `check-` prefix: `just check fast`, `just check leaf-lockfiles`. The old flat spelling is gone, with no forwarders. `just --list` is still everything |
| How an image actually gets BUILT — the three roads, and what carries a knob to the compiler on each | [book-internals/src/pipeline/canonical-build-path.md](book-internals/src/pipeline/canonical-build-path.md) — the map six RFCs each own a slice of. **Every NUMBER is a command, never a table**: `python3 scripts/nros-build-wiring.py`. Three roads, three DIFFERENT carriers, and each carrier produced its own delivery defect (cargo 0491, cmake 0460, west 0460, plus NuttX's committed-snapshot header 1115) — so the question to ask of new wiring is never "is the value right" but **which roads carry it, and how would I know if one did not**. **There were FOUR until 2026-09-28, and the empty carrier cell is what ended the fourth**: `idf.py` was chosen for an esp32 board with a cross-language graph and carried NOTHING — no ESP-IDF component to build (phase-468 W2 deleted it), no project emitted, no knob delivered, no `nros setup` entry — so RFC-0065 D3 deleted it and that combination now REFUSES, naming issue 1525, rather than answering with cmake, a road equally absent. The rule that decided it: **passive accommodation stays, active routing goes** — the `IDF_TARGET` branch in `nros-platform-freertos` is free and correct when reached, and sits on `platform = "freertos"` (⇒ `CMake`), so it could never meet the driver anyway. Gate: `check-build-wiring-roads` (a `Driver` variant with no carrier in the map, both directions) |
| Where a build finds a source tree, toolchain or artifact | `nros locate <name> --why` — ONE ladder (arg > env > project `[sources]` > local-edit > store > checkout), RFC-0103 D3; per-road front ends in [canonical-build-path.md](book-internals/src/pipeline/canonical-build-path.md) "Where a resource comes from". Never join a tree, tool or artifact path by hand — `check-host-tool-path-literals`, `check-qemu-one-ladder` and `check-artifact-path-literals` refuse it (issues 1850–1852) |
| A knob's name, every spelling, its Kconfig symbol | the registry `packages/tooling/nros-zephyr-build/knobs.toml` (RFC-0103 D6) — Rust table, cmake list and `zephyr/Kconfig`'s knob section are GENERATED from it (`scripts/gen-knob-registry.py`). Canonical env is `NROS_<GROUP>_<NAME>`; the `ZPICO_*` etc. env spellings are RETIRED (phase-484 W8: set, each stops the build naming its replacement; `check-retired-knob-spellings` keeps every env reader/writer off them — the same words stay as the shim's C macro names). A board states knobs in a top-level `[knobs.<group>]`; `[board.knobs]` is refused |
| Run the gates; why a gate is red or "not run" | `just check lane <lane>` — every gate is a nextest test (phase-543, `packages/testing/nros-gates`); a lane's scope is its claims in `.config/gate-lanes.toml`, a gate states what it needs with `[group('needs:<cap>')]`, its tier with `[metadata("tier", …)]`. A gate in scope that SKIPS is red |
| Periodic tech-debt / antipattern / UX audit | [docs/development/codebase-audit-checklist.md](docs/development/codebase-audit-checklist.md) |
| How our RMW C API compares to upstream `rmw` | `just check rmw-api-parity` (is every contract symbol CLASSIFIED?) + `just check rmw-abi-shape` (does the vtable MIRROR it — name, args, return?), both phase-376, both on the fast line. Contract is the 88 symbols EVERY `librmw_*_cpp.so` defines, not the 177 headers declare. The parity MAP is AUTHORED, so it drifts when slots move: it read `("gap", "no vtable slot")` for 28 slots W4 had landed and named 17 pre-W3.b spellings, while the shape tool found one real gap — two green tools disagreeing by 25 symbols. Cross-checked now (`check_against_vtable`, both directions). A gap that is real but open goes in `gap` with a TRACKED ISSUE ID in the reason; that is what `--check` tolerates, and nothing else |
| Which ROS EDITION the API is compared against (Humble AND Jazzy) | `api-parity` / `rmw-api-parity` / `rmw-abi-shape` take `--edition humble\|jazzy\|all`; the `just` gates run `all`. Jazzy's surface is a COMMITTED snapshot from pinned upstream sources (`docs/reference/editions/jazzy/pins.toml`), so CI needs no Jazzy install — regenerate with `scripts/gen-upstream-edition.py`, staleness gate `just check upstream-edition`. One ledger serves both: a row only one edition has carries `editions = [...]`. "Supported" in `support-status.md` means WIRE interop with that edition, not API parity |
| Is the next Rust toolchain bump free? (`rust-toolchain.toml` is PINNED, issue 1447) | `.github/workflows/weekly.yml` job `next-stable` (issue 1642) — weekly, ADVISORY, gates nothing: the merge-gating lint gates under the pin vs current `stable`, new sites in the job summary. Locally: `scripts/ci/next-stable-delta.py --install` (installs a NAMED toolchain; never `rustup update`) |
| Profile a build's time (passive, read-only) | `just profile <dir>` → `nros-build-profile` (phase-251); [book](book/src/guide/build/build-profiles.md) |
| Measure a built image's static RAM (by symbol, crate, declared pool) | `just mem-report <elf>` → `scripts/nros-mem-report.py` (phase-392 W1); `--json` + `--baseline` for a before/after delta |
| What an image DECLARES, for whoever sizes a buffer from it | `<build>/nros/sizing/<entry>.toml`, written by `nros sync` (RFC-0100 D4, phase-454 W4). Read it through `nros-sizing-descriptor` — never hand-parse it, and never re-carry a fact through an env knob (issues 0460/0491). Per-FIELD status: a value or a `[<section>.refused]` reason, never a silent default. `just` has no verb; inspect with `nros ws sizing-descriptor --descriptor <path>`. **THREE producers, one composer** (phase-454 W12/W14, phase-457 W0.b). A single-package cargo LEAF (`system.toml` beside a `[package]` manifest) has all three inventories and states everything; a workspace cargo image and every cmake/west/NuttX entry get `write_for_model`: the resolved SystemModel plus the bound tables the closure REGISTERED and the board's triple, composed by the SAME code, so it refuses per field only on a missing input — never for the road (**issue 1393, closed**). `registration_path` is PER ROW since phase-457 W3 and no longer an image answer: its `in_place` row needs the backend (from `rmw`) plus the endpoint's OWN capability, which `Executor::open_subscription` REPORTS to the metadata probe (sidecar `in_place`, schema v3) because nine of the executor's eleven subscription entry points cannot use an in-place dispatch and the language was never evidence for which one a site calls — a row nothing observed is refused (the model road joins a workspace's CURRENT probe sidecars by the contract join's rule — issue 1594), and only a STATED `in_place` claims no receive region (issue 1340's ~10.8 KiB a subscription, measured); a STANDALONE cmake leaf (a `system.toml` beside a `CMakeLists.txt` — no bringup, no model, the road issue 1378 measured FAILING) gets the same fields from `--from-leaf` over its `[[component]] entities` (a list, or `"census"`: its own program run on the host — issue 1556), naming its OWN input in each refusal, never a SystemModel it does not have. **The model road composes `--metadata` with the contract** (phase-457 W0, issue 1407) — `merged_per_kind_max`, the same call the inventory verb makes, because the contract names the nodes somebody wrote a sidecar for while the node TABLE must hold every REGISTERED component: deriving over the contract's set alone stated `node_count = 1` for an image registering 3, which is `NodeTableFull` at boot. Retiring a `NROS_DECLARED_*` carrier still needs the ROAD, not the field: a Zephyr WEST entry names its descriptor since issue 1407 (the entry records the decision, the module's knob resolver forwards `NROS_SIZING_DESCRIPTOR` on the C lane's command), and a MULTI-ENTRY configure names its shared RUNTIME's — `nros/sizing/runtime/shared.toml`, composed over issue 1600's model list by the same fold (RFC-0100 D12, issue 1649; per-endpoint QoS the entries disagree on is REFUSED, never maxed). Every road names one now, so a carrier retires on its per-carrier knob diff, and no KEPT row waits on a missing field or reader any more (issue 1655, resolved) — the `KEPT` rows in `check-knob-single-reader` say what each still waits on. Refusal is what makes a partial descriptor safe: `Fact::stated()` is the only accessor that yields a value, and across all 7 consumers (each built twice, knobs diffed) **no output difference is caused by a refusal** — every one is a fact the contract STATED. **No stated fact ⇒ no file** (RFC-0100 ruling 2026-10-10, phase-486 W4), because an all-refused descriptor moves the `[meta] basis` every consumer guards on to say nothing; an unwired image that builds a parameter store states `[params]` alone, through the same writer (`Wiring::Unwired`), and a stale file is deleted whichever shape wrote it. Named to cargo as a `relative = true` `[env]` row (leaf + workspace) or on the emitted Corrosion command (cmake — issue 0460, never `set(ENV{})`) |
| Where a leaf DECLARES its QoS, and how it reaches that descriptor | **`<leaf>/system.contract.yaml`**, beside `system.toml` (phase-454 W12) — a leaf's launch file is SYNTHESISED into a generated dir, so the provider-sidecar channel the resolver reads has nowhere a user could author; `nros sync` carries the file there. It is joined onto the probe's rows by `nros_cli_core::contract_join` on the ONE key both inventories can state: **the endpoint's NAME**. The probe keys rows by `id`, which for a subscription is the CALLBACK name, so joining on that publishes a depth against the wrong endpoint — an UNDER-size. A row is attributed only when the node declares NO remaps, the written name is ABSOLUTE, and `(kind, type, name)` picks out one row **on each side**; anything else REFUSES per row, keeps `undeclared_endpoints` counting it, and every consumer keeps its worst case. No contract ⇒ the rows are untouched and the image is byte-identical. Measured: `examples/linux/rust/listener` 273,802 → 172,298 B (−37 %) from one `KEEP_LAST(1)` row |
| What the SystemModel may carry, and where a nano-ros-only fact goes instead | Topology, the platform-agnostic contract and scheduling — what play_launch on Linux would read with the same meaning. A nano-ros BUILD fact (capability switches, the system-wide lifecycle default, board/build config) goes in the nano-ros overlay `nros.toml` that `nros sync` writes beside the model, never into rlm's model. RFC-0060 amendment 2026-10-10; work items, retirement and migration in phase-486 |
| Verify the book's setup flow on a pristine host | `just probe bootstrap` — runs the `probe=NN`-tagged book blocks in a clean container (`scripts/probe/`, issue 0204), down BOTH front doors: the checkout track, and `just probe installed` (phase-447 A3) — builds the asset `release-nros.yml` would publish, then `first-project.md` on a host with NO checkout. Each QEMU chapter: `just probe <platform>` (phase-517 W10; weekly `weekly.yml`, Sundays), its Run step asserted against the chapter's `probe-expect` output block |

## Naming
- **`native` / `posix` / `linux` are three different reaches — never synonyms**
  (maintainer ruling 2026-10-14, [phase-500](docs/roadmap/archived/phase-500-linux-host-name.md)):
  - **native** — every general-purpose host (Linux, macOS, Windows).
  - **posix** — POSIX-compliant systems.
  - **linux** — Linux specifically.

  Name a thing by what it actually supports. The host BOARD is **`linux`**:
  `nros-board-linux::apply_sched_task_affinity` uses `cpu_set_t`/`sched_setaffinity`,
  which fails on darwin, windows and freebsd (measured), so `native` and `posix`
  are refused as board/lane/scope words with a hint naming `linux` — no alias
  maps them (phase-500 W5). The PLATFORM stays **`posix`** (`nros-platform-posix`
  — NuttX compiles the same sources) and its package config carries no Linux
  facts; `[tasks.*.posix]` keeps its name (external rlm/play_launch vocabulary;
  its `core` key is Linux-only). No macOS/BSD support is claimed. Gates:
  `check-host-platform-vocabulary`, `check-posix-platform-purity`.
- **configure** — unqualified, means `nros configure`; **host configure** is CMake's, west's
  or make's own step (RFC-0120 D9).
- **nano-ros** — project name (prose, docs)
- **nros** — code shorthand (crates, Rust/C idents, `CONFIG_NROS_*`)
- **nano_ros** — C header dir, CMake targets (`NanoRos::NanoRos`), CMake fn (`nros_generate_interfaces()`)

Workspace: `packages/{api,boards,cli,core,drivers,interfaces,platform,reference,rmw,runners,testing,tooling,verification}/`,
`examples/`, `third-party/` (gitignored SDKs), `zephyr/` module. Layer map + what each
directory holds → RFC-0001 §"Directory map"; run `ls packages/<dir>/` for the crates in one.
**Gated** (`check-package-directories`, issue 1211) — this line and ARCHITECTURE §1 named
`zpico`/`xrce`/`dds`/`codegen` for two consolidations after those directories were gone, while
omitting `api`, `platform`, `rmw` and `tooling` — 36 Rust crates plus the six pure-C RTOS ports
under `platform/`, i.e. every platform port and all three language surfaces. The old
"run `ls packages/` for the current crate list"
patch is what a known-untrustworthy line looks like; the list is now checked instead.
`packages/drivers/` is split by what a crate talks
to — `net/` `serial/` `ipc/` `sys/` — documented in `packages/drivers/README.md`
(phase-321 W2.f). RFC-0012 is board/BSP integration and defines no such split.

## Practices

Each rule lives in its guideline (`docs/guidelines/`, RFC-0147); the line here is a pointer. **Never `sudo`** — tell the user. Facts that are not rules follow each list.

### CI and pushing

- [GL-0058](docs/guidelines/0058-run-the-tier-the-diff-earns.md) before every push, run `just ci quick`; the diff picks the tier
- [GL-0092](docs/guidelines/0092-say-which-tier-you-ran.md) report which tier you ran
- [GL-0093](docs/guidelines/0093-backend-suites-in-check-lanes.md) a backend's test suite runs in a `check-*` lane
- [GL-0094](docs/guidelines/0094-required-check-is-ci-only.md) the required status check is `CI` alone, and is never path-filtered
- [GL-0095](docs/guidelines/0095-base-prs-on-main.md) base a pull request on `main`, not on another pull request
- [GL-0096](docs/guidelines/0096-never-idle-on-ci.md) never wait idle on CI
- [GL-0057](docs/guidelines/0057-gate-can-fail-runs-and-says-not-verified.md) a gate can fail on its case, runs in a lane, and says NOT VERIFIED when blind
- [GL-0038](docs/guidelines/0038-bootstrap-is-idempotent.md) bootstrap is idempotent and never uses `sudo`

- Tiers: `just check fast` (a docs-only diff needs only this); `just ci gate` = compile + unit, no fixtures; `just ci` = tier 1, host fixtures; `just ci matrix` = tier 2, 1-wise over platform/lang/rmw/kind; CI runs it daily, so run it locally to reproduce a tier-2 red (`just build-test-fixtures lane=tier2` builds it); `just ci matrix-nightly` = pairwise; `just ci full` = tier 3, pre-release. Which jobs CI runs on a pull request and which on the merge group: AGENTS.md "Where each tier runs".

### Code

- [GL-0055](docs/guidelines/0055-class-fixes-sweep-siblings.md) a class fix sweeps every site, with one shared helper
- [GL-0059](docs/guidelines/0059-rustfmt-is-nightly.md) format Rust with nightly `rustfmt`
- [GL-0011](docs/guidelines/0011-core-crates-no-std.md) core crates stay `no_std`
- [GL-0109](docs/guidelines/0109-capability-requires-not-grants.md) a capability requires what it needs; it never grants it
- [GL-0017](docs/guidelines/0017-generated-code-is-not-edited.md) generated code is never edited by hand
- [GL-0010](docs/guidelines/0010-no-dead-code-sprawl.md) dead code is removed, not allowed

- C/C++ style: `.clang-format`, LLVM-based, 4-space indent, 100 columns. `just format` covers Rust, C/C++ and Python.
- Messages come from `nros generate-rust` over `package.xml` (RFC-0023, docs/guides/message-generation.md).

### Git and submodules

- [GL-0060](docs/guidelines/0060-never-merge-in-git.md) never create a merge commit
- [GL-0097](docs/guidelines/0097-stage-paths-by-name.md) stage paths by name, never `git add -A`
- [GL-0098](docs/guidelines/0098-submodule-pins-move-forward.md) a submodule pin moves forward only, and local work rebases onto a moved pointer
- [GL-0062](docs/guidelines/0062-push-fork-branch-first.md) push a vendored fork's branch before bumping its pointer
- [GL-0099](docs/guidelines/0099-fork-patch-branch-is-a-patchset.md) a fork's patch branch is a patchset, rebased and never squashed
- [GL-0100](docs/guidelines/0100-read-fork-remotes-with-ls-remote.md) read a fork's remote with `git ls-remote`
- [GL-0101](docs/guidelines/0101-submodule-two-shapes.md) a submodule pins an untouched release or tracks our fork's patch branch
- [GL-0102](docs/guidelines/0102-prove-superset-before-force-push.md) prove a replacement is a superset before force-pushing a patch line
- [GL-0103](docs/guidelines/0103-vendored-pin-is-a-decision.md) a vendored submodule's pin is a decision, not a lag

### Layout and build

- [GL-0063](docs/guidelines/0063-vendored-trees-untouched.md) vendored trees and build output are not edited
- [GL-0044](docs/guidelines/0044-packages-are-self-contained.md) packages are self-contained, colcon-style
- [GL-0056](docs/guidelines/0056-examples-are-boilerplate-free.md) copy-out examples are boilerplate-free
- [GL-0105](docs/guidelines/0105-feature-is-a-node-package.md) a workspace feature is a node package; a configuration is a fixture axis
- [GL-0104](docs/guidelines/0104-launch-resolver-absolute-path.md) init `play_launch` non-recursively and call the resolver by absolute path
- [GL-0106](docs/guidelines/0106-system-models-are-build-artifacts.md) SystemModels are build artifacts, never committed
- [GL-0107](docs/guidelines/0107-message-deps-are-path-deps.md) message crates are path dependencies, never registry names
- [GL-0108](docs/guidelines/0108-user-generated-and-leaf-locks-uncommitted.md) user-side `generated/` trees and leaf locks are never committed
- [GL-0116](docs/guidelines/0116-config-header-from-out-dir.md) a per-build config header is read from cargo's `$OUT_DIR`
- [GL-0117](docs/guidelines/0117-no-rm-rf-find-the-edge.md) don't wipe a build to fix it; find the missing edge
- [GL-0110](docs/guidelines/0110-scratch-files-outside-checkout-tmpdir.md) scratch files go in the project's `tmp/`; `TMPDIR` never points into a checkout
- [GL-0064](docs/guidelines/0064-activate-after-clone.md) after cloning, activate the environment

- The codegen and orchestration CLI lives in-tree at `packages/cli/` (its own workspace); build it with `just setup-cli`.
- `ros-launch-manifest` is one git tag across every crate; read it with `git grep 'ros-launch-manifest.*tag' -- '*/Cargo.toml'`, not from a doc.
- Non-example bins live under `packages/testing/{nros-tests/bins,nros-bench,nros-smoke}/`; reusable tests under `packages/testing/nros-tests/tests/` (Rust) or `tests/` (sh).

### Tests

- [GL-0026](docs/guidelines/0026-no-pass-on-unmet-precondition.md) a test never passes because a precondition is unmet
- [GL-0036](docs/guidelines/0036-setup-build-test-chain-is-honest.md) `setup → build → test` is complete for each scope
- [GL-0035](docs/guidelines/0035-every-test-in-a-lane-and-tier.md) every test belongs to a lane, and every lane to a tier
- [GL-0111](docs/guidelines/0111-no-test-retries.md) no test retries: fix the start race
- [GL-0025](docs/guidelines/0025-tests-never-compile.md) tests never compile; they resolve prebuilt fixtures and check staleness
- [GL-0080](docs/guidelines/0080-fixture-mtime-treadmill.md) rebase once, rebuild, then test without pulling
- [GL-0113](docs/guidelines/0113-read-stale-verdict-probe-lines.md) read a STALE verdict's `probe:` and NOT RUN lines before believing it
- [GL-0114](docs/guidelines/0114-check-fixture-age-before-filing.md) before filing from a failing fixture, check its age and rerun it solo
- [GL-0031](docs/guidelines/0031-output-markers-in-one-place.md) output markers live in `output.rs`
- [GL-0027](docs/guidelines/0027-tests-named-by-behaviour.md) tests are named by behaviour, never by phase
- [GL-0030](docs/guidelines/0030-e2e-lanes-are-matrix-cells.md) runtime e2e lanes are cells of the declared matrix
- [GL-0112](docs/guidelines/0112-west-leaf-names-are-modelled.md) a Zephyr west leaf's build-dir name is one the manifest models
- [GL-0115](docs/guidelines/0115-delete-nextest-override-with-target.md) delete a test target's nextest override with the target
- [GL-0028](docs/guidelines/0028-ignored-tests-name-their-issue.md) every ignored test names its reason and issue
- [GL-0081](docs/guidelines/0081-bisect-protocol-matches-failure.md) a bisect step reproduces the failing environment's protocol
- [GL-0082](docs/guidelines/0082-duration-bounds-on-host-clock.md) a lower bound on a duration is measured on the host clock

- `just build-test-fixtures lane=<all|linux|tier1|tier2|tier2-nightly>` builds a lane; build the lane you will test. A lane's build set and run set are one predicate over one coordinate file (`row_coord()` in `fixtures-manifest.py`).
- Bare `cargo nextest` counts `lane_skip!` panics as failures; only `just test-all`'s junit rewrite makes `[SKIPPED:lane]` a skip.

## Pitfall index

Each rule lives in its guideline (`docs/guidelines/`, RFC-0147); the line here is a pointer. Facts that are not rules follow each list.

### Environment, router and SDK

- [GL-0064](docs/guidelines/0064-activate-after-clone.md) after cloning, activate the environment
- [GL-0065](docs/guidelines/0065-router-through-the-helpers.md) find, start and name the zenoh router through the helpers
- [GL-0118](docs/guidelines/0118-pair-a-hand-started-router.md) a router started by hand runs with its own zenoh library
- [GL-0119](docs/guidelines/0119-dist-floor-is-measured.md) a dist row's floor is measured off the artifact
- [GL-0120](docs/guidelines/0120-zephyr-modules-from-the-index.md) zephyr modules are edited in the index; the west manifests mirror it
- [GL-0138](docs/guidelines/0138-store-paths-are-constructed.md) SDK store paths are constructed from the pin, never enumerated
- [GL-0074](docs/guidelines/0074-find-program-paths-not-hints.md) fallback locations for `find_program` go in `PATHS`, not `HINTS`
- [GL-0154](docs/guidelines/0154-cli-closure-is-generated.md) the CLI freshness closure is generated, not walked

### Git, hooks and CI

- [GL-0122](docs/guidelines/0122-no-heredoc-in-recipes.md) no heredoc in a `just` recipe or a YAML `run:` block
- [GL-0123](docs/guidelines/0123-no-committed-file-every-pr-touches.md) don't commit a generated file every pull request touches
- [GL-0124](docs/guidelines/0124-inspect-a-status-safely-under-set-e.md) capture a command's status so `set -e` cannot swallow it
- [GL-0125](docs/guidelines/0125-hook-scripts-clear-git-env.md) a script a git hook reaches clears the inherited git environment
- [GL-0126](docs/guidelines/0126-reroot-inherited-checkout-paths.md) an inherited path into another checkout is re-rooted here
- [GL-0127](docs/guidelines/0127-ask-git-for-its-layout.md) never model git's layout; ask `rev-parse --git-path`
- [GL-0042](docs/guidelines/0042-count-with-git-not-find.md) count with `git ls-files` or `git grep`, never `find` from the root
- [GL-0128](docs/guidelines/0128-triage-a-red-lane-by-step.md) triage a red lane by the step that failed
- [GL-0129](docs/guidelines/0129-runner-deps-in-the-image.md) a missing dependency on a self-hosted runner is fixed in its image
- [GL-0057](docs/guidelines/0057-gate-can-fail-runs-and-says-not-verified.md) a gate can fail on its case, runs in a lane, and says NOT VERIFIED when blind
- [GL-0083](docs/guidelines/0083-history-reads-through-helpers.md) old trees are read through the history helpers
- [GL-0084](docs/guidelines/0084-reserve-numbers-with-new-recipes.md) numbers are reserved only with the `*-new` recipes
- [GL-0089](docs/guidelines/0089-log-background-runs-to-files.md) write a background run's full log to a file

- File issues with `gh issue create` (GitHub numbers them; never write a `docs/issues/` file). A design's work is a `C-tracking` issue with sub-issues, named in the RFC's `tracked-by:`; no phase docs or phase numbers. Take work with `/claim <session name>` on the issue, and close it with `closes #N` in the PR.

### Rust and C

- [GL-0130](docs/guidelines/0130-rustdoc-denies-warnings.md) rustdoc runs with warnings denied, over both scopes
- [GL-0007](docs/guidelines/0007-unsafe-has-safety-comment.md) every `unsafe` block has a `// SAFETY:` rationale
- [GL-0066](docs/guidelines/0066-rtos-backend-registration-explicit.md) on an RTOS, register backends by an explicit call
- [GL-0131](docs/guidelines/0131-nros-log-not-std-stdio.md) log through `nros_log`, never Rust `std` stdio, in a `no_std` crate
- [GL-0012](docs/guidelines/0012-cpp-headers-freestanding.md) c and C++ headers stay freestanding-compatible
- [GL-0008](docs/guidelines/0008-ffi-boundary-repr-c.md) FFI types are `#[repr(C)]`, and symbols are defined once
- [GL-0144](docs/guidelines/0144-abi-headers-are-the-source.md) the C ABI headers are the source; Rust bindings are regenerated
- [GL-0116](docs/guidelines/0116-config-header-from-out-dir.md) a per-build config header is read from cargo's `$OUT_DIR`
- [GL-0072](docs/guidelines/0072-zpico-shim-shares-zenoh-config.md) the zpico shim and zenoh-pico build from one generated config

### Platforms and RTOS

- [GL-0067](docs/guidelines/0067-domain-id-never-a-literal.md) never pin a ROS domain id to a literal in a conf
- [GL-0121](docs/guidelines/0121-read-the-merged-zephyr-config.md) read Zephyr's merged configuration before editing a conf
- [GL-0132](docs/guidelines/0132-freertos-fpu-context-on-r-profile.md) FreeRTOS on an A/R-profile port saves the FPU context per task
- [GL-0133](docs/guidelines/0133-executor-backing-is-stated.md) the executor backing size is stated by its knob, never copied from `nm`
- [GL-0134](docs/guidelines/0134-one-authored-vs-derived-predicate.md) authored-versus-derived placement is decided by one predicate, per fact
- [GL-0135](docs/guidelines/0135-host-threads-stay-out-of-the-kernel.md) on a host-sim RTOS, a host library's threads never enter a kernel service
- [GL-0136](docs/guidelines/0136-stack-bytes-is-a-floor.md) a task's `stack_bytes` is a floor the port raises
- [GL-0137](docs/guidelines/0137-fallible-entity-allocation.md) an entity-creation allocation with an error return is fallible
- [GL-0068](docs/guidelines/0068-zephyr-socket-timeout-100ms.md) keep the Zephyr zenoh socket timeout at 100 ms
- [GL-0069](docs/guidelines/0069-embedded-cyclone-ddsrt-allocators.md) embedded Cyclone allocates through `ddsrt_*`
- [GL-0103](docs/guidelines/0103-vendored-pin-is-a-decision.md) a vendored submodule's pin is a decision, not a lag

- `zpico_spin_once` on multi-threaded platforms uses `z_sleep_ms()`, not `select()` (else `Promise::wait()` burns its budget in about 39 ms). → platform-implementation-notes.md.
- FreeRTOS: IP-seeded `srand()`; poll-task priority ≥ 4; a manual action server needs `try_handle_get_result()`. → platform-implementation-notes.md.
- Sched task and transport priorities share one vocabulary, raw FreeRTOS `0..configMAX_PRIORITIES-1` (issue 0623): defaults app 3, transport band 4/4. Do not lower the read task below the sched tasks; that starved the RX drain. Boot prints `report_sched_tasks_above_transport`.
- Zephyr POSIX: zenoh-pico needs about 8 pthread mutexes, so raise `CONFIG_MAX_PTHREAD_MUTEX_COUNT` (the default 5 fails with -80). → platform-implementation-notes.md.
- Zephyr's pthread pools are per object, so Cyclone uses a native ddsrt sync backend there (`DDSRT_WITH_ZEPHYR` and the `nros_rmw_cyclonedds.cmake` TU swap move together). `k_mutex` is recursive, so a self-relock bug passes on Zephyr and hangs natively (issues 0371/0496). → platform-implementation-notes.md.
- NuttX spin uses `sem_timedwait` (a pthread condvar hangs). NetX Duo BSD `SO_RCVTIMEO` takes `nx_bsd_timeval*`, not `INT` ms. → platform-implementation-notes.md.
- smoltcp multicast joins the group address, not `0.0.0.0`; LAN9118 needs promiscuous mode in QEMU. → platform-implementation-notes.md.
- QEMU: `-icount shift=auto`; use `nros_tests::qemu::qemu_system_arm_cmd()`. → book-internals/src/testing/qemu-icount.md.
- XRCE: flush `uxr_buffer_request_data` immediately; reliable `STREAM_HISTORY ≥ 2`. → platform-implementation-notes.md.
- The Zephyr heap that runs out is `CONFIG_NROS_ZEPHYR_HEAP_SIZE` (the rlsf arena behind `nros_platform_alloc`), not `CONFIG_HEAP_MEM_POOL_SIZE` or the libc arena.
- The cyclonedds fork is pinned to the Cyclone ROS ships (0.10.5), not upstream (issue 0507); its carried commits are listed in book-internals/src/rmw/cyclonedds-fork-delta.md. Before believing a claim about the fork, `git remote prune origin && git fetch --unshallow origin`.
- A service server is a zenoh queryable, and so is a TRANSIENT_LOCAL publisher: `[param_services]` and `[lifecycle]` claim 11 slots against `ZPICO_MAX_QUERYABLES` = 8 embedded, and an action server costs four. Raise `CONFIG_NROS_MAX_QUERYABLES`; the rule is `nros_sizing_descriptor::transient_local_publishers_over` (issues 0460, 1378).

### Build, CMake and cargo

- [GL-0139](docs/guidelines/0139-one-target-dir-per-workspace-root.md) a cargo `--target-dir` serves one workspace root
- [GL-0140](docs/guidelines/0140-knobs-through-the-one-ladder.md) a knob is read through the one ladder, and its spellings are one registry row
- [GL-0141](docs/guidelines/0141-pool-floor-at-the-consumer.md) a pool's floor belongs to the consumer that names the knob
- [GL-0146](docs/guidelines/0146-configure-time-emitter-reconfigures.md) a configure-time emitter puts its tool in `CMAKE_CONFIGURE_DEPENDS`
- [GL-0147](docs/guidelines/0147-ament-inputs-compared-by-content.md) the ament install is a codegen input, compared by content
- [GL-0148](docs/guidelines/0148-whole-archive-libs-need-link-depends.md) a library linked through a raw `-Wl,` flag gets `LINK_DEPENDS`
- [GL-0149](docs/guidelines/0149-usage-requirement-conditions-on-consumer.md) a propagated usage requirement's condition is a property of the consumer
- [GL-0150](docs/guidelines/0150-cargo-from-cmake-passes-target.md) every cargo command CMake emits passes `--target`, host included
- [GL-0151](docs/guidelines/0151-builds-have-a-fixture-row.md) a build gets a fixture row, or derives its target dir from one
- [GL-0152](docs/guidelines/0152-no-rerun-on-path-env.md) never `rerun-if-env-changed` on a path variable; watch the content
- [GL-0145](docs/guidelines/0145-consumers-name-the-fixture-row.md) a consumer of a lane-built artifact names its fixture row
- [GL-0073](docs/guidelines/0073-cmake-dir-capture-cache-internal.md) a CMake module that captures its own directory uses `CACHE INTERNAL`
- [GL-0075](docs/guidelines/0075-case-normalize-cmake-enum-args.md) case-normalize enum-like CMake arguments first
- [GL-0153](docs/guidelines/0153-lockfiles-move-only-on-purpose.md) a lockfile moves only when a developer means it
- [GL-0056](docs/guidelines/0056-examples-are-boilerplate-free.md) copy-out examples are boilerplate-free
- [GL-0078](docs/guidelines/0078-nros-sync-owns-managed-cargo.md) `nros configure` owns a leaf's managed cargo config
- [GL-0079](docs/guidelines/0079-central-patch-universal-crates-only.md) only universal crates go in the central patch file

### Tests and interop

- [GL-0142](docs/guidelines/0142-dds-isolation-both-sides.md) pin both sides of a DDS pair to loopback, or neither
- [GL-0143](docs/guidelines/0143-ros2-queries-without-daemon.md) a graph-reading `ros2` query runs with `--no-daemon`
- [GL-0070](docs/guidelines/0070-native-sim-pairs-distinct-seed.md) give each process of a native_sim pair its own `--seed`
- [GL-0071](docs/guidelines/0071-no-clang-format-on-cmake-templates.md) never clang-format `cmake/templates/`

## Verification
Kani (bounded harnesses, `just verify-kani`) + Verus (unbounded proofs, `just verify-verus`).
Patterns + the `verify = true` footgun → [book-internals/src/testing/verus-verification.md](book-internals/src/testing/verus-verification.md).
