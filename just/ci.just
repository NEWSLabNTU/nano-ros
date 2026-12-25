# The CI ladder — one lane per affordability tier (RFC-0061 / phase-318).
#
# `just ci <lane>`. The tiers are a LADDER: each is a strict superset of the one
# below, and the point of having several is that "run the tier your change
# earns" is an instruction someone can actually follow. A single expensive tier
# is one nobody can afford per task, so it gets followed selectively — which is
# worse than a smaller instruction followed honestly.
#
#   just ci          tier 1 (the default recipe below) — host, builds fixtures
#   just ci l1       compile + unit, NO fixtures                       ~6 min
#   just ci l3       cross build + link + symbols, no QEMU
#   just ci matrix   tier 2 — 1-wise cover over platform/lang/rmw/kind
#   just ci matrix-nightly   pairwise cover (~70%)
#   just ci full     tier 3 — the whole matrix
#   just ci fast     the source-gate tier alone
#
# `mod`, not `import`: these are the one family where a NAMESPACE reads better
# than flat names, because "which tier" is the question a person is actually
# asking. Phase-399 chose `import` for the 200 `check-*` gates on the opposite
# reasoning — nobody types those, and `mod` would have renamed every call site.
# Here `just ci` keeps working because a module's `default` recipe is what runs
# when the module is named with no argument, and 594 references across 262
# files (most of them historical records of what someone ran) stay true.
#
# The flat `ci-l1` / `ci-matrix` / … spellings survive at the repo root as thin
# forwarders, for the same reason.

set working-directory := '..'

# `just ci` with no lane = tier 1, which is what it has always meant.
#
# It must be the FIRST recipe in this file, not merely the one named `default`:
# `just <module>` runs the module's first recipe. Named `default` and placed
# second, `just ci` silently ran `l1` — a WEAKER tier than it has meant for its
# whole life, which is the one way this rename could have done damage quietly.
[group("ci")]
default: tier1


# THE GATE — compile, lint and unit. Visits NO coordinates (phase-410 W4).
#
# Renamed from `l1`. It was never a rung on the breadth ladder: it builds no
# fixture, selects no platform and boots no QEMU, so it has no coordinates at
# all. Calling it `l1` put it in a ladder it is not on, next to `l3` (which DOES
# have coordinates, at build depth) and next to `ci full` (breadth), so three
# unrelated things read as siblings.
#
# `just ci l1` still works — see the forwarder below. The old spelling is in
# CLAUDE.md, two workflows and ~180 doc references; phase-399's precedent is
# that a rename keeps its forwarder.
# The steps run in order and this lane STOPS at the first failure, which is the
# right trade for feedback and the wrong one for coverage: everything after the
# red step is withdrawn, and the old output did not say so. It ended
# `1 of 149 gate(s) FAILED`, which reads as one small problem rather than "and
# the four steps behind it never ran" — among them `check::build`, the only
# place the C/C++ backends compile.
#
# That is not hypothetical. It is how `nros-rmw-cyclonedds` stayed unbuildable
# from phase-406 W1 to the end of the phase and `nros-rmw-uorb` was never
# migrated at all, under runs that looked green enough to push on (issue 0952).
# The lane now names what it withdrew.
#
# Issue 2602 — ONE gate per host, held by `flock` (`scripts/ci/gate-host-lock.sh`).
# Two concurrent gates turned each other red on two hosts the day it was filed.
# A second gate waits, printing the holder; a hung holder times out red and
# frees the lock itself; a waiter past its cap is red and never runs unlocked.
# There is no knob that skips the lock, and nothing to delete by hand: the
# kernel releases a flock when its holder dies, however it dies.
#
# Issue 2733: the gate has two regions, and this line is where each is named.
# `_gate-inner` is the VERDICT: it runs under the lock's wall limit and hang
# detector, and its status is the gate's. `_gate-housekeeping` runs after it,
# outside both limits, under its own (15 min, `gate-host-lock.sh`), and only
# reports: it never changes the exit code. A step that cannot change the
# verdict goes in `_gate-housekeeping`, never at the tail of `_gate-inner`.
# Compile + lint + unit, no fixtures; one per host (issue 2602).
[group("main")]
gate: _gate-start-floor
    @bash scripts/ci/gate-host-lock.sh --housekeeping 'just ci::_gate-housekeeping' \
        python3 scripts/build/disk-guard.py --who "ci gate" -- just ci::_gate-inner

# GitHub #6735: a gate starts only with its measured write plus this host's
# run guard free (`trim-caches.py --start-free gate`), so no host sums them by
# hand. NROS_GATE_START_FREE_GIB overrides it; 0 turns it off. Checked twice:
# here, before waiting for the host lock, and again at the head of
# `_gate-inner`, once the lock is held, because a gate that queued behind
# another may find much less free than when it arrived.
[private]
_gate-start-floor:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/start-floor.sh
    nros_start_floor "ci gate" gate NROS_GATE_START_FREE_GIB

# The gate's body, run only under the host lock above (issue 2602).
[private]
_gate-inner:
    #!/usr/bin/env bash
    set -uo pipefail
    # Issue 1513 — report every unmet provisioning precondition BEFORE the lane,
    # not one per run. In the recipe body rather than in `steps` on purpose: a
    # non-`check::` step must be reached by a workflow `run:` block
    # (`check-default-gates-run-somewhere`, issue 1226), and no workflow should
    # run a provisioning preflight — CI provisions explicitly and is not a
    # worktree. Same position `check tier-preconditions` takes at the head of
    # `just ci`, and it fails where that one reports, because every item here is
    # one this lane needs.
    if ! just _require-worktree-provisioning; then
        echo "ci gate: NOT RUN — provisioning first (issue 1513)." >&2
        exit 1
    fi
    # GitHub #6735 — the start floor again, now that the lock is held: the
    # free space measured before a wait says nothing about after it.
    if ! just ci::_gate-start-floor; then
        echo "ci gate: NOT RUN — not enough free disk once the lock was held." >&2
        exit 1
    fi
    # Issue 3031 — the commits of every submodule whose pin this change moves,
    # which the hosted lanes provide with `init-moved` + `deepen`. Without them
    # `submodule-pins` can only say NOT VERIFIED, and the harness fails a skip.
    bash scripts/ci/pin-baseline.sh provide-moved
    # GitHub #6847 — arm the housekeeping trim: on a relatime mount it can
    # only see which cached artifacts THIS gate used if their atimes are reset
    # first. Never decides the gate: a failure leaves the trim unarmed, which
    # it reports.
    python3 scripts/build/trim-caches.py --arm \
        || echo "ci gate: could not arm the cache trim (it will say so)" >&2
    # GitHub #6837 — a branch whose Zephyr patch set is not main's builds in a
    # private full copy of the shared workspace, never in the shared one, so
    # its patches reach the tree this run uses and no other run's. Nothing is
    # exported for main's set, or when NROS_ZEPHYR_WORKSPACE is already set.
    if ! zws="$(bash scripts/zephyr/private-workspace.sh "$(pwd)" "${NROS_ZEPHYR_VERSION:-3.7}" --if-needed)"; then
        echo "ci gate: NOT RUN — could not make the private Zephyr workspace this branch needs." >&2
        exit 1
    fi
    if [ -n "$zws" ]; then
        eval "$zws"
        export NROS_ZEPHYR_WORKSPACE
        echo "ci gate: Zephyr builds use $NROS_ZEPHYR_WORKSPACE (this branch's patch set)"
    fi
    # User ruling 2026-11-14 — the tier is chosen by the DIFF: one whose every
    # path is documentation (`scripts/ci/gate-tier.py` says which paths count,
    # and why a Markdown file Rust source reads does not) owes `check fast`
    # alone. Anything else, or a diff it cannot see, takes the full lane below.
    # No knob picks the tier; the script's reason line says what decided it.
    tier_out="$(python3 scripts/ci/gate-tier.py)" || tier_out="full"
    if [ "$(head -n 1 <<<"$tier_out")" = "docs" ]; then
        echo "ci gate: docs-only diff ($(sed -n 2p <<<"$tier_out")): running \`check fast\` alone."
        docs_rc=0
        bash scripts/ci/run-lane-steps.sh gate check::fast || docs_rc=$?
        [ "$docs_rc" -eq 0 ] && echo "CI gate passed (docs-only diff: check fast)."
        exit "$docs_rc"
    fi
    echo "ci gate: full lane ($(sed -n 2p <<<"$tier_out"))."
    # #5202 — fill this host's compiler cache from the NAS first. A docs-only
    # diff compiles nothing, so it never gets here. Off unless configured,
    # bounded by its own timeout, and never a verdict.
    bash scripts/build/shared-cache.sh pull
    # phase-584 W2 (RFC-0131 D3): the full gate is the `ci` lane
    # (`.config/gate-lanes.toml`), ONE nextest run with one junit. Its tiers
    # (fast, build, gate) hold every gate the old step list named, each once;
    # its preconditions (`check::cli-fresh` first, issue 1320) run in order
    # before nextest starts, fail-fast, so a stale CLI still fails first and
    # by name. `check-gate-lists.py --lane-steps ci` lists what it runs.
    gate_rc=0
    just check lane ci || gate_rc=$?
    # Post-verdict housekeeping is NOT here: it is `_gate-housekeeping`, outside
    # the wall limit (issue 2733).
    if [ "$gate_rc" -eq 0 ]; then
        echo "CI gate passed (compile + unit; no fixtures were built or needed)."
        exit 0
    fi
    # One nextest run does not stop at the first red gate, so every gate past a
    # passing precondition has a verdict in the junit; the red ones are named
    # in nextest's summary above.
    exit 1

