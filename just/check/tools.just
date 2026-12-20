# nano-ros gates: tools
#
# Behind `just check` but asserting nothing -- developer tools.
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

# Quarantine registry gate — every entry has an open issue and an unexpired
# review date. Expiry is a HARD failure on purpose: quarantine without expiry is
# deletion with extra steps.
# phase-596 W7: the solo-re-run classification end to end on a REAL planted
# start race (tests/data/flake-race, recorded with nextest, never compiled
# here): FLAKE and a drafted entry, refused with the `#N` placeholder or a
# closed issue and accepted with an open one, demoted from the run; a solo
# failure is a defect with no entry; an entry missing evidence, expiry or issue
# is refused. And `just flakes`'s per-week count on a scratch history.
[private]
[metadata("topic", "gate-meta")]
flake-quarantine:
    @python3 scripts/test/quarantine.py --check
    @bash tests/flake-classify-tests.sh
    @python3 scripts/test/flake-count.py --self-test

# #5204 follow-up (issue 3080) -- a gate's test run goes through
# `scripts/test/gate-nextest.sh`, so the quarantine above can demote one of its
# tests. A plain `cargo test` writes no junit and a quarantine entry for its
# tests is inert. `--no-run` and `--doc` are not refused (nothing to flake; no
# nextest for doctests); a recipe kept on `cargo test` is named with its reason.
# Static, buildless; the self-test runs first.
[private]
[metadata("topic", "gate-meta")]
[metadata("issue", "#5204")]
[metadata("guideline", "GL-0111")]
gate-tests-nextest:
    @python3 scripts/check-gate-tests-nextest.py

# Phase 392 W1 — the declared arithmetic has to survive contact with a linker.
# `check-pool-inventory` proves the FORMULA is present and evaluates; this proves
# it equals the bytes the compiler actually reserved. Source-only here (the
# selftest), because `check-build` runs before any fixture exists; the
# fixture-backed comparison is `static_memory_declared_pools`, which resolves a
# built image through the harness and so inherits the staleness probe.
[private]
[metadata("tier", "build")]
[group('cpu:2')]
[metadata("cpu-basis", "default")]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
mem-report:
    @python3 scripts/nros-mem-report.py --selftest

# phase-460 W5 / issue 1424 -- CONFIG_NROS_MEMORY_HEAP_BYTES must be gated
# against a MEASUREMENT, not against a guess.
#
# The island carries 94208 bytes, annotated in its own `.conf` as a guess, and
# the only argument for it is a 24576-byte constant measured once on one image.
# The high-water reporter that could have sized it has been compiled into every
# Zephyr image since phase-412 and read by nothing, because the board it matters
# on has no wired console. The boot report now carries the peak and the
# capacity, and this refuses a dump whose headroom is thinner than the constant
# claims -- and refuses a peak of 0, which is the case that matters: an
# unmeasured image and a measured-and-fine image must not read the same, or the
# gate passes by default on exactly the board nobody could ask.
#
# SELFTEST-ONLY BY DEFAULT, the same shape as `mem-report` above and for the
# same reason: the board run is the island's (issue 1036 records why no nano-ros
# lane can perform one), so what this tier can hold is that the three verdicts
# are still distinguishable. `read-boot-report.py` builds its fixtures from
# `FIELDS`, so a field appended to the record cannot leave them a word short.
#
# On a real dump -- the island, after a `savemem`:
#
#     NROS_HEAP_HEADROOM_DUMP=report.bin just check heap-headroom
#
# An env var and not a recipe parameter: a recipe that takes parameters is
# excluded from the derived fast lane (`check-gate-lists.py`), and the
# negative controls belong on every push.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1424")]
heap-headroom:
    #!/usr/bin/env bash
    set -euo pipefail
    # The script runs its self-test on every invocation (GitHub #7181), so a
    # dump run gets it too; without a dump the self-test is the whole gate.
    if [ -n "${NROS_HEAP_HEADROOM_DUMP:-}" ]; then
        python3 scripts/read-boot-report.py --heap-headroom "$NROS_HEAP_HEADROOM_DUMP"
    else
        python3 scripts/read-boot-report.py --self-test
    fi

# phase-474 I1 -- the SWD violation record (`NROS_VIOLATION_RECORD`,
# `nros-node/src/executor/monitor.rs`) and its decoder are one wire format in
# two languages. Hold the decoder's layout constants and rule table to the
# Rust ones (its self-test runs on every invocation), so a field or rule added
# on one side cannot decode wrongly on the other. The board read is the
# island's.
[private]
[metadata("topic", "ci-tooling")]
violation-record:
    #!/usr/bin/env bash
    set -euo pipefail
    python3 scripts/read-violation-record.py --check-layout packages/core/nros-node/src/executor/monitor.rs

