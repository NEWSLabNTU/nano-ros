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
- **Run the SCHED TASK your change earns, after every task** (RFC-0061 / phase-318).
  **Never `sudo`** — tell the user.
  - `just ci gate` (was `just ci l1`, still forwards) — **compile + unit, NO
    FIXTURES** (phase-395 W2; renamed phase-410 W4 because it visits no
    coordinates, so it was never a rung on the breadth ladder). Measured 230 s.
    Depth is a positional arg on the tiers: `just ci matrix` runs, `just ci
    matrix build` builds+links only (27 s) — `name=value` does NOT parse for a
    module recipe.
    **The tier is chosen by the diff** (user ruling 2026-11-14): a docs-only diff
    needs `just check fast` alone, and `just ci gate` detects one and runs only that
    (`scripts/ci/gate-tier.py`; a `.md` that Rust source reads does not count).
    **Before a push, run `just ci quick`** (#5199, user ruling 2026-12-02):
    the diff picks `check fast` alone, `check fast` + clippy + the nextest
    `rdeps()` of every changed package, or this full gate for anything a
    package scope cannot describe (`scripts/ci/quick-scope.py` says which and
    why). The merge queue's batch run is the full verdict; run `just ci gate`
    itself to reproduce a queue red. The gate is `check` + `test-unit`, and it needs no
    fixture build, no SDK, no QEMU and no cross toolchain — only `test`/
    `test-all` depend on fixtures, and 74 of 163 test files never needed them.
    **That claim is now GATED (`check-lane-contracts`) because it was FALSE**:
    `check-source-gates` reached `platform_header_compile`, which resolves a
    fixture stamp nothing in the lane produced, so the lane silently required
    `build-test-fixtures`. Nobody noticed for as long as the claim had existed —
    the push lane runs `check-fast` alone — until this lane became a REQUIRED
    status check and every CI run went red on `BuildFailed("Test fixture binary
    not prebuilt")`. A gate in an affordability sched task may resolve a COMPILE-stage
    stamp only if the lane BUILDS it (~13 s); a runtime fixture is banned
    outright.
    **CI runs a SUBSET of it, deliberately, and the subset DIFFERS BY EVENT**
    (phase-395 "PR cheap, batch thorough"; phase-396/399). On `pull_request` the
    required `CI` context is `check-fast` + `check-submodule-commits-reachable` +
    `check-compile-smoke` + `check-cli-tests` + `check-workspace-all` +
    `check-lane-contracts` (phase-489 W9: 4 of 6 queue ejections, parallel, no added wall).
    **`test-unit` is NOT in it** — it runs on `merge_group` (and
    dispatch), where it costs a measured ~3.5 min per batch instead of
    per PR push; so does `check template-copy-out` (merge_group + dispatch,
    issue 1453). **`workspace-all` moved the other way on 2026-09-10**, out of
    the batch lane and onto the PR: it is 28 s against `test-unit`'s 3.5 min, so
    it never belonged under the same cost argument, and a feature-combination
    break there costs a batch rather than a PR — `grouping_strategy` is ALLGREEN
    over 5 entries, so one red entry ejects every entry behind it — though
    measured, that was mostly not what happened: of 31 ejections of #741, #768
    and #779, 27 carried the PR's OWN defect (#741's `result_unit_err`,
    #768/#779's `declared-fact-carriers`) and `clippy::derivable_impls`
    appeared in 3. (That 28 s was the
    EMBEDDED clippy alone: the host half was an `echo`, so until 2026-09-11 no
    merge-gating lane ran a host clippy. It now runs `check-test-targets`,
    workspace-wide AND per crate — `--workspace` unifies features, which hid
    20 errors in nros-node's own test target.) So a green `CI` on a pull request
    means "it compiles and the source gates hold", NOT "the unit tests pass";
    nothing broken lands, because the queue runs them before the merge, but the
    feedback arrives at the queue and an ejection is how you hear about it
    (`automation.yml`'s `notify` job comments on the PR). Run `just ci gate` locally if you
    want that answer sooner — it is the same lane. (`check-cli-tests` was added
    2026-09-02 — it lived only in `check-build`, which no merge-gating event
    runs, so issue 0896's two reds landed and stayed; no fixture/SDK/ROS, ~2 min
    warm / ~8 min cold, including the `nros-launch-resolve` it must build
    first.) `ci-l1` also runs `check-build`; `check-api-parity` left that list
    for the FAST line (issue 1066), so the required PR context now carries it —
    217.5 s, the lane's slowest gate, not its critical path. Your local tier is STRONGER than the gate, so you catch
    compile-tier breakage before the queue does and the queue stays cheap and
    always-satisfiable. `check-build` is now `schedule`/`workflow_dispatch` only,
    in `host-tests.yml` since phase-559 W7 —
    it was on the merge group and could never pass there (it needs generated
    bindings and prebuilt `.compile-ok` that no CI job builds), so the required
    check was red for EVERY pull request for a day. **A gate in an affordability
    tier may only resolve artifacts the JOB ITSELF builds** — `check-lane-contracts`
    enforces this for every merge-gating lane, not just `ci-l1`.
    It caught two reds on main in its first two runs (three clippy `-D warnings`
    errors and an unregenerated pool inventory), both in the compile tier that
    the `pre-push` `check-fast` hook deliberately excludes.
  - `just ci` — **tier 1**, host only. Gates and runs only native fixtures, so a
    stale ThreadX fixture cannot block it. Costs a fixture build; run it when
    you need fixture-backed coverage, not as the reflex before every push.
  - `just ci matrix` — **tier 2**, when the diff touches `packages/core`, codegen,
    or `cmake/`. 1-wise over platform/lang/rmw/kind: every value once, ~28 % of
    the coordinates. It sees each platform and each language, but NOT their
    pairing. `just build-test-fixtures lane=tier2` is the build it needs
    (phase-340 W3): the RUN narrows to the same coordinates at fixture
    RESOLUTION time, so an out-of-lane fixture SKIPS rather than failing. Between
    #482 and W3 this lane required `lane=all` — the ~26 % was the FRESHNESS gate,
    not the build. **Skipping needs ATTRIBUTION** — a row whose
    artifact root is shared fails CLOSED, so it is in the RUN set at every lane
    whatever its coordinate. Issue 0828 (FIXED): the build omitted exactly those
    rows, so after a core-crate edit `lane=tier2` left them stale, `_lane-gate`
    PASSED, and `test-all` reported ~190 stale-fixture failures — green only on
    a machine carrying older `lane=all` residue. `--coords-from` now omits a row
    only if the run could have skipped it too, which moved tier 2 from 114 to
    142 of 258 rows. Bound by
    `lane_build_covers_run::every_unskippable_row_is_in_its_lane_build`, which
    checks MEMBERSHIP: its first version compared counts (114 >= 28) and passed
    the mutation it existed to catch.
  - `just ci matrix-nightly` — the pairwise cover (~70 %). Where the
    platform×language and rmw×language classes actually surface (0268/0245 sizes
    headers, 0332 freestanding headers, 0331 vtable ABI). Tier 2 costs a day of
    latency on those, which is the price of a middle tier anyone can afford.
  - `just ci full` — **tier 3**, the whole matrix. Pre-release, on demand.
  Green tier 1 means "the logic and the seams are sound", never "it builds on the
  targets". Say which tier you ran; do not report a tier-1 green as if it were a
  sweep. The old single `just ci` WAS tier 3 — an instruction nobody could afford
  per task, so it got followed selectively, which is worse than a smaller
  instruction followed honestly.
- **Fix the CLASS, not the reported site — then prove the sweep.** Every bug here that
  recurred did so because a fix landed only where the symptom was seen: the sizes-header
  mirror (0088→0114→0122→0123→0245→0268), the Zephyr unset-variable guard (#282 fixed 1
  of 6 sites — and added a *second* idiom instead of a shared helper → #326), the fixture
  freshness probe (#222 fixed 4 RTOS resolvers, left ~30 in `binaries/mod.rs` → #328).
  So: grep for every sibling of the pattern, fix them together, add ONE shared helper
  rather than a second spelling, and put the sweep command in the commit message so the
  next person can re-run it. If a gate exists for the class, check the gate actually
  covers the new site (issue-0196 rule) — audit 2026-07-28 found four gates whose
  coverage was narrower than the rule they enforce.
- **Green CI locally BEFORE pushing — don't iterate on remote CI.** Run `just format`
  then the tier your change earns (above) locally and fix every failure first, so the
  push passes remote CI on the first try. `just ci full` = `check` (fast + build, incl. embedded
  clippy + every per-feature/per-example clippy, and the per-component lanes `check-c` /
  `check-cpp` / `check-rmw-cyclonedds` / `check-cli-tests`) + `rust-rtos-link-check` +
  `test-all`. A backend's own test suite belongs in a `check-*` lane, never as a named step
  on the `ci` line — the Cyclone suite had one, and a red sat on main for two days because
  `just check` never ran it (issue 0319). Note: `check` runs clippy with `-D warnings`, so a toolchain bump can
  surface NEW pre-existing lints (e.g. rust-1.96 `unnecessary_cast` / `drop_non_drop` /
  `not_unsafe_ptr_arg_deref`); fix them locally rather than discovering them remotely. CI
  stops at the first failing step, so one fix can unmask the next — re-run until fully green.
- **`just format` before broad changes** (Rust + C/C++ + Python).
- **Always nightly for `rustfmt` / `cargo fmt`** — `rustfmt.toml` enables nightly-only options;
  stable produces different output. Run `cargo +nightly fmt`.
- **C/C++ style:** `.clang-format` LLVM-based, 4-space indent, 100-col.
- **Linear history:** `git pull --rebase` or `git fetch` + `git rebase`. Never merge unless asked.
  **Now ENFORCED SERVER-SIDE** — the `main-rules` ruleset on `refs/heads/main` blocks
  force-pushes, deletions and MERGE COMMITS, with no bypass actors. So the old failure
  mode is gone: an accidental `git pull` merge used to LAND silently (three did, on
  2026-05-15) and now the push is REJECTED. Recovery is `git rebase origin/main`, never
  `--force`. **DIRECT PUSH TO `main` NO LONGER WORKS** (live 2026-08-28): the
  ruleset also requires a pull request and the merge queue, with no bypass. Work
  goes `just claim` -> branch -> `just ci l1` -> PR -> `gh pr merge --auto
  --rebase`. ONE required check, the aggregator `CI` — never add a job name to
  the required set, and never path-filter a required workflow: a check that
  produces no verdict blocks forever, which deadlocked two PRs on 2026-08-28.
  Read AGENTS.md "Branch policy" — it has the flow and the break-glass.
- **A STACKED pull request cannot arm auto-merge, and rebasing its parent strands
  it.** Auto-merge is a property of the BASE branch: `main` has the ruleset and
  the queue, a feature branch has neither, so GitHub refuses
  (`Protected branch rules not configured for this branch`) — and `gh pr merge
  --auto` still exits 0, so only `autoMergeRequest` proves anything armed. A stack
  also never enters the queue, so it forfeits the 5-way speculative build and
  SERIALISES what it was reached for. Prefer basing on `main` and cherry-picking
  only what you need from the parent: the queue rebase-merges, so the carried
  commits drop by patch-id on the next rebase with no intervention (#699 22->1,
  #550 4->1, #626 2->1, each drop verified on main). Check the commit count after
  every rebase — a patch-id skip and a silently lost commit look identical until
  you do. The one thing stacking still buys is that a REJECTED parent cannot ship
  inside the child. -> AGENTS.md "What stacking costs".
- **Never wait idle on CI — keep working while a PR's checks run** (user ruling,
  2026-11-07). Once a PR is up and its `CI`, gate, merge-queue or any other
  online job is running, start the next item or a parallel one; don't sit
  watching it. If the next item needs the in-flight PR's commits, branch from
  that PR's head and keep working locally. When the earlier PR finishes, push
  the new one as its own PR based on `main` (per the bullet above, not a
  GitHub stack): the carried commits drop by patch-id once the earlier PR
  merges, and the merge queue absorbs them. Watch the in-flight job with a
  background monitor (`Monitor` with an until-loop on `gh pr checks` /
  `gh run view`), not a foreground wait, and come back when it reports. A
  red result still comes first: fix the earlier PR before you push anything
  stacked on it.
- **Never `git add -A` / `git add .`** — stage the paths you actually changed
  (`git add <path>…`, or `git add -u <dir>` for tracked-only edits). A blanket add
  scoops up build output, leftover dirs and stray artifacts. Twice in one session it
  re-added a submodule dir that upstream had MOVED, as an embedded git repo — a
  gitlink with no `.gitmodules` entry, which clones as an empty directory nobody can
  populate. git prints a warning; a blanket add buries it in noise. Read `git status`
  before staging, and when a warning does appear, stop rather than push.
- **Submodule rebase on superproject pull:** if a pull advances a submodule pointer AND local work
  exists in the submodule → enter it, fetch, rebase local onto upstream, check out the
  superproject’s expected commit, record the result in the parent. Never leave a submodule at an
  older local commit when the remote pointer advanced.
- **A submodule pin moves FORWARD only** — every submodule keeps linear history on
  its branch, so a bump is a fast-forward to a descendant. A rewind silently unships
  whatever the skipped commits fixed, and `-Subproject commit <hex>` is two hex
  strings no reviewer can order by eye: on 2026-08-15 a 24-file commit about
  issue-ID renumbering moved zenoh-pico BACK over a Zephyr `socklen_t` build fix and
  nothing noticed for seven hours. Gated by `check-submodule-pins` (fast line) AND
  the `pre-push` hook — the hook because a rewind is usually INHERITED from a rebase
  rather than authored, which is exactly the window a pre-commit check misses.
  Deliberate rollback: `NROS_ALLOW_SUBMODULE_REWIND=1`, and say why.
  **The gate has THREE outcomes, not two** (issue 1043): FAIL (ancestry MEASURED,
  not a fast-forward), NOT VERIFIED (no object store here — a reported skip, via the
  `nros_check_skip` ledger, because no lane checks out all 20 submodules) and OK. It
  reads `.git/modules/<name>` when the worktree is empty, which is EVERY agent
  worktree — before that, every pin move evaluated from one failed `CANNOT VERIFY`.
  `NROS_SUBMODULE_PINS_STRICT=1` restores fail-closed for a lane that really provides
  every submodule; setting it on a lane that provides a subset re-creates 1043.
  **`just setup-hooks` also sets the three git BUILTINS that make a pin move
  legible** — git has no setting that refuses a rewind, but it does know how to
  describe one, and by default it does not: `diff.submodule=log` prints
  `(rewind)` and the dropped commits with `<`; `status.submoduleSummary=true`
  shows the same BEFORE you commit; `push.recurseSubmodules=check` refuses a push
  whose pins are on no remote. Visibility from git, enforcement from the gate.
- **Vendored-fork branch workflow (cyclonedds, netxduo, zenoh-pico, …):** land fixes with linear
  history (commit in submodule → `git fetch origin` + `git remote prune origin` →
  `git rebase origin/<branch>` → push). **Push the fork branch FIRST, then bump the superproject
  pointer** to the pushed commit.
  **The agent MAY push any vendored fork — only to the branch its `.gitmodules` `branch =`
  names, fast-forward only, and the fork BEFORE the superproject pin** (maintainer ruling
  2026-11-02). Never `main`, never a new branch, never `--force`: fetch the tracked branch and
  check `git merge-base --is-ancestor FETCH_HEAD HEAD` before `git -C <submodule> push origin
  HEAD:refs/heads/<branch>`; if that fails, rebase onto it first. Push the superproject commit
  that moves the pin only after the fork push succeeded, so no pin ever names an unpublished
  commit.
  **The patch branch is a PATCHSET ON A STABLE VERSION, and it is not squashed.** Its commits are
  the readable history of what we changed and why, so they stay individual — a squash to "one
  delta commit" trades the only record of intent for a tidier graph, which is the wrong trade.
  New work REBASES onto the branch tip and pushes; that is what keeps it linear.
  **Upstream contribution is a SEPARATE line with no 1:1 correspondence, deliberately.** A
  contributor may also PR the same fix to the project's own `main`, and the two versions will
  differ in shape, because upstream `main` and the stable version we pin have diverged. Do NOT
  try to keep the commits identical, and do not hold our branch back waiting for upstream to
  merge: the contributor CHERRY-PICKS onto our patch branch and pushes there. Ours is the line
  that ships; upstream's is a courtesy that lands on its own schedule.
  **Reading a fork's remote: use `git ls-remote`, not `git branch -r`.** A submodule clone is
  often single-branch (`+refs/heads/main:refs/remotes/origin/main`), so remote-tracking refs show
  ONE branch however many the remote has, and every check built on them answers "what has my
  clone fetched", not "what exists". `push.recurseSubmodules=check` reads those same local refs,
  so on such a clone it refuses a pin that IS published, and the refusal reads exactly like an
  unpushed commit. On 2026-08-31 that cost a false data-loss alarm — zenoh-pico's 28 remote
  branches looked like one, and a pin sitting on the tracked branch looked like 31 orphan commits.
  Widen the refspec (`git config --add remote.origin.fetch '+refs/heads/*:refs/remotes/origin/*'`)
  and re-fetch before believing anything about a fork's remote.
- **A submodule has exactly two legitimate shapes, and patching decides which.** Either it
  **pins a stable version on an untouched third-party repo** (a tag or release commit — the
  usual case, and the pin is a decision, see below), or it **tracks a patch-line branch on OUR
  fork**. There is no third shape where we patch someone else's repo in place.
  The distinction that matters is *fork* vs *ours*: a fork of an upstream project keeps its
  patches on a named branch and its `main` clean, while a repo WE AUTHOR (`play_launch`,
  `px4-rs`) has no upstream to mirror, so its `main` IS the line and `branch = main` is correct
  there. Both still record the branch.
  **Before writing the first patch line, make the fork and the branch exist** — fork the repo,
  create the patch-line branch (`nano-ros` by convention; `nros-lp64-ulong`, `nuttx-0.2`,
  `nano-ros-v11.0.0-patches` where a narrower name reads better), and point the submodule at
  it. Doing this after the fact is how a patch line ends up somewhere nobody can find it.
  **The fork's `main` mirrors upstream.** It is the thing you diff against and the thing you
  rebase onto; the moment patches land on it, "what have we changed?" stops having an answer.
  On 2026-08-23 zenoh-pico's fork had it backwards — `main` was a four-commit orphan carrying
  the patches (root `07de44f`, no upstream history beneath it) while the real `nano-ros` branch
  sat four months stale without the IVC or CUSTOM links. Reconstructing which patches were live
  took a tree-level audit, because commit history could not answer it.
  **Record the branch in `.gitmodules`** (`git submodule set-branch --branch <b> <path>`), for
  every fork, always. Be precise about what that buys: the gitlink is still a COMMIT and still
  what a clone and CI check out — `branch =` only tells `git submodule update --remote` which
  line to follow, and tells a reader where the patches live without an archaeology session
  against the remote. Absence of `branch =` should mean "unmodified upstream", so it is only
  informative if every fork has one: as of 2026-08-23, 11 of 20 submodules are forks and all 11
  declare a branch; the other 9 are untouched upstream.
  **Resolve the branch by containment, not by guessing.** A pin is often BEHIND its branch tip,
  so matching the pin against branch heads finds nothing and matching it against `main` is a
  coin flip — `ros2_rust_examples` pins a commit on `add-justfile`, not `main`. Fetch the
  candidate branches and ask `git merge-base --is-ancestor <pin> <branch>`.
  **Before force-pushing a patch line, prove the replacement is a superset.** Not "the commits
  look similar" — compare the trees: `comm -23 <(git ls-tree -r --name-only OLD|sort)
  <(git ls-tree -r --name-only NEW|sort)` must be empty, and spot-check each old patch's content
  in the new tree. And recover the old ref first (`git reflog show refs/remotes/origin/<branch>`,
  anchor it to a branch, push it) so the check is reversible rather than merely careful.
- **Two kinds of submodule, and the difference decides whether a lag is a BUG.** A `git status`
  showing a submodule dirty is not uniformly "stale, update it":
  - **Vendored third-party (`third-party/dds/cyclonedds`, `third-party/threadx/kernel`,
    netxduo, zenoh-pico, nuttx, …) = a chosen upstream release PLUS our commits.** The pin is a
    DECISION, not a lag — cyclonedds tracks the version ROS ships, so bumping it off that is how
    you stop interoperating (the class issue 0609 measured for the zenoh router). Never
    "update to latest" on these; move them only with a reason, and re-read `nros-sdk-index.toml`
    /the RMW pin notes first.
  - **Ours (`packages/cli/third-party/play_launch`) = we author it, so it TRACKS ITS LATEST
    `main`.** A lag here is just a lag. Advance it with
    `git -C packages/cli/third-party/play_launch fetch origin && … checkout origin/main`, then
    `just setup-launch-resolve` (issue 0409 — a resolver from a different layer-2 checkout writes
    models that are MISSING DATA rather than failing) and `just check submodule-pinned-locks`.
    Still forward-only, and still non-recursive (layer-3 `src/vendor/*`, container, msgs are never
    built here, so `src/play_launch_container` showing modified is expected, not dirt to fix).

  What both share: when `check-tier-preconditions` says a submodule is BEHIND the recorded pointer,
  that is the superproject's pin disagreeing with your checkout, and the fix is
  `git submodule update <path>` regardless of kind. Three of them sat behind for a whole session
  because a dirty-looking `git status` line was read as someone else's mess.
- **Codegen + orchestration CLI lives in-tree at `packages/cli/`** (a sub-workspace, own
  `Cargo.toml`/`Cargo.lock`). Edits to codegen / `colcon_nano_ros` / orchestration land there; build
  via `just setup-cli`. The retired `packages/codegen` submodule is fully gone (no stray leftover).
  `packages/cli/` nests `third-party/play_launch` + `testing_workspaces/ros2_rust_examples`.
- **Launch toolchain (RFC-0060, amended to TWO repositories — phase-332 W1/W2 landed):** nano-ros
  pins the **`play_launch`** repo at `packages/cli/third-party/play_launch`; layer 2 (the resolver,
  launch tree → SystemModel, needs CPython NOT ROS/colcon) is REGULAR FILES at
  `src/ros-launch-resolve`. Init NON-recursively (`git submodule update --init
  packages/cli/third-party/play_launch`) — layer-3 runtime submodules (`src/vendor/*`, container,
  msgs) are never built by nano-ros. `ros-launch-manifest` (spec) is a git-TAG cargo dep — ONE tag
  across every nano-ros crate, no longer nested (the 0285 double-vendoring is gone), and the old
  `--recursive` landmine is retired. The one other tag in the tree is play_launch's own
  in `play_launch/tests/`, which is its pin, not ours. **This line no longer states the version,
  because stating it here has drifted twice** — it read `v0.1.0` until 2026-08-18 and `v0.1.8`
  until 2026-09-22, when the manifests already said `v0.1.37`. Read it where it is true:
  `git grep 'ros-launch-manifest.*tag' -- '*/Cargo.toml'`.
  The `nros-launch-resolve` helper is built by `just setup-launch-resolve` and
  invoked by ABSOLUTE PATH, never `$PATH` (issue 0285).
- **Don’t modify vendored/generated:** `third-party/`, `packages/interfaces/*/generated/`, build
  output — unless the task explicitly requires regeneration. Preserve worktree changes.
- **Examples are standalone copy-out projects** (`examples/<plat>/<lang>/<example>/`); no workspace
  walk-up. Non-example bins live under `packages/testing/{nros-tests/bins,nros-bench,nros-smoke}/`.
  Detail → RFC-0026 + `examples/README.md` coverage matrix.
- **Workspace examples follow RFC-0066 (phase-331, landed): a FEATURE is a node package,
  a CONFIGURATION is a fixture axis — never a new directory.** Feature demos (params/lifecycle/
  qos/custom-msg/remap) live as node pkgs in the native-only `workspaces/features/`; RMW ×
  feature-set variants are `fixtures.toml` rows over the four large workspaces
  (`workspaces/{rust,c,cpp,mixed}`). The themed `ws-*` dirs are GONE (W3, verified zero remain) —
  don't reintroduce one. Naming rules (no language prefixes in single-language workspaces,
  role-not-payload pkg names, one platform vocabulary for entries) →
  `docs/development/example-workspace-layout.md`. West-built zephyr entry leaves need BOTH the nested
  workspace `exclude` AND a repo-root `Cargo.toml` exclude, and their dep keys must match the
  generated `<entry>_nros_selection` package name (phase-331 fallout class, 2026-08-03).
- **SystemModels are BUILD ARTIFACTS — never committed, never referenced by entries**
  (phase-330 W4.a/W7, landed 2026-08-03). Dims/params/capabilities are authored in
  `system.toml` (+ launch files); `nros sync` resolves into `<ws>/build/nros/models/
  <bringup>/`; entries name their INPUT (`nros::main!(launch = "bringup[:file]")`,
  `nano_ros_entry(BRINGUP … LAUNCH …)`); consumers locate the artifact via
  `nros_orchestration_ir::model_location` (never a hand-derived path). `model =`/`MODEL`
  are deprecated expert overrides. Gate: `check-no-tracked-models` (issue 0380 was four
  hand-edit deletions; the ban is the structural fix). Inspect with `nros ws model-dims`.
- **Message deps are PATH deps pinned `0.0.0` (RFC-0067 / phase-333)** — never registry-name a
  message crate (`std_msgs = "*"`) in a leaf manifest; #378 showed a bare name resolving against
  the PUBLIC crates.io.
- **`generated/` in examples/fixtures/tests is USER-side — never commit it, and therefore never
  commit their `Cargo.lock`.** Those trees are codegen'd from the USER's own msg packages, so they
  don't exist in a fresh clone; a lock committed beside one names crates nobody has and every cargo
  command in that leaf fails (this made `build-test-fixtures` unrunnable on a fresh host,
  2026-08-03 — ten such locks deleted). Tell users to run `nros sync`. When a lock and a missing
  `generated/` collide, DELETE THE LOCK — never commit a `generated/` tree to keep one.
  **Exception: the core pre-generated msg packages** (`packages/interfaces/*`), committed under
  `nros-`prefixed names because core crates need those messages BEFORE any codegen runs and the
  prefix keeps them from colliding with a user package of the same ROS name. They resolve from a
  bare clone, so their LOCKS are tracked — but their crate version is still the constant `0.0.0`
  like every generated crate, and consumers must path-dep them with NO version (pinning either
  spelling broke root-workspace resolution twice, #394).
  Invariant since phase-485 W2 (RFC-0104 D3), enforced by `check-cargo-registry-pins`: **a lock is
  tracked ⟺ its directory is in the index's `[rust] locked_roots`**, and every locked root is a
  subset of the ONE registry pin set `locks/cargo-registry.lock`. Every other cargo root is a leaf
  whose lock is SEEDED from the pins on its first build (`nros build`, or `nros_seed_leaf_lock` /
  `nros ws seed-lock` for a script that runs cargo itself), never committed.
- **`std` is DELETED from the core crates; write `core::`/`alloc::`, never `std::`** (ARCHITECTURE
  §2, phase-359). All nine are `core` / `core+alloc` with no `std` feature (W10 stages A–C) — `std`
  there was a second implementation of the platform layer, not a convenience over it. A C/C++
  image's Rust root is `#![no_std]` on every platform (posix and native_sim included): its panic
  ends in `nros_platform_panic`, its heap is the port's, and a test binary is the only libstd root
  (`nros-c/test-harness`). A capability needs what its FACILITY
  needs: `env` is the process environment and reads through the C library's `getenv`
  (`nros::env`, one reader for the std Linux board and the no_std host simulators), so it needs a
  C library, not `std`. A capability REQUIRES what it needs (`compile_error!`) rather than granting
  it — **a capability that grants what it needs can never reach its own guard** (`metadata-mode`
  carried an unreachable `compile_error!` for two phases). A hosted image's `std` is its BINARY's
  (a `main` crate, or a board whose root is not `#![no_std]`), never a core crate's.
  A manifest-READING sweep of this looks complete while half the tree is red — build the candidates.
- **Messages are generated** (`nros generate-rust` from `package.xml`) — never hand-write. Detail
  → RFC-0023 + [docs/guides/message-generation.md](docs/guides/message-generation.md).
- Unused vars: `_name` + comment, or `#[allow(dead_code)]` for test struct fields.
- Reusable tests → `packages/testing/nros-tests/tests/` (Rust) or `tests/` (sh). Temp tests → Bash
  then promote. Temp files in `$project/tmp/` (gitignored, holds no tracked file), not `/tmp`;
  use Write/Edit not heredoc. That is for files YOU write: never point `TMPDIR` inside a
  checkout — a gate's scratch repo there discovered and wrecked the enclosing checkout, and
  `just check fast` now refuses it (issue 2240). Past one-shot migration recipes live in `scripts/oneshot/` —
  they sat in `tmp/` until issue 1524, where `rm -rf tmp` deleted them.
- **A test never SKIPS because something it needs is absent — it FAILS; SCOPE decides what
  runs** (issue 1758). Missing tool, router, SDK, peer, fixture ⇒ `nros_tests::unmet!` (a red,
  `[UNMET PRECONDITION]`), never a pass. The only skip is `lane_skip!` (`[SKIPPED:lane]`),
  reached from the lane's declared scope BEFORE any probe: its coordinates (`NROS_TEST_COORDS`,
  via `fixtures::lane::require_*_in_lane`) and the host capabilities it does not claim
  (`NROS_TEST_UNCLAIMED=ros2`, via `lane_scope`). Unset ⇒ everything claimed, so a bare
  `cargo nextest` on a host lacking X is red, honestly. A scope is a property of the LANE, never
  of what the host happens to have: the same lane deselects the same tests everywhere. So to
  "not run" something, narrow the lane (or its fixture build) — do not add a probe that skips.
  Every runner of a scope takes BOTH axes from one place in `scripts/build/fixture-lane.sh`
  (`nros_lane_unclaimed`, `nros_scope_coords_file`): `just ci tier1` and `just test tier1`
  deselect the same tests, and `just test <platform>` is narrowed to that platform's rows. The
  chain `just setup|doctor|build|test <scope>` must agree link by link — a `doctor` that says OK
  over something `build` then refuses (a stale CLI was one) is the same lie.
  Put the scope check FIRST: a probe ahead of it turns out-of-lane into red. `check-skip-budget`
  fails any non-`lane` skip, with no allowlist (issue 1161's capability baseline was one; its
  router lines let a lane without `rmw_zenohd` read green). `require_*()` helpers return `()`
  and fail themselves. Tier 1 "passed" 61 ROS 2 interop tests for months this way.
  Bare `eprintln!`+`return` reports PASS — never. Same for runtime: panic, not silent early-return.
  Gate: `check-no-vacuous-tests` — a test body whose only effects are PRINTS. 17 of these
  existed (10 files, 2 literal cross-file duplicates), each reading `is_*_available()` probes
  and printing them, so each passed on the very host it was meant to warn about; one said so
  itself ("These are informational - don't fail if Zephyr isn't set up"). The same probes were
  already load-bearing three lines away as the precondition guards, so the call read as coverage in
  one place and as a precondition in the other. The gate keys on "prints only", NOT on "has no
  `assert!`" — ~40 correct tests delegate to an asserting helper, and a bare call statement is
  exactly the shape whose assertion is one frame down.
  **A target behind `required-features` that no recipe enables is the same lie one level up** —
  cargo skips it SILENTLY (not reported as filtered, simply never built) so it reads as coverage.
  Gate: `check-required-features-reachable`; lane: `just check required-features-tests`. When the
  laned targets finally ran, four were broken and one capability was entirely non-functional
  (issues 0652/0612/0667). Assert LOWER bounds on timing too: an upper-bound-only wake test
  passes a `spin_once` that never waited.
- **No retries: a flaky start is a START RACE to fix, never re-rolled** (maintainer ruling
  2026-11-02). `.config/nextest.toml` holds no `retries` (gate `check-nextest-no-retries`); a
  library retry is designed from the library's goal, never sized so a test passes. Fix the
  readiness edge or narrow the test-group's `max-threads`. Open races → issue 2221.
- **No compilation inside tests** — never `cargo`/`cmake`/`idf.py`/`west build` at run time. Compile in
  the build stage (`build-test-fixtures` + `examples/fixtures.toml`); the test consumes the prebuilt
  fixture. "Does it compile?" intent → make it a build-step fixture and assert the artifact. "Must it FAIL to
  compile?" is the same rule: a `*-verdict` row records exit + stderr, the test asserts them (issue 1620). → AGENTS.md Testing.
- **Fixture builds are LANE-SCOPED (#393):** `just build-test-fixtures lane=<all|linux|tier1|tier2|tier2-nightly>`
  narrows both the platform-family fan-out and the manifest rows; the `.fixtures-built` stamp
  records `lane=` + per-coordinate rows, and `_require-fixtures` checks COVERAGE against the run's
  lane. Build the lane you'll test — tier 1 doesn't need all 314 rows.
  **A lane answers TWO questions and they have different answers (#482):** which fixtures must be
  FRESH (its cell cover) vs which must EXIST (a property of the RUN). `nros_lane_build_lane` maps
  lane→required build and `CiLane::run_scope` declares it. **EVERY tier now narrows by
  COORDINATE in the fixture RESOLVER** (`NROS_TEST_COORDS` → `nros_tests::fixtures::lane`;
  tier 2 / nightly since phase-340 W3, tier 1 since phase-395 W19), so each is its own build
  lane — `nros_lane_build_lane tier1` is `tier1`, not `linux`. This line said tier 1 narrowed
  by NAME (`NROS_TEST_SCOPE`) and needed the broader `native` build long after W19 changed both,
  and it was not a harmless lag: the tier-1 case in `lane_build_covers_run` asserted the same
  retired premise and failed 10/11 on EVERY invocation, read as a flake because its target was in
  no lane at all (issue 1314). The doc, the `run_scope` comment and the test all had to move
  together, which is 0828's lesson — the build side and the run side of a lane are ONE fact, and
  a doc that keeps the old half aims the next reader at the wrong one. Name filtering could never
  express tier 2 anyway — it is
  1-wise over platform, so every platform is in it (#357/#482); the resolver attributes an
  artifact back to its manifest row via `row_artifact_root()`, the sibling of `row_coord()`, so
  build-set and run-set are ONE predicate on one coordinate file. The skip is keyed on the
  COORDINATE, never on "artifact absent": an in-lane fixture that is missing or stale still fails
  hard, and an unattributable path (zephyr west leaves, compile-check — built module-level) is
  never skipped. A row's coordinate still has exactly one computation, `row_coord()` in
  `fixtures-manifest.py` (`rmw` defaults to zenoh THERE) — `matrix_fixture_coverage.rs` consumes
  its `coords` subcommand rather than re-deriving. The second derivation left 67 of 240 rows in
  no lane at all. **Zephyr WEST leaves route by build-dir NAME, not by path, and the lookup
  FAILS OPEN — so a name the manifest does not model is built by no lane and skippable by no
  lane, and its verdict is a STALE message indistinguishable from a cell that ran and failed**
  (issue 1016; 19 such spellings existed, all dead — the `-a9` aliases, `build-rs-*`, the bare
  `"build"` fallback). Gate: `check-west-leaf-vocabulary`, which harvests the alias table, the
  `require_west_leaf_in_lane` call sites AND every `…/zephyr/zephyr.{exe,elf}` path literal.
  A narrow BUILD with an un-narrowed RUN — a bare `cargo nextest`, which no preflight reaches —
  now reads the build STAMP: `recorded_build_omits()`, on the FAILURE path only, so a fresh
  fixture can never be laundered into a skip. New runtime tests join a
  matrix: cells in `matrix::CELLS` / `interop::CELLS` (RFC-0051; phase-331 W4 put workspace RMW
  cells there too), not new hand-coordinated files — the consolidation plan is phase-329.
- **Fixture mtime treadmill:** any pull/rebase — and any `git stash push`/`pop`, which rewrites
  tracked files just the same — refreshes source mtimes → EVERY prebuilt fixture
  reads STALE. `just format` rewrites only files it changes, and only TRACKED ones
  (rustfmt per file since issue 2464, so no `generated/` member), yet a format run that
  changes anything still stales what depends on it: format BEFORE building fixtures. **A refresh re-arms the in-tree CLI's source stamp too, not just fixtures
  (issue 0466)** — and the order is load-bearing: rebuild the CLI FIRST (`just setup-cli`),
  THEN fixtures, because fixtures key on that stamp; doing it the other way re-stales
  everything you just built. `just check tier-preconditions` reports every unmet
  precondition at once (CLI, leaf `nros sync`, build sources, fixtures for the lane)
  instead of one per attempt; it runs at the head of `just ci`. Rebase once → rebuild affected fixtures → test WITHOUT pulling again. Core-crate
  or repr(C)-struct changes ⇒ wipe workspace build dirs (incremental mixes pre/post-append
  objects → garbage-pointer SEGVs). Long-unrebuilt families "pass" on museum binaries — trust
  only a fresh full sweep, and re-measure any perf number on cleanly rebuilt fixtures before
  filing an issue from it (→ archived issues 0148/0164). A `nros` CLI rebuild also stales every
  WORKSPACE fixture (the codegen tool is in the input signature + CONFIGURE_DEPENDS since #182 —
  rebuild the family, don't debug the "runtime bug").
- **A STALE verdict is ABSORBING — read the `probe:` and NOT RUN lines before believing it**
  (issue 0445). The fixture never launches, so whatever it would have done at runtime is
  replaced by a message that explains itself; issue 0444 hid behind 0442 for exactly that
  long, and my first explanation of the symptom was plausible and wrong. Verdicts now print
  what the probe examined and exempted, and count consecutive non-running resolutions —
  `x2+` means suspect the probe, not just the fixture. `just fixture-staleness` lists every
  coordinate producing no runtime result. Exemptions have ONE spelling
  (`nros_tests::fixtures::staleness::exempt_probe_input`, gated by
  `check-staleness-probe-exemptions`) because per-arm subsets ARE 0442.
- **A test result is only about the tree its FIXTURES were built from — check the mtimes
  before filing (issues 0859/0860/0861/0862, all four retracted).** A sweep, then a rebase,
  then reading the sweep's output is four ghost issues: the artifacts were built at 03:19
  against a tree rebased past 04:48, so each red reproduced a bug that had ALREADY BEEN
  FIXED, in convincing detail. Two of the four also got a confident wrong ROOT CAUSE written
  into them (an allocator that was fine; a "no compilation inside tests" violation in a test
  that answers in 82 ms), which is worse than the bogus filing — it aims the next person at
  a dead end. Before filing from a failing fixture: `stat -c '%y' <artifact>` against
  `git log -1 --format=%ci` of the code being blamed, and re-run the single test SOLO — a
  60 s timeout under a 32-way build was 0.082 s alone. `Real failures: N` from the junit
  rewrite counts what the RUN saw, not what is true of HEAD.
- **Test greps use `nros_tests::output::*` constants, never literal strings** — example
  banners/markers get slimmed (phase-277 broke ~10 tests grepping `"Result:"`/`"[OK]"`/old
  banners while delivery worked). If a test times out, FIRST diff the grep pattern against what
  the fixture actually prints. → archived issues 0157/0164.
- **Test names describe behavior, not phase numbers** (`zephyr_xrce_service_e2e`, not `phase212_n9_…`).
  Phases go stale; cross-ref a phase in a doc-comment, never the identifier. → AGENTS.md Testing.
- **Two test-intent lists (RFC-0051 / phase-324):** `matrix::CELLS` = baked/self-contained;
  interop & bridge cells live in `interop::CELLS` (nano `Cell` + peer + dir + build + test) —
  they have NO `fixtures.toml` row (ephemeral peer, west-leaves/native nano side). Gated by
  `matrix_fixture_coverage.rs` G1–G4; each interop test carries an `interop::assert_test_bound`
  coordinate tripwire. Don't add an interop test that hand-picks a fixture without a matching
  `interop::CELLS` row. `ros_editions_e2e` is the docker edition axis (#0327), not a cell.
- **Deleting a test target strands its `.config/nextest.toml` override, and a stale `binary()`
  is a PARSE ERROR, not a no-op** (issue 0743) — "operator didn't match any binary names" kills
  EVERY nextest run in the repo, not just that lane, and `just check` never notices because it
  runs no nextest. Gate: `check-nextest-binary-filters`. A stale `test()` degrades the other
  way — silently inert, dropping its timeout/retries/test-group (five did, phase-329 W1) — and
  is NOT statically checkable: those are rstest-generated case names (`Platform__Nuttx`) that
  appear nowhere in the sources. Delete the override with the target, or keep the note in a
  COMMENT.
- **Bare `cargo nextest` counts `lane_skip!` panics as FAILURES** — only `just test-all`'s
  junit rewrite makes `[SKIPPED:lane]` a skip. Read the panic text before filing a bare-run red
  as a regression; an `[UNMET PRECONDITION]` red is real everywhere (provision, or narrow the lane).
  And full-sweep QEMU lanes flake under load (287-W7: six nuttx lanes failed 3/3 in-sweep, passed
  solo) — retest a QEMU red SOLO before filing. A "solo red" can ALSO be a stale-build artifact,
  not code (issue 0268: the sizes-header mirror race made incremental trees red and clean trees
  green — a bisect whose steps rebuilt clean "converged" on a docs-only commit). When a bisect's
  first-bad is implausible for the symptom, the test tracked a confounder (build state, load,
  ports) — rerun one rev N times before trusting any boundary. → AGENTS.md Test Pitfalls.
- **A per-build config header lives in cargo's `$OUT_DIR` ONLY (issue 1824).** The flat
  `$CARGO_TARGET_DIR/nros-{c,cpp}-generated/` copy and its `.h.stamp` are gone — every
  reader took the header from whichever build wrote it last, and the stamp's orphan was
  issue 0834's absorbing state, which went with it. A non-cargo consumer runs its cargo
  under `scripts/build/cargo-out-dir-headers.py --dest <dir>` (shell:
  `nros_cargo_placed`) and asks `nros locate artifact <c|cpp>-include --placed-dir <dir>`,
  which REFUSES a header without one; a cargo dependent reads `DEP_NROS_{C,CPP}_CONFIG_INCLUDE`.
  A C++ build places `nros-cpp nros-c` — its C header is nros-c's build script's.
- **`rm -rf` + rebuild is an ANTIPATTERN — it destroys the evidence and fixes nothing.**
  The build system supports incremental builds; if an incremental build produces a wrong
  artifact, that is a MISSING DEPENDENCY EDGE and the edge is the bug. Wiping proves only
  that a full build works, which was never in doubt, and it costs the one reproduction you
  needed to find the edge. It also teaches the next person that the tree is untrustworthy,
  so they wipe too, and the real defect never gets filed.
  Before reaching for `rm -rf`, in this order: `ninja -C <dir> -t query <target>` (does the
  artifact actually depend on what changed?), `touch` the input and confirm a relink, and
  read the `.d`/`build.ninja` edge. Issue 0475 is the canonical case — a lib inside a raw
  `-Wl,` flag gets NO edge, and the fix was `LINK_DEPENDS`, not a wipe.
  The rule has exactly one exemption, about a build that CANNOT converge: a
  core-crate/`repr(C)` change mixing pre/post-append objects. (The sizes-header mirror's
  unrepairable stamp state, issue 0834, was the second until issue 1824 deleted the
  stamp.) Outside it, if you wiped
  and it worked, you have a lead — not a diagnosis; say so, and go find the edge.
  **When a GENERATED build file is itself the problem, re-configure — do not wipe.**
  `cmake <build-dir>` re-runs the host configure from the cached settings and regenerates
  `build.ninja` in place. This is the escape hatch for the one state ninja cannot recover
  from on its own: `multiple rules generate <x>` is raised at LOAD, before any rule runs,
  so ninja can never re-run cmake to fix itself (issue 0882 hit exactly this after a
  half-applied fix). `just reconfigure-stale` does it across the tree, re-runs `cmake` on
  the ones that fail, and REPORTS rather than deletes anything it cannot repair (a wedged
  dir is the only reproduction of whatever wedged it). `just reconfigure-stale check`
  reports without repairing; gate `check-reconfigure-stale` is its negative control, since
  "N build dir(s) load" is also what a probe that can never fail would print.
  **"Does it LOAD" and "will it BUILD" are different questions, and for two weeks it
  asked only the first** (issue 1406). Ninja does not stat an edge's inputs until it runs
  the edge, so a manifest naming a source retired on 2026-09-04 loads fine — 38 did, in
  the OK column, until one killed the native fixture build as a `cc1plus: fatal error …
  No such file or directory` 400 lines into a log. Second sighting of one blind spot: the
  first was 130 caches holding a deleted `CMAKE_MAKE_PROGRAM`, invisible for the same
  reason (the probe asked ninja; ninja never looks). `scripts/lib/ninja_stale_refs.py`
  now answers BOTH — edge inputs minus declared outputs, plus `CMakeCache.txt`
  `:FILEPATH=` values **outside** the build dir (inside it they are this build's own
  byproducts, so the exclusion is structural, never a list of variable names). 75 of 350
  dirs stale on first run; +2 s over 352 dirs, and the fast line is untouched because the
  gate runs the SELFTEST, not the scan. That selftest's four original cases all wedge the
  manifest so it cannot PARSE, and all four passed the day this was filed — a manifest
  that LOADS and names a missing input is now case 6.
- **Build-side stale probes must watch the same inputs as test-side gates** — a probe that misses
  `generated/**` lets a museum binary pass every sweep while tests fail STALE (issue 0196).
- **Sweep contract:** every `just <plat>` invocation needs `source ./activate.sh` first (PATH wires
  `nros`). `just doctor` enforces it. The pre-218
  `export PATH="$HOME/.nros/bin:$PATH"` is insufficient.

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