# The gate's housekeeping, run by the host lock after `_gate-inner` has ended,
# outside its wall limit and hang detector and under a limit of its own (issue
# 2733). It reports and never decides the gate's exit code, so a failure here is
# a warning, and nothing in it may be a verdict step.
[private]
_gate-housekeeping:
    #!/usr/bin/env bash
    set -uo pipefail
    hk_rc=0
    # phase-543 W4: keep this worktree's multi-target build caches to their
    # budgets (`.config/cache-budgets.toml`), least recently used first, after
    # every run: five runs in one worktree once grew them by 160 G. The budget
    # wins over recency; only a cache a running build uses is spared, and a
    # cache still over budget makes this report fail (GitHub #6735). Every
    # eviction is logged. `NROS_KEEP_CACHES=1` reports instead.
    python3 scripts/build/trim-caches.py --apply || {
        echo "ci gate: cache trim FAILED (see above)" >&2
        hk_rc=1
    }
    # Issue 2611: finished worktrees fill the host. One line, only when a
    # worktree of yours that `just worktree-prune --apply` would remove is over
    # 10 GB. Advisory.
    python3 scripts/worktree-prune.py --reminder 2>/dev/null || true
    # #5202 — share what this gate compiled. Never fails (see the script).
    bash scripts/build/shared-cache.sh push
    exit "$hk_rc"

# Deprecated spelling of `just ci gate`. Kept because it is what CLAUDE.md,
# automation.yml (`notify`) and the docs say today.
[group("main")]
l1: gate

# Would the merge queue be able to apply <head>? The queue REBASES commit by
# commit, a gate MERGES in one step, so a branch whose intermediate commit
# conflicts passes a gate and then sits unmergeable in the queue. Run this
# before gating somebody's head: CLEAN, or CONFLICT / DUPLICATE naming the
# commit (a commit already on the base is ejected by the queue, not dropped).
[group("main")]
rebase-replay head base="origin/main":
    @bash scripts/ci/queue-rebase-replay.sh "{{ head }}" "{{ base }}"

# #5199 — the local tier before a push, chosen by the DIFF. The merge
# queue's batch run is the full verdict; this is the cheapest run that can
# still catch what the diff could break. `scripts/ci/quick-scope.py` says which
# of three it owes, and why:
#   docs   `check fast` alone (gate-tier.py's docs tier, unchanged);
#   quick  `check fast`, clippy over the changed packages, and the unit tests
#          of every package that depends on one (nextest `rdeps()`), per
#          workspace;
#   full   `just ci gate`, unchanged: a script, a gate, a lock, a toolchain
#          pin, a submodule, or anything the scope cannot see.
# No knob picks the tier. `just ci gate` stays, for debugging a queue red.
# One per host, under the same lock as the gate (issue 2602).
#
# `just ci quick <base>` diffs against <base> instead of origin/main, for a
# branch stacked on work that is not on main yet: without it, every commit
# on top of a branch that touched a just/ file reads `full`, because the
# parent's own files are in the diff. <base> must be an ancestor of HEAD
# (else `full`), and it is the caller's claim that <base> itself already
# passed its gate: the diff below it is not looked at.
# Diff-chosen pre-push tier: docs, quick (rdeps) or the full gate.
[group("main")]
quick base="":
    #!/usr/bin/env bash
    set -uo pipefail
    base="{{ base }}"
    if [ -z "$base" ]; then
        scope_out="$(python3 scripts/ci/quick-scope.py)" || scope_out="full"
    else
        # Ancestry through the truncation rule (issue 1476): a shallow clone
        # answers "unknown", never "no", and either one means `full`.
        . scripts/lib/git-history.sh
        anc="$(nros_git_ancestry "$base" HEAD)"
        if [ "$anc" = yes ]; then
            scope_out="$(python3 scripts/ci/quick-scope.py --base "$base")" || scope_out="full"
        else
            scope_out="$(printf 'full\nthe base %s is not a known ancestor of HEAD (%s)' "$base" "$anc")"
        fi
    fi
    tier="$(head -n 1 <<<"$scope_out")"
    echo "ci quick: $tier ($(sed -n 2p <<<"$scope_out"))."
    if [ "$tier" != "quick" ] && [ "$tier" != "docs" ]; then
        exec just ci gate
    fi
    exec bash scripts/ci/gate-host-lock.sh python3 scripts/build/disk-guard.py --who "ci quick" -- \
        just ci::_quick-inner "$tier" "$(tail -n +3 <<<"$scope_out")"

