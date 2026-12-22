#!/usr/bin/env bash
# Issue 0466 — report EVERY unmet tier precondition at once, with its remedy.
#
# `just ci` is the instruction every task ends with, and reaching it has an
# ordered setup contract that is written nowhere as a sequence: the CLI must be
# rebuilt before fixtures (fixtures key on its stamp), fixtures must be built
# for the LANE you will test (#393), leaves need `nros configure` before cargo can
# even parse them (#463), the build stage needs the UNION of vendored sources
# (#390). Every step is documented somewhere; the ORDER is documented nowhere.
#
# The cost is not any single item — it is that the list is serial. One session
# hit EIGHT consecutive stops, each invisible until the previous cleared, ~40
# minutes apart. Four were source reds already on main that nobody could reach.
# A gauntlet that long is also a strong incentive to skip the tier, which is the
# exact dynamic RFC-0061's ladder exists to prevent.
#
# So this runs the probes that already exist, does not stop at the first, and
# prints one listing. One failure naming four things beats four failures naming
# one thing each.
#
# It deliberately owns NO check logic of its own: each item shells out to the
# recipe or script that is already the authority, so there is no second copy to
# drift (the CLAUDE.md "one shared helper, never a second spelling" rule). What
# this adds is only: keep going, and collect.
#
# Bypass wholesale with NROS_SKIP_TIER_PRECONDITIONS=1. Each underlying probe
# keeps its own bypass too (they are named in the remedies below).
#
# `--before-build` (GitHub #7221) asks only what the FIXTURE BUILD needs: on a
# fresh host the order is setup, this, then `just build-test-fixtures`, and
# the fixtures cannot be ready before the step that builds them. The fixture
# probe then prints the build step as the next one instead of counting it as
# unmet. Without the flag (the head of `just ci`, which runs after the build)
# fixtures are a precondition like any other.
set -uo pipefail

before_build=0
case "${1:-}" in
    "") ;;
    --before-build) before_build=1 ;;
    *) echo "check-tier-preconditions: unknown argument '$1' (expected --before-build or nothing)" >&2; exit 2 ;;
esac

if [ "${NROS_SKIP_TIER_PRECONDITIONS:-0}" != "0" ]; then
    exit 0
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

failed=0
declare -a REPORT=()

# Run a probe, capture its output, record a remedy on failure. Never aborts.
probe() {
    local label="$1" remedy="$2"
    shift 2
    local out rc
    out="$("$@" 2>&1)"
    rc=$?
    if [ "$rc" -ne 0 ]; then
        failed=$((failed + 1))
        REPORT+=("$label|$remedy|$out")
    fi
}

# 1. Submodule pointers, BEFORE the CLI stamp — the remedy for this one
#    (`git submodule update`) rewrites source mtimes, so it re-arms both the CLI
#    stamp and every fixture. Clearing it after them would invalidate the work.
#    Issue 0550: a stale cyclonedds checkout took the fixture sweep down 17
#    leaves in, as a missing-file cmake error naming neither the submodule nor
#    the pull that moved the pointer.
# 0. Cross Rust targets. FIRST because no amount of tree work fixes it: it is a
#    host-provisioning fact, it is the cheapest probe here, and without it the
#    failure surfaces 20 minutes into a fixture sweep as a corrosion CONFIGURE
#    error under a tail of unrelated newlib warnings (issue 0943; the shape
#    issue 0833's header describes). `just doctor` has checked this since 0833 —
#    but a doctor is something you run when you already suspect trouble, and
#    this is the moment the answer is about to matter.
probe "cross Rust target(s) declared by this tree are not installed" \
    "just workspace rust-targets   (or: rustup target add <triple>)" \
    bash scripts/check-rust-targets-installed.sh

