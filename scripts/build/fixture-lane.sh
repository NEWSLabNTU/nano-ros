#!/usr/bin/env bash
# Fixture LANE resolution + the build stamp — issue 0393.
#
# Sourced, not executed. This is the one place a CI lane (RFC-0061 / phase-318)
# turns into the three things every consumer needs:
#
#   nros_lane_coords_file <lane>   the `platform,lang,rmw` set the lane needs
#   nros_lane_modules <lane>       the `just <module>` set that builds them
#   nros_fixtures_stamp_*          what a build actually produced, and whether
#                                  that covers the lane a run is about to use
#
# # Why this file exists
#
# `ci_lane.rs` already promised that "a lane's build, its staleness gate and its
# test run cannot disagree about what the lane covers" — but only the gate and
# the run read the selection. The build fanned out over every platform
# unconditionally, so tier 1 had to build all 337 manifest rows to prove the 180
# linux ones it runs (issue 0393).
#
# The stamp had the matching hole: three separate copies of
# `date -u > target/nextest/.fixtures-built` (justfile build-all, justfile
# build-test-fixtures, build-all.mk) wrote a bare timestamp, so
# `_require-fixtures` could ask "did a build finish?" and never "does what was
# built cover what I am about to run?". Issue 0351 fixed the sticky half of that
# (a failed run used to leave the stamp behind); this is the scope half.
#
# Three spellings of a two-line stamp is exactly the pattern CLAUDE.md's
# fix-the-class rule names, so the stamp writer is a function here and the three
# sites call it.

# The stamp path. Overridable for tests; every caller reads it from here rather
# than re-spelling the literal.
NROS_FIXTURE_STAMP="${NROS_FIXTURE_STAMP:-target/nextest/.fixtures-built}"

# Every lane token this repo knows.
#
#   all            not a `CiLane` — the absence of one (build/require
#                  everything). The default, and the pre-0393 behavior.
#   linux         every row of the `linux` module, no coordinate filter. This
#                  is what tier 1 needs: `just ci` scopes its RUN with
#                  `NROS_TEST_SCOPE=linux`, which selects every linux test
#                  binary — a BROADER set than `coords(Tier1)` (10 of 47
#                  coordinates). Building only the tier-1 coordinates would
#                  leave the other linux binaries absent and the run would
#                  mass-fail "Binary not found", which is the failure this
#                  preflight exists to prevent.
#   tier1/tier2/   the computed `CiLane` covers — i.e. which fixtures the lane
#   tier2-nightly  keeps FRESH. Correct for a BUILD only when the run is scoped
#                  to match, which `nros_lane_build_lane` is the arbiter of:
#                  tier 1 maps to `linux` (its run is filtered by NAME, which
#                  selects a broader set than its cover), while tier 2 and
#                  nightly map to THEMSELVES since phase-340 W3 — their run is
#                  narrowed at fixture-resolution time to the same coordinates.
#                  Passing one of these to `build-test-fixtures` builds the
#                  cover; passing it to `_require-fixtures` requires whatever
#                  that lane's RUN resolves. The two are different questions
#                  (issue 0482 — they used to be the same lookup, so a
#                  `lane=tier2` build satisfied a `ci-matrix` that then failed on
#                  34 unbuilt coordinates); they now have the same ANSWER for
#                  tier 2, which is the point of W3 rather than a reason to
#                  collapse them again.
#   merge          RFC-0122 D8's `cadence = "merge"` lane: every zenoh Example
#                  cell in Rust/C/C++ on each merge board. Coordinate-scoped
#                  like the tiers. CI runs it one SHARD per board
#                  (`merge-runtime.yml`), which is `NROS_LANE_MODULE` below.
#
# # A shard: one module's slice of a coordinate lane (`NROS_LANE_MODULE`)
#
# Set `NROS_LANE_MODULE=<just module>` and every consumer of a coordinate lane
# answers for that module's slice instead of the whole lane: the coordinate
# file (`lane-coords <lane> --module <m>`), the module fan-out, the stamp and
# the preflight. They read ONE computation, so a shard's build, its staleness
# gate and its run cannot select different sets (the issue 0482 rule, applied
# to a slice). The stamp records the module, and a stamp from one shard covers
# no other shard and not the whole lane.
_NROS_LANES="all linux tier1 tier2 tier2-nightly merge"

# Retired spellings of the host lane / scope / `just` module — phase-500.
# `native` named them until the maintainer's 2026-10-14 ruling (native = any
# general-purpose host, linux = Linux); the host build is Linux-only, so the
# word is `linux`. W2 kept `native` as a deprecated alias for one cycle and W5
# RETIRED it: a retired token is REFUSED, naming its successor, never mapped.
# `check-host-platform-vocabulary` (check 11) refuses an `old=new` mapping
# table, a function that echoes a successor, and a root `native` recipe.
_NROS_RETIRED_HOST_TOKENS="native"

# nros_retired_host_token_hint <tok> — print why a retired token is refused
# (to stdout, for the caller's error message) and return 0; return 1, printing
# nothing, for any other token. Never a mapping: the caller refuses.
nros_retired_host_token_hint() {
    local tok="${1:-}" old
    for old in $_NROS_RETIRED_HOST_TOKENS; do
        if [ "$tok" = "$old" ]; then
            echo "'$old' is no longer a lane, scope or module name: write 'linux' (the host build is Linux-only — phase-500)."
            return 0
        fi
    done
    return 1
}

# Normalize a lane argument as it arrives from `just`.
#
# `just <recipe> lane=tier2` passes the string `lane=tier2` VERBATIM as the
# positional value — just's `name=value` CLI form sets variables, not recipe
# parameters. The repo's existing recipes each strip their own prefix by hand
# (`doctor` and `setup` both do `${x#tier=}`); this is that idiom in one place
# so a third copy does not appear here. Bare `tier2` works too, since both
# spellings reach users through `just --list` and the docs.
#
# Issue 2893: EVERY helper here that takes a lane normalises through this at
# entry, so a recipe may forward `{{lane}}` as it arrived. A dependency added to
# `build-test-fixtures` forwarded `lane=tier2` to `nros_lane_modules`, which
# validated it raw and refused, so every scheduled tier 2 run stopped before
# building anything (`fixture-lane: unknown lane 'lane=tier2'`).
# `tests/lane-arg-spelling-tests.sh` holds every helper that calls
# `nros_lane_validate` to this.
nros_lane_arg() {
    local lane="${1:-all}"
    lane="${lane#lane=}"
    echo "${lane:-all}"
}

nros_lane_validate() {
    local lane="$1"
    local known
    for known in $_NROS_LANES; do
        if [ "$lane" = "$known" ]; then return 0; fi
    done
    local hint
    if hint="$(nros_retired_host_token_hint "$lane")"; then
        echo "fixture-lane: unknown lane '$lane' — $hint" >&2
        return 2
    fi
    echo "fixture-lane: unknown lane '$lane' — expected one of: $_NROS_LANES" >&2
    return 2
}