# The quick tier's body, run only under the host lock (issue 2602). `scope` is
# quick-scope.py's per-workspace lines: `<workspace>\t<pkg> <pkg>...`.
[private]
_quick-inner tier scope="":
    #!/usr/bin/env bash
    set -uo pipefail
    if ! just _require-worktree-provisioning; then
        echo "ci quick: NOT RUN — provisioning first (issue 1513)." >&2
        exit 1
    fi
    # GitHub #6735 — `ci quick` writes less than a gate, so it has its own
    # floor (`[floor.quick]`); while that is unmeasured, this host's run guard
    # alone. Under the host lock, so it is the free space the run starts with.
    if ! (source scripts/build/start-floor.sh && nros_start_floor "ci quick" quick NROS_QUICK_START_FREE_GIB); then
        echo "ci quick: NOT RUN — not enough free disk." >&2
        exit 1
    fi
    # Issue 3031 — the commits of every submodule whose pin this change moves,
    # which the hosted lanes provide with `init-moved` + `deepen`. Without them
    # `submodule-pins` can only say NOT VERIFIED, and the harness fails a skip.
    bash scripts/ci/pin-baseline.sh provide-moved
    rc=0
    bash scripts/ci/run-lane-steps.sh gate check::fast || rc=$?
    if [ "{{tier}}" = "docs" ] || [ "$rc" -ne 0 ]; then
        [ "$rc" -eq 0 ] && echo "ci quick passed (docs-only diff: check fast)."
        exit "$rc"
    fi
    source scripts/build/cargo.sh
    # shellcheck source=scripts/build/pyo3-python.sh
    source scripts/build/pyo3-python.sh
    nros_pin_pyo3_python
    # shellcheck source=scripts/ci/quick-filter.sh
    source scripts/ci/quick-filter.sh
    while IFS=$'\t' read -r ws pkgs; do
        [ -n "$ws" ] || continue
        # `*` (every package) must never reach the shell unquoted: it globbed
        # against the repo root and broke the filterset (quick-filter.sh).
        nros_quick_filter "$pkgs"
        filter="$QUICK_FILTER"
        clip=("${QUICK_CLIP[@]}")
        if [ "$ws" = "." ]; then
            manifest=()
            # One flag per LINE: `read -a` would keep only the first, and
            # nextest got a bare `--cargo-profile` (issue 3092).
            if ! nx_out="$(nros_cargo_nextest_args)"; then
                echo "ci quick: could not read the nextest flags (nros_cargo_nextest_args)" >&2
                rc=1
                continue
            fi
            mapfile -t nx <<<"$nx_out"
            # `test-unit`'s own exclusions, from the list both lanes read
            # (scripts/ci/unit-excludes.txt). They are still clipped below.
            source scripts/ci/unit-excludes.sh
            if ! nros_unit_exclude_args; then
                rc=1
                continue
            fi
            nx+=("${UNIT_EXCLUDE_ARGS[@]}")
        else
            manifest=(--manifest-path "$ws/Cargo.toml")
            nx=()
        fi
        if [ "${#clip[@]}" -gt 0 ]; then
            echo "--- ci quick: clippy ${clip[*]} ($ws) ---"
            cargo clippy "${manifest[@]}" "${clip[@]}" --all-targets -- -D warnings || rc=1
        fi
        echo "--- ci quick: nextest -E '$filter' ($ws) ---"
        # A change to a package with no tests and no dependents selects none,
        # which is a fine answer, hence `--no-tests=pass`.
        # #6381: through gate-nextest.sh, so the flake quarantine reaches it
        # (it supplies `--no-fail-fast`). One gate name per workspace, so each
        # gets its own junit: `ci-quick-root`, `ci-quick-packages-cli`, ...
        gate="ci-quick-root"
        [ "$ws" = "." ] || gate="ci-quick-$(printf '%s' "$ws" | tr -c 'A-Za-z0-9_-' '-')"
        trc=0
        bash scripts/test/gate-nextest.sh "$gate" "${manifest[@]}" --workspace "${nx[@]}" \
            -E "$filter" --no-tests=pass || trc=$?
        [ "$trc" -eq 0 ] || rc=1
    done <<<"{{scope}}"
    if [ "$rc" -eq 0 ]; then
        echo "ci quick passed (check fast + the changed packages and their dependents)."
    else
        echo "ci quick: RED. The queue's batch run is the verdict; \`just ci gate\` reproduces it locally." >&2
    fi
    exit "$rc"


# `just ci tier1 [part]` — `all` (the default) is the tier as it has always
# run: preconditions, `just check`, then `rust-rtos-link-check` + `test-all`.
#
# Issue 1651 — the PARTS exist so CI can run them on two runners at once. The
# `host-tests` integration job reached this recipe ~82 minutes in, and `just
# check` alone (fast + build) then took ~62 of its remaining 68, so every run
# from 2026-10-03 on hit the job's 150-minute ceiling inside `just check` —
# a job timeout reads `cancelled`, and `test-all` (the suite the lane exists
# for) was never reached once. `gates` and `run` are the same work, split:
#
#   gates — `just check`. Needs no fixture build.
#   run   — preconditions + `rust-rtos-link-check` + `test-all`.
#
# Where they run (issues 1684/1685, 2141): `gates`' work in gate.yml's
# scheduled `check-fast` / `check-fast-compile` / `check-build` jobs, which run
# the same gate set (host-tests' `gates` job duplicated them and was removed in
# issue 2141), and `run` in run-matrix.yml's `tier1` job on the self-hosted runner, after
# `just build tier1` — the hosted runner has neither the disk for the tier's
# fixtures (+37..39 G) nor the Zephyr/ThreadX provisioning its cover selects.
#
# Positional, like `ci matrix <depth>`: `just` does not parse `name=value` for
# a module recipe.
[group("ci")]
tier1 part="all":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ part }}" in
        all)   just ci::_tier1-step preconditions
               just ci::_tier1-step gates
               just ci::_tier1-step tests
               echo "CI passed (tier 1 — host-executable platforms; cross coverage needs \`just ci-matrix\`)!" ;;
        gates) just ci::_tier1-step gates ;;
        run)   just ci::_tier1-step preconditions
               just ci::_tier1-step tests ;;
        *) echo "just ci tier1: unknown part '{{ part }}' — expected 'all', 'gates' or 'run'." >&2
           echo "  all   = preconditions + just check + rust-rtos-link-check + test-all" >&2
           echo "  gates = just check" >&2
           echo "  run   = preconditions + rust-rtos-link-check + test-all" >&2
           exit 2 ;;
    esac