# phase-431 W1's ownership guard, asked HERE rather than 15 minutes into a
# fixture build. A shared west workspace nested inside a SECOND checkout is a
# host-provisioning fact decided once, but it surfaces as an error about a
# BINARY, deep inside a cmake configure, naming neither the workspace nor the
# fix. That shape cost the tier-2 lane two consecutive nights (2026-09-06/-07).
# The probe mirrors the guard's three silent cases exactly, so it can never be
# stricter than the thing it front-runs.
#
# It also asks which checkout's Zephyr MODULE the workspace compiles (its west
# manifest). A workspace provisioned by another checkout builds that tree's
# `zephyr/` and nros-cpp headers into every image beside this tree's generated
# entries — tier-2 run 34319241943 failed on exactly that mix. That half does
# not mirror the CLI guard, so `NROS_SKIP_STALE_CHECK=1` does not silence it
# (issue 1253).
probe "the Zephyr workspace belongs to a DIFFERENT nano-ros checkout (location or west manifest)" \
    "build against a workspace THIS checkout provisioned (runner: just runner-up <labels>) — see the message; do NOT reach for NROS_SKIP_STALE_CHECK=1" \
    bash scripts/check-zephyr-workspace-checkout.sh

probe "a submodule is not at the commit this superproject records" \
    "git submodule update <path>   (bypass: NROS_SKIP_SUBMODULE_DRIFT_CHECK=1)" \
    bash scripts/check-submodule-drift.sh

# The project-local QEMU (`build/qemu`, rung 2 of the QEMU ladder) is ONE
# directory across `[tool.qemu]` pin bumps, so it can hold a version nobody
# pinned — issue 0930 found one predating the LAN9118 RX fix every mps2-an385
# cell drives. The ladder now refuses it at use; this says so before a run.
probe "the project-local QEMU (build/qemu) is not the version the index pins" \
    "just linux setup   (re-provisions build/qemu at the pin; or: just qemu setup-qemu, or remove build/qemu to use the store copy)" \
    bash -c '. scripts/lib/qemu-bin.sh && nros_qemu_prefix_check'

# Issue 2659 — the PINNED QEMU itself, for a lane that boots QEMU guests. The
# ladder refuses a missing pin (the harness `unmet!`s, `nros_qemu_bin` returns
# 1) rather than falling to a `$PATH` QEMU, because a distro QEMU is a
# different emulator: on 2026-11-16 a 6.2 halted a guest the pinned
# 11.0.0-nros8 ends with `qemu: fatal: Lockup`, so a broken boot read green on
# one host and red in CI. This says so before the run, once, instead of as one
# red per QEMU test. Lanes named, as for PX4 below: tier 1 and the linux lane
# boot no guest.
case "${NROS_FIXTURE_LANE:-all}" in
    tier2 | tier2-nightly | all)
        probe "the pinned qemu-system-arm is not in the nros setup store (this lane boots QEMU guests)" \
            "nros setup --tool qemu   (prebuilt, no sudo)" \
            bash -c '. scripts/lib/qemu-bin.sh && nros_qemu_bin qemu-system-arm >/dev/null'
        probe "the pinned qemu-system-riscv64 is not in the nros setup store (this lane boots QEMU guests)" \
            "nros setup --tool qemu   (prebuilt, no sudo)" \
            bash -c '. scripts/lib/qemu-bin.sh && nros_qemu_bin qemu-system-riscv64 >/dev/null'
        ;;
esac

# 2. The CLI's source stamp. Before fixtures because everything downstream keys on it, and
#    because ANY tree refresh — pull, rebase, stash, rsync — re-arms it. That
#    re-arming is what makes the contract once-per-refresh rather than
#    once-per-clone, and it is the single most repeated stop.
probe "in-tree nros CLI is stale" \
    "just setup-cli    (any pull/rebase/stash re-arms this)" \
    bash scripts/check-cli-fresh.sh
cli_stale=$failed   # non-zero ⇒ everything that EXECS the CLI below would only echo this

# 3. Leaves must be sync'd or cargo cannot even PARSE them (#463) — the error
#    surfaces as "failed to parse manifest", four frames deep, never naming sync.
#
#    Two shapes, and phase-445 W6 changed which one is the live half for
#    `examples/`: the `include` arm now only covers the 23 tracked configs
#    outside `examples/`, because an example tracks no `.cargo/` file at all
#    (RFC-0098 D1). What still bites an example is the OTHER shape — a `path =`
#    dep into a `generated/` tree `nros configure` has not produced.
#
#    Issue 2548 — scoped to the run's lane, exactly as the build's
#    `_require-leaf-includes <lane>` is: the same `nros_codegen_scope_export`,
#    so the leaves checked are the leaves `_codegen <lane>` generated. Unscoped,
#    a threadx merge shard's run refused 76 path deps into Linux examples that
#    phase-535 W10 correctly never generated for that shard. No lane (a bare
#    `just check tier-preconditions`) still checks every leaf.
_leaf_scope=(env -u NROS_CODEGEN_COORDS)
if [ -n "${NROS_FIXTURE_LANE:-}" ]; then
    # shellcheck source=scripts/build/fixture-lane.sh
    source scripts/build/fixture-lane.sh
    if nros_codegen_scope_export "$NROS_FIXTURE_LANE" && [ -n "${NROS_CODEGEN_COORDS:-}" ]; then
        _leaf_scope=(env "NROS_CODEGEN_COORDS=$NROS_CODEGEN_COORDS")
    fi
