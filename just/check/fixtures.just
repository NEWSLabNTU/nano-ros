# nano-ros gates: fixtures
#
# Test fixtures, the lane/coordinate machinery, and the nextest
# filters that decide what runs.
#
# One of the topic files `just/check.just` imports. The names stay FLAT -- a
# gate is still `just check <name>` -- because `import` merges definitions
# rather than namespacing them, and ~350 references across docs, scripts and
# workflows spell them that way.
#
# Adding a gate here does not touch any other file, which is the point: for
# most of this repo's life every new gate appended to ONE file, and
# `just/check.just` became the worst conflict surface in the tree at 48 of
# 300 commits.

# Issue 0900 (option 3) -- does an image's NROS_EXECUTOR_ACTION_CLIENTS agree
# with what it actually LINKS? The knob decides how many executor arena slots
# are budgeted at the worst-case (ActionClient) size, and the arena is inline on
# the TASK STACK, so `just mem-report` cannot see it: the checkable thing is the
# ENTITY that justifies the size, and `nm` reads a cross ELF perfectly well.
# This is the only half of 0900 that reaches embedded images -- the
# sidecar/metadata half cannot, because a cross-compiled component is
# unprobeable by construction.
#
# NOT a fast-lane gate — `.config/gate-lane-exempt.txt` says so, and
# `build-test-fixtures` runs it. Phase-413 W7 / issue 1001: it reads BUILT
# IMAGES, so on the fast line it examined nothing on every pull request (it
# exited 78 and recorded a SKIP) while costing a developer with a populated
# tree a repository walk that is minutes on a cold page cache. It now runs
# where images are a precondition rather than a coincidence, over roots DERIVED
# from the fixture manifest, and examining nothing is a FAILURE.
#
# ~4 s on a fully built 100 GB dev tree: one `nm` per image, no compilation.
[metadata("tier", "post-build", "reads BUILT IMAGES; `build-test-fixtures` runs it (phase-413 W7, issue 1001)")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0900")]
action-client-arena-budget:
    python3 scripts/check-action-client-arena-budget.py

# Per-example rustfmt --check (AST-only, no codegen/deps). The `check.yml`
# per-example-fmt step as a recipe (SSoT). Issue 2464: the file set and the
# rustfmt call live in `scripts/build/rustfmt-tracked.sh`, which `just format`
# runs too, so the formatter and this gate cannot disagree about a file.
#
# issue 0320 — this invokes `rustfmt` DIRECTLY, not `cargo fmt`. `cargo fmt`
# shells out to `cargo metadata`, which loads the leaf's `.cargo/config.toml`,
# which does `include = ["…/nros-patch.toml"]` — a file `nros configure` GENERATES
# and `.gitignore` excludes. A fresh checkout does not have it, so on CI every
# leaf died with:
#
#   error: could not load Cargo configuration
#     failed to load config include `../../../../../nros-patch.toml`
#
# That held `pr-checks` red on main for 60+ consecutive runs. Since phase-315
# the same call also needs the generated `nros-selection` facade crates,
# because a workspace member's `[dependencies]` path-dep must exist for
# `cargo metadata` to resolve at all.
#
# The deeper problem was placement: this gate lives in `check-fast`, whose
# contract is "BUILDLESS, SOURCE-FREE … no cargo tree/metadata". `cargo fmt`
# violated that. Formatting needs no dependency graph, so calling `rustfmt`
# per file honours the tier and cannot regress this way again.
[private]
[metadata("topic", "fixtures")]
[metadata("family", "fmt")]
[metadata("issue", "docs-2464")]
example-fmt:
    NIGHTLY="{{NIGHTLY}}" bash scripts/build/rustfmt-tracked.sh examples --check

# issue 0718 — an example leaf builds in-tree (RFC-0026), so every build
# directory a recipe gives it must be named in that leaf's own .gitignore.
# The six threadx rust leaves ignored `build-cyclonedds` and not `build-zenoh`,
# and their c/cpp siblings ignored both, so no single leaf looked wrong.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0718")]
example-leaf-build-dirs:
    @python3 scripts/check-example-leaf-build-dirs.py

# issue 2470 — codegen writes a package's message crates into `generated/`
# beside its `package.xml`, which in a workspace is `<ws>/src/<pkg>/`. The
# three `nros-bench` workspaces ignored only the leaf-level `/generated/`, so
# `check-message-crate-identity` failed after any codegen. Static: it asks
# `git check-ignore` about every tracked workspace package.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2470")]
workspace-generated-ignored:
    @python3 scripts/check-workspace-generated-ignored.py

# phase-530 W2 (Ruling R30) — the side-by-side leaf census pre-pass names
# every failed leaf with its log's tail, and refuses a failed width or a bash
# without `wait -n -p`, against a fake checkout (no census is built).
[private]
[metadata("topic", "knobs")]
census-prepass-parallel:
    @./tests/census-prepass-parallel-tests.sh

# issue 2390 — the pre-pass's leaf list (`fixtures-manifest.py census-leaves`)
# includes the Zephyr `west` rows, which every other listing keeps out, so a
# Zephyr leaf counted by its census has it taken before its configure.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2390")]
census-leaves-west-rows:
    @./tests/census-leaves-west-rows-tests.sh

# issue 2911 -- the pre-pass's image list (`fixtures-manifest.py census-images`)
# includes every compile-check row configured by `nros build` (the predicate
# the west builder runs it on), so an owned entry sized by its census has the
# census taken before its configure.
[private]
[metadata("topic", "knobs")]
[metadata("issue", "docs-2911")]
census-images-compile-check-rows:
    @./tests/census-images-compile-check-rows-tests.sh

# issue 2421 — under a FIFO pool, a fixture build dir is handed to
# `nros dev jobserver repair-makes` before its build runs a cached make older
# than 4.4 (cmake-cache-guard.sh rule 5); checked against a stub CLI.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2421")]
cmake-guard-stale-make:
    @./tests/cmake-guard-stale-make-tests.sh

# issue 2424 — every `fixtures-manifest.py` subcommand runs clean
# against the real manifest. Its consumers read it through `< <(...)`, which
# drops the exit status, so a crashing subcommand reads as an empty listing.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2424")]
fixtures-manifest-subcommands:
    @./tests/fixtures-manifest-subcommands-tests.sh

# phase-340 P2 — nothing may write an `examples/**/target/` dir. That is the
# invariant item 7 / P4 stands on (`examples/**/target-*/` is globally ignored;
# a plain `target/` survives only through 391 per-leaf .gitignore files), and it
# was being broken by a SECOND build path with no manifest row — hence no
# coordinate, hence no shared cargo group. See the script's header for the
# measurement. Self-tests its own classifier on every run.
[private]
[metadata("topic", "fixtures")]
[metadata("guideline", "GL-0151")]
example-leaf-target-dirs:
    @python3 scripts/check-example-leaf-target-dirs.py

# issue 1866 — the cmake side of the same question: every `build-<rmw>/` name
# `Rmw::build_dir()` returns (plus `build/`), under every fixture row's `dir`,
# is ignored — asked of git itself (`check-ignore --no-index`), so a leaf with
# no per-leaf `.gitignore` cannot leave its build tree untracked again.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1866")]
fixture-build-dirs-ignored:
    @python3 scripts/check-fixture-build-dirs-ignored.py

# Phase 118.I.5 — keep collapsed examples from regrowing a retired RMW
# directory axis without an explicit documented carve-out.
[private]
[metadata("topic", "fixtures")]
example-matrix:
    @bash scripts/check-example-matrix.sh

# issue 1108 / phase-452 W1 — build every copy-out template FROM A COPY.
#
# `examples/templates/` is the one part of the tree a stranger copies, and
# nothing built it: the static gates beside this one ask about the files, and a
# template can satisfy every one of them while `nros build` refuses it. Its
# first run found two real defects that had been green for the template's whole
# life — an unresolvable `<depend>nano-ros</depend>`, and a Rust manifest
# path-depping five levels up into this checkout, so it built in place and
# nowhere else.
#
# On the BUILD lane, not the fast one, because it really does build: the whole
# set measured ~8-9 min locally, one copy at a time, ~4 GB peak in $TMPDIR
# (issue 1453). It reads no fixture stamp and no generated binding; what it
# DOES resolve — the in-tree CLI, `nros-launch-resolve`, the `-sys` sources,
# Corrosion, a ROS `std_msgs`, and for the FreeRTOS sub-projects the pinned
# compiler + kernel + lwIP — is what a job running it must provision, and it
# checks the two tools FRESH before building anything. So it satisfies
# `check-lane-contracts` on a lane that pays for those: since issue 1453 that
# includes the merge queue, via gate.yml's `check-template-copy-out` job
# (`merge_group` + `workflow_dispatch`; `check merge-group-gates` holds the
# placement).
# issue 1058 / 1412 / phase-452 W2 — COMPILE what `nros new` emits.
#
# The scaffold tests verify every variant by substring match (~30 of them) and
# nothing builds the result, so they answer "did we emit the string we meant to
# emit" — a question about the template, not about the scaffold. A user's first
# build is the first compile the emitted code ever gets.
#
# Its first real run found the Rust component template built on the `Component*`
# trait family retired in 212.N.12, broken for three and a half months (#1412).
#
# BUILD lane, not the fast one: ~1 min for six variants warm, and it needs the
# in-tree CLI. It builds everything it resolves, so `check-lane-contracts` holds.
[private]
[group('units')]
[group('needs:cli')]
[group('uses:scratch-tree')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1108")]
scaffold-builds:
    #!/usr/bin/env bash
    set -euo pipefail
    # phase-543 W2 — one unit per nextest test; `@self-test` is a unit.
    if [ -n "${NROS_GATE_UNIT:-}" ] || [ "${NROS_GATE_LIST_UNITS:-}" = 1 ]; then
        exec bash scripts/check-scaffold-builds.sh
    fi
    bash scripts/check-scaffold-builds.sh

# issue 2239 — the rule both build gates above and below use for their scratch
# trees outside the checkout (`scripts/build/gate-scratch.sh`). A passing tree
# goes at once. A failing one is kept until the next run of the same gate and
# scope. An interrupted one goes on the way out, or at the next run after a
# SIGKILL. Its negative controls need no CLI or compiler, so this runs on the
# fast line.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-2239")]
[metadata("guideline", "GL-0157")]
gate-scratch:
    @bash scripts/build/gate-scratch.sh --self-test

# phase-489 — how those two build gates run their units: a few at a time, each
# reported in unit order with its status (`scripts/build/gate-units.sh`). Its
# controls need no CLI or compiler, so this runs on the fast line too.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "tool-tests")]
gate-units:
    @bash scripts/build/gate-units.sh --self-test

# The count a gate lane prints at its end (`scripts/build/pool-token-leak.py`,
# run by `nros_pool_own` inside its make recipe): tokens the pool did not get
# back, next to the gates the harness stopped on a signal. Its controls are a
# real FIFO counted without taking a byte, the record directory, and each
# report shape. Buildless, so the fast line.
[private]
[metadata("topic", "knobs")]
[metadata("family", "tool-tests")]
[metadata("guideline", "none", "a lane's pool reports the tokens it did not get back; no guideline states it yet")]
pool-token-leak:
    @python3 scripts/build/pool-token-leak.py --self-test

# issue 2664 — the fixture build refuses a native-simulator image linked with
# no unwind search table (`scripts/build/zephyr-fixture-run-one.sh`). This is
# the check's own controls: a sound executable, a header with no table, one
# indexing 0 FDEs, no header at all, and ld's line found in a log. Needs only
# a host C compiler, so it runs on the fast line.
[private]
[metadata("topic", "fixtures")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-2664")]
unwind-table:
    @python3 scripts/build/check-unwind-table.py --self-test

# phase-535 W3 — the rule `workspace-fixtures-build.sh` fans its rows out by:
# rows that write a common cmake configure, cargo target dir or generated
# entry are one build unit and stay serial; units run at once. Buildless, so
# the fast line. `workspace-fixtures-build.sh <platform> --plan` prints the
# partition over the real manifest.
[private]
[metadata("topic", "fixtures")]
[metadata("family", "tool-tests")]
workspace-fixture-units:
    @python3 scripts/build/workspace-fixture-units.py --self-test

# The batch form of the workspace-fixture signature (one shared tool and
# per-dir manifest pass for many rows) gives each row the bytes its one-row
# form gives it. Buildless, so the fast line.
[private]
[metadata("topic", "fixtures")]
[metadata("family", "tool-tests")]
workspace-fixture-signature-batch:
    @bash scripts/build/workspace-fixture-signature.sh --self-test

# issue 2481 — every `[[workspace_fixture]]` (platform, lang) is reached by a
# recipe's `workspace-fixtures-build.sh <platform> [lang]` call. A language
# filter left the bare-metal C/C++ rows built by no lane. Buildless.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2481")]
workspace-fixture-lang-reach:
    @python3 scripts/check-workspace-fixture-lang-reach.py

#
# phase-489 W8 — `NROS_TEMPLATE_COPY_OUT_SHARD=<k>/<n>` builds one share of the
# units (projects, scaffolds, the self-test). The n shards together build
# every unit exactly once; see the script's "Shards" section. The merge-queue
# job runs three. `NROS_TEMPLATE_COPY_OUT_PRELOAD_LAST` names work its last
# shard runs besides, so the split can balance around it.
# issue 2219 — `NROS_TEMPLATE_COPY_OUT_PART=zephyr|no-zephyr` keeps one of two
# complementary parts (the units on the Zephyr road, and the rest), and
# composes with the shard: the merge queue runs `zephyr` on a runner with a
# west workspace and `no-zephyr` as the three shards. The self-test is a
# `no-zephyr` unit, so the `zephyr` part never runs it.
[private]
[group('units')]
[group('needs:cli')]
[group('uses:scratch-tree')]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2219")]
[metadata("guideline", "GL-0044")]
template-copy-out:
    #!/usr/bin/env bash
    set -euo pipefail
    args=()
    [ -z "${NROS_TEMPLATE_COPY_OUT_PART:-}" ] || args+=(--part "$NROS_TEMPLATE_COPY_OUT_PART")
    if [ -n "${NROS_TEMPLATE_COPY_OUT_SHARD:-}" ]; then
        args+=(--shard "$NROS_TEMPLATE_COPY_OUT_SHARD")
        [ -z "${NROS_TEMPLATE_COPY_OUT_PRELOAD_LAST:-}" ] || args+=(--preload-last "$NROS_TEMPLATE_COPY_OUT_PRELOAD_LAST")
    fi
    if [ "${#args[@]}" -gt 0 ]; then
        exec bash scripts/check-template-copy-out.sh "${args[@]}"
    fi
    # phase-543 W2 — under the nextest harness the script lists or runs ONE
    # unit (`NROS_GATE_LIST_UNITS` / `NROS_GATE_UNIT`), and `@self-test` is
    # one of them, so it is not run a second time here.
    if [ -n "${NROS_GATE_UNIT:-}" ] || [ "${NROS_GATE_LIST_UNITS:-}" = 1 ]; then
        exec bash scripts/check-template-copy-out.sh
    fi
    bash scripts/check-template-copy-out.sh

# Issue 1925 — the two gates above copy a project OUT of the checkout, where
# `find_package(nano_ros)` has no walk-up and a bare `cmake` takes its root from
# the caller's environment: none in a clean shell (configure fails), the PARENT
# checkout in a linked worktree (the gate measures the wrong tree, 1280's
# class). `just` hid it by exporting this checkout's root to every recipe. Every
# gate-script configure goes through `nros_copy_out_cmake_configure`, which
# names THIS checkout; this runs the helper against a stub `cmake` under a
# foreign inherited root, and refuses a bare configure in a gate script.
# FAST lane: no build, no SDK — a stub and a grep.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1925")]
copy-out-cmake-root:
    @bash scripts/check-copy-out-cmake-root.sh

# Issue 1926 — a verdict row records a tool's output whatever it says, and a
# stale in-tree `nros` refusing to run was recorded as a configure's verdict,
# then reused after `just setup-cli` (the signature watches the CLI's codegen
# fingerprint, not its source stamp). `_cc_write_verdict_stamp` refuses to
# record a CLI self-refusal and `cc_row_reusable` refuses to reuse one; this
# checks the refusal markers still occur in `stale_guard.rs`, that the stamp
# has one writer, and runs the real bodies against staged dirs.
# FAST lane: no build — a grep and three staged dirs.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1926")]
verdict-cli-refusal:
    @bash scripts/check-verdict-cli-refusal.sh

# Issue 1025 -- a packer must not invent the row's cargo args or env. The shared
# cargo group key is a function of (platform, args, env); a consumer supplying
# two of the three gets a directory the build never wrote to, and only once that
# row gains a variant. Silent until then, which is how every ESP32 QEMU flash
# image stopped being packable without a single lane going red.
[group("check")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1025")]
[metadata("guideline", "GL-0145")]
fixture-artifact-dir-inputs:
    @python3 scripts/check-fixture-artifact-dir-inputs.py

# Issue 1581 — every embedded cargo IMAGE row bakes a locator its board READS.
# The bringup's `[image.<id>] locator` reaches every board; a row's
# `NROS_ENTRY_LOCATOR` env reaches only boards that `option_env!` it. Four images lost
# their locator when phase-383 deleted the entry packages that carried it, and
# dialled the board default while the test's router listened elsewhere — one of
# them beside a row env that looked like a bake and reached nothing. Buildless:
# the manifest, the bringups, and a grep that VERIFIES the reads-env table.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1581")]
image-locator-bake:
    @python3 scripts/check-image-locator-bake.py

# The fixture lane prunes a linked C/C++ image's cargo intermediates (issue
# 2702), and a row that sets `keep_cargo_intermediates` is never pruned: a gate
# reads them (re-cut 6 -- the identity budget measured nothing for eight days).
# The self-test builds both shapes and checks the prune keeps the right one.
[private]
[metadata("topic", "fixtures")]
[metadata("family", "tool-tests")]
prune-keeps-kept-rows:
    @bash scripts/build/prune-cargo-intermediates.sh --self-test

# The rows of examples/fixtures.toml include rows DERIVED from the board
# packages (phase-577 W7) and derived fields (a generated cmake image's
# `build_subdir`), so a reader that parses the file itself sees neither. Re-cut
# 6's tier 2 nightly went red on one (`baked_locator`, "no row"). Every reader
# goes through the manifest reader; an exemption names why its answer cannot
# depend on a derived row. Buildless, self-testing.
[private]
[metadata("topic", "fixtures")]
[metadata("guideline", "GL-0053")]
fixture-row-readers:
    @python3 scripts/check-fixture-row-readers.py

# issue 0720 — a test asks a fixture resolver for an artifact BY NAME, and a
# name no CMake target produces resolves to a missing path, which the test
# reports as a `fixture missing` SKIP. So the failure mode is silence, not red.
[private]
[metadata("topic", "spellings")]
[metadata("issue", "docs-0720")]
fixture-binary-names:
    @python3 scripts/check-fixture-binary-names.py

[private]
[metadata("topic", "fixtures")]
fixture-groups:
    @python3 scripts/check-fixture-groups.py
    @bash packages/testing/nros-tests/tests/fixture_group_collision_gate.sh

# Issue 1707 — the Zephyr fixture lane's ninja path regenerates a retargeted
# row's west application BEFORE ninja, and a configure that read an application
# rewritten under it is refused. Buildless: stub `nros`/`ninja` plus `cmake -P`.
[metadata("topic", "zephyr")]
[metadata("issue", "docs-1707")]
zephyr-app-regen:
    @bash packages/testing/nros-tests/tests/zephyr_fixture_app_regen.sh

# Issue 0406 — a fixture builder narrowed to an id it cannot match must FAIL,
# not exit 0 having built nothing. Buildless: exercises the shared guard and
# one real builder invocation that stops before any compilation.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0406")]
fixture-id-guard:
    @bash scripts/check-fixture-id-guard.sh

# Issue 1403 — every fixture/jobserver `make` runs under
# `scripts/build/make-stall-watchdog.py`, which turns "make idle with no child"
# into a diagnostic file plus a `NO VERDICT: jobserver stall` exit (rc 75)
# instead of a hang. Runs the REAL watchdog against fake makes: a stalled one
# must be caught (the negative control, every run) and a busy, failing, quick
# or disabled one must pass through untouched. Buildless, ~10 s.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1403")]
make-stall-watchdog:
    @python3 scripts/check-make-stall-watchdog.py

# Issue 1403 — the watchdog only answers for the makes it WRAPS. Every `make -j`
# / `--jobserver-style` / `make_args` invocation in justfile, just/ and
# scripts/ must carry `make-stall-watchdog.py` in the same command; the sweep
# that resolved 1403 found four that did not. Static, with a self-test.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1403")]
jobserver-makes-watched:
    @python3 scripts/check-jobserver-makes-watched.py

# Issue 2683 — the gate lane's load sampler (`scripts/build/run-load-sampler.py`)
# names gates and, with `NROS_GATE_WAITS=1`, what their threads waited on. Its
# self-test holds the parts that read as plausible when wrong: attribution by
# this run's id (another worktree's lane of the same name is not this one),
# the wait-channel classes, and the per-gate wait table. Pure, ~0.1 s.
[metadata("topic", "fixtures")]
[metadata("issue", "#5763")]
load-sampler:
    @python3 scripts/build/run-load-sampler.py --self-test >/dev/null

# Issue 2119 (1638's class) — a script that runs the PINNED make as a jobserver
# puts that make's directory first on PATH before the run, so a child that finds
# `gmake`/`make` by name (a cmake "Unix Makefiles" configure) joins the fifo
# pool with the same make 4.4, not the system 4.3. Same detector as the gate
# above; one helper, `nros_pinned_tool_path_prefix`. Static, with a self-test.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2119")]
pinned-make-path-exported:
    @python3 scripts/check-pinned-make-path-exported.py

# Issue 1264 — `nros_platform_rmws` (and the fixture-id-guard functions above,
# which share its `nros_manifest_query` helper) must report a manifest parser
# that failed to even START as a PARSER failure, never as "this platform/id
# does not exist". Buildless: sources the library and calls its functions
# directly, once against a fake `python3` that dies the way a python3.10 host
# with no tomllib/tomli does.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1264")]
platform-rmws:
    @bash scripts/check-platform-rmws.sh

# Issue 0835 — a fixture staleness probe decides from the ARTIFACT's BYTES, not
# from whether the build did work. Corrosion's cargo step is an always-dirty
# edge and the phase-340 cargo groups evict rows nobody touched, so an
# activity-keyed probe reports work on EVERY run forever: it reported the same
# 17 cmake cells + 23 rust rows stale on a tree whose `lane=all` build had just
# gone green, which is what failed ~190 tests on every `just ci matrix`.
#
# Fixed in 2fa1ed09f with nothing guarding it. This runs the REAL probe scripts
# against a two-file cmake cell and a one-binary cargo leaf, and carries its own
# negative control: the pre-fix decision rules are re-applied to the same trees
# and must FIRE.
[group('needs:cli')]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0835")]
fixture-staleness-probes:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja cargo cc; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    # The probe asks the CLI for the platform's cargo profile, so the leaf
    # cannot be built without it — and a missing CLI would surface as every case
    # failing on `profile ... is not defined`, which reads as a probe defect.
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — $NROS_CLI, else this checkout's CLI; never PATH.
    _cli="$(nros_cli_bin --checkout-only)" || _missing="$_missing nros(just setup-cli)"
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip fixture-staleness-probes "missing:$_missing"
        exit 0
    fi
    export NROS_CLI="$_cli"
    ./tests/fixture-staleness-probe-tests.sh

# phase-489 W6 — a fixture group's single-package leaves each get their sizing
# class's own cargo build dir (`nros dev image leaf-system --write-settings
# --target-dir`), in BOTH the build and the staleness probe. Without it every
# row after a different leaf recompiled the core crates (~12.7 s a row, ~50
# rows, on a re-run with no change). Stub CLI; no build needed.
[private]
[metadata("topic", "fixtures")]
leaf-row-build-class:
    @./tests/leaf-row-build-class-tests.sh

# A fixture stamp may not claim what the build did not achieve. The stamp used
# to record the lane's NOMINAL coordinates, so a module that skipped a missing
# prerequisite still read as covered and the run skipped its tests to a green
# sweep (phase-411 W1).
# Issue 1582 — two images, or two west leaves, that BUILD INTO ONE OUTPUT.
# `realtime-rust` declared `[image.zephyr]` in two bringups; a generated entry
# is keyed on the image id, so both west leaves were configured on one
# `build/zephyr-zenoh/zephyr_entry/` application and the authored-sched-task image
# booted the derived-sched-task content. `check-west-leaf-vocabulary` asks whether a
# NAME is modelled, not whether two names share an input. Static: tracked
# `system.toml`s + `fixtures-manifest.py west-leaves`, ~0.2 s, self-testing.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1582")]
generated-output-collisions:
    @python3 scripts/check-generated-output-collisions.py

[private]
[metadata("topic", "fixtures")]
fixture-stamp-honesty:
    @python3 scripts/check-fixture-stamp-honesty.py

# The fixture manifest's own validators — every `[[workspace_fixture]]` and
# `[[compile_check_fixture]]` row must name files that EXIST and a target the
# CMakeLists/Cargo.toml actually defines.
#
# These validators shipped with no caller: `git grep validate-workspaces` found
# only the script's own usage text and dispatch. Unrun, they drifted until 74 of
# 86 workspace rows failed — the detector still looked for pre-RFC-0048 verbs and
# demanded a `[system].default_launch` that phase-296 retired. Both were checker
# staleness, not fixture breakage, and nothing could tell, because nothing ran.
# That is the issue-0309 silent-lane class: a gate nobody wires in decays into
# noise, then into a gate you cannot afford to turn on.
#
# Buildless and source-free (path existence + regex over tracked files), ~0.1s
# for all 112 rows, so it belongs in the per-push fast tier.
[private]
[metadata("topic", "fixtures")]
fixtures-manifest:
    @python3 scripts/build/fixtures-manifest.py validate-workspaces
    @python3 scripts/build/fixtures-manifest.py validate-compile-checks
    # Issue 0482 — plain `[[fixture]]` rows had NO validator at all, while the
    # other two kinds had one. A row missing `platform` or `lang` has no
    # coordinate, so it keeps building under `lane=all` and silently leaves
    # every coordinate-scoped lane; a row naming a typo'd `rmw` lands on a
    # coordinate no lane and no matrix cell can hold.
    @python3 scripts/build/fixtures-manifest.py validate-fixtures
    # phase-350 W0 (issue 0538) — `fixture-inventory.py`'s hand-authored list
    # asserts "this build is NOT in the manifest" for each of its rows, and had
    # NO consumer, so four of them went on asserting it after the build migrated
    # in — one of them a row phase-344 W2 added for exactly that reason. Same
    # shape as `examples_fixture_coverage.rs`'s stale-exception arm: an
    # exception that came true must fail, or the list rots into a false
    # negative read as authoritative precisely when someone audits coverage.
    @python3 scripts/build/fixture-inventory.py --check
    # phase-350 W1 (issue 0535) — the zephyr west leaves now have manifest rows,
    # but `zephyr-fixture-leaves.sh` still derives its own matrix, so the two are
    # briefly two spellings of one thing. This makes them unable to drift until
    # the emitter reads the rows. Read-only: the emitter runs no build tool.
    @python3 scripts/check-zephyr-fixture-rows.py

# Phase-535 W1 (RFC-0122 D5) — moving the example pairs into the language
# workspaces deletes directories, and a deleted directory can take the last
# fixture exercising a (platform, lang, driver, shape, launch, entry) with it
# while every test stays green. The floor may only grow.
[private]
[metadata("topic", "fixtures")]
example-coverage-ratchet:
    @python3 scripts/check-example-coverage-ratchet.py

# Phase-535 W1 — every `[image.*]`'s launch file exists, checked without a sync.
[private]
[metadata("topic", "fixtures")]
image-launch-files:
    @python3 scripts/check-image-launch-files.py

[private]
[metadata("topic", "gate-meta")]
lane-scope-consumers:
    @python3 scripts/check-lane-scope-consumers.py

# Issue 1900 — a test of a platform the lane did not select DESELECTS
# (`[SKIPPED:lane]`) whatever the host has: the scope check comes before any
# probe (issue 1758). Runs every platform-token `nros-tests` test under the
# `linux` scope with the emulators and RTOS trees hidden, and fails any that
# read the host first (`[UNMET PRECONDITION]`, a hand-written `[SKIPPED]`).
# A test that RAN and failed with no marker — an assertion, or a nextest
# TIMEOUT — is its own class with its own remedy (issue 2069): a failure
# fails; a timeout fails only if `test-lane-contracts` does not also run that
# test (`.config/lane-admission/gate.txt`), otherwise it is printed as a
# warning. Needs no fixture: an out-of-lane test stops at its first statement, and the
# two the scope admits that need a fixture are listed, not failed. ~30 s of
# run on top of the `nros-tests` test-binary build. Step of `just ci gate`.
[group("ci")]
[metadata("tier", "compile")]
[group('uses:root-target')]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1900")]
[metadata("guideline", "GL-0036")]
out-of-lane-deselected:
    @python3 scripts/test/check-out-of-lane-deselected.py

# phase-433 W4 / issue 1127 — `matrix_fixture_coverage.rs` G1 promises "a Runtime
# cell nothing runs ... fails here" and asserts that `tests/<test>.rs` EXISTS.
# This is the other half: every `Tier::Runtime` cell in `interop::CELLS` names a
# test binary some `just` recipe or workflow actually INVOKES. 8 of 17 did when
# it was written; the other 9 are `.config/interop-cells-without-runner.txt`,
# which only shrinks. Buildless — parses `interop.rs`, reads the justfiles and
# the workflows.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1127")]
interop-cell-runners:
    @python3 scripts/check-interop-cell-runners.py

# phase-433 W5 / issue 1127 — the half that outlives W4's runner gate. A cell can
# be aimed at and still never have met a peer: a skip becomes `<skipped>`, every
# consumer counts that as not-a-failure, and a cell that has skipped on every host
# since the day it was written is indistinguishable from one that passes. So what
# a live peer has ANSWERED is written down (`.config/interop-verdicts.toml`) and
# an absent entry means NEVER RUN — the default, so nothing here is satisfiable by
# a cell that never runs. This gate checks the ledger's integrity only, which is
# why it is green on a host with no ROS: real cell, required fields, cases that
# still exist, an OPEN issue behind every `fail`, and no BINDING test cited as
# evidence (`cases_bound_to_interop_cells` passes with no peer, forever — citing
# one would put the defect inside the fix). Issue 1191 added the half that says
# WHICH cell a case belongs to: four binaries host more than one Runtime cell
# (interop_e2e hosts five), so `interop::CASE_CELLS` maps case → cell and this
# gate checks that map against the cases each binary actually runs, both ways.
# Report: `just interop-verdicts`.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1127")]
interop-verdict-ledger:
    @python3 scripts/check-interop-verdicts.py

# Issue 0743 fallout — a `binary()` in .config/nextest.toml naming a deleted test
# target makes nextest refuse to PARSE the config, which kills every nextest run
# in the repo, not just that lane. It went unnoticed behind a green `just check`
# because `just check` does not run nextest; this gate is that missing coverage.
# `test()` names are deliberately NOT checked — they are rstest-generated case
# names that appear nowhere in the sources (see the script's header).
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0743")]
[metadata("guideline", "GL-0115")]
nextest-binary-filters:
    @python3 scripts/check-nextest-binary-filters.py

# Issue #5517 — `just test-ignored` runs every ignored test in the DEFAULT
# build, so a test ignored on a build-script cfg (`cfg_attr(not(<cfg>),
# ignore)`) runs where it cannot pass unless `[profile.ignored]` excludes it.
# That exclusion is authored; this derives the set from the sources and
# requires each name in it. Static, with a self-test negative control.
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("issue", "#5517")]
[metadata("guideline", "none", "a build-variant-owned ignore is excluded from test-ignored; no guideline states it yet")]
ignored-build-variant-owned:
    @python3 scripts/check-ignored-build-variant-owned.py

# Maintainer ruling 2026-11-02 — no `retries` anywhere in .config/nextest.toml.
# A test that passes only on a second attempt has a start race; fix the edge or
# narrow its test-group, never re-roll. 27 overrides carried one when the rule
# landed, each justified by a race since removed or a decision "left for later".
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("guideline", "GL-0111")]
nextest-no-retries:
    @python3 scripts/check/check-nextest-no-retries.py

# Issue #6376 — each nros-rmw-cffi integration test binary shares process-global
# state (a backend registered by name, file-level call counters) across its
# tests, and plain `cargo test` runs them on parallel threads: a red that moves
# between tests and passes alone, invisible to nextest. Every test opens with
# the crate's one serial guard; this refuses one that does not.
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("issue", "#6376")]
[metadata("guideline", "GL-0111")]
cffi-tests-serial:
    @python3 scripts/check/check-cffi-tests-serial.py

# Issue 2004 — a test that runs a matrix of cells in one `#[test]` PASSES over
# the cells outside the run's coordinates, and its stdout summary is the only
# record of which cells ran. nextest discards a passing test's output, so every
# such test must sit in the `success-output = "final"` override. The subject is
# derived: every test file calling `lane_scope::skip_note(` for a summary. It
# also refuses `--success-output never` on any command line, which outranks the
# override and kept the summaries out of every log after the first fix.
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2004")]
matrix-summary-visible:
    @python3 scripts/check-matrix-summary-visible.py

# Issue 1899 — a compile the kernel killed prints no diagnostic, so the first
# error line a failing fixture family shows is a consequence. The excerpt
# printer counts kills and names them first; this runs its self-test.
[group("ci")]
[metadata("topic", "fixtures")]
[metadata("family", "tool-tests")]
[metadata("issue", "docs-1899")]
log-first-errors:
    @bash scripts/build/log-first-errors.sh --selftest

# phase-373 W1 — every `test()`/`binary()` predicate in .config/nextest.toml must
# match at least one real test. The `binary()` half is already covered statically
# by `check-nextest-binary-filters` on the fast line; this is the `test()` half,
# which that gate cannot do because rstest case names appear nowhere in the
# sources. It needs the test binaries, so it runs from `test-all` rather than
# `just check`, which builds none.
[private]
[metadata("tier", "post-build", "needs the test binaries (listing IS building, issue 1500); `test-all` (justfile) runs it first, which `just ci tier1 run` / `just ci matrix` (run-matrix.yml) reach (issue 1739)")]
[metadata("topic", "fixtures")]
nextest-test-filters:
    @python3 scripts/check-nextest-test-filters.py

[private]
[metadata("topic", "fixtures")]
[metadata("guideline", "GL-0106")]
no-tracked-models:
    @bash scripts/check-no-tracked-models.sh

# issue 1501 — the other half of the model rule. `no-tracked-models` bans
# committing the artifact; this one asks whether the bringup that needs it can
# be REACHED by the only thing that produces it. `nros configure` scans
# `src/<pkg>/package.xml` or a root `package.xml` and rejects a dir with
# neither, so a self-pkg bringup declaring `[[component]]` without a
# `package.xml` has no producer for its model and refuses at every bake.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1501")]
self-pkg-package-xml:
    @python3 scripts/check-self-pkg-package-xml.py

# phase-383 W10.c — an example workspace ROOT is generated, never tracked.
#
# `nros build` emits it from the discovered packages plus `[image.*]` (RFC-0065
# D3); a tracked one is used AS-IS instead, so it silently overrides the
# declarations it came from. The class is "someone re-adds a hand-written root",
# and it already happened once during the migration that removed them — a
# `git add -A` re-added three, which `.gitignore` cannot prevent because it does
# not apply to files git already tracks.
[private]
[metadata("topic", "fixtures")]
no-tracked-workspace-roots:
    @python3 scripts/check-no-tracked-workspace-roots.py

# Issue 0652 — a `required-features` target no recipe enables is invisible:
# cargo does not report it as filtered, it simply never builds it, so it looks
# like coverage while running nothing. phase-510 W1 (RFC-0051 §7b) made the
# unit the TARGET, not the feature: every feature-gated test target, in every
# crate, must sit in a `.config/feature-lanes.toml` lane whose features satisfy
# its gate. The feature-level check this replaced passed while four targets
# behind reachable features ran nowhere.
[group("main")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-0652")]
[metadata("guideline", "GL-0035")]
required-features-reachable:
    @python3 scripts/feature-lanes.py check

# A test that can SKIP must be run by a runner that understands skips.
# `nros_tests::lane_skip!` PANICS with a `[SKIPPED:lane]` marker (Rust's harness
# has no native skip), and only `_nextest-tolerant` rewrites it before tallying —
# so a bare runner turns an out-of-scope test into a red naming a test the
# change never touched.
[private]
[metadata("topic", "gate-meta")]
[metadata("family", "skip-protocol")]
[metadata("guideline", "GL-0035")]
skippable-tests-tolerant:
    @python3 scripts/check-skippable-tests-tolerant.py

# issue 0445 / 0442 — every freshness probe shares ONE exemption rule and ONE
# verdict. A staleness verdict is absorbing: the fixture never launches, so the
# runtime result it would have produced is replaced by a self-explaining
# message. Issue 0444 hid behind 0442 (an exemption applied on one probe arm
# and not its sibling) for exactly as long as those cells read STALE.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0445")]
[metadata("guideline", "GL-0113")]
staleness-probe-exemptions:
    @bash scripts/check-staleness-probe-exemptions.sh

# issue 1129 / phase-450 W1 — converting a fixture-resolver `Err` is ONE
# decision and belongs in one place. This keys on the CALL (`require`), not on
# the wording a site chose, because keying on wording is exactly what it
# replaces: `check-skip-budget` grepped `not prebuilt` and saw 4 of 61 sites,
# because 57 said `not built`. A 62nd wording cannot reopen a rule that never
# read the words.
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-1129")]
fixture-require:
    @python3 scripts/check-fixture-require.py

# issue 1903 — a `require_prebuilt_artifact` path is in no manifest row, so the
# lane resolver can never call it out of lane: every gated sweep that reaches the
# call claims the artifact. Its `remedy` must therefore be a recipe the lane
# build (`build-test-fixtures`) runs, unless every binary reaching the site is
# one `test-all` excludes (an opt-in lane that builds before it runs).
# `cyclone_slirp_pair` named `just cyclonedds build-rmw`, which only
# `check rmw-cyclonedds` ran, so `just test linux` failed it as a broken promise.
# Sites, forwarding helpers, exclusions and the closure are all DERIVED.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1903")]
prebuilt-artifact-producers:
    @python3 scripts/check-prebuilt-artifact-producers.py

# Issue 0580 — a test must ASSIGN its ROS domain, never name one: a literal is a
# shared bus, and two concurrent runs colliding on it presents as WRONG DATA
# rather than as a collision.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-0580")]
[metadata("guideline", "GL-0032")]
test-domain-assignment:
    @bash scripts/check-test-domain-assignment.sh

# Issue 0991 -- the two inventories above are written LATER in a configure than
# they are READ, and the recovery three call sites described in comments
# ("CMAKE_CONFIGURE_DEPENDS, so ninja re-runs cmake by itself") was measured to
# never fire: `build.ninja` is written after the fragment, so the dependency is
# never stale. A memory-tight image therefore sized itself from the "nothing
# composed yet" placeholder on every clean build dir and failed at LINK naming
# 103160 bytes and no knob.
#
# This gates the mechanism that replaces it. It is a REAL configure plus a real
# `ninja`, not `cmake -P`, because the claim is about what ninja does with an
# mtime -- and the thing being fixed is a mechanism that read as working in
# every review while firing never. The control case reproduces that bug, so the
# gate would notice a fix that quietly stopped working.
#
# cmake + ninja only: `project(... NONE)`, no compiler, no nano-ros build, no
# codegen, ~2 s. Fast line, beside the two readers it protects.
# Issue 0870's neighbour, found while restoring `declared-qos-header` above: a
# test script with NO CALLER is a test that runs nowhere, and nothing detected
# it. `e569d9a55` -- a commit about which Zephyr SDK the CI image bakes --
# deleted that recipe and its lane entry, its message mentioning neither, and
# `tests/cmake-declared-qos-header-tests.sh` sat tracked and unreachable for a
# day while guarding phase-403 step 2's delivery half.
#
# The repo's recurring class one level up: a mechanism that is correct and
# unreachable. Every previous instance (0896, 0963, the flag-only selftest, the
# NuttX printk arm, `just xrce setup`'s short-circuit) was found by a human
# noticing, which is not a control.
#
# Pure `git ls-files` + line scan, no build, ~0.2 s -- fast line.
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-0991")]
test-scripts-have-callers:
    python3 scripts/check-test-scripts-have-callers.py

# Issue 1137 — if the PEER's bus is pinned, OUR side's must be too.
#
# Issue 1009 confined every DDS interop peer to loopback, and measured that
# pinning ONE side is worse than pinning neither (0 of 15, empty output). It was
# then half-applied: `ros2_env_setup_rmw_with_domain` builds a shell string, so
# the pin reached the `ros2` peer and never the bare `std::process::Command` our
# own binaries are spawned from. Two days later
# `cyclone_enumerates_a_stock_ros2_node` — which had PASSED live on 2026-08-30
# (issue 0927) — enumerated exactly one node, itself, against a stock talker
# that was up, because the talker sat on `127.0.0.1` with multicast off while
# our probe kept Cyclone's default interface. That symptom is
# indistinguishable from a broken `ros_discovery_info` reader, and was filed as
# one twice.
#
# Keys on the HOST peer helpers, never on the `Middleware` enum: `DockerRosEnv`
# names the same variants and its pairs are symmetric-UNPINNED (a container
# cannot read a host profile path), so pinning our half of one would create the
# bug rather than fix it.
#
# Pure `git ls-files` + line scan, no build, no ROS — fast line.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1137")]
[metadata("guideline", "GL-0142")]
dds-isolation-symmetry:
    python3 scripts/check-dds-isolation-symmetry.py

# Issue 1671 -- a lane that sets NROS_FIXTURE_FAILED_ROWS builds every fixture
# row past a failed one and records it; `set -e` still holds inside each row; the
# owner (`scripts/ci/fixture-rows-keep-going.sh`) fails on any recorded row; and
# both shared builders route every row through `nros_fixture_row`. Negative
# controls run on the normal path.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1671")]
fixture-row-keep-going:
    @bash scripts/check-fixture-row-keep-going.sh

# phase-591 W3 — the fixture-shard hand-off (`scripts/ci/fixture-shards.sh`):
# a shard selection is a partition, a packed fixture keeps its exec bit, a
# shard built at another commit is REFUSED (the museum-binary case: the
# freshness probes are mtime-based), a missing shard fails after the others
# unpack, and pinned source mtimes stay older than what was built. Buildless.
# (live-peer's pack set is derived from the fixtures manifest; its coverage
# check runs inside `live-peer-host-fixtures.sh paths`, on the normal path.)
[private]
[metadata("topic", "gate-meta")]
fixture-shards:
    @bash scripts/ci/fixture-shards.sh self-test

# issue 1650 (phase-477 W2) — every example root is BUILT by some fixture row,
# or records why not. Keyed on the census's SHAPE (examples/<plat>/<lang>/<name>,
# examples/workspaces/<ws>, examples/templates/<t>), never on a path list; the
# manifest is read through fixtures-manifest.py's own loaders. ~0.1 s, tracked
# files only; ratcheted reasons in `.config/example-build-coverage-baseline.txt`.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1650")]
example-build-coverage:
    @python3 scripts/check-example-build-coverage.py

# Issue 1845 -- every `nros-sdk.lock` a build can write in this checkout is
# gitignored. An unignored one is a `nros_source_manifest` input, so each entry
# build re-staled its sibling workspace fixtures. Asks git per workspace and
# project directory, and self-tests the old root-only rule on a throwaway repo.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1845")]
sdk-lock-ignored:
    @bash scripts/check-sdk-lock-ignored.sh

# Issue 1862 -- the workspace fixture builder refuses a row whose build left a
# file in the workspace that git neither tracks nor ignores, because the
# signature hashes it and it re-stales every row built there before. The ignore
# rules (`sdk-lock-ignored`, `fixture-build-dirs-ignored`) cover the writers
# known so far. This one is about what a build actually writes. The gate runs
# the helper's selftest: a new write is refused, while an ignored write and a
# file present before the build are not.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1862")]
unignored-build-writes:
    @bash scripts/build/unignored-writes.sh selftest

# Issue 2835 -- `NROS_FIXTURE_ID=<row id>` narrows the Zephyr west lane to
# that row's ONE leaf, and an id with no west leaf selects none, as every other
# fixture stage does. The emitter read only NROS_ZEPHYR_FIXTURE_FILTER, so the
# refusal hint's own spelling built the whole family. Records mode, buildless.
[group("checks")]
[metadata("topic", "zephyr")]
[metadata("issue", "docs-2835")]
zephyr-fixture-id:
    @bash tests/zephyr-fixture-id-tests.sh

# Issue 1325 -- `NROS_ZEPHYR_FIXTURE_FILTER` is matched per FIELD and
# repo-relative, in both Zephyr builders, through one helper
# (`scripts/lib/fixture-filter.sh`). A joined haystack let the checkout's own
# path and cross-field `.*` select every leaf, silently and at build cost. The
# gate runs the real leaf emitter from a checkout path named `448-xrce`.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-1325")]
fixture-filter-fields:
    @bash scripts/check-fixture-filter-fields.sh

# A driver that runs `nros build --offline` warms first, through the one
# entry every road shares (`nros_warm_leaf_cache`, scripts/build/leaf-cache.sh).
# Since issue 2444 an offline build reaches zephyr-lang-rust's own cargo inside
# west, so a driver that warmed only the repo root's graph failed offline on
# the first crate only the west app needed (live-peer, 2026-11-15:
# `annotate-snippets … --offline was specified`). File-level, buildless;
# self-tests a refusal on the normal path.
[group("check")]
[metadata("topic", "fixtures")]
[metadata("issue", "docs-2444")]
offline-build-warmed:
    @python3 scripts/check/check-offline-build-warmed.py

# Issue 3075 -- a `[[fixture]]` row's coordinate names the backend its build
# links. `rmw` defaults to zenoh in `row_coord()`, and the coordinate is what a
# lane-scoped fixture build selects on, so three rows linking XRCE with no
# `rmw` were built by the zenoh lane and skipped by their own. Reads the inputs
# the build reads (the leaf's dependency edges into `packages/rmw/<backend>/`,
# its `system.toml` image `rmw`, a west leaf's `CONFIG_NROS_RMW_*`), never the
# row's name; NOT VERIFIED where it cannot read them. Buildless, under a second.
[metadata("topic", "fixtures")]
[metadata("issue", "docs-3075")]
[metadata("guideline", "GL-0053")]
fixture-row-rmw:
    @python3 scripts/check/check-fixture-row-rmw.py

# Issue 2837 -- every stock-template scaffold (`nros new --template <role>
# --lang <lang> --rmw <rmw> --board <board>`) the fixture lanes are asked to
# build has a lane or a refusal with its reason, and every refusal names a
# scaffold the set still derives. The set's one reader is
# scripts/lib/template_scaffolds.py (floor table, book chapters, host role x
# language); its self-test runs first. Then the scaffold step's own self-test:
# eight processes write one row at once and no unlocked reader sees a torn
# file (issue 3162). Buildless, ~0.6 s.
[private]
[metadata("topic", "fixtures")]
[metadata("issue", "#5769")]
[metadata("guideline", "none", "every stock-template scaffold is built or refused; no guideline states it yet")]
template-scaffolds:
    @python3 scripts/lib/template_scaffolds.py --check
    @python3 scripts/build/scaffold-fixtures.py --self-test

# GitHub #6914 + #6915 -- what a narrowed fixture build checks and builds: the
# build-source preflight checks only the sources its selection reads (no PX4
# sources for a row that is not a PX4 compile check), and
# workspace-fixtures-build.sh refuses every Zephyr row up front, since all of
# them are west rows. ~2 s, no build.
[group("checks")]
[metadata("topic", "fixtures")]
[metadata("issue", "#6914")]
[metadata("guideline", "none", "regression tests for two fixture-build scoping defects (#6914, #6915), not a general rule")]
fixture-build-scope:
    @bash tests/fixture-build-scope-tests.sh