# phase-395 W19 — COORDINATE-scoped, like tier 2, and no longer
# `NROS_TEST_SCOPE=linux`.
#
# The name filter excluded `zephyr` and `threadx` outright — the very
# platforms `board-support.toml` grants tier 1 — so the lane covered one of
# the three it promised. No token spelling fixes that: `zephyr` also matches
# `zephyr_cortex_m_qemu`, which is tier 2. Coordinates select exactly the
# cover and nothing else, which is the same move phase-340 W3 made for tier
# 2 and the same reason.
#
# One computation reaching the build, the staleness gate and the run — the
# tier-2 recipe below spells it identically on purpose.
#
# issue 0482 — the preflight needs the SAME coordinate file the run gets.
# Without it the check refuses ("lane 'tier1' is coordinate-scoped, but
# NROS_TEST_COORDS is unset"), which made `just ci` unable to satisfy its own
# precondition: it failed identically before and after a successful
# `just build-test-fixtures lane=tier1`, so the message pointed at fixtures
# that were already there. The variable was passed to the RUN but not to the CHECK — the two halves of one fact, and
# only one of them had it — every step below gets it from one computation.
#
# `check` is a MODULE since the import->mod conversion, so it cannot share an
# invocation with root recipes: `just check rust-rtos-link-check test-all`
# parses as "recipe rust-rtos-link-check IN module check" and dies with
# "justfile does not contain recipe `check rust-rtos-link-check`". It used to
# mean three recipes. Split, so the module default runs as itself.
[private]
_tier1-step step:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/fixture-lane.sh
    coords="$(nros_lane_coords_file tier1)"
    coords="$(cd "$(dirname "$coords")" && pwd)/$(basename "$coords")"
    # issue 0482 — the preflight needs the SAME coordinate file the run gets.
    # Exported rather than prefixed per command: every step below needs both,
    # and the step runner (issue 1500) invokes them as `just <step>`.
    export NROS_FIXTURE_LANE=tier1 NROS_TEST_COORDS="$coords"
    # issue 1758 — the scope's OTHER half. Coordinates cannot say "no stock ROS 2
    # peer", and this lane's runner has the zenoh router and no ROS 2 CLI: the ROS
    # 2 interop tests belong to live-peer (`.config/interop-verdicts.toml`). Said
    # here, they deselect as `[SKIPPED:lane]` on every host alike; unsaid, every
    # one of them FAILS where ROS 2 is absent — never a skip that reads as a pass.
    unclaimed="$(nros_lane_unclaimed tier1)"
    export NROS_TEST_UNCLAIMED="$unclaimed"
    # issue 1500 — each part runs through the step runner so the log says WHERE
    # the time went: each step prints its wall clock as it finishes, which a
    # lane killed by a CI ceiling keeps (run 37176625915 spent 75 minutes here
    # and left no timestamp anywhere). `check::default` is `just check` spelled
    # as one step (`check` is a MODULE and cannot share an invocation with root
    # recipes), and `rust-rtos-link-check` / `test-all` are separate steps so
    # each is priced. The parts are issue 1651's split across two runners.
    case "{{ step }}" in
        preconditions) steps=(check::tier-preconditions) ;;
        gates)         steps=(check::default) ;;
        tests)         steps=(rust-rtos-link-check test-all check::size-markers-image) ;;
        *) echo "just ci::_tier1-step: unknown step '{{ step }}'" >&2; exit 2 ;;
    esac
    bash scripts/ci/run-lane-steps.sh "tier1-{{ step }}" "${steps[@]}"

# `just ci merge [board]` — RFC-0122 D8's per-merge set (phase-535 W8): every
# zenoh Example cell in Rust, C and C++ on each host witness board, i.e. the
# behaviour pairs plus the board's witnesses at the same coordinates. The
# 2026-11-12 ruling set those boards to `daily`; this lane stays as the
# re-measurement tool, run by the dispatch-only `merge-runtime.yml`.
# The RUN half; `just build merge` is the build half, as for the tiers.
#
# `board` is a SHARD: one board's `just` module (`linux`, `zephyr`,
# `threadx_linux`), exported as `NROS_LANE_MODULE` so the coordinate file, the
# freshness gate and the run all narrow to that board's slice. `just build
# merge` must have seen the same value: `merge-runtime.yml` sets it at job
# level, so both steps read one value. Empty = the whole lane.
#
# No `check::default` step: the gates run in `gate.yml` on the same tree.
[group("ci")]
merge board="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "{{ board }}" ]; then export NROS_LANE_MODULE="{{ board }}"; fi
    # Issue 1670 — every coordinate here is zenoh; no router, no verdict.
    just ci::_require-lane-router merge
    just _lane-gate merge
    source scripts/build/fixture-lane.sh
    coords="$(nros_lane_coords_file merge)"
    coords="$(cd "$(dirname "$coords")" && pwd)/$(basename "$coords")"
    export NROS_FIXTURE_LANE=merge NROS_TEST_COORDS="$coords"
    # issue 1758 — the scope's other half, as for the tiers.
    unclaimed="$(nros_lane_unclaimed merge)"
    export NROS_TEST_UNCLAIMED="$unclaimed"
    # Each step prints its wall clock (issue 1500); merge-runtime.yml reads the
    # job's step durations for RFC-0122 D9's p95.
    steps=(test-all)
    bash scripts/ci/run-lane-steps.sh "merge${NROS_LANE_MODULE:+-$NROS_LANE_MODULE}" "${steps[@]}"
    echo "CI passed (merge lane${NROS_LANE_MODULE:+, shard $NROS_LANE_MODULE})!"

# L3 — cross build + link + SYMBOL checks. No QEMU.
#
# The insight this lane rests on: `rust-rtos-link-check` already BUILDS
# 32-bit/cross ELFs and then throws them away, having only checked that linking
# succeeded. Those artifacts can answer far more, at no extra build cost.
#
# What a cross ELF proves without ever booting (design doc, "cheapest witness
# per defect class"):
#   * 32-bit layout — the sizes-header mirror class, 0088 -> 0114 -> 0122 ->
#     0123 -> 0245 -> 0268. A host build cannot see it; a 64-bit literal in
#     generated code breaks a 32-bit target and nothing on this machine notices.
#   * linker sections and staticlib DCE — 0155, 0163.
#   * static RAM ceilings — the whole of phase 392, which is meaningless where
#     RAM is unbounded.
#   * allocation-freedom — 0816, via the symbol table.
#
# QEMU is needed for scheduling, timing and real transport behaviour. It is not
# needed for any of the above, which is most of what has actually bitten here.
[group("main")]
l3:
    #!/usr/bin/env bash
    set -euo pipefail
    # Was a DEPENDENCY LIST at the root. A module cannot depend on a root
    # recipe, so it becomes an explicit call — and in a shebang recipe it has
    # to come after the shebang, which must be the first body line.
    just rust-rtos-link-check
    source scripts/build/cargo.sh
    echo "== L3 — interrogating the cross ELFs the link check just built =="
    checked=0
    for elf in \
        "examples/mps2-an385-freertos/rust/talker/target-link-check/thumbv7m-none-eabi/$(nros_cargo_platform_profile freertos)/mps2_an385_freertos_entry" \
        "examples/qemu-armv7a-nuttx/rust/talker/target-link-check/armv7a-nuttx-eabihf/$(nros_cargo_platform_profile nuttx)/qemu_armv7a_nuttx_entry" \
        "examples/threadx-linux/rust/talker/target-zenoh/$(nros_cargo_platform_profile threadx-linux)/threadx_linux_entry"
    do
        if [ ! -f "$elf" ]; then
            # Not a skip to paper over: the link check reports its own SKIP when
            # a cross toolchain is absent, and this loop must not turn that into
            # a silent pass. Say which artifact is missing and why that is fine.
            echo "  [absent] $elf — its toolchain was skipped upstream"
            continue
        fi
        echo "  mem-report --check: $elf"
        python3 scripts/nros-mem-report.py "$elf" --check
        checked=$((checked + 1))
    done
    if [ "$checked" -eq 0 ]; then
        echo "L3: no cross ELF was available to check — install a cross toolchain" >&2
        echo "    (`just setup freertos` / `just setup nuttx`) or this lane proves nothing." >&2
        exit 1
    fi
    # phase-391 W1/W4 (issues 0816/0843) — the heap-free tier, on a REAL image.
    # `heap-free-poc-mps2` calls `Executor::open_in` + `install_node_typed_in`
    # over per-class static storage, links spin_once/spin_some/spin_forever and
    # the core ParameterServer over caller-owned ParameterStorage (issue 0816:
    # the book's no-alloc sentences are held to THIS image by
    # `check-no-alloc-image.py --claims`, which reads the path below from this
    # recipe — move it and the claims gate fails), and links with NO allocation symbol at all
    # (no `#[global_allocator]`, no `malloc`, no `nros_platform_alloc`). The
    # check is the user's own verb, `nros image check --no-alloc` (issue 2667),
    # with the image named by path: one reader, never a second spelling. Three
    # earlier probes passed this gate vacuously at `symbols read: 1`; this one
    # reads the full symbol table of a linked image (~460). The build doubles
    # as issue 0843's tripwire: the leaf compiles `nros` WITHOUT the `alloc`
    # feature, so re-coupling the macro-path runtime to `alloc` breaks it.
    echo "== L3 — heap-free tier: link gate on the no-alloc image =="
    (cd packages/testing/nros-tests/bins/heap-free-poc-mps2 \
        && cargo build $(nros_cargo_profile_arg_string))
    "$(nros_cli_bin --checkout-only)" image check --no-alloc --tier heap-free --elf \
        "packages/testing/nros-tests/bins/heap-free-poc-mps2/target/thumbv7m-none-eabi/$(nros_cargo_target_profile_dir)/heap-free-poc-mps2"
    # Issue 2131 — and its C++ twin. `heap-free-cpp-poc-mps2` builds nros-cpp
    # and nros-c WITHOUT `alloc` (parameter store carved, `NROS_PARAMS_STORE`),
    # pulls their whole `#[no_mangle]` ABI in through `FORCE_LINK_ANCHOR`, and
    # links a C++ program that opens the executor, creates a node, declares,
    # sets and reads a parameter, makes a timer and spins. ~2,600 symbols.
    # Its C++ is compiled by `arm-none-eabi-g++`, from the same toolchain the
    # FreeRTOS link check above already needs.
    echo "== L3 — heap-free tier: link gate on the no-alloc C++ image =="
    (cd packages/testing/nros-tests/bins/heap-free-cpp-poc-mps2 \
        && cargo build $(nros_cargo_profile_arg_string))
    "$(nros_cli_bin --checkout-only)" image check --no-alloc --tier heap-free --elf \
        "packages/testing/nros-tests/bins/heap-free-cpp-poc-mps2/target/thumbv7m-none-eabi/$(nros_cargo_target_profile_dir)/heap-free-cpp-poc-mps2"
    echo "L3 passed — $checked cross ELF(s) checked without booting anything, and both heap-free images (Rust, C++) link clean."

