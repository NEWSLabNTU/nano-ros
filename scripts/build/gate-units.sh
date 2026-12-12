#!/usr/bin/env bash
# Run a build gate's independent UNITS a few at a time, and report them in order.
#
# phase-489. `check-scaffold-builds.sh` (21 `nros new` variants) and
# `check-template-copy-out.sh` (every template a user copies out) each built
# their units one after another, every unit a cold cargo/cmake build in its own
# scratch tree. On a 48-CPU host that made them `check::build`'s wall clock:
# 1197 s and 905 s of a lane whose other 19 gates were done long before, at
# 5255 and 3044 CPU-seconds. The units share nothing (each owns its scratch
# tree and its cargo root, issue 0616), so nothing but the loop serialised them.
#
# Usage, from a script that has sourced `gate-scratch.sh` and run
# `nros_gate_scratch_init`:
#
#     jobs="$(nros_gate_unit_jobs NROS_SCAFFOLD_JOBS)" || exit 2
#     nros_gate_scratch reports <gate>-reports || exit 3
#     nros_gate_units "$jobs" "$reports" <fn> <unit>...
#     for i in "${!units[@]}"; do
#         rc="$(nros_gate_unit_report "$reports" "$i" <ok-rc>...)"
#         ...
#     done
#
# `<fn> <unit>` runs in a subshell with its stdout and stderr captured to
# `<reports>/<i>.out`, and its status written to `<reports>/<i>.rc`. A unit
# must therefore report only through its output and its status — a global it
# assigns is lost, which is the property that makes it safe to run alongside
# the others. Both callers' units already did.

# shellcheck source=scripts/lib/wait-any.sh
source "$(dirname "${BASH_SOURCE[0]}")/../lib/wait-any.sh"

# The number of units to run at once: `$<var>` if set, else one per 8 CPUs,
# clamped to 1..8 — and never more than the scratch filesystem holds. Each unit
# keeps a scratch tree under `$TMPDIR` (`gate-scratch.sh`), measured at up to
# 4.7 GiB for a C++ scaffold or template copy (2.0 GiB for a Rust one; issue
# 2356), so `<unit-GiB>` (default 5, or `NROS_GATE_UNIT_DISK_GIB`) bounds the
# count by `$TMPDIR`'s free space too. This bounds the units ONE gate process
# runs; under the nextest harness each unit is its own test, and the bound
# across them is the `scratch-tree` resource in `.config/gate-lanes.toml`. A
# self-hosted runner's /tmp is a tmpfs (8 GiB, then 24 GiB: scripts/lib/
# runner-tmpfs.sh), and six units at once filled the 8 GiB one on 2026-11-07
# (`No space left on device` in run 42258540290). An explicit `$<var>` is taken
# as given: the operator who sets it owns the disk.
nros_gate_unit_jobs() {
    local var="$1" unit_gib="${2:-${NROS_GATE_UNIT_DISK_GIB:-5}}" jobs free_kib by_disk
    jobs="${!var:-}"
    if [ -z "$jobs" ]; then
        jobs=$(( $(nproc 2>/dev/null || echo 4) / 8 ))
        [ "$jobs" -ge 1 ] || jobs=1
        [ "$jobs" -le 8 ] || jobs=8
        free_kib="$(df -Pk "${TMPDIR:-/tmp}" 2>/dev/null | awk 'NR == 2 { print $4 }')"
        case "$free_kib" in
            ''|*[!0-9]*) ;;  # unmeasurable: keep the CPU bound
            *)
                by_disk=$(( free_kib / (unit_gib * 1024 * 1024) ))
                [ "$by_disk" -ge 1 ] || by_disk=1
                if [ "$by_disk" -lt "$jobs" ]; then
                    echo "gate-units: ${TMPDIR:-/tmp} has $(( free_kib / 1024 / 1024 )) GiB free, so $by_disk unit(s) at once (not $jobs; ${unit_gib} GiB each)" >&2
                    jobs="$by_disk"
                fi
                ;;
        esac
    fi
    case "$jobs" in
        ''|*[!0-9]*|0)
            echo "$var must be a positive integer, got '$jobs'" >&2
            return 1 ;;
    esac
    printf '%s\n' "$jobs"
}