fi
probe "a leaf names a sync-written path that does not exist yet" \
    "nros configure   in the named leaf   (bypass: NROS_SKIP_LEAF_INCLUDE_CHECK=1)" \
    "${_leaf_scope[@]}" python3 scripts/build/leaf-config-includes.py

# 4. The build stage needs the UNION of vendored sources, not the per-board
#    slice `nros setup <board>` provisions (#390).
# Skipped when the CLI is stale: this probe RUNS the CLI, so it would fail with
# the stale-stamp text again and the listing would report one root cause twice.
# A listing whose items are echoes of each other is the thing this gate exists
# to replace.
if [ "${NROS_SKIP_BUILD_SOURCE_CHECK:-0}" = "0" ] && [ "$cli_stale" -eq 0 ]; then
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh 2>/dev/null || true
    if cli="$(nros_cli_bin 2>/dev/null)" && [ -x "$cli" ]; then
        probe "vendored build sources missing" \
            "nros setup --source <name>   (bypass: NROS_SKIP_BUILD_SOURCE_CHECK=1)" \
            "$cli" setup --build-sources --check
    fi
    # A missing/unbuilt CLI is item 1's problem, not this one's — do not
    # double-report it.
fi

# 5. Fixtures, for the LANE this run will test. Coverage is per-lane (#393), so
#    "some fixtures exist" is not the question.
#
#    The remedy names the BUILD lane, not the run's lane (#482). They differ
#    whenever a lane does not narrow its test run: `ci-matrix` gates freshness
#    over the tier-2 cover but EXECUTES everything, so `lane=tier2` is the wrong
#    advice — it builds only the coordinates the gate checks and the run then
#    fails on the rest. `_require-fixtures` derives the same mapping, so this
#    line and the error it prints cannot disagree.
# shellcheck source=scripts/build/fixture-lane.sh
source scripts/build/fixture-lane.sh
_fixture_build_lane="$(nros_lane_build_lane "${NROS_FIXTURE_LANE:-all}" 2>/dev/null || echo "${NROS_FIXTURE_LANE:-all}")"

# 1b. An UNINITIALIZED submodule a lane's fixtures need. Distinct from 1: that
#     probe catches a checkout BEHIND the pin (issue 0550); this catches one that
#     was never checked out at all, which is legitimate for most of them and
#     fatal for a few.
#
#     Measured 2026-08-21. `px4_bridge_ffi` is a compile-check fixture, built
#     module-level, and its builder skips cleanly when PX4-Autopilot is absent:
#
#         px4: PX4-Autopilot submodule absent (third-party/px4/PX4-Autopilot)
#              — skipping (recorded in the summary)
#
#     The RUN does not skip. `px4_bridge_compile` treats the coordinate as
#     in-lane and fails "MISSING for an in-lane coordinate … a broken promise,
#     not an environment skip" — deliberately, per its own docstring, because
#     issue 0738 was about that path being silently unexercised. Both halves are
#     right; what was missing is that nothing said so BEFORE the sweep. Tier 2
#     surfaced it ~90 minutes in; tier 1 never does, because its scope filter
#     excludes the test.
#
#     Named rather than derived: there is no lane -> submodule mapping in the
#     tree, and inventing one would flag every optional SDK. One known
#     prerequisite for one lane is the honest size of this fact.
#
#     2026-10-09 (issue 1651): "tier 1 never does" stopped being true when tier 1
#     began narrowing by COORDINATE (phase-395 W19). `px4_bridge_compile` states
#     (linux, cpp, zenoh), which tier 1 and the native lane hold, so it runs
#     there too, and tier 1 on the self-hosted runner went red on it nightly.
#     `px4-autopilot` is in the index's `build_sources` union now, so
#     `nros setup --build-sources` provisions it; the probe covers every lane.
case "${NROS_FIXTURE_LANE:-all}" in
    native | tier1 | tier2 | tier2-nightly | merge | all)
        probe "the PX4-Autopilot submodule is not checked out (\`px4_bridge_compile\` runs in this lane)" \
            "nros setup --build-sources   (fetches third-party/px4/PX4-Autopilot, ~406 MB, depth 1)" \
            test -f third-party/px4/PX4-Autopilot/msg/DebugKeyValue.msg
        ;;