# Tier 2 — phase-318 W4.d. Gate exactly the fixture COORDINATES the lane selected.
#
# The selection is 1-wise over platform x lang x rmw x kind (`nros_tests::ci_lane`),
# computed from `matrix::CELLS` and emitted by `lane-coords`. 17 of 59 coordinates
# (the count is gated by `ci_lane::tests::documented_lane_table_is_live`; do not
# hand-edit it here — run `lane-coords tier2 | wc -l`).
#
# Why 1-wise and not pairwise, which is what this lane originally specified: cost
# is COORDINATES, not cells, because cells share fixtures and fixtures are what
# take hours. The pairwise cover is 37 of 247 cells (15 %) but 35 of 51
# coordinates (69 %) — a middle tier costing 69 % of the sweep is one nobody runs,
# which is the failure mode RFC-0061 exists to fix. The pairwise coverage moved to
# `ci-matrix-nightly` rather than being dropped: platform x lang is exactly where
# the 0268 / 0245 / 0332 class lives.
#
# Note the gate and the BUILD read the same coordinate file, so they cannot
# disagree about what this lane covers.
#
# Issue 0393 / 0482 / phase-340 W3 — this lane's BUILD is its own lane:
#
#     just build-test-fixtures lane=tier2 && just ci-matrix
#
# That was false until phase-340 W3 and cost ~231 STALE failures when someone
# tried it: 0368 F8 had made `_require-fixtures` accept a `lane=tier2` stamp
# while `ci-matrix` still ran the WHOLE suite, so 34 of 47 coordinates were
# resolved and none of them had been built. 0482 fixed the honesty half by
# demanding an `all` build; W3 fixes the affordability half by narrowing the RUN
# to match the build instead.
#
# The narrowing is NOT name-based — `lane-filter.sh` selects platform families
# and this lane contains every platform (issue 0357 / 0482). It happens in the
# fixture RESOLVER: `NROS_TEST_COORDS` hands it this lane's coordinate file and
# a fixture whose `examples/fixtures.toml` row sits outside it reports SKIPPED
# instead of missing. Build-set and run-set are then one computation — the same
# `row_coord` against the same coordinate file — which is the invariant issue
# 0482 exists to protect. See `nros_tests::fixtures::lane`.
# `just ci matrix` runs at RUN depth; `just ci matrix build` at BUILD depth.
#
# CI is BREADTH x DEPTH (RFC-0061, amended by phase-410) and only depth is
# expensive. Measured 2026-08-31: `l3` takes 46 s against 20+ minutes for run
# depth. The two are NOT the same tree: run depth goes through tier 2's
# fixture build, and `l3` is the cargo road alone. Build depth is `l3` plus the
# CMake-road smoke since #5779 (`cmake-smoke` below, its cost stated there). The argument is POSITIONAL because `just` does
# not parse `name=value` for a MODULE recipe — `just ci matrix depth=build`
# sets depth to the literal string `depth=build`, measured.
#
# Each depth dispatches to a FIXED inner recipe rather than branching inside
# one body, so `check-lane-contracts` can walk each and prove its affordability
# claim. A parameterised body with conditionals is exactly what that gate
# cannot verify.
[group("ci")]
matrix depth="run":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{ depth }}" in
        run)   just ci::_matrix-run ;;
        build) just ci::_matrix-build ;;
        *) echo "just ci matrix: unknown depth '{{ depth }}' — expected 'run' or 'build'." >&2
           echo "  run   = build + execute (the 1-wise cover)" >&2
           echo "  build = build + link only, no boot" >&2
           exit 2 ;;
    esac

# Issue 1670 — a lane that RUNS zenoh cells must have the router, or it fails
# here, loudly, before it builds or runs anything.
#
# Without one, every zenoh runtime cell resolves no `rmw_zenohd` and reports
# `[SKIPPED] zenohd not found`: the lane reaches its cells and verifies none of
# them, which is the "verified nothing" shape `_check-skip-budget` names — only
# twenty minutes later and phrased as a coverage hole. Tier 2's self-hosted
# runner was that host (no `/opt/ros`, no router).
#
# Whether the lane NEEDS a router is read from its own coordinate file — the
# same `nros_lane_coords_file` the build and the run narrow by — so a lane
# whose cover holds no zenoh coordinate asks nothing. The router is resolved by
# `nros_zenohd_bin` (scripts/dev/zenohd.sh), the ONE resolver the harness
# (`ros_zenohd_path`), `just doctor` and `runner-doctor.sh nros-ros2` share.
# The remedy is the runner IMAGE (issues 1457/1482), never a host install.
[private]
_require-lane-router lane:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/fixture-lane.sh
    coords="$(nros_lane_coords_file {{ lane }})"
    if [ -z "$coords" ] || [ ! -s "$coords" ]; then
        echo "ERROR: lane {{ lane }} has no coordinate file to read its RMWs from (issue 1670)." >&2
        exit 1
    fi
    zenoh="$(awk -F, '$3 == "zenoh"' "$coords")"
    if [ -z "$zenoh" ]; then
        echo "lane {{ lane }}: no zenoh coordinate — no router needed."
        exit 0
    fi
    n="$(printf '%s\n' "$zenoh" | wc -l | tr -d ' ')"
    # shellcheck source=scripts/dev/zenohd.sh
    source scripts/dev/zenohd.sh
    rc=0
    router="$(nros_zenohd_bin)" || rc=$?
    if [ "$rc" -eq 0 ] && [ -n "$router" ]; then
        echo "lane {{ lane }}: ${n} zenoh coordinate(s); router: ${router}"
        exit 0
    fi
    echo "" >&2
    echo "ERROR: lane {{ lane }} runs ${n} zenoh coordinate(s) and this host resolves no" >&2
    echo "       rmw_zenohd (issue 1670). Every one of those cells would SKIP, so the lane" >&2
    echo "       would verify nothing for them while reporting no failure:" >&2
    printf '%s\n' "$zenoh" | sed 's/^/         /' >&2
    echo "       On a self-hosted runner the router comes from the IMAGE — its" >&2
    echo "       [prereq.ros-rmw-zenoh-cpp] — with ROS_DISTRO (or AMENT_PREFIX_PATH) in the" >&2
    echo "       runner's environment; never a host install (issues 1457, 1482)." >&2
    echo "       Check a host with: scripts/ci/runner-doctor.sh nros-ros2" >&2
    exit 1