# Resolve a lane to a coordinate file and echo its path. Echoes NOTHING for
# `all` (no filtering) — callers test for an empty string.
#
# The coordinates come from `lane-coords`, the same binary `_lane-gate` uses, so
# the build cannot compute a different selection from the gate.
# issue 0523 — the newest prebuilt nros-tests bin `<name>` (`lane-coords`,
# `cell-isolation`), or empty when none is usable.
#
# Empty means "compile it": either nothing is built, or what is built predates a
# source of `nros-tests` and would answer for a tree that no longer exists.
# NEWEST rather than a preferred profile — preferring `nros-fast-release` picked
# an eleven-day-old artifact on this host while `debug` was current.
_nros_tests_bin() {
    local name="$1" best="" best_t=0 b t
    # EVERY profile dir, not a hardcoded three — issue 1314.
    #
    # This read `for p in nros-fast-release debug release`, and the repo's own
    # development default is none of them: `nros_cargo_profile::DEFAULT_PROFILE`
    # is `nros-relwithdebinfo`, so the binary lands in
    # `target/nros-relwithdebinfo/` and this lookup had never seen it. Two
    # spellings of one fact — the profile table, and a list beside it — which is
    # the drift class this repo keeps paying for.
    #
    # It stayed invisible because the fallback WORKS: `nros_lane_coords_file`
    # ran `cargo run` instead, which is correct in a build recipe. It is not
    # correct on the TEST path, and removing it from there is all of issue 0523
    # part B: nested inside a `cargo nextest run` it blocks on the build lock
    # and every case that reaches here TIMES OUT at 60 s. Measured 5 of 28, the
    # day `lane_build_covers_run` was finally put in a lane — with a freshly
    # built binary sitting in a directory this loop did not name.
    #
    # A glob cannot go stale when the profile table moves, and needs no
    # knowledge of that table here. "Newest wins" is unchanged, and so is the
    # freshness check below — which is what keeps a foreign or museum profile
    # dir from being believed, and is why widening the scan is safe.
    for b in target/*/"$name"; do
        [ -x "$b" ] || continue
        t="$(stat -c %Y "$b" 2>/dev/null || echo 0)"
        if [ "$t" -gt "$best_t" ]; then
            best_t="$t"
            best="$b"
        fi
    done
    [ -n "$best" ] || return 0
    # Any source newer than the binary ⇒ it is stale; say nothing and let the
    # caller rebuild. `-quit` stops at the first hit, so this stays cheap.
    if [ -n "$(find packages/testing/nros-tests/src -type f -newer "$best" -print -quit 2>/dev/null)" ]; then
        return 0
    fi
    printf '%s' "$best"
}

# phase-535 W10 (issue 2475 defect 4) — scope `generate-bindings` and the
# `_require-leaf-includes` guard to one lane's fixture rows. Exports
# `NROS_CODEGEN_COORDS` (read by `scripts/lib/codegen_scope.py`) when the lane
# narrows by coordinate, and clears it otherwise, so an `all`/`linux` build
# never inherits a narrowing from its environment.
nros_codegen_scope_export() {
    local lane f
    lane="$(nros_lane_arg "${1:-all}")"
    unset NROS_CODEGEN_COORDS
    f="$(nros_lane_coords_file "$lane")" || return $?
    if [ -n "$f" ]; then
        NROS_CODEGEN_COORDS="$(cd "$(dirname "$f")" && pwd)/$(basename "$f")"
        export NROS_CODEGEN_COORDS
    fi
}

# Issue 2510 — export `NROS_FIXTURE_COORDS` for one lane, the variable every
# fixture builder narrows its rows by. ONE spelling, because the first fix put
# the narrowing in `compile-check-fixtures.sh` and the variable was exported
# only by `build-test-fixtures-leaves`, while `build-test-fixtures` calls the
# compile-check stage from its own body: merge-runtime run 43534848324 still
# built both FreeRTOS rows on the threadx shard. Clears it for `all`/`linux`,
# which select by module, so no caller inherits a narrowing it did not ask for.
nros_fixture_coords_export() {
    local lane f
    lane="$(nros_lane_arg "${1:-all}")"
    unset NROS_FIXTURE_COORDS
    [ "$lane" != "all" ] || return 0
    f="$(nros_lane_coords_file "$lane")" || return $?
    if [ -n "$f" ]; then
        NROS_FIXTURE_COORDS="$(cd "$(dirname "$f")" && pwd)/$(basename "$f")"
        export NROS_FIXTURE_COORDS
    fi
}

# nros_lane_sources <lane> -- GitHub #7047. The index `[source.*]` names the
# rows this lane's fixture build reaches need, one per line, derived by
# `fixtures-manifest.py lane-sources` from each row's platform (the board
# descriptor that names it, and the index board beside it). The build's own
# selection, so the preflight and the build cannot disagree: `all` reads every
# row, `linux` the linux rows plus the compile-check stage (which no
# coordinate narrows there), a coordinate lane its coordinate file. A narrowed
# build (NROS_FIXTURE_ID / NROS_FIXTURE_BUILDER) narrows the rows the same way.
# An EMPTY argument is no fixture build at all (a recipe that names no lane),
# and prints nothing, which is not the same as `all`.
nros_lane_sources() {
    local lane f
    [ -n "${1:-}" ] || return 0
    lane="$(nros_lane_arg "$1")"
    nros_lane_validate "$lane" || return 2
    local -a scope=()
    case "$lane" in
        all) ;;
        linux) scope=(--platform linux) ;;
        *)
            f="$(nros_lane_coords_file "$lane")" || return $?
            scope=(--coords-from "$f")
            ;;
    esac
    if [ -n "${NROS_FIXTURE_ID:-}" ]; then scope+=(--id "$NROS_FIXTURE_ID"); fi
    if [ -n "${NROS_FIXTURE_BUILDER:-}" ]; then scope+=(--builder "$NROS_FIXTURE_BUILDER"); fi
    python3 scripts/build/fixtures-manifest.py lane-sources "${scope[@]}"
}

nros_lane_coords_file() {
    local lane
    lane="$(nros_lane_arg "$1")"
    nros_lane_validate "$lane" || return 2
    # `all` and `linux` are MODULE-level selections, not coordinate ones: they
    # build every row of what they select, so there is nothing to filter by.
    # An explicit `if`, not `[ … ] || [ … ] && return` — under `set -e` a failing
    # final test in an AND-OR list aborts the caller.
    if [ "$lane" = "all" ] || [ "$lane" = "linux" ]; then
        return 0
    fi
    local shard="${NROS_LANE_MODULE:-}"
    local out="target/nextest/lane-coords-${lane}${shard:+-${shard}}.txt"
    local -a slice=()
    if [ -n "$shard" ]; then slice=(--module "$shard"); fi
    mkdir -p target/nextest
    # issue 0494 — write to a TEMP file and rename. `> "$out"` truncates the
    # file the instant the redirection is set up, and `cargo run` then COMPILES
    # for seconds-to-minutes before writing a byte. Every reader in that window
    # sees an empty file, and because the narrowing fails CLOSED on empty
    # coordinates (correctly), one truncated file fails every narrowed test at
    # once. Measured on one tree at one commit: 223 real failures, 203 of them
    # `no coordinates`; the immediate re-run with the file already populated
    # gave 20. Same tree — the gate was non-deterministic.
    #
    # rename(2) within one directory is atomic, so a concurrent reader now sees
    # either the previous content or the new content, never a truncated one.
    local tmp="${out}.tmp.$$"
    # issue 0523 part B — RUN the selector; compile it only if nobody already
    # has. `cargo run` here is correct in a BUILD recipe and wrong on the
    # preflight/test path: `lane-coords` is a bin of `nros-tests`, so any edit to
    # that crate invalidates it and the next call recompiles the whole package
    # before writing a byte (the comment above says "seconds-to-minutes"). Three
    # `lane_build_covers_run` cases reach this through
    # `nros_fixtures_stamp_require` and blew nextest's 60 s per-test timeout —
    # and only inside a SWEEP, where concurrent cargos hold the package-cache
    # and build-directory locks. Solo the same call is instant, which is exactly
    # how it read as green after a partial fix.
    #
    # A prebuilt binary is used ONLY when no source of its crate is newer than
    # it. A stale selector answers for a tree that no longer exists: one dated
    # eleven days back reported 12 tier-2 coordinates where the sources said 13,
    # and the mismatch surfaced as a coordinate-drift error blaming the guard.
    local bin
    bin="$(_nros_tests_bin lane-coords)"
    if [ -n "$bin" ]; then
        if ! "$bin" "$lane" "${slice[@]}" > "$tmp"; then
            echo "fixture-lane: $bin failed for '$lane'" >&2
            rm -f "$tmp"
            return 1
        fi
    elif ! cargo run -q -p nros-tests --bin lane-coords -- "$lane" "${slice[@]}" > "$tmp"; then
        echo "fixture-lane: lane-coords failed for '$lane'" >&2
        rm -f "$tmp"
        return 1
    fi
    mv -f "$tmp" "$out"
    # An empty selection would make the caller build (or require) nothing and
    # look instant rather than broken — the same refusal `_coords_for` makes in
    # fixtures-manifest.py.
    if [ ! -s "$out" ]; then
        echo "fixture-lane: lane '$lane'${shard:+ (shard $shard)} selected zero coordinates — refusing" >&2
        rm -f "$out"
        return 1
    fi
    echo "$out"
}

# nros_cell_isolation_file — issue 2251. Write the allocator's baked isolation
# table (`cell-isolation`, a bin of nros-tests) to a file and echo its path, for
# `zephyr-fixture-leaves.sh --isolation-table`. The formulas live in
# `nros_tests::alloc` alone; a build reads their VALUES from here.
#
# Same rules as `nros_lane_coords_file`: a current prebuilt binary if one
# exists, `cargo run` otherwise (correct in a BUILD recipe, which is the only
# caller), and a temp file renamed into place so a concurrent reader never sees
# a truncated table. An empty table refuses: every lookup would then fail with
# a message about a missing cell instead of about the table.
nros_cell_isolation_file() {
    local out="target/nextest/cell-isolation.tsv"
    mkdir -p target/nextest
    local tmp="${out}.tmp.$$"
    local bin
    bin="$(_nros_tests_bin cell-isolation)"
    if [ -n "$bin" ]; then
        if ! "$bin" > "$tmp"; then
            echo "fixture-lane: $bin failed" >&2
            rm -f "$tmp"
            return 1
        fi
    elif ! cargo run -q -p nros-tests --bin cell-isolation > "$tmp"; then
        echo "fixture-lane: cell-isolation failed" >&2
        rm -f "$tmp"
        return 1
    fi
    mv -f "$tmp" "$out"
    if [ ! -s "$out" ]; then
        echo "fixture-lane: cell-isolation printed no cells — refusing" >&2
        rm -f "$out"
        return 1
    fi
    # Absolute: the consumer is handed it as an argument and may run elsewhere.
    echo "$PWD/$out"
}

# nros_lane_unclaimed <lane> — the host capabilities a lane does NOT claim.
#
# Issue 1758: the scope's second axis beside the coordinates. Prints the
# `NROS_TEST_UNCLAIMED` value (possibly empty: the lane claims everything). It
# is a property of the LANE, so every runner of the lane exports the same value
# — `just ci tier1` and `just test tier1` included. Pure bash for the same
# reason as `nros_lane_build_lane` below; `CiLane::unclaimed` is the
# declaration, and `tests/lane_build_covers_run.rs` asserts the two agree.
nros_lane_unclaimed() {
    local lane
    lane="$(nros_lane_arg "$1")"
    nros_lane_validate "$lane" || return 2
    case "$lane" in
        # The tier runners carry the zenoh router and no ROS 2 CLI; their ROS 2
        # interop tests belong to live-peer (`.config/interop-verdicts.toml`).
        # No lane claims a host bridge (phase-497 W3) or real-time scheduling
        # (phase-162 W1): both need root to grant, so their e2e runs only where
        # a person claims it on purpose.
        tier1 | tier2 | tier2-nightly | merge) echo "ros2,host-bridge,rt-sched" ;;
        # Module-level lanes claim everything they select, but those two.
        all | linux) echo "host-bridge,rt-sched" ;;
        *)
            echo "fixture-lane: no unclaimed set declared for '$lane' — add it to" >&2
            echo "              nros_lane_unclaimed AND CiLane::unclaimed" >&2
            return 2
            ;;
    esac
}

# nros_scope_coords_file <just module> — a PLATFORM scope's coordinate file.
#
# With `NROS_SCOPE_BOARD=<PlatformId>` set, the file holds that one board's
# rows instead (phase-558), and a board the module does not own is refused.
#
# Issue 1758. `just test <platform>` runs that module's suite; unscoped, a test
# of ANOTHER platform its filter reaches would claim its coordinate and fail on
# a fixture this scope never built. This writes every manifest row (west leaves
# included) the module owns — what `just <module> build-fixtures` builds — and
# echoes the path, for `NROS_TEST_COORDS`.
#
# rc 0 with NO output: the module owns no fixture row (`px4`) or is not a
# platform (`xrce`, `cyclonedds`), so its run stays unscoped and claims every
# coordinate. Any other failure is fatal: an unscoped run here would be the
# laundering this exists to prevent, in the other direction.
nros_scope_coords_file() {
    local module="${1:?usage: nros_scope_coords_file <just module>}"
    # phase-558 — `NROS_SCOPE_BOARD=<PlatformId>` narrows the scope to ONE
    # board of the module (the nightly's per-board job). Its own file name, so
    # a board's slice never reads as the module's whole scope.
    local board="${NROS_SCOPE_BOARD:-}"
    local out="target/nextest/scope-coords-${module}${board:+-${board}}.txt"
    local tmp="${out}.tmp.$$" rc=0 bin
    local -a slice=(--scope "$module")
    if [ -n "$board" ]; then slice+=(--board "$board"); fi
    mkdir -p target/nextest
    bin="$(_nros_tests_bin lane-coords)"
    if [ -n "$bin" ]; then
        "$bin" "${slice[@]}" > "$tmp" 2> "${tmp}.err" || rc=$?
    else
        cargo run -q -p nros-tests --bin lane-coords -- "${slice[@]}" \
            > "$tmp" 2> "${tmp}.err" || rc=$?
    fi
    case "$rc" in
        0)
            mv -f "$tmp" "$out"
            rm -f "${tmp}.err"
            echo "$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"
            ;;
        1 | 2)
            # lane-coords' two refusals: no rows (1), not a platform module (2).
            # For a BOARD slice either is fatal: running the module unscoped
            # would hand one board's verdict every other board's tests.
            if [ -n "$board" ]; then
                echo "fixture-lane: lane-coords ${slice[*]} refused (rc $rc):" >&2
                cat "${tmp}.err" >&2
                rm -f "$tmp" "${tmp}.err"
                return 1
            fi
            rm -f "$tmp" "${tmp}.err"
            ;;
        *)
            echo "fixture-lane: lane-coords --scope $module failed (rc $rc):" >&2
            cat "${tmp}.err" >&2
            rm -f "$tmp" "${tmp}.err"
            return 1
            ;;
    esac
}

# nros_scope_modules <just module> — the `just` modules a PLATFORM scope's build
# must schedule, one per line: its own, plus the module of every row that SERVES
# one of its coordinates (`lane-coords --scope <m> [--board <b>] --modules`).
# Issue 2548's rule for a merge shard, applied to a platform scope and to one
# board's slice (`NROS_SCOPE_BOARD`, as `nros_scope_coords_file` reads it).
nros_scope_modules() {
    local module="${1:?usage: nros_scope_modules <just module>}"
    local board="${NROS_SCOPE_BOARD:-}" bin
    local -a args=(--scope "$module")
    if [ -n "$board" ]; then args+=(--board "$board"); fi
    args+=(--modules)
    bin="$(_nros_tests_bin lane-coords)"
    if [ -n "$bin" ]; then
        "$bin" "${args[@]}"
    else
        cargo run -q -p nros-tests --bin lane-coords -- "${args[@]}"
    fi
}

# nros_scope_build_peers <just module> — build the rows of OTHER modules that
# serve this platform scope's coordinates, narrowed by the scope's own
# coordinate file. The ONE spelling for every recipe that builds a platform
# scope's fixtures (`just build <platform>`, the nightly per-board Build step):
# the module's own verb builds its own rows, and this builds the peers its run
# resolves through `serves`. Before it, the per-board nightly built its module
# alone and its run failed on the Linux peers (`int32-sink`,
# `lifecycle-driver`, `linux_robot2`) -- nightly 46395483893, re-cut 6.
nros_scope_build_peers() {
    local module="${1:?usage: nros_scope_build_peers <just module>}"
    local coords mods m
    coords="$(nros_scope_coords_file "$module")" || return 1
    if [ -z "$coords" ]; then
        return 0
    fi
    mods="$(nros_scope_modules "$module")" || return 1
    for m in $mods; do
        if [ "$m" = "$module" ]; then continue; fi
        echo "scope $module${NROS_SCOPE_BOARD:+ ($NROS_SCOPE_BOARD)}: building the $m rows that serve it"
        NROS_FIXTURE_COORDS="$coords" just "$m" build-fixtures || return 1
    done
}

# nros_setup_lane_boards <just module>
#
# Provision every board whose examples this module's fixture build reaches.
# A board example row is DERIVED (`[board_example_lanes]` in fixtures.toml), and
# the board states its own needs (its SDK index entry, its road's build tools),
# so the lane provisions it with `nros setup <board>` and never with a tool list
# written here: a list beside the table is a second spelling that drifts the
# day a board joins a lane (linux-aarch64-musl needs zig, the C++ FreeRTOS
# boards their SDKs). The module's coordinates come from `lane-coords --scope`,
# the same answer `just <module> build-fixtures` builds, so setup and build
# cannot select different boards. A module that owns no board example row
# provisions nothing.
nros_setup_lane_boards() {
    local module="${1:?usage: nros_setup_lane_boards <just module>}"
    local coords boards board
    if ! coords="$(nros_scope_coords_file "$module")"; then
        echo "fixture-lane: could not read the coordinates of \`just $module\`" >&2
        return 1
    fi
    [ -n "$coords" ] || return 0
    if ! boards="$(python3 scripts/build/fixtures-manifest.py lane-boards --coords-from "$coords")"; then
        echo "fixture-lane: fixtures-manifest.py lane-boards failed for \`just $module\`" >&2
        return 1
    fi
    for board in $boards; do
        printf '\n=== nros setup %s (a board example on the %s lane) ===\n' "$board" "$module"
        nros setup "$board" || return 1
    done
}

# nros_lane_boards <build lane>
#
# GitHub #6743 -- the boards whose examples a fixture build of `<lane>` reaches,
# one per line, by the same `lane-boards` answer `nros_setup_lane_boards` uses,
# so the preflight checks exactly the boards setup provisions. `all` selects
# every row and `linux` is the `linux` module's scope; every other lane is its
# coordinate file.
nros_lane_boards() {
    local lane coords
    lane="$(nros_lane_arg "${1:?usage: nros_lane_boards <build lane>}")"
    case "$lane" in
        all)
            python3 scripts/build/fixtures-manifest.py lane-boards --every-row
            return
            ;;
        linux) coords="$(nros_scope_coords_file linux)" || return 1 ;;
        *) coords="$(nros_lane_coords_file "$lane")" || return 1 ;;
    esac
    [ -n "$coords" ] || return 0
    python3 scripts/build/fixtures-manifest.py lane-boards --coords-from "$coords"
}

# nros_board_tools_missing <nros CLI> <board>
#
# The `[tool.*]` packages a board's index entry names that `nros setup --tool
# <t> --check` does not find at the pin, space-separated; empty when all are.
# A package with no `[tool.*]` row (a source, a target) is setup's to judge.
nros_board_tools_missing() {
    local cli="$1" board="$2" pkgs t missing=""
    pkgs="$(python3 scripts/lib/index_tool.py board-packages "$board")" || return 1
    for t in $pkgs; do
        python3 scripts/lib/index_tool.py version "$t" >/dev/null 2>&1 || continue
        "$cli" setup --tool "$t" --check >/dev/null 2>&1 || missing="$missing $t"
    done
    printf '%s' "${missing# }"
}

# The fixture BUILD lane a RUN of `<lane>` needs — issue 0482.
#
# `nros_lane_coords_file` answers "which fixtures must be FRESH": the lane's own
# cell selection, and legitimately narrow — that narrowing IS the tier-2 saving.
# This answers the other question, "which fixtures must EXIST", which is a
# property of the RUN and not of the cell cover:
#
#   just ci             filters the run to host binaries -> a `linux` build covers it
#   just ci-matrix      runs the WHOLE suite             -> only an `all` build covers it
#
# Both were being answered from the one lane name. `_require-fixtures` was
# handed `NROS_FIXTURE_LANE=tier2`, asked "does the stamp cover tier 2?", and a
# `just build-test-fixtures lane=tier2` is a perfectly good answer to THAT
# question — so the preflight passed and the run then discovered 34 of 47
# coordinates missing, one test at a time (~231 failures after a build that
# reported success). The justfile already said tier 2's build had to be `all`;
# a comment is not a gate.
#
# The DECLARATION of which lanes narrow their run lives in `CiLane::run_scope`,
# next to the cell selection it has to stay consistent with, and is emitted by
# `lane-coords <lane> --build-lane`. This is the runtime implementation of the
# same mapping — deliberately pure bash and NOT a `cargo run`, because this runs
# inside a preflight whose whole job is to fail in seconds, and because
# `packages/testing/nros-tests/tests/lane_build_covers_run.rs` has to be able to
# exercise it without compiling anything (CLAUDE.md: no compilation inside
# tests). That test is what binds the two: it runs this function for every lane
# and asserts the answer equals `CiLane::build_lane()`, so the second spelling
# cannot drift the way `matches_filters` drifted from `matrix_fixture_coverage`.
nros_lane_build_lane() {
    local lane
    lane="$(nros_lane_arg "$1")"
    nros_lane_validate "$lane" || return 2
    case "$lane" in
        # Module-level lanes are their own build lane.
        all | linux) echo "$lane" ;;
        # phase-395 W19 — tier 1 maps to ITSELF now, like tier 2.
        #
        # It used to map to the `linux` MODULE, and the reason was sound while
        # it lasted: `just ci` narrowed its run by NAME
        # (`NROS_TEST_SCOPE=linux`), which selects every host test BINARY — a
        # broader set than `coords(Tier1)` — so a coordinate-scoped build would
        # have left the rest absent.
        #
        # That premise is gone. `just ci` now narrows by COORDINATE, so the run
        # and the build ask the same question again and the answer is the lane
        # itself. The old mapping had also become actively wrong: the `linux`
        # module does not build zephyr native_sim or threadx-linux fixtures, and
        # tier 1 covers both — `lane-coords tier1 --modules` returns
        # `linux threadx_linux zephyr`.
        tier1) echo "$lane" ;;
        # phase-340 W3 — these narrow their run at fixture-RESOLUTION time
        # (`RunScope::LaneCoords`; `NROS_TEST_COORDS` -> `fixtures::lane`), to
        # exactly the coordinates `--coords-from` told the build to produce. So
        # a lane's own build now covers its own run, and this maps each to
        # itself. Before phase-340 W3 both mapped to `all`, because the run was
        # unnarrowed and every coordinate had to exist — which is what made the
        # middle rung cost the top rung's build (issue 0482).
        tier2 | tier2-nightly) echo "$lane" ;;
        # RFC-0122 D8 — coordinate-scoped like the tiers, so its own build.
        merge) echo "$lane" ;;
        *)
            # Unreachable while `_NROS_LANES` and this case agree; a new lane
            # that lands in neither arm must fail LOUDLY, because the silent
            # readings ("" or `all`) are respectively a hang and a laundered
            # requirement.
            echo "fixture-lane: no build lane declared for '$lane' — add it to" >&2
            echo "              nros_lane_build_lane AND CiLane::run_scope" >&2
            return 2
            ;;
    esac
}

# Echo the `just <module>` names a lane needs, one per line (deduped by
# lane-coords: `nuttx` owns both arm and riscv, `zephyr` both native_sim and
# fvp). For `all`, echoes nothing — callers treat that as "no filter".
nros_lane_modules() {
    local lane
    lane="$(nros_lane_arg "$1")"
    nros_lane_validate "$lane" || return 2
    if [ "$lane" = "all" ]; then
        return 0
    fi
    if [ "$lane" = "linux" ]; then
        echo linux
        return 0
    fi
    local mods
    mods="$(cargo run -q -p nros-tests --bin lane-coords -- "$lane" --modules)" || return 1
    # A shard builds its own module — and only one the lane selects, or the
    # shard would build (and stamp) a slice that is not the lane's — plus the
    # module of every row that SERVES one of the shard's coordinates (issue
    # 2548: the threadx shard's run needs the Linux C observer, a `linux` row).
    if [ -n "${NROS_LANE_MODULE:-}" ]; then
        local m found=0
        for m in $mods; do
            if [ "$m" = "$NROS_LANE_MODULE" ]; then found=1; fi
        done
        if [ "$found" = 0 ]; then
            echo "fixture-lane: NROS_LANE_MODULE=$NROS_LANE_MODULE is not a module of lane '$lane'" >&2
            echo "              (its modules: $(echo $mods))" >&2
            return 2
        fi
        cargo run -q -p nros-tests --bin lane-coords -- "$lane" --shard-modules "$NROS_LANE_MODULE"
        return
    fi
    printf '%s\n' "$mods"
}

# Does the RUN IN PROGRESS need fixtures for `<platform-token>`?
#
# Issue 0405 / phase-337 W3.f. `lane-coords --modules` schedules `just <module>
# build-fixtures`, and a module may own SEVERAL fixture platforms (`nuttx` owns
# `nuttx` and `nuttx-riscv`; `esp32` owns `esp32` and `esp32`).
# Such a module has to build the ones its lane asked for and skip the ones it
# did not — a riscv NuttX build costs an arm↔rv-virt kernel reconfigure, so
# "always build both" is not free, and "never build the second" is issue 0405.
#
# `NROS_FIXTURE_COORDS` is exported by `build-test-fixtures-leaves` for the tier
# lanes and UNSET for `lane=all` / a bare `just <module> build-fixtures`. Unset
# therefore means "no narrowing" — i.e. yes, build it — which is the same
# reading `fixtures-build.sh` gives the variable.
#
# One helper rather than a `grep` open-coded per module: the second spelling is
# how this class of bug comes back (CLAUDE.md, fix-the-class).
nros_lane_wants_platform() {
    local platform="${1:?usage: nros_lane_wants_platform <fixtures.toml platform token>}"
    [ -n "${NROS_FIXTURE_COORDS:-}" ] || return 0
    [ -s "${NROS_FIXTURE_COORDS}" ] || {
        echo "fixture-lane: NROS_FIXTURE_COORDS=${NROS_FIXTURE_COORDS} is empty or absent" >&2
        return 2
    }
    grep -q "^${platform}," "$NROS_FIXTURE_COORDS"
}

# nros_lane_wants_rmw <platform> <rmw>
#
# Issue 1758 — the RMW-level twin of `nros_lane_wants_platform`: does this run
# select any `<platform>,<lang>,<rmw>` row? A step with an RMW-specific
# prerequisite (the cyclonedds passes need a host `idlc`) asks this BEFORE the
# probe, so a lane that never selected the rows does not ask for the tool, and
# one that did fails without it rather than skipping. Unset coords = every row.
nros_lane_wants_rmw() {
    local platform="${1:?usage: nros_lane_wants_rmw <platform> <rmw>}"
    local rmw="${2:?usage: nros_lane_wants_rmw <platform> <rmw>}"
    [ -n "${NROS_FIXTURE_COORDS:-}" ] || return 0
    [ -s "${NROS_FIXTURE_COORDS}" ] || {
        echo "fixture-lane: NROS_FIXTURE_COORDS=${NROS_FIXTURE_COORDS} is empty or absent" >&2
        return 2
    }
    grep -q "^${platform},[^,]*,${rmw}\$" "$NROS_FIXTURE_COORDS"
}

# --- the stamp -------------------------------------------------------------
#
# Format (line-oriented, greppable):
#
#   # nano-ros fixture build stamp
#   built_at=2026-08-01T09:12:33Z      (upper bound — stamped on success)
#   started_at=2026-08-01T08:41:07Z    (lower bound — issue 0499)
#   lane=tier1
#   coord=linux,rust,zenoh
#   coord=linux,c,zenoh
#
# `lane=all` carries no `coord=` lines and means "everything". A file with no
# `lane=` key at all is a PRE-0393 stamp (bare timestamp); it is read as
# `lane=all`, which is what it meant, so an existing tree does not start failing
# its preflight after this change.

nros_fixtures_stamp_clear() {
    rm -f "$NROS_FIXTURE_STAMP"
    # issue 0499 — record when the build STARTED, beside the (now absent) stamp.
    #
    # `built_at` is stamped on SUCCESS, so it is an UPPER bound on the build's
    # own output: every artifact the run produced is older than it. A consumer
    # asking "which artifacts belong to this build?" needs a LOWER bound, and
    # filtering on `built_at` marks the whole current build as history —
    # measured, and it made check-artifact-identity-budget skip permanently.
    #
    # Written HERE because this function already owns "a build is starting",
    # and it survives the shell boundary between the clearing recipe and the
    # writing one, which a variable would not.
    #
    # `mkdir -p` FIRST — on a runner whose `target/nextest/` does not exist yet
    # (a fresh checkout, or one swept by `runner-sweep.sh`) the redirect has
    # nowhere to land and bash prints
    #
    #   fixture-lane.sh: line NNN: target/nextest/.fixtures-built.started: \
    #       No such file or directory
    #
    # into the job log. `2>/dev/null` does not suppress it — redirections are
    # applied left to right, so the `>` fails before the `2>` is in place — and
    # `|| true` then swallows the status, so the lower bound is silently absent
    # for the whole build. `stamp_write` has always had this `mkdir`, which is
    # why the UPPER bound survived and only the 0499 lower bound went missing:
    # every consumer that asks "which artifacts did THIS build produce?" falls
    # back to "cannot filter", and that is the permanent skip 0499 exists to
    # prevent. Seen in run-matrix 35826999550 and every scheduled run before it.
    mkdir -p "$(dirname "$NROS_FIXTURE_STAMP")" 2>/dev/null || true
    printf '%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "${NROS_FIXTURE_STAMP}.started" 2>/dev/null || true
}

# nros_fixtures_skipped_modules [joblog]
#
# The modules this build did NOT achieve, from the fan-out's own joblog — one
# `<stage>\t<start>\t<end>\t<dur>\t<status>` row per module, status 78 being
# `nros_lane_skip` ("a precondition is missing"), issue 0599.
#
# phase-411 W1. The stamp used to record the lane's NOMINAL coordinates, from
# the manifest, regardless of what the build achieved — so a module that skipped
# for a missing toolchain still read as covered, `nros_fixtures_stamp_require`
# answered "yes, covered", and the run proceeded to skip its tests. The skip was
# laundered into a coverage claim, and every consumer downstream read the claim
# instead of the reality.
#
# The build already knew. This just writes it down.
nros_fixtures_skipped_modules() {
    local joblog="${1:-tmp/build-test-fixtures-latest/build-test-fixtures.joblog}"
    [ -r "$joblog" ] || return 0
    # Field 5 is the status. 78 = SKIPPED; a non-zero, non-78 status fails the
    # build after every stage has run (issue 2226), so it never reaches the
    # stamp and needs no arm here.
    awk -F'\t' 'NR>1 && $5==78 {print $1}' "$joblog" 2>/dev/null | sort -u
}

# nros_fixtures_stamp_write <lane>
#
# Called only after a build succeeds. Records the lane AND the coordinate set,
# so the reader can answer coverage rather than recency.
nros_fixtures_stamp_write() {
    local lane
    lane="$(nros_lane_arg "${1:-all}")"
    nros_lane_validate "$lane" || return 2
    local coords=""
    if [ "$lane" != "all" ]; then
        coords="$(nros_lane_coords_file "$lane")" || return 1
    fi
    local skipped
    skipped="$(nros_fixtures_skipped_modules | tr '\n' ' ')"
    mkdir -p "$(dirname "$NROS_FIXTURE_STAMP")"
    {
        echo "# nano-ros fixture build stamp (issue 0393) — lane + coordinates built"
        echo "built_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
        # issue 0499 — the LOWER bound. Absent on a stamp written without a
        # preceding `stamp_clear` (a legacy or hand-made stamp), and a consumer
        # must treat its absence as "cannot filter", never as "nothing is new".
        if [ -r "${NROS_FIXTURE_STAMP}.started" ]; then
            echo "started_at=$(cat "${NROS_FIXTURE_STAMP}.started")"
        fi
        echo "lane=$lane"
        # A shard's stamp says which slice it built (see the header).
        if [ -n "${NROS_LANE_MODULE:-}" ] && [ -n "$coords" ]; then
            echo "lane_module=$NROS_LANE_MODULE"
        fi
        # phase-411 W1 — what the build ACHIEVED, not only what it was asked
        # for. A consumer that reads `lane=` alone is reading an intention.
        local m
        for m in $skipped; do echo "skipped_module=$m"; done
        if [ -n "$coords" ]; then sed 's/^/coord=/' "$coords"; fi
    } > "$NROS_FIXTURE_STAMP"
    rm -f "${NROS_FIXTURE_STAMP}.started"
    echo "fixture stamp: $NROS_FIXTURE_STAMP (lane=$lane)"
    if [ -n "$skipped" ]; then
        # Loud, and at the moment the fact is known. The 0599 header records
        # what a skip invisible at the point of decision costs: it resurfaces as
        # an artifact error twenty minutes later, with a remedy naming the
        # command that had just "succeeded".
        echo ""
        echo "  NOT BUILT — these modules skipped a missing prerequisite:"
        for m in $skipped; do echo "      $m    (provision: just setup $m)"; done
        echo "  A run needing them will FAIL rather than skip. This stamp does"
        echo "  not claim them."
        echo ""
    fi
}

# Echo the modules the recorded build did NOT achieve (phase-411 W1).
# Empty for a legacy stamp, which is why the caller must treat absence as
# "cannot tell", never as "nothing was skipped".
nros_fixtures_stamp_skipped() {
    [ -f "$NROS_FIXTURE_STAMP" ] || return 1
    sed -n 's/^skipped_module=//p' "$NROS_FIXTURE_STAMP"
}

# Echo the stamp's lane, or `all` for a legacy timestamp-only stamp.
nros_fixtures_stamp_lane() {
    [ -f "$NROS_FIXTURE_STAMP" ] || return 1
    local lane
    lane="$(sed -n 's/^lane=//p' "$NROS_FIXTURE_STAMP" | head -1)"
    # A stamp written before phase-500 W2 names the retired `native` lane; it
    # is echoed as written, so it covers no current lane and the run asks for
    # a rebuild (phase-500 W5 — never read as `linux`).
    echo "${lane:-all}"
}

# nros_lane_run_is_narrowed <build-lane>
#
# For a MODULE-level build lane (`all`, `linux`) there is nothing to check —
# those cover any run. For a COORDINATE-scoped one, the run must be narrowed to
# the same coordinates or the lane is back to issue 0482: a build that produced
# 152 of 333 rows, accepted for a run that resolves all 333.
#
# The narrowing is `NROS_TEST_COORDS`, read by `nros_tests::fixtures::lane`. It
# must be SET, non-empty, and hold exactly the lane's coordinates — an
# arbitrary file would let a caller widen the build's acceptance while narrowing
# the run somewhere else entirely, which is the two-spellings-of-one-fact defect
# (issue 0443) with a new pair of names.
nros_lane_run_is_narrowed() {
    local want="$1"
    case "$want" in
        all | linux) return 0 ;;
    esac

    local want_file
    want_file="$(nros_lane_coords_file "$want")" || return 1
    # `all`/`linux` returned above, so a coordinate lane always has a file;
    # an empty name here would feed `comm` an empty filename and hang.
    [ -n "$want_file" ] || {
        echo "fixture-lane: no coordinate file for '$want' — refusing rather than" >&2
        echo "              comparing against nothing" >&2
        return 1
    }

    if [ -z "${NROS_TEST_COORDS:-}" ] || [ ! -s "${NROS_TEST_COORDS}" ]; then
        echo "ERROR: lane '$want' is coordinate-scoped, but NROS_TEST_COORDS is unset" >&2
        echo "       or empty — so the RUN would resolve every coordinate while this" >&2
        echo "       preflight accepts a build of only ${want}'s." >&2
        echo "" >&2
        echo "       That is issue 0482: preflight green, then ~231 failures on" >&2
        echo "       fixtures the lane never built. The tier recipes export it;" >&2
        echo "       a hand-run 'NROS_FIXTURE_LANE=$want just test-all' must too." >&2
        echo "" >&2
        echo "  Run:  just ci-matrix        (or ci-matrix-nightly)" >&2
        echo "  Or:   NROS_TEST_COORDS=\"\$(bash -c 'source scripts/build/fixture-lane.sh; nros_lane_coords_file $want')\"" >&2
        echo "" >&2
        echo "  (bypass with  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
        return 1
    fi

    local differing
    differing="$(comm -3 \
        <(grep -v '^[[:space:]]*\(#.*\)\?$' "$want_file" | sort -u) \
        <(grep -v '^[[:space:]]*\(#.*\)\?$' "$NROS_TEST_COORDS" | sort -u))"
    if [ -n "$differing" ]; then
        echo "ERROR: NROS_TEST_COORDS does not hold lane '$want''s coordinates." >&2
        echo "       The RUN would then be narrowed to a different set from the one" >&2
        echo "       this preflight is accepting a build for — two spellings of one" >&2
        echo "       fact (issue 0443), which is how they drift." >&2
        echo "       Differing coordinate(s):" >&2
        printf '         %s\n' $differing >&2
        echo "" >&2
        echo "  file: $NROS_TEST_COORDS" >&2
        echo "  lane: $want_file" >&2
        return 1
    fi
    return 0
}

# nros_fixtures_stamp_require <lane>
#
# The `_require-fixtures` preflight. Fails when no build has run, or when the
# build that did run does not COVER the RUN the named lane is about to perform —
# naming the missing coordinates instead of telling a tier-1 user to build 157
# cross fixtures they will never run.
#
# Issue 0482 — note the argument is the lane the RUN is scoped by, and the
# requirement is `nros_lane_build_lane "$lane"`, NOT the lane itself. Those are
# the same thing only for lanes whose run is narrowed to match their cover
# (`linux`), and asking the wrong one is the whole defect: a `lane=tier2` build
# satisfied a `ci-matrix` that then executed every test binary in the tree.
nros_fixtures_stamp_require() {
    local lane
    lane="$(nros_lane_arg "${1:-all}")"
    nros_lane_validate "$lane" || return 2

    # What this RUN needs to EXIST. `$lane` is kept for the diagnostics, which
    # have to be able to say "you asked for lane X, whose run needs build Y" —
    # collapsing them would reproduce the confusion in the error message.
    local want
    want="$(nros_lane_build_lane "$lane")" || return 1

    if [ ! -f "$NROS_FIXTURE_STAMP" ]; then
        echo "ERROR: test fixtures not built — 'just test-all' would mass-fail with 'Binary not found'." >&2
        echo "" >&2
        if [ "$want" = "all" ]; then
            echo "  Run:  just build-test-fixtures" >&2
        else
            echo "  Run:  just build-test-fixtures lane=$want" >&2
        fi
        if [ "$want" != "$lane" ]; then
            echo "" >&2
            echo "  (lane '$lane' does not narrow its test RUN, so every fixture must exist" >&2
            echo "   — 'lane=$lane' would build only the coordinates it keeps FRESH.)" >&2
        fi
        echo "" >&2
        echo "  (built them another way? bypass with  NROS_SKIP_FIXTURE_CHECK=1 just test-all )" >&2
        return 1
    fi

    local have
    have="$(nros_fixtures_stamp_lane)"
    # A build of everything covers every lane; nothing else to check. Note this
    # returns BEFORE the narrowing check below on purpose: with every fixture
    # present, an unnarrowed run is fine, and `NROS_FIXTURE_LANE=tier2` on top
    # of a full build is a legitimate combination (scope the FRESHNESS gate,
    # keep the run wide).
    # phase-411 W1 — a build of everything covers every lane ONLY if it built
    # everything. This early return is where a skip became a coverage claim:
    # `lane=all` with an unprovisioned module skipped still answered "covered",
    # so the run proceeded and its tests skipped for absent binaries, and the
    # sweep was green. The stamp now records what was achieved, so ask it.
    #
    # A legacy stamp has no `skipped_module=` lines and this is empty — which
    # means "cannot tell", not "nothing was skipped", so behaviour there is
    # unchanged rather than newly strict.
    local stamp_skipped
    stamp_skipped="$(nros_fixtures_stamp_skipped 2>/dev/null)"
    if [ -n "$stamp_skipped" ]; then
        echo "ERROR: the recorded fixture build did not cover every module." >&2
        echo "" >&2
        echo "  These skipped a missing prerequisite and were NOT built:" >&2
        local m
        for m in $stamp_skipped; do
            echo "      $m    (provision: just setup $m)" >&2
        done
        echo "" >&2
        echo "  A run over them would report SKIPPED and the sweep would be" >&2
        echo "  green, which is why this is an error and not a warning." >&2
        echo "" >&2
        echo "  Either provision them and rebuild, or run only what you have:" >&2
        echo "      just <module> test        # e.g. just linux test" >&2
        echo "" >&2
        echo "  (deliberately accepting the gap?  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
        return 1
    fi

    if [ "$have" = "all" ]; then
        return 0
    fi

    # phase-340 W3 — from here on the caller is relying on a build NARROWER than
    # everything, which is only a correct answer while the RUN is narrowed too.
    # What narrows it is `NROS_TEST_COORDS` reaching the test processes: the
    # tier recipes export it and `recipes_run_the_scope_their_lane_declares`
    # gates that, but a HAND-RUN `NROS_FIXTURE_LANE=tier2 just test-all`
    # bypasses both and reproduces issue 0482 exactly — narrow stamp accepted,
    # whole suite resolved, ~231 failures. Checked HERE, where the acceptance is
    # actually granted, not only where it is configured; gating one of the two
    # would be a gate narrower than the rule it enforces (issue 0196).
    nros_lane_run_is_narrowed "$want" || return 1

    # Requiring everything from a scoped build cannot be satisfied — say so in
    # those terms rather than listing 150 missing coordinates.
    if [ "$want" = "all" ]; then
        echo "ERROR: fixtures were built for lane '$have', but this run needs ALL of them." >&2
        if [ "$lane" != "all" ]; then
            echo "" >&2
            echo "       '$lane' narrows which fixtures must be FRESH (its cell cover)," >&2
            echo "       not which must EXIST: the recipe runs the whole test suite, so" >&2
            echo "       every coordinate's fixtures are resolved. Issue 0482 — a" >&2
            echo "       'lane=$lane' build used to satisfy this check and the run then" >&2
            echo "       failed STALE on ~34 coordinates it had never built." >&2
        fi
        echo "" >&2
        echo "  Run:  just build-test-fixtures" >&2
        echo "" >&2
        echo "  (bypass with  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
        return 1
    fi

    # A shard covers its own slice only (see the header). Same lane name,
    # different slice, is a different build.
    local have_mod want_mod
    have_mod="$(sed -n 's/^lane_module=//p' "$NROS_FIXTURE_STAMP" | head -1)"
    want_mod="${NROS_LANE_MODULE:-}"
    if [ "$have" = "$want" ] && [ "$have_mod" != "$want_mod" ]; then
        echo "ERROR: fixtures were built for lane '$have' shard '${have_mod:-<whole lane>}'," >&2
        echo "       and this run is shard '${want_mod:-<whole lane>}'." >&2
        echo "" >&2
        echo "  Run:  NROS_LANE_MODULE=${want_mod} just build-test-fixtures lane=$want" >&2
        echo "" >&2
        echo "  (bypass with  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
        return 1
    fi
    if [ "$have" = "$want" ]; then
        return 0
    fi

    # Different lanes: the built set must be a superset of the wanted one.
    #
    # `want` is what a COVERING BUILD would have been given, so it is either
    # module-level (`linux`; `all` returned above) or — once some lane narrows
    # its run and `run_scope` says so — coordinate-scoped. Both shapes are
    # handled: the coordinate diff below needs a coordinate file, and a
    # module-level requirement has none.
    local want_file missing
    want_file="$(nros_lane_coords_file "$want")" || return 1

    if [ -z "$want_file" ]; then
        # want=linux — a MODULE-level requirement: every row of the host
        # module, which is a strict SUPERSET of any coordinate cover of the host
        # (tier 1 selects 10 of the 47 coordinates). A coordinate-scoped build
        # therefore cannot satisfy it and there is no diff to show. Without this
        # arm the `comm` below would be handed an empty filename and `sort` would
        # read stdin — the preflight would HANG rather than fail.
        echo "ERROR: fixtures were built for lane '$have', which is coordinate-scoped and" >&2
        echo "       cannot cover the module-level lane '$want' (a coordinate cover is a" >&2
        echo "       strict subset of a module's rows, so the run would fail 'Binary not" >&2
        echo "       found' on the remainder)." >&2
        echo "" >&2
        echo "  Run:  just build-test-fixtures lane=$want" >&2
        echo "" >&2
        echo "  (bypass with  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
        return 1
    fi

    if [ "$have" = "linux" ]; then
        # The LANE name and the fixture TOKEN are one word now. Phase-337 W8.c
        # moved the token (`lane-coords` → `fixture_tokens()`) to `linux` to
        # match `PlatformId::Linux`; phase-500 W2 moved the lane after it, so
        # the seam this comment used to point at is closed.
        #
        # A `linux`-lane build covers every row of the host module, so it covers
        # any lane whose coordinates are ALL on the host — which is true of tier 1
        # by construction. Checked rather than assumed: if the tier-1 selection
        # ever grows a cross-platform cell this reports it instead of waving a
        # run through on fixtures that were never built.
        # An empty `want_file` (a module-level requirement) returned above.
        missing="$(grep -v '^linux,' "$want_file" || true)"
    else
        missing="$(comm -23 \
            <(sort -u "$want_file") \
            <(sed -n 's/^coord=//p' "$NROS_FIXTURE_STAMP" | sort -u))"
    fi
    if [ -z "$missing" ]; then
        return 0
    fi

    echo "ERROR: fixtures were built for lane '$have', which does not cover '$want'." >&2
    echo "       Missing coordinate(s):" >&2
    printf '         %s\n' $missing >&2
    echo "" >&2
    echo "  Run:  just build-test-fixtures lane=$want" >&2
    echo "" >&2
    echo "  (bypass with  NROS_SKIP_FIXTURE_CHECK=1 )" >&2
    return 1
}