esac
# 4b. GitHub #6743 -- the tools of each board whose examples this lane's fixture
#     build reaches. A host provisioned before a board joined the lane (zig, for
#     `linux-aarch64-musl`) read as ready, then lost the `linux` stage 28 minutes
#     in, and make started none of the 33 rows queued behind it. The boards
#     come from `nros_lane_boards`, the answer `just setup` provisions from, and
#     each board's tools from its index entry, so neither list is written here.
#     Skipped when the CLI is stale, for the reason item 4 gives.
if [ "$cli_stale" -eq 0 ]; then
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh 2>/dev/null || true
    if cli="$(nros_cli_bin 2>/dev/null)" && [ -x "$cli" ]; then
        _lane_boards_err="$(mktemp)"
        if _lane_boards="$(nros_lane_boards "$_fixture_build_lane" 2>"$_lane_boards_err")"; then
            for _board in $_lane_boards; do
                probe "board \`$_board\` (its examples are in this lane's fixtures) is missing a pinned tool" \
                    "nros setup $_board" \
                    bash -c '. scripts/build/fixture-lane.sh && m="$(nros_board_tools_missing "$1" "$2")" || exit 1; [ -z "$m" ] || { echo "not at the pin: $m"; exit 1; }' _ "$cli" "$_board"
            done
        else
            probe "could not read which boards this lane's fixtures reach" \
                "fix the error below (the fixture manifest or lane-coords); it fails the fixture build too" \
                bash -c 'cat "$1"; exit 1' _ "$_lane_boards_err"
        fi
        rm -f "$_lane_boards_err"
        # 4c. GitHub #7047 -- the platform sources of the rows this lane's
        #     fixture build reaches. Item 4 checks the build-stage union,
        #     which holds no platform kernel, so a fresh worktree without the
        #     NuttX submodule read as ready here and lost a lane=linux build
        #     an hour in, at the `nuttx_env_probe` row. The sources come from
        #     the rows (`nros_lane_sources`, the answer the build's own
        #     preflight checks), so no list is written here.
        _lane_src_err="$(mktemp)"
        if _lane_srcs="$(nros_lane_sources "$_fixture_build_lane" 2>"$_lane_src_err")"; then
            _named=()
            for _s in $_lane_srcs; do _named+=(--source "$_s"); done
            if [ "${#_named[@]}" -gt 0 ] && [ "${NROS_SKIP_BUILD_SOURCE_CHECK:-0}" = "0" ]; then
                probe "a platform source this lane's fixture rows build against is not provisioned" \
                    "nros setup --source <name>   (bypass: NROS_SKIP_BUILD_SOURCE_CHECK=1)" \
                    "$cli" setup --check "${_named[@]}"
            fi
        else
            probe "could not read which sources this lane's fixtures need" \
                "fix the error below (the fixture manifest or lane-coords); it fails the fixture build too" \
                bash -c 'cat "$1"; exit 1' _ "$_lane_src_err"
        fi
        rm -f "$_lane_src_err"
    fi
fi
# Under --before-build the fixtures are the NEXT step's output, so this probe
# passes and the summary names that step instead (GitHub #7221).
fixtures_note="fixtures not checked: the next step builds them (just build-test-fixtures lane=${_fixture_build_lane})"
fixtures_ready() {
    [ "$before_build" -eq 1 ] && return 0
    just _require-fixtures-ready
}
probe "test fixtures not ready for this lane (missing, or stale under the stamp)" \
    "just build-test-fixtures lane=${_fixture_build_lane}   (bypass: NROS_SKIP_FIXTURE_CHECK=1; before the build, run this script with --before-build)" \
    fixtures_ready