[private]
_matrix-run:
    #!/usr/bin/env bash
    set -euo pipefail
    # Issue 1670 — a zenoh cell with no router skips, and a lane whose zenoh
    # cells all skip verified nothing while reading green. Refuse FIRST, before
    # the freshness gate: the cheapest question with the most specific answer.
    just ci::_require-lane-router tier2
    just _lane-gate tier2
    # issue 1253 / phase-449 W2 — WHICH CHECKOUT'S WORKSPACE IS THIS.
    #
    # `check-zephyr-workspace-checkout.sh` exists because a west workspace
    # nested inside a SECOND nano-ros checkout made tier 2 compile that tree's
    # `zephyr/`, platform sources and nros-cpp headers beside this tree's
    # generated entries — run 34319241943 failed that way and the next night the
    # same SHA built. Its own header says so, in those words.
    #
    # It was reached only by `check-tier-preconditions.sh`, which only the TIER-1
    # `ci` recipe runs. So the gate written FOR this lane was never run BY it:
    # a gate that works and does not run where its rule applies, which is
    # phase-450's subject. Cheap (it resolves two paths), and it must come before
    # the build rather than 15 minutes into a cmake configure, which is the whole
    # complaint issue 1253 files.
    #
    # issue 1395 — through the shared recipe, not a second `bash scripts/...`.
    # Placing it here fixed the RUN lane and left the BUILD lane uncovered: CI
    # runs `just build tier2` as its own EARLIER step, so this still arrived
    # after the compile it is about. `_require-owned-provisioned-roots` is now
    # a dependency of `build-test-fixtures` too, and one spelling is what lets
    # `check-provisioned-root-guard-reach` audit the reach at all.
    just _require-owned-provisioned-roots
    # issue 0368 F8 — tell the inner gates that this run is the tier-2 lane, not
    # the default `all`. Without it they DISAGREE: `_lane-gate tier2`
    # (content-based, over the tier-2 coordinates) passes, then the staleness
    # gate inside test-all audits the whole tier-3 fixture set and dies demanding
    # out-of-lane freshness the tier ladder said to skip.
    #
    # NROS_TEST_COORDS is the RUN's half of the same fact, and it is the SAME
    # file `nros_lane_coords_file` gives the build and the staleness gate — one
    # computation reaching all three, not three spellings of a lane.
    source scripts/build/fixture-lane.sh
    coords="$(nros_lane_coords_file tier2)"
    coords="$(cd "$(dirname "$coords")" && pwd)/$(basename "$coords")"
    # Steps and timing through the shared runner — see the tier1 lane.
    export NROS_FIXTURE_LANE=tier2 NROS_TEST_COORDS="$coords"
    # issue 1758 — the scope's OTHER half. Coordinates cannot say "no stock ROS 2
    # peer", and this lane's runner has the zenoh router and no ROS 2 CLI: the ROS
    # 2 interop tests belong to live-peer (`.config/interop-verdicts.toml`). Said
    # here, they deselect as `[SKIPPED:lane]` on every host alike; unsaid, every
    # one of them FAILS where ROS 2 is absent — never a skip that reads as a pass.
    unclaimed="$(nros_lane_unclaimed tier2)"
    export NROS_TEST_UNCLAIMED="$unclaimed"
    # issue 1739 — `weak-symbols-image` nm's the prebuilt cross images, so it
    # needs the fixture build this lane just did and belongs AFTER it; it ran
    # nowhere before. A row it cannot find is a reported `nros_check_skip`.
    # GitHub #7179 — `check::cli-fresh`, not `check::default`. Every way into
    # this lane has already run the fast tier: CI's `just build tier2` step
    # and a developer's `just build-test-fixtures lane=tier2` both reach it
    # through `_check-fast-unless-green-gate`. The rest of `check::default` is
    # owned elsewhere: the build tier by host-tests.yml's nightly `check build`
    # (every build gate in this runner's scope is in that lane's scope too,
    # `check-gate-lists.py --list tests --lane runner` against `--lane build`),
    # and `api-parity` + `probe-workspace-caps` by gate.yml's
    # `check-fast-compile`. Running it here again cost 66 min (tier 2, run
    # 50238558315) and 48 min (tier 2 nightly) on the heavy runner, before any
    # cell. Same removal issue 2141 made for tier 1. A CLI rebuilt after the
    # fixture build would stale every workspace fixture, so its freshness is
    # still asked, first.
    steps=(check::cli-fresh rust-rtos-link-check test-all check::weak-symbols-image check::size-markers-image check::max-frame)
    bash scripts/ci/run-lane-steps.sh tier2 "${steps[@]}"
    echo "CI passed (tier 2 — 1-wise cover; pairwise interactions need \`just ci-matrix-nightly\`)!"

# Tier 2 nightly — the pairwise cover over platform x lang x rmw x kind (37 of 50
# coordinates). The interaction coverage `ci-matrix` gives up to stay affordable:
# same class of defect, caught a day later instead of pre-merge.
#
# This monolithic form is for a machine that has every SDK — i.e. a developer's.
# In CI the same lane runs DISTRIBUTED across the daily nightly.yml run, because the
# per-platform toolchains do not coexist on one runner: `.github/workflows/
# nightly.yml` computes the cover with `lane-coords tier2-nightly`, derives the
# platform matrix from it, and its `lane-coverage` job asserts every module in the
# cover actually has a job. Change the lane here and CI follows, with no second
# edit — that is the whole reason the selection is computed.
# BUILD depth over the tier-2 breadth: cross build + link, no boot. This is
# what `queue.yml` runs on every merge group (phase-413 W1 — it ran in two
# places, `queue.yml` and `build-wide.yml`, with different provisioning and
# opposite verdicts; the latter was deleted on 2026-10-03, the queue's L3
# job having carried the lane per merge group since).
#
# It is `l3` — build depth means build, link, AND verify the link, which is the
# ELF symbol interrogation plus the heap-free gate that `l3` already does —
# PLUS the CMake-road smoke (#5779, issue 2990's ruling of 2026-11-27). `l3` is
# the cargo road only: it configures no CMake image, so before the smoke a
# green here said nothing about `cmake/`, which is the change the docs send to
# this depth (#4928 was gated green with none of its six toolchain files
# touched). The merge queue runs `l3` ALONE, not this recipe, so its per-merge
# cost is unchanged; the smoke runs in this local depth and in `run-matrix`'s
# scheduled tier-2 job (manager ruling 2026-12-10, option c).
[private]
_matrix-build: l3 cmake-smoke

