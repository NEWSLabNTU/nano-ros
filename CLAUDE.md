# nano-ros

Lightweight ROS 2 client for embedded RTOS (Zephyr, FreeRTOS, NuttX, ThreadX). `no_std`.

This file is a **router + agent practices + pitfall index**, kept short because it is loaded
every session. Design rationale lives in RFCs, operational detail in `AGENTS.md` and `docs/`.

**Docs convention — three numbered series, do not mix them:**
- **Design decision** → an RFC in [`docs/design/`](docs/design/README.md) (`NNNN-slug.md`,
  living docs; `Draft`→`Stable`→`Superseded`). Whole-system view = `ARCHITECTURE.md`.
- **Planned / in-flight work** → a phase doc in [`docs/roadmap/`](docs/roadmap/) (work items +
  acceptance; names the RFC it implements; completed → `archived/`).
- **Known bug / limitation / tech-debt** → an issue in [`docs/issues/`](docs/issues/README.md)
  (`NNNN-slug.md` + frontmatter; `status: open`→`resolved`/`wontfix`; resolved → `archived/`).
  Issues cross-link the RFCs/phases that inform or close them.

**When you learn something durable, file it in the right series above and add only a one-line
pointer here — never grow CLAUDE.md with design/impl detail.**

## Where things live

| You need… | Go to |
| --- | --- |
| Finalized whole-system design | [docs/design/ARCHITECTURE.md](docs/design/ARCHITECTURE.md) |
| A specific design decision (stable vs evolving) | [docs/design/](docs/design/README.md) — numbered RFCs |
| A known bug / limitation / tech-debt (troubleshooting) | [docs/issues/](docs/issues/README.md) — numbered issues (open) + `archived/`. Query with `just issues [--area X] [--id N] [text]` (~20 ms, offline); the generated list is `open.md`, a GITIGNORED build artifact so concurrent filings never conflict — never `git add` it (issues 0883/0884) |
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
| Phase history / current work items | [docs/roadmap/](docs/roadmap/) (active) + `archived/` |
| What do I type? | `just` with no args — the ~8 verbs, grouped by when you need them (phase-399). The 207 gates live in `just/check.just` behind `mod check`, so the verb is `just check <name>` and the recipe carries no `check-` prefix: `just check fast`, `just check leaf-lockfiles`. The old flat spelling is gone, with no forwarders. `just --list` is still everything |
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

- Tiers: `just check fast` (a docs-only diff needs only this); `just ci gate` = compile + unit, no fixtures; `just ci` = tier 1, host fixtures; `just ci matrix` = tier 2, 1-wise over platform/lang/rmw/kind, when the diff touches `packages/core`, codegen or `cmake/` (`just build-test-fixtures lane=tier2` builds it); `just ci matrix-nightly` = pairwise; `just ci full` = tier 3, pre-release. Which jobs CI runs on a pull request and which on the merge group: AGENTS.md "Where each tier runs".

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
- [GL-0061](docs/guidelines/0061-submodule-rebase-on-pull.md) rebase local submodule work when a pull moves its pointer
- [GL-0098](docs/guidelines/0098-submodule-pins-move-forward.md) a submodule pin moves forward only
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

One-liners; detail in the linked doc. (Many also captured in agent memory.)

- **After clone, run ONE of** `direnv allow` / `source ./activate.sh` / `source ./activate.fish`
  else `zpico-sys/build.rs` panics `"FREERTOS_PORT not set"`. Activate files are the env/PATH SSoT.
- **The router is ROS's `rmw_zenohd`; we ship none** (RFC-0075 / phase-362). It links the same
  `libzenohc.so` as the `rmw_zenoh_cpp` a ROS node uses, so it cannot drift from it — which a
  pinned vendored router did: issue 0609 measured `ros-humble-rmw-zenoh-cpp` 0.1.1→0.1.9 moving
  its zenoh 1.2.0→1.8.0 with our pin taking no part. **`third-party/zenoh/zenoh/` and
  `build/zenohd/` are GONE** — a doc naming either is stale. Resolve it with `nros_zenohd_bin`,
  start it with `nros_router_exec` / `just zenohd`, and TELL a user with `nros_router_hint`
  (prints the path-independent `ros2 run rmw_zenoh_cpp rmw_zenohd`); never spell the install path
  — gated by `check-zenohd-flag-invocations` (issues 0653/0654). Resolution order is
  `NROS_RMW_ZENOHD` → `AMENT_PREFIX_PATH` → `$ROS_DISTRO` under `/opt/ros`; PATH and a
  `/opt/ros/*` glob are deliberately NOT searched, because both return a router nobody chose.
  zenoh-pico is pinned at 1.10.1 (read `version.txt` in the submodule, not this line) at
  `packages/rmw/zenoh/zpico-sys/zenoh-pico/` — its wire is proto-stable across 1.x, so it
  interops with a newer ROS zenoh (issue 0291). Its Zephyr feature set compiles host-side in
  `check-zenoh-feature-off-compile` (issue 1021).
- **A router that RESOLVES is not a router that RUNS — `rmw_zenohd` loads whatever
  `libzenohc.so` the LOADER finds** (issue 0774). It links by SONAME, and
  `<prefix>/opt/zenoh_cpp_vendor/lib` is on `LD_LIBRARY_PATH` only when `setup.bash` (or
  `activate.sh`) was sourced; otherwise another `libzenohc.so` on the default loader
  path wins — on this host the `libzenohc` package (upstream zenoh-c, installed on
  purpose, not debris) — and a zenoh the router was not built against SEGVs mid-startup
  rather than failing to load. Two correctly installed zenoh-c builds coexisting is a
  SUPPORTED state, so pairing is the caller's job, not the host's. That took
  13 of 20 `check-required-features-tests` red on a host that HAS ROS, reporting only
  `signal: 11`. RFC-0075's drift through the loader instead of a pin. The fixture now
  pins the pairing itself (`paired_zenoh_library_dir`), so this no longer depends on the
  caller's env — but a bare `rmw_zenohd` you start BY HAND still does. And when asking
  who owns a `/lib/...` file, query the RESOLVED path: `/lib` is a symlink to `usr/lib`
  on merged-`/usr`, so `dpkg -S /lib/<f>` says "no path found" for a perfectly
  well-owned file — which is how this entry first called that library a stray.
- **A dist row carries a MEASURED `floor`, and `apt` may be per-release** (phase-447 D1/D2,
  RFC-0099 D5/D9). `host_key()` has no OS version, so `nros setup` compares the host with
  `floor = { glibc/glibcxx/macos }` BEFORE downloading and falls back to source with the
  reason; read the number off the artifact (`scripts/sdk/measure-dist-floor.py`), never off
  the runner. Gate `check-dist-floors` (ratchet). `apt = { default = [..], noble = [..] }` —
  TOML cannot hold `apt = [..]` beside `apt.noble`; `noble = []` means "not packaged there".
  Python reads it only via `scripts/lib/index_packages.py` (`entry.get("apt")` on a table
  iterates RELEASE NAMES).
- **The west manifests are DERIVED — `[zephyr_module.*]` in `nros-sdk-index.toml` is the
  module SSoT** (phase-447 F1, issues 1275/1282). A module is in `west.yml`'s allowlist iff
  its `lines` has `"3.7"`, `west-4.4.yml`'s iff `"4.4"`; `check-zephyr-module-allowlist`
  asserts both directions, and `nros setup zephyr --dry-run` prices the set. Edit the index,
  then mirror. The manifests stay COMMITTED (a `west init -m <url>` reads `west.yml` from a
  bare clone, before any `nros` exists). `hal_nxp`/`hal_nordic` left the allowlist
  (`hal_stm32` did too, then came back for the Nucleo-F767ZI twin, phase-524 W2); `hal_espressif` (275 MB) followed (issue 1282): no
  measured consumer, and Zephyr esp32 is UNSUPPORTED for now — bare-metal esp-hal is the path.
  Two things measured rather than assumed: **`west update` NEVER PRUNES**, so this reclaims
  nothing in an existing workspace and a reader who measures one sees no change; and a source
  grep finds no consumer for `mcuboot` either, but **sysbuild** resolves it
  (`<build>/sysbuild_modules.txt` names it) — which is why acceptance here is a BUILD, not a
  grep. Also: symlinking `zephyr` into a test topdir does NOT work — Zephyr resolves the west
  topdir from ZEPHYR_BASE's REAL path, so the build silently used a different workspace's
  manifest; `cp -al` (git never writes in place) gives real dirs at no disk cost.