# 5b. `_require-fixtures-ready` is ONE gate over two questions (issue 0681
#     direction 2): the STAMP ("was a build run covering this lane?") and
#     per-fixture FRESHNESS ("is each `.inputsig` newer than its inputs?").
#
#     They were separate, and this batch probed only the first — so a stamp that
#     covered the lane while fixtures had gone stale underneath it reported OK
#     here and killed `just ci` minutes later, after `check`, `check-fast` and
#     `rust-rtos-link-check`. Probing both fixed the symptom; collapsing them
#     removes the seam, which is what produced 0443 and 0681 in the first place.
#     One remedy answers both, so one line is also the honest report.
#
#     CAVEAT, because it breaks a property probes 1-4 hold: this one is NOT
#     buildless. The freshness half self-heals the C/C++ cmake cells it finds
#     stale ("54 cell(s) … have now been rebuilt"), so this batch can do work
#     rather than only report. Same work `just ci` would do minutes later, moved
#     earlier — deliberate, not an oversight.

#    NOT added alongside it: `check-artifact-identity-budget`, which issue 0466
#    lists in the same finding (stop #3, "1.9 GB of Aug-7 rlibs"). Its own
#    `started_at` filter (issues 0499/0513) now answers that case with
#    "[SKIP] … this tree is history, not that build" — and this batch runs
#    BEFORE fixtures are built, which is exactly when that filter reports SKIP.
#    Adding it here would contribute a line that can never fire, which is the
#    gate-narrower-than-its-rule shape this tree keeps paying for. It stays in
#    `check-fast`, where the tree it measures is the one the run produced.
#
# 6. Residue a long-lived checkout accumulates. Issue 0466's finding (a): the
#    batch checked the CONTRACT but not the TREE'S HISTORY, so a stray `target/`
#    beside workspace source was stop #2 of five on 2026-08-11 — cheap to detect
#    up front, discovered last. The gate already runs in `check-fast`; what it
#    lacked was a seat in the ONE listing, so it arrived as its own 40-minute
#    round trip after this batch had already reported green.
#
#    Buildless and source-free, like every probe above it.
probe "build output beside workspace source (long-lived-tree residue)" \
    "rm -rf the named dir(s) — build output belongs under the build root, nros_build_root (RFC-0070 R1)" \
    bash scripts/check-workspace-build-output.sh

# 6b. Corrosion's pin, because a stale one builds SUCCESSFULLY and wrong.
#
#     Every other probe here catches something that fails loudly later. This one
#     catches something that does not: Corrosion < 0.6.0 shares ONE cargo
#     target-dir across workspace roots, so two roots duplicate every nros crate
#     and the consequence lands hours away as duplicate `#[no_mangle]` symbols
#     at link (issues 0493/0500/0616). The store ACCUMULATES, so a stale prefix
#     shadows a pin that was correctly installed.
#
#     The only existing signal is a cmake WARNING printed per configure, which
#     is per-leaf noise in a build that prints thousands of lines — on
#     2026-08-19 it scrolled past 32 configures and was read only after the
#     failure it predicted had been misdiagnosed twice.
#
#     `nros setup --check --tool` already answers exactly this and NAMES what
#     the store holds instead (issue 0466 finding (b)); it had no caller ahead
#     of a build. Buildless, ~20 ms.
#
#     FAIL, not warn: the remedy is one command, and a warning is precisely what
#     was already being missed.
probe "corrosion in the SDK store is not at the pinned version" \
    "nros setup --tool corrosion   (or: just workspace install-corrosion)" \
    nros setup --check --tool corrosion