# Check Python code: formatting + linting with ruff
[private]
[metadata("topic", "ci-tooling")]
python:
    @echo "No in-tree Python package to check (nros-cli owns the colcon extension)."

# Issue 0882 / the stale-`build.ninja` class -- a manifest error is raised at
# LOAD, before any rule runs, so ninja can never re-run cmake to repair itself.
# The dir is wedged and every ninja invocation in it reports the same error
# whatever you ask for. `just reconfigure-stale` repairs such dirs in place by
# re-running cmake; it never deletes one, because a wedged build dir is the
# only reproduction of whatever wedged it.
#
# This gate is the NEGATIVE CONTROL for that script. On a healthy tree the
# script prints "OK, N build dir(s) load", which is exactly what a probe that
# can never fail would print -- so the check that matters is whether it still
# detects a dir that is genuinely unloadable. Real cmake + real ninja,
# `project(... NONE)`, no compiler, ~2 s.
#
# Since issue 1406 it also drives the OTHER shape, which every case here used
# to miss: a manifest that LOADS and names a file that is gone. Ninja does not
# stat an edge's inputs until it runs the edge, so 38 such manifests sat in the
# OK column for seventeen days and one of them killed the native fixture build.
# A selftest made only of unparseable manifests would have left the gate there.
[group('needs:cmake')]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-0882")]
[metadata("guideline", "GL-0117")]
reconfigure-stale:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in cmake ninja python3; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip reconfigure-stale "missing host tool(s):$_missing"
        exit 0
    fi
    ./tests/cmake-reconfigure-stale-tests.sh

# Issue 1871 -- the launch resolver's content stamp sorted its file list in the
# CALLER's locale, so one unchanged tree stamped differently under en_US.UTF-8
# and C.UTF-8 and the resolver read stale after every locale switch. Asserts
# one digest under a stand-in `sort` that collates differently outside
# LC_ALL=C (and under the real en_US.UTF-8 where installed), with the pre-fix
# function as the negative control. ~1 s, tmpdir git repos, no cargo.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1871")]
launch-resolve-stamp-locale:
    @bash tests/launch-resolve-stamp-locale-tests.sh

# Analyze per-function stack usage (requires nightly + llvm-tools)
# Usage: just check stack [example-dir] [top]
# Default: examples/qemu/rs-wcet-bench, top 30
[group("debug")]
stack example="packages/testing/nros-bench/wcet-cycles-qemu" top="30":
    ./scripts/stack-analysis.sh {{example}} --top {{top}}

# Analyze stack usage of all examples (requires nightly + llvm-tools + cmake)
# Covers: QEMU ARM, native Rust, and native C examples
# ESP32/STM32F4 excluded (need platform-specific SDKs)
[group("debug")]
stack-all top="10":
    #!/usr/bin/env bash
    set -euo pipefail
    failed=0
    # Rust examples (QEMU ARM — no exclude, show full picture)
    for example in \
        packages/testing/nros-bench/wcet-cycles-qemu \
        packages/testing/nros-tests/bins/cdr-roundtrip-qemu \
    ; do
        echo "================================================================"
        ./scripts/stack-analysis.sh "$example" --top {{top}} || { echo "[FAIL] $example"; failed=$((failed + 1)); }
        echo ""
    done
    # No native Rust example: `linux/rust/*` are one-package workspaces since
    # phase-531/phase-535 W6, and stack-analysis.sh builds a cargo package
    # directory. The bare-metal Rust talker and listener left the list above for
    # the same reason (phase-531 W6 and W7).
    # C examples (native). `c/custom-msg` and `c/custom-transport-loopback`
    # left with phase-535 W6: one-package workspaces, and stack-analysis-c.sh
    # configures a CMake project directory.
    for example in \
        examples/linux/c/talker \
    ; do
        echo "================================================================"
        ./scripts/stack-analysis-c.sh "$example" --top {{top}} || { echo "[FAIL] $example"; failed=$((failed + 1)); }
        echo ""
    done
    if [ "$failed" -gt 0 ]; then
        echo "[WARN] $failed example(s) failed"
        exit 1
    fi
    echo "[OK] All stack analyses complete"

# Analyze stack usage of C examples (requires cmake + gcc)
# Usage: just check stack-c [example-dir] [top]
# Default: examples/linux/c/talker, top 30
[group("debug")]
stack-c example="examples/linux/c/talker" top="30":
    ./scripts/stack-analysis-c.sh {{example}} --top {{top}}