# #5779 — the CMake-road smoke: one cheap C or C++ image per cross toolchain
# file under cmake/toolchain/, configured, built and linked through the same
# `workspace-fixtures-build.sh --id` road the fixture build uses, plus the
# `just check` recipes that cover a toolchain with no board row. The file set
# is derived and the mapping is `.config/cmake-toolchain-smoke.toml`, held
# complete by `check cmake-toolchain-smoke`. Each smoke is a separate command,
# and every one runs even after a red, so the summary names every toolchain
# file that failed rather than the first.
#
# Cost, measured 2026-12-12 at 4136d07c62 on a 32-core host (nros 243), fresh
# worktree after `nros setup nuttx`: COLD 756 s, WARM 281 s, all 7 built.
# Per smoke cold -> warm: freertos-c-zenoh-talker 79 -> 21, the mps3-an536
# freertos C++ workspace 284 -> 48, `check r5f-hard-float-abi` 0 -> 0, `check
# out-of-tree-board-images` 151 -> 140 (it copies its fixture to a scratch dir
# each run, so it is the largest WARM item), workspace-c-nuttx 126 -> 30, the
# nuttx riscv realtime workspace 55 -> 3, workspace-c-threadx-riscv64 61 -> 39.
# `ci matrix build` (l3 + this, warm) took 907 s. The worktree ended at 25 GB.
[group("ci")]
cmake-smoke:
    #!/usr/bin/env bash
    set -euo pipefail
    python3 scripts/ci/cmake-toolchain-smoke.py --check
    plan="$(python3 scripts/ci/cmake-toolchain-smoke.py --plan)"
    mapfile -t cmds <<< "$plan"
    failed=()
    for cmd in "${cmds[@]}"; do
        [ -n "$cmd" ] || continue
        echo "== cmake-smoke: $cmd =="
        t0=$SECONDS
        if bash -c "$cmd"; then
            echo "== cmake-smoke: ok in $((SECONDS - t0)) s: $cmd =="
        else
            echo "== cmake-smoke: FAILED in $((SECONDS - t0)) s: $cmd ==" >&2
            failed+=("$cmd")
        fi
    done
    if [ "${#failed[@]}" -gt 0 ]; then
        printf 'cmake-smoke: %d of %d smoke(s) failed:\n' "${#failed[@]}" "${#cmds[@]}" >&2
        printf '  %s\n' "${failed[@]}" >&2
        exit 1
    fi
    echo "cmake-smoke: all ${#cmds[@]} smoke(s) built"

[group("ci")]
matrix-nightly:
    #!/usr/bin/env bash
    set -euo pipefail
    # Issue 1670 — as `_matrix-run`.
    just ci::_require-lane-router tier2-nightly
    just _lane-gate tier2-nightly
    # issue 1253 / phase-449 W2 — WHICH CHECKOUT'S WORKSPACE IS THIS.
    #
    # `check-zephyr-workspace-checkout.sh` exists because a west workspace
    # nested inside a SECOND nano-ros checkout made tier 2 compile that tree's
    # `zephyr/`, platform sources and nros-cpp headers beside this tree's
    # generated entries — run 34319241943 failed that way and the next night the
    # same SHA built. Its own header says so, in those words.
    #
    # It was reached only by `check-tier-preconditions.sh`, which only the TIER-1
    # `ci` recipe runs. So the gate written FOR this lane was never run BY it:
    # a gate that works and does not run where its rule applies, which is
    # phase-450's subject. Cheap (it resolves two paths), and it must come before
    # the build rather than 15 minutes into a cmake configure, which is the whole
    # complaint issue 1253 files.
    #
    # issue 1395 — through the shared recipe, not a second `bash scripts/...`.
    # Placing it here fixed the RUN lane and left the BUILD lane uncovered: CI
    # runs `just build tier2` as its own EARLIER step, so this still arrived
    # after the compile it is about. `_require-owned-provisioned-roots` is now
    # a dependency of `build-test-fixtures` too, and one spelling is what lets
    # `check-provisioned-root-guard-reach` audit the reach at all.
    just _require-owned-provisioned-roots
    # issue 0368 F8 (same class as ci-matrix) — require the tier2-nightly lane so
    # the inner `_require-fixtures` accepts a per-family build instead of
    # demanding the `all` stamp the lane ladder said to avoid. phase-340 W3 —
    # NROS_TEST_COORDS narrows the RUN to the same cover, so that acceptance is
    # earned rather than asserted.
    source scripts/build/fixture-lane.sh
    coords="$(nros_lane_coords_file tier2-nightly)"
    coords="$(cd "$(dirname "$coords")" && pwd)/$(basename "$coords")"
    # Steps and timing through the shared runner — see the tier1 lane.
    export NROS_FIXTURE_LANE=tier2-nightly NROS_TEST_COORDS="$coords"
    # issue 1758 — the scope's OTHER half. Coordinates cannot say "no stock ROS 2
    # peer", and this lane's runner has the zenoh router and no ROS 2 CLI: the ROS
    # 2 interop tests belong to live-peer (`.config/interop-verdicts.toml`). Said
    # here, they deselect as `[SKIPPED:lane]` on every host alike; unsaid, every
    # one of them FAILS where ROS 2 is absent — never a skip that reads as a pass.
    unclaimed="$(nros_lane_unclaimed tier2-nightly)"
    export NROS_TEST_UNCLAIMED="$unclaimed"
    # GitHub #7179 — `check::cli-fresh`, not `check::default`. Every way into
    # this lane has already run the fast tier: CI's `just build tier2-nightly` step
    # and a developer's `just build-test-fixtures lane=tier2-nightly` both reach it
    # through `_check-fast-unless-green-gate`. The rest of `check::default` is
    # owned elsewhere: the build tier by host-tests.yml's nightly `check build`
    # (every build gate in this runner's scope is in that lane's scope too,
    # `check-gate-lists.py --list tests --lane runner` against `--lane build`),
    # and `api-parity` + `probe-workspace-caps` by gate.yml's
    # `check-fast-compile`. Running it here again cost 66 min (tier 2, run
    # 50238558315) and 48 min (tier 2 nightly) on the heavy runner, before any
    # cell. Same removal issue 2141 made for tier 1. A CLI rebuilt after the
    # fixture build would stale every workspace fixture, so its freshness is
    # still asked, first.
    steps=(check::cli-fresh rust-rtos-link-check test-all test-ignored check::size-markers-image check::max-frame)
    bash scripts/ci/run-lane-steps.sh tier2-nightly "${steps[@]}"
    echo "CI passed (tier 2 nightly — pairwise cover)!"