# 7. The CLI and the launch resolver are built by SEPARATE recipes and must
#    agree on an argument list (#0363 C), and `setup-cli` deliberately only
#    WARNS when it leaves the resolver behind — its job is to produce the CLI,
#    and the resolver has its own skip conditions. A warning printed at the tail
#    of one recipe is not something the next run re-states, so the skew reaches
#    a fixture build and surfaces there instead. Report it with everything else.
#
#    WARN, not fail: a resolver older than the CLI is only WRONG if the argument
#    list moved, which this cannot know. Failing on it would block the
#    legitimate CLI-only setup that `setup-cli` is careful to allow.
# issue 0599 — a lane that cannot run is a precondition, and this recipe exists
# to report every one of them BEFORE a run is committed to (issue 0466). The
# Zephyr lane skips when its workspace is absent; four west-owned compile-check
# fixtures are built by that lane and by no other, and they are unattributable
# to a coordinate so every run scope requires them. Left unsaid here, the
# operator learned it from `_lane-gate` twenty minutes later as four missing
# `.inputsig` files. WARN rather than fail: an unprovisioned host is legitimate
# for tier 1, and only the wider tiers actually need the lane.
#
# phase-440 W1 — through the ONE resolver (RFC-0095 D4). The copy that stood
# here was the shortest of the three and the only one with no 4.4 arm at all,
# so on the rolling line it reported "no Zephyr workspace" against a workspace
# `just zephyr` was building in.
# `resolve`, not `resolve_abs`: this file already reports relative paths and has
# `cd "$repo_root"` at its head, so the canonical spelling is what a reader of
# the remedy expects. The `-d` retest below still earns its keep — the OVERRIDE
# arm is returned unconditionally, so it is the one candidate nothing has
# checked.
# shellcheck source=scripts/lib/zephyr-workspace.sh
source "$repo_root/scripts/lib/zephyr-workspace.sh"
_zephyr_ws="$(nros_zephyr_ws_resolve "" "$repo_root" || true)"
if [ -z "$_zephyr_ws" ] || [ ! -d "$_zephyr_ws/zephyr" ]; then
    echo "check-tier-preconditions: WARNING — no Zephyr workspace, so the zephyr" >&2
    echo "  fixture lane will SKIP. Tier 1 does not need it; tier 2+ does — the" >&2
    echo "  west-built compile-check fixtures (west_bringup_zephyr," >&2
    echo "  west_board_import, zephyr_self_pkg_{rust,sibling}) are built by that" >&2
    echo "  lane alone and are required by every run scope (issue 0599)." >&2
    echo "  Remedy: just zephyr setup" >&2
fi

# issue 0596 — ask about SOURCES, not binary mtimes. The old test was
# `cli -nt resolver`, and `setup-launch-resolve` is a cargo no-op when the
# resolver's sources have not changed, so it never relinked and the warning
# could not be cleared by the remedy it printed. Source staleness is the real
# invariant behind 0363 C (the two drift only when one is built from stale
# sources) and it IS clearable.
. "$(dirname "$0")/build/launch-resolve-stale.sh"
if nros_launch_resolve_stale "."; then
    echo "check-tier-preconditions: WARNING — nros-launch-resolve is older than its" >&2
    echo "  own SOURCES. It and the in-tree CLI must agree on an argument list" >&2
    echo "  (issue 0363 C); a skew surfaces deep in a fixture build, not here." >&2
    echo "  Remedy: just setup-launch-resolve" >&2
fi

# 8. The pinned make. `nros_pool_run` needs make 4.4's FIFO jobserver: the
#    system make on Ubuntu 22.04 is 4.3, whose pipe-FD jobserver a grandchild
#    (cargo, or cmake's sub-make) cannot join. Without it every jobserver
#    fan-out in the tree — example checks, fixture builds, the compile-check
#    sweep — silently walks SERIALLY.
#
#    It is now an ORDINARY store tool: `nros setup --tool make` builds 4.4.1
#    from the release tarball, and `scripts/sdk-path-tools.txt` puts it on PATH.
#    The path is resolved with `nros dev sdk path` — CONSTRUCTED from the index pin,
#    never searched (issue 0625) — so this cannot drift from what provisioning
#    installed.
#
#    This block used to read `third-party/make/make`, filled by a bespoke
#    `just workspace install-make`, and its comment justified that with "the
#    index has no version predicate (cmd / sharedlib / pkg_config only), so an
#    entry there would assert something false". That was true when written and
#    is not any more: `check = { cmd = …, version = { min = … } }` exists (see
#    `[prereq.openocd]`), which is exactly the predicate that was missing. So
#    `[prereq.make]` now asserts `min = "4.4"` truthfully, and the apt-installs-4.3
#    objection is answered by the version floor rather than by staying out of
#    the index.
#
#    WARN, not fail: a serial walk is correct, only slow.
# The ONE lookup (`nros_pinned_make`: the store via the CLI ladder of issue
# 1880, else a copy passing the index smoke probe, phase-489 W13).
# shellcheck source=scripts/build/jobserver-pool.sh
source "$(dirname "${BASH_SOURCE[0]}")/build/jobserver-pool.sh"
if ! nros_pinned_make >/dev/null; then
    echo "check-tier-preconditions: WARNING — pinned GNU make 4.4 absent;" >&2
    echo "  every jobserver fan-out degrades to a SERIAL walk (the system make" >&2
    echo "  is 4.3 on Ubuntu LTS, and its pipe-FD jobserver cannot be joined by" >&2
    echo "  cargo or by cmake's sub-make)." >&2
    echo "  Remedy: nros setup --tool make" >&2