# Run `<fn> <unit>` for each unit, `<jobs>` at a time; returns when all are done.
# An interrupt stops the units still running instead of orphaning their builds,
# then exits as `nros_gate_scratch_init`'s traps do (its EXIT trap cleans up).
#
# A slot frees when one of THIS call's units finishes (`nros_wait_any` over
# their pids, #6542): a bare `wait -n` also returned for a unit an earlier
# call left unreported, so a second call ran one unit more than `<jobs>`.
nros_gate_units() {
    local jobs="$1" dir="$2" fn="$3" i=0 unit k
    local -a pids=()
    shift 3
    trap '_nros_gate_units_stop 130' INT
    trap '_nros_gate_units_stop 143' TERM
    for unit in "$@"; do
        if [ "${#pids[@]}" -ge "$jobs" ]; then
            # A unit's status is its `.rc` file, so only the slot matters here.
            # Should the wait give up (50 empty returns), the next unit still
            # runs: a pool one wider beats an orphaned unit list.
            if nros_wait_any "${pids[@]}"; then
                for k in "${!pids[@]}"; do
                    [ "${pids[$k]}" = "$NROS_WAIT_PID" ] && unset 'pids[k]'
                done
                pids=("${pids[@]}")
            fi
        fi
        # Issue 2502 — each unit's wall time is recorded too, so the report
        # says which unit took how long: a job that doubled could not be
        # attributed, because every unit's output printed only after the last
        # one finished, with no duration.
        ( rc=0; t0=$SECONDS; "$fn" "$unit" > "$dir/$i.out" 2>&1 || rc=$?
          echo "$(( SECONDS - t0 ))" > "$dir/$i.secs"
          echo "$rc" > "$dir/$i.rc" ) &
        pids+=("$!")
        i=$((i + 1))
    done
    wait
    trap 'exit 130' INT
    trap 'exit 143' TERM
}

_nros_gate_units_stop() {
    kill $(jobs -p) 2>/dev/null || true
    wait 2>/dev/null || true
    exit "$1"
}

# Print unit `<i>`'s captured output — to stdout when its status is one of the
# `<ok-rc>` values, to stderr otherwise — and set `NROS_GATE_UNIT_RC` to that
# status. A unit that recorded no status did not finish (killed, or its subshell
# died), which reads as status 1: a failure, never a pass.
nros_gate_unit_report() {
    local dir="$1" i="$2" rc ok
    shift 2
    rc="$(cat "$dir/$i.rc" 2>/dev/null)" || rc=""
    case "$rc" in
        ''|*[!0-9]*) rc=1; echo "  unit $i: FAIL — it did not finish" >&2 ;;
    esac
    NROS_GATE_UNIT_RC="$rc"
    for ok in "$@"; do
        if [ "$rc" = "$ok" ]; then
            cat "$dir/$i.out" 2>/dev/null
            _nros_gate_unit_time "$dir" "$i"
            return 0
        fi
    done
    cat "$dir/$i.out" >&2 2>/dev/null || true
    _nros_gate_unit_time "$dir" "$i" >&2
    return 0
}

# Issue 2502 — one line per unit, after its output (which names the unit):
# its wall time. Nothing for a unit that did not finish (it recorded no time).
_nros_gate_unit_time() {
    local dir="$1" i="$2" secs
    secs="$(cat "$dir/$i.secs" 2>/dev/null)" || return 0
    echo "  [took ${secs} s]"
}