# Analyze stack usage of a pre-built ELF (e.g. Zephyr west build output)
# Usage: just check stack-elf <path-to-elf> [top]
[group("debug")]
stack-elf elf top="30":
    ./scripts/stack-analysis.sh --elf {{elf}} --top {{top}}

# Issue 1052 — the ESP32 stack is the LINKER LEFTOVER after `.bss`
# (`_stack_start - _stack_end`), so every byte a static gains is a byte the
# stack loses, and there is no runtime overflow guard on the target: the image
# writes frames into `.bss` and dies later as a wild jump somewhere unrelated.
# `nros-board-esp32-qemu/src/node.rs` has instructed "check `.stack` after
# changing ANY large static" since issue 0190; a comment cannot be run on a
# schedule, and the talker duly shipped with 18,572 B against a ~67 KB budget.
#
# Only the artifact-free half runs here — the real per-image assertion lives in
# `just esp32 build-qemu`, on the ELF that step just linked. Resolving a built
# image from a `check` lane would need a fixture (banned) or would skip when
# absent, and a skip is exactly the silence this gate exists to end.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-1052")]
stack-floor:
    @python3 scripts/check-stack-floor.py --claims

# phase-431 W4 — `scripts/install.sh` must INSTALL, and must REFUSE. The
# refusals are the interesting half: this is the script someone runs from a
# curl pipe on a machine with nothing provisioned, so an unverified asset that
# installs anyway leaves a binary emitting code into their workspace.
#
# The phase doc named this recipe before it existed, and the test shipped with
# no caller — which `check-test-scripts-have-callers` caught, and which is the
# exact shape it exists for: running it by hand still passes, so an unreachable
# test reads like a passing one.
#
# Everything is served from LOOPBACK over a tarball built here from the
# checkout's own `nros`, so it needs no release and reaches no network. It
# SKIPS rather than failing when the tools it drives are absent — a bare
# worktree has no built CLI, and `check-fast` must stay green there.
[private]
[group('needs:cli')]
[metadata("topic", "ci-tooling")]
nros-installer:
    #!/usr/bin/env bash
    set -euo pipefail
    _missing=""
    for _t in curl tar zstd python3; do
        command -v "$_t" >/dev/null 2>&1 || _missing="$_missing $_t"
    done
    command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 \
        || _missing="$_missing sha256sum"
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # issue 1850 — $NROS_CLI, else this checkout's CLI; never PATH.
    _cli="$(nros_cli_bin --checkout-only)" \
        || _missing="$_missing nros(just setup-cli)"
    if [ -n "$_missing" ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip nros-installer "missing:$_missing"
        exit 0
    fi
    export NROS_CLI="$_cli"
    ./tests/nros-installer-tests.sh

# Issue 0466 — report EVERY unmet tier precondition at once (CLI stamp, leaf
# includes, build sources, fixtures for the lane) instead of one per ~40-minute
# attempt. Run at the head of `ci`; callable directly to check a tree before
# committing to a run.
[metadata("tier", "verb", "a PRECONDITION reporter; runs at the head of `just ci`")]
[metadata("topic", "gate-meta")]
[metadata("issue", "docs-0466")]
[metadata("guideline", "GL-0036, GL-0041")]
tier-preconditions:
    @bash scripts/check-tier-preconditions.sh

# phase-543 W0 — the ci-base image bakes cargo-nextest from
# `config/ci-base-tools.toml`, the index rows it needs and no others, so an
# edit to any other row leaves the image alone. That file is GENERATED; this
# fails when it no longer matches the index, naming the regenerate command.
# Buildless, no CLI: `index_tool.py` is what the image and the gate runner use.
#
# Issue 2511 — the zephyr-ci image bakes its Zephyr SDKs, one per Zephyr line,
# from `config/zephyr-ci-tools.toml` the same way, so this holds that file to
# the index too.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2511")]
ci-base-tools:
    @python3 scripts/lib/index_tool.py check-extract config/ci-base-tools.toml cargo-nextest ninja make
    @python3 scripts/lib/index_tool.py check-extract config/zephyr-ci-tools.toml zephyr-sdk zephyr-sdk-1-0-1

# phase-489 W13 — the pinned make and ninja have ONE lookup:
# `nros_pinned_make` / `nros_pinned_ninja` (the store, else a copy passing the
# index row's smoke probe, which is how the CI images bake them) or
# `nros_sdk_tool_path_prefix` for a PATH prefix. 20 sites spelled the store
# path by hand, so a baked make was invisible to the fixture drivers.
# Buildless; self-tests a refusal on the normal path.
[private]
[metadata("topic", "ci-tooling")]
pinned-tool-one-lookup:
    @python3 scripts/check/check-pinned-tool-one-lookup.py

# Issue 2611 — `just worktree-prune` removes only worktrees that are the
# caller's, merged, clean and pushed. Its refusals run on scratch repositories:
# another owner's, no marker, a tracked edit, an untracked file, unmerged and
# post-merge commits, a merged PR with an unpushed commit, a nested repo that is
# dirty or unpushed, a dirty submodule, a locked worktree, no caller identity,
# the main checkout and the worktree you are in; then that `just setup-worktree`
# still marks and `just ci gate` still reminds. Buildless, ~0.5 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-2611")]
worktree-prune:
    @python3 scripts/worktree-prune.py --gate

# Issue 2612 — the release's report of merged changes with no changelog entry
# (`scripts/changelog-audit.py`, run by `release-nros.yml`). It never fails a
# release; this gate fails when its selector's cases do: the last-tag choice, a
# fragment or `Changelog: none` trailer covering a PR, the excluded paths
# (packages/testing/, the notes pages, the book's navigation) and grouping a
# PR's commits. Buildless, scratch repository, ~0.3 s.
[private]
[metadata("topic", "docs")]
[metadata("issue", "docs-2612")]
changelog-audit:
    @python3 scripts/changelog-audit.py --gate

# Issue 2612 option (a), ruled on 2026-11-19: a branch that changes what
# nano-ros ships (packages/, cmake/, book/, minus the audit's exclusions and
# its docs-only skip) carries a changelog.d/ fragment or a `Changelog: none`
# trailer. Reads the branch from its merge base with origin/main; the
# message says exactly what to add. Passes on merge_group and push, where the
# PR was already judged. Buildless, ~1 s.
[private]
[group('needs:git-history')]
[metadata("topic", "docs")]
[metadata("issue", "docs-2612")]
changelog-required:
    @python3 scripts/changelog-audit.py --require

# The release notes cite no issue: a changelog fragment's number is a
# docs/issues id, and towncrier used to render it as a link to the GitHub
# issue of that number, an unrelated item. `issue_format` renders nothing;
# CHANGELOG.md holds no issues link; one numbered fragment rendered with this
# repo's config holds neither its number nor a link. Buildless, ~0.5 s.
[private]
[metadata("topic", "docs")]
changelog-issue-links:
    @python3 scripts/check/check-changelog-issue-links.py --gate

# phase-591 W2 — a merged commit's `Fixes-Lane:` trailer dispatches that
# scheduled lane on main (`automation.yml` `lane-fix`). The self-test holds the
# name table to release-lanes-green.py's LANES, refuses a misspelled lane, and
# holds automation.yml's deferred cron to the end of the window the lane crons
# span. Buildless, ~0.1 s.
[private]
[metadata("topic", "gate-meta")]
lane-fix-dispatch:
    @python3 scripts/ci/lane-fix-dispatch.py --gate

# A `/claim` comment on an issue assigns the commenter only when the commenter
# is a repository owner, member or collaborator, the issue is open, and it has
# no assignee, none of the hold labels and no open linked pull request;
# `/release` unassigns only the commenter (`automation.yml` `claim`). The
# self-test runs every refusal (each refused association, a closed issue, an
# assignee, each hold label, an open linked pull request, a release by a
# non-assignee) and holds that a closed or merged linked pull request does not
# block. Buildless, offline, ~0.1 s.
# phase-596 W11k: `/claim <session name>`'s Owner, and the board's Status
# and Release as a function of the issue (every row of RFC-0149 D3's Status
# table), in board-status.py's self-test.
[private]
[metadata("topic", "docs")]
[metadata("guideline", "none", "RFC-0149 D3's /claim rules; no guideline states them yet")]
issue-claim:
    @python3 scripts/ci/issue-claim.py --gate
    @python3 scripts/ci/board-status.py --self-test

# `automation.yml` `arm` arms auto-merge on, and enqueues, a ready pull request
# after a green `gate` run and on a 10-minute sweep (no `pull_request_target`).
# The self-test runs the trust rule (each trusted and each refused
# association, AUTO_MERGE_AUTHORS both ways, a member's fork), the opt-outs (a
# draft, `no-auto-merge`, a merge-queue removal since the last push or
# ready-for-review), the enqueue condition (CLEAN only, pinned to the judged
# commit) and the GraphQL parsing. Buildless, offline, ~0.1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("guideline", "none", "the merge automation's arming rules; no guideline states them yet")]
arm-auto-merge:
    @python3 scripts/ci/arm-auto-merge.py --gate

# issue 3106 — `automation.yml` `orphans` cancels a merge-group run whose
# queue entry is gone, so a re-enqueue does not wait a whole gate behind it.
# The self-test runs the keep rule (head is a live entry; younger than the
# grace; no pull request in the ref; the pull request merged, so `queue`'s
# advisory L3 still reports), every open status, the ignored shapes
# (completed, not merge_group), the fail-closed queue read (GraphQL errors, no
# queue, a full page) and the one-issue rule for a red sweep. Buildless,
# offline, ~0.1 s.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "docs-3106")]
[metadata("guideline", "none", "the merge automation's run hygiene; no guideline states it yet")]
cancel-orphan-merge-runs:
    @python3 scripts/ci/cancel-orphan-merge-runs.py --gate

# #5201 — the disk floor every build/gate entry point starts with refuses
# below its floor and names what to clean. Negative controls, buildless.
# (`disk-sweep` runs its own ownership self-test on every invocation.) Plus
# disk-guard.py, the DURING-run guard `ci gate`, `ci quick` and `build` run
# under: its decision cases and a real run it stops, descendants included.
# And `setup-disk-sweep`'s install: the copied scripts and the unit's resolved
# PATH, run the way the timer runs them (stubbed systemctl, no host change).
# And phase-596 W4's counting: each refusal, stop and sweep run writes one
# event line, a real `--apply` run proves it removed no tracked or unignored
# file (and fails, recording a loss, when a stub sweep does), and the reader
# counts them. And phase-596 W4's reclaim: the floor runs disk-reclaim near
# its threshold and prints its --report when it refuses (on a scratch repo,
# never the caller's worktrees), and disk-reclaim's own negative controls:
# another owner's, an unmarked, a kept-warm, an unmerged and a busy worktree,
# an ignored dir with no build marker, a nested repo, a tracked dir.
# And the runner job's lane check (scripts/ci/lane-disk-need.sh): a lane's
# MEASURED need plus the guard's floor, refused before `just setup`.
[private]
[metadata("topic", "ci-tooling")]
[metadata("issue", "#5201")]
[metadata("guideline", "none", "RFC-0149 D6's disk floor; no guideline states it yet")]
disk-floor:
    @bash tests/disk-floor-tests.sh
    @bash tests/lane-disk-need-tests.sh
    @python3 scripts/maint/disk-reclaim.py --self-test
    @python3 scripts/build/disk-guard.py --self-test
    @bash tests/disk-sweep-install-tests.sh
    @bash tests/disk-sweep-run-tests.sh
    @python3 scripts/maint/disk-incidents.py --self-test

# #5202 — the shared compiler cache's sync: off unless configured, both
# directions without overwriting an entry, the server restarted only when no
# compiler runs, and an unreachable NAS a warning, never a failed build. A
# local directory stands in for the NAS, so this needs no network. It needs
# rsync, which the CI images carry from ci/docker/apt-packages.txt, so the
# hosted `fast` and `build` lanes claim it (issue 3082).
[private]
[group('needs:rsync')]
[metadata("topic", "ci-tooling")]
[metadata("issue", "#5202")]
[metadata("guideline", "none", "RFC-0149 D5's shared compiler cache; no guideline states it yet")]
shared-cache:
    @bash tests/shared-cache-tests.sh

# GitHub #7184 -- the self-tests of the repo's own build, CI, release and
# bench tools, as ONE process: each old gate is a rule of this family
# (scripts/check/families/tool-tests.py, run by scripts/check/gate_family.py),
# with its own verdict and nextest id `fast::check::tool-tests#<rule>`. One
# rule alone: `NROS_GATE_UNIT=<rule> just check tool-tests`. An old gate that
# ran several tools is now one rule per tool. `mem-report` stays its own
# recipe (a build-tier gate with a two-CPU budget). Each rule's own rationale
# follows, under its name.
#
# Rule `shared-cargo-dir-witness`:
# Issue 0945 item 1 — the SELF-TEST half of the shared-cargo-dir witness.
#
# The witness itself is a BUILD-time check (it needs an artifact and a build
# dir, so there is nothing for it to look at here) armed by
# `nros_assert_shared_cargo_dir_used()` on every Corrosion leaf that shares.
# What this lane keeps honest is the check's own logic: five fixtures covering
# the healthy state and the four ways the redirect can be dead, including the
# one only the symlink arm can catch. A witness that silently stopped
# witnessing would be the defect it exists to prevent, one level up.
#
# Rule `gc-shared-cargo-selftest`:
# Issue 2222 -- the SELF-TEST of `just gc-shared-cargo`'s folder rule. A shared
# store is live while any leaf links to it, but each build dir adds its own
# Corrosion folder there (`<build>/cargo/<root>_<5 hex>`), so a folder whose
# build dir is gone is only visible one level down; one store grew to 410 GB.
# The GC deletes, so its negative controls are what keep it from deleting the
# wrong thing: an orphan folder in a live store is reported, while a folder a
# live `build.ninja` names, a store whose linking build dir has no
# `build.ninja`, and a store a build file names directly (the NuttX road) are
# left alone. Synthetic tree under `tmp/`, ~0.1 s. Since issue 2676 it also
# covers the metadata probe's shared image roots: one a generated build file
# names stays, an unnamed one and its lock go, and nothing goes while a
# linking build dir cannot be read.
#
# Rule `bump-manifest-lock-rule`:
# `just bump-manifest` refreshes every tracked lock that holds
# ros-launch-manifest, except one that reaches it only through another
# repository's pin (nros-launch-resolve, through play_launch): that lock is
# skipped and named. The rule's helper self-tests here: a graph holding a
# bumped manifest follows our pins, a submodule-only graph does not, and no
# answer from cargo refreshes as before. Buildless.
#
# Rule `mirror-header-precedence`:
# Issue 1824 — the generated config header a leaf compiles against is the
# copy PLACED from the `$OUT_DIR` of the cargo run this build made, and nothing
# else. `mirror-generated-header.sh` used to CHOOSE between the leaf's corrosion
# copy and the shared `$CARGO_TARGET_DIR` side channel, and each rule of that
# choice was a fix for the last (0805 → 0978 → 0987 → 1904): a copy that is
# PRESENT is not one that is CURRENT. The self-test pins that the placed source
# is the only one, that a missing one is an error, that a pre-1824 command is
# refused, and the write-if-changed + run-marker semantics.
#
# The self-test is in the script so the rule and its cases live together; it
# stages temp dirs only (no cargo, no cmake, milliseconds), so it belongs on the
# fast line.
#
# Rule `api-parity-ledger`:
# Check the API-parity ledger and the correlator's matching rules.
#
# Rule `issue-resolver`:
# The one issue lookup (`scripts/lib/issue_status.py`, phase-596 W11f): every
# gate that asks "is issue N open?" calls it, for an old docs/issues id (through
# docs/issues/MIGRATED.jsonl once it moved) and for a GitHub `issue #N` (through
# the `issues-mirror` branch). Its self-test runs both spellings, a moved issue
# whose file still says open while its GitHub issue is closed, a bare `#N`
# refused as a possible pull request, and an unreadable mirror answering
# NOT VERIFIED rather than either verdict. Hermetic, offline, ~0.1 s.
#
# Rule `gate-scratch`:
# issue 2239 — the rule the scaffold-builds and template-copy-out gates use
# for their scratch trees outside the checkout (`scripts/build/gate-scratch.sh`).
# A passing tree goes at once. A failing one is kept until the next run of the same gate and
# scope. An interrupted one goes on the way out, or at the next run after a
# SIGKILL. Its negative controls need no CLI or compiler, so this runs on the
# fast line.
#
# Rule `gate-units`:
# phase-489 — how those two build gates run their units: a few at a time, each
# reported in unit order with its status (`scripts/build/gate-units.sh`). Its
# controls need no CLI or compiler, so this runs on the fast line too.
#
# Rule `pool-token-leak`:
# The count a gate lane prints at its end (`scripts/build/pool-token-leak.py`,
# run by `nros_pool_own` inside its make recipe): tokens the pool did not get
# back, next to the gates the harness stopped on a signal. Its controls are a
# real FIFO counted without taking a byte, the record directory, and each
# report shape. Buildless, so the fast line.
#
# Rule `unwind-table`:
# issue 2664 — the fixture build refuses a native-simulator image linked with
# no unwind search table (`scripts/build/zephyr-fixture-run-one.sh`). This is
# the check's own controls: a sound executable, a header with no table, one
# indexing 0 FDEs, no header at all, and ld's line found in a log. Needs only
# a host C compiler, so it runs on the fast line.
#
# Rule `workspace-fixture-units`:
# phase-535 W3 — the rule `workspace-fixtures-build.sh` fans its rows out by:
# rows that write a common cmake configure, cargo target dir or generated
# entry are one build unit and stay serial; units run at once. Buildless, so
# the fast line. `workspace-fixtures-build.sh <platform> --plan` prints the
# partition over the real manifest.
#
# Rule `workspace-fixture-signature-batch`:
# The batch form of the workspace-fixture signature (one shared tool and
# per-dir manifest pass for many rows) gives each row the bytes its one-row
# form gives it. Buildless, so the fast line.
#
# Rule `prune-keeps-kept-rows`:
# The fixture lane prunes a linked C/C++ image's cargo intermediates (issue
# 2702), and a row that sets `keep_cargo_intermediates` is never pruned: a gate
# reads them (re-cut 6 -- the identity budget measured nothing for eight days).
# The self-test builds both shapes and checks the prune keeps the right one.
#
# Rule `log-first-errors`:
# Issue 1899 — a compile the kernel killed prints no diagnostic, so the first
# error line a failing fixture family shows is a consequence. The excerpt
# printer counts kills and names them first; this runs its self-test.
#
# Rule `gate-host-share`:
# Issues 3124/3125: the gate's token pool and job count come from the CPUs
# nothing else is using, measured once at the gate's start and inherited by
# every lane; a busy host gets a warning naming its top consumers by user and
# command only, and a refusal only under NROS_GATE_MAX_LOAD. This runs the
# sizing's negative controls: an inherited size is never shrunk by the gate's
# own lanes, an explicit choice is never overridden. Buildless, under a second.
#
# Rule `zephyr-heap-end-of-ram`:
# phase-593 W2 -- on a rest-of-RAM Zephyr image the heap is the SRAM above the
# image's highest placement, so a section the link puts there would be handed
# out and overwritten. `scripts/nros-heap-end-check.py` runs after every such
# link (a Zephyr post-build command) and refuses it, naming the section. Its
# negative controls run here: a section at the top of RAM, one straddling
# `_end`, and s32z270's `.last_section` marker, which sits below the arena
# only while the load region ends past it. Buildless, ~0.1 s.
#
# Rule `knob-delivery`:
# phase-412 W4 — the value that reaches the COMPILE is the value the resolver
# produced. The knob gates beside this one check whether the derived number is
# RIGHT; this one checks whether it ARRIVED, which is a different question and
# the one that kept going wrong. W1 shipped six delivery failures in one wave
# with every other gate green: a second consumer reading raw CONFIG_*, a name
# that resolved to empty, a C consumer with no default under rung 4, a loader
# whitelist that dropped symbols at a function boundary, and a knob resolved
# twice where the second call won with the DERIVE sentinel. Two of those were
# live in pushed work, and one built the zenoh session with 8 subscriber slots
# for 10 subscriptions — a runtime failure, invisible at link.
#
# Self-test only here: the end-to-end assertion needs a CONFIGURED build dir,
# which the fast tier does not have. Point it at one by hand:
#     python3 scripts/check-knob-delivery.py <build-dir>
#
# phase-412 #7 — the STATIC half runs here too, deliberately. `DERIVED_PAIRS` is
# an authored map and an authored map drifts (the rmw-api-parity lesson), so
# `check_registry_against_source` harvests the `_nros_resolve_derivable_knob`
# call sites out of `nros_cargo_build.cmake` and requires the map to match them
# in both directions. It reads one cmake file, so it is affordable on this lane;
# putting it behind the build-dir argument would mean no lane ever ran it. The
# map also stopped being 1:1 — one fact feeds two resolved knobs twice over, and
# a value that arrived at one and was dropped at the other used to be green.
#
# Rule `sched-task-priority-plan-image-selftest`:
# Issue 1583 — the image gate's buildless half, on the FAST line. The image
# gate (`sched-task-priority-plan-image`, platform.just) runs only where Zephyr images are built (the tier-2 nightly and the platform
# sweep), so its rules had no per-push verdict. This one needs no image: the
# band arithmetic against the real zephyr/Kconfig, and the ATTRIBUTION — every
# bringup that authors a `[tasks.*.zephyr]` pin is built by a Zephyr row in
# examples/fixtures.toml, so no pin can drift into "judged against nothing".
#
# Rule `timing-profile-writer`:
# #6328 (RFC-0151 D9) -- the timing suite's writer turns a run's log into a
# board's measured timing profile. Its refusals are the point: an emulator
# run, a dead cycle counter, no clock rate or no measured term writes NOTHING,
# because each would otherwise read as a fact about the board, and the
# optimistic one (zero, or an emulator's timing) errs toward "schedulable".
# The self-test also writes the golden profile byte for byte, which the
# profile type's own test parses, so the writer and the reader cannot drift.
# No board or log needed; ~0.1 s.
#
# Rule `release-lanes-green`:
# phase-567 W1 — a release cuts only from a commit the nightly, tier 1 and
# tier 2 passed, or a docs-only descendant of one (gate-tier.py's predicate).
# `release-nros.yml`'s first job runs it against the lanes' scheduled runs;
# this gate runs its cases on a scratch repository: the commit itself, a
# docs-only descendant, a red nightly, a side branch, a red tier 2 under a
# green nightly, code changed since, a book page Rust reads, an older green
# under a newer red, no runs. Buildless, ~0.3 s. The release path's `gh`
# calls retry a GitHub 5xx and never a 4xx (issue 3102); its cases run here.
#
# Rule `pr-release-scope`:
# #5205 / RFC-0148 D9 — which touched rows a pull request's release checks
# judge (pr-release-checks.yml): max-frame's 32-bit ARM rows, and whether the
# identity budget runs (its row or its cmake/corrosion wiring touched, both
# ways). Also holds IDENTITY_WIRING to files that exist and the budget's row
# to one the manifest has, so a rename cannot narrow the scope. Buildless.
#
# Rule `release-branch-frozen`:
# phase-567 W2 — a release branch may be re-cut while `nros-<ver>` does not
# exist; once it does the branch is frozen at the tag, and anything on top of
# a cut is a `git cherry-pick -x` of a main commit. `release-nros.yml`'s
# `lanes` job runs it; this gate runs its cases on a scratch repository:
# unpublished cut, pick and re-cut (allowed), a plain commit, an off-main
# pick, a published pick, a published re-cut (naming the tag and both main
# commits) and rewind (refused), and the commits W1 measures. RFC-0148 D2
# (phase-595 W4), from nros13: a recorded cut (`cut/<ver>`) refuses a re-cut
# even unpublished, a plain commit, an off-main pick and a cut tag off main;
# no cut tag keeps the rule above. Then `cut-branch.py`'s cases on a scratch
# remote: dry run, off-main sha, branch + annotated tag pushed atomically,
# re-cut and published version refused. ~0.6 s.
#
# Rule `quick-scope`:
# #5199 — `just ci quick`'s scope: which packages a diff touches, and
# every case that must take the full gate instead (a script, a workspace-wide
# input, a submodule pin, a path outside every package). Buildless.
#
# Rule `runner-doctor-sdk-resolution`:
# (no comment on the old recipe)
#
# Rule `runner-wait-triage`:
# issue 1365 clause 2 — `just runner-wait-triage` names WHY a self-hosted job is
# still queued (no runner / offline / busy / idle beside the waiter). Its live
# half needs repository admin and the network, so only the classifier's
# self-test runs here. Pure, <1 s.
#
# Rule `next-stable-advisory`:
# issue 1642 — the advisory "try the next stable" lane must stay OUT of the merge
# path. It runs the lint gates under an UNPINNED toolchain, so the day it gated a
# merge it would re-create issue 1447: every pull request blocked on a compiler
# nobody chose. Three properties keep it out, each a one-line edit from lost and
# none of which would fail anything on the day it was lost: `weekly.yml` (job `next-stable`) is
# triggered on `schedule`/`workflow_dispatch` only, it is a separate file from
# `gate.yml` (whose `ci-ok` job is the required `CI` context), and no job in it is
# named `CI` (the ruleset requires that context by bare name). Also checks the
# lane's gate list is still run by gate.yml, and the diagnostic parser against
# the three tools #1536 measured. Pure text, no build, no network.
#
# Rule `queue-notify-decision`:
# issue 1843 — `queue-notify`'s two decisions, as pure classifiers: did this
# failed merge-group run carry a failed REQUIRED context (an ejection), and is
# the failing check red across pull requests (INFRA). The first posted
# "Ejected" for every non-required `queue` red; the second had no gate at all.
# phase-567 W5b adds the third: which pull requests a red advisory L3 build
# contained (the merge-group ref chain), and the advisory comment each gets.
#
# Rule `cli-submodule-sync`:
# issues 1081 + 1841 — `just setup` brings play_launch to its recorded pin. A
# DIRTY off-pin submodule is refused in a developer tree (it may be work) and
# discarded in a CI job (`GITHUB_ACTIONS=true`: a persistent self-hosted
# workspace's residue, which refused every L3 job after #2038's pin bump).
# The selftest builds both states in throwaway repositories.
#
# Rule `build-gate-shards`:
# phase-591 W6 -- `host-tests`' build-tier shards are split by
# `scripts/build/gate-shard.py` from `.config/build-gate-weights.txt`, which
# `scripts/ci/build-gate-weights.py` measures from the shard jobs' own logs.
# Both self-tests: the split covers every gate exactly once whatever the
# weights say, and the measurement parses a real shard log line. ~0.1 s.
#
# Rule `advisory-streak`:
# #6158 -- the advisory red-streak reporter's rule: a streak is 2 consecutive
# completed runs, posted once per state change, the latest marker per job is
# the tracking issue's state, a recovery re-arms it. Its self-test runs on the
# normal path too; this is the buildless, network-free half.
[group('units')]
[metadata("topic", "ci-tooling")]
[metadata("family", "tool-tests")]
[metadata("issue", "#7184")]
[metadata("guideline", "GL-0157, GL-0159")]
tool-tests:
    @python3 scripts/check/gate_family.py tool-tests