# Tier 3 — everything. The former `ci`.
#
# phase-318 W5.c — `test-ignored` (added by #328's fix, e7e5b84a0) joins the lane.
# Those tests had NO lane at all: they rot invisibly and then block the day
# someone enables them, which had already happened — the codegen compile-check
# had been failing since phase-303 W4 added the XCDR2 DHEADER seam, found only
# when 0345 ran it by hand and repaired the stubs. Green now, which is what makes
# laning it worth doing today when it was not last week.
# Issue 0651 — tier 3 now covers the Zephyr 4.4 rolling line, which until here
# existed only in the nightly. Two steps, cheapest first:
#   check::zephyr-kconfig-symbols  source only, ~2 s, needs `just zephyr
#                                 kconfig-trees` (613 MB of shallow clones)
#   zephyr tier3-cell             one real 4.4 build, needs the west workspace
# Both FAIL rather than skip when unprovisioned. That is the point: a lane that
# skips when unprovisioned reports the same colour as one that passed, which is
# how a `select` correct on 3.7 and misspelled on 4.4 reached the nightly a day
# later, attributed to whatever else moved. A host that cannot provision 4.4
# runs tier 2, which never claimed to cover it.
[group("ci")]
full:
    #!/usr/bin/env bash
    # Same stop-at-first-failure trade as `gate`, and the same reporting, for
    # the same reason: `just check` alone is hundreds of gates, and a red one used to
    # withdraw `test-all` and the Zephyr cell without saying it had. On the
    # longest lane in the ladder that is the most expensive place to misread a
    # result (issue 0952).
    set -uo pipefail
    steps=(check::default rust-rtos-link-check check::zephyr-kconfig-symbols test-all test-ignored check::size-markers-image check::max-frame zephyr::tier3-cell)
    if bash scripts/ci/run-lane-steps.sh full "${steps[@]}"; then
        echo "CI passed (tier 3 — full matrix, both Zephyr lines)!"
        exit 0
    fi
    exit 1

# Fast per-push CI gate: the dependency-free lint/check lane — no heavy builds,
# fixtures, QEMU, network, or ROS install. Runs anywhere. The heavier per-job
# mirrors are separate recipes you invoke when their prereqs are present:
#   just check sdk-index   (network — downloads + sha256-checks SDK release assets)
#   just scaffold-journey  (builds the CLI + a scaffolded project)
#   just colcon-parity     (needs ROS 2 + colcon on the host)
#   just acceptance        (builds the CLI + a scaffolded project)
# The full heavy lane stays `just ci` / `just test-all`.
# Provision the zenoh router ROS itself ships (RFC-0075 / phase-362).
#
# ONE spelling. `host-tests.yml` carried this twice — once as an if/else, once
# as a `||` chain — in two jobs that need the same thing, which is the second
# spelling CLAUDE.md warns about wearing CI clothes. There is no `just zenohd
# setup` any more because the vendored router was deleted; what remains is a
# distro package, and installing it is the only provisioning step.
#
# Absence is NOT a failure: the zenoh lanes SKIP and announce it, and
# `check-zenohd-router-skips` enforces that they can. A job that always fails
# is worse than lanes that honestly report what the host lacks.
#
# Needs root, which CI has and a workstation should not be asked for — so when
# it cannot install, it PRINTS the command instead of running `sudo` (CLAUDE.md:
# never sudo, tell the user).
[group("ci")]
provision-zenohd:
    #!/usr/bin/env bash
    set -uo pipefail
    # Issue 1128 — the package NAME comes from the index, not from here.
    #
    # This composed `ros-${distro}-rmw-zenoh-cpp` itself because the index could
    # only spell one distro, so the two agreed on humble and nowhere else: on a
    # jazzy runner this installed `ros-jazzy-…` while `nros setup --system`
    # went on reporting `ros-humble-…` missing. `[prereq.ros-rmw-zenoh-cpp]`
    # carries `ros-{ros_distro}-rmw-zenoh-cpp` now, and this asks for it.
    #
    # Through the helper rather than the CLI: this runs before anything has
    # built `nros`, which is the reason `prereq-packages.py` exists (phase-413
    # W3). Same index either way.
    #
    # `if !`, not a bare assignment. This recipe is `set -uo pipefail` with NO
    # `-e`, so a plain `pkg="$(…)"` would leave `pkg` EMPTY and keep going —
    # straight to the `apt-get install -y --no-install-recommends "${pkgs[@]}"` below,
    # which exits 0 on an empty argument and then reports `installed `. Same
    # swallow as issue 1466's workflow sites, reached through a missing `-e`
    # instead of through argument position.
    if ! pkg="$(python3 scripts/sdk/prereq-packages.py --manager apt ros-rmw-zenoh-cpp)"; then
        echo "provision-zenohd: could not resolve [prereq.ros-rmw-zenoh-cpp] from nros-sdk-index.toml." >&2
        echo "  Refusing to 'install' an empty package list and call it success (issue 1466)." >&2
        exit 1
    fi
    # issue 1853 — the row names a PAIR (the router and the libzenohc it links),
    # so this is a list. Split it once; `"$pkg"` as one argument would ask apt
    # for a package whose name contains a space.
    read -ra pkgs <<< "$pkg"
    # The PREFIX probe still needs the distro directly — that is a path on this
    # host, not a package name, and `nros_zenohd_bin` is the resolver for it.
    distro="${ROS_DISTRO:-humble}"
    if [ -n "$(command -v rmw_zenohd 2>/dev/null)" ] || \
       ls /opt/ros/"$distro"/lib/rmw_zenoh_cpp/rmw_zenohd >/dev/null 2>&1; then
        echo "provision-zenohd: $pkg already present"
        exit 0
    fi
    if [ "$(id -u)" != "0" ]; then
        # The remedy is DERIVED, never hand-written: `ros-rmw-zenoh-cpp` is
        # declared in `nros-sdk-index.toml` `[prereq.*]`, and `nros setup
        # --system` composes the native install command for whatever package
        # manager this host has. `check-sysdep-remedies` enforces that, and it
        # rejected a hand-written apt remedy here on the first run — the same
        # ad-hoc provisioning this change exists to remove. (That gate is a text
        # scan, so it also rejects a comment QUOTING the forbidden command,
        # which is why this one describes it instead.)
        # The protocol, not `echo … ; exit 0`. This step genuinely did not do
        # its job, and issue 0650's rule is that such a step must not report
        # success. `check-lane-skip-protocol` rejected the bare form here on
        # the first run — the third of this repo's own gates to catch this one
        # recipe while it was being written to remove ad-hoc provisioning.
        #
        # CI runs as root, so this branch is the workstation case: nothing is
        # installed behind your back, and the command comes from the index.
        source scripts/build/lane-skip.sh
        nros_lane_skip "not root: $pkg not installed. It is a declared prereq, so 'nros setup --system' prints the install command for this host and --sudo runs it. Without it every zenoh test FAILS (issue 1758)."
    fi
    if apt-get install -y --no-install-recommends "${pkgs[@]}" 2>/dev/null; then
        echo "provision-zenohd: installed $pkg"
        exit 0
    fi
    # One retry after refreshing the index — a container image's apt lists are
    # often older than the package.
    apt-get update -qq || true
    if apt-get install -y --no-install-recommends "${pkgs[@]}"; then
        echo "provision-zenohd: installed $pkg (after apt-get update)"
        exit 0
    fi
    # Issue 1758 — a lane that asked for the router and cannot get one FAILS
    # here. This was a warning that fell off the end with exit 0, and "zenoh
    # lanes will skip" is no longer true: a zenoh test without a router is red.
    echo "::error::provision-zenohd: $pkg could not be installed — every zenoh test in this lane would fail" >&2
    exit 1

[group("ci")]
fast:
    @just check fast check::no-std
    @echo "ci-fast passed!"