fi

# 8b. clang-format, and this one DOES fail (phase-466).
#
#     `check fast` runs `c-fmt` and `cpp-fmt`, every sched task runs `check fast`, so
#     a tier without clang-format cannot pass — that is settled, and the only
#     question is when you find out. It used to be `_setup-common`, which made
#     it fatal for every `just setup <scope>` including the ones that format
#     nothing: one missing `unzip` in the Zephyr CI container then reported as
#     22 nightly jobs failing to "Set up Zephyr <line> workspace" (issue 1359).
#     Provisioning there is best-effort now, and the assertion is here, where
#     the caller has actually said it is about to run a tier.
#
#     This can create no red that `check fast` would not have produced minutes
#     later; what it buys is the batch — reported beside the other unmet
#     preconditions rather than after `_require-fixtures-ready` has spent ~40
#     minutes self-healing stale cells.
#
#     The resolver is the one the format recipes use, so this cannot check a
#     different binary than they will (the phase-422 W2 lesson).
probe "clang-format is not available, and every sched task runs check-fast -> c-fmt/cpp-fmt" \
    "just setup-clang-format   (needs the unzip that [prereq.unzip] declares)" \
    bash -c '. scripts/dev/clang-format.sh && nros_clang_format >/dev/null'

# 9. A lane that silently DEGRADES is worse than one that fails: without GNU
#    parallel the example check walks ~99 leaves serially and reads as a hung
#    tier, not a missing package. Warn — do not fail — since the lane is correct,
#    only slow.
if ! command -v parallel >/dev/null 2>&1; then
    echo "check-tier-preconditions: WARNING — GNU parallel absent; the example" >&2
    echo "  lane degrades to a serial walk (minutes, and it looks like a hang)." >&2
    echo "  Remedy: nros setup --system     (just doctor lists it)" >&2
fi

if [ "$failed" -eq 0 ]; then
    if [ "$before_build" -eq 1 ]; then
        echo "check-tier-preconditions: OK for the fixture build (submodules, CLI, leaf includes, build sources, build-output residue)"
        echo "  $fixtures_note"
    else
        echo "check-tier-preconditions: OK (submodules, CLI, leaf includes, build sources, fixtures, build-output residue)"
    fi
    exit 0
fi

{
    echo
    echo "======================================================================"
    echo " $failed tier precondition(s) unmet — ALL of them, not just the first"
    echo "======================================================================"
    for entry in "${REPORT[@]}"; do
        label="${entry%%|*}"
        rest="${entry#*|}"
        remedy="${rest%%|*}"
        detail="${rest#*|}"
        echo
        echo "  [x] $label"
        echo "      remedy: $remedy"
        if [ -n "$detail" ]; then
            # Issue 2548 — the WHOLE detail. Cut to 6 lines, the fixture probe
            # named one workspace row and none of the 11 compile-check rows it
            # refused, so the refusal could not be acted on.
            printf '      %s\n' "$(printf '%s' "$detail" | sed 's/^/  /')"
        fi
    done
    echo
    echo "  Order matters, and it is the order above: submodules first (updating"
    echo "  one rewrites source mtimes, re-arming everything below it), then the"
    echo "  CLI, then fixtures — fixtures key on the CLI's source stamp, so doing"
    echo "  those two the other way round re-stales them all."
    echo
    if [ "$before_build" -eq 1 ]; then
        echo "  Not counted: $fixtures_note"
        echo
    fi
    echo "  Bypass everything: NROS_SKIP_TIER_PRECONDITIONS=1"
} >&2

exit 1