# The control: statuses survive, reports come back in unit order whatever order
# the units finished in, `<jobs>` really run at once, and a unit that never
# records a status is a failure.
_nros_gate_units_self_test() {
    local dir fail=0 out
    dir="$(mktemp -d "${TMPDIR:-/tmp}/nros-gate-units-test.XXXXXX")" || return 2
    _unit() {
        case "$1" in
            slow-ok) sleep 1; echo "said slow-ok" ;;
            fast-red) echo "said fast-red"; return 5 ;;
            skip) echo "said skip"; return 4 ;;
            dies) kill -9 "$BASHPID" ;;
            # Issue #6542: each `meet-<i>` unit leaves a start marker, then
            # waits for the other one's. Both can finish only if both were
            # running at once, so overlap is proven by order, not by a clock.
            meet-*)
                local me="${1#meet-}" peer waited=0
                peer=$(( 1 - me ))
                : > "$meet_dir/started-$me"
                until [ -e "$meet_dir/started-$peer" ]; do
                    if [ "$waited" -ge "$meet_bound" ]; then
                        echo "meet-$me: meet-$peer never started"
                        return 3
                    fi
                    sleep 0.05
                    waited=$(( waited + 1 ))
                done
                echo "meet-$me: met meet-$peer" ;;
        esac
    }
    # `dies` is SIGKILLed on purpose; the shell's "Killed" notice is noise here.
    { nros_gate_units 4 "$dir" _unit slow-ok fast-red skip dies; } 2>/dev/null
    out="$(for i in 0 1 2 3; do nros_gate_unit_report "$dir" "$i" 0 4 2>&1; printf 'rc=%s\n' "$NROS_GATE_UNIT_RC"; done)"
    local want
    # Times are whole `SECONDS`, so a 1 s sleep reads 1 or 2: compare with the
    # numbers normalised, and bound the slow unit's time separately.
    want="$(printf 'said slow-ok\n  [took N s]\nrc=0\nsaid fast-red\n  [took N s]\nrc=5\nsaid skip\n  [took N s]\nrc=4\n  unit 3: FAIL — it did not finish\nrc=1')"
    local slow_secs
    slow_secs="$(sed -n '2s/^  \[took \([0-9]*\) s\]$/\1/p' <<<"$out")"
    if [ -z "$slow_secs" ] || [ "$slow_secs" -lt 1 ]; then
        echo "gate-units self-test FAIL: a 1 s unit reported '${slow_secs:-no}' seconds" >&2
        fail=1
    fi
    out="$(sed 's/^  \[took [0-9]* s\]$/  [took N s]/' <<<"$out")"
    if [ "$out" != "$want" ]; then
        echo "gate-units self-test FAIL: reports/statuses out of order or wrong:" >&2
        printf '%s\n' "$out" | sed 's/^/    /' >&2
        fail=1
    fi
    # Two units at 2 jobs run at once: each sees the other's start marker.
    # The bound (1200 polls of 50 ms, about 60 s) only ends a wait that can
    # never succeed; how loaded the host is does not decide the verdict.
    local meet_dir="$dir/meet" meet_bound=1200
    rm -f "$dir"/*.out "$dir"/*.rc "$dir"/*.secs
    mkdir -p "$meet_dir"
    nros_gate_units 2 "$dir" _unit meet-0 meet-1
    if [ "$(cat "$dir/0.rc" "$dir/1.rc" 2>/dev/null | tr -d '\n')" != "00" ]; then
        echo "gate-units self-test FAIL: 2 units at 2 jobs did not run at once:" >&2
        cat "$dir/0.out" "$dir/1.out" 2>/dev/null | sed 's/^/    /' >&2
        fail=1
    fi
    # Negative control: at 1 job the first unit can never see the second
    # start, whatever the load, so a short bound is safe and it must fail.
    rm -f "$dir"/*.out "$dir"/*.rc "$dir"/*.secs "$meet_dir"/*
    meet_bound=10
    nros_gate_units 1 "$dir" _unit meet-0 meet-1
    if [ "$(cat "$dir/0.rc" 2>/dev/null)" != 3 ]; then
        echo "gate-units self-test FAIL: at 1 job, meet-0 saw meet-1 start (status '$(cat "$dir/0.rc" 2>/dev/null)', want 3)" >&2
        fail=1
    fi
    # The disk bound: with less free scratch than one unit's worth per CPU
    # slot, the count drops to what fits (and never below 1).
    local fits
    fits="$(nros_gate_unit_jobs NROS_GATE_UNITS_TEST_UNSET 100000 2>/dev/null)"
    if [ "$fits" != 1 ]; then
        echo "gate-units self-test FAIL: 100000 GiB units on $(df -Ph "${TMPDIR:-/tmp}" | awk 'NR==2{print $4}') free gave $fits job(s), want 1" >&2
        fail=1
    fi
    if NROS_GATE_UNITS_TEST_JOBS=0 nros_gate_unit_jobs NROS_GATE_UNITS_TEST_JOBS >/dev/null 2>&1; then
        echo "gate-units self-test FAIL: a job count of 0 was accepted" >&2
        fail=1
    fi
    rm -rf -- "$dir"
    [ "$fail" -eq 0 ] && echo "gate-units self-test OK: in-order reports with each unit's time, statuses kept, an unfinished unit fails, units overlap."
    return "$fail"
}

if [ "${BASH_SOURCE[0]}" = "$0" ] && [ "${1:-}" = "--self-test" ]; then
    _nros_gate_units_self_test
    exit $?
fi