- **Zephyr merges Kconfig fragments LAST-WINS, so a leaf value a later fragment
  also sets is DEAD** (issue 0876). `CONFIG_HEAP_MEM_POOL_SIZE=0` in the c/talker
  conf was measured on mps2/an385 — where `packages/boards/nros-board-mps2-an385-zephyr/prj.conf` merges
  after it and sets `131072`, so it changed nothing there — and its only live
  effect was making every native_sim talker image fail to COMPILE
  (`nsos_sockets.c` asserts `> 0`; Zephyr's own offloaded-socket driver
  `k_malloc`s per socket, so "nothing allocates from the kernel heap" is a claim
  about the WHOLE image, not about nano-ros). Gate: `check-kconfig-overridden-values`
  (a ratchet — shared board fragments are legitimately an override layer).
  **Whether a leaf's `boards/<board>.conf` is merged depends on the ROAD, not the
  file** — Zephyr picks it up only when `CONF_FILE` is UNSET (or names a single
  `prj_<x>.conf`; `configuration_files.cmake`), and the fixture lane sets it. So a
  per-BOARD fact does not go in a leaf's `boards/` file: native_sim's network
  (NSOS) is the `nros-nsos` SNIPPET, named by the board package
  (`[board.zephyr] snippets`) and added to `SNIPPET` by the module hook, which
  applies on every road and every Zephyr line (issue 2157 — it replaced 35
  copies, all naming 3.7's TAP symbol). Without NSOS native_sim boots onto the
  TAP driver and segfaults (`eth_posix: Cannot create zeth` — issue 2140). Gate:
  `check-nsos-single-source`. Read the build's own `Merged configuration` lines
  before editing a conf; a fix in the wrong file changes nothing and looks like
  it should.
  **And a nano-ros knob is never authored in a conf file at all** (phase-481,
  RFC-0098 D10/D11): the image's `system.toml` states the RMW, endpoint, domain
  and every `env` knob, and the module renders it LAST, so a `CONFIG_NROS_*` line
  in a leaf conf is overridden by construction — dead, or a second source that
  disagrees. Gate: `check-leaf-conf-nros-knobs` (empty baseline). An image picks
  its Zephyr-native fragment with `conf = ["prj-<rmw>.conf"]`; a leaf with several
  images builds one with `-DNROS_IMAGE=<id>`, which STICKS in the cache like `-b`.
- **A column-0 line inside a `just` recipe or a YAML `run:` block is parsed as
  SYNTAX, not as text** — so a heredoc is unusable there (its terminator must be
  at column 0), and `just`'s own body-dedent then fights any `sed` strip added to
  compensate. Use `printf` with one argument per line, indentation inside the
  quotes. Cost four separate failures in one day, each with an error naming
  something else (`unknown start of token '—'`, `expected ':'`, YAML
  `could not find expected ':'`).
- **A generated file that is COMMITTED and touched by every PR serialises the
  merge queue** (issues 0883/0884) — `docs/issues/README.md` was the only
  conflicting path in three of five open branches, so one merge ejected the rest.
  A custom merge driver cannot fix it: GitHub rebases queue entries SERVER-SIDE,
  where `.gitattributes` drivers do not run.
- **A status you mean to INSPECT dies at the assignment under `set -e`** (issue 1249) —
  `out="$(cmd)"` then `rc=$?`/`[ -n "$out" ]` never reaches the handler; write
  `rc=0; out="$(cmd)" || rc=$?` or `if out="$(cmd)"; then`. Two same-day defects (PR #780's
  fixture build, PR #798's `pre-push`, each silent). Gate: `check-set-e-bare-assignment`.
  **The sibling one construct over is a `$(…)` in ARGUMENT position, and that gate cannot
  see it** (issue 1466, measured: its one `ASSIGN` regex needs `var="$(` at statement
  position, so `scan_text` over the real offender returns `[]`). `apt-get install -y
  $(prereq-packages.py …)` discarded the script's status and `apt-get` with zero packages
  exits 0, so a `ModuleNotFoundError` traceback printed three lines above `0 newly
  installed` and the step went GREEN — a whole `live-peer` lane ran without clang. The
  idiom was PRESCRIBED by `check-workflow-indexed-apt`, remedy text and passing fixture
  both, which is why fixing the four sites alone would have re-created it; that gate now
  refuses it at every call site of the helper it names (workflows AND `just` AND
  `scripts/`, because `ci.just` reached the same swallow through a missing `-e`). Write
  `if ! pkgs="$(…)"; then … exit 1; fi` — fatal with or without `set -e`. A blanket
  argument-position rule was measured and NOT written: 742 candidates, ~123 in-repo, i.e.
  an allowlist instead of a rule.
- **A script a git hook reaches must clear the inherited git environment first**
  (issues 0986/0988). `GIT_DIR` & co. override BOTH a path argument and
  `git -C`, so `git init "$tmp/x"` in a selftest builds nothing and instead
  writes `core.bare=true` into the CALLER's config and stages the selftest's
  invalid gitlink into its index — from `pre-push`, the hook whose job is
  refusing bad submodule pins. One spelling:
  `scripts/lib/git-hook-env.sh`'s `nros_clear_inherited_git_env` (list from
  `git rev-parse --local-env-vars`, so it cannot drift; four hand-written copies
  already had). **It does not reproduce by hand and it is self-masking** — an
  interactive shell has no `GIT_DIR`, and from run 2 the hook dies at
  `rev-parse --show-toplevel` before reaching the cause, so it reads as a broken
  repo rather than a bad script. Measured: an ordinary `git push` sets only
  `GIT_PREFIX`; a push **from a linked worktree** sets `GIT_DIR` — which is how
  parallel agent sessions work here, and that gitdir's `index` is live state.
  Gate: `check-hook-repo-side-effects` (runs the hook and every `git init`-ing
  script under both environment shapes against a victim repo compared byte for
  byte, mtimes included — a hook that rewrites a tracked file re-stales every
  fixture). **The rule is about repository side effects, not about bash**: the
  gate read `scripts/**/*.sh` only until 2026-09-08, and all 4 Python gates that
  build a repo measured DIRTY — including the one that cleared BY HAND, 4 of
  git's 16 names, leaking `GIT_OBJECT_DIRECTORY` into the victim's object store.
  The Python spelling of the helper is `scripts/lib/git_hook_env.py`, same
  function name; popping some `GIT_*` variables is never what earns the credit.
  **A gate may only assert on a repository IT BUILT** (issue 1465). The
  end-to-end hook run used the real worktree as its cwd and sha1'd
  `--git-path config`, which in a linked worktree is the MAIN checkout's —
  shared by every agent session — so a concurrent `just setup-hooks` made the
  fast line print 0986's "it is live right now" about a second terminal.
  Attribution cannot come from an authored key list or a lock; it comes from
  the subject. The cwd is a `--local --shared` clone built per run inside the
  victim dir (`run_probe … @checkout`), with uncommitted tracked edits
  overlaid so it probes what you are EDITING, and the assertion got STRONGER:
  the whole repo byte for byte instead of one file's sha1, for +3.7 s.
- **An inherited absolute path outranks the checkout you are building, and a
  linked worktree inherits 24 of them** (issue 1280). Every path-valued
  variable here resolves ENV-FIRST — which is how a real out-of-tree SDK gets
  used — so a worktree build compiled the MAIN checkout's FreeRTOS/ThreadX/
  NuttX/platform sources and headers, reconfigured its NuttX kernel, and sent
  four `check::build` gates' fixtures into its `build/`: those gates RAN and
  measured the wrong tree. The discriminator is not "is the variable set", it
  is where the value points — **outside any checkout → KEEP** (the reason
  env-first exists), **a DIFFERENT checkout → RE-ROOT here**, this one → keep.
  ONE rule, `scripts/lib/checkout-paths.sh`, reached by `just/sdk-env.just`
  through `scripts/lib/reroot-checkout-path.sh` and by every `build.rs`
  through `nros_build_paths::reroot_foreign`; "which checkout" is
  the marker walk, never `.git` — a worktree's `.git` is a FILE (issue 1336).
  **The `just` side was a LEXICAL PREFIX REWRITE, which is not the rule**
  (issue 1391): an agent worktree at `<main>/.claude/worktrees/<id>` NESTS, so
  the parent's root is a strict prefix of the worktree's, "keep" and "re-root"
  become the same lexical test, and the rewrite fired on the DEFAULTS — 9 of 21
  exports came out doubled and surfaced as `fatal error: nros/platform.h: No
  such file or directory`, i.e. as a missing source file rather than a broken
  environment. Only the DEEPEST owning checkout separates the two rows, which is
  per-VALUE and no prefix can answer it. Gate: `check-inherited-checkout-paths`,
  whose probes built synthetic checkouts SIDE BY SIDE only (the 0196 reach gap)
  and now run in both shapes.
- **Nothing may MODEL git's layout — ask `rev-parse --path-format=absolute
  --git-path <n>`** (issue 1336, which absorbed 1306). `build.rs` watched
  `root.join(".git/index")` behind an `exists()` guard that fails OPEN, so in
  every agent worktree the CLI source stamp had NO watch: after a commit
  `setup-cli` reported `built:` forever while `check cli-fresh` stayed STALE,
  clearable only by `touch build.rs`. Six siblings, two of them live — the
  0986 config-side-effect assertion in `check-hook-repo-side-effects` was
  VACUOUS in a worktree (`--git-dir` there has no `config`), and
  `submodule-pins-check` read the MAIN checkout's submodule store. A `.git`
  existence test asks `exists()`/`-e`, never `is_dir()`/`-d`: a submodule's is
  a file too. Gate: `check-git-dir-layout-assumptions`, whose self-test builds
  both checkout shapes rather than asserting the rule.
- **A count is only as scoped as the tool that produced it** (issue 1565). Asking
  "what does this tree contain" with `find` answers a DIFFERENT question, not
  merely a slower one: it walks into `.claude/worktrees/*` — 19 of them here,
  each holding another agent's build output — and straight through gitlinks into
  the 20 submodules. Measured the same day in both directions: `find` reported 19
  generated declared-QoS headers where `git ls-files` reports 1 (18 were other
  agents'), and 44 `*.contract.yaml` against 17 tracked, the 27-file gap all
  inside `play_launch`. Two people counted two repositories and each was
  internally right. Use `git ls-files` / `git grep` for what the tree HOLDS;
  scope a `find` for untracked artifacts to a BUILD dir, never to `.`,
  `examples/` or `packages/`. `check-no-tracked-file-find.sh` already forbids
  `find`ing a tracked file, but only for SPEED (570x, I/O-starved) — do not widen
  its allowlist for this, because a `.contract.yaml` can legitimately be
  untracked (`nros sync` synthesises one into a generated dir) and a gate that
  demands an impossible fix gets disabled. For untracked artifacts, ad hoc:
  `python3 scripts/lib/repo_walk.py PATTERN…` (stops at every nested repo —
  worktree or submodule). Gate: `check-repo-root-walk-scope` (a committed walk
  FROM the checkout root names `.claude` or goes through that helper).
- **A red CI lane answers one of two questions and they look identical** — the
  lane RAN and the code is broken (a verdict), or it never ran (no verdict). A
  uniformly-red lane has NO signal capacity: a regression landing in it looks
  exactly like yesterday's failure, which is how issue 0876 rode in while the
  nightly's own `c/talker` cell reported `failure` before and after. `just
  nightly-triage` classifies by which STEP failed and flags cells red across a
  whole window; `just queue-triage` does the same for merge-queue ejections
  (INFRA vs MINE). **A lane with an ordered pipeline needs one axis more — HOW
  FAR did it get** (issue 1158): tier 2's eight runs to 2026-09-06 all said
  `failure`, 0 reached the cells, and they split 5 provisioning / 3 build. `just
  matrix-triage` prints that per run; `run-matrix.yml` names the stage in the
  `coverage` job's own check-run NAME, so `gh run view` answers it without a log.
  Gated by `check-lane-stage-reporting` — the step→stage map is AUTHORED, so a
  renamed step drifts it in the safe-looking direction.
- **A self-hosted runner IS a container, so a missing dependency is an IMAGE fix,
  never a host `apt install`** (issues 1457/1482). The running container is
  `--cap-drop ALL` non-root and `runner-provision.sh` never sudoes, so the
  Dockerfile `runner-container.sh` GENERATES from `nros-sdk-index.toml` is the only
  producer of a system package — and apt-vs-pip is measured INSIDE the image, not on
  the box that generated it. Loop (`--build`/`--run`, then `runner-doctor.sh`) →
  [multi-agent-ci-workflow.md](docs/development/multi-agent-ci-workflow.md)
  "A missing dependency on a self-hosted runner is fixed in the IMAGE".
- **A gate that WORKS is not a gate that RUNS, and the scope of "runs" is the
  whole `ci gate` lane, not just `just check` names** (issue 1226).
  `fixture_rows_all_modeled_by_matrix` caught a `fixtures.toml` row with no
  `matrix::CELLS` cell instantly and correctly — but it lives in
  `test-lane-contracts`, which NO workflow ran on any event, so nothing between
  the commit and its merge asked, and the lane CLAUDE.md tells everyone to run
  before every push sat red on `main` for two days with each contributor
  triaging somebody else's red first. `check-default-gates-run-somewhere` (issue
  1040) is the rule; its SCOPE was `just check` names, which is narrower than
  the rule (the 2026-07-28 audit shape). It now covers every step of `ci gate`
  too, READ from the `ci` lane's own listing (`check-gate-lists.py --lane-steps
  ci`, phase-584) so it cannot go stale toward OK. Corollary
  for the failure TEXT: index tuples are not a diagnosis — the orphan message
  used to be `[(1, 2, 1, true)]` and cost a hand-decode against three tables;
  name the cell to write and the row that wants it.
- **`--is-ancestor` answers NO for two reasons and only one is about the
  commits** (issue 1476). Truncation manufactures FALSE NEGATIVES: a shallow
  clone grafts its tip parentless, so a commit that IS on main reads as "not an
  ancestor of HEAD". `check-roadmap-commit-refs` printed exactly that about
  three commits on main and stopped tier 2 and the tier-2 nightly in a
  DOCUMENTATION gate. It already had a shallow guard — covering the other
  negative, `cat-file` — and the guard could not fire, because the objects were
  PRESENT: the tier-2 runner is self-hosted, `git clean -ffdx` removes files and
  never objects, so each `--depth=1` fetch leaves the previous run's tip in a
  workspace that persists. A fresh `--depth 1` clone would have skipped
  correctly; the workspace's own memory is what turned a skip into a verdict.
  One spelling, `scripts/lib/git_history.py` + its shell twin — a positive
  counts from any clone, a negative from a truncated one is NOT VERIFIED
  (issue 1043's third outcome, reported through the `nros_check_skip` ledger).
  Gate: `check-ancestry-truncation`. Priced, not preferred: `fetch-depth: 0` is
  49 s / 998 MiB / 12,413 commits against the lane's measured 1.7 s, on EVERY
  lane since `check fast` runs in all of them — and a targeted fetch cannot
  work at all, since proving ancestry needs the PATH, not the endpoints.
- **0196 runs the OTHER way too: a reach WIDER than the rule is a false report,
  and the fix is to derive the subject — never to widen the declaration** (issue
  1452). `check-dist-runtime-deps` asked "what must be present for this tool to
  RUN" and measured "what does any `.so` in its tree name", which agreed until a
  dist bundled a CPython: on arm64 its `lib-dynload/` plug-ins made `just doctor`
  RED over 12 sonames, and declaring two of them (`libssl.so.1.1`, unobtainable
  on jammy) would have made RFC-0099 D1 REFUSE the whole cross toolchain. Scope
  is now the `DT_NEEDED` closure of the dist's PROGRAMS — **not** its index
  `front`/`smoke` rows: those name a release job's smoke command (2 of ~40
  binaries), and rooting a gate in a hand-authored field re-creates one level up
  the "only as complete as whoever wrote it" problem it exists to answer. Two
  things measured, both against the reading: openocd's `libftdi.so.1` is a
  program `DT_NEEDED`, not a dlopen, so narrowing keeps the catch this gate
  earned its keep on; and `ldd` cannot be trusted for the transitivity — on
  `xrce-agent` it stops at `... => not found` and loses two REAL OpenSSL needs
  three links down. What it now misses is written down: a required dlopen'd
  plug-in's deps (`liblto_plugin.so` is one of 88 such objects in the store),
  reported as a NOTE rather than silently, with `--include-unreached` restoring
  the old measurement.
- **rustdoc has TWO scopes, and `RUSTDOCFLAGS=-D warnings` is what makes the wider
  one answer at all** — `just check rustdoc-links` (the six DEPLOYED crates) +
  `just check rustdoc-workspace` (every other member, DERIVED). `cargo doc` exits
  0 over a warning, and workspace-level deny reaches only crates that opted in.
  → issue 1116 (archived) / phase-452 W4.
- **Rust edition 2024:** `unsafe extern "C" {}`, `#[unsafe(no_mangle)]`, explicit `unsafe {}` in
  `unsafe fn`. `nros-c` keeps `#![allow(unsafe_op_in_unsafe_fn)]`.
- **No POSIX-style Rust ctor sections on Zephyr/native_sim/RTOS** — backend registration is an
  explicit call: C/C++ via `nros_cpp_init` → strong `nros_app_register_backends`; pure-Rust via
  `zephyr_component_main!` (calls the hook + cfg-gated direct `register()`). A pure-Rust image
  needs the REAL backend dep (`rmw-zenoh = ["dep:nros-rmw-zenoh"]`) — and a direct reference,
  or rustc's staticlib DCE drops the dep's `#[no_mangle]` export (symbol in the rlib, absent
  from the `.a`; nros-c's FORCE_LINK class). → issues 0155/0163 (archived).
- **Rust `std::println!`/`eprintln!` KILLS a Zephyr native_sim image — use `nros_log`** (issue 0589).
  `zvfs_write(1, …)` dispatches to `stdinout_write_vmeth`, which calls `zvfs_write(1, …)` again;
  `k_mutex` is recursive, so it exhausts the stack instead of deadlocking and the image dies with
  no message. Armed in EVERY native_sim image (identical Kconfig in cells that pass), fires only
  when a Rust std stdio call is finally reached — so a diagnostic makes an error path LESS
  informative. C `printf` is safe (picolibc console hook, not the POSIX fdtable), which is why it
  stayed latent. Write `nros_log::log_error!(nros_log::get_logger("<crate>"), …)`: it lands on
  `LOG_ERR`/`printk`, never fatal, and reaches `no_std` targets that every `cfg(feature = "std")`
  arm silently skipped. Do NOT gate the CALL SITE on `not(platform-zephyr)` — that was the
  workaround, and it discards the information exactly where a return code is all you get. Gated by
  `check-no-std-stdio` (`just check`), which forbids `std::`-qualified stdio in a `#![no_std]`
  crate's `src/`; a bare `println!` there is a board's own console macro, not this hazard.
- **A hosted STL include in an nros-cpp header needs BOTH probes, and each alone is
  measurably wrong** (issues 0112 + 1240). `__STDC_HOSTED__` alone: a hosted compiler can
  run `-nostdinc++` against Zephyr's minimal libcpp and have no `<string>`. `__has_include`
  alone: under `-ffreestanding` a FULL libstdc++ HAS `<string>` and opens it with
  `#error "This header is not available in freestanding mode."` — so the file exists and
  including it is a hard error, which is how GCC 16 made `just check cpp` unrunnable with
  ~200 errors, none in our code (the `-Wtemplate-body` tag and the `shared_ptr` reports were
  a CASCADE off one `#error`; `-isystem` and `-Wno-template-body` were both measured and
  clear 0 and 6 of 15). One spelling:
  `#if defined(NROS_CPP_STD) || (defined(__STDC_HOSTED__) && __STDC_HOSTED__ && __has_include(<hdr>))`.
  Do NOT gate on `NROS_CPP_STD` alone — **nothing that ships defines it**, so that removes the
  surface from the hosted build too (`nros.hpp` did it to `<chrono>` and corrected it two days
  later). Gate: `check-cpp-freestanding-includes`, which since 1240 refuses an `#if` naming the
  token whose live arm asks only `__has_include`.
- **Domain ID:** compile-time on embedded (Kconfig / per-example `config.toml`), runtime env on
  native via `nros_tests::unique_ros_domain_id()`. `CONFIG_NROS_CYCLONE_DOMAIN_ID` defaults to
  `NROS_DOMAIN_ID` — never pin it to a literal in confs (the phase-180 split-brain silently ran
  every cyclone image on domain 0). Cyclone fixture pairs bake distinct domains (50–58) for
  parallel SPDP. → issue 0161 (archived), platform-implementation-notes.md.
- **`zpico_spin_once` on multi-threaded platforms uses `z_sleep_ms()`, not `select()`** (else
  `Promise::wait()` burns its budget in ~39 ms). → platform-implementation-notes.md.
- **FreeRTOS:** IP-seeded `srand()`; poll-task priority ≥ 4; manual action server needs
  `try_handle_get_result()`. → platform-implementation-notes.md.
- **FreeRTOS on an A/R-profile port (Cortex-R52 boards): `configUSE_TASK_FPU_SUPPORT 2`,
  else hard-float tasks clobber each other's d-registers** — and it does not look like an
  FPU bug (Cyclone stamped events `tsched = 0` and went silent after discovery). `configFPU_D32`
  goes on `freertos_config`, never in the header (`portASM.S` cannot see it). → issue 0997
  (archived), gate `check-freertos-fpu-context`.
- **The executor arena is NOT on the task stack, and has not been since phase-271** —
  three documents, a build-script comment and a RUNTIME advisory string said it was,
  for five phases (corrected phase-392 W6). `Executor` holds `arena: &'s mut
  [MaybeUninit<u8>]`, a slice borrowed from caller-supplied backing, so **placement is
  the CALLER's**: all 34 C `rclc_executor_t` objects are file-scope statics, C++ uses
  `Node::GlobalStorageHolder<0>::storage`, and every RUST board reached an `alloc`
  convenience constructor that `Box::leak`ed it — **invisible to `mem-report`, which
  reads symbols**. The Rust arm is a named `.bss` static now
  (`nros_node::executor::backing::EXECUTOR_BACKING`, RFC-0002 § 4.4b); a sched-task boot's
  SPAWNED sched tasks take slots of the entry's `.bss` `SchedTaskExecutorBacking` (issue 1571), so
  the heap arm survives only for an ad-hoc second `Executor::open` and an entry sized
  past the default.
  It is a MOVE, not a saving — the same bytes leave the allocator arena
  (`CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE` / heap_4) and become linker-visible, so never
  report the `.bss` growth without subtracting the heap requirement it replaces.
  **The subtraction is STATED, never measured** (issues 1145 + 1171): a Zephyr image
  that lowers its arena sets `CONFIG_NROS_EXECUTOR_BACKING_U64S` and pays back exactly
  `8 x` it, because the DERIVED size is knob- AND target-dependent (87,256 B on
  mps2_an385 vs 88,328 B on native_sim/native/64 for ONE conf), so a subtrahend copied
  from `nm` drifts on the next knob move and was never right for both boards.
  **Zephyr's arena half is retired** (issue 1611: since 1324 no Rust byte reaches
  picolibc's arena, so no conf lowers it; the gate refuses the old marker).
  Gate: `check-executor-backing-arena-pairing`; a statement below what the executor
  needs is a compile error naming the knob — and, since that fails only in an image
  no merge lane builds, `node-std-tests` checks it against the MEASURED default (issue 1284).
  The companion stale number: `APP_TASK_STACK` was deleted in phase-76, and the
  `app_stack_bytes` that replaced it was **384 KiB by bisection** until issue 1146
  MEASURED it — `uxTaskGetStackHighWaterMark` at the end of the register pass, 8
  in-tree FreeRTOS images, worst peak **36 152 bytes**. Default is **128 KiB** now,
  charged PER TASK (a sched task with `stack_bytes = 0` gets it too), and every image
  PRINTS its own peak at boot so the next person reads it instead of copying it.
  Two things the run corrected that reading could not: `Executor::open` costs
  **8 952** bytes, not the "over 160 KiB" three documents claimed; and an
  undersized stack lands as `*** MALLOC FAILED ***`, NOT as
  `*** STACK OVERFLOW ***` — heap_4 hands out the stack, so the overflow reaches
  the next block header before `configCHECK_FOR_STACK_OVERFLOW 2` gets a context
  switch. The C/C++ carrier's 512 KiB mirror stays: its C half measures 18 176,
  its C++ half was never measured, and one number serves both. The C++ half now
  BUILDS — issue 1187 was closed by 1240's both-probes gate, measured on the
  pinned arm-none-eabi 13.2 (six `cpp_*` FreeRTOS images link) — so the C++
  number is available to take, and has not been taken.
- **Sched task and transport priorities land in ONE scheduler — they now share ONE vocabulary,
  RAW FreeRTOS (issue 0623, FIXED).** `FreertosScheduling`'s `zenoh_read_priority` /
  `poll_priority` are raw `0..configMAX_PRIORITIES-1`, the same
  units `[tasks.*.freertos] priority` is written in. Shipped defaults: app **3**,
  transport band **4/4** — transport above the app, no collision. The normalised 0–31
  scale WAS the defect (a sched task written as 5 against a transport reading "16" was above it,
  not below); `to_freertos_priority` survives as THE single conversion for anyone still
  supplying normalised values, and nothing in the default path calls it. Do NOT "just
  lower the read task below the sched tasks": that is the config that starved the RX drain and
  froze `rt-eval`'s island 1–3 s on lwIP retransmission. Both orderings are legitimate;
  choosing by accident is not. Boot prints `report_sched_tasks_above_transport` when a sched task meets
  the band floor (`min(read, poll)`; no lease task since zenoh-pico 1.10, RFC-0110 D2). Same defect phase-364 W5 fixed one layer down
  in the platform ABI.
- **AUTHORED-vs-DERIVED precedence is per FACT, never per TABLE, and it has ONE
  predicate** — `nros_orchestration_ir::derive::placement_is_unauthored`, asked by
  `codegen-system`, `codegen entry` and `nros::main!` (issue 1426). Three sites spelled
  it themselves as `model.execution.tasks.is_empty()`, which asks about the whole
  `[tasks.*]` table where the rule is about one sched task's placement for one target: so one
  component binding to one authored `[tasks.ctrl.zephyr]` disabled the derivation for
  every OTHER node, and three nodes with 30/10 Hz contracts sat on the synthesised
  default sched task at Zephyr priority **0**, above the transport that feeds them (1427's
  inversion through the guard, not the allocator), silently. Rules: an authored
  `[tasks.<n>.<rtos>]` wins and is REPORTED when it displaces a rank
  (`DerivedSchedule::shadowed` → stderr + `nros-plan.json`); a sched task with **no platform
  sub-table at all** is an ALLOCATION REQUEST (RFC-0079 — that is also how a
  `group_tasks` binding gets a name to reference without a new `[tasks.*]` key, which
  rlm's `deny_unknown_fields` `SchedTaskDef` would refuse); sub-tables for OTHER boards and
  not this one stay a refusal; an unbound group gets `derived-<node>`. A named sched task gets
  ONE priority (most urgent member) plus a `Degradation` when members disagree.
- **Zephyr POSIX:** raise `CONFIG_MAX_PTHREAD_MUTEX_COUNT` (zenoh-pico needs ~8+; default 5 fails
  with -80). → platform-implementation-notes.md.
- **Zephyr's pthread mutex/cond pools are per-OBJECT, so a mutex-per-entity library makes them a
  cap on WORKLOAD size** — cyclone (3 per writer + 1 per addrset) exhausted 16384 slots joining a
  40-participant Autoware graph and died as an anonymous `abort()` 20 s later (issues 0371/0496).
  Cyclone on Zephyr now uses a NATIVE ddsrt sync backend (embedded `k_mutex`/`k_condvar`, zero
  pool slots): `DDSRT_WITH_ZEPHYR` picks the types, `nros_rmw_cyclonedds.cmake` swaps the TU —
  **both halves move together or the layouts disagree.** NOTE `k_mutex` is recursive where a
  pthread NORMAL mutex deadlocks, so a self-relock bug hangs natively and passes on Zephyr.
  → platform-implementation-notes.md.
- **Zephyr zsock serializes send/recv per-fd:** `Z_CONFIG_SOCKET_TIMEOUT` must stay 100 ms (5 s
  starves tx → lease death, silent session drop); intra-image pub→sub needs
  `Z_FEATURE_LOCAL_SUBSCRIBER=1`. → platform-implementation-notes.md (issues 0129/0139).
- **On a host-sim RTOS board (threadx-linux, freertos-posix) a HOST library's own threads
  (Cyclone's) are not kernel threads — never let them enter a kernel service.** On threadx-linux
  one call leaks the port's `_tx_linux_mutex` and the kernel wedges in ~2 s; the platform seam
  now routes/refuses them (`nros-platform-threadx/src/threadx_context.h`). → issues 1750, 1237, 1769.
- **NuttX spin uses `sem_timedwait`** (pthread condvar hangs). → platform-implementation-notes.md.
- **NetX Duo BSD `SO_RCVTIMEO` takes `nx_bsd_timeval*`, not `INT` ms** (deadlock otherwise).
- **A task's `stack_bytes` is a FLOOR the PORT raises, never a size the caller can get right**
  (issue 0667). Every port's minimum differs — `PTHREAD_STACK_MIN`, `configMINIMAL_STACK_SIZE`,
  `TX_MINIMUM_STACK` — and on POSIX it differs by ARCHITECTURE (16384 on glibc/x86_64, 131072 on
  glibc/aarch64), so no portable caller can name a legal number. Refusing a below-floor request
  killed `Executor::signal_fd()` on every Linux host for two phases (the worker asks 8192);
  FreeRTOS/ESP-IDF/ThreadX had the quieter form, forwarding it to a task that overflows later.
  Same "ask, do not assume" as the storage probes (0570). Zephyr honours none of it and says so.
  → platform-implementation-notes.md.
- **smoltcp multicast:** join the GROUP addr, not `0.0.0.0`; LAN9118 needs promiscuous in QEMU.
  → platform-implementation-notes.md.
- **QEMU:** `-icount shift=auto`; use `nros_tests::qemu::qemu_system_arm_cmd()`. →
  [book-internals/src/testing/qemu-icount.md](book-internals/src/testing/qemu-icount.md).
- **Embedded Cyclone:** transient samples use `ddsrt_{malloc,calloc,free}`, never libc — RTOS heap
  is separate. → [docs/reference/cyclonedds-known-limitations.md](docs/reference/cyclonedds-known-limitations.md).
- **The cyclonedds fork is pinned to the cyclonedds ROS SHIPS (0.10.5), not upstream** — an image
  must speak the same Cyclone as the host's `rmw_cyclonedds_cpp`, so upstream `master` (11.x) is not
  a rebase target and an upstream PR cannot retire the delta before a distro migration (issue 0507,
  same drift class as 0609). The carried commits (no count here: it drifted) are enumerated in
  [book-internals/src/rmw/cyclonedds-fork-delta.md](book-internals/src/rmw/cyclonedds-fork-delta.md) — add a row
  there when the fork gains one. Before believing ANY claim about what the fork carries, run
  `git remote prune origin && git fetch --unshallow origin`: stale remote-tracking refs and the
  shallow default checkout each make the pin read as unfetchable, which cost time three times.
- **XRCE:** flush `uxr_buffer_request_data` immediately; reliable `STREAM_HISTORY ≥ 2`.
  → platform-implementation-notes.md.
- **The Zephyr heap that runs out is `CONFIG_NROS_ZEPHYR_HEAP_SIZE`, not the one a conf
  usually sizes** (phase-391 W3; 0163 archived). Both zenoh-pico's `z_malloc` and Rust's
  `__rust_alloc` go through `nros_platform_alloc`, an rlsf arena in `nros-platform`'s
  `zephyr_heap.rs` (Kconfig default 65536) — so `CONFIG_HEAP_MEM_POOL_SIZE` and
  `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE` size heaps those allocations never touch. The older
  advice here, "the Rust allocator is picolibc `malloc`", predates phase-391 W3 and points at
  the wrong knob. An INFALLIBLE Rust allocation that fails reaches std's OOM handler, whose
  stderr write is issue 0589's `zvfs_write` recursion — a stack overflow with no message, and
  no stable toolchain lever re-routes that hook. So an entity-creation allocation with an error
  return goes through `nros_rmw::fallible::try_box` and returns `BAD_ALLOC` (issue 1551, which
  lists the sites still excluded); `CONFIG_NROS_HEAP_EXHAUSTION_IS_FATAL` halts on the rest.
- **The SDK store ACCUMULATES, so a stale Corrosion can shadow the pin you just installed**
  (issue 0500) — `find_package` takes the FIRST prefix that resolves, and both provisioning
  paths print success either way. The fix is NOT newest-first: every store path is
  CONSTRUCTED as `<store>/<tool>/<pin>` from `nros-sdk-index.toml`, never enumerated, since
  the store is shared between checkouts and "newest" is then a sibling's pin (issue 1546;
  `check-sdk-store-not-enumerated`). Corrosion `< 0.6.0` shares one
  `cargo/build` across workspace roots ⇒ duplicate `#[no_mangle]` ⇒ `mixed` cannot link.
  **Read the host configure's `nano-ros: Corrosion <ver> via <origin>` line — never infer the
  version from having run the installer** — the ordering gate that used to back this
  was retired with the globbed prefix (phase-365 W3a), so the printed line is the only
  evidence. And READ IT: the resolver's PATH fallback could not fire for two phases
  (`find_program` no-ops on an already-defined var), so every host configure that did not
  pass `-D_NANO_ROS_CODEGEN_TOOL` — which is the book's documented user flow — cloned
  Corrosion from git and FAILED OFFLINE while the store held it. Gate:
  `check-cmake-find-program-shadowed` (issue 0726).
- **A cargo `--target-dir` serves exactly ONE workspace root (issue 0616)** — `-C metadata`
  includes the path SPELLING a crate was reached by (a member is recorded relative to its
  root, an external path dep absolutely), so two roots sharing a directory get two units of
  every shared crate, identical in features/deps/profile and differing only in the `path`
  fingerprint field. `nros-platform` holds the tree's one `#[global_allocator]` (0594), so
  both copies define it, and a TRANSITIVE lookup (no `--extern`, only `-L dependency=`) may
  bind either — the failure is intermittent while the cause is permanent. `cargo tree` cannot
  see this: it reports ONE workspace. Sharing never bought anything — units keyed by that
  spelling can't be reused across roots. Derive the dir from `cargo locate-project
  --workspace`, never a path-prefix test (`packages/cli` is a separate workspace INSIDE the
  repo); a second root claiming a claimed dir is a host-configure FATAL_ERROR. Same class as 0500
  one lane over (Corrosion sharing `cargo/build` ⇒ duplicate `#[no_mangle]`); `mixed` is the
  entry that catches it both times.
- **A Kconfig knob reaches the Zephyr C lane and NOT the RUST one** — `nros_cargo_build.cmake`
  publishes knobs with `set(ENV{…})`, which only touches the configure-time process; the C lane
  re-bakes them into its command (`cmake -E env`), zephyr-lang-rust's `rust_cargo_application`
  builds its own and inherits nothing. So every Zephyr Rust image compiled crate DEFAULTS
  whatever Kconfig said — and when the two halves disagree it is also an 0135 ABI split
  (`MAX_QUERYABLES` 16 in the cmake TU, 8 in the cargo one). **ONE ladder, and the sources are
  INPUTS to it** (phase-468 W4): `nros_zephyr_build::knob("<ENV>")` + `.rung()` / `.strict_env()`
  / `.resolve(builtin)`; every spelling of a knob (canonical `NROS_<id>`, deprecated `ZPICO_*`,
  its Kconfig symbol, its TOML key) is ONE row of the knob registry,
  `packages/tooling/nros-zephyr-build/knobs.toml` (RFC-0103 D2b, phase-484 W5a) — edit it and run
  `scripts/gen-knob-registry.py`; `KCONFIG_PAIRS` is now its generated view. Per-crate `KCONFIG_KNOBS` tables are gone, and with
  them 1233's "keep them in sync". The gate NARROWED to what a reader cannot express: coverage of
  the cmake list, and the pairing HARVESTED from `_nros_resolve_knob(<ENV> "${CONFIG_<SYM>}")`
  (51 of them, both directions — a wrong row was as invisible as a missing one). Its coverage
  harvest still cannot see `_nros_resolve_derivable_knob(` → issue 1505. A knob read through a
  rival composition instead of a rung is the same bug one level up → issue 1504. → issue 0460.
- **A pool's FLOOR belongs to the consumer that names the knob, never to the shared
  derivation** (issues 1015 + 1033, both measured). A derived count is the image's
  DEMAND and zero is a legitimate demand; whether zero is a legal SIZE is a property
  of the storage: `ZPICO_MAX_QUERYABLES=0` left a board transmitting nothing for 15 s
  with no diagnostic (fixed C array), while `XRCE_MAX_SUBSCRIBERS=0` is worth 33,296
  bytes of heap a slot and is the answer. One `EntityInventory::derive` feeds BOTH, so
  1015's floor — landed in the derivation a day before 1033's fix — silently defeated
  it, and every knob gate stayed green because the number was derived correctly and
  delivered faithfully. Floor at the pool (`c_array_pool_floor` /
  `_nros_c_array_pool_floor`, the latter now in `cmake/NanoRosPoolFloor.cmake`
  because phase-454 W6.d gave it a second backend — uORB's two C++ pools, whose
  build cannot include a Zephyr module file), keep `#if X < 1 / #error` beside the
  array as the
  backstop that binds a producer neither reaches. Gate: `check-c-array-pool-floors`
  (its FLOORED knob set is PER PRODUCER since W6.d: a global list made the Zephyr
  ZPICO bridge answerable for a pool in a PX4 module, and the only way to satisfy
  that is a written abstention that says nothing true)
  (also refuses an unruled new one; the 1 still unruled is issue 1131 — the
  other 14 were ruled there, 10 guarded and 4 already covered). **Issue 1131
  has since ruled the last one too, so the table is EMPTY and
  `UNCLASSIFIED_CEILING` is 0.** The final two agree on the floor and disagree
  entirely about WHY, which is the case for ruling each separately rather than
  by analogy. `NROS_RMW_UORB_PX4_MAX_CALLBACKS`: zero silences
  nothing at RUNTIME (the pool's exhaustion path is the polling fallback that
  every non-PX4 build already links) and still loses, because `Slot g_pool[0]`
  is a zero-size array ISO C++ forbids and the TU is built `-Wpedantic` inside a
  `-Werror` PX4 — so "does zero break the runtime?" is not the whole question,
  and 1033's C measurement does not carry to a C++ pool. A guard is only safe
  when it forecloses nothing: here the polling-only image already has
  `NROS_RMW_UORB_BUILD_PX4_GLUE=OFF`, which removes the pool rather than
  emptying it. `NROS_ZEPHYR_MAX_SCHED_TASKS` has NO such refusal from the language —
  GCC's zero-length-array extension compiles
  `K_THREAD_STACK_ARRAY_DEFINE(x, 0, N)` clean, size 0, no diagnostic — so only
  a guard stands between a `-D` and an image whose every sched task spawn fails. Its
  case for zero was "64 KiB in EVERY Zephyr image", and `--gc-sections` had
  already dropped it in 87 of 91 built images, the 4 carriers being exactly the
  4 that declare sched tasks: zero reclaimed nothing the linker had not. **BOTH gates in
  this family had a REACH narrower than the rule they enforce** (0196's shape),
  and issue 1131 hit both at once. `check-c-array-pool-floors` required a knob's
  `#ifndef` and `#define` on ADJACENT LINES, so the two knobs that document
  themselves between the two were invisible — it reported 21 arrays over a tree
  with 23, and one of them (`ZPICO_GRAPH_CACHE_SIZE`, 64 KiB) had carried a
  correct guard for five weeks with no credit. Its build-tier twin
  `check-c-array-guard-probe` — which asks the COMPILER whether a guard fires,
  because 1167 proved a guard that exists is not a guard that fires — carried ONE
  hardcoded zpico include set, so the first guard outside `zpico.c` made it red
  for a reason that was about the probe, not the guard. It now has a per-file
  `PROBE_CONTEXT`: a real compile where the headers exist, and otherwise a
  preprocess with `#include`s stripped and every enclosing condition DECLARED by
  name — with a guarded file in neither mode a hard failure, so no guard ships
  unprobed. A guard's floor may be above 1 (`STRESS_SIZE` is 16: `build_payload`
  writes 12 header bytes unchecked), which both gates now read.
- **A service server IS a zenoh queryable** — `[param_services]` (6) + `[lifecycle]` (5) claim
  eleven slots before the app declares anything, against `ZPICO_MAX_QUERYABLES` = 8 embedded.
  Raise `CONFIG_NROS_MAX_QUERYABLES`; the table is a static array, so the default stays small.
  → issue 0460. **So is a TRANSIENT_LOCAL publisher**, and an action server has one for a
  `/status` topic nothing declares — an action server costs FOUR slots, not three. ONE rule
  (`nros_sizing_descriptor::transient_local_publishers_over`); the cargo-leaf road feeds it a
  DESCRIPTOR and every other road `NROS_DECLARED_TL_PUBLISHERS`. That carrier did NOT retire when
  W14 gave the other two roads a producer, and the reason moved: a STANDALONE LEAF has no
  SystemModel, so it can never have a model-written descriptor (issue 1407, not 1393) — and it is
  the road that failed. The images that FAILED were the two that described themselves —
  an undeclared leaf falls to the 8-slot budget and boots on the headroom. → issue 1378.
  **phase-457 W0.b gave that road a producer** (`--from-leaf`, over the same `EntityDecl`
  grammar), and the two are MEASURED to agree on both failing leaves
  (`sizing_descriptor_leaf_road.rs`, mutation-tested). The carrier stayed while a multi-entry
  host configure named no descriptor (W0.c); it names its shared runtime's since RFC-0100 D12 (issue
  1649), and the Zephyr WEST entry its own since issue 1407. **Retirement is a question about the ROAD, never about the field** —
  a descriptor that states a fact on 3 roads of 5 retires nothing.
- **The interop DDS bus is pinned to LOOPBACK by a profile FILE the harness writes, not
  by a variable you export** (issue 1009) — `nros_tests::dds_isolation` generates the
  Fast-DDS / Cyclone profiles into a per-PROCESS dir and hands them out as
  `FASTRTPS_DEFAULT_PROFILES_FILE` / `CYCLONEDDS_URI`, through
  `env_exports_for_rmw()` in every `ros2_env_setup_*` and `apply_fastdds_profile()` on
  the XRCE Agent's own `Command`. `ROS_LOCALHOST_ONLY=1` is NOT this and does not work:
  it reaches ROS processes only, so it isolates one side of a pair and measures **0/15**
  with EMPTY output — the Agent is a bare Fast-DDS app and ignores it. **Pin both sides
  or neither; half is no discovery**, and a whitelist profile on both is 15/15. Never
  combine the two: a custom `userTransports` profile DEFEATS `ROS_LOCALHOST_ONLY`, which
  is what confounded the issue's batch E. `useBuiltinTransports` must stay FALSE —
  `userTransports` ADDS to the builtin set, so leaving it true keeps the unrestricted
  transport beside the whitelisted one and isolates nothing while reading as if it does.
  Without the pin a foreign `add_two_ints_server` on ANOTHER HOST failed our XRCE service
  cell 4 of 15 and cost issue 0741 five wrong diagnoses. Opt out: `NROS_DDS_ALLOW_LAN=1`.
  **And "both sides" includes OURS — `env_exports_for_rmw` only reaches a process started
  from a `source setup.bash` STRING, i.e. the `ros2` peer** (issue 1137). Our half is a bare
  `Command` and had no pin, so from 2026-09-04 every Cyclone pair ran half-pinned: the
  Cyclone graph cell, green live on 2026-08-30, went back to enumerating only itself.
  `dds_isolation::apply_to_command` is that half; gate `check-dds-isolation-symmetry`.
  NOT applied in `ManagedProcess::spawn_command` on purpose — `DockerRosEnv` peers cannot
  read a host profile path, so those pairs are symmetric-UNPINNED and pinning our half of
  one would CREATE the bug.
- **A graph-reading `ros2` query needs `--no-daemon`, because the daemon is keyed on
  `ROS_DOMAIN_ID` ALONE** (issue 1333) — `11511 + ROS_DOMAIN_ID` is the whole key, so the
  DISCOVERY CONFIG (`CYCLONEDDS_URI`/`FASTRTPS_DEFAULT_PROFILES_FILE`/`ZENOH_SESSION_CONFIG_URI`,
  i.e. exactly what 1009 pins per PROCESS into a deleted tempdir) comes from whoever STARTED it:
  measured, a live node reads as empty `node list` + `Node not found`, and the same command with
  the flag finds it. Build queries with `nros_tests::ros2::ros2_query_cmd` (gate
  `check-ros2-daemon-queries`); `ros2 action list` REJECTS the flag and is defended instead by
  `unique_ros_domain_id` now refusing a domain whose DAEMON port is bound — a zenoh daemon binds
  no SPDP port, so 0707's probe was blind to it on our default RMW. Not `ros2 daemon stop` (0763).
- **Manual native_sim pair repros need distinct `--seed`** — unseeded processes share the test
  entropy source → identical GUIDs/ports → discovery sees the peer as itself → false-negative
  "no delivery". The test harness seeds automatically; hand-run repros must too. → issue 0157
  (archived).
- **Never clang-format `cmake/templates/*`** — reflow splits `@VAR@` configure_file tokens
  (`@SYM @_create`) → generated TU fails "stray '@'". `.clang-format-ignore` guards; format
  recipes already exclude them. → issue 0159 (archived).
- **RMW + platform C ABI: the C headers ARE the SSoT (RFC-0054)** — Rust consumes
  COMMITTED bindgen output — `packages/rmw/cffi/`, `packages/platform/nros-platform-cffi/` and
  `packages/boards/nros-board-cffi/`, each `src/generated.rs` (issue 1211: this said
  `packages/core/{nros-rmw-cffi,nros-platform-cffi}/`, a directory neither has ever lived in,
  and named two of the three surfaces `gen-abi-bindings.sh` writes).
  Header edit ⇒ run `scripts/gen-abi-bindings.sh` (pinned bindgen-cli 0.72.1) + commit both;
  `check-abi-bindings` gates staleness — **and until issue 1464 NO CI image installed bindgen,
  so that gate had never RUN anywhere, on any event** (1226's shape a lane over; the skip
  itself was correct, `nros_check_skip` with a named remedy, and nothing else answered it).
  `ci-base` installs the pin now; the committed output was MEASURED unchanged when the gate
  first ran, so this was a gap and not a mismatch. Two things measured in that image and worth
  keeping: `clang` already supplies the `libclang` bindgen `dlopen`s (no extra apt), and the
  bytes do not depend on the libclang major (12 and 14 agree) — but there is **no toolchain
  named `nightly` there**, so a bare `rustfmt +nightly` silently downloads an UNPINNED one
  rather than failing. Read the channel from `tools/rust-toolchain.toml` like every other
  recipe does. Never hand-edit `generated.rs`; vtable slots are
  `Option<fn>` (C nullability); no layout tests in generated code (host-64-bit literals
  break 32-bit targets).
- **Hand-mirrored FFI structs drift on append** (QoS `tx_express`, `callback_group` — 3×):
  mirror-only TU passes a SHORTER struct by value → tail field garbage. Gated:
  `check-ffi-struct-mirrors` (push lane) + cross-include TU in `check-c`. Include order is
  one-way: `nros_cpp_ffi.h` BEFORE `component.h`. → issue 0160 (archived).
- **The FUNCTION side of that class had no gate until issue 1208 (archived).** The platform
  and board seams are link-time-bound FREE SYMBOLS (not the RMW vtable), so **94 hand-written
  `extern "C"` declarations across 31 files** legitimately mirror a GENERATED file — and
  `check-platform-abi-mirror` read three paths, none under `packages/core`. Retired NAMES were
  policed (#547/#548, `check-retired-platform-clock-symbols`); a SIGNATURE change on a LIVE
  symbol regenerates `generated.rs`, passes every gate, and `-> u64` → `-> u32` is silent
  garbage rather than a link error. `check-{platform,board}-abi-mirror` now compare each hand
  declaration positionally via `scripts/lib/abi_hand_decls.py` (`<surface> [--list]`, plus a
  `--self-test` negative control on the normal path); a symbol absent from `generated.rs` needs
  an `out_of_surface` entry WITH a reason. Do NOT consolidate the 94 into one crate —
  `nros-core` sits below `nros-platform-cffi` and cannot depend on it.
- **NuttX compiles against the PER-BUILD sizes headers now; the committed snapshot is for
  BUILDLESS checks only** (issues 1115 → 1569). The FFI build reads them from the
  `nros-c`/`nros-cpp` `links` channels (`DEP_NROS_{C,CPP}_CONFIG_INCLUDE`, which also ORDER it
  after both writers), and the snapshot (`nros_{,cpp_}config_generated_buildless.h`) is reached
  only under `NROS_CONFIG_BUILDLESS`, which no build may define — gate
  `check-config-fallback-macros`. A NuttX TU that hits the stub's `#error` is a missing
  include path or edge, never a reason to bring the snapshot back.
- **zpico shim + zenoh-pico library MUST share the generated zenoh config** — flag-gated struct
  fields (`Z_FEATURE_LOCAL_QUERYABLE`…) make mismatched TUs a silent ABI break (queries went
  session-local-only). `build_c_shim` injects `ZENOH_GENERIC` + the OUT_DIR config. → issue 0135
  (archived). Local fixture binaries embed the shim — rebuild fixtures after zpico config changes.
- **One FORMULA is not enough — the INPUTS are derived twice too (issue 1025).** The group key
  is a function of (platform, cargo args, env); the esp32 flash packer (`build-qemu`, ESP32 now dormant — issue 1525) called the shared helper
  with the platform and `"" ""`, the producer passed the ROW's, and supplying two of the three
  constants a different answer. It agreed until the esp32 rows gained
  `env = { ZPICO_MAX_QUERYABLES = "2" }`, after which NO esp32 flash image could be packed. Not
  silently: the nightly esp32 lane went red and printed this exact path every night. It survived
  because the PUSH gates are green either way — the packer runs in `build-all`, which only the
  schedule reaches — and because a lane already red reports its FIRST failure, so a second fault
  behind it (issue 1070) stayed invisible until this one was fixed. A consumer that did not itself run the build names the ROW:
  `nros_fixture_row_artifact_dir_by_id <row-id>`. Gate: `check-fixture-artifact-dir-inputs`
  (a packer of a lane-built artifact must derive its row's args and env from the manifest, not
  supply them); acceptance is still a BUILD, never a gate.

- **A CONFIGURE-time emitter has no `DEPENDS` to carry its tool — put the tool in
  `CMAKE_CONFIGURE_DEPENDS` (issue 1018).** `execute_process()` has already run by
  the time ninja decides anything, so the freshness of anything it emits reduces to
  *does a host configure happen*. Four sites emit at configure time and #182 registered
  the CLI at exactly one of them, inline; the Zephyr interfaces generator's own
  `IS_NEWER_THAN` predicate on the tool was therefore unreachable on an incremental
  build (measured: `build-rust-talker-zenoh`'s `RERUN_CMAKE` edge, 3592 inputs, none
  under `packages/cli`), so a single-example Zephyr image kept museum generated code
  after a `nros` rebuild. One spelling now: `nros_codegen_tool_reconfigure()`, gated
  by `check-codegen-tool-reconfigure`. The BUILD-time lane is fine — its
  `add_custom_command` names the tool in `DEPENDS`, and `restat = 1` plus codegen's
  write-if-changed keep an emitter-identical rebuild from cascading.
  **A TOOL edge is not enough: it names the binary that BUILD DIR cached, and a
  persistent store workspace outlives the checkout that configured it — three
  nights of tier 2 reached no cell while every mtime edge read current (issue
  1360). So the EMITTED VERSION is a freshness input too, read from
  `codegen_version.rs` and never from a stale `nros --codegen-version`; both
  rules are `check-codegen-tool-reconfigure`.
- **The AMENT install is a codegen input, and it is compared by CONTENT, never
  mtime** (issue 1780, RFC-0104 D5) — `dpkg` installs a file with the `.deb`'s
  mtime and an overlay moves no file, so a ROS upgrade left cmake and west
  images byte-identical. Every generated package carries
  `nros-generated.toml` (`rosidl_codegen::ament_stamp`), keyed on the ament
  inputs AND the emitter fingerprint (issue 1825: a pin bump between two
  releases of one codegen version reused the old output); `nros build`
  regenerates a moved cargo-road crate, both cmake generators ask
  `nros_codegen_ament_stale()` at host configure.
- **A lib reached through a raw `-Wl,...` link FLAG gets no rebuild edge (issue 0475)** — CMake cannot
  see a file inside a flag string, and `add_dependencies()` only adds build ORDER, which ninja renders
  `||` (order-only): "must exist before linking", never "relink when it changes". The RMW backends are
  whole-archived exactly that way, so a backend edit rebuilt the archive and left every C/C++ example
  binary holding the OLD code — museum binaries by construction, clearable only by `rm -rf` on the build
  dir (~687 s per Cyclone leaf). Fix is `LINK_DEPENDS` on the consuming target (`nano_ros_link_rmw`),
  which adds the file edge without touching the link LINE — do NOT also `target_link_libraries()` the
  archive: that reorders ld's single pass and breaks the whole-archive group (`undefined reference to
  ddsrt_*`). Verify with `ninja -C <build-dir> -t query <exe>`: the `.a` must appear under `|`, and a
  `touch` of a backend source must relink.
- **A PROPAGATED usage requirement's condition must be a property of the CONSUMER, never of
  the build tree (issues 0425 + 1467).** `if(TARGET NanoRos::NanoRosCpp)` asks what the tree
  DEFINES, and every leaf `add_subdirectory("${NROS_REPO_DIR}" nano_ros)`, so it is ALWAYS
  true — right for a C/C++ binary (0425: prefer the umbrella that bundles the other) and
  wrong for a leaf whose app IS a Rust staticlib, where it puts a SECOND archive of the same
  C ABI on the line (228 duplicate symbols across all twelve `threadx_riscv64` leaves, from
  the generated `<pkg>__nano_ros_c`'s PUBLIC link). One home,
  `nros_link_runtime_umbrella(<t> <scope>)`: for PUBLIC/INTERFACE it wraps the pick in a
  `$<TARGET_PROPERTY:NROS_CARRIES_RUST_RUNTIME>` genex, evaluated against the HEAD target,
  because a library codegen'd before the executable exists cannot know its consumers.
  **PRIVATE stays a LITERAL name** — the consumer IS the target, and the NuttX boards match
  those entries as STRINGS to ferry include dirs into the cargo cross-build. Gate:
  `check-runtime-umbrella-link-sites` (a scope held in a VARIABLE fails — the reported
  site's own spelling).
- **Every cargo command cmake emits passes `--target`, HOST INCLUDED (phase-340 W3)** —
  `--target <host-triple>` and no `--target` are different `-C metadata` identities that
  share nothing, not even sccache entries (measured 0 hits / 62 misses). Corrosion hardcodes
  the flag and is upstream, so it is the fixed point; resolve the triple with
  `_nros_resolve_rust_target()` (never `Rust_CARGO_TARGET` directly — it is a normal var that
  does not cross `add_subdirectory()`, which is phase-155's wrong-arch link). Gate:
  `check-cargo-target-spelling`.
- **A build with no `[[fixture]]` row has no COORDINATE, so it gets no shared cargo group
  (phase-340 P2)** — that is how a bare `cd <leaf> && cargo build` in `build-examples` kept
  re-creating `examples/**/target/` two minutes after the group dir was written, on a platform
  already migrated. Give such a build a row (preferred) or derive its dir from
  `nros_fixture_target_dir_flag` + `nros_fixture_row_artifact_dir` — **never a literal, and move
  the test-side locator in the SAME commit** (#393). `examples/**/target-*/` is ignored per-LEAF (`/target*/` or a named entry in the leaf's own `.gitignore`), NOT globally — a new sibling dir needs its leaf's rule added;
  a plain `target/` is not, so it is gated: `check-example-leaf-target-dirs`. A PLATFORM's fixture
  profile is `nros_cargo_platform_profile` — the staleness probe must use it too, or it rebuilds
  into a second profile dir and reports permanent false-STALE. Residue → issue 0488.
- **Never `cargo:rerun-if-env-changed` on a PATH variable — watch the CONTENT (issue 0491)** —
  cargo compares an env value as TEXT, and one directory has three spellings here: a leaf
  `.cargo/config.toml`'s `relative = true` (one per leaf), `just/sdk-env.just`'s absolute
  export, and unset. Per-leaf `target/` dirs hid it; a shared phase-340 group put them in one
  fingerprint namespace, so every sibling — and every build-vs-probe pair — rebuilt the board +
  zpico chain forever (6 units per probe on freertos AND threadx). Resolve through
  `nros_build_paths::{env_or_repo_path,env_path,watch_path}`; a `rerun-if-changed` path is
  safe per-leaf (cargo reads it back from the STORED output, never re-resolved). The rule has
  TWO producers — Rust literals AND the `rerun_if_env_changed` lists in
  `config/*/nros-platform.toml` — and fixing one leaves the other running. Gate:
  `check-path-env-fingerprints` (both producers, self-testing; reads const-/`format!`-built and `cargo::` watches, fails closed on the rest — issue 1708).
- **cmake `include()` inside a FUNCTION drops the file's normal vars when the frame pops** —
  capture module dirs `CACHE INTERNAL` (the `_NROS_ENTRY_DIR` pattern); a plain
  `set(_X_DIR ${CMAKE_CURRENT_LIST_DIR})` broke every freertos ws member's `configure_file`
  (287-W6; posix hid it). And `find_program` HINTS beat PATH — a stale `~/.nros/bin` binary
  shadows the activate.sh CLI; use `PATHS` for fallbacks. → AGENTS.md CMake Pitfalls.
- **Case-normalize enum-ish cmake args** (`string(TOUPPER)`) — the ament verbs pass lowercase
  `cpp`; a case-sensitive `STREQUAL "CPP"` silently takes the C branch. → AGENTS.md CMake Pitfalls.
- **Lockfiles change ONLY when a dev means it** (issues 0359/0378). `Cargo.lock` is a promise
  that someone else's build resolves what yours did, so `nros update --crate <name> [--precise <v>]`
  (phase-485 W7: every locked root and the pin set move together; `just lock-update` is the
  per-root form and ends in `nros update --pins`) is the only sanctioned way to move one — never
  bare `cargo generate-lockfile`, which re-resolves
  EVERY package (26 leaf locks once moved 5388 lines as a "cleanup"). The `--locked` PATH shim
  that once enforced this is RETIRED (phase-485 W4, RFC-0104 D9): every leak it had was a new way
  of invoking cargo it did not see. Enforcement is now a SET comparison after resolution, which no
  invocation path bypasses — `nros build` checks a seeded leaf lock against the pin set
  (realigning it in a checkout, refusing what it cannot), and `check-cargo-registry-pins` holds
  every locked root; the closed-root recipes pass `--locked` themselves. **Generated msg crates are the
  exception**: they are produced per host by `nros sync` from the consumer's ament install and
  never shipped, so codegen emits a CONSTANT `version = "0.0.0"` (the ament version moves to
  `[package.metadata.nros] ament_version`) — otherwise a committed lock asserts which ROS install
  built it and every other host reads as drift.
- **An EXAMPLE's build configuration is GENERATED, and `examples/**/.cargo/` is EMPTY**
  (RFC-0098 D1, phase-445 W6). A leaf states its board once — `[image.<id>] board` in
  `system.toml` — and `nros sync` / `nros build` render everything that implies into
  `<leaf>/build/<image>/nros-cargo.toml`: the descriptor's `cargo_config` (triple, link
  group, build-std), the derived pools + entity facts, the board facts, and the in-repo
  `[patch.crates-io]` rows. Cargo reads it with `--config`; the road runs cargo from the
  directory ABOVE the leaf. **78 tracked files went** (45 `config.toml`, 33 board
  projections, plus 3 projections outside `examples/`), and with them phase-341's
  `.cargo/nros-board.toml`, issue 0827's `nros-managed-env.toml`, `nros ws
  check-board-projections`, the `board-projections` gate, and CLAUDE.md's own "never commit
  the sidecar include line" rule — a rule that had already been broken twice, which is what
  a rule guarding a generated file in git looks like. Where a leaf `[env]` row goes now:
  a hardware budget → the board descriptor's `[knobs]`; a link-set choice →
  `[image.<id>] transport = "serial"`, which IMPLIES `ZPICO_NO_SMOLTCP=1` + `NROS_LINK_IP=0`;
  a knob only this image wants → **`[image.<id>.knobs.<group>] <name>`, the RFC-0049 APP rung**
  (an `[image] env` row naming a registry knob is deprecated, phase-484 W8); a pool the
  declarations answer → nothing, it is derived. Gates: `check-example-cargo-dirs` (no tracked
  `examples/**/.cargo/*`) and `check-workspace-root-build-files` (no workspace-root
  `Cargo.toml`/`CMakeLists.txt` under `examples/{workspaces,templates}`; a single-package
  template is exempt BY SHAPE — a `package.xml` at its root — never by name).
  **A leaf may still hold a gitignored `.cargo/config.toml` on disk**: sync writes the central
  patch `include` for a leaf a plain `cargo` or the metadata probe runs INSIDE, and the Zephyr
  west lane has no `--config` seam of its own (issue 1288). The gate is about TRACKED files,
  which is the invariant a clone and CI see.
  **The root that breaks a build is the GITIGNORED one, so that gate's reach was narrower
  than D9** (issue 1366, the 0196 shape): phase-383 W3.a's emitter is retired but the
  `<ws>/Cargo.toml` it wrote sits in every checkout that ran it, listing a `src/esp32_entry`
  phase-445 W5 deleted — and a member with no manifest makes cargo refuse to LOAD the
  workspace at MANIFEST PARSE (0463's shape), which took `build-test-fixtures lane=linux`
  with it. `nros build` deletes it (`cargo_root::retire`), but only at stage 4 of the first
  cargo image; `check-example-workspace-members` reads the ON-DISK roots ahead of that.
  Never "drop the member line" — a generated entry is a cargo ROOT reaching `src/*` as path
  deps, not a member of anything.
- **Outside `examples/`, a leaf `.cargo/config.toml` is still `nros sync`-managed (RFC-0048 W9)**:
  one `include = ["…/nros-patch.toml"]` (central, gitignored, absolute paths) + leaf-local
  `generated/*` patches. Never hand-edit; moved checkout → re-run `nros sync`. Central
  membership = only crates registry-named in EVERY graph (else cargo "unused patch" warnings).
  **Sync's `[patch.crates-io]` rows split by ORIGIN, not by "sync wrote it" (issues 0457/0463):**
  IN-REPO rows (`nros-log`, board crates, `mps2-an385-pac` — relative paths, identical in every
  checkout) stay INLINE in the tracked `config.toml`, tagged `# nros-managed`; only `generated/`
  rows go to the GITIGNORED sidecar `.cargo/nros-managed-patch.toml`, whose `include` is written
  only when that file is. So a leaf with no message dep has no sidecar, no include, and resolves in
  a fresh clone with NO sync — only ament-derived content sits behind sync. (0457 moved the WHOLE
  set to the sidecar; that stranded every leaf on `no matching package named 'mps2-an385-pac'`,
  an in-repo patch a clone needs.) The authored half (`[build] target`, a QEMU `runner`, link
  rustflags, a user `libc` patch) stays tracked because a clone cannot regenerate it. Corollary,
  gated by `check-cargo-config-tracked` (now `packages/` + `tests/` only): **a tracked config must
  never patch an uncommitted `generated/` tree** (`packages/interfaces/*` are exempt — they commit
  theirs). An out-of-tree consumer keeps everything INLINE: no `include` outside this checkout
  (#272). **A missing `include` target is a HARD cargo error during MANIFEST PARSE — not the
  silent drop #272 and #457 both assumed (issue 0463).** The sidecar is gitignored, so before
  `nros sync` such a leaf cannot even be READ (`cargo metadata` fails too, four frames deep,
  never naming sync). Guarded by `_require-leaf-includes`, whose LIVE arm for `examples/` is now
  the other shape it checks — a `path =` dep into an unbuilt `generated/` tree.
  → AGENTS.md Rust Consumption.
- **The CLI freshness closure is GENERATED, not walked** (issue 0627). `packages/cli/
  cli-source-dirs.txt` names the in-repo dirs outside `packages/cli` that the `nros` binary
  compiles; `source_stamp.rs` hashes those plus all of `packages/cli`, and a stale CLI re-stales
  everything keyed on it. Change a CLI dep ⇒ `python3 scripts/gen-cli-source-dirs.py` + commit;
  `check-cli-source-dirs` gates drift and names the direction. Never hand-edit it and never go
  back to a textual `path =` walk — that one was wrong BOTH ways at once (23 dirs where cargo
  resolves 8): blind to `workspace = true` (so `nros-core`/`nros-rmw` edits left `setup-cli`
  skipping the rebuild while reporting success) and blind to `optional = true` (so 17 crates the
  CLI never compiles — every platform port, `nros-node`, `nros-log` — re-staled it). A MISSING
  list makes `source_stamp` return `None` (⇒ rebuild), never a stamp over a smaller closure.
  **And the stamp is folded PER INPUT, because one number cannot say what moved** (issue 1018).
  The refusal used to infer it — "no uncommitted CLI edits, therefore the checkout moved, e.g. a
  branch switch" — which is what a contributor who had moved the `play_launch` pin and touched
  nothing else was told. The refusal was RIGHT (phase-429: the pin IS a build input, 0561) and
  its explanation was about a different tree; inference cannot be repaired, since two inputs can
  move at once. `STAMP_INPUTS` + `NROS_CLI_SOURCE_STAMP_COMPONENTS` + one `// ATTRIBUTES:` arm
  each, gated BOTH ways by `check-stale-cli-attribution`. Tracked and untracked sources are ONE
  input — splitting them makes every `git add` re-stale a binary built seconds earlier.
- **Parallel agent sessions push to `main`** — **reserve issue ids with `just issue-new <slug>`,
  never by reading the highest number.** Reading-then-writing is a race that has collided seven
  times (0367→0372→0377 collided TWICE, the second time while renumbering the first). The tool
  claims `refs/issue-ids/NNNN` on origin, which git rejects if it already exists; the `pre-push`
  hook (`just setup-hooks`) refuses to push a duplicate even if the tool was skipped. Expect
  ledger conflicts NO LONGER (issue 0884 — the generated list is `docs/issues/open.md`,
  which is GITIGNORED: `merge=union` fixed it locally and not on GitHub, whose
  server-side merge/rebase does not run `.gitattributes` drivers, so an artifact
  nobody commits is the fix that reaches the queue. Regenerate with
  `python3 scripts/gen-issue-index.py`); write full background logs to files (`| tail` hides
  the real error). **Same race, same fix, third series: `just phase-new <slug>`** for work needing
  its OWN phase number (two sessions opened `phase-350` for unrelated work on 2026-08-13; the later became 352). NOT for
  a doc joining an existing effort — a phase number is deliberately not unique per file (26 of 342
  carry several), so there is no phase uniqueness gate and adding a doc to an existing phase reuses
  its number. → AGENTS.md Multi-Session Pitfalls.

## Verification
Kani (bounded harnesses, `just verify-kani`) + Verus (unbounded proofs, `just verify-verus`).
Patterns + the `verify = true` footgun → [book-internals/src/testing/verus-verification.md](book-internals/src/testing/verus-verification.md).
